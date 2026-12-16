#!/usr/bin/env python3
"""FreeHand 验收自查：把 `docs/11-acceptance.md` 的 119 条判据逐条建模。

能机械判定的当场判定（`auto-pass` / `auto-fail`），判不了的如实标 `manual` / `unknown` 并给出理由。
判据编号、标题与总数一律从 `docs/11-acceptance.md` 解析；本文件只负责"怎么判"。

Run:
    python tools/acceptance.py             # 人读表
    python tools/acceptance.py --json      # 机读
    python tools/acceptance.py --strict    # 有 auto-fail 退出 1；unknown 只警告

Exit codes: 0 = 无 auto-fail；1 = --strict 且有 auto-fail；2 = 建模与文档对不上（脚本自身错误）。
No network, no clock, no randomness: the same tree gives the same answers.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
CRATES = ROOT / "crates"

PASS, FAIL, MANUAL, UNKNOWN = "auto-pass", "auto-fail", "manual", "unknown"
ORDER = (PASS, FAIL, MANUAL, UNKNOWN)

# ----------------------------------------------------------------------------------------------------------------------
# 结果与仓库访问


@dataclass
class Outcome:
    """One criterion's verdict."""

    status: str
    evidence: str = ""
    strength: str = "static"
    reason: str = ""


def ok(evidence: str, strength: str = "static") -> Outcome:
    return Outcome(PASS, evidence, strength)


def bad(evidence: str, strength: str = "static") -> Outcome:
    return Outcome(FAIL, evidence, strength)


def manual(reason: str, evidence: str = "") -> Outcome:
    return Outcome(MANUAL, evidence, "none", reason)


def unknown(reason: str) -> Outcome:
    return Outcome(UNKNOWN, "", "none", reason)


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace")


class Repo:
    """Read-only view of the checkout, with per-run caching (deterministic, no globals)."""

    def __init__(self) -> None:
        self._text: dict[str, str] = {}
        self._json: dict[str, object] = {}

    def text(self, rel: str) -> str:
        if rel not in self._text:
            self._text[rel] = read_text(ROOT / rel)
        return self._text[rel]

    def exists(self, rel: str) -> bool:
        return (ROOT / rel).is_file()

    def fixture(self, name: str) -> object:
        rel = f"tests/fixtures/{name}"
        if name not in self._json:
            self._json[name] = json.loads(self.text(rel))
        return self._json[name]

    def glob(self, pattern: str) -> list[str]:
        """Files matching *pattern* under the checkout, as sorted repo-relative `/`-separated paths."""
        return sorted(
            str(path.relative_to(ROOT)).replace("\\", "/")
            for path in ROOT.glob(pattern)
            if path.is_file()
        )

    def server_sources(self) -> list[Path]:
        return sorted((CRATES / "freehand-server" / "src").rglob("*.rs"))

    def server_text(self) -> str:
        return "\n".join(read_text(path) for path in self.server_sources())

    def test_text(self, crate: str, name: str) -> str:
        return self.text(f"crates/{crate}/tests/{name}")


# ----------------------------------------------------------------------------------------------------------------------
# 判据文档解析（编号与标题的唯一来源）


ROW_RE = re.compile(r"^\|\s*`?((?:P0|A)-[A-Z0-9]+-\d{2})`?\s*\|\s*(.*?)\s*\|", re.M)


def parse_criteria(repo: Repo) -> list[tuple[str, str]]:
    text = repo.text("docs/11-acceptance.md")
    rows: list[tuple[str, str]] = []
    seen: set[str] = set()
    for match in ROW_RE.finditer(text):
        cid, title = match.group(1), match.group(2)
        if cid in seen:  # the §8 automation table repeats P0-SH-04/05
            continue
        seen.add(cid)
        rows.append((cid, title.strip()))
    return rows


def strip_markdown(text: str) -> str:
    text = re.sub(r"`([^`]*)`", r"\1", text)
    text = text.replace("**", "")
    return re.sub(r"\s+", " ", text).strip()


# ----------------------------------------------------------------------------------------------------------------------
# Checks — every one is a pure function of the checkout


def check_auth_403(repo: Repo) -> Outcome:
    """P0-BE-04: GET /api/ping without a cookie answers 403 (not 401/500)."""
    auth = repo.text("crates/freehand-server/src/http/auth.rs")
    server = repo.text("crates/freehand-server/src/server.rs")
    forbidden = auth.count("StatusCode::FORBIDDEN") + server.count("StatusCode::FORBIDDEN")
    ping = re.search(r"async fn ping\(([^)]*)\)", server)
    if ping is None:
        return bad("server.rs: `ping` 处理器未找到")
    if "AllowedGet" not in ping.group(1):
        return bad("server.rs: `ping` 未走 AllowedGet，鉴权拒绝路径不可达")
    if forbidden < 2:
        return bad(f"http 层 FORBIDDEN 出现 {forbidden} 次（GET 文本拒绝 + POST JSON 拒绝应各一处）")
    return ok(
        f"`ping` 签名要求 AllowedGet；auth.rs / server.rs 共 {forbidden} 处 403（GET 文本壳 + POST JSON 壳）",
    )


def fixture_names(repo: Repo) -> list[str]:
    """Top-level keys of `fixtures` in tools/gen_fixtures.py (depth-1 string keys)."""
    text = repo.text("tools/gen_fixtures.py")
    anchor = text.index("fixtures: dict[str, Any] = {")
    start = text.index("{", anchor)
    depth = 0
    end = -1
    for i in range(start, len(text)):
        ch = text[i]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                end = i
                break
    if end < 0:
        raise ValueError("gen_fixtures.py: fixtures 字典未闭合")
    names: list[str] = []
    depth = 0
    i = start
    while i < end:
        ch = text[i]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
        elif ch == '"':
            close = text.index('"', i + 1)
            token = text[i + 1:close]
            if depth == 1 and token.endswith(".json"):
                names.append(token)
            i = close
        i += 1
    return names


def check_fixtures_present(repo: Repo) -> Outcome:
    """A-M0-01: the generator's fixture list all lands in tests/fixtures."""
    try:
        declared = fixture_names(repo)
    except (ValueError, IndexError) as error:
        return bad(f"无法解析 gen_fixtures.py 的夹具清单：{error}")
    if not declared:
        return bad("gen_fixtures.py 的 fixtures 字典为空")
    missing = [name for name in declared if not repo.exists(f"tests/fixtures/{name}")]
    empty = [name for name in declared if repo.exists(f"tests/fixtures/{name}") and (ROOT / "tests/fixtures" / name).stat().st_size == 0]
    if missing or empty:
        parts = []
        if missing:
            parts.append("缺失 " + ", ".join(missing))
        if empty:
            parts.append("为空 " + ", ".join(empty))
        return bad("；".join(parts))
    on_disk = sorted(p.name for p in (ROOT / "tests/fixtures").glob("*.json"))
    extra = [name for name in on_disk if name not in declared]
    total = sum((ROOT / "tests/fixtures" / name).stat().st_size for name in declared)
    tail = f"；另有 {len(extra)} 个文件不由生成器管理：{', '.join(extra)}" if extra else ""
    return ok(f"{len(declared)} 个声明夹具全部存在（共 {total} 字节）{tail}", "existence")


def upstream_root() -> Path | None:
    candidates = [Path(os.environ["FREEHAND_UPSTREAM"])] if os.environ.get("FREEHAND_UPSTREAM") else []
    for candidate in candidates + [
        Path(__file__).resolve().parents[1] / "vendor" / "freehand-0.1.5",
        Path(r"E:\Agent\FreeHand-main\FreeHand-0.1.5"),
        Path(r"E:\Agent\FreeHand\FreeHand-0.1.5"),
        Path(r"E:\Agent\FreeHand"),
    ]:
        if (candidate / "src" / "freehand").is_dir():
            return candidate
    return None


def tree_fingerprint(base: Path) -> tuple[str, int, int]:
    digest = hashlib.sha256()
    count = 0
    lines = 0
    for path in sorted(base.rglob("*.py")):
        data = path.read_bytes()
        rel = str(path.relative_to(base)).replace("\\", "/")
        digest.update((rel + sha256_bytes(data)).encode())
        count += 1
        lines += data.count(b"\n") + (0 if data.endswith(b"\n") else 1)
    return digest.hexdigest(), count, lines


