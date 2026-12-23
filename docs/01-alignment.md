# 对齐与验收

> **2026-12-23 更新：桌面壳为 **Electron + TypeScript**（`desktop/src/*.ts`，electron-builder/NSIS），Tauri 壳已删除；下表 M7 的验收对象相应改为 Electron 壳与 `desktop/test/*.test.mjs`。**

这份文档回答两个问题：**怎么证明 Rust 版和 Python 版行为一致**，以及**什么条件下才算验收通过**。

> **注（2026-12-22）**：文中出现的 `tools/*.py` 命令示例已于 2026-12-18 归档（`docs/18` L-87）；现行等价门禁为 `cargo test -p freehand-gates --test gates repository_static_checks_pass` / `acceptance` / `guard`（`docs/25` §5），上游基准为 `vendor/freehand-0.1.6`。

核心立场：一致性不靠人读代码确认，靠**机器对账**。任何"我看着一样"的结论都不作数。

---

## 1. 为什么必须机器对账

这个项目的难点不是"功能能不能实现"，而是"实现出来后行为是否一致"。容易走样的地方密度极高，且大多看起来无害：

- `json.dumps` 的默认分隔符是 `", "` 和 `": "`，紧凑输出会让**长度**不同，进而让 token 估算、上下文感知全部漂移；
- `json.dumps` 默认 `ensure_ascii=True`，中文请求体会变成 `\uXXXX`——语义等价但**字节不同**；
- Python `round()` 是**银行家舍入**（ties-to-even），Rust `f64::round()` 是**远离零**舍入，1.5 一个得 2 一个得 2，0.5 一个得 0 一个得 1；
- Python `dict` 保序，`serde_json` 默认按字母序输出；
- Python 的 `or` 把 `0 / "" / false` 都当缺失，Rust `Option` 只认 `None`；
- provider 侧同时存在**两套 JSON 序列化**（审计 blob 紧凑 + `ensure_ascii=False`；请求哈希默认分隔符 + `\uXXXX`），统一成一种会让原版的 `Reader.check()` 永远为假。

这些都不是读一遍就能发现的，必须在测试里被钉死。

---

## 2. fixture 机制（设计说明）

验收机制由一个**夹具生成器**承担，它 `import` Python 原版模块，把原版的输出 dump 成 JSON，Rust 测试读取并逐字节比对。**期望值不由人手写**，因此不存在"照着错的期望写实现"。

> 本目录只交付文档，不含可运行脚本。下面是生成器必须满足的设计，实现阶段据此落地。

生成器的契约：

```
python tools/gen_fixtures.py            # 重新生成 tests/fixtures/*.json
python tools/gen_fixtures.py --check    # Python 侧行为若变化则退出码 1
```

- 它把 `../FreeHand/src` 加入 `sys.path`，`import freehand.runtime.agent` 等模块；
- 输出的浮点用 Python `repr` 精度写进 JSON，保证 Rust 侧解析后可与原值做**位相等**比较；
- 每个区域一个文件，失败时能直接定位（见下表）；
- `--check` 供 CI 使用：上游行为变了但夹具没更新时，CI 先失败，提示"上游变了"。

应生成的夹具（`tests/fixtures/`）：

| 夹具 | 内容 |
|---|---|
| `version.json` / `long_context_above.json` | 版本号、长上下文阈值 |
| `pricing.json` | 52 个模型的四档单价与长上下文阈值 |
| `base_model.json` | 15 组模型名归一化用例 |
| `tool_specs.json` | `tool_specs("root")` 与 `tool_specs("alice")` 的完整 JSON |
| `default_config.json` | `DEFAULT_CONFIG` 全键 + 32 条 `_doc` 文案 |
| `prompt.json` | `prompt.md` 原文 |
| `truncate_middle.json` | 截断布局 6 组 |
| `invalid_arguments.json` | 工具参数校验 11 组，含错误文案原文 |
| `error_detail.json` | 错误体解包 11 组 |
| `estimate.json` | token 估算 5 组（含图片） |
| `image_size.json` | 图片尺寸嗅探 4 组 |
| `retry_delay.json` | 重试退避（仅骨架可比，见 §4） |

设计要点：

- **一个文件一块契约**，而不是一个大 JSON —— 失败信息能直接说"是定价错了"还是"是 tool spec 错了"。
- **浮点用原值的 JSON 序列化**（Python `repr` 精度），Rust 侧 `as_f64()` 后做**位相等**比较（`assert_eq!` 而非 epsilon）。
- **`--check` 用于 CI**：如果升级了 Python 版而夹具没更新，CI 会先失败，提示"上游变了"。

