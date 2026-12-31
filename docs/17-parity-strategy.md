# 如何验证"原原本本"地从上游重构（验证策略）

> 回答一个问题：全部里程碑做完之后，凭什么说这是**忠实重构**，而不是"看起来像"。

## 当前状态（2026-12-31）

- 最新差分报告：`parity/reports/parity-0.2.2-2026-12-30.json`（上游 0.2.2 / tree `1f4a9ef5…`；cli 39 / http 40 / session 5 / fuzz 40 = **124/124 pass，0 fail / 0 drift**；含 `generated_at` / `upstream.version` / `upstream.tree_sha256` / `source_digest`，与 `UPSTREAM.lock` 一致）。
- `parity/baselines` 124 条均已按 0.2.2 重录（`source.lock.version=0.2.2`）；重录环境（从 git 历史 `d7c65f9` 临时恢复台架 + `E:/Agent/FreeHand/.venv` Python 3.13.9 + 上游 `FreeHand-0.2.2` 原生 Windows 运行）与归一化（`FreeHand-rs` 产品名与本地页面脚本、忽略 `context_prompt`、CSP `frame-src` 顺序/精确预览端口、`opencode-go` 凭据条目、随机快照 commit id、可写子进程临时目录、crash seed 等 transcript 落盘）见 `parity/reports/README.md`。
- 0.2.2 重录后 `A-M9-06` 为 auto-pass；R7 加固后 `check_m9_parity` 校验 totals/suites/provenance/基线锁与 guard 报告哈希（报告哈希 `274dae684da2f8abf4126d677fffdb91ba59494bacde62797166e300d8b0f18a`，guard recorded 219 文件/45 cases）。验收 119 条当前实测 101 auto-pass / 18 manual / 0 existence / 0 auto-fail（无交互式桌面时约 94/25；门禁阈值 Windows 85/34、非 Windows 78/41）。仓库内仍无 `.py`；台架已归档到仓库外，复跑需按 `parity/reports/README.md` 的步骤临时恢复（不能从干净 checkout 一键复跑，报告 `notes` 已记录归一化与限制）。

## 0. 先划清限度

**无法证明"完全相同"，只能证明"在所有测过的输入上相同"。** 任何声称"完全等价"的说法都是超出证据的。能做的是把"测过的输入"扩到足够宽，并且让每条证据都能复跑。

## 1. 已有的四层验证（已落地）

| 层 | 做法 | 证明了什么 | 证明不了什么 |
|---|---|---|---|
| **L1 纯函数夹具**（M0/M1/M2） | 夹具由**上游实跑**生成，Rust 逐字节/逐字段比对：定价 52 项、`tool_specs`、`default_config`、请求体（三家）、SSE、转换、calltrace | 这些契约的**输出字节一致** | 只覆盖已建夹具的输入 |
| **L2 端到端会话对账**（M3） | 同一台假 provider，Python 原版跑一遍录成黄金会话；Rust 回放同一批录制字节走**生产** `send`，比 `transcript.json`、`result.md`、`journal.jsonl`、23 个计数 | 一个完整会话的**落盘字节一致** | 只此一条路径；压缩/取消/编辑未全覆盖 |
| **L3 验收编号**（`A-*`，119 条） | 每条判据一个可复跑检查，阶段门按编号勾 | 需求被逐条覆盖 | 判据本身写得对不对，依赖人 |
| **L4 结构自检**（`selfcheck --strict`） | 文档/测试数/死码/字段蒸发/模块接线/前端哈希/上游基准哈希 | 没有"测试绿但功能死"与"文档撒谎" | 语义错误（头少一个、舍入反了） |

**关键点**：L1/L2 的期望值不是人写的，是**跑上游得到的**。这是"忠实"与"我觉得应该这样"的分界线。

## 2. 全部完成后需要补的"总验收"（尚未建）

现在缺一个**一次性、可复跑、覆盖全功能面**的等价性验证。它应该包含五件事：

### 2.1 双向会话互操作（最硬的证据）

| 方向 | 做法 | 意义 |
|---|---|---|
| Python → Rust | 用原版跑各种边界会话（编辑 transcript、400 回滚、压缩、工具取消、超大输出、CJK），Rust 打开并**继续运行** | Rust 能读懂原版的全部状态 |
| Rust → Python | Rust 写的会话交回原版继续 | 说明落盘格式**双向**兼容，而不只是"我读得懂" |

单向只证明"能读"，双向才证明"格式真的相同"。已有雏形（`m3_headless_parity` 的 resume 测试）。

### 2.2 CLI 逐命令对账

对 14 个命令 × 关键参数组合，两边跑同一输入，比较：`stdout`、`stderr`、退出码、**落盘文件**。这比"实现了"强得多 —— 文案差一个空格也算差异。

### 2.3 HTTP 逐路由对账

57 条路由（30 GET + 27 POST），每条至少两个用例（正常 / 错误路径），比较：状态码、**响应头集合**（含双 `Cache-Control`）、顶层键集合、错误壳。SSE 额外比首帧、心跳、`Last-Event-ID` 补发。

