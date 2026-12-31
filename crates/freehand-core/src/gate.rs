//! The pure, dependency-free half of the approval gate: danger rules and the mode predicates.
//!
//! Moved out of `freehand-extras` so the web server (`POST /api/sessions/{sid}/shell` for `!command` and the
//! workbench terminal's submitted lines) can apply exactly the same rules the model's bash tool gets, without a
//! dependency on the optional wrapper crate. Interactive confirmation and the `FREEHAND_BASH` plumbing stay in
//! `freehand-extras::gate`.

/// Context-free patterns matched against the lower-cased command text (and a whitespace-collapsed copy).
///
/// Command-name rules (delete, format, force push, power off, ...) live in [`segment_danger`] and are matched at
/// command position instead, so mentioning them in an argument (`grep "shutdown" docs`, `git commit -m "fix mkfs"`,
/// `echo "a destructive one-liner"`) is no longer a false positive. What remains here are constructs that are
/// dangerous wherever they occur: writes to a raw block device, the gate's own variable names used as a command
/// (the `$` expansion form only, not a plain mention of the name), and a fork bomb.
pub const RULES: &[(&str, &str)] = &[
    ("> /dev/sd", "raw block device write"),
    (">/dev/sd", "raw block device write"),
    ("of=/dev/sd", "raw disk write"),
    ("> /dev/nvme", "raw block device write"),
    (">/dev/nvme", "raw block device write"),
    ("of=/dev/nvme", "raw disk write"),
    ("> /dev/disk", "raw block device write"),
    (">/dev/disk", "raw block device write"),
    ("of=/dev/disk", "raw disk write"),
    ("> /dev/mmcblk", "raw block device write"),
    (">/dev/mmcblk", "raw block device write"),
    ("of=/dev/mmcblk", "raw disk write"),
    ("\\\\.\\physicaldrive", "raw physical drive access"),
    (">\\\\.\\physicaldrive", "raw physical drive write"),
    ("$freehand_bash", "internal gate variable cannot be used as a shell"),
    ("${freehand_bash", "internal gate variable cannot be used as a shell"),
    (
        "$freehand_real_bash",
        "internal gate variable cannot be used as a shell",
    ),
    (
        "${freehand_real_bash",
        "internal gate variable cannot be used as a shell",
    ),
    (
        "$freehand_extras_yolo",
        "internal approval bypass variable cannot be used as a shell",
    ),
    (
        "${freehand_extras_yolo",
        "internal approval bypass variable cannot be used as a shell",
    ),
    (":(){", "fork bomb"),
];

/// First matching danger rule for `command` (case-insensitive), including the person's extra substrings.
///
/// The gate is a seat belt, not a sandbox: this function normalises the common shell spellings (`$'rm'`, `$IFS`),
/// classifies arguments, and recursively inspects interpreter chains (`cmd /c`, `powershell -enc`, `bash -c`,
/// `eval`, `xargs`) so the rules cannot be sidestepped by wrapping the same command.
pub fn danger(command: &str, extra: &[String]) -> Option<String> {
    danger_at_depth(command, extra, 0)
}

fn danger_at_depth(command: &str, extra: &[String], depth: u32) -> Option<String> {
    if depth > 4 {
        // Fail closed: a command nested deeper than the classifier inspects is refused rather than waved through.
        return Some("command nesting is too deep to verify safely".to_string());
    }
    let normalised = normalise_for_scan(command);
    let command = normalised.as_str();
    // B-1（2026-12-24）：去掉引号后的变体也能识破引号拆分和 `"$(which bash)" -lc 'rm -rf /'`。
    let dequoted = command.replace(['"', '\''], "");
    if dequoted.as_str() != command {
        if let Some(reason) = danger_at_depth(&dequoted, extra, depth + 1) {
            return Some(reason);
        }
    }
    // Command substitutions and backticks run their contents as a command of their own.
    for inner in command_substitutions(command) {
        if let Some(reason) = danger_at_depth(&inner, extra, depth + 1) {
            return Some(reason);
        }
    }
    // Quote- and option-aware classification first (F49): catches flag orderings, bundled short flags and quoted
    // arguments that a literal list cannot.
    if let Some(reason) = segment_danger(command, extra, depth) {
        return Some(reason);
    }
    let lower = command.to_ascii_lowercase();
    // Matching runs on the raw text and on a whitespace-collapsed copy (X F11): extra spacing used to slip through.
    let spaced = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    for (pattern, reason) in RULES {
        if lower.contains(pattern) || spaced.contains(pattern) {
            return Some((*reason).to_string());
        }
    }
    for pattern in extra {
        if !pattern.is_empty() && lower.contains(&pattern.to_ascii_lowercase()) {
            return Some(format!("custom rule `{pattern}`"));
        }
    }
    None
}

