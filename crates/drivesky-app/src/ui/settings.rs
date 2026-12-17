//! 8-Pane Structured Settings View wired to `DriveSkyConfig`, Windows DPAPI `SecretStore`,
//! Bangla Offline Whisper Presets, Local Model Discovery, Live Ping, and Bidirectional MCP.

use drivesky_core::{
    McpServerConfig, McpTransportConfig, OperatingMode, ProviderKind, UiLanguage,
};
use drivesky_providers::default_model_for_provider;
use drivesky_voice::{bangla_offline_model_presets, validate_local_whisper_url};
use egui::{Color32, CornerRadius, RichText, ScrollArea, Slider, TextEdit, Ui, Vec2};

use crate::i18n::UiStrings;
use crate::state::AppController;
use crate::theme::{Palette, callout_frame, card_frame, status_pill};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsPane {
    #[default]
    General,
    Models,
    Voice,
    Safety,
    Privacy,
    Shortcuts,
    Mcp,
    About,
}

#[derive(Default)]
pub struct SettingsViewState {
    pub pane: SettingsPane,
    pub selected_secret_key: usize,
    pub secret_input: String,
    pub base_url_input: String,
    pub new_deny_pattern: String,
    pub new_excluded_app: String,
    pub generated_mcp_token: Option<String>,
    pub new_mcp_name: String,
    pub new_mcp_is_http: bool,
    pub new_mcp_cmd_or_url: String,
    pub new_mcp_args: String,
    pub new_mcp_require_confirm: bool,
}

const SECRET_KEYS: &[(&str, &str)] = &[
    ("OPENAI_API_KEY", "OpenAI API Key"),
    ("ANTHROPIC_API_KEY", "Anthropic API Key"),
    ("GEMINI_API_KEY", "Google Gemini API Key"),
    ("OPENROUTER_API_KEY", "OpenRouter API Key"),
    ("GROQ_API_KEY", "Groq API Key (Whisper STT)"),
    ("OPENAI_COMPATIBLE_API_KEY", "Custom Endpoint API Key"),
];

const ALL_PROVIDERS: &[ProviderKind] = &[
    ProviderKind::Demo,
    ProviderKind::Ollama,
    ProviderKind::LmStudio,
    ProviderKind::Vllm,
    ProviderKind::OpenAi,
    ProviderKind::Anthropic,
    ProviderKind::Gemini,
    ProviderKind::OpenRouter,
    ProviderKind::OpenAiCompatible,
];

pub fn show(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut SettingsViewState,
    t: &UiStrings,
    p: &Palette,
) {
    ui.horizontal(|ui| {
        ui.heading(RichText::new(t.settings_title).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let save_btn = egui::Button::new(
                RichText::new(t.settings_save_btn).color(Color32::WHITE).strong(),
            )
            .fill(p.emerald)
            .corner_radius(CornerRadius::same(8));
            if ui.add(save_btn).clicked() {
                ctrl.save_config();
            }
        });
    });

    ui.add_space(6.0);

    ui.horizontal_top(|ui| {
        // Left settings sidebar (8 structured panes)
        ui.allocate_ui(Vec2::new(175.0, ui.available_height()), |ui| {
            card_frame(p).show(ui, |ui| {
                ui.vertical(|ui| {
                    for (pane, label) in [
                        (SettingsPane::General, t.settings_general),
                        (SettingsPane::Models, t.settings_models),
                        (SettingsPane::Voice, t.settings_voice),
                        (SettingsPane::Safety, t.settings_safety),
                        (SettingsPane::Privacy, t.settings_privacy),
                        (SettingsPane::Shortcuts, t.settings_shortcuts),
                        (SettingsPane::Mcp, t.settings_mcp),
                        (SettingsPane::About, t.settings_about),
                    ] {
                        let selected = view.pane == pane;
                        let resp = ui.add_sized(
                            Vec2::new(ui.available_width(), 28.0),
                            egui::Button::new(RichText::new(label).strong()).selected(selected),
                        );
                        if resp.clicked() {
                            view.pane = pane;
                        }
                    }
                });
            });
        });

        ui.add_space(8.0);

        // Right settings content pane
        ScrollArea::vertical()
            .id_salt("settings_content_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| match view.pane {
                SettingsPane::General => show_general(ui, ctrl, t, p),
                SettingsPane::Models => show_models(ui, ctrl, view, p),
                SettingsPane::Voice => show_voice(ui, ctrl, p),
                SettingsPane::Safety => show_safety(ui, ctrl, view, p),
                SettingsPane::Privacy => show_privacy(ui, ctrl, view, p),
                SettingsPane::Shortcuts => show_shortcuts(ui, ctrl, p),
                SettingsPane::Mcp => show_mcp(ui, ctrl, view, p),
                SettingsPane::About => show_about(ui, ctrl, p),
            });
    });
}

