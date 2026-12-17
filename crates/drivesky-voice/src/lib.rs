//! `drivesky-voice` — Hardware-truthful audio capture, DSP resampling & VAD with Noise Escape,
//! Bangladeshi Bengali (`bn-BD`) & Banglish speech intelligence, STT, and TTS.

pub mod bangla;
pub mod capture;
pub mod resampler;
pub mod stt;
pub mod tts;
pub mod vad;

pub use bangla::{
    BANGLA_TECH_INITIAL_PROMPT, BANGLA_TECH_WHISPER_PROMPT, BanglaCorrectionRule, BanglaNormalizer,
    BanglaOfflineModelPreset, bangla_offline_model_presets, contains_bengali_script,
    extract_bangla_open_app, is_bangla_intent, is_multilingual_stop_word,
    is_repeat_last_task_command, is_stop_phrase, should_reply_in_bangla,
};
pub use capture::{
    AudioCaptureHandle, DEFAULT_CAPTURE_SAMPLE_RATE, MIC_STALL_TIMEOUT_MS, list_input_devices,
};
pub use resampler::{
    encode_wav_pcm16, resample_i16_mono, resample_to_mono_i16, rms_dbfs_f32, rms_dbfs_i16,
};
pub use stt::{SttClient, SttTranscript, parse_whisper_json_text, validate_local_whisper_url};
pub use tts::{TtsEngine, TtsVoiceChoice, select_voice_hint};
pub use vad::{
    EarlyTranscriber, EarlyTranscriptState, EnergyVAD, VadConfig, VadEvent, VoiceSessionGuard,
    heard_speech,
};

#[cfg(test)]
mod tests {
    use std::f32::consts::PI;

    use drivesky_core::{SecretStore, UiLanguage, config::{PrivacyConfig, VoiceConfig}};

    use super::*;

    #[test]
    fn resamples_48khz_stereo_and_discrete_8ch_to_16khz_mono_wav() {
        // 48 kHz stereo 100ms 440 Hz tone (4800 frames * 2 channels)
        let frames = 4800usize;
        let mut stereo = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (2.0 * PI * 440.0 * (i as f32) / 48_000.0).sin() * 0.5;
            stereo.push(s);
            stereo.push(s);
        }
        let mono_16k = resample_to_mono_i16(&stereo, 48_000, 2, 16_000);
        assert_eq!(mono_16k.len(), 1600);
        assert!(rms_dbfs_i16(&mono_16k) > -20.0);

        let wav = encode_wav_pcm16(&mono_16k, 16_000).unwrap();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");