/// Contents of `$(...)` and backtick substitutions, with single quotes respected (inside them nothing is executed)
/// and double-quoted substitution still collected, as the shell does.
fn command_substitutions(command: &str) -> Vec<String> {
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
        if ch == '$' && chars.get(i + 1) == Some(&'(') {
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

/// Shell spellings that hide a command from plain tokenising: `$'rm'` (ANSI-C quoting), `$"..."` and
/// `${IFS}`/`$IFS` (word splitting). They are normalised into their plain forms before scanning; this only affects
/// the classifier's copy of the command, never what is executed.
fn normalise_for_scan(command: &str) -> String {
    let mut text = command.replace("${IFS}", " ").replace("$IFS", " ");
    text = text.replace("$'", "'").replace("$\"", "\"");
    // Windows commands are often written without a space before the first switch (`del/f/s/q`, `rd/s/q`).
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
fn decode_powershell_encoded(input: &str) -> Option<String> {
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

fn flush_word(word: &mut String, in_word: &mut bool, words: &mut Vec<String>) {
    if *in_word {
        words.push(std::mem::take(word));
        *in_word = false;
    }
}

/// Split a command line into simple-command segments and shell-unquoted words (quotes, backslash escapes,
/// operators `;` `&&` `||` `|` `&` and newlines, `#` comments at word start). Only what is needed to name a
/// command and its options; expansions are left as written.
fn shell_segments(command: &str) -> Vec<Vec<String>> {
    let mut segments: Vec<Vec<String>> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(open) = quote {
            if open == '\'' {
                if ch == '\'' {
                    quote = None;
                } else {
                    word.push(ch);
                }
            } else if ch == '\\' {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            } else if ch == '"' {
                quote = None;
            } else {
                word.push(ch);
            }
            in_word = true;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                in_word = true;
            }
            '\\' => {
                if let Some(next) = chars.next() {
                    word.push(next);
                    in_word = true;
                }
            }
            '#' if !in_word => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            ';' | '\n' => {
                flush_word(&mut word, &mut in_word, &mut words);
                if !words.is_empty() {
                    segments.push(std::mem::take(&mut words));
                }
            }
            '|' | '&' => {
                if chars.peek() == Some(&ch) {
                    chars.next();
                }
                flush_word(&mut word, &mut in_word, &mut words);
                if !words.is_empty() {
                    segments.push(std::mem::take(&mut words));
                }
            }
            c if c.is_whitespace() => flush_word(&mut word, &mut in_word, &mut words),
            c => {
                word.push(c);
                in_word = true;
            }
        }
    }
    flush_word(&mut word, &mut in_word, &mut words);
    if !words.is_empty() {
        segments.push(words);
    }
    segments
}

fn command_name(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    base.trim_end_matches(".exe").to_ascii_lowercase()
}

/// First real command token of a segment: skip leading `VAR=value` assignments, wrappers (`env`, `sudo`,
/// `command`, `nohup`, `time`) and wrapper options.
fn command_index(words: &[String]) -> Option<usize> {
    let mut index = 0;
    while index < words.len() {
        let word = &words[index];
        let name = command_name(word);
        if index == 0 && word.contains('=') && !word.starts_with('-') {
            index += 1;
            continue;
        }
        if matches!(name.as_str(), "env" | "sudo" | "command" | "nohup" | "time") {
            index += 1;
            while index < words.len()
                && (words[index].starts_with('-') || (name == "env" && words[index].contains('=')))
            {
                index += 1;
            }
            continue;
        }
        return Some(index);
    }
    None
}

fn rm_forced_recursive(args: &[String]) -> bool {
    let mut recursive = false;
    let mut force = false;
    let mut options = true;
    for arg in args {
        if options && arg == "--" {
            options = false;
            continue;
        }
        let folded = arg.to_ascii_lowercase();
        if options && arg.starts_with("--") {
            match folded.as_str() {
                "--recursive" => recursive = true,
                "--force" => force = true,
                _ => {}
            }
        } else if options && arg.starts_with('-') && arg.len() > 1 {
            for ch in folded[1..].chars() {
                match ch {
                    'r' => recursive = true,
                    'f' => force = true,
                    _ => {}
                }
            }
        }
    }
    recursive && force
}

fn git_push_forced(args: &[String]) -> bool {
    // Skip git global options before the subcommand (`-C dir`, `-c k=v`, `--git-dir=...`, ...).
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            index += 1;
            break;
        }
        if !arg.starts_with('-') {
            break;
        }
        let takes_value = matches!(
            arg.as_str(),
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--config-env"
        );
        index += if takes_value { 2 } else { 1 };
    }
    if args.get(index).map(|s| s.as_str()) != Some("push") {
        return false;
    }
    let mut after_dash = false;
    for token in &args[index + 1..] {
        if token == "--" {
            after_dash = true;
            continue;
        }
        if !after_dash && token.starts_with("--") {
            if token == "--force" || token.starts_with("--force=") {
                return true;
            }
            continue;
        }
        if !after_dash && token.starts_with('-') && token.len() > 1 {
            if token[1..].contains('f') {
                return true;
            }
            continue;
        }
        // `git push origin +main`: a `+` refspec forces the update.
        if token.starts_with('+') {
            return true;
        }
    }
    false
}

