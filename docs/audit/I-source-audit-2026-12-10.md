# I · FreeHand 源码级深度审计 ↔ freehand-rs 全文档逐行交叉复核（2026-12-10）

范围：`E:\Agent\FreeHand\src\freehand`（Python，0.1.4）全量源码；`E:\Agent\freehand-rs\docs` 下
**35 份主文档 + 8 份审计（A–H）+ audit/README = 44 个 .md**。

方法：
1. 逐文件读源码关键路径（agent/providers/session/cli/server/workbench/prompt 等），用符号名而非行号定位；
2. 对文档里的**每一个硬数字**（行数、路由数、配置键、定价项、图标数、字节/hash、命令数、provider 数）
   用 Python 原版实跑或 `wc/grep/ls` 复算；
3. 对文档声称的**行为/时序**（主循环顺序、持久化顺序、鉴权顺序、错误分支）逐条回读源码核对；
4. 重点验证 `docs/audit/H` 声称\"已全量修复\"的项是否真的落地，找出**修复后仍残留**的矛盾。

> 这是独立复核，不复用 H 的结论；与 H 冲突处以本文的实跑为准。

---

## 0. 执行摘要

- **FreeHand 0.1.4 源码的\"骨架事实\"全部核实无误**：21,888 行 / 47 文件 / 版本 0.1.4 / 15 顶层命令 /
  4 provider / 57 路由（30 GET + 27 POST）/ workbench 19 GET+18 POST / DEFAULT_CONFIG 34 键（`_doc` 32、
  唯一缺 `compaction`）/ PRICING 52 / model-icons 99 / 静态 24 / `prompt.md` 1152 字节 7 行 202 词 /
  `tool_specs("root")` 默认档 1675 字符 sha `c8edeccf…b9476d`。
- **文档层大部分 0.1.4 契约已修正**（鉴权 Bearer+ticket、57 路由、24 静态、15 命令、4 provider、
  CLI/TUI/Server/Desktop 标题与版本号），H 报告列出的 P0 基本已回写。
- **但仍有 10 处\"修复不彻底\"的残留矛盾**（见 §3）：最典型的是 `docs/README.md` 与 `05-plan.md` 仍写
  \"GET 29 + POST 26\"（=55），与同仓 57 口径冲突；`06-impl-core.md` 附录 A.4 的 `_doc` 清单漏了
  `service_tier`（写 31、实际 32）。
- **结构性隐患未除**：`02-*` 三份核心规格**正文仍是 0.1.1**，只在顶部加了一段\"0.1.4 更正，以本节为准\"。
  跳过抬头直接读正文的实现者会照着 0.1.1 写。H 建议\"重写\"，实际只做了\"贴补丁\"。

一句话：**结论层（README/状态段）是 0.1.4 且基本正确；规格正文层仍有 0.1.1 残渣与 10 处未对齐数字。**

---

## 1. 基线核对（实跑）

```text
src/freehand 全部 .py 行数合计          = 21888        ✅ 与 UPSTREAM.lock 一致
__version__ / agent.VERSION             = 0.1.4        ✅
顶层 CLI 子命令                          = 15（含 acp、check、update）  ✅
providers.PROVIDERS                      = 4（responses/chat/anthropic/copilot）✅
全站路由（按 docs/03 编号口径）           = 57 = 30 GET + 27 POST  ✅
workbench action                         = 19 GET / 18 POST      ✅
DEFAULT_CONFIG 顶层键                    = 34（33 配置 + _doc）   ✅
_doc 条数                                = 32（含 service_tier；缺 compaction）✅
PRICING 项数                             = 52                    ✅
model-icons                              = icons 99 / svg 99 / models 1252 / families 340
                                           / family_of 1982 / heads 141   ✅
web/ 可服务静态（.html/.js/.css/.svg）    = 24                    ✅
prompt.md                                = 1152 字节 / 7 行 / 202 词   ✅
tool_specs("root") 默认 json.dumps        = 1675 字符 / sha256 c8edeccfa337…  ✅
```

复算命令（可复跑）：

```bash
cd /e/Agent/FreeHand
wc -l src/freehand/*.py src/freehand/runtime/*.py src/freehand/integrations/*.py | tail -1
grep -n "add_parser\|sub.add_parser" src/freehand/cli.py          # 数 15 个顶层
python -c "import sys;sys.path.insert(0,'src');from freehand.runtime import agent as a;import json,hashlib;\
print(len(a.DEFAULT_CONFIG),len(a.DEFAULT_CONFIG['_doc']),len(a.PRICING));\
print(len(json.dumps(a.tool_specs('root'))), hashlib.sha256(json.dumps(a.tool_specs('root')).encode()).hexdigest())"
ls src/freehand/web/ | grep -E '\.(html|js|css|svg)$' | wc -l     # 24
```

