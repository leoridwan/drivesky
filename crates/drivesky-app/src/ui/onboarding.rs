//! 4-Step Onboarding & Explicit Privacy Consent Gate (`Language & Model -> Privacy -> Voice & Bangla -> Practice Dry-Run`).

use drivesky_core::{OperatingMode, ProviderKind, UiLanguage};
use drivesky_providers::default_model_for_provider;
use egui::{Color32, CornerRadius, RichText, Ui, Vec2};

use crate::i18n::UiStrings;
use crate::state::AppController;
use crate::theme::{Palette, callout_frame, card_frame, status_pill};

#[derive(Default)]
pub struct OnboardingViewState {
    pub step: u8, // 0..=3
    pub consent_checked: bool,
    pub practiced_dry_run: bool,
}

pub fn show(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut OnboardingViewState,
    t: &UiStrings,
    p: &Palette,
) {
    ui.vertical_centered(|ui| {
        ui.add_space(14.0);
        ui.heading(RichText::new(t.onboarding_title).strong().size(24.0).color(p.accent));
        ui.add_space(6.0);

        // Step progress indicator
        ui.horizontal_wrapped(|ui| {
            for (idx, lbl) in [
                (0u8, t.onboarding_step1),
                (1u8, t.onboarding_step2),
                (2u8, t.onboarding_step3),
                (3u8, t.onboarding_step4),
            ] {
                let (bg, fg) = if view.step == idx {
                    (p.accent, Color32::WHITE)
                } else if view.step > idx {
                    (p.emerald_soft, p.emerald)
                } else {
                    (p.surface_alt, p.muted)
                };
                status_pill(ui, lbl, bg, fg);
            }
        });
    });

    ui.add_space(12.0);

    card_frame(p).show(ui, |ui| {
        match view.step {
            0 => render_step_language_and_model(ui, ctrl, t, p),
            1 => render_step_privacy_consent(ui, ctrl, view, t, p),
            2 => render_step_voice_bangla(ui, ctrl, p),
            _ => render_step_practice_dry_run(ui, ctrl, view, t, p),
        }

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            if view.step > 0 && ui.button(t.onboarding_back).clicked() {
                view.step -= 1;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if view.step < 3 {
                    let can_next = view.step != 1 || view.consent_checked;
                    let next_btn = egui::Button::new(
                        RichText::new(t.onboarding_next).color(Color32::WHITE).strong(),
                    )
                    .fill(if can_next { p.accent } else { p.border })
                    .corner_radius(CornerRadius::same(8))
                    .min_size(Vec2::new(96.0, 32.0));
                    if ui.add_enabled(can_next, next_btn).clicked() {
                        if view.step == 1 {
                            let vendor = ctrl.config.models.planner_provider.vendor_name().to_string();
                            if !ctrl.config.general.disclosure_accepted_vendors.contains(&vendor) {
                                ctrl.config.general.disclosure_accepted_vendors.push(vendor);
                            }
                            ctrl.save_config();
                        }
                        view.step += 1;
                    }
                } else {
                    let finish_btn = egui::Button::new(
                        RichText::new(t.onboarding_finish).color(Color32::WHITE).strong(),
                    )
                    .fill(if view.consent_checked { p.emerald } else { p.border })
                    .corner_radius(CornerRadius::same(8))
                    .min_size(Vec2::new(160.0, 34.0));
                    if ui.add_enabled(view.consent_checked, finish_btn).clicked() {
                        ctrl.config.general.onboarding_completed = true;
                        ctrl.save_config();
                    }
                }
            });
        });
    });
}

fn render_step_language_and_model(
    ui: &mut Ui,
    ctrl: &mut AppController,
    t: &UiStrings,
    p: &Palette,
) {
    ui.label(RichText::new(t.onboarding_step1).strong().size(16.0));
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        ui.label("Choose UI Language / ভাষা নির্বাচন করুন:");
        if ui
            .selectable_value(
                &mut ctrl.config.general.ui_language,
                UiLanguage::English,
                UiLanguage::English.label(),
            )
            .changed()
        {
            ctrl.save_config();
        }
        if ui
            .selectable_value(
                &mut ctrl.config.general.ui_language,
                UiLanguage::Bangla,
                UiLanguage::Bangla.label(),
            )
            .changed()
        {
            ctrl.save_config();
        }
    });

    ui.add_space(10.0);
    ui.label(RichText::new("Select Starting AI Provider:").strong());
    ui.horizontal_wrapped(|ui| {
        for prov in [
            ProviderKind::Demo,
            ProviderKind::Ollama,
            ProviderKind::LmStudio,
            ProviderKind::OpenAi,
            ProviderKind::Anthropic,
            ProviderKind::Gemini,
        ] {
            if ui
                .selectable_value(
                    &mut ctrl.config.models.planner_provider,
                    prov,
                    prov.vendor_name(),
                )
                .changed()
            {
                ctrl.config.models.planner_model = default_model_for_provider(prov).to_string();
                ctrl.save_config();
            }
        }
    });
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!(
            "Selected model: {} (You can configure API keys or discover Ollama/LM Studio models in Settings anytime.)",
            ctrl.config.models.planner_model
        ))
        .size(12.0)
        .color(p.muted),
    );
}

