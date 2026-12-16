# test_server.py → Rust 测试落点（批次 1）

> 上游 50 条；下表按矩阵的最近匹配列出。`direct/partial` 可评估改名复用，`none` 需新增。

| 上游测试 | 最近 Rust 测试 | 分数 | 判定 |
|---|---|---:|---|
| `test_a_session_started_in_the_web_interface_is_told_how_to_show_images` | `images_come_from_the_session_folder_with_their_own_cache_header` | 0.25 | 需新增 |
| `test_a_session_is_created_run_and_read_back_through_the_api` | `an_index_written_by_the_python_runtime_is_read_back` | 0.29 | 需新增 |
| `test_a_long_first_message_names_its_session_up_to_a_word_with_an_ellipsis` | `a_second_process_is_refused_while_the_first_holds_the_session_lock` | 0.29 | 需新增 |
| `test_empty_chat_replies_keep_working_or_report_a_persistent_error` | `an_unknown_model_is_empty_not_an_error` | 0.25 | 需新增 |
| `test_a_new_folder_is_asked_about_and_no_credentials_is_said_before_a_turn` | `rewind_refuses_a_busy_folder_only_when_the_code_is_asked_for` | 0.33 | 补断言/改名 |
| `test_only_the_page_that_holds_the_token_is_answered` | `page_up_scrolls_back_and_end_returns` | 0.25 | 需新增 |
| `test_model_icons_are_public_but_static_files_still_check_the_host` | `model_icons_takes_the_first_thousand_names` | 0.22 | 需新增 |
| `test_a_short_lived_ticket_authorizes_only_asset_routes` | `session_state_issues_an_asset_ticket_scoped_to_get_assets` | 0.33 | 补断言/改名 |
| `test_a_ticket_expires_and_a_new_one_works` | `stdio_fifty_pages_ending_on_the_last_one_succeeds` | 0.25 | 需新增 |
| `test_a_held_ticket_is_given_more_time_only_while_it_is_good` | `stdio_closed_output_while_alive_is_reported_quickly` | 0.14 | 需新增 |
| `test_two_servers_keep_their_tokens_separate` | `incomplete_and_refused_results_keep_their_extras` | 0.33 | 补断言/改名 |
| `test_the_web_command_prints_its_address_as_json_and_stops_on_an_interrupt` | `web_command.rs::json_prints_one_line_with_url_and_version` + `stop_kills_the_server_and_cleans_up` | — | 已在 CLI 测试覆盖 |
| `test_a_model_that_another_api_serves_is_picked_through_the_gateway` | `gateway_route_picks_the_api_by_model_name` | 0.43 | 补断言/改名 |
| `test_what_a_turn_changed_is_shown_undone_and_rewound` | `a_catalogue_without_efforts_keeps_what_an_earlier_sync_learned` | 0.17 | 需新增 |
| `test_a_message_carries_images_and_thinking_comes_back_with_the_history` | `history_prev_takes_back_a_queued_message` | 0.43 | 补断言/改名 |
| `test_settings_are_changed_from_the_page_and_a_saved_key_is_never_sent_back` | `a_m4_03_changed_provider_keeps_the_settings_gate_and_the_defaults_fall_back` | 0.38 | 补断言/改名 |
| `test_the_page_is_told_which_service_new_sessions_use_and_making_one_default_moves_it` | `usage_reads_the_service_from_the_sessions_config` | 0.2 | 需新增 |
| `test_mcp_servers_are_added_asked_and_removed_from_the_page` | `settings_reports_mcp_servers_skills_and_instructions` | 0.33 | 补断言/改名 |
| `test_a_session_is_exported_and_deleted_and_files_are_found_for_a_mention` | `a_missing_session_is_refused_instead_of_exported` | 0.33 | 补断言/改名 |
| `test_the_page_comes_in_the_chosen_theme_before_any_script_runs` | `a_cached_catalogue_is_read_without_any_request` | 0.14 | 需新增 |
| `test_every_file_of_the_page_is_served_and_the_page_names_them` | `file_names_match_the_handler_for_every_fixture` | 0.5 | 改名复用候选 |
| `test_a_turn_is_stopped_and_a_message_sent_meanwhile_is_given_back` | `a_rewind_takes_back_the_entries_after_its_user_message` | 0.29 | 需新增 |
| `test_the_sidebar_lists_projects_with_their_sessions_and_one_is_added_and_taken_off` | `archived_lists_a_projects_archived_sessions_with_the_sidebar_fields` | 0.44 | 补断言/改名 |
| `test_shift_enter_in_a_list_starts_the_next_item` | `stdio_pagination_follows_next_cursor` | 0.17 | 需新增 |
| `test_a_reply_branches_into_a_new_chat_that_holds_the_conversation_up_to_it` | `branch_at_the_last_reply_keeps_the_whole_conversation` | 0.4 | 补断言/改名 |
| `test_a_session_is_named_after_its_first_exchange_unless_the_person_named_it` | `a_second_process_is_refused_while_the_first_holds_the_session_lock` | 0.33 | 补断言/改名 |
| `test_a_session_is_listed_under_its_first_line_while_its_first_turn_runs` | `a_second_process_is_refused_while_the_first_holds_the_session_lock` | 0.38 | 补断言/改名 |
| `test_a_name_is_cleaned_of_what_models_wrap_it_in` | `a_typo_in_the_model_name_offers_what_the_service_lists` | 0.4 | 补断言/改名 |
| `test_a_session_is_listed_from_its_first_message_and_projects_keep_the_order_of_the_last_one` | `anthropic_cache_marks_the_first_and_last_message` | 0.33 | 补断言/改名 |
| `test_a_new_session_is_listed_at_once_even_while_its_first_snapshot_is_slow` | `a_second_process_is_refused_while_the_first_holds_the_session_lock` | 0.38 | 补断言/改名 |
| `test_an_image_the_model_shows_is_read_only_from_the_work_or_temp_folders` | `image_linux_does_not_read_when_the_targets_lack_png` | 0.29 | 需新增 |
| `test_markdown_shows_a_local_image_and_leaves_one_on_the_web_a_link` | `file_info_accepts_a_file_url_but_only_a_local_one` | 0.25 | 需新增 |
| `test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping` | `interrupt_with_nothing_running_says_ok_and_emits_nothing` | 0.33 | 补断言/改名 |
| `test_a_stopped_turn_read_back_ends_when_it_was_stopped` | `an_index_written_by_the_python_runtime_is_read_back` | 0.33 | 补断言/改名 |
| `test_a_model_and_effort_chosen_while_the_model_works_are_set_when_the_turn_ends` | `effort_says_when_the_model_cannot_set_it` | 0.38 | 补断言/改名 |
| `test_the_sidebar_search_finds_words_in_a_conversation_not_only_in_names` | `search_finds_titles_projects_and_journal_lines_with_case_kept` | 0.33 | 补断言/改名 |
| `test_listed_sessions_name_their_project_for_the_quick_switcher` | `login_vertex_points_new_sessions_at_the_project` | 0.29 | 需新增 |
| `test_a_refused_post_closes_its_connection_so_the_next_request_is_not_read_from_its_body` | `a_cached_catalogue_is_read_without_any_request` | 0.25 | 需新增 |
| `test_the_persons_own_command_is_stopped_by_an_interrupt` | `a_running_command_is_replaced_not_appended` | 0.2 | 需新增 |
| `test_two_folders_of_one_name_are_told_apart_by_the_folder_above` | `queued_images_are_in_the_queue_folder_and_not_in_the_other_one` | 0.25 | 需新增 |
| `test_stopped_receipt_is_already_idle_and_can_rewind` | `interrupt_stops_the_turn_with_a_receipt_before_idle` | 0.4 | 补断言/改名 |
| `test_rewind_explains_other_busy_conversation_but_allows_conversation_only` | `rewind_code_restores_the_files_and_keeps_the_conversation` | 0.29 | 需新增 |
| `test_images_sent_while_working_reach_the_next_call_and_history` | `a_message_typed_while_busy_is_queued_and_sent_next` | 0.38 | 补断言/改名 |
| `test_queued_images_can_be_withdrawn_or_returned_on_stop` | `queued_images_are_in_the_queue_folder_and_not_in_the_other_one` | 0.4 | 补断言/改名 |
| `test_queue_waits_for_the_turn_but_steer_reaches_its_next_step` | `a_steer_message_while_busy_is_queued_for_the_next_turn` | 0.38 | 补断言/改名 |
| `test_overview_advertises_supported_message_modes` | `a_rewind_takes_back_the_entries_after_its_user_message` | 0.2 | 需新增 |
| `test_invalid_message_mode_is_rejected` | `invalid_settings_are_rejected_before_the_adapter_is_started` | 0.5 | 改名复用候选 |
| `test_a_failed_turn_returns_followups_it_never_started` | `a_turn_ends_in_place_and_never_leaves_running_behind` | 0.33 | 补断言/改名 |
| `test_queue_state_ids_attachment_recovery_and_exact_withdrawal` | `build_is_conservative_deterministic_and_exact_ids_win` | 0.29 | 需新增 |
| `test_identical_followups_deliver_with_their_own_ids_and_empty_the_queue` | `service_of_matches_the_hosted_services_only_on_their_own_host` | 0.25 | 需新增 |

