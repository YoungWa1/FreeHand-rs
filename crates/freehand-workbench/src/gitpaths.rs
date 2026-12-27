//! Git path arguments must fit `CreateProcessW` even after quoting and adding literal pathspecs.
//!
//! Ported from `gitpaths.py` (whole file, 35 lines). A Windows command line holds at most 32,767 characters, so a
//! `git checkout -- <paths>`, `git ls-tree -- <paths>` or `git check-attr -- <paths>` over a whole working folder does
//! not fit on one line there. The split happens on the same measured length the reference measures: the UTF-16 code
//! units of the *quoted* argument list (the command line Windows is given) plus one for the trailing NUL, so a batch
//! that fits here fits there, and one path too long on its own is an error the caller turns into its own message
//! (`gitpaths.TooLong`).

use std::fmt;

/// `gitpaths.LIMIT`: the `CreateProcessW` command-line limit in UTF-16 code units, or `None` where there is none.
pub const LIMIT: Option<usize> = if cfg!(windows) { Some(32_767) } else { None };
/// How many paths one batch holds where the platform has no length limit (`gitpaths.batches`: 200).
pub const CHUNK: usize = 200;
/// `gitpaths.TooLong`'s sentence: the same words the Python runtime says, because the page shows them.
pub const TOO_LONG: &str = "A path is too long for Git on Windows. Shorten the working or session folder path.";

/// A single path that does not fit a Windows command line on its own (`gitpaths.TooLong`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooLong;

impl fmt::Display for TooLong {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(TOO_LONG)
    }
}

impl std::error::Error for TooLong {}

/// One argument as `subprocess.list2cmdline` writes it (`msvcrt`'s backslash/quote rules).
fn quote_into(arg: &str, out: &mut String) {
    let need_quote = arg.is_empty() || arg.chars().any(|c| c == ' ' || c == '\t');
    if need_quote {
        out.push('"');
    }
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..backslashes * 2 {
                    out.push('\\');
                }
                backslashes = 0;
                out.push_str("\\\"");
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(c);
            }
        }
    }
    // The backslashes still pending close the argument: inside quotes each one is doubled, so the closing quote
    // cannot be read as an escaped quote.
    let pending = if need_quote { backslashes * 2 } else { backslashes };
    for _ in 0..pending {
        out.push('\\');
    }
    if need_quote {
        out.push('"');
    }
}

/// `gitpaths._units`: the UTF-16 code units `argv` takes on a Windows command line, plus the trailing NUL (or the
/// separator before one more argument).
pub fn units(argv: &[String]) -> usize {
    let mut text = String::new();
    for (index, arg) in argv.iter().enumerate() {
        if index > 0 {
            text.push(' ');
        }
        quote_into(arg, &mut text);
    }
    text.chars().map(char::len_utf16).sum::<usize>() + 1
}

/// `gitpaths.batches`: `paths` split so that `prefix` plus each group fits one `git` command line.
///
/// Without a platform limit the split is a plain 200 at a time. With one, a group ends when the next path would not
/// fit (the path's own quoted length, which includes the space before it) or when the group reaches 200 paths.
pub fn batches(prefix: &[String], paths: &[String]) -> Result<Vec<Vec<String>>, TooLong> {
    let Some(limit) = LIMIT else {
        return Ok(paths.chunks(CHUNK).map(<[String]>::to_vec).collect());
    };
    let used = units(prefix);
    // `available = LIMIT - _units(prefix)`: a prefix that alone is over the limit leaves no room for any path, and
    // the first path then raises TooLong, as Python's signed subtraction does.
    let available = limit.saturating_sub(used);
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut room = 0usize;
    for path in paths {
        let size = units(std::slice::from_ref(path));
        if used + size > limit {
            return Err(TooLong);
        }
        let last_len = groups.last().map(Vec::len).unwrap_or(0);
        if groups.is_empty() || size > room || last_len >= CHUNK {
            groups.push(Vec::new());
            room = available;
        }
        if let Some(group) = groups.last_mut() {
            group.push(path.clone());
        }
        room = room.saturating_sub(size);
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn a_quoted_argument_escapes_backslashes_and_quotes_as_windows_does() {
        // `subprocess.list2cmdline`: a space quotes the argument, and a `"` is escaped with a backslash.
        assert_eq!(units(&args(&["plain"])), "plain".len() + 1);
        assert_eq!(units(&args(&["a b"])), "\"a b\"".len() + 1);
        assert_eq!(units(&args(&["a\\\"b"])), "a\\\\\\\"b".len() + 1);
        // A trailing backslash of a quoted argument is doubled so it cannot escape the closing quote.
        assert_eq!(units(&args(&["a b\\"])), "\"a b\\\\\"".len() + 1);
    }

    #[test]
    fn lengths_are_counted_in_utf16_code_units() {
        // `list2cmdline(...).encode("utf-16-le") // 2`: an emoji is two units, not one character.
        assert_eq!(units(&args(&["\u{1F600}"])), 3);
    }

    #[test]
    fn batches_respect_the_platform_limit() {
        let prefix = args(&["git", "-c", "core.fsmonitor=false", "--git-dir=/tmp/x", "--"]);
        let paths: Vec<String> = (0..10).map(|index| format!("folder/file-{index:02}.txt")).collect();
        let groups = batches(&prefix, &paths).unwrap();
        assert_eq!(groups.concat(), paths, "every path lands in exactly one batch");
        if LIMIT.is_some() {
            for group in &groups {
                let mut argv = prefix.clone();
                argv.extend(group.iter().cloned());
                assert!(
                    units(&argv) <= LIMIT.unwrap(),
                    "a batch fits the command line: {group:?}"
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_now_and_then_split_keeps_each_group_within_the_limit() {
        // 32,767 units is the Windows command line, so a prefix of 32,700 leaves room for four short paths at most.
        let padding = "x".repeat(32_700);
        let prefix = args(&["git", "--git-dir", &padding]);
        let paths: Vec<String> = (0..8).map(|index| format!("file-{index}.txt")).collect();
        let groups = batches(&prefix, &paths).unwrap();
        assert!(groups.len() >= 2, "the limit splits the list: {groups:?}");
        assert_eq!(groups.concat(), paths);
        for group in &groups {
            let mut argv = prefix.clone();
            argv.extend(group.iter().cloned());
            assert!(units(&argv) <= LIMIT.unwrap());
        }
    }

    #[cfg(windows)]
    #[test]
    fn one_path_longer_than_the_command_line_is_refused() {
        let prefix = args(&["git", "checkout", "HEAD", "--"]);
        let paths = vec!["a".repeat(33_000)];
        assert_eq!(batches(&prefix, &paths), Err(TooLong));
        assert_eq!(TooLong.to_string(), TOO_LONG);
    }

    #[cfg(windows)]
    #[test]
    fn a_batch_holds_at_most_two_hundred_paths() {
        let prefix = args(&["git", "--"]);
        let paths: Vec<String> = (0..450).map(|index| format!("f{index}")).collect();
        let groups = batches(&prefix, &paths).unwrap();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].len(), 200);
        assert_eq!(groups[2].len(), 50);
    }

    #[cfg(not(windows))]
    #[test]
    fn without_a_limit_paths_are_split_two_hundred_at_a_time() {
        let prefix = args(&["git", "--"]);
        let paths: Vec<String> = (0..201).map(|index| format!("f{index}")).collect();
        let groups = batches(&prefix, &paths).unwrap();
        assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), vec![200, 1]);
    }
}
