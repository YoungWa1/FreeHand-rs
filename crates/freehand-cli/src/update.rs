//! `freehand update` (`cli.cmd_web`): upgrade through whatever installed this build.
//!
//! Upstream asks the running interpreter where the package lives (`sys.prefix`, `freehand.__file__`). A Rust binary
//! has neither, so the same installer receipts are looked for next to the executable, and a binary built from a
//! source tree says so instead of guessing: `git pull` is the truthful upgrade for it.
//!
//! On top of that, a **native binary update** is available when `FREEHAND_UPDATE_MANIFEST` names a release manifest
//! (a local file or an `http(s)` URL, `sha256sum` format: `<64 hex>  <asset name>`). The asset for this platform is
//! fetched, its SHA-256 checked against the manifest, and only then is the running executable replaced — first the
//! old binary is renamed aside, then the verified bytes are renamed into place, and the rename back is the undo if
//! the second step fails. The environment variable is the only switch on purpose: adding a flag to `update` would
//! change the CLI surface the parity bench compares with upstream (`--help` options are compared exactly).

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;

use freehand_core::hash::sha256_hex;
use freehand_core::PRODUCT_VERSION;

pub(crate) mod managed;
pub(crate) mod pip_updates;
mod timeout;
pub(crate) mod tool_updates;

/// The environment variable that turns on the native binary update.
pub const MANIFEST_ENV: &str = "FREEHAND_UPDATE_MANIFEST";
/// The largest asset the updater will fetch or unpack into memory (512 MiB).
const ASSET_MAX: u64 = 512 * 1024 * 1024;

/// `cli.DIST` `DIST`: the distribution name; the command and the package are called `freehand`.
pub(crate) const DIST: &str = "freehand-ai";
/// `cli.SOURCE` `SOURCE`: where upstream's `install.sh` builds the Python package from. It is only used by the
/// pip fallback for a foreign-named binary; this project's own installers/updaters never install through pip, so
/// this upstream URL is deliberate and is not the FreeHand-rs repository address.
pub(crate) const SOURCE: &str = "git+https://github.com/microsoft/FreeHand";

/// What `update` decided to do, kept apart from doing it so the decision is testable without spawning anything.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// A source checkout: nothing to run, `git pull` is the advice.
    SourceCheckout(PathBuf),
    /// The upgrade command and its arguments.
    Command(Vec<String>),
    /// A binary installed by the release installer / portable zip: there is no package manager to upgrade it,
    /// and running pip would install the upstream Python package over nothing (C-12).
    Reinstall,
}

/// `cmd_update` (`cli.cmd_update`): one sentence for a checkout, the installer's exit code otherwise.
///
/// When `FREEHAND_UPDATE_MANIFEST` names a release manifest, the native binary update runs instead (see the module
/// docs); everything else is upstream's plan.
pub fn run(rollback: bool) -> Result<i32, String> {
    if let Some(source) = manifest_from_env() {
        return run_native(&source);
    }
    // 0.2.1 (`cli.cmd_update`): managed installs switch builds or roll back before any other installer runs.
    if managed::layout().is_some() {
        if managed::upgrade(None, rollback) {
            println!("Freehand updated. Start a new session to use it.");
            return Ok(0);
        }
        eprintln!("Update skipped or failed; the existing launcher was not replaced.");
        return Ok(1);
    }
    if rollback {
        eprintln!("Rollback requires a managed install.sh installation.");
        return Ok(1);
    }
    match plan()? {
        Plan::SourceCheckout(root) => {
            println!(
                "Freehand {} runs from a source checkout at {}; update it with git pull.",
                PRODUCT_VERSION,
                root.display()
            );
            Ok(0)
        }
        Plan::Command(command) => {
            let command = if pip_updates::location().is_some() {
                pip_upgrade_command()
            } else {
                command
            };
            execute(&command)
        }
        Plan::Reinstall => {
            println!(
                "FreeHand-rs {} was installed from a release package without a package-manager receipt.",
                freehand_core::APP_VERSION
            );
            println!(
                "Update it by reinstalling the latest release, or run `freehand-rs update` with \
                 FREEHAND_UPDATE_MANIFEST set to a release manifest."
            );
            Ok(0)
        }
    }
}

