//! Shell / Windows command-line tokenising and classification for the approval gate.
//!
//! The gate is a seat belt, not a sandbox, but it must not be trivially sidestepped by wrapping the same command:
//! this module understands quoting (including ANSI-C `$'...'`), escapes, command substitutions, redirections,
//! subshells and compound-command reserved words, chained assignments, option-taking wrappers and interpreter
//! chains (`cmd /c`, `powershell -Command`/`-EncodedCommand`, `bash -c`, `eval`, `xargs`, `su -c`). Anything the
//! classifier cannot model is refused rather than waved through (fail closed).

use super::danger_at_depth;

fn nested(text: &str, extra: &[String], depth: u32) -> Option<String> {
    danger_at_depth(text, extra, depth + 1)
}

/// One simple-command segment of a command line.
#[derive(Debug, Default, Clone)]
pub(super) struct Segment {
    pub words: Vec<String>,
    /// The segment is the right-hand side of a pipe (`a | b`).
    pub piped_in: bool,
    /// The segment receives redirected stdin (`<`, `<<`, `<<<`).
    pub stdin_redirected: bool,
}

mod lex;
use lex::{decode_powershell_encoded, tokenize};
// ----------------------------------------------------------------------------------------------------------------------
// Command-position analysis

pub(super) fn command_name(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    base.trim_end_matches(".exe").to_ascii_lowercase()
}

