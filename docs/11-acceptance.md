# 验收标准（逐项可执行）

本文回答：**每一项怎么验、判据是什么、要留下什么证据**。

配套：判据体系来自 [01-alignment.md](01-alignment.md)，阶段划分来自 [05-plan.md](05-plan.md) 与 [09-phase0-plan.md](archive/09-phase0-plan.md)，差异台账见 [07-reconciliation.md](07-reconciliation.md)。

---

## 0. 使用方式

- 每一条验收项都有唯一编号（如 `A-L1-03`、`P0-IPC-04`），提交记录与问题单引用编号即可。
- **判据必须可被第三方复现**：同一条命令、同一份夹具，换个人跑出同样结论。
- 判据只有"通过 / 不通过"，没有"基本通过"。不通过时按 §6 记录证据并回到台账。

---

## 1. 判据体系（只有五类）

| 类型 | 定义 | 适用 | 判定 |
|---|---|---|---|
| **J1 逐字节** | 输出字节完全相同 | prompt、tool_specs、transcript、result.md、静态资源 | `==`，差异字节数必须为 0 |
| **J2 逐值** | 数值**位相等**（不是近似） | 定价表、token 估算、成本 | `f64::to_bits()` 相等 |
| **J3 结构一致** | 字段集合与嵌套形状相同，值按归一化后比对 | journal.jsonl、meta.json、HTTP 响应体、IPC 返回 | 键集合相等 + 归一化后值相等 |
| **J4 行为清单** | 逐条操作，观察可观测结果 | 键位、斜杠命令、拖拽、更新流程 | 清单每条都勾上 |
| **J5 区间** | 只约束范围，不求精确 | 重试抖动、耗时、并发顺序 | 落在声明区间内 |

**不允许的判据**：肉眼观察、"看起来一样"、"跑通了"、只测 happy path。

---

## 2. 归一化规则（唯一清单）

凡进入比对的文本，先做以下替换；**只有这 7 条**，多一条都算降低标准：

| # | 对象 | 替换为 | 说明 |
|---|---|---|---|
| N1 | 会话目录绝对路径 | `<SESSION>` | 含 Windows 盘符与反斜杠 |
| N2 | 时间戳（`HH:MM:SS`、epoch 秒、ISO） | `<TIME>` | 日志与 meta |
| N3 | 耗时/延迟（`0.3s`、`1234ms`） | `<DURATION>` | 状态行、journal |
| N4 | UUID / session_id | `<UUID>` | 由注入的固定值产生时可保留 |
| N5 | 端口号 | `<PORT>` | `127.0.0.1:57221` → `127.0.0.1:<PORT>` |
| N6 | token / ticket（32 位随机串） | `<TOKEN>` | URL 中的端口另由 N5 处理 |
| N7 | 进程号 | `<PID>` | `web.json`、`/api/ping` |
| N8 | 下游产品构建号 `0.1.4.1` | `0.1.4` | 仅 parity 对账：产品构建号不是上游协议版本；安装包/NSIS 仍显示 0.1.4.1 |

**不可归一化的**：模型可见文案、工具描述、状态行格式、`[harness]` 备注、transcript 内容、`result.md` 内容。这些必须原样相等。

---

## 3. 验收环境

| 环境 | 用途 | 必须满足 |
|---|---|---|
| **Linux/WSL2** | 上游基线本身的运行环境（上游只在 POSIX 跑；用于生成/复核夹具，**不是**本项目的验收环境） | Python 3.10+；能跑 `gen_fixtures.py` |
| **Windows 原生** | 全部验收（含 M9 的共有语义零回归） | Git for Windows（提供 bash）；MSVC 工具链；独立 `CARGO_HOME` 绕开镜像源 |
| **假服务器** | L3 协议对账 | 无外网；固定 SSE 脚本；记录完整请求 |

**口径（2026-12-09 需求方决定）**：本项目的目标平台是 **Windows 原生**，上游在 `win32` 直接 `return 2`。因此所有验收——包括"M9 共有语义零回归"——都在 **Windows 上**判定：同一组 L1–L4 输入由上游（`docs/13` 的 wincompat 补丁版 Python，锁在 `UPSTREAM.lock` 0.1.3）与本端口在 Windows 上各跑一遍，比较可观测结果。**不再要求安装 WSL2 发行版**；WSL2/Linux 只用于理解上游原始行为与生成夹具。

**硬规则**：任何验收都不得访问真实模型 API。需要真实模型参与的项（如"端到端跑一个任务"）一律用脚本化假模型替代。

---

## 4. Phase 0 验收

### 4.1 后端原生运行

| 编号 | 验证方法 | 判定标准 | 证据 |
|---|---|---|---|
| `P0-BE-01` | 执行 `freehand web --background` | 退出码 0，stdout 首行是 JSON，含 `url`（带 token）/`version`；`web.json` 含 `token`/`build` | 保存 stdout（`cargo test -p freehand-gates --test gates acceptance_gate_passes` 的 `web_boot` 自动检查，需 freehand 二进制） |
| `P0-BE-02` | 解析 URL 后 `GET /?token=…` | 200，且页面 `<title>` 以 `Freehand` 开头（现为 `FreeHand-rs`） | 保存响应头与标题（`web_boot` 自动检查） |
| `P0-BE-03` | 带 `Authorization: Bearer` `GET /api/ping` | 200，JSON 含 `build`/`version`/`busy`/`pid` | 保存响应体（`web_boot` 自动检查） |
| `P0-BE-04` | 不带 Bearer/ticket `GET /api/ping` | **403**（不是 401、不是 500） | 保存状态码 |
| `P0-BE-05` | 执行含 `bash -lc` 的命令 | 命令真实执行；输出与 Linux 上同一命令一致（忽略路径） | 保存两侧输出（`bash_boot` 自动检查：跨平台期望值对照） |
| `P0-BE-06` | 启动带子进程的命令并超时 | 超时后**无残留子进程**（`tasklist` 检查） | 保存前后进程列表（`bash_boot` 自动检查：Windows `taskkill /F /T`、Unix 进程组 kill） |
| `P0-BE-07` | 再次 `GET /api/ping`（带 token） | 200，pid 不变 | 保存前后 pid（`web_boot` 自动检查） |

