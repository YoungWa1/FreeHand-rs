# 审计报告：agent/cli

## 结论（3-5 句）

本次只读审计覆盖 `crates/freehand-agent/src` 与 `crates/freehand-cli/src` 共 28,124 行生产代码（测试模块仅作对照），逐文件通读并核对了写入顺序、进程/线程生命周期与跨平台路径处理。整体工程质量很高：journal/transcript 的写入顺序、meta 键集合、错误文案与上游的逐字对齐都有明确注释和测试；明显的 `unwrap`/`expect` 只出现在编译期常量正则与初始化处，生产路径几乎没有可触发 panic。主要问题集中在**进程间交互/并发协议**（ACP 的取消与超时、TUI shell 的取消令牌）、**跨平台路径拼写**（无条件把 `/` 换成 `\`）以及**少量非原子写/Windows 进程探活**。另外发现一个登录回调服务器的可触发 panic（非 ASCII 百分号转义导致字符串切片越界）。总体建议优先修 ACP 与被 Esc 残留令牌这类"用户可感知但测试缺失"的问题。

## 发现（按严重度排序）

### F1 [高] ACP `session/cancel` 在 prompt 运行期间永远读不到，编辑器里的"停止"无效
- 位置：crates/freehand-cli/src/acp.rs:121-140（`run` 的单线程读循环）、crates/freehand-cli/src/acp.rs:534-610（`prompt` 内 `runtime.block_on` 循环）
- 现状：`run()` 同步读取 stdin 一行后调用 `server.receive(&line)`，`receive → dispatch → prompt` 在 `prompt()` 里构造 tokio runtime 并 `runtime.block_on(...)` 直到收到 `turn_end` 才返回。整个 prompt 期间本线程不再读 stdin，任何后续 JSON-RPC（含 `session/cancel` 通知）都排在管道里。
- 问题/后果：客户端按"停止"发 `session/cancel` 后服务端看不到，turn 会一直跑到自然结束；如果 turn 很长（`bash` 最长 86400s、`subtask` 默认 600s），编辑器侧"取消"事实上失效，用户只能杀进程。取消路径没有任何测试覆盖。
- 建议：把 stdin 读取放到独立线程/任务把行投递到 channel，主循环 `select!` 于"新消息"和"当前 turn 结束"之间；或在 prompt 循环内同时 `select` 读取 stdin 并处理 `session/cancel`。补一条"prompt 运行中发 cancel → 返回 stopReason=cancelled"的集成测试。

### F2 [高] ACP prompt 的 120 秒静默超时会中途放弃请求，但 turn 仍在后台运行
- 位置：crates/freehand-cli/src/acp.rs:556-561
- 现状：`tokio::time::timeout(Duration::from_secs(120), subscription.recv()).await` 只要 120 秒没有事件就 `break`，`status` 保持 `"error"`，随后返回 `-32603 "The Freehand turn failed or reached a usage limit."`。
- 问题/后果：`run_bash` 在 `tool_start` 之后、`tool_end` 之前没有任何事件；一条合法运行 2 分钟以上的命令（`bash_timeout_s` 默认 120s，模型可设到 86400s）就会触发该分支：客户端收到错误、但 `Controller` 的 turn 还在跑并占着 session（`controller.busy()` 为 true），后续 `session/prompt` 返回 `-32000` 直到原 turn 结束。用户看到的错误原因也不对（并非 turn 失败）。另外 `subscription.recv()` 超时后丢弃的并非"空闲"信息，而是"没有事件"这一正常状态。
- 建议：不要用固定 120s 静默超时判断失败；要么改为无超时（由 `session/cancel`/进程生命周期控制），要么在超时时发送 `session/update` 心跳并继续等待，且只有真正收到 `turn_end` 才决定 stopReason。补一条"长 bash（>120s 或注入假时钟）不被提前判错"的测试。

### F3 [高] 非 Windows 平台所有 `path_text` 把 `/` 替换成 `\`，`/命令`、上下文块、信任键全部损坏
- 位置：crates/freehand-cli/src/usercommands.rs:253-259、crates/freehand-cli/src/skills.rs:219-225、crates/freehand-cli/src/headless.rs:1046-1051（`path_text`）
- 现状：三处 `path_text` 都无条件执行 `path.to_string_lossy().replace('/', "\\")`，注释写着"Windows 上"但代码没有 `cfg!(windows)` 守卫。
- 问题/后果：(1) `usercommands::available` 把 `Command.path` 存成 `\home\…\cmd.md`，`expand()` 随后 `std::fs::read(&command.path)` 在 Linux/macOS 上必然失败，文件命令完全不可用；(2) `headless::context_block` 输出的 `<skills>`/`<…_instructions path="…">` 路径全反斜杠，`project_key` 用它查 `settings.projects`，与写入方（Windows 拼写以外）不一致；(3) `skills::run` 直接 `display()` 却由 `path_text` 参与 `sort_by_key`，排序键被改坏。`usercommands::resolve`/`skills::resolve` 对 `\?\` 的处理也会让 POSIX 路径被误判。
- 建议：抽出唯一的 `path_text`，仅在 `cfg!(windows)` 时做 `\` 归一并仅在 Windows 去 `\?\`；在计划/上下文/展开三条路径上为 POSIX 增加单元测试（例如 `Path::new("/a/b").to_string() == "/a/b"`）。

### F4 [中] TUI `!shell` 从不重置取消令牌：Esc 取消过 turn 后，下一条 `!命令` 会被立刻杀掉
- 位置：crates/freehand-cli/src/live.rs:1579-1670（`LiveTurn::shell` 轮询 `control.is_cancelled()`）、crates/freehand-cli/src/live.rs:1502-1503（唯一的 `control.reset()` 在 `run_turn_async` 内）
- 现状：`Control` 共享一个 `CancellationToken`，只有 `run_turn_async` 在 `submit` 前 `control.reset()`。`shell()` 不重置，也不自己重建 token；它的等待循环直接检查 `control.is_cancelled()`。
- 问题/后果：用户按 Esc 中断一次模型 turn（或中断一次 shell）后令牌保持 cancelled；此后在重置（下一次模型 turn）之前执行的任何 `!command` 会在第一次 100ms 轮询时被 `kill_tree` 并标成已停止，`rc=-1`，用户无法运行 shell 命令直到发一条普通消息。
- 建议：`LiveTurn::shell` 开始时 `control.reset()`（或为 shell 使用独立令牌并与 turn 令牌分离），并补一条"取消一次后 shell 仍能正常运行"的测试。

### F5 [中] Windows 上 `pid_alive` 用子串包含判断，几乎必然误判
- 位置：crates/freehand-cli/src/web.rs:583-590
- 现状：`tasklist /FI "PID eq {pid}" /NH` 输出整行 CSV（含内存占用、会话号等数字列），用 `output.contains(&pid.to_string())` 判活。
- 问题/后果：例如 `pid=12`、`"1234"` 或内存 `"12,345 K"` 都包含 `"12"`，导致已退出的进程被判为存活：`--background` 重建守护进程时 `wait_until_down` 空等 10s；`web --stop` 认为没停掉并触发 `taskkill`/报错；`remove_state_if_pid` 之外的清理逻辑也会被拖慢。反之 pid 恰好只出现在无法匹配的本地化输出里也可能误判为已死。
- 建议：Windows 用 `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `GetExitCodeProcess`（或至少用 `tasklist /FO CSV /NH` 解析第一列 PID 精确比较）；在 `cfg!(windows)` 下对"不存在的 pid"和"包含该数字的其它 pid"补测试。

