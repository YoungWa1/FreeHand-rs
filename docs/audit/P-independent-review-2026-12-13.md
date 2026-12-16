# P · 独立源码级审查报告（2026-12-13）

> 审查对象：`E:\Agent\freehand-rs`（工作树快照，无 `.git`）
> 审查方式：**不采信文档结论**，逐项实跑 + 读源码 + 自写探针
> 工具链：cargo/rustc 1.97.1、clippy 0.1.97、rustfmt 1.9.0、Python 3.12
> 结论一句话：**这是一份工程质量明显高于平均水平的移植，但当前快照不是"绿"的**——有 1 个可实证的崩溃缺陷、1 条陈旧测试、以及一套已经漂移的文档/门禁。

---

## 0. 摘要（给决策者的 8 条）

| # | 判断 | 证据强度 |
|---|---|---|
| 1 | 架构分层清晰（9 crate，依赖单向），注释带上游 `file:line`，可读性罕见地好 | 强（读码） |
| 2 | **`tokens::image_size` 对截断的 GIF 头会 panic**：6 字节的 `GIF89a` 即触发，已用临时测试实证 | 强（实证，见 §4.1） |
| 3 | **测试与实现已漂移**：`copilot_signin` 期望"直接返回设备码"，实现已改为"先返回 consent 对象"，该用例当前必失败 | 强（可复现） |
| 4 | **项目自带的两道门禁当前是红的**：`selfcheck --strict` 4 problems；`acceptance --strict` 1 auto-fail（文档测试数过期） | 强（实跑） |
| 5 | **上游基线不在本机**：`E:\Agent\FreeHand` 不存在，`UPSTREAM.lock` 无法校验，`parity.py` 直接异常；"124/124 parity" 只能引用历史报告，不能复跑 | 强（实跑） |
| 6 | 全量测试实跑 **1,724 项 / 114 个二进制 / 1,720 通过**；4 个失败中 3 个是用正斜杠 `CARGO_TARGET_DIR` 造成的构建假象，修正后仅剩第 3 条那 1 个真实失败 | 强（两次实跑对照） |
| 7 | 静态检查未纳入工程链：`cargo clippy` 因 `never_loop`（deny-by-default）**编译失败**，另有 103 条告警；`cargo fmt --check` 有 **3,690 处**差异；仓库无 `.git`、无 CI、无 rustfmt/clippy 配置 | 强（实跑） |
| 8 | 安全设计是全项目最扎实的部分：loopback 绑定、Host/Origin/Content-Type/Bearer 四重校验、常量时间比较、ticket 作用域、路径 canonicalize + 白名单、CSP、ConPTY 作业对象 | 强（读码） |

**总评分：7.2 / 10**（维度分见 §9）。扣分几乎全部在"工程化与可复核性"，不在"实现水平"。

---

## 1. 审查范围与方法

### 1.1 规模（实测）

| 指标 | 数值 |
|---|---|
| Rust 源文件 | 224 个（不含 `target/`） |
| 产品代码 | 86,954 行（`crates/*/src`） |
| 测试代码 | 54,745 行（`crates/*/tests`），另有大量 `#[cfg(test)]` 内嵌测试 |
| 桌面壳 | 1,918 行（`desktop/src-tauri/src`） |
| 文档 | 59 个 markdown / 25,469 行 |
| 工具脚本 | 3,360 行 Python（`tools/`） |
| Cargo.lock | 537 个包（workspace），58 条重复版本条目；桌面端另有独立 lock（444 包） |
| release 二进制 | `freehand.exe` 23,841,280 B |

### 1.2 做了什么

1. `cargo check --workspace --exclude freehand-desktop --release`（38.3 s，通过，25 条告警）
2. `cargo clippy --workspace --exclude freehand-desktop --release --all-targets`（1 个 deny 级 error，103 条 warning）
3. `cargo fmt --all --check`（3,690 处 diff）
4. `cargo test --workspace --exclude freehand-desktop --release --no-fail-fast`（114 个测试二进制）
5. `python tools/selfcheck.py --strict`、`python tools/acceptance.py --strict`、`python tools/parity.py --list`
6. 三个自写探针（**已删除，未留在仓库**）：
   - 6 字节 GIF 头 → `image_size` panic（已复现，见 §4.1）
   - 20 万组随机 JSON → `convert::{to_anthropic,to_responses,responses_to_chat,chat_to_responses,convert}` 全部无 panic
   - 10 万组随机 JSON + 越界 `Plan` → `compaction::{estimate,prepare,plan,plan_forced,serialize,prompt,apply}`、`tools::invalid_arguments`、`truncate_middle` 全部无 panic
