use std::collections::HashSet;

use drivesky_core::{CoordinateMapper, CoordinateSpace, Rect};
use serde::{Deserialize, Serialize};

use crate::commands::{Command, DrawCommand, MAX_WAIT_MS, MouseButton, validate_open_target};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IgnoreReason {
    Empty,
    CodeFence,
    CapitalizedProse,
    Comment,
    NonCommandText,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedLine {
    Command { raw: String, command: Command },
    Ignored { raw: String, reason: IgnoreReason },
    Error { raw: String, message: String },
}

impl ParsedLine {
    pub fn is_command(&self) -> bool {
        matches!(self, Self::Command { .. })
    }

    pub fn command(&self) -> Option<&Command> {
        match self {
            Self::Command { command, .. } => Some(command),
            _ => None,
        }
    }

    pub fn into_command(self) -> Option<Command> {
        match self {
            Self::Command { command, .. } => Some(command),
            _ => None,
        }
    }
}

/// Deduplicates streaming chunk retries (both sequence-ID replays and cumulative prefix snapshots)
/// without falsely dropping legitimate repeated short tokens like `"0"`, `" "`, or `"\n"`.
#[derive(Debug, Clone, Default)]
pub struct StreamGuard {
    seen_ids: HashSet<u64>,
    accumulated: String,
}

impl StreamGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.seen_ids.clear();
        self.accumulated.clear();
    }

    /// Accepts an incoming stream chunk with an optional monotonic chunk ID.
    ///
    /// - If `chunk_id` was already observed, returns an empty string (duplicate retry suppressed).
    /// - If `delta` is a cumulative snapshot that begins with the full accumulated stream so far
    ///   (and `accumulated` has at least 8 bytes), returns only the newly appended suffix.
    /// - If `delta` is an exact replay of the entire accumulated buffer (>= 8 bytes), returns empty.
    pub fn accept_chunk(&mut self, chunk_id: Option<u64>, delta: &str) -> String {
        if delta.is_empty() {
            return String::new();
        }
        if let Some(id) = chunk_id {
            if !self.seen_ids.insert(id) {
                return String::new();
            }
        }
        if self.accumulated.len() >= 8 {
            if delta == self.accumulated {
                return String::new();
            }
            if let Some(suffix) = delta.strip_prefix(self.accumulated.as_str()) {
                self.accumulated.push_str(suffix);
                return suffix.to_string();
            }
        }
        self.accumulated.push_str(delta);
        delta.to_string()
    }

    /// Convenience helper for cumulative retry snapshots (where a provider resends full text so far).
    pub fn accept_snapshot(&mut self, full_so_far: &str) -> String {
        if full_so_far.is_empty() {
            return String::new();
        }
        if let Some(suffix) = full_so_far.strip_prefix(self.accumulated.as_str()) {
            self.accumulated.push_str(suffix);
            return suffix.to_string();
        }
        if self.accumulated.starts_with(full_so_far) {
            return String::new();
        }
        // Diverged snapshot on retry: find longest common byte boundary prefix.
        let common_bytes = longest_common_char_prefix_bytes(&self.accumulated, full_so_far);
        let suffix = &full_so_far[common_bytes..];
        self.accumulated = full_so_far.to_string();
        suffix.to_string()
    }

    pub fn accumulated(&self) -> &str {
        &self.accumulated
    }
}

fn longest_common_char_prefix_bytes(a: &str, b: &str) -> usize {
    let mut len = 0;
    for (ca, cb) in a.chars().zip(b.chars()) {
        if ca == cb {
            len += ca.len_utf8();
        } else {
            break;
        }
    }
    len
}

/// Incremental streaming parser for DriveSky / Freefall DSL output.
#[derive(Debug, Clone)]
pub struct LineParser {
    buffer: String,
    in_code_fence: bool,
    coordinate_space: CoordinateSpace,
    mapper: Option<CoordinateMapper>,
    guard: StreamGuard,
}

impl Default for LineParser {
    fn default() -> Self {
        Self::new()
    }
}

impl LineParser {
    pub fn new() -> Self {
        Self {
            buffer: String::new(),
            in_code_fence: false,
            coordinate_space: CoordinateSpace::Pixels,
            mapper: None,
            guard: StreamGuard::new(),
        }
    }

    pub fn with_coordinate_space(
        coordinate_space: CoordinateSpace,
        frame_width: u32,
        frame_height: u32,
    ) -> Self {
        let w = frame_width.max(1);
        let h = frame_height.max(1);
        Self {
            buffer: String::new(),
            in_code_fence: false,
            coordinate_space,
            mapper: Some(CoordinateMapper::new(Rect::new(0, 0, w as i32, h as i32), w, h)),
            guard: StreamGuard::new(),
        }
    }

    pub fn set_coordinate_space(
        &mut self,
        coordinate_space: CoordinateSpace,
        frame_width: u32,
        frame_height: u32,
    ) {
        let w = frame_width.max(1);
        let h = frame_height.max(1);
        self.coordinate_space = coordinate_space;
        self.mapper = Some(CoordinateMapper::new(Rect::new(0, 0, w as i32, h as i32), w, h));
    }

    pub fn reset(&mut self) {
        self.buffer.clear();
        self.in_code_fence = false;
        self.guard.reset();
    }

    /// Feeds a text delta from a streaming LLM response and returns all newly completed parsed lines.
    pub fn feed(&mut self, delta: &str) -> Vec<ParsedLine> {
        self.feed_with_id(None, delta)
    }

    /// Feeds a text delta with an optional retry-dedup chunk ID.
    pub fn feed_with_id(&mut self, chunk_id: Option<u64>, delta: &str) -> Vec<ParsedLine> {
        let accepted = self.guard.accept_chunk(chunk_id, delta);
        if accepted.is_empty() {
            return Vec::new();
        }
        self.buffer.push_str(&accepted);
        let mut results = Vec::new();
        while let Some(newline_idx) = self.buffer.find('\n') {
            let line = self.buffer[..newline_idx].trim_end_matches('\r').to_string();
            self.buffer.drain(..=newline_idx);
            results.extend(self.parse_line(&line));
        }
        results
    }

    /// Flushes any trailing buffered text without a terminating newline at end-of-stream.
    pub fn flush(&mut self) -> Vec<ParsedLine> {
        if self.buffer.is_empty() {
            return Vec::new();
        }
        let trailing = std::mem::take(&mut self.buffer);
        let line = trailing.trim_end_matches('\r');
        self.parse_line(line)
    }

    /// Parses a single complete line (which may contain multiple commands per Freefall #1052).
    pub fn parse_line(&mut self, raw_line: &str) -> Vec<ParsedLine> {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            return vec![ParsedLine::Ignored {
                raw: raw_line.to_string(),
                reason: IgnoreReason::Empty,
            }];
        }

