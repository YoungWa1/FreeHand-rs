//! Rotating `log/superagent.log` plus the redaction rules from §7.2: tokens and secret-looking environment
//! values never reach a log line, an event or a status output.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_LOG_BYTES: u64 = 5_000_000;

pub struct Logger {
    path: PathBuf,
    file: Mutex<Option<File>>,
}

impl Logger {
    pub fn open(path: &Path) -> Logger {
        Logger {
            path: path.to_path_buf(),
            file: Mutex::new(None),
        }
    }

    pub fn info(&self, message: &str) {
        self.write("info", message);
    }
    pub fn warn(&self, message: &str) {
        self.write("warn", message);
    }
    pub fn error(&self, message: &str) {
        self.write("error", message);
    }

    fn write(&self, level: &str, message: &str) {
        let mut guard = match self.file.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(meta) = std::fs::metadata(&self.path) {
            if meta.len() > MAX_LOG_BYTES {
                *guard = None;
                let rotated = self.path.with_extension("log.1");
                let _ = std::fs::remove_file(&rotated);
                let _ = std::fs::rename(&self.path, &rotated);
            }
        }
        if guard.is_none() {
            *guard = OpenOptions::new().create(true).append(true).open(&self.path).ok();
            // The log directory and its file are owner-only from the first write, not only when the panel
            // happens to be enabled (review S-2).
            if let Some(parent) = self.path.parent() {
                crate::config::restrict_once(parent, true);
            }
            crate::config::restrict_once(&self.path, false);
        }
        if let Some(file) = guard.as_mut() {
            let line = format!("[{:.3}] {level} {}\n", now_secs(), redact(message));
            let _ = file.write_all(line.as_bytes());
        }
    }
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

/// Redact `token=<value>` / `Bearer <value>` and any environment value whose name looks secret (`*KEY*`,
/// `*SECRET*`, `*TOKEN*`, at least 8 chars) — the same idea as `freehand_agent::bash::redact_env_secrets`.
pub fn redact(text: &str) -> String {
    let secrets: Vec<String> = std::env::vars()
        .filter(|(key, value)| is_secret_name(key) && value.len() >= 8)
        .map(|(_, value)| value)
        .collect();
    redact_with(text, &secrets)
}

fn is_secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.contains("KEY") || upper.contains("SECRET") || upper.contains("TOKEN")
}

/// Deterministic redaction with injected secret values (unit-testable without mutating the environment).
pub fn redact_with(text: &str, secrets: &[String]) -> String {
    let mut out = redact_prefixed_tokens(text);
    out = redact_after(&out, &["token=", "Bearer ", "bearer "]);
    for secret in secrets {
        if secret.len() >= 8 {
            out = out.replace(secret.as_str(), "[redacted]");
        }
    }
    out
}

/// Credential prefixes that identify a token on their own, without a `token=` label (review S-6).
const TOKEN_PREFIXES: &[&str] = &["github_pat_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "sk-"];

/// Shortest suffix that still looks like a credential rather than ordinary prose.
const TOKEN_SUFFIX_MIN: usize = 20;

/// Replace every `<prefix><20+ token chars>` with `[redacted]`, prefix included. A prefix followed by fewer
/// characters (a sentence like "the sk-" or a short id) is left alone.
pub fn redact_prefixed_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let mut earliest: Option<(usize, &str)> = None;
        for prefix in TOKEN_PREFIXES {
            if let Some(at) = rest.find(prefix) {
                if earliest.map(|(index, _)| at < index).unwrap_or(true) {
                    earliest = Some((at, prefix));
                }
            }
        }
        let Some((at, prefix)) = earliest else {
            out.push_str(rest);
            break;
        };
        let start = at + prefix.len();
        let end = rest[start..]
            .char_indices()
            .find(|(_, ch)| !is_token_char(*ch))
            .map(|(index, _)| start + index)
            .unwrap_or(rest.len());
        out.push_str(&rest[..at]);
        if end - start >= TOKEN_SUFFIX_MIN {
            out.push_str("[redacted]");
        } else {
            out.push_str(&rest[at..end]);
        }
        rest = &rest[end..];
    }
    out
}

