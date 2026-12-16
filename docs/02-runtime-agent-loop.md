# agent-loop.md — `runtime/agent.py` 821→EOF（0.1.4 共 1873 行） / `progress.py` / `shellenv.py` 移植规格

Python 源码根：`E:\Agent\FreeHand\src\freehand`。本文件覆盖：

- `runtime/agent.py` **821–1873**（`Agent` 后半：inbox/steer、config/prompt、transcript 生命周期、model 调用与重试、
  account、compaction 驱动、bash 工具、session lock、status_line、finish、start、run、submit、run_turn、main）
- `runtime/progress.py`（全文 52 行）
- `runtime/shellenv.py`（全文 43 行）

第 1–820 行（PRICING、DEFAULT_CONFIG、tool_specs、纯函数 `truncate_middle`/`retry_delay`/`estimate_tokens`/`sha`/
`write_json`/`read_json`/`src_hash`/`error_detail`/`network_error`/`connection_failure`/`refused_here`/
`_connection_problem`/`image_input_error`/`invalid_arguments`/`viewed_images`、`ModelError`、`Cancelled`）由主线负责。
凡下文引用它们，只给**行为契约与行号**，不重述实现。

行号均为 `agent.py` 的真实行号（`read` 校验过）。所有英文文案是**逐字原文**，必须原样进 Rust 常量。

> **0.1.4 更正（2026-12-10，优先于下文）**
>
> - 本文行号来自 0.1.1，整体后移 4–14 行；定位用符号名。
> - `credentials()` 新增 `copilot` 与 `google` 分支（Copilot 返回 `(None,"copilot")`；`auth="google"` 返回 ADC token）。
> - 401 刷新条件为 `kind in ("chatgpt","google")`，不只是 chatgpt。
> - 编辑回滚条件为 `exc.rejects_transcript_edit()`（400、422 的内容 schema 诊断、200 流内校验错误），
>   note 里的原因按实际状态写 `HTTP {status}` 或 `stream validation`，不再固定 `(HTTP 400)`。
> - 图片剥除接受 `400` **与 `422`**。
> - context overflow 正则还含 `exceeded the model's context size`。
> - `StreamFailure` 分支还排除 `_compaction.overflow(last)` 与 `edited_pending && rejects_transcript_edit()`。
> 下文与本节冲突处，以本节为准。

---

## 0. 依赖的外部契约（Rust 侧需并行实现的接口）

`Agent` 调 `self.provider`（`runtime/providers.py`）与 `_compaction`，Rust 需等价 trait：

| 成员 | 签名/语义 | 用在哪 |
|---|---|---|
| `provider.name` | `str`，如 `"responses"/"claude"/"openai-chat"` | 919–925 switch_api |
| `provider.image_part` | 该 API 的图片 part 类型名 | 914–915 load_prompt |
| `provider.api_key_env` | 默认 key 环境变量名 | 1090 credentials, 1204 failure_text |
| `provider.send(agent, token, kind) -> dict` | 发一次请求，流式；返回含 `status/output/usage/_latency_s/_steered/model/input_transformations/incomplete_details/refusal/stop_reason` | 1130 |
| `provider.add_note(agent, text)` | 把 harness note 变成 provider 特定消息（developer / system / user） | 945–952 |
| `provider.pair_calls(items, NO_RESULT) -> int` | 补齐缺 result 的 tool call，返回补齐条数 | 955–964 |
| `provider.open_calls(items) -> list[call_id]` | 未闭合的 tool call id | 1653 |
| `provider.tool_result(call_id, text) -> item` | | 1654, 1818 |
| `provider.user(parts) -> item` | parts 是 content list（`{"type":"input_text","text":...}` 等） | 1406, 1446, 1611, 1624, 1639, 1679 |
| `provider.digest(resp, keep_reasoning) -> (new_items, calls, reply)` | calls 为 `[{name, arguments, call_id, invalid?}]` | 1424, 1766 |
| `provider.strip_images(items) -> bool` | 原地剥图，返回是否改动 | 1721 |
| `provider.strip_reasoning(items) -> bool` | 原地剥 reasoning，返回是否改动 | 1734 |
| `provider.convert(items, from, to) -> list|None` | transcript 跨 API 转换；None = 不可转换 | 925 |
| `providers.get(name)` / `providers.api_key(env)` / `providers.FORMAT_NAMES` | 见 providers.py | 1090, 1597 |
| `_compaction.settings(cfg)` | `{"enabled","keep_recent_tokens",...}` | 1379 |
| `_compaction.context_tokens(agent)` | 当前上下文 token 估计 | 1382, 1462 |
| `_compaction.threshold(cfg, opts)` | 触发阈值或 None | 1383 |
| `_compaction.prepare(items, keep) -> {"history","previous","prefix","kept"}|None` | | 1386 |
| `_compaction.prompt(messages, provider, previous, split) -> str` | | 1405 |
| `_compaction.estimate(items_or_str) -> int` | | 1410, 1448 |
| `_compaction.usage_checkpoint(agent)` | 记账检查点 | 1694 |
| `_compaction.overflow(exc) -> bool` | 是否上下文溢出错误 | 1701 |
| `_compaction.SummaryRequest` / `PREFIX` / `SUFFIX` / `validate` | | 1397, 1447, 895 |
| `_trace.Trace`：`.request(body,key,turn,cache_points)->id`、`.response(id,ok,**fields)`、`.note(id,kind,**f)`、`.edit(turn,when,before,after)`、`_trace.trace_dir(root)` | 调用轨迹，不进模型上下文 | 872, 983, 1021, 1327, 1331, 1458 |
| `_auth.Store().access_token(force)` / `.has_login()` / `_auth.NeedLogin` / `_auth.AuthError` / `_auth.error_code(body)` / `_auth.USAGE_URL` / `auth.home()` | | 1088, 1241, 1744 |

`plan_signs(cfg)`（688–696）语义：`cfg.provider` 为 responses 默认实现、`api_base` 归一后相等、`api_key_env` 未自定义或
该 env 无 key、且 `_auth.Store().has_login()` 为真 → 该会话走 ChatGPT 订阅登录。

---

## 1. 主循环精确控制流

### 1.1 `run()` — headless（1604–1619）

```
with self._session_lock():
    resumed = self.start()
    if not resumed:
        tf = self.h / "task.md"
        task = tf.read_text(utf-8) if tf.exists() else "No task given."
        self.items = [self.provider.user([{"type":"input_text","text":task}])]
        self.save_transcript()
        self.log(f"start: model={self.cfg['model']} effort={self.cfg['reasoning_effort']} api={self.cfg['api_base']}")
    else:
        self.log(f"resumed at turn {self.meta['turn']} ({len(self.items)} items)")
    status, summary = self.run_turn(interactive=False)
    self.finish(status, summary)
    return 1 if status in ("error", "stopped_usage_limit") else 0
```

要点：
- headless 首条消息**只是 `task.md` 文本**；上下文块（环境、AGENTS.md）由 `cli.py:363/461` 写入 `task.md`，本文件不注入。
- 退出码仅 `error` 与 `stopped_usage_limit` 为 1；`context_full`、`stopped_max_turns`、`stopped_max_cost`、
  `stopped_refusal` 都是 **0**。
- `Cancelled` 不被 `run()` 捕获 → 冒泡到 `main()` → 计为 crash（见 §8）。

### 1.2 `submit()` — interactive（1628–1649）

```
with self._session_lock():
    if clear_cancel: self.reset_cancel()
    self._check_cancel()
    self.sync()                                     # 返回值被忽略
    self.load_transcript_if_edited(when="between turns")
    self.flush_notes()                              # 用户消息之前的 notes 先落地
    self.items.append(self.provider.user([{"type":"input_text","text":text}, *(images or [])]))
    self.journal("user", text=text, images=len(images or []))
    self.meta["status"] = "running"
    self.save_transcript()
    status, summary = self.run_turn(interactive=True)
    self.meta["status"] = "idle" if status in ("replied","done") else status
    self.meta["finish_summary"] = None if status in ("replied","done") else summary
    if status == "error": self.journal("turn_end", status=status, summary=summary)
    self.save_meta()
    return status, summary
```

- `Cancelled` 在 `run_turn` 内抛出后**不在此捕获**；由界面线程捕获并调 `interrupted()`（§7）。
- `submit` 的 `flush_notes()` 在追加用户 item **之前**，因此旧 note 与用户消息是两条独立 item。

### 1.3 `run_turn()` — 每轮迭代（1662–1829）

循环体严格按下列次序，任何一步的 `return` 都直接结束 turn：

```rust
// 1622-1668 前置
let mut empty_replies = 0;                    // 每 turn 重置
let mut progress = cfg.progress_updates == Some(true) ? Some(Reminder::new()) : None;
let mut overflow_compacted = false;

loop {
  let m = &mut meta;
  // (1) 终止：max_turns
  if m.turn >= cfg.max_turns.unwrap_or(1_000_000_000) as i64 {
      return ("stopped_max_turns", format!("max_turns={} reached", cfg.max_turns_str()));   // 原文见下
  }
  // (2) 终止：max_cost（进入本轮前）
  if cfg.max_cost_usd.truthy() && m.cost_usd >= cfg.max_cost_usd {
      return ("stopped_max_cost", format!("max_cost_usd={} reached", cfg.max_cost_usd_str()));
  }
  // (3) 取消检查
  check_cancel()?;
  // (4) 采纳用户对 transcript.json 的外部编辑
  load_transcript_if_edited("before the call");
  // (5) flush 已在队列里的 harness notes（合并成一条 provider note）
  flush_notes();
  // (6) 取运行中排队/steer 失败的消息，追加为 user item（在 turn++ 之前）
  for (text, images) in take_pending(None) {
      items.push(provider.user([input_text(text)] + images));
      journal("user", text, queued=true, images=images.len());
      observe("delivered", text, images);
  }
  // (7) ★ turn 递增点
  m.turn += 1;
  // (8) compaction（阈值触发；overflow_compacted 后本 turn 不再做）
  if !overflow_compacted { compact_context(force=false); }     // 返回值忽略
  // (9) 再次检查 max_cost —— compaction 的摘要调用可能刚好花钱
  if cfg.max_cost_usd.truthy() && m.cost_usd >= cfg.max_cost_usd {
      return ("stopped_max_cost", format!("max_cost_usd={} reached", ...));
  }
  // (10) progress reminder（可能直接 append_note，绕过 notes 队列）
  if let Some(p) = progress { if let Some(note) = p.note() {
      append_note(note);
      journal("progress_reminder", count=p.sent);
      save_transcript();
  }}
  observe("model_call", turn=m.turn);
  let checkpoint = if compaction_enabled { usage_checkpoint() } else { None };
  // (11) 模型调用
  let resp = match call_model() { ... §6.3 的 400/溢出/usage-limit 分支 ... };
  // (12) API 接受了我们发出的东西
  edited_pending = false;
  if resp["_steered"] { steered(list(resp["_steered"])); }
  account(resp);                       // §5.3，含 meta 累加与 context_est=None
  overflow_compacted = false;
  if let Some(cp) = checkpoint { meta.compaction_usage = {**cp, "tokens": m.last_context_tokens}; }
  // (13) 拒答
  if let Some(refused) = handle_refusal(resp) {
      save_transcript(); save_meta();
      return ("stopped_refusal", refused);
  }
  // (14) 消化响应
  let (new_items, calls, reply) = provider.digest(resp, cfg.keep_reasoning_items.unwrap_or(true));
  // (15) 空回复重试（不制造空 assistant item、不写 harness note）
  if calls.is_empty() && reply.trim().is_empty() && resp.status != "incomplete" {
      empty_replies += 1;
      items.extend(new_items.iter().filter(|i| i.role == "user"));   // 只保留 user item
      save_transcript(); save_meta();
      if empty_replies >= 3 {
          return ("error", "the model returned no assistant text or tool calls in 3 consecutive responses; \
                            no final answer was received");
      }
      log(format!("model returned no assistant text or tool calls; retrying in {}s ({}/2)",
                  RETRY_DELAY_S, empty_replies));      // 注意：文案里分母写死 2，与阈值 3 不一致
      observe("retry", reason="the model sent an empty reply", status=None, wait_s=RETRY_DELAY_S,
              attempt=empty_replies, max_retries=2, layer="empty");
      sleep(RETRY_DELAY_S);        // 可被 cancel 中断
      continue;
  }
  empty_replies = 0;
  if let Some(p) = progress { p.observe(&reply); }
  items.extend(new_items);
  if resp.status == "incomplete" {
      notes.push(format!("[harness] the model response was cut off: {}", json_dumps(resp.incomplete_details)));
  }
  if !reply.is_empty() { journal("assistant", text=reply); }
  if resp.input_transformations.truthy() { journal("input_transformations", entries=...); }
  // (16) 逐个执行 tool call（严格串行，按 calls 顺序，k 从 1 开始）
  for (k, call) in calls.enumerate(1) {
      check_cancel()?;
      let name = call.name;
      let (args, mut result) = match parse_json(call.arguments or "{}") {
          Err(e) => (json!({}), format!("{name}: arguments are not valid JSON ({e})")),
          Ok(a)  => (a, call.invalid.or_else(|| invalid_arguments(name, &a))),
      };
      m.tool_calls += 1;
      journal("tool_call", tool=name, args=json_dumps_pretty(args));  // 全文，回放/轨迹需要
      observe("tool_start", name=name, args=args,
              output= if name=="bash" && result.is_none() { Some(out_path(k)) } else { None });
      if result.is_none() {
          result = match name {
              "bash" => tool_bash(args, k).map_err(pass Cancelled),
              _      => format!("unknown tool {name}"),
          };
          // 非 Cancelled 异常：result = format!("{name}: the tool call failed ({}: {})", exc_type_name, exc)
          // 并 journal("tool_error", tool=name, error=result[:3000])
      }
      items.push(provider.tool_result(call.call_id, result));
      observe("tool_end", name=name, args=args, result=result);
  }
  // (17) 本轮期间通过 bash 改过 transcript.json：采纳
  load_transcript_if_edited("mid-turn");
  // (18) flush notes：注释原文 "so transcript.json is exactly what the next call sends"
  flush_notes();
  // (19) 状态行：作为 note 进下一次请求（不是给人看的行）
  if cfg.status_line.unwrap_or(true) { append_note(status_line()); }
  save_transcript(); save_meta();
  log(format!("{} | {} tool calls | {} items", &status_line()[10..], calls.len(), items.len()));
  // (20) 终止：模型没有 tool call 且不是被截断
  if calls.is_empty() && resp.status != "incomplete" {
      return (if interactive {"replied"} else {"done"}, reply);
  }
}
```

