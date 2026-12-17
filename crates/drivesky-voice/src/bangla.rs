//! Dedicated Bangladeshi Bengali (`bn-BD`) & Banglish Speech Intelligence.
//!
//! Provides curated Whisper prompts, offline Bangladeshi Bengali GGML model presets,
//! built-in + user-learned phonetic ASR normalizer, multilingual emergency stop detection,
//! and automatic natural Bangladeshi Bengali reply mirroring.

use std::path::Path;

use anyhow::Result;
use drivesky_core::UiLanguage;
use drivesky_dsl::contains_bangla_or_banglish;
use serde::{Deserialize, Serialize};

/// Curated Whisper `initial_prompt` biasing ASR toward natural Bangladeshi Bengali (`bn-BD`)
/// mixed with everyday English computer/desktop terminology (Banglish).
pub const BANGLA_TECH_WHISPER_PROMPT: &str = "আমার কম্পিউটারে Chrome ওপেন করো, এই ফাইলটা Downloads folder-এ move করে দাও, আমার screen দেখে বলো কী সমস্যা হয়েছে, আগের কাজটা আবার করো, VS Code, Terminal, Explorer, Notepad, DriveSky, scroll, click, tab, copy, paste, undo";

/// Offline Bangladeshi Bengali Whisper model preset metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BanglaOfflineModelPreset {
    pub id: String,
    pub display_name: String,
    pub huggingface_repo: String,
    pub ram_estimate_gb: f32,
    pub recommended_for: String,
    pub setup_guide: String,
}

/// Returns curated offline Bangladeshi Bengali (`bn-BD`) Whisper model presets.
pub fn bangla_offline_model_presets() -> Vec<BanglaOfflineModelPreset> {
    vec![
        BanglaOfflineModelPreset {
            id: "protiddhoni-bangla-whisper-medium-ggml".into(),
            display_name: "Protiddhoni Bangla Whisper Medium (GGML)".into(),
            huggingface_repo: "bengaliAI/tugstugi_bengaliai-asr_whisper-medium".into(),
            ram_estimate_gb: 2.2,
            recommended_for: "Best offline Bangladeshi Bengali (bn-BD) accuracy on 8–16GB RAM laptops".into(),
            setup_guide: "Convert or download GGML weights and run: whisper-server -m ggml-protiddhoni-bn-medium.bin --host 127.0.0.1 --port 8178 -l bn".into(),
        },
        BanglaOfflineModelPreset {
            id: "omikhan-bangla-asr-whisper-medium".into(),
            display_name: "OmiKhan Bangla ASR Whisper Medium".into(),
            huggingface_repo: "omikhan/bangla-asr-whisper-medium".into(),
            ram_estimate_gb: 2.2,
            recommended_for: "Strong Dhaka/Bangladeshi colloquial Bengali & Banglish dictation".into(),
            setup_guide: "Run whisper.cpp server bound to loopback: whisper-server -m ggml-omikhan-bn-medium.bin --host 127.0.0.1 --port 8178 -l bn".into(),
        },
        BanglaOfflineModelPreset {
            id: "whisper-large-v3-turbo".into(),
            display_name: "Whisper Large-v3-Turbo (Multilingual + Banglish)".into(),
            huggingface_repo: "ggerganov/whisper.cpp (ggml-large-v3-turbo-q5_0.bin)".into(),
            ram_estimate_gb: 1.8,
            recommended_for: "Seamless code-switching between Bangladeshi Bengali and English tech terms".into(),
            setup_guide: "Download ggml-large-v3-turbo-q5_0.bin and launch: whisper-server -m ggml-large-v3-turbo-q5_0.bin --host 127.0.0.1 --port 8178".into(),
        },
        BanglaOfflineModelPreset {
            id: "whisper-small".into(),
            display_name: "Whisper Small (Fast CPU-Only)".into(),
            huggingface_repo: "ggerganov/whisper.cpp (ggml-small-q5_1.bin)".into(),
            ram_estimate_gb: 0.6,
            recommended_for: "Ultra-lightweight CPU-only offline fallback for low-RAM PCs".into(),
            setup_guide: "Download ggml-small-q5_1.bin and launch: whisper-server -m ggml-small-q5_1.bin --host 127.0.0.1 --port 8178".into(),
        },
    ]
}

