# H · 文档 ↔ 上游源码逐行交叉复核（2026-12-10）

范围：`E:\Agent\freehand-rs\docs` 下全部 35 份主文档 + 8 份审计文档，对照
`E:\Agent\FreeHand\src\freehand`（`UPSTREAM.lock`：0.1.4 / 47 文件 / 21,888 行 / tree `11401dfd…`）。


> **修复状态（2026-12-10）**：本报告列出的 P0/P1/P2 已按此文档全量修复并回写各规格；
> 报告正文保留为“修复前快照”，用于解释为什么这样改。当前事实以 `docs/07` 台账 #201 与各文档的
> “0.1.4 更正”段为准；已修复项包括鉴权、CLI 命令面、配置合并、provider/agent 增补、计数与基准锁。
>
方法：先按文档声称的行号定位符号，再读该符号的完整实现；对计数、版本、路由、配置键、命令面逐个用
Python 原版实跑或 `wc/grep` 复算；最后运行仓库自带 `tools/selfcheck.py --strict` 作交叉证据。

---

## 0. 结论

**文档的调研方法与大部分协议细节是可信的，但这套文档不是 0.1.4 的规格。**

- `02-*` 三份核心规格是 **0.1.1 时代**的产物：`docs/02-runtime-session-auth.md` 自己就写着
  `agent.VERSION = "0.1.1"`；`02-runtime-providers.md` 的 `PROVIDERS` 只有 3 类，`Copilot` 整类缺失；
  `02-runtime-agent-loop.md` 的 `credentials()` 没有 `google` 与 `copilot` 分支。
- 0.1.3 新增的 Copilot、`service_tier`、`fit_effort`、`modelmetadata`，0.1.4 新增的 ACP、Google Vertex、
  Bearer+ticket 鉴权、`joined_results`、`materialize_images`、`put-back`，在规格层大面积缺失。
- 因此 `docs/README.md` 的“0.1.4 对齐、parity 124/124、验收通过”与 `02/03/06-impl` 的内容**互相矛盾**：
  前者描述当前实现，后者描述 0.1.1 契约。照后者实现会得到与 0.1.4 不同的行为。

一句话：**结论层是 0.1.4，规格层是 0.1.1；两者没有完成合流。** 这不是行号漂移，而是行为契约缺失。

---

## 1. 可复跑的硬证据

```text
$ /e/Agent/.py-embed/python.exe tools/selfcheck.py --strict
[source-ref] 1667 source references checked, 242 with the quoted symbol outside +-80 lines
[upstream] baseline matches the lock (0.1.4, 47 files)
no problems found
```

`selfcheck` 只把漂移降级为 note，所以“通过”不代表行号正确。它对 `02-*` 使用的 `L###` 简写完全看不见，
而 `02-*` 的偏移最大：

| 文档引用 | 源码实际 | 偏移 |
|---|---|---|
| `providers.py` `StreamFailure` L50 | L53 | +3 |
| `iter_sse` L71 | L74 | +3 |
| `read_stream` L94 | L97 | +3 |
| `HTTPStatusError` L139 | L142 | +3 |
| `_retry_after` L147 | L150 | +3 |
| `response_timeout` L163 | L166 | +3 |
| `_text` L176 | **L196** | +20（0.1.4 插入 `image_mime`） |
| `Responses` L186 | **L206** | +20 |
| `_post` L591 | L613 | +22 |
| `Chat` L756 | **L788** | +32 |
| `MAX_TOKENS` L1019 | **L1092** | +73 |
| `PROVIDERS` L1366 | **L1579** | +213（Copilot 类插入） |

`agent.py` 的方法行号整体 +4…+14：`class Agent` 699→702、`run()` 1604→1613、`run_turn()` 1662→1671、
`account()` 1333→1347、`credentials()` 1084→1090、`main()` 1832→1846。

文件规模（文档声称 → 实际）：

| 文件 | 文档 | 实际 |
|---|---|---|
| `session.py` | 912 | **1092** |
| `runtime/auth.py` | 423 | **522** |
| `runtime/agent.py` | 1854 | **1873** |
| `runtime/providers.py` | 1597/1812 | **1812** |
| `cli.py` | 1150 | **1362** |
| `server.py` | 1148 | **1289** |
| `control.py` | 1098 | **1134** |
| `workbench.py` | 721 | **774** |
| `snapshots.py` | 352 | **575** |
| `mcp.py` | 442 | **511** |
| `ui.py` | 3081 | **3303** |
| `inputs.py` | 270 | **288** |
| `desktop/main.js` | 468 | **492** |
| `desktop/bundle_entry.py` | 9 | **42** |

全局计数（`grep -rn`）：

- 仍写着 `0.1.1` 的地方：**70 处**。
- 仍以 cookie 鉴权为准的文档：**12 份**（`03-server`、`05`、`06-impl-server`、`06-impl-desktop`、`10`、`11` 等）。
- 仍写着“55 条 / 29 GET”的地方：**32 处**。

