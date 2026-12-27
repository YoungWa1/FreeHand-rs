//! Process identity before `kill_tree` (review R1 / S-3).
//!
//! A pid read back from the database or from `web.json` is only a number: after a host restart, a crash or a
//! plain pid wrap it may belong to an unrelated process (or, on Unix, to another process group, because
//! `kill_tree` signals `-pid`). Every kill therefore re-derives the process identity first and refuses when it
//! no longer matches what was recorded when this daemon started the process.
//!
//! The identity is `(creation marker, image name)`: the creation marker (Windows `FILETIME`, Linux `/proc`
//! `starttime`, macOS `ps -o lstart=`) is stable for the lifetime of a process and can never be replayed by a
//! later process that happens to reuse the pid. No third-party crate is used: Windows goes through four
//! `kernel32` entry points declared here, Unix reads `/proc`, other platforms refuse to kill.

/// Known Worker/daemon image names (lower-cased file name). Used only when an older state directory has a pid
/// but no recorded identity: the name still has to look like a FreeHand binary before anything is killed.
pub const WORKER_IMAGES: &[&str] = &[
    "freehand-rs",
    "freehand-rs.exe",
    "freehand",
    "freehand.exe",
    "freehand-superagent-fakeworker",
    "freehand-superagent-fakeworker.exe",
];

/// What a process looked like when it was started: creation marker plus executable file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    /// Opaque, comparable creation marker (see the module comment for the per-platform source).
    pub created: String,
    /// Executable file name without its directory, lower-cased (`freehand-rs.exe`).
    pub image: String,
}

impl ProcessIdentity {
    /// Rebuild a recorded identity (`pid_started` / `pid_image` columns, `web.json` fields).
    pub fn from_stored(created: Option<&str>, image: Option<&str>) -> Option<ProcessIdentity> {
        let created = created.map(str::trim).filter(|text| !text.is_empty())?;
        let image = image.map(str::trim).unwrap_or_default().to_ascii_lowercase();
        Some(ProcessIdentity {
            created: created.to_string(),
            image,
        })
    }
}

/// Capture the identity of `pid` right after this daemon spawned (or wrote) it. `None` when the process is
/// already gone or cannot be inspected; the caller then records the pid without an identity.
pub fn capture(pid: u32) -> Option<ProcessIdentity> {
    query(pid)
}

/// Whether `pid` is still the process described by `expected`.
///
/// * `Some(expected)`: the process must exist, its image must match and its creation marker must be identical.
/// * `None` (pid persisted by an older build, which recorded no creation marker): always `false`. A pid alone
///   can be reused by any binary, including another `freehand-rs` this daemon did not start (a person's own
///   session), so a row without an identity is treated as stale: the caller cleans up its bookkeeping and
///   leaves the process alone. The daemon will simply start a fresh Worker.
pub fn verify_pid(pid: u32, expected: Option<&ProcessIdentity>) -> bool {
    if pid == 0 {
        return false;
    }
    let Some(expected) = expected else {
        return false;
    };
    let Some(current) = query(pid) else {
        return false;
    };
    !expected.image.is_empty()
        && !current.image.is_empty()
        && current.image.eq_ignore_ascii_case(&expected.image)
        && current.created == expected.created
}

/// Whether an executable file name is one of the binaries this daemon is allowed to kill.
pub fn is_worker_image(image: &str) -> bool {
    let name = image_name(image);
    WORKER_IMAGES.iter().any(|known| *known == name)
}

/// File name of an executable path, lower-cased, both separators understood (Windows paths arrive on Unix in
/// tests and vice versa).
fn image_name(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"');
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    name.to_ascii_lowercase()
}

#[cfg(windows)]
mod sys {
    //! The four `kernel32` entry points the identity check needs (`std` already links `kernel32`).
    use std::ffi::c_void;

    pub type Handle = *mut c_void;

    /// `FILETIME`: 100 ns intervals since 1601-01-01, split into two 32-bit halves.
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct FileTime {
        pub low: u32,
        pub high: u32,
    }

    pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    unsafe extern "system" {
        pub fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        pub fn CloseHandle(handle: Handle) -> i32;
        pub fn GetProcessTimes(
            handle: Handle,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        pub fn QueryFullProcessImageNameW(handle: Handle, flags: u32, buffer: *mut u16, size: *mut u32) -> i32;
    }
}

#[cfg(windows)]
fn query(pid: u32) -> Option<ProcessIdentity> {
    if pid == 0 {
        return None;
    }
    // SAFETY: `OpenProcess` only reads its arguments and returns either an owned handle or null.
    let handle = unsafe { sys::OpenProcess(sys::PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut creation = sys::FileTime::default();
    let mut exit = sys::FileTime::default();
    let mut kernel = sys::FileTime::default();
    let mut user = sys::FileTime::default();
    // SAFETY: the four pointers are valid, writable `FILETIME` values owned by this frame.
    let times_ok = unsafe { sys::GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } != 0;
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    // SAFETY: `buffer` is a writable array of `size` UTF-16 units; the API writes at most `size` units and
    // stores the number written back through `size`.
    let name_ok = unsafe { sys::QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) } != 0;
    // SAFETY: `handle` came from `OpenProcess` and is closed exactly once, on every path below.
    unsafe { sys::CloseHandle(handle) };
    if !times_ok {
        return None;
    }
    let created = ((creation.high as u64) << 32) | creation.low as u64;
    let image = if name_ok {
        image_name(&String::from_utf16_lossy(&buffer[..size as usize]))
    } else {
        String::new()
    };
    Some(ProcessIdentity {
        created: created.to_string(),
        image,
    })
}

#[cfg(target_os = "linux")]
fn query(pid: u32) -> Option<ProcessIdentity> {
    // `/proc/<pid>/stat`: `comm` may contain spaces and parentheses, so everything up to the last `)` is
    // skipped and the remaining fields counted from `state` (field 3 = index 0 after that point).
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let close = stat.rfind(')')?;
    let fields: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    // field 22 `starttime` is index 19 after `state` (field 3).
    let created = fields.get(19)?.to_string();
    let image = std::fs::read_link(format!("/proc/{pid}/exe"))
        .map(|path| image_name(&path.to_string_lossy()))
        .unwrap_or_default();
    Some(ProcessIdentity { created, image })
}

#[cfg(all(unix, not(target_os = "linux")))]
fn query(pid: u32) -> Option<ProcessIdentity> {
    // macOS/BSD have no `/proc`: `ps` reports both the start time and the executable in one line.
    let output = std::process::Command::new("ps")
        .args(["-o", "lstart=,comm=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        return None;
    }
    // `lstart` is five whitespace-separated fields (`Mon Dec 24 12:34:56 2026`), `comm` is the rest.
    let mut parts = text.split_whitespace();
    let created: Vec<&str> = parts.by_ref().take(5).collect();
    if created.len() < 5 {
        return None;
    }
    let image = image_name(parts.collect::<Vec<&str>>().join(" ").as_str());
    Some(ProcessIdentity {
        created: created.join(" "),
        image,
    })
}

#[cfg(not(any(windows, unix)))]
fn query(_pid: u32) -> Option<ProcessIdentity> {
    // No portable way to read a creation marker or an image name: refuse to identify anything, which makes
    // `verify_pid` refuse every persisted pid (a pid we did not just spawn is never killed).
    None
}

/// `pid_started` storage helper: the creation marker alone, for callers that only keep the column value.
pub fn created_marker(identity: Option<&ProcessIdentity>) -> Option<&str> {
    identity.map(|identity| identity.created.as_str())
}

/// The image name alone (see [`created_marker`]).
pub fn image_marker(identity: Option<&ProcessIdentity>) -> Option<&str> {
    identity
        .map(|identity| identity.image.as_str())
        .filter(|image| !image.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_running_process_has_a_stable_identity() {
        let me = std::process::id();
        let first = capture(me).expect("this process must be inspectable");
        let second = capture(me).expect("this process must be inspectable");
        assert_eq!(first.created, second.created, "creation marker must be stable");
        assert!(!first.image.is_empty(), "image name must be readable");
        assert!(
            verify_pid(me, Some(&first)),
            "a live process must verify against its own identity"
        );
    }

    #[test]
    fn a_changed_creation_marker_or_image_is_refused() {
        let me = std::process::id();
        let identity = capture(me).unwrap();
        let wrong_created = ProcessIdentity {
            created: format!("{}0", identity.created),
            image: identity.image.clone(),
        };
        assert!(!verify_pid(me, Some(&wrong_created)));
        let wrong_image = ProcessIdentity {
            created: identity.created.clone(),
            image: "definitely-not-freehand.exe".to_string(),
        };
        assert!(!verify_pid(me, Some(&wrong_image)));
        // An empty recorded image can never verify: the record is unusable, not a wildcard.
        let empty_image = ProcessIdentity {
            created: identity.created.clone(),
            image: String::new(),
        };
        assert!(!verify_pid(me, Some(&empty_image)));
    }

    #[test]
    fn a_missing_pid_never_verifies() {
        assert!(!verify_pid(0, None));
        // 4_000_000 is above the pid range of every supported platform's default maximum, so it names nothing.
        assert!(!verify_pid(4_000_000, None));
        assert!(!verify_pid(4_000_000, capture(std::process::id()).as_ref()));
    }

    #[test]
    fn a_row_without_a_recorded_identity_is_never_killed() {
        // A pid persisted by an older build carries no creation marker. Even when the live process at that pid
        // is a FreeHand binary (another session the person started), it must not be killed: a bare pid proves
        // nothing.
        let me = std::process::id();
        assert!(!verify_pid(me, None), "an unidentifiable row must never verify");
        assert!(
            verify_pid(me, capture(me).as_ref()),
            "the same pid with its recorded identity still verifies"
        );
        // The image-name vocabulary itself is still used to describe a process, not to authorise a kill.
        assert!(is_worker_image("C:\\Program Files\\FreeHand\\freehand-rs.exe"));
        assert!(is_worker_image("/usr/local/bin/freehand-rs"));
        assert!(is_worker_image("FREEHAND.EXE"));
        assert!(!is_worker_image("/usr/bin/ping"));
        assert!(!is_worker_image(""));
    }

    #[test]
    fn stored_identity_round_trips_and_rejects_blanks() {
        let identity = ProcessIdentity::from_stored(Some("12345"), Some("FreeHand-RS.exe")).unwrap();
        assert_eq!(identity.created, "12345");
        assert_eq!(identity.image, "freehand-rs.exe");
        assert!(ProcessIdentity::from_stored(None, Some("freehand-rs.exe")).is_none());
        assert!(ProcessIdentity::from_stored(Some("   "), Some("freehand-rs.exe")).is_none());
        assert_eq!(
            ProcessIdentity::from_stored(Some("1"), None).unwrap().image,
            String::new()
        );
        assert_eq!(created_marker(Some(&identity)), Some("12345"));
        assert_eq!(image_marker(Some(&identity)), Some("freehand-rs.exe"));
        assert_eq!(created_marker(None), None);
        assert_eq!(image_marker(None), None);
    }
}