        // Toggle markdown code fence markers.
        if trimmed.starts_with("```") {
            self.in_code_fence = !self.in_code_fence;
            return vec![ParsedLine::Ignored {
                raw: raw_line.to_string(),
                reason: IgnoreReason::CodeFence,
            }];
        }

        let normalized = normalize_line_chrome(trimmed);
        if normalized.is_empty() {
            return vec![ParsedLine::Ignored {
                raw: raw_line.to_string(),
                reason: IgnoreReason::Empty,
            }];
        }

        if normalized.starts_with("//") || normalized.starts_with('#') {
            return vec![ParsedLine::Ignored {
                raw: raw_line.to_string(),
                reason: IgnoreReason::Comment,
            }];
        }

        // Capitalized prose guard: DSL verbs are strictly lowercase, so capitalized lines like
        // "Click the Submit button" or "Wait for the window to load." are natural prose, not commands.
        if let Some(first_ch) = normalized.chars().next() {
            if first_ch.is_uppercase() {
                return vec![ParsedLine::Ignored {
                    raw: raw_line.to_string(),
                    reason: IgnoreReason::CapitalizedProse,
                }];
            }
        }

        let segments = parse_multi_commands(&normalized);
        if segments.is_empty() {
            return vec![ParsedLine::Ignored {
                raw: raw_line.to_string(),
                reason: IgnoreReason::NonCommandText,
            }];
        }

        let mut out = Vec::with_capacity(segments.len());
        for seg in segments {
            match seg {
                ParsedLine::Command { raw, mut command } => {
                    if let Command::Draw(ref mut draw) = command {
                        draw.sanitize();
                    }
                    if let Err(err) = command.validate(false) {
                        out.push(ParsedLine::Error {
                            raw,
                            message: err.to_string(),
                        });
                        continue;
                    }
                    let final_cmd = if self.coordinate_space == CoordinateSpace::Norm1000 {
                        if let Some(mapper) = self.mapper.as_ref() {
                            match command.map_coordinates(mapper, self.coordinate_space) {
                                Ok(mapped) => mapped,
                                Err(err) => {
                                    out.push(ParsedLine::Error {
                                        raw,
                                        message: err.to_string(),
                                    });
                                    continue;
                                }
                            }
                        } else {
                            command
                        }
                    } else {
                        command
                    };
                    out.push(ParsedLine::Command {
                        raw,
                        command: final_cmd,
                    });
                }
                other => out.push(other),
            }
        }
        out
    }
}

/// Normalizes smart quotes and strips markdown bullets, numbered prefixes, and inline backticks.
pub fn normalize_smart_quotes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{00AB}' | '\u{00BB}' => {
                out.push('"');
            }
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => {
                out.push('\'');
            }
            _ => out.push(ch),
        }
    }
    out
}

fn normalize_line_chrome(input: &str) -> String {
    let s = normalize_smart_quotes(input);
    let mut current = s.trim();

    // Strip leading markdown blockquote / bullets repeatedly.
    loop {
        let stripped = current
            .strip_prefix("- ")
            .or_else(|| current.strip_prefix("* "))
            .or_else(|| current.strip_prefix("• "))
            .or_else(|| current.strip_prefix("◦ "))
            .or_else(|| current.strip_prefix("▪ "))
            .or_else(|| current.strip_prefix("> "))
            .or_else(|| strip_numbered_list_prefix(current));
        if let Some(next) = stripped {
            current = next.trim();
        } else {
            break;
        }
    }

    // Strip wrapping inline backticks (e.g. `` `click 100 200` ``).
    if current.len() >= 2 && current.starts_with('`') && current.ends_with('`') {
        let inner = current[1..current.len() - 1].trim();
        if !inner.contains('`') {
            current = inner;
        }
    }

    current.to_string()
}

fn strip_numbered_list_prefix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || i > 3 || i >= bytes.len() {
        return None;
    }
    if (bytes[i] == b'.' || bytes[i] == b')')
        && i + 1 < bytes.len()
        && bytes[i + 1].is_ascii_whitespace()
    {
        return Some(s[i + 1..].trim_start());
    }
    None
}

/// Checks if a word is a recognized DriveSky DSL verb (lowercase).
fn is_known_verb(word: &str) -> bool {
    matches!(
        word,
        "move"
            | "click"
            | "right_click"
            | "middle_click"
            | "double_click"
            | "doubleclick"
            | "dblclick"
            | "dclick"
            | "drag"
            | "scroll"
            | "type"
            | "type_text"
            | "press"
            | "hold"
            | "release"
            | "el_press"
            | "el_type"
            | "el_focus"
            | "el_point"
            | "el"
            | "open"
            | "copy_region"
            | "inspect"
            | "wait"
            | "say"
            | "ask"
            | "note"
            | "done"
            | "task"
            | "task_op"
            | "point"
            | "point_prompt"
            | "mcp"
            | "mcp_call"
            | "draw"
            | "draw_box"
            | "draw_highlight"
            | "draw_circle"
            | "draw_ellipse"
            | "draw_line"
            | "draw_arrow"
            | "draw_stroke"
            | "draw_step"
            | "draw_label"
            | "draw_card"
            | "draw_text"
            | "draw_pen"
            | "draw_marker"
            | "draw_erase"
            | "draw_clear"
            | "draw_answer"
    )
}

/// Parses one or more commands from a single normalized line (fixing Freefall #1052).
fn parse_multi_commands(line: &str) -> Vec<ParsedLine> {
    let mut results = Vec::new();
    let mut cursor = 0usize;
    let total = line.len();

    while cursor < total {
        // Skip leading whitespace and command separators (`;`, `&&`).
        cursor = skip_separators(line, cursor);
        if cursor >= total {
            break;
        }

        let start = cursor;
        let rest = &line[cursor..];

        // Extract leading identifier (allowing `draw.box` dot notation for function calls).
        let (verb_token, after_verb_rel) = read_verb_token(rest);
        if verb_token.is_empty() {
            break;
        }

        let normalized_verb = verb_token.replace('.', "_");
        if !is_known_verb(&normalized_verb) {
            // If we haven't parsed any command on this line yet, treat whole line as non-command text.
            if results.is_empty() {
                return Vec::new();
            }
            // Otherwise record parse error for trailing junk and stop.
            results.push(ParsedLine::Error {
                raw: rest.trim().to_string(),
                message: format!("unknown trailing DSL verb '{verb_token}'"),
            });
            break;
        }

        let after_verb = &rest[after_verb_rel..];

        // Function-call syntax: `click(10, 20)`, `draw.box(10, 20, 100, 50, "Target")`.
        if after_verb.starts_with('(') {
            if let Some((args_inner, close_rel)) = extract_paren_group(after_verb) {
                let consumed_end = start + after_verb_rel + close_rel + 1;
                let raw_seg = line[start..consumed_end].trim().to_string();
                let args = split_func_args(args_inner);
                match build_command_from_args(&normalized_verb, &args) {
                    Ok(cmd) => results.push(ParsedLine::Command {
                        raw: raw_seg,
                        command: cmd,
                    }),
                    Err(msg) => results.push(ParsedLine::Error {
                        raw: raw_seg,
                        message: msg,
                    }),
                }
                cursor = consumed_end;
                continue;
            } else {
                results.push(ParsedLine::Error {
                    raw: rest.trim().to_string(),
                    message: format!("unclosed parenthesis in '{verb_token}(...'"),
                });
                break;
            }
        }

        // Whitespace / space-separated syntax with multi-command lookahead!
        let (parsed, consumed_bytes) = parse_space_command(&normalized_verb, rest, after_verb_rel);
        results.push(parsed);
        if consumed_bytes == 0 {
            break;
        }
        cursor = start + consumed_bytes;
    }

    results
}

