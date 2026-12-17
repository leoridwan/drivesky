//! Text-to-Speech (`TtsEngine`) with automatic Bangladeshi Bengali (`bn-BD`) voice selection,
//! safe subprocess invocation (zero shell injection), OpenAI `gpt-4o-mini-tts` support, and
//! instant `stop()` barge-in.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use drivesky_core::{
    SecretStore,
    config::{PrivacyConfig, VoiceConfig},
};
use drivesky_safety::redact_secrets;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::bangla::contains_bengali_script;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtsVoiceChoice {
    pub language_tag: String,
    pub voice_name: String,
    pub is_bangla: bool,
}

/// Deterministically chooses the best TTS voice & language tag for `text`.
/// Automatically switches to `bn-BD` / Bengali voice whenever Bengali script is detected.
pub fn select_voice_hint(text: &str, configured_voice: &str) -> TtsVoiceChoice {
    let is_bangla = contains_bengali_script(text);
    let trimmed = configured_voice.trim();
    if is_bangla {
        let voice = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
            "bn-BD".to_string()
        } else {
            trimmed.to_string()
        };
        TtsVoiceChoice {
            language_tag: "bn-BD".to_string(),
            voice_name: voice,
            is_bangla: true,
        }
    } else {
        let voice = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
            "default".to_string()
        } else {
            trimmed.to_string()
        };
        TtsVoiceChoice {
            language_tag: "en-US".to_string(),
            voice_name: voice,
            is_bangla: false,
        }
    }
}

/// DriveSky Text-to-Speech engine with instant barge-in cancellation.
pub struct TtsEngine {
    voice: Mutex<VoiceConfig>,
    privacy: Mutex<PrivacyConfig>,
    secrets: SecretStore,
    active_child: Arc<Mutex<Option<std::process::Child>>>,
}

impl TtsEngine {
    pub fn new(voice: VoiceConfig, privacy: PrivacyConfig, secrets: SecretStore) -> Self {
        Self {
            voice: Mutex::new(voice),
            privacy: Mutex::new(privacy),
            secrets,
            active_child: Arc::new(Mutex::new(None)),
        }
    }

    pub fn update_configs(&self, voice: VoiceConfig, privacy: PrivacyConfig) {
        *self.voice.lock() = voice;
        *self.privacy.lock() = privacy;
    }

