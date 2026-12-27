# 上游更新调研：0.1.6 → 0.2.0（2026-12-27）

> 新上游：`E:AgentFreeHandFreeHand-0.2.0`（`__version__ = "0.2.0"`，CHANGELOG 2026-12-26）
> 旧基准：`vendor/freehand-0.1.6`（0.1.6 / 51 文件 / 23,718 行）
> 新基准：`vendor/freehand-0.2.0`（0.2.0 / 57 文件 / 27,297 行，`UPSTREAM.lock` 已重钉）
> 本文档为 `docs/audit/upstream-update-playbook.md` 要求的差异定位报告（机器生成：逐文件/逐顶层函数哈希对比）。

## 1. 总览

| 类别 | 数量 | 说明 |
|---|---|---|
| `.py` 文件 | 51 → 57（+6 / −0） | 新增 `gitpaths.py`、`mcp_oauth.py`、`questions.py`、`runtime/osutil.py`、`updates.py`、`winpty.py` |
| `.py` 行数 | 23,718 → 27,297（+3,579） | `session.py` +260、`snapshots.py` +257、`ui.py` +287、`tui.py` +201、`export.py` +155、`inputs.py` +150、`runtime/agent.py` +129、`cli.py` +126 |
| 修改的 `.py` 模块 | 31 | 顶层函数/类方法级变化 **323 处**（新增 84 / 删除 1 / 修改 238，含仅因 `osutil` 机械替换而哈希变化的函数） |
| 未改的 `.py` 模块 | 20 | — |
| 前端 web 文件 | 14 修改 | `web/app.js` +720、`web/app.css` +188、`web/i18n.js` +71、`web/workbench.js` +32、`web/state.js` +38、`web/index.html` +13、`web/panels.css` +15、`web/workbench.css` +20 等 |
| 上游测试 | 186 → 205 | 新增约 19 个测试文件（见 `vendor/freehand-0.2.0/tests`） |

## 2. 新增模块（6）

- `gitpaths.py`（34 行）
- `mcp_oauth.py`（401 行）
- `questions.py`（135 行）
- `runtime/osutil.py`（399 行）
- `updates.py`（98 行）
- `winpty.py`（248 行）

## 3. 修改模块与函数级变化

| 文件 | 行数 | +fn | −fn | ~fn |
|---|---:|---:|---:|---:|
| `acp.py` | 459 → 460 | 0 | 0 | 1 |
| `acp_mcp.py` | 337 → 336 | 0 | 0 | 3 |
| `cli.py` | 1397 → 1523 | 4 | 0 | 12 |
| `connections.py` | 386 → 441 | 3 | 0 | 1 |
| `control.py` | 1329 → 1428 | 5 | 0 | 21 |
| `copilot_bridge.py` | 341 → 412 | 1 | 0 | 3 |
| `daemon.py` | 171 → 200 | 1 | 0 | 3 |
| `export.py` | 415 → 570 | 7 | 0 | 6 |
| `hooks.py` | 286 → 298 | 0 | 0 | 1 |
| `inputs.py` | 296 → 446 | 2 | 0 | 9 |
| `limits.py` | 190 → 198 | 1 | 0 | 2 |
| `mcp.py` | 542 → 589 | 3 | 0 | 4 |
| `modelicons.py` | 156 → 161 | 0 | 0 | 1 |
| `runtime/agent.py` | 2099 → 2228 | 6 | 0 | 20 |
| `runtime/auth.py` | 565 → 561 | 0 | 0 | 5 |
| `runtime/copilot.py` | 212 → 328 | 8 | 0 | 4 |
| `runtime/imagefiles.py` | 212 → 240 | 1 | 0 | 5 |
| `runtime/providers.py` | 1946 → 1986 | 4 | 0 | 3 |
| `runtime/shellenv.py` | 43 → 51 | 0 | 0 | 1 |
| `safepath.py` | 92 → 95 | 0 | 0 | 1 |
| `server.py` | 1318 → 1427 | 4 | 0 | 13 |
| `session.py` | 1115 → 1375 | 16 | 0 | 25 |
| `snapshots.py` | 613 → 870 | 18 | 1 | 21 |
| `stats.py` | 150 → 151 | 0 | 0 | 1 |
| `style.py` | 170 → 137 | 0 | 1 | 2 |
| `suggestions.py` | 155 → 156 | 0 | 0 | 2 |
| `terminals.py` | 110 → 156 | 1 | 0 | 5 |
| `tui.py` | 1826 → 2027 | 7 | 0 | 13 |
| `ui.py` | 3422 → 3709 | 10 | 0 | 22 |
| `workbench.py` | 862 → 920 | 2 | 0 | 7 |

