//! Native Windows 10/11 OS backend built on the official `windows` crate (0.61).
//!
//! Compiles and links cleanly on BOTH `x86_64-pc-windows-gnu` (MinGW-W64) and
//! `x86_64-pc-windows-msvc` without fragile WinRT link dependencies.
//!
//! Key guarantees:
//! - Per-Monitor DPI Awareness v2 + MTA COM initialization
//! - Accurate multi-monitor enumeration with work area and per-monitor DPI scaling
//! - DWM cloaked filtering, extended frame bounds, process liveness & start_time verification,
//!   UWP `ApplicationFrameHost.exe` -> `CoreWindow` re-attribution, and TokenElevation detection
//! - Fast GDI `BitBlt` fullscreen capture with runtime WGC availability probe (never crashes
//!   with "WGC not supported here" in RDP/VMs/Win10) + strict fail-closed `PrintWindow`
//!   (`PW_RENDERFULLCONTENT`) private-window capture
//! - Mandatory pixel blackout of all UIA `IsPassword` rectangles BEFORE JPEG compression
//! - Bounded UI Automation tree walk with fail-closed `CurrentIsPassword().unwrap_or(true)`
//! - `SendInput` with `EVENT_TAG`, `modifier_guard`, 15ms paced typing + per-char `TypingWatch`,
//!   and immediate `let_go_all()` on UIPI partial send
//! - Dedicated `WH_KEYBOARD_LL` + `WH_MOUSE_LL` hook thread with strict `GetMessageW` error
//!   checking (`-1` -> `HooksLost`) and clean `UnhookWindowsHookEx` teardown on `Drop`
//! - Non-blocking killable Windows SAPI TTS via hidden PowerShell process with env-var passing

#![cfg(windows)]

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Once, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use drivesky_core::{
    AxElement, CaptureScope, CapturedFrame, CoordinateMapper, MonitorInfo, Rect, WindowInfo,
};
use parking_lot::Mutex;
use tracing::{debug, warn};
use windows::Win32::Foundation::{
    CloseHandle, FALSE, FILETIME, FreeLibrary, HANDLE, HWND, LPARAM, LRESULT, MAX_PATH, POINT,
    RECT, RPC_E_CHANGED_MODE, TRUE, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, BitBlt, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, FillRect,
    GetDC, GetDIBits, GetMonitorInfoW, GetStockObject, HBITMAP, HBRUSH, HDC, HGDIOBJ, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::Threading::{
    GetCurrentThreadId, GetProcessTimes, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
    WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
    IUIAutomationTogglePattern, IUIAutomationTreeWalker, IUIAutomationValuePattern,
    UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId,
    UIA_CONTROLTYPE_ID, UIA_CustomControlTypeId, UIA_DataItemControlTypeId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_GroupControlTypeId,
    UIA_HyperlinkControlTypeId, UIA_ImageControlTypeId, UIA_InvokePatternId,
    UIA_ListControlTypeId, UIA_ListItemControlTypeId, UIA_MenuBarControlTypeId,
    UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_PaneControlTypeId,
    UIA_RadioButtonControlTypeId, UIA_ScrollBarControlTypeId, UIA_SliderControlTypeId,
    UIA_SpinnerControlTypeId, UIA_SplitButtonControlTypeId, UIA_TabControlTypeId,
    UIA_TabItemControlTypeId, UIA_TextControlTypeId, UIA_TogglePatternId,
    UIA_ToolBarControlTypeId, UIA_TreeControlTypeId, UIA_TreeItemControlTypeId,
    UIA_ValuePatternId, UIA_WindowControlTypeId,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEINPUT,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EnumChildWindows, EnumWindows, GUITHREADINFO, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetGUIThreadInfo, GetMessageW, GetSystemMetrics, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, KBDLLHOOKSTRUCT, MONITORINFOF_PRIMARY, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE,
    PeekMessageW, PostMessageW, PostThreadMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SYSKEYDOWN,
};
use windows::core::{BOOL, BSTR, PCWSTR, PWSTR};

use crate::keys::{
    self, EVENT_TAG, HeldState, PlannedInput, TYPE_GAP_MS, TypedUnit, VK_ESCAPE, is_extended,
    modifier_guard, pace_typing, plan_key_combo, virtual_key, wheel_delta_checked,
};
use crate::redact::{blackout_rects, downscale_and_encode_jpeg};
use crate::traits::{
    MouseButton, OsAction, OsBackend, OsHookEvent, friendly_app_name, is_windows_terminal, now_ms,
    resolve_window_from_list,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
const MAX_UIA_NODES: usize = 1500;
const MAX_UIA_DEPTH: usize = 25;
const MAX_UIA_ELEMENTS: usize = 150;
const MAX_HOOK_QUEUE: usize = 2048;

static DPI_INIT: Once = Once::new();
static WGC_AVAILABLE: OnceLock<bool> = OnceLock::new();
static HOOK_EVENTS: OnceLock<Mutex<VecDeque<OsHookEvent>>> = OnceLock::new();
static LAST_USER_INPUT_MS: AtomicU64 = AtomicU64::new(0);

fn hook_queue() -> &'static Mutex<VecDeque<OsHookEvent>> {
    HOOK_EVENTS.get_or_init(|| Mutex::new(VecDeque::with_capacity(256)))
}

fn push_hook_event(ev: OsHookEvent) {
    let mut q = hook_queue().lock();
    if q.len() >= MAX_HOOK_QUEUE {
        q.pop_front();
    }
    q.push_back(ev);
}

/// Initializes Windows Per-Monitor DPI Awareness v2 (once per process) and COM MTA on the
/// calling thread. Safe to call repeatedly from any thread.
pub fn init_windows_dpi_and_com() {
    DPI_INIT.call_once(|| unsafe {
        if let Err(err) = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) {
            // ERROR_ACCESS_DENIED is expected if already set via manifest or an earlier call.
            debug!("SetProcessDpiAwarenessContext returned: {err}");
        }
    });
    ensure_com_mta();
}

fn ensure_com_mta() {
    thread_local! {
        static COM_INITED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    COM_INITED.with(|flag| {
        if !flag.get() {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            // S_OK, S_FALSE, or RPC_E_CHANGED_MODE (already initialized STA by GUI) are all usable.
            if hr.is_ok() || hr == RPC_E_CHANGED_MODE {
                flag.set(true);
            } else {
                warn!("CoInitializeEx(COINIT_MULTITHREADED) failed: {hr:?}");
            }
        }
    });
}

/// Runtime probe for Windows Graphics Capture availability without hard-linking WinRT APIs.
/// Keeps GNU and MSVC builds 100% link-safe and never crashes in RDP/VM/Win10 environments.
pub fn probe_wgc_available() -> bool {
    *WGC_AVAILABLE.get_or_init(|| {
        let dll: Vec<u16> = "Windows.Graphics.Capture.dll\0".encode_utf16().collect();
        unsafe {
            match LoadLibraryW(PCWSTR(dll.as_ptr())) {
                Ok(hmod) if !hmod.is_invalid() => {
                    let _ = FreeLibrary(hmod);
                    true
                }
                _ => false,
            }
        }
    })
}

/// RAII wrapper for Win32 `HANDLE` guaranteeing zero handle leaks.
struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn new(handle: HANDLE) -> Option<Self> {
        if handle.is_invalid() || handle.0.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// RAII guard for a screen `HDC` obtained via `GetDC(None)`.
struct ScreenDc(HDC);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseDC(None, self.0);
            }
        }
    }
}

/// RAII guard for a memory `HDC` created via `CreateCompatibleDC`.
struct MemDc(HDC);

impl Drop for MemDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

/// RAII guard for an `HBITMAP` created via `CreateCompatibleBitmap`.
struct OwnedBitmap(HBITMAP);

impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

#[derive(Debug, Clone)]
struct CachedAxTarget {
    element: AxElement,
    hwnd: isize,
}

struct HookThread {
    thread_id: Arc<AtomicU32>,
    join_handle: Option<JoinHandle<()>>,
}

impl HookThread {
    fn spawn() -> Self {
        let thread_id = Arc::new(AtomicU32::new(0));
        let tid_clone = Arc::clone(&thread_id);
        let (ready_tx, ready_rx) = mpsc::channel::<()>();

        let join_handle = thread::Builder::new()
            .name("drivesky-win32-hooks".to_string())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                tid_clone.store(tid, Ordering::SeqCst);

                // Force creation of this thread's Win32 message queue BEFORE signaling ready,
                // guaranteeing PostThreadMessageW(tid, WM_QUIT, ...) in Drop can never race.
                let mut init_msg = MSG::default();
                unsafe {
                    let _ = PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE);
                }