/// `cli.update_command(...) is not None` (`updates.enabled`): whether this build has an installer to run at all. A
/// source checkout has none — `git pull` is its upgrade, and `update` only says so — so the daily release check is
/// off for one.
pub fn has_update_path() -> bool {
    !matches!(plan(), Ok(Plan::SourceCheckout(_)))
}

/// Whether a plan belongs to the Rust port's own binary (a release package or a workspace checkout) rather than to
/// an upstream Python package installation. Such a build updates through the native manifest/release feed, never
/// through `pip install`/`uv tool install` of the upstream package, so the automatic installers must leave it alone.
fn is_native_plan(plan: &Plan) -> bool {
    matches!(plan, Plan::Reinstall | Plan::SourceCheckout(_))
}

/// Whether the running executable is the Rust port (see [`is_native_plan`]). Without an executable path to inspect
/// the answer is yes: refusing an automatic pip/uv install is the safe side.
pub(crate) fn is_native_build() -> bool {
    plan().map(|plan| is_native_plan(&plan)).unwrap_or(true)
}

fn plan() -> Result<Plan, String> {
    let exe = std::env::current_exe().map_err(|error| format!("could not find this executable: {error}"))?;
    Ok(plan_for(&exe, source_checkout()))
}

/// `update_command` (`cli.update_command`) for a Rust binary: a receipt next to the executable names the installer,
/// otherwise the checkout the binary was built from answers, and a bare binary falls back to pip.
fn plan_for(exe: &Path, checkout: Option<PathBuf>) -> Plan {
    let prefix = exe.parent().unwrap_or_else(|| Path::new("."));
    if let Some(command) = installer_command(prefix) {
        return Plan::Command(command);
    }
    match checkout {
        Some(root) => Plan::SourceCheckout(root),
        // The release packages (NSIS installer, portable zip, install.sh) leave no receipts. Falling through to
        // `python -m pip install ... freehand-ai` would try to upgrade the upstream Python package instead of this
        // binary (C-12), so say how a release install is updated.
        None => {
            let stem = exe
                .file_stem()
                .map(|name| name.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if stem == "freehand" || stem == "freehand-rs" {
                Plan::Reinstall
            } else {
                Plan::Command(pip_command())
            }
        }
    }
}

/// The receipt files the three installers leave behind in the prefix, at the same precedence `cli.cmd_web` uses.
fn installer_command(prefix: &Path) -> Option<Vec<String>> {
    if prefix.join("uv-receipt.toml").is_file() {
        return Some(vec!["uv".into(), "tool".into(), "upgrade".into(), DIST.into()]);
    }
    if prefix.join("pipx_metadata.json").is_file() {
        return Some(vec!["pipx".into(), "upgrade".into(), DIST.into()]);
    }
    None
}

/// The pip arm (`cli.cmd_web`), except that `sys.executable` became the `python` on `PATH`: this build has no
/// interpreter of its own to substitute, and saying so plainly beats pretending.
fn pip_command() -> Vec<String> {
    [
        "python",
        "-m",
        "pip",
        "install",
        "--upgrade",
        "--force-reinstall",
        SOURCE,
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// `cli.cmd_update`: a pip installation is upgraded by name from PyPI (`pip_updates.location()`).
fn pip_upgrade_command() -> Vec<String> {
    ["python", "-m", "pip", "install", "--upgrade", DIST]
        .into_iter()
        .map(str::to_string)
        .collect()
}

// ---- native binary update (FREEHAND_UPDATE_MANIFEST) ---------------------------------------------------------------

fn manifest_from_env() -> Option<String> {
    std::env::var(MANIFEST_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// One line of a `sha256sum` manifest: the expected digest and the asset's file name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Asset {
    sha256: String,
    name: String,
}

/// `sha256sum` output, as `sha256sum -c` reads it: blank lines and `#` comments are ignored, the digest is 64 hex
/// digits (either case, lower-cased here), and the name is the rest of the line with one leading `*` (binary mode)
/// or one space dropped. Anything else is an error naming the line number, never a silently skipped row.
fn parse_manifest(text: &str) -> Result<Vec<Asset>, String> {
    let mut assets = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let digest = parts.next().unwrap_or("").trim();
        let rest = parts.next().unwrap_or("").trim_start();
        let name = rest.strip_prefix('*').unwrap_or(rest).trim();
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) || name.is_empty() {
            return Err(format!(
                "manifest line {} is not `sha256  name`: {}",
                index + 1,
                raw.trim()
            ));
        }
        assets.push(Asset {
            sha256: digest.to_ascii_lowercase(),
            name: name.to_string(),
        });
    }
    if assets.is_empty() {
        return Err("the update manifest names no assets".to_string());
    }
    Ok(assets)
}

/// The asset names this platform can run, most specific first: the Rust target triple form the release lane uses,
/// then the bare name an installer writes beside the shell.
fn asset_candidates(os: &str, arch: &str, exe: &str) -> Vec<String> {
    let triple = match (os, arch) {
        ("windows", _) => Some("x86_64-pc-windows-msvc"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-gnu"),
        ("linux", _) => Some("x86_64-unknown-linux-gnu"),
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", _) => Some("x86_64-apple-darwin"),
        _ => None,
    };
    // The unified runtime is shipped as `freehand-rs` (and `freehand-rs-<triple>`); the core binary as
    // `freehand`. The release lane may name either (C-2).
    let mut names: Vec<String> = triple
        .map(|triple| vec![format!("freehand-rs-{triple}{exe}"), format!("freehand-{triple}{exe}")])
        .unwrap_or_default();
    names.push(format!("freehand-rs{exe}"));
    names.push(format!("freehand{exe}"));
    names
}

fn platform_candidates() -> Vec<String> {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        std::env::consts::OS
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x86_64"
    };
    let exe = if cfg!(windows) { ".exe" } else { "" };
    asset_candidates(os, arch, exe)
}

/// Pick the first manifest row whose name is one of `candidates`. A manifest without any of them is an error that
/// lists what was looked for, so a release that forgot this platform says so instead of downloading something else.
fn select_asset<'a>(assets: &'a [Asset], candidates: &[String]) -> Result<&'a Asset, String> {
    for candidate in candidates {
        if let Some(asset) = assets.iter().find(|asset| &asset.name == candidate) {
            return Ok(asset);
        }
    }
    Err(format!(
        "the update manifest has no asset for this platform (looked for: {})",
        candidates.join(", ")
    ))
}

