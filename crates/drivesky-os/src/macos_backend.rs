//! Native Apple Silicon (`aarch64-apple-darwin`) macOS OS backend.
//!
//! Designed to compile cleanly on macOS without Xcode or fragile Objective-C bridge crates,
//! using native macOS tools (`screencapture`, `osascript` / System Events, `/usr/bin/say`,
//! `system_profiler`, `arboard`, and `open`).

#![cfg(target_os = "macos")]

use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use drivesky_core::{AxElement, CaptureScope, CapturedFrame, MonitorInfo, Rect, WindowInfo};
use parking_lot::Mutex;

use crate::redact::{blackout_rects, downscale_and_encode_jpeg};
use crate::traits::{
    OsAction, OsBackend, OsHookEvent, friendly_app_name, now_ms, resolve_window_from_list,
};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Native macOS backend implementing [`OsBackend`].
pub struct MacOsBackend {
    tts_child: Mutex<Option<Child>>,
    cached_elements: Mutex<Vec<AxElement>>,
}

impl Default for MacOsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MacOsBackend {
    pub fn new() -> Self {
        Self {
            tts_child: Mutex::new(None),
            cached_elements: Mutex::new(Vec::new()),
        }
    }

    fn run_osascript(script: &str) -> Result<String> {
        let output = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(script)
            .output()
            .context("Failed to execute /usr/bin/osascript")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("osascript failed: {}", stderr.trim());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    fn escape_applescript(s: &str) -> String {
        s.replace('\\', "\\\\").replace('"', "\\\"")
    }

    fn frontmost_app_name() -> Option<String> {
        let script = r#"tell application "System Events" to get name of first application process whose frontmost is true"#;
        Self::run_osascript(script).ok().filter(|s| !s.is_empty())
    }
}

impl Drop for MacOsBackend {
    fn drop(&mut self) {
        self.stop_tts();
    }
}

impl OsBackend for MacOsBackend {
    fn platform_name(&self) -> &'static str {
        "macos"
    }

    fn enumerate_monitors(&self) -> Result<Vec<MonitorInfo>> {
        // Query Finder desktop bounds via AppleScript, with sensible Retina fallback.
        let mut monitors = Vec::new();
        if let Ok(bounds_str) =
            Self::run_osascript(r#"tell application "Finder" to get bounds of window of desktop"#)
        {
            let nums: Vec<i32> = bounds_str
                .split(',')
                .filter_map(|p| p.trim().parse::<i32>().ok())
                .collect();
            if nums.len() == 4 {
                let w = (nums[2] - nums[0]).max(1);
                let h = (nums[3] - nums[1]).max(1);
                monitors.push(MonitorInfo {
                    id: 1,
                    name: "Built-in / Primary Display".to_string(),
                    is_primary: true,
                    bounds: Rect::new(nums[0], nums[1], w, h),
                    work_area: Rect::new(nums[0], nums[1] + 25, w, (h - 25).max(1)),
                    scale_factor: 2.0,
                });
            }
        }

        if monitors.is_empty() {
            monitors.push(MonitorInfo {
                id: 1,
                name: "Primary Display".to_string(),
                is_primary: true,
                bounds: Rect::new(0, 0, 1440, 900),
                work_area: Rect::new(0, 25, 1440, 875),
                scale_factor: 2.0,
            });
        }
        Ok(monitors)
    }

    fn enumerate_windows(&self) -> Result<Vec<WindowInfo>> {
        let script = r#"
tell application "System Events"
    set outLines to ""
    repeat with p in (application processes whose visible is true)
        set pName to name of p
        set pPid to unix id of p
        try
            repeat with w in windows of p
                set wTitle to name of w
                set wPos to position of w
                set wSize to size of w
                set outLines to outLines & pPid & tab & pName & tab & wTitle & tab & (item 1 of wPos) & "," & (item 2 of wPos) & "," & (item 1 of wSize) & "," & (item 2 of wSize) & linefeed
            end repeat
        end try
    end repeat
    return outLines
end tell
"#;
        let out = Self::run_osascript(script).unwrap_or_default();
        let mut windows = Vec::new();
        for (idx, line) in out.lines().enumerate() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 4 {
                continue;
            }
            let pid = parts[0].trim().parse::<u32>().unwrap_or(0);
            let proc_name = parts[1].trim().to_string();
            let title = parts[2].trim().to_string();
            let coords: Vec<i32> = parts[3]
                .split(',')
                .filter_map(|s| s.trim().parse::<i32>().ok())
                .collect();
            if coords.len() != 4 || coords[2] <= 1 || coords[3] <= 1 {
                continue;
            }
            windows.push(WindowInfo {
                handle: (idx as isize) + 1,
                pid,
                process_start_time: 0,
                friendly_name: friendly_app_name(&proc_name),
                process_name: proc_name,
                title,
                bounds: Rect::new(coords[0], coords[1], coords[2], coords[3]),
                is_uwp: false,
                is_elevated: false,
                monitor_id: 1,
            });
        }
        Ok(windows)
    }