                let kb_hook = unsafe {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
                };
                let ms_hook = unsafe {
                    SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), None, 0)
                };

                let _ = ready_tx.send(());

                let (kb_hook, ms_hook) = match (kb_hook, ms_hook) {
                    (Ok(kb), Ok(ms)) => (kb, ms),
                    (kb_res, ms_res) => {
                        if let Ok(kb) = kb_res {
                            let _ = unsafe { UnhookWindowsHookEx(kb) };
                        }
                        if let Ok(ms) = ms_res {
                            let _ = unsafe { UnhookWindowsHookEx(ms) };
                        }
                        warn!("Failed to install Windows low-level input hooks; emitting HooksLost");
                        push_hook_event(OsHookEvent::HooksLost);
                        return;
                    }
                };

                let mut msg = MSG::default();
                loop {
                    // Strictly check GetMessageW return value: >0 message, 0 WM_QUIT, -1 error!
                    let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                    if ret.0 == 0 {
                        break;
                    } else if ret.0 == -1 {
                        warn!("GetMessageW returned -1 in hook thread; emitting HooksLost fail-safe");
                        push_hook_event(OsHookEvent::HooksLost);
                        break;
                    }
                }

                let _ = unsafe { UnhookWindowsHookEx(kb_hook) };
                let _ = unsafe { UnhookWindowsHookEx(ms_hook) };
            })
            .ok();

        if join_handle.is_some() {
            let _ = ready_rx.recv_timeout(Duration::from_secs(2));
        } else {
            push_hook_event(OsHookEvent::HooksLost);
        }

        Self {
            thread_id,
            join_handle,
        }
    }
}

