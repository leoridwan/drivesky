//! Full bilingual localization (`English` & natural Bangladeshi Bengali `বাংলা`) for DriveSky UI.

use drivesky_core::{OperatingMode, UiLanguage};

#[derive(Debug, Clone, Copy)]
pub struct UiStrings {
    // App chrome & navigation
    pub app_title: &'static str,
    pub app_subtitle: &'static str,
    pub nav_command: &'static str,
    pub nav_history: &'static str,
    pub nav_dashboard: &'static str,
    pub nav_brain_lab: &'static str,
    pub nav_settings: &'static str,

    // Header badges & controls
    pub scope_full_screen: &'static str,
    pub scope_private_app: &'static str,
    pub scope_local_only: &'static str,
    pub monitor_follow_active: &'static str,
    pub emergency_stop_btn: &'static str,
    pub emergency_stop_banner: &'static str,
    pub elevated_warning_prefix: &'static str,
    pub mic_closed: &'static str,
    pub mic_capturing: &'static str,
    pub mic_stalled: &'static str,
    pub mic_unavailable: &'static str,
    pub mic_error: &'static str,

    // Operating modes
    pub mode_dry_run: &'static str,
    pub mode_dry_run_desc: &'static str,
    pub mode_background: &'static str,
    pub mode_background_desc: &'static str,
    pub mode_drive: &'static str,
    pub mode_drive_desc: &'static str,
    pub mode_guide: &'static str,
    pub mode_guide_desc: &'static str,

    // Command bar
    pub prompt_placeholder: &'static str,
    pub run_btn: &'static str,
    pub ptt_start: &'static str,
    pub ptt_stop: &'static str,
    pub voice_continuous_on: &'static str,
    pub voice_continuous_off: &'static str,
    pub quick_commands_label: &'static str,
    pub chip_show_numbers: (&'static str, &'static str),
    pub chip_open_chrome: (&'static str, &'static str),
    pub chip_diagnose_screen: (&'static str, &'static str),
    pub chip_repeat_last: (&'static str, &'static str),
    pub chip_scroll_down: (&'static str, &'static str),

    // Confirmation card
    pub confirm_title: &'static str,
    pub confirm_hover_paused: &'static str,
    pub confirm_settle_wait: &'static str,
    pub confirm_approve_now: &'static str,
    pub confirm_cancel: &'static str,

    // Answer & Teach/Correct
    pub answer_title: &'static str,
    pub btn_copy: &'static str,
    pub btn_speak: &'static str,
    pub btn_stop_speaking: &'static str,
    pub btn_dismiss: &'static str,
    pub teach_header: &'static str,
    pub teach_original_hint: &'static str,
    pub teach_corrected_hint: &'static str,
    pub teach_save_btn: &'static str,

    // Timeline & Numbered controls
    pub live_timeline_title: &'static str,
    pub numbered_controls_title: &'static str,
    pub clear_annotations_btn: &'static str,
    pub click_badge_prefix: &'static str,

    // History & Logs
    pub history_title: &'static str,
    pub history_search_hint: &'static str,
    pub history_tab_tasks: &'static str,
    pub history_tab_logs: &'static str,
    pub history_empty: &'static str,
    pub history_replay_dry_run: &'static str,
    pub history_save_workflow: &'static str,
    pub history_copy_log: &'static str,
    pub history_clear: &'static str,
    pub six_clocks_title: &'static str,

    // Dashboard
    pub dashboard_title: &'static str,
    pub metric_ram: &'static str,
    pub metric_cpu: &'static str,
    pub metric_api_saved: &'static str,
    pub metric_usd_saved: &'static str,
    pub metric_success_rate: &'static str,
    pub metric_failure_rate: &'static str,
    pub metric_instant_hit: &'static str,
    pub metric_workflow_hit: &'static str,
    pub metric_avg_latency: &'static str,
    pub dashboard_benchmarks_title: &'static str,
    pub btn_run_benchmarks: &'static str,

