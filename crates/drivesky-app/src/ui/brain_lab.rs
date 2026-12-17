//! Brain Lab: Self-Improvement Learning Engine, Brain Dev Agent, and User-Permission-Gated Self-Dev Pipeline.

use std::collections::HashSet;

use drivesky_brain::SelfDevStatus;
use egui::{Color32, CornerRadius, Grid, ProgressBar, RichText, ScrollArea, TextEdit, Ui, Vec2};
use uuid::Uuid;

use crate::i18n::UiStrings;
use crate::state::AppController;
use crate::theme::{Palette, callout_frame, card_frame, status_pill};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrainSubTab {
    #[default]
    Learning,
    DevAgent,
    SelfDev,
}

#[derive(Default)]
pub struct BrainLabViewState {
    pub sub_tab: BrainSubTab,
    pub pref_key: String,
    pub pref_val: String,
    pub asr_from: String,
    pub asr_to: String,
    pub wf_name: String,
    pub wf_step: String,
    pub confirm_delete_all: bool,
    pub explicit_approve_checks: HashSet<Uuid>,
}

pub fn show(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut BrainLabViewState,
    t: &UiStrings,
    p: &Palette,
) {
    ui.heading(RichText::new(t.brain_lab_title).strong());
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        ui.selectable_value(&mut view.sub_tab, BrainSubTab::Learning, t.brain_tab_learning);
        ui.selectable_value(&mut view.sub_tab, BrainSubTab::DevAgent, t.brain_tab_dev_agent);
        ui.selectable_value(&mut view.sub_tab, BrainSubTab::SelfDev, t.brain_tab_self_dev);
    });
    ui.separator();

    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match view.sub_tab {
        BrainSubTab::Learning => render_learning_tab(ui, ctrl, view, t, p),
        BrainSubTab::DevAgent => render_dev_agent_tab(ui, ctrl, t, p),
        BrainSubTab::SelfDev => render_self_dev_tab(ui, ctrl, view, t, p),
    });
}