impl Drop for HookThread {
    fn drop(&mut self) {
        let tid = self.thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            for _ in 0..5 {
                let res = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
                if res.is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let vk = kb.vkCode as u16;
            let tag = kb.dwExtraInfo;
            let ts_ms = now_ms();
            if tag != EVENT_TAG {
                LAST_USER_INPUT_MS.store(ts_ms, Ordering::Relaxed);
            }
            push_hook_event(OsHookEvent::KeyDown {
                vk,
                is_escape: vk == VK_ESCAPE,
                tag,
                ts_ms,
            });
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let tag = ms.dwExtraInfo;
        let ts_ms = now_ms();
        match msg {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                if tag != EVENT_TAG {
                    LAST_USER_INPUT_MS.store(ts_ms, Ordering::Relaxed);
                }
                push_hook_event(OsHookEvent::MouseDown { tag, ts_ms });
            }
            WM_MOUSEMOVE => {
                push_hook_event(OsHookEvent::MouseMove {
                    x: ms.pt.x,
                    y: ms.pt.y,
                    tag,
                    ts_ms,
                });
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                if tag != EVENT_TAG {
                    LAST_USER_INPUT_MS.store(ts_ms, Ordering::Relaxed);
                }
                push_hook_event(OsHookEvent::Scroll { tag, ts_ms });
            }
            _ => {}
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Native Windows 10/11 OS backend implementing [`OsBackend`].
pub struct WindowsBackend {
    held: Mutex<HeldState>,
    cached_ax: Mutex<Vec<CachedAxTarget>>,
    tts_child: Mutex<Option<Child>>,
    _hooks: Option<HookThread>,
}

impl Default for WindowsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsBackend {
    /// Creates a native Windows backend with DPI v2, COM MTA, and low-level input hooks active.
    pub fn new() -> Self {
        init_windows_dpi_and_com();
        let hooks = Some(HookThread::spawn());
        Self {
            held: Mutex::new(HeldState::new()),
            cached_ax: Mutex::new(Vec::new()),
            tts_child: Mutex::new(None),
            _hooks: hooks,
        }
    }

    /// Creates a Windows backend without installing global input hooks (useful for lightweight
    /// isolated unit tests).
    pub fn new_without_hooks() -> Self {
        init_windows_dpi_and_com();
        Self {
            held: Mutex::new(HeldState::new()),
            cached_ax: Mutex::new(Vec::new()),
            tts_child: Mutex::new(None),
            _hooks: None,
        }
    }

    fn virtual_desktop_rect() -> Rect {
        unsafe {
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            Rect::new(x, y, w, h)
        }
    }

    fn planned_to_win32_input(ev: PlannedInput, vdesk: Rect) -> Result<INPUT> {
        match ev {
            PlannedInput::KeyDown { vk, extended } => {
                let mut flags = KEYBD_EVENT_FLAGS(0);
                if extended {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                Ok(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(vk),
                            wScan: 0,
                            dwFlags: flags,
                            time: 0,
                            dwExtraInfo: EVENT_TAG,
                        },
                    },
                })
            }
            PlannedInput::KeyUp { vk, extended } => {
                let mut flags = KEYEVENTF_KEYUP;
                if extended {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                Ok(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(vk),
                            wScan: 0,
                            dwFlags: flags,
                            time: 0,
                            dwExtraInfo: EVENT_TAG,
                        },
                    },
                })
            }
            PlannedInput::UnicodeDown { code_unit } => Ok(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: code_unit,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: EVENT_TAG,
                    },
                },
            }),
            PlannedInput::UnicodeUp { code_unit } => Ok(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: code_unit,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: EVENT_TAG,
                    },
                },
            }),
            PlannedInput::MouseMoveAbs { x, y } => {
                let abs_x = CoordinateMapper::global_to_win32_absolute(x, vdesk.x, vdesk.w)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let abs_y = CoordinateMapper::global_to_win32_absolute(y, vdesk.y, vdesk.h)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                Ok(INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx: abs_x,
                            dy: abs_y,
                            mouseData: 0,
                            dwFlags: MOUSEEVENTF_MOVE
                                | MOUSEEVENTF_ABSOLUTE
                                | MOUSEEVENTF_VIRTUALDESK,
                            time: 0,
                            dwExtraInfo: EVENT_TAG,
                        },
                    },
                })
            }
            PlannedInput::MouseDown { button } => {
                let flag = match button {
                    MouseButton::Left => MOUSEEVENTF_LEFTDOWN,
                    MouseButton::Right => MOUSEEVENTF_RIGHTDOWN,
                    MouseButton::Middle => MOUSEEVENTF_MIDDLEDOWN,
                };
                Ok(INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx: 0,
                            dy: 0,
                            mouseData: 0,
                            dwFlags: flag,
                            time: 0,
                            dwExtraInfo: EVENT_TAG,
                        },
                    },
                })
            }
            PlannedInput::MouseUp { button } => {
                let flag = match button {
                    MouseButton::Left => MOUSEEVENTF_LEFTUP,
                    MouseButton::Right => MOUSEEVENTF_RIGHTUP,
                    MouseButton::Middle => MOUSEEVENTF_MIDDLEUP,
                };
                Ok(INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx: 0,
                            dy: 0,
                            mouseData: 0,
                            dwFlags: flag,
                            time: 0,
                            dwExtraInfo: EVENT_TAG,
                        },
                    },
                })
            }
            PlannedInput::WheelVertical { delta } => Ok(INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: delta as u32,
                        dwFlags: MOUSEEVENTF_WHEEL,
                        time: 0,
                        dwExtraInfo: EVENT_TAG,
                    },
                },
            }),
            PlannedInput::WheelHorizontal { delta } => Ok(INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: delta as u32,
                        dwFlags: MOUSEEVENTF_HWHEEL,
                        time: 0,
                        dwExtraInfo: EVENT_TAG,
                    },
                },
            }),
        }
    }

    fn send_planned_checked(&self, planned: &[PlannedInput]) -> Result<()> {
        if planned.is_empty() {
            return Ok(());
        }
        let vdesk = Self::virtual_desktop_rect();
        let mut inputs = Vec::with_capacity(planned.len());
        for &p in planned {
            inputs.push(Self::planned_to_win32_input(p, vdesk)?);
        }
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        if sent < inputs.len() as u32 {
            // Partial SendInput typically means UIPI blocked input to an elevated window.
            // Immediately release all held keys/buttons so nothing stays stuck!
            self.let_go_all();
            bail!(
                "SendInput delivered only {sent}/{} events (blocked by UIPI / elevated target window); \
                 released all held keys and buttons.",
                inputs.len()
            );
        }
        Ok(())
    }

    fn check_modifier_guard(&self) -> Result<()> {
        let held = self.held.lock();
        modifier_guard(&held, |vk| unsafe {
            (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0
        })
        .map_err(|vks| {
            anyhow::anyhow!(
                "Aborted Drive input: user is currently holding modifier key(s) {vks:#x?}"
            )
        })
    }

    fn resolve_private_window(
        &self,
        app_name: &str,
        pid: Option<u32>,
        start_time: Option<u64>,
    ) -> Result<WindowInfo> {
        let windows = self.enumerate_windows()?;
        let win = if let Some(expected_pid) = pid {
            let candidate = windows
                .into_iter()
                .find(|w| w.pid == expected_pid)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "PrivateApp '{app_name}' (pid={expected_pid}) is not visible or exited (fail-closed)."
                    )
                })?;

            // Re-verify process liveness & start_time directly against the OS kernel.
            let live = query_process_identity(expected_pid).ok_or_else(|| {
                anyhow::anyhow!(
                    "PrivateApp '{app_name}' (pid={expected_pid}) process is no longer alive (fail-closed)."
                )
            })?;
            if let Some(expected_st) = start_time {
                if live.start_time != expected_st || candidate.process_start_time != expected_st {
                    bail!(
                        "PrivateApp '{app_name}' PID {expected_pid} start_time mismatch (PID recycled; fail-closed)."
                    );
                }
            }
            if is_windows_terminal(&candidate) {
                bail!("Windows Terminal cannot be targeted in Private App mode.");
            }
            candidate
        } else {
            resolve_window_from_list(&windows, app_name)?
        };

        let hwnd = HWND(win.handle as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            bail!("PrivateApp window handle is no longer valid (fail-closed).");
        }
        if unsafe { IsIconic(hwnd).as_bool() } {
            bail!(
                "PrivateApp '{}' is minimized and cannot be captured in isolation (fail-closed).",
                win.friendly_name
            );
        }
        Ok(win)
    }

    fn capture_fullscreen_rgb(bounds: Rect) -> Result<Vec<u8>> {
        if !bounds.is_valid() {
            bail!("Invalid monitor capture bounds: {bounds:?}");
        }
        let w = bounds.w;
        let h = bounds.h;
        unsafe {
            let screen_dc = ScreenDc(GetDC(None));
            if screen_dc.0.is_invalid() {
                bail!("GetDC(None) failed");
            }
            let mem_dc = MemDc(CreateCompatibleDC(Some(screen_dc.0)));
            if mem_dc.0.is_invalid() {
                bail!("CreateCompatibleDC failed");
            }
            let bmp = OwnedBitmap(CreateCompatibleBitmap(screen_dc.0, w, h));
            if bmp.0.is_invalid() {
                bail!("CreateCompatibleBitmap({w}x{h}) failed");
            }
            let old = SelectObject(mem_dc.0, HGDIOBJ(bmp.0.0));
            let blit_res = BitBlt(
                mem_dc.0,
                0,
                0,
                w,
                h,
                Some(screen_dc.0),
                bounds.x,
                bounds.y,
                SRCCOPY,
            );
            let rgb_res = if blit_res.is_ok() {
                read_bitmap_to_rgb(mem_dc.0, bmp.0, w, h)
            } else {
                Err(anyhow::anyhow!("BitBlt failed: {:?}", blit_res.err()))
            };
            let _ = SelectObject(mem_dc.0, old);
            rgb_res
        }
    }

    fn capture_window_printwindow_rgb(hwnd: HWND, bounds: Rect) -> Result<Vec<u8>> {
        if !bounds.is_valid() {
            bail!("Invalid PrivateApp window bounds: {bounds:?}");
        }
        let w = bounds.w;
        let h = bounds.h;
        unsafe {
            let screen_dc = ScreenDc(GetDC(None));
            if screen_dc.0.is_invalid() {
                bail!("GetDC(None) failed");
            }
            let mem_dc = MemDc(CreateCompatibleDC(Some(screen_dc.0)));
            if mem_dc.0.is_invalid() {
                bail!("CreateCompatibleDC failed");
            }
            let bmp = OwnedBitmap(CreateCompatibleBitmap(screen_dc.0, w, h));
            if bmp.0.is_invalid() {
                bail!("CreateCompatibleBitmap({w}x{h}) failed");
            }
            let old = SelectObject(mem_dc.0, HGDIOBJ(bmp.0.0));

            // Pre-fill onto a solid black background so transparent/unpainted edges never leak garbage.
            let fill_rect = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
            let _ = FillRect(mem_dc.0, &fill_rect, black);

            let ok = PrintWindow(hwnd, mem_dc.0, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT))
                .as_bool()
                || PrintWindow(hwnd, mem_dc.0, PRINT_WINDOW_FLAGS(0)).as_bool();

            let rgb_res = if ok {
                read_bitmap_to_rgb(mem_dc.0, bmp.0, w, h)
            } else {
                Err(anyhow::anyhow!(
                    "PrintWindow failed for PrivateApp window (refusing to fall back to fullscreen)"
                ))
            };
            let _ = SelectObject(mem_dc.0, old);
            rgb_res
        }
    }

    fn reloc_uia_element(
        uia: &IUIAutomation,
        target: &CachedAxTarget,
    ) -> Result<IUIAutomationElement> {
        let hwnd = HWND(target.hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            bail!("Target window is no longer valid");
        }
        let root = unsafe { uia.ElementFromHandle(hwnd) }
            .context("UIA ElementFromHandle failed while relocating element")?;
        let walker = unsafe { uia.ControlViewWalker() }.context("UIA ControlViewWalker failed")?;

        let mut stack: Vec<(IUIAutomationElement, usize)> = vec![(root, 0)];
        let mut visited = 0usize;
        let mut best: Option<(i32, IUIAutomationElement)> = None;

        while let Some((node, depth)) = stack.pop() {
            if visited >= MAX_UIA_NODES {
                break;
            }
            visited += 1;

            let role = uia_control_type_name(
                unsafe { node.CurrentControlType() }.unwrap_or(UIA_CustomControlTypeId),
            );
            let auto_id = unsafe { node.CurrentAutomationId() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let name = unsafe { node.CurrentName() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let rect = unsafe { node.CurrentBoundingRectangle() }
                .map(rect_from_win32)
                .unwrap_or_default();

            let mut score = 0;
            if role == target.element.role {
                score += 10;
            }
            if !target.element.automation_id.is_empty() && auto_id == target.element.automation_id {
                score += 40;
            }
            if !target.element.title.is_empty() && name == target.element.title {
                score += 25;
            }
            let dx = (rect.x - target.element.rect.x).abs();
            let dy = (rect.y - target.element.rect.y).abs();
            if dx <= 8 && dy <= 8 {
                score += 25;
            }

            if score >= 60 {
                return Ok(node);
            }
            if score >= 35 {
                match &best {
                    Some((bs, _)) if score <= *bs => {}
                    _ => best = Some((score, node.clone())),
                }
            }

            if depth < MAX_UIA_DEPTH {
                push_children_reverse(&walker, &node, depth + 1, &mut stack);
            }
        }

        best.map(|(_, e)| e).ok_or_else(|| {
            anyhow::anyhow!(
                "Could not relocate UIA element #{} ('{}')",
                target.element.index,
                target.element.display_name()
            )
        })
    }

    fn find_cached_ax(&self, index: u32, scope: &CaptureScope) -> Result<CachedAxTarget> {
        if let Some(found) = self
            .cached_ax
            .lock()
            .iter()
            .find(|c| c.element.index == index)
            .cloned()
        {
            return Ok(found);
        }
        // Cache miss: refresh AX tree once
        let _ = self.query_ax_elements(scope)?;
        self.cached_ax
            .lock()
            .iter()
            .find(|c| c.element.index == index)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("AX element #{index} not found in current UI tree"))
    }
}

impl Drop for WindowsBackend {
    fn drop(&mut self) {
        self.let_go_all();
        self.stop_tts();
    }
}

