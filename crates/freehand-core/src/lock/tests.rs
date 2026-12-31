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

/// `busy()` on a lock this process holds must answer from the hold table, not by opening and closing a second
/// handle: on Windows closing that handle would release the lock we still own.
#[test]
fn busy_on_our_own_guard_keeps_the_lock_held() {
    let dir = scratch("own-busy");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("freehand.lock");
    let first = try_acquire_path(&path).unwrap();
    assert!(busy(&path).unwrap(), "a lock held by this process is busy");
    // Still ours after the probe: a second acquisition is refused, not granted.
    let blocked = try_acquire_path(&path).unwrap_err();
    assert_eq!(blocked.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(
        try_acquire_ordered(LockKind::Home, &path).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(busy(&path).unwrap());
    drop(first);
    assert!(!busy(&path).unwrap(), "dropping the guard releases the lock");
    let _again = try_acquire_path(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same for the ordered probe and for the blocking ordered acquisition:
#[test]
fn a_second_ordered_probe_leaves_the_first_guard_held() {
    let dir = scratch("own-probe");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("freehand.lock");
    let first = try_acquire_ordered(LockKind::Home, &path).unwrap();
    assert!(busy(&path).unwrap());
    let blocked = try_acquire_ordered(LockKind::Home, &path).unwrap_err();
    assert_eq!(blocked.kind(), io::ErrorKind::WouldBlock);
    assert!(busy(&path).unwrap(), "the refused probe must not drop the first guard");
    assert_eq!(try_acquire_path(&path).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    drop(first);
    assert!(!busy(&path).unwrap());
    let _again = try_acquire_ordered(LockKind::Home, &path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A blocking ordered acquisition sees our own guard as held: short timeout is `TimedOut` (same wording as an OS
/// wait), and the guard already held is untouched.
#[test]
fn acquire_ordered_on_our_own_guard_times_out_without_breaking_it() {
    let dir = scratch("own-acquire");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("freehand.lock");
    let first = acquire_ordered(LockKind::Home, &path, NOW).unwrap();
    let short = LockTimeouts {
        open: Duration::ZERO,
        wait: Duration::from_millis(30),
    };
    let timed_out = acquire_ordered(LockKind::Home, &path, short).unwrap_err();
    assert_eq!(timed_out.kind(), io::ErrorKind::TimedOut);
    assert!(
        timed_out.to_string().contains("timed out after 30ms waiting for"),
        "{}",
        timed_out
    );
    assert!(busy(&path).unwrap(), "the held guard survives the failed acquire");
    assert_eq!(try_acquire_path(&path).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    drop(first);
    let _again = acquire_ordered(LockKind::Home, &path, NOW).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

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
