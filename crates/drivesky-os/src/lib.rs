//! `drivesky-os` — Native OS backends for Windows 10/11, macOS Apple Silicon, and deterministic testing.

pub mod keys;
pub mod mock;
pub mod redact;
pub mod traits;

#[cfg(target_os = "macos")]
pub mod macos_backend;
#[cfg(windows)]
pub mod windows_backend;

use std::sync::Arc;

#[cfg(target_os = "macos")]
pub use macos_backend::MacOsBackend;
pub use mock::MockBackend;
pub use traits::{
    MouseButton, OsAction, OsBackend, OsHookEvent, friendly_app_name, is_windows_terminal, now_ms,
    resolve_window_from_list,
};
#[cfg(windows)]
pub use windows_backend::{WindowsBackend, init_windows_dpi_and_com, probe_wgc_available};

/// Creates the default native OS backend for the current platform.
pub fn create_default_backend() -> Arc<dyn OsBackend> {
    #[cfg(windows)]
    {
        Arc::new(WindowsBackend::new())
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(MacOsBackend::new())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        tracing::warn!(
            "No native OS backend available for this target; falling back to MockBackend"
        );
        Arc::new(MockBackend::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use drivesky_core::{Rect, WindowInfo};

    #[test]
    fn friendly_names_and_window_resolution_work_cross_platform() {
        assert_eq!(friendly_app_name("CalculatorApp.exe"), "Calculator");
        assert_eq!(friendly_app_name("Notepad.exe"), "Notepad");
        assert_eq!(friendly_app_name("Code.exe"), "Visual Studio Code");
        assert_eq!(friendly_app_name("MyCustomTool.exe"), "MyCustomTool");

        let windows = vec![
            WindowInfo {
                handle: 1,
                pid: 100,
                process_start_time: 10,
                process_name: "CalculatorApp.exe".into(),
                friendly_name: "Calculator".into(),
                title: "Calculator".into(),
                bounds: Rect::new(0, 0, 320, 500),
                is_uwp: true,
                is_elevated: false,
                monitor_id: 1,
            },
            WindowInfo {
                handle: 2,
                pid: 200,
                process_start_time: 20,
                process_name: "WindowsTerminal.exe".into(),
                friendly_name: "Windows Terminal".into(),
                title: "Ubuntu - zsh".into(),
                bounds: Rect::new(100, 100, 900, 600),
                is_uwp: true,
                is_elevated: false,
                monitor_id: 1,
            },
        ];

        let calc = resolve_window_from_list(&windows, "calc").unwrap();
        assert_eq!(calc.pid, 100);
        assert!(resolve_window_from_list(&windows, "WindowsTerminal").is_err());
        assert!(resolve_window_from_list(&windows, "Ubuntu").is_err());
        assert!(resolve_window_from_list(&windows, "NonExistent").is_err());
    }
}
