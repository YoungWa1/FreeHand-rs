//! Output-boundary cleaning for terminal input and frame lines.
//!
//! Model replies and pasted text are untrusted: they can contain escape sequences that move the cursor, clear the
//! screen, switch to the alternate screen, or write to the clipboard through OSC 52. Frame lines legitimately carry
//! SGR colour codes from the theme and selection highlights, so the frame cleaner keeps *only* well-formed SGR
//! (`ESC [ [0-9;:]* m`) and drops every other escape sequence, every C0 control, DEL and C1 control.

/// Whether an SGR parameter string (already checked to contain only digits, `;` and `:`) is safe to pass through.
///
/// All ground SGR codes are harmless re-styling, except `8` (conceal), which would hide text from the person. The
/// numeric arguments of extended colours (`38;5;n`, `48;2;r;g;b`, `58;...`) are consumed with their introducer so a
/// palette index of 8 is not mistaken for conceal.
fn is_safe_sgr(params: &str) -> bool {
    if params.len() > 256 || !params.chars().all(|ch| ch.is_ascii_digit() || ch == ';' || ch == ':') {
        return false;
    }
    let tokens: Vec<&str> = params.split(';').collect();
    let mut at = 0usize;
    while at < tokens.len() {
        let token = tokens[at];
        at += 1;
        if token.is_empty() {
            continue;
        }
        if let Some((head, _)) = token.split_once(':') {
            // Colon-separated sub-parameters (e.g. `38:2::r:g:b`) are extended-colour arguments.
            if head == "8" {
                return false;
            }
            continue;
        }
        let Ok(code) = token.parse::<u32>() else {
            return false;
        };
        if code == 8 {
            return false;
        }
        if code == 38 || code == 48 || code == 58 {
            match tokens.get(at).copied() {
                Some("5") => at += 2,
                Some("2") => at += 4,
                _ => {}
            }
        }
    }
    true
}

/// Clean one frame line before it is written to the terminal.
///
/// Keeps ordinary Unicode text (including wide characters) and complete, well-formed SGR sequences; drops all other
/// escape sequences as a whole (OSC terminated by BEL or ST, DCS/APC/PM/SOS strings, all non-SGR CSI, and
/// single-character `ESC x` sequences), all C0 controls (below 0x20), DEL (0x7F) and C1 controls (U+0080..=U+009F).
pub fn sanitize_frame_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\x1b' {
            index += 1;
            match chars.get(index).copied() {
                Some('[') => {
                    // CSI: parameter bytes 0x30..=0x3F, intermediate bytes 0x20..=0x2F, one final byte 0x40..=0x7E.
                    index += 1;
                    let start = index;
                    while index < chars.len() && ('\x30'..='\x3f').contains(&chars[index]) {
                        index += 1;
                    }
                    let param_end = index;
                    while index < chars.len() && ('\x20'..='\x2f').contains(&chars[index]) {
                        index += 1;
                    }
                    let has_intermediate = index > param_end;
                    if index < chars.len() && ('\x40'..='\x7e').contains(&chars[index]) {
                        let final_byte = chars[index];
                        index += 1;
                        if final_byte == 'm' && !has_intermediate {
                            let params: String = chars[start..param_end].iter().collect();
                            if is_safe_sgr(&params) {
                                out.push_str("\x1b[");
                                out.push_str(&params);
                                out.push('m');
                            }
                        }
                    }
                    // An interrupted or malformed CSI is dropped up to the offending character, which is then
                    // re-examined by the main loop so a nested ESC starts a fresh sequence of its own.
                }
                Some(']') => {
                    // OSC: drop through BEL or ST, or to the end of the line when unterminated.
                    index += 1;
                    while index < chars.len() {
                        if chars[index] == '\x07' {
                            index += 1;
                            break;
                        }
                        if chars[index] == '\x1b' && chars.get(index + 1) == Some(&'\\') {
                            index += 2;
                            break;
                        }
                        index += 1;
                    }
                }
                Some('P') | Some('_') | Some('^') | Some('X') => {
                    // DCS, APC, PM and SOS string sequences: drop through ST, or to the end of the line.
                    index += 1;
                    while index < chars.len() {
                        if chars[index] == '\x1b' && chars.get(index + 1) == Some(&'\\') {
                            index += 2;
                            break;
                        }
                        index += 1;
                    }
                }
                Some(_) => {
                    // Single-character ESC sequence (including `ESC ( B` charset designations): drop ESC and the
                    // character that follows it.
                    index += 1;
                }
                None => {}
            }
            continue;
        }
        let code = ch as u32;
        if code < 0x20 || code == 0x7f || (0x80..=0x9f).contains(&code) {
            index += 1;
            continue;
        }
        out.push(ch);
        index += 1;
    }
    out
}

