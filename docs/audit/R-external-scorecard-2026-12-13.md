# R · 外部测评打分（2026-12-13）

> **复试更新：本文 §0–§8 是对 `3b08173` 的打分（76 分）。作者按 §7 修复后，我在 commit `76e7988` 上做了第二轮
> 复核，分数与仍开放项见文末 [§9 第二轮复核](#9-第二轮复核commit-76e7988)；正文保留当时快照，不回改。**

> 对象：`E:\Agent\freehand-rs`（工作树 = commit `3b08173`，`audit: fix P0/P1 findings …`）
> 立场：**不采信仓库内任何自评**（含 `docs/audit/P` 的 7.2 分、`Q` 的"高覆盖行为等价"），全部重跑 + 重读。
> 工具链：cargo/rustc 1.97.1（`E:\Agent\.cargo-home`）、rustfmt、clippy、Python 3.12。
> 这份文件是**外部**测评，不属于项目自身的审计序列；结论以本文件为准，与 `P`/`Q` 的差异在 §6 逐条对账。

---

## 0. 结论

**总分 76 / 100（7.6 / 10）。**

一句话：**这是一次工程纪律远超平均水平的"等价重写"，主干代码可以直接上生产；但"等价"这件事本身还没有被闭环证明，而且仍有 3 处不会被现有门禁发现的真实语义偏差。** 扣分的主要来源不是"写得不好"，而是**证据链断在仓库之外 + 若干自称等价处的静默偏差 + 工程化只做到"本机能过"**。

| 与项目自评对照 | 项目自评 | 本次实测 |
|---|---|---|
| 分数 | P 报告 7.2（修复**前**） | 7.6（修复**后**，且新增"交付完整性"维度） |
| 门禁 | 声称全绿 | `fmt` / `clippy -D warnings` / 1,728 测试 / `selfcheck --strict` / `acceptance --strict` **全部复核为绿** |
| 等价性 | Q 报告"A/B 级为主，可作 0.1.5 替代" | 同意"可作替代"，但**不同意"高覆盖=已闭环"**：发现 3 处 P/Q 都没抓到的行为偏差（§4.1–4.3） |

---

## 1. 实测了什么（可复现）

```powershell
. .\env.ps1
$env:CARGO_HOME='E:\Agent\.cargo-home'; $env:PATH="E:\Agent\.cargo-home\bin;$env:PATH"
$env:FREEHAND_UPSTREAM='E:\Agent\FreeHand-main\FreeHand-0.1.5'

cargo test --workspace --exclude freehand-desktop --no-fail-fast   # 112 二进制 / 1,728 通过 / 0 失败 / 6 ignored
cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings   # exit 0，无输出
cargo fmt --all --check                                            # exit 0，0 行差异
python tools\selfcheck.py --strict                                 # no problems；1,669 处引用 / 181 处符号漂移（note）
python tools\acceptance.py --strict                                # PASS：70 auto-pass / 0 auto-fail / 46 manual / 3 unknown
```

规模（实测，非引用）：产品代码 **82,148 行**（8 crate `src/`）+ 测试 **51,683 行**（比例 0.63）+ Tauri 壳 1.9k 行；
文档 64 个 md / **20,920 行**；工具脚本 50 个文件；`Cargo.lock` **537 包**。
另由 5 路并行只读子审查覆盖 8 个 crate 的生产代码（不跑 cargo，避免与全量测试争 target 锁），结论只在**我复核过**时才采纳。

---

## 2. 分项评分

| # | 维度 | 权重 | 得分 | 一句话理由 |
|---|---|---|---|---|
| 1 | 架构与设计 | 15 | **12.0** | 依赖单向、`ModelClient` 抽象漂亮；`control.rs` 4.8k / `routes_settings.rs` 2.6k 是两个真缺口 |
| 2 | 上游等价性 | 20 | **15.5** | 46/46 文件有落点、12 个夹具差异 0；但 3 处行为偏差 + parity 不可复跑 |
| 3 | 代码质量与可维护性 | 15 | **11.5** | 生产代码仅 13 处 `unwrap`、0 TODO、注释带上游行号；重复 helper 与 `dead_code` 白名单在积累 |
| 4 | 测试与验证 | 15 | **12.0** | 1,728 项真行为测试、golden 由上游生成器产出；但验收门禁 70 条里 50 条只查"存在" |
| 5 | 安全与可靠性 | 12 | **8.0** | 服务端威胁模型落地到位；TUI 有可触发 panic、导出链接不过滤 scheme、桌面 CSP 空 |
| 6 | 工程化与发布 | 10 | **7.0** | fmt/clippy/测试/门禁本机全绿、安装包带 SHA256；但无 remote、CI 从未跑过、无 tag |
| 7 | 文档与可追溯 | 8 | **6.5** | 2 万行且可机械校验，罕见；同时存在状态段互相矛盾、ID 重复、10.8% 锚点漂移 |
| 8 | 交付完整性 | 5 | **3.5** | 安装包可用、RELEASE.txt 诚实列缺口；但自动更新是空壳、根目录无 README/LICENSE |
| | **合计** | **100** | **76.0** | **7.6 / 10** |

---

## 3. 强项（都有位置，不空夸）

1. **移植方法学是这份代码最值钱的东西**。注释里逐条锚定上游 `file.py:line`（1,669 处，`selfcheck` 机械校验），`docs/18` 把"语言差异"与"缺陷"分开登记（L-1…L-27），`docs/22` 给出"Rust 写不出逐行等价时怎么判定"的四步法。换人接手成本因此极低。
2. **"期望值不写在测试里"**：TUI golden 由 `tools/m3_parity/make_golden.py` 跑上游 Python 生成（`tests/golden.rs:1-6`），改实现即红、想改期望必须改上游脚本。这杜绝了"改测试迁就实现"的自证循环，是全仓最值得抄的设计。
3. **进程级测试动真的**：`windows_process_tree.rs` 在 kill 前先快照进程树防"从没启动"式假通过；`session_lock.rs` 起真实第二进程验 `LockFileEx`；`eight_clients_reconnecting_see_one_gapless_sequence` 验 SSE 重连不丢不重。
4. **安全是"按威胁模型逐条实现"而不是顺手**：Host→Origin→Content-Type→token 四重校验（`http/auth.rs`）、`constant_time_eq` 与 `hmac.compare_digest` 同语义（我核过）、canonicalize 后组件级比较（比 Python `str.startswith` 更严）、ConPTY 作业对象 `KILL_ON_JOB_CLOSE`、模型输出清洗 CSI/OSC（含 OSC 52 剪贴板写）。
5. **诚实**。`RELEASE.txt` 主动列 4 条已知缺口；`Q` 明说"124/124 只能作为历史证据引用"；`acceptance` 自己声明"auto-pass 不等于手工项通过"。这类自我约束在同类项目里很少见。

---

## 4. 实证缺陷（我复核过 / 子审查员报告且已抽验）

> 标记：**[已验证]** = 我本人读到代码或跑出结果；**[抽验]** = 子审查员报位置，我抽读确认。

### 4.1 P1 · 自动压缩的 token 锚点从未写入 **[已验证]**

- `compaction.rs:220` 注释承认 `compaction_usage` 锚点"需要 meta 与指纹，本签名不具备"；全仓唯一引用是 `turn.rs:1529` 的 `map.remove("compaction_usage")`。
- 上游 `agent.py:1739/1809` 每次成功调用都写 checkpoint，`compaction.py:140-148` 用"真实 input tokens + 尾部粗估"算上下文；Rust 永远走 `chars/4` 粗估。
- 影响：**压缩触发时机与 `meta.json` 内容都和上游不同，且完全静默**——没有测试、没有日志、`docs/18` 也没登记。这是"等价"主张里最不该有的那种偏差。

### 4.2 P1 · 队列的 steer 判定写小了 **[已验证]**

- `agent.rs:128` 只看**本条**消息有无图：`let steerable = images.is_empty();`
- 上游 `agent.py:837` 看**整个 inbox**：`steer = self._steer if not any(parts for _, parts in self._inbox) else None`，注释就是"Do not let a later text steer overtake an image waiting"。
- 影响：图片消息在队列里等待时，后输入的文本会被 steer 进在途响应 → **消息顺序与上游相反**。而 `runtime_features.rs::test_image_messages_wait_whole_and_later_text_does_not_overtake_them` 这个用例名正是这条规则——它测的却是 append 顺序，**名字承诺的行为代码里没有**。

### 4.3 P1 · 重试少一层"服务端劝告"批次 **[已验证结构，次数未测]**

- `turn.rs:1254-1258`：某层额度用尽即 `Err`。
- 上游 `agent.py:1294-1300` 在 `_send_request` 用尽后，对 408/409、429+rate_limit、429/5xx+`Retry-After` **再开一批** `stream_max_retries`。
- 影响：长限流（服务端返回 `Retry-After`）场景下重试次数显著少于上游。测试里没有任何用例覆盖"request 层用尽 → call 层是否再试"。

### 4.4 P1 · TUI 空视口 + 有选区 → 索引 panic **[已验证]**

- `tui/src/app.rs:1518-1524`：`lines.len()==0` 时 `last.row.min(lines.len().saturating_sub(1))` 得 0，`for row in 0..=0` 仍进循环，`lines[0]` 越界。
- 触发：先拖选文本，再把控制台缩到 1 行 / 最小化；`platform::size` 只 `.max(1)`，`log_height` 归零，而 resize 不清 selection。
- 影响：panic 退出 101，**突破 0/1/2/130 的退出码契约**（这正是项目自己在别处严格守护的东西）。

### 4.5 P1 · 桌面的"自动更新"是空壳 **[已验证]**

- `tauri.conf.json:60` 与 `tauri.release.conf.json:21` 的 `pubkey` 都是 `PLACEHOLDER_TAURI_SIGNER_PUBKEY_REPLACE_BEFORE_RELEASE`；
- `desktop/src-tauri/Cargo.toml` 只有 `tauri`/`dialog`/`single-instance`，**没有 `tauri-plugin-updater`**；
- 而 `docs/README.md` 的交付表把"自动更新（签名 + latest.json）"写成 Desktop 的必交付内容。
- 影响：**文档承诺 vs 实现**的正面冲突（`docs/19` 里记作 🟠，但 README 的交付表没同步）。

### 4.6 P1 · 导出 HTML 不校验链接 scheme **[已验证]**

- `workbench/src/export.rs:1999` / `:2016`：`href` 与 `src` 只做 `escape_html`（转 `<>&"'`），不过滤 `javascript:` / `data:`。
- 导出的 HTML 由用户以 `file://` 在浏览器打开，内容源是模型输出/对话 → `[x](javascript:…)` 会原样成为可点链接。全 crate 0 个注入用例。

### 4.7 P2（按 ROI 排序，均已抽验）

| # | 位置 | 问题 |
|---|---|---|
| 1 | `routes_search.rs:682`、`workbench/mod.rs:1627` | async handler 里同步跑 `git`（各 2s 超时）/ `walk_files` 最多 2 万条，阻塞 tokio worker（同 crate 别处都规范用了 `spawn_blocking`）；`?path=` 随手填个不存在路径就能压 worker ~4s |
| 2 | `hub.rs:290` | `sid.contains('/')` 不挡 `\`；`%5C..%5C` 可让 `sessions_root().join(sid)` 逃出会话目录（需 Bearer + 目标有 `session.json`） |
| 3 | `server.rs:200` | `path_and_query` 原样进 `web.log`，而 ticket 就在图片 URL 里 → **ticket 落盘** |
| 4 | `sse.rs:146` | `unbounded_channel`：慢消费者不拖别人（设计正确），但单连接队列无上限 |
| 5 | `providers/chatgpt.rs:128` | 凭据落盘丢了上游的 `0o700` 目录 / `0o600` 文件 / `fsync`（上游 `auth.py:148-156`）。Windows 无影响，**Unix 构建下 `auth.json` 可能是 0644** |
| 6 | `tui.rs:760` | 开 VT 失败被丢弃，老 conhost 仍走全屏 → 花屏；同一函数对**输入**侧却做了降级 |
| 7 | `desktop/installer.nsi:170` | 卸载只删 4 个文件 + `web`，`RMDir` 非空静默失败 → 会话/快照/webview profile 全留在 `%LOCALAPPDATA%\FreeHand` |
| 8 | `tauri.conf.json:12` | `"csp": null`；`capabilities` 放行 `http://127.0.0.1:*`，页面一旦被注入即拿到全部桥命令 |
| 9 | `tui.rs` 19 处 + `clipboard.rs` 7 处 | `unsafe` 零 `SAFETY` 注释（抽查 5 处前提成立），导致无法开 `clippy::undocumented_unsafe_blocks` |

---

## 5. 分数是怎么扣下去的（每条都对得上证据）

- **等价性 −4.5**：§4.1–4.3 三处静默偏差（各占 1 分以上）+ parity 本机不可复跑（证据链断在仓库外）+ Web 端 ChatGPT 登录未实现（`docs/18` L-26 已登记）+ TUI 颜色层未接（L-23）。给 15.5 而不是更低，是因为**逐文件矩阵、字节级夹具、78–85% 文案逐字率**这些证据是真的，且偏差都可枚举。
- **测试 −3.0**：`acceptance` 的 70 条 auto-pass 里 **50 条是 `existence` 档（只查文件/测试是否存在）、18 条 `static`、仅 2 条 `runtime`**；另有 46 条 manual + 3 条 unknown（合计 49/119 从未被机器验证）。再加 §4.2 那种"用例名承诺的行为代码里没有"、以及 `turn_loop.rs:692` 的 `!result.md.exists()` 这类保护力有限
的断言（该层本就不写 `result.md`，正常路径也会通过）。
（公平起见：`session_routes.rs:972` 的 `cases` 是 `[_; 0]` 空表，但注释写明是**有意留位**给将来退回 501 的路由，
不算缺陷。）
- **安全 −4.0**：服务端地基很硬（§3.4），但 §4.4–4.7 里 TUI panic、导出 scheme、CSP 空、ticket 落盘、Unix 凭据权限，都是"威胁模型里有这一类、实现漏了一条"的形态。
- **工程化 −3.0**：`git log` 只有 **2 个提交**（baseline + 修复）、**无 remote、无 tag** → `.github/workflows/ci.yml` **从未真正执行过**，"CI 绿"目前是本地实跑的别称；根目录**没有 README.md、没有 LICENSE**（`Cargo.toml` 声明 MIT）；`x-rd20ur8c/`（空目录）与 `.agents/skills/quant-workbench`（与本项目无关的期货技能包）留在工作树里。
- **文档 −1.5**：见 §6.2。
- **交付 −1.5**：§4.5 自动更新空壳 + 卸载残留 + 无代码签名。

---

## 6. 与项目自评的对账

### 6.1 我认为 P 报告对的（并已复核）

`P` 指出的 GIF 越界 panic、`copilot_signin` 陈旧、无 git/CI/fmt/clippy、`last_good` 非原子、桌面启动 panic、巨文件——**修复后我逐条验过，全部真修了**（`tokens.rs:328-341` 有 `head.len() >= 10` 与解释性注释；`transcript::copy_over` 为 tmp+rename；`start_service -> Result` + 对话框）。`P` 的结论"实现强、工程链弱"仍然成立，只是工程链已从 4 分提到 7 分。

### 6.2 我认为 P 报告漏了、且 `Q` 判断过于乐观的

1. **`Q` 用"逐文件 A/B 级矩阵 + 78% 文案逐字率"论证等价，但这两者都测不到 §4.1–4.3**：锚点未写、steer 判定写小、重试少一批——它们不是"文案差异"，是**控制流差异**，矩阵法天然看不见。建议 `Q` 增加一类"状态机对照"：把上游每个 `continue`/`break`/`Event.wait` 与 Rust 的对应分支列成表，逐条标"有/无/形态不同"。
2. **文档数字仍在漂**：`docs/README.md` 与 `P §12.3` 写 `auto-pass 68`，实测 **70**（两条 manual 已升级为 auto-pass，`Q §7` 也还写着 68）。同一份仓库里"最近一次实跑"的数字互相对不上。
3. **`docs/18` 自己定的规则已被违反**：L-26（Python 值语义）宣称 `py_str`/`truthy` 已收敛到 `freehand-core::py`，"`grep` 应只剩一处"；实测 `py_str` 还有 `headless.rs:1525`、`sessions.rs:482` 两份，`py_int` **6 份**，`random_hex` 3 份，`json.dumps` 两套（`jsonpy.rs` 与 `tokens.rs`，`-0` 语义已分叉）。
4. **`docs/18` 有重复编号**：两行都叫 **L-26**（"Web 端 ChatGPT 浏览器登录"与"Python 值语义"）。
5. **1,669 处引用里 181 处符号漂出 ±80 行（10.8%）**，只记为 note 不失败。对一个"注释即规格"的仓库，这个漂移率意味着**每十行导航就有一行指错**。

---

## 7. 如果只做 8 件事（按 ROI 排序）

| # | 动作 | 为什么排这个位置 |
|---|---|---|
| 1 | 把上游 0.1.5 **带补丁的基线**放进仓库（submodule 或 CI 缓存），让 `parity` 与 `selfcheck` 的符号校验能在 CI 里跑 | 这是唯一"证据链闭环"的杠杆；不解决，等价性永远只能引用历史报告 |
| 2 | 补 §4.1–4.3 三处控制流偏差（锚点写入、inbox 级 steer、call 层第二批重试），各配一个**能失败的**用例 | 三处都在"自称等价"的射程内，属最贵的信誉风险 |
| 3 | `git remote` + 真跑一次 CI；补 `README.md` + `LICENSE`（MIT）；打 tag | 现在"CI 绿"不可验证，"MIT"无许可文件 |
| 4 | 修 §4.4 TUI panic + §4.6 导出 scheme（`http/https/mailto/file` 白名单，其余转纯文本） | 两个都是几行代码、都能被人随手触发 |
| 5 | 桌面端：要么接 `tauri-plugin-updater` 换成真公钥，要么从 README 交付表里删掉"自动更新" | 承诺与实现必须二选一对齐 |
| 6 | 拆 `control.rs`（4853 行）与 `routes_settings.rs`（2625 行），切口就用现成 banner：引擎 / 回合 / undo-branch / configure / 会话读取；doc 锚点随迁 | 这是唯一"越写越贵"的债 |
| 7 | 消 `py_int` 6 份与 `py_str` 2 份重复；把 `#![allow(dead_code)]`（`cli/auth.rs`、`cli/oauth.rs` 是**整模块**豁免）换成逐项 `#[allow]` + 理由 | 46 处 `dead_code` 白名单会持续掩盖腐坏 |
| 8 | `acceptance` 增加 B 档：把 50 条 `existence` 里能升级的升成 `runtime`（真跑二进制断言），并在汇总里单独统计 `ignored` / `SKIP` | "70 条自动通过"目前读起来比实际强 |

---

## 8. 一页纸印象

- **代码**：像"一个人认真做了一年的移植"，而不是"一把梭的 AI 产物"——注释密度、边界处理、对上游的敬畏都在。
- **风险**：不在"写得糙"，在"**以为已经证明了的，其实没证明**"。三处静默偏差正好落在项目最自信的地方（等价性），这是最该立刻处理的部分。
- **可交付性**：给内部用/给熟悉的人用，现在就能上；要对外发版，先把 §7 的 1/3/5 做掉。
- **如果重来一次的建议**：把"等价证据"当一等公民（基线进仓库 + 状态机对照表），比再多写 5,000 行测试更能提升可信度。

---

*本报告为外部测评，临时探查与复现命令均未改动仓库文件；唯一新增文件即本文件，可随时删除。*

---

## 9. 第二轮复核（commit `76e7988`）

> 触发：作者称"已修复"，并提交 `docs/audit/S-scorecard-followup-2026-12-13.md`（64 行）与代码修复。
> 复核方式同第一轮：**不读 `S` 的结论，只认代码与实跑**；`S` 的记录只用来核对"有没有做"。

### 9.1 实跑门禁

| 门禁 | 结果 |
|---|---|
| `cargo test --workspace --exclude freehand-desktop --no-fail-fast`（第 2 次全量） | **1,734 passed / 1 failed / 6 ignored**（112 二进制） |
| 同上（第 3 次全量，修复未再改动） | **1,735 passed / 0 failed / 6 ignored**（与 `README` 声称的 1,735 一致） |
| `cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings` | exit 0 |
| `cargo fmt --all --check` | exit 0 |
| `python tools/selfcheck.py --strict` | no problems（1,669 引用 / 181 漂移 note） |
| `python tools/acceptance.py --strict` | PASS（70 / 0 / 46 / 3，与第一轮相同） |

**唯一的红是间歇性的**：`upstream_server::test_the_persons_own_command_is_stopped_by_an_interrupt`
（`upstream_server.rs:3217`，`the command to stop: Elapsed(())`，该二进制耗时 300 s），出现在第 2 次全量里；
第 3 次全量通过，单独重跑 **5/5 通过（0.21–0.26 s）**，且 `76e7988` 的 diff 没有触碰 `/shell`、`/interrupt`、
`routes_terminal.rs`。因此**不是修复引入的回归**，而是：
`p_shell` 先 `emit(shell_start)`、后 `spawn_blocking`（`routes_terminal.rs:162-164`），测试给的"重试 Stop 窗口"
只有 8 s；全量跑时 blocking 池被 112 个二进制抢满，子进程迟迟没起来，窗口耗尽 → 断言超时，随后 runtime 关闭
又被卡住的 blocking 任务拖到 300 s。**这是测试的 hermeticity 缺口**（依赖阻塞池调度 + 外部 `bash`）：
`README` 的"1,735 / 0 failed"作为**通常结果**成立（3 次全量 2 次绿），作为**必然结论**不成立。

### 9.2 逐条验收（只列我亲手复核过的）

| R 编号 | 结论 | 我的证据 |
|---|---|---|
| §4.1 压缩锚点 | ✅ 真修 | `compaction.rs:238-275` 与上游 `compaction.py:135-148` 逐行对齐（count/prefix/request + `tokens>0` + `count<=len` 三个守卫）；`turn.rs:865-872` 在 `account()` 后写入 `tokens`；单测 `the_usage_anchor_replaces_the_estimate_until_the_prefix_or_request_changes` 覆盖"锚点/追加尾部/前缀变/请求变"四支，**改回旧代码必红** |
| §4.2 inbox steer | ✅ 真修 | `agent.rs:135` 改为 `inbox.iter().all(|m| m.images.is_empty())`，与 `agent.py:837` 同义 |
| §4.3 第二批重试 | ✅ 真修 | `turn.rs:1288-1298` + `server_advises_another_batch` 与 `agent.py:1294-1300` 条件一致；两个新用例覆盖"有劝告→再试""无劝告→放弃" |
| §4.4 TUI panic | ✅ 真修 | `app.rs:1518-1532` 改 `checked_sub` + `iter_mut().enumerate().take().skip()`，注释写明选区可活得比行久 |
| §4.5 自动更新 | ✅ 改为诚实形态 | `main.rs:567-575`：未签名时默认拒绝自动安装，`error` 是一句人话；`docs/README.md:91` 交付表同步改为"更新检查；自动安装未签名" |
| §4.6 导出 scheme | ✅ 真修 | `export.rs:1990-2010` `safe_url`：`http/https/mailto/file` + 相对 + 仅图片允许 `data:image/`；注释**主动登记**"这是与 `export.py` 的有意差异" |
| §4.7-2 sid 反斜杠 | ✅ 真修 | `hub.rs:610-613` `bad_sid` 挡 `/`、`\`、`.`、`..`、空串 + 单测 |
| §4.7-3 ticket 落盘 | ✅ 真修 | `server.rs:397-414` `log_target` 把 `ticket=` 值换成 `…` + 单测 |
| §4.7-5 Unix 凭据权限 | ✅ 真修 | `chatgpt.rs:136/151/155`：目录 0700、文件 0600、rename 前 `sync_all`；Linux 断言 `0o600/0o700` |
| §4.7-1 async 阻塞 | ✅ 真修（search/files） | `routes_search.rs:469/700` 已进 `spawn_blocking`；`in_related_worktree` 那处未复查 |
| §4.7-7 卸载残留 | ✅ 部分 | `installer.nsi:179-185` 清 `.webview-data`，`.freehand-home` **有意保留**并在注释写明 |
| §4.7-8 桌面 CSP | 🤝 接受其论证 | 窗口加载 `http://127.0.0.1` 页面，Tauri CSP 只作用于自有协议；真正边界是 server CSP + Host/Origin/token。**保留为"需要独立安全评审"，不再计为缺陷** |
| §4.7-9 `unsafe` SAFETY | ⏳ 未做 | 仍无逐块注释，`undocumented_unsafe_blocks` 未开 |
| §7-6 拆 `control.rs` | ⏳ 未做 | 4,628 行（原 4,853），仍单文件 |
| §7-1 parity 可复跑 | ⏳ 未做 | 最高杠杆项，仍未闭合 |

**顺带确认为真**：`py_int` 由 6 份收敛到 `core/py.rs` 1 份；`py_str` 只剩 `core/py.rs`；`README.md` + `LICENSE`
（MIT）已补；`tools::current_user()` 修掉了写死 `freehand mcp` 的账号名。
**顺带发现**：`allow(dead_code)` 从 46 → **50**（多了 4 处）；`docs/18` 的重复编号换了位置（`L-30`/`L-31` 各两行）。

### 9.3 新发现的风险（本轮才暴露）

1. **`cfg["tools"]` 的注入面**：`agent.rs:1421-1432` 把整份 tool spec 塞进 `cfg`，供压缩估算与指纹使用。
   我核过它没有被写回 `session/config.json`（配置写盘走 session 层，`m3_end_to_end`/`config.json` 字节夹具仍绿），
   但这是一个**新的隐式契约**：任何"把 `cfg` 序列化出去"的后续改动都会把工具表泄漏到磁盘或请求体，
   建议在 `load_prompt` 处注明"tools 是内存态，不得随 cfg 落盘"。
2. **全量测试对阻塞池调度敏感**（见 §9.1）：建议把 `shell_start` 改到"子进程确实起来之后"发，或把测试的
   重试窗口与 `spawn_blocking` 的进度解耦（例如用 `JoinHandle` 暴露"已 spawn"信号）。

### 9.4 第二版分数

| # | 维度 | 权重 | 首轮 | 二轮 | 变化依据 |
|---|---|---|---|---|---|
| 1 | 架构与设计 | 15 | 12.0 | **12.0** | `control.rs` 4,628 行未拆 |
| 2 | 上游等价性 | 20 | 15.5 | **17.5** | 三处控制流偏差已与上游逐行对齐且各配"必红"用例；仍缺 parity 复跑、Web 登录、TUI 颜色 |
| 3 | 代码质量 | 15 | 11.5 | **12.5** | `py_int`/`py_str` 收敛、账号名修正；`dead_code` 白名单 46→50 |
| 4 | 测试与验证 | 15 | 12.0 | **12.5** | 新增用例质量为行为级；但全量跑出现 1 次调度相关失败，验收强度档位未变 |
| 5 | 安全与可靠性 | 12 | 8.0 | **9.5** | TUI panic / 导出 scheme / sid / ticket 落盘 / Unix 权限 / async 阻塞 全数落地；CSP 论证成立 |
| 6 | 工程化与发布 | 10 | 7.0 | **7.5** | README + LICENSE（MIT）补齐；仍无 remote/tag/CI 实跑，且把无关的 `.agents/skills/quant-workbench` 提交进了仓库 |
| 7 | 文档与可追溯 | 8 | 6.5 | **7.0** | 根 README 与状态段改善、数字与树一致；重复编号换了位置、181 处锚点漂移未动 |
| 8 | 交付完整性 | 5 | 3.5 | **4.0** | 未签名更新的默认拒绝 + 交付表诚实降级 + 卸载清理 |
| | **合计** | **100** | **76.0** | **82.0** | **8.2 / 10** |

**一句话**：从"实现强、证据链断"变成"实现强、**主要证据链已补齐可验证段**"。
剩下 18 分几乎全在四件事：**parity 不能复跑**（最贵）、**两个巨文件**、**`unsafe` 无 SAFETY/验收档位偏虚**、
**仓外交付（remote/tag/CI/代码签名）与仓库卫生（`.agents` 无关提交）**。

> 我不再建议"先发版再修"：现在可以发；但对外宣称"与上游等价"之前，§7-1（基线进仓库 + parity 复跑）仍是硬门槛。

