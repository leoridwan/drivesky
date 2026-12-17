use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use drivesky_core::{DriveSkyConfig, ProviderKind, SecretStore, config::is_loopback_host};
use futures_util::StreamExt;
use serde_json::{Value, json};
use url::Url;

use crate::router::estimate_cost_usd;
use crate::types::{
    LocalModelInfo, PlanRequest, ProviderError, ProviderHealth, ProviderResponse, StreamChunk,
    StreamSender,
};

const OPENROUTER_REFERER: &str = "https://github.com/leoridwan/drivesky";
const OPENROUTER_TITLE: &str = "DriveSky";
const ANTHROPIC_VERSION: &str = "2023-06-01";
/// Reasoning-model-safe ping token budget (fixes Freefall #1235 where 16-20 tokens starved reasoning models).
const PING_MAX_TOKENS: u32 = 128;

/// Multi-provider async HTTP + SSE streaming client with hard Local-Only egress guard,
/// secret scrubbing, loopback proxy bypass, and automatic provider quirk workarounds.
#[derive(Debug, Clone)]
pub struct ProviderClient {
    config: DriveSkyConfig,
    secrets: SecretStore,
}

impl ProviderClient {
    pub fn new(config: DriveSkyConfig, secrets: SecretStore) -> Self {
        Self { config, secrets }
    }

    pub fn from_config(config: DriveSkyConfig) -> Self {
        Self {
            config,
            secrets: SecretStore::default_store(),
        }
    }

    pub fn config(&self) -> &DriveSkyConfig {
        &self.config
    }

    pub fn update_config(&mut self, config: DriveSkyConfig) {
        self.config = config;
    }

    /// Hard Local-Only Egress Guard (fixes Freefall #1220).
    ///
    /// Called before EVERY outbound HTTP call across planning, health pings, and model discovery.
    pub fn check_egress(&self, provider: ProviderKind, raw_url: &str) -> Result<Url, ProviderError> {
        if provider == ProviderKind::Demo {
            return Url::parse("http://127.0.0.1/")
                .map_err(|e| ProviderError::InvalidEndpoint(scrub_error(&e.to_string())));
        }
        if self.config.privacy.local_only_mode && !provider.is_local() {
            return Err(ProviderError::LocalOnlyBlocked {
                provider,
                detail: format!(
                    "cloud provider {} is disabled while Local-Only mode is active",
                    provider.vendor_name()
                ),
            });
        }
        DriveSkyConfig::validate_endpoint_url(
            raw_url,
            self.config.models.allow_insecure_remote_http,
            self.config.privacy.local_only_mode,
        )
        .map_err(|e| {
            let msg = scrub_error(&e.to_string());
            if self.config.privacy.local_only_mode && msg.contains("Local-Only") {
                ProviderError::LocalOnlyBlocked {
                    provider,
                    detail: msg,
                }
            } else {
                ProviderError::InvalidEndpoint(msg)
            }
        })
    }

    fn build_http_client(
        &self,
        url: &Url,
        timeout_secs: u64,
    ) -> Result<reqwest::Client, ProviderError> {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(timeout_secs.clamp(10, 600)))
            .user_agent("DriveSky/0.1");

        // Loopback proxy bypass: never let system HTTP_PROXY/HTTPS_PROXY hijack localhost/127.0.0.1/::1.
        if url.host_str().is_some_and(is_loopback_host) {
            builder = builder.no_proxy();
        }

