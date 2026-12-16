#!/usr/bin/env python3
"""Compare an upstream snapshot you dropped in against the one we ported from.

The honest situation written down in `docs/16-upstream-tracking.md` is that nothing watches upstream. This script
is the part that can be automated: given two checkouts, say what changed, which of the changed files carry the
contracts our acceptance suite measures, and how far the documentation's line references have drifted.

Usage:
    python tools/upstream_diff.py --base E:\\Agent\\FreeHand --new E:\\Agent\\upstream\\FreeHand-0.2.0
    python tools/upstream_diff.py --base ... --new ... --json > report.json
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path

# Files whose contents are compared byte for byte by the acceptance suite. A change here means the port is now
# wrong, not merely out of date: request bodies, stream events, transcripts, the status line, error text.
MODEL_VISIBLE = {
    "providers.py": "请求体/流事件/错误文案（A-M2 全部）",
    "agent.py": "transcript/journal/status line/重试（A-M3 全部）",
    "compaction.py": "压缩后的 items 形状（R-M3）",
    "calltrace.py": "trace 帧与 sha（A-M2-10）",
    "session.py": "会话布局与 session.json（A-M4）",
    "server.py": "Web 路由与响应（A-M6）",
    "cli.py": "命令面与 --json（A-M4）",
    "ui.py": "headless 输出与状态行（A-M3-06）",
    "tui.py": "TUI 渲染（A-M5）",
    "meters.py": "计量与成本显示",
    "harbor.py": "harbor 定价（A-M3-12）",
}


def digest(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1_000_000), b""):
            h.update(block)
    return h.hexdigest()


def python_files(root: Path) -> dict[str, Path]:
    base = root / "src" / "freehand"
    if not base.exists():
        sys.exit(f"{root} does not look like a FreeHand checkout (no src/freehand)")
    return {str(p.relative_to(base)): p for p in base.rglob("*.py")}


def version_of(root: Path) -> str:
    init = root / "src" / "freehand" / "__init__.py"
    if not init.exists():
        return "unknown"
    for line in init.read_text(encoding="utf-8", errors="replace").splitlines():
        if line.startswith("__version__"):
            return line.split("=", 1)[1].strip().strip("\"'")
    return "unknown"


def lines(path: Path) -> int:
    return len(path.read_text(encoding="utf-8", errors="replace").splitlines())


def docs_referencing(name: str) -> list[str]:
    docs = Path(__file__).resolve().parent.parent / "docs"
    hits = []
    for doc in docs.glob("*.md"):
        if name in doc.read_text(encoding="utf-8", errors="replace"):
            hits.append(doc.name)
    return sorted(hits)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", required=True, help="the snapshot the port was written against")
    ap.add_argument("--new", required=True, help="the snapshot you just dropped in")
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    base_root, new_root = Path(args.base), Path(args.new)
    base, new = python_files(base_root), python_files(new_root)

    added = sorted(set(new) - set(base))
    removed = sorted(set(base) - set(new))
    changed = sorted(name for name in set(base) & set(new) if digest(base[name]) != digest(new[name]))

    findings = []
    for name in changed + added:
        path = new[name]
        label = MODEL_VISIBLE.get(path.name)
        findings.append(
            {
                "file": name,
                "status": "changed" if name in changed else "added",
                "lines": lines(path),
                "model_visible": label,
                "docs": docs_referencing(path.name),
            }
        )
    for name in removed:
        findings.append({"file": name, "status": "removed", "lines": 0, "model_visible": None, "docs": docs_referencing(Path(name).name)})

    report = {
        "base_version": version_of(base_root),
        "new_version": version_of(new_root),
        "added": len(added),
        "removed": len(removed),
        "changed": len(changed),
        "findings": findings,
    }

    if args.json:
        print(json.dumps(report, ensure_ascii=False, indent=1))
        return 0

    print(f"上游版本: {report['base_version']} -> {report['new_version']}")
    print(f"新增 {report['added']} / 删除 {report['removed']} / 修改 {report['changed']}")
    if not findings:
        print("\n两个快照的 src/freehand 完全一致。")
        return 0

    critical = [f for f in findings if f["model_visible"]]
    print(f"\n其中触及**模型可见契约**的 {len(critical)} 个（这些会让验收对账失效，必须逐条处理）：")
    for f in critical:
        print(f"  - {f['file']}  [{f['status']}, {f['lines']} 行]  {f['model_visible']}")
        if f["docs"]:
            print(f"      相关文档: {', '.join(f['docs'])}")

    others = [f for f in findings if not f["model_visible"]]
    if others:
        print(f"\n其余 {len(others)} 个（不直接改变可见字节，只需更新文档锚点）：")
        for f in others[:20]:
            print(f"  - {f['file']}  [{f['status']}, {f['lines']} 行]")

    print("\n下一步：")
    print("  1. 跑 tools/gen_fixtures.py --check（夹具能直接证实语义变化）")
    print("  2. 跑 tools/selfcheck.py --strict（行号漂移）")
    print("  3. 每条变更在 docs/07-reconciliation.md 记一条：复刻 / 修复 / 推迟")
    return 0


if __name__ == "__main__":
    # PowerShell's console defaults to a legacy code page; writing UTF-8 keeps the Chinese headings readable.
    try:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    except AttributeError:
        pass
    sys.exit(main())

