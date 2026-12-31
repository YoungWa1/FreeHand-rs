//! The pure, dependency-free half of the approval gate: danger rules and the mode predicates.
//!
//! Moved out of `freehand-extras` so the web server (`POST /api/sessions/{sid}/shell` for `!command` and the
//! workbench terminal's submitted lines) can apply exactly the same rules the model's bash tool gets, without a
//! dependency on the optional wrapper crate. Interactive confirmation and the `FREEHAND_BASH` plumbing stay in
//! `freehand-extras::gate`.
//!
//! The shell tokenising and classification live in [`shell`]. A `GatePolicy` snapshot (parsed from
//! [`GATE_POLICY_ENV`]) is the policy the launcher handed to the gate process; the gate must prefer that snapshot
//! over a configuration file the model's shell can rewrite.

mod shell;

#[cfg(test)]
mod tests;

/// Context-free patterns matched against the lower-cased command text (a whitespace-collapsed copy and the
/// device-path-normalised copy alike).
///
/// Command-name rules (delete, format, force push, power off, ...) live in [`shell`] and are matched at command
/// position instead, so mentioning them in an argument (`grep "shutdown" docs`, `git commit -m "fix mkfs"`,
/// `echo "a destructive one-liner"`) is no longer a false positive. What remains here are constructs that are
/// dangerous wherever they occur: writes to a raw block device, the gate's own variable names used as a command
/// (the `$` expansion form only, not a plain mention of the name), and a fork bomb.
pub const RULES: &[(&str, &str)] = &[
    ("> /dev/sd", "raw block device write"),
    (">/dev/sd", "raw block device write"),
    ("of=/dev/sd", "raw disk write"),
    ("tee /dev/sd", "raw block device write"),
    ("> /dev/nvme", "raw block device write"),
    (">/dev/nvme", "raw block device write"),
    ("of=/dev/nvme", "raw disk write"),
    ("tee /dev/nvme", "raw block device write"),
    ("> /dev/disk", "raw block device write"),
    (">/dev/disk", "raw block device write"),
    ("of=/dev/disk", "raw disk write"),
    ("> /dev/mmcblk", "raw block device write"),
    (">/dev/mmcblk", "raw block device write"),
    ("of=/dev/mmcblk", "raw disk write"),
    ("> /dev/mapper/", "raw block device write"),
    (">/dev/mapper/", "raw block device write"),
    ("> /dev/dm-", "raw block device write"),
    (">/dev/dm-", "raw block device write"),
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
        "$freehand_gate_policy",
        "internal approval policy variable cannot be used as a shell",
    ),
    (
        "${freehand_gate_policy",
        "internal approval policy variable cannot be used as a shell",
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
/// `eval`, `xargs`, `su -c`, subshells, compound commands) so the rules cannot be sidestepped by wrapping the same
/// command. Structures the classifier does not model fail closed.
pub fn danger(command: &str, extra: &[String]) -> Option<String> {
    danger_at_depth(command, extra, 0)
}

pub(super) fn danger_at_depth(command: &str, extra: &[String], depth: u32) -> Option<String> {
    if depth > 4 {
        // Fail closed: a command nested deeper than the classifier inspects is refused rather than waved through.
        return Some("command nesting is too deep to verify safely".to_string());
    }
    let normalised = shell::normalised(command);
    let command = normalised.as_str();
    // Command substitutions and backticks run their contents as a command of their own.
    for inner in shell::substitutions(command) {
        if let Some(reason) = danger_at_depth(&inner, extra, depth + 1) {
            return Some(reason);
        }
    }
    // Quote- and option-aware classification first (F49): catches flag orderings, bundled short flags, option-taking
    // wrappers, subshells, compound commands and quoted arguments that a literal list cannot.
    if let Some(reason) = shell::classify(command, extra, depth) {
        return Some(reason);
    }
    let lower = command.to_ascii_lowercase();
    // Matching runs on the raw text, on a whitespace-collapsed copy (X F11) and on a path-normalised copy so
    // `> /dev//sda` and `> /dev/../dev/sda` do not slip past the literal device rules.
    let spaced = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    let normalised_paths = normalize_device_paths(&spaced);
    for (pattern, reason) in RULES {
        if lower.contains(pattern) || spaced.contains(pattern) || normalised_paths.contains(pattern) {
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

/// Collapse `//`, `.` and `..` segments in device paths so `> /dev//sda` and `> /dev/../dev/sda` normalise to
/// `/dev/sda` before the literal device rules are checked.
fn normalize_device_paths(text: &str) -> String {
    let mut collapsed = String::with_capacity(text.len());
    let mut previous_slash = false;
    for ch in text.chars() {
        if ch == '/' {
            if !previous_slash {
                collapsed.push(ch);
            }
            previous_slash = true;
        } else {
            previous_slash = false;
            collapsed.push(ch);
        }
    }
    while collapsed.contains("/./") {
        collapsed = collapsed.replace("/./", "/");
    }
    while let Some(at) = collapsed.find("/../") {
        let before = &collapsed[..at];
        let cut = before.rfind('/').unwrap_or(0);
        let after = &collapsed[at + 4..];
        collapsed = format!("{}/{}", &collapsed[..cut], after);
    }
    collapsed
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

/// Environment variable the launcher uses to hand the gate process an immutable snapshot of the approval policy.
pub const GATE_POLICY_ENV: &str = "FREEHAND_GATE_POLICY";

/// Snapshot of the approval policy the gate process enforces.
///
/// The launcher (`freehand-rs`) serialises its validated `extras.json` approval section into
/// [`GATE_POLICY_ENV`] when it installs the gate; the gate then never re-reads a file the model's shell can rewrite
/// while the session runs. `extras.json` edits take effect on the next launch, not mid-session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GatePolicy {
    pub enabled: bool,
    pub mode: String,
    pub extra_patterns: Vec<String>,
}

impl GatePolicy {
    /// The installed default: enabled, `deny` (matches the routing configuration's default when no file exists).
    pub fn installed_default() -> Self {
        Self {
            enabled: true,
            mode: "deny".to_string(),
            extra_patterns: Vec::new(),
        }
    }

    /// Parse the JSON snapshot. Unknown modes and wrong shapes are errors the caller must fail closed on.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|error| format!("policy is not valid JSON: {error}"))?;
        let object = value
            .as_object()
            .ok_or_else(|| "policy must be a JSON object".to_string())?;
        let enabled = object
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| "policy.enabled must be a boolean".to_string())?;
        let mode = object
            .get("mode")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "policy.mode must be a string".to_string())?
            .to_string();
        if !mode_is_known(&mode) {
            return Err(format!(
                "unknown approval.mode `{mode}` (expected deny, ask, yolo or off)"
            ));
        }
        let extra_patterns = match object.get("extra_patterns") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| "policy.extra_patterns must hold strings".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err("policy.extra_patterns must be an array".to_string()),
        };
        Ok(Self {
            enabled,
            mode,
            extra_patterns,
        })
    }

    /// Serialise for [`GATE_POLICY_ENV`].
    pub fn to_json(&self) -> String {
        serde_json::json!({
            "enabled": self.enabled,
            "mode": self.mode,
            "extra_patterns": self.extra_patterns,
        })
        .to_string()
    }

    /// Whether the gate enforces (`deny`/`ask` with it enabled).
    pub fn enforces(&self) -> bool {
        enforces_policy(self.enabled, &self.mode)
    }

    /// The refusal for one command under this snapshot.
    pub fn refusal(&self, command: &str, yolo: bool) -> Option<String> {
        refusal_without_confirm(self.enabled, &self.mode, &self.extra_patterns, command, yolo)
    }
}

