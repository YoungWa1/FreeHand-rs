//! Cross-process locking. The Python runtime uses `fcntl`; Windows needs a different primitive for the same
//! guarantee, and the guarantee is what matters: one writer at a time across processes.
//!
//! Four locks exist upstream (`docs/02-runtime-session-auth.md` §2.6) and they differ in blocking behaviour. This
//! module carries the two things they share: an exclusive lock that waits at most a deadline, and a non-blocking
//! probe. The lock file is always empty — it is a carrier, not a payload — so it is opened without truncation and
//! never written to.
//!
//! Unix uses `flock(2)`, not `fcntl(F_SETLK)`, because the Python side uses `flock` and the two do not interlock.
//! Windows uses `LockFileEx` over the whole file: Python on Windows takes no lock at all, so this is an *added*
//! mutual exclusion between Rust processes, not a port of an existing one.
//!
//! Upstream nests the locks per session: `session.lock` while a turn runs, `freehand.lock` around a snapshot,
//! `config.lock` around a settings read-modify-write (`docs/02-runtime-session-auth.md` §2.6). Nothing in the
//! Python forces an order — it is a convention. [`LockKind`] and [`order`] turn that convention into one fixed
//! global sequence, [`acquire_ordered`]/[`try_acquire_ordered`] enforce it in debug builds, and [`LockTimeouts`]
//! groups the deadlines the call sites used to spell out one by one (10 s for credentials/settings, 30 s for the CLI
//! and snapshots).

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// How long [`acquire`] waits between attempts.
const RETRY: Duration = Duration::from_millis(10);

/// Hold the lock for `session`; released on drop or when the process dies.
#[derive(Debug)]
pub struct Guard {
    file: File,
    path: PathBuf,
}

impl Guard {
    /// The file the lock is held on, so a caller can say which one.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = platform::unlock(&self.file);
    }
}

/// `session/.state/session.lock`, the per-session mutual-exclusion file (`agent.Agent.tool_bash`).
///
/// The POSIX path. On Windows 0.2.0 moved the lock out of the session folder — see [`session_lock_path_in`], which a
/// caller that knows the FreeHand home should use instead.
pub fn session_lock_path(session: &Path) -> PathBuf {
    session.join(".state").join("session.lock")
}