原文关键行（照抄对照）：

- 1671: `if m["turn"] >= int(self.cfg.get("max_turns") or 10**9):`
- 1672: `return "stopped_max_turns", f"max_turns={self.cfg.get('max_turns')} reached"`
- 1673/1685: `if self.cfg.get("max_cost_usd") and m["cost_usd"] >= float(self.cfg["max_cost_usd"]):`
- 1674/1686: `return "stopped_max_cost", f"max_cost_usd={self.cfg.get('max_cost_usd')} reached"`
- 1671 的 `or 10**9` 只在 `max_turns` 为假值（None/0）时生效；DEFAULT_CONFIG 是 `1000`（213 行）。
- **turn 递增点在 1682**，位于 `take_pending()` 之后、`compact_context()` 之前；终止判断用的是**递增前**的 turn，
  所以 `max_turns=N` 允许恰好 N 轮模型调用。
- `status_line()` 在 1822–1823 处**用 `append_note` 直接入 provider**，不经过 `self.notes`；下一轮 `flush_notes()`
  不会重复发它。
- 1826 `self.status_line()[10:]`：`"[harness] "` 正好 10 个字符，日志里去掉该前缀。

### 1.4 终止状态清单（Rust enum）

| status | 产生点 | 返回的 summary |
|---|---|---|
| `replied` | 1828–1829，`interactive=true` | `reply` |
| `done` | 1828–1829，`interactive=false` | `reply` |
| `stopped_max_turns` | 1671–1672 | `max_turns={cfg} reached` |
| `stopped_max_cost` | 1673–1674, 1685–1686 | `max_cost_usd={cfg} reached` |
| `stopped_refusal` | 1761–1765 | `handle_refusal` 的返回文案 |
| `stopped_usage_limit` | 1742–1744 | `"Usage limit reached on your ChatGPT plan (or on Freehand's share of it). Manage usage: {_auth.USAGE_URL}"` |
| `context_full` | 1701–1707（溢出+压缩失败/已压缩）, 1745–1750（错误码/正则） | 两条不同文案，见 §6.4 |
| `error` | 1697–1700（effort 400）、1751（`failure_text`）、1752–1753（`NeedLogin`）、1774–1776（连续 3 次空回复） | 见各分支 |

### 1.5 `finish()`（1583–1591）

```
meta["status"] = status
meta["finish_summary"] = summary
(log_dir/"result.md").write_text(f"# {status}\n\n{summary}\n")          // 注意结尾换行
journal("finish", status=status, summary=summary[:2000])
save_transcript(); save_meta()
cost = f"${meta['cost_usd']:.2f}" if meta.get("cost_known", True) else "cost unknown"
log(f"finished: {status} after {meta['turn']} turns, {cost}")
```

`result.md` 字节布局：`"# " + status + "\n\n" + summary + "\n"`。

### 1.6 `start()`（1593–1602）

```
resumed = self.load_state()
self.load_config()
self.provider = _providers.get(self.cfg.get("provider"))
self.load_prompt()
self.meta["src_hash"] = src_hash(RUNTIME_DIR)     # 当前磁盘上的 runtime 代码指纹
if resumed: self.repair_tool_pairs()
return resumed
```

顺序敏感：先 `load_state()`（用上一次的 meta），再 `load_config()`（`load_config` 可能写第一条 config 错误 note），
再按新 cfg 选 provider，最后 `load_prompt()`。`repair_tool_pairs()` 只在实际 resume 时调用。

---

## 2. transcript 生命周期

文件与角色：

| 路径 | 内容 | 写入点 |
|---|---|---|
| `h/transcript.json` | `{"items":[...]}`，`indent=1, ensure_ascii=False`，尾随 `\n`，经 `.tmp` + `os.replace` 原子替换 | `save_transcript`(990) |
| `state_dir/meta.json` | 全部 meta 计数 + `transcript_sha` + `transcript_edit_pending` + `elapsed_s` | `save_meta`(1059) |
| `state_dir/transcript.last_good.json` | 上一次被 API 接受过的 transcript 副本 | `save_transcript`(997) |
| `state_dir/last_error.txt` | crash traceback | `main`(1849) |
| `state_dir/session.lock` | flock 文件 | `_session_lock`(1564) |
| `log/journal.jsonl` | 每行一条 `{"ts","turn","kind",...}` | `journal`(880) |
| `log/harness.log` | `HH:MM:SS msg` 每行；同时打到 stderr（`log_to_stderr`） | `log`(761) |
| `log/outputs/t{turn:03d}_c{k}.txt` | 每次 bash 的完整输出 | `tool_bash`(1499) |

### 2.1 `save_transcript(good=True)`（988–997）

```
meta["transcript_edit_pending"] = edited_pending
raw = write_json(h/"transcript.json", {"items": items})      # 返回写入的字节
saved_bytes   = len(raw)
transcript_sha= sha(raw)                                     # sha256 hex of 上述字节
saved_len     = len(items)
meta["transcript_sha"] = transcript_sha
if good and not edited_pending:
    shutil.copyfile(h/"transcript.json", state_dir/"transcript.last_good.json")
```

- `good=False` 只由 `main()` 的 crash 路径使用（1845）：崩溃时的半截 transcript **不能**污染 last_good。
- `edited_pending` 为真时也不写 last_good：用户的编辑只有在 API 接受后才算 "good"。
- `write_json`（336–341）序列化规则必须一致：`json.dumps(data, indent=1, ensure_ascii=False) + "\n"`，
  UTF-8 编码。Rust 需等价 `serde_json` 一缩进输出 + 尾部换行；`sha` 是对**这段字节**求，不是对逻辑值求。
  任何格式差异都会让 sha 比对永远不等（见 §2.4 的坑）。

### 2.2 `load_transcript_if_edited(when="before the call")`（999–1040）

采纳/拒绝规则，按次序：

```
p = h/"transcript.json"
try: raw = p.read_bytes()
except FileNotFoundError: return              # 文件没了不算编辑，安静返回
if sha(raw) == self.transcript_sha: return    # 与"我们上次写的"逐字节相同 → 无编辑
tail = self.items[self.saved_len:]            # 本轮已产生、但还没写进文件的新 item
try:
    data = json.loads(raw.decode("utf-8"))
    items = data["items"] if isinstance(data, dict) else data
    if not isinstance(items, list) or not all(isinstance(i, dict) for i in items):
        raise ValueError('expected {"items": [ {...}, ... ]}')
except Exception as exc:
    notes.append(f"[harness] transcript.json was edited but could not be loaded ({exc}); the previous transcript is used.")
    self.transcript_sha = sha(raw)            # ★ 记住坏文件的 hash，避免每次调用重复告警
    return                                    # items 不变，edited_pending 不变
before = self.saved_len
old = self.items[:before]
trace.edit(meta["turn"], when, old, items)
self.items = items + tail                     # ★ 编辑项在前，本轮 tail 追加在后
self.transcript_sha = sha(raw)
self.edited_pending = True
meta["transcript_edits"] += 1
kept = f"; the {len(tail)} items of the current turn were appended after them" if tail else ""
notes.append(f"[harness] loaded your edited transcript.json ({before} -> {len(items)} items{kept}).")
t0 = self.context_est or int(meta.get("last_context_tokens") or 0)
t1, i0, i1 = estimate_tokens(t0, old, items)
self.context_est = t1
viewed = viewed_images(old, items) if when != "between turns" else None
journal("transcript_edit", when=when, items_before=before, items_after=len(items), tail=len(tail),
        bytes_before=self.saved_bytes, bytes_after=len(raw), tokens_before=t0 or None, tokens_after_est=t1,
        images_before=i0, images_after=i1, viewed=viewed)
observe("transcript_edit", <同字段>)
```

关键语义（Rust 最容易写错）：

1. `tail = items[saved_len:]` 里的 `saved_len` 是**上次 save 时**的长度，本次采纳后**不更新**
   （`saved_len` 只在 `save_transcript` 里更新）。所以同一个 `load_transcript_if_edited` 连续调用两次，
   第二次会因为 sha 已更新而直接 return，不会重复拼 tail。
2. 采纳后 `transcript_sha` 立刻更新为磁盘 hash，但 `saved_bytes` / `saved_len` **仍旧是旧值**，直到下一次
   `save_transcript`。审计日志里的 `bytes_before` 因此是"我们上次写的字节数"，不是被编辑文件的字节数。
3. 解析失败分支会更新 `transcript_sha` 但不设 `edited_pending`，也不改 `items`；这样坏文件不会被反复读。
4. 允许两种顶层形状：`{"items":[...]}` 或裸 JSON 数组。
5. `when` 取值：`"before the call"`（run_turn 每轮开头，1676）、`"mid-turn"`（工具执行后，1820）、
   `"between turns"`（submit 1637、switch_api 923、add_user_context 1623、compaction 1452）。
   只有 `"between turns"` 不算 `viewed_images`（用户自己在界面改的，不是模型通过 bash 看图）。
