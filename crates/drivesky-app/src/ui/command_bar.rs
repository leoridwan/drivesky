//! Flagship Command Bar view with Privacy Scope, Monitor Selector, Hardware-Truthful Mic Meter,
//! 4-Mode Selector, Interactive Safety Confirmation Card, Answer + Teach/Correct, Live Timeline,
//! and OpenSky Numbered Controls panel.

use drivesky_core::{CaptureScope, CompanionState, MicState, OperatingMode, TaskStatus, UiLanguage, VoiceMode};
use egui::{Color32, CornerRadius, ProgressBar, RichText, ScrollArea, Stroke, TextEdit, Ui, Vec2};

use crate::i18n::UiStrings;
use crate::state::AppController;
use crate::theme::{Palette, callout_frame, card_frame, mode_chip, rms_meter, six_clocks_bar, status_pill};

#[derive(Default)]
pub struct CommandBarViewState {
    pub prompt_input: String,
    pub teach_original: String,
    pub teach_corrected: String,
    pub show_teach_box: bool,
}

pub fn show(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut CommandBarViewState,
    t: &UiStrings,
    p: &Palette,
) {
    // 1. Header bar: Privacy Scope, Monitor Selector, Mic Indicator, Companion Badge, EN/বাংলা, Emergency Stop
    render_header_bar(ui, ctrl, t, p);
    ui.add_space(6.0);

    // 2. Emergency Stop HUD Banner & Elevated Window Warning
    if let Some((reason, _)) = ctrl.emergency_stop_banner.clone() {
        callout_frame(p.crimson_soft, p.crimson).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t.emergency_stop_banner).color(p.crimson).strong());
                ui.label(RichText::new(format!("({reason})")).color(p.text).size(12.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t.btn_dismiss).clicked() {
                        ctrl.emergency_stop_banner = None;
                    }
                });
            });
        });
        ui.add_space(6.0);
    }

    if let Some(win_title) = ctrl.elevated_warning.clone() {
        callout_frame(p.amber_soft, p.amber).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} {win_title}", t.elevated_warning_prefix))
                        .color(p.amber)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t.btn_dismiss).clicked() {
                        ctrl.elevated_warning = None;
                    }
                });
            });
        });
        ui.add_space(6.0);
    }

    // 3. Prompt Input + Voice Controls + 4-Mode Selector + Quick Command Chips
    card_frame(p).show(ui, |ui| {
        ui.horizontal(|ui| {
            let input_resp = ui.add_sized(
                Vec2::new((ui.available_width() - 96.0).max(200.0), 34.0),
                TextEdit::singleline(&mut view.prompt_input)
                    .hint_text(t.prompt_placeholder)
                    .margin(egui::Margin::symmetric(10, 7)),
            );

            let enter_pressed =
                input_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            let run_btn = egui::Button::new(RichText::new(t.run_btn).strong().color(Color32::WHITE))
                .fill(p.accent)
                .corner_radius(CornerRadius::same(8))
                .min_size(Vec2::new(82.0, 34.0));

            if (ui.add(run_btn).clicked() || enter_pressed) && !view.prompt_input.trim().is_empty() {
                let prompt = std::mem::take(&mut view.prompt_input);
                ctrl.submit_task(prompt, None);
            }
        });

        ui.add_space(8.0);

        // Voice Controls + 4-Mode Segmented Selector
        ui.horizontal_wrapped(|ui| {
            // PTT Toggle
            let ptt_label = if ctrl.ptt_recording { t.ptt_stop } else { t.ptt_start };
            let ptt_fill = if ctrl.ptt_recording { p.crimson } else { p.surface_alt };
            let ptt_fg = if ctrl.ptt_recording { Color32::WHITE } else { p.text };
            if ui
                .add(
                    egui::Button::new(RichText::new(ptt_label).color(ptt_fg).strong().size(12.5))
                        .fill(ptt_fill)
                        .stroke(Stroke::new(1.0_f32, if ctrl.ptt_recording { p.crimson } else { p.border }))
                        .corner_radius(CornerRadius::same(8)),
                )
                .clicked()
            {
                ctrl.toggle_ptt_recording();
            }

            // Continuous Voice Toggle
            let cont_on = ctrl.voice_mode == VoiceMode::Continuous;
            let cont_label = if cont_on {
                t.voice_continuous_on
            } else {
                t.voice_continuous_off
            };
            let cont_fill = if cont_on { p.emerald } else { p.surface_alt };
            let cont_fg = if cont_on { Color32::WHITE } else { p.text };
            if ui
                .add(
                    egui::Button::new(RichText::new(cont_label).color(cont_fg).strong().size(12.5))
                        .fill(cont_fill)
                        .stroke(Stroke::new(1.0_f32, if cont_on { p.emerald } else { p.border }))
                        .corner_radius(CornerRadius::same(8)),
                )
                .clicked()
            {
                ctrl.toggle_continuous_voice();
            }

            ui.separator();

            // 4-Mode Segmented Selector
            let current_mode = ctrl.config.general.default_mode;
            for (mode, color) in [
                (OperatingMode::DryRun, p.accent),
                (OperatingMode::Background, p.emerald),
                (OperatingMode::Drive, p.amber),
                (OperatingMode::Guide, p.violet),
            ] {
                if mode_chip(ui, t.mode_label(mode), current_mode == mode, color, p).clicked() {
                    ctrl.set_mode(mode);
                }
            }
        });

        ui.add_space(4.0);
        ui.label(
            RichText::new(t.mode_desc(ctrl.config.general.default_mode))
                .size(11.5)
                .color(p.muted),
        );

        ui.add_space(6.0);

        // Quick-command chips
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(t.quick_commands_label).size(11.5).color(p.muted));
            for (label, cmd) in [
                t.chip_show_numbers,
                t.chip_open_chrome,
                t.chip_diagnose_screen,
                t.chip_repeat_last,
                t.chip_scroll_down,
            ] {
                let chip = egui::Button::new(RichText::new(label).size(11.5).color(p.accent))
                    .fill(p.accent_soft)
                    .stroke(Stroke::new(1.0_f32, p.accent.linear_multiply(0.5)))
                    .corner_radius(CornerRadius::same(12));
                if ui.add(chip).clicked() {
                    ctrl.submit_task(cmd, None);
                }
            }
        });
    });

    ui.add_space(8.0);

    // 4. Interactive Safety Confirmation Card (hover pauses countdown + 500ms settle guard!)
    if ctrl.pending_confirm.is_some() {
        render_confirmation_card(ui, ctrl, t, p);
        ui.add_space(8.0);
    }

    // 5. Scrollable body: Answer Card + Teach/Correct, Live Step Timeline, Guide Numbered Controls
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if ctrl.last_answer.is_some() {
            render_answer_card(ui, ctrl, view, t, p);
            ui.add_space(8.0);
        }

        // Two-column layout when numbered controls are active, otherwise full-width timeline
        let has_controls = !ctrl.numbered_controls.is_empty() || !ctrl.annotations.is_empty();
        if has_controls {
            ui.columns(2, |cols| {
                render_live_timeline(&mut cols[0], ctrl, t, p);
                render_numbered_controls(&mut cols[1], ctrl, t, p);
            });
        } else {
            render_live_timeline(ui, ctrl, t, p);
        }
    });
}