/// Replace the run of token characters following each needle (keeping the needle itself).
fn redact_after(text: &str, needles: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: while !rest.is_empty() {
        let mut earliest: Option<(usize, &str)> = None;
        for needle in needles {
            if let Some(at) = rest.find(needle) {
                if earliest.map(|(index, _)| at < index).unwrap_or(true) {
                    earliest = Some((at, needle));
                }
            }
        }
        let Some((at, needle)) = earliest else {
            out.push_str(rest);
            break;
        };
        let split = at + needle.len();
        out.push_str(&rest[..split]);
        let mut end = rest.len();
        for (index, ch) in rest[split..].char_indices() {
            if !is_token_char(ch) {
                end = split + index;
                break;
            }
        }
        let token_len = end.saturating_sub(split);
        if token_len > 0 {
            out.push_str("[redacted]");
            rest = &rest[end..];
            continue 'outer;
        }
        rest = &rest[split..];
    }
    out
}

fn is_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~' | '+' | '/' | '=')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_token_values_and_known_secrets() {
        let out = redact_with(
            "GET /?token=abcd1234efgh&x=1 Authorization: Bearer sk-secret-value-1234 key=sk-live-abcdef123456",
            &["sk-secret-value-1234".to_string()],
        );
        assert!(!out.contains("abcd1234efgh"));
        assert!(!out.contains("sk-secret-value-1234"));
        assert!(out.contains("token=[redacted]"));
        assert!(out.contains("Bearer [redacted]"));
        assert!(out.contains("x=1"));
    }

    #[test]
    fn short_or_unrelated_values_survive() {
        let out = redact_with("hello world, token=abc", &["x".to_string()]);
        assert_eq!(out, "hello world, token=[redacted]");
        assert_eq!(redact_with("nothing secret here", &[]), "nothing secret here");
    }

    #[test]
    fn credential_prefixes_are_redacted_without_a_token_label() {
        // `gh` echoes its own credential in some failure messages, and a model may print one in a summary.
        for (secret, prefix) in [
            ("ghp_0123456789abcdefghijABCDEFGHIJ012345", "ghp_"),
            ("gho_0123456789abcdefghijABCDEFGHIJ012345", "gho_"),
            ("ghu_0123456789abcdefghijABCDEFGHIJ012345", "ghu_"),
            ("ghs_0123456789abcdefghijABCDEFGHIJ012345", "ghs_"),
            ("ghr_0123456789abcdefghijABCDEFGHIJ012345", "ghr_"),
            ("github_pat_0123456789_abcdefghijklmnopqrstuvwxyz", "github_pat_"),
            ("sk-proj-0123456789abcdefghijklmnop", "sk-"),
        ] {
            let text = format!("error from gh: authorization {secret} failed");
            let out = redact_with(&text, &[]);
            assert!(!out.contains(secret), "{prefix}: {out}");
            assert!(out.contains("[redacted]"), "{prefix}: {out}");
            assert!(out.contains("error from gh:"), "{prefix}: {out}");
            assert!(out.contains("failed"), "{prefix}: {out}");
        }
        // A prefix with too few characters after it is prose, not a credential.
        assert_eq!(
            redact_with("the sk- thing and ghp_short", &[]),
            "the sk- thing and ghp_short"
        );
        // A token that also carries a `token=` label is still redacted exactly once.
        let labelled = redact_with("GET /?token=ghp_0123456789abcdefghijABCDEFGHIJ012345", &[]);
        assert_eq!(labelled, "GET /?token=[redacted]");
    }

    #[test]
    fn logger_writes_redacted_lines() {
        let dir = std::env::temp_dir().join(format!("fh-sa-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let logger = Logger::open(&dir.join("log").join("superagent.log"));
        logger.info("started with token=supersecrettoken");
        let text = std::fs::read_to_string(dir.join("log").join("superagent.log")).unwrap();
        assert!(text.contains("token=[redacted]"));
        assert!(!text.contains("supersecrettoken"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