6. `estimate_tokens` 与 `viewed_images` 的实现在 422/492 行（主线范围）。

### 2.3 API 拒绝编辑 → 回滚 last_good（1708–1716）

仅当同时满足：`exc.rejects_transcript_edit()`（400；422 的内容 schema 诊断；200 流内的校验错误）且 `(state_dir/"transcript.last_good.json").exists()` 且 `self.edited_pending`。

```
good = json.loads((state_dir/"transcript.last_good.json").read_text(utf-8))["items"]
self.items = good
reason = f"HTTP {exc.status}" if exc.status in (400, 422) else "stream validation"
self.append_note(f"[harness] the API rejected your edited transcript ({reason}); the last accepted transcript was "
                 "restored. Error: " + exc.body[:1500])
self.journal("transcript_revert", error=exc.body[:1500])
self.edited_pending = False
self.save_transcript()
self.save_meta()
continue
```

注意 `continue` 在 `turn` 已递增之后、`account()` 之前，所以这一轮**不计费**（本次响应没有 usage），但 `turn` 已消耗。

### 2.4 meta 的 hash 与跨进程 `sync()`（1042–1057）

```
disk = read_json(state_dir/"meta.json", None)
theirs = disk.get("transcript_sha") if isinstance(disk, dict) else None
if not theirs or theirs == self.transcript_sha: return False
try:
    if sha((h/"transcript.json").read_bytes()) != theirs: return False   # 磁盘 transcript 也不是他们写的
except FileNotFoundError: return False
self.load_state()
self.context_est = None
return True
```

语义：两个 Freehand 进程（终端 + 浏览器）开同一会话。另一进程保存时会写自己的 `transcript_sha` 到 meta.json；
而**人手工编辑 transcript.json 不会改 meta.json**，于是 hash 不等 → 走 `load_transcript_if_edited` 当作编辑采纳。
`submit()` 里 `sync()` 在 `load_transcript_if_edited()` **之前**调用，正是这个顺序让两种情况都能收敛。

### 2.5 `load_state()`（1063–1081）

```
meta = read_json(state_dir/"meta.json", None)
if not meta: return False
self.meta.update(meta)                                 # 浅合并，不重置
self.edited_pending = bool(meta.get("transcript_edit_pending"))
if (h/"transcript.json").exists():
    raw = read_bytes()
    try:
        self.items = json.loads(raw)["items"]
        self.transcript_sha = sha(raw)
    except Exception:
        self.items = json.loads((state_dir/"transcript.last_good.json").read_text())["items"]
        self.transcript_sha = ""                      # ★ 空 hash：磁盘文件与新 items 不匹配，下一次 load 会重读
    self.saved_len = len(self.items)
return True
```

- `meta.update()` 是浅合并：旧 meta 里的未知键保留。
- 恢复时 `saved_bytes` 保持 0（`__init__` 初值）；下一次 `save_transcript` 才填。
- `transcript_sha=""` 时，下一次 `load_transcript_if_edited` 必然 hash 不等 → 会把磁盘（损坏的）文件当编辑读；
  若再失败就落回 §2.2 的"could not be loaded"告警路径。这是设计上的兜底，不要"优化"掉。

### 2.6 `repair_tool_pairs()`（955–964）

```
added = self.provider.pair_calls(self.items, NO_RESULT)
if added:
    notes.append(f"[harness] {added} tool call(s) had no result because the agent process stopped "
                 "before they returned; each got an error result. Re-run them if still needed.")
    journal("tool_result_repair", added=added)
    save_transcript(); save_meta()
return added
```

`NO_RESULT`（380 行原文）：`"[harness] this tool call has no result: the agent process stopped before it returned"`。

### 2.7 `switch_api()`（919–943）

```
load_transcript_if_edited(when="between turns")
old = self.provider.name
items = _providers.convert(self.items, old, provider)
if items is None: raise ValueError(f"a session cannot move from {old} to {provider}; start a new one with /new")
before, previous = len(self.items), self.cfg.get("model")
self.items = items
self.cfg.update(model=model, provider=provider, **settings)
self.provider = _providers.get(provider)
self.load_prompt()
self.request_ends = []
self.edited_pending = False
if before:
    notes.append(f"[harness] the person switched the model from {previous} to {model}. "
                 f"{self.h / 'transcript.json'} was converted to the "
                 f"{_providers.FORMAT_NAMES.get(provider, provider)} API format; earlier reasoning could not be carried over.")
    journal("api_switch", model=model, before=old, after=provider, items_before=before, items_after=len(items))
    self.save_transcript(); self.save_meta()
```

- 只在 `before > 0`（原 transcript 非空）时写 note 和 journal。
- `self.edited_pending = False` 在转换后强制清除。
- 文案里的 `{path}` 是 `h/transcript.json` 的**绝对路径**。

### 2.8 `add_user_context()`（1621–1626）

```
load_transcript_if_edited(when="between turns")
items.append(provider.user([{"type":"input_text","text":text}]))
journal("user", text=text, context_only=True)
save_transcript()
```

不跑 turn，只投喂上下文（如界面 `!command` 的结果）。

---

## 3. bash 工具执行（1472–1555）

### 3.1 `out_path(k)`（1472–1473）

`out_dir / f"t{meta['turn']:03d}_c{k}.txt"`。`turn` 至少 3 位零填充（超过 999 自然变长），`k` 是 calls 里的
**1-based** 序号，不填充。

### 3.2 `tool_bash(args, k)` 全流程

```
# (a) 工具门：等文件快照就绪，可取消
while self.tools_gate is not None and not self.tools_gate.wait(0.2):
    self._check_cancel()

cmd = str(args.get("command") or "")

# (b) timeout 解析
raw_timeout = args.get("timeout_s") if args.get("timeout_s") is not None else (cfg.get("bash_timeout_s") or 120)
try: timeout = int(float(raw_timeout))
except (TypeError, ValueError):
    return f"bash: timeout_s must be a number of seconds, got {json.dumps(raw_timeout)[:200]}; the command was not run"
if timeout < 1 or timeout > 86400:
    return f"bash: timeout_s must be between 1 and 86400 seconds, got {timeout}; the command was not run"

# (c) cwd 与输出文件
cwd = cfg.get("workdir") or "/app"
Path(cwd).mkdir(parents=True, exist_ok=True)      # ★ 目录不存在就建
outfile = self.out_path(k)

# (d) env
env = _shellenv.filter_env(dict(os.environ), cfg.get("shell_environment_policy"))
env["FREEHAND_SESSION"] = str(self.h)             # ★ 在过滤之后强制注入，策略不能删掉它

# (e) 钩子
if self.pre_bash_hook:
    blocked = self.pre_bash_hook(cmd)
    if blocked: return f"bash: blocked by hook: {blocked}"

# (f) 执行
t1 = now()
shell = shutil.which("bash") or shutil.which("sh") or "bash"
with open(outfile, "wb") as f:
    f.write(f"$ {cmd}\n".encode())                # ★ 头部标记，回读时剥掉
    f.flush()
    argv = [shell, "-lc", cmd]
    p = subprocess.Popen(argv, cwd=cwd, stdout=f, stderr=subprocess.STDOUT,
                         stdin=subprocess.DEVNULL, start_new_session=True, env=env)
    with self._cancel_lock:
        self._proc = p
        cancelled = self._cancel.is_set()
    if cancelled:                                  # 启动瞬间已被取消：直接杀组
        try: os.killpg(p.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError): pass
    killed = False
    try:
        rc = p.wait(timeout=timeout)
    except KeyboardInterrupt:                      # 人按 Ctrl-C：子进程自己的 session 收不到，必须手动杀组
        try: os.killpg(p.pid, signal.SIGKILL)
        except ProcessLookupError: pass
        p.wait()
        raise
    except subprocess.TimeoutExpired:
        killed = True
        try: os.killpg(p.pid, signal.SIGKILL)
        except ProcessLookupError: pass
        rc = p.wait()
    finally:
        with self._cancel_lock:
            self._proc = None

self._check_cancel()      # ★ cancel() 杀了它：抛 Cancelled，输出不给模型看

dur = now() - t1
if self.post_bash_hook:
    try: self.post_bash_hook(cmd, rc, dur)
    except Exception: pass                        # 钩子异常吞掉

# (g) 回读
size = outfile.stat().st_size
with open(outfile, "rb") as f:
    if size <= 4_000_000:
        raw = f.read()
    else:
        raw = f.read(2_000_000) + f"\n…[{size - 4_000_000} bytes omitted here; full output: {outfile}]…\n".encode()
        f.seek(size - 2_000_000)
        raw += f.read()
text = raw.decode("utf-8", errors="replace")
prefix = f"$ {cmd}\n"
text = text[len(prefix):] if text.startswith(prefix) else text

meta["bash_calls"] += 1
journal("tool_result", tool="bash", exit_code=rc, killed=killed, duration_s=round(dur, 1),
        chars=len(text), output=str(outfile))

# (h) 截断与尾注
shown = truncate_middle(text, int(cfg.get("tool_output_max_chars") or 40000), str(outfile))
tail = f"[killed after {timeout}s timeout]" if killed else f"[exit {rc}, {dur:.1f}s]"
return (shown.rstrip("\n") + "\n" if shown.strip() else "") + tail
```

### 3.3 回读截断的两级不同阈值（勿混）

| 级别 | 触发 | 行为 | 文案 |
|---|---|---|---|
| 文件回读（1540–1548） | `size <= 4_000_000` 全读；否则读前 2 MB + 后 2 MB | 二进制层，按**字节** | `"\n…[{size - 4_000_000} bytes omitted here; full output: {outfile}]…\n"` |
| 模型可见（1553） | `truncate_middle(text, tool_output_max_chars or 40000, outfile)` | 字符串层，按 **Python 字符数** | `truncate_middle` 见下 |

`truncate_middle`（553–560）原文：

```
if limit <= 0 or len(text) <= limit: return text
head = limit // 2
tail = limit - head
removed = len(text) - head - tail
where = f"; full output: {full_path}" if full_path else ""
return text[:head] + f"\n…[{removed} chars truncated{where}]…\n" + text[-tail:]
```

- `limit` 是字符数（Python `str`），Rust 必须用 `chars().count()` / `char_indices()` 切分，**不能用 byte**
  （中文输出会被截在半个 UTF-8 序列上，且 `removed` 数值会错）。
- `limit <= 0` 表示**不截断**（不是全截断）。
- `head = limit/2` 向下取整，`tail` 拿余数（奇数时 tail 多 1 个字符）。

### 3.4 结果文本拼装

`(shown.rstrip("\n") + "\n" if shown.strip() else "") + tail`

- `shown` 去掉尾部所有换行后补**一个** `\n` 再接尾注；若 `shown` 全空白则不产生正文，直接 `tail`。
- 尾注无前导空格、无前导换行（靠上面那个 `\n` 分隔）；`killed` 时是 `[killed after {timeout}s timeout]`，
  否则 `[exit {rc}, {dur:.1f}s]`（`dur` 保留 1 位小数，秒）。
- 即使 `killed=True`，`rc` 仍是 `p.wait()` 的真实返回码（通常是 -9）。

### 3.5 Rust 侧实现映射

- `start_new_session=True` → `setsid`（Unix）。Windows 无 `killpg`，需 Job Object 或 `taskkill /T`。
- `os.killpg(pid, SIGKILL)` → `kill(-pid, SIGKILL)`；`ProcessLookupError`/`PermissionError` 必须**忽略**。
- `p.wait(timeout)` + `TimeoutExpired` → 带超时的 `waitpid`/`wait_timeout`。
- stdout/stderr 合并且**直接落文件**（不经 pipe），因此不存在 pipe 缓冲死锁；Rust 也应把 `Stdio` 直接给
  `File`，不要 `Stdio::piped()` 后再读。