/// Resolve `name` relative to the manifest's own location: the URL's directory, or the manifest file's directory.
fn asset_location(manifest_source: &str, name: &str) -> Result<String, String> {
    if is_remote_source(manifest_source) {
        if !manifest_source.starts_with("https://") {
            return Err(
                "native updates only fetch manifests and assets over https:// (a local path is also allowed); plain http:// is refused"
                    .to_string(),
            );
        }
        let base = manifest_source
            .rsplit_once('/')
            .map(|(base, _)| base)
            .unwrap_or(manifest_source);
        return Ok(format!("{base}/{name}"));
    }
    let parent = Path::new(manifest_source)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(parent.join(name).to_string_lossy().into_owned())
}

fn is_remote_source(source: &str) -> bool {
    let lower = source.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Bytes of a manifest or asset named by a local path or an **https** URL.
fn fetch_source(source: &str) -> Result<Vec<u8>, String> {
    if is_remote_source(source) {
        if !source.starts_with("https://") {
            return Err(
                "native update downloads require https://; refusing to fetch a manifest or asset over plain http://"
                    .to_string(),
            );
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            // No redirects: an https endpoint must not be able to downgrade the keyed/supposedly verified fetch to
            // plain http or another host the caller never named.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("building the update client: {error}"))?;
        let response = client
            .get(source)
            .header("User-Agent", format!("freehand/{PRODUCT_VERSION}"))
            .send()
            .map_err(|error| format!("fetching {source}: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            return if status.is_redirection() {
                Err(format!(
                    "fetching {source}: HTTP {status}; redirects are not allowed for a native update (use the final https URL directly)"
                ))
            } else {
                Err(format!("fetching {source}: HTTP {status}"))
            };
        }
        let mut bytes = Vec::new();
        response
            .take(ASSET_MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("reading {source}: {error}"))?;
        if bytes.len() as u64 > ASSET_MAX {
            return Err(format!("{source} is larger than {ASSET_MAX} bytes"));
        }
        return Ok(bytes);
    }
    let path = Path::new(source);
    let metadata = std::fs::metadata(path).map_err(|error| format!("opening {source}: {error}"))?;
    if metadata.len() > ASSET_MAX {
        return Err(format!("{source} is larger than {ASSET_MAX} bytes"));
    }
    std::fs::read(path).map_err(|error| format!("reading {source}: {error}"))
}

/// Compare the downloaded bytes with the manifest's digest. Case is folded on the expected side only; the hex is
/// compared in full, so a manifest cannot be matched by a prefix.
fn verify_digest(bytes: &[u8], expected: &str) -> Result<String, String> {
    let actual = sha256_hex(bytes);
    if actual != expected.to_ascii_lowercase() {
        return Err(format!(
            "sha256 mismatch: manifest says {expected}, downloaded bytes hash to {actual}; the executable was not changed"
        ));
    }
    Ok(actual)
}

/// Replace `exe` with `bytes` in two renames: the running binary is renamed aside first (Windows allows renaming a
/// running image, not overwriting it), then the verified file is renamed into its place. If the second rename fails,
/// the first is undone and the original keeps running. The old image is removed best-effort: while the old process
/// is alive Windows refuses, so it may be left for the next update to clean.
fn replace_executable(exe: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let parent = exe
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = exe
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("not a file path: {}", exe.display()))?;
    let pid = std::process::id();
    let backup = parent.join(format!(".{name}.old-{pid}"));
    // A unique, exclusively-created staging file: a predictable name in a shared install directory could be
    // pre-created as a symlink by another local account. `create_new` refuses to follow an existing entry.
    static STAGE_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut created = None;
    for _ in 0..32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        let sequence = STAGE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let candidate = parent.join(format!(".{name}.new-{pid}-{sequence}-{:x}", nanos as u64));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                created = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("creating a staging file in {}: {error}", parent.display())),
        }
    }
    let Some((staging, mut file)) = created else {
        return Err(format!(
            "could not create a unique staging file in {}",
            parent.display()
        ));
    };
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&staging);
        return Err(format!("writing {}: {error}", staging.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o755));
    }
    drop(file);
    let _ = std::fs::remove_file(&backup);
    std::fs::rename(exe, &backup).map_err(|error| {
        let _ = std::fs::remove_file(&staging);
        format!("moving the current executable aside ({}): {error}", exe.display())
    })?;
    if let Err(error) = std::fs::rename(&staging, exe) {
        let _ = std::fs::rename(&backup, exe);
        let _ = std::fs::remove_file(&staging);
        return Err(format!("installing the new executable ({}): {error}", exe.display()));
    }
    let _ = std::fs::remove_file(&backup);
    Ok(backup)
}

