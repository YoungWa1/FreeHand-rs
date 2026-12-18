#!/usr/bin/env python3
"""Mechanical self-checks for the FreeHand port.

Two independent audits of this repository found the same four classes of problem, and every one of them is
mechanically detectable. That is the whole point of this script: the checks I kept needing other people to run
should be a command I run before every commit.

1. doc claims that no longer match the tree (crate names, test counts, referenced paths, ledger size)
2. dead code: a public enum variant or exported function nothing references
3. computed-but-dropped data: a field the runtime normalises upstream and the Rust struct never carries
4. unwired modules: a module that exists and is tested but no production code calls

Run: python tools/selfcheck.py [--strict]
Exit code 1 in --strict mode when a check fails, so it can gate a commit.
"""

from __future__ import annotations

import hashlib
import os
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
CRATES = ROOT / "crates"

problems: list[str] = []
notes: list[str] = []


def fail(check: str, detail: str) -> None:
    problems.append(f"[{check}] {detail}")


def note(check: str, detail: str) -> None:
    notes.append(f"[{check}] {detail}")


# ----------------------------------------------------------------------------------------------------------------------
# 1. crate names in docs must exist


def workspace_members() -> set[str]:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    members = re.search(r"members\s*=\s*\[(.*?)\]", text, re.S)
    if not members:
        return set()
    names = set()
    for raw in re.findall(r'"([^"]+)"', members.group(1)):
        manifest = ROOT / raw / "Cargo.toml"
        if manifest.exists():
            found = re.search(r'^name\s*=\s*"([^"]+)"', manifest.read_text(encoding="utf-8"), re.M)
            if found:
                names.add(found.group(1))
    return names


# Crates the plan names but has not built yet. They are legitimate in a plan; what is not legitimate is a
# *command* that cannot run, so only commands and "landed" claims are checked.
PLANNED = {
    "freehand-session", "freehand-cli", "freehand-tui", "freehand-server", "freehand-workbench",
    "freehand-mcp", "freehand-hooks", "freehand-daemon", "freehand-runtime", "freehand-desktop",
    "freehand-ai", "freehand-rs",
}


def check_crate_names(members: set[str]) -> None:
    seen: set[str] = set()
    for doc in DOCS.glob("*.md"):
        text = doc.read_text(encoding="utf-8", errors="replace")
        for name in re.findall(r"cargo test -p ([a-z0-9-]+)", text):
            seen.add(name)
            if name not in members and name not in PLANNED:
                fail("crate-name", f"{doc.name}: `cargo test -p {name}` but no such crate")
    note("crate-name", f"{len(seen)} distinct crate names in commands, {len(members)} members")


# ----------------------------------------------------------------------------------------------------------------------
# 2. test counts written in docs must match the tree


def count_tests(crate_dir: Path) -> int:
    total = 0
    for path in list((crate_dir / "src").rglob("*.rs")) + list((crate_dir / "tests").rglob("*.rs")):
        text = path.read_text(encoding="utf-8", errors="replace")
        total += len(re.findall(r"#\[(?:tokio::)?test\]", text))
    return total


def check_test_counts(members: set[str]) -> None:
    actual = {}
    for crate in members:
        for path in CRATES.iterdir():
            manifest = path / "Cargo.toml"
            if manifest.exists() and f'name = "{crate}"' in manifest.read_text(encoding="utf-8"):
                actual[crate] = count_tests(path)
    note("test-count", "actual per crate: " + ", ".join(f"{k}={v}" for k, v in sorted(actual.items())))

    plan = (DOCS / "10-master-plan.md").read_text(encoding="utf-8")
    for crate, claimed in re.findall(r"`cargo test -p (freehand-[a-z-]+)`[^\n]*?\*\*(\d+)[^*]{0,12}测试", plan):
        if crate in actual and actual[crate] != int(claimed):
            fail("test-count", f"10-master-plan claims {claimed} tests for {crate}, tree has {actual[crate]}")
    # Both spellings the docs use: "**93 测试**" and "**212 passed**".
    for claimed in re.findall(r"\*\*(\d+) (?:测试|passed)\*\*", plan):
        if not any(actual[c] == int(claimed) for c in actual):
            fail("test-count", f"10-master-plan claims **{claimed}**, which matches no crate total")


