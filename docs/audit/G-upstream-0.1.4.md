# G · 上游 0.1.3 → 0.1.4 差异与端口修复清单（2026-12-09）

> **状态更新（2026-12-10）**：本文 §1/§5 的“ACP 未实现/未完成”已被台账 #198 取代：`freehand-cli/src/acp.rs` 已实现 ACP v1 核心（`initialize/new/load/prompt/cancel/update`）；私有 MCP broker 仍属 Windows N/A（L-24）。0.1.4 parity 已重录为 124/124（0 fail / 0 drift）。

## 0. 基准变更事实

- `E:\Agent\FreeHand` 在 2026-12-09 19:41 被换成 **0.1.4**：`__version__ = "0.1.4"`，47 个 Python 文件
  （0.1.3 为 45），新增 `acp.py`（459 行）、`acp_mcp.py`（336 行）、`web/auth.js`（36 行）。
- `UPSTREAM.lock` 仍钉在 0.1.3（45 文件 / 20,558 行 / tree `2bb5b71…`），`selfcheck --strict` 已报
  `baseline changed`。本轮已重新钉到 0.1.4。
- **所有旧夹具、`docs/` 里的 `file.py:line` 引用、以及 124/124 parity 结果都只对 0.1.3 成立**，升级后必须重跑；
  本文件是 0.1.4 的差异地图，不代表已验证等价。

## 1. 逐文件差异（0.1.3 副本 `E:\Agent\upstream-v0.1.3` → 当前）

行数为 `diff` 的增/删行，仅供定位；`wincompat.py` 是我们的 Windows 补丁，不计入上游差异。

| 文件 | +/- | 0.1.4 的新行为 | 我们端口状态 |
|---|---|---|---|
| `acp.py`（新） | +459 | ACP v1 over stdio（JSON-RPC）：会话、prompt 内容块、工具调用、取消、权限；`freehand acp` 命令 | **未实现** |
| `acp_mcp.py`（新） | +336 | ACP 客户端提供的私有 MCP 连接（socket/pipe、生命周期、进程组） | **未实现** |
| `web/auth.js`（新） | +36 | 页面把 token 放进本 origin 存储，GET URL 用 ticket | **未实现（web 仍是 0.1.3 资产）** |
| `runtime/providers.py` | +25/-3 | ① Anthropic `joined_results`：连续 tool_result user 消息合并；② Mistral 托管 DeepSeek 的 effort 映射 | **未实现** |
| `runtime/agent.py` | +18/-9 | ① `state_loaded`：SessionBusy / start 失败时不再写盘；② 5xx 的 overflow 不重试；③ `context_full` 新增 “exceeded the model's context size” | ① 待核；② 待核；③ **未实现** |
| `runtime/compaction.py` | +2/-1 | overflow 文案新增同一句 | **未实现** |
| `runtime/auth.py` | +27/-3 | `User-Agent: freehand/<version>`；home 目录 0700 收紧 | UA 已有（`transport.rs:47`）；0700 在 Windows 用 ACL，需复核 |
| `runtime/copilot.py` | +13/-2 | keychain 关闭时的 `storage()`/`storage_notice()`；`invoke(data=…)` | **未实现** |
| `session.py` | +16/-6 | `send_reasoning` 进 USER_SETTINGS（已有）；skills 的 `disable-model-invocation`；`context_block(mcp_names=…)`；frozen exe 的 `own_command` | `send_reasoning` 已有；其余 **未实现** |
| `server.py` | +91/-41 | **ticket 鉴权**（GET 图片/PDF/events/file 用 30 分钟、路径限定的 ticket）；回复文件限制到工作目录/会话目录/临时目录/关联 worktree；`own_host` | **未实现** |
| `control.py` | +38/-9 | `mcp_names`/`mcp_refresh` 上下文；`rewind(force=…)`/`put_back()`；undo 冲突提示 | **未实现** |
| `snapshots.py` | +220/-48 | **三方合并**：`plan`/`_merge`/`SnapshotConflict`、`force`、`put_back`、大小写不敏感 worktree、`diff(path=…)` | **未实现** |
| `mcp.py` | +58/-8 | `alive()`、socket 归属校验（dev/ino）、`_literal` 环境变量/头不展开 | 待核 |
| `workbench.py` | +31 | `in_related_worktree` / `identity`：回复文件可来自同仓库的 live worktree | **未实现** |
| `ui.py` | +82/-20 | `clean()` **剥掉终端控制序列**；快照冲突的 force/put_back 交互 | **未实现（安全相关）** |
| `web/app.js` | +221/-60 | ticket 获取、auth.js、md.js 新版渲染、若干交互 | **仍是 0.1.3 资产** |
| `web/md.js` | +183/-58 | Markdown 渲染更新 | **仍是 0.1.3 资产** |
| `web/{app.css,index.html,i18n.js,state.js,workbench.js}` | 少 | 配套小改 | **仍是 0.1.3 资产** |
| `cli.py` | +49/-4 | `acp` 命令；`login --allow-plaintext`；doctor 的代理脱敏；copilot 明文存储同意 | **未实现** |

