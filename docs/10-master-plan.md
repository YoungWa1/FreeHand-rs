# 总纲：文档全清单 + 顺序 + 要求逐条

> **历史总纲（2026-12-23 更新）：桌面壳已由 Tauri v2 改为 **Electron + TypeScript**（`8d5c031`），下文涉及 Tauri 的需求/设计项均已由 Electron 等价实现替代；现行桌面验收见 `docs/11` 与 `docs/25` §6。**

**这是唯一清单。** 新增要求一律追加到本文对应阶段，不另开文档；验收判据统一放 [11-acceptance.md](11-acceptance.md)。

- 规模：35 份主文档（另 8 份 audit）、232+ 章节、696+ 行含约束表述（stat 见 §1 表与 README 地图）。
- 需求编号：`R-<阶段>-<序号>`；验收编号：见 §6 映射。
- 变更规则见 §8（这一节是为了防止"加了新要求就忘了旧的"）。

---

## 1. 文档全清单（核心规划 27 份 + 索引/审计 8 份，共 35 份主文档）

| # | 文档 | 章节 | 角色 | 贡献的要求组 | 阶段 |
|---|---|---|---|---|---|
| 1 | README.md | 8 | 索引、已决事项、社区现状 | 决策与边界 | 全程 |
| 2 | 00-overview.md | 7 | 运行模型、主循环、crate 划分、选型、不变量 | R-G-01~08 | 全程 |
| 3 | 01-alignment.md | 7 | 对齐方法、四级判据、假服务器 | R-A-01~12 | 全程 |
| 4 | 02-runtime-providers.md | 16 | 四类 provider 规格 | R-M2-01~12 | M2 |
| 5 | 02-runtime-agent-loop.md | 16 | Agent 状态机规格 | R-M3-01~14 | M3 |
| 6 | 02-runtime-session-auth.md | 16 | 会话/鉴权/压缩/附件规格 | R-M4-01~15 | M4 |
| 7 | 03-interfaces-cli.md | 9 | 命令面规格 | R-M4-16~24 | M4 |
| 8 | 03-interfaces-tui.md | 12 | TUI 规格 | R-M5-01~09 | M5 |
| 9 | 03-interfaces-server.md | 12 | Web 后端规格 | R-M6-01~13 | M6 |
| 10 | 03-interfaces-desktop-tauri.md | 14 | Electron→Tauri 契约 | R-P0-10~16、R-M7-01~06 | P0/M7 |
| 11 | 04-modules-extras.md | 13 | workbench/snapshots/mcp/meter/gitflow | R-M8-01~10 | M8 |
| 12 | 05-plan.md | 13 | 里程碑与门槛 | 顺序本身 | 全程 |
| 13 | 06-playbook.md | 6 | 实现顺序、跨模块契约、验证流水线 | R-G-09~14 | 全程 |
| 14 | 06-impl-core.md | 6 | core 实现+验证 | R-M1-01~12 | M1 |
| 15 | 06-impl-providers.md | 5 | providers 实现+验证 | R-M2-13~20 | M2 |
| 16 | 06-impl-agentloop.md | 6 | runtime 实现+验证 | R-M3-15~22 | M3 |
| 17 | 06-impl-session.md | 8 | session 实现+验证 | R-M4-25~33 | M4 |
| 18 | 06-impl-cli.md | 8 | CLI 实现+验证 | R-M4-34~41 | M4 |
| 19 | 06-impl-tui.md | 8 | TUI 实现+验证 | R-M5-10~18 | M5 |
| 20 | 06-impl-server.md | 9 | Web 实现+验证 | R-M6-14~22 | M6 |
| 21 | 06-impl-desktop.md | 8 | 桌面端实现+验证 | R-P0-17~24、R-M7-07~12 | P0/M7 |
| 22 | 06-impl-extras.md | 6 | 外围实现+验证 | R-M8-11~18 | M8 |
| 23 | 07-reconciliation.md | 6 | 三方对照规程 + 200 条差异台账 | R-G-15~17 | 全程 |
| 24 | archive/08-phase0-frontend-desktop.md | 6 | Phase 0 路线 | R-P0-01~09 | P0 |
| 25 | archive/09-phase0-plan.md | 11 | Phase 0 详细方案与进度 | R-P0-25~33 | P0 |
| 26 | 10-master-plan.md | 8 | 本文（总纲） | — | 全程 |
| 27 | 11-acceptance.md | 9 | 验收判据与证据 | 全部验收ID | 全程 |
| 28 | 12-manual-walkthrough.md | 5 | Phase 0 手工验收单 | P0 手工项 | P0 |
| 29 | 13-upstream-patches.md | 6 | 上游 Python 补丁 | 平台差异 | 全程 |
| 30 | 14-upstream-audit-crossref.md | 6 | 第三方审计逐条判定 | 交叉检查 | 全程 |
| 31 | 15-audit-review.md | 7 | 独立审计复核与自查方法 | 质量 | 全程 |
| 32 | 16-upstream-tracking.md | 12 | 上游基准与升级流程 | 升级 | 全程 |
| 33 | 17-parity-strategy.md | 6 | parity 策略与限度 | 验收 | 全程 |
| 34 | 18-implementation-differences.md | 2 | Rust↔Python 方法差异 | 方法差异 | 全程 |
| 35 | archive/19-vs-upstream-0.1.1.md | 6 | 0.1.1 快照还原度对照 | 复核 | 全程 |

**读法**：1→2→3→(4/5/6…按模块)→23→24→25。`10`/`11` 常备。

---

## 2. 顺序总图

```
Phase 0（先做，Python 后端）
   R-P0-01..09   路线与范围
   R-P0-10..16   Electron→Tauri 契约
   R-P0-17..24   实现与验证方案
   R-P0-25..33   详细执行与进度
        ↓
Phase 1（Rust 重构）
   M0 骨架 → M1 core → M2 providers → M3 runtime
                            ├→ M4 session+CLI
                            ├→ M5 TUI
                            ├→ M6 Web → M7 Desktop
                            ├→ M8 外围
                            └→ M9 Windows（横切）
```

依赖不可颠倒：**M2 依赖 M1 的契约；M3 依赖 M2 的 provider 接口；四个界面层互不依赖但都依赖 M3/M4；M7 依赖 M6；M9 横切且以"零回归"为否决项。**

---

## 3. Phase 0 要求（R-P0）

### 3.1 路线与范围（来源：08）

| 编号 | 要求 |
|---|---|
| R-P0-01 | 在现有 Python 项目上做前端与桌面端；**不写 Rust 后端** |
| R-P0-02 | 后端仍是 `freehand web --background` |
| R-P0-03 | 先做 Phase 0 是为了验证 Tauri 方案、摸清前端耦合、让产品先可用 |
| R-P0-04 | 前端业务逻辑不改；改动只允许在壳与新增适配层 |
| R-P0-05 | 产出（壳、适配层、打包流水线）在 Phase 1 原样复用 |
| R-P0-06 | 关窗不中断进行中的 turn |
| R-P0-07 | 二次启动唤起已有窗口 |
| R-P0-08 | 浏览器场景前端零改动 |
| R-P0-09 | 桌面场景能力缺口全部收敛到壳与 shim |

### 3.2 迁移契约（来源：03-desktop-tauri）

| 编号 | 要求 |
|---|---|
| R-P0-10 | spawn `freehand web --background`，`stdio=["ignore","pipe","pipe"]`，不注入环境变量，45s 超时 |
| R-P0-11 | 只读 stdout **首行** JSON；校验 `http://127.0.0.1` + token；无 ping 轮询 |
| R-P0-12 | `~/.freehand/web.json` + build hash 复用/替换 |
| R-P0-13 | 每小时后端 `/api/ping`，连续 2 次失败重启（遮罩 → 750ms → 重启 → 重放状态） |
| R-P0-14 | IPC：9 invoke + 4 send + 1 同步 pathFor + 1 订阅 onCommand + platform 属性，全部 origin 校验 |
| R-P0-15 | 通知是自绘第二窗口，不用系统通知；通知音照搬 VOICES/CHIMES |
| R-P0-16 | `freehandd __terminal__` 子命令必须存在 |

### 3.3 实现与验证（来源：06-impl-desktop）

| 编号 | 要求 |
|---|---|
| R-P0-17 | 窗口加载 `http://127.0.0.1:<port>/?token=…`，不走 `frontendDist` |
| R-P0-18 | 先建隐藏窗口再 navigate；`setup` 不能 await |
| R-P0-19 | `platform` 返回 `darwin/win32/linux`（不是 `macos/windows/linux`） |
| R-P0-20 | 拖拽用 `dragDropEnabled:false` + 路径注册表；`#attach` 需捕获阶段补路径 |
| R-P0-21 | sidecar 五级查找；Windows 第 5 级裸名缺陷要修 |
| R-P0-22 | 自动更新改为 Rust 驱动（不用 JS `downloadAndInstall`） |
| R-P0-23 | 保留 `release-updates.js` 的三条防呆（版本单调、产物齐套、签名存在） |
| R-P0-24 | 三平台只能手工验收的 11 项要列成清单逐条走 |

### 3.4 详细执行（来源：09）

| 编号 | 要求 |
|---|---|
| R-P0-25 | 工程结构：`src-tauri/` + `ui-shell/tauri-shim.js` + 原样复制的 `web/` |
| R-P0-26 | 逐字复刻 `window.freehandDesktop`（9 invoke + 4 send + 同步 pathFor + 订阅 onCommand） |
| R-P0-27 | **应用命令必须在 `permissions/*.toml` 用 `commands.allow` 声明**，否则报 `not allowed. Plugin not found` |
| R-P0-28 | WebView2 数据目录必须 `.data_directory(<可写路径>)`；`WEBVIEW2_USER_DATA_FOLDER` 不够 |
| R-P0-29 | 拖拽 shim 不得修改 `app.js`；无法覆盖时的极小改动需登记 |
| R-P0-30 | `-webkit-app-region` 只影响 macOS，不得据此关 `decorations` |
| R-P0-31 | `focusable:false` 通知窗点击后需显式 `focus()` |
| R-P0-32 | WKWebView 无 `autoplayPolicy`，冷启动首声可能被拒；用 Rust 侧 `rodio` 兜底 |
| R-P0-33 | 打包：`externalBin` sidecar + `latest.json` + minisign；开发态跳过更新 |
| R-P0-34 | **壳层 i18n 通道**：上游 i18n 只覆盖 DOM（`web/i18n.js`，仅 en/zh，按英文原文映射），Electron 壳的菜单至今全英文。Tauri 壳必须把页面的语言（`document.documentElement.lang`）经 shim 上报给壳，菜单/通知等原生 chrome 跟随切换；上报器必须等 `window.__TAURI__` 就绪（初始化脚本阶段它还不在，直接调用会被 try/catch 吞掉） |

---

## 4. Phase 1 要求（M0–M9）

### M0 骨架（R-M0）

| 编号 | 要求 |
|---|---|
| R-M0-01 | workspace 结构 + 构建脚本（Windows 需 MSVC 环境注入） |
| R-M0-02 | cargo 源必须绕开 rsproxy：用独立 `CARGO_HOME`（新增/覆盖源名都会被 cargo 拒） |
| R-M0-03 | 夹具生成器 `tools/gen_fixtures.py`，从 Python 原版 dump 期望值 |
| R-M0-04 | 一块契约一个 fixture 文件 |
| R-M0-05 | `--check` 供 CI；上游变化时先失败 |

