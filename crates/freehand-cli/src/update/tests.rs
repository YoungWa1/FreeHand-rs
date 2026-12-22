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