- `text` 的 `chars` 计数对应 `journal` 的 `chars` 与 `truncate_middle` 的 `removed`。

---

## 4. `status_line()` 逐字符格式（1575–1581）

原文（逐字符）：

```python
def status_line(self) -> str:
    m = self.meta
    cost = f" | ${m['cost_usd']:.2f}" if m.get("cost_known", True) else ""
    window = f" / {int(self.cfg['context_window']):,}" if self.cfg.get("context_window") else ""
    return (f"[harness] turn {m['turn']} | context {m['last_context_tokens']:,}{window} tokens | total in {m['input_tokens']:,} "
            f"(cached {m['cached_tokens']:,}) out {m['output_tokens']:,}{cost} | "
            f"{(now() - m['t0']) / 60:.1f} min elapsed")
```

拼出的完整形状（无 window/cost 时）：

```
[harness] turn {turn} | context {last_context_tokens:,} tokens | total in {input_tokens:,} (cached {cached_tokens:,}) out {output_tokens:,} | {minutes:.1f} min elapsed
```

带 window 与 cost 时：

```
[harness] turn 7 | context 52,301 / 400,000 tokens | total in 128,904 (cached 96,000) out 8,442 | $0.37 | 12.4 min elapsed
```

格式规则：
1. 前缀固定 `"[harness] "`（10 字符），随后 `turn ` + turn 十进制无填充。
2. ` | context ` + `last_context_tokens` **千分位**（`:,`）；若 `cfg.context_window` 为真值，紧跟 `" / "` +
   `int(context_window)` 千分位；然后 `" tokens"`。
3. `" | total in "` + `input_tokens` 千分位 + `" (cached "` + `cached_tokens` 千分位 + `") out "` +
   `output_tokens` 千分位。
4. `cost`：若 `meta.get("cost_known", True)` 为真 → `" | $"` + `cost_usd` **`.2f`**；否则**整段省略**
   （连前面的 `" | "` 一起少掉，结果 `out {n} | {min} min elapsed`）。
5. `" | "` + 已运行分钟 `(now() - meta["t0"]) / 60` 的 **`.1f`** + `" min elapsed"`。
6. 千分位语义：Python `format(x, ",")` = 三位一组逗号分隔，负数 `-1,234`，无 locale 依赖。Rust 需自写或
   `format!("{:,}", n)` 不可用（std 无此），用 `thousands(n)` 辅助，注意负数符号位置。
7. `.2f`/`.1f` 是 Python 的二进制浮点格式化（round-half-even 的影响只在极少数 .x5 边界可见）。若要求逐字节一致，
   Rust `format!("{:.2}", f)` 对 IEEE754 的舍入行为一致（Rust 用正确的舍入），可直接用。
8. `t0` 是 `__init__` 时的 `now()`（epoch 秒），**不从 meta.json 恢复**（`load_state` 是 `meta.update()`，
   磁盘上的 t0 会覆盖）→ 实际 resume 后会接着上次的 t0 计时，elapsed 类是"会话总时长"而非本进程时长。
9. 该字符串既是交给模型的 note（1823），也是日志（1826 去掉前 10 字符）。**两处必须同一函数产出**。
10. `meta["cost_known"]` 只在 `account()` 拿不到任何价格时被设为 `False`（1356），且之后不会被重新置 True。

---

## 5. 模型调用与记账

### 5.1 `credentials(force_refresh=False)`（1084–1093）

```
mode = str(cfg.get("auth") or "auto")
if self.provider.name == _providers.COPILOT: return None, "copilot"
if mode == "google": return _auth.google_token(force_refresh), "google"
if plan_signs(cfg): return _auth.Store().access_token(force_refresh), "chatgpt"
if mode in ("auto", "api_key"):
    key = _providers.api_key(cfg.get("api_key_env") or self.provider.api_key_env)
    if key: return key, "api_key"
return None, "none"
```

返回 `(token, kind)`；`kind ∈ {"chatgpt","api_key","none"}`，`kind` 会写进 `meta["auth"]`（1251）。

### 5.2 `_send_once()`（1123–1143）

```
t1 = now()
self._req, self._summary = None, ""
self._pending_summaries = []
self._response_started = False
self._last_transport = "http"
try:
    out = self.provider.send(self._summary_request or self, token, kind)
except BaseException as exc:
    self._outcome(False, latency_s=round(now()-t1,3), error_type=type(exc).__name__,
                  status=getattr(exc,"status",None), code=getattr(exc,"code",None),
                  error=str(getattr(exc,"body",None) or exc))
    raise
out["_latency_s"] = now() - t1            # 未 round，原始浮点
self._outcome(True, latency_s=round(out["_latency_s"],3), status=out.get("status"),
              output=out.get("output"), usage=out.get("usage"),
              **{k: out[k] for k in ("incomplete_details","refusal","stop_reason") if out.get(k)})
for summary in self._pending_summaries: self.journal("reasoning", text=summary)
self._pending_summaries = []
return out
```

`_outcome(ok, **f)`（1329–1331）：仅当 `self._req is not None` 时转给 `trace.response`。

### 5.3 `account(resp)`（1333–1372）——成本与 token 记账

```
u = resp.get("usage") or {}
inp      = int(u.get("input_tokens") or 0)
cached   = int(((u.get("input_tokens_details") or {}).get("cached_tokens")) or 0)
written  = int(((u.get("input_tokens_details") or {}).get("cache_write_tokens")) or 0)
out      = int(u.get("output_tokens") or 0)
reasoning= int(((u.get("output_tokens_details") or {}).get("reasoning_tokens")) or 0)
priced   = str(cfg.get("model"))
pr = cfg.get("pricing_per_token") or PRICING.get(base_model(priced)) or cached_pricing(priced)
m = meta
reported_cost = u.get("cost_usd")
if pr:                                    # 本地价目表优先
    rate = pr["long"] if pr.get("long") and inp > int(pr.get("long_above") or LONG_CONTEXT_ABOVE) else pr
    plain = max(inp - cached - written, 0)
    cost = (plain * rate.input + cached * rate.cached_input
            + written * rate.get("cache_write", rate.input) + out * rate.output)
    has_cost = True
elif isinstance(reported_cost, (int,float)):
    cost, has_cost = float(reported_cost), True
else:
    cost, has_cost = 0.0, False
    m["cost_known"] = False
m["model_calls"] += 1
m["input_tokens"] += inp
m["cached_tokens"] += cached
m["cache_write_tokens"] = m.get("cache_write_tokens", 0) + written
m["output_tokens"] += out
m["reasoning_tokens"] += reasoning
m["cost_usd"] = round(m["cost_usd"] + cost, 6)      # ★ 每轮 round 到 6 位
m["last_context_tokens"] = inp
self.context_est = None
m["model_latency_s"] = round(m["model_latency_s"] + float(resp.get("_latency_s") or 0), 1)
journal("model_call", request=self._req, model=resp.get("model"), request_model=priced,
        **({"purpose":"compaction"} if self._compacting else {}),
        status=resp.get("status"), input_tokens=inp, cached_tokens=cached, cache_write_tokens=written,
        output_tokens=out, reasoning_tokens=reasoning,
        cost_usd=round(cost,6) if has_cost else None,
        latency_s=round(float(resp.get("_latency_s") or 0),1), incomplete=resp.get("incomplete_details"))
```

要点：
- 长上下文分级：`inp > int(pr.get("long_above") or LONG_CONTEXT_ABOVE)`，`LONG_CONTEXT_ABOVE = 272_000`（99 行）。
  一旦超过，**整次请求的所有 token** 都按 `long` 费率，不是分段计价。
- `plain = max(inp - cached - written, 0)`：普通输入 = 总输入 − 缓存读 − 缓存写，钳到 0。
- `written` 的费率回退顺序：`cache_write` → `input`。
- `cost_known` 一旦置 `False` 就不复位；`meta.cost_usd` 仍照常累加（此时为 0）。
- `last_context_tokens = inp`（**总输入**，含缓存读写），不是"新内容"。
- `account()` 后 `context_est = None`（本轮编辑估算失效，真实 usage 已知）。
- compaction 调用也走这里记账，`journal` 多一个 `purpose:"compaction"`。

### 5.4 `sending()` / `compaction_event()` / `flush_notes()` / `append_note()`

- `sending(body, key, cache_points)`（1324–1327）：provider 在请求即将发出时回调，记 `trace.request`，
  得到本次请求的 `_req` 编号。
- `compaction_event(kind, **f)`（1374–1376）：`journal(kind, **f)` + `observe(kind, **f)`。
- `append_note(text)`（945–948）：`self.provider.add_note(self, text)`，**立即**成为 provider 消息，不进 `notes`。
  注释：developer message；Claude 上在模型可接受处用对话中 system message，否则 user 文本；Chat Completions 用 user 文本。
- `flush_notes()`（950–953）：`if self.notes: append_note("\n".join(self.notes)); self.notes = []`。
  多条 note 合并成**一条**，以 `\n` 连接。

---

## 6. 重试/断线重连状态机

### 6.1 常量（75–88）与默认值（DEFAULT_CONFIG，203–224）

```
RETRY_DELAY_S            = 0.2
CONNECTION_RETRY_DELAY_S = 5.0
NETWORK_ERRORS = (urllib.error.URLError, TimeoutError, ConnectionError, http.client.HTTPException, OSError)
USAGE_LIMIT_CODE = "subscription_sharing_usage_limit_exceeded"
LOCAL_REFUSED_TRIES = 3            # 600 行
LONG_CONTEXT_ABOVE = 272_000
```

`NON_RETRYABLE_CODES`（79–87，逐字）：

```
subscription_sharing_usage_limit_exceeded, subscription_sharing_user_not_eligible,
subscription_sharing_unsupported_capability, subscription_sharing_route_not_supported,
subscription_sharing_invalid_user, chatpass_v2_scope_not_authorized,
chatpass_v2_invalid_authorization_context, insufficient_quota,
quota_exceeded, usage_limit_reached, billing_hard_limit_reached, invalid_api_key,
authentication_error, permission_error, invalid_request_error, context_length_exceeded,
model_not_found, content_policy_violation
```

默认值：`request_max_retries=4`、`stream_max_retries=5`、`unbounded_connection_retries=True`、
`retry_budget_s=None`、`bash_timeout_s=120`、`tool_output_max_chars=40000`、`max_turns=1000`、
`max_cost_usd=None`、`status_line=True`、`progress_updates=False`、`workdir="/app"`、
`keep_reasoning_items=True`、`parallel_tool_calls=True`、`context_window=None`、
`shell_environment_policy=None`、`request_extra=None`。

`retry_delay(attempt)`（657–658）：`RETRY_DELAY_S * 2 ** min(attempt, 32) * random.uniform(0.9, 1.1)`
→ 带抖动的指数退避，`attempt` 上限 32（防溢出），系数 0.9–1.1。

`_retry_limit(key)`（1095–1098）：`min(100, max(0, int(default if value is None else value)))`
—— 显式 `null` 取默认值，钳到 `[0,100]`。

### 6.2 `_backoff(...)`（1100–1115）

