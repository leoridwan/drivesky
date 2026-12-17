//! External MCP Client Manager supporting both Stdio and Streamable HTTP transports.
//!
//! Security & privacy invariants:
//! - Stdio child processes run with a strictly trimmed environment (never leaking DriveSky API keys)
//!   and `kill_on_drop(true)`.
//! - Streamable HTTP enforces `DriveSkyConfig::validate_endpoint_url` (blocks non-loopback in
//!   Local-Only mode, blocks cleartext remote HTTP, blocks embedded credentials) and bypasses system
//!   proxies on loopback.
//! - Every `tools/call` passes through `SafetyGate`.
//! - Every external MCP output is fenced with `drivesky_safety::fence_untrusted("MCP_OUTPUT", ..., 8000)`.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use drivesky_core::{
    DriveSkyConfig, McpServerConfig, McpTransportConfig, SecretStore, config::is_loopback_host,
};
use drivesky_safety::{SafetyAction, SafetyGate, SafetyVerdict, fence_untrusted, redact_secrets};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::timeout;

use crate::protocol::{
    JsonRpcRequest, JsonRpcResponse, MCP_PROTOCOL_VERSION, McpContent, McpToolDef, McpToolResult,
};

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const MCP_OUTPUT_FENCE_MAX_CHARS: usize = 8000;

/// Namespaced external MCP tool exposed to DriveSky's planner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NamespacedMcpTool {
    pub namespaced_name: String,
    pub server_name: String,
    pub tool_name: String,
    pub description: String,
    pub input_schema: Value,
    pub require_confirmation: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExternalToolCallOutcome {
    Executed {
        fenced_output: String,
        is_error: bool,
    },
    NeedsConfirmation {
        server: String,
        tool: String,
        reason: String,
        risk_score: f64,
    },
    Denied {
        server: String,
        tool: String,
        reason: String,
        rule_id: String,
    },
}

struct StdioTransport {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

struct HttpTransport {
    url: url::Url,
    client: reqwest::Client,
    bearer_token: Option<String>,
    session_id: Option<String>,
}

enum ClientTransport {
    Stdio(AsyncMutex<StdioTransport>),
    Http(AsyncMutex<HttpTransport>),
}

/// Active connection to a single external MCP server.
pub struct ExternalMcpClient {
    config: McpServerConfig,
    transport: ClientTransport,
    next_id: AtomicU64,
    tools: RwLock<Vec<McpToolDef>>,
}

impl ExternalMcpClient {
    pub async fn connect(
        config: McpServerConfig,
        secrets: &SecretStore,
        local_only: bool,
        allow_insecure_remote_http: bool,
    ) -> Result<Self> {
        let transport = match &config.transport {
            McpTransportConfig::Stdio { command, args, env } => {
                if command.trim().is_empty() {
                    bail!("MCP stdio server '{}' command cannot be empty", config.name);
                }
                let mut cmd = Command::new(command);
                cmd.args(args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true);

                // Strictly trim inherited env so DriveSky's cloud API keys are never leaked.
                cmd.env_clear();
                for safe_var in [
                    "PATH",
                    "SYSTEMROOT",
                    "COMSPEC",
                    "TEMP",
                    "TMP",
                    "HOME",
                    "USERPROFILE",
                    "LANG",
                    "LC_ALL",
                ] {
                    if let Ok(val) = std::env::var(safe_var) {
                        cmd.env(safe_var, val);
                    }
                }
                for (k, v) in env {
                    cmd.env(k, v);
                }

                let mut child = cmd.spawn().with_context(|| {
                    format!(
                        "failed to spawn external MCP stdio server '{}' ({command})",
                        config.name
                    )
                })?;
                let stdin = child
                    .stdin
                    .take()
                    .ok_or_else(|| anyhow::anyhow!("MCP child stdin unavailable"))?;
                let stdout = child
                    .stdout
                    .take()
                    .ok_or_else(|| anyhow::anyhow!("MCP child stdout unavailable"))?;

                ClientTransport::Stdio(AsyncMutex::new(StdioTransport {
                    _child: child,
                    stdin,
                    stdout: BufReader::new(stdout),
                }))
            }
            McpTransportConfig::StreamableHttp {
                url: raw_url,
                bearer_token_key,
            } => {
                let parsed = DriveSkyConfig::validate_endpoint_url(
                    raw_url,
                    allow_insecure_remote_http,
                    local_only,
                )
                .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;

                let is_loopback = parsed.host_str().is_some_and(is_loopback_host);
                let bearer_token = bearer_token_key.as_deref().and_then(|key_name| {
                    secrets
                        .resolve(key_name, local_only, !is_loopback)
                        .map(|s| s.expose().to_string())
                });

                let mut builder = reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(10))
                    .timeout(RPC_TIMEOUT)
                    .redirect(reqwest::redirect::Policy::none())
                    .user_agent("DriveSky-MCP-Client/0.1");
                if is_loopback {
                    builder = builder.no_proxy();
                }
                let client = builder
                    .build()
                    .map_err(|e| anyhow::anyhow!("{}", redact_secrets(&e.to_string())))?;

                ClientTransport::Http(AsyncMutex::new(HttpTransport {
                    url: parsed,
                    client,
                    bearer_token,
                    session_id: None,
                }))
            }
        };

