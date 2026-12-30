//! Web links in the terminal: the renderer marks the ones a click may open, the screen remembers the cells they
//! cover, and a click hands the address to the desktop (`tui.web_link`, `tui.open_url`, `tui.ScreenLog.link_at`,
//! 0.2.2).

use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

use regex::Regex;

/// The longest address the renderer marks as a link (`tui.web_link`).
pub const WEB_LINK_MAX: usize = 2000;

/// Where a link's words or its address were drawn, so the colour layer can style them differently while both are
/// clickable (`ui.Md._links`: `markdown.link` / `markdown.link_url`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkStyle {
    /// The words of the link: underlined, in the link colour.
    Label,
    /// The address after the words: dim, and clickable like the words.
    Address,
}

/// One clickable link on a drawn line: columns are display cells from the start of the frame line, end exclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkSpan {
    pub start: usize,
    pub end: usize,
    pub url: String,
    pub style: LinkStyle,
}

/// The addresses the renderer made links to (`tui.web_links`): a terminal hyperlink that came from a command's
/// output or the model's own text is not in here, and `link_at` ignores it.
static WEB_LINKS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn registry() -> &'static Mutex<HashSet<String>> {
    WEB_LINKS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// `tui.WEB`: an http(s) address with no whitespace or control characters.
fn web_pattern() -> &'static Regex {
    static WEB: OnceLock<Regex> = OnceLock::new();
    WEB.get_or_init(|| Regex::new(r"\Ahttps?://[^\s\x00-\x1f\x7f]+\z").expect("the web link pattern is valid"))
}

/// `tui.web_link`: whether *url* is one a click may open; notes that the renderer links to it.
pub fn web_link(url: &str) -> bool {
    if url.chars().count() > WEB_LINK_MAX || !web_pattern().is_match(url) {
        return false;
    }
    if let Ok(mut links) = registry().lock() {
        links.insert(url.to_string());
    }
    true
}

/// Whether the renderer made a link to *url* (`link_at` checks `m.group(1) in web_links`).
pub fn is_registered(url: &str) -> bool {
    registry().lock().map(|links| links.contains(url)).unwrap_or(false)
}

/// Wrap *text* in the full screen's link mark. The parameter before the address tells the colour layer which of
/// the two styles the words carry (`l` label, `u` address); the full screen strips the mark before drawing and
/// reads the address to open it on a click, exactly as upstream reads rich's OSC 8 hyperlinks.
pub fn marked(url: &str, style: LinkStyle, text: &str) -> String {
    let parameter = if style == LinkStyle::Address { "u" } else { "l" };
    format!("\x1b]8;{parameter};{url}\x07{text}\x1b]8;;\x07")
}

/// The marker the renderer wraps a link in (`tui.LINK` accepts any parameter before the address).
pub fn marker_pattern() -> &'static Regex {
    static LINK: OnceLock<Regex> = OnceLock::new();
    LINK.get_or_init(|| {
        Regex::new(r"\x1b\]8;([^;\x07\x1b]*);([^\x07\x1b]*)(?:\x07|\x1b\\)").expect("the link mark pattern is valid")
    })
}

/// `tui.LINK`'s URL group for a mark: the style parameter and the address.
pub fn parse_marker(parameter: &str, url: &str) -> Option<(String, LinkStyle)> {
    if url.is_empty() {
        return None;
    }
    let style = if parameter == "u" {
        LinkStyle::Address
    } else {
        LinkStyle::Label
    };
    Some((url.to_string(), style))
}

/// The platform rules `open_url` follows (`sys.platform` upstream).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenPlatform {
    Windows,
    Darwin,
    Linux,
}

impl OpenPlatform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            OpenPlatform::Windows
        } else if cfg!(target_os = "macos") {
            OpenPlatform::Darwin
        } else {
            OpenPlatform::Linux
        }
    }
}

/// `tui.open_url`: hand a web address to the desktop's browser; false where there is none to hand it to (over
/// ssh, without a display). Not a text browser in this terminal: without a display it never starts one.
pub fn open_url(url: &str) -> bool {
    open_url_with(
        url,
        OpenPlatform::current(),
        |name| std::env::var(name).ok(),
        which_on_path,
        spawn_opener,
    )
}

