//! Speech-to-Text (`SttClient`) supporting local loopback Whisper (`whisper-local`),
//! OpenAI Whisper, Groq Whisper, and Google Gemini inline WAV audio.
//!
//! Security & reliability invariants:
//! - Silence pre-filter (`heard_speech` > -55 dBFS) ensures pure silence is never uploaded to cloud STT.
//! - `privacy.local_only_mode == true` hard-blocks all cloud STT providers.
//! - `whisper-local` enforces `is_strict_loopback_ip()`, `no_proxy()`, `redirect::Policy::none()`,
//!   16 kHz mono WAV resampling, and strict JSON `text` string validation (fixes Freefall #1223).
//! - Automatically biases Bangladeshi Bengali (`bn-BD`) + Banglish recognition via `BANGLA_TECH_WHISPER_PROMPT`
//!   and normalizes transcripts with `BanglaNormalizer`.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use drivesky_core::{
    SecretStore,
    config::{PrivacyConfig, VoiceConfig, is_strict_loopback_ip},
};
use drivesky_safety::redact_secrets;
use reqwest::multipart;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::bangla::{BANGLA_TECH_WHISPER_PROMPT, BanglaNormalizer, is_bangla_intent};
use crate::resampler::{encode_wav_pcm16, resample_i16_mono};
use crate::vad::heard_speech;

const WHISPER_TARGET_RATE: u32 = 16_000;
const STT_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SttTranscript {
    pub raw_text: String,
    pub text: String,
    pub language: Option<String>,
    pub provider: String,
    pub is_bangla: bool,
    pub skipped_silence: bool,
}

#[derive(Debug, Clone)]
pub struct SttClient {
    voice: VoiceConfig,
    privacy: PrivacyConfig,
    secrets: SecretStore,
    normalizer: BanglaNormalizer,
}

impl SttClient {
    pub fn new(
        voice: VoiceConfig,
        privacy: PrivacyConfig,
        secrets: SecretStore,
        normalizer: BanglaNormalizer,
    ) -> Self {
        Self {
            voice,
            privacy,
            secrets,
            normalizer,
        }
    }

    pub fn update_normalizer(&mut self, normalizer: BanglaNormalizer) {
        self.normalizer = normalizer;
    }

    pub fn update_configs(&mut self, voice: VoiceConfig, privacy: PrivacyConfig) {
        self.voice = voice;
        self.privacy = privacy;
    }

    /// Transcribes mono `i16` PCM audio at `sample_rate`.
    pub async fn transcribe(&self, pcm_samples: &[i16], sample_rate: u32) -> Result<SttTranscript> {
        let provider = self.voice.stt_provider.trim().to_ascii_lowercase();

        // Silence pre-filter (-55 dBFS): never send pure silence to cloud or local STT!
        if !heard_speech(pcm_samples, sample_rate) {
            return Ok(SttTranscript {
                raw_text: String::new(),
                text: String::new(),
                language: None,
                provider,
                is_bangla: false,
                skipped_silence: true,
            });
        }

        // Resample cleanly to 16 kHz mono WAV.
        let resampled = resample_i16_mono(pcm_samples, sample_rate, WHISPER_TARGET_RATE);
        let wav_bytes = encode_wav_pcm16(&resampled, WHISPER_TARGET_RATE)?;

        let (raw_text, effective_provider) = match provider.as_str() {
            "" | "whisper-local" | "local" | "offline" => {
                let txt = self.transcribe_local_whisper(&wav_bytes).await?;
                (txt, "whisper-local".to_string())
            }
            "openai" => {
                self.enforce_not_local_only("openai")?;
                let txt = self
                    .transcribe_openai_compatible(
                        "https://api.openai.com/v1/audio/transcriptions",
                        "OPENAI_API_KEY",
                        &self.voice.stt_model,
                        &wav_bytes,
                    )
                    .await?;
                (txt, "openai".to_string())
            }
            "groq" => {
                self.enforce_not_local_only("groq")?;
                let model = if self.voice.stt_model.trim().is_empty()
                    || self.voice.stt_model == "whisper-1"
                {
                    "whisper-large-v3-turbo"
                } else {
                    self.voice.stt_model.as_str()
                };
                let txt = self
                    .transcribe_openai_compatible(
                        "https://api.groq.com/openai/v1/audio/transcriptions",
                        "GROQ_API_KEY",
                        model,
                        &wav_bytes,
                    )
                    .await?;
                (txt, "groq".to_string())
            }
            "gemini" => {
                self.enforce_not_local_only("gemini")?;
                let txt = self.transcribe_gemini(&wav_bytes).await?;
                (txt, "gemini".to_string())
            }
            other => bail!("Unsupported STT provider '{other}'"),
        };

        let normalized = self.normalizer.normalize(&raw_text);
        let bangla = is_bangla_intent(&normalized);
        let detected_lang = if bangla {
            Some("bn-BD".to_string())
        } else if !self.voice.stt_language.eq_ignore_ascii_case("auto") {
            Some(self.voice.stt_language.clone())
        } else {
            None
        };

        Ok(SttTranscript {
            raw_text,
            text: normalized,
            language: detected_lang,
            provider: effective_provider,
            is_bangla: bangla,
            skipped_silence: false,
        })
    }

