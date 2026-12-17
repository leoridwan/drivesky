//! Pure cross-platform Windows Virtual Key table, paced typing planner,
//! held-input state tracker, modifier guard, and checked scroll delta math.
//!
//! Always compiled and unit-tested on all operating systems (Windows, macOS, Linux).

use crate::traits::MouseButton;

/// Magic `dwExtraInfo` tag stamped onto every `SendInput` event emitted by DriveSky so our
/// low-level keyboard/mouse hooks can distinguish agent input from real user input.
pub const EVENT_TAG: usize = 0x05C7_D1FE;

/// Per-character inter-keystroke delay in milliseconds for paced typing.
/// Fixes Freefall #939 & #1260 (Windows 11 Notepad XAML/WinUI text corruption when
/// `KEYEVENTF_UNICODE` events are blasted in a single burst without pacing).
pub const TYPE_GAP_MS: u64 = 15;

/// Standard Windows scroll wheel detent (`WHEEL_DELTA`).
pub const WHEEL_DELTA: i64 = 120;

// Common Windows Virtual-Key codes
pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12; // Alt
pub const VK_PAUSE: u16 = 0x13;
pub const VK_CAPITAL: u16 = 0x14;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21; // Page Up
pub const VK_NEXT: u16 = 0x22; // Page Down
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_SNAPSHOT: u16 = 0x2C; // Print Screen
pub const VK_INSERT: u16 = 0x2D;
pub const VK_DELETE: u16 = 0x2E;
pub const VK_LWIN: u16 = 0x5B;
pub const VK_RWIN: u16 = 0x5C;
pub const VK_APPS: u16 = 0x5D;
pub const VK_NUMPAD0: u16 = 0x60;
pub const VK_MULTIPLY: u16 = 0x6A;
pub const VK_ADD: u16 = 0x6B;
pub const VK_SUBTRACT: u16 = 0x6D;
pub const VK_DECIMAL: u16 = 0x6E;
pub const VK_DIVIDE: u16 = 0x6F;
pub const VK_F1: u16 = 0x70;
pub const VK_NUMLOCK: u16 = 0x90;
pub const VK_SCROLL: u16 = 0x91;
pub const VK_LSHIFT: u16 = 0xA0;
pub const VK_RSHIFT: u16 = 0xA1;
pub const VK_LCONTROL: u16 = 0xA2;
pub const VK_RCONTROL: u16 = 0xA3;
pub const VK_LMENU: u16 = 0xA4;
pub const VK_RMENU: u16 = 0xA5;
pub const VK_VOLUME_MUTE: u16 = 0xAD;
pub const VK_VOLUME_DOWN: u16 = 0xAE;
pub const VK_VOLUME_UP: u16 = 0xAF;
pub const VK_MEDIA_NEXT_TRACK: u16 = 0xB0;
pub const VK_MEDIA_PREV_TRACK: u16 = 0xB1;
pub const VK_MEDIA_STOP: u16 = 0xB2;
pub const VK_MEDIA_PLAY_PAUSE: u16 = 0xB3;
pub const VK_OEM_1: u16 = 0xBA; // ;:
pub const VK_OEM_PLUS: u16 = 0xBB; // =+
pub const VK_OEM_COMMA: u16 = 0xBC; // ,<
pub const VK_OEM_MINUS: u16 = 0xBD; // -_
pub const VK_OEM_PERIOD: u16 = 0xBE; // .>
pub const VK_OEM_2: u16 = 0xBF; // /?
pub const VK_OEM_3: u16 = 0xC0; // `~
pub const VK_OEM_4: u16 = 0xDB; // [{
pub const VK_OEM_5: u16 = 0xDC; // \|
pub const VK_OEM_6: u16 = 0xDD; // ]}
pub const VK_OEM_7: u16 = 0xDE; // '"

/// Virtual keys that require `KEYEVENTF_EXTENDEDKEY` in Win32 `SendInput`.
pub const EXTENDED_VKS: &[u16] = &[
    VK_PRIOR,
    VK_NEXT,
    VK_END,
    VK_HOME,
    VK_LEFT,
    VK_UP,
    VK_RIGHT,
    VK_DOWN,
    VK_SNAPSHOT,
    VK_INSERT,
    VK_DELETE,
    VK_LWIN,
    VK_RWIN,
    VK_APPS,
    VK_DIVIDE,
    VK_NUMLOCK,
    VK_RCONTROL,
    VK_RMENU,
    VK_VOLUME_MUTE,
    VK_VOLUME_DOWN,
    VK_VOLUME_UP,
    VK_MEDIA_NEXT_TRACK,
    VK_MEDIA_PREV_TRACK,
    VK_MEDIA_STOP,
    VK_MEDIA_PLAY_PAUSE,
];