/// Parse the approval section out of an `extras.json` document (or its absence). Mirrors the routing
/// configuration's serde defaults: a missing file (or a document without an `approval` key) means the installed
/// default (enabled, `deny`); an `approval` object without `enabled` is disabled; an unknown mode is an error.
pub fn policy_from_extras_json(text: Option<&str>) -> Result<GatePolicy, String> {
    let Some(text) = text else {
        return Ok(GatePolicy::installed_default());
    };
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("extras.json is not valid JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "extras.json must hold a JSON object".to_string())?;
    let approval = match object.get("approval") {
        None | Some(serde_json::Value::Null) => return Ok(GatePolicy::installed_default()),
        Some(approval) => approval,
    };
    let approval = approval
        .as_object()
        .ok_or_else(|| "extras.json:approval must be a JSON object".to_string())?;
    let enabled = approval
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let mode = approval
        .get("mode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("deny")
        .to_string();
    if !mode_is_known(&mode) {
        return Err(format!(
            "unknown approval.mode `{mode}` (expected deny, ask, yolo or off)"
        ));
    }
    let extra_patterns = match approval.get("extra_patterns") {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(_) => return Err("extras.json:approval.extra_patterns must be an array".to_string()),
    };
    Ok(GatePolicy {
        enabled,
        mode,
        extra_patterns,
    })
}

/// Fail-closed line gate for interactive terminal input (`!command` and web/workbench terminal lines).
///
/// Input arrives in chunks; line editing (backspace, Ctrl-C/Ctrl-U) is folded in. A chunk that contains any control
/// character the gate cannot model (escape sequences, arrow keys, tab completion, …) poisons the current line: the
/// next submit is refused with an explicit reason instead of being waved through after the tracked line was silently
/// cleared (the old behaviour let `↑` + Enter run a history command the gate never saw).
#[derive(Debug, Default, Clone)]
pub struct TerminalGate {
    pending: String,
    poisoned: bool,
}

impl TerminalGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one input chunk. Returns the refusal reason for the first offending submitted line (or for a poisoned
    /// line), and drops the tracked state. The caller should send `\u{3}` to the shell and discard this gate.
    pub fn feed(&mut self, policy: &GatePolicy, yolo: bool, text: &str) -> Option<String> {
        if yolo || !policy.enabled || policy.mode == "yolo" || policy.mode == "off" {
            self.pending.clear();
            self.poisoned = false;
            return None;
        }
        let mut refusal: Option<String> = None;
        for ch in text.chars() {
            match ch {
                '\r' | '\n' => {
                    let line = std::mem::take(&mut self.pending);
                    if self.poisoned {
                        self.poisoned = false;
                        if refusal.is_none() {
                            refusal =
                                Some("terminal input contained control sequences that cannot be verified".to_string());
                        }
                        continue;
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Some(reason) =
                        refusal_without_confirm(policy.enabled, &policy.mode, &policy.extra_patterns, trimmed, yolo)
                    {
                        if refusal.is_none() {
                            refusal = Some(reason);
                        }
                    }
                }
                '\u{7f}' | '\u{8}' => {
                    if !self.poisoned {
                        self.pending.pop();
                    }
                }
                '\u{3}' | '\u{15}' => {
                    self.pending.clear();
                    self.poisoned = false;
                }
                ch if ch.is_control() => {
                    // Escape sequences, arrows, tab completion: the tracked line no longer matches what the shell
                    // will execute; refuse the next submit until the line is cancelled.
                    self.pending.clear();
                    self.poisoned = true;
                }
                ch => {
                    if !self.poisoned {
                        self.pending.push(ch);
                    }
                }
            }
        }
        if refusal.is_some() {
            self.pending.clear();
            self.poisoned = false;
        }
        refusal
    }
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
