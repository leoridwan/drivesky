use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Operating modes matching and extending Freefall's 4-mode execution model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum OperatingMode {
    /// Plans and previews actions without posting real OS input.
    #[default]
    DryRun,
    /// Acts inside a target application via UIA/AX/child controls without moving the user's pointer.
    Background,
    /// Posts real mouse and keyboard input (requires explicit user consent).
    Drive,
    /// Explains, points, and draws annotations on screen; refuses all mutating input.
    Guide,
}

impl OperatingMode {
    pub fn label(&self) -> &'static str {
        match self {
            Self::DryRun => "Dry-run",
            Self::Background => "Background",
            Self::Drive => "Drive",
            Self::Guide => "Guide",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::DryRun => "Plans and previews actions safely without touching mouse or keyboard.",
            Self::Background => "Acts inside the target app via Accessibility/UIA; your cursor stays free.",
            Self::Drive => "Controls real mouse and keyboard with paced typing and Esc-Esc emergency stop.",
            Self::Guide => "Explains and draws visual guidance on screen without clicking or typing.",
        }
    }

    pub fn allows_mutating_input(&self) -> bool {
        matches!(self, Self::Background | Self::Drive)
    }
}

/// Screen capture privacy scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureScope {
    FullScreen {
        display_id: Option<u32>,
    },
    PrivateApp {
        app_name: String,
        pid: Option<u32>,
        start_time: Option<u64>,
    },
}