### M1 core（R-M1）

| 编号 | 要求 |
|---|---|
| R-M1-01 | 定价表 52 项，含 `long`/`long_above` |
| R-M1-02 | `_per_million` **必须除法**（`x/1e6`），字面量差 1 ulp |
| R-M1-03 | `base_model` 归一化：`@` 前、最后 `/` 段、`:` 前、小写、族前缀、最长后缀 |
| R-M1-04 | `DEFAULT_CONFIG` 全键 + 32 条 `_doc` 逐字 |
| R-M1-05 | `tool_specs` 逐字节（`2>&1 &` 后两个空格、U+2013、U+2192） |
| R-M1-06 | `prompt.md` 原文 + 两占位符替换 |
| R-M1-07 | JSON 三档编码：`indent=1`+`ensure_ascii=False`、默认分隔符+`\uXXXX`、紧凑 blob |
| R-M1-08 | 文本边界按**码点**；`truncate_middle` 逐字节对齐 |
| R-M1-09 | `round` 用 ties-to-even；`-0.0`、`1e16` 等形态需自定义 formatter |
| R-M1-10 | `error_detail`/`invalid_arguments` 文案逐字 |
| R-M1-11 | `model-icons.json`：436KB，`OnceLock` 懒加载，解析失败回落空表 |
| R-M1-12 | core 不碰 IO；`write_json`/`sha`/`src_hash` 移到 session |

### M2 providers（R-M2）

| 编号 | 要求 |
|---|---|
| R-M2-01 | SSE 解析：字节→行自写，行→事件照抄 |
| R-M2-02 | 四类 provider：Responses / Chat / Anthropic / WS |
| R-M2-03 | 6 个转换函数逐字段；image part 三格式差异 |
| R-M2-04 | **两套 JSON 序列化并存**，不可统一 |
| R-M2-05 | usage 三套缓存口径：Responses 已含、Chat 已含、Anthropic 需相加 |
| R-M2-06 | 流结束判定不对称：Responses 缺 completed 必报；Chat 有 finish_reason 即可 |
| R-M2-07 | `_text` 与 `_plain` 不可合并 |
| R-M2-08 | `calltrace.frame` 用**值占位**，不能删键 |
| R-M2-09 | `reqwest` 默认头（gzip、User-Agent）必须对齐或关闭 |
| R-M2-10 | `serde_json` 用 `preserve_order` + `arbitrary_precision` + `float_roundtrip` |
| R-M2-11 | 超时用 socket 级 `read_timeout`，不用整体 timeout |
| R-M2-12 | Anthropic 流聚合器须自研（content_block + input_json_delta + usage） |
| R-M2-13 | `enum Provider` 而非 trait；`AgentHost` trait 替代 duck typing |
| R-M2-14 | tool call 增量拼装用 `BTreeMap<index, slot>` |
| R-M2-15 | WS 失败回退并重置计数 |
| R-M2-16 | 请求对账三级：语义 / 字节 / 全量，白名单逐条给出处 |
| R-M2-17 | 假服务器必须能吐固定字节、按 chunk 延迟、半截断开、省略 Content-Type |
| R-M2-18 | `anthropic-version`/`beta` 头值待确认后固定 |
| R-M2-19 | `Anthropic.send` 的 `ImportError → 400` 在 Rust 无对应，**删除而非伪造** |
| R-M2-20 | `calltrace` 落盘结构：目录、文件名、blob 哈希 |

### M3 runtime（R-M3）

| 编号 | 要求 |
|---|---|
| R-M3-01 | Agent 拆数据面/控制面；控制面不能私有 |
| R-M3-02 | `CancellationToken` 每 turn 换（不可复原） |
| R-M3-03 | `cancel()` 吞所有异常；锁用同步 Mutex，临界区不能 await |
| R-M3-04 | transcript 字节契约 + sha 对应该字节 |
| R-M3-05 | `saved_len` **延迟更新**；`good=False` 不覆盖 `last_good` |
| R-M3-06 | 持久化时序：`flush_notes` → `save_transcript` → `save_meta` |
| R-M3-07 | `result.md` 由 `Agent::finish` 写，格式固定 |
| R-M3-08 | status line 逐字符（千分位、`.2f`、`cost_known` 省略） |
| R-M3-09 | 三层重试共用 `_retry_waited` 与 budget，每次 `call_model` 清零 |
| R-M3-10 | 取消的 bash 不计 `bash_calls`、输出不给模型 |
| R-M3-11 | headless 取消 = crash 语义（计数、good=False、last_error、退出 1） |
| R-M3-12 | bash 执行：进程组、超时 kill 全树、输出落盘与两级截断 |
| R-M3-13 | harbor 扁平定价 `{1e-5, 1e-6, 5e-5}`，刻意缺 long/cache_write |
| R-M3-14 | 模型可见备注 `[harness]` 文案逐字 |
| R-M3-15 | 数据面/控制面必须拆开：`providers` 直接读写 `_steer`/`_resp`/`_set_abort`（`providers.py:394/453/392/598`、`agent.py:788/516`），控制面不能私有 |
| R-M3-16 | `cancel()` 临界区用 `std::sync::Mutex`（同步上下文、不能 await）；`_set_abort` 在已取消时**锁外**立即调用一次 |
| R-M3-17 | `Cancelled` 必须穿透 `except Cancelled: raise`；吞掉会把用户停止变成模型可见的工具错误 |
| R-M3-18 | `tokio::process` 八条：`process_group(0)`+`kill(-pgid)`；两次 `try_clone` 共享偏移（**不 pipe**，否则大输出死锁）；kill 后必须再 `wait()` reap；`out_path` 的 turn 需在 `1682` 递增之后；两级截断按字节/按字符不可合并 |
| R-M3-19 | 五条持久化序列都要实现且不可互换：`run_turn` 收尾、`run()`+`finish()`、`submit()`、`compact_context` 的 finally、`interrupted()`/crash |
| R-M3-20 | 假 provider 两层：进程内 stub + 复用 `fakes.py` 脚本格式的真 HTTP 服务端 |
| R-M3-21 | S1–S10 场景表，每行标注对应的 Python 对照测试 |
| R-M3-22 | 取消/超时/断线的注入手法：header 前后延迟、半截 SSE 断流、`kill(-pgid,0)==ESRCH` 残留检查 |

### M4 session + CLI（R-M4）

| 编号 | 要求 |
|---|---|
| R-M4-01 | 磁盘布局与 `session.json` 字段 |
| R-M4-02 | 会话 ID 规则、列表只列发过消息、按最后消息时间排序 |
| R-M4-03 | 删除到 `trash/`；`sessions rm` 真删 |
| R-M4-04 | 设置合并 14 步优先级不可错序 |
| R-M4-05 | `model_defaults` 用 `get`；同一函数内两种 falsy 语义并存 |
| R-M4-06 | `<context>` 块逐字节，结尾 `\n</context>\n\n` |
| R-M4-07 | 40000 截断按码点（`"中"×20001` 不截断） |
| R-M4-08 | `DISPLAY_NOTE` 含源码硬换行，不得重排 |
| R-M4-09 | JSON 编码档属于**写入点**，不属于文件 |
| R-M4-10 | 三套写盘策略不可统一 |
| R-M4-11 | OAuth PKCE + 127.0.0.1 回调 + 端口回退 + 300s 余量 + 双检 |
| R-M4-12 | Windows 凭证权限：`chmod(0600)` 是空操作，需 DACL 方案 |
| R-M4-13 | 压缩切点保护 tool call 组；摘要以 PREFIX/SUFFIX 包成 user 消息 |
| R-M4-14 | `threshold` 的 `isinstance(int)` 把 `true` 当 1，拒绝 float |
| R-M4-15 | 附件：MIME 嗅探、大小上限、剪贴板取图 |
| R-M4-16 | clap 必须关闭 `-V`、`help` 子命令、长选项缩写 |
| R-M4-17 | 两个预处理：`first_message`、`mcp add` 的 `--` 预切分 |
| R-M4-18 | `--resume ""` 真值分叉（headless 假 / 交互 None） |
| R-M4-19 | `check` 的 flag 继承有真有假（`--effort` 静默忽略顶层） |
| R-M4-20 | `--json` 与流式 summary 互斥 |
| R-M4-21 | 退出码 0/1/2/130 |
| R-M4-22 | 15 顶层命令 + mcp 6 二级动作（`add` 不是顶层） |
| R-M4-23 | 帮助文本"等价"四条判据；禁止 `override_usage` 凑版式 |
| R-M4-24 | 环境变量清单逐条 |
| R-M4-25 | 14 步合并的**键序**要 dump 成黄金样本（三个场景；`api_base` 是条件插入，路由键序按 `gateway_route` 分支不同） |
| R-M4-26 | 40000 截断必须有实测用例：`"中"×20001`（60003 字节）**不截断** |
| R-M4-27 | `first_user_text` 的空标题：0.1.4 已有 `if text else ""` 保护，**无需复刻旧 IndexError** |
| R-M4-28 | `auth.json` 在 Windows 上 `st_mode=0o666`，`chmod(0600)`/`os.open(0o600)` 均为空操作；需 DACL 三方案择一 |
| R-M4-29 | PKCE 登录须端到端可验：回调 200 body、授权 URL 参数顺序、code exchange 字段、`_clear_tokens` 保留的 9 个键；刷新边界 `expires_at-300 == now` 恰好刷新、`force_refresh`+fresh+token 已变 → **0 次请求** |
| R-M4-30 | `error_code({"error":{"code":0}})` → `None`（falsy 跳过），空串**不**保留 |
| R-M4-31 | 压缩切点实测：样本 `cut=7`、`history=[0..5]`、`prefix=[6]`、`kept=[7,8,9]`；`pending` 非空 → `None`；滚动摘要带 `previous` |
| R-M4-32 | `models.json` 24h 缓存 + `models.dev` 同步 |
| R-M4-33 | **锁终态（2026-12-08）**：Unix `flock` 与上游一致；**Windows 无条件 `LockFileEx`**（显式标注为新增语义，上游 Windows 不加锁）；不实现 `FREEHAND_LOCK` 运行期开关 |
| R-M4-34 | 三段解析管线：`first_message` → `mcp --` 预切分 → clap |
| R-M4-35 | 11 条 argparse→clap 语义差异逐条处置（不是笼统"兼容"） |
| R-M4-36 | 输出三层解耦：命令逻辑 / 渲染 / 流（便于快照测试） |
| R-M4-37 | `run_print` 逐步实现；注意 argparse 默认值 `SUPPRESS` 的语义差别 |
| R-M4-38 | `web` 四分支、`ensure` 状态机、`build_id`（exe 哈希 + `FREEHAND_WEB_BUILD` 覆盖）、`/api/ping` 必回 `{build,version,busy,pid}` |
| R-M4-39 | 快照台架：固定 HOME/会话目录/时钟/UUID + 8 条归一化规则 |
| R-M4-40 | 逐命令 80+ 用例（A–O 分组），标注应最先写的 7 条 |
| R-M4-41 | 12 条次要返工点：`sessions rm` 不带 id 输出字面量 `None`、确认只认 `"y"`、`mcp tools` 未知 server 退出 2 而 `mcp remove` 退出 1 |

### M5 TUI（R-M5）

