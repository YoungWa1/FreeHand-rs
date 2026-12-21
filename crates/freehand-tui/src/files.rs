//! The project's files for `@` completion (`inputs.FileIndex`, `inputs.InputCompleter`).
//!
//! The source's rules, all observable in what the menu lists:
//!
//! * in a repository, `git ls-files -z -co --exclude-standard` (tracked and untracked, not ignored); otherwise a walk
//!   that skips hidden and dependency directories;
//! * generated files are left out even where nothing ignores them (`GENERATED`: caches, `node_modules/`, `.pyc`/`.pyo`,
//!   `.DS_Store`);
//! * at most `MAX_FILES` entries, refreshed at most every 15 seconds;
//! * `matches` ranks prefix-of-path, then prefix-of-name, then name substring, then path substring, then the letters
//!   in order; ties break on path length, then path text;
//! * ancestors appear as `dir/` entries, so `@src/` is askable as often as a file.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;

/// `inputs.MAX_FILES`.
pub const MAX_FILES: usize = 20_000;
/// `inputs.FileIndex.list`: the scan is reused for this long.
pub const REFRESH: Duration = Duration::from_secs(15);
/// `inputs.SKIP_DIRS` for the non-git walk.
pub const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
    "dist",
    "build",
    ".tox",
    ".next",
    "target",
];

/// `inputs.GENERATED`: written by tools, never by a person.
fn generated() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(^|/)(__pycache__|\.pytest_cache|\.mypy_cache|\.ruff_cache|node_modules)/|\.py[co]$|\.DS_Store$")
            .expect("the generated-file regex is valid")
    })
}

/// `inputs.FileIndex`: the project's files and the folders they are in.
#[derive(Debug)]
pub struct FileIndex {
    root: PathBuf,
    files: Vec<String>,
    dirs: Vec<String>,
    loaded: Option<Instant>,
}

impl FileIndex {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            files: Vec::new(),
            dirs: Vec::new(),
            loaded: None,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `list()`: refresh when the snapshot is older than 15 seconds, then answer the files.
    pub fn list(&mut self) -> &[String] {
        let stale = self.loaded.is_none_or(|loaded| loaded.elapsed() > REFRESH);
        if stale {
            self.files = self.scan();
            self.dirs = Self::dirs_of(&self.files);
            self.loaded = Some(Instant::now());
        }
        &self.files
    }