### 2.4 前端功能回放

`A-M6-09` 原要求"`web/` SHA256 全等**且功能回放通过**"。2026-12-16 起按需求方要求改为"除 `patches/web-ui.json` 登记的 `app.js`/`i18n.js`/`workbench.js`/`index.html`/`workbench.js` 本地补丁（运行态分段+中文文案，台账第 241 条、`docs/18` L-68）外原样；登记文件须等于上游原文+`patches/web-ui.patch`"，A-M6-09 与 `selfcheck` 会重放校验（`docs/16` §7.33）。前者已做（`MANIFEST.json` + 自检）。后者需要：同一份前端，分别连 Python 后端与 Rust 后端，跑一套动作脚本（发消息、切模型、取消、导出、workbench 操作），比较渲染结果与网络流量。

### 2.5 差分 / 模糊测试

随机与畸形输入（坏 JSON、超长字段、缺字段、并发重连、编辑到非法状态），两边行为差异。**这一类最能暴露"我以为一样"的地方**，也是当前完全空白的一块。

## 3. 用例集怎么存

```
parity/
  cases/
    cli-version.json          { argv, env, stdin, expect: { stdout, stderr, exit, files } }
    http-get-index.json       { method, path, headers, expect: { status, headers, body_sha256 } }
    session-resume.json       { seed_session, argv, expect: { transcript_sha256 } }
  baselines/
    <case>/python/            # 上游跑出来的产物（黄金）
```

每条用例带**来源**：哪个 `UPSTREAM.lock` 版本、哪次运行。基准快照变了，这些用例会一起被标记为"需重生成"（与 §6 的锚点机制联动）。

## 4. 报告怎么出

一条命令：

```powershell
$env:TEMP = $env:TMP = 'E:\Agent\.tmp-build'
$env:PARITY_RUST_BIN = 'E:\Agent\freehand-rs\target\release\freehand.exe'
& E:\Agent\.py-embed\python.exe tools\parity.py --all --work-dir E:\Agent\fh-audit\pw
```

**`--work-dir` 必须固定，且与录制基线时相同**（当前口径：`E:\Agent\fh-audit\pw`）。原因有两个：
`http-get-session-context` 的 `preview` 是原始上下文文本的前 N 个字符，而上下文里含绝对 cwd 路径——路径
长度不同会改变截断位置；`chars`/`tokens` 同理（已归一为占位符，但其它长度敏感字段未必）。换机器时路径
长度变化，需要在该机器上重新录制基线（`--update-baselines`），否则会产生"假漂移"。

输出：

```
CLI        38/40 pass
  diff cli-sessions-export: stdout line 7 ("Deleted ..." vs "Trashed ...")
HTTP      103/110 pass
  diff http-post-workbench-run: header Cache-Control second value differs
SESSION     4/4 pass
```

每条差异带**字段级定位**，而不是"两个字符串不相等"。

## 5. 明确无法验证的

| 现象 | 为什么 |
|---|---|
| 真实模型输出的多样性 | 不可重复；对账只能靠录制的流量 |
| 并发时序（SSE 补发竞态、锁竞争） | 只能测"没有丢帧/没有重复"，不能测"顺序完全一致" |
| 平台差异（Windows 进程组、路径大小写） | 上游在 Windows 本来就跑不起来，没有可比对象 |
| 性能 | 不在"忠实"的定义里 |

## 5.5 模型调用层：`tools/parity_modelcalls.py`（2026-12-14 新增）

`parity/` 的 124 条用例覆盖 CLI、HTTP 与会话文件，**没有一条驱动模型调用**——而这正是移植里缺陷最集中的一层
（WS 帧、流尾 flush、中断与失败的分层）。原因是上游 CLI 在 `cli.py:1196` 直接拒绝 `win32`。

但上游的**纯函数**在 Windows 上可以直接导入并驱动（`freehand.runtime.providers` 无 `win32` 守卫，
`fcntl`/`signal` 只在函数体内或 `try/except` 里）：

| 上游 | 移植侧 | 比较对象 |
|---|---|---|
| `providers.iter_sse(lines)` | `sse::iter_sse(text)` | 有序 `(event, data)` 对 |
| `providers.read_stream(lines)` | `responses_stream::assemble(iter_sse(..))` | 归一到 `items` / `usage` / `status` |
| `Chat().read_stream(lines, agent)` | `send::chat_assemble_stream(body, None)` | 助手消息对象；`agent` 只需 `_on_stream` 桩 |
| `Responses().send_ws(agent, url, headers, body)` | `ws::try_call_over_socket`（真实回环 socket） | `response.create` 帧、双方 relay 的事件、装配出的 reply |
| `Anthropic.relay(agent, event, kinds)` | `send::anthropic_relay(events, observer)` | Responses 事件名与 payload 序列 |

驱动方式：`crates/freehand-providers/examples/parity_stream.rs`（Rust 侧按 JSONL 应答）+ 本脚本（上游侧同进程）。
语料 = `tests/replay/streams.json` 的全部 Responses/Chat 场景 + 合成边界（无尾空行、CRLF、BOM、keep-alive 注释、
多行 `data:`、坏 JSON、`[DONE]` 前置、空 body）+ 4 条 WebSocket 脚本（文本、工具调用、steer accepted、错误帧）+
3 条 Anthropic relay 序列（thinking→text、工具入参 fragment、未知事件）。

