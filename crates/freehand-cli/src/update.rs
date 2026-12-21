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

/// The environment variable that turns on the native binary update.
pub const MANIFEST_ENV: &str = "FREEHAND_UPDATE_MANIFEST";
/// The largest asset the updater will fetch or unpack into memory (512 MiB).
const ASSET_MAX: u64 = 512 * 1024 * 1024;

/// `cli.DIST` `DIST`: the distribution name; the command and the package are called `freehand`.
const DIST: &str = "freehand-ai";
/// `cli.SOURCE` `SOURCE`: where `install.sh` builds it from.
const SOURCE: &str = "git+https://github.com/microsoft/FreeHand";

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
pub fn run() -> Result<i32, String> {
    if let Some(source) = manifest_from_env() {
        return run_native(&source);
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
        Plan::Command(command) => execute(&command),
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

/// The testable core: manifest text + the location it came from + the executable to replace.
fn apply_manifest(
    manifest_source: &str,
    manifest_text: &str,
    exe: &Path,
    candidates: &[String],
) -> Result<String, String> {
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
    let summary = apply_manifest(source, &text, &exe, &candidates)?;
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
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn scratch(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "freehand-update-{name}-{}-{serial}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `cli.cmd_web`: the uv receipt wins, with the same three words.
    #[test]
    fn a_uv_receipt_next_to_the_executable_chooses_uv_tool_upgrade() {
        let prefix = scratch("uv");
        std::fs::write(prefix.join("uv-receipt.toml"), "").unwrap();
        assert_eq!(
            installer_command(&prefix),
            Some(vec!["uv".into(), "tool".into(), "upgrade".into(), "freehand-ai".into()])
        );
        assert_eq!(
            plan_for(&prefix.join("freehand"), Some(PathBuf::from("ignored"))),
            Plan::Command(vec!["uv".into(), "tool".into(), "upgrade".into(), "freehand-ai".into()])
        );
        let _ = std::fs::remove_dir_all(&prefix);
    }

    /// `cli.cmd_web`: pipx is the second receipt.
    #[test]
    fn a_pipx_receipt_next_to_the_executable_chooses_pipx_upgrade() {
        let prefix = scratch("pipx");
        std::fs::write(prefix.join("pipx_metadata.json"), "{}").unwrap();
        assert_eq!(
            installer_command(&prefix),
            Some(vec!["pipx".into(), "upgrade".into(), "freehand-ai".into()])
        );
        let _ = std::fs::remove_dir_all(&prefix);
    }

    /// `cli.cmd_web`: uv beats pipx when both receipts are present, which is what the nested `if`s order.
    #[test]
    fn the_uv_receipt_is_checked_before_the_pipx_one() {
        let prefix = scratch("both");
        std::fs::write(prefix.join("uv-receipt.toml"), "").unwrap();
        std::fs::write(prefix.join("pipx_metadata.json"), "{}").unwrap();
        assert_eq!(installer_command(&prefix).unwrap()[0], "uv");
        let _ = std::fs::remove_dir_all(&prefix);
    }

    /// `cli.cmd_web`: no receipt means pip, with the force-reinstall that a Git URL install needs.
    #[test]
    fn a_build_without_a_receipt_or_checkout_falls_back_to_pip() {
        let prefix = scratch("pip");
        assert_eq!(installer_command(&prefix), None);
        assert_eq!(plan_for(&prefix.join("freehand"), None), Plan::Reinstall);
        assert_eq!(plan_for(&prefix.join("freehand-rs"), None), Plan::Reinstall);
        // The upstream pip recipe stays available for a foreign binary with no receipts and no checkout.
        assert_eq!(plan_for(&prefix.join("other-name"), None), Plan::Command(pip_command()));
        assert_eq!(pip_command()[0], "python");
        assert!(pip_command().contains(&"--force-reinstall".to_string()));
        let _ = std::fs::remove_dir_all(&prefix);
    }

    /// `cli._dir_bytes`: this test binary was built in the checkout, so `update` must say so.
    #[test]
    fn a_binary_built_in_the_checkout_reports_that_checkout() {
        let checkout = source_checkout().expect("the test binary is built from the workspace checkout");
        assert!(checkout.join("Cargo.toml").is_file());
        assert_eq!(engine_plan_without_receipts(), Plan::SourceCheckout(checkout));
    }

    /// The test binary lives in `CARGO_TARGET_DIR`, not in the checkout: the receipt probe there must find nothing.
    fn engine_plan_without_receipts() -> Plan {
        let exe = std::env::current_exe().unwrap();
        let prefix = exe.parent().unwrap();
        assert_eq!(installer_command(prefix), None);
        plan_for(&exe, source_checkout())
    }

    /// `cli._dir_bytes`: an installer that is not on `PATH` is a sentence on stderr and exit code `1`, not a panic.
    #[test]
    fn an_installer_that_is_not_on_path_is_reported_with_exit_1() {
        assert_eq!(
            execute(&["freehand-update-this-command-must-not-exist".to_string()]),
            Ok(1)
        );
    }

    // ---- native binary update (FREEHAND_UPDATE_MANIFEST) -----------------------------------------------------

    fn digest(bytes: &[u8]) -> String {
        freehand_core::hash::sha256_hex(bytes)
    }

    #[test]
    fn a_sha256sum_manifest_parses_comments_binary_markers_and_either_case() {
        let upper = "A".repeat(64);
        let lower = "b".repeat(64);
        let text =
            format!("# release 0.1.5.18\n\n{upper}  *freehand-x86_64-pc-windows-msvc.exe\n{lower} freehand.exe\n");
        let assets = parse_manifest(&text).expect("parses");
        assert_eq!(
            assets,
            vec![
                Asset {
                    sha256: "a".repeat(64),
                    name: "freehand-x86_64-pc-windows-msvc.exe".into()
                },
                Asset {
                    sha256: lower,
                    name: "freehand.exe".into()
                },
            ]
        );
    }

    #[test]
    fn a_malformed_manifest_names_the_line_instead_of_skipping_it() {
        let text = "not-a-digest  freehand.exe\n";
        let error = parse_manifest(text).expect_err("refuses");
        assert!(error.contains("line 1"), "{error}");
        assert!(error.contains("not `sha256  name`"), "{error}");
        assert!(parse_manifest("# only a comment\n")
            .expect_err("empty")
            .contains("names no assets"));
    }

    #[test]
    fn the_platform_triple_asset_is_preferred_and_the_bare_name_is_the_fallback() {
        assert_eq!(
            asset_candidates("windows", "x86_64", ".exe"),
            vec![
                "freehand-rs-x86_64-pc-windows-msvc.exe",
                "freehand-x86_64-pc-windows-msvc.exe",
                "freehand-rs.exe",
                "freehand.exe"
            ]
        );
        assert_eq!(
            asset_candidates("macos", "aarch64", ""),
            vec![
                "freehand-rs-aarch64-apple-darwin",
                "freehand-aarch64-apple-darwin",
                "freehand-rs",
                "freehand"
            ]
        );
        assert_eq!(
            asset_candidates("linux", "x86_64", ""),
            vec![
                "freehand-rs-x86_64-unknown-linux-gnu",
                "freehand-x86_64-unknown-linux-gnu",
                "freehand-rs",
                "freehand"
            ]
        );
        let assets = vec![Asset {
            sha256: "b".repeat(64),
            name: "freehand.exe".into(),
        }];
        let picked = select_asset(&assets, &asset_candidates("windows", "x86_64", ".exe")).expect("falls back");
        assert_eq!(picked.name, "freehand.exe");
        let error = select_asset(&assets, &asset_candidates("linux", "x86_64", "")).expect_err("no match");
        assert!(error.contains("freehand-x86_64-unknown-linux-gnu"), "{error}");
        assert!(error.contains("freehand"), "{error}");
    }

    #[test]
    fn assets_resolve_beside_the_manifest_url_or_file() {
        assert_eq!(
            asset_location("https://example.test/releases/0.1.5.18/SHA256SUMS", "freehand.exe").unwrap(),
            "https://example.test/releases/0.1.5.18/freehand.exe"
        );
        assert_eq!(
            Path::new(&asset_location("dir/SHA256SUMS", "freehand.exe").unwrap()),
            Path::new("dir").join("freehand.exe")
        );
        let bare = asset_location("SHA256SUMS", "freehand.exe").unwrap();
        let bare = Path::new(&bare);
        assert_eq!(bare.file_name(), Some(std::ffi::OsStr::new("freehand.exe")));
        assert!(bare
            .parent()
            .is_none_or(|parent| parent.as_os_str().is_empty() || parent == Path::new(".")));
    }

    #[test]
    fn a_native_update_never_fetches_over_plain_http() {
        let manifest = fetch_source("http://127.0.0.1:1/SHA256SUMS").unwrap_err();
        assert!(manifest.contains("require https://"), "{manifest}");
        let location = asset_location("http://127.0.0.1:1/SHA256SUMS", "freehand.exe").unwrap_err();
        assert!(
            location.contains("only fetch manifests and assets over https://"),
            "{location}"
        );
        let dir = scratch("local-manifest");
        let local = dir.join("SHA256SUMS");
        let resolved = asset_location(&local.to_string_lossy(), "freehand.exe").unwrap();
        assert_eq!(Path::new(&resolved), dir.join("freehand.exe"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_digest_that_does_not_match_is_refused_and_says_the_executable_was_not_changed() {
        let bytes = b"new binary bytes";
        assert_eq!(
            verify_digest(bytes, &digest(bytes).to_uppercase()).unwrap(),
            digest(bytes)
        );
        let error = verify_digest(bytes, &"0".repeat(64)).expect_err("mismatch");
        assert!(error.contains("sha256 mismatch"), "{error}");
        assert!(error.contains("was not changed"), "{error}");
    }

    #[test]
    fn a_verified_manifest_replaces_the_executable_and_leaves_no_leftovers() {
        let dir = scratch("native-ok");
        let exe = dir.join(if cfg!(windows) { "freehand.exe" } else { "freehand" });
        std::fs::write(&exe, b"old binary").unwrap();
        let new_bytes = b"new binary bytes";
        // The asset is a different file from the executable, or writing it would overwrite it.
        let asset_name = "freehand-new-asset";
        std::fs::write(dir.join(asset_name), new_bytes).unwrap();
        let manifest_path = dir.join("SHA256SUMS");
        std::fs::write(&manifest_path, format!("{}  {asset_name}\n", digest(new_bytes))).unwrap();

        let candidates = vec![asset_name.to_string()];
        let summary = apply_manifest(
            manifest_path.to_str().unwrap(),
            &std::fs::read_to_string(&manifest_path).unwrap(),
            &exe,
            &candidates,
        )
        .expect("installs");
        assert!(summary.contains("sha256"), "{summary}");
        assert_eq!(std::fs::read(&exe).unwrap(), new_bytes);
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names
                .iter()
                .all(|name| !name.contains(".new-") && !name.contains(".old-")),
            "no staging or backup files left: {names:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_manifest_with_the_wrong_digest_leaves_the_existing_binary_untouched() {
        let dir = scratch("native-bad");
        let exe = dir.join(if cfg!(windows) { "freehand.exe" } else { "freehand" });
        std::fs::write(&exe, b"old binary").unwrap();
        // The asset is a different file from the executable, or writing it would overwrite it.
        let asset_name = "freehand-new-asset";
        std::fs::write(dir.join(asset_name), b"tampered bytes").unwrap();
        let manifest_path = dir.join("SHA256SUMS");
        let good = format!("{}  {asset_name}\n", digest(b"the expected bytes"));
        std::fs::write(&manifest_path, &good).unwrap();

        let error = apply_manifest(manifest_path.to_str().unwrap(), &good, &exe, &[asset_name.to_string()])
            .expect_err("refuses a mismatch");
        assert!(error.contains("sha256 mismatch"), "{error}");
        assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".new-") || name.contains(".old-"))
            .collect();
        assert!(leftovers.is_empty(), "no staging files left: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