fn render_learning_tab(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut BrainLabViewState,
    t: &UiStrings,
    p: &Palette,
) {
    let snap = ctrl.engine.learning().inspect_all();
    let memory = ctrl.store().get_memory();

    // Controls bar: Pause/Resume + Inspect status + Delete All Learning Data
    card_frame(p).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if snap.paused {
                status_pill(ui, "Learning Paused", p.amber_soft, p.amber);
                if ui.button(t.learning_resume_btn).clicked() {
                    let _ = ctrl.engine.learning().set_paused(false);
                    ctrl.config.learning.paused = false;
                    ctrl.save_config();
                }
            } else {
                status_pill(ui, "Learning Active (100% Local)", p.emerald_soft, p.emerald);
                if ui.button(t.learning_pause_btn).clicked() {
                    let _ = ctrl.engine.learning().set_paused(true);
                    ctrl.config.learning.paused = true;
                    ctrl.save_config();
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if view.confirm_delete_all {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Confirm Delete All").color(Color32::WHITE).strong())
                                .fill(p.crimson),
                        )
                        .clicked()
                    {
                        let _ = ctrl.engine.learning().delete_all_learning_data();
                        let _ = ctrl.store().clear_memory();
                        ctrl.bangla_normalizer = drivesky_voice::BanglaNormalizer::new();
                        let _ = ctrl
                            .bangla_normalizer
                            .save_user_rules(&ctrl.data_dir.join("bangla_asr_rules.json"));
                        view.confirm_delete_all = false;
                        ctrl.push_toast("All local learning data & memory deleted.", false);
                    }
                    if ui.button("Cancel").clicked() {
                        view.confirm_delete_all = false;
                    }
                } else if ui.button(t.learning_delete_all).clicked() {
                    view.confirm_delete_all = true;
                }
            });
        });
    });

    ui.add_space(8.0);

    // 1. Approved User Preferences Editor
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new(t.learning_prefs_title).strong().size(13.5));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(160.0, 26.0),
                TextEdit::singleline(&mut view.pref_key).hint_text("Preference key (e.g. editor)"),
            );
            ui.add_sized(
                Vec2::new(220.0, 26.0),
                TextEdit::singleline(&mut view.pref_val).hint_text("Value (e.g. VS Code)"),
            );
            if ui.button("Save Preference").clicked()
                && !view.pref_key.trim().is_empty()
                && !view.pref_val.trim().is_empty()
            {
                let k = std::mem::take(&mut view.pref_key);
                let v = std::mem::take(&mut view.pref_val);
                if let Err(e) = ctrl.store().set_preference(k.trim(), v.trim()) {
                    ctrl.push_toast(format!("Save preference failed: {e}"), true);
                } else {
                    ctrl.push_toast("Saved preference locally.", false);
                }
            }
        });
        if !memory.approved_preferences.is_empty() {
            ui.add_space(6.0);
            for (k, v) in &memory.approved_preferences {
                ui.horizontal(|ui| {
                    status_pill(ui, k, p.accent_soft, p.accent);
                    ui.label(v);
                });
            }
        }
    });

    ui.add_space(8.0);

    // 2. Bangla / Banglish ASR Vocabulary Corrections (add & remove)
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new(t.learning_asr_title).strong().size(13.5));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(180.0, 26.0),
                TextEdit::singleline(&mut view.asr_from).hint_text("Heard (e.g. ভিএসকোড)"),
            );
            ui.label("->");
            ui.add_sized(
                Vec2::new(180.0, 26.0),
                TextEdit::singleline(&mut view.asr_to).hint_text("Correct (e.g. VS Code)"),
            );
            if ui.button("Add Rule").clicked()
                && !view.asr_from.trim().is_empty()
                && !view.asr_to.trim().is_empty()
            {
                let from = std::mem::take(&mut view.asr_from);
                let to = std::mem::take(&mut view.asr_to);
                ctrl.submit_correction(&from, &to, None);
            }
        });

        ui.add_space(6.0);
        let rules: Vec<_> = ctrl.bangla_normalizer.user_rules().to_vec();
        if rules.is_empty() {
            ui.label(
                RichText::new("No custom Bangla/Banglish rules yet. Add one above or via 'Teach / Correct' on answers.")
                    .color(p.muted)
                    .size(12.0),
            );
        } else {
            for rule in rules {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&rule.from).strong());
                    ui.label("->");
                    ui.label(RichText::new(&rule.to).color(p.emerald).strong());
                    if ui.small_button("Remove").clicked() {
                        ctrl.remove_asr_rule(&rule.from);
                    }
                });
            }
        }
    });

    ui.add_space(8.0);

    // 3. Saved Zero-LLM Local Workflows (1-click Run / Delete + quick add)
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new(t.learning_workflows_title).strong().size(13.5));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(160.0, 26.0),
                TextEdit::singleline(&mut view.wf_name).hint_text("Workflow name"),
            );
            ui.add_sized(
                Vec2::new(240.0, 26.0),
                TextEdit::singleline(&mut view.wf_step).hint_text("Safe DSL step (e.g. open notepad)"),
            );
            if ui.button("Save Workflow").clicked()
                && !view.wf_name.trim().is_empty()
                && !view.wf_step.trim().is_empty()
            {
                let name = std::mem::take(&mut view.wf_name);
                let step = std::mem::take(&mut view.wf_step);
                match ctrl.engine.learning().save_workflow(
                    &name,
                    vec![name.clone(), format!("run workflow {name}")],
                    vec![step],
                    None,
                ) {
                    Ok(_) => ctrl.push_toast(format!("Saved workflow '{name}'."), false),
                    Err(e) => ctrl.push_toast(format!("Workflow save failed: {e}"), true),
                }
            }
        });

        ui.add_space(6.0);
        let active_wfs: Vec<_> = snap
            .workflows
            .iter()
            .filter(|w| !w.steps.is_empty())
            .cloned()
            .collect();
        if active_wfs.is_empty() {
            ui.label(RichText::new("No active local workflows saved yet.").color(p.muted).size(12.0));
        } else {
            for wf in active_wfs {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&wf.name).strong());
                    ui.label(
                        RichText::new(format!("({} steps, {}x)", wf.steps.len(), wf.success_count))
                            .color(p.muted)
                            .size(11.5),
                    );
                    if ui.small_button("Run").clicked() {
                        ctrl.submit_task(format!("run workflow {}", wf.name), None);
                    }
                    if ui.small_button("Delete").clicked() {
                        ctrl.delete_workflow(&wf.name);
                    }
                });
            }
        }
    });

    ui.add_space(8.0);

    // 4. Mistake Avoidance Patterns & Auto-Suggested Features
    ui.columns(2, |cols| {
        card_frame(p).show(&mut cols[0], |ui| {
            ui.label(RichText::new(t.learning_mistakes_title).strong().size(13.0));
            ui.add_space(4.0);
            if snap.mistakes.is_empty() {
                ui.label(RichText::new("No repeated mistake patterns recorded.").color(p.muted).size(12.0));
            } else {
                for m in snap.mistakes.iter().take(8) {
                    ui.label(
                        RichText::new(format!("[{} • {}x] {}", m.app_or_scope, m.occurrences, m.avoidance_hint))
                            .size(12.0),
                    );
                    ui.separator();
                }
            }
        });

        card_frame(p).show(&mut cols[1], |ui| {
            ui.label(RichText::new(t.learning_suggestions_title).strong().size(13.0));
            ui.add_space(4.0);
            let active: Vec<_> = snap.suggestions.iter().filter(|s| !s.dismissed).collect();
            if active.is_empty() {
                ui.label(
                    RichText::new("Repeat any task 3+ times and DriveSky will suggest a zero-LLM shortcut here.")
                        .color(p.muted)
                        .size(12.0),
                );
            } else {
                for s in active {
                    ui.label(RichText::new(&s.title).strong().size(12.5));
                    ui.label(RichText::new(&s.description).color(p.muted).size(11.5));
                    ui.separator();
                }
            }
        });
    });
}