/// Modifier virtual keys checked by `modifier_guard`.
pub const MODIFIER_VKS: &[u16] = &[
    VK_LSHIFT,
    VK_RSHIFT,
    VK_LCONTROL,
    VK_RCONTROL,
    VK_LMENU,
    VK_RMENU,
    VK_LWIN,
    VK_RWIN,
];

/// Returns true if the virtual key requires `KEYEVENTF_EXTENDEDKEY`.
pub fn is_extended(vk: u16) -> bool {
    EXTENDED_VKS.contains(&vk)
}

/// Returns true if `vk` is a keyboard modifier key.
pub fn is_modifier(vk: u16) -> bool {
    matches!(
        vk,
        VK_SHIFT
            | VK_CONTROL
            | VK_MENU
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
    )
}

/// Resolves a key name (case-insensitive) into its exact Windows Virtual-Key code.
pub fn virtual_key(name: &str) -> Option<u16> {
    if name == " " {
        return Some(VK_SPACE);
    }
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();

    // Single ASCII alphanumeric character
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some((b - b'a') as u16 + 0x41);
        }
        if b.is_ascii_digit() {
            return Some(b as u16); // '0'..='9' == 0x30..=0x39
        }
    }

    // Function keys F1..F24
    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u16>() {
            if (1..=24).contains(&n) {
                return Some(VK_F1 + (n - 1));
            }
        }
    }

    // Numpad 0..9
    if let Some(rest) = lower
        .strip_prefix("numpad")
        .or_else(|| lower.strip_prefix("num"))
    {
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_digit() {
                return Some(VK_NUMPAD0 + (b - b'0') as u16);
            }
        }
    }

    match lower.as_str() {
        // Modifiers
        "shift" | "lshift" | "leftshift" => Some(VK_LSHIFT),
        "rshift" | "rightshift" => Some(VK_RSHIFT),
        "ctrl" | "control" | "lctrl" | "lcontrol" | "leftctrl" | "leftcontrol" => Some(VK_LCONTROL),
        "rctrl" | "rcontrol" | "rightctrl" | "rightcontrol" => Some(VK_RCONTROL),
        "alt" | "option" | "lalt" | "lmenu" | "leftalt" => Some(VK_LMENU),
        "ralt" | "rmenu" | "rightalt" | "altgr" => Some(VK_RMENU),
        "win" | "lwin" | "windows" | "super" | "meta" | "cmd" | "command" => Some(VK_LWIN),
        "rwin" | "rightwin" => Some(VK_RWIN),

        // Editing / whitespace
        "enter" | "return" | "ret" | "cr" => Some(VK_RETURN),
        "tab" => Some(VK_TAB),
        "backspace" | "back" | "bs" => Some(VK_BACK),
        "space" | "spacebar" => Some(VK_SPACE),
        "esc" | "escape" => Some(VK_ESCAPE),
        "capslock" | "caps" => Some(VK_CAPITAL),
        "numlock" => Some(VK_NUMLOCK),
        "scrolllock" | "scroll" => Some(VK_SCROLL),
        "pause" | "break" => Some(VK_PAUSE),
        "printscreen" | "prtsc" | "prtscr" | "snapshot" => Some(VK_SNAPSHOT),
        "apps" | "menu" | "contextmenu" => Some(VK_APPS),

        // Navigation
        "up" | "arrowup" => Some(VK_UP),
        "down" | "arrowdown" => Some(VK_DOWN),
        "left" | "arrowleft" => Some(VK_LEFT),
        "right" | "arrowright" => Some(VK_RIGHT),
        "home" => Some(VK_HOME),
        "end" => Some(VK_END),
        "pageup" | "pgup" | "prior" => Some(VK_PRIOR),
        "pagedown" | "pgdn" | "next" => Some(VK_NEXT),
        "insert" | "ins" => Some(VK_INSERT),
        "delete" | "del" => Some(VK_DELETE),

        // OEM punctuation
        ";" | "semicolon" => Some(VK_OEM_1),
        "=" | "+" | "equal" | "equals" | "plus" => Some(VK_OEM_PLUS),
        "," | "comma" => Some(VK_OEM_COMMA),
        "-" | "minus" | "hyphen" => Some(VK_OEM_MINUS),
        "." | "period" | "dot" => Some(VK_OEM_PERIOD),
        "/" | "slash" => Some(VK_OEM_2),
        "`" | "grave" | "backtick" | "tilde" => Some(VK_OEM_3),
        "[" | "lbracket" | "bracketleft" => Some(VK_OEM_4),
        "\\" | "backslash" => Some(VK_OEM_5),
        "]" | "rbracket" | "bracketright" => Some(VK_OEM_6),
        "'" | "quote" | "apostrophe" => Some(VK_OEM_7),

        // Numpad operators
        "multiply" | "numpadmultiply" => Some(VK_MULTIPLY),
        "add" | "numpadadd" => Some(VK_ADD),
        "subtract" | "numpadsubtract" => Some(VK_SUBTRACT),
        "decimal" | "numpaddecimal" => Some(VK_DECIMAL),
        "divide" | "numpaddivide" => Some(VK_DIVIDE),

        // Media keys
        "volumemute" | "mute" => Some(VK_VOLUME_MUTE),
        "volumedown" => Some(VK_VOLUME_DOWN),
        "volumeup" => Some(VK_VOLUME_UP),
        "medianext" | "nexttrack" => Some(VK_MEDIA_NEXT_TRACK),
        "mediaprev" | "prevtrack" => Some(VK_MEDIA_PREV_TRACK),
        "mediastop" => Some(VK_MEDIA_STOP),
        "mediaplaypause" | "playpause" => Some(VK_MEDIA_PLAY_PAUSE),

        _ => None,
    }
}