fn render_header_bar(ui: &mut Ui, ctrl: &mut AppController, t: &UiStrings, p: &Palette) {
    card_frame(p).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            // Privacy Scope Selector Chip
            let (scope_text, scope_fg) = if ctrl.config.privacy.local_only_mode {
                (t.scope_local_only.to_string(), p.emerald)
            } else {
                match &ctrl.config.privacy.capture_scope {
                    CaptureScope::FullScreen { .. } => {
                        (t.scope_full_screen.to_string(), p.accent)
                    }
                    CaptureScope::PrivateApp { app_name, .. } => (
                        format!("{}: {app_name}", t.scope_private_app),
                        p.emerald,
                    ),
                }
            };

            egui::ComboBox::from_id_salt("privacy_scope_selector")
                .selected_text(RichText::new(scope_text).color(scope_fg).strong().size(12.0))
                .width(170.0)
                .show_ui(ui, |ui| {
                    let mut local_only = ctrl.config.privacy.local_only_mode;
                    if ui.checkbox(&mut local_only, t.scope_local_only).changed() {
                        ctrl.config.privacy.local_only_mode = local_only;
                        ctrl.save_config();
                    }
                    ui.separator();
                    let is_full = matches!(ctrl.config.privacy.capture_scope, CaptureScope::FullScreen { .. });
                    if ui.selectable_label(is_full, t.scope_full_screen).clicked() {
                        ctrl.set_capture_scope(CaptureScope::FullScreen { display_id: None });
                    }
                    let windows = ctrl.windows.clone();
                    for win in windows.iter().take(12) {
                        let label = format!("{}: {}", t.scope_private_app, win.friendly_name);
                        let selected = matches!(
                            &ctrl.config.privacy.capture_scope,
                            CaptureScope::PrivateApp { app_name, .. } if app_name == &win.friendly_name
                        );
                        if ui.selectable_label(selected, label).clicked() {
                            ctrl.set_capture_scope(CaptureScope::PrivateApp {
                                app_name: win.friendly_name.clone(),
                                pid: Some(win.pid),
                                start_time: Some(win.process_start_time),
                            });
                        }
                    }
                    if ui.button("Refresh Windows").clicked() {
                        ctrl.refresh_system_inventory();
                    }
                });

            // Monitor Selector
            let current_mon_label = if ctrl.config.general.follow_active_window_display {
                t.monitor_follow_active.to_string()
            } else if let CaptureScope::FullScreen { display_id: Some(id) } = ctrl.config.privacy.capture_scope {
                format!("Monitor #{id}")
            } else {
                t.monitor_follow_active.to_string()
            };

            egui::ComboBox::from_id_salt("monitor_selector")
                .selected_text(RichText::new(current_mon_label).size(12.0))
                .width(155.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            ctrl.config.general.follow_active_window_display,
                            t.monitor_follow_active,
                        )
                        .clicked()
                    {
                        ctrl.config.general.follow_active_window_display = true;
                        ctrl.set_capture_scope(CaptureScope::FullScreen { display_id: None });
                        ctrl.save_config();
                    }
                    let monitors = ctrl.monitors.clone();
                    for (idx, mon) in monitors.iter().enumerate() {
                        let lbl = format!(
                            "Monitor #{} ({}x{} @ {:.0}%)",
                            idx + 1,
                            mon.bounds.w,
                            mon.bounds.h,
                            mon.scale_factor * 100.0
                        );
                        let selected = !ctrl.config.general.follow_active_window_display
                            && matches!(
                                ctrl.config.privacy.capture_scope,
                                CaptureScope::FullScreen { display_id: Some(id) } if id == mon.id
                            );
                        if ui.selectable_label(selected, lbl).clicked() {
                            ctrl.config.general.follow_active_window_display = false;
                            ctrl.set_capture_scope(CaptureScope::FullScreen {
                                display_id: Some(mon.id),
                            });
                            ctrl.save_config();
                        }
                    }
                    if ui.button("Refresh Monitors").clicked() {
                        ctrl.refresh_system_inventory();
                    }
                });

            // Hardware-Truthful Mic State + RMS Meter
            match &ctrl.mic_state {
                MicState::Closed => {
                    status_pill(ui, t.mic_closed, p.surface_alt, p.muted);
                }
                MicState::Capturing {
                    rms_dbfs,
                    stalled: false,
                    ..
                } => {
                    status_pill(ui, t.mic_capturing, p.emerald_soft, p.emerald);
                    rms_meter(ui, *rms_dbfs, true, p);
                }
                MicState::Capturing { stalled: true, .. } => {
                    status_pill(ui, t.mic_stalled, p.amber_soft, p.amber);
                }
                MicState::Unavailable { .. } => {
                    status_pill(ui, t.mic_unavailable, p.surface_alt, p.amber);
                }
                MicState::Error { .. } => {
                    status_pill(ui, t.mic_error, p.crimson_soft, p.crimson);
                }
            }

            // Companion State Badge
            let (comp_label, comp_bg, comp_fg) = match ctrl.companion_state {
                CompanionState::Idle => ("Idle", p.surface_alt, p.muted),
                CompanionState::Listening => ("Listening", p.emerald_soft, p.emerald),
                CompanionState::Thinking => ("Thinking...", p.accent_soft, p.accent),
                CompanionState::Working => ("Working...", p.accent_soft, p.accent),
                CompanionState::WaitingConfirm => ("Confirm", p.amber_soft, p.amber),
                CompanionState::Paused => ("Paused", p.amber_soft, p.amber),
                CompanionState::Error => ("Error", p.crimson_soft, p.crimson),
                CompanionState::Done => ("Done", p.emerald_soft, p.emerald),
            };
            status_pill(ui, comp_label, comp_bg, comp_fg);

            // Right side: EN / বাংলা quick toggle + Crimson Emergency Stop
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let stop_btn = egui::Button::new(
                    RichText::new(t.emergency_stop_btn)
                        .color(Color32::WHITE)
                        .strong()
                        .size(12.0),
                )
                .fill(p.crimson)
                .stroke(Stroke::new(1.0_f32, p.crimson))
                .corner_radius(CornerRadius::same(8));
                if ui.add(stop_btn).clicked() {
                    ctrl.trigger_emergency_stop("Emergency Stop button pressed");
                }

                let lang_text = match ctrl.ui_language() {
                    UiLanguage::English => "EN / বাংলা",
                    UiLanguage::Bangla => "বাংলা / EN",
                };
                if ui.button(RichText::new(lang_text).strong().size(12.0)).clicked() {
                    ctrl.toggle_language();
                }
            });
        });
    });
}