### F6 [中] OAuth 回调 `percent_decode` 可在任意非 ASCII 百分号转义上 panic（字符串切片不在字符边界）
- 位置：crates/freehand-cli/src/oauth.rs:148-170（特别是第 157 行 `&text[index + 1..index + 3]`）
- 现状：`percent_decode` 按字节扫描 `&str`，遇到 `%` 后用 `&text[index + 1..index + 3]` 取两名十六进制字符。`text` 是 UTF-8 字符串；若 `%` 后跟多字节字符（例如查询串 `?x=%aé`，字节为 `% 61 C3 A9`），`index + 3` 落在字符中间，字符串切片直接 panic。
- 问题/后果：登录窗口内（最长 600s）任何本机页面/进程只要向 `http://127.0.0.1:1455/auth/callback?x=%aé` 发一个 GET，就会让回调服务线程 panic；`Drop` 里 `join()` 忽略 panic，`wait()` 很快因 channel 断开返回错误，登录被中断（DoS 面，虽然是本地地址）。同样的问题也存在于非 ASCII 的畸形 query 中的任意 `%`。
- 建议：在字节层面解码（直接在 `Vec<u8>` 上 `from_str_radix`，不要对 `&str` 做字节下标切片），或先 `text.as_bytes()` 再在最后 `String::from_utf8_lossy`；为 `parse_query`/`percent_decode` 添加含多字节字符与截断转义的模糊测试。