/// Individual typing unit emitted by [`typed_units`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedUnit {
    /// Virtual-key press/release (used for `VK_RETURN`, `VK_TAB`).
    VirtualKey(u16),
    /// Single UTF-16 code unit sent with `KEYEVENTF_UNICODE` (including surrogate pairs).
    Unicode(u16),
}

/// Converts text into a flat sequence of Windows typing units:
/// - `\r\n`, `\n`, and `\r` normalize to `TypedUnit::VirtualKey(VK_RETURN)`
/// - `\t` becomes `TypedUnit::VirtualKey(VK_TAB)`
/// - All other Unicode scalar values become UTF-16 code units (1 unit for BMP,
///   2 units `[high_surrogate, low_surrogate]` for supplementary characters such as emoji).
pub fn typed_units(text: &str) -> Vec<TypedUnit> {
    let mut out = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut utf16_buf = [0u16; 2];

    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(TypedUnit::VirtualKey(VK_RETURN));
            }
            '\n' => out.push(TypedUnit::VirtualKey(VK_RETURN)),
            '\t' => out.push(TypedUnit::VirtualKey(VK_TAB)),
            other => {
                for &unit in other.encode_utf16(&mut utf16_buf).iter() {
                    out.push(TypedUnit::Unicode(unit));
                }
            }
        }
    }

    out
}

/// One paced typing step containing one logical character (1 VK, 1 BMP UTF-16 unit,
/// or an atomic 2-unit UTF-16 surrogate pair) plus the post-step pacing delay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacedStep {
    pub units: Vec<TypedUnit>,
    pub delay_after_ms: u64,
}

/// Plans paced typing steps with `gap_ms` (normally [`TYPE_GAP_MS`] = 15ms) between characters.
/// Keeps UTF-16 surrogate pairs together in the same step so an emoji is never split across a sleep.
pub fn pace_typing(text: &str, gap_ms: u64) -> Vec<PacedStep> {
    let mut steps = Vec::new();
    let mut chars = text.chars().peekable();
    let mut utf16_buf = [0u16; 2];

    while let Some(ch) = chars.next() {
        let units = match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                vec![TypedUnit::VirtualKey(VK_RETURN)]
            }
            '\n' => vec![TypedUnit::VirtualKey(VK_RETURN)],
            '\t' => vec![TypedUnit::VirtualKey(VK_TAB)],
            other => other
                .encode_utf16(&mut utf16_buf)
                .iter()
                .map(|&u| TypedUnit::Unicode(u))
                .collect(),
        };
        let has_more = chars.peek().is_some();
        steps.push(PacedStep {
            units,
            delay_after_ms: if has_more { gap_ms } else { 0 },
        });
    }

    steps
}

