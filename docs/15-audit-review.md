# 独立审计复核（2026-12-04）

审计来源：用本项目的安装版 FreeHand（0.1.5）跑的一次自审任务，3 个只读子 agent 分别核对 providers / agent / 文档与提交，父 agent 抽查 6 处指控。产物在
`desktop/.freehand-home/workspaces/20261203-184831-3bc82d/audit/`（`VERDICT.md` + `audit-P.md` / `audit-A.md` / `audit-D.md`，均带 `file:line`）。

方法说明：审计**未运行 `cargo`**（避免与当时的重构进程抢 target 锁），是静态核对。因此它的"缺失"判断需要我方复核后才算数。

## 总判定（采纳）

**方向一致，口径夸大**。字节级/格式级契约基本被遵守（有夹具对账），但**方法层大面积缺失**，而文档按"已过门"记账。

这条批评成立，本文件与 `docs/10-master-plan.md` 的记账已据此改写。

## 我方抽查结果

| 指控 | 核实 |
|---|---|
| `journal` 的 `turn` 恒为 0 | **成立**：`turn.rs` 三处调用没传 `turn`，`journal.rs` 缺省补 0 |
| `tool_result.duration_s` 硬编码 0.0、`chars` 把尾注算进去 | **成立**：`"duration_s": 0.0`、`chars: outcome.text.chars().count()` |
| `bash.rs` `env_clear()` 后注入全部环境 | **成立**：`shell_environment_policy` 失效，也未注入 `FREEHAND_SESSION` |
| `incomplete` 直接结束轮次（审计 A 的 C1） | **误报**：`turn.rs` 已是 `if calls.is_empty() && reply.status != "incomplete"`，与 `agent.py:1828-1831` 一致 |

审计自己把最后一条标为误报，复核确认。

## 已按审计修正的记账

| 处 | 原 | 改 |
|---|---|---|
| `10` M2 行 | "过门 / A-M2-01..12 全覆盖" | "**逻辑层过门（非全量）**"，并列出未实现的方法族；明确"138 条只覆盖已实现部分，不构成全覆盖" |
| `10` M3 行 | 只列部分未做 | 补齐：`Agent`/`Control`、inbox/steer、crash 语义、`stopped_max_*` 文案、compaction/progress/refusal、A-M3-10 |
| `10` 版本 | 0.1.2 | 0.1.5 |
| `10` 证据路径 | `verify-out-v3` | `verify-out-v7` |
| `07` 台账 | 篇末计数过时 | 以实际条目为准（当前 200 条） |

## 六处实现偏差

按 `VERDICT.md` §5.3 逐条处理，详见台账第 82 条（每条都回源码确认后处置，其中第 3 条若判定为审计误报则以测试固定上游行为）。

## 保留的分歧（我方有意偏离，非缺陷）

| 项 | 审计意见 | 我方立场 |
|---|---|---|
| `convert` 同格式返回 `None` | 文档要求返回原 list | 接口改写并已在代码注释声明；`None` = no-op 语义更贴近 Rust，**但需在文档侧改成"None=no-op"并注明与 Python 的差异** |
| `StreamFailure` 只剩一个字符串 | 06 §1.1 明令不可合并 code/body/retry_after | **接受，待改**：重试策略需要 code 与 `retry_after` |
| transport 固定 `User-Agent`/`Accept` | 上游没有 | 为穿透 Cloudflare 与网关（台账 62/64），**保留** |
| transport 把 408/409/429 并入请求重试 | 上游只重试 ≥500 | 与 `agent.py:1273` 一致，属上游本就有的第二道闸门，**保留** |

## 提交卫生（接受批评）

`a888628 feat(agent): the turn loop` 的说明描述的是代码，而 1239 行 `turn.rs` 实际随 `44f28b1 build(desktop): installer 0.1.5` 入库 —— 因为当时主循环还在写，我用 `git add -A` 把它一并带进了打包提交。之后 `4b24d91` 把前一提交的夹具算作自己的成果。

改进：**打包/发布类提交只包含打包相关文件**；写代码的 agent 还在跑时，不用 `git add -A`。

## 教训（写给下一轮）

1. "测试通过"只证明**已写部分**，不能推出"阶段过门"。过门必须按 `docs/11` 的验收编号逐条勾，缺一条就是未过门。
2. 外部审计（无论人还是模型产物）**必须抽查**：这次 6 条里 1 条是误报，若不核实就改会把对的改错。
3. 文档里的数字（版本、证据目录、条目数）会腐烂，需要随提交一起更新。