fn render_dev_agent_tab(ui: &mut Ui, ctrl: &mut AppController, t: &UiStrings, p: &Palette) {
    card_frame(p).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.button(RichText::new(t.brain_eval_btn).strong()).clicked() {
                ctrl.run_intelligence_eval();
            }
            if ui
                .add_enabled(!ctrl.busy_benchmarks, egui::Button::new(RichText::new(t.btn_run_benchmarks).strong()))
                .clicked()
            {
                ctrl.run_provider_benchmarks();
            }
            if ctrl.busy_benchmarks {
                ui.spinner();
            }
        });
    });

    ui.add_space(8.0);

    if let Some(report) = ctrl.intelligence_report.clone() {
        card_frame(p).show(ui, |ui| {
            ui.label(RichText::new(&report.summary).strong().size(13.0));
            ui.add_space(8.0);
            ui.columns(2, |cols| {
                cols[0].label(RichText::new(format!("IQ & Optimization Score: {}/100", report.iq_score)).strong());
                cols[0].add(
                    ProgressBar::new((report.iq_score as f32) / 100.0)
                        .desired_height(10.0)
                        .fill(p.accent),
                );
                cols[1].label(
                    RichText::new(format!("Reliability & Safety Score: {}/100", report.reliability_score)).strong(),
                );
                cols[1].add(
                    ProgressBar::new((report.reliability_score as f32) / 100.0)
                        .desired_height(10.0)
                        .fill(p.emerald),
                );
            });

            if !report.weaknesses.is_empty() {
                ui.separator();
                ui.label(RichText::new("Detected Weaknesses").strong().size(13.0));
                for w in &report.weaknesses {
                    ui.horizontal_wrapped(|ui| {
                        let color = if w.severity == "high" { p.crimson } else { p.amber };
                        status_pill(ui, &w.severity.to_uppercase(), color.linear_multiply(0.25), color);
                        ui.label(format!("[{}] {}", w.affected_scope, w.description));
                    });
                }
            }

            ui.separator();
            ui.label(RichText::new("Ranked Improvement Proposals").strong().size(13.0));
            let mut sandbox_to_test: Option<usize> = None;
            for (idx, prop) in report.proposals.iter().enumerate() {
                ui.add_space(4.0);
                callout_frame(p.surface_alt, p.border).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&prop.title).strong());
                        status_pill(
                            ui,
                            &format!("Impact {:.1}/10", prop.estimated_impact_score),
                            p.accent_soft,
                            p.accent,
                        );
                        if prop.sandbox_verified {
                            status_pill(ui, "Sandbox Verified", p.emerald_soft, p.emerald);
                        }
                    });
                    ui.label(RichText::new(&prop.rationale).size(12.0).color(p.muted));
                    if let Some(ref notes) = prop.sandbox_notes {
                        ui.label(RichText::new(notes).size(11.5).color(p.emerald));
                    }
                    if ui.button(t.brain_sandbox_btn).clicked() {
                        sandbox_to_test = Some(idx);
                    }
                });
            }
            if let Some(idx) = sandbox_to_test {
                ctrl.test_proposal_sandbox(idx);
            }
        });
    } else {
        card_frame(p).show(ui, |ui| {
            ui.label(
                RichText::new("Click 'Evaluate Intelligence' to inspect task history, detect weaknesses, and run offline sandbox checks.")
                    .color(p.muted),
            );
        });
    }

    if !ctrl.provider_benchmarks.is_empty() {
        ui.add_space(8.0);
        card_frame(p).show(ui, |ui| {
            ui.label(RichText::new(t.dashboard_benchmarks_title).strong().size(13.5));
            ui.add_space(6.0);
            Grid::new("brain_dev_benchmarks_grid")
                .striped(true)
                .num_columns(5)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Provider").strong());
                    ui.label(RichText::new("Model").strong());
                    ui.label(RichText::new("Status").strong());
                    ui.label(RichText::new("Latency").strong());
                    ui.label(RichText::new("Detail").strong());
                    ui.end_row();
                    for b in &ctrl.provider_benchmarks {
                        ui.label(b.provider.vendor_name());
                        ui.label(&b.model);
                        if b.reachable {
                            status_pill(ui, "OK", p.emerald_soft, p.emerald);
                        } else {
                            status_pill(ui, "OFFLINE", p.crimson_soft, p.crimson);
                        }
                        ui.label(format!("{} ms", b.latency_ms));
                        ui.label(RichText::new(&b.message).size(11.5).color(p.muted));
                        ui.end_row();
                    }
                });
        });
    }
}