        let client = Self {
            config,
            transport,
            next_id: AtomicU64::new(1),
            tools: RwLock::new(Vec::new()),
        };

        client.handshake().await?;
        Ok(client)
    }

    async fn handshake(&self) -> Result<()> {
        let init_params = json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "drivesky",
                "version": env!("CARGO_PKG_VERSION")
            }
        });
        let _ = self.rpc_call("initialize", Some(init_params)).await?;
        self.rpc_notify("notifications/initialized", None).await?;
        let tools_val = self.rpc_call("tools/list", Some(json!({}))).await?;
        let parsed_tools: Vec<McpToolDef> = tools_val
            .get("tools")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        *self.tools.write() = parsed_tools;
        Ok(())
    }

    pub fn config(&self) -> &McpServerConfig {
        &self.config
    }

    pub fn list_tools(&self) -> Vec<NamespacedMcpTool> {
        let server_slug = sanitize_namespace_part(&self.config.name);
        self.tools
            .read()
            .iter()
            .map(|t| {
                let tool_slug = sanitize_namespace_part(&t.name);
                NamespacedMcpTool {
                    namespaced_name: format!("mcp__{server_slug}__{tool_slug}"),
                    server_name: self.config.name.clone(),
                    tool_name: t.name.clone(),
                    description: t.description.clone(),
                    input_schema: t.input_schema.clone(),
                    require_confirmation: self.config.require_confirmation,
                }
            })
            .collect()
    }

    pub async fn call_tool_raw(&self, tool: &str, args: Value) -> Result<McpToolResult> {
        let result_val = self
            .rpc_call(
                "tools/call",
                Some(json!({
                    "name": tool,
                    "arguments": args
                })),
            )
            .await?;

        if let Ok(parsed) = serde_json::from_value::<McpToolResult>(result_val.clone()) {
            return Ok(parsed);
        }

        // Fallback if server returned plain text/object
        Ok(McpToolResult::text(
            serde_json::to_string_pretty(&result_val).unwrap_or_default(),
        ))
    }

    async fn rpc_call(&self, method: &str, params: Option<Value>) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = JsonRpcRequest::new(json!(id), method, params);
        let resp = match &self.transport {
            ClientTransport::Stdio(stdio) => send_stdio_rpc(stdio, &req).await?,
            ClientTransport::Http(http) => send_http_rpc(http, &req).await?,
        };
        if let Some(err) = resp.error {
            bail!(
                "MCP server '{}' error {}: {}",
                self.config.name,
                err.code,
                redact_secrets(&err.message)
            );
        }
        Ok(resp.result.unwrap_or(Value::Null))
    }

    async fn rpc_notify(&self, method: &str, params: Option<Value>) -> Result<()> {
        let req = JsonRpcRequest::notification(method, params);
        match &self.transport {
            ClientTransport::Stdio(stdio) => send_stdio_notification(stdio, &req).await,
            ClientTransport::Http(http) => send_http_notification(http, &req).await,
        }
    }
}