/// A single ASR correction rule (built-in or learned from user corrections).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BanglaCorrectionRule {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub case_insensitive: bool,
}

/// Normalizes Bangladeshi Bengali & Banglish ASR output using built-in phonetic fixes
/// plus persistent user-learned correction rules.
#[derive(Debug, Clone)]
pub struct BanglaNormalizer {
    builtin_rules: Vec<BanglaCorrectionRule>,
    user_rules: Vec<BanglaCorrectionRule>,
}

impl Default for BanglaNormalizer {
    fn default() -> Self {
        Self::new()
    }
}

impl BanglaNormalizer {
    pub fn new() -> Self {
        let builtin = [
            // Longer phrases first so specific matches win before single-word fixes.
            ("ডাউনলোডস ফোল্ডার", "Downloads folder", false),
            ("ডাউনলোড ফোল্ডার", "Downloads folder", false),
            ("ভিএস কোড", "VS Code", false),
            ("ভি এস কোড", "VS Code", false),
            ("ভিস কোড", "VS Code", false),
            ("ফাইল এক্সপ্লোরার", "File Explorer", false),
            ("গুগল ক্রোম", "Google Chrome", false),
            ("গুগল ক্রম", "Google Chrome", false),
            ("ক্রোম", "Chrome", false),
            ("ক্রম", "Chrome", false),
            ("স্ক্রিন", "screen", false),
            ("নোটপ্যাড", "Notepad", false),
            ("টার্মিনাল", "Terminal", false),
            ("এক্সপ্লোরার", "Explorer", false),
            ("ড্রাইভস্কাই", "DriveSky", false),
            ("ড্রাইভ স্কাই", "DriveSky", false),
            ("ক্যালকুলেটর", "Calculator", false),
            ("ফায়ারফক্স", "Firefox", false),
            ("ফায়ারফক্স", "Firefox", false),
            ("ইউটিউব", "YouTube", false),
            ("গিটহাব", "GitHub", false),
            ("ডাউনলোডস", "Downloads", false),
            ("ডকুমেন্টস", "Documents", false),
            ("ডেস্কটপ", "Desktop", false),
            ("সেটিংস", "Settings", false),
            // Common Romanized Banglish typos
            ("vs code", "VS Code", true),
            ("krome", "Chrome", true),
            ("chrom", "Chrome", true),
            ("notpad", "Notepad", true),
            ("drivesky", "DriveSky", true),
        ];

        let builtin_rules = builtin
            .into_iter()
            .map(|(from, to, ci)| BanglaCorrectionRule {
                from: from.to_string(),
                to: to.to_string(),
                case_insensitive: ci,
            })
            .collect();

        Self {
            builtin_rules,
            user_rules: Vec::new(),
        }
    }

    pub fn with_user_rules(mut self, rules: Vec<BanglaCorrectionRule>) -> Self {
        self.user_rules = rules;
        self
    }

    pub fn add_user_rule(&mut self, from: impl Into<String>, to: impl Into<String>) {
        let from = from.into().trim().to_string();
        let to = to.into().trim().to_string();
        if from.is_empty() || to.is_empty() || from == to {
            return;
        }
        let case_insensitive = from.is_ascii();
        if let Some(existing) = self.user_rules.iter_mut().find(|r| r.from == from) {
            existing.to = to;
        } else {
            self.user_rules.push(BanglaCorrectionRule {
                from,
                to,
                case_insensitive,
            });
        }
    }

    pub fn user_rules(&self) -> &[BanglaCorrectionRule] {
        &self.user_rules
    }

