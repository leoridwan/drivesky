//! DriveSky Fail-Closed Security & Safety Crate.
//!
//! Provides four defense-in-depth layers:
//! - [`deny`] — Layer 1 Hard-Deny Engine (ReDoS-protected, never overridden by `confirmations = false`)
//! - [`rules`] — Layer 2 Always-Confirm, Layer 3 Multilingual Risk Floor, Layer 4 [`TypedLine`], and [`SafetyGate`]
//! - [`prompt_guard`] — Untrusted data fencing, bidi/control sanitization, and linear 64 KiB-capped secret redaction
//! - [`arbiter`] — Low-level input arbiter with `Esc Esc` kill switch, fail-safe `HooksLost`, and jitter filtering

pub mod arbiter;
pub mod deny;
pub mod prompt_guard;
pub mod rules;

pub use arbiter::{
    ArbiterDecision, DEFAULT_ESCAPE_WINDOW_MS, DEFAULT_POINTER_TOLERANCE_PX, EVENT_TAG,
    InputArbiter, InputEvent, MOUSE_JITTER_MIN_MOVES, MOUSE_JITTER_WINDOW_MS,
};
pub use deny::{
    AgentSpawnVerdict, BACKTRACK_LIMIT, DenyMatch, LINE_BREAKS, TargetPlatform,
    at_command_position, check_agent_spawn, check_deny, check_deny_for_platform, drop_carets,
    fancy_is_match_fail_closed, is_line_break, join_continuations, normalize_for_deny,
};
pub use prompt_guard::{
    MAX_REDACT_SCAN, REDACT_MARK, fence_untrusted, redact_secrets, redact_secrets_with_extra,
    sanitize_insert_text,
};
pub use rules::{
    SafetyAction, SafetyGate, SafetyVerdict, TYPED_LINE_CAP, TypedLine, heuristic_risk_score,
    is_backs_out, is_invisible_or_bidi, is_risky, normalize_key, normalize_risk_text,
};
