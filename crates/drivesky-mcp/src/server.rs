//! DriveSky MCP Server (stdio JSON-RPC + loopback Streamable HTTP with Bearer auth).
//!
//! Exposes all 9 Freefall-parity + DriveSky-enhanced desktop control tools with:
//! - Fail-closed `drivesky_observe` when frames are held or private
//! - Persistent UUID `task_id` on `drivesky_run_task` (fixes Freefall #1159)
//! - Explicit `needs_user_input` vs `done` vs `stopped` in `drivesky_task_status` (fixes Freefall #1164)
//! - Mandatory `SafetyGate` evaluation on `drivesky_act`
//! - Strict `127.0.0.1` loopback HTTP binding with >=32-char constant-time Bearer check
//!   and actionable bind-conflict diagnostics (fixes Freefall #1048).

use std::future::Future;
use std::io::ErrorKind;
use std::pin::Pin;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use drivesky_core::{AxElement, DriveSkyConfig, OperatingMode, TaskStatus};
use drivesky_safety::{SafetyAction, SafetyGate, SafetyVerdict, redact_secrets};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use uuid::Uuid;

use crate::protocol::{
    JsonRpcError, JsonRpcRequest, JsonRpcResponse, MCP_PROTOCOL_VERSION, McpServerInfo,
    McpToolDef, McpToolResult, is_valid_bearer_token, verify_bearer_token_constant_time,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const MAX_HTTP_HEADER_BYTES: usize = 32 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservePayload {
    pub active_app: Option<String>,
    pub mode: OperatingMode,
    pub width: u32,
    pub height: u32,
    pub ax_elements: Vec<AxElement>,
    pub jpeg_bytes: Vec<u8>,
    pub frames_held: bool,
    pub hold_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunTaskResponse {
    pub task_id: Uuid,
    pub status: TaskStatus,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskStatusPayload {
    pub task_id: Uuid,
    pub status: TaskStatus,
    pub title: String,
    pub request: String,
    pub answer_text: Option<String>,
    pub pending_question: Option<String>,
    pub error: Option<String>,
    pub steps_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActResult {
    pub executed: usize,
    pub denied: usize,
    pub needs_confirmation: usize,
    pub outputs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecideResult {
    pub approved: bool,
    pub risk_score: f64,
    pub reason: String,
}

/// Bridge implemented by `DriveSkyEngine` (or test mocks) to service MCP tool calls.
pub trait McpBridge: Send + Sync {
    fn observe(&self) -> BoxFuture<'_, Result<ObservePayload>>;

    fn run_task(
        &self,
        request: String,
        mode: Option<OperatingMode>,
    ) -> BoxFuture<'_, Result<RunTaskResponse>>;

    fn task_status(&self, task_id: Uuid) -> BoxFuture<'_, Result<Option<TaskStatusPayload>>>;

    fn list_tasks(&self, limit: usize) -> BoxFuture<'_, Result<Vec<TaskStatusPayload>>>;

    fn act(&self, dsl_lines: Vec<String>) -> BoxFuture<'_, Result<ActResult>>;

    fn point(&self, instruction: String) -> BoxFuture<'_, Result<String>>;

    fn decide(&self, action_summary: String) -> BoxFuture<'_, Result<DecideResult>>;

    fn stop(&self, reason: String) -> BoxFuture<'_, Result<String>>;

    fn set_mode(&self, mode: OperatingMode) -> BoxFuture<'_, Result<OperatingMode>>;

    fn is_local_only(&self) -> bool;

    fn allow_insecure_remote_http(&self) -> bool {
        false
    }
}

/// DriveSky bidirectional MCP server supporting both stdio and loopback Streamable HTTP.
pub struct DriveSkyMcpServer {
    bridge: Arc<dyn McpBridge>,
    safety: Arc<Mutex<SafetyGate>>,
    server_info: McpServerInfo,
}

impl DriveSkyMcpServer {
    pub fn new(bridge: Arc<dyn McpBridge>, safety: SafetyGate) -> Self {
        Self {
            bridge,
            safety: Arc::new(Mutex::new(safety)),
            server_info: McpServerInfo::default(),
        }
    }

    pub fn with_server_info(mut self, info: McpServerInfo) -> Self {
        self.server_info = info;
        self
    }

    /// Returns the complete catalog of 9 DriveSky MCP tools.
    pub fn tool_definitions(&self) -> Vec<McpToolDef> {
        vec![
            McpToolDef {
                name: "drivesky_observe".into(),
                description: "Capture current screen state, active app, accessibility tree, and base64 JPEG screenshot. Fails closed when screen frames are held for privacy.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
            },
            McpToolDef {
                name: "drivesky_run_task".into(),
                description: "Start a DriveSky desktop task and return a persistent UUID task_id. Respects Local-Only mode and egress allowlists.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "request": { "type": "string", "description": "Natural language instruction for DriveSky." },
                        "mode": { "type": "string", "enum": ["dry-run", "background", "drive", "guide"] },
                        "egress_urls": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional URLs referenced by this task to pre-validate against Local-Only / HTTPS policy."
                        }
                    },
                    "required": ["request"]
                }),
            },
            McpToolDef {
                name: "drivesky_task_status".into(),
                description: "Query persistent UUID task status, explicitly distinguishing needs_user_input, waiting_confirmation, active, done, stopped, and failed.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "task_id": { "type": "string", "format": "uuid" }
                    },
                    "required": ["task_id"]
                }),
            },
            McpToolDef {
                name: "drivesky_tasks".into(),
                description: "List recent DriveSky tasks with their UUIDs and statuses.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                    }
                }),
            },
            McpToolDef {
                name: "drivesky_act".into(),
                description: "Execute validated DriveSky DSL lines gated through DriveSky SafetyGate.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "lines": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "DriveSky DSL command lines to validate and execute."
                        }
                    },
                    "required": ["lines"]
                }),
            },
            McpToolDef {
                name: "drivesky_point".into(),
                description: "Visually point to or highlight an on-screen control or region without mutating state.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "instruction": { "type": "string", "description": "Element or location to point to." }
                    },
                    "required": ["instruction"]
                }),
            },
            McpToolDef {
                name: "drivesky_decide".into(),
                description: "Evaluate safety risk and approval recommendation for a proposed desktop action.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "action_summary": { "type": "string", "description": "Description of the action to assess." }
                    },
                    "required": ["action_summary"]
                }),
            },
            McpToolDef {
                name: "drivesky_stop".into(),
                description: "Immediately stop any active DriveSky task, release held keys, and halt TTS.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "reason": { "type": "string" }
                    }
                }),
            },
            McpToolDef {
                name: "drivesky_set_mode".into(),
                description: "Switch DriveSky operating mode (dry-run, background, drive, guide).".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "mode": { "type": "string", "enum": ["dry-run", "background", "drive", "guide"] }
                    },
                    "required": ["mode"]
                }),
            },
        ]
    }

    /// Dispatches a single JSON-RPC 2.0 request. Returns `None` for notifications.
    pub async fn handle_request(&self, req: JsonRpcRequest) -> Option<JsonRpcResponse> {
        if req.jsonrpc != "2.0" {
            let id = req.id.unwrap_or(Value::Null);
            return Some(JsonRpcResponse::err(
                id,
                JsonRpcError::invalid_request("jsonrpc must be \"2.0\""),
            ));
        }

        if req.is_notification() {
            tracing::debug!(method = %req.method, "Received MCP notification");
            return None;
        }

        let id = req.id.clone().unwrap_or(Value::Null);
        match req.method.as_str() {
            "initialize" => Some(JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": self.server_info
                }),
            )),
            "ping" => Some(JsonRpcResponse::ok(id, json!({}))),
            "tools/list" => Some(JsonRpcResponse::ok(
                id,
                json!({
                    "tools": self.tool_definitions()
                }),
            )),
            "tools/call" => {
                let params = req.params.unwrap_or_else(|| json!({}));
                let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                    return Some(JsonRpcResponse::err(
                        id,
                        JsonRpcError::invalid_params("tools/call requires string field 'name'"),
                    ));
                };
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let result = self.dispatch_tool(tool_name, args).await;
                match serde_json::to_value(result) {
                    Ok(v) => Some(JsonRpcResponse::ok(id, v)),
                    Err(e) => Some(JsonRpcResponse::err(
                        id,
                        JsonRpcError::internal_error(format!("serialize tool result: {e}")),
                    )),
                }
            }
            other => Some(JsonRpcResponse::err(
                id,
                JsonRpcError::method_not_found(other),
            )),
        }
    }

    async fn dispatch_tool(&self, name: &str, args: Value) -> McpToolResult {
        match name {
            "drivesky_observe" => self.tool_observe().await,
            "drivesky_run_task" => self.tool_run_task(args).await,
            "drivesky_task_status" => self.tool_task_status(args).await,
            "drivesky_tasks" => self.tool_tasks(args).await,
            "drivesky_act" => self.tool_act(args).await,
            "drivesky_point" => self.tool_point(args).await,
            "drivesky_decide" => self.tool_decide(args).await,
            "drivesky_stop" => self.tool_stop(args).await,
            "drivesky_set_mode" => self.tool_set_mode(args).await,
            unknown => McpToolResult::error(format!("Unknown DriveSky MCP tool: {unknown}")),
        }
    }

    async fn tool_observe(&self) -> McpToolResult {
        match self.bridge.observe().await {
            Ok(payload) => {
                // Fail-closed privacy invariant: never return stale/empty/held frames!
                if payload.frames_held {
                    let reason = payload
                        .hold_reason
                        .unwrap_or_else(|| "Frames are currently held for privacy/exclusion.".into());
                    return McpToolResult::error(format!(
                        "drivesky_observe refused (fail-closed): {reason}"
                    ));
                }
                if payload.jpeg_bytes.is_empty() {
                    return McpToolResult::error(
                        "drivesky_observe refused (fail-closed): no screen frame available.",
                    );
                }

                let meta = json!({
                    "active_app": payload.active_app,
                    "mode": payload.mode,
                    "width": payload.width,
                    "height": payload.height,
                    "ax_elements": payload.ax_elements,
                });
                let meta_text = serde_json::to_string_pretty(&meta)
                    .unwrap_or_else(|_| "{}".to_string());
                let b64_jpeg = B64.encode(&payload.jpeg_bytes);
                McpToolResult::with_image(meta_text, b64_jpeg, "image/jpeg")
            }
            Err(e) => McpToolResult::error(format!(
                "drivesky_observe failed: {}",
                redact_secrets(&e.to_string())
            )),
        }
    }

    async fn tool_run_task(&self, args: Value) -> McpToolResult {
        let Some(request) = args.get("request").and_then(Value::as_str) else {
            return McpToolResult::error("drivesky_run_task requires non-empty string 'request'");
        };
        let request = request.trim();
        if request.is_empty() {
            return McpToolResult::error("drivesky_run_task 'request' cannot be empty");
        }

        // Enforce Local-Only & HTTPS egress allowlist on any URLs explicitly passed or embedded.
        let local_only = self.bridge.is_local_only();
        let allow_insecure = self.bridge.allow_insecure_remote_http();
        if let Some(urls) = args.get("egress_urls").and_then(Value::as_array) {
            for item in urls {
                if let Some(raw_url) = item.as_str() {
                    if let Err(err) =
                        DriveSkyConfig::validate_endpoint_url(raw_url, allow_insecure, local_only)
                    {
                        return McpToolResult::error(format!(
                            "Egress blocked by DriveSky privacy policy: {}",
                            redact_secrets(&err.to_string())
                        ));
                    }
                }
            }
        }
        // Also scan inline http:// / https:// URLs in request when Local-Only mode is active.
        if local_only {
            for tok in request.split_whitespace() {
                let cleaned = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | '(' | ')' | ',' | ';'));
                if cleaned.starts_with("http://") || cleaned.starts_with("https://") {
                    if let Err(err) =
                        DriveSkyConfig::validate_endpoint_url(cleaned, allow_insecure, true)
                    {
                        return McpToolResult::error(format!(
                            "Local-Only mode blocked remote URL in task request: {}",
                            redact_secrets(&err.to_string())
                        ));
                    }
                }
            }
        }

        let mode = match args.get("mode").and_then(Value::as_str) {
            Some(raw) => match parse_mode_str(raw) {
                Some(m) => Some(m),
                None => {
                    return McpToolResult::error(format!(
                        "Invalid operating mode '{raw}'. Expected one of: dry-run, background, drive, guide."
                    ));
                }
            },
            None => None,
        };

        match self.bridge.run_task(request.to_string(), mode).await {
            Ok(resp) => McpToolResult::text(
                serde_json::to_string_pretty(&json!({
                    "task_id": resp.task_id,
                    "status": resp.status,
                    "summary": resp.summary,
                }))
                .unwrap_or_default(),
            ),
            Err(e) => McpToolResult::error(format!(
                "drivesky_run_task failed: {}",
                redact_secrets(&e.to_string())
            )),
        }
    }

    async fn tool_task_status(&self, args: Value) -> McpToolResult {
        let Some(raw_id) = args.get("task_id").and_then(Value::as_str) else {
            return McpToolResult::error("drivesky_task_status requires UUID field 'task_id'");
        };
        let Ok(task_id) = Uuid::parse_str(raw_id.trim()) else {
            return McpToolResult::error(format!("Invalid task_id UUID: '{raw_id}'"));
        };

        match self.bridge.task_status(task_id).await {
            Ok(Some(payload)) => {
                // Explicitly surface NeedsUserInput vs Done vs Stopped (fixes Freefall #1164).
                let needs_user_input = payload.status == TaskStatus::NeedsUserInput;
                let is_terminal = matches!(
                    payload.status,
                    TaskStatus::Done | TaskStatus::Stopped | TaskStatus::Failed
                );
                McpToolResult::text(
                    serde_json::to_string_pretty(&json!({
                        "task_id": payload.task_id,
                        "status": payload.status,
                        "needs_user_input": needs_user_input,
                        "is_terminal": is_terminal,
                        "title": payload.title,
                        "request": payload.request,
                        "answer_text": payload.answer_text,
                        "pending_question": payload.pending_question,
                        "error": payload.error,
                        "steps_count": payload.steps_count,
                    }))
                    .unwrap_or_default(),
                )
            }
            Ok(None) => McpToolResult::error(format!("Task not found: {task_id}")),
            Err(e) => McpToolResult::error(format!(
                "drivesky_task_status failed: {}",
                redact_secrets(&e.to_string())
            )),
        }
    }

    async fn tool_tasks(&self, args: Value) -> McpToolResult {
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(20)
            .clamp(1, 100) as usize;
        match self.bridge.list_tasks(limit).await {
            Ok(tasks) => McpToolResult::text(
                serde_json::to_string_pretty(&json!({ "tasks": tasks })).unwrap_or_default(),
            ),
            Err(e) => McpToolResult::error(format!(
                "drivesky_tasks failed: {}",
                redact_secrets(&e.to_string())
            )),
        }
    }

    async fn tool_act(&self, args: Value) -> McpToolResult {
        let Some(arr) = args.get("lines").and_then(Value::as_array) else {
            return McpToolResult::error("drivesky_act requires array field 'lines'");
        };
        let mut validated_lines = Vec::new();
        let mut denied_messages = Vec::new();
        let mut confirm_messages = Vec::new();

        {
            let mut gate = self.safety.lock();
            for item in arr {
                let Some(line) = item.as_str() else {
                    continue;
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let action = classify_dsl_line_for_safety(trimmed);
                match gate.evaluate(&action) {
                    SafetyVerdict::Allow => validated_lines.push(trimmed.to_string()),
                    SafetyVerdict::Deny { reason, rule_id } => {
                        denied_messages.push(format!("DENIED [{rule_id}] '{trimmed}': {reason}"));
                    }
                    SafetyVerdict::Confirm {
                        reason,
                        risk_score,
                        ..
                    } => {
                        confirm_messages.push(format!(
                            "CONFIRM_REQUIRED (risk={risk_score:.2}) '{trimmed}': {reason}"
                        ));
                    }
                }
            }
        }

        if !denied_messages.is_empty() {
            return McpToolResult::error(format!(
                "drivesky_act blocked by SafetyGate:\n{}",
                denied_messages.join("\n")
            ));
        }

        if !confirm_messages.is_empty() {
            return McpToolResult::error(format!(
                "drivesky_act paused pending user confirmation:\n{}",
                confirm_messages.join("\n")
            ));
        }

        if validated_lines.is_empty() {
            return McpToolResult::error("drivesky_act received no valid DSL lines");
        }

        match self.bridge.act(validated_lines).await {
            Ok(res) => McpToolResult::text(
                serde_json::to_string_pretty(&res).unwrap_or_default(),
            ),
            Err(e) => McpToolResult::error(format!(
                "drivesky_act failed: {}",
                redact_secrets(&e.to_string())
            )),
        }
    }

    async fn tool_point(&self, args: Value) -> McpToolResult {
        let Some(instruction) = args.get("instruction").and_then(Value::as_str) else {
            return McpToolResult::error("drivesky_point requires string field 'instruction'");
        };
        match self.bridge.point(instruction.trim().to_string()).await {
            Ok(msg) => McpToolResult::text(msg),
            Err(e) => McpToolResult::error(format!(
                "drivesky_point failed: {}",
                redact_secrets(&e.to_string())
            )),
        }
    }

    async fn tool_decide(&self, args: Value) -> McpToolResult {
        let Some(summary) = args.get("action_summary").and_then(Value::as_str) else {
            return McpToolResult::error("drivesky_decide requires string field 'action_summary'");
        };
        match self.bridge.decide(summary.trim().to_string()).await {
            Ok(res) => McpToolResult::text(serde_json::to_string_pretty(&res).unwrap_or_default()),
            Err(e) => McpToolResult::error(format!(
                "drivesky_decide failed: {}",
                redact_secrets(&e.to_string())
            )),
        }
    }

    async fn tool_stop(&self, args: Value) -> McpToolResult {
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("Stopped via MCP drivesky_stop")
            .to_string();
        match self.bridge.stop(reason).await {
            Ok(msg) => McpToolResult::text(msg),
            Err(e) => McpToolResult::error(format!(
                "drivesky_stop failed: {}",
                redact_secrets(&e.to_string())
            )),
        }
    }

    async fn tool_set_mode(&self, args: Value) -> McpToolResult {
        let Some(raw) = args.get("mode").and_then(Value::as_str) else {
            return McpToolResult::error("drivesky_set_mode requires string field 'mode'");
        };
        let Some(mode) = parse_mode_str(raw) else {
            return McpToolResult::error(format!(
                "Invalid operating mode '{raw}'. Expected one of: dry-run, background, drive, guide."
            ));
        };
        match self.bridge.set_mode(mode).await {
            Ok(new_mode) => McpToolResult::text(
                serde_json::to_string_pretty(&json!({
                    "mode": new_mode,
                    "label": new_mode.label(),
                }))
                .unwrap_or_default(),
            ),
            Err(e) => McpToolResult::error(format!(
                "drivesky_set_mode failed: {}",
                redact_secrets(&e.to_string())
            )),
        }
    }

    /// Runs the newline-delimited JSON-RPC 2.0 MCP server on stdin/stdout.
    pub async fn serve_stdio(self: Arc<Self>) -> Result<()> {
        let stdin = tokio::io::stdin();
        let mut stdout = tokio::io::stdout();
        let mut reader = BufReader::new(stdin);
        let mut line = String::new();

        loop {
            line.clear();
            let bytes_read = reader.read_line(&mut line).await?;
            if bytes_read == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            let response = match serde_json::from_str::<JsonRpcRequest>(trimmed) {
                Ok(req) => self.handle_request(req).await,
                Err(err) => Some(JsonRpcResponse::err(
                    Value::Null,
                    JsonRpcError::parse_error(format!("Invalid JSON-RPC request: {err}")),
                )),
            };

            if let Some(resp) = response {
                let encoded = serde_json::to_string(&resp)?;
                stdout.write_all(encoded.as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
            }
        }
        Ok(())
    }

    /// Runs the loopback-only Streamable HTTP MCP server bound strictly to `127.0.0.1:{port}`.
    ///
    /// Enforces:
    /// - >=32 printable ASCII char Bearer token (verified in constant time on every request)
    /// - Clear, actionable port bind conflict diagnostic (fixes Freefall #1048)
    pub async fn serve_http(
        self: Arc<Self>,
        port: u16,
        bearer_token: String,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<()> {
        if !is_valid_bearer_token(&bearer_token) {
            bail!(
                "DriveSky MCP HTTP server refused to start: bearer token must be at least 32 printable ASCII characters."
            );
        }

        let bind_addr = format!("127.0.0.1:{port}");
        let listener = match TcpListener::bind(&bind_addr).await {
            Ok(l) => l,
            Err(err) if err.kind() == ErrorKind::AddrInUse => {
                bail!(
                    "DriveSky MCP HTTP port conflict on {bind_addr}: port {port} is already in use by another process. \
                     Stop the conflicting instance or set a different `mcp.server_http_port` in DriveSky Settings."
                );
            }
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("failed to bind DriveSky MCP HTTP server on {bind_addr}")
                });
            }
        };

        tracing::info!(addr = %bind_addr, "DriveSky MCP loopback HTTP server listening");
        let token = Arc::new(bearer_token);

        loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                accept_res = listener.accept() => {
                    let (stream, peer) = match accept_res {
                        Ok(pair) => pair,
                        Err(e) => {
                            tracing::warn!(error = %e, "MCP HTTP accept error");
                            continue;
                        }
                    };
                    if !peer.ip().is_loopback() {
                        tracing::warn!(%peer, "Rejected non-loopback MCP HTTP connection");
                        continue;
                    }
                    let server = Arc::clone(&self);
                    let expected_token = Arc::clone(&token);
                    tokio::spawn(async move {
                        if let Err(e) = handle_http_connection(stream, server, &expected_token).await {
                            tracing::debug!(error = %e, "MCP HTTP connection ended");
                        }
                    });
                }
            }
        }
        Ok(())
    }
}