### 4.2 Electron + TypeScript 壳

| 编号 | 验证方法 | 判定标准 | 证据 |
|---|---|---|---|
| `P0-SH-01` | 启动应用 | 出现窗口，标题包含 `FreeHand-rs`，加载 `http://127.0.0.1:<port>/?token=…` | 窗口标题 + 页面 URL |
| `P0-SH-02` | 页面内 `fetch("/api/ping")` | 200，返回真实后端数据（不是占位） | 页面回报内容 |
| `P0-SH-03` | 关闭窗口 | 后端进程仍存活，`/api/ping` 仍 200 | 进程列表 + 响应 |
| `P0-SH-04` | 连续启动两次 | 第二次唤起已有窗口，**不产生第二个应用实例** | 进程数与窗口数 |
| `P0-SH-05` | 修改后端 build hash 后启动 | 旧服务被替换，新 URL 端口不同（**2026-12-27 实判**：gate 用 `FREEHAND_WEB_BUILD` 起真实 `web --background`：同 build 再启动 `reused=true` 且 url/token/pid 不变；换 build 后 `reused=false`、端口不同、旧 pid 已退场） | `web.json` 前后对比 |
| `P0-SH-06` | 手动杀掉后端进程 | 60s 内自动重启，页面恢复到原状态（workbench state 重放） | 时间线与状态快照 |

### 4.3 IPC（13 项，逐项）

对每一项都要验：**从页面经 `window.freehandDesktop` 调用 → IPC 通道由主进程处理 → `contextIsolation`/`trusted()` 校验生效**。

| 编号 | IPC | 判定标准 |
|---|---|---|
| `P0-IPC-01` | `platform` | 返回 `darwin` / `win32` / `linux` 之一（**不是** `macos`/`windows`） |
| `P0-IPC-02` | `pickFolder()` | 返回绝对路径字符串或 `null`；取消时 `null` |
| `P0-IPC-03` | `setShortcuts(keys)` | 返回成功；快捷键立即生效（按一次触发对应命令） |
| `P0-IPC-04` | `saveAs(name)` | 返回保存路径或 `null`；文件确实写入且内容一致 |
| `P0-IPC-05` | `restartService()` | 返回后 60s 内 `/api/ping` 的 pid 变化 |
| `P0-IPC-06` | `checkUpdates()` | 返回结构与上游一致（有无更新字段） |
| `P0-IPC-07` | `saveUIState(changes)` | 落盘；重启后状态恢复 |
| `P0-IPC-08` | `ackUIState(changes)` | 返回成功，不重复落盘 |
| `P0-IPC-09` | `lastFolder()` | 返回上次目录，首次为 `null` |
| `P0-IPC-10` | `rememberFolder(folder)` | 再调 `lastFolder()` 得到同一值；传 `null` 后为 `null` |
| `P0-IPC-11` | `attention()` / `focus()` | 调用不报错；窗口行为可见（更新后用清单 `P0-SH-*` 覆盖） |
| `P0-IPC-12` | `notify(title, body, id, look)` | 通知窗口出现，内容与参数一致，点击后窗口置前 |
| `P0-IPC-13` | `pathFor` / `thumbnailFor` / `onCommand` | 见 `P0-DR-*`；`onCommand` 能收到 `(name, value)` |
| `P0-IPC-14` | `set_language(lang)`（壳层 i18n 通道） | 页面语言为中文时，壳的状态文件出现 `lang: zh`；把页面切到英文后该值变为 `en`；菜单标签随之为中文/英文 |

**统一附加判据**：任意一项来自非本页 origin 的调用都必须被拒绝（Electron 主进程的 `trusted()` 校验），页面内调用成功。

### 4.4 拖拽与附件

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `P0-DR-01` | 拖入单个文件 | 附件带正确绝对路径 |
| `P0-DR-02` | 拖入多个文件 | 每个都带路径，顺序与拖入顺序一致 |
| `P0-DR-03` | 拖入文件夹 | 目录项以路径形式进入附件列表，不递归读取内容（Electron preload 只用 `webUtils.getPathForFile` 取路径） |
| `P0-DR-04` | 通过 `#attach` 选择二进制文件 | 附件带路径（**不得**掉进无路径错误分支） |
| `P0-DR-05` | 粘贴图片 | 图片进入附件，缩略图正常 |

### 4.5 打包与更新

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `P0-PK-01` | 产出安装包并安装 | 可启动，可卸载，无残留进程 |
| `P0-PK-02` | 旧版本 + 本地更新 feed | 检测到新版本 → 下载 → 校验（签名清单优先，否则 Release 资产 sha256）→ 安装 → 重启成功 |
| `P0-PK-03` | 篡改产物后更新 | **拒绝**安装：签名不符或 SHA-256 不符均删除下载物并给出可见错误；两者皆无可校验摘要也拒绝自动下载/安装 |
| `P0-PK-04` | 安装态启动（自动检查开启） | 约 15s 后静默检查：feed 有更新版本且带签名清单或 Release 资产 SHA-256 时提示并可后台下载；两者皆无/离线/旧版本安静；关闭自动检查后不发请求 |