fn show_general(ui: &mut Ui, ctrl: &mut AppController, t: &UiStrings, p: &Palette) {
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new(t.settings_general).strong().size(14.5));
        ui.separator();

        ui.horizontal(|ui| {
            ui.label("UI Language:");
            egui::ComboBox::from_id_salt("cfg_ui_lang")
                .selected_text(ctrl.config.general.ui_language.label())
                .show_ui(ui, |ui| {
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
        });

        if ui.checkbox(&mut ctrl.config.general.dark_theme, "Dark Theme (Modern Slate)").changed() {
            ctrl.save_config();
        }

        ui.horizontal(|ui| {
            ui.label("Default Operating Mode:");
            egui::ComboBox::from_id_salt("cfg_default_mode")
                .selected_text(t.mode_label(ctrl.config.general.default_mode))
                .show_ui(ui, |ui| {
                    for mode in [
                        OperatingMode::DryRun,
                        OperatingMode::Background,
                        OperatingMode::Drive,
                        OperatingMode::Guide,
                    ] {
                        if ui
                            .selectable_value(
                                &mut ctrl.config.general.default_mode,
                                mode,
                                t.mode_label(mode),
                            )
                            .changed()
                        {
                            ctrl.set_mode(mode);
                        }
                    }
                });
        });

        ui.horizontal(|ui| {
            ui.label("Action Speed:");
            for spd in ["fast", "normal", "careful"] {
                ui.selectable_value(&mut ctrl.config.general.speed, spd.to_string(), spd);
            }
        });

        ui.checkbox(&mut ctrl.config.general.show_buddy, "Show Companion Status Indicator");
        ui.checkbox(&mut ctrl.config.general.follow_cursor, "Follow Mouse Cursor");
        ui.checkbox(
            &mut ctrl.config.general.follow_active_window_display,
            "Follow Active Window Display (Multi-Monitor)",
        );
        ui.checkbox(&mut ctrl.config.general.launch_at_login, "Launch DriveSky at Login");

        ui.separator();
        if ui.button("Re-open Onboarding & Consent Wizard").clicked() {
            ctrl.config.general.onboarding_completed = false;
            ctrl.save_config();
        }
    });
}