        // Freefall #1207 discrete 8-channel audio interface where ONLY channel 0 has mic signal:
        // must NOT dilute signal by 8x!
        let mut eight_ch = vec![0.0f32; frames * 8];
        for i in 0..frames {
            eight_ch[i * 8] = (2.0 * PI * 440.0 * (i as f32) / 48_000.0).sin() * 0.5;
        }
        let mono_from_8ch = resample_to_mono_i16(&eight_ch, 48_000, 8, 16_000);
        let db_stereo = rms_dbfs_i16(&mono_16k);
        let db_8ch = rms_dbfs_i16(&mono_from_8ch);
        assert!(
            (db_stereo - db_8ch).abs() < 1.5,
            "discrete 8ch active mic lost amplitude: stereo={db_stereo:.1}dB vs 8ch={db_8ch:.1}dB"
        );
    }

    #[test]
    fn vad_detects_speech_escapes_steady_fan_hum_and_tracks_session_gen() {
        let mut vad = EnergyVAD::new(VadConfig {
            sample_rate: 16_000,
            start_ms: 60,
            hangover_ms: 120,
            noise_escape_ms: 200,
            noise_escape_tolerance_db: 2.0,
            ..VadConfig::default()
        });

        let silence_20ms = vec![0i16; 320];
        assert!(!heard_speech(&silence_20ms, 16_000));

        // Modulated speech frames (varying amplitude every 20ms so Noise Escape does not fire)
        let mut started = false;
        for step in 0..8 {
            let amp = if step % 2 == 0 { 12_000i16 } else { 4_000i16 };
            let frame = vec![amp; 320];
            assert!(heard_speech(&frame, 16_000));
            let ev = vad.process_frame(&frame);
            if ev == VadEvent::SpeechStart {
                started = true;
            }
        }
        assert!(started);

        // Trailing silence closes utterance cleanly
        let mut completed = false;
        for _ in 0..10 {
            if let VadEvent::UtteranceReady(samples) = vad.process_frame(&silence_20ms) {
                assert!(!samples.is_empty());
                completed = true;
                break;
            }
        }
        assert!(completed);

        // Steady fan/AC hum (constant amplitude for >200ms) must trigger NoiseEscaped!
        let steady_hum = vec![2000i16; 320];
        let mut escaped = false;
        for _ in 0..25 {
            if vad.process_frame(&steady_hum) == VadEvent::NoiseEscaped {
                escaped = true;
                break;
            }
        }
        assert!(escaped, "steady ambient hum must trigger NoiseEscaped");

        // Monotonic session_gen prevents stale errors from overwriting newer retries (Opensky #202)
        let guard = VoiceSessionGuard::new();
        let g1 = guard.begin_session();
        let g2 = guard.begin_session();
        assert!(g2 > g1);
        assert!(!guard.is_current(g1));
        assert!(guard.is_current(g2));
    }

    #[test]
    fn bangla_and_banglish_intelligence_handles_all_four_user_examples() {
        let mut norm = BanglaNormalizer::new();
        norm.add_user_rule("ভিএসকোড", "VS Code");

        // 1. "আমার কম্পিউটারে Chrome ওপেন করো।"
        let ex1 = "আমার কম্পিউটারে ক্রোম ওপেন করো।";
        let ex1_norm = norm.normalize(ex1);
        assert_eq!(ex1_norm, "আমার কম্পিউটারে Chrome ওপেন করো।");
        assert!(is_bangla_intent(&ex1_norm));
        assert_eq!(extract_bangla_open_app(&ex1_norm).as_deref(), Some("Chrome"));
        assert_eq!(
            extract_bangla_open_app("Notepad ওপেন করে দাও").as_deref(),
            Some("Notepad")
        );

        // 2. "এই ফাইলটা Downloads folder-এ move করে দাও।"
        let ex2 = "এই ফাইলটা ডাউনলোডস ফোল্ডার-এ move করে দাও।";
        let ex2_norm = norm.normalize(ex2);
        assert!(ex2_norm.contains("Downloads folder"));
        assert!(is_bangla_intent(&ex2_norm));

        // 3. "আমার screen দেখে বলো কী সমস্যা হয়েছে।"
        let ex3 = "আমার স্ক্রিন দেখে বলো কী সমস্যা হয়েছে।";
        let ex3_norm = norm.normalize(ex3);
        assert!(ex3_norm.contains("screen"));
        assert!(should_reply_in_bangla(&ex3_norm, UiLanguage::English, "auto"));

        // 4. "আগের কাজটা আবার করো।"
        assert!(is_repeat_last_task_command("আগের কাজটা আবার করো।"));
        assert!(is_repeat_last_task_command("ager kajta abar koro"));
        assert!(is_repeat_last_task_command("repeat last task"));
        assert!(!is_repeat_last_task_command("open Chrome"));

        // User-learned rule takes precedence
        assert_eq!(norm.normalize("ভিএসকোড খোলো"), "VS Code খোলো");
        assert!(!bangla_offline_model_presets().is_empty());
    }

    #[test]
    fn multilingual_stop_words_and_tts_voice_choice() {
        for word in [
            "stop",
            "থামো",
            "বন্ধ করো",
            "বাতিল করো",
            "thamo",
            "bondho koro",
            "arrête",
            "para",
            "stopp",
            "توقف",
            "रुको",
            "停止",
            "止めて",
            "멈춰",
            "стоп",
        ] {
            assert!(
                is_multilingual_stop_word(word),
                "expected '{word}' to be recognized as stop word"
            );
        }
        assert!(!is_multilingual_stop_word("open chrome"));

        let bn_voice = select_voice_hint("আপনার স্ক্রিনে Notepad খোলা আছে।", "default");
        assert!(bn_voice.is_bangla);
        assert_eq!(bn_voice.language_tag, "bn-BD");

        let en_voice = select_voice_hint("Chrome is now open.", "default");
        assert!(!en_voice.is_bangla);
        assert_eq!(en_voice.language_tag, "en-US");
    }

    #[tokio::test]
    async fn whisper_json_validation_fixes_1223_and_local_only_blocks_cloud_stt() {
        // Valid string succeeds
        assert_eq!(
            parse_whisper_json_text(r#"{"text": "  Chrome খোলো  "}"#).unwrap(),
            "Chrome খোলো"
        );
        // Freefall #1223: null, false, missing, and invalid JSON MUST return explicit Err!
        assert!(parse_whisper_json_text(r#"{"text": null}"#).is_err());
        assert!(parse_whisper_json_text(r#"{"text": false}"#).is_err());
        assert!(parse_whisper_json_text(r#"{"text": 42}"#).is_err());
        assert!(parse_whisper_json_text(r#"{}"#).is_err());
        assert!(parse_whisper_json_text("not json").is_err());

        // Strict loopback IP validation rejects localhost DNS and remote hosts
        assert!(validate_local_whisper_url("http://127.0.0.1:8178/v1/audio/transcriptions").is_ok());
        assert!(validate_local_whisper_url("http://[::1]:8178/v1/audio/transcriptions").is_ok());
        assert!(validate_local_whisper_url("http://localhost:8178/v1/audio/transcriptions").is_err());
        assert!(validate_local_whisper_url("https://api.openai.com/v1/audio/transcriptions").is_err());

        // Local-Only mode blocks cloud STT with speech audio, while silence returns early!
        let dir = std::env::temp_dir().join(format!("drivesky_stt_test_{}", capture::now_ms()));
        let voice = VoiceConfig {
            stt_provider: "openai".into(),
            ..Default::default()
        };
        let privacy = PrivacyConfig {
            local_only_mode: true,
            ..Default::default()
        };
        let client = SttClient::new(voice, privacy, SecretStore::new(&dir), BanglaNormalizer::new());

        // Pure silence -> skipped without error or network call
        let silent = client.transcribe(&vec![0i16; 1600], 16_000).await.unwrap();
        assert!(silent.skipped_silence);
        assert!(silent.text.is_empty());

        // Audible speech in Local-Only mode -> refuses cloud OpenAI STT
        let loud = vec![10_000i16; 1600];
        let err = client.transcribe(&loud, 16_000).await.unwrap_err();
        assert!(err.to_string().contains("Local-Only"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