7. 手工复现 Copilot 桥接协议（`python -u -m freehand.copilot_bridge`），确认桥接层本身正常
8. 通读：`turn.rs`、`agent.rs`、`bash.rs`、`transcript.rs`、`convert.rs`、`auth.rs`、`hub.rs`、`routes_settings.rs`、`routes_files.rs`、`pty.rs`、`tokens.rs`、`compaction.rs`、`lock.rs`、`export.rs`、`store.rs`、桌面 `main.rs`

### 1.3 没做到（如实说明）

- 无法与上游逐行 diff：**上游源码不在本机**（`E:\Agent` 下只有本仓库），`selfcheck` 自己就打印
  `[source-ref] upstream checkout not found; line references unchecked`。
- 未做 GUI/安装包手工验收（`dist/installer` 的 NSIS 安装、托盘、拖拽等）。
- 未做真实 API 端到端（无密钥，且不应消耗额度）。
- 未审 `dist/` 里的二进制产物内容。

---

## 2. 架构评估

### 2.1 分层（与文档一致的部分）

```
core（纯函数：config/pricing/tools/prompt/tokens/text/jsonpy/py/lock）
  ↑
providers（SSE、四类 provider、格式转换、ws、calltrace、retry）
  ↑
agent（run_turn 状态机、bash、transcript、compaction、hooks、journal）
  ↑
session（会话目录、设置合并、附件）
  ↑
cli / tui / server / workbench        desktop(Tauri) → 只起 sidecar
```

- 依赖方向干净：`providers` 不依赖 `agent`；`tui`/`server`/`workbench` 互不依赖；`core` 无 IO（除 `lock.rs` 的 OS 锁）。
- `transcript` 用保序 `serde_json::Value` 而不是强类型，是**正确的取舍**：三种 provider 的原生格式差异太大，强类型会立刻在转换边界上撒谎。
- `ModelClient` 用 defaulted trait 方法吸收三家的 `digest/tool_result/note` 差异，使 `run_turn` 不需要 provider 枚举——这是全项目最漂亮的一处抽象。

### 2.2 与文档不一致的地方（文档漂移）

- `docs/00-overview.md` §4 写"界面层（cli/tui/server/workbench）互不依赖"，实际
  `crates/freehand-cli/Cargo.toml` 直接依赖 `freehand-server`、`freehand-tui`、`freehand-workbench`
  （`freehand web` 与交互模式要复用它们）。这不是错误设计——但文档应改成"tui/server/workbench 三者互不依赖，
  cli 是聚合入口"。
- 同一节写"runtime 是唯一有状态、有线程/任务并发的地方"，实际 `server/pty.rs`、`server/control.rs`、
  `workbench` 都有线程/子进程。同样属于表述漂移。

### 2.3 体量与"上帝模块"

| 文件 | 行数 | 评价 |
|---|---|---|
| `freehand-server/src/control.rs` | 5,063 | 设置、连接、认证、会话、终端、skills 混在一起；单文件已不可整体审阅 |
| `freehand-cli/src/live.rs` | 2,850 | 交互式 live 驱动 |
| `freehand-agent/src/turn.rs` | 2,763 | 状态机本体，尚可接受（上游就是一个大函数） |
| `freehand-server/src/http/routes_settings.rs` | 2,625 | 路由 + 业务 + 测试同文件 |
| `freehand-workbench/src/export.rs` | 2,512 | Markdown/HTML 渲染器 |

`control.rs` 是最值得拆的：按"settings / auth store / sessions / terminals / skills"切开后，
server 的路由层会薄很多，也更容易做单元测试。

---

## 3. 实测结果（可复现）

### 3.1 编译与静态检查

```
cargo check  : Finished in 38.34s，25 warnings（全为 unused import/variable/dead_code）
cargo clippy : error: this loop never actually loops  (agent.rs:568, clippy::never_loop, deny 默认)
               103 warnings：type_complexity 22、await_holding_lock 16（全在测试）、
               too_many_arguments 6、needless_range_loop / useless_vec / …
cargo fmt    : 3,690 处 Diff（未采用 rustfmt）
```

`agent.rs:568` 的 `loop { … return outcome; }` 是**有意保留上游 `run()` 契约**（注释已写明），
但 clippy 的 `never_loop` 默认 deny，导致 `cargo clippy` 直接失败。修法二选一：
删掉 `loop` 改成直线代码，或加 `#[allow(clippy::never_loop)] // 保留 agent.py run() 的循环契约`。
后者更符合"移植不改语义"的原则。

### 3.2 测试