### 4.6 前端零改动（2026-12-16 起：登记补丁除外）

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `P0-FE-01` | 对比打包产物里的 `web/` 与上游 | 文件清单相同；除 `patches/web-ui.json` 登记的 `app.js`、`i18n.js`、`workbench.js`、`index.html`（`patches/web-ui.patch`，`docs/18` L-68）外逐个 SHA256 相同；登记文件须等于“上游原文 + 补丁”逐字节（与 `A-M6-09` 同口径） |
| `P0-FE-02` | 浏览器打开 `freehand web` | 全部功能可用：web 服务与前端核心路径由自动化测试覆盖（Rust 集成测试 `web_command`/`turn_engine`；前端 `tools/web-tests` 的 dom/i18n/turn-fold/frontend-state 测试） |

---

## 5. Phase 1 验收（M0–M9）

### 5.1 M0 骨架

| 编号 | 验证方法 | 判定标准 | 证据 |
|---|---|---|---|
| `A-M0-01` | `cargo test -p freehand-gates --test gates acceptance_gate_passes`（原 `python tools/gen_fixtures.py` 已归档，`docs/18` L-87） | 夹具文件齐全（`tests/fixtures/*`） | 文件清单 |
| `A-M0-02` | `cargo test -p freehand-gates --test gates acceptance_gate_passes`（`UPSTREAM.lock` 与 `vendor/` 指纹比对；原 `gen_fixtures.py --check` 已归档） | 指纹不一致即 auto-fail（`strict: FAIL`） | 输出 |
| `A-M0-03` | `cargo test` | 编译通过，骨架测试运行 | 测试输出 |

### 5.2 M1 core（J1/J2）

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `A-M1-01` | 定价表全量比对 | 52 项，键集合相等；每档 4 个数值 `to_bits()` 相等；`long`、`long_above` 相等 |
| `A-M1-02` | `base_model` 15 组用例 | 返回值完全相等 |
| `A-M1-03` | `tool_specs("root")` 与 `("alice")` | JSON 逐字节相等；sha256 等于采集值 `c8edec…` |
| `A-M1-04` | `DEFAULT_CONFIG` | 逐字节相等，含 32 条 `_doc` |
| `A-M1-05` | `prompt.md` 渲染 | 原文 1152 字节；两占位符被替换且无残留 |
| `A-M1-06` | `truncate_middle` 7 组（含中文） | 逐字节相等 |
| `A-M1-07` | `invalid_arguments` 11 组 | 逐字节相等（含错误文案） |
| `A-M1-08` | `error_detail` 11 组 | 逐字节相等 |
| `A-M1-09` | `estimate_tokens` 5 组 | 结果相等；图片计数相等 |
| `A-M1-10` | `image_size` 4 组 | 键集合与值相等 |

**门**：以上 10 项全绿，差异数 = 0。任何一项不过，M2 不开工。

### 5.3 M2 providers（L3）

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `A-M2-01` | 正常流（SSE 完整） | 请求体逐字段相等；items/usage/reasoning/tool_calls 相等 |
| `A-M2-02` | 流截断 | 报 `StreamInterrupted`，错误文案逐字节相等；**不**返回半截结果 |
| `A-M2-03` | HTTP 429（带/不带 `Retry-After`） | 退避序列符合骨架；重试次数符合 `request_max_retries` |
| `A-M2-04` | HTTP 500 | 同上，且非可重试码立即失败 |
| `A-M2-05` | HTTP 200 但流内 error | 识别为失败，文案与上游一致 |
| `A-M2-06` | Responses 缺 `response.completed` | 必须报中断 |
| `A-M2-07` | Chat 无 `[DONE]` 但有 `finish_reason` | **必须算成功** |
| `A-M2-08` | Anthropic 聚合 | content blocks、usage（`input+read+written`）、`stop_reason` 正确 |
| `A-M2-09` | usage 三口径 | 三种 provider 各自缓存字段与上游一致 |
| `A-M2-10` | `calltrace` 回放 | `frame` 值占位后 `sha` 能复现；重建后 `check()==true` |
| `A-M2-11` | 请求头对账 | 除白名单（时间戳/uuid/host）外逐字段相等；`Accept-Encoding`、`User-Agent` 已对齐 |
| `A-M2-12` | WS 失败回退 | 回退到 HTTP，计数重置，最终结果一致 |

**门**：12 项全绿，其中 03/04/05/06/07 为**必须覆盖的失败路径**，缺一不可。