---

## 2. P0：会让实现直接偏离 0.1.4 的契约错误

### P0-1 鉴权模型整体过期：0.1.4 是 Bearer + ticket，不是 cookie + 303

**源码事实**（`server.py`）：

- 模块注释（L8-11）：页面把 token 存在本 origin，每个请求带 `Authorization`；浏览器自己加载的 URL
  （图片、PDF、EventSource、下载、bootstrap）用 **30 分钟、路径限定**的 ticket。
- `TICKET_TTL_S = 1800.0`（L64）；`issue_ticket`（L251-262）；`ticket_allows`（L264-276）只允许
  `images/queued-images/file/pdf/events` 与 `bootstrap.js`。
- `allowed()`（L785-801）：先 Host，再 Origin，POST 必须 JSON，GET 可带 `?ticket=`；否则只认
  `Authorization: Bearer <token>`。**代码里没有 cookie。**
- `do_GET`（L840-877）：`/api/model-icons/*.svg` 与 `STATIC` **在 `allowed()` 之前**返回；`GET /?token=`
  只做 token 比对，**直接 200，不再 303、不 Set-Cookie**。
- 新路由 `GET /api/ticket?scope=…&held=…`（L893-898）；`GET /api/sessions/{sid}` 额外返回
  `asset_ticket` / `asset_ticket_expires_in`（L964-965）。

**文档事实**：

- `docs/03-interfaces-server.md` §2 整节（token/cookie/`freehand_token_{port}`/303/Set-Cookie/“EventSource
  只能靠 cookie”）描述的是 0.1.3 模型。
- `docs/06-impl-server.md` L442-487 给出 cookie 解析、cookie 名含端口、303 引导的逐行实现；
  L733 的端到端测试还断言 `document.cookie` 不含 token。
- `docs/10-master-plan.md` R-M6-08/R-M6-09、`docs/11-acceptance.md` A-M6-07 仍以 cookie 与 303 为判据。

**后果**：按文档实现，0.1.4 的 `web/auth.js` 不会工作；桌面端 `signedIn: !location.search.includes('token=')`
的检查会失败；静态资源未鉴权这一 0.1.4 新语义会被实现成 403。这是**功能性 + 安全性**双重偏离。

### P0-2 核心规格冻结在 0.1.1，0.1.3/0.1.4 的新增能力没有进入规格

| 0.1.3/0.1.4 能力 | 源码 | 文档状态 |
|---|---|---|
| `Copilot` provider（第 4 类） | `providers.py:1532-1578`、`PROVIDERS` L1579 | `02-runtime-providers.md` 的 `PROVIDERS` 只有 3 类；`enum Provider` 也只有 3 个变体 |
| Google Vertex 令牌 / `AnthropicVertex` | `auth.py:464-522`、`providers.py:1132-1155` | `02-runtime-session-auth.md` §6、§8.C 完全没有 |
| ACP v1 | `acp.py` 459 行、`acp_mcp.py` 336 行 | `03-interfaces-cli.md` 仍写“14 个顶层命令”，没有 `acp` |
| `joined_results`（Anthropic 并行 tool_result 合并） | `providers.py:1327-1345` | 规格未写 |
| `materialize_images`（本地图片路径在 wire 层解析） | `providers.py:1375-1425` | `params()` 被写成 `sendable(items)`，漏了 `joined_results` 与 `materialize_images` |
| `service_tier` | `agent.py:220`、`session.py:43-50` | `02`/`06-impl-session` 的 `USER_SETTINGS` 仍是 19 项（实际 21）、`PROVIDER_SETTINGS` 8 项（实际 9） |
| `fit_effort` / `model_efforts` | `session.py:210-260, 560-570` | 13 步合并只到 `setdefault(context_window)`，没有最后一步 effort 收敛 |
| `modelmetadata` 合并 | `session.py:510-535` | `context_window` 只写 3 步表查找，漏了 `modelmetadata.lookup` |
| `put-back`（0.1.4 快照冲突恢复） | `server.py:1219-1221`、`control.py` | `03-server` 的 P1-P26 没有；`06-impl-server` 的路由表也没有 |
| 0.1.4 ticket / `asset_ticket` | 见 P0-1 | 未写 |

### P0-3 CLI 命令面少一代：14 → 15 个顶层命令，3 → 4 个 provider

源码事实：

- `main()` 的 subparsers 包含 `acp`（`cli.py` 约 L1280），顶层为
  `login logout status models sessions trace skills mcp acp web stats doctor gc update check` = **15**。
- `providers.PROVIDERS` 有 4 个键；`--provider` 的 choices 是 `list(providers.PROVIDERS)`。
- `KEY_SERVICES` 20 项（含 bedrock、bedrock-openai、azure、azure-claude），另有 `GOOGLE_SERVICES` 2 项
  （vertex、vertex-claude）与 `copilot`。