```
budget = cfg.get("retry_budget_s")
if budget is not None and self._retry_waited + wait > float(budget): return False    # 预算耗尽 → 放弃
log(f"model call failed ({reason}); retrying in {wait:g}s ({layer} retry {attempt + 1})")
observe("retry", reason=reason, status=status, wait_s=wait, attempt=attempt+1,
        detail=detail[:2000], layer=layer, max_retries=max_retries,
        retry_at=time.time()+wait, waiting_for_network=(layer == "connection"))
self._sleep(wait)                    # 可被 cancel 中断（抛 Cancelled）
self._retry_waited += wait
if status == 429 or (status is not None and status >= 500):
    meta["throttle_waits"] += 1
    meta["throttle_wait_s"] += wait
return True
```

- `{wait:g}` 是 Python `%g` 风格：最多 6 位有效数字、去尾零、不用科学计数法（大数才用）。Rust 需自实现
  等价的 `format_g`，否则日志文案会差（如 `5` vs `5.0`、`0.2` 保留）。
- `throttle_wait_s` 是 float，未 round。
- `budget` 为 `None` 时不限制；`_retry_waited` 每次 `call_model()` 开头重置为 0（1234），即**每次模型调用**独立预算。
- `_sleep`（819–821）：`if self._cancel.wait(seconds): raise Cancelled()` —— 睡眠期间取消会直接抛，不走普通返回。

### 6.3 `_send_request()` — 请求层（1145–1176）

`limit = _retry_limit("request_max_retries")`，`for attempt in 0..=limit`：

| 异常 | 条件 | 动作 |
|---|---|---|
| `HTTPStatusError` | `status < 500` 或 `code ∈ NON_RETRYABLE_CODES` 或 `attempt == limit` | 裸 `raise`（抛原始异常，由 `call_model` 再处理） |
| | 其余 | `wait = retry_after if not None else retry_delay(attempt)`；`_backoff(wait, "HTTP {status}", attempt, status, error_detail(body), layer="request", max_retries=limit)`；False → `raise _gave_up(err)` |
| 网络类 | `not network_error(exc)` | 裸 `raise` |
| | `cause` 是 `SSLCertVerificationError` | `raise ModelError(0, _connection_problem(exc))`（不重试） |
| | `self._response_started`（已开始收流） | `raise StreamInterrupted(_connection_problem(exc))`（交给 `call_model` 的流预算） |
| | `local = refused_here(exc, cfg.api_base)` 且 `attempt >= LOCAL_REFUSED_TRIES - 1`（即第 3 次） | `raise _gave_up(exc, local=True)` |
| | `attempt == limit` | 裸 `raise` |
| | 其余 | `_backoff(retry_delay(attempt), _connection_problem(exc), attempt, layer="request", max_retries=min(limit,2) if local else limit)`；False → `_gave_up(exc)` |

循环走完 `raise AssertionError("request retry loop exhausted")`（1166，正常不可达）。

### 6.4 `call_model()` 三预算叠加（1230–1322）

状态：`force_refresh/refreshed=False`、`unreadable=retries=connection_retries=0`、`limit=stream_max_retries`、
`_retry_waited=0.0`、`last=None`。

每轮：
1. `_check_cancel()`；`retry_after, status, detail = None, None, ""`
2. `credentials(force_refresh)`：
   - `NeedLogin` → 直接抛
   - `AuthError` → `_check_cancel()`；`retries >= limit` 或 `_backoff(retry_delay(retries), f"sign-in refresh: {exc}", retries, max_retries=limit)` 为 False → `raise _gave_up(exc)`；否则 `retries += 1; continue`
3. `force_refresh=False`；`meta["auth"]=kind`；`return _send_request(token, kind)`，异常分类：

| 异常 | 处理 |
|---|---|
| `JSONDecodeError` | `unreadable += 1`；`last = ModelError(200, f"the API returned a response that could not be parsed ({exc})")`；`unreadable > 1` → `raise last`；否则 `reason,status = "the response could not be read", 200` |
| `HTTPStatusError` | `last = ModelError(status, body)`；若 `status==401 and kind in ("chatgpt","google") and not refreshed` → `refreshed=force_refresh=True; continue`；若 `code ∈ NON_RETRYABLE_CODES` → `raise last`；`rate_limit = code in ("rate_limit_exceeded","rate_limit_error")`；除非 `status ∈ {408,409}` 或 `(status==429 and rate_limit)` 或 `((status==429 or status>=500) and retry_after is not None)` → `raise _gave_up(last)`；否则 `retry_after,status = exc...`，`reason=f"HTTP {status}"`，`detail=error_detail(body)` |
| `StreamFailure` | `last = ModelError(429 if code==USAGE_LIMIT_CODE else 200, body)`；`code ∈ NON_RETRYABLE_CODES` 或 `image_input_error(body)` 或 `_compaction.overflow(last)` 或 (`edited_pending` 且 `last.rejects_transcript_edit()`) → `raise last`；`retry_after = exc.retry_after`；`code ∈ {"server_overloaded","policy_capacity_unavailable"}` 且 `retry_after is None` → `raise last`；`status,reason,detail = last.status, f"the stream failed ({exc.code})", error_detail(exc.body)` |
| `StreamInterrupted` | `last, reason = exc, _connection_problem(exc)`；`detail = str(exc)` |
| `Cancelled` | 直接抛 |
| 网络类 | `last, reason = exc, _connection_problem(exc)`；`refused_here` → `raise _gave_up(local=True)`；`not network_error` → 抛；若 `connection_failure(exc) and cfg.get("unbounded_connection_retries", True)`：`wait = min(CONNECTION_RETRY_DELAY_S * 2 ** min(connection_retries,4), 60.0)`，`_backoff(wait, reason, connection_retries, detail=reason, layer="connection")` 为 False → `break`，否则 `connection_retries += 1; continue` |
| 其它 `Exception` | `_check_cancel(); raise` |

4. `_check_cancel()`
5. **流预算耗尽**（`retries >= limit`）：
   - 若 `_last_transport == "websocket"` 且 `not _ws_off`：
     - `retry_after is not None` 时再 `_backoff(retry_after, reason, retries, status, detail, max_retries=limit)`，False → `break`
     - `fallback_http(detail or reason)`；`retries = 0`；`continue`（**换成 HTTPS 后重新给满 stream 预算**）
   - 否则 `break`
6. `wait = retry_after if retry_after is not None else retry_delay(retries)`；`_backoff(...)` 为 False → `break`；`retries += 1`
7. 循环外 `raise self._gave_up(last)`

`fallback_http(detail)`（1117–1121）：`_ws_off = True`；
`message = "Falling back from WebSockets to HTTPS transport."`；`log(f"{message} {detail}")`；
`observe("transport_fallback", message=message, detail=detail[:2000])`。

`_gave_up(last, local=False)`（1178–1193）：

```
waited = f"after retrying for {self._retry_waited:.0f}s"
if isinstance(last, ModelError):      err = ModelError(last.status, last.body)
elif local:
    where = urlparse(cfg.api_base or "")
    err = ModelError(0, f"nothing is listening at {where.netloc or where.path} (the connection was refused). "
                        "That address is on this machine: start the server there (a gateway such as LiteLLM, "
                        "or Ollama), or point api_base at the right port. Not retried for longer, because "
                        "waiting does not start a server")
else:                                 err = ModelError(0, _connection_problem(last))
err.retried_s = self._retry_waited
log(f"model call failed {waited}: {err}")
return err
```

三层预算的交互总结（Rust 必须保留的语义）：

```
请求层：最多 request_max_retries+1 次尝试（每次尝试内部自带 5xx/429 重试）
流层  ：一次"流会话"最多允许 stream_max_retries 次重连（retries），websocket 失败后给予一次
        fallback+重置；预算可以因 401-ChatGPT 刷新或 AuthError 而消耗（共用一个 retries 计数器）
连接层：unbounded_connection_retries=True 时无限重连（等待 5→10→20→40/60s 封顶），
        但每次 _backoff 都受 retry_budget_s 总等待预算与 cancel 约束
```

`connection_failure`（661–664）判定：`cause` 是 `ConnectionError`/`socket.gaierror`，或 errno ∈
`{ENETDOWN, ENETUNREACH, EHOSTUNREACH}`。只有这类才算"网络断了"，才能进无限重连；
超时（`TimeoutError`）属于网络错误但**不**无限重连（走流预算）。

### 6.5 400/溢出等可恢复错误（run_turn 内，1695–1753）

`call_model()` 抛 `ModelError` 后按**严格顺序**匹配，命中即处理并 `continue`（回到 while 顶部，`turn` 会再 +1）：

1. `exc.status == 400` 且 `re.search(r"\beffort\b|\breasoning_effort\b", exc.body, re.I)` →
   `return "error", failure_text(exc)`（不修不重试；注释：改对话或丢思考都修不好）。
2. `compaction enabled` 且 `_compaction.overflow(exc)`：
   - 若 `not overflow_compacted` 且 `compact_context(force=True)` 成功 → `overflow_compacted = True; continue`
   - 否则 `return "context_full", f"the context no longer fits the model's window{window} tokens (last request: {m['last_context_tokens']:,} tokens before this turn)"`
     其中 `window = f" of {int(cfg['context_window']):,}" if cfg.get("context_window") else ""`
3. `exc.rejects_transcript_edit()` 且有 `transcript.last_good.json` 且 `edited_pending` → 回滚（§2.3）并 `continue`；原因是 `HTTP {status}`（400/422）或 `stream validation`
4. `exc.status == 400` 且 `UNPAIRED.search(exc.body)` 且 `repair_tool_pairs()` 返回非 0 → `continue`
5. 图片剥除：`(((status in (400,422)) and re.search(r"image|vision|multimodal", body, re.I)) or (status==200 and image_input_error(body)))` 且 `provider.strip_images(items)` 为真：
   - `status in (400,422)` 时 `append_note(f"[harness] the API rejected an attached image (HTTP {exc.status}), so every image attached so far was removed from your transcript. Inspect such files with bash before viewing them. Error: " + exc.body[:1000])`
   - `journal("image_strip", error=exc.body[:1000])`；`save_transcript()`；`save_meta()`；`continue`
6. reasoning 剥除：`status==400` 且 `re.search(r"reasoning|encrypted|thinking|signature|thought", body, re.I)` 且 `provider.strip_reasoning(items)`：
   - `append_note("[harness] the API rejected earlier reasoning items (HTTP 400), so they were removed from your transcript. Error: " + exc.body[:1000])`
   - `journal("reasoning_strip", ...)`；save；`continue`
7. `exc.code == USAGE_LIMIT_CODE` →
   `return "stopped_usage_limit", ("Usage limit reached on your ChatGPT plan (or on Freehand's share of it). Manage usage: {_auth.USAGE_URL}")`
8. `exc.code == "context_length_exceeded"` 或 `re.search(r"context (length|window)|maximum context|prompt is too long|input token count.*exceeds|exceeded the model's context size", body, re.I)` →
   `return "context_full", f"the context no longer fits the model's window{window} tokens (last request: {m['last_context_tokens']:,} tokens before this turn)"`
9. 兜底 `return "error", failure_text(exc)`

`UNPAIRED`（382–384）正则原文：

```
`tool_use` ids were found without `tool_result` blocks|No tool output found for function call|
must be followed by tool messages responding to each|number of function response parts|
not the same number of function calls and responses
```

### 6.6 `failure_text(exc)`（1195–1228）全部文案

前置：`host = urlparse(cfg.api_base or "").hostname or "the service"`；
`detail = error_detail(exc.body) if exc.status else exc.body`；
若 `detail` 不以 `. ! ?` 结尾且不以链接结尾（`re.search(r"https?://\S+$", detail)`）→ 补 `"."`；
`chatgpt = meta.get("auth") == "chatgpt"`；`env = cfg.api_key_env or provider.api_key_env`；
`retried = f", still after retrying for {exc.retried_s:.0f}s" if exc.retried_s else ""`。

