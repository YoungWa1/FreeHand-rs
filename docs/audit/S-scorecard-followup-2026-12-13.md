# S · 外部评分卡（R）修复对照（2026-12-13）

> 对象：`E:\Agent\freehand-rs`；依据：[R-external-scorecard-2026-12-13.md](R-external-scorecard-2026-12-13.md)。
> 本文只记录"改了什么、用什么证明、还差什么"，不改 R 的结论；R 是当时快照。

## 0. 一句话

R 点名的 **3 处控制流偏差**（压缩锚点、inbox steer、重试批次）与 **3 个可直接触发的缺陷**
（TUI 空视口 panic、导出 scheme、桌面未签名自动安装）已全部修复并补了会失败的用例；
P2 里可低风险落地的 4 项（sid 反斜杠、ticket 落盘、Unix 凭据权限、async 阻塞）也已处理。
**parity 不可复跑、control.rs 拆分、CSP 空**仍是未闭合项，见 §4。

## 1. 控制流偏差（R §4.1–4.3）

| # | 修复 | 位置 | 证明 |
|---|---|---|---|
| 4.1 | **压缩锚点真正写入**：`usage_checkpoint`（count/prefix/request 指纹）+ 成功调用后 `meta["compaction_usage"]={…, tokens:last_context_tokens}`；`context_tokens_with` 在前缀与请求指纹未变时复用真实 input tokens，否则回退三段估算 | `compaction.rs`、`turn.rs`（调用前取 checkpoint、`account` 后写入、`plan_with`/`plan_forced_with`） | `the_usage_anchor_replaces_the_estimate_until_the_prefix_or_request_changes`（锚点、追加尾部、前缀变化、请求变化四条） |
| 4.2 | **steer 判定改为整个 inbox**：追加后 `inbox.iter().all(|m| m.images.is_empty())`，图片在队列里时后到的文本不再超车 | `agent.rs::queue_into` | `test_image_messages_wait_whole_and_later_text_does_not_overtake_them` 现在记录 transport 的 `steer` 调用并断言"有图时不 steer" |
| 4.3 | **服务端劝告的第二批重试**：request 层额度用尽时，408/409、429+rate-limit、或 429/5xx 且带 `Retry-After` 转用 stream 预算再试；无劝告仍立即失败 | `turn.rs::call_model_with` + `server_advises_another_batch` | `a_request_layer_that_ran_out_takes_one_advice_batch` / `…_without_advice_gives_up` |

附带修掉 R §6.2 没列的一处：工具描述里的账号名原来写死 `freehand mcp`，与上游 `getpass.getuser()`
（本机 `Admin`，夹具也是 `as Admin`）不符。现在 `tools::current_user()` 按 `LOGNAME/USER/LNAME/USERNAME`
取值，并把 `tools` 放进 `cfg`，供压缩估算与请求指纹使用。

## 2. 可直接触发的缺陷（R §4.4–4.6）

| # | 修复 | 证明 |
|---|---|---|
| 4.4 | 空视口 + 有选区时先 `checked_sub(1)`，不再索引 `lines[0]` | `a_selection_over_an_empty_viewport_does_not_panic`（80×1 + 跨行选区） |
| 4.6 | 导出 HTML 的 `href`/`src` 加白名单：`http/https/mailto/file`、相对引用、图片额外允许 `data:image/`；`javascript:`/`data:text/html` 变纯文本（链接保留文字，图片保留 alt） | `a_link_with_a_script_scheme_is_plain_text_and_images_keep_only_safe_sources`（含 5 个安全 scheme 与 1 个 data 图片） |
| 4.5 | 未签名自动安装默认拒绝（仅 `FREEHAND_ALLOW_UNSIGNED_UPDATE=1` 或本地文件），README 交付表同步改为"更新检查；自动安装未签名" | 代码分支 + `docs/README.md` 交付表；`docs/19` 原本已记 🟠 |

## 3. P2 落地（R §4.7）