- 顶层 `--effort` 的 choices 是 `none/low/medium/high/xhigh/max`；`login` 有 `--allow-plaintext`、
  `--region/--resource/--deployment/--project`。

文档事实：

- `03-interfaces-cli.md` L28-34 写 `__version__ = 0.1.1`；§0 写“14 个顶层子命令”；`--provider` 只列 3 个；
  `KEY_SERVICES` 表 16 项；`--effort` 缺 `none`。
- `06-impl-cli.md` 的 `#[command(version = "0.1.1")]` 与 14 变体 `Command` enum 同源。
- `19-vs-upstream-0.1.1.md` 也写“同一套 14+6”。

后果：`freehand acp` 不存在、`--provider copilot` 被拒绝、四种 0.1.3 服务的登录参数缺失。
L4 快照不可能与 0.1.4 对齐。

### P0-4 新会话配置的 13 步合并实现与 0.1.4 不同

`06-impl-session.md` §1.3 的伪代码是 0.1.1 的 13 步；0.1.4 的 `session.new_config` 还做：

- `USER_SETTINGS` 含 `service_tier`（21 项），`PROVIDER_SETTINGS` 含 `service_tier`（9 项）；
- `model_defaults` 快照有 **5** 个键（多 `service_tier`）；
- 末尾 `config["reasoning_effort"] = fit_effort(config.get("reasoning_effort"), model_efforts(config))`；
- `DEFAULT_MODELS` 含 `copilot: "auto"`；
- `context_window` 走 `modelmetadata.lookup`。

按文档实现，网页/CLI 新建会话的 `config.json` 会在 `service_tier`、effort、Copilot 默认模型、
context window 四处与 0.1.4 不同。这是**落盘字节与模型可见行为**的双重差异。

---

## 3. P1：计数、阈值与文档内部矛盾

### P1-1 路由/静态资源计数过期

- 0.1.4 新增 `GET /api/ticket` 与 `POST /api/sessions/{sid}/put-back`：
  全站计数从 **55（29 GET + 26 POST）** 变为 **57（30 GET + 27 POST）**。
  `docs/03-interfaces-server.md` §4、`docs/06-impl-server.md` §0/§5.1、`docs/10` R-M6-12/R-M6-14、
  `docs/11` A-M6-01 全部仍写 55。
- `STATIC` 实际条目 **24**（`web/` 下 24 个 `.html/.js/.css/.svg`，含 `auth.js`），文档仍写 22。
  `A-M6-06` 的“22 项可服务”、R-M6-14 的“静态 22 文件算 1 条”因此分母错误。
- workbench action 仍是 **19 GET / 18 POST**（`put-back` 是 server 的 session 路由，不是 workbench action）。
  这一点 `03/04/05/10/11` 是对的；但 `06-impl-extras.md` 开头写“POST 是 17 个 action，不是 19 个顶层 action”，
  与同一文件 §0.1 的“18 个（0.1.3）”自相矛盾，必须删掉 17 的表述。

### P1-2 基准锁的数字与哈希有三套

`UPSTREAM.lock` 是唯一事实：**0.1.4 / 47 文件 / 21,888 行 / tree `11401dfd44a2bf5d…`**。

- `docs/README.md` L42、`docs/16` L351/L354、`docs/07` 台账 195：写 **21,905 行** / tree `e4d004a85a445e6f…`。
- `docs/13-upstream-patches.md` 标题写“基准 0.1.4”，第一段却写“v0.1.3 / 45 文件 / 20,558 行 / `2bb5b71…`”；
  §3 还把 Rust UA 写成 `freehand/0.1.3`。
- `docs/19` 写 21,888 / `11401dfd…`，是对的；这说明 19 更新过，README/16/07 没跟上。

### P1-3 验收判据的数量与内容互相打架

- `docs/10` §6 写“验收编号 121 条（A-* 83 + P0-* 38）”；`docs/11` 头部与实跑写 **119 条**
  （70 auto-pass / 0 auto-fail / 46 manual / 3 unknown）。`docs/12` 又说 Phase 0 只有 16 条手工项。
- `docs/11` §8 仍保留旧实跑 **68 auto-pass / 1 auto-fail / 47 manual**，与同文件头部 70/0/46 冲突。
- `A-M1-04` 写“31 条 `_doc`”；实际 **32 条**（且 `_doc` 不含 `compaction`，覆盖 33 个配置键中的 32 个）。
- `A-M6-07` 写“303 在鉴权前”；0.1.4 已无 303。
- `A-M6-09` 写“锚定 0.1.3”；锁是 0.1.4。
- `A-M9-06` 写“上游为 `UPSTREAM.lock` 锁定的 0.1.3”；应为 0.1.4。

### P1-4 `DEFAULT_CONFIG` 的键数与序列化长度全部过期

实跑：

```text
DEFAULT_CONFIG keys = 34        # 33 配置 + _doc
_doc keys = 32                  # 缺 compaction
json.dumps(DEFAULT_CONFIG)          = 4744 chars
json.dumps(indent=1, ensure_ascii=False) = 4858 chars
```