/// Remove control characters from pasted or recalled text: C0 controls except `\n` and `\t`, ESC, DEL and C1
/// controls. Used at the input entry points so escape sequences never enter the editable buffer in the first place.
pub fn strip_control_chars(text: &str) -> String {
    text.chars()
        .filter(|ch| {
            let code = *ch as u32;
            !(code < 0x20 && *ch != '\n' && *ch != '\t') && code != 0x7f && !(0x80..=0x9f).contains(&code)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_escs(text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        let mut found = Vec::new();
        let mut at = 0;
        while at < chars.len() {
            if chars[at] == '\x1b' {
                let mut end = at + 1;
                if chars.get(end) == Some(&'[') {
                    end += 1;
                    while end < chars.len() && !('@'..='~').contains(&chars[end]) {
                        end += 1;
                    }
                    end = (end + 1).min(chars.len());
                } else if end < chars.len() {
                    end += 1;
                }
                found.push(chars[at..end].iter().collect());
                at = end;
            } else {
                at += 1;
            }
        }
        found
    }

    #[test]
    fn injection_sequences_are_dropped_but_theme_sgr_survives() {
        let title = "Pick \x1b]52;c;AAAA\x07one \x1b[2J\x1b[?1049l\x1b[\x1b#8m\x1b[8m\x1bPq\x1b\\\x1b_ignored\x1b\\ \
                     \x07\x7f\u{9b}2J \x1b[31mred\x1b[1;38;5;208morange\x1b[0m 中文";
        let cleaned = sanitize_frame_line(title);
        let escapes = raw_escs(&cleaned);
        assert_eq!(
            escapes,
            vec![
                "\x1b[31m".to_string(),
                "\x1b[1;38;5;208m".to_string(),
                "\x1b[0m".to_string()
            ],
            "only complete SGR colour codes remain: {cleaned:?}"
        );
        assert!(!cleaned.contains("\x1b]"));
        assert!(!cleaned.contains('\x07'));
        assert!(!cleaned.contains("\x1b#"));
        assert!(!cleaned.contains("52;c;AAAA"));
        assert!(!cleaned.contains("ignored"));
        assert!(cleaned.contains("Pick one"));
        assert!(cleaned.contains("中文"));
        // Palette index 8 in an extended colour is a colour argument, not conceal.
        assert_eq!(sanitize_frame_line("\x1b[38;5;8mx\x1b[0m"), "\x1b[38;5;8mx\x1b[0m");
        assert_eq!(sanitize_frame_line("\x1b[1;8mhidden\x1b[0m"), "hidden\x1b[0m");
        // Unterminated OSC / DCS swallow the rest of the line rather than leaking their payload.
        assert_eq!(sanitize_frame_line("a\x1b]52;c;AAAA"), "a");
        assert_eq!(sanitize_frame_line("a\x1bPqdata"), "a");
    }

    #[test]
    fn strip_control_chars_keeps_text_newline_and_tab() {
        assert_eq!(
            strip_control_chars("a\x1b[2Jb\x07c\x1b]52;c;AA\x07\r\x7f\u{9b}d\n\te"),
            "a[2Jbc]52;c;AAd\n\te"
        );
        assert_eq!(strip_control_chars("one\ntwo\tthree"), "one\ntwo\tthree");
    }

    #[test]
    fn status_line_row_never_keeps_an_escape_smuggled_inside_csi() {
        let row = "\x1b[\x1b#8mvisible\x1b[31mred\x1b[0m";
        let cleaned = crate::app::status_line_row(row, 80);
        let escapes = raw_escs(&cleaned);
        assert!(
            escapes.iter().all(|seq| seq.ends_with('m') && !seq.contains('#')),
            "{cleaned:?}"
        );
        assert!(escapes.iter().any(|seq| seq == "\x1b[31m"), "{cleaned:?}");
        assert!(cleaned.contains("visible") && cleaned.contains("red"));
        assert!(!cleaned.contains("\x1b#"));
    }
}