## 已迁移到 Rust（批次 2，2026-12-12）

`crates/freehand-server/tests/upstream_server.rs` 以**上游函数名**保存了 21 条测试，直接驱动 Rust 路由
（`router_shared` + `tower::ServiceExt::oneshot`，不监听端口、不访问真实模型）：

- 鉴权与静态资源：`test_only_the_page_that_holds_the_token_is_answered`、`test_model_icons_are_public_but_static_files_still_check_the_host`、`test_two_servers_keep_their_tokens_separate`
- ticket：`test_a_short_lived_ticket_authorizes_only_asset_routes`、`test_a_held_ticket_is_given_more_time_only_while_it_is_good`
- 设置与密钥：`test_settings_are_changed_from_the_page_and_a_saved_key_is_never_sent_back`
- 搜索/侧栏：`test_the_sidebar_search_finds_words_in_a_conversation_not_only_in_names`、`test_listed_sessions_name_their_project_for_the_quick_switcher`、`test_two_folders_of_one_name_are_told_apart_by_the_folder_above`、`test_the_sidebar_lists_projects_with_their_sessions_and_one_is_added_and_taken_off`
- 导出/删除/图片：`test_a_session_is_exported_and_deleted_and_files_are_found_for_a_mention`、`test_an_image_the_model_shows_is_read_only_from_the_work_or_temp_folders`
- 页面：`test_the_page_comes_in_the_chosen_theme_before_any_script_runs`、`test_every_file_of_the_page_is_served_and_the_page_names_them`
- 消息模式/连接：`test_overview_advertises_supported_message_modes`、`test_invalid_message_mode_is_rejected`、`test_a_refused_post_closes_its_connection_so_the_next_request_is_not_read_from_its_body`
- 新目录/未登录：`test_a_new_folder_is_asked_about_and_no_credentials_is_said_before_a_turn`
- 标题/历史/rewind：`test_a_long_first_message_names_its_session_up_to_a_word_with_an_ellipsis`、`test_a_stopped_turn_read_back_ends_when_it_was_stopped`、`test_rewind_explains_other_busy_conversation_but_allows_conversation_only`

