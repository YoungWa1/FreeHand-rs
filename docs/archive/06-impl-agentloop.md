# impl-agentloop.md — 主循环 / progress / shellenv / harbor 的实现手册

> 本文**只补**实现路径与验证方案。状态机语义、逐字文案、分支顺序已由
> [`docs/02-runtime-agent-loop.md`](../docs/02-runtime-agent-loop.md)（1565 行）钉死，本文不复述，只在需要
> 解释"为什么这个顺序不能换""怎么证明写对了"时引用它。
>
> 行号基准（本文全部结论背后的可核对位置）：
>
> | 文件 | 行数 | 用途 |
> |---|---|---|
> | `FreeHand/src/freehand/runtime/agent.py` | 1873 | §1 结构 / §2 时序 / §5 易错点 |
> | `FreeHand/src/freehand/integrations/harbor.py` | 232 | §4 全部 |
> | `FreeHand/src/freehand/runtime/progress.py` | 52 | §1.9 |
> | `FreeHand/src/freehand/runtime/shellenv.py` | 43 | §1.10 |
> | `FreeHand/src/freehand/runtime/run.sh` | 6 | §4.5 |
> | `FreeHand/tests/fakes.py` / `fake_providers.py` / `test_runtime.py` / `test_retry.py` / `test_progress_updates.py` | — | §3 全部 |
>
> 落点按 [`00-overview.md`](../docs/00-overview.md) §4–§5：`freehand-agent` 的 `agent.rs` / `transcript.rs` /
> `bash.rs` / `status.rs` / `progress.rs` / `shellenv.rs` / `harbor.rs`，纯函数（pricing / config / truncate /
> status_line 格式化）下沉 `freehand-core`。


> **0.1.4 更正（2026-12-10）**：`credentials()` 还有 `copilot` 与 `google` 分支；401 刷新对 `chatgpt` 与
> `google` 都生效；编辑回滚用 `rejects_transcript_edit()`（400/422/流内校验），图片剥除接受 400/422；
> overflow 文案含 `exceeded the model's context size`；`StreamFailure` 还排除 `_compaction.overflow` 与
> `edited_pending && rejects_transcript_edit()`。行号整体 +9 左右，定位用符号名。

**结论先行（五条，后文逐条展开）**

1. `Agent` 必须拆成**数据面**（`items`/`meta`/`cfg`，单任务独占，`&mut`）与**控制面**（取消、子进程、steer、
   inbox、gate，`Arc` 跨任务），这是 Python"线程 + 锁 + Event"能直接映射到 tokio 的唯一方式（§1.2）。
2. 落盘有**唯一正确顺序**：`write_json` → 更新 `sha/len/bytes` → `meta.transcript_sha` → `copy last_good` →
   `save_meta`，且 `flush_notes` 必须在 `save_transcript` 之前；换任一相邻两步都有可命名的故障（§2.2–§2.6）。
3. `saved_len` 只在 `save_transcript` 里更新，`load_transcript_if_edited` 采纳后**不更新**——这不是 bug，是防止
   同一轮内 tail 被重复拼接的唯一机制（§5 第 2 点）。
4. 验证不能靠"看着一样"：用一个**脚本化假 Responses 服务端**跑完整 headless 任务，逐字节对账
   `transcript.json` / `result.md`，逐字段对账 `journal.jsonl` / `meta.json`（§3）。
5. harbor 的扁平定价**只在 benchmark adapter 里注入**（`harbor.py:87`），优先级高于 `PRICING`，且因为缺
   `long` / `cache_write` 两个键，长上下文分级与缓存写费率会被**整体绕过**（§4.2–§4.4）。

---

## 1. 实现蓝图

### 1.1 `Agent` 的字段分类（先分类，再选原语）

`__init__`（`agent.py:699-754`）里 40 多个字段，按"谁写它"分成三类。分类错了，Rust 侧不是编译不过，就是
写出数据竞争或死锁。

| 类别 | 字段 | Python 现状 | Rust 归属 |
|---|---|---|---|
| 模型可见状态 | `cfg`、`prompt`、`items`、`notes`、`meta`、`transcript_sha`、`saved_len`、`saved_bytes`、`edited_pending`、`context_est` | 只在 agent 线程写（`_session_lock` 防的是**跨进程**，不是跨线程，`agent.py:1557-1572`） | `struct Agent` 的 `&mut self` 字段，**不需要锁** |
| 依赖 | `provider`、`trace`、`observer`、`stream_listener`、`pre_bash_hook`、`post_bash_hook`、`log_to_stderr`、`login_hint` | 注入的协作者 | `Agent` 字段；`observer`/`stream_listener` 要求 `Send + Sync`，调用点必须吞 panic（语义见规格 §12.2，`agent.py:1352`） |
| 控制面 | `_cancel`、`_cancel_lock`、`_proc`、`_resp`、`_abort`、`_steer`、`_inbox`、`_inbox_lock`、`tools_gate`、`steerable` | 被**另一个线程**（UI/HTTP handler）并发读写 | 独立 `struct Control`，`Arc<Control>` 同时被主任务与取消方持有 |
| 流内临时 | `_summary`、`_pending_summaries`、`_compacting`、`_summary_request`、`_req`、`_last_transport`、`_ws_off`、`request_ends` | 单线程 | `Agent` 字段；`_ws_off` 需 `AtomicBool` 若 provider 也读它（`providers.py:344` 读 `agent._ws_off`、`394` 写 `agent._steer`） |

关键判断：`providers.py` **直接读写 agent 的属性**（`agent._steer` 在 `providers.py:394/453`，`agent._resp` 在
`392/598/610/1291/1298`，`agent._set_abort` 在 `510/516`）。所以 Rust 的 provider trait 必须拿到控制面的
`Arc<Control>`（或 provider 由 `Agent` 构造时注入），否则 steer 与取消无法在 provider 内部挂接。**不要**把
`Control` 设计成 `Agent` 的私有字段。

`meta` 的初值必须逐键照抄（`agent.py:716-725`，含 `patches`/`images`/`config_reloads`/`prompt_reloads`/
`restarts`——后四者在 runtime 内**没有递增点**，不要"顺手补上"，见规格 §8.1）。

### 1.2 控制面结构草案

```rust
// 一个 session 一份；Agent 与 Provider 与 UI 三边共享。
pub struct Control {
    pub cancel: tokio_util::sync::CancellationToken,      // ← _cancel (agent.py:728)
    pub cancel_mu: std::sync::Mutex<CancelHandles>,       // ← _cancel_lock (729)
    pub inbox: std::sync::Mutex<Vec<(String, Vec<Value>)>>, // ← _inbox (737)
    pub steer: std::sync::Mutex<Option<SteerFn>>,         // ← _steer (733)
    pub gate: tokio::sync::watch::Receiver<bool>,         // ← tools_gate (734/1476)
}
pub struct CancelHandles {
    pub proc: Option<ProcHandle>,   // ← _proc (730)：pgid + Child 句柄
    pub abort: Option<AbortHandle>, // ← _abort (732)：reqwest 请求/流的中断
    pub resp: Option<AbortHandle>,  // ← _resp (731)
}
```

- `_cancel_lock` 的存在意义是**原子地**"设置取消位 + 取走当前进程/响应句柄"（`agent.py:791-813`）。Rust 里
  用同一把 `std::sync::Mutex` 保护 `CancelHandles` 即可；**不要**用 `tokio::sync::Mutex`，因为 `cancel()` 会被
  同步上下文调用（UI 按钮），且临界区里不能 `.await`。
- `_cancel.wait(seconds)`（`agent.py:819-821`）→ `tokio::select!`（见 1.5）。
- `_inbox` 的相等判定是**元组相等**：文本完全相同且图片列表为空（`agent.py:836`、`848-849`）。Rust 用
  `position(|(t, i)| t == text && i.is_empty())`，不要只比文本。
- `tools_gate` 是 `threading.Event`，`tool_bash` 里 `gate.wait(0.2)` 轮询 + `_check_cancel`（`agent.py:1476-1478`）。
  Rust 用 `watch::Receiver<bool>` 或 `Notify` + `timeout(200ms)` 循环；**保留 0.2s 轮询的取消可响应性**
  （一次性 `await` 会让取消在等待期不可见）。

### 1.3 `run_turn` 的 Rust 形状

规格 §1.3 已给逐行控制流与行号，这里只给类型层面的形状（用于评审，不用于替代规格）：

```rust
async fn run_turn(&mut self, interactive: bool) -> (Status, String) {
    let mut empty_replies = 0;
    let mut progress = self.cfg.progress_updates_is_true().then(Reminder::new); // 仅 is True (agent.py:1667)
    let mut overflow_compacted = false;
    loop {
        if self.meta.turn >= self.cfg.max_turns_or_1e9() { return ...; }        // 1671-1672
        if self.cfg.max_cost_hit(self.meta.cost_usd) { return ...; }            // 1673-1674
        self.check_cancel()?;                                                   // 1675
        self.load_transcript_if_edited(When::BeforeTheCall);                    // 1676
        self.flush_notes();                                                     // 1677
        for (text, images) in self.take_pending(None) { ... }                   // 1678-1681
        self.meta.turn += 1;                                                    // 1682 ★ 唯一递增点
        if !overflow_compacted { self.compact_context(false).await; }           // 1683-1684
        if self.cfg.max_cost_hit(self.meta.cost_usd) { return ...; }            // 1685-1686
        if let Some(p) = &mut progress { /* note() → append_note + journal + save */ } // 1687-1692
        self.observe("model_call", turn);
        let checkpoint = ...;                                                   // 1694
        let resp = match self.call_model().await { Ok(r) => r, Err(e) => { /* 1697-1753 分支表 */ } };
        self.edited_pending = false;                                            // 1754
        if let Some(s) = resp.steered { self.steered(s); }                      // 1755-1756
        self.account(&resp);                                                    // 1757
        overflow_compacted = false;                                             // 1758
        if let Some(cp) = checkpoint { /* compaction_usage (1759-1760) */ }
        if let Some(msg) = self.handle_refusal(&resp) { ...; return ...; }       // 1761-1765
        let (new_items, calls, reply) = self.provider.digest(&resp, keep);      // 1766
        // 空回复 / incomplete / 逐 call 执行 / mid-turn 编辑 / flush / status note / save / 终止
    }
}
```