### F7 [中] 多个会话/状态文件用非原子的 `std::fs::write`，并发读写可读到半截 JSON
- 位置：crates/freehand-cli/src/live.rs:165-169（`persist_cfg` 写 `config.json`）、crates/freehand-cli/src/headless.rs:221（新会话 `config.json`）、crates/freehand-cli/src/acp.rs:465-476（`config.json`/`prompt.md`）、crates/freehand-cli/src/mcp.rs:124-125（守护进程状态：写临时文件与 rename 的错误都被 `let _ =` 吞掉）
- 现状：`auth.rs::write_settings` 已统一走 `freehand_core::fsutil::write_atomic_unique`，但上述写入仍是直接 `std::fs::write`（先截断再写）。`mcp.rs` 虽然用了临时文件，但两步都忽略错误，失败时状态文件可能不存在或残留临时文件。
- 问题/后果：工作中切换 `/model`（`persist_cfg`）时，另一个进程（`freehand sessions export`、web 服务器、ACP `session/load`）可能读到被截断的 `config.json`，回退为空配置或报错；崩溃在写入中间会永久损坏会话配置。`New sessions are told about it` 一类商店场景也依赖该文件。测试没有并发写入覆盖。
- 建议：所有会话内 JSON 写入统一走 `write_atomic_unique`（临时文件 + fsync + rename）；`mcp.rs` 至少检查两次返回值并在失败时删除临时文件；补一条"写入中读取不失败"的并发测试。

### F8 [中] 取消 turn 时已启动的并发 `subtask` 任务不会被中止，子进程泄漏
- 位置：crates/freehand-agent/src/turn.rs:848-905（`subtask_handles` 的创建与 `for (index, call)` 循环）、crates/freehand-agent/src/turn.rs:958-963（`is_cancelled` 时直接 `return Ok(TurnEnd::Cancelled)`）
- 现状：同一回复里的所有 `subtask` 调用于循环前 `tokio::spawn`，结果按序 `handle.await`。如果中途某个调用返回 `Err(RunErr::Cancelled)` 或 `Failed`，函数直接返回，`subtask_handles` 随作用域被 drop；Rust 中 drop `JoinHandle` 只是分离任务，不会取消它（子进程的 `kill_on_drop(true)` 只在该任务的 future 被 drop 时生效，而任务仍在运行）。
- 问题/后果：子代理进程（`freehand -p ... --json`，默认最长 600s）在 turn 被取消后继续运行、继续消耗 API 费用和写同目录文件；在事件循环里还可能持有并发信号量，下一轮 subtask 的并发额度被占用。
- 建议：函数返回前显式 `for (_, handle) in subtask_handles.drain() { handle.abort(); }`，或在取消时向共享的取消令牌发一次"已取消"并让 `subtask::run` 的 `select!` 分支在 `cancel.cancelled()` 后 kill 子进程树；补一条"取消时子进程被回收"的测试。

### F9 [中] `turn.rs::bump` 丢失浮点/饱和处理，与 `agent.rs::bump` 不一致
- 位置：crates/freehand-agent/src/turn.rs:2615-2620（`fn bump`），对照 crates/freehand-agent/src/agent.rs:1105-1109
- 现状：turn.rs 的 `bump` 只做 `meta.get(key).and_then(Value::as_i64).unwrap_or(0) + delta`；agent.rs 的同名函数有 `saturating_add`。两处读取 `meta_u64` 都把 `3.0` 当 3，但写入端不一致。
- 问题/后果：一个被外部工具写成 `"turn": 3.0` 的 `meta.json` 在 `bump(turn,1)` 时被重置为 1（计数丢失）；调试构建下若某计数器被人为改成接近 `i64::MAX` 会因 `+` 溢出 panic（release 回绕为负数）。`meta_u64` 的 float 兼容注释与 `bump` 行为相矛盾。
- 建议：统一为 `meta::u64_field` 读取后 `saturating_add(delta as u64)`（成本类仍走 `bump_f64`），并在 meta 测试里加入浮点计数器的 `bump` 用例。