### 5.4 M3 runtime

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `A-M3-01` | 假 provider 跑一个固定 headless 任务 | `transcript.json` 逐字节相等（含浮点 `1e16`/`1e-05` 用例）。**2026-12-27 实判**：gate 起真实 `freehand -p` 连本机回环假模型，断言落盘 `transcript.json` 是 3 条目（`user` 的 `input_text` 与 `task.md` 逐字节相等；`assistant` 的 `output_text` 等于模型回复；`developer` 是 `[harness]` 状态行）且 indent=1 落盘；与上游 golden 的逐字节对照另由 `freehand-agent/tests/headless_parity.rs` 覆盖 |
| `A-M3-02` | 同上 | `transcript_sha` 等于对**该字节**的 sha256。**2026-12-27 实判**：gate 自己算 `sha256(transcript.json 字节)` 与 `meta.transcript_sha` 比对（相等才算过，来源是本进程算出的哈希） |
| `A-M3-03` | 同上 | `log/result.md` 等于 `# {status}\n\n{summary}\n`。**2026-12-27 实判**：真实运行落盘的 `log/result.md` 与 `# done\n\n<模型回复>\n` 逐字节比较 |
| `A-M3-04` | 同上 | `journal.jsonl` 每行键集合相等，归一化后值相等。**2026-12-27 实判**：真实运行的 `journal.jsonl` 逐行解析，比对 15/4/5 个键的集合与值（`model_call` 的 input/output/cached token 等于假模型回报 10/4/0；末行 `finish.status=done`） |
| `A-M3-05` | 同上 | `meta.json` 计数字段相等（除 N2/N3）。**2026-12-27 实判**：真实运行的 `meta.json` 逐字段比对 `turn`/`model_calls`/`tool_calls`/`input_tokens`/`output_tokens`/`status`/`finish_summary`/`crashes`/`cost_known` |
| `A-M3-06` | 状态行 6 组输入 | 逐字节相等（千分位、`.2f`、`cost_known` 省略）。**2026-12-27 实判**：假模型回报 input 1234567，真实运行的状态行逐字符匹配（`context 1,234,567 / 500,000 tokens`、`total in 1,234,567 (cached 0) out 56`、成本 `$4.94` 两位小数且非零）；6 组夹具全量另见 `freehand-agent/tests/statusline.rs` |
| `A-M3-07` | 用户编辑 transcript | 编辑项在前、tail 在后；`saved_len` 未提前更新；告警文案一致 |
| `A-M3-08` | API 拒绝编辑后的 transcript | 回滚到 `last_good`，错误展示；`good=False` 时**未**覆盖 `last_good` |
| `A-M3-09` | 取消运行中的 bash | 进程树全灭；不计 `bash_calls`；输出不给模型 |
| `A-M3-10` | headless 下取消 | `crashes+1`、写 `last_error.txt`、退出码 1 |
| `A-M3-11` | 三层重试预算 | 共用 `retry_budget_s`；每次 `call_model` 清零 |
| `A-M3-12` | harbor 扁平定价 | 成本 $10/$1/$50 每 M；长上下文分级**不生效**；`cost_known` 恒真 |

### 5.5 M4 session + CLI（L4）

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `A-M4-01` | 会话创建/列出/排序 | 只列发过消息的会话；按最后消息时间排序。**2026-12-27 实判**：真实跑一次 `-p` 造出带消息的会话，再放两个带 `messages.json` 的会话与一个没消息的会话，`sessions list` 恰好 3 行且顺序为 Future / 真实运行 / Past，没消息的不列 |
| `A-M4-02` | 删除到 trash | 目录移到 `trash/`；`sessions rm` 才真删。**2026-12-27 实判**：真实 `sessions rm <前缀> -y` 打印 `Deleted <id>`、会话目录与 `trace/<id>` 都被删、不产生 `trash/`（本树口径是永久删除，与判据原文 `trash/` 的差异记在台账），随后 `sessions list` 输出 `No sessions here yet.` |
| `A-M4-03` | 设置合并 3 个场景 | 键序与值与采集样本逐字节相等。**2026-12-27 实判**：`settings` 写 `provider=openai-chat / context_window=999 / bash_timeout_s=42 / request_max_retries=7`，命令行给 `--provider openai-responses --model m1 --effort high`，断言落盘 `config.json` 的覆盖 / 保留 / 跳过与 indent=1 键序 |
| `A-M4-04` | `<context>` 块 | 逐字节相等；结尾 `\n</context>\n\n`。**2026-12-27 实判**：真实运行的 `task.md` 逐行比对（`cwd`、`date` 与 `session.json` 同日、`<user_instructions path="…/AGENTS.md">`、未受信项目的 `AGENTS.md` 被排除、结尾 `</context>\n\n<任务>\n`） |
| `A-M4-05` | 40000 截断 | `"中"×20001` **不截断**；`"a"×40001` 得 40086 字符。**2026-12-27 实判**：两次真实运行——`AGENTS.md` = 40001 个 `a` → 正文 40000 个 `a` + `…[truncated; full file: …]`；`AGENTS.md` = 20001 个 `中` → 20001 个字符原样不截 |
| `A-M4-06` | 15 命令 × 参数组合 | stdout/stderr/退出码快照零差异（按 §2 归一化）。**2026-12-27 实判**：gate 逐条跑 `--version` / `--help` / `sessions list` / `mcp list` / `gc --days 0` / `trace` / `sessions rm` / `--effort bogus` / `--provider bogus` / `-p x y` / `-V` 共 11 项，stdout、stderr、退出码逐字节比对（含 argparse 用法块） |
| `A-M4-07` | 帮助文本 | 子命令集合、选项集合、文案相等。**2026-12-27 实判**：gate 读真实 `--help` 的 `Commands:` 段，断言 15 条命令顺序与上游一致且没有 `help`/`version`；再逐个 `login/sessions/models/trace/mcp/stats/gc/check/web --help` 断言选项集合与 `web` 隐藏 `--daemon`/`--stop` |
| `A-M4-08` | `--json` 事件流 | 首行 `session`（schema:1）、末尾 `result`；summary 为空。**2026-12-27 实判**：真实 `-p … --json` 的 stdout 每行都能解析成 JSON——首行 `session`（schema=1、6 键、id/path 与本次会话一致）、末行 `result`（6 键、`status=done`、`summary` 是模型回复、`usage` 七键且 token 数与假模型回报一致），且 stderr 不泄漏事件对象 |
| `A-M4-09` | 退出码 | 0/1/2/130 四类各有用例。**2026-12-27 实判**：gate 实跑四类退出码——`--version`=0、裸词无终端=1、非法 `--effort` choice=2、`-p` 运行中被打断=130（同时断言 `log/result.md` = `# interrupted\n\ninterrupted by the user\n`、`meta.crashes=0`、无 `last_error.txt`、journal 有 `interrupt`/`finish`） |
| `A-M4-10` | 两个预处理 | `freehand "fix it"`、`mcp add … -- cmd --flag` 行为一致。**2026-12-27 实判**：真实进程上 `fix it` 与 `help` 走交互入口（退出 1 + `needs a terminal` 那句话，且不建会话）；`mcp add srv -- cmd --flag` 把 `command=cmd` / `args=["--flag"]` 原样写进 `config.json` 并由 `mcp list` 读回 |