impl OsBackend for WindowsBackend {
    fn platform_name(&self) -> &'static str {
        "windows"
    }

    fn enumerate_monitors(&self) -> Result<Vec<MonitorInfo>> {
        init_windows_dpi_and_com();
        let mut raw_monitors: Vec<(HMONITOR, MonitorInfo)> = Vec::new();
        let ptr = &mut raw_monitors as *mut Vec<(HMONITOR, MonitorInfo)>;
        let ok = unsafe {
            EnumDisplayMonitors(
                None,
                None,
                Some(monitor_enum_proc),
                LPARAM(ptr as isize),
            )
        };
        if !ok.as_bool() && raw_monitors.is_empty() {
            bail!("EnumDisplayMonitors failed and returned no displays");
        }

        // Deterministic ordering: primary monitor first, then left-to-right, top-to-bottom.
        raw_monitors.sort_by(|(_, a), (_, b)| {
            b.is_primary
                .cmp(&a.is_primary)
                .then(a.bounds.x.cmp(&b.bounds.x))
                .then(a.bounds.y.cmp(&b.bounds.y))
        });

        let monitors = raw_monitors
            .into_iter()
            .enumerate()
            .map(|(idx, (_, mut info))| {
                info.id = (idx as u32) + 1;
                info
            })
            .collect();

        Ok(monitors)
    }

    fn enumerate_windows(&self) -> Result<Vec<WindowInfo>> {
        init_windows_dpi_and_com();

        // Build HMONITOR -> monitor_id lookup table
        let mut monitor_handles: Vec<(HMONITOR, MonitorInfo)> = Vec::new();
        let mptr = &mut monitor_handles as *mut Vec<(HMONITOR, MonitorInfo)>;
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(monitor_enum_proc), LPARAM(mptr as isize));
        }
        monitor_handles.sort_by(|(_, a), (_, b)| {
            b.is_primary
                .cmp(&a.is_primary)
                .then(a.bounds.x.cmp(&b.bounds.x))
                .then(a.bounds.y.cmp(&b.bounds.y))
        });
        let monitor_map: HashMap<isize, u32> = monitor_handles
            .into_iter()
            .enumerate()
            .map(|(i, (hm, _))| (hm.0 as isize, (i as u32) + 1))
            .collect();

        let mut ctx = WindowEnumCtx {
            windows: Vec::new(),
            monitor_map,
        };
        let ptr = &mut ctx as *mut WindowEnumCtx;
        unsafe {
            let _ = EnumWindows(Some(window_enum_proc), LPARAM(ptr as isize));
        }
        Ok(ctx.windows)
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
        init_windows_dpi_and_com();

        let (mut rgb, region, display_id, active_app, capture_backend) = match scope {
            CaptureScope::FullScreen { display_id } => {
                let monitors = self.enumerate_monitors()?;
                let mon = if let Some(id) = display_id {
                    monitors
                        .iter()
                        .find(|m| m.id == *id)
                        .ok_or_else(|| anyhow::anyhow!("Monitor id {id} not found"))?
                } else {
                    monitors
                        .iter()
                        .find(|m| m.is_primary)
                        .or_else(|| monitors.first())
                        .ok_or_else(|| anyhow::anyhow!("No display monitors enumerated"))?
                };

                let rgb = Self::capture_fullscreen_rgb(mon.bounds)?;
                let fg_app = foreground_app_friendly_name();
                let backend = if probe_wgc_available() {
                    "gdi-bitblt (wgc-probed)".to_string()
                } else {
                    "gdi-bitblt".to_string()
                };
                (rgb, mon.bounds, mon.id, fg_app, backend)
            }
            CaptureScope::PrivateApp {
                app_name,
                pid,
                start_time,
            } => {
                let win = self.resolve_private_window(app_name, *pid, *start_time)?;
                let hwnd = HWND(win.handle as *mut c_void);
                let rgb = Self::capture_window_printwindow_rgb(hwnd, win.bounds)?;
                (
                    rgb,
                    win.bounds,
                    win.monitor_id,
                    Some(win.friendly_name),
                    "win32-printwindow".to_string(),
                )
            }
        };

        let w = region.w.max(1) as u32;
        let h = region.h.max(1) as u32;

        // Mandatory pixel redaction of all detected password fields BEFORE JPEG encoding.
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
            capture_backend,
        })
    }

    #[allow(non_upper_case_globals)]
    #[allow(non_upper_case_globals)]
    fn query_ax_elements(&self, scope: &CaptureScope) -> Result<Vec<AxElement>> {
        init_windows_dpi_and_com();
        let uia: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                .context("CoCreateInstance(CUIAutomation) failed")?;

        let (root, root_hwnd) = match scope {
            CaptureScope::PrivateApp {
                app_name,
                pid,
                start_time,
            } => {
                let win = self.resolve_private_window(app_name, *pid, *start_time)?;
                let hwnd = HWND(win.handle as *mut c_void);
                let elem = unsafe { uia.ElementFromHandle(hwnd) }
                    .context("UIA ElementFromHandle failed for PrivateApp")?;
                (elem, win.handle)
            }
            CaptureScope::FullScreen { .. } => {
                let fg = unsafe { GetForegroundWindow() };
                if !fg.0.is_null() && unsafe { IsWindow(Some(fg)).as_bool() } {
                    match unsafe { uia.ElementFromHandle(fg) } {
                        Ok(elem) => (elem, fg.0 as isize),
                        Err(_) => (
                            unsafe { uia.GetRootElement() }
                                .context("UIA GetRootElement failed")?,
                            0,
                        ),
                    }
                } else {
                    (
                        unsafe { uia.GetRootElement() }.context("UIA GetRootElement failed")?,
                        0,
                    )
                }
            }
        };

        let walker = unsafe { uia.ControlViewWalker() }.context("UIA ControlViewWalker failed")?;

        let mut stack: Vec<(IUIAutomationElement, usize)> = vec![(root, 0)];
        let mut visited = 0usize;
        let mut elements = Vec::new();
        let mut cached = Vec::new();

        while let Some((node, depth)) = stack.pop() {
            if visited >= MAX_UIA_NODES || elements.len() >= MAX_UIA_ELEMENTS {
                break;
            }
            visited += 1;

            let ctrl_type = unsafe { node.CurrentControlType() }.unwrap_or(UIA_CustomControlTypeId);
            let role = uia_control_type_name(ctrl_type);
            let name = unsafe { node.CurrentName() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let auto_id = unsafe { node.CurrentAutomationId() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let help = unsafe { node.CurrentHelpText() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let enabled = unsafe { node.CurrentIsEnabled() }
                .map(|b| b.as_bool())
                .unwrap_or(false);
            // Fail-closed password detection: if CurrentIsPassword() errors, treat as password!
            let is_password = unsafe { node.CurrentIsPassword() }
                .map(|b| b.as_bool())
                .unwrap_or(true);
            let rect = unsafe { node.CurrentBoundingRectangle() }
                .map(rect_from_win32)
                .unwrap_or_default();

            let is_interactive_or_labeled = is_password
                || matches!(
                    ctrl_type,
                    UIA_ButtonControlTypeId
                        | UIA_EditControlTypeId
                        | UIA_CheckBoxControlTypeId
                        | UIA_ComboBoxControlTypeId
                        | UIA_HyperlinkControlTypeId
                        | UIA_ListItemControlTypeId
                        | UIA_MenuItemControlTypeId
                        | UIA_RadioButtonControlTypeId
                        | UIA_SliderControlTypeId
                        | UIA_SpinnerControlTypeId
                        | UIA_SplitButtonControlTypeId
                        | UIA_TabItemControlTypeId
                        | UIA_TreeItemControlTypeId
                        | UIA_DataItemControlTypeId
                )
                || (!name.is_empty() && ctrl_type == UIA_TextControlTypeId);

            if rect.is_valid() && is_interactive_or_labeled {
                // NEVER read value on password fields or Document controls!
                let value = if !is_password
                    && ctrl_type != UIA_DocumentControlTypeId
                    && matches!(
                        ctrl_type,
                        UIA_EditControlTypeId
                            | UIA_ComboBoxControlTypeId
                            | UIA_SliderControlTypeId
                            | UIA_SpinnerControlTypeId
                    ) {
                    unsafe { node.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
                        .ok()
                        .and_then(|vp| unsafe { vp.CurrentValue() }.ok())
                        .map(|b| {
                            let s = b.to_string();
                            if s.chars().count() > 256 {
                                s.chars().take(256).collect()
                            } else {
                                s
                            }
                        })
                } else {
                    None
                };

                let el = AxElement {
                    index: (elements.len() as u32) + 1,
                    role: role.to_string(),
                    title: name.clone(),
                    label: name,
                    placeholder: String::new(),
                    automation_id: auto_id,
                    value,
                    enabled,
                    is_password,
                    help,
                    ancestor: None,
                    dialog: None,
                    layer: None,
                    rect,
                };
                cached.push(CachedAxTarget {
                    element: el.clone(),
                    hwnd: root_hwnd,
                });
                elements.push(el);
            }

            if depth < MAX_UIA_DEPTH {
                push_children_reverse(&walker, &node, depth + 1, &mut stack);
            }
        }

        *self.cached_ax.lock() = cached;
        Ok(elements)
    }

    fn execute_drive(&self, action: &OsAction, scope: &CaptureScope) -> Result<String> {
        init_windows_dpi_and_com();

        if let OsAction::OpenTarget { target } = action {
            return self.open_target(target);
        }
        if let OsAction::ReleaseAll = action {
            let events = self.held.lock().release_all_events();
            self.send_planned_checked(&events)?;
            return Ok("Released all held keys and buttons".to_string());
        }

        self.check_modifier_guard()?;

        match action {
            OsAction::Move { x, y } => {
                self.send_planned_checked(&[PlannedInput::MouseMoveAbs { x: *x, y: *y }])?;
                Ok(format!("Moved cursor to ({x}, {y})"))
            }
            OsAction::Click { x, y, button } => {
                self.send_planned_checked(&[
                    PlannedInput::MouseMoveAbs { x: *x, y: *y },
                    PlannedInput::MouseDown { button: *button },
                    PlannedInput::MouseUp { button: *button },
                ])?;
                Ok(format!("Clicked {button:?} at ({x}, {y})"))
            }
            OsAction::DoubleClick { x, y, button } => {
                self.send_planned_checked(&[
                    PlannedInput::MouseMoveAbs { x: *x, y: *y },
                    PlannedInput::MouseDown { button: *button },
                    PlannedInput::MouseUp { button: *button },
                ])?;
                thread::sleep(Duration::from_millis(30));
                self.send_planned_checked(&[
                    PlannedInput::MouseDown { button: *button },
                    PlannedInput::MouseUp { button: *button },
                ])?;
                Ok(format!("Double-clicked {button:?} at ({x}, {y})"))
            }
            OsAction::Drag {
                x1,
                y1,
                x2,
                y2,
                button,
            } => {
                self.send_planned_checked(&[
                    PlannedInput::MouseMoveAbs { x: *x1, y: *y1 },
                    PlannedInput::MouseDown { button: *button },
                ])?;
                self.held.lock().record_mouse_down(*button, *x1, *y1);

                let steps = 8;
                for i in 1..=steps {
                    let t = (i as f64) / (steps as f64);
                    let nx = (*x1 as f64 + (*x2 - *x1) as f64 * t).round() as i32;
                    let ny = (*y1 as f64 + (*y2 - *y1) as f64 * t).round() as i32;
                    self.send_planned_checked(&[PlannedInput::MouseMoveAbs { x: nx, y: ny }])?;
                    thread::sleep(Duration::from_millis(12));
                }

                self.send_planned_checked(&[PlannedInput::MouseUp { button: *button }])?;
                self.held.lock().record_mouse_up(*button);
                Ok(format!("Dragged {button:?} from ({x1}, {y1}) to ({x2}, {y2})"))
            }
            OsAction::Scroll { x, y, dx, dy } => {
                let mut events = vec![PlannedInput::MouseMoveAbs { x: *x, y: *y }];
                if *dy != 0 {
                    let delta =
                        wheel_delta_checked(*dy as i64).map_err(|e| anyhow::anyhow!("{e}"))?;
                    events.push(PlannedInput::WheelVertical { delta });
                }
                if *dx != 0 {
                    let delta =
                        wheel_delta_checked(*dx as i64).map_err(|e| anyhow::anyhow!("{e}"))?;
                    events.push(PlannedInput::WheelHorizontal { delta });
                }
                self.send_planned_checked(&events)?;
                Ok(format!("Scrolled ({dx}, {dy}) at ({x}, {y})"))
            }
            OsAction::TypeText { text } => {
                // Paced typing (15ms/char) with TypingWatch (foreground-window + user-input guard)
                let initial_fg = unsafe { GetForegroundWindow() };
                let start_ts = now_ms();
                let steps = pace_typing(text, TYPE_GAP_MS);
                let total_steps = steps.len();

                for (idx, step) in steps.into_iter().enumerate() {
                    let cur_fg = unsafe { GetForegroundWindow() };
                    if cur_fg != initial_fg {
                        bail!(
                            "TypingWatch aborted after {idx}/{total_steps} chars: foreground window changed"
                        );
                    }
                    if LAST_USER_INPUT_MS.load(Ordering::Relaxed) > start_ts {
                        bail!(
                            "TypingWatch aborted after {idx}/{total_steps} chars: user input detected"
                        );
                    }

                    let mut batch = Vec::with_capacity(step.units.len() * 2);
                    for unit in step.units {
                        match unit {
                            TypedUnit::VirtualKey(vk) => {
                                let ext = is_extended(vk);
                                batch.push(PlannedInput::KeyDown { vk, extended: ext });
                                batch.push(PlannedInput::KeyUp { vk, extended: ext });
                            }
                            TypedUnit::Unicode(cu) => {
                                batch.push(PlannedInput::UnicodeDown { code_unit: cu });
                                batch.push(PlannedInput::UnicodeUp { code_unit: cu });
                            }
                        }
                    }
                    self.send_planned_checked(&batch)?;
                    if step.delay_after_ms > 0 {
                        thread::sleep(Duration::from_millis(step.delay_after_ms));
                    }
                }
                Ok(format!("Typed {total_steps} paced characters"))
            }
            OsAction::PressKeys { keys: key_names } => {
                let events = plan_key_combo(key_names).map_err(|e| anyhow::anyhow!("{e}"))?;
                // Track held VKs across SendInput in case partial send triggers let_go_all
                {
                    let mut held = self.held.lock();
                    for ev in &events {
                        if let PlannedInput::KeyDown { vk, .. } = ev {
                            held.record_key_down(*vk);
                        }
                    }
                }
                let res = self.send_planned_checked(&events);
                if res.is_ok() {
                    let mut held = self.held.lock();
                    for ev in &events {
                        if let PlannedInput::KeyUp { vk, .. } = ev {
                            held.record_key_up(*vk);
                        }
                    }
                }
                res?;
                Ok(format!("Pressed keys: {}", key_names.join("+")))
            }
            OsAction::HoldKey { key } => {
                let vk = virtual_key(key)
                    .ok_or_else(|| anyhow::anyhow!("Unknown virtual key: '{key}'"))?;
                self.held.lock().record_key_down(vk);
                self.send_planned_checked(&[PlannedInput::KeyDown {
                    vk,
                    extended: is_extended(vk),
                }])?;
                Ok(format!("Held key '{key}' (vk={vk:#x})"))
            }
            OsAction::ReleaseKey { key } => {
                let vk = virtual_key(key)
                    .ok_or_else(|| anyhow::anyhow!("Unknown virtual key: '{key}'"))?;
                self.send_planned_checked(&[PlannedInput::KeyUp {
                    vk,
                    extended: is_extended(vk),
                }])?;
                self.held.lock().record_key_up(vk);
                Ok(format!("Released key '{key}' (vk={vk:#x})"))
            }
            OsAction::ElPress { element_index } => {
                let target = self.find_cached_ax(*element_index, scope)?;
                let (cx, cy) = target.element.rect.center();
                self.execute_drive(
                    &OsAction::Click {
                        x: cx,
                        y: cy,
                        button: MouseButton::Left,
                    },
                    scope,
                )
            }
            OsAction::ElFocus { element_index } => {
                let target = self.find_cached_ax(*element_index, scope)?;
                let (cx, cy) = target.element.rect.center();
                self.execute_drive(
                    &OsAction::Click {
                        x: cx,
                        y: cy,
                        button: MouseButton::Left,
                    },
                    scope,
                )
            }
            OsAction::ElType {
                element_index,
                text,
            } => {
                let target = self.find_cached_ax(*element_index, scope)?;
                if target.element.is_password {
                    bail!("Refused ElType on password element #{element_index} (fail-closed).");
                }
                let (cx, cy) = target.element.rect.center();
                self.execute_drive(
                    &OsAction::Click {
                        x: cx,
                        y: cy,
                        button: MouseButton::Left,
                    },
                    scope,
                )?;
                thread::sleep(Duration::from_millis(30));
                self.execute_drive(&OsAction::TypeText { text: text.clone() }, scope)
            }
            OsAction::ReleaseAll | OsAction::OpenTarget { .. } => unreachable!(),
        }
    }

    fn execute_background(&self, action: &OsAction, scope: &CaptureScope) -> Result<String> {
        init_windows_dpi_and_com();

        match action {
            OsAction::OpenTarget { target } => self.open_target(target),
            OsAction::ReleaseAll => {
                self.let_go_all();
                Ok("Released held state".to_string())
            }
            OsAction::ElPress { element_index } => {
                let target = self.find_cached_ax(*element_index, scope)?;
                let uia: IUIAutomation =
                    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                        .context("CoCreateInstance(CUIAutomation) failed")?;
                let elem = Self::reloc_uia_element(&uia, &target)?;

                if let Ok(invoke) =
                    unsafe { elem.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }
                {
                    unsafe { invoke.Invoke() }.context("UIA InvokePattern::Invoke failed")?;
                    return Ok(format!(
                        "Background UIA invoked element #{element_index} ('{}')",
                        target.element.display_name()
                    ));
                }
                if let Ok(toggle) =
                    unsafe { elem.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) }
                {
                    unsafe { toggle.Toggle() }.context("UIA TogglePattern::Toggle failed")?;
                    return Ok(format!(
                        "Background UIA toggled element #{element_index} ('{}')",
                        target.element.display_name()
                    ));
                }

                // Fallback: background PostMessage click at element center
                let hwnd = HWND(target.hwnd as *mut c_void);
                let (cx, cy) = target.element.rect.center();
                post_background_click(hwnd, cx, cy, MouseButton::Left)?;
                Ok(format!(
                    "Background clicked element #{element_index} via PostMessageW"
                ))
            }
            OsAction::ElFocus { element_index } => {
                let target = self.find_cached_ax(*element_index, scope)?;
                let uia: IUIAutomation =
                    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                        .context("CoCreateInstance(CUIAutomation) failed")?;
                let elem = Self::reloc_uia_element(&uia, &target)?;
                unsafe { elem.SetFocus() }.context("UIA SetFocus failed")?;
                Ok(format!(
                    "Background UIA focused element #{element_index} ('{}')",
                    target.element.display_name()
                ))
            }
            OsAction::ElType {
                element_index,
                text,
            } => {
                let target = self.find_cached_ax(*element_index, scope)?;
                if target.element.is_password {
                    bail!(
                        "Refused background ElType on cached password element #{element_index} (fail-closed)."
                    );
                }
                let uia: IUIAutomation =
                    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                        .context("CoCreateInstance(CUIAutomation) failed")?;
                let elem = Self::reloc_uia_element(&uia, &target)?;

                // Fail-closed live password check
                let live_is_password = unsafe { elem.CurrentIsPassword() }
                    .map(|b| b.as_bool())
                    .unwrap_or(true);
                if live_is_password {
                    bail!(
                        "Refused background ElType: live UIA element #{element_index} is a password field (fail-closed)."
                    );
                }

                if let Ok(vp) =
                    unsafe { elem.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
                {
                    let is_ro = unsafe { vp.CurrentIsReadOnly() }
                        .map(|b| b.as_bool())
                        .unwrap_or(true);
                    if is_ro {
                        bail!(
                            "Refused background ElType: UIA ValuePattern on #{element_index} is read-only (fail-closed)."
                        );
                    }
                    let bstr = BSTR::from(text.as_str());
                    unsafe { vp.SetValue(&bstr) }.context("UIA ValuePattern::SetValue failed")?;
                    return Ok(format!(
                        "Background UIA SetValue on element #{element_index} ({} chars)",
                        text.chars().count()
                    ));
                }

                // Fallback: WM_CHAR to child edit control of target window
                let root_hwnd = HWND(target.hwnd as *mut c_void);
                let edit_hwnd = find_child_edit_hwnd(root_hwnd).unwrap_or(root_hwnd);
                post_background_text(edit_hwnd, text)?;
                Ok(format!(
                    "Background typed {} chars to element #{element_index} via WM_CHAR",
                    text.chars().count()
                ))
            }
            OsAction::TypeText { text } => {
                let (hwnd, expected_pid) = match scope {
                    CaptureScope::PrivateApp {
                        app_name,
                        pid,
                        start_time,
                    } => {
                        let win = self.resolve_private_window(app_name, *pid, *start_time)?;
                        (HWND(win.handle as *mut c_void), Some(win.pid))
                    }
                    CaptureScope::FullScreen { .. } => {
                        let fg = unsafe { GetForegroundWindow() };
                        if fg.0.is_null() {
                            bail!("No foreground window available for background TypeText");
                        }
                        (fg, None)
                    }
                };
                let edit_hwnd = find_child_edit_hwnd(hwnd).unwrap_or(hwnd);
                if let Some(pid) = expected_pid {
                    if !is_process_alive(pid) {
                        bail!("Target process pid={pid} exited before background typing");
                    }
                }
                post_background_text(edit_hwnd, text)?;
                Ok(format!(
                    "Background typed {} chars via WM_CHAR",
                    text.chars().count()
                ))
            }
            OsAction::Click { x, y, button } => {
                let hwnd = self.resolve_scope_hwnd(scope)?;
                post_background_click(hwnd, *x, *y, *button)?;
                Ok(format!("Background clicked {button:?} at ({x}, {y})"))
            }
            OsAction::DoubleClick { x, y, button } => {
                let hwnd = self.resolve_scope_hwnd(scope)?;
                post_background_click(hwnd, *x, *y, *button)?;
                thread::sleep(Duration::from_millis(25));
                post_background_click(hwnd, *x, *y, *button)?;
                Ok(format!("Background double-clicked {button:?} at ({x}, {y})"))
            }
            other => bail!(
                "Action {other:?} requires Drive mode (not supported in cursor-free Background mode)"
            ),
        }
    }

    fn open_target(&self, target: &str) -> Result<String> {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            bail!("Target to open cannot be empty");
        }
        open::that_detached(trimmed)
            .with_context(|| format!("Failed to open '{trimmed}' on Windows"))?;
        Ok(format!("Opened '{trimmed}'"))
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }

    fn is_foreground_elevated(&self) -> bool {
        let fg = unsafe { GetForegroundWindow() };
        if fg.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(fg, Some(&mut pid));
        }
        if pid == 0 {
            return false;
        }
        query_process_elevation_by_pid(pid)
    }

    fn speak_tts(&self, text: &str, rate: f32) -> Result<()> {
        self.stop_tts();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        // Map rate multiplier (default ~1.0) into SAPI range [-10..=10].
        let sapi_rate = ((rate - 1.0) * 5.0).round().clamp(-10.0, 10.0) as i32;

        // Pass speech payload strictly via environment variables to avoid any shell injection.
        let ps_script = "Add-Type -AssemblyName System.Speech; \
            $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
            $s.Rate = [int]$env:DRIVESKY_TTS_RATE; \
            $s.Speak($env:DRIVESKY_TTS_TEXT)";

        let child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                ps_script,
            ])
            .env("DRIVESKY_TTS_TEXT", trimmed)
            .env("DRIVESKY_TTS_RATE", sapi_rate.to_string())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Failed to spawn hidden PowerShell SAPI TTS process")?;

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
        let mut cb = arboard::Clipboard::new().context("Failed to open Windows clipboard")?;
        cb.get_text().context("Failed to read Windows clipboard")
    }

    fn clipboard_set(&self, text: &str) -> Result<()> {
        let mut cb = arboard::Clipboard::new().context("Failed to open Windows clipboard")?;
        cb.set_text(text.to_string())
            .context("Failed to write Windows clipboard")
    }

    fn drain_hook_events(&self) -> Vec<OsHookEvent> {
        hook_queue().lock().drain(..).collect()
    }

    fn let_go_all(&self) {
        let events = self.held.lock().let_go_events();
        if events.is_empty() {
            return;
        }
        let vdesk = Self::virtual_desktop_rect();
        let mut inputs = Vec::with_capacity(events.len());
        for ev in events {
            if let Ok(inp) = Self::planned_to_win32_input(ev, vdesk) {
                inputs.push(inp);
            }
        }
        if !inputs.is_empty() {
            unsafe {
                let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
            }
        }
    }
}

