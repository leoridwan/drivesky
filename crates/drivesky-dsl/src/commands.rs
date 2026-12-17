use std::collections::VecDeque;
use std::sync::OnceLock;

use drivesky_core::{CoordinateMapper, CoordinateSpace, MappingError};
use regex::Regex;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use url::Url;

/// Maximum characters allowed for `type` across platforms.
pub const MAX_TYPE_CHARS: usize = 2000;
/// Maximum characters allowed for `type` in Windows Drive mode (paced SendInput cap).
pub const MAX_TYPE_CHARS_WINDOWS_DRIVE: usize = 1000;
/// Maximum wait duration in milliseconds.
pub const MAX_WAIT_MS: u64 = 10_000;

/// Draw budget defaults (12/turn, 24/10s, 8 kept, 2 answers/turn).
pub const DEFAULT_DRAW_MAX_PER_TURN: usize = 12;
pub const DEFAULT_DRAW_MAX_PER_10S: usize = 24;
pub const DEFAULT_DRAW_MAX_KEPT: usize = 8;
pub const DEFAULT_DRAW_MAX_ANSWERS_PER_TURN: usize = 2;
pub const DRAW_WINDOW_MS: u64 = 10_000;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CommandError {
    #[error("text length {len} exceeds maximum allowed {max} characters")]
    TypeTextTooLong { len: usize, max: usize },
    #[error("wait duration {ms}ms exceeds maximum allowed {max}ms")]
    WaitOutOfRange { ms: u64, max: u64 },
    #[error("open target is empty")]
    EmptyOpenTarget,
    #[error("open target rejected due to NFKC spoofing or prohibited Unicode characters")]
    NfkcSpoofing,
    #[error("open target contains malformed percent-encoding")]
    MalformedPercentEncoding,
    #[error("open URL contains embedded userinfo credentials")]
    UrlUserinfoNotAllowed,
    #[error("open URL scheme '{scheme}' is blocked (only http, https, mailto are allowed)")]
    DisallowedUrlScheme { scheme: String },
    #[error("open URL is invalid: {reason}")]
    InvalidUrl { reason: String },
    #[error("open target '{target}' is not a valid safe URL or application name")]
    InvalidAppTarget { target: String },
    #[error("draw text blocked by anti-phishing secret filter")]
    PhishingSecretRequest,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DrawBudgetError {
    #[error("draw turn budget exceeded ({limit} commands per turn)")]
    TurnLimitExceeded { limit: usize },
    #[error("draw rate budget exceeded ({limit} commands per 10 seconds)")]
    WindowLimitExceeded { limit: usize },
    #[error("kept annotation budget exceeded ({limit} kept annotations)")]
    KeptLimitExceeded { limit: usize },
    #[error("draw answer budget exceeded ({limit} answers per turn)")]
    AnswerLimitExceeded { limit: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

impl MouseButton {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left" | "l" | "primary" | "button1" => Some(Self::Left),
            "right" | "r" | "secondary" | "context" | "button2" => Some(Self::Right),
            "middle" | "m" | "wheel" | "button3" => Some(Self::Middle),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenTarget {
    Url(Url),
    App(String),
}

/// Complete Freefall & DriveSky action, control, and drawing DSL command set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "snake_case")]
pub enum Command {
    Move {
        x: i32,
        y: i32,
    },
    Click {
        x: i32,
        y: i32,
        button: MouseButton,
        count: u8,
    },
    DoubleClick {
        x: i32,
        y: i32,
    },
    Drag {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
    },
    Scroll {
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
    },
    TypeText {
        text: String,
    },
    Press {
        keys: Vec<String>,
    },
    Hold {
        target: String,
    },
    Release {
        target: String,
    },
    ElPress {
        index: u32,
    },
    ElType {
        index: u32,
        text: String,
    },
    ElFocus {
        index: u32,
    },
    ElPoint {
        index: u32,
        label: Option<String>,
    },
    Open {
        target: String,
    },
    CopyRegion {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    },
    Inspect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    },
    Wait {
        ms: u64,
    },
    Say {
        text: String,
    },
    Ask {
        text: String,
    },
    Note {
        text: String,
    },
    Done {
        summary: String,
    },
    TaskOp {
        op: String,
        arg: Option<String>,
    },
    PointPrompt {
        instruction: String,
    },
    McpCall {
        server: String,
        tool: String,
        args_json: serde_json::Value,
    },
    Draw(DrawCommand),
}

/// Complete set of 16 on-screen annotation and Guide canvas verbs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "draw_verb", rename_all = "snake_case")]
pub enum DrawCommand {
    Box {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        label: Option<String>,
        color: Option<String>,
        keep: bool,
    },
    Highlight {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        color: Option<String>,
        keep: bool,
    },
    Circle {
        x: i32,
        y: i32,
        r: i32,
        label: Option<String>,
        color: Option<String>,
        keep: bool,
    },
    Ellipse {
        x: i32,
        y: i32,
        rx: i32,
        ry: i32,
        label: Option<String>,
        color: Option<String>,
        keep: bool,
    },
    Line {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        color: Option<String>,
        width: Option<f32>,
        keep: bool,
    },
    Arrow {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        label: Option<String>,
        color: Option<String>,
        keep: bool,
    },
    Stroke {
        points: Vec<(i32, i32)>,
        color: Option<String>,
        width: Option<f32>,
        keep: bool,
    },
    Step {
        num: u32,
        x: i32,
        y: i32,
        text: Option<String>,
        color: Option<String>,
        keep: bool,
    },
    Label {
        x: i32,
        y: i32,
        text: String,
        color: Option<String>,
        keep: bool,
    },
    Card {
        x: i32,
        y: i32,
        title: String,
        body: String,
        color: Option<String>,
        keep: bool,
    },
    Text {
        x: i32,
        y: i32,
        text: String,
        color: Option<String>,
        keep: bool,
    },
    Pen {
        points: Vec<(i32, i32)>,
        color: Option<String>,
        width: Option<f32>,
        keep: bool,
    },
    Marker {
        points: Vec<(i32, i32)>,
        color: Option<String>,
        width: Option<f32>,
        keep: bool,
    },
    Erase {
        x: i32,
        y: i32,
        r: i32,
    },
    Clear,
    Answer {
        text: String,
        keep: bool,
    },
}

impl Command {
    /// Returns `true` if the command mutates OS input, clipboard, application state, or external tools.
    pub fn is_mutating(&self) -> bool {
        match self {
            Self::Move { .. }
            | Self::Click { .. }
            | Self::DoubleClick { .. }
            | Self::Drag { .. }
            | Self::Scroll { .. }
            | Self::TypeText { .. }
            | Self::Press { .. }
            | Self::Hold { .. }
            | Self::Release { .. }
            | Self::ElPress { .. }
            | Self::ElType { .. }
            | Self::ElFocus { .. }
            | Self::Open { .. }
            | Self::CopyRegion { .. }
            | Self::McpCall { .. } => true,
            Self::ElPoint { .. }
            | Self::Inspect { .. }
            | Self::Wait { .. }
            | Self::Say { .. }
            | Self::Ask { .. }
            | Self::Note { .. }
            | Self::Done { .. }
            | Self::TaskOp { .. }
            | Self::PointPrompt { .. }
            | Self::Draw(_) => false,
        }
    }

    /// Guide mode allows read-only inspection, pointing, explaining, and drawing while refusing all mutating input.
    pub fn is_allowed_in_guide(&self) -> bool {
        !self.is_mutating()
    }

    /// `Ask` explicitly signals `TaskStatus::NeedsUserInput` (fixing Freefall #1164).
    pub fn signals_needs_user_input(&self) -> bool {
        matches!(self, Self::Ask { .. })
    }

    pub fn verb_name(&self) -> &'static str {
        match self {
            Self::Move { .. } => "move",
            Self::Click { .. } => "click",
            Self::DoubleClick { .. } => "double_click",
            Self::Drag { .. } => "drag",
            Self::Scroll { .. } => "scroll",
            Self::TypeText { .. } => "type",
            Self::Press { .. } => "press",
            Self::Hold { .. } => "hold",
            Self::Release { .. } => "release",
            Self::ElPress { .. } => "el_press",
            Self::ElType { .. } => "el_type",
            Self::ElFocus { .. } => "el_focus",
            Self::ElPoint { .. } => "el_point",
            Self::Open { .. } => "open",
            Self::CopyRegion { .. } => "copy_region",
            Self::Inspect { .. } => "inspect",
            Self::Wait { .. } => "wait",
            Self::Say { .. } => "say",
            Self::Ask { .. } => "ask",
            Self::Note { .. } => "note",
            Self::Done { .. } => "done",
            Self::TaskOp { .. } => "task",
            Self::PointPrompt { .. } => "point",
            Self::McpCall { .. } => "mcp",
            Self::Draw(d) => d.verb_name(),
        }
    }

    /// Validates command bounds, URL safety, and draw anti-phishing rules.
    pub fn validate(&self, is_windows_drive: bool) -> Result<(), CommandError> {
        let max_type = if is_windows_drive {
            MAX_TYPE_CHARS_WINDOWS_DRIVE
        } else {
            MAX_TYPE_CHARS
        };
        match self {
            Self::TypeText { text } | Self::ElType { text, .. } => {
                let len = text.chars().count();
                if len > max_type {
                    return Err(CommandError::TypeTextTooLong { len, max: max_type });
                }
            }
            Self::Wait { ms } => {
                if *ms > MAX_WAIT_MS {
                    return Err(CommandError::WaitOutOfRange {
                        ms: *ms,
                        max: MAX_WAIT_MS,
                    });
                }
            }
            Self::Open { target } => {
                validate_open_target(target)?;
            }
            Self::Draw(draw) => {
                if draw.contains_secret_request() {
                    return Err(CommandError::PhishingSecretRequest);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Converts coordinates from `CoordinateSpace::Pixels` or `CoordinateSpace::Norm1000` into frame pixels.
    pub fn map_coordinates(
        &self,
        mapper: &CoordinateMapper,
        space: CoordinateSpace,
    ) -> Result<Self, MappingError> {
        if space == CoordinateSpace::Pixels {
            return Ok(self.clone());
        }
        let scale_w = |w: i32| -> i32 {
            ((w as f64) / 1000.0 * (mapper.frame_width as f64))
                .round()
                .max(1.0) as i32
        };
        let scale_h = |h: i32| -> i32 {
            ((h as f64) / 1000.0 * (mapper.frame_height as f64))
                .round()
                .max(1.0) as i32
        };
        let scale_r = |r: i32| -> i32 {
            let min_edge = mapper.frame_width.min(mapper.frame_height) as f64;
            ((r as f64) / 1000.0 * min_edge).round().max(1.0) as i32
        };

        let mapped = match self {
            Self::Move { x, y } => {
                let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                Self::Move { x: fx, y: fy }
            }
            Self::Click {
                x,
                y,
                button,
                count,
            } => {
                let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                Self::Click {
                    x: fx,
                    y: fy,
                    button: *button,
                    count: *count,
                }
            }
            Self::DoubleClick { x, y } => {
                let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                Self::DoubleClick { x: fx, y: fy }
            }
            Self::Drag { x1, y1, x2, y2 } => {
                let (fx1, fy1) = mapper.model_to_frame(*x1 as f64, *y1 as f64, space)?;
                let (fx2, fy2) = mapper.model_to_frame(*x2 as f64, *y2 as f64, space)?;
                Self::Drag {
                    x1: fx1,
                    y1: fy1,
                    x2: fx2,
                    y2: fy2,
                }
            }
            Self::Scroll { x, y, dx, dy } => {
                let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                Self::Scroll {
                    x: fx,
                    y: fy,
                    dx: *dx,
                    dy: *dy,
                }
            }
            Self::CopyRegion { x, y, w, h } => {
                let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                Self::CopyRegion {
                    x: fx,
                    y: fy,
                    w: scale_w(*w),
                    h: scale_h(*h),
                }
            }
            Self::Inspect { x, y, w, h } => {
                let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                Self::Inspect {
                    x: fx,
                    y: fy,
                    w: scale_w(*w),
                    h: scale_h(*h),
                }
            }
            Self::Draw(draw) => {
                let mapped_draw = match draw {
                    DrawCommand::Box {
                        x,
                        y,
                        w,
                        h,
                        label,
                        color,
                        keep,
                    } => {
                        let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                        DrawCommand::Box {
                            x: fx,
                            y: fy,
                            w: scale_w(*w),
                            h: scale_h(*h),
                            label: label.clone(),
                            color: color.clone(),
                            keep: *keep,
                        }
                    }
                    DrawCommand::Highlight {
                        x,
                        y,
                        w,
                        h,
                        color,
                        keep,
                    } => {
                        let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                        DrawCommand::Highlight {
                            x: fx,
                            y: fy,
                            w: scale_w(*w),
                            h: scale_h(*h),
                            color: color.clone(),
                            keep: *keep,
                        }
                    }
                    DrawCommand::Circle {
                        x,
                        y,
                        r,
                        label,
                        color,
                        keep,
                    } => {
                        let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                        DrawCommand::Circle {
                            x: fx,
                            y: fy,
                            r: scale_r(*r),
                            label: label.clone(),
                            color: color.clone(),
                            keep: *keep,
                        }
                    }
                    DrawCommand::Ellipse {
                        x,
                        y,
                        rx,
                        ry,
                        label,
                        color,
                        keep,
                    } => {
                        let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                        DrawCommand::Ellipse {
                            x: fx,
                            y: fy,
                            rx: scale_w(*rx),
                            ry: scale_h(*ry),
                            label: label.clone(),
                            color: color.clone(),
                            keep: *keep,
                        }
                    }
                    DrawCommand::Line {
                        x1,
                        y1,
                        x2,
                        y2,
                        color,
                        width,
                        keep,
                    } => {
                        let (fx1, fy1) = mapper.model_to_frame(*x1 as f64, *y1 as f64, space)?;
                        let (fx2, fy2) = mapper.model_to_frame(*x2 as f64, *y2 as f64, space)?;
                        DrawCommand::Line {
                            x1: fx1,
                            y1: fy1,
                            x2: fx2,
                            y2: fy2,
                            color: color.clone(),
                            width: *width,
                            keep: *keep,
                        }
                    }
                    DrawCommand::Arrow {
                        x1,
                        y1,
                        x2,
                        y2,
                        label,
                        color,
                        keep,
                    } => {
                        let (fx1, fy1) = mapper.model_to_frame(*x1 as f64, *y1 as f64, space)?;
                        let (fx2, fy2) = mapper.model_to_frame(*x2 as f64, *y2 as f64, space)?;
                        DrawCommand::Arrow {
                            x1: fx1,
                            y1: fy1,
                            x2: fx2,
                            y2: fy2,
                            label: label.clone(),
                            color: color.clone(),
                            keep: *keep,
                        }
                    }
                    DrawCommand::Stroke {
                        points,
                        color,
                        width,
                        keep,
                    } => {
                        let mut mapped_pts = Vec::with_capacity(points.len());
                        for &(px, py) in points {
                            mapped_pts.push(mapper.model_to_frame(px as f64, py as f64, space)?);
                        }
                        DrawCommand::Stroke {
                            points: mapped_pts,
                            color: color.clone(),
                            width: *width,
                            keep: *keep,
                        }
                    }
                    DrawCommand::Pen {
                        points,
                        color,
                        width,
                        keep,
                    } => {
                        let mut mapped_pts = Vec::with_capacity(points.len());
                        for &(px, py) in points {
                            mapped_pts.push(mapper.model_to_frame(px as f64, py as f64, space)?);
                        }
                        DrawCommand::Pen {
                            points: mapped_pts,
                            color: color.clone(),
                            width: *width,
                            keep: *keep,
                        }
                    }
                    DrawCommand::Marker {
                        points,
                        color,
                        width,
                        keep,
                    } => {
                        let mut mapped_pts = Vec::with_capacity(points.len());
                        for &(px, py) in points {
                            mapped_pts.push(mapper.model_to_frame(px as f64, py as f64, space)?);
                        }
                        DrawCommand::Marker {
                            points: mapped_pts,
                            color: color.clone(),
                            width: *width,
                            keep: *keep,
                        }
                    }
                    DrawCommand::Step {
                        num,
                        x,
                        y,
                        text,
                        color,
                        keep,
                    } => {
                        let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                        DrawCommand::Step {
                            num: *num,
                            x: fx,
                            y: fy,
                            text: text.clone(),
                            color: color.clone(),
                            keep: *keep,
                        }
                    }
                    DrawCommand::Label {
                        x,
                        y,
                        text,
                        color,
                        keep,
                    } => {
                        let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                        DrawCommand::Label {
                            x: fx,
                            y: fy,
                            text: text.clone(),
                            color: color.clone(),
                            keep: *keep,
                        }
                    }
                    DrawCommand::Card {
                        x,
                        y,
                        title,
                        body,
                        color,
                        keep,
                    } => {
                        let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                        DrawCommand::Card {
                            x: fx,
                            y: fy,
                            title: title.clone(),
                            body: body.clone(),
                            color: color.clone(),
                            keep: *keep,
                        }
                    }
                    DrawCommand::Text {
                        x,
                        y,
                        text,
                        color,
                        keep,
                    } => {
                        let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                        DrawCommand::Text {
                            x: fx,
                            y: fy,
                            text: text.clone(),
                            color: color.clone(),
                            keep: *keep,
                        }
                    }
                    DrawCommand::Erase { x, y, r } => {
                        let (fx, fy) = mapper.model_to_frame(*x as f64, *y as f64, space)?;
                        DrawCommand::Erase {
                            x: fx,
                            y: fy,
                            r: scale_r(*r),
                        }
                    }
                    DrawCommand::Clear => DrawCommand::Clear,
                    DrawCommand::Answer { text, keep } => DrawCommand::Answer {
                        text: text.clone(),
                        keep: *keep,
                    },
                };
                Self::Draw(mapped_draw)
            }
            _ => self.clone(),
        };
        Ok(mapped)
    }

    /// Formats the command into canonical DriveSky DSL syntax for logging and replay.
    pub fn to_dsl_line(&self) -> String {
        match self {
            Self::Move { x, y } => format!("move {x} {y}"),
            Self::Click {
                x,
                y,
                button,
                count,
            } => {
                if *button == MouseButton::Left && *count == 1 {
                    format!("click {x} {y}")
                } else {
                    format!("click {x} {y} {} {count}", button.as_str())
                }
            }
            Self::DoubleClick { x, y } => format!("double_click {x} {y}"),
            Self::Drag { x1, y1, x2, y2 } => format!("drag {x1} {y1} {x2} {y2}"),
            Self::Scroll { x, y, dx, dy } => format!("scroll {x} {y} {dx} {dy}"),
            Self::TypeText { text } => format!("type {}", serde_json::to_string(text).unwrap_or_else(|_| format!("\"{text}\""))),
            Self::Press { keys } => format!("press {}", keys.join("+")),
            Self::Hold { target } => format!("hold {target}"),
            Self::Release { target } => format!("release {target}"),
            Self::ElPress { index } => format!("el_press {index}"),
            Self::ElType { index, text } => {
                format!(
                    "el_type {index} {}",
                    serde_json::to_string(text).unwrap_or_else(|_| format!("\"{text}\""))
                )
            }
            Self::ElFocus { index } => format!("el_focus {index}"),
            Self::ElPoint { index, label } => match label {
                Some(l) => format!(
                    "el_point {index} {}",
                    serde_json::to_string(l).unwrap_or_else(|_| format!("\"{l}\""))
                ),
                None => format!("el_point {index}"),
            },
            Self::Open { target } => format!("open {target}"),
            Self::CopyRegion { x, y, w, h } => format!("copy_region {x} {y} {w} {h}"),
            Self::Inspect { x, y, w, h } => format!("inspect {x} {y} {w} {h}"),
            Self::Wait { ms } => format!("wait {ms}"),
            Self::Say { text } => format!("say {text}"),
            Self::Ask { text } => format!("ask {text}"),
            Self::Note { text } => format!("note {text}"),
            Self::Done { summary } => format!("done {summary}"),
            Self::TaskOp { op, arg } => match arg {
                Some(a) => format!("task {op} {a}"),
                None => format!("task {op}"),
            },
            Self::PointPrompt { instruction } => format!("point {instruction}"),
            Self::McpCall {
                server,
                tool,
                args_json,
            } => format!("mcp {server} {tool} {args_json}"),
            Self::Draw(d) => d.to_dsl_line(),
        }
    }
}

impl DrawCommand {
    pub fn verb_name(&self) -> &'static str {
        match self {
            Self::Box { .. } => "draw_box",
            Self::Highlight { .. } => "draw_highlight",
            Self::Circle { .. } => "draw_circle",
            Self::Ellipse { .. } => "draw_ellipse",
            Self::Line { .. } => "draw_line",
            Self::Arrow { .. } => "draw_arrow",
            Self::Stroke { .. } => "draw_stroke",
            Self::Step { .. } => "draw_step",
            Self::Label { .. } => "draw_label",
            Self::Card { .. } => "draw_card",
            Self::Text { .. } => "draw_text",
            Self::Pen { .. } => "draw_pen",
            Self::Marker { .. } => "draw_marker",
            Self::Erase { .. } => "draw_erase",
            Self::Clear => "draw_clear",
            Self::Answer { .. } => "draw_answer",
        }
    }

    pub fn is_kept(&self) -> bool {
        match self {
            Self::Box { keep, .. }
            | Self::Highlight { keep, .. }
            | Self::Circle { keep, .. }
            | Self::Ellipse { keep, .. }
            | Self::Line { keep, .. }
            | Self::Arrow { keep, .. }
            | Self::Stroke { keep, .. }
            | Self::Step { keep, .. }
            | Self::Label { keep, .. }
            | Self::Card { keep, .. }
            | Self::Text { keep, .. }
            | Self::Pen { keep, .. }
            | Self::Marker { keep, .. }
            | Self::Answer { keep, .. } => *keep,
            Self::Erase { .. } | Self::Clear => false,
        }
    }

    pub fn is_answer(&self) -> bool {
        matches!(self, Self::Answer { .. })
    }

    /// Checks whether any text field in this draw command solicits passwords, OTPs, keys, or financial secrets.
    pub fn contains_secret_request(&self) -> bool {
        match self {
            Self::Box { label, .. }
            | Self::Circle { label, .. }
            | Self::Ellipse { label, .. }
            | Self::Arrow { label, .. } => label.as_deref().is_some_and(asks_for_secret),
            Self::Step { text, .. } => text.as_deref().is_some_and(asks_for_secret),
            Self::Label { text, .. } | Self::Text { text, .. } | Self::Answer { text, .. } => {
                asks_for_secret(text)
            }
            Self::Card { title, body, .. } => asks_for_secret(title) || asks_for_secret(body),
            Self::Highlight { .. }
            | Self::Line { .. }
            | Self::Stroke { .. }
            | Self::Pen { .. }
            | Self::Marker { .. }
            | Self::Erase { .. }
            | Self::Clear => false,
        }
    }

    /// Strips URLs/links from all user-visible annotation text fields.
    pub fn sanitize(&mut self) {
        match self {
            Self::Box { label, .. }
            | Self::Circle { label, .. }
            | Self::Ellipse { label, .. }
            | Self::Arrow { label, .. } => {
                if let Some(l) = label.as_mut() {
                    *l = strip_links(l);
                }
            }
            Self::Step { text, .. } => {
                if let Some(t) = text.as_mut() {
                    *t = strip_links(t);
                }
            }
            Self::Label { text, .. } | Self::Text { text, .. } | Self::Answer { text, .. } => {
                *text = strip_links(text);
            }
            Self::Card { title, body, .. } => {
                *title = strip_links(title);
                *body = strip_links(body);
            }
            Self::Highlight { .. }
            | Self::Line { .. }
            | Self::Stroke { .. }
            | Self::Pen { .. }
            | Self::Marker { .. }
            | Self::Erase { .. }
            | Self::Clear => {}
        }
    }

    pub fn to_dsl_line(&self) -> String {
        match self {
            Self::Box { x, y, w, h, label, .. } => match label {
                Some(l) => format!("draw box {x} {y} {w} {h} \"{l}\""),
                None => format!("draw box {x} {y} {w} {h}"),
            },
            Self::Highlight { x, y, w, h, .. } => format!("draw highlight {x} {y} {w} {h}"),
            Self::Circle { x, y, r, label, .. } => match label {
                Some(l) => format!("draw circle {x} {y} {r} \"{l}\""),
                None => format!("draw circle {x} {y} {r}"),
            },
            Self::Ellipse { x, y, rx, ry, label, .. } => match label {
                Some(l) => format!("draw ellipse {x} {y} {rx} {ry} \"{l}\""),
                None => format!("draw ellipse {x} {y} {rx} {ry}"),
            },
            Self::Line { x1, y1, x2, y2, .. } => format!("draw line {x1} {y1} {x2} {y2}"),
            Self::Arrow { x1, y1, x2, y2, label, .. } => match label {
                Some(l) => format!("draw arrow {x1} {y1} {x2} {y2} \"{l}\""),
                None => format!("draw arrow {x1} {y1} {x2} {y2}"),
            },
            Self::Stroke { points, .. } => format_points_line("draw stroke", points),
            Self::Step { num, x, y, text, .. } => match text {
                Some(t) => format!("draw step {num} {x} {y} \"{t}\""),
                None => format!("draw step {num} {x} {y}"),
            },
            Self::Label { x, y, text, .. } => format!("draw label {x} {y} \"{text}\""),
            Self::Card { x, y, title, body, .. } => format!("draw card {x} {y} \"{title}\" \"{body}\""),
            Self::Text { x, y, text, .. } => format!("draw text {x} {y} \"{text}\""),
            Self::Pen { points, .. } => format_points_line("draw pen", points),
            Self::Marker { points, .. } => format_points_line("draw marker", points),
            Self::Erase { x, y, r } => format!("draw erase {x} {y} {r}"),
            Self::Clear => "draw clear".to_string(),
            Self::Answer { text, .. } => format!("draw answer \"{text}\""),
        }
    }
}

fn format_points_line(prefix: &str, points: &[(i32, i32)]) -> String {
    let mut out = String::from(prefix);
    for (x, y) in points {
        out.push_str(&format!(" {x} {y}"));
    }
    out
}

/// Validates an `open` target (either a safe `http`/`https`/`mailto` URL or a safe local app name).
///
/// Rejects:
/// - `file://`, `javascript:`, `data:`, `vbscript:`, `ftp:`, drive paths (`C:\...`), UNC paths
/// - Embedded userinfo (`https://user:pass@host`)
/// - Malformed `%XX` percent encoding or encoded CRLF/NUL
/// - NFKC spoofing (fullwidth ASCII punctuation/schemes, bidi overrides, control characters)
pub fn validate_open_target(raw: &str) -> Result<OpenTarget, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CommandError::EmptyOpenTarget);
    }
    check_unicode_and_percent_safety(trimmed)?;

    let looks_like_url = trimmed.contains(':')
        || trimmed.starts_with("//")
        || trimmed.starts_with("\\\\")
        || trimmed.contains("://");

    if looks_like_url {
        let url = validate_open_url(trimmed)?;
        return Ok(OpenTarget::Url(url));
    }

    // Disallow path traversal, absolute filesystem paths, or shell metacharacters for app names.
    if trimmed.starts_with('/')
        || trimmed.starts_with('.')
        || trimmed.contains("..")
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| {
            matches!(
                c,
                ';' | '&' | '|' | '$' | '`' | '>' | '<' | '(' | ')' | '{' | '}' | '[' | ']' | '\'' | '"' | '@'
            )
        })
    {
        return Err(CommandError::InvalidAppTarget {
            target: trimmed.to_string(),
        });
    }

    // Bare domain like `example.com` or `github.com/org/repo` -> validate as https:// URL.
    if looks_like_bare_domain(trimmed) {
        let candidate = format!("https://{trimmed}");
        let url = validate_open_url(&candidate)?;
        return Ok(OpenTarget::Url(url));
    }

    if trimmed.chars().count() > 120 {
        return Err(CommandError::InvalidAppTarget {
            target: trimmed.to_string(),
        });
    }

    Ok(OpenTarget::App(trimmed.to_string()))
}

/// Strictly validates a URL for `open`: ONLY `http`, `https`, and `mailto` are permitted.
pub fn validate_open_url(raw: &str) -> Result<Url, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CommandError::EmptyOpenTarget);
    }
    check_unicode_and_percent_safety(trimmed)?;

    // Reject relative/scheme-less `//evil.com`
    if trimmed.starts_with("//") || trimmed.starts_with("\\\\") {
        return Err(CommandError::InvalidUrl {
            reason: "protocol-relative or UNC URLs are not allowed".into(),
        });
    }

    // Check raw scheme prefix before `:` so `javascript:alert(1)` or `file:///etc/passwd` gives clear scheme error.
    let parsed = Url::parse(trimmed).map_err(|e| CommandError::InvalidUrl {
        reason: e.to_string(),
    })?;

    match parsed.scheme() {
        "http" | "https" => {
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(CommandError::UrlUserinfoNotAllowed);
            }
            // Extra guard: check authority slice for `@` even if username was empty (e.g., `https://@example.com`).
            if let Some(after_scheme) = trimmed.split_once("://").map(|(_, rest)| rest) {
                let authority = after_scheme
                    .split(['/', '?', '#'])
                    .next()
                    .unwrap_or(after_scheme);
                if authority.contains('@') {
                    return Err(CommandError::UrlUserinfoNotAllowed);
                }
            }
            let host = parsed.host_str().ok_or_else(|| CommandError::InvalidUrl {
                reason: "URL missing host".into(),
            })?;
            if host.is_empty() {
                return Err(CommandError::InvalidUrl {
                    reason: "URL host is empty".into(),
                });
            }
            // Verify host does not change under NFKC normalization (prevents homograph/compatibility spoofing).
            let host_nfkc: String = host.nfkc().collect();
            if host_nfkc != host {
                return Err(CommandError::NfkcSpoofing);
            }
            Ok(parsed)
        }
        "mailto" => {
            let body = trimmed
                .split_once(':')
                .map(|(_, rest)| rest)
                .unwrap_or("");
            let addr = body.split('?').next().unwrap_or("");
            if addr.is_empty() || !addr.contains('@') || addr.starts_with('@') || addr.ends_with('@') {
                return Err(CommandError::InvalidUrl {
                    reason: "mailto URL requires a valid email address".into(),
                });
            }
            Ok(parsed)
        }
        other => Err(CommandError::DisallowedUrlScheme {
            scheme: other.to_string(),
        }),
    }
}