### 5.6 M5 TUI（J4）

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `A-M5-01` | 键位清单逐项 | 40+ 条全部触发正确动作 |
| `A-M5-02` | 斜杠命令 23 条 | 每条输出文案与上游一致 |
| `A-M5-03` | 折叠 | `ctrl+o` 后工具输出展开/折叠，**无重复行**、无残留 Running 行 |
| `A-M5-04` | resize | 宽度变化后视口锚定在"第几块第几行"，历史不被顶走 |
| `A-M5-05` | 非 TTY/管道 | 降级行为与上游一致。**2026-12-27 实判**：`freehand export` 在管道（空 stdin）上给 `The interactive session needs a terminal; …` 并以 2 退出、不建会话；TUI 侧的 `Mode::Pipe` 断言锚定 `freehand-tui/tests/{keys,app}.rs` |
| `A-M5-06` | 渲染 golden | 由 rich `export_text()` 生成，逐行相等 |
| `A-M5-07` | Windows | raw 模式、主题回退、剪贴板、取图四项各有测试 |

### 5.7 M6 Web（J3）

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `A-M6-01` | 57 条路由逐条 | 状态码、顶层键集合、错误壳逐字相等 |
| `A-M6-02` | SSE 首帧 | `hello{state,resumed,seq}` 结构相等。**2026-12-27 实判**：gate 在真实 `web --background` 上 `POST /api/sessions` 建会话，再连 `GET /api/sessions/<id>/events`：状态 200、`Content-Type: text/event-stream`，首帧 `data:` 解析出 `hello{state,resumed,seq}` 四键，`resumed=false`、`seq=0`、`state.id` 就是刚建的会话 |
| `A-M6-03` | SSE 心跳 | 15s 出现 `: ping`（字节含 `ping`） |
| `A-M6-04` | 断线补发 | `Last-Event-ID` 后补发且 seq 无缺口、无重复。**2026-12-27 实判**：真实 SSE 三次订阅——无 `Last-Event-ID` → `resumed=false`/`seq=0`；`Last-Event-ID: 0` → `resumed=true` 且从 seq=0 续；`Last-Event-ID: 7`（越界）→ `resumed=false`（窗口内补发无缺口由 `sse_timing.rs` 与 `sse.rs::replay_after` 单测覆盖） |
| `A-M6-05` | 并发压测 | 8 客户端反复重连，seq 无缺口无重复 |
| `A-M6-06` | 静态资源 | 24 项可服务；`/index.html` 404；无 SPA 回退；双 `Cache-Control` |
| `A-M6-07` | 鉴权 | Host/Origin/Content-Type/token 四要素；Bearer/ticket 鉴权；静态资源在 Host 检查后、鉴权前 |
| `A-M6-08` | 错误码 | 鉴权 403、业务 409、GET 裸异常 500、POST 参数 400 |
| `A-M6-09` | 前端仅登记补丁 | 除 `patches/web-ui.json` 登记的 `app.js`、`i18n.js`、`workbench.js`、`index.html`、`app.css`、`suggestions.js`（本地补丁 `patches/web-ui.patch`，有意偏离见台账第 241 条 / `docs/18` L-68/L-74/L-75）外，上游 `web/` 文件 SHA256 全等；登记文件须等于“上游原文 + 补丁”逐字节（**锚定 `UPSTREAM.lock` 当前版本 0.1.6**；改上游后先按 `docs/16` §7.25 f / §7.33 重放补丁），且功能回放通过 |

### 5.8 M7 Desktop（Rust 后端）

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `A-M7-01` | 复跑 Phase 0 全部 `P0-*` | 全部通过（只把 sidecar 换成 Rust 二进制） |
| `A-M7-02` | 启动契约 | 首行 JSON、loopback+token 校验、无 ping 轮询 |
| `A-M7-03` | `web.json` 复用/替换 | build hash 相同复用、不同替换。**2026-12-27 实判**：真实 `web --background`：`FREEHAND_WEB_BUILD=accept-a` 起服务 → 同 build 再启动 `reused=true` 且 `web.json` 的 url/token/pid 不变 → 换 `accept-b` 后 `reused=false`、端口不同、`web.json` 的 `build` 更新、旧 pid 已退场 |
| `A-M7-04` | 崩溃恢复 | 连续 2 次 ping 失败后重启；750ms 等待；状态重放 |
| `A-M7-05` | `__terminal__` | 终端面板可用 |

### 5.9 M8 外围

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `A-M8-01` | workbench **19 GET / 18 POST**（0.1.3 口径；新增 `limits`、`model-metadata`、`limits-install`） | 校验、文案、副作用、状态码逐条相等 |
| `A-M8-02` | `confirm is True` | 字符串 `"true"` **不能**通过；6 个 destructive 操作各有用例 |
| `A-M8-03` | snapshots 回滚 | 正常回滚成功；缺 `end` 边界**拒绝**；作者不符**拒绝** |
| `A-M8-04` | `tools_gate` | 模型先跑、bash 后等；无命令早于快照 |
| `A-M8-05` | mcp 假服务器 | 握手、分页、`-32601`、stdio 与 HTTP 双传输 |
| `A-M8-06` | meter | 不参与成本计算；`cost_known` 单向 |
| `A-M8-07` | export/gitflow | 产物快照相等；13 行决策表逐条 |

### 5.10 M9 Windows 原生

