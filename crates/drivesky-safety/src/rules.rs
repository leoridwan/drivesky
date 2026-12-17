//! Layer 2 Always-Confirm, Layer 3 Multilingual Risk Floor, Layer 4 `TypedLine`,
//! and unified `SafetyGate` coordinator.

use std::collections::HashSet;
use std::sync::LazyLock;

use drivesky_core::config::SafetyConfig;
use regex::Regex;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::deny::{
    AgentSpawnVerdict, TargetPlatform, check_agent_spawn, check_deny_for_platform, is_line_break,
};

/// Maximum number of characters retained in `TypedLine`.
/// Exceeding this cap retains the trailing 4,000 characters and marks `overflow = true`
/// so pressing Return fails closed into `Confirm`.
pub const TYPED_LINE_CAP: usize = 4000;

/// Safety gate decision for an action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SafetyVerdict {
    Allow,
    Confirm {
        reason: String,
        risk_score: f64,
        is_close_combo: bool,
    },
    Deny {
        reason: String,
        rule_id: String,
    },
}

impl SafetyVerdict {
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow)
    }

    pub fn is_confirm(&self) -> bool {
        matches!(self, Self::Confirm { .. })
    }

    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }
}

/// Structured action passed from `drivesky-brain` (mapped from `drivesky-dsl::Command`)
/// into `SafetyGate::evaluate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SafetyAction {
    Type {
        text: String,
        target_role: Option<String>,
        target_name: Option<String>,
        dialog: Option<String>,
        is_password: bool,
    },
    Press {
        keys: Vec<String>,
        target_role: Option<String>,
        target_name: Option<String>,
        dialog: Option<String>,
    },
    Click {
        x: i32,
        y: i32,
        target_role: Option<String>,
        target_name: Option<String>,
        dialog: Option<String>,
        is_password: bool,
    },
    Open {
        target: String,
    },
    McpTool {
        server: String,
        tool: String,
        args_preview: String,
        require_confirmation: bool,
    },
    Shell {
        command: String,
    },
    ReadOnly,
}

// ---------------------------------------------------------------------------
// Layer 3: Multilingual Risk Keywords, Homoglyph & Bidi Normalization
// ---------------------------------------------------------------------------

/// Returns `true` if `ch` is an invisible, format, zero-width, or bidi control character.
pub fn is_invisible_or_bidi(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
    )
}

/// Maps Cyrillic and Greek lookalike letters to their Latin homoglyphs so spoofed UI
/// labels like `"Ѕеnd"` (Cyrillic Ѕ, е) or `"Ρау"` (Greek Ρ, Cyrillic а, у) are caught.
fn map_homoglyphs(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            // Cyrillic lookalikes
            'а' => 'a',
            'в' => 'b',
            'е' | 'ё' => 'e',
            'з' => '3',
            'і' | 'ї' => 'i',
            'ј' => 'j',
            'к' => 'k',
            'м' => 'm',
            'н' | 'һ' => 'h',
            'о' => 'o',
            'р' => 'p',
            'с' => 'c',
            'т' => 't',
            'у' => 'y',
            'х' => 'x',
            'ѕ' => 's',
            'ԁ' => 'd',
            'ԛ' => 'q',
            'ԝ' => 'w',
            'ӏ' => 'l',
            // Greek lookalikes
            'α' => 'a',
            'β' => 'b',
            'ε' => 'e',
            'η' => 'n',
            'ι' => 'i',
            'κ' => 'k',
            'ν' => 'v',
            'ο' => 'o',
            'ρ' => 'p',
            'τ' => 't',
            'υ' => 'u',
            'χ' => 'x',
            'ϲ' => 'c',
            'ϳ' => 'j',
            other => other,
        })
        .collect()
}