| 编号 | 要求 |
|---|---|
| R-M5-01 | 可重绘日志模型：`blocks`+`starts`+`lines`，不用追加式 |
| R-M5-02 | 折叠是原地重绘；`ctrl+o` 翻转全局 `expanded` 后整屏 reflow |
| R-M5-03 | Esc 挂起 + 100ms；4 个双击窗口；显式解析 `CSI 13;N u` |
| R-M5-04 | 按宽度渲染；缓存键 `(width, expanded)`；Markdown 两级缓存 |
| R-M5-05 | footer 先缩进度条（`BAR_MIN=8`）再丢元素 |
| R-M5-06 | resize 锚定"第几块第几行" |
| R-M5-07 | 23 条斜杠命令 + `!`/`!!` + 粘贴阈值 |
| R-M5-08 | 非 TTY/管道降级行为一致 |
| R-M5-09 | Windows：termios/OSC11/剪贴板/取图替换，OSC11 必然退化 |
| R-M5-10 | crossterm 无字节级钩子：二选一（`PushKeyboardEnhancementFlags` 或自持 tty + `vte`） |
| R-M5-11 | ConPTY 重渲染：PTY 测试只能断言屏幕内容 |
| R-M5-12 | golden 由 rich `export_text()` 生成，不手写 |
| R-M5-13 | 主验收走事件流注入（抽象输入层 + 注入 Clock/Caps） |
| R-M5-14 | 渲染统一"按宽度渲染成 `Vec<Line>`"一层 |
| R-M5-15 | 表格/网格用 scratch `Buffer` 桥；宽字符次格 symbol 为空 |
| R-M5-16 | 单线程 reduce + mpsc，不用 `Mutex<LogState>` |
| R-M5-17 | 模态 eager（`ttimeoutlen=0.05`）+ 同批事件零延迟快速路径 |
| R-M5-18 | 6 项需实机确认（crossterm CSI-u、`arboard` 取图、宽度差异、syntect、ConPTY resize、inline code 间距） |

### M6 Web（R-M6）

| 编号 | 要求 |
|---|---|
| R-M6-01 | 实时层是 **SSE 不是 WS** |
| R-M6-02 | 首帧 `hello{state,resumed,seq}`；15s `: ping`；`Last-Event-ID` 补发；500 条环形缓冲 |
| R-M6-03 | 注册 listener 与取 missed 同锁（原子性） |
| R-M6-04 | `KeepAlive` 必须 `.text("ping")` |
| R-M6-05 | 每条连接 `mpsc`，共享 `VecDeque` 环；不用 `broadcast` |
| R-M6-06 | 静态资源：启动时内存快照、只扫顶层、4 种后缀、无 SPA 回退、`/index.html` 不在表 |
| R-M6-07 | 双 `Cache-Control` 实际三处（含 `/file`） |
| R-M6-08 | 鉴权四要素：Host / Origin / POST 强制 JSON / `Authorization: Bearer`；GET 资源用 `/api/ticket` 的路径 ticket |
| R-M6-09 | `GET /?token=` 返回页面（200）且在鉴权之前；静态资源只做 Host 检查 |
| R-M6-10 | 鉴权 403、业务 409；GET 裸 ValueError 500、POST 参数 400 |
| R-M6-11 | 并发：`Mutex<HashMap>` + `OnceCell` + `spawn_blocking`；RLock 可重入是硬需求 |
| R-M6-12 | 57 条路由（30 GET + 27 POST，编号口径见 §4 表）；workbench 是 19 GET / 18 POST |
| R-M6-13 | query 重复键取首值；`?n=abc` 的 500 行为待决策 |
| R-M6-14 | 57 条的计数口径必须写死：静态 24 文件算 1 条、两侧 404 兜底各算 1 条 |
| R-M6-15 | Router 骨架要显式处理 5 类匹配坑：`{name}.svg`、`route("/{name}")` 导致 POST 405、漏 `NormalizePath` |
| R-M6-16 | 请求管线用 `AllowedGet`/`AllowedPost` extractor 表达 Python 的 if 顺序 |
| R-M6-17 | 静态资源三种读盘方案中选"启动时 `read_dir` + `web_dir` 可注入"；**否掉** `include_bytes!`（会破坏 desktop 404-补文件机制） |
| R-M6-18 | `themed()` 逐字节；`bootstrap.js` 用 `ensure_ascii=True` 并 `<`→`\u003c` 自写转义 |
| R-M6-19 | `allowed()` 六步：Host 缺失即 403、Origin 缺失放过、Content-Type 分号前精确等值、Bearer 与 ticket 二选一；不存在 cookie |
| R-M6-20 | 验证台架：`oneshot` 表驱动 57 条 + SSE 12 条（含 `atomicity_under_churn` 并发压测） |
| R-M6-21 | 前端零改动三层验收：24 项 SHA256（2026-12-16 起除 `patches/web-ui.json` 登记的 `app.js`/`i18n.js`/`workbench.js`/`index.html`/`workbench.js` 改验“上游原文+`patches/web-ui.patch` == 本目录”，见 `docs/18` L-68）+ 契约回放 + Playwright 断言关键接口被调用 |
| R-M6-22 | 403/409 回归表 |

### M7 Desktop（Rust，R-M7）

| 编号 | 要求 |
|---|---|
| R-M7-01 | sidecar `freehandd`；窗口加载 loopback URL |
| R-M7-02 | 启动契约逐字同 Phase 0 |
| R-M7-03 | `web.json` 复用/替换；ping 重启 |
| R-M7-04 | 9 invoke + 4 send + pathFor/onCommand 全 origin 校验 |
| R-M7-05 | `platform` 三值映射 |
| R-M7-06 | 打包/更新与 Phase 0 一致，只换二进制 |
| R-M7-07 | 通知第二窗口、音效、缩略图、`__terminal__` |
| R-M7-08 | 崩溃恢复：遮罩、750ms、状态重放 |
| R-M7-09 | sidecar 查找五级（修 Windows 裸名缺陷） |
| R-M7-10 | 拖拽/`#attach` 路径注入 |
| R-M7-11 | 单实例、窗口状态、菜单 |
| R-M7-12 | 6 处 Tauri API ⚠spike 需实机确认 |

### M8 外围（R-M8）

| 编号 | 要求 |
|---|---|
| R-M8-01 | workbench 19 GET / 18 POST（0.1.3 口径）+ 错误信封 `{"error","code"}` |
| R-M8-02 | `confirm is True` 严格布尔（字符串不得通过） |
| R-M8-03 | workbench_state：逐子键 seq + `(key,client)`；48MB/96MB 双限 |
| R-M8-04 | snapshots 私有 git-dir、alternates 借用、>1MB 排除 |
| R-M8-05 | 快照"作者归属"不是时间戳；缺 `end` 必须拒绝 |
| R-M8-06 | `tools_gate` = 模型先跑、bash 后等 |
| R-M8-07 | meter 只是展示层，不算 token/cost；`cost_known` 单向 |
| R-M8-08 | MCP 只在 bash 里访问，不变成模型工具 |
| R-M8-09 | export timeline 必须 `Vec`（rewind 截断） |
| R-M8-10 | git 的 5 条"不能自己写"理由成立：必须调外部 git |
| R-M8-11 | 34 项 action 测试表 + 8 组专项 |
| R-M8-12 | `advanced` 返回 `request_extra`（与注释矛盾，以行为为准） |
| R-M8-13 | `freehand.seen` 写坏时 `GET usage` 500（照抄） |
| R-M8-14 | `remote-add` scp 形态不过 `endpoint()`，不要补校验 |
| R-M8-15 | `parse_mcp` 允许空 value |
| R-M8-16 | GET 与 POST 错误码不对称（500 vs 400） |
| R-M8-17 | `workbench_state` 的 `>` 与 `>=` 之差会导致复活 null 删除 |
| R-M8-18 | 落地 8 步，每步带门槛 |

### M9 Windows（R-M9）

| 编号 | 要求 |
|---|---|
| R-M9-01 | `bash -lc` 用随包 bash（Git for Windows），不退化成 `sh` |
| R-M9-02 | 进程组用 `CREATE_NEW_PROCESS_GROUP`；终止用 `taskkill /F /T` |
| R-M9-03 | `termios` 换 Windows Console API；OSC 11 回退默认主题 |
| R-M9-04 | `fcntl`：Windows 上游本就不加锁；加锁是新增语义须标注 |
| R-M9-05 | 剪贴板 Win32 API + OSC 52 兜底；取图为新增能力 |
| R-M9-06 | 五项替换各独立测试：命令、进程树、终端、锁、剪贴板 |
| R-M9-07 | **共有语义零回归**（**Windows 上** L1–L4 零差异，证据为 Windows 跑出的 parity 报告；2026-12-09 由 WSL2 改口径）为否决项 |

---

## 5. 跨文档硬要求（R-G）

| 编号 | 要求 | 来源 |
|---|---|---|
| R-G-01 | 模型可见内容逐字一致（prompt/tool_specs/状态行/备注/context_block） | 00 §7 |
| R-G-02 | transcript 保序 + 未知字段透传 | 00 §3 |
| R-G-03 | 两套 JSON 序列化并存 | 00 §7 |
| R-G-04 | usage 三套口径不可混用 | 00 §7 |
| R-G-05 | 不做"超时即成功" | 00 §7 |
| R-G-06 | 凭证永不落日志/transcript/夹具 | 00 §7 |
| R-G-07 | crate 依赖方向：core←providers←runtime←界面 | 00 §4 |
| R-G-08 | 不引入"替模型做决定"的框架 | 00 §6 |
| R-G-09 | 期望值只由 Python 原版产生 | 01 §2 |
| R-G-10 | 测试永不调用真实模型 API | 01 §6 |
| R-G-11 | 文本边界按码点 | 06-playbook §5 |
| R-G-12 | 并发：先写语义等价的最小版本，差异标注 | 06-playbook §5 |
| R-G-13 | 每个模块完成判据 = 契约零差异 + 失败路径有测试 + 待确认项回填 | 06-playbook §6 |
| R-G-14 | 跨模块契约必须有集成测试（不只单测） | 06-playbook §3 |
| R-G-15 | 三方对照：源码 ↔ 规格 ↔ 实现 | 07 §1 |
| R-G-16 | 差异只有四类，处理规则固定；不许和稀泥 | 07 §2 |
| R-G-17 | 新发现必须进台账（条目数见 `07-reconciliation.md`，不在此写死） | 07 §4 |

### 对齐类（R-A，来源：01-alignment）

| 编号 | 要求 |
|---|---|
| R-A-01 | 期望值只能由 Python 原版产生（`gen_fixtures.py`），**人工不得手写** |
| R-A-02 | 一块契约一个 fixture 文件，失败能定位到契约 |
| R-A-03 | `--check` 进 CI：上游变了但夹具没更新时先失败 |
| R-A-04 | L1 纯函数：逐字节/逐位，零差异 |
| R-A-05 | L2 模型可见层：字符串完全相等（含千分位、两位小数、空格） |
| R-A-06 | L3 协议层：请求体逐字段相等 + 流结果相等 + **错误文案也相等** |
| R-A-07 | L4 CLI/界面：stdout/stderr/退出码快照相等 |
| R-A-08 | 六类不可逐位对齐项必须有明确处理：抖动（只测骨架）、时间戳、UUID、耗时、绝对路径、并发顺序 |
| R-A-09 | 归一化只允许 7 条，多一条即降低标准 |
| R-A-10 | TUI 的 golden 由 rich `export_text()` 生成；主验收走事件流注入 |
| R-A-11 | 假服务器必须覆盖四类结局：正常完成、流截断、HTTP 错误、200 但流内 error |
| R-A-12 | 新增行为必须带测试；不带测试的行为变更不予合入 |

