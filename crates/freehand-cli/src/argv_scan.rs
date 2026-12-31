//! The hand-written walk over raw argv that runs before clap parses anything.
//!
//! Three callers inspect argv the way `cli.py` does before `argparse` runs: `first_message` lifts a bare opener out
//! of argv (`cli.first_message`), `version_requested` keeps `argparse`'s precedence for `--version` after an unknown
//! option (`cli.main`, and the synchronous fast path in `pre_runtime`), and `is_task_invocation` tells the routing
//! pool whether argv is a task rather than a subcommand. All three step over the same value options and `--resume`'s
//! optional session id, so the walk lives here once; each entry point only adds its own answer.

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};

/// `cli.first_message` `VALUE_OPTIONS`: the options whose next word is their value. The scan must step over that
/// word, or `freehand --model m "fix it"` would take `m` for the session's opener.
const VALUE_OPTIONS: &[&str] = &[
    "-p",
    "--print",
    "--model",
    "--effort",
    "--provider",
    "--api-base",
    "--api-key-env",
    "--harbor-root",
];

/// The word at the scanner's cursor.
enum Word<'a> {
    /// `--`: everything after it belongs to whatever command took the separator.
    Separator,
    /// An option word (leading `-`), kept as text for the callers that look for a specific flag.
    Option(Cow<'a, str>),
    /// A bare word: a candidate opener or subcommand.
    Bare(Cow<'a, str>),
}

/// A cursor walking argv left to right, with the subcommand test supplied by the caller (`first_message` and
/// `version_requested` take the visible command names; `is_task_invocation` asks clap, hidden subcommands included).
struct Scan<'a, T> {
    args: &'a [T],
    is_command: &'a dyn Fn(&str) -> bool,
    index: usize,
}

impl<'a, T: AsRef<OsStr>> Scan<'a, T> {
    fn new(args: &'a [T], is_command: &'a dyn Fn(&str) -> bool) -> Self {
        Scan {
            args,
            is_command,
            index: 0,
        }
    }

    /// The word at the cursor without moving it, or `None` at the end.
    fn word(&self) -> Option<Word<'a>> {
        let args: &'a [T] = self.args;
        let word: &'a T = args.get(self.index)?;
        let text = <T as AsRef<OsStr>>::as_ref(word).to_string_lossy();
        if text == "--" {
            Some(Word::Separator)
        } else if text.starts_with('-') {
            Some(Word::Option(text))
        } else {
            Some(Word::Bare(text))
        }
    }

    fn index(&self) -> usize {
        self.index
    }

    /// Step over the option word at the cursor. A value option's next word is its value, not a candidate flag or
    /// message. Membership in `VALUE_OPTIONS`, not a prefix test: `--model=m` is not in the set upstream either.
    /// `--resume`'s optional session id is skipped only when it cannot be a subcommand.
    fn step_option(&mut self) {
        let arg = <T as AsRef<OsStr>>::as_ref(&self.args[self.index])
            .to_string_lossy()
            .into_owned();
        self.index += if VALUE_OPTIONS.contains(&arg.as_str()) { 2 } else { 1 };
        if arg == "--resume" && self.index < self.args.len() {
            let next = <T as AsRef<OsStr>>::as_ref(&self.args[self.index]).to_string_lossy();
            if !next.starts_with('-') && !(self.is_command)(&next) {
                self.index += 1;
            }
        }
    }
}

/// `--version`, `-h/--help` and every parse error travel through clap; the scan keeps `argparse`'s precedence for
/// `--version` after an unknown option.
pub(crate) fn version_requested(argv: &[OsString], commands: &[String]) -> bool {
    let is_command = |word: &str| commands.iter().any(|command| command == word);
    let mut scan = Scan::new(argv, &is_command);
    while let Some(word) = scan.word() {
        match word {
            Word::Separator => return false,
            Word::Option(arg) => {
                let arg: &str = &arg;
                match arg {
                    "--help" | "-h" => return false,
                    "--version" => return true,
                    _ => scan.step_option(),
                }
            }
            // An opener was lifted by `first_message` before this scan; any later bare word is a value or a command
            // argument, never another top-level flag upstream would act on.
            Word::Bare(_) => return false,
        }
    }
    false
}