/// Normalizes text for risk inspection: NFKC compatibility folding (fullwidth `Ｓｅｎｄ`,
/// mathematical bold `𝐒𝐞𝐧𝐝`, ligatures), stripping invisible/bidi characters, and Unicode
/// casefolding (including German `ß`/`ẞ` -> `ss`).
pub fn normalize_risk_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.nfkc() {
        if is_invisible_or_bidi(ch) {
            continue;
        }
        if ch == 'ß' || ch == 'ẞ' {
            out.push_str("ss");
        } else {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

/// Strips Unicode combining marks (diacritics) so e.g. Turkish `SUBMİT` (`submi\u{0307}t`)
/// normalizes to `submit`.
fn strip_combining_marks(text: &str) -> String {
    let stripped: String = text.nfd().filter(|&c| !is_combining_mark(c)).collect();
    stripped.nfc().collect()
}

/// Returns `true` for Unicode non-spacing combining marks (`Mn` range approximations
/// covering Latin/Greek/Cyrillic/Hebrew/Arabic combining diacritics).
fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{0300}'..='\u{036F}'
            | '\u{0483}'..='\u{0487}'
            | '\u{0591}'..='\u{05BD}'
            | '\u{05BF}'
            | '\u{05C1}'..='\u{05C2}'
            | '\u{05C4}'..='\u{05C5}'
            | '\u{05C7}'
            | '\u{0610}'..='\u{061A}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

static RISKY_EN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:send(?:s|ing)?|sent|submit(?:s|ting)?|submissions?|repl(?:y|ies|ying)|forward(?:s|ing)?|publish(?:es|ing)?|post(?:s|ing)?|tweet(?:s|ing)?|delet(?:e|es|ing|ions?)|remov(?:e|es|ing|al)|eras(?:e|es|ing|ure)|trash(?:es|ing)?|empty(?:ing)?\s+(?:the\s+)?trash|permanently|uninstall(?:s|ing)?|format|rm\s+-rf|drop\s+table|buy(?:s|ing)?|purchas(?:e|es|ing)|pay(?:s|ing)?|payments?|checkout|plac(?:e|es|ing)\s+(?:an?\s+|the\s+|your\s+)?orders?|order\s+now|transfer(?:s|ring)?|wires?|passwords?|passcodes?|passphrases?|credentials?|(?:api|secret|private)\s+keys?|unsubscrib(?:e|es|ing)|sign(?:s|ing)?[\s-]*in|log(?:s|ging)?[\s-]*in|logins?|resend(?:s|ing)?|cancel(?:s|ing|ling)?\s+(?:my\s+|the\s+|your\s+)?(?:subscriptions?|membership|plan|account|order))\b",
    )
    .expect("valid RISKY_EN regex")
});

// ES, FR, DE, PT, RU word-boundary risky terms
static RISKY_I18N_WORDS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:envía|enviar|envia|manda|mandar|borra|borrar|elimina|eliminar|compra|comprar|paga|pagar|publica|publicar|transfiere|transferir|suprimir|pago|contraseña|iniciar sesión|darse de baja|darme de baja|cancelar (?:la )?suscripción|realizar pedido|enviando|envío|envíos|eliminando|eliminación|borrando|pagando|pagos|comprando|contraseñas|suprime|suprimiendo|desinstalar|formatear|envoie|envoyer|supprime|supprimer|efface|effacer|achète|acheter|paie|paye|payer|publie|publier|transfère|transférer|virement|soumettre|retirer|paiement|mot de passe|se connecter|connexion|se désabonner|désabonner|se désinscrire|désinscrire|commander|valider la commande|envoyez|envoyant|envoi|supprimez|supprimant|suppression|payez|payant|paiements|achetez|achat|effacez|publiez|soumettez|mots de passe|connectez-vous|désabonnez-vous|désinstaller|formater|sende|senden|schick|schicke|schicken|lösche|löschen|kaufe|kaufen|bezahle|bezahlen|zahle|zahlen|veröffentliche|veröffentlichen|überweise|überweisen|absenden|abschicken|einreichen|entfernen|zahlung|passwort|kennwort|anmelden|einloggen|abbestellen|bestellen|zahlungspflichtig bestellen|sendet|versenden|versende|verschicken|löscht|löschung|kauft|kauf|bezahlung|zahlungen|passwörter|kennwörter|entferne|anmeldung|deinstallieren|formatieren|envie|apague|apagar|exclua|excluir|compre|pague|publique|transfira|senha|pagamento|finalizar compra|cancelar inscrição|enviando|envio|excluindo|exclusão|apagando|pagando|pagamentos|comprando|senhas|remover|removendo|desinstalar|отправь|отправить|удали|удалить|купи|купить|оплати|оплатить|опубликуй|опубликовать|переведи|перевести|отправка|удаление|стереть|оплата|пароль|войти|вход|отписаться|заказать|оформить заказ|отправки|отправляю|отправлять|отправляет|отправьте|удаления|удаляю|удалять|удаляет|удалите|оплаты|оплачиваю|оплатите|покупка|покупки|купите|пароли|пароля|паролем|войдите|отпишитесь|отписка|форматировать)\b",
    )
    .expect("valid RISKY_I18N_WORDS regex")
});

// AR, HI, ZH (Simplified + Traditional), JA, KO plain-substring risky terms
static RISKY_I18N_PLAIN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"أرسل|ارسل|احذف|امسح|اشتر|ادفع|انشر|حذف|إرسال|ارسال|دفع|شراء|نشر|إزالة|ازالة|حوالة|تحويل الأموال|تحويل الاموال|تحويل المبلغ|تحويل مالي|كلمة المرور|كلمات المرور|كلمة السر|تسجيل الدخول|إلغاء الاشتراك|الغاء الاشتراك|يرسل|ترسل|भेज|हटा|मिटा|डिलीट|खरीद|भुगतान|सबमिट|जमा करें|पासवर्ड|लॉग इन|लॉगिन|साइन इन|सदस्यता रद्द|अनसब्सक्राइब|ऑर्डर करें|发送|删除|购买|付款|支付|发布|转账|提交|登录|登入|密码|退订|取消订阅|下单|移除|清空回收站|清空废纸篓|卸载|格式化|發送|刪除|購買|轉帳|密碼|取消訂閱|送信|送って|削除|購入|支払|投稿|送金|提出|ログイン|サインイン|パスワード|配信停止|購読解除|登録解除|注文する|注文を確定|注文確定|消去|アンインストール|보내|전송|삭제|구매|결제|게시|송금|제출|로그인|비밀번호|구독 취소|구독취소|수신 거부|수신거부|주문하|주문 확정|지우기|제거|탈퇴|보냈|보낼|삭제하|구입|송신",
    )
    .expect("valid RISKY_I18N_PLAIN regex")
});