fn render_self_dev_tab(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut BrainLabViewState,
    t: &UiStrings,
    p: &Palette,
) {
    callout_frame(p.emerald_soft, p.emerald).show(ui, |ui| {
        ui.label(
            RichText::new(
                "Safety Invariant: DriveSky NEVER modifies production code or applies patches automatically. Every proposal requires isolated branch verification and your explicit permission checkbox.",
            )
            .color(p.emerald)
            .strong()
            .size(12.0),
        );
    });

    ui.add_space(8.0);

    ui.horizontal(|ui| {
        if ui.button(RichText::new(t.self_dev_scan_btn).strong()).clicked() {
            ctrl.scan_self_dev_bugs();
        }
        if ctrl.busy_self_dev {
            ui.spinner();
            ui.label(RichText::new("Running isolated branch / cargo verification...").color(p.muted));
        }
    });

    ui.add_space(8.0);

    let proposals = ctrl.self_dev_proposals();
    if proposals.is_empty() {
        card_frame(p).show(ui, |ui| {
            ui.label(
                RichText::new("No self-development proposals yet. Click 'Scan Bugs & Generate Proposals' to inspect logs and task history.")
                    .color(p.muted),
            );
        });
    } else {
        for prop in proposals {
            card_frame(p).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&prop.title).strong().size(13.5));
                    let (st_text, st_color) = match prop.status {
                        SelfDevStatus::Proposed => ("Proposed", p.accent),
                        SelfDevStatus::BranchCreated => ("Branch Created", p.accent),
                        SelfDevStatus::TestsPassed => ("Tests Passed", p.emerald),
                        SelfDevStatus::Reviewed => ("Reviewed", p.emerald),
                        SelfDevStatus::ApprovedByUser => ("Approved", p.emerald),
                        SelfDevStatus::Applied => ("Applied", p.emerald),
                        SelfDevStatus::RolledBack => ("Rolled Back", p.amber),
                        SelfDevStatus::Rejected => ("Rejected", p.crimson),
                    };
                    status_pill(ui, st_text, st_color.linear_multiply(0.25), st_color);
                    status_pill(ui, &prop.branch_name, p.surface_alt, p.muted);
                });

                ui.label(RichText::new(&prop.suggested_change).size(12.0));
                if !prop.target_files.is_empty() {
                    ui.label(
                        RichText::new(format!("Target files: {}", prop.target_files.join(", ")))
                            .size(11.5)
                            .color(p.muted),
                    );
                }
                if let Some(ref sec) = prop.security_review_report {
                    ui.label(RichText::new(format!("Verification: {sec}")).size(11.5).color(p.accent));
                }
                if let Some(ref perf) = prop.perf_comparison {
                    let col = if perf.regression_detected { p.crimson } else { p.emerald };
                    ui.label(RichText::new(format!("Performance: {}", perf.summary)).size(11.5).color(col));
                }

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!ctrl.busy_self_dev, egui::Button::new(t.self_dev_branch_btn))
                        .clicked()
                    {
                        ctrl.create_self_dev_branch(prop.id);
                    }
                    if ui
                        .add_enabled(!ctrl.busy_self_dev, egui::Button::new(t.self_dev_verify_btn))
                        .clicked()
                    {
                        ctrl.verify_self_dev_proposal(prop.id);
                    }
                    if ui.button(t.self_dev_perf_btn).clicked() {
                        ctrl.compare_self_dev_perf(prop.id);
                    }
                    if ui.button(t.self_dev_reject_btn).clicked() {
                        ctrl.reject_self_dev_proposal(prop.id);
                    }
                });

                ui.add_space(4.0);
                let mut checked = view.explicit_approve_checks.contains(&prop.id);
                ui.horizontal_wrapped(|ui| {
                    if ui.checkbox(&mut checked, t.self_dev_approve_confirm_check).changed() {
                        if checked {
                            view.explicit_approve_checks.insert(prop.id);
                        } else {
                            view.explicit_approve_checks.remove(&prop.id);
                        }
                    }
                    let approve_btn = egui::Button::new(
                        RichText::new(t.self_dev_approve_btn).color(Color32::WHITE).strong(),
                    )
                    .fill(if checked { p.emerald } else { p.border })
                    .corner_radius(CornerRadius::same(8));
                    if ui.add_enabled(checked, approve_btn).clicked() {
                        ctrl.approve_self_dev_proposal(prop.id, true);
                        view.explicit_approve_checks.remove(&prop.id);
                    }
                });
            });
            ui.add_space(8.0);
        }
    }

    // Version History & Safe Rollback
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new(t.self_dev_versions_title).strong().size(13.5));
        ui.add_space(6.0);
        let versions = ctrl.self_dev_versions();
        if versions.is_empty() {
            ui.label(RichText::new("No approved versions recorded yet.").color(p.muted).size(12.0));
        } else {
            for ver in versions {
                ui.horizontal_wrapped(|ui| {
                    status_pill(
                        ui,
                        &ver.commit_hash,
                        if ver.rolled_back { p.amber_soft } else { p.emerald_soft },
                        if ver.rolled_back { p.amber } else { p.emerald },
                    );
                    ui.label(RichText::new(&ver.notes).size(12.0));
                    ui.label(
                        RichText::new(ver.applied_at.format("%Y-%m-%d %H:%M").to_string())
                            .size(11.0)
                            .color(p.muted),
                    );
                    if !ver.rolled_back && ui.small_button(t.self_dev_rollback_btn).clicked() {
                        ctrl.rollback_self_dev(&ver.commit_hash);
                    }
                });
                ui.separator();
            }
        }
    });
}