/// The Ed25519 public key a native update manifest must be signed with. `FREEHAND_UPDATE_PUBKEY` (hex, 32 bytes)
/// overrides the built-in release key for development and tests; a manifest that does not verify is never installed.
pub const PUBKEY_ENV: &str = "FREEHAND_UPDATE_PUBKEY";
/// The release update public key (ed25519, 32 bytes hex): the same key the desktop updater ships with.
const RELEASE_UPDATE_PUBKEY_HEX: &str = "1f0c72e4eef3043f3f5e06ad983ab0fcdd25c7149ecb0d28a6e4e4ffac11b160";

fn update_pubkey() -> Result<String, String> {
    if let Some(key) = std::env::var(PUBKEY_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        return Ok(key);
    }
    if !RELEASE_UPDATE_PUBKEY_HEX.is_empty() {
        return Ok(RELEASE_UPDATE_PUBKEY_HEX.to_string());
    }
    Err("no update public key is configured; refusing to install an unverified update".to_string())
}

/// The Ed25519 signature of a manifest, stored beside it as `<manifest>.sig` in hex.
fn manifest_signature(manifest_source: &str) -> Result<String, String> {
    let source = format!("{manifest_source}.sig");
    let bytes = fetch_source(&source)
        .map_err(|error| format!("the update manifest signature could not be read ({error}); refusing to update"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{source} is not UTF-8 text"))?;
    let signature = text.trim().to_string();
    if signature.is_empty() {
        return Err(format!("{source} is empty; refusing to update"));
    }
    Ok(signature)
}

/// Hex decode of a plain hex string (either case); `None` when it is not an even run of hex digits.
fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.is_empty() || !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// Verify the manifest bytes against `signature_hex` with the Ed25519 public key `pubkey_hex`. Any failure refuses
/// the update before a single byte of the asset is fetched (F6, source review 2027-01-02).
fn verify_signature(manifest: &[u8], signature_hex: &str, pubkey_hex: &str) -> Result<(), String> {
    let signature = decode_hex(signature_hex).ok_or_else(|| "the update manifest signature is not hex".to_string())?;
    if signature.len() != 64 {
        return Err(format!(
            "the update manifest signature has {} bytes, expected 64",
            signature.len()
        ));
    }
    let key = decode_hex(pubkey_hex).ok_or_else(|| "the update public key is not hex".to_string())?;
    if key.len() != 32 {
        return Err(format!("the update public key has {} bytes, expected 32", key.len()));
    }
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &key)
        .verify(manifest, &signature)
        .map_err(|_| "the update manifest signature does not match: refusing to install this update".to_string())
}

/// The testable core: manifest text + the location it came from + the executable to replace.
fn apply_manifest(
    manifest_source: &str,
    manifest_text: &str,
    exe: &Path,
    candidates: &[String],
    pubkey_hex: &str,
) -> Result<String, String> {
    let signature = manifest_signature(manifest_source)?;
    verify_signature(manifest_text.as_bytes(), &signature, pubkey_hex)?;
    let assets = parse_manifest(manifest_text)?;
    let asset = select_asset(&assets, candidates)?;
    let location = asset_location(manifest_source, &asset.name)?;
    let bytes = fetch_source(&location)?;
    let digest = verify_digest(&bytes, &asset.sha256)?;
    replace_executable(exe, &bytes)?;
    Ok(format!(
        "installed {} ({} bytes, sha256 {digest}) over {}",
        asset.name,
        bytes.len(),
        exe.display()
    ))
}

fn run_native(source: &str) -> Result<i32, String> {
    let manifest = fetch_source(source)?;
    let text = String::from_utf8(manifest).map_err(|_| format!("{source} is not UTF-8 text"))?;
    let exe = std::env::current_exe().map_err(|error| format!("could not find this executable: {error}"))?;
    let candidates = platform_candidates();
    let pubkey = update_pubkey()?;
    let summary = apply_manifest(source, &text, &exe, &candidates, &pubkey)?;
    println!("Freehand {PRODUCT_VERSION}: {summary}");
    Ok(0)
}

/// The checkout this binary was compiled in, if that directory is still there. `CARGO_MANIFEST_DIR` points into a
/// temporary directory for a `cargo install` build (and is gone later), which is what distinguishes the two.
fn source_checkout() -> Option<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent()?.parent()?;
    root.join("Cargo.toml").is_file().then(|| root.to_path_buf())
}

