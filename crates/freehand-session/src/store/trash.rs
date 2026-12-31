//! Moving a session to `trash/` under the Freehand home (`session.trash`), lock held for the whole move.

use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// Trash

/// Move a session to `trash/` under Freehand's home (`session.trash`). Nothing is deleted.
///
/// The lock is the upstream one: `.state/` is made first, `session.lock` is opened (created when no turn has ever
/// run in the session) and held *until the folder has moved*, so a turn starting meanwhile is refused instead of
/// writing into a folder that is being taken away. The old code only probed `busy()` and then moved, which a turn
/// starting in that window could win.
///
/// Windows note: `MoveFileEx` refuses to rename a directory that contains *any* open handle, even one opened with
/// `FILE_SHARE_DELETE`, so the held lock file cannot simply stay in place. The file is renamed out of the tree while
/// it is held (renaming a file is allowed), the tree is moved, and the file is renamed back into the moved folder —
/// the session is locked for the whole move and the trashed copy still holds `session.lock`, as upstream leaves it.
pub fn trash(session: &Path) -> io::Result<PathBuf> {
    trash_under(&paths::home(), session)
}

/// How a held-lock trash refusal is spelled (`session.trash`), verbatim.
fn session_busy() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "the model is working in that session in another Freehand; stop it there first",
    )
}

pub fn trash_under(home: &Path, session: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(paths::state_dir(session))?;
    // The carrier is `.state/session.lock`: kind `LockKind::Session`, order 0 (the outermost slot — no other lock is
    // held here). The probe is deliberately the non-blocking one: upstream refuses to trash a session a turn is
    // running in (`session.trash`) instead of waiting for that turn to end, so `acquire_ordered` — which blocks
    // up to a deadline — must not replace it. `try_acquire_ordered` keeps the same no-wait semantics while putting
    // the `Session` kind on the core debug order stack.
    let guard = match crate::lock::try_acquire_ordered(
        crate::lock::LockKind::Session,
        &paths::session_lock_in(session, home),
    ) {
        Ok(guard) => guard,
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Err(session_busy()),
        Err(err) => return Err(err),
    };
    let name = dir_name(session);
    let mut target = paths::trash_entry_under(home, &name);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    if target.exists() {
        // `f"{d.name}-{int(time.time())}"` — seconds, and no retry on a second collision (`session._move_to_trash`).
        target = target.with_file_name(format!("{}-{}", name, epoch_seconds()));
    }
    // `session._move_to_trash`: the timestamp is written *before* the session becomes visible to gc.
    touch(&paths::trashed_at(session))?;
    move_while_locked(home, session, &target, &guard)?;
    drop(guard);
    Ok(target)
}

/// `Path.touch()`: make an empty file when it is missing, refresh the mtime when it exists, never truncate.
fn touch(path: &Path) -> io::Result<()> {
    let file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    // Python's `touch(exist_ok=True)` updates the time first and only then opens the file; the visible result is the
    // same: content untouched, mtime now.
    let _ = file.set_modified(SystemTime::now());
    Ok(())
}

/// [`move_path`] with the session lock held.
///
/// On POSIX the lock file lives inside the session; an open file does not stop its directory from being renamed.
/// On Windows the lock lives under `<home>/locks/`, outside the session folder, so no park/restore dance is needed
/// and moving the folder never touches the held carrier.
fn move_while_locked(_home: &Path, session: &Path, target: &Path, _guard: &crate::lock::LockGuard) -> io::Result<()> {
    move_path(session, target)
}

fn epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_secs())
        .unwrap_or(0)
}

/// `shutil.move`: rename, and on a cross-device error copy the tree and remove the source.
fn move_path(source: &Path, target: &Path) -> io::Result<()> {
    match fs::rename(source, target) {
        Ok(()) => Ok(()),
        Err(err) if cross_device(&err) => {
            copy_tree(source, target)?;
            fs::remove_dir_all(source)
        }
        Err(err) => Err(err),
    }
}

fn cross_device(err: &io::Error) -> bool {
    // EXDEV on Unix; ERROR_NOT_SAME_DEVICE (17) on Windows.
    matches!(err.raw_os_error(), Some(18) | Some(17))
}

fn copy_tree(source: &Path, target: &Path) -> io::Result<()> {
    let file_type = fs::symlink_metadata(source)?.file_type();
    if file_type.is_dir() {
        fs::create_dir_all(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_tree(&entry.path(), &target.join(entry.file_name()))?;
        }
        Ok(())
    } else if file_type.is_symlink() {
        // Copying the link itself is `shutil.move`'s behaviour (`copytree(symlinks=True)`).
        #[cfg(unix)]
        {
            let link = fs::read_link(source)?;
            std::os::unix::fs::symlink(link, target)
        }
        #[cfg(not(unix))]
        {
            fs::copy(source, target).map(|_| ())
        }
    } else {
        fs::copy(source, target).map(|_| ())
    }
}