迁移过程中发现并修复了一个真实缺口：`control::history` 原先不合并 `tool_call`/`tool_result` 日志行，中断前
未完成的工具调用不会在历史里显示 `status: "stopped"`。现在它按 `export.timeline` 的边界语义延迟产出工具条目，
并在 `interrupt` 前把未完成调用标成 `stopped`（用户/助手行前则是 `no result`）。

其余 29 条需要真实回合、慢快照或浏览器 JS；同类行为已由 `turn_engine.rs`、`rewind_actions.rs`、
`sse_timing.rs`、`session_actions.rs` 覆盖。后续批次会把这 29 条按上游名称继续搬入同一文件。

## 批次 3：回合、队列与图片（2026-12-12）

同一文件新增 8 条上游测试（总数 29）：

- `test_a_session_is_created_run_and_read_back_through_the_api`
- `test_a_turn_is_stopped_and_a_message_sent_meanwhile_is_given_back`
- `test_a_model_and_effort_chosen_while_the_model_works_are_set_when_the_turn_ends`
- `test_a_session_is_listed_under_its_first_line_while_its_first_turn_runs`
- `test_stopped_receipt_is_already_idle_and_can_rewind`
- `test_queue_state_ids_attachment_recovery_and_exact_withdrawal`
- `test_a_session_started_in_the_web_interface_is_told_how_to_show_images`
- `test_a_message_carries_images_and_thinking_comes_back_with_the_history`