---

## 6. 要求 → 验收 三向索引

| 阶段 | 要求编号 | 验收编号 |
|---|---|---|
| Phase 0 后端 | R-P0-01~09 | `P0-BE-01..07` |
| Phase 0 壳 | R-P0-10~16、25~33 | `P0-SH-01..06`、`P0-IPC-01..13` |
| Phase 0 拖拽 | R-P0-20、29 | `P0-DR-01..05` |
| Phase 0 打包 | R-P0-22、23、33 | `P0-PK-01..04` |
| Phase 0 前端 | R-P0-04、08 | `P0-FE-01..02` |
| M0 | R-M0-01~05 | `A-M0-01..03` |
| M1 | R-M1-01~12 | `A-M1-01..10` |
| M2 | R-M2-01~20 | `A-M2-01..12` |
| M3 | R-M3-01~22 | `A-M3-01..12` |
| M4 | R-M4-01~41 | `A-M4-01..10` |
| M5 | R-M5-01~18 | `A-M5-01..07` |
| M6 | R-M6-01~22 | `A-M6-01..09` |
| M7 | R-M7-01~12 | `A-M7-01..05` |
| M8 | R-M8-01~18 | `A-M8-01..07` |
| M9 | R-M9-01~07 | `A-M9-01..06` |
| 对齐方法 | R-A-01~12 | `A-L1` 与各阶段判据 |

**计数核对（可复跑）**：唯一要求编号 **240** 条 —— P0=34、M0=5、M1=12、M2=20、M3=22、M4=41、M5=18、M6=22、M7=12、M8=18、M9=7、G=17、A=12。验收编号 **119** 条（`A-*` 81 + `P0-*` 38）。验收按组覆盖要求，一组可覆盖多条（例如 `A-M1-01` 覆盖 R-M1-01/02/03）。

---

## 7. 已决事项（不可再讨论）

| # | 决策 |
|---|---|
| 1 | 原生支持 Windows（能力扩张，需替换 POSIX 依赖） |
| 2 | 跟随上游：前端不为 Tauri 改造，缺口由壳与 shim 承担 |
| 3 | workbench：**19 GET / 18 POST**（新增 `limits`/`model-metadata`/`limits-install`）。旧口径"19 是全站 POST 总数"= 0.1.1 时代的 17+2；`docs/03` 的 **30 GET/27 POST（57 条）**是另一套全站路由编号，勿混用 |
| 4 | 桌面端用 Tauri v2，不用 Electron（**2026-12-23 已推翻：迁回 Electron + TypeScript**） |
| 5 | 只交付文档的旧约束已由 Phase 0 实施取代：Phase 0 允许写壳代码 |

---

## 8. 变更规则（防止"加了新要求就忘了旧的"）

1. **唯一清单**：任何新要求先加到本文对应阶段，编号递增，**不新开文档**。
2. **三个同步**：加要求时必须同时更新 (a) 本文对应阶段表、(b) `11-acceptance.md` 的验收项、(c) `07-reconciliation.md` 台账（若涉及差异）。
3. **顺序变动**：调整顺序只改 §2 与 §6 两张表，其余引用不变。
4. **完成即标记**：某项落地后在本文对应行标注 `[已达成 日期]`，evidence 写进 `11`。
5. **每轮交付前自检**：本文 §3+§4 的要求总数与 §6 验收覆盖数是否一致；差异必须为 0 或有解释。

---

## 9. 进度快照（2026-12-03 实测）

| 要求组 | 状态 |
|---|---|
| R-P0-01..09 路线与范围 | 已达成：Windows 原生后端、壳加载真实 UI、关窗不中断 |
| R-P0-10..16 迁移契约 | 基本达成：首行 JSON、loopback+token 校验、13+1 项 IPC、通知窗口；`__terminal__` 判定 **N/A**（上游 `terminals.py:20` 在非 POSIX 直接拒绝，`__terminal__` 只是 POSIX 打包入口） |
| R-P0-17..24 实现与验证 | 部分达成：`data_directory`、`platform` 映射、拖拽 shim、单实例、看门狗、更新脚本已就位；自动更新未启用 |
| R-P0-25..33 执行细节 | 已达成：16 个 IPC 成员、权限声明、i18n 通道、看门狗、打包配置拆分 |
| R-P0-34 壳层 i18n | 已达成：`lang: zh` 落盘，菜单随页面语言重建 |
| 验收（docs/11 §4） | **20 通过 / 0 失败 / 16 人工**（`desktop/verify-out-v7`） |
| 安装包 | **已交付且自包含**：`dist/installer/FreeHand_0.1.5_x64-setup.exe`（24.32 MB，安装后 36 MB）。sidecar 为 PyInstaller 冻结的 onefile，目标机无需 Python；把源码目录改名隐藏后安装版仍能启动并 `ping` 200 |


### Phase 1 进度（2026-12-03）

| 阶段 | 状态 | 证据 |
|---|---|---|
| M0 骨架与夹具 | **过门** | `tools/gen_fixtures.py` 从 Python 原版生成 12 份夹具；`--check` 二次运行退出 0 |
| M3 运行面 | **过门（A 清单 + R-M3 补齐）** | `A-M3-01..12` 逐条对上：端到端 `transcript.json` 与 Python 原版**逐字节相等**（01）、`transcript_sha` 对字节（02）、`result.md` 逐字节（03）、journal 键集合与值**差异 0**（04）、23 个计数字段（05）、状态行（06）、编辑采纳与 400 回滚（07/08）、bash 取消（09）、headless 取消走 crash（10）、三层预算（11）、harbor 定价（12）。`cargo test -p freehand-agent`：**336 测试**（2026-12-30 上游 0.2.2 同步后按树内 `#[test]` 实测；`A-M0-03` 以本数为准）。R-M3 的三处缺口已补齐（`runtime_features.rs` 8 条判据）：`compaction` 接入 `run_turn`（阈值/溢出两条路径、摘要请求、归档、失败不污染上下文计数）、`progress` 提醒（旧 `progress.py` 的计数/静默秒数/上限与 `[harness]` 原文）、inbox 在每轮 `turn += 1` 之前按顺序消费（含图片 part 与 `delivered` 事件），另含 observer 流事件与 `ContextFull` 摘要 |
| M2 providers | **过门** | `A-M2-01..12` 逐条对上（详见台账第 90 条）。`cargo test -p freehand-providers`：**366 测试**（2026-12-30 上游 0.2.2 同步后按树内 `#[test]` 实测）。含 JSON 双拼写、SSE、三家请求体与流语义、格式转换、错误分类、传输与两层重试、`calltrace`、`send()` 与注册表、清理层与调用配对、Anthropic `cache_points`/`relay`、真实 WebSocket（含回退与 steer 状态机）。**已知差距**：代理 CONNECT、WS 帧字节级对账、steer 不自动插 user item |

**Phase 0 收尾（2026-12-03）**

| 项 | 结论 |
|---|---|
| 安装包 | **已被 0.1.5 取代**：`0.1.1` 的 2.45 MB 包内 sidcar 仍是 venv 转发器（仅本机可用）；自包含版本见上方 `0.1.5`（24.32 MB）。两版都用本机 `makensis` + `src-tauri/nsis/installer.nsi` 离线产出 |
| P0-PK-01 安装/卸载 | **人工验收通过**：静默安装后 4 个文件、HKCU 卸载项、桌面与开始菜单快捷方式齐全；静默卸载后目录、注册表、快捷方式、进程全部清除 |
| P0-PK-02/03 更新流程 | 仍为人工：需签名 feed 与旧版本产物 |
| `__terminal__` | N/A（上游非 POSIX 直接拒绝，见台账第 60 条） |
| 打包脚本 | `desktop/scripts/package-exe.ps1`：每次打包自动 +1（`-DryRun` 只算版本，`-NoBump` 重打同版本） |
















---

## 10. 剩余量与完成度（滚动更新）

> **旧快照警示**：§10.2–10.6 是 2026-12-03/04 的记录，其中"已完成约 89 条 / 37%"、"121 条中过 75 条 / 62%、M4–M9 的 37 条全部为 0"、"剩余 40–60 人日"以及 §10.5/§10.6 的估算与建议顺序**均已失效**，不得再用于判断完成度。当前以 §13/§14 和 `python tools/acceptance.py --strict` 实跑结果（2026-12-07：119 条中 69 auto-pass / 0 auto-fail / 47 manual / 3 unknown）为准。

本节是**进度快照**，每完成一个里程碑就改一次，数字必须与 `tools/selfcheck.py` 的输出一致。

### 10.1 里程碑

