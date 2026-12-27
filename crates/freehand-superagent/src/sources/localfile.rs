//! `localfile` Source (§4.4): each `*.json` file in `spool/inbox` is one Trigger.
//!
//! Schema: `{"actor":"youngwa","addressed":true,"thread":"demo-1","kind":"request","body":"…"}` with optional
//! `title`, `id`, `replyTo` and `scope`. Processed files move to `spool/processed`; replies append to
//! `spool/outbox/<thread>.md`. Used for offline acceptance and as the local queue.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::config;
use crate::model::*;

use super::{PollError, PollReport, SendCtx, SendOutcome, Source, SourceCtx, SourceEnv};

/// Largest inbox document that is read into memory; a bigger `*.json` is moved aside unread (review R6).
pub const INBOX_MAX_BYTES: u64 = 1024 * 1024;
/// Size at which an outbox `<thread>.md` is rotated to `<thread>.md.1` before the next append (review R6).
pub const OUTBOX_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// How much of an outbox file `thread_context` reads (it only keeps the last 1200 characters anyway).
pub const OUTBOX_TAIL_BYTES: u64 = 16 * 1024;

pub struct LocalFileSource {
    inbox: PathBuf,
    outbox: PathBuf,
    processed: PathBuf,
}

impl LocalFileSource {
    pub fn new(env: &SourceEnv) -> LocalFileSource {
        let cfg = env.cfg();
        let cfg = &cfg.sources.localfile;
        LocalFileSource {
            inbox: config::spool_dir(&env.state_dir, &cfg.inbox, "inbox"),
            outbox: config::spool_dir(&env.state_dir, &cfg.outbox, "outbox"),
            processed: config::spool_dir(&env.state_dir, &cfg.processed, "processed"),
        }
    }

    pub fn inbox_dir(&self) -> &Path {
        &self.inbox
    }
    pub fn outbox_dir(&self) -> &Path {
        &self.outbox
    }
    pub fn processed_dir(&self) -> &Path {
        &self.processed
    }
}

fn safe_name(text: &str) -> String {
    let name: String = text
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = name.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "thread".to_string()
    } else {
        trimmed
    }
}

fn thread_from_channel(channel: &str) -> String {
    channel.strip_prefix("localfile:").unwrap_or(channel).to_string()
}

/// The last [`OUTBOX_TAIL_BYTES`] of an outbox document (the whole file when it is shorter). Reading the tail
/// keeps `thread_context` cheap however long the append-only outbox has grown (review R6).
pub fn outbox_tail(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len <= OUTBOX_TAIL_BYTES {
        return std::fs::read_to_string(path).ok();
    }
    file.seek(SeekFrom::End(-(OUTBOX_TAIL_BYTES as i64))).ok()?;
    let mut bytes = Vec::with_capacity(OUTBOX_TAIL_BYTES as usize);
    file.read_to_end(&mut bytes).ok()?;
    // Drop a partial UTF-8 sequence left at the seek boundary.
    let aligned = bytes.iter().position(|byte| byte & 0xC0 != 0x80).unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[aligned..]).into_owned())
}

/// Parse one inbox JSON document into a Trigger (source-native id = `localfile:<file-stem>` or `id`).
pub fn parse_trigger(file_name: &str, file_stem: &str, text: &str, now: f64) -> Result<Trigger, String> {
    let value: Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|error| format!("trigger JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "trigger JSON must be an object".to_string())?;
    let body = object.get("body").and_then(Value::as_str).unwrap_or("").to_string();
    let thread = object
        .get("thread")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| file_stem.to_string());
    let actor = object
        .get("actor")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("local")
        .to_string();
    let actor_kind = object
        .get("actorKind")
        .or_else(|| object.get("actor_kind"))
        .and_then(Value::as_str)
        .unwrap_or("human")
        .to_string();
    let addressed = object.get("addressed").and_then(Value::as_bool).unwrap_or(true);
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("request")
        .to_string();
    let at = object.get("at").and_then(Value::as_f64).unwrap_or(now);
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("localfile:{file_stem}"));
    let mut raw = object.clone();
    raw.insert("scope".to_string(), json!("localfile"));
    raw.insert("source_file".to_string(), json!(file_name));
    Ok(Trigger {
        id,
        source_id: "localfile".to_string(),
        thread_keys: vec![format!("localfile:{thread}")],
        kind,
        actor,
        actor_kind,
        addressed,
        body: truncate_utf8(&body, RAW_MAX_BYTES),
        raw: Value::Object(raw),
        at,
        received_at: now,
        disposition: "new".to_string(),
    })
}

fn move_file(from: &Path, to: &Path) {
    if let Some(parent) = to.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if to.exists() {
        let _ = std::fs::remove_file(to);
    }
    if std::fs::rename(from, to).is_err() && std::fs::copy(from, to).is_ok() {
        let _ = std::fs::remove_file(from);
    }
}

