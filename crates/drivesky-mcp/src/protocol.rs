//! JSON-RPC 2.0 & Model Context Protocol (MCP) wire types and constant-time Bearer auth.

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// MCP protocol version advertised during `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Minimum required length for HTTP loopback Bearer tokens.
pub const MIN_BEARER_TOKEN_LEN: usize = 32;

/// Domain separation key for constant-time HMAC token comparison.
const BEARER_HMAC_DOMAIN: &[u8] = b"drivesky-mcp-bearer-constant-time-v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcRequest {
    pub fn new(id: Value, method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id: Some(id),
            method: method.into(),
            params,
        }
    }

    pub fn notification(method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id: None,
            method: method.into(),
            params,
        }
    }

    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, error: JsonRpcError) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcError {
    pub fn parse_error(msg: impl Into<String>) -> Self {
        Self {
            code: -32700,
            message: msg.into(),
            data: None,
        }
    }

    pub fn invalid_request(msg: impl Into<String>) -> Self {
        Self {
            code: -32600,
            message: msg.into(),
            data: None,
        }
    }

    pub fn method_not_found(method: &str) -> Self {
        Self {
            code: -32601,
            message: format!("Method not found: {method}"),
            data: None,
        }
    }

    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self {
            code: -32602,
            message: msg.into(),
            data: None,
        }
    }

    pub fn internal_error(msg: impl Into<String>) -> Self {
        Self {
            code: -32603,
            message: msg.into(),
            data: None,
        }
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            code: -32003,
            message: msg.into(),
            data: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpServerInfo {
    pub name: String,
    pub version: String,
}

impl Default for McpServerInfo {
    fn default() -> Self {
        Self {
            name: "drivesky".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolDef {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpContent {
    Text {
        text: String,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolResult {
    pub content: Vec<McpContent>,
    #[serde(rename = "isError", default)]
    pub is_error: bool,
}

impl McpToolResult {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![McpContent::Text { text: text.into() }],
            is_error: false,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![McpContent::Text {
                text: message.into(),
            }],
            is_error: true,
        }
    }

    pub fn with_image(text: impl Into<String>, base64_data: String, mime_type: &str) -> Self {
        Self {
            content: vec![
                McpContent::Text { text: text.into() },
                McpContent::Image {
                    data: base64_data,
                    mime_type: mime_type.to_string(),
                },
            ],
            is_error: false,
        }
    }
}

/// Validates that a bearer token meets DriveSky's fail-closed entropy/character policy:
/// at least 32 printable non-whitespace ASCII characters (`0x21..=0x7E`).
pub fn is_valid_bearer_token(token: &str) -> bool {
    token.len() >= MIN_BEARER_TOKEN_LEN
        && token.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

/// Constant-time Bearer token verifier using HMAC-SHA256 verification.
///
/// Accepts either a raw `Authorization` header (`"Bearer <token>"`, case-insensitive scheme)
/// or rejects malformed headers. Enforces `>= 32` printable ASCII characters on both the
/// configured secret and the supplied candidate.
pub fn verify_bearer_token_constant_time(expected: &str, auth_header: &str) -> bool {
    if !is_valid_bearer_token(expected) {
        return false;
    }

    let trimmed = auth_header.trim();
    let mut parts = trimmed.split_whitespace();
    let Some(scheme) = parts.next() else {
        return false;
    };
    let Some(candidate) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || !scheme.eq_ignore_ascii_case("bearer") {
        return false;
    }
    if !is_valid_bearer_token(candidate) {
        return false;
    }

    let Ok(mut mac_expected) = HmacSha256::new_from_slice(BEARER_HMAC_DOMAIN) else {
        return false;
    };
    mac_expected.update(expected.as_bytes());
    let expected_tag = mac_expected.finalize().into_bytes();

    let Ok(mut mac_candidate) = HmacSha256::new_from_slice(BEARER_HMAC_DOMAIN) else {
        return false;
    };
    mac_candidate.update(candidate.as_bytes());
    mac_candidate.verify_slice(&expected_tag).is_ok()
}