impl WindowsBackend {
    fn resolve_scope_hwnd(&self, scope: &CaptureScope) -> Result<HWND> {
        match scope {
            CaptureScope::PrivateApp {
                app_name,
                pid,
                start_time,
            } => {
                let win = self.resolve_private_window(app_name, *pid, *start_time)?;
                Ok(HWND(win.handle as *mut c_void))
            }
            CaptureScope::FullScreen { .. } => {
                let fg = unsafe { GetForegroundWindow() };
                if fg.0.is_null() {
                    bail!("No foreground window available");
                }
                Ok(fg)
            }
        }
    }
}

// ============================================================================
// Win32 Helpers & Callbacks
// ============================================================================

fn rect_from_win32(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    if lparam.0 == 0 {
        return FALSE;
    }
    let list = unsafe { &mut *(lparam.0 as *mut Vec<(HMONITOR, MonitorInfo)>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;

    if unsafe { GetMonitorInfoW(hmonitor, &mut info.monitorInfo) }.as_bool() {
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let scale = if unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
            .is_ok()
            && dpi_x > 0
        {
            (dpi_x as f32) / 96.0
        } else {
            1.0
        };

        let nul_pos = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let name = String::from_utf16_lossy(&info.szDevice[..nul_pos]);

        list.push((
            hmonitor,
            MonitorInfo {
                id: 0,
                name,
                is_primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
                bounds: rect_from_win32(info.monitorInfo.rcMonitor),
                work_area: rect_from_win32(info.monitorInfo.rcWork),
                scale_factor: scale,
            },
        ));
    }

    TRUE
}

struct WindowEnumCtx {
    windows: Vec<WindowInfo>,
    monitor_map: HashMap<isize, u32>,
}

unsafe extern "system" fn window_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 {
        return FALSE;
    }
    let ctx = unsafe { &mut *(lparam.0 as *mut WindowEnumCtx) };

    if !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return TRUE;
    }
    if unsafe { IsIconic(hwnd).as_bool() } {
        return TRUE;
    }

    // Filter out DWM-cloaked windows (hidden UWP frames, other virtual desktops)
    let mut cloaked: u32 = 0;
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
    {
        return TRUE;
    }

    let title = get_window_title(hwnd);
    if title.is_empty() {
        return TRUE;
    }

    // Prefer DWM extended frame bounds (drops invisible Windows 10/11 drop-shadow borders)
    let mut win_rect = RECT::default();
    let got_rect = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut win_rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok()
        || unsafe { GetWindowRect(hwnd, &mut win_rect) }.is_ok();
    if !got_rect {
        return TRUE;
    }

    let bounds = rect_from_win32(win_rect);
    if bounds.w <= 1 || bounds.h <= 1 {
        return TRUE;
    }

    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return TRUE;
    }

    let Some(mut identity) = query_process_identity(pid) else {
        return TRUE;
    };
    let mut is_uwp = false;

    // UWP ApplicationFrameHost.exe -> child CoreWindow re-attribution (fixes #1240, #1155, #1296!)
    if identity
        .process_name
        .eq_ignore_ascii_case("ApplicationFrameHost.exe")
    {
        is_uwp = true;
        if let Some(child_pid) = find_uwp_core_window_pid(hwnd, pid) {
            if let Some(real_id) = query_process_identity(child_pid) {
                pid = child_pid;
                identity = real_id;
            }
        }
    }

    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let monitor_id = ctx.monitor_map.get(&(hmon.0 as isize)).copied().unwrap_or(1);

    let friendly_name = friendly_app_name(&identity.process_name);
    ctx.windows.push(WindowInfo {
        handle: hwnd.0 as isize,
        pid,
        process_start_time: identity.start_time,
        process_name: identity.process_name,
        friendly_name,
        title,
        bounds,
        is_uwp,
        is_elevated: identity.is_elevated,
        monitor_id,
    });

    TRUE
}