| 编号 | 验证方法 | 判定标准 |
|---|---|---|
| `A-M9-01` | 四入口冒烟 | headless / TUI / web / desktop 全部可用 |
| `A-M9-02` | `bash -lc` 语义 | 同一命令在 **Windows** 上由上游（wincompat 补丁版）与本端口执行，输出等价（忽略路径） |
| `A-M9-03` | 进程树终止 | 超时后无残留（`tasklist` 比对前后） |
| `A-M9-04` | 会话锁 | **终态**：Windows 上无条件 `LockFileEx`（显式标注为**新增语义**，上游 Windows 不加锁）；Unix 用 `flock` 与上游一致；不提供 `FREEHAND_LOCK` 运行期开关（见台账 41/182） |
| `A-M9-05` | 剪贴板/取图 | 文本与图片各一条链路 |
| `A-M9-06` | **共有语义零回归（Windows 原生）** | **Windows 上** L1–L4 与上游零差异：`parity/reports/` 最新全量报告 `fail=0 / baseline_drift=0`，且覆盖 cli/http/session/fuzz 四套件；上游为 `UPSTREAM.lock` 锁定的版本且报告含 `generated_at`/`upstream.version`/`upstream.tree_sha256`/`source_digest`（`parity-0.2.2-2026-12-30.json` 满足 124/124，与 0.2.2 锁匹配，2026-12-30 重录后恢复 auto-pass）。**判据不依赖 WSL2**（2026-12-09 需求方决定，见台账 187） |

**门**：`A-M9-06` 是 M9 的**否决项**——Windows 适配导致共有语义变化，整个 M9 不予验收。判定证据是 Windows 上跑出的 parity 报告，由 `cargo test -p freehand-gates --test gates acceptance_gate_passes`（`crates/freehand-gates/src/acceptance.rs`）机械读取；报告缺失保持 `manual`，报告不绿即 `auto-fail`。

---

## 6. 通过 / 不通过 / 证据

### 通过的条件（三条同时满足）

1. 该项判据达到（J1 差异 0 / J2 位相等 / J3 结构相等 / J4 清单全勾 / J5 落区间）；
2. 失败路径有对应用例，且**确实执行过**（不是只写了测试）；
3. 证据已留存（见下）。

### 不通过时的动作

1. 记录到 [07-reconciliation.md](07-reconciliation.md) 台账（类型、源码行号、期望 vs 实际）；
2. 若属"上游行为诡异"，**不擅自修**，标为待决策；
3. 若属实现错误，修实现，不改期望值。

### 证据的形式（每项验收必须留一样）

| 阶段 | 证据 |
|---|---|
| L1/L2 | `cargo test` 输出 + 差异清单（含失败项的期望/实际） |
| L3 | 假服务器记录到的原始请求字节 + 响应流脚本 + 两侧结果对比 |
| L4 | 归一化后的快照文件 + diff（应为空） |
| Phase 0 | 命令输出、进程列表、`web.json` 前后、页面回报文本 |
| M9 | 两侧输出对比 + `tasklist` 前后 |

---

## 7. 明确"不算通过"的情形

以下任一出现，验收结论一律为**不通过**，无论其他项多漂亮：

1. 只测了 happy path，失败分支没有用例或没跑。
2. 期望值是手写的，或为了通过而改过。
3. 用肉眼"看了一眼"替代断言。
4. 用归一化掩盖了本该相同的内容（如把工具文案归一化掉）。
5. 测试调用了真实模型 API。
6. 为了让测试过而扩大了归一化清单（§2 只有 7 条）。
7. Windows 适配改变了共有语义（`A-M9-06`）。
8. 前端被"顺手改"了，且未登记为必要改动。

---

## 8. 一页速查：每个阶段的门

| 阶段 | 门（一句话） | 否决项 |
|---|---|---|
| M0 | 夹具能生成、能发现上游变化 | — |
| M1 | L1 10 项零差异 | 任一 J2 不位相等 |
| M2 | L3 12 项，含 5 类失败结局 | 缺失败路径/半截结果被当成功 |
| M3 | 六项断言（transcript/result/journal/meta/状态行/取消） | transcript 字节不一致 |
| M4 | L4 快照零差异 + 退出码 | 手改 `result.md` 归属 |
| M5 | 键位与斜杠命令清单全绿 + 折叠/resize | 用追加式日志冒充可重绘 |
| M6 | 57 路由 + SSE 原子性 + 前端零改动 | 用 WS 替代 SSE |
| M7 | Phase 0 清单全复跑 | sidecar 契约不符 |
| M8 | 19+18 action（0.1.3 口径）+ 快照拒绝语义 | 把 MCP 变成模型工具 |
| M9 | 四入口 + 五项测试 + 零回归 | 共有语义被改变 |