impl Default for CaptureScope {
    fn default() -> Self {
        Self::FullScreen { display_id: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VoiceMode {
    #[default]
    Off,
    PushToTalk,
    Continuous,
}

/// Hardware-truthful microphone state (fixes Freefall #1156, #1182).
/// Never conflated with AI planner idle status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MicState {
    #[default]
    Closed,
    Unavailable {
        reason: String,
    },
    Capturing {
        device_name: String,
        sample_rate: u32,
        rms_dbfs: f32,
        last_frame_ms: u64,
        stalled: bool,
    },
    Error {
        message: String,
    },
}

impl MicState {
    pub fn is_actively_capturing(&self) -> bool {
        matches!(self, Self::Capturing { stalled: false, .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    OpenAi,
    Anthropic,
    Gemini,
    OpenRouter,
    Ollama,
    LmStudio,
    Vllm,
    OpenAiCompatible,
    #[default]
    Demo,
}

impl ProviderKind {
    pub fn is_local(&self) -> bool {
        matches!(self, Self::Ollama | Self::LmStudio | Self::Vllm | Self::Demo)
    }

    pub fn vendor_name(&self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::Gemini => "Google Gemini",
            Self::OpenRouter => "OpenRouter",
            Self::Ollama => "Ollama (Local)",
            Self::LmStudio => "LM Studio (Local)",
            Self::Vllm => "vLLM (Local)",
            Self::OpenAiCompatible => "Custom Endpoint",
            Self::Demo => "Offline Demo",
        }
    }

    pub fn api_key_name(&self) -> &'static str {
        match self {
            Self::OpenAi => "OPENAI_API_KEY",
            Self::Anthropic => "ANTHROPIC_API_KEY",
            Self::Gemini => "GEMINI_API_KEY",
            Self::OpenRouter => "OPENROUTER_API_KEY",
            Self::Ollama => "OLLAMA_API_KEY",
            Self::LmStudio => "LMSTUDIO_API_KEY",
            Self::Vllm => "VLLM_API_KEY",
            Self::OpenAiCompatible => "OPENAI_COMPATIBLE_API_KEY",
            Self::Demo => "",
        }
    }

    pub fn default_base_url(&self) -> &'static str {
        match self {
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::Ollama => "http://127.0.0.1:11434/v1",
            Self::LmStudio => "http://127.0.0.1:1234/v1",
            Self::Vllm => "http://127.0.0.1:8000/v1",
            Self::OpenAiCompatible => "http://127.0.0.1:8080/v1",
            Self::Demo => "local://demo",
        }
    }

    pub fn parse_vendor(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "openai" => Some(Self::OpenAi),
            "anthropic" | "claude" => Some(Self::Anthropic),
            "gemini" | "google" => Some(Self::Gemini),
            "openrouter" => Some(Self::OpenRouter),
            "ollama" => Some(Self::Ollama),
            "lmstudio" | "lm-studio" => Some(Self::LmStudio),
            "vllm" => Some(Self::Vllm),
            "openai-compatible" | "custom" => Some(Self::OpenAiCompatible),
            "demo" | "offline" => Some(Self::Demo),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateSpace {
    #[default]
    Pixels,
    Norm1000,
}

impl CoordinateSpace {
    pub fn for_model(provider: ProviderKind, model: &str) -> Self {
        let lower = model.to_ascii_lowercase();
        match provider {
            ProviderKind::Gemini => Self::Norm1000,
            _ if lower.contains("gemini") || lower.contains("qwen3-vl") || lower.contains("deepseek") => {
                Self::Norm1000
            }
            _ => Self::Pixels,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.x.saturating_add(self.w) && py < self.y.saturating_add(self.h)
    }

    pub fn center(&self) -> (i32, i32) {
        (self.x.saturating_add(self.w / 2), self.y.saturating_add(self.h / 2))
    }

    pub fn is_valid(&self) -> bool {
        self.w > 0 && self.h > 0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    pub is_primary: bool,
    pub bounds: Rect,
    pub work_area: Rect,
    pub scale_factor: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub handle: isize,
    pub pid: u32,
    pub process_start_time: u64,
    pub process_name: String,
    pub friendly_name: String,
    pub title: String,
    pub bounds: Rect,
    pub is_uwp: bool,
    pub is_elevated: bool,
    pub monitor_id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AxElement {
    pub index: u32,
    pub role: String,
    pub title: String,
    pub label: String,
    pub placeholder: String,
    pub automation_id: String,
    /// Always None when `is_password == true` (fail-closed privacy invariant).
    pub value: Option<String>,
    pub enabled: bool,
    pub is_password: bool,
    pub help: String,
    pub ancestor: Option<String>,
    pub dialog: Option<String>,
    pub layer: Option<String>,
    pub rect: Rect,
}

impl AxElement {
    pub fn display_name(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.label.is_empty() {
            &self.label
        } else if !self.placeholder.is_empty() {
            &self.placeholder
        } else {
            &self.automation_id
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedFrame {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub width: u32,
    pub height: u32,
    pub display_id: u32,
    pub region: Rect,
    pub jpeg_bytes: Vec<u8>,
    pub redacted_password_rects: Vec<Rect>,
    pub cursor: Option<(i32, i32)>,
    pub active_app: Option<String>,
    pub capture_backend: String,
}

/// Explicit task status distinguishing NeedsUserInput from Done (fixes Freefall #1164).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Queued,
    Active,
    WaitingConfirmation,
    NeedsUserInput,
    Done,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SixClocks {
    pub see_ms: u64,
    pub send_ms: u64,
    pub think_ms: u64,
    pub act_ms: u64,
    pub app_ms: u64,
    pub check_ms: u64,
    pub waited_confirm_ms: u64,
}

impl SixClocks {
    pub fn active_total_ms(&self) -> u64 {
        self.see_ms
            .saturating_add(self.send_ms)
            .saturating_add(self.think_ms)
            .saturating_add(self.act_ms)
            .saturating_add(self.app_ms)
            .saturating_add(self.check_ms)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskStep {
    pub id: String,
    pub summary: String,
    pub command_line: String,
    pub status: TaskStatus,
    pub duration_ms: u64,
    pub waited_confirm_ms: u64,
    pub safety_verdict: String,
    pub error: Option<String>,
}

/// Persistent UUID task record (fixes Freefall #1159 reconnect ID collisions).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: Uuid,
    pub title: String,
    pub request: String,
    pub mode: OperatingMode,
    pub status: TaskStatus,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub steps: Vec<TaskStep>,
    pub clocks: SixClocks,
    pub provider_used: String,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub estimated_cost_usd: f64,
    pub used_instant_command: bool,
    pub used_cached_workflow: bool,
    pub answer_text: Option<String>,
    pub notes: Vec<String>,
    pub error: Option<String>,
    pub user_corrected: bool,
}

impl TaskRecord {
    pub fn new(request: impl Into<String>, mode: OperatingMode, provider_used: impl Into<String>) -> Self {
        let req = request.into();
        let title = if req.chars().count() > 64 {
            let truncated: String = req.chars().take(61).collect();
            format!("{truncated}...")
        } else {
            req.clone()
        };
        Self {
            id: Uuid::new_v4(),
            title,
            request: req,
            mode,
            status: TaskStatus::Active,
            created_at: Utc::now(),
            finished_at: None,
            steps: Vec::new(),
            clocks: SixClocks::default(),
            provider_used: provider_used.into(),
            tokens_in: 0,
            tokens_out: 0,
            estimated_cost_usd: 0.0,
            used_instant_command: false,
            used_cached_workflow: false,
            answer_text: None,
            notes: Vec::new(),
            error: None,
            user_corrected: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrawAnnotation {
    pub id: String,
    pub kind: String,
    pub x: i32,
    pub y: i32,
    pub x2: Option<i32>,
    pub y2: Option<i32>,
    pub w: Option<i32>,
    pub h: Option<i32>,
    pub points: Vec<(i32, i32)>,
    pub text: Option<String>,
    pub step_num: Option<u32>,
    pub color: String,
    pub width: f32,
    pub keep: bool,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityCategory {
    Task,
    Safety,
    Voice,
    Provider,
    Mcp,
    Learning,
    SelfDev,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityLevel {
    Info,
    Warn,
    Error,
    Security,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityLogEntry {
    pub id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub category: ActivityCategory,
    pub level: ActivityLevel,
    pub summary: String,
    pub detail: Option<String>,
}

impl ActivityLogEntry {
    pub fn new(
        category: ActivityCategory,
        level: ActivityLevel,
        summary: impl Into<String>,
        detail: Option<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            category,
            level,
            summary: summary.into(),
            detail,
        }
    }
}

/// UI localization language (independent from voice/reply language, inspired by Opensky).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiLanguage {
    #[default]
    English,
    /// Bangladeshi Bengali (বাংলা)
    Bangla,
}

impl UiLanguage {
    pub fn label(&self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Bangla => "বাংলা (Bangla)",
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Bangla => "bn-BD",
        }
    }
}

/// Companion HUD visual state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CompanionState {
    #[default]
    Idle,
    Listening,
    Thinking,
    Working,
    WaitingConfirm,
    Paused,
    Error,
    Done,
}