文档：

- `docs/01` L50、`docs/05` L36、`docs/06-impl-core` L61/L217/L232/L808/L1080、`docs/11` L156：
  写 31 条 / 33 顶层键 / 97 个图标。
- `docs/06-impl-core` L808/L815 写“顶层 33（32 配置 + `_doc`）”“`_doc` 31 条”；实际 34（33 + `_doc`）、32 条。
- `docs/06-impl-core` L1335 写“`_doc` 里只有 32 条中的 31 条（没有 `compaction`）”——真实是
  **32 条 `_doc`，覆盖 33 个配置键中的 32 个，唯一缺 `compaction`**；句子本身也不自洽。
- 同一文档 L808 的 `json.dumps` 长度 4506/4617，实际 4744/4858。
- `modelicons` 文档写 `icons=97`、`svg=97`；实际 **99/99**（`models=1252`、`families=340`、
  `family_of=1982`、`heads=141` 是对的）。

### P1-5 `first_user_text` 的“崩溃点”在 0.1.4 已不存在，文档却据此做了决策

源码 `session.py:494-507`：

```python
text = text.rsplit("</context>", 1)[-1].strip()
return clip_title(text.splitlines()[0]) if text else ""
```

`if text` 已经守住了空串，`splitlines()[0]` 不会越界。`06-impl-session.md` L79/L550/L659-668/L1528-1534
仍写“已实测 IndexError”，并据此决定“不复刻、返回空串”；`docs/10` R-M4-27 又写“待决策”。
三个文档三种状态，且前提是假的。请删除该“崩溃点”，或注明它只存在于 0.1.1。

### P1-6 Anthropic 规格漏掉 0.1.4 的 wire 变换

`Anthropic.params` 实际是：

```python
messages = self.materialize_images(self.joined_results(self.sendable(agent.items)),
                                   cfg.get("workdir") or "/app")
```

`02-runtime-providers.md` §8.C.2 写成 `messages = self.sendable(agent.items)`，漏掉 `joined_results`
（并行 tool_result 合并）与 `materialize_images`（本地图片路径在发送时解析）。这会让带本地图片的
Claude 会话在 Rust 侧直接发出非法 `image` 块。

同一节还漏了 `effort in ("none","off") -> thinking {"type":"disabled"}` 分支；文档只写
`if not old: thinking={"type":"adaptive"}`，会把 `--effort none` 实现成 adaptive。

### P1-7 桌面端文档的多个“事实”已过期

- `03-interfaces-desktop-tauri.md` L7 与 `06-impl-desktop.md` L6：`main.js` 468 行；实际 **492**。
- `03-interfaces-desktop-tauri.md` L57：`main.js:5581`——`main.js` 只有 492 行，这显然是 `app.js:5581`
  的笔误；同段讨论的是渲染进程的 `rememberFolder`。
- `06-impl-desktop.md` L599-600：用“`?token=` → 303 换 cookie”作为 smoke 判据；0.1.4 没有 cookie。
- `06-impl-desktop.md` 写 `bundle_entry.py` 9 行；实际 **42**。

### P1-8 TUI 文档的标题与技术选型与已修正的 README 冲突

`03-interfaces-tui.md` 标题与 `06-impl-tui.md` 标题都写 **ratatui + crossterm**；`docs/README.md` 已在
E-P2-4 后改成“自绘 ANSI + 原生控制台（Windows VT）”，`crates/freehand-tui/Cargo.toml` 也确实没有
ratatui/crossterm。两处必须统一，否则新实现者会引入错误依赖。

`03-interfaces-tui.md` §6.2 仍写“FreeHand 本身不支持 Windows，`cli.py:992` 直接 return 2”；
`docs/13` 的 wincompat 补丁已经删掉该守卫，`cli.py` 现在原生运行。

### P1-9 `06-impl-providers` 把 Python 默认 UA 写错

`06-impl-providers.md` §3.2/§5.4 写“Python `urllib` 发 `Python-urllib/3.x`，Rust 需对齐或忽略”。
0.1.3 起 `providers._post` 在缺 header 时加 `User-Agent = agent.user_agent`（即 `freehand/<VERSION>`），
`auth.py` 也自带 `USER_AGENT`。`docs/13` §3 已记录这一点，两份文档互相矛盾。Rust 侧正确做法是发送
`freehand/0.1.4`，不是模拟 urllib。

### P1-10 `06-impl-extras` 与 `06-impl-server` 的规模/计数锚点过期

- `06-impl-extras` 开头“POST 是 17 个 action”与同文件“18 个（0.1.3）”矛盾。
- `06-impl-server` 写“代码规模锚点 server.py 1148 行、control.py 1098 行”；实际 1289/1134。
- `06-impl-server` 的路由表没有 `GET /api/ticket`、没有 `POST …/put-back`；静态仍写 22。
- `06-impl-server` §3.1 的 cookie 解析整节在 0.1.4 已不适用。

---