```
114 个测试二进制，1,724 个用例，1,720 通过，4 失败
```

4 个失败逐个定性：

| 用例 | 定性 | 说明 |
|---|---|---|
| `copilot_signin::copilot_sign_in_publishes_…` | **真实失败（测试陈旧）** | 见 §4.2；单独跑、全量跑都失败 |
| `file_routes::file_info_reports_the_seven_keys…` | 构建假象 | 用 `CARGO_TARGET_DIR=/c/...`（正斜杠）编译，`CARGO_TARGET_TMPDIR` 被烤成 `C:/...\tmp`；换成反斜杠并 `touch` 重编后 **19/19 通过** |
| `search_routes::search_finds_titles_projects_…` | 同上 | 重编后 **15/15 通过** |
| `upstream_server::test_model_icons_are_public…` | 环境缺件 | `model-icons.json` 在本仓库**不存在**（是侧车构建产物），`/api/model-icons/*.svg` 只能 404；属打包/生成物缺失，不是代码缺陷 |

### 3.3 项目自带门禁（当前状态）

```
python tools/selfcheck.py --strict
  problems: 4
    [test-count] 10-master-plan claims 210 tests for freehand-agent, tree has 213
    [test-count] 10-master-plan claims **210** / **287** / **181**，均不匹配任何 crate 实测数
  notes:
    [source-ref] upstream checkout not found; line references unchecked
    [upstream] no baseline checkout; UPSTREAM.lock not checked

python tools/acceptance.py --strict
  汇总：auto-pass 67 · auto-fail 1 · manual 48 · unknown 3
  strict: FAIL（A-M0-03 文档测试数与树不符）

python tools/parity.py --list
  RuntimeError: no upstream interpreter found; set PARITY_UPSTREAM_PYTHON …
```

也就是说：`docs/README.md` 里"`selfcheck --strict` no problems / 全量 0 failed / parity 124/124"的表述，
**对当前工作树已不成立**。这些数字曾经是真的（有历史报告），但文档没有随代码/测试更新，而仓库又没有 CI 去拦。

---

## 4. 确认的缺陷

### 4.1 P1 · 截断 GIF 头触发 panic（已实证）

**代码**：`crates/freehand-core/src/tokens.rs:321-324`

```rust
if head.len() >= 24 && head.starts_with(b"\x89PNG\r\n\x1a\n") { … }        // 有长度检查
else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {      // 只保证 ≥6
    out.insert("w", json!(u16::from_le_bytes(head[6..8].try_into().unwrap())));   // len=6..7 越界
    out.insert("h", json!(u16::from_le_bytes(head[8..10].try_into().unwrap())));  // len=8..9 越界
}
```

**实证**（临时测试，已删）：

```
thread 'probe_gif_header' panicked at crates\freehand-core\src\tokens.rs:323:66:
range end index 8 out of range for slice of length 6
```

对 `GIF87a`/`GIF89a` 前缀逐一测长度 0..80，7/8/9 字节同样 panic。

**可达路径**：

- 用户附加/粘贴一个 6–9 字节的 `GIF89a…` 文件（或损坏的 GIF）。
- 模型编辑 `transcript.json` 加入一张这样的 `input_image`：`turn.rs:2002` 的 `adopt_edits` 调用
  `tokens::viewed_images` → `image_size` → panic。
- 后果：CLI 以 panic 退出（绕过 0/1/130 的退出码契约与清理）；server 侧该 turn 的 `spawn_blocking`
  线程 panic，会话可能停在 `running`。对"模型可编辑上下文"这一核心设计来说，这是必须堵的口子。

**建议补丁**（与相邻分支风格一致）：

```rust
} else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
    if head.len() >= 10 {
        out.insert("w", json!(u16::from_le_bytes(head[6..8].try_into().unwrap())));
        out.insert("h", json!(u16::from_le_bytes(head[8..10].try_into().unwrap())));
    }
}
```

并补一个 `#[test]`：`image_size("R0lGODlh")` 返回只含 `kb` 的对象。
（上游 Python 的同等逻辑无法核对：源码不在本机；无论上游怎么写，Rust 侧不应 panic。）

### 4.2 P1 · `copilot_signin` 测试与实现漂移（可复现）

**现象**：`POST /api/login {"service":"copilot"}` 返回 200，但 `signin.url` 是 `null`，用例断言
`"https://github.com/login/device"`。

**根因**：`routes_settings.rs:930` 在 `allow_plaintext != true` 时返回**同意对象**
（`url: null, code: null`），这是台账 197「Server 先返回 consent 对象」的既定行为；而
`crates/freehand-server/tests/copilot_signin.rs:291` 仍按旧行为只发 `{"service":"copilot"}` 并直接断言设备码。
测试没有跟随实现更新。

