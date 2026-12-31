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
///
/// Unix walks from the root's directory handle with `openat`/`mkdirat` component by component, so a directory
/// swapped for a link after the lexical check is never re-resolved by name (no check-then-use window).
pub fn write_bytes(root: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        unix_fd::write_bytes(root, path, data)
    }
    #[cfg(windows)]
    {
        win_fd::write_bytes(root, path, data)
    }
    #[cfg(not(any(unix, windows)))]
    {
        write_bytes_path(root, path, data)
    }
}

#[cfg(not(any(unix, windows)))]
fn write_bytes_path(root: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
    let checked = make_parents(root, path)?;
    match std::fs::symlink_metadata(&checked) {
        Ok(meta) if is_link(&meta) || !meta.is_file() => remove(root, &checked)?,
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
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
/// entry. Only the fallback platforms without a handle-relative API reach this.
#[cfg(not(any(unix, windows)))]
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

#[cfg(not(any(unix, windows)))]
fn same_entry(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.file_type() == right.file_type() && left.len() == right.len()
}

/// Remove *path* (a file, a link, or a whole directory tree) when [`check_within`] allows it. A link is removed
/// itself, never what it points to; inside a tree nothing is followed (fd-based walk upstream, std walk here).
///
/// Unix deletes relative to the parent's directory handle (`unlinkat` / `fstatat`), so the entry inspected is the
/// entry removed.
pub fn remove(root: &Path, path: &Path) -> io::Result<()> {
    // Idempotent: a root that does not exist has nothing to remove, the same as a path that does not exist.
    match std::fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        _ => {}
    }
    #[cfg(unix)]
    {
        unix_fd::remove(root, path)
    }
    #[cfg(windows)]
    {
        win_fd::remove(root, path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        remove_path(root, path)
    }
}

#[cfg(not(any(unix, windows)))]
fn remove_path(root: &Path, path: &Path) -> io::Result<()> {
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

/// NT handle-relative walk for Windows: the counterpart of the Unix `openat` path. Every component below the root
/// and the final entry are opened with `NtCreateFile` relative to their parent's directory handle (`RootDirectory`);
/// reparse points are opened as themselves (`FILE_OPEN_REPARSE_POINT`) and only ever deleted, never followed; deletion
/// uses the handle's delete disposition. No name below the root is resolved by path a second time.
#[cfg(windows)]
mod win_fd {
    use super::{check_within, outside, strip_verbatim};
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::path::{Component, Path};
    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::{
        NtCreateFile, FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
        FILE_SYNCHRONOUS_IO_NONALERT,
    };
    use windows_sys::Win32::Foundation::{
        RtlNtStatusToDosError, GENERIC_WRITE, HANDLE, NTSTATUS, OBJ_CASE_INSENSITIVE, STATUS_OBJECT_NAME_COLLISION,
        STATUS_OBJECT_NAME_NOT_FOUND, STATUS_OBJECT_PATH_NOT_FOUND, UNICODE_STRING,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, FileDispositionInfo, GetFileInformationByHandle, GetFinalPathNameByHandleW,
        SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FILE_DISPOSITION_INFO,
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
        SYNCHRONIZE,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    /// Access and sharing for opening a directory handle (list/read attributes; no deletion/rename by others).
    /// `FILE_SHARE_DELETE` is deliberately absent: while this handle is open no other open can rename, delete or
    /// replace the directory object, so `GetFinalPathNameByHandleW` keeps naming the same directory. Deleting the
    /// entries *inside* the directory is unaffected — that acts on the child's own handle, not on this one.
    const DIR_ACCESS: u32 = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    const DIR_SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
    const DIR_OPTIONS: u32 = FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT;

    fn raw(handle: &OwnedHandle) -> HANDLE {
        handle.as_raw_handle() as HANDLE
    }

    fn nt_error(status: NTSTATUS) -> io::Error {
        if status == STATUS_OBJECT_NAME_NOT_FOUND || status == STATUS_OBJECT_PATH_NOT_FOUND {
            return io::Error::new(io::ErrorKind::NotFound, format!("NTSTATUS 0x{:08X}", status as u32));
        }
        if status == STATUS_OBJECT_NAME_COLLISION {
            return io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("NTSTATUS 0x{:08X}", status as u32),
            );
        }
        // SAFETY: the call only maps a status code to a Win32 error code and touches no pointers.
        let code = unsafe { RtlNtStatusToDosError(status) };
        io::Error::from_raw_os_error(code as i32)
    }

    /// Open `name` relative to the directory handle `parent` (`RootDirectory`), with the NT create disposition and
    /// options given. A reparse point is opened itself, never followed.
    fn nt_open(
        parent: HANDLE,
        name: &OsStr,
        access: u32,
        disposition: u32,
        options: u32,
        share: u32,
    ) -> io::Result<OwnedHandle> {
        let wide: Vec<u16> = name.encode_wide().collect();
        if wide.is_empty() || wide.contains(&0) || wide.len() > u16::MAX as usize / 2 {
            return Err(outside("empty or invalid path component"));
        }
        let unicode = UNICODE_STRING {
            Length: (wide.len() * 2) as u16,
            MaximumLength: (wide.len() * 2) as u16,
            Buffer: wide.as_ptr() as *mut u16,
        };
        let attributes = OBJECT_ATTRIBUTES {
            Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent,
            ObjectName: &unicode,
            Attributes: OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: std::ptr::null(),
            SecurityQualityOfService: std::ptr::null(),
        };
        let mut iosb = IO_STATUS_BLOCK::default();
        let mut handle: HANDLE = std::ptr::null_mut();
        // SAFETY: `unicode`/`attributes` and their buffers are valid for the duration of the call, `iosb` and
        // `handle` are valid out-parameters, and no EA buffer is supplied.
        let status = unsafe {
            NtCreateFile(
                &mut handle,
                access,
                &attributes,
                &mut iosb,
                std::ptr::null(),
                0,
                share,
                disposition,
                options,
                std::ptr::null(),
                0,
            )
        };
        if status < 0 {
            return Err(nt_error(status));
        }
        // SAFETY: the call succeeded and returned a new handle owned by us.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) })
    }

    fn attributes_of(handle: &OwnedHandle) -> io::Result<u32> {
        // SAFETY: `BY_HANDLE_FILE_INFORMATION` is a plain-old-data struct of integers; all-zero is valid.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `handle` is a valid open handle and `info` is a valid out-parameter for the call.
        let ok = unsafe { GetFileInformationByHandle(raw(handle), &mut info) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.dwFileAttributes)
    }

    fn open_root(root: &Path) -> io::Result<OwnedHandle> {
        let real = strip_verbatim(std::fs::canonicalize(root)?);
        let text = real.to_string_lossy();
        let bare = text.strip_prefix("\\\\?\\").unwrap_or(&text);
        let nt_path = format!("\\??\\{bare}");
        let handle = nt_open(
            std::ptr::null_mut(),
            OsStr::new(&nt_path),
            DIR_ACCESS,
            FILE_OPEN,
            DIR_OPTIONS,
            DIR_SHARE,
        )?;
        let attributes = attributes_of(&handle)?;
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(outside(format!("{} is not a real directory", real.display())));
        }
        Ok(handle)
    }

    fn open_dir_at(parent: &OwnedHandle, name: &OsStr) -> io::Result<OwnedHandle> {
        let handle = nt_open(raw(parent), name, DIR_ACCESS, FILE_OPEN, DIR_OPTIONS, DIR_SHARE)?;
        let attributes = attributes_of(&handle)?;
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(outside(format!(
                "{} is a link or not a directory",
                name.to_string_lossy()
            )));
        }
        Ok(handle)
    }

    fn create_dir_at(parent: &OwnedHandle, name: &OsStr) -> io::Result<()> {
        match nt_open(raw(parent), name, DIR_ACCESS, FILE_CREATE, DIR_OPTIONS, DIR_SHARE) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => open_dir_at(parent, name).map(|_| ()),
            Err(error) => Err(error),
        }
    }

    /// The final component plus its parent's directory handle, walked from the root's handle. With `create`, a
    /// missing parent is created relative to its parent handle and opened again.
    fn parent_of(root: &Path, path: &Path, create: bool) -> io::Result<(OwnedHandle, std::ffi::OsString)> {
        let checked = check_within(root, path, false)?;
        let real_root = strip_verbatim(std::fs::canonicalize(root)?);
        let relative = checked
            .strip_prefix(&real_root)
            .map_err(|_| outside(format!("{} is outside {}", path.display(), root.display())))?;
        let parts: Vec<std::ffi::OsString> = relative
            .components()
            .map(|part| match part {
                Component::Normal(name) => Ok(name.to_os_string()),
                _ => Err(outside(format!("{} is not a plain path", path.display()))),
            })
            .collect::<io::Result<Vec<_>>>()?;
        let Some((last, parents)) = parts.split_last() else {
            return Err(outside(format!("{} is the root itself", path.display())));
        };
        let mut dir = open_root(root)?;
        for part in parents {
            dir = match open_dir_at(&dir, part) {
                Ok(next) => next,
                Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                    create_dir_at(&dir, part)?;
                    open_dir_at(&dir, part)?
                }
                Err(error) => return Err(error),
            };
        }
        Ok((dir, last.clone()))
    }

    /// Clear the read-only attribute of a non-directory so the delete disposition below is accepted. A directory's
    /// read-only bit does not prevent deletion on NTFS and carries custom meaning, so it is left alone.
    fn clear_readonly(handle: &OwnedHandle, attributes: u32) -> io::Result<()> {
        if attributes & FILE_ATTRIBUTE_READONLY == 0 || attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            return Ok(());
        }
        // Time fields 0 mean "keep the current value" for `FileBasicInfo`; the attributes must carry the full new
        // value (not a delta), so only the read-only bit is dropped from the attributes just read.
        let info = FILE_BASIC_INFO {
            CreationTime: 0,
            LastAccessTime: 0,
            LastWriteTime: 0,
            ChangeTime: 0,
            FileAttributes: attributes & !FILE_ATTRIBUTE_READONLY,
        };
        // SAFETY: `handle` is a valid handle opened with FILE_WRITE_ATTRIBUTES access; `info` is a valid input
        // buffer of the stated size and outlives the call.
        let ok = unsafe {
            SetFileInformationByHandle(
                raw(handle),
                FileBasicInfo,
                &info as *const FILE_BASIC_INFO as *const core::ffi::c_void,
                std::mem::size_of::<FILE_BASIC_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn delete_handle(handle: &OwnedHandle, attributes: u32) -> io::Result<()> {
        clear_readonly(handle, attributes)?;
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: `handle` is a valid handle opened with DELETE access; `info` is a valid input buffer of the
        // stated size and outlives the call.
        let ok = unsafe {
            SetFileInformationByHandle(
                raw(handle),
                FileDispositionInfo,
                &info as *const FILE_DISPOSITION_INFO as *const core::ffi::c_void,
                std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn path_of(handle: &OwnedHandle) -> io::Result<std::path::PathBuf> {
        // SAFETY: a null buffer with length 0 asks for the required length only.
        let needed = unsafe { GetFinalPathNameByHandleW(raw(handle), std::ptr::null_mut(), 0, 0) };
        if needed == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u16; needed as usize + 1];
        // SAFETY: `buffer` has room for `needed` units plus a terminating NUL; the handle is valid.
        let written = unsafe { GetFinalPathNameByHandleW(raw(handle), buffer.as_mut_ptr(), buffer.len() as u32, 0) };
        if written == 0 || written as usize >= buffer.len() {
            return Err(io::Error::last_os_error());
        }
        Ok(std::path::PathBuf::from(String::from_utf16_lossy(
            &buffer[..written as usize],
        )))
    }

    /// Child names of the directory the handle names. The handle is opened without `FILE_SHARE_DELETE` (see
    /// [`DIR_SHARE`]), so while it is held nobody can rename, delete or replace this directory object: the path from
    /// `GetFinalPathNameByHandleW` still names the same directory, and each child is then acted on relative to the
    /// handle itself.
    fn child_names(handle: &OwnedHandle) -> io::Result<Vec<std::ffi::OsString>> {
        let directory = path_of(handle)?;
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&directory)? {
            names.push(entry?.file_name());
        }
        Ok(names)
    }

    fn remove_at(parent: &OwnedHandle, name: &OsStr) -> io::Result<()> {
        let access = DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE;
        let handle = match nt_open(
            raw(parent),
            name,
            access,
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            DIR_SHARE,
        ) {
            Ok(handle) => handle,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let attributes = attributes_of(&handle)?;
        if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            for child in child_names(&handle)? {
                remove_at(&handle, &child)?;
            }
        }
        delete_handle(&handle, attributes)
    }

    pub(super) fn write_bytes(root: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
        let (dir, name) = parent_of(root, path, true)?;
        // Whatever already sits at the final name — a link, a directory tree, a file — is removed under the parent
        // handle first. A link is opened as itself (OPEN_REPARSE_POINT) and deleted, so its target is never touched.
        let existing = nt_open(
            raw(&dir),
            &name,
            DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE,
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            DIR_SHARE,
        );
        match existing {
            Ok(handle) => {
                let attributes = attributes_of(&handle)?;
                if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                    for child in child_names(&handle)? {
                        remove_at(&handle, &child)?;
                    }
                }
                delete_handle(&handle, attributes)?;
                drop(handle);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let handle = nt_open(
            raw(&dir),
            &name,
            GENERIC_WRITE | SYNCHRONIZE,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            0,
        )?;
        use std::io::Write as _;
        let mut file = std::fs::File::from(handle);
        file.write_all(data)?;
        file.flush()
    }

    pub(super) fn remove(root: &Path, path: &Path) -> io::Result<()> {
        match parent_of(root, path, false) {
            Ok((dir, name)) => remove_at(&dir, &name),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// Directory-handle walk for Unix: every component below the root is opened relative to its parent handle with
/// `O_NOFOLLOW | O_DIRECTORY`, the final entry is written or removed relative to that handle (`openat`, `unlinkat`,
/// `fstatat`, `mkdirat`). Nothing below the root is ever resolved by path name a second time.
#[cfg(unix)]
mod unix_fd {
    use super::{check_within, outside, strip_verbatim};
    use std::ffi::{CStr, CString, OsStr, OsString};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Component, Path};

    fn c_name(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| outside("path contains a NUL byte"))
    }

    fn open_root(root: &Path) -> io::Result<OwnedFd> {
        let real = strip_verbatim(std::fs::canonicalize(root)?);
        let file = File::open(&real)?;
        if !file.metadata()?.is_dir() {
            return Err(outside(format!("{} is not a directory", real.display())));
        }
        Ok(OwnedFd::from(file))
    }

    fn open_dir_at(parent: RawFd, name: &OsStr) -> io::Result<OwnedFd> {
        let c = c_name(name)?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `parent` is a valid directory fd, `c` is a NUL-terminated component, and nothing else is touched.
        let fd = unsafe { libc::openat(parent, c.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by openat and is owned by this function.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn create_dir_at(parent: RawFd, name: &OsStr) -> io::Result<()> {
        let c = c_name(name)?;
        // SAFETY: `parent` is a valid directory fd and `c` is a NUL-terminated component.
        let rc = unsafe { libc::mkdirat(parent, c.as_ptr(), 0o700 as libc::mode_t) };
        if rc == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::AlreadyExists {
            // An existing entry must be a real directory: `O_NOFOLLOW | O_DIRECTORY` decides that, not a stat.
            open_dir_at(parent, name).map(|_| ())
        } else {
            Err(error)
        }
    }

    /// The final component plus its parent's directory handle, resolved component by component from the root's
    /// handle. With `create`, a missing parent directory is created relative to its parent handle (`mkdirat`) and
    /// opened again; without it a missing parent is `NotFound` for the caller to ignore.
    fn parent_of(root: &Path, path: &Path, create: bool) -> io::Result<(OwnedFd, OsString)> {
        let checked = check_within(root, path, false)?;
        let real_root = strip_verbatim(std::fs::canonicalize(root)?);
        let relative = checked
            .strip_prefix(&real_root)
            .map_err(|_| outside(format!("{} is outside {}", path.display(), root.display())))?;
        let parts: Vec<OsString> = relative
            .components()
            .map(|part| match part {
                Component::Normal(name) => Ok(name.to_os_string()),
                _ => Err(outside(format!("{} is not a plain path", path.display()))),
            })
            .collect::<io::Result<Vec<_>>>()?;
        let Some((last, parents)) = parts.split_last() else {
            return Err(outside(format!("{} is the root itself", path.display())));
        };
        let mut dir = open_root(root)?;
        for part in parents {
            dir = match open_dir_at(dir.as_raw_fd(), part) {
                Ok(next) => next,
                Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                    create_dir_at(dir.as_raw_fd(), part)?;
                    open_dir_at(dir.as_raw_fd(), part)?
                }
                Err(error) => return Err(error),
            };
        }
        Ok((dir, last.clone()))
    }

    fn lstat_at(dir: RawFd, name: &OsStr) -> io::Result<Option<libc::stat>> {
        let c = c_name(name)?;
        // SAFETY: `libc::stat` is plain-old-data; all-zero is a valid value to be filled by fstatat.
        let mut status: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `dir` is a valid directory fd, `c` a NUL-terminated name, and `status` a valid out-parameter.
        let rc = unsafe { libc::fstatat(dir, c.as_ptr(), &mut status, libc::AT_SYMLINK_NOFOLLOW) };
        if rc == 0 {
            return Ok(Some(status));
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(error)
        }
    }

    /// Names in a directory, read through the handle itself (`dup` + `fdopendir`) so the listing cannot be
    /// redirected by swapping the path.
    fn dir_names(fd: RawFd) -> io::Result<Vec<OsString>> {
        // SAFETY: `fd` is a valid open descriptor owned by the caller.
        let duplicate = unsafe { libc::dup(fd) };
        if duplicate < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `duplicate` is a fresh descriptor owned here; fdopendir takes ownership on success.
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: `fdopendir` failed, so `duplicate` is still ours to close.
            unsafe { libc::close(duplicate) };
            return Err(error);
        }
        let mut names = Vec::new();
        loop {
            // SAFETY: `stream` is a valid, open DIR handle owned by this function.
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                break;
            }
            // SAFETY: `entry` is a non-null dirent for this iteration and `d_name` is NUL-terminated.
            let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            names.push(OsStr::from_bytes(bytes).to_os_string());
        }
        // SAFETY: `stream` is the open DIR handle created above and is not used again.
        unsafe { libc::closedir(stream) };
        Ok(names)
    }

    /// Remove one entry of `dir` relative to its handle. A link (including a link to a directory) is unlinked
    /// itself; a real directory tree is emptied through handles first, never through a re-resolved path.
    fn remove_at(dir: RawFd, name: &OsStr) -> io::Result<()> {
        let Some(status) = lstat_at(dir, name)? else {
            return Ok(());
        };
        let c = c_name(name)?;
        if status.st_mode & libc::S_IFMT == libc::S_IFDIR {
            let sub = open_dir_at(dir, name)?;
            for child in dir_names(sub.as_raw_fd())? {
                remove_at(sub.as_raw_fd(), &child)?;
            }
            drop(sub);
            // SAFETY: `dir` is a valid directory fd and `c` a NUL-terminated entry name.
            if unsafe { libc::unlinkat(dir, c.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        } else {
            // SAFETY: `dir` is a valid directory fd and `c` a NUL-terminated entry name.
            if unsafe { libc::unlinkat(dir, c.as_ptr(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    /// Whether an open descriptor is a regular file with a single link (a hard link inside the root can point at a
    /// sensitive file outside it; writing through it would modify the outside file).
    fn is_plain_file(fd: RawFd) -> io::Result<bool> {
        // SAFETY: `libc::stat` is plain-old-data; all-zero is a valid value to be filled by fstat.
        let mut status: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is a valid open descriptor and `status` a valid out-parameter.
        if unsafe { libc::fstat(fd, &mut status) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(is_plain_entry(&status))
    }

    fn is_plain_entry(status: &libc::stat) -> bool {
        status.st_mode & libc::S_IFMT == libc::S_IFREG && status.st_nlink == 1
    }

    /// Open the final component for writing relative to the parent handle as a new regular file: a link or
    /// directory in its place is replaced (never written through), and a hard link, FIFO, socket or device node is
    /// unlinked and replaced by a fresh file instead of writing through it or blocking on it. Only an existing
    /// regular file with a single link is truncated and reused.
    fn open_write_at(dir: RawFd, name: &OsStr) -> io::Result<OwnedFd> {
        let c = c_name(name)?;
        for _ in 0..3 {
            let existing_plain = lstat_at(dir, name)?.is_some_and(|status| is_plain_entry(&status));
            if existing_plain {
                // No O_TRUNC yet: the descriptor must be checked by handle before anything is truncated.
                let flags = libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
                // SAFETY: `dir` is a valid directory fd and `c` a NUL-terminated component.
                let fd = unsafe { libc::openat(dir, c.as_ptr(), flags) };
                if fd >= 0 {
                    match is_plain_file(fd) {
                        Ok(true) => {
                            // SAFETY: `fd` is the open descriptor just returned by openat.
                            if unsafe { libc::ftruncate(fd, 0) } != 0 {
                                let error = io::Error::last_os_error();
                                // SAFETY: `fd` is owned here and not used again on the error path.
                                unsafe { libc::close(fd) };
                                return Err(error);
                            }
                            // SAFETY: `fd` was returned by openat and ownership moves into `OwnedFd`.
                            return Ok(unsafe { OwnedFd::from_raw_fd(fd) });
                        }
                        Ok(false) => {
                            // Replaced between lstat and open (e.g. by a link/hard link/FIFO): drop and replace.
                            // SAFETY: `fd` is owned here and not used again.
                            unsafe { libc::close(fd) };
                        }
                        Err(error) => {
                            // SAFETY: `fd` is owned here and not used again.
                            unsafe { libc::close(fd) };
                            return Err(error);
                        }
                    }
                } else {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    if !matches!(
                        error.raw_os_error(),
                        Some(libc::ENOENT) | Some(libc::ELOOP) | Some(libc::EISDIR) | Some(libc::ENXIO)
                    ) {
                        return Err(error);
                    }
                }
            }
            // Whatever is there now (a link, directory, FIFO, device, hard link, socket) is removed under the
            // parent handle: a directory tree through handles, anything else unlinked itself.
            remove_at(dir, name)?;
            let flags =
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
            // SAFETY: `dir` is a valid directory fd, `c` a NUL-terminated component, and the mode is the file mode.
            let fd = unsafe { libc::openat(dir, c.as_ptr(), flags, 0o600 as libc::c_uint) };
            if fd >= 0 {
                // SAFETY: `fd` was just returned by openat and is owned by this function.
                return Ok(unsafe { OwnedFd::from_raw_fd(fd) });
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::AlreadyExists {
                // Someone created the entry again between the unlink and the exclusive create: re-check it.
                continue;
            }
            return Err(error);
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the entry kept changing while it was being replaced",
        ))
    }

    pub(super) fn write_bytes(root: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
        let (dir, name) = parent_of(root, path, true)?;
        use std::io::Write as _;
        let mut file = File::from(open_write_at(dir.as_raw_fd(), &name)?);
        file.write_all(data)?;
        file.flush()
    }

    pub(super) fn remove(root: &Path, path: &Path) -> io::Result<()> {
        match parent_of(root, path, false) {
            Ok((dir, name)) => remove_at(dir.as_raw_fd(), &name),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests;
