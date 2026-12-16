# 上游锚点漂移清单（2026-12-14 实测）

> 生成方式：`python tools/reanchor.py --check --show 400`，逐条比对 `docs/**` 里引用的
> `*.py:行号`（含引号内的符号名）与 `vendor/freehand-0.1.5` 的实际内容。
> **本文件是报告，不是契约**：判据以 `vendor/freehand-0.1.5` 原件为准，接口以 `docs/03-interfaces-*.md` 为准。
> 结论与处置口径见 `docs/16` §7.25。2026-12-15 起本清单中 03/06 文档已整体归档到 `docs/archive/`（`docs/18` L-60）。

## 0. 汇总

- 参考点总数：1500
- 无法在 0.1.5 里核对（AMBIGUOUS，本清单逐条列出）：**174** 条
- `--write` 改写 0 条：工具不猜，只有能唯一确定新行号时才会改写。

| 文档 | 条数 |
|---|---|
| `06-impl-tui.md` | 50 |
| `06-impl-cli.md` | 31 |
| `06-impl-session.md` | 18 |
| `06-impl-extras.md` | 16 |
| `03-interfaces-tui.md` | 9 |
| `07-reconciliation.md` | 9 |
| `03-interfaces-cli.md` | 8 |
| `03-interfaces-server.md` | 6 |
| `06-impl-server.md` | 6 |
| `18-implementation-differences.md` | 5 |
| `06-impl-agentloop.md` | 3 |
| `13-upstream-patches.md` | 3 |
| `16-upstream-tracking.md` | 3 |
| `06-impl-providers.md` | 2 |
| `03-interfaces-desktop-tauri.md` | 1 |
| `04-modules-extras.md` | 1 |
| `06-impl-core.md` | 1 |
| `06-impl-desktop.md` | 1 |
| `14-upstream-audit-crossref.md` | 1 |

## 1. 逐条

每行格式：`文档: 上游文件:行号 quoted=[引号内符号]`。符号在上游 0.1.5 里找不到，
说明文档描述的是更早的上游形态（符号被改名/删除/移动），或引号内是普通词而非符号。

### `03-interfaces-cli.md`

- `AMBIGUOUS 03-interfaces-cli.md: cli.py:1128-1134 quoted=['SettingsError'] candidates=[]`
- `AMBIGUOUS 03-interfaces-cli.md: cli.py:89-93 quoted=['NAME'] candidates=[]`
- `AMBIGUOUS 03-interfaces-cli.md: session.py:280 quoted=['NAME'] candidates=[]`
- `AMBIGUOUS 03-interfaces-cli.md: cli.py:861-862 quoted=['HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY'] candidates=[]`
- `AMBIGUOUS 03-interfaces-cli.md: cli.py:864 quoted=['VISUAL', 'EDITOR', 'doctor'] candidates=[]`
- `AMBIGUOUS 03-interfaces-cli.md: session.py:815 quoted=['SHELL', 'doctor'] candidates=[]`
- `AMBIGUOUS 03-interfaces-cli.md: cli.py:1001 quoted=['SettingsError'] candidates=[]`
- `AMBIGUOUS 03-interfaces-cli.md: cli.py:987 quoted=['update'] candidates=[]`

### `03-interfaces-desktop-tauri.md`

- `AMBIGUOUS 03-interfaces-desktop-tauri.md: daemon.py:124-165 quoted=['tokio', 'axum', 'CREATE_NEW_PROCESS_GROUP'] candidates=[]`

### `03-interfaces-server.md`

- `AMBIGUOUS 03-interfaces-server.md: server.py:913-958 quoted=['EventSource'] candidates=[]`
- `AMBIGUOUS 03-interfaces-server.md: server.py:657 quoted=['close_connection'] candidates=[]`
- `AMBIGUOUS 03-interfaces-server.md: server.py:656 quoted=['Server'] candidates=[]`
- `AMBIGUOUS 03-interfaces-server.md: server.py:318-322 quoted=['Row'] candidates=[]`
- `AMBIGUOUS 03-interfaces-server.md: server.py:562 quoted=['deleted'] candidates=[]`
- `AMBIGUOUS 03-interfaces-server.md: server.py:922-927 quoted=['seq'] candidates=[]`

### `03-interfaces-tui.md`