fn get_window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..copied as usize])
        .trim()
        .to_string()
}

fn get_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

struct ProcessIdentity {
    start_time: u64,
    process_name: String,
    is_elevated: bool,
}

fn is_process_alive(pid: u32) -> bool {
    let Ok(raw) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return false;
    };
    let Some(handle) = OwnedHandle::new(raw) else {
        return false;
    };
    unsafe { WaitForSingleObject(handle.raw(), 0) == WAIT_TIMEOUT }
}

fn query_process_identity(pid: u32) -> Option<ProcessIdentity> {
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }
    .ok()?;
    let handle = OwnedHandle::new(raw)?;

    // Confirm process is still running (not a lingering zombie handle)
    if unsafe { WaitForSingleObject(handle.raw(), 0) } != WAIT_TIMEOUT {
        return None;
    }

    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let start_time = if unsafe {
        GetProcessTimes(
            handle.raw(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    }
    .is_ok()
    {
        ((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64)
    } else {
        0
    };

    let mut buf = vec![0u16; (MAX_PATH as usize) * 2];
    let mut len = buf.len() as u32;
    let process_name = if unsafe {
        QueryFullProcessImageNameW(
            handle.raw(),
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok()
    {
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string()
    } else {
        return None;
    };

    let is_elevated = query_handle_elevation(handle.raw());

    Some(ProcessIdentity {
        start_time,
        process_name,
        is_elevated,
    })
}

fn query_handle_elevation(proc_handle: HANDLE) -> bool {
    let mut token_raw = HANDLE::default();
    if unsafe { OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token_raw) }.is_err() {
        return false;
    }
    let Some(token) = OwnedHandle::new(token_raw) else {
        return false;
    };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut ret_len = 0u32;
    if unsafe {
        GetTokenInformation(
            token.raw(),
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    }
    .is_ok()
    {
        elevation.TokenIsElevated != 0
    } else {
        false
    }
}

fn query_process_elevation_by_pid(pid: u32) -> bool {
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(raw) => {
            if let Some(handle) = OwnedHandle::new(raw) {
                query_handle_elevation(handle.raw())
            } else {
                false
            }
        }
        Err(_) => {
            // If a standard user cannot open the foreground process with LIMITED_INFORMATION,
            // it is typically protected / elevated (e.g. Task Manager, UAC prompt, admin shell).
            true
        }
    }
}

fn foreground_app_friendly_name() -> Option<String> {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }
    let mut id = query_process_identity(pid)?;
    if id
        .process_name
        .eq_ignore_ascii_case("ApplicationFrameHost.exe")
    {
        if let Some(child_pid) = find_uwp_core_window_pid(fg, pid) {
            if let Some(real) = query_process_identity(child_pid) {
                id = real;
            }
        }
    }
    Some(friendly_app_name(&id.process_name))
}

struct UwpChildSearch {
    host_pid: u32,
    found_pid: Option<u32>,
}

fn find_uwp_core_window_pid(parent: HWND, host_pid: u32) -> Option<u32> {
    let mut search = UwpChildSearch {
        host_pid,
        found_pid: None,
    };
    let ptr = &mut search as *mut UwpChildSearch;
    unsafe {
        let _ = EnumChildWindows(Some(parent), Some(uwp_child_enum_proc), LPARAM(ptr as isize));
    }
    search.found_pid
}

unsafe extern "system" fn uwp_child_enum_proc(child: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 {
        return FALSE;
    }
    let search = unsafe { &mut *(lparam.0 as *mut UwpChildSearch) };
    let mut child_pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(child, Some(&mut child_pid));
    }
    if child_pid != 0 && child_pid != search.host_pid {
        let cls = get_window_class(child);
        if cls == "Windows.UI.Core.CoreWindow" {
            search.found_pid = Some(child_pid);
            return FALSE; // Exact CoreWindow match; stop searching
        }
        if search.found_pid.is_none() {
            search.found_pid = Some(child_pid);
        }
    }
    TRUE
}

fn read_bitmap_to_rgb(mem_dc: HDC, bmp: HBITMAP, w: i32, h: i32) -> Result<Vec<u8>> {
    if w <= 0 || h <= 0 {
        bail!("Invalid bitmap dimensions {w}x{h}");
    }
    let pixel_count = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| anyhow::anyhow!("Bitmap size overflow"))?;
    let mut bgra = vec![0u8; pixel_count * 4];
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // Negative height requests top-down scanlines!
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: Default::default(),
    };

    let lines = unsafe {
        GetDIBits(
            mem_dc,
            bmp,
            0,
            h as u32,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        bail!("GetDIBits failed for {w}x{h} capture");
    }

    let mut rgb = Vec::with_capacity(pixel_count * 3);
    for px in bgra.chunks_exact(4) {
        rgb.push(px[2]); // R
        rgb.push(px[1]); // G
        rgb.push(px[0]); // B
    }
    Ok(rgb)
}