fn show_models(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut SettingsViewState,
    p: &Palette,
) {
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("Primary Vision / Planning Model").strong().size(14.5));
        ui.separator();

        if ctrl.config.privacy.local_only_mode {
            callout_frame(p.emerald_soft, p.emerald).show(ui, |ui| {
                ui.label(
                    RichText::new("Air-Gapped Local-Only Mode is ON: cloud providers are locked out.")
                        .color(p.emerald)
                        .strong(),
                );
            });
            ui.add_space(6.0);
        }

        ui.horizontal(|ui| {
            ui.label("Planner Provider:");
            egui::ComboBox::from_id_salt("cfg_planner_provider")
                .selected_text(ctrl.config.models.planner_provider.vendor_name())
                .show_ui(ui, |ui| {
                    for &prov in ALL_PROVIDERS {
                        let allowed = !ctrl.config.privacy.local_only_mode || prov.is_local();
                        ui.add_enabled_ui(allowed, |ui| {
                            if ui
                                .selectable_value(
                                    &mut ctrl.config.models.planner_provider,
                                    prov,
                                    prov.vendor_name(),
                                )
                                .changed()
                            {
                                ctrl.config.models.planner_model =
                                    default_model_for_provider(prov).to_string();
                                view.base_url_input = ctrl.config.effective_base_url(prov);
                            }
                        });
                    }
                });

            if ui.button("Ping Provider").clicked() {
                let prov = ctrl.config.models.planner_provider;
                let model = ctrl.config.models.planner_model.clone();
                ctrl.ping_provider(prov, model);
            }

            if let Some(health) = ctrl.ping_results.get(&ctrl.config.models.planner_provider) {
                if health.ok {
                    status_pill(ui, &health.message, p.emerald_soft, p.emerald);
                } else {
                    status_pill(ui, &health.message, p.crimson_soft, p.crimson);
                }
            }
        });

        ui.horizontal(|ui| {
            ui.label("Planner Model:");
            ui.add_sized(
                Vec2::new(260.0, 26.0),
                TextEdit::singleline(&mut ctrl.config.models.planner_model),
            );
        });

        // Optional custom base URL override
        let prov_key = format!("{:?}", ctrl.config.models.planner_provider).to_ascii_lowercase();
        let current_url = ctrl
            .config
            .effective_base_url(ctrl.config.models.planner_provider);
        if view.base_url_input.is_empty() {
            view.base_url_input = current_url;
        }
        ui.horizontal(|ui| {
            ui.label("Base URL:");
            ui.add_sized(
                Vec2::new(300.0, 26.0),
                TextEdit::singleline(&mut view.base_url_input),
            );
            if ui.button("Apply URL").clicked() {
                let u = view.base_url_input.trim().to_string();
                if !u.is_empty() {
                    ctrl.config.models.base_urls.insert(prov_key, u);
                    ctrl.save_config();
                }
            }
        });

        ui.separator();
        ui.label(RichText::new("Fast Local Model & Complexity Routing").strong().size(13.5));
        ui.checkbox(
            &mut ctrl.config.models.complexity_routing_enabled,
            "Auto-route Simple tasks to Fast Local Model ($0 cost)",
        );

        ui.horizontal(|ui| {
            ui.label("Fast Local Provider:");
            egui::ComboBox::from_id_salt("cfg_fast_local_prov")
                .selected_text(ctrl.config.models.fast_local_provider.vendor_name())
                .show_ui(ui, |ui| {
                    for prov in [
                        ProviderKind::Ollama,
                        ProviderKind::LmStudio,
                        ProviderKind::Vllm,
                        ProviderKind::Demo,
                    ] {
                        if ui
                            .selectable_value(
                                &mut ctrl.config.models.fast_local_provider,
                                prov,
                                prov.vendor_name(),
                            )
                            .changed()
                        {
                            ctrl.config.models.fast_local_model =
                                default_model_for_provider(prov).to_string();
                        }
                    }
                });
            ui.label("Model:");
            ui.add_sized(
                Vec2::new(180.0, 26.0),
                TextEdit::singleline(&mut ctrl.config.models.fast_local_model),
            );
        });

        ui.horizontal(|ui| {
            if ui
                .add_enabled(!ctrl.busy_discover, egui::Button::new("Discover Ollama / LM Studio Models"))
                .clicked()
            {
                ctrl.discover_local_models();
            }
            if ctrl.busy_discover {
                ui.spinner();
            }
        });

        if !ctrl.local_models.is_empty() {
            ui.add_space(4.0);
            let models = ctrl.local_models.clone();
            for m in models {
                ui.horizontal_wrapped(|ui| {
                    status_pill(ui, m.provider.vendor_name(), p.accent_soft, p.accent);
                    ui.label(RichText::new(&m.id).strong());
                    if m.supports_vision {
                        status_pill(ui, "Vision", p.emerald_soft, p.emerald);
                    }
                    if ui.small_button("Use as Planner").clicked() {
                        ctrl.config.models.planner_provider = m.provider;
                        ctrl.config.models.planner_model = m.id.clone();
                        ctrl.save_config();
                    }
                    if ui.small_button("Use as Fast Local").clicked() {
                        ctrl.config.models.fast_local_provider = m.provider;
                        ctrl.config.models.fast_local_model = m.id.clone();
                        ctrl.save_config();
                    }
                });
            }
        }
    });

    ui.add_space(8.0);

    // Encrypted SecretStore API Key Vault (Windows DPAPI)
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("Encrypted API Key Vault (OS DPAPI / Keychain)").strong().size(13.5));
        ui.label(
            RichText::new("API keys are encrypted at rest by your OS user account and never written into config.toml.")
                .size(11.5)
                .color(p.muted),
        );
        ui.add_space(4.0);

        let (key_env, key_label) = SECRET_KEYS[view.selected_secret_key.min(SECRET_KEYS.len() - 1)];
        let has_saved = ctrl.engine.secrets().has_key(key_env);

        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("secret_key_selector")
                .selected_text(key_label)
                .show_ui(ui, |ui| {
                    for (idx, (env_name, label)) in SECRET_KEYS.iter().enumerate() {
                        let badge = if ctrl.engine.secrets().has_key(env_name) {
                            format!("{label} [Saved]")
                        } else {
                            (*label).to_string()
                        };
                        ui.selectable_value(&mut view.selected_secret_key, idx, badge);
                    }
                });

            if has_saved {
                status_pill(ui, "Stored in Vault", p.emerald_soft, p.emerald);
            } else {
                status_pill(ui, "Not Set", p.surface_alt, p.muted);
            }
        });

        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(280.0, 26.0),
                TextEdit::singleline(&mut view.secret_input)
                    .password(true)
                    .hint_text(format!("Enter {key_env}...")),
            );
            if ui.button("Save Key").clicked() && !view.secret_input.trim().is_empty() {
                let val = std::mem::take(&mut view.secret_input);
                match ctrl.engine.secrets().set(key_env, &val) {
                    Ok(()) => ctrl.push_toast(format!("Encrypted & saved {key_env}."), false),
                    Err(e) => ctrl.push_toast(format!("Failed saving {key_env}: {e}"), true),
                }
            }
            if has_saved && ui.button("Delete Key").clicked() {
                match ctrl.engine.secrets().remove(key_env) {
                    Ok(()) => ctrl.push_toast(format!("Removed {key_env} from vault."), false),
                    Err(e) => ctrl.push_toast(format!("Failed removing {key_env}: {e}"), true),
                }
            }
        });
    });

    ui.add_space(8.0);

    // Tuning & Budgets
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("Vision, Timeouts & Budget Guardrails").strong().size(13.5));
        ui.add(Slider::new(&mut ctrl.config.models.timeout_secs, 10..=600).text("HTTP Timeout (secs)"));
        ui.add(Slider::new(&mut ctrl.config.models.max_edge_cloud, 512..=2560).text("Max Image Edge (Cloud px)"));
        ui.add(Slider::new(&mut ctrl.config.models.max_edge_local, 512..=1920).text("Max Image Edge (Local px)"));
        ui.add(Slider::new(&mut ctrl.config.models.jpeg_quality, 30..=95).text("JPEG Quality"));
        ui.add(Slider::new(&mut ctrl.config.models.max_turns, 1..=25).text("Max Planner Turns"));
        ui.add(Slider::new(&mut ctrl.config.models.max_output_tokens, 128..=4096).text("Max Output Tokens"));
        ui.add(
            Slider::new(&mut ctrl.config.models.max_session_budget_usd, 0.1..=25.0)
                .prefix("$")
                .text("Session Spend Cap (USD)"),
        );
        ui.checkbox(
            &mut ctrl.config.models.allow_insecure_remote_http,
            "Allow non-loopback HTTP (NOT recommended)",
        );
    });
}