---

## 3. 四级对齐

### L1 纯函数与常量（逐字节）

- **范围**：定价表、`base_model`、`tool_specs`、`DEFAULT_CONFIG`、`prompt.md`、`truncate_middle`、`invalid_arguments`、`error_detail`、`estimate_tokens`、`image_size`、`image_mime`。
- **手段**：`cargo test -p freehand-core`（`tests/parity.rs`）。
- **通过标准**：全部 fixture 零差异。

### L2 模型可见层（字符串相等）

- **范围**：`prompt.md` 渲染结果、工具描述每个字段、**状态行**、`[harness]` 开头的全部备注文案、首条消息的 `context_block`、`result.md` 内容格式。
- **手段**：把这些文本的构造函数暴露成纯函数，用 fixture 断言；状态行额外用**固定 meta 快照**驱动（见 §4 的时间归一化）。
- **通过标准**：字符串完全相等，包括千分位、`$0.12` 这类两位小数、换行与空格。

### L3 协议层（请求与流的对账）

- **范围**：四类 provider 的请求体、请求头、SSE 解析结果、tool call 增量拼装、usage 口径、跨格式转换。
- **手段**：不调用真实 API。用**假服务器**（原仓库 `tests/fake_providers.py` 是现成的脚本化服务端，可直接复用或按同格式重写）喂固定的 SSE 字节流，断言：
  1. Rust 发出的请求体 JSON 与 Python 发出的**逐字段相等**；
  2. 同一段流喂给两侧，产出的 items、usage、reasoning 项、tool calls 相等；
  3. 异常流（截断、无 `[DONE]`、无 `response.completed`、HTTP 429）两侧的**错误文案**相等。
- **通过标准**：上述三类全部相等；错误分支也必须覆盖，不能只测 happy path。

### L4 CLI 与界面（输出快照）

- **范围**：15 个顶层命令 + mcp 6 个二级动作的用法行、帮助文本、stdout 逐行格式、退出码；headless 的 `--json` 事件流。
- **手段**：把命令执行器与 IO 解耦，用固定 fixture 输入跑一遍，比对 stdout/stderr/退出码快照。
- **通过标准**：快照相等，含列宽（如 `sessions list` 的 `{calls:>4}`、`stats` 的固定列宽）与空态文案。

**TUI 的期望值不许手写**：用 rich `Console(record=True).export_text()` 从原版生成 golden 文本（上游 `test_wrap.py:16-19` 已示范）。TUI 的主验收走**事件流注入**——把输入层抽象成可注入的事件流，并注入 Clock 与终端能力（Caps），这样键位、时序、降级都能自动化；伪终端只用来验三类只能端到端观察的事：退出后终端状态、字节级 CSI-u 解析、resize 锚定。

**Windows 上的 PTY 有硬限制**：ConPTY 会重渲染子进程输出，因此"断言原始转义序列"的做法在 Windows 不成立，必须改为解析屏幕内容后断言。

Web 与 TUI **不做像素/字符级自动对账**（成本过高、收益低），改用**行为清单验收**（见下）。

---

## 4. 六类"不可逐位对齐"的东西

必须显式处理，否则测试会假失败：

| 对象 | 问题 | 处理 |
|---|---|---|
| 重试抖动 | `retry_delay` 用 `uniform(0.9,1.1)`，随机不可复现 | 只断言**骨架**：`0.2 * 2^min(attempt,32)` 精确相等，抖动落在 `[0.9,1.1]` 区间；不追求逐位 |
| 时间戳 | `time.time()`、`harness.log` 的 `HH:MM:SS` | 注入 Clock 抽象；测试用固定时钟；快照里把时间字段替换为占位符 |
| UUID | `session_id` 为随机 `uuid4` | 注入固定 UUID；凡进入快照的字段必须可注入 |
| 耗时/延迟 | `model_latency_s`、`elapsed` | 同上，注入或归一化 |
| 绝对路径 | 会话目录、`log/outputs/` 路径进入文案 | 测试用固定临时根目录，并把根目录字符串替换为 `<ROOT>` 后再比对 |
| 并发顺序 | 多工具调用、SSE 事件顺序 | 工具调用**按顺序**执行（原版语义）；SSE 用单线程回放，不测并发时序 |

---

## 5. 已知必须照抄的"反直觉"点

以下是三份源码调研已经确认的细节，任何一条走样都会造成实际故障：