async fn handle_http_connection(
    mut stream: TcpStream,
    server: Arc<DriveSkyMcpServer>,
    expected_token: &str,
) -> Result<()> {
    let mut header_buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        header_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_header_end(&header_buf) {
            break pos;
        }
        if header_buf.len() > MAX_HTTP_HEADER_BYTES {
            write_http_response(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                None,
                r#"{"error":"headers too large"}"#,
            )
            .await?;
            return Ok(());
        }
    };

    let header_str = String::from_utf8_lossy(&header_buf[..header_end]).to_string();
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut req_parts = request_line.split_whitespace();
    let method = req_parts.next().unwrap_or("");
    let path = req_parts.next().unwrap_or("/");

    let mut auth_header = String::new();
    let mut content_length: usize = 0;
    let mut session_id: Option<String> = None;

    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "authorization" => auth_header = val.to_string(),
                "content-length" => {
                    content_length = val.parse::<usize>().unwrap_or(0);
                }
                "mcp-session-id" => {
                    if !val.is_empty() && val.len() <= 128 {
                        session_id = Some(val.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    if !verify_bearer_token_constant_time(expected_token, &auth_header) {
        write_http_response(
            &mut stream,
            401,
            "Unauthorized",
            None,
            r#"{"error":"invalid or missing Bearer token"}"#,
        )
        .await?;
        return Ok(());
    }

    if method.eq_ignore_ascii_case("GET") && path == "/health" {
        let body = json!({ "ok": true, "server": "drivesky" }).to_string();
        write_http_response(&mut stream, 200, "OK", session_id.as_deref(), &body).await?;
        return Ok(());
    }

    if !method.eq_ignore_ascii_case("POST") {
        write_http_response(
            &mut stream,
            405,
            "Method Not Allowed",
            session_id.as_deref(),
            r#"{"error":"POST required for MCP Streamable HTTP"}"#,
        )
        .await?;
        return Ok(());
    }

    if content_length > MAX_HTTP_BODY_BYTES {
        write_http_response(
            &mut stream,
            413,
            "Payload Too Large",
            session_id.as_deref(),
            r#"{"error":"request body exceeds 4 MiB limit"}"#,
        )
        .await?;
        return Ok(());
    }

    let mut body = header_buf[header_end + 4..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);

    let effective_session = session_id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let body_text = String::from_utf8_lossy(&body);
    let rpc_req = match serde_json::from_str::<JsonRpcRequest>(&body_text) {
        Ok(r) => r,
        Err(err) => {
            let err_resp = JsonRpcResponse::err(
                Value::Null,
                JsonRpcError::parse_error(format!("Invalid JSON-RPC payload: {err}")),
            );
            let encoded = serde_json::to_string(&err_resp)?;
            write_http_response(
                &mut stream,
                400,
                "Bad Request",
                Some(&effective_session),
                &encoded,
            )
            .await?;
            return Ok(());
        }
    };

    match server.handle_request(rpc_req).await {
        Some(resp) => {
            let encoded = serde_json::to_string(&resp)?;
            write_http_response(
                &mut stream,
                200,
                "OK",
                Some(&effective_session),
                &encoded,
            )
            .await?;
        }
        None => {
            write_http_response(&mut stream, 202, "Accepted", Some(&effective_session), "").await?;
        }
    }
    Ok(())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    session_id: Option<&str>,
    body: &str,
) -> Result<()> {
    let mut headers = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(sid) = session_id {
        headers.push_str(&format!("Mcp-Session-Id: {sid}\r\n"));
    }
    headers.push_str("\r\n");
    stream.write_all(headers.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body.as_bytes()).await?;
    }
    stream.flush().await?;
    Ok(())
}

fn parse_mode_str(raw: &str) -> Option<OperatingMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dry-run" | "dry_run" | "dryrun" => Some(OperatingMode::DryRun),
        "background" => Some(OperatingMode::Background),
        "drive" => Some(OperatingMode::Drive),
        "guide" => Some(OperatingMode::Guide),
        _ => None,
    }
}