| 阶段 | 验收 | 状态 | 说明 |
|---|---|---|---|
| Phase 0 桌面端 | `P0-*` 20 自动 + 16 人工 | ✅ | 安装包 0.1.6 自包含；`P0-PK-01` 已过，其余按 `12-manual-walkthrough.md` 走 |
| M0 骨架与夹具 | `A-M0-01..03` | ✅ | 12 份夹具，`--check` 稳定 |
| M1 core | `A-M1-01..10` | ✅ | 定价/配置/tool_specs/prompt/token 估算 |
| M2 providers | `A-M2-01..12` | ✅ | 已知差距：代理 CONNECT、WS 帧字节级对账 |
| M3 运行面 | `A-M3-01..12` | ✅ 含 R-M3 补全 | compaction/progress/inbox 已接入主循环（`runtime_features.rs`） |
| M4 session + CLI | `A-M4-01..10` | **过门（已对齐上游 0.2.0）** | `cargo test -p freehand-session`：**130 测试**；`cargo test -p freehand-cli`：**337 测试**（2026-12-30 上游 0.2.2 同步后按树内 `#[test]` 实测）：`-p` headless、`--json`、`sessions`、`login/logout/status`、`models/trace/doctor/check/gc/stats`、`skills`/`mcp`、**`web` 子命令**、**`update`**（15 命令与上游同名同序）、**裸首词 opener**（`freehand "fix it"`）、**`-p` 的 SIGINT → 130**、**ChatGPT OAuth 浏览器登录**（PKCE S256、loopback 回调、code exchange、ID token 双检，`oauth_login.rs` 40 条）。`A-M4-03`（`new_config` 14 步）、`A-M4-04`（`<context>` 逐字节）、`A-M4-07`（判据本身不可机械化）、`A-M4-09`（中断 130）、`A-M4-10` 已机械化 |
| M5 TUI | `A-M5-01..07` | **接线完成，余纹理** | `freehand-tui` **282 测试**（2026-12-30 上游 0.2.2 同步后按树内 `#[test]` 实测；含 history 落盘、调色板 SGR 与代码行语法着色）；键位 48 条、23 斜杠命令、布局/footer/help、12 layout + 7 log golden、ask 模态、剪贴板）；`freehand-cli/live.rs` 把 `Session`/`Turn` 接到真实 runtime：worker 线程跑 `Agent::run_interactive`、**流式 delta 实时上屏**、observer→mpsc→UI 线程 reduce、每轮 checkpoint gate、Esc→`interrupted()`、退出回放 5000 行 + goodbye。**已补**：resume/fork/new 的 `start_over` 重放（last 40 entries + `Resumed …` 行）、`/new`/`/resume` 清屏、picker 模态（ask.rs）、`/export`/`/fork`/`/login`（含 OAuth）/`/logout`/`/skills`、图片 `[Image #n]` 随消息进入 provider、退出码。**余偏差**：没有上下文压缩动画（`meter.Slam` 舞台）、trust/`--resume` 无 ID 仍走文本列表、Markdown 表格未复刻 |
| M6 Web 后端 | `A-M6-01..09` | **主体完成，501 清零** | 已实现：管线/鉴权、静态 24 项、ping、SSE、会话生命周期、设置/模型/凭据、文件与图片、检索与列表、**turn 引擎**（message/interrupt 可用）、**undo/rewind/revert-files**（快照回滚、转录截断、`folder_busy`）、**branch/delete/config**（分支会话落盘、trash 与 controller 驱逐、configure 校验）、**suggestion**（独立模型调用、缓存与会话本身隔离）。`freehand-server` **397 测试**（2026-12-30 上游 0.2.2 同步后按树内 `#[test]` 实测）。**501 已清零**：shell、terminal start（ConPTY）、model-icons、`POST /api/mcp`、file-action 均有实现（台账第 155 条）。**未做**：`A-M6-01`（57 路由逐条对账）与 `A-M6-09`（前端功能回放）仍是 manual |
| M7 桌面接新后端 | `A-M7-01..05` | **C 点达成** | 桌面跑 Rust 后端（`freehand web` 子命令 + 打包脚本改造），安装包 **0.1.9 / 5.9 MB 且不含 Python**。`A-M7-01` 复跑 5 通过；`A-M7-04` 崩溃恢复实测通过；`A-M7-05` 终端面板（ConPTY）随 M6 的 `terminal start` 落地。仍需真实窗口的项见 `12-manual-walkthrough.md` |
| M8 外围 | `A-M8-01..07` | **功能面完成** | snapshots(16)/export(15)/gitflow(4)/meter(12)/MCP(14)/**workbench 37 action（19 GET + 18 POST）**(57)，`freehand-workbench` **296 测试**（2026-12-30 上游 0.2.2 同步后按树内 `#[test]` 实测）；另含模型目录同步（27） |
| M9 Windows 专项 | `A-M9-01..06` | **部分** | `A-M9-01/02/03/04/05` 已机械化为 auto-pass（四入口冒烟、bash 语义、三层进程树、会话锁、剪贴板两条链路）；**`A-M9-01` 四入口冒烟**由 `four_entry_smoke.rs` 用真二进制跑（headless / TUI 于 ConPTY / web / 桌面壳）。**剪贴板**：文本写入走 Win32 `CF_UNICODETEXT`（保留 pbcopy→wl-copy→xclip→`clip.exe`→OSC 52 回退），**取图**走 Win32 `PNG` 格式或 `CF_DIB`→零依赖 PNG 编码器（PowerShell 只做 `CF_BITMAP` 回退）；两条真机回环用例本机通过。`A-M9-06`（共有语义零回归）**已按需求方 2026-12-09 的决定改为 Windows 原生判据**：证据是 Windows 上跑出的 parity 全量报告（`fail=0 / drift=0`、四套件齐全），由 `tools/acceptance/m9.py` 机械读取；不再要求 WSL2 发行版 |

### 10.2 覆盖率

- **需求**：240 条中已完成约 **89** 条（P0 34 + M0 5 + M1 12 + M2 20 + M3 约 18），约 **37%**。
- **验收**：119 条（`A-*` 81 + `P0-*` 38）中 70 auto-pass / 0 auto-fail / 46 manual / 3 unknown；这是唯一有效口径。
- **代码**：上游 Python 16,558 行；已覆盖 `agent.py`(1703)、`providers.py`(1433)、`compaction.py`(219) 与 Phase 0 桌面端。**未覆盖约一半**，且集中在最大的几块（见 10.3）。

### 10.3 剩余的大块

| 模块 | 上游规模 | 所属 |
|---|---|---|
| `ui.py` + `tui.py` | 2,816 + 1,511 行 | M5 |
| `server.py`（57 路由） | 1,289 行 | M6 |
| `cli.py`（15 命令） | 1,362 行 | M4 |
| `control.py` | 1,031 行 | M4/M6 |
| MCP / export / snapshots | ~1,000 行 | M8 |

### 10.4 一个必须记住的依赖

**桌面端要切到 Rust 后端，前置是 M3 + M4 + M6，不是 M3 一项。** 桌面加载的是后端提供的网页，那个 HTTP 服务属于 M6；只有 M3 的话，Rust 侧没有东西能服务前端。

### 10.5 估算

原始估算是 62–94 人日；已消耗约 15–20 人日当量。**剩余约 40–60 人日**：

| 阶段 | 估算 |
|---|---|
| M4 session + CLI | 10 |
| M6 Web 后端 | 15（最大单块） |
| M5 TUI | 12 |
| M8 外围 | 10 |
| M9 Windows 专项 | 5 |

### 10.6 建议顺序

1. **M4** —— 让 `freehand` 命令由 Rust 提供（`-p` headless 已能逐字节对账，接 CLI 最自然）；
2. **M6** —— Web 后端能服务现有前端后，桌面即可真正切换，**冻结的 Python sidecar 退役**；
3. **M5 / M8** 并行；
4. **M9** 收口。



---

## 11. 决策记录：SuperAgent（推迟，最后酌情）


**决定**：本次重构**不实现** SuperAgent（产品内建的多 agent 编排）。记录在此，**等 M4–M9 全部完成、与原版等价之后，再酌情决定**。

**背景**：FreeHand 的立身之本是极简 —— 约 200 词 prompt、一个 `bash` 工具、模型可编辑的 `transcript.json`，没有 plan mode / todo / subagent / 自动压缩。240 条要求里没有一条涉及多 agent。

**术语要先分清**（这一点曾引起误解）：

| 说法 | 指什么 | 现状 |
|---|---|---|
| 重构过程用子 agent | 本项目的 DSH 会话派出的并行工作单元 | **已在用**，零成本 |
| 审计用了三路并行 | 三个**独立的** `freehand -p` 进程，日志收进同一 `audit/` 目录（每个日志首行自报 session id） | **已在用**，属产品外编排 |
| SuperAgent | FreeHand **产品内建**的编排层：自己拆任务、派生会话、汇总结果 | **未实现，本次不做** |

前两者都发生在产品**之外**：FreeHand 的 `transcript.json` 里从头到尾只有一个 agent 的对话，没有任何代码知道"派生子任务"。

**为什么现在不做**：

1. 会破坏验收基准 —— `A-M3-01/04` 的逐字节对账依赖"一个 session 一条 transcript"，多 agent 无上游参照物；
2. 数据模型要变（会话树）、锁假设要变（单写者）、预算要按整棵树算、UI 要重做（≈ M5+M6 再来一遍）；
3. 估算 +20–30 人日，会让当前 40–60 人日的目标再涨一半。

**将来若要做，入口条件**：M4–M9 过门、与原版逐项等价、有一份独立的需求与验收文档；届时应作为**新特性**立项，而不是混进"移植对齐"。

**零成本替代方案（现在就能用）**：用 shell 工具多次调用 `freehand -p`，外部编排 —— 审计那次就是这么跑的。

---

## 12. 上游更新如何调研（机制已部分落地）

见 **`docs/16-upstream-tracking.md`**。结论先写在这里，免得每次重问：

- **已有机制（2026-12-22 更新）**：`UPSTREAM.lock` 锚定 `src/freehand` 的逐文件 sha256 与总树哈希，当前为 **0.1.6 / 51 文件 / 23,718 行 / tree `eb75c2b3fe7b1b5d7b19e89cbde07c4b10fa67a8d886dd083287d921d6e6a359`**；`selfcheck --strict` 提交前重算并比对，基准被悄悄改动会挡住。`tools/upstream_diff.py` 出变更清单，`tools/gen_fixtures.py --check` 发现模型可见语义漂移，人工快照流程见 `docs/16` §5。**旧表述"没有机制"已过期**。
- **仍然没有的**：自动监测上游 release / 定时 CI（上游若发新版，仍需人告知或人工抓取）；`tools/upstream.py` 自动拉取/报告与行号自动重锚定均未实现。
- 夹具只覆盖已有契约，**新功能看不见**；0.1.3 升级就是人工确认后才按 §6.3 纪律执行的（差异清单 → 重生成夹具 → 逐条决策 → 更新锁 → 台账）。
- 文档锚点风险：2026-12-07 实跑 `selfcheck --strict` 报 1,641 处 `source-ref` 中 **223 处**符号超出 ±80 行；阅读 `file.py:line` 时以函数名而非行号为准。详见 `docs/16-upstream-tracking.md` §6/§7。

---

### 10.7 安装包构建节点（决策）

**只在 C 点（M7 完成、桌面切 Rust 后端）构建安装包。** 此前一律用开发态验证（`desktop/build.ps1 run`），不反复打包 —— M7 之前安装包的后端是冻结的 Python sidecar，打包只是换壳版本号。

### 10.8 C 点进展与验证（2026-12-04）

**M7 已落地**：`freehand_bin()` 开发态优先 `target/release/freehand.exe`（Python 仅作兜底对比）；`package-exe.ps1` 打包前自动 `cargo build --release -p freehand-cli` 并复制 Rust 二进制。

**真机验证**：壳启动 → 自动拉起 Rust 后端（进程路径确认为 `target
elease
reehand.exe`）→ `/api/ping` 200；`A-M7-04` 崩溃恢复：默认 60s 间隔 × 连续 2 次失败，用 `FREEHAND_WATCHDOG_SECS=2` 复测 12 秒内重启并 navigate。

#### 10.8.1 `A-M7-01` 复跑结果

工具 `tools/p0_recheck.py`，证据 `build/evidence/p0-rust-backend.json`：`P0-BE-01/02/03/04/07` **5 通过、0 失败**；`P0-BE-05/06`、`P0-SH-*`、`P0-IPC-*` **未判定**（需 Linux 对侧 / 真实 turn / 窗口 / 页面），不当作通过。

### 10.9 C 点达成：安装包 0.1.9

| 项 | 值 |
|---|---|
| 产物 | `dist/installer/FreeHand_0.1.9_x64-setup.exe` |
| 大小 | **5.9 MB**（带 Python sidecar 时为 24.32 MB） |
| 装后后端 | `%LOCALAPPDATA%\FreeHand\freehand.exe`，**12.24 MB 纯 Rust**，SHA256 与 `target\release\freehand.exe` 完全一致 |
| 验证 | 启动 → ping 200 → 首页 200 `title=Freehand`；关窗后后端存活且 ping 200；重复启动第二实例立即退出（单实例生效） |

### 10.10 真机缺陷与修复：窗口闪烁（2026-12-04）

**症状**：安装后打开，窗口持续闪烁。

**诊断方法**：给后端加 `FREEHAND_WEB_LOG=1` 的请求日志（落在 `web.log`），用日志把"页面在轮询"与"页面在反复重载"区分开 —— 从外部这两者看起来一样。

**根因**：`/api/models` 恒 502（全新安装没有 `models.json`），前端 `app.js:2558` 的 `if (!view.models) prefetchModels()` 每 3 秒重试一次，连带整块面板重画。日志证据：修复前 12 秒内 `git-summary` 连发 17 次；手工放入一份 `models.json` 后，同样 12 秒只剩 **1 个请求**。

**修复**：实现模型目录同步与回退（`freehand-workbench/src/catalog.rs`）：按上游 `sync_catalog` 的缓存结构（`{"fetched","catalog_synced","models":{slug:{display_name,context_window,pricing}}}`、`indent=1`、Python 浮点写法），15s 超时、原子写、单飞锁、60s 失败退避；同步失败时从 `freehand-core` 定价表派生回退列表（不写盘）。`G7/G26` 因此**不再 502**。新增 27 组测试，其中缓存字节结构与上游实跑夹具逐键比对。

## 13. 现状快照（2026-12-05 10:50；0.1.1 基准下的最后快照）

| 项 | 事实 |
|---|---|
| 运行时依赖 Python | **否**。安装包内含 `freehand-desktop.exe` + `freehand.exe`（Rust），无 PyInstaller sidecar |
| 构建依赖 Python | 否（Rust 工作区自洽）；**测试**里 MCP 假服务器需要一台可用的 python（见 `06-playbook.md` §3 的本机环境说明） |
| 「对齐」基准 | 仍需要上游快照（`UPSTREAM.lock` + 夹具），属**自愿的可验证性依赖**，非运行依赖 |
| 代码规模 | Rust 源码 94 文件 / 57,857 行；集成测试 77 文件 / 37,366 行 |
| 测试 | 全 workspace **1251 通过 / 0 失败 / 3 ignored / 92 组**（`cargo test --workspace --exclude freehand-desktop`） |
| 验收表 | 119 条（`P0-*` 38 + `A-*` 81）；`tools/acceptance.py`：**69 auto-pass / 0 auto-fail / 47 manual / 3 unknown**（`--strict` 退出 0） |
| 已通 | M0–M6 主体（57 条路由 501 清零）、M7（桌面跑 Rust 后端 + ConPTY 终端）、M8 功能面（workbench 37 action（19 GET/18 POST） / snapshots / export / MCP / meter / gitflow）、**M5 接线完成**（流式、replay、picker、图片、`/fork`/`/export`/OAuth 登录）、**M3 的 R-M3 缺口补齐**（compaction/progress/inbox）、**M9 剪贴板两条链路（Win32）**、M4 十条判据全机械化 |

**仍缺**（都是"需要别的运行时/窗口，或判据本身不可机械化"的项，不是已知坏掉）：

1. **TUI 的纹理偏差**：上下文压缩没有动画舞台（`meter.Slam`）、trust / `--resume` 无 ID 仍是文本列表、Markdown 表格未复刻（上游用 rich 的表格渲染）；
2. **需真实窗口/指针的人工项**：`P0-SH-*`、`P0-IPC-*`、`P0-DR-*`、`P0-PK-*`、`A-M7-01..05` 的一部分、`A-M5-01..05/07` 的终端回放；
3. **`A-M6-01`**（57 条路由逐条对账）与 **`A-M6-09`**（前端功能回放）仍 manual：前者需要逐路由的 Python 对照输出，后者需要浏览器/Playwright 级回放；
4. **`A-M9-06`**（共有语义零回归）已改口径为 **Windows 原生**：判据读 Windows 上跑出的 parity 报告，不再要求 WSL2（本机无发行版不再是阻塞项）；`A-M9-05` 已转 auto-pass（Win32 文本/取图两条链路 + 真机回环）；
5. `A-M4-07`、`P0-DR-03`、`P0-FE-02` 三个 unknown 判据需要重新定义验收口径。

---

## 14. 基准升级到 0.1.3（2026-12-07，历史；0.1.4 见 §14.3 与 docs/16 §7.12）

**§13 是 0.1.1 基准下的最后快照；§10.2–10.6 的百分比、剩余量和人日估算更早，均已失效，不要再用它们判断完成度。**

### 14.1 基准与证据链（已闭合）

需求方确认上游发布 v0.1.3 后，按 `docs/16` §6.3 执行了正式升级：

- 基准：`E:\Agent\FreeHand` 从 0.1.1 换成 0.1.3；旧快照归档在 `E:\Agent\upstream\FreeHand-0.1.1`，原样上游副本在 `E:\Agent\upstream-v0.1.3\FreeHand-0.1.3`。`UPSTREAM.lock` 现为 **0.1.3 / 45 文件 / 20,558 行 / tree `2bb5b71bdec8dec6`**（captured 2026-12-07；lock 由工具生成，不得手改）。
- 差异：**新增 5 / 删除 1 / 修改 21**；其中 7 个模型可见文件（`cli.py`、`agent.py`、`compaction.py`、`providers.py`、`server.py`、`session.py`、`ui.py`）会让原验收口径失效。新增 `copilot_bridge.py`、`html_preview.py`、`limits.py`、`modelmetadata.py`、`runtime/copilot.py`；原始 0.1.3 删除 `runtime/wincompat.py`，本地补丁已恢复，详见 `docs/13-upstream-patches.md` §5。
- 已同步：12 份夹具 / 62,968 字节（`version.json=0.1.3`、`long_context_above=272000`、`DEFAULT_CONFIG` 34 键 / `_doc` 32 条）、24 个前端文件与 `MANIFEST.json`、版本常量、`service_tier` 与 `auth`/`max_turns` 文案、`acceptance.py` 的 `_doc` 判据（31→32）。
- `selfcheck` 的 `source-ref` 漂移：2026-12-08 实跑 **1,644 处中 229 处**符号超出 ±80 行（0.1.1 时 139 处、2026-12-07 为 223 处；该数字随文档编辑变动）；本套文档的 `file.py:line` 多数已不指向同一符号，阅读时请以函数名而非行号为准。本次口径同步**不修行号锚点**，受影响处的行号一律按函数名理解。

### 14.2 Rust 侧同步状态（2026-12-08，以已提交事实为准）

**已实现并提交**（`2ed0a07`…`1f69a14`，当前 HEAD `b5d3f65`）：

| 模块 | 内容 | 提交 / 证据 |
|---|---|---|
| core | `modelmetadata`（bundled snapshot + 生成期望） | `2ed0a07`；`crates/freehand-core` |
| providers P0 | UA（`freehand/<VERSION>`）、`service_tier`、tool content、images、effort、materialize；A 类补丁（`x-opencode-session`、`opencode-go` 预设与 `/inference/go/openai/v1` 基址）保留 | `2357f8b`；`providers/src/transport.rs`、`send.rs` |
| agent P0 | per-run `max_turns`、transcript-edit 拒绝分级、image rejection 恢复 | `dd363d8` |
| session | 0.1.3 存储语义、presets、派生 model/service helpers | `9d76aa2` |
| workbench | `limits`、`model-metadata`、`limits-install`；action 表 **19 GET / 18 POST** | `81dafe3`；`workbench/mod.rs`、`get.rs`、`post.rs`、`limits.rs`、`metadata.rs` |
| server | 路由、state/settings/models、文件预览、MCP guard、HTML 预览 | `1f69a14`；`server/src/html_preview.rs` |
| TUI | 模型自带 effort 档位与切换时收敛 | `e7edcbd` |
| CLI | **0.1.3 参数与语义仍在未提交工作区（impl-cli 进行中），不记为完成** | `git status`：`crates/freehand-cli/src/*` 17 改 + `copilot.rs`/`service.rs`/`usercommands.rs` 3 新增 |

**仍未完成**（不能称为 0.1.3 等价）：

1. **CLI**：0.1.3 参数面/语义已提交（`a47cfc1`），仍有 `four_entry_smoke`/`web_command` 的环境受限失败（桌面窗口、后台 daemon 生命周期）。
2. **Copilot 已接线（`18a7258`/`a38f29a`/`5438b56`/`b8b9cef`）**：core 传输层、`Provider::Copilot`、agent 发送/取消/凭据、CLI/Server/Session 用户面均已完成；本机无 Copilot SDK/凭据，真实登录未验证（用同协议 fake adapter 端到端验证）。
3. **Google gcloud 登录（Vertex）** 仍只有预设表；`auth.rs` 对 Vertex 登录降级为提示安装 `google-auth`。Bedrock/Azure 同属只有预设、无 provider/auth 逻辑。
4. **parity 台架已全绿**：124 条（cli 39 / http 40 / session 5 / fuzz 40），2026-12-08 20:00 实跑 **124/124 pass，0 fail / 0 drift**；`cli-check`（真实联网）与 `cli-headless-bash`（沙箱阻断 Git Bash）已退役并记录理由。
5. **0.1.3 安装包已产出**：`dist/installer/FreeHand_0.1.3_x64-setup.exe`（10,514,873 B，SHA256 `e930485d…f7071d`，zlib、per-user 免 UAC）；静默安装后 `freehand.exe --version = freehand 0.1.3`；静默卸载仅残留 `uninstall.exe`（沙箱删除限制，需完全权限复测）。版本号全链路同步 0.1.3。
6. **共有语义零回归（`A-M9-06`）已改 Windows 原生口径**（2026-12-09）：证据是 Windows 上跑出的 parity 全量报告，不再需要 WSL2 发行版；其余手工验收项（窗口/指针/真实终端）仍是 `docs/11` 的 47 条 manual + 3 条 unknown。**2026-12-22 更新**：0.1.6 parity 报告 124/124（0 fail / 0 drift），`A-M9-06` 已 auto-pass（acceptance 119/0/0/0）。
7. **文档行号锚点**：1,641 处 `source-ref` 中 223 处漂移，自动重锚定未实现（本次任务只改口径段落，不改行号）。

### 14.3 验证纪律与当前实跑（2026-12-09）

- **环境（2026-12-09，已自包含）**：这台机器的 `E:\Agent` 整棵树带 `Low Mandatory Level`，产物/工具链以 Low IL 运行会写不了 `%TEMP%`、建不了 MSYS 命名对象（详见 `docs/16` §7.7 与台账 189）。现在 `. .\env.ps1` 一条命令设好：Rust 与 Python/NSIS 用 `%LOCALAPPDATA%` 下的 **Medium 副本**、产物放 `CARGO_TARGET_DIR=%LOCALAPPDATA%\fh-target`、`TMP` 用双向可写的 `E:\Agent\.tmp-build`；`build.ps1`/`build-desktop.ps1`/`package-exe.ps1` 自动引用 `env.ps1`，**新开 shell 裸用即可**编译/测试/打包。
- **构建**：release 可构建（`freehand.exe --version = freehand 0.1.3`）；**全量 `cargo test --workspace --exclude freehand-desktop`（2026-12-09，默认并行）已实跑全绿：104 个 target / 1567 passed / 0 failed / 5 ignored**。此前"51 条沙箱环境失败"与后来 6 组子进程失败均已定位为 Low IL 环境问题（非回归），见 §7.7/台账 189。
- **验收**：`python tools/acceptance.py --strict`（2026-12-09 实跑）**70 auto-pass / 0 auto-fail / 46 manual / 3 unknown（合计 119 条）**，`strict: PASS`；`A-M9-06` 已按 Windows 原生口径转 `auto-pass`（读取 parity 报告）。`auto-pass` 只是脚本可机械判定的部分成立，**不等于**全部手工项通过。
- **parity**：**124/124 pass，0 fail / 0 drift**（2026-12-09 用当前代码复跑，报告 `parity/reports/parity-0.1.3-2026-12-09.json`）。过程中重录 2 条依赖 bash 可用性的基线，并修掉 journal `transcript_edit` 缺 `viewed` 的真实缺口（台账 187）。
- **安装包**：`dist/installer/FreeHand_0.1.3_x64-setup.exe` 已用当前代码重出（10.69 MB，SHA256 `1cf7cadfc0ba710b2578a114efdfdc04d91015ad21895996c7d05f4a6eccb514`，per-user 免 UAC）。
- **结论（2026-12-09）**：Rust 核心、Copilot 用户面、Vertex/Bedrock/Azure/Foundry 的登录与 provider/auth、页面连接面板（0.1.3 结构）、"运行命令弹命令框"缺陷均已收口；**全量测试、parity、验收、安装包四项在 Windows 上同时成立**。仍需人工：安装/卸载与桌面窗口/指针类手工验收（`docs/11` 的 46 条 manual + 3 条 unknown）。parity 的"全绿"只覆盖登记输入（见 docs/17 的限度），**不是**"0.1.3 全量等价已证明"。
- 下一步（按顺序）：① 在安装版上执行 `docs/12` 的桌面窗口/指针/安装-卸载手工项并回填状态；② 如交付要求，补代码签名（`P0-PK-02/03` 需要私钥）；③ 上游若发新版，按 `docs/16` §6.3 升级纪律逐条复核（含 `docs/18` 的实现差异表）。

- **2026-12-18 复评 R2 收尾修复**：修 6 条低优先级发现（`web --stop` 探测重试、桌面更新 HTTP 416 伪成功重下、Markdown 控制字符与门禁、`docs/26` 一致性、`ask` 提示转义、未跟踪日志清理）并修掉 `gate_hook` 启动器测试的目录竞态；台账 265、`docs/18` L-85。

### 14.4 逐文件逐行差距审查（2026-12-09，五域）

- **产出**：`docs/audit/{A-runtime,B-server,C-session,D-workbench,E-ui-cli}.md` 五份报告，逐文件给出“上游文件 → Rust 对应 → 结论”，每条缺陷带上游/Rust 代码摘录、用户影响、证据与修复建议。台账 193。
- **去重后 1 P0 / 5 P1 / 10 P2**。P0：网页/桌面 `POST /api/sessions` 的 `Hub::create` 漏写 `prompt.md`，`Agent::start` 回落到一句兜底提示（`hub.rs:365-440`、`agent.rs:1115`）。P1：worktree 新建 501（`gitflow.new_worktree` 缺失）、hooks 整块缺失、steer/WebSocket 未接线、TUI 无 `@file` 补全、`/theme` 空转且无 OSC 11。
- **口径修正**：2026-12-05 需求覆盖审计点名的 compaction/progress/OAuth/fork 在本轮已确认接线；`FREEHAND_LOCK` 按台账 41/182 属**已裁决不实现**，不是缺口。
- **纪律**：本轮报告只写“用户按正常路径会不会露馅”的结论，不以“模块存在/测试绿”代替接线证据。修复按 P0 → P1 → P2，每组修完复跑 `cargo test`、`selfcheck --strict`、parity。

- **修复结果（2026-12-09）**：P0（网页会话漏写 `prompt.md`）已修，`prompt.md` 的三段文本收敛到
  `freehand-core::prompt`，CLI/Server 共用；worktree 新建会话已实现（`flow::new_worktree`，重名 409）；
  hooks 已实现并接线（`freehand-agent/src/hooks.rs`，pre/post bash + post_turn + session start）；
  新发现的 `!command` 共享失效已修（`Agent::add_user_context`）。仍剩 3 个 P1：WebSocket/steer 接线、
  TUI `@file` 补全、`/theme` 与 OSC 11。回归：`freehand-agent` 202、`freehand-server` 279、
  `freehand-workbench` 175、`freehand-cli` 246 全绿；`selfcheck --strict` 无问题。

- **TUI 输入/主题补齐（2026-12-09，借鉴参考仓库但以上游为准）**：`@file` 补全、消息内图片路径附件按
  `inputs.py` 移植；`style.py` 的调色板/OSC 11 亮度判定/`detect` 优先级移植到 `theme.rs`。方法差异登记
  `docs/18` L-22/L-23；**颜色层仍未实现**，`/theme` 只保证选值与持久化，见台账 194。

- **2026-12-14 首评缺陷修复与三项收口**：按独立源码测评（`E:\Agent\FreeHand-rs-源码级测评-2026-12-14.md`）修完
  P0/P1/P2，并补上三项原先"改法明确但未做"的收口：`open-folder` 走 `ShellExecuteW`（Windows 不再调 `xdg-open`、
  也不经 `cmd /c start`）、`web.json` 在 Windows 上复用 `auth::restrict` 收紧 ACL、模型发现请求加地址闸门
  （拒绝 link-local/元数据地址，回环与私网放行，不跟随重定向）。证据链补上模型调用层的机器差分：
  `tools/parity_modelcalls.py` + `freehand-providers/examples/parity_stream.rs` 对同一份 SSE 字节比较上游
  `iter_sse`/`read_stream`/`Chat.read_stream`，实跑 **37/38 一致 + 1 条登记差异（BOM）+ 0 未解释**；台架当天抓到
  并修掉"流失败丢 code""流失败渲染成 `HTTP 200: …`"两个真实缺陷。台账 218/219，方法差异 `docs/18` L-34..L-39。
  门禁：`fmt` / `clippy -D warnings` / `selfcheck --strict` / `acceptance --strict` 全绿；全量测试 1,749 项 =
  1,691 passed / 51 failed（全部为本机 MSYS bash 不可用的环境失败）/ 7 ignored。

- **2026-12-14（第二批：L3 契约与错误模型）**：按《无上游约束实现改进评审》§10.5 落地第一批——`ModelError` tagged enum、`Layer`/`RetryPolicy`、`classify_recovery` 纯函数、`tools/contract_extract.py` 与 `docs/archive/contract.draft.md`。测试数与基线一致（1,749 项）。
- **2026-12-14（第三批：#9 单遍装配）**：Responses 流式回复从三次解析收敛为一次（`Assembler`），并让终止事件之后的帧不再转发（与上游 `read_stream` 一致）。
- **2026-12-14（第四批：#31 写盘收口）**：新增 `freehand_core::fsutil::{write_atomic, write_atomic_unique}`，transcript / session / settings / web.json / auth.json 的写盘统一走它（fsync 后再 rename）；更正「8 处都无 fsync」的说法——其中三处原本就有。
- **2026-12-14（第五批：批量改完再编译）**：`jsonpy` 去重（CPython 夹具校验）、SQLite 开 WAL + `user_version`、钉 `rust-toolchain.toml` 与 `deny.toml`、清理零使用依赖。测试 1,760 项。
- **2026-12-14（第七批：五路并行）**：Usage 强类型、CONNECT 隧道分块读、`controller_async` + SSE `Arc`、CLI 配置委托 session、快照暂存与 `SafePath`。差异 L-41..L-45，测试 1,760 项。
- **2026-12-14（第八批：并行第二轮）**：Meta 键类型化、路由错误 `Result` 推广、锁管理器 core 半边、测试重复复核。测试 1,767 项（agent 223）。
- **2026-12-14（第九批：结构收敛）**：分层倒置（session 不再依赖 agent）、`TurnCtx` 拆分、server 阻塞收口与路由树、锁管理器落地到调用方、事件名枚举、测试 helper 抽层、文档归档 2 个逐行转录件。测试 1,770 项。
- **2026-12-14（第十批：锁 API 与上游体检）**：`try_acquire_ordered`、cli 事件分派收尾、server 再收 9 处阻塞、worker 异常诊断、`UPSTREAM.lock` 重钉与锚点漂移清单。测试 1,772 项。
- **2026-12-15（第十一批：拍板后实施）**：用户拍板 #8 保留特性/收紧边界、#22 换 portable-pty、#29 迁 crossterm+arboard、#33 保持整文件重写先量再优化；四路并行落地（PTY unsafe 29→0、剪贴板 unsafe 7→0、`core::jsonnum` + 数字矩阵、transcript 无变化不写）。测试 1,790 项。
- **2026-12-15（第十二批：拍板后的收口）**：PTY 补回 Unix 进程组 kill（`killpg`，对齐 `terminals.py:99-108`）与 Windows Job Object（`KILL_ON_JOB_CLOSE`，实测孤儿孙进程被清）；TUI 输入层解耦（`tui/src/terminal_input.rs` 纯 Parser、`cli/src/tui/platform.rs` 平台层，`cli/src/tui.rs` unsafe 17→0、平台模块逐块 SAFETY）；文档全面归档 03-interfaces-* 与 06-impl-* 共 13 个文件（顶层 docs 21,823→9,647 行；`tools/acceptance.py` 一处路径改指 archive）。测试 1,795 项。
- **2026-12-15（第十三批：修所有）**：撤销 BOM 剥离对齐上游（parity **45/45**、0 登记差异、0 未解释）；确认 51 条失败根因为 Low IL 下 Git Bash 不可用，改为 Medium 完整性 + `GIT_CEILING_DIRECTORIES` 复跑：全量 **1,795 = 1,788 通过 / 0 失败 / 7 ignored**；修掉两个 flake 根因：`/api/models` efforts 的 O(n²)（5,261 模型目录 >60 s → 0.55 s，`docs/18` L-61）与带图 steer 提升为下一轮时历史丢 `images`/`pictures`（对齐 `control.py:612-616`，L-62）；测试时序修复 L-63，`upstream_server` 连跑 5/5。详见 `docs/16` §7.29。
- **2026-12-15（第十四批：重构思路总整理）**：新增 `docs/24-refactoring-rationale.md`（两天批次轨迹 + 按主题的纵向线索 + 改动五分类 + 协作规则 + 教训 + 可复现门禁配方 + 未决项）；README 文档地图/状态表、`docs/16` §7.30、`docs/23`/`docs/18` 顶部指针、`docs/07` 234 与复评报告 §24 同步。不触碰代码/测试，测试数仍 1,795（1,788 通过 / 0 失败 / 7 ignored）。
- **2026-12-15（第十五批：安装包必须管理员运行）**：需求方要求安装包有管理员权限，`installer.nsi` 改为全机器安装（`RequestExecutionLevel admin` + `%ProgramFiles%\FreeHand` + HKLM 64 位卸载项 + 所有用户快捷方式 + `SetShellVarContext all`），并保留升级兼容（旧的每用户安装先静默卸载；`tauri.conf.json` 的 `installMode` 同步 `perMachine`）；产出 `dist/installer/FreeHand_0.1.5.15_x64-setup.exe`（11.51 MB，SHA256 `9092bb30…0029d13`）。真实提权安装/卸载待人工 UAC 验收。
- **2026-12-15（第十六批：修复“装后启动失败 os error 5”）**：定位到 `%LOCALAPPDATA%\FreeHand\.freehand-home` 被异账户/沙箱身份写坏 ACL，旧安装的 0.1.5.15 打开 `web.log` 被拒 → 隔离坏 home（改名保留为 `.freehand-home.broken-acl-20261215`）；`cli/src/web.rs` 新增日志回退 `web.log`→`web-fallback.log`→`Stdio::null`（`docs/18` L-64，新增 1 测，测试总数 1,795→1,796）；安装器补清旧每用户安装残留；重出 `dist/installer/FreeHand_0.1.5.16_x64-setup.exe`（12,071,576 B，SHA256 `7c5c888b…06a291b`，仍为 requireAdministrator）。
- **2026-12-15（第十七批：修复 WebView2 “无法创建数据目录”）**：根因 `auth::restrict(home, true)` 的目录 ACL 没有 `(OI)(CI)`，提权启动的壳创建的子项（`.webview-data`、`shell.log`）拿到只有 Administrators/SYSTEM 的默认 DACL，WebView2 无法写 `EBWebView`。修复：目录 ACL 授予 `user/SYSTEM/Administrators:(OI)(CI)F`（`docs/18` L-65，新增 1 测，总测试 **1,797**）；安装器不再在完成页自动拉起应用（避免管理员身份跑 WebView2）；现场重建本机 `.freehand-home` 并实测 0.1.5.15 桌面端创建 `EBWebView` 成功；重出 `dist/installer/FreeHand_0.1.5.17_x64-setup.exe`（12,071,949 B，SHA256 `e9c2be8b…4e8fd57`，仍为 requireAdministrator）。

- **2026-12-16（第十八批：Web UI 运行态分段 + 中文贯彻，登记为对上游的有意偏离）**：用户截图反馈 FreeHand-rs 自带 Web UI“完成后分段、运行中不分段；设置简体中文没贯彻到运行态”。查清二者均来自上游 0.1.5 的 `web/app.js`、`i18n.js`（与 `vendor/freehand-0.1.5` 逐字节相同）：运行中 `foldRun(live=true)` 只把工具组放入 `.turn.live`，模型的过程文字留在块外上方；`liveLabel()` 用模型写的 `args.description` 作块头；`running · Ns` 硬编码且 `.step` 被 i18n 排除。按需求方“按建议修”：运行中改走与完成后相同的 `inside` 顺序（过程文字与步骤按序进体，结尾流式/答案留在体外上方；live 体贴底滚动）；运行中块头固定为本地化的 `Working`/`Stopping…`（“工作中/正在停止…”）；`i18n.js` 补时长组合、`running`、`stopped`、`killed after …`、`exit N · …`、`you ran this…` pattern，并只把 `.status` 纳入扫描（模型标题/描述仍原文）。因与上游行为不同：补丁 `patches/web-ui.patch`、登记 `patches/web-ui.json`；A-M6-09 改为“上游原文 + 补丁 == 本目录”，selfcheck 报未登记漂移，MANIFEST 重算；`docs/18` L-68（含上游升级复核点）、`docs/16` §7.33、`docs/11`/`docs/17` 同步；台账第 241 条。真实 Edge CDP 冒烟（脚本化 provider）验证运行中/完成后 DOM 顺序、中英文与历史回放状态；`selfcheck --strict` 通过、A-M6-06/A-M6-09 auto-pass、目标 `cargo test` 通过。


### 14.5 当前状态指针（2026-12-24）

- §14.1–§14.4 是 2026-12-07～12-09 的基准升级历史快照（当时基准 0.1.3、测试 1,567 等），不再代表当前状态。
- 当前状态以 [README.md](../README.md)（静态测试 1,946、桌面 34/34、验收 119 auto-pass 等）、[docs/16](16-upstream-tracking.md) §7.39 与 [docs/30](30-iteration-2026-12-24.md) §九为准。

### 14.7 2026-12-25 审查 F1–F5 并行修复与测试/文档同步（台账 327）

- **范围**：按 `docs/audit` 合并报告（`.chief-reports/00-merged-review-and-iteration-plan.md`）的 I1/I2 清单，由 5 个子代理并行修复并各自跑定向回归：F1 `imagefiles.rs::looks_complete` 截断/畸形 GIF、JPEG 用 `checked_add` + `get` 有界切片，消除确定性 panic；F2 `routes_files.rs::g_image_at`（G16/G17）复用 `read_capped(path, IMAGE_FILE_MAX)`，20 MB 上限、超限 413、Unreadable 404；F3 `runner.rs` 事件日志从 `workdir/.runner/events.ndjson` 移至 `<state>/log/runner/<short>/<assignment>.ndjson`（`config::runner_events_path` 编码路径段，workdir 不再被读写）；F4 `attachments.rs::prepare` 先 `into_dimensions()` 预检 40 MP，再以显式 `image::Limits`（单边 40,000,000、`max_alloc` 512 MiB，与 `image` 0.25 默认一致）解码；F5 `hub.rs` 控制器注册表改 `Option<Arc<Controller>>` tombstone + `folder_gate` RwLock，`install_loaded` 锁内复核再插入，删除移动失败也释放 tombstone/逐出 closed 控制器，Windows 短暂共享拒绝有限重试；`hub_remove_tests.rs` 独立测试模块，`hub.rs` 893 行保持 <1,000。
- **证据与测试**：新增 17 项回归（`freehand-core` +3：imagefiles 1、attachments 2；`freehand-server` +10：routes_files 1、file_routes 3、hub_remove_tests 4、session_actions 2），静态 `#[test]` **2,047**（freehand-gates 自身另 10）；`freehand-core`/`freehand-server` 定向实跑 **618 passed / 0 failed / 0 ignored（47 个结果集）**；全量 `cargo test --workspace --no-fail-fast` **2,074 passed / 1 failed / 0 ignored（143 个结果集）**，唯一失败为既有桌面冒烟环境限制（`entry_desktop_window_opens_and_the_backend_outlives_it`，`0x80000003`）；`fmt --all --check`、`clippy -D warnings` 与静态/验收/parity guard 三件套通过。差异 `docs/18` L-122（F2 有意加固：上游无上限、Rust 20 MB/413）；台账 `docs/07` 327、`docs/16` §7.41、`docs/25`、`README.md`、`docs/README.md` 同步。
- **遗留（未在本轮修）**：无 GUI 自动化会话下桌面冒烟仍失败（修复跳过/能力探测属 I2-1 后续）；发布产物/台账哈希漂移、parity 台架不可复跑、94 条 existence 验收与覆盖率工件属 I0/I3 后续；本轮不提交、不推送、不动已发布 `v0.1.6.15` 资产。

### 14.8 2026-12-30 上游 0.2.1 同步（源码/元数据收尾；台账 346）

- `vendor/freehand-0.2.1` 入库、`UPSTREAM.lock` 重钉 0.2.1 / 62 文件 / 29,195 行 / tree `39d18259…`；`VERSION`/`PRODUCT_VERSION`/`APP_VERSION` 与 workspace/desktop 版本升到 0.2.1；`tests/fixtures/version.json` 与 `docs/27` 按 0.2.1 更新。
- 本文件 §12 表格中的分 crate 测试数已同步为当前树内实测（agent 301、cli 330、session 116、control 35、extras 52、tui 264、server 387、workbench 279）。
- 门禁：静态/验收/parity guard 与 fmt 通过；parity 0.2.1 重录 124/124（0 fail / 0 drift，`parity-0.2.1-2026-12-30.json`），验收 90 auto-pass（static 19 / runtime 71）/ 29 manual / 0 existence（29 条均为需交互式 GUI/安装器/真实 Electron 环境，且有可执行检查脚本；`A-M9-06` auto-pass）；详见 `docs/16` §7.51、`docs/18` L-129/L-130/L-131、台账 347/351。

### 14.9 2026-12-30 上游 0.2.2 同步与发布（台账 352–355）

- `vendor/freehand-0.2.2` 入库（357 个文件），`UPSTREAM.lock` 重钉 **0.2.2 / 62 文件 / 29,785 行 / tree `1f4a9ef5…`**；`docs/27` 符号表按 0.2.2 重生成（268 节）；`VERSION`/`PRODUCT_VERSION`/`APP_VERSION`、workspace Cargo、`desktop/package.json` 与 `tests/fixtures/version.json` 均为 0.2.2。
- 验收：**90 auto-pass（static 19 / runtime 71）/ 29 manual / 0 existence / 0 auto-fail**，`A-M9-06` auto-pass；parity 0.2.2 重录 124/124（0 fail / 0 drift），`parity/guard/manifest.json` 217 文件；全量 2,426 passed / 0 failed / 0 ignored（150 结果集），前端 25/25、桌面 59/59。
- 差异登记 `docs/18` L-133/L-134/L-135（含配置 schema `bash_timeout_s` 1..86400 说明）；台账 `docs/07` 352–355、`docs/16` §7.52。

### 14.10 2026-12-30 发布 v0.2.2

- 标签 `v0.2.2` → `aab8bba`（文档提交 `9fefd3e`）；GitHub Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2。
- 资产：`FreeHand_0.2.2_x64-setup.exe` 157,951,867 B SHA256 `f09b3837a0976220e27418cfac46e655d355d717217a965c49eab82520068978`；`freehand-rs-src-0.2.2.zip` 16,377,119 B SHA256 `e59b47edfb310ab0f94d4906ecf3cff86ce7f195b682033dfaf11882fc4825f3`；`update-manifest.json` 192 B SHA256 `14aecd54…e8b3`；`update-manifest.json.sig` 128 B SHA256 `38d62b72…2f36`（ed25519 验签通过，远端 4 资产 size/digest 一致）。
- 风险接受：安装包/运行时未做 Authenticode（无证书），首次运行有 SmartScreen 提示，需核对 SHA256；后续发布按 `docs/25` §9 的发布闸门执行（不得无记录跳过测试/构建）。

### 14.11 2026-12-31 第七轮源码审查全量修复与 v0.2.2.1 发布（台账 356–358）

- 按 `.chief-reports/r7-20261231/00-source-review-and-iteration-plan.md` 完成 R7-01～R7-20 的可落地修复：会话锁、私有原子写、providers 运行时 P2、启动/长会话优化、transcript 单实现、failover 异步事务、安全边缘；门禁/证据链/发布/CI/perf/桌面 mock 与文档台账同步（详见 `docs/07` 356–357、`docs/16` §7.53、`docs/18` L-136～L-138）。
- 验收：本机实测 101 auto-pass / 18 manual / 0 auto-fail / 0 existence / 0 unknown（119；无交互式桌面时桌面 7 条按跳过记 manual，约 94/25）；静态门禁、验收门禁、parity guard（recorded 219/45、heldout 1/13）通过；静态 `#[test]` 2,402（不含 gates）/2,425（含 gates，gates 23）；全量 `cargo test --workspace --no-fail-fast` 2,445 passed / 0 failed / 0 ignored（151 结果集）；前端 25/25、桌面 59/59、发布流 15/15、perf 自测 9/9。
- 发布：v0.2.2.1（标签 `v0.2.2.1` → `d6d542c`，Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.1）：安装包 158,007,888 B（SHA256 `80a23e0b78a2e9098f5b1e88d73c55d2b1e0365f2cf407d063a0c26940e1cf6c`）、源码包 16,431,842 B（SHA256 `fd10cf44797999b0cf458d80ee0a3327d7a3dfac7dfe4523c7320943a9b5f1c6`）、`update-manifest.json` 196 B（SHA256 `65b7a292368beebfa4f668ea03e186fbe80c350e1bc73a891b60e01bcc5ae565`） 与 `.sig` 128 B（SHA256 `180e507966a2313b587e28b669adb2f07a78be2a8a6b7efd38bba3ce1db17105`） 已 ed25519 签名上传校验；安装包仍无 Authenticode（风险接受）。
