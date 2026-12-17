//! Live Performance & Efficiency Dashboard (CPU/RAM 1Hz sparklines, API/USD saved, Hit Rates, Benchmarks).

use egui::{Grid, RichText, ScrollArea, Ui};

use crate::i18n::UiStrings;
use crate::state::AppController;
use crate::theme::{Palette, card_frame, sparkline, status_pill};

pub fn show(ui: &mut Ui, ctrl: &mut AppController, t: &UiStrings, p: &Palette) {
    ui.horizontal(|ui| {
        ui.heading(RichText::new(t.dashboard_title).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let btn = egui::Button::new(RichText::new(t.btn_run_benchmarks).strong());
            if ui.add_enabled(!ctrl.busy_benchmarks, btn).clicked() {
                ctrl.run_provider_benchmarks();
            }
            if ctrl.busy_benchmarks {
                ui.spinner();
            }
        });
    });

    ui.add_space(8.0);

    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // Row 1: Live RAM & CPU Sparklines
        ui.columns(2, |cols| {
            card_frame(p).show(&mut cols[0], |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t.metric_ram).color(p.muted).size(12.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{:.1} MB", ctrl.ram_mb))
                                .strong()
                                .color(p.accent)
                                .size(20.0),
                        );
                    });
                });
                ui.add_space(4.0);
                sparkline(ui, &ctrl.ram_history, p.accent, "MB", p);
            });

            card_frame(p).show(&mut cols[1], |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t.metric_cpu).color(p.muted).size(12.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{:.1}%", ctrl.cpu_pct))
                                .strong()
                                .color(p.emerald)
                                .size(20.0),
                        );
                    });
                });
                ui.add_space(4.0);
                sparkline(ui, &ctrl.cpu_history, p.emerald, "%", p);
            });
        });

        ui.add_space(8.0);

        // Row 2: Efficiency KPI Cards
        let m = ctrl.engine.learning().metrics();
        let tasks = ctrl.store().list_tasks();
        let avg_latency_ms = if tasks.is_empty() {
            0.0
        } else {
            let total_ms: u64 = tasks.iter().map(|tk| tk.clocks.active_total_ms()).sum();
            (total_ms as f64) / (tasks.len() as f64)
        };

        ui.columns(4, |cols| {
            kpi_card(
                &mut cols[0],
                t.metric_api_saved,
                &format!("{}", m.total_api_calls_saved),
                &format!("{} total tasks", m.total_tasks),
                p.emerald,
                p,
            );
            kpi_card(
                &mut cols[1],
                t.metric_usd_saved,
                &format!("${:.3}", m.total_usd_saved),
                &format!("Spent: ${:.4}", m.total_usd_spent),
                p.accent,
                p,
            );
            kpi_card(
                &mut cols[2],
                t.metric_success_rate,
                &format!("{:.1}%", m.success_rate_pct()),
                &format!("{}: {:.1}%", t.metric_failure_rate, m.failure_rate_pct()),
                if m.success_rate_pct() >= 85.0 { p.emerald } else { p.amber },
                p,
            );
            kpi_card(
                &mut cols[3],
                t.metric_avg_latency,
                &format!("{avg_latency_ms:.0} ms"),
                &format!(
                    "{}: {:.0}% | {}: {:.0}%",
                    t.metric_instant_hit,
                    m.instant_hit_rate_pct(),
                    t.metric_workflow_hit,
                    m.cached_workflow_hit_rate_pct()
                ),
                p.violet,
                p,
            );
        });

        ui.add_space(10.0);

        // Row 3: Provider Stats (Observed History)
        if !m.provider_stats.is_empty() {
            card_frame(p).show(ui, |ui| {
                ui.label(RichText::new("Observed Provider Performance").strong().size(13.5));
                ui.add_space(6.0);
                Grid::new("observed_provider_stats_grid")
                    .striped(true)
                    .num_columns(5)
                    .spacing([18.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Provider").strong());
                        ui.label(RichText::new("Calls").strong());
                        ui.label(RichText::new("Success %").strong());
                        ui.label(RichText::new("Avg Latency").strong());
                        ui.label(RichText::new("Total Cost").strong());
                        ui.end_row();

                        let mut stats: Vec<_> = m.provider_stats.values().collect();
                        stats.sort_by_key(|a| std::cmp::Reverse(a.calls));
                        for st in stats {
                            ui.label(&st.provider);
                            ui.label(format!("{}", st.calls));
                            ui.label(format!("{:.1}%", st.success_rate_pct()));
                            ui.label(format!("{:.0} ms", st.avg_latency_ms()));
                            ui.label(format!("${:.4}", st.total_cost_usd));
                            ui.end_row();
                        }
                    });
            });
            ui.add_space(10.0);
        }

        // Row 4: Live Provider Benchmark Results
        card_frame(p).show(ui, |ui| {
            ui.label(RichText::new(t.dashboard_benchmarks_title).strong().size(13.5));
            ui.add_space(6.0);
            if ctrl.provider_benchmarks.is_empty() {
                ui.label(
                    RichText::new("Click 'Benchmark Providers' to test live latency, vision readiness, and cost tiers.")
                        .color(p.muted),
                );
            } else {
                Grid::new("dashboard_benchmarks_grid")
                    .striped(true)
                    .num_columns(6)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Provider").strong());
                        ui.label(RichText::new("Model").strong());
                        ui.label(RichText::new("Status").strong());
                        ui.label(RichText::new("Latency").strong());
                        ui.label(RichText::new("Cost Tier").strong());
                        ui.label(RichText::new("Detail").strong());
                        ui.end_row();

                        for b in &ctrl.provider_benchmarks {
                            ui.label(b.provider.vendor_name());
                            ui.label(&b.model);
                            if b.reachable {
                                status_pill(ui, "OK", p.emerald_soft, p.emerald);
                            } else {
                                status_pill(ui, "UNREACHABLE", p.crimson_soft, p.crimson);
                            }
                            ui.label(format!("{} ms", b.latency_ms));
                            ui.label(&b.cost_tier);
                            ui.label(RichText::new(&b.message).size(11.5).color(p.muted));
                            ui.end_row();
                        }
                    });
            }
        });
    });
}

fn kpi_card(
    ui: &mut Ui,
    title: &str,
    value: &str,
    subtitle: &str,
    accent: egui::Color32,
    p: &Palette,
) {
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new(title).size(11.5).color(p.muted));
        ui.add_space(2.0);
        ui.label(RichText::new(value).strong().size(22.0).color(accent));
        ui.add_space(2.0);
        ui.label(RichText::new(subtitle).size(11.0).color(p.muted));
    });
}