/// Platform-independent representation of a planned low-level OS input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannedInput {
    KeyDown { vk: u16, extended: bool },
    KeyUp { vk: u16, extended: bool },
    UnicodeDown { code_unit: u16 },
    UnicodeUp { code_unit: u16 },
    MouseMoveAbs { x: i32, y: i32 },
    MouseDown { button: MouseButton },
    MouseUp { button: MouseButton },
    WheelVertical { delta: i32 },
    WheelHorizontal { delta: i32 },
}

/// Plans press-and-release events for a key chord (e.g., `["ctrl", "shift", "s"]`).
pub fn plan_key_combo(keys: &[String]) -> Result<Vec<PlannedInput>, String> {
    if keys.is_empty() {
        return Err("Key combo cannot be empty".to_string());
    }
    let mut vks = Vec::with_capacity(keys.len());
    for k in keys {
        let vk = virtual_key(k).ok_or_else(|| format!("Unknown virtual key name: '{k}'"))?;
        vks.push(vk);
    }

    let mut events = Vec::with_capacity(vks.len() * 2);
    for &vk in &vks {
        events.push(PlannedInput::KeyDown {
            vk,
            extended: is_extended(vk),
        });
    }
    for &vk in vks.iter().rev() {
        events.push(PlannedInput::KeyUp {
            vk,
            extended: is_extended(vk),
        });
    }
    Ok(events)
}

/// Tracks a currently depressed mouse button along with its original press location.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldButton {
    pub button: MouseButton,
    pub pressed_at: (i32, i32),
}

/// Tracks all keyboard keys and mouse buttons currently held down by the agent so they can
/// always be cleanly released on abort (`let_go_events`) or explicit `ReleaseAll`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HeldState {
    keys: Vec<u16>,
    buttons: Vec<HeldButton>,
}

impl HeldState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_key_down(&mut self, vk: u16) {
        if !self.keys.contains(&vk) {
            self.keys.push(vk);
        }
    }

    pub fn record_key_up(&mut self, vk: u16) {
        self.keys.retain(|&k| k != vk);
    }

    pub fn record_mouse_down(&mut self, button: MouseButton, x: i32, y: i32) {
        if let Some(existing) = self.buttons.iter_mut().find(|b| b.button == button) {
            existing.pressed_at = (x, y);
        } else {
            self.buttons.push(HeldButton {
                button,
                pressed_at: (x, y),
            });
        }
    }

    pub fn record_mouse_up(&mut self, button: MouseButton) {
        self.buttons.retain(|b| b.button != button);
    }

    pub fn is_key_held(&self, vk: u16) -> bool {
        self.keys.contains(&vk)
    }

    pub fn held_keys(&self) -> &[u16] {
        &self.keys
    }

    pub fn held_buttons(&self) -> &[HeldButton] {
        &self.buttons
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.buttons.is_empty()
    }

    /// Generates emergency abort release events:
    /// For every held mouse button (in LIFO order), moves the cursor back to `pressed_at`
    /// BEFORE emitting `MouseUp` so an aborted drag cancels cleanly instead of dropping
    /// items at an unintended destination. Then releases all held keys in LIFO order.
    pub fn let_go_events(&mut self) -> Vec<PlannedInput> {
        let mut events = Vec::with_capacity(self.buttons.len() * 2 + self.keys.len());
        for hb in self.buttons.drain(..).rev() {
            events.push(PlannedInput::MouseMoveAbs {
                x: hb.pressed_at.0,
                y: hb.pressed_at.1,
            });
            events.push(PlannedInput::MouseUp { button: hb.button });
        }
        for vk in self.keys.drain(..).rev() {
            events.push(PlannedInput::KeyUp {
                vk,
                extended: is_extended(vk),
            });
        }
        events
    }

    /// Generates normal release events (releasing buttons in place without moving cursor back,
    /// followed by all held keys in LIFO order).
    pub fn release_all_events(&mut self) -> Vec<PlannedInput> {
        let mut events = Vec::with_capacity(self.buttons.len() + self.keys.len());
        for hb in self.buttons.drain(..).rev() {
            events.push(PlannedInput::MouseUp { button: hb.button });
        }
        for vk in self.keys.drain(..).rev() {
            events.push(PlannedInput::KeyUp {
                vk,
                extended: is_extended(vk),
            });
        }
        events
    }
}

fn agent_holds_modifier(held: &HeldState, vk: u16) -> bool {
    if held.is_key_held(vk) {
        return true;
    }
    match vk {
        VK_LSHIFT | VK_RSHIFT => held.is_key_held(VK_SHIFT),
        VK_LCONTROL | VK_RCONTROL => held.is_key_held(VK_CONTROL),
        VK_LMENU | VK_RMENU => held.is_key_held(VK_MENU),
        _ => false,
    }
}