fn push_children_reverse(
    walker: &IUIAutomationTreeWalker,
    parent: &IUIAutomationElement,
    next_depth: usize,
    stack: &mut Vec<(IUIAutomationElement, usize)>,
) {
    let mut children = Vec::new();
    let mut cur = unsafe { walker.GetFirstChildElement(parent) }.ok();
    while let Some(child) = cur {
        let next = unsafe { walker.GetNextSiblingElement(&child) }.ok();
        children.push(child);
        if children.len() >= 128 {
            break;
        }
        cur = next;
    }
    for child in children.into_iter().rev() {
        stack.push((child, next_depth));
    }
}

#[allow(non_upper_case_globals)]
#[allow(non_upper_case_globals)]
fn uia_control_type_name(id: UIA_CONTROLTYPE_ID) -> &'static str {
    match id {
        UIA_ButtonControlTypeId => "Button",
        UIA_CheckBoxControlTypeId => "CheckBox",
        UIA_ComboBoxControlTypeId => "ComboBox",
        UIA_DataItemControlTypeId => "DataItem",
        UIA_DocumentControlTypeId => "Document",
        UIA_EditControlTypeId => "Edit",
        UIA_GroupControlTypeId => "Group",
        UIA_HyperlinkControlTypeId => "Hyperlink",
        UIA_ImageControlTypeId => "Image",
        UIA_ListControlTypeId => "List",
        UIA_ListItemControlTypeId => "ListItem",
        UIA_MenuBarControlTypeId => "MenuBar",
        UIA_MenuControlTypeId => "Menu",
        UIA_MenuItemControlTypeId => "MenuItem",
        UIA_PaneControlTypeId => "Pane",
        UIA_RadioButtonControlTypeId => "RadioButton",
        UIA_ScrollBarControlTypeId => "ScrollBar",
        UIA_SliderControlTypeId => "Slider",
        UIA_SpinnerControlTypeId => "Spinner",
        UIA_SplitButtonControlTypeId => "SplitButton",
        UIA_TabControlTypeId => "Tab",
        UIA_TabItemControlTypeId => "TabItem",
        UIA_TextControlTypeId => "Text",
        UIA_ToolBarControlTypeId => "ToolBar",
        UIA_TreeControlTypeId => "Tree",
        UIA_TreeItemControlTypeId => "TreeItem",
        UIA_WindowControlTypeId => "Window",
        _ => "Custom",
    }
}