两个类型层面的决定：

1. **错误不是 `Result` 全链传递**。`run_turn` 的"错误"主要是 `Status`（正常终止态）而非 `Err`；只有
   `Cancelled`、`SessionBusy`、IO 失败是真 `Err`。建议 `enum TurnOutcome { Ended(Status, String), Cancelled }`，
   `Status` 为 `#[non_exhaustive] enum`，字符串逐字照抄规格 §1.4。
2. `call_model()` 返回 `Result<Resp, ModelError>`；`400` 恢复分支在 `run_turn` 里用 `match err.status` +
   `err.code` + 正则决定（顺序见规格 §6.5，`agent.py:1697-1753`）。正则建议在 `freehand-core` 预编译成
   `once_cell::Lazy<Regex>`，四处正则（`\beffort\b|...`、`UNPAIRED`、image、reasoning、context）各一份。

### 1.4 `run()` / `submit()` / `main()` 的异步边界

- `run()`（`agent.py:1604-1619`）持有 `_session_lock()` 到 `finish()` 结束。Rust：`let _guard = SessionLock::acquire(&state_dir).await?;`
  生命周期必须覆盖整个 `start → run_turn → finish`，**不能**只包 `run_turn`（否则两个进程能同时写 transcript）。
- `submit()`（`1628-1649`）同样整段持锁；`submit` 的返回值是 `(Status, String)`。
- `main()`（`1832-1850`）：`SystemExit` 透传、`BaseException` 兜底。Rust 等价：

  ```rust
  fn main() -> ExitCode {
      let mut agent = Agent::new(root);
      match agent.run().await {
          Ok(code) => ExitCode::from(code),
          Err(e) if e.is_cancelled() => { agent.crash_report(e); ExitCode::from(1) } // ★ 取消=crash
          Err(e) => { agent.crash_report(e); ExitCode::from(1) }
      }
  }
  ```

  **headless 下用户取消等价于 crash**：`run()` 不捕获 `Cancelled`（`1604-1619`），`main()` 的
  `except BaseException`（`1838`）会 `crashes += 1`、`status="error"`、`save_transcript(good=False)`、写
  `last_error.txt`、返回 1。交互式的取消走另一条路（UI 调 `interrupted()`，`1651-1660`）。这个不对称必须保留，
  否则 headless 的退出码与 `meta.crashes` 都会变。
- `crash_report()` 内部顺序照抄 `1840-1849`：先 `log("crash:\n"+tb)`，再改 meta，再 `save_transcript(good=False)`
  + `save_meta()`（**包在 try 里吞异常**），最后写 `last_error.txt`（**必须**写成功，所以放在可能失败的两步之外）。

### 1.5 取消：Python 线程模型 → tokio

| Python（`agent.py:777-821`） | tokio 等价 | 不能丢的语义 |
|---|---|---|
| `threading.Event` + 每步 `_check_cancel()` | `CancellationToken` + `tokio::select!` / 每步 `check_cancel()?` | 取消是**协作式**的：只在检查点生效，检查点密度必须与原版一致 |
| `_cancel_lock` 保护 `_proc`/`_abort` 注册 | `std::sync::Mutex<CancelHandles>` | 设置取消位与取走句柄必须在**同一临界区** |
| `cancel()` 里 `killpg(pid, SIGKILL)` | `libc::kill(-(pgid as i32), libc::SIGKILL)` | 吞掉 `ESRCH`/`EPERM`（进程已退/无权限）；杀**进程组**不是单进程 |
| `resp.fp.raw._sock.shutdown(SHUT_RDWR)`（`agent.py:806-813`） | 请求/流持有 `AbortHandle`，取消时 `abort()` | 解开阻塞在网络 read 上的任务；header 到达前靠 `_abort`（`providers.py:510/516`） |
| `_set_abort(fn)` 在已取消时**锁外**立即调用一次（`781-789`） | 注册时判 `cancel.is_cancelled()`，是则立即 `abort()` | 否则"取消发生在注册之前"会丢取消 |
| `reset_cancel()`（`777-779`） | `CancellationToken` 不能 clear → 每 turn 新建 token，或 `Arc<AtomicBool>` + `Notify` | **`CancellationToken` 一旦 cancel 不可复原**，这是移植时第一个坑 |

因此建议：

```rust
// 每次 submit（clear_cancel=true）换一个新 token；run() 一份。
pub struct Control { pub cancel: parking_lot::Mutex<CancellationToken>, ... }
impl Control {
    fn token(&self) -> CancellationToken { self.cancel.lock().clone() }
    fn reset(&self) { *self.cancel.lock() = CancellationToken::new(); }
    fn check(&self) -> Result<(), Cancelled> { if self.token().is_cancelled() { Err(Cancelled) } else { Ok(()) } }
}
```

`_sleep` 的等价（`819-821`）：

```rust
async fn sleep_cancellable(tok: &CancellationToken, dur: Duration) -> Result<(), Cancelled> {
    tokio::select! { _ = tok.cancelled() => Err(Cancelled), _ = tokio::time::sleep(dur) => Ok(()) }
}
```

三个必须照抄的取消语义：

1. `cancel()` **自身绝不抛**（`791-813` 每个分支都吞异常）。它是 UI 线程调用的，进程已退出不能炸。
2. `tool_bash` 的取消判定在**进程结束之后**（`1533`）：先 `p.wait()`（或被 kill 后 `wait()` 回收），
   `finally` 清 `_proc`（`1530-1532`），**然后**才 `_check_cancel()`。所以被取消的 bash **不计** `bash_calls`
   （`1551` 在其后）且**输出不给模型**（`1533` 抛在拼装之前）。Rust 里若把 `check_cancel()` 放在 `wait` 之后、
   `bash_calls += 1` 之前，语义一致；若放在 `wait` 之前抢先返回，会漏 reap 出僵尸。
3. `tool_bash` 抛出的 `Cancelled` 必须**穿透** `run_turn` 的 tool 循环：`except Cancelled: raise`（`1813-1814`）
   在 `except Exception`（`1815-1817`）**之前**。写反了会把"用户取消"变成一条
   `bash: the tool call failed (Cancelled: ...)` 的模型可见错误，任务继续跑。

### 1.6 steer / inbox 的 Rust 映射

`_steer` 由 provider 在**可 steer 的调用期间**设置：进入前 `agent._steer = steer`（`providers.py:394`），
退出清空（`453`）；`_steered` 列表随响应返回（`458`），`run_turn` 在 `account()` **之前**消费（`1755-1756`）。

```rust
pub type SteerFn = Box<dyn Fn(&str) -> bool + Send + Sync>; // 文本是否真的塞进了运行中的响应
```

- `queue_message`（`823-830`）：先入 inbox，再在**锁内**判定是否可实时 steer：`self._steer if not any(parts for _, parts in inbox) else None`。
  即"inbox 里只要有一条带图片的消息，后面的纯文本也不 steer"（注释 `827`：不能让后来的文本 steer 抢在等图片的消息前）。
- `steered(texts)`（`832-840`）：先从 inbox 移除 `(text, [])` 精确匹配（每条一次），**再**逐条 journal/observe。
  Rust 用 `retain`/`position` 都要注意"只删一次"，不能 `retain(|(t,_)| t != text)`（会删掉重复消息的所有副本）。
- `unqueue`（`842-852`）：从后往前找"最新"匹配；若 `_steer.is_some() && images.is_empty()` 返回 `false`
  （可能已被传输层拿走）。
- `take_pending(limit)`（`854-859`）：`drain(..limit)`，保持投递顺序。

`run_turn` 的消费点在 `1678-1681`（`take_pending()` 后 journal `queued=true`）；`steered()` 的 journal 是
`queued=true, steered=true`（`839`）。两种来源在 `journal.jsonl` 里**字段不同**，这是回放/审计的区分依据。

### 1.7 bash 执行：`tokio::process` 的八个注意点

对照 `tool_bash`（`agent.py:1475-1555`）。