    fn enforce_not_local_only(&self, provider: &str) -> Result<()> {
        if self.privacy.local_only_mode {
            bail!(
                "Local-Only privacy mode blocks cloud STT provider '{provider}'. Switch STT to 'whisper-local'."
            );
        }
        Ok(())
    }

    fn language_and_prompt_hints(&self) -> (Option<&'static str>, Option<&'static str>) {
        let lang = self.voice.stt_language.trim().to_ascii_lowercase();
        if lang == "bn"
            || lang.starts_with("bn-")
            || lang.starts_with("bn_")
            || lang == "bangla"
            || lang == "bengali"
        {
            (Some("bn"), Some(BANGLA_TECH_WHISPER_PROMPT))
        } else if lang.is_empty() || lang == "auto" {
            // Seed Banglish/Bangla + desktop tech terms in auto mode so Whisper recognizes code-switching accurately.
            (None, Some(BANGLA_TECH_WHISPER_PROMPT))
        } else {
            (None, None)
        }
    }

    async fn transcribe_local_whisper(&self, wav_bytes: &[u8]) -> Result<String> {
        let raw_url = self.voice.local_whisper_url.trim();
        let url = validate_local_whisper_url(raw_url)?;

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(STT_TIMEOUT)
            .user_agent("DriveSky-Voice/0.1")
            .build()
            .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;

        let (lang_hint, prompt_hint) = self.language_and_prompt_hints();
        let part = multipart::Part::bytes(wav_bytes.to_vec())
            .file_name("audio.wav")
            .mime_str("audio/wav")?;
        let mut form = multipart::Form::new()
            .part("file", part)
            .text("response_format", "json");
        if !self.voice.stt_model.trim().is_empty() {
            form = form.text("model", self.voice.stt_model.clone());
        }
        if let Some(lang) = lang_hint {
            form = form.text("language", lang.to_string());
        }
        if let Some(prompt) = prompt_hint {
            form = form.text("prompt", prompt.to_string());
        }

        let resp = client
            .post(url)
            .multipart(form)
            .send()
            .await
            .map_err(|e| {
                anyhow::anyhow!(
                    "whisper-local request failed (is whisper-server running on 127.0.0.1:8178?): {}",
                    redact_secrets(&e.to_string())
                )
            })?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;
        if !status.is_success() {
            bail!(
                "whisper-local returned HTTP {}: {}",
                status.as_u16(),
                redact_secrets(&body)
            );
        }

        parse_whisper_json_text(&body)
    }