- `AMBIGUOUS 03-interfaces-tui.md: ui.py:1570-1572 quoted=['ScreenLog'] candidates=[]`
- `AMBIGUOUS 03-interfaces-tui.md: ui.py:84 quoted=['ScreenLog'] candidates=[]`
- `AMBIGUOUS 03-interfaces-tui.md: ui.py:1589-1598 quoted=['ScreenLog'] candidates=[]`
- `AMBIGUOUS 03-interfaces-tui.md: ui.py:1883-1887 quoted=['on_change'] candidates=[]`
- `AMBIGUOUS 03-interfaces-tui.md: ui.py:1494-1495 quoted=['isatty'] candidates=[]`
- `AMBIGUOUS 03-interfaces-tui.md: ui.py:1589-1598 quoted=['hold_screen'] candidates=[]`
- `AMBIGUOUS 03-interfaces-tui.md: tui.py:553-573 quoted=['notepad'] candidates=[]`
- `AMBIGUOUS 03-interfaces-tui.md: ui.py:2994-3020 quoted=['JsonEvents', 'stream', 'model_call'] candidates=[816, 1026, 1048, 3270]`
- `AMBIGUOUS 03-interfaces-tui.md: cli.py:992 quoted=['ScreenLog', 'LogConsole'] candidates=[]`

### `04-modules-extras.md`

- `AMBIGUOUS 04-modules-extras.md: ui.py:1482 quoted=['bar_kind'] candidates=[]`

### `06-impl-agentloop.md`

- `AMBIGUOUS 06-impl-agentloop.md: harbor.py:87 quoted=['PRICING'] candidates=[]`
- `AMBIGUOUS 06-impl-agentloop.md: progress.py:31 quoted=['Instant'] candidates=[]`
- `AMBIGUOUS 06-impl-agentloop.md: test_progress_updates.py:15-21 quoted=['Instant'] candidates=[]`

### `06-impl-cli.md`

- `AMBIGUOUS 06-impl-cli.md: cli.py:1122 quoted=['_daemon'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:1004-1022 quoted=['Top'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: test_ux_matrix.py:92-100 quoted=['cmd_check'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:1002 quoted=['ArgumentDefaultsHelpFormatter'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:992-1001 quoted=['win32'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:846-847 quoted=['doctor'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: ui.py:3043 quoted=['renderer', 'Renderer', 'JsonEvents'] candidates=[603, 3270, 3321]`
- `AMBIGUOUS 06-impl-cli.md: ui.py:3022-3026 quoted=['renderer', 'Renderer', 'JsonEvents'] candidates=[603, 3270, 3321]`
- `AMBIGUOUS 06-impl-cli.md: test_setup.py:197 quoted=['finish', 'submit'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: ui.py:3006-3020 quoted=['transcript_edit'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: agent.py:1619 quoted=['stopped_max_turns', 'stopped_refusal'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: ui.py:3062 quoted=['stopped_max_turns', 'stopped_refusal'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: ui.py:3063 quoted=['KeyboardInterrupt'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: test_daemon.py:70-75 quoted=['TcpStream'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: server.py:221 quoted=['rand'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:767 quoted=['exit'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: daemon.py:31 quoted=['FREEHAND_HOME'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: daemon.py:31 quoted=['FREEHAND_HOME', 'sessions_dir', 'settings_path'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: stats.py:85 quoted=['HOME', 'USERPROFILE', 'stats'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:837 quoted=['doctor', 'platform', 'linux'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:1126-1127 quoted=['msg'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:956 quoted=['stats'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: stats.py:143-149 quoted=['stats'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:838-872 quoted=['doctor'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: ui.py:3063-3068 quoted=['SSE'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: test_fullscreen.py:89-108 quoted=['SSE'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:483-484 quoted=['sessions'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: terminals.py:35 quoted=['server'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:1063-1090 quoted=['mcp'] candidates=[]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:1122 quoted=['first_message', 'commands', '_daemon'] candidates=[635, 1336]`
- `AMBIGUOUS 06-impl-cli.md: cli.py:949 quoted=['stats'] candidates=[]`

### `06-impl-core.md`

- `AMBIGUOUS 06-impl-core.md: model-icons.py:55 quoted=['dolphin'] candidates=[]`

### `06-impl-desktop.md`

- `AMBIGUOUS 06-impl-desktop.md: terminals.py:34 quoted=['freehandd'] candidates=[]`

### `06-impl-extras.md`

- `AMBIGUOUS 06-impl-extras.md: cli.py:559-568 quoted=['export'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: ui.py:2393-2395 quoted=['export'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: server.py:892-905 quoted=['export'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: session.py:896-899 quoted=['mcp', 'mcp'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: server.py:647-652 quoted=['detail', 'IntoResponse'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: workbench.py:712 quoted=['GitOp', 'TerminalOp'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: server.py:1136-1143 quoted=['Drop'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: meter.py:39-59 quoted=['palette'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: workbench_state.py:21 quoted=['rusqlite'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: test_snapshots.py:179 quoted=['store_for', 'objects'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: test_workbench.py:231 quoted=['AmbiguousAuthorship'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: test_gitflow.py:141 quoted=['restore_paths'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: agent.py:1476-1478 quoted=['checkpoint_async', 'checkpoint_async'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: test_snapshots.py:144 quoted=['checkpoint_async', 'checkpoint_async'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: workbench.py:412 quoted=['ValueError'] candidates=[]`
- `AMBIGUOUS 06-impl-extras.md: workbench.py:43-49 quoted=['starts_with'] candidates=[]`

