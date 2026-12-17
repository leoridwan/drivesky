//! Top-level native `eframe::App` (`DriveSkyGuiApp`) unifying navigation rail, views,
//! keyboard shortcuts, Esc-Esc emergency stop, theme sync, and lightweight repaint scheduling.

use std::time::{Duration, Instant};

use drivesky_core::{MicState, VoiceMode};
use egui::{Color32, CornerRadius, Frame, Key, Margin, RichText, SidePanel, Stroke, TopBottomPanel, Vec2};

use crate::i18n::UiStrings;
use crate::state::AppController;
use crate::theme::{Palette, apply_theme, install_fonts, status_pill};
use crate::ui::{
    NavTab,
    brain_lab::{self, BrainLabViewState},
    command_bar::{self, CommandBarViewState},
    dashboard,
    history::{self, HistoryViewState},
    onboarding::{self, OnboardingViewState},
    settings::{self, SettingsViewState},
};

pub struct DriveSkyGuiApp {
    ctrl: AppController,
    active_tab: NavTab,
    applied_dark_theme: Option<bool>,
    palette: Palette,
    last_escape_press: Option<Instant>,

    // Per-view UI state
    command_view: CommandBarViewState,
    history_view: HistoryViewState,
    brain_view: BrainLabViewState,
    settings_view: SettingsViewState,
    onboarding_view: OnboardingViewState,
}

impl DriveSkyGuiApp {
    pub fn new(cc: &eframe::CreationContext<'_>, mut ctrl: AppController) -> Self {
        let font_ok = install_fonts(&cc.egui_ctx);
        ctrl.bengali_font_loaded = font_ok;
        let dark = ctrl.config.general.dark_theme;
        let palette = apply_theme(&cc.egui_ctx, dark);

        Self {
            ctrl,
            active_tab: NavTab::Command,
            applied_dark_theme: Some(dark),
            palette,
            last_escape_press: None,
            command_view: CommandBarViewState::default(),
            history_view: HistoryViewState::default(),
            brain_view: BrainLabViewState::default(),
            settings_view: SettingsViewState::default(),
            onboarding_view: OnboardingViewState::default(),
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let mut esc_pressed = false;
        let mut tab_shortcut: Option<NavTab> = None;

        ctx.input(|i| {
            if i.key_pressed(Key::Escape) {
                esc_pressed = true;
            }
            if i.modifiers.ctrl {
                if i.key_pressed(Key::Num1) {
                    tab_shortcut = Some(NavTab::Command);
                } else if i.key_pressed(Key::Num2) {
                    tab_shortcut = Some(NavTab::History);
                } else if i.key_pressed(Key::Num3) {
                    tab_shortcut = Some(NavTab::Dashboard);
                } else if i.key_pressed(Key::Num4) {
                    tab_shortcut = Some(NavTab::BrainLab);
                } else if i.key_pressed(Key::Num5) {
                    tab_shortcut = Some(NavTab::Settings);
                }
            }
        });

        if let Some(tab) = tab_shortcut {
            self.active_tab = tab;
        }

        if esc_pressed {
            let now = Instant::now();
            if let Some(prev) = self.last_escape_press {
                if now.duration_since(prev) <= Duration::from_millis(1000) {
                    self.last_escape_press = None;
                    self.ctrl
                        .trigger_emergency_stop("Double Escape pressed in DriveSky window");
                    return;
                }
            }
            self.last_escape_press = Some(now);

            if self.ctrl.pending_confirm.is_some() {
                self.ctrl.resolve_pending_confirm(false);
            } else if !self.ctrl.annotations.is_empty() || !self.ctrl.numbered_controls.is_empty() {
                self.ctrl.clear_annotations();
            }
        }
    }
}

impl eframe::App for DriveSkyGuiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1. Poll engine events, async completions, global Esc-Esc arbiter, mic & 1Hz sysinfo
        self.ctrl.tick();

        // 2. Sync dark/light theme only when toggled
        let want_dark = self.ctrl.config.general.dark_theme;
        if self.applied_dark_theme != Some(want_dark) {
            self.palette = apply_theme(ctx, want_dark);
            self.applied_dark_theme = Some(want_dark);
        }

        // 3. Keyboard shortcuts & Esc-Esc handler
        self.handle_shortcuts(ctx);

        let t = UiStrings::for_lang(self.ctrl.ui_language());
        let p = self.palette;

        // 4. Onboarding & Privacy Consent Gate on first launch
        if !self.ctrl.config.general.onboarding_completed {
            egui::CentralPanel::default()
                .frame(Frame::new().fill(p.bg).inner_margin(Margin::same(18)))
                .show(ctx, |ui| {
                    onboarding::show(ui, &mut self.ctrl, &mut self.onboarding_view, &t, &p);
                });
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }

        // 5. Left Navigation Rail
        SidePanel::left("drivesky_nav_rail")
            .resizable(false)
            .exact_width(178.0)
            .frame(
                Frame::new()
                    .fill(p.sidebar_bg)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .inner_margin(Margin::same(12)),
            )
            .show(ctx, |ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(t.app_title)
                            .strong()
                            .size(20.0)
                            .color(p.accent),
                    );
                    ui.label(RichText::new(t.app_subtitle).size(11.0).color(p.muted));
                    ui.add_space(14.0);

                    for (tab, label, shortcut) in [
                        (NavTab::Command, t.nav_command, "Ctrl+1"),
                        (NavTab::History, t.nav_history, "Ctrl+2"),
                        (NavTab::Dashboard, t.nav_dashboard, "Ctrl+3"),
                        (NavTab::BrainLab, t.nav_brain_lab, "Ctrl+4"),
                        (NavTab::Settings, t.nav_settings, "Ctrl+5"),
                    ] {
                        let selected = self.active_tab == tab;
                        let fill = if selected { p.accent_soft } else { Color32::TRANSPARENT };
                        let fg = if selected { p.accent } else { p.text };
                        let stroke = if selected {
                            Stroke::new(1.0_f32, p.accent)
                        } else {
                            Stroke::NONE
                        };
                        let btn = egui::Button::new(RichText::new(label).color(fg).strong().size(13.5))
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(ui.available_width(), 34.0));
                        if ui.add(btn).on_hover_text(shortcut).clicked() {
                            self.active_tab = tab;
                        }
                        ui.add_space(4.0);
                    }

                    // Bottom telemetry & quick theme toggle
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                        let theme_lbl = if self.ctrl.config.general.dark_theme {
                            "Light Theme"
                        } else {
                            "Dark Theme"
                        };
                        if ui
                            .add_sized(
                                Vec2::new(ui.available_width(), 28.0),
                                egui::Button::new(RichText::new(theme_lbl).size(12.0)),
                            )
                            .clicked()
                        {
                            self.ctrl.config.general.dark_theme =
                                !self.ctrl.config.general.dark_theme;
                            self.ctrl.save_config();
                        }

                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "RAM {:.1} MB  •  CPU {:.1}%",
                                self.ctrl.ram_mb, self.ctrl.cpu_pct
                            ))
                            .size(11.0)
                            .color(p.muted),
                        );

                        if self.ctrl.config.privacy.local_only_mode {
                            ui.add_space(4.0);
                            status_pill(ui, t.scope_local_only, p.emerald_soft, p.emerald);
                        }
                    });
                });
            });

        // 6. Optional Toast Bar at Bottom
        if let Some((msg, is_error, _)) = self.ctrl.toast.clone() {
            TopBottomPanel::bottom("drivesky_toast_bar")
                .frame(
                    Frame::new()
                        .fill(if is_error { p.crimson_soft } else { p.surface })
                        .stroke(Stroke::new(1.0_f32, if is_error { p.crimson } else { p.border }))
                        .inner_margin(Margin::symmetric(14, 7)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(msg)
                                .color(if is_error { p.crimson } else { p.text })
                                .strong()
                                .size(12.0),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(t.btn_dismiss).clicked() {
                                self.ctrl.toast = None;
                            }
                        });
                    });
                });
        }

        // 7. Central View Panel
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg).inner_margin(Margin::same(14)))
            .show(ctx, |ui| match self.active_tab {
                NavTab::Command => {
                    command_bar::show(ui, &mut self.ctrl, &mut self.command_view, &t, &p);
                }
                NavTab::History => {
                    history::show(ui, &mut self.ctrl, &mut self.history_view, &t, &p);
                }
                NavTab::Dashboard => {
                    dashboard::show(ui, &mut self.ctrl, &t, &p);
                }
                NavTab::BrainLab => {
                    brain_lab::show(ui, &mut self.ctrl, &mut self.brain_view, &t, &p);
                }
                NavTab::Settings => {
                    settings::show(ui, &mut self.ctrl, &mut self.settings_view, &t, &p);
                }
            });

        // 8. Adaptive lightweight repaint cadence (ultra-low idle CPU!)
        let active_realtime = self.ctrl.task_running
            || self.ctrl.pending_confirm.is_some()
            || self.ctrl.ptt_recording
            || self.ctrl.voice_mode == VoiceMode::Continuous
            || matches!(self.ctrl.mic_state, MicState::Capturing { .. });

        if active_realtime {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else {
            ctx.request_repaint_after(Duration::from_millis(400));
        }
    }
}