impl Source for LocalFileSource {
    fn kind(&self) -> &'static str {
        "localfile"
    }

    fn validate(&self, _config: &Value) -> Result<(), Vec<String>> {
        Ok(())
    }

    fn poll(&mut self, cx: &mut SourceCtx<'_>) -> Result<PollReport, PollError> {
        std::fs::create_dir_all(&self.inbox)
            .map_err(|error| PollError::other(format!("cannot create inbox: {error}")))?;
        let _ = std::fs::create_dir_all(&self.outbox);
        let _ = std::fs::create_dir_all(&self.processed);
        let mut files: Vec<PathBuf> = match std::fs::read_dir(&self.inbox) {
            Ok(entries) => entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
                .collect(),
            Err(error) => return Err(PollError::other(format!("cannot read inbox: {error}"))),
        };
        files.sort();
        let mut errors = Vec::new();
        let mut processed = 0usize;
        for path in files {
            let Some(name) = path.file_name().and_then(|name| name.to_str()).map(str::to_string) else {
                continue;
            };
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("trigger")
                .to_string();
            // The size is checked before the read: an oversized `*.json` (or a stray gigabyte file renamed
            // to `.json`) must never be pulled into memory, and it is not the spool's job to keep retrying it
            // (review R6).
            match std::fs::metadata(&path) {
                Ok(meta) if meta.len() > INBOX_MAX_BYTES => {
                    errors.push(format!(
                        "{name}: {} bytes, above the {INBOX_MAX_BYTES} byte inbox limit",
                        meta.len()
                    ));
                    move_file(&path, &self.processed.join(format!("{name}.invalid")));
                    continue;
                }
                Ok(_) => {}
                Err(error) => {
                    errors.push(format!("{name}: cannot stat ({error})"));
                    continue;
                }
            }
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) => {
                    errors.push(format!("{name}: cannot read ({error})"));
                    continue;
                }
            };
            match parse_trigger(&name, &stem, &text, cx.now) {
                Ok(trigger) => {
                    cx.receive(trigger);
                    move_file(&path, &self.processed.join(&name));
                    processed += 1;
                }
                Err(error) => {
                    errors.push(format!("{name}: {error}"));
                    move_file(&path, &self.processed.join(format!("{name}.invalid")));
                }
            }
        }
        cx.state["last_poll"] = json!(cx.now);
        if !errors.is_empty() {
            return Err(PollError::other(format!("localfile: {}", errors.join("; "))));
        }
        Ok(PollReport {
            received: cx.received,
            detail: format!("{processed} file(s) processed"),
        })
    }

    fn send(&mut self, _cx: &SendCtx<'_>, channel: &str, text: &str) -> SendOutcome {
        if let Err(error) = std::fs::create_dir_all(&self.outbox) {
            return SendOutcome::Retry(format!("cannot create outbox: {error}"));
        }
        let thread = thread_from_channel(channel);
        let path = self.outbox.join(format!("{}.md", safe_name(&thread)));
        // The outbox is append-only by design; without rotation a long-lived Thread would grow without bound
        // and every `thread_context` would have to read the whole file (review R6).
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > OUTBOX_MAX_BYTES {
                let rotated = self.outbox.join(format!("{}.md.1", safe_name(&thread)));
                let _ = std::fs::remove_file(&rotated);
                let _ = std::fs::rename(&path, &rotated);
            }
        }
        let mut file = match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => file,
            Err(error) => return SendOutcome::Retry(format!("cannot open {}: {error}", path.display())),
        };
        let payload = format!("\n\n---\n{text}\n");
        if let Err(error) = file.write_all(payload.as_bytes()) {
            return SendOutcome::Retry(format!("cannot append {}: {error}", path.display()));
        }
        let _ = file.flush();
        SendOutcome::Sent
    }

    fn thread_context(&self, thread: &ThreadRow) -> Option<String> {
        let name = thread.key.strip_prefix("localfile:").unwrap_or(&thread.key);
        let path = self.outbox.join(format!("{}.md", safe_name(name)));
        // Only the tail is ever used, so only the tail is read: the outbox can be megabytes long.
        let text = outbox_tail(&path)?;
        let tail: String = text
            .chars()
            .rev()
            .take(1200)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        Some(tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_trigger_document_with_defaults() {
        let trigger = parse_trigger("a.json", "a", r#"{"actor":"youngwa","addressed":true,"thread":"demo-1","kind":"request","body":"fix the bug","title":"Fix"}"#, 100.0).unwrap();
        assert_eq!(trigger.id, "localfile:a");
        assert_eq!(trigger.thread_keys, vec!["localfile:demo-1".to_string()]);
        assert_eq!(trigger.actor, "youngwa");
        assert!(trigger.is_human());
        assert!(trigger.addressed);
        assert_eq!(trigger.at, 100.0);
        assert_eq!(trigger.scope(), "localfile");
        assert_eq!(trigger.raw["title"], "Fix");
    }

    #[test]
    fn rejects_non_json_and_non_objects() {
        assert!(parse_trigger("a.json", "a", "{bad", 1.0).is_err());
        assert!(parse_trigger("a.json", "a", "[]", 1.0).is_err());
        let fallback = parse_trigger("b.json", "b", "{}", 5.0).unwrap();
        assert_eq!(fallback.id, "localfile:b");
        assert_eq!(fallback.thread_keys, vec!["localfile:b".to_string()]);
        assert_eq!(fallback.actor, "local");
        assert!(!fallback.addressed ^ true);
    }

    #[test]
    fn safe_names_keep_outbox_paths_inside_the_directory() {
        assert_eq!(safe_name("demo-1"), "demo-1");
        assert_eq!(safe_name("../etc/passwd"), "etc_passwd");
        assert_eq!(safe_name(""), "thread");
    }

    fn env_for(tag: &str) -> (std::path::PathBuf, SourceEnv, LocalFileSource) {
        let dir = std::env::temp_dir().join(format!("fh-sa-localfile-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let engine = crate::engine::Engine::open(&dir, crate::config::SuperAgentConfig::default(), 1.0).unwrap();
        let env = SourceEnv::new(
            engine,
            dir.clone(),
            dir.join("home"),
            crate::config::SuperAgentConfig::default(),
        );
        let source = LocalFileSource::new(&env);
        (dir, env, source)
    }

    #[test]
    fn an_oversized_inbox_file_is_moved_aside_without_being_read() {
        let (dir, env, mut source) = env_for("inbox-limit");
        std::fs::create_dir_all(source.inbox_dir()).unwrap();
        // A sparse file: the content is never read, so only the metadata length matters.
        let big = source.inbox_dir().join("huge.json");
        let file = std::fs::File::create(&big).unwrap();
        file.set_len(INBOX_MAX_BYTES + 1).unwrap();
        drop(file);
        let small = source.inbox_dir().join("ok.json");
        std::fs::write(
            &small,
            r#"{"actor":"youngwa","addressed":true,"thread":"t","body":"hi"}"#,
        )
        .unwrap();
        let mut ctx = SourceCtx::new(&env, "localfile", 10.0);
        let error = source.poll(&mut ctx).expect_err("an oversized file is reported");
        assert!(error.message.contains("huge.json"), "{}", error.message);
        assert!(error.message.contains("inbox limit"), "{}", error.message);
        assert!(!big.exists());
        assert!(source.processed_dir().join("huge.json.invalid").is_file());
        // The valid file in the same poll still became a Trigger.
        assert_eq!(ctx.received, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_outbox_rotates_once_it_reaches_the_cap() {
        let (dir, env, mut source) = env_for("outbox-rotate");
        let cx = SendCtx { env: &env, now: 10.0 };
        assert_eq!(source.send(&cx, "localfile:t", "first"), SendOutcome::Sent);
        let path = source.outbox_dir().join("t.md");
        // Pretend the file has been appended to for a long time.
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(OUTBOX_MAX_BYTES + 1).unwrap();
        drop(file);
        assert_eq!(source.send(&cx, "localfile:t", "second"), SendOutcome::Sent);
        let rotated = source.outbox_dir().join("t.md.1");
        assert!(rotated.is_file(), "the previous outbox must be rotated aside");
        assert_eq!(std::fs::metadata(&rotated).unwrap().len(), OUTBOX_MAX_BYTES + 1);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("second") && !text.contains("first"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thread_context_reads_only_the_outbox_tail() {
        let (dir, _env, source) = env_for("outbox-tail");
        std::fs::create_dir_all(source.outbox_dir()).unwrap();
        let path = source.outbox_dir().join("t.md");
        let mut text = String::from("HEAD-MARKER\n");
        text.push_str(&"x".repeat((OUTBOX_TAIL_BYTES as usize) * 2));
        text.push_str("\nTAIL-MARKER");
        std::fs::write(&path, text).unwrap();
        let thread = ThreadRow {
            key: "localfile:t".into(),
            source_id: "localfile".into(),
            kind: "request".into(),
            repo: String::new(),
            number: String::new(),
            title: String::new(),
            url: String::new(),
            meta: json!({}),
            created_at: 1.0,
            updated_at: 1.0,
            last_at: 1.0,
        };
        let context = source.thread_context(&thread).expect("outbox readable");
        assert!(context.contains("TAIL-MARKER"), "{context}");
        assert!(!context.contains("HEAD-MARKER"), "only the tail is read: {context}");
        assert!(context.len() <= 4800, "{}", context.len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
