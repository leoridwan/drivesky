use drivesky_core::{CoordinateSpace, ProviderKind};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc::UnboundedSender;

/// Classification of a user task for complexity-based model routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskComplexity {
    /// Zero-LLM deterministic instant command (scroll, tab, undo, quoted type, etc.).
    Instant,
    /// Single-step visual check or simple local UI action suited for a fast local model.
    Simple,
    /// Multi-step desktop automation requiring solid vision + planning.
    #[default]
    Standard,
    /// Deep reasoning, complex multi-app orchestration, debugging, or coding workflows.
    Complex,
}

/// Request payload sent to an LLM provider for planning or visual assistance.
#[derive(Debug, Clone)]
pub struct PlanRequest {
    pub system_prompt: String,
    pub user_message: String,
    pub image_jpeg: Option<Vec<u8>>,
    pub max_tokens: u32,
    pub coordinate_space: CoordinateSpace,
    pub temperature: f32,
}

impl Default for PlanRequest {
    fn default() -> Self {
        Self {
            system_prompt: String::new(),
            user_message: String::new(),
            image_jpeg: None,
            max_tokens: 800,
            coordinate_space: CoordinateSpace::Pixels,
            temperature: 0.2,
        }
    }
}

impl PlanRequest {
    pub fn new(system_prompt: impl Into<String>, user_message: impl Into<String>) -> Self {
        Self {
            system_prompt: system_prompt.into(),
            user_message: user_message.into(),
            ..Self::default()
        }
    }

    pub fn with_image(mut self, jpeg_bytes: Vec<u8>) -> Self {
        if !jpeg_bytes.is_empty() {
            self.image_jpeg = Some(jpeg_bytes);
        }
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = max_tokens.max(1);
        self
    }

    pub fn with_coordinate_space(mut self, coordinate_space: CoordinateSpace) -> Self {
        self.coordinate_space = coordinate_space;
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = temperature.clamp(0.0, 2.0);
        self
    }
}

/// Complete response returned from a provider planning call.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProviderResponse {
    pub text: String,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub latency_ms: u64,
    pub ttft_ms: u64,
    pub estimated_cost_usd: f64,
    pub provider_label: String,
}

/// Result of a reasoning-model-safe provider health check (`ping()`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderHealth {
    pub ok: bool,
    pub latency_ms: u64,
    pub message: String,
    pub model: String,
}

/// Incremental SSE streaming chunks emitted while a provider generates a response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum StreamChunk {
    TextDelta(String),
    ReasoningDelta(String),
    Done,
}

pub type StreamSender = UnboundedSender<StreamChunk>;

/// Metadata for a discovered local model (Ollama `/api/tags` or LM Studio `/v1/models`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalModelInfo {
    pub id: String,
    pub provider: ProviderKind,
    pub size_bytes: Option<u64>,
    pub supports_vision: bool,
}

/// Errors produced by `ProviderClient`, always scrubbed of secrets.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProviderError {
    #[error("Local-Only privacy mode blocked egress to {provider:?}: {detail}")]
    LocalOnlyBlocked {
        provider: ProviderKind,
        detail: String,
    },
    #[error("invalid endpoint URL: {0}")]
    InvalidEndpoint(String),
    #[error("missing API key for {provider:?} (configure {env_var} in Settings or environment)")]
    MissingApiKey {
        provider: ProviderKind,
        env_var: String,
    },
    #[error("provider HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("provider transport error: {0}")]
    Transport(String),
    #[error("provider response parse error: {0}")]
    Parse(String),
}