### F10 [低] `headless::write_prompt` / `write_session_files` 静默吞掉写文件错误
- 位置：crates/freehand-cli/src/headless.rs:1100-1103（`let _ = std::fs::write(...)`）、crates/freehand-cli/src/headless.rs:1111
- 现状：写 `prompt.md`/`config.json` 失败时不报错也不返回；`new_session` 里 `config.json` 主路径有错误检查，但 `prompt.md` 失败仍静默继续。
- 问题/后果：磁盘满/权限不足时创建出一个没有 `prompt.md`（或 config）的会话目录，`load_prompt` 会静默回退到默认提示词，行为与预期不同且用户无感知；`write_session_files` 的更广泛调用只会得到一个无法加载的会话。
- 建议：返回 `io::Result`，在调用方转成错误并清理半成品目录；至少对 `prompt.md` 写入检查错误。

### F11 [低] `sessions export` 按日志中的 `output` 字段直接读取任意路径
- 位置：crates/freehand-cli/src/sessions.rs:268-275
- 现状：`tool_result.output` 被当作文件路径直接 `std::fs::read_to_string`，没有校验它是否位于该会话的 `log/outputs/` 之下。
- 问题/后果：一份被手工编辑或由其它工具生成的 `journal.jsonl` 可以让导出读取本机任意文本文件并写入 Markdown/HTML 导出物（用户本人权限下，属于本地信任边界问题，但属于无意中的文件读扩散）。
- 建议：只接受 `session_dir/log/outputs/` 下解析后的路径（规范化前缀比较），否则忽略该字段。

### F12 [低] `mcp` 的 `decode_base64` 未校验长度/填充，静默产出截断数据
- 位置：crates/freehand-cli/src/mcp.rs:748-776
- 现状：遇到 `=` 即 `break`，不校验剩余位数是否为合法长度（1 个字符等畸形输入也返回 `Some`），尾随比特被丢弃。
- 问题/后果：带截断/损坏 base64 的 MCP 工具结果会被当成成功写出一个损坏的文件并报"已保存到 …"，而不是报"不是合法 base64"。
- 建议：按标准解码器校验字符数 mod 4 与填充位置，或直接换成 workspace 里已有的 `base64` crate。

### F13 [低] `update` 原地替换可执行文件：临时文件未 fsync、固定 pid 命名且无条件覆盖残留文件
- 位置：crates/freehand-cli/src/update.rs:268-297（`replace_executable`）
- 现状：`staging = .{name}.new-{pid}`，先 `remove_file` 再 `write`，无 `sync_all`，随后直接 `rename`；`backup` 同样只用 pid。
- 问题/后果：断电/崩溃可能留下已 rename 但未落盘的截断可执行文件；同目录内预置的同名 staging/backup 文件会被删除。此外 `asset_candidates` 对 `("windows", _)` 永远给 x86_64 资产，Windows ARM64 会装错架构二进制。
- 建议：写入后 `sync_all`，使用唯一临时名并避免无谓删除他人文件；ARM64 Windows 增加独立候选名或在无匹配时报错。

### F14 [低] 会话/认证私有文件权限限制存在遗漏
- 位置：crates/freehand-cli/src/acp.rs:358-365（`acp-mcp.json` 用 `std::fs::write`，内含客户端 MCP 的 env/header 值）、crates/freehand-cli/src/mcp.rs:113-126（`home/mcp/<hash>.json` 仅含端口与令牌，未 `restrict()`）
- 现状：`auth.json`/`web.json` 都通过 `auth::restrict` 收紧 ACL，但上述两个带敏感信息的文件没有。
- 问题/后果：在共享账户/宽松 home 权限的机器上，同机其它用户可读取 MCP 服务器的环境变量或持久守护进程 token（监听 127.0.0.1 的随机端口）。
- 建议：写入后统一调用 `crate::auth::restrict(path, false)`，并复用 `write_atomic_unique`。

### F15 [低] `live` 交互 shell 输出在内存中无界累积
- 位置：crates/freehand-cli/src/live.rs:1611-1645（`output: Arc<Mutex<String>>` 持续 `push_str`，最后整体回传）
- 现状：`!command` 的 stdout+stderr 全部拼进一个 String，没有上限；结束时把整段文本塞进一条 `tool_end` 事件发给 UI。
- 问题/后果：`!cat largefile` 或编译输出很大的命令会让 TUI 进程内存暴涨；属无界增长面。
- 建议：与 `bash` 工具一致，超过上限后只保留首尾并加省略标记（或写入会话的 `log/outputs` 文件再回传路径）。

## 本轮迭代需求建议（按优先级，3-6 条，可落地、可验收）

