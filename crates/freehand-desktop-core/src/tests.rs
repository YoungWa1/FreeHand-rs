#[test]
fn a_release_with_a_signed_manifest_carries_its_urls() {
    let base = "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.1.5.44";
    let setup = format!("{base}/FreeHand_0.1.5.44_x64-setup.exe");
    let manifest = format!("{base}/update-manifest.json");
    let signature = format!("{base}/update-manifest.json.sig");
    let release = json!({
        "tag_name": "v0.1.5.44",
        "assets": [
            {"name": "FreeHand_0.1.5.44_x64-setup.exe", "browser_download_url": setup, "digest": "sha256:abc"},
            {"name": "update-manifest.json", "browser_download_url": manifest},
            {"name": "update-manifest.json.sig", "browser_download_url": signature},
        ],
    });
    let feed = feed_from_github_release(&release).expect("feed");
    assert_eq!(feed["manifest_url"], json!(manifest));
    assert_eq!(feed["manifest_sig_url"], json!(signature));
    // A release without the manifest assets stays an unsigned feed.
    let plain = json!({
        "tag_name": "v0.1.5.44",
        "assets": [{"name": "FreeHand_0.1.5.44_x64-setup.exe", "browser_download_url": setup, "digest": "sha256:abc"}],
    });
    let feed = feed_from_github_release(&plain).expect("feed");
    assert!(feed.get("manifest_url").is_none());
    assert_eq!(
        feed["size"], 0,
        "feeds from before asset sizes were mapped still deserialize as zero"
    );
}
use super::*;

fn uri(text: &str) -> url::Url {
    url::Url::parse(text).expect("url")
}

#[test]
fn navigation_is_limited_to_the_service_origin() {
    assert!(navigation_allowed(&uri("http://127.0.0.1:4321/?token=x"), 4321));
    assert!(navigation_allowed(&uri("http://127.0.0.1:4321/api/state"), 4321));
    assert!(navigation_allowed(&uri("http://localhost:4321/"), 4321));
    assert!(navigation_allowed(&uri("about:blank"), 4321));
    assert!(!navigation_allowed(&uri("http://127.0.0.1:9999/"), 4321));
    assert!(!navigation_allowed(&uri("http://localhost:9999/"), 4321));
    assert!(!navigation_allowed(&uri("https://example.com/"), 4321));
    assert!(!navigation_allowed(&uri("https://127.0.0.1:4321/"), 4321));
}