        builder
            .build()
            .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))
    }

    fn resolve_api_key(&self, provider: ProviderKind, required: bool) -> Result<Option<String>, ProviderError> {
        let key_name = provider.api_key_name();
        if key_name.is_empty() {
            return Ok(None);
        }
        let is_cloud_key = !provider.is_local();
        let found = self
            .secrets
            .resolve(key_name, self.config.privacy.local_only_mode, is_cloud_key)
            .map(|s| s.expose().to_string())
            .filter(|s| !s.trim().is_empty());

        if required && found.is_none() {
            return Err(ProviderError::MissingApiKey {
                provider,
                env_var: key_name.to_string(),
            });
        }
        Ok(found)
    }

    /// Executes a planning request and collects the complete `ProviderResponse`.
    pub async fn plan(
        &self,
        provider: ProviderKind,
        model: &str,
        req: &PlanRequest,
    ) -> Result<ProviderResponse, ProviderError> {
        self.plan_stream(provider, model, req, None).await
    }

    /// Executes a planning request with real-time SSE streaming via `stream_tx`.
    pub async fn plan_stream(
        &self,
        provider: ProviderKind,
        model: &str,
        req: &PlanRequest,
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        if provider == ProviderKind::Demo {
            return Ok(self.run_demo_plan(req, stream_tx));
        }

        if self.config.privacy.local_only_mode && !provider.is_local() {
            return Err(ProviderError::LocalOnlyBlocked {
                provider,
                detail: "cloud planning call refused by Local-Only mode".into(),
            });
        }

        match provider {
            ProviderKind::OpenAi => self.plan_openai(model, req, stream_tx).await,
            ProviderKind::Anthropic => self.plan_anthropic(model, req, stream_tx).await,
            ProviderKind::Gemini => self.plan_gemini(model, req, stream_tx).await,
            ProviderKind::OpenRouter => self.plan_openrouter(model, req, stream_tx).await,
            ProviderKind::Ollama => self.plan_ollama(model, req, stream_tx).await,
            ProviderKind::LmStudio | ProviderKind::Vllm | ProviderKind::OpenAiCompatible => {
                self.plan_openai_compatible(provider, model, req, stream_tx)
                    .await
            }
            ProviderKind::Demo => Ok(self.run_demo_plan(req, stream_tx)),
        }
    }

    /// Reasoning-model-safe health check (fixes Freefall #1235).
    ///
    /// Uses `max_tokens: 128` and treats non-empty `content`, non-empty `reasoning_content`,
    /// OR HTTP 200 completed stream as healthy.
    pub async fn ping(&self, provider: ProviderKind, model: &str) -> ProviderHealth {
        let start = Instant::now();
        if provider == ProviderKind::Demo {
            return ProviderHealth {
                ok: true,
                latency_ms: 0,
                message: "Offline Demo assistant ready".into(),
                model: model.to_string(),
            };
        }

        let base = self.config.effective_base_url(provider);
        if let Err(err) = self.check_egress(provider, &base) {
            return ProviderHealth {
                ok: false,
                latency_ms: start.elapsed().as_millis() as u64,
                message: err.to_string(),
                model: model.to_string(),
            };
        }

        let ping_req = PlanRequest {
            system_prompt: "Reply briefly with OK.".into(),
            user_message: "ping".into(),
            image_jpeg: None,
            max_tokens: PING_MAX_TOKENS,
            coordinate_space: drivesky_core::CoordinateSpace::Pixels,
            temperature: 0.0,
        };

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let res = self.plan_stream(provider, model, &ping_req, Some(tx)).await;
        let latency_ms = start.elapsed().as_millis() as u64;

        let mut saw_reasoning = false;
        while let Ok(chunk) = rx.try_recv() {
            if let StreamChunk::ReasoningDelta(r) = chunk {
                if !r.trim().is_empty() {
                    saw_reasoning = true;
                }
            }
        }

        match res {
            Ok(resp) => {
                let detail = if !resp.text.trim().is_empty() {
                    format!("Connected ({latency_ms}ms)")
                } else if saw_reasoning {
                    format!("Connected (reasoning stream active, {latency_ms}ms)")
                } else {
                    format!("Connected (HTTP 200 stream completed, {latency_ms}ms)")
                };
                ProviderHealth {
                    ok: true,
                    latency_ms,
                    message: detail,
                    model: model.to_string(),
                }
            }
            Err(err) => ProviderHealth {
                ok: false,
                latency_ms,
                message: scrub_error(&err.to_string()),
                model: model.to_string(),
            },
        }
    }

    /// Discovers locally installed Ollama models from `GET {ollama_root}/api/tags`.
    pub async fn list_ollama_models(&self) -> Result<Vec<LocalModelInfo>, ProviderError> {
        let base = self.config.effective_base_url(ProviderKind::Ollama);
        let root = strip_v1_suffix(&base);
        let endpoint = format!("{root}/api/tags");
        let url = self.check_egress(ProviderKind::Ollama, &endpoint)?;
        let client = self.build_http_client(&url, self.config.models.timeout_secs.min(30))?;

        let mut req_builder = client.get(url);
        if let Some(key) = self.resolve_api_key(ProviderKind::Ollama, false)? {
            req_builder = req_builder.bearer_auth(key);
        }

        let resp = req_builder
            .send()
            .await
            .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;

        if !status.is_success() {
            return Err(ProviderError::HttpStatus {
                status: status.as_u16(),
                body: scrub_error(&truncate_err(&body)),
            });
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| ProviderError::Parse(scrub_error(&e.to_string())))?;

        let mut models = Vec::new();
        if let Some(arr) = json.get("models").and_then(Value::as_array) {
            for item in arr {
                if let Some(name) = item
                    .get("name")
                    .or_else(|| item.get("model"))
                    .and_then(Value::as_str)
                {
                    let size_bytes = item.get("size").and_then(Value::as_u64);
                    models.push(LocalModelInfo {
                        id: name.to_string(),
                        provider: ProviderKind::Ollama,
                        size_bytes,
                        supports_vision: model_likely_supports_vision(name),
                    });
                }
            }
        }
        Ok(models)
    }

    /// Discovers loaded LM Studio models from `GET {lmstudio_base}/models`.
    pub async fn list_lmstudio_models(&self) -> Result<Vec<LocalModelInfo>, ProviderError> {
        let base = self.config.effective_base_url(ProviderKind::LmStudio);
        let endpoint = format!("{}/models", base.trim_end_matches('/'));
        let url = self.check_egress(ProviderKind::LmStudio, &endpoint)?;
        let client = self.build_http_client(&url, self.config.models.timeout_secs.min(30))?;

        let mut req_builder = client.get(url);
        if let Some(key) = self.resolve_api_key(ProviderKind::LmStudio, false)? {
            req_builder = req_builder.bearer_auth(key);
        }

        let resp = req_builder
            .send()
            .await
            .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;

        if !status.is_success() {
            return Err(ProviderError::HttpStatus {
                status: status.as_u16(),
                body: scrub_error(&truncate_err(&body)),
            });
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| ProviderError::Parse(scrub_error(&e.to_string())))?;

        let mut models = Vec::new();
        if let Some(arr) = json.get("data").and_then(Value::as_array) {
            for item in arr {
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    models.push(LocalModelInfo {
                        id: id.to_string(),
                        provider: ProviderKind::LmStudio,
                        size_bytes: None,
                        supports_vision: model_likely_supports_vision(id),
                    });
                }
            }
        }
        Ok(models)
    }

    // -------------------------------------------------------------------------
    // OpenAI (/chat/completions & /responses)
    // -------------------------------------------------------------------------
    async fn plan_openai(
        &self,
        model: &str,
        req: &PlanRequest,
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        let base = self.config.effective_base_url(ProviderKind::OpenAi);
        if should_use_openai_responses(&base, model) {
            self.plan_openai_responses(model, req, stream_tx).await
        } else {
            let endpoint = format!("{}/chat/completions", base.trim_end_matches('/'));
            let api_key = self.resolve_api_key(ProviderKind::OpenAi, true)?;
            self.execute_openai_chat_completions(
                ProviderKind::OpenAi,
                &endpoint,
                api_key.as_deref(),
                model,
                req,
                None,
                &[],
                stream_tx,
            )
            .await
        }
    }

    /// Calls OpenAI's `/responses` endpoint with base64 `input_image` and SSE streaming.
    pub async fn plan_openai_responses(
        &self,
        model: &str,
        req: &PlanRequest,
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        let start = Instant::now();
        let base = self.config.effective_base_url(ProviderKind::OpenAi);
        let endpoint = if base.trim_end_matches('/').ends_with("/responses") {
            base.trim_end_matches('/').to_string()
        } else {
            format!("{}/responses", base.trim_end_matches('/'))
        };
        let url = self.check_egress(ProviderKind::OpenAi, &endpoint)?;
        let api_key = self
            .resolve_api_key(ProviderKind::OpenAi, true)?
            .ok_or_else(|| ProviderError::MissingApiKey {
                provider: ProviderKind::OpenAi,
                env_var: ProviderKind::OpenAi.api_key_name().to_string(),
            })?;

        let client = self.build_http_client(&url, self.config.models.timeout_secs)?;

        let mut user_content = Vec::new();
        if let Some(jpeg) = req.image_jpeg.as_ref().filter(|b| !b.is_empty()) {
            let b64 = B64.encode(jpeg);
            user_content.push(json!({
                "type": "input_image",
                "image_url": format!("data:image/jpeg;base64,{b64}")
            }));
        }
        user_content.push(json!({
            "type": "input_text",
            "text": req.user_message
        }));

        let payload = json!({
            "model": model,
            "instructions": req.system_prompt,
            "input": [{
                "role": "user",
                "content": user_content
            }],
            "max_output_tokens": req.max_tokens,
            "stream": true
        });

        let resp = client
            .post(url)
            .bearer_auth(&api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;

        let status = resp.status();
        if !status.is_success() {
            let err_body = resp.text().await.unwrap_or_default();
            return Err(ProviderError::HttpStatus {
                status: status.as_u16(),
                body: scrub_error(&truncate_err(&err_body)),
            });
        }

        let is_sse = is_event_stream_response(&resp);
        let mut full_text = String::new();
        let mut tokens_in = 0u64;
        let mut tokens_out = 0u64;
        let mut ttft_ms = 0u64;

        if is_sse {
            let mut sse = SseLineReader::new();
            let mut byte_stream = resp.bytes_stream();
            while let Some(chunk_res) = byte_stream.next().await {
                let bytes = chunk_res
                    .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;
                for data in sse.push_bytes(&bytes) {
                    if data == "[DONE]" {
                        break;
                    }
                    if let Ok(ev) = serde_json::from_str::<Value>(&data) {
                        let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
                        if ev_type == "response.output_text.delta" {
                            if let Some(delta) = ev.get("delta").and_then(Value::as_str) {
                                if !delta.is_empty() {
                                    if ttft_ms == 0 {
                                        ttft_ms = start.elapsed().as_millis() as u64;
                                    }
                                    full_text.push_str(delta);
                                    send_chunk(&stream_tx, StreamChunk::TextDelta(delta.to_string()));
                                }
                            }
                        } else if ev_type == "response.reasoning_summary_text.delta" {
                            if let Some(delta) = ev.get("delta").and_then(Value::as_str) {
                                if !delta.is_empty() {
                                    if ttft_ms == 0 {
                                        ttft_ms = start.elapsed().as_millis() as u64;
                                    }
                                    send_chunk(
                                        &stream_tx,
                                        StreamChunk::ReasoningDelta(delta.to_string()),
                                    );
                                }
                            }
                        } else if ev_type == "response.completed" {
                            if let Some(usage) = ev.pointer("/response/usage") {
                                tokens_in = usage
                                    .get("input_tokens")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(tokens_in);
                                tokens_out = usage
                                    .get("output_tokens")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(tokens_out);
                            }
                        }
                    }
                }
            }
        } else {
            let body = resp
                .text()
                .await
                .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;
            if let Ok(json) = serde_json::from_str::<Value>(&body) {
                if let Some(txt) = json.get("output_text").and_then(Value::as_str) {
                    full_text.push_str(txt);
                } else if let Some(outputs) = json.get("output").and_then(Value::as_array) {
                    for out in outputs {
                        if let Some(parts) = out.get("content").and_then(Value::as_array) {
                            for p in parts {
                                if let Some(t) = p.get("text").and_then(Value::as_str) {
                                    full_text.push_str(t);
                                }
                            }
                        }
                    }
                }
                if !full_text.is_empty() {
                    ttft_ms = start.elapsed().as_millis() as u64;
                    send_chunk(&stream_tx, StreamChunk::TextDelta(full_text.clone()));
                }
                if let Some(usage) = json.get("usage") {
                    tokens_in = usage.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                    tokens_out = usage.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                }
            }
        }

        send_chunk(&stream_tx, StreamChunk::Done);
        let latency_ms = start.elapsed().as_millis() as u64;
        if ttft_ms == 0 {
            ttft_ms = latency_ms;
        }
        Ok(ProviderResponse {
            estimated_cost_usd: estimate_cost_usd(ProviderKind::OpenAi, model, tokens_in, tokens_out),
            text: full_text,
            tokens_in,
            tokens_out,
            latency_ms,
            ttft_ms,
            provider_label: format!("openai:{model}"),
        })
    }

    // -------------------------------------------------------------------------
    // Anthropic (POST {base}/messages, image block before text, SSE content_block_delta)
    // -------------------------------------------------------------------------
    async fn plan_anthropic(
        &self,
        model: &str,
        req: &PlanRequest,
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        let start = Instant::now();
        let base = self.config.effective_base_url(ProviderKind::Anthropic);
        let endpoint = format!("{}/messages", base.trim_end_matches('/'));
        let url = self.check_egress(ProviderKind::Anthropic, &endpoint)?;
        let api_key = self
            .resolve_api_key(ProviderKind::Anthropic, true)?
            .ok_or_else(|| ProviderError::MissingApiKey {
                provider: ProviderKind::Anthropic,
                env_var: ProviderKind::Anthropic.api_key_name().to_string(),
            })?;

        let client = self.build_http_client(&url, self.config.models.timeout_secs)?;

        // Anthropic best practice & contract: base64 image block BEFORE text block.
        let mut content_blocks = Vec::new();
        if let Some(jpeg) = req.image_jpeg.as_ref().filter(|b| !b.is_empty()) {
            content_blocks.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": "image/jpeg",
                    "data": B64.encode(jpeg)
                }
            }));
        }
        content_blocks.push(json!({
            "type": "text",
            "text": req.user_message
        }));

        let mut payload = json!({
            "model": model,
            "max_tokens": req.max_tokens,
            "temperature": req.temperature,
            "stream": true,
            "messages": [{
                "role": "user",
                "content": content_blocks
            }]
        });
        if !req.system_prompt.trim().is_empty() {
            payload["system"] = json!(req.system_prompt);
        }

        let resp = client
            .post(url)
            .header("x-api-key", &api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;

        let status = resp.status();
        if !status.is_success() {
            let err_body = resp.text().await.unwrap_or_default();
            return Err(ProviderError::HttpStatus {
                status: status.as_u16(),
                body: scrub_error(&truncate_err(&err_body)),
            });
        }

        let is_sse = is_event_stream_response(&resp);
        let mut full_text = String::new();
        let mut tokens_in = 0u64;
        let mut tokens_out = 0u64;
        let mut ttft_ms = 0u64;

        if is_sse {
            let mut sse = SseLineReader::new();
            let mut byte_stream = resp.bytes_stream();
            while let Some(chunk_res) = byte_stream.next().await {
                let bytes = chunk_res
                    .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;
                for data in sse.push_bytes(&bytes) {
                    if let Ok(ev) = serde_json::from_str::<Value>(&data) {
                        match ev.get("type").and_then(Value::as_str).unwrap_or("") {
                            "message_start" => {
                                if let Some(u) = ev.pointer("/message/usage") {
                                    tokens_in = u
                                        .get("input_tokens")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(tokens_in);
                                }
                            }
                            "content_block_delta" => {
                                if let Some(delta) = ev.get("delta") {
                                    let dtype =
                                        delta.get("type").and_then(Value::as_str).unwrap_or("");
                                    if dtype == "text_delta" {
                                        if let Some(txt) = delta.get("text").and_then(Value::as_str)
                                        {
                                            if !txt.is_empty() {
                                                if ttft_ms == 0 {
                                                    ttft_ms = start.elapsed().as_millis() as u64;
                                                }
                                                full_text.push_str(txt);
                                                send_chunk(
                                                    &stream_tx,
                                                    StreamChunk::TextDelta(txt.to_string()),
                                                );
                                            }
                                        }
                                    } else if dtype == "thinking_delta" {
                                        if let Some(th) =
                                            delta.get("thinking").and_then(Value::as_str)
                                        {
                                            if !th.is_empty() {
                                                if ttft_ms == 0 {
                                                    ttft_ms = start.elapsed().as_millis() as u64;
                                                }
                                                send_chunk(
                                                    &stream_tx,
                                                    StreamChunk::ReasoningDelta(th.to_string()),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                            "message_delta" => {
                                if let Some(u) = ev.get("usage") {
                                    tokens_out = u
                                        .get("output_tokens")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(tokens_out);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        } else {
            let body = resp
                .text()
                .await
                .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;
            if let Ok(json) = serde_json::from_str::<Value>(&body) {
                if let Some(arr) = json.get("content").and_then(Value::as_array) {
                    for block in arr {
                        if let Some(t) = block.get("text").and_then(Value::as_str) {
                            full_text.push_str(t);
                        }
                    }
                }
                if !full_text.is_empty() {
                    ttft_ms = start.elapsed().as_millis() as u64;
                    send_chunk(&stream_tx, StreamChunk::TextDelta(full_text.clone()));
                }
                if let Some(u) = json.get("usage") {
                    tokens_in = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                    tokens_out = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                }
            }
        }

        send_chunk(&stream_tx, StreamChunk::Done);
        let latency_ms = start.elapsed().as_millis() as u64;
        if ttft_ms == 0 {
            ttft_ms = latency_ms;
        }
        Ok(ProviderResponse {
            estimated_cost_usd: estimate_cost_usd(
                ProviderKind::Anthropic,
                model,
                tokens_in,
                tokens_out,
            ),
            text: full_text,
            tokens_in,
            tokens_out,
            latency_ms,
            ttft_ms,
            provider_label: format!("anthropic:{model}"),
        })
    }

    // -------------------------------------------------------------------------
    // Gemini (streamGenerateContent?alt=sse, x-goog-api-key, auto thinkingConfig + 400 retry, fixes #1226)
    // -------------------------------------------------------------------------
    async fn plan_gemini(
        &self,
        model: &str,
        req: &PlanRequest,
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        let include_thinking = model_likely_gemini_thinking(model);
        match self
            .execute_gemini_once(model, req, include_thinking, stream_tx.clone())
            .await
        {
            Ok(resp) => Ok(resp),
            Err(ProviderError::HttpStatus { status: 400, .. }) if include_thinking => {
                // Fixes Freefall #1226: automatic retry without `thinkingConfig` when model rejects it with HTTP 400.
                tracing::warn!(
                    model,
                    "Gemini returned HTTP 400 with thinkingConfig; retrying once without thinkingConfig"
                );
                self.execute_gemini_once(model, req, false, stream_tx).await
            }
            Err(e) => Err(e),
        }
    }

    async fn execute_gemini_once(
        &self,
        model: &str,
        req: &PlanRequest,
        with_thinking_config: bool,
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        let start = Instant::now();
        let base = self.config.effective_base_url(ProviderKind::Gemini);
        let endpoint = format!(
            "{}/models/{}:streamGenerateContent?alt=sse",
            base.trim_end_matches('/'),
            model
        );
        let url = self.check_egress(ProviderKind::Gemini, &endpoint)?;
        let api_key = self
            .resolve_api_key(ProviderKind::Gemini, true)?
            .ok_or_else(|| ProviderError::MissingApiKey {
                provider: ProviderKind::Gemini,
                env_var: ProviderKind::Gemini.api_key_name().to_string(),
            })?;

        let client = self.build_http_client(&url, self.config.models.timeout_secs)?;

        let mut parts = Vec::new();
        if let Some(jpeg) = req.image_jpeg.as_ref().filter(|b| !b.is_empty()) {
            parts.push(json!({
                "inline_data": {
                    "mime_type": "image/jpeg",
                    "data": B64.encode(jpeg)
                }
            }));
        }
        parts.push(json!({ "text": req.user_message }));

        let mut gen_cfg = json!({
            "maxOutputTokens": req.max_tokens,
            "temperature": req.temperature
        });
        if with_thinking_config {
            gen_cfg["thinkingConfig"] = json!({ "thinkingBudget": 0 });
        }

        let mut payload = json!({
            "contents": [{
                "role": "user",
                "parts": parts
            }],
            "generationConfig": gen_cfg
        });
        if !req.system_prompt.trim().is_empty() {
            payload["system_instruction"] = json!({
                "parts": [{ "text": req.system_prompt }]
            });
        }

        let resp = client
            .post(url)
            .header("x-goog-api-key", &api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;

        let status = resp.status();
        if !status.is_success() {
            let err_body = resp.text().await.unwrap_or_default();
            return Err(ProviderError::HttpStatus {
                status: status.as_u16(),
                body: scrub_error(&truncate_err(&err_body)),
            });
        }

        let is_sse = is_event_stream_response(&resp);
        let mut full_text = String::new();
        let mut tokens_in = 0u64;
        let mut tokens_out = 0u64;
        let mut ttft_ms = 0u64;

        let mut process_gemini_json = |val: &Value| {
            if let Some(candidates) = val.get("candidates").and_then(Value::as_array) {
                for cand in candidates {
                    if let Some(c_parts) = cand.pointer("/content/parts").and_then(Value::as_array)
                    {
                        for p in c_parts {
                            if let Some(txt) = p.get("text").and_then(Value::as_str) {
                                if !txt.is_empty() {
                                    if ttft_ms == 0 {
                                        ttft_ms = start.elapsed().as_millis() as u64;
                                    }
                                    if p.get("thought").and_then(Value::as_bool).unwrap_or(false) {
                                        send_chunk(
                                            &stream_tx,
                                            StreamChunk::ReasoningDelta(txt.to_string()),
                                        );
                                    } else {
                                        full_text.push_str(txt);
                                        send_chunk(
                                            &stream_tx,
                                            StreamChunk::TextDelta(txt.to_string()),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(usage) = val.get("usageMetadata") {
                tokens_in = usage
                    .get("promptTokenCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(tokens_in);
                tokens_out = usage
                    .get("candidatesTokenCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(tokens_out);
            }
        };

        if is_sse {
            let mut sse = SseLineReader::new();
            let mut byte_stream = resp.bytes_stream();
            while let Some(chunk_res) = byte_stream.next().await {
                let bytes = chunk_res
                    .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;
                for data in sse.push_bytes(&bytes) {
                    if let Ok(val) = serde_json::from_str::<Value>(&data) {
                        process_gemini_json(&val);
                    }
                }
            }
        } else {
            let body = resp
                .text()
                .await
                .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;
            if let Ok(val) = serde_json::from_str::<Value>(&body) {
                if let Some(arr) = val.as_array() {
                    for item in arr {
                        process_gemini_json(item);
                    }
                } else {
                    process_gemini_json(&val);
                }
            }
        }

        send_chunk(&stream_tx, StreamChunk::Done);
        let latency_ms = start.elapsed().as_millis() as u64;
        if ttft_ms == 0 {
            ttft_ms = latency_ms;
        }
        Ok(ProviderResponse {
            estimated_cost_usd: estimate_cost_usd(
                ProviderKind::Gemini,
                model,
                tokens_in,
                tokens_out,
            ),
            text: full_text,
            tokens_in,
            tokens_out,
            latency_ms,
            ttft_ms,
            provider_label: format!("gemini:{model}"),
        })
    }

    // -------------------------------------------------------------------------
    // OpenRouter (HTTP-Referer, X-Title: DriveSky, reasoning: { enabled: false })
    // -------------------------------------------------------------------------
    async fn plan_openrouter(
        &self,
        model: &str,
        req: &PlanRequest,
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        let base = self.config.effective_base_url(ProviderKind::OpenRouter);
        let endpoint = format!("{}/chat/completions", base.trim_end_matches('/'));
        let api_key = self.resolve_api_key(ProviderKind::OpenRouter, true)?;
        let extra_body = json!({ "reasoning": { "enabled": false } });
        let headers = [
            ("HTTP-Referer", OPENROUTER_REFERER),
            ("X-Title", OPENROUTER_TITLE),
        ];
        self.execute_openai_chat_completions(
            ProviderKind::OpenRouter,
            &endpoint,
            api_key.as_deref(),
            model,
            req,
            Some(extra_body),
            &headers,
            stream_tx,
        )
        .await
    }

    // -------------------------------------------------------------------------
    // Ollama (optional OLLAMA_API_KEY fixing #1276, think: false, Qwen XML 1-time retry fixing #1060)
    // -------------------------------------------------------------------------
    async fn plan_ollama(
        &self,
        model: &str,
        req: &PlanRequest,
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        let base = self.config.effective_base_url(ProviderKind::Ollama);
        let endpoint = format!("{}/chat/completions", base.trim_end_matches('/'));
        // Fixes Freefall #1276: optional OLLAMA_API_KEY Bearer auth for secured/remote/cloud Ollama proxies.
        let api_key = self.resolve_api_key(ProviderKind::Ollama, false)?;
        let extra_body = json!({ "think": false });

        match self
            .execute_openai_chat_completions(
                ProviderKind::Ollama,
                &endpoint,
                api_key.as_deref(),
                model,
                req,
                Some(extra_body),
                &[],
                stream_tx.clone(),
            )
            .await
        {
            Ok(resp) => Ok(resp),
            Err(err) if is_qwen_xml_parse_error(&err) => {
                // Fixes Freefall #1060: automatic 1-time retry on Ollama/Qwen XML syntax/tool-call parser crash.
                tracing::warn!(
                    model,
                    "Ollama returned Qwen XML/tool-call parser error; retrying once with plain-text framing"
                );
                let mut retry_req = req.clone();
                retry_req.system_prompt = format!(
                    "{}\nOutput plain DriveSky DSL lines only. Never emit XML tags or tool_call markup.",
                    req.system_prompt
                );
                self.execute_openai_chat_completions(
                    ProviderKind::Ollama,
                    &endpoint,
                    api_key.as_deref(),
                    model,
                    &retry_req,
                    None,
                    &[],
                    stream_tx,
                )
                .await
            }
            Err(err) => Err(err),
        }
    }

    // -------------------------------------------------------------------------
    // LM Studio / vLLM / OpenAI-Compatible
    // -------------------------------------------------------------------------
    async fn plan_openai_compatible(
        &self,
        provider: ProviderKind,
        model: &str,
        req: &PlanRequest,
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        let base = self.config.effective_base_url(provider);
        let endpoint = format!("{}/chat/completions", base.trim_end_matches('/'));
        let api_key = self.resolve_api_key(provider, false)?;
        self.execute_openai_chat_completions(
            provider,
            &endpoint,
            api_key.as_deref(),
            model,
            req,
            None,
            &[],
            stream_tx,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_openai_chat_completions(
        &self,
        provider: ProviderKind,
        endpoint: &str,
        api_key: Option<&str>,
        model: &str,
        req: &PlanRequest,
        extra_fields: Option<Value>,
        extra_headers: &[(&str, &str)],
        stream_tx: Option<StreamSender>,
    ) -> Result<ProviderResponse, ProviderError> {
        let start = Instant::now();
        let url = self.check_egress(provider, endpoint)?;
        let client = self.build_http_client(&url, self.config.models.timeout_secs)?;

        let mut messages = Vec::new();
        if !req.system_prompt.trim().is_empty() {
            messages.push(json!({
                "role": "system",
                "content": req.system_prompt
            }));
        }

        if let Some(jpeg) = req.image_jpeg.as_ref().filter(|b| !b.is_empty()) {
            let b64 = B64.encode(jpeg);
            messages.push(json!({
                "role": "user",
                "content": [
                    {
                        "type": "image_url",
                        "image_url": {
                            "url": format!("data:image/jpeg;base64,{b64}")
                        }
                    },
                    {
                        "type": "text",
                        "text": req.user_message
                    }
                ]
            }));
        } else {
            messages.push(json!({
                "role": "user",
                "content": req.user_message
            }));
        }

        let mut payload = json!({
            "model": model,
            "messages": messages,
            "max_tokens": req.max_tokens,
            "temperature": req.temperature,
            "stream": true
        });
        if matches!(provider, ProviderKind::OpenAi | ProviderKind::OpenRouter) {
            payload["stream_options"] = json!({ "include_usage": true });
        }
        if let Some(Value::Object(extra_map)) = extra_fields {
            if let Some(obj) = payload.as_object_mut() {
                for (k, v) in extra_map {
                    obj.insert(k, v);
                }
            }
        }

        let mut req_builder = client.post(url).json(&payload);
        if let Some(key) = api_key.filter(|k| !k.trim().is_empty()) {
            req_builder = req_builder.bearer_auth(key);
        }
        for &(hdr, val) in extra_headers {
            req_builder = req_builder.header(hdr, val);
        }

        let resp = req_builder
            .send()
            .await
            .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;

        let status = resp.status();
        if !status.is_success() {
            let err_body = resp.text().await.unwrap_or_default();
            return Err(ProviderError::HttpStatus {
                status: status.as_u16(),
                body: scrub_error(&truncate_err(&err_body)),
            });
        }

        let is_sse = is_event_stream_response(&resp);
        let mut full_text = String::new();
        let mut tokens_in = 0u64;
        let mut tokens_out = 0u64;
        let mut ttft_ms = 0u64;

        if is_sse {
            let mut sse = SseLineReader::new();
            let mut byte_stream = resp.bytes_stream();
            while let Some(chunk_res) = byte_stream.next().await {
                let bytes = chunk_res
                    .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;
                for data in sse.push_bytes(&bytes) {
                    if data == "[DONE]" {
                        break;
                    }
                    if let Ok(val) = serde_json::from_str::<Value>(&data) {
                        // Surface inline stream error objects (e.g. Ollama mid-stream Qwen XML parse error).
                        if let Some(err_obj) = val.get("error") {
                            let err_msg = err_obj
                                .get("message")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| err_obj.to_string());
                            return Err(ProviderError::HttpStatus {
                                status: 500,
                                body: scrub_error(&truncate_err(&err_msg)),
                            });
                        }

                        if let Some(choice) = val
                            .get("choices")
                            .and_then(Value::as_array)
                            .and_then(|arr| arr.first())
                        {
                            if let Some(delta) = choice.get("delta") {
                                if let Some(content) = delta.get("content").and_then(Value::as_str)
                                {
                                    if !content.is_empty() {
                                        if ttft_ms == 0 {
                                            ttft_ms = start.elapsed().as_millis() as u64;
                                        }
                                        full_text.push_str(content);
                                        send_chunk(
                                            &stream_tx,
                                            StreamChunk::TextDelta(content.to_string()),
                                        );
                                    }
                                }
                                if let Some(reasoning) = delta
                                    .get("reasoning_content")
                                    .or_else(|| delta.get("reasoning"))
                                    .and_then(Value::as_str)
                                {
                                    if !reasoning.is_empty() {
                                        if ttft_ms == 0 {
                                            ttft_ms = start.elapsed().as_millis() as u64;
                                        }
                                        send_chunk(
                                            &stream_tx,
                                            StreamChunk::ReasoningDelta(reasoning.to_string()),
                                        );
                                    }
                                }
                            }
                        }

                        if let Some(usage) = val.get("usage") {
                            tokens_in = usage
                                .get("prompt_tokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(tokens_in);
                            tokens_out = usage
                                .get("completion_tokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(tokens_out);
                        }
                    }
                }
            }
        } else {
            let body = resp
                .text()
                .await
                .map_err(|e| ProviderError::Transport(scrub_error(&e.to_string())))?;
            if let Ok(val) = serde_json::from_str::<Value>(&body) {
                if let Some(msg) = val.pointer("/choices/0/message") {
                    if let Some(content) = msg.get("content").and_then(Value::as_str) {
                        if !content.is_empty() {
                            ttft_ms = start.elapsed().as_millis() as u64;
                            full_text.push_str(content);
                            send_chunk(&stream_tx, StreamChunk::TextDelta(content.to_string()));
                        }
                    }
                    if let Some(reasoning) = msg
                        .get("reasoning_content")
                        .or_else(|| msg.get("reasoning"))
                        .and_then(Value::as_str)
                    {
                        if !reasoning.is_empty() {
                            if ttft_ms == 0 {
                                ttft_ms = start.elapsed().as_millis() as u64;
                            }
                            send_chunk(
                                &stream_tx,
                                StreamChunk::ReasoningDelta(reasoning.to_string()),
                            );
                        }
                    }
                }
                if let Some(usage) = val.get("usage") {
                    tokens_in = usage.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
                    tokens_out = usage
                        .get("completion_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                }
            }
        }

        send_chunk(&stream_tx, StreamChunk::Done);
        let latency_ms = start.elapsed().as_millis() as u64;
        if ttft_ms == 0 {
            ttft_ms = latency_ms;
        }
        Ok(ProviderResponse {
            estimated_cost_usd: estimate_cost_usd(provider, model, tokens_in, tokens_out),
            text: full_text,
            tokens_in,
            tokens_out,
            latency_ms,
            ttft_ms,
            provider_label: format!("{}:{model}", provider_slug(provider)),
        })
    }

    // -------------------------------------------------------------------------
    // Offline Demo Assistant (Zero Network Calls, Inspects Prompt / AX Elements / Screen Summary)
    // -------------------------------------------------------------------------
    fn run_demo_plan(
        &self,
        req: &PlanRequest,
        stream_tx: Option<StreamSender>,
    ) -> ProviderResponse {
        let start = Instant::now();
        let plan_text = build_demo_dsl_response(&req.system_prompt, &req.user_message);

        // Stream line-by-line so downstream streaming LineParser behaves identically to live LLMs.
        for line in plan_text.split_inclusive('\n') {
            send_chunk(&stream_tx, StreamChunk::TextDelta(line.to_string()));
        }
        send_chunk(&stream_tx, StreamChunk::Done);

        let latency_ms = start.elapsed().as_millis() as u64;
        let tokens_in = (req.system_prompt.len() + req.user_message.len()) as u64 / 4;
        let tokens_out = plan_text.len() as u64 / 4;
        ProviderResponse {
            text: plan_text,
            tokens_in,
            tokens_out,
            latency_ms,
            ttft_ms: latency_ms,
            estimated_cost_usd: 0.0,
            provider_label: "demo:drivesky-demo".into(),
        }
    }
}

/// Scrubs API keys (`sk-`, `AIza`, Bearer tokens, and key= / header secrets) from error strings.
pub fn scrub_error(raw: &str) -> String {
    let mut out = raw.to_string();

    // Scrub `sk-...` (OpenAI, Anthropic sk-ant-, OpenRouter sk-or-, etc.)
    out = scrub_prefixed_token(&out, "sk-", 6, "[REDACTED_KEY]");
    // Scrub Google Gemini `AIza...` keys
    out = scrub_prefixed_token(&out, "AIza", 8, "[REDACTED_KEY]");
    // Scrub `Bearer <token>` (case-insensitive)
    out = scrub_after_keyword_ci(&out, "bearer ", "[REDACTED_TOKEN]");
    // Scrub `x-api-key: <token>`, `x-goog-api-key: <token>`, `api_key=<token>`, `key=<token>`
    out = scrub_after_keyword_ci(&out, "x-api-key:", "[REDACTED_KEY]");
    out = scrub_after_keyword_ci(&out, "x-goog-api-key:", "[REDACTED_KEY]");
    out = scrub_after_keyword_ci(&out, "api_key=", "[REDACTED_KEY]");
    out = scrub_after_keyword_ci(&out, "api-key=", "[REDACTED_KEY]");
    out = scrub_after_keyword_ci(&out, "?key=", "[REDACTED_KEY]");
    out = scrub_after_keyword_ci(&out, "&key=", "[REDACTED_KEY]");

    out
}

fn scrub_prefixed_token(input: &str, prefix: &str, min_suffix_len: usize, replacement: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        result.push_str(&rest[..idx]);
        let candidate = &rest[idx..];
        let mut end = prefix.len();
        for (rel, ch) in candidate[prefix.len()..].char_indices() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                end = prefix.len() + rel + ch.len_utf8();
            } else {
                break;
            }
        }
        if end - prefix.len() >= min_suffix_len {
            result.push_str(replacement);
            rest = &candidate[end..];
        } else {
            result.push_str(prefix);
            rest = &candidate[prefix.len()..];
        }
    }
    result.push_str(rest);
    result
}

fn scrub_after_keyword_ci(input: &str, keyword_lower: &str, replacement: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut result = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(keyword_lower) {
        let match_start = pos + rel;
        let after_kw = match_start + keyword_lower.len();
        result.push_str(&input[pos..after_kw]);

        // Preserve any optional whitespace immediately after `:` or `=`
        let mut tok_start = after_kw;
        while tok_start < input.len() && input.as_bytes()[tok_start] == b' ' {
            result.push(' ');
            tok_start += 1;
        }
        let mut tok_end = tok_start;
        while tok_end < input.len() {
            let b = input.as_bytes()[tok_end];
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+' | b'/' | b'=') {
                tok_end += 1;
            } else {
                break;
            }
        }
        if tok_end > tok_start {
            result.push_str(replacement);
            pos = tok_end;
        } else {
            pos = tok_start;
        }
    }
    result.push_str(&input[pos..]);
    result
}

fn send_chunk(tx: &Option<StreamSender>, chunk: StreamChunk) {
    if let Some(sender) = tx {
        let _ = sender.send(chunk);
    }
}

fn is_event_stream_response(resp: &reqwest::Response) -> bool {
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"))
}

fn truncate_err(body: &str) -> String {
    if body.chars().count() > 600 {
        let cut: String = body.chars().take(600).collect();
        format!("{cut}...")
    } else {
        body.to_string()
    }
}

fn strip_v1_suffix(base: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    trimmed
        .strip_suffix("/v1")
        .unwrap_or(trimmed)
        .to_string()
}

fn provider_slug(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::OpenAi => "openai",
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::Gemini => "gemini",
        ProviderKind::OpenRouter => "openrouter",
        ProviderKind::Ollama => "ollama",
        ProviderKind::LmStudio => "lmstudio",
        ProviderKind::Vllm => "vllm",
        ProviderKind::OpenAiCompatible => "openai-compatible",
        ProviderKind::Demo => "demo",
    }
}

fn should_use_openai_responses(base_url: &str, model: &str) -> bool {
    let base_lower = base_url.trim_end_matches('/').to_ascii_lowercase();
    if base_lower.ends_with("/responses") {
        return true;
    }
    let m = model.to_ascii_lowercase();
    m.starts_with("gpt-5-pro") || m.starts_with("o3-pro") || m.contains("codex")
}

fn model_likely_gemini_thinking(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.contains("2.5") || m.contains("gemini-3") || m.contains("thinking")
}

fn model_likely_supports_vision(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    [
        "vl",
        "vision",
        "llava",
        "minicpm-v",
        "moondream",
        "pixtral",
        "gemma3",
        "gemma-3",
        "bakllava",
        "internvl",
        "cogvlm",
        "molmo",
    ]
    .iter()
    .any(|kw| m.contains(kw))
}

fn is_qwen_xml_parse_error(err: &ProviderError) -> bool {
    let msg = match err {
        ProviderError::HttpStatus { status, body } if *status == 400 || *status == 500 => {
            body.to_ascii_lowercase()
        }
        ProviderError::Parse(body) => body.to_ascii_lowercase(),
        _ => return false,
    };
    [
        "error parsing tool call",
        "xml",
        "tool_call",
        "invalid character '<'",
        "unexpected token '<'",
        "failed to parse tool",
    ]
    .iter()
    .any(|sig| msg.contains(sig))
}

/// Incremental SSE (`data: ...`) frame parser handling chunk boundaries and `\r\n` / `\n`.
struct SseLineReader {
    buf: String,
    current_data: Vec<String>,
}

impl SseLineReader {
    fn new() -> Self {
        Self {
            buf: String::new(),
            current_data: Vec::new(),
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.push_str(&String::from_utf8_lossy(bytes));
        let mut events = Vec::new();

        while let Some(pos) = self.buf.find('\n') {
            let line = self.buf[..pos].trim_end_matches('\r').to_string();
            self.buf.drain(..=pos);

            if line.is_empty() {
                if !self.current_data.is_empty() {
                    events.push(self.current_data.join("\n"));
                    self.current_data.clear();
                }
            } else if let Some(rest) = line.strip_prefix("data:") {
                self.current_data.push(rest.trim_start().to_string());
            }
        }
        events
    }
}

#[derive(Debug)]
struct ParsedDemoElement {
    index: u32,
    label: String,
    coords: Option<(i32, i32)>,
}

/// Rich offline Demo assistant that inspects prompt context, active app, AX elements,
/// operating mode, and user request to output genuinely helpful DriveSky DSL plans.
fn build_demo_dsl_response(system_prompt: &str, user_message: &str) -> String {
    let sys_lower = system_prompt.to_ascii_lowercase();
    let guide_mode = sys_lower.contains("mode: guide")
        || sys_lower.contains("guide mode")
        || user_message.to_ascii_lowercase().contains("mode: guide");

    // Extract active app & AX elements if present in structured context.
    let active_app = extract_context_field(user_message, "Active app:")
        .or_else(|| extract_context_field(user_message, "Window:"));
    let user_goal = extract_context_field(user_message, "User request:")
        .or_else(|| extract_context_field(user_message, "Request:"))
        .unwrap_or_else(|| user_message.trim().to_string());
    let goal_lower = user_goal.to_ascii_lowercase();
    let ax_elements = extract_demo_ax_elements(user_message);

    // 1. Screen explanation / summary / help questions
    if goal_lower.contains("what") && (goal_lower.contains("screen") || goal_lower.contains("see") || goal_lower.contains("window"))
        || goal_lower.contains("explain")
        || goal_lower.contains("describe")
        || goal_lower.contains("help")
    {
        let app_desc = active_app.as_deref().unwrap_or("your current desktop");
        let elem_summary = if ax_elements.is_empty() {
            "No accessibility elements were listed in the prompt snapshot.".to_string()
        } else {
            let names: Vec<String> = ax_elements
                .iter()
                .take(4)
                .map(|e| format!("[{}] {}", e.index, e.label))
                .collect();
            format!("Detected UI controls: {}.", names.join(", "))
        };
        let mut lines = Vec::new();
        if let Some(first) = ax_elements.first() {
            lines.push(format!("el_point {} \"{}\"", first.index, sanitize_demo_quote(&first.label)));
        }
        lines.push(format!(
            "draw answer \"Offline Demo: viewing {}. {} Configure Ollama or a cloud API key in Settings for live vision planning.\"",
            sanitize_demo_quote(app_desc),
            sanitize_demo_quote(&elem_summary)
        ));
        lines.push(format!(
            "say Offline Demo inspected {app_desc}. {elem_summary}"
        ));
        lines.push("done Explained current screen context in Offline Demo mode".into());
        return lines.join("\n");
    }

    // 2. Match user request against any detected AX element
    if let Some(matched) = find_matching_ax_element(&goal_lower, &ax_elements) {
        let mut lines = Vec::new();
        if guide_mode {
            lines.push(format!(
                "el_point {} \"{}\"",
                matched.index,
                sanitize_demo_quote(&matched.label)
            ));
            if let Some((cx, cy)) = matched.coords {
                lines.push(format!(
                    "draw step 1 {cx} {cy} \"Click {}\"",
                    sanitize_demo_quote(&matched.label)
                ));
            }
            lines.push(format!(
                "draw answer \"Step 1: Click '{}' (element #{}).\"",
                sanitize_demo_quote(&matched.label),
                matched.index
            ));
            lines.push(format!(
                "say Pointed to {} (element #{}) in Guide mode.",
                matched.label, matched.index
            ));
            lines.push(format!("done Guided user to {}", matched.label));
        } else {
            lines.push(format!("el_press {}", matched.index));
            lines.push(format!("say Activated element #{} ({}).", matched.index, matched.label));
            lines.push(format!("done Pressed {}", matched.label));
        }
        return lines.join("\n");
    }

    // 3. Open URL / app request
    if let Some(rest) = goal_lower
        .strip_prefix("open ")
        .or_else(|| goal_lower.strip_prefix("launch "))
    {
        let target = rest.split_whitespace().next().unwrap_or("").trim();
        if !target.is_empty() && !guide_mode {
            let safe_target = if target.contains('.') && !target.contains("://") {
                format!("https://{target}")
            } else {
                target.to_string()
            };
            return format!(
                "open {safe_target}\nsay Opening {safe_target} (Offline Demo plan).\ndone Planned open {safe_target}"
            );
        }
    }

    // 4. Scroll request
    if goal_lower.contains("scroll down") {
        return if guide_mode {
            "draw answer \"Scroll down using your mouse wheel or Page Down key.\"\nsay Scroll down to view more content.\ndone Provided scroll guidance".into()
        } else {
            "scroll 640 360 0 360\nsay Scrolled down (Offline Demo plan).\ndone Scrolled down".into()
        };
    }
    if goal_lower.contains("scroll up") {
        return if guide_mode {
            "draw answer \"Scroll up using your mouse wheel or Page Up key.\"\nsay Scroll up to return to the top.\ndone Provided scroll guidance".into()
        } else {
            "scroll 640 360 0 -360\nsay Scrolled up (Offline Demo plan).\ndone Scrolled up".into()
        };
    }

    // 5. General helpful offline fallback
    let app_note = active_app
        .map(|a| format!(" while viewing {a}"))
        .unwrap_or_default();
    format!(
        "draw answer \"Offline Demo mode received: '{}'{}. Connect Ollama locally or add an API key in Settings to run full vision automation.\"\nsay Offline Demo planned a safe preview for your request{}.\ndone Offline Demo preview completed",
        sanitize_demo_quote(&user_goal),
        sanitize_demo_quote(&app_note),
        app_note
    )
}

fn sanitize_demo_quote(s: &str) -> String {
    s.replace('"', "'").replace('\n', " ").trim().to_string()
}

fn extract_context_field(text: &str, prefix: &str) -> Option<String> {
    let prefix_lower = prefix.to_ascii_lowercase();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.to_ascii_lowercase().starts_with(&prefix_lower) {
            let value = trimmed[prefix.len()..].trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn extract_demo_ax_elements(text: &str) -> Vec<ParsedDemoElement> {
    let mut elements = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        let Some(close_bracket) = trimmed.find(']') else {
            continue;
        };
        let Ok(index) = trimmed[1..close_bracket].trim().parse::<u32>() else {
            continue;
        };
        let rest = trimmed[close_bracket + 1..].trim();
        // Extract quoted label if present, otherwise use rest before `(`.
        let label = if let Some(q1) = rest.find('"') {
            let after_q1 = &rest[q1 + 1..];
            if let Some(q2) = after_q1.find('"') {
                after_q1[..q2].trim().to_string()
            } else {
                rest.to_string()
            }
        } else {
            rest.split('(').next().unwrap_or(rest).trim().to_string()
        };
        let coords = extract_paren_coords(rest);
        if !label.is_empty() {
            elements.push(ParsedDemoElement {
                index,
                label,
                coords,
            });
        }
    }
    elements
}

fn extract_paren_coords(s: &str) -> Option<(i32, i32)> {
    let start = s.rfind('(')?;
    let end = s[start..].find(')')? + start;
    let inner = &s[start + 1..end];
    let mut parts = inner.split(',');
    let x = parts.next()?.trim().parse::<i32>().ok()?;
    let y = parts.next()?.trim().parse::<i32>().ok()?;
    Some((x, y))
}

fn find_matching_ax_element<'a>(
    goal_lower: &str,
    elements: &'a [ParsedDemoElement],
) -> Option<&'a ParsedDemoElement> {
    elements.iter().find(|el| {
        let l = el.label.to_ascii_lowercase();
        l.len() >= 2 && goal_lower.contains(&l)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_server<F>(handler: F) -> String
    where
        F: Fn(String, usize) -> (u16, &'static str, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = std::sync::Arc::new(handler);
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let h = handler.clone();
                let c = counter.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let mut expected_total: Option<usize> = None;
                    loop {
                        let read_res = tokio::time::timeout(
                            Duration::from_secs(2),
                            socket.read(&mut buf),
                        )
                        .await;
                        let n = match read_res {
                            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                            Ok(Ok(n)) => n,
                        };
                        raw.extend_from_slice(&buf[..n]);
                        if expected_total.is_none() {
                            if let Some(hdr_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                let body_start = hdr_end + 4;
                                let hdr_text = String::from_utf8_lossy(&raw[..hdr_end]);
                                let content_len = hdr_text
                                    .lines()
                                    .find_map(|line| {
                                        let (k, v) = line.split_once(':')?;
                                        if k.trim().eq_ignore_ascii_case("content-length") {
                                            v.trim().parse::<usize>().ok()
                                        } else {
                                            None
                                        }
                                    })
                                    .unwrap_or(0);
                                expected_total = Some(body_start + content_len);
                            }
                        }
                        if let Some(total) = expected_total {
                            if raw.len() >= total {
                                break;
                            }
                        }
                    }
                    let req_str = String::from_utf8_lossy(&raw).to_string();
                    let call_idx = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let (status, content_type, body) = h(req_str, call_idx);
                    let status_text = match status {
                        200 => "OK",
                        400 => "Bad Request",
                        500 => "Internal Server Error",
                        _ => "Error",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {status_text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        format!("http://127.0.0.1:{}", addr.port())
    }

    fn temp_secrets() -> (SecretStore, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "drivesky_providers_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        (SecretStore::new(&dir), dir)
    }

    #[tokio::test]
    async fn fixes_freefall_1220_local_only_mode_hard_blocks_all_cloud_egress() {
        let (secrets, dir) = temp_secrets();
        secrets.set("OPENAI_API_KEY", "sk-secret-openai-12345678").unwrap();
        secrets.set("ANTHROPIC_API_KEY", "sk-ant-secret-12345678").unwrap();

        let mut cfg = DriveSkyConfig::default();
        cfg.privacy.local_only_mode = true;
        let client = ProviderClient::new(cfg, secrets);

        let req = PlanRequest::new("system", "hello");
        assert!(matches!(
            client.plan(ProviderKind::OpenAi, "gpt-4o", &req).await,
            Err(ProviderError::LocalOnlyBlocked { .. })
        ));
        assert!(matches!(
            client.plan(ProviderKind::Anthropic, "claude-sonnet-4", &req).await,
            Err(ProviderError::LocalOnlyBlocked { .. })
        ));
        assert!(matches!(
            client.plan(ProviderKind::Gemini, "gemini-2.5-flash", &req).await,
            Err(ProviderError::LocalOnlyBlocked { .. })
        ));
        assert!(matches!(
            client.plan(ProviderKind::OpenRouter, "openai/gpt-4o", &req).await,
            Err(ProviderError::LocalOnlyBlocked { .. })
        ));

        // Ping must also refuse cloud providers in Local-Only mode
        let health = client.ping(ProviderKind::OpenAi, "gpt-4o").await;
        assert!(!health.ok);
        assert!(health.message.contains("Local-Only"));

        // Demo still works offline in Local-Only mode
        let demo = client.plan(ProviderKind::Demo, "drivesky-demo", &req).await.unwrap();
        assert!(!demo.text.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scrub_error_redacts_api_keys_and_bearer_tokens() {
        let leaked = "HTTP 401 failed with Bearer eyJhbGciOi.secret.token key=AIzaSyA1234567890abcdef and sk-proj-9876543210abcdef x-api-key: sk-ant-1122334455";
        let scrubbed = scrub_error(leaked);
        assert!(!scrubbed.contains("sk-proj-9876543210abcdef"));
        assert!(!scrubbed.contains("sk-ant-1122334455"));
        assert!(!scrubbed.contains("AIzaSyA1234567890abcdef"));
        assert!(!scrubbed.contains("eyJhbGciOi.secret.token"));
        assert!(scrubbed.contains("[REDACTED"));
    }

    #[tokio::test]
    async fn fixes_freefall_1226_gemini_retries_without_thinking_config_on_400() {
        let base = spawn_mock_server(|req_str, call_idx| {
            if call_idx == 0 {
                assert!(req_str.contains("thinkingConfig"));
                assert!(req_str.to_ascii_lowercase().contains("x-goog-api-key: aiza-test-key-123456"));
                (
                    400,
                    "application/json",
                    r#"{"error":{"code":400,"message":"thinkingConfig not supported"}}"#.to_string(),
                )
            } else {
                assert!(!req_str.contains("thinkingConfig"));
                let sse = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"say Hello Gemini\\ndone Ok\"}]}}],\"usageMetadata\":{\"promptTokenCount\":20,\"candidatesTokenCount\":10}}\n\n";
                (200, "text/event-stream", sse.to_string())
            }
        })
        .await;

        let (secrets, dir) = temp_secrets();
        secrets.set("GEMINI_API_KEY", "AIza-test-key-123456").unwrap();

        let mut cfg = DriveSkyConfig::default();
        cfg.models.base_urls.insert("gemini".into(), base);
        let client = ProviderClient::new(cfg, secrets);

        let req = PlanRequest::new("sys", "hi").with_image(vec![0xFF, 0xD8, 0xFF]);
        let resp = client
            .plan(ProviderKind::Gemini, "gemini-2.5-flash", &req)
            .await
            .unwrap();
        assert_eq!(resp.text, "say Hello Gemini\ndone Ok");
        assert_eq!(resp.tokens_in, 20);
        assert_eq!(resp.tokens_out, 10);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn fixes_freefall_1276_and_1060_ollama_bearer_auth_and_qwen_xml_retry() {
        let base = spawn_mock_server(|req_str, call_idx| {
            assert!(
                req_str.contains("authorization: Bearer ollama-secret-999")
                    || req_str.contains("Authorization: Bearer ollama-secret-999")
            );
            if call_idx == 0 {
                assert!(req_str.contains("\"think\":false"));
                (
                    500,
                    "application/json",
                    r#"{"error":{"message":"error parsing tool call: invalid character '<' in XML"}}"#
                        .to_string(),
                )
            } else {
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"click 100 200\\ndone Clicked\"}}]}\n\ndata: [DONE]\n\n";
                (200, "text/event-stream", sse.to_string())
            }
        })
        .await;

        let (secrets, dir) = temp_secrets();
        secrets.set("OLLAMA_API_KEY", "ollama-secret-999").unwrap();

        let mut cfg = DriveSkyConfig::default();
        cfg.privacy.local_only_mode = true; // Loopback Ollama MUST still work in Local-Only mode!
        cfg.models
            .base_urls
            .insert("ollama".into(), format!("{base}/v1"));
        let client = ProviderClient::new(cfg, secrets);

        let req = PlanRequest::new("sys", "click submit");
        let resp = client
            .plan(ProviderKind::Ollama, "qwen3:8b", &req)
            .await
            .unwrap();
        assert_eq!(resp.text, "click 100 200\ndone Clicked");
        assert_eq!(resp.estimated_cost_usd, 0.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn fixes_freefall_1235_reasoning_model_safe_ping_accepts_reasoning_content() {
        let base = spawn_mock_server(|req_str, _| {
            assert!(req_str.contains("\"max_tokens\":128"));
            let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Thinking about ping...\"}}]}\n\ndata: [DONE]\n\n";
            (200, "text/event-stream", sse.to_string())
        })
        .await;

        let (secrets, dir) = temp_secrets();
        let mut cfg = DriveSkyConfig::default();
        cfg.models
            .base_urls
            .insert("ollama".into(), format!("{base}/v1"));
        let client = ProviderClient::new(cfg, secrets);

        let health = client.ping(ProviderKind::Ollama, "deepseek-r1:8b").await;
        assert!(health.ok, "reasoning-only SSE stream must report healthy");
        assert!(health.message.contains("reasoning"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn anthropic_sends_image_before_text_and_streams_sse() {
        let base = spawn_mock_server(|req_str, _| {
            assert!(req_str.to_ascii_lowercase().contains("anthropic-version: 2023-06-01"));
            let img_idx = req_str.find("\"type\":\"image\"").expect("image block missing");
            let txt_idx = req_str.find("\"type\":\"text\"").expect("text block missing");
            assert!(img_idx < txt_idx, "Anthropic image block must come before text block");
            let sse = concat!(
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":100}}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"say Hi\\n\"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"done Ok\"}}\n\n",
                "event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":12}}\n\n"
            );
            (200, "text/event-stream", sse.to_string())
        })
        .await;

        let (secrets, dir) = temp_secrets();
        secrets
            .set("ANTHROPIC_API_KEY", "sk-ant-test-123456789")
            .unwrap();
        let mut cfg = DriveSkyConfig::default();
        cfg.models.base_urls.insert("anthropic".into(), base);
        let client = ProviderClient::new(cfg, secrets);

        let req = PlanRequest::new("sys", "hello").with_image(vec![1, 2, 3]);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let resp = client
            .plan_stream(ProviderKind::Anthropic, "claude-sonnet-4-20250514", &req, Some(tx))
            .await
            .unwrap();

        assert_eq!(resp.text, "say Hi\ndone Ok");
        assert_eq!(resp.tokens_in, 100);
        assert_eq!(resp.tokens_out, 12);
        assert!(resp.estimated_cost_usd > 0.0);

        let mut chunks = Vec::new();
        while let Ok(c) = rx.try_recv() {
            chunks.push(c);
        }
        assert!(chunks.contains(&StreamChunk::TextDelta("say Hi\n".into())));
        assert!(chunks.contains(&StreamChunk::Done));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn lists_local_ollama_and_lmstudio_models() {
        let ollama_base = spawn_mock_server(|req_str, _| {
            assert!(req_str.starts_with("GET /api/tags"));
            (
                200,
                "application/json",
                r#"{"models":[{"name":"qwen2.5vl:7b","size":4800000000},{"name":"llama3.2:3b","size":2000000000}]}"#
                    .to_string(),
            )
        })
        .await;

        let lms_base = spawn_mock_server(|req_str, _| {
            assert!(req_str.starts_with("GET /v1/models"));
            (
                200,
                "application/json",
                r#"{"data":[{"id":"qwen2.5-vl-7b-instruct"},{"id":"mistral-7b"}]}"#.to_string(),
            )
        })
        .await;

        let (secrets, dir) = temp_secrets();
        let mut cfg = DriveSkyConfig::default();
        cfg.privacy.local_only_mode = true;
        cfg.models
            .base_urls
            .insert("ollama".into(), format!("{ollama_base}/v1"));
        cfg.models
            .base_urls
            .insert("lmstudio".into(), format!("{lms_base}/v1"));
        let client = ProviderClient::new(cfg, secrets);

        let ollama_models = client.list_ollama_models().await.unwrap();
        assert_eq!(ollama_models.len(), 2);
        assert_eq!(ollama_models[0].id, "qwen2.5vl:7b");
        assert!(ollama_models[0].supports_vision);
        assert!(!ollama_models[1].supports_vision);

        let lms_models = client.list_lmstudio_models().await.unwrap();
        assert_eq!(lms_models.len(), 2);
        assert_eq!(lms_models[0].id, "qwen2.5-vl-7b-instruct");
        assert!(lms_models[0].supports_vision);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn offline_demo_assistant_inspects_ax_elements_and_outputs_valid_dsl() {
        let (secrets, dir) = temp_secrets();
        let client = ProviderClient::new(DriveSkyConfig::default(), secrets);

        let prompt = "Active app: Firefox\nElements:\n[3] button \"Settings\" (1120, 84)\nUser request: click Settings";
        let guide_req = PlanRequest::new("Mode: Guide", prompt);
        let guide_resp = client
            .plan(ProviderKind::Demo, "drivesky-demo", &guide_req)
            .await
            .unwrap();
        assert!(guide_resp.text.contains("el_point 3"));
        assert!(guide_resp.text.contains("draw step 1 1120 84"));

        let drive_req = PlanRequest::new("Mode: Dry-run", prompt);
        let drive_resp = client
            .plan(ProviderKind::Demo, "drivesky-demo", &drive_req)
            .await
            .unwrap();
        assert!(drive_resp.text.contains("el_press 3"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