    /// `_scan()`: git first, then a walk. Best effort: no git, no permission, no folder all yield what was found.
    fn scan(&self) -> Vec<String> {
        if let Some(files) = self.git_files() {
            return files;
        }
        let mut found = Vec::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            if found.len() >= MAX_FILES {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    if !SKIP_DIRS.contains(&name.as_ref()) && !name.starts_with('.') {
                        stack.push(path);
                    }
                } else if meta.is_file() {
                    let Ok(rel) = path.strip_prefix(&self.root) else {
                        continue;
                    };
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    if !generated().is_match(&rel) {
                        found.push(rel);
                        if found.len() >= MAX_FILES {
                            break;
                        }
                    }
                }
            }
        }
        found.truncate(MAX_FILES);
        found
    }

    /// `git ls-files -z -co --exclude-standard`, with the source's five-second budget.
    fn git_files(&self) -> Option<Vec<String>> {
        let mut command = Command::new("git");
        command
            .args([
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "-z",
                "-co",
                "--exclude-standard",
            ])
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        freehand_core::win::hide_console(&mut command);
        let mut child = command.spawn().ok()?;
        // Drain stdout while the child runs (X E1): waiting for exit first deadlocked any repository whose
        // `git ls-files` output did not fit in the pipe buffer, so a large repo always hit the 5 s timeout.
        let stdout_pipe = child.stdout.take();
        let stdout_thread = std::thread::spawn(move || {
            use std::io::Read;
            let mut out = Vec::new();
            if let Some(mut stdout) = stdout_pipe {
                let _ = stdout.read_to_end(&mut out);
            }
            out
        });
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        let _ = stdout_thread.join();
                        return None;
                    }
                    break;
                }
                Ok(None) => {}
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_thread.join();
                    return None;
                }
            }
            if started.elapsed() > Duration::from_secs(5) {
                freehand_agent::bash::kill_tree(child.id());
                let _ = child.wait();
                let _ = stdout_thread.join();
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let out = stdout_thread.join().unwrap_or_default();
        let text = String::from_utf8_lossy(&out);
        let files: Vec<String> = text
            .split('\0')
            .filter(|file| !file.is_empty() && !generated().is_match(file))
            .take(MAX_FILES)
            .map(str::to_string)
            .collect();
        Some(files)
    }

    /// `dirs`: every ancestor of every file, as `src/`, `src/ui/`, ….
    fn dirs_of(files: &[String]) -> Vec<String> {
        let mut dirs = std::collections::BTreeSet::new();
        for file in files {
            for (index, _) in file.match_indices('/') {
                dirs.insert(format!("{}/", &file[..index]));
            }
        }
        dirs.into_iter().collect()
    }

    /// `matches(query, limit=30)`.
    pub fn matches(&mut self, query: &str, limit: usize) -> Vec<String> {
        let query = query.to_lowercase();
        let files = self.list().to_vec();
        let dirs = self.dirs.clone();
        // `sorted(scored)` in Python sorts by `(rank, len(path), path.lower())`; the original spelling is carried
        // along only to return it — the menu must show `Src/Readme.MD`, not the sort key.
        let mut scored: Vec<(u8, usize, String, String)> = Vec::new();
        for path in files.iter().chain(dirs.iter()) {
            if let Some(rank) = rank(path.trim_end_matches('/'), &query) {
                scored.push((rank, path.chars().count(), path.to_lowercase(), path.clone()));
            }
        }
        scored.sort();
        scored.into_iter().take(limit).map(|(_, _, _, path)| path).collect()
    }
}