fn show_voice(ui: &mut Ui, ctrl: &mut AppController, p: &Palette) {
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("Microphone, STT & Bangladeshi Bengali (bn-BD) Voice").strong().size(14.5));
        ui.separator();

        // Input Device
        ui.horizontal(|ui| {
            ui.label("Input Device:");
            let current = ctrl
                .config
                .voice
                .input_device
                .clone()
                .unwrap_or_else(|| "System Default".into());
            egui::ComboBox::from_id_salt("cfg_audio_device")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(ctrl.config.voice.input_device.is_none(), "System Default")
                        .clicked()
                    {
                        ctrl.config.voice.input_device = None;
                    }
                    let devs = ctrl.audio_devices.clone();
                    for dev in devs {
                        let sel = ctrl.config.voice.input_device.as_deref() == Some(dev.as_str());
                        if ui.selectable_label(sel, &dev).clicked() {
                            ctrl.config.voice.input_device = Some(dev);
                        }
                    }
                });
            if ui.button("Refresh").clicked() {
                ctrl.refresh_system_inventory();
            }
        });

        ui.horizontal(|ui| {
            ui.label("STT Provider:");
            for prov in ["whisper-local", "openai", "groq", "gemini"] {
                let allowed = !ctrl.config.privacy.local_only_mode || prov == "whisper-local";
                ui.add_enabled_ui(allowed, |ui| {
                    ui.selectable_value(&mut ctrl.config.voice.stt_provider, prov.to_string(), prov);
                });
            }
        });

        ui.horizontal(|ui| {
            ui.label("STT Language:");
            for (code, label) in [
                ("auto", "Auto (Bangla + English)"),
                ("bn-BD", "Bangladeshi Bengali (bn-BD)"),
                ("en", "English"),
            ] {
                ui.selectable_value(&mut ctrl.config.voice.stt_language, code.to_string(), label);
            }
        });

        ui.horizontal(|ui| {
            ui.label("STT Model:");
            ui.add_sized(
                Vec2::new(240.0, 26.0),
                TextEdit::singleline(&mut ctrl.config.voice.stt_model),
            );
        });

        ui.horizontal(|ui| {
            ui.label("Local Whisper URL:");
            ui.add_sized(
                Vec2::new(320.0, 26.0),
                TextEdit::singleline(&mut ctrl.config.voice.local_whisper_url),
            );
            if validate_local_whisper_url(&ctrl.config.voice.local_whisper_url).is_ok() {
                status_pill(ui, "Strict Loopback OK", p.emerald_soft, p.emerald);
            } else {
                status_pill(ui, "Must be 127.0.0.1 / ::1", p.crimson_soft, p.crimson);
            }
        });

        ui.separator();
        ui.label(RichText::new("VAD & Early Transcription").strong().size(13.0));
        ui.add(Slider::new(&mut ctrl.config.voice.vad_margin_db, 4.0..=24.0).text("VAD Margin (dB)"));
        ui.add(Slider::new(&mut ctrl.config.voice.vad_min_db, -65.0..=-20.0).text("VAD Min Floor (dB)"));
        ui.add(Slider::new(&mut ctrl.config.voice.vad_hangover_ms, 150..=1500).text("VAD Hangover (ms)"));
        ui.checkbox(&mut ctrl.config.voice.early_transcription, "Enable Speculative Early PTT Transcription");

        ui.separator();
        ui.label(RichText::new("Text-to-Speech (TTS)").strong().size(13.0));
        ui.checkbox(&mut ctrl.config.voice.tts_enabled, "Speak DriveSky Answers Automatically");
        ui.horizontal(|ui| {
            ui.label("TTS Engine:");
            ui.selectable_value(&mut ctrl.config.voice.tts_engine, "system".to_string(), "System (Offline)");
            ui.add_enabled_ui(!ctrl.config.privacy.local_only_mode, |ui| {
                ui.selectable_value(&mut ctrl.config.voice.tts_engine, "openai".to_string(), "OpenAI gpt-4o-mini-tts");
            });
            if ui.button("Test TTS Speech").clicked() {
                ctrl.save_config();
                ctrl.test_tts_speech();
            }
            if ctrl.tts_speaking && ui.button("Stop TTS").clicked() {
                ctrl.stop_tts();
            }
        });
        ui.horizontal(|ui| {
            ui.label("TTS Voice:");
            ui.add_sized(
                Vec2::new(160.0, 26.0),
                TextEdit::singleline(&mut ctrl.config.voice.tts_voice),
            );
            ui.add(Slider::new(&mut ctrl.config.voice.tts_rate, 0.5..=2.0).text("Rate"));
        });
    });

    ui.add_space(8.0);

    // Curated Offline Bangladeshi Bengali Whisper Presets
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("Bangladeshi Bengali (bn-BD) Offline Whisper Presets").strong().size(13.5));
        ui.add_space(4.0);
        for preset in bangla_offline_model_presets() {
            callout_frame(p.surface_alt, p.border).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&preset.display_name).strong());
                    status_pill(
                        ui,
                        &format!("~{:.1} GB RAM", preset.ram_estimate_gb),
                        p.accent_soft,
                        p.accent,
                    );
                });
                ui.label(RichText::new(&preset.recommended_for).size(12.0));
                ui.label(RichText::new(format!("Repo: {}", preset.huggingface_repo)).size(11.0).color(p.muted));
                ui.label(RichText::new(&preset.setup_guide).size(11.0).color(p.accent));
                ui.horizontal(|ui| {
                    if ui.small_button("Apply Preset").clicked() {
                        ctrl.config.voice.stt_provider = "whisper-local".into();
                        ctrl.config.voice.stt_model = preset.id.clone();
                        ctrl.config.voice.stt_language = "bn-BD".into();
                        ctrl.save_config();
                    }
                    if ui.small_button("Copy Setup Command").clicked() {
                        ctrl.copy_to_clipboard(&preset.setup_guide);
                    }
                });
            });
            ui.add_space(4.0);
        }
    });
}

