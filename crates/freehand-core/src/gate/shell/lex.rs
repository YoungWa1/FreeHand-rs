//! Tokeniser, ANSI-C/base64 decoding, shell normalisation and command substitutions for the approval gate.

use super::Segment;

// ----------------------------------------------------------------------------------------------------------------------
// Tokeniser

struct Tokenizer {
    segments: Vec<Segment>,
    words: Vec<String>,
    word: String,
    in_word: bool,
    piped_next: bool,
    stdin_next: bool,
    discard_next: bool,
}

impl Tokenizer {
    fn new() -> Self {
        Self {
            segments: Vec::new(),
            words: Vec::new(),
            word: String::new(),
            in_word: false,
            piped_next: false,
            stdin_next: false,
            discard_next: false,
        }
    }

    fn push_char(&mut self, ch: char) {
        self.word.push(ch);
        self.in_word = true;
    }

    fn flush_word(&mut self) {
        if self.in_word {
            let word = std::mem::take(&mut self.word);
            self.in_word = false;
            if self.discard_next {
                self.discard_next = false;
            } else {
                self.words.push(word);
            }
        }
    }

    fn end_segment(&mut self, next_piped: bool) {
        self.flush_word();
        if !self.words.is_empty() {
            let words = std::mem::take(&mut self.words);
            self.segments.push(Segment {
                words,
                piped_in: self.piped_next,
                stdin_redirected: self.stdin_next,
            });
        }
        self.piped_next = next_piped;
        self.stdin_next = false;
        self.discard_next = false;
    }

    /// A redirection target is an operand, not a command word; drop it when it completes.
    fn begin_redirect(&mut self) {
        self.discard_next = true;
    }

    /// Whether the current word is a bare file-descriptor number before `>`/`<` (`2>&1`, `2>out`).
    fn digit_word(&self) -> bool {
        self.in_word && !self.word.is_empty() && self.word.chars().all(|ch| ch.is_ascii_digit())
    }
}

/// `$(`...`)`: return the literal text (including `$(` and the matching `)`) and the index just after it.
fn capture_substitution(chars: &[char], start: usize) -> (String, usize) {
    let mut depth = 1usize;
    let mut j = start + 2;
    let mut quote: Option<char> = None;
    while j < chars.len() {
        let ch = chars[j];
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
            }
            Some('"') => {
                if ch == '\\' {
                    j += 2;
                    continue;
                }
                if ch == '"' {
                    quote = None;
                }
            }
            _ => match ch {
                '\\' => {
                    j += 2;
                    continue;
                }
                '\'' | '"' => quote = Some(ch),
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        j += 1;
                        let text: String = chars[start..j.min(chars.len())].iter().collect();
                        return (text, j);
                    }
                }
                _ => {}
            },
        }
        j += 1;
    }
    (chars[start..].iter().collect(), chars.len())
}

/// Backtick substitution starting at the opening backtick: literal text through the closing backtick, or the rest.
fn capture_backtick(chars: &[char], start: usize) -> (String, usize) {
    let mut j = start + 1;
    while j < chars.len() {
        if chars[j] == '\\' {
            j += 2;
            continue;
        }
        if chars[j] == '`' {
            j += 1;
            return (chars[start..j].iter().collect(), j);
        }
        j += 1;
    }
    (chars[start..].iter().collect(), chars.len())
}

/// Decode one ANSI-C escape (the character after `\`). Returns the decoded text and the next index.
fn decode_ansi_escape(chars: &[char], at: usize) -> (String, usize) {
    let Some(&ch) = chars.get(at) else {
        return (String::from("\\"), at);
    };
    let single = |c: char| (c.to_string(), at + 1);
    match ch {
        'a' => single('\u{7}'),
        'b' => single('\u{8}'),
        'e' | 'E' => single('\u{1b}'),
        'f' => single('\u{c}'),
        'n' => single('\n'),
        'r' => single('\r'),
        't' => single('\t'),
        'v' => single('\u{b}'),
        '\\' => single('\\'),
        '\'' => single('\''),
        '"' => single('"'),
        '?' => single('?'),
        'x' => {
            let mut value = 0u32;
            let mut digits = 0usize;
            let mut j = at + 1;
            while j < chars.len() && digits < 2 && chars[j].is_ascii_hexdigit() {
                value = value * 16 + chars[j].to_digit(16).unwrap_or(0);
                j += 1;
                digits += 1;
            }
            if digits == 0 {
                single('x')
            } else {
                (char::from_u32(value).unwrap_or('\u{fffd}').to_string(), j)
            }
        }
        'u' | 'U' => {
            let max = if ch == 'u' { 4 } else { 8 };
            let mut value = 0u32;
            let mut digits = 0usize;
            let mut j = at + 1;
            while j < chars.len() && digits < max && chars[j].is_ascii_hexdigit() {
                value = value * 16 + chars[j].to_digit(16).unwrap_or(0);
                j += 1;
                digits += 1;
            }
            if digits == 0 {
                single(ch)
            } else {
                (char::from_u32(value).unwrap_or('\u{fffd}').to_string(), j)
            }
        }
        '0'..='7' => {
            let mut value = 0u32;
            let mut digits = 0usize;
            let mut j = at;
            while j < chars.len() && digits < 3 && ('0'..='7').contains(&chars[j]) {
                value = value * 8 + chars[j].to_digit(8).unwrap_or(0);
                j += 1;
                digits += 1;
            }
            (char::from_u32(value).unwrap_or('\u{fffd}').to_string(), j)
        }
        other => single(other),
    }
}