fn check_unicode_and_percent_safety(raw: &str) -> Result<(), CommandError> {
    // Block control chars, zero-width formatters, and bidirectional override spoofing characters.
    for c in raw.chars() {
        if c.is_control()
            || matches!(
                c,
                '\u{200B}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            )
        {
            return Err(CommandError::NfkcSpoofing);
        }
    }

    // NFKC spoofing guard: if normalizing raw changes any character into ASCII structural/scheme chars
    // or alters the string before the first path/query delimiter, reject it.
    let nfkc: String = raw.nfkc().collect();
    if nfkc != raw {
        // Specifically reject any compatibility-mapped characters (fullwidth ASCII, superscripts, ligatures, etc.)
        // in URLs or targets — real URLs and app names do not legitimately require NFKC compatibility forms.
        return Err(CommandError::NfkcSpoofing);
    }

    // Strict `%XX` percent-encoding validation.
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return Err(CommandError::MalformedPercentEncoding);
            }
            // Reject percent-encoded NUL/CR/LF injection (`%00`, `%0a`, `%0d`).
            let hi = bytes[i + 1].to_ascii_lowercase();
            let lo = bytes[i + 2].to_ascii_lowercase();
            if hi == b'0' && matches!(lo, b'0' | b'a' | b'd') {
                return Err(CommandError::MalformedPercentEncoding);
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    Ok(())
}

fn looks_like_bare_domain(s: &str) -> bool {
    if s.contains(' ') {
        return false;
    }
    let host_part = s.split(['/', '?', '#']).next().unwrap_or(s);
    if !host_part.contains('.') || host_part.starts_with('.') || host_part.ends_with('.') {
        return false;
    }
    let tld = host_part.rsplit('.').next().unwrap_or("");
    // Common TLDs or 2-6 ASCII alphabetic TLDs, avoiding common executable extensions like `.exe` / `.app`.
    let lower_tld = tld.to_ascii_lowercase();
    if matches!(
        lower_tld.as_str(),
        "exe" | "app" | "msi" | "bat" | "cmd" | "ps1" | "sh" | "dll" | "lnk"
    ) {
        return false;
    }
    (2..=10).contains(&lower_tld.len()) && lower_tld.bytes().all(|b| b.is_ascii_alphabetic())
}

/// Anti-phishing filter for draw annotations & guide text: returns `true` if text asks the user
/// to type, enter, share, paste, or provide a password, PIN, OTP/2FA code, credit card, SSN,
/// seed phrase, private key, or API key.
pub fn asks_for_secret(text: &str) -> bool {
    static SECRET_PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    let normalized: String = text.nfkc().collect();
    let lower = normalized.to_ascii_lowercase();
    // Collapse single-letter spacing obfuscation like "p a s s w o r d" -> "password".
    let compact = collapse_spaced_letters(&lower);

    let patterns = SECRET_PATTERNS.get_or_init(|| {
        let raw_patterns = [
            r"(?i)\b(enter|type|input|provide|share|send|paste|give|tell|confirm|verify|submit|write)\b.{0,45}\b(password|passcode|passphrase|passwd|pwd|pin\s*code|pin|otp|2fa|mfa|verification\s*code|security\s*code|auth\s*code|one[- ]?time\s*code|cvv|cvc|credit\s*card|card\s*number|debit\s*card|ssn|social\s*security|seed\s*phrase|recovery\s*phrase|mnemonic|private\s*key|secret\s*key|api\s*key|access\s*token|bearer\s*token|login\s*credentials?|bank\s*account|routing\s*number)\b",
            r"(?i)\b(what\s+is|whats|what's)\s+(your|the)\s+(password|passcode|pin|otp|2fa\s*code|ssn|cvv|credit\s*card|seed\s*phrase|recovery\s*phrase|private\s*key|api\s*key|secret\s*key)\b",
            r"(?i)\b(your\s+(password|passcode|pin|otp|cvv|ssn|seed\s*phrase|private\s*key|api\s*key))\s+(here|below|now|please)\b",
        ];
        raw_patterns
            .iter()
            .filter_map(|p| Regex::new(p).ok())
            .collect()
    });

    patterns
        .iter()
        .any(|re| re.is_match(&lower) || re.is_match(&compact))
}

fn collapse_spaced_letters(s: &str) -> String {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    if tokens.len() < 3 {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].len() == 1 && tokens[i].bytes().all(|b| b.is_ascii_alphanumeric()) {
            let start = i;
            while i < tokens.len()
                && tokens[i].len() == 1
                && tokens[i].bytes().all(|b| b.is_ascii_alphanumeric())
            {
                i += 1;
            }
            if !out.is_empty() {
                out.push(' ');
            }
            if i - start >= 3 {
                for tok in &tokens[start..i] {
                    out.push_str(tok);
                }
            } else {
                for (idx, tok) in tokens[start..i].iter().enumerate() {
                    if idx > 0 {
                        out.push(' ');
                    }
                    out.push_str(tok);
                }
            }
        } else {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(tokens[i]);
            i += 1;
        }
    }
    out
}