    pub fn load_user_rules(&mut self, path: &Path) -> Result<()> {
        if !path.exists() {
            return Ok(());
        }
        let raw = std::fs::read_to_string(path)?;
        let rules: Vec<BanglaCorrectionRule> = serde_json::from_str(&raw)?;
        self.user_rules = rules;
        Ok(())
    }

    pub fn save_user_rules(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let serialized = serde_json::to_string_pretty(&self.user_rules)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serialized)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Applies user-learned rules first (highest priority), followed by built-in
    /// Bangladeshi Bengali / Banglish phonetic rules.
    pub fn normalize(&self, input: &str) -> String {
        let mut out = input.trim().to_string();
        if out.is_empty() {
            return out;
        }
        // Apply user rules longest-first so user overrides take precedence.
        let mut user_sorted = self.user_rules.clone();
        user_sorted.sort_by(|a, b| b.from.len().cmp(&a.from.len()));
        for rule in &user_sorted {
            out = apply_rule(&out, rule);
        }
        for rule in &self.builtin_rules {
            out = apply_rule(&out, rule);
        }
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

fn apply_rule(text: &str, rule: &BanglaCorrectionRule) -> String {
    if rule.from.is_empty() {
        return text.to_string();
    }
    if !rule.case_insensitive {
        return text.replace(&rule.from, &rule.to);
    }

    // Case-insensitive whole-word replacement for ASCII rules (avoids corrupting substrings like "chrome" -> "Chrome" inside "chromium").
    let lower_text = text.to_ascii_lowercase();
    let lower_from = rule.from.to_ascii_lowercase();
    let mut result = String::with_capacity(text.len());
    let mut cursor = 0usize;

    while let Some(rel) = lower_text[cursor..].find(&lower_from) {
        let start = cursor + rel;
        let end = start + lower_from.len();
        let left_ok = start == 0
            || !text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        let right_ok = end >= text.len()
            || !text[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());

        result.push_str(&text[cursor..start]);
        if left_ok && right_ok {
            result.push_str(&rule.to);
        } else {
            result.push_str(&text[start..end]);
        }
        cursor = end;
    }
    result.push_str(&text[cursor..]);
    result
}

/// Multilingual emergency stop phrase detection across English, Bangladeshi Bengali & Banglish,
/// Spanish, French, German, Hindi, Urdu, Arabic, Chinese, Japanese, Korean, and Russian.
pub fn is_stop_phrase(text: &str) -> bool {
    let cleaned = text
        .trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '.' | ',' | '!' | '?' | ';' | ':' | '।' | '。' | '！' | '？' | '"' | '\''
            )
        })
        .trim();
    if cleaned.is_empty() {
        return false;
    }
    let lower = cleaned.to_lowercase();

    // Direct exact match for short emergency stop utterances.
    const EXACT_STOPS: &[&str] = &[
        // English
        "stop",
        "stop it",
        "stop now",
        "stop everything",
        "halt",
        "abort",
        "cancel",
        "cancel that",
        "freeze",
        "emergency stop",
        // Bangladeshi Bengali & Banglish
        "থামো",
        "থাম",
        "থামান",
        "থামেন",
        "থামুন",
        "এখনই থামো",
        "বন্ধ করো",
        "বন্ধ কর",
        "বন্ধ করেন",
        "বন্ধ করুন",
        "বাতিল করো",
        "বাতিল কর",
        "বাতিল করেন",
        "ক্যানসেল",
        "ক্যান্সেল",
        "স্টপ",
        "স্টপ করো",
        "thamo",
        "tham",
        "thaman",
        "bondho koro",
        "bondho kor",
        "bandho koro",
        "batil koro",
        "cancel koro",
        "stop koro",
        // Spanish
        "para",
        "parar",
        "detente",
        "detener",
        "alto",
        "cancelar",
        // French
        "arrête",
        "arrete",
        "arrêtez",
        "arretez",
        "stoppe",
        "annuler",
        // German
        "stopp",
        "stoppen",
        "anhalten",
        "abbrechen",
        // Hindi & Hinglish
        "रुको",
        "रुक जाओ",
        "बंद करो",
        "रद्द करो",
        "ruko",
        "ruk jao",
        "band karo",
        // Urdu & Roman Urdu
        "رکو",
        "رک جاؤ",
        "بند کرو",
        "منسوخ کرو",
        // Arabic
        "توقف",
        "قف",
        "إلغاء",
        "الغاء",
        // Chinese
        "停止",
        "停下",
        "停",
        "别动",
        "取消",
        // Japanese
        "止めて",
        "止まって",
        "ストップ",
        "キャンセル",
        // Korean
        "멈춰",
        "멈춰줘",
        "중지",
        "정지",
        "취소",
        // Russian
        "стоп",
        "стой",
        "остановись",
        "остановить",
        "отмена",
    ];

    if EXACT_STOPS.contains(&lower.as_str()) {
        return true;
    }

    // Also allow polite prefix + exact stop phrase like "please stop" or "দয়া করে থামো".
    for prefix in [
        "please ",
        "drivesky ",
        "hey drivesky ",
        "দয়া করে ",
        "দয়া করে ",
        "প্লিজ ",
        "একটু ",
    ] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if EXACT_STOPS.contains(&rest.trim()) {
                return true;
            }
        }
    }

    false
}