fn show_safety(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut SettingsViewState,
    p: &Palette,
) {
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("4-Layer Fail-Closed Safety Controls").strong().size(14.5));
        ui.separator();

        ui.checkbox(
            &mut ctrl.config.safety.confirmations_enabled,
            "Require Confirmation Before Risky Actions (Layer 1 Hard-Deny is ALWAYS active)",
        );
        ui.add(
            Slider::new(&mut ctrl.config.safety.confirm_countdown_secs, 1..=10)
                .text("Confirm Countdown (secs)"),
        );
        ui.checkbox(
            &mut ctrl.config.safety.drive_consent,
            "Allow Drive Mode (Real Mouse & Keyboard Control)",
        );
        ui.add(
            Slider::new(&mut ctrl.config.safety.risk_threshold, 0.1..=0.99)
                .text("Risk Confirmation Threshold"),
        );
        ui.checkbox(&mut ctrl.config.safety.risk_fast_path, "Enable Low-Risk Fast Path");
        ui.add(
            Slider::new(&mut ctrl.config.safety.pointer_tolerance_px, 4..=64)
                .text("User Takeover Mouse Tolerance (px)"),
        );
        ui.checkbox(
            &mut ctrl.config.safety.warn_on_elevated_window,
            "Warn When Elevated Admin Window Is Focused (Windows UIPI)",
        );

        ui.separator();
        ui.label(RichText::new("Custom Hard-Deny Regex Patterns").strong().size(13.0));
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(280.0, 26.0),
                TextEdit::singleline(&mut view.new_deny_pattern)
                    .hint_text("e.g. drop\\s+database"),
            );
            if ui.button("Add Pattern").clicked() && !view.new_deny_pattern.trim().is_empty() {
                let pat = std::mem::take(&mut view.new_deny_pattern).trim().to_string();
                if !ctrl.config.safety.custom_deny_patterns.contains(&pat) {
                    ctrl.config.safety.custom_deny_patterns.push(pat);
                    ctrl.save_config();
                }
            }
        });

        let mut remove_idx: Option<usize> = None;
        for (idx, pat) in ctrl.config.safety.custom_deny_patterns.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(pat).monospace());
                if ui.small_button("Remove").clicked() {
                    remove_idx = Some(idx);
                }
            });
        }
        if let Some(idx) = remove_idx {
            ctrl.config.safety.custom_deny_patterns.remove(idx);
            ctrl.save_config();
        }
    });
}