fn is_assignment(word: &str) -> bool {
    let Some(eq) = word.find('=') else { return false };
    if eq == 0 {
        return false;
    }
    let name = &word[..eq];
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false };
    (first.is_ascii_alphabetic() || first == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Shell reserved words that can sit where a command name normally sits (compound commands). Skipping them exposes
/// the real command that follows (`then rm …`, `{ rm …; }`, `! rm …`).
fn is_reserved(name: &str) -> bool {
    matches!(
        name,
        "if" | "then"
            | "else"
            | "elif"
            | "fi"
            | "do"
            | "done"
            | "while"
            | "until"
            | "for"
            | "in"
            | "case"
            | "esac"
            | "function"
            | "select"
            | "coproc"
            | "{"
            | "}"
            | "!"
            | "[["
            | "]]"
    )
}

const WRAPPERS: &[&str] = &[
    "env", "sudo", "command", "nohup", "time", "timeout", "nice", "setsid", "watch", "exec", "builtin", "stdbuf",
    "ionice",
];

/// Index of the first word that is the wrapped command after `words[i]`'s wrapper name (`env`, `sudo`, `timeout`, …).
fn wrapper_end(name: &str, words: &[String], mut i: usize) -> usize {
    let positional = usize::from(name == "timeout");
    while i < words.len() {
        let word = &words[i];
        if name == "env" && is_assignment(word) {
            i += 1;
            continue;
        }
        if word == "--" {
            i += 1;
            break;
        }
        if !word.starts_with('-') || word == "-" {
            break;
        }
        let low = word.to_ascii_lowercase();
        if let Some(long) = low.strip_prefix("--") {
            let key = long.split('=').next().unwrap_or(long);
            let takes_value = match name {
                "env" => matches!(key, "unset" | "chdir" | "split-string"),
                "sudo" => matches!(
                    key,
                    "user"
                        | "group"
                        | "close-from"
                        | "chdir"
                        | "host"
                        | "prompt"
                        | "role"
                        | "type"
                        | "other-user"
                        | "command-timeout"
                        | "chroot"
                ),
                "time" => matches!(key, "output" | "format"),
                "timeout" => matches!(key, "signal" | "kill-after"),
                "nice" => matches!(key, "adjustment"),
                "watch" => matches!(key, "interval"),
                "stdbuf" => matches!(key, "input" | "output" | "error"),
                "ionice" => matches!(key, "class" | "classdata"),
                _ => false,
            };
            i += 1;
            if takes_value && !long.contains('=') {
                i += 1;
            }
            continue;
        }
        let value_flags: &str = match name {
            "env" => "uCS",
            "sudo" => "ugCDhprtUTR",
            "time" => "of",
            "timeout" => "sk",
            "nice" => "n",
            "watch" => "n",
            "stdbuf" => "ioe",
            "ionice" => "cn",
            _ => "",
        };
        let flags: Vec<char> = low[1..].chars().collect();
        if let Some(pos) = flags.iter().position(|c| value_flags.contains(*c)) {
            let attached = pos + 1 < flags.len();
            i += 1;
            if !attached && i < words.len() {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    for _ in 0..positional {
        if i < words.len() {
            i += 1;
        }
    }
    i
}

/// First real command token of a segment: skip leading assignments, reserved words and option-aware wrappers.
fn command_index(words: &[String]) -> Option<usize> {
    let mut i = 0usize;
    while i < words.len() {
        let word = &words[i];
        let name = command_name(word);
        if is_assignment(word) {
            i += 1;
            continue;
        }
        if is_reserved(&name) {
            i += 1;
            continue;
        }
        if WRAPPERS.contains(&name.as_str()) {
            let next = wrapper_end(&name, words, i + 1);
            i = if next > i { next } else { i + 1 };
            continue;
        }
        return Some(i);
    }
    None
}

// ----------------------------------------------------------------------------------------------------------------------
// Command-specific classification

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

/// PowerShell accepts any unambiguous prefix of a parameter name (`-Rec` is `-Recurse`).
fn ps_param(arg: &str, full: &str, min: usize) -> bool {
    let Some(raw) = arg.strip_prefix('-') else { return false };
    let low = raw.to_ascii_lowercase();
    let key = low.split(':').next().unwrap_or("");
    key.len() >= min && full.starts_with(key)
}

fn powershell_recurse(args: &[String]) -> bool {
    args.iter().any(|arg| ps_param(arg, "recurse", 1))
}

fn powershell_force(args: &[String]) -> bool {
    args.iter().any(|arg| ps_param(arg, "force", 2))
}

fn is_drive_target(arg: &str) -> bool {
    let bytes = arg.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_ps_command_flag(low: &str) -> bool {
    low == "-c" || (low.len() >= 3 && "-command".starts_with(low))
}

fn is_ps_encoded_flag(low: &str) -> bool {
    low == "-e" || low == "-ec" || low == "-enc" || (low.len() >= 4 && "-encodedcommand".starts_with(low))
}

fn windows_recursive_delete(name: &str, args: &[String]) -> bool {
    if powershell_recurse(args) {
        return true;
    }
    match name {
        "rd" | "rmdir" => combined_windows_flags(args, &['s']) || args.iter().any(|a| a.eq_ignore_ascii_case("/s")),
        "del" | "erase" => {
            // `del /s` is already a silent recursive delete; PowerShell's `del -Recurse -Force` is the same.
            combined_windows_flags(args, &['s']) || args.iter().any(|a| a.eq_ignore_ascii_case("/s"))
        }
        _ => false,
    }
}

/// The `-c` command of a shell invocation (`bash -c`, `sh -lc`, …), when the flags carry one.
fn shell_c_flag(args: &[String]) -> Option<String> {
    let at = args
        .iter()
        .position(|a| a.starts_with('-') && !a.starts_with("--") && a.len() > 1 && a[1..].contains('c'))?;
    Some(args[at + 1..].join(" "))
}

/// The value of `-c` / `--command` for `su`-style wrappers.
fn flag_value(args: &[String], short: &str, long: &str) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == short || arg == long {
            return args.get(i + 1).cloned();
        }
        let prefix = format!("{long}=");
        if let Some(value) = arg.strip_prefix(&prefix) {
            return Some(value.to_string());
        }
        if arg.starts_with(short) && arg.len() > short.len() && !arg.starts_with("--") {
            return Some(arg[short.len()..].to_string());
        }
        i += 1;
    }
    None
}

fn chmod_root_777(args: &[String]) -> bool {
    let recursive = args.iter().any(|arg| {
        let low = arg.to_ascii_lowercase();
        low == "-r"
            || low == "--recursive"
            || (low.starts_with('-') && !low.starts_with("--") && low[1..].contains('r'))
    });
    let world = args.iter().any(|arg| arg == "777" || arg.ends_with("777"));
    let root = args.iter().any(|arg| {
        !arg.starts_with('-') && (arg == "/" || arg == "/*" || arg.starts_with('/') || arg.starts_with('~'))
    });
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

/// Literal arguments that are destructive whatever program the command word turns out to be.
/// Used when the command word itself is computed at run time (`$x`, `$(...)`, backticks): the classifier cannot
/// see the program, so `x=rm; $x -rf /` must still be refused (F7, source review 2027-01-02).
fn destructive_arguments(args: &[String]) -> Option<&'static str> {
    if rm_forced_recursive(args) {
        return Some("recursive forced delete");
    }
    if powershell_recurse(args) && powershell_force(args) {
        return Some("PowerShell recursive delete");
    }
    if combined_windows_flags(args, &['s']) && combined_windows_flags(args, &['q']) {
        return Some("recursive directory delete");
    }
    if args.iter().any(|arg| {
        let low = arg.to_ascii_lowercase();
        low.starts_with("of=/dev/") || low.starts_with("if=/dev/")
    }) {
        return Some("raw disk write");
    }
    None
}

pub(super) fn segment_danger(command: &str, extra: &[String], depth: u32) -> Option<String> {
    for seg in tokenize(command) {
        let words = &seg.words;
        let Some(index) = command_index(words) else { continue };
        let name = command_name(&words[index]);
        let args = &words[index + 1..];
        // `"$(which bash)" -lc 'rm -rf /'`: the executable is computed at run time, so the command word itself says
        // nothing; if the segment nevertheless asks a shell to run a literal command, judge that literal.
        if words[index].contains("$(") || words[index].starts_with('`') {
            if let Some(inner) = shell_command_flag(args) {
                if let Some(reason) = nested(&inner, extra, depth) {
                    return Some(reason);
                }
            }
        }
        // A command word computed at run time (`$x`, `${x}`, `$(...)`, backticks): the classifier cannot
        // see which program will run. When its literal arguments carry a destructive shape, fail closed.
        let dynamic_command =
            words[index].starts_with('$') || words[index].starts_with('`') || words[index].contains("$(");
        if dynamic_command {
            if let Some(reason) = destructive_arguments(args) {
                return Some(format!("dynamic command with {reason}"));
            }
        }
        match name.as_str() {
            "rm" => {
                if rm_forced_recursive(args) {
                    return Some("recursive forced delete".to_string());
                }
                // PowerShell maps `rm` to Remove-Item: `rm -Recurse` is a recursive delete there.
                if powershell_recurse(args) {
                    return Some("PowerShell recursive delete".to_string());
                }
            }
            "git" => {
                if git_push_forced(args) {
                    return Some("force push (publishes history)".to_string());
                }
            }
            "remove-item" | "ri" => {
                if powershell_recurse(args) {
                    if powershell_force(args) {
                        return Some("PowerShell recursive delete".to_string());
                    }
                    return Some("PowerShell recursive delete".to_string());
                }
            }
            "rd" | "rmdir" | "del" | "erase" => {
                if windows_recursive_delete(&name, args) {
                    return Some("recursive directory delete".to_string());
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
                if args
                    .iter()
                    .any(|a| is_drive_target(a) || starts_with_ci(a, "/fs") || a.starts_with("/dev/"))
                {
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
                let mut inner: Option<String> = None;
                for (idx, arg) in args.iter().enumerate() {
                    let low = arg.to_ascii_lowercase();
                    if low.starts_with("/c") || low.starts_with("/k") {
                        let rest = &arg[2..];
                        let mut parts: Vec<String> = Vec::new();
                        if !rest.is_empty() {
                            parts.push(rest.to_string());
                        }
                        parts.extend(args[idx + 1..].iter().cloned());
                        inner = Some(parts.join(" "));
                        break;
                    }
                }
                if let Some(inner) = inner {
                    if let Some(reason) = nested(inner.trim(), extra, depth) {
                        return Some(reason);
                    }
                }
            }
            "powershell" | "pwsh" => {
                let mut i = 0;
                while i < args.len() {
                    let low = args[i].to_ascii_lowercase();
                    if is_ps_encoded_flag(&low) || is_ps_command_flag(&low) {
                        let Some(next) = args.get(i + 1) else { break };
                        if is_ps_encoded_flag(&low) {
                            return match decode_powershell_encoded(next) {
                                Some(text) => nested(&text, extra, depth),
                                None => Some("encoded PowerShell command".to_string()),
                            };
                        }
                        let inner = args[i + 1..].join(" ");
                        if let Some(reason) = nested(&inner, extra, depth) {
                            return Some(reason);
                        }
                        break;
                    }
                    i += 1;
                }
            }
            "bash" | "sh" | "zsh" | "dash" | "ksh" | "mksh" => {
                if let Some(inner) = shell_c_flag(args) {
                    if let Some(reason) = nested(&inner, extra, depth) {
                        return Some(reason);
                    }
                } else if (seg.piped_in || seg.stdin_redirected) && !args.iter().any(|a| !a.starts_with('-')) {
                    // `echo 'rm -rf /' | bash`, `bash <<< 'rm -rf /'`: the command is fed on stdin and cannot be
                    // inspected here — fail closed.
                    return Some("shell reads commands from stdin (cannot be verified)".to_string());
                }
            }
            "eval" => {
                let inner = args.join(" ");
                if let Some(reason) = nested(&inner, extra, depth) {
                    return Some(reason);
                }
            }
            "xargs" => {
                let mut i = 0usize;
                while i < args.len() && args[i].starts_with('-') {
                    let low = args[i].to_ascii_lowercase();
                    let key = low.trim_start_matches('-');
                    let takes_value = matches!(
                        key,
                        "i" | "n"
                            | "l"
                            | "p"
                            | "d"
                            | "e"
                            | "s"
                            | "a"
                            | "max-args"
                            | "max-lines"
                            | "max-procs"
                            | "delimiter"
                            | "eof"
                            | "replace"
                            | "arg-file"
                    ) && !low.trim_start_matches('-').contains('=');
                    i += 1;
                    if takes_value && i < args.len() {
                        i += 1;
                    }
                }
                if i < args.len() {
                    let inner = args[i..].join(" ");
                    if let Some(reason) = nested(&inner, extra, depth) {
                        return Some(reason);
                    }
                }
            }
            "su" => {
                if let Some(inner) = flag_value(args, "-c", "--command") {
                    if let Some(reason) = nested(&inner, extra, depth) {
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

fn starts_with_ci(value: &str, prefix: &str) -> bool {
    value.len() >= prefix.len() && value[..prefix.len()].eq_ignore_ascii_case(prefix)
}

pub(super) fn normalised(command: &str) -> String {
    lex::normalise_for_scan(command)
}

pub(super) fn substitutions(command: &str) -> Vec<String> {
    lex::command_substitutions(command)
}

pub(super) fn classify(command: &str, extra: &[String], depth: u32) -> Option<String> {
    segment_danger(command, extra, depth)
}