## 4. P2：局部错误、过期注释与不可能引用

| # | 位置 | 问题 |
|---|---|---|
| P2-1 | `06-impl-core.md` §0.1 | 把 `image_mime` 列为 `agent.py:353` 的函数；0.1.4 的 `image_mime` 在 `providers.py:171`，`agent.py` 只是 import。按此定位会改错模块 |
| P2-2 | `06-impl-core.md` §1.4.5 | 说“无扩展名路径 `with_extension` 会得 `x.json.tmp`”；Rust `with_extension("tmp")` 实际得 `x.tmp`。该段对 `with_suffix` 的类比写反了 |
| P2-3 | `06-impl-providers.md` 开头 | “`freehand-rs` 当前只有 `docs/`，无 `src/`”；仓库已有 8 个 crate。该句会误导实现者以为要从零建 |
| P2-4 | `docs/15-audit-review.md` | 写“31 份文档”“台账当前 81 条”；实际 35 份主文档、台账到 200 条 |
| P2-5 | `docs/10-master-plan.md` §1 | 标题“31 份文档”，表只列 27 行；13/14/16/17/18/19/audit 未进表。与“唯一清单”定位冲突 |
| P2-6 | `docs/audit/D-workbench.md` | 引用 `agent.py:1509-1513` 的 hook 返回写成 `f"bash: {blocked}"`；实际是 `f"bash: blocked by hook: {blocked}"`（多 5 个词，模型可见） |
| P2-7 | `docs/audit/A-runtime.md` | `queue_message` 引用 `agent.py:823-840`；实际 827-840，偏差小但同类引用未统一 |
| P2-8 | `docs/13-upstream-patches.md` §1/§2/§3 | 标题 0.1.4、正文 0.1.3/20,558/`2bb5b71`；Rust UA 仍写 `freehand/0.1.3` |
| P2-9 | `docs/03-interfaces-cli.md` §5.6 | `brand` 的 `WIDTH=8`；实际 `brand.py` 的 `WIDTH=9`（`MARK` 最长行 9） |
| P2-10 | `docs/03-interfaces-cli.md` §3.7 | `--json` 首行 `version:"0.1.1"`；实际 `__version__=0.1.4` |
| P2-11 | `docs/06-impl-cli.md` §4.3 | 所有 `--version` 期望 `freehand 0.1.1`；实际 0.1.4 |
| P2-12 | `docs/06-impl-session.md` §1.5.2 | 写“`models.json` 从未以 A 档写过”，与同段“`session.create` 的 config.json 是 A 档”并列时容易误读；实际结论对，但表述与 §1.6 的旧结论需要统一 |
| P2-13 | `docs/05-plan.md` M5 | 仍写“ratatui + crossterm”；与 README/E-P2-4 冲突 |
| P2-14 | `docs/05-plan.md` M6 | 仍写“cookie 名含端口、Bearer 覆盖 cookie”；0.1.4 无 cookie |
| P2-15 | `docs/11-acceptance.md` §3 | 验收环境说明仍写“`UPSTREAM.lock` 0.1.3” |
| P2-16 | `docs/16-upstream-tracking.md` §6/§12 | 多处“当前 0.1.3 / 45 文件 / 20,558 行”未随 0.1.4 更新 |
| P2-17 | `docs/audit/G-upstream-0.1.4.md` | §1 写 ACP“未实现”、§5 写“ACP 服务端实际协议仍未完成”；台账 198 与 README 已写“ACP v1 已实现”。G 未回填 |
| P2-18 | `docs/audit/README.md` | 标题与范围仍写“上游 Python 0.1.3”；G/F 追加后未更新头部 |
| P2-19 | `docs/07-reconciliation.md` 台账 195 | 重复 21,905 行；与同表 196 的“0.1.4”状态并存 |
| P2-20 | `docs/03-interfaces-desktop-tauri.md` §5.3 | 通知尺寸/生命周期等以 `notice.js` 为准，但同文 `main.js` 行号已整体漂移 24 行，照行号读会读错函数 |

---

## 5. 逐文档清单（35 份主文档 + 8 份审计）

图例：✅ 与 0.1.4 基本一致；🟡 主体可用但有明确过期项；🔴 契约层已过期，不能作为 0.1.4 规格。