/// `osutil.session_lock_path(session_dir, home)` (0.2.0): where a session's lock lives.
///
/// POSIX: inside the session, where it has always been. Windows cannot move a folder while a file in it is open, and a
/// session is moved to the trash *under* its lock, so there the lock lives under `locks/` in FreeHand's home, named
/// after the session and where it is: `<home>/locks/<session name>-<sha256(abspath)[..12]>.lock`. The hash is of the
/// normalised absolute path, so two sessions with the same folder name in different projects do not share a lock.
pub fn session_lock_path_in(session: &Path, home: &Path) -> PathBuf {
    if !cfg!(windows) {
        return session_lock_path(session);
    }
    let name = session
        .file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_default();
    let where_text = normalized_absolute(session);
    let digest = {
        use sha2::Digest as _;
        let mut hasher = sha2::Sha256::new();
        hasher.update(where_text.to_lowercase().replace('/', "\\").as_bytes());
        hasher
            .finalize()
            .iter()
            .take(6)
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    home.join("locks").join(format!("{name}-{digest}.lock"))
}

/// `os.path.abspath`: the path against the current directory, with `.` and `..` folded away.
fn normalized_absolute(path: &Path) -> String {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().into_owned()
}

/// The FreeHand home used by the bare [`acquire`]/[`try_acquire`] helpers when the caller has no explicit home.
///
/// Mirrors `freehand_session::paths::{home, user_home}`: `FREEHAND_HOME` when set and non-empty, else `~/.freehand`.
/// Production callers that already know the home use [`acquire_in`]/[`try_acquire_in`] or pass the path directly.
pub fn default_home() -> PathBuf {
    if let Some(value) = std::env::var_os("FREEHAND_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    let nonempty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    #[cfg(windows)]
    let user_home = {
        if let Some(value) = nonempty("USERPROFILE") {
            PathBuf::from(value)
        } else if nonempty("HOMEPATH").is_some() {
            if let Some(home) = nonempty("HOME") {
                PathBuf::from(home)
            } else {
                let mut joined = nonempty("HOMEDRIVE").unwrap_or_default();
                joined.push(nonempty("HOMEPATH").unwrap_or_default());
                PathBuf::from(joined)
            }
        } else {
            nonempty("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
        }
    };
    #[cfg(not(windows))]
    let user_home = {
        if let Some(value) = nonempty("HOME") {
            PathBuf::from(value)
        } else if let Some(value) = nonempty("USERPROFILE") {
            PathBuf::from(value)
        } else if let (Some(drive), Some(path)) = (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
            let mut joined = drive;
            joined.push(path);
            PathBuf::from(joined)
        } else {
            PathBuf::from(".")
        }
    };
    user_home.join(".freehand")
}

/// Take the session's lock under `home`, waiting at most `timeout_ms`.
pub fn acquire_in(session: &Path, home: &Path, timeout_ms: u64) -> io::Result<Guard> {
    acquire_path(&session_lock_path_in(session, home), timeout_ms)
}

/// Take the session's lock under the default FreeHand home, waiting at most `timeout_ms`.
pub fn acquire(session: &Path, timeout_ms: u64) -> io::Result<Guard> {
    acquire_in(session, &default_home(), timeout_ms)
}

/// Take an arbitrary lock file's exclusive lock, waiting at most `timeout_ms`.
/// `Instant + Duration` panics on overflow; an effectively-infinite timeout clamps to ten years instead (X A17).
fn deadline_after(timeout: Duration) -> Instant {
    const EFFECTIVELY_FOREVER: Duration = Duration::from_secs(10 * 365 * 24 * 3600);
    Instant::now()
        .checked_add(timeout.min(EFFECTIVELY_FOREVER))
        .unwrap_or_else(Instant::now)
}

pub fn acquire_path(path: &Path, timeout_ms: u64) -> io::Result<Guard> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let deadline = deadline_after(Duration::from_millis(timeout_ms));
    loop {
        match try_acquire_path(path) {
            Ok(guard) => return Ok(guard),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                let now = Instant::now();
                if now >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("timed out after {timeout_ms}ms waiting for {}", path.display()),
                    ));
                }
                sleep(RETRY.min(deadline - now));
            }
            Err(err) => return Err(err),
        }
    }
}

/// Try to take the session's lock under `home` without waiting.
pub fn try_acquire_in(session: &Path, home: &Path) -> io::Result<Guard> {
    try_acquire_path(&session_lock_path_in(session, home))
}

/// Try to take the session's lock under the default FreeHand home without waiting.
pub fn try_acquire(session: &Path) -> io::Result<Guard> {
    try_acquire_in(session, &default_home())
}

/// Try to take a lock file without waiting; `WouldBlock` means another process (or this one) holds it.
pub fn try_acquire_path(path: &Path) -> io::Result<Guard> {
    let file = open_locked(path)?;
    Ok(Guard {
        file,
        path: path.to_path_buf(),
    })
}

/// Create the carrier's directory if needed, open it, and take its exclusive lock without waiting.
///
/// The file is returned only when both steps succeeded, so whoever receives it owns the lock; a `WouldBlock` from
/// the lock and the raw error from the open are handed back unchanged. Shared by [`try_acquire_path`] and
/// [`try_acquire_ordered`] so the two non-blocking entry points cannot drift in how they reach the lock.
fn open_locked(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = open(path)?;
    platform::lock_exclusive(&file)?;
    Ok(file)
}