### `06-impl-providers.md`

- `AMBIGUOUS 06-impl-providers.md: test_transport.py:102-124 quoted=['StreamInterrupted', 'break'] candidates=[]`
- `AMBIGUOUS 06-impl-providers.md: test_upstream_faults.py:37-64 quoted=['stop_reason'] candidates=[]`

### `06-impl-server.md`

- `AMBIGUOUS 06-impl-server.md: server.py:840-1046 quoted=['G28', 'P27'] candidates=[]`
- `AMBIGUOUS 06-impl-server.md: server.py:980-1126 quoted=['P26', 'P26'] candidates=[]`
- `AMBIGUOUS 06-impl-server.md: server.py:923-926 quoted=['replay_after', 'subscribe', 'subscribe'] candidates=[]`
- `AMBIGUOUS 06-impl-server.md: server.py:928-933 quoted=['Sse'] candidates=[]`
- `AMBIGUOUS 06-impl-server.md: server.py:955-958 quoted=['listeners', 'Drop', 'subscribe'] candidates=[]`
- `AMBIGUOUS 06-impl-server.md: server.py:690-702 quoted=['insert'] candidates=[]`

### `06-impl-session.md`

- `AMBIGUOUS 06-impl-session.md: session.py:19-22 quoted=['flock', 'LockFileEx', 'FREEHAND_LOCK'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: auth.py:29-32 quoted=['flock', 'LockFileEx', 'FREEHAND_LOCK'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: session.py:506 quoted=['IndexError'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: auth.py:123 quoted=['_settings_lock'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: session.py:460 quoted=['ensure_ascii', 'fork', 'auto_title'] candidates=[695, 791]`
- `AMBIGUOUS 06-impl-session.md: auth.py:134 quoted=['ensure_ascii', 'fork', 'auto_title'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: agent.py:336-341 quoted=['_atomic_write_json'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: agent.py:1059-1061 quoted=['fork'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: session.py:596-606 quoted=['RuntimeError'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: session.py:593-612 quoted=['ImportError'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: session.py:424-425 quoted=['model_defaults'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: agent.py:992 quoted=['sha256'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: session.py:596 quoted=['ImportError'] candidates=[]`
- `AMBIGUOUS 06-impl-session.md: session.py:521-535 quoted=['all_sessions', 'find'] candidates=[678, 689]`
- `AMBIGUOUS 06-impl-session.md: session.py:764-795 quoted=['GIT', 'git_root', 'project_key'] candidates=[934, 937, 946, 951, 959]`
- `AMBIGUOUS 06-impl-session.md: session.py:798-827 quoted=['project_files', 'environment', 'user_file'] candidates=[968, 982, 994]`
- `AMBIGUOUS 06-impl-session.md: session.py:830-875 quoted=['front_matter', 'skill_dirs', 'skills'] candidates=[1000, 1022, 1032]`
- `AMBIGUOUS 06-impl-session.md: session.py:878-912 quoted=['context_block', 'own_command'] candidates=[1054, 1080]`

### `06-impl-tui.md`

- `AMBIGUOUS 06-impl-tui.md: ui.py:1883-1887 quoted=['ScreenLog', 'RLock'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:736-740 quoted=['call_state'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:441-449 quoted=['call_state'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:690 quoted=['redraw_from'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:132-137 quoted=['terminate'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:148 quoted=['LeaveAlternateScreen'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:1592 quoted=['LeaveAlternateScreen'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: test_fullscreen.py:36-41 quoted=['LeaveAlternateScreen', 'EnableLineWrap', 'Show'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:84 quoted=['LeaveAlternateScreen', 'EnableLineWrap', 'Show'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: test_fullscreen.py:39-41 quoted=['LeaveAlternateScreen', 'EnableLineWrap', 'Show'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:444 quoted=['Frame', 'Buffer'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:266-320 quoted=['comrak'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:322-324 quoted=['comrak'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:266-269 quoted=['comrak'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: style.py:132-133 quoted=['comrak'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:281-296 quoted=['comrak'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:313-315 quoted=['comrak'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:322-324 quoted=['comrak'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: style.py:25-41 quoted=['fold', 'textwrap'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: style.py:26-29 quoted=['fold', 'textwrap'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:1391-1406 quoted=['fold', 'textwrap'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:488 quoted=['PALETTES', 'rich_theme', 'pt_style'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:93 quoted=['dont_extend_height'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:1371 quoted=['dont_extend_height'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:1214 quoted=['LogState'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:483 quoted=['isatty'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:1202 quoted=['_modal', 'ttimeoutlen', 'secret'] candidates=[1511, 1629, 1636, 1687]`
- `AMBIGUOUS 06-impl-tui.md: meter.py:25 quoted=['next_timer_deadline', 'flash_until'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:1477 quoted=['InputArea', 'InputArea'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:69 quoted=['String'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:576-694 quoted=['String'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:1044-1050 quoted=['String'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:944-979 quoted=['String'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: inputs.py:229-250 quoted=['WRITES', 'command_kind'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: inputs.py:260-270 quoted=['AssignProcessToJobObject', 'TerminateJobObject'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:1870-1881 quoted=['osascript'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:553-573 quoted=['notepad'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: pty_driver.py:17-40 quoted=['DummyOutput'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: test_fullscreen.py:56 quoted=['repl_driver'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:1201 quoted=['Caps', 'isatty'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:1257-1261 quoted=['Err'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: style.py:48-60 quoted=['StyleKey'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: style.py:125-137 quoted=['StyleKey'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: test_wrap.py:16-19 quoted=['show_lines'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: test_tui_fixes.py:377-386 quoted=['show_lines'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:184-185 quoted=['force'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:208-209 quoted=['force'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: tui.py:206-207 quoted=['force'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: ui.py:1477 quoted=['InputArea'] candidates=[]`
- `AMBIGUOUS 06-impl-tui.md: style.py:145-155 quoted=['syntect'] candidates=[]`