fn classify_dsl_line_for_safety(line: &str) -> SafetyAction {
    let mut parts = line.splitn(2, char::is_whitespace);
    let verb = parts.next().unwrap_or("").to_ascii_lowercase();
    let rest = parts.next().unwrap_or("").trim();

    match verb.as_str() {
        "type" | "type_text" => SafetyAction::Type {
            text: rest.trim_matches('"').to_string(),
            target_role: None,
            target_name: None,
            dialog: None,
            is_password: false,
        },
        "press" => {
            let keys = rest
                .split('+')
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .collect();
            SafetyAction::Press {
                keys,
                target_role: None,
                target_name: None,
                dialog: None,
            }
        }
        "open" => SafetyAction::Open {
            target: rest.trim_matches('"').to_string(),
        },
        "shell" | "run" | "exec" => SafetyAction::Shell {
            command: rest.to_string(),
        },
        "click" | "double_click" => SafetyAction::Click {
            x: 0,
            y: 0,
            target_role: None,
            target_name: None,
            dialog: None,
            is_password: false,
        },
        "say" | "ask" | "note" | "done" | "wait" | "inspect" | "el_point" | "point" => {
            SafetyAction::ReadOnly
        }
        _ if verb.starts_with("draw") => SafetyAction::ReadOnly,
        _ => SafetyAction::Shell {
            command: line.to_string(),
        },
    }
}