/// Whether another process holds `path` now: a shared lock taken and let go at once (`control.Controller._journal_size`).
///
/// A missing file is not busy. The probe is a shared lock, so it still succeeds while a reader holds one and fails
/// only against an exclusive writer.
pub fn busy(path: &Path) -> io::Result<bool> {
    match File::open(path) {
        Ok(file) => platform::shared_busy(&file),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// `open(path, "a+")`: read + append, create, never truncate. The lock lives on the inode, so the mode itself does
/// not matter — but matching Python's mode keeps the two runtimes looking at one file object, not two.
fn open(path: &Path) -> io::Result<File> {
    // `a+` cannot be expressed in `OpenOptions` (append implies `FILE_APPEND_DATA`, which `LockFileEx` refuses),
    // so read + write + create is used; no content is ever written, and without `truncate` an existing file is
    // left exactly as it was.
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

fn would_block() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "the lock is held by another process")
}

// ---- lock kinds, the global order, and the shared deadlines ------------------------------------------------------

/// The four kinds of lock this port takes, named after the carrier file that identifies them.
///
/// The three named ones are the layers the callers actually nest today (`freehand_session::paths` names the files):
/// a session's `.state/session.lock` (`agent.Agent.tool_bash`), the workbench's repository-wide `freehand.lock`, and
/// the FreeHand home's `config.lock` (`session.load_settings`). Everything else — `auth.lock` is the only one in the
/// tree — is [`LockKind::Custom`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockKind {
    /// `session/.state/session.lock`: one writer per session.
    Session,
    /// `freehand.lock` at the root of a FreeHand home/repository: one snapshot writer per tree.
    Home,
    /// `config.lock` in the FreeHand home: the settings read-modify-write lock.
    Config,
    /// Any other carrier file; the name is for diagnostics and ordering only (`auth.lock`).
    Custom(&'static str),
}

impl LockKind {
    /// The carrier's file name, so a diagnostic reads like the Python side does.
    pub const fn file_name(self) -> &'static str {
        match self {
            LockKind::Session => "session.lock",
            LockKind::Home => "freehand.lock",
            LockKind::Config => "config.lock",
            LockKind::Custom(name) => name,
        }
    }
}

/// The fixed global acquisition order: a thread takes `Session` before `Home` before `Config`, and a
/// [`LockKind::Custom`] carrier only after all three.
///
/// Why every custom carrier shares the last slot (`3`) instead of hashing its name: the three named layers are the
/// only pair the callers nest, and they nest them in this order (`session.lock` is held across a turn, and a turn
/// may write `config.lock` or move a snapshot under `freehand.lock`). `auth.lock` is taken on its own, never while
/// `config.lock` or a session lock is held, so putting all custom carriers last cannot invert an existing call
/// site. A name hash would instead make the order depend on a name the wiring round is still free to choose, and
/// two colliding names would silently permit a reverse pair.
pub const fn order(kind: LockKind) -> u8 {
    match kind {
        LockKind::Session => 0,
        LockKind::Home => 1,
        LockKind::Config => 2,
        LockKind::Custom(_) => 3,
    }
}

/// The two deadlines one acquisition has: opening the carrier, then waiting for whoever holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockTimeouts {
    /// How long creating/opening the carrier may take before the error is returned.
    ///
    /// On Unix `open(2)` either succeeds or fails immediately; on Windows a peer that is creating or deleting the
    /// carrier at the same moment produces `ERROR_SHARING_VIOLATION`, which is transient and is retried inside this
    /// budget rather than surfaced as a spurious failure.
    pub open: Duration,
    /// How long to wait while another process holds the lock, on top of [`LockTimeouts::open`].
    pub wait: Duration,
}

/// The defaults the existing call sites used: the credential write (`freehand-providers/src/chatgpt.rs`) and the
/// settings write (`freehand-workbench/src/workbench/post.rs`) waited 10 s, the CLI settings and the snapshot lock
/// (`freehand-cli/src/auth.rs`, `freehand-workbench/src/snapshots.rs`) waited 30 s.
///
/// Ten seconds is what the short writers get, so that is the default; a long writer spells its extra budget out as
/// `LockTimeouts { wait: Duration::from_secs(30), ..DEFAULT_TIMEOUTS }`. The next round wires each call site to the
/// value it uses today — no call sites are touched yet.
pub const DEFAULT_TIMEOUTS: LockTimeouts = LockTimeouts {
    open: Duration::from_secs(10),
    wait: Duration::from_secs(10),
};