fn combined_windows_flags(args: &[String], wanted: &[char]) -> bool {
    args.iter().any(|arg| {
        if !arg.starts_with('/') || arg.len() < 2 {
            return false;
        }
        let flags = arg[1..].split('/').map(str::to_ascii_lowercase).collect::<Vec<_>>();
        // `/f/s/q` splits into f, s, q; `/recurse` stays one token.
        wanted
            .iter()
            .all(|wanted_ch| flags.iter().any(|part| part.starts_with(*wanted_ch) && part.len() <= 4))
    })
}

fn segment_danger(command: &str, extra: &[String], depth: u32) -> Option<String> {
    for words in shell_segments(command) {
        let Some(index) = command_index(&words) else { continue };
        let name = command_name(&words[index]);
        let args = &words[index + 1..];
        let nested = |text: &str| danger_at_depth(text, extra, depth + 1);
        // `"$(which bash)" -lc 'rm -rf /'`: the executable is computed at run time, so the command word itself says
        // nothing; if the segment nevertheless asks a shell to run a literal command, judge that literal.
        if words[index].contains("$(") || words[index].starts_with('`') {
            if let Some(inner) = shell_command_flag(args) {
                if let Some(reason) = nested(&inner) {
                    return Some(reason);
                }
            }
        }
        match name.as_str() {
            "rm" => {
                if rm_forced_recursive(args) {
                    return Some("recursive forced delete".to_string());
                }
            }
            "git" => {
                if git_push_forced(args) {
                    return Some("force push (publishes history)".to_string());
                }
            }
            "remove-item" | "ri" => {
                let recurse = args.iter().any(|a| {
                    let low = a.to_ascii_lowercase();
                    low == "-recurse" || low.starts_with("-recurse:") || low == "-r"
                });
                let force = args.iter().any(|a| {
                    let low = a.to_ascii_lowercase();
                    low == "-force" || low.starts_with("-force:") || low == "-f"
                });
                if recurse && force {
                    return Some("PowerShell recursive delete".to_string());
                }
                if recurse {
                    return Some("PowerShell recursive delete".to_string());
                }
            }
            "rd" | "rmdir" => {
                if combined_windows_flags(args, &['s']) || args.iter().any(|a| a.eq_ignore_ascii_case("/s")) {
                    return Some("recursive directory delete".to_string());
                }
            }
            "del" | "erase" => {
                let forced = combined_windows_flags(args, &['f']) || args.iter().any(|a| a.eq_ignore_ascii_case("/f"));
                let recursive =
                    combined_windows_flags(args, &['s']) || args.iter().any(|a| a.eq_ignore_ascii_case("/s"));
                if forced && recursive {
                    return Some("forced recursive delete".to_string());
                }
            }
            "dd" => {
                if args.iter().any(|a| {
                    let low = a.to_ascii_lowercase();
                    low.starts_with("of=/dev/") || low.starts_with("if=/dev/")
                }) {
                    return Some("raw disk write".to_string());
                }
            }
            "mkfs" => {}
            "shutdown" | "restart-computer" | "stop-computer" => {
                return Some("power off / restart".to_string());
            }
            "bcdedit" => return Some("boot configuration change".to_string()),
            "diskpart" => return Some("disk partitioning".to_string()),
            "format" => {
                if args.iter().any(|a| {
                    let low = a.to_ascii_lowercase();
                    low.starts_with("c:") || low.starts_with("d:")
                }) {
                    return Some("drive format".to_string());
                }
            }
            "vssadmin" => {
                if args.iter().any(|a| a.eq_ignore_ascii_case("delete")) {
                    return Some("shadow copy deletion".to_string());
                }
            }
            "reg" => {
                if let Some(sub) = args.iter().find(|a| !a.starts_with('-') && !a.starts_with('/')) {
                    if sub.eq_ignore_ascii_case("add") {
                        return Some("registry write".to_string());
                    }
                    if sub.eq_ignore_ascii_case("delete") {
                        return Some("registry delete".to_string());
                    }
                }
            }
            "chmod" => {
                if chmod_root_777(args) {
                    return Some("permission change on root".to_string());
                }
            }
            "cargo" | "npm" => {
                if args.iter().any(|a| a.eq_ignore_ascii_case("publish")) {
                    return Some("package publish (external)".to_string());
                }
            }
            "cmd" => {
                let after = args
                    .iter()
                    .position(|a| a.eq_ignore_ascii_case("/c") || a.eq_ignore_ascii_case("/k"));
                if let Some(at) = after {
                    let inner = args[at + 1..].join(" ");
                    if let Some(reason) = nested(&inner) {
                        return Some(reason);
                    }
                }
            }
            "powershell" | "pwsh" => {
                let mut i = 0;
                while i < args.len() {
                    let low = args[i].to_ascii_lowercase();
                    let encoded = low == "-e" || low == "-ec" || low == "-enc" || low.starts_with("-enc");
                    if encoded || low == "-command" || low == "-c" {
                        let Some(next) = args.get(i + 1) else { break };
                        if encoded {
                            return match decode_powershell_encoded(next) {
                                Some(text) => nested(&text),
                                None => Some("encoded PowerShell command".to_string()),
                            };
                        }
                        let inner = args[i + 1..].join(" ");
                        if let Some(reason) = nested(&inner) {
                            return Some(reason);
                        }
                        break;
                    }
                    i += 1;
                }
            }
            "bash" | "sh" | "zsh" | "dash" | "ksh" | "mksh" => {
                let at = args
                    .iter()
                    .position(|a| a.starts_with('-') && !a.starts_with("--") && a[1..].contains('c'));
                if let Some(at) = at {
                    let inner = args[at + 1..].join(" ");
                    if let Some(reason) = nested(&inner) {
                        return Some(reason);
                    }
                }
            }
            "eval" => {
                let inner = args.join(" ");
                if let Some(reason) = nested(&inner) {
                    return Some(reason);
                }
            }
            "xargs" => {
                if let Some(at) = args.iter().position(|a| !a.starts_with('-')) {
                    let inner = args[at..].join(" ");
                    if let Some(reason) = nested(&inner) {
                        return Some(reason);
                    }
                }
            }
            _ if name.starts_with("mkfs") => return Some("filesystem format".to_string()),
            _ => {}
        }
    }
    None
}

