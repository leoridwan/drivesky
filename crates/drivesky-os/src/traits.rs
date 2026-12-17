use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use drivesky_core::{AxElement, CaptureScope, CapturedFrame, MonitorInfo, WindowInfo};
use serde::{Deserialize, Serialize};

/// Mouse button identifier for pointer actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Platform-independent OS action executed in either Drive or Background mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum OsAction {
    Move {
        x: i32,
        y: i32,
    },
    Click {
        x: i32,
        y: i32,
        button: MouseButton,
    },
    DoubleClick {
        x: i32,
        y: i32,
        button: MouseButton,
    },
    Drag {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        button: MouseButton,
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
    PressKeys {
        keys: Vec<String>,
    },
    HoldKey {
        key: String,
    },
    ReleaseKey {
        key: String,
    },
    ReleaseAll,
    ElPress {
        element_index: u32,
    },
    ElType {
        element_index: u32,
        text: String,
    },
    ElFocus {
        element_index: u32,
    },
    OpenTarget {
        target: String,
    },
}

/// Low-level OS input hook events used for Esc-Esc emergency stop and user-takeover detection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OsHookEvent {
    KeyDown {
        vk: u16,
        is_escape: bool,
        tag: usize,
        ts_ms: u64,
    },
    MouseDown {
        tag: usize,
        ts_ms: u64,
    },
    MouseMove {
        x: i32,
        y: i32,
        tag: usize,
        ts_ms: u64,
    },
    Scroll {
        tag: usize,
        ts_ms: u64,
    },
    /// Fail-safe signal emitted when the hook loop fails or hooks could not be installed.
    HooksLost,
}

/// Unified native OS backend abstraction implemented by Windows, macOS, and Mock backends.
pub trait OsBackend: Send + Sync {
    fn platform_name(&self) -> &'static str;

    fn enumerate_monitors(&self) -> Result<Vec<MonitorInfo>>;

    fn enumerate_windows(&self) -> Result<Vec<WindowInfo>>;

    fn resolve_target_app(&self, query: &str) -> Result<WindowInfo>;

    fn capture_frame(
        &self,
        scope: &CaptureScope,
        max_edge: u32,
        jpeg_quality: u8,
        mask_passwords: bool,
        seq: u64,
    ) -> Result<CapturedFrame>;

    fn query_ax_elements(&self, scope: &CaptureScope) -> Result<Vec<AxElement>>;

    fn execute_drive(&self, action: &OsAction, scope: &CaptureScope) -> Result<String>;

    fn execute_background(&self, action: &OsAction, scope: &CaptureScope) -> Result<String>;

    fn open_target(&self, target: &str) -> Result<String>;

    fn cursor_position(&self) -> Option<(i32, i32)>;

    fn is_foreground_elevated(&self) -> bool;

    fn speak_tts(&self, text: &str, rate: f32) -> Result<()>;

    fn stop_tts(&self);

    fn clipboard_get(&self) -> Result<String>;

    fn clipboard_set(&self, text: &str) -> Result<()>;

    fn drain_hook_events(&self) -> Vec<OsHookEvent>;

    fn let_go_all(&self);
}

/// Current UNIX timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Maps well-known executable names (including UWP app names) to user-friendly display names.
pub fn friendly_app_name(process_name: &str) -> String {
    let trimmed = process_name.trim();
    let lower = trimmed.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".app"))
        .unwrap_or(&lower);

    match stem {
        "calculatorapp" | "calc" => "Calculator".to_string(),
        "notepad" => "Notepad".to_string(),
        "msedge" => "Microsoft Edge".to_string(),
        "chrome" => "Google Chrome".to_string(),
        "firefox" => "Firefox".to_string(),
        "brave" => "Brave".to_string(),
        "code" => "Visual Studio Code".to_string(),
        "windowsterminal" | "wt" => "Windows Terminal".to_string(),
        "explorer" => "File Explorer".to_string(),
        "mspaint" => "Paint".to_string(),
        "winword" => "Microsoft Word".to_string(),
        "excel" => "Microsoft Excel".to_string(),
        "powerpnt" => "Microsoft PowerPoint".to_string(),
        "outlook" | "olk" => "Outlook".to_string(),
        "teams" | "ms-teams" => "Microsoft Teams".to_string(),
        "slack" => "Slack".to_string(),
        "discord" => "Discord".to_string(),
        "spotify" => "Spotify".to_string(),
        "snippingtool" => "Snipping Tool".to_string(),
        "systemsettings" => "Settings".to_string(),
        "taskmgr" => "Task Manager".to_string(),
        "photos" | "microsoft.photos" => "Photos".to_string(),
        "onenote" => "OneNote".to_string(),
        "obs64" | "obs" => "OBS Studio".to_string(),
        _ => {
            // Preserve original casing while stripping trailing .exe/.app
            let raw = if trimmed.len() >= 4
                && (trimmed[trimmed.len() - 4..].eq_ignore_ascii_case(".exe")
                    || trimmed[trimmed.len() - 4..].eq_ignore_ascii_case(".app"))
            {
                &trimmed[..trimmed.len() - 4]
            } else {
                trimmed
            };
            if raw.is_empty() {
                "Unknown App".to_string()
            } else {
                raw.to_string()
            }
        }
    }
}