| status | 返回 |
|---|---|
| 0 | `f"No answer from {host}{retried}: {detail}"` |
| 401 | `f"{host} did not accept the {'ChatGPT sign-in' if chatgpt else 'API key'} (HTTP 401): {detail} {fix}"`，`fix` = chatgpt 时 `f"Run {login_hint} to sign in again."`，否则 `f"Check the key in ${env}, or save a new one with {login_hint}."` |
| 402 或 `code=="insufficient_quota"` | `f"{host} says the account has no credit or quota left (HTTP {status}): {detail}"` |
| 403 | `f"{host} refused the request (HTTP 403): {detail}"` |
| 404 | `f"{host} does not know the model {cfg.model!s} or the address (HTTP 404): {detail} Pick another model with /model, or check api_base."` |
| 413 | `f"The request is too large for {host} (HTTP 413): {detail}"` |
| 429 | `f"{host} is limiting requests from this account (HTTP 429){retried}: {detail}"` |
| >=500 | `f"{host} is failing (HTTP {status}){retried}: {detail}"` |
| 200 | `f"{host} sent a reply that could not be read{retried}: {detail}"` |
| 其它 | `f"{host} answered HTTP {status}: {detail}"` |

`login_hint` 默认 `` "`freehand login`" ``（749 行），界面会改成 `/login`。

### 6.7 `handle_refusal(resp)`（966–986）

```
details = resp.get("refusal")
output = resp.get("output")
if details is None and isinstance(output, list):
    for item in output:
        if item.get("type") == "message" and any(p.get("type") == "refusal" for p in item.get("content") or []):
            details = {"type": "refusal"}; break
if details is None: return None
category = details.get("category") if isinstance(details, dict) else None
journal("refusal", details=details, discarded_blocks=len(resp.get("output") or []))
trace.note(self._req, "refusal", category=category, discarded_blocks=len(resp.get("output") or []))
log(f"classifier refusal [{category or 'unknown'}] on {cfg['model']}: stopped")
return ("the model's safety classifier declined this turn" + (f" ({category})" if category else "")
        + "; nothing from that response was kept or run")
```

拒答时**不**把任何东西写进 transcript，也不 `account()`（1761 在 1757 之后？不：`account` 在 1757，拒答检查在
1761 —— 所以**已经记账**，但 transcript 不写入；耗的 token 仍计费）。注意顺序：`account(resp)` → `handle_refusal`
→ 拒答则 `save_transcript/save_meta` 后 `return`。

---

## 7. 取消（cancel）与 steer / `_inbox`

### 7.1 线程对象（728–738）

- `_cancel: threading.Event` —— 被另一线程 set，每个步骤检查
- `_cancel_lock: threading.Lock` —— 同步 `cancel()` 与 `_proc`/`_abort` 的注册
- `_proc: Popen|None` —— 正在跑的 bash
- `_resp` —— 打开的模型响应（可 cut）
- `_abort: Callable|None` —— 在 header 到达前切 socket
- `_steer: Any` —— 可 steer 调用期间"往响应里塞一句话"的函数
- `_inbox: list[(text, images)]`、`_inbox_lock`

### 7.2 `cancel()`（791–813）

```
with _cancel_lock:
    _cancel.set()
    proc, resp, abort = _proc, _resp, _abort
if proc is not None:
    try: os.killpg(proc.pid, SIGKILL)
    except (ProcessLookupError, PermissionError): pass
if abort is not None:
    try: abort()
    except Exception: pass
elif resp is not None:
    try: resp.fp.raw._sock.shutdown(socket.SHUT_RDWR)   # 解开阻塞在网络 read 上的线程
    except Exception:
        try: resp.close()
        except Exception: pass
```

`reset_cancel()`（777–779）：持锁 `_cancel.clear()`。
`_set_abort(fn)`（781–789）：持锁设置；若 `fn` 非空且已 cancelled，**锁外**立即调用一次 `fn()`（吞异常）。
`_check_cancel()`（815–817）：`if _cancel.is_set(): raise Cancelled`。
`_sleep`（819–821）：`if _cancel.wait(seconds): raise Cancelled`。

语义要点：`cancel()` 自身的异常全部吞掉——它是 UI 线程调用的，不能因为进程已退就炸。杀的是**进程组**，
所以 `start_new_session=True` 创建的子进程树整体被杀。

### 7.3 `_inbox` / steer 语义

`queue_message(text, images=None)`（823–830）：

```
with _inbox_lock:
    _inbox.append((text, list(images or [])))
    # 不让后来的纯文本 steer 抢在等待下一次调用的图片消息前面
    steer = self._steer if not any(parts for _, parts in _inbox) else None
if steer is not None: steer(text)
```

- 只有**整个 inbox 都没有带图片的消息**时，才尝试实时 steer（把文本塞进正在跑的响应）。
- `_steer` 为 None（当前调用不可 steer 或没有活动调用）时，消息留在 inbox，下一轮 `take_pending()` 取。

`steered(texts)`（832–840）——运行中的响应已吃进去的消息：

```
with _inbox_lock:
    for text in texts:
        if (text, []) in _inbox: _inbox.remove((text, []))     # 只移除「无图片」的精确匹配，每个一次
for text in texts:
    journal("user", text=text, queued=True, steered=True)
    observe("delivered", text=text, steered=True)
```

`unqueue(text)`（842–852）——撤回：

```
with _inbox_lock:
    for i in range(len(_inbox)-1, -1, -1):          # 从后往前，取"最新"一条匹配
        queued, images = _inbox[i]
        if queued == text:
            if self._steer is not None and not images: return False   # 可能已被传输层拿走
            del _inbox[i]; return True
    return False
```

`take_pending(limit=None)`（854–859）：持锁 `taken = _inbox[:limit]`；`del _inbox[:limit]`；返回 `taken`
（保持投递顺序）。
`take_inbox()`（861–863）：只取文本部分。
`resp["_steered"]` 在 1755–1756 交给 `steered()`（在 `account()` 之前）。

Rust 侧：`_inbox` 用 `Mutex<Vec<(String, Vec<Json>)>>`；`_steer` 用 `Arc<Mutex<Option<Box<dyn Fn(&str)>>>>` 或
channel；`(text, []) in _inbox` 是**元组相等**（文本完全相同且图片列表为空），Rust 用 `iter().position(|(t,i)| t==text && i.is_empty())`。

### 7.4 `interrupted()`（1651–1660）

人主动停止后由界面调用，把悬空 tool call 补成 result、加一条 note、清 cancel、落盘：

```
for call_id in provider.open_calls(items):
    items.append(provider.tool_result(call_id, "[interrupted by the user before this finished]"))
notes.append("[harness] the user interrupted your previous turn.")
journal("interrupt")
meta["status"] = "idle"
_cancel.clear()
save_transcript(); save_meta()
```

`turn` 不递增，`edited_pending` 不变。

### 7.5 `_session_lock()`（1557–1572）

```
if fcntl is None: yield; return            # Windows 无 fcntl：不加锁
state_dir.mkdir(parents=True, exist_ok=True)
with open(state_dir/"session.lock", "a+") as f:
    try: fcntl.flock(f, LOCK_EX | LOCK_NB)
    except BlockingIOError:
        raise SessionBusy(f"session {self.h.name} is already running in another Freehand process")
    try: yield
    finally: fcntl.flock(f, LOCK_UN)
```

Rust：Unix 用 `flock(LOCK_EX|LOCK_NB)`，Windows 用 `LockFileEx`（共享/独占）+ `ERROR_LOCK_VIOLATION` →
等价 `SessionBusy`。**注意 Python 在 Windows 上是完全跳过的**，移植时若要跨平台一致，应显式决定：
保持"Windows 不加锁"，或用跨平台锁（行为变严）。

---

## 8. crash / resume / restarts

### 8.1 meta 计数（716–725，原文）

```
"turn": 0, "t0": now(), "status": "running", "finish_summary": None, "model_calls": 0,
"input_tokens": 0, "cached_tokens": 0, "cache_write_tokens": 0, "output_tokens": 0, "reasoning_tokens": 0,
"cost_usd": 0.0,
"last_context_tokens": 0, "model_latency_s": 0.0, "throttle_waits": 0, "throttle_wait_s": 0.0,
"tool_calls": 0, "bash_calls": 0, "patches": 0, "images": 0,
"restarts": 0, "crashes": 0, "transcript_edits": 0, "config_reloads": 0, "prompt_reloads": 0,
"src_hash": "", "transcript_sha": "", "version": VERSION, "cost_known": True,
"session_id": uuid.uuid4().hex, "auth": None,
```

本范围内实际递增的计数：

| 计数 | 递增点 |
|---|---|
| `turn` | 1682（每轮模型调用前 +1） |
| `model_calls` / `input_tokens` / `cached_tokens` / `cache_write_tokens` / `output_tokens` / `reasoning_tokens` / `cost_usd` / `last_context_tokens` / `model_latency_s` | `account()` 1357–1366 |
| `tool_calls` | 1802（**在结果计算之后、执行之前**，未知工具/参数错误也计） |
| `bash_calls` | 1551（命令执行且输出处理后，**取消路径不计**） |
| `transcript_edits` | 1025。1025 是 `load_transcript_if_edited` 采纳编辑处，`+= 1`。 |
| `crashes` | 1842（`main()`） |
| `throttle_waits` / `throttle_wait_s` | 1112–1114（`_backoff`，status 429 或 >=500） |
| `cost_known` | 只置 False（1356） |
| `auth` | 1251 |
| `src_hash` | 1599（`start()`） |

**`restarts` 在 runtime 内没有任何递增点**（全仓 grep 只有 722 行初始化）。它由外部/更上层写入 meta 后
`load_state()` 的 `meta.update()` 带进来。Rust 移植时**不要**凭空加递增逻辑；若上层（cli/ui/server）用了它，
那是另一模块的职责。

### 8.2 `main()`（1832–1850）

```
agent = Agent()
try:
    return agent.run()
except SystemExit:
    raise
except BaseException:
    tb = traceback.format_exc()
    agent.log("crash:\n" + tb)
    agent.meta["status"] = "error"
    agent.meta["crashes"] += 1
    agent.meta["finish_summary"] = "harness process crashed; see .state/last_error.txt"
    try:
        agent.save_transcript(good=False)     # ★ 不覆盖 last_good
        agent.save_meta()
    except Exception:
        pass
    (agent.state_dir/"last_error.txt").write_text(tb, encoding="utf-8")
    return 1
```

- 捕获 `BaseException`（含 `Cancelled`、`KeyboardInterrupt`）。
- `save_transcript(good=False)` + `save_meta()` 自身失败也吞掉，保证 `last_error.txt` 一定写。
- `SystemExit` 原样重抛。
- 注意：`crashes` 与 `status=error` 写在**可能已损坏**的 state 上，`save_transcript` 可能抛（被内层 try 吞）。

### 8.3 恢复流程

1. `load_state()`：`meta.update(磁盘 meta)`；`edited_pending = meta["transcript_edit_pending"]`；读 transcript.json
   （坏则用 last_good，`transcript_sha=""`）；`saved_len=len(items)`。
2. `start()`：`repair_tool_pairs()` —— 崩溃时悬空的 tool call 补 `NO_RESULT` 并写 note，否则下一次请求必然 400。
3. `run()` 续跑：不重建首条消息，直接 `run_turn`；`turn` 从磁盘值继续，`max_turns` 是整会话累计。
4. `sync()`（交互式）：另一进程写过 meta 且磁盘 transcript 与其 hash 一致 → 整份 `load_state()` 重载，`context_est=None`。

**journal 与恢复**：`journal()`（880–883）每条含 `ts`（round 3）、`turn`（当前 meta 值）、`kind`、其余字段；
以追加方式写 `journal.jsonl`，`ensure_ascii=False`。启动时不读 journal（只做审计/回放）。

