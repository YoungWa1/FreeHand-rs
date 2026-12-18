//! Pure logic of the FreeHand desktop shell: the pieces that do not need a Tauri window handle.
//!
//! `desktop/src-tauri` keeps only the glue (WebView2, IPC commands, dialogs, process launching); the decisions that
//! are worth testing — which navigation is allowed, how a GitHub release becomes an update feed, which installer
//! path may run, how versions compare — live here so `cargo test -p freehand-desktop-core` runs them on any host.
//! `docs/28-optimization-opportunities.md` §4.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// The GitHub project whose latest release "Check for Updates" reads by default.
pub const GITHUB_REPO: &str = "YoungWa1/FreeHand-rs";

mod update_signature;
pub use update_signature::*;

/// Extensions the shell will hand to the OS as an installer.
pub const INSTALLER_EXTENSIONS: [&str; 6] = ["exe", "msi", "dmg", "pkg", "deb", "appimage"];

/// The one line `freehand web --background` prints: `{"url": "http://127.0.0.1:<port>/?token=…"}`.
///
/// The three checks are the upstream Electron shell's: the service must be on loopback, must carry a token, and a
/// line that is not JSON is an installation problem rather than a URL. Returning a sentence instead of panicking is
/// what lets `main` show it in a dialog: a GUI process that unwinds here dies without telling the person anything.
pub fn service_url_from_line(line: &str) -> Result<String, String> {
    if line.is_empty() {
        return Err("FreeHand-rs's local service printed no address. Reinstall FreeHand-rs.".to_string());
    }
    let value: Value = serde_json::from_str(line)
        .map_err(|error| format!("FreeHand-rs's local service printed an unreadable address ({error}): {line}"))?;
    let url = value["url"].as_str().unwrap_or_default();
    // Parse instead of prefix matching (X A4): `http://127.0.0.1:9@evil.com/?token=x` starts with the loopback prefix
    // and contains `token=`, yet points at another host.
    let parsed =
        url::Url::parse(url).map_err(|_| format!("FreeHand-rs's local service did not stay on this machine: {url}"))?;
    let loopback = parsed.scheme() == "http"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none();
    if !loopback {
        return Err(format!(
            "FreeHand-rs's local service did not stay on this machine: {url}"
        ));
    }
    if !parsed
        .query_pairs()
        .any(|(key, value)| key == "token" && !value.is_empty())
    {
        return Err(format!(
            "FreeHand-rs's local service printed an address without a sign-in token: {url}"
        ));
    }
    Ok(url.to_string())
}

/// Whether the main window may navigate to `target`.
///
/// The capability file grants the IPC bridge to `http://127.0.0.1:*`, i.e. to any loopback port. That is wider than
/// this app needs: the page the shell loads is the local service's, nothing else on loopback should inherit the
/// bridge. The guard holds the window to the service's own origin (and the blank document the webview starts from);
/// any other main-frame navigation (a redirect, a stray link) is cancelled before the page can load. Sub-frames
/// (the HTML preview iframe on its own random port) are not main-frame navigations and are not seen here.
pub fn navigation_allowed(target: &url::Url, service_port: u16) -> bool {
    if target.as_str() == "about:blank" {
        return true;
    }
    target.scheme() == "http"
        && matches!(target.host_str(), Some("127.0.0.1") | Some("localhost"))
        && target.port() == Some(service_port)
}

/// `127.0.0.1:<port>/?token=…` → (port, token).
pub fn split_service_url(url: &str) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    let (port, tail) = rest.split_once('/')?;
    let token = tail.split("token=").nth(1)?.split('&').next()?.to_string();
    Some((port.parse().ok()?, token))
}

/// Compare dotted versions numerically; a missing segment is `0`, so `0.1.4` == `0.1.4.0`.
pub fn version_newer(candidate: &str, current: &str) -> bool {
    // Any non-numeric segment (a prerelease like `0.1.6-rc.1`, a `v` prefix that was not stripped) makes the
    // version unparsable rather than silently zero (X A8).
    let parse = |text: &str| -> Option<Vec<u64>> {
        text.split('.')
            .map(|part| part.trim().parse::<u64>().ok())
            .collect::<Option<Vec<u64>>>()
    };
    let (Some(mut left), Some(mut right)) = (parse(candidate), parse(current)) else {
        return false;
    };
    let width = left.len().max(right.len());
    left.resize(width, 0);
    right.resize(width, 0);
    left > right
}

