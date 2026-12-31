//! Small shared helpers: settings/account reads, terminal input, private files and randomness.

use super::*;

/// One line of input, stripped as Python's `str.strip()` does; the end of input reads as an empty key.
pub(super) fn read_line_text(input: &mut dyn BufRead) -> Result<String, String> {
    let mut line = String::new();
    input.read_line(&mut line).map_err(|err| err.to_string())?;
    Ok(line.trim().to_string())
}

/// `read_secret` (`cli.read_secret`): one line typed with the terminal's echo off.
///
/// The prompt says "not shown", so the terminal must not echo the key into the scrollback. The console mode is
/// restored before returning, and on a pipe the caller keeps the ordinary reader.
#[cfg(windows)]
pub(super) fn read_secret_line() -> Result<String, String> {
    use std::io::Write as _;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> *mut std::ffi::c_void;
        fn GetConsoleMode(handle: *mut std::ffi::c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut std::ffi::c_void, mode: u32) -> i32;
    }
    const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6; // -10 as a DWORD
    const ENABLE_ECHO_INPUT: u32 = 0x0004;

    // SAFETY: Win32 console/process call on a process-global handle; every return value is checked before use.
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if input.is_null() {
        return Err("standard input is not a console".to_string());
    }
    let mut mode = 0u32;
    // SAFETY: Win32 console/process call on a process-global handle; every return value is checked before use.
    if unsafe { GetConsoleMode(input, &mut mode) } == 0 {
        return Err("the console mode could not be read".to_string());
    }
    // SAFETY: Win32 console/process call on a process-global handle; every return value is checked before use.
    unsafe { SetConsoleMode(input, mode & !ENABLE_ECHO_INPUT) };
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    // SAFETY: Win32 console/process call on a process-global handle; every return value is checked before use.
    unsafe { SetConsoleMode(input, mode) };
    let _ = writeln!(std::io::stdout());
    read.map_err(|err| format!("could not read the key: {err}"))?;
    Ok(line.trim().to_string())
}

/// `read_secret` on Unix: `stty` is already how this build talks to the terminal, so the secret path uses it too.
#[cfg(not(windows))]
pub(super) fn read_secret_line() -> Result<String, String> {
    // `freehand_core::win::command` is the same constructor every other child process in the port uses (on Unix it is
    // a plain `Command`, on Windows it hides the console window).
    let status = |args: &[&str]| {
        let mut command = freehand_core::win::command("stty");
        command.args(args).status()
    };
    let _ = status(&["-echo"]);
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    let _ = status(&["echo"]);
    read.map_err(|err| format!("could not read the key: {err}"))?;
    Ok(line.trim().to_string())
}

/// `load_settings()`: `config.json`, or `{}` when it is missing or cannot be used (`session.load_settings`).
pub(super) fn load_settings(root: &Path) -> Value {
    match freehand_core::fsutil::read_text(paths::settings_path_under(root)) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value @ Value::Object(_)) => value,
            _ => Value::Object(Map::new()),
        },
        Err(_) => Value::Object(Map::new()),
    }
}

/// `data["accounts"].get(data["active"])` (`auth.Store.active`); `active` is a subject string or `null`.
pub(super) fn active_account(data: &Value) -> Option<Value> {
    let subject = data.get("active")?.as_str()?;
    data.get("accounts")?
        .get(subject)
        .filter(|account| account.is_object())
        .cloned()
}

/// The active account inside a loaded document, mutable, for `_clear_tokens`.
pub(super) fn account_mut(data: &mut Value) -> Option<&mut Value> {
    let subject = data.get("active")?.as_str()?.to_string();
    data.get_mut("accounts")?.get_mut(&subject)
}

/// `acct.get("email") or acct["subject"]` (`cli.remote_sign_in`), without the `KeyError` upstream would raise on a record
/// that has neither.
pub(super) fn who(account: &Value) -> String {
    match account.get("email") {
        Some(email) if py_truthy(email) => py_str(email),
        _ => account
            .get("subject")
            .map(py_str)
            .unwrap_or_else(|| "(unknown)".to_string()),
    }
}

/// `float(acct.get("expires_at") or 0)`: a missing value is 0, and a value that is not a number is treated as 0
/// here instead of raising as Python would.
pub(super) fn py_float(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

pub(super) fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

pub(super) fn env_set(name: &str) -> bool {
    std::env::var_os(name).map(|value| !value.is_empty()).unwrap_or(false)
}

/// Create `root` with `0700` on Unix when it is new (`auth.get_json`); an existing directory keeps its mode, as
/// `mkdir(mode=…)` does.
pub(super) fn private_dir(root: &Path) -> io::Result<()> {
    let existed = root.exists();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(root)?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(root)?;
    }
    if !existed {
        restrict(root, true);
    }
    Ok(())
}

/// Make `path` readable by its owner only; the implementation lives in `freehand_core::fsutil::restrict_owner`
/// so the CLI and the server put the same ACL on credentials and the home directory (`docs/30` IT-10).
pub(crate) fn restrict(path: &Path, directory: bool) {
    freehand_core::fsutil::restrict_owner(path, directory);
}

/// `uuid.uuid4()` as `urn:uuid:…`: version 4, RFC 4122 variant.
pub(super) fn uuid4() -> String {
    let mut bytes = [0u8; 16];
    if !fill_random(&mut bytes) {
        // No system source: mix the clock and the process so the value is still unique to this install.
        let mixed = now_secs().to_bits() ^ (std::process::id() as u64) << 32 ^ 0x9E37_79B9_7F4A_7C15;
        let mut state = mixed | 1;
        for byte in bytes.iter_mut() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = (state & 0xFF) as u8;
        }
    }
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(unix)]
pub(super) fn fill_random(buffer: &mut [u8]) -> bool {
    use std::io::Read;
    match fs::File::open("/dev/urandom") {
        Ok(mut source) => source.read_exact(buffer).is_ok(),
        Err(_) => false,
    }
}

#[cfg(windows)]
pub(super) fn fill_random(buffer: &mut [u8]) -> bool {
    use std::ffi::c_void;
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(algorithm: *mut c_void, bytes: *mut u8, count: u32, flags: u32) -> i32;
    }
    /// `BCRYPT_USE_SYSTEM_PREFERRED_RNG`.
    const SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    // SAFETY: `buffer` is a live mutable slice and the call writes at most `len` bytes into it; the status is
    // checked before the bytes are used.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            SYSTEM_PREFERRED_RNG,
        )
    };
    status >= 0
}

#[cfg(not(any(unix, windows)))]
pub(super) fn fill_random(_buffer: &mut [u8]) -> bool {
    false
}
