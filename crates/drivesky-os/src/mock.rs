//! Deterministic in-memory `MockBackend` for unit, integration, and UI tests
//! across all operating systems without touching real OS input, clipboard, or displays.

use std::collections::VecDeque;

use anyhow::{Result, bail};
use drivesky_core::{AxElement, CaptureScope, CapturedFrame, MonitorInfo, Rect, WindowInfo};
use parking_lot::Mutex;

use crate::redact::{blackout_rects, downscale_and_encode_jpeg};
use crate::traits::{
    OsAction, OsBackend, OsHookEvent, is_windows_terminal, now_ms, resolve_window_from_list,
};

#[derive(Debug)]
struct MockState {
    monitors: Vec<MonitorInfo>,
    windows: Vec<WindowInfo>,
    ax_elements: Vec<AxElement>,
    cursor: Option<(i32, i32)>,
    foreground_elevated: bool,
    clipboard: String,
    hook_events: VecDeque<OsHookEvent>,
    recorded_actions: Vec<(String, OsAction)>,
    spoken_texts: Vec<(String, f32)>,
    tts_stopped_count: usize,
    let_go_count: usize,
    opened_targets: Vec<String>,
}

/// Deterministic mock OS backend implementing [`OsBackend`].
#[derive(Debug)]
pub struct MockBackend {
    state: Mutex<MockState>,
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MockBackend {
    /// Creates a pre-populated deterministic mock environment with:
    /// - 1 primary 1920x1080 monitor
    /// - Notepad & Calculator windows
    /// - Sample AX elements including a button, a text edit, and a password field
    pub fn new() -> Self {
        let monitors = vec![MonitorInfo {
            id: 1,
            name: "MOCK-DISPLAY-1".to_string(),
            is_primary: true,
            bounds: Rect::new(0, 0, 1920, 1080),
            work_area: Rect::new(0, 0, 1920, 1040),
            scale_factor: 1.0,
        }];

        let windows = vec![
            WindowInfo {
                handle: 0x1001,
                pid: 4100,
                process_start_time: 133_500_000_000_000_000,
                process_name: "Notepad.exe".to_string(),
                friendly_name: "Notepad".to_string(),
                title: "Untitled - Notepad".to_string(),
                bounds: Rect::new(100, 100, 800, 600),
                is_uwp: false,
                is_elevated: false,
                monitor_id: 1,
            },
            WindowInfo {
                handle: 0x1002,
                pid: 4200,
                process_start_time: 133_500_000_010_000_000,
                process_name: "CalculatorApp.exe".to_string(),
                friendly_name: "Calculator".to_string(),
                title: "Calculator".to_string(),
                bounds: Rect::new(960, 120, 360, 540),
                is_uwp: true,
                is_elevated: false,
                monitor_id: 1,
            },
        ];

        let ax_elements = vec![
            AxElement {
                index: 1,
                role: "Button".to_string(),
                title: "Submit".to_string(),
                label: "Submit".to_string(),
                placeholder: String::new(),
                automation_id: "btnSubmit".to_string(),
                value: None,
                enabled: true,
                is_password: false,
                help: "Submit the form".to_string(),
                ancestor: Some("MainForm".to_string()),
                dialog: None,
                layer: None,
                rect: Rect::new(200, 420, 120, 36),
            },
            AxElement {
                index: 2,
                role: "Edit".to_string(),
                title: "Username".to_string(),
                label: "Username".to_string(),
                placeholder: "Enter username".to_string(),
                automation_id: "txtUsername".to_string(),
                value: Some("alice".to_string()),
                enabled: true,
                is_password: false,
                help: String::new(),
                ancestor: Some("MainForm".to_string()),
                dialog: None,
                layer: None,
                rect: Rect::new(200, 260, 260, 32),
            },
            AxElement {
                index: 3,
                role: "Edit".to_string(),
                title: "Password".to_string(),
                label: "Password".to_string(),
                placeholder: "Enter password".to_string(),
                automation_id: "txtPassword".to_string(),
                value: None,
                enabled: true,
                is_password: true,
                help: String::new(),
                ancestor: Some("MainForm".to_string()),
                dialog: None,
                layer: None,
                rect: Rect::new(200, 320, 260, 32),
            },
        ];

        Self {
            state: Mutex::new(MockState {
                monitors,
                windows,
                ax_elements,
                cursor: Some((640, 360)),
                foreground_elevated: false,
                clipboard: String::new(),
                hook_events: VecDeque::new(),
                recorded_actions: Vec::new(),
                spoken_texts: Vec::new(),
                tts_stopped_count: 0,
                let_go_count: 0,
                opened_targets: Vec::new(),
            }),
        }
    }

    pub fn set_monitors(&self, monitors: Vec<MonitorInfo>) {
        self.state.lock().monitors = monitors;
    }

    pub fn set_windows(&self, windows: Vec<WindowInfo>) {
        self.state.lock().windows = windows;
    }

    pub fn set_ax_elements(&self, elements: Vec<AxElement>) {
        // Enforce fail-closed privacy invariant: password fields must NEVER expose a value.
        let sanitized = elements
            .into_iter()
            .map(|mut el| {
                if el.is_password {
                    el.value = None;
                }
                el
            })
            .collect();
        self.state.lock().ax_elements = sanitized;
    }

    pub fn set_cursor(&self, cursor: Option<(i32, i32)>) {
        self.state.lock().cursor = cursor;
    }

    pub fn set_foreground_elevated(&self, elevated: bool) {
        self.state.lock().foreground_elevated = elevated;
    }

    pub fn push_hook_event(&self, event: OsHookEvent) {
        self.state.lock().hook_events.push_back(event);
    }

    pub fn recorded_actions(&self) -> Vec<(String, OsAction)> {
        self.state.lock().recorded_actions.clone()
    }

    pub fn clear_recorded_actions(&self) {
        self.state.lock().recorded_actions.clear();
    }

    pub fn spoken_texts(&self) -> Vec<(String, f32)> {
        self.state.lock().spoken_texts.clone()
    }

    pub fn tts_stopped_count(&self) -> usize {
        self.state.lock().tts_stopped_count
    }

    pub fn let_go_count(&self) -> usize {
        self.state.lock().let_go_count
    }

    pub fn opened_targets(&self) -> Vec<String> {
        self.state.lock().opened_targets.clone()
    }

    fn resolve_private_window_locked(
        windows: &[WindowInfo],
        app_name: &str,
        pid: Option<u32>,
        start_time: Option<u64>,
    ) -> Result<WindowInfo> {
        if let Some(expected_pid) = pid {
            let win = windows
                .iter()
                .find(|w| w.pid == expected_pid)
                .cloned()
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "PrivateApp target '{}' (pid={expected_pid}) is no longer running (fail-closed).",
                        app_name
                    )
                })?;
            if let Some(expected_st) = start_time {
                if win.process_start_time != expected_st {
                    bail!(
                        "PrivateApp target '{}' PID {expected_pid} was recycled (start_time mismatch; fail-closed).",
                        app_name
                    );
                }
            }
            if is_windows_terminal(&win) {
                bail!("Windows Terminal cannot be targeted in Private App mode.");
            }
            Ok(win)
        } else {
            resolve_window_from_list(windows, app_name)
        }
    }
}

