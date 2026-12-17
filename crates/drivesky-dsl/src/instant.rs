use std::sync::OnceLock;

use regex::Regex;

use crate::commands::{Command, MouseButton, OpenTarget, validate_open_target};
use crate::parser::normalize_smart_quotes;

/// Window (in milliseconds) within which "again" / "a little more" repeats the last scroll.
pub const SCROLL_REPEAT_WINDOW_MS: u64 = 15_000;
/// Pixels per standard scroll notch.
pub const SCROLL_NOTCH_PX: i32 = 120;
/// Default scroll step (3 notches = 360px).
pub const SCROLL_DEFAULT_PX: i32 = 360;
/// Standard page scroll step (6 notches = 720px).
pub const SCROLL_PAGE_PX: i32 = 720;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastScroll {
    pub dx: i32,
    pub dy: i32,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct InstantContext {
    pub active_app: Option<String>,
    pub cursor: Option<(i32, i32)>,
    pub last_scroll: Option<LastScroll>,
    pub now_ms: u64,
    pub is_macos: bool,
}

impl InstantContext {
    pub fn primary_mod(&self) -> &'static str {
        if self.is_macos { "cmd" } else { "ctrl" }
    }

    pub fn active_app_allows_browser_shortcuts(&self) -> bool {
        match self.active_app.as_deref() {
            None => true,
            Some(app) if app.trim().is_empty() => true,
            Some(app) => is_browser(app),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstantMatch {
    pub commands: Vec<Command>,
    pub summary: String,
    pub language: &'static str,
    pub scroll_delta: Option<(i32, i32)>,
}

/// Recognizes 24+ desktop web browsers across Windows, macOS, and Linux,
/// including Tor Browser and Mullvad Browser (fixes Freefall #1084).
pub fn is_browser(app: &str) -> bool {
    let cleaned = app
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .trim_end_matches(".app")
        .trim()
        .to_string();

    if cleaned.is_empty() {
        return false;
    }

    const BROWSERS: &[&str] = &[
        "chrome",
        "google chrome",
        "google-chrome",
        "chromium",
        "msedge",
        "edge",
        "microsoft edge",
        "firefox",
        "mozilla firefox",
        "firefox developer edition",
        "firefox nightly",
        "brave",
        "brave browser",
        "safari",
        "safari technology preview",
        "opera",
        "opera gx",
        "vivaldi",
        "arc",
        "zen",
        "zen browser",
        "tor",
        "tor browser",
        "mullvad",
        "mullvad browser",
        "waterfox",
        "librewolf",
        "floorp",
        "pale moon",
        "palemoon",
        "duckduckgo",
        "duckduckgo browser",
        "orion",
        "sigmaos",
        "sidekick",
        "thorium",
        "ungoogled-chromium",
        "ungoogled chromium",
        "yandex",
        "yandex browser",
        "samsung internet",
        "epiphany",
        "gnome web",
        "falkon",
        "midori",
        "qutebrowser",
        "ladybird",
        "dia",
        "comet",
        "helium",
    ];

    BROWSERS
        .iter()
        .any(|&b| cleaned == b || cleaned.ends_with(&format!(" {b}")) || cleaned.starts_with(&format!("{b} ")))
}

/// Negation guard (fixes Freefall #1017): returns `true` when an utterance contains negation
/// outside quoted text (e.g. "don't scroll down, click X", "scroll down, not up",
/// "不要向下滚动", "niche scroll korba na", "neeche scroll mat karo", "no bajar").
pub fn has_negation_guard(utterance: &str) -> bool {
    static LATIN_NEG_RE: OnceLock<Option<Regex>> = OnceLock::new();

    let normalized = normalize_smart_quotes(utterance);
    let outside_quotes = strip_quoted_segments(&normalized);
    let lower = outside_quotes.to_ascii_lowercase();

    // CJK script negations (Chinese does not separate words with whitespace).
    const CJK_NEGATIONS: &[&str] = &["不要", "别", "別", "不用", "不是"];
    if CJK_NEGATIONS.iter().any(|tok| outside_quotes.contains(tok)) {
        return true;
    }

    // Space-delimited South Asian script negation words (prevents false matches on
    // words like Bangla "নাম্বার" / "নামো" which start with "না").
    const INDIC_NEGATION_WORDS: &[&str] = &[
        "না",
        "নয়",
        "নয়",
        "मत",
        "नहीं",
        "नही",
        "مت",
        "نہیں",
        "نہ",
    ];
    for word in outside_quotes.split_whitespace() {
        let cleaned = word.trim_matches(|c: char| {
            matches!(c, '.' | ',' | '!' | '?' | ';' | ':' | '।' | '،' | '؟')
        });
        if INDIC_NEGATION_WORDS.contains(&cleaned) {
            return true;
        }
    }

    // Word-boundary Latin/Romanized negation tokens (avoids false positives on "notun", "nova", "notepad").
    if let Some(re) = LATIN_NEG_RE
        .get_or_init(|| {
            Regex::new(
                r"(?i)\b(don't|dont|do\s+not|doesn't|doesnt|didn't|didnt|never|not|no|não|nao|mat|nahi|nahin|na|naa|korba\s+na|koro\s+na|karo\s+na|stop)\b",
            )
            .ok()
        })
        .as_ref()
    {
        if re.is_match(&lower) {
            return true;
        }
    }

    false
}

fn strip_quoted_segments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut quote: Option<char> = None;
    for ch in s.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Zero-LLM multilingual instant command matcher.
///
/// Returns `None` when the utterance is negated, multi-step/complex, or requires visual reasoning
/// so the LLM planner handles it cleanly.
pub fn match_instant(utterance: &str, ctx: &InstantContext) -> Option<InstantMatch> {
    let trimmed = utterance.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 240 {
        return None;
    }

    // Hard negation guard (Freefall #1017).
    if has_negation_guard(trimmed) {
        return None;
    }

    // 1. Quoted `type` command (supports straight AND curly quotes, fixing Freefall #1092).
    if let Some(m) = match_type_quoted(trimmed) {
        return Some(m);
    }

    let normalized = normalize_utterance(trimmed);
    if normalized.is_empty() {
        return None;
    }

    // Avoid firing instant commands on compound multi-action sentences like "scroll down and click submit".
    if looks_like_multi_clause(&normalized) {
        return None;
    }

    // 2. Task repeat & OpenSky visual control numbering instant commands
    //    (e.g. "আগের কাজটা আবার করো।", "repeat last task", "show numbers", "click 2", "২ নম্বর ক্লিক করো").
    if let Some(m) = match_task_and_numbering_commands(&normalized) {
        return Some(m);
    }

    // 3. 15-second scroll repeat (`again`, `a little more`, etc.).
    if let Some(m) = match_scroll_repeat(&normalized, ctx) {
        return Some(m);
    }

    // 4. Scroll commands (English, Spanish, Bangla/Banglish, Hindi/Hinglish, Urdu/Roman Urdu, PT-BR, Chinese).
    if let Some(m) = match_scroll(&normalized, ctx) {
        return Some(m);
    }

    // 5. Explicit key chord (`press ctrl+c`, `hit enter`).
    if let Some(m) = match_press_chord(&normalized) {
        return Some(m);
    }

    // 6. Click / Double-click / Right-click at cursor.
    if let Some(m) = match_cursor_click(&normalized, ctx) {
        return Some(m);
    }

    // 7. Browser & universal multilingual shortcuts (new tab, next/prev tab, back/forward, reload, undo/redo, zoom, copy/paste).
    if let Some(m) = match_shortcuts(&normalized, ctx) {
        return Some(m);
    }

    // 8. Open app or domain (`open chrome`, `আমার কম্পিউটারে Chrome ওপেন করো।`, `open github.com`, `打开 spotify`).
    if let Some(m) = match_open(trimmed, &normalized) {
        return Some(m);
    }

    None
}

/// Detects whether `text` contains Bengali script (`U+0980..=U+09FF`) or natural Bangladeshi Banglish
/// vocabulary so the voice and brain layers can automatically mirror natural `bn-BD` replies.
pub fn contains_bangla_or_banglish(text: &str) -> bool {
    if text.chars().any(|c| ('\u{0980}'..='\u{09FF}').contains(&c)) {
        return true;
    }

    static BANGLISH_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let lower = text.to_ascii_lowercase();
    if let Some(re) = BANGLISH_RE
        .get_or_init(|| {
            Regex::new(
                r"\b(koro|korun|korba|kore|kholo|khule|dekhao|dekhan|niche|upore|notun|pichone|samne|porer|ager|namo|utho|likho|amar|tomar|ektu|abar|arekto|kajta|chalu|bondho|nombor|doya|dhonnobad|kemon|bhalo|tumi|ekhane|okhane|kothay)\b",
            )
            .ok()
        })
        .as_ref()
    {
        if re.is_match(&lower) {
            return true;
        }
    }

    const BANGLISH_PHRASES: &[&str] = &[
        "jao ",
        " jao",
        "kore dao",
        "khule dao",
        "open koro",
        "scroll koro",
        "reload koro",
        "undo koro",
        "click koro",
        "number dekhao",
        "ager kaj",
    ];
    BANGLISH_PHRASES.iter().any(|p| lower.contains(p))
}

fn bengali_digit_to_ascii(ch: char) -> Option<char> {
    match ch {
        '০' => Some('0'),
        '১' => Some('1'),
        '২' => Some('2'),
        '৩' => Some('3'),
        '৪' => Some('4'),
        '৫' => Some('5'),
        '৬' => Some('6'),
        '৭' => Some('7'),
        '৮' => Some('8'),
        '৯' => Some('9'),
        c if c.is_ascii_digit() => Some(c),
        _ => None,
    }
}

fn parse_ascii_or_bengali_u32(raw: &str) -> Option<u32> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.is_empty() {
        return None;
    }
    let mut ascii = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        ascii.push(bengali_digit_to_ascii(ch)?);
    }
    ascii.parse::<u32>().ok()
}

fn strip_polite_bn_prefixes(s: &str) -> &str {
    let mut cur = s.trim();
    const PREFIXES: &[&str] = &[
        "দয়া করে ",
        "দয়া করে ",
        "অনুগ্রহ করে ",
        "প্লিজ ",
        "একটু ",
        "আমার কম্পিউটারে ",
        "আমার পিসিতে ",
        "আমার ল্যাপটপে ",
        "কম্পিউটারে ",
        "পিসিতে ",
        "doya kore ",
        "please ",
        "ektu ",
        "amar computere ",
        "amar computer e ",
        "amar pc te ",
        "amar laptop e ",
    ];
    loop {
        let mut matched = false;
        let cur_lower = cur.to_lowercase();
        for &pref in PREFIXES {
            if cur_lower.starts_with(pref) {
                let skip_bytes: usize = cur
                    .chars()
                    .take(pref.chars().count())
                    .map(char::len_utf8)
                    .sum();
                cur = cur[skip_bytes..].trim();
                matched = true;
                break;
            }
        }
        if !matched {
            break;
        }
    }
    cur
}

fn match_task_and_numbering_commands(normalized: &str) -> Option<InstantMatch> {
    let stripped = strip_polite_bn_prefixes(normalized);

    // 1. Repeat last task (English + Bangladeshi Bengali + Banglish).
    if let Some(lang) = match stripped {
        "repeat last task" | "run last task again" | "repeat previous task" | "do that again" => {
            Some("en")
        }
        "আগের কাজটা আবার করো"
        | "আগের কাজটা আবার করেন"
        | "আগের কাজটা আবার কর"
        | "আগের কাজ আবার করো"
        | "আগের কাজ আবার করেন"
        | "আবার করো"
        | "আবার করেন"
        | "আবার কর"
        | "আবার চালাও"
        | "ager kajta abar koro"
        | "ager kaj abar koro"
        | "abar koro" => Some("bn"),
        _ => None,
    } {
        return Some(InstantMatch {
            commands: vec![Command::TaskOp {
                op: "repeat_last".into(),
                arg: None,
            }],
            summary: "Repeat last task".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // 2. OpenSky-inspired visual control numbering overlay (`show numbers` / `নম্বর দেখাও` / `সংখ্যা দেখাও`).
    if let Some(lang) = match stripped {
        "show numbers" | "show control numbers" | "show element numbers" | "number elements" => {
            Some("en")
        }
        "নম্বর দেখাও"
        | "নম্বর দেখান"
        | "সংখ্যা দেখাও"
        | "সংখ্যা দেখান"
        | "নাম্বার দেখাও"
        | "নাম্বার দেখান"
        | "নম্বরগুলো দেখাও"
        | "number dekhao"
        | "numbers dekhao"
        | "nombor dekhao" => Some("bn"),
        _ => None,
    } {
        return Some(InstantMatch {
            commands: vec![Command::TaskOp {
                op: "show_numbers".into(),
                arg: None,
            }],
            summary: "Show visual control numbers".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    if let Some(lang) = match stripped {
        "hide numbers" | "hide control numbers" => Some("en"),
        "নম্বর লুকাও" | "সংখ্যা লুকাও" | "নাম্বার লুকাও" | "number lukao" => Some("bn"),
        _ => None,
    } {
        return Some(InstantMatch {
            commands: vec![Command::TaskOp {
                op: "hide_numbers".into(),
                arg: None,
            }],
            summary: "Hide visual control numbers".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // 3. Numbered element click (`click 2`, `click #2`, `click number 2`, `২ নম্বর ক্লিক করো`, `2 নম্বর ক্লিক করো`).
    if let Some(rest) = stripped
        .strip_prefix("click number ")
        .or_else(|| stripped.strip_prefix("click element "))
        .or_else(|| stripped.strip_prefix("click "))
        .or_else(|| stripped.strip_prefix("select number "))
    {
        if let Some(index) = parse_ascii_or_bengali_u32(rest) {
            return Some(InstantMatch {
                commands: vec![Command::ElPress { index }],
                summary: format!("Click numbered element #{index}"),
                language: "en",
                scroll_delta: None,
            });
        }
    }

    // Bengali / Banglish numbered click suffixes:
    // e.g. "২ নম্বর ক্লিক করো", "2 নম্বর ক্লিক করো", "২ নম্বরে ক্লিক করো", "২ নাম্বার ক্লিক করো", "2 number click koro".
    const BN_CLICK_SUFFIXES: &[&str] = &[
        " নম্বর ক্লিক করো",
        " নম্বর ক্লিক করেন",
        " নম্বর ক্লিক কর",
        " নম্বরে ক্লিক করো",
        " নম্বরে ক্লিক করেন",
        " নাম্বার ক্লিক করো",
        " নাম্বার ক্লিক করেন",
        " নাম্বারে ক্লিক করো",
        " সংখ্যা ক্লিক করো",
        " ক্লিক করো",
        " ক্লিক করেন",
        " number click koro",
        " nombor click koro",
        " click koro",
    ];
    for &suffix in BN_CLICK_SUFFIXES {
        if let Some(prefix) = stripped.strip_suffix(suffix) {
            if let Some(index) = parse_ascii_or_bengali_u32(prefix) {
                return Some(InstantMatch {
                    commands: vec![Command::ElPress { index }],
                    summary: format!("Click numbered element #{index}"),
                    language: "bn",
                    scroll_delta: None,
                });
            }
        }
    }

    None
}

fn normalize_utterance(raw: &str) -> String {
    let q = normalize_smart_quotes(raw);
    let cleaned = q
        .trim()
        .trim_end_matches(['.', '!', '?', '।', '。', '！', '？'])
        .trim();
    cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn looks_like_multi_clause(normalized: &str) -> bool {
    // Allow "press ctrl and c" or short phrases; block compound instructions with action conjunctions.
    let conjunctions = [" and then ", " then ", ", ", "; ", " then click", " and click", " and type", " and open"];
    conjunctions.iter().any(|c| normalized.contains(c))
}

fn match_type_quoted(raw: &str) -> Option<InstantMatch> {
    let normalized = normalize_smart_quotes(raw).trim().to_string();
    let lower = normalized.to_lowercase();

    let prefixes: &[(&str, &str)] = &[
        ("type ", "en"),
        ("escribir ", "es"),
        ("escribe ", "es"),
        ("digitar ", "pt-br"),
        ("digite ", "pt-br"),
        ("likho ", "bn"),
        ("লিখো ", "bn"),
        ("टाइप करो ", "hi"),
        ("输入 ", "zh"),
        ("输入", "zh"),
    ];

    for &(prefix, lang) in prefixes {
        if lower.starts_with(prefix) {
            let rest = normalized[prefix.len()..].trim();
            if let Some(extracted) = extract_exact_quoted_string(rest) {
                if extracted.is_empty() {
                    return None;
                }
                return Some(InstantMatch {
                    commands: vec![Command::TypeText {
                        text: extracted.clone(),
                    }],
                    summary: format!("Type \"{extracted}\""),
                    language: lang,
                    scroll_delta: None,
                });
            }
        }
    }
    None
}

fn extract_exact_quoted_string(s: &str) -> Option<String> {
    let mut chars = s.chars();
    let open = chars.next()?;
    if open != '"' && open != '\'' {
        return None;
    }
    let trimmed = s.trim_end_matches(['.', '!', '?']);
    if !trimmed.ends_with(open) || trimmed.len() < 2 {
        return None;
    }
    let inner = &trimmed[open.len_utf8()..trimmed.len() - open.len_utf8()];
    // Ensure there isn't a second unrelated clause after an earlier closing quote.
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
        } else if ch == open {
            return None;
        }
    }
    Some(inner.to_string())
}

fn match_scroll_repeat(normalized: &str, ctx: &InstantContext) -> Option<InstantMatch> {
    let last = ctx.last_scroll?;
    if ctx.now_ms.saturating_sub(last.timestamp_ms) > SCROLL_REPEAT_WINDOW_MS {
        return None;
    }

    let (scale, lang): (f64, &'static str) = match normalized {
        "again" | "scroll again" | "more" | "keep scrolling" => (1.0, "en"),
        "a little more" | "little more" | "bit more" | "slightly more" => (0.5, "en"),
        "a lot more" | "much more" => (2.0, "en"),
        "otra vez" | "más" | "mas" => (1.0, "es"),
        "un poco más" | "un poco mas" => (0.5, "es"),
        "abar" | "আবার" | "arekto" | "আরেকটু" => (0.75, "bn"),
        "phir se" | "aur" | "और" | "پھر سے" => (1.0, "hi"),
        "de novo" | "mais" => (1.0, "pt-br"),
        "mais um pouco" => (0.5, "pt-br"),
        "继续滚" | "再来" => (1.0, "zh"),
        "再来一点" | "再滚一点" => (0.5, "zh"),
        _ => return None,
    };

    let dx = ((last.dx as f64) * scale).round() as i32;
    let dy = ((last.dy as f64) * scale).round() as i32;
    if dx == 0 && dy == 0 {
        return None;
    }
    let (cx, cy) = ctx.cursor.unwrap_or((640, 360));
    Some(InstantMatch {
        commands: vec![Command::Scroll { x: cx, y: cy, dx, dy }],
        summary: format!("Repeat scroll ({dx}, {dy})"),
        language: lang,
        scroll_delta: Some((dx, dy)),
    })
}

fn match_scroll(normalized: &str, ctx: &InstantContext) -> Option<InstantMatch> {
    let (dir_x, dir_y, base_px, lang): (i32, i32, i32, &'static str) =
        // English
        if normalized == "page down" || normalized == "scroll page down" || normalized == "next page" {
            (0, 1, SCROLL_PAGE_PX, "en")
        } else if normalized == "page up" || normalized == "scroll page up" || normalized == "previous page" || normalized == "prev page" {
            (0, -1, SCROLL_PAGE_PX, "en")
        } else if normalized.starts_with("scroll down") || normalized == "go down" {
            (0, 1, parse_scroll_magnitude(normalized, SCROLL_DEFAULT_PX), "en")
        } else if normalized.starts_with("scroll up") || normalized == "go up" {
            (0, -1, parse_scroll_magnitude(normalized, SCROLL_DEFAULT_PX), "en")
        } else if normalized.starts_with("scroll right") {
            (1, 0, parse_scroll_magnitude(normalized, SCROLL_DEFAULT_PX), "en")
        } else if normalized.starts_with("scroll left") {
            (-1, 0, parse_scroll_magnitude(normalized, SCROLL_DEFAULT_PX), "en")
        }
        // Spanish
        else if matches!(
            normalized,
            "baja" | "bajar" | "desplazar abajo" | "desplazar hacia abajo" | "baja la página" | "baja la pagina"
        ) {
            (0, 1, SCROLL_DEFAULT_PX, "es")
        } else if matches!(normalized, "página abajo" | "pagina abajo") {
            (0, 1, SCROLL_PAGE_PX, "es")
        } else if matches!(
            normalized,
            "sube" | "subir" | "desplazar arriba" | "desplazar hacia arriba" | "sube la página" | "sube la pagina"
        ) {
            (0, -1, SCROLL_DEFAULT_PX, "es")
        } else if matches!(normalized, "página arriba" | "pagina arriba") {
            (0, -1, SCROLL_PAGE_PX, "es")
        }
        // Bangla & Roman Bangla / Banglish (#1063)
        else if matches!(
            normalized,
            "niche scroll koro"
                | "niche scroll"
                | "niche namo"
                | "niche jao"
                | "নিচে স্ক্রল করো"
                | "নিচে স্ক্রল কর"
                | "নিচে স্ক্রল"
                | "নিচে যাও"
                | "নিচে নামো"
        ) {
            (0, 1, SCROLL_DEFAULT_PX, "bn")
        } else if matches!(
            normalized,
            "upore scroll koro"
                | "upore scroll"
                | "upore utho"
                | "upore jao"
                | "উপরে স্ক্রল করো"
                | "উপরে স্ক্রল কর"
                | "উপরে স্ক্রল"
                | "উপরে যাও"
                | "উপরে উঠো"
        ) {
            (0, -1, SCROLL_DEFAULT_PX, "bn")
        }
        // Hindi & Hinglish (#1004)
        else if matches!(
            normalized,
            "niche scroll karo"
                | "नीचे स्क्रॉल करो"
                | "नीचे स्क्रॉल"
                | "नीचे जाओ"
                | "neeche jao"
        ) {
            (0, 1, SCROLL_DEFAULT_PX, "hi")
        } else if matches!(
            normalized,
            "upar scroll karo"
                | "upar scroll"
                | "upar jao"
                | "ऊपर स्क्रॉल करो"
                | "ऊपर स्क्रॉल"
                | "ऊपर जाओ"
        ) {
            (0, -1, SCROLL_DEFAULT_PX, "hi")
        }
        // Urdu & Roman Urdu (#1281)
        else if matches!(
            normalized,
            "neeche scroll karo"
                | "neeche scroll"
                | "نیچے سکرول کرو"
                | "نیچے اسکرول کرو"
                | "نیچے جاؤ"
        ) {
            (0, 1, SCROLL_DEFAULT_PX, "ur")
        } else if matches!(
            normalized,
            "oopar scroll karo"
                | "oopar scroll"
                | "oopar jao"
                | "اوپر سکرول کرو"
                | "اوپر اسکرول کرو"
                | "اوپر جاؤ"
        ) {
            (0, -1, SCROLL_DEFAULT_PX, "ur")
        }
        // Brazilian Portuguese (#1150)
        else if matches!(
            normalized,
            "rolar para baixo"
                | "rola para baixo"
                | "rolar pra baixo"
                | "descer"
                | "descer página"
                | "descer pagina"
        ) {
            (0, 1, SCROLL_DEFAULT_PX, "pt-br")
        } else if matches!(normalized, "página para baixo" | "pagina para baixo") {
            (0, 1, SCROLL_PAGE_PX, "pt-br")
        } else if matches!(
            normalized,
            "rolar para cima"
                | "rola para cima"
                | "rolar pra cima"
                | "subir página"
                | "subir pagina"
        ) {
            (0, -1, SCROLL_DEFAULT_PX, "pt-br")
        } else if matches!(normalized, "página para cima" | "pagina para cima") {
            (0, -1, SCROLL_PAGE_PX, "pt-br")
        }
        // Chinese
        else if matches!(normalized, "向下滚动" | "往下滚" | "往下滑" | "向下滑动") {
            (0, 1, SCROLL_DEFAULT_PX, "zh")
        } else if matches!(normalized, "向下翻页" | "下一页") {
            (0, 1, SCROLL_PAGE_PX, "zh")
        } else if matches!(normalized, "向上滚动" | "往上滚" | "往上滑" | "向上滑动") {
            (0, -1, SCROLL_DEFAULT_PX, "zh")
        } else if matches!(normalized, "向上翻页" | "上一页") {
            (0, -1, SCROLL_PAGE_PX, "zh")
        } else {
            return None;
        };

    let dx = dir_x * base_px;
    let dy = dir_y * base_px;
    let (cx, cy) = ctx.cursor.unwrap_or((640, 360));
    Some(InstantMatch {
        commands: vec![Command::Scroll { x: cx, y: cy, dx, dy }],
        summary: format!("Scroll ({dx}, {dy})"),
        language: lang,
        scroll_delta: Some((dx, dy)),
    })
}

fn parse_scroll_magnitude(normalized: &str, default_px: i32) -> i32 {
    if normalized.contains("a little") || normalized.contains("slightly") || normalized.contains("bit") {
        return SCROLL_NOTCH_PX * 2;
    }
    if normalized.contains("a lot") || normalized.contains("way ") {
        return SCROLL_PAGE_PX;
    }
    if normalized.contains("half page") || normalized.contains("half a page") {
        return SCROLL_PAGE_PX / 2;
    }

    let is_pages = normalized.contains("page");
    for token in normalized.split_whitespace() {
        if let Ok(n) = token.parse::<i32>() {
            let clamped = n.clamp(1, 20);
            return if is_pages {
                clamped * SCROLL_PAGE_PX
            } else {
                clamped * SCROLL_NOTCH_PX
            };
        }
    }
    if is_pages {
        return SCROLL_PAGE_PX;
    }
    default_px
}

fn match_press_chord(normalized: &str) -> Option<InstantMatch> {
    let rest = normalized
        .strip_prefix("press ")
        .or_else(|| normalized.strip_prefix("hit "))?;
    let trimmed = rest.trim();
    if trimmed.is_empty() || trimmed.len() > 40 {
        return None;
    }
    let mut keys = Vec::new();
    for part in trimmed.split(['+', ' ']) {
        let k = normalize_key_alias(part.trim())?;
        keys.push(k);
    }
    if keys.is_empty() || keys.len() > 4 {
        return None;
    }
    let label = keys.join("+");
    Some(InstantMatch {
        commands: vec![Command::Press { keys }],
        summary: format!("Press {label}"),
        language: "en",
        scroll_delta: None,
    })
}

fn normalize_key_alias(raw: &str) -> Option<String> {
    let k = match raw {
        "ctrl" | "control" => "ctrl",
        "cmd" | "command" | "meta" | "super" | "win" | "windows" => "cmd",
        "alt" | "option" | "opt" => "alt",
        "shift" => "shift",
        "enter" | "return" => "enter",
        "esc" | "escape" => "escape",
        "tab" => "tab",
        "space" | "spacebar" => "space",
        "backspace" | "bksp" => "backspace",
        "delete" | "del" => "delete",
        "up" | "down" | "left" | "right" | "home" | "end" | "pageup" | "pagedown" => raw,
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" => {
            raw
        }
        "-" | "=" | "[" | "]" | "/" | "\\" | "," | "." => raw,
        s if s.len() == 1 && s.bytes().all(|b| b.is_ascii_alphanumeric()) => s,
        _ => return None,
    };
    Some(k.to_string())
}

fn match_cursor_click(normalized: &str, ctx: &InstantContext) -> Option<InstantMatch> {
    let (cx, cy) = ctx.cursor?;
    match normalized {
        "click" | "click here" | "left click" => Some(InstantMatch {
            commands: vec![Command::Click {
                x: cx,
                y: cy,
                button: MouseButton::Left,
                count: 1,
            }],
            summary: format!("Click at ({cx}, {cy})"),
            language: "en",
            scroll_delta: None,
        }),
        "double click" | "double-click" | "double click here" => Some(InstantMatch {
            commands: vec![Command::DoubleClick { x: cx, y: cy }],
            summary: format!("Double-click at ({cx}, {cy})"),
            language: "en",
            scroll_delta: None,
        }),
        "right click" | "right-click" | "right click here" => Some(InstantMatch {
            commands: vec![Command::Click {
                x: cx,
                y: cy,
                button: MouseButton::Right,
                count: 1,
            }],
            summary: format!("Right-click at ({cx}, {cy})"),
            language: "en",
            scroll_delta: None,
        }),
        "middle click" | "middle-click" => Some(InstantMatch {
            commands: vec![Command::Click {
                x: cx,
                y: cy,
                button: MouseButton::Middle,
                count: 1,
            }],
            summary: format!("Middle-click at ({cx}, {cy})"),
            language: "en",
            scroll_delta: None,
        }),
        _ => None,
    }
}

fn match_shortcuts(normalized: &str, ctx: &InstantContext) -> Option<InstantMatch> {
    let m = ctx.primary_mod();

    // Browser-gated navigation shortcuts (active_app == None OR is_browser(app)).
    let browser_ok = ctx.active_app_allows_browser_shortcuts();

    // New tab
    if let Some(lang) = match normalized {
        "new tab" | "open new tab" => Some("en"),
        "nueva pestaña" | "nueva pestana" => Some("es"),
        "notun tab" | "notun tab kholo" | "নতুন ট্যাব" | "নতুন ট্যাব খোলো" => Some("bn"),
        "naya tab" | "नया टैब" | "नया टैब खोलो" => Some("hi"),
        "naya tab kholo" | "نیا ٹیب" | "نیا ٹیب کھولو" => Some("ur"),
        "nova aba" | "abrir nova aba" => Some("pt-br"),
        "新标签页" | "新建标签页" | "打开新标签页" => Some("zh"),
        _ => None,
    } {
        if !browser_ok {
            return None;
        }
        return Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "t".into()],
            }],
            summary: "Open new tab".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // Next tab
    if let Some(lang) = match normalized {
        "next tab" | "switch tab" => Some("en"),
        "siguiente pestaña" | "siguiente pestana" => Some("es"),
        "porer tab" | "পরের ট্যাব" => Some("bn"),
        "agla tab" | "अगला टैब" | "اگلا ٹیب" => Some("hi"),
        "próxima aba" | "proxima aba" => Some("pt-br"),
        "下一个标签页" => Some("zh"),
        _ => None,
    } {
        if !browser_ok {
            return None;
        }
        return Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec!["ctrl".into(), "tab".into()],
            }],
            summary: "Switch to next tab".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // Previous tab
    if let Some(lang) = match normalized {
        "previous tab" | "prev tab" | "last tab" => Some("en"),
        "pestaña anterior" | "pestana anterior" => Some("es"),
        "ager tab" | "আগের ট্যাব" => Some("bn"),
        "pichla tab" | "पिछला टैब" | "پچھلا ٹیب" => Some("hi"),
        "aba anterior" => Some("pt-br"),
        "上一个标签页" => Some("zh"),
        _ => None,
    } {
        if !browser_ok {
            return None;
        }
        return Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec!["ctrl".into(), "shift".into(), "tab".into()],
            }],
            summary: "Switch to previous tab".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // Back
    if let Some(lang) = match normalized {
        "go back" | "back" => Some("en"),
        "atrás" | "atras" | "volver" => Some("es"),
        "pichone jao" | "pichone" | "পেছনে যাও" => Some("bn"),
        "wapas jao" | "peeche jao" | "वापस जाओ" | "पीछे जाओ" | "واپس جاؤ" | "پیچھے جاؤ" => {
            Some("hi")
        }
        "voltar" => Some("pt-br"),
        "后退" | "返回" => Some("zh"),
        _ => None,
    } {
        if !browser_ok {
            return None;
        }
        let keys = if ctx.is_macos {
            vec!["cmd".into(), "[".into()]
        } else {
            vec!["alt".into(), "left".into()]
        };
        return Some(InstantMatch {
            commands: vec![Command::Press { keys }],
            summary: "Navigate back".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // Forward
    if let Some(lang) = match normalized {
        "go forward" | "forward" => Some("en"),
        "adelante" => Some("es"),
        "samne jao" | "সামনে যাও" => Some("bn"),
        "aage jao" | "आगे जाओ" | "آگے جاؤ" => Some("hi"),
        "avançar" | "avancar" => Some("pt-br"),
        "前进" => Some("zh"),
        _ => None,
    } {
        if !browser_ok {
            return None;
        }
        let keys = if ctx.is_macos {
            vec!["cmd".into(), "]".into()]
        } else {
            vec!["alt".into(), "right".into()]
        };
        return Some(InstantMatch {
            commands: vec![Command::Press { keys }],
            summary: "Navigate forward".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // Reload / refresh
    if let Some(lang) = match normalized {
        "reload" | "refresh" | "reload page" | "refresh page" => Some("en"),
        "recargar" | "actualizar" => Some("es"),
        "reload koro" | "refresh koro" | "রিলোড করো" | "রিফ্রেশ করো" => Some("bn"),
        "reload karo" | "refresh karo" | "रीलोड करो" | "ریلوڈ کرو" => Some("hi"),
        "recarregar" | "atualizar" => Some("pt-br"),
        "刷新" | "重新加载" => Some("zh"),
        _ => None,
    } {
        if !browser_ok {
            return None;
        }
        return Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "r".into()],
            }],
            summary: "Reload page".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // Universal shortcuts (work in any app)
    // Undo
    if let Some(lang) = match normalized {
        "undo" => Some("en"),
        "deshacer" => Some("es"),
        "undo koro" | "আনডু করো" => Some("bn"),
        "undo karo" | "अनडू करो" | "انڈو کرو" => Some("hi"),
        "desfazer" => Some("pt-br"),
        "撤销" => Some("zh"),
        _ => None,
    } {
        return Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "z".into()],
            }],
            summary: "Undo".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // Redo
    if let Some(lang) = match normalized {
        "redo" => Some("en"),
        "rehacer" => Some("es"),
        "redo koro" | "রিডু করো" => Some("bn"),
        "redo karo" => Some("hi"),
        "refazer" => Some("pt-br"),
        "重做" => Some("zh"),
        _ => None,
    } {
        let keys = if ctx.is_macos {
            vec!["cmd".into(), "shift".into(), "z".into()]
        } else {
            vec!["ctrl".into(), "y".into()]
        };
        return Some(InstantMatch {
            commands: vec![Command::Press { keys }],
            summary: "Redo".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // Zoom in / out / reset
    if let Some(lang) = match normalized {
        "zoom in" => Some("en"),
        "acercar" => Some("es"),
        "zoom in koro" | "বড় করো" => Some("bn"),
        "zoom in karo" => Some("hi"),
        "aumentar zoom" => Some("pt-br"),
        "放大" => Some("zh"),
        _ => None,
    } {
        return Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "=".into()],
            }],
            summary: "Zoom in".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    if let Some(lang) = match normalized {
        "zoom out" => Some("en"),
        "alejar" => Some("es"),
        "zoom out koro" | "ছোট করো" => Some("bn"),
        "zoom out karo" => Some("hi"),
        "diminuir zoom" => Some("pt-br"),
        "缩小" => Some("zh"),
        _ => None,
    } {
        return Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "-".into()],
            }],
            summary: "Zoom out".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    if let Some(lang) = match normalized {
        "reset zoom" | "actual size" => Some("en"),
        "resetar zoom" => Some("pt-br"),
        "重置缩放" => Some("zh"),
        _ => None,
    } {
        return Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "0".into()],
            }],
            summary: "Reset zoom".into(),
            language: lang,
            scroll_delta: None,
        });
    }

    // Copy / Paste / Cut / Select All / Save
    match normalized {
        "copy" | "copiar" | "复制" => Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "c".into()],
            }],
            summary: "Copy".into(),
            language: if normalized == "复制" { "zh" } else { "en" },
            scroll_delta: None,
        }),
        "paste" | "pegar" | "colar" | "粘贴" => Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "v".into()],
            }],
            summary: "Paste".into(),
            language: if normalized == "粘贴" { "zh" } else { "en" },
            scroll_delta: None,
        }),
        "select all" | "seleccionar todo" | "selecionar tudo" | "全选" => Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "a".into()],
            }],
            summary: "Select all".into(),
            language: if normalized == "全选" { "zh" } else { "en" },
            scroll_delta: None,
        }),
        "save" | "guardar" | "salvar" | "保存" => Some(InstantMatch {
            commands: vec![Command::Press {
                keys: vec![m.into(), "s".into()],
            }],
            summary: "Save".into(),
            language: if normalized == "保存" { "zh" } else { "en" },
            scroll_delta: None,
        }),
        _ => None,
    }
}