fn render_confirmation_card(ui: &mut Ui, ctrl: &mut AppController, t: &UiStrings, p: &Palette) {
    let mut action: Option<bool> = None;

    let frame_resp = callout_frame(p.amber_soft, p.amber).show(ui, |ui| {
        if let Some(ref pending) = ctrl.pending_confirm {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t.confirm_title).color(p.amber).strong().size(14.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!(
                            "Risk {:.0}% | {:.1}s",
                            pending.request.risk_score * 100.0,
                            pending.remaining_secs
                        ))
                        .color(p.amber)
                        .strong()
                        .size(12.0),
                    );
                });
            });

            ui.add_space(4.0);
            ui.label(RichText::new(&pending.request.action_summary).strong().size(13.0));
            ui.label(RichText::new(&pending.request.reason).color(p.muted).size(12.0));

            ui.add_space(6.0);
            let frac = (pending.remaining_secs / pending.total_secs.max(0.1)).clamp(0.0, 1.0);
            ui.add(ProgressBar::new(frac).desired_height(6.0).fill(p.amber));

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let can_approve = pending.can_approve();
                let approve_btn = egui::Button::new(
                    RichText::new(if can_approve {
                        t.confirm_approve_now
                    } else {
                        t.confirm_settle_wait
                    })
                    .color(Color32::WHITE)
                    .strong(),
                )
                .fill(if can_approve { p.emerald } else { p.border })
                .corner_radius(CornerRadius::same(8));

                if ui.add_enabled(can_approve, approve_btn).clicked() {
                    action = Some(true);
                }

                let cancel_btn = egui::Button::new(
                    RichText::new(t.confirm_cancel).color(Color32::WHITE).strong(),
                )
                .fill(p.crimson)
                .corner_radius(CornerRadius::same(8));
                if ui.add(cancel_btn).clicked() {
                    action = Some(false);
                }

                if pending.hovered {
                    ui.label(RichText::new(t.confirm_hover_paused).size(11.5).color(p.amber));
                }
            });
        }
    });

    if let Some(ref mut pending) = ctrl.pending_confirm {
        pending.hovered = frame_resp.response.hovered();
    }
    if let Some(approved) = action {
        ctrl.resolve_pending_confirm(approved);
    }
}