1. **进程组**：`start_new_session=True`（`1504`）→ Unix 用 `pre_exec(|| { libc::setsid(); Ok(()) })`
   或用 `Command::process_group(0)`（Rust 1.64+）。两者都能让 `kill(-pid)` 命中整棵子树；`setsid` 更接近原版
   （还脱离控制终端）。Windows 必须换 Job Object（`AssignProcessToJobObject` + `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）
   或 `taskkill /T /F`（`05-plan.md` M9 已列为高危项）。
2. **stdout/stderr 合并到同一文件**（`1503` `stdout=f, stderr=STDOUT`）：**不要**用 `Stdio::piped()` 再读。
   原因：原版把 fd 直接给子进程（`1503`），pipe 缓冲区写满会死锁；Rust 若 `piped()` 后单线程先读 stdout 再读
   stderr 也会死锁。正确做法是 `f.try_clone()` 两次分别给 `stdout`/`stderr`——`try_clone` 是 `dup(2)`，共享
   文件偏移，等价于原版"两个 fd 指向同一 offset"。
3. **写头用同一个 fd**：先 `f.write_all(format!("$ {cmd}\n").as_bytes())` + `flush`（`1499-1501`），**再**
   `try_clone` 给子进程。若改成"先 spawn 再 reopen 写头"，头会被追加到子进程输出之后（offset 竞争）。
4. **超时**：`tokio::time::timeout(timeout, child.wait())`；超时 → `killpg` → **再** `child.wait().await` 回收。
   原版 `TimeoutExpired` 分支（`1523-1529`）就是这么做的，`rc = p.wait()` 拿到 -9。Rust 里 `timeout` 已经 drop
   了 `wait()` 的 future，但 `Child::wait` 可重复调用（幂等），所以超时分支里再 `wait()` 是合法且必需的。
5. **取消**：`select!` 三个分支（`child.wait()` / `cancel.cancelled()` / `sleep(timeout)`）。必须**区分**
   超时与取消：超时 → `killed = true`，返回 `[killed after {timeout}s timeout]`（`1554`）；取消 → `killpg` 后
   **继续走 `check_cancel()` 抛 `Cancelled`**（`1533`），不返回任何文本。
6. **`out_path` 的 turn 必须是 `turn += 1` 之后的**：`out_path`（`1472-1473`）读 `meta["turn"]`，而 `run_turn`
   在 `1682` 已递增，工具执行在 `1793+`。Rust 若在循环顶部就预生成路径，文件名会整体小 1。
   格式：`t{turn:03d}_c{k}.txt`，`k` 是 `calls` 的 1-based 序号，不填充（`1544`/`1793`）。
7. **回读是两级截断**：文件级 >4 MB 时前 2 MB + 省略语 + 后 2 MB（`1540-1547`，按**字节**）；模型级
   `truncate_middle`（`1553`，按**字符**，默认 40000）。两级阈值不同、单位不同，别合并（规格 §3.3）。
   Rust 必须用 `chars()` 切，不能用 `&s[..n]`。
8. **尾注与正文拼装**（`1555`）：`(shown.trim_end_matches('\n') + "\n" if shown.trim() else "") + tail`。
   `shown` 全空白时**不**产生正文；`tail` 无前导空格/换行。`rc` 是真实退出码（即使 `killed`，通常是 -9）。

伪代码（Unix）：

```rust
async fn tool_bash(&mut self, args: &Value, k: usize) -> Result<String, Cancelled> {
    while !self.control.gate_ready() { self.check_cancel()?; tokio::time::sleep(Duration::from_millis(200)).await; }
    let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let timeout = parse_timeout(args, &self.cfg)?;              // 1480-1487 两条错误文案逐字
    let cwd = self.cfg.workdir_or("/app"); fs::create_dir_all(&cwd)?;
    let outfile = self.out_path(k);
    let env = shellenv::filter_env(&std::env::vars().collect(), &self.cfg.shell_environment_policy);
    // env["FREEHAND_SESSION"] 在过滤之后注入 (1492)
    let mut f = File::create(&outfile)?;
    f.write_all(format!("$ {cmd}\n").as_bytes())?; f.flush()?;
    let mut c = Command::new(shell());
    c.args(["-lc", &cmd]).current_dir(&cwd).stdin(Stdio::null())
     .stdout(Stdio::from(f.try_clone()?)).stderr(Stdio::from(f.try_clone()?))
     .env_clear().envs(env);
    unsafe { c.pre_exec(|| { libc::setsid(); Ok(()) }); }
    let mut child = c.spawn()?;
    let pgid = child.id().unwrap() as i32;
    self.control.register_proc(pgid);
    let tok = self.control.token();
    let killed = tokio::select! {
        st = child.wait() => { let _ = st?; false }
        _ = tok.cancelled() => { killpg(pgid); let _ = child.wait().await; true }
        _ = tokio::time::sleep(timeout) => { killpg(pgid); let _ = child.wait().await; true }
    };
    self.control.clear_proc();
    if killed && tok.is_cancelled() { return Err(Cancelled); }  // 1533：取消优先，输出不返回
    // 1540-1555：回读两级、剥 "$ cmd\n" 头、journal tool_result、truncate_middle、尾注
}
```

`killpg` 必须忽略 `ESRCH`/`EPERM`：

```rust
unsafe { libc::kill(-pgid, libc::SIGKILL); } // 返回值忽略，不要 unwrap
```

### 1.8 session lock（跨进程，不是跨线程）

`_session_lock`（`1557-1572`）：`lock` 文件在 `state_dir`，`flock(LOCK_EX|LOCK_NB)`，冲突抛
`SessionBusy("session {name} is already running in another Freehand process")`。Rust：

- Unix：`libc::flock` 或 `fs2::FileExt::try_lock_exclusive`（语义一致）。
- Windows：`fcntl is None` → **原版直接跳过**（`1560-1562`）。Rust 若用 `LockFileEx` 加锁是**行为扩张**，
  必须显式决策并写进 CHANGELOG（`05-plan.md` M9 已将"会话锁"标为"语义变化"）。
- 锁文件用 `OpenOptions::new().create(true).append(true)` 打开（`a+`），不要 truncate。

### 1.9 `progress.rs`（52 行）的 Rust 形态

`Reminder` 是**每 turn 一份**、**每轮查询**的纯状态机（`1667` 创建，`1687` `note()`，`1784-1785` `observe(reply)`）。

```rust
pub struct Reminder { clock: Clock, since: Instant, silent: u32, sent: u32 }
```

- 时钟必须可注入：`Clock = Arc<dyn Fn() -> Instant + Send + Sync>`（Python 用 `time.monotonic` 可被
  monkeypatch，`progress.py:31`；测试 `test_progress_updates.py:15-21` 就是这么注入的）。Rust 用 `Instant`
  对应 `time.monotonic`，**不要**用 `SystemTime`（NTP 跳变会误触发/漏触发）。
- `observe`：`text.trim()` 非空 → `since = now; silent = 0; sent = 0`；否则 `silent += 1`（`36-41`）。
  注意"三个一起重置"：`sent` 也归零（`39`），所以拿到实质回复后可以再连发 3 条。
- `note()`：`silent == 0 || sent >= 3` → None；`silent < 5 && elapsed < 60s` → None；否则 `sent += 1`，
  **从此刻重新计时并清 `silent`**（`48-51`，注释：避免时间型提醒堆积）。
- `PROMPT`（`7-17`）**以 `"\n## Progress updates\n"` 开头、以 `"\n"` 结尾**（三引号首行与末行各一个换行），
  只由 `load_prompt` 在 `cfg.progress_updates is True` 时追加（`agent.py:916-917`）。`REMINDER`（`18-21`）
  必须**内部拼接后**逐字一致（规格 §10 给了单行全文）。
- `note()` 的触发点走 `append_note`（`agent.py:1690`），**直接进 provider**，不经过 `notes` 队列，随后
  `journal("progress_reminder", count=progress.sent)` + `save_transcript()`（`1691-1692`）。这三步的顺序不能换
  （见 §2.2）。

### 1.10 `shellenv.rs`（43 行）

`filter_env`（`shellenv.py:16-43`）是纯函数，放 `freehand-core`，夹具可 100% 覆盖。

- 顺序固定：`inherit` 选择 → `exclude` → `include_only` → `set`（`24-42`）。`set` 最后，所以能把被排除的键加回来。
- **默认不排除任何键**：`ignore_defaults = policy.get("ignore_default_excludes", True)`，只有 `is False`
  才启用 `DEFAULT_ENV_EXCLUDES`（`31-32`）。Rust 里 `unwrap_or(true)` 写反就是"所有 API key 都被吞"的
  静默破坏。
- 匹配语义：两边 `.upper()` 后 `fnmatchcase`（`36`/`39`）→ 实际大小写不敏感。Rust 需要**字符串 glob**
  （`*`、`?`、`[seq]`），不能用 `Path::matches`（它按路径段、`/` 特殊），也不能直接用 `glob::Pattern`
  的默认（`Pattern::matches` 对 `[` 的处理与 fnmatch 基本一致，但 `*` 匹配 `/`——这里没有 `/` 语义问题，
  可用；仍建议写 30 行专用匹配器以便逐例对账）。
- `exclude`/`include_only` 的非字符串元素**静默丢弃**（`33`/`37` 的 `isinstance(p, str)`）；`set` 的键必须
  `str` 且值非 `None`，值用 `str()`（`40-42`）——`0`→`"0"`，`False`→`"False"`。
- `FREEHAND_SESSION` 在**过滤之后**无条件写入（`agent.py:1492`），所以 `inherit=none` 也有它。Rust 顺序
  写反，子进程里 `$FREEHAND_SESSION` 就会消失，模型的 `bash` 就找不到自己的 transcript。

---

## 2. 状态与持久化时序

### 2.1 五个落盘原语的准确语义

| 原语 | 行号 | 语义要点 |
|---|---|---|
| `write_json(path, data)` | `336-341` | `json.dumps(data, indent=1, ensure_ascii=False) + "\n"`；写 `path.with_suffix(suffix + ".tmp")`（即 `transcript.json.tmp`）后 `os.replace` 原子替换；**返回写入的字节**。sha/长度都算这串字节，不是逻辑值 |
| `save_transcript(good=true)` | `988-997` | ① `meta["transcript_edit_pending"] = edited_pending`（内存）② `raw = write_json(...)` ③ `saved_bytes = len(raw)` ④ `transcript_sha = sha256(raw)` ⑤ `saved_len = len(items)` ⑥ `meta["transcript_sha"] = transcript_sha` ⑦ **若 `good && !edited_pending`**：`copyfile(transcript.json → state_dir/transcript.last_good.json)` |
| `save_meta()` | `1059-1061` | ① `meta["elapsed_s"] = round(now - t0, 1)` ② `write_json(state_dir/meta.json, meta)`。**只写 meta.json，不碰 transcript** |
| `load_transcript_if_edited(when)` | `999-1040` | 读盘 → `sha(raw) == transcript_sha` 则 return → `tail = items[saved_len..]` → 解析失败则 `notes.push(告警)` + `transcript_sha = sha(raw)` + return（不改 items/edited_pending）→ 成功：`items = disk_items + tail`、`transcript_sha = sha(raw)`、`edited_pending = true`、`meta.transcript_edits += 1`、note、`context_est` 重估、journal `transcript_edit` |
| `load_state()` | `1063-1081` | `meta.update(disk)` 浅合并 → `edited_pending = meta["transcript_edit_pending"]` → 读 transcript（坏则用 last_good 且 `transcript_sha = ""`）→ `saved_len = len(items)` |

两个容易忽略的点：

- `save_transcript` 第 ① 步在**写文件之前**改 `meta`。若 `write_json` 抛（磁盘满），内存 meta 已变、磁盘没变。
  这是原版行为，Rust **照抄**（不要"优化成成功后再生效"），否则异常路径的 meta 内容会与原版不同。
- `save_meta` 会写**整个 meta**，包括上一轮 `save_transcript` 填进去的 `transcript_sha`。所以 `save_transcript`
  **必须**先于 `save_meta`（§2.2 的故障 2）。

### 2.2 序列 A：`run_turn` 一轮收尾（`1807-1826`）

精确顺序（这是全文最不能动的地方）：

```
for call in calls:                       # 1793-1819，串行、按序
    tool_calls += 1                      # 1802
    journal("tool_call", ...)            # 1803
    observe("tool_start", output=out_path(k))   # 1805-1806
    result = tool_bash(...) / "unknown tool" / 异常兜底文案   # 1807-1817
    items.push(provider.tool_result(call_id, text))           # 1818
    observe("tool_end", ...)             # 1819
load_transcript_if_edited("mid-turn")    # 1820  ★ 先采纳编辑
flush_notes()                            # 1821  ★ 再把 notes 变成 provider 消息
if cfg.status_line: append_note(status_line())   # 1822-1823
save_transcript()                        # 1824  ★ 写 transcript → 更新 sha/len → 复制 last_good
save_meta()                              # 1825  ★ 写 meta（含刚更新的 sha）
log(status_line()[10:] + " | ...")       # 1826
if calls.is_empty() && status != "incomplete": return done/replied    # 1828-1829
```

**换上一步/下一步的具体故障**：

1. `save_transcript()` 挪到 `flush_notes()` / `append_note(status_line)` **之前**：
   磁盘 transcript 缺少本轮 notes 与状态行，但内存有、`transcript_sha` 却是缺 note 版本的 hash。下一轮
   `load_transcript_if_edited` 读到 `sha(bytes) == transcript_sha` → **判定"无编辑"直接 return**。于是内存比
   磁盘多两条 item 而 sha 指向磁盘版本；此时若进程被杀，磁盘缺 note/状态行，resume 后模型看不到"transcript
   被编辑过""用户打断过"这类告警（`1016`/`1655`/`1711` 的 note 全走同一条 `notes → append_note` 路），
   相当于**告警静默丢失**。源码注释 `1821` 写的就是 "so transcript.json is exactly what the next call sends"。
2. `save_meta()` 挪到 `save_transcript()` **之前**：先落盘的 `meta.transcript_sha` 是上一轮的旧值（或 `""`），
   而磁盘 transcript 已是新字节。进程重启后 `sync()`（`1046-1057`）比较"磁盘 meta 的 sha"与"磁盘 transcript
   的 sha"→ 不等 → 把**自己刚写的** transcript 当用户编辑采纳：多一条
   `[harness] loaded your edited transcript.json (N -> M items)`、`transcript_edits` 虚增、`edited_pending=true`
   → 下一次 400 会走"回滚 last_good"分支（`1708-1716`），把合法内容回滚掉。
3. `copyfile → last_good` 挪到 `write_json` 之前，或从内存 `items` 而不是磁盘文件复制：`last_good` 变成
   **上一版**。401/400 回滚（`1708-1716`）恢复的是更早的上下文，用户最近一轮编辑被吃两次。`997` 明确是
   `copyfile(h/"transcript.json", ...)`（从**已原子替换后的磁盘文件**复制），顺序也在 sha/len 更新之后。
4. `append_note(status_line())` 与 `flush_notes()` 互换：`flush_notes` 会把 `notes` 里所有积压（config 错误、
   编辑告警、图片剥除告警）**合并成一条**并**清空**（`950-953`）。若状态行先进 provider、notes 后进，provider
   消息次序变成"状态行 → 告警"，而模型看到的对话顺序里状态行本该在告警**之后**（它在 `1822-1823`，是最后一
   个）。次序差异会改变模型对"当前轮状态"的定位（provider 按消息顺序解释 developer/user 文本）。

### 2.3 序列 B：headless 首轮与 finish（`1604-1619` / `1583-1591`）

```
with _session_lock():
    resumed = start()                    # 1595-1602
    if !resumed:
        items = [provider.user(task.md 全文 或 "No task given.")]   # 1609-1611
        save_transcript()                # 1612  ★ 首条消息 + last_good 基线
        log("start: model=... effort=... api=...")                  # 1613-1614
    else:
        log("resumed at turn {turn} ({len(items)} items)")          # 1616
    status, summary = run_turn(interactive=false)                    # 1617
    finish(status, summary)              # 1618
    return 1 if status in ("error","stopped_usage_limit") else 0     # 1619
```

`finish()` 内部（`1583-1591`）：

```
meta["status"] = status            # 内存
meta["finish_summary"] = summary   # 内存
(log_dir/"result.md").write_text(f"# {status}\n\n{summary}\n")
journal("finish", status, summary[:2000])
save_transcript()                  # 1588  最后一次 transcript 写 + last_good
save_meta()                        # 1589  把 status/finish_summary 落盘
log("finished: {status} after {turn} turns, {cost 或 'cost unknown'}")
```

顺序不可换的后果：

- `result.md` 在 `save_*` **之前**：若 `result.md` 写失败，异常冒泡到 `main()`，走 crash 路径（`1838-1849`），
  此时磁盘 meta 仍是 `running`、transcript 停在最后一次 `save_transcript`。反过来（先 save 再写 result.md）
  会出现"transcript 与 meta 都显示 done，但没有 result.md"的半完成态，而 `result.md` 是 Harbor/CLI 判断
  任务产出的关键文件（`01-alignment.md` §5 第 7 条）。
- `save_transcript` 在 `save_meta` 前：同 §2.2 故障 2。`finish` 里 `status/finish_summary` 是在内存改的，
  只有 `save_meta` 会落盘；`save_transcript` 不改这两个键，但会改 `transcript_sha`/`edit_pending`。
- 首轮的 `save_transcript()`（`1612`）若省略：`meta.json`/`transcript.json` 都不存在，第一次 401/400 回滚
  （`1708` 要求 `transcript.last_good.json` 存在）**无基线可回**；且 `load_state()` 在重启时返回 `false`，
  会重新读 `task.md` 把首条消息再插一遍（对 headless 是幂等无害，对交互式就是重复消息）。

### 2.4 序列 C：`submit()`（`1628-1649`）

```
with _session_lock():
    if clear_cancel: reset_cancel()            # 1633-1634
    _check_cancel()                            # 1635
    sync()                                     # 1636  ★ 先同步另一进程的保存
    load_transcript_if_edited("between turns") # 1637  ★ 再采纳人工编辑
    flush_notes()                              # 1638  ★ 用户消息之前的 notes 先落地
    items.append(provider.user([text, *images]))   # 1639
    journal("user", text, images=len(images))     # 1640
    meta["status"] = "running"                    # 1641  仅内存
    save_transcript()                             # 1642
    status, summary = run_turn(interactive=true)  # 1643
    meta["status"] = "idle" | status              # 1644-1645  仅内存
    meta["finish_summary"] = ...                  # 1645
    if status == "error": journal("turn_end", ...) # 1646-1647
    save_meta()                                   # 1648  ★ 到这里才把 status 落盘
```

- `sync()` 必须在 `load_transcript_if_edited` **之前**（规格 §2.4 已解释：hash 语义让两种情况收敛）。
- `flush_notes` 必须在 append 用户消息**之前**：否则 provider 消息次序成了"用户消息 → 旧告警"，而原版
  用户消息永远在旧 note 之后（`1638` 在 `1639` 之上，且 `1638` 会把 `notes` 清空）。
- `meta["status"]="running"` 是**内存**写（`1641`），`save_transcript()`（`1642`）**不写 meta.json**，
  `save_meta()` 在 `1648`。所以整个 turn 运行期间，磁盘上的 `meta.json.status` 是**上一次**的值。这个窗口
  是可观察事实，Harbor 轮询与 Web 面板都吃这个窗口（§4.4）。

### 2.5 序列 D：`compact_context` 的 `finally`（`1378-1469`）

摘要成功后：

```
load_transcript_if_edited()                    # 1452  ★ 并发编辑必须胜过旧摘要
if transcript_sha != original_sha: 失败返回     # 1453-1455
archive = out_dir/"compaction-{turn:04d}-{uuid8}.json"   # 1456  ★ 写原始 items
trace.edit(...); items = replacement; request_ends = []  # 1458-1460
meta.pop("compaction_usage", None)             # 1461
context_est = context_tokens(self)             # 1462
edited_pending = true                          # 1463  ★ replacement 尚未被 API 接受
save_transcript(); save_meta()                 # 1464-1465
compaction_event("compaction", ...)            # 1466-1468
```

`finally`（`1440-1444`）在**任何**路径（成功、失败、`Cancelled` 重抛）都执行：

```
_compacting = false; _summary_request = None
meta["last_context_tokens"], context_est = last_context, context_est   # 恢复真实上下文计数
save_meta()                                    # 1444  ★ 无论成功失败都落盘
```

- 摘要调用会 `account()`（`1422`），把 `last_context_tokens` 改成摘要请求的输入量；`finally` 必须**恢复**，
  否则状态行里的 context 会在压缩后突然变成摘要请求的大小。
- `finally` 里的 `save_meta()` 在**成功路径的替换决策之前**。Rust 若把这次 `save_meta` 合并进成功分支，
  压缩失败时"恢复后的 last_context_tokens"就不会落盘，进程重启后状态行数值错。

### 2.6 序列 E：`interrupted()`（`1651-1660`）与 crash（`1832-1850`）

```
for call_id in provider.open_calls(items): items.append(tool_result(call_id, "[interrupted by the user before this finished]"))
notes.append("[harness] the user interrupted your previous turn.")
journal("interrupt")
meta["status"] = "idle"
_cancel.clear()
save_transcript(); save_meta()
```

顺序要点：补 tool_result **先于** `save_transcript`（否则磁盘上留悬空 call，下一次请求 400）；`_cancel.clear()`
在 save **之前**（不影响落盘内容，但影响随后立即重试的可见性）；`turn` 不递增、`edited_pending` 不动。

crash 路径见 §1.4：`save_transcript(good=False)` 是**唯一**使用 `good=false` 的地方（`1845`），且它**必须**
在 `save_meta` 之前（`save_meta` 会记录 `transcript_sha`，若先记录再写 transcript，磁盘 sha 与文件不符）。

### 2.7 谁在什么时候真正落盘（对轮询方的可见性）

| 时刻 | transcript.json | meta.json | last_good |
|---|---|---|---|
| `Agent::new`（`699-754`） | 不存在 | 不存在 | 不存在 |
| `run()` 未 resume | 写（首条消息） | **不写** | 写 |
| `run_turn` 每轮收尾（`1824-1825`） | 写 | 写 | 写（若 good 且未编辑） |
| `submit()` 开始（`1642`） | 写 | **不写**（`status=running` 仅在内存） | 写 |
| `submit()` 结束（`1648`） | 不写 | 写 | — |
| `finish()`（`1588-1589`） | 写 | 写 | 写 |
| crash（`1845-1846`） | 写（`good=false`） | 写 | **不写** |

推论（Harbor 与 Web 都依赖它）：**任务刚开始运行时，`meta.json` 可能根本不存在**。`harbor._refresh`
（`harbor.py:219-222`）对 `cat` 失败是静默 return，所以基准早期拿不到 token/cost 是正常现象，不是 bug。

---

## 3. 验证方案

### 3.1 两层假 provider

| 层 | 形态 | 用途 | 参考 |
|---|---|---|---|
| 进程内 `StubProvider` | 直接实现 provider trait，脚本是 `Vec<Resp>` | 单测 `run_turn` 的分支（空回复、拒答、400 恢复、incomplete、max_turns/cost） | 对应 Python 测试里 `agent.provider` 直接替换的用法（`test_progress_updates.py:75` 替换 `credentials`，`test_runtime.py:384` 替换 `tool_bash`） |
| 真 HTTP 假服务器 | `TcpListener` 上跑最小 HTTP/1.1，脚本化 Responses/Chat/Anthropic 字节 | 端到端 headless、SSE/非流式、断流、429、连接拒绝 | Python 侧 `FakeResponses`（`fakes.py:69-111`）、`FakeAnthropic`/`FakeChat`（`fake_providers.py:61-164`） |

**脚本格式必须两侧共用**（`01-alignment.md` §7）：每个请求消费一条 `Vec<output item>`；条目可以是
callable（拿请求体返回条目）、`("error", status, payload)`、`("cut", items)`。Rust 侧不要自创第二种格式，
否则 L3 对账无法复用同一份夹具。

端到端测试的会话目录按容器布局造（`fakes.py:124-136`）：

```
<tmp>/session/{src/, prompt.md, task.md, config.json}
<tmp>/work/            ← cfg.workdir
config.json: { api_base: <假服务器 url>, model: "fake", workdir, bash_timeout_s: 20,
               api_key_env: null, pricing_per_token: {input:1e-5, cached_input:1e-6, output:5e-5} }
```

`pricing_per_token` 必须设（`fakes.py:132-133`），否则未知模型 → `cost_known=False` → 状态行没有成本段，
断言会假失败。

**不要**在测试里调真实 API（`01-alignment.md` §6 硬性规则）。

### 3.2 场景脚本（每个都给 Python 侧的等价测试做对照）

| # | 场景 | 假服务器脚本 | Python 对照 | Rust 断言重点 |
|---|---|---|---|---|
| S1 | happy path：bash 写文件 → 最终回复 | `[[say, call("bash",1,{command:"echo hello > hello.txt && cat hello.txt"})], [say("hello.txt written")]]` | `test_runtime.py:48-79` | rc=0、transcript 字节、status 行、result.md、meta 计数 |
| S2 | 无 tool call 立即结束 | `[[say("all done")], [say("never asked")]]` | `test_runtime.py:399-407` | 只发 2 个请求、status=done、summary 正确 |
| S3 | bash 中途改 transcript（编辑采纳 + tail） | `[[call("bash",1,{command: 改transcript脚本})], [say("seen")]]` | `test_runtime.py:345-359`、`498-533` | `transcript_edits=1`、tail 追加在编辑项之后、journal `transcript_edit` 的 `bytes_before/after` |
| S4 | 400 拒绝编辑 → 回滚 last_good | 第一个请求返回 `400` + body；第二个正常 | `test_runtime.py:251-291` | `transcript_revert` journal、items 回到 last_good、note 文案 |
| S5 | 连续 3 次空回复 | `[[], [], [], [say("should not reach")]]` | `test_empty_replies.py` | status=error、文案逐字、`({}/2)` 日志、退出码 1 |
| S6 | `max_turns=1` / `max_cost_usd` 极小 | 每个请求都调用 tool | — | 递增前判断（`1671`/`1673`）、summary 文案 |
| S7 | bash 超时 | `[[call("bash",1,{command:"sleep 30; echo late", timeout_s:1})], [say("ok")]]` | `test_runtime.py:334-342` | `[killed after 1s timeout]`、`journal.tool_result.killed=true`、pgid 无残留 |
| S8 | 崩溃后 resume + 悬空 call 修复 | 第一次调用让 `tool_bash` 抛 `KeyboardInterrupt` | `test_runtime.py:378-396` | `repair_tool_pairs` 的 `NO_RESULT` 文案、note、第二次请求合法 |
| S9 | incomplete 不结束 | 第一个 `status="incomplete"`，第二个 `completed` | `test_runtime.py:410-436` | 收到 `[harness] the model response was cut off:` note、继续调用 |
| S10 | 流中断 → 重试 | 服务端发一半 SSE 后 `shutdown(SHUT_RDWR)` | `test_retry.py` 系列 | `observe("retry", layer=...)`、最终成功或 `ModelError` |

### 3.3 逐项断言清单

**(a) `transcript.json` 字节**

```rust
let bytes = fs::read(h.join("transcript.json"))?;
// 1. 必须能被自己的序列化器复现（同一个 items 再序列化一次 == 磁盘字节）
assert_eq!(bytes, serialize_transcript(&items));
// 2. 尾随换行恰好一个，缩进恰好 1 个空格
assert!(bytes.ends_with(b"\n") && !bytes.ends_with(b"\n\n"));
assert!(bytes.windows(3).any(|w| w == b"\n \""));   // 不是 tab、不是两空格
// 3. sha 对应这段字节，而不是逻辑值
assert_eq!(meta.transcript_sha, sha256_hex(&bytes));
// 4. 非 ASCII 原样（ensure_ascii=False）
assert!(bytes.windows("中文".len()).any(|w| w == "中文".as_bytes()));
```

比"自己复现"更强的做法：`gen_fixtures.py` 导出 `{"items": ..., "expected_bytes": "<base64>"}`，
Rust 测试对 `expected_bytes` 逐字节比对。**必须包含浮点用例**：`1e16`、`1e-05`、`0.1`、`1.0`、`-0.0`
（Python `json.dumps` 输出 `1e+16`、`1e-05`，serde_json 输出 `1e16`、`1e-5`——这是真实分歧，见 §5 第 1 点）。

**(b) `result.md`**

```rust
assert_eq!(fs::read_to_string(h.join("log/result.md"))?, format!("# {status}\n\n{summary}\n"));
```

`status` 是枚举的字符串值（`done`/`error`/...），`summary` 是原样（含尾部换行？`summary` 不带尾换行，
`write_text` 的 `f"# {status}\n\n{summary}\n"` 只补一个）。断言时**不要 trim**。

**(c) `journal.jsonl` 结构**

```rust
let recs: Vec<Value> = fs::read_to_string(h.join("log/journal.jsonl"))?
    .lines().map(|l| serde_json::from_str(l).unwrap()).collect();
// 1. 每行都是对象，字段齐 ts/turn/kind
// 2. kind 序列（S1）：
assert_eq!(kinds, ["user", "model_call", "tool_call", "tool_result", "assistant",
                   "tool_result_repair"?..., "model_call", "finish"]);  // 以实际脚本为准
// 3. 关键字段
let tr = find(&recs, "tool_result");
assert_eq!(tr["tool"], "bash");
assert_eq!(tr["exit_code"], 0);
assert_eq!(tr["killed"], false);
assert_eq!(tr["chars"], ...);                 // 字符数，不是字节
assert!(tr["output"].as_str().unwrap().ends_with("t001_c1.txt"));
assert!(recs.iter().all(|r| r["ts"].is_f64() && r["turn"].is_i64()));
```

`ts` 是 wall clock round 到毫秒（`880-883`），快照对账时必须替换成占位符（`01-alignment.md` §4）。

**(d) status line**

用固定 `meta` 快照 + 固定时钟调纯函数（放 `freehand-core`）：

```rust
let got = status_line(&meta, &cfg, elapsed_s);
assert_eq!(got, "[harness] turn 7 | context 52,301 / 400,000 tokens | total in 128,904 \
                 (cached 96,000) out 8,442 | $0.37 | 12.4 min elapsed");
// cost_known=false：
assert_eq!(got, "[harness] turn 1 | context 1,000 tokens | total in 1,000 (cached 900) out 50 | 0.0 min elapsed");
```

必须覆盖：无 `context_window`、有 `context_window`、`cost_known=false`（整段省略，连前面的 `" | "` 一起少）、
千分位负数、`.2f` 的 `$0.0`（`test_runtime.py:68` 断言的就是 `$0.0`）。

**(e) meta 计数**

```rust
assert_eq!(meta.turn, 2);              // 两轮模型调用 → turn=2（1682 每轮 +1）
assert_eq!(meta.model_calls, 2);
assert_eq!(meta.bash_calls, 1);        // 取消路径不计（1551 在 check_cancel 之后）
assert_eq!(meta.tool_calls, 1);        // 在结果计算之后、执行之前 +1（1802）
assert_eq!(meta.status, "done");
assert_eq!(meta.finish_summary, "hello.txt written");
assert!(meta.cost_known);
assert!((meta.cost_usd - expected).abs() < 1e-9);   // 每轮 round 6 位（1363），可精确比
assert_eq!(meta.transcript_sha, sha256_hex(&transcript_bytes));
```

`cost_usd` 的精确值可从扁平价手算（S1：`2*((100*1e-5 + 900*1e-6) + 50*5e-5)` 量级，见 `test_runtime.py:79`），
但更稳的做法是 fixture 由 Python 侧算好。

### 3.4 取消 / 超时 / 断线的注入手法

**取消（最容易被写成 flaky 的一项）**

- 注入点选"第一个 tool 开始执行后"：用 `observer` 收到 `tool_start` 时调 `cancel()`（等价于 UI 点停止）。
  Rust 测试里 `observer` 是 `Fn`，内部持 `Arc<Control>` 即可。
- 断言三件事：
  1. `run()` 返回 1，`meta.crashes == 1`，`last_error.txt` 含 `Cancelled`（**headless 取消=crash**，§1.4）；
  2. 磁盘 `transcript.json` 的最后一个 item **是** `function_call_output` 之外的内容（即被取消的 tool **没有**
     产生 result）——`items.push(tool_result)` 在 `1818`，取消在 `1813-1814` 重抛，所以确实没有；
  3. 被取消的 bash **不计** `bash_calls`（`1551` 在 `1533` 的 `_check_cancel` 之后）。
- 另加一条"取消打断退避睡眠"：把 `sleep` 的注入点做成可替换（`test_retry.py:96-103` 就是
  `agent._sleep = lambda s: (agent.cancel(), Agent._sleep(agent, s))`），断言抛 `Cancelled` 且只发了一次请求。
- "取消优先于并发失败"：cancel 后立即返回 `StreamFailure`，必须抛 `Cancelled`（`test_retry.py:114-124`）。
- 取消**不可复原**：`reset_cancel()` 之后同一 token 必须重新可用（Python 是 Event.clear，Rust 必须换 token，§1.5）。

**bash 超时**

- 用 `sleep 30; echo late` + `timeout_s=1`，断言结果文本以 `[killed after 1s timeout]` 结尾（`1554`）。
- **残留检查**：记下 `pgid`（子进程 pid），驱动结束后 `kill(-pgid, 0)` 应返回 `ESRCH`。这是"是否真的杀了
  进程组"的唯一可靠证据，比字符串断言强。
- 取消路径同样做残留检查（否则孤儿进程会拖垮 CI）。

**延迟注入（测 `_response_started` 前后两个取消分支）**

- header 前延迟：假服务器 `accept()` 后 `sleep(2s)` 再写响应。此时 `_response_started == false`，取消应走
  `_abort`（`providers.py:510-516`）立刻返回，而不是等 2 秒。断言"取消到返回 < 500ms"。
- header 后延迟：写完 header + 半截 SSE 后 `sleep`。此时 `_response_started == true`，取消应走
  `resp` 的 socket shutdown（`agent.py:806-813`）。

**断流**

- 服务端发半截 SSE 后 `shutdown(SHUT_RDWR)`。Responses 侧缺 `response.completed` 必须报 `StreamInterrupted`
  （`01-alignment.md` §5 第 5 条）；随后进流层预算（`stream_max_retries`），耗尽后 `ModelError`。
- 断网（`connection_failure`）要另测：注入 `ENETUNREACH` 类错误（不是 `TimeoutError`），断言无限重连 +
  等待序列 `5,10,20,40,60,60...`（`1299-1304`），且 `_backoff` 的 `retry_budget_s` 能把它截断。
- 连接拒绝（`refused_here`）要测"第 3 次即放弃"（`LOCAL_REFUSED_TRIES`，`1169`）与那句长文案
  （`1185-1188`）。

### 3.5 差分对账（接入既有 L1–L4）

```bash
cargo test -p freehand-agent                  # S1–S10 + 单元
python tools/gen_fixtures.py --check            # 上游未变
```

- M3 门槛（`01-alignment.md` §6）：假 provider 跑通完整 headless，`result.md`/`transcript.json`/`journal.jsonl`
  与 Python 版**结构一致**。
- "结构一致"的操作定义：两侧跑同一脚本，把可变字段归一化后比文件树：
  - `ts`、`t0`、`elapsed_s`、`model_latency_s`、`session_id`、`uuid` → 占位符；
  - 绝对路径 → `<ROOT>`；
  - 浮点 → 按 `repr` 精度比较（`01-alignment.md` §2）；
  - 然后 `transcript.json` 与 `result.md` **逐字节**、`journal.jsonl` 逐行逐字段、`meta.json` 逐键。
- 新增夹具建议：`progress_reminder.json`（`Reminder` 在固定时钟下的 `note()` 序列）、
  `shellenv.json`（`filter_env` 20 组策略 × 环境）、`status_line.json`（6 组 meta 快照）、
  `harbor_config.json`（`_config()` 在 `model_name` + `overrides` 组合下的最终 cfg）。

### 3.6 明确不测（避免假失败）

- 真实网络、真实模型。
- `retry_delay` 的抖动（只断言 `0.2*2^min(attempt,32)` 骨架与 `[0.9,1.1]` 区间，`agent.py:657-658`）。
- SSE 事件时序（单线程回放，不测并发，`01-alignment.md` §4）。
- `--wait` 类交互行为（属界面层）。

---

## 4. harbor 集成（现有文档只有一句话，这里补全）

### 4.1 角色与调用链

`harbor.py` 是**基准测试适配器**，不是运行时的一部分：整个 Freehand runtime 跑在任务容器里，宿主侧只做
"上传会话目录 → 启动 `src/run.sh` → 轮询 `.state/meta.json` → 下载会话目录"（`harbor.py:1-9` 文件头注释）。

```
harbor run -p tasks/<task> -a freehand.integrations.harbor:FreehandAgent -m gpt-6-astra \
    --ak reasoning_effort=high --ak api_base=http://<proxy>/v1
```

| 阶段 | 方法 | 行号 | 做什么 |
|---|---|---|---|
| 构造 | `__init__` | `57-66` | `**kwargs`（即 `--ak` 键值）存进 `self.overrides`；`session_root` pop 出来当根（默认 `/freehand`） |
| 配置 | `_config` | `76-95` | 见 §4.2；**每次 `run()` 都重新从 `agent.py` 的 `DEFAULT_CONFIG` 深拷贝** |
| 准备 | `setup` | `131-145` | `id -un` 取用户；`_pick_root` 选可写根；没有 `python3` 就装（`_PY_BOOTSTRAP:99-109`） |
| 执行 | `run` | `147-208` | 暂存上传（`docker cp` 会保留 host uid/mode，所以先落到 `{root}.stage` 再 `cp` 进 `{root}`，`164-186`）；启动 `bash {root}/src/run.sh`（`196`）；`_poll_meta` 每 60s 刷新（`211-217`）；结束下载 `{root}` 到 `logs_dir/harness`（`206`） |
| 回填 | `_refresh` | `219-232` | 读 `{root}/.state/meta.json`，把 `input_tokens`/`cached_tokens`/`output_tokens`/`cost_usd` 写进 `AgentContext`（`227-230`），全部 meta 放进 `ctx.metadata`（`231`） |

`run.sh`（`run.sh:1-6`）：`H="${FREEHAND_SESSION:-/freehand}"`、`cd "$H"`、`mkdir -p log .state`、
`exec python3 src/agent.py 2>> log/stderr.log`。**注意 `2>>` 追加到 `log/stderr.log`**，与 `harness.log` 是两份文件。

### 4.2 扁平定价：位置、值、启用条件

唯一注入点：`harbor.py:87`

```python
# ...and flat prices, so the cost in the model's status line matches the benchmark records.
cfg.update(pricing_per_token={"input": 1e-5, "cached_input": 1e-6, "output": 5e-5})
```

- **启用条件**：只有走 Harbor adapter（`harbor run -a freehand.integrations.harbor:FreehandAgent`）时。
  普通会话、测试、CLI、Web 都不会设置它（`DEFAULT_CONFIG["pricing_per_token"]` 是 `None`，`agent.py:215`）。
- **值**：`$10/M input`、`$1/M cached`、`$50/M output`（`1e-5`/`1e-6`/`5e-5` 每 token）。
  这恰好是 `PRICING["gpt-6-astra"]` 的 input/cached_input/output 三档（`agent.py:105`：`_per_million(10, 1, 12.50, 50)`），
  但**刻意去掉了 `cache_write` 与 `long` 两个键**。
- 同一秒它还把传输固定成三件（`harbor.py:85`）：`stream=False`、`prompt_cache_key=False`、`auth="api_key"`。
  注释给了理由：基准跑"一次 JSON 响应、无 prompt cache key、key 从环境变量来或经代理为空"。
- `_per_million`（`agent.py:90-91`）只用于内建表；扁平价是**直接写 per-token**，不要误当成 per-million。

### 4.3 与配置的覆盖关系（四级，顺序不能变）

`_config()`（`76-95`）的合并顺序：

```
1. json.loads(json.dumps(DEFAULT_CONFIG))          # 82  深拷贝（浅拷贝会共享嵌套 dict）
2. cfg.update(stream=False, prompt_cache_key=False, auth="api_key")   # 85
3. cfg.update(pricing_per_token={...扁平价...})     # 87  ★ 覆盖 DEFAULT_CONFIG 的 None
4. if model_name: cfg["model"] = model_name.split("/", 1)[-1]         # 88-89 去 provider 前缀
5. for key, raw in self.overrides.items():          # 90-94
       if key in cfg and key != "_doc": cfg[key] = _coerce(raw, cfg[key])
       else: warning("freehand: ignoring unknown agent kwarg %s")
```

推论（每一级都可被后一级覆盖，除了第 4 级会被第 5 级覆盖）：

- `--ak pricing_per_token='{"input":5e-6,"output":2e-5}'` **能**覆盖扁平价（`pricing_per_token` 在 `cfg` 里）。
  `_coerce`（`40-51`）对 `like` 是 dict 且 `raw` 是 str 时做 `json.loads`（`49-50`），所以命令行传 JSON 串可行。
- `--ak stream=false`、`--ak auth=chatgpt` 也都能覆盖第 2 级。
- 未知键（不在 DEFAULT_CONFIG）只 warning，不写进 cfg（`92-94`）——所以 `--ak ` 拼错**不会**报错，
  只会静默无效。这是基准配置最常见的坑。
- `_coerce` 的布尔判定依赖**原值的类型**（`42-43`）：`like` 是 `bool`，或 `like == "auto"` 且 raw 是
  `1/0/true/false/yes/no/on/off`；否则落到"数字/字符串"分支。`max_cost_usd` 原值是 `None` → `int/float` 分支
  （`44-48`），`"null"`/`"none"` → `None`。
- `model_name` 的 `split("/", 1)[-1]` 只去**第一个** `/` 之前的前缀：`deepseek/deepseek-reasoner` → `deepseek-reasoner`。
  与 `base_model`（`agent.py:179-191`，还会去 `@tag` 与 `:tag`）**不是**同一个函数，别复用。

### 4.4 对成本显示的影响

`account()`（`agent.py:1333-1372`）的取价顺序：

```python
pr = cfg.get("pricing_per_token") or PRICING.get(base_model(priced)) or cached_pricing(priced)
```

`cfg.pricing_per_token` 非空就**短路**，`PRICING` 与 `models.json` 都不再查。所以基准下：

1. **长上下文分级被绕过**：`rate = pr["long"] if pr.get("long") and inp > ... else pr`（`1345`）。扁平价没有
   `long` 键 → `pr.get("long")` 为 `None` → 永远用扁平价，**即使单次请求 > 272,000 input tokens**。
   若照抄"长上下文整单按 long 费率"的逻辑却给扁平价补 `long`，成本会与基准记录对不上。
2. **缓存写按输入价计**：`written * rate.get("cache_write", rate.get("input", 0))`（`1348`）。扁平价没有
   `cache_write` → 回退 `input`（`1e-5`），而不是 `PRICING` 的 `12.5/M`。
3. **`cost_known` 永远为 true**：`pr` 非空 → `has_cost=True`（`1349`），不会走 `1353-1356` 的
   `cost_known=False`。所以基准的状态行**永远**带 `| $x.xx`，不会整段省略。
4. 成本进三个可见面：
   - 模型的下一轮上下文：`status_line()` 里的 `| $x.xx`（`1577`），`.2f`；
   - 磁盘：`meta.cost_usd`（每轮 `round(...,6)` 累加，`1363`）；
   - Harbor 的 `AgentContext.cost_usd`（`harbor.py:230`，从 meta 直接 float 取）。

   所以扁平价的**唯一目的**就是让这三处同口径：模型看到的状态行成本 == 基准记录的 trial 成本。
5. `_refresh` 拿不到 meta 时静默 return（`221-222`）；且 `ctx.metadata` 里 `t0` 被剔除（`231`），其余全带 ——
   这意味着 `meta.json` 的任何字段都是 Harbor 可见的公开面，改 meta 键名会影响基准产物。

### 4.5 Rust 化的三个必改点（与两个待决）

1. **`_config()` 读的是 Python 源码**：`importlib.util.spec_from_file_location(..., RUNTIME/"agent.py")`
   + `mod.DEFAULT_CONFIG`（`77-83`）。runtime 换成 Rust 后，`src/agent.py` 不存在，这一步会直接失败。
   必须改成从 Rust 侧取默认配置：建议 `freehandd config --defaults --json`（或 `freehand-core` 导出的
   `defaults.json`），并让 `gen_fixtures.py` 的 `default_config.json` 复用同一份，保证两侧同源。
   验收：`test_harbor_adapter_points_at_the_packaged_runtime`（`test_runtime.py:491-495`）里的
   `(adapter.RUNTIME / "agent.py").is_file()` 要改成断言二进制/入口脚本存在。
2. **`run.sh` 必须改 exec 目标**：`python3 src/agent.py` → Rust 入口（如 `exec ./freehandd __agent__` 或
   `exec ../freehand-freehand`），并保留 `2>> log/stderr.log` 与 `FREEHAND_SESSION` 默认值。
   `harbor.py:196` 的 `bash {root}/src/run.sh` 与 `cwd=self.root` 不用改。
3. **`setup()` 的 `python3` 依赖**：`_PY_BOOTSTRAP`（`99-109`）为"纯 stdlib 的 Python harness"而写。
   Rust 二进制是静态/自包含的话，这段可以保留（无害）或删掉；但 `setup()` 的 `python3 --version` 检查
   （`136`）在 Rust 化后语义变了 —— 要么删，要么改成检查二进制可执行位。**不要**保留成"没有 python3 就装"，
   那会给基准容器增加无谓的安装开销与失败面。
4. **待决 A：adapter 留在 Python 还是重写？** Harbor 是 Python 框架，`-a ...:FreehandAgent` 要求一个 Python
   类。最省事且最不容易破坏基准兼容的做法：**adapter 继续用 Python**（它只做上传/轮询/下载，不含 agent 逻辑），
   把 `src/` 里上传的内容换成 Rust 二进制 + 改过的 `run.sh`。若强行用 Rust 实现 Harbor 的 agent 协议，需要
   重新验证 Harbor 的调度、日志目录、`AgentContext` 契约，收益低风险高。
5. **待决 B：`ENV_NOTE` 的 `/app` 是硬编码**（`harbor.py:37`）：`cwd: /app` 与 `cfg["workdir"]` 默认值
   （`agent.py:208`）一致，但若 `--ak workdir=...` 覆盖了，task.md 里的环境说明仍是 `/app`。这是**上游既有
   不一致**；Rust 侧照抄，不要"顺手修"，否则基准首条消息的字数变了。

---

## 5. 最容易写错的 5 点（含后果与检验）

### 5.1 transcript 的字节契约

`write_json` = `json.dumps(data, indent=1, ensure_ascii=False) + "\n"`，UTF-8，`.tmp` + 原子 replace
（`agent.py:336-341`）；`sha` 对**这段字节**求（`325-326`），`saved_bytes` 是它的长度（`991`）。

Rust 侧四个必踩的坑：

1. `serde_json` 默认**按字母序**输出键（需要 `preserve_order` feature，`00-overview.md` §6）。
2. 缩进：`indent=1` 是**一个空格**，不是 2/4，不是 tab；尾随换行恰好一个。
3. `ensure_ascii=False`：非 ASCII 原样输出（中文、emoji 都不能转 `\uXXXX`）。
4. **浮点格式**：Python 用 `repr(float)`，`json.dumps(1e16)` → `1e+16`、`1e-5` → `1e-05`；serde_json/ryu →
   `1e16`、`1e-5`。字符串层（`function_call.arguments`、`output`）不受影响，但 transcript 里只要有**数字**
   就可能字节不同。对策（选一）：用 `arbitrary_precision` 保留原始数字文本；或在 `freehand-core` 写一个
   Python 兼容的 float 格式化器；或最稳——transcript 的写入路径只用"原始 JSON 文本透传"（模型/工具写进来的
   内容按原文本保留）。

**后果**：`sha(raw) != transcript_sha` 永远成立 → 每次 `load_transcript_if_edited` 都判定"用户编辑了
transcript"，于是反复追加 `loaded your edited transcript.json` note、`transcript_edits` 每轮 +1、`saved_len`
与 items 脱节、`last_good` 被自己的噪声版本反复覆盖。任务还能跑，但上下文里全是告警，且用户真正的编辑被淹没。

**检验**：§3.3(a) 的"自己复现字节 + sha 对齐 + 浮点用例"；再加一条：连续两次 `save_transcript()` 后
`sha` 不变（幂等），且 `load_transcript_if_edited` 返回"无编辑"。

### 5.2 `saved_len` 的延迟更新（只在 `save_transcript` 里）

`save_transcript` 是**唯一**更新 `saved_len` 的地方（`993`）；`load_transcript_if_edited` 采纳编辑后
**不更新** `saved_len`（`1009-1040` 全文没有 `self.saved_len =`）。

机制：`tail = items[saved_len:]`（`1009`）代表"上次落盘之后本轮新产生的 item"。采纳编辑后
`items = 编辑项 + tail`（`1022`），但 `saved_len` 仍是旧值 → **同一轮内**若再次进入（例如 `1820` mid-turn
之后又有工具、下一轮 `1676` 再次调用），`sha(raw) == transcript_sha` 已经成立（`1023` 更新了 sha），
所以第二次直接 return（`1007-1008`），不会重复拼 tail。**这就是延迟更新的全部意义**。

**写错**（采纳后立刻 `saved_len = items.len()`）：

- 若同一轮紧接着又有一次 `save_transcript`（`1824`），`saved_len` 会变成"编辑项 + tail"的长度，**看起来**没问题；
- 但若在 `1820` 与 `1824` 之间崩溃，磁盘 transcript 是"编辑项"（被 bash 改过的那份），内存 items 是"编辑项 + tail"，
  而 `saved_len` 已被提前推到新长度 → resume 时 `load_state` 用 `saved_len = len(items)`（`1080`）重建，
  tail 信息彻底丢失：本轮已经跑过的 tool result 在磁盘上不存在、内存里也不存在 → **工具结果静默消失**，
  模型下一轮会重复执行同一命令（可能重复写文件、重复提交）。
- 若"提前更新"实现成 `saved_len = len(disk_items)`（更常见的误写），则 `tail` 会从磁盘长度开始，
  把**编辑项本身**也当成 tail 再拼一次 → 重复 item，API 可能 400（`UNPAIRED` 或内容重复），或 `transcript_edits`
  虚增。

**检验**：S3 场景跑完后断言 `meta.transcript_edits == 1`（不是 2），且 transcript 里没有重复的 user 项；
再单独测"同一轮两次编辑"（Python 侧 `test_runtime.py:511-533` 的做法：连续写盘 + `load_transcript_if_edited` +
`save_transcript`，断言第二次的 `tokens_before` 等于第一次的 `tokens_after_est`）。

### 5.3 `good=False` 与 `edited_pending` 时不覆盖 `last_good`

`save_transcript` 的第 ⑦ 步（`996-997`）：

```python
if good and not self.edited_pending:
    shutil.copyfile(self.h / "transcript.json", self.state_dir / "transcript.last_good.json")
```

三个调用点必须分清：

| 调用点 | good | edited_pending | 结果 |
|---|---|---|---|
| 正常每轮收尾（`1824`）、`finish`（`1588`） | true | 通常 false | **覆盖** last_good |
| 编辑被采纳后（`1024` 置 true）的下一轮收尾 | true | **true** | **不覆盖**（编辑尚未被 API 接受） |
| crash（`1845`） | **false** | 任意 | **不覆盖** |

**写错一**：crash 路径用 `good=true`（或干脆复用 `save_transcript()`）。崩溃时的 transcript 可能是半截
（例如 tool call 已写入、result 未写入），它被当成"最后一次被接受的状态"→ 下一次 400 回滚
（`1708-1716`）恢复到这个**非法**状态 → 永远 400，会话报废。

**写错二**：把"edited_pending 检查"删掉（认为"只要写成功就该备份"）。用户在 bash 里改了 transcript 并触发了
400 拒收，此时磁盘版本的合法性**未经验证**；若它进了 last_good，回滚分支（`1708-1716`）读到的就是被拒的那份 →
回滚等于没回滚，且 `edited_pending` 被置 false（`1713`）→ 下次请求继续 400，进入死循环。

**写错三**：`copyfile` 改成写内存 `items`。内存 items 可能包含 `load_transcript_if_edited` 的 tail 或尚未
落盘的 note，与磁盘字节不同；回滚后的内存/磁盘不一致，`transcript_sha` 也算不出。

**检验**：S4（400 拒绝 → 回滚）后断言 `last_good` 的 items **不含**被拒的编辑；S8（崩溃）后断言
`last_good` 仍是崩溃前最后一次正常 save 的内容，且 resume 后 `repair_tool_pairs` 补出 `NO_RESULT` 而不是把
半截 transcript 当 good。

### 5.4 三层重试共用预算与取消

结构（`agent.py:1145-1322`，规格 §6.4 有全表）：

```
请求层 _send_request：最多 request_max_retries+1 次（默认 5），内部判 5xx/429/retry_after
流层   call_model ：最多 stream_max_retries 次（默认 5）；websocket 失败 → fallback_http + retries=0（重给满）
连接层             ：connection_failure 且 unbounded_connection_retries → 无限，等待 min(5*2^min(n,4), 60)
共享               ：_retry_waited（每次 call_model 开头清零，1234）+ retry_budget_s（1103-1105）
```

**写错点**（每一条都有明确症状）：

1. **把 `_retry_waited` 做成 agent 级累计**（不在 `call_model` 开头清零）。原版是"每次模型调用独立预算"
   （`1234`）。做成累计后，长会话的第二次调用一开始就"预算耗尽"，`_backoff` 立刻返回 false → 任何一次
   transient 失败都直接 `ModelError`，看起来像"网络很差"。
2. **`retry_budget_s` 的判定放在 sleep 之后**。原版是 `if budget is not None and self._retry_waited + wait > budget: return False`
   （`1104`）——**先判后睡**，且判的是"累计 + 本次"。放后面会导致最后一次等待超出预算、总等待时间不可控。
3. **`throttle_waits`/`throttle_wait_s` 累加条件放宽**。原版只在 `status == 429 or status >= 500`
   （`1112-1114`）。连接层 `status=None` **不**计数；若把 connection 也算进去，`meta.json` 的节流统计会比
   原版大。
4. **connection 层无限重连套用到 `TimeoutError`**。只有 `connection_failure`（`ConnectionError`/`gaierror`/
   `ENETDOWN`/`ENETUNREACH`/`EHOSTUNREACH`，`661-664`）才进无限；超时走有界流预算（`1298-1304`）。
   写反 → 服务器静默时任务永不失败，基准跑挂住。
5. **websocket fallback 后重置 `_retry_waited`**。原版只重置 `retries`（`1315`），`_retry_waited` 继续累计。
   若一并重置，预算在 transport 切换后失效，重试次数翻倍。
6. **取消与重试的优先级**：每个 `except` 分支先 `_check_cancel()`（`1255`/`1262`/`1306`），`except Cancelled: raise`
   （`1289-1290`），最后循环再 `_check_cancel()`（`1308`）。若某分支漏掉 `_check_cancel()`，取消会变成一次
   重试，用户点了停止却看到"retrying in 5s"。
7. `_gave_up(last=None)` 在循环外（`1322`）。Rust 侧要允许 `last` 为 `None` 并给出**不 panic** 的文案
   （Python 落进 `_connection_problem(None)`；正常不可达，但不要 `unwrap()`）。

**检验**：`test_retry.py` 的三类：`waits` 序列精确、`unbounded` 可关、取消打断 sleep；加上
"证书错误不重试"（`106-111`）与"本地 IO 错误不重试"（`127-132`）。

### 5.5 取消与子进程组：`killpg` 的对象、时机与后果

Python（`791-813`、`1504`、`1508-1532`）：

- `start_new_session=True` 让 bash 成为**进程组 leader**；
- `cancel()` 杀的是 `-pid`（整组），不是 `pid`；
- 取消发生在 spawn 之前/瞬间时，`self._cancel.is_set()` 在锁内被读到（`1505-1507`），立刻杀组（`1508-1512`）；
- `KeyboardInterrupt`（人按 Ctrl-C）也杀组（`1516-1522`）——因为子进程在自己的 session 里收不到终端的 Ctrl-C；
- 超时杀组后 `rc = p.wait()`（`1529`）；
- `finally` 清 `_proc`（`1530-1532`）；
- **然后**才 `_check_cancel()`（`1533`），所以"取消"不产生模型可见输出。

**写错一**：只 `child.kill()`（等价 `SIGKILL` 单个进程）。bash 的孙进程（`sleep 30`、`npm install`、`make`）
继续跑，占着端口/文件锁，CI 里表现为"下一个测试莫名失败/端口占用"。

**写错二**：在 `spawn` 之后、`register` 之前留了 `.await`（例如先 `child.id()` 再等锁）。取消在这个窗口到达时，
`cancel()` 拿不到 pgid，命令继续跑完 → 用户点了停止但任务没停，且 `check_cancel()` 事后才抛，用户看到的是
"停止很慢"。

**写错三**：取消分支里先 `return Err(Cancelled)` 再 kill。进程变孤儿；且 `_proc` 没清，下一次 `cancel()`
会对已退出的 pid 反复调用 `killpg`（虽然被吞，但掩盖了真正的泄漏）。

**写错四**：`Cancelled` 被 `run_turn` 的 `except Exception` 吞成工具错误（`1813-1817` 的顺序写反）。
模型会收到 `bash: the tool call failed (Cancelled: ...)`，然后**继续跑**——用户的停止被转成一条上下文噪声，
任务会一直跑到模型自己结束（可能几十轮）。这是最隐蔽的一种：日志里能看到 `Cancelled`，但任务没停。

**检验**：§3.4 的"残留检查"（`kill(-pgid, 0) == ESRCH`）+ "取消后 transcript 里没有该 tool 的 result" +
"`bash_calls` 不增" + "`meta.crashes == 1` 且 `last_error.txt` 含 `Cancelled`"。

---

## 附：本文与既有文档的边界

| 议题 | 归属 |
|---|---|
| 状态机逐步控制流、40+ 条逐字文案、400 分支匹配顺序、三层重试全表 | `docs/02-runtime-agent-loop.md` §1/§6，本文只引用 |
| provider 的请求体、SSE 解析、usage 三套口径、两套 JSON 序列化 | `docs/02-runtime-providers.md` |
| CLI/TUI/Web/Desktop 的入口与退出码 | `docs/03-*` |
| 验收体系与夹具机制 | `docs/01-alignment.md`，本文 §3.5 只给补充夹具 |
| 本文新增 | §1 并发原语与 Rust 形状、§2 落盘时序与故障推演、§3 可执行测试设计、§4 harbor 扁平定价、§5 五条易错点 |