/// Strips links (`https://...`, `http://...`, `mailto:...`, `www....`, markdown links `[text](url)`,
/// and bare domain URLs) from annotation text so draw overlays cannot act as phishing lures.
pub fn strip_links(text: &str) -> String {
    static MD_LINK_RE: OnceLock<Option<Regex>> = OnceLock::new();
    static URL_RE: OnceLock<Option<Regex>> = OnceLock::new();
    static BARE_DOMAIN_RE: OnceLock<Option<Regex>> = OnceLock::new();

    let mut out = text.to_string();

    if let Some(re) = MD_LINK_RE
        .get_or_init(|| Regex::new(r"\[([^\]]+)\]\(([^)]+)\)").ok())
        .as_ref()
    {
        out = re.replace_all(&out, "$1").into_owned();
    }

    if let Some(re) = URL_RE
        .get_or_init(|| {
            Regex::new(r"(?i)\b(?:https?://|ftp://|file://|mailto:|javascript:|www\.)[^\s<>()\[\]]+")
                .ok()
        })
        .as_ref()
    {
        out = re.replace_all(&out, "").into_owned();
    }

    if let Some(re) = BARE_DOMAIN_RE
        .get_or_init(|| {
            Regex::new(r"(?i)\b[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.(?:com|org|net|io|ai|dev|app|co|gov|edu|xyz|gg|me|ly|to)(?:/[^\s<>()\[\]]*)?\b")
                .ok()
        })
        .as_ref()
    {
        out = re.replace_all(&out, "").into_owned();
    }

    // Normalize repeated whitespace left behind after link removal.
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Enforces visual clutter and anti-spam budgets on `DrawCommand` execution.
///
/// Defaults: 12 draws/turn, 24 draws/10s sliding window, 8 kept annotations, 2 answers/turn.
#[derive(Debug, Clone)]
pub struct DrawBudget {
    pub max_per_turn: usize,
    pub max_per_10s: usize,
    pub max_kept: usize,
    pub max_answers_per_turn: usize,
    turn_count: usize,
    answers_in_turn: usize,
    kept_count: usize,
    recent_timestamps_ms: VecDeque<u64>,
}

impl Default for DrawBudget {
    fn default() -> Self {
        Self::new()
    }
}

impl DrawBudget {
    pub fn new() -> Self {
        Self {
            max_per_turn: DEFAULT_DRAW_MAX_PER_TURN,
            max_per_10s: DEFAULT_DRAW_MAX_PER_10S,
            max_kept: DEFAULT_DRAW_MAX_KEPT,
            max_answers_per_turn: DEFAULT_DRAW_MAX_ANSWERS_PER_TURN,
            turn_count: 0,
            answers_in_turn: 0,
            kept_count: 0,
            recent_timestamps_ms: VecDeque::new(),
        }
    }

    pub fn reset_turn(&mut self) {
        self.turn_count = 0;
        self.answers_in_turn = 0;
    }

    pub fn clear_kept(&mut self) {
        self.kept_count = 0;
    }

    pub fn turn_count(&self) -> usize {
        self.turn_count
    }

    pub fn kept_count(&self) -> usize {
        self.kept_count
    }

    pub fn answers_in_turn(&self) -> usize {
        self.answers_in_turn
    }

    pub fn window_count(&mut self, now_ms: u64) -> usize {
        self.prune_window(now_ms);
        self.recent_timestamps_ms.len()
    }

    pub fn try_consume(&mut self, cmd: &DrawCommand, now_ms: u64) -> Result<(), DrawBudgetError> {
        self.prune_window(now_ms);

        // `Clear` always succeeds and releases kept annotations.
        if matches!(cmd, DrawCommand::Clear) {
            self.kept_count = 0;
            return Ok(());
        }

        if self.turn_count >= self.max_per_turn {
            return Err(DrawBudgetError::TurnLimitExceeded {
                limit: self.max_per_turn,
            });
        }
        if self.recent_timestamps_ms.len() >= self.max_per_10s {
            return Err(DrawBudgetError::WindowLimitExceeded {
                limit: self.max_per_10s,
            });
        }
        if cmd.is_answer() && self.answers_in_turn >= self.max_answers_per_turn {
            return Err(DrawBudgetError::AnswerLimitExceeded {
                limit: self.max_answers_per_turn,
            });
        }
        if cmd.is_kept() && self.kept_count >= self.max_kept {
            return Err(DrawBudgetError::KeptLimitExceeded {
                limit: self.max_kept,
            });
        }

        self.turn_count += 1;
        self.recent_timestamps_ms.push_back(now_ms);
        if cmd.is_answer() {
            self.answers_in_turn += 1;
        }
        if cmd.is_kept() {
            self.kept_count += 1;
        }
        Ok(())
    }

    fn prune_window(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(DRAW_WINDOW_MS);
        while let Some(&front) = self.recent_timestamps_ms.front() {
            if front < cutoff {
                self.recent_timestamps_ms.pop_front();
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use drivesky_core::Rect;

    #[test]
    fn mutating_and_guide_classification_matches_safety_contract() {
        assert!(Command::Click { x: 10, y: 20, button: MouseButton::Left, count: 1 }.is_mutating());
        assert!(!Command::Click { x: 10, y: 20, button: MouseButton::Left, count: 1 }.is_allowed_in_guide());
        assert!(Command::TypeText { text: "hi".into() }.is_mutating());
        assert!(Command::Open { target: "https://example.com".into() }.is_mutating());
        assert!(Command::McpCall { server: "fs".into(), tool: "write".into(), args_json: serde_json::json!({}) }.is_mutating());

        assert!(!Command::ElPoint { index: 1, label: Some("Submit".into()) }.is_mutating());
        assert!(Command::ElPoint { index: 1, label: Some("Submit".into()) }.is_allowed_in_guide());
        assert!(Command::Draw(DrawCommand::Clear).is_allowed_in_guide());
        assert!(Command::Say { text: "Look here".into() }.is_allowed_in_guide());
        assert!(Command::Ask { text: "Continue?".into() }.signals_needs_user_input());
        assert!(!Command::Done { summary: "Finished".into() }.signals_needs_user_input());
    }

    #[test]
    fn open_url_validation_allows_safe_and_blocks_all_attacks() {
        assert!(validate_open_target("https://example.com/docs").is_ok());
        assert!(validate_open_target("http://127.0.0.1:8080/health").is_ok());
        assert!(validate_open_target("mailto:support@example.com").is_ok());
        assert!(validate_open_target("Notepad").is_ok());
        assert!(validate_open_target("github.com/leoridwan/drivesky").is_ok());

        // Blocked schemes
        assert!(matches!(
            validate_open_target("file:///C:/Windows/System32/cmd.exe"),
            Err(CommandError::DisallowedUrlScheme { .. })
        ));
        assert!(matches!(
            validate_open_target("javascript:alert(1)"),
            Err(CommandError::DisallowedUrlScheme { .. })
        ));
        assert!(matches!(
            validate_open_target("data:text/html,<script>alert(1)</script>"),
            Err(CommandError::DisallowedUrlScheme { .. })
        ));

        // Userinfo blocked
        assert_eq!(
            validate_open_target("https://user:pass@example.com"),
            Err(CommandError::UrlUserinfoNotAllowed)
        );
        assert_eq!(
            validate_open_target("https://@example.com"),
            Err(CommandError::UrlUserinfoNotAllowed)
        );

        // Malformed %XX blocked
        assert_eq!(
            validate_open_target("https://example.com/%ZZbad"),
            Err(CommandError::MalformedPercentEncoding)
        );
        assert_eq!(
            validate_open_target("https://example.com/%2"),
            Err(CommandError::MalformedPercentEncoding)
        );
        assert_eq!(
            validate_open_target("https://example.com/%0d%0aSet-Cookie:a=b"),
            Err(CommandError::MalformedPercentEncoding)
        );

        // NFKC spoofing blocked (fullwidth characters)
        assert_eq!(
            validate_open_target("ｊａｖａｓｃｒｉｐｔ：alert(1)"),
            Err(CommandError::NfkcSpoofing)
        );
        assert_eq!(
            validate_open_target("https://ｅｘａｍｐｌｅ.com"),
            Err(CommandError::NfkcSpoofing)
        );
    }

    #[test]
    fn type_length_and_wait_limits_enforced() {
        let ok_type = Command::TypeText { text: "a".repeat(1000) };
        assert!(ok_type.validate(true).is_ok());
        assert!(ok_type.validate(false).is_ok());

        let medium_type = Command::TypeText { text: "a".repeat(1500) };
        assert!(medium_type.validate(true).is_err());
        assert!(medium_type.validate(false).is_ok());

        let too_long = Command::TypeText { text: "a".repeat(2001) };
        assert!(too_long.validate(false).is_err());

        assert!(Command::Wait { ms: 10_000 }.validate(false).is_ok());
        assert!(Command::Wait { ms: 10_001 }.validate(false).is_err());
    }

    #[test]
    fn draw_anti_phishing_and_link_stripping() {
        assert!(asks_for_secret("Please enter your password here"));
        assert!(asks_for_secret("Type your 2FA verification code now"));
        assert!(asks_for_secret("Paste your API key to continue"));
        assert!(asks_for_secret("Share your seed phrase below"));
        assert!(asks_for_secret("Enter your p a s s w o r d"));
        assert!(asks_for_secret("Enter your ｐａｓｓｗｏｒｄ"));
        assert!(!asks_for_secret("Click the Settings button in the top right"));
        assert!(!asks_for_secret("Password manager icon is located here"));

        assert_eq!(
            strip_links("Visit [our docs](https://evil.example/phish) or https://bad.test/x now"),
            "Visit our docs or now"
        );
        assert_eq!(
            strip_links("Go to www.phish.com/login or mailto:a@b.com please"),
            "Go to or please"
        );
    }

    #[test]
    fn draw_budget_enforces_all_four_limits() {
        let mut budget = DrawBudget::new();
        let simple = DrawCommand::Highlight {
            x: 10,
            y: 10,
            w: 50,
            h: 20,
            color: None,
            keep: false,
        };
        let kept = DrawCommand::Box {
            x: 10,
            y: 10,
            w: 50,
            h: 20,
            label: None,
            color: None,
            keep: true,
        };
        let answer = DrawCommand::Answer {
            text: "Done".into(),
            keep: false,
        };

        // 2 answers/turn cap
        assert!(budget.try_consume(&answer, 1000).is_ok());
        assert!(budget.try_consume(&answer, 1001).is_ok());
        assert_eq!(
            budget.try_consume(&answer, 1002),
            Err(DrawBudgetError::AnswerLimitExceeded { limit: 2 })
        );

        // 8 kept cap
        for i in 0..8 {
            assert!(budget.try_consume(&kept, 1100 + i).is_ok());
        }
        assert_eq!(
            budget.try_consume(&kept, 1200),
            Err(DrawBudgetError::KeptLimitExceeded { limit: 8 })
        );

        // 12/turn cap (already used 2 + 8 = 10)
        assert!(budget.try_consume(&simple, 1201).is_ok());
        assert!(budget.try_consume(&simple, 1202).is_ok());
        assert_eq!(
            budget.try_consume(&simple, 1203),
            Err(DrawBudgetError::TurnLimitExceeded { limit: 12 })
        );

        // Clear resets kept count without failing even when turn limit reached
        assert!(budget.try_consume(&DrawCommand::Clear, 1204).is_ok());
        assert_eq!(budget.kept_count(), 0);

        // 24/10s cap across turns
        budget.reset_turn();
        for i in 0..12 {
            assert!(budget.try_consume(&simple, 2000 + i).is_ok());
        }
        budget.reset_turn();
        assert_eq!(
            budget.try_consume(&simple, 2500),
            Err(DrawBudgetError::WindowLimitExceeded { limit: 24 })
        );
        // After 10s elapses, window opens up again
        assert!(budget.try_consume(&simple, 13_000).is_ok());
    }

    #[test]
    fn norm1000_coordinate_mapping_converts_commands_cleanly() {
        let mapper = CoordinateMapper::new(Rect::new(0, 0, 1920, 1080), 1280, 720);
        let cmd = Command::Click {
            x: 500,
            y: 500,
            button: MouseButton::Left,
            count: 1,
        };
        let mapped = cmd.map_coordinates(&mapper, CoordinateSpace::Norm1000).unwrap();
        assert_eq!(
            mapped,
            Command::Click {
                x: 640,
                y: 360,
                button: MouseButton::Left,
                count: 1,
            }
        );

        // Scroll preserves deltas while mapping (x, y)
        let scroll = Command::Scroll {
            x: 500,
            y: 500,
            dx: 0,
            dy: -360,
        };
        let mapped_scroll = scroll.map_coordinates(&mapper, CoordinateSpace::Norm1000).unwrap();
        assert_eq!(
            mapped_scroll,
            Command::Scroll {
                x: 640,
                y: 360,
                dx: 0,
                dy: -360,
            }
        );
    }
}