WebSocket 那一路是**真实帧**：Rust 侧在回环上起一个 tokio-tungstenite 服务端，按脚本回放帧并记录收到的
`response.create`；上游侧的 `send_ws` 由脚本化的 `wsclient` 驱动。两边比较三样东西——发出的帧、各自 relay 的
事件、装配出的 reply。

**2026-12-14 实跑：44/45 一致，1 条已登记差异，0 条未解释。** 台架上线当天抓到并修掉两个真实缺陷：
流失败在 `ModelError` 上丢 `code`（影响 18 码重试门禁）、流失败/中断被渲染成 `HTTP 200: …`。
**已无已知差异**：2026-12-15 用户拍板严格对齐上游，移植侧不再剥 UTF-8 BOM（与上游一样，BOM 流的首个字段名`\ufeffevent` 被忽略、丢首事件）；`parity_modelcalls.py` 45/45、0 登记差异、0 未解释（`docs/18` L-36）。

仍未覆盖（都写在脚本头部）：

* **Anthropic 的最终消息装配**：上游把消息交给 `anthropic` SDK 的 stream 对象聚合，移植侧对应的是
  `anthropic::assemble_stream`；差分需要驱动 SDK 内部累加器，暂由 `tests/anthropic_provider.rs` 覆盖。
* **steer 链**：被 steer 的消息换来一个新 `response.create` 继续同一份回复；帧与 accepted/failed 记账由
  `providers/src/ws.rs` 的单测覆盖，本台架只覆盖 steer 事件混在普通流里的装配。

## 6. 结论

"原原本本"的可验证定义应该是：

> **在 `UPSTREAM.lock` 锁定的那份上游之上，所有登记在 `parity/cases` 的输入，产出的可观测结果（字节、退出码、响应、落盘文件）与上游相同；每条用例都有可复跑的黄金产物。**

这**不是**"实现相同"，也**不是**"永远相同" —— 上游一升级，结论就要重算（见 `docs/16-upstream-tracking.md`）。这是诚实的上限。
### 5.6 门禁分级（2026-12-14 起；2026-12-18 去 Python 化后为现状）

| 何时跑 | 跑什么 |
|---|---|
| 每次 push / PR | `check`（fmt、clippy、`cargo test -p freehand-gates --test gates repository_static_checks_pass`、全量测试） + `gates`（`cargo test -p freehand-gates --test gates repository_static_checks_pass`、构建 CLI、`cargo test -p freehand-gates --test gates acceptance_gate_passes`、`cargo test -p freehand-gates --test gates parity_guard_passes`） + `js`（`node --test tools/web-tests/*.test.mjs`） + `windows` + `deny` + `desktop` |
| 发布前 / 手动 | 上游差分（`parity` 台架，124 条）与模型调用差分（`parity_modelcalls.py`，44/45）——台架已归档（`docs/18` L-87），复跑方式见 `parity/reports/README.md`；原 CI `parity` job 已随 Python 工具归档移除 |

理由：等价期把 conformance 放在每次 push 上是对的——那时每次改动都可能改变字节。B 方案下日常门禁是
**行为契约**（语义比较），字节对照退为发布前的 conformance。原 `parity` job 需要 POSIX host 与上游的纯 Python 依赖，在本机（Windows、`cli.py` 拒绝 win32）跑不起来，等于一个永远不会在本地产出结论的门；2026-12-18 去 Python 化（`docs/18` L-87）后台架归档、该 job 移除。

**0.1.6 现状（2026-12-22）**：0.1.6 parity 已重录并通过（`parity/reports/parity-0.1.6-2026-12-21.json`，124/124，0 fail / 0 drift），`A-M9-06` auto-pass；重录环境与归一化见 `parity/reports/README.md`。

**仍未做**：把 124 条基线逐条改成语义比较（§10.5 第 3 步的 codemod）；在此之前 `parity` 仍是字节相等。

### 5.7 字节断言的实测：批量 codemod 不成立（2026-12-14）

评审 §10.5 第 3 步原本设想「把 10 个字节文件 + 124 条基线改成语义比较」。实测（`tools/measure_byte_assertions.py`，8,064 条断言）：

| 类别 | 条数 | 处理 |
|---|---|---|
| JSON 字面量按文本比较 | 54 | 其中绝大多数是**序列化器/磁盘格式测试本身**，字节就是契约 |
| 整文件字节比较（转录、日志、会话、夹具） | 1,716 | L2 格式契约，改动等于改产品行为，留给放开 L4 时单独决定 |
| 已解析后比较 | 435 | 无需改动 |

结论：**没有值得批量改写的部分**。这一步的正确产出是测量表（`docs/byte-assertions.md`）而不是一次大改动；真正的 L4 放开必须与磁盘格式变更（append-only transcript 等）一起做，否则只是把契约改松。