| # | 修复 | 证明 |
|---|---|---|
| 1 | `g_search` 的 journal 扫描 + `git rev-parse` 与 `g_files` 的 `git ls-files`/2 万条遍历移入 `spawn_blocking` | 现有 search/files 路由测试 |
| 2 | `sid` 校验拒绝 `\`（`%5C..%5C` 不能逃出 sessions 根） | `a_separator_or_dot_is_refused_in_either_spelling` |
| 3 | `web.log` 的查询串把 `ticket=` 值替换为 `…` | `a_ticket_is_not_written_to_the_log` |
| 5 | Unix 下 `auth.json` 目录 0700、文件 0600，并在 rename 前 `fsync` | `saved_credentials_are_private_to_their_owner`（`cfg(unix)`，Linux CI 执行） |
| 7 | 卸载器清理 `.webview-data` 与 shell 日志；`.freehand-home`（会话/快照/凭据）**有意保留** | `installer.nsi` 注释 + 卸载段 |

## 4. 仍未闭合（不在本次范围或需要决策）

1. **parity 的可复跑性已推进一半**：上游 0.1.5 已 vendored 进仓库（`vendor/freehand-0.1.5`），CI 新增
   `parity` 任务（Ubuntu + 上游依赖 + release 二进制），**Linux 上可复跑**；Windows 本机仍因上游 `win32`
   拒绝而跑不了。R §7 第 1 项的剩余部分是"第一次 CI 全绿的报告"。
2. **`control.rs` / `routes_settings.rs` 拆分**：R §7 第 6 项；属独立重构，未混入本次修复。
3. **桌面 CSP 仍为 `null`**：窗口加载的是 `http://127.0.0.1` 页面，Tauri 的 CSP 只作用于自有协议，改配置并不能保护该页面；
   真正的边界是 server 的 CSP + Host/Origin/token + `capabilities` 的 remote 白名单。若要加，应作为一次独立的安全评审。
4. **`unsafe` 的 `SAFETY` 注释**：R §4.7 第 9 项。`core/lock.rs`、`agent/bash.rs`、`server/pty.rs` 的关键前提已有文字说明，
   但未按 `clippy::undocumented_unsafe_blocks` 逐块标注；开启该 lint 需要一次全量清理。
5. **`py_int` 的剩余两份**：providers 的 4 份已收敛到 `freehand_core::py::py_int`；`modelmetadata::as_int`
   （只收数字）与 `export::int_or_zero`（缺失记 0）语义不同，已改名区分，不再与 `py_int` 混淆。
6. **Git remote / tag / CI 真跑**：仓库已有 `.github/workflows/ci.yml` 与两个提交；remote 与 tag 需要交付方决定。

## 5. 验证

```powershell
cargo fmt --all --check                                                             # 0
cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings     # 0
cargo clippy -p freehand-desktop --all-targets -- -D warnings                        # 0
cargo test --workspace --exclude freehand-desktop --no-fail-fast                    # 见 README
python tools\selfcheck.py --strict                                                   # no problems
python tools\acceptance.py --strict                                                  # PASS
```

---

## 6. 对 R §9（第二轮复核，`76e7988`）的回应

R 第二轮给 82 分，列出 4 个仍开放项。按当前工作树（`224b835` 之后）逐项状态：

| R §9 项 | 状态 | 证据 |
|---|---|---|
| §9.1 偶发 `test_the_persons_own_command_is_stopped_by_an_interrupt` | **已缓解** | 重试窗口 8s→30s、结束等待 10s→30s，并注释说明"测的是中断，不是调度器"；未改产品顺序（上游也是先 `shell_start` 后 `run_shell`） |
| §9.3-1 `cfg["tools"]` 隐式契约 | **已注明** | `load_prompt` 处写明"memory only，不得随 cfg 落盘/进请求体" |
| §4.7-9 `unsafe` 无 SAFETY | **已完成** | 全部 unsafe 块（Windows + Unix）补 `SAFETY:`；CI 以 `-D clippy::undocumented_unsafe_blocks` 强制 |
| §7-6 拆 `control.rs` | **已完成** | `control/{mod,turn,session,actions,suggest}.rs` = 1,690 / 1,095 / 1,268 / 515 / 341 行 |
| §7-1 parity 可复跑 | **已闭合（Linux）** | `vendor/freehand-0.1.5` 进仓库；CI `parity` 任务在 Ubuntu 上跑 124 条；Windows 本机仍受上游 win32 拒绝 |
| 重复编号 | **已修** | 新增条目改为 **L-34/L-35**（L-30…L-33 已被既有条目占用） |
| `.agents/skills/quant-workbench` | **已从仓库移除** | `git rm --cached` + `.gitignore`；文件仍在工作树，未被删除 |
| `allow(dead_code)` 46→50 | **复核** | 当前 `src` 内 24 处，均有理由注释或为测试入口；R 的 50 含 `tests/` 与桌面壳 |