    /// Immediately stops any in-flight speech synthesis (barge-in).
    pub fn stop(&self) {
        let mut guard = self.active_child.lock();
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Speaks `text` using the configured engine (`"system"` or `"openai"`).
    /// Always stops any previous utterance first (clean barge-in).
    pub async fn speak(&self, text: &str) -> Result<TtsVoiceChoice> {
        let cleaned = text.trim();
        let (voice_cfg, local_only) = {
            let v = self.voice.lock().clone();
            let p = self.privacy.lock().local_only_mode;
            (v, p)
        };
        let choice = select_voice_hint(cleaned, &voice_cfg.tts_voice);
        if cleaned.is_empty() {
            return Ok(choice);
        }

        // Barge-in: halt previous speech immediately.
        self.stop();

        let engine = voice_cfg.tts_engine.trim().to_ascii_lowercase();
        if engine == "openai" {
            if local_only {
                tracing::info!(
                    "Local-Only mode active: redirecting OpenAI TTS to local system TTS"
                );
                self.speak_system(cleaned, &choice, voice_cfg.tts_rate)?;
                return Ok(choice);
            }
            match self
                .synthesize_openai_audio(cleaned, &choice, voice_cfg.tts_rate)
                .await
            {
                Ok(audio_bytes) => {
                    self.play_temp_audio(&audio_bytes)?;
                    return Ok(choice);
                }
                Err(err) => {
                    tracing::warn!(
                        error = %redact_secrets(&err.to_string()),
                        "OpenAI TTS failed; falling back to local system TTS"
                    );
                    self.speak_system(cleaned, &choice, voice_cfg.tts_rate)?;
                    return Ok(choice);
                }
            }
        }

        self.speak_system(cleaned, &choice, voice_cfg.tts_rate)?;
        Ok(choice)
    }

    /// Calls OpenAI `/v1/audio/speech` with `gpt-4o-mini-tts` (which speaks natural Bangladeshi Bengali)
    /// and returns WAV bytes. Strictly blocked in Local-Only mode.
    pub async fn synthesize_openai_audio(
        &self,
        text: &str,
        choice: &TtsVoiceChoice,
        rate: f32,
    ) -> Result<Vec<u8>> {
        if self.privacy.lock().local_only_mode {
            bail!("Local-Only mode blocks cloud OpenAI TTS");
        }
        let api_key = self
            .secrets
            .resolve("OPENAI_API_KEY", false, true)
            .map(|s| s.expose().to_string())
            .ok_or_else(|| anyhow::anyhow!("Missing OPENAI_API_KEY for OpenAI TTS"))?;

        let voice = match choice.voice_name.as_str() {
            "alloy" | "ash" | "ballad" | "coral" | "echo" | "fable" | "onyx" | "nova"
            | "sage" | "shimmer" | "verse" => choice.voice_name.as_str(),
            _ => "coral",
        };
        let instructions = if choice.is_bangla {
            "Speak clearly in natural Bangladeshi Bengali (Dhaka accent, bn-BD) with friendly assistant pacing."
        } else {
            "Speak clearly and concisely as a helpful desktop assistant."
        };

        let payload = json!({
            "model": "gpt-4o-mini-tts",
            "voice": voice,
            "input": text,
            "instructions": instructions,
            "response_format": "wav",
            "speed": rate.clamp(0.5, 2.0)
        });

        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent("DriveSky-TTS/0.1")
            .build()
            .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;

        let resp = client
            .post("https://api.openai.com/v1/audio/speech")
            .bearer_auth(&api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            bail!(
                "OpenAI TTS returned HTTP {}: {}",
                status.as_u16(),
                redact_secrets(&body)
            );
        }

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;
        Ok(bytes.to_vec())
    }

    fn speak_system(&self, text: &str, choice: &TtsVoiceChoice, rate: f32) -> Result<()> {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;

            let sapi_rate = (((rate.clamp(0.5, 2.0) - 1.0) * 10.0).round() as i32).clamp(-10, 10);
            // Pass text safely via environment variable (never interpolated into script!).
            let ps_script = r#"
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$synth.Rate = [int]$env:DRIVESKY_TTS_RATE
$lang = $env:DRIVESKY_TTS_LANG
$pref = $env:DRIVESKY_TTS_VOICE
$voices = $synth.GetInstalledVoices() | Where-Object { $_.Enabled }
$selected = $null
if ($pref -and $pref -ne 'default' -and $pref -ne 'bn-BD') {
    $selected = $voices | Where-Object { $_.VoiceInfo.Name -like "*$pref*" } | Select-Object -First 1
}
if (-not $selected -and $lang -eq 'bn-BD') {
    $selected = $voices | Where-Object { $_.VoiceInfo.Culture.Name -like 'bn*' } | Select-Object -First 1
}
if ($selected) { $synth.SelectVoice($selected.VoiceInfo.Name) }
$synth.Speak($env:DRIVESKY_TTS_TEXT)
"#;

            let child = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", ps_script])
                .env("DRIVESKY_TTS_TEXT", text)
                .env("DRIVESKY_TTS_LANG", &choice.language_tag)
                .env("DRIVESKY_TTS_VOICE", &choice.voice_name)
                .env("DRIVESKY_TTS_RATE", sapi_rate.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();

            if let Ok(child) = child {
                *self.active_child.lock() = Some(child);
            }
            Ok(())
        }

        #[cfg(target_os = "macos")]
        {
            let wpm = ((180.0 * rate.clamp(0.5, 2.0)).round() as u32).clamp(90, 360);
            let mut cmd = std::process::Command::new("say");
            cmd.args(["-r", &wpm.to_string()]);
            if choice.is_bangla {
                cmd.args(["-v", "Piya"]);
            } else if choice.voice_name != "default" {
                cmd.args(["-v", &choice.voice_name]);
            }
            cmd.arg(text)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Ok(child) = cmd.spawn() {
                *self.active_child.lock() = Some(child);
            }
            Ok(())
        }

        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (text, choice, rate);
            Ok(())
        }
    }

    fn play_temp_audio(&self, wav_bytes: &[u8]) -> Result<()> {
        if wav_bytes.is_empty() {
            return Ok(());
        }
        let path = std::env::temp_dir().join(format!(
            "drivesky_tts_{}.wav",
            crate::capture::now_ms()
        ));
        std::fs::write(&path, wav_bytes)?;

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let script = r#"
$p = New-Object System.Media.SoundPlayer $env:DRIVESKY_TTS_WAV
$p.PlaySync()
Remove-Item -LiteralPath $env:DRIVESKY_TTS_WAV -Force -ErrorAction SilentlyContinue
"#;
            if let Ok(child) = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .env("DRIVESKY_TTS_WAV", &path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
            {
                *self.active_child.lock() = Some(child);
            }
        }

        #[cfg(target_os = "macos")]
        {
            if let Ok(child) = std::process::Command::new("afplay")
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                *self.active_child.lock() = Some(child);
            }
        }

        Ok(())
    }
}

impl Drop for TtsEngine {
    fn drop(&mut self) {
        self.stop();
    }
}