## 4. 逐文件新增/修改的函数名（机器提取，顶层 def 与类方法）

### `acp.py`（459 → 460）

- 修改：`indent4.open`

### `acp_mcp.py`（337 → 336）

- 修改：`metadata`、`binding`、`indent4.__init__`

### `cli.py`（1397 → 1523）

- 新增：`startup_select`、`startup_error`、`utf8_when_redirected`、`windows_problem`
- 修改：`cmd_models`、`cmd_check`、`ask_trust`、`run_print`、`pick_session`、`run_interactive`、`cmd_mcp`、`_dir_bytes`、`cmd_doctor`、`cmd_gc`、`cmd_update`、`main`

### `connections.py`（386 → 441）

- 新增：`session_route`、`move_session`、`write_session_route`
- 修改：`mutate`

### `control.py`（1329 → 1428）

- 新增：`indent4.questions_changed`、`indent4.answer`、`indent4._finish_work`、`indent4.return_waiting`、`indent4.move`
- 修改：`indent4.__init__`、`history`、`indent4.emit`、`indent4.opening_history`、`indent4.state`、`indent4.invalidate_suggestion`、`indent4.locked_elsewhere`、`indent4.observe`、`indent4.send`、`indent4.work`、`indent4.apply_pending`、`indent4.turn`、`indent4.messages`、`indent4.interrupt`、`indent4.shell`、`indent4.revert_files`、`indent4.rewind_preview`、`indent4.rewind`、`indent4.put_back`、`indent4.branch`、`indent4.configure`

### `copilot_bridge.py`（341 → 412）

- 新增：`overflow_error`
- 修改：`indent4.__init__`、`indent4.event`、`call`

### `daemon.py`（171 → 200）

- 新增：`_remove_own_state`
- 修改：`read_state`、`ensure`、`serve`

### `export.py`（415 → 570）

- 新增：`after_rewinds`、`_with_pictures`、`_vars`、`_code`、`_fence`、`_link`、`_folded`
- 修改：`_known_calls`、`timeline`、`_timeline`、`_md`、`_tool`、`export_html`

### `hooks.py`（286 → 298）

- 修改：`_run_shell_json`

### `inputs.py`（296 → 446）

- 新增：`_iter_image_candidates`、`stopped`
- 修改：`existing`、`_image_file`、`indent4.list`、`indent4._scan`、`indent4.matches`、`find_images`、`clipboard_image`、`run_shell`、`stop_shell`

### `limits.py`（190 → 198）

- 新增：`_program`
- 修改：`find_codex`、`find_npm`

### `mcp.py`（542 → 589）

- 新增：`class McpTimeout`、`indent4._post`、`indent4._answers`
- 修改：`indent4.send`、`_sock_call`、`serve_daemon`、`indent4._ensure`

### `modelicons.py`（156 → 161）

- 修改：`index`

### `runtime/agent.py`（2099 → 2228）

- 新增：`_image_message`、`supports_persistent`、`latest_deadline`、`indent4.withdraw_pending`、`indent4._append_user`、`indent4.cut_items`
- 修改：`cached_pricing`、`read_json`、`write_json`、`indent4.__init__`、`indent4.tools`、`indent4.cancel`、`indent4.unqueue`、`indent4.load_prompt`、`indent4.switch_api`、`indent4.save_transcript`、`indent4.load_transcript_if_edited`、`indent4.load_state`、`indent4.call_model`、`indent4.compact_context`、`indent4.tool_bash`、`indent4._wait_command`、`indent4._session_lock`、`indent4.add_user_context`、`indent4.submit`、`indent4.run_turn`

### `runtime/auth.py`（565 → 561）

- 修改：`home`、`indent4.load`、`indent4._write_private`、`indent4._locked`、`google_credentials_file`

### `runtime/copilot.py`（212 → 328）

- 新增：`child_env`、`launcher_python`、`app_version`、`sdk_version`、`installed_pythons`、`installed_python`、`install_hint`、`interpreter`
- 修改：`available`、`cached_status`、`indent4.start`、`indent4.close`

### `runtime/imagefiles.py`（212 → 240）

- 新增：`_local_path`
- 修改：`local_data`、`_store`、`_replace`、`capture`、`outgoing`

### `runtime/providers.py`（1946 → 1986）

- 新增：`class _ResponseItems`、`indent4.add`、`indent4.finish`、`indent4.prune_transformations`
- 修改：`read_stream`、`indent4.send_ws`、`_abort_socket`

### `runtime/shellenv.py`（43 → 51）

- 修改：`filter_env`

### `safepath.py`（92 → 95）

- 修改：`remove`

### `server.py`（1318 → 1427）

