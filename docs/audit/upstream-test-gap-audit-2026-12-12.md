# 上游测试深度审查：Rust 仍未覆盖/弱覆盖清单（2026-12-12）

> 上游：`E:\Agent\FreeHand\FreeHand-0.1.5\tests`（149 个 `test_*.py`，1,370 个顶层 `def test_`；参数化展开 1,415 条）
> Rust：本仓库 HEAD `6058b32` 之后（`upstream_server.rs` 已补齐 49/50）
> 关联：`docs/audit/upstream-matrix-2026-12-12.csv`、`docs/audit/upstream-server-test-map.md`

## 0. 结论先行

- `test_server.py` 不再是缺口：同名迁移 **49/50**，唯一一条 `test_the_web_command...` 属 CLI 进程生命周期，由
  `crates/freehand-cli/tests/web_command.rs` 覆盖，理由见 `upstream-server-test-map.md`。
- 旧矩阵的 **826 个 `none` 不能当成 826 个未覆盖行为**。抽查已经确认多类“实现和测试都有，只是测试名不同”：
  `FileIndex`/`find_images`（`freehand-tui/src/files.rs`）、MCP 分页（`workbench/tests/mcp.rs`）、
  server Content-Length（`request_pipeline.rs`）、doctor/gc（`diagnostics.rs`）、snapshot 大文件/私有仓库等。
- 真正需要补的主要是六类：
  1. **ACP 私有 MCP broker** 的 lease/owner/进程组/tombstone；
  2. **Harbor Python 入口**；
  3. **MCP persistent daemon 的崩溃/重启/socket 生命周期**；
  4. **WS 代理/IPv6 authority**；
  5. **snapshot / workbench 的少量边界**；
  6. **实现存在但缺专项回归**的 hooks、runtime transcript-edit、tool descriptions、steering 默认值、skill flag。

## 1. 确认缺口：代码中没有对应实现

| 上游文件/用例 | 现状证据 | 影响 | 建议 |
|---|---|---|---|
| `test_runtime.py::test_harbor_adapter_points_at_the_packaged_runtime` | Harbor 的 `-a module:Class` 只能加载 Python `BaseAgent` 子类，纯 Rust 类型无法被 Harbor 直接实例化。已提供等价实现：容器内用 Rust `freehand --harbor-root` 跑任务（`tools/harbor/run.sh`），Python 只保留 Harbor 必需的宿主 shim；Rust 端读写同一 session 的 `config.json`/`prompt.md`/`transcript.json`/`.state/meta.json` | 纯 Rust 受 Harbor 插件 API 限制；Rust 运行时已可替换容器内 Python harness | 已加 `--harbor-root` 隐藏参数与 `tools/harbor/README.md`；集成测试验证现有目录成为会话、不创建 HOME 会话、meta/token 写入 |
| `test_ws_proxy_ipv6.py::test_proxy_connect_uses_an_unambiguous_authority`、`test_hardening.py::test_wsclient_connect_proxy_and_responses_fallback_on_network_error` | 已实现：`proxy_for` 读 `HTTPS_PROXY/HTTP_PROXY/ALL_PROXY/NO_PROXY`，`connect_through_proxy` 发 CONNECT（IPv6 authority `[v6]:port`、Host、Basic 认证），再交给 tungstenite 做 TLS/升级；连接错误仍走既有 HTTP fallback | 企业代理/WSL IPv6 下可连接 | 已补 `proxy_connect_uses_an_unambiguous_authority` 与 `connect_authority_brackets_ipv6_and_keeps_dns_names_plain`；`ws_fallback` 11、`ws_socket` 12 通过 |
| `test_acp_mcp.py` 8 条中的 broker 语义 | `freehand-cli/src/mcp.rs` 只有 `acp-mcp.json` 读取与最小 session server；无 lease 文件、owner 进程组、tombstone、失败回收测试 | ACP 客户端私有 MCP 在并发/崩溃后可能串会话或泄漏子进程 | 先补 broker 状态机（lease/owner/tombstone），再按 8 条上游测试逐条迁移 |
| `test_mcp_persistent_crash.py` 5 条（已闭环）、`test_mcp_socket_paths.py` 2 条、`test_mcp_closed_stdout.py` 第二条 | 2026-12-12 已实现 daemon 生命周期：`Client::process_alive` 检测 child；daemon idle 时 child 死亡立即退出并清理 state；请求失败后 daemon 退出，下一次 `persistent_request` 删除陈旧 state 并重启；state 写入改为 temp+rename；spawn 时清理 Windows 句柄继承并 detached，避免持有调用方 stdout 管道。`test_mcp_socket_paths.py` 的 Unix socket 路径/Unicode fallback 仍属 POSIX 专属，当前实现是 loopback TCP state，不直接对应 | 崩溃重启、idle 退出、普通工具错误保活已实现并有 4 条测试 | 剩余仅 POSIX socket 路径/替换文件语义；若需要 Linux 交付再实现 Unix socket 版本 |
| `test_tool_descriptions.py::test_activity_prefers_a_bounded_plain_text_description_and_keeps_command_fallback` | 已新增 `freehand-core/src/activity.rs::doing`，按上游 `control.doing` 实现 thinking/writing/command/tool/retrying/compacting、label 保持与 120/160 字符裁剪；补两条同名测试 | 事件层可直接复用它渲染活动行 | 已闭环；Web/TUI 接线可在后续 UI 批次消费该函数 |