---

## 2. 源码行为核验（文档声称 vs 源码事实）

以下为文档中\"行为级\"断言，逐条回读源码，**全部成立**（保留，不要改）：

| 断言 | 源码位置 | 结论 |
|---|---|---|
| 主循环 `run_turn`：先 `load_transcript_if_edited`→`flush_notes`→`take_pending`→`turn+=1`→`compact_context`→`call_model`→逐 call 执行→`append_note(status_line)`→`save_transcript`→`save_meta` | agent.py:1671-1843 | ✅ 顺序完全一致 |
| `max_turns` 用\"本轮起始 turn\"差值判定，而非全局累计 | agent.py:1676,1682 | ✅ |
| 持久化顺序 `flush_notes → append_note(status_line) → save_transcript → save_meta` | agent.py:1835-1839 | ✅ |
| `save_transcript(good=False)` 或 `edited_pending` 时不覆盖 `last_good` | agent.py:1002-1003 | ✅ |
| 编辑被拒回滚条件：`rejects_transcript_edit()`（400/422/200 流内校验）+ `last_good` 存在 + `edited_pending` | agent.py:1720-1729 | ✅ |
| `first_user_text` 已有 `if text else ""`，**不存在 IndexError** | session.py:650-664 | ✅（旧文档的\"崩溃点\"是 0.1.1 假前提） |
| `credentials()` 顺序 Copilot→google→plan_signs→api_key→none | agent.py:1090-1103 | ✅ |
| 图片剥除接受 400 **和 422**；overflow 正则含 `exceeded the model's context size` | agent.py:1732-1764 | ✅ |
| Anthropic `params = materialize_images(joined_results(sendable(items)))`；`effort none/off → thinking disabled` | providers.py（Anthropic 类） | ✅ 文档 0.1.4 更正段正确 |
| `_post` 默认 UA = `freehand/<VERSION>`，非 `Python-urllib` | providers.py:613+ | ✅ |
| 状态行格式 `[harness] turn N \| context X / W tokens \| total in I (cached C) out O \| $cost \| T min elapsed` | agent.py:1580-1586 | ✅ |
| SSE：`hello` 首帧 + `Last-Event-ID`/`after` 补发 + 15s `: ping` + 500 条环 | server.py:1053-1091 | ✅ |
| 鉴权：`allowed()` 先 Host→Origin→POST 必须 JSON→`?ticket=`→`Authorization: Bearer`，**无 cookie** | server.py:873-893+ | ✅ |
| `GET /?token=` 直接 200（无 303/Set-Cookie）；静态在 `allowed()` 之前 | server.py:857-876 | ✅ |

---

## 3. 仍然存在的具体缺陷（P 级清单，行号为文档当前行号）

> 这些是 H 报告\"已全量修复\"之后**仍然残留**的问题，均可直接定位修改。

### P2-1 `docs/README.md:71` 路由数字自相矛盾

```
| Web | `freehand web` | axum + SSE | GET 29 条 + POST 26 条路由…
```
同文件 `:78` 又写\"57 条路由\"，`03-interfaces-server.md`、`06-impl-server.md` 都已是 **57 = 30+27**。
**改**：`GET 30 条 + POST 27 条（合计 57）`。

### P2-2 `docs/05-plan.md:105` 同上

```
**验收**：GET 29 条 + POST 26 条路由逐条通过；
```
**改**：30 GET + 27 POST（57）。

### P2-3 `docs/06-impl-core.md:1348` `_doc` 清单漏 `service_tier`

```
`_doc`（31）：
model, api_base, … reasoning_summary, progress_updates, …
```
实际 `_doc` 是 **32 条**，`service_tier` 位于 `reasoning_summary` 之后（第 10 位）。本文 `:217/:809/:815/:1335`
已写对 32，仅附录 A.4 这份逐字清单还是旧的 31 条。**改**：标题 32，插入 `service_tier`。

### P2-4 `docs/07-reconciliation.md:259`（台账 #180）括号口径过期

```
**注意**：`docs/03` 的 55 条路由编号（29 GET + 26 POST）是另一套全站计数…
```
`docs/03` 现在明写 57（30+27）。**改**：\"`docs/03` 的 57 条路由编号（30 GET + 27 POST）\"。

### P2-5 `docs/03-interfaces-tui.md:6-7` 文件行数过期

```
…`ui.py`(3081 行)… `inputs.py`(270)…
```
实测 `ui.py` = **3303**、`inputs.py` = **288**（`wc -l`）。**改**：3303 / 288。