async fn send_stdio_rpc(
    transport: &AsyncMutex<StdioTransport>,
    req: &JsonRpcRequest,
) -> Result<JsonRpcResponse> {
    let encoded = serde_json::to_string(req)?;
    let mut guard = transport.lock().await;
    timeout(RPC_TIMEOUT, async {
        guard.stdin.write_all(encoded.as_bytes()).await?;
        guard.stdin.write_all(b"\n").await?;
        guard.stdin.flush().await?;

        let mut line = String::new();
        loop {
            line.clear();
            let n = guard.stdout.read_line(&mut line).await?;
            if n == 0 {
                bail!("MCP stdio server closed stdout unexpectedly");
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(resp) = serde_json::from_str::<JsonRpcResponse>(trimmed) {
                return Ok(resp);
            }
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("MCP stdio request '{}' timed out after 30s", req.method))?
}

async fn send_stdio_notification(
    transport: &AsyncMutex<StdioTransport>,
    req: &JsonRpcRequest,
) -> Result<()> {
    let encoded = serde_json::to_string(req)?;
    let mut guard = transport.lock().await;
    timeout(RPC_TIMEOUT, async {
        guard.stdin.write_all(encoded.as_bytes()).await?;
        guard.stdin.write_all(b"\n").await?;
        guard.stdin.flush().await?;
        Ok::<(), anyhow::Error>(())
    })
    .await
    .map_err(|_| anyhow::anyhow!("MCP stdio notification '{}' timed out", req.method))??;
    Ok(())
}

async fn send_http_rpc(
    transport: &AsyncMutex<HttpTransport>,
    req: &JsonRpcRequest,
) -> Result<JsonRpcResponse> {
    let mut guard = transport.lock().await;
    let mut builder = guard
        .client
        .post(guard.url.clone())
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .json(req);

    if let Some(token) = guard.bearer_token.as_deref() {
        builder = builder.bearer_auth(token);
    }
    if let Some(sid) = guard.session_id.as_deref() {
        builder = builder.header("Mcp-Session-Id", sid);
    }

    let resp = timeout(RPC_TIMEOUT, builder.send())
        .await
        .map_err(|_| anyhow::anyhow!("MCP HTTP request '{}' timed out after 30s", req.method))?
        .map_err(|e| anyhow::anyhow!("MCP HTTP transport error: {}", redact_secrets(&e.to_string())))?;

    if let Some(sid) = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        if !sid.trim().is_empty() {
            guard.session_id = Some(sid.trim().to_string());
        }
    }

    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| anyhow::anyhow!("MCP HTTP read error: {}", redact_secrets(&e.to_string())))?;
    if !status.is_success() {
        bail!(
            "MCP HTTP server returned {}: {}",
            status.as_u16(),
            redact_secrets(&body)
        );
    }

    // Handle Streamable HTTP returning either direct JSON or `data: {...}` SSE frame.
    let json_payload = extract_sse_or_json(&body);
    let parsed: JsonRpcResponse = serde_json::from_str(json_payload)
        .with_context(|| format!("failed parsing MCP JSON-RPC response from {}", guard.url))?;
    Ok(parsed)
}

async fn send_http_notification(
    transport: &AsyncMutex<HttpTransport>,
    req: &JsonRpcRequest,
) -> Result<()> {
    let mut guard = transport.lock().await;
    let mut builder = guard
        .client
        .post(guard.url.clone())
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .json(req);

    if let Some(token) = guard.bearer_token.as_deref() {
        builder = builder.bearer_auth(token);
    }
    if let Some(sid) = guard.session_id.as_deref() {
        builder = builder.header("Mcp-Session-Id", sid);
    }

    let resp = timeout(RPC_TIMEOUT, builder.send())
        .await
        .map_err(|_| anyhow::anyhow!("MCP HTTP notification '{}' timed out", req.method))?
        .map_err(|e| anyhow::anyhow!("MCP HTTP notify error: {}", redact_secrets(&e.to_string())))?;

    if let Some(sid) = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        if !sid.trim().is_empty() {
            guard.session_id = Some(sid.trim().to_string());
        }
    }
    Ok(())
}

