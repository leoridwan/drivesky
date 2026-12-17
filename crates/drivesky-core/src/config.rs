use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::types::{CaptureScope, OperatingMode, ProviderKind, UiLanguage, VoiceMode};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveSkyConfig {
    pub general: GeneralConfig,
    pub models: ModelsConfig,
    pub voice: VoiceConfig,
    pub safety: SafetyConfig,
    pub privacy: PrivacyConfig,
    pub shortcuts: ShortcutsConfig,
    pub mcp: McpConfig,
    pub learning: LearningConfig,
}

impl Default for DriveSkyConfig {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            models: ModelsConfig::default(),
            voice: VoiceConfig::default(),
            safety: SafetyConfig::default(),
            privacy: PrivacyConfig::default(),
            shortcuts: ShortcutsConfig::default(),
            mcp: McpConfig::default(),
            learning: LearningConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub default_mode: OperatingMode,
    pub speed: String,
    pub show_buddy: bool,
    pub follow_cursor: bool,
    pub launch_at_login: bool,
    pub onboarding_completed: bool,
    pub disclosure_accepted_vendors: Vec<String>,
    pub dark_theme: bool,
    pub ui_language: UiLanguage,
    /// Follow the display holding the active foreground window (inspired by Opensky #167).
    pub follow_active_window_display: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            default_mode: OperatingMode::DryRun,
            speed: "normal".into(),
            show_buddy: true,
            follow_cursor: false,
            launch_at_login: false,
            onboarding_completed: false,
            disclosure_accepted_vendors: Vec::new(),
            dark_theme: true,
            ui_language: UiLanguage::English,
            follow_active_window_display: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelsConfig {
    pub planner_provider: ProviderKind,
    pub planner_model: String,
    pub fast_local_provider: ProviderKind,
    pub fast_local_model: String,
    pub decider_spec: String,
    pub complexity_routing_enabled: bool,
    pub base_urls: HashMap<String, String>,
    /// Default 120s read timeout (fixes Freefall #1225/#1309 local & vision timeouts).
    pub timeout_secs: u64,
    /// Adaptive max image edge for cloud vs local vision models (fixes Freefall #1225).
    pub max_edge_cloud: u32,
    pub max_edge_local: u32,
    pub jpeg_quality: u8,
    pub max_turns: u32,
    pub max_output_tokens: u32,
    pub max_session_budget_usd: f64,
    pub allow_insecure_remote_http: bool,
}

impl Default for ModelsConfig {
    fn default() -> Self {
        Self {
            planner_provider: ProviderKind::Demo,
            planner_model: "drivesky-demo".into(),
            fast_local_provider: ProviderKind::Ollama,
            fast_local_model: "qwen2.5vl:7b".into(),
            decider_spec: "local".into(),
            complexity_routing_enabled: true,
            base_urls: HashMap::new(),
            timeout_secs: 120,
            max_edge_cloud: 1280,
            max_edge_local: 1024,
            jpeg_quality: 75,
            max_turns: 8,
            max_output_tokens: 800,
            max_session_budget_usd: 2.0,
            allow_insecure_remote_http: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConfig {
    pub mode: VoiceMode,
    pub input_device: Option<String>,
    pub stt_provider: String,
    pub stt_model: String,
    pub stt_language: String,
    pub local_whisper_url: String,
    pub vad_margin_db: f32,
    pub vad_min_db: f32,
    pub vad_hangover_ms: u64,
    pub early_transcription: bool,
    pub tts_enabled: bool,
    pub tts_engine: String,
    pub tts_voice: String,
    pub tts_rate: f32,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            mode: VoiceMode::PushToTalk,
            input_device: None,
            stt_provider: "whisper-local".into(),
            stt_model: "whisper-1".into(),
            stt_language: "auto".into(),
            local_whisper_url: "http://127.0.0.1:8178/v1/audio/transcriptions".into(),
            vad_margin_db: 12.0,
            vad_min_db: -45.0,
            vad_hangover_ms: 500,
            early_transcription: true,
            tts_enabled: false,
            tts_engine: "system".into(),
            tts_voice: "default".into(),
            tts_rate: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SafetyConfig {
    pub confirmations_enabled: bool,
    pub confirm_countdown_secs: u64,
    pub drive_consent: bool,
    pub risk_threshold: f64,
    pub risk_fast_path: bool,
    pub pointer_tolerance_px: i32,
    pub warn_on_elevated_window: bool,
    pub custom_deny_patterns: Vec<String>,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            confirmations_enabled: true,
            confirm_countdown_secs: 3,
            drive_consent: false,
            risk_threshold: 0.6,
            risk_fast_path: true,
            pointer_tolerance_px: 18,
            warn_on_elevated_window: true,
            custom_deny_patterns: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacyConfig {
    /// Master air-gapped Local-Only toggle (fixes Freefall #1220 OpenAI screenshot leak).
    pub local_only_mode: bool,
    pub capture_scope: CaptureScope,
    pub excluded_apps: Vec<String>,
    pub mask_password_fields: bool,
    pub let_model_see_drivesky: bool,
    pub log_sessions: bool,
    pub retention_days: u32,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            local_only_mode: false,
            capture_scope: CaptureScope::default(),
            excluded_apps: vec![
                "1Password".into(),
                "Bitwarden".into(),
                "KeePass".into(),
                "KeePassXC".into(),
            ],
            mask_password_fields: true,
            let_model_see_drivesky: false,
            log_sessions: true,
            retention_days: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutsConfig {
    pub push_to_talk: String,
    pub open_command_bar: String,
    pub toggle_live: String,
    pub clear_annotations: String,
    pub emergency_stop: String,
    pub secondary_stop: Option<String>,
}

impl Default for ShortcutsConfig {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        let (ptt, cmd) = ("Ctrl+Space".into(), "Cmd+Shift+Space".into());
        #[cfg(not(target_os = "macos"))]
        let (ptt, cmd) = ("Ctrl+Alt+Space".into(), "Ctrl+Shift+Space".into());
        Self {
            push_to_talk: ptt,
            open_command_bar: cmd,
            toggle_live: "Ctrl+Shift+L".into(),
            clear_annotations: "Escape".into(),
            emergency_stop: "Escape+Escape".into(),
            secondary_stop: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpTransportConfig {
    Stdio {
        command: String,
        args: Vec<String>,
        #[serde(default)]
        env: HashMap<String, String>,
    },
    StreamableHttp {
        url: String,
        bearer_token_key: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub name: String,
    pub enabled: bool,
    pub require_confirmation: bool,
    pub transport: McpTransportConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    pub server_enabled: bool,
    pub server_http_enabled: bool,
    pub server_http_port: u16,
    pub external_servers: Vec<McpServerConfig>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            server_enabled: true,
            server_http_enabled: false,
            server_http_port: 8766,
            external_servers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LearningConfig {
    pub enabled: bool,
    pub paused: bool,
    pub auto_suggest_workflows: bool,
    pub auto_optimize_prompts: bool,
    pub self_dev_enabled: bool,
    /// Hard safety invariant: DriveSky NEVER modifies production code without user permission.
    pub self_dev_require_approval: bool,
    pub keep_local_only: bool,
}

impl Default for LearningConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            paused: false,
            auto_suggest_workflows: true,
            auto_optimize_prompts: true,
            self_dev_enabled: true,
            self_dev_require_approval: true,
            keep_local_only: true,
        }
    }
}

impl DriveSkyConfig {
    pub fn data_dir() -> PathBuf {
        if let Ok(override_dir) = std::env::var("DRIVESKY_DATA_DIR") {
            let trimmed = override_dir.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        dirs::data_local_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("DriveSky")
    }

    pub fn config_path() -> PathBuf {
        Self::data_dir().join("config.toml")
    }

    pub fn load() -> Result<Self> {
        Self::load_from(&Self::config_path())
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        let mut cfg: Self = toml::from_str(&raw)
            .with_context(|| format!("failed to parse config {}", path.display()))?;
        cfg.enforce_invariants();
        Ok(cfg)
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::config_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        let mut clone = self.clone();
        clone.enforce_invariants();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = toml::to_string_pretty(&clone)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, content)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Enforces non-negotiable safety and privacy invariants on config load/save.
    pub fn enforce_invariants(&mut self) {
        self.learning.self_dev_require_approval = true;
        self.safety.confirm_countdown_secs = self.safety.confirm_countdown_secs.clamp(1, 10);
        self.safety.risk_threshold = self.safety.risk_threshold.clamp(0.1, 0.99);
        self.models.timeout_secs = self.models.timeout_secs.clamp(10, 600);
        self.models.jpeg_quality = self.models.jpeg_quality.clamp(30, 95);
        self.models.max_edge_cloud = self.models.max_edge_cloud.clamp(512, 2560);
        self.models.max_edge_local = self.models.max_edge_local.clamp(512, 1920);
        if self.privacy.local_only_mode {
            // Atomically enforce local-only invariant (prevents Freefall #1220 leak)
            if !self.models.planner_provider.is_local() {
                self.models.planner_provider = self.models.fast_local_provider;
                self.models.planner_model = self.models.fast_local_model.clone();
            }
            self.models.decider_spec = "local".into();
            if self.voice.stt_provider != "whisper-local" && self.voice.stt_provider != "offline" {
                self.voice.stt_provider = "whisper-local".into();
            }
            if self.voice.tts_engine != "system" {
                self.voice.tts_engine = "system".into();
            }
        }
    }

    /// Validates an HTTP/HTTPS endpoint URL against cleartext & credential-leak rules.
    pub fn validate_endpoint_url(raw: &str, allow_insecure_remote_http: bool, local_only: bool) -> Result<Url> {
        let url = Url::parse(raw).with_context(|| format!("invalid endpoint URL: {raw}"))?;
        if !url.username().is_empty() || url.password().is_some() {
            bail!("endpoint URL must not contain embedded userinfo credentials");
        }
        let host = url.host_str().ok_or_else(|| anyhow::anyhow!("endpoint URL missing host"))?;
        let is_loopback = is_loopback_host(host);
        if local_only && !is_loopback {
            bail!("Local-Only privacy mode blocks non-loopback endpoint host: {host}");
        }
        match url.scheme() {
            "https" => Ok(url),
            "http" if is_loopback || allow_insecure_remote_http => Ok(url),
            "http" => bail!("cleartext http:// is refused for non-loopback host {host}"),
            other => bail!("unsupported endpoint scheme: {other}"),
        }
    }

    pub fn effective_base_url(&self, provider: ProviderKind) -> String {
        let key = format!("{provider:?}").to_ascii_lowercase();
        self.models
            .base_urls
            .get(&key)
            .cloned()
            .unwrap_or_else(|| provider.default_base_url().to_string())
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim_matches(|c| c == '[' || c == ']');
    if trimmed.eq_ignore_ascii_case("localhost") || trimmed == "::1" {
        return true;
    }
    if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        return ip.is_loopback();
    }
    false
}

/// Strict literal loopback IP check (rejects even "localhost" DNS resolution, matching Freefall whisper-local rule).
pub fn is_strict_loopback_ip(host: &str) -> bool {
    let trimmed = host.trim_matches(|c| c == '[' || c == ']');
    trimmed
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_only_mode_blocks_cloud_egress_and_forces_local_decider() {
        let mut cfg = DriveSkyConfig::default();
        cfg.models.planner_provider = ProviderKind::OpenAi;
        cfg.models.decider_spec = "openai:gpt-4o-mini".into();
        cfg.voice.stt_provider = "openai".into();
        cfg.voice.tts_engine = "openai".into();
        cfg.privacy.local_only_mode = true;
        cfg.enforce_invariants();

        assert!(cfg.models.planner_provider.is_local());
        assert_eq!(cfg.models.decider_spec, "local");
        assert_eq!(cfg.voice.stt_provider, "whisper-local");
        assert_eq!(cfg.voice.tts_engine, "system");
        assert!(DriveSkyConfig::validate_endpoint_url("https://api.openai.com/v1", false, true).is_err());
        assert!(DriveSkyConfig::validate_endpoint_url("http://127.0.0.1:11434/v1", false, true).is_ok());
    }

    #[test]
    fn endpoint_validation_rejects_cleartext_remote_and_userinfo() {
        assert!(DriveSkyConfig::validate_endpoint_url("http://example.com/v1", false, false).is_err());
        assert!(DriveSkyConfig::validate_endpoint_url("https://user:pass@api.openai.com/v1", false, false).is_err());
        assert!(DriveSkyConfig::validate_endpoint_url("https://api.openai.com/v1", false, false).is_ok());
        assert!(is_strict_loopback_ip("127.0.0.1"));
        assert!(is_strict_loopback_ip("::1"));
        assert!(!is_strict_loopback_ip("localhost"));
    }

    #[test]
    fn self_dev_always_requires_user_approval() {
        let mut cfg = DriveSkyConfig::default();
        cfg.learning.self_dev_require_approval = false;
        cfg.enforce_invariants();
        assert!(cfg.learning.self_dev_require_approval);
    }
}