fn skip_separators(line: &str, mut pos: usize) -> usize {
    let bytes = line.as_bytes();
    while pos < bytes.len() {
        let ch = bytes[pos];
        if ch.is_ascii_whitespace() || ch == b';' {
            pos += 1;
        } else if ch == b'&' && pos + 1 < bytes.len() && bytes[pos + 1] == b'&' {
            pos += 2;
        } else {
            break;
        }
    }
    pos
}

fn read_verb_token(s: &str) -> (&str, usize) {
    let mut end = 0;
    for (idx, ch) in s.char_indices() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    (&s[..end], end)
}

fn extract_paren_group(s: &str) -> Option<(&str, usize)> {
    if !s.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((&s[1..idx], idx));
                }
            }
            _ => {}
        }
    }
    None
}

#[derive(Debug, Clone)]
struct ArgToken {
    value: String,
    quoted: bool,
    end: usize,
}

fn split_func_args(inner: &str) -> Vec<ArgToken> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut was_quoted = false;
    let mut escaped = false;
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;

    for (idx, ch) in inner.char_indices() {
        if escaped {
            cur.push(unescape_char(ch));
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' if brace_depth == 0 && bracket_depth == 0 && cur.trim().is_empty() => {
                quote = Some(ch);
                was_quoted = true;
            }
            '{' => {
                brace_depth += 1;
                cur.push(ch);
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                cur.push(ch);
            }
            '[' => {
                bracket_depth += 1;
                cur.push(ch);
            }
            ']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if brace_depth == 0 && bracket_depth == 0 => {
                let val = if was_quoted {
                    cur.clone()
                } else {
                    cur.trim().to_string()
                };
                if was_quoted || !val.is_empty() {
                    tokens.push(ArgToken {
                        value: val,
                        quoted: was_quoted,
                        end: idx,
                    });
                }
                cur.clear();
                was_quoted = false;
            }
            _ => cur.push(ch),
        }
    }

    let val = if was_quoted {
        cur
    } else {
        cur.trim().to_string()
    };
    if was_quoted || !val.is_empty() {
        tokens.push(ArgToken {
            value: val,
            quoted: was_quoted,
            end: inner.len(),
        });
    }
    tokens
}

fn unescape_char(ch: char) -> char {
    match ch {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        '\\' => '\\',
        '"' => '"',
        '\'' => '\'',
        other => other,
    }
}

/// Tokenizes space-separated arguments starting at `offset` in `s`, stopping at unquoted `;` or `&&`.
fn scan_next_token(s: &str, mut pos: usize) -> Option<ArgToken> {
    let bytes = s.as_bytes();
    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos >= bytes.len() {
        return None;
    }
    if bytes[pos] == b';' || (bytes[pos] == b'&' && pos + 1 < bytes.len() && bytes[pos + 1] == b'&')
    {
        return None;
    }
    let start = pos;
    let first = s[pos..].chars().next()?;
    if first == '"' || first == '\'' {
        let quote = first;
        pos += quote.len_utf8();
        let mut val = String::new();
        let mut escaped = false;
        while pos < s.len() {
            let ch = s[pos..].chars().next()?;
            pos += ch.len_utf8();
            if escaped {
                val.push(unescape_char(ch));
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                break;
            } else {
                val.push(ch);
            }
        }
        return Some(ArgToken {
            value: val,
            quoted: true,
            end: pos,
        });
    }

    // JSON object / array token (e.g. for `mcp server tool {"path": "/tmp"}`).
    if first == '{' || first == '[' {
        let open = first;
        let close = if open == '{' { '}' } else { ']' };
        let mut depth = 0usize;
        let mut quote: Option<char> = None;
        let mut escaped = false;
        while pos < s.len() {
            let ch = s[pos..].chars().next()?;
            pos += ch.len_utf8();
            if escaped {
                escaped = false;
                continue;
            }
            if let Some(q) = quote {
                if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
                continue;
            }
            if ch == '"' {
                quote = Some('"');
            } else if ch == open {
                depth += 1;
            } else if ch == close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
        }
        return Some(ArgToken {
            value: s[start..pos].to_string(),
            quoted: false,
            end: pos,
        });
    }

    // Plain unquoted word (strips trailing comma for convenience like `click 100, 200`).
    while pos < s.len() {
        let ch = s[pos..].chars().next()?;
        if ch.is_ascii_whitespace() || ch == ';' {
            break;
        }
        if ch == '&' && s[pos..].starts_with("&&") {
            break;
        }
        pos += ch.len_utf8();
    }
    let raw_tok = s[start..pos].trim_end_matches(',');
    Some(ArgToken {
        value: raw_tok.to_string(),
        quoted: false,
        end: pos,
    })
}

/// Finds an unquoted `;` (or `&&`) followed by a recognized DSL verb, returning the byte offset of `;`.
fn find_next_command_boundary_in_free_text(s: &str, from: usize) -> usize {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (rel, ch) in s[from..].char_indices() {
        let idx = from + rel;
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            ';' => {
                let after = s[idx + 1..].trim_start();
                let (tok, _) = read_verb_token(after);
                if is_known_verb(&tok.replace('.', "_")) {
                    return idx;
                }
            }
            _ => {}
        }
    }
    s.len()
}