/// Returns true if the window represents Windows Terminal, which cannot be safely isolated
/// in Private App mode due to ConPTY/DXGI multi-tab hosting limitations.
pub fn is_windows_terminal(win: &WindowInfo) -> bool {
    let proc_lower = win.process_name.to_ascii_lowercase();
    let friendly_lower = win.friendly_name.to_ascii_lowercase();
    proc_lower == "windowsterminal.exe"
        || proc_lower == "windowsterminal"
        || proc_lower == "wt.exe"
        || friendly_lower == "windows terminal"
}

/// Resolves a target application window from a list of visible windows using
/// friendly name, executable name, title, and UWP re-attribution matching.
///
/// Explicitly refuses `WindowsTerminal` in targeted/private mode with a helpful message.
pub fn resolve_window_from_list(windows: &[WindowInfo], query: &str) -> Result<WindowInfo> {
    let q_raw = query.trim();
    if q_raw.is_empty() {
        bail!("Target app query cannot be empty.");
    }
    let q = q_raw.to_ascii_lowercase();
    let q_no_exe = q.strip_suffix(".exe").unwrap_or(&q);

    // Explicitly refuse queries directly targeting Windows Terminal even before scoring.
    if q_no_exe == "windowsterminal" || q == "windows terminal" || q_no_exe == "wt" {
        bail!(
            "Windows Terminal cannot be targeted in Private App mode because its DXGI/ConPTY \
             console architecture cannot be reliably captured or driven in isolation. \
             Switch to Full Screen mode or target a standard desktop application instead."
        );
    }

    let mut best: Option<(i64, &WindowInfo)> = None;

    for win in windows {
        let friendly = win.friendly_name.to_ascii_lowercase();
        let proc_full = win.process_name.to_ascii_lowercase();
        let proc_stem = proc_full.strip_suffix(".exe").unwrap_or(&proc_full);
        let title = win.title.to_ascii_lowercase();

        let mut score: i64 = 0;

        if friendly == q || friendly == q_no_exe {
            score = score.max(100);
        } else if proc_full == q || proc_stem == q_no_exe {
            score = score.max(96);
        } else if title == q {
            score = score.max(92);
        } else if friendly.starts_with(q_no_exe) {
            score = score.max(84);
        } else if proc_stem.starts_with(q_no_exe) {
            score = score.max(80);
        } else if friendly.contains(q_no_exe) {
            score = score.max(74);
        } else if proc_stem.contains(q_no_exe) {
            score = score.max(70);
        } else if title.contains(&q) {
            score = score.max(60);
        }

        if score == 0 {
            continue;
        }

        // Mild tie-breaker favoring valid non-tiny windows and UWP re-attributed windows
        // when names match equally well.
        let area = (win.bounds.w.max(0) as i64) * (win.bounds.h.max(0) as i64);
        let tie_breaker = (area.min(4_000_000) / 100_000) + if win.is_uwp { 1 } else { 0 };
        let total = score * 1000 + tie_breaker;

        match best {
            Some((best_score, _)) if total <= best_score => {}
            _ => best = Some((total, win)),
        }
    }

    match best {
        Some((_, win)) => {
            if is_windows_terminal(win) {
                bail!(
                    "Matched '{}' (Windows Terminal), which is unsupported in Private App mode \
                     due to ConPTY/DXGI rendering isolation limits. Switch to Full Screen mode \
                     or choose another application.",
                    win.title
                );
            }
            Ok(win.clone())
        }
        None => {
            let mut available: Vec<String> = windows
                .iter()
                .filter(|w| !is_windows_terminal(w))
                .map(|w| {
                    if !w.friendly_name.is_empty() {
                        w.friendly_name.clone()
                    } else {
                        w.process_name.clone()
                    }
                })
                .collect();
            available.sort();
            available.dedup();
            let preview = if available.is_empty() {
                "none visible".to_string()
            } else {
                available.into_iter().take(10).collect::<Vec<_>>().join(", ")
            };
            bail!(
                "Could not find an open window matching '{q_raw}'. Visible apps: {preview}"
            );
        }
    }
}