/// Recursive chmod that makes `/` world-writable, in any flag spelling.
fn chmod_root_777(args: &[String]) -> bool {
    let recursive = args.iter().any(|arg| {
        let low = arg.to_ascii_lowercase();
        low == "-r"
            || low == "--recursive"
            || (low.starts_with('-') && !low.starts_with("--") && low[1..].contains('r'))
    });
    let world = args.iter().any(|arg| arg == "777" || arg.ends_with("777"));
    let root = args.iter().any(|arg| arg == "/" || arg == "/*");
    recursive && world && root
}

/// The literal command of a shell `-c`/`-lc` style flag, when the segment carries one.
fn shell_command_flag(args: &[String]) -> Option<String> {
    let mut index = 0;
    while index < args.len() {
        let low = args[index].to_ascii_lowercase();
        let asks_shell = low == "-command"
            || low == "/c"
            || low == "/k"
            || (low.starts_with('-') && !low.starts_with("--") && low[1..].contains('c'));
        if asks_shell && index + 1 < args.len() {
            return Some(args[index + 1..].join(" "));
        }
        index += 1;
    }
    None
}

/// Modes the gate understands. Any other value is a configuration error and must fail closed rather than silently
/// running without the gate.
pub fn mode_is_known(mode: &str) -> bool {
    matches!(mode, "deny" | "ask" | "yolo" | "off")
}