**修法**：测试先发一次不带 `allow_plaintext` 的请求、断言 consent，再发
`{"service":"copilot","allow_plaintext":true}`，然后断言设备码；或把第一个 POST 直接加上
`allow_plaintext: true`，另加一条 consent 的独立用例。这条不修，"全量 0 failed"就永远不成立。

### 4.3 P2 · 上游基线缺失，等价性无法复核

- `UPSTREAM.lock` 钉的是 46 文件 / 22,141 行 / tree `cee8090e…`，但本机没有 `E:\Agent\FreeHand`，
  也没有任何可用的上游解释器（`parity.py` 直接异常退出）。
- `selfcheck` 明确跳过 1,600+ 处 `file:line` 的符号校验——也就是说，**注释里大量"`agent.py:1671`"这类
  锚点当前无人校验**，只靠人工维护。
- 对一个"以等价为第一目标"的移植项目，这等于把最核心的证据链断在了本机之外。
  建议：把上游源码作为 git submodule / 压缩包放进仓库或 CI 缓存，并在 CI 里跑
  `selfcheck --strict` + `parity`。

### 4.4 P2 · 工程化基础设施缺失

| 项 | 现状 | 影响 |
|---|---|---|
| 版本控制 | **无 `.git`**（`git status` = not a repository） | 无法 diff/回滚/bisect；文档里的 "HEAD 468bd68" 无法验证 |
| CI | 无 `.github/`、无任何流水线 | §4.2 这类漂移不会被发现 |
| 格式化 | 无 `rustfmt.toml`，`cargo fmt --check` 3,690 处差异 | 任何一次 `cargo fmt` 都会产生巨型 diff |
| clippy | 无 `clippy.toml`，`never_loop` 使 clippy 失败 | 静态检查形同虚设 |
| release profile | 无 `[profile.release]` | 二进制 23.8 MB；加 `strip`/`lto`/`codegen-units=1` 通常可到 10 MB 以内 |
| 依赖 | 537 包，58 条重复版本（base64 0.22/0.23、digest 0.10/0.11、getrandom 0.2/0.3/0.4…） | 供应链面偏大，但多由 Tauri/reqwest/rustls 带入，可接受 |

### 4.5 P2 · 桌面端启动失败即 panic

`desktop/src-tauri/src/main.rs:150,154`：

```rust
let out = command.output().expect("run `freehand web --background`");
…
let value: Value = serde_json::from_str(&first).unwrap_or_else(|e| panic!(…));
```

sidecar 起不来（端口占用、安装残缺、杀软拦截）时，GUI 进程直接 panic：用户看到"点了没反应"，
没有任何对话框。上游 Electron 会显示错误。建议 `setup` 返回 `Result` 并用 `dialog` 显示可读错误。
另：`main.rs` 818 行 **0 个测试**（`drag.rs` 3 个、`menu.rs` 6 个），而桌面端才是最终交付物。

### 4.6 P3 · 测试环境敏感与静默跳过

- 测试夹具用 `env!("CARGO_TARGET_TMPDIR")`，对 `CARGO_TARGET_DIR` 的**拼写**（`/` vs `\`）敏感：
  用正斜杠编译会让 `file_info`/`search` 两个用例永久失败（已复现并排除）。建议在断言前统一
  `PathBuf` 规范化，或夹具直接用 `tempfile` 式路径。
- 测试运行依赖"二进制旁边有 `web/`"与 `model-icons.json`（`build.ps1` 会暂存，`cargo test` 裸跑不会），
  所以 `cargo test` 不是可靠入口；建议把资源路径改成 `CARGO_MANIFEST_DIR` 相对（`env!` 在测试构建里可用）。
- 25 处 `SKIP` 分支（缺 Python 时静默 return），4 个测试文件受影响；6 个 `#[ignore]`。
  这些在"全绿"统计里不可见，建议 CI 汇总里单独计数。

### 4.7 P3 · 其他观察

- `transcript.rs:135` 的 `last_good` 用 `std::fs::copy`，不是 tmp+rename；复制中途崩溃会留下截断的
  "最后良品"。主文件本身是原子写（`write_json` 的 tmp+rename），建议 last_good 也走同一路径。
- `write_json` 不做 `fsync`（与上游一致），掉电可能丢最后一次写；如需更强保证可加 `sync_all`
  （会偏离上游时序，需登记）。
