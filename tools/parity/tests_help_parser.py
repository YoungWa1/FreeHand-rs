"""Unit tests for the help-screen command parser in ``tools/parity/cli.py``.

Run from the repository root with either interpreter:

    python tools/parity/tests_help_parser.py
    python -m unittest parity.tests_help_parser -v        # with tools/ on sys.path

The fixtures in ``help_fixtures/`` are real captures, not invented text:

* ``upstream-*.txt`` — `freehand 0.1.3` under the upstream Python tree, captured with
  ``python tools/parity/upstream_boot.py <cmd> --help``;
* ``rust-*.txt`` — the Rust port binary ``E:\\Agent\\fh-target\\debug\\freehand.exe <cmd> --help``.

They cover the shapes the old parser got wrong: ``--effort {none,low,medium,high,xhigh,max}`` in the usage
block of the root screen (its choices used to be reported as commands), argparse's wrapped usage words
(``back``, ``directory``, ``run``, ``windows``), the optional choices positional of ``login`` (services are not
subcommands), and the subcommand tables of the root, ``sessions`` and ``mcp`` screens. The Rust captures may be
from an older build than the one being fixed; these tests pin the parser, not the port's coverage, so they must
hold for either.
"""
from __future__ import annotations

import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
if str(HERE.parent) not in sys.path:
    sys.path.insert(0, str(HERE.parent))

from parity.cli import _help_commands  # noqa: E402

FIXTURES = HERE / "help_fixtures"
ROOT_COMMANDS = {
    "check", "doctor", "gc", "login", "logout", "mcp", "models", "sessions", "skills", "stats", "status",
    "trace", "update", "web",
}
NON_COMMAND_TOKENS = {
    # argparse choices that are values, not commands
    "none", "low", "medium", "high", "xhigh", "max",
    "openai-responses", "openai-chat", "anthropic", "copilot",
    "chatgpt", "vertex", "vertex-claude", "bedrock", "bedrock-openai", "azure", "azure-claude", "openai",
    # words argparse folds onto their own usage line when wrapping
    "back", "directory", "run", "windows", "session", "the",
}


def help_text(name: str) -> str:
    path = FIXTURES / f"{name}.txt"
    return path.read_text(encoding="utf-8-sig")


class RootScreenTest(unittest.TestCase):
    def test_upstream_root_lists_the_fourteen_commands(self) -> None:
        self.assertEqual(set(_help_commands(help_text("upstream-root"))), ROOT_COMMANDS)

    def test_rust_root_lists_the_fourteen_commands(self) -> None:
        self.assertEqual(set(_help_commands(help_text("rust-root"))), ROOT_COMMANDS)

    def test_option_choices_are_not_commands(self) -> None:
        commands = set(_help_commands(help_text("upstream-root")))
        self.assertFalse(commands & NON_COMMAND_TOKENS, commands & NON_COMMAND_TOKENS)


class SubcommandScreenTest(unittest.TestCase):
    def test_sessions_metavar_without_entries_is_still_a_command_table(self) -> None:
        # argparse prints `[{list,export,rm}] [id]` and no per-command help lines; the following `id`
        # positional is what proves the brace list is the command table.
        self.assertEqual(set(_help_commands(help_text("upstream-sessions"))), {"list", "export", "rm"})
        self.assertEqual(set(_help_commands(help_text("rust-sessions"))), {"list", "export", "rm"})

    def test_login_service_choices_are_not_commands(self) -> None:
        self.assertEqual(_help_commands(help_text("upstream-login")), [])
        self.assertEqual(_help_commands(help_text("rust-login")), [])

    def test_mcp_table_keeps_hidden_daemon_on_upstream(self) -> None:
        self.assertEqual(set(_help_commands(help_text("upstream-mcp"))),
                         {"list", "add", "remove", "_daemon", "tools", "call"})

    def test_mcp_table_on_the_old_port(self) -> None:
        # The 0.1.1 port had no `_daemon` action; the parser reports the five it does have.
        self.assertEqual(set(_help_commands(help_text("rust-mcp"))),
                         {"list", "add", "remove", "tools", "call"})


class WrappedUsageTest(unittest.TestCase):
    def test_wrapped_usage_words_are_not_commands(self) -> None:
        for name in ("upstream-root", "upstream-sessions", "upstream-login", "rust-root"):
            commands = set(_help_commands(help_text(name)))
            self.assertFalse(commands & {"back", "directory", "run", "windows"}, (name, commands))


if __name__ == "__main__":
    unittest.main(verbosity=2)