# ----------------------------------------------------------------------------------------------------------------------
# 3. dead enum variants


def check_dead_variants() -> None:
    for path in list(CRATES.rglob("src/**/*.rs")):
        text = path.read_text(encoding="utf-8", errors="replace")
        for match in re.finditer(r"((?:#\[[^\n]*\]\s*)*)pub enum (\w+)\s*\{(.*?)\n\}", text, re.S):
            attrs, name, body = match.group(1), match.group(2), match.group(3)
            # clap's derive constructs a `Subcommand`/`Args` enum from argv at runtime; the generated code is not in
            # the source, so this textual check can never see those constructions.
            if "Subcommand" in attrs or "Args" in attrs:
                continue
            variants = re.findall(r"^\s{4}([A-Z]\w*)", body, re.M)
            for variant in variants:
                needle = f"{name}::{variant}"
                production = 0
                for other in CRATES.rglob("src/**/*.rs"):
                    if other == path:
                        continue
                    production += other.read_text(encoding="utf-8", errors="replace").count(needle)
                # A variant constructed as `Self::Variant` inside its own `impl` block is still constructed; the
                # textual `Type::Variant` count missed those and reported every enum built through `Self::` as dead.
                inside = len(re.findall(re.escape(needle), text)) + len(
                    re.findall(rf"\bSelf::{re.escape(variant)}\b", text)
                )
                tests = 0
                for other in CRATES.rglob("tests/**/*.rs"):
                    tests += other.read_text(encoding="utf-8", errors="replace").count(needle)
                if production == 0 and inside <= 1:
                    # Used only by tests is a design note, not a defect: the variant is part of a tested contract.
                    if tests:
                        note("test-only", f"{path.relative_to(ROOT)}: `{needle}` is only exercised by tests")
                    else:
                        fail("dead-code", f"{path.relative_to(ROOT)}: `{needle}` is never constructed")


# ----------------------------------------------------------------------------------------------------------------------
# 4. fields the runtime normalises must appear in the Rust reply structs

NORMALISED = ["incomplete_details", "refusal", "stop_reason", "model", "usage"]


def check_normalised_fields() -> None:
    send = CRATES / "freehand-providers" / "src" / "send.rs"
    if not send.exists():
        return
    text = send.read_text(encoding="utf-8", errors="replace")
    head = re.search(r"pub struct SendReply\s*\{(.*?)\n\}", text, re.S)
    if not head:
        fail("data-flow", "send.rs: SendReply not found")
        return
    body = head.group(1)
    for field in NORMALISED:
        if field not in body:
            fail("data-flow", f"send.rs: SendReply does not carry `{field}` from the normalised response")


# ----------------------------------------------------------------------------------------------------------------------
# 5. modules that are tested but never used in production


def check_unwired_modules() -> None:
    providers = CRATES / "freehand-providers" / "src"
    agent = CRATES / "freehand-agent" / "src"
    if not providers.exists() or not agent.exists():
        return
    production = "\n".join(
        p.read_text(encoding="utf-8", errors="replace") for p in list(providers.glob("*.rs")) + list(agent.glob("*.rs"))
    )
    for module in ("cleanup", "anthropic_cache", "calltrace"):
        if module not in production.replace(f"pub mod {module};", ""):
            fail("unwired", f"providers::{module} exists but no production code calls it")


# ----------------------------------------------------------------------------------------------------------------------
# 6. source references in the docs: the file must exist, the line must be in range, the symbol should be nearby


def upstream_root() -> Path | None:
    # `FREEHAND_UPSTREAM` wins, so a checkout that lives elsewhere (or a CI cache) needs no edit here.
    candidates = [Path(os.environ["FREEHAND_UPSTREAM"])] if os.environ.get("FREEHAND_UPSTREAM") else []
    for candidate in candidates + [
        # The baseline shipped with the repository: a clone can verify itself without any machine-local checkout.
        Path(__file__).resolve().parents[1] / "vendor" / "freehand-0.1.5",
        Path(r"E:\Agent\FreeHand-main\FreeHand-0.1.5"),
        Path(r"E:\Agent\FreeHand\FreeHand-0.1.5"),
        Path(r"E:\Agent\FreeHand"),
    ]:
        if (candidate / "src" / "freehand").exists():
            return candidate
    return None


