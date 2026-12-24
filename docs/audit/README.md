# 逐文件逐行差距审查（2026-12-09）

> **0.1.4 更新（2026-12-10）**：本目录审查对象已从 0.1.3 升到 0.1.4；A–E 报告正文的历史口径已在各文件头标注更正。

目的：把 **上游 Python 0.1.3**（锁在 `UPSTREAM.lock`，`E:\Agent\FreeHand`）与 **Rust 移植**（`E:\Agent\freehand-rs`）
之间所有"没实现 / 实现成占位 / 行为不一致 / 文档没登记"的点一次性挖出来，按严重度排序，作为"统一修复"的
工作清单与升级复核凭证。

## 为什么做

最近用户连续撞到三类"移植里看起来做了、其实没做"的缺陷：

| 台账 | 缺陷 | 类型 |
|---|---|---|
| #188 | 新会话丢 `api_base`（server 侧手写简化版 `new_config` 取代了 `new_config_with`） | 双实现分叉 |
| #190 | 新会话模型选择器为空（`local_discovery` 是占位：对 Chat 一律 502） | 占位实现 |
| #192 | 回复没有流式（`observed_event` 丢弃整类 `stream` 事件；读取层又是伪流式） | 事件丢失 + 读取层简化 |

共同点：**代码能编译、测试能过、文档也写了"已对齐"**，但用户一用就露馅。所以这里要求逐文件逐行对照，
不接受"看起来对"。

## 五个审查域（各一个子 agent，互不写同一文件）

| 域 | 上游 Python（逐行读） | Rust 对应（逐文件读） | 报告文件 |
|---|---|---|---|
| A runtime | `runtime/agent.py`、`runtime/providers.py`、`runtime/compaction.py`、`runtime/progress.py`、`runtime/shellenv.py`、`runtime/wincompat.py`、`prompt.md` | `crates/freehand-agent/`、`crates/freehand-providers/`、`crates/freehand-core/`（prompt/tokens/compaction 相关） | `docs/audit/A-runtime.md` |
| B server | `server.py`、`control.py` | `crates/freehand-server/`（server/routes/control/hub） | `docs/audit/B-server.md` |
| C session | `session.py`、`inputs.py`、`export.py`、`snapshots.py`、`meter.py`、`stats.py`、`limits.py`、`suggestions.py`、`modelmetadata.py`、`runtime/calltrace.py` | `crates/freehand-session/`、`crates/freehand-core/`（tokens/meter/snapshots/export 相关） | `docs/audit/C-session.md` |
| D workbench | `workbench.py`、`mcp.py`、`gitflow.py`、`terminals.py`、`terminal_theme.py`、`terminal_child.py`、`workbench_state.py`、`hooks.py`、`usercommands.py`、`daemon.py`、`integrations/` | `crates/freehand-workbench/`、`crates/freehand-core/`（pty/process 相关） | `docs/audit/D-workbench.md` |
| E ui-cli | `ui.py`、`web/`（24 文件）、`brand.py`、`style.py`、`modelicons.py`、`html_preview.py`、`cli.py`、`tui.py`、`connections.py`、`runtime/auth.py`、`runtime/copilot.py`、`copilot_bridge.py` | `crates/freehand-server/`（http/settings 里 UI 面）、`desktop/`（前端资源）、`crates/freehand-cli/`、`crates/freehand-tui/`、`crates/freehand-core/`（auth/copilot/brand 相关） | `docs/audit/E-ui-cli.md` |

## 报告格式（每个发现一条，按严重度排序）

