# 上游升级定位与测试先行更新手册

> 目标：上游从 0.1.5 升到新版本时，**先定位哪些文件/函数变了、影响哪些 Rust 落点和测试**，再按逐文件账本
> 测试先行迁移。不要先重录 parity/fixture，也不要先改实现。
>
> 关联：`0.1.5-file-by-file-refactor.md`（逐文件账本）、`UPSTREAM.lock`（基线指纹）、
> `crates/freehand-core/tests/fixtures/upstream_0_1_5_{manifest,functions}.json`、`tools/upstream_update_audit.py`。

## 1. 三类触发信号

| 信号 | 检查 | 含义 |
|---|---|---|
| 上游仓库发布了新 tag / 新目录 | `python tools/upstream_update_audit.py --new-root <新源码根>` | 文件/函数级差异 |
| `UPSTREAM.lock` 的 tree/hash 变了 | `python tools/upstream_lock.py --verify` | 基线快照被替换/打补丁 |
| manifest 护栏失败 | `cargo test -p freehand-core --test upstream_source_manifest` | 46 个模块的行数/函数数/hash 漂移 |

三者任一触发都必须走本手册，不能只重录 baseline 让测试变绿。

## 2. 一条命令定位差异

```powershell
python tools/upstream_update_audit.py `
  --new-root E:\Agent\FreeHand\FreeHand-0.2.0\src\freehand `
  --out docs/audit/upstream-update-0.2.0.md
```

输出：

1. **总览**：新增/删除/修改文件数，新增/删除/修改函数数。
2. **影响表**：每个变化文件 → 账本里的 Rust 落点、先写的测试、动作；新文件标 `**未登记**`。
3. **函数级差异**：每个变化文件列出新增/删除/修改的顶层函数和类方法。
4. **测试先行步骤**。
5. **机器可读 JSON**（`--json` 可只输出这段）。

退出码：`0` 无差异；`1` 有差异（可作 CI/发布闸门）；`2` 路径错误。

### 2.1 函数级口径

- 函数/方法用 `ast.dump(..., include_attributes=False)` 的 SHA256 前 16 位；
- 类方法限定为 `Class.method`；
- 父函数 hash 覆盖其嵌套函数，所以嵌套变化会显示为父函数“修改”；
- 仅顶层函数和类方法入表；模块级 `if/try` 内的函数不单独列名，但会体现在文件 hash 和父模块变化中。

## 3. 先写测试，再改实现

对报告 §2/§3 的每一条变化：

1. **建账**：若文件新增/删除，先改 `0.1.5-file-by-file-refactor.md`（或新版本账本）对应行；Rust 落点可为
   `tbd`，但不能留空。
2. **先写测试文件**：在账本“先写的测试”列对应的 `crates/*/tests/file_*.rs` 增加上游同名测试；
   新模块先建 `file_<module>.rs`。
3. **跑红**：新测试必须在当前 Rust 上失败；若直接通过，说明断言不足，先补断言/边界。
4. **只改对应 Rust 模块**：一次提交只跨一个上游文件；共享类型变更单独提交。
5. **跑双套**：对应 `cargo test` + 上游同名测试语义 + `python tools/selfcheck.py --strict`；
   涉及 HTTP/CLI 的再加 `tools/parity.py`/`tools/acceptance.py`。
6. **最后更新文档与指纹**：账本状态、行号/hash、`UPSTREAM.lock`、manifest/functions fixture、安装包记录。

## 4. 何时更新 lock / manifest / functions fixture

顺序不能反：

```text
新上游目录
  → upstream_update_audit.py（旧 fixture 对比，产出报告）
  → 写新测试（红）
  → 更新账本（新行号/hash/Rust 落点/测试名）
  → 更新 manifest + functions fixture（--write-manifest）
  → 实现 Rust，跑绿
  → tools/upstream_lock.py --baseline <新根>（更新 UPSTREAM.lock）
  → 文档/安装包
```

`--write-manifest` 只应在“新测试已写、账本已改”之后运行；它只改 fixture，不改状态/结论。

```powershell
python tools/upstream_update_audit.py --new-root <新根> --write-manifest
python tools/upstream_lock.py --baseline <新根>
```

## 5. 如何读报告（示例判断）

| 报告现象 | 处理 |
|---|---|
| 文件 hash 变、无函数差异 | 注释/格式/常量变化；先看 diff，仍要跑该文件测试，账本 hash 更新 |
| 某函数“修改” | 先写该函数对应行为测试；多数是文案/边界/默认值 |
| 新增函数 | 先建测试；若为新能力，账本新增“先写的测试”与 Rust 落点 |
| 删除函数 | 先确认无 Rust 行为依赖；删除/迁移对应测试，记录平台差异 |
| 新增 Python 模块 | 账本必须新增一行；未登记视为失败 |
| 仅 `tui.py`/`ui.py` 函数修改 | 先判断是可见行为还是 rich 内部；只搬行为/键位/文案，不逐行搬渲染内部 |
| `acp_mcp.py` 修改 | 归入 broker 批次；先写 lease/owner/进程组/tombstone 测试 |
| `integrations/harbor.py` 修改 | 宿主 shim 仍为 Python；同步 `tools/harbor` 与 `--harbor-root` 契约 |

## 6. CI / 发布闸门

建议在升级分支执行：

```powershell
python tools/upstream_update_audit.py --new-root <新根> --json   # 必须人工看过
cargo test -p freehand-core --test upstream_source_manifest
python tools/upstream_lock.py --verify
python tools/selfcheck.py --strict
```

`upstream_update_audit.py` 的 `1` 不是失败，而是“有变化，必须走本手册”；只有无变化时才应返回 `0`。

## 7. 平台差异判定

以下变化可标为“平台等价”，但仍需在账本写明：

- POSIX pty / Unix socket / `fcntl` lease → Windows ConPTY / loopback TCP + state 文件；
- rich/prompt_toolkit 内部渲染 → Rust 自绘 TUI 的可见行为；
- 官方 Copilot Python SDK 分支 → Rust 原生 bridge 协议；
- Harbor 宿主 `BaseAgent` → 必需 Python shim，容器 runtime 用 Rust。

平台差异不是“未实现”；凡是用户可见的行为差异，仍按测试先行补齐。

## 8. 每轮升级的交付清单

- [ ] `docs/audit/upstream-update-<version>.md` 已生成并人工审阅。
- [ ] 账本中新增/删除/修改模块均有一行，含 Rust 落点、先写测试、状态。
- [ ] 新测试先红后绿；对应 crate 全绿。
- [ ] manifest + functions fixture 与 `UPSTREAM.lock` 已更新，`--verify` 通过。
- [ ] `selfcheck --strict` 无新增问题。
- [ ] 需要交付时重出安装包，并把版本/hash 写入 `docs/README.md`、`docs/16`、`docs/07`。