/// Checks whether the human user is currently holding any physical modifier key
/// (`Shift`, `Ctrl`, `Alt`, `Win`), excluding any modifier keys currently held by the agent.
///
/// Returns `Ok(())` when safe to inject input, or `Err(user_held_vks)` listing the
/// conflicting user-held modifier virtual keys.
pub fn modifier_guard<F>(held: &HeldState, is_key_down: F) -> Result<(), Vec<u16>>
where
    F: Fn(u16) -> bool,
{
    let mut user_held = Vec::new();
    for &vk in MODIFIER_VKS {
        if !agent_holds_modifier(held, vk) && is_key_down(vk) {
            user_held.push(vk);
        }
    }
    if user_held.is_empty() {
        Ok(())
    } else {
        Err(user_held)
    }
}

/// Computes `notches * WHEEL_DELTA (120)` with strict overflow checking.
/// Rejects extreme values like `i64::MIN` or `i64::MAX` cleanly instead of wrapping or panicking.
pub fn wheel_delta_checked(notches: i64) -> Result<i32, String> {
    let scaled = notches
        .checked_mul(WHEEL_DELTA)
        .ok_or_else(|| format!("Scroll wheel delta overflow for notches={notches}"))?;
    i32::try_from(scaled)
        .map_err(|_| format!("Scroll wheel delta {scaled} exceeds Win32 i32 range"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_core_and_extended_virtual_keys() {
        assert_eq!(virtual_key("a"), Some(0x41));
        assert_eq!(virtual_key("Z"), Some(0x5A));
        assert_eq!(virtual_key("0"), Some(0x30));
        assert_eq!(virtual_key("9"), Some(0x39));
        assert_eq!(virtual_key("F1"), Some(0x70));
        assert_eq!(virtual_key("f12"), Some(0x7B));
        assert_eq!(virtual_key("f24"), Some(0x87));
        assert_eq!(virtual_key("f25"), None);
        assert_eq!(virtual_key("Enter"), Some(VK_RETURN));
        assert_eq!(virtual_key("escape"), Some(VK_ESCAPE));
        assert_eq!(virtual_key("Ctrl"), Some(VK_LCONTROL));
        assert_eq!(virtual_key("RControl"), Some(VK_RCONTROL));
        assert_eq!(virtual_key("AltGr"), Some(VK_RMENU));
        assert_eq!(virtual_key(" "), Some(VK_SPACE));
        assert_eq!(virtual_key("Delete"), Some(VK_DELETE));
        assert_eq!(virtual_key("nonexistent_key"), None);

        assert!(is_extended(VK_DELETE));
        assert!(is_extended(VK_RCONTROL));
        assert!(is_extended(VK_RIGHT));
        assert!(is_extended(VK_LWIN));
        assert!(!is_extended(VK_LCONTROL));
        assert!(!is_extended(VK_RETURN));
        assert!(!is_extended(0x41));
    }

    #[test]
    fn typed_units_handles_crlf_tabs_and_surrogate_pairs() {
        let units = typed_units("a\r\nb\nc\td🚀");
        // '🚀' = U+1F680 -> UTF-16 surrogate pair [0xD83D, 0xDE80]
        assert_eq!(
            units,
            vec![
                TypedUnit::Unicode(b'a' as u16),
                TypedUnit::VirtualKey(VK_RETURN),
                TypedUnit::Unicode(b'b' as u16),
                TypedUnit::VirtualKey(VK_RETURN),
                TypedUnit::Unicode(b'c' as u16),
                TypedUnit::VirtualKey(VK_TAB),
                TypedUnit::Unicode(b'd' as u16),
                TypedUnit::Unicode(0xD83D),
                TypedUnit::Unicode(0xDE80),
            ]
        );
    }

    #[test]
    fn pace_typing_keeps_surrogate_pairs_atomic_with_15ms_gap() {
        let steps = pace_typing("Hi🚀\r\n!", TYPE_GAP_MS);
        assert_eq!(steps.len(), 5);
        assert_eq!(steps[0].units, vec![TypedUnit::Unicode(b'H' as u16)]);
        assert_eq!(steps[0].delay_after_ms, 15);
        assert_eq!(steps[2].units, vec![TypedUnit::Unicode(0xD83D), TypedUnit::Unicode(0xDE80)]);
        assert_eq!(steps[2].delay_after_ms, 15);
        assert_eq!(steps[3].units, vec![TypedUnit::VirtualKey(VK_RETURN)]);
        assert_eq!(steps[3].delay_after_ms, 15);
        assert_eq!(steps[4].units, vec![TypedUnit::Unicode(b'!' as u16)]);
        assert_eq!(steps[4].delay_after_ms, 0);
    }

    #[test]
    fn held_state_let_go_moves_back_to_pressed_at_before_mouse_up() {
        let mut held = HeldState::new();
        held.record_key_down(VK_LCONTROL);
        held.record_key_down(VK_LSHIFT);
        held.record_mouse_down(MouseButton::Left, 320, 480);

        let events = held.let_go_events();
        assert_eq!(
            events,
            vec![
                PlannedInput::MouseMoveAbs { x: 320, y: 480 },
                PlannedInput::MouseUp {
                    button: MouseButton::Left
                },
                PlannedInput::KeyUp {
                    vk: VK_LSHIFT,
                    extended: false
                },
                PlannedInput::KeyUp {
                    vk: VK_LCONTROL,
                    extended: false
                },
            ]
        );
        assert!(held.is_empty());
    }

    #[test]
    fn held_state_release_all_releases_in_place() {
        let mut held = HeldState::new();
        held.record_mouse_down(MouseButton::Right, 100, 200);
        held.record_key_down(VK_RCONTROL);

        let events = held.release_all_events();
        assert_eq!(
            events,
            vec![
                PlannedInput::MouseUp {
                    button: MouseButton::Right
                },
                PlannedInput::KeyUp {
                    vk: VK_RCONTROL,
                    extended: true
                },
            ]
        );
        assert!(held.is_empty());
    }

    #[test]
    fn modifier_guard_excludes_agent_held_and_catches_user_held() {
        let mut held = HeldState::new();
        held.record_key_down(VK_LCONTROL);

        // Agent holds LCtrl, user holds nothing -> OK
        assert!(modifier_guard(&held, |vk| vk == VK_LCONTROL).is_ok());

        // Agent holds LCtrl, user holds LAlt -> Err([VK_LMENU])
        let err = modifier_guard(&held, |vk| vk == VK_LCONTROL || vk == VK_LMENU).unwrap_err();
        assert_eq!(err, vec![VK_LMENU]);

        // Generic VK_SHIFT held by agent covers both LShift and RShift
        held.record_key_down(VK_SHIFT);
        assert!(modifier_guard(&held, |vk| vk == VK_LSHIFT || vk == VK_RSHIFT).is_ok());
        assert!(is_modifier(VK_LSHIFT));
        assert!(is_modifier(VK_LWIN));
        assert!(!is_modifier(VK_RETURN));
    }

    #[test]
    fn plan_key_combo_rejects_empty_and_unknown() {
        assert!(plan_key_combo(&[]).is_err());
        assert!(plan_key_combo(&["ctrl".into(), "bogus_key".into()]).is_err());
    }

    #[test]
    fn wheel_delta_checked_rejects_overflow() {
        assert_eq!(wheel_delta_checked(3).unwrap(), 360);
        assert_eq!(wheel_delta_checked(-5).unwrap(), -600);
        assert_eq!(wheel_delta_checked(0).unwrap(), 0);
        assert!(wheel_delta_checked(i64::MIN).is_err());
        assert!(wheel_delta_checked(i64::MAX).is_err());
        assert!(wheel_delta_checked((i32::MAX as i64) / 120 + 1).is_err());
    }

    #[test]
    fn plan_key_combo_emits_nested_down_and_reverse_up() {
        let events = plan_key_combo(&["ctrl".into(), "shift".into(), "delete".into()]).unwrap();
        assert_eq!(
            events,
            vec![
                PlannedInput::KeyDown {
                    vk: VK_LCONTROL,
                    extended: false
                },
                PlannedInput::KeyDown {
                    vk: VK_LSHIFT,
                    extended: false
                },
                PlannedInput::KeyDown {
                    vk: VK_DELETE,
                    extended: true
                },
                PlannedInput::KeyUp {
                    vk: VK_DELETE,
                    extended: true
                },
                PlannedInput::KeyUp {
                    vk: VK_LSHIFT,
                    extended: false
                },
                PlannedInput::KeyUp {
                    vk: VK_LCONTROL,
                    extended: false
                },
            ]
        );
    }
}