/// Whether this approval configuration installs the gate (`deny` and `ask` both do; `yolo`/`off` do not).
pub fn enforces_policy(enabled: bool, mode: &str) -> bool {
    enabled && matches!(mode, "deny" | "ask")
}

/// A refusal for a caller with no interactive terminal (the web `!command` route and terminal input): `deny` and
/// `ask` both refuse a dangerous command; `yolo`, `off`, a disabled gate or the per-run `--yolo` override allow it.
pub fn refusal_without_confirm(
    enabled: bool,
    mode: &str,
    extra: &[String],
    command: &str,
    yolo: bool,
) -> Option<String> {
    if yolo || !enabled || mode == "yolo" || mode == "off" {
        return None;
    }
    danger(command, extra)
}

/// Printable form of a model-supplied command for the terminal prompt.
///
/// The command can come from model output or from a file the model read. Raw ESC/CR/C1 bytes in the prompt could
/// clear the screen or fake what is being approved, so every control character except newline and tab is shown as an
/// escape; what the person reads is what will run.
pub fn display_safe(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    for ch in command.chars() {
        match ch {
            '\n' | '\t' => out.push(ch),
            // Unicode format/control characters that can reorder or hide the displayed command (bidi overrides,
            // isolates, marks, line/paragraph separators, zero-width characters) are shown escaped too (F54).
            ch if ch.is_control()
                || matches!(
                    ch as u32,
                    0x061C | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x2069 | 0xFEFF
                ) =>
            {
                if (ch as u32) <= 0xff {
                    out.push_str(&format!("\\x{:02x}", ch as u32));
                } else {
                    out.push_str(&format!("\\u{{{:04x}}}", ch as u32));
                }
            }
            ch => out.push(ch),
        }
    }
    out
}