## 2. 实现存在，但缺专项回归（优先补测试）

| 上游文件/用例 | Rust 实现/现有测试 | 缺什么 |
|---|---|---|
| `test_hardening.py::test_pre_and_post_bash_hooks_block_and_record`、`test_a_pre_bash_hook_that_starts_a_background_process_returns_at_once`、`test_an_observational_hook_that_starts_a_background_process_returns_at_once`、`test_a_blocking_hook_that_never_reads_stdin_returns_promptly_with_a_large_event` | `freehand-agent/src/hooks.rs` 已用临时文件 stdin/stdout；4 个单测覆盖 configured/blocking/observational/timeout | 后台进程保持管道、超大事件不读 stdin、pre/post 记录落盘四条集成测试 |
| `test_snapshots.py::test_undo_keeps_a_file_renamed_only_in_case_where_the_work_tree_ignores_case`、`test_a_nested_repository_with_no_commit_yet_is_left_out_and_undo_stays_on`、`test_sessions_in_one_folder_share_one_store_and_a_repository_lends_its_objects`、`test_files_whose_lines_cannot_be_merged_are_conflicts`、`test_a_file_the_person_already_put_back_is_left_alone` | `workbench/tests/snapshots.rs` 已覆盖私有仓库借 objects、overlap conflict、大文件、nested repo restore 拒绝 | case-only rename、无 commit 的 nested repo、跨 session 共享 store、冲突标记文本、已恢复文件跳过 |
| `test_workbench.py::test_state_survives_server_ports_and_merges_separate_drafts`、`test_out_of_order_unload_writes_cannot_replace_newer_draft`、`test_state_bad_values_are_transactional`、`test_explicit_project_move_leaves_original_context_and_empty_folder`、`test_app_inbox_keeps_outcomes_and_usage_is_local` | `workbench/tests/workbench_get.rs`、`workbench_post.rs` 覆盖 state/advanced/promote/terminal 等大部分动作 | 端口变更后 state 合并、乱序 unload 的 revision 保护、坏值事务性、显式 move 的上下文清理、inbox 结果/用量 |
| `test_runtime.py::test_context_suffix_edit_preserves_prefix_without_reloading_framework`、`test_api_rejected_transcript_edit_restores_last_accepted_context`、`test_the_context_estimate_after_an_edit_counts_images_not_their_bytes`、`test_a_second_edit_before_the_next_request_starts_from_the_first_edits_estimate`、`test_an_edit_counts_as_viewing_images_only_when_it_adds_images_and_nothing_else` | `freehand-agent/tests/turn_loop.rs`、`transcript_store.rs`、`compaction.rs` 已覆盖 422 rollback、edited_pending、context estimate | 编辑前后 context 估算的“图片按张数不按字节”、连续两次编辑、仅加图片才计 viewed 的专项断言 |
| `test_steering.py::test_steering_is_on_by_default_only_for_gpt_6_at_openai_and_an_interface`、`test_image_messages_wait_whole_and_later_text_does_not_overtake_them` | `freehand-providers/src/ws.rs`/`send.rs` 有 `WsSetting` 与 steer 状态机；`turn_engine` 覆盖文本 steer | 默认开启条件（仅 GPT-6/OpenAI/交互界面）与“图片整条等待、后续文本不得超车”的顺序测试 |
| `test_skill_disable_model_invocation.py::test_disable_model_invocation_accepts_yes_and_case` | `freehand-cli/src/skills.rs` 已解析 `true|yes|1` | 大小写/YES/1 的参数化单测；当前只有 front-matter 两个测试 |
| `test_queue_withdrawal.py::test_withdraw_a_deferred_message_by_id_keeps_its_identical_neighbor` | 本批已实现 `unqueue(queue_id)`，并在 `upstream_server.rs` 覆盖相同文本两条 id | 已覆盖，矩阵尚未更新 |
| `test_tool_descriptions.py` 前两条 | `freehand-core/src/tools.rs` 有 schema/description 文本与字节断言 | provider 转换后 description 保留、progress 开关不额外请求 |