/// `cli.first_message` `first_message`: a first word that is not a subcommand is the interactive session's first
/// message, and is removed from argv (only that one word).
pub(super) fn first_message(argv: Vec<OsString>, commands: &[String]) -> (Vec<OsString>, Option<String>) {
    let is_command = |word: &str| commands.iter().any(|command| command == word);
    let mut scan = Scan::new(&argv, &is_command);
    let mut opener: Option<(usize, String)> = None;
    while let Some(word) = scan.word() {
        match word {
            // `cli.first_message`: everything after `--` belongs to whatever command took the `--`; scan nothing.
            Word::Separator => break,
            Word::Option(_) => scan.step_option(),
            Word::Bare(arg) => {
                // A subcommand takes the rest of argv; there is no opener to extract.
                if !is_command(arg.as_ref()) {
                    opener = Some((scan.index(), arg.into_owned()));
                }
                break;
            }
        }
    }
    match opener {
        Some((index, message)) => {
            let mut rest = argv;
            rest.remove(index);
            (rest, Some(message))
        }
        None => (argv, None),
    }
}

/// Whether the core CLI reads `args` (without argv[0]) as a task run — interactive, `-p`, or a bare opener — rather
/// than as a subcommand.
///
/// Global options may come before the subcommand (`--json sessions`), so the scan stops at the first word that is
/// not an option; value-taking options are stepped over exactly as `first_message` steps over them. `--resume`'s
/// optional session ID is skipped only when it cannot be a subcommand, the same way `first_message` treats it.
pub fn is_task_invocation(args: &[String]) -> bool {
    let is_command = |word: &str| crate::is_subcommand(word);
    let mut scan = Scan::new(args, &is_command);
    while let Some(word) = scan.word() {
        match word {
            Word::Separator => return true,
            Word::Option(arg) => {
                // A help/version request is not a task (C7): `--json --help` must reach the core CLI instead of
                // being stopped by a cooling-down routing pool. The next word of a value option is never reached here.
                if matches!(&*arg, "--help" | "-h" | "--version" | "-V") {
                    return false;
                }
                scan.step_option();
            }
            Word::Bare(arg) => return !is_command(arg.as_ref()),
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_names;

    /// One argv (without the program name) and the four answers the three scans must give for it.
    struct Case {
        argv: &'static [&'static str],
        rest: &'static [&'static str],
        opener: Option<&'static str>,
        version: bool,
        task: bool,
    }

    fn check(cases: &[Case]) {
        let commands = command_names();
        for case in cases {
            let words: Vec<String> = case.argv.iter().map(|word| (*word).to_string()).collect();
            let os: Vec<OsString> = case.argv.iter().map(OsString::from).collect();
            let (rest, opener) = first_message(os.clone(), &commands);
            assert_eq!(
                rest,
                case.rest.iter().map(OsString::from).collect::<Vec<_>>(),
                "first_message rest for {:?}",
                case.argv
            );
            assert_eq!(
                opener.as_deref(),
                case.opener,
                "first_message opener for {:?}",
                case.argv
            );
            assert_eq!(
                version_requested(&os, &commands),
                case.version,
                "version_requested for {:?}",
                case.argv
            );
            assert_eq!(
                is_task_invocation(&words),
                case.task,
                "is_task_invocation for {:?}",
                case.argv
            );
        }
    }

    #[test]
    fn bare_first_word_is_the_opener_unless_it_names_a_command() {
        check(&[
            Case {
                argv: &[],
                rest: &[],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["fix it"],
                rest: &[],
                opener: Some("fix it"),
                version: false,
                task: true,
            },
            Case {
                argv: &["help"],
                rest: &[],
                opener: Some("help"),
                version: false,
                task: true,
            },
            Case {
                argv: &["sessions"],
                rest: &["sessions"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["sessions", "--all"],
                rest: &["sessions", "--all"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["web", "--help"],
                rest: &["web", "--help"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["doctor", "--version"],
                rest: &["doctor", "--version"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["-c", "go on"],
                rest: &["-c"],
                opener: Some("go on"),
                version: false,
                task: true,
            },
            Case {
                argv: &["--json"],
                rest: &["--json"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["--json", "sessions"],
                rest: &["--json", "sessions"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["--json", "web", "--help"],
                rest: &["--json", "web", "--help"],
                opener: None,
                version: false,
                task: false,
            },
        ]);
    }

    #[test]
    fn value_options_step_over_their_value_in_any_order() {
        check(&[
            Case {
                argv: &["-p", "task"],
                rest: &["-p", "task"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["--print", "task"],
                rest: &["--print", "task"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["-p", "web"],
                rest: &["-p", "web"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["--model", "m", "fix it"],
                rest: &["--model", "m"],
                opener: Some("fix it"),
                version: false,
                task: true,
            },
            Case {
                argv: &["--model", "--version"],
                rest: &["--model", "--version"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["-p", "--version"],
                rest: &["-p", "--version"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["-p", "--help"],
                rest: &["-p", "--help"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["--effort", "high", "--provider", "anthropic", "fix it"],
                rest: &["--effort", "high", "--provider", "anthropic"],
                opener: Some("fix it"),
                version: false,
                task: true,
            },
            Case {
                argv: &["-c", "--json", "-c", "go"],
                rest: &["-c", "--json", "-c"],
                opener: Some("go"),
                version: false,
                task: true,
            },
            Case {
                argv: &["--model=m", "fix it"],
                rest: &["--model=m"],
                opener: Some("fix it"),
                version: false,
                task: true,
            },
            Case {
                argv: &["--model=m", "sessions"],
                rest: &["--model=m", "sessions"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["--provider", "anthropic", "sessions"],
                rest: &["--provider", "anthropic", "sessions"],
                opener: None,
                version: false,
                task: false,
            },
        ]);
    }

    #[test]
    fn resume_eats_an_optional_id_only_when_it_is_not_a_command() {
        check(&[
            Case {
                argv: &["--resume"],
                rest: &["--resume"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["--resume", "2026"],
                rest: &["--resume", "2026"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["--resume", "sessions"],
                rest: &["--resume", "sessions"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["--resume", "abc", "sessions"],
                rest: &["--resume", "abc", "sessions"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["--json", "--resume", "abc", "sessions"],
                rest: &["--json", "--resume", "abc", "sessions"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["--resume", "--version"],
                rest: &["--resume", "--version"],
                opener: None,
                version: true,
                task: false,
            },
            Case {
                argv: &["--resume", "abc", "--version"],
                rest: &["--resume", "abc", "--version"],
                opener: None,
                version: true,
                task: false,
            },
            Case {
                argv: &["--resume", "sessions", "--version"],
                rest: &["--resume", "sessions", "--version"],
                opener: None,
                version: false,
                task: false,
            },
        ]);
    }

    #[test]
    fn version_help_and_separator_follow_upstream_precedence() {
        check(&[
            Case {
                argv: &["--version"],
                rest: &["--version"],
                opener: None,
                version: true,
                task: false,
            },
            Case {
                argv: &["-V"],
                rest: &["-V"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["--days", "--version"],
                rest: &["--days", "--version"],
                opener: None,
                version: true,
                task: false,
            },
            Case {
                argv: &["--help", "--version"],
                rest: &["--help", "--version"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["-h", "--version"],
                rest: &["-h", "--version"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["--json", "-h"],
                rest: &["--json", "-h"],
                opener: None,
                version: false,
                task: false,
            },
            Case {
                argv: &["--", "--version"],
                rest: &["--", "--version"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["--", "fix it"],
                rest: &["--", "fix it"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["--"],
                rest: &["--"],
                opener: None,
                version: false,
                task: true,
            },
        ]);
    }

    #[test]
    fn flags_are_case_sensitive_and_unknown_flags_step_one_word() {
        check(&[
            Case {
                argv: &["--Version"],
                rest: &["--Version"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["-v"],
                rest: &["-v"],
                opener: None,
                version: false,
                task: true,
            },
            Case {
                argv: &["--unknown", "fix it"],
                rest: &["--unknown"],
                opener: Some("fix it"),
                version: false,
                task: true,
            },
            Case {
                argv: &["--MODEL", "m", "fix it"],
                rest: &["--MODEL", "fix it"],
                opener: Some("m"),
                version: false,
                task: true,
            },
        ]);
    }
}