fn render_step_privacy_consent(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut OnboardingViewState,
    t: &UiStrings,
    p: &Palette,
) {
    ui.label(RichText::new(t.onboarding_step2).strong().size(16.0));
    ui.add_space(8.0);

    callout_frame(p.emerald_soft, p.emerald).show(ui, |ui| {
        ui.label(RichText::new("Privacy & Fail-Closed Security Guarantees:").color(p.emerald).strong());
        ui.label("• Password fields are automatically redacted/masked before any screenshot leaves your machine.");
        ui.label("• Excluded apps (1Password, Bitwarden, KeePassXC) trigger fail-closed frame hold.");
        ui.label("• Air-Gapped Local-Only mode guarantees zero cloud egress for LLM, STT, TTS, and MCP.");
        ui.label("• Double-Escape (Esc Esc) immediately halts every task and releases all keys.");
        ui.label("• Controlled Self-Development NEVER modifies production code without your explicit approval.");
    });

    ui.add_space(10.0);
    if ui
        .checkbox(
            &mut ctrl.config.privacy.local_only_mode,
            "Start in Air-Gapped Local-Only Mode (100% offline / loopback only)",
        )
        .changed()
    {
        ctrl.save_config();
    }
    ui.checkbox(
        &mut ctrl.config.privacy.mask_password_fields,
        "Mask password fields before vision capture (recommended)",
    );

    ui.add_space(10.0);
    ui.checkbox(
        &mut view.consent_checked,
        RichText::new(t.onboarding_consent_check).strong(),
    );
}

fn render_step_voice_bangla(ui: &mut Ui, ctrl: &mut AppController, p: &Palette) {
    ui.label(RichText::new("Voice & Bangladeshi Bengali (বাংলা / Banglish) Setup").strong().size(16.0));
    ui.add_space(8.0);

    ui.label(
        "DriveSky natively understands natural Bangladeshi Bengali and Banglish commands like:",
    );
    ui.label(RichText::new("  • \"আমার কম্পিউটারে Chrome ওপেন করো।\"").color(p.accent));
    ui.label(RichText::new("  • \"আমার screen দেখে বলো কী সমস্যা হয়েছে।\"").color(p.accent));
    ui.label(RichText::new("  • \"আগের কাজটা আবার করো।\"").color(p.accent));

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label("Preferred Voice Language:");
        for (code, lbl) in [
            ("auto", "Auto (English + বাংলা)"),
            ("bn-BD", "Bangladeshi Bengali (bn-BD)"),
            ("en", "English"),
        ] {
            ui.selectable_value(&mut ctrl.config.voice.stt_language, code.to_string(), lbl);
        }
    });

    ui.checkbox(
        &mut ctrl.config.voice.tts_enabled,
        "Read DriveSky responses aloud automatically (TTS)",
    );

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button("Test TTS Voice").clicked() {
            ctrl.save_config();
            ctrl.test_tts_speech();
        }
        ui.label(
            RichText::new(format!("Detected {} audio input device(s).", ctrl.audio_devices.len()))
                .size(12.0)
                .color(p.muted),
        );
    });
}

fn render_step_practice_dry_run(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut OnboardingViewState,
    t: &UiStrings,
    p: &Palette,
) {
    ui.label(RichText::new(t.onboarding_step4).strong().size(16.0));
    ui.add_space(8.0);
    ui.label(
        "Try a zero-risk Dry-run command right now. DriveSky will preview the plan without moving your mouse or pressing any keys.",
    );

    ui.add_space(8.0);
    if ui.button(RichText::new(t.onboarding_practice_btn).strong()).clicked() {
        let sample = if ctrl.ui_language() == UiLanguage::Bangla {
            "নম্বর দেখাও"
        } else {
            "show numbers"
        };
        ctrl.submit_task(sample, Some(OperatingMode::DryRun));
        view.practiced_dry_run = true;
    }

    if let Some(ref task) = ctrl.active_task {
        if view.practiced_dry_run {
            ui.add_space(8.0);
            callout_frame(p.accent_soft, p.accent).show(ui, |ui| {
                ui.label(RichText::new(format!("Dry-run result: {}", task.title)).strong());
                if let Some(ref ans) = task.answer_text {
                    ui.label(ans);
                }
            });
        }
    }
}