fn render_answer_card(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut CommandBarViewState,
    t: &UiStrings,
    p: &Palette,
) {
    let Some(answer) = ctrl.last_answer.clone() else {
        return;
    };

    card_frame(p).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(t.answer_title).strong().color(p.accent).size(13.5));
            if answer.is_bangla {
                status_pill(ui, "বাংলা (bn-BD)", p.emerald_soft, p.emerald);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t.btn_dismiss).clicked() {
                    ctrl.last_answer = None;
                }
                if ctrl.tts_speaking {
                    if ui.button(t.btn_stop_speaking).clicked() {
                        ctrl.stop_tts();
                    }
                } else if ui.button(t.btn_speak).clicked() {
                    ctrl.speak_text(answer.text.clone());
                }
                if ui.button(t.btn_copy).clicked() {
                    ctrl.copy_to_clipboard(&answer.text);
                }
                let teach_lbl = if view.show_teach_box { "Hide Teach" } else { "Teach / Correct" };
                if ui.button(teach_lbl).clicked() {
                    view.show_teach_box = !view.show_teach_box;
                    if view.show_teach_box && view.teach_original.is_empty() {
                        if let Some(ref tr) = ctrl.last_transcript {
                            view.teach_original = tr.clone();
                        } else if let Some(ref task) = ctrl.active_task {
                            view.teach_original = task.request.clone();
                        }
                    }
                }
            });
        });

        ui.add_space(6.0);
        ui.label(RichText::new(&answer.text).size(13.5));

        if view.show_teach_box {
            ui.separator();
            ui.label(RichText::new(t.teach_header).size(11.5).color(p.muted));
            ui.horizontal(|ui| {
                ui.add_sized(
                    Vec2::new(190.0, 26.0),
                    TextEdit::singleline(&mut view.teach_original).hint_text(t.teach_original_hint),
                );
                ui.label("->");
                ui.add_sized(
                    Vec2::new(220.0, 26.0),
                    TextEdit::singleline(&mut view.teach_corrected).hint_text(t.teach_corrected_hint),
                );
                if ui.button(t.teach_save_btn).clicked()
                    && !view.teach_original.trim().is_empty()
                    && !view.teach_corrected.trim().is_empty()
                {
                    let orig = std::mem::take(&mut view.teach_original);
                    let corr = std::mem::take(&mut view.teach_corrected);
                    ctrl.submit_correction(&orig, &corr, None);
                    view.show_teach_box = false;
                }
            });
        }
    });
}

