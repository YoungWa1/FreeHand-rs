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
    if !url.starts_with("http://127.0.0.1:") {
        return Err(format!(
            "FreeHand-rs's local service did not stay on this machine: {url}"
        ));
    }
    if !url.contains("token=") {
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
    let parse = |text: &str| -> Vec<u64> {
        text.split('.')
            .map(|part| part.trim().parse::<u64>().unwrap_or(0))
            .collect()
    };
    let mut left = parse(candidate);
    let mut right = parse(current);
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
    let asset = assets
        .iter()
        .find(|asset| matches_platform(asset) && name(asset).contains("setup"))
        .or_else(|| assets.iter().find(matches_platform))
        .or_else(|| assets.first());
    let url = asset
        .and_then(|asset| asset.get("browser_download_url"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let sha256 = asset
        .and_then(|asset| asset.get("digest"))
        .and_then(Value::as_str)
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .unwrap_or_default();
    let notes = release.get("body").and_then(Value::as_str).unwrap_or_default();
    Some(json!({
        "version": version,
        "url": url,
        "notes": notes,
        "sha256": sha256,
        "source": "github",
    }))
}

/// Whether `url` is a download asset of this project's own GitHub releases.
pub fn is_release_asset_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix(&format!("https://github.com/{GITHUB_REPO}/releases/download/")) else {
        return false;
    };
    !rest.is_empty() && !rest.split('/').any(|segment| segment.is_empty() || segment == "..")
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
    inside(temp) || inside(home)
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
    }

    #[test]
    fn a_github_release_becomes_the_feed_shape_with_its_asset_digest() {
        let release = json!({
            "tag_name": "v0.9.1",
            "body": "Notes here.",
            "assets": [
                {"name": "freehand-rs-src-0.9.1.zip", "browser_download_url": "https://example.test/src.zip", "digest": "sha256:aaaa"},
                {"name": "FreeHand_0.9.1_x64-setup.exe", "browser_download_url": "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.9.1/FreeHand_0.9.1_x64-setup.exe", "digest": "sha256:0123456789abcdef"}
            ]
        });
        let feed = feed_from_github_release(&release).expect("a tag and assets are enough");
        assert_eq!(feed["version"], "0.9.1");
        assert_eq!(feed["notes"], "Notes here.");
        assert_eq!(feed["sha256"], "0123456789abcdef");
        if cfg!(windows) {
            assert!(feed["url"].as_str().unwrap().ends_with("FreeHand_0.9.1_x64-setup.exe"));
        }
        assert!(
            feed_from_github_release(&json!({"assets": []})).is_none(),
            "no tag_name is no update"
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
        let in_home = home.join("update.exe");
        std::fs::write(&installer, b"stub").unwrap();
        std::fs::write(&script, b"stub").unwrap();
        std::fs::write(&in_home, b"stub").unwrap();
        assert!(installer_path_allowed(&installer, &home, &temp), "temp .exe is allowed");
        assert!(installer_path_allowed(&in_home, &home, &temp), "home .exe is allowed");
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
