//! Low-Level Input Arbiter & Emergency Stop (`Esc Esc` and fail-safe `HooksLost`).
//!
//! Self-injected OS input events carry [`EVENT_TAG`] in `dwExtraInfo` (Windows) /
//! event user data (macOS) and are always ignored so the agent never interrupts itself.

use std::collections::VecDeque;

use drivesky_core::OperatingMode;
use serde::{Deserialize, Serialize};

/// Magic tag stamped onto DriveSky's own injected keyboard/mouse events.
pub const EVENT_TAG: usize = 0x05C7_D1FE;

/// Default window for double-Escape emergency stop (1,000 ms).
pub const DEFAULT_ESCAPE_WINDOW_MS: u64 = 1000;

/// Sliding window for mouse-move jitter filtering (250 ms).
pub const MOUSE_JITTER_WINDOW_MS: u64 = 250;

/// Number of untagged mouse-move events within [`MOUSE_JITTER_WINDOW_MS`] required
/// to classify jitter/motion as intentional user pointer movement.
pub const MOUSE_JITTER_MIN_MOVES: usize = 3;

/// Default pointer displacement threshold in pixels matching `SafetyConfig::default().pointer_tolerance_px`.
pub const DEFAULT_POINTER_TOLERANCE_PX: i32 = 18;

/// Low-level OS input hook event delivered to [`InputArbiter::handle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputEvent {
    KeyDown {
        vk: u32,
        is_escape: bool,
        tag: usize,
        ts_ms: u64,
    },
    KeyUp {
        vk: u32,
        tag: usize,
        ts_ms: u64,
    },
    MouseDown {
        tag: usize,
        ts_ms: u64,
    },
    MouseUp {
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
    /// OS low-level input hooks dropped or failed to install -> fail-safe immediate kill.
    HooksLost,
}

/// Action the runtime must take in response to an [`InputEvent`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArbiterDecision {
    Ignore,
    Interrupt { reason: String },
    KillAll { reason: String },
}

impl ArbiterDecision {
    pub fn is_ignore(&self) -> bool {
        matches!(self, Self::Ignore)
    }

    pub fn is_interrupt(&self) -> bool {
        matches!(self, Self::Interrupt { .. })
    }

    pub fn is_kill_all(&self) -> bool {
        matches!(self, Self::KillAll { .. })
    }
}

#[derive(Debug, Clone, Copy)]
struct MouseSample {
    x: i32,
    y: i32,
    ts_ms: u64,
}

/// Pure, deterministic state machine mediating user vs. agent input events.
#[derive(Debug, Clone)]
pub struct InputArbiter {
    mode: OperatingMode,
    busy: bool,
    pointer_tolerance_px: i32,
    escape_window_ms: u64,
    last_escape_ms: Option<u64>,
    mouse_samples: VecDeque<MouseSample>,
    killed: bool,
    kill_reason: Option<String>,
}

impl InputArbiter {
    pub fn new(mode: OperatingMode, pointer_tolerance_px: i32) -> Self {
        Self {
            mode,
            busy: false,
            pointer_tolerance_px: pointer_tolerance_px.max(1),
            escape_window_ms: DEFAULT_ESCAPE_WINDOW_MS,
            last_escape_ms: None,
            mouse_samples: VecDeque::with_capacity(8),
            killed: false,
            kill_reason: None,
        }
    }

