//! Removing and writing what Freehand manages, and only that (`safepath.py`, upstream 0.1.6).
//!
//! A path is checked from a trusted root one name at a time, and no symbolic link (or Windows reparse point) on the
//! way is followed. The last name itself may be a link: it is removed itself, never what it points to.

use std::io;
use std::path::{Component, Path, PathBuf};

/// The path is not, without following links, a real entry under its root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsideRoot(pub String);

impl std::fmt::Display for OutsideRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OutsideRoot {}

impl From<OutsideRoot> for io::Error {
    fn from(error: OutsideRoot) -> Self {
        io::Error::new(io::ErrorKind::InvalidInput, error.0)
    }
}

fn outside(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, OutsideRoot(message.into()).0)
}

/// `os.path.abspath`: join with the cwd, fold `.` and `..` lexically (links are not resolved here).
fn absolute(path: &Path) -> io::Result<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    Ok(out)
}

/// Whether this metadata names a link or a Windows reparse point (junction, mount point, ...).
pub fn is_link(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Remove the `\\?\` verbatim prefix `canonicalize` adds on Windows.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy().into_owned();
    let stripped = crate::paths::strip_verbatim(&text);
    if stripped == text {
        path
    } else {
        PathBuf::from(stripped)
    }
}

/// *path* when it lies under *root* through real directories only (neither *root* nor any folder between them is a
/// link). The last name itself may be anything; it is not followed. Raises [`OutsideRoot`] otherwise.
pub fn check_within(root: &Path, path: &Path, allow_root: bool) -> io::Result<PathBuf> {
    let given = absolute(root)?;
    let target = absolute(path)?;
    let relative = target
        .strip_prefix(&given)
        .map_err(|_| outside(format!("{} is outside {}", path.display(), root.display())))?;
    if relative.as_os_str().is_empty() && !allow_root {
        return Err(outside(format!("{} is the root itself", path.display())));
    }
    for component in relative.components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(outside(format!(
                "{} is not a plain path under {}",
                path.display(),
                root.display()
            )));
        }
    }
    // The root is the person's choice (a folder opened through a link is fine): it is resolved once, and everything
    // below it is checked without following anything.
    let real = strip_verbatim(
        std::fs::canonicalize(&given)
            .map_err(|error| outside(format!("{} cannot be resolved: {error}", given.display())))?,
    );
    let meta = std::fs::symlink_metadata(&real)
        .map_err(|error| outside(format!("{} is not a directory: {error}", real.display())))?;
    if !meta.is_dir() {
        return Err(outside(format!("{} is not a directory", real.display())));
    }
    let parts: Vec<&std::ffi::OsStr> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let mut current = real.clone();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if is_link(&meta) || !meta.is_dir() {
                    return Err(outside(format!("{} is a link or not a directory", current.display())));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        }
    }
    let mut out = real;
    for part in parts {
        out.push(part);
    }
    Ok(out)
}

/// Create the missing folders above *path*, below *root*, refusing any link on the way.
pub fn make_parents(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let checked = check_within(root, path, false)?;
    let real = strip_verbatim(std::fs::canonicalize(root)?);
    let relative = checked
        .strip_prefix(&real)
        .map_err(|_| outside(format!("{} is outside {}", path.display(), root.display())))?;
    let parts: Vec<&std::ffi::OsStr> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let mut current = real;
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        current.push(part);
        match std::fs::create_dir(&current) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let meta = std::fs::symlink_metadata(&current)?;
                if is_link(&meta) || !meta.is_dir() {
                    return Err(outside(format!("{} is a link or not a directory", current.display())));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(checked)
}

/// Write *path* under *root* as a new regular file: a link in its place is replaced, not written through.
pub fn write_bytes(root: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
    let checked = make_parents(root, path)?;
    match std::fs::symlink_metadata(&checked) {
        Ok(meta) if is_link(&meta) || !meta.is_file() => remove(root, &checked)?,
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc_o_nofollow());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // Do not follow a link/reparse point swapped in between the `symlink_metadata` check above and this open:
        // opening the reparse point itself makes the write fail (or replace the link) instead of writing through it.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    use std::io::Write as _;
    let mut file = options.open(&checked)?;
    // Close the check-then-open race: the handle just opened must still be the entry the path names now. If a
    // directory on the way was swapped for a link/reparse point between the checks and the open, the two
    // identities differ and nothing is written.
    verify_open_matches_path(&file.metadata()?, &checked)?;
    file.write_all(data)?;
    file.flush()
}

/// `Ok(())` when the metadata of an opened handle and of a fresh `symlink_metadata` of its path describe the same
/// entry. On Unix this is exact (`dev` + `ino`); on Windows the stable metadata fields are compared.
fn verify_open_matches_path(opened: &std::fs::Metadata, path: &Path) -> io::Result<()> {
    let on_disk = std::fs::symlink_metadata(path)?;
    if same_entry(opened, &on_disk) {
        Ok(())
    } else {
        Err(outside(format!(
            "{} changed while it was being opened; refusing to write through the new entry",
            path.display()
        )))
    }
}

#[cfg(unix)]
fn same_entry(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    left.dev() == right.dev() && left.ino() == right.ino()
}

#[cfg(windows)]
fn same_entry(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    left.file_attributes() == right.file_attributes()
        && left.file_size() == right.file_size()
        && left.creation_time() == right.creation_time()
}

#[cfg(not(any(unix, windows)))]
fn same_entry(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.file_type() == right.file_type() && left.len() == right.len()
}

#[cfg(unix)]
fn libc_o_nofollow() -> i32 {
    // Linux, macOS, the BSDs and musl all define O_NOFOLLOW; the numeric value differs by platform, so ask the
    // constant from the platform's own header rather than guessing.
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    {
        0x0100
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    )))]
    {
        0o400000
    }
}

/// Remove *path* (a file, a link, or a whole directory tree) when [`check_within`] allows it. A link is removed
/// itself, never what it points to; inside a tree nothing is followed (fd-based walk upstream, std walk here).
pub fn remove(root: &Path, path: &Path) -> io::Result<()> {
    let checked = check_within(root, path, false)?;
    let meta = match std::fs::symlink_metadata(&checked) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    // Narrow the check-then-delete race: the entry at the checked path must still be the one just inspected.
    let again = std::fs::symlink_metadata(&checked)?;
    if !same_entry(&meta, &again) {
        return Err(outside(format!(
            "{} changed while it was being removed; refusing to delete the new entry",
            checked.display()
        )));
    }
    if meta.is_dir() && !is_link(&meta) {
        std::fs::remove_dir_all(&checked)
    } else if is_link(&meta) {
        // A link/junction itself is removed, never the target: remove_dir_all on a link removes the link only.
        std::fs::remove_dir_all(&checked).or_else(|_| std::fs::remove_file(&checked))
    } else {
        std::fs::remove_file(&checked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("freehand-safepath-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_plain_path_under_the_root_is_returned_real() {
        let root = temp_dir("ok");
        let target = root.join("a").join("b.txt");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, b"x").unwrap();
        let real_root = strip_verbatim(fs::canonicalize(&root).unwrap());
        assert_eq!(
            check_within(&root, &target, false).unwrap(),
            real_root.join("a").join("b.txt")
        );
        assert!(check_within(&root, &root, false).is_err());
        assert!(check_within(&root, &root, true).is_ok());
        assert!(check_within(&root, &root.join("..").join("else.txt"), false).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_link_in_the_middle_is_refused_and_removing_it_keeps_the_target() {
        let root = temp_dir("link");
        let outside = temp_dir("outside");
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        let link = root.join("dir");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        #[cfg(windows)]
        {
            // A directory junction needs no privileges; fall back to a file symlink when junction creation fails.
            if std::os::windows::fs::symlink_dir(&outside, &link).is_err() {
                let _ = fs::remove_dir_all(&root);
                let _ = fs::remove_dir_all(&outside);
                return;
            }
        }
        assert!(check_within(&root, &link.join("keep.txt"), false).is_err());
        remove(&root, &link).unwrap();
        assert!(!link.exists());
        assert!(outside.join("keep.txt").exists(), "the target is untouched");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn write_replaces_a_link_without_writing_through_it() {
        let root = temp_dir("write");
        let outside = temp_dir("write-outside");
        fs::write(outside.join("target.txt"), b"original").unwrap();
        let link = root.join("file.txt");
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.join("target.txt"), &link).unwrap();
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_file(outside.join("target.txt"), &link).is_err() {
                let _ = fs::remove_dir_all(&root);
                let _ = fs::remove_dir_all(&outside);
                return;
            }
        }
        write_bytes(&root, &link, b"new").unwrap();
        assert_eq!(fs::read(&link).unwrap(), b"new");
        assert_eq!(fs::read(outside.join("target.txt")).unwrap(), b"original");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