/// Split a command line into simple-command segments. Quotes (including `$'...'` and `$"..."`), backslash escapes,
/// command substitutions, redirections, subshells `(` `)`, operators `;` `&&` `||` `|` `|&` `&` and newlines are
/// honoured; `#` starts a comment at word start.
pub(super) fn tokenize(input: &str) -> Vec<Segment> {
    let chars: Vec<char> = input.chars().collect();
    let mut t = Tokenizer::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '\\' => {
                if chars.get(i + 1) == Some(&'\n') {
                    i += 2;
                    continue;
                }
                if let Some(next) = chars.get(i + 1) {
                    t.push_char(*next);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '\'' => {
                i += 1;
                t.in_word = true;
                while i < chars.len() && chars[i] != '\'' {
                    t.word.push(chars[i]);
                    i += 1;
                }
                i += 1;
            }
            '"' => {
                i += 1;
                t.in_word = true;
                while i < chars.len() && chars[i] != '"' {
                    match chars[i] {
                        '\\' => {
                            if let Some(next) = chars.get(i + 1) {
                                if matches!(next, '"' | '\\' | '$' | '`') {
                                    t.word.push(*next);
                                    i += 2;
                                    continue;
                                }
                                if *next == '\n' {
                                    i += 2;
                                    continue;
                                }
                            }
                            t.word.push('\\');
                            i += 1;
                        }
                        '$' if chars.get(i + 1) == Some(&'(') => {
                            let (text, next) = capture_substitution(&chars, i);
                            t.word.push_str(&text);
                            t.in_word = true;
                            i = next;
                        }
                        c => {
                            t.word.push(c);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                i += 2;
                t.in_word = true;
                while i < chars.len() && chars[i] != '\'' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        let (decoded, next) = decode_ansi_escape(&chars, i + 1);
                        t.word.push_str(&decoded);
                        i = next;
                    } else {
                        t.word.push(chars[i]);
                        i += 1;
                    }
                }
                i += 1;
            }
            '$' if chars.get(i + 1) == Some(&'"') => {
                // Locale-translated double-quoted string: same as `"`.
                i += 1;
            }
            '$' if chars.get(i + 1) == Some(&'{')
                && chars.get(i + 2) == Some(&'I')
                && chars.get(i + 3) == Some(&'F')
                && chars.get(i + 4) == Some(&'S')
                && chars.get(i + 5) == Some(&'}') =>
            {
                t.flush_word();
                i += 6;
            }
            '$' if chars.get(i + 1) == Some(&'I')
                && chars.get(i + 2) == Some(&'F')
                && chars.get(i + 3) == Some(&'S') =>
            {
                t.flush_word();
                i += 4;
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let (text, next) = capture_substitution(&chars, i);
                for c in text.chars() {
                    t.push_char(c);
                }
                i = next;
            }
            '`' => {
                let (text, next) = capture_backtick(&chars, i);
                for c in text.chars() {
                    t.push_char(c);
                }
                i = next;
            }
            '(' => {
                t.end_segment(false);
                i += 1;
            }
            ')' => {
                t.end_segment(false);
                i += 1;
            }
            ';' | '\n' => {
                t.end_segment(false);
                i += 1;
            }
            '&' => {
                if chars.get(i + 1) == Some(&'&') {
                    t.end_segment(false);
                    i += 2;
                } else if chars.get(i + 1) == Some(&'>') {
                    t.flush_word();
                    t.discard_next = true;
                    i += 2;
                    if chars.get(i) == Some(&'>') {
                        i += 1;
                    }
                } else {
                    t.end_segment(false);
                    i += 1;
                }
            }
            '|' => {
                if chars.get(i + 1) == Some(&'|') {
                    t.end_segment(false);
                    i += 2;
                } else {
                    let piped = true;
                    if chars.get(i + 1) == Some(&'&') {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    t.end_segment(piped);
                }
            }
            '<' => {
                if chars.get(i + 1) == Some(&'<') {
                    let triple = chars.get(i + 2) == Some(&'<');
                    t.flush_word();
                    t.stdin_next = true;
                    t.begin_redirect();
                    i += if triple { 3 } else { 2 };
                } else if chars.get(i + 1) == Some(&'(') {
                    t.end_segment(false);
                    i += 2;
                } else {
                    if t.in_word && !t.digit_word() {
                        t.flush_word();
                    } else if t.digit_word() {
                        t.word.clear();
                        t.in_word = false;
                    }
                    t.begin_redirect();
                    i += 1;
                }
            }
            '>' => {
                if t.in_word && !t.digit_word() {
                    t.flush_word();
                } else if t.digit_word() {
                    t.word.clear();
                    t.in_word = false;
                }
                i += 1;
                if chars.get(i) == Some(&'(') {
                    // Process substitution `>(cmd)` runs a command of its own.
                    t.end_segment(false);
                    i += 1;
                    continue;
                }
                if matches!(chars.get(i), Some('>') | Some('|') | Some(&'&')) {
                    i += 1;
                }
                t.begin_redirect();
            }
            '#' if !t.in_word => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            c if c.is_whitespace() => {
                t.flush_word();
                i += 1;
            }
            c => {
                t.push_char(c);
                i += 1;
            }
        }
    }
    t.end_segment(false);
    t.segments
}

// ----------------------------------------------------------------------------------------------------------------------
// Normalisation and substitutions (shared with `danger_at_depth`)

/// Shell spellings that hide a command from plain tokenising: `${IFS}`/`$IFS` (word splitting) are normalised to a
/// space, and Windows commands written without a space before the first switch (`del/f/s/q`, `rd/s/q`) get one.
pub(super) fn normalise_for_scan(command: &str) -> String {
    let mut text = command.replace("${IFS}", " ").replace("$IFS", " ");
    text = text.replace("$\"", "\"");
    for name in ["del", "erase", "rd", "rmdir"] {
        let needle = format!("{name}/");
        if text.to_ascii_lowercase().contains(&needle) {
            text = replace_ascii_case_insensitive(&text, &needle, &format!("{name} /"));
        }
    }
    text
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    let lower = haystack.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut index = 0;
    while index < haystack.len() {
        if lower[index..].starts_with(needle) {
            out.push_str(replacement);
            index += needle.len();
        } else {
            let ch = haystack[index..].chars().next().unwrap_or('\0');
            out.push(ch);
            index += ch.len_utf8();
        }
    }
    out
}

/// Minimal standard base64 decoder (standard or URL alphabet, padded or bare) for `powershell -EncodedCommand`.
fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// PowerShell's `-EncodedCommand` is base64 of UTF-16LE text.
pub(super) fn decode_powershell_encoded(input: &str) -> Option<String> {
    let bytes = decode_base64(input)?;
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while index + 1 < bytes.len() {
        units.push(u16::from_le_bytes([bytes[index], bytes[index + 1]]));
        index += 2;
    }
    Some(String::from_utf16_lossy(&units))
}

/// Contents of `$(...)`, `<(...)`, `>(...)` and backtick substitutions, with single quotes respected (inside them
/// nothing is executed) and double-quoted substitution still collected, as the shell does.
pub(super) fn command_substitutions(command: &str) -> Vec<String> {
    let chars: Vec<char> = command.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let ch = chars[i];
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            }
            i += 1;
            continue;
        }
        if quote == Some('"') {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '"' {
                quote = None;
                i += 1;
                continue;
            }
        } else {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '\'' || ch == '"' {
                quote = Some(ch);
                i += 1;
                continue;
            }
        }
        if ch == '$' && chars.get(i + 1) == Some(&'(') || matches!(ch, '<' | '>') && chars.get(i + 1) == Some(&'(') {
            let start = i + 2;
            let mut depth = 1usize;
            let mut j = start;
            while j < chars.len() && depth > 0 {
                match chars[j] {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                j += 1;
            }
            if depth == 0 {
                out.push(chars[start..j - 1].iter().collect());
                i = j;
                continue;
            }
        }
        if ch == '`' {
            let start = i + 1;
            let mut j = start;
            while j < chars.len() && chars[j] != '`' {
                j += 1;
            }
            if j < chars.len() {
                out.push(chars[start..j].iter().collect());
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}