1. **ACP 协议正确性：取消与长工具调用**（对应 F1、F2）
   - 把 stdin 读取移入独立线程/任务，`prompt()` 期间可并发处理 `session/cancel`；移除 120s 静默即失败的逻辑（或改为心跳+继续等待），只有 `turn_end` 决定 stopReason。
   - 验收：新增两条 ACP 集成测试：(a) 启动一个 sleep 的 bash，期间发送 `session/cancel`，3 秒内收到 `stopReason=cancelled` 且子进程被杀；(b) 模拟 >120s 无事件仍能正常返回 `end_turn`。
2. **跨平台路径拼写统一**（对应 F3）
   - 提供一个仅 Windows 生效的 `path_text`（合并 usercommands/skills/headless 三份重复实现），并修正 `resolve` 的 `\?\` 处理。
   - 验收：`path_text` 在 `cfg!(unix)` 下不改写 `/`；为 `usercommands::expand`、`skills::run`、`headless::context_block` 增加 POSIX 断言（`/tmp/...` 原样输出，`/name words` 能读到文件）。
3. **取消令牌生命周期**（对应 F4、F8）
   - `LiveTurn::shell` 开始前重置/分离取消令牌；`run_turn` 提前退出时 abort 所有 `subtask_handles` 并在 `subtask::run` 的取消分支 kill 子进程树。
   - 验收：新增测试：Esc 取消后 `!echo hi` 正常输出 `[exit 0]`；取消含 2 个 subtask 的 turn 后，子进程在 2 秒内退出。
4. **所有持久化写入原子化**（对应 F7、F10、F13、F14）
   - 全量改用 `freehand_core::fsutil::write_atomic_unique`（`config.json`、`prompt.md`、`acp-mcp.json`、`web.json`、`home/mcp/*.json`）；`update` 的 staging 加 `sync_all` 与唯一名；带 env/token 的文件统一 `restrict`。
   - 验收：并发测试（写线程循环写 config + 读线程循环解析）1000 次无解析失败；会话状态类 `fs::write` 清零；权限测试断言文件模式 0600 / ACL 收紧。
5. **Windows 进程探活与 OAuth 回调健壮性**（对应 F5、F6）
   - `web::pid_alive` 改用 Win32 `OpenProcess`/`GetExitCodeProcess`（或 CSV 解析 PID 列）并在非 Windows 保持 `kill -0`；`oauth::percent_decode` 改为字节级解码，禁止对 `&str` 做字节下标切片。
   - 验收：新增单元测试：`pid_alive` 对"未占用 pid"返回 false、对"输出里含该数字子串的其它 pid"不误判；`parse_query("x=%aé&y=%")` 不 panic 且返回预期。
6. **meta 计数器与 shell 输出边界**（对应 F9、F15）
   - 将 `turn.rs::bump` 与 `agent.rs::bump` 合并为一个 `saturating` 且兼容浮点的实现；`LiveTurn::shell` 输出加上限（首尾保留 + 省略标记）。
   - 验收：单测覆盖 `meta.turn = 3.0` 时 `bump` 得到 4、接近 `i64::MAX` 不 panic；`!` 运行输出 10MB 的命令后内存/事件大小不超过上限。

## 未能覆盖/存疑

- 时间预算内未逐行通读 `crates/freehand-cli/src/auth.rs`（2302 行，重点看了 Store/保存/登录流程）、`oauth.rs`（1404 行，看了回调与 token 辅助）、`live.rs`（2959 行，看了 Shared/session/登录/回合/Shell，未读全部 slash 命令实现如 rewind/diff/undo/export 细节）、`diagnostics.rs`（1796 行，看了 doctor/check/gc/stats 入口与 collect），这部分仍可能有边界问题（例如 `live.rs` 的 rewind/diff/undo 状态机、`diagnostics::stats` 的 JSONL 解析容错）。
- `freehand_session`/`freehand_providers`/`freehand-workbench`/`freehand-tui` 不在本次范围；`gc` 的实际删除策略（`store::gc`）与 `write_atomic_unique` 的实现未核对，F7/F13 的建议依赖其语义。
- 未运行任何编译/测试，`F6` 的 panic 推理由代码路径与 Rust 字符串切片规则静态推断，未用 rustc 复现（环境中 `rustc` 不在 PATH）。
- 未验证 `docs/` 中记录的上游逐字节差异是否都成立；本报告只按仓库内注释与代码一致性判断，未对照 `E:\Agent\FreeHand` Python 上游。
- ACP 的 `session/cancel` 语义是否上游本就同步阻塞（若上游同样单线程阻塞，则 F1 是"行为一致但契约有缺陷"）未对照上游 `acp.py` 确认；从 ACP v1 协议看取消通知必须可并发处理。