fn show_privacy(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut SettingsViewState,
    p: &Palette,
) {
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("Privacy & Air-Gapped Local-Only Mode").strong().size(14.5));
        ui.separator();

        callout_frame(p.emerald_soft, p.emerald).show(ui, |ui| {
            if ui
                .checkbox(
                    &mut ctrl.config.privacy.local_only_mode,
                    RichText::new("Enable Air-Gapped Local-Only Mode (Zero Cloud Egress)")
                        .color(p.emerald)
                        .strong(),
                )
                .changed()
            {
                ctrl.save_config();
            }
            ui.label(
                RichText::new(
                    "Atomically blocks all cloud LLM, cloud STT, cloud TTS, and remote MCP endpoints — ensuring screenshots and audio NEVER leave your machine.",
                )
                .size(11.5)
                .color(p.muted),
            );
        });

        ui.add_space(6.0);
        ui.checkbox(
            &mut ctrl.config.privacy.mask_password_fields,
            "Mask Password Fields Before Vision Capture (Recommended)",
        );
        ui.checkbox(
            &mut ctrl.config.privacy.let_model_see_drivesky,
            "Allow Model to See DriveSky Overlay Window",
        );
        ui.checkbox(&mut ctrl.config.privacy.log_sessions, "Store Local Task History & Logs");
        ui.add(
            Slider::new(&mut ctrl.config.privacy.retention_days, 1..=365)
                .text("History Retention (days)"),
        );

        ui.separator();
        ui.label(RichText::new("Excluded Apps (Fail-Closed Screen Hold)").strong().size(13.0));
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(240.0, 26.0),
                TextEdit::singleline(&mut view.new_excluded_app)
                    .hint_text("App name (e.g. 1Password, KeePassXC)"),
            );
            if ui.button("Add App").clicked() && !view.new_excluded_app.trim().is_empty() {
                let app = std::mem::take(&mut view.new_excluded_app).trim().to_string();
                if !ctrl.config.privacy.excluded_apps.contains(&app) {
                    ctrl.config.privacy.excluded_apps.push(app);
                    ctrl.save_config();
                }
            }
        });

        let mut remove_idx: Option<usize> = None;
        for (idx, app) in ctrl.config.privacy.excluded_apps.iter().enumerate() {
            ui.horizontal(|ui| {
                status_pill(ui, app, p.crimson_soft, p.crimson);
                if ui.small_button("Remove").clicked() {
                    remove_idx = Some(idx);
                }
            });
        }
        if let Some(idx) = remove_idx {
            ctrl.config.privacy.excluded_apps.remove(idx);
            ctrl.save_config();
        }
    });
}

