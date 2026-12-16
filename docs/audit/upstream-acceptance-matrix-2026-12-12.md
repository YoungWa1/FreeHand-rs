# 上游测试驱动验收矩阵（2026-12-12）

> 上游：`E:\Agent\FreeHand\FreeHand-0.1.5/tests`
> Rust：`E:\Agent\freehand-rs` HEAD `9fde1ad`（运行后补丁见提交记录）
> 矩阵原文：`docs/audit/upstream-matrix-2026-12-12.csv`（1,411 条顶层 test 函数；参数化展开后上游报告为 1,415 条）

> 后续更新（2026-12-12）：`test_server.py` 已按同名迁移 49/50 到
> `crates/freehand-server/tests/upstream_server.rs`，本文件 §4 的 `test_server.py` 行已过时。真实剩余缺口见
> `docs/audit/upstream-test-gap-audit-2026-12-12.md`。

## 1. 本轮实际执行结果

| 验收面 | 命令 | 结果 |
|---|---|---|
| Rust 全量测试 | `pwsh -File build.ps1 test` | **全部通过，0 failed**（各 crate 测试数见 selfcheck） |
| 上游↔Rust parity | `python tools/parity.py --all --json` | **124 / 124 pass，0 fail，0 baseline drift** |
| 机械验收 | `python tools/acceptance.py --strict` | **PASS**：70 auto-pass / 0 auto-fail / 46 manual / 3 unknown；报告 `docs/audit/acceptance-2026-12-12.json` |
| 文档/源码一致性 | `python tools/selfcheck.py --strict` | **no problems found** |

## 2. 矩阵方法与口径

- 逐文件、逐 test 函数读取上游 153 个 `test_*.py`，共 1,411 个顶层 test（参数化用例展开为 1,415）。
- 对每条上游测试名做词元化，在 Rust 的全部 `#[test]` / `#[tokio::test]` 名称里找最相近的一条：
  - `direct`：词元重合 ≥ 0.5，视为有同名/近名 Rust 测试；
  - `partial`：0.3–0.5，可能有对应但名字差异大；
  - `none`：< 0.3，**不代表一定没实现**，只表示没有可直接对上的 Rust 测试名，需要靠 parity/fixture/manual 或补测试。
- 同时按域拆分：`rust-core`（agent/providers/session/server/workbench/CLI/TUI 等 Rust 重写域）、
  `web/desktop JS`（上游 `test_web_*`/`test_browser_*`/`test_desktop_*`，测的是 vendored 前端/Tauri 壳）、
  `infra/assets`（CI、release workflow、品牌资源）。

## 3. 矩阵总览

| 域 | 上游测试 | direct | partial | none |
|---|---:|---:|---:|---:|
| rust-core | 903 | 120 | 354 | 429 |
| web/desktop JS | 462 | 17 | 89 | 356 |
| infra/assets | 46 | 2 | 3 | 41 |
| **合计** | **1,411** | **139** | **446** | **826** |

`web/desktop JS` 的 356 个 `none` 多数是浏览器交互测试，Rust 侧由 vendored `web/` 与 Tauri 壳承担，
不能用 Rust 单测名衡量；`infra/assets` 多数是 CI/发布/图标检查，不是运行时行为。

## 4. rust-core 中“没有直接 Rust 测试名”最多的文件

| 上游文件 | none | partial | direct | 说明/建议 |
|---|---:|---:|---:|---|
| `test_server.py` | 24 | 24 | 2 | 58 条 HTTP/会话行为；大量由 parity `http` 套件与 server 集成测试覆盖，但测试名不对应。建议按上游 test 名补 server 路由级用例。 |
| `test_tui_fixes.py` | 17 | 19 | 6 | 运行中输出、picker 重绘、编辑器、retry 等；本轮补了行为，但缺同名测试。 |
| `test_terminal.py` | 15 | 10 | 3 | PTY/终端行为；Windows ConPTY 与上游 POSIX 机制不同，需要平台化测试。 |
| `test_hardening.py` | 14 | 9 | 2 | hooks 后台进程、Content-Length、trash lock 等；建议逐条补。 |
| `test_runtime.py` | 14 | 11 | 2 | agent loop 端到端；部分由 parity `session`/`fuzz` 覆盖。 |
| `test_copilot.py` | 13 | 12 | 8 | Copilot 依赖官方 Python runtime，部分分支不可在纯 Rust 测试。 |
| `test_connections.py` | 12 | 10 | 0 | profile 迁移/保存/默认切换；server settings 测试存在但名字不对应，建议补同名场景。 |
| `test_providers.py` | 12 | 16 | 4 | Anthropic/DeepSeek/Gemini/OpenRouter 边界；parity provider 夹具覆盖一部分。 |
| `test_terminal_theme.py` | 12 | 3 | 1 | 终端主题/OSC；本轮补了 OSC 11/997，缺窗口化测试。 |
| `test_inputs.py` | 11 | 3 | 2 | 输入补全/附件；部分由 TUI 单元测试覆盖。 |
| `test_tui_audit.py` | 11 | 1 | 0 | paste token 原子编辑/vi；本轮补了代码，但没有同名回归测试。 |
| `test_acp_mcp.py` | 8 | 2 | 0 | ACP session MCP 最小实现已补；私有 broker 的 lease/进程组/tombstone 测试仍需专门环境。 |

## 5. 结论

- **可执行证据全部通过**：cargo test、124 条 parity、70 条 auto acceptance、selfcheck。
- **测试级等价尚未闭环**：1,411 条上游测试里只有 139 条能按名字直接对上 Rust 测试，429 条 rust-core 测试没有直接对应
  测试名。名字不对应不等于行为没实现（本轮已多次证明），但它意味着**上游升级或回归时没有同名护栏**。
- 下一步应优先按 §4 的清单补“上游 test 名 → Rust 同名/近名测试”，尤其是 `test_server.py`、
  `test_tui_fixes.py`、`test_hardening.py`、`test_runtime.py`、`test_connections.py`。