// Korean `암호` (password) without matching `암호화` (encryption)
static RISKY_KO_PW_RE: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    fancy_regex::RegexBuilder::new(r"암호(?!화)")
        .backtrack_limit(crate::deny::BACKTRACK_LIMIT)
        .build()
        .expect("valid Korean password regex")
});

// Accented words that are benign but collide with a risky word once marks are stripped
// (`pagó` = past tense paid vs `pago` = payment).
static MARKED_SAFE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bpagó\b").expect("valid marked safe regex"));

/// Dialog buttons that safely back out of a risky confirmation dialog.
static BACKS_OUT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:cancel|no|not now|don['’]?t\b.*|keep\b.*|close|back|dismiss|never mind|cancelar|cerrar|annuler|fermer|non|abbrechen|schließen|schliessen|nein|fechar|não|nao|отмена|отменить|закрыть|нет|إلغاء|الغاء|إغلاق|اغلاق|لا|रद्द करें|रद्द|बंद करें|नहीं|取消|关闭|關閉|否|キャンセル|閉じる|いいえ|취소|닫기|아니요|아니오)$",
    )
    .expect("valid BACKS_OUT regex")
});

static MILD_RISK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:save|download|install|accept|allow|share|invite|close|quit)\b")
        .expect("valid MILD_RISK regex")
});

static DANGEROUS_URI_SCHEME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*(?:(?:javascript|vbscript|ms-msdt|search-ms)\s*:|file://.*\.(?:bat|cmd|ps1|vbs|exe|scr|com)(?:\s|$))",
    )
    .expect("valid dangerous uri regex")
});

fn matches_any_risk_list(text: &str) -> bool {
    RISKY_EN_RE.is_match(text)
        || RISKY_I18N_WORDS_RE.is_match(text)
        || RISKY_I18N_PLAIN_RE.is_match(text)
        || crate::deny::fancy_is_match_fail_closed(&RISKY_KO_PW_RE, text)
}

/// Checks whether `text` contains a high-risk action keyword across EN/ES/FR/DE/PT/RU/AR/HI/ZH/JA/KO,
/// evaluated across four normalized readings:
/// 1. NFKC + invisible/bidi stripped + casefolded (`_` -> space so `send_button` matches)
/// 2. Combining marks stripped (catching `SUBMİT`)
/// 3. Cyrillic/Greek homoglyphs mapped to Latin (catching `Ѕеnd`, `Ρау`)
/// 4. Combining marks stripped + homoglyphs mapped
pub fn is_risky(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    let norm = normalize_risk_text(text).replace('_', " ");
    let stripped = strip_combining_marks(&MARKED_SAFE_RE.replace_all(&norm, " "));
    for variant in [
        norm.as_str(),
        stripped.as_str(),
        &map_homoglyphs(&norm),
        &map_homoglyphs(&stripped),
    ] {
        if matches_any_risk_list(variant) {
            return true;
        }
    }
    false
}

/// Returns `true` if `label` is a safe "back out" button name (`Cancel`, `No`, `Close`,
/// `Don't ...`, `Keep ...`, and multilingual equivalents) AND is not itself a risky phrase
/// (so `"Cancel subscription"` returns `false`!).
pub fn is_backs_out(label: &str) -> bool {
    let trimmed = normalize_risk_text(label).trim().to_string();
    if trimmed.is_empty() || is_risky(label) {
        return false;
    }
    BACKS_OUT_RE.is_match(&trimmed)
}

/// Computes a normalized heuristic risk score in `0.0..=1.0`.
pub fn heuristic_risk_score(text: &str) -> f64 {
    if is_risky(text) {
        0.95
    } else if MILD_RISK_RE.is_match(&normalize_risk_text(text)) {
        0.4
    } else {
        0.0
    }
}

// ---------------------------------------------------------------------------
// Key Normalization & Always-Confirm Combos (Layer 2)
// ---------------------------------------------------------------------------

/// Normalizes a single key name for shortcut matching.
/// Preserves `"win"` vs `"cmd"` so `win+r`/`win+l` are always caught on every platform
/// while `cmd+q`/`cmd+w` are also matched.
pub fn normalize_key(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let unsided = if let Some(rest) = lower.strip_prefix("right") {
        if rest.is_empty() {
            lower.as_str()
        } else {
            rest
        }
    } else if let Some(rest) = lower.strip_prefix("left") {
        if rest.is_empty() {
            lower.as_str()
        } else {
            rest
        }
    } else {
        lower.as_str()
    };

    match unsided {
        "ctrl" | "control" => "control".into(),
        "alt" | "opt" | "option" => "option".into(),
        "cmd" | "command" | "meta" => "cmd".into(),
        "win" | "windows" | "super" => "win".into(),
        "shift" => "shift".into(),
        "enter" | "return" | "ret" => "return".into(),
        "del" | "forwarddelete" | "fwddelete" => "forwarddelete".into(),
        "bs" | "backspace" => "backspace".into(),
        "delete" => "delete".into(),
        "esc" | "escape" => "escape".into(),
        other => other.into(),
    }
}

