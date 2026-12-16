# -*- coding: utf-8 -*-
r"""Locate what changed in a new upstream Freehand tree and map it to this Rust port.

    python tools/upstream_update_audit.py --new-root E:\Agent\FreeHand\FreeHand-0.2.0\src\freehand

The baseline is the 0.1.5 manifest + function inventory under `crates/freehand-core/tests/fixtures/`. The ledger
`docs/audit/0.1.5-file-by-file-refactor.md` supplies, for every module, its Rust target, the first tests to write and
the refactor action. The report is test-first: changed functions are listed before any implementation advice.

Exit code: 0 when the tree matches the baseline, 1 when it differs (so CI/a release script can stop), 2 on usage errors.
"""
from __future__ import annotations

import argparse
import ast
import hashlib
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_MANIFEST = ROOT / "crates/freehand-core/tests/fixtures/upstream_0_1_5_manifest.json"
DEFAULT_FUNCTIONS = ROOT / "crates/freehand-core/tests/fixtures/upstream_0_1_5_functions.json"
DEFAULT_LEDGER = ROOT / "docs/audit/0.1.5-file-by-file-refactor.md"
DEFAULT_NEW_ROOT = Path(r"E:\Agent\FreeHand\FreeHand-0.1.5\src\freehand")


def sha(text: bytes | str) -> str:
    data = text.encode() if isinstance(text, str) else text
    return hashlib.sha256(data).hexdigest()


def version_of(root: Path) -> str:
    init = root / "__init__.py"
    try:
        text = init.read_text(encoding="utf-8")
    except OSError:
        return "unknown"
    match = re.search(r'__version__\s*=\s*["\']([^"\']+)', text)
    return match.group(1) if match else "unknown"


def body_hash(node: ast.AST) -> str:
    return sha(ast.dump(node, annotate_fields=True, include_attributes=False))[:16]


def functions_of(source: str) -> dict[str, str]:
    """Top-level functions and class methods, qualified; a parent hash includes nested code."""
    tree = ast.parse(source)
    out: dict[str, str] = {}
    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            out[node.name] = body_hash(node)
        elif isinstance(node, ast.ClassDef):
            for child in node.body:
                if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef)):
                    out[f"{node.name}.{child.name}"] = body_hash(child)
    return out


def inventory(root: Path) -> dict[str, dict]:
    files: dict[str, dict] = {}
    for path in sorted(root.rglob("*.py")):
        relative = path.relative_to(root).as_posix()
        raw = path.read_bytes()
        text = raw.decode("utf-8", "replace")
        files[relative] = {
            "lines": text.count("\n") + (1 if text else 0),
            "sha256": sha(raw),
            "functions": functions_of(text),
        }
    return files


def ledger_mapping(path: Path) -> dict[str, dict[str, str]]:
    mapping: dict[str, dict[str, str]] = {}
    row = re.compile(r"^\| `([^`]+\.py)`<br>[^|]*\| `([^`]*)` \| ([^|]*) \| ([^|]*) \| (.*) \|$")
    for line in path.read_text(encoding="utf-8").splitlines():
        match = row.match(line)
        if match:
            mapping[match.group(1)] = {
                "rust": match.group(2).strip(),
                "status": match.group(3).strip(),
                "tests": match.group(4).strip(),
                "action": match.group(5).strip(),
            }
    return mapping


def compare(old: dict[str, dict], new: dict[str, dict], old_funcs: dict[str, dict[str, str]]) -> dict:
    added = sorted(set(new) - set(old))
    removed = sorted(set(old) - set(new))
    changed = []
    for name in sorted(set(old) & set(new)):
        before, after = old[name], new[name]
        if before["sha256"] == after["sha256"]:
            continue
        old_f = old_funcs.get(name, {})
        new_f = after["functions"]
        f_added = sorted(set(new_f) - set(old_f))
        f_removed = sorted(set(old_f) - set(new_f))
        f_changed = sorted(k for k in set(old_f) & set(new_f) if old_f[k] != new_f[k])
        changed.append({
            "path": name,
            "lines_before": before["lines"],
            "lines_after": after["lines"],
            "functions_before": len(old_f),
            "functions_after": len(new_f),
            "functions_added": f_added,
            "functions_removed": f_removed,
            "functions_changed": f_changed,
        })
    return {"added": added, "removed": removed, "changed": changed}