## 3. ACP 主协议缺口（`test_acp.py` 6 条 none）

`crates/freehand-cli/tests/acp.rs` 只有 3 条（initialize/new/refusal、prompt streaming）。仍缺：

- `test_image_and_embedded_context_survive_reload`
- `test_eof_during_a_command_stops_it`
- `test_two_prompts_run_concurrently_with_distinct_cwds_and_mcp`
- `test_a_prompt_another_process_took_first_is_reported_as_not_sent`
- `test_a_sender_waiting_for_room_is_released_when_the_client_stops_reading`
- `test_retry_notice_separates_repeated_partial_text_without_echoing_errors`

其中并发 prompt、backpressure、not_sent 与私有 broker 的 owner/lease 是同一组风险，建议一起做。

## 4. 明确不在 Rust 测试范围 / 已由其他层覆盖

- **web/desktop JS（462 条）**：`test_web_*`、`test_browser_*`、`test_desktop_*` 测 vendored `web/` 与 Tauri 壳；
  Rust 侧只负责分发同一份字节，不能按 Rust 单测名衡量。建议继续跑上游 JS harness，而不是复制成 Rust。
- **infra/assets（46 条）**：`test_ci.py`、`test_release_workflows.py`、`test_npm_audit.py`、`test_pr_hygiene.py`、
  品牌资源检查属于 GitHub Actions/发布流程。
- **终端视觉/PTY（`test_terminal.py`、`test_terminal_theme.py`、`test_tui_fixes.py` 的部分）**：Windows ConPTY 与上游
  POSIX PTY 机制不同；已有 `freehand-tui`/PTY 测试覆盖行为，纯配色/布局快照不应强行逐字迁移。
- **Copilot 官方 Python runtime**：`test_copilot.py` 中依赖官方 SDK 的分支在纯 Rust 进程中不可达；已有
  `freehand-core/tests/copilot.rs` 与 provider bridge 测试覆盖协议契约。

## 5. 建议的下一批（按风险/收益排序）

1. **P0**：ACP 私有 broker 8 条 + `test_acp.py` 并发/backpressure 2 条（会话隔离与进程泄漏风险最高）。
2. **P0**：MCP persistent crash/socket 7 条（子进程/崩溃恢复；现有代码只有 loopback daemon，缺生命周期测试）。
3. **P1**：WS 代理/IPv6 2 条；Harbor 入口 1 条（先确认交付范围）。
4. **P1**：hooks 4 条、snapshot 5 条、workbench 5 条、runtime transcript-edit 5 条。
5. **P2**：tool descriptions、steering 默认值、skill flag、usercommands headless workdir。