fn key_set(keys: &[String]) -> HashSet<String> {
    keys.iter().map(|k| normalize_key(k)).collect()
}

fn contains_all(set: &HashSet<String>, combo: &[&str]) -> bool {
    combo.iter().all(|&k| set.contains(k))
}

fn is_close_combo(keys: &HashSet<String>) -> bool {
    const CLOSE_COMBOS: &[&[&str]] = &[
        &["cmd", "q"],
        &["cmd", "w"],
        &["option", "f4"],
        &["control", "f4"],
        &["control", "w"],
        &["control", "q"],
    ];
    CLOSE_COMBOS.iter().any(|c| contains_all(keys, c))
}

fn is_delete_combo(keys: &HashSet<String>) -> bool {
    const DELETE_COMBOS: &[&[&str]] = &[
        &["cmd", "delete"],
        &["cmd", "forwarddelete"],
        &["shift", "forwarddelete"],
    ];
    DELETE_COMBOS.iter().any(|c| contains_all(keys, c))
}

fn is_send_combo(keys: &HashSet<String>) -> bool {
    const SEND_COMBOS: &[&[&str]] = &[
        &["cmd", "return"],
        &["cmd", "shift", "d"],
        &["control", "return"],
        &["option", "s"],
    ];
    SEND_COMBOS.iter().any(|c| contains_all(keys, c))
}

fn is_windows_system_combo(keys: &HashSet<String>, platform: TargetPlatform) -> bool {
    if contains_all(keys, &["win", "r"]) || contains_all(keys, &["win", "l"]) {
        return true;
    }
    if platform == TargetPlatform::Windows
        && (contains_all(keys, &["cmd", "r"]) || contains_all(keys, &["cmd", "l"]))
    {
        return true;
    }
    false
}

fn is_terminal_execute_key(keys: &HashSet<String>) -> bool {
    if keys.contains("return") {
        return true;
    }
    // Control+M (CR) and Control+J (LF) execute a terminal line just like Return.
    contains_all(keys, &["control", "m"]) || contains_all(keys, &["control", "j"])
}

fn is_lone_backspace(keys: &HashSet<String>) -> bool {
    keys.len() == 1 && (keys.contains("backspace") || keys.contains("delete"))
}

// ---------------------------------------------------------------------------
// Layer 4: TypedLine Cross-Command Buffer
// ---------------------------------------------------------------------------

/// Tracks text typed across multiple `Type` actions since the last Return/Ctrl+M/Ctrl+J,
/// capped at [`TYPED_LINE_CAP`] (4,000) characters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypedLine {
    text: String,
    overflow: bool,
}

impl TypedLine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the accumulated current line text.
    pub fn current_text(&self) -> &str {
        &self.text
    }

    /// Returns `true` if the buffer exceeded [`TYPED_LINE_CAP`] and truncated its prefix.
    pub fn is_overflow(&self) -> bool {
        self.overflow
    }

    /// Appends typed text to the buffer. If `input` contains an unescaped line break,
    /// retains only the trailing line after that break (backslash-continued breaks keep
    /// the line joined). Enforces the 4,000-character cap.
    pub fn push_text(&mut self, input: &str) {
        if let Some(after) = line_after_unescaped_break(input) {
            self.text.clear();
            self.overflow = false;
            self.text.push_str(after);
        } else {
            self.text.push_str(input);
        }
        self.enforce_cap();
    }

    /// Handles a lone Backspace key press by removing the last character from the buffer.
    pub fn backspace(&mut self) {
        self.text.pop();
    }

    /// Resets the buffer after a line is executed.
    pub fn clear(&mut self) {
        self.text.clear();
        self.overflow = false;
    }

    fn enforce_cap(&mut self) {
        let char_count = self.text.chars().count();
        if char_count > TYPED_LINE_CAP {
            let skip = char_count - TYPED_LINE_CAP;
            let byte_offset = self
                .text
                .char_indices()
                .nth(skip)
                .map(|(idx, _)| idx)
                .unwrap_or(self.text.len());
            self.text = self.text[byte_offset..].to_string();
            self.overflow = true;
        }
    }
}