- 新增：`indent4.file_search_location`、`indent4.sidebar`、`indent4._files_in`、`indent4._discard_refused_body`
- 修改：`linked_file_action`、`indent4.controller`、`indent4.row`、`indent4.flag`、`indent4.overview`、`indent4.sign_in_copilot`、`indent4.remove`、`indent4.files`、`indent4.create`、`indent4.get`、`indent4.do_POST`、`indent4.post`、`make_server`

### `session.py`（1115 → 1375）

- 新增：`synced_efforts`、`apply_run_overrides`、`additional_directories`、`set_additional_directory`、`file_search_roots`、`_catalog_price`、`catalog_prices`、`catalog_due`、`sync_catalog_later`、`matching_sessions`、`copy_journal`、`_file_lock`、`checkpointing`、`session_lock_path`、`_parse_header`、`_skill_lines`
- 修改：`_settings_lock`、`_atomic_write_json`、`model_efforts`、`fit_effort`、`model_changes`、`credentials_problem`、`models_cache`、`refresh_models`、`sync_catalog`、`new_config`、`create`、`info`、`_transcript_items`、`find`、`fork`、`locked`、`set_title`、`auto_title`、`export_markdown`、`git_root`、`trust`、`project_files`、`front_matter`、`skill_dirs`、`skills`

### `snapshots.py`（613 → 870）

- 新增：`class SnapshotBlocked`、`_at_root`、`class CheckpointGate`、`indent4.wait`、`warm_async`、`class _Store`、`indent4._command`、`indent4._batches`、`indent4._checkout_plan`、`indent4._check_expired`、`indent4._stage`、`indent4._reuse_index`、`indent4._skipped_paths`、`indent4.has_checkpoint`、`indent4._checkpoint_index`、`indent4.drop`、`indent4._in_the_way`、`indent4.restore_selected`
- 删除：`indent4._leave_out_large`
- 修改：`indent4.__init__`、`indent4._locked`、`indent4._git`、`indent4._borrow_objects`、`indent4.entries`、`indent4._save`、`indent4._commit`、`indent4.checkpoint_async`、`indent4.checkpoint`、`indent4.plan`、`indent4._tree`、`indent4.changes_since`、`indent4.diff`、`indent4.undo`、`indent4.preview_restore_to`、`indent4.restore_to`、`indent4._apply`、`indent4.restore_paths`、`indent4._check_restore`、`indent4._remove`、`indent4._restore`

### `stats.py`（150 → 151）

- 修改：`freehand`

### `style.py`（170 → 137）

- 删除：`ask_background`
- 修改：`background_theme`、`detect`

### `suggestions.py`（155 → 156）

- 修改：`indent4.read`、`indent4.work`

### `terminals.py`（110 → 156）

- 新增：`windows_shell`
- 修改：`indent4.__init__`、`indent4._read`、`indent4.write`、`indent4.resize`、`indent4.close`

### `tui.py`（1826 → 2027）

- 新增：`match_cells`、`highlight_matches`、`default_editor`、`indent4._pending_questions`、`indent4._close_question`、`indent4._question_text`、`tab_line`
- 修改：`indent4.__init__`、`indent4.view`、`indent4.search`、`indent4.to_mark`、`copy_to_clipboard`、`editor_command`、`indent4.edit_in_editor`、`indent4.clear_input`、`indent4._bindings`、`indent4._layout`、`indent4._hints`、`picker_body`、`select`

### `ui.py`（3422 → 3709）

- 新增：`indent4._say_once`、`indent4.end_session`、`indent4.file_project`、`indent4.send_answer`、`indent4.additional_directory`、`indent4.other_connection_models`、`indent4.move_connection`、`indent4.switch_connection`、`standard_prices`、`price_hint`
- 修改：`indent4.doing`、`indent4.command`、`indent4.tool_start`、`indent4.tool_end`、`indent4.open`、`indent4.terminal_appearance`、`indent4.interrupt`、`indent4.paste_image`、`indent4.make_prompt`、`indent4.run`、`indent4.start_turn`、`indent4.send`、`indent4.set_session_config`、`indent4.messages`、`indent4.rewind`、`indent4.undo`、`indent4.adopt_credentials`、`indent4.start_over`、`indent4.resume`、`indent4.models`、`models_reply`、`run_headless`

### `workbench.py`（862 → 920）

- 新增：`windows_editor_command`、`git_entry`
- 修改：`read_json`、`run`、`status_rows`、`parse_mcp`、`locked`、`indent4.get`、`indent4._post`


## 5. CHANGELOG 主题（0.2.0，2026-12-26）