| 文档 | 判定 | 主要问题 |
|---|---|---|
| `README.md` | 🟡 | 21,905/`e4d004a8` 与锁不符；状态段与 02/03 规格矛盾 |
| `00-overview.md` | 🟡 | `Agent` 行号 699→702；模块规模表为 0.1.1；其余架构结论正确 |
| `01-alignment.md` | 🟡 | 31 条 `_doc`→32；`tool_specs` 夹具哈希仍正确；L1 清单可保留 |
| `02-runtime-providers.md` | 🔴 | 0.1.1 规格：缺 Copilot/Google、`joined_results`/`materialize_images`、3 个 `_chat_effort` 分支；行号偏移 3–213 |
| `02-runtime-agent-loop.md` | 🔴 | 缺 Google/Copilot 凭据、422/流内编辑拒绝、`exceeded the model's context size`、`StreamFailure` 的 overflow/edited_pending 条件；行号 +4…+14 |
| `02-runtime-session-auth.md` | 🔴 | 0.1.1：缺 Google 整节、`service_tier`、`fit_effort`、`modelmetadata`、0700 收紧；`first_user_text` 崩溃点已不存在 |
| `03-interfaces-cli.md` | 🔴 | 14→15 命令、3→4 provider、16→20+2 服务、`--effort none`、`--allow-plaintext` 等；version 0.1.1 |
| `03-interfaces-tui.md` | 🟡 | 标题 ratatui/crossterm；Windows 不支持结论过期；行号随 `ui.py` 3303 漂移 |
| `03-interfaces-server.md` | 🔴 | cookie/303 整节过期；55→57 路由；22→24 静态；缺 ticket/put-back |
| `03-interfaces-desktop-tauri.md` | 🟡 | `main.js` 468→492；`main.js:5581` 不可能；cookie 假设过期 |
| `04-modules-extras.md` | 🟡 | 行数/规模过期（721→774 等）；workbench 19/18 正确；0.1.4 `put-back` 不在本模块 |
| `05-plan.md` | 🟡 | M1 31 `_doc`；M5 ratatui；M6 cookie；M4 14 命令 |
| `06-playbook.md` | ✅ | 无版本硬编码；跨模块契约仍成立（除 55 路由表述） |
| `06-impl-core.md` | 🟡 | 31/33→32/34；4506/4617→4744/4858；97→99；`image_mime` 模块位置错 |
| `06-impl-providers.md` | 🔴 | 3 类 provider；无 Copilot/Google；UA 写反；开头“只有 docs”过期 |
| `06-impl-agentloop.md` | 🟡 | 行号整体 +9；控制流/落盘时序结论正确；缺 0.1.4 恢复分支 |
| `06-impl-session.md` | 🔴 | 13 步缺 `service_tier`/`fit_effort`/Copilot/modelmetadata；`first_user_text` 崩溃点假；缺 Google |
| `06-impl-cli.md` | 🔴 | 0.1.1 命令面；无 `acp`/Copilot/新服务；测试期望 0.1.1 |
| `06-impl-tui.md` | 🟡 | 标题 ratatui；实际自绘；行号与 `ui.py` 漂移 |
| `06-impl-server.md` | 🔴 | cookie/303；55→57；22→24；缺 ticket/put-back；代码规模过期 |
| `06-impl-desktop.md` | 🟡 | 468→492；`bundle_entry.py` 9→42；cookie 303 判据过期 |
| `06-impl-extras.md` | 🟡 | 开头 17 与正文 18 自相矛盾；行号/规模过期；workbench 19/18 正确 |
| `07-reconciliation.md` | 🟡 | 历史台账可保留；台账 195 的 21,905 与锁不符；最新状态应指引到 198-200 |
| `08-phase0-frontend-desktop.md` | 🟡 | 9 invoke/7 send/3 receive 与 03/09 的 13 项表述需统一；路线本身有效 |
| `09-phase0-plan.md` | 🟡 | 版本 0.1.1、13 IPC 与 03/10 的 9+7+3 表述冲突 |
| `10-master-plan.md` | 🔴 | 31 份文档实为 35；M1 31 `_doc`；M4 14 命令；M6 cookie/55 路由；R-M4-27 假崩溃点 |
| `11-acceptance.md` | 🔴 | 119 vs 121；A-M1-04/A-M6-01/A-M6-06/A-M6-07/A-M6-09/A-M9-06 均需改 |
| `12-manual-walkthrough.md` | 🟡 | 16 项手工与 11/10 的 46/47 项不一致；P0 旧包证据 |
| `13-upstream-patches.md` | 🟡 | 标题 0.1.4、正文 0.1.3；UA 写 0.1.3；§6 数字正确 |
| `14-upstream-audit-crossref.md` | 🟡 | 审计对象 0.1.0/0.1.1；判定逻辑仍可用，需注明不适用于 0.1.4 新行为 |
| `15-audit-review.md` | 🟡 | 31 份文档/81 条台账过期；方法结论仍成立 |
| `16-upstream-tracking.md` | 🟡 | §6/§7/§12 仍是 0.1.3；树哈希错；应改为锁值 |
| `17-parity-strategy.md` | ✅ | 方法论正确；“124/124”只覆盖登记输入这一限度写得清楚 |
| `18-implementation-differences.md` | ✅ | L-1…L-27 与源码方法差异基本一致；L-24 的 fcntl 结论已被 `acp_mcp.py` 顶层 import 证实 |
| `19-vs-upstream-0.1.1.md` | 🟡 | 21,888/`11401dfd` 正确；但“14 命令/3 provider”沿用旧口径；未覆盖 0.1.4 ACP 实现后的状态 |
| `audit/A-runtime.md` | 🟡 | prompt 1152 字节正确；行号小漂移；未覆盖 0.1.4 Google/ACP |
| `audit/B-server.md` | 🔴 | “50 路径/55 路由/鉴权一致”对 0.1.4 不成立；ticket 全缺 |
| `audit/C-session.md` | 🟡 | 58 函数结论大体成立；`inputs.py` 的 `_image_file`/`wslpath` 未覆盖 |
| `audit/D-workbench.md` | 🟡 | hook 返回文案少 `blocked by hook:`；其余缺口已修结论可信 |
| `audit/E-ui-cli.md` | 🟡 | CLI 14 命令/24 文件仍是 0.1.3；0.1.4 应为 15 命令 |
| `audit/F-reference.md` | ✅ | 参考项目审查与“不可作 parity 基准”结论正确 |
| `audit/G-upstream-0.1.4.md` | 🟡 | 差异地图有价值；但 ACP 状态、parity 状态未随台账 198/README 更新 |
| `audit/README.md` | 🟡 | 范围仍写 0.1.3；应改为 0.1.4 |