/// A held lock, together with the kind it was taken under.
///
/// Dropping it releases the file lock (through [`Guard`]) and, in debug builds, pops the thread's order stack, so
/// the stack always describes exactly the locks this thread holds right now.
#[derive(Debug)]
pub struct LockGuard {
    guard: Guard,
    kind: LockKind,
    order: u8,
    /// Debug builds: the entry this guard owns on the order stack. A guard that is dropped on another thread — a
    /// future holding it across an `.await` and resumed by a different executor thread — cannot pop *that* thread's
    /// stack, so the entry is retired through this token instead and skipped by the next check.
    #[cfg(debug_assertions)]
    held: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl LockGuard {
    /// The file the lock is held on, so a caller can say which one.
    pub fn path(&self) -> &Path {
        self.guard.path()
    }

    /// Which lock this is.
    pub fn kind(&self) -> LockKind {
        self.kind
    }

    /// [`order`] of [`LockGuard::kind`].
    pub fn order(&self) -> u8 {
        self.order
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        leave_order(&self.held);
    }
}

// The `order()` values, outermost first, of the locks this thread holds. Debug builds only: the point is to turn a
// reverse acquisition into a panic in tests, not to police release builds. A doc comment would be an unused one
// here — `thread_local!` does not forward it to the generated `static`.
#[cfg(debug_assertions)]
thread_local! {
    static HELD_ORDERS: std::cell::RefCell<Vec<HeldOrder>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// One entry of the debug order stack.
#[cfg(debug_assertions)]
#[derive(Debug, Clone)]
struct HeldOrder {
    level: u8,
    name: &'static str,
    /// Cleared when the guard goes away — on this thread (`leave_order`) or on another one, where the entry can only
    /// be retired through the token because the other thread's stack is not reachable.
    live: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Whether taking a lock of level `next` while `held` is on this thread's stack is a bug, and how to say it.
///
/// Equal levels are allowed: two locks of the same kind (two sessions, two custom carriers) share a slot, and the
/// operating system still refuses the same *file* twice, which is the behaviour the callers already rely on. Only a
/// strictly lower level is a violation, because that is what inverts with another thread taking the pair in its
/// documented order.
#[cfg(debug_assertions)]
fn order_violation(held: &[HeldOrder], next: (u8, &'static str)) -> Option<String> {
    let previous = held.last()?;
    if next.0 >= previous.level {
        return None;
    }
    let (previous, previous_name) = (previous.level, previous.name);
    Some(format!(
        "lock order violation: taking {0} (order {1}) while holding {previous_name} (order {previous}); \
         a thread must take Session < Home < Config < Custom",
        next.1, next.0
    ))
}

#[cfg(debug_assertions)]
fn enter_order(level: u8, name: &'static str) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let entry = HeldOrder {
        level,
        name,
        live: std::sync::Arc::clone(&live),
    };
    HELD_ORDERS.with(|held| held.borrow_mut().push(entry));
    live
}

#[cfg(debug_assertions)]
fn leave_order(token: &std::sync::Arc<std::sync::atomic::AtomicBool>) {
    // Retire the entry first: a guard dropped on another thread (a future that migrated between executor threads)
    // has no matching entry on *this* thread's stack, and the owner thread retires it lazily from this flag.
    token.store(false, std::sync::atomic::Ordering::Relaxed);
    HELD_ORDERS.with(|held| {
        let mut held = held.borrow_mut();
        // Remove *this* guard's entry, not merely the innermost of its level: two same-kind carriers share a level,
        // and dropping the outer one first must not unbalance the stack.
        if let Some(position) = held
            .iter()
            .rposition(|entry| std::sync::Arc::ptr_eq(&entry.live, token))
        {
            held.remove(position);
        }
    });
}

/// Panic if this thread's outermost lock is ordered after `kind`.
#[cfg(debug_assertions)]
fn check_order(kind: LockKind) {
    let next = (order(kind), kind.file_name());
    let held = HELD_ORDERS.with(|held| {
        let mut held = held.borrow_mut();
        // A guard dropped on another thread could not pop this thread's entry; retire those lazily so a migrated
        // future cannot make a later, perfectly ordered acquisition look like a violation.
        held.retain(|entry| entry.live.load(std::sync::atomic::Ordering::Relaxed));
        held.clone()
    });
    if let Some(message) = order_violation(&held, next) {
        panic!("{message}");
    }
}

/// Take `kind`'s exclusive lock on `path`, waiting no longer than `timeouts`, and record it on the debug order
/// stack.
///
/// `path` is explicit because a lock's identity is its file, not its kind: a session lock lives in a caller-chosen
/// session directory and a workbench lock in a caller-chosen repository. [`LockKind`] supplies the ordering half
/// and the diagnostic name. This is the ordered entry point the call sites will use next round; [`acquire`] and
/// [`acquire_path`] keep their signatures and semantics for the callers that have not been wired yet.
///
/// In debug builds a thread that already holds a later [`order`] value panics before touching the file: a reverse
/// acquisition is the shape of the deadlocks the callers only avoid by convention today. Dropping the returned
/// guard removes the entry again. Release builds only take the file lock.
pub fn acquire_ordered(kind: LockKind, path: &Path, timeouts: LockTimeouts) -> io::Result<LockGuard> {
    #[cfg(debug_assertions)]
    check_order(kind);
    let file = open_carrier(path, timeouts.open)?;
    lock_within(&file, path, timeouts.wait)?;
    #[cfg(debug_assertions)]
    let held = enter_order(order(kind), kind.file_name());
    Ok(LockGuard {
        guard: Guard {
            file,
            path: path.to_path_buf(),
        },
        kind,
        order: order(kind),
        #[cfg(debug_assertions)]
        held,
    })
}

/// The non-blocking twin of [`acquire_ordered`]: try `kind`'s exclusive lock on `path`, and record it on the debug
/// order stack when it succeeds.
///
/// The lock semantics are [`try_acquire_path`]'s to the letter — no waiting, no retry: a held carrier comes back as
/// the same `WouldBlock` error that entry point yields, and a transient Windows `ERROR_SHARING_VIOLATION` on the open
/// is returned as-is instead of being retried inside an open budget. Only the bookkeeping is added: `kind` names the
/// ordering slot, so the callers' "a turn is already running, refuse to trash it" probe (`session.trash`,
/// `agent.now`) now participates in the same debug order rules as the blocking acquisitions.
///
/// The order check happens before the carrier is opened, exactly as in [`acquire_ordered`]: a reverse acquisition
/// panics in debug builds even when the probe would have returned `WouldBlock`, because the inversion is the bug
/// whether or not the file happened to be free. The failure paths (busy or open error) return before an entry is
/// pushed, so no [`LockGuard`] exists for `Drop` to retire — a failed probe leaves the order stack untouched.
pub fn try_acquire_ordered(kind: LockKind, path: &Path) -> io::Result<LockGuard> {
    #[cfg(debug_assertions)]
    check_order(kind);
    let file = open_locked(path)?;
    #[cfg(debug_assertions)]
    let held = enter_order(order(kind), kind.file_name());
    Ok(LockGuard {
        guard: Guard {
            file,
            path: path.to_path_buf(),
        },
        kind,
        order: order(kind),
        #[cfg(debug_assertions)]
        held,
    })
}

/// `ERROR_SHARING_VIOLATION`: another handle holds the carrier without `FILE_SHARE_DELETE`.
#[cfg(windows)]
const ERROR_SHARING_VIOLATION: i32 = 32;

/// Open or create the carrier, retrying a transient Windows sharing violation until the open budget runs out.
///
/// Python's `open(path, "a+")` waits for the same race; here the wait is bounded by [`LockTimeouts::open`] instead
/// of being untimed.
fn open_carrier(path: &Path, budget: Duration) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let deadline = deadline_after(budget);
    loop {
        match open(path) {
            Ok(file) => return Ok(file),
            Err(err) if is_sharing_violation(&err) => {
                let now = Instant::now();
                if now >= deadline {
                    return Err(err);
                }
                sleep(RETRY.min(deadline - now));
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(windows)]
fn is_sharing_violation(err: &io::Error) -> bool {
    err.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
}

#[cfg(not(windows))]
fn is_sharing_violation(_err: &io::Error) -> bool {
    // `open(2)` has no sharing mode, so a second opener either waits in the kernel or fails on its own; there is
    // nothing this layer could usefully retry.
    false
}

/// Take the exclusive lock on an already-open carrier, retrying a held lock until `wait` runs out.
fn lock_within(file: &File, path: &Path, wait: Duration) -> io::Result<()> {
    let deadline = deadline_after(wait);
    loop {
        match platform::lock_exclusive(file) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                let now = Instant::now();
                if now >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("timed out after {}ms waiting for {}", wait.as_millis(), path.display()),
                    ));
                }
                sleep(RETRY.min(deadline - now));
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(windows)]
mod platform {
    //! `LockFileEx` over `(0, 0xFFFFFFFF, 0xFFFFFFFF)` — the whole file.
    //!
    //! A fixed range, not "file length - 1", so an empty file can be locked too. `UnlockFileEx` must be given the
    //! *same* `OVERLAPPED` offsets and lengths. Windows locks are mandatory; `flock` is advisory, a difference
    //! recorded in `docs/06-impl-session.md` §2.4.

    use std::ffi::c_void;
    use std::fs::File;
    use std::io;
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: usize,
    }

    impl Overlapped {
        fn zeroed() -> Self {
            Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event: 0,
            }
        }
    }

    const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
    const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    const ERROR_IO_PENDING: i32 = 997;

    #[link(name = "kernel32")]
    extern "system" {
        fn LockFileEx(
            file: *mut c_void,
            flags: u32,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        fn UnlockFileEx(
            file: *mut c_void,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
    }

    fn lock(file: &File, exclusive: bool) -> io::Result<()> {
        let mut overlapped = Overlapped::zeroed();
        let mut flags = LOCKFILE_FAIL_IMMEDIATELY;
        if exclusive {
            flags |= LOCKFILE_EXCLUSIVE_LOCK;
        }
        // SAFETY: `file` is a live `File` for the whole call, and `overlapped` is a zeroed stack value whose
        // lifetime covers the call; the return value is checked immediately.
        let ok = unsafe { LockFileEx(file.as_raw_handle(), flags, 0, u32::MAX, u32::MAX, &mut overlapped) };
        if ok != 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(ERROR_LOCK_VIOLATION) | Some(ERROR_IO_PENDING) => Err(super::would_block()),
            _ => Err(err),
        }
    }

    pub(super) fn lock_exclusive(file: &File) -> io::Result<()> {
        lock(file, true)
    }

    pub(super) fn shared_busy(file: &File) -> io::Result<bool> {
        match lock(file, false) {
            Ok(()) => {
                let _ = unlock(file);
                Ok(false)
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => Ok(true),
            Err(err) => Err(err),
        }
    }

    pub(super) fn unlock(file: &File) -> io::Result<()> {
        let mut overlapped = Overlapped::zeroed();
        // SAFETY: the same live handle and a zeroed stack `OVERLAPPED`; the result is checked below.
        let ok = unsafe { UnlockFileEx(file.as_raw_handle(), 0, u32::MAX, u32::MAX, &mut overlapped) };
        if ok != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(unix)]
mod platform {
    //! `flock(2)` with `LOCK_EX | LOCK_NB`, the same call `fcntl.flock` makes (`session.fcntl`).

    use std::fs::File;
    use std::io;
    use std::os::raw::c_int;
    use std::os::unix::io::AsRawFd;

    extern "C" {
        fn flock(fd: c_int, operation: c_int) -> c_int;
    }

    const LOCK_SH: c_int = 1;
    const LOCK_EX: c_int = 2;
    const LOCK_NB: c_int = 4;
    const LOCK_UN: c_int = 8;

    /// Whether `err` means another holder has the lock — `EWOULDBLOCK`, which is `EAGAIN` on every Unix.
    ///
    /// The raw value is not portable: 11 on Linux, 35 on macOS/BSD, 100 on some BSDs. `std` maps all of them to
    /// `ErrorKind::WouldBlock`, so the kind is the check and the numbers live here only as documentation for someone
    /// staring at a raw `os_error` in a log. (The numbers are deliberately not re-matched: a raw fallback would
    /// reintroduce the platform table this function exists to remove.)
    fn is_busy(err: &io::Error) -> bool {
        err.kind() == io::ErrorKind::WouldBlock
    }

    fn flock_nb(file: &File, operation: c_int) -> io::Result<()> {
        // SAFETY: `file` owns a live descriptor for the whole call; `flock` only reads it and the result is checked.
        let rc = unsafe { flock(file.as_raw_fd(), operation | LOCK_NB) };
        if rc == 0 {
            Ok(())
        } else {
            let err = io::Error::last_os_error();
            if is_busy(&err) {
                Err(super::would_block())
            } else {
                Err(err)
            }
        }
    }

    pub(super) fn lock_exclusive(file: &File) -> io::Result<()> {
        flock_nb(file, LOCK_EX)
    }

    pub(super) fn shared_busy(file: &File) -> io::Result<bool> {
        match flock_nb(file, LOCK_SH) {
            Ok(()) => {
                let _ = unlock(file);
                Ok(false)
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => Ok(true),
            Err(err) => Err(err),
        }
    }

    pub(super) fn unlock(file: &File) -> io::Result<()> {
        // SAFETY: the descriptor belongs to `file`, which outlives the call; the result is checked.
        let rc = unsafe { flock(file.as_raw_fd(), LOCK_UN) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    //! A platform with neither `flock` nor `LockFileEx`: no cross-process guarantee is claimed there.

    use std::fs::File;
    use std::io;

    pub(super) fn lock_exclusive(_file: &File) -> io::Result<()> {
        Ok(())
    }

    pub(super) fn shared_busy(_file: &File) -> io::Result<bool> {
        Ok(false)
    }

    pub(super) fn unlock(_file: &File) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "fh-lock-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn a_second_guard_would_block_then_times_out() {
        let dir = scratch("excl");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.lock");
        let first = acquire_path(&path, 0).unwrap();
        assert!(busy(&path).unwrap(), "a held exclusive lock is busy");
        let blocked = try_acquire_path(&path).unwrap_err();
        assert_eq!(blocked.kind(), io::ErrorKind::WouldBlock);
        let timed_out = acquire_path(&path, 30).unwrap_err();
        assert_eq!(timed_out.kind(), io::ErrorKind::TimedOut);
        drop(first);
        assert!(!busy(&path).unwrap());
        let _second = acquire_path(&path, 0).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Timeouts that do not wait, for the "is it refused?" half of the tests.
    const NOW: LockTimeouts = LockTimeouts {
        open: Duration::ZERO,
        wait: Duration::ZERO,
    };

    #[test]
    fn the_global_order_and_the_default_timeouts_are_the_documented_ones() {
        assert_eq!(order(LockKind::Session), 0);
        assert_eq!(order(LockKind::Home), 1);
        assert_eq!(order(LockKind::Config), 2);
        assert_eq!(order(LockKind::Custom("auth.lock")), 3);
        assert!(order(LockKind::Session) < order(LockKind::Home));
        assert!(order(LockKind::Home) < order(LockKind::Config));
        assert!(order(LockKind::Config) < order(LockKind::Custom("auth.lock")));
        assert_eq!(LockKind::Session.file_name(), "session.lock");
        assert_eq!(LockKind::Home.file_name(), "freehand.lock");
        assert_eq!(LockKind::Config.file_name(), "config.lock");
        assert_eq!(LockKind::Custom("auth.lock").file_name(), "auth.lock");
        assert_eq!(DEFAULT_TIMEOUTS.open, Duration::from_secs(10));
        assert_eq!(DEFAULT_TIMEOUTS.wait, Duration::from_secs(10));
    }

    #[test]
    fn a_second_lock_of_the_same_kind_keeps_the_existing_semantics() {
        let dir = scratch("kind");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.lock");
        let first = acquire_ordered(LockKind::Session, &path, DEFAULT_TIMEOUTS).unwrap();
        assert_eq!(first.path(), path.as_path());
        assert_eq!(first.kind(), LockKind::Session);
        assert_eq!(first.order(), 0);
        assert!(busy(&path).unwrap(), "a held ordered lock is busy");

        // Same kind on the same file: the order stack allows it (two sessions share the session level — equal
        // levels are not a violation), and the operating system refuses the file, exactly like `acquire_path`.
        let blocked = acquire_ordered(LockKind::Session, &path, NOW).unwrap_err();
        assert_eq!(blocked.kind(), io::ErrorKind::TimedOut);
        let blocked = try_acquire_path(&path).unwrap_err();
        assert_eq!(blocked.kind(), io::ErrorKind::WouldBlock);

        drop(first);
        assert!(!busy(&path).unwrap());
        let _again = acquire_ordered(LockKind::Session, &path, NOW).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_reverse_acquisition_is_reported_as_a_violation() {
        // The predicate itself, so the rule is testable without a panic.
        let held = |level: u8, name: &'static str| HeldOrder {
            level,
            name,
            live: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        };
        assert_eq!(order_violation(&[], (0, "Session")), None);
        assert_eq!(order_violation(&[held(0, "Session")], (1, "Home")), None);
        assert_eq!(order_violation(&[held(0, "Session")], (0, "Session")), None);
        let message = order_violation(&[held(2, "Config")], (0, "Session")).unwrap();
        assert!(message.contains("Config") && message.contains("Session"), "{message}");
        assert!(message.contains("lock order violation"), "{message}");
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "lock order violation")]
    fn taking_the_session_lock_while_holding_the_config_lock_panics() {
        let dir = scratch("order");
        std::fs::create_dir_all(&dir).unwrap();
        let _config = acquire_ordered(LockKind::Config, &dir.join("config.lock"), DEFAULT_TIMEOUTS).unwrap();
        let _session = acquire_ordered(LockKind::Session, &dir.join("session.lock"), DEFAULT_TIMEOUTS).unwrap();
    }

    /// The ordered probe is the non-blocking one: a held carrier is reported at once and calling it twice is not a
    /// bug (equal levels share a slot), so the second call is `WouldBlock` rather than a panic.
    #[test]
    fn a_second_ordered_probe_is_busy_and_does_not_panic() {
        let dir = scratch("try-order");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.lock");
        let first = try_acquire_ordered(LockKind::Session, &path).unwrap();
        assert_eq!(first.kind(), LockKind::Session);
        assert_eq!(first.order(), 0);
        let busy = try_acquire_ordered(LockKind::Session, &path).unwrap_err();
        assert_eq!(busy.kind(), io::ErrorKind::WouldBlock);
        drop(first);

        // A refused probe must not leave an order-stack entry behind. `config.lock` is held by a plain guard, which
        // never touches that stack, so the `Config` probe below is refused for business: had the refusal pushed its
        // level-2 entry on the way out, the following `Session` (level 0) acquisition would be a reverse one and
        // panic in debug builds.
        let config_path = dir.join("config.lock");
        let held_config = try_acquire_path(&config_path).unwrap();
        let blocked = try_acquire_ordered(LockKind::Config, &config_path).unwrap_err();
        assert_eq!(blocked.kind(), io::ErrorKind::WouldBlock);
        let session = try_acquire_ordered(LockKind::Session, &path).unwrap();
        assert_eq!(session.order(), 0);
        drop(session);
        drop(held_config);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A reverse *probe* is still a reverse acquisition. The order check runs before the file is touched, so this
    /// panics even though `session.lock` is free and the probe would have succeeded.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "lock order violation")]
    fn a_reverse_probe_panics_before_touching_the_file() {
        let dir = scratch("try-order-reverse");
        std::fs::create_dir_all(&dir).unwrap();
        let _config = acquire_ordered(LockKind::Config, &dir.join("config.lock"), DEFAULT_TIMEOUTS).unwrap();
        let _session = try_acquire_ordered(LockKind::Session, &dir.join("session.lock"));
    }

    /// 0.2.0 (`osutil.session_lock_path`): on Windows a session's lock lives under the FreeHand home, so the session
    /// folder can be moved to the trash while its lock is held; everywhere else it stays inside the session.
    #[test]
    fn the_session_lock_lives_outside_the_session_on_windows_only() {
        let home = scratch("lock-path-home");
        std::fs::create_dir_all(&home).unwrap();
        let session = home.join("project").join("abc123");
        let path = session_lock_path_in(&session, &home);
        if cfg!(windows) {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            assert!(name.starts_with("abc123-"), "{name}");
            assert!(name.ends_with(".lock"), "{name}");
            assert_eq!(
                name.len(),
                "abc123-".len() + 12 + ".lock".len(),
                "a twelve-hex-digit hash"
            );
            assert_eq!(path.parent(), Some(home.join("locks").as_path()));
            // Two sessions of the same name in different folders get different lock files.
            let other = session_lock_path_in(&home.join("other").join("abc123"), &home);
            assert_ne!(path, other);
            // The same path always hashes to the same lock file.
            assert_eq!(path, session_lock_path_in(&session, &home));
        } else {
            assert_eq!(path, session.join(".state").join("session.lock"));
        }
        let _ = std::fs::remove_dir_all(&home);
    }
}