    // Brain Lab
    pub brain_lab_title: &'static str,
    pub brain_tab_learning: &'static str,
    pub brain_tab_dev_agent: &'static str,
    pub brain_tab_self_dev: &'static str,
    pub learning_pause_btn: &'static str,
    pub learning_resume_btn: &'static str,
    pub learning_delete_all: &'static str,
    pub learning_prefs_title: &'static str,
    pub learning_asr_title: &'static str,
    pub learning_workflows_title: &'static str,
    pub learning_mistakes_title: &'static str,
    pub learning_suggestions_title: &'static str,
    pub brain_eval_btn: &'static str,
    pub brain_sandbox_btn: &'static str,
    pub self_dev_scan_btn: &'static str,
    pub self_dev_branch_btn: &'static str,
    pub self_dev_verify_btn: &'static str,
    pub self_dev_perf_btn: &'static str,
    pub self_dev_approve_btn: &'static str,
    pub self_dev_approve_confirm_check: &'static str,
    pub self_dev_reject_btn: &'static str,
    pub self_dev_versions_title: &'static str,
    pub self_dev_rollback_btn: &'static str,

    // Settings (8 panes)
    pub settings_title: &'static str,
    pub settings_save_btn: &'static str,
    pub settings_general: &'static str,
    pub settings_models: &'static str,
    pub settings_voice: &'static str,
    pub settings_safety: &'static str,
    pub settings_privacy: &'static str,
    pub settings_shortcuts: &'static str,
    pub settings_mcp: &'static str,
    pub settings_about: &'static str,

    // Onboarding
    pub onboarding_title: &'static str,
    pub onboarding_step1: &'static str,
    pub onboarding_step2: &'static str,
    pub onboarding_step3: &'static str,
    pub onboarding_step4: &'static str,
    pub onboarding_consent_check: &'static str,
    pub onboarding_next: &'static str,
    pub onboarding_back: &'static str,
    pub onboarding_finish: &'static str,
    pub onboarding_practice_btn: &'static str,
}

impl UiStrings {
    pub fn for_lang(lang: UiLanguage) -> Self {
        match lang {
            UiLanguage::English => Self::english(),
            UiLanguage::Bangla => Self::bangla(),
        }
    }