> 统计口径提醒：这份清单以“代码检索 + 现有测试名 + 上游用例语义”为准，不再把旧矩阵的 `none` 直接当缺口。
> 旧矩阵的 `test_server.py` 行（24 none）已被 `upstream_server.rs` 的 49/50 取代。

## 6. 本轮已开始闭环（2026-12-12）

- hooks：补 `a_large_event_does_not_block_a_hook_that_never_reads_stdin`、
  `a_background_process_does_not_keep_a_hook_waiting`（`freehand-agent/src/hooks.rs`）。
- skill：补 `disable_model_invocation_accepts_yes_and_case`（`freehand-cli/src/skills.rs`），覆盖 `true/YES/1/no/缺省`。
- snapshot：补 `a_file_the_person_already_put_back_is_left_alone`、
  `sessions_in_one_folder_share_one_store_and_a_repository_lends_its_objects`
  （`freehand-workbench/tests/snapshots.rs`）。
- workbench state：补 `state_survives_another_server_and_merges_separate_drafts`、
  `state_bad_values_are_transactional`、`an_out_of_order_unload_cannot_replace_a_newer_draft`
  （`freehand-workbench/tests/workbench_post.rs`）——跨 server 草稿合并、坏值不落盘、乱序 revision 保护。
- runtime transcript-edit：新增 `crates/freehand-core/tests/token_edits.rs`，按上游同名覆盖
  `test_the_context_estimate_after_an_edit_counts_images_not_their_bytes`、
  `test_a_second_edit_before_the_next_request_starts_from_the_first_edits_estimate`、
  `test_an_edit_counts_as_viewing_images_only_when_it_adds_images_and_nothing_else`。
- steering 图片顺序：补 `test_image_messages_wait_whole_and_later_text_does_not_overtake_them`
  （`freehand-agent/tests/runtime_features.rs`），覆盖图片消息整条等待、文本 steer 不超车、图片消息可撤回。
- MCP persistent：实现 daemon 生命周期（child 存活检测、崩溃/idle 退出、陈旧 state 重启、原子 state、Windows 句柄继承清理），
  新增 `persistent_server_restarts_after_crashing_during_a_call`、`normal_tool_error_keeps_the_persistent_server_alive`、
  `persistent_server_restarts_after_child_exits_while_idle`、`persistent_daemon_exits_promptly_when_child_dies_while_idle`。
- 验证：hooks 6 passed、skills 3 passed、snapshots 22 passed、workbench_post 24 passed、token_edits 3 passed、
  runtime_features 9 passed、extras 21 passed（2 ignored fake servers）。
- WS 代理：实现 `proxy_for`（HTTPS_PROXY/HTTP_PROXY/ALL_PROXY/NO_PROXY）、`connect_through_proxy`（CONNECT、IPv6
  authority、Host、Basic 认证），补 `proxy_connect_uses_an_unambiguous_authority` 与
  `connect_authority_brackets_ipv6_and_keeps_dns_names_plain`；`ws_fallback` 11、`ws_socket` 12 通过。
- tool activity：新增 `freehand-core/src/activity.rs::doing` 与
  `test_activity_prefers_a_bounded_plain_text_description_and_keeps_command_fallback`、
  `activity_keeps_the_label_while_thinking_and_ends_on_idle`，`activity` 2 passed。
- Harbor：实现容器内 Rust 入口 `freehand -p ... --harbor-root` 与 `tools/harbor/run.sh`；宿主侧仍需 Harbor 所要求的
  极薄 Python `BaseAgent` shim（Harbor 插件 API 本身是 Python）。`headless_session_dir...` 集成测试通过。
- 仍未闭环：ACP broker、Unix socket inode 级语义。