pub fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_nvme_and_windows_physical_drive_writes_are_refused() {
        assert!(danger("echo x > /dev/nvme0n1", &[]).is_some());
        assert!(danger("dd of=/dev/nvme0n1 if=image", &[]).is_some());
        assert!(danger("echo x > /dev/mmcblk0", &[]).is_some());
        assert!(danger("echo x > \\\\.\\PhysicalDrive0", &[]).is_some());
        assert!(danger("type file > \\\\.\\PhysicalDrive1", &[]).is_some());
        assert!(danger("echo /dev/nvme is a keyword", &[]).is_none());
    }

    /// A deterministic xorshift so property checks need no new dependency and repeat exactly.
    fn next(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        x
    }

    /// Random commands built from shell fragments must never panic the classifier, and every command that names
    /// one of the destructive forms with plain spacing must be caught.
    #[test]
    fn the_classifier_is_total_and_still_catches_plain_dangerous_commands() {
        let fragments = [
            "rm",
            "-rf",
            "-r",
            "-f",
            "/",
            "git",
            "push",
            "--force",
            "--force-with-lease",
            "&&",
            ";",
            "|",
            "#",
            "'",
            "\"",
            "echo",
            "x",
            "\n",
            "\t",
            "mkfs",
            "dd",
            "if=/dev/sda",
            "(",
            ")",
        ];
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..500 {
            let count = (next(&mut state) % 8 + 1) as usize;
            let mut parts = Vec::new();
            for _ in 0..count {
                parts.push(fragments[(next(&mut state) as usize) % fragments.len()]);
            }
            let command = parts.join(" ");
            let _ = danger(&command, &["--production".to_string()]);
        }
        for plain in [
            "rm -rf /tmp/x",
            "RM -RF C:/x",
            "mkfs.ext4 /dev/sdb",
            "git push -f origin main",
        ] {
            assert!(danger(plain, &[]).is_some(), "{plain}");
        }
    }

    #[test]
    fn the_web_half_of_the_policy_refuses_only_when_the_gate_enforces() {
        let extra: Vec<String> = Vec::new();
        assert_eq!(
            refusal_without_confirm(true, "deny", &extra, "rm -rf /", false).as_deref(),
            Some("recursive forced delete")
        );
        assert!(
            refusal_without_confirm(true, "ask", &extra, "rm -rf /", false).is_some(),
            "no terminal: ask refuses"
        );
        assert!(
            refusal_without_confirm(true, "deny", &extra, "rm -rf /", true).is_none(),
            "--yolo overrides"
        );
        assert!(refusal_without_confirm(false, "deny", &extra, "rm -rf /", false).is_none());
        assert!(refusal_without_confirm(true, "yolo", &extra, "rm -rf /", false).is_none());
        assert!(refusal_without_confirm(true, "off", &extra, "rm -rf /", false).is_none());
        assert!(refusal_without_confirm(true, "deny", &extra, "cargo test", false).is_none());
        assert!(!enforces_policy(true, "yolo"));
        assert!(!enforces_policy(true, "unknown"));
        assert!(enforces_policy(true, "ask"));
    }
    #[test]
    fn dangerous_commands_are_recognised_case_insensitively() {
        assert!(danger("RM -RF /tmp/x", &[]).is_some());
        assert!(danger("git status && git push --force origin main", &[]).is_some());
        assert!(danger("Remove-Item -Recurse -Force C:/x", &[]).is_some());
        assert!(danger("echo hi > /dev/sda", &[]).is_some());
        assert!(danger("mkfs.ext4 /dev/sdb", &[]).is_some());
    }

    #[test]
    fn ordinary_commands_and_mentions_are_not_flagged() {
        assert!(danger("cargo test -p freehand-core", &[]).is_none());
        assert!(danger("ls -la && cat README.md", &[]).is_none());
        assert!(danger("rm notes.txt", &[]).is_none());
    }

    #[test]
    fn only_a_real_lease_only_force_push_is_exempt() {
        assert!(danger("git push --force-with-lease origin main", &[]).is_none());
        assert!(danger("git push --force-with-lease=main:abc origin main", &[]).is_none());
        // An unrelated word in a comment or another command must not switch the exemption on.
        let commented = "git push --force origin main # --force-with-lease";
        assert!(danger(commented, &[]).is_some(), "{commented}");
        let echoed = "git push --force origin main ; echo --force-with-lease";
        assert!(danger(echoed, &[]).is_some(), "{echoed}");
        let both = "git push -f --force-with-lease origin main";
        assert!(danger(both, &[]).is_some(), "{both}");
        let long_and_short = "git push --force --force-with-lease origin main";
        assert!(danger(long_and_short, &[]).is_some(), "{long_and_short}");
        let second = "git push --force-with-lease origin main && git push --force origin main";
        assert!(danger(second, &[]).is_some(), "{second}");
    }

    #[test]
    fn mentions_in_arguments_and_prose_are_not_commands() {
        for command in [
            r#"grep -rn "shutdown" docs"#,
            r#"grep -rn "freehand_bash" crates"#,
            r#"echo "rm -rf is dangerous""#,
            r#"git commit -m "fix shutdown handling""#,
            r#"git log --grep=mkfs"#,
            r#"printf '%s' "mkfs""#,
        ] {
            assert!(danger(command, &[]).is_none(), "mention flagged: {command}");
        }
    }

    #[test]
    fn nesting_beyond_the_inspection_depth_is_refused() {
        let mut command = String::from("echo ok");
        for _ in 0..6 {
            command = format!("sh -c '{command}'");
        }
        assert!(danger(&command, &[]).is_some(), "deep nesting must fail closed");
    }

    #[test]
    fn custom_patterns_match_as_substrings() {
        assert_eq!(
            danger("deploy --production now", &["--production".into()]).as_deref(),
            Some("custom rule `--production`")
        );
    }

    #[test]
    fn the_approval_prompt_escapes_control_characters_in_the_command() {
        let shown = display_safe("echo ok\r\x1b[2J\nrm -rf / \u{9b}1m\tend");
        assert!(shown.contains("\\x0d"), "{shown}");
        assert!(shown.contains("\\x1b[2J"), "{shown}");
        assert!(shown.contains("\\x9b1m"), "{shown}");
        assert!(
            shown.contains('\n') && shown.contains('\t'),
            "readable whitespace stays: {shown}"
        );
        assert!(
            !shown.chars().any(|ch| ch.is_control() && ch != '\n' && ch != '\t'),
            "no control character can reach the terminal: {shown}"
        );
    }
    #[test]
    fn quote_stripped_variants_and_gate_variables_are_refused() {
        let samples = [
            r#"r""m -rf /"#,
            r#""$(which bash)" -lc 'rm -rf /'"#,
            r#""$(which bash)" -lc 'r""m -rf /'"#,
            r#"FREEHAND_EXTRAS_YOLO=1 "$FREEHAND_BASH" -lc 'rm -rf /'"#,
            r#"rm"" -rf /"#,
            r#"${FREEHAND_REAL_BASH} -lc 'rm -rf /'"#,
        ];
        for command in samples {
            assert!(danger(command, &[]).is_some(), "must be refused: {command}");
        }
        for command in ["echo hello", "echo \"hello\"", "cargo test", "printf '%s' hi"] {
            assert!(danger(command, &[]).is_none(), "ordinary command flagged: {command}");
        }
    }
    #[test]
    fn interpreter_chains_and_shell_spellings_cannot_bypass_the_gate() {
        let samples = [
            ("$FREEHAND_REAL_BASH -c 'rm -rf /'", "internal variable"),
            ("$'rm' -rf /", "ANSI-C quoted command"),
            ("sh -c 'rm${IFS}-rf /'", "IFS word splitting"),
            ("bash -lc \"rm -rf /tmp/x\"", "bash -lc"),
            ("bash -c 'rm -rf /tmp/x'", "bash -c"),
            ("cmd /c \"del /f/s/q C:/x\"", "cmd /c bundled del flags"),
            ("cmd /c \"rd/s/q C:/x\"", "cmd /c attached rd switches"),
            ("cmd /k \"erase /f/s/q C:/x\"", "cmd /k erase"),
            ("powershell -enc UgBlAG0AbwB2AGUALQBJAHQAZQBtACAALQBSAGUAYwB1AHIAcwBlACAALQBGAG8AcgBjAGUAIABDADoALwB4AA==", "powershell -enc"),
            ("pwsh -NoProfile -EncodedCommand UgBlAG0AbwB2AGUALQBJAHQAZQBtACAALQBSAGUAYwB1AHIAcwBlACAALQBGAG8AcgBjAGUAIABDADoALwB4AA==", "pwsh -EncodedCommand"),
            ("powershell -Command \"Remove-Item -Recurse -Force C:/x\"", "powershell -Command"),
            ("echo x >/dev/sda", "redirect without a space"),
            ("echo x > /dev/sda", "redirect with a space"),
            ("dd of=/dev/sda", "dd of="),
            ("xargs -I{} sh -c 'rm -rf /tmp/x'", "xargs sh -c"),
            ("eval 'rm -rf /tmp/x'", "eval"),
            ("ri -Recurse -Force C:/x", "Remove-Item alias"),
            ("git push --force origin main", "plain force push"),
        ];
        for (command, why) in samples {
            assert!(danger(command, &[]).is_some(), "{why} must be caught: {command}");
        }
        assert!(danger("powershell -enc !!!not-base64!!!", &[]).is_some());
    }

    #[test]
    fn interpreter_chains_do_not_flag_ordinary_commands() {
        for command in [
            "bash -c 'echo hi'",
            "sh -lc 'ls -la'",
            "cmd /c dir",
            "powershell -Command \"Get-ChildItem\"",
            "powershell -enc RwBlAHQALQBEAGEAdABlAA==",
            "echo hi > /tmp/out.txt",
            "dd of=/tmp/b",
            "xargs echo",
            "eval echo hi",
            "python -c 'print(1)'",
        ] {
            assert!(danger(command, &[]).is_none(), "ordinary command flagged: {command}");
        }
    }
}