---

## 9. 首次消息、context_block 与 AGENTS.md 注入点

**结论：环境块与 AGENTS.md 不在本文件范围内，`agent.py` 完全不做这些注入。**

- `run()`（1604–1616）：headless 的首条 user item 就是 `h/task.md` 的全文（不存在时 `"No task given."`）。
  `task.md` 由 `src/freehand/cli.py:363`（不信任目录）与 `cli.py:461`（信任目录）写成
  `sess.context_block(work, project=...) + CHECK_TASK`。
- `submit()`（1628–1649）：交互式首条消息由调用方拼好再传入。`src/freehand/ui.py:1908` 与
  `src/freehand/control.py:678` 都是 `text = session.context_block(self.cwd, project=trusted) + text`。
- `context_block` 实现在 `src/freehand/session.py:1054`，默认 `max_chars=40000`，内容含：cwd/平台/日期等环境信息、
  `$FREEHAND_HOME/AGENTS.md`（`session.py:825`）、项目 `AGENTS.md` 或 `CLAUDE.md`
  （`PROJECT_FILES = ("AGENTS.md","CLAUDE.md")`，`session.py:51`，从仓库根到 cwd 由外向内，`session.py:799`）、
  skills 目录、MCP server 清单。`project=False`（不信任目录）时不含项目 AGENTS.md 与 skills。
- `agent.py` 内唯一与"首条消息"相关的自身逻辑是 `load_prompt()`（905–917）：把 `prompt.md` 里的
  `{transcript_path}` 替换为 `h/transcript.json` 的**真实绝对路径**，`{image_part}` 替换为
  `self.provider.image_part`；若 `cfg["progress_updates"] is True`，把 `_progress.PROMPT` **追加**到系统提示尾部。
- 因此 Rust 侧若要把 `context_block` 也移植，应放在 `session` 模块而不是 agent loop。

---

## 10. `progress.py` 全文移植（52 行）

常量（逐字，注意 `PROMPT` 前后各有一个换行、`REMINDER` 无 `[harness] ` 缺失、大写 `The`）：

```python
PROMPT = """
## Progress updates
Before your first tool call, state in one sentence what you are about to do. While working, give short updates at
key moments: when you find something, change direction, or hit a blocker. Brief is good; silent is not. One sentence
per update is almost always enough. Use the person's language.
Share useful findings, decisions and next steps, not your internal deliberation. Group related operations into one
update rather than narrating each tool call. Do not invent progress or repeat an update when nothing has changed.
Before a lengthy operation, briefly say what you are doing and why. If work remains, include your update with the
next tool call in the same response: a reply without a tool call ends your turn. Finish with the result, not a promise
to keep working.
"""
```

注意 `PROMPT` 以 `"\n## Progress updates\n"` 开头、以 `"\n"` 结尾（三引号首行换行 + 末行换行）。

```python
REMINDER = ("[harness] The user hasn't heard from you in a while. As you continue, keep them updated when there's "
            "something to tell: a finding, a change of plan, or a blocker. One short sentence is enough; don't "
            "narrate internal deliberation or invent progress. If work remains, include the update with your next "
            "tool call in the same response.")
SILENT_RESPONSES = 5
SILENT_SECONDS = 60
MAX_REMINDERS = 3
```

完整拼接后的 `REMINDER` 单行文本：

```
[harness] The user hasn't heard from you in a while. As you continue, keep them updated when there's something to tell: a finding, a change of plan, or a blocker. One short sentence is enough; don't narrate internal deliberation or invent progress. If work remains, include the update with your next tool call in the same response.
```

`Reminder` 类（27–52）：

```
__init__(clock=None):
    self.clock = clock or time.monotonic      # ★ monotonic，不是 wall clock
    self.since = clock(); self.silent = 0; self.sent = 0

observe(text):
    if text.strip(): self.since = clock(); self.silent = 0; self.sent = 0    # ★ 有实质回复 → 归零计时与配额
    else: self.silent += 1

note() -> str|None:
    if not self.silent or self.sent >= MAX_REMINDERS: return None
    if self.silent < SILENT_RESPONSES and self.clock() - self.since < SILENT_SECONDS: return None
    self.sent += 1
    # 从这个提醒重新计时，而不是从最初那次更新，避免基于时间的提醒堆积
    self.silent = 0
    self.since = self.clock()
    return REMINDER
```

语义要点：
- `silent` 计"连续无正文回复"的**次数**；`note()` 的条件是 **`silent >= 5` 或距上次实质输出 >= 60 秒**，二者满足其一，
  且 `sent < 3`。
- 只有 `text.strip()` 非空才算"有输出"并重置 `sent`——所以一次 turn 内最多 3 条，但拿到实质回复后可再拿 3 条。
- 触发点：`run_turn` 每轮 `progress.note()`（1687–1692），在 `turn += 1` 与 compaction 之后、`call_model` 之前；
  `progress.observe(reply)` 在 1784–1785（空回复重试分支之前不调用）。
- reminder 走 `append_note`（**直接**进 provider，不进 `notes`），随后 `journal("progress_reminder", count=progress.sent)` 并
  `save_transcript()`。
- `PROMPT` 只在 `cfg["progress_updates"] is True` 时由 `load_prompt()` 追加到系统提示（916–917）；
  `progress` 对象也只在同一条件为真时创建（1667）。
- Rust 用 `Instant` 对应 `time.monotonic()`。

---

## 11. `shellenv.py` 全文移植（43 行）

```
CORE_ENV = {"HOME", "LANG", "LC_ALL", "LC_CTYPE", "LOGNAME", "PATH", "SHELL", "TERM", "TMPDIR",
            "USER", "TZ", "FREEHAND_HOME", "FREEHAND_SESSION"}
DEFAULT_ENV_EXCLUDES = ("*KEY*", "*SECRET*", "*TOKEN*")

filter_env(env, env_policy=None):
    if not isinstance(env_policy, dict) or not env_policy: return dict(env)    # 无策略 = 全量继承
    inherit = str(env_policy.get("inherit") or "all").lower()
    if inherit == "none":      out = {}
    elif inherit == "core":    out = {k:v for k,v in env.items() if k in CORE_ENV}
    else:                      out = dict(env)                                # 含 "all" 与任何未知值
    ignore_defaults = env_policy.get("ignore_default_excludes", True)
    excludes = list(DEFAULT_ENV_EXCLUDES) if ignore_defaults is False else []
    excludes += [str(p) for p in (env_policy.get("exclude") or []) if isinstance(p, str)]
    if excludes:
        pats = [p.upper() for p in excludes]
        out = {k:v for k,v in out.items() if not any(fnmatch.fnmatchcase(k.upper(), p) for p in pats)}
    only = [str(p).upper() for p in (env_policy.get("include_only") or []) if isinstance(p, str)]
    if only:
        out = {k:v for k,v in out.items() if any(fnmatch.fnmatchcase(k.upper(), p) for p in only)}
    for k, v in (env_policy.get("set") or {}).items():
        if isinstance(k, str) and v is not None: out[k] = str(v)
    return out
```

要点（Rust 易错）：

1. **默认不排除任何变量**：`ignore_default_excludes` 默认 `True`，意味着 `exclude` 为空 → 不应用 `*KEY*` 等默认排除。
   只有显式设 `ignore_default_excludes: false` 才启用 `DEFAULT_ENV_EXCLUDES`。策略为空 dict / None → 原样返回。
2. 匹配用 `fnmatch.fnmatchcase`（**大小写敏感**），但两边都 `upper()` 后比较 → 实际大小写不敏感。
   `fnmatch` 语义：`*` 任意串、`?` 单字符、`[seq]` 字符集；Rust 需等价 `glob` 匹配（不能直接用 `Path::matches`，
   它不是 path 匹配而是字符串匹配，且 `/` 不特殊）。
3. `exclude` 与 `include_only` 都**不支持非字符串元素**（静默丢弃，不报错）。
4. `set` 里键必须是 str、值非 None（`0`/`False` 会被 `str()` 后写入，如 `"0"`、`"False"`）。
5. 执行顺序固定：inherit 选择 → exclude → include_only → set。`set` 最后，所以能加回被排除的键。
6. 文件头注释原文（3–5 行）：Freehand 不沙箱命令，这不是安全边界；它只是替要求如此的人把 API key/token
   挡在命令之外，避免模型在输出里偶然看到。

调用点（1491–1492）：`filter_env(dict(os.environ), cfg.get("shell_environment_policy"))`，然后
**无条件** `env["FREEHAND_SESSION"] = str(self.h)`（在过滤之后覆盖），所以即便 `inherit=none` 也会有它。

---

## 12. 内部辅助（本范围内，容易被漏）

### 12.1 `journal()`（880–883）

```
rec = {"ts": round(now(), 3), "turn": self.meta["turn"], "kind": kind, **fields}
open(log_dir/"journal.jsonl", "a", utf-8).write(json.dumps(rec, ensure_ascii=False) + "\n")
```

- 每调用一次开一次文件（追加），无缓冲问题；Rust 可用每行 append。
- `ts` 是 **wall clock**（`time.time()`），round 到毫秒；`turn` 取写时瞬时值。
- `kind` 是第二个位置参数；`**fields` 里同名字段会覆盖 `ts`/`turn`/`kind`（Python dict 展开在后）。

### 12.2 `log()` / `observe()`（761–774）

- `log(msg)`：`line = f"{time.strftime('%H:%M:%S')} {msg}"`；追加 `log/harness.log`（UTF-8）；若
  `log_to_stderr` 则 `print(line, file=sys.stderr, flush=True)`；最后 `observe("log", message=msg)`（注意
  observe 收到的是**不带时间戳**的原文）。
- `observe(kind, **data)`：`observer` 存在则调用，**异常全部吞掉**（显示层的 bug 不能停 agent）。

### 12.3 `_on_stream(kind, data)`（865–878）

```
self._check_cancel()
if self._compacting: return
if kind == "response.reasoning_summary_text.delta":
    self._summary += str(data.get("delta") or "")
elif kind == "response.reasoning_summary_part.done" and self._summary:
    self.trace.note(self._req, "summary", text=self._summary)
    # 失败尝试的思考不能重载会话后重现
    self._pending_summaries.append(self._summary[:20000])
    self._summary = ""
if self.stream_listener: self.stream_listener(kind, data)
self.observe("stream", event=kind, data=data)
```

要点：compaction 期间的流事件被丢弃；reasoning summary 只在 `part.done` 时落 `_pending_summaries`
（截 20000 字符），由 `_send_once` 在成功后 `journal("reasoning")` 后清空（1140–1142），
所以**失败的尝试不会留下思考记录**。

### 12.4 `load_config()`（885–903）

```
p = h/"config.json"
try: raw = p.read_bytes()
except FileNotFoundError: raw = write_json(p, DEFAULT_CONFIG)     # 首次运行写默认
try:
    data = json.loads(raw.decode("utf-8"))
    if not isinstance(data, dict): raise ValueError("config.json must be a JSON object")
    _compaction.validate(data.get("compaction"))
    if "progress_updates" in data and type(data["progress_updates"]) is not bool:
        raise ValueError("progress_updates must be true or false")
except Exception as exc:
    notes.append(f"[harness] config.json is not valid JSON ({exc}); the previous settings stay in effect.")
    return                                     # ★ 保留旧 cfg，不部分应用
cfg = dict(DEFAULT_CONFIG); cfg.update(data)   # 浅合并：顶层键覆盖
self.cfg = cfg
```

要点：`progress_updates` 必须严格 `bool`（`type(...) is not bool`，所以 `1`/`"true"` 都非法）；
`compaction` 段交给 `_compaction.validate`；任何异常都是**整体回退**，不部分生效。`DEFAULT_CONFIG` 是浅拷贝后
`update`，嵌套 dict（如 `pricing_per_token`）是整段替换而非深合并。