### `07-reconciliation.md`

- `AMBIGUOUS 07-reconciliation.md: workbench_state.py:56-72 quoted=['workbench_state', 'null'] candidates=[]`
- `AMBIGUOUS 07-reconciliation.md: control.py:402-417 quoted=['RLock'] candidates=[]`
- `AMBIGUOUS 07-reconciliation.md: terminal_theme.py:19-61 quoted=['PushKeyboardEnhancementFlags', 'vte'] candidates=[]`
- `AMBIGUOUS 07-reconciliation.md: harbor.py:87 quoted=['cache_write', 'long', 'cost_known'] candidates=[]`
- `AMBIGUOUS 07-reconciliation.md: providers.py:607 quoted=['request_body', 'session_id', 'api_key'] candidates=[886, 887, 1913]`
- `AMBIGUOUS 07-reconciliation.md: server.py:95-130 quoted=['canonicalize'] candidates=[]`
- `AMBIGUOUS 07-reconciliation.md: workbench.py:295-428 quoted=['gitops'] candidates=[]`
- `AMBIGUOUS 07-reconciliation.md: providers.py:613-617 quoted=['Accept', 'Accept'] candidates=[]`
- `AMBIGUOUS 07-reconciliation.md: agent.py:705 quoted=['Accept', 'Accept'] candidates=[]`

### `13-upstream-patches.md`

- `AMBIGUOUS 13-upstream-patches.md: session.py:62-63 quoted=['KEYS'] candidates=[]`
- `AMBIGUOUS 13-upstream-patches.md: providers.py:613-617 quoted=['USER_AGENT', 'Accept', 'USER_AGENT'] candidates=[]`
- `AMBIGUOUS 13-upstream-patches.md: agent.py:705 quoted=['USER_AGENT', 'Accept', 'USER_AGENT'] candidates=[]`

### `14-upstream-audit-crossref.md`

- `AMBIGUOUS 14-upstream-audit-crossref.md: providers.py:877 quoted=['stream_options'] candidates=[]`

### `16-upstream-tracking.md`

- `AMBIGUOUS 16-upstream-tracking.md: ui.py:3053-3057 quoted=['local_discovery'] candidates=[]`
- `AMBIGUOUS 16-upstream-tracking.md: providers.py:402-403 quoted=['send_with_steer'] candidates=[]`
- `AMBIGUOUS 16-upstream-tracking.md: agent.py:1701-1766 quoted=['HTTPStatusError', 'StreamFailure', 'StreamInterrupted'] candidates=[]`

### `18-implementation-differences.md`

- `AMBIGUOUS 18-implementation-differences.md: connections.py:357-383 quoted=['local_discovery', '_fetch_models', 'DiscoveryFailure'] candidates=[]`
- `AMBIGUOUS 18-implementation-differences.md: wsclient.py:104 quoted=['WsConn', 'send_with_steer', 'SendClient'] candidates=[]`
- `AMBIGUOUS 18-implementation-differences.md: agent.py:1336-1361 quoted=['ReportedUsage', 'u64'] candidates=[]`
- `AMBIGUOUS 18-implementation-differences.md: session.py:189-202 quoted=['acquire_ordered', 'LockKind', 'order'] candidates=[]`
- `AMBIGUOUS 18-implementation-differences.md: agent.py:1557-1572 quoted=['acquire_ordered', 'LockKind', 'order'] candidates=[]`