---

## 自查方法（2026-12-04 起）

两次外部审计（本文件与 `REVIEW-2.md`）发现的都是同一类问题，而这类问题**机械可查**。与其等别人发现，不如把它变成一个命令。

`tools/selfcheck.py`（`--strict` 时失败退出 1）做五件事：

| 检查 | 抓什么问题 | 对应审计发现 |
|---|---|---|
| `crate-name` | 文档里 `cargo test -p X` 指向不存在的 crate | `06` 写 `freehand-runtime`（实际 `freehand-agent`） |
| `test-count` | 文档写的测试数与仓库实际数不符 | "138 条"与"172 测试"写在同一个格子里 |
| `dead-code` | 公开枚举变体从未被构造 | `TurnEnd::Incomplete` 死变体 |
| `data-flow` | 上游归一化字段没被 Rust 结构体承载 | `SendReply` 丢掉 `incomplete_details`/`refusal`/`stop_reason`/`model` |
| `unwired` | 模块有测试但生产代码不引用 | `cleanup` 实现完成却无人调用 |

"仅测试使用"降级为提示而非失败：那是契约的一部分，不是缺陷。

### 为什么这能替代一部分人工审计

审计真正做的事是"退一步看整棵树"：字段在 A 处算出、在 B 处丢失；模块写好了却没接线；文档说 138 而代码是 205。这些都不需要理解语义，只需要**交叉比对**。脚本做的就是交叉比对。

它抓不到的是"语义错但结构对"（比如消失的 `Accept` 头、错误的舍入），那部分仍要靠逐行对照源码与夹具对账。

### 使用方式

```powershell
& "E:\Agent\FreeHand\.venv\Scripts\python.exe" tools\selfcheck.py --strict   # 提交前
cargo test --workspace --exclude freehand-desktop                            # 提交前
```

---

## 审查的来源（2026-12-04）

今天四份审查**不是外部的**，而是**本项目自己**跑出来的：用 Phase 0 交付的安装版 FreeHand（0.1.x，Tauri 壳 + 冻结 Python 后端）对 `freehand-rs` 做只读审计。

运行形态（`desktop/.freehand-home/workspaces/20261203-184831-3bc82d/`）：

| 会话 | 日志 | 产物 |
|---|---|---|
| agent | `audit/log-agent.jsonl` | `audit-A.md` |
| plan | `audit/log-plan.jsonl` | `audit-D.md`（文档与提交） |
| providers | `audit/log-prov.jsonl` | `audit-P.md` |
| 父会话 | — | `VERDICT.md`（抽查 6 条，其中 1 条自判误报） |

之后**每推进一轮就重跑一次**：

| 产物 | 时间 | 针对 |
|---|---|---|
| `VERDICT.md` | 08:36 | M2 过门 / M3 起步 |
| `REVIEW-2.md` | 09:19 | 发送层与清理层 |
| `DOC-AUDIT.md` | 09:55 | 35 份主文档、1600+ 处 `file.py:line` |
| `M3-REVIEW.md` | 10:36 | `Agent`/compaction/对账 |

## 这件事的两个含义

**一是 Phase 0 得到了一次真实负重的验证**：它读完了 2 万行文档与四个 crate，产出带 `file:line` 的报告，并抓出我自己没发现的缺陷（`SendReply` 字段蒸发、状态文件写错目录、M3 记账夸大）。这比任何"点一下能开窗"的验收都硬。

**二是我自己的自查确实更弱**：四份审查抓的问题，有三类完全可机械判定。所以有了 `tools/selfcheck.py`，并且**每抓到一类新问题就往里加一条**：

| 审查发现 | 已加入自检 |
|---|---|
| 文档 crate 名 / 测试数漂移 | `crate-name`、`test-count` |
| 死变体、字段被丢、模块未接线 | `dead-code`、`data-flow`、`unwired` |
| 文档行号失效 | `source-ref`（文件存在、行号范围、符号 ±80 行） |
| **状态文件写到会话根目录**（P0） | `state-path`（禁止直接 `join("meta.json")` 等，必须走 `state_dir()`） |

最后一条正是这次 P0 的成因，现在写错就会被拦下。

## 仍抓不到的

语义错误 —— 头少一个、舍入方向反了、判据理解错（例如我把 `A-M3-10` 理解成"取消永不 crash"）。这些只能靠**逐行对照源码**与**夹具对账**，没有捷径；审查的价值就在于它读源码比我更仔细。
