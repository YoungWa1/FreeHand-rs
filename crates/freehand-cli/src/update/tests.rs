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
/// A throwaway Ed25519 key pair plus the signature of `bytes` (both hex), for the signed-manifest tests.
fn signed_manifest(bytes: &[u8]) -> (String, String) {
    use ring::signature::KeyPair as _;
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).expect("key pair");
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("pkcs8");
    (hex_of(pair.public_key().as_ref()), hex_of(pair.sign(bytes).as_ref()))
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digest(bytes: &[u8]) -> String {
    freehand_core::hash::sha256_hex(bytes)
}

#[test]
fn a_sha256sum_manifest_parses_comments_binary_markers_and_either_case() {
    let upper = "A".repeat(64);
    let lower = "b".repeat(64);
    let text = format!("# release 0.1.5.18\n\n{upper}  *freehand-x86_64-pc-windows-msvc.exe\n{lower} freehand.exe\n");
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
    let manifest_text = format!("{}  {asset_name}\n", digest(new_bytes));
    std::fs::write(&manifest_path, &manifest_text).unwrap();
    let (pubkey, signature) = signed_manifest(manifest_text.as_bytes());
    std::fs::write(dir.join("SHA256SUMS.sig"), format!("{signature}\n")).unwrap();

    let candidates = vec![asset_name.to_string()];
    let summary = apply_manifest(
        manifest_path.to_str().unwrap(),
        &manifest_text,
        &exe,
        &candidates,
        &pubkey,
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
    let (pubkey, signature) = signed_manifest(good.as_bytes());
    std::fs::write(dir.join("SHA256SUMS.sig"), signature).unwrap();

    let error = apply_manifest(
        manifest_path.to_str().unwrap(),
        &good,
        &exe,
        &[asset_name.to_string()],
        &pubkey,
    )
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

#[test]
fn a_manifest_without_a_valid_signature_is_refused_before_any_download() {
    let dir = scratch("native-unsigned");
    let exe = dir.join(if cfg!(windows) { "freehand.exe" } else { "freehand" });
    std::fs::write(&exe, b"old binary").unwrap();
    let asset_name = "freehand-new-asset";
    std::fs::write(dir.join(asset_name), b"new bytes").unwrap();
    let manifest_path = dir.join("SHA256SUMS");
    let manifest_text = format!("{}  {asset_name}\n", digest(b"new bytes"));
    std::fs::write(&manifest_path, &manifest_text).unwrap();
    let (pubkey, signature) = signed_manifest(manifest_text.as_bytes());
    let candidates = [asset_name.to_string()];

    // No `.sig` beside the manifest: refused before anything is fetched or replaced.
    let error = apply_manifest(
        manifest_path.to_str().unwrap(),
        &manifest_text,
        &exe,
        &candidates,
        &pubkey,
    )
    .expect_err("a missing signature is refused");
    assert!(error.contains("signature could not be read"), "{error}");
    assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");

    // A signature made by a different key.
    std::fs::write(dir.join("SHA256SUMS.sig"), signature).unwrap();
    let (other_pubkey, _) = signed_manifest(b"something else");
    let error = apply_manifest(
        manifest_path.to_str().unwrap(),
        &manifest_text,
        &exe,
        &candidates,
        &other_pubkey,
    )
    .expect_err("a foreign signature is refused");
    assert!(error.contains("does not match"), "{error}");
    assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");

    // A tampered manifest carrying the original signature: the digest row is changed.
    let tampered = format!("{}  {asset_name}\n", digest(b"tampered bytes"));
    let error = apply_manifest(manifest_path.to_str().unwrap(), &tampered, &exe, &candidates, &pubkey)
        .expect_err("a tampered manifest is refused");
    assert!(error.contains("does not match"), "{error}");
    assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- 0.2.1: managed / pip_updates / tool_updates / auto_update ------------------------------------------------

#[test]
fn auto_update_needs_both_settings_true_and_a_newer_release() {
    use crate::updates::auto_update_target;
    fn settings(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        value.as_object().cloned().unwrap_or_default()
    }
    let none = serde_json::Map::new();
    assert!(
        !managed::allowed_with(&none),
        "absent settings mean automatic installation is off"
    );
    let off = settings(serde_json::json!({"auto_update": false}));
    assert!(!managed::allowed_with(&off));
    let check_off = settings(serde_json::json!({"update_check": false}));
    assert!(!managed::allowed_with(&check_off));
    // `is True` upstream: a non-boolean value is not permission.
    let wrong = settings(serde_json::json!({"auto_update": "yes"}));
    assert!(!managed::allowed_with(&wrong));
    let both = settings(serde_json::json!({"auto_update": true, "update_check": true}));
    assert!(managed::allowed_with(&both));
    // Opting in to auto_update alone is enough when update_check is absent (the check defaults on).
    let opt_in = settings(serde_json::json!({"auto_update": true}));
    assert!(managed::allowed_with(&opt_in));

    assert_eq!(
        auto_update_target("0.3.0", "0.2.1", true, true, false, false),
        Some("managed")
    );
    assert_eq!(
        auto_update_target("0.3.0", "0.2.1", false, true, true, false),
        Some("pip")
    );
    assert_eq!(auto_update_target("0.3.0", "0.2.1", false, false, true, false), None);
    assert_eq!(auto_update_target("0.3.0", "0.2.1", false, true, false, false), None);
    assert_eq!(auto_update_target("0.2.1", "0.2.1", true, true, true, false), None);
    assert_eq!(auto_update_target("0.2.0", "0.2.1", true, true, true, false), None);
    assert_eq!(
        auto_update_target("not a version", "0.2.1", true, true, true, false),
        None
    );
    // A native Rust build never starts pip/uv installers of the upstream Python package, whatever the settings say.
    assert_eq!(auto_update_target("0.3.0", "0.2.1", true, true, true, true), None);
    assert_eq!(auto_update_target("0.3.0", "0.2.1", false, true, true, true), None);
}

/// The Rust port's own builds (release package or workspace checkout) are native; an installer receipt / pip
/// fallback plan is not. This test binary is built from the checkout, so it is native too.
#[test]
fn release_and_checkout_builds_are_native_and_never_handled_to_pip_or_uv() {
    assert!(is_native_plan(&Plan::Reinstall));
    assert!(is_native_plan(&Plan::SourceCheckout(PathBuf::from("/checkout"))));
    assert!(!is_native_plan(&Plan::Command(pip_command())));
    assert!(
        is_native_build(),
        "the test binary is built from the workspace checkout, so it is a native build"
    );
    assert!(!has_update_path(), "a checkout has no PyPI update path of its own");
    assert_eq!(
        engine_plan_without_receipts(),
        Plan::SourceCheckout(source_checkout().unwrap())
    );
}

#[test]
fn the_pip_upgrade_command_names_the_distribution_without_a_git_url() {
    assert_eq!(
        pip_upgrade_command(),
        vec!["python", "-m", "pip", "install", "--upgrade", "freehand-ai"]
    );
}

#[test]
fn uv_tool_and_pipx_receipts_are_only_trusted_when_plain_and_unpinned() {
    let root = scratch("receipts");
    let uv_prefix = root.join("uv").join("freehand-ai");
    std::fs::create_dir_all(&uv_prefix).unwrap();
    std::fs::write(
        uv_prefix.join("uv-receipt.toml"),
        "[tool]\nrequirements = [{ name = \"freehand-ai\" }]\n",
    )
    .unwrap();
    assert_eq!(tool_updates::manager_in(&uv_prefix, "0.2.1"), Some("uv".to_string()));
    // A constraint or another requirement is not a plain install.
    std::fs::write(
        uv_prefix.join("uv-receipt.toml"),
        "[tool]\nrequirements = [{ name = \"freehand-ai\" }]\nconstraints = [{ name = \"x\" }]\n",
    )
    .unwrap();
    assert_eq!(tool_updates::manager_in(&uv_prefix, "0.2.1"), None);

    let pipx_prefix = root.join("pipx").join("freehand-ai");
    std::fs::create_dir_all(&pipx_prefix).unwrap();
    let metadata = serde_json::json!({"main_package": {
        "package": "freehand-ai",
        "package_or_url": "freehand-ai",
        "package_version": "0.2.1",
    }});
    std::fs::write(pipx_prefix.join("pipx_metadata.json"), metadata.to_string()).unwrap();
    assert_eq!(
        tool_updates::manager_in(&pipx_prefix, "0.2.1"),
        Some("pipx".to_string())
    );
    assert_eq!(tool_updates::manager_in(&pipx_prefix, "0.2.0"), None, "version differs");
    let pinned = serde_json::json!({"main_package": {
        "package": "freehand-ai",
        "package_or_url": "freehand-ai",
        "package_version": "0.2.1",
        "pinned": true,
    }});
    std::fs::write(pipx_prefix.join("pipx_metadata.json"), pinned.to_string()).unwrap();
    assert_eq!(
        tool_updates::manager_in(&pipx_prefix, "0.2.1"),
        None,
        "pinned is left alone"
    );
    // A prefix that is not named after the distribution is never adopted.
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    assert_eq!(tool_updates::manager_in(&other, "0.2.1"), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn pip_installations_are_recognised_by_their_installer_marker_only() {
    let root = scratch("pip-detection");
    std::fs::write(root.join("INSTALLER"), "pip\n").unwrap();
    std::fs::write(root.join("REQUESTED"), "").unwrap();
    assert_eq!(
        pip_updates::installation_at(&root, &root),
        Some((root.clone(), "pip".to_string()))
    );
    // A direct URL (checkout or pin) is never replaced by a PyPI wheel.
    std::fs::write(root.join("direct_url.json"), "{}").unwrap();
    assert_eq!(pip_updates::installation_at(&root, &root), None);
    std::fs::remove_file(root.join("direct_url.json")).unwrap();
    std::fs::write(root.join("INSTALLER"), "uv\n").unwrap();
    assert_eq!(pip_updates::installation_at(&root, &root), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_managed_build_is_a_numbered_build_under_freehand_versions_with_a_uv_link() {
    let root = scratch("managed");
    let versions = root.join(".freehand-versions");
    let build = versions.join("build.1");
    let prefix = build.join("tools").join("freehand-ai");
    let bin = prefix.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("freehand");
    std::fs::write(&exe, "").unwrap();
    assert_eq!(managed::layout_at(&exe), None, "no uv link yet");
    managed::link(&root.join("uv-real"), &build.join("uv")).unwrap();
    assert_eq!(managed::layout_at(&exe), Some(std::fs::canonicalize(&build).unwrap()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn rollback_accepts_only_a_previous_build_of_the_same_installation() {
    let root = scratch("rollback-target");
    let versions = root.join(".freehand-versions");
    let build = versions.join("build.1");
    let previous_build = versions.join("build.2");
    let previous = previous_build
        .join("tools")
        .join("freehand-ai")
        .join("bin")
        .join("freehand");
    std::fs::create_dir_all(previous.parent().unwrap()).unwrap();
    std::fs::write(&previous, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&previous, std::fs::Permissions::from_mode(0o755));
    }
    assert_eq!(
        managed::rollback_source(&build, &previous),
        Some(previous_build.clone())
    );
    // The same build is not a rollback target.
    let same = build.join("tools").join("freehand-ai").join("bin").join("freehand");
    std::fs::create_dir_all(same.parent().unwrap()).unwrap();
    std::fs::write(&same, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&same, std::fs::Permissions::from_mode(0o755));
    }
    assert_eq!(managed::rollback_source(&build, &same), None);
    // A path that is not a build launcher is refused.
    let odd = previous_build
        .join("tools")
        .join("freehand-ai")
        .join("bin")
        .join("other");
    std::fs::write(&odd, "").unwrap();
    assert_eq!(managed::rollback_source(&build, &odd), None);
    let _ = std::fs::remove_dir_all(&root);
}

// ---- 0.2.1 follow-up: bounded updater children and real site-packages layouts -------------------------------

#[test]
fn updater_children_are_captured_and_killed_at_their_deadline() {
    use std::time::{Duration, Instant};
    let mut quick = if cfg!(windows) {
        let mut command = freehand_core::win::command("cmd");
        command.args(["/C", "echo hello"]);
        command
    } else {
        let mut command = freehand_core::win::command("sh");
        command.args(["-c", "printf hello"]);
        command
    };
    let output = timeout::output(&mut quick, Duration::from_secs(5)).expect("the quick command completes");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("hello"));
    assert!(
        timeout::succeeded(&mut quick, Duration::from_secs(5)),
        "a second run still succeeds"
    );

    let mut slow = if cfg!(windows) {
        let mut command = freehand_core::win::command("cmd");
        command.args(["/C", "ping -n 30 127.0.0.1 > NUL"]);
        command
    } else {
        let mut command = freehand_core::win::command("sh");
        command.args(["-c", "sleep 30"]);
        command
    };
    let started = Instant::now();
    let error = timeout::output(&mut slow, Duration::from_millis(150)).expect_err("the slow command times out");
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut, "{error}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the child is killed at the deadline: {:?}",
        started.elapsed()
    );
}

#[test]
fn pip_install_in_lib_python_site_packages_is_found_from_bin_launcher() {
    let root = scratch("pip-unix-layout");
    let prefix = root.join("env");
    let exe = prefix.join("bin").join("freehand");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    let site = prefix.join("lib").join("python3.12").join("site-packages");
    std::fs::create_dir_all(site.join("freehand")).unwrap();
    std::fs::write(site.join("INSTALLER"), "pip\n").unwrap();
    std::fs::write(site.join("REQUESTED"), "").unwrap();
    assert_eq!(
        pip_updates::installation_for_exe_in(&exe, &[]),
        Some((site.clone(), "pip".to_string()))
    );
    // A direct-URL install is still refused in the real layout.
    std::fs::write(site.join("direct_url.json"), "{}").unwrap();
    assert_eq!(pip_updates::installation_for_exe_in(&exe, &[]), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn pip_install_in_lib_site_packages_is_found_from_scripts_launcher() {
    let root = scratch("pip-windows-layout");
    let prefix = root.join("Python313");
    let exe = prefix.join("Scripts").join("freehand.exe");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    let site = prefix.join("Lib").join("site-packages");
    std::fs::create_dir_all(site.join("freehand")).unwrap();
    std::fs::write(site.join("INSTALLER"), "pip\n").unwrap();
    std::fs::write(site.join("REQUESTED"), "").unwrap();
    assert_eq!(
        pip_updates::installation_for_exe_in(&exe, &[]),
        Some((site, "pip".to_string()))
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_uv_tool_finds_its_site_packages_under_the_tool_prefix() {
    let root = scratch("uv-tool-layout");
    let prefix = root.join("tools").join("freehand-ai");
    let exe = prefix.join("bin").join("freehand");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    let site = prefix.join("lib").join("python3.12").join("site-packages");
    std::fs::create_dir_all(site.join("freehand")).unwrap();
    std::fs::write(
        prefix.join("uv-receipt.toml"),
        "[tool]\nrequirements = [{ name = \"freehand-ai\" }]\n",
    )
    .unwrap();
    assert_eq!(
        pip_updates::installation_for_exe_in(&exe, &[]),
        Some((site, "uv".to_string()))
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn user_site_packages_follow_python_versions_and_platform_layouts() {
    let root = scratch("user-site-roots");
    let home = root.join("home");
    let appdata = root.join("AppData").join("Roaming");
    let unix_old = home.join(".local").join("lib").join("python3.11").join("site-packages");
    let unix_new = home.join(".local").join("lib").join("python3.13").join("site-packages");
    let windows_user = appdata.join("Python").join("Python313").join("site-packages");
    for dir in [&unix_old, &unix_new, &windows_user] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let roots = pip_updates::user_site_roots_in(&home, Some(&appdata), None);
    let position = |wanted: &PathBuf| roots.iter().position(|root| root == wanted);
    let old = position(&unix_old).expect("python3.11 user site");
    let new = position(&unix_new).expect("python3.13 user site");
    assert!(new < old, "the newest Python version comes first: {roots:?}");
    assert!(position(&windows_user).is_some(), "AppData user site: {roots:?}");

    // A launcher outside any prefix site-packages still finds the user-site installation.
    let exe = root.join("usr").join("bin").join("freehand");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    std::fs::create_dir_all(windows_user.join("freehand")).unwrap();
    std::fs::write(windows_user.join("INSTALLER"), "pip\n").unwrap();
    std::fs::write(windows_user.join("REQUESTED"), "").unwrap();
    assert_eq!(
        pip_updates::installation_for_exe_in(&exe, std::slice::from_ref(&windows_user)),
        Some((windows_user, "pip".to_string()))
    );
    let _ = std::fs::remove_dir_all(&root);
}