---

## 6. 上游源码复核要点（独立于文档的判断）

这一节记录“源码本身是什么”，供修文档时直接引用。

### 6.1 `agent.py`

- `DEFAULT_CONFIG` 34 键 / `_doc` 32 条，`compaction` 无 `_doc`。
- `tool_specs` 给 bash 增加必填 `description` 参数；`TOOLS = tool_specs("root")`。
- `credentials()` 顺序：Copilot → google → plan_signs（ChatGPT）→ api_key → none。
- `run_turn` 的 turn 递增点在 `take_pending` 之后、compaction 之前；`max_turns` 用递增前的值。
- 持久化顺序：`flush_notes` → `append_note(status_line)` → `save_transcript` → `save_meta`。
- `save_transcript(good=False)` 与 `edited_pending` 时不覆盖 `last_good`。
- `first_user_text` 已有 `if text else ""`，不再有 IndexError。
- 编辑拒绝分支是 `exc.rejects_transcript_edit()`：400、422 的内容 schema 诊断、以及 200 流内的
  `validation_error`/`invalid_request_error` 未配对工具历史；不只是 400。
- 图片剥除接受 400/422；context overflow 文案含 `exceeded the model's context size`。

### 6.2 `providers.py`

- 四类 provider：Responses / Chat / Anthropic / Copilot。
- `_post` 默认 UA 是 `agent.user_agent`（`freehand/0.1.4`），不是 `Python-urllib`。
- `Chat.send` 对 `openrouter.ai` 加 `x-session-id`，对 `opencode.ai` 加 `x-opencode-session`。
- `Anthropic.params` = `materialize_images(joined_results(sendable(items)))`；`effort none/off` 映射为
  `thinking disabled`；`cache_control` 顶层 + 最多 3 个显式断点；`get_final_message` 后必须检查
  `stop_reason`。
- `Responses.digest` 的 message 分支写 `id: None`（显式 null），reasoning/function_call 用 `if k in it`。
- `convert` 同格式返回原 list；未知格式返回 None。
- Anthropic SDK 缺失分支在 Rust 侧应删除，不要伪造不可达错误。

### 6.3 `session.py` / `auth.py`

- `USER_SETTINGS` 21 项、`PROVIDER_SETTINGS` 9 项，均含 `service_tier`。
- `DEFAULT_MODELS` 含 `copilot: "auto"`。
- `new_config` 最后一步是 `fit_effort`；`model_defaults` 5 键。
- `context_window` 链：缓存 → 表（model/base/base.lower）→ `modelmetadata.lookup`。
- `auth.home()` 会尝试把已存在的 home 收紧到 0700；Windows 上通过 `hasattr(os,"getuid")` 守护。
- `auth` 新增 `USER_AGENT`、Vertex ADC（`google.auth`）整节；`AnthropicVertex` 用 access token。
- `acp_mcp.py` 顶层 `import fcntl`：**Windows 上 `import freehand.acp` 直接失败**，这是 L-24 的硬证据。

### 6.4 `server.py` / `control.py`

- 0.1.4：Bearer + ticket；静态资源在 Host 检查之后、鉴权之前；`GET /?token=` 直接 200。
- `ticket` 30 分钟、路径限定；`/api/sessions/{sid}` 返回 `asset_ticket`。
- `POST …/put-back` 是 0.1.4 新路由；不属于 workbench action。
- 错误映射仍是：鉴权 403、`ControlError/SettingsError` 409、未知 500、GET 裸异常 500、POST 参数 400。
- SSE 仍是 500 条环、15s `: ping`、`Last-Event-ID`；这部分文档正确。

### 6.5 `workbench.py` / 外围