#[test]
fn a_loopback_address_with_a_token_is_accepted() {
    let url = service_url_from_line(r#"{"url":"http://127.0.0.1:5678/?token=abc"}"#).unwrap();
    assert_eq!(url, "http://127.0.0.1:5678/?token=abc");
}

#[test]
fn a_foreign_host_is_refused() {
    let error = service_url_from_line(r#"{"url":"http://example.com:5678/?token=abc"}"#).unwrap_err();
    assert!(error.contains("did not stay on this machine"), "{error}");
}

#[test]
fn an_address_without_a_token_is_refused() {
    let error = service_url_from_line(r#"{"url":"http://127.0.0.1:5678/"}"#).unwrap_err();
    assert!(error.contains("without a sign-in token"), "{error}");
    for tricky in [
        r#"{"url":"http://127.0.0.1:9@evil.com/?token=x"}"#,
        r#"{"url":"http://127.0.0.1:5678/?xtoken=x"}"#,
        r#"{"url":"http://127.0.0.1:5678/?token="}"#,
    ] {
        assert!(service_url_from_line(tricky).is_err(), "{tricky} must be refused");
    }
}

#[test]
fn an_empty_or_unreadable_line_is_a_sentence_not_a_url() {
    assert!(service_url_from_line("").unwrap_err().contains("printed no address"));
    let error = service_url_from_line("not json").unwrap_err();
    assert!(error.contains("unreadable address"), "{error}");
}

#[test]
fn split_service_url_reads_the_port_and_token() {
    assert_eq!(
        split_service_url("http://127.0.0.1:4321/?token=deadbeef"),
        Some((4321, "deadbeef".to_string()))
    );
    assert_eq!(split_service_url("http://127.0.0.1:4321/"), None);
    assert_eq!(split_service_url("https://127.0.0.1:4321/?token=x"), None);
}

#[test]
fn versions_compare_numerically_not_lexically() {
    assert!(version_newer("0.1.5.26", "0.1.5.25"));
    assert!(!version_newer("0.1.5.24", "0.1.5.25"));
    assert!(!version_newer("0.1.5.25", "0.1.5.25.0"));
    assert!(version_newer("0.1.10", "0.1.9"));
    assert!(!version_newer("0.1.6-rc.1", "0.1.5"));
    assert!(!version_newer("garbage", "0.1.5"));
}

#[test]
fn a_github_release_becomes_the_feed_shape_with_its_asset_digest() {
    let release = json!({
        "tag_name": "v0.9.1",
        "body": "Notes here.",
        "assets": [
            {"name": "freehand-rs-src-0.9.1.zip", "browser_download_url": "https://example.test/src.zip", "digest": "sha256:aaaa"},
            {"name": "FreeHand_0.9.1_x64-setup.exe", "browser_download_url": "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.9.1/FreeHand_0.9.1_x64-setup.exe", "digest": "sha256:0123456789abcdef", "size": 12931561}
        ]
    });
    let feed = feed_from_github_release(&release).expect("a tag and assets are enough");
    assert_eq!(feed["version"], "0.9.1");
    assert_eq!(feed["notes"], "Notes here.");
    assert_eq!(feed["sha256"], "0123456789abcdef");
    assert_eq!(feed["size"], 12931561, "the asset size drives download completion");
    if cfg!(windows) {
        assert!(feed["url"].as_str().unwrap().ends_with("FreeHand_0.9.1_x64-setup.exe"));
    }
    assert!(
        feed_from_github_release(&json!({"assets": []})).is_none(),
        "no tag_name is no update"
    );
    let zip_only = json!({
        "tag_name": "v0.9.2",
        "assets": [{"name": "freehand-rs-src-0.9.2.zip", "browser_download_url": "https://example.test/src.zip", "digest": "sha256:aaaa"}]
    });
    assert!(
        feed_from_github_release(&zip_only).is_none(),
        "a source zip is not a platform asset"
    );
}

#[test]
fn only_this_projects_release_assets_skip_the_unsigned_update_switch() {
    assert!(is_release_asset_url(
        "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.1.5.22/FreeHand_0.1.5.22_x64-setup.exe"
    ));
    assert!(!is_release_asset_url(
        "https://github.com/YoungWa1/FreeHand-rs/releases/download/../other/file.exe"
    ));
    assert!(!is_release_asset_url(
        "https://github.com/someone/FreeHand-rs/releases/download/v1/x.exe"
    ));
    assert!(!is_release_asset_url(
        "http://github.com/YoungWa1/FreeHand-rs/releases/download/v1/x.exe"
    ));
    assert!(!is_release_asset_url("https://example.test/FreeHand-setup.exe"));
}

#[test]
fn a_local_installer_must_live_in_an_allowed_folder_and_have_an_installer_extension() {
    let home = std::env::temp_dir().join(format!("freehand-dc-home-{}", std::process::id()));
    let temp = std::env::temp_dir().join(format!("freehand-dc-temp-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let installer = temp.join("FreeHand-setup.exe");
    let script = temp.join("payload.txt");
    let updates = home.join("updates");
    std::fs::create_dir_all(&updates).unwrap();
    let in_home = updates.join("update.exe");
    std::fs::write(&installer, b"stub").unwrap();
    std::fs::write(&script, b"stub").unwrap();
    std::fs::write(&in_home, b"stub").unwrap();
    assert!(installer_path_allowed(&installer, &home, &temp), "temp .exe is allowed");
    assert!(
        installer_path_allowed(&in_home, &home, &temp),
        "home/updates .exe is allowed"
    );
    let elsewhere = home.join("elsewhere.exe");
    std::fs::write(&elsewhere, b"stub").unwrap();
    assert!(
        !installer_path_allowed(&elsewhere, &home, &temp),
        "home root .exe is not an installer folder"
    );
    assert!(
        !installer_path_allowed(&script, &home, &temp),
        "non-installer extension refused"
    );
    assert!(
        !installer_path_allowed(&temp.join("missing.exe"), &home, &temp),
        "missing file refused"
    );
    assert!(
        !installer_path_allowed(Path::new("/etc/passwd"), &home, &temp),
        "outside roots refused"
    );
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn a_log_over_the_limit_is_rotated_once_and_small_logs_are_left_alone() {
    let dir = std::env::temp_dir().join(format!("freehand-dc-log-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("shell.log");
    std::fs::write(&log, b"small").unwrap();
    assert!(!rotate_log_if_big(&log, 1024));
    std::fs::write(&log, vec![b'x'; 2048]).unwrap();
    assert!(rotate_log_if_big(&log, 1024));
    assert!(!log.exists());
    assert_eq!(std::fs::metadata(dir.join("shell.log.1")).unwrap().len(), 2048);
    let _ = std::fs::remove_dir_all(&dir);
}