### P2-6 `docs/03-interfaces-desktop-tauri.md:635` 与 `:7` 自相矛盾

```
:7   …`desktop/main.js` 492 行…
:635 现有 Electron 壳（468 行 `main.js` + 4 个辅助脚本）…
```
实测 `main.js` = 492 行。**:635 的 468 是 0.1.3 值**。**改**：492。

### P2-7 `docs/06-impl-extras.md:331` 标题写死旧 action 数

```
### 1.6 共享的进程 / 路径 / 配置助手（必须先写，17 个 action 全依赖）
```
同文件 `:18-19` 已写 GET 19 / POST 18。**改**：\"19 GET / 18 POST 全依赖\"（或合计 37）。

### P2-8 `docs/README.md:81` web 体量过期

```
`web/` 是 700KB 的纯 JS（`app.js` 265KB、`workbench.js` 130KB、`app.css` 125KB 等）
```
实测：`app.js` 303,845 B（≈297 KiB）、`workbench.js` 168,171 B（≈164 KiB）、`app.css` 135,859 B（≈133 KiB）。
整个 `web/` 已明显超过 700KB。**改**：按字节复算后重填（或删掉具体 KB 只留量级）。

### P2-9 `docs/00-overview.md:35` 行号锚点与规模表

```
`Agent` 类位于 `runtime/agent.py:699`，主循环体在 `:821` 之后。
```
实测 `class Agent` = **702**，主循环 `run_turn` = **1671**（while 在 1680），`:821` 是 `_check_cancel` 尾部。
本文 `:85` 的模块规模表是\"0.1.1 快照\"（明确标注，但 `agent.py 1701 行` 与实测 1873、`providers 82KB` 均旧）。
**改**：`Agent`→702，主循环→`run_turn`（1671）；规模表加一句\"仅供量级参考，权威见 `UPSTREAM.lock`\"。

### P2-10 台账 `#196` 与 `README`/`#198` 对 ACP 的结论冲突

- `docs/07:292`（#196）写\"ACP 服务端实际协议（CLI 命令目前只占位）\"；
- `docs/07:296`（#198）与 `docs/README.md:40` 写\"ACP v1 已实现（initialize/new/load/prompt/cancel/update）\"。

两条都在同一台账里，读者无法判断哪个是当前态。**改**：在 #196 增加\"已被 #198 取代\"的指针（同其它条目的回填风格）。

### 结构性问题：`02-*` 正文仍是 0.1.1

`02-runtime-providers.md` / `02-runtime-agent-loop.md` / `02-runtime-session-auth.md` 三份都在顶部加了
\"0.1.4 更正（优先于下文）\"，但**正文的 `L###` 行号、`PROVIDERS` 三元素、`USER_SETTINGS` 19 项、13 步合并、
无 Google/Copilot 分支**等仍是 0.1.1。只贴抬头意味着：任何按小节跳读的人会拿到过期契约。
**建议**（同 H §7）：要么真正重写这三份正文，要么在每节标题上加\"⚠ 0.1.1 历史\"并从 README 的\"权威规格\"
列表移除，避免被当作可执行规格。

---

## 4. 已核实无误、务必保留的部分

- `tool_specs("root")` 默认档 **1675 字符 / sha256 `c8edeccfa337ba7260339e3b7267b05713b45303522e2b31119970ac67b9476d`**
  —— `06-impl-core.md:797` 正确（注意用 `json.dumps` 默认参数，不是 compact）。
- `prompt.md` **1152 字节 / 7 行 / 202 词**，sha `aea7a9a8…0802c` —— 多处一致。
- `DEFAULT_CONFIG` 序列化长度：compact **4744**、`indent=1,ensure_ascii=False` **4858** —— `06-impl-core.md:810-811` 正确。
- `PRICING` 52 项、`LONG_CONTEXT_ABOVE=272000`、`_per_million` 除法 —— 正确。
- workbench **19 GET / 18 POST**；`put-back` 属 server 的 session 路由、不在 workbench 分发表 —— 正确。
- 静态 **24** 项；`file-icons.LICENSE`、`web/utils` 不对外 —— `06-impl-server.md:855` 正确。
- 四类 provider、Google/Vertex/`AnthropicVertex`、Copilot 桥、ACP v1 —— 0.1.4 更正段与源码一致。
- `03-interfaces-cli.md` 已改 15 命令 / 0.1.4 / `acp`；`06-impl-cli.md` 版本、`--version` 期望均 0.1.4。
- `03-interfaces-server.md` §2 已改 Bearer+ticket，无 cookie/303；`06-impl-server.md` 无 cookie、57/24 正确。
- `03-interfaces-tui.md` 标题已改\"自绘 ANSI\"，并用一处说明覆盖正文的 ratatui 段落。
- 验收总数口径 **119 条**（70 auto-pass / 0 auto-fail / 46 manual / 3 unknown）已在 `11` 统一。
- 文档总数 **35 主 + 8 审计 = 44**，与 `10-master-plan` 的清单一致（H 曾质疑\"35 份\"，实为 35 主文档，成立）。