- workbench 仍是 19 GET / 18 POST；`limits-install` 不在全局锁内。
- `put-back` 在 `control.py`/server 层，不在 workbench 分发表。
- `snapshots.py` 0.1.4 增至 575 行，新增 `plan/_merge/SnapshotConflict/force/put_back`；文档 352 行是 0.1.3。
- `inputs.py` 0.1.4 的 `_image_file` 支持 Windows 绝对路径 + WSL `wslpath`；文档只写 `existing` 的
  AM/PM NBSP 互换，漏了 Windows 分支。
- `modelicons` 实际 99 个图标，不是 97；`version 1.107.0`、`catalog models.dev 2026-11-30` 正确。

---

## 7. 建议修复顺序

1. **先定口径**：在 `docs/README.md` 顶部写死“规格层对应 0.1.4；`02-*` 的历史 0.1.1 部分仅作考古”。
   否则读者无法判断哪句可信。
2. **重写 3 份 `02-*` 规格**，以 0.1.4 源码为准；至少补齐 P0-2 表里的 10 项能力。若工期不允许，
   在每份文档头部加红色“0.1.1 时代，勿直接实现”，并从 README 的“权威规格”列表中移除。
3. **重写鉴权章节**（`03-server` §2、`06-impl-server` §2/§3、`10` R-M6-08/09、`11` A-M6-07）：
   删除 cookie/303，写 Bearer/ticket/静态先服务。
4. **CLI 面升级**：14→15 命令、3→4 provider、20+2 服务、`--effort none`、`--allow-plaintext` 等。
5. **计数一次性对齐**：路由 57、静态 24、DEFAULT_CONFIG 34/32、`_doc` 32、PRICING 52、workbench 19/18、
   验收 119、文档 35、台账 200。建议把这些数字放进一个 `tools/doc_numbers.py`，从源码/文件树生成，
   CI 检查文档中出现的数字。
6. **行号重锚定**：`tools/reanchor.py --write` 只在“符号唯一”时改写；`selfcheck` 的 `source-ref`
   从 ±80 行收紧到“符号必须在引用行 ±5 行内”，否则只报 note 等于没查。
7. **修复 `UPSTREAM.lock` 引用**：README/16/07/13 统一为 21,888 / `11401dfd…`；13 的标题与正文统一到 0.1.4。
8. **删除假前提**：`first_user_text` 崩溃点、`main.js:5581`、`06-impl-providers` 的“无 src”、
   `06-impl-extras` 的“POST 17”、TUI 的 ratatui 标题。
9. **验收判据逐条重写**：A-M1-04/A-M6-01/A-M6-06/A-M6-07/A-M6-09/A-M9-06；`12` 的 16 项与 `11` 的 46 项
   只能有一个口径。
10. **最后跑三件套**：`selfcheck --strict`、`acceptance.py --strict`、`parity.py --all`，并把报告路径写回
    README 状态段；在此之前不要再用“0.1.4 全绿”作为结论。

---

## 8. 仍然成立、值得保留的部分

为避免“全盘否定”造成误改，以下结论经源码复核**正确**，修文档时不要动：

- `tool_specs("root")` 的 JSON 长度 1675、sha256 `c8edeccf…b9476d`：实测完全一致。
- `prompt.md` 1152 字节、sha256 `aea7a9a8…0802c`：实测完全一致。
- `PRICING` 52 项、`LONG_CONTEXT_ABOVE=272000`、`_per_million` 必须除法：正确。
- transcript 的 `indent=1, ensure_ascii=False, + "\n"`、固定名 `.tmp`、`saved_len` 延迟更新：
  与 `agent.py` 一致。
- 状态行格式、`cost_known=False` 整段省略、`plain = max(inp-cached-written,0)`：与 `agent.py` 一致。
- `compaction.py` 的 `prepare()` 切点算法、PREFIX/SUFFIX、4800 字符/图、`(chars+3)//4`：
  与源码一致。
- SSE 的 `iter_sse` 算法、Responses 只收 `output_item.done`、Chat 有 `finish_reason` 即成功、
  Anthropic 必须 `stop_reason`：与源码一致。
- `workbench_state` 的 `(key,client,seq)`、`confirm is True` 严格布尔、snapshots 作者归属：
  与源码一致。
- `auth` 的 PKCE、127.0.0.1 回调、300s 余量、双检、`_clear_tokens` 保留 client_id：与源码一致。
- `context_block` 的结尾 `\n</context>\n\n`、40000 码点截断、用户级 AGENTS.md 在最前：与源码一致。
- `acp_mcp` 在 Windows 上不可用（顶层 `import fcntl`）：已由实跑确认，L-24 正确。

---

## 9. 一句话给决策者

**这套文档的方法论（源码逐行、夹具对账、差异台账）是合格的；问题不在方法，而在“没有做 0.1.4 的规格重生成”。
当前最危险的不是行号漂移，而是 `02-*`、`03-*`、`06-impl-*` 仍被当作 0.1.4 的权威规格使用。**
先把鉴权、CLI 命令面、配置合并、provider 四类这四块改成 0.1.4，再谈 parity 与验收；否则“124/124”只证明了
一套与文档不一致的实现。