这 8 条又暴露并修复了 5 个真实差异：

1. `turn_end{status:"interrupted"}` 的 `not_sent` 为空：现在从 `waiting` 队列取回未开始的消息，并把已交给 agent 的 pending 一并列出。
2. `POST /api/sessions/{sid}/unqueue` 固定 409：现在按 `queue_id` 精确撤回 `waiting`/`deferred`/`queued`，并发 `unqueued`。
3. 排队图片写入 `.state/queue/`、命名为 `first-<hex>.png`：路由只接受 `.state/queue/images/NNNN.ext`；改为复用 `export::store_image`。
4. 首轮运行中侧栏标题为空：`read_session` 在标题缺失时回退到 transcript 的首条用户消息。
5. 发送的图片未存进 `session/images/`，历史 `pictures` 永远为空：回合提交前保存图片，并按 `images` 数量配对历史条目。

## 批次 4：命名、分支、失败与排队图片（2026-12-12）

同一文件再新增 6 条上游测试（总数 34，`queued_images` 按上游参数化成 steer/queue 两条）：

- `test_a_session_is_named_after_its_first_exchange_unless_the_person_named_it`
- `test_a_reply_branches_into_a_new_chat_that_holds_the_conversation_up_to_it`
- `test_a_failed_turn_returns_followups_it_never_started`
- `test_queued_images_can_be_withdrawn_or_returned_on_stop_steer`
- `test_queued_images_can_be_withdrawn_or_returned_on_stop_queue`

又修复了 3 处：

1. 失败回合后仍自动启动排队的 follow-up：`status == "error"` 时不再进入下一轮，而是由 `returned` 退回输入。
2. `unqueue` 只给 `text` 时找不到 queue 消息、steer 消息也只从 waiting 移除而没有从 agent/SteerHandle 收件箱撤回：两处都补上。
3. 中断收据的 `returned_images` 固定为空：现在从 deferred 的原始字节和 agent pending 的 `image_url` data URL 生成。

## 批次 5：项目顺序、服务选择、空回复与慢快照（2026-12-12）

再新增 4 条（总数 38）：

- `test_a_session_is_listed_from_its_first_message_and_projects_keep_the_order_of_the_last_one`
- `test_the_page_is_told_which_service_new_sessions_use_and_making_one_default_moves_it`
- `test_empty_chat_replies_keep_working_or_report_a_persistent_error`
- `test_a_new_session_is_listed_at_once_even_while_its_first_snapshot_is_slow`

又修复 1 处：首个快照未完成、`messages.json` 尚未写入时，`read_session` 的 `has_messages` 只看该文件，新会话不会出现在
侧栏。现在 transcript 里已有用户消息也算 `has_messages`，与上游“先出现、后完成快照”的可见行为一致。

## 批次 6：gateway 路由（2026-12-12）

新增 `test_a_model_that_another_api_serves_is_picked_through_the_gateway`（总数 39）：一个 gateway 会话把模型从
GPT 名切到 Claude 名时，`config.json` 的 `provider`/`api_base` 与页面 state 同步切到 Anthropic 路由。

## 批次 7：浏览器脚本、标题清洗与慢快照中断（2026-12-12）

再新增 4 条（总数 43）：

- `test_shift_enter_in_a_list_starts_the_next_item`（在 Rust 测试里调用 `node` 执行 `app.js` 的 `continueList`）
- `test_markdown_shows_a_local_image_and_leaves_one_on_the_web_a_link`（调用 `node` 执行 `md.js`）
- `test_a_name_is_cleaned_of_what_models_wrap_it_in`（自动命名返回 `**Title: …**`，页面得到清洗后的标题）
- `test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping`（用 `ToolsGateFactory` 卡住快照，Stop 仍在 2s 内应答）