/// Translate a GitHub release object into this shell's feed shape.
///
/// `version` comes from `tag_name` with the leading `v` removed; `url` and `sha256` from the asset for this platform
/// (Windows: the `*setup.exe`, else any `.exe`; elsewhere `.dmg`/`.pkg`/`.deb`/`.AppImage`), using the asset's own
/// `digest` (`sha256:<hex>`) when GitHub reports one; `notes` is the release body.
pub fn feed_from_github_release(release: &Value) -> Option<Value> {
    let tag = release.get("tag_name").and_then(Value::as_str)?;
    let version = tag.trim_start_matches('v');
    if version.is_empty() {
        return None;
    }
    let assets = release
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let name = |asset: &&Value| {
        asset
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let wanted: &[&str] = if cfg!(windows) {
        &[".exe"]
    } else if cfg!(target_os = "macos") {
        &[".dmg", ".pkg"]
    } else {
        &[".appimage", ".deb"]
    };
    let matches_platform = |asset: &&Value| {
        let lower = name(asset);
        wanted.iter().any(|suffix| lower.ends_with(suffix))
    };
    // No platform asset means no update (X A5): falling back to `assets.first()` handed the caller a source zip with
    // an empty sha256, which the verify step then had nothing to check against.
    let asset = assets
        .iter()
        .find(|asset| matches_platform(asset) && name(asset).contains("setup"))
        .or_else(|| assets.iter().find(matches_platform))?;
    let url = asset
        .get("browser_download_url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let sha256 = asset
        .get("digest")
        .and_then(Value::as_str)
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .unwrap_or_default();
    if url.is_empty() || sha256.is_empty() {
        return None;
    }
    let notes = release.get("body").and_then(Value::as_str).unwrap_or_default();
    // R2 (2026-12-18): the signed update manifest published beside the installer — `update-manifest.json` and its
    // detached ed25519 signature `update-manifest.json.sig` (hex). The shell verifies the signature before it
    // installs anything; a release without these assets stays an unsigned feed.
    let asset_url = |wanted: &str| {
        assets.iter().find_map(|asset| {
            (name(&asset) == wanted)
                .then(|| asset.get("browser_download_url").and_then(Value::as_str))
                .flatten()
                .filter(|url| !url.is_empty())
                .map(str::to_string)
        })
    };
    let mut feed = json!({
        "version": version,
        "url": url,
        "notes": notes,
        "sha256": sha256,
        // Asset byte count lets the downloader detect a finished transfer even if curl is slow to exit, and tells a
        // stalled TLS handshake apart from a resumable partial file.
        "size": asset.get("size").and_then(Value::as_u64).unwrap_or(0),
        "source": "github",
    });
    if let Some(manifest) = asset_url(crate::update_signature::MANIFEST_ASSET) {
        if let Some(signature) = asset_url(crate::update_signature::MANIFEST_SIG_ASSET) {
            feed["manifest_url"] = json!(manifest);
            feed["manifest_sig_url"] = json!(signature);
        }
    }
    Some(feed)
}

/// Whether `url` is a download asset of this project's own GitHub releases.
pub fn is_release_asset_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix(&format!("https://github.com/{GITHUB_REPO}/releases/download/")) else {
        return false;
    };
    // Decode once per segment before judging (X A13): `..%2f..` or `%2e%2e` slipped past the literal check.
    fn decode(segment: &str) -> Option<String> {
        let bytes = segment.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            match bytes[index] {
                b'%' if index + 2 < bytes.len() => {
                    let high = (bytes[index + 1] as char).to_digit(16)?;
                    let low = (bytes[index + 2] as char).to_digit(16)?;
                    out.push((high * 16 + low) as u8);
                    index += 3;
                }
                b'%' => return None,
                byte => {
                    out.push(byte);
                    index += 1;
                }
            }
        }
        String::from_utf8(out).ok()
    }
    !rest.is_empty()
        && rest.split('/').all(|segment| {
            if segment.is_empty() || segment.contains('\\') {
                return false;
            }
            match decode(segment) {
                Some(text) => {
                    !text.is_empty() && text != "." && text != ".." && !text.contains('/') && !text.contains('\\')
                }
                None => false,
            }
        })
}

/// Whether a local path is an installer the shell may run: an existing installer file inside FreeHand-rs's own home or
/// the temporary directory. The page supplies the path, so without this check any executable on the machine could be
/// started through `install_update`.
pub fn installer_path_allowed(path: &Path, home: &Path, temp: &Path) -> bool {
    let Ok(resolved) = path.canonicalize() else {
        return false;
    };
    if !resolved.is_file() {
        return false;
    }
    let extension = resolved
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !INSTALLER_EXTENSIONS.contains(&extension.as_str()) {
        return false;
    }
    let inside = |root: &Path| {
        root.canonicalize()
            .map(|root| resolved.starts_with(root))
            .unwrap_or(false)
    };
    // Installers live in `$FREEHAND_HOME/updates` (or the temp dir); the rest of the home tree, sessions included,
    // is not somewhere the page may point execution at (X A14).
    inside(temp) || inside(&home.join("updates"))
}

/// Rotate `path` to `path.1` once it grows past `max_bytes`; returns whether it rotated. Used for `shell.log`, which
/// used to grow without bound (`docs/28` §1.5).
pub fn rotate_log_if_big(path: &Path, max_bytes: u64) -> bool {
    let too_big = std::fs::metadata(path)
        .map(|meta| meta.len() > max_bytes)
        .unwrap_or(false);
    if !too_big {
        return false;
    }
    let mut backup = path.as_os_str().to_os_string();
    backup.push(".1");
    std::fs::rename(path, PathBuf::from(backup)).is_ok()
}

#[cfg(test)]
mod tests {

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
}