def check_source_refs() -> None:
    root = upstream_root()
    if root is None:
        note("source-ref", "upstream checkout not found; line references unchecked")
        return
    # Only the package itself: .venv holds copies of several modules and would win the basename lookup.
    files: dict[str, Path] = {}
    for sub in ("src/freehand", "tests", "desktop", "scripts"):
        base = root / sub
        if base.exists():
            for p in base.rglob("*.py"):
                files.setdefault(p.name, p)
    drifted = 0
    total = 0
    for doc in DOCS.glob("*.md"):
        for lineno, line in enumerate(doc.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
            for name, first, last in re.findall(r"([\w\-]+\.py):(\d+)(?:-(\d+))?", line):
                total += 1
                path = files.get(name)
                if path is None:
                    fail("source-ref", f"{doc.name}:{lineno}: `{name}` does not exist upstream")
                    continue
                lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
                end = int(last or first)
                if end > len(lines) or int(first) < 1:
                    fail("source-ref", f"{doc.name}:{lineno}: `{name}:{first}-{end}` beyond the file ({len(lines)} lines)")
                    continue
                # The symbol quoted beside the reference should still be close to the cited line.
                quoted = [q for q in re.findall(r"`([A-Za-z_][A-Za-z0-9_]{2,})`", line) if q != name]
                if not quoted:
                    continue
                window = "\n".join(lines[max(0, int(first) - 81):min(len(lines), end + 80)])
                if not any(q in window for q in quoted):
                    drifted += 1
    note("source-ref", f"{total} source references checked, {drifted} with the quoted symbol outside +-80 lines")


# ----------------------------------------------------------------------------------------------------------------------
# 7. state files must be reached through the helpers, not by joining their names at the session root
#
# This exact mistake shipped once: meta.json was written to the session root while the runtime keeps it in
# .state/, which made a Python session un-resumable. Naming the paths in one place is what prevents a repeat.

STATE_NAMES = ("meta.json", "transcript.last_good.json", "last_error.txt")


def check_state_paths() -> None:
    for path in CRATES.rglob("src/**/*.rs"):
        text = path.read_text(encoding="utf-8", errors="replace")
        # Same exclusions as xtask/src/selfcheck.rs (X F13): helpers in lib.rs/paths.rs, test modules and an
        # explicit .join(".state") are all correct.
        if path.name in ("lib.rs", "paths.rs"):
            continue
        cut = text.find("#[cfg(test)]")
        production = text[:cut] if cut >= 0 else text
        for name in STATE_NAMES:
            pattern = r'join\(\s*"' + re.escape(name) + r'"\s*\)'
            for match in re.finditer(pattern, production):
                if production[: match.start()].rstrip().endswith('.join(".state").'):
                    continue
                line = production[: match.start()].count("\n") + 1
                fail("state-path", f"{path.relative_to(ROOT)}:{line}: joins {name} directly; use state_dir()/meta_path()")


# ----------------------------------------------------------------------------------------------------------------------
# 8. the upstream baseline must be the one everything was measured against


def check_upstream_lock() -> None:
    lock_path = ROOT / "UPSTREAM.lock"
    root = upstream_root()
    if root is None:
        note("upstream", "no baseline checkout; UPSTREAM.lock not checked")
        return
    if not lock_path.exists():
        fail("upstream", "UPSTREAM.lock is missing; run tools/upstream_lock.py to pin the baseline")
        return
    lock = json.loads(lock_path.read_text(encoding="utf-8"))
    base = root / "src" / "freehand"
    h = hashlib.sha256()
    count = 0
    for path in sorted(base.rglob("*.py")):
        data = path.read_bytes()
        rel = str(path.relative_to(base)).replace("\\", "/")
        h.update((rel + hashlib.sha256(data).hexdigest()).encode())
        count += 1
    if h.hexdigest() != lock.get("tree_sha256"):
        fail(
            "upstream",
            f"baseline changed since UPSTREAM.lock ({lock.get('files')} files then, {count} now): fixtures, "
            "doc line references and acceptance results all need re-checking",
        )
    else:
        note("upstream", f"baseline matches the lock ({lock.get('version')}, {count} files)")


# ----------------------------------------------------------------------------------------------------------------------
# 9. the vendored frontend must stay byte-identical to what upstream ships (A-M6-09)


def check_web_manifest() -> None:
    web = ROOT / "crates" / "freehand-server" / "web"
    manifest = web / "MANIFEST.json"
    if not manifest.exists():
        return  # not vendored yet
    data = json.loads(manifest.read_text(encoding="utf-8"))
    for row in data.get("files", []):
        path = web / row["path"]
        if not path.exists():
            fail("web", f"vendored file missing: {row['path']}")
            continue
        actual = hashlib.sha256(path.read_bytes()).hexdigest()
        if actual != row["sha256"]:
            fail(
                "web",
                f"{row['path']} differs from the manifest; after a registered local patch (patches/web-ui.json, "
                "docs/18 L-68) rebuild MANIFEST.json, otherwise the frontend must stay upstream-identical",
            )
    # Local edits to the vendored frontend are allowed only for the files registered in patches/web-ui.json; an
    # unregistered drift (or a registered file that no longer differs) is reported here before acceptance checks it.
    registry_path = ROOT / "patches" / "web-ui.json"
    patched: set[str] = set()
    if registry_path.is_file():
        try:
            patched = {str(name) for name in json.loads(registry_path.read_text(encoding="utf-8")).get("files", [])}
        except (OSError, ValueError) as exc:
            fail("web", f"patches/web-ui.json is unreadable: {exc}")
    vendor = ROOT / "vendor" / "freehand-0.1.5" / "src" / "freehand" / "web"
    if vendor.is_dir():
        for row in data.get("files", []):
            ours = web / row["path"]
            theirs = vendor / row["path"]
            if not ours.is_file() or not theirs.is_file():
                continue
            if hashlib.sha256(ours.read_bytes()).hexdigest() != hashlib.sha256(theirs.read_bytes()).hexdigest():
                if row["path"] not in patched:
                    fail("web", f"{row['path']} differs from upstream but is not registered in patches/web-ui.json")
            elif row["path"] in patched:
                fail("web", f"{row['path']} is registered in patches/web-ui.json but no longer differs from upstream; drop the registration and patch")
    suffix = f"; registered local patches: {', '.join(sorted(patched))}" if patched else ""
    note("web", f"{len(data.get('files', []))} vendored frontend files match the manifest{suffix}")


# ----------------------------------------------------------------------------------------------------------------------
# 10. a console program started from the GUI must not open a console window (ledger #152, #186)


# `win.rs` is the helper itself. `tui.rs`'s `stty` and `pty.rs`'s `openpty` sites only compile on Unix, where no console
# window exists; they are listed rather than matched because their `cfg` sits on the enclosing module/function.
# `commands.rs` has a `Command` of its own (a slash command), not a child process.
CONSOLE_SKIP = {"win.rs", "tui.rs", "pty.rs", "commands.rs"}


def check_console_windows() -> None:
    """Every `Command::new` in shipped code must suppress the child's console window.

    `Command::creation_flags` **assigns** rather than ORs (`std`'s `self.flags = flags`), so setting a second flag
    silently drops `CREATE_NO_WINDOW` — that is how the `bash` tool started flashing a console window per command
    again (ledger #152 regressed in #186). A site passes when a `hide_console`/`creation_flags`/
    `freehand_core::win::command` mention follows within 20 lines, or when it sits in a Unix-only `cfg` block.
    """
    files = list(CRATES.rglob("src/**/*.rs")) + list((ROOT / "desktop" / "src-tauri" / "src").rglob("*.rs"))
    for path in files:
        if path.name in CONSOLE_SKIP:
            continue
        # freehand-rs (freehand-extras) 是控制台子系统 CLI 包装器：子进程共享调用者控制台，不会在 GUI 窗口上弹窗，
        # 与 xtask/src/selfcheck.rs 的排除保持一致。
        if path.relative_to(ROOT).as_posix().startswith("crates/freehand-extras/"):
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        lines = text.splitlines()
        for match in re.finditer(r"Command::new\(", text):
            line = text[: match.start()].count("\n") + 1
            window = "\n".join(lines[max(0, line - 8) : line + 19])
            if any(
                marker in window
                for marker in (
                    "hide_console",
                    "creation_flags",
                    "freehand_core::win::command",
                    "#[cfg(unix",
                    "#[cfg(all(unix",
                    "#[cfg(target_os",
                )
            ):
                continue
            fail(
                "console-window",
                f"{path.relative_to(ROOT)}:{line}: Command::new without hide_console/creation_flags; the child "
                "would open a console window over the application",
            )


# ----------------------------------------------------------------------------------------------------------------------
# 11. the server must not keep a second builder for new-session configs (ledger #188)


def check_new_config_delegation() -> None:
    """`server::new_config` must delegate to `freehand_session::config::new_config_with`.

    Upstream has exactly one entry point (`session.new_config`). The port once had a hand-written skeleton beside the
    session crate's builder; the two drifted and every session created from the web lost its `api_base`, so its first
    turn answered `openai-chat needs api_base` (ledger #188). This check keeps that from happening again.
    """
    path = CRATES / "freehand-server" / "src" / "control" / "mod.rs"
    if not path.exists():
        return
    text = path.read_text(encoding="utf-8", errors="replace")
    start = text.find("pub fn new_config(")
    if start < 0:
        fail("new-config", "freehand-server/src/control/mod.rs has no `pub fn new_config`; it moved or was renamed")
        return
    end = text.find("\n}\n", start)
    body = text[start : end if end > start else len(text)]
    if "new_config_with" not in body:
        fail(
            "new-config",
            "freehand-server/src/control.rs::new_config does not call freehand_session::config::new_config_with; a "
            "second skeleton drifts from the session crate (ledger #188: web sessions lost api_base)",
        )


# ----------------------------------------------------------------------------------------------------------------------
# 8. 参考项目只读：不得把 freehand-rs-main 的代码移植进来


REFERENCE = Path(r"E:\Agent\freehand-rs-main\src")


def _long_logic_lines(root: Path) -> dict[str, list[str]]:
    """Non-comment, non-import lines long enough that an exact match is evidence, with the files they occur in."""
    out: dict[str, list[str]] = {}
    for path in root.rglob("*.rs"):
        try:
            text = path.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        for line in text.splitlines():
            value = line.strip()
            if len(value) < 60:
                continue
            if value.startswith(("//", "///", "use ", "pub use ", "#[", "#![")):
                continue
            if not any(ch.isalnum() for ch in value):
                continue
            out.setdefault(value, []).append(str(path.relative_to(root)))
    return out


def check_reference_copy() -> None:
    r"""`E:\Agent\freehand-rs-main` is a reference to read, never a source to transplant (需求方 2026-12-09).

    An exact match of a long logic line is strong evidence of copying. Lines that occur in three or more reference
    files are generic idioms and are ignored.
    """
    if not REFERENCE.is_dir():
        # Silence here is how this gate went unnoticed for weeks: a wrong path looked exactly like "nothing copied".
        note(
            "reference-copy",
            f"未执行：本机没有参考项目 {REFERENCE}（该检查只看本机副本，不代表已确认无移植）",
        )
        return
    reference = _long_logic_lines(REFERENCE)
    ours = _long_logic_lines(CRATES)
    copied = [
        (line, places, reference[line])
        for line, places in ours.items()
        if line in reference and len(reference[line]) <= 2
    ]
    if copied:
        fail(
            "reference-copy",
            f"{len(copied)} 行与本机参考项目逐字相同；参考项目只读、不得移植（见 AGENTS.md）。"
            f" 例：{copied[0][1][:2]} ↔ {copied[0][2][:2]}: {copied[0][0][:90]!r}",
        )
    else:
        note("reference-copy", "未发现与本机参考项目逐字相同的长逻辑行")




# ----------------------------------------------------------------------------------------------------------------------
# 10. source hygiene: no raw NUL bytes in Rust sources, README test-function count matches the tree


def check_no_nul_bytes() -> None:
    roots = [CRATES, ROOT / "desktop" / "src-tauri" / "src"]
    found = []
    for root in roots:
        if not root.exists():
            continue
        for path in root.rglob("*.rs"):
            if b"\x00" in path.read_bytes():
                found.append(str(path.relative_to(ROOT)))
    if found:
        fail("nul-bytes", "raw NUL byte in Rust source (write '\0' instead): " + ", ".join(found))
    else:
        note("nul-bytes", "no raw NUL bytes in Rust sources")


def check_markdown_controls() -> None:
    """No ASCII control characters (other than tab/newline/CR) in README.md, AGENTS.md or docs/**/*.md."""
    files = [ROOT / "README.md", ROOT / "AGENTS.md"]
    docs = ROOT / "docs"
    if docs.exists():
        files.extend(sorted(docs.rglob("*.md")))
    found = []
    for path in files:
        if not path.exists():
            continue
        hits = []
        line = 1
        for byte in path.read_bytes():
            if byte == 10:
                line += 1
            elif (byte <= 8 or byte in (11, 12) or 14 <= byte <= 31 or byte == 127) and len(hits) < 4:
                hits.append(f"line {line}: 0x{byte:02x}")
        if hits:
            found.append(f"{path.relative_to(ROOT)} ({', '.join(hits)})")
    if found:
        fail("markdown-controls", "ASCII control character in Markdown: " + ", ".join(found))
    else:
        note("markdown-controls", "no ASCII control characters in Markdown documents")


def count_test_attributes() -> int:
    total = 0
    for root in [CRATES, ROOT / "desktop" / "src-tauri" / "src"]:
        if not root.exists():
            continue
        for path in root.rglob("*.rs"):
            text = path.read_text(encoding="utf-8", errors="replace")
            total += len(re.findall(r"#\[(?:tokio::)?test(?:\s*\([^)]*\))?\]", text))
    return total


def check_readme_test_count() -> None:
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    match = re.search(r"`#\[test\]` 函数 ([\d,]+) 个", readme)
    if not match:
        fail("readme-test-count", "README.md does not state the test-function count")
        return
    claimed = int(match.group(1).replace(",", ""))
    actual = count_test_attributes()
    if claimed != actual:
        fail("readme-test-count", f"README claims {claimed} test functions, tree has {actual}")
    else:
        note("readme-test-count", f"README test-function count matches the tree: {actual}")


# ----------------------------------------------------------------------------------------------------------------------
# 11. Rust comments name upstream symbols, not drifting `file.py:line` references


def upstream_basenames() -> set[str]:
    root = upstream_root()
    if root is None:
        return set()
    names: set[str] = set()
    for sub in ("src/freehand", "tests", "desktop", "scripts"):
        base = root / sub
        if base.exists():
            for p in base.rglob("*.py"):
                names.add(p.name)
    return names


def check_no_upstream_line_refs() -> None:
    names = upstream_basenames()
    if not names:
        note("upstream-line-refs", "upstream checkout not found; Rust line references unchecked")
        return
    offenders = []
    for root in [CRATES, ROOT / "desktop" / "src-tauri" / "src"]:
        if not root.exists():
            continue
        for path in root.rglob("*.rs"):
            text = path.read_text(encoding="utf-8", errors="replace")
            for lineno, line in enumerate(text.splitlines(), 1):
                for name, number in re.findall(r"([\w\-]+\.py):(\d+)", line):
                    if name in names:
                        offenders.append(f"{path.relative_to(ROOT)}:{lineno}: {name}:{number}")
    if offenders:
        fail(
            "upstream-line-refs",
            f"{len(offenders)} drifting upstream line reference(s) in Rust sources; "
            f"use the symbol name (docs/27-upstream-symbol-map.md). 例：{offenders[0]}",
        )
    else:
        note("upstream-line-refs", "no upstream file.py:line references remain in Rust sources")
def main() -> int:
    members = workspace_members()
    if not members:
        print("could not read workspace members", file=sys.stderr)
        return 2
    check_crate_names(members)
    check_test_counts(members)
    check_dead_variants()
    check_normalised_fields()
    check_unwired_modules()
    check_source_refs()
    check_state_paths()
    check_console_windows()
    check_new_config_delegation()
    check_upstream_lock()
    check_web_manifest()
    check_reference_copy()
    check_no_nul_bytes()
    check_markdown_controls()
    check_readme_test_count()
    check_no_upstream_line_refs()

    if notes:
        print("notes:")
        for line in notes:
            print("  " + line)
    if problems:
        print("\nproblems:")
        for line in problems:
            print("  " + line)
        print(f"\n{len(problems)} problem(s)")
        return 1 if "--strict" in sys.argv else 0
    print("\nno problems found")
    return 0


if __name__ == "__main__":
    sys.exit(main())