---

## 5. 逐文档判定（当前态）

| 文档 | 判定 | 残留问题 |
|---|---|---|
| `README.md` | 🟡 | `:71` 29+26 路由（P2-1）；`:81` web KB 过期（P2-8） |
| `00-overview.md` | 🟡 | `:35` Agent 699/821 行号（P2-9）；规模表 0.1.1 |
| `01-alignment.md` | ✅ | — |
| `02-runtime-providers.md` | 🟡 | 正文 0.1.1，仅顶部更正（结构性问题） |
| `02-runtime-agent-loop.md` | 🟡 | 同上 |
| `02-runtime-session-auth.md` | 🟡 | 同上 |
| `03-interfaces-cli.md` | ✅ | 已对齐 15 命令/0.1.4/acp |
| `03-interfaces-tui.md` | 🟡 | `:6-7` ui.py/inputs.py 行数（P2-5） |
| `03-interfaces-server.md` | ✅ | 57/24/Bearer+ticket 已对 |
| `03-interfaces-desktop-tauri.md` | 🟡 | `:635` 468 行（P2-6） |
| `04-modules-extras.md` | ✅ | 19/18 正确 |
| `05-plan.md` | 🟡 | `:105` 29+26（P2-2） |
| `06-playbook.md` | ✅ | — |
| `06-impl-core.md` | 🟡 | A.4 `_doc` 31 漏 service_tier（P2-3） |
| `06-impl-providers.md` | 🟡 | 0.1.1 正文；应由 `02` 更正段覆盖 |
| `06-impl-agentloop.md` | ✅ | 时序/控制流正确 |
| `06-impl-session.md` | ✅ | 13→14 步、崩溃点已更正 |
| `06-impl-cli.md` | ✅ | 版本/命令面 0.1.4 |
| `06-impl-tui.md` | ✅ | 自绘说明已加 |
| `06-impl-server.md` | ✅ | 57/24/无 cookie |
| `06-impl-desktop.md` | ✅ | 492/42 已对 |
| `06-impl-extras.md` | 🟡 | `:331` 17 action（P2-7） |
| `07-reconciliation.md` | 🟡 | #180 55/29+26（P2-4）；#196 vs #198 ACP（P2-10） |
| `08`–`09` | ✅ | — |
| `10-master-plan.md` | ✅ | 57/19+18 正确；§13 已标注为旧快照 |
| `11-acceptance.md` | ✅ | 119 条统一 |
| `12`–`18` | ✅ | 方法论正确 |
| `19-vs-upstream-0.1.1.md` | ✅ | 21,888/`11401dfd` 正确 |
| `audit/A`–`H`、`audit/README` | 🟡 | A–H 作为历史审计可保留；H 正文是\"修复前快照\"，其 §3 列的数字**不应再被当作当前缺陷**（多数已修） |

---

## 6. 建议（按性价比排序）

1. **一次性改掉 10 处数字残留**（P2-1…P2-10）：都是单行、零风险的等价修正。
2. **给 `02-*` 正文做\"物理隔离\"**：在每份文件头把\"本文正文=0.1.1，勿直接实现\"写成红字，并从
   `docs/README.md` 的\"权威规格\"表里把它们降级；否则贴补丁永远追不上。
3. **把硬数字收敛到一处**：`tools/doc_numbers.py` 从源码 `wc/grep/python` 生成
   （21888/47/15/4/57/30/27/19/18/34/32/52/99/24/1152/1675/hash），CI 校验文档里出现的这些数字，
   避免\"改一处漏三处\"。
4. **台账交叉引用统一**：被取代的历史条目（#180、#196 等）都补\"已被 #NNN 取代\"指针，像其它条目一样。
5. **行号策略**：`selfcheck --strict` 只把漂移降级为 note，等于没查；把 source-ref 收紧到\"符号在引用行 ±5 行\"，
   或全面改为\"文件 + 符号名\"（docs/README 已承认行号会漂）。

---

## 7. 一句话给决策者

**源码骨架零差错、文档结论层基本正确；真正要做的不是再\"审\"一遍，而是把 10 处单行数字残留改掉、
把 `02-*` 正文从\"贴补丁的 0.1.1\"升级为真正的 0.1.4 规格。** 在这之前，\"124/124 parity\"只证明
登记输入等价，且仍有一份规格文档会把人带回 0.1.1。
