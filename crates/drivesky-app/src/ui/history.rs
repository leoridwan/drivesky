//! Searchable Split-View Task History & Activity Logs Viewer with Six-Clock breakdown.

use drivesky_core::{ActivityLevel, OperatingMode, TaskRecord};
use egui::{RichText, ScrollArea, TextEdit, Ui, Vec2};
use uuid::Uuid;

use crate::i18n::UiStrings;
use crate::state::AppController;
use crate::theme::{Palette, card_frame, six_clocks_bar, status_pill};
use crate::ui::command_bar::task_status_badge;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistorySubTab {
    #[default]
    Tasks,
    Logs,
}

#[derive(Default)]
pub struct HistoryViewState {
    pub search_query: String,
    pub selected_task_id: Option<Uuid>,
    pub sub_tab: HistorySubTab,
}

pub fn show(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut HistoryViewState,
    t: &UiStrings,
    p: &Palette,
) {
    ui.horizontal(|ui| {
        ui.heading(RichText::new(t.history_title).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(t.history_clear).clicked() {
                match ctrl.store().clear_history() {
                    Ok(()) => {
                        view.selected_task_id = None;
                        ctrl.push_toast("Task history cleared.", false);
                    }
                    Err(e) => ctrl.push_toast(format!("Failed to clear history: {e}"), true),
                }
            }
            ui.selectable_value(&mut view.sub_tab, HistorySubTab::Logs, t.history_tab_logs);
            ui.selectable_value(&mut view.sub_tab, HistorySubTab::Tasks, t.history_tab_tasks);
        });
    });

    ui.add_space(6.0);

    ui.add_sized(
        Vec2::new(ui.available_width(), 28.0),
        TextEdit::singleline(&mut view.search_query).hint_text(t.history_search_hint),
    );
    ui.add_space(8.0);

    match view.sub_tab {
        HistorySubTab::Tasks => render_tasks_split_view(ui, ctrl, view, t, p),
        HistorySubTab::Logs => render_activity_logs(ui, ctrl, view, p),
    }
}