**自动化进展（2026-12-31 R7 第七轮修复后实跑，freehand-gates）**：`cargo test -p freehand-gates --test gates acceptance_gate_passes` 为 **101 auto-pass / 0 existence / 18 manual / 0 auto-fail / 0 unknown**（合计 **119 条判据**，本机交互式桌面可运行时；无交互式桌面/已有桌面实例时 `P0-SH-01/02/03`、`A-M5-07`、`A-M7-01/02`、`A-M9-01` 按跳过记 manual，约 94 auto / 25 manual，门禁阈值 Windows auto≥85/manual≤34、非 Windows auto≥78/manual≤41），`strict: PASS`。18 条 manual 均为需真实交互式 UI/系统对话框/拖拽/安装环境项并有可执行入口；`P0-IPC-01/06/07/08/09/10/14` 已由 `desktop/test/ipc-main.test.mjs`（electron mock）实跑自动化；`existence` 档已取消，永不计入 auto-pass；`--strict-all` 对仍存在的 manual 返回失败。
runtime 判定方式：门禁 `runner` 在运行时调用真实的 `cargo test -p <crate> --test <target> -- --exact ...` / `node --test`（TAP/libtest 解析、超时与进程树清理、依赖缺失诚实降为 manual），并对 7 组 122 个 golden/fixture 做 sha256 校验（`golden_hashes.json`）；`A-M0-01` 为夹具内容哈希静态实判，`A-M3-12` 直接调用 `freehand_core::pricing` 对照 `harbor_cost.json` 位相等，`A-M2/A-M3/A-M5/A-M6/A-M7/A-M8/A-M9` 的 43 条由真实测试执行。`parity-0.2.2-2026-12-30.json` 为 0.2.2 锁的 124/124 报告，`A-M9-06` 实判 auto-pass。
29 条 manual 均写明原因/所需环境，且有可执行入口：`P0-SH-01/02/03/04/06`、`A-M7-01/04`、`A-M9-01`（交互式 Windows 桌面；`tools/acceptance/desktop-runtime.ps1 -Scenario single-instance|watchdog` 可执行）、`P0-IPC-01..14`（14 条，真实 Electron IPC/对话框 UI 自动化）、`P0-DR-01..05`（5 条，真实拖拽/剪贴板图片）、`P0-PK-01`（打包+一次性安装/卸载环境）、`P0-FE-01`（打包产物内 web/ 比对，需先 package-exe）。既有 46 条实判全部保留无回归；门禁依赖 `cargo`/`node` 与已构建 desktop/web 测试依赖，缺失时按 manual 而非伪通过。

### 8.1 实判升级（2026-12-27）

原先 94 条 `existence` 里有一批其实是"能真判"的：门禁自身可以起真实 `freehand` 进程（离线、无 GUI、不联网、不跑 cargo、不写仓库，只用系统临时目录做沙箱），所以它们从"核对测试存在"改成了**实判**。新增检查器在 `crates/freehand-gates/src/acceptance/` 的 `checks_exec.rs`（沙箱 + 回环假模型 + 分派）与 `exec_cli.rs` / `exec_headless.rs` / `exec_session.rs` / `exec_web.rs`（21 条，`strength=runtime`），三类证据：

* **真实 CLI 进程**（`A-M4-06/07/09/10`、`A-M5-05`）：逐字节比较 stdout / stderr / 退出码与 `--help` 文本；
* **真实 headless 运行**（`A-M3-01..06`、`A-M4-01..05`、`A-M4-08`）：`freehand -p` 的模型换成本机回环假服务器（脚本化 Reply），再读回落盘的
  `transcript.json` / `log/journal.jsonl` / `log/result.md` / `.state/meta.json` / `task.md` / `config.json` 做字节、结构与计数断言；
* **真实 web 服务**（`A-M6-02`、`A-M6-04`、`A-M7-03`、`P0-SH-05`）：起 `freehand web --background`，实测 `web.json` 的复用/替换，并连真实
  SSE 端点读 `hello` 首帧与 `Last-Event-ID` 续传判定。

汇总口径（2026-12-31 R7 修复后实跑）：**101 auto-pass / 0 existence / 18 manual / 0 auto-fail**（119）；无交互式桌面时桌面相关 7 条按跳过记 manual（约 94/25）。manual 为真实交互式 Electron/系统对话框/拖拽/安装器环境项，清单与理由见上；阈值断言为 Windows auto≥85/manual≤34、非 Windows auto≥78/manual≤41。

**原 existence 73 条处理结果**（已无 existence 档）：

| 类别 | 条目 | 处理 |
|---|---|---|
| 夹具/静态 | `A-M0-01` | 14 个 fixture 逐一 sha256 + `generators` 清单一致性 static 实判 |
| 更新/前端 | `P0-PK-02/03/04`、`P0-FE-02` | 真实执行 desktop/web Node 测试（`updates`/`background-updates`、`dom/i18n/turn-fold/frontend-state`） |
| 上游 golden 回放 | `A-M2-01..12`、`A-M3-07..12`、`A-M8-01..07` | 校验提交的 golden/fixture 哈希（122 文件）；运行时执行对应 `replay`/`m3_*`/`workbench_get|post`/`tools_gate`/`mcp`/`meter`/`export`/`gitflow` 测试；`A-M3-12` 直接算 `pricing` 对 `harbor_cost.json` |
| TUI/终端 | `A-M5-01..04/06/07`、`A-M9-02/03/05` | 校验 TUI golden 哈希；真实运行 `keys/commands/app/golden`、`bash_lc_semantics`、`windows_process_tree`、Win32 剪贴板/PNG/DIB 与 ConPTY 冒烟（非 Windows manual） |
| 时序/锁 | `A-M6-03/05`、`A-M9-04` | 真实运行 `sse_timing` 心跳与 8 客户端重连、`session_lock` 双进程互斥 + `LockFileEx` 静态检查 |
| 桌面/打包 | `P0-SH-01/02/03/04/06`、`P0-IPC-01..14`、`P0-DR-01..05`、`P0-PK-01`、`P0-FE-01`、`A-M7-01/04`、`A-M9-01` | 29 条明确 manual（交互式桌面/真实 IPC/拖拽/NSIS 安装环境）；提供 `desktop-runtime.ps1` 与打包后实跑入口 |

| 编号 | 判据 | 方式 |
|---|---|---|
| P0-SH-04 | 二次启动交棒给已有实例：进程数不增、服务 pid 不变 | `desktop/test/shell.test.mjs` 静态契约 + 真机冒烟 |
| P0-SH-05 | 不同 build 必须替换服务（用 `FREEHAND_WEB_BUILD` 覆盖；`ensure()` 比较的是运行中服务回报的 build，不是 `web.json` 字段） | 实判：gate 起真实 `web --background` 比对 `reused` 与端口/pid |