/// [`open_url`] with the platform, environment and process launch injected, so the rules are testable offline.
pub fn open_url_with(
    url: &str,
    platform: OpenPlatform,
    get: impl Fn(&str) -> Option<String>,
    which: impl Fn(&str) -> bool,
    mut spawn: impl FnMut(OpenPlatform, &str, &str) -> bool,
) -> bool {
    if !web_pattern().is_match(url) {
        return false;
    }
    if get("SSH_CONNECTION").is_some_and(|value| !value.is_empty())
        || get("SSH_TTY").is_some_and(|value| !value.is_empty())
    {
        return false;
    }
    match platform {
        OpenPlatform::Windows => spawn(platform, "", url),
        OpenPlatform::Darwin => {
            if !which("open") {
                return false;
            }
            spawn(platform, "open", url)
        }
        OpenPlatform::Linux => {
            if !which("xdg-open") {
                return false;
            }
            if !matches!(get("DISPLAY"), Some(ref value) if !value.is_empty())
                && !matches!(get("WAYLAND_DISPLAY"), Some(ref value) if !value.is_empty())
            {
                return false;
            }
            spawn(platform, "xdg-open", url)
        }
    }
}

fn which_on_path(program: &str) -> bool {
    if program.contains(['/', '\\']) {
        return Path::new(program).is_file();
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|directory| directory.join(program).is_file())
}

fn spawn_opener(platform: OpenPlatform, program: &str, url: &str) -> bool {
    match platform {
        OpenPlatform::Windows => freehand_core::win::shell_open(Path::new(url)).is_ok(),
        OpenPlatform::Darwin | OpenPlatform::Linux => {
            let mut command = Command::new(program);
            command
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            command.spawn().is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_without_space_or_controls_become_links() {
        assert!(web_link("https://x.dev/a"));
        assert!(web_pattern().is_match("http://127.0.0.1:8000/x?y=1"));
        assert!(!web_pattern().is_match("file:///etc/passwd"));
        assert!(!web_pattern().is_match("javascript:alert(1)"));
        assert!(!web_pattern().is_match("https://x.dev/a b"));
        assert!(!web_pattern().is_match("https://x.dev/a\n"));
        assert!(!web_link(&format!("https://x.dev/{}", "a".repeat(WEB_LINK_MAX))));
        assert!(is_registered("https://x.dev/a"));
        assert!(!is_registered("https://evil.example/x"));
    }

    #[test]
    fn open_url_obeys_ssh_and_the_desktop_rules() {
        let launch = |calls: &mut Vec<(OpenPlatform, String, String)>| {
            let mut record = Vec::new();
            let mut spawn = |platform, program: &str, url: &str| {
                record.push((platform, program.to_string(), url.to_string()));
                true
            };
            let mut run = |url: &str, platform, vars: Vec<(&str, &str)>, found: bool| {
                let get = |name: &str| {
                    vars.iter()
                        .find(|(key, _)| *key == name)
                        .map(|(_, value)| value.to_string())
                };
                open_url_with(url, platform, get, |_| found, &mut spawn)
            };
            assert!(run("https://x.dev/a", OpenPlatform::Darwin, vec![], true));
            for bad in [
                "file:///etc/passwd",
                "-a Calculator",
                "https://x.dev/a b",
                "javascript:alert(1)",
                "",
            ] {
                assert!(!run(bad, OpenPlatform::Darwin, vec![], true), "{bad}");
            }
            assert!(!run(
                "https://x.dev/a",
                OpenPlatform::Darwin,
                vec![("SSH_CONNECTION", "1.2.3.4 5 6.7.8.9 22")],
                true
            ));
            assert!(!run(
                "https://x.dev/a",
                OpenPlatform::Darwin,
                vec![("SSH_TTY", "/dev/pts/1")],
                true
            ));
            assert!(!run("https://x.dev/a", OpenPlatform::Linux, vec![], true));
            assert!(run(
                "https://x.dev/a",
                OpenPlatform::Linux,
                vec![("DISPLAY", ":0")],
                true
            ));
            assert!(run(
                "https://x.dev/a",
                OpenPlatform::Linux,
                vec![("WAYLAND_DISPLAY", "wayland-0")],
                true
            ));
            assert!(!run(
                "https://x.dev/a",
                OpenPlatform::Linux,
                vec![("DISPLAY", ":0")],
                false
            ));
            assert!(run("https://x.dev/a", OpenPlatform::Windows, vec![], false));
            *calls = record;
        };
        let mut calls = Vec::new();
        launch(&mut calls);
        assert_eq!(
            calls,
            vec![
                (OpenPlatform::Darwin, "open".to_string(), "https://x.dev/a".to_string()),
                (
                    OpenPlatform::Linux,
                    "xdg-open".to_string(),
                    "https://x.dev/a".to_string()
                ),
                (
                    OpenPlatform::Linux,
                    "xdg-open".to_string(),
                    "https://x.dev/a".to_string()
                ),
                (OpenPlatform::Windows, String::new(), "https://x.dev/a".to_string()),
            ]
        );
    }
}