- **Windows 原生**：终端/headless/web 在 Windows 上不经 WSL 运行（Git Bash；`runtime/osutil.py`、`winpty.py`）。Rust 移植本来就是 Windows 原生（`bash.rs`/`pty.rs`），多数为平台等价，只需核对行为。
- **多问题工具 `request_user_input`**（`questions.py`）：模型可一次问 1–3 个问题；默认立即返回，答案作为新用户消息（`Reply to <id>:`）；`wait=true` 时阻塞并直接返回答案；终端/浏览器/桌面可用，headless/benchmark/ACP 不变（#971）。
- **跨连接选模型**：运行中的会话可切换到另一条已保存连接的模型（`/model` 列表按连接分组、←/→/Tab 切换、未开始会话选了即在该连接开始）；`/model` 显示输入/缓存读/缓存写/输出单价（#234/#1038/#689/#1061）。
- **MCP OAuth**：`freehand mcp login NAME`（`mcp_oauth.py`，402 行），支持时自动续期（#374/#1058）。
- **Persistent reasoning**：`gpt-6.3-astra` + OpenAI Responses API key 时可选 `persistent`（`/effort persistent`、`--effort persistent`）；`reasoning_deadline` transcript 条目与 `supports_persistent`/`latest_deadline` 校验（#555/#933）。
- **技能**：默认 profile 也查找 `~/.agents/skills/`，`~/.freehand/skills/` 优先，自定义 `FREEHAND_HOME` 保持隔离（#578/#1015）。
- **`/add-dir`、`/remove-dir`**：把其它文件夹纳入 `@` 文件补全（#968）。
- **终端 `/` 多技能补全**（#772）；**侧栏搜索全部会话/项目**、未读、Activity 计数（#931/#868）。
- **模型目录每日后台同步**（`models --sync` 同样）；`model_catalog_url: null` 关闭（#1039）。
- **更新提示**（`updates.py`）：终端启动时每日最多查一次 PyPI 并提示 `freehand update`，`update_check: false`/`FREEHAND_NO_UPDATE_CHECK=1` 关闭（#762/#877）。
- **`freehand -p --json` 启动错误 `error_code`**、中断任务以 result 结束（#1059）。
- **状态行命令**在终端页脚上方显示（#739）；**`on_session_end` hook**（#544/#875）；**`instruction_fallbacks`**（#770）。
- **安全**：`freehand models` 不再把环境里的 Anthropic key 发往别的地址（#912/#913）；Git 面板丢弃已改符号链接时还原链接本身（#932）。
- **修复**：编辑 transcript 被拒时保留新消息/附件/工具结果（#470/#966/#1026/#1034）；排队消息用当前模型/连接/effort（#996/#997）；Responses 流重复命令只跑一次（#533/#570）；压缩后拒绝图片/过期 reasoning 的恢复（#904/#1041）；Copilot 不重复隐藏摘要与成本（#924）; 草稿/附件/未发送续聊跟随会话（#851…#920）；`/undo`/rewind 不删用户放在被删位置的目录或未入检查点的文件（#1025/#1033）；检查点保存中不可删除会话（#885）；打开受信项目时后台准备首个快照（#998/#1040）；首个命令等快照至多 2 s（Windows 5 s）（#1056）；导出/历史排除被 rewind 的消息、图片跟随消息（#259/#985/#1005）；`--resume ID --fork -p` 在副本上工作（#221/#665）；`--model` 改模型时保留/更换 effort 与 context window（#972/#975/#938）；`config.json` 会话中被改坏仍发送首条消息（#942/#943）；持久 MCP 不再启动两次（#987/#988）；终端卡顿/粘贴/搜索性能（#1024/#1036/#1012/#955）；首启终端慢时不再无声退出（#643/#990）；`!` 命令停止在子进程忽略 SIGTERM 时不再挂住（#1051）；主机的多个地址共享一个超时（#822/#854）；`invalid_prompt` 不重试（#819/#825）；同步价格取模型厂商自身价格（#1039）；Copilot 桌面登录用已装 freehand 的 SDK（#565/#571）；Linux 用系统库（#599/#1045）；回复中途打开会话显示完整回复（#841/#856）；Find 跨格式（#845…#853）；网页时间线跳转（#871）；CSV 预览关闭性能（#922/#923）；页面保留位置（#858）；表格选字跳列（#967）；消息中途的工作折叠到其上方（#1057）；草稿清空恢复建议（#1046）；灰字可读性等（#1060）。

## 6. 下一步（待实施）

按 `docs/audit/upstream-update-playbook.md`：先写测试（红）→ 逐模块实现（绿）→ 更新 manifest/fixture/锁 → 文档与台账。分组建议见 `docs/07` 台账新条目。