    pub fn mode_label(&self, mode: OperatingMode) -> &'static str {
        match mode {
            OperatingMode::DryRun => self.mode_dry_run,
            OperatingMode::Background => self.mode_background,
            OperatingMode::Drive => self.mode_drive,
            OperatingMode::Guide => self.mode_guide,
        }
    }

    pub fn mode_desc(&self, mode: OperatingMode) -> &'static str {
        match mode {
            OperatingMode::DryRun => self.mode_dry_run_desc,
            OperatingMode::Background => self.mode_background_desc,
            OperatingMode::Drive => self.mode_drive_desc,
            OperatingMode::Guide => self.mode_guide_desc,
        }
    }

    pub fn english() -> Self {
        Self {
            app_title: "DriveSky",
            app_subtitle: "Native Rust Desktop AI",
            nav_command: "Command",
            nav_history: "History",
            nav_dashboard: "Performance",
            nav_brain_lab: "Brain Lab",
            nav_settings: "Settings",

            scope_full_screen: "Full Screen",
            scope_private_app: "Private App",
            scope_local_only: "Air-Gapped Local-Only",
            monitor_follow_active: "Follow Active Window",
            emergency_stop_btn: "STOP (Esc Esc)",
            emergency_stop_banner: "EMERGENCY STOP ACTIVE — All input released and tasks halted",
            elevated_warning_prefix: "Elevated admin window focused (UIPI blocks non-admin input):",
            mic_closed: "Mic Off",
            mic_capturing: "Mic Live",
            mic_stalled: "Mic Stalled",
            mic_unavailable: "No Mic",
            mic_error: "Mic Error",

            mode_dry_run: "Dry-run",
            mode_dry_run_desc: "Plans and previews actions safely without touching mouse or keyboard.",
            mode_background: "Background",
            mode_background_desc: "Acts inside target app via UIA/Accessibility while your cursor stays free.",
            mode_drive: "Drive",
            mode_drive_desc: "Controls real mouse and keyboard with safety confirmations and Esc-Esc stop.",
            mode_guide: "Guide",
            mode_guide_desc: "Explains and highlights screen controls without clicking or typing.",

            prompt_placeholder: "Ask DriveSky anything in English or বাংলা (e.g. 'show numbers', 'Open Chrome')...",
            run_btn: "Run",
            ptt_start: "Push-to-Talk",
            ptt_stop: "Stop & Transcribe",
            voice_continuous_on: "Continuous Voice: ON",
            voice_continuous_off: "Continuous Voice: OFF",
            quick_commands_label: "Quick Commands:",
            chip_show_numbers: ("Show Numbers", "show numbers"),
            chip_open_chrome: ("Open Chrome", "open chrome"),
            chip_diagnose_screen: ("Diagnose Screen", "Look at my screen and explain what is open"),
            chip_repeat_last: ("Repeat Last", "repeat last task"),
            chip_scroll_down: ("Scroll Down", "scroll down"),

            confirm_title: "Safety Confirmation Required",
            confirm_hover_paused: "Countdown paused while hovering",
            confirm_settle_wait: "Verifying focus (500ms guard)...",
            confirm_approve_now: "Approve Now",
            confirm_cancel: "Cancel [Esc]",

            answer_title: "DriveSky Response",
            btn_copy: "Copy",
            btn_speak: "Speak",
            btn_stop_speaking: "Stop TTS",
            btn_dismiss: "Dismiss",
            teach_header: "Teach / Correct DriveSky (improves Bangla/Banglish ASR & future tasks):",
            teach_original_hint: "Heard / Original phrase...",
            teach_corrected_hint: "Correct phrase or intent...",
            teach_save_btn: "Save Correction",

            live_timeline_title: "Active Task Timeline",
            numbered_controls_title: "Guide / Numbered Controls",
            clear_annotations_btn: "Clear Annotations",
            click_badge_prefix: "Click #",

            history_title: "Task History & Activity Logs",
            history_search_hint: "Search tasks, prompts, or providers...",
            history_tab_tasks: "Tasks",
            history_tab_logs: "Activity Logs",
            history_empty: "No tasks recorded yet. Run a command from the Command Bar to see full Six-Clock timing.",
            history_replay_dry_run: "Replay in Dry-run",
            history_save_workflow: "Save as Workflow",
            history_copy_log: "Copy Log",
            history_clear: "Clear History",
            six_clocks_title: "Six-Clock Latency Breakdown",

            dashboard_title: "Live Performance & Efficiency Dashboard",
            metric_ram: "DriveSky RAM",
            metric_cpu: "DriveSky CPU",
            metric_api_saved: "API Calls Saved",
            metric_usd_saved: "Estimated USD Saved",
            metric_success_rate: "Task Success Rate",
            metric_failure_rate: "Task Failure Rate",
            metric_instant_hit: "Instant Command Hits",
            metric_workflow_hit: "Workflow Cache Hits",
            metric_avg_latency: "Avg Active Latency",
            dashboard_benchmarks_title: "Provider Benchmarks",
            btn_run_benchmarks: "Benchmark Providers",

            brain_lab_title: "Brain Lab — Learning, Evaluation & Controlled Self-Dev",
            brain_tab_learning: "Self-Improvement",
            brain_tab_dev_agent: "Brain Dev Agent",
            brain_tab_self_dev: "Controlled Self-Dev",
            learning_pause_btn: "Pause Learning",
            learning_resume_btn: "Resume Learning",
            learning_delete_all: "Delete All Learning Data",
            learning_prefs_title: "Approved User Preferences",
            learning_asr_title: "Bangla / Banglish ASR Vocabulary Corrections",
            learning_workflows_title: "Saved Zero-LLM Local Workflows",
            learning_mistakes_title: "Mistake Avoidance Patterns",
            learning_suggestions_title: "Auto-Suggested Workflows & Features",
            brain_eval_btn: "Evaluate Intelligence",
            brain_sandbox_btn: "Test in Sandbox",
            self_dev_scan_btn: "Scan Bugs & Generate Proposals",
            self_dev_branch_btn: "Create Isolated Branch",
            self_dev_verify_btn: "Run Tests & Security Review",
            self_dev_perf_btn: "Compare Performance",
            self_dev_approve_btn: "Approve & Record Version",
            self_dev_approve_confirm_check: "I explicitly approve applying and recording this verified change",
            self_dev_reject_btn: "Reject",
            self_dev_versions_title: "Version History & Safe Rollback",
            self_dev_rollback_btn: "Rollback",

            settings_title: "DriveSky Settings",
            settings_save_btn: "Save & Apply Settings",
            settings_general: "General",
            settings_models: "Models & Routing",
            settings_voice: "Voice & Bangla",
            settings_safety: "Safety",
            settings_privacy: "Privacy & Local-Only",
            settings_shortcuts: "Shortcuts",
            settings_mcp: "MCP & Integrations",
            settings_about: "About & Attribution",

            onboarding_title: "Welcome to DriveSky",
            onboarding_step1: "1. Language & Model",
            onboarding_step2: "2. Privacy & Consent",
            onboarding_step3: "3. Voice & Bangla",
            onboarding_step4: "4. Practice Dry-Run",
            onboarding_consent_check: "I understand how DriveSky captures screen/accessibility data and protects passwords & local-only boundaries.",
            onboarding_next: "Next",
            onboarding_back: "Back",
            onboarding_finish: "Start Using DriveSky",
            onboarding_practice_btn: "Run Safe Dry-Run Practice",
        }
    }

    pub fn bangla() -> Self {
        Self {
            app_title: "ড্রাইভস্কাই",
            app_subtitle: "নেটিভ রাস্ট ডেস্কটপ এআই",
            nav_command: "কমান্ড",
            nav_history: "ইতিহাস",
            nav_dashboard: "পারফরম্যান্স",
            nav_brain_lab: "ব্রেইন ল্যাব",
            nav_settings: "সেটিংস",

            scope_full_screen: "সম্পূর্ণ স্ক্রিন",
            scope_private_app: "প্রাইভেট অ্যাপ",
            scope_local_only: "এয়ার-গ্যাপড লোকাল-অনলি",
            monitor_follow_active: "সক্রিয় উইন্ডো অনুসরণ করুন",
            emergency_stop_btn: "থামো (Esc Esc)",
            emergency_stop_banner: "জরুরি স্টপ চালু — সব ইনপুট ছাড়া হয়েছে এবং কাজ বন্ধ করা হয়েছে",
            elevated_warning_prefix: "অ্যাডমিন উইন্ডো ফোকাস আছে (নন-অ্যাডমিন ইনপুট ব্লকড):",
            mic_closed: "মাইক বন্ধ",
            mic_capturing: "মাইক চালু",
            mic_stalled: "মাইক আটকে আছে",
            mic_unavailable: "মাইক নেই",
            mic_error: "মাইক ত্রুটি",

            mode_dry_run: "ড্রাই-রান",
            mode_dry_run_desc: "মাউস বা কিবোর্ড না ছুঁয়েই নিরাপদে কাজের পরিকল্পনা ও প্রিভিউ দেখায়।",
            mode_background: "ব্যাকগ্রাউন্ড",
            mode_background_desc: "আপনার কার্সর মুক্ত রেখেই অ্যাপের ভেতর UIA/Accessibility দিয়ে কাজ করে।",
            mode_drive: "ড্রাইভ",
            mode_drive_desc: "নিরাপত্তা নিশ্চিতকরণ ও Esc-Esc স্টপসহ আসল মাউস ও কিবোর্ড চালায়।",
            mode_guide: "গাইড",
            mode_guide_desc: "ক্লিক বা টাইপ না করে স্ক্রিনের কন্ট্রোল দেখিয়ে ব্যাখ্যা করে।",

            prompt_placeholder: "বাংলা বা ইংরেজিতে ড্রাইভস্কাইকে নির্দেশ দিন (যেমন: 'নম্বর দেখাও', 'Chrome ওপেন করো')...",
            run_btn: "চালান",
            ptt_start: "পুশ-টু-টক",
            ptt_stop: "থামুন ও লিখুন",
            voice_continuous_on: "কন্টিনিউয়াস ভয়েস: চালু",
            voice_continuous_off: "কন্টিনিউয়াস ভয়েস: বন্ধ",
            quick_commands_label: "দ্রুত কমান্ড:",
            chip_show_numbers: ("নম্বর দেখাও", "নম্বর দেখাও"),
            chip_open_chrome: ("Chrome ওপেন করো", "আমার কম্পিউটারে Chrome ওপেন করো।"),
            chip_diagnose_screen: ("স্ক্রিন দেখো", "আমার screen দেখে বলো কী সমস্যা হয়েছে।"),
            chip_repeat_last: ("আগের কাজ আবার", "আগের কাজটা আবার করো।"),
            chip_scroll_down: ("নিচে নামো", "নিচে নামো"),

            confirm_title: "নিরাপত্তা অনুমোদন প্রয়োজন",
            confirm_hover_paused: "মাউস রাখায় কাউন্টডাউন স্থগিত আছে",
            confirm_settle_wait: "ফোকাস যাচাই হচ্ছে (৫০০মি.সে. সুরক্ষা)...",
            confirm_approve_now: "এখনই অনুমোদন দিন",
            confirm_cancel: "বাতিল [Esc]",

            answer_title: "ড্রাইভস্কাই উত্তর",
            btn_copy: "কপি",
            btn_speak: "বলুন",
            btn_stop_speaking: "কথা থামান",
            btn_dismiss: "বন্ধ করুন",
            teach_header: "ড্রাইভস্কাইকে শেখান / সংশোধন করুন (বাংলা/বাংলিশ ASR উন্নত করে):",
            teach_original_hint: "ভুল শোনা / আগের শব্দ...",
            teach_corrected_hint: "সঠিক শব্দ বা নির্দেশ...",
            teach_save_btn: "সংশোধন সংরক্ষণ",

            live_timeline_title: "চলমান কাজের ধাপসমূহ",
            numbered_controls_title: "গাইড / নম্বরযুক্ত কন্ট্রোল",
            clear_annotations_btn: "চিহ্ন মুছুন",
            click_badge_prefix: "ক্লিক #",

            history_title: "কাজের ইতিহাস ও অ্যাক্টিভিটি লগ",
            history_search_hint: "কাজ, প্রম্পট বা প্রোভাইডার খুঁজুন...",
            history_tab_tasks: "কাজসমূহ",
            history_tab_logs: "অ্যাক্টিভিটি লগ",
            history_empty: "এখনো কোনো কাজ রেকর্ড হয়নি। কমান্ড বার থেকে একটি কাজ চালালে সিক্স-ক্লক সময় দেখা যাবে।",
            history_replay_dry_run: "ড্রাই-রানে আবার চালান",
            history_save_workflow: "ওয়ার্কফ্লো হিসেবে সেভ করুন",
            history_copy_log: "লগ কপি",
            history_clear: "ইতিহাস মুছুন",
            six_clocks_title: "সিক্স-ক্লক ল্যাটেন্সি বিশ্লেষণ",

            dashboard_title: "লাইভ পারফরম্যান্স ও দক্ষতা ড্যাশবোর্ড",
            metric_ram: "ড্রাইভস্কাই র‍্যাম",
            metric_cpu: "ড্রাইভস্কাই সিপিইউ",
            metric_api_saved: "বাঁচানো এপিআই কল",
            metric_usd_saved: "আনুমানিক সাশ্রয় (USD)",
            metric_success_rate: "সফলতার হার",
            metric_failure_rate: "ব্যর্থতার হার",
            metric_instant_hit: "ইনস্ট্যান্ট কমান্ড হিট",
            metric_workflow_hit: "ওয়ার্কফ্লো ক্যাশ হিট",
            metric_avg_latency: "গড় ল্যাটেন্সি",
            dashboard_benchmarks_title: "প্রোভাইডার বেঞ্চমার্ক",
            btn_run_benchmarks: "প্রোভাইডার বেঞ্চমার্ক চালান",

            brain_lab_title: "ব্রেইন ল্যাব — স্ব-উন্নয়ন, মূল্যায়ন ও নিয়ন্ত্রিত সেলফ-ডেভ",
            brain_tab_learning: "স্ব-উন্নয়ন",
            brain_tab_dev_agent: "ব্রেইন ডেভ এজেন্ট",
            brain_tab_self_dev: "নিয়ন্ত্রিত সেলফ-ডেভ",
            learning_pause_btn: "শেখা স্থগিত করুন",
            learning_resume_btn: "শেখা চালু করুন",
            learning_delete_all: "সব শেখা ডেটা মুছুন",
            learning_prefs_title: "অনুমোদিত ব্যবহারকারীর পছন্দ",
            learning_asr_title: "বাংলা / বাংলিশ ASR শব্দ সংশোধন",
            learning_workflows_title: "সংরক্ষিত লোকাল ওয়ার্কফ্লো (০ এপিআই কল)",
            learning_mistakes_title: "ভুল এড়ানোর প্যাটার্ন",
            learning_suggestions_title: "স্বয়ংক্রিয় প্রস্তাবিত ওয়ার্কফ্লো ও ফিচার",
            brain_eval_btn: "বুদ্ধিমত্তা মূল্যায়ন করুন",
            brain_sandbox_btn: "স্যান্ডবক্সে পরীক্ষা করুন",
            self_dev_scan_btn: "বাগ স্ক্যান ও প্রস্তাব তৈরি করুন",
            self_dev_branch_btn: "আলাদা ব্রাঞ্চ তৈরি করুন",
            self_dev_verify_btn: "টেস্ট ও সিকিউরিটি রিভিউ চালান",
            self_dev_perf_btn: "পারফরম্যান্স তুলনা করুন",
            self_dev_approve_btn: "অনুমোদন ও ভার্সন রেকর্ড করুন",
            self_dev_approve_confirm_check: "আমি স্পষ্টভাবে এই যাচাইকৃত পরিবর্তনটি অনুমোদন ও রেকর্ড করছি",
            self_dev_reject_btn: "প্রত্যাখ্যান",
            self_dev_versions_title: "ভার্সন ইতিহাস ও নিরাপদ রোলব্যাক",
            self_dev_rollback_btn: "রোলব্যাক",

            settings_title: "ড্রাইভস্কাই সেটিংস",
            settings_save_btn: "সেটিংস সংরক্ষণ ও প্রয়োগ করুন",
            settings_general: "সাধারণ",
            settings_models: "মডেল ও রাউটিং",
            settings_voice: "ভয়েস ও বাংলা",
            settings_safety: "নিরাপত্তা",
            settings_privacy: "প্রাইভেসি ও লোকাল-অনলি",
            settings_shortcuts: "শর্টকাট",
            settings_mcp: "MCP ও ইন্টিগ্রেশন",
            settings_about: "পরিচিতি ও কৃতজ্ঞতা",

            onboarding_title: "ড্রাইভস্কাই-এ স্বাগতম",
            onboarding_step1: "১. ভাষা ও মডেল",
            onboarding_step2: "২. প্রাইভেসি ও সম্মতি",
            onboarding_step3: "৩. ভয়েস ও বাংলা",
            onboarding_step4: "৪. নিরাপদ ড্রাই-রান চর্চা",
            onboarding_consent_check: "আমি বুঝেছি ড্রাইভস্কাই কীভাবে স্ক্রিন/অ্যাক্সেসিবিলিটি তথ্য ব্যবহার করে এবং পাসওয়ার্ড ও লোকাল-অনলি সীমা রক্ষা করে।",
            onboarding_next: "পরবর্তী",
            onboarding_back: "পেছনে",
            onboarding_finish: "ড্রাইভস্কাই ব্যবহার শুরু করুন",
            onboarding_practice_btn: "নিরাপদ ড্রাই-রান পরীক্ষা চালান",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use drivesky_voice::contains_bengali_script;

    #[test]
    fn english_and_bangla_strings_are_complete_and_valid_unicode() {
        let en = UiStrings::for_lang(UiLanguage::English);
        let bn = UiStrings::for_lang(UiLanguage::Bangla);

        let en_fields = [
            en.app_title,
            en.nav_command,
            en.nav_history,
            en.nav_dashboard,
            en.nav_brain_lab,
            en.nav_settings,
            en.scope_full_screen,
            en.scope_local_only,
            en.emergency_stop_btn,
            en.confirm_title,
            en.settings_save_btn,
            en.onboarding_consent_check,
        ];
        for s in en_fields {
            assert!(!s.trim().is_empty(), "English UI string must not be empty");
        }

        let bn_fields = [
            bn.app_title,
            bn.app_subtitle,
            bn.nav_command,
            bn.nav_history,
            bn.nav_dashboard,
            bn.nav_brain_lab,
            bn.nav_settings,
            bn.scope_full_screen,
            bn.scope_private_app,
            bn.scope_local_only,
            bn.emergency_stop_btn,
            bn.emergency_stop_banner,
            bn.mode_dry_run,
            bn.mode_background,
            bn.mode_drive,
            bn.mode_guide,
            bn.prompt_placeholder,
            bn.confirm_title,
            bn.answer_title,
            bn.history_title,
            bn.dashboard_title,
            bn.brain_lab_title,
            bn.settings_title,
            bn.onboarding_title,
            bn.onboarding_consent_check,
            bn.chip_show_numbers.0,
            bn.chip_open_chrome.0,
            bn.chip_diagnose_screen.0,
            bn.chip_repeat_last.0,
            bn.chip_scroll_down.0,
        ];
        for s in bn_fields {
            assert!(!s.trim().is_empty(), "Bangla UI string must not be empty");
            assert!(
                contains_bengali_script(s),
                "Bangla UI string '{s}' must contain valid Bengali Unicode (U+0980..=U+09FF)"
            );
        }
    }
}