/// `rank(path)`: 0 path prefix, 1 name prefix, 2 name substring, 3 path substring, 4 letters in order.
fn rank(path: &str, query: &str) -> Option<u8> {
    let path_lower = path.to_lowercase();
    let name = path_lower.rsplit('/').next().unwrap_or("").to_string();
    if path_lower.starts_with(query) {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    if name.contains(query) {
        return Some(2);
    }
    if path_lower.contains(query) {
        return Some(3);
    }
    let mut letters = path_lower.chars();
    if query.chars().all(|ch| letters.any(|other| other == ch)) {
        return Some(4);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("freehand-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn walk_skips_dependency_and_generated_files_and_lists_folders() {
        let dir = root("walk");
        std::fs::create_dir_all(dir.join("src/ui")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.join("src/ui/view.rs"), "").unwrap();
        std::fs::write(dir.join("node_modules/pkg/index.js"), "").unwrap();
        std::fs::write(dir.join("cached.pyc"), "").unwrap();
        std::fs::write(dir.join(".DS_Store"), "").unwrap();
        let mut index = FileIndex::new(dir.clone());
        let files = index.list().to_vec();
        assert!(files.contains(&"src/main.rs".to_string()));
        assert!(files.contains(&"src/ui/view.rs".to_string()));
        assert!(!files.iter().any(|f| f.contains("node_modules")));
        assert!(!files.iter().any(|f| f.ends_with(".pyc") || f.ends_with(".DS_Store")));
        let mut matches = index.matches("sr", 30);
        matches.sort();
        assert!(matches.contains(&"src/".to_string()));
        assert!(matches.contains(&"src/ui/".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ranking_is_prefix_then_name_then_substring_then_letters() {
        assert_eq!(rank("src/main.rs", "src/"), Some(0));
        assert_eq!(rank("src/main.rs", "main"), Some(1));
        assert_eq!(rank("src/main.rs", "ain"), Some(2));
        assert_eq!(rank("src/main.rs", "/ma"), Some(3));
        assert_eq!(rank("src/main.rs", "smr"), Some(4));
        assert_eq!(rank("src/main.rs", "zzz"), None);
    }

    #[test]
    fn matches_are_limited_and_keep_the_original_spelling() {
        let dir = root("matches");
        std::fs::create_dir_all(dir.join("Src")).unwrap();
        std::fs::write(dir.join("Src/Readme.MD"), "").unwrap();
        let mut index = FileIndex::new(dir.clone());
        let found = index.matches("readme", 30);
        assert_eq!(found, vec!["Src/Readme.MD".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// One image file named in a message: its path and bytes.
#[derive(Debug, Clone)]
pub struct NamedImage {
    pub path: PathBuf,
    pub data: Vec<u8>,
}

/// `inputs.IMAGE_RE`. Rust's `regex` has no lookahead, so the unquoted branch **captures** the delimiter instead of
/// asserting it; the delimiter is put back by [`find_images`]. Recorded in `docs/18` L-22.
fn image_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)'([^']+?\.(?:png|jpe?g|gif|webp))'|"([^"]+?\.(?:png|jpe?g|gif|webp))"|((?:[^\s'"\\]|[\x{00a0}\x{202f}]|\\.)+\.(?:png|jpe?g|gif|webp))([\s,.;:)!?]|\z)"#
        )
        .expect("the image regex is valid")
    })
}

/// `inputs.find_images`: the images a message names, prepared through `attachments`, and a note for each one that
/// could not be attached. *remaining* is the number of slots left after pasted images (`attachments.IMAGES_MAX`).
///
/// The three spellings are the source's: single-quoted, double-quoted, and bare (a terminal escapes the spaces of a
/// dragged-in path but not the narrow no-break space macOS puts before AM/PM).
pub fn find_images(text: &str, cwd: &Path, max_bytes: usize, remaining: usize) -> (Vec<NamedImage>, Vec<String>) {
    use freehand_core::attachments;
    let mut images = Vec::new();
    let mut problems = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for captures in image_re().captures_iter(text) {
        let raw = captures
            .get(1)
            .or_else(|| captures.get(2))
            .or_else(|| captures.get(3))
            .map(|m| m.as_str())
            .unwrap_or_default();
        let shell_escaped = captures.get(3).is_some();
        let Some(path) = image_file(raw, cwd, shell_escaped) else {
            continue;
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        if images.len() >= remaining {
            problems.push(format!(
                "Only {} images can be attached per message.",
                attachments::IMAGES_MAX
            ));
            break;
        }
        let data = match attachments::read(&path) {
            Ok(data) => data,
            Err(error) => {
                problems.push(format!("{} was not attached ({error})", path.display()));
                continue;
            }
        };
        match attachments::prepare(&data, max_bytes) {
            Ok(data) => images.push(NamedImage { path, data }),
            Err(error) => problems.push(format!("{} was not attached ({error})", path.display())),
        }
    }
    (images, problems)
}

/// `inputs.existing`: the file named, relative to `cwd` unless absolute, with the two no-break spaces tried.
fn existing(raw: &str, cwd: &Path) -> Option<PathBuf> {
    let expanded = expand_user(raw);
    let path = Path::new(&expanded);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    if path.is_file() {
        return Some(path);
    }
    for (from, to) in [(" ", "\u{202f}"), ("\u{202f}", " ")] {
        let other = swap_before_meridiem(&path, from, to);
        if other != path && other.is_file() {
            return Some(other);
        }
    }
    None
}

/// `~` to the user's home, as `Path.expanduser()`.
fn expand_user(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return format!("{}{}", freehand_session::paths::home().to_string_lossy(), rest);
    }
    raw.to_string()
}

/// `re.sub(from + r"(?=[AP]M\.\w+$)", to, path)`: only the space immediately before `AM.`/`PM.` moves.
fn swap_before_meridiem(path: &Path, from: &str, to: &str) -> PathBuf {
    let text = path.to_string_lossy().into_owned();
    let Some(position) = text.rfind(from) else {
        return path.to_path_buf();
    };
    let after = &text[position + from.len()..];
    let meridiem = after
        .strip_prefix("AM")
        .or_else(|| after.strip_prefix("PM"))
        .is_some_and(|rest| rest.starts_with('.') && rest.len() > 1);
    if !meridiem {
        return path.to_path_buf();
    }
    let mut swapped = String::with_capacity(text.len());
    swapped.push_str(&text[..position]);
    swapped.push_str(to);
    swapped.push_str(after);
    PathBuf::from(swapped)
}

/// `inputs._image_file`: the literal name first; then a shell-escaped spelling; a Windows path is translated only on
/// Linux (the platform where `wslpath` exists).
fn image_file(raw: &str, cwd: &Path, shell_escaped: bool) -> Option<PathBuf> {
    if let Some(path) = existing(raw, cwd) {
        return Some(path);
    }
    if Path::new(raw).is_absolute() {
        #[cfg(target_os = "linux")]
        {
            let output = std::process::Command::new("wslpath")
                .args(["-a", "-u", raw])
                .output()
                .ok()?;
            if output.status.success() {
                let translated = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if Path::new(&translated).is_absolute() {
                    return existing(&translated, cwd);
                }
            }
        }
        return None;
    }
    if shell_escaped {
        let unescaped = unescape(raw);
        if unescaped != raw {
            return existing(&unescaped, cwd);
        }
    }
    None
}

/// `re.sub(r"\(.)", r"\1", raw)`.
fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
                continue;
            }
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod image_tests {
    use super::*;

    fn root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("freehand-images-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The smallest bytes the runtime's sniffing accepts as a PNG.
    fn png() -> Vec<u8> {
        let mut data = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        data.extend_from_slice(&[0, 0, 0, 13]);
        data.extend_from_slice(b"IHDR");
        data.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
        data
    }

    #[test]
    fn quoted_bare_and_escaped_paths_are_found_once() {
        let dir = root("find");
        std::fs::write(dir.join("a.png"), png()).unwrap();
        std::fs::write(dir.join("space name.png"), png()).unwrap();
        let (found, problems) = find_images(
            "look at a.png and 'space name.png' and a.png",
            &dir,
            4_000_000,
            freehand_core::attachments::IMAGES_MAX,
        );
        let names: Vec<String> = found
            .iter()
            .map(|image| image.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.png".to_string(), "space name.png".to_string()]);
        assert!(problems.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_oversized_or_invalid_file_is_reported_with_the_sources_words() {
        let dir = root("problems");
        std::fs::write(dir.join("big.png"), png()).unwrap();
        std::fs::write(dir.join("fake.png"), b"not an image").unwrap();
        let (found, problems) = find_images("big.png fake.png", &dir, 16, freehand_core::attachments::IMAGES_MAX);
        assert!(found.is_empty());
        assert_eq!(problems.len(), 2);
        assert!(problems[0].ends_with("was not attached (too large)"), "{problems:?}");
        assert!(
            problems[1].ends_with("was not attached (not a valid image)"),
            "{problems:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn named_images_respect_the_slots_left_and_the_attachment_limit() {
        let dir = root("slots");
        for index in 0..3 {
            std::fs::write(dir.join(format!("{index}.png")), png()).unwrap();
        }
        let (found, problems) = find_images("0.png 1.png 2.png", &dir, freehand_core::attachments::OUTPUT_MAX, 2);
        assert_eq!(found.len(), 2);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("8 images"), "{problems:?}");
        let (found, _) = find_images("0.png 1.png 2.png", &dir, freehand_core::attachments::OUTPUT_MAX, 1);
        assert_eq!(found.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