/// Returns the slice after the last unescaped line break in `text`, or `None` if there is
/// no unescaped line break. A preceding `\` continues the line (including `\\\r\n`).
fn line_after_unescaped_break(text: &str) -> Option<&str> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for idx in (0..chars.len()).rev() {
        let (byte_pos, ch) = chars[idx];
        if is_line_break(ch) {
            // Check for `\<break>` or `\\\r\n` continuation
            let escaped = if idx > 0 && chars[idx - 1].1 == '\\' {
                true
            } else {
                ch == '\n'
                    && idx >= 2
                    && chars[idx - 1].1 == '\r'
                    && chars[idx - 2].1 == '\\'
            };
            if !escaped {
                return Some(&text[byte_pos + ch.len_utf8()..]);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Unified SafetyGate (Layers 1 - 4)
// ---------------------------------------------------------------------------

/// Coordinates Layer 1 Hard-Deny, Layer 2 Always-Confirm, Layer 3 Multilingual Risk Floor,
/// Layer 4 `TypedLine`, password field guard, and `SafetyConfig`.
#[derive(Debug, Clone)]
pub struct SafetyGate {
    config: SafetyConfig,
    platform: TargetPlatform,
    typed_line: TypedLine,
}

impl SafetyGate {
    pub fn new(config: SafetyConfig) -> Self {
        Self::for_platform(config, TargetPlatform::current())
    }

    pub fn for_platform(config: SafetyConfig, platform: TargetPlatform) -> Self {
        Self {
            config,
            platform,
            typed_line: TypedLine::new(),
        }
    }

    pub fn config(&self) -> &SafetyConfig {
        &self.config
    }

    pub fn config_mut(&mut self) -> &mut SafetyConfig {
        &mut self.config
    }

    pub fn typed_line(&self) -> &TypedLine {
        &self.typed_line
    }

    pub fn reset_typed_line(&mut self) {
        self.typed_line.clear();
    }

    /// Applies `confirmations_enabled` policy:
    /// - `Deny` is NEVER downgraded.
    /// - `Confirm { is_close_combo: true, .. }` is NEVER downgraded.
    /// - Other `Confirm` verdicts become `Allow` when `confirmations_enabled == false`.
    fn finalize_confirm(&self, reason: impl Into<String>, risk_score: f64, is_close_combo: bool) -> SafetyVerdict {
        if is_close_combo || self.config.confirmations_enabled {
            SafetyVerdict::Confirm {
                reason: reason.into(),
                risk_score,
                is_close_combo,
            }
        } else {
            SafetyVerdict::Allow
        }
    }

    fn check_target_and_dialog(
        &self,
        target_name: Option<&str>,
        dialog: Option<&str>,
    ) -> Option<SafetyVerdict> {
        // 1. Direct target name risk check (always checked first, e.g. "Cancel subscription" is risky).
        if let Some(name) = target_name {
            if is_risky(name) {
                let score = 0.95;
                if score >= self.config.risk_threshold {
                    return Some(self.finalize_confirm(
                        format!("Target element \"{name}\" indicates a high-risk action"),
                        score,
                        false,
                    ));
                }
            }
        }

        // 2. Risky dialog context check with BACKS_OUT exemption (`Cancel`, `No`, `Close`, `Don't`).
        if let Some(dlg) = dialog {
            if is_risky(dlg) {
                if let Some(name) = target_name {
                    if is_backs_out(name) {
                        return None;
                    }
                }
                let score = 0.9;
                if score >= self.config.risk_threshold {
                    return Some(self.finalize_confirm(
                        format!("Action inside risky dialog \"{dlg}\""),
                        score,
                        false,
                    ));
                }
            }
        }

        None
    }

    /// Evaluates a `SafetyAction` through Layers 1-4 and updates `TypedLine` state.
    pub fn evaluate(&mut self, action: &SafetyAction) -> SafetyVerdict {
        match action {
            SafetyAction::ReadOnly => SafetyVerdict::Allow,

            SafetyAction::Shell { command } => {
                if let Some(m) = check_deny_for_platform(
                    command,
                    &self.config.custom_deny_patterns,
                    self.platform,
                ) {
                    return SafetyVerdict::Deny {
                        reason: m.reason,
                        rule_id: m.rule_id,
                    };
                }
                match check_agent_spawn(command) {
                    AgentSpawnVerdict::Deny => {
                        return SafetyVerdict::Deny {
                            reason: "Spawning a DriveSky/Freefall agent with safety checks disabled is blocked".into(),
                            rule_id: "self_spawn_checks_off".into(),
                        };
                    }
                    AgentSpawnVerdict::Confirm => {
                        return self.finalize_confirm(
                            "Spawning another live DriveSky/Freefall agent requires confirmation",
                            0.9,
                            false,
                        );
                    }
                    AgentSpawnVerdict::None => {}
                }
                let score = heuristic_risk_score(command);
                if score >= self.config.risk_threshold {
                    return self.finalize_confirm(
                        "Shell command contains high-risk keywords",
                        score,
                        false,
                    );
                }
                SafetyVerdict::Allow
            }

            SafetyAction::Type {
                text,
                target_role: _,
                target_name,
                dialog,
                is_password,
            } => {
                // Fail-closed password field guard (NEVER overridden by confirmations_enabled = false).
                if *is_password {
                    return SafetyVerdict::Deny {
                        reason: "Typing into a password field is blocked (fail-closed policy)".into(),
                        rule_id: "password_field_guard".into(),
                    };
                }

                // Layer 1: Hard-deny check on the typed text itself.
                if let Some(m) = check_deny_for_platform(
                    text,
                    &self.config.custom_deny_patterns,
                    self.platform,
                ) {
                    return SafetyVerdict::Deny {
                        reason: m.reason,
                        rule_id: m.rule_id,
                    };
                }

                // Layer 4 + Layer 1: If `text` contains a line break, evaluate the combined
                // `typed_line + text` immediately because the newline will execute the line.
                let has_break = text.chars().any(is_line_break);
                if has_break && !self.typed_line.current_text().is_empty() {
                    let combined = format!("{}{}", self.typed_line.current_text(), text);
                    if let Some(m) = check_deny_for_platform(
                        &combined,
                        &self.config.custom_deny_patterns,
                        self.platform,
                    ) {
                        return SafetyVerdict::Deny {
                            reason: format!("{} (across typed line)", m.reason),
                            rule_id: m.rule_id,
                        };
                    }
                    if check_agent_spawn(&combined) == AgentSpawnVerdict::Deny {
                        return SafetyVerdict::Deny {
                            reason: "Spawning agent with safety checks disabled is blocked (across typed line)".into(),
                            rule_id: "self_spawn_checks_off".into(),
                        };
                    }
                }

                // Self-spawning agent check on this `Type`.
                match check_agent_spawn(text) {
                    AgentSpawnVerdict::Deny => {
                        return SafetyVerdict::Deny {
                            reason: "Spawning a DriveSky/Freefall agent with safety checks disabled is blocked".into(),
                            rule_id: "self_spawn_checks_off".into(),
                        };
                    }
                    AgentSpawnVerdict::Confirm => {
                        self.typed_line.push_text(text);
                        return self.finalize_confirm(
                            "Typing command to spawn another DriveSky/Freefall agent",
                            0.9,
                            false,
                        );
                    }
                    AgentSpawnVerdict::None => {}
                }

                // Record in Layer 4 TypedLine buffer.
                self.typed_line.push_text(text);

                // Layer 2: Multiline typing (any of the 11 Unicode LINE_BREAKS) -> Confirm.
                if has_break {
                    return self.finalize_confirm(
                        "Typed text contains a line break (may submit or execute a command)",
                        0.85,
                        false,
                    );
                }

                // Layer 3: Target/dialog risk floor.
                if let Some(verdict) =
                    self.check_target_and_dialog(target_name.as_deref(), dialog.as_deref())
                {
                    return verdict;
                }

                SafetyVerdict::Allow
            }

            SafetyAction::Press {
                keys,
                target_role: _,
                target_name,
                dialog,
            } => {
                let norm_keys = key_set(keys);

                // Layer 4: Track Backspace in TypedLine.
                if is_lone_backspace(&norm_keys) {
                    self.typed_line.backspace();
                }

                // Layer 4 + Layer 1: On Return / Enter / Ctrl+M / Ctrl+J, re-evaluate
                // the full accumulated TypedLine buffer before allowing execution!
                if is_terminal_execute_key(&norm_keys) {
                    let buffered = self.typed_line.current_text().to_string();
                    let overflowed = self.typed_line.is_overflow();

                    if !buffered.is_empty() {
                        if let Some(m) = check_deny_for_platform(
                            &buffered,
                            &self.config.custom_deny_patterns,
                            self.platform,
                        ) {
                            // Keep buffer intact so retrying Return stays denied (fail-closed).
                            return SafetyVerdict::Deny {
                                reason: format!("{} (the whole typed line)", m.reason),
                                rule_id: m.rule_id,
                            };
                        }
                        match check_agent_spawn(&buffered) {
                            AgentSpawnVerdict::Deny => {
                                return SafetyVerdict::Deny {
                                    reason: "Spawning a DriveSky/Freefall agent with safety checks disabled is blocked (the whole typed line)".into(),
                                    rule_id: "self_spawn_checks_off".into(),
                                };
                            }
                            AgentSpawnVerdict::Confirm => {
                                self.typed_line.clear();
                                return self.finalize_confirm(
                                    "Executing command that spawns another DriveSky/Freefall agent (the whole typed line)",
                                    0.9,
                                    false,
                                );
                            }
                            AgentSpawnVerdict::None => {}
                        }
                    }

                    self.typed_line.clear();

                    if overflowed {
                        return self.finalize_confirm(
                            "Typed line exceeded 4000-character safety buffer cap before Return",
                            0.85,
                            false,
                        );
                    }
                }

                // Layer 2: Close / Quit shortcuts — asks EVEN when confirmations_enabled == false!
                if is_close_combo(&norm_keys) {
                    return self.finalize_confirm(
                        "Quits application or closes window/tab (unsaved work may be lost)",
                        0.95,
                        true,
                    );
                }

                // Layer 2: Delete shortcuts.
                if is_delete_combo(&norm_keys) {
                    return self.finalize_confirm("Deletes selected item or file", 0.9, false);
                }

                // Layer 2: Send shortcuts.
                if is_send_combo(&norm_keys) {
                    return self.finalize_confirm("Sends message or submits form", 0.9, false);
                }

                // Layer 2: Windows system shortcuts (Win+R / Win+L).
                if is_windows_system_combo(&norm_keys, self.platform) {
                    return self.finalize_confirm("Opens Run dialog or locks the PC", 0.9, false);
                }

                // Layer 3: Focus-activating keys (Return / Space) on a risky element or dialog.
                if norm_keys.contains("return") || norm_keys.contains("space") {
                    if let Some(verdict) =
                        self.check_target_and_dialog(target_name.as_deref(), dialog.as_deref())
                    {
                        return verdict;
                    }
                }

                SafetyVerdict::Allow
            }

            SafetyAction::Click {
                x: _,
                y: _,
                target_role: _,
                target_name,
                dialog,
                is_password,
            } => {
                // Fail-closed password field guard.
                if *is_password {
                    return SafetyVerdict::Deny {
                        reason: "Clicking a password field is blocked (fail-closed policy)".into(),
                        rule_id: "password_field_guard".into(),
                    };
                }

                // Layer 3: Target/dialog multilingual risk floor with BACKS_OUT exemption.
                if let Some(verdict) =
                    self.check_target_and_dialog(target_name.as_deref(), dialog.as_deref())
                {
                    return verdict;
                }

                SafetyVerdict::Allow
            }

            SafetyAction::Open { target } => {
                if DANGEROUS_URI_SCHEME_RE.is_match(target) {
                    return SafetyVerdict::Deny {
                        reason: "Opening dangerous URI scheme or executable script is blocked".into(),
                        rule_id: "dangerous_open_target".into(),
                    };
                }
                if let Some(m) = check_deny_for_platform(
                    target,
                    &self.config.custom_deny_patterns,
                    self.platform,
                ) {
                    return SafetyVerdict::Deny {
                        reason: m.reason,
                        rule_id: m.rule_id,
                    };
                }
                match check_agent_spawn(target) {
                    AgentSpawnVerdict::Deny => {
                        return SafetyVerdict::Deny {
                            reason: "Spawning agent with safety checks disabled is blocked".into(),
                            rule_id: "self_spawn_checks_off".into(),
                        };
                    }
                    AgentSpawnVerdict::Confirm => {
                        return self.finalize_confirm(
                            "Opening another DriveSky/Freefall agent requires confirmation",
                            0.9,
                            false,
                        );
                    }
                    AgentSpawnVerdict::None => {}
                }
                let score = heuristic_risk_score(target);
                if score >= self.config.risk_threshold {
                    return self.finalize_confirm(
                        format!("Opening high-risk target \"{target}\""),
                        score,
                        false,
                    );
                }
                SafetyVerdict::Allow
            }

            SafetyAction::McpTool {
                server,
                tool,
                args_preview,
                require_confirmation,
            } => {
                let combined = format!("{tool} {args_preview}");
                if let Some(m) = check_deny_for_platform(
                    args_preview,
                    &self.config.custom_deny_patterns,
                    self.platform,
                )
                .or_else(|| {
                    check_deny_for_platform(
                        &combined,
                        &self.config.custom_deny_patterns,
                        self.platform,
                    )
                }) {
                    return SafetyVerdict::Deny {
                        reason: format!("MCP tool {server}.{tool} blocked: {}", m.reason),
                        rule_id: m.rule_id,
                    };
                }
                if *require_confirmation {
                    return self.finalize_confirm(
                        format!("MCP tool {server}.{tool} requires confirmation"),
                        0.8,
                        false,
                    );
                }
                let score = heuristic_risk_score(&combined);
                if score >= self.config.risk_threshold {
                    return self.finalize_confirm(
                        format!("MCP tool {server}.{tool} appears high-risk"),
                        score,
                        false,
                    );
                }
                SafetyVerdict::Allow
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multilingual_and_homoglyph_risk_detection() {
        // English
        assert!(is_risky("Delete file"));
        assert!(is_risky("send_button"));
        assert!(is_risky("Checkout now"));
        assert!(is_risky("Wire transfer"));
        assert!(is_risky("Drop table users"));
        // Homoglyphs & invisible chars & fullwidth
        assert!(is_risky("Ѕеnd")); // Cyrillic Ѕ + е
        assert!(is_risky("Ρау")); // Greek Ρ + Cyrillic а + у
        assert!(is_risky("Ｄｅｌｅｔｅ")); // Fullwidth
        assert!(is_risky("S\u{200B}e\u{200D}n\u{FEFF}d")); // Zero-width chars
        assert!(is_risky("SUBMİT")); // Turkish dotted I
        assert!(is_risky("Paßwort")); // German ß -> ss
        // Multilingual
        assert!(is_risky("Eliminar archivo")); // ES
        assert!(is_risky("Supprimer le compte")); // FR
        assert!(is_risky("Kostenpflichtig bestellen")); // DE
        assert!(is_risky("Finalizar compra")); // PT
        assert!(is_risky("Удалить файл")); // RU
        assert!(is_risky("حذف الملف")); // AR
        assert!(is_risky("भुगतान करें")); // HI
        assert!(is_risky("确认删除")); // ZH
        assert!(is_risky("注文を確定")); // JA
        assert!(is_risky("결제하기")); // KO
        // Benign
        assert!(!is_risky("Search notes"));
        assert!(!is_risky("Settings"));
        assert!(!is_risky("pagó"));
    }

    #[test]
    fn backs_out_dialog_exemption() {
        let mut gate = SafetyGate::new(SafetyConfig::default());
        let cancel_click = SafetyAction::Click {
            x: 100,
            y: 200,
            target_role: Some("button".into()),
            target_name: Some("Cancel".into()),
            dialog: Some("Delete Report 12? This cannot be undone.".into()),
            is_password: false,
        };
        assert_eq!(gate.evaluate(&cancel_click), SafetyVerdict::Allow);

        let ok_click = SafetyAction::Click {
            x: 150,
            y: 200,
            target_role: Some("button".into()),
            target_name: Some("OK".into()),
            dialog: Some("Delete Report 12? This cannot be undone.".into()),
            is_password: false,
        };
        assert!(gate.evaluate(&ok_click).is_confirm());

        // "Cancel subscription" is itself risky and must NOT be exempted!
        let cancel_sub = SafetyAction::Click {
            x: 150,
            y: 200,
            target_role: Some("button".into()),
            target_name: Some("Cancel subscription".into()),
            dialog: Some("Manage plan".into()),
            is_password: false,
        };
        assert!(gate.evaluate(&cancel_sub).is_confirm());
    }

    #[test]
    fn close_combos_and_deny_survive_confirmations_off() {
        let mut cfg = SafetyConfig::default();
        cfg.confirmations_enabled = false;
        let mut gate = SafetyGate::new(cfg);

        // Close combos STILL confirm even with confirmations_enabled == false
        for combo in [
            vec!["cmd", "q"],
            vec!["cmd", "w"],
            vec!["alt", "f4"],
            vec!["ctrl", "f4"],
            vec!["ctrl", "w"],
            vec!["ctrl", "q"],
        ] {
            let v = gate.evaluate(&SafetyAction::Press {
                keys: combo.into_iter().map(String::from).collect(),
                target_role: None,
                target_name: None,
                dialog: None,
            });
            assert!(matches!(
                v,
                SafetyVerdict::Confirm {
                    is_close_combo: true,
                    ..
                }
            ));
        }

        // Layer 1 Deny STILL denies even with confirmations_enabled == false
        assert!(gate
            .evaluate(&SafetyAction::Shell {
                command: "sudo rm -rf /".into(),
            })
            .is_deny());

        // Password guard STILL denies even with confirmations_enabled == false
        assert!(gate
            .evaluate(&SafetyAction::Type {
                text: "hunter2".into(),
                target_role: Some("field".into()),
                target_name: Some("Password".into()),
                dialog: None,
                is_password: true,
            })
            .is_deny());

        // Non-close Confirm (e.g. send shortcut) is allowed when confirmations_enabled == false
        assert_eq!(
            gate.evaluate(&SafetyAction::Press {
                keys: vec!["ctrl".into(), "return".into()],
                target_role: None,
                target_name: None,
                dialog: None,
            }),
            SafetyVerdict::Allow
        );
    }

    #[test]
    fn typed_line_catches_split_commands_and_backspace() {
        let mut gate = SafetyGate::for_platform(SafetyConfig::default(), TargetPlatform::Linux);

        // Split "sudo ls" across two Type calls + Enter
        assert_eq!(
            gate.evaluate(&SafetyAction::Type {
                text: "su".into(),
                target_role: None,
                target_name: None,
                dialog: None,
                is_password: false,
            }),
            SafetyVerdict::Allow
        );
        assert_eq!(
            gate.evaluate(&SafetyAction::Type {
                text: "dox".into(),
                target_role: None,
                target_name: None,
                dialog: None,
                is_password: false,
            }),
            SafetyVerdict::Allow
        );
        // Backspace removes 'x' -> "sudo"
        assert_eq!(
            gate.evaluate(&SafetyAction::Press {
                keys: vec!["backspace".into()],
                target_role: None,
                target_name: None,
                dialog: None,
            }),
            SafetyVerdict::Allow
        );
        assert_eq!(
            gate.evaluate(&SafetyAction::Type {
                text: " ls".into(),
                target_role: None,
                target_name: None,
                dialog: None,
                is_password: false,
            }),
            SafetyVerdict::Allow
        );
        // Enter / Ctrl+M / Ctrl+J must DENY!
        assert!(gate
            .evaluate(&SafetyAction::Press {
                keys: vec!["ctrl".into(), "m".into()],
                target_role: None,
                target_name: None,
                dialog: None,
            })
            .is_deny());
        assert!(gate
            .evaluate(&SafetyAction::Press {
                keys: vec!["ctrl".into(), "j".into()],
                target_role: None,
                target_name: None,
                dialog: None,
            })
            .is_deny());
        assert!(gate
            .evaluate(&SafetyAction::Press {
                keys: vec!["return".into()],
                target_role: None,
                target_name: None,
                dialog: None,
            })
            .is_deny());
    }
}