fn match_open(raw: &str, normalized: &str) -> Option<InstantMatch> {
    let raw_collapsed = raw
        .trim()
        .trim_end_matches(['.', '!', '?', '।', '。', '！', '？'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let raw_no_filler = strip_polite_bn_prefixes(&raw_collapsed);
    let norm_no_filler = strip_polite_bn_prefixes(normalized);

    let prefixes: &[(&str, &str)] = &[
        ("open ", "en"),
        ("launch ", "en"),
        ("abrir ", "es"),
        ("打开 ", "zh"),
        ("打开", "zh"),
        ("খোলো ", "bn"),
        ("ওপেন করো ", "bn"),
        ("kholo ", "bn"),
    ];
    let mut target_raw: Option<(String, &'static str)> = None;

    for &(prefix, lang) in prefixes {
        if norm_no_filler.starts_with(prefix) && raw_no_filler.len() >= prefix.len() {
            // Slice carefully respecting UTF-8 char boundaries via prefix char count.
            let skip_bytes: usize = raw_no_filler
                .chars()
                .take(prefix.chars().count())
                .map(char::len_utf8)
                .sum();
            let rest = raw_no_filler[skip_bytes..].trim();
            if !rest.is_empty() {
                target_raw = Some((rest.to_string(), lang));
                break;
            }
        }
    }

    // Suffix-based Bengali / Banglish open phrases (SOV word order):
    // e.g., "আমার কম্পিউটারে Chrome ওপেন করো।", "Chrome ওপেন করো", "Chrome খোলো", "Notepad চালু করো", "Chrome open koro".
    if target_raw.is_none() {
        const BN_OPEN_SUFFIXES: &[&str] = &[
            " ওপেন করে দাও",
            " ওপেন করে দিন",
            " ওপেন করো",
            " ওপেন করেন",
            " ওপেন কর",
            " খুলে দাও",
            " খুলে দিন",
            " খোলো",
            " খোলেন",
            " খোল",
            " চালু করে দাও",
            " চালু করো",
            " চালু করেন",
            " চালু কর",
            " open kore dao",
            " open koro",
            " open korun",
            " khule dao",
            " kholo",
            " chalu koro",
        ];
        for &suffix in BN_OPEN_SUFFIXES {
            if norm_no_filler.ends_with(suffix) {
                let suffix_chars = suffix.chars().count();
                let total_chars = raw_no_filler.chars().count();
                if total_chars > suffix_chars {
                    let keep_bytes: usize = raw_no_filler
                        .chars()
                        .take(total_chars - suffix_chars)
                        .map(char::len_utf8)
                        .sum();
                    let rest = raw_no_filler[..keep_bytes].trim();
                    if !rest.is_empty() {
                        target_raw = Some((rest.to_string(), "bn"));
                        break;
                    }
                }
            }
        }
    }

    let (candidate_raw, lang) = target_raw?;
    let candidate = normalize_bn_app_alias(&candidate_raw);
    // Don't hijack multi-word conversational phrases like "open the settings menu on the left".
    if candidate.split_whitespace().count() > 3 {
        return None;
    }

    let validated = validate_open_target(&candidate).ok()?;
    let target = match validated {
        OpenTarget::Url(url) => url.to_string(),
        OpenTarget::App(app) => app,
    };

    Some(InstantMatch {
        commands: vec![Command::Open {
            target: target.clone(),
        }],
        summary: format!("Open {target}"),
        language: lang,
        scroll_delta: None,
    })
}

fn normalize_bn_app_alias(candidate: &str) -> String {
    let trimmed = candidate.trim();
    match trimmed {
        "ক্রোম" | "গুগল ক্রোম" => "Chrome".to_string(),
        "নোটপ্যাড" => "Notepad".to_string(),
        "ক্যালকুলেটর" => "Calculator".to_string(),
        "ফায়ারফক্স" | "ফায়ারফক্স" => "Firefox".to_string(),
        "এজ" | "মাইক্রোসফট এজ" => "Edge".to_string(),
        "এক্সপ্লোরার" | "ফাইল এক্সপ্লোরার" => "Explorer".to_string(),
        "ভিএস কোড" => "VS Code".to_string(),
        "টার্মিনাল" => "Terminal".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_freefall_1092_curly_and_straight_quotes_match_type() {
        let ctx = InstantContext::default();
        for input in [
            r#"type "hello world""#,
            r#"type 'hello world'"#,
            "type \u{201C}hello world\u{201D}",
            "type \u{2018}hello world\u{2019}",
        ] {
            let m = match_instant(input, &ctx).expect("should match type command");
            assert_eq!(
                m.commands,
                vec![Command::TypeText {
                    text: "hello world".into()
                }]
            );
        }
    }

    #[test]
    fn fixes_freefall_1084_recognizes_24_plus_browsers_including_tor_and_mullvad() {
        let browsers = [
            "Tor Browser",
            "tor",
            "Mullvad Browser",
            "mullvad",
            "Google Chrome",
            "chrome.exe",
            "Microsoft Edge",
            "msedge.exe",
            "Firefox",
            "Mozilla Firefox",
            "Brave Browser",
            "Vivaldi",
            "Opera",
            "Opera GX",
            "Safari",
            "Arc",
            "Zen Browser",
            "Waterfox",
            "LibreWolf",
            "Floorp",
            "Pale Moon",
            "DuckDuckGo",
            "Orion",
            "Thorium",
            "Yandex Browser",
            "Falkon",
        ];
        for b in browsers {
            assert!(is_browser(b), "expected '{b}' to be recognized as browser");
        }
        assert!(!is_browser("Notepad"));
        assert!(!is_browser("Calculator"));
        assert!(!is_browser("Visual Studio Code"));
    }

    #[test]
    fn fixes_freefall_1017_negation_guard_blocks_unwanted_instant_execution() {
        let ctx = InstantContext {
            cursor: Some((500, 500)),
            ..Default::default()
        };
        let negated = [
            "don't scroll down, click the button",
            "do not click here",
            "never reload",
            "scroll down, not up",
            "不要向下滚动",
            "别刷新",
            "niche scroll korba na",
            "নিচে স্ক্রল করো না",
            "neeche scroll mat karo",
            "नीचे स्क्रॉल मत करो",
            "no bajar",
            "não rolar para baixo",
            "don't type \"hello\"",
        ];
        for phrase in negated {
            assert!(
                match_instant(phrase, &ctx).is_none(),
                "negated utterance '{phrase}' should fall through to LLM"
            );
        }

        // Quoted text containing negation inside `type "..."` is still allowed!
        let quoted = match_instant("type \"do not disturb\"", &ctx).expect("quoted type should match");
        assert_eq!(
            quoted.commands,
            vec![Command::TypeText {
                text: "do not disturb".into()
            }]
        );
    }

    #[test]
    fn multilingual_instant_commands_bn_hi_ur_ptbr_es_zh_en() {
        let ctx = InstantContext {
            active_app: Some("Tor Browser".into()),
            cursor: Some((640, 360)),
            is_macos: false,
            ..Default::default()
        };

        // Bangla / Banglish (#1063)
        assert_eq!(
            match_instant("niche scroll koro", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: 360 }]
        );
        assert_eq!(
            match_instant("upore scroll", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: -360 }]
        );
        assert_eq!(
            match_instant("notun tab", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "t".into()] }]
        );
        assert_eq!(
            match_instant("pichone jao", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["alt".into(), "left".into()] }]
        );
        assert_eq!(
            match_instant("reload koro", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "r".into()] }]
        );
        assert_eq!(
            match_instant("undo koro", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "z".into()] }]
        );

        // Hindi / Hinglish (#1004)
        assert_eq!(
            match_instant("niche scroll karo", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: 360 }]
        );
        assert_eq!(
            match_instant("upar scroll karo", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: -360 }]
        );
        assert_eq!(
            match_instant("naya tab", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "t".into()] }]
        );
        assert_eq!(
            match_instant("wapas jao", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["alt".into(), "left".into()] }]
        );

        // Urdu / Roman Urdu (#1281)
        assert_eq!(
            match_instant("neeche scroll karo", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: 360 }]
        );
        assert_eq!(
            match_instant("oopar scroll karo", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: -360 }]
        );
        assert_eq!(
            match_instant("naya tab kholo", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "t".into()] }]
        );

        // Brazilian Portuguese (#1150)
        assert_eq!(
            match_instant("rolar para baixo", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: 360 }]
        );
        assert_eq!(
            match_instant("rolar para cima", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: -360 }]
        );
        assert_eq!(
            match_instant("nova aba", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "t".into()] }]
        );
        assert_eq!(
            match_instant("voltar", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["alt".into(), "left".into()] }]
        );
        assert_eq!(
            match_instant("recarregar", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "r".into()] }]
        );
        assert_eq!(
            match_instant("desfazer", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "z".into()] }]
        );

        // Chinese
        assert_eq!(
            match_instant("向下滚动", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: 360 }]
        );
        assert_eq!(
            match_instant("向上滚动", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 640, y: 360, dx: 0, dy: -360 }]
        );
        assert_eq!(
            match_instant("新标签页", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "t".into()] }]
        );
        assert_eq!(
            match_instant("刷新", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "r".into()] }]
        );
        assert_eq!(
            match_instant("撤销", &ctx).unwrap().commands,
            vec![Command::Press { keys: vec!["ctrl".into(), "z".into()] }]
        );
    }

    #[test]
    fn scroll_repeat_15s_window_and_cursor_clicks_and_open() {
        let mut ctx = InstantContext {
            cursor: Some((300, 400)),
            last_scroll: Some(LastScroll {
                dx: 0,
                dy: 360,
                timestamp_ms: 10_000,
            }),
            now_ms: 20_000,
            ..Default::default()
        };

        // Within 15s -> repeats scroll
        assert_eq!(
            match_instant("again", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 300, y: 400, dx: 0, dy: 360 }]
        );
        assert_eq!(
            match_instant("a little more", &ctx).unwrap().commands,
            vec![Command::Scroll { x: 300, y: 400, dx: 0, dy: 180 }]
        );

        // After 15s -> expired
        ctx.now_ms = 26_000;
        assert!(match_instant("again", &ctx).is_none());

        // Cursor click / double-click / right-click
        assert_eq!(
            match_instant("double click", &ctx).unwrap().commands,
            vec![Command::DoubleClick { x: 300, y: 400 }]
        );
        assert_eq!(
            match_instant("right click", &ctx).unwrap().commands,
            vec![Command::Click { x: 300, y: 400, button: MouseButton::Right, count: 1 }]
        );

        // Open domain / app & reject unsafe open
        assert_eq!(
            match_instant("open github.com", &ctx).unwrap().commands,
            vec![Command::Open { target: "https://github.com/".into() }]
        );
        assert_eq!(
            match_instant("open Notepad", &ctx).unwrap().commands,
            vec![Command::Open { target: "Notepad".into() }]
        );
        assert!(match_instant("open javascript:alert(1)", &ctx).is_none());
        assert!(match_instant("open file:///etc/passwd", &ctx).is_none());
    }

    #[test]
    fn bangladeshi_bengali_and_banglish_open_and_repeat_last_task() {
        let ctx = InstantContext::default();

        for phrase in [
            "আমার কম্পিউটারে Chrome ওপেন করো।",
            "দয়া করে আমার কম্পিউটারে একটু Chrome ওপেন করেন।",
            "Chrome ওপেন করো",
            "Chrome খোলো",
            "Chrome খুলে দাও",
            "Chrome চালু করো",
            "Chrome open koro",
            "amar computer e Chrome kholo",
            "আমার কম্পিউটারে ক্রোম ওপেন করো।",
        ] {
            let m = match_instant(phrase, &ctx)
                .unwrap_or_else(|| panic!("expected open Chrome match for '{phrase}'"));
            assert_eq!(
                m.commands,
                vec![Command::Open {
                    target: "Chrome".into()
                }],
                "failed for '{phrase}'"
            );
            assert_eq!(m.language, "bn");
        }

        // Other common desktop apps in bn-BD / Banglish
        assert_eq!(
            match_instant("দয়া করে Notepad খুলে দাও।", &ctx).unwrap().commands,
            vec![Command::Open { target: "Notepad".into() }]
        );
        assert_eq!(
            match_instant("একটু VS Code চালু করো।", &ctx).unwrap().commands,
            vec![Command::Open { target: "VS Code".into() }]
        );
        assert_eq!(
            match_instant("আমার কম্পিউটারে Calculator ওপেন করো।", &ctx).unwrap().commands,
            vec![Command::Open { target: "Calculator".into() }]
        );
        assert_eq!(
            match_instant("Firefox ওপেন করো", &ctx).unwrap().commands,
            vec![Command::Open { target: "Firefox".into() }]
        );
        assert_eq!(
            match_instant("Edge খোলো", &ctx).unwrap().commands,
            vec![Command::Open { target: "Edge".into() }]
        );
        assert_eq!(
            match_instant("Explorer চালু করো", &ctx).unwrap().commands,
            vec![Command::Open { target: "Explorer".into() }]
        );

        // Repeat last task (English + bn-BD + Banglish)
        for phrase in [
            "আগের কাজটা আবার করো।",
            "আবার করো",
            "আবার করো।",
            "দয়া করে আগের কাজটা আবার করো।",
            "ager kajta abar koro",
            "repeat last task",
            "run last task again",
        ] {
            let m = match_instant(phrase, &ctx)
                .unwrap_or_else(|| panic!("expected repeat_last match for '{phrase}'"));
            assert_eq!(
                m.commands,
                vec![Command::TaskOp {
                    op: "repeat_last".into(),
                    arg: None,
                }],
                "failed for '{phrase}'"
            );
        }
    }

    #[test]
    fn opensky_visual_control_numbering_ascii_and_bengali_digits() {
        let ctx = InstantContext::default();

        for phrase in ["show numbers", "নম্বর দেখাও", "সংখ্যা দেখাও", "একটু নম্বর দেখাও।", "number dekhao"] {
            let m = match_instant(phrase, &ctx)
                .unwrap_or_else(|| panic!("expected show_numbers for '{phrase}'"));
            assert_eq!(
                m.commands,
                vec![Command::TaskOp {
                    op: "show_numbers".into(),
                    arg: None,
                }]
            );
        }

        for (phrase, expected_idx) in [
            ("click 2", 2u32),
            ("click #14", 14u32),
            ("২ নম্বর ক্লিক করো", 2u32),
            ("২ নম্বর ক্লিক করো।", 2u32),
            ("2 নম্বর ক্লিক করো", 2u32),
            ("১২ নম্বর ক্লিক করো", 12u32),
            ("২ নাম্বার ক্লিক করো", 2u32),
            ("2 number click koro", 2u32),
            ("একটু ৫ নম্বরে ক্লিক করো।", 5u32),
        ] {
            let m = match_instant(phrase, &ctx)
                .unwrap_or_else(|| panic!("expected ElPress for '{phrase}'"));
            assert_eq!(
                m.commands,
                vec![Command::ElPress {
                    index: expected_idx
                }],
                "failed for '{phrase}'"
            );
        }
    }

    #[test]
    fn detects_bangla_and_banglish_without_english_false_positives() {
        assert!(contains_bangla_or_banglish("আমার কম্পিউটারে Chrome ওপেন করো।"));
        assert!(contains_bangla_or_banglish("২ নম্বর ক্লিক করো"));
        assert!(contains_bangla_or_banglish("niche scroll koro"));
        assert!(contains_bangla_or_banglish("notun tab kholo"));
        assert!(contains_bangla_or_banglish("amar computer e Chrome open koro"));
        assert!(contains_bangla_or_banglish("ager kajta abar koro"));

        assert!(!contains_bangla_or_banglish("Open Chrome please"));
        assert!(!contains_bangla_or_banglish("Click the Submit button"));
        assert!(!contains_bangla_or_banglish("Scroll down a little more"));
        assert!(!contains_bangla_or_banglish("show numbers"));
    }
}