- `py_str` 在 7 个文件里各有一份，且语义不同（`headless.rs` 的 Null → `"null"`，
  `control.rs` 的 → `"None"`）。这符合各自的上游语境，但同类函数三名并存，建议至少在命名上区分
  （`json_str` vs `python_str`）并加注释。
- `sha256_hex` 有 5 份实现；`random_hex8` 1 份。可下沉到 `freehand-core`。

---

## 5. 安全审查（强项 + 待加固）

### 5.1 已做对的（逐条给位置）

| 面 | 实现 | 位置 |
|---|---|---|
| 只监听回环 | `freehand web` 只 `bind 127.0.0.1`，桌面端再断言 URL 前缀 | `web.rs:89,154`、`main.rs:160` |
| Host 校验（防 DNS rebinding） | `Host` 必须是 `127.0.0.1:<port>` 或 `localhost:<port>` | `http/auth.rs:44-50` |
| Origin 校验（防 CSRF） | 存在 `Origin` 时必须等于自身 | `auth.rs:57-63` |
| Content-Type 门槛 | 变更请求必须是 `application/json` | `auth.rs:64-69` |
| 常量时间比较 | 手写 `constant_time_eq` | `auth.rs:104-111` |
| GET ticket 作用域 | ticket 绑定 path + TTL，且只对匹配 path 生效 | `hub.rs:187-227` |
| 文件读取白名单 | `canonicalize` 后必须落在 4 个根之一；扩展名不参与判断 | `routes_files.rs:102-170` |
| 图片嗅探 | 以魔数判断，不信扩展名 | `tokens.rs:243-258` |
| 页面 CSP | `default-src 'self'; frame-ancestors 'none'` | `static.rs:32-36` |
| HTML 预览隔离 | 独立 origin + `sandbox allow-scripts` + `default-src 'none'` | `routes_misc.rs:698`、`html_preview.rs:301` |
| 请求体上限 | `Content-Length` 与流式读取双重限制 | `http/body.rs:58-64` |
| 子进程环境过滤 | `shell_environment_policy` 过滤密钥类变量，之后再注入 `FREEHAND_SESSION` | `bash.rs` + `shellenv` |
| 进程树终止 | Windows `taskkill /F /T`；Unix `kill(-pgid)` | `bash.rs:237-270` |
| 终端（ConPTY） | 子进程放入 `KILL_ON_JOB_CLOSE` 作业对象，关终端即杀全树 | `pty.rs:785` |
| 模型输出清洗 | 去 CSI/OSC（含 OSC 52 剪贴板写）/C0，防终端注入 | `tui/log.rs:383,829-840` |
| 路径归一化 | 解析 `file:` URL、拒绝 `//`、`\`、NUL，再比对根 | `routes_files.rs:117-170` |

这部分整体是"按威胁模型逐条实现"的水平，明显强于常见本地 Web 工具。

### 5.2 待加固

1. **桌面端 CSP 为 `null`**（`tauri.conf.json` → `app.security.csp`）：页面本身由 server 发 CSP，
   但只要有一次导航到非 server 内容就失去保护。建议在 Tauri 配置里也写一份等价 CSP。
2. **token 在 URL query**（`/?token=…`）：会进入浏览器历史。页面响应**已经**带
   `Referrer-Policy: no-referrer`（`http/reply.rs:32`，逐响应设置），所以 Referer 泄漏这条已被堵住；
   剩余的暴露面是浏览器历史/进程列表，属上游同构的继承债。
3. **`html_preview` 的 `Access-Control-Allow-Origin: *`**：配合独立 origin + sandbox 尚可，但
   `allow-scripts` 与 `*` 同存时，建议再加 `Cross-Origin-Resource-Policy: same-origin` 收窄。
4. **无速率限制**：本地工具通常不需要，但 `/api/login` 会拉起 Python 子进程，建议加"已有 signin 未完成时
   直接返回"之外的冷却（当前有 `running` 判断，基本够）。

---

## 6. 并发与可靠性

- **锁**：跨进程会话锁用 `LockFileEx`/`flock`（`lock.rs`），有 `would_block` 语义与共享/独占区分；
  `Agent::run_holding_session_lock` 在锁内跑完整个 turn，符合"一个会话一个写者"。
- **异步边界**：所有 `reqwest::blocking` 调用都在 `spawn_blocking` 或独立线程里（`routes_settings`、
  `routes_extras`、`routes_rewind`、`workbench::catalog`、`mcp`），没有"在 reactor 上跑阻塞客户端"的经典错误。
- **锁跨 await**：clippy 报的 16 处全在测试（`tests/*.rs` 里的全局串行锁），产品代码没有。
- **panic 隔离**：server 的 turn 在独立线程；但**没有** `CatchPanicLayer`，单请求 panic 会断连接（不致命）。
  §4.1 的 panic 因此表现为"会话卡住"而不是"服务崩溃"——比崩溃好，但仍应修。
- **持久化**：`transcript.json`/`meta.json` 都是 tmp+rename；`transcript_edit_pending` 在写前落 meta，
  `last_good` 只在 API 接受后复制。顺序与上游一致，且有注释解释"为什么不能整理"。
- **超时/重试**：三层预算（request/stream/connection）+ `Retry-After` + 本地拒绝 3 次上限，
  与上游 `agent.py:1147-1324` 对齐；`LOCAL_REFUSED_CODE` 已在 `turn.rs:1100` 短路，防止外层再重试。
- **资源上限**：终端 12 个、输入 64 KB、滚动回滚 100 万字符、工具输出 4 MB 读窗口、图片 100 MB 下载上限。

结论：并发模型不花哨但正确；主要风险仍是 §4.1 的 panic 和 §4.5 的启动失败路径。

---

## 7. 性能与资源

- **二进制**：23.8 MB，无 strip/LTO；`rusqlite bundled` 贡献约 1.5 MB，Tauri 不在后端二进制里。
  建议 `[profile.release] lto="thin", codegen-units=1, strip=true`，预计 8–12 MB。
- **每次 turn 的成本**：`estimate`/`serialize`/`digest` 都会整棵 JSON 重走一遍；transcript 通常 < 1 MB，
  可接受。若将来出现几十 MB 的 transcript，`compaction::estimate` 的重复序列化会成为热点，建议缓存
  `text_size`（按 item 的 sha 做 memo）。
- **内存**：PTY 回滚 1 MB/终端 ×12 = 12 MB 上限；server 静态页一次性快照，合理。
- **依赖**：537 包偏多，但绝大多数来自 `reqwest`/`axum`/`rusqlite`/`tokio`；`ring` 用于 Google JWT，
  `tokio-tungstenite` 只在 WS 用。没有明显"为一个小功能拖进大依赖"的案例。

---

## 8. 可维护性

**优点**

- 注释解释"为什么"，并大量带上游行号（如 `agent.py:1683`、`server.py:575-601`），对后来者是决定性的帮助。
- 每个非显然的取舍都有记录（`docs/18` 实现差异表、`docs/audit/*`）。
- 测试命名是"行为句"（`a_cancelled_headless_run_is_a_crash`），失败信息自带上下文。
- 自研模糊测试友好：核心转换/压缩都是纯函数，30 万组随机输入未发现第二个 panic。

**缺点**

- 无 git/CI/fmt/clippy，导致文档数字与代码漂移无人发现（§4.2、§4.3）。
- 单文件过大（`control.rs` 5k 行），新人无法建立心智模型。
- `py_str`/`sha256_hex` 多份实现，语义还有差异，容易在改动时改错一份。
- 文档 25k 行，但"状态段落"混在 README 中反复追加，历史与现状交织（README 里同时存在
  0.1.3/0.1.4/0.1.5 的多段"当前"描述），读者需要自己判断哪段有效。

---

## 9. 评分

| 维度 | 分数 | 理由 |
|---|---|---|
| 架构与分层 | 8.5 | 依赖单向、职责清楚；cli 聚合导致的文档表述漂移扣分 |
| 上游忠实度（方法论） | 9.0 | 逐行引用、差异登记、parity 台架，方法学一流 |
| 上游忠实度（可复核性） | 5.0 | 上游不在本机、parity 不可跑、门禁红 |
| 代码质量 | 8.0 | 注释/命名/边界处理好；巨文件、py_str 多方言扣分 |
| 测试 | 7.5 | 1,724 项、覆盖广、纯函数可 fuzz；陈旧用例、环境敏感、静默 SKIP |
| 安全 | 8.5 | 威胁模型落地完整；桌面 CSP、token-in-URL 待加固 |
| 可靠性/错误处理 | 7.5 | 原子写、重试预算、资源上限；1 个 panic 缺陷、启动 panic |
| 工程化/发布 | 4.0 | 无 VCS、无 CI、fmt 未用、clippy 失败、无 release profile |
| 文档 | 8.5 | 深度罕见；状态段漂移、测试数过期 |
| **加权总分** | **7.2** | 实现强、工程链弱 |

---

## 10. 优先行动清单

### P0（发布前必须）

1. 修 §4.1 GIF 越界（1 行 guard + 1 个测试）。
2. 修 §4.2 `copilot_signin` 测试，让全量真正 0 failed。
3. 建立版本控制与最小 CI：`git init` + 一条
   `cargo fmt --check && cargo clippy -- -D warnings && cargo test`
   （先解决 `never_loop`，否则 clippy 无法作为门禁）。

### P1（一周内）

4. 把上游 0.1.5 源码纳入仓库/CI 缓存，恢复 `selfcheck --strict` 与 `parity` 的可复跑性。
5. 更新 `docs/10` 的测试数、README 的状态段、`docs/21` 的 parity 表述；把"门禁全绿"写成
   **可执行的命令 + 最近一次输出**，而不是叙述。
6. 桌面端启动失败改为对话框 + 退出码，不再 `panic!`；给 `start_service`/`service_pid` 补 3–5 个单元测试。
7. `last_good` 改 tmp+rename（与主文件一致）。

### P2（一月内）

8. 拆 `control.rs`（settings/auth/sessions/terminals/skills 五个模块），目标单文件 < 1,500 行。
9. 统一 `py_str` 命名（`json_scalar_str` / `python_repr`），`sha256_hex` 下沉 core。
10. 测试夹具去掉对 `CARGO_TARGET_TMPDIR` 拼写与"exe 旁 web/"的隐式依赖；把 SKIP 计数纳入测试汇总。
11. `[profile.release]` 加 `lto="thin"`、`strip=true`，重测安装包体积与启动时间。
12. 桌面端补 CSP；页面加 `Referrer-Policy: no-referrer`。

### P3（随手）

13. 消除 25 条编译告警（unused import/variable/dead_code）。
14. 统一 `#[allow(...)]` 的使用并注明理由（当前 6 处 `too_many_arguments`、4 处 `dead_code`）。
15. 给 `docs/` 加一个"文档状态"表（每篇最后一次与代码对齐的日期 + 校验命令），避免再次出现 §3.3 的漂移。

---

## 11. 附录：证据与复现

```bash
# 编译 / 静态检查
export CARGO_TARGET_DIR='C:\Users\Admin\AppData\Local\fh-target'   # 反斜杠，避免 TMPDIR 混用分隔符
cargo check  --workspace --exclude freehand-desktop --release
cargo clippy --workspace --exclude freehand-desktop --release --all-targets   # 期望：1 error (never_loop)
cargo fmt --all --check                                                       # 期望：3,690 diffs

# 测试
cargo test --workspace --exclude freehand-desktop --release --no-fail-fast
# 实测 114 个二进制 / 1,724 用例；修正 CARGO_TARGET_DIR 拼写后仅 copilot_signin 1 条失败

# 项目门禁
python tools/selfcheck.py --strict        # 4 problems
python tools/acceptance.py --strict       # auto-fail 1（A-M0-03）
python tools/parity.py --list             # RuntimeError: no upstream interpreter

# GIF 崩溃（临时探针，勿提交）
cat > crates/freehand-core/tests/zz_probe.rs <<'RS'
#[test] fn probe() { let _ = freehand_core::tokens::image_size("R0lGODlh"); }
RS
cargo test -p freehand-core --test zz_probe --release
# panicked at tokens.rs:323: range end index 8 out of range for slice of length 6
rm crates/freehand-core/tests/zz_probe.rs
```

### 随机压测结论（探针已删）

| 目标 | 输入量 | 结果 |
|---|---|---|
| `convert::{to_anthropic,to_responses,responses_to_chat,chat_to_responses,convert}` | 200,000 组随机 JSON | 无 panic |
| `compaction::{estimate,prepare,plan,plan_forced,serialize,prompt,apply}` | 100,000 组随机 JSON + 越界 `Plan` | 无 panic |
| `tokens::image_size` | GIF/PNG/JPEG/RIFF 前缀 × 0–80 字节 | **7/8/9 字节 GIF 头 panic** |
| `text::truncate_middle` | 空/中文/emoji/组合字符 × limit −2..8 | 无 panic |

> 说明：本报告所有临时测试文件均已删除；工作树除本文件外未做改动。

---

## 12. 修复记录（2026-12-13，按本报告执行）

> 本节是"报告 → 修复"的对照。所有改动都在工作树内；`git log` 可见。临时探针文件已删除。

### 12.1 缺陷修复

| # | 缺陷 | 修复 | 回归测试 |
|---|---|---|---|
| 4.1 | 截断 GIF 头 panic | `tokens.rs::image_size` 的 GIF 分支加 `head.len() >= 10`，7/8/9 字节只报 `kb` | `a_truncated_gif_header_reports_no_size_instead_of_panicking`（含 data-URL 前缀与 10 字节正例） |
| 4.2 | `copilot_signin` 与 consent 行为漂移 | 测试先断言 consent（不启动适配器），再带 `allow_plaintext:true` 登录；慢登录段同样带同意 | `copilot_signin` 2/2 通过 |
| 4.7 | `last_good` 非原子复制 | 新增 `transcript::copy_over`（tmp + rename），`save_transcript` 使用 | `save_transcript_copies_last_good_only_when_good_and_not_pending` 增"无残留 .tmp"断言 |
| 4.5 | 桌面端启动失败 panic | `start_service -> Result`；`main` 用错误对话框显示并 `exit(1)`；`service_url_from_line` 可在测试里直接调用 | `main.rs` 新增 5 个单测（loopback/token/空行/坏 JSON/split） |
| 4.6 | 项目列表按路径字符串分组（Windows 混用分隔符出现两行） | `control::folder_key` 统一身份比较（分隔符/尾分隔符），显示保留首个拼写；`overview` 的 `listed`/`pinned`/cwd 查找同步 | `search_routes`/`session_routes`/`file_routes` 通过；`file_routes` 的路径断言改为按 `Path` 比较 |
| 新发现 | TUI 命令分类正则含 look-around，`Regex::new(...).ok()` 吞掉失败 → 重定向识别整段失效（`ls > out.txt` 被标成 `Listed`） | 改为消费式等价正则（`(?:^|[^0-9&])>>?\s*[^\s/&]|…`） | `redirections_are_classified_as_writes_without_look_around`（8 条，含 `/dev/null` 与 `2>&1` 反例） |
| 新发现 | `last_good` 之外：`write_json` 无 fsync（保留上游语义，未改，登记为已知） | — | — |

### 12.2 工程化

- `cargo fmt --all` + `rustfmt.toml`（120 列）：`--check` 0 差异（原 3,690 处）。
- `clippy.toml`（类型复杂度/参数个数阈值）+ 修完 **103 条告警** 与 `never_loop` deny 错误；
  `cargo clippy --all-targets -- -D warnings` **0**。
- 编译告警清零（25 → 0），含 `#[cfg(test)]`/`cfg(debug_assertions)` 导入的正确归属。
- `[profile.release]`：`lto="thin"`、`codegen-units=1`、`strip=true`；二进制 23.84 MB → **21.02 MB**。
- `.github/workflows/ci.yml`：fmt / clippy `-D warnings` / test / selfcheck / acceptance。
- `git init` + 基线提交（修复前可回滚）。
- 工具链：`selfcheck`/`acceptance`/`parity`/`reanchor` 支持 `FREEHAND_UPSTREAM` 与
  `E:\Agent\FreeHand-main\FreeHand-0.1.5`；修复 `parity/upstream_boot.py` 的 `sys.path` 遮蔽
  （`tools/parity/http.py` 盖住标准库 `http`）与 `_works` 多传 `-m freehand` 的两处 bug。
- `default_web_dir`：可执行文件旁没有 `web/` 时回退到 checkout 的 `web/`（`cargo test` 不再依赖暂存步骤）。
- `tools/gen_fixtures.py`：支持 `FREEHAND_UPSTREAM` 与 `FreeHand-main/FreeHand-0.1.5` 布局；`--check` 12 个夹具差异 0。

### 12.3 修复后验证

```
cargo fmt --all --check                                            0（含桌面壳）
cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings   0
cargo clippy -p freehand-desktop --all-targets -- -D warnings                     0
python tools/selfcheck.py --strict                                 no problems（1,670 refs / baseline matches）
python tools/acceptance.py --strict                                auto-pass 70 / auto-fail 0 / manual 46 / unknown 3（PASS）
cargo test --workspace --exclude freehand-desktop --no-fail-fast   1,734 passed / 0 failed / 7 ignored（112 个二进制）
```

### 12.4 未闭合（需要在发布说明里写清）

1. **Web ChatGPT 浏览器登录**未实现（CLI 有）；已登记 `docs/18` **L-34**。
2. TUI 颜色层未接入渲染（L-23）。
3. parity 本机不可复跑：干净 0.1.5 拒绝 win32，带补丁的基线不在本机；两条复跑路径见
   `docs/audit/Q-upstream-equivalence-2026-12-13.md` §6。
4. 上游 0.1.5 的 181 处文档符号已漂出 ±80 行（note，不失败）；下次升级前跑 `tools/reanchor.py`。
5. `control.rs`（5,063 行）尚未拆分——报告 §2.3 建议按 settings/auth/sessions/terminals/skills 切分，
   但这需要一次独立的重构评审，不宜与本次修复混在一起。