fn show_shortcuts(ui: &mut Ui, ctrl: &mut AppController, p: &Palette) {
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("Keyboard Shortcuts").strong().size(14.5));
        ui.separator();

        for (label, field) in [
            ("Push-to-Talk:", &mut ctrl.config.shortcuts.push_to_talk),
            ("Open Command Bar:", &mut ctrl.config.shortcuts.open_command_bar),
            ("Toggle Continuous Voice:", &mut ctrl.config.shortcuts.toggle_live),
            ("Clear Annotations:", &mut ctrl.config.shortcuts.clear_annotations),
            ("Emergency Stop (Global Hook):", &mut ctrl.config.shortcuts.emergency_stop),
        ] {
            ui.horizontal(|ui| {
                ui.label(label);
                ui.add_sized(Vec2::new(180.0, 26.0), TextEdit::singleline(field));
            });
        }

        let mut sec = ctrl
            .config
            .shortcuts
            .secondary_stop
            .clone()
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label("Secondary Stop Shortcut:");
            if ui
                .add_sized(Vec2::new(180.0, 26.0), TextEdit::singleline(&mut sec))
                .changed()
            {
                let trimmed = sec.trim().to_string();
                ctrl.config.shortcuts.secondary_stop = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                };
            }
        });
    });
}

fn show_mcp(
    ui: &mut Ui,
    ctrl: &mut AppController,
    view: &mut SettingsViewState,
    p: &Palette,
) {
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("DriveSky MCP Server (Claude Code / Cursor / Codex)").strong().size(14.5));
        ui.separator();

        ui.checkbox(&mut ctrl.config.mcp.server_enabled, "Enable DriveSky MCP Server (9 Desktop Tools)");
        ui.checkbox(
            &mut ctrl.config.mcp.server_http_enabled,
            "Enable Loopback Streamable HTTP Server (127.0.0.1 only)",
        );
        ui.horizontal(|ui| {
            ui.label("Loopback HTTP Port:");
            let mut port_u32 = u32::from(ctrl.config.mcp.server_http_port);
            if ui
                .add(egui::DragValue::new(&mut port_u32).range(1024..=65535))
                .changed()
            {
                ctrl.config.mcp.server_http_port = port_u32 as u16;
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let has_token = ctrl.engine.secrets().has_key("DRIVESKY_MCP_BEARER_TOKEN");
            if has_token {
                status_pill(ui, "Bearer Token Set (DPAPI)", p.emerald_soft, p.emerald);
            } else {
                status_pill(ui, "No Bearer Token", p.amber_soft, p.amber);
            }
            if ui.button("Generate 64-char Bearer Token").clicked() {
                view.generated_mcp_token = ctrl.generate_mcp_bearer_token();
            }
            if let Some(ref tok) = view.generated_mcp_token {
                if ui.button("Copy Token").clicked() {
                    ctrl.copy_to_clipboard(tok);
                }
            }
        });

        let snippet = format!(
            r#"{{
  "mcpServers": {{
    "drivesky": {{
      "command": "drivesky",
      "args": ["--mcp"]
    }},
    "drivesky-http": {{
      "url": "http://127.0.0.1:{}/mcp",
      "headers": {{
        "Authorization": "Bearer <DRIVESKY_MCP_BEARER_TOKEN>"
      }}
    }}
  }}
}}"#,
            ctrl.config.mcp.server_http_port
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Claude Code / Cursor MCP Config Snippet:").strong().size(12.0));
            if ui.small_button("Copy JSON Config").clicked() {
                ctrl.copy_to_clipboard(&snippet);
            }
        });
        ui.code(&snippet);
    });

    ui.add_space(8.0);

    // External MCP Servers
    card_frame(p).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("External MCP Servers").strong().size(13.5));
            status_pill(
                ui,
                &format!("{} Tools Connected", ctrl.external_mcp_tools_count),
                p.accent_soft,
                p.accent,
            );
            if ui.button("Connect Enabled Servers").clicked() {
                ctrl.connect_external_mcp_servers();
            }
        });
        ui.separator();

        ui.horizontal_wrapped(|ui| {
            ui.add_sized(
                Vec2::new(130.0, 26.0),
                TextEdit::singleline(&mut view.new_mcp_name).hint_text("Server name"),
            );
            ui.checkbox(&mut view.new_mcp_is_http, "Streamable HTTP");
            ui.add_sized(
                Vec2::new(220.0, 26.0),
                TextEdit::singleline(&mut view.new_mcp_cmd_or_url).hint_text(if view.new_mcp_is_http {
                    "https://... or http://127.0.0.1:..."
                } else {
                    "Command (e.g. npx)"
                }),
            );
            if !view.new_mcp_is_http {
                ui.add_sized(
                    Vec2::new(160.0, 26.0),
                    TextEdit::singleline(&mut view.new_mcp_args).hint_text("Args (space separated)"),
                );
            }
            ui.checkbox(&mut view.new_mcp_require_confirm, "Require Confirm");
            if ui.button("Add Server").clicked()
                && !view.new_mcp_name.trim().is_empty()
                && !view.new_mcp_cmd_or_url.trim().is_empty()
            {
                let transport = if view.new_mcp_is_http {
                    McpTransportConfig::StreamableHttp {
                        url: view.new_mcp_cmd_or_url.trim().to_string(),
                        bearer_token_key: None,
                    }
                } else {
                    McpTransportConfig::Stdio {
                        command: view.new_mcp_cmd_or_url.trim().to_string(),
                        args: view
                            .new_mcp_args
                            .split_whitespace()
                            .map(|s| s.to_string())
                            .collect(),
                        env: Default::default(),
                    }
                };
                ctrl.config.mcp.external_servers.push(McpServerConfig {
                    name: view.new_mcp_name.trim().to_string(),
                    enabled: true,
                    require_confirmation: view.new_mcp_require_confirm,
                    transport,
                });
                view.new_mcp_name.clear();
                view.new_mcp_cmd_or_url.clear();
                view.new_mcp_args.clear();
                ctrl.save_config();
            }
        });

        ui.add_space(6.0);
        let mut remove_idx: Option<usize> = None;
        for (idx, srv) in ctrl.config.mcp.external_servers.iter_mut().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut srv.enabled, "");
                ui.label(RichText::new(&srv.name).strong());
                let desc = match &srv.transport {
                    McpTransportConfig::Stdio { command, args, .. } => {
                        format!("stdio: {} {}", command, args.join(" "))
                    }
                    McpTransportConfig::StreamableHttp { url, .. } => format!("http: {url}"),
                };
                ui.label(RichText::new(desc).color(p.muted).size(11.5));
                if ui.small_button("Remove").clicked() {
                    remove_idx = Some(idx);
                }
            });
        }
        if let Some(idx) = remove_idx {
            ctrl.config.mcp.external_servers.remove(idx);
            ctrl.save_config();
        }
    });
}