    fn resolve_target_app(&self, query: &str) -> Result<WindowInfo> {
        let windows = self.enumerate_windows()?;
        resolve_window_from_list(&windows, query)
    }

    fn capture_frame(
        &self,
        scope: &CaptureScope,
        max_edge: u32,
        jpeg_quality: u8,
        mask_passwords: bool,
        seq: u64,
    ) -> Result<CapturedFrame> {
        let tmp_id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = std::env::temp_dir().join(format!(
            "drivesky_cap_{}_{}.png",
            std::process::id(),
            tmp_id
        ));

        let (region, display_id, active_app, backend_label) = match scope {
            CaptureScope::FullScreen { display_id } => {
                let monitors = self.enumerate_monitors()?;
                let mon = display_id
                    .and_then(|id| monitors.iter().find(|m| m.id == id))
                    .or_else(|| monitors.iter().find(|m| m.is_primary))
                    .or_else(|| monitors.first())
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("No macOS display found"))?;

                let mut cmd = Command::new("/usr/sbin/screencapture");
                cmd.args(["-x", "-t", "png"]);
                if let Some(id) = display_id {
                    cmd.args(["-D", &id.to_string()]);
                }
                cmd.arg(&tmp_path);
                let status = cmd
                    .status()
                    .context("Failed to launch /usr/sbin/screencapture")?;
                if !status.success() {
                    let _ = std::fs::remove_file(&tmp_path);
                    bail!("screencapture exited with status {status}");
                }
                (
                    mon.bounds,
                    mon.id,
                    Self::frontmost_app_name(),
                    "macos-screencapture".to_string(),
                )
            }
            CaptureScope::PrivateApp {
                app_name,
                pid,
                start_time: _,
            } => {
                let windows = self.enumerate_windows()?;
                let win = if let Some(expected_pid) = pid {
                    windows
                        .into_iter()
                        .find(|w| w.pid == *expected_pid)
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "PrivateApp '{}' (pid={expected_pid}) is no longer visible (fail-closed).",
                                app_name
                            )
                        })?
                } else {
                    resolve_window_from_list(&windows, app_name)?
                };

                let rect_arg = format!(
                    "{},{},{},{}",
                    win.bounds.x, win.bounds.y, win.bounds.w, win.bounds.h
                );
                let status = Command::new("/usr/sbin/screencapture")
                    .args(["-x", "-t", "png", "-R", &rect_arg])
                    .arg(&tmp_path)
                    .status()
                    .context("Failed to launch /usr/sbin/screencapture for window")?;
                if !status.success() {
                    let _ = std::fs::remove_file(&tmp_path);
                    bail!("screencapture for PrivateApp exited with status {status}");
                }
                (
                    win.bounds,
                    win.monitor_id,
                    Some(win.friendly_name),
                    "macos-screencapture-window".to_string(),
                )
            }
        };

        let img_res = image::open(&tmp_path).context("Failed to decode captured PNG frame");
        let _ = std::fs::remove_file(&tmp_path);
        let rgb_img = img_res?.to_rgb8();
        let w = rgb_img.width();
        let h = rgb_img.height();
        let mut rgb = rgb_img.into_raw();

        let redacted_password_rects = if mask_passwords {
            let pw_rects: Vec<Rect> = self
                .query_ax_elements(scope)
                .unwrap_or_default()
                .into_iter()
                .filter(|el| el.is_password)
                .map(|el| el.rect)
                .collect();
            blackout_rects(&mut rgb, w, h, region, &pw_rects)
        } else {
            Vec::new()
        };

        let (jpeg_bytes, out_w, out_h) =
            downscale_and_encode_jpeg(&rgb, w, h, max_edge, jpeg_quality)?;

        Ok(CapturedFrame {
            seq,
            timestamp_ms: now_ms(),
            width: out_w,
            height: out_h,
            display_id,
            region,
            jpeg_bytes,
            redacted_password_rects,
            cursor: self.cursor_position(),
            active_app,
            capture_backend: backend_label,
        })
    }

    fn query_ax_elements(&self, scope: &CaptureScope) -> Result<Vec<AxElement>> {
        let target_proc = match scope {
            CaptureScope::PrivateApp { app_name, .. } => {
                let win = self.resolve_target_app(app_name)?;
                win.process_name
            }
            CaptureScope::FullScreen { .. } => {
                Self::frontmost_app_name().unwrap_or_else(|| "Finder".to_string())
            }
        };

        let escaped = Self::escape_applescript(&target_proc);
        let script = format!(
            r#"
tell application "System Events"
    if not (exists process "{escaped}") then return ""
    tell process "{escaped}"
        if (count of windows) is 0 then return ""
        set outLines to ""
        set elems to entire contents of front window
        set maxCount to 150
        set i to 0
        repeat with e in elems
            if i >= maxCount then exit repeat
            try
                set r to role of e
                set sr to ""
                try
                    set sr to subrole of e
                end try
                set t to ""
                try
                    set t to title of e
                end try
                set d to ""
                try
                    set d to description of e
                end try
                set en to true
                try
                    set en to enabled of e
                end try
                set p to position of e
                set s to size of e
                set i to i + 1
                set outLines to outLines & r & tab & sr & tab & t & tab & d & tab & en & tab & (item 1 of p) & "," & (item 2 of p) & "," & (item 1 of s) & "," & (item 2 of s) & linefeed
            end try
        end repeat
        return outLines
    end tell
end tell
"#
        );

        let out = Self::run_osascript(&script).unwrap_or_default();
        let mut elements = Vec::new();
        for line in out.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 6 {
                continue;
            }
            let role = parts[0].trim().to_string();
            let subrole = parts[1].trim();
            let title = parts[2].trim().to_string();
            let label = parts[3].trim().to_string();
            let enabled = parts[4].trim().eq_ignore_ascii_case("true");
            let coords: Vec<i32> = parts[5]
                .split(',')
                .filter_map(|s| s.trim().parse::<i32>().ok())
                .collect();
            if coords.len() != 4 || coords[2] <= 0 || coords[3] <= 0 {
                continue;
            }
            let is_password = role.contains("SecureTextField")
                || subrole.contains("SecureTextField")
                || title.to_ascii_lowercase().contains("password");

            elements.push(AxElement {
                index: (elements.len() as u32) + 1,
                role,
                title,
                label,
                placeholder: String::new(),
                automation_id: String::new(),
                value: None, // Never read password values; fail-closed
                enabled,
                is_password,
                help: String::new(),
                ancestor: Some(target_proc.clone()),
                dialog: None,
                layer: None,
                rect: Rect::new(coords[0], coords[1], coords[2], coords[3]),
            });
        }

        *self.cached_elements.lock() = elements.clone();
        Ok(elements)
    }

    fn execute_drive(&self, action: &OsAction, scope: &CaptureScope) -> Result<String> {
        match action {
            OsAction::OpenTarget { target } => self.open_target(target),
            OsAction::TypeText { text } => {
                let escaped = Self::escape_applescript(text);
                let script =
                    format!(r#"tell application "System Events" to keystroke "{escaped}""#);
                Self::run_osascript(&script)?;
                Ok(format!("Typed {} characters via System Events", text.chars().count()))
            }
            OsAction::Click { x, y, .. } => {
                let script = format!(
                    r#"tell application "System Events" to click at {{{x}, {y}}}"#
                );
                Self::run_osascript(&script)?;
                Ok(format!("Clicked ({x}, {y})"))
            }
            OsAction::DoubleClick { x, y, .. } => {
                let script = format!(
                    r#"tell application "System Events"
                        click at {{{x}, {y}}}
                        delay 0.05
                        click at {{{x}, {y}}}
                    end tell"#
                );
                Self::run_osascript(&script)?;
                Ok(format!("Double-clicked ({x}, {y})"))
            }
            OsAction::PressKeys { keys } => {
                if keys.is_empty() {
                    bail!("PressKeys requires at least one key");
                }
                let mut modifiers = Vec::new();
                let mut main_key = String::new();
                for k in keys {
                    match k.to_ascii_lowercase().as_str() {
                        "cmd" | "command" | "super" | "meta" | "win" => {
                            modifiers.push("command down");
                        }
                        "ctrl" | "control" => modifiers.push("control down"),
                        "alt" | "option" => modifiers.push("option down"),
                        "shift" => modifiers.push("shift down"),
                        other => main_key = other.to_string(),
                    }
                }
                let using_clause = if modifiers.is_empty() {
                    String::new()
                } else {
                    format!(" using {{{}}}", modifiers.join(", "))
                };
                let script = match main_key.as_str() {
                    "return" | "enter" => format!(
                        r#"tell application "System Events" to key code 36{using_clause}"#
                    ),
                    "tab" => format!(
                        r#"tell application "System Events" to key code 48{using_clause}"#
                    ),
                    "esc" | "escape" => format!(
                        r#"tell application "System Events" to key code 53{using_clause}"#
                    ),
                    "backspace" | "delete" => format!(
                        r#"tell application "System Events" to key code 51{using_clause}"#
                    ),
                    k => {
                        let esc = Self::escape_applescript(k);
                        format!(
                            r#"tell application "System Events" to keystroke "{esc}"{using_clause}"#
                        )
                    }
                };
                Self::run_osascript(&script)?;
                Ok(format!("Pressed keys: {}", keys.join("+")))
            }
            OsAction::ElPress { element_index } => {
                let el = self
                    .cached_elements
                    .lock()
                    .iter()
                    .find(|e| e.index == *element_index)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("AX element #{element_index} not cached"))?;
                let (cx, cy) = el.rect.center();
                self.execute_drive(
                    &OsAction::Click {
                        x: cx,
                        y: cy,
                        button: crate::traits::MouseButton::Left,
                    },
                    scope,
                )
            }
            OsAction::ElType {
                element_index,
                text,
            } => {
                let el = self
                    .cached_elements
                    .lock()
                    .iter()
                    .find(|e| e.index == *element_index)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("AX element #{element_index} not cached"))?;
                if el.is_password {
                    bail!("Refused ElType on password field #{element_index} (fail-closed).");
                }
                let (cx, cy) = el.rect.center();
                self.execute_drive(
                    &OsAction::Click {
                        x: cx,
                        y: cy,
                        button: crate::traits::MouseButton::Left,
                    },
                    scope,
                )?;
                self.execute_drive(&OsAction::TypeText { text: text.clone() }, scope)
            }
            OsAction::ReleaseAll => Ok("Released all macOS held state".to_string()),
            other => bail!("Action {other:?} is not yet implemented on macOS Drive backend"),
        }
    }

    fn execute_background(&self, action: &OsAction, scope: &CaptureScope) -> Result<String> {
        match action {
            OsAction::OpenTarget { target } => self.open_target(target),
            OsAction::ElType {
                element_index,
                text: _,
            } => {
                let el = self
                    .cached_elements
                    .lock()
                    .iter()
                    .find(|e| e.index == *element_index)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("AX element #{element_index} not cached"))?;
                if el.is_password {
                    bail!("Refused background ElType on password field #{element_index} (fail-closed).");
                }
                self.execute_drive(action, scope)
            }
            OsAction::ElPress { .. } | OsAction::TypeText { .. } | OsAction::ReleaseAll => {
                self.execute_drive(action, scope)
            }
            other => bail!("Action {other:?} requires Drive mode on macOS"),
        }
    }

    fn open_target(&self, target: &str) -> Result<String> {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            bail!("Target to open cannot be empty");
        }
        open::that_detached(trimmed)
            .with_context(|| format!("Failed to open '{trimmed}' on macOS"))?;
        Ok(format!("Opened '{trimmed}'"))
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        None
    }

    fn is_foreground_elevated(&self) -> bool {
        false
    }

    fn speak_tts(&self, text: &str, rate: f32) -> Result<()> {
        self.stop_tts();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        // macOS `say` default is ~175 words/minute; scale cleanly by `rate`.
        let wpm = ((175.0 * rate.clamp(0.5, 2.5)).round() as u32).clamp(90, 420);
        let child = Command::new("/usr/bin/say")
            .arg("-r")
            .arg(wpm.to_string())
            .arg("--")
            .arg(trimmed)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Failed to spawn /usr/bin/say")?;
        *self.tts_child.lock() = Some(child);
        Ok(())
    }

    fn stop_tts(&self) {
        if let Some(mut child) = self.tts_child.lock().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn clipboard_get(&self) -> Result<String> {
        let mut cb = arboard::Clipboard::new().context("Failed to open macOS clipboard")?;
        cb.get_text().context("Failed to read macOS clipboard")
    }

    fn clipboard_set(&self, text: &str) -> Result<()> {
        let mut cb = arboard::Clipboard::new().context("Failed to open macOS clipboard")?;
        cb.set_text(text.to_string())
            .context("Failed to write macOS clipboard")
    }

    fn drain_hook_events(&self) -> Vec<OsHookEvent> {
        Vec::new()
    }

    fn let_go_all(&self) {}
}