/// Discovers a child edit control HWND via `EnumChildWindows` with `GetGUIThreadInfo`
/// (`hwndFocus`) fallback (fixes Freefall #1215!).
fn find_child_edit_hwnd(parent: HWND) -> Option<HWND> {
    let mut found: Option<HWND> = None;
    let ptr = &mut found as *mut Option<HWND>;
    unsafe {
        let _ = EnumChildWindows(Some(parent), Some(edit_child_enum_proc), LPARAM(ptr as isize));
    }
    if found.is_some() {
        return found;
    }

    // Fallback: GetGUIThreadInfo for the window's owning UI thread
    let tid = unsafe { GetWindowThreadProcessId(parent, None) };
    if tid != 0 {
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetGUIThreadInfo(tid, &mut gui) }.is_ok() && !gui.hwndFocus.0.is_null() {
            return Some(gui.hwndFocus);
        }
    }
    None
}

unsafe extern "system" fn edit_child_enum_proc(child: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 {
        return FALSE;
    }
    let found = unsafe { &mut *(lparam.0 as *mut Option<HWND>) };
    let cls = get_window_class(child).to_ascii_lowercase();
    if cls == "edit"
        || cls.contains("richedit")
        || cls.contains("scintilla")
        || cls.contains("textbox")
        || cls.contains("chrome_renderwidgethosthwnd")
    {
        *found = Some(child);
        return FALSE;
    }
    TRUE
}

fn post_background_text(hwnd: HWND, text: &str) -> Result<()> {
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        bail!("Target window vanished before background typing");
    }
    let units = keys::typed_units(text);
    for unit in units {
        if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            bail!("Target window vanished mid-typing");
        }
        match unit {
            TypedUnit::VirtualKey(vk) => {
                unsafe {
                    PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(vk as usize), LPARAM(1))
                        .context("PostMessageW(WM_KEYDOWN) failed")?;
                }
            }
            TypedUnit::Unicode(cu) => {
                unsafe {
                    PostMessageW(Some(hwnd), WM_CHAR, WPARAM(cu as usize), LPARAM(1))
                        .context("PostMessageW(WM_CHAR) failed")?;
                }
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn post_background_click(hwnd: HWND, screen_x: i32, screen_y: i32, button: MouseButton) -> Result<()> {
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        bail!("Target window is not valid for background click");
    }
    let mut pt = POINT {
        x: screen_x,
        y: screen_y,
    };
    let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt) };
    let lparam_val = (((pt.y as u16) as usize) << 16) | ((pt.x as u16) as usize);
    let lparam = LPARAM(lparam_val as isize);

    let (down_msg, up_msg, wparam_down) = match button {
        MouseButton::Left => (WM_LBUTTONDOWN, WM_LBUTTONUP, 0x0001usize),
        MouseButton::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP, 0x0002usize),
        MouseButton::Middle => (WM_MBUTTONDOWN, WM_MBUTTONUP, 0x0010usize),
    };

    unsafe {
        PostMessageW(Some(hwnd), down_msg, WPARAM(wparam_down), lparam)
            .context("PostMessageW mouse down failed")?;
        PostMessageW(Some(hwnd), up_msg, WPARAM(0), lparam)
            .context("PostMessageW mouse up failed")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_enumerates_real_monitors_and_windows() {
        let backend = WindowsBackend::new_without_hooks();
        assert_eq!(backend.platform_name(), "windows");

        let monitors = backend.enumerate_monitors().unwrap();
        assert!(!monitors.is_empty(), "Expected at least one Windows display monitor");
        assert!(
            monitors.iter().any(|m| m.is_primary),
            "Expected a primary monitor"
        );
        for m in &monitors {
            assert!(m.bounds.is_valid(), "Monitor {:?} has invalid bounds", m);
            assert!(m.scale_factor > 0.0, "Monitor scale factor must be positive");
        }

        // Window enumeration must succeed cleanly without crashing or leaking handles.
        let windows = backend.enumerate_windows().unwrap();
        for w in &windows {
            assert!(w.bounds.is_valid());
            assert!(!w.process_name.is_empty());
            assert!(!w.friendly_name.is_empty());
        }
    }

    #[test]
    fn windows_captures_real_fullscreen_jpeg_and_refuses_windows_terminal_private() {
        let backend = WindowsBackend::new_without_hooks();

        // Refuses WindowsTerminal in PrivateApp resolution
        assert!(backend.resolve_target_app("WindowsTerminal").is_err());

        // Strict fail-closed PrivateApp capture for a non-existent PID
        assert!(
            backend
                .capture_frame(
                    &CaptureScope::PrivateApp {
                        app_name: "NonExistentApp_XYZ".into(),
                        pid: Some(u32::MAX - 1),
                        start_time: Some(12345),
                    },
                    640,
                    70,
                    true,
                    1,
                )
                .is_err()
        );

        // Real GDI BitBlt fullscreen capture -> valid JPEG
        let frame = backend
            .capture_frame(
                &CaptureScope::FullScreen { display_id: None },
                640,
                75,
                true,
                42,
            )
            .unwrap();
        assert_eq!(frame.seq, 42);
        assert!(frame.width > 0 && frame.width <= 640);
        assert!(frame.height > 0 && frame.height <= 640);
        assert!(frame.jpeg_bytes.len() > 200);
        assert_eq!(&frame.jpeg_bytes[0..2], &[0xFF, 0xD8]);
        assert!(frame.capture_backend.starts_with("gdi-bitblt"));
        // Runtime WGC availability probe must never crash and must reject empty open_target
        let _ = probe_wgc_available();
        assert!(backend.open_target("   ").is_err());
    }

    #[test]
    fn windows_hook_thread_installs_and_tears_down_cleanly() {
        let backend = WindowsBackend::new();
        let _ = backend.drain_hook_events();
        let _ = backend.cursor_position();
        let _ = backend.is_foreground_elevated();
        backend.let_go_all();
        drop(backend);
    }

    #[test]
    fn windows_uia_query_respects_bounds_and_password_privacy() {
        let backend = WindowsBackend::new_without_hooks();
        if let Ok(elements) = backend.query_ax_elements(&CaptureScope::default()) {
            assert!(elements.len() <= MAX_UIA_ELEMENTS);
            for el in &elements {
                if el.is_password {
                    assert!(
                        el.value.is_none(),
                        "Password element must NEVER expose a value"
                    );
                }
            }
        }
    }
}