fn show_about(ui: &mut Ui, ctrl: &mut AppController, p: &Palette) {
    card_frame(p).show(ui, |ui| {
        ui.label(RichText::new("DriveSky v0.1.0 — Native Rust Desktop AI Assistant").strong().size(15.0));
        ui.add_space(4.0);
        ui.label(
            "Lightweight, privacy-first native Rust desktop assistant featuring 4-mode OS automation, Bangladeshi Bengali (বাংলা) + English voice & UI, 4-layer fail-closed safety, bidirectional MCP, local Self-Improvement, Brain Dev Agent, and User-Permission-Gated Controlled Self-Development.",
        );

        ui.separator();
        let data_dir_str = ctrl.data_dir.display().to_string();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Data Directory: {data_dir_str}")).monospace().size(11.5));
            if ui.small_button("Copy Path").clicked() {
                ctrl.copy_to_clipboard(&data_dir_str);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Native Bengali Font Status:");
            if ctrl.bengali_font_loaded {
                status_pill(ui, "Loaded (Zero Tofu Boxes)", p.emerald_soft, p.emerald);
            } else {
                status_pill(ui, "Fallback Font", p.amber_soft, p.amber);
            }
        });
        ui.label(
            RichText::new(format!(
                "Platform Backend: {}  |  Monitors: {}  |  Audio Inputs: {}",
                ctrl.engine.backend().platform_name(),
                ctrl.monitors.len(),
                ctrl.audio_devices.len()
            ))
            .size(12.0)
            .color(p.muted),
        );

        ui.separator();
        ui.label(RichText::new("Open-Source Attribution (MIT)").strong().size(13.0));
        ui.label(
            RichText::new(
                "Inspired by the open-source communities behind Freefall (MIT) and Opensky (MIT), re-engineered natively in pure Rust with dedicated Bangladeshi Bengali intelligence, Air-Gapped Local-Only enforcement, Self-Improvement, and Controlled Self-Development.",
            )
            .size(12.0)
            .color(p.muted),
        );
    });
}