    async fn transcribe_openai_compatible(
        &self,
        endpoint: &str,
        key_name: &str,
        model: &str,
        wav_bytes: &[u8],
    ) -> Result<String> {
        let api_key = self
            .secrets
            .resolve(key_name, self.privacy.local_only_mode, true)
            .map(|s| s.expose().to_string())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Missing API key {key_name} for cloud STT (configure it in Settings or environment)"
                )
            })?;

        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(STT_TIMEOUT)
            .user_agent("DriveSky-Voice/0.1")
            .build()
            .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;

        let (lang_hint, prompt_hint) = self.language_and_prompt_hints();
        let part = multipart::Part::bytes(wav_bytes.to_vec())
            .file_name("audio.wav")
            .mime_str("audio/wav")?;
        let mut form = multipart::Form::new()
            .part("file", part)
            .text("model", model.to_string())
            .text("response_format", "json");

        if let Some(lang) = lang_hint {
            form = form.text("language", lang.to_string());
        } else if !self.voice.stt_language.eq_ignore_ascii_case("auto")
            && !self.voice.stt_language.trim().is_empty()
        {
            form = form.text("language", self.voice.stt_language.trim().to_string());
        }
        if let Some(prompt) = prompt_hint {
            form = form.text("prompt", prompt.to_string());
        }

        let resp = client
            .post(endpoint)
            .bearer_auth(&api_key)
            .multipart(form)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("Cloud STT request failed: {}", redact_secrets(&e.to_string())))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;
        if !status.is_success() {
            bail!(
                "Cloud STT returned HTTP {}: {}",
                status.as_u16(),
                redact_secrets(&body)
            );
        }

        parse_whisper_json_text(&body)
    }

    async fn transcribe_gemini(&self, wav_bytes: &[u8]) -> Result<String> {
        let api_key = self
            .secrets
            .resolve("GEMINI_API_KEY", self.privacy.local_only_mode, true)
            .map(|s| s.expose().to_string())
            .ok_or_else(|| {
                anyhow::anyhow!("Missing GEMINI_API_KEY for Gemini STT")
            })?;

        let model = if self.voice.stt_model.to_ascii_lowercase().contains("gemini") {
            self.voice.stt_model.as_str()
        } else {
            "gemini-2.5-flash"
        };
        let endpoint = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
        );
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(STT_TIMEOUT)
            .user_agent("DriveSky-Voice/0.1")
            .build()
            .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;

        let (_, prompt_hint) = self.language_and_prompt_hints();
        let instruction = match prompt_hint {
            Some(p) => format!(
                "Transcribe this audio accurately. Preserve natural Bangladeshi Bengali (বাংলা) and English computing terms (Banglish). Context vocabulary: {p}. Return ONLY the transcript text."
            ),
            None => "Transcribe this audio accurately. Return ONLY the transcript text.".to_string(),
        };

        let payload = json!({
            "contents": [{
                "role": "user",
                "parts": [
                    { "text": instruction },
                    {
                        "inline_data": {
                            "mime_type": "audio/wav",
                            "data": B64.encode(wav_bytes)
                        }
                    }
                ]
            }],
            "generationConfig": {
                "temperature": 0.0,
                "maxOutputTokens": 512
            }
        });

        let resp = client
            .post(&endpoint)
            .header("x-goog-api-key", &api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("Gemini STT failed: {}", redact_secrets(&e.to_string())))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;
        if !status.is_success() {
            bail!(
                "Gemini STT returned HTTP {}: {}",
                status.as_u16(),
                redact_secrets(&body)
            );
        }

        let val: Value = serde_json::from_str(&body)
            .context("Gemini STT returned invalid JSON")?;
        let text = val
            .pointer("/candidates/0/content/parts/0/text")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("Gemini STT response missing transcript text"))?;
        Ok(text.trim().to_string())
    }
}

/// Validates that `local_whisper_url` points strictly to a literal loopback IP (`127.0.0.1` or `::1`),
/// with no embedded credentials, using `http` or `https`.
pub fn validate_local_whisper_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).with_context(|| format!("invalid whisper-local URL: {raw}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        bail!("whisper-local URL must not contain embedded credentials");
    }
    match url.scheme() {
        "http" | "https" => {}
        other => bail!("whisper-local URL must use http or https (got '{other}')"),
    }
    let host = url
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("whisper-local URL missing host"))?;
    if !is_strict_loopback_ip(host) {
        bail!(
            "whisper-local URL host '{host}' rejected: must be a literal loopback IP (127.0.0.1 or ::1)"
        );
    }
    Ok(url)
}

/// Strictly parses Whisper JSON response `{"text": "..."}` (fixes Freefall #1223).
///
/// Rejects malformed JSON, missing `"text"`, or non-string `"text"` values (`null`, `false`, numbers, objects)
/// with an explicit error instead of silently yielding an empty string!
pub fn parse_whisper_json_text(body: &str) -> Result<String> {
    let val: Value =
        serde_json::from_str(body).context("Whisper STT response is not valid JSON")?;
    let Some(obj) = val.as_object() else {
        bail!("Whisper STT response must be a JSON object");
    };
    let Some(text_val) = obj.get("text") else {
        bail!("Whisper STT JSON response is missing required string field 'text'");
    };
    match text_val {
        Value::String(s) => Ok(s.trim().to_string()),
        other => bail!(
            "Whisper STT JSON field 'text' must be a string, got malformed value: {other}"
        ),
    }
}
