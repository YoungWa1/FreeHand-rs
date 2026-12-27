//! Helpers shared by the `github` Source: `gh` invocation, failure classification, ISO-8601 parsing, mentions
//! and thread-key helpers. Split from `github.rs` so every production source file stays under 1,000 lines.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::model::truncate_utf8;

use super::PollError;

const GH_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const NOTIFICATION_REASONS: &[&str] = &[
    "mention",
    "assign",
    "author",
    "comment",
    "review_requested",
    "ci_activity",
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GhErrorKind {
    RateLimited { until: f64 },
    NotFound,
    Auth,
    Other,
}

#[derive(Debug, Clone)]
pub(crate) struct GhError {
    pub kind: GhErrorKind,
    pub message: String,
}

impl GhError {
    pub(crate) fn other(message: impl Into<String>) -> GhError {
        GhError {
            kind: GhErrorKind::Other,
            message: message.into(),
        }
    }
    pub(crate) fn to_poll_error(&self, now: f64) -> PollError {
        match self.kind {
            GhErrorKind::RateLimited { until } => PollError::rate_limited(self.message.clone(), until.max(now + 5.0)),
            GhErrorKind::NotFound => PollError::not_found(self.message.clone()),
            GhErrorKind::Auth | GhErrorKind::Other => PollError::other(self.message.clone()),
        }
    }
}

pub(crate) fn classify_failure(status: &str, stderr: &str, now: f64) -> GhError {
    let combined = format!("{status}\n{stderr}");
    let lower = combined.to_lowercase();
    if lower.contains("http 404") || lower.contains("not found") || lower.contains("could not resolve to a node") {
        return GhError {
            kind: GhErrorKind::NotFound,
            message: first_line(&combined),
        };
    }
    if lower.contains("http 403") || lower.contains("http 429") || lower.contains("rate limit") {
        let until = reset_from_text(&combined).unwrap_or(now + 60.0);
        return GhError {
            kind: GhErrorKind::RateLimited { until },
            message: first_line(&combined),
        };
    }
    if lower.contains("http 401")
        || lower.contains("authentication")
        || lower.contains("not logged into")
        || lower.contains("gh auth login")
    {
        return GhError {
            kind: GhErrorKind::Auth,
            message: first_line(&combined),
        };
    }
    GhError {
        kind: GhErrorKind::Other,
        message: first_line(&combined),
    }
}

pub(crate) fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("gh failed");
    // `gh` may echo a credential in its own error text: redact before this string can reach health/events/logs
    // (review S-6).
    let redacted = crate::log::redact(line);
    truncate_utf8(&redacted, 300)
}

pub(crate) fn reset_from_text(text: &str) -> Option<f64> {
    // `to_ascii_lowercase` keeps the byte length identical to `text`, so the offset found in one string is a
    // valid index in the other. `to_lowercase` can change the length (`İ` → `i̇`) and then the slice below
    // would panic on a non-char boundary (review R4).
    let lower = text.to_ascii_lowercase();
    let at = lower.find("x-ratelimit-reset:")?;
    let rest = &text[at + "x-ratelimit-reset:".len()..];
    let digits: String = rest.trim_start().chars().take_while(|ch| ch.is_ascii_digit()).collect();
    digits.parse::<f64>().ok()
}

/// Run `gh` with the isolated config directory and a hard 30 s timeout. Returns stdout on exit 0.
pub(crate) fn run_gh(
    cli: &str,
    gh_dir: &Path,
    args: &[String],
    stdin_text: Option<&str>,
    now: f64,
) -> Result<String, GhError> {
    let _ = std::fs::create_dir_all(gh_dir);
    // The isolated `gh` config holds its credentials: owner-only from the first poll (review S-2).
    crate::config::restrict_once(gh_dir, true);
    let mut command = Command::new(cli);
    command
        .args(args)
        .env("GH_CONFIG_DIR", gh_dir)
        .stdin(if stdin_text.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: gh is a console tool
    }
    let mut child = command
        .spawn()
        .map_err(|error| GhError::other(format!("cannot start {cli}: {error}")))?;
    let pid = child.id();
    let stdin_pipe = child.stdin.take();
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = out_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = err_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    // stdin is written on its own thread, after both readers are already draining: writing it inline could
    // deadlock against a child that fills stdout/stderr before reading stdin, and the write would sit outside
    // the timeout loop below (review R5).
    if let (Some(mut stdin), Some(text)) = (stdin_pipe, stdin_text) {
        let text = text.to_string();
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
            let _ = stdin.flush();
        });
    }
    let deadline = Instant::now() + GH_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    // `pid` is this process's own unreaped child, so the number cannot have been reused; the
                    // persisted-pid identity check in `process_id` does not apply here.
                    freehand_agent::bash::kill_tree(pid);
                    let _ = child.wait();
                    return Err(GhError::other(format!("gh timed out after {}s", GH_TIMEOUT.as_secs())));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(GhError::other(format!("gh wait failed: {error}"))),
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    if status.success() {
        Ok(stdout)
    } else {
        Err(classify_failure(&status.to_string(), &stderr, now))
    }
}

/// Parse GitHub's UTC ISO-8601 timestamps (`2026-12-24T12:34:56Z`) into epoch seconds.
pub(crate) fn parse_iso8601(text: &str) -> Option<f64> {
    let trimmed = text.trim().trim_end_matches('Z');
    let (date, time) = trimmed.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    let mut time_parts = time.split(':');
    let hour: f64 = time_parts.next()?.parse().ok()?;
    let minute: f64 = time_parts.next()?.parse().ok()?;
    let second: f64 = time_parts.next().unwrap_or("0").parse().ok()?;
    Some(days_from_civil(year, month, day) as f64 * 86400.0 + hour * 3600.0 + minute * 60.0 + second)
}

pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month = month as i64;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Whether `body` mentions `@login` (case-insensitive; also any `@` for the generic "addressed" check).
pub(crate) fn mentions(body: &str, login: &str) -> bool {
    if login.is_empty() {
        return false;
    }
    let lower = body.to_lowercase();
    let needle = format!("@{}", login.to_lowercase());
    lower.match_indices(&needle).any(|(at, _)| {
        lower[at + needle.len()..]
            .chars()
            .next()
            .map(|ch| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
            .unwrap_or(true)
    })
}

/// `github:<owner/repo>#<number>` → `(owner/repo, number)`, for a channel or Thread key.
pub(crate) fn parse_thread_key(key: &str) -> Option<(String, String)> {
    let rest = key.strip_prefix("github:")?;
    let (repo, number) = rest.rsplit_once('#')?;
    if repo.split('/').count() == 2 && number.chars().all(|ch| ch.is_ascii_digit()) && !number.is_empty() {
        Some((repo.to_string(), number.to_string()))
    } else {
        None
    }
}

/// Turn a repository URL into `owner/repo` when it looks like `https://api.github.com/repos/owner/repo`.
pub(crate) fn repo_from_api_url(url: &str) -> Option<String> {
    let rest = url.split("/repos/").nth(1)?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

pub(crate) fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub(crate) fn login_of(user: &Value) -> String {
    user.get("login")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn user_is_bot(login: &str, user_type: &str) -> bool {
    user_type.eq_ignore_ascii_case("Bot") || login.ends_with("[bot]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_limit_reset_survives_non_ascii_text_before_it() {
        // `to_lowercase` would lengthen `İ` (2 bytes → 3) and the offset from the lowered string would then
        // be out of bounds of the original, panicking on a slice (review R4).
        assert_eq!(reset_from_text("İ x-ratelimit-reset: 123"), Some(123.0));
        assert_eq!(reset_from_text("ẞİİİİİ 9007199254740992"), None);
        assert_eq!(
            reset_from_text("HTTP 403 — 限流\nX-RateLimit-Reset: 1735000000\n"),
            Some(1_735_000_000.0)
        );
        assert_eq!(reset_from_text("no header here"), None);
    }

    #[test]
    fn the_first_error_line_is_redacted_before_it_can_be_stored() {
        let line = first_line("HTTP 401: bad credentials for token ghp_0123456789abcdefghijABCDEFGHIJ012345\nsecond");
        assert!(!line.contains("ghp_0123456789"), "{line}");
        assert!(line.contains("[redacted]"), "{line}");
        assert!(line.contains("HTTP 401"), "{line}");
        assert!(!line.contains("second"), "only the first line is kept: {line}");
    }

    const STDIN_HELPER_FILTER: &str = "gh_stdin_helper_writes_stdout_before_reading_stdin";

    /// Helper half of the `run_gh` stdin regression (review R5): when `GH_CONFIG_DIR` names the helper directory,
    /// this test binary acts as a fake `gh` that fills its stdout **before** it starts reading stdin, then drains
    /// stdin and reports how many bytes it read. Normal test runs never set that variable and return at once.
    #[test]
    fn gh_stdin_helper_writes_stdout_before_reading_stdin() {
        let is_helper = std::env::var_os("GH_CONFIG_DIR")
            .map(|value| value.to_string_lossy().contains("gh-stdin-helper"))
            .unwrap_or(false);
        if !is_helper {
            return;
        }
        use std::io::{Read, Write};
        let mut out = std::io::stdout();
        let chunk = vec![b'A'; 8 * 1024];
        for _ in 0..32 {
            let _ = out.write_all(&chunk);
        }
        let _ = out.flush();
        let mut sink = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut sink);
        println!("HELPER_STDIN_BYTES={}", sink.len());
    }

    /// A child that fills stdout before reading stdin must not deadlock the stdin write (review R5). Before the fix
    /// `run_gh` wrote the whole stdin inline, before the stdout/stderr reader threads existed: a child that blocked
    /// on a full stdout pipe while the parent blocked on a full stdin pipe hung until the 30 s timeout. The test
    /// re-enters this test binary as the fake `gh` (no shell, same on Windows and Unix).
    #[test]
    fn a_child_that_fills_stdout_before_reading_stdin_does_not_block_the_stdin_write() {
        let exe = std::env::current_exe().expect("locate the test executable");
        let gh_dir = std::env::temp_dir().join(format!("fh-gh-stdin-helper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&gh_dir);
        std::fs::create_dir_all(&gh_dir).expect("temp dir");
        // 256 KiB: larger than the pipe buffers on both platforms, so an inline write would block.
        let payload = "p".repeat(256 * 1024);
        let args = vec![STDIN_HELPER_FILTER.to_string(), "--nocapture".to_string()];
        let started = std::time::Instant::now();
        let result = run_gh(&exe.to_string_lossy(), &gh_dir, &args, Some(&payload), 0.0);
        let elapsed = started.elapsed();
        let _ = std::fs::remove_dir_all(&gh_dir);
        let stdout = result.expect("the helper must finish instead of timing out");
        assert!(
            stdout.contains(&format!("HELPER_STDIN_BYTES={}", payload.len())),
            "the whole stdin payload must arrive: {stdout}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(25),
            "the write must not wait for the timeout: {elapsed:?}"
        );
    }
}