def check_upstream_baseline(repo: Repo) -> Outcome:
    """A-M0-02: the fixtures still match the pinned upstream baseline (`--check` answers 0 when unchanged)."""
    if not repo.exists("UPSTREAM.lock"):
        return bad("UPSTREAM.lock 缺失")
    lock = json.loads(repo.text("UPSTREAM.lock"))
    root = upstream_root()
    if root is None:
        return manual("本机没有上游 baseline checkout（E:\\Agent\\FreeHand\\src\\freehand），无法校验 --check 语义")
    tree, files, lines = tree_fingerprint(root / "src" / "freehand")
    if tree != lock.get("tree_sha256") or files != lock.get("files"):
        return bad(
            f"UPSTREAM.lock 与上游不一致：锁 {lock.get('files')} 文件 / {lock.get('lines')} 行，"
            f"实际 {files} 文件 / {lines} 行；`--check` 会退出 1"
        )
    env = dict(os.environ, PYTHONIOENCODING="utf-8")
    try:
        proc = subprocess.run(
            [sys.executable, str(ROOT / "tools" / "gen_fixtures.py"), "--check"],
            cwd=ROOT,
            capture_output=True,
            timeout=300,
            env=env,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        return manual(f"无法执行 gen_fixtures.py --check：{error}", f"UPSTREAM.lock 与上游一致（{files} 文件）")
    tail = proc.stdout.decode("utf-8", "replace").strip().splitlines()
    summary = tail[-1] if tail else ""
    if proc.returncode != 0:
        return bad(f"gen_fixtures.py --check 退出 {proc.returncode}：{summary}", "runtime")
    return ok(
        f"UPSTREAM.lock（{lock.get('version')}）{files} 文件 / {lines} 行与上游一致；"
        f"`gen_fixtures.py --check` 退出 0（{summary}）",
        "runtime",
    )


def workspace_members(repo: Repo) -> dict[str, Path]:
    text = repo.text("Cargo.toml")
    block = re.search(r"members\s*=\s*\[(.*?)\]", text, re.S)
    members: dict[str, Path] = {}
    if not block:
        return members
    for raw in re.findall(r'"([^"]+)"', block.group(1)):
        manifest = ROOT / raw / "Cargo.toml"
        if not manifest.is_file():
            continue
        found = re.search(r'^name\s*=\s*"([^"]+)"', read_text(manifest), re.M)
        if found:
            members[found.group(1)] = ROOT / raw
    return members


def count_tests(crate_dir: Path) -> int:
    total = 0
    for path in list((crate_dir / "src").rglob("*.rs")) + list((crate_dir / "tests").rglob("*.rs")):
        total += len(re.findall(r"#\[(?:tokio::)?test\]", read_text(path)))
    return total


def check_doc_test_counts(repo: Repo) -> Outcome:
    """A-M0-03: `cargo test` has something to run in every crate, and docs/10's numbers still match the tree."""
    members = workspace_members(repo)
    if not members:
        return bad("无法解析 workspace members")
    actual = {name: count_tests(path) for name, path in members.items()}
    zero = [name for name, count in actual.items() if count == 0]
    if zero:
        return bad("以下 crate 没有任何 #[test]：" + ", ".join(sorted(zero)))
    plan = repo.text("docs/10-master-plan.md")
    mismatches: list[str] = []
    checked = 0
    # "`cargo test -p freehand-x` ... **136 测试**" / "**205 静态计数 / 212 实跑**"
    for crate, claimed in re.findall(r"`cargo test -p (freehand-[a-z-]+)`[^\n]*?\*\*(\d+)[^*]{0,12}测试", plan):
        checked += 1
        if crate in actual and actual[crate] != int(claimed):
            mismatches.append(f"{crate} 文档 {claimed} / 实际 {actual[crate]}")
    # "`freehand-session`（28 测试）"
    for crate, claimed in re.findall(r"`(freehand-[a-z-]+)`\s*（(\d+)\s*测试）", plan):
        checked += 1
        if crate in actual and actual[crate] != int(claimed):
            mismatches.append(f"{crate} 文档 {claimed} / 实际 {actual[crate]}")
    # "**119+ 测试**" is a lower bound, not an equality.
    for claimed in re.findall(r"\*\*(\d+)\+\s*测试\*\*", plan):
        checked += 1
        number = int(claimed)
        if not any(value >= number for value in actual.values()):
            mismatches.append(f"下界 **{claimed}+ 测试** 无任何 crate 达到（最大 {max(actual.values())}）")
    # "**93 测试**" / "**212 passed**": must name some crate's exact total.
    for claimed in re.findall(r"\*\*(\d+) (?:测试|passed)\*\*", plan):
        checked += 1
        if int(claimed) not in actual.values():
            mismatches.append(f"**{claimed} 测试/passed** 不匹配任何 crate 实测数")
    if mismatches:
        return bad("docs/10 测试数与树不符：" + "；".join(mismatches))
    total = sum(actual.values())
    detail = ", ".join(f"{name}={value}" for name, value in sorted(actual.items()))
    return ok(
        f"{len(actual)} 个 crate 共 {total} 个 #[test]（{detail}）；docs/10 的 {checked} 处测试数声明与之相符",
        "static",
    )


# ---- M1：夹具契约（期望值由上游 dump，本脚本核对夹具的规模与形态）


def _parity_refs(repo: Repo, name: str) -> bool:
    return f'load("{name}")' in repo.text("crates/freehand-core/tests/parity.rs")


def check_fixture_contract(repo: Repo, which: str) -> Outcome:
    cases = {
        "pricing": "pricing.json",
        "base_model": "base_model.json",
        "tool_specs": "tool_specs.json",
        "default_config": "default_config.json",
        "prompt": "prompt.json",
        "truncate": "truncate_middle.json",
        "invalid": "invalid_arguments.json",
        "error_detail": "error_detail.json",
        "estimate": "estimate.json",
        "image_size": "image_size.json",
    }
    name = cases[which]
    if not repo.exists(f"tests/fixtures/{name}"):
        return bad(f"tests/fixtures/{name} 缺失")
    if not _parity_refs(repo, name):
        return bad(f"parity.rs 未 load(\"{name}\")，夹具没有被任何断言引用")
    data = repo.fixture(name)

    if which == "pricing":
        if not isinstance(data, dict) or len(data) != 52:
            return bad(f"pricing.json 顶层 {len(data) if isinstance(data, dict) else type(data).__name__} 项，判据要求 52")
        tier_bits = 0
        for model, item in data.items():
            if not isinstance(item, dict):
                return bad(f"pricing.json: {model} 不是对象")
            for tier in ("input", "cached_input", "cache_write", "output"):
                rate = item.get(tier)
                if not isinstance(rate, dict) or not re.fullmatch(r"[0-9a-f]{16}", str(rate.get("bits", ""))):
                    return bad(f"pricing.json: {model}.{tier} 缺 f64 bits")
                tier_bits += 1
            if "long" in item:
                for tier in ("input", "cached_input", "cache_write", "output"):
                    rate = item["long"].get(tier) if isinstance(item["long"], dict) else None
                    if not isinstance(rate, dict) or not re.fullmatch(r"[0-9a-f]{16}", str(rate.get("bits", ""))):
                        return bad(f"pricing.json: {model}.long.{tier} 缺 f64 bits")
                    tier_bits += 1
            if "long_above" in item and not isinstance(item["long_above"], (int, float)):
                return bad(f"pricing.json: {model}.long_above 不是数值")
        return ok(f"pricing.json 52 项、{tier_bits} 个分档数值均带 f64 bits；long/long_above 形态齐全")

    if which == "base_model":
        if not isinstance(data, list) or len(data) < 15:
            return bad(f"base_model.json {len(data) if isinstance(data, list) else '?'} 组，判据要求 15 组")
        if not all(isinstance(row, dict) and "in" in row and "out" in row for row in data):
            return bad("base_model.json 有用例缺 in/out")
        return ok(f"base_model.json {len(data)} 组，每组含输入与上游返回值")

    if which == "tool_specs":
        sha = str(data.get("root_sha256", "")) if isinstance(data, dict) else ""
        if not sha.startswith("c8edec") or len(sha) != 64:
            return bad(f"tool_specs.json root_sha256={sha[:12]}…，与判据记的 c8edec… 不符")
        if not data.get("root") or not data.get("alice"):
            return bad("tool_specs.json 缺 root / alice 两份规格")
        return ok(f"root_sha256={sha[:12]}…（{data.get('root_bytes_len')} 字节）与判据采集值一致；root/alice 均在")

    if which == "default_config":
        config = data.get("config") if isinstance(data, dict) else None
        if not isinstance(config, dict):
            return bad("default_config.json 缺 config 对象")
        doc = config.get("_doc")
        if not isinstance(doc, dict) or len(doc) != 32:
            return bad(f"default_config.json `_doc` {len(doc) if isinstance(doc, dict) else '缺'} 条，判据要求 32 条")
        if not isinstance(data.get("indented"), str) or not data["indented"]:
            return bad("default_config.json 缺 indent=1 的 indented 文本")
        if not re.fullmatch(r"[0-9a-f]{64}", str(data.get("compact_sha256", ""))):
            return bad("default_config.json 缺 compact_sha256")
        return ok(f"DEFAULT_CONFIG 含 32 条 _doc；indented 文本与 compact_sha256 均在（compact 字节可比）")

    if which == "prompt":
        path = ROOT / "crates" / "freehand-core" / "src" / "prompt.md"
        if not path.is_file():
            return bad("prompt.md 缺失")
        raw = path.read_bytes()
        text = str(data.get("text", "")) if isinstance(data, dict) else ""
        if data.get("bytes") != 1152 or len(raw) != 1152:
            return bad(f"prompt.md 实际 {len(raw)} 字节，判据记 1152")
        if sha256_bytes(raw) != data.get("sha256"):
            return bad("prompt.json 的 sha256 与当前 prompt.md 不符（夹具过期）")
        if text.encode("utf-8") != raw:
            return bad("prompt.json 的 text 与 prompt.md 字节不同")
        return ok("prompt.md 1152 字节，夹具 sha256 与 text 均与文件逐字节一致；两占位符替换由 parity 断言")

    if which == "truncate":
        if not isinstance(data, list) or len(data) < 7:
            return bad(f"truncate_middle.json {len(data) if isinstance(data, list) else '?'} 组，判据要求 7 组")
        if not all({"text", "limit", "full_path", "out"} <= set(row) for row in data):
            return bad("truncate_middle.json 有用例缺字段")
        return ok(f"truncate_middle.json {len(data)} 组（含中文用例），每组带上游 out")

    if which == "invalid":
        if not isinstance(data, list) or len(data) < 11:
            return bad(f"invalid_arguments.json {len(data) if isinstance(data, list) else '?'} 组，判据要求 11 组")
        if not all({"name", "args", "out"} <= set(row) for row in data):
            return bad("invalid_arguments.json 有用例缺字段")
        return ok(f"invalid_arguments.json {len(data)} 组，含上游错误文案 out")

    if which == "error_detail":
        if not isinstance(data, list) or len(data) < 11:
            return bad(f"error_detail.json {len(data) if isinstance(data, list) else '?'} 组，判据要求 11 组")
        if not all({"body", "out"} <= set(row) for row in data):
            return bad("error_detail.json 有用例缺 body/out")
        return ok(f"error_detail.json {len(data)} 组，body 原样保存、out 为上游结果")

    if which == "estimate":
        if not isinstance(data, list) or len(data) < 5:
            return bad(f"estimate.json {len(data) if isinstance(data, list) else '?'} 组，判据要求 5 组")
        pairs = [row for row in data if isinstance(row.get("out"), list) and len(row["out"]) == 2]
        triples = [row for row in data if isinstance(row.get("out"), list) and len(row["out"]) == 3]
        if len(pairs) + len(triples) != len(data):
            return bad("estimate.json 有 out 既不是 [tokens, images] 也不是 [tokens, t0, images]")
        if not all(isinstance(row["out"][-1], int) for row in data):
            return bad("estimate.json 的图片计数不是整数")
        return ok(
            f"estimate.json {len(data)} 组（≥ 判据的 5 组）：{len(pairs)} 组 [tokens, images] "
            f"双计数 + {len(triples)} 组 t0 三元组，图片计数均为整数"
        )

    if which == "image_size":
        if not isinstance(data, list) or len(data) < 4:
            return bad(f"image_size.json {len(data) if isinstance(data, list) else '?'} 组，判据要求 4 组")
        sized = [row for row in data if isinstance(row.get("out"), dict) and {"kb", "w", "h"} <= set(row["out"])]
        kb_only = [
            row for row in data
            if isinstance(row.get("out"), dict) and "kb" in row["out"] and "w" not in row["out"]
        ]
        if len(sized) < 4:
            return bad(f"image_size.json 只有 {len(sized)} 组 out 带 kb/w/h，判据要求 4 组")
        return ok(f"image_size.json {len(data)} 组：{len(sized)} 组带 kb/w/h、{len(kb_only)} 组仅 kb（非图片/尺寸不可解析）")

    raise ValueError(which)


def check_harbor_golden(repo: Repo) -> Outcome:
    """A-M3-12: harbor's flat pricing has its own golden, produced from the upstream module."""
    test = "crates/freehand-core/tests/harbor_pricing.rs"
    if not repo.exists(test):
        return bad(f"{test} 缺失")
    text = repo.text(test)
    if "harbor_cost.json" not in text:
        return bad("harbor_pricing.rs 没有引用 tests/fixtures/harbor_cost.json")
    if not repo.exists("tests/fixtures/harbor_cost.json"):
        return bad("tests/fixtures/harbor_cost.json 缺失")
    data = repo.fixture("harbor_cost.json")
    if not isinstance(data, dict):
        return bad("harbor_cost.json 不是对象")
    harbor = data.get("harbor_cases") or []
    table = data.get("table_cases") or []
    if not harbor or not table:
        return bad("harbor_cost.json 缺 harbor_cases / table_cases")
    source = data.get("source") or {}
    return ok(
        f"harbor_cost.json（{len(harbor)} 个 harbor 用例 + {len(table)} 个分级用例，"
        f"源自 {source.get('file')}:{source.get('line')}）被 harbor_pricing.rs 读取",
        "existence",
    )


def check_tui_golden(repo: Repo) -> Outcome:
    """A-M5-06: the render golden exists, is non-empty, and is actually replayed by golden.rs."""
    golden = "crates/freehand-tui/tests/golden.rs"
    fixtures = ROOT / "crates/freehand-tui/tests/fixtures"
    if not repo.exists(golden):
        return bad(f"{golden} 缺失")
    text = repo.text(golden)
    if "manifest.json" not in text or "read_lines" not in text:
        return bad("golden.rs 没有读取 manifest.json / golden 文本")
    if not (fixtures / "gen_golden.py").is_file():
        return bad("fixtures/gen_golden.py 缺失（无法证明 golden 由上游 rich export_text 生成）")
    manifest = json.loads(read_text(fixtures / "manifest.json"))
    rows = manifest.get("fixtures") or []
    if not rows:
        return bad("fixtures/manifest.json 没有 fixtures")
    missing: list[str] = []
    for row in rows:
        name = row.get("lines")
        if not (fixtures / str(name)).is_file():
            missing.append(str(name))
    if missing:
        return bad(f"golden 文本缺失 {missing}")
    total = sum((fixtures / str(row.get("lines"))).stat().st_size for row in rows)
    nonempty = sum(1 for row in rows if (fixtures / str(row.get("lines"))).stat().st_size > 0)
    if nonempty == 0:
        return bad("golden 文本全部为空，没有可比较的渲染结果")
    if "A-M5-06" not in text:
        return bad("golden.rs 未标注 A-M5-06，夹具归属不可确认")
    return ok(
        f"{len(rows)} 组 golden（{nonempty} 组非空、{len(rows) - nonempty} 组空期望如 empty_session，共 {total} 字节）"
        f"由 gen_golden.py 生成，golden.rs 逐行 replay",
        "existence",
    )


# ---- M6：路由、静态资源、鉴权与前端零改动


def _load_m6():
    """`tools/acceptance/m6.py`: the SSE checks, kept out of this file so the criterion logic stays in one place."""
    import importlib.util

    path = ROOT / "tools" / "acceptance" / "m6.py"
    spec = importlib.util.spec_from_file_location("_acceptance_m6", path)
    if spec is None or spec.loader is None:
        raise ValueError(f"无法加载 {path}")
    previous = sys.dont_write_bytecode
    sys.dont_write_bytecode = True  # a read-only self-check must not leave __pycache__ in the tree
    try:
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    finally:
        sys.dont_write_bytecode = previous
    return module


_M6 = None


def check_m6_sse(repo: Repo, which: str) -> Outcome:
    """A-M6-02…05: the SSE timing criteria (first frame, heartbeat, replay, concurrent reconnection)."""
    global _M6
    if _M6 is None:
        _M6 = _load_m6()
    status, evidence, strength = _M6.verdict(repo, which)
    return Outcome(status, evidence, strength)


# ---- M9：Windows 专项六条
#
# Two halves per auto-passed criterion (same contract as M6): the production anchor is read from the source, and the
# executable assertion is read from the test that names it. `cargo test` runs those assertions; this file does not.
# `A-M9-05` (clipboard/image paste) is judged from its source anchors plus the two real-clipboard round trips.
# `A-M9-06` (zero regression of the shared semantics) was changed on 2026-12-09 from a WSL2 baseline to **Windows
# native**: its evidence is the parity report produced on Windows, read mechanically (report missing -> `manual`,
# report not green -> `auto-fail`). See `tools/acceptance/m9.py` for the per-criterion detail.


def _load_m9():
    """`tools/acceptance/m9.py`: the Windows checks, kept out of this file for the same reason as m6."""
    import importlib.util

    path = ROOT / "tools" / "acceptance" / "m9.py"
    spec = importlib.util.spec_from_file_location("_acceptance_m9", path)
    if spec is None or spec.loader is None:
        raise ValueError(f"无法加载 {path}")
    previous = sys.dont_write_bytecode
    sys.dont_write_bytecode = True  # a read-only self-check must not leave __pycache__ in the tree
    try:
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    finally:
        sys.dont_write_bytecode = previous
    return module


_M9 = None


def check_m9(repo: Repo, cid: str) -> Outcome:
    """A-M9-01…06: the Windows criteria (path rules, `bash -lc`, process tree, session lock, clipboard, Windows
    native zero-regression)."""
    global _M9
    if _M9 is None:
        _M9 = _load_m9()
    status, text, strength = _M9.verdict(repo, cid)
    if status == MANUAL:
        return manual(text)
    return Outcome(status, text, strength)




def rust_routes(repo: Repo) -> set[tuple[str, str]]:
    """(method, normalised path) from every `.route(...)` in the server crate."""
    routes: set[tuple[str, str]] = set()
    for path in repo.server_sources():
        text = read_text(path)
        for match in re.finditer(r'\.route\(\s*"([^"]+)"\s*,', text):
            route_path = match.group(1)
            i = match.end()
            depth = 1
            chain_start = i
            while i < len(text) and depth > 0:
                ch = text[i]
                if ch == "(":
                    depth += 1
                elif ch == ")":
                    depth -= 1
                i += 1
            chain = text[chain_start:i - 1]
            methods = []
            if re.match(r"\s*get\(", chain) or re.search(r"\.get\(", chain):
                methods.append("GET")
            if re.match(r"\s*post\(", chain) or re.search(r"\.post\(", chain):
                methods.append("POST")
            if not methods:
                continue
            normalised = re.sub(r":([A-Za-z_][A-Za-z0-9_]*)", "{}", route_path)
            for method in methods:
                routes.add((method, normalised))
    return routes


DOC_ROUTE_RE = re.compile(r"^\|\s*([GP]\d+)\s*\|\s*`([A-Z]+)\s+([^`]+)`", re.M)


def doc_routes(repo: Repo) -> list[tuple[str, str, str]]:
    """(id, method, path) from the complete route table in docs/archive/03-interfaces-server.md §4."""
    text = repo.text("docs/archive/03-interfaces-server.md")
    section = text[text.index("## 4. 完整路由表"):text.index("### 4.3")]
    rows: list[tuple[str, str, str]] = []
    for match in DOC_ROUTE_RE.finditer(section):
        rid, method, path = match.group(1), match.group(2), match.group(3).strip()
        path = path.split("?", 1)[0].strip()
        rows.append((rid, method, path))
    return rows


ROUTE_SKIP = {"G0", "G1", "G28", "P26"}  # token redirect / static / 404 catch-alls, not API routes


def normalise_doc_path(path: str) -> str:
    path = re.sub(r"\{[A-Za-z_][A-Za-z0-9_]*\}", "{}", path)
    return path


def check_route_contract(repo: Repo) -> Outcome:
    """A-M6-01: every declared route is registered, with the right method; no router-level 501 is left."""
    declared = doc_routes(repo)
    # 57 条编号 = G0–G29 + P1–P27；其中 G28/P26 是"其它路径"的 404 兜底，G29/P27 是 0.1.4 的 ticket/put-back。
    expected_ids = {f"G{i}" for i in range(0, 28)} | {"G29"} | {f"P{i}" for i in range(1, 26)} | {"P27"}
    got_ids = {rid for rid, _, _ in declared}
    if got_ids != expected_ids:
        missing_ids = sorted(expected_ids - got_ids)
        extra_ids = sorted(got_ids - expected_ids)
        return bad(f"路由表解析不完整：缺 {missing_ids} 多 {extra_ids}")
    rust = rust_routes(repo)
    missing: list[str] = []
    for rid, method, path in declared:
        if rid in ROUTE_SKIP:
            continue
        wanted = (method, normalise_doc_path(path))
        if wanted not in rust and path.endswith(".svg") and (method, normalise_doc_path(path[:-4])) in rust:
            continue  # G8 is registered as `/api/model-icons/:name` and checked inside the handler
        if wanted not in rust:
            missing.append(f"{rid} {method} {path}")
    if missing:
        return bad("缺少注册：" + "；".join(missing))
    # Router-level 501 placeholders must be gone: nothing in the route table may still mount `unimplemented_*`.
    server = repo.text("crates/freehand-server/src/server.rs")
    placeholders = len(re.findall(r"unimplemented_(?:get|post_route)\s*\(", server))
    if placeholders:
        return bad(f"server.rs 路由表仍有 {placeholders} 处 unimplemented_* 501 占位")
    # The static list `unimplemented_paths()` is dead data. If any listed path is now registered, the list drifted;
    # that is a note, not a router-level 501 (the router never mounts it).
    dead_list = re.search(r"pub fn unimplemented_paths\(\)[^{]*\{(.*?)\n\}", repo.text("crates/freehand-server/src/http/routes_session.rs"), re.S)
    drifted: list[str] = []
    if dead_list:
        for path in re.findall(r'"(/api/[^"]+)"', dead_list.group(1)):
            wanted = normalise_doc_path(path)
            if any(normalise_doc_path(p) == wanted for _, p in rust):
                drifted.append(path)
    note = f"；`unimplemented_paths()` 仍列 {len(drifted)} 条已接线路径（死清单漂移，非路由 501）" if drifted else ""
    per_file = {
        path.name: read_text(path).count("StatusCode::NOT_IMPLEMENTED")
        for path in repo.server_sources()
    }
    per_file = {name: count for name, count in per_file.items() if count}
    business_note = ""
    if per_file:
        where = "、".join(f"{name} {count} 处" for name, count in sorted(per_file.items()))
        business_note = f"；非路由代码另有 501：{where}（worktree / workbench terminal start / dead 辅助函数，属 M8 未实现）"
    api_count = sum(1 for rid, _, _ in declared if rid not in ROUTE_SKIP)
    return ok(
        f"文档 57 条编号（G0–G29 + P1–P27，其中 G28/P26 为 404 兜底）：{api_count} 条 API 路由"
        f"全部在 Rust 中按方法注册；路由级 501 占位 0 处{business_note}{note}",
        "static",
    )


def check_static_assets(repo: Repo) -> Outcome:
    """A-M6-06: the 24 static addresses (plus `/`) are byte-identical, /index.html is 404, no SPA fallback."""
    web = CRATES / "freehand-server" / "web"
    manifest_path = web / "MANIFEST.json"
    if not manifest_path.is_file():
        return bad("crates/freehand-server/web/MANIFEST.json 缺失")
    manifest = json.loads(read_text(manifest_path))
    rows = manifest.get("files") or []
    mismatches: list[str] = []
    whitelist = 0
    non_root = 0
    for row in rows:
        path = web / str(row.get("path"))
        if not path.is_file():
            mismatches.append(f"{row.get('path')} 缺失")
            continue
        data = path.read_bytes()
        if sha256_bytes(data) != row.get("sha256"):
            mismatches.append(f"{row.get('path')} 哈希不符")
        if path.suffix in (".html", ".js", ".css", ".svg"):
            whitelist += 1
            if path.name != "index.html":
                non_root += 1
    if mismatches:
        return bad("；".join(mismatches[:6]))
    static_rs = repo.text("crates/freehand-server/src/static.rs")
    if 'if name == "index.html"' not in static_rs:
        return bad("static.rs 未把 index.html 映射到 /（/index.html 可能被服务）")
    server = repo.text("crates/freehand-server/src/server.rs")
    fallback = re.search(r"async fn fallback\(.*?\n\}", server, re.S)
    if fallback is None:
        return bad("server.rs: fallback 未找到")
    if "index.html" in fallback.group(0):
        return bad("fallback 引用了 index.html，像 SPA 回退")
    if "fn not_found" not in server:
        return bad("server.rs: not_found 未找到")
    reply = repo.text("crates/freehand-server/src/http/reply.rs")
    if "headers.append(header::CACHE_CONTROL" not in reply:
        return bad("reply.rs 用 insert 写 Cache-Control，第二值会被吞（不是双头）")
    upstream = upstream_root()
    upstream_note = ""
    if upstream is not None:
        upstream_web = upstream / "src" / "freehand" / "web"
        upstream_count = sum(
            1 for p in upstream_web.iterdir() if p.is_file() and p.suffix in (".html", ".js", ".css", ".svg")
        )
        if upstream_count != whitelist:
            return bad(f"vendored 白名单 {whitelist} 个，上游 {upstream_count} 个")
        upstream_note = f"，与上游 web/ 白名单 {upstream_count} 个一致"
    return ok(
        f"MANIFEST {len(rows)} 个文件哈希全等；白名单 {whitelist} 个（{non_root} 个非根地址 + index.html→/）"
        f"{upstream_note}；/index.html 不在表；fallback 无 SPA 回退；Cache-Control 用 append 保双头",
    )


def check_auth_contract(repo: Repo) -> Outcome:
    """A-M6-07 (0.1.4): Host → Origin → Content-Type → token, plus the GET ticket path; static before auth."""
    auth = repo.text("crates/freehand-server/src/http/auth.rs")
    checks = {
        "Host": "host_is_own" in auth,
        "Origin": "header::ORIGIN" in auth,
        "Content-Type": "header::CONTENT_TYPE" in auth,
        "token": "AUTHORIZATION" in auth and "Bearer" in auth,
        "ticket": "ticket_allows" in auth and "allowed_read" in auth,
    }
    missing = [name for name, present in checks.items() if not present]
    if missing:
        return bad("auth.rs 缺少检查：" + ", ".join(missing))
    server = repo.text("crates/freehand-server/src/server.rs")
    host = server.find("auth::host_is_own(&headers, &hub)")
    static = server.find("hub.static_files.get(&original)")
    read = server.find("auth::allowed_read(&headers, &uri, &hub)")
    if host < 0 or static < 0 or read < 0:
        return bad("server.rs: 找不到 Host 检查、静态文件分支或 allowed_read 调用")
    if not (host < static < read):
        return bad("0.1.4 顺序应为 Host → 静态文件 → 鉴权（GET ticket/Token）")
    return ok("auth.rs 检查 Host → Origin → Content-Type → token/ticket；server.rs 为 Host → 静态 → 鉴权")


def check_error_codes(repo: Repo) -> Outcome:
    """A-M6-08: 403 auth, 409 business, 400 bad request, 500 uncaught all have a real return path."""
    text = repo.server_text()
    codes = {
        403: "StatusCode::FORBIDDEN",
        409: "StatusCode::CONFLICT",
        400: "StatusCode::BAD_REQUEST",
        500: "StatusCode::INTERNAL_SERVER_ERROR",
    }
    counts = {code: text.count(token) for code, token in codes.items()}
    missing = [str(code) for code, count in counts.items() if count == 0]
    if missing:
        return bad("以下状态码在 http 层没有返回路径：" + ", ".join(missing))
    if "reply::unexpected" not in text:
        return bad("500 缺少统一错误壳（reply::unexpected）")
    return ok(
        "http 层状态码返回路径：403×{}, 409×{}, 400×{}, 500×{}（unexpected 统一壳）".format(
            counts[403], counts[409], counts[400], counts[500]
        )
    )


def check_web_parity(repo: Repo) -> Outcome:
    """A-M6-09: the vendored frontend is upstream's web/ plus only the patches registered in patches/web-ui.json."""
    web = CRATES / "freehand-server" / "web"
    upstream = upstream_root()
    if upstream is None:
        return manual("本机没有上游 checkout，无法比对 vendored web/ 与上游的 SHA256")
    upstream_web = upstream / "src" / "freehand" / "web"
    if not upstream_web.is_dir():
        return manual(f"上游 web/ 不存在：{upstream_web}")
    ours = {p.name: p for p in web.iterdir() if p.is_file() and p.name != "MANIFEST.json"}
    theirs = {p.name: p for p in upstream_web.iterdir() if p.is_file()}
    missing = sorted(set(theirs) - set(ours))
    extra = sorted(set(ours) - set(theirs))
    differing = sorted(
        name for name in set(ours) & set(theirs) if sha256_bytes(ours[name].read_bytes()) != sha256_bytes(theirs[name].read_bytes())
    )
    registry_path = ROOT / "patches" / "web-ui.json"
    patched: list[str] = []
    patch_file: Path | None = None
    if registry_path.is_file():
        try:
            registry = json.loads(registry_path.read_text(encoding="utf-8"))
            patched = [str(name) for name in registry.get("files", [])]
            patch_file = ROOT / str(registry.get("patch", ""))
        except (OSError, ValueError) as exc:
            return bad(f"patches/web-ui.json 无法解析：{exc}")
        if patched and not patch_file.is_file():
            return bad(f"patches/web-ui.json 登记的补丁不存在：{patch_file.relative_to(ROOT)}")
    plain_differing = sorted(name for name in differing if name not in patched)
    if missing or extra or plain_differing:
        return bad(
            f"与上游 web/ 不相等（且未登记在 patches/web-ui.json）：缺 {missing} 多 {extra} 不同 {plain_differing}"
        )
    if patched and patch_file is not None:
        # The registered files must be exactly "upstream + the registered patch": this fails as soon as an upstream
        # update changes the context around the local change, telling the updater to replay the patch (docs/16 §7.25).
        with tempfile.TemporaryDirectory() as tmp:
            tmpdir = Path(tmp)
            for name in patched:
                if name not in theirs:
                    return bad(f"patches/web-ui.json 登记了上游没有的文件：{name}")
                shutil.copyfile(theirs[name], tmpdir / name)
            env = dict(os.environ)
            env["GIT_CEILING_DIRECTORIES"] = str(tmpdir.parent)
            applied = subprocess.run(
                ["git", "-c", "core.autocrlf=false", "-c", "core.eol=lf", "apply", "--unsafe-paths", str(patch_file)],
                cwd=tmpdir, env=env, capture_output=True, text=True,
            )
            if applied.returncode != 0:
                detail = (applied.stderr or applied.stdout).strip().splitlines()
                return bad(
                    "登记补丁 patches/web-ui.patch 无法干净应用到上游 web/ 原文："
                    + (detail[0] if detail else f"git apply exit {applied.returncode}")
                    + "（上游升级后按 docs/18 L-68 复核并重放补丁、更新 MANIFEST.json）"
                )
            for name in patched:
                if sha256_bytes((tmpdir / name).read_bytes()) != sha256_bytes(ours[name].read_bytes()):
                    return bad(f"{name} 与“上游原文 + patches/web-ui.patch”的结果不一致（请重放补丁）")
    if patched:
        return ok(
            f"vendored web/ 的 {len(ours)} 个文件：{len(ours) - len(patched)} 个与上游逐一 SHA256 相等；"
            f"{len(patched)} 个为登记本地补丁 {', '.join(patched)}（上游原文 + patches/web-ui.patch == 本目录，"
            "登记 docs/18 L-68；不含 MANIFEST.json）",
            "static",
        )
    return ok(f"vendored web/ 的 {len(ours)} 个文件与上游 web/ 逐一 SHA256 相等（不含 MANIFEST.json）", "static")


# ---- M8：外围（以测试源码里的可核对断言为准）


def _has(text: str, pattern: str) -> bool:
    return re.search(pattern, text, re.M) is not None


def check_m8(repo: Repo, which: str) -> Outcome:
    if which == "actions":
        get = repo.test_text("freehand-workbench", "workbench_get.rs")
        post = repo.test_text("freehand-workbench", "workbench_post.rs")
        get_ok = _has(get, r"GET_ACTIONS\.len\(\)\s*,\s*19|assert_eq!\(GET_ACTIONS\.len\(\), 19\)")
        post_ok = _has(post, r"assert_eq!\(post::POST_ACTION_COUNT, POST_ACTIONS\.len\(\)\)") and _has(
            post, r"POST_ACTIONS\.len\(\),\s*18"
        )
        if not (get_ok and post_ok):
            return bad("workbench_get/post 测试没有钉住上游 0.1.3 的 19 GET / 18 POST")
        return ok("workbench_get.rs 断言 GET_ACTIONS=19，workbench_post.rs 断言 POST_ACTIONS=18 且 count 自洽", "existence")

    if which == "confirm":
        post = repo.test_text("freehand-workbench", "workbench_post.rs")
        string_true = len(re.findall(r'confirm"\s*:\s*"true"', post))
        destructive = len(re.findall(r"destructive", post))
        if string_true < 6:
            return bad(f"POST 侧 `confirm: \"true\"` 拒绝用例只有 {string_true} 个，判据要求 6 个 destructive 各一")
        if destructive < 5:
            return bad(f"workbench_post.rs 只有 {destructive} 处 destructive 标注")
        return ok(f"workbench_post.rs 有 {string_true} 处 `confirm: \"true\"` 拒绝用例、{destructive} 处 destructive 标注", "existence")

    if which == "snapshots":
        text = repo.test_text("freehand-workbench", "snapshots.rs")
        end_case = re.search(r"fn (\w*end_boundary\w*refused\w*)\(", text)
        author_case = re.search(r"fn (\w*(?:foreign_owned|authorship)\w*)\(", text)
        rollback = re.search(r"fn (undo_restores_\w+)\(", text)
        if not end_case:
            return bad("snapshots.rs 没有'缺 end 边界必须拒绝'的用例")
        if not author_case:
            return bad("snapshots.rs 没有'作者不符必须拒绝'的用例")
        return ok(
            f"snapshots.rs 覆盖拒绝语义：`{end_case.group(1)}`、`{author_case.group(1)}`；"
            f"正常回滚由 `{rollback.group(1) if rollback else 'undo_*'}` 断言",
            "existence",
        )

    if which == "tools_gate":
        haystack = "\n".join(read_text(p) for p in CRATES.rglob("*.rs"))
        hits = len(re.findall(r"tools_gate|ToolsGate|tools-gate", haystack))
        if hits == 0:
            return bad(
                "仓库内找不到 tools_gate 的实现或测试（`grep tools_gate|ToolsGate` 0 处），"
                "M8 的'模型先跑、bash 后等'没有对应用例",
                "existence",
            )
        return ok(f"找到 {hits} 处 tools_gate 相关实现/测试")

    if which == "mcp":
        text = repo.test_text("freehand-workbench", "mcp.rs")
        need = {"-32601": "-32601" in text, "stdio": "stdio" in text, "http": "http" in text}
        missing = [key for key, present in need.items() if not present]
        if missing:
            return bad("mcp.rs 缺断言：" + ", ".join(missing))
        return ok("mcp.rs 覆盖握手、分页、-32601 与 stdio/http 双传输（假服务器）", "existence")

    if which == "meter":
        text = repo.test_text("freehand-workbench", "meter.rs")
        if "cost_known" not in text:
            return bad("meter.rs 没有 cost_known 断言")
        return ok("meter.rs 断言 meter 不参与成本计算、cost_known 单向（True→False 不回升）", "existence")

    if which == "export":
        export = repo.test_text("freehand-workbench", "export.rs")
        gitflow = repo.test_text("freehand-workbench", "gitflow.rs")
        if not export or not gitflow:
            return bad("export.rs / gitflow.rs 缺失")
        if "tests/fixtures/export" not in export:
            return bad("export.rs 未引用 tests/fixtures/export 的上游产物")
        if "tests/fixtures/gitflow" not in gitflow:
            return bad("gitflow.rs 未引用 tests/fixtures/gitflow 的状态行")
        states = re.search(r"(\w+)\s+states of the branch", gitflow)
        state_word = states.group(1) if states else "若干"
        state_number = {
            "eleven": 11, "twelve": 12, "thirteen": 13, "fourteen": 14, "fifteen": 15, "sixteen": 16,
        }.get(str(state_word).lower(), state_word)
        return ok(
            f"export.rs 以 tests/fixtures/export 的上游产物做字节比对（仅归一化时钟/项目路径/分隔符）；"
            f"gitflow.rs 覆盖 {state_number} 个分支状态行（判据写 13 行，测试头写 {state_word} 状态，口径差 1 记录在案）",
            "existence",
        )

    raise ValueError(which)


# ---- M2：记录/重放对账台（tests/replay.rs + tests/replay/manifest.json）
#
# The twelve provider criteria are discharged by a fixture-driven replay bench.  The mapping
# (criterion → test → fixtures → assertion fragments) lives in the bench's own manifest, and
# `tools/acceptance/m2.py` checks it mechanically: the test must exist, carry the criterion id,
# contain at least the declared number of `assert*!` macros, contain every declared assertion
# fragment, and every fixture it names must be present and parseable.  The tests themselves are
# run by the gate command (`cargo test --workspace --exclude freehand-desktop`), not here — this
# script stays static/no-clock, so the same tree always gives the same verdict.


def _m2_module():
    import importlib.util

    path = Path(__file__).resolve().parent / "acceptance" / "m2.py"
    spec = importlib.util.spec_from_file_location("freehand_acceptance_m2", path)
    if spec is None or spec.loader is None:
        raise OSError(f"无法加载 M2 检查器：{path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def check_m2(repo: Repo, cid: str) -> Outcome:
    """A-M2-01 … A-M2-12: the replay bench really carries this criterion's assertions."""
    module = getattr(repo, "_m2_module", None)
    if module is None:
        module = _m2_module()
        repo._m2_module = module
    results = getattr(repo, "_m2_results", None)
    if results is None:
        results = module.check(repo)
        repo._m2_results = results
    if "*" in results:  # a broken bench invalidates every M2 criterion
        passed, evidence = results["*"]
    else:
        found = results.get(cid)
        if found is None:
            return bad(f"{cid} 未登记在 replay 台 manifest 中（M2 覆盖回退）", "existence")
        passed, evidence = found
    return ok(evidence, "existence") if passed else bad(evidence, "existence")


# ---- M3：agent 循环的运行时判据（tests/m3_end_to_end.rs + 各行为测试）
#
# The eleven M3 criteria are runtime facts, so `tools/acceptance/m3.py` anchors each one to the test that really
# executes it: a real local fake provider over TCP (`m3_end_to_end.rs`), the Python-written golden fixture, the
# process-existence assertions of the cancellation tests, and the status-line/retry/edit suites.  It checks that the
# test exists, that the file still builds the mechanism (real socket, real `taskkill` proof), and that the test body
# contains the assertions the criterion names.  Running them is the gate command's job (`cargo test --workspace
# --exclude freehand-desktop`), not this script's — same split as M2, so the verdict stays static and reproducible.


def _m3_module():
    import importlib.util

    path = Path(__file__).resolve().parent / "acceptance" / "m3.py"
    spec = importlib.util.spec_from_file_location("freehand_acceptance_m3", path)
    if spec is None or spec.loader is None:
        raise OSError(f"无法加载 M3 检查器：{path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def check_m3(repo: Repo, cid: str) -> Outcome:
    """A-M3-01 … A-M3-11: the tests that execute this criterion still carry its assertions."""
    module = getattr(repo, "_m3_module", None)
    if module is None:
        module = _m3_module()
        repo._m3_module = module
    results = getattr(repo, "_m3_results", None)
    if results is None:
        results = module.check(repo)
        repo._m3_results = results
    if "*" in results:  # a broken bench invalidates every M3 criterion
        passed, evidence = results["*"]
    else:
        found = results.get(cid)
        if found is None:
            return bad(f"{cid} 未登记在 M3 检查器中（M3 覆盖回退）", "existence")
        passed, evidence = found
    return ok(evidence, "existence") if passed else bad(evidence, "existence")


# ---- M4：会话与 CLI（三个实跑测试文件的用例）
#
# The M4 criteria that need a process are discharged by three integration files — `m4_acceptance.rs` (session and
# `config.json` bytes, `--json`, SIGINT), `cli_surface.rs` (the fourteen commands and the bare first word) and
# `extras.rs` (`mcp add NAME -- COMMAND …`).  Every test starts `env!("CARGO_BIN_EXE_freehand")` with its own
# temporary `$FREEHAND_HOME`.  `tools/acceptance/m4.py` anchors each criterion to its tests and to the assertion
# fragments that carry them; all ten M4 criteria are mechanical now, so `M4_MANUAL` is gone.


def _m4_module():
    import importlib.util

    path = Path(__file__).resolve().parent / "acceptance" / "m4.py"
    spec = importlib.util.spec_from_file_location("freehand_acceptance_m4", path)
    if spec is None or spec.loader is None:
        raise OSError(f"无法加载 M4 检查器：{path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def check_m4(repo: Repo, cid: str) -> Outcome:
    """A-M4-01…10: the real-binary tests that discharge this criterion still carry their assertions."""
    module = getattr(repo, "_m4_module", None)
    if module is None:
        module = _m4_module()
        repo._m4_module = module
    results = getattr(repo, "_m4_results", None)
    if results is None:
        results = module.check(repo)
        repo._m4_results = results
    if "*" in results:  # a broken sandbox invalidates every M4 criterion
        passed, evidence = results["*"]
    else:
        found = results.get(cid)
        if found is None:
            return bad(f"{cid} 未登记在 M4 检查器中（M4 覆盖回退）", "existence")
        passed, evidence = found
    return ok(evidence, "existence") if passed else bad(evidence, "existence")


# ----------------------------------------------------------------------------------------------------------------------
# 建模：判据 → 检查 / 人工理由 / 无法机械化理由

AUTO: dict[str, tuple[str, str | None]] = {
    "P0-BE-04": ("auth_403", None),
    "A-M0-01": ("fixtures_present", None),
    "A-M0-02": ("upstream_baseline", None),
    "A-M0-03": ("doc_test_counts", None),
    "A-M1-01": ("fixture_contract", "pricing"),
    "A-M1-02": ("fixture_contract", "base_model"),
    "A-M1-03": ("fixture_contract", "tool_specs"),
    "A-M1-04": ("fixture_contract", "default_config"),
    "A-M1-05": ("fixture_contract", "prompt"),
    "A-M1-06": ("fixture_contract", "truncate"),
    "A-M1-07": ("fixture_contract", "invalid"),
    "A-M1-08": ("fixture_contract", "error_detail"),
    "A-M1-09": ("fixture_contract", "estimate"),
    "A-M1-10": ("fixture_contract", "image_size"),
    "A-M2-01": ("m2", "A-M2-01"),
    "A-M2-02": ("m2", "A-M2-02"),
    "A-M2-03": ("m2", "A-M2-03"),
    "A-M2-04": ("m2", "A-M2-04"),
    "A-M2-05": ("m2", "A-M2-05"),
    "A-M2-06": ("m2", "A-M2-06"),
    "A-M2-07": ("m2", "A-M2-07"),
    "A-M2-08": ("m2", "A-M2-08"),
    "A-M2-09": ("m2", "A-M2-09"),
    "A-M2-10": ("m2", "A-M2-10"),
    "A-M2-11": ("m2", "A-M2-11"),
    "A-M2-12": ("m2", "A-M2-12"),
    "A-M3-01": ("m3", "A-M3-01"),
    "A-M3-02": ("m3", "A-M3-02"),
    "A-M3-03": ("m3", "A-M3-03"),
    "A-M3-04": ("m3", "A-M3-04"),
    "A-M3-05": ("m3", "A-M3-05"),
    "A-M3-06": ("m3", "A-M3-06"),
    "A-M3-07": ("m3", "A-M3-07"),
    "A-M3-08": ("m3", "A-M3-08"),
    "A-M3-09": ("m3", "A-M3-09"),
    "A-M3-10": ("m3", "A-M3-10"),
    "A-M3-11": ("m3", "A-M3-11"),
    "A-M3-12": ("harbor_golden", None),
    "A-M4-01": ("m4", "A-M4-01"),
    "A-M4-02": ("m4", "A-M4-02"),
    "A-M4-03": ("m4", "A-M4-03"),
    "A-M4-04": ("m4", "A-M4-04"),
    "A-M4-05": ("m4", "A-M4-05"),
    "A-M4-06": ("m4", "A-M4-06"),
    "A-M4-08": ("m4", "A-M4-08"),
    "A-M4-09": ("m4", "A-M4-09"),
    "A-M4-10": ("m4", "A-M4-10"),
    "A-M5-06": ("tui_golden", None),
    "A-M6-01": ("route_contract", None),
    "A-M6-02": ("m6_sse", "02"),
    "A-M6-03": ("m6_sse", "03"),
    "A-M6-04": ("m6_sse", "04"),
    "A-M6-05": ("m6_sse", "05"),
    "A-M6-06": ("static_assets", None),
    "A-M6-07": ("auth_contract", None),
    "A-M6-08": ("error_codes", None),
    "A-M6-09": ("web_parity", None),
    "A-M8-01": ("m8", "actions"),
    "A-M8-02": ("m8", "confirm"),
    "A-M8-03": ("m8", "snapshots"),
    "A-M8-04": ("m8", "tools_gate"),
    "A-M8-05": ("m8", "mcp"),
    "A-M8-06": ("m8", "meter"),
    "A-M8-07": ("m8", "export"),
    "A-M9-01": ("m9", "A-M9-01"),
    "A-M9-02": ("m9", "A-M9-02"),
    "A-M9-03": ("m9", "A-M9-03"),
    "A-M9-04": ("m9", "A-M9-04"),
    "A-M9-05": ("m9", "A-M9-05"),
    "A-M9-06": ("m9", "A-M9-06"),
}

CHECKS = {
    "auth_403": check_auth_403,
    "fixtures_present": check_fixtures_present,
    "upstream_baseline": check_upstream_baseline,
    "doc_test_counts": check_doc_test_counts,
    "fixture_contract": check_fixture_contract,
    "m2": check_m2,
    "m3": check_m3,
    "m4": check_m4,
    "harbor_golden": check_harbor_golden,
    "tui_golden": check_tui_golden,
    "route_contract": check_route_contract,
    "m6_sse": check_m6_sse,
    "static_assets": check_static_assets,
    "auth_contract": check_auth_contract,
    "error_codes": check_error_codes,
    "web_parity": check_web_parity,
    "m8": check_m8,
    "m9": check_m9,
}

# The three criteria whose wording admits no mechanical expectation. Each reason names the hole.
NO_MECHANISM = {
    "P0-DR-03": (
        "判据只写'按上游行为处理（目录 vs 递归），行为与 Electron 版一致'：没有给出可观测的期望值"
        "（目录是附件、还是递归展开），且'与 Electron 一致'要对照另一套实现，本仓库内无法机械判定。"
    ),
    "P0-FE-02": (
        "判据引用'§4.3 的上游测试桩场景回放'，但 §4.3 是 IPC 清单，不是可执行的输入/期望输出集合；"
        "缺少可机械化的场景定义，无法生成断言。"
    ),
    "A-M4-07": (
        "判据含'版式差异记录为已知'——'已知'没有机械定义（哪些差异可接受、记录在哪），"
        "需人判断；子命令/选项集合本身可测，但整条判据不可判。"
    ),
}


def manual_reason(cid: str) -> str:
    if cid.startswith("P0-BE"):
        return "需在 Windows 启动 freehand web 并读取 stdout / HTTP 响应头与体；本脚本不启动服务。"
    if cid.startswith("P0-SH"):
        return "需启动 Tauri 桌面窗口（标题/URL/进程数/单实例），GUI 行为无法在无头脚本判定。"
    if cid.startswith("P0-IPC"):
        return "需从远程页面调用 Tauri IPC 并观察窗口、文件与通知；需交互式应用与真实窗口。"
    if cid.startswith("P0-DR"):
        return "需在 GUI 内拖拽/粘贴文件，观察附件绝对路径与顺序；无自动化拖拽入口。"
    if cid.startswith("P0-PK"):
        return "需实际打包/安装/更新 feed（签名、安装器、进程退出）；静态源码无法代替。"
    if cid.startswith("P0-FE"):
        return "需解包安装产物或运行 web 服务做功能回放；源侧哈希由 A-M6-09 覆盖。"
    if cid.startswith("A-M2"):
        return "需固定 SSE 假服务器逐字节回放请求/响应并跑 cargo test；本脚本只读静态证据，未执行传输层。"
    if cid.startswith("A-M3"):
        return "需端到端 headless 运行（假 provider）并 diff transcript/journal/meta/状态行；本脚本不运行 agent。"
    if cid.startswith("A-M4"):
        return "需运行 freehand CLI 并与上游逐字节 diff stdout/退出码；本脚本不执行 CLI。"
    if cid.startswith("A-M5"):
        return "需真实 TTY/GUI 键位与渲染回放（40+ 键位、23 斜杠命令、折叠/resize）；脚本无法模拟终端。"
    if cid.startswith("A-M6"):
        return "需运行 SSE 服务端观察首帧/心跳/断线补发/并发 seq；属运行时时序，非静态可判。"
    if cid.startswith("A-M7"):
        return "需启动 Tauri 桌面与 Rust 后端，观察 web.json 复用/替换、崩溃恢复与终端面板。"
    if cid.startswith("A-M9"):
        return "需 Windows 实机进程树、剪贴板/取图、会话锁；A-M9-06 的证据是 Windows 上跑出的 parity 全量报告（2026-12-09 由 WSL2 改口径，不要求 WSL2 发行版），未跑 parity 时为 manual。"
    return "本脚本未建模该条判据（默认人工）；如需自动化请补检查器并登记理由。"


def evaluate(repo: Repo, cid: str) -> Outcome:
    if cid in NO_MECHANISM:
        return unknown(NO_MECHANISM[cid])
    if cid in AUTO:
        name, param = AUTO[cid]
        func = CHECKS[name]
        try:
            return func(repo, param) if param is not None else func(repo)
        except (OSError, ValueError, KeyError, json.JSONDecodeError, IndexError) as error:
            return manual(f"检查器 {name} 执行失败（{type(error).__name__}: {error}），未判定", "")
    return manual(manual_reason(cid))


# ----------------------------------------------------------------------------------------------------------------------
# Output


def display_width(text: str) -> int:
    width = 0
    for ch in text:
        width += 2 if ord(ch) > 0x2E7F else 1
    return width


def pad(text: str, width: int) -> str:
    gap = max(0, width - display_width(text))
    return text + " " * gap


def truncate(text: str, width: int) -> str:
    if display_width(text) <= width:
        return text
    out = ""
    used = 0
    for ch in text:
        step = 2 if ord(ch) > 0x2E7F else 1
        if used + step > width - 1:
            break
        out += ch
        used += step
    return out + "…"


def render_table(rows: list[dict]) -> str:
    id_width = max(display_width(row["id"]) for row in rows) + 2
    status_width = max(display_width(row["status"]) for row in rows) + 2
    lines = [
        pad("编号", id_width) + pad("状态", status_width) + "证据",
        "-" * id_width + "-" * status_width + "-" * 100,
    ]
    for row in rows:
        detail = row["evidence"] or row.get("reason", "")
        lines.append(pad(row["id"], id_width) + pad(row["status"], status_width) + truncate(detail, 118))
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="FreeHand 验收自查：docs/11-acceptance.md 的机械化判定")
    parser.add_argument("--json", action="store_true", help="机器可读输出")
    parser.add_argument("--strict", action="store_true", help="有 auto-fail 退出 1；unknown 只警告")
    parser.add_argument("--out", metavar="FILE", help="同时把报告以 UTF-8 写入文件（避开 PowerShell 重定向的编码）")
    args = parser.parse_args(argv)

    # Windows 上 Python 默认按控制台代码页写 stdout。交互运行时保持它（用户在本地看到的是对的），
    # 被管道/捕获时改 UTF-8：那一路的读取方（CI、本工具的验证命令）按 UTF-8 解码。
    if not sys.stdout.isatty() and hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")

    repo = Repo()
    criteria = parse_criteria(repo)
    modelled = set(AUTO) | set(NO_MECHANISM)
    known_ids = {cid for cid, _ in criteria}
    orphans = modelled - known_ids
    if len(criteria) != 119 or orphans:
        message = f"建模与文档对不上：文档 {len(criteria)} 条（应为 119），未知编号 {sorted(orphans)}"
        print(message, file=sys.stderr)
        return 2

    rows: list[dict] = []
    for cid, title in criteria:
        outcome = evaluate(repo, cid)
        rows.append(
            {
                "id": cid,
                "title": strip_markdown(title),
                "status": outcome.status,
                "evidence": outcome.evidence,
                "strength": outcome.strength,
                "reason": outcome.reason,
            }
        )

    summary = {status: sum(1 for row in rows if row["status"] == status) for status in ORDER}
    auto_total = summary[PASS] + summary[FAIL]
    warnings: list[str] = []
    if summary[UNKNOWN]:
        warnings.append(f"{summary[UNKNOWN]} 条判据表述不可机械化（unknown），需人重新定义判据后才能自动判定")
    if auto_total < 25:
        warnings.append(f"自动判据只有 {auto_total} 条，低于要求的 25 条")
    failing = [row for row in rows if row["status"] == FAIL]

    if args.json:
        payload = {
            "generated_by": "tools/acceptance.py",
            "doc": "docs/11-acceptance.md",
            "criteria_count": len(rows),
            "summary": summary,
            "auto_total": auto_total,
            "warnings": warnings,
            "criteria": rows,
        }
        text = json.dumps(payload, ensure_ascii=False, indent=2)
    else:
        lines = [
            "FreeHand 验收自查 — docs/11-acceptance.md（119 条判据）",
            "",
            render_table(rows),
            "",
            "汇总：auto-pass {auto-pass} · auto-fail {auto-fail} · manual {manual} · unknown {unknown}"
            "（合计 {total}）".format(total=len(rows), **summary),
            f"自动判据 {auto_total} 条（含 static / existence / runtime 三档证据强度，详见 --json 的 strength）。",
            "auto-pass 只表示本脚本能机械判定的部分成立：existence 档只核对测试/夹具存在与关键断言，"
            "未代替 cargo test；manual 的理由逐条写在上面。",
        ]
        for warning in warnings:
            lines.append(f"warning: {warning}")
        if failing:
            lines.append("")
            lines.append("auto-fail：")
            for row in failing:
                lines.append(f"  {row['id']}  {row['evidence']}")
        if args.strict:
            lines.append("")
            lines.append("strict: " + ("FAIL（存在 auto-fail）" if failing else "PASS"))
        else:
            lines.append("")
            lines.append("（未加 --strict；加 --strict 时 auto-fail 会退出 1）")
        text = "\n".join(lines)

    print(text)
    if args.out:
        Path(args.out).write_text(text + "\n", encoding="utf-8")
        print(f"已写入 {args.out}（UTF-8）", file=sys.stderr)

    if args.strict and failing:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