def render(report: dict, mapping: dict[str, dict[str, str]], version: str) -> str:
    lines: list[str] = []
    lines.append(f"# 上游更新审查：{version}\n")
    lines.append("> 由 `tools/upstream_update_audit.py` 生成；逐文件账本为 "
                 "`docs/audit/0.1.5-file-by-file-refactor.md`。\n")
    lines.append("## 1. 总览\n")
    lines.append("| 项目 | 数量 |")
    lines.append("|---|---:|")
    lines.append(f"| 新增文件 | {len(report['added'])} |")
    lines.append(f"| 删除文件 | {len(report['removed'])} |")
    lines.append(f"| 修改文件 | {len(report['changed'])} |")
    lines.append(f"| 新增函数/方法（按文件） | {sum(len(c['functions_added']) for c in report['changed'])} |")
    lines.append(f"| 删除函数/方法（按文件） | {sum(len(c['functions_removed']) for c in report['changed'])} |")
    lines.append(f"| 修改函数/方法（按文件） | {sum(len(c['functions_changed']) for c in report['changed'])} |")

    lines.append("\n## 2. 先写测试：按账本映射的影响\n")
    if not (report["added"] or report["removed"] or report["changed"]):
        lines.append("没有文件级差异；仍建议运行 manifest 测试与关键套件确认。\n")
    else:
        lines.append("| 上游文件 | 变化 | Rust 落点 | 先写的测试 | 动作 |")
        lines.append("|---|---|---|---|---|")
        for name in report["added"]:
            m = mapping.get(name, {})
            lines.append(f"| `{name}` | 新增 | {m.get('rust','**未登记**')} | {m.get('tests','先补账本与同名测试')} | 先补账本行、测试文件，再实现 |")
        for name in report["removed"]:
            m = mapping.get(name, {})
            lines.append(f"| `{name}` | 删除 | {m.get('rust','—')} | 删除/迁移对应测试 | 确认无行为残留，更新账本 |")
        for c in report["changed"]:
            m = mapping.get(c["path"], {})
            bits = []
            if c["functions_added"]:
                bits.append(f"+{len(c['functions_added'])} 函数")
            if c["functions_removed"]:
                bits.append(f"-{len(c['functions_removed'])} 函数")
            if c["functions_changed"]:
                bits.append(f"~{len(c['functions_changed'])} 函数")
            lines.append(f"| `{c['path']}` | 行 {c['lines_before']}→{c['lines_after']}；" +
                         ("、".join(bits) if bits else "仅行/文本变化") +
                         f" | {m.get('rust','**未登记**')} | {m.get('tests','先补账本与同名测试')} | {m.get('action','按上游 diff 逐函数对齐')} |")

    lines.append("\n## 3. 函数级差异（先定位再改）\n")
    any_funcs = False
    for c in report["changed"]:
        if not (c["functions_added"] or c["functions_removed"] or c["functions_changed"]):
            continue
        any_funcs = True
        lines.append(f"### `{c['path']}`\n")
        for label, key in (("新增", "functions_added"), ("删除", "functions_removed"), ("修改", "functions_changed")):
            if c[key]:
                lines.append(f"- **{label}**：" + "、".join(f"`{n}`" for n in c[key]))
        lines.append("")
    if not any_funcs:
        lines.append("没有可识别的顶层函数/方法变化（嵌套函数变化会体现在父函数 hash 中）。\n")

    lines.append("## 4. 测试先行步骤\n")
    lines.append("1. 在对应 `crates/*/tests/file_*.rs` 先写下表列出的上游测试名；新增文件先建账本行。")
    lines.append("2. 运行新测试，确认在旧 Rust 上失败（或断言缺失）；记录失败原因。")
    lines.append("3. 只改该文件映射的 Rust 模块；一次提交只跨一个上游文件。")
    lines.append("4. 跑 `cargo test` 对应 crate、`python tools/selfcheck.py --strict`、必要的 parity。")
    lines.append("5. 更新账本状态/行号/hash，并重生成 manifest/functions fixture（仅在测试与实现对随后）。\n")

    lines.append("## 5. 机器可读摘要\n")
    lines.append("```json")
    lines.append(json.dumps(report, indent=1, ensure_ascii=False))
    lines.append("```")
    return "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--new-root", type=Path, default=DEFAULT_NEW_ROOT)
    parser.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    parser.add_argument("--functions", type=Path, default=DEFAULT_FUNCTIONS)
    parser.add_argument("--ledger", type=Path, default=DEFAULT_LEDGER)
    parser.add_argument("--out", type=Path, help="write Markdown here instead of stdout")
    parser.add_argument("--json", action="store_true", help="print the JSON report instead of Markdown")
    parser.add_argument("--write-manifest", action="store_true",
                        help="replace the manifest/functions fixtures with the new tree (only after tests pass)")
    args = parser.parse_args(argv)

    if not args.new_root.is_dir():
        print(f"new upstream root not found: {args.new_root}", file=sys.stderr)
        return 2
    old_files = {row["path"]: row for row in json.loads(args.manifest.read_text(encoding="utf-8"))}
    old_funcs = json.loads(args.functions.read_text(encoding="utf-8"))
    new_files = inventory(args.new_root)
    report = compare(old_files, new_files, old_funcs)
    version = version_of(args.new_root)
    report["version"] = version
    report["new_root"] = str(args.new_root)
    mapping = ledger_mapping(args.ledger)

    if args.json:
        print(json.dumps(report, indent=1, ensure_ascii=False))
    else:
        text = render(report, mapping, version)
        if args.out:
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(text, encoding="utf-8")
            print(f"wrote {args.out}")
        else:
            sys.stdout.write(text)

    if args.write_manifest:
        rows = [{"path": p, "lines": d["lines"], "sha256": d["sha256"],
                 "functions": len(d["functions"])} for p, d in new_files.items()]
        args.manifest.write_text(json.dumps(rows, indent=1) + "\n", encoding="utf-8")
        args.functions.write_text(json.dumps({p: d["functions"] for p, d in new_files.items()},
                                             indent=1, sort_keys=True) + "\n", encoding="utf-8")
        print(f"updated {args.manifest} and {args.functions}")

    return 0 if not (report["added"] or report["removed"] or report["changed"]) else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