fn render_tasks_split_view(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut HistoryViewState,
    t: &UiStrings,
    p: &Palette,
) {
    let query = view.search_query.trim().to_ascii_lowercase();
    let tasks: Vec<TaskRecord> = ctrl
        .store()
        .list_tasks()
        .into_iter()
        .filter(|rec| {
            query.is_empty()
                || rec.request.to_ascii_lowercase().contains(&query)
                || rec.title.to_ascii_lowercase().contains(&query)
                || rec.provider_used.to_ascii_lowercase().contains(&query)
        })
        .collect();

    if tasks.is_empty() {
        card_frame(p).show(ui, |ui| {
            ui.label(RichText::new(t.history_empty).color(p.muted));
        });
        return;
    }

    if view.selected_task_id.is_none()
        || !tasks.iter().any(|tk| Some(tk.id) == view.selected_task_id)
    {
        view.selected_task_id = tasks.first().map(|tk| tk.id);
    }

    let selected = tasks
        .iter()
        .find(|tk| Some(tk.id) == view.selected_task_id)
        .cloned();

    ui.columns(2, |cols| {
        // Left: Task List
        card_frame(p).show(&mut cols[0], |ui| {
            ScrollArea::vertical()
                .id_salt("history_task_list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for rec in &tasks {
                        let is_selected = Some(rec.id) == view.selected_task_id;
                        let (st_lbl, st_bg, st_fg) = task_status_badge(rec.status, p);
                        let resp = ui.selectable_label(
                            is_selected,
                            RichText::new(format!(
                                "{}  •  {}ms",
                                rec.title,
                                rec.clocks.active_total_ms()
                            ))
                            .strong(),
                        );
                        if resp.clicked() {
                            view.selected_task_id = Some(rec.id);
                        }
                        ui.horizontal(|ui| {
                            status_pill(ui, st_lbl, st_bg, st_fg);
                            status_pill(ui, rec.mode.label(), p.surface_alt, p.muted);
                            ui.label(
                                RichText::new(format!(
                                    "{} • {}",
                                    rec.provider_used,
                                    rec.created_at.format("%H:%M:%S")
                                ))
                                .size(11.0)
                                .color(p.muted),
                            );
                        });
                        ui.separator();
                    }
                });
        });

        // Right: Selected Task Detail + Six-Clock Bar + Actions
        card_frame(p).show(&mut cols[1], |ui| {
            let Some(rec) = selected else {
                return;
            };
            ScrollArea::vertical()
                .id_salt("history_task_detail")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let (st_lbl, st_bg, st_fg) = task_status_badge(rec.status, p);
                    ui.horizontal_wrapped(|ui| {
                        status_pill(ui, st_lbl, st_bg, st_fg);
                        status_pill(ui, rec.mode.label(), p.accent_soft, p.accent);
                        if rec.used_instant_command {
                            status_pill(ui, "0-LLM Instant", p.emerald_soft, p.emerald);
                        }
                        if rec.used_cached_workflow {
                            status_pill(ui, "Cached Workflow", p.violet.linear_multiply(0.25), p.violet);
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(&rec.request).strong().size(14.0));
                    ui.label(
                        RichText::new(format!(
                            "UUID: {}  |  Provider: {}",
                            rec.id, rec.provider_used
                        ))
                        .size(11.0)
                        .color(p.muted),
                    );

                    ui.add_space(8.0);
                    ui.label(RichText::new(t.six_clocks_title).strong().size(12.5));
                    six_clocks_bar(ui, &rec.clocks, p);

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Tokens In: {}  |  Out: {}  |  Est Cost: ${:.5}",
                                rec.tokens_in, rec.tokens_out, rec.estimated_cost_usd
                            ))
                            .size(12.0)
                            .color(p.muted),
                        );
                    });

                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(t.history_replay_dry_run).clicked() {
                            ctrl.submit_task(rec.request.clone(), Some(OperatingMode::DryRun));
                        }
                        if ui.button(t.history_save_workflow).clicked() {
                            ctrl.save_workflow_from_task(&rec);
                        }
                        if ui.button(t.history_copy_log).clicked() {
                            if let Ok(json) = serde_json::to_string_pretty(&rec) {
                                ctrl.copy_to_clipboard(&json);
                            }
                        }
                    });

                    if let Some(ref ans) = rec.answer_text {
                        ui.separator();
                        ui.label(RichText::new("Answer:").strong().size(12.0));
                        ui.label(ans);
                    }
                    if let Some(ref err) = rec.error {
                        ui.separator();
                        ui.label(RichText::new(format!("Error: {err}")).color(p.crimson));
                    }

                    if !rec.steps.is_empty() {
                        ui.separator();
                        ui.label(RichText::new("Executed Steps:").strong().size(12.0));
                        for (idx, step) in rec.steps.iter().enumerate() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(format!("{}. {}", idx + 1, step.summary)).strong());
                                ui.label(
                                    RichText::new(format!(
                                        "`{}` [{} • {}ms]",
                                        step.command_line, step.safety_verdict, step.duration_ms
                                    ))
                                    .size(11.5)
                                    .color(p.muted),
                                );
                            });
                        }
                    }
                });
        });
    });
}

fn render_activity_logs(
    ui: &mut Ui,
    ctrl: &AppController,
    view: &HistoryViewState,
    p: &Palette,
) {
    let query = view.search_query.trim().to_ascii_lowercase();
    let logs = ctrl.store().list_logs();

    card_frame(p).show(ui, |ui| {
        ScrollArea::vertical()
            .id_salt("activity_logs_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut shown = 0usize;
                for entry in logs {
                    if !query.is_empty()
                        && !entry.summary.to_ascii_lowercase().contains(&query)
                        && !entry
                            .detail
                            .as_deref()
                            .unwrap_or("")
                            .to_ascii_lowercase()
                            .contains(&query)
                    {
                        continue;
                    }
                    shown += 1;
                    let (lvl_lbl, lvl_bg, lvl_fg) = match entry.level {
                        ActivityLevel::Info => ("INFO", p.accent_soft, p.accent),
                        ActivityLevel::Warn => ("WARN", p.amber_soft, p.amber),
                        ActivityLevel::Error => ("ERROR", p.crimson_soft, p.crimson),
                        ActivityLevel::Security => ("SECURITY", p.crimson_soft, p.crimson),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(entry.timestamp.format("%H:%M:%S").to_string())
                                .size(11.0)
                                .color(p.muted),
                        );
                        status_pill(ui, lvl_lbl, lvl_bg, lvl_fg);
                        status_pill(ui, &format!("{:?}", entry.category), p.surface_alt, p.muted);
                        ui.label(RichText::new(&entry.summary).size(12.5));
                    });
                    if let Some(ref detail) = entry.detail {
                        ui.label(RichText::new(detail).size(11.5).color(p.muted));
                    }
                    ui.separator();
                }
                if shown == 0 {
                    ui.label(RichText::new("No activity logs match your filter.").color(p.muted));
                }
            });
    });
}