剩余 7 条：ticket 过期（需要时钟 seam）、`web` CLI 命令（已由 `freehand-cli/tests/web_command.rs` 覆盖）、
turn 文件变更回放（已由 `rewind_actions.rs` 覆盖）、MCP 子进程工具列表（已由 `misc_routes.rs`/`workbench` 覆盖）、
个人 shell 命令中断（Rust 尚无 controller 级 shell 进程句柄）、transport 级 images/queue/steer 时序、相同 follow-up 的
内部队列 id（`turn_engine.rs` 已覆盖相邻语义）。

## 批次 8：ticket 过期、turn 变更、queue/steer、MCP 与 shell 中断（2026-12-12）

新增 5 条并从上游名称表补齐 `queued_images`（总数 49/50）：

- `test_a_ticket_expires_and_a_new_one_works`（`ServerConfig.ticket_ttl` 注入 20ms）
- `test_what_a_turn_changed_is_shown_undone_and_rewound`（真实 bash、changes diff、`!command`、undo/rewind/context）
- `test_queue_waits_for_the_turn_but_steer_reaches_its_next_step`
- `test_mcp_servers_are_added_asked_and_removed_from_the_page`（Node stdio MCP server）
- `test_the_persons_own_command_is_stopped_by_an_interrupt`
- `test_images_sent_while_working_reach_the_next_call_and_history`
- `test_identical_followups_deliver_with_their_own_ids_and_empty_the_queue`
- `test_queued_images_can_be_withdrawn_or_returned_on_stop`（上游原名的 steer/queue 两参数）

本批修复的真实差异：

1. `user` 事件的 `n` 是 1 基而历史是 0 基：统一为 0 基。
2. `context_only` 的共享 `!command` 在历史里被当成 user，导致 rewind/asked 计数错误：映射为 `shared`。
3. `delivered` 观察事件没有转成页面认识的 `user{queued:true}`，队列 steer 的图片也没落盘：补齐 queue_id、
   `pictures` 与 image store。
4. shell 的 claim/PID 表只用 session id 作 key，不同 home 的同名 session 会互相阻塞：改用完整 session 目录。
5. `interrupt` 不能终止个人 `!command`：记录 PID、按目录终止进程，输出以 `[stopped]` 结尾。
6. ticket TTL 固定 1800s，无法验证过期：移入 `ServerConfig.ticket_ttl`（默认不变）。

剩余 1 条 `test_the_web_command_prints_its_address_as_json_and_stops_on_an_interrupt` 属于 CLI 进程生命周期，已由
`crates/freehand-cli/tests/web_command.rs` 的 `json_prints_one_line_with_url_and_version`、`stop_kills_the_server_and_cleans_up`
等覆盖；服务端测试文件不重复启动 CLI。

## 唯一未搬入 `upstream_server.rs` 的用例

| 上游用例 | 未搬入原因 | Rust 覆盖位置 | 覆盖内容 |
|---|---|---|---|
| `test_the_web_command_prints_its_address_as_json_and_stops_on_an_interrupt` | 它启动的是 `freehand web --json` **前台进程**并发送 SIGINT；这是 CLI 进程生命周期，不是 HTTP 路由契约。放进服务端集成测试会重复启动 CLI、依赖真实端口与信号，且与已有 CLI 沙箱冲突。 | `crates/freehand-cli/tests/web_command.rs`：`json_prints_one_line_with_url_and_version`、`foreground_serves_and_answers_ping`、`stop_kills_the_server_and_cleans_up`、`web_json_carries_url_pid_and_build` | `--json` 单行地址、URL/token、页面与静态资源可访问、`/api/state` 的 cwd、停止后进程退出与 `web.json` 清理 |

因此 `upstream_server.rs` 的统计口径是 **49/50 个上游名称**；第 50 条由 CLI 测试文件按同一契约覆盖，而不是缺失。