/// Alias for [`BANGLA_TECH_WHISPER_PROMPT`].
pub const BANGLA_TECH_INITIAL_PROMPT: &str = BANGLA_TECH_WHISPER_PROMPT;

/// Returns `true` if `text` contains any Bengali script Unicode character (`U+0980..=U+09FF`).
pub fn contains_bengali_script(text: &str) -> bool {
    text.chars().any(|c| ('\u{0980}'..='\u{09FF}').contains(&c))
}

/// Returns `true` if `text` is Bangladeshi Bengali or Banglish intent.
pub fn is_bangla_intent(text: &str) -> bool {
    contains_bengali_script(text) || contains_bangla_or_banglish(text)
}

/// Alias for [`is_stop_phrase`] supporting English, Bangladeshi Bengali/Banglish, and 10+ other languages.
pub fn is_multilingual_stop_word(text: &str) -> bool {
    is_stop_phrase(text)
}

/// Detects natural Bangladeshi Bengali, Banglish, or English "repeat last task" commands:
/// e.g. `"আগের কাজটা আবার করো"`, `"আগের কাজ আবার করো"`, `"আবার করো"`, `"repeat last task"`, `"do that again"`.
pub fn is_repeat_last_task_command(text: &str) -> bool {
    let cleaned = text
        .trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '.' | ',' | '!' | '?' | ';' | ':' | '।' | '"' | '\''
            )
        })
        .trim();
    if cleaned.is_empty() {
        return false;
    }
    let lower = cleaned.to_lowercase();
    const PATTERNS: &[&str] = &[
        "আগের কাজটা আবার করো",
        "আগের কাজটা আবার কর",
        "আগের কাজটা আবার করেন",
        "আগের কাজটা আবার করুন",
        "আগের কাজ আবার করো",
        "আগের কাজ আবার কর",
        "আবার করো",
        "আবার কর",
        "আগেরটা আবার করো",
        "আগের টাস্ক আবার করো",
        "ager kajta abar koro",
        "ager kaj abar koro",
        "ager kajta abar kor",
        "abar koro",
        "repeat last task",
        "repeat the last task",
        "run last task again",
        "do that again",
        "do it again",
        "replay last task",
    ];
    PATTERNS.iter().any(|p| lower == *p || lower.contains(p))
}