## 2. 修复优先级

### P0（安全/数据正确，先做）

1. **终端转义清洗**（`ui.clean`）：模型/命令文本里的 ANSI 控制序列会直接作用于终端。我们的 TUI 本轮已补。
2. **关联 worktree 的回复文件**（`server.py` + `workbench.in_related_worktree`）：0.1.4 允许回复图片来自同仓库的
   另一个 live worktree。**注意**：符号链接逃逸我们已处理（`linked_file` 先 `resolve` 再比 roots），这里只缺
   “关联 worktree”这一类根；不是符号链接漏洞。
3. **GET ticket 鉴权（行为/资产升级，不是当前安全漏洞）**：0.1.4 把页面鉴权从 cookie 改成“token 存本 origin +
   GET 用 ticket”。我们仍是 0.1.3 的 `SameSite=Strict` cookie 模型，CSRF 边界成立；但 0.1.4 的 web 资产需要
   ticket，所以升级 web 前必须先做它。
4. **快照三方合并/冲突**（`snapshots.py`）：undo/rewind 不再覆盖别人改过的同一段；`force` 与 `put_back` 可恢复。
   （我们仍是 0.1.3 的整文件回滚；这是 0.1.4 最重要的数据安全改动。）

### P1（行为正确/兼容）

5. `joined_results`（Anthropic 并行工具结果）。
6. Mistral 托管 DeepSeek effort。
7. 溢出文案（agent + compaction）。
8. skills `disable-model-invocation`、`context_block(mcp_names=…)`、frozen `own_command`。
9. Copilot 明文存储同意 + `--allow-plaintext`。
10. MCP `alive`/socket 归属/`_literal`。

### P2（新功能/资产）

11. ACP（`acp.py`/`acp_mcp.py`/`freehand acp`）——一个完整的新入口，建议单独立项。
12. web 资产升级到 0.1.4（app.js/md.js/auth.js 等）+ MANIFEST/parity 重录。

## 3. 本轮已落地（见台账 195）

- 基准重新钉到 0.1.4；本文件与 `F-reference.md`。
- 第一批低风险修复：`joined_results`、Mistral DeepSeek effort、overflow 文案、frozen `own_command`、
  ski
lls `disable-model-invocation`、TUI 终端控制序列清洗。
- 其余按上面的优先级继续；**在本轮结束前，0.1.4 的 parity/验收结论仍为空**，不得沿用 0.1.3 的全绿报告。

## 4. 验收状态（2026-12-09 收尾实跑）

`acceptance.py --strict`：**66 auto-pass / 4 auto-fail / 46 manual / 3 unknown**。4 条 auto-fail 全部是基准切换的
直接结果，不是本轮代码回归：

| 项 | 原因 | 处理 |
|---|---|---|
| `A-M0-02` | `gen_fixtures.py --check` 报 1/12 个夹具与 0.1.4 不一致 | 需按 0.1.4 重新生成并提交夹具 |
| `A-M0-03` | `docs/10` 的 workbench 测试数写 175，树内为 176 | 已改 176 |
| `A-M6-06` | vendored web 白名单 23 个，上游 0.1.4 为 24 个（新增 `auth.js`） | 需 web 资产升级 + ticket 鉴权 |
| `A-M6-09` | vendored `web/` 与上游 0.1.4 不相等（缺 `auth.js`，7 个文件有差异） | 同上；ticket 是 web 升级的前置 |

**结论**：在这些项完成前，0.1.4 的“全绿”不成立；`selfcheck --strict` 已通过（基准、测试数、源引用口径）。

## 5. 进展更新（2026-12-09 收尾）

- **已完成**：ticket 鉴权、web 资产 0.1.4、`asset_ticket`、版本 0.1.4、本地上游补丁重应用、parity 台架 Bearer/UTF-8、
  基线重录；**parity 124/124 pass（0 fail / 0 drift）**。
- **仍未完成**：ACP 服务端实际协议（`freehand acp` 目前只占位）、快照三方合并/冲突/`put_back`、Copilot 明文存储
  同意、MCP alive/socket 归属、agent `state_loaded`/5xx overflow 重试细节。它们不在 parity 登记输入内，不能由
  124/124 证明。
