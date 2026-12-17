//! `drivesky-mcp` — Bidirectional Model Context Protocol (MCP) server & external client for DriveSky.
//!
//! - [`protocol`]: JSON-RPC 2.0 MCP types and constant-time HMAC Bearer verification
//! - [`server`]: `DriveSkyMcpServer` (stdio + loopback Streamable HTTP) exposing all 9 DriveSky tools
//! - [`client`]: `ExternalMcpManager` (stdio + Streamable HTTP) with SafetyGate routing & untrusted fencing

pub mod client;
pub mod protocol;
pub mod server;

pub use client::{
    ExternalMcpClient, ExternalMcpManager, ExternalToolCallOutcome, NamespacedMcpTool,
    format_namespaced_tool,
};
pub use protocol::{
    JsonRpcError, JsonRpcRequest, JsonRpcResponse, MCP_PROTOCOL_VERSION, MIN_BEARER_TOKEN_LEN,
    McpContent, McpServerInfo, McpToolDef, McpToolResult, is_valid_bearer_token,
    verify_bearer_token_constant_time,
};
pub use server::{
    ActResult, BoxFuture, DecideResult, DriveSkyMcpServer, McpBridge, ObservePayload,
    RunTaskResponse, TaskStatusPayload,
};

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use anyhow::Result;
    use drivesky_core::{
        McpServerConfig, McpTransportConfig, OperatingMode, SecretStore, TaskStatus,
        config::SafetyConfig,
    };
    use drivesky_safety::SafetyGate;
    use parking_lot::Mutex;
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::*;

    struct MockMcpBridge {
        tasks: Mutex<HashMap<Uuid, TaskStatusPayload>>,
        mode: Mutex<OperatingMode>,
        frames_held: Mutex<bool>,
        local_only: bool,
    }

    impl MockMcpBridge {
        fn new(local_only: bool) -> Self {
            Self {
                tasks: Mutex::new(HashMap::new()),
                mode: Mutex::new(OperatingMode::DryRun),
                frames_held: Mutex::new(false),
                local_only,
            }
        }

        fn insert_task(&self, payload: TaskStatusPayload) {
            self.tasks.lock().insert(payload.task_id, payload);
        }
    }

    impl McpBridge for MockMcpBridge {
        fn observe(&self) -> BoxFuture<'_, Result<ObservePayload>> {
            let held = *self.frames_held.lock();
            let mode = *self.mode.lock();
            Box::pin(async move {
                Ok(ObservePayload {
                    active_app: Some("Notepad".into()),
                    mode,
                    width: 1280,
                    height: 720,
                    ax_elements: Vec::new(),
                    jpeg_bytes: if held { Vec::new() } else { vec![0xFF, 0xD8, 0xFF, 0xD9] },
                    frames_held: held,
                    hold_reason: if held {
                        Some("Excluded password manager window active".into())
                    } else {
                        None
                    },
                })
            })
        }

        fn run_task(
            &self,
            request: String,
            mode: Option<OperatingMode>,
        ) -> BoxFuture<'_, Result<RunTaskResponse>> {
            let id = Uuid::new_v4();
            let effective_mode = mode.unwrap_or_else(|| *self.mode.lock());
            self.tasks.lock().insert(
                id,
                TaskStatusPayload {
                    task_id: id,
                    status: TaskStatus::Done,
                    title: request.clone(),
                    request: request.clone(),
                    answer_text: Some(format!("Completed in {effective_mode:?}")),
                    pending_question: None,
                    error: None,
                    steps_count: 1,
                },
            );
            Box::pin(async move {
                Ok(RunTaskResponse {
                    task_id: id,
                    status: TaskStatus::Done,
                    summary: "Task completed".into(),
                })
            })
        }

        fn task_status(&self, task_id: Uuid) -> BoxFuture<'_, Result<Option<TaskStatusPayload>>> {
            let found = self.tasks.lock().get(&task_id).cloned();
            Box::pin(async move { Ok(found) })
        }

        fn list_tasks(&self, limit: usize) -> BoxFuture<'_, Result<Vec<TaskStatusPayload>>> {
            let items: Vec<_> = self.tasks.lock().values().take(limit).cloned().collect();
            Box::pin(async move { Ok(items) })
        }

        fn act(&self, dsl_lines: Vec<String>) -> BoxFuture<'_, Result<ActResult>> {
            Box::pin(async move {
                Ok(ActResult {
                    executed: dsl_lines.len(),
                    denied: 0,
                    needs_confirmation: 0,
                    outputs: dsl_lines,
                })
            })
        }

        fn point(&self, instruction: String) -> BoxFuture<'_, Result<String>> {
            Box::pin(async move { Ok(format!("Pointed to {instruction}")) })
        }

        fn decide(&self, action_summary: String) -> BoxFuture<'_, Result<DecideResult>> {
            Box::pin(async move {
                Ok(DecideResult {
                    approved: !action_summary.to_ascii_lowercase().contains("delete"),
                    risk_score: 0.1,
                    reason: "Low risk".into(),
                })
            })
        }

        fn stop(&self, reason: String) -> BoxFuture<'_, Result<String>> {
            Box::pin(async move { Ok(format!("Stopped: {reason}")) })
        }

        fn set_mode(&self, mode: OperatingMode) -> BoxFuture<'_, Result<OperatingMode>> {
            *self.mode.lock() = mode;
            Box::pin(async move { Ok(mode) })
        }

        fn is_local_only(&self) -> bool {
            self.local_only
        }
    }

    #[test]
    fn constant_time_bearer_auth_enforces_length_and_printable_ascii() {
        let valid_secret = "drivesky_token_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let header = format!("Bearer {valid_secret}");
        assert!(verify_bearer_token_constant_time(valid_secret, &header));
        assert!(verify_bearer_token_constant_time(
            valid_secret,
            &format!("bearer {valid_secret}")
        ));

        // Wrong token rejected
        let wrong = "drivesky_token_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYX";
        assert!(!verify_bearer_token_constant_time(
            valid_secret,
            &format!("Bearer {wrong}")
        ));

        // Short (<32 chars) token rejected even if equal!
        let short = "too_short_token_12345";
        assert!(!verify_bearer_token_constant_time(
            short,
            &format!("Bearer {short}")
        ));

        // Non-printable ASCII rejected
        let bad_chars = "drivesky_token_0123456789_ABCDEF\nGHIJ";
        assert!(!verify_bearer_token_constant_time(
            bad_chars,
            &format!("Bearer {bad_chars}")
        ));
    }

    #[tokio::test]
    async fn mcp_server_dispatches_all_9_tools_and_distinguishes_needs_user_input() {
        let bridge = Arc::new(MockMcpBridge::new(false));
        let ask_id = Uuid::new_v4();
        let done_id = Uuid::new_v4();
        bridge.insert_task(TaskStatusPayload {
            task_id: ask_id,
            status: TaskStatus::NeedsUserInput,
            title: "Clarify folder".into(),
            request: "Move files".into(),
            answer_text: None,
            pending_question: Some("Which folder should I move them into?".into()),
            error: None,
            steps_count: 1,
        });
        bridge.insert_task(TaskStatusPayload {
            task_id: done_id,
            status: TaskStatus::Done,
            title: "Open Chrome".into(),
            request: "Open Chrome".into(),
            answer_text: Some("Opened Chrome".into()),
            pending_question: None,
            error: None,
            steps_count: 1,
        });

        let server = DriveSkyMcpServer::new(bridge.clone(), SafetyGate::new(SafetyConfig::default()));

        // tools/list must expose all 9 tools
        let list_resp = server
            .handle_request(JsonRpcRequest::new(json!(1), "tools/list", None))
            .await
            .unwrap();
        let tools = list_resp
            .result
            .unwrap()
            .get("tools")
            .unwrap()
            .as_array()
            .unwrap()
            .len();
        assert_eq!(tools, 9);

        // drivesky_task_status explicitly distinguishes NeedsUserInput vs Done (Freefall #1164)
        let ask_resp = server
            .handle_request(JsonRpcRequest::new(
                json!(2),
                "tools/call",
                Some(json!({
                    "name": "drivesky_task_status",
                    "arguments": { "task_id": ask_id.to_string() }
                })),
            ))
            .await
            .unwrap();
        let ask_tool_res: McpToolResult = serde_json::from_value(ask_resp.result.unwrap()).unwrap();
        assert!(!ask_tool_res.is_error);
        let McpContent::Text { text } = &ask_tool_res.content[0] else {
            panic!("expected text content");
        };
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["status"], "needs_user_input");
        assert_eq!(parsed["needs_user_input"], true);
        assert_eq!(parsed["is_terminal"], false);

        let done_resp = server
            .handle_request(JsonRpcRequest::new(
                json!(3),
                "tools/call",
                Some(json!({
                    "name": "drivesky_task_status",
                    "arguments": { "task_id": done_id.to_string() }
                })),
            ))
            .await
            .unwrap();
        let done_tool_res: McpToolResult = serde_json::from_value(done_resp.result.unwrap()).unwrap();
        let McpContent::Text { text: done_text } = &done_tool_res.content[0] else {
            panic!("expected text content");
        };
        let done_parsed: Value = serde_json::from_str(done_text).unwrap();
        assert_eq!(done_parsed["status"], "done");
        assert_eq!(done_parsed["needs_user_input"], false);
        assert_eq!(done_parsed["is_terminal"], true);

        // drivesky_observe fails closed when frames_held == true
        *bridge.frames_held.lock() = true;
        let obs_resp = server
            .handle_request(JsonRpcRequest::new(
                json!(4),
                "tools/call",
                Some(json!({ "name": "drivesky_observe", "arguments": {} })),
            ))
            .await
            .unwrap();
        let obs_res: McpToolResult = serde_json::from_value(obs_resp.result.unwrap()).unwrap();
        assert!(obs_res.is_error);

        // drivesky_act blocks hard-denied shell command via SafetyGate
        let act_resp = server
            .handle_request(JsonRpcRequest::new(
                json!(5),
                "tools/call",
                Some(json!({
                    "name": "drivesky_act",
                    "arguments": { "lines": ["shell rm -rf /"] }
                })),
            ))
            .await
            .unwrap();
        let act_res: McpToolResult = serde_json::from_value(act_resp.result.unwrap()).unwrap();
        assert!(act_res.is_error);
    }

    #[tokio::test]
    async fn external_mcp_http_client_blocks_remote_hosts_in_local_only_mode() {
        let dir = std::env::temp_dir().join(format!("drivesky_mcp_test_{}", Uuid::new_v4()));
        let secrets = SecretStore::new(&dir);
        let mgr = ExternalMcpManager::new(secrets, true, false);
        let remote = McpServerConfig {
            name: "github".into(),
            enabled: true,
            require_confirmation: true,
            transport: McpTransportConfig::StreamableHttp {
                url: "https://api.githubcopilot.com/mcp/".into(),
                bearer_token_key: None,
            },
        };
        let err = mgr.connect_server(remote).await.unwrap_err();
        assert!(err.to_string().contains("Local-Only"));
        assert_eq!(format_namespaced_tool("GitHub Tools", "create issue"), "mcp__github_tools__create_issue");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
