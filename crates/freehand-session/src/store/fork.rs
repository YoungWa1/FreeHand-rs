//! Forking a session: the transcript, journal, messages, images and snapshots copied into a new folder.

use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// Forking

/// `session.fork`: a new session in `src`'s folder holding its conversation.
///
/// What moves: the transcript, the journal it is shown from, the message records, the images and the file snapshots.
/// What does not: `src` itself, and the files in the folder — both sessions work on them. The copy is titled
/// "… (branch)", so the two are told apart in `/resume`.
pub fn fork(src: &Path) -> io::Result<Session> {
    fork_with(src, None, None)
}

/// [`fork`] with the transcript items and message records the caller already holds (`/fork` passes the live ones,
/// `session.fork,579-584`).
pub fn fork_with(src: &Path, items: Option<Vec<Value>>, messages: Option<Value>) -> io::Result<Session> {
    let source = load(src)?;
    let root = src
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the session has no parent folder"))?
        .to_path_buf();
    let created = create_at(
        &root,
        CreateOptions {
            cwd: PathBuf::from(&source.meta.cwd),
            project: source.meta.project.as_ref().map(PathBuf::from),
            interactive: source.meta.interactive,
            created: LocalTime::now(),
            suffix: random_suffix(),
            worktree: None,
            title: String::new(),
            preview: String::new(),
        },
    )?;
    let new = created.dir.clone();

    // A failed fork removes the half-built session again (X A10): no orphan directory that list() would show.
    let filled: io::Result<()> = (|| -> io::Result<()> {
        // `session.new_config`: the settings, the prompt, the snapshots file, the two directories and the journal.
        for name in ["config.json", "prompt.md", "snapshots.json"] {
            let from = src.join(name);
            if from.is_file() {
                fs::copy(&from, new.join(name))?;
            }
        }
        for name in ["images", freehand_core::imagefiles::DIRECTORY, "snapshots.git"] {
            let from = src.join(name);
            if from.is_dir() {
                copy_dir(&from, &new.join(name))?;
            }
        }
        fs::create_dir_all(paths::log_dir(&new))?;
        copy_journal(src, &new)?;

        // The source's `.state/meta.json` carries the counters; the copy starts idle (`session.new_config`).
        let mut meta = read_value(&paths::meta_json(src)).unwrap_or_else(|| Value::Object(Map::new()));
        if let Some(map) = meta.as_object_mut() {
            map.insert("status".to_string(), Value::String("idle".to_string()));
            map.insert("finish_summary".to_string(), Value::Null);
        }

        // `messages.json` first, then `meta.json`, both through `_atomic_write_json` (`session._atomic_write_json`): a crash
        // between them leaves the two files describing one session, never a half-written one.
        let messages = match messages {
            Some(value) => value,
            None => read_value(&paths::messages_json(src)).unwrap_or_else(|| Value::Array(Vec::new())),
        };
        atomic_write_json(&paths::messages_json(&new), &messages)?;
        fs::create_dir_all(paths::state_dir(&new))?;
        atomic_write_json(&paths::meta_json(&new), &meta)?;

        // The transcript with its hash and last-good copy is what `Agent(new)` writes (`session._transcript_items`). The items
        // go through `_transcript_items`, so a fork of a session whose transcript was edited into a bare list works.
        let items = match items {
            Some(items) => items,
            None => transcript_items(src),
        };
        let mut store = crate::transcript::TranscriptStore {
            items,
            ..crate::transcript::TranscriptStore::default()
        };
        crate::transcript::save_transcript(&mut store, &new, &mut meta, true)?;
        // Upstream forks through a fresh Agent (meta t0 = now), so a source without t0 starts elapsed at ~0 (F30).
        let t0 = meta.get("t0").and_then(Value::as_f64).unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs_f64())
                .unwrap_or(0.0)
        });
        crate::transcript::save_meta(&new, &mut meta, t0)?;

        // `session.info`: `src.get("title") or "Untitled"`, where `info()`'s title already fell back to the
        // person's first words (`session.info`). Without that fallback an unnamed session forks as "Untitled (branch)"
        // where Python names it "<first line> (branch)". A body `info()` refused outright gets no transcript fallback
        // either, because upstream's `info()` returns before that line.
        let body_is_object = read_value(&paths::session_json(src))
            .map(|value| value.is_object())
            .unwrap_or(false);
        let source_title = if !source.meta.title.is_empty() {
            source.meta.title.clone()
        } else if body_is_object {
            first_user_text(src)
        } else {
            String::new()
        };
        let title = if source_title.is_empty() {
            "Untitled".to_string()
        } else {
            source_title
        };
        // A branch of a branch keeps a single marker (`session.fork`).
        let title = if title.ends_with("(branch)") {
            title
        } else {
            format!("{title} (branch)")
        };
        set_title(&new, &title)?;
        Ok(())
    })();
    if let Err(error) = filled {
        let _ = fs::remove_dir_all(&new);
        return Err(error);
    }
    load(&new)
}

/// `shutil.copytree` for the two small trees a fork carries (no symlinks in either).
fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = fs::symlink_metadata(entry.path())?.file_type();
        if kind.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("refusing to copy symlink {}", entry.path().display()),
            ));
        }
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}