    pub fn mode(&self) -> OperatingMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: OperatingMode) {
        self.mode = mode;
        self.mouse_samples.clear();
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        if !busy {
            self.mouse_samples.clear();
        }
    }

    pub fn is_killed(&self) -> bool {
        self.killed
    }

    pub fn kill_reason(&self) -> Option<&str> {
        self.kill_reason.as_deref()
    }

    /// Resets the latched kill-switch state (e.g., when the user starts a fresh task).
    pub fn reset_kill(&mut self) {
        self.killed = false;
        self.kill_reason = None;
        self.last_escape_ms = None;
        self.mouse_samples.clear();
    }

    /// Whether user input interrupts the agent while busy in the current mode.
    /// `Drive` and `DryRun` yield to user input; `Background` and `Guide` do not.
    fn interrupts_on_user_input(&self) -> bool {
        self.busy && matches!(self.mode, OperatingMode::Drive | OperatingMode::DryRun)
    }

    fn trigger_kill(&mut self, reason: impl Into<String>) -> ArbiterDecision {
        let reason = reason.into();
        self.killed = true;
        self.kill_reason = Some(reason.clone());
        self.last_escape_ms = None;
        self.mouse_samples.clear();
        ArbiterDecision::KillAll { reason }
    }

    /// Processes a single low-level [`InputEvent`] and returns an [`ArbiterDecision`].
    pub fn handle(&mut self, event: InputEvent) -> ArbiterDecision {
        match event {
            // Fail-safe: losing low-level input hooks immediately kills all automation
            // in EVERY mode (cannot guarantee Esc-Esc emergency stop without hooks!).
            InputEvent::HooksLost => {
                self.trigger_kill("Low-level input hooks lost (fail-safe emergency stop)")
            }

            InputEvent::KeyDown {
                vk: _,
                is_escape,
                tag,
                ts_ms,
            } => {
                if tag == EVENT_TAG {
                    return ArbiterDecision::Ignore;
                }

                if is_escape {
                    if let Some(prev) = self.last_escape_ms {
                        if ts_ms >= prev && ts_ms - prev <= self.escape_window_ms {
                            return self.trigger_kill("Double Escape pressed within 1000ms");
                        }
                    }
                    self.last_escape_ms = Some(ts_ms);
                    if self.interrupts_on_user_input() {
                        return ArbiterDecision::Interrupt {
                            reason: "User pressed Escape".into(),
                        };
                    }
                    return ArbiterDecision::Ignore;
                }

                if self.interrupts_on_user_input() {
                    ArbiterDecision::Interrupt {
                        reason: "User keyboard input detected".into(),
                    }
                } else {
                    ArbiterDecision::Ignore
                }
            }

            InputEvent::KeyUp { .. } | InputEvent::MouseUp { .. } => ArbiterDecision::Ignore,

            InputEvent::MouseDown { tag, .. } => {
                if tag == EVENT_TAG {
                    return ArbiterDecision::Ignore;
                }
                if self.interrupts_on_user_input() {
                    ArbiterDecision::Interrupt {
                        reason: "User mouse click detected".into(),
                    }
                } else {
                    ArbiterDecision::Ignore
                }
            }

            InputEvent::Scroll { tag, .. } => {
                if tag == EVENT_TAG {
                    return ArbiterDecision::Ignore;
                }
                if self.interrupts_on_user_input() {
                    ArbiterDecision::Interrupt {
                        reason: "User scroll input detected".into(),
                    }
                } else {
                    ArbiterDecision::Ignore
                }
            }

            InputEvent::MouseMove { x, y, tag, ts_ms } => {
                if tag == EVENT_TAG || !self.interrupts_on_user_input() {
                    return ArbiterDecision::Ignore;
                }

                // Prune samples older than MOUSE_JITTER_WINDOW_MS (250 ms) or out-of-order.
                while let Some(front) = self.mouse_samples.front() {
                    if ts_ms < front.ts_ms || ts_ms - front.ts_ms > MOUSE_JITTER_WINDOW_MS {
                        self.mouse_samples.pop_front();
                    } else {
                        break;
                    }
                }

                let exceeded_tolerance = if let Some(anchor) = self.mouse_samples.front() {
                    let dx = i64::from(x) - i64::from(anchor.x);
                    let dy = i64::from(y) - i64::from(anchor.y);
                    let tol = i64::from(self.pointer_tolerance_px);
                    dx * dx + dy * dy > tol * tol
                } else {
                    false
                };

                self.mouse_samples.push_back(MouseSample { x, y, ts_ms });

                if exceeded_tolerance || self.mouse_samples.len() >= MOUSE_JITTER_MIN_MOVES {
                    self.mouse_samples.clear();
                    ArbiterDecision::Interrupt {
                        reason: "User mouse movement detected".into(),
                    }
                } else {
                    ArbiterDecision::Ignore
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_escape_kills_in_every_mode() {
        for mode in [
            OperatingMode::DryRun,
            OperatingMode::Background,
            OperatingMode::Drive,
            OperatingMode::Guide,
        ] {
            let mut arbiter = InputArbiter::new(mode, DEFAULT_POINTER_TOLERANCE_PX);
            let d1 = arbiter.handle(InputEvent::KeyDown {
                vk: 0x1B,
                is_escape: true,
                tag: 0,
                ts_ms: 1000,
            });
            assert!(!d1.is_kill_all());

            let d2 = arbiter.handle(InputEvent::KeyDown {
                vk: 0x1B,
                is_escape: true,
                tag: 0,
                ts_ms: 1800,
            });
            assert!(d2.is_kill_all(), "mode {mode:?} must KillAll on Esc Esc");
            assert!(arbiter.is_killed());
        }
    }

    #[test]
    fn hooks_lost_triggers_immediate_kill_all() {
        for mode in [
            OperatingMode::DryRun,
            OperatingMode::Background,
            OperatingMode::Drive,
            OperatingMode::Guide,
        ] {
            let mut arbiter = InputArbiter::new(mode, DEFAULT_POINTER_TOLERANCE_PX);
            let d = arbiter.handle(InputEvent::HooksLost);
            assert!(d.is_kill_all());
            assert!(arbiter.is_killed());
        }
    }

    #[test]
    fn tagged_events_are_always_ignored() {
        let mut arbiter = InputArbiter::new(OperatingMode::Drive, DEFAULT_POINTER_TOLERANCE_PX);
        arbiter.set_busy(true);
        assert_eq!(
            arbiter.handle(InputEvent::KeyDown {
                vk: 0x1B,
                is_escape: true,
                tag: EVENT_TAG,
                ts_ms: 100,
            }),
            ArbiterDecision::Ignore
        );
        assert_eq!(
            arbiter.handle(InputEvent::KeyDown {
                vk: 0x1B,
                is_escape: true,
                tag: EVENT_TAG,
                ts_ms: 200,
            }),
            ArbiterDecision::Ignore
        );
        assert_eq!(
            arbiter.handle(InputEvent::MouseDown {
                tag: EVENT_TAG,
                ts_ms: 250,
            }),
            ArbiterDecision::Ignore
        );
    }

    #[test]
    fn mouse_move_jitter_filter_and_mode_gating() {
        let mut arbiter = InputArbiter::new(OperatingMode::Drive, 18);
        arbiter.set_busy(true);

        // Two small moves within 250ms -> ignored (jitter)
        assert_eq!(
            arbiter.handle(InputEvent::MouseMove {
                x: 100,
                y: 100,
                tag: 0,
                ts_ms: 1000,
            }),
            ArbiterDecision::Ignore
        );
        assert_eq!(
            arbiter.handle(InputEvent::MouseMove {
                x: 103,
                y: 102,
                tag: 0,
                ts_ms: 1050,
            }),
            ArbiterDecision::Ignore
        );
        // Third move within 250ms -> Interrupt!
        assert!(arbiter
            .handle(InputEvent::MouseMove {
                x: 105,
                y: 104,
                tag: 0,
                ts_ms: 1100,
            })
            .is_interrupt());

        // Large single displacement (>18px) on 2nd sample -> Interrupt!
        assert_eq!(
            arbiter.handle(InputEvent::MouseMove {
                x: 200,
                y: 200,
                tag: 0,
                ts_ms: 2000,
            }),
            ArbiterDecision::Ignore
        );
        assert!(arbiter
            .handle(InputEvent::MouseMove {
                x: 250,
                y: 200,
                tag: 0,
                ts_ms: 2020,
            })
            .is_interrupt());

        // Background & Guide modes ignore mouse moves even when busy!
        for mode in [OperatingMode::Background, OperatingMode::Guide] {
            let mut bg = InputArbiter::new(mode, 18);
            bg.set_busy(true);
            for i in 0..5 {
                assert_eq!(
                    bg.handle(InputEvent::MouseMove {
                        x: i * 100,
                        y: i * 100,
                        tag: 0,
                        ts_ms: 3000 + (i as u64) * 10,
                    }),
                    ArbiterDecision::Ignore
                );
            }
        }
    }
}