### 12.5 `load_prompt()`（905–917）

```
try: raw = (h/"prompt.md").read_bytes()
except FileNotFoundError:
    raw = b"You are a coding agent.\n"
    p.write_bytes(raw)                          # 写出默认 prompt
self.prompt = (raw.decode("utf-8").replace("{transcript_path}", str(h/"transcript.json"))
               .replace("{image_part}", self.provider.image_part))
if cfg.get("progress_updates") is True: self.prompt += _progress.PROMPT
```

注意替换顺序与"全量替换"（`str.replace` 替换所有出现），且 `progress` 段**追加在末尾**。

### 12.6 `compact_context(force=False)`（1378–1469）

触发条件（1379–1388）：`opts = _compaction.settings(cfg)`；`not enabled` → False；
`before = context_tokens(self)`；`limit = threshold(cfg, opts)`；`not force and (limit is None or before <= limit)` → False；
`prepared = prepare(items, opts["keep_recent_tokens"])` 为 None → False。

主体：

```
_check_cancel()
original, original_cfg = items, cfg
last_context, context_est = meta["last_context_tokens"], self.context_est
original_sha = self.transcript_sha
observe("compaction_start", tokens_before=before, reason="overflow" if force else "threshold")
summary = ""
try:
    self._compacting = True
    request = self._summary_request = _compaction.SummaryRequest(self)
    parts = []
    tasks = [(prepared["history"], prepared["previous"], False)]
    if prepared["prefix"]: tasks.append((prepared["prefix"], "", True))
    for messages, previous, split in tasks:
        if not messages and not previous: continue
        content = _compaction.prompt(messages, provider, previous, split)
        request.items = [provider.user([{"type":"input_text","text":content}])]
        cap = int(original_cfg.get("max_output_tokens") or 16384)
        window = original_cfg.get("context_window")
        if window:
            cap = min(cap, int(window) - _compaction.estimate(request.items)
                      - _compaction.estimate(request.prompt) - 1024)
        if cap < 256: raise ValueError("not enough context space to generate a summary")
        extra = dict(original_cfg.get("request_extra") or {})
        for key in ("tools","tool_choice","parallel_tool_calls","messages","input","system",
                    "instructions","max_tokens","max_completion_tokens","max_output_tokens",
                    "response_format","text"):
            extra.pop(key, None)
        request.cfg = {**original_cfg, "max_output_tokens": cap, "mid_turn_steering": "off",
                       "parallel_tool_calls": True, "request_extra": extra}
        resp = self.call_model()
        self.account(resp)
        meta["last_context_tokens"], self.context_est = last_context, context_est   # 摘要调用不改变真实上下文
        _, calls, reply = provider.digest(resp, False)
        if (resp.get("status") != "completed" or calls or not reply.strip()
                or resp.get("refusal") or resp.get("stop_reason") == "refusal"
                or any(p.get("type") == "refusal" for item in resp.get("output") or []
                       if isinstance(item, dict) for p in item.get("content") or [] if isinstance(p, dict))):
            raise ValueError("the summary was empty, incomplete, refused, or contained tool calls")
        parts.append(("## Current Task (Early Messages)\n" if split else "") + reply.strip())
    summary = "\n\n".join(parts)
except Cancelled:
    raise
except (ModelError, _auth.NeedLogin, ValueError, OSError) as exc:
    # 错误不进模型上下文；人的原始历史仍是权威
    error = self.failure_text(exc) if isinstance(exc, ModelError) else str(exc)
    self.compaction_event("compaction_failed", error=error)
    return False
finally:
    self._compacting = False
    self._summary_request = None
    meta["last_context_tokens"], self.context_est = last_context, context_est
    self.save_meta()
_check_cancel()
replacement = [provider.user([{"type":"input_text","text":
                               _compaction.PREFIX + summary + _compaction.SUFFIX}]), *prepared["kept"]]
if not summary or _compaction.estimate(replacement) >= _compaction.estimate(original):
    self.compaction_event("compaction_failed", error="the summary would not reduce the context")
    return False
# 并发 transcript 编辑必须胜过旧版本的摘要
self.load_transcript_if_edited()
if self.transcript_sha != original_sha:
    self.compaction_event("compaction_failed", error="the transcript changed while summarizing; kept the edit")
    return False
archive = out_dir / f"compaction-{meta['turn']:04d}-{uuid.uuid4().hex[:8]}.json"
write_json(archive, {"items": original})
self.trace.edit(meta["turn"], "compaction", original, replacement)
self.items = replacement
self.request_ends = []
meta.pop("compaction_usage", None)
self.context_est = _compaction.context_tokens(self)
self.edited_pending = True
self.save_transcript(); self.save_meta()
self.compaction_event("compaction", tokens_before=before, estimated_tokens_after=self.context_est,
                      old_items=len(original), new_items=len(replacement), archive=str(archive),
                      reason="overflow" if force else "threshold")
return True
```

移植要点：
- `cap` 与 `_summary_request` 的改写只影响摘要请求；`finally` 里必须**恢复** `last_context_tokens`/`context_est`
  （摘要调用会污染真实上下文计数）。
- `request.cfg` 是 `{**original_cfg, ...}` 的新 dict，**不改 `self.cfg`**；`mid_turn_steering` 强制 `"off"`，
  `parallel_tool_calls` 强制 `True`，并从 `request_extra` 删除 13 个键（`tools`…`text`）。
- 摘要响应判定用 `status != "completed"`（其它地方是 `!= "incomplete"`，别搞混）。
- `summary` 为空或替换后不更小 → 失败（不落盘）。
- 并发编辑保护：`load_transcript_if_edited()` 后比较 `transcript_sha` 与 `original_sha`，不等则放弃摘要
  （"the transcript changed while summarizing; kept the edit"）。
- 归档文件名：`compaction-{turn:04d}-{uuid4hex[:8]}.json`，内容是**原始 items**。
- 成功后 `edited_pending = True`（因为 replacement 尚未被 API 接受），`request_ends` 清空，
  `meta.pop("compaction_usage")`。

失败文案（进 `journal`/`observe` 的 `compaction_failed.error`）：
- `failure_text(exc)`（ModelError）或 `str(exc)`
- `"the summary would not reduce the context"`
- `"the transcript changed while summarizing; kept the edit"`

---

## 13. Rust 移植检查清单（逐条验收）

- [ ] `turn` 只在 1682 处 +1；`max_turns` 用递增前的值判断。
- [ ] `status_line()` 逐字符一致：`[harness] ` 前缀、` | ` 分隔、`,` 千分位、`.2f` 美元、`.1f` 分钟、
      `cost_known=False` 时**整段省略**。同一函数同时用于 note 与 log（log 去掉前 10 字符）。
- [ ] transcript 写入字节 = `json.dumps(indent=1, ensure_ascii=False) + "\n"`；sha256 对这段字节求。
- [ ] `load_transcript_if_edited` 的 tail 追加在**编辑项之后**；坏文件时更新 sha 但不动 items/edited_pending。
- [ ] `save_transcript(good=False)` 不覆盖 `last_good`；`edited_pending` 为真也不覆盖。
- [ ] bash：`bash -lc`、`cwd=workdir or "/app"` 且 mkdir、`stdout=stderr=同一文件`、`stdin=DEVNULL`、
      `setsid`、超时与 Ctrl-C 都 `killpg(SIGKILL)`、`_proc` 在 finally 清空。
- [ ] bash 输出：文件 >4 MB 时前 2 MB + 中段省略语 + 后 2 MB；再按 `tool_output_max_chars`（默认 40000，
      **字符**）中间截断；剥 `"$ {cmd}\n"` 头；尾注 `[exit {rc}, {dur:.1f}s]` / `[killed after {timeout}s timeout]`。
- [ ] 取消路径：`check_cancel()` 抛 `Cancelled` 时**不**把输出给模型。
- [ ] `_backoff` 的三种层（`request`/`stream`/`connection`）与 `retry_budget_s` 累计等待预算；`{wait:g}` 格式。
- [ ] `throttle_waits`/`throttle_wait_s` 只在 status 429 或 >=500 时累加（含连接层之外的层）。
- [ ] `unbounded_connection_retries` 只对 `connection_failure`（含 errno 集合）生效，等待 `min(5*2^min(n,4),60)`。
- [ ] websocket 流预算耗尽 → `_backoff(retry_after)` → `fallback_http` → `retries=0` 重来；`_ws_off` 后不再回退。
- [ ] `account()`：长上下文 >272000 整单按 long 费率；`plain = max(inp-cached-written,0)`；
      `cost_write` 回退 `input`；`cost_usd` 每轮 round 6；`last_context_tokens = inp`；`context_est = None`。
- [ ] `handle_refusal` 在 `account()` **之后**、`digest()` 之前；拒答不写 transcript。
- [ ] 空回复重试：只保留 `role=="user"` 的 new_items，阈值 3，日志文案 `({}/2)`，`sleep(RETRY_DELAY_S)`。
- [ ] `append_note` 与 `notes.append` 严格区分；`flush_notes` 用 `\n` 合并并清空；`status_line` 与 progress
      reminder 走 `append_note`。
- [ ] 400 恢复分支的**匹配顺序**（effort → overflow → last_good → UNPAIRED → image → reasoning → usage → context）。
- [ ] `queue_message` 的"inbox 里有图片就不实时 steer"；`unqueue` 的 `_steer is not None and not images` → False。
- [ ] `_session_lock` 的跨平台行为（Python 在 Windows 上直接跳过）。
- [ ] `main()` 捕获 `BaseException`，`SystemExit` 透传，crash 时 `crashes+1`、`save_transcript(good=False)`、
      写 `last_error.txt`、返回 1。
- [ ] `restarts` 不要自己加递增。
- [ ] `progress.Reminder` 用单调时钟；`note()` 条件为 `silent>=5 || elapsed>=60` 且 `sent<3`。
- [ ] `shellenv.filter_env` 默认**不**排除任何键；`ignore_default_excludes=false` 才启用 `*KEY*/*SECRET*/*TOKEN*`；
      匹配大小写不敏感（两边 upper 后 fnmatchcase）；执行序 inherit → exclude → include_only → set。
- [ ] `FREEHAND_SESSION` 在过滤**之后**注入。
- [ ] `progress.PROMPT` 追加到系统提示（含首尾换行），`REMINDER` 与 `[harness] ` 文案逐字。

---

## 14. 三个最容易在 Rust 侧走样的点（摘要用）

1. **transcript 的字节级契约**（§2）：`indent=1` 的 JSON + 尾随换行 + sha256 比对 + `saved_len` 延迟更新 +
   tail 追加在编辑项之后 + `good=False`/`edited_pending` 时不覆盖 `last_good`。任何一处用 serde 默认输出或
   提前更新 `saved_len`，用户编辑就会被静默丢弃或重复拼接。
2. **status_line / harness notes 的逐字符格式**（§4、§5、§10）：`,` 千分位、`.2f`、`.1f`、`cost_known=False`
   时整段省略、`[harness] ` 10 字符前缀被 `[10:]` 切掉、`{wait:g}`、`({}/2)` 这种"文案与逻辑不一致"的地方，
   都是模型可见内容，不能"顺手优化"。
3. **三层重试预算与取消的交互**（§6、§7）：request 层（4 次）、stream 层（5 次，websocket 失败后 fallback 并可重置）、
   connection 层（无限但等待 60s 封顶），共用 `_retry_waited` 与 `retry_budget_s`、共用 `Cancelled`；
   `_sleep` 可被取消打断，`cancel()` 必须 killpg + 吞掉所有异常。