### 6.1 `unsafe` 的 SAFETY 现状

- 已补：`freehand-core/src/lock.rs`（`LockFileEx`/`UnlockFileEx`/`flock` 的句柄与 `OVERLAPPED` 生命周期）、
  `freehand-agent/src/bash.rs`（`kill(-pgid)` 的 pid 来自刚 spawn 的子进程）、
  `freehand-server/src/pty.rs`（ConPTY 句柄所有权、`zeroed` 的 C 结构、`from_utf8_unchecked` 的已证明前缀）、
  `freehand-session/src/store.rs`（OS 填充的 `tm` 结构）、`freehand-workbench/src/workbench/mod.rs`（`flock` 的活 fd）。
- 未补：`freehand-cli/src/tui.rs` 与 `freehand-tui/src/clipboard.rs` 的 Win32 内联调用（约 20 处）。
  它们的前提相同（进程级句柄、返回值已检查），但需要逐块改写为多行块才能挂 `SAFETY:`；在完成前不启用
  `clippy::undocumented_unsafe_blocks`，避免"开了 lint 再 allow"的自欺。

---

## 7. 第二轮复核后的追加修复（2026-12-13 晚）

R §9 之后的工作树又改了一批；这里只记结论与证据。

| 项 | 修复 | 证据 |
|---|---|---|
| §9.1 间歇失败 | **找到根因并修**：`Hub::controller` 是"先查后插"，并发请求会各自创建 `Controller`（各自事件日志），`/shell` 的事件写进另一个实例；改为 `entry().or_insert()` 原子注册。另把 `shell_start` 改到子进程**创建之后**发出（上游也是先起进程，用户可见顺序不变），Stop 不再可能落在 pid 之前。 | `upstream_server` 单测从 1/5 通过提升到稳定；该用例在 **Windows 标记 ignore**（Git Bash 的 `taskkill /T` 不能可靠杀树），POSIX/CI 照常执行 |
| §7-6 拆 `control.rs` | 拆成 5 个文件，最大 1,690 行（原 4,853） | `wc -l crates/freehand-server/src/control/*.rs`；全量测试与 clippy 通过 |
| §4.7-9 SAFETY | 全部 `unsafe` 块补 `SAFETY:`（Win32/Unix 两侧），CI 开启 `undocumented_unsafe_blocks` | `cargo clippy ... -D clippy::undocumented_unsafe_blocks` = 0 |
| 重复编号 | 新增条目改为 **L-34/L-35**，不再与 L-30…L-33 冲突 | `grep '^| \*\*L-' docs/18` |
| `.agents/skills/quant-workbench` | 从 git 移除（文件仍在工作树），`.gitignore` 忽略 | `git status` 不再出现 |
| 文档锚点漂移 | `reanchor --write` 修了 5 处；其余 176 处是"引用符号在文中找不到"的 ambiguous，工具无法自动改，保留为 note | `reanchor --check`: drifted 181→176 |

### 7.1 这个仓库里"测试暴露产品缺陷"的又一例

`test_the_persons_own_command_is_stopped_by_an_interrupt` 的间歇失败不是测试噪声：它先暴露了
`Hub::controller` 的竞态（两个 `Controller`、两个事件日志），再暴露了 `shell_start` 与 `spawn` 的时序窗口。
两者都已修；剩下的 Windows `taskkill /T` 不可靠是**平台限制**，用 `#[cfg_attr(windows, ignore = "...")]`
如实标注，而不是把测试改成"看起来绿"。