fn render_live_timeline(ui: &mut Ui, ctrl: &mut AppController, t: &UiStrings, p: &Palette) {
    card_frame(p).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(t.live_timeline_title).strong().size(13.5));
            if ctrl.task_running {
                ui.spinner();
            }
        });

        let Some(task) = ctrl.active_task.clone() else {
            ui.add_space(6.0);
            ui.label(RichText::new(t.history_empty).color(p.muted).size(12.0));
            return;
        };

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let (st_label, st_bg, st_fg) = task_status_badge(task.status, p);
            status_pill(ui, st_label, st_bg, st_fg);
            ui.label(RichText::new(&task.request).strong().size(13.0));
            ui.label(RichText::new(format!("({})", task.provider_used)).color(p.muted).size(11.5));
            if task.used_instant_command {
                status_pill(ui, "0-LLM Instant", p.emerald_soft, p.emerald);
            } else if task.used_cached_workflow {
                status_pill(ui, "Cached Workflow", p.violet.linear_multiply(0.25), p.violet);
            }
        });

        ui.add_space(6.0);
        six_clocks_bar(ui, &task.clocks, p);

        if let Some(ref err) = task.error {
            ui.add_space(4.0);
            ui.label(RichText::new(err).color(p.crimson).size(12.0));
        }

        if !task.steps.is_empty() {
            ui.add_space(6.0);
            for (idx, step) in task.steps.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    let dot_color = match step.status {
                        TaskStatus::Done => p.emerald,
                        TaskStatus::Failed => p.crimson,
                        TaskStatus::Stopped => p.amber,
                        _ => p.accent,
                    };
                    ui.colored_label(dot_color, format!("{}.", idx + 1));
                    ui.label(RichText::new(&step.summary).strong().size(12.0));
                    ui.label(
                        RichText::new(format!("[{}] {}ms", step.safety_verdict, step.duration_ms))
                            .color(p.muted)
                            .size(11.0),
                    );
                });
            }
        }
    });
}

fn render_numbered_controls(ui: &mut Ui, ctrl: &mut AppController, t: &UiStrings, p: &Palette) {
    card_frame(p).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(t.numbered_controls_title).strong().size(13.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t.clear_annotations_btn).clicked() {
                    ctrl.clear_annotations();
                }
            });
        });

        ui.add_space(6.0);
        let controls = ctrl.numbered_controls.clone();
        if controls.is_empty() {
            for ann in &ctrl.annotations {
                ui.horizontal(|ui| {
                    status_pill(ui, &ann.kind, p.accent_soft, p.accent);
                    ui.label(
                        RichText::new(ann.text.as_deref().unwrap_or("Annotation"))
                            .size(12.0),
                    );
                });
            }
        } else {
            for (idx, el) in controls.iter().enumerate() {
                let num = idx + 1;
                ui.horizontal(|ui| {
                    let btn = egui::Button::new(
                        RichText::new(format!("{}{num}", t.click_badge_prefix))
                            .color(Color32::WHITE)
                            .strong()
                            .size(11.5),
                    )
                    .fill(p.accent)
                    .corner_radius(CornerRadius::same(6));
                    if ui.add(btn).clicked() {
                        ctrl.submit_task(format!("click {num}"), None);
                    }
                    ui.label(RichText::new(el.display_name()).strong().size(12.0));
                    ui.label(RichText::new(format!("[{}]", el.role)).color(p.muted).size(11.0));
                });
            }
        }
    });
}

pub fn task_status_badge(status: TaskStatus, p: &Palette) -> (&'static str, Color32, Color32) {
    match status {
        TaskStatus::Queued => ("Queued", p.surface_alt, p.muted),
        TaskStatus::Active => ("Active", p.accent_soft, p.accent),
        TaskStatus::WaitingConfirmation => ("Confirm", p.amber_soft, p.amber),
        TaskStatus::NeedsUserInput => ("Needs Input", p.amber_soft, p.amber),
        TaskStatus::Done => ("Done", p.emerald_soft, p.emerald),
        TaskStatus::Stopped => ("Stopped", p.amber_soft, p.amber),
        TaskStatus::Failed => ("Failed", p.crimson_soft, p.crimson),
    }
}