fn extract_sse_or_json(body: &str) -> &str {
    let trimmed = body.trim();
    if trimmed.starts_with('{') {
        return trimmed;
    }
    for line in trimmed.lines() {
        if let Some(rest) = line.trim().strip_prefix("data:") {
            let candidate = rest.trim();
            if candidate.starts_with('{') {
                return candidate;
            }
        }
    }
    trimmed
}

/// Manages all configured external MCP servers, tool discovery, SafetyGate checks,
/// and untrusted output fencing.
pub struct ExternalMcpManager {
    clients: RwLock<HashMap<String, Arc<ExternalMcpClient>>>,
    secrets: SecretStore,
    local_only: AtomicBool,
    allow_insecure_remote_http: AtomicBool,
}

impl ExternalMcpManager {
    pub fn new(
        secrets: SecretStore,
        local_only: bool,
        allow_insecure_remote_http: bool,
    ) -> Self {
        Self {
            clients: RwLock::new(HashMap::new()),
            secrets,
            local_only: AtomicBool::new(local_only),
            allow_insecure_remote_http: AtomicBool::new(allow_insecure_remote_http),
        }
    }

    pub fn set_local_only(&self, local_only: bool) {
        self.local_only.store(local_only, Ordering::Relaxed);
    }

    pub fn is_local_only(&self) -> bool {
        self.local_only.load(Ordering::Relaxed)
    }

    /// Connects all enabled external servers from `McpConfig.external_servers`.
    /// Returns per-server connection errors without aborting other servers.
    pub async fn connect_all(&self, servers: &[McpServerConfig]) -> Vec<(String, String)> {
        let mut errors = Vec::new();
        for server in servers {
            if !server.enabled {
                continue;
            }
            if let Err(err) = self.connect_server(server.clone()).await {
                errors.push((server.name.clone(), redact_secrets(&err.to_string())));
            }
        }
        errors
    }

    pub async fn connect_server(&self, server: McpServerConfig) -> Result<()> {
        let local_only = self.local_only.load(Ordering::Relaxed);
        let allow_insecure = self.allow_insecure_remote_http.load(Ordering::Relaxed);
        let client =
            ExternalMcpClient::connect(server.clone(), &self.secrets, local_only, allow_insecure)
                .await?;
        self.clients
            .write()
            .insert(server.name.clone(), Arc::new(client));
        Ok(())
    }

    pub fn disconnect_server(&self, server_name: &str) -> bool {
        self.clients.write().remove(server_name).is_some()
    }