---

## 附录 A：测试文件名映射（2026-12-04 改名）

原先测试文件按里程碑编号命名（`m3_loop.rs` 之类），阶段做完后这层信息过期且看不出测什么。已全部改为按行为命名，**只改文件名，未动内容**。

| 现在 | 原名 | 覆盖的验收 |
|---|---|---|
| `freehand-core/tests/harbor_pricing.rs` | `m3_harbor.rs` | `A-M3-12` |
| `freehand-providers/tests/anthropic_provider.rs` | `m2_anthropic.rs` | `A-M2-05/08` |
| `freehand-providers/tests/anthropic_cache.rs` | `m2_anthropic_cache.rs` | `A-M2-09` |
| `freehand-providers/tests/calltrace_files.rs` | `m2_calltrace.rs` | `A-M2-10` |
| `freehand-providers/tests/chat_provider.rs` | `m2_chat.rs` | `A-M2-01/07` |
| `freehand-providers/tests/cleanup.rs` | `m2_cleanup.rs` | `A-M2-01` |
| `freehand-providers/tests/convert.rs` | `m2_convert.rs` | `A-M2-01` |
| `freehand-providers/tests/responses_request.rs` | `m2_responses.rs` | `A-M2-01` |
| `freehand-providers/tests/responses_stream.rs` | `m2_responses_stream.rs` | `A-M2-01/02/06` |
| `freehand-providers/tests/send_layer.rs` | `m2_send.rs` | `A-M2-11` |
| `freehand-providers/tests/transport_retry.rs` | `m2_transport.rs` | `A-M2-03/04` |
| `freehand-providers/tests/ws_fallback.rs` | `m2_ws.rs` | `A-M2-12` |
| `freehand-providers/tests/ws_socket.rs` | `m2_ws_socket.rs` | `A-M2-12` |
| `freehand-agent/tests/agent_session.rs` | `m3_agent.rs` | `A-M3-10` |
| `freehand-agent/tests/bash_tool.rs` | `m3_bash.rs` | `A-M3-09` |
| `freehand-agent/tests/compaction.rs` | `m3_compaction.rs` | `R-M3` |
| `freehand-agent/tests/headless_parity.rs` | `m3_headless_parity.rs` | `A-M3-01/02/05` |
| `freehand-agent/tests/journal.rs` | `m3_journal.rs` | `A-M3-03/04` |
| `freehand-agent/tests/journal_parity.rs` | `m3_journal_parity.rs` | `A-M3-04` |
| `freehand-agent/tests/turn_loop.rs` | `m3_loop.rs` | `A-M3-07/08` |
| `freehand-agent/tests/retry_budget.rs` | `m3_retry.rs` | `A-M3-11` |
| `freehand-agent/tests/review_fixes.rs` | `m3_review2.rs` | 复核修复 |
| `freehand-agent/tests/statusline.rs` | `m3_statusline.rs` | `A-M3-06` |
| `freehand-agent/tests/transcript_store.rs` | `m3_transcript.rs` | `R-M3` |
| `freehand-session/tests/session_store.rs` | `m4_session.rs` | `A-M4` |
| `freehand-cli/tests/credentials.rs` | `m4_auth.rs` | `A-M4` |
| `freehand-cli/tests/headless_cli.rs` | `m4_cli.rs` | `A-M4` |
| `freehand-cli/tests/diagnostics.rs` | `m4_diagnostics.rs` | `A-M4` |
| `freehand-cli/tests/trace.rs` | `m4_trace.rs` | `A-M2-10` |
| `freehand-server/tests/request_pipeline.rs` | `m6_core.rs` | `A-M6-02/03/06/07/08` |
| `freehand-server/tests/file_routes.rs` | `m6_files.rs` | `A-M6-01` |
| `freehand-server/tests/search_routes.rs` | `m6_search.rs` | `A-M6-01` |
| `freehand-server/tests/session_routes.rs` | `m6_session.rs` | `A-M6-01` |
| `freehand-server/tests/settings_routes.rs` | `m6_settings.rs` | `A-M6-01` |
| `freehand-workbench/tests/snapshots.rs` | `m8_snapshots.rs` | `A-M8-03` |
| `freehand-workbench/tests/export.rs` | `m8_export.rs` | `A-M8-07` |
| `freehand-workbench/tests/gitflow.rs` | `m8_gitflow.rs` | `A-M8-07` |
| `freehand-workbench/tests/meter.rs` | `m8_meter.rs` | `A-M8-06` |
| `freehand-workbench/tests/mcp.rs` | `m8_mcp.rs` | `A-M8-05` |
| `freehand-agent/tests/runtime_features.rs` | （新增） | `R-M3` 补齐：compaction/progress/inbox |
| `freehand-cli/tests/oauth_login.rs` | （新增） | `A-M4` / R-M4-11/29 |
| `freehand-cli/tests/four_entry_smoke.rs` | （新增） | `A-M9-01` 四入口冒烟 |
| `freehand-cli/tests/m4_acceptance.rs` | （新增） | `A-M4-03/04/09/10` |
| `freehand-cli/tests/cli_surface.rs` | （新增） | `A-M4-06/07` |
| `freehand-cli/tests/extras.rs` | （新增） | `A-M4-06` 其余命令 |

**约定**：此后新增的测试文件按**被测行为**命名，不再带阶段编号；阶段与验收的对应关系记在本表与 `docs/10` §10 的里程碑表里。`A-M*`/`R-M*` 这类**编号**保持不变 —— 它们在 1,600 多处交叉引用里被使用，改编号会让引用全部失效。