/// Extracts an application name from natural Bangladeshi Bengali / Banglish open commands such as:
/// - `"আমার কম্পিউটারে Chrome ওপেন করো।"` -> `Some("Chrome")`
/// - `"Chrome খোলো"` -> `Some("Chrome")`
/// - `"Notepad ওপেন করে দাও"` -> `Some("Notepad")`
/// - `"Calculator চালু করো"` -> `Some("Calculator")`
/// - `"আমার কম্পিউটারে ক্রোম ওপেন করো"` -> `Some("Chrome")`
pub fn extract_bangla_open_app(text: &str) -> Option<String> {
    let normalizer = BanglaNormalizer::new();
    let normalized = normalizer.normalize(text);
    let cleaned = normalized
        .trim()
        .trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ':' | '।' | '"' | '\''))
        .trim();
    if cleaned.is_empty() {
        return None;
    }

    // Strip common Bangladeshi Bengali / Banglish leading phrases.
    let mut candidate = cleaned;
    for prefix in [
        "আমার কম্পিউটারে ",
        "আমার পিসিতে ",
        "কম্পিউটারে ",
        "পিসিতে ",
        "দয়া করে ",
        "দয়া করে ",
        "প্লিজ ",
        "একটু ",
        "amar computere ",
        "amar kompiutare ",
        "amar pc te ",
        "amar pc-te ",
        "please ",
    ] {
        if let Some(rest) = strip_prefix_ci(candidate, prefix) {
            candidate = rest.trim();
        }
    }

    // Match trailing Bengali / Banglish "open" verbs.
    for suffix in [
        " ওপেন করে দাও",
        " ওপেন করে দেন",
        " ওপেন করে দিন",
        " ওপেন করো",
        " ওপেন কর",
        " ওপেন করেন",
        " ওপেন করুন",
        " খুলে দাও",
        " খুলে দেন",
        " খুলে দিন",
        " খোলো",
        " খোল",
        " খুলো",
        " খুলুন",
        " চালু করে দাও",
        " চালু করো",
        " চালু কর",
        " চালু করুন",
        " open kore dao",
        " open koro",
        " open kor",
        " khule dao",
        " kholo",
        " chalu koro",
    ] {
        if let Some(rest) = strip_suffix_ci(candidate, suffix) {
            let app = rest
                .trim()
                .trim_end_matches(" অ্যাপটা")
                .trim_end_matches(" অ্যাপ")
                .trim_end_matches(" app")
                .trim_end_matches(" টা")
                .trim();
            if !app.is_empty() && app.split_whitespace().count() <= 4 {
                return Some(normalizer.normalize(app));
            }
        }
    }

    None
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_ascii() {
        if text.len() >= prefix.len() && text.is_char_boundary(prefix.len()) {
            if text[..prefix.len()].eq_ignore_ascii_case(prefix) {
                return Some(&text[prefix.len()..]);
            }
        }
        None
    } else {
        text.strip_prefix(prefix)
    }
}

fn strip_suffix_ci<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    if suffix.is_ascii() {
        if text.len() >= suffix.len() {
            let split = text.len() - suffix.len();
            if text.is_char_boundary(split) && text[split..].eq_ignore_ascii_case(suffix) {
                return Some(&text[..split]);
            }
        }
        None
    } else {
        text.strip_suffix(suffix)
    }
}

/// Returns `true` when DriveSky should reply in natural Bangladeshi Bengali (`bn-BD`):
/// - Always `true` when `user_text` contains Bengali script or Banglish words (automatic mirroring!),
/// - `true` when `voice_lang` is explicitly set to Bengali (`bn`, `bn-BD`, `bangla`, `bengali`),
/// - `true` when `ui_lang == UiLanguage::Bangla` and `voice_lang` is not explicitly English.
pub fn should_reply_in_bangla(user_text: &str, ui_lang: UiLanguage, voice_lang: &str) -> bool {
    if contains_bangla_or_banglish(user_text) {
        return true;
    }
    let lang = voice_lang.trim().to_ascii_lowercase();
    if lang == "bn"
        || lang.starts_with("bn-")
        || lang.starts_with("bn_")
        || lang == "bangla"
        || lang == "bengali"
    {
        return true;
    }
    if lang == "en" || lang.starts_with("en-") || lang.starts_with("en_") {
        return false;
    }
    ui_lang == UiLanguage::Bangla
}