    pub fn connected_server_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.clients.read().keys().cloned().collect();
        names.sort();
        names
    }

    /// Lists all discovered external tools namespaced as `mcp__<server>__<tool>`.
    pub fn list_all_tools(&self) -> Vec<NamespacedMcpTool> {
        let mut out = Vec::new();
        for client in self.clients.read().values() {
            out.extend(client.list_tools());
        }
        out.sort_by(|a, b| a.namespaced_name.cmp(&b.namespaced_name));
        out
    }

    /// Evaluates an external MCP tool call through `SafetyGate`, executes it if allowed,
    /// and fences all external output in `drivesky_safety::fence_untrusted("MCP_OUTPUT", ..., 8000)`.
    pub async fn call_tool(
        &self,
        server: &str,
        tool: &str,
        args: Value,
        safety: &mut SafetyGate,
    ) -> Result<ExternalToolCallOutcome> {
        let client = self
            .clients
            .read()
            .get(server)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("External MCP server '{server}' is not connected"))?;

        // Re-check Local-Only guard before every HTTP call in case user toggled Local-Only at runtime.
        if self.local_only.load(Ordering::Relaxed) {
            if let McpTransportConfig::StreamableHttp { url, .. } = &client.config().transport {
                DriveSkyConfig::validate_endpoint_url(
                    url,
                    self.allow_insecure_remote_http.load(Ordering::Relaxed),
                    true,
                )?;
            }
        }

        let args_preview = serde_json::to_string(&args).unwrap_or_default();
        let action = SafetyAction::McpTool {
            server: server.to_string(),
            tool: tool.to_string(),
            args_preview,
            require_confirmation: client.config().require_confirmation,
        };

        match safety.evaluate(&action) {
            SafetyVerdict::Deny { reason, rule_id } => {
                return Ok(ExternalToolCallOutcome::Denied {
                    server: server.to_string(),
                    tool: tool.to_string(),
                    reason,
                    rule_id,
                });
            }
            SafetyVerdict::Confirm {
                reason, risk_score, ..
            } => {
                return Ok(ExternalToolCallOutcome::NeedsConfirmation {
                    server: server.to_string(),
                    tool: tool.to_string(),
                    reason,
                    risk_score,
                });
            }
            SafetyVerdict::Allow => {}
        }

        self.execute_and_fence(&client, tool, args).await
    }

    /// Executes a tool call AFTER explicit user confirmation has been obtained.
    /// Still enforces Layer 1 Hard-Deny and Local-Only invariants.
    pub async fn call_tool_confirmed(
        &self,
        server: &str,
        tool: &str,
        args: Value,
        safety: &mut SafetyGate,
    ) -> Result<ExternalToolCallOutcome> {
        let client = self
            .clients
            .read()
            .get(server)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("External MCP server '{server}' is not connected"))?;

        if self.local_only.load(Ordering::Relaxed) {
            if let McpTransportConfig::StreamableHttp { url, .. } = &client.config().transport {
                DriveSkyConfig::validate_endpoint_url(
                    url,
                    self.allow_insecure_remote_http.load(Ordering::Relaxed),
                    true,
                )?;
            }
        }

        let args_preview = serde_json::to_string(&args).unwrap_or_default();
        let action = SafetyAction::McpTool {
            server: server.to_string(),
            tool: tool.to_string(),
            args_preview,
            require_confirmation: false,
        };
        if let SafetyVerdict::Deny { reason, rule_id } = safety.evaluate(&action) {
            return Ok(ExternalToolCallOutcome::Denied {
                server: server.to_string(),
                tool: tool.to_string(),
                reason,
                rule_id,
            });
        }

        self.execute_and_fence(&client, tool, args).await
    }

    async fn execute_and_fence(
        &self,
        client: &ExternalMcpClient,
        tool: &str,
        args: Value,
    ) -> Result<ExternalToolCallOutcome> {
        let raw_result = client.call_tool_raw(tool, args).await?;
        let combined_text = flatten_mcp_content(&raw_result.content);
        let fenced_output = fence_untrusted("MCP_OUTPUT", &combined_text, MCP_OUTPUT_FENCE_MAX_CHARS);
        Ok(ExternalToolCallOutcome::Executed {
            fenced_output,
            is_error: raw_result.is_error,
        })
    }
}

pub fn format_namespaced_tool(server: &str, tool: &str) -> String {
    format!(
        "mcp__{}__{}",
        sanitize_namespace_part(server),
        sanitize_namespace_part(tool)
    )
}

fn sanitize_namespace_part(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "unnamed".to_string()
    } else {
        out
    }
}

fn flatten_mcp_content(items: &[McpContent]) -> String {
    let mut parts = Vec::new();
    for item in items {
        match item {
            McpContent::Text { text } => parts.push(text.clone()),
            McpContent::Image { mime_type, data } => {
                parts.push(format!("[image mime={mime_type} bytes_b64={}]", data.len()));
            }
        }
    }
    parts.join("\n")
}