1. **实时层是 SSE 不是 WebSocket**。`GET /api/sessions/{sid}/events`，前端用 `EventSource`。用 WS 替代会让复用的 `app.js` 直接报废。
2. **静态资源是启动时内存快照**，无 SPA 回退，`/index.html` 不在可服务表中，且有"重复发两个 `Cache-Control`"的原版怪癖。用 `ServeDir` 会同时破坏缓存语义与 `desktop/development.js` 的"404 即从磁盘补文件"机制。
3. **鉴权拒绝必须 403，业务失败必须 409**。`app.js` 把 401/403 解释为"页面过期，请重开地址"；把业务拒绝写成 403 会让用户以为服务器重启了。
4. **usage 三套缓存口径**：Chat 的 `prompt_tokens_details.cached_tokens`；Anthropic 的 `cache_read/creation_input_tokens` 且 `input_tokens` **不含**缓存要相加；Responses 的 `input_tokens` **已含**缓存。
5. **流结束判定不对称**：Responses 缺 `response.completed` 必须报 `StreamInterrupted`；Chat 只要拿到 `finish_reason` 即成功，无 `[DONE]` 也合法。
6. **`_text` 不认 `input_text`，`_plain` 认**。看着像重复函数，合并即错。
7. **`result.md` 由 `Agent.finish` 写入** `<session>/log/result.md`，格式 `# {status}\n\n{summary}\n`，不是 CLI 产物；写错位置会连带破坏 `sessions export` 与 `trace`。
8. **`--json` 与流式 summary 互斥**：`--json` 时 `run_headless` 返回空 summary，因此不再单独打印。

---

## 6. 验收门槛

### 每个 crate 合入前

```bash
cargo test -p <crate>                    # Windows 上需先注入 MSVC 环境（VsDevCmd -arch=x64）
python tools/gen_fixtures.py --check     # 上游未变
```

### 阶段门槛

| 阶段 | 门槛 |
|---|---|
| M1 core | L1 全部夹具零差异 |
| M2 providers | L3 请求体与流结果对账通过，含 4 类错误分支 |
| M3 runtime | 用假 provider 跑通完整 headless 任务，`result.md`/`transcript.json`/`journal.jsonl` 与 Python 版结构一致 |
| M4 session+cli | L4 快照通过，退出码一致 |
| M5 tui | 行为清单全绿（键位、斜杠命令、降级行为） |
| M6 server | 57 条路由逐条通过（workbench 按 0.1.3 是 **19 GET / 18 POST**；旧"17 GET + 19 POST"口径已过期，见 `docs/10` §7 #3。全站路由编号见 server 规格），SSE 首帧与补发语义通过；**前端 `web/` 不改一行**能正常跑 |
| M7 desktop(Electron + TypeScript) | 打包产物可启动、自动更新可走通（无签名清单时回退 Release 资产 sha256）、单实例与关窗保活正确；`npm test --prefix desktop` 与 `four_entry_smoke` 覆盖 |
| M8 Windows 原生 | 见 [05-plan.md](05-plan.md) 的 Windows 专项门槛 |

### Windows 原生支持带来的额外验收

上游在 win32 上直接拒绝运行，因此 L1–L4 在 Windows 上**没有可对照的原版行为**。这部分只要求：

- 夹具对账在 **Windows 上**跑通：上游用 `docs/13` 的 wincompat 补丁版（同一份锁定的 0.1.3），本端口用 Windows 构建，逐项比较（2026-12-09 起不再要求 WSL2 发行版，见台账 187）；Linux/WSL2 只用于生成/复核上游原始夹具；
- Windows 原生路径单独验收：命令执行、进程组终止、会话锁、剪贴板、取图五项各有独立测试，且**不允许**为了通过测试而改变与原版共有的语义（如 transcript 字节格式）。

### 硬性规则

- 测试**永不调用真实模型 API**。
- 新增行为必须带测试；不带测试的行为变更不予合入。
- 凭证、token、`auth.json` 内容不得进入日志、transcript 或测试夹具。
- 任何"为了通过测试而改期望值"的做法视为作弊：期望值只能由 `gen_fixtures.py` 从 Python 侧产生。

---

## 7. 假服务器方案

L3 是整个验收体系里最关键、也最容易做虚的一环。要求：

- 服务端由**固定的 SSE 字节脚本**驱动，不解析、不推理，只按脚本吐字节；
- 覆盖至少 4 种结局：正常完成、流截断、HTTP 错误（429/500）、**HTTP 200 但流内 error 事件**；
- 每次连接记录收到的完整请求（方法、路径、头、体），供两侧比对；
- 同一份脚本要能被 Python 版与 Rust 版**同时消费**，因此脚本格式必须与两侧实现无关。