```markdown
## P0 缺陷标题（一句话，用户可见）

- **上游**：`文件:函数/行`，行为一句话 + 关键代码摘录（3-8 行）。
- **Rust**：`crate/文件:符号`，当前实现一句话 + 关键代码摘录（3-8 行）。
- **差异**：具体不同（缺失/占位/顺序/文案/错误码/时序/并发/边界）。
- **用户影响**：用户会看到什么（报错文案、空列表、卡顿、数据错）。
- **证据**：对比方式（双端实测/单测/读码），如有实测命令与结果，写出来。
- **建议**：修复方案（改哪个函数）+ 是否要加测试 + 属于 docs/18 哪类差异。
- **状态**：`未实现` / `占位` / `行为差异` / `仅文档缺失`；已知项标 `known: 台账 #187-#192`。
```

严重度定义：

- **P0**：用户可见的错误/数据不正确/核心功能不可用（发消息失败、模型列表空、流式缺失、登录不可用、文件被写坏）。
- **P1**：功能存在但残缺（某命令选项没实现、某 provider 分支没接、某错误码不对、某页面交互缺失），用户能绕开但会困惑。
- **P2**：内部差异/文案细节/文档未登记，用户基本无感。

## 纪律

1. **只写自己的报告文件**（`docs/audit/<域>.md`）；不改任何代码、不改其它文档、不提交 git、不装软件。
2. 上游基准只读：`E:\Agent\FreeHand` 不许改动。
3. 逐文件逐行：每个上游文件至少给出一句"该文件对应 Rust 的哪里、结论（一致/差异/缺失）"。允许按函数粒度归并，
   但不许跳过整个文件。
4. 不确定的写"待确认"并列证据，不要猜。
5. 已知项（台账 187-192、docs/18 L-1…L-15）不要重复报为新缺陷，标 `known` 并说明是否已修。
6. 结论要能回答："若用户按正常路径使用，这个文件/功能会不会露馅？"

## 完成后

报告写完后，主 agent 会：

1. 合并五份报告 → `docs/18` 补全 L 系列差异条目（每条带"上游升级时怎么复核"）；
2. 在 `docs/07-reconciliation.md` 建一个"全量差距审查"台账条目，列出 P0/P1/P2 数量与清单；
3. 按 P0 → P1 顺序统一修复，每修一组跑 `build.ps1 test` + `selfcheck --strict`，并重出安装包。

## 0.1.5 细节复核（2026-12-11）

见 [I-upstream-0.1.5-details.md](I-upstream-0.1.5-details.md)：2 个 P1（自定义地址 key 变量派生、Web/TUI 取消锁内清理）+ 4 个 P2；只读，未开工。

## 本轮产出（2026-12-09）

| 报告 | P0 | P1 | P2 | 已修 |
|---|---|---|---|---|
| [A-runtime.md](A-runtime.md) | 0 | 1（WS/steer） | 2 | 0 |
| [B-server.md](B-server.md) | 1（`prompt.md`） | 2（worktree、shell share） | 4 | P0 + 2 P1 + 3 P2 |
| [C-session.md](C-session.md) | 0 | 0 | 4 | 2 |
| [D-workbench.md](D-workbench.md) | 0 | 2（worktree、hooks） | 4 | 2 P1 + 1 P2 |
| [E-ui-cli.md](E-ui-cli.md) | 0 | 2（`@file`、theme） | 4 | 1 P1（@file）+ 1 P1 部分（theme 选择）+ 3 P2 |

去重后 **1 P0 / 6 P1 / 10 P2**；已修 P0 1、P1 4（worktree、hooks、shell share、@file/图片路径）、P1 部分 1（theme 选择；着色层仍缺）、P2 6。修复与证据见各报告末尾“修复状态”，台账 193。
## 追加报告（2026-12-09）

- [F-reference.md](F-reference.md)：参考项目 `zylbeyondlimits/freehand-rs` 的源码级审查（能力/偏差/可借鉴项）。
- [G-upstream-0.1.4.md](G-upstream-0.1.4.md)：上游 0.1.3→0.1.4 的逐文件差异、端口状态与 P0/P1/P2 清单。

## 0.1.5 残余差异复核（2026-12-12）

见 [M-upstream-0.1.5-residual-2026-12-12.md](M-upstream-0.1.5-residual-2026-12-12.md)：
按“上游用户可见字符串差集 + 调用链实读 + 最小复现”复核，确认 `J`/`L` 的 5 个行为缺口已关闭；
新发现 **P0 1（ChatGPT 订阅登录未接入模型调用）/ P1 7（跨 API 切模型、TUI 登录/登出、连接文案、ACP、
快照嵌套仓库、service_tier、终端清理）/ P2 3**，只读，未改代码。

**2026-12-12 更新**：M 报告的 P0/P1/P2 已全部实现并补测试，状态见该报告 §6；不再是“只读未改代码”。

## Python 运行时深度等价审查（2026-12-12）

见 [N-py-parity-deep-audit-2026-12-12.md](N-py-parity-deep-audit-2026-12-12.md)：从上游 986 个函数反向盘点，
并用真实桌面会话产物验证调用链。确认 **P0 1 组（快照/消息/变更生命周期未走完）**、**P1 4 组（tool_output、
TUI rewind/`!`、模型发现、主题/设置键）**、**P2 3 组（退出清理、models 缓存、语法高亮）**；只读，未改代码。


## 上游源码/测试驱动深挖（2026-12-12）

见 [O-upstream-0.1.5-source-hole-audit-2026-12-12.md](O-upstream-0.1.5-source-hole-audit-2026-12-12.md)：
按上游 1,415 条测试断言反查，又修 12 处行为洞；仍保留 ACP session MCP、persistent MCP、Harbor、TUI token 原子编辑、Markdown 表格/ShellMark。

## 上游测试驱动验收矩阵（2026-12-12）

见 [upstream-acceptance-matrix-2026-12-12.md](upstream-acceptance-matrix-2026-12-12.md) 与
[upstream-matrix-2026-12-12.csv](upstream-matrix-2026-12-12.csv)：parity 124/124、acceptance strict PASS；
1,411 条上游顶层测试中 139 direct / 446 partial / 826 none（web JS 与 infra 已分离）。

- [upstream-test-gap-audit-2026-12-12.md](upstream-test-gap-audit-2026-12-12.md)：上游测试深度审查后的真实缺口清单（ACP/MCP broker、Harbor、WS 代理、hooks/snapshot/workbench 边界等）。

- [0.1.5-file-by-file-refactor.md](0.1.5-file-by-file-refactor.md)：上游 0.1.5 逐文件测试先行重构账本（46 模块/22,187 行/1,267 函数）。

- [upstream-update-playbook.md](upstream-update-playbook.md)：上游升级时如何用 `tools/upstream_update_audit.py` 定位文件/函数变化，并按测试先行账本迁移。


## 后续审计与升级报告（2026-12-13 起）

- 独立审查与等价性：`P`–`Z`（如 `P-independent-review-2026-12-13.md`、`Q-upstream-equivalence-2026-12-13.md`、`Z-review-and-next-iteration-2026-12-18.md` 等）。
- 0.1.6 升级：`upstream-update-0.1.6.md`（差异总览与模块落点）、`0.1.6-file-by-file-refactor.md`（51 文件账本）。
- 上游升级后的台账、差异登记与 parity 证据：`docs/07`（第 272 条）、`docs/18` L-93/L-97、`parity/reports/README.md`。

## 自动补全索引（2026-12-24）

以下审计文件原先未被本索引收录（`docs/README.md` 的“全部审计报告索引”现已覆盖 `docs/audit/` 全部文件）：

- [H-doc-source-crosscheck-2026-12-10](H-doc-source-crosscheck-2026-12-10.md)
- [I-source-audit-2026-12-10](I-source-audit-2026-12-10.md)
- [J-upstream-0.1.5-line-audit](J-upstream-0.1.5-line-audit.md)
- [K-rs-vs-0.1.5-full-source](K-rs-vs-0.1.5-full-source.md)
- [L-upstream-0.1.5-residual-gaps](L-upstream-0.1.5-residual-gaps.md)
- [R-external-scorecard-2026-12-13](R-external-scorecard-2026-12-13.md)
- [S-scorecard-followup-2026-12-13](S-scorecard-followup-2026-12-13.md)
- [T-independent-review-2026-12-15](T-independent-review-2026-12-15.md)
- [U-external-ports-comparison-2026-12-15](U-external-ports-comparison-2026-12-15.md)
- [V-ports-comparison-2026-12-16](V-ports-comparison-2026-12-16.md)
- [W-live-acceptance-checklist-2026-12-16](W-live-acceptance-checklist-2026-12-16.md)
- [X-line-audit-and-iteration-2026-12-16](X-line-audit-and-iteration-2026-12-16.md)
- [Y-competitor-comparison-2026-12-17](Y-competitor-comparison-2026-12-17.md)
- [upstream-anchor-drift-2026-12-14](upstream-anchor-drift-2026-12-14.md)
- [upstream-server-test-map](upstream-server-test-map.md)