fn parse_space_command(verb: &str, rest: &str, after_verb: usize) -> (ParsedLine, usize) {
    let mut pos = after_verb;

    // Normalize two-word verbs: `el press` -> `el_press`, `draw box` -> `draw_box`, `copy region` -> `copy_region`.
    let effective_verb: String = if verb == "el" {
        if let Some(sub) = scan_next_token(rest, pos) {
            pos = sub.end;
            format!("el_{}", sub.value)
        } else {
            return (
                ParsedLine::Error {
                    raw: rest.trim().to_string(),
                    message: "incomplete 'el' command".into(),
                },
                rest.len(),
            );
        }
    } else if verb == "draw" {
        if let Some(sub) = scan_next_token(rest, pos) {
            pos = sub.end;
            format!("draw_{}", sub.value)
        } else {
            return (
                ParsedLine::Error {
                    raw: rest.trim().to_string(),
                    message: "incomplete 'draw' command".into(),
                },
                rest.len(),
            );
        }
    } else {
        verb.to_string()
    };

    // Handle free-text verbs (`say`, `ask`, `note`, `done`, `point`, `type`, `el_type`, `draw_answer`).
    match effective_verb.as_str() {
        "say" | "ask" | "note" | "done" | "point" | "point_prompt" => {
            let boundary = find_next_command_boundary_in_free_text(rest, pos);
            let payload_slice = rest[pos..boundary].trim();
            let text = unquote_if_wrapped(payload_slice);
            let raw = rest[..boundary].trim().to_string();
            let args = if text.is_empty() && effective_verb == "done" {
                Vec::new()
            } else {
                vec![ArgToken {
                    value: text,
                    quoted: true,
                    end: boundary,
                }]
            };
            return match build_command_from_args(&effective_verb, &args) {
                Ok(cmd) => (ParsedLine::Command { raw, command: cmd }, boundary),
                Err(msg) => (ParsedLine::Error { raw, message: msg }, boundary),
            };
        }
        "type" | "type_text" => {
            let trimmed_start = skip_ws(rest, pos);
            if trimmed_start < rest.len()
                && (rest.as_bytes()[trimmed_start] == b'"' || rest.as_bytes()[trimmed_start] == b'\'')
            {
                if let Some(tok) = scan_next_token(rest, trimmed_start) {
                    let end = tok.end;
                    let raw = rest[..end].trim().to_string();
                    return match build_command_from_args("type", &[tok]) {
                        Ok(cmd) => (ParsedLine::Command { raw, command: cmd }, end),
                        Err(msg) => (ParsedLine::Error { raw, message: msg }, end),
                    };
                }
            }
            let boundary = find_next_command_boundary_in_free_text(rest, pos);
            let text = rest[pos..boundary].trim().to_string();
            let raw = rest[..boundary].trim().to_string();
            let args = vec![ArgToken {
                value: text,
                quoted: false,
                end: boundary,
            }];
            return match build_command_from_args("type", &args) {
                Ok(cmd) => (ParsedLine::Command { raw, command: cmd }, boundary),
                Err(msg) => (ParsedLine::Error { raw, message: msg }, boundary),
            };
        }
        "el_type" => {
            let Some(idx_tok) = scan_next_token(rest, pos) else {
                return (
                    ParsedLine::Error {
                        raw: rest.trim().to_string(),
                        message: "el_type requires <index> <text>".into(),
                    },
                    rest.len(),
                );
            };
            pos = idx_tok.end;
            let trimmed_start = skip_ws(rest, pos);
            if trimmed_start < rest.len()
                && (rest.as_bytes()[trimmed_start] == b'"' || rest.as_bytes()[trimmed_start] == b'\'')
            {
                if let Some(text_tok) = scan_next_token(rest, trimmed_start) {
                    let end = text_tok.end;
                    let raw = rest[..end].trim().to_string();
                    return match build_command_from_args("el_type", &[idx_tok, text_tok]) {
                        Ok(cmd) => (ParsedLine::Command { raw, command: cmd }, end),
                        Err(msg) => (ParsedLine::Error { raw, message: msg }, end),
                    };
                }
            }
            let boundary = find_next_command_boundary_in_free_text(rest, pos);
            let text = rest[pos..boundary].trim().to_string();
            let raw = rest[..boundary].trim().to_string();
            let text_tok = ArgToken {
                value: text,
                quoted: false,
                end: boundary,
            };
            return match build_command_from_args("el_type", &[idx_tok, text_tok]) {
                Ok(cmd) => (ParsedLine::Command { raw, command: cmd }, boundary),
                Err(msg) => (ParsedLine::Error { raw, message: msg }, boundary),
            };
        }
        "draw_answer" => {
            let boundary = find_next_command_boundary_in_free_text(rest, pos);
            let mut slice = rest[pos..boundary].trim();
            let mut keep = false;
            if let Some(stripped) = slice.strip_suffix(" keep") {
                keep = true;
                slice = stripped.trim();
            }
            let text = unquote_if_wrapped(slice);
            let raw = rest[..boundary].trim().to_string();
            let mut args = vec![ArgToken {
                value: text,
                quoted: true,
                end: boundary,
            }];
            if keep {
                args.push(ArgToken {
                    value: "keep".into(),
                    quoted: false,
                    end: boundary,
                });
            }
            return match build_command_from_args("draw_answer", &args) {
                Ok(cmd) => (ParsedLine::Command { raw, command: cmd }, boundary),
                Err(msg) => (ParsedLine::Error { raw, message: msg }, boundary),
            };
        }
        _ => {}
    }

    // Structured/fixed-arity & variadic commands: consume tokens carefully up to next command verb!
    let mut args: Vec<ArgToken> = Vec::new();
    let max_args = max_expected_args(&effective_verb);
    let mut last_end = pos;

    while args.len() < max_args {
        let Some(tok) = scan_next_token(rest, last_end) else {
            break;
        };

        // If we already have minimum required args and this unquoted token is a new DSL verb, stop!
        let min_args = min_expected_args(&effective_verb);
        if args.len() >= min_args
            && !tok.quoted
            && is_known_verb(&tok.value.replace('.', "_"))
        {
            break;
        }

        // For `click`, only accept optional 3rd/4th args if they look like a MouseButton or count.
        if effective_verb == "click" && args.len() >= 2 && !tok.quoted {
            if args.len() == 2 && MouseButton::parse(&tok.value).is_none() && tok.value.parse::<u8>().is_err() {
                break;
            }
            if args.len() == 3 && tok.value.parse::<u8>().is_err() {
                break;
            }
        }

        // For `open`, stop after 1 target token unless multi-word app name (no next known verb).
        if effective_verb == "open" && !args.is_empty() && !tok.quoted {
            if is_known_verb(&tok.value.replace('.', "_")) {
                break;
            }
            // If first arg already looks like a URL, don't absorb subsequent words.
            if args[0].value.contains("://") || args[0].value.starts_with("mailto:") {
                break;
            }
        }

        // For `el_point`, `draw_box`, `draw_circle`, `draw_ellipse`, `draw_arrow`, `draw_step`, `draw_label`, `draw_text`:
        // stop if an unquoted token is a known verb after required coords.
        last_end = tok.end;
        args.push(tok);
    }

    // For `open` with multi-word app names like `open Google Chrome`, join unquoted tokens.
    if effective_verb == "open" && args.len() > 1 {
        let joined = args
            .iter()
            .map(|t| t.value.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        args = vec![ArgToken {
            value: joined,
            quoted: false,
            end: last_end,
        }];
    }

    let raw = rest[..last_end].trim().to_string();
    match build_command_from_args(&effective_verb, &args) {
        Ok(cmd) => (ParsedLine::Command { raw, command: cmd }, last_end),
        Err(msg) => (ParsedLine::Error { raw, message: msg }, last_end.max(rest.len())),
    }
}

fn skip_ws(s: &str, mut pos: usize) -> usize {
    while pos < s.len() && s.as_bytes()[pos].is_ascii_whitespace() {
        pos += 1;
    }
    pos
}

fn unquote_if_wrapped(s: &str) -> String {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut escaped = false;
        for ch in inner.chars() {
            if escaped {
                out.push(unescape_char(ch));
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    s.to_string()
}

fn min_expected_args(verb: &str) -> usize {
    match verb {
        "draw_clear" | "done" => 0,
        "wait" | "hold" | "release" | "el_press" | "el_focus" | "el_point" | "open" | "press"
        | "task" | "task_op" => 1,
        "move" | "click" | "right_click" | "middle_click" | "double_click" | "doubleclick"
        | "dblclick" | "dclick" | "mcp" | "mcp_call" => 2,
        "draw_circle" | "draw_erase" | "draw_step" | "draw_label" | "draw_text" => 3,
        "drag" | "scroll" | "copy_region" | "inspect" | "draw_box" | "draw_highlight"
        | "draw_ellipse" | "draw_line" | "draw_arrow" | "draw_card" | "draw_stroke"
        | "draw_pen" | "draw_marker" => 4,
        _ => 1,
    }
}

fn max_expected_args(verb: &str) -> usize {
    match verb {
        "draw_clear" => 0,
        "wait" | "hold" | "release" | "el_press" | "el_focus" => 1,
        "move" | "right_click" | "middle_click" | "double_click" | "doubleclick" | "dblclick"
        | "dclick" => 2,
        "draw_erase" | "mcp" | "mcp_call" => 3,
        "click" | "drag" | "scroll" | "copy_region" | "inspect" => 4,
        "open" => 6,
        "press" | "task" | "task_op" | "el_point" => 8,
        "draw_stroke" | "draw_pen" | "draw_marker" => 256,
        _ => 16,
    }
}

fn parse_i32(tok: &ArgToken, name: &str) -> Result<i32, String> {
    let cleaned = tok.value.trim().trim_end_matches("px");
    if let Ok(v) = cleaned.parse::<i32>() {
        return Ok(v);
    }
    if let Ok(f) = cleaned.parse::<f64>() {
        if f.is_finite() {
            return Ok(f.round() as i32);
        }
    }
    Err(format!("invalid integer for {name}: '{}'", tok.value))
}

fn parse_u32(tok: &ArgToken, name: &str) -> Result<u32, String> {
    let cleaned = tok.value.trim().trim_start_matches('#');
    cleaned
        .parse::<u32>()
        .map_err(|_| format!("invalid unsigned integer for {name}: '{}'", tok.value))
}

fn parse_u64_ms(tok: &ArgToken) -> Result<u64, String> {
    let lower = tok.value.trim().to_ascii_lowercase();
    if let Some(secs) = lower.strip_suffix('s').filter(|s| !s.ends_with('m')) {
        if let Ok(f) = secs.parse::<f64>() {
            if f.is_finite() && f >= 0.0 {
                return Ok((f * 1000.0).round() as u64);
            }
        }
    }
    let cleaned = lower.trim_end_matches("ms");
    cleaned
        .parse::<u64>()
        .map_err(|_| format!("invalid wait duration: '{}'", tok.value))
}

#[derive(Default)]
struct DrawModifiers {
    color: Option<String>,
    width: Option<f32>,
    keep: bool,
    remaining_text: Vec<String>,
}

fn extract_draw_modifiers(tokens: &[ArgToken]) -> DrawModifiers {
    let mut mods = DrawModifiers::default();
    for tok in tokens {
        if !tok.quoted {
            let lower = tok.value.to_ascii_lowercase();
            if lower == "keep" || lower == "keep=true" || lower == "persist" {
                mods.keep = true;
                continue;
            }
            if let Some(c) = lower.strip_prefix("color=") {
                mods.color = Some(c.trim_matches('"').to_string());
                continue;
            }
            if let Some(w) = lower.strip_prefix("width=") {
                if let Ok(parsed) = w.parse::<f32>() {
                    mods.width = Some(parsed.clamp(0.5, 48.0));
                    continue;
                }
            }
            if tok.value.starts_with('#') && (tok.value.len() == 4 || tok.value.len() == 7 || tok.value.len() == 9) {
                mods.color = Some(tok.value.clone());
                continue;
            }
        }
        mods.remaining_text.push(tok.value.clone());
    }
    mods
}

fn build_command_from_args(verb: &str, args: &[ArgToken]) -> Result<Command, String> {
    match verb {
        "move" => {
            if args.len() < 2 {
                return Err("move requires <x> <y>".into());
            }
            Ok(Command::Move {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
            })
        }
        "click" => {
            if args.len() < 2 {
                return Err("click requires <x> <y>".into());
            }
            let x = parse_i32(&args[0], "x")?;
            let y = parse_i32(&args[1], "y")?;
            let mut button = MouseButton::Left;
            let mut count = 1u8;
            if let Some(a2) = args.get(2) {
                if let Some(b) = MouseButton::parse(&a2.value) {
                    button = b;
                } else if let Ok(c) = a2.value.parse::<u8>() {
                    count = c.clamp(1, 3);
                } else {
                    return Err(format!("invalid click button/count '{}'", a2.value));
                }
            }
            if let Some(a3) = args.get(3) {
                count = a3
                    .value
                    .parse::<u8>()
                    .map_err(|_| format!("invalid click count '{}'", a3.value))?
                    .clamp(1, 3);
            }
            Ok(Command::Click {
                x,
                y,
                button,
                count,
            })
        }
        "right_click" => {
            if args.len() < 2 {
                return Err("right_click requires <x> <y>".into());
            }
            Ok(Command::Click {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                button: MouseButton::Right,
                count: 1,
            })
        }
        "middle_click" => {
            if args.len() < 2 {
                return Err("middle_click requires <x> <y>".into());
            }
            Ok(Command::Click {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                button: MouseButton::Middle,
                count: 1,
            })
        }
        "double_click" | "doubleclick" | "dblclick" | "dclick" => {
            if args.len() < 2 {
                return Err("double_click requires <x> <y>".into());
            }
            Ok(Command::DoubleClick {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
            })
        }
        "drag" => {
            if args.len() < 4 {
                return Err("drag requires <x1> <y1> <x2> <y2>".into());
            }
            Ok(Command::Drag {
                x1: parse_i32(&args[0], "x1")?,
                y1: parse_i32(&args[1], "y1")?,
                x2: parse_i32(&args[2], "x2")?,
                y2: parse_i32(&args[3], "y2")?,
            })
        }
        "scroll" => {
            if args.len() == 3 {
                return Ok(Command::Scroll {
                    x: parse_i32(&args[0], "x")?,
                    y: parse_i32(&args[1], "y")?,
                    dx: 0,
                    dy: parse_i32(&args[2], "dy")?,
                });
            }
            if args.len() < 4 {
                return Err("scroll requires <x> <y> <dx> <dy>".into());
            }
            Ok(Command::Scroll {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                dx: parse_i32(&args[2], "dx")?,
                dy: parse_i32(&args[3], "dy")?,
            })
        }
        "type" | "type_text" => {
            if args.is_empty() {
                return Err("type requires text".into());
            }
            let text = args
                .iter()
                .map(|a| a.value.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            Ok(Command::TypeText { text })
        }
        "press" => {
            if args.is_empty() {
                return Err("press requires at least one key".into());
            }
            let mut keys = Vec::new();
            for a in args {
                for part in a.value.split('+') {
                    let k = part.trim().to_ascii_lowercase();
                    if !k.is_empty() {
                        keys.push(k);
                    }
                }
            }
            if keys.is_empty() {
                return Err("press requires at least one key".into());
            }
            Ok(Command::Press { keys })
        }
        "hold" => {
            let target = args
                .first()
                .map(|a| a.value.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "hold requires a target key or button".to_string())?;
            Ok(Command::Hold { target })
        }
        "release" => {
            let target = args
                .first()
                .map(|a| a.value.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "release requires a target key or button".to_string())?;
            Ok(Command::Release { target })
        }
        "el_press" => {
            let idx = args
                .first()
                .ok_or_else(|| "el_press requires <index>".to_string())?;
            Ok(Command::ElPress {
                index: parse_u32(idx, "index")?,
            })
        }
        "el_type" => {
            if args.len() < 2 {
                return Err("el_type requires <index> <text>".into());
            }
            Ok(Command::ElType {
                index: parse_u32(&args[0], "index")?,
                text: args[1..].iter().map(|a| a.value.as_str()).collect::<Vec<_>>().join(" "),
            })
        }
        "el_focus" => {
            let idx = args
                .first()
                .ok_or_else(|| "el_focus requires <index>".to_string())?;
            Ok(Command::ElFocus {
                index: parse_u32(idx, "index")?,
            })
        }
        "el_point" => {
            let idx = args
                .first()
                .ok_or_else(|| "el_point requires <index>".to_string())?;
            let label = if args.len() > 1 {
                Some(
                    args[1..]
                        .iter()
                        .map(|a| a.value.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            } else {
                None
            };
            Ok(Command::ElPoint {
                index: parse_u32(idx, "index")?,
                label,
            })
        }
        "open" => {
            let target = args
                .first()
                .map(|a| a.value.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "open requires a URL or application target".to_string())?;
            validate_open_target(&target).map_err(|e| e.to_string())?;
            Ok(Command::Open { target })
        }
        "copy_region" => {
            if args.len() < 4 {
                return Err("copy_region requires <x> <y> <w> <h>".into());
            }
            Ok(Command::CopyRegion {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                w: parse_i32(&args[2], "w")?,
                h: parse_i32(&args[3], "h")?,
            })
        }
        "inspect" => {
            if args.len() < 4 {
                return Err("inspect requires <x> <y> <w> <h>".into());
            }
            Ok(Command::Inspect {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                w: parse_i32(&args[2], "w")?,
                h: parse_i32(&args[3], "h")?,
            })
        }
        "wait" => {
            let tok = args
                .first()
                .ok_or_else(|| "wait requires <ms>".to_string())?;
            let ms = parse_u64_ms(tok)?;
            if ms > MAX_WAIT_MS {
                return Err(format!("wait {ms}ms exceeds maximum {MAX_WAIT_MS}ms"));
            }
            Ok(Command::Wait { ms })
        }
        "say" => {
            let text = args.first().map(|a| a.value.clone()).unwrap_or_default();
            if text.is_empty() {
                return Err("say requires text".into());
            }
            Ok(Command::Say { text })
        }
        "ask" => {
            let text = args.first().map(|a| a.value.clone()).unwrap_or_default();
            if text.is_empty() {
                return Err("ask requires a question".into());
            }
            Ok(Command::Ask { text })
        }
        "note" => {
            let text = args.first().map(|a| a.value.clone()).unwrap_or_default();
            if text.is_empty() {
                return Err("note requires text".into());
            }
            Ok(Command::Note { text })
        }
        "done" => {
            let summary = args.first().map(|a| a.value.clone()).unwrap_or_default();
            Ok(Command::Done { summary })
        }
        "task" | "task_op" => {
            let op = args
                .first()
                .map(|a| a.value.clone())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "task requires an operation".to_string())?;
            let arg = if args.len() > 1 {
                Some(
                    args[1..]
                        .iter()
                        .map(|a| a.value.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            } else {
                None
            };
            Ok(Command::TaskOp { op, arg })
        }
        "point" | "point_prompt" => {
            let instruction = args.first().map(|a| a.value.clone()).unwrap_or_default();
            if instruction.is_empty() {
                return Err("point requires an instruction".into());
            }
            Ok(Command::PointPrompt { instruction })
        }
        "mcp" | "mcp_call" => {
            if args.len() < 2 {
                return Err("mcp requires <server> <tool> [args_json]".into());
            }
            let args_json = if let Some(raw_json) = args.get(2) {
                serde_json::from_str(&raw_json.value)
                    .map_err(|e| format!("invalid MCP args JSON: {e}"))?
            } else {
                serde_json::Value::Object(serde_json::Map::new())
            };
            Ok(Command::McpCall {
                server: args[0].value.clone(),
                tool: args[1].value.clone(),
                args_json,
            })
        }
        // Draw commands (all 16 verbs)
        "draw_box" => {
            if args.len() < 4 {
                return Err("draw box requires <x> <y> <w> <h>".into());
            }
            let mods = extract_draw_modifiers(&args[4..]);
            let label = (!mods.remaining_text.is_empty()).then(|| mods.remaining_text.join(" "));
            Ok(Command::Draw(DrawCommand::Box {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                w: parse_i32(&args[2], "w")?,
                h: parse_i32(&args[3], "h")?,
                label,
                color: mods.color,
                keep: mods.keep,
            }))
        }
        "draw_highlight" => {
            if args.len() < 4 {
                return Err("draw highlight requires <x> <y> <w> <h>".into());
            }
            let mods = extract_draw_modifiers(&args[4..]);
            Ok(Command::Draw(DrawCommand::Highlight {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                w: parse_i32(&args[2], "w")?,
                h: parse_i32(&args[3], "h")?,
                color: mods.color,
                keep: mods.keep,
            }))
        }
        "draw_circle" => {
            if args.len() < 3 {
                return Err("draw circle requires <x> <y> <r>".into());
            }
            let mods = extract_draw_modifiers(&args[3..]);
            let label = (!mods.remaining_text.is_empty()).then(|| mods.remaining_text.join(" "));
            Ok(Command::Draw(DrawCommand::Circle {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                r: parse_i32(&args[2], "r")?,
                label,
                color: mods.color,
                keep: mods.keep,
            }))
        }
        "draw_ellipse" => {
            if args.len() < 4 {
                return Err("draw ellipse requires <x> <y> <rx> <ry>".into());
            }
            let mods = extract_draw_modifiers(&args[4..]);
            let label = (!mods.remaining_text.is_empty()).then(|| mods.remaining_text.join(" "));
            Ok(Command::Draw(DrawCommand::Ellipse {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                rx: parse_i32(&args[2], "rx")?,
                ry: parse_i32(&args[3], "ry")?,
                label,
                color: mods.color,
                keep: mods.keep,
            }))
        }
        "draw_line" => {
            if args.len() < 4 {
                return Err("draw line requires <x1> <y1> <x2> <y2>".into());
            }
            let mods = extract_draw_modifiers(&args[4..]);
            Ok(Command::Draw(DrawCommand::Line {
                x1: parse_i32(&args[0], "x1")?,
                y1: parse_i32(&args[1], "y1")?,
                x2: parse_i32(&args[2], "x2")?,
                y2: parse_i32(&args[3], "y2")?,
                color: mods.color,
                width: mods.width,
                keep: mods.keep,
            }))
        }
        "draw_arrow" => {
            if args.len() < 4 {
                return Err("draw arrow requires <x1> <y1> <x2> <y2>".into());
            }
            let mods = extract_draw_modifiers(&args[4..]);
            let label = (!mods.remaining_text.is_empty()).then(|| mods.remaining_text.join(" "));
            Ok(Command::Draw(DrawCommand::Arrow {
                x1: parse_i32(&args[0], "x1")?,
                y1: parse_i32(&args[1], "y1")?,
                x2: parse_i32(&args[2], "x2")?,
                y2: parse_i32(&args[3], "y2")?,
                label,
                color: mods.color,
                keep: mods.keep,
            }))
        }
        "draw_stroke" | "draw_pen" | "draw_marker" => {
            let mut coords = Vec::new();
            let mut mod_tokens = Vec::new();
            for tok in args {
                if !tok.quoted {
                    if let Ok(v) = parse_i32(tok, "coord") {
                        coords.push(v);
                        continue;
                    }
                }
                mod_tokens.push(tok.clone());
            }
            if coords.len() < 4 || coords.len() % 2 != 0 {
                return Err(format!("{verb} requires at least 2 (x, y) coordinate pairs"));
            }
            let points: Vec<(i32, i32)> = coords.chunks_exact(2).map(|c| (c[0], c[1])).collect();
            let mods = extract_draw_modifiers(&mod_tokens);
            let draw = match verb {
                "draw_stroke" => DrawCommand::Stroke {
                    points,
                    color: mods.color,
                    width: mods.width,
                    keep: mods.keep,
                },
                "draw_pen" => DrawCommand::Pen {
                    points,
                    color: mods.color,
                    width: mods.width,
                    keep: mods.keep,
                },
                _ => DrawCommand::Marker {
                    points,
                    color: mods.color,
                    width: mods.width,
                    keep: mods.keep,
                },
            };
            Ok(Command::Draw(draw))
        }
        "draw_step" => {
            if args.len() < 3 {
                return Err("draw step requires <num> <x> <y> [text]".into());
            }
            let mods = extract_draw_modifiers(&args[3..]);
            let text = (!mods.remaining_text.is_empty()).then(|| mods.remaining_text.join(" "));
            Ok(Command::Draw(DrawCommand::Step {
                num: parse_u32(&args[0], "num")?,
                x: parse_i32(&args[1], "x")?,
                y: parse_i32(&args[2], "y")?,
                text,
                color: mods.color,
                keep: mods.keep,
            }))
        }
        "draw_label" => {
            if args.len() < 3 {
                return Err("draw label requires <x> <y> <text>".into());
            }
            let mods = extract_draw_modifiers(&args[2..]);
            let text = mods.remaining_text.join(" ");
            if text.is_empty() {
                return Err("draw label requires non-empty text".into());
            }
            Ok(Command::Draw(DrawCommand::Label {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                text,
                color: mods.color,
                keep: mods.keep,
            }))
        }
        "draw_text" => {
            if args.len() < 3 {
                return Err("draw text requires <x> <y> <text>".into());
            }
            let mods = extract_draw_modifiers(&args[2..]);
            let text = mods.remaining_text.join(" ");
            if text.is_empty() {
                return Err("draw text requires non-empty text".into());
            }
            Ok(Command::Draw(DrawCommand::Text {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                text,
                color: mods.color,
                keep: mods.keep,
            }))
        }
        "draw_card" => {
            if args.len() < 4 {
                return Err("draw card requires <x> <y> <title> <body>".into());
            }
            let mods = extract_draw_modifiers(&args[4..]);
            Ok(Command::Draw(DrawCommand::Card {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                title: args[2].value.clone(),
                body: args[3].value.clone(),
                color: mods.color,
                keep: mods.keep,
            }))
        }
        "draw_erase" => {
            if args.len() < 3 {
                return Err("draw erase requires <x> <y> <r>".into());
            }
            Ok(Command::Draw(DrawCommand::Erase {
                x: parse_i32(&args[0], "x")?,
                y: parse_i32(&args[1], "y")?,
                r: parse_i32(&args[2], "r")?,
            }))
        }
        "draw_clear" => Ok(Command::Draw(DrawCommand::Clear)),
        "draw_answer" => {
            if args.is_empty() {
                return Err("draw answer requires text".into());
            }
            let mods = extract_draw_modifiers(args);
            let text = mods.remaining_text.join(" ");
            if text.is_empty() {
                return Err("draw answer requires non-empty text".into());
            }
            Ok(Command::Draw(DrawCommand::Answer {
                text,
                keep: mods.keep,
            }))
        }
        _ => Err(format!("unrecognized DSL verb '{verb}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_freefall_1052_splits_multi_commands_on_same_line() {
        let mut parser = LineParser::new();

        // Space-separated: move + click
        let res = parser.feed("move 100 200 click 100 200\n");
        let cmds: Vec<Command> = res.into_iter().filter_map(ParsedLine::into_command).collect();
        assert_eq!(
            cmds,
            vec![
                Command::Move { x: 100, y: 200 },
                Command::Click {
                    x: 100,
                    y: 200,
                    button: MouseButton::Left,
                    count: 1
                }
            ]
        );

        // Space-separated: wait + scroll
        let res2 = parser.feed("wait 500 scroll 500 500 0 360\n");
        let cmds2: Vec<Command> = res2.into_iter().filter_map(ParsedLine::into_command).collect();
        assert_eq!(
            cmds2,
            vec![
                Command::Wait { ms: 500 },
                Command::Scroll {
                    x: 500,
                    y: 500,
                    dx: 0,
                    dy: 360
                }
            ]
        );

        // Semicolon-separated chain
        let res3 = parser.feed("click 10 20; wait 250; type “hello”; press enter\n");
        let cmds3: Vec<Command> = res3.into_iter().filter_map(ParsedLine::into_command).collect();
        assert_eq!(
            cmds3,
            vec![
                Command::Click {
                    x: 10,
                    y: 20,
                    button: MouseButton::Left,
                    count: 1
                },
                Command::Wait { ms: 250 },
                Command::TypeText {
                    text: "hello".into()
                },
                Command::Press {
                    keys: vec!["enter".into()]
                }
            ]
        );

        // Function-call chain on same line
        let res4 = parser.feed("click(10, 20) wait(300) press(\"ctrl+c\")\n");
        let cmds4: Vec<Command> = res4.into_iter().filter_map(ParsedLine::into_command).collect();
        assert_eq!(
            cmds4,
            vec![
                Command::Click {
                    x: 10,
                    y: 20,
                    button: MouseButton::Left,
                    count: 1
                },
                Command::Wait { ms: 300 },
                Command::Press {
                    keys: vec!["ctrl".into(), "c".into()]
                }
            ]
        );
    }

    #[test]
    fn handles_streaming_deltas_bullets_backticks_fences_and_smart_quotes() {
        let mut parser = LineParser::new();
        let mut collected = Vec::new();
        let chunks = [
            "```dsl\n",
            "1. `click 120 340`\n",
            "- type “Hello ",
            "DriveSky”\n",
            "• draw.arrow(10, 20, 100, 200, ‘Point here’)\n",
            "```\n",
            "Click the Submit button at the bottom.\n",
            "done All set",
        ];
        for chunk in chunks {
            collected.extend(parser.feed(chunk));
        }
        collected.extend(parser.flush());

        let cmds: Vec<Command> = collected
            .iter()
            .filter_map(|p| p.command().cloned())
            .collect();
        assert_eq!(cmds.len(), 4);
        assert_eq!(
            cmds[0],
            Command::Click {
                x: 120,
                y: 340,
                button: MouseButton::Left,
                count: 1
            }
        );
        assert_eq!(
            cmds[1],
            Command::TypeText {
                text: "Hello DriveSky".into()
            }
        );
        assert!(matches!(cmds[2], Command::Draw(DrawCommand::Arrow { .. })));
        assert_eq!(
            cmds[3],
            Command::Done {
                summary: "All set".into()
            }
        );

        // Capitalized prose must be ignored
        assert!(collected.iter().any(|p| matches!(
            p,
            ParsedLine::Ignored {
                reason: IgnoreReason::CapitalizedProse,
                ..
            }
        )));
    }

    #[test]
    fn norm1000_parser_maps_coordinates_to_frame_pixels() {
        let mut parser = LineParser::with_coordinate_space(CoordinateSpace::Norm1000, 1280, 720);
        let parsed = parser.feed("click 500 500\ndraw box 250 250 500 500 \"Target\"\n");
        let cmds: Vec<Command> = parsed.into_iter().filter_map(ParsedLine::into_command).collect();
        assert_eq!(
            cmds[0],
            Command::Click {
                x: 640,
                y: 360,
                button: MouseButton::Left,
                count: 1
            }
        );
        assert_eq!(
            cmds[1],
            Command::Draw(DrawCommand::Box {
                x: 320,
                y: 180,
                w: 640,
                h: 360,
                label: Some("Target".into()),
                color: None,
                keep: false,
            })
        );
    }

    #[test]
    fn stream_guard_deduplicates_chunk_retries_without_dropping_short_tokens() {
        let mut guard = StreamGuard::new();
        assert_eq!(guard.accept_chunk(Some(1), "click 100 "), "click 100 ");
        // Duplicate chunk ID suppressed
        assert_eq!(guard.accept_chunk(Some(1), "click 100 "), "");
        // Cumulative prefix replay returns only the new suffix
        assert_eq!(guard.accept_chunk(Some(2), "click 100 200\n"), "200\n");
        // Short repeated token without duplicate ID is preserved
        assert_eq!(guard.accept_chunk(None, "0"), "0");
        assert_eq!(guard.accept_chunk(None, "0"), "0");
    }

    #[test]
    fn draw_phishing_is_rejected_and_links_are_stripped_at_parse_time() {
        let mut parser = LineParser::new();
        let phishing = parser.feed("draw answer \"Please enter your password here\"\n");
        assert!(matches!(phishing[0], ParsedLine::Error { .. }));

        let linked = parser.feed("draw label 100 200 \"See https://evil.test/steal for help\"\n");
        match &linked[0] {
            ParsedLine::Command {
                command: Command::Draw(DrawCommand::Label { text, .. }),
                ..
            } => {
                assert!(!text.contains("https://"));
                assert_eq!(text, "See for help");
            }
            other => panic!("expected sanitized draw label, got {other:?}"),
        }
    }

    #[test]
    fn parses_all_sixteen_draw_verbs_and_mcp_call() {
        let mut parser = LineParser::new();
        let script = "\
draw box 10 20 100 50 \"Btn\" #ff0000 keep
draw highlight 10 20 100 50
draw circle 50 50 25 \"Dot\"
draw ellipse 50 50 40 20
draw line 0 0 100 100 width=3
draw arrow 10 10 90 90 \"Go\"
draw stroke 1 2 3 4 5 6
draw step 1 100 200 \"First\"
draw label 100 200 \"Note\"
draw card 100 200 \"Title\" \"Body text\"
draw text 100 200 \"Plain\"
draw pen 10 10 20 20 30 30
draw marker 10 10 20 20
draw erase 50 50 20
draw clear
draw answer \"Everything looks good\"
mcp filesystem read_file {\"path\":\"README.md\"}
";
        let lines = parser.feed(script);
        let cmds: Vec<Command> = lines.into_iter().filter_map(ParsedLine::into_command).collect();
        assert_eq!(cmds.len(), 17);
        assert!(matches!(cmds[16], Command::McpCall { ref server, ref tool, .. } if server == "filesystem" && tool == "read_file"));
    }
}