/// `cmd_update`'s tail (`cli.cmd_update`): an installer that is not on `PATH` is reported and `1`, otherwise the
/// command runs and its own exit code is the answer.
fn execute(command: &[String]) -> Result<i32, String> {
    let program = command.first().ok_or("empty update command")?;
    if !Path::new(program).is_absolute() && which(program).is_none() {
        eprintln!(
            "Freehand was installed with {program}, which is not on PATH. Run: {}",
            command.join(" ")
        );
        return Ok(1);
    }
    println!("Freehand {}: {}", PRODUCT_VERSION, command.join(" "));
    let mut installer = Command::new(program);
    // The installer is a console program: keep it from opening a console window over the terminal or the shell.
    freehand_core::win::hide_console(&mut installer);
    let status = installer
        .args(&command[1..])
        .status()
        .map_err(|error| format!("running {program}: {error}"))?;
    Ok(status.code().unwrap_or(-1))
}

/// `shutil.which` (`cli._dir_bytes`) for one name: `PATH`, plus `PATHEXT` suffixes on Windows, where the installers are
/// `.exe`/`.cmd` shims.
pub(crate) fn which(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions = path_extensions();
    for directory in std::env::split_paths(&path) {
        for extension in &extensions {
            let candidate = directory.join(format!("{program}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn path_extensions() -> Vec<String> {
    let mut extensions = vec![String::new()];
    if cfg!(windows) {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        extensions.extend(pathext.split(';').filter(|part| !part.is_empty()).map(str::to_string));
    }
    extensions
}

#[cfg(test)]
mod tests;