/// Generates a deterministic non-black synthetic RGB gradient frame so password-field
/// blackout tests can verify that redacted pixels are strictly `[0, 0, 0]`.
fn synthesize_rgb_frame(width: u32, height: u32) -> Vec<u8> {
    let mut rgb = vec![0u8; (width as usize) * (height as usize) * 3];
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 3) as usize;
            rgb[idx] = 80u8.saturating_add(((x * 150) / width.max(1)) as u8);
            rgb[idx + 1] = 100u8.saturating_add(((y * 130) / height.max(1)) as u8);
            rgb[idx + 2] = 180;
        }
    }
    rgb
}

impl OsBackend for MockBackend {
    fn platform_name(&self) -> &'static str {
        "mock"
    }

    fn enumerate_monitors(&self) -> Result<Vec<MonitorInfo>> {
        Ok(self.state.lock().monitors.clone())
    }

    fn enumerate_windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(self.state.lock().windows.clone())
    }

    fn resolve_target_app(&self, query: &str) -> Result<WindowInfo> {
        let windows = self.state.lock().windows.clone();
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
        let state = self.state.lock();
        let (region, display_id, active_app, backend_name) = match scope {
            CaptureScope::FullScreen { display_id } => {
                let mon = if let Some(id) = display_id {
                    state
                        .monitors
                        .iter()
                        .find(|m| m.id == *id)
                        .ok_or_else(|| anyhow::anyhow!("Monitor id {id} not found"))?
                } else {
                    state
                        .monitors
                        .iter()
                        .find(|m| m.is_primary)
                        .or_else(|| state.monitors.first())
                        .ok_or_else(|| anyhow::anyhow!("No monitors configured in MockBackend"))?
                };
                let app = state.windows.first().map(|w| w.friendly_name.clone());
                (mon.bounds, mon.id, app, "mock-fullscreen".to_string())
            }
            CaptureScope::PrivateApp {
                app_name,
                pid,
                start_time,
            } => {
                let win = Self::resolve_private_window_locked(
                    &state.windows,
                    app_name,
                    *pid,
                    *start_time,
                )?;
                (
                    win.bounds,
                    win.monitor_id,
                    Some(win.friendly_name),
                    "mock-private-window".to_string(),
                )
            }
        };

        let w = region.w.max(1) as u32;
        let h = region.h.max(1) as u32;
        let mut rgb = synthesize_rgb_frame(w, h);

        let redacted_password_rects = if mask_passwords {
            let pw_rects: Vec<Rect> = state
                .ax_elements
                .iter()
                .filter(|el| el.is_password)
                .map(|el| el.rect)
                .collect();
            blackout_rects(&mut rgb, w, h, region, &pw_rects)
        } else {
            Vec::new()
        };

        let cursor = state.cursor;
        drop(state);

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
            cursor,
            active_app,
            capture_backend: backend_name,
        })
    }

    fn query_ax_elements(&self, scope: &CaptureScope) -> Result<Vec<AxElement>> {
        let state = self.state.lock();
        if let CaptureScope::PrivateApp {
            app_name,
            pid,
            start_time,
        } = scope
        {
            let _ = Self::resolve_private_window_locked(&state.windows, app_name, *pid, *start_time)?;
        }
        Ok(state
            .ax_elements
            .iter()
            .cloned()
            .map(|mut el| {
                if el.is_password {
                    el.value = None;
                }
                el
            })
            .collect())
    }

    fn execute_drive(&self, action: &OsAction, scope: &CaptureScope) -> Result<String> {
        let mut state = self.state.lock();
        if let CaptureScope::PrivateApp {
            app_name,
            pid,
            start_time,
        } = scope
        {
            let _ = Self::resolve_private_window_locked(&state.windows, app_name, *pid, *start_time)?;
        }

        match action {
            OsAction::Move { x, y }
            | OsAction::Click { x, y, .. }
            | OsAction::DoubleClick { x, y, .. }
            | OsAction::Scroll { x, y, .. } => {
                state.cursor = Some((*x, *y));
            }
            OsAction::Drag { x2, y2, .. } => {
                state.cursor = Some((*x2, *y2));
            }
            OsAction::ElType { element_index, .. } => {
                if let Some(el) = state.ax_elements.iter().find(|e| e.index == *element_index) {
                    if el.is_password {
                        bail!("Refused to type into password element #{element_index} (fail-closed).");
                    }
                }
            }
            OsAction::OpenTarget { target } => {
                if target.trim().is_empty() {
                    bail!("OpenTarget target cannot be empty");
                }
                state.opened_targets.push(target.clone());
            }
            _ => {}
        }

        state
            .recorded_actions
            .push(("drive".to_string(), action.clone()));
        Ok(format!("mock drive executed: {action:?}"))
    }

    fn execute_background(&self, action: &OsAction, scope: &CaptureScope) -> Result<String> {
        let mut state = self.state.lock();
        if let CaptureScope::PrivateApp {
            app_name,
            pid,
            start_time,
        } = scope
        {
            let _ = Self::resolve_private_window_locked(&state.windows, app_name, *pid, *start_time)?;
        }

        match action {
            OsAction::ElType {
                element_index,
                text,
            } => {
                let el = state
                    .ax_elements
                    .iter_mut()
                    .find(|e| e.index == *element_index)
                    .ok_or_else(|| anyhow::anyhow!("AX element #{element_index} not found"))?;
                if el.is_password {
                    bail!("Refused background ElType on password field #{element_index} (fail-closed).");
                }
                if !el.enabled {
                    bail!("Refused background ElType on disabled element #{element_index}.");
                }
                el.value = Some(text.clone());
            }
            OsAction::ElPress { element_index } | OsAction::ElFocus { element_index } => {
                let _ = state
                    .ax_elements
                    .iter()
                    .find(|e| e.index == *element_index)
                    .ok_or_else(|| anyhow::anyhow!("AX element #{element_index} not found"))?;
            }
            OsAction::OpenTarget { target } => {
                if target.trim().is_empty() {
                    bail!("OpenTarget target cannot be empty");
                }
                state.opened_targets.push(target.clone());
            }
            _ => {}
        }

        state
            .recorded_actions
            .push(("background".to_string(), action.clone()));
        Ok(format!("mock background executed: {action:?}"))
    }

    fn open_target(&self, target: &str) -> Result<String> {
        if target.trim().is_empty() {
            bail!("Target to open cannot be empty");
        }
        self.state.lock().opened_targets.push(target.to_string());
        Ok(format!("mock opened: {target}"))
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.state.lock().cursor
    }

    fn is_foreground_elevated(&self) -> bool {
        self.state.lock().foreground_elevated
    }

    fn speak_tts(&self, text: &str, rate: f32) -> Result<()> {
        self.state.lock().spoken_texts.push((text.to_string(), rate));
        Ok(())
    }

    fn stop_tts(&self) {
        self.state.lock().tts_stopped_count += 1;
    }

    fn clipboard_get(&self) -> Result<String> {
        Ok(self.state.lock().clipboard.clone())
    }

    fn clipboard_set(&self, text: &str) -> Result<()> {
        self.state.lock().clipboard = text.to_string();
        Ok(())
    }

    fn drain_hook_events(&self) -> Vec<OsHookEvent> {
        self.state.lock().hook_events.drain(..).collect()
    }

    fn let_go_all(&self) {
        self.state.lock().let_go_count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::MouseButton;

    #[test]
    fn mock_redacts_password_pixels_before_jpeg_encoding() {
        let mock = MockBackend::new();
        let frame = mock
            .capture_frame(
                &CaptureScope::FullScreen { display_id: None },
                1920,
                95,
                true,
                1,
            )
            .unwrap();

        assert_eq!(frame.redacted_password_rects.len(), 1);
        assert_eq!(frame.redacted_password_rects[0], Rect::new(200, 320, 260, 32));

        // Decode JPEG and confirm the interior of the password rect is near-black (<= 8 for JPEG compression)
        let img = image::load_from_memory(&frame.jpeg_bytes).unwrap().to_rgb8();
        let pw_pixel = img.get_pixel(300, 336);
        assert!(
            pw_pixel[0] < 10 && pw_pixel[1] < 10 && pw_pixel[2] < 10,
            "expected password interior pixel to be black, got {pw_pixel:?}"
        );
        // Outside pixel should retain synthetic blue-tinted gradient
        let outside = img.get_pixel(50, 50);
        assert!(outside[2] > 120, "expected non-black pixel outside password rect, got {outside:?}");
    }

    #[test]
    fn mock_private_app_fails_closed_on_missing_or_recycled_pid_and_refuses_windows_terminal() {
        let mock = MockBackend::new();
        let mut wins = mock.enumerate_windows().unwrap();
        wins.push(WindowInfo {
            handle: 0x1099,
            pid: 9999,
            process_start_time: 12345,
            process_name: "WindowsTerminal.exe".to_string(),
            friendly_name: "Windows Terminal".to_string(),
            title: "PowerShell".to_string(),
            bounds: Rect::new(0, 0, 800, 600),
            is_uwp: true,
            is_elevated: false,
            monitor_id: 1,
        });
        mock.set_windows(wins);

        // WindowsTerminal refused both by name and by matched title
        assert!(mock.resolve_target_app("WindowsTerminal").is_err());
        assert!(mock.resolve_target_app("PowerShell").is_err());

        // Recycled start_time fails closed
        let err = mock.capture_frame(
            &CaptureScope::PrivateApp {
                app_name: "Notepad".into(),
                pid: Some(4100),
                start_time: Some(999_999),
            },
            1280,
            80,
            true,
            2,
        );
        assert!(err.is_err());

        // Valid PrivateApp succeeds
        let ok = mock
            .capture_frame(
                &CaptureScope::PrivateApp {
                    app_name: "Calculator".into(),
                    pid: Some(4200),
                    start_time: Some(133_500_000_010_000_000),
                },
                1280,
                80,
                true,
                3,
            )
            .unwrap();
        assert_eq!(ok.active_app.as_deref(), Some("Calculator"));
        assert_eq!(ok.region, Rect::new(960, 120, 360, 540));
    }

    #[test]
    fn mock_refuses_typing_into_password_element_and_tracks_actions_and_hooks() {
        let mock = MockBackend::new();
        let scope = CaptureScope::default();

        // Fail-closed password ElType refusal
        assert!(
            mock.execute_background(
                &OsAction::ElType {
                    element_index: 3,
                    text: "s3cr3t".into(),
                },
                &scope,
            )
            .is_err()
        );

        // Normal ElType updates element value
        mock.execute_background(
            &OsAction::ElType {
                element_index: 2,
                text: "bob".into(),
            },
            &scope,
        )
        .unwrap();
        let els = mock.query_ax_elements(&scope).unwrap();
        assert_eq!(els[1].value.as_deref(), Some("bob"));
        assert_eq!(els[2].value, None);

        mock.execute_drive(
            &OsAction::Click {
                x: 250,
                y: 430,
                button: MouseButton::Left,
            },
            &scope,
        )
        .unwrap();
        assert_eq!(mock.cursor_position(), Some((250, 430)));
        assert_eq!(mock.recorded_actions().len(), 2);

        mock.push_hook_event(OsHookEvent::KeyDown {
            vk: 0x1B,
            is_escape: true,
            tag: 0,
            ts_ms: 1000,
        });
        assert_eq!(mock.drain_hook_events().len(), 1);
        assert!(mock.drain_hook_events().is_empty());

        // Clipboard, TTS, open_target, let_go_all
        mock.clipboard_set("hello drivesky").unwrap();
        assert_eq!(mock.clipboard_get().unwrap(), "hello drivesky");
        mock.speak_tts("Ready", 1.1).unwrap();
        assert_eq!(mock.spoken_texts().len(), 1);
        mock.stop_tts();
        assert_eq!(mock.tts_stopped_count(), 1);
        mock.let_go_all();
        assert_eq!(mock.let_go_count(), 1);
        assert!(mock.open_target("").is_err());
        mock.open_target("https://example.com").unwrap();
        assert_eq!(mock.opened_targets(), vec!["https://example.com"]);
    }
}
