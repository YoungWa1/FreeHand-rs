# 上游符号映射表（FreeHand 0.2.2）

源码注释不再写 `agent.py:1805` 这类行号，而是写上游符号路径（如 `agent.Agent.run_turn`）。
本表由符号扫描脚本从 `vendor/freehand-0.2.2/src/freehand`（以及 `vendor/freehand-0.2.2/tests`）生成；
升级上游时先更新 `vendor/` 与 `UPSTREAM.lock`，再重新生成本表，并用仓库门禁确认 Rust 源里没有残留的 `*.py:行号`。
行号是 vendored 0.2.2 的当前行号；注释里的符号名与行号漂移无关。

## __init__.py（`src/freehand/__init__.py`，3 行）

- `__init__` — 模块（`src/freehand/__init__.py:1-3`）
- `__init__.__version__` — `src/freehand/__init__.py:3-3`

## __main__.py（`src/freehand/__main__.py`，12 行）

- `__main__` — 模块（`src/freehand/__main__.py:1-12`）
- `__main__.main` — `src/freehand/__main__.py:4-8`

## acp.py（`src/freehand/acp.py`，460 行）

- `acp` — 模块（`src/freehand/acp.py:1-460`）
- `acp.MAX_BYTES` — `src/freehand/acp.py:24-24`
- `acp.RpcError` — `src/freehand/acp.py:27-27`
- `acp.RpcError.__init__` — `src/freehand/acp.py:28-29`
- `acp.string` — `src/freehand/acp.py:32-36`
- `acp.content` — `src/freehand/acp.py:39-84`
- `acp.Conversation` — `src/freehand/acp.py:87-87`
- `acp.Conversation.__init__` — `src/freehand/acp.py:88-100`
- `acp.Conversation.update` — `src/freehand/acp.py:102-104`
- `acp.Conversation.text` — `src/freehand/acp.py:106-108`
- `acp.Conversation.start_tool` — `src/freehand/acp.py:110-116`
- `acp.Conversation.tool_update` — `src/freehand/acp.py:118-121`
- `acp.Conversation.event` — `src/freehand/acp.py:123-146`
- `acp.Conversation.prompt` — `src/freehand/acp.py:148-190`
- `acp.Conversation.prompt.wait` — `src/freehand/acp.py:162-187`
- `acp.Conversation.cancel` — `src/freehand/acp.py:192-202`
- `acp.Conversation.replay` — `src/freehand/acp.py:204-217`
- `acp.Conversation.close` — `src/freehand/acp.py:219-228`
- `acp.Server` — `src/freehand/acp.py:231-231`
- `acp.Server.__init__` — `src/freehand/acp.py:232-237`
- `acp.Server.finish` — `src/freehand/acp.py:239-242`
- `acp.Server.receive` — `src/freehand/acp.py:244-284`
- `acp.Server.dispatch` — `src/freehand/acp.py:286-313`
- `acp.Server.open` — `src/freehand/acp.py:315-365`
- `acp.Server.close` — `src/freehand/acp.py:367-371`
- `acp.Stdio` — `src/freehand/acp.py:374-374`
- `acp.Stdio.STALL_S` — `src/freehand/acp.py:377-377`
- `acp.Stdio.__init__` — `src/freehand/acp.py:379-384`
- `acp.Stdio.send` — `src/freehand/acp.py:386-395`
- `acp.Stdio.write` — `src/freehand/acp.py:397-421`
- `acp.run` — `src/freehand/acp.py:424-460`
- `acp.run.stop` — `src/freehand/acp.py:430-431`

## acp_mcp.py（`src/freehand/acp_mcp.py`，336 行）

- `acp_mcp` — 模块（`src/freehand/acp_mcp.py:1-336`）
- `acp_mcp.MAX_BYTES` — `src/freehand/acp_mcp.py:27-27`
- `acp_mcp.MARKER` — `src/freehand/acp_mcp.py:28-28`
- `acp_mcp.validate` — `src/freehand/acp_mcp.py:31-82`
- `acp_mcp.metadata` — `src/freehand/acp_mcp.py:85-92`
- `acp_mcp.binding` — `src/freehand/acp_mcp.py:95-115`
- `acp_mcp.servers` — `src/freehand/acp_mcp.py:118-125`
- `acp_mcp.Remote` — `src/freehand/acp_mcp.py:128-128`
- `acp_mcp.Remote.__init__` — `src/freehand/acp_mcp.py:129-130`
- `acp_mcp.Remote.__enter__` — `src/freehand/acp_mcp.py:132-133`
- `acp_mcp.Remote.__exit__` — `src/freehand/acp_mcp.py:135-136`
- `acp_mcp.Remote.request` — `src/freehand/acp_mcp.py:138-146`
- `acp_mcp.Remote.tools` — `src/freehand/acp_mcp.py:148-149`
- `acp_mcp.Remote.call` — `src/freehand/acp_mcp.py:151-152`
- `acp_mcp.Slot` — `src/freehand/acp_mcp.py:155-155`
- `acp_mcp.Slot.__init__` — `src/freehand/acp_mcp.py:156-162`
- `acp_mcp.Slot.stop` — `src/freehand/acp_mcp.py:164-173`
- `acp_mcp.Slot.request` — `src/freehand/acp_mcp.py:175-219`
- `acp_mcp.Broker` — `src/freehand/acp_mcp.py:222-222`
- `acp_mcp.Broker.__init__` — `src/freehand/acp_mcp.py:223-262`
- `acp_mcp.Broker.serve` — `src/freehand/acp_mcp.py:264-275`
- `acp_mcp.Broker.handle` — `src/freehand/acp_mcp.py:277-295`
- `acp_mcp.Broker.cancel` — `src/freehand/acp_mcp.py:297-301`
- `acp_mcp.Broker.close` — `src/freehand/acp_mcp.py:303-310`
- `acp_mcp.worker` — `src/freehand/acp_mcp.py:313-325`
- `acp_mcp.main` — `src/freehand/acp_mcp.py:328-332`

## attachments.py（`src/freehand/attachments.py`，67 行）

- `attachments` — 模块（`src/freehand/attachments.py:1-67`）
- `attachments.INPUT_MAX` — `src/freehand/attachments.py:11-11`
- `attachments.IMAGES_MAX` — `src/freehand/attachments.py:12-12`
- `attachments.OUTPUT_MAX` — `src/freehand/attachments.py:14-14`
- `attachments.OUTPUT_MIN` — `src/freehand/attachments.py:15-15`
- `attachments.budget` — `src/freehand/attachments.py:18-21`
- `attachments.read` — `src/freehand/attachments.py:24-26`
- `attachments.prepare` — `src/freehand/attachments.py:29-67`

## brand.py（`src/freehand/brand.py`，65 行）

- `brand` — 模块（`src/freehand/brand.py:1-65`）
- `brand.MARK` — `src/freehand/brand.py:14-14`
- `brand.ALONG` — `src/freehand/brand.py:21-21`
- `brand.WIDTH` — `src/freehand/brand.py:27-27`
- `brand.NAME` — `src/freehand/brand.py:28-28`
- `brand.SLOGAN` — `src/freehand/brand.py:29-29`
- `brand._SCALE` — `src/freehand/brand.py:30-30`
- `brand.mark` — `src/freehand/brand.py:33-43`
- `brand.slogan` — `src/freehand/brand.py:46-48`
- `brand.banner` — `src/freehand/brand.py:51-65`

## cli.py（`src/freehand/cli.py`，1537 行）

- `cli` — 模块（`src/freehand/cli.py:1-1537`）
- `cli.PROMPT` — `src/freehand/cli.py:21-21`
- `cli.DIST` — `src/freehand/cli.py:22-22`
- `cli.SOURCE` — `src/freehand/cli.py:23-23`
- `cli.CHECK_MODEL` — `src/freehand/cli.py:24-24`
- `cli.KEY_SERVICES` — `src/freehand/cli.py:26-26`
- `cli.GOOGLE_SERVICES` — `src/freehand/cli.py:50-50`
- `cli.UNTRUSTED_HEADLESS` — `src/freehand/cli.py:52-52`
- `cli.CHECK_TASK` — `src/freehand/cli.py:54-54`
- `cli.reasoning_round_trip` — `src/freehand/cli.py:58-84`
- `cli.reasoning_round_trip.call` — `src/freehand/cli.py:62-69`
- `cli.reasoning_round_trip.user` — `src/freehand/cli.py:71-72`
- `cli.plan_line` — `src/freehand/cli.py:87-88`
- `cli.read_secret` — `src/freehand/cli.py:91-96`
- `cli.key_target` — `src/freehand/cli.py:99-103`
- `cli.save_key` — `src/freehand/cli.py:106-130`
- `cli.read_line` — `src/freehand/cli.py:133-138`
- `cli.ask_places` — `src/freehand/cli.py:141-152`
- `cli.login_google` — `src/freehand/cli.py:155-176`
- `cli.login_key` — `src/freehand/cli.py:179-209`
- `cli.remote_sign_in` — `src/freehand/cli.py:212-221`
- `cli.login_copilot` — `src/freehand/cli.py:224-264`
- `cli.login_copilot.notify` — `src/freehand/cli.py:241-247`
- `cli.cmd_login` — `src/freehand/cli.py:267-298`
- `cli.cmd_logout` — `src/freehand/cli.py:301-328`
- `cli.cmd_status` — `src/freehand/cli.py:331-364`
- `cli.cmd_models` — `src/freehand/cli.py:367-429`
- `cli._tool_outputs` — `src/freehand/cli.py:432-439`
- `cli.cmd_check` — `src/freehand/cli.py:442-562`
- `cli.cmd_check.report` — `src/freehand/cli.py:448-451`
- `cli.startup_select` — `src/freehand/cli.py:565-592`
- `cli.startup_select.changed` — `src/freehand/cli.py:577-579`
- `cli.ask_trust` — `src/freehand/cli.py:595-606`
- `cli.startup_error` — `src/freehand/cli.py:609-613`
- `cli.run_print` — `src/freehand/cli.py:616-678`
- `cli.VALUE_OPTIONS` — `src/freehand/cli.py:681-681`
- `cli.first_message` — `src/freehand/cli.py:684-700`
- `cli.parse` — `src/freehand/cli.py:703-712`
- `cli.pick_session` — `src/freehand/cli.py:715-732`
- `cli.run_interactive` — `src/freehand/cli.py:735-763`
- `cli.cmd_sessions` — `src/freehand/cli.py:766-814`
- `cli.cmd_trace` — `src/freehand/cli.py:817-871`
- `cli.cmd_skills` — `src/freehand/cli.py:874-888`
- `cli.cmd_mcp` — `src/freehand/cli.py:891-1010`
- `cli.cmd_acp` — `src/freehand/cli.py:1013-1018`
- `cli.cmd_web` — `src/freehand/cli.py:1021-1058`
- `cli._dir_bytes` — `src/freehand/cli.py:1061-1078`
- `cli._fmt_bytes` — `src/freehand/cli.py:1081-1086`
- `cli._proxy_display` — `src/freehand/cli.py:1089-1097`
- `cli.cmd_doctor` — `src/freehand/cli.py:1100-1153`
- `cli.cmd_doctor.row` — `src/freehand/cli.py:1108-1113`
- `cli.cmd_gc` — `src/freehand/cli.py:1156-1252`
- `cli.cmd_gc.remove` — `src/freehand/cli.py:1165-1181`
- `cli.cmd_stats` — `src/freehand/cli.py:1255-1263`
- `cli.update_command` — `src/freehand/cli.py:1266-1275`
- `cli.cmd_update` — `src/freehand/cli.py:1278-1321`
- `cli.NO_CONSOLE` — `src/freehand/cli.py:1325-1325`
- `cli.utf8_when_redirected` — `src/freehand/cli.py:1329-1342`
- `cli.windows_problem` — `src/freehand/cli.py:1345-1353`
- `cli.main` — `src/freehand/cli.py:1356-1534`

## connections.py（`src/freehand/connections.py`，470 行）

- `connections` — 模块（`src/freehand/connections.py:1-470`）
- `connections.valid_icon` — `src/freehand/connections.py:18-23`
- `connections.config_of` — `src/freehand/connections.py:26-27`
- `connections.label` — `src/freehand/connections.py:30-39`
- `connections.identity` — `src/freehand/connections.py:42-50`
- `connections.materialize` — `src/freehand/connections.py:53-68`
- `connections.activate` — `src/freehand/connections.py:71-81`
- `connections.switch_provider` — `src/freehand/connections.py:84-97`
- `connections.credential` — `src/freehand/connections.py:100-123`
- `connections.service_preset` — `src/freehand/connections.py:126-140`
- `connections.overview` — `src/freehand/connections.py:143-162`
- `connections.validate` — `src/freehand/connections.py:165-192`
- `connections.clean_models` — `src/freehand/connections.py:195-215`
- `connections.saved_models` — `src/freehand/connections.py:218-234`
- `connections.mutate` — `src/freehand/connections.py:237-345`
- `connections.picker_config` — `src/freehand/connections.py:348-369`
- `connections.session_route` — `src/freehand/connections.py:372-394`
- `connections.move_session` — `src/freehand/connections.py:397-416`
- `connections.write_session_route` — `src/freehand/connections.py:419-424`
- `connections.models` — `src/freehand/connections.py:427-437`
- `connections.DiscoveryGuidance` — `src/freehand/connections.py:440-440`
- `connections.discovery_error` — `src/freehand/connections.py:444-470`

## control.py（`src/freehand/control.py`，1518 行）

- `control` — 模块（`src/freehand/control.py:1-1518`）
- `control.OUTPUT_MAX` — `src/freehand/control.py:30-30`
- `control.TAIL_EVERY_S` — `src/freehand/control.py:31-31`
- `control.WATCH_EVERY_S` — `src/freehand/control.py:32-32`
- `control.IMAGES_MAX` — `src/freehand/control.py:33-33`
- `control.doing` — `src/freehand/control.py:36-62`
- `control.ControlError` — `src/freehand/control.py:64-64`
- `control.ControlError.__init__` — `src/freehand/control.py:68-70`
- `control.clip` — `src/freehand/control.py:73-76`
- `control.edit_event` — `src/freehand/control.py:79-84`
- `control.TurnStart` — `src/freehand/control.py:87-87`
- `control.TurnStart.offset` — `src/freehand/control.py:88-88`
- `control.TurnStart.line` — `src/freehand/control.py:89-89`
- `control.TurnStart.images` — `src/freehand/control.py:90-90`
- `control.TurnStart.preview` — `src/freehand/control.py:91-91`
- `control.TurnStart.at` — `src/freehand/control.py:92-92`
- `control.HistoryIndex` — `src/freehand/control.py:95-95`
- `control.HistoryIndex.LINES` — `src/freehand/control.py:101-101`
- `control.HistoryIndex.BYTES` — `src/freehand/control.py:102-102`
- `control.HistoryIndex.TURNS` — `src/freehand/control.py:103-103`
- `control.HistoryIndex.__init__` — `src/freehand/control.py:105-110`
- `control.HistoryIndex._extend` — `src/freehand/control.py:112-148`
- `control.HistoryIndex.page` — `src/freehand/control.py:150-189`
- `control.history` — `src/freehand/control.py:192-252`
- `control.item_summary` — `src/freehand/control.py:255-293`
- `control.said_item` — `src/freehand/control.py:296-296`
- `control.Controller` — `src/freehand/control.py:299-299`
- `control.Controller.__init__` — `src/freehand/control.py:300-358`
- `control.Controller.emit` — `src/freehand/control.py:361-409`
- `control.Controller._reply_written` — `src/freehand/control.py:411-426`
- `control.Controller.opening_history` — `src/freehand/control.py:428-444`
- `control.Controller.replay_after` — `src/freehand/control.py:446-455`
- `control.Controller.state` — `src/freehand/control.py:457-488`
- `control.Controller.questions_changed` — `src/freehand/control.py:490-491`
- `control.Controller.answer` — `src/freehand/control.py:493-500`
- `control.Controller.invalidate_suggestion` — `src/freehand/control.py:502-515`
- `control.Controller.refresh_conversation_settings` — `src/freehand/control.py:517-526`
- `control.Controller.suggest` — `src/freehand/control.py:528-539`
- `control.Controller.publish_suggestion` — `src/freehand/control.py:541-545`
- `control.Controller.account` — `src/freehand/control.py:547-555`
- `control.Controller._journal_size` — `src/freehand/control.py:558-562`
- `control.Controller.locked_elsewhere` — `src/freehand/control.py:564-582`
- `control.Controller.mine` — `src/freehand/control.py:584-586`
- `control.Controller.watch` — `src/freehand/control.py:588-618`
- `control.Controller.observe` — `src/freehand/control.py:620-675`
- `control.Controller.follow_output` — `src/freehand/control.py:677-718`
- `control.Controller.follow_output.read` — `src/freehand/control.py:687-715`
- `control.Controller.send` — `src/freehand/control.py:721-767`
- `control.Controller.forget_waiting` — `src/freehand/control.py:769-776`
- `control.Controller.unqueue` — `src/freehand/control.py:778-809`
- `control.Controller.name` — `src/freehand/control.py:811-815`
- `control.Controller.asked` — `src/freehand/control.py:817-819`
- `control.Controller.asked_count` — `src/freehand/control.py:821-823`
- `control.Controller.work` — `src/freehand/control.py:825-867`
- `control.Controller._finish_work` — `src/freehand/control.py:869-887`
- `control.Controller.return_waiting` — `src/freehand/control.py:889-910`
- `control.Controller.apply_pending` — `src/freehand/control.py:912-924`
- `control.Controller.turn` — `src/freehand/control.py:926-1057`
- `control.Controller.turn.record` — `src/freehand/control.py:937-952`
- `control.Controller.turn.finish_text` — `src/freehand/control.py:954-966`
- `control.Controller.turn.stopped` — `src/freehand/control.py:988-1002`
- `control.Controller.report_changes` — `src/freehand/control.py:1059-1070`
- `control.Controller.messages` — `src/freehand/control.py:1072-1076`
- `control.Controller.save_messages` — `src/freehand/control.py:1078-1080`
- `control.Controller.interrupt` — `src/freehand/control.py:1082-1099`
- `control.Controller._wait_snapshot` — `src/freehand/control.py:1101-1104`
- `control.Controller.idle` — `src/freehand/control.py:1106-1108`
- `control.Controller.shell` — `src/freehand/control.py:1111-1155`
- `control.Controller.shell.started` — `src/freehand/control.py:1125-1129`
- `control.Controller.changes` — `src/freehand/control.py:1157-1174`
- `control.Controller.undo` — `src/freehand/control.py:1176-1194`
- `control.Controller.revert_files` — `src/freehand/control.py:1196-1221`
- `control.Controller.cut_point` — `src/freehand/control.py:1223-1231`
- `control.Controller.rewind_preview` — `src/freehand/control.py:1233-1249`
- `control.Controller.rewind` — `src/freehand/control.py:1251-1301`
- `control.Controller.put_back` — `src/freehand/control.py:1303-1329`
- `control.Controller.branch` — `src/freehand/control.py:1331-1378`
- `control.Controller.IMAGE_FILE_MAX` — `src/freehand/control.py:1380-1380`
- `control.Controller.reply_image` — `src/freehand/control.py:1382-1410`
- `control.Controller.image_file` — `src/freehand/control.py:1412-1432`
- `control.Controller.context` — `src/freehand/control.py:1434-1442`
- `control.Controller.move` — `src/freehand/control.py:1444-1458`
- `control.Controller.configure` — `src/freehand/control.py:1460-1518`

## copilot_bridge.py（`src/freehand/copilot_bridge.py`，412 行）

- `copilot_bridge` — 模块（`src/freehand/copilot_bridge.py:1-412`）
- `copilot_bridge.history` — `src/freehand/copilot_bridge.py:19-54`
- `copilot_bridge.check_policy` — `src/freehand/copilot_bridge.py:57-64`
- `copilot_bridge.overflow_error` — `src/freehand/copilot_bridge.py:67-76`
- `copilot_bridge.Turn` — `src/freehand/copilot_bridge.py:79-79`
- `copilot_bridge.Turn.__init__` — `src/freehand/copilot_bridge.py:80-94`
- `copilot_bridge.Turn.event` — `src/freehand/copilot_bridge.py:96-165`
- `copilot_bridge.Turn.result` — `src/freehand/copilot_bridge.py:167-197`
- `copilot_bridge.options` — `src/freehand/copilot_bridge.py:200-208`
- `copilot_bridge.call` — `src/freehand/copilot_bridge.py:211-289`
- `copilot_bridge.call.track` — `src/freehand/copilot_bridge.py:229-233`
- `copilot_bridge.call.watch` — `src/freehand/copilot_bridge.py:235-252`
- `copilot_bridge.status` — `src/freehand/copilot_bridge.py:292-294`
- `copilot_bridge.storage_decision` — `src/freehand/copilot_bridge.py:297-299`
- `copilot_bridge.login` — `src/freehand/copilot_bridge.py:302-354`
- `copilot_bridge.serve` — `src/freehand/copilot_bridge.py:357-398`
- `copilot_bridge.main` — `src/freehand/copilot_bridge.py:401-408`

## daemon.py（`src/freehand/daemon.py`，200 行）

- `daemon` — 模块（`src/freehand/daemon.py:1-200`）
- `daemon.IDLE_S` — `src/freehand/daemon.py:26-26`
- `daemon.START_TIMEOUT_S` — `src/freehand/daemon.py:27-27`
- `daemon.state_path` — `src/freehand/daemon.py:30-31`
- `daemon.build_id` — `src/freehand/daemon.py:34-48`
- `daemon.read_state` — `src/freehand/daemon.py:51-56`
- `daemon._call` — `src/freehand/daemon.py:59-65`
- `daemon.ping` — `src/freehand/daemon.py:68-73`
- `daemon.ensure` — `src/freehand/daemon.py:76-135`
- `daemon._remove_own_state` — `src/freehand/daemon.py:138-158`
- `daemon.serve` — `src/freehand/daemon.py:161-200`
- `daemon.serve.watch` — `src/freehand/daemon.py:180-185`

## export.py（`src/freehand/export.py`，576 行）

- `export` — 模块（`src/freehand/export.py:1-576`）
- `export.MAX_OUTPUT_LINES` — `src/freehand/export.py:21-21`
- `export._journal_lines` — `src/freehand/export.py:24-31`
- `export.journal` — `src/freehand/export.py:34-39`
- `export._args` — `src/freehand/export.py:42-61`
- `export.user_text` — `src/freehand/export.py:64-69`
- `export.OLD_TEXT_CUT` — `src/freehand/export.py:72-72`
- `export._known_calls` — `src/freehand/export.py:75-94`
- `export._KIND_FIRST` — `src/freehand/export.py:97-97`
- `export._KIND_JOURNAL` — `src/freehand/export.py:98-98`
- `export.journal_kind` — `src/freehand/export.py:102-105`
- `export.asked_count` — `src/freehand/export.py:108-126`
- `export.timeline` — `src/freehand/export.py:129-137`
- `export.after_rewinds` — `src/freehand/export.py:140-155`
- `export._timeline` — `src/freehand/export.py:158-226`
- `export.bash_output` — `src/freehand/export.py:229-238`
- `export._with_pictures` — `src/freehand/export.py:241-252`
- `export.stored_images` — `src/freehand/export.py:255-257`
- `export.store_image` — `src/freehand/export.py:260-272`
- `export.LIGHT` — `src/freehand/export.py:278-278`
- `export.DARK` — `src/freehand/export.py:282-282`
- `export._vars` — `src/freehand/export.py:288-289`
- `export.CSS` — `src/freehand/export.py:292-292`
- `export.HIGHLIGHT_LIMIT` — `src/freehand/export.py:362-362`
- `export._code` — `src/freehand/export.py:365-385`
- `export._fence` — `src/freehand/export.py:388-393`
- `export._link` — `src/freehand/export.py:396-402`
- `export._md` — `src/freehand/export.py:405-410`
- `export._img` — `src/freehand/export.py:413-421`
- `export._tool` — `src/freehand/export.py:424-429`
- `export._folded` — `src/freehand/export.py:432-447`
- `export._diff` — `src/freehand/export.py:450-458`
- `export.export_html` — `src/freehand/export.py:461-576`
- `export.export_html.rel` — `src/freehand/export.py:471-473`
- `export.export_html.step` — `src/freehand/export.py:479-480`

## gitflow.py（`src/freehand/gitflow.py`，282 行）

- `gitflow` — 模块（`src/freehand/gitflow.py:1-282`）
- `gitflow._PRS` — `src/freehand/gitflow.py:19-19`
- `gitflow._PRS_LOCK` — `src/freehand/gitflow.py:20-20`
- `gitflow.PR_TTL` — `src/freehand/gitflow.py:21-21`
- `gitflow.web_url` — `src/freehand/gitflow.py:24-29`
- `gitflow._try` — `src/freehand/gitflow.py:32-38`
- `gitflow.default_branch` — `src/freehand/gitflow.py:41-46`
- `gitflow.pull_request` — `src/freehand/gitflow.py:49-69`
- `gitflow.forget_pull_request` — `src/freehand/gitflow.py:72-74`
- `gitflow.main_worktree` — `src/freehand/gitflow.py:77-79`
- `gitflow.summary` — `src/freehand/gitflow.py:82-115`
- `gitflow.quick_action` — `src/freehand/gitflow.py:118-150`
- `gitflow.quick_action.hint` — `src/freehand/gitflow.py:121-122`
- `gitflow.commit_all` — `src/freehand/gitflow.py:153-156`
- `gitflow.REMOTE_NAME` — `src/freehand/gitflow.py:159-159`
- `gitflow.remote_name` — `src/freehand/gitflow.py:162-166`
- `gitflow._valid_branch` — `src/freehand/gitflow.py:169-170`
- `gitflow.push_plan` — `src/freehand/gitflow.py:173-193`
- `gitflow.push` — `src/freehand/gitflow.py:196-211`
- `gitflow.create_pr` — `src/freehand/gitflow.py:214-232`
- `gitflow.branch_name` — `src/freehand/gitflow.py:235-239`
- `gitflow.new_worktree` — `src/freehand/gitflow.py:242-257`
- `gitflow.merge_back` — `src/freehand/gitflow.py:260-282`

## gitpaths.py（`src/freehand/gitpaths.py`，34 行）

- `gitpaths` — 模块（`src/freehand/gitpaths.py:1-34`）
- `gitpaths.LIMIT` — `src/freehand/gitpaths.py:7-7`
- `gitpaths.TooLong` — `src/freehand/gitpaths.py:10-10`
- `gitpaths._units` — `src/freehand/gitpaths.py:14-16`
- `gitpaths.batches` — `src/freehand/gitpaths.py:19-34`

## hooks.py（`src/freehand/hooks.py`，298 行）

- `hooks` — 模块（`src/freehand/hooks.py:1-298`）
- `hooks.EVENTS` — `src/freehand/hooks.py:32-32`
- `hooks.DEFAULT_TIMEOUT_S` — `src/freehand/hooks.py:33-33`
- `hooks.DEFAULT_FOOTER_TIMEOUT_S` — `src/freehand/hooks.py:34-34`
- `hooks.MAX_TIMEOUT_S` — `src/freehand/hooks.py:35-35`
- `hooks._clamp_timeout` — `src/freehand/hooks.py:38-43`
- `hooks.configured` — `src/freehand/hooks.py:46-63`
- `hooks._command_spec` — `src/freehand/hooks.py:66-84`
- `hooks.status_line_command` — `src/freehand/hooks.py:87-96`
- `hooks._read_stream` — `src/freehand/hooks.py:99-106`
- `hooks._hook_reason` — `src/freehand/hooks.py:109-115`
- `hooks._run_shell_json` — `src/freehand/hooks.py:118-143`
- `hooks.run_event` — `src/freehand/hooks.py:146-166`
- `hooks.run_status_line_command` — `src/freehand/hooks.py:169-181`
- `hooks.StatusLineCommand` — `src/freehand/hooks.py:184-184`
- `hooks.StatusLineCommand.__init__` — `src/freehand/hooks.py:187-199`
- `hooks.StatusLineCommand.line` — `src/freehand/hooks.py:201-204`
- `hooks.StatusLineCommand.trigger` — `src/freehand/hooks.py:206-220`
- `hooks.StatusLineCommand.close` — `src/freehand/hooks.py:222-226`
- `hooks.StatusLineCommand._set` — `src/freehand/hooks.py:228-233`
- `hooks.StatusLineCommand._run` — `src/freehand/hooks.py:235-256`
- `hooks.StatusLineCommand._wait_next` — `src/freehand/hooks.py:258-282`
- `hooks.attach` — `src/freehand/hooks.py:285-298`
- `hooks.attach.pre_bash` — `src/freehand/hooks.py:289-290`
- `hooks.attach.post_bash` — `src/freehand/hooks.py:292-294`

## html_preview.py（`src/freehand/html_preview.py`，108 行）

- `html_preview` — 模块（`src/freehand/html_preview.py:1-108`）
- `html_preview.HTML_FILES` — `src/freehand/html_preview.py:11-11`
- `html_preview.TYPES` — `src/freehand/html_preview.py:12-12`
- `html_preview.ASSET_MAX` — `src/freehand/html_preview.py:19-19`
- `html_preview.HTMLPreviews` — `src/freehand/html_preview.py:22-22`
- `html_preview.HTMLPreviews.__init__` — `src/freehand/html_preview.py:23-26`
- `html_preview.HTMLPreviews.url` — `src/freehand/html_preview.py:28-45`
- `html_preview.HTMLPreviews.close` — `src/freehand/html_preview.py:47-53`
- `html_preview.PreviewHandler` — `src/freehand/html_preview.py:56-56`
- `html_preview.PreviewHandler.previews` — `src/freehand/html_preview.py:57-57`
- `html_preview.PreviewHandler.log_message` — `src/freehand/html_preview.py:59-60`
- `html_preview.PreviewHandler.respond` — `src/freehand/html_preview.py:62-77`
- `html_preview.PreviewHandler.do_GET` — `src/freehand/html_preview.py:79-108`

## inputs.py（`src/freehand/inputs.py`，455 行）

- `inputs` — 模块（`src/freehand/inputs.py:1-455`）
- `inputs.SKIP_DIRS` — `src/freehand/inputs.py:22-22`
- `inputs.MAX_FILES` — `src/freehand/inputs.py:24-24`
- `inputs.GENERATED` — `src/freehand/inputs.py:26-26`
- `inputs.IMAGE_EXT_RE` — `src/freehand/inputs.py:31-31`
- `inputs._UNQUOTED_EXT_RE` — `src/freehand/inputs.py:32-32`
- `inputs._BARRIER_RE` — `src/freehand/inputs.py:33-33`
- `inputs._WS_RE` — `src/freehand/inputs.py:34-34`
- `inputs._IMAGE_TRAILERS` — `src/freehand/inputs.py:35-35`
- `inputs._iter_image_candidates` — `src/freehand/inputs.py:38-119`
- `inputs._iter_image_candidates.advance_q` — `src/freehand/inputs.py:49-54`
- `inputs._iter_image_candidates.next_any_q` — `src/freehand/inputs.py:56-62`
- `inputs.existing` — `src/freehand/inputs.py:122-136`
- `inputs._image_file` — `src/freehand/inputs.py:139-165`
- `inputs.FileIndex` — `src/freehand/inputs.py:168-168`
- `inputs.FileIndex.__init__` — `src/freehand/inputs.py:172-179`
- `inputs.FileIndex.list` — `src/freehand/inputs.py:181-202`
- `inputs.FileIndex._scan` — `src/freehand/inputs.py:205-221`
- `inputs.FileIndex.matches` — `src/freehand/inputs.py:223-247`
- `inputs.FileIndex.matches.rank` — `src/freehand/inputs.py:227-238`
- `inputs.ProjectHistory` — `src/freehand/inputs.py:250-250`
- `inputs.ProjectHistory.__init__` — `src/freehand/inputs.py:254-256`
- `inputs.ProjectHistory.load_history_strings` — `src/freehand/inputs.py:258-280`
- `inputs.ProjectHistory.load_history_strings.add` — `src/freehand/inputs.py:264-266`
- `inputs.ProjectHistory.store_string` — `src/freehand/inputs.py:282-287`
- `inputs.InputCompleter` — `src/freehand/inputs.py:290-290`
- `inputs.InputCompleter.__init__` — `src/freehand/inputs.py:291-293`
- `inputs.InputCompleter.get_completions` — `src/freehand/inputs.py:295-305`
- `inputs.find_images` — `src/freehand/inputs.py:308-326`
- `inputs.ClipboardError` — `src/freehand/inputs.py:329-329`
- `inputs.clipboard_image` — `src/freehand/inputs.py:333-382`
- `inputs.image_path` — `src/freehand/inputs.py:385-393`
- `inputs.run_shell` — `src/freehand/inputs.py:396-421`
- `inputs.shown_so_far` — `src/freehand/inputs.py:424-428`
- `inputs.stop_shell` — `src/freehand/inputs.py:431-450`
- `inputs.stopped` — `src/freehand/inputs.py:453-455`

## __init__.py（`src/freehand/integrations/__init__.py`，1 行）

- `__init__` — 模块（`src/freehand/integrations/__init__.py:1-1`）

## harbor.py（`src/freehand/integrations/harbor.py`，240 行）

- `harbor` — 模块（`src/freehand/integrations/harbor.py:1-240`）
- `harbor.log` — `src/freehand/integrations/harbor.py:33-33`
- `harbor.PKG` — `src/freehand/integrations/harbor.py:34-34`
- `harbor.RUNTIME` — `src/freehand/integrations/harbor.py:35-35`
- `harbor.PROMPT` — `src/freehand/integrations/harbor.py:36-36`
- `harbor.ENV_NOTE` — `src/freehand/integrations/harbor.py:37-37`
- `harbor._coerce` — `src/freehand/integrations/harbor.py:40-51`
- `harbor.FreehandAgent` — `src/freehand/integrations/harbor.py:54-54`
- `harbor.FreehandAgent.SUPPORTS_ATIF` — `src/freehand/integrations/harbor.py:55-55`
- `harbor.FreehandAgent.__init__` — `src/freehand/integrations/harbor.py:57-66`
- `harbor.FreehandAgent.name` — `src/freehand/integrations/harbor.py:69-70`
- `harbor.FreehandAgent.version` — `src/freehand/integrations/harbor.py:72-73`
- `harbor.FreehandAgent._config` — `src/freehand/integrations/harbor.py:76-99`
- `harbor.FreehandAgent._PY_BOOTSTRAP` — `src/freehand/integrations/harbor.py:103-103`
- `harbor.FreehandAgent._ROOT_CANDIDATES` — `src/freehand/integrations/harbor.py:117-117`
- `harbor.FreehandAgent._pick_root` — `src/freehand/integrations/harbor.py:119-133`
- `harbor.FreehandAgent.setup` — `src/freehand/integrations/harbor.py:135-149`
- `harbor.FreehandAgent.run` — `src/freehand/integrations/harbor.py:151-212`
- `harbor.FreehandAgent._poll_meta` — `src/freehand/integrations/harbor.py:215-221`
- `harbor.FreehandAgent._refresh` — `src/freehand/integrations/harbor.py:223-240`

## limits.py（`src/freehand/limits.py`，198 行）

- `limits` — 模块（`src/freehand/limits.py:1-198`）
- `limits.CODEX_TIMEOUT_S` — `src/freehand/limits.py:30-30`
- `limits.INSTALL_TIMEOUT_S` — `src/freehand/limits.py:31-31`
- `limits.CACHE_S` — `src/freehand/limits.py:32-32`
- `limits.CODEX_INSTALL` — `src/freehand/limits.py:33-33`
- `limits.CODEX_LOGIN` — `src/freehand/limits.py:34-34`
- `limits._cache` — `src/freehand/limits.py:36-36`
- `limits._lock` — `src/freehand/limits.py:37-37`
- `limits.find_codex` — `src/freehand/limits.py:40-55`
- `limits._program` — `src/freehand/limits.py:58-61`
- `limits.find_npm` — `src/freehand/limits.py:64-70`
- `limits.install_codex` — `src/freehand/limits.py:73-87`
- `limits._rpc` — `src/freehand/limits.py:90-125`
- `limits._codex_windows` — `src/freehand/limits.py:128-138`
- `limits.chatgpt` — `src/freehand/limits.py:141-165`
- `limits.READERS` — `src/freehand/limits.py:168-168`
- `limits.INSTALLERS` — `src/freehand/limits.py:171-171`
- `limits.install` — `src/freehand/limits.py:174-182`
- `limits.read` — `src/freehand/limits.py:185-198`

## managed.py（`src/freehand/managed.py`，119 行）

- `managed` — 模块（`src/freehand/managed.py:1-119`）
- `managed.layout` — `src/freehand/managed.py:15-24`
- `managed._active` — `src/freehand/managed.py:27-29`
- `managed.enabled` — `src/freehand/managed.py:32-34`
- `managed.allowed` — `src/freehand/managed.py:37-44`
- `managed.start` — `src/freehand/managed.py:47-51`
- `managed._link` — `src/freehand/managed.py:54-58`
- `managed.upgrade` — `src/freehand/managed.py:61-87`
- `managed._stage` — `src/freehand/managed.py:90-115`

## mcp.py（`src/freehand/mcp.py`，601 行）

- `mcp` — 模块（`src/freehand/mcp.py:1-601`）
- `mcp.PROTOCOL` — `src/freehand/mcp.py:42-42`
- `mcp.TIMEOUT_S` — `src/freehand/mcp.py:43-43`
- `mcp.DAEMON_IDLE_S` — `src/freehand/mcp.py:44-44`
- `mcp._SAFE_EXT` — `src/freehand/mcp.py:45-45`
- `mcp._NoRedirect` — `src/freehand/mcp.py:48-48`
- `mcp._NoRedirect.redirect_request` — `src/freehand/mcp.py:51-52`
- `mcp._OPENER` — `src/freehand/mcp.py:55-55`
- `mcp.McpError` — `src/freehand/mcp.py:58-58`
- `mcp.McpError.__init__` — `src/freehand/mcp.py:61-64`
- `mcp.McpTimeout` — `src/freehand/mcp.py:67-67`
- `mcp.expand` — `src/freehand/mcp.py:71-73`
- `mcp.servers` — `src/freehand/mcp.py:76-79`
- `mcp.describe` — `src/freehand/mcp.py:82-85`
- `mcp.Stdio` — `src/freehand/mcp.py:89-89`
- `mcp.Stdio.__init__` — `src/freehand/mcp.py:92-106`
- `mcp.Stdio._read` — `src/freehand/mcp.py:108-123`
- `mcp.Stdio._drain` — `src/freehand/mcp.py:125-128`
- `mcp.Stdio.said` — `src/freehand/mcp.py:130-132`
- `mcp.Stdio.alive` — `src/freehand/mcp.py:134-135`
- `mcp.Stdio.send` — `src/freehand/mcp.py:137-144`
- `mcp.Stdio.receive` — `src/freehand/mcp.py:146-158`
- `mcp.Stdio.close` — `src/freehand/mcp.py:160-166`
- `mcp.Http` — `src/freehand/mcp.py:169-169`
- `mcp.Http.__init__` — `src/freehand/mcp.py:172-183`
- `mcp.Http.send` — `src/freehand/mcp.py:185-202`
- `mcp.Http._post` — `src/freehand/mcp.py:204-250`
- `mcp.Http._take` — `src/freehand/mcp.py:252-257`
- `mcp.Http.receive` — `src/freehand/mcp.py:259-262`
- `mcp.Http.close` — `src/freehand/mcp.py:264-265`
- `mcp.Client` — `src/freehand/mcp.py:269-269`
- `mcp.Client.__init__` — `src/freehand/mcp.py:270-274`
- `mcp.Client.__enter__` — `src/freehand/mcp.py:276-286`
- `mcp.Client.__exit__` — `src/freehand/mcp.py:288-289`
- `mcp.Client.request` — `src/freehand/mcp.py:291-310`
- `mcp.Client.tools` — `src/freehand/mcp.py:312-327`
- `mcp.Client.call` — `src/freehand/mcp.py:329-330`
- `mcp._server_folder` — `src/freehand/mcp.py:333-340`
- `mcp._socket_path` — `src/freehand/mcp.py:343-356`
- `mcp._sock_call` — `src/freehand/mcp.py:359-387`
- `mcp._client_alive` — `src/freehand/mcp.py:390-391`
- `mcp._socket_id` — `src/freehand/mcp.py:394-399`
- `mcp._unlink_socket` — `src/freehand/mcp.py:402-405`
- `mcp.serve_daemon` — `src/freehand/mcp.py:408-502`
- `mcp.serve_daemon._release_socket` — `src/freehand/mcp.py:437-443`
- `mcp.PersistentClient` — `src/freehand/mcp.py:505-505`
- `mcp.PersistentClient.__init__` — `src/freehand/mcp.py:508-510`
- `mcp.PersistentClient._answers` — `src/freehand/mcp.py:512-519`
- `mcp.PersistentClient._ensure` — `src/freehand/mcp.py:521-534`
- `mcp.PersistentClient.__enter__` — `src/freehand/mcp.py:536-538`
- `mcp.PersistentClient.__exit__` — `src/freehand/mcp.py:540-541`
- `mcp.PersistentClient.tools` — `src/freehand/mcp.py:543-544`
- `mcp.PersistentClient.call` — `src/freehand/mcp.py:546-548`
- `mcp.open_client` — `src/freehand/mcp.py:551-558`
- `mcp.result_text` — `src/freehand/mcp.py:561-593`
- `mcp.note` — `src/freehand/mcp.py:596-601`

## mcp_oauth.py（`src/freehand/mcp_oauth.py`，401 行）

- `mcp_oauth` — 模块（`src/freehand/mcp_oauth.py:1-401`）
- `mcp_oauth.STORE` — `src/freehand/mcp_oauth.py:38-38`
- `mcp_oauth.SKEW_S` — `src/freehand/mcp_oauth.py:39-39`
- `mcp_oauth.CLIENT_NAME` — `src/freehand/mcp_oauth.py:40-40`
- `mcp_oauth.OAuthError` — `src/freehand/mcp_oauth.py:43-43`
- `mcp_oauth.store_path` — `src/freehand/mcp_oauth.py:48-49`
- `mcp_oauth._load` — `src/freehand/mcp_oauth.py:52-57`
- `mcp_oauth._save` — `src/freehand/mcp_oauth.py:60-70`
- `mcp_oauth._held` — `src/freehand/mcp_oauth.py:73-73`
- `mcp_oauth._locked` — `src/freehand/mcp_oauth.py:77-92`
- `mcp_oauth._valid_for` — `src/freehand/mcp_oauth.py:95-98`
- `mcp_oauth.entry` — `src/freehand/mcp_oauth.py:101-104`
- `mcp_oauth.forget` — `src/freehand/mcp_oauth.py:107-114`
- `mcp_oauth._NoRedirect` — `src/freehand/mcp_oauth.py:118-118`
- `mcp_oauth._NoRedirect.redirect_request` — `src/freehand/mcp_oauth.py:119-120`
- `mcp_oauth._OPENER` — `src/freehand/mcp_oauth.py:123-123`
- `mcp_oauth._validate_url` — `src/freehand/mcp_oauth.py:126-139`
- `mcp_oauth._fetch` — `src/freehand/mcp_oauth.py:142-164`
- `mcp_oauth._problem` — `src/freehand/mcp_oauth.py:167-171`
- `mcp_oauth.bearer_challenge` — `src/freehand/mcp_oauth.py:175-185`
- `mcp_oauth.challenge` — `src/freehand/mcp_oauth.py:188-196`
- `mcp_oauth._param` — `src/freehand/mcp_oauth.py:199-205`
- `mcp_oauth.discover` — `src/freehand/mcp_oauth.py:208-249`
- `mcp_oauth._Callback` — `src/freehand/mcp_oauth.py:253-253`
- `mcp_oauth._Callback.do_GET` — `src/freehand/mcp_oauth.py:254-261`
- `mcp_oauth._Callback.log_message` — `src/freehand/mcp_oauth.py:263-264`
- `mcp_oauth.login` — `src/freehand/mcp_oauth.py:267-329`
- `mcp_oauth._tokens` — `src/freehand/mcp_oauth.py:332-337`
- `mcp_oauth.expand` — `src/freehand/mcp_oauth.py:340-341`
- `mcp_oauth.refresh` — `src/freehand/mcp_oauth.py:345-364`
- `mcp_oauth.access_token` — `src/freehand/mcp_oauth.py:367-385`
- `mcp_oauth.renew` — `src/freehand/mcp_oauth.py:388-401`

## meter.py（`src/freehand/meter.py`，333 行）

- `meter` — 模块（`src/freehand/meter.py:1-333`）
- `meter.TRAVEL` — `src/freehand/meter.py:23-23`
- `meter.TOTAL` — `src/freehand/meter.py:25-25`
- `meter.PULSE` — `src/freehand/meter.py:27-27`
- `meter.REFRESH` — `src/freehand/meter.py:28-28`
- `meter.STAGE_ROWS` — `src/freehand/meter.py:29-29`
- `meter.WHITE` — `src/freehand/meter.py:30-30`
- `meter.blend` — `src/freehand/meter.py:33-36`
- `meter._oklch` — `src/freehand/meter.py:39-47`
- `meter._hex` — `src/freehand/meter.py:50-59`
- `meter.tint` — `src/freehand/meter.py:62-71`
- `meter.shimmer` — `src/freehand/meter.py:74-84`
- `meter.is_dark` — `src/freehand/meter.py:87-88`
- `meter.hot` — `src/freehand/meter.py:91-93`
- `meter.ease` — `src/freehand/meter.py:96-98`
- `meter.KINDS` — `src/freehand/meter.py:101-101`
- `meter.PARTS` — `src/freehand/meter.py:102-102`
- `meter.bar_width` — `src/freehand/meter.py:105-111`
- `meter.Cell` — `src/freehand/meter.py:115-115`
- `meter.Cell.ch` — `src/freehand/meter.py:116-116`
- `meter.Cell.fg` — `src/freehand/meter.py:117-117`
- `meter.Cell.bg` — `src/freehand/meter.py:118-118`
- `meter.Cell.bold` — `src/freehand/meter.py:119-119`
- `meter.Cell.style` — `src/freehand/meter.py:121-123`
- `meter.Slam` — `src/freehand/meter.py:126-126`
- `meter.Slam.__init__` — `src/freehand/meter.py:130-141`
- `meter.Slam.clock` — `src/freehand/meter.py:143-145`
- `meter.Slam.done` — `src/freehand/meter.py:147-148`
- `meter.Slam.line` — `src/freehand/meter.py:150-155`
- `meter.Slam.edge` — `src/freehand/meter.py:157-167`
- `meter.ramp` — `src/freehand/meter.py:170-174`
- `meter.spectrum` — `src/freehand/meter.py:177-179`
- `meter.gradient` — `src/freehand/meter.py:182-185`
- `meter.bar` — `src/freehand/meter.py:188-219`
- `meter._block` — `src/freehand/meter.py:222-243`
- `meter.footer` — `src/freehand/meter.py:246-248`
- `meter.stage` — `src/freehand/meter.py:251-333`

## modelicons.py（`src/freehand/modelicons.py`，162 行）

- `modelicons` — 模块（`src/freehand/modelicons.py:1-162`）
- `modelicons.BUNDLED` — `src/freehand/modelicons.py:24-24`
- `modelicons.SLUG` — `src/freehand/modelicons.py:25-25`
- `modelicons.DATED` — `src/freehand/modelicons.py:26-26`
- `modelicons._lock` — `src/freehand/modelicons.py:28-28`
- `modelicons._index` — `src/freehand/modelicons.py:29-29`
- `modelicons.norm` — `src/freehand/modelicons.py:32-34`
- `modelicons.base` — `src/freehand/modelicons.py:37-42`
- `modelicons._vote` — `src/freehand/modelicons.py:45-47`
- `modelicons.build` — `src/freehand/modelicons.py:50-75`
- `modelicons.index` — `src/freehand/modelicons.py:78-90`
- `modelicons._brand` — `src/freehand/modelicons.py:93-107`
- `modelicons.icon_for` — `src/freehand/modelicons.py:110-151`
- `modelicons.icons_for` — `src/freehand/modelicons.py:154-156`
- `modelicons.svg` — `src/freehand/modelicons.py:159-162`

## modelmetadata.py（`src/freehand/modelmetadata.py`，172 行）

- `modelmetadata` — 模块（`src/freehand/modelmetadata.py:1-172`）
- `modelmetadata.LIMITS` — `src/freehand/modelmetadata.py:10-10`
- `modelmetadata.LEVELS` — `src/freehand/modelmetadata.py:12-12`
- `modelmetadata.DEFAULT_EFFORTS` — `src/freehand/modelmetadata.py:13-13`
- `modelmetadata.HOST_PROVIDERS` — `src/freehand/modelmetadata.py:16-16`
- `modelmetadata.clean` — `src/freehand/modelmetadata.py:24-34`
- `modelmetadata.capabilities` — `src/freehand/modelmetadata.py:37-41`
- `modelmetadata.build` — `src/freehand/modelmetadata.py:44-79`
- `modelmetadata.effort_levels` — `src/freehand/modelmetadata.py:82-103`
- `modelmetadata.clean_efforts` — `src/freehand/modelmetadata.py:106-112`
- `modelmetadata.build_efforts` — `src/freehand/modelmetadata.py:115-131`
- `modelmetadata.efforts` — `src/freehand/modelmetadata.py:134-148`
- `modelmetadata.bundled_efforts` — `src/freehand/modelmetadata.py:152-157`
- `modelmetadata.bundled` — `src/freehand/modelmetadata.py:161-168`
- `modelmetadata.lookup` — `src/freehand/modelmetadata.py:171-172`

## pip_updates.py（`src/freehand/pip_updates.py`，154 行）

- `pip_updates` — 模块（`src/freehand/pip_updates.py:1-154`）
- `pip_updates.DIST` — `src/freehand/pip_updates.py:20-20`
- `pip_updates.sites` — `src/freehand/pip_updates.py:23-28`
- `pip_updates.installation` — `src/freehand/pip_updates.py:31-51`
- `pip_updates.location` — `src/freehand/pip_updates.py:54-56`
- `pip_updates.using_installation` — `src/freehand/pip_updates.py:60-73`
- `pip_updates.start` — `src/freehand/pip_updates.py:76-89`
- `pip_updates.install` — `src/freehand/pip_updates.py:92-103`
- `pip_updates._idle` — `src/freehand/pip_updates.py:107-120`
- `pip_updates._stage` — `src/freehand/pip_updates.py:123-150`
- `pip_updates._stage.run` — `src/freehand/pip_updates.py:129-130`

## questions.py（`src/freehand/questions.py`，293 行）

- `questions` — 模块（`src/freehand/questions.py:1-293`）
- `questions.SPEC` — `src/freehand/questions.py:10-10`
- `questions.validate` — `src/freehand/questions.py:74-96`
- `questions.receipt` — `src/freehand/questions.py:99-112`
- `questions.pending_id` — `src/freehand/questions.py:115-121`
- `questions.answered` — `src/freehand/questions.py:124-132`
- `questions.Questions` — `src/freehand/questions.py:135-135`
- `questions.Questions.spec` — `src/freehand/questions.py:136-136`
- `questions.Questions.__init__` — `src/freehand/questions.py:138-150`
- `questions.Questions.snapshot` — `src/freehand/questions.py:152-154`
- `questions.Questions.draft` — `src/freehand/questions.py:156-159`
- `questions.Questions.watch` — `src/freehand/questions.py:161-163`
- `questions.Questions.unwatch` — `src/freehand/questions.py:165-169`
- `questions.Questions.report_drafts` — `src/freehand/questions.py:171-177`
- `questions.Questions.finish_turn` — `src/freehand/questions.py:179-196`
- `questions.Questions._already_pending` — `src/freehand/questions.py:198-209`
- `questions.Questions.__call__` — `src/freehand/questions.py:211-240`
- `questions.Questions.answer` — `src/freehand/questions.py:242-272`
- `questions.Questions.reopen` — `src/freehand/questions.py:274-284`
- `questions.Questions.clear` — `src/freehand/questions.py:286-293`

## __init__.py（`src/freehand/runtime/__init__.py`，1 行）

- `__init__` — 模块（`src/freehand/runtime/__init__.py:1-1`）

## agent.py（`src/freehand/runtime/agent.py`，2353 行）

- `agent` — 模块（`src/freehand/runtime/agent.py:1-2353`）
- `agent.image_mime` — `src/freehand/runtime/agent.py:69-69`
- `agent.VERSION` — `src/freehand/runtime/agent.py:71-71`
- `agent.H` — `src/freehand/runtime/agent.py:72-72`
- `agent.RUNTIME_DIR` — `src/freehand/runtime/agent.py:73-73`
- `agent.RETRY_DELAY_S` — `src/freehand/runtime/agent.py:74-74`
- `agent.CONNECTION_RETRY_DELAY_S` — `src/freehand/runtime/agent.py:75-75`
- `agent.NETWORK_ERRORS` — `src/freehand/runtime/agent.py:76-76`
- `agent.NON_RETRYABLE_CODES` — `src/freehand/runtime/agent.py:78-78`
- `agent.USAGE_LIMIT_CODE` — `src/freehand/runtime/agent.py:87-87`
- `agent._per_million` — `src/freehand/runtime/agent.py:89-90`
- `agent.LONG_CONTEXT_ABOVE` — `src/freehand/runtime/agent.py:97-97`
- `agent.PRICING` — `src/freehand/runtime/agent.py:98-98`
- `agent.cached_pricing` — `src/freehand/runtime/agent.py:160-174`
- `agent.base_model` — `src/freehand/runtime/agent.py:177-189`
- `agent.DEFAULT_CONFIG` — `src/freehand/runtime/agent.py:191-191`
- `agent.tool_specs` — `src/freehand/runtime/agent.py:277-301`
- `agent._tool_specs` — `src/freehand/runtime/agent.py:304-324`
- `agent.TOOLS` — `src/freehand/runtime/agent.py:327-327`
- `agent.now` — `src/freehand/runtime/agent.py:331-332`
- `agent.sha` — `src/freehand/runtime/agent.py:335-336`
- `agent.read_json` — `src/freehand/runtime/agent.py:339-343`
- `agent.write_json` — `src/freehand/runtime/agent.py:346-351`
- `agent.src_hash` — `src/freehand/runtime/agent.py:354-360`
- `agent.image_part` — `src/freehand/runtime/agent.py:363-369`
- `agent.REQUIRED_ARGS` — `src/freehand/runtime/agent.py:372-372`
- `agent.NO_RESULT` — `src/freehand/runtime/agent.py:373-373`
- `agent.UNPAIRED` — `src/freehand/runtime/agent.py:375-375`
- `agent.invalid_arguments` — `src/freehand/runtime/agent.py:380-390`
- `agent.IMAGE_TOKENS_EST` — `src/freehand/runtime/agent.py:393-393`
- `agent.text_size` — `src/freehand/runtime/agent.py:396-412`
- `agent.text_size.strip` — `src/freehand/runtime/agent.py:401-410`
- `agent.estimate_tokens` — `src/freehand/runtime/agent.py:415-422`
- `agent.IMAGE_TYPES` — `src/freehand/runtime/agent.py:425-425`
- `agent.TEXT_TYPES` — `src/freehand/runtime/agent.py:426-426`
- `agent.VIEW_LABEL_CHARS` — `src/freehand/runtime/agent.py:427-427`
- `agent.image_payload` — `src/freehand/runtime/agent.py:430-436`
- `agent.image_size` — `src/freehand/runtime/agent.py:439-459`
- `agent._edit_tokens` — `src/freehand/runtime/agent.py:462-482`
- `agent._image_message` — `src/freehand/runtime/agent.py:485-491`
- `agent.viewed_images` — `src/freehand/runtime/agent.py:494-517`
- `agent.strip_image_parts` — `src/freehand/runtime/agent.py:520-536`
- `agent.strip_reasoning_items` — `src/freehand/runtime/agent.py:539-544`
- `agent.dev_message` — `src/freehand/runtime/agent.py:547-548`
- `agent.user_message` — `src/freehand/runtime/agent.py:551-552`
- `agent.truncate_middle` — `src/freehand/runtime/agent.py:555-562`
- `agent.ModelError` — `src/freehand/runtime/agent.py:565-565`
- `agent.ModelError.__init__` — `src/freehand/runtime/agent.py:568-573`
- `agent.ModelError.rejects_transcript_edit` — `src/freehand/runtime/agent.py:575-589`
- `agent.image_input_error` — `src/freehand/runtime/agent.py:592-599`
- `agent._connection_problem` — `src/freehand/runtime/agent.py:602-621`
- `agent.LOCAL_REFUSED_TRIES` — `src/freehand/runtime/agent.py:624-624`
- `agent.refused_here` — `src/freehand/runtime/agent.py:627-634`
- `agent.error_detail` — `src/freehand/runtime/agent.py:637-661`
- `agent._innermost` — `src/freehand/runtime/agent.py:664-678`
- `agent.retry_delay` — `src/freehand/runtime/agent.py:681-682`
- `agent.connection_failure` — `src/freehand/runtime/agent.py:685-688`
- `agent.network_error` — `src/freehand/runtime/agent.py:691-693`
- `agent.Cancelled` — `src/freehand/runtime/agent.py:696-696`
- `agent.Resume` — `src/freehand/runtime/agent.py:700-700`
- `agent.Resume.turn` — `src/freehand/runtime/agent.py:702-702`
- `agent.SessionBusy` — `src/freehand/runtime/agent.py:705-705`
- `agent.plan_signs` — `src/freehand/runtime/agent.py:710-725`
- `agent.supports_persistent` — `src/freehand/runtime/agent.py:728-733`
- `agent.latest_deadline` — `src/freehand/runtime/agent.py:736-737`
- `agent.PERSISTENT_UNAVAILABLE` — `src/freehand/runtime/agent.py:740-740`
- `agent.DEADLINE_EXPIRED` — `src/freehand/runtime/agent.py:741-741`
- `agent.Agent` — `src/freehand/runtime/agent.py:744-744`
- `agent.Agent.user_agent` — `src/freehand/runtime/agent.py:746-746`
- `agent.Agent.__init__` — `src/freehand/runtime/agent.py:748-814`
- `agent.Agent._user_input_enabled` — `src/freehand/runtime/agent.py:817-818`
- `agent.Agent.tools` — `src/freehand/runtime/agent.py:821-825`
- `agent.Agent.log` — `src/freehand/runtime/agent.py:828-834`
- `agent.Agent.observe` — `src/freehand/runtime/agent.py:836-841`
- `agent.Agent.reset_cancel` — `src/freehand/runtime/agent.py:844-846`
- `agent.Agent._set_abort` — `src/freehand/runtime/agent.py:848-856`
- `agent.Agent.cancel` — `src/freehand/runtime/agent.py:858-881`
- `agent.Agent._check_cancel` — `src/freehand/runtime/agent.py:883-885`
- `agent.Agent._sleep` — `src/freehand/runtime/agent.py:887-889`
- `agent.Agent.queue_message` — `src/freehand/runtime/agent.py:891-898`
- `agent.Agent.steered` — `src/freehand/runtime/agent.py:900-908`
- `agent.Agent.unqueue` — `src/freehand/runtime/agent.py:910-911`
- `agent.Agent.withdraw_pending` — `src/freehand/runtime/agent.py:913-923`
- `agent.Agent.take_pending` — `src/freehand/runtime/agent.py:925-930`
- `agent.Agent.take_inbox` — `src/freehand/runtime/agent.py:932-934`
- `agent.Agent._on_stream` — `src/freehand/runtime/agent.py:936-949`
- `agent.Agent.journal` — `src/freehand/runtime/agent.py:951-954`
- `agent.Agent.load_config` — `src/freehand/runtime/agent.py:956-978`
- `agent.Agent.load_prompt` — `src/freehand/runtime/agent.py:980-994`
- `agent.Agent.switch_api` — `src/freehand/runtime/agent.py:996-1024`
- `agent.Agent.append_note` — `src/freehand/runtime/agent.py:1026-1029`
- `agent.Agent.flush_notes` — `src/freehand/runtime/agent.py:1031-1034`
- `agent.Agent.repair_tool_pairs` — `src/freehand/runtime/agent.py:1036-1045`
- `agent.Agent.save_mid_turn` — `src/freehand/runtime/agent.py:1047-1056`
- `agent.Agent.handle_refusal` — `src/freehand/runtime/agent.py:1059-1078`
- `agent.Agent.save_transcript` — `src/freehand/runtime/agent.py:1080-1095`
- `agent.Agent.load_transcript_if_edited` — `src/freehand/runtime/agent.py:1097-1145`
- `agent.Agent.sync` — `src/freehand/runtime/agent.py:1147-1162`
- `agent.Agent.save_meta` — `src/freehand/runtime/agent.py:1164-1166`
- `agent.Agent._transcript_items` — `src/freehand/runtime/agent.py:1169-1174`
- `agent.Agent._recover_turn` — `src/freehand/runtime/agent.py:1176-1193`
- `agent.Agent.load_state` — `src/freehand/runtime/agent.py:1195-1229`
- `agent.Agent.credentials` — `src/freehand/runtime/agent.py:1232-1245`
- `agent.Agent._retry_limit` — `src/freehand/runtime/agent.py:1247-1250`
- `agent.Agent._backoff` — `src/freehand/runtime/agent.py:1252-1267`
- `agent.Agent.fallback_http` — `src/freehand/runtime/agent.py:1269-1273`
- `agent.Agent._send_once` — `src/freehand/runtime/agent.py:1275-1295`
- `agent.Agent._send_request` — `src/freehand/runtime/agent.py:1297-1329`
- `agent.Agent._gave_up` — `src/freehand/runtime/agent.py:1331-1346`
- `agent.Agent.failure_text` — `src/freehand/runtime/agent.py:1348-1389`
- `agent.Agent.call_model` — `src/freehand/runtime/agent.py:1391-1489`
- `agent.Agent.sending` — `src/freehand/runtime/agent.py:1491-1494`
- `agent.Agent._outcome` — `src/freehand/runtime/agent.py:1496-1498`
- `agent.Agent._rates` — `src/freehand/runtime/agent.py:1500-1509`
- `agent.Agent.account` — `src/freehand/runtime/agent.py:1511-1562`
- `agent.Agent._budget_stop` — `src/freehand/runtime/agent.py:1564-1574`
- `agent.Agent.compaction_event` — `src/freehand/runtime/agent.py:1576-1578`
- `agent.Agent.compact_context` — `src/freehand/runtime/agent.py:1580-1690`
- `agent.Agent.out_path` — `src/freehand/runtime/agent.py:1693-1694`
- `agent.Agent.tool_bash` — `src/freehand/runtime/agent.py:1696-1785`
- `agent.Agent._wait_command` — `src/freehand/runtime/agent.py:1787-1821`
- `agent.Agent._refresh_cache` — `src/freehand/runtime/agent.py:1823-1855`
- `agent.Agent._refresh_cache.send` — `src/freehand/runtime/agent.py:1828-1835`
- `agent.Agent._session_lock` — `src/freehand/runtime/agent.py:1858-1876`
- `agent.Agent.locked_elsewhere` — `src/freehand/runtime/agent.py:1878-1891`
- `agent.Agent.status_line` — `src/freehand/runtime/agent.py:1894-1903`
- `agent.Agent.finish` — `src/freehand/runtime/agent.py:1905-1913`
- `agent.Agent.start` — `src/freehand/runtime/agent.py:1915-1930`
- `agent.Agent.run` — `src/freehand/runtime/agent.py:1932-1950`
- `agent.Agent._append_user` — `src/freehand/runtime/agent.py:1952-1960`
- `agent.Agent.cut_items` — `src/freehand/runtime/agent.py:1962-1967`
- `agent.Agent.add_user_context` — `src/freehand/runtime/agent.py:1969-1980`
- `agent.Agent.can_resume` — `src/freehand/runtime/agent.py:1982-1983`
- `agent.Agent.submit` — `src/freehand/runtime/agent.py:1985-2034`
- `agent.Agent.interrupted` — `src/freehand/runtime/agent.py:2036-2046`
- `agent.Agent._context_full` — `src/freehand/runtime/agent.py:2048-2052`
- `agent.Agent.run_turn` — `src/freehand/runtime/agent.py:2054-2323`
- `agent.main` — `src/freehand/runtime/agent.py:2326-2349`

## auth.py（`src/freehand/runtime/auth.py`，562 行）

- `auth` — 模块（`src/freehand/runtime/auth.py:1-562`）
- `auth.USER_AGENT` — `src/freehand/runtime/auth.py:43-43`
- `auth.AGENT_NAME` — `src/freehand/runtime/auth.py:45-45`
- `auth.DYNAMIC_CLIENT_ID` — `src/freehand/runtime/auth.py:46-46`
- `auth.RESOURCE` — `src/freehand/runtime/auth.py:47-47`
- `auth.PLAN_SCOPE` — `src/freehand/runtime/auth.py:48-48`
- `auth.SCOPE` — `src/freehand/runtime/auth.py:49-49`
- `auth.CALLBACK_PATH` — `src/freehand/runtime/auth.py:50-50`
- `auth.DEFAULT_PORT` — `src/freehand/runtime/auth.py:51-51`
- `auth.USAGE_URL` — `src/freehand/runtime/auth.py:52-52`
- `auth.REFRESH_MARGIN_S` — `src/freehand/runtime/auth.py:53-53`
- `auth.TERMINAL_REFRESH_ERRORS` — `src/freehand/runtime/auth.py:55-55`
- `auth.AuthError` — `src/freehand/runtime/auth.py:59-59`
- `auth.NeedLogin` — `src/freehand/runtime/auth.py:63-63`
- `auth._PRIVATE_HOMES` — `src/freehand/runtime/auth.py:67-67`
- `auth.home` — `src/freehand/runtime/auth.py:70-83`
- `auth.auth_base` — `src/freehand/runtime/auth.py:86-87`
- `auth.b64url` — `src/freehand/runtime/auth.py:90-91`
- `auth.jwt_claims` — `src/freehand/runtime/auth.py:94-99`
- `auth.error_code` — `src/freehand/runtime/auth.py:102-112`
- `auth._NoRedirect` — `src/freehand/runtime/auth.py:115-115`
- `auth._NoRedirect.redirect_request` — `src/freehand/runtime/auth.py:116-117`
- `auth.api_opener` — `src/freehand/runtime/auth.py:120-149`
- `auth.api_opener.create` — `src/freehand/runtime/auth.py:123-125`
- `auth.post_form` — `src/freehand/runtime/auth.py:152-158`
- `auth.get_json` — `src/freehand/runtime/auth.py:161-166`
- `auth.Store` — `src/freehand/runtime/auth.py:170-170`
- `auth.Store.__init__` — `src/freehand/runtime/auth.py:173-175`
- `auth.Store.load` — `src/freehand/runtime/auth.py:177-184`
- `auth.Store._write_private` — `src/freehand/runtime/auth.py:186-195`
- `auth.Store.save` — `src/freehand/runtime/auth.py:197-198`
- `auth.Store.host_id` — `src/freehand/runtime/auth.py:200-211`
- `auth.Store.active` — `src/freehand/runtime/auth.py:213-215`
- `auth.Store.has_login` — `src/freehand/runtime/auth.py:217-219`
- `auth.Store.api_keys` — `src/freehand/runtime/auth.py:221-228`
- `auth.Store.set_api_key` — `src/freehand/runtime/auth.py:230-243`
- `auth.Store._locked` — `src/freehand/runtime/auth.py:246-254`
- `auth.Store.access_token` — `src/freehand/runtime/auth.py:256-288`
- `auth._clear_tokens` — `src/freehand/runtime/auth.py:291-293`
- `auth._apply_token_response` — `src/freehand/runtime/auth.py:296-306`
- `auth._Callback` — `src/freehand/runtime/auth.py:310-310`
- `auth._Callback.__init__` — `src/freehand/runtime/auth.py:313-360`
- `auth._Callback.redirect_uri` — `src/freehand/runtime/auth.py:363-364`
- `auth._Callback.close` — `src/freehand/runtime/auth.py:366-368`
- `auth.check_id_token` — `src/freehand/runtime/auth.py:371-386`
- `auth.login` — `src/freehand/runtime/auth.py:389-451`
- `auth.logout` — `src/freehand/runtime/auth.py:454-477`
- `auth.list_models` — `src/freehand/runtime/auth.py:480-487`
- `auth.GOOGLE_INSTALL` — `src/freehand/runtime/auth.py:495-495`
- `auth.GOOGLE_LOGIN` — `src/freehand/runtime/auth.py:496-496`
- `auth.GOOGLE_SCOPES` — `src/freehand/runtime/auth.py:497-497`
- `auth._google` — `src/freehand/runtime/auth.py:498-498`
- `auth._google_lock` — `src/freehand/runtime/auth.py:499-499`
- `auth.google_credentials_file` — `src/freehand/runtime/auth.py:502-515`
- `auth.google_installed` — `src/freehand/runtime/auth.py:518-523`
- `auth.google_problem` — `src/freehand/runtime/auth.py:526-533`
- `auth.google_token` — `src/freehand/runtime/auth.py:536-562`

## calltrace.py（`src/freehand/runtime/calltrace.py`，182 行）

- `calltrace` — 模块（`src/freehand/runtime/calltrace.py:1-182`）
- `calltrace.HOLE` — `src/freehand/runtime/calltrace.py:35-35`
- `calltrace.trace_dir` — `src/freehand/runtime/calltrace.py:38-44`
- `calltrace._json` — `src/freehand/runtime/calltrace.py:47-48`
- `calltrace._sha` — `src/freehand/runtime/calltrace.py:51-52`
- `calltrace.mark_cache_points` — `src/freehand/runtime/calltrace.py:55-65`
- `calltrace.Trace` — `src/freehand/runtime/calltrace.py:68-68`
- `calltrace.Trace.__init__` — `src/freehand/runtime/calltrace.py:69-82`
- `calltrace.Trace.put` — `src/freehand/runtime/calltrace.py:84-91`
- `calltrace.Trace.request` — `src/freehand/runtime/calltrace.py:93-108`
- `calltrace.Trace.response` — `src/freehand/runtime/calltrace.py:110-113`
- `calltrace.Trace.note` — `src/freehand/runtime/calltrace.py:115-117`
- `calltrace.Trace.edit` — `src/freehand/runtime/calltrace.py:119-125`
- `calltrace.Trace._write` — `src/freehand/runtime/calltrace.py:127-129`
- `calltrace._lines` — `src/freehand/runtime/calltrace.py:133-143`
- `calltrace.Reader` — `src/freehand/runtime/calltrace.py:146-146`
- `calltrace.Reader.__init__` — `src/freehand/runtime/calltrace.py:149-166`
- `calltrace.Reader.body` — `src/freehand/runtime/calltrace.py:168-173`
- `calltrace.Reader.check` — `src/freehand/runtime/calltrace.py:175-176`
- `calltrace.Reader.output` — `src/freehand/runtime/calltrace.py:178-182`

## compaction.py（`src/freehand/runtime/compaction.py`，262 行）

- `compaction` — 模块（`src/freehand/runtime/compaction.py:1-262`）
- `compaction.DEFAULTS` — `src/freehand/runtime/compaction.py:13-13`
- `compaction.PREFIX` — `src/freehand/runtime/compaction.py:14-14`
- `compaction.SUFFIX` — `src/freehand/runtime/compaction.py:15-15`
- `compaction.SYSTEM` — `src/freehand/runtime/compaction.py:16-16`
- `compaction.FORMAT` — `src/freehand/runtime/compaction.py:18-18`
- `compaction.SPLIT_FORMAT` — `src/freehand/runtime/compaction.py:32-32`
- `compaction.SummaryRequest` — `src/freehand/runtime/compaction.py:37-37`
- `compaction.SummaryRequest.__init__` — `src/freehand/runtime/compaction.py:40-46`
- `compaction.SummaryRequest.__getattr__` — `src/freehand/runtime/compaction.py:48-49`
- `compaction.SummaryRequest.__setattr__` — `src/freehand/runtime/compaction.py:51-56`
- `compaction.validate` — `src/freehand/runtime/compaction.py:59-87`
- `compaction.validate.budgets` — `src/freehand/runtime/compaction.py:69-76`
- `compaction.settings` — `src/freehand/runtime/compaction.py:90-95`
- `compaction.threshold` — `src/freehand/runtime/compaction.py:98-104`
- `compaction.text` — `src/freehand/runtime/compaction.py:107-113`
- `compaction.estimate` — `src/freehand/runtime/compaction.py:116-128`
- `compaction.estimate.chars` — `src/freehand/runtime/compaction.py:117-127`
- `compaction.fingerprint` — `src/freehand/runtime/compaction.py:131-132`
- `compaction.usage_checkpoint` — `src/freehand/runtime/compaction.py:135-137`
- `compaction.context_tokens` — `src/freehand/runtime/compaction.py:140-148`
- `compaction.calls_and_results` — `src/freehand/runtime/compaction.py:151-167`
- `compaction.user_start` — `src/freehand/runtime/compaction.py:170-172`
- `compaction.prepare` — `src/freehand/runtime/compaction.py:175-207`
- `compaction.serialize` — `src/freehand/runtime/compaction.py:210-241`
- `compaction.prompt` — `src/freehand/runtime/compaction.py:244-248`
- `compaction.overflow` — `src/freehand/runtime/compaction.py:251-262`

## copilot.py（`src/freehand/runtime/copilot.py`，328 行）

- `copilot` — 模块（`src/freehand/runtime/copilot.py:1-328`）
- `copilot.IDLE_SECONDS` — `src/freehand/runtime/copilot.py:24-24`
- `copilot.INSTALL` — `src/freehand/runtime/copilot.py:25-25`
- `copilot.CopilotError` — `src/freehand/runtime/copilot.py:29-29`
- `copilot.CopilotError.__init__` — `src/freehand/runtime/copilot.py:30-32`
- `copilot.INSTALL_DIRS` — `src/freehand/runtime/copilot.py:36-36`
- `copilot.DISCOVERY_SECONDS` — `src/freehand/runtime/copilot.py:37-37`
- `copilot.RECHECK_SECONDS` — `src/freehand/runtime/copilot.py:38-38`
- `copilot._checked` — `src/freehand/runtime/copilot.py:39-39`
- `copilot.child_env` — `src/freehand/runtime/copilot.py:42-51`
- `copilot.launcher_python` — `src/freehand/runtime/copilot.py:54-70`
- `copilot.app_version` — `src/freehand/runtime/copilot.py:73-78`
- `copilot.sdk_version` — `src/freehand/runtime/copilot.py:81-100`
- `copilot.installed_pythons` — `src/freehand/runtime/copilot.py:103-109`
- `copilot.installed_python` — `src/freehand/runtime/copilot.py:112-115`
- `copilot.install_hint` — `src/freehand/runtime/copilot.py:118-128`
- `copilot.interpreter` — `src/freehand/runtime/copilot.py:131-140`
- `copilot.available` — `src/freehand/runtime/copilot.py:143-144`
- `copilot.cached_status` — `src/freehand/runtime/copilot.py:147-152`
- `copilot.remember` — `src/freehand/runtime/copilot.py:155-166`
- `copilot.storage` — `src/freehand/runtime/copilot.py:169-172`
- `copilot.storage_notice` — `src/freehand/runtime/copilot.py:175-177`
- `copilot.ready` — `src/freehand/runtime/copilot.py:180-182`
- `copilot.Bridge` — `src/freehand/runtime/copilot.py:185-185`
- `copilot.Bridge.__init__` — `src/freehand/runtime/copilot.py:186-191`
- `copilot.Bridge.start` — `src/freehand/runtime/copilot.py:193-242`
- `copilot.Bridge.start.read` — `src/freehand/runtime/copilot.py:229-241`
- `copilot.Bridge.request` — `src/freehand/runtime/copilot.py:244-289`
- `copilot.Bridge._idle_close` — `src/freehand/runtime/copilot.py:291-296`
- `copilot.Bridge.close` — `src/freehand/runtime/copilot.py:298-316`
- `copilot.invoke` — `src/freehand/runtime/copilot.py:319-328`

## imagefiles.py（`src/freehand/runtime/imagefiles.py`，240 行）

- `imagefiles` — 模块（`src/freehand/runtime/imagefiles.py:1-240`）
- `imagefiles.PREFIX` — `src/freehand/runtime/imagefiles.py:18-18`
- `imagefiles.DIRECTORY` — `src/freehand/runtime/imagefiles.py:19-19`
- `imagefiles.MAX_BYTES` — `src/freehand/runtime/imagefiles.py:20-20`
- `imagefiles.image_mime` — `src/freehand/runtime/imagefiles.py:23-33`
- `imagefiles._complete_png` — `src/freehand/runtime/imagefiles.py:36-54`
- `imagefiles._looks_complete` — `src/freehand/runtime/imagefiles.py:57-71`
- `imagefiles._read` — `src/freehand/runtime/imagefiles.py:74-83`
- `imagefiles._local_path` — `src/freehand/runtime/imagefiles.py:86-98`
- `imagefiles.local_data` — `src/freehand/runtime/imagefiles.py:101-111`
- `imagefiles._store` — `src/freehand/runtime/imagefiles.py:114-130`
- `imagefiles._url` — `src/freehand/runtime/imagefiles.py:133-148`
- `imagefiles._replace` — `src/freehand/runtime/imagefiles.py:151-198`
- `imagefiles._replace.part` — `src/freehand/runtime/imagefiles.py:153-188`
- `imagefiles._replace.message` — `src/freehand/runtime/imagefiles.py:190-193`
- `imagefiles.capture` — `src/freehand/runtime/imagefiles.py:201-218`
- `imagefiles.capture.freeze` — `src/freehand/runtime/imagefiles.py:202-214`
- `imagefiles.outgoing` — `src/freehand/runtime/imagefiles.py:221-240`
- `imagefiles.outgoing.expand` — `src/freehand/runtime/imagefiles.py:224-238`

## osutil.py（`src/freehand/runtime/osutil.py`，399 行）

- `osutil` — 模块（`src/freehand/runtime/osutil.py:1-399`）
- `osutil.WINDOWS` — `src/freehand/runtime/osutil.py:25-25`
- `osutil.BASH_ENV` — `src/freehand/runtime/osutil.py:26-26`
- `osutil.NO_BASH` — `src/freehand/runtime/osutil.py:27-27`
- `osutil._CREATE_NO_WINDOW` — `src/freehand/runtime/osutil.py:30-30`
- `osutil._CREATE_SUSPENDED` — `src/freehand/runtime/osutil.py:31-31`
- `osutil._CREATE_BREAKAWAY_FROM_JOB` — `src/freehand/runtime/osutil.py:32-32`
- `osutil._LOCKFILE_FAIL_IMMEDIATELY` — `src/freehand/runtime/osutil.py:33-33`
- `osutil._LOCKFILE_EXCLUSIVE_LOCK` — `src/freehand/runtime/osutil.py:34-34`
- `osutil._ERROR_LOCK_VIOLATION` — `src/freehand/runtime/osutil.py:35-35`
- `osutil._ERROR_IO_PENDING` — `src/freehand/runtime/osutil.py:36-36`
- `osutil._LOCK_OFFSET_HIGH` — `src/freehand/runtime/osutil.py:39-39`
- `osutil._k32` — `src/freehand/runtime/osutil.py:40-40`
- `osutil._ntdll` — `src/freehand/runtime/osutil.py:41-41`
- `osutil._kernel32` — `src/freehand/runtime/osutil.py:44-67`
- `osutil._is_wsl_launcher` — `src/freehand/runtime/osutil.py:71-74`
- `osutil.find_bash` — `src/freehand/runtime/osutil.py:77-101`
- `osutil.bash_env` — `src/freehand/runtime/osutil.py:104-109`
- `osutil.COMMAND_ENV` — `src/freehand/runtime/osutil.py:112-112`
- `osutil._EVAL` — `src/freehand/runtime/osutil.py:115-115`
- `osutil._EVAL_FILE` — `src/freehand/runtime/osutil.py:116-116`
- `osutil._ENV_VALUE_MAX` — `src/freehand/runtime/osutil.py:118-118`
- `osutil.bash_argv` — `src/freehand/runtime/osutil.py:121-131`
- `osutil._eval_argv` — `src/freehand/runtime/osutil.py:134-142`
- `osutil.popen` — `src/freehand/runtime/osutil.py:146-179`
- `osutil.wait` — `src/freehand/runtime/osutil.py:182-195`
- `osutil.kill_tree` — `src/freehand/runtime/osutil.py:198-222`
- `osutil.can_lock` — `src/freehand/runtime/osutil.py:226-227`
- `osutil._overlapped` — `src/freehand/runtime/osutil.py:230-238`
- `osutil.lock` — `src/freehand/runtime/osutil.py:241-265`
- `osutil.unlock` — `src/freehand/runtime/osutil.py:268-278`
- `osutil.session_lock_path` — `src/freehand/runtime/osutil.py:281-288`
- `osutil.is_link` — `src/freehand/runtime/osutil.py:292-299`
- `osutil.replace` — `src/freehand/runtime/osutil.py:302-315`
- `osutil._read` — `src/freehand/runtime/osutil.py:318-327`
- `osutil.read_bytes` — `src/freehand/runtime/osutil.py:330-331`
- `osutil.read_text` — `src/freehand/runtime/osutil.py:334-335`
- `osutil.split_command` — `src/freehand/runtime/osutil.py:338-349`
- `osutil.resolve_command` — `src/freehand/runtime/osutil.py:352-359`
- `osutil.popen_detached` — `src/freehand/runtime/osutil.py:362-375`
- `osutil.abort_socket` — `src/freehand/runtime/osutil.py:378-399`

## progress.py（`src/freehand/runtime/progress.py`，52 行）

- `progress` — 模块（`src/freehand/runtime/progress.py:1-52`）
- `progress.PROMPT` — `src/freehand/runtime/progress.py:7-7`
- `progress.REMINDER` — `src/freehand/runtime/progress.py:18-18`
- `progress.SILENT_RESPONSES` — `src/freehand/runtime/progress.py:22-22`
- `progress.SILENT_SECONDS` — `src/freehand/runtime/progress.py:23-23`
- `progress.MAX_REMINDERS` — `src/freehand/runtime/progress.py:24-24`
- `progress.Reminder` — `src/freehand/runtime/progress.py:27-27`
- `progress.Reminder.__init__` — `src/freehand/runtime/progress.py:30-34`
- `progress.Reminder.observe` — `src/freehand/runtime/progress.py:36-41`
- `progress.Reminder.note` — `src/freehand/runtime/progress.py:43-52`

## providers.py（`src/freehand/runtime/providers.py`，2137 行）

- `providers` — 模块（`src/freehand/runtime/providers.py:1-2137`）
- `providers.COPILOT` — `src/freehand/runtime/providers.py:50-50`
- `providers.context_exhausted` — `src/freehand/runtime/providers.py:54-58`
- `providers.StreamFailure` — `src/freehand/runtime/providers.py:61-61`
- `providers.StreamFailure.__init__` — `src/freehand/runtime/providers.py:64-75`
- `providers.StreamInterrupted` — `src/freehand/runtime/providers.py:78-78`
- `providers.StreamStalled` — `src/freehand/runtime/providers.py:82-82`
- `providers.iter_sse` — `src/freehand/runtime/providers.py:86-106`
- `providers._ResponseItems` — `src/freehand/runtime/providers.py:109-109`
- `providers._ResponseItems.__init__` — `src/freehand/runtime/providers.py:112-113`
- `providers._ResponseItems.add` — `src/freehand/runtime/providers.py:115-119`
- `providers._ResponseItems.finish` — `src/freehand/runtime/providers.py:121-125`
- `providers.read_stream` — `src/freehand/runtime/providers.py:128-152`
- `providers.check_json_reply` — `src/freehand/runtime/providers.py:155-167`
- `providers._REDIRECT_ERROR` — `src/freehand/runtime/providers.py:170-170`
- `providers.HTTPStatusError` — `src/freehand/runtime/providers.py:173-173`
- `providers.HTTPStatusError.__init__` — `src/freehand/runtime/providers.py:176-178`
- `providers._retry_after` — `src/freehand/runtime/providers.py:181-194`
- `providers.response_timeout` — `src/freehand/runtime/providers.py:197-199`
- `providers.KEEPALIVE_GRACE` — `src/freehand/runtime/providers.py:205-205`
- `providers.stall_timeout` — `src/freehand/runtime/providers.py:208-210`
- `providers.image_mime` — `src/freehand/runtime/providers.py:213-213`
- `providers._data_url` — `src/freehand/runtime/providers.py:216-221`
- `providers._text` — `src/freehand/runtime/providers.py:224-227`
- `providers.IMAGE_REMOVED` — `src/freehand/runtime/providers.py:230-230`
- `providers.Responses` — `src/freehand/runtime/providers.py:234-234`
- `providers.Responses.name` — `src/freehand/runtime/providers.py:237-237`
- `providers.Responses.PERSISTENT_MODELS` — `src/freehand/runtime/providers.py:238-238`
- `providers.Responses.TIMING` — `src/freehand/runtime/providers.py:239-239`
- `providers.Responses.api_base` — `src/freehand/runtime/providers.py:240-240`
- `providers.Responses.api_key_env` — `src/freehand/runtime/providers.py:241-241`
- `providers.Responses.image_part` — `src/freehand/runtime/providers.py:242-242`
- `providers.Responses.user` — `src/freehand/runtime/providers.py:244-245`
- `providers.Responses.note` — `src/freehand/runtime/providers.py:247-248`
- `providers.Responses.add_note` — `src/freehand/runtime/providers.py:250-251`
- `providers.Responses.pair_calls` — `src/freehand/runtime/providers.py:253-269`
- `providers.Responses.tool_result` — `src/freehand/runtime/providers.py:271-272`
- `providers.Responses.digest` — `src/freehand/runtime/providers.py:274-297`
- `providers.Responses.open_calls` — `src/freehand/runtime/providers.py:299-301`
- `providers.Responses.strip_images` — `src/freehand/runtime/providers.py:303-317`
- `providers.Responses.strip_reasoning` — `src/freehand/runtime/providers.py:319-323`
- `providers.Responses.prune_transformations` — `src/freehand/runtime/providers.py:326-343`
- `providers.Responses.UNSENT_ID` — `src/freehand/runtime/providers.py:348-348`
- `providers.Responses.sendable` — `src/freehand/runtime/providers.py:351-355`
- `providers.Responses.body` — `src/freehand/runtime/providers.py:357-392`
- `providers.Responses.send` — `src/freehand/runtime/providers.py:394-424`
- `providers.Responses.steerable` — `src/freehand/runtime/providers.py:427-440`
- `providers.Responses.send_ws` — `src/freehand/runtime/providers.py:442-554`
- `providers._wsclient` — `src/freehand/runtime/providers.py:557-562`
- `providers._abort_socket` — `src/freehand/runtime/providers.py:565-567`
- `providers._SocketTracker` — `src/freehand/runtime/providers.py:570-570`
- `providers._SocketTracker.__init__` — `src/freehand/runtime/providers.py:573-577`
- `providers._SocketTracker.track` — `src/freehand/runtime/providers.py:579-587`
- `providers._SocketTracker.abort` — `src/freehand/runtime/providers.py:589-594`
- `providers._SocketTracker.__enter__` — `src/freehand/runtime/providers.py:596-600`
- `providers._SocketTracker.__exit__` — `src/freehand/runtime/providers.py:602-605`
- `providers._KEEPALIVE_DATA` — `src/freehand/runtime/providers.py:608-608`
- `providers._StallWatch` — `src/freehand/runtime/providers.py:611-611`
- `providers._StallWatch.__init__` — `src/freehand/runtime/providers.py:620-625`
- `providers._StallWatch.data` — `src/freehand/runtime/providers.py:627-628`
- `providers._StallWatch.lines` — `src/freehand/runtime/providers.py:630-636`
- `providers._StallWatch.ended` — `src/freehand/runtime/providers.py:638-641`
- `providers._StallWatch.error` — `src/freehand/runtime/providers.py:643-644`
- `providers._StallWatch._run` — `src/freehand/runtime/providers.py:646-658`
- `providers._StallWatch.start` — `src/freehand/runtime/providers.py:660-663`
- `providers._StallWatch.stop` — `src/freehand/runtime/providers.py:665-667`
- `providers._StallWatch.__enter__` — `src/freehand/runtime/providers.py:669-670`
- `providers._StallWatch.__exit__` — `src/freehand/runtime/providers.py:672-676`
- `providers._abortable_opener` — `src/freehand/runtime/providers.py:679-680`
- `providers._TrackedNetStream` — `src/freehand/runtime/providers.py:683-683`
- `providers._TrackedNetStream.__init__` — `src/freehand/runtime/providers.py:686-692`
- `providers._TrackedNetStream.start_tls` — `src/freehand/runtime/providers.py:694-695`
- `providers._TrackedNetStream.__getattr__` — `src/freehand/runtime/providers.py:697-698`
- `providers._hook_httpx_sockets` — `src/freehand/runtime/providers.py:701-720`
- `providers._post` — `src/freehand/runtime/providers.py:723-750`
- `providers._INTERLEAVED_HOSTS` — `src/freehand/runtime/providers.py:754-754`
- `providers._INTERLEAVED_RE` — `src/freehand/runtime/providers.py:756-756`
- `providers._MISTRAL_MODELS` — `src/freehand/runtime/providers.py:759-759`
- `providers._chat_target` — `src/freehand/runtime/providers.py:762-766`
- `providers._chat_sends_reasoning` — `src/freehand/runtime/providers.py:769-783`
- `providers._domain_matches` — `src/freehand/runtime/providers.py:786-787`
- `providers._chat_effort` — `src/freehand/runtime/providers.py:790-856`
- `providers._mistral_id` — `src/freehand/runtime/providers.py:859-870`
- `providers._merge_stream_list` — `src/freehand/runtime/providers.py:873-889`
- `providers._chat_used_call_ids` — `src/freehand/runtime/providers.py:892-900`
- `providers._fill_chat_call_ids` — `src/freehand/runtime/providers.py:903-916`
- `providers._ChatCallAssembler` — `src/freehand/runtime/providers.py:919-919`
- `providers._ChatCallAssembler.__init__` — `src/freehand/runtime/providers.py:922-927`
- `providers._ChatCallAssembler._parse_index` — `src/freehand/runtime/providers.py:930-936`
- `providers._ChatCallAssembler._complete_json` — `src/freehand/runtime/providers.py:939-946`
- `providers._ChatCallAssembler._new_slot` — `src/freehand/runtime/providers.py:948-956`
- `providers._ChatCallAssembler._pick_slot` — `src/freehand/runtime/providers.py:958-996`
- `providers._ChatCallAssembler.add` — `src/freehand/runtime/providers.py:998-1019`
- `providers._ChatCallAssembler.finish` — `src/freehand/runtime/providers.py:1021-1023`
- `providers._chat_mark_anthropic_cache` — `src/freehand/runtime/providers.py:1026-1038`
- `providers.Chat` — `src/freehand/runtime/providers.py:1041-1041`
- `providers.Chat.name` — `src/freehand/runtime/providers.py:1045-1045`
- `providers.Chat.api_base` — `src/freehand/runtime/providers.py:1046-1046`
- `providers.Chat.api_key_env` — `src/freehand/runtime/providers.py:1047-1047`
- `providers.Chat.image_part` — `src/freehand/runtime/providers.py:1048-1048`
- `providers.Chat.user` — `src/freehand/runtime/providers.py:1050-1059`
- `providers.Chat.note` — `src/freehand/runtime/providers.py:1061-1062`
- `providers.Chat.add_note` — `src/freehand/runtime/providers.py:1064-1065`
- `providers.Chat.tool_result` — `src/freehand/runtime/providers.py:1067-1068`
- `providers.Chat.pair_calls` — `src/freehand/runtime/providers.py:1070-1081`
- `providers.Chat.digest` — `src/freehand/runtime/providers.py:1083-1090`
- `providers.Chat.open_calls` — `src/freehand/runtime/providers.py:1092-1095`
- `providers.Chat.strip_images` — `src/freehand/runtime/providers.py:1097-1109`
- `providers.Chat.strip_reasoning` — `src/freehand/runtime/providers.py:1111-1118`
- `providers.Chat.tools` — `src/freehand/runtime/providers.py:1120-1122`
- `providers.Chat.normalize_parts` — `src/freehand/runtime/providers.py:1125-1164`
- `providers.Chat.normalize_parts.part` — `src/freehand/runtime/providers.py:1128-1161`
- `providers.Chat.body` — `src/freehand/runtime/providers.py:1166-1208`
- `providers.Chat.send` — `src/freehand/runtime/providers.py:1210-1237`
- `providers.Chat.from_json` — `src/freehand/runtime/providers.py:1239-1253`
- `providers.Chat.usage` — `src/freehand/runtime/providers.py:1256-1276`
- `providers.Chat.read_stream` — `src/freehand/runtime/providers.py:1278-1336`
- `providers.MAX_TOKENS` — `src/freehand/runtime/providers.py:1343-1343`
- `providers.CACHE_BREAKPOINTS` — `src/freehand/runtime/providers.py:1344-1344`
- `providers.SYSTEM_MESSAGES` — `src/freehand/runtime/providers.py:1346-1346`
- `providers.claude_name` — `src/freehand/runtime/providers.py:1350-1354`
- `providers.deployment` — `src/freehand/runtime/providers.py:1357-1366`
- `providers.takes_system` — `src/freehand/runtime/providers.py:1369-1373`
- `providers.NO_ADAPTIVE_THINKING` — `src/freehand/runtime/providers.py:1376-1376`
- `providers.VERTEX` — `src/freehand/runtime/providers.py:1380-1380`
- `providers.anthropic_client` — `src/freehand/runtime/providers.py:1383-1406`
- `providers.Anthropic` — `src/freehand/runtime/providers.py:1409-1409`
- `providers.Anthropic.name` — `src/freehand/runtime/providers.py:1413-1413`
- `providers.Anthropic.api_base` — `src/freehand/runtime/providers.py:1414-1414`
- `providers.Anthropic.api_key_env` — `src/freehand/runtime/providers.py:1415-1415`
- `providers.Anthropic.image_part` — `src/freehand/runtime/providers.py:1416-1416`
- `providers.Anthropic.user` — `src/freehand/runtime/providers.py:1418-1426`
- `providers.Anthropic.note` — `src/freehand/runtime/providers.py:1428-1430`
- `providers.Anthropic.add_note` — `src/freehand/runtime/providers.py:1432-1443`
- `providers.Anthropic.pair_calls` — `src/freehand/runtime/providers.py:1445-1463`
- `providers.Anthropic.cache_points` — `src/freehand/runtime/providers.py:1466-1493`
- `providers.Anthropic.cache_points.cacheable` — `src/freehand/runtime/providers.py:1475-1481`
- `providers.Anthropic.tool_result` — `src/freehand/runtime/providers.py:1495-1496`
- `providers.Anthropic.clean_block` — `src/freehand/runtime/providers.py:1499-1500`
- `providers.Anthropic.digest` — `src/freehand/runtime/providers.py:1502-1513`
- `providers.Anthropic.open_calls` — `src/freehand/runtime/providers.py:1515-1519`
- `providers.Anthropic.strip_images` — `src/freehand/runtime/providers.py:1521-1540`
- `providers.Anthropic.strip_images.clean` — `src/freehand/runtime/providers.py:1524-1535`
- `providers.Anthropic.strip_reasoning` — `src/freehand/runtime/providers.py:1542-1549`
- `providers.Anthropic.sendable` — `src/freehand/runtime/providers.py:1552-1578`
- `providers.Anthropic.sendable.ok` — `src/freehand/runtime/providers.py:1556-1566`
- `providers.Anthropic.joined_results` — `src/freehand/runtime/providers.py:1581-1595`
- `providers.Anthropic.joined_results.results` — `src/freehand/runtime/providers.py:1585-1588`
- `providers.Anthropic.tools` — `src/freehand/runtime/providers.py:1597-1600`
- `providers.Anthropic.valid_image_source` — `src/freehand/runtime/providers.py:1603-1611`
- `providers.Anthropic.materialize_images` — `src/freehand/runtime/providers.py:1613-1645`
- `providers.Anthropic.materialize_images.image` — `src/freehand/runtime/providers.py:1615-1632`
- `providers.Anthropic.materialize_images.content` — `src/freehand/runtime/providers.py:1634-1643`
- `providers.Anthropic.params` — `src/freehand/runtime/providers.py:1647-1676`
- `providers.Anthropic.send` — `src/freehand/runtime/providers.py:1678-1760`
- `providers.Anthropic.usage` — `src/freehand/runtime/providers.py:1763-1768`
- `providers.Anthropic.keepalive` — `src/freehand/runtime/providers.py:1770-1777`
- `providers.Anthropic.relay` — `src/freehand/runtime/providers.py:1780-1802`
- `providers.Copilot` — `src/freehand/runtime/providers.py:1805-1805`
- `providers.Copilot.name` — `src/freehand/runtime/providers.py:1808-1808`
- `providers.Copilot.api_base` — `src/freehand/runtime/providers.py:1809-1809`
- `providers.Copilot.api_key_env` — `src/freehand/runtime/providers.py:1810-1810`
- `providers.Copilot.__init__` — `src/freehand/runtime/providers.py:1812-1815`
- `providers.Copilot.apply_window` — `src/freehand/runtime/providers.py:1817-1833`
- `providers.Copilot.close` — `src/freehand/runtime/providers.py:1835-1837`
- `providers.Copilot.send` — `src/freehand/runtime/providers.py:1839-1874`
- `providers.Copilot.send.notify` — `src/freehand/runtime/providers.py:1858-1861`
- `providers.PROVIDERS` — `src/freehand/runtime/providers.py:1877-1877`
- `providers.FORMAT_NAMES` — `src/freehand/runtime/providers.py:1881-1881`
- `providers._OTHER_URL_IMAGE` — `src/freehand/runtime/providers.py:1882-1882`
- `providers._ANTHROPIC_TOOL_ID` — `src/freehand/runtime/providers.py:1883-1883`
- `providers._anthropic_id` — `src/freehand/runtime/providers.py:1886-1897`
- `providers._plain` — `src/freehand/runtime/providers.py:1900-1904`
- `providers._anthropic_parts` — `src/freehand/runtime/providers.py:1907-1926`
- `providers.to_anthropic` — `src/freehand/runtime/providers.py:1929-1962`
- `providers.to_anthropic.push` — `src/freehand/runtime/providers.py:1935-1941`
- `providers._responses_parts` — `src/freehand/runtime/providers.py:1965-1985`
- `providers.to_responses` — `src/freehand/runtime/providers.py:1988-2026`
- `providers.responses_to_chat` — `src/freehand/runtime/providers.py:2029-2060`
- `providers.chat_to_responses` — `src/freehand/runtime/providers.py:2063-2085`
- `providers.convert` — `src/freehand/runtime/providers.py:2088-2096`
- `providers.get` — `src/freehand/runtime/providers.py:2098-2102`
- `providers.key_env` — `src/freehand/runtime/providers.py:2105-2113`
- `providers.api_key` — `src/freehand/runtime/providers.py:2116-2127`
- `providers.request_key` — `src/freehand/runtime/providers.py:2130-2136`

## pylaunch.py（`src/freehand/runtime/pylaunch.py`，39 行）

- `pylaunch` — 模块（`src/freehand/runtime/pylaunch.py:1-39`）
- `pylaunch.BOOT` — `src/freehand/runtime/pylaunch.py:16-16`
- `pylaunch.module_command` — `src/freehand/runtime/pylaunch.py:24-26`
- `pylaunch.child_env` — `src/freehand/runtime/pylaunch.py:29-39`

## shellenv.py（`src/freehand/runtime/shellenv.py`，51 行）

- `shellenv` — 模块（`src/freehand/runtime/shellenv.py:1-51`）
- `shellenv.CORE_ENV` — `src/freehand/runtime/shellenv.py:12-12`
- `shellenv.WINDOWS_CORE_ENV` — `src/freehand/runtime/shellenv.py:16-16`
- `shellenv.DEFAULT_ENV_EXCLUDES` — `src/freehand/runtime/shellenv.py:19-19`
- `shellenv.WINDOWS` — `src/freehand/runtime/shellenv.py:20-20`
- `shellenv.filter_env` — `src/freehand/runtime/shellenv.py:23-51`

## tcp.py（`src/freehand/runtime/tcp.py`，92 行）

- `tcp` — 模块（`src/freehand/runtime/tcp.py:1-92`）
- `tcp._PENDING` — `src/freehand/runtime/tcp.py:13-13`
- `tcp._interleave` — `src/freehand/runtime/tcp.py:18-30`
- `tcp.connect_tcp` — `src/freehand/runtime/tcp.py:33-92`

## wsclient.py（`src/freehand/runtime/wsclient.py`，227 行）

- `wsclient` — 模块（`src/freehand/runtime/wsclient.py:1-227`）
- `wsclient.GUID` — `src/freehand/runtime/wsclient.py:23-23`
- `wsclient.HandshakeError` — `src/freehand/runtime/wsclient.py:26-26`
- `wsclient.HandshakeError.__init__` — `src/freehand/runtime/wsclient.py:29-31`
- `wsclient.Closed` — `src/freehand/runtime/wsclient.py:34-34`
- `wsclient._proxy_for` — `src/freehand/runtime/wsclient.py:38-45`
- `wsclient._tls_context` — `src/freehand/runtime/wsclient.py:48-55`
- `wsclient._connect` — `src/freehand/runtime/wsclient.py:58-99`
- `wsclient.WebSocket` — `src/freehand/runtime/wsclient.py:102-102`
- `wsclient.WebSocket.__init__` — `src/freehand/runtime/wsclient.py:103-152`
- `wsclient.WebSocket.send_json` — `src/freehand/runtime/wsclient.py:154-155`
- `wsclient.WebSocket._send` — `src/freehand/runtime/wsclient.py:157-169`
- `wsclient.WebSocket._read` — `src/freehand/runtime/wsclient.py:171-178`
- `wsclient.WebSocket.recv_json` — `src/freehand/runtime/wsclient.py:180-206`
- `wsclient.WebSocket.close` — `src/freehand/runtime/wsclient.py:208-220`
- `wsclient._mask` — `src/freehand/runtime/wsclient.py:223-227`

## safepath.py（`src/freehand/safepath.py`，95 行）

- `safepath` — 模块（`src/freehand/safepath.py:1-95`）
- `safepath.OutsideRoot` — `src/freehand/safepath.py:11-11`
- `safepath._is_link` — `src/freehand/safepath.py:15-16`
- `safepath.check_within` — `src/freehand/safepath.py:19-45`
- `safepath.make_parents` — `src/freehand/safepath.py:48-60`
- `safepath.write_bytes` — `src/freehand/safepath.py:63-76`
- `safepath.remove` — `src/freehand/safepath.py:79-95`

## server.py（`src/freehand/server.py`，1607 行）

- `server` — 模块（`src/freehand/server.py:1-1607`）
- `server.WEB` — `src/freehand/server.py:48-48`
- `server.TYPES` — `src/freehand/server.py:49-49`
- `server.STATIC` — `src/freehand/server.py:53-53`
- `server.LANGUAGE_PACKS` — `src/freehand/server.py:56-56`
- `server.themed` — `src/freehand/server.py:59-68`
- `server.PING_S` — `src/freehand/server.py:71-71`
- `server.TICKET_TTL_S` — `src/freehand/server.py:72-72`
- `server.TICKET_ROUTES` — `src/freehand/server.py:73-73`
- `server.BODY_MAX` — `src/freehand/server.py:74-74`
- `server.IMAGE_MAX` — `src/freehand/server.py:75-75`
- `server.FILES_MAX` — `src/freehand/server.py:76-76`
- `server.MAX_LISTED` — `src/freehand/server.py:78-78`
- `server.PICTURE` — `src/freehand/server.py:79-79`
- `server.PAGE_COMMANDS` — `src/freehand/server.py:81-81`
- `server.SETTINGS` — `src/freehand/server.py:83-83`
- `server.KEYS` — `src/freehand/server.py:86-86`
- `server.sidebar_limits` — `src/freehand/server.py:90-95`
- `server.ApiError` — `src/freehand/server.py:98-98`
- `server.ApiError.__init__` — `src/freehand/server.py:99-101`
- `server.PREVIEW_FILES` — `src/freehand/server.py:105-105`
- `server.OPEN_FILES` — `src/freehand/server.py:106-106`
- `server.EDITOR_FILES` — `src/freehand/server.py:108-108`
- `server.DOWNLOAD_MAX` — `src/freehand/server.py:112-112`
- `server.TEXT_PREVIEW_MAX` — `src/freehand/server.py:113-113`
- `server.file_location` — `src/freehand/server.py:116-118`
- `server.linked_file` — `src/freehand/server.py:121-166`
- `server.linked_file_info` — `src/freehand/server.py:169-175`
- `server.file_preview` — `src/freehand/server.py:178-223`
- `server.linked_file_action` — `src/freehand/server.py:226-238`
- `server.run_file_command` — `src/freehand/server.py:241-275`
- `server.project_names` — `src/freehand/server.py:278-292`
- `server.project_matches` — `src/freehand/server.py:295-296`
- `server.open_settings_file` — `src/freehand/server.py:299-311`
- `server._interactive` — `src/freehand/server.py:314-315`
- `server.Hub` — `src/freehand/server.py:318-318`
- `server.Hub.__init__` — `src/freehand/server.py:321-336`
- `server.Hub.issue_ticket` — `src/freehand/server.py:338-349`
- `server.Hub.ticket_allows` — `src/freehand/server.py:351-363`
- `server.Hub.busy` — `src/freehand/server.py:365-367`
- `server.Hub.idle_for` — `src/freehand/server.py:369-376`
- `server.Hub.folder` — `src/freehand/server.py:378-384`
- `server.Hub.location` — `src/freehand/server.py:386-390`
- `server.Hub.file_search_location` — `src/freehand/server.py:392-400`
- `server.Hub.controller` — `src/freehand/server.py:402-409`
- `server.Hub.listed_sessions` — `src/freehand/server.py:411-422`
- `server.Hub.projects` — `src/freehand/server.py:424-461`
- `server.Hub.row` — `src/freehand/server.py:463-473`
- `server.Hub.flag` — `src/freehand/server.py:475-488`
- `server.Hub.search` — `src/freehand/server.py:490-514`
- `server.Hub.list_project` — `src/freehand/server.py:516-528`
- `server.Hub.rename_project` — `src/freehand/server.py:530-543`
- `server.Hub.search_results` — `src/freehand/server.py:545-553`
- `server.Hub.sidebar` — `src/freehand/server.py:555-575`
- `server.Hub.overview` — `src/freehand/server.py:577-624`
- `server.Hub.ready` — `src/freehand/server.py:626-634`
- `server.Hub.credentials` — `src/freehand/server.py:636-662`
- `server.Hub.current_service` — `src/freehand/server.py:665-679`
- `server.Hub.refresh_conversation_settings` — `src/freehand/server.py:681-685`
- `server.Hub.settings` — `src/freehand/server.py:687-705`
- `server.Hub.save_key` — `src/freehand/server.py:707-719`
- `server.Hub.use_service` — `src/freehand/server.py:721-731`
- `server.Hub.preset` — `src/freehand/server.py:734-744`
- `server.Hub.sign_out` — `src/freehand/server.py:746-759`
- `server.Hub.sign_in_copilot` — `src/freehand/server.py:761-796`
- `server.Hub.sign_in_copilot.notify` — `src/freehand/server.py:773-776`
- `server.Hub.sign_in_copilot.run` — `src/freehand/server.py:778-789`
- `server.Hub.sign_in` — `src/freehand/server.py:798-825`
- `server.Hub.sign_in.opened` — `src/freehand/server.py:811-813`
- `server.Hub.sign_in.run` — `src/freehand/server.py:815-821`
- `server.Hub.remove` — `src/freehand/server.py:827-847`
- `server.Hub._files_in` — `src/freehand/server.py:850-865`
- `server.Hub.files` — `src/freehand/server.py:867-887`
- `server.Hub.files.rank` — `src/freehand/server.py:883-885`
- `server.Hub.commands` — `src/freehand/server.py:889-895`
- `server.Hub.expand` — `src/freehand/server.py:897-903`
- `server.Hub.pictures` — `src/freehand/server.py:905-913`
- `server.Hub.create` — `src/freehand/server.py:915-958`
- `server.unexpected` — `src/freehand/server.py:961-966`
- `server.Handler` — `src/freehand/server.py:969-969`
- `server.Handler.server_version` — `src/freehand/server.py:970-970`
- `server.Handler.protocol_version` — `src/freehand/server.py:971-971`
- `server.Handler.hub` — `src/freehand/server.py:972-972`
- `server.Handler.log_message` — `src/freehand/server.py:974-975`
- `server.Handler.own_origin` — `src/freehand/server.py:978-980`
- `server.Handler.own_host` — `src/freehand/server.py:982-984`
- `server.Handler.allowed` — `src/freehand/server.py:986-1002`
- `server.Handler.reply` — `src/freehand/server.py:1005-1017`
- `server.Handler.json` — `src/freehand/server.py:1019-1020`
- `server.Handler.body` — `src/freehand/server.py:1022-1038`
- `server.Handler.do_GET` — `src/freehand/server.py:1041-1092`
- `server.Handler.get` — `src/freehand/server.py:1094-1282`
- `server.Handler.events` — `src/freehand/server.py:1284-1334`
- `server.Handler._discard_refused_body` — `src/freehand/server.py:1336-1352`
- `server.Handler.do_POST` — `src/freehand/server.py:1354-1372`
- `server.Handler.post` — `src/freehand/server.py:1374-1580`
- `server.make_server` — `src/freehand/server.py:1583-1603`
- `server.make_server.close_workbench` — `src/freehand/server.py:1592-1600`
- `server.address` — `src/freehand/server.py:1606-1607`

## session.py（`src/freehand/session.py`，1503 行）

- `session` — 模块（`src/freehand/session.py:1-1503`）
- `session.PROMPT` — `src/freehand/session.py:25-25`
- `session.DEFAULT_MODEL` — `src/freehand/session.py:26-26`
- `session.DEFAULT_MODELS` — `src/freehand/session.py:27-27`
- `session.DEFAULT_CATALOG_URL` — `src/freehand/session.py:29-29`
- `session.TRASHED_AT` — `src/freehand/session.py:30-30`
- `session.DISPLAY_NOTE` — `src/freehand/session.py:33-33`
- `session.INTERACTIVE_NOTE` — `src/freehand/session.py:41-41`
- `session.USER_SETTINGS` — `src/freehand/session.py:43-43`
- `session.RETRY_BUDGET_S` — `src/freehand/session.py:49-49`
- `session.PROVIDER_SETTINGS` — `src/freehand/session.py:50-50`
- `session.INSTRUCTION_FALLBACKS` — `src/freehand/session.py:52-52`
- `session.SERVICES` — `src/freehand/session.py:55-55`
- `session.PLACES` — `src/freehand/session.py:117-117`
- `session.CONTEXT_WINDOWS` — `src/freehand/session.py:121-121`
- `session.MODELS_TTL_S` — `src/freehand/session.py:144-144`
- `session.sessions_dir` — `src/freehand/session.py:147-148`
- `session.SettingsError` — `src/freehand/session.py:151-151`
- `session.settings_path` — `src/freehand/session.py:155-156`
- `session.read_settings` — `src/freehand/session.py:159-182`
- `session.load_settings` — `src/freehand/session.py:185-191`
- `session.CONVERSATION_DEFAULTS` — `src/freehand/session.py:194-194`
- `session.apply_conversation_settings` — `src/freehand/session.py:197-211`
- `session.gateway` — `src/freehand/session.py:214-219`
- `session.gateway_route` — `src/freehand/session.py:222-234`
- `session._settings_lock` — `src/freehand/session.py:238-247`
- `session._atomic_write_json` — `src/freehand/session.py:250-254`
- `session.write_settings` — `src/freehand/session.py:257-259`
- `session.CONNECTION_SETTINGS` — `src/freehand/session.py:262-262`
- `session.sync_connection` — `src/freehand/session.py:265-270`
- `session.synced_efforts` — `src/freehand/session.py:273-275`
- `session.model_efforts` — `src/freehand/session.py:278-289`
- `session.fit_effort` — `src/freehand/session.py:292-302`
- `session.model_changes` — `src/freehand/session.py:305-330`
- `session.apply_run_overrides` — `src/freehand/session.py:333-344`
- `session.save_setting` — `src/freehand/session.py:347-353`
- `session.additional_directories` — `src/freehand/session.py:356-362`
- `session.local_path` — `src/freehand/session.py:365-371`
- `session.set_additional_directory` — `src/freehand/session.py:374-414`
- `session.file_search_roots` — `src/freehand/session.py:417-426`
- `session.save_session_setting` — `src/freehand/session.py:429-443`
- `session.service_places` — `src/freehand/session.py:446-458`
- `session.place_problem` — `src/freehand/session.py:461-466`
- `session.service_settings` — `src/freehand/session.py:469-484`
- `session.service_of` — `src/freehand/session.py:487-497`
- `session.set_default_provider` — `src/freehand/session.py:500-508`
- `session.credentials_problem` — `src/freehand/session.py:511-544`
- `session._read_models` — `src/freehand/session.py:547-552`
- `session._models_lock` — `src/freehand/session.py:555-555`
- `session._models_at` — `src/freehand/session.py:559-563`
- `session.models_cache` — `src/freehand/session.py:566-573`
- `session.refresh_models` — `src/freehand/session.py:576-607`
- `session._catalog_price` — `src/freehand/session.py:610-625`
- `session.catalog_prices` — `src/freehand/session.py:628-646`
- `session.sync_catalog` — `src/freehand/session.py:649-684`
- `session.CATALOG_TTL_S` — `src/freehand/session.py:687-687`
- `session.CATALOG_RETRY_S` — `src/freehand/session.py:688-688`
- `session.CATALOG_AUTO` — `src/freehand/session.py:689-689`
- `session._catalog_lock` — `src/freehand/session.py:690-690`
- `session._catalog_job` — `src/freehand/session.py:691-691`
- `session.catalog_due` — `src/freehand/session.py:694-704`
- `session.catalog_due.since` — `src/freehand/session.py:701-702`
- `session.sync_catalog_later` — `src/freehand/session.py:707-731`
- `session.models_stale` — `src/freehand/session.py:734-735`
- `session.context_window` — `src/freehand/session.py:738-744`
- `session.model_metadata` — `src/freehand/session.py:747-754`
- `session.new_config` — `src/freehand/session.py:757-800`
- `session.create` — `src/freehand/session.py:803-835`
- `session.project_path` — `src/freehand/session.py:838-840`
- `session._header` — `src/freehand/session.py:843-848`
- `session.info` — `src/freehand/session.py:851-853`
- `session._details` — `src/freehand/session.py:856-876`
- `session._transcript_items` — `src/freehand/session.py:879-888`
- `session.first_user_text` — `src/freehand/session.py:891-905`
- `session.clip_title` — `src/freehand/session.py:908-916`
- `session.all_sessions` — `src/freehand/session.py:919-927`
- `session._stamp` — `src/freehand/session.py:930-936`
- `session._SidebarEntry` — `src/freehand/session.py:939-939`
- `session._SidebarEntry.__init__` — `src/freehand/session.py:940-944`
- `session._SidebarEntry.read` — `src/freehand/session.py:946-955`
- `session.SidebarIndex` — `src/freehand/session.py:958-958`
- `session.SidebarIndex.__init__` — `src/freehand/session.py:961-963`
- `session.SidebarIndex.read` — `src/freehand/session.py:965-992`
- `session.matching_sessions` — `src/freehand/session.py:995-997`
- `session.find` — `src/freehand/session.py:1000-1002`
- `session.copy_journal` — `src/freehand/session.py:1005-1019`
- `session.fork` — `src/freehand/session.py:1022-1070`
- `session._file_lock` — `src/freehand/session.py:1074-1097`
- `session.checkpointing` — `src/freehand/session.py:1100-1102`
- `session.locked` — `src/freehand/session.py:1106-1109`
- `session.session_lock_path` — `src/freehand/session.py:1112-1114`
- `session.trash` — `src/freehand/session.py:1117-1121`
- `session._move_to_trash` — `src/freehand/session.py:1124-1133`
- `session.set_title` — `src/freehand/session.py:1136-1140`
- `session.TITLE_PROMPT` — `src/freehand/session.py:1143-1143`
- `session.auto_titles` — `src/freehand/session.py:1148-1149`
- `session.auto_title` — `src/freehand/session.py:1152-1188`
- `session.clean_title` — `src/freehand/session.py:1191-1196`
- `session.export_markdown` — `src/freehand/session.py:1199-1271`
- `session.for_cwd` — `src/freehand/session.py:1274-1281`
- `session.GIT` — `src/freehand/session.py:1287-1287`
- `session.git_root` — `src/freehand/session.py:1290-1297`
- `session.project_key` — `src/freehand/session.py:1300-1302`
- `session.trust` — `src/freehand/session.py:1305-1311`
- `session.set_trust` — `src/freehand/session.py:1314-1320`
- `session.project_files` — `src/freehand/session.py:1323-1346`
- `session.environment` — `src/freehand/session.py:1349-1358`
- `session.user_file` — `src/freehand/session.py:1361-1364`
- `session.front_matter` — `src/freehand/session.py:1367-1370`
- `session._parse_header` — `src/freehand/session.py:1373-1395`
- `session.skill_dirs` — `src/freehand/session.py:1398-1414`
- `session._skill_lines` — `src/freehand/session.py:1417-1429`
- `session.skills` — `src/freehand/session.py:1432-1456`
- `session._model_invocation` — `src/freehand/session.py:1459-1462`
- `session.context_block` — `src/freehand/session.py:1465-1488`
- `session.own_command` — `src/freehand/session.py:1491-1503`

## session_search.py（`src/freehand/session_search.py`，151 行）

- `session_search` — 模块（`src/freehand/session_search.py:1-151`）
- `session_search.Session` — `src/freehand/session_search.py:16-16`
- `session_search.Snapshot` — `src/freehand/session_search.py:17-17`
- `session_search._stamp` — `src/freehand/session_search.py:20-25`
- `session_search._messages` — `src/freehand/session_search.py:28-52`
- `session_search._refresh` — `src/freehand/session_search.py:55-89`
- `session_search._lines` — `src/freehand/session_search.py:92-111`
- `session_search.Index` — `src/freehand/session_search.py:114-114`
- `session_search.Index.__init__` — `src/freehand/session_search.py:115-119`
- `session_search.Index._query` — `src/freehand/session_search.py:121-127`
- `session_search.Index.lookup` — `src/freehand/session_search.py:129-146`
- `session_search.Index.warm` — `src/freehand/session_search.py:148-151`

## snapshot_gc.py（`src/freehand/snapshot_gc.py`，154 行）

- `snapshot_gc` — 模块（`src/freehand/snapshot_gc.py:1-154`）
- `snapshot_gc.DAY` — `src/freehand/snapshot_gc.py:15-15`
- `snapshot_gc.PIN` — `src/freehand/snapshot_gc.py:16-16`
- `snapshot_gc._live` — `src/freehand/snapshot_gc.py:19-50`
- `snapshot_gc._temporaries` — `src/freehand/snapshot_gc.py:53-67`
- `snapshot_gc.maintain` — `src/freehand/snapshot_gc.py:70-128`
- `snapshot_gc.schedule` — `src/freehand/snapshot_gc.py:131-154`
- `snapshot_gc.schedule.run` — `src/freehand/snapshot_gc.py:144-152`

## snapshots.py（`src/freehand/snapshots.py`，1083 行）

- `snapshots` — 模块（`src/freehand/snapshots.py:1-1083`）
- `snapshots.TIMEOUT_S` — `src/freehand/snapshots.py:34-34`
- `snapshots.TOOL_WAIT_BY_SYSTEM` — `src/freehand/snapshots.py:37-37`
- `snapshots.TOOL_WAIT_S` — `src/freehand/snapshots.py:38-38`
- `snapshots.SKIPPED` — `src/freehand/snapshots.py:39-39`
- `snapshots.MAX_FILE_BYTES` — `src/freehand/snapshots.py:40-40`
- `snapshots.MAX_TURN_BYTES` — `src/freehand/snapshots.py:41-41`
- `snapshots.MIN_FREE_BYTES` — `src/freehand/snapshots.py:42-42`
- `snapshots.MAX_CHECKPOINTS` — `src/freehand/snapshots.py:43-43`
- `snapshots.RETENTION_DAYS` — `src/freehand/snapshots.py:44-44`
- `snapshots.DOWNLOAD_SUFFIXES` — `src/freehand/snapshots.py:45-45`
- `snapshots.ALWAYS_LEFT_OUT` — `src/freehand/snapshots.py:46-46`
- `snapshots.GIT` — `src/freehand/snapshots.py:49-49`
- `snapshots.LEFT_OUT` — `src/freehand/snapshots.py:50-50`
- `snapshots.IDENTITY` — `src/freehand/snapshots.py:51-51`
- `snapshots.SnapshotError` — `src/freehand/snapshots.py:54-54`
- `snapshots.SnapshotLimit` — `src/freehand/snapshots.py:58-58`
- `snapshots.SnapshotTimeout` — `src/freehand/snapshots.py:62-62`
- `snapshots.SnapshotConflict` — `src/freehand/snapshots.py:66-66`
- `snapshots.SnapshotConflict.__init__` — `src/freehand/snapshots.py:69-73`
- `snapshots.SnapshotBlocked` — `src/freehand/snapshots.py:76-76`
- `snapshots.SnapshotBlocked.__init__` — `src/freehand/snapshots.py:80-86`
- `snapshots.store_for` — `src/freehand/snapshots.py:89-97`
- `snapshots.ignores_case` — `src/freehand/snapshots.py:100-120`
- `snapshots._at_root` — `src/freehand/snapshots.py:123-124`
- `snapshots.CheckpointGate` — `src/freehand/snapshots.py:127-127`
- `snapshots.CheckpointGate.__init__` — `src/freehand/snapshots.py:130-137`
- `snapshots.CheckpointGate.wait` — `src/freehand/snapshots.py:139-154`
- `snapshots.CheckpointGate.finish` — `src/freehand/snapshots.py:156-162`
- `snapshots.warm_async` — `src/freehand/snapshots.py:165-192`
- `snapshots.warm_async.run` — `src/freehand/snapshots.py:167-188`
- `snapshots._Store` — `src/freehand/snapshots.py:195-195`
- `snapshots._Store.__init__` — `src/freehand/snapshots.py:196-214`
- `snapshots._Store._clear_stale_index_lock` — `src/freehand/snapshots.py:216-220`
- `snapshots._Store._locked` — `src/freehand/snapshots.py:223-252`
- `snapshots._Store._command` — `src/freehand/snapshots.py:254-264`
- `snapshots._Store._batches` — `src/freehand/snapshots.py:266-270`
- `snapshots._Store._checkout_plan` — `src/freehand/snapshots.py:272-277`
- `snapshots._Store._check_expired` — `src/freehand/snapshots.py:279-282`
- `snapshots._Store._git` — `src/freehand/snapshots.py:284-305`
- `snapshots._Store._stage` — `src/freehand/snapshots.py:307-314`
- `snapshots._Store._stage_changes` — `src/freehand/snapshots.py:316-425`
- `snapshots._Store._copy_bounded` — `src/freehand/snapshots.py:427-445`
- `snapshots._Store._upgrade_excludes` — `src/freehand/snapshots.py:447-458`
- `snapshots._Store._seed_from_project` — `src/freehand/snapshots.py:460-470`
- `snapshots._Store._borrow_objects` — `src/freehand/snapshots.py:472-486`
- `snapshots._Store._nested_head` — `src/freehand/snapshots.py:488-494`
- `snapshots._too_large` — `src/freehand/snapshots.py:497-502`
- `snapshots.retained` — `src/freehand/snapshots.py:505-512`
- `snapshots.Snapshots` — `src/freehand/snapshots.py:515-515`
- `snapshots.Snapshots.__init__` — `src/freehand/snapshots.py:516-522`
- `snapshots.Snapshots.entries` — `src/freehand/snapshots.py:524-528`
- `snapshots.Snapshots.has_checkpoint` — `src/freehand/snapshots.py:530-532`
- `snapshots.Snapshots._checkpoint_index` — `src/freehand/snapshots.py:536-540`
- `snapshots.Snapshots._save` — `src/freehand/snapshots.py:542-552`
- `snapshots.Snapshots._commit` — `src/freehand/snapshots.py:554-567`
- `snapshots.Snapshots._ignored` — `src/freehand/snapshots.py:569-574`
- `snapshots.Snapshots._left_out` — `src/freehand/snapshots.py:576-581`
- `snapshots.Snapshots._was_left_out` — `src/freehand/snapshots.py:583-587`
- `snapshots.Snapshots.checkpoint_async` — `src/freehand/snapshots.py:589-616`
- `snapshots.Snapshots.checkpoint_async.run` — `src/freehand/snapshots.py:597-609`
- `snapshots.Snapshots.checkpoint` — `src/freehand/snapshots.py:618-648`
- `snapshots.Snapshots.drop` — `src/freehand/snapshots.py:650-658`
- `snapshots.Snapshots.finish` — `src/freehand/snapshots.py:660-669`
- `snapshots.Snapshots.plan` — `src/freehand/snapshots.py:671-739`
- `snapshots.Snapshots._in_the_way` — `src/freehand/snapshots.py:742-767`
- `snapshots.Snapshots._tree` — `src/freehand/snapshots.py:769-778`
- `snapshots.Snapshots._blob` — `src/freehand/snapshots.py:780-786`
- `snapshots.Snapshots._text` — `src/freehand/snapshots.py:788-792`
- `snapshots.Snapshots._merge` — `src/freehand/snapshots.py:794-808`
- `snapshots.Snapshots.changes_since` — `src/freehand/snapshots.py:810-815`
- `snapshots.Snapshots._omitted_change` — `src/freehand/snapshots.py:817-819`
- `snapshots.Snapshots._capture_end` — `src/freehand/snapshots.py:821-836`
- `snapshots.Snapshots.diff` — `src/freehand/snapshots.py:838-870`
- `snapshots.Snapshots._pairs` — `src/freehand/snapshots.py:873-875`
- `snapshots.Snapshots.undo` — `src/freehand/snapshots.py:877-891`
- `snapshots.Snapshots.preview_restore_to` — `src/freehand/snapshots.py:893-919`
- `snapshots.Snapshots.restore_to` — `src/freehand/snapshots.py:921-934`
- `snapshots.Snapshots._apply` — `src/freehand/snapshots.py:936-963`
- `snapshots.Snapshots.restore_paths` — `src/freehand/snapshots.py:965-967`
- `snapshots.Snapshots.restore_selected` — `src/freehand/snapshots.py:969-978`
- `snapshots.Snapshots.restore` — `src/freehand/snapshots.py:980-983`
- `snapshots.Snapshots._check_restore` — `src/freehand/snapshots.py:985-1033`
- `snapshots.Snapshots._check_restore.check` — `src/freehand/snapshots.py:987-996`
- `snapshots.Snapshots._check_restore.unreadable` — `src/freehand/snapshots.py:998-999`
- `snapshots.Snapshots._remove` — `src/freehand/snapshots.py:1035-1041`
- `snapshots.Snapshots._clear_dir` — `src/freehand/snapshots.py:1043-1046`
- `snapshots.Snapshots._restore` — `src/freehand/snapshots.py:1048-1069`
- `snapshots._status` — `src/freehand/snapshots.py:1072-1074`
- `snapshots._counts` — `src/freehand/snapshots.py:1077-1083`

## stats.py（`src/freehand/stats.py`，151 行）

- `stats` — 模块（`src/freehand/stats.py:1-151`）
- `stats.Totals` — `src/freehand/stats.py:22-22`
- `stats.Totals.sessions` — `src/freehand/stats.py:23-23`
- `stats.Totals.calls` — `src/freehand/stats.py:24-24`
- `stats.Totals.input` — `src/freehand/stats.py:25-25`
- `stats.Totals.cached` — `src/freehand/stats.py:26-26`
- `stats.Totals.written` — `src/freehand/stats.py:27-27`
- `stats.Totals.output` — `src/freehand/stats.py:28-28`
- `stats.Totals.cost` — `src/freehand/stats.py:29-29`
- `stats.Totals.unpriced` — `src/freehand/stats.py:30-30`
- `stats.Totals.add` — `src/freehand/stats.py:32-45`
- `stats.estimate` — `src/freehand/stats.py:48-55`
- `stats._lines` — `src/freehand/stats.py:58-67`
- `stats.freehand` — `src/freehand/stats.py:70-82`
- `stats.codex` — `src/freehand/stats.py:85-101`
- `stats.claude_code` — `src/freehand/stats.py:104-123`
- `stats.collect` — `src/freehand/stats.py:126-132`
- `stats.report` — `src/freehand/stats.py:135-151`

## style.py（`src/freehand/style.py`，156 行）

- `style` — 模块（`src/freehand/style.py:1-156`）
- `style._CJK` — `src/freehand/style.py:24-24`
- `style._OPEN` — `src/freehand/style.py:25-25`
- `style._CLOSE` — `src/freehand/style.py:26-26`
- `style._WORD` — `src/freehand/style.py:27-27`
- `style._words` — `src/freehand/style.py:31-37`
- `style._with_spectrum` — `src/freehand/style.py:42-44`
- `style.PALETTES` — `src/freehand/style.py:47-47`
- `style.terminal_background` — `src/freehand/style.py:64-64`
- `style.background_theme` — `src/freehand/style.py:67-74`
- `style.THEMES` — `src/freehand/style.py:77-77`
- `style.detect` — `src/freehand/style.py:80-91`
- `style.colour_depth` — `src/freehand/style.py:94-100`
- `style.true_colour` — `src/freehand/style.py:103-106`
- `style.rich_theme` — `src/freehand/style.py:109-123`
- `style.syntax_theme` — `src/freehand/style.py:126-141`
- `style.pt_style` — `src/freehand/style.py:144-156`

## suggestions.py（`src/freehand/suggestions.py`，156 行）

- `suggestions` — 模块（`src/freehand/suggestions.py:1-156`）
- `suggestions.TIMEOUT_S` — `src/freehand/suggestions.py:15-15`
- `suggestions.MAX_CONTEXT_CHARS` — `src/freehand/suggestions.py:16-16`
- `suggestions.PROMPT` — `src/freehand/suggestions.py:17-17`
- `suggestions.clean` — `src/freehand/suggestions.py:24-28`
- `suggestions.context` — `src/freehand/suggestions.py:31-37`
- `suggestions.Suggestions` — `src/freehand/suggestions.py:40-40`
- `suggestions.Suggestions.__init__` — `src/freehand/suggestions.py:43-51`
- `suggestions.Suggestions.read` — `src/freehand/suggestions.py:53-58`
- `suggestions.Suggestions.save` — `src/freehand/suggestions.py:60-63`
- `suggestions.Suggestions.cancel` — `src/freehand/suggestions.py:65-79`
- `suggestions.Suggestions._cancel` — `src/freehand/suggestions.py:81-85`
- `suggestions.Suggestions.request` — `src/freehand/suggestions.py:87-96`
- `suggestions.Suggestions.work` — `src/freehand/suggestions.py:98-150`
- `suggestions.Suggestions.expire` — `src/freehand/suggestions.py:152-156`

## terminal_child.py（`src/freehand/terminal_child.py`，17 行）

- `terminal_child` — 模块（`src/freehand/terminal_child.py:1-17`）
- `terminal_child.main` — `src/freehand/terminal_child.py:8-13`

## terminal_theme.py（`src/freehand/terminal_theme.py`，123 行）

- `terminal_theme` — 模块（`src/freehand/terminal_theme.py:1-123`）
- `terminal_theme._REPORT` — `src/freehand/terminal_theme.py:12-12`
- `terminal_theme._STARTS` — `src/freehand/terminal_theme.py:14-14`
- `terminal_theme._PASTE` — `src/freehand/terminal_theme.py:15-15`
- `terminal_theme._PARTIAL` — `src/freehand/terminal_theme.py:16-16`
- `terminal_theme.ColorParser` — `src/freehand/terminal_theme.py:19-19`
- `terminal_theme.ColorParser.__init__` — `src/freehand/terminal_theme.py:22-24`
- `terminal_theme.ColorParser.reset` — `src/freehand/terminal_theme.py:26-28`
- `terminal_theme.ColorParser.feed` — `src/freehand/terminal_theme.py:30-52`
- `terminal_theme.ColorParser.flush` — `src/freehand/terminal_theme.py:54-61`
- `terminal_theme.TerminalTheme` — `src/freehand/terminal_theme.py:64-64`
- `terminal_theme.TerminalTheme.__init__` — `src/freehand/terminal_theme.py:67-74`
- `terminal_theme.TerminalTheme.write` — `src/freehand/terminal_theme.py:76-79`
- `terminal_theme.TerminalTheme.set_auto` — `src/freehand/terminal_theme.py:81-92`
- `terminal_theme.TerminalTheme.subscribe` — `src/freehand/terminal_theme.py:94-100`
- `terminal_theme.TerminalTheme.refresh` — `src/freehand/terminal_theme.py:102-103`
- `terminal_theme.TerminalTheme.report` — `src/freehand/terminal_theme.py:105-116`
- `terminal_theme.TerminalTheme.close` — `src/freehand/terminal_theme.py:118-123`

## terminals.py（`src/freehand/terminals.py`，156 行）

- `terminals` — 模块（`src/freehand/terminals.py:1-156`）
- `terminals.windows_shell` — `src/freehand/terminals.py:20-31`
- `terminals.Terminal` — `src/freehand/terminals.py:34-34`
- `terminals.Terminal.__init__` — `src/freehand/terminals.py:35-70`
- `terminals.Terminal._read` — `src/freehand/terminals.py:72-98`
- `terminals.Terminal.read` — `src/freehand/terminals.py:100-104`
- `terminals.Terminal.write` — `src/freehand/terminals.py:106-127`
- `terminals.Terminal.resize` — `src/freehand/terminals.py:129-138`
- `terminals.Terminal.close` — `src/freehand/terminals.py:140-156`

## tool_updates.py（`src/freehand/tool_updates.py`，67 行）

- `tool_updates` — 模块（`src/freehand/tool_updates.py:1-67`）
- `tool_updates.DIST` — `src/freehand/tool_updates.py:13-13`
- `tool_updates.manager` — `src/freehand/tool_updates.py:16-40`
- `tool_updates.upgrade` — `src/freehand/tool_updates.py:43-67`

## tui.py（`src/freehand/tui.py`，2472 行）

- `tui` — 模块（`src/freehand/tui.py:1-2472`）
- `tui.Fragments` — `src/freehand/tui.py:53-53`
- `tui.SHORTCUTS` — `src/freehand/tui.py:54-54`
- `tui.MENU_ROWS` — `src/freehand/tui.py:60-60`
- `tui.OSC` — `src/freehand/tui.py:61-61`
- `tui.LINK` — `src/freehand/tui.py:65-65`
- `tui.LINK_ID` — `src/freehand/tui.py:67-67`
- `tui.CSI` — `src/freehand/tui.py:68-68`
- `tui.WEB` — `src/freehand/tui.py:69-69`
- `tui.web_links` — `src/freehand/tui.py:70-70`
- `tui.web_link` — `src/freehand/tui.py:73-78`
- `tui.open_url` — `src/freehand/tui.py:81-100`
- `tui.BAR_MIN` — `src/freehand/tui.py:105-105`
- `tui.SPIN` — `src/freehand/tui.py:106-106`
- `tui.REWIND` — `src/freehand/tui.py:107-107`
- `tui.HISTORY` — `src/freehand/tui.py:108-108`
- `tui.MODEL` — `src/freehand/tui.py:109-109`
- `tui.PLACEHOLDER` — `src/freehand/tui.py:111-111`
- `tui.GUTTER` — `src/freehand/tui.py:113-113`
- `tui.MARKS` — `src/freehand/tui.py:118-118`
- `tui.LEAD` — `src/freehand/tui.py:119-119`
- `tui.WORD` — `src/freehand/tui.py:120-120`
- `tui.mouse_capture` — `src/freehand/tui.py:121-121`
- `tui._questions` — `src/freehand/tui.py:122-122`
- `tui.pad` — `src/freehand/tui.py:125-128`
- `tui.redraw_questions` — `src/freehand/tui.py:131-135`
- `tui.run_question` — `src/freehand/tui.py:138-144`
- `tui.Host` — `src/freehand/tui.py:147-147`
- `tui.Host.busy` — `src/freehand/tui.py:148-148`
- `tui.Host.palette` — `src/freehand/tui.py:149-149`
- `tui.Host.activity` — `src/freehand/tui.py:151-151`
- `tui.Host.footer_parts` — `src/freehand/tui.py:152-152`
- `tui.Host.interrupt` — `src/freehand/tui.py:153-153`
- `tui.Host.on_paste` — `src/freehand/tui.py:154-154`
- `tui.Host.paste_image` — `src/freehand/tui.py:155-155`
- `tui.Host.expand_last` — `src/freehand/tui.py:156-156`
- `tui.Host.take_back` — `src/freehand/tui.py:157-157`
- `tui.ANSWER_KEY` — `src/freehand/tui.py:160-160`
- `tui.TYPING_PAUSE` — `src/freehand/tui.py:161-161`
- `tui.parse_key` — `src/freehand/tui.py:164-174`
- `tui.key_label` — `src/freehand/tui.py:177-178`
- `tui.fit` — `src/freehand/tui.py:181-191`
- `tui._clip_fragments` — `src/freehand/tui.py:194-209`
- `tui.hold_screen` — `src/freehand/tui.py:212-236`
- `tui.hold_screen.render_unless_done` — `src/freehand/tui.py:219-224`
- `tui.hold_screen.erase` — `src/freehand/tui.py:226-232`
- `tui.Pos` — `src/freehand/tui.py:239-239`
- `tui.ScreenLog` — `src/freehand/tui.py:242-242`
- `tui.ScreenLog.__init__` — `src/freehand/tui.py:247-265`
- `tui.ScreenLog.write` — `src/freehand/tui.py:268-276`
- `tui.ScreenLog.flush` — `src/freehand/tui.py:278-279`
- `tui.ScreenLog.isatty` — `src/freehand/tui.py:281-282`
- `tui.ScreenLog.mark` — `src/freehand/tui.py:284-287`
- `tui.ScreenLog.splice` — `src/freehand/tui.py:289-299`
- `tui.ScreenLog.scroll` — `src/freehand/tui.py:301-304`
- `tui.ScreenLog._count` — `src/freehand/tui.py:306-308`
- `tui.ScreenLog.view` — `src/freehand/tui.py:310-335`
- `tui.ScreenLog.plain` — `src/freehand/tui.py:337-338`
- `tui.ScreenLog.show_line` — `src/freehand/tui.py:340-345`
- `tui.ScreenLog.bottom` — `src/freehand/tui.py:347-350`
- `tui.ScreenLog.search` — `src/freehand/tui.py:353-380`
- `tui.ScreenLog.end_search` — `src/freehand/tui.py:382-385`
- `tui.ScreenLog.to_mark` — `src/freehand/tui.py:387-400`
- `tui.ScreenLog._parse` — `src/freehand/tui.py:402-403`
- `tui.ScreenLog._read` — `src/freehand/tui.py:405-423`
- `tui.ScreenLog.link_at` — `src/freehand/tui.py:425-438`
- `tui.ScreenLog._bounds` — `src/freehand/tui.py:440-443`
- `tui.ScreenLog._ordered` — `src/freehand/tui.py:446-452`
- `tui.ScreenLog.press` — `src/freehand/tui.py:454-467`
- `tui.ScreenLog.drag` — `src/freehand/tui.py:469-478`
- `tui.ScreenLog.release` — `src/freehand/tui.py:480-487`
- `tui.ScreenLog.selected` — `src/freehand/tui.py:489-510`
- `tui.ScreenLog.window` — `src/freehand/tui.py:512-513`
- `tui.cells` — `src/freehand/tui.py:516-523`
- `tui.match_cells` — `src/freehand/tui.py:526-540`
- `tui.highlight_matches` — `src/freehand/tui.py:543-556`
- `tui.highlight` — `src/freehand/tui.py:559-567`
- `tui.LogConsole` — `src/freehand/tui.py:570-570`
- `tui.LogConsole.__init__` — `src/freehand/tui.py:575-594`
- `tui.LogConsole.__init__.print_` — `src/freehand/tui.py:582-590`
- `tui.LogConsole.clear` — `src/freehand/tui.py:596-599`
- `tui.LogConsole.mark` — `src/freehand/tui.py:601-604`
- `tui.LogConsole.drop_from` — `src/freehand/tui.py:606-614`
- `tui.LogConsole.marks` — `src/freehand/tui.py:616-620`
- `tui.LogConsole.reflow` — `src/freehand/tui.py:622-638`
- `tui.LogConsole.redraw_from` — `src/freehand/tui.py:640-653`
- `tui.TypingRow` — `src/freehand/tui.py:656-656`
- `tui.TypingRow.__init__` — `src/freehand/tui.py:659-661`
- `tui.TypingRow.mouse_handler` — `src/freehand/tui.py:663-666`
- `tui.LogControl` — `src/freehand/tui.py:669-669`
- `tui.LogControl.__init__` — `src/freehand/tui.py:670-671`
- `tui.LogControl.create_content` — `src/freehand/tui.py:673-678`
- `tui.LogControl.mouse_handler` — `src/freehand/tui.py:680-704`
- `tui.LogControl._cell` — `src/freehand/tui.py:706-713`
- `tui.LogControl.is_focusable` — `src/freehand/tui.py:715-716`
- `tui.copy_to_clipboard` — `src/freehand/tui.py:719-735`
- `tui.ShellMark` — `src/freehand/tui.py:738-738`
- `tui.ShellMark.apply_transformation` — `src/freehand/tui.py:742-750`
- `tui.default_editor` — `src/freehand/tui.py:753-757`
- `tui.editor_command` — `src/freehand/tui.py:760-779`
- `tui.InputBuffer` — `src/freehand/tui.py:782-782`
- `tui.InputBuffer._restoring` — `src/freehand/tui.py:785-785`
- `tui.InputBuffer.span` — `src/freehand/tui.py:787-793`
- `tui.InputBuffer.set_document` — `src/freehand/tui.py:795-812`
- `tui.InputBuffer.text` — `src/freehand/tui.py:815-816`
- `tui.InputBuffer.restore_document` — `src/freehand/tui.py:818-820`
- `tui.InputBuffer.insert_text` — `src/freehand/tui.py:822-832`
- `tui.InputBuffer.paste_clipboard_data` — `src/freehand/tui.py:834-845`
- `tui.InputBuffer.undo` — `src/freehand/tui.py:847-852`
- `tui.InputBuffer.redo` — `src/freehand/tui.py:854-859`
- `tui.InputBuffer.cut_tokens` — `src/freehand/tui.py:861-877`
- `tui.InputBuffer.copy_selection` — `src/freehand/tui.py:879-884`
- `tui.InputBuffer.delete_before_cursor` — `src/freehand/tui.py:886-892`
- `tui.InputBuffer.delete` — `src/freehand/tui.py:894-900`
- `tui.InputArea` — `src/freehand/tui.py:903-903`
- `tui.InputArea.__init__` — `src/freehand/tui.py:906-967`
- `tui.InputArea._animate` — `src/freehand/tui.py:969-976`
- `tui.InputArea.read` — `src/freehand/tui.py:979-987`
- `tui.InputArea.vim` — `src/freehand/tui.py:990-991`
- `tui.InputArea.set_vim` — `src/freehand/tui.py:993-995`
- `tui.InputArea.start_find` — `src/freehand/tui.py:998-1005`
- `tui.InputArea._find_changed` — `src/freehand/tui.py:1007-1010`
- `tui.InputArea.step_find` — `src/freehand/tui.py:1012-1014`
- `tui.InputArea.end_find` — `src/freehand/tui.py:1016-1024`
- `tui.InputArea.edit_in_editor` — `src/freehand/tui.py:1026-1067`
- `tui.InputArea.edit_in_editor.run` — `src/freehand/tui.py:1043-1051`
- `tui.InputArea.edit_in_editor.edit` — `src/freehand/tui.py:1053-1066`
- `tui.InputArea.play_slam` — `src/freehand/tui.py:1069-1086`
- `tui.InputArea.play_slam.tick` — `src/freehand/tui.py:1075-1085`
- `tui.InputArea.clear_input` — `src/freehand/tui.py:1088-1094`
- `tui.InputArea.give_back` — `src/freehand/tui.py:1096-1107`
- `tui.InputArea.give_back.put` — `src/freehand/tui.py:1098-1102`
- `tui.InputArea.flash` — `src/freehand/tui.py:1109-1111`
- `tui.InputArea.shell_mode` — `src/freehand/tui.py:1113-1114`
- `tui.InputArea._text_changed` — `src/freehand/tui.py:1116-1120`
- `tui.InputArea._suggest` — `src/freehand/tui.py:1122-1142`
- `tui.InputArea.menu_visible` — `src/freehand/tui.py:1144-1145`
- `tui.InputArea._accept_menu` — `src/freehand/tui.py:1147-1154`
- `tui.InputArea._submit` — `src/freehand/tui.py:1156-1165`
- `tui.InputArea._placeholder` — `src/freehand/tui.py:1167-1174`
- `tui.InputArea._pending_questions` — `src/freehand/tui.py:1177-1179`
- `tui.InputArea._choices` — `src/freehand/tui.py:1181-1183`
- `tui.InputArea._drafted` — `src/freehand/tui.py:1185-1186`
- `tui.InputArea._answer_changed` — `src/freehand/tui.py:1188-1196`
- `tui.InputArea._sync_question` — `src/freehand/tui.py:1198-1210`
- `tui.InputArea._close_question` — `src/freehand/tui.py:1212-1214`
- `tui.InputArea._leave_question` — `src/freehand/tui.py:1216-1219`
- `tui.InputArea._reviewing` — `src/freehand/tui.py:1221-1223`
- `tui.InputArea._typing_row` — `src/freehand/tui.py:1225-1226`
- `tui.InputArea._focus_row` — `src/freehand/tui.py:1228-1231`
- `tui.InputArea._to_row` — `src/freehand/tui.py:1233-1235`
- `tui.InputArea._pick` — `src/freehand/tui.py:1237-1242`
- `tui.InputArea._digit` — `src/freehand/tui.py:1244-1250`
- `tui.InputArea._row` — `src/freehand/tui.py:1252-1255`
- `tui.InputArea._drafts` — `src/freehand/tui.py:1257-1264`
- `tui.InputArea._open_question` — `src/freehand/tui.py:1266-1271`
- `tui.InputArea._show_question` — `src/freehand/tui.py:1273-1283`
- `tui.InputArea._confirm` — `src/freehand/tui.py:1285-1302`
- `tui.InputArea._send_answers` — `src/freehand/tui.py:1304-1310`
- `tui.InputArea._reply` — `src/freehand/tui.py:1312-1318`
- `tui.InputArea._passing_rows` — `src/freehand/tui.py:1320-1324`
- `tui.InputArea._click` — `src/freehand/tui.py:1327-1333`
- `tui.InputArea._click.handler` — `src/freehand/tui.py:1328-1332`
- `tui.InputArea._question_text` — `src/freehand/tui.py:1335-1418`
- `tui.InputArea._question_text.enter` — `src/freehand/tui.py:1352-1354`
- `tui.InputArea._question_text.show` — `src/freehand/tui.py:1356-1357`
- `tui.InputArea._question_text.card` — `src/freehand/tui.py:1361-1381`
- `tui.InputArea._framed` — `src/freehand/tui.py:1421-1435`
- `tui.InputArea._edge` — `src/freehand/tui.py:1438-1441`
- `tui.InputArea._own_label` — `src/freehand/tui.py:1444-1445`
- `tui.InputArea._review` — `src/freehand/tui.py:1447-1460`
- `tui.InputArea._question_foot` — `src/freehand/tui.py:1462-1480`
- `tui.InputArea._bindings` — `src/freehand/tui.py:1482-1826`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1494-1495`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1499-1500`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1504-1505`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1509-1514`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1526-1530`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1533-1534`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1538-1540`
- `tui.InputArea._bindings.token_operator` — `src/freehand/tui.py:1543-1574`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1584-1596`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1599-1604`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1607-1608`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1614-1624`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1628-1629`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1633-1634`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1637-1638`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1641-1642`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1646-1647`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1653-1656`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1659-1662`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1666-1668`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1671-1686`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1689-1692`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1696-1701`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1704-1717`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1720-1728`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1731-1733`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1736-1737`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1740-1741`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1744-1747`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1750-1751`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1754-1756`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1759-1763`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1766-1770`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1774-1775`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1779-1781`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1785-1787`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1791-1792`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1799-1801`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1806-1808`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1811-1812`
- `tui.InputArea._bindings._` — `src/freehand/tui.py:1815-1824`
- `tui.InputArea._layout` — `src/freehand/tui.py:1829-1898`
- `tui.InputArea._layout.prefix` — `src/freehand/tui.py:1833-1836`
- `tui.InputArea._layout.placeholder` — `src/freehand/tui.py:1838-1841`
- `tui.InputArea._layout.own_label` — `src/freehand/tui.py:1852-1853`
- `tui.InputArea._layout.own_prefix` — `src/freehand/tui.py:1855-1860`
- `tui.InputArea._width` — `src/freehand/tui.py:1900-1904`
- `tui.InputArea._menu` — `src/freehand/tui.py:1906-1926`
- `tui.InputArea._help` — `src/freehand/tui.py:1928-1957`
- `tui.InputArea._hints` — `src/freehand/tui.py:1959-1973`
- `tui.InputArea._status_line` — `src/freehand/tui.py:1975-1979`
- `tui.InputArea._status_row` — `src/freehand/tui.py:1981-1988`
- `tui.InputArea._footer` — `src/freehand/tui.py:1990-2031`
- `tui.InputArea._footer.build` — `src/freehand/tui.py:2006-2016`
- `tui.InputArea._stage` — `src/freehand/tui.py:2033-2042`
- `tui.PICKER_ROWS` — `src/freehand/tui.py:2046-2046`
- `tui.PICKER_SHORT` — `src/freehand/tui.py:2047-2047`
- `tui.PICKER_LABEL` — `src/freehand/tui.py:2048-2048`
- `tui.wrap` — `src/freehand/tui.py:2051-2066`
- `tui.tab_line` — `src/freehand/tui.py:2069-2085`
- `tui.picker_body` — `src/freehand/tui.py:2088-2156`
- `tui._modal` — `src/freehand/tui.py:2159-2175`
- `tui._modal._` — `src/freehand/tui.py:2163-2164`
- `tui._columns` — `src/freehand/tui.py:2178-2182`
- `tui.select` — `src/freehand/tui.py:2185-2316`
- `tui.select.here` — `src/freehand/tui.py:2204-2205`
- `tui.select.offered` — `src/freehand/tui.py:2207-2209`
- `tui.select.every` — `src/freehand/tui.py:2211-2219`
- `tui.select.shown` — `src/freehand/tui.py:2221-2228`
- `tui.select.body` — `src/freehand/tui.py:2230-2241`
- `tui.select.turn` — `src/freehand/tui.py:2245-2251`
- `tui.select.move` — `src/freehand/tui.py:2259-2263`
- `tui.select._` — `src/freehand/tui.py:2273-2277`
- `tui.select._` — `src/freehand/tui.py:2288-2289`
- `tui.select._` — `src/freehand/tui.py:2295-2299`
- `tui.confirm` — `src/freehand/tui.py:2319-2321`
- `tui.secret` — `src/freehand/tui.py:2324-2328`
- `tui.ask` — `src/freehand/tui.py:2331-2376`
- `tui.ask.head` — `src/freehand/tui.py:2337-2341`
- `tui.ask.foot` — `src/freehand/tui.py:2343-2345`
- `tui.ask._` — `src/freehand/tui.py:2350-2352`
- `tui.ask._` — `src/freehand/tui.py:2358-2359`
- `tui.ask._` — `src/freehand/tui.py:2362-2364`
- `tui.TAIL_LINES` — `src/freehand/tui.py:2379-2379`
- `tui.wait` — `src/freehand/tui.py:2382-2447`
- `tui.wait.body` — `src/freehand/tui.py:2392-2406`
- `tui.wait._` — `src/freehand/tui.py:2413-2414`
- `tui.wait._` — `src/freehand/tui.py:2417-2418`
- `tui.wait.finish` — `src/freehand/tui.py:2423-2425`
- `tui.wait.run` — `src/freehand/tui.py:2427-2436`
- `tui._rows` — `src/freehand/tui.py:2450-2454`
- `tui.ago` — `src/freehand/tui.py:2457-2467`
- `tui.duration` — `src/freehand/tui.py:2470-2472`

## ui.py（`src/freehand/ui.py`，3908 行）

- `ui` — 模块（`src/freehand/ui.py:1-3908`）
- `ui.EFFORTS` — `src/freehand/ui.py:54-54`
- `ui.COMMAND_GROUPS` — `src/freehand/ui.py:56-56`
- `ui.COMMANDS` — `src/freehand/ui.py:91-91`
- `ui.NEEDS_ARG` — `src/freehand/ui.py:92-92`
- `ui.SCROLLBACK_LINES` — `src/freehand/ui.py:93-93`
- `ui.ALIASES` — `src/freehand/ui.py:95-95`
- `ui.GATEWAY_DOC` — `src/freehand/ui.py:96-96`
- `ui.ELBOW` — `src/freehand/ui.py:99-99`
- `ui.INDENT` — `src/freehand/ui.py:99-99`
- `ui.FRAMES` — `src/freehand/ui.py:100-100`
- `ui.TAIL_LINES` — `src/freehand/ui.py:102-102`
- `ui.WAIT_NOTE_S` — `src/freehand/ui.py:103-103`
- `ui.MCP_TIMEOUT_S` — `src/freehand/ui.py:104-104`
- `ui.PERMISSION_KEYS` — `src/freehand/ui.py:105-105`
- `ui.DIFF_LINES` — `src/freehand/ui.py:106-106`
- `ui.REPLAY_STEPS` — `src/freehand/ui.py:107-107`
- `ui.IRREGULAR` — `src/freehand/ui.py:108-108`
- `ui.NOT_VERBS` — `src/freehand/ui.py:121-121`
- `ui.compaction_note` — `src/freehand/ui.py:125-130`
- `ui.past_tense` — `src/freehand/ui.py:133-159`
- `ui.past_tense.past` — `src/freehand/ui.py:138-150`
- `ui.size_text` — `src/freehand/ui.py:162-164`
- `ui.kfmt` — `src/freehand/ui.py:167-168`
- `ui.edit_note` — `src/freehand/ui.py:171-182`
- `ui.viewed_note` — `src/freehand/ui.py:185-189`
- `ui.cost_text` — `src/freehand/ui.py:192-198`
- `ui.status_text` — `src/freehand/ui.py:201-209`
- `ui.context_share` — `src/freehand/ui.py:212-215`
- `ui.footer_parts` — `src/freehand/ui.py:218-224`
- `ui.key_text` — `src/freehand/ui.py:227-231`
- `ui.PLAN_SERVICES` — `src/freehand/ui.py:234-234`
- `ui.service_text` — `src/freehand/ui.py:237-261`
- `ui.NAME_A_KEY` — `src/freehand/ui.py:264-264`
- `ui.plan_text` — `src/freehand/ui.py:267-292`
- `ui.user_item_text` — `src/freehand/ui.py:295-302`
- `ui.short_path` — `src/freehand/ui.py:305-308`
- `ui._Heading` — `src/freehand/ui.py:314-314`
- `ui._Heading.__rich_console__` — `src/freehand/ui.py:315-317`
- `ui._CodeBlock` — `src/freehand/ui.py:320-320`
- `ui._CodeBlock.__rich_console__` — `src/freehand/ui.py:321-326`
- `ui._ListItem` — `src/freehand/ui.py:329-329`
- `ui._ListItem.render_bullet` — `src/freehand/ui.py:330-335`
- `ui._ListItem.render_number` — `src/freehand/ui.py:337-344`
- `ui._Table` — `src/freehand/ui.py:347-347`
- `ui._Table.__rich_console__` — `src/freehand/ui.py:348-358`
- `ui._Rule` — `src/freehand/ui.py:361-361`
- `ui._Rule.__rich_console__` — `src/freehand/ui.py:362-363`
- `ui._Image` — `src/freehand/ui.py:366-366`
- `ui._Image.create` — `src/freehand/ui.py:368-369`
- `ui.Md` — `src/freehand/ui.py:372-372`
- `ui.Md.elements` — `src/freehand/ui.py:373-373`
- `ui.Md.__init__` — `src/freehand/ui.py:376-382`
- `ui.Md.inlines` — `src/freehand/ui.py:384-384`
- `ui.Md._links` — `src/freehand/ui.py:387-414`
- `ui.Md._links.styled` — `src/freehand/ui.py:391-392`
- `ui.Md._links.said` — `src/freehand/ui.py:394-395`
- `ui.Deferred` — `src/freehand/ui.py:417-417`
- `ui.Deferred.__init__` — `src/freehand/ui.py:421-424`
- `ui.Deferred.bind` — `src/freehand/ui.py:426-427`
- `ui.Deferred.changed` — `src/freehand/ui.py:429-432`
- `ui.Deferred.__rich_console__` — `src/freehand/ui.py:434-435`
- `ui.KINDS` — `src/freehand/ui.py:439-439`
- `ui.SEARCH` — `src/freehand/ui.py:443-443`
- `ui.READ` — `src/freehand/ui.py:444-444`
- `ui.LIST` — `src/freehand/ui.py:445-445`
- `ui.WRITES` — `src/freehand/ui.py:449-449`
- `ui.command_kind` — `src/freehand/ui.py:452-462`
- `ui.summary_text` — `src/freehand/ui.py:465-481`
- `ui.ESCAPES` — `src/freehand/ui.py:484-484`
- `ui.plain_line` — `src/freehand/ui.py:488-490`
- `ui.clean` — `src/freehand/ui.py:493-496`
- `ui.paste_lines` — `src/freehand/ui.py:499-501`
- `ui.STOPPED` — `src/freehand/ui.py:504-504`
- `ui.bash_parts` — `src/freehand/ui.py:507-514`
- `ui.Commands` — `src/freehand/ui.py:517-517`
- `ui.Commands.__init__` — `src/freehand/ui.py:520-524`
- `ui.tail_lines` — `src/freehand/ui.py:527-532`
- `ui._rich_wrap` — `src/freehand/ui.py:535-535`
- `ui._wrap` — `src/freehand/ui.py:538-565`
- `ui.banded` — `src/freehand/ui.py:571-577`
- `ui.REPLY` — `src/freehand/ui.py:580-580`
- `ui.Answered` — `src/freehand/ui.py:583-583`
- `ui.Answered.__init__` — `src/freehand/ui.py:587-588`
- `ui.Answered.__rich_console__` — `src/freehand/ui.py:590-601`
- `ui.reply_pairs` — `src/freehand/ui.py:604-629`
- `ui.gutter` — `src/freehand/ui.py:632-658`
- `ui._shaded` — `src/freehand/ui.py:661-663`
- `ui.shimmer` — `src/freehand/ui.py:666-668`
- `ui.Spinner` — `src/freehand/ui.py:672-672`
- `ui.Spinner.__init__` — `src/freehand/ui.py:675-683`
- `ui.Spinner.start` — `src/freehand/ui.py:685-700`
- `ui.Spinner.start.spin` — `src/freehand/ui.py:692-698`
- `ui.Spinner.stop` — `src/freehand/ui.py:702-709`
- `ui.Renderer` — `src/freehand/ui.py:712-712`
- `ui.Renderer.THINKING` — `src/freehand/ui.py:716-716`
- `ui.Renderer.TITLE` — `src/freehand/ui.py:717-717`
- `ui.Renderer.__init__` — `src/freehand/ui.py:719-755`
- `ui.Renderer.paint_spinner` — `src/freehand/ui.py:757-761`
- `ui.Renderer.doing` — `src/freehand/ui.py:763-776`
- `ui.Renderer.live_tail` — `src/freehand/ui.py:778-797`
- `ui.Renderer.output_so_far` — `src/freehand/ui.py:799-806`
- `ui.Renderer.set_theme` — `src/freehand/ui.py:808-816`
- `ui.Renderer.gap` — `src/freehand/ui.py:819-828`
- `ui.Renderer.close_turn` — `src/freehand/ui.py:830-835`
- `ui.Renderer.lead` — `src/freehand/ui.py:837-839`
- `ui.Renderer.threaded` — `src/freehand/ui.py:841-844`
- `ui.Renderer.fit` — `src/freehand/ui.py:846-847`
- `ui.Renderer.rel` — `src/freehand/ui.py:849-854`
- `ui.Renderer.elbow` — `src/freehand/ui.py:856-862`
- `ui.Renderer.close_line` — `src/freehand/ui.py:865-871`
- `ui.Renderer.flush_md` — `src/freehand/ui.py:873-877`
- `ui.Renderer.reply` — `src/freehand/ui.py:879-891`
- `ui.Renderer.write` — `src/freehand/ui.py:893-907`
- `ui.Renderer.emit` — `src/freehand/ui.py:909-927`
- `ui.Renderer.retry` — `src/freehand/ui.py:929-964`
- `ui.Renderer.__call__` — `src/freehand/ui.py:966-1014`
- `ui.Renderer.find_title` — `src/freehand/ui.py:1016-1026`
- `ui.Renderer.settle` — `src/freehand/ui.py:1028-1045`
- `ui.Renderer.user` — `src/freehand/ui.py:1048-1071`
- `ui.Renderer.command` — `src/freehand/ui.py:1073-1078`
- `ui.Renderer.shell` — `src/freehand/ui.py:1080-1089`
- `ui.Renderer.info` — `src/freehand/ui.py:1091-1096`
- `ui.Renderer.notice` — `src/freehand/ui.py:1098-1101`
- `ui.Renderer.exchange` — `src/freehand/ui.py:1103-1129`
- `ui.Renderer.interrupted` — `src/freehand/ui.py:1131-1137`
- `ui.Renderer.header_parts` — `src/freehand/ui.py:1140-1156`
- `ui.Renderer.header` — `src/freehand/ui.py:1158-1171`
- `ui.Renderer.tool_start` — `src/freehand/ui.py:1173-1196`
- `ui.Renderer.tool_end` — `src/freehand/ui.py:1198-1226`
- `ui.Renderer.end_group` — `src/freehand/ui.py:1228-1237`
- `ui.Renderer.group_text` — `src/freehand/ui.py:1239-1265`
- `ui.Renderer.failure` — `src/freehand/ui.py:1267-1277`
- `ui.Renderer.group_detail` — `src/freehand/ui.py:1279-1307`
- `ui.Renderer.result` — `src/freehand/ui.py:1309-1313`
- `ui.Renderer.output_lines` — `src/freehand/ui.py:1315-1329`
- `ui.Renderer.output_lines.build` — `src/freehand/ui.py:1322-1328`
- `ui.Renderer.expand_last` — `src/freehand/ui.py:1331-1338`
- `ui.Renderer.context_edit` — `src/freehand/ui.py:1340-1349`
- `ui.Renderer.images_viewed` — `src/freehand/ui.py:1351-1358`
- `ui.Renderer.cut_note` — `src/freehand/ui.py:1361-1363`
- `ui.Renderer.replay` — `src/freehand/ui.py:1365-1412`
- `ui.said_item` — `src/freehand/ui.py:1416-1425`
- `ui.Interactive` — `src/freehand/ui.py:1428-1428`
- `ui.Interactive.BUSY_OK` — `src/freehand/ui.py:1432-1432`
- `ui.Interactive.__init__` — `src/freehand/ui.py:1435-1495`
- `ui.Interactive.end_session` — `src/freehand/ui.py:1497-1498`
- `ui.Interactive.open` — `src/freehand/ui.py:1500-1526`
- `ui.Interactive.observe` — `src/freehand/ui.py:1528-1547`
- `ui.Interactive.context_edited` — `src/freehand/ui.py:1549-1565`
- `ui.Interactive.release` — `src/freehand/ui.py:1567-1573`
- `ui.Interactive.wait_stage` — `src/freehand/ui.py:1575-1581`
- `ui.Interactive.style` — `src/freehand/ui.py:1584-1585`
- `ui.Interactive.apply_theme` — `src/freehand/ui.py:1587-1599`
- `ui.Interactive.terminal_appearance` — `src/freehand/ui.py:1601-1604`
- `ui.Interactive.activity` — `src/freehand/ui.py:1607-1649`
- `ui.Interactive.palette` — `src/freehand/ui.py:1652-1653`
- `ui.Interactive.context_level` — `src/freehand/ui.py:1655-1658`
- `ui.Interactive.footer_parts` — `src/freehand/ui.py:1660-1662`
- `ui.Interactive.status_payload` — `src/freehand/ui.py:1664-1683`
- `ui.Interactive.status_line_text` — `src/freehand/ui.py:1685-1687`
- `ui.Interactive.interrupt` — `src/freehand/ui.py:1689-1694`
- `ui.Interactive._wait_snapshot` — `src/freehand/ui.py:1696-1699`
- `ui.Interactive.add_image` — `src/freehand/ui.py:1701-1709`
- `ui.Interactive.expand_pastes` — `src/freehand/ui.py:1711-1714`
- `ui.Interactive.for_history` — `src/freehand/ui.py:1716-1722`
- `ui.Interactive.paste_image` — `src/freehand/ui.py:1724-1739`
- `ui.Interactive.on_paste` — `src/freehand/ui.py:1741-1756`
- `ui.Interactive.expand_last` — `src/freehand/ui.py:1758-1771`
- `ui.Interactive.flash` — `src/freehand/ui.py:1773-1775`
- `ui.Interactive.file_project` — `src/freehand/ui.py:1778-1780`
- `ui.Interactive.make_prompt` — `src/freehand/ui.py:1782-1796`
- `ui.Interactive.banner` — `src/freehand/ui.py:1798-1812`
- `ui.Interactive.print_banner` — `src/freehand/ui.py:1814-1832`
- `ui.Interactive.replay` — `src/freehand/ui.py:1834-1867`
- `ui.Interactive.replay.close` — `src/freehand/ui.py:1849-1852`
- `ui.Interactive.refresh_models_later` — `src/freehand/ui.py:1869-1879`
- `ui.Interactive.refresh_models_later.work` — `src/freehand/ui.py:1870-1878`
- `ui.Interactive.run` — `src/freehand/ui.py:1881-1922`
- `ui.Interactive.goodbye` — `src/freehand/ui.py:1924-1930`
- `ui.Interactive.follow_output` — `src/freehand/ui.py:1932-1940`
- `ui.Interactive.loop` — `src/freehand/ui.py:1942-1988`
- `ui.Interactive.compose` — `src/freehand/ui.py:1990-2016`
- `ui.Interactive.handle` — `src/freehand/ui.py:2018-2080`
- `ui.Interactive.shell` — `src/freehand/ui.py:2082-2124`
- `ui.Interactive.trusted` — `src/freehand/ui.py:2126-2128`
- `ui.Interactive.menu_commands` — `src/freehand/ui.py:2130-2138`
- `ui.Interactive.send_answer` — `src/freehand/ui.py:2140-2147`
- `ui.Interactive.start_turn` — `src/freehand/ui.py:2149-2187`
- `ui.Interactive.start_turn.finish` — `src/freehand/ui.py:2156-2160`
- `ui.Interactive.start_turn.work` — `src/freehand/ui.py:2162-2184`
- `ui.Interactive.return_pending` — `src/freehand/ui.py:2189-2207`
- `ui.Interactive.search_history` — `src/freehand/ui.py:2209-2222`
- `ui.Interactive.take_back` — `src/freehand/ui.py:2224-2232`
- `ui.Interactive.notify` — `src/freehand/ui.py:2234-2245`
- `ui.Interactive.refresh` — `src/freehand/ui.py:2247-2251`
- `ui.Interactive.send` — `src/freehand/ui.py:2253-2348`
- `ui.Interactive.send.record` — `src/freehand/ui.py:2259-2262`
- `ui.Interactive.send.stopped` — `src/freehand/ui.py:2278-2290`
- `ui.Interactive.set_session_config` — `src/freehand/ui.py:2351-2356`
- `ui.Interactive.set_config` — `src/freehand/ui.py:2358-2362`
- `ui.Interactive.select` — `src/freehand/ui.py:2364-2371`
- `ui.Interactive.secret` — `src/freehand/ui.py:2373-2380`
- `ui.Interactive.wait` — `src/freehand/ui.py:2382-2390`
- `ui.Interactive.ask` — `src/freehand/ui.py:2392-2398`
- `ui.Interactive.say` — `src/freehand/ui.py:2400-2401`
- `ui.Interactive.messages` — `src/freehand/ui.py:2404-2409`
- `ui.Interactive.save_messages` — `src/freehand/ui.py:2411-2412`
- `ui.Interactive.cut_point` — `src/freehand/ui.py:2414-2423`
- `ui.Interactive.rewind` — `src/freehand/ui.py:2425-2498`
- `ui.Interactive.redraw_conversation` — `src/freehand/ui.py:2500-2511`
- `ui.Interactive.finish_snapshot` — `src/freehand/ui.py:2513-2520`
- `ui.Interactive.overwrite_ok` — `src/freehand/ui.py:2522-2527`
- `ui.Interactive.put_back` — `src/freehand/ui.py:2529-2547`
- `ui.Interactive.undo` — `src/freehand/ui.py:2549-2597`
- `ui.Interactive.help` — `src/freehand/ui.py:2599-2627`
- `ui.Interactive.help.build` — `src/freehand/ui.py:2601-2626`
- `ui.Interactive.credentials` — `src/freehand/ui.py:2629-2650`
- `ui.Interactive.status` — `src/freehand/ui.py:2652-2674`
- `ui.Interactive.additional_directory` — `src/freehand/ui.py:2676-2701`
- `ui.Interactive.command` — `src/freehand/ui.py:2703-2941`
- `ui.Interactive.permissions` — `src/freehand/ui.py:2943-2945`
- `ui.Interactive.login` — `src/freehand/ui.py:2948-2997`
- `ui.Interactive.login_chatgpt` — `src/freehand/ui.py:2999-3032`
- `ui.Interactive.login_chatgpt.notify` — `src/freehand/ui.py:3003-3012`
- `ui.Interactive.ask_places` — `src/freehand/ui.py:3034-3050`
- `ui.Interactive.login_google` — `src/freehand/ui.py:3052-3067`
- `ui.Interactive.login_key` — `src/freehand/ui.py:3069-3106`
- `ui.Interactive.adopt_credentials` — `src/freehand/ui.py:3108-3123`
- `ui.Interactive.logout` — `src/freehand/ui.py:3125-3159`
- `ui.Interactive.mcp` — `src/freehand/ui.py:3162-3201`
- `ui.Interactive.mcp.ask` — `src/freehand/ui.py:3184-3186`
- `ui.Interactive.diff` — `src/freehand/ui.py:3203-3231`
- `ui.Interactive.replies` — `src/freehand/ui.py:3233-3240`
- `ui.Interactive.copy` — `src/freehand/ui.py:3242-3275`
- `ui.Interactive.forget_inputs` — `src/freehand/ui.py:3277-3280`
- `ui.Interactive.start_over` — `src/freehand/ui.py:3282-3304`
- `ui.Interactive.fork` — `src/freehand/ui.py:3306-3319`
- `ui.Interactive.resume` — `src/freehand/ui.py:3321-3371`
- `ui.Interactive.models` — `src/freehand/ui.py:3373-3395`
- `ui.Interactive.other_connection_models` — `src/freehand/ui.py:3397-3440`
- `ui.Interactive.other_connection_models.fetch` — `src/freehand/ui.py:3405-3414`
- `ui.Interactive.other_connection_models.fetch_all` — `src/freehand/ui.py:3416-3437`
- `ui.Interactive.move_connection` — `src/freehand/ui.py:3442-3463`
- `ui.Interactive.switch_connection` — `src/freehand/ui.py:3465-3493`
- `ui.label_text` — `src/freehand/ui.py:3496-3500`
- `ui.urlparse_host` — `src/freehand/ui.py:3503-3505`
- `ui.MODELS_FRESH_S` — `src/freehand/ui.py:3510-3510`
- `ui.WARM` — `src/freehand/ui.py:3511-3511`
- `ui._models_seen` — `src/freehand/ui.py:3512-3512`
- `ui._models_warming` — `src/freehand/ui.py:3513-3513`
- `ui._models_lock` — `src/freehand/ui.py:3514-3514`
- `ui.models_key` — `src/freehand/ui.py:3517-3523`
- `ui.models_scope` — `src/freehand/ui.py:3526-3529`
- `ui.list_models` — `src/freehand/ui.py:3532-3538`
- `ui.effort_label` — `src/freehand/ui.py:3541-3545`
- `ui.efforts_text` — `src/freehand/ui.py:3548-3550`
- `ui.standard_prices` — `src/freehand/ui.py:3553-3578`
- `ui.standard_prices.amount` — `src/freehand/ui.py:3561-3564`
- `ui.price_hint` — `src/freehand/ui.py:3581-3585`
- `ui.models_reply` — `src/freehand/ui.py:3588-3596`
- `ui.models_now` — `src/freehand/ui.py:3599-3605`
- `ui.offered_models` — `src/freehand/ui.py:3608-3611`
- `ui.warm_models` — `src/freehand/ui.py:3614-3631`
- `ui.warm_models.fetch` — `src/freehand/ui.py:3623-3630`
- `ui._fetch_models` — `src/freehand/ui.py:3634-3662`
- `ui.discard` — `src/freehand/ui.py:3665-3671`
- `ui.file_changes` — `src/freehand/ui.py:3674-3679`
- `ui.diff_view` — `src/freehand/ui.py:3682-3729`
- `ui.code_blocks` — `src/freehand/ui.py:3732-3735`
- `ui.session_rows` — `src/freehand/ui.py:3738-3753`
- `ui.JsonEvents` — `src/freehand/ui.py:3756-3756`
- `ui.JsonEvents.STREAM` — `src/freehand/ui.py:3759-3759`
- `ui.JsonEvents.__init__` — `src/freehand/ui.py:3761-3762`
- `ui.JsonEvents.emit` — `src/freehand/ui.py:3764-3766`
- `ui.JsonEvents.__call__` — `src/freehand/ui.py:3768-3782`
- `ui.JsonEvents.close_line` — `src/freehand/ui.py:3784-3785`
- `ui.JsonEvents.settle` — `src/freehand/ui.py:3787-3788`
- `ui.JSON_SCHEMA` — `src/freehand/ui.py:3791-3791`
- `ui._headless_record` — `src/freehand/ui.py:3794-3797`
- `ui._headless_message` — `src/freehand/ui.py:3800-3809`
- `ui._headless_finish` — `src/freehand/ui.py:3812-3818`
- `ui.run_headless` — `src/freehand/ui.py:3821-3908`
- `ui.run_headless.startup_error` — `src/freehand/ui.py:3843-3848`
- `ui.run_headless.stopped` — `src/freehand/ui.py:3850-3857`
- `ui.run_headless.checkpoint` — `src/freehand/ui.py:3860-3868`

## updates.py（`src/freehand/updates.py`，107 行）

- `updates` — 模块（`src/freehand/updates.py:1-107`）
- `updates.INDEX` — `src/freehand/updates.py:19-19`
- `updates.DAY_S` — `src/freehand/updates.py:20-20`
- `updates.MAX_VERSION_LENGTH` — `src/freehand/updates.py:21-21`
- `updates._version` — `src/freehand/updates.py:24-33`
- `updates._state` — `src/freehand/updates.py:36-42`
- `updates._checked_today` — `src/freehand/updates.py:45-47`
- `updates._claim_check` — `src/freehand/updates.py:50-57`
- `updates.enabled` — `src/freehand/updates.py:60-64`
- `updates.newer` — `src/freehand/updates.py:67-71`
- `updates.check_later` — `src/freehand/updates.py:74-101`
- `updates.check_later.work` — `src/freehand/updates.py:79-98`
- `updates.notice` — `src/freehand/updates.py:104-107`

## usercommands.py（`src/freehand/usercommands.py`，161 行）

- `usercommands` — 模块（`src/freehand/usercommands.py:1-161`）
- `usercommands.NAME` — `src/freehand/usercommands.py:18-18`
- `usercommands.BUILTIN` — `src/freehand/usercommands.py:19-19`
- `usercommands.command_dirs` — `src/freehand/usercommands.py:32-38`
- `usercommands.available` — `src/freehand/usercommands.py:41-65`
- `usercommands.expand` — `src/freehand/usercommands.py:68-93`
- `usercommands.INLINE` — `src/freehand/usercommands.py:96-96`
- `usercommands.prose` — `src/freehand/usercommands.py:99-124`
- `usercommands.inline_names` — `src/freehand/usercommands.py:127-128`
- `usercommands._with_skills` — `src/freehand/usercommands.py:131-140`
- `usercommands._with_skills.note` — `src/freehand/usercommands.py:134-135`
- `usercommands.expand_inline` — `src/freehand/usercommands.py:143-145`
- `usercommands._without_front_matter` — `src/freehand/usercommands.py:148-154`
- `usercommands._first_line` — `src/freehand/usercommands.py:157-161`

## winpty.py（`src/freehand/winpty.py`，248 行）

- `winpty` — 模块（`src/freehand/winpty.py:1-248`）
- `winpty._PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` — `src/freehand/winpty.py:15-15`
- `winpty._EXTENDED_STARTUPINFO_PRESENT` — `src/freehand/winpty.py:16-16`
- `winpty._CREATE_UNICODE_ENVIRONMENT` — `src/freehand/winpty.py:17-17`
- `winpty._STARTF_USESTDHANDLES` — `src/freehand/winpty.py:18-18`
- `winpty._PIPE_NOWAIT` — `src/freehand/winpty.py:19-19`
- `winpty._WAIT_OBJECT_0` — `src/freehand/winpty.py:20-20`
- `winpty._INFINITE` — `src/freehand/winpty.py:21-21`
- `winpty._Coord` — `src/freehand/winpty.py:24-24`
- `winpty._Coord._fields_` — `src/freehand/winpty.py:25-25`
- `winpty._StartupInfo` — `src/freehand/winpty.py:28-28`
- `winpty._StartupInfo._fields_` — `src/freehand/winpty.py:29-29`
- `winpty._StartupInfoEx` — `src/freehand/winpty.py:37-37`
- `winpty._StartupInfoEx._fields_` — `src/freehand/winpty.py:38-38`
- `winpty._ProcessInformation` — `src/freehand/winpty.py:41-41`
- `winpty._ProcessInformation._fields_` — `src/freehand/winpty.py:42-42`
- `winpty._k32` — `src/freehand/winpty.py:46-46`
- `winpty._kernel32` — `src/freehand/winpty.py:49-78`
- `winpty._failed` — `src/freehand/winpty.py:81-83`
- `winpty._size` — `src/freehand/winpty.py:86-87`
- `winpty.ConPty` — `src/freehand/winpty.py:90-90`
- `winpty.ConPty.__init__` — `src/freehand/winpty.py:94-133`
- `winpty.ConPty._start` — `src/freehand/winpty.py:135-163`
- `winpty.ConPty._watch` — `src/freehand/winpty.py:165-168`
- `winpty.ConPty._close_console` — `src/freehand/winpty.py:170-174`
- `winpty.ConPty.read` — `src/freehand/winpty.py:176-181`
- `winpty.ConPty.write` — `src/freehand/winpty.py:183-196`
- `winpty.ConPty.resize` — `src/freehand/winpty.py:198-201`
- `winpty.ConPty.poll` — `src/freehand/winpty.py:203-211`
- `winpty.ConPty.wait` — `src/freehand/winpty.py:213-221`
- `winpty.ConPty.close` — `src/freehand/winpty.py:223-233`
- `winpty.ConPty.dispose` — `src/freehand/winpty.py:235-248`

## workbench.py（`src/freehand/workbench.py`，948 行）

- `workbench` — 模块（`src/freehand/workbench.py:1-948`）
- `workbench.WorkbenchError` — `src/freehand/workbench.py:23-23`
- `workbench.WorkbenchError.__init__` — `src/freehand/workbench.py:24-27`
- `workbench.require` — `src/freehand/workbench.py:30-32`
- `workbench.read_json` — `src/freehand/workbench.py:35-40`
- `workbench.inside` — `src/freehand/workbench.py:43-49`
- `workbench.inventory` — `src/freehand/workbench.py:52-67`
- `workbench.all_records` — `src/freehand/workbench.py:70-73`
- `workbench.windows_editor_command` — `src/freehand/workbench.py:76-90`
- `workbench.run` — `src/freehand/workbench.py:93-105`
- `workbench.GIT` — `src/freehand/workbench.py:108-108`
- `workbench.READ_ONLY` — `src/freehand/workbench.py:112-112`
- `workbench.git` — `src/freehand/workbench.py:115-117`
- `workbench.filters` — `src/freehand/workbench.py:120-133`
- `workbench.no_filters` — `src/freehand/workbench.py:136-139`
- `workbench.read_git` — `src/freehand/workbench.py:142-147`
- `workbench.in_related_worktree` — `src/freehand/workbench.py:150-178`
- `workbench.in_related_worktree.identity` — `src/freehand/workbench.py:152-156`
- `workbench.git_root` — `src/freehand/workbench.py:181-182`
- `workbench.git_entry` — `src/freehand/workbench.py:185-191`
- `workbench.status_rows` — `src/freehand/workbench.py:194-220`
- `workbench.push_target` — `src/freehand/workbench.py:223-247`
- `workbench.push_target.config` — `src/freehand/workbench.py:233-237`
- `workbench.git_status` — `src/freehand/workbench.py:250-276`
- `workbench.git_status.read` — `src/freehand/workbench.py:255-256`
- `workbench.endpoint` — `src/freehand/workbench.py:279-290`
- `workbench.parse_mcp` — `src/freehand/workbench.py:293-299`
- `workbench.scripts` — `src/freehand/workbench.py:302-307`
- `workbench.save_scripts` — `src/freehand/workbench.py:310-326`
- `workbench.ADVANCED` — `src/freehand/workbench.py:329-329`
- `workbench.validate_advanced` — `src/freehand/workbench.py:335-393`
- `workbench.locked` — `src/freehand/workbench.py:396-406`
- `workbench.Workbench` — `src/freehand/workbench.py:409-409`
- `workbench.Workbench.__init__` — `src/freehand/workbench.py:410-416`
- `workbench.Workbench._activity_details` — `src/freehand/workbench.py:418-427`
- `workbench.Workbench.context` — `src/freehand/workbench.py:429-436`
- `workbench.Workbench.place` — `src/freehand/workbench.py:438-448`
- `workbench.Workbench.idle_folder` — `src/freehand/workbench.py:450-460`
- `workbench.Workbench.get` — `src/freehand/workbench.py:462-632`
- `workbench.Workbench.config_problem` — `src/freehand/workbench.py:635-640`
- `workbench.Workbench.post` — `src/freehand/workbench.py:642-646`
- `workbench.Workbench._post` — `src/freehand/workbench.py:648-941`
- `workbench.Workbench.terminals_running` — `src/freehand/workbench.py:943-944`
- `workbench.Workbench.close` — `src/freehand/workbench.py:946-948`

## workbench_state.py（`src/freehand/workbench_state.py`，90 行）

- `workbench_state` — 模块（`src/freehand/workbench_state.py:1-90`）
- `workbench_state.KEYS` — `src/freehand/workbench_state.py:12-12`
- `workbench_state.LIMIT` — `src/freehand/workbench_state.py:13-13`
- `workbench_state.connect` — `src/freehand/workbench_state.py:17-29`
- `workbench_state.read` — `src/freehand/workbench_state.py:32-34`
- `workbench_state.patch` — `src/freehand/workbench_state.py:37-85`
- `workbench_state.size` — `src/freehand/workbench_state.py:88-90`

## acp_sdk_smoke.py（`tests/acp_sdk_smoke.py`，74 行）

- `acp_sdk_smoke` — 模块（`tests/acp_sdk_smoke.py:1-74`）
- `acp_sdk_smoke.DemoClient` — `tests/acp_sdk_smoke.py:19-19`
- `acp_sdk_smoke.DemoClient.__init__` — `tests/acp_sdk_smoke.py:20-23`
- `acp_sdk_smoke.DemoClient.session_update` — `tests/acp_sdk_smoke.py:25-32`
- `acp_sdk_smoke.check` — `tests/acp_sdk_smoke.py:35-69`

## browser_ui.py（`tests/browser_ui.py`，80 行）

- `browser_ui` — 模块（`tests/browser_ui.py:1-80`）
- `browser_ui.click` — `tests/browser_ui.py:10-45`
- `browser_ui.key` — `tests/browser_ui.py:48-61`
- `browser_ui.review_screenshots` — `tests/browser_ui.py:64-80`

## check_linux_bundle.py（`tests/check_linux_bundle.py`，31 行）

- `check_linux_bundle` — 模块（`tests/check_linux_bundle.py:1-31`）
- `check_linux_bundle.check` — `tests/check_linux_bundle.py:12-27`

## conftest.py（`tests/conftest.py`，145 行）

- `conftest` — 模块（`tests/conftest.py:1-145`）
- `conftest.shard` — `tests/conftest.py:10-17`
- `conftest.pytest_addoption` — `tests/conftest.py:20-24`
- `conftest.pytest_collection_modifyitems` — `tests/conftest.py:28-43`
- `conftest.chrome_binary` — `tests/conftest.py:47-53`
- `conftest.pytest_sessionstart` — `tests/conftest.py:56-65`
- `conftest.pytest_sessionfinish` — `tests/conftest.py:68-69`
- `conftest.pytest_unconfigure` — `tests/conftest.py:73-83`
- `conftest.pytest_runtest_makereport` — `tests/conftest.py:87-97`
- `conftest.windows_test_runner` — `tests/conftest.py:101-113`
- `conftest.isolated_home` — `tests/conftest.py:117-135`
- `conftest.default_profile` — `tests/conftest.py:139-145`

## fake_providers.py（`tests/fake_providers.py`，187 行）

- `fake_providers` — 模块（`tests/fake_providers.py:1-187`）
- `fake_providers._sse` — `tests/fake_providers.py:11-18`
- `fake_providers._Server` — `tests/fake_providers.py:21-21`
- `fake_providers._Server.__init__` — `tests/fake_providers.py:22-42`
- `fake_providers._Server.close` — `tests/fake_providers.py:44-46`
- `fake_providers.thinking` — `tests/fake_providers.py:49-50`
- `fake_providers.text` — `tests/fake_providers.py:53-54`
- `fake_providers.tool_use` — `tests/fake_providers.py:57-58`
- `fake_providers.FakeAnthropic` — `tests/fake_providers.py:61-61`
- `fake_providers.FakeAnthropic.__init__` — `tests/fake_providers.py:66-98`
- `fake_providers.FakeAnthropic.__init__.respond` — `tests/fake_providers.py:75-96`
- `fake_providers.FakeAnthropic.answer_keepalive` — `tests/fake_providers.py:100-109`
- `fake_providers.FakeAnthropic.events` — `tests/fake_providers.py:111-135`
- `fake_providers.FakeChat` — `tests/fake_providers.py:138-138`
- `fake_providers.FakeChat.__init__` — `tests/fake_providers.py:142-187`
- `fake_providers.FakeChat.__init__.respond` — `tests/fake_providers.py:145-185`

## fake_ws.py（`tests/fake_ws.py`，139 行）

- `fake_ws` — 模块（`tests/fake_ws.py:1-139`）
- `fake_ws.GUID` — `tests/fake_ws.py:17-17`
- `fake_ws._frame` — `tests/fake_ws.py:20-25`
- `fake_ws._read_frame` — `tests/fake_ws.py:28-37`
- `fake_ws.FakeResponsesWS` — `tests/fake_ws.py:40-40`
- `fake_ws.FakeResponsesWS.__init__` — `tests/fake_ws.py:41-135`
- `fake_ws.FakeResponsesWS.close` — `tests/fake_ws.py:137-139`

## fakes.py（`tests/fakes.py`，262 行）

- `fakes` — 模块（`tests/fakes.py:1-262`）
- `fakes.SERVER_POLL_INTERVAL` — `tests/fakes.py:18-18`
- `fakes.PKG` — `tests/fakes.py:20-20`
- `fakes.RUNTIME` — `tests/fakes.py:21-21`
- `fakes.PROMPT` — `tests/fakes.py:22-22`
- `fakes.TEST_PRICING` — `tests/fakes.py:23-23`
- `fakes.stand_in_editor` — `tests/fakes.py:26-31`
- `fakes.load_runtime` — `tests/fakes.py:35-41`
- `fakes.send_json` — `tests/fakes.py:44-52`
- `fakes.stream_events` — `tests/fakes.py:55-65`
- `fakes.send_sse` — `tests/fakes.py:68-75`
- `fakes.FakeResponses` — `tests/fakes.py:78-78`
- `fakes.FakeResponses.__init__` — `tests/fakes.py:82-116`
- `fakes.FakeResponses.close` — `tests/fakes.py:118-120`
- `fakes.call` — `tests/fakes.py:123-125`
- `fakes.say` — `tests/fakes.py:128-130`
- `fakes.make_session` — `tests/fakes.py:133-145`
- `fakes.run_runner` — `tests/fakes.py:148-158`
- `fakes.expected_prompt` — `tests/fakes.py:161-162`
- `fakes.transcript` — `tests/fakes.py:165-166`
- `fakes.meta` — `tests/fakes.py:169-170`
- `fakes.developer_texts` — `tests/fakes.py:173-174`
- `fakes.fake_jwt` — `tests/fakes.py:177-179`
- `fakes.FakeAuth` — `tests/fakes.py:182-182`
- `fakes.FakeAuth.__init__` — `tests/fakes.py:186-248`
- `fakes.FakeAuth.close` — `tests/fakes.py:250-252`
- `fakes.signed_in_store` — `tests/fakes.py:255-262`

## pty_driver.py（`tests/pty_driver.py`，100 行）

- `pty_driver` — 模块（`tests/pty_driver.py:1-100`）
- `pty_driver.fcntl` — `tests/pty_driver.py:17-17`
- `pty_driver.termios` — `tests/pty_driver.py:18-18`
- `pty_driver.Pty` — `tests/pty_driver.py:21-21`
- `pty_driver.Pty.__init__` — `tests/pty_driver.py:22-31`
- `pty_driver.Pty._read` — `tests/pty_driver.py:33-44`
- `pty_driver.Pty.raw` — `tests/pty_driver.py:47-49`
- `pty_driver.Pty.text` — `tests/pty_driver.py:52-55`
- `pty_driver.Pty.send` — `tests/pty_driver.py:57-58`
- `pty_driver.Pty.wait_for` — `tests/pty_driver.py:60-68`
- `pty_driver.Pty.wait_exit` — `tests/pty_driver.py:70-74`
- `pty_driver.Pty.close` — `tests/pty_driver.py:76-83`
- `pty_driver.Pty.mode` — `tests/pty_driver.py:85-92`
- `pty_driver.environment` — `tests/pty_driver.py:95-100`

## repl_driver.py（`tests/repl_driver.py`，76 行）

- `repl_driver` — 模块（`tests/repl_driver.py:1-76`）
- `repl_driver.PATIENCE` — `tests/repl_driver.py:19-19`
- `repl_driver.wait_until` — `tests/repl_driver.py:22-28`
- `repl_driver.Driver` — `tests/repl_driver.py:31-31`
- `repl_driver.Driver.__init__` — `tests/repl_driver.py:32-41`
- `repl_driver.Driver._run` — `tests/repl_driver.py:43-44`
- `repl_driver.Driver.out` — `tests/repl_driver.py:47-48`
- `repl_driver.Driver.send` — `tests/repl_driver.py:50-51`
- `repl_driver.Driver.turn` — `tests/repl_driver.py:53-58`
- `repl_driver.Driver.wait_idle` — `tests/repl_driver.py:60-62`
- `repl_driver.Driver.require_checkpoint` — `tests/repl_driver.py:64-70`
- `repl_driver.Driver.quit` — `tests/repl_driver.py:72-76`

## test_acp.py（`tests/test_acp.py`，551 行）

- `test_acp` — 模块（`tests/test_acp.py:1-551`）
- `test_acp.pytestmark` — `tests/test_acp.py:19-19`
- `test_acp.Peer` — `tests/test_acp.py:22-22`
- `test_acp.Peer.__init__` — `tests/test_acp.py:23-32`
- `test_acp.Peer.read` — `tests/test_acp.py:34-40`
- `test_acp.Peer.send` — `tests/test_acp.py:42-49`
- `test_acp.Peer.until` — `tests/test_acp.py:51-60`
- `test_acp.Peer.response` — `tests/test_acp.py:62-63`
- `test_acp.Peer.request` — `tests/test_acp.py:65-68`
- `test_acp.Peer.initialize` — `tests/test_acp.py:70-71`
- `test_acp.Peer.new` — `tests/test_acp.py:73-74`
- `test_acp.Peer.prompt` — `tests/test_acp.py:76-77`
- `test_acp.Peer.close` — `tests/test_acp.py:79-90`
- `test_acp.peers` — `tests/test_acp.py:94-104`
- `test_acp.peers.make` — `tests/test_acp.py:97-100`
- `test_acp.configure` — `tests/test_acp.py:107-109`
- `test_acp.updates` — `tests/test_acp.py:112-114`
- `test_acp.test_initialize_validation_and_stdout` — `tests/test_acp.py:117-130`
- `test_acp.test_prompt_bash_stream_and_reload` — `tests/test_acp.py:133-157`
- `test_acp.test_cancel_running_command_and_continue` — `tests/test_acp.py:160-184`
- `test_acp.test_session_mcp_stdio_is_real_private_and_literal` — `tests/test_acp.py:187-218`
- `test_acp.test_image_and_embedded_context_survive_reload` — `tests/test_acp.py:221-242`
- `test_acp.test_load_replays_original_images_with_each_message` — `tests/test_acp.py:245-262`
- `test_acp.test_load_refreshes_only_session_mcp_names` — `tests/test_acp.py:265-286`
- `test_acp.test_load_replays_a_history_longer_than_the_output_queue` — `tests/test_acp.py:289-305`
- `test_acp.test_prompt_rejects_bad_content_and_load_rejects_traversal` — `tests/test_acp.py:308-322`
- `test_acp.test_cancel_model_wait_and_stream_then_continue` — `tests/test_acp.py:325-356`
- `test_acp.test_cancel_model_wait_and_stream_then_continue.streaming` — `tests/test_acp.py:331-338`
- `test_acp.test_eof_during_a_command_stops_it` — `tests/test_acp.py:359-371`
- `test_acp.test_two_prompts_run_concurrently_with_distinct_cwds_and_mcp` — `tests/test_acp.py:374-409`
- `test_acp.test_two_prompts_run_concurrently_with_distinct_cwds_and_mcp.first` — `tests/test_acp.py:379-381`
- `test_acp.test_bad_json_notifications_and_large_frame` — `tests/test_acp.py:412-427`
- `test_acp.test_cancel_while_waiting_for_model_response` — `tests/test_acp.py:430-452`
- `test_acp.test_cancel_while_waiting_for_model_response.wait` — `tests/test_acp.py:433-436`
- `test_acp.test_a_client_that_does_not_read_stdout_cannot_hold_the_agent_open` — `tests/test_acp.py:455-472`
- `test_acp.test_a_prompt_another_process_took_first_is_reported_as_not_sent` — `tests/test_acp.py:475-515`
- `test_acp.test_a_prompt_another_process_took_first_is_reported_as_not_sent.ask` — `tests/test_acp.py:483-489`
- `test_acp.test_a_sender_waiting_for_room_is_released_when_the_client_stops_reading` — `tests/test_acp.py:518-535`
- `test_acp.test_retry_notice_separates_repeated_partial_text_without_echoing_errors` — `tests/test_acp.py:539-551`

## test_acp_mcp.py（`tests/test_acp_mcp.py`，264 行）

- `test_acp_mcp` — 模块（`tests/test_acp_mcp.py:1-264`）
- `test_acp_mcp.pytestmark` — `tests/test_acp_mcp.py:17-17`
- `test_acp_mcp.http_server` — `tests/test_acp_mcp.py:21-68`
- `test_acp_mcp.remote` — `tests/test_acp_mcp.py:71-72`
- `test_acp_mcp.test_two_sessions_same_name_http_auth_and_session_ids_are_isolated` — `tests/test_acp_mcp.py:75-104`
- `test_acp_mcp.test_rebinding_changes_endpoint_and_removed_name_never_falls_back` — `tests/test_acp_mcp.py:107-123`
- `test_acp_mcp.test_connection_errors_do_not_echo_host_secrets` — `tests/test_acp_mcp.py:126-134`
- `test_acp_mcp.test_cancel_stops_a_blocked_http_request_before_returning` — `tests/test_acp_mcp.py:137-158`
- `test_acp_mcp.test_stdio_processes_are_reaped_and_owner_cannot_be_stolen` — `tests/test_acp_mcp.py:161-188`
- `test_acp_mcp.test_invalid_configs_are_rejected_without_echoing_values` — `tests/test_acp_mcp.py:199-201`
- `test_acp_mcp.test_global_collisions_and_invalid_binding_fail_closed` — `tests/test_acp_mcp.py:204-212`
- `test_acp_mcp.test_missing_binding_fails_closed_and_can_be_reconnected` — `tests/test_acp_mcp.py:215-228`
- `test_acp_mcp.test_multiline_env_is_literal_but_header_injection_is_rejected` — `tests/test_acp_mcp.py:231-239`
- `test_acp_mcp.test_failed_broker_setup_releases_lease_and_private_socket` — `tests/test_acp_mcp.py:242-264`
- `test_acp_mcp.test_failed_broker_setup_releases_lease_and_private_socket.record` — `tests/test_acp_mcp.py:247-250`
- `test_acp_mcp.test_failed_broker_setup_releases_lease_and_private_socket.fail_marker` — `tests/test_acp_mcp.py:252-255`

## test_aimlapi.py（`tests/test_aimlapi.py`，92 行）

- `test_aimlapi` — 模块（`tests/test_aimlapi.py:1-92`）
- `test_aimlapi.KEY` — `tests/test_aimlapi.py:15-15`
- `test_aimlapi.no_aimlapi_key` — `tests/test_aimlapi.py:19-20`
- `test_aimlapi.login` — `tests/test_aimlapi.py:23-25`
- `test_aimlapi.new_config` — `tests/test_aimlapi.py:28-29`
- `test_aimlapi.test_login_aimlapi_saves_key_and_uses_chat_endpoint_without_changing_default_login` — `tests/test_aimlapi.py:32-46`
- `test_aimlapi.test_login_aimlapi_keeps_existing_default_unless_default_flag_is_passed` — `tests/test_aimlapi.py:49-58`
- `test_aimlapi.test_aimlapi_is_listed_next_to_openrouter_in_presets` — `tests/test_aimlapi.py:61-78`
- `test_aimlapi.test_aimlapi_sends_bearer_key_to_chat_completions` — `tests/test_aimlapi.py:81-92`

## test_anthropic_images.py（`tests/test_anthropic_images.py`，253 行）

- `test_anthropic_images` — 模块（`tests/test_anthropic_images.py:1-253`）
- `test_anthropic_images.PNG` — `tests/test_anthropic_images.py:20-20`
- `test_anthropic_images.JPEG` — `tests/test_anthropic_images.py:22-22`
- `test_anthropic_images.GIF` — `tests/test_anthropic_images.py:27-27`
- `test_anthropic_images.WEBP` — `tests/test_anthropic_images.py:29-29`
- `test_anthropic_images.MISSING_SOURCE` — `tests/test_anthropic_images.py:31-31`
- `test_anthropic_images.messages` — `tests/test_anthropic_images.py:34-39`
- `test_anthropic_images.blocks` — `tests/test_anthropic_images.py:42-48`
- `test_anthropic_images.params` — `tests/test_anthropic_images.py:51-54`
- `test_anthropic_images.test_path_images_are_sniffed_and_materialized_without_editing_items` — `tests/test_anthropic_images.py:63-74`
- `test_anthropic_images.test_malformed_sources_are_converted_or_replaced` — `tests/test_anthropic_images.py:83-96`
- `test_anthropic_images.test_unusable_paths_become_explanatory_text` — `tests/test_anthropic_images.py:104-116`
- `test_anthropic_images.test_unreadable_image_is_a_note_not_an_exception` — `tests/test_anthropic_images.py:119-126`
- `test_anthropic_images.test_unreadable_image_is_a_note_not_an_exception.denied` — `tests/test_anthropic_images.py:122-123`
- `test_anthropic_images.test_native_sources_and_unrelated_blocks_are_unchanged` — `tests/test_anthropic_images.py:133-145`
- `test_anthropic_images.test_native_sources_and_unrelated_blocks_are_unchanged.no_reads` — `tests/test_anthropic_images.py:141-142`
- `test_anthropic_images.test_strict_gateway_accepts_snapshots_without_embedding_bytes_in_history` — `tests/test_anthropic_images.py:151-197`
- `test_anthropic_images.test_strict_gateway_accepts_snapshots_without_embedding_bytes_in_history.strict` — `tests/test_anthropic_images.py:161-165`
- `test_anthropic_images.test_image_rejection_is_stripped_and_retried` — `tests/test_anthropic_images.py:202-224`
- `test_anthropic_images.test_recovery_does_not_loop_or_strip_images_for_unrelated_422` — `tests/test_anthropic_images.py:229-249`
- `test_anthropic_images.test_providers_stay_python39_compatible` — `tests/test_anthropic_images.py:252-253`

## test_api_redirects.py（`tests/test_api_redirects.py`，83 行）

- `test_api_redirects` — 模块（`tests/test_api_redirects.py:1-83`）
- `test_api_redirects.api` — `tests/test_api_redirects.py:15-40`
- `test_api_redirects.test_api_requests_require_the_final_url` — `tests/test_api_redirects.py:45-68`
- `test_api_redirects.test_api_requests_require_the_final_url.send` — `tests/test_api_redirects.py:49-54`
- `test_api_redirects.test_anthropic_transport_stops_at_redirects` — `tests/test_api_redirects.py:71-78`
- `test_api_redirects.test_anthropic_remote_transport_uses_the_same_policy` — `tests/test_api_redirects.py:81-83`

## test_asked_count.py（`tests/test_asked_count.py`，85 行）

- `test_asked_count` — 模块（`tests/test_asked_count.py:1-85`）
- `test_asked_count.append_journal` — `tests/test_asked_count.py:7-11`
- `test_asked_count.timeline_count` — `tests/test_asked_count.py:14-15`
- `test_asked_count.test_asked_count_matches_timeline_across_journal_edges` — `tests/test_asked_count.py:18-39`
- `test_asked_count.test_asked_count_matches_timeline_for_empty_missing_and_malformed_journals` — `tests/test_asked_count.py:42-62`
- `test_asked_count.test_controller_asked_count_matches_asked_list_and_skips_the_timeline` — `tests/test_asked_count.py:65-85`

## test_auth.py（`tests/test_auth.py`，245 行）

- `test_auth` — 模块（`tests/test_auth.py:1-245`）
- `test_auth.fake_auth` — `tests/test_auth.py:19-23`
- `test_auth.browser` — `tests/test_auth.py:26-44`
- `test_auth.browser.open_browser` — `tests/test_auth.py:28-43`
- `test_auth.test_first_sign_in_registers_and_stores_credentials_privately` — `tests/test_auth.py:47-70`
- `test_auth.test_callback_page_does_not_claim_success_before_login_is_saved` — `tests/test_auth.py:74-92`
- `test_auth.test_callback_page_does_not_claim_success_before_login_is_saved.fail` — `tests/test_auth.py:78-79`
- `test_auth.test_wrong_state_is_ignored_and_the_real_callback_still_completes` — `tests/test_auth.py:95-103`
- `test_auth.test_wrong_state_is_ignored_and_the_real_callback_still_completes.open_browser` — `tests/test_auth.py:99-101`
- `test_auth.test_registration_without_issued_client_id_is_incomplete` — `tests/test_auth.py:106-109`
- `test_auth.test_later_sign_in_reuses_the_issued_client_id` — `tests/test_auth.py:112-121`
- `test_auth.test_nonce_mismatch_is_rejected` — `tests/test_auth.py:124-133`
- `test_auth.test_nonce_mismatch_is_rejected.post_form` — `tests/test_auth.py:127-129`
- `test_auth.test_grant_without_plan_scope_disables_plan_usage` — `tests/test_auth.py:136-143`
- `test_auth.test_refresh_rotates_tokens_without_sending_scope` — `tests/test_auth.py:146-154`
- `test_auth.test_terminal_refresh_error_clears_tokens_but_keeps_the_registration` — `tests/test_auth.py:157-164`
- `test_auth.test_logout_revokes_the_refresh_token` — `tests/test_auth.py:167-174`
- `test_auth.test_list_models_shows_only_listed_plan_models_and_reads_api_key_lists` — `tests/test_auth.py:177-181`
- `test_auth.test_a_chatgpt_sign_in_is_never_sent_to_another_address_or_over_a_named_key` — `tests/test_auth.py:184-195`
- `test_auth.test_the_home_is_private_to_its_owner_even_if_an_older_version_left_it_open` — `tests/test_auth.py:198-210`
- `test_auth.test_store_write_private_uses_distinct_temp_files_across_threads` — `tests/test_auth.py:213-245`
- `test_auth.test_store_write_private_uses_distinct_temp_files_across_threads.synced_replace` — `tests/test_auth.py:223-227`
- `test_auth.test_store_write_private_uses_distinct_temp_files_across_threads.worker` — `tests/test_auth.py:231-235`

## test_azure.py（`tests/test_azure.py`，118 行）

- `test_azure` — 模块（`tests/test_azure.py:1-118`）
- `test_azure.KEY` — `tests/test_azure.py:17-17`
- `test_azure.no_azure_keys` — `tests/test_azure.py:21-23`
- `test_azure.login` — `tests/test_azure.py:26-28`
- `test_azure.new_config` — `tests/test_azure.py:31-32`
- `test_azure.test_login_azure_names_the_resource_and_the_deployment_the_model_is_called_by` — `tests/test_azure.py:35-43`
- `test_azure.test_claude_in_foundry_offers_a_deployment_named_for_the_model` — `tests/test_azure.py:46-51`
- `test_azure.test_no_key_is_saved_without_a_resource_name_that_stays_on_azures_host` — `tests/test_azure.py:55-59`
- `test_azure.test_an_azure_connection_is_named_for_its_service_and_openais_own_address_is_still_openai` — `tests/test_azure.py:62-71`
- `test_azure.test_the_page_asks_for_the_resource_and_the_deployment_and_refuses_an_address_left_open` — `tests/test_azure.py:74-86`
- `test_azure.test_a_key_saved_for_azure_without_its_resource_is_refused_before_anything_is_written` — `tests/test_azure.py:89-91`
- `test_azure.test_azure_openai_gets_the_key_as_a_bearer_token_over_http_and_the_deployment_name` — `tests/test_azure.py:94-105`
- `test_azure.test_claude_in_foundry_gets_the_key_as_x_api_key_at_the_anthropic_path` — `tests/test_azure.py:108-118`

## test_bedrock.py（`tests/test_bedrock.py`，118 行）

- `test_bedrock` — 模块（`tests/test_bedrock.py:1-118`）
- `test_bedrock.KEY` — `tests/test_bedrock.py:16-16`
- `test_bedrock.no_aws_region` — `tests/test_bedrock.py:20-22`
- `test_bedrock.login` — `tests/test_bedrock.py:25-27`
- `test_bedrock.new_config` — `tests/test_bedrock.py:30-31`
- `test_bedrock.test_login_bedrock_saves_the_key_and_reaches_claude_in_the_region_named` — `tests/test_bedrock.py:34-42`
- `test_bedrock.test_the_region_comes_from_the_aws_tools_setting_and_a_wrong_one_saves_nothing` — `tests/test_bedrock.py:45-59`
- `test_bedrock.test_a_bedrock_connection_is_named_for_its_service_in_any_region_and_only_on_amazons_host` — `tests/test_bedrock.py:62-74`
- `test_bedrock.test_the_page_offers_bedrock_with_a_region_and_refuses_an_address_left_unfilled` — `tests/test_bedrock.py:77-89`
- `test_bedrock.test_claude_on_bedrock_gets_the_key_as_the_anthropic_sdk_sends_it_and_the_model_id_verbatim` — `tests/test_bedrock.py:92-103`
- `test_bedrock.test_gpt_oss_on_bedrock_gets_the_key_as_a_bearer_token_and_the_model_id_with_its_colon` — `tests/test_bedrock.py:106-118`

## test_brand_assets.py（`tests/test_brand_assets.py`，131 行）

- `test_brand_assets` — 模块（`tests/test_brand_assets.py:1-131`）
- `test_brand_assets.ROOT` — `tests/test_brand_assets.py:13-13`
- `test_brand_assets.NS` — `tests/test_brand_assets.py:14-14`
- `test_brand_assets.PALETTE` — `tests/test_brand_assets.py:15-15`
- `test_brand_assets.svg` — `tests/test_brand_assets.py:19-20`
- `test_brand_assets.colors` — `tests/test_brand_assets.py:23-24`
- `test_brand_assets.test_signature_and_original_spectrum_match_in_both_themes_and_readme` — `tests/test_brand_assets.py:27-48`
- `test_brand_assets.test_desktop_rasters_are_current_and_have_the_expected_canvas` — `tests/test_brand_assets.py:51-62`
- `test_brand_assets.tiff_pages` — `tests/test_brand_assets.py:65-84`
- `test_brand_assets.tiff_pages.read` — `tests/test_brand_assets.py:69-70`
- `test_brand_assets.test_disk_image_background_is_current_and_fills_the_window_at_both_densities` — `tests/test_brand_assets.py:87-99`
- `test_brand_assets.test_desktop_packages_use_the_current_icons` — `tests/test_brand_assets.py:102-106`
- `test_brand_assets.test_web_serves_the_same_brand_assets_that_ship_on_disk` — `tests/test_brand_assets.py:109-113`
- `test_brand_assets.test_readme_references_both_updated_headers_with_a_shared_cache_version` — `tests/test_brand_assets.py:116-124`
- `test_brand_assets.test_readme_shows_the_benchmark_chart_after_the_title` — `tests/test_brand_assets.py:127-131`

## test_browser_driver.py（`tests/test_browser_driver.py`，163 行）

- `test_browser_driver` — 模块（`tests/test_browser_driver.py:1-163`）
- `test_browser_driver.test_browser_connects` — `tests/test_browser_driver.py:13-22`
- `test_browser_driver.test_initialization_failures_close_browser_and_remove_profile` — `tests/test_browser_driver.py:26-52`
- `test_browser_driver.test_initialization_failures_close_browser_and_remove_profile.connect` — `tests/test_browser_driver.py:34-37`
- `test_browser_driver.test_initialization_failures_close_browser_and_remove_profile.call` — `tests/test_browser_driver.py:39-41`
- `test_browser_driver.test_driver_creates_one_blank_tab_without_waiting_for_a_startup_window` — `tests/test_browser_driver.py:55-68`
- `test_browser_driver.test_first_navigation_is_not_replayed` — `tests/test_browser_driver.py:72-100`
- `test_browser_driver.test_navigation_error_is_reported_before_waiting_for_the_app` — `tests/test_browser_driver.py:103-109`
- `test_browser_driver.test_noisy_chrome_cannot_block_before_publishing_its_port` — `tests/test_browser_driver.py:112-129`
- `test_browser_driver.test_noisy_chrome_cannot_block_before_publishing_its_port.noisy_process` — `tests/test_browser_driver.py:118-119`
- `test_browser_driver.test_noisy_chrome_cannot_block_before_publishing_its_port.wait_for_exit` — `tests/test_browser_driver.py:121-124`
- `test_browser_driver.test_cdp_timeout_names_method_without_retrying_or_capturing_on_broken_connection` — `tests/test_browser_driver.py:132-144`
- `test_browser_driver.test_pointer_rechecks_after_hover_without_replaying_the_click` — `tests/test_browser_driver.py:147-163`

## test_browser_harness.py（`tests/test_browser_harness.py`，33 行）

- `test_browser_harness` — 模块（`tests/test_browser_harness.py:1-33`）
- `test_browser_harness.chrome_page` — `tests/test_browser_harness.py:10-10`
- `test_browser_harness.test_required_browser_rejects_missing_chrome` — `tests/test_browser_harness.py:13-17`
- `test_browser_harness.test_browser_failure_artifacts_keep_structure_without_field_values` — `tests/test_browser_harness.py:20-33`

## test_cache_keepalive.py（`tests/test_cache_keepalive.py`，240 行）

- `test_cache_keepalive` — 模块（`tests/test_cache_keepalive.py:1-240`）
- `test_cache_keepalive.PRICES` — `tests/test_cache_keepalive.py:14-14`
- `test_cache_keepalive.claude` — `tests/test_cache_keepalive.py:17-20`
- `test_cache_keepalive.journal` — `tests/test_cache_keepalive.py:23-25`
- `test_cache_keepalive.run` — `tests/test_cache_keepalive.py:28-35`
- `test_cache_keepalive.same_but_for_the_reply` — `tests/test_cache_keepalive.py:38-39`
- `test_cache_keepalive.test_a_long_command_keeps_the_cache_warm_with_the_last_request_and_no_reply` — `tests/test_cache_keepalive.py:42-57`
- `test_cache_keepalive.test_no_keepalive_for_a_short_command_or_when_turned_off` — `tests/test_cache_keepalive.py:60-68`
- `test_cache_keepalive.test_a_prompt_too_short_to_be_cached_is_not_refreshed_and_not_counted_as_a_miss` — `tests/test_cache_keepalive.py:71-89`
- `test_cache_keepalive.test_a_prompt_too_short_to_be_cached_is_not_refreshed_and_not_counted_as_a_miss.grown` — `tests/test_cache_keepalive.py:78-80`
- `test_cache_keepalive.test_a_provider_without_explicit_cache_lifetimes_is_left_alone` — `tests/test_cache_keepalive.py:92-99`
- `test_cache_keepalive.test_refusal_disables_refresh_without_generating_a_token` — `tests/test_cache_keepalive.py:102-112`
- `test_cache_keepalive.test_a_miss_or_partial_rewrite_stops_refreshing` — `tests/test_cache_keepalive.py:116-127`
- `test_cache_keepalive.test_stop_when_another_read_would_cost_more_than_the_savings` — `tests/test_cache_keepalive.py:130-136`
- `test_cache_keepalive.test_a_failed_keepalive_never_fails_the_command` — `tests/test_cache_keepalive.py:139-150`
- `test_cache_keepalive.test_the_timeout_still_kills_a_command_that_is_being_kept_warm` — `tests/test_cache_keepalive.py:153-157`
- `test_cache_keepalive.test_default_interval_counts_generation_time` — `tests/test_cache_keepalive.py:161-178`
- `test_cache_keepalive.test_no_refresh_when_price_unknown_or_limit_reached` — `tests/test_cache_keepalive.py:183-185`
- `test_cache_keepalive.test_stop_refreshing_as_soon_as_cost_limit_reached` — `tests/test_cache_keepalive.py:188-191`
- `test_cache_keepalive.test_stalled_refresh_does_not_hold_up_command` — `tests/test_cache_keepalive.py:195-230`
- `test_cache_keepalive.test_stalled_refresh_does_not_hold_up_command.stall` — `tests/test_cache_keepalive.py:205-215`
- `test_cache_keepalive.test_user_can_disable_keepalives_for_new_sessions` — `tests/test_cache_keepalive.py:233-240`

## test_calltrace.py（`tests/test_calltrace.py`，122 行）

- `test_calltrace` — 模块（`tests/test_calltrace.py:1-122`）
- `test_calltrace.reply` — `tests/test_calltrace.py:15-19`
- `test_calltrace.test_requests_are_rebuilt_exactly_failures_kept_and_edits_name_what_they_cut` — `tests/test_calltrace.py:22-68`
- `test_calltrace.test_the_trace_command_lists_rebuilds_and_verifies` — `tests/test_calltrace.py:71-90`
- `test_calltrace.test_removing_a_session_removes_its_trace` — `tests/test_calltrace.py:93-98`
- `test_calltrace.test_removing_a_session_that_is_running_elsewhere_is_refused` — `tests/test_calltrace.py:101-112`
- `test_calltrace.test_removing_a_session_without_confirmation_keeps_it` — `tests/test_calltrace.py:115-122`

## test_catalog_auto_sync.py（`tests/test_catalog_auto_sync.py`，162 行）

- `test_catalog_auto_sync` — 模块（`tests/test_catalog_auto_sync.py:1-162`）
- `test_catalog_auto_sync.listing` — `tests/test_catalog_auto_sync.py:13-15`
- `test_catalog_auto_sync.CATALOG` — `tests/test_catalog_auto_sync.py:19-19`
- `test_catalog_auto_sync.catalog` — `tests/test_catalog_auto_sync.py:33-48`
- `test_catalog_auto_sync.catalog.get_json` — `tests/test_catalog_auto_sync.py:36-42`
- `test_catalog_auto_sync.run_sync` — `tests/test_catalog_auto_sync.py:51-55`
- `test_catalog_auto_sync.test_the_makers_own_price_wins_over_resellers_and_the_common_price_where_there_is_no_maker` — `tests/test_catalog_auto_sync.py:58-66`
- `test_catalog_auto_sync.test_a_start_syncs_the_catalog_and_prices_a_model_this_release_does_not_know` — `tests/test_catalog_auto_sync.py:69-77`
- `test_catalog_auto_sync.test_a_fresh_copy_is_not_read_again_and_a_days_old_one_is` — `tests/test_catalog_auto_sync.py:80-86`
- `test_catalog_auto_sync.test_a_failed_sync_is_silent_and_waits_an_hour` — `tests/test_catalog_auto_sync.py:89-97`
- `test_catalog_auto_sync.test_no_catalog_address_turns_it_off` — `tests/test_catalog_auto_sync.py:100-102`
- `test_catalog_auto_sync.test_a_services_model_list_keeps_what_the_catalog_gave` — `tests/test_catalog_auto_sync.py:105-111`
- `test_catalog_auto_sync.test_opening_a_session_reuses_the_catalog_until_the_file_changes` — `tests/test_catalog_auto_sync.py:114-148`
- `test_catalog_auto_sync.test_opening_a_session_reuses_the_catalog_until_the_file_changes.catalog` — `tests/test_catalog_auto_sync.py:120-122`
- `test_catalog_auto_sync.test_opening_a_session_reuses_the_catalog_until_the_file_changes.watch` — `tests/test_catalog_auto_sync.py:127-130`
- `test_catalog_auto_sync.test_failed_model_list_write_cannot_change_the_cached_catalog` — `tests/test_catalog_auto_sync.py:151-162`
- `test_catalog_auto_sync.test_failed_model_list_write_cannot_change_the_cached_catalog.fail` — `tests/test_catalog_auto_sync.py:155-156`

## test_chat_images.py（`tests/test_chat_images.py`，299 行）

- `test_chat_images` — 模块（`tests/test_chat_images.py:1-299`）
- `test_chat_images.DATA` — `tests/test_chat_images.py:17-17`
- `test_chat_images.URL` — `tests/test_chat_images.py:18-18`
- `test_chat_images.NATIVE` — `tests/test_chat_images.py:19-19`
- `test_chat_images.MISSING_URL` — `tests/test_chat_images.py:20-20`
- `test_chat_images.UNAVAILABLE` — `tests/test_chat_images.py:21-21`
- `test_chat_images.FORMS` — `tests/test_chat_images.py:22-22`
- `test_chat_images.messages` — `tests/test_chat_images.py:34-35`
- `test_chat_images.parts` — `tests/test_chat_images.py:38-39`
- `test_chat_images.body` — `tests/test_chat_images.py:42-44`
- `test_chat_images.edit_command` — `tests/test_chat_images.py:47-51`
- `test_chat_images.journal` — `tests/test_chat_images.py:54-55`
- `test_chat_images.test_image_shapes_are_normalized_only_on_the_wire` — `tests/test_chat_images.py:59-64`
- `test_chat_images.test_responses_text_parts_are_normalized_on_the_wire` — `tests/test_chat_images.py:67-74`
- `test_chat_images.test_native_images_keep_urls_bytes_details_and_cache_markers` — `tests/test_chat_images.py:81-84`
- `test_chat_images.test_repaired_images_keep_detail_and_cache_control` — `tests/test_chat_images.py:92-98`
- `test_chat_images.test_unusable_images_become_text_without_changing_original_items` — `tests/test_chat_images.py:113-118`
- `test_chat_images.test_only_content_images_are_changed` — `tests/test_chat_images.py:121-130`
- `test_chat_images.test_openrouter_cache_marking_follows_normalization_without_changing_items` — `tests/test_chat_images.py:133-138`
- `test_chat_images.test_strict_gateway_accepts_images_and_continue_after_restart` — `tests/test_chat_images.py:143-181`
- `test_chat_images.test_strict_gateway_accepts_images_and_continue_after_restart.strict` — `tests/test_chat_images.py:146-152`
- `test_chat_images.test_rejected_image_data_is_removed_even_when_transcript_uses_another_shape` — `tests/test_chat_images.py:185-201`
- `test_chat_images.test_422_content_schema_rejection_reverts_only_a_pending_edit` — `tests/test_chat_images.py:208-231`
- `test_chat_images.test_422_missing_tool_call_id_restores_last_accepted_transcript` — `tests/test_chat_images.py:234-250`
- `test_chat_images.test_422_recovery_is_bounded_and_unrelated_errors_do_not_revert` — `tests/test_chat_images.py:261-274`
- `test_chat_images.test_a_schema_error_naming_image_url_is_not_an_image_rejection` — `tests/test_chat_images.py:277-294`
- `test_chat_images.test_runtime_changes_stay_python39_compatible` — `tests/test_chat_images.py:297-299`

## test_ci.py（`tests/test_ci.py`，475 行）

- `test_ci` — 模块（`tests/test_ci.py:1-475`）
- `test_ci.ROOT` — `tests/test_ci.py:16-16`
- `test_ci.ci` — `tests/test_ci.py:17-17`
- `test_ci.BASE` — `tests/test_ci.py:18-18`
- `test_ci.test_documentation_allowlist` — `tests/test_ci.py:26-27`
- `test_ci.test_unknown_and_executable_paths_require_full_checks` — `tests/test_ci.py:36-37`
- `test_ci.route` — `tests/test_ci.py:40-42`
- `test_ci.test_docs_only_changes_skip_heavy_checks_but_mixed_changes_do_not` — `tests/test_ci.py:46-53`
- `test_ci.test_release_and_unknown_callers_always_run_full_checks` — `tests/test_ci.py:64-65`
- `test_ci.test_missing_or_untrusted_diff_bases_fall_back_to_full_checks` — `tests/test_ci.py:69-70`
- `test_ci.test_diff_errors_fall_back_to_full_checks` — `tests/test_ci.py:73-76`
- `test_ci.test_diff_errors_fall_back_to_full_checks.unavailable` — `tests/test_ci.py:74-75`
- `test_ci.test_real_git_diff_includes_deleted_sources_when_renamed_into_docs` — `tests/test_ci.py:79-95`
- `test_ci.test_real_git_diff_includes_deleted_sources_when_renamed_into_docs.git` — `tests/test_ci.py:80-81`
- `test_ci.results` — `tests/test_ci.py:98-101`
- `test_ci.test_complete_checks_pass_and_documented_skips_are_accepted` — `tests/test_ci.py:104-110`
- `test_ci.test_full_ci_fails_closed_for_every_incomplete_check` — `tests/test_ci.py:115-118`
- `test_ci.test_documentation_routing_cannot_hide_a_failed_job` — `tests/test_ci.py:122-125`
- `test_ci.test_missing_scope_output_never_passes` — `tests/test_ci.py:129-130`
- `test_ci.test_result_gate_rejects_missing_or_unaccounted_checks` — `tests/test_ci.py:133-139`
- `test_ci.test_gate_and_workflow_account_for_the_same_jobs` — `tests/test_ci.py:142-145`
- `test_ci.test_invalid_shards_are_usage_errors` — `tests/test_ci.py:149-151`
- `test_ci.test_shard_numbers_are_one_based` — `tests/test_ci.py:154-156`
- `test_ci.test_core_and_browser_jobs_dump_thread_stacks_when_a_test_stalls` — `tests/test_ci.py:159-163`
- `test_ci.test_browser_factories_use_the_shared_binary_dependency` — `tests/test_ci.py:166-176`
- `test_ci.test_aliased_and_nested_browser_fixtures_are_selected_without_starting_chrome` — `tests/test_ci.py:179-205`
- `test_ci.test_shared_binary_fixture_preserves_missing_browser_skips` — `tests/test_ci.py:209-216`
- `test_ci.test_real_collection_partitions_every_test_once_including_custom_browser_fixtures` — `tests/test_ci.py:219-244`
- `test_ci.test_real_collection_partitions_every_test_once_including_custom_browser_fixtures.collect` — `tests/test_ci.py:220-225`
- `test_ci.test_parallel_shard_runner_passes_all_shards_and_reports_failures` — `tests/test_ci.py:247-276`
- `test_ci.UNSTABLE` — `tests/test_ci.py:279-279`
- `test_ci.retry` — `tests/test_ci.py:291-298`
- `test_ci.test_a_few_failed_tests_run_once_more_and_a_pass_is_reported_not_hidden` — `tests/test_ci.py:301-311`
- `test_ci.test_a_test_that_fails_twice_fails_the_job` — `tests/test_ci.py:314-318`
- `test_ci.test_many_failures_are_a_real_break_and_are_not_run_again` — `tests/test_ci.py:321-325`
- `test_ci.test_only_failed_tests_are_run_again_not_usage_errors_or_passing_runs` — `tests/test_ci.py:328-333`
- `test_ci.test_shards_running_together_each_repeat_their_own_failed_test` — `tests/test_ci.py:336-343`
- `test_ci.test_core_and_browser_suites_repeat_failed_tests_but_the_browser_health_check_does_not` — `tests/test_ci.py:346-354`
- `test_ci.test_core_job_uses_in_runner_parallel_shards` — `tests/test_ci.py:357-360`
- `test_ci.test_result_entrypoint_sets_exit_status_and_writes_the_job_summary` — `tests/test_ci.py:364-375`
- `test_ci.chrome_bundle` — `tests/test_ci.py:378-388`
- `test_ci.test_prepare_chrome_restores_app_bundle_and_preserves_resources_and_source` — `tests/test_ci.py:391-398`
- `test_ci.test_prepare_chrome_leaves_native_paths_unchanged` — `tests/test_ci.py:402-406`
- `test_ci.test_prepare_chrome_rejects_missing_or_malformed_macos_bundles` — `tests/test_ci.py:409-415`
- `test_ci.test_chrome_entrypoint_exports_prepared_path_before_browser_health_check` — `tests/test_ci.py:418-432`
- `test_ci.test_windows_ci_requires_preinstalled_chrome_before_browser_checks` — `tests/test_ci.py:436-451`
- `test_ci.test_only_non_windows_browser_jobs_download_chrome_for_testing` — `tests/test_ci.py:454-459`
- `test_ci.test_windows_chrome_entrypoint_does_not_need_a_download` — `tests/test_ci.py:462-475`

## test_compaction.py（`tests/test_compaction.py`，715 行）

- `test_compaction` — 模块（`tests/test_compaction.py:1-715`）
- `test_compaction.user` — `tests/test_compaction.py:16-17`
- `test_compaction.history` — `tests/test_compaction.py:20-23`
- `test_compaction.agent` — `tests/test_compaction.py:26-39`
- `test_compaction.test_summary_and_continuation_use_current_provider_and_preserve_tail` — `tests/test_compaction.py:43-74`
- `test_compaction.test_anthropic_continues_after_compaction_without_stale_thinking` — `tests/test_compaction.py:77-104`
- `test_compaction.test_anthropic_continues_after_compaction_without_stale_thinking.respond` — `tests/test_compaction.py:78-83`
- `test_compaction.test_recover_compacted_tail_once_across_three_messages` — `tests/test_compaction.py:108-143`
- `test_compaction.test_recover_compacted_tail_once_across_three_messages.respond` — `tests/test_compaction.py:121-130`
- `test_compaction.test_compaction_changes_only_old_responses_reasoning_not_tool_history` — `tests/test_compaction.py:146-163`
- `test_compaction.test_failed_repair_keeps_images_and_skips_only_the_same_summary_on_resume` — `tests/test_compaction.py:167-202`
- `test_compaction.test_failed_repair_keeps_images_and_skips_only_the_same_summary_on_resume.reject` — `tests/test_compaction.py:174-182`
- `test_compaction.test_failed_repair_keeps_images_and_skips_only_the_same_summary_on_resume.reply` — `tests/test_compaction.py:195-197`
- `test_compaction.test_rejected_compaction_restores_history_and_stops_before_paying_again` — `tests/test_compaction.py:206-235`
- `test_compaction.test_rejected_compaction_restores_history_and_stops_before_paying_again.respond` — `tests/test_compaction.py:214-222`
- `test_compaction.test_rejected_compaction_does_not_promote_a_pending_manual_edit` — `tests/test_compaction.py:238-252`
- `test_compaction.test_rejected_compaction_does_not_promote_a_pending_manual_edit.respond` — `tests/test_compaction.py:244-247`
- `test_compaction.test_accepted_continuation_allows_compaction_again_after_progress` — `tests/test_compaction.py:255-272`
- `test_compaction.test_accepted_continuation_allows_compaction_again_after_progress.respond` — `tests/test_compaction.py:259-268`
- `test_compaction.test_disabled_keeps_existing_behavior` — `tests/test_compaction.py:275-288`
- `test_compaction.test_defaults_and_thresholds` — `tests/test_compaction.py:291-302`
- `test_compaction.test_invalid_settings` — `tests/test_compaction.py:310-312`
- `test_compaction.test_split_keeps_tool_pairs_and_native_reasoning` — `tests/test_compaction.py:316-336`
- `test_compaction.test_split_and_rolling_summary` — `tests/test_compaction.py:340-362`
- `test_compaction.test_failed_summary_keeps_original_context_and_settings` — `tests/test_compaction.py:366-393`
- `test_compaction.test_failed_summary_keeps_original_context_and_settings.respond` — `tests/test_compaction.py:372-381`
- `test_compaction.test_usage_checkpoint_rejects_edits_and_model_switches` — `tests/test_compaction.py:396-407`
- `test_compaction.test_concurrent_transcript_edit_wins` — `tests/test_compaction.py:410-419`
- `test_compaction.test_concurrent_transcript_edit_wins.respond` — `tests/test_compaction.py:413-415`
- `test_compaction.test_runtime_stays_python39_compatible` — `tests/test_compaction.py:422-425`
- `test_compaction.test_overflow_summarizes_once_then_retries` — `tests/test_compaction.py:430-441`
- `test_compaction.test_overflow_summarizes_once_then_retries.respond` — `tests/test_compaction.py:433-438`
- `test_compaction.test_overflow_recovery_is_bounded_even_when_new_context_is_still_too_large` — `tests/test_compaction.py:444-455`
- `test_compaction.test_overflow_recovery_is_bounded_even_when_new_context_is_still_too_large.respond` — `tests/test_compaction.py:447-451`
- `test_compaction.test_no_summary_for_rate_limit_or_unsplittable_history` — `tests/test_compaction.py:458-471`
- `test_compaction.test_no_summary_for_rate_limit_or_unsplittable_history.respond` — `tests/test_compaction.py:466-468`
- `test_compaction.test_exact_threshold_does_not_trigger_and_config_survives_restart` — `tests/test_compaction.py:474-482`
- `test_compaction.test_queued_user_text_is_not_consumed_by_summary` — `tests/test_compaction.py:485-494`
- `test_compaction.test_queued_user_text_is_not_consumed_by_summary.respond` — `tests/test_compaction.py:487-491`
- `test_compaction.test_summary_cost_can_stop_the_main_request` — `tests/test_compaction.py:497-504`
- `test_compaction.test_summary_request_isolated_from_live_context_but_cancel_reaches_transport` — `tests/test_compaction.py:507-523`
- `test_compaction.test_summary_request_isolated_from_live_context_but_cancel_reaches_transport.respond` — `tests/test_compaction.py:510-520`
- `test_compaction.test_parallel_tool_calls_cannot_be_cut_between_results` — `tests/test_compaction.py:527-538`
- `test_compaction.test_compaction_notifications_survive_history_and_html_export` — `tests/test_compaction.py:541-553`
- `test_compaction.test_headless_events_and_main_request_baseline_follow_compaction` — `tests/test_compaction.py:556-577`
- `test_compaction.summarizing` — `tests/test_compaction.py:580-587`
- `test_compaction.summarizing.respond` — `tests/test_compaction.py:582-585`
- `test_compaction.test_with_summaries_off_a_fallback_waits_for_the_window_edge` — `tests/test_compaction.py:590-604`
- `test_compaction.test_fallback_needs_a_known_window_before_the_overflow` — `tests/test_compaction.py:607-611`
- `test_compaction.test_http_413_preserves_images_without_summarizing_or_retrying` — `tests/test_compaction.py:615-630`
- `test_compaction.test_fallback_summarizes_once_on_overflow_then_retries` — `tests/test_compaction.py:638-649`
- `test_compaction.test_fallback_summarizes_once_on_overflow_then_retries.respond` — `tests/test_compaction.py:641-646`
- `test_compaction.test_unknown_cost_blocks_the_next_request_and_survives_restart` — `tests/test_compaction.py:653-668`
- `test_compaction.test_unknown_cost_without_cap_allows_continuation` — `tests/test_compaction.py:671-678`
- `test_compaction.test_zero_budget_prevents_even_the_first_summary` — `tests/test_compaction.py:681-688`
- `test_compaction.test_context_stop_recovers_from_the_accepted_input` — `tests/test_compaction.py:692-715`

## test_config_schema.py（`tests/test_config_schema.py`，53 行）

- `test_config_schema` — 模块（`tests/test_config_schema.py:1-53`）
- `test_config_schema.DOCS` — `tests/test_config_schema.py:9-9`
- `test_config_schema.test_editor_schema_covers_user_and_connection_settings` — `tests/test_config_schema.py:12-22`
- `test_config_schema.test_documented_sidebar_settings_match_the_editor_and_server` — `tests/test_config_schema.py:25-36`
- `test_config_schema.test_bash_timeout_schema_matches_runtime_bounds` — `tests/test_config_schema.py:39-43`
- `test_config_schema.test_editor_schema_takes_the_answer_keys_the_terminal_takes` — `tests/test_config_schema.py:46-53`

## test_connection_checks.py（`tests/test_connection_checks.py`，147 行）

- `test_connection_checks` — 模块（`tests/test_connection_checks.py:1-147`）
- `test_connection_checks.client` — `tests/test_connection_checks.py:14-14`
- `test_connection_checks.test_save_requests_a_check_only_when_connection_details_change` — `tests/test_connection_checks.py:17-38`
- `test_connection_checks.test_check_failure_keeps_saved_config_and_never_echoes_third_party_text` — `tests/test_connection_checks.py:55-66`
- `test_connection_checks.test_check_failure_keeps_saved_config_and_never_echoes_third_party_text.fail` — `tests/test_connection_checks.py:59-60`
- `test_connection_checks.test_sdk_errors_use_only_status_or_exception_category` — `tests/test_connection_checks.py:69-85`
- `test_connection_checks.test_discovery_fetches_once_with_a_short_timeout` — `tests/test_connection_checks.py:89-114`
- `test_connection_checks.test_discovery_fetches_once_with_a_short_timeout.get_json` — `tests/test_connection_checks.py:92-94`
- `test_connection_checks.test_anthropic_discovery_does_not_retry_or_follow_pages` — `tests/test_connection_checks.py:117-141`
- `test_connection_checks.test_anthropic_discovery_does_not_retry_or_follow_pages.make_client` — `tests/test_connection_checks.py:133-135`
- `test_connection_checks.test_empty_model_list_is_not_an_authentication_failure` — `tests/test_connection_checks.py:144-147`

## test_connections.py（`tests/test_connections.py`，336 行）

- `test_connections` — 模块（`tests/test_connections.py:1-336`）
- `test_connections.client` — `tests/test_connections.py:14-14`
- `test_connections.post` — `tests/test_connections.py:17-18`
- `test_connections.state` — `tests/test_connections.py:21-24`
- `test_connections.add` — `tests/test_connections.py:27-31`
- `test_connections.test_read_only_migration_and_legacy_settings_are_preserved` — `tests/test_connections.py:34-48`
- `test_connections.test_finish_preset_preserves_newer_edits_including_fields_supplied_by_preset` — `tests/test_connections.py:51-59`
- `test_connections.test_finish_preset_rejects_replaced_or_deleted_target_before_saving_key` — `tests/test_connections.py:62-73`
- `test_connections.test_same_model_in_two_connections_is_not_ambiguous` — `tests/test_connections.py:76-91`
- `test_connections.test_profile_save_and_advanced_and_cli_default_writes_stay_in_sync` — `tests/test_connections.py:94-101`
- `test_connections.test_builtin_default_switch_restores_previously_saved_connection` — `tests/test_connections.py:104-112`
- `test_connections.test_delete_requires_nondefault_and_keeps_shared_keys_and_sessions` — `tests/test_connections.py:115-124`
- `test_connections.test_invalid_profiles_do_not_modify_config_or_credentials` — `tests/test_connections.py:137-141`
- `test_connections.test_explicit_discovery_uses_selected_saved_connection_not_active_gateway` — `tests/test_connections.py:144-154`
- `test_connections.test_discovery_errors_do_not_echo_secret_response_content` — `tests/test_connections.py:157-165`
- `test_connections.test_discovery_errors_do_not_echo_secret_response_content.fail` — `tests/test_connections.py:159-160`
- `test_connections.test_model_options_apply_to_new_sessions_and_switch_without_sticky_limits` — `tests/test_connections.py:168-184`
- `test_connections.test_existing_session_gateway_and_discovery_cache_are_not_global` — `tests/test_connections.py:187-197`
- `test_connections.test_discovery_does_not_send_chatgpt_token_to_custom_or_api_key_connection` — `tests/test_connections.py:200-211`
- `test_connections.test_credential_source_environment_precedes_saved_and_remove_only_removes_saved` — `tests/test_connections.py:214-221`
- `test_connections.test_selecting_model_in_old_connection_does_not_overwrite_new_default` — `tests/test_connections.py:224-233`
- `test_connections.test_current_snapshot_does_not_update_default_after_same_profile_endpoint_changes` — `tests/test_connections.py:236-245`
- `test_connections.test_legacy_profile_activation_sets_explicit_provider` — `tests/test_connections.py:248-253`
- `test_connections.test_builtin_account_action_reuses_ui_saved_api_key_profile` — `tests/test_connections.py:256-262`
- `test_connections.test_key_failure_prevents_config_mutation_and_config_failure_is_explicit` — `tests/test_connections.py:265-278`
- `test_connections.test_key_failure_prevents_config_mutation_and_config_failure_is_explicit.fail` — `tests/test_connections.py:266-267`
- `test_connections.test_official_endpoint_status_uses_selected_key_variable_not_builtin_row` — `tests/test_connections.py:281-286`
- `test_connections.test_model_switch_without_overrides_preserves_explicit_session_effort` — `tests/test_connections.py:289-294`
- `test_connections.test_saved_profile_readiness_distinguishes_missing_key_from_explicit_no_auth` — `tests/test_connections.py:297-303`
- `test_connections.test_gateway_model_options_apply_even_when_route_uses_another_protocol` — `tests/test_connections.py:306-313`
- `test_connections.test_send_reasoning_setting_reaches_new_sessions` — `tests/test_connections.py:316-318`
- `test_connections.test_connection_icon_is_optional_and_survives_profile_edits` — `tests/test_connections.py:321-336`

## test_context_window.py（`tests/test_context_window.py`，148 行）

- `test_context_window` — 模块（`tests/test_context_window.py:1-148`）
- `test_context_window.test_the_model_sees_the_window_in_its_status_line` — `tests/test_context_window.py:14-22`
- `test_context_window.test_benchmark_sessions_without_a_window_keep_the_old_status_line` — `tests/test_context_window.py:25-33`
- `test_context_window.test_new_sessions_take_the_window_from_the_cache_then_the_table` — `tests/test_context_window.py:36-50`
- `test_context_window.test_an_overflow_ends_the_turn_as_context_full` — `tests/test_context_window.py:53-72`
- `test_context_window.FM_OVERFLOW` — `tests/test_context_window.py:75-75`
- `test_context_window.test_apple_fm_overflow_is_context_full_and_not_retried` — `tests/test_context_window.py:80-112`
- `test_context_window.test_status_bar_shows_used_over_window` — `tests/test_context_window.py:115-120`
- `test_context_window.test_every_current_claude_model_through_a_gateway_has_its_window` — `tests/test_context_window.py:123-127`
- `test_context_window.test_every_claude_or_gpt_model_with_a_window_has_a_price` — `tests/test_context_window.py:130-134`
- `test_context_window.test_gateway_context_stop_retains_mid_turn_user_input` — `tests/test_context_window.py:139-148`

## test_copilot.py（`tests/test_copilot.py`，1285 行）

- `test_copilot` — 模块（`tests/test_copilot.py:1-1285`）
- `test_copilot.no_copilot_credentials` — `tests/test_copilot.py:22-25`
- `test_copilot.test_login_default_models_logout_without_copying_tokens` — `tests/test_copilot.py:28-57`
- `test_copilot.test_login_default_models_logout_without_copying_tokens.invoke` — `tests/test_copilot.py:31-40`
- `test_copilot.test_missing_sdk_or_auth_has_actionable_error` — `tests/test_copilot.py:60-65`
- `test_copilot.test_failed_login_does_not_change_default` — `tests/test_copilot.py:68-75`
- `test_copilot.test_failed_login_does_not_change_default.fail` — `tests/test_copilot.py:70-71`
- `test_copilot.test_cli_login_asks_before_any_device_code_is_issued` — `tests/test_copilot.py:80-99`
- `test_copilot.test_cli_login_asks_before_any_device_code_is_issued.invoke` — `tests/test_copilot.py:84-86`
- `test_copilot.test_cli_login_asks_before_any_device_code_is_issued.reply` — `tests/test_copilot.py:87-91`
- `test_copilot.test_connection_and_model_discovery_use_copilot_not_http` — `tests/test_copilot.py:102-113`
- `test_copilot.test_copilot_connections_reject_other_routes` — `tests/test_copilot.py:119-121`
- `test_copilot.test_history_preserves_text_tools_images_and_edited_order` — `tests/test_copilot.py:124-139`
- `test_copilot.test_unsupported_image_url_is_not_silently_discarded` — `tests/test_copilot.py:142-145`
- `test_copilot.test_stream_accumulates_tool_calls_and_usage_without_executing_them` — `tests/test_copilot.py:148-170`
- `test_copilot.test_stream_accumulates_tool_calls_and_usage_without_executing_them.run` — `tests/test_copilot.py:149-169`
- `test_copilot.test_service_errors_are_sanitized` — `tests/test_copilot.py:175-189`
- `test_copilot.test_service_errors_are_sanitized.run` — `tests/test_copilot.py:176-188`
- `test_copilot.Wire` — `tests/test_copilot.py:192-192`
- `test_copilot.Wire.__init__` — `tests/test_copilot.py:193-194`
- `test_copilot.Wire.from_dict` — `tests/test_copilot.py:197-198`
- `test_copilot.test_sdk_session_is_disposable_one_turn_and_declaration_only` — `tests/test_copilot.py:204-270`
- `test_copilot.test_sdk_session_is_disposable_one_turn_and_declaration_only.run` — `tests/test_copilot.py:207-269`
- `test_copilot.test_provider_real_freehand_loop_executes_bash_and_sees_edited_transcript` — `tests/test_copilot.py:273-295`
- `test_copilot.test_copilot_transcripts_convert_to_other_providers` — `tests/test_copilot.py:298-302`
- `test_copilot.fake_process` — `tests/test_copilot.py:305-312`
- `test_copilot.fake_process.start` — `tests/test_copilot.py:308-310`
- `test_copilot.real_available` — `tests/test_copilot.py:315-315`
- `test_copilot.packaged_app` — `tests/test_copilot.py:318-338`
- `test_copilot.packaged_app.run` — `tests/test_copilot.py:333-335`
- `test_copilot.test_packaged_app_runs_the_adapter_on_the_installed_sdk` — `tests/test_copilot.py:342-355`
- `test_copilot.test_packaged_app_runs_the_adapter_on_the_installed_sdk.start` — `tests/test_copilot.py:348-350`
- `test_copilot.test_packaged_app_without_a_matching_sdk_says_what_to_do` — `tests/test_copilot.py:363-367`
- `test_copilot.test_packaged_app_looks_past_an_installation_of_another_version` — `tests/test_copilot.py:370-379`
- `test_copilot.test_desktop_ignores_project_path_and_relative_interpreters` — `tests/test_copilot.py:382-391`
- `test_copilot.test_desktop_shares_one_probe_budget_and_does_not_restart_for_hint` — `tests/test_copilot.py:394-411`
- `test_copilot.test_desktop_shares_one_probe_budget_and_does_not_restart_for_hint.run` — `tests/test_copilot.py:400-406`
- `test_copilot.test_packaged_app_notices_that_the_installation_changed` — `tests/test_copilot.py:414-423`
- `test_copilot.test_packaged_app_does_not_pass_its_library_path_to_the_adapter` — `tests/test_copilot.py:427-433`
- `test_copilot.test_adapter_protocol_reuses_process_and_scrubs_byok_environment` — `tests/test_copilot.py:436-450`
- `test_copilot.test_adapter_timeout_cancels_child_and_does_not_log_stderr` — `tests/test_copilot.py:453-458`
- `test_copilot.test_adapter_cancellation_kills_child` — `tests/test_copilot.py:461-468`
- `test_copilot.test_adapter_cancellation_kills_child.cancel` — `tests/test_copilot.py:464-465`
- `test_copilot.test_closing_a_stopped_adapter_with_an_unsent_request_does_not_raise` — `tests/test_copilot.py:471-479`
- `test_copilot.test_runtime_module_imports_on_python39_syntax` — `tests/test_copilot.py:482-484`
- `test_copilot.test_web_device_login_exposes_only_verification_fields` — `tests/test_copilot.py:487-517`
- `test_copilot.test_web_device_login_exposes_only_verification_fields.invoke` — `tests/test_copilot.py:491-497`
- `test_copilot.test_large_transcript_write_is_cancellable` — `tests/test_copilot.py:520-525`
- `test_copilot.test_authentication_change_restarts_existing_sdk_process` — `tests/test_copilot.py:528-540`
- `test_copilot.test_refusal_does_not_execute_tool_calls` — `tests/test_copilot.py:543-552`
- `test_copilot.test_refusal_does_not_execute_tool_calls.run` — `tests/test_copilot.py:544-551`
- `test_copilot.device_login` — `tests/test_copilot.py:555-584`
- `test_copilot.device_login.step` — `tests/test_copilot.py:558-559`
- `test_copilot.device_login.begin` — `tests/test_copilot.py:560-563`
- `test_copilot.device_login.advance` — `tests/test_copilot.py:564-568`
- `test_copilot.device_login.cancel` — `tests/test_copilot.py:569-570`
- `test_copilot.device_login.connection` — `tests/test_copilot.py:571-572`
- `test_copilot.device_login.status` — `tests/test_copilot.py:573-574`
- `test_copilot.device_login.internal` — `tests/test_copilot.py:575-577`
- `test_copilot.CONSENT` — `tests/test_copilot.py:587-587`
- `test_copilot.DONE` — `tests/test_copilot.py:588-588`
- `test_copilot.test_sdk_device_login_stores_the_sign_in_only_after_consent` — `tests/test_copilot.py:591-599`
- `test_copilot.test_sdk_device_login_without_consent_says_what_is_missing` — `tests/test_copilot.py:602-610`
- `test_copilot.test_sdk_device_login_never_makes_other_decisions` — `tests/test_copilot.py:618-621`
- `test_copilot.test_sdk_device_login_names_an_expired_code_without_repeating_the_runtime` — `tests/test_copilot.py:624-635`
- `test_copilot.test_login_request_carries_the_storage_decision_to_the_adapter_process` — `tests/test_copilot.py:638-643`
- `test_copilot.test_adapter_passes_the_storage_decision_only_when_it_is_true` — `tests/test_copilot.py:646-649`
- `test_copilot.test_invalid_copilot_settings_never_start_the_adapter` — `tests/test_copilot.py:652-659`
- `test_copilot.test_invalid_copilot_settings_never_start_the_adapter.unexpected` — `tests/test_copilot.py:653-654`
- `test_copilot.test_tui_copilot_login_is_offered_without_changing_other_choices` — `tests/test_copilot.py:662-680`
- `test_copilot.test_tui_copilot_login_is_offered_without_changing_other_choices.choose` — `tests/test_copilot.py:666-672`
- `test_copilot.test_organization_controls_fail_closed` — `tests/test_copilot.py:688-690`
- `test_copilot.test_policy_change_during_inference_does_not_release_tool_calls` — `tests/test_copilot.py:694-710`
- `test_copilot.test_policy_change_during_inference_does_not_release_tool_calls.run` — `tests/test_copilot.py:695-709`
- `test_copilot.test_adding_api_key_does_not_replace_copilot_default` — `tests/test_copilot.py:713-717`
- `test_copilot.test_idle_adapter_releases_native_runtime_memory` — `tests/test_copilot.py:720-732`
- `test_copilot.test_active_window_reaches_the_model_and_survives_resume` — `tests/test_copilot.py:736-766`
- `test_copilot.test_copilot_can_report_a_larger_window_on_a_later_turn` — `tests/test_copilot.py:769-783`
- `test_copilot.test_window_tracks_imported_history_instead_of_disposable_summary` — `tests/test_copilot.py:786-797`
- `test_copilot.test_auto_uses_the_active_window_instead_of_an_unrelated_catalog_default` — `tests/test_copilot.py:800-807`
- `test_copilot.test_auto_keeps_explicit_limit_and_other_providers_keep_the_catalog` — `tests/test_copilot.py:810-815`
- `test_copilot.test_unusable_sdk_window_is_not_a_measurement` — `tests/test_copilot.py:819-824`
- `test_copilot.test_copilot_status_includes_new_tool_output_without_billing_it` — `tests/test_copilot.py:827-847`
- `test_copilot.sdk_call_harness` — `tests/test_copilot.py:850-904`
- `test_copilot.sdk_call_harness.import_history` — `tests/test_copilot.py:855-857`
- `test_copilot.sdk_call_harness.send` — `tests/test_copilot.py:859-866`
- `test_copilot.sdk_call_harness.abort` — `tests/test_copilot.py:868-871`
- `test_copilot.sdk_call_harness.delete` — `tests/test_copilot.py:873-874`
- `test_copilot.sdk_call_harness.on` — `tests/test_copilot.py:876-878`
- `test_copilot.sdk_call_harness.policy` — `tests/test_copilot.py:880-883`
- `test_copilot.sdk_call_harness.create` — `tests/test_copilot.py:895-896`
- `test_copilot.sdk_call_harness.list_models` — `tests/test_copilot.py:898-899`
- `test_copilot.test_imported_context_over_prompt_limit_fails_fast_before_send` — `tests/test_copilot.py:907-917`
- `test_copilot.test_imported_context_over_prompt_limit_fails_fast_before_send.forbid_send` — `tests/test_copilot.py:908-909`
- `test_copilot.test_context_attribution_boundaries_do_not_false_overflow` — `tests/test_copilot.py:937-948`
- `test_copilot.test_context_attribution_boundaries_do_not_false_overflow.emit_usage` — `tests/test_copilot.py:939-941`
- `test_copilot.test_background_compaction_within_limit_does_not_abort_turn` — `tests/test_copilot.py:951-966`
- `test_copilot.test_background_compaction_within_limit_does_not_abort_turn.on_send` — `tests/test_copilot.py:952-959`
- `test_copilot.test_non_background_compaction_aborts_and_surfaces_overflow` — `tests/test_copilot.py:977-998`
- `test_copilot.test_non_background_compaction_aborts_and_surfaces_overflow.on_send` — `tests/test_copilot.py:980-991`
- `test_copilot.test_compaction_interrupts_every_stage_and_prefers_overflow` — `tests/test_copilot.py:1005-1041`
- `test_copilot.test_compaction_interrupts_every_stage_and_prefers_overflow.on_import` — `tests/test_copilot.py:1011-1020`
- `test_copilot.test_compaction_interrupts_every_stage_and_prefers_overflow.on_attribution` — `tests/test_copilot.py:1022-1027`
- `test_copilot.test_compaction_interrupts_every_stage_and_prefers_overflow.on_send` — `tests/test_copilot.py:1029-1032`
- `test_copilot.test_compaction_interrupts_pending_send_after_idle_and_done_wait` — `tests/test_copilot.py:1045-1091`
- `test_copilot.test_compaction_interrupts_pending_send_after_idle_and_done_wait.on_import` — `tests/test_copilot.py:1064-1066`
- `test_copilot.test_compaction_interrupts_pending_send_after_idle_and_done_wait.on_send` — `tests/test_copilot.py:1068-1074`
- `test_copilot.test_compaction_interrupts_pending_send_after_idle_and_done_wait.run` — `tests/test_copilot.py:1079-1088`
- `test_copilot.test_later_managed_policy_or_service_events_do_not_overwrite_overflow` — `tests/test_copilot.py:1094-1107`
- `test_copilot.test_later_managed_policy_or_service_events_do_not_overwrite_overflow.on_send` — `tests/test_copilot.py:1095-1101`
- `test_copilot.test_queued_rejection_before_scheduled_rpc_starts_skips_rpc` — `tests/test_copilot.py:1119-1142`
- `test_copilot.test_queued_rejection_before_scheduled_rpc_starts_skips_rpc.queue_rejection` — `tests/test_copilot.py:1120-1122`
- `test_copilot.test_queued_rejection_before_scheduled_rpc_starts_skips_rpc.record_unexpected_rpc` — `tests/test_copilot.py:1126-1127`
- `test_copilot.test_earlier_policy_rejection_still_fails_closed_before_overflow` — `tests/test_copilot.py:1145-1157`
- `test_copilot.test_earlier_policy_rejection_still_fails_closed_before_overflow.on_import` — `tests/test_copilot.py:1146-1151`
- `test_copilot.test_cancellation_during_abort_cleanup_still_deletes_session` — `tests/test_copilot.py:1160-1185`
- `test_copilot.test_cancellation_during_abort_cleanup_still_deletes_session.on_send` — `tests/test_copilot.py:1164-1167`
- `test_copilot.test_cancellation_during_abort_cleanup_still_deletes_session.hold_abort` — `tests/test_copilot.py:1169-1171`
- `test_copilot.test_cancellation_during_abort_cleanup_still_deletes_session.run` — `tests/test_copilot.py:1176-1182`
- `test_copilot.test_subagent_compaction_events_do_not_abort_main_turn` — `tests/test_copilot.py:1188-1201`
- `test_copilot.test_subagent_compaction_events_do_not_abort_main_turn.on_send` — `tests/test_copilot.py:1189-1196`
- `test_copilot.TYPED_COMPACTION_EVENTS` — `tests/test_copilot.py:1204-1204`
- `test_copilot.test_pinned_sdk_typed_events_preserve_compaction_execution_and_overflow_priority` — `tests/test_copilot.py:1240-1246`
- `test_copilot.test_copilot_overflow_stops_turn_at_context_full_without_retrying` — `tests/test_copilot.py:1250-1285`

## test_copilot_sdk_contract.py（`tests/test_copilot_sdk_contract.py`，99 行）

- `test_copilot_sdk_contract` — 模块（`tests/test_copilot_sdk_contract.py:1-99`）
- `test_copilot_sdk_contract.DEVICE_CODE_API` — `tests/test_copilot_sdk_contract.py:15-15`
- `test_copilot_sdk_contract.test_pinned_sdk_still_has_the_device_code_api_the_adapter_uses` — `tests/test_copilot_sdk_contract.py:32-40`
- `test_copilot_sdk_contract.test_native_sdk_preserves_prompt_tools_history_and_one_call_per_turn` — `tests/test_copilot_sdk_contract.py:43-99`
- `test_copilot_sdk_contract.test_native_sdk_preserves_prompt_tools_history_and_one_call_per_turn.options` — `tests/test_copilot_sdk_contract.py:58-64`
- `test_copilot_sdk_contract.test_native_sdk_preserves_prompt_tools_history_and_one_call_per_turn.run` — `tests/test_copilot_sdk_contract.py:66-95`

## test_daemon.py（`tests/test_daemon.py`，213 行）

- `test_daemon` — 模块（`tests/test_daemon.py:1-213`）
- `test_daemon.stop` — `tests/test_daemon.py:16-20`
- `test_daemon.test_a_background_server_is_started_reused_and_replaced_by_a_newer_build` — `tests/test_daemon.py:24-51`
- `test_daemon.test_a_background_server_is_started_reused_and_replaced_by_a_newer_build.call` — `tests/test_daemon.py:29-33`
- `test_daemon.test_an_out_of_date_server_that_is_working_is_kept` — `tests/test_daemon.py:54-60`
- `test_daemon.test_an_idle_background_server_ends_and_says_so` — `tests/test_daemon.py:63-72`
- `test_daemon.test_ping_treats_an_incomplete_response_as_unavailable` — `tests/test_daemon.py:75-80`
- `test_daemon.test_ping_treats_an_incomplete_response_as_unavailable.incomplete` — `tests/test_daemon.py:76-77`
- `test_daemon.test_a_refused_shutdown_never_starts_a_second_server` — `tests/test_daemon.py:84-103`
- `test_daemon.test_a_refused_shutdown_never_starts_a_second_server.refuse` — `tests/test_daemon.py:89-91`
- `test_daemon.test_a_refused_shutdown_never_starts_a_second_server.no_start` — `tests/test_daemon.py:93-94`
- `test_daemon.test_windows_state_is_unpublished_before_its_delete_pending_window` — `tests/test_daemon.py:106-123`
- `test_daemon.test_windows_state_is_unpublished_before_its_delete_pending_window.observe` — `tests/test_daemon.py:117-119`
- `test_daemon.test_busy_windows_state_is_rechecked_before_removal` — `tests/test_daemon.py:126-146`
- `test_daemon.test_busy_windows_state_is_rechecked_before_removal.busy` — `tests/test_daemon.py:137-142`
- `test_daemon.test_windows_startup_waits_for_readable_state_without_launching_twice` — `tests/test_daemon.py:149-159`
- `test_daemon.test_access_denied_on_initial_state_check_never_launches_a_second_server` — `tests/test_daemon.py:162-169`
- `test_daemon.test_persistent_startup_denial_is_reported_not_treated_as_missing` — `tests/test_daemon.py:173-187`
- `test_daemon.test_shutdown_keeps_server_when_a_terminal_starts_after_ping` — `tests/test_daemon.py:190-213`

## test_desktop_attachments.py（`tests/test_desktop_attachments.py`，17 行）

- `test_desktop_attachments` — 模块（`tests/test_desktop_attachments.py:1-17`）
- `test_desktop_attachments.test_desktop_attachment_thumbnails` — `tests/test_desktop_attachments.py:10-17`

## test_desktop_no_project.py（`tests/test_desktop_no_project.py`，16 行）

- `test_desktop_no_project` — 模块（`tests/test_desktop_no_project.py:1-16`）
- `test_desktop_no_project.test_desktop_folder_bridge` — `tests/test_desktop_no_project.py:9-16`

## test_desktop_notice_page.py（`tests/test_desktop_notice_page.py`，94 行）

- `test_desktop_notice_page` — 模块（`tests/test_desktop_notice_page.py:1-94`）
- `test_desktop_notice_page.NOTICE` — `tests/test_desktop_notice_page.py:9-9`
- `test_desktop_notice_page.BRIDGE` — `tests/test_desktop_notice_page.py:10-10`
- `test_desktop_notice_page.LONG` — `tests/test_desktop_notice_page.py:15-15`
- `test_desktop_notice_page.notice` — `tests/test_desktop_notice_page.py:19-29`
- `test_desktop_notice_page.show` — `tests/test_desktop_notice_page.py:32-37`
- `test_desktop_notice_page.test_a_long_title_is_cut_short_and_the_card_stays_inside_the_window` — `tests/test_desktop_notice_page.py:40-50`
- `test_desktop_notice_page.test_the_window_hears_whether_cards_are_there_and_where_the_pointer_is` — `tests/test_desktop_notice_page.py:53-63`
- `test_desktop_notice_page.test_three_cards_at_most_and_clearing_removes_them` — `tests/test_desktop_notice_page.py:66-74`
- `test_desktop_notice_page.test_the_cards_never_scroll_sideways` — `tests/test_desktop_notice_page.py:77-82`
- `test_desktop_notice_page.test_notice_distinguishes_chinese_variants_and_localizes_controls` — `tests/test_desktop_notice_page.py:85-94`

## test_desktop_notifications.py（`tests/test_desktop_notifications.py`，27 行）

- `test_desktop_notifications` — 模块（`tests/test_desktop_notifications.py:1-27`）
- `test_desktop_notifications.test_desktop_notification_badge` — `tests/test_desktop_notifications.py:10-17`
- `test_desktop_notifications.test_notice_chime_is_a_short_falling_pair_of_struck_notes` — `tests/test_desktop_notifications.py:20-27`

## test_desktop_service_ui.py（`tests/test_desktop_service_ui.py`，95 行）

- `test_desktop_service_ui` — 模块（`tests/test_desktop_service_ui.py:1-95`）
- `test_desktop_service_ui.chrome_page` — `tests/test_desktop_service_ui.py:13-13`
- `test_desktop_service_ui.client` — `tests/test_desktop_service_ui.py:14-14`
- `test_desktop_service_ui.test_pending_desktop_update_notice_in_the_real_page` — `tests/test_desktop_service_ui.py:18-44`
- `test_desktop_service_ui.test_desktop_automatic_update_setting` — `tests/test_desktop_service_ui.py:48-70`
- `test_desktop_service_ui.test_full_quit_in_about` — `tests/test_desktop_service_ui.py:74-95`

## test_desktop_updates.py（`tests/test_desktop_updates.py`，17 行）

- `test_desktop_updates` — 模块（`tests/test_desktop_updates.py:1-17`）
- `test_desktop_updates.ROOT` — `tests/test_desktop_updates.py:8-8`
- `test_desktop_updates.test_desktop_update_chain` — `tests/test_desktop_updates.py:12-17`

## test_desktop_window_chrome.py（`tests/test_desktop_window_chrome.py`，91 行）

- `test_desktop_window_chrome` — 模块（`tests/test_desktop_window_chrome.py:1-91`）
- `test_desktop_window_chrome.chrome_page` — `tests/test_desktop_window_chrome.py:12-12`
- `test_desktop_window_chrome.client` — `tests/test_desktop_window_chrome.py:13-13`
- `test_desktop_window_chrome.BOX` — `tests/test_desktop_window_chrome.py:15-15`
- `test_desktop_window_chrome.test_window_chrome_and_zoom_shortcuts` — `tests/test_desktop_window_chrome.py:18-25`
- `test_desktop_window_chrome.desktop` — `tests/test_desktop_window_chrome.py:28-31`
- `test_desktop_window_chrome.settle` — `tests/test_desktop_window_chrome.py:34-38`
- `test_desktop_window_chrome.test_windows_page_leaves_a_strip_for_the_window_buttons_and_dragging` — `tests/test_desktop_window_chrome.py:42-71`
- `test_desktop_window_chrome.test_windows_window_buttons_follow_the_page_theme` — `tests/test_desktop_window_chrome.py:74-80`
- `test_desktop_window_chrome.test_other_desktops_keep_their_layout` — `tests/test_desktop_window_chrome.py:84-91`

## test_desktop_workbench.py（`tests/test_desktop_workbench.py`，56 行）

- `test_desktop_workbench` — 模块（`tests/test_desktop_workbench.py:1-56`）
- `test_desktop_workbench.ROOT` — `tests/test_desktop_workbench.py:9-9`
- `test_desktop_workbench.test_desktop_source_ui_and_cli_selection` — `tests/test_desktop_workbench.py:12-19`
- `test_desktop_workbench.test_desktop_service_recovery` — `tests/test_desktop_workbench.py:23-29`
- `test_desktop_workbench.test_packaging_includes_cli_and_signed_release_configuration` — `tests/test_desktop_workbench.py:32-49`
- `test_desktop_workbench.test_the_window_appears_with_its_first_frame_not_as_an_empty_window_before_it` — `tests/test_desktop_workbench.py:52-56`

## test_empty_replies.py（`tests/test_empty_replies.py`，152 行）

- `test_empty_replies` — 模块（`tests/test_empty_replies.py:1-152`）
- `test_empty_replies.upstream` — `tests/test_empty_replies.py:14-29`
- `test_empty_replies.agent_for` — `tests/test_empty_replies.py:32-36`
- `test_empty_replies.context` — `tests/test_empty_replies.py:39-46`
- `test_empty_replies.test_empty_reply_after_a_tool_retries_the_same_context_and_keeps_usage` — `tests/test_empty_replies.py:49-65`
- `test_empty_replies.test_three_empty_replies_fail_instead_of_reporting_success` — `tests/test_empty_replies.py:69-87`
- `test_empty_replies.test_another_tool_resets_the_empty_reply_count` — `tests/test_empty_replies.py:90-99`
- `test_empty_replies.test_an_empty_response_keeps_a_message_delivered_mid_call` — `tests/test_empty_replies.py:102-122`
- `test_empty_replies.test_an_empty_response_keeps_a_message_delivered_mid_call.respond` — `tests/test_empty_replies.py:110-116`
- `test_empty_replies.test_explicit_refusals_are_not_retried_as_empty_replies` — `tests/test_empty_replies.py:126-152`

## test_export_rewind.py（`tests/test_export_rewind.py`，149 行）

- `test_export_rewind` — 模块（`tests/test_export_rewind.py:1-149`）
- `test_export_rewind.test_markdown_rewinds_before_rendering_even_with_unicode_separators` — `tests/test_export_rewind.py:16-32`
- `test_export_rewind.test_html_and_history_use_original_image_numbers_even_when_messages_share_a_timestamp` — `tests/test_export_rewind.py:37-61`
- `test_export_rewind.test_rewind_to_start_discards_all_previous_turns` — `tests/test_export_rewind.py:64-72`
- `test_export_rewind.test_html_shows_what_the_person_sent_as_a_bubble_on_the_right_and_links_in_a_colour_of_the_theme` — `tests/test_export_rewind.py:75-89`
- `test_export_rewind.journal_turn` — `tests/test_export_rewind.py:92-100`
- `test_export_rewind.test_html_folds_a_turns_work_into_a_line_and_leaves_the_reply_out_of_it` — `tests/test_export_rewind.py:103-114`
- `test_export_rewind.test_html_leaves_work_without_a_reply_open_and_an_interrupted_step_is_not_a_failed_one` — `tests/test_export_rewind.py:117-125`
- `test_export_rewind.test_html_colours_code_and_keeps_only_the_words_of_a_link_to_a_file` — `tests/test_export_rewind.py:128-138`
- `test_export_rewind.test_html_has_the_colours_of_the_app` — `tests/test_export_rewind.py:141-149`

## test_failures.py（`tests/test_failures.py`，167 行）

- `test_failures` — 模块（`tests/test_failures.py:1-167`）
- `test_failures.failing` — `tests/test_failures.py:16-32`
- `test_failures.run_against` — `tests/test_failures.py:35-47`
- `test_failures.test_a_rejected_call_is_told_in_words_with_the_services_own_message` — `tests/test_failures.py:65-72`
- `test_failures.test_a_failing_service_is_reported_once_the_retry_budget_is_spent` — `tests/test_failures.py:75-81`
- `test_failures.test_without_a_wait_budget_http_errors_still_have_a_retry_count` — `tests/test_failures.py:84-87`
- `test_failures.test_new_sessions_use_retry_counts_and_preserve_explicit_wait_caps` — `tests/test_failures.py:90-94`
- `test_failures.test_no_answer_at_all_says_so_without_a_python_repr` — `tests/test_failures.py:97-101`
- `test_failures.test_headless_errors_go_to_stderr_and_json_still_ends_with_a_result` — `tests/test_failures.py:104-119`
- `test_failures.test_a_reply_cut_off_and_retried_is_on_the_screen_once` — `tests/test_failures.py:122-161`
- `test_failures.test_a_message_that_ends_with_a_link_gets_no_full_stop_after_it` — `tests/test_failures.py:164-167`

## test_fake_servers.py（`tests/test_fake_servers.py`，47 行）

- `test_fake_servers` — 模块（`tests/test_fake_servers.py:1-47`）
- `test_fake_servers.test_fake_server_responds_then_releases_its_socket_and_thread` — `tests/test_fake_servers.py:19-47`
- `test_fake_servers.test_fake_server_responds_then_releases_its_socket_and_thread.serve` — `tests/test_fake_servers.py:23-26`

## test_file_index_paths.py（`tests/test_file_index_paths.py`，42 行）

- `test_file_index_paths` — 模块（`tests/test_file_index_paths.py:1-42`）
- `test_file_index_paths.names` — `tests/test_file_index_paths.py:13-15`
- `test_file_index_paths.test_git_file_completion_preserves_the_actual_filename` — `tests/test_file_index_paths.py:21-28`
- `test_file_index_paths.test_the_browser_lists_and_finds_files_by_their_actual_names` — `tests/test_file_index_paths.py:33-42`

## test_fullscreen.py（`tests/test_fullscreen.py`，133 行）

- `test_fullscreen` — 模块（`tests/test_fullscreen.py:1-133`）
- `test_fullscreen.started` — `tests/test_fullscreen.py:15-26`
- `test_fullscreen.quit_once_the_turn_is_over` — `tests/test_fullscreen.py:29-38`
- `test_fullscreen.test_quitting_gives_the_terminal_back_as_it_was` — `tests/test_fullscreen.py:41-57`
- `test_fullscreen.test_shortcuts_can_be_paged_in_a_small_terminal` — `tests/test_fullscreen.py:60-81`
- `test_fullscreen.test_small_terminal_setup_reaches_every_choice_and_shows_how_to_cancel` — `tests/test_fullscreen.py:84-98`
- `test_fullscreen.test_a_task_after_freehand_is_the_first_message` — `tests/test_fullscreen.py:101-120`
- `test_fullscreen.test_the_first_word_that_is_no_command_is_the_message` — `tests/test_fullscreen.py:131-133`

## test_git_compare_urls.py（`tests/test_git_compare_urls.py`，23 行）

- `test_git_compare_urls` — 模块（`tests/test_git_compare_urls.py:1-23`）
- `test_git_compare_urls.test_browser_pr_links_encode_both_refs` — `tests/test_git_compare_urls.py:12-23`

## test_gitflow.py（`tests/test_gitflow.py`，308 行）

- `test_gitflow` — 模块（`tests/test_gitflow.py:1-308`）
- `test_gitflow.client` — `tests/test_gitflow.py:18-22`
- `test_gitflow.repo` — `tests/test_gitflow.py:25-37`
- `test_gitflow.many_branches` — `tests/test_gitflow.py:40-48`
- `test_gitflow.test_summary_lists_every_local_branch_even_beyond_two_hundred` — `tests/test_gitflow.py:51-56`
- `test_gitflow.test_the_quick_action_follows_the_branch` — `tests/test_gitflow.py:75-80`
- `test_gitflow.test_web_addresses_of_remotes` — `tests/test_gitflow.py:83-87`
- `test_gitflow.test_commit_and_push_from_the_header_and_the_pr_page_without_gh` — `tests/test_gitflow.py:90-113`
- `test_gitflow.test_a_conversation_in_a_new_worktree_is_listed_under_its_project_and_merges_back` — `tests/test_gitflow.py:116-140`
- `test_gitflow.test_project_scripts_are_the_persons_and_run_in_a_terminal` — `tests/test_gitflow.py:143-159`
- `test_gitflow.test_project_scripts_are_the_persons_and_run_in_a_terminal.output` — `tests/test_gitflow.py:156-157`
- `test_gitflow.test_one_file_is_put_back_and_the_rest_stay` — `tests/test_gitflow.py:162-178`
- `test_gitflow.test_an_unreadable_checkpoint_is_explained_not_dumped` — `tests/test_gitflow.py:181-192`
- `test_gitflow.test_an_unreadable_checkpoint_is_explained_not_dumped.broken` — `tests/test_gitflow.py:187-188`
- `test_gitflow.test_push_rejects_leading_dash_branch_name` — `tests/test_gitflow.py:195-215`
- `test_gitflow.test_file_revert_refuses_a_directory_before_touching_any_selected_file` — `tests/test_gitflow.py:218-233`
- `test_gitflow.test_file_revert_recovery_is_bound_to_the_selection_and_preserves_new_edits` — `tests/test_gitflow.py:236-255`
- `test_gitflow.test_file_revert_refuses_a_stale_confirmation` — `tests/test_gitflow.py:258-274`
- `test_gitflow.test_file_recovery_never_replaces_a_new_directory` — `tests/test_gitflow.py:277-289`
- `test_gitflow.test_a_branch_started_from_origin_main_is_not_pushed_onto_main` — `tests/test_gitflow.py:293-308`

## test_harbor_pricing.py（`tests/test_harbor_pricing.py`，63 行）

- `test_harbor_pricing` — 模块（`tests/test_harbor_pricing.py:1-63`）
- `test_harbor_pricing.harbor_agent` — `tests/test_harbor_pricing.py:16-25`
- `test_harbor_pricing.report` — `tests/test_harbor_pricing.py:28-35`
- `test_harbor_pricing.test_model_rates_include_cache_writes` — `tests/test_harbor_pricing.py:38-42`
- `test_harbor_pricing.test_long_context_prices_apply_to_the_whole_request` — `tests/test_harbor_pricing.py:45-47`
- `test_harbor_pricing.test_explicit_prices_override_model_rates` — `tests/test_harbor_pricing.py:51-53`
- `test_harbor_pricing.test_unpriced_model_distinguishes_unknown_from_reported_zero` — `tests/test_harbor_pricing.py:57-63`

## test_hardening.py（`tests/test_hardening.py`，585 行）

- `test_hardening` — 模块（`tests/test_hardening.py:1-585`）
- `test_hardening.test_shell_environment_policy_filtering` — `tests/test_hardening.py:28-42`
- `test_hardening.test_undecided_folder_does_not_load_agents_md_or_project_skills` — `tests/test_hardening.py:45-62`
- `test_hardening.test_pre_and_post_bash_hooks_block_and_record` — `tests/test_hardening.py:66-100`
- `test_hardening.test_a_pre_bash_hook_that_starts_a_background_process_returns_at_once` — `tests/test_hardening.py:104-118`
- `test_hardening.test_an_observational_hook_that_starts_a_background_process_returns_at_once` — `tests/test_hardening.py:122-136`
- `test_hardening.test_a_blocking_hook_reason_comes_from_stdout_when_stderr_is_silent` — `tests/test_hardening.py:139-145`
- `test_hardening.test_a_blocking_hook_that_never_reads_stdin_returns_promptly_with_a_large_event` — `tests/test_hardening.py:148-152`
- `test_hardening.test_wsclient_connect_proxy_and_responses_fallback_on_network_error` — `tests/test_hardening.py:156-202`
- `test_hardening.test_wsclient_connect_proxy_and_responses_fallback_on_network_error.run_proxy` — `tests/test_hardening.py:169-175`
- `test_hardening.test_session_lock_rejects_concurrent_writer` — `tests/test_hardening.py:206-212`
- `test_hardening.test_main_leaves_a_busy_session_untouched` — `tests/test_hardening.py:215-229`
- `test_hardening.test_main_does_not_truncate_when_metadata_is_malformed` — `tests/test_hardening.py:232-243`
- `test_hardening.test_server_rejects_negative_and_non_numeric_content_length` — `tests/test_hardening.py:246-261`
- `test_hardening.test_tool_bash_validates_timeout_bounds` — `tests/test_hardening.py:264-270`
- `test_hardening.test_doctor_and_gc_run_offline_and_clean_expected_artifacts` — `tests/test_hardening.py:274-303`
- `test_hardening.test_doctor_redacts_proxy_userinfo` — `tests/test_hardening.py:306-318`
- `test_hardening.test_doctor_redacts_a_proxy_password_that_is_not_percent_encoded` — `tests/test_hardening.py:322-333`
- `test_hardening.test_doctor_shows_a_malformed_proxy_instead_of_failing` — `tests/test_hardening.py:336-346`
- `test_hardening.test_gc_retention_starts_when_session_moves_to_trash` — `tests/test_hardening.py:350-370`
- `test_hardening.test_gc_keeps_a_recent_snapshot_of_a_missing_workdir_and_the_trace_of_a_trashed_session` — `tests/test_hardening.py:373-391`
- `test_hardening.test_trash_keeps_the_session_lock_until_the_folder_has_moved` — `tests/test_hardening.py:395-417`
- `test_hardening.test_trash_keeps_the_session_lock_until_the_folder_has_moved.move` — `tests/test_hardening.py:405-413`
- `test_hardening.test_an_interrupted_save_leaves_the_previous_session_files` — `tests/test_hardening.py:421-440`
- `test_hardening.test_an_interrupted_save_leaves_the_previous_session_files.cut_off` — `tests/test_hardening.py:428-430`
- `test_hardening.test_models_catalog_sync_updates_context_window_and_pricing_and_stats` — `tests/test_hardening.py:443-482`
- `test_hardening.test_mcp_sanitizes_mime_extension_and_persistent_daemon_keeps_state` — `tests/test_hardening.py:485-525`
- `test_hardening.test_snapshots_batch_restore_and_md_js_nested_links` — `tests/test_hardening.py:528-555`
- `test_hardening.test_the_pages_markdown_reads_as_the_model_writes_it` — `tests/test_hardening.py:576-585`

## test_headless_history.py（`tests/test_headless_history.py`，66 行）

- `test_headless_history` — 模块（`tests/test_headless_history.py:1-66`）
- `test_headless_history.journal` — `tests/test_headless_history.py:14-15`
- `test_headless_history.records` — `tests/test_headless_history.py:18-19`
- `test_headless_history.test_the_first_headless_turn_is_journaled_and_recorded` — `tests/test_headless_history.py:22-36`
- `test_headless_history.test_a_headless_turn_refused_as_busy_leaves_no_message_record` — `tests/test_headless_history.py:40-49`
- `test_headless_history.test_a_resumed_headless_turn_gets_its_own_record` — `tests/test_headless_history.py:52-66`

## test_html_preview.py（`tests/test_html_preview.py`，163 行）

- `test_html_preview` — 模块（`tests/test_html_preview.py:1-163`）
- `test_html_preview.client` — `tests/test_html_preview.py:15-15`
- `test_html_preview.launches` — `tests/test_html_preview.py:16-16`
- `test_html_preview.fetch` — `tests/test_html_preview.py:19-25`
- `test_html_preview.document` — `tests/test_html_preview.py:29-36`
- `test_html_preview.test_html_gets_an_isolated_origin_but_source_and_download_stay_data` — `tests/test_html_preview.py:39-61`
- `test_html_preview.test_assets_are_relative_bounded_and_do_not_serve_other_files` — `tests/test_html_preview.py:64-89`
- `test_html_preview.test_native_browser_and_editor_actions_are_explicit_and_type_checked` — `tests/test_html_preview.py:92-135`
- `test_html_preview.test_native_browser_and_editor_actions_are_explicit_and_type_checked.run` — `tests/test_html_preview.py:114-118`
- `test_html_preview.test_preview_service_starts_lazily_and_closes_with_app` — `tests/test_html_preview.py:138-144`
- `test_html_preview.test_editor_launcher_itself_only_accepts_known_editors` — `tests/test_html_preview.py:147-154`
- `test_html_preview.test_preview_policy_is_bound_to_the_issued_address` — `tests/test_html_preview.py:157-163`

## test_image_recovery.py（`tests/test_image_recovery.py`，157 行）

- `test_image_recovery` — 模块（`tests/test_image_recovery.py:1-157`）
- `test_image_recovery.NORMALIZATION_ERROR` — `tests/test_image_recovery.py:13-13`
- `test_image_recovery.append_image` — `tests/test_image_recovery.py:19-31`
- `test_image_recovery.images` — `tests/test_image_recovery.py:34-36`
- `test_image_recovery.test_streamed_image_rejection_allows_the_agent_to_fix_the_input` — `tests/test_image_recovery.py:41-106`
- `test_image_recovery.test_image_recovery_stops_if_there_are_no_image_parts_to_remove` — `tests/test_image_recovery.py:109-126`
- `test_image_recovery.test_image_recovery_stops_if_there_are_no_image_parts_to_remove.fail` — `tests/test_image_recovery.py:115-117`
- `test_image_recovery.test_chat_stream_rejecting_image_recovers_and_stays_usable_after_restart` — `tests/test_image_recovery.py:129-157`
- `test_image_recovery.test_chat_stream_rejecting_image_recovers_and_stays_usable_after_restart.has_image` — `tests/test_image_recovery.py:132-134`
- `test_image_recovery.test_chat_stream_rejecting_image_recovers_and_stays_usable_after_restart.respond` — `tests/test_image_recovery.py:136-142`

## test_image_snapshots.py（`tests/test_image_snapshots.py`，253 行）

- `test_image_snapshots` — 模块（`tests/test_image_snapshots.py:1-253`）
- `test_image_snapshots.picture` — `tests/test_image_snapshots.py:20-21`
- `test_image_snapshots.add` — `tests/test_image_snapshots.py:24-28`
- `test_image_snapshots.sent_images` — `tests/test_image_snapshots.py:31-33`
- `test_image_snapshots.test_snapshot_is_stable_across_edits_restarts_and_same_name_reuse` — `tests/test_image_snapshots.py:36-60`
- `test_image_snapshots.test_missing_or_invalid_image_does_not_remove_valid_neighbors` — `tests/test_image_snapshots.py:63-82`
- `test_image_snapshots.test_fork_and_provider_switch_replay_the_same_snapshot` — `tests/test_image_snapshots.py:85-108`
- `test_image_snapshots.test_only_explicit_local_user_attachments_are_read` — `tests/test_image_snapshots.py:112-126`
- `test_image_snapshots.test_oversize_and_damaged_snapshots_are_not_sent` — `tests/test_image_snapshots.py:129-145`
- `test_image_snapshots.test_legacy_history_resolves_localhost_uri_before_first_request` — `tests/test_image_snapshots.py:148-160`
- `test_image_snapshots.test_damaged_local_image_is_not_frozen_or_sent_beside_a_valid_image` — `tests/test_image_snapshots.py:166-185`
- `test_image_snapshots.test_old_snapshot_of_an_incomplete_png_is_skipped_on_resume` — `tests/test_image_snapshots.py:188-208`
- `test_image_snapshots.test_drive_paths_are_not_urls_and_file_urls_keep_the_drive` — `tests/test_image_snapshots.py:211-229`
- `test_image_snapshots.test_drive_paths_are_not_urls_and_file_urls_keep_the_drive.capture` — `tests/test_image_snapshots.py:216-218`
- `test_image_snapshots.test_storage_refuses_directory_reparse_points_and_retries_replace` — `tests/test_image_snapshots.py:232-253`
- `test_image_snapshots.test_storage_refuses_directory_reparse_points_and_retries_replace.temporarily_locked` — `tests/test_image_snapshots.py:245-249`

## test_image_storage.py（`tests/test_image_storage.py`，28 行）

- `test_image_storage` — 模块（`tests/test_image_storage.py:1-28`）
- `test_image_storage.PNG` — `tests/test_image_storage.py:6-6`
- `test_image_storage.test_saving_after_an_image_was_removed_keeps_every_remaining_attachment` — `tests/test_image_storage.py:9-18`
- `test_image_storage.test_numbering_continues_across_image_formats` — `tests/test_image_storage.py:21-28`

## test_inputs.py（`tests/test_inputs.py`，459 行）

- `test_inputs` — 模块（`tests/test_inputs.py:1-459`）
- `test_inputs.posix_names` — `tests/test_inputs.py:16-16`
- `test_inputs.PNG` — `tests/test_inputs.py:18-18`
- `test_inputs.completions` — `tests/test_inputs.py:21-22`
- `test_inputs.test_file_index_in_a_repository_lists_tracked_and_untracked_but_not_ignored` — `tests/test_inputs.py:25-40`
- `test_inputs.test_file_index_outside_git_skips_hidden_and_dependency_dirs` — `tests/test_inputs.py:43-49`
- `test_inputs.test_project_file_index_refreshes_when_additional_folders_change` — `tests/test_inputs.py:52-77`
- `test_inputs.test_removing_a_replaced_directory_keeps_the_links_registered_target` — `tests/test_inputs.py:80-93`
- `test_inputs.test_terminal_add_dir_and_remove_dir_update_file_completion` — `tests/test_inputs.py:96-120`
- `test_inputs.test_images_named_in_a_message_are_found_however_they_are_written` — `tests/test_inputs.py:123-133`
- `test_inputs.test_a_macos_screenshot_name_with_its_narrow_no_break_space_is_found` — `tests/test_inputs.py:136-144`
- `test_inputs.test_a_native_windows_path_names_an_image` — `tests/test_inputs.py:149-158`
- `test_inputs.wsl_image` — `tests/test_inputs.py:162-180`
- `test_inputs.wsl_image.convert` — `tests/test_inputs.py:170-176`
- `test_inputs.test_windows_image_paths_are_converted_without_losing_separators` — `tests/test_inputs.py:195-202`
- `test_inputs.test_windows_image_paths_with_spaces_are_converted` — `tests/test_inputs.py:211-218`
- `test_inputs.test_windows_and_posix_spellings_attach_the_same_image_only_once` — `tests/test_inputs.py:221-224`
- `test_inputs.test_unavailable_windows_images_do_not_crash_or_use_a_corrupted_path` — `tests/test_inputs.py:228-248`
- `test_inputs.test_unavailable_windows_images_do_not_crash_or_use_a_corrupted_path.convert` — `tests/test_inputs.py:233-242`
- `test_inputs.test_non_windows_rooted_paths_do_not_run_wslpath` — `tests/test_inputs.py:253-260`
- `test_inputs.test_non_windows_rooted_paths_do_not_run_wslpath.unexpected` — `tests/test_inputs.py:254-255`
- `test_inputs.test_windows_paths_are_not_converted_outside_linux` — `tests/test_inputs.py:263-270`
- `test_inputs.test_windows_paths_are_not_converted_outside_linux.unexpected` — `tests/test_inputs.py:264-265`
- `test_inputs.test_literal_image_paths_take_priority_over_shell_unescaping` — `tests/test_inputs.py:276-289`
- `test_inputs.test_literal_image_paths_take_priority_over_shell_unescaping.unexpected` — `tests/test_inputs.py:281-282`
- `test_inputs.test_posix_image_paths_still_resolve_in_both_entry_points` — `tests/test_inputs.py:294-301`
- `test_inputs.test_converted_windows_images_still_get_attachment_validation` — `tests/test_inputs.py:305-309`
- `test_inputs.test_a_windows_image_path_reaches_the_model_as_an_image` — `tests/test_inputs.py:314-331`
- `test_inputs.test_bang_shares_output_and_double_bang_does_not` — `tests/test_inputs.py:334-349`
- `test_inputs.test_an_image_path_in_a_message_is_attached` — `tests/test_inputs.py:352-364`
- `test_inputs.test_menu_in_the_middle_of_a_message_offers_skills_only` — `tests/test_inputs.py:367-380`
- `test_inputs.test_enter_completes_an_inline_skill_without_sending_the_message` — `tests/test_inputs.py:383-402`
- `test_inputs.test_find_images_scales_linearly_on_large_unbroken_pastes` — `tests/test_inputs.py:405-425`
- `test_inputs.test_find_images_handles_multi_extension_and_apostrophe_edge_cases` — `tests/test_inputs.py:428-449`
- `test_inputs.test_directory_picker_only_expands_own_home` — `tests/test_inputs.py:452-459`

## test_interactive.py（`tests/test_interactive.py`，622 行）

- `test_interactive` — 模块（`tests/test_interactive.py:1-622`）
- `test_interactive.test_a_reply_without_tools_ends_the_turn_and_the_next_message_continues` — `tests/test_interactive.py:28-43`
- `test_interactive.test_a_session_open_in_two_processes_takes_up_the_others_turns_and_counts` — `tests/test_interactive.py:46-68`
- `test_interactive.test_finish_is_not_a_tool_and_a_reply_ends_the_turn` — `tests/test_interactive.py:71-82`
- `test_interactive.test_an_interrupt_closes_open_tool_calls_and_tells_the_model` — `tests/test_interactive.py:85-107`
- `test_interactive.test_an_interrupt_closes_open_tool_calls_and_tells_the_model.ctrl_c_on_second_tool` — `tests/test_interactive.py:88-90`
- `test_interactive.test_ctrl_c_during_a_command_kills_its_process_group` — `tests/test_interactive.py:110-147`
- `test_interactive.test_reasoning_items_rejected_after_a_model_switch_are_dropped` — `tests/test_interactive.py:150-181`
- `test_interactive.test_bash_tool_names_the_real_account` — `tests/test_interactive.py:184-189`
- `test_interactive.test_interactive_session_layout_and_user_settings` — `tests/test_interactive.py:193-209`
- `test_interactive.test_project_instructions_from_repo_root_down_to_cwd` — `tests/test_interactive.py:212-226`
- `test_interactive.test_sessions_are_listed_per_directory_most_recent_first` — `tests/test_interactive.py:229-248`
- `test_interactive.test_renderer_shows_text_commands_output_and_context_edits` — `tests/test_interactive.py:252-264`
- `test_interactive.test_live_commands_fold_into_one_summary_line_and_thinking_stays_out` — `tests/test_interactive.py:267-288`
- `test_interactive.test_a_command_that_writes_a_file_is_not_summed_up_as_reading_it` — `tests/test_interactive.py:298-299`
- `test_interactive.test_repl_sends_a_message_with_context_runs_a_command_and_quits` — `tests/test_interactive.py:303-320`
- `test_interactive.test_typing_while_the_model_works_is_delivered_at_its_next_step` — `tests/test_interactive.py:323-343`
- `test_interactive.test_esc_stops_a_running_command_and_the_session_goes_on` — `tests/test_interactive.py:346-368`
- `test_interactive.test_ctrl_c_cuts_a_model_response_that_is_still_streaming` — `tests/test_interactive.py:371-404`
- `test_interactive.test_print_mode_writes_the_summary_to_stdout` — `tests/test_interactive.py:407-418`
- `test_interactive.test_replies_render_as_markdown_blocks` — `tests/test_interactive.py:421-434`
- `test_interactive.test_esc_esc_rewinds_the_conversation_and_the_files_to_before_a_message` — `tests/test_interactive.py:437-472`
- `test_interactive.test_a_rewound_message_stays_removed_when_an_earlier_context_edit_is_rejected` — `tests/test_interactive.py:475-515`
- `test_interactive.test_the_terminal_names_a_session_after_its_first_exchange` — `tests/test_interactive.py:518-530`
- `test_interactive.test_terminal_session_end_follows_the_session_being_left` — `tests/test_interactive.py:533-557`
- `test_interactive.test_terminal_session_end_follows_the_session_being_left.record` — `tests/test_interactive.py:536-538`
- `test_interactive.test_resume_across_folders_pairs_hooks_with_each_directory` — `tests/test_interactive.py:560-575`
- `test_interactive.test_instruction_fallbacks_setting_turns_claude_md_off` — `tests/test_interactive.py:578-587`
- `test_interactive.test_a_config_file_broken_mid_session_still_sends_the_first_message` — `tests/test_interactive.py:591-609`
- `test_interactive.test_instruction_fallbacks_ignores_paths_hidden_names_and_duplicates` — `tests/test_interactive.py:612-622`

## test_interrupted_markdown_export.py（`tests/test_interrupted_markdown_export.py`，27 行）

- `test_interrupted_markdown_export` — 模块（`tests/test_interrupted_markdown_export.py:1-27`）
- `test_interrupted_markdown_export.test_markdown_export_closes_a_command_that_never_received_a_result` — `tests/test_interrupted_markdown_export.py:13-27`

## test_invalid_session_metadata.py（`tests/test_invalid_session_metadata.py`，78 行）

- `test_invalid_session_metadata` — 模块（`tests/test_invalid_session_metadata.py:1-78`）
- `test_invalid_session_metadata.test_invalid_session_record_is_skipped_without_hiding_healthy_sessions` — `tests/test_invalid_session_metadata.py:12-19`
- `test_invalid_session_metadata.test_invalid_runtime_metadata_keeps_the_session_available` — `tests/test_invalid_session_metadata.py:23-32`
- `test_invalid_session_metadata.test_bare_list_transcript_keeps_title_and_forks` — `tests/test_invalid_session_metadata.py:35-50`
- `test_invalid_session_metadata.test_malformed_transcript_shape_does_not_crash_listing_or_fork` — `tests/test_invalid_session_metadata.py:62-78`

## test_key_stays_with_its_service.py（`tests/test_key_stays_with_its_service.py`，308 行）

- `test_key_stays_with_its_service` — 模块（`tests/test_key_stays_with_its_service.py:1-308`）
- `test_key_stays_with_its_service.keys` — `tests/test_key_stays_with_its_service.py:25-28`
- `test_key_stays_with_its_service.turn` — `tests/test_key_stays_with_its_service.py:31-35`
- `test_key_stays_with_its_service.test_a_chat_address_set_by_hand_is_not_sent_the_openai_key` — `tests/test_key_stays_with_its_service.py:39-51`
- `test_key_stays_with_its_service.test_the_key_named_for_an_address_is_the_one_it_is_sent` — `tests/test_key_stays_with_its_service.py:54-60`
- `test_key_stays_with_its_service.test_openai_key_named_on_purpose_for_another_address_is_sent` — `tests/test_key_stays_with_its_service.py:63-70`
- `test_key_stays_with_its_service.test_a_responses_address_set_by_hand_is_not_sent_the_openai_key` — `tests/test_key_stays_with_its_service.py:73-81`
- `test_key_stays_with_its_service.test_a_session_saved_by_an_older_version_without_a_key_name_does_not_fall_back_to_the_openai_key` — `tests/test_key_stays_with_its_service.py:84-97`
- `test_key_stays_with_its_service.test_the_providers_own_address_keeps_its_own_key` — `tests/test_key_stays_with_its_service.py:102-111`
- `test_key_stays_with_its_service.test_chat_completions_has_no_address_of_its_own_so_no_key_of_its_own` — `tests/test_key_stays_with_its_service.py:114-117`
- `test_key_stays_with_its_service.test_a_rejected_request_that_carried_no_key_says_how_to_name_one` — `tests/test_key_stays_with_its_service.py:120-127`
- `test_key_stays_with_its_service.test_listing_models_at_another_address_does_not_send_the_openai_key` — `tests/test_key_stays_with_its_service.py:130-140`
- `test_key_stays_with_its_service.test_listing_anthropic_models_at_another_address_does_not_send_a_key_from_the_environment` — `tests/test_key_stays_with_its_service.py:144-178`
- `test_key_stays_with_its_service.test_a_saved_connection_to_another_address_does_not_borrow_the_openai_key` — `tests/test_key_stays_with_its_service.py:181-187`
- `test_key_stays_with_its_service.test_the_banner_does_not_name_a_key_that_is_not_sent` — `tests/test_key_stays_with_its_service.py:198-201`
- `test_key_stays_with_its_service.test_a_key_typed_for_another_address_is_not_saved_over_the_openai_key` — `tests/test_key_stays_with_its_service.py:204-214`
- `test_key_stays_with_its_service.test_key_whitespace_is_trimmed_for_requests` — `tests/test_key_stays_with_its_service.py:218-231`
- `test_key_stays_with_its_service.test_invalid_selected_key_is_not_echoed` — `tests/test_key_stays_with_its_service.py:234-246`
- `test_key_stays_with_its_service.test_invalid_unused_key_does_not_block_plan_login` — `tests/test_key_stays_with_its_service.py:249-252`
- `test_key_stays_with_its_service.test_model_discovery_rejects_an_invalid_selected_key` — `tests/test_key_stays_with_its_service.py:255-260`
- `test_key_stays_with_its_service.test_rejected_key_diagnostics_keep_the_variable_name_not_its_value` — `tests/test_key_stays_with_its_service.py:264-296`
- `test_key_stays_with_its_service.test_missing_model_listing_key_names_the_variable_not_another_key` — `tests/test_key_stays_with_its_service.py:300-308`

## test_large_attachments.py（`tests/test_large_attachments.py`，197 行）

- `test_large_attachments` — 模块（`tests/test_large_attachments.py:1-197`）
- `test_large_attachments.page` — `tests/test_large_attachments.py:18-18`
- `test_large_attachments.screenshot` — `tests/test_large_attachments.py:22-34`
- `test_large_attachments.screenshot.chunk` — `tests/test_large_attachments.py:24-25`
- `test_large_attachments.sent_image` — `tests/test_large_attachments.py:37-49`
- `test_large_attachments.test_terminal_large_image` — `tests/test_large_attachments.py:53-90`
- `test_large_attachments.test_browser_large_image` — `tests/test_large_attachments.py:94-119`
- `test_large_attachments.test_fitting_bytes_are_untouched_and_smaller_gateway_budgets_keep_jpeg` — `tests/test_large_attachments.py:122-137`
- `test_large_attachments.test_large_corrupt_and_oversize_terminal_images_are_not_attached` — `tests/test_large_attachments.py:140-151`
- `test_large_attachments.test_large_image_errors_and_cancellation` — `tests/test_large_attachments.py:154-172`
- `test_large_attachments.test_multiple_named_images_respect_the_space_left_by_pastes` — `tests/test_large_attachments.py:175-180`
- `test_large_attachments.test_small_attachment_does_not_overtake_large_one` — `tests/test_large_attachments.py:183-197`

## test_limits.py（`tests/test_limits.py`，140 行）

- `test_limits` — 模块（`tests/test_limits.py:1-140`）
- `test_limits.client` — `tests/test_limits.py:12-12`
- `test_limits.get` — `tests/test_limits.py:13-13`
- `test_limits.FAKE` — `tests/test_limits.py:15-15`
- `test_limits.SNAPSHOT` — `tests/test_limits.py:28-28`
- `test_limits.codex` — `tests/test_limits.py:34-43`
- `test_limits.codex.install` — `tests/test_limits.py:35-40`
- `test_limits.test_chatgpt_limits_come_from_the_codex_app_server` — `tests/test_limits.py:47-57`
- `test_limits.test_an_expired_codex_sign_in_asks_for_a_login` — `tests/test_limits.py:61-64`
- `test_limits.test_without_codex_the_row_says_how_to_get_it` — `tests/test_limits.py:67-73`
- `test_limits.test_limits_lists_only_services_in_use_that_can_report` — `tests/test_limits.py:76-85`
- `test_limits.test_install_runs_the_fixed_npm_command_only_when_confirmed` — `tests/test_limits.py:89-107`
- `test_limits.test_the_sidebar_names_the_service_in_use` — `tests/test_limits.py:110-122`
- `test_limits.test_usage_rows_say_which_service_and_whether_a_plan_paid` — `tests/test_limits.py:125-140`
- `test_limits.test_usage_rows_say_which_service_and_whether_a_plan_paid.row` — `tests/test_limits.py:132-133`

## test_local_action_boundaries.py（`tests/test_local_action_boundaries.py`，310 行）

- `test_local_action_boundaries` — 模块（`tests/test_local_action_boundaries.py:1-310`）
- `test_local_action_boundaries.git` — `tests/test_local_action_boundaries.py:18-21`
- `test_local_action_boundaries.repo` — `tests/test_local_action_boundaries.py:24-31`
- `test_local_action_boundaries.marker_script` — `tests/test_local_action_boundaries.py:34-37`
- `test_local_action_boundaries.test_helper_command_does_not_import_a_project_module_of_the_same_name` — `tests/test_local_action_boundaries.py:42-58`
- `test_local_action_boundaries.test_child_env_drops_relative_pythonpath_entries` — `tests/test_local_action_boundaries.py:61-65`
- `test_local_action_boundaries.hostile` — `tests/test_local_action_boundaries.py:70-95`
- `test_local_action_boundaries.test_status_panel_and_header_run_no_program_the_repository_names` — `tests/test_local_action_boundaries.py:98-114`
- `test_local_action_boundaries.test_plain_git_would_have_run_them` — `tests/test_local_action_boundaries.py:117-121`
- `test_local_action_boundaries.test_status_of_an_ordinary_repository_is_unchanged` — `tests/test_local_action_boundaries.py:124-133`
- `test_local_action_boundaries.pushable` — `tests/test_local_action_boundaries.py:138-148`
- `test_local_action_boundaries.test_push_goes_only_to_the_confirmed_target` — `tests/test_local_action_boundaries.py:151-160`
- `test_local_action_boundaries.test_push_refuses_a_target_that_changed_after_confirming` — `tests/test_local_action_boundaries.py:163-174`
- `test_local_action_boundaries.test_push_upstream_must_be_a_configured_remote_by_exact_name` — `tests/test_local_action_boundaries.py:178-181`
- `test_local_action_boundaries.test_push_ignores_a_receive_pack_the_repository_configures` — `tests/test_local_action_boundaries.py:184-193`
- `test_local_action_boundaries.test_summary_reports_where_a_push_goes` — `tests/test_local_action_boundaries.py:196-201`
- `test_local_action_boundaries.test_safepath_remove_never_follows_a_link` — `tests/test_local_action_boundaries.py:206-221`
- `test_local_action_boundaries.test_gc_does_not_follow_a_link_out_of_the_home` — `tests/test_local_action_boundaries.py:224-240`
- `test_local_action_boundaries.turn` — `tests/test_local_action_boundaries.py:245-259`
- `test_local_action_boundaries.test_undo_refuses_when_a_folder_became_a_link_out_of_the_work_tree` — `tests/test_local_action_boundaries.py:263-275`
- `test_local_action_boundaries.test_restore_writes_a_file_in_place_of_a_link_never_through_it` — `tests/test_local_action_boundaries.py:278-286`
- `test_local_action_boundaries.test_undo_and_rewind_still_restore_ordinary_files` — `tests/test_local_action_boundaries.py:289-294`
- `test_local_action_boundaries.test_junctions_behave_like_directory_links_during_undo_and_cleanup` — `tests/test_local_action_boundaries.py:298-310`

## test_managed_updates.py（`tests/test_managed_updates.py`，142 行）

- `test_managed_updates` — 模块（`tests/test_managed_updates.py:1-142`）
- `test_managed_updates.pytestmark` — `tests/test_managed_updates.py:14-14`
- `test_managed_updates.SCRIPT` — `tests/test_managed_updates.py:15-15`
- `test_managed_updates.LATEST` — `tests/test_managed_updates.py:16-16`
- `test_managed_updates.installed` — `tests/test_managed_updates.py:20-50`
- `test_managed_updates.test_installer_defaults_to_managed_updates` — `tests/test_managed_updates.py:53-67`
- `test_managed_updates.test_never_replace_a_working_or_unowned_launcher` — `tests/test_managed_updates.py:71-89`
- `test_managed_updates.test_disabled_installation_still_notifies` — `tests/test_managed_updates.py:92-98`
- `test_managed_updates.test_rollback_does_not_call_the_installer` — `tests/test_managed_updates.py:101-109`
- `test_managed_updates.test_explicit_update_still_works_when_automatic_updates_are_off` — `tests/test_managed_updates.py:112-117`
- `test_managed_updates.test_background_install_requires_a_fresh_result_and_a_managed_install` — `tests/test_managed_updates.py:121-142`

## test_mcp.py（`tests/test_mcp.py`，309 行）

- `test_mcp` — 模块（`tests/test_mcp.py:1-309`）
- `test_mcp.STDIO_SERVER` — `tests/test_mcp.py:17-17`
- `test_mcp.stdio_server` — `tests/test_mcp.py:57-63`
- `test_mcp.test_a_server_is_added_listed_and_removed_in_config_json` — `tests/test_mcp.py:66-73`
- `test_mcp.test_tools_are_listed_and_called_over_standard_input_and_output` — `tests/test_mcp.py:76-92`
- `test_mcp.test_a_server_that_does_not_start_or_dies_says_why` — `tests/test_mcp.py:95-103`
- `test_mcp.test_tools_are_listed_and_called_over_http_with_json_and_event_stream_answers` — `tests/test_mcp.py:106-160`
- `test_mcp.test_a_tool_s_image_is_saved_and_its_path_is_what_the_model_gets` — `tests/test_mcp.py:163-169`
- `test_mcp.test_a_session_is_told_the_servers_names_and_how_bash_reaches_them` — `tests/test_mcp.py:172-178`
- `test_mcp.test_the_model_reaches_a_server_with_a_command` — `tests/test_mcp.py:181-201`
- `test_mcp.test_persistent_server_timeout_and_closed_stdout_report_mcp_error` — `tests/test_mcp.py:204-268`
- `test_mcp.test_sock_call_wraps_socket_and_decode_errors_as_mcp_error` — `tests/test_mcp.py:271-309`

## test_mcp_closed_stdout.py（`tests/test_mcp_closed_stdout.py`，42 行）

- `test_mcp_closed_stdout` — 模块（`tests/test_mcp_closed_stdout.py:1-42`）
- `test_mcp_closed_stdout.PYTHON` — `tests/test_mcp_closed_stdout.py:13-13`
- `test_mcp_closed_stdout.test_a_server_that_closes_stdout_without_exiting_reports_an_mcp_error` — `tests/test_mcp_closed_stdout.py:16-24`
- `test_mcp_closed_stdout.test_a_server_that_closes_stdout_fails_subsequent_receives_immediately` — `tests/test_mcp_closed_stdout.py:27-42`

## test_mcp_oauth.py（`tests/test_mcp_oauth.py`，324 行）

- `test_mcp_oauth` — 模块（`tests/test_mcp_oauth.py:1-324`）
- `test_mcp_oauth.TestBearerChallenge` — `tests/test_mcp_oauth.py:22-22`
- `test_mcp_oauth.TestBearerChallenge.test_multiple_challenges__only_bearer_parameters_apply` — `tests/test_mcp_oauth.py:23-30`
- `test_mcp_oauth.TestBearerChallenge.test_similar_scheme_or_quoted_realm__no_bearer_challenge` — `tests/test_mcp_oauth.py:32-35`
- `test_mcp_oauth.TestOAuthPolicy` — `tests/test_mcp_oauth.py:38-38`
- `test_mcp_oauth.TestOAuthPolicy.issuer` — `tests/test_mcp_oauth.py:39-39`
- `test_mcp_oauth.TestOAuthPolicy.resource` — `tests/test_mcp_oauth.py:40-40`
- `test_mcp_oauth.TestOAuthPolicy.discover` — `tests/test_mcp_oauth.py:42-47`
- `test_mcp_oauth.TestOAuthPolicy.test_discovery_requires_exact_issuer_and_safe_endpoints` — `tests/test_mcp_oauth.py:49-56`
- `test_mcp_oauth.TestOAuthPolicy.test_only_literal_loopback_allows_http` — `tests/test_mcp_oauth.py:58-67`
- `test_mcp_oauth.TestOAuthPolicy.test_invalid_issuer_stops_discovery` — `tests/test_mcp_oauth.py:69-74`
- `test_mcp_oauth.TestOAuthPolicy.test_redirects_stop_at_first_response` — `tests/test_mcp_oauth.py:76-84`
- `test_mcp_oauth.TestOAuthPolicy.test_logout_locks_the_whole_update` — `tests/test_mcp_oauth.py:86-96`
- `test_mcp_oauth.test_login_serializes_updates_without_direct_fcntl_import` — `tests/test_mcp_oauth.py:99-108`
- `test_mcp_oauth.FakeServer` — `tests/test_mcp_oauth.py:111-111`
- `test_mcp_oauth.FakeServer.__init__` — `tests/test_mcp_oauth.py:114-124`
- `test_mcp_oauth.FakeServer._handler` — `tests/test_mcp_oauth.py:126-190`
- `test_mcp_oauth.FakeServer.close` — `tests/test_mcp_oauth.py:192-194`
- `test_mcp_oauth.fake` — `tests/test_mcp_oauth.py:198-204`
- `test_mcp_oauth.test_the_first_call_signs_in_by_itself_and_the_token_is_then_used_and_renewed` — `tests/test_mcp_oauth.py:207-242`
- `test_mcp_oauth.test_autologin_can_be_turned_off_and_login_still_works` — `tests/test_mcp_oauth.py:245-252`
- `test_mcp_oauth.test_a_401_that_is_not_an_oauth_challenge_does_not_open_a_browser` — `tests/test_mcp_oauth.py:255-262`
- `test_mcp_oauth.test_proactive_renewal_failure_keeps_the_current_login_until_expiry` — `tests/test_mcp_oauth.py:266-281`
- `test_mcp_oauth.test_a_token_another_call_just_saved_is_used_instead_of_a_second_refresh` — `tests/test_mcp_oauth.py:284-301`
- `test_mcp_oauth.test_a_header_of_the_person_s_own_is_used_instead_of_a_sign_in` — `tests/test_mcp_oauth.py:304-311`
- `test_mcp_oauth.test_removing_a_server_forgets_its_sign_in` — `tests/test_mcp_oauth.py:314-318`
- `test_mcp_oauth.test_a_sign_in_made_for_another_url_is_not_used` — `tests/test_mcp_oauth.py:321-324`

## test_mcp_pagination.py（`tests/test_mcp_pagination.py`，31 行）

- `test_mcp_pagination` — 模块（`tests/test_mcp_pagination.py:1-31`）
- `test_mcp_pagination.client_with_pages` — `tests/test_mcp_pagination.py:9-12`
- `test_mcp_pagination.test_a_repeated_tool_cursor_reports_an_error_instead_of_duplicate_tools` — `tests/test_mcp_pagination.py:15-19`
- `test_mcp_pagination.test_the_page_limit_reports_an_incomplete_list_instead_of_silent_truncation` — `tests/test_mcp_pagination.py:22-25`
- `test_mcp_pagination.test_the_final_allowed_page_can_complete_normally` — `tests/test_mcp_pagination.py:28-31`

## test_mcp_persistent_crash.py（`tests/test_mcp_persistent_crash.py`，209 行）

- `test_mcp_persistent_crash` — 模块（`tests/test_mcp_persistent_crash.py:1-209`）
- `test_mcp_persistent_crash.CRASHABLE_SERVER` — `tests/test_mcp_persistent_crash.py:17-17`
- `test_mcp_persistent_crash._parse_pid_count` — `tests/test_mcp_persistent_crash.py:58-60`
- `test_mcp_persistent_crash._stop_daemon` — `tests/test_mcp_persistent_crash.py:63-68`
- `test_mcp_persistent_crash._wait_process_gone` — `tests/test_mcp_persistent_crash.py:71-78`
- `test_mcp_persistent_crash.crashable_server` — `tests/test_mcp_persistent_crash.py:82-94`
- `test_mcp_persistent_crash.test_persistent_server_restarts_after_crashing_during_a_call` — `tests/test_mcp_persistent_crash.py:97-117`
- `test_mcp_persistent_crash.test_persistent_server_restarts_after_child_exits_while_idle` — `tests/test_mcp_persistent_crash.py:120-131`
- `test_mcp_persistent_crash.test_persistent_daemon_exits_promptly_when_child_dies_while_idle` — `tests/test_mcp_persistent_crash.py:134-153`
- `test_mcp_persistent_crash.test_normal_tool_error_keeps_persistent_server_alive` — `tests/test_mcp_persistent_crash.py:156-166`
- `test_mcp_persistent_crash._start_call` — `tests/test_mcp_persistent_crash.py:169-171`
- `test_mcp_persistent_crash.test_a_call_waits_for_a_busy_persistent_server` — `tests/test_mcp_persistent_crash.py:174-182`
- `test_mcp_persistent_crash.test_first_calls_at_the_same_time_start_one_persistent_server` — `tests/test_mcp_persistent_crash.py:185-194`
- `test_mcp_persistent_crash.test_unlink_socket_keeps_a_replacement_file_at_the_same_path` — `tests/test_mcp_persistent_crash.py:197-208`

## test_mcp_persistent_folder.py（`tests/test_mcp_persistent_folder.py`，86 行）

- `test_mcp_persistent_folder` — 模块（`tests/test_mcp_persistent_folder.py:1-86`）
- `test_mcp_persistent_folder.pytestmark` — `tests/test_mcp_persistent_folder.py:10-10`
- `test_mcp_persistent_folder.SERVER` — `tests/test_mcp_persistent_folder.py:12-12`
- `test_mcp_persistent_folder.test_each_project_gets_its_own_persistent_server` — `tests/test_mcp_persistent_folder.py:23-55`
- `test_mcp_persistent_folder.test_each_project_gets_its_own_persistent_server.call` — `tests/test_mcp_persistent_folder.py:33-38`
- `test_mcp_persistent_folder.test_configured_server_folder_is_resolved_once_per_caller` — `tests/test_mcp_persistent_folder.py:59-86`

## test_mcp_redirect.py（`tests/test_mcp_redirect.py`，89 行）

- `test_mcp_redirect` — 模块（`tests/test_mcp_redirect.py:1-89`）
- `test_mcp_redirect.serve` — `tests/test_mcp_redirect.py:13-16`
- `test_mcp_redirect.test_a_redirect_is_reported_and_its_target_never_receives_the_credentials` — `tests/test_mcp_redirect.py:20-62`
- `test_mcp_redirect.test_a_relative_location_is_reported_as_given_and_not_offered_as_a_url` — `tests/test_mcp_redirect.py:66-89`

## test_mcp_socket_paths.py（`tests/test_mcp_socket_paths.py`，23 行）

- `test_mcp_socket_paths` — 模块（`tests/test_mcp_socket_paths.py:1-23`）
- `test_mcp_socket_paths.test_unicode_home_uses_the_short_socket_fallback` — `tests/test_mcp_socket_paths.py:10-16`
- `test_mcp_socket_paths.test_short_ascii_home_keeps_its_private_socket_directory` — `tests/test_mcp_socket_paths.py:19-23`

## test_mcp_sse_completion.py（`tests/test_mcp_sse_completion.py`，48 行）

- `test_mcp_sse_completion` — 模块（`tests/test_mcp_sse_completion.py:1-48`）
- `test_mcp_sse_completion.test_http_returns_the_matching_reply_before_a_long_lived_stream_closes` — `tests/test_mcp_sse_completion.py:14-48`

## test_mcp_stdout_json.py（`tests/test_mcp_stdout_json.py`，23 行）

- `test_mcp_stdout_json` — 模块（`tests/test_mcp_stdout_json.py:1-23`）
- `test_mcp_stdout_json.test_json_diagnostics_do_not_break_a_later_valid_reply` — `tests/test_mcp_stdout_json.py:13-23`

## test_meter.py（`tests/test_meter.py`，124 行）

- `test_meter` — 模块（`tests/test_meter.py:1-124`）
- `test_meter.P` — `tests/test_meter.py:9-9`
- `test_meter.test_slam_pulls_back_then_slams_to_the_new_level_and_settles` — `tests/test_meter.py:12-18`
- `test_meter.test_the_bar_at_rest_and_on_the_stage` — `tests/test_meter.py:21-47`
- `test_meter.test_the_footer_gives_its_bar_up_while_the_stage_plays` — `tests/test_meter.py:50-65`
- `test_meter.test_a_context_edit_plays_the_slam_and_the_bar_shows_the_estimate` — `tests/test_meter.py:68-89`
- `test_meter.test_a_context_edit_that_adds_images_moves_the_bar_by_tokens_not_bytes` — `tests/test_meter.py:92-107`
- `test_meter.test_a_model_viewing_images_shows_a_view_line_not_the_context_edit_stage` — `tests/test_meter.py:110-124`

## test_model_discovery.py（`tests/test_model_discovery.py`，186 行）

- `test_model_discovery` — 模块（`tests/test_model_discovery.py:1-186`）
- `test_model_discovery.client` — `tests/test_model_discovery.py:24-24`
- `test_model_discovery.PRIVATE` — `tests/test_model_discovery.py:25-25`
- `test_model_discovery.model_service` — `tests/test_model_discovery.py:29-65`
- `test_model_discovery.configure` — `tests/test_model_discovery.py:68-72`
- `test_model_discovery.command` — `tests/test_model_discovery.py:75-78`
- `test_model_discovery.test_api_and_cli_use_settings_safe_errors` — `tests/test_model_discovery.py:85-101`
- `test_model_discovery.test_untrusted_exception_text_never_reaches_a_picker` — `tests/test_model_discovery.py:106-128`
- `test_model_discovery.test_untrusted_exception_text_never_reaches_a_picker.fail` — `tests/test_model_discovery.py:110-111`
- `test_model_discovery.test_missing_anthropic_key_keeps_freehands_own_guidance` — `tests/test_model_discovery.py:131-139`
- `test_model_discovery.test_terminal_picker_uses_safe_error` — `tests/test_model_discovery.py:142-153`
- `test_model_discovery.test_chatgpt_cli_bounds_signin_and_model_requests` — `tests/test_model_discovery.py:156-174`
- `test_model_discovery.test_chatgpt_cli_bounds_signin_and_model_requests.record` — `tests/test_model_discovery.py:160-166`
- `test_model_discovery.test_cli_times_out_without_retrying_a_silent_service` — `tests/test_model_discovery.py:178-186`

## test_model_efforts.py（`tests/test_model_efforts.py`，205 行）

- `test_model_efforts` — 模块（`tests/test_model_efforts.py:1-205`）
- `test_model_efforts.client` — `tests/test_model_efforts.py:11-11`
- `test_model_efforts.KIMI` — `tests/test_model_efforts.py:12-12`
- `test_model_efforts.use_kimi` — `tests/test_model_efforts.py:15-19`
- `test_model_efforts.test_catalog_reasoning_options_become_freehand_levels` — `tests/test_model_efforts.py:30-31`
- `test_model_efforts.test_levels_are_kept_per_service_and_looked_up_by_the_api_host` — `tests/test_model_efforts.py:34-59`
- `test_model_efforts.test_levels_are_kept_per_service_and_looked_up_by_the_api_host.entry` — `tests/test_model_efforts.py:35-36`
- `test_model_efforts.test_levels_are_kept_per_service_and_looked_up_by_the_api_host.look` — `tests/test_model_efforts.py:51-52`
- `test_model_efforts.test_the_bundled_snapshot_has_the_levels_the_services_document` — `tests/test_model_efforts.py:62-68`
- `test_model_efforts.test_the_bundled_snapshot_has_the_levels_the_services_document.look` — `tests/test_model_efforts.py:63-64`
- `test_model_efforts.test_an_effort_a_model_does_not_take_becomes_the_nearest_it_does` — `tests/test_model_efforts.py:79-80`
- `test_model_efforts.test_new_sessions_and_model_switches_get_an_effort_the_model_takes` — `tests/test_model_efforts.py:83-90`
- `test_model_efforts.test_catalog_sync_stores_the_levels_and_a_model_list_refresh_keeps_them` — `tests/test_model_efforts.py:93-101`
- `test_model_efforts.test_a_model_list_reads_the_synced_levels_once_however_many_models_it_has` — `tests/test_model_efforts.py:104-120`
- `test_model_efforts.test_a_new_session_looks_its_context_window_up_once` — `tests/test_model_efforts.py:123-128`
- `test_model_efforts.test_the_browser_is_offered_and_may_set_only_the_efforts_of_the_model` — `tests/test_model_efforts.py:131-144`
- `test_model_efforts.test_the_command_line_refuses_an_effort_the_model_does_not_take` — `tests/test_model_efforts.py:147-154`
- `test_model_efforts.test_names_said_for_the_levels` — `tests/test_model_efforts.py:157-160`
- `test_model_efforts.test_claude_turns_thinking_off_for_none_instead_of_sending_an_effort_it_rejects` — `tests/test_model_efforts.py:164-166`
- `test_model_efforts.test_mistral_medium_35_cli_accepts_documented_efforts` — `tests/test_model_efforts.py:170-185`
- `test_model_efforts.test_mistral_medium_35_cli_accepts_documented_efforts.run_print` — `tests/test_model_efforts.py:174-177`
- `test_model_efforts.test_mistral_medium_35_cli_rejects_unsupported_efforts` — `tests/test_model_efforts.py:189-194`
- `test_model_efforts.test_mistral_medium_35_defaults_fit_without_changing_other_services` — `tests/test_model_efforts.py:197-205`

## test_model_icons.py（`tests/test_model_icons.py`，133 行）

- `test_model_icons` — 模块（`tests/test_model_icons.py:1-133`）
- `test_model_icons.CATALOG` — `tests/test_model_icons.py:12-12`
- `test_model_icons.ICONS` — `tests/test_model_icons.py:27-27`
- `test_model_icons.SVG` — `tests/test_model_icons.py:29-29`
- `test_model_icons.index` — `tests/test_model_icons.py:33-34`
- `test_model_icons.test_a_model_name_gets_the_icon_of_its_family_or_maker` — `tests/test_model_icons.py:49-50`
- `test_model_icons.test_without_a_catalog_a_brand_named_in_the_model_name_is_used` — `tests/test_model_icons.py:53-57`
- `test_model_icons.test_the_bundled_icons_are_served_to_the_page_without_the_network` — `tests/test_model_icons.py:60-76`
- `test_model_icons.test_every_service_offered_has_a_bundled_brand` — `tests/test_model_icons.py:82-84`
- `test_model_icons.test_every_icon_the_index_can_name_is_bundled_and_draws_nothing_but_shapes` — `tests/test_model_icons.py:87-93`
- `test_model_icons.test_brief_windows_sharing_violation_does_not_cache_an_empty_catalog` — `tests/test_model_icons.py:96-115`
- `test_model_icons.test_brief_windows_sharing_violation_does_not_cache_an_empty_catalog.busy_once` — `tests/test_model_icons.py:104-110`
- `test_model_icons.test_catalog_recovers_on_the_next_request_after_an_access_error` — `tests/test_model_icons.py:118-127`
- `test_model_icons.test_numbered_brand_keeps_internal_digits_and_only_strips_the_suffix` — `tests/test_model_icons.py:130-133`

## test_model_metadata.py（`tests/test_model_metadata.py`，139 行）

- `test_model_metadata` — 模块（`tests/test_model_metadata.py:1-139`）
- `test_model_metadata.client` — `tests/test_model_metadata.py:16-16`
- `test_model_metadata.catalog_entry` — `tests/test_model_metadata.py:19-21`
- `test_model_metadata.test_catalog_conflicts_are_conservative_deterministic_and_exact_ids_win` — `tests/test_model_metadata.py:24-35`
- `test_model_metadata.test_invalid_limits_are_not_suggested` — `tests/test_model_metadata.py:39-41`
- `test_model_metadata.test_malformed_catalog_fields_and_private_fields_do_not_escape` — `tests/test_model_metadata.py:44-51`
- `test_model_metadata.test_generator_is_reproducible_offline_and_does_not_replace_snapshot_with_empty_catalog` — `tests/test_model_metadata.py:54-68`
- `test_model_metadata.test_bundle_is_shipped_as_package_data_and_contains_only_valid_metadata` — `tests/test_model_metadata.py:71-79`
- `test_model_metadata.test_cache_and_existing_tables_precede_bundle_and_sessions_respect_overrides` — `tests/test_model_metadata.py:82-101`
- `test_model_metadata.test_sync_uses_same_capabilities_and_keeps_price_support` — `tests/test_model_metadata.py:104-111`
- `test_model_metadata.test_metadata_endpoint_is_local_read_only_and_discovery_keeps_its_id_list` — `tests/test_model_metadata.py:114-127`
- `test_model_metadata.test_bundle_lookup_returns_independent_values_and_missing_snapshot_is_optional` — `tests/test_model_metadata.py:130-139`

## test_models_by_connection.py（`tests/test_models_by_connection.py`，144 行）

- `test_models_by_connection` — 模块（`tests/test_models_by_connection.py:1-144`）
- `test_models_by_connection.client` — `tests/test_models_by_connection.py:8-8`
- `test_models_by_connection.A_BASE` — `tests/test_models_by_connection.py:9-9`
- `test_models_by_connection.B_BASE` — `tests/test_models_by_connection.py:10-10`
- `test_models_by_connection.two_connections` — `tests/test_models_by_connection.py:13-18`
- `test_models_by_connection.test_models_for_a_saved_connection_equal_a_new_session_after_activation` — `tests/test_models_by_connection.py:21-41`
- `test_models_by_connection.test_unknown_connection_id_is_a_404` — `tests/test_models_by_connection.py:44-48`
- `test_models_by_connection.test_the_active_connections_gateway_and_defaults_do_not_leak` — `tests/test_models_by_connection.py:51-65`
- `test_models_by_connection.test_without_connection_the_route_is_unchanged` — `tests/test_models_by_connection.py:68-76`
- `test_models_by_connection.test_activate_with_a_model_sets_only_the_model` — `tests/test_models_by_connection.py:79-99`
- `test_models_by_connection.test_activating_the_active_connection_with_a_model_keeps_the_model` — `tests/test_models_by_connection.py:102-113`
- `test_models_by_connection.test_current_is_the_providers_default_model_when_the_profile_has_none` — `tests/test_models_by_connection.py:116-129`
- `test_models_by_connection.test_a_keyless_openai_chat_connection_lists_but_is_not_ready` — `tests/test_models_by_connection.py:132-144`

## test_next_question.py（`tests/test_next_question.py`，229 行）

- `test_next_question` — 模块（`tests/test_next_question.py:1-229`）
- `test_next_question.client` — `tests/test_next_question.py:16-16`
- `test_next_question.finished` — `tests/test_next_question.py:19-21`
- `test_next_question.test_one_tool_free_request_uses_public_text_and_never_executes_tools` — `tests/test_next_question.py:26-61`
- `test_next_question.test_context_is_bounded_and_only_recent_public_messages_are_sent` — `tests/test_next_question.py:64-70`
- `test_next_question.test_empty_or_malformed_suggestions_are_not_displayed` — `tests/test_next_question.py:74-75`
- `test_next_question.test_pending_on_service_restart_and_cancellation_before_request_do_not_retry` — `tests/test_next_question.py:78-84`
- `test_next_question.test_running_request_can_be_cut_and_late_results_are_discarded` — `tests/test_next_question.py:88-119`
- `test_next_question.test_running_request_can_be_cut_and_late_results_are_discarded.cancel` — `tests/test_next_question.py:93-95`
- `test_next_question.test_running_request_can_be_cut_and_late_results_are_discarded.credentials` — `tests/test_next_question.py:97-100`
- `test_next_question.create` — `tests/test_next_question.py:122-126`
- `test_next_question.test_setting_defaults_scopes_and_boolean_validation` — `tests/test_next_question.py:129-148`
- `test_next_question.test_api_generates_only_after_completed_turn_and_never_changes_agent_context_or_accounting` — `tests/test_next_question.py:151-178`
- `test_next_question.test_failure_is_silent_and_does_not_retry_even_if_model_settings_allow_retries` — `tests/test_next_question.py:181-194`
- `test_next_question.test_enabled_setting_alone_never_starts_a_request_and_stale_events_are_suppressed` — `tests/test_next_question.py:197-209`
- `test_next_question.test_reopened_controller_preserves_completed_turn_and_cached_prediction` — `tests/test_next_question.py:212-229`

## test_no_project.py（`tests/test_no_project.py`，164 行）

- `test_no_project` — 模块（`tests/test_no_project.py:1-164`）
- `test_no_project.client` — `tests/test_no_project.py:18-23`
- `test_no_project.record` — `tests/test_no_project.py:26-28`
- `test_no_project.test_workspace_is_unique_persistent_and_separate_from_session_metadata` — `tests/test_no_project.py:31-46`
- `test_no_project.test_legacy_sessions_still_belong_to_their_folder` — `tests/test_no_project.py:49-59`
- `test_no_project.test_no_project_api_does_not_inherit_the_launch_folder_or_ask_for_trust` — `tests/test_no_project.py:62-79`
- `test_no_project.test_no_project_only_loads_personal_commands_and_skills` — `tests/test_no_project.py:82-106`
- `test_no_project.test_no_project_group_pagination_pins_archives_and_search` — `tests/test_no_project.py:109-136`
- `test_no_project.test_model_runs_in_workspace_and_reopen_and_branches_keep_it` — `tests/test_no_project.py:139-164`

## test_npm_audit.py（`tests/test_npm_audit.py`，89 行）

- `test_npm_audit` — 模块（`tests/test_npm_audit.py:1-89`）
- `test_npm_audit.ROOT` — `tests/test_npm_audit.py:11-11`
- `test_npm_audit.audit` — `tests/test_npm_audit.py:12-12`
- `test_npm_audit.TODAY` — `tests/test_npm_audit.py:13-13`
- `test_npm_audit.GLOB` — `tests/test_npm_audit.py:14-14`
- `test_npm_audit.advisory` — `tests/test_npm_audit.py:17-18`
- `test_npm_audit.report` — `tests/test_npm_audit.py:21-22`
- `test_npm_audit.glob_report` — `tests/test_npm_audit.py:25-30`
- `test_npm_audit.lock` — `tests/test_npm_audit.py:33-34`
- `test_npm_audit.test_reviewed_glob_7_passes_through_its_dependents` — `tests/test_npm_audit.py:37-39`
- `test_npm_audit.test_an_unreviewed_glob_version_fails_even_for_the_accepted_advisory` — `tests/test_npm_audit.py:42-45`
- `test_npm_audit.test_an_expired_exception_fails` — `tests/test_npm_audit.py:48-50`
- `test_npm_audit.test_any_other_advisory_fails` — `tests/test_npm_audit.py:54-58`
- `test_npm_audit.test_the_accepted_id_cannot_cover_a_different_package` — `tests/test_npm_audit.py:61-64`
- `test_npm_audit.test_low_severity_keeps_the_previous_moderate_threshold` — `tests/test_npm_audit.py:67-70`
- `test_npm_audit.test_a_missing_or_failed_report_fails_closed` — `tests/test_npm_audit.py:74-75`
- `test_npm_audit.test_main_fails_when_npm_prints_no_json` — `tests/test_npm_audit.py:78-82`
- `test_npm_audit.test_every_exception_matches_the_locked_versions` — `tests/test_npm_audit.py:85-89`

## test_osutil.py（`tests/test_osutil.py`，510 行）

- `test_osutil` — 模块（`tests/test_osutil.py:1-510`）
- `test_osutil.windows_only` — `tests/test_osutil.py:15-15`
- `test_osutil.wait_for` — `tests/test_osutil.py:18-24`
- `test_osutil.test_a_command_starts_in_the_directory_it_was_given_and_kill_tree_ends_what_it_started` — `tests/test_osutil.py:28-46`
- `test_osutil.EXACT` — `tests/test_osutil.py:50-50`
- `test_osutil.run_bash` — `tests/test_osutil.py:64-68`
- `test_osutil.evaluated` — `tests/test_osutil.py:71-72`
- `test_osutil.test_bash_gets_a_command_exactly_as_written_backslashes_and_quotes_included` — `tests/test_osutil.py:76-81`
- `test_osutil.test_a_command_too_long_for_the_environment_is_read_from_a_file_that_is_then_removed` — `tests/test_osutil.py:84-95`
- `test_osutil.test_a_background_command_outlives_the_command_that_started_it` — `tests/test_osutil.py:98-106`
- `test_osutil.test_windows_finds_git_bash_and_never_the_wsl_launcher` — `tests/test_osutil.py:109-136`
- `test_osutil.test_git_bash_is_told_not_to_change_directory_and_posix_gets_its_environment_untouched` — `tests/test_osutil.py:139-142`
- `test_osutil.test_failed_bash_start_removes_the_windows_command_file` — `tests/test_osutil.py:146-170`
- `test_osutil.test_failed_bash_start_removes_the_windows_command_file.fail_start` — `tests/test_osutil.py:158-164`
- `test_osutil.test_failed_bash_start_leaves_inherited_command_file_alone` — `tests/test_osutil.py:174-192`
- `test_osutil.test_failed_bash_start_leaves_inherited_command_file_alone.fail_start` — `tests/test_osutil.py:186-187`
- `test_osutil.test_without_git_bash_on_windows_the_tool_says_what_to_install` — `tests/test_osutil.py:195-203`
- `test_osutil.test_a_lock_is_held_between_handles_and_released` — `tests/test_osutil.py:207-222`
- `test_osutil.test_a_lock_held_by_another_process_is_seen_and_waited_for` — `tests/test_osutil.py:225-240`
- `test_osutil.test_the_session_lock_is_outside_the_session_on_windows_only` — `tests/test_osutil.py:243-251`
- `test_osutil.test_replace_retries_while_windows_holds_the_destination` — `tests/test_osutil.py:254-268`
- `test_osutil.test_replace_retries_while_windows_holds_the_destination.busy` — `tests/test_osutil.py:260-264`
- `test_osutil.test_a_command_line_keeps_the_backslashes_of_a_windows_path` — `tests/test_osutil.py:271-276`
- `test_osutil.test_programs_installed_as_cmd_files_are_found_on_windows` — `tests/test_osutil.py:279-284`
- `test_osutil.test_the_core_environment_on_windows_keeps_what_programs_need_to_start` — `tests/test_osutil.py:287-292`
- `test_osutil.test_a_program_in_a_pseudo_console_is_read_to_its_end` — `tests/test_osutil.py:297-310`
- `test_osutil.test_the_integrated_terminal_runs_what_is_typed_and_closes` — `tests/test_osutil.py:314-326`
- `test_osutil.test_editor_command_on_windows_cannot_be_turned_into_a_shell_command` — `tests/test_osutil.py:330-349`
- `test_osutil.test_files_read_as_bytes_keep_unix_line_endings` — `tests/test_osutil.py:352-366`
- `test_osutil.test_a_state_file_is_read_while_another_thread_keeps_replacing_it` — `tests/test_osutil.py:369-400`
- `test_osutil.test_a_state_file_is_read_while_another_thread_keeps_replacing_it.write` — `tests/test_osutil.py:376-385`
- `test_osutil.test_a_file_that_is_not_there_is_said_at_once` — `tests/test_osutil.py:403-407`
- `test_osutil.test_utf8_stdin_including_bom_and_crlf` — `tests/test_osutil.py:410-417`
- `test_osutil.test_no_git_bash_cannot_fall_back_to_cmd` — `tests/test_osutil.py:420-427`
- `test_osutil.test_git_bash_pasted_drive_path` — `tests/test_osutil.py:430-436`
- `test_osutil.test_console_backpressure_does_not_spin_or_block_close` — `tests/test_osutil.py:439-454`
- `test_osutil.test_console_backpressure_does_not_spin_or_block_close.write` — `tests/test_osutil.py:445-448`
- `test_osutil.test_default_powershell_starts_in_project_without_shell_override` — `tests/test_osutil.py:458-470`
- `test_osutil.test_windows_checkpoint_and_turn_locks_allow_readers_but_block_removal` — `tests/test_osutil.py:473-488`
- `test_osutil.test_windows_personal_status_uses_git_bash_and_no_console` — `tests/test_osutil.py:491-510`
- `test_osutil.test_windows_personal_status_uses_git_bash_and_no_console.run` — `tests/test_osutil.py:499-505`

## test_packaging.py（`tests/test_packaging.py`，267 行）

- `test_packaging` — 模块（`tests/test_packaging.py:1-267`）
- `test_packaging.test_runtime_and_desktop_versions_match_the_package` — `tests/test_packaging.py:19-26`
- `test_packaging.DEBIAN_CA` — `tests/test_packaging.py:29-29`
- `test_packaging.test_desktop_cli_ca_bundle` — `tests/test_packaging.py:46-68`
- `test_packaging.test_desktop_cli_ca_bundle.check_cli_environment` — `tests/test_packaging.py:60-63`
- `test_packaging.frozen_cli` — `tests/test_packaging.py:72-86`
- `test_packaging.test_the_bundled_cli_starts_a_persistent_mcp_server` — `tests/test_packaging.py:89-101`
- `test_packaging.test_the_bundled_cli_runs_acp_session_mcp_servers` — `tests/test_packaging.py:104-111`
- `test_packaging.test_the_bundled_cli_tells_the_model_a_command_that_reaches_its_mcp_servers` — `tests/test_packaging.py:114-123`
- `test_packaging.test_update_uses_the_installer` — `tests/test_packaging.py:126-135`
- `test_packaging.test_install_sh_says_how_to_reach_freehand_when_its_directory_is_not_on_path` — `tests/test_packaging.py:139-156`
- `test_packaging.test_install_sh_builds_from_the_github_source_unless_told_otherwise` — `tests/test_packaging.py:160-178`
- `test_packaging.test_powershell_install_adds_tool_bin_to_this_session_only` — `tests/test_packaging.py:181-206`
- `test_packaging.test_windows_update_respects_installer_without_replacing_a_running_exe` — `tests/test_packaging.py:210-237`
- `test_packaging.test_desktop_children_use_system_libraries` — `tests/test_packaging.py:249-267`
- `test_packaging.test_desktop_children_use_system_libraries.check_child` — `tests/test_packaging.py:259-261`

## test_persistent.py（`tests/test_persistent.py`，238 行）

- `test_persistent` — 模块（`tests/test_persistent.py:1-238`）
- `test_persistent.MODEL` — `tests/test_persistent.py:13-13`
- `test_persistent.DEADLINE` — `tests/test_persistent.py:14-14`
- `test_persistent.TIMING` — `tests/test_persistent.py:15-15`
- `test_persistent.test_picker_and_cli_limit_persistent_to_native_connections` — `tests/test_persistent.py:20-34`
- `test_persistent.native` — `tests/test_persistent.py:37-42`
- `test_persistent.test_native_clock_replay_after_bash` — `tests/test_persistent.py:46-74`
- `test_persistent.test_no_restart_after_resume_and_no_timing_in_fixed_mode` — `tests/test_persistent.py:77-92`
- `test_persistent.test_fail_closed_without_retry_or_tool_execution` — `tests/test_persistent.py:96-118`
- `test_persistent.test_fail_closed_without_retry_or_tool_execution.reply` — `tests/test_persistent.py:102-111`
- `test_persistent.test_compaction_keeps_cutoff_without_starting_another_clock` — `tests/test_persistent.py:121-138`
- `test_persistent.test_unsupported_route_never_starts_a_request` — `tests/test_persistent.py:141-147`
- `test_persistent.test_terminal_effort_selection` — `tests/test_persistent.py:150-163`
- `test_persistent.test_explicit_persistent_is_not_downgraded_when_auth_changes` — `tests/test_persistent.py:166-179`
- `test_persistent.test_new_task_replays_final_phase_and_uses_new_server_deadline` — `tests/test_persistent.py:182-196`
- `test_persistent.test_expired_stream_never_retries` — `tests/test_persistent.py:199-215`
- `test_persistent.test_empty_reply_keeps_its_reasoning_when_the_api_reports_removed_input` — `tests/test_persistent.py:218-238`

## test_pip_updates.py（`tests/test_pip_updates.py`，193 行）

- `test_pip_updates` — 模块（`tests/test_pip_updates.py:1-193`）
- `test_pip_updates.pip_install` — `tests/test_pip_updates.py:16-33`
- `test_pip_updates.test_index_pip_is_automatic_by_default` — `tests/test_pip_updates.py:36-43`
- `test_pip_updates.test_no_conversion_of_other_installs` — `tests/test_pip_updates.py:47-67`
- `test_pip_updates.test_manual_pip_update_keeps_the_distribution` — `tests/test_pip_updates.py:70-76`
- `test_pip_updates.test_pip_only_installs_the_pinned_wheel_after_the_last_session` — `tests/test_pip_updates.py:80-114`
- `test_pip_updates.test_pip_only_installs_the_pinned_wheel_after_the_last_session.run` — `tests/test_pip_updates.py:86-104`
- `test_pip_updates.test_pip_rejects_unconfirmed_versions` — `tests/test_pip_updates.py:117-121`
- `test_pip_updates.tool_install` — `tests/test_pip_updates.py:125-135`
- `test_pip_updates.test_tool_update_by_default` — `tests/test_pip_updates.py:138-144`
- `test_pip_updates.test_tool_updates_preserve_manager_and_target` — `tests/test_pip_updates.py:148-193`
- `test_pip_updates.test_tool_updates_preserve_manager_and_target.probe` — `tests/test_pip_updates.py:156-161`
- `test_pip_updates.test_tool_updates_preserve_manager_and_target.run` — `tests/test_pip_updates.py:163-171`

## test_pr_hygiene.py（`tests/test_pr_hygiene.py`，49 行）

- `test_pr_hygiene` — 模块（`tests/test_pr_hygiene.py:1-49`）
- `test_pr_hygiene.ROOT` — `tests/test_pr_hygiene.py:6-6`
- `test_pr_hygiene.hygiene` — `tests/test_pr_hygiene.py:7-7`
- `test_pr_hygiene.test_visual_change_without_proof_triggers_reminder` — `tests/test_pr_hygiene.py:10-13`
- `test_pr_hygiene.test_visual_change_with_screenshot_or_code_snippet_passes` — `tests/test_pr_hygiene.py:16-26`
- `test_pr_hygiene.test_desktop_docs_and_package_json_do_not_require_visual_proof` — `tests/test_pr_hygiene.py:29-30`
- `test_pr_hygiene.test_changelog_edit_reminded_except_on_release_branches` — `tests/test_pr_hygiene.py:33-36`
- `test_pr_hygiene.test_core_files_trigger_benchmark_and_runtime_reminder` — `tests/test_pr_hygiene.py:39-42`
- `test_pr_hygiene.test_pr_hygiene_workflow_checks_out_only_trusted_default_branch` — `tests/test_pr_hygiene.py:45-49`

## test_pricing_display.py（`tests/test_pricing_display.py`，143 行）

- `test_pricing_display` — 模块（`tests/test_pricing_display.py:1-143`）
- `test_pricing_display.charge` — `tests/test_pricing_display.py:14-19`
- `test_pricing_display.usage` — `tests/test_pricing_display.py:22-24`
- `test_pricing_display.test_gpt_6_1_sol_bills_reads_writes_and_plain_input_separately` — `tests/test_pricing_display.py:27-31`
- `test_pricing_display.test_requests_above_272k_input_use_the_long_context_rates` — `tests/test_pricing_display.py:34-36`
- `test_pricing_display.test_a_flat_price_without_cache_write_bills_writes_as_plain_input` — `tests/test_pricing_display.py:39-43`
- `test_pricing_display.test_dotted_claude_slug_uses_list_price_without_reported_upstream_cost` — `tests/test_pricing_display.py:47-51`
- `test_pricing_display.test_byok_router_fee_alone_is_not_a_known_total` — `tests/test_pricing_display.py:54-56`
- `test_pricing_display.test_byok_reported_zero_is_not_an_estimate` — `tests/test_pricing_display.py:59-63`
- `test_pricing_display.test_non_byok_dotted_claude_keeps_reported_cost` — `tests/test_pricing_display.py:67-71`
- `test_pricing_display.test_explicit_prices_override_openrouter_byok_cost` — `tests/test_pricing_display.py:74-78`
- `test_pricing_display.summary_events` — `tests/test_pricing_display.py:81-86`
- `test_pricing_display.test_reasoning_summaries_by_mode` — `tests/test_pricing_display.py:90-100`
- `test_pricing_display.test_a_summary_without_a_title_shows_its_first_line` — `tests/test_pricing_display.py:103-108`
- `test_pricing_display.test_finished_reasoning_titles_are_put_in_the_past_tense` — `tests/test_pricing_display.py:117-118`
- `test_pricing_display.test_an_interrupted_reasoning_step_keeps_its_title` — `tests/test_pricing_display.py:121-126`
- `test_pricing_display.test_context_edit_notice_reports_the_size_change` — `tests/test_pricing_display.py:129-134`
- `test_pricing_display.test_plan_sign_in_cost_is_labelled_as_api_equivalent` — `tests/test_pricing_display.py:137-143`

## test_progress_settings.py（`tests/test_progress_settings.py`，101 行）

- `test_progress_settings` — 模块（`tests/test_progress_settings.py:1-101`）
- `test_progress_settings.client` — `tests/test_progress_settings.py:12-12`
- `test_progress_settings.create` — `tests/test_progress_settings.py:15-19`
- `test_progress_settings.test_default_is_on_and_new_sessions_inherit_the_explicit_choice` — `tests/test_progress_settings.py:22-32`
- `test_progress_settings.test_headless_and_older_sessions_stay_off` — `tests/test_progress_settings.py:35-46`
- `test_progress_settings.test_settings_reject_non_booleans` — `tests/test_progress_settings.py:50-51`
- `test_progress_settings.test_current_session_can_enable_disable_and_resume_without_rewriting_prompt_file` — `tests/test_progress_settings.py:54-69`
- `test_progress_settings.test_busy_session_defers_prompt_change_until_the_turn_ends` — `tests/test_progress_settings.py:72-85`
- `test_progress_settings.test_automatic_title_call_does_not_inherit_progress_instructions` — `tests/test_progress_settings.py:88-101`

## test_progress_updates.py（`tests/test_progress_updates.py`，163 行）

- `test_progress_updates` — 模块（`tests/test_progress_updates.py:1-163`）
- `test_progress_updates.Clock` — `tests/test_progress_updates.py:15-15`
- `test_progress_updates.Clock.__init__` — `tests/test_progress_updates.py:16-17`
- `test_progress_updates.Clock.__call__` — `tests/test_progress_updates.py:19-20`
- `test_progress_updates.test_reminders_wait_for_silence_rearm_and_stop_after_three` — `tests/test_progress_updates.py:23-48`
- `test_progress_updates.fake` — `tests/test_progress_updates.py:51-67`
- `test_progress_updates.agent` — `tests/test_progress_updates.py:70-76`
- `test_progress_updates.test_opt_in_prompt_and_reminder_reach_all_providers_without_extra_calls` — `tests/test_progress_updates.py:81-97`
- `test_progress_updates.test_unset_preserves_prompt_and_a_final_reply_does_not_trigger_continuation` — `tests/test_progress_updates.py:100-110`
- `test_progress_updates.test_updates_and_new_user_turns_reset_silence` — `tests/test_progress_updates.py:113-122`
- `test_progress_updates.test_elapsed_time_counts_tool_work_but_never_interrupts_it` — `tests/test_progress_updates.py:125-145`
- `test_progress_updates.test_prompt_reloads_do_not_duplicate_and_disabling_restores_original` — `tests/test_progress_updates.py:148-159`
- `test_progress_updates.test_progress_module_parses_on_python_39` — `tests/test_progress_updates.py:162-163`

## test_provider_conformance.py（`tests/test_provider_conformance.py`，333 行）

- `test_provider_conformance` — 模块（`tests/test_provider_conformance.py:1-333`）
- `test_provider_conformance._dummy_agent` — `tests/test_provider_conformance.py:13-29`
- `test_provider_conformance.test_chat_stream_handles_split_tool_args_gemini_thought_sig_and_openrouter_cost` — `tests/test_provider_conformance.py:32-63`
- `test_provider_conformance.test_chat_stream_raises_on_mid_stream_vendor_error_or_truncated_eof` — `tests/test_provider_conformance.py:66-72`
- `test_provider_conformance.test_minimax_direct_chat_effort` — `tests/test_provider_conformance.py:78-86`
- `test_provider_conformance.test_minimax_m4_keeps_gateway_routing_and_request_overrides` — `tests/test_provider_conformance.py:89-98`
- `test_provider_conformance.test_future_model_generations_preserve_capabilities_without_hardcoded_bumps` — `tests/test_provider_conformance.py:101-112`
- `test_provider_conformance.test_mistral_normalizes_tool_ids_and_bridges_tool_to_user_turn` — `tests/test_provider_conformance.py:115-131`
- `test_provider_conformance.test_anthropic_sendable_drops_unsigned_thinking_and_fixes_system_placement` — `tests/test_provider_conformance.py:134-147`
- `test_provider_conformance.test_responses_preserves_the_selected_effort` — `tests/test_provider_conformance.py:152-154`
- `test_provider_conformance.test_anthropic_preserves_the_selected_effort` — `tests/test_provider_conformance.py:160-162`
- `test_provider_conformance.test_chat_preserves_the_selected_effort` — `tests/test_provider_conformance.py:180-183`
- `test_provider_conformance.test_chat_request_extra_remains_an_explicit_override` — `tests/test_provider_conformance.py:186-189`
- `test_provider_conformance.test_mistral_hosted_deepseek_uses_the_host_protocol` — `tests/test_provider_conformance.py:193-199`
- `test_provider_conformance.test_deepseek_native_and_gateway_effort_protocols_are_unchanged` — `tests/test_provider_conformance.py:203-211`
- `test_provider_conformance._chat_sse` — `tests/test_provider_conformance.py:214-216`
- `test_provider_conformance.test_chat_stream_assembles_tool_calls_without_or_null_index` — `tests/test_provider_conformance.py:219-250`
- `test_provider_conformance.test_chat_stream_separates_reused_index_with_new_id_and_preserves_index_order` — `tests/test_provider_conformance.py:253-281`
- `test_provider_conformance.test_chat_fallback_tool_call_ids_never_collide_streamed_or_non_streamed` — `tests/test_provider_conformance.py:284-308`
- `test_provider_conformance.test_chat_stream_rejects_ambiguous_parallel_continuation` — `tests/test_provider_conformance.py:312-321`
- `test_provider_conformance.test_effort_fields_require_a_complete_domain` — `tests/test_provider_conformance.py:329-333`

## test_provider_http.py（`tests/test_provider_http.py`，195 行）

- `test_provider_http` — 模块（`tests/test_provider_http.py:1-195`）
- `test_provider_http.test_provider_http_user_agent_passes_gateway_check` — `tests/test_provider_http.py:22-59`
- `test_provider_http.test_provider_http_user_agent_passes_gateway_check.check_user_agent` — `tests/test_provider_http.py:31-39`
- `test_provider_http.test_post_user_agent_preserves_explicit_headers_and_uses_running_version` — `tests/test_provider_http.py:63-88`
- `test_provider_http.test_post_user_agent_preserves_explicit_headers_and_uses_running_version.respond` — `tests/test_provider_http.py:66-68`
- `test_provider_http.test_post_user_agent_does_not_hide_unrelated_forbidden_errors` — `tests/test_provider_http.py:91-103`
- `test_provider_http.test_post_user_agent_does_not_hide_unrelated_forbidden_errors.respond` — `tests/test_provider_http.py:92-93`
- `test_provider_http.test_mistral_hosted_deepseek_passes_strict_schema_and_tool_round_trip` — `tests/test_provider_http.py:107-134`
- `test_provider_http.test_mistral_hosted_deepseek_passes_strict_schema_and_tool_round_trip.strict_reply` — `tests/test_provider_http.py:108-112`
- `test_provider_http.test_mistral_hosted_deepseek_passes_strict_schema_and_tool_round_trip.local_post` — `tests/test_provider_http.py:117-119`
- `test_provider_http.gateway` — `tests/test_provider_http.py:139-166`
- `test_provider_http.test_model_list_and_sign_in_requests_pass_the_gateway_check` — `tests/test_provider_http.py:169-174`
- `test_provider_http.test_standalone_auth_requests_pass_the_gateway_check` — `tests/test_provider_http.py:177-185`
- `test_provider_http.test_reasoning_check_sends_the_user_agent` — `tests/test_provider_http.py:188-195`

## test_providers.py（`tests/test_providers.py`，1059 行）

- `test_providers` — 模块（`tests/test_providers.py:1-1059`）
- `test_providers.anthropic_session` — `tests/test_providers.py:16-19`
- `test_providers.test_anthropic_loop_sends_the_documented_request_and_keeps_thinking_verbatim` — `tests/test_providers.py:23-60`
- `test_providers.test_rejected_effort_preserves_the_selection_and_earlier_thinking` — `tests/test_providers.py:67-80`
- `test_providers.test_a_rejected_thinking_signature_is_stripped_and_the_turn_retried` — `tests/test_providers.py:83-99`
- `test_providers.test_a_rejected_thinking_signature_is_stripped_and_the_turn_retried.reject_thinking` — `tests/test_providers.py:84-89`
- `test_providers.test_overloaded_and_rate_limited_calls_are_retried` — `tests/test_providers.py:102-114`
- `test_providers.test_anthropic_retries_a_broken_read_after_a_tool_without_running_it_again` — `tests/test_providers.py:118-140`
- `test_providers.test_anthropic_retries_a_broken_read_after_a_tool_without_running_it_again.broken_read` — `tests/test_providers.py:122-125`
- `test_providers.test_anthropic_read_error_respects_the_retry_limit_and_stop` — `tests/test_providers.py:144-171`
- `test_providers.test_anthropic_read_error_respects_the_retry_limit_and_stop.broken_read` — `tests/test_providers.py:148-152`
- `test_providers.test_a_tool_call_cut_off_by_max_tokens_is_not_run` — `tests/test_providers.py:174-184`
- `test_providers.test_a_refusal_ends_the_interactive_turn_with_an_explanation` — `tests/test_providers.py:187-196`
- `test_providers.test_a_refusal_stops_the_run_and_nothing_from_it_is_kept_or_run` — `tests/test_providers.py:199-211`
- `test_providers.test_anthropic_without_a_key_says_which_variable_to_set` — `tests/test_providers.py:214-219`
- `test_providers.test_anthropic_transcript_helpers` — `tests/test_providers.py:222-265`
- `test_providers.test_anthropic_transcript_helpers.agent` — `tests/test_providers.py:233-235`
- `test_providers.strict_pairing` — `tests/test_providers.py:268-285`
- `test_providers.strict_pairing.respond` — `tests/test_providers.py:271-284`
- `test_providers.result_ids` — `tests/test_providers.py:288-289`
- `test_providers.test_anthropic_parallel_tool_results_go_out_in_one_message` — `tests/test_providers.py:292-307`
- `test_providers.test_anthropic_session_stuck_on_split_tool_results_continues` — `tests/test_providers.py:310-327`
- `test_providers.test_anthropic_result_added_after_a_crash_joins_the_ones_already_there` — `tests/test_providers.py:330-348`
- `test_providers.test_anthropic_joins_only_messages_made_of_tool_results` — `tests/test_providers.py:351-365`
- `test_providers.test_responses_and_chat_repair_tool_calls_without_a_result` — `tests/test_providers.py:368-380`
- `test_providers.chat_session` — `tests/test_providers.py:384-386`
- `test_providers.test_chat_loop_streams_tool_calls_and_keeps_reasoning_out_of_requests` — `tests/test_providers.py:389-410`
- `test_providers.test_chat_service_that_ignores_stream_still_works` — `tests/test_providers.py:413-420`
- `test_providers.test_chat_transcript_helpers` — `tests/test_providers.py:423-430`
- `test_providers.test_sessions_take_defaults_from_their_provider` — `tests/test_providers.py:434-442`
- `test_providers.test_transcripts_convert_between_responses_and_messages` — `tests/test_providers.py:446-499`
- `test_providers.test_to_anthropic_sanitizes_tool_call_ids_that_violate_messages_api_pattern` — `tests/test_providers.py:502-508`
- `test_providers.test_deepseek_interleaved_thinking_sends_reasoning_content_and_fills_missing_field` — `tests/test_providers.py:511-535`
- `test_providers.test_deepseek_interleaved_thinking_sends_reasoning_content_and_fills_missing_field.second_turn` — `tests/test_providers.py:513-519`
- `test_providers.test_deepseek_interleaved_thinking_sends_reasoning_content_and_fills_missing_field.third_turn` — `tests/test_providers.py:521-526`
- `test_providers.test_gemini_thought_signature_on_tool_calls_is_preserved_across_turns` — `tests/test_providers.py:538-556`
- `test_providers.test_gemini_thought_signature_on_tool_calls_is_preserved_across_turns.verify_signature` — `tests/test_providers.py:543-548`
- `test_providers.test_openrouter_reasoning_details_and_mistral_quirks_and_stream_options_fallback` — `tests/test_providers.py:559-588`
- `test_providers.test_openrouter_reasoning_details_and_mistral_quirks_and_stream_options_fallback.first_rejects_stream_options` — `tests/test_providers.py:562-565`
- `test_providers.test_openrouter_reasoning_details_and_mistral_quirks_and_stream_options_fallback.second_checks_mistral_and_details` — `tests/test_providers.py:567-577`
- `test_providers.test_openrouter_byok_spend_counts_toward_the_session_limit` — `tests/test_providers.py:593-608`
- `test_providers.test_service_presets_configure_chat_sessions` — `tests/test_providers.py:611-622`
- `test_providers.test_vendor_request_fields_and_thinking_switches` — `tests/test_providers.py:625-675`
- `test_providers.test_glm_5_2_and_later_receive_the_reasoning_effort` — `tests/test_providers.py:678-694`
- `test_providers.test_glm_5_2_and_later_receive_the_reasoning_effort.body` — `tests/test_providers.py:680-681`
- `test_providers._glm_stub` — `tests/test_providers.py:697-703`
- `test_providers.test_the_gateway_setting_picks_the_api_from_the_model_name` — `tests/test_providers.py:706-723`
- `test_providers.test_model_switches_a_live_session_from_gpt_to_claude_and_back` — `tests/test_providers.py:726-762`
- `test_providers.test_cancel_cuts_urllib_and_anthropic_during_ttft_before_headers_arrive` — `tests/test_providers.py:765-836`
- `test_providers.test_cancel_cuts_websocket_during_handshake` — `tests/test_providers.py:839-891`
- `test_providers.test_cancel_cuts_websocket_during_handshake.accept_and_stall` — `tests/test_providers.py:852-860`
- `test_providers.test_a_tool_result_written_as_content_parts_goes_out_as_a_string` — `tests/test_providers.py:894-909`
- `test_providers.test_a_tool_result_that_is_already_a_string_goes_out_unchanged` — `tests/test_providers.py:912-917`
- `test_providers.test_responses_digest_preserves_nonempty_message_phase` — `tests/test_providers.py:920-934`
- `test_providers.test_responses_replays_assistant_message_phase_without_id` — `tests/test_providers.py:937-951`
- `test_providers.test_responses_prune_transformations_drops_only_removed_reasoning` — `tests/test_providers.py:954-982`
- `test_providers.test_official_astra_caches_instructions_only_in_the_outgoing_prefix` — `tests/test_providers.py:985-999`
- `test_providers.test_other_requests_keep_top_level_instructions` — `tests/test_providers.py:1009-1020`
- `test_providers.test_new_astra_sessions_need_no_instruction_setting` — `tests/test_providers.py:1024-1035`
- `test_providers.test_anthropic_only_continues_an_output_limit` — `tests/test_providers.py:1039-1059`

## test_question_settings.py（`tests/test_question_settings.py`，150 行）

- `test_question_settings` — 模块（`tests/test_question_settings.py:1-150`）
- `test_question_settings.client` — `tests/test_question_settings.py:9-9`
- `test_question_settings.page` — `tests/test_question_settings.py:10-10`
- `test_question_settings.KEY` — `tests/test_question_settings.py:11-11`
- `test_question_settings.SWITCH` — `tests/test_question_settings.py:12-12`
- `test_question_settings.test_global_preferences_follow_existing_new_and_reopened_conversations` — `tests/test_question_settings.py:16-51`
- `test_question_settings.test_global_preferences_follow_existing_new_and_reopened_conversations.create` — `tests/test_question_settings.py:19-21`
- `test_question_settings.test_proactive_questions_and_mobile_layout` — `tests/test_question_settings.py:54-74`
- `test_question_settings.test_proactive_questions_without_an_open_conversation` — `tests/test_question_settings.py:77-91`
- `test_question_settings.test_open_terminal_reads_new_preferences_before_its_next_turn` — `tests/test_question_settings.py:94-119`
- `test_question_settings.test_global_change_during_a_tool_loop_waits_for_the_next_turn` — `tests/test_question_settings.py:122-150`
- `test_question_settings.test_global_change_during_a_tool_loop_waits_for_the_next_turn.change_during_turn` — `tests/test_question_settings.py:127-130`

## test_queue_withdrawal.py（`tests/test_queue_withdrawal.py`，28 行）

- `test_queue_withdrawal` — 模块（`tests/test_queue_withdrawal.py:1-28`）
- `test_queue_withdrawal.client` — `tests/test_queue_withdrawal.py:7-7`
- `test_queue_withdrawal.test_withdraw_a_deferred_message_by_id_keeps_its_identical_neighbor` — `tests/test_queue_withdrawal.py:10-28`

## test_release_dependencies.py（`tests/test_release_dependencies.py`，19 行）

- `test_release_dependencies` — 模块（`tests/test_release_dependencies.py:1-19`）
- `test_release_dependencies.ROOT` — `tests/test_release_dependencies.py:9-9`
- `test_release_dependencies.test_anthropic_dependency_preserves_the_supported_api_key_contract` — `tests/test_release_dependencies.py:15-19`

## test_release_workflows.py（`tests/test_release_workflows.py`，283 行）

- `test_release_workflows` — 模块（`tests/test_release_workflows.py:1-283`）
- `test_release_workflows.ROOT` — `tests/test_release_workflows.py:10-10`
- `test_release_workflows.WORKFLOWS` — `tests/test_release_workflows.py:11-11`
- `test_release_workflows.test_desktop_package_and_lockfile_versions_match_the_cli` — `tests/test_release_workflows.py:14-19`
- `test_release_workflows.job` — `tests/test_release_workflows.py:22-25`
- `test_release_workflows.test_publishers_require_the_shared_checks_on_the_release_ref` — `tests/test_release_workflows.py:29-36`
- `test_release_workflows.test_shared_checks_cover_supported_platforms_browser_runtime_install_and_dependencies` — `tests/test_release_workflows.py:39-64`
- `test_release_workflows.test_lockfile_excludes_the_reported_vulnerable_build_dependencies` — `tests/test_release_workflows.py:67-80`
- `test_release_workflows.test_desktop_build_node_requirement_matches_the_toolchain_and_docs` — `tests/test_release_workflows.py:83-93`
- `test_release_workflows.test_workflows_declare_least_privilege_permissions_and_pin_third_party_actions` — `tests/test_release_workflows.py:96-110`
- `test_release_workflows.test_signing_secrets_reach_only_the_macos_build_and_publish_drops_checkout_credentials` — `tests/test_release_workflows.py:113-126`
- `test_release_workflows.test_desktop_main_ipc_handlers_validate_trusted_sender` — `tests/test_release_workflows.py:129-137`
- `test_release_workflows.test_one_required_result_checks_skips_and_failures_without_skipping_the_workflow` — `tests/test_release_workflows.py:140-158`
- `test_release_workflows.test_packaging_uses_validated_sources_and_smoke_tests_the_native_bundle_instead_of_repeating_pytest` — `tests/test_release_workflows.py:161-172`
- `test_release_workflows.test_desktop_publishing_joins_all_platforms_and_never_lets_builders_upload` — `tests/test_release_workflows.py:175-191`
- `test_release_workflows.test_desktop_checks_use_persisted_channel_and_rosetta_architecture` — `tests/test_release_workflows.py:194-203`
- `test_release_workflows.test_linux_desktop_release_builds_and_collects_rpm_alongside_existing_formats` — `tests/test_release_workflows.py:206-231`
- `test_release_workflows.test_windows_install_and_browser_are_part_of_the_required_jobs` — `tests/test_release_workflows.py:234-242`
- `test_release_workflows.test_the_windows_installer_is_published_only_after_it_was_installed_and_started` — `tests/test_release_workflows.py:245-258`
- `test_release_workflows.test_cross_platform_smoke_uses_an_isolated_home` — `tests/test_release_workflows.py:261-266`
- `test_release_workflows.test_every_install_guide_names_the_first_release_with_windows_support` — `tests/test_release_workflows.py:269-274`
- `test_release_workflows.test_linux_bundle_starts_on_debian_12_before_packaging` — `tests/test_release_workflows.py:277-283`

## test_resume_model_window.py（`tests/test_resume_model_window.py`，197 行）

- `test_resume_model_window` — 模块（`tests/test_resume_model_window.py:1-197`）
- `test_resume_model_window.BIG` — `tests/test_resume_model_window.py:12-12`
- `test_resume_model_window.SMALL` — `tests/test_resume_model_window.py:13-13`
- `test_resume_model_window.two_windows` — `tests/test_resume_model_window.py:17-18`
- `test_resume_model_window.test_apply_run_overrides_takes_the_new_models_window` — `tests/test_resume_model_window.py:21-25`
- `test_resume_model_window.test_apply_run_overrides_keeps_a_configured_window_for_the_model` — `tests/test_resume_model_window.py:28-32`
- `test_resume_model_window.test_apply_run_overrides_effort_alone_keeps_the_window` — `tests/test_resume_model_window.py:35-39`
- `test_resume_model_window.test_effort_only_resume_preserves_an_explicit_level` — `tests/test_resume_model_window.py:42-46`
- `test_resume_model_window.test_print_resume_with_model_sends_the_new_models_window` — `tests/test_resume_model_window.py:49-69`
- `test_resume_model_window._Terminal` — `tests/test_resume_model_window.py:72-72`
- `test_resume_model_window._Terminal.isatty` — `tests/test_resume_model_window.py:73-74`
- `test_resume_model_window.test_interactive_resume_with_model_takes_the_new_models_window` — `tests/test_resume_model_window.py:77-93`
- `test_resume_model_window.test_interactive_resume_with_model_takes_the_new_models_window.run` — `tests/test_resume_model_window.py:84-87`
- `test_resume_model_window.test_apply_run_overrides_repeating_same_model_preserves_saved_settings` — `tests/test_resume_model_window.py:96-130`
- `test_resume_model_window.test_print_resume_repeating_same_model_preserves_explicit_effort` — `tests/test_resume_model_window.py:133-160`
- `test_resume_model_window.test_interactive_resume_repeating_same_model_preserves_explicit_effort` — `tests/test_resume_model_window.py:163-197`
- `test_resume_model_window.test_interactive_resume_repeating_same_model_preserves_explicit_effort.run` — `tests/test_resume_model_window.py:174-181`

## test_retry.py（`tests/test_retry.py`，316 行）

- `test_retry` — 模块（`tests/test_retry.py:1-316`）
- `test_retry.runner` — `tests/test_retry.py:16-39`
- `test_retry.runner.script` — `tests/test_retry.py:26-37`
- `test_retry.test_http_retries_end_without_spending_the_stream_budget` — `tests/test_retry.py:42-50`
- `test_retry.test_interrupted_stream_has_five_reconnections_and_preserves_input` — `tests/test_retry.py:54-62`
- `test_retry.test_unrelated_stream_validation_keeps_its_retry_budget` — `tests/test_retry.py:65-72`
- `test_retry.test_terminal_errors_do_not_retry_even_with_server_advice` — `tests/test_retry.py:77-82`
- `test_retry.test_empty_credit_balance_in_the_stream_is_not_retried` — `tests/test_retry.py:85-93`
- `test_retry.test_terminal_stream_error_codes_are_not_retried` — `tests/test_retry.py:96-102`
- `test_retry.test_remote_network_waits_past_stream_limit_and_eventually_recovers` — `tests/test_retry.py:106-112`
- `test_retry.test_unbounded_recovery_can_be_disabled_and_timeouts_are_bounded` — `tests/test_retry.py:115-125`
- `test_retry.test_cancel_interrupts_the_network_wait` — `tests/test_retry.py:128-135`
- `test_retry.test_certificate_errors_are_terminal` — `tests/test_retry.py:138-143`
- `test_retry.test_cancellation_takes_precedence_over_a_concurrent_stream_failure` — `tests/test_retry.py:146-156`
- `test_retry.test_cancellation_takes_precedence_over_a_concurrent_stream_failure.cancelled` — `tests/test_retry.py:149-151`
- `test_retry.test_local_io_errors_are_not_retried_as_network_failures` — `tests/test_retry.py:159-164`
- `test_retry.test_server_advice_is_not_clamped_and_has_a_bounded_retry_count` — `tests/test_retry.py:167-173`
- `test_retry.test_explicit_wait_cap_overrides_network_recovery` — `tests/test_retry.py:176-182`
- `test_retry.test_websocket_exhaustion_switches_transport_once` — `tests/test_retry.py:185-197`
- `test_retry.test_websocket_exhaustion_switches_transport_once.broken` — `tests/test_retry.py:189-191`
- `test_retry.test_failure_after_http_headers_uses_stream_retries` — `tests/test_retry.py:201-212`
- `test_retry.test_failure_after_http_headers_uses_stream_retries.broken` — `tests/test_retry.py:205-207`
- `test_retry.test_retry_after_accepts_dates_and_rejects_nonfinite_values` — `tests/test_retry.py:215-225`
- `test_retry.test_backoff_jitter_and_retry_configuration_limits` — `tests/test_retry.py:228-235`
- `test_retry.test_failed_reasoning_does_not_return_after_reloading_history` — `tests/test_retry.py:238-256`
- `test_retry.test_failed_reasoning_does_not_return_after_reloading_history.thinking` — `tests/test_retry.py:241-243`
- `test_retry.test_failed_reasoning_does_not_return_after_reloading_history.cut` — `tests/test_retry.py:245-247`
- `test_retry.test_failed_reasoning_does_not_return_after_reloading_history.done` — `tests/test_retry.py:249-251`
- `test_retry.test_retry_settings_validate_and_apply_to_new_sessions_only` — `tests/test_retry.py:259-280`
- `test_retry.test_image_validation_in_a_successful_stream_is_not_blindly_retried` — `tests/test_retry.py:288-294`
- `test_retry.test_a_transient_image_service_failure_keeps_the_normal_stream_retry_budget` — `tests/test_retry.py:298-304`
- `test_retry.test_http_5xx_context_overflow_is_not_retried_even_with_retry_after` — `tests/test_retry.py:307-316`

## test_rewind_preview.py（`tests/test_rewind_preview.py`，268 行）

- `test_rewind_preview` — 模块（`tests/test_rewind_preview.py:1-268`）
- `test_rewind_preview.project` — `tests/test_rewind_preview.py:9-9`
- `test_rewind_preview.conversation` — `tests/test_rewind_preview.py:12-15`
- `test_rewind_preview.message` — `tests/test_rewind_preview.py:18-25`
- `test_rewind_preview.finish` — `tests/test_rewind_preview.py:28-29`
- `test_rewind_preview.preview` — `tests/test_rewind_preview.py:32-35`
- `test_rewind_preview.test_preview_lists_owned_files_and_counts_without_changing_anything` — `tests/test_rewind_preview.py:38-63`
- `test_rewind_preview.test_preview_uses_the_selected_message_not_just_the_latest_turn` — `tests/test_rewind_preview.py:66-76`
- `test_rewind_preview.test_rewind_matches_preview_when_a_message_contains_a_line_separator` — `tests/test_rewind_preview.py:80-97`
- `test_rewind_preview.test_preview_conflict_still_allows_conversation_only` — `tests/test_rewind_preview.py:100-110`
- `test_rewind_preview.test_a_conflict_stops_the_rewind_until_forced_and_the_change_can_be_put_back` — `tests/test_rewind_preview.py:113-132`
- `test_rewind_preview.test_preview_reports_missing_unfinished_and_busy_checkpoints` — `tests/test_rewind_preview.py:135-152`
- `test_rewind_preview.test_a_checkpoint_dropped_by_undo_is_not_offered_for_rewind` — `tests/test_rewind_preview.py:155-166`
- `test_rewind_preview.test_conversation_only_never_waits_scans_or_adds_a_model_note` — `tests/test_rewind_preview.py:169-190`
- `test_rewind_preview.test_conversation_only_never_waits_scans_or_adds_a_model_note.record` — `tests/test_rewind_preview.py:182-184`
- `test_rewind_preview.test_empty_preview_does_not_capture_the_workspace` — `tests/test_rewind_preview.py:193-202`
- `test_rewind_preview.test_rewind_only_captures_owned_paths_and_rechecks_conflicts` — `tests/test_rewind_preview.py:205-227`
- `test_rewind_preview.test_rewind_only_captures_owned_paths_and_rechecks_conflicts.record` — `tests/test_rewind_preview.py:216-218`
- `test_rewind_preview.test_late_checkpoint_does_not_reinstate_a_withdrawn_message` — `tests/test_rewind_preview.py:230-259`
- `test_rewind_preview.test_an_empty_file_only_rewind_keeps_the_checkpoint` — `tests/test_rewind_preview.py:262-268`

## test_runtime.py（`tests/test_runtime.py`，1096 行）

- `test_runtime` — 模块（`tests/test_runtime.py:1-1096`）
- `test_runtime.serve` — `tests/test_runtime.py:22-25`
- `test_runtime.reply` — `tests/test_runtime.py:28-34`
- `test_runtime.test_versions_match` — `tests/test_runtime.py:38-39`
- `test_runtime.test_truncate_middle_keeps_head_and_tail` — `tests/test_runtime.py:42-46`
- `test_runtime.test_loop_runs_bash_then_finishes_and_carries_reasoning` — `tests/test_runtime.py:49-80`
- `test_runtime.test_max_turns_limits_each_headless_run_after_resume` — `tests/test_runtime.py:83-102`
- `test_runtime.test_resume_after_restart_keeps_delivered_input_without_another_user_message` — `tests/test_runtime.py:105-129`
- `test_runtime.test_max_turns_resets_for_each_submission_without_restarting` — `tests/test_runtime.py:132-145`
- `test_runtime.test_prompt_names_the_real_transcript_path` — `tests/test_runtime.py:149-164`
- `test_runtime.test_gateway_model_names_get_the_builtin_price` — `tests/test_runtime.py:167-178`
- `test_runtime.test_accounts_pin_the_gateway_deployment_but_keep_the_configured_name` — `tests/test_runtime.py:181-193`
- `test_runtime.test_api_key_is_sent_only_from_the_configured_variable` — `tests/test_runtime.py:196-214`
- `test_runtime.test_unknown_model_shows_no_cost_and_known_model_uses_builtin_price` — `tests/test_runtime.py:217-234`
- `test_runtime.test_context_suffix_edit_preserves_prefix_without_reloading_framework` — `tests/test_runtime.py:238-297`
- `test_runtime.test_context_suffix_edit_preserves_prefix_without_reloading_framework.compact_and_try_self_edit` — `tests/test_runtime.py:239-260`
- `test_runtime.test_invalid_transcript_json_keeps_the_previous_context` — `tests/test_runtime.py:300-314`
- `test_runtime.test_rejected_edit_keeps_the_new_message_and_attachment` — `tests/test_runtime.py:318-379`
- `test_runtime.test_rejected_edit_does_not_bring_back_a_rewound_message` — `tests/test_runtime.py:382-420`
- `test_runtime.test_api_rejected_transcript_edit_restores_last_accepted_context` — `tests/test_runtime.py:428-504`
- `test_runtime.test_stopped_offline_transcript_edit_stays_provisional_on_resume` — `tests/test_runtime.py:507-560`
- `test_runtime.test_add_user_context_before_restart_is_not_treated_as_offline_edit` — `tests/test_runtime.py:563-581`
- `test_runtime.test_accepted_offline_transcript_edit_updates_last_good` — `tests/test_runtime.py:584-608`
- `test_runtime.test_runner_propagates_failure_without_restart` — `tests/test_runtime.py:613-622`
- `test_runtime.test_unhandled_runtime_error_is_recorded_as_stopped` — `tests/test_runtime.py:625-633`
- `test_runtime.IMAGE_INTO_TRANSCRIPT` — `tests/test_runtime.py:637-637`
- `test_runtime.test_bash_timeout_kills_process_group` — `tests/test_runtime.py:651-659`
- `test_runtime.test_the_model_views_an_image_by_adding_it_to_the_transcript` — `tests/test_runtime.py:662-687`
- `test_runtime.test_image_order_depends_on_the_edit_not_the_caption_limit` — `tests/test_runtime.py:691-711`
- `test_runtime.test_rejected_reasoning_from_input_transformations_is_pruned_from_transcript` — `tests/test_runtime.py:715-785`
- `test_runtime.test_a_tool_that_raises_answers_the_model_instead_of_crashing` — `tests/test_runtime.py:788-802`
- `test_runtime.test_a_tool_call_left_without_a_result_is_repaired_on_resume` — `tests/test_runtime.py:805-823`
- `test_runtime.test_a_completed_tool_result_is_on_disk_before_the_next_step` — `tests/test_runtime.py:826-852`
- `test_runtime.test_tool_calls_reach_the_transcript_before_any_of_them_runs` — `tests/test_runtime.py:855-877`
- `test_runtime.test_opening_a_session_running_elsewhere_leaves_its_transcript_alone` — `tests/test_runtime.py:880-904`
- `test_runtime.test_a_reply_without_a_tool_call_ends_a_headless_run` — `tests/test_runtime.py:907-915`
- `test_runtime.test_a_reply_cut_off_by_the_output_limit_does_not_end_the_run` — `tests/test_runtime.py:918-943`
- `test_runtime.test_view_image_is_no_longer_a_tool` — `tests/test_runtime.py:946-954`
- `test_runtime.test_image_rejected_by_the_api_is_dropped_instead_of_killing_the_run` — `tests/test_runtime.py:957-995`
- `test_runtime.test_harbor_adapter_points_at_the_packaged_runtime` — `tests/test_runtime.py:999-1003`
- `test_runtime.test_the_context_estimate_after_an_edit_counts_images_not_their_bytes` — `tests/test_runtime.py:1006-1016`
- `test_runtime.test_a_second_edit_before_the_next_request_starts_from_the_first_edits_estimate` — `tests/test_runtime.py:1019-1040`
- `test_runtime.test_an_edit_counts_as_viewing_images_only_when_it_adds_images_and_nothing_else` — `tests/test_runtime.py:1043-1064`
- `test_runtime.test_a_second_edit_before_a_save_does_not_repeat_or_drop_items` — `tests/test_runtime.py:1068-1079`
- `test_runtime.test_a_second_edit_after_shortening_history_keeps_the_unsaved_tool_call_and_result` — `tests/test_runtime.py:1082-1096`

## test_saved_model_lists.py（`tests/test_saved_model_lists.py`，269 行）

- `test_saved_model_lists` — 模块（`tests/test_saved_model_lists.py:1-269`）
- `test_saved_model_lists.client` — `tests/test_saved_model_lists.py:13-13`
- `test_saved_model_lists.models` — `tests/test_saved_model_lists.py:16-19`
- `test_saved_model_lists.saved` — `tests/test_saved_model_lists.py:22-23`
- `test_saved_model_lists.test_models_operation_rejects_bad_lists_and_names_limit_and_count` — `tests/test_saved_model_lists.py:26-41`
- `test_saved_model_lists.test_models_operation_unknown_id_is_404_and_current_works_after_materializing` — `tests/test_saved_model_lists.py:44-52`
- `test_saved_model_lists.test_models_operation_cleans_dedups_removes_and_never_reaches_the_top_level` — `tests/test_saved_model_lists.py:55-65`
- `test_saved_model_lists.test_the_list_survives_every_save_path_and_never_leaks_into_sessions` — `tests/test_saved_model_lists.py:68-95`
- `test_saved_model_lists.test_delete_removes_the_list_with_the_profile` — `tests/test_saved_model_lists.py:98-102`
- `test_saved_model_lists.test_picker_routes_serve_the_saved_list_without_touching_discovery` — `tests/test_saved_model_lists.py:105-118`
- `test_saved_model_lists.test_picker_routes_serve_the_saved_list_without_touching_discovery.fail` — `tests/test_saved_model_lists.py:106-107`
- `test_saved_model_lists.test_picker_routes_discover_as_before_without_a_saved_list` — `tests/test_saved_model_lists.py:121-131`
- `test_saved_model_lists.test_an_old_session_after_an_endpoint_edit_keeps_discovering` — `tests/test_saved_model_lists.py:134-151`
- `test_saved_model_lists.test_a_gateway_session_gets_the_gateway_profiles_list` — `tests/test_saved_model_lists.py:154-166`
- `test_saved_model_lists.test_a_gateway_session_gets_the_gateway_profiles_list.fail` — `tests/test_saved_model_lists.py:155-156`
- `test_saved_model_lists.test_connection_models_stays_live_with_a_saved_list` — `tests/test_saved_model_lists.py:169-175`
- `test_saved_model_lists.test_models_scope_is_the_connection_identity_not_the_list` — `tests/test_saved_model_lists.py:178-187`
- `test_saved_model_lists.test_a_malformed_saved_list_falls_back_to_discovery` — `tests/test_saved_model_lists.py:190-198`
- `test_saved_model_lists.test_a_malformed_saved_list_is_not_reported_by_the_overview` — `tests/test_saved_model_lists.py:201-212`
- `test_saved_model_lists.test_a_rename_drops_a_hand_edited_string_instead_of_splitting_it` — `tests/test_saved_model_lists.py:215-228`
- `test_saved_model_lists.test_a_model_save_drops_a_hand_edited_number_instead_of_failing` — `tests/test_saved_model_lists.py:231-242`
- `test_saved_model_lists.test_the_terminal_model_command_uses_the_saved_list_without_fetching` — `tests/test_saved_model_lists.py:245-269`
- `test_saved_model_lists.test_the_terminal_model_command_uses_the_saved_list_without_fetching.boom` — `tests/test_saved_model_lists.py:249-251`

## test_server.py（`tests/test_server.py`，2169 行）

- `test_server` — 模块（`tests/test_server.py:1-2169`）
- `test_server.node` — `tests/test_server.py:23-26`
- `test_server.Client` — `tests/test_server.py:29-29`
- `test_server.Client.__init__` — `tests/test_server.py:30-34`
- `test_server.Client.request` — `tests/test_server.py:36-48`
- `test_server.Client.raw` — `tests/test_server.py:50-53`
- `test_server.Client.events` — `tests/test_server.py:55-69`
- `test_server.Client.events.read` — `tests/test_server.py:60-67`
- `test_server.Client.close` — `tests/test_server.py:71-73`
- `test_server.client` — `tests/test_server.py:77-80`
- `test_server.test_desktop_quit_checks_terminals_again_at_shutdown` — `tests/test_server.py:83-91`
- `test_server.project` — `tests/test_server.py:95-99`
- `test_server.test_the_overview_only_passes_valid_sidebar_limits_to_the_page` — `tests/test_server.py:102-115`
- `test_server.test_the_overview_only_passes_valid_sidebar_limits_to_the_page.limits` — `tests/test_server.py:103-106`
- `test_server.test_the_overview_asks_git_once_where_a_folder_is` — `tests/test_server.py:118-140`
- `test_server.test_a_session_started_in_the_web_interface_is_told_how_to_show_images` — `tests/test_server.py:143-153`
- `test_server.test_a_session_is_created_run_and_read_back_through_the_api` — `tests/test_server.py:156-198`
- `test_server.test_a_long_first_message_names_its_session_up_to_a_word_with_an_ellipsis` — `tests/test_server.py:201-208`
- `test_server.test_empty_chat_replies_keep_working_or_report_a_persistent_error` — `tests/test_server.py:212-247`
- `test_server.test_empty_chat_replies_keep_working_or_report_a_persistent_error.after_empty` — `tests/test_server.py:217-220`
- `test_server.test_unexpected_model_failure_survives_history_reload_and_can_resume` — `tests/test_server.py:250-278`
- `test_server.test_resume_only_accepts_the_current_failure_and_never_queues` — `tests/test_server.py:281-316`
- `test_server.test_newly_trusted_folder_can_warm_without_a_conversation` — `tests/test_server.py:319-328`
- `test_server.test_a_new_folder_is_asked_about_and_no_credentials_is_said_before_a_turn` — `tests/test_server.py:331-342`
- `test_server.test_only_the_page_that_holds_the_token_is_answered` — `tests/test_server.py:345-371`
- `test_server.test_model_icons_are_public_but_static_files_still_check_the_host` — `tests/test_server.py:374-383`
- `test_server.test_a_short_lived_ticket_authorizes_only_asset_routes` — `tests/test_server.py:386-409`
- `test_server.test_a_ticket_expires_and_a_new_one_works` — `tests/test_server.py:412-431`
- `test_server.test_a_held_ticket_is_given_more_time_only_while_it_is_good` — `tests/test_server.py:434-471`
- `test_server.test_a_held_ticket_is_given_more_time_only_while_it_is_good.renew` — `tests/test_server.py:442-444`
- `test_server.test_a_held_ticket_is_given_more_time_only_while_it_is_good.status` — `tests/test_server.py:446-452`
- `test_server.test_two_servers_keep_their_tokens_separate` — `tests/test_server.py:474-493`
- `test_server.test_the_web_command_prints_its_address_as_json_and_stops_on_an_interrupt` — `tests/test_server.py:496-524`
- `test_server.test_a_model_that_another_api_serves_is_picked_through_the_gateway` — `tests/test_server.py:527-578`
- `test_server.test_what_a_turn_changed_is_shown_undone_and_rewound` — `tests/test_server.py:581-628`
- `test_server.test_rewind_restores_pictures_only_for_the_selected_message` — `tests/test_server.py:631-644`
- `test_server.test_a_message_carries_images_and_thinking_comes_back_with_the_history` — `tests/test_server.py:647-691`
- `test_server.test_chatgpt_reuses_pending_signin_but_not_a_finished_one` — `tests/test_server.py:695-721`
- `test_server.test_chatgpt_reuses_pending_signin_but_not_a_finished_one.login` — `tests/test_server.py:699-704`
- `test_server.test_settings_are_changed_from_the_page_and_a_saved_key_is_never_sent_back` — `tests/test_server.py:724-751`
- `test_server.test_the_page_is_told_which_service_new_sessions_use_and_making_one_default_moves_it` — `tests/test_server.py:754-774`
- `test_server.test_mcp_servers_are_added_asked_and_removed_from_the_page` — `tests/test_server.py:777-793`
- `test_server.test_additional_directories_are_scoped_to_the_project_and_used_for_file_mentions` — `tests/test_server.py:796-821`
- `test_server.test_a_file_reached_through_two_folders_is_offered_once` — `tests/test_server.py:824-830`
- `test_server.test_a_session_is_exported_and_deleted_and_files_are_found_for_a_mention` — `tests/test_server.py:833-865`
- `test_server.test_the_page_comes_in_the_chosen_theme_before_any_script_runs` — `tests/test_server.py:868-877`
- `test_server.test_language_packs_are_served_from_compressed_startup_snapshots` — `tests/test_server.py:880-887`
- `test_server.test_every_file_of_the_page_is_served_and_the_page_names_them` — `tests/test_server.py:890-903`
- `test_server.test_a_turn_is_stopped_and_a_message_sent_meanwhile_is_given_back` — `tests/test_server.py:906-926`
- `test_server.test_the_sidebar_lists_projects_with_their_sessions_and_one_is_added_and_taken_off` — `tests/test_server.py:929-963`
- `test_server.test_the_sidebar_lists_projects_with_their_sessions_and_one_is_added_and_taken_off.listed` — `tests/test_server.py:947-949`
- `test_server.test_shift_enter_in_a_list_starts_the_next_item` — `tests/test_server.py:966-985`
- `test_server.test_a_reply_branches_into_a_new_chat_that_holds_the_conversation_up_to_it` — `tests/test_server.py:988-1024`
- `test_server.test_a_branch_does_not_inherit_a_journal_line_caught_mid_write` — `tests/test_server.py:1027-1054`
- `test_server.test_a_session_is_named_after_its_first_exchange_unless_the_person_named_it` — `tests/test_server.py:1057-1079`
- `test_server.test_a_session_is_listed_under_its_first_line_while_its_first_turn_runs` — `tests/test_server.py:1083-1103`
- `test_server.test_a_name_is_cleaned_of_what_models_wrap_it_in` — `tests/test_server.py:1106-1109`
- `test_server.test_a_session_is_listed_from_its_first_message_and_projects_keep_the_order_of_the_last_one` — `tests/test_server.py:1112-1140`
- `test_server.test_a_new_session_is_listed_at_once_even_while_its_first_snapshot_is_slow` — `tests/test_server.py:1143-1184`
- `test_server.test_a_new_session_is_listed_at_once_even_while_its_first_snapshot_is_slow.reply` — `tests/test_server.py:1147-1149`
- `test_server.test_an_image_the_model_shows_is_read_only_from_the_work_or_temp_folders` — `tests/test_server.py:1187-1201`
- `test_server.test_reply_images_follow_a_branch_but_not_file_previews_or_other_sessions` — `tests/test_server.py:1204-1226`
- `test_server.test_reply_image_storage_is_optional_and_only_copies_allowed_images` — `tests/test_server.py:1229-1246`
- `test_server.test_markdown_shows_a_local_image_and_leaves_one_on_the_web_a_link` — `tests/test_server.py:1249-1261`
- `test_server.test_text_turns_finish_before_slow_checkpoint_and_preserve_undo_order` — `tests/test_server.py:1265-1320`
- `test_server.test_text_turns_finish_before_slow_checkpoint_and_preserve_undo_order.first` — `tests/test_server.py:1269-1273`
- `test_server.test_text_turns_finish_before_slow_checkpoint_and_preserve_undo_order.slow` — `tests/test_server.py:1284-1288`
- `test_server.test_cli_cannot_delete_a_web_session_with_a_pending_checkpoint` — `tests/test_server.py:1323-1368`
- `test_server.test_cli_cannot_delete_a_web_session_with_a_pending_checkpoint.slow_finish` — `tests/test_server.py:1336-1339`
- `test_server.test_web_delete_waits_for_its_own_checkpoint_lock_to_be_released` — `tests/test_server.py:1371-1400`
- `test_server.test_web_delete_waits_for_its_own_checkpoint_lock_to_be_released.slow_unlock` — `tests/test_server.py:1382-1386`
- `test_server.test_web_keeps_the_session_open_while_another_instance_finishes_a_checkpoint` — `tests/test_server.py:1403-1415`
- `test_server.test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping` — `tests/test_server.py:1418-1481`
- `test_server.test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping.slow_checkpoint` — `tests/test_server.py:1429-1432`
- `test_server.test_a_stopped_turn_read_back_ends_when_it_was_stopped` — `tests/test_server.py:1484-1495`
- `test_server.test_a_model_and_effort_chosen_while_the_model_works_are_set_when_the_turn_ends` — `tests/test_server.py:1498-1528`
- `test_server.test_the_sidebar_search_finds_words_in_a_conversation_not_only_in_names` — `tests/test_server.py:1531-1545`
- `test_server.test_listed_sessions_name_their_project_for_the_quick_switcher` — `tests/test_server.py:1548-1554`
- `test_server.test_a_refused_post_closes_its_connection_so_the_next_request_is_not_read_from_its_body` — `tests/test_server.py:1557-1567`
- `test_server.test_refused_post_sends_403_before_draining_the_in_flight_body` — `tests/test_server.py:1570-1601`
- `test_server.test_refused_post_sends_403_before_draining_the_in_flight_body.observe` — `tests/test_server.py:1579-1589`
- `test_server.test_refused_body_cleanup_is_bounded_even_if_input_keeps_arriving` — `tests/test_server.py:1604-1613`
- `test_server.test_the_persons_own_command_is_stopped_by_an_interrupt` — `tests/test_server.py:1616-1627`
- `test_server.test_interrupt_stops_a_child_holding_the_pipe_after_the_shell_exits` — `tests/test_server.py:1631-1644`
- `test_server.test_two_folders_of_one_name_are_told_apart_by_the_folder_above` — `tests/test_server.py:1647-1653`
- `test_server.test_renaming_a_project_changes_only_its_display_name` — `tests/test_server.py:1656-1688`
- `test_server.test_stopped_receipt_is_already_idle_and_can_rewind` — `tests/test_server.py:1691-1726`
- `test_server.test_stopped_receipt_is_already_idle_and_can_rewind.submit` — `tests/test_server.py:1702-1710`
- `test_server.test_stopped_receipt_is_already_idle_and_can_rewind.stopped` — `tests/test_server.py:1712-1714`
- `test_server.test_rewind_explains_other_busy_conversation_but_allows_conversation_only` — `tests/test_server.py:1729-1749`
- `test_server.test_images_sent_while_working_reach_the_next_call_and_history` — `tests/test_server.py:1754-1797`
- `test_server.test_queued_images_can_be_withdrawn_or_returned_on_stop` — `tests/test_server.py:1801-1830`
- `test_server.test_queue_waits_for_the_turn_but_steer_reaches_its_next_step` — `tests/test_server.py:1834-1867`
- `test_server.test_queued_turns_use_the_model_and_effort_chosen_mid_turn` — `tests/test_server.py:1870-1897`
- `test_server.test_stop_while_file_changes_are_compared_returns_the_queued_message` — `tests/test_server.py:1900-1923`
- `test_server.test_failed_model_switch_returns_followups_instead_of_sending_to_the_old_model` — `tests/test_server.py:1926-1941`
- `test_server.test_failed_model_switch_returns_followups_instead_of_sending_to_the_old_model.reject_switch` — `tests/test_server.py:1931-1932`
- `test_server.test_overview_advertises_supported_message_modes` — `tests/test_server.py:1944-1947`
- `test_server.test_invalid_message_mode_is_rejected` — `tests/test_server.py:1950-1953`
- `test_server.test_a_failed_turn_returns_followups_it_never_started` — `tests/test_server.py:1956-1969`
- `test_server.test_failed_turn_does_not_append_an_old_steer_to_the_next_prompt` — `tests/test_server.py:1973-2003`
- `test_server.test_failed_turn_returns_only_waiting_messages_in_composer_order` — `tests/test_server.py:2006-2024`
- `test_server.test_queue_state_ids_attachment_recovery_and_exact_withdrawal` — `tests/test_server.py:2027-2055`
- `test_server.test_identical_followups_deliver_with_their_own_ids_and_empty_the_queue` — `tests/test_server.py:2058-2078`
- `test_server.test_identical_followups_deliver_with_their_own_ids_and_empty_the_queue.turn` — `tests/test_server.py:2069-2071`
- `test_server.test_a_conversation_opened_while_the_model_writes_has_the_reply_so_far` — `tests/test_server.py:2081-2108`
- `test_server.test_a_conversation_opened_while_the_model_writes_has_the_reply_so_far.opened` — `tests/test_server.py:2085-2087`
- `test_server.test_a_conversation_opened_while_the_model_writes_has_the_reply_so_far.say` — `tests/test_server.py:2089-2090`
- `test_server.test_reply_finishing_while_reading_history_is_in_the_snapshot_or_the_replay` — `tests/test_server.py:2112-2134`
- `test_server.test_reply_finishing_while_reading_history_is_in_the_snapshot_or_the_replay.finish_after_read` — `tests/test_server.py:2120-2126`
- `test_server.test_opening_before_the_assistant_record_is_written_keeps_the_stream` — `tests/test_server.py:2138-2169`
- `test_server.test_opening_before_the_assistant_record_is_written_keeps_the_stream.paused` — `tests/test_server.py:2148-2152`

## test_service_tier.py（`tests/test_service_tier.py`，158 行）

- `test_service_tier` — 模块（`tests/test_service_tier.py:1-158`）
- `test_service_tier.client` — `tests/test_service_tier.py:18-18`
- `test_service_tier.test_responses_tier_is_explicit_and_independent` — `tests/test_service_tier.py:24-34`
- `test_service_tier.test_other_providers_do_not_take_the_responses_tier` — `tests/test_service_tier.py:37-42`
- `test_service_tier.test_tier_reaches_the_wire_with_either_credential` — `tests/test_service_tier.py:48-78`
- `test_service_tier.test_rejected_tier_does_not_retry_downgrade_or_switch_credentials` — `tests/test_service_tier.py:82-108`
- `test_service_tier.test_tier_model_overrides_restore_connection_default` — `tests/test_service_tier.py:112-122`
- `test_service_tier.test_tier_profiles_and_advanced_clear_do_not_change_existing_session` — `tests/test_service_tier.py:125-142`
- `test_service_tier.test_invalid_tiers_fail_before_saving` — `tests/test_service_tier.py:147-153`
- `test_service_tier.test_future_tier_name_is_not_rewritten` — `tests/test_service_tier.py:156-158`

## test_session_connection_move.py（`tests/test_session_connection_move.py`，216 行）

- `test_session_connection_move` — 模块（`tests/test_session_connection_move.py:1-216`）
- `test_session_connection_move.services` — `tests/test_session_connection_move.py:15-29`
- `test_session_connection_move.sent_text` — `tests/test_session_connection_move.py:32-33`
- `test_session_connection_move.bearer` — `tests/test_session_connection_move.py:36-37`
- `test_session_connection_move.run` — `tests/test_session_connection_move.py:40-42`
- `test_session_connection_move.test_terminal_model_picker_moves_a_conversation` — `tests/test_session_connection_move.py:45-69`
- `test_session_connection_move.test_browser_moves_a_conversation_and_back` — `tests/test_session_connection_move.py:72-93`
- `test_session_connection_move.test_a_model_of_another_connection_chosen_mid_turn_waits_for_the_turn_to_end` — `tests/test_session_connection_move.py:96-111`
- `test_session_connection_move.test_a_queued_message_uses_the_connection_selected_during_the_first_turn` — `tests/test_session_connection_move.py:114-133`
- `test_session_connection_move.test_a_queued_message_uses_the_connection_selected_during_the_first_turn.call_model` — `tests/test_session_connection_move.py:119-123`
- `test_session_connection_move.test_a_connection_that_cannot_be_used_leaves_the_conversation_where_it_is` — `tests/test_session_connection_move.py:136-148`
- `test_session_connection_move.test_the_same_api_format_keeps_the_transcript_as_it_is` — `tests/test_session_connection_move.py:151-172`
- `test_session_connection_move.test_an_effort_the_other_connection_does_not_take_is_not_carried_over` — `tests/test_session_connection_move.py:175-181`
- `test_session_connection_move.test_terminal_model_picker_has_a_list_for_each_connection` — `tests/test_session_connection_move.py:184-216`
- `test_session_connection_move.test_terminal_model_picker_has_a_list_for_each_connection.recorded` — `tests/test_session_connection_move.py:191-193`

## test_session_history.py（`tests/test_session_history.py`，145 行）

- `test_session_history` — 模块（`tests/test_session_history.py:1-145`）
- `test_session_history.client` — `tests/test_session_history.py:8-8`
- `test_session_history.append` — `tests/test_session_history.py:11-14`
- `test_session_history.test_history_windows_match_full_replay_and_extend_the_cached_index` — `tests/test_session_history.py:17-73`
- `test_session_history.test_history_windows_match_full_replay_and_extend_the_cached_index.tracked` — `tests/test_session_history.py:55-59`
- `test_session_history.test_pages_count_all_original_image_slots_across_a_rewind` — `tests/test_session_history.py:76-103`
- `test_session_history.test_only_visible_tool_outputs_are_read` — `tests/test_session_history.py:106-125`
- `test_session_history.test_only_visible_tool_outputs_are_read.watch` — `tests/test_session_history.py:117-119`
- `test_session_history.test_oversized_turn_stays_whole_and_incomplete_result_is_retried` — `tests/test_session_history.py:128-145`

## test_session_list.py（`tests/test_session_list.py`，23 行）

- `test_session_list` — 模块（`tests/test_session_list.py:1-23`）
- `test_session_list.test_terminal_session_lists_show_when_the_user_last_wrote` — `tests/test_session_list.py:8-23`

## test_session_search.py（`tests/test_session_search.py`，145 行）

- `test_session_search` — 模块（`tests/test_session_search.py:1-145`）
- `test_session_search.conversation` — `tests/test_session_search.py:11-17`
- `test_session_search.append` — `tests/test_session_search.py:20-23`
- `test_session_search.test_search_reuses_unchanged_history_across_queries_and_restarts` — `tests/test_session_search.py:26-42`
- `test_session_search.test_search_reuses_unchanged_history_across_queries_and_restarts.observe` — `tests/test_session_search.py:34-37`
- `test_session_search.test_search_preview_keeps_the_full_match_for_highlighting` — `tests/test_session_search.py:45-52`
- `test_session_search.test_search_does_not_replay_tools_or_read_noninteractive_transcripts` — `tests/test_session_search.py:55-71`
- `test_session_search.test_search_does_not_replay_tools_or_read_noninteractive_transcripts.unexpected` — `tests/test_session_search.py:64-65`
- `test_session_search.test_append_reads_only_the_tail_then_rewind_removes_the_right_turn` — `tests/test_session_search.py:74-95`
- `test_session_search.test_search_tracks_metadata_order_limit_and_deletion` — `tests/test_session_search.py:98-113`
- `test_session_search.test_search_recovers_from_corrupt_or_unwritable_cache` — `tests/test_session_search.py:116-126`
- `test_session_search.test_concurrent_searches_share_a_build_and_skip_cancelled_work` — `tests/test_session_search.py:129-145`
- `test_session_search.test_concurrent_searches_share_a_build_and_skip_cancelled_work.count` — `tests/test_session_search.py:136-138`

## test_session_title_fallback.py（`tests/test_session_title_fallback.py`，80 行）

- `test_session_title_fallback` — 模块（`tests/test_session_title_fallback.py:1-80`）
- `test_session_title_fallback.saved_session` — `tests/test_session_title_fallback.py:11-16`
- `test_session_title_fallback.test_non_string_text_parts_are_ignored` — `tests/test_session_title_fallback.py:21-29`
- `test_session_title_fallback.test_context_only_first_message_has_no_title` — `tests/test_session_title_fallback.py:39-41`
- `test_session_title_fallback.test_readable_first_message_titles_are_unchanged` — `tests/test_session_title_fallback.py:51-53`
- `test_session_title_fallback.test_edge_case_title_keeps_other_projects_listed_and_forks_without_changing_history` — `tests/test_session_title_fallback.py:62-80`

## test_setup.py（`tests/test_setup.py`，557 行）

- `test_setup` — 模块（`tests/test_setup.py:1-557`）
- `test_setup.test_settings_that_are_not_valid_json_stop_the_command_line_and_are_never_written_over` — `tests/test_setup.py:20-31`
- `test_setup.test_settings_must_be_a_json_object` — `tests/test_setup.py:34-38`
- `test_setup.test_a_setting_is_saved_next_to_the_others` — `tests/test_setup.py:41-46`
- `test_setup.test_print_mode_without_credentials_says_how_to_get_them_and_sends_nothing` — `tests/test_setup.py:50-58`
- `test_setup.test_a_gateway_or_a_local_server_needs_no_credentials` — `tests/test_setup.py:61-65`
- `test_setup.test_a_saved_api_key_signs_requests_and_is_never_printed` — `tests/test_setup.py:68-93`
- `test_setup.test_the_only_credential_decides_the_provider_of_new_sessions` — `tests/test_setup.py:96-113`
- `test_setup.test_a_key_for_another_service_is_saved_under_the_name_config_json_uses` — `tests/test_setup.py:116-121`
- `test_setup.test_a_message_without_credentials_is_kept_in_the_input_and_nothing_is_sent` — `tests/test_setup.py:124-138`
- `test_setup.test_the_persons_own_instructions_come_before_the_projects` — `tests/test_setup.py:142-152`
- `test_setup.test_skills_are_named_with_their_description_and_the_projects_only_in_a_trusted_folder` — `tests/test_setup.py:155-183`
- `test_setup.test_skills_command_reads_shared_skill_metadata` — `tests/test_setup.py:187-200`
- `test_setup.test_skills_command_resolves_a_skill_using_personal_priority_and_project_trust` — `tests/test_setup.py:204-224`
- `test_setup.test_skills_command_keeps_an_indented_separator_in_a_skill_description` — `tests/test_setup.py:227-239`
- `test_setup.test_print_mode_expands_slash_commands_that_are_messages` — `tests/test_setup.py:243-263`
- `test_setup.test_print_mode_uses_a_trusted_projects_commands` — `tests/test_setup.py:266-278`
- `test_setup.test_print_mode_continues_the_last_session_of_the_directory` — `tests/test_setup.py:281-297`
- `test_setup.test_print_mode_fork_goes_on_in_a_copy_and_leaves_the_session_as_it_was` — `tests/test_setup.py:301-327`
- `test_setup.test_print_mode_fork_json_names_the_copy` — `tests/test_setup.py:330-345`
- `test_setup.test_print_mode_fork_works_while_the_session_is_running_elsewhere` — `tests/test_setup.py:348-363`
- `test_setup.test_print_mode_fork_copies_only_whole_journal_lines` — `tests/test_setup.py:366-389`
- `test_setup.test_print_mode_resume_gets_a_full_max_turns_budget` — `tests/test_setup.py:393-423`
- `test_setup.test_print_mode_reads_the_task_from_standard_input` — `tests/test_setup.py:426-438`
- `test_setup.test_the_json_stream_opens_with_the_session_and_closes_with_the_result` — `tests/test_setup.py:441-456`
- `test_setup.test_signing_in_over_ssh_says_how_the_browser_gets_back_and_opens_none` — `tests/test_setup.py:459-477`
- `test_setup.test_signing_in_over_ssh_says_how_the_browser_gets_back_and_opens_none.fake_login` — `tests/test_setup.py:464-466`
- `test_setup.test_json_without_a_session_still_has_one_result` — `tests/test_setup.py:482-489`
- `test_setup.test_ambiguous_resume_never_starts_a_new_session` — `tests/test_setup.py:492-497`
- `test_setup.test_headless_busy_resume_is_a_startup_error` — `tests/test_setup.py:501-518`
- `test_setup.test_headless_interrupt_finishes_the_json_stream` — `tests/test_setup.py:521-541`
- `test_setup.test_headless_missing_api_base_finishes_with_a_typed_result` — `tests/test_setup.py:544-546`
- `test_setup.test_headless_login_hint_does_not_echo_custom_configuration` — `tests/test_setup.py:549-557`

## test_shared_skills.py（`tests/test_shared_skills.py`，89 行）

- `test_shared_skills` — 模块（`tests/test_shared_skills.py:1-89`）
- `test_shared_skills.TestSharedSkills` — `tests/test_shared_skills.py:12-12`
- `test_shared_skills.TestSharedSkills.setUp` — `tests/test_shared_skills.py:13-23`
- `test_shared_skills.TestSharedSkills.test_metadata_reads_stop_at_byte_limit` — `tests/test_shared_skills.py:25-36`
- `test_shared_skills.TestSharedSkills.test_metadata_reads_stop_after_closing_delimiter` — `tests/test_shared_skills.py:38-47`
- `test_shared_skills.TestSharedSkills.test_linked_skill__keeps_alias_and_skips_broken_links` — `tests/test_shared_skills.py:49-61`
- `test_shared_skills.TestSharedSkills.test_trusted_home_keeps_managed_skill_precedence` — `tests/test_shared_skills.py:63-70`
- `test_shared_skills.TestSharedSkills.test_custom_profile_excludes_personal_roots_even_in_a_trusted_home` — `tests/test_shared_skills.py:72-75`
- `test_shared_skills.TestSharedSkills._check_custom_profile` — `tests/test_shared_skills.py:77-89`

## test_signin_refresh_during_discovery.py（`tests/test_signin_refresh_during_discovery.py`，62 行）

- `test_signin_refresh_during_discovery` — 模块（`tests/test_signin_refresh_during_discovery.py:1-62`）
- `test_signin_refresh_during_discovery.client` — `tests/test_signin_refresh_during_discovery.py:19-19`
- `test_signin_refresh_during_discovery.slow_auth` — `tests/test_signin_refresh_during_discovery.py:23-28`
- `test_signin_refresh_during_discovery.assert_sign_in_survived` — `tests/test_signin_refresh_during_discovery.py:31-38`
- `test_signin_refresh_during_discovery.test_settings_check_does_not_sign_the_person_out_on_a_slow_token_endpoint` — `tests/test_signin_refresh_during_discovery.py:41-46`
- `test_signin_refresh_during_discovery.test_new_session_picker_does_not_sign_the_person_out_on_a_slow_token_endpoint` — `tests/test_signin_refresh_during_discovery.py:49-54`
- `test_signin_refresh_during_discovery.test_freehand_models_does_not_sign_the_person_out_on_a_slow_token_endpoint` — `tests/test_signin_refresh_during_discovery.py:57-62`

## test_skill_disable_model_invocation.py（`tests/test_skill_disable_model_invocation.py`，46 行）

- `test_skill_disable_model_invocation` — 模块（`tests/test_skill_disable_model_invocation.py:1-46`）
- `test_skill_disable_model_invocation._skill` — `tests/test_skill_disable_model_invocation.py:6-10`
- `test_skill_disable_model_invocation.test_disable_model_invocation_keeps_skill_out_of_context_but_in_slash_menu` — `tests/test_skill_disable_model_invocation.py:13-29`
- `test_skill_disable_model_invocation.test_disable_model_invocation_accepts_yes_and_case` — `tests/test_skill_disable_model_invocation.py:32-36`
- `test_skill_disable_model_invocation.test_incomplete_skill_header_stays_manual_even_when_the_flag_is_beyond_the_limit` — `tests/test_skill_disable_model_invocation.py:39-46`

## test_snapshot_limits.py（`tests/test_snapshot_limits.py`，307 行）

- `test_snapshot_limits` — 模块（`tests/test_snapshot_limits.py:1-307`）
- `test_snapshot_limits.store` — `tests/test_snapshot_limits.py:15-18`
- `test_snapshot_limits.finish` — `tests/test_snapshot_limits.py:21-24`
- `test_snapshot_limits.test_growing_file_is_not_a_deletion_even_when_forced` — `tests/test_snapshot_limits.py:27-41`
- `test_snapshot_limits.test_downloads_are_excluded_but_an_ordinary_document_is_saved` — `tests/test_snapshot_limits.py:44-50`
- `test_snapshot_limits.test_growth_during_add_cannot_write_a_large_blob` — `tests/test_snapshot_limits.py:53-69`
- `test_snapshot_limits.test_growth_during_add_cannot_write_a_large_blob.race` — `tests/test_snapshot_limits.py:59-62`
- `test_snapshot_limits.test_budget_failure_does_not_publish_a_partial_checkpoint` — `tests/test_snapshot_limits.py:72-81`
- `test_snapshot_limits.test_no_new_snapshot_when_disk_space_is_low` — `tests/test_snapshot_limits.py:84-88`
- `test_snapshot_limits.test_history_bound_idle_expiry_and_live_branch` — `tests/test_snapshot_limits.py:91-111`
- `test_snapshot_limits.test_gc_only_removes_stale_temporary_objects` — `tests/test_snapshot_limits.py:114-126`
- `test_snapshot_limits.test_dry_run_does_not_clear_an_index_lock` — `tests/test_snapshot_limits.py:129-133`
- `test_snapshot_limits.test_gc_reclaims_old_blobs_without_touching_another_session` — `tests/test_snapshot_limits.py:136-158`
- `test_snapshot_limits.test_turn_shares_one_budget_and_never_falls_back_to_unsafe_undo` — `tests/test_snapshot_limits.py:161-170`
- `test_snapshot_limits.test_grown_after_turn_is_safe_even_in_force_and_single_file_restore` — `tests/test_snapshot_limits.py:173-183`
- `test_snapshot_limits.test_legacy_restore_will_not_remove_a_directory_holding_an_omitted_file` — `tests/test_snapshot_limits.py:186-195`
- `test_snapshot_limits.test_gc_respects_in_use_store_and_trash_pins` — `tests/test_snapshot_limits.py:198-211`
- `test_snapshot_limits.test_gc_skips_unknown_history_instead_of_guessing` — `tests/test_snapshot_limits.py:214-220`
- `test_snapshot_limits.test_legacy_chain_migrates_only_after_live_anchors_are_pinned` — `tests/test_snapshot_limits.py:223-246`
- `test_snapshot_limits.test_legacy_chain_migrates_only_after_live_anchors_are_pinned.windows_input` — `tests/test_snapshot_limits.py:235-238`
- `test_snapshot_limits.test_git_baseline_is_borrowed_without_spending_the_turn_budget` — `tests/test_snapshot_limits.py:249-273`
- `test_snapshot_limits.test_git_baseline_is_borrowed_without_spending_the_turn_budget.git` — `tests/test_snapshot_limits.py:252-253`
- `test_snapshot_limits.test_upgrade_reconsiders_old_one_mib_exclusions_but_respects_gitignore` — `tests/test_snapshot_limits.py:276-290`
- `test_snapshot_limits.test_nested_private_state_is_not_part_of_the_turn` — `tests/test_snapshot_limits.py:293-307`

## test_snapshot_repositories.py（`tests/test_snapshot_repositories.py`，220 行）

- `test_snapshot_repositories` — 模块（`tests/test_snapshot_repositories.py:1-220`）
- `test_snapshot_repositories.git` — `tests/test_snapshot_repositories.py:13-17`
- `test_snapshot_repositories.repository` — `tests/test_snapshot_repositories.py:20-25`
- `test_snapshot_repositories.advance` — `tests/test_snapshot_repositories.py:28-33`
- `test_snapshot_repositories.finish` — `tests/test_snapshot_repositories.py:36-37`
- `test_snapshot_repositories.contents` — `tests/test_snapshot_repositories.py:40-41`
- `test_snapshot_repositories.workspace` — `tests/test_snapshot_repositories.py:45-50`
- `test_snapshot_repositories.test_undo_checks_the_whole_plan_before_touching_any_files` — `tests/test_snapshot_repositories.py:55-76`
- `test_snapshot_repositories.test_every_restore_entry_point_protects_the_repository` — `tests/test_snapshot_repositories.py:80-91`
- `test_snapshot_repositories.test_ordinary_file_restore_does_not_block_an_unaffected_repository` — `tests/test_snapshot_repositories.py:95-115`
- `test_snapshot_repositories.test_git_files_and_linked_worktrees_are_also_protected` — `tests/test_snapshot_repositories.py:119-139`
- `test_snapshot_repositories.test_restoring_a_file_does_not_delete_a_directory_containing_a_repository` — `tests/test_snapshot_repositories.py:142-151`
- `test_snapshot_repositories.test_restoring_old_child_paths_does_not_write_into_a_new_repository` — `tests/test_snapshot_repositories.py:154-165`
- `test_snapshot_repositories.test_removing_a_symlink_to_a_repository_leaves_the_repository_alone` — `tests/test_snapshot_repositories.py:169-181`
- `test_snapshot_repositories.test_an_unreadable_directory_aborts_the_plan_before_any_changes` — `tests/test_snapshot_repositories.py:184-205`
- `test_snapshot_repositories.test_an_unreadable_directory_aborts_the_plan_before_any_changes.unreadable` — `tests/test_snapshot_repositories.py:196-200`
- `test_snapshot_repositories.test_repository_marker_uses_the_filesystems_case_rules` — `tests/test_snapshot_repositories.py:208-220`

## test_snapshot_repository_api.py（`tests/test_snapshot_repository_api.py`，61 行）

- `test_snapshot_repository_api` — 模块（`tests/test_snapshot_repository_api.py:1-61`）
- `test_snapshot_repository_api.project` — `tests/test_snapshot_repository_api.py:8-8`
- `test_snapshot_repository_api.nested_turn` — `tests/test_snapshot_repository_api.py:11-22`
- `test_snapshot_repository_api.test_restore_api_reports_the_protected_path_without_partial_changes` — `tests/test_snapshot_repository_api.py:29-39`
- `test_snapshot_repository_api.test_rewind_preview_disables_file_restore_but_conversation_only_still_works` — `tests/test_snapshot_repository_api.py:42-51`
- `test_snapshot_repository_api.test_selective_restore_still_works_after_a_blocked_undo` — `tests/test_snapshot_repository_api.py:54-61`

## test_snapshot_repository_terminal.py（`tests/test_snapshot_repository_terminal.py`，33 行）

- `test_snapshot_repository_terminal` — 模块（`tests/test_snapshot_repository_terminal.py:1-33`）
- `test_snapshot_repository_terminal.project` — `tests/test_snapshot_repository_terminal.py:12-12`
- `test_snapshot_repository_terminal.test_terminal_reports_the_protected_repository_without_exiting` — `tests/test_snapshot_repository_terminal.py:16-33`

## test_snapshot_stale_lock.py（`tests/test_snapshot_stale_lock.py`，150 行）

- `test_snapshot_stale_lock` — 模块（`tests/test_snapshot_stale_lock.py:1-150`）
- `test_snapshot_stale_lock._setup` — `tests/test_snapshot_stale_lock.py:13-19`
- `test_snapshot_stale_lock.test_stale_index_lock_is_cleaned_before_checkpoint` — `tests/test_snapshot_stale_lock.py:22-39`
- `test_snapshot_stale_lock.test_index_lock_is_not_removed_when_flock_is_not_held` — `tests/test_snapshot_stale_lock.py:42-56`
- `test_snapshot_stale_lock.test_index_lock_is_not_removed_when_flock_is_not_held.fail_flock` — `tests/test_snapshot_stale_lock.py:50-51`
- `test_snapshot_stale_lock.test_stale_index_lock_is_cleaned_before_diff_and_undo` — `tests/test_snapshot_stale_lock.py:59-74`
- `test_snapshot_stale_lock.test_timeout_cleans_up_lock_and_recovers_on_next_checkpoint` — `tests/test_snapshot_stale_lock.py:77-103`
- `test_snapshot_stale_lock.test_timeout_cleans_up_lock_and_recovers_on_next_checkpoint.flaky_run` — `tests/test_snapshot_stale_lock.py:84-89`
- `test_snapshot_stale_lock.test_repeated_timeouts_disable_snapshots_permanently` — `tests/test_snapshot_stale_lock.py:106-127`
- `test_snapshot_stale_lock.test_repeated_timeouts_disable_snapshots_permanently.always_timeout` — `tests/test_snapshot_stale_lock.py:114-118`
- `test_snapshot_stale_lock.test_transient_error_clears_disabled_once_resolved` — `tests/test_snapshot_stale_lock.py:130-150`
- `test_snapshot_stale_lock.test_transient_error_clears_disabled_once_resolved.flaky_commit` — `tests/test_snapshot_stale_lock.py:135-139`

## test_snapshots.py（`tests/test_snapshots.py`，992 行）

- `test_snapshots` — 模块（`tests/test_snapshots.py:1-992`）
- `test_snapshots.git` — `tests/test_snapshots.py:17-18`
- `test_snapshots.test_ignores_case_matches_the_file_system` — `tests/test_snapshots.py:21-26`
- `test_snapshots.test_undo_keeps_a_file_renamed_only_in_case_where_the_work_tree_ignores_case` — `tests/test_snapshots.py:29-43`
- `test_snapshots.test_undo_restores_modified_deleted_and_removes_added_files` — `tests/test_snapshots.py:46-63`
- `test_snapshots.test_a_diff_names_a_file_with_chinese_in_its_name_as_it_is` — `tests/test_snapshots.py:66-75`
- `test_snapshots.test_snapshots_never_touch_the_projects_own_repository` — `tests/test_snapshots.py:78-98`
- `test_snapshots.test_two_undos_go_back_two_turns` — `tests/test_snapshots.py:101-115`
- `test_snapshots.test_undo_is_off_in_the_home_directory` — `tests/test_snapshots.py:118-120`
- `test_snapshots.test_undo_command_in_the_repl_restores_files_and_tells_the_model` — `tests/test_snapshots.py:123-146`
- `test_snapshots.test_undo_in_the_repl_asks_before_overwriting_an_edit_and_the_next_undo_puts_it_back` — `tests/test_snapshots.py:149-179`
- `test_snapshots.test_large_files_and_what_can_be_made_again_are_left_out_and_stay_out` — `tests/test_snapshots.py:182-200`
- `test_snapshots.test_a_nested_repository_with_no_commit_yet_is_left_out_and_undo_stays_on` — `tests/test_snapshots.py:203-232`
- `test_snapshots.test_the_first_model_call_does_not_wait_for_the_snapshot_but_commands_do` — `tests/test_snapshots.py:235-264`
- `test_snapshots.test_the_first_model_call_does_not_wait_for_the_snapshot_but_commands_do.slow` — `tests/test_snapshots.py:241-245`
- `test_snapshots.objects_in` — `tests/test_snapshots.py:267-268`
- `test_snapshots.test_sessions_in_one_folder_share_one_store_and_a_repository_lends_its_objects` — `tests/test_snapshots.py:271-298`
- `test_snapshots.test_a_session_from_before_the_shared_store_keeps_its_own` — `tests/test_snapshots.py:301-313`
- `test_snapshots.turns` — `tests/test_snapshots.py:316-332`
- `test_snapshots.turns.turn` — `tests/test_snapshots.py:326-331`
- `test_snapshots.LINES` — `tests/test_snapshots.py:335-335`
- `test_snapshots.test_a_checkpoint_dropped_by_undo_cannot_be_restored` — `tests/test_snapshots.py:338-347`
- `test_snapshots.test_rewind_takes_back_only_the_turns_lines_and_keeps_edits_made_between_them` — `tests/test_snapshots.py:350-364`
- `test_snapshots.test_rewind_keeps_edits_to_other_files_when_the_turn_touched_a_name_git_reads_as_a_glob` — `tests/test_snapshots.py:367-384`
- `test_snapshots.test_the_same_lines_changed_between_turns_stop_the_rewind_until_forced_and_can_be_put_back` — `tests/test_snapshots.py:387-406`
- `test_snapshots.test_an_interrupted_index_write_keeps_the_previous_checkpoints` — `tests/test_snapshots.py:410-429`
- `test_snapshots.test_an_interrupted_index_write_keeps_the_previous_checkpoints.partial_write` — `tests/test_snapshots.py:415-417`
- `test_snapshots.test_an_interrupted_index_write_keeps_the_previous_checkpoints.failed_replace` — `tests/test_snapshots.py:419-420`
- `test_snapshots.test_a_briefly_busy_windows_index_can_be_replaced_without_losing_checkpoints` — `tests/test_snapshots.py:432-454`
- `test_snapshots.test_a_briefly_busy_windows_index_can_be_replaced_without_losing_checkpoints.busy_once` — `tests/test_snapshots.py:442-448`
- `test_snapshots.test_the_index_is_changed_while_the_snapshot_lock_is_held` — `tests/test_snapshots.py:457-469`
- `test_snapshots.test_the_index_is_changed_while_the_snapshot_lock_is_held.spy` — `tests/test_snapshots.py:462-464`
- `test_snapshots.test_undo_keeps_a_later_edit_elsewhere_in_the_file` — `tests/test_snapshots.py:472-477`
- `test_snapshots.test_files_whose_lines_cannot_be_merged_are_conflicts` — `tests/test_snapshots.py:480-489`
- `test_snapshots.test_a_file_the_person_already_put_back_is_left_alone` — `tests/test_snapshots.py:492-497`
- `test_snapshots.test_undo_preserves_line_endings_with_git_for_windows_defaults` — `tests/test_snapshots.py:501-517`
- `test_snapshots.test_windows_roots_disable_undo` — `tests/test_snapshots.py:520-525`
- `test_snapshots.test_checkout_batches_are_planned_before_removing_files` — `tests/test_snapshots.py:528-559`
- `test_snapshots.test_checkout_batches_are_planned_before_removing_files.limit` — `tests/test_snapshots.py:546-550`
- `test_snapshots.test_diff_counts_edits_without_hiding_line_endings_only_changes` — `tests/test_snapshots.py:562-579`
- `test_snapshots.test_slow_checkpoint_does_not_hold_bash_or_publish_after_timeout` — `tests/test_snapshots.py:583-644`
- `test_snapshots.test_checkpoint_wait_budget_starts_at_first_command_and_is_not_renewed` — `tests/test_snapshots.py:647-662`
- `test_snapshots.test_warm_index_is_shared_but_only_send_decides_what_undo_restores` — `tests/test_snapshots.py:665-708`
- `test_snapshots.test_warmup_requires_trust_and_skips_folders_containing_private_state` — `tests/test_snapshots.py:711-719`
- `test_snapshots.test_new_terminal_session_warms_before_the_first_message` — `tests/test_snapshots.py:722-734`
- `test_snapshots.test_a_first_command_waits_longer_for_the_snapshot_on_windows` — `tests/test_snapshots.py:738-751`
- `test_snapshots.test_late_warmup_does_not_publish_or_rewind_a_timed_out_turn` — `tests/test_snapshots.py:754-803`
- `test_snapshots.test_late_warmup_does_not_publish_or_rewind_a_timed_out_turn.pause` — `tests/test_snapshots.py:768-772`
- `test_snapshots.test_late_warmup_does_not_publish_or_rewind_a_timed_out_turn.record` — `tests/test_snapshots.py:774-779`
- `test_snapshots.test_damaged_warm_index_falls_back_to_a_normal_checkpoint` — `tests/test_snapshots.py:806-818`
- `test_snapshots.test_warm_checkpoint_refreshes_new_and_edited_files_in_one_scan` — `tests/test_snapshots.py:821-844`
- `test_snapshots.test_warm_checkpoint_refreshes_new_and_edited_files_in_one_scan.track` — `tests/test_snapshots.py:835-837`
- `test_snapshots.test_undo_does_not_delete_what_now_sits_where_a_deleted_file_was` — `tests/test_snapshots.py:848-863`
- `test_snapshots.test_undo_in_the_repl_does_not_offer_to_overwrite_a_folder_where_a_deleted_file_was` — `tests/test_snapshots.py:866-886`
- `test_snapshots.test_undo_of_a_file_turned_into_a_folder_is_not_a_conflict` — `tests/test_snapshots.py:889-897`
- `test_snapshots.test_undo_does_not_delete_an_empty_folder_where_a_deleted_file_was` — `tests/test_snapshots.py:900-909`
- `test_snapshots.test_undo_keeps_files_that_were_ignored_when_the_turn_started` — `tests/test_snapshots.py:913-920`
- `test_snapshots.test_going_back_several_turns_restores_a_formerly_ignored_file_as_far_as_it_is_known` — `tests/test_snapshots.py:923-928`
- `test_snapshots.test_undo_without_a_recorded_turn_end_and_a_single_file_revert_keep_formerly_ignored_files` — `tests/test_snapshots.py:931-943`
- `test_snapshots.test_undo_still_removes_new_files_beside_ignored_ones` — `tests/test_snapshots.py:946-951`
- `test_snapshots.test_undo_keeps_the_files_of_a_repository_without_a_commit_whose_git_folder_was_removed` — `tests/test_snapshots.py:954-961`
- `test_snapshots.test_interactive_undo_reports_snapshot_error_from_changes_since_without_dropping_checkpoint` — `tests/test_snapshots.py:964-992`

## test_state_recovery.py（`tests/test_state_recovery.py`，130 行）

- `test_state_recovery` — 模块（`tests/test_state_recovery.py:1-130`）
- `test_state_recovery.test_recover_history_without_counters` — `tests/test_state_recovery.py:12-29`
- `test_state_recovery.test_recovery_accepts_an_edited_list_but_never_overwrites_invalid_history` — `tests/test_state_recovery.py:33-44`
- `test_state_recovery.test_last_good_copy_is_validated_when_counters_are_missing` — `tests/test_state_recovery.py:47-56`
- `test_state_recovery.test_recovery_keeps_previous_command_output` — `tests/test_state_recovery.py:60-84`
- `test_state_recovery.test_missing_counters_with_budget_keeps_history_without_spending` — `tests/test_state_recovery.py:87-98`
- `test_state_recovery.test_recovery_retries_transcript_reads_without_normalizing_bytes` — `tests/test_state_recovery.py:102-130`
- `test_state_recovery.test_recovery_retries_transcript_reads_without_normalizing_bytes.in_use` — `tests/test_state_recovery.py:117-122`

## test_status_line_command.py（`tests/test_status_line_command.py`，241 行）

- `test_status_line_command` — 模块（`tests/test_status_line_command.py:1-241`）
- `test_status_line_command._command` — `tests/test_status_line_command.py:22-23`
- `test_status_line_command.test_status_line_config_parsing` — `tests/test_status_line_command.py:26-56`
- `test_status_line_command.test_periodic_status_refresh_has_a_one_second_floor` — `tests/test_status_line_command.py:59-63`
- `test_status_line_command.test_status_line_settings_do_not_change_existing_hook_timeouts` — `tests/test_status_line_command.py:66-70`
- `test_status_line_command.test_status_line_takes_the_first_line_and_clears_on_error_or_timeout` — `tests/test_status_line_command.py:73-123`
- `test_status_line_command.test_status_line_refreshes_while_idle_and_not_during_a_turn` — `tests/test_status_line_command.py:126-151`
- `test_status_line_command.test_tui_status_row_preserves_ansi_and_truncates_to_width` — `tests/test_status_line_command.py:154-182`
- `test_status_line_command.test_interactive_status_line_runs_on_start_and_post_turn_without_model_visibility` — `tests/test_status_line_command.py:185-241`

## test_steering.py（`tests/test_steering.py`，104 行）

- `test_steering` — 模块（`tests/test_steering.py:1-104`）
- `test_steering.steerable_agent` — `tests/test_steering.py:11-16`
- `test_steering.run_and_steer` — `tests/test_steering.py:19-24`
- `test_steering.run_and_steer.steer` — `tests/test_steering.py:20-22`
- `test_steering.test_a_message_sent_while_the_model_writes_steers_the_running_response` — `tests/test_steering.py:27-42`
- `test_steering.test_a_message_steered_at_a_tool_call_waits_for_the_next_call` — `tests/test_steering.py:45-56`
- `test_steering.test_a_service_without_websocket_mode_is_used_over_http` — `tests/test_steering.py:59-67`
- `test_steering.test_steering_is_on_by_default_only_for_gpt_6_at_openai_and_an_interface` — `tests/test_steering.py:70-84`
- `test_steering.test_image_messages_wait_whole_and_later_text_does_not_overtake_them` — `tests/test_steering.py:87-104`

## test_stop_under_lock.py（`tests/test_stop_under_lock.py`，207 行）

- `test_stop_under_lock` — 模块（`tests/test_stop_under_lock.py:1-207`）
- `test_stop_under_lock.journal` — `tests/test_stop_under_lock.py:22-23`
- `test_stop_under_lock.said_by_the_person` — `tests/test_stop_under_lock.py:26-27`
- `test_stop_under_lock.free` — `tests/test_stop_under_lock.py:30-36`
- `test_stop_under_lock.saved` — `tests/test_stop_under_lock.py:39-41`
- `test_stop_under_lock.stop_at_the_first_command` — `tests/test_stop_under_lock.py:44-46`
- `test_stop_under_lock.test_submit_tidies_a_stopped_turn_before_it_lets_the_lock_go` — `tests/test_stop_under_lock.py:49-67`
- `test_stop_under_lock.test_a_turn_stopped_in_the_browser_cannot_replace_one_started_in_another_window` — `tests/test_stop_under_lock.py:70-101`
- `test_stop_under_lock.test_output_shared_between_turns_goes_after_what_another_window_did` — `tests/test_stop_under_lock.py:104-116`
- `test_stop_under_lock.test_output_is_not_shared_into_a_turn_another_window_is_running` — `tests/test_stop_under_lock.py:119-144`
- `test_stop_under_lock.test_a_message_run_without_the_interface_is_tidied_once_under_the_lock` — `tests/test_stop_under_lock.py:147-169`
- `test_stop_under_lock.test_only_one_of_two_windows_gets_to_run_a_turn_at_a_time` — `tests/test_stop_under_lock.py:172-190`
- `test_stop_under_lock.test_a_turn_stopped_before_it_began_keeps_what_another_window_did` — `tests/test_stop_under_lock.py:193-207`

## test_stream_stall.py（`tests/test_stream_stall.py`，204 行）

- `test_stream_stall` — 模块（`tests/test_stream_stall.py:1-204`）
- `test_stream_stall.PING` — `tests/test_stream_stall.py:23-23`
- `test_stream_stall.COMMENT` — `tests/test_stream_stall.py:24-24`
- `test_stream_stall.SERVER_GIVES_UP_S` — `tests/test_stream_stall.py:25-25`
- `test_stream_stall._event` — `tests/test_stream_stall.py:28-29`
- `test_stream_stall.Stall` — `tests/test_stream_stall.py:32-32`
- `test_stream_stall.Stall.__init__` — `tests/test_stream_stall.py:35-38`
- `test_stream_stall.Stall.beat` — `tests/test_stream_stall.py:40-50`
- `test_stream_stall.Stall.client_gave_up` — `tests/test_stream_stall.py:52-53`
- `test_stream_stall.stall_first` — `tests/test_stream_stall.py:56-74`
- `test_stream_stall.stall_first.do_POST` — `tests/test_stream_stall.py:62-71`
- `test_stream_stall.quick` — `tests/test_stream_stall.py:77-81`
- `test_stream_stall.anthropic` — `tests/test_stream_stall.py:84-92`
- `test_stream_stall.chat` — `tests/test_stream_stall.py:95-99`
- `test_stream_stall.responses` — `tests/test_stream_stall.py:102-105`
- `test_stream_stall.test_a_stream_of_only_keepalives_times_out_and_is_retried` — `tests/test_stream_stall.py:112-123`
- `test_stream_stall.test_a_websocket_that_only_pings_times_out_and_is_retried` — `tests/test_stream_stall.py:126-156`
- `test_stream_stall.test_a_websocket_that_only_pings_times_out_and_is_retried.do_GET` — `tests/test_stream_stall.py:132-144`
- `test_stream_stall.test_a_slow_reply_between_keepalives_is_not_cut` — `tests/test_stream_stall.py:159-190`
- `test_stream_stall.test_a_slow_reply_between_keepalives_is_not_cut.do_POST` — `tests/test_stream_stall.py:165-178`
- `test_stream_stall.test_only_reply_data_resets_the_stall_watch` — `tests/test_stream_stall.py:193-204`

## test_tcp.py（`tests/test_tcp.py`，133 行）

- `test_tcp` — 模块（`tests/test_tcp.py:1-133`）
- `test_tcp.network` — `tests/test_tcp.py:15-36`
- `test_tcp.network.select` — `tests/test_tcp.py:23-25`
- `test_tcp.test_ws_stalled_addresses_share_one_deadline` — `tests/test_tcp.py:39-46`
- `test_tcp.test_only_the_winner_is_returned_with_the_original_timeout` — `tests/test_tcp.py:50-60`
- `test_tcp.test_alternate_family_gets_the_second_attempt_without_reordering_peers` — `tests/test_tcp.py:66-97`
- `test_tcp.test_alternate_family_gets_the_second_attempt_without_reordering_peers.connect` — `tests/test_tcp.py:78-80`
- `test_tcp.test_cancel_closes_pending_sockets` — `tests/test_tcp.py:100-110`
- `test_tcp.test_cancel_closes_pending_sockets.cancel` — `tests/test_tcp.py:103-105`
- `test_tcp.test_short_deadline_still_reaches_a_third_address` — `tests/test_tcp.py:114-121`
- `test_tcp.test_writable_socket_can_report_a_refusal` — `tests/test_tcp.py:124-133`

## test_terminal.py（`tests/test_terminal.py`，791 行）

- `test_terminal` — 模块（`tests/test_terminal.py:1-791`）
- `test_terminal.GROUND` — `tests/test_terminal.py:32-32`
- `test_terminal.Sized` — `tests/test_terminal.py:35-35`
- `test_terminal.Sized.__init__` — `tests/test_terminal.py:36-37`
- `test_terminal.Sized.get_size` — `tests/test_terminal.py:39-40`
- `test_terminal.Session` — `tests/test_terminal.py:43-43`
- `test_terminal.Session.__init__` — `tests/test_terminal.py:46-54`
- `test_terminal.Session.asked` — `tests/test_terminal.py:56-57`
- `test_terminal.Session.back` — `tests/test_terminal.py:59-61`
- `test_terminal.said` — `tests/test_terminal.py:64-65`
- `test_terminal.plain` — `tests/test_terminal.py:68-69`
- `test_terminal.contrast` — `tests/test_terminal.py:72-78`
- `test_terminal.contrast.lum` — `tests/test_terminal.py:73-76`
- `test_terminal.test_a_link_in_a_reply_has_the_browsers_link_colour_and_not_the_accent` — `tests/test_terminal.py:81-88`
- `test_terminal.test_the_palette_is_drawn_as_it_is_where_the_terminal_draws_every_colour` — `tests/test_terminal.py:91-107`
- `test_terminal.test_the_palette_is_drawn_as_it_is_where_the_terminal_draws_every_colour.screen` — `tests/test_terminal.py:95-96`
- `test_terminal.test_a_link_among_256_colours_is_one_of_them_and_not_the_darker_neighbour` — `tests/test_terminal.py:110-117`
- `test_terminal.test_both_palettes_follow_the_logo_and_every_colour_can_be_read` — `tests/test_terminal.py:121-134`
- `test_terminal.test_the_spectrum_is_for_the_mark_and_the_context_bar_is_one_calm_colour` — `tests/test_terminal.py:137-145`
- `test_terminal.test_the_welcome_is_the_logos_f_the_name_and_the_slogan` — `tests/test_terminal.py:148-172`
- `test_terminal.renderer` — `tests/test_terminal.py:176-178`
- `test_terminal.test_a_failed_command_shows_the_end_of_its_output_and_a_long_one_says_how_to_see_the_rest` — `tests/test_terminal.py:181-197`
- `test_terminal.test_long_lines_wrap_beside_the_thread_in_a_narrow_terminal` — `tests/test_terminal.py:200-222`
- `test_terminal.test_a_slash_command_is_echoed_without_starting_a_turn` — `tests/test_terminal.py:225-237`
- `test_terminal.test_code_blocks_use_the_palette_on_a_dark_and_on_a_light_terminal` — `tests/test_terminal.py:240-251`
- `test_terminal.test_an_answer_sent_while_the_model_works_waits_as_what_was_said` — `tests/test_terminal.py:254-263`
- `test_terminal.test_the_activity_line_names_the_running_command_and_times_it` — `tests/test_terminal.py:266-291`
- `test_terminal.input_area` — `tests/test_terminal.py:295-300`
- `test_terminal.test_the_footer_gives_up_the_least_important_first_as_the_terminal_narrows` — `tests/test_terminal.py:303-325`
- `test_terminal.test_the_command_menu_and_the_shortcuts_fit_a_narrow_terminal` — `tests/test_terminal.py:328-343`
- `test_terminal.test_pickers_keep_their_labels_whole_and_wrap_what_they_ask_about` — `tests/test_terminal.py:346-370`
- `test_terminal.test_a_secret_is_typed_unseen_and_a_wait_can_be_given_up` — `tests/test_terminal.py:373-408`
- `test_terminal.test_a_secret_is_typed_unseen_and_a_wait_can_be_given_up.ask` — `tests/test_terminal.py:374-380`
- `test_terminal.test_a_secret_is_typed_unseen_and_a_wait_can_be_given_up.wait` — `tests/test_terminal.py:398-401`
- `test_terminal.test_a_first_start_without_credentials_offers_the_ways_to_sign_in_and_takes_a_key_unseen` — `tests/test_terminal.py:412-436`
- `test_terminal.test_a_first_start_can_pick_a_service_like_deepseek_and_the_session_uses_it` — `tests/test_terminal.py:439-456`
- `test_terminal.test_a_first_start_can_pick_aimlapi_and_the_session_uses_it` — `tests/test_terminal.py:459-476`
- `test_terminal.test_a_first_start_can_pick_amazon_bedrock_and_name_its_region` — `tests/test_terminal.py:479-499`
- `test_terminal.test_a_first_start_can_pick_azure_openai_and_name_its_resource_and_deployment` — `tests/test_terminal.py:502-524`
- `test_terminal.test_a_first_start_can_pick_vertex_ai_and_only_its_project_is_asked_for` — `tests/test_terminal.py:527-550`
- `test_terminal.test_the_chatgpt_link_stands_alone_on_its_lines_and_ssh_says_how_to_come_back` — `tests/test_terminal.py:553-576`
- `test_terminal.test_the_chatgpt_link_stands_alone_on_its_lines_and_ssh_says_how_to_come_back.fake_login` — `tests/test_terminal.py:557-560`
- `test_terminal.test_login_lists_the_ways_and_esc_leaves_everything_as_it_was` — `tests/test_terminal.py:579-601`
- `test_terminal.test_a_second_key_asks_before_it_changes_the_provider_of_new_sessions` — `tests/test_terminal.py:604-619`
- `test_terminal.test_logout_removes_the_one_credential_or_asks_which` — `tests/test_terminal.py:622-643`
- `test_terminal.test_every_command_is_in_a_help_group_and_in_the_usage_document` — `tests/test_terminal.py:647-667`
- `test_terminal.test_status_names_the_credentials_and_counts_mcp_servers_and_skills` — `tests/test_terminal.py:670-685`
- `test_terminal.test_mcp_lists_the_servers_and_the_tools_of_the_one_picked` — `tests/test_terminal.py:688-711`
- `test_terminal.test_diff_shows_what_the_files_changed_since_the_last_message` — `tests/test_terminal.py:714-743`
- `test_terminal.test_copy_puts_the_models_last_reply_on_the_clipboard` — `tests/test_terminal.py:746-761`
- `test_terminal.test_a_new_session_keeps_the_folders_trust_and_a_mistyped_command_is_not_sent_to_the_model` — `tests/test_terminal.py:764-782`
- `test_terminal.test_a_link_in_a_reply_reads_as_its_words_and_address_not_as_escape_codes` — `tests/test_terminal.py:785-791`

## test_terminal_model_connections.py（`tests/test_terminal_model_connections.py`，328 行）

- `test_terminal_model_connections` — 模块（`tests/test_terminal_model_connections.py:1-328`）
- `test_terminal_model_connections.saved_connections` — `tests/test_terminal_model_connections.py:20-35`
- `test_terminal_model_connections.choose` — `tests/test_terminal_model_connections.py:38-43`
- `test_terminal_model_connections.test_pick_other_connection_by_model_or_connection_name` — `tests/test_terminal_model_connections.py:49-80`
- `test_terminal_model_connections.test_cancel_and_typing_a_model_keep_the_current_connection` — `tests/test_terminal_model_connections.py:83-96`
- `test_terminal_model_connections.test_existing_conversation_is_never_replaced_by_a_fresh_session` — `tests/test_terminal_model_connections.py:99-115`
- `test_terminal_model_connections.test_discovery_runs_in_parallel_and_skips_failed_or_unsigned_connections` — `tests/test_terminal_model_connections.py:118-156`
- `test_terminal_model_connections.test_discovery_runs_in_parallel_and_skips_failed_or_unsigned_connections.discover` — `tests/test_terminal_model_connections.py:131-137`
- `test_terminal_model_connections.test_deleted_connection_is_reported_without_replacing_the_session` — `tests/test_terminal_model_connections.py:159-170`
- `test_terminal_model_connections.test_signed_in_copilot_is_offered_even_when_current_discovery_returns_nothing` — `tests/test_terminal_model_connections.py:173-188`
- `test_terminal_model_connections.test_first_message_uses_picked_model_endpoint_and_credential` — `tests/test_terminal_model_connections.py:191-212`
- `test_terminal_model_connections.test_a_saved_model_id_up_to_the_saved_list_limit_can_be_picked` — `tests/test_terminal_model_connections.py:216-226`
- `test_terminal_model_connections.test_activation_rejects_model_ids_outside_the_saved_list_contract` — `tests/test_terminal_model_connections.py:230-235`
- `test_terminal_model_connections.test_a_session_used_by_another_client_is_preserved` — `tests/test_terminal_model_connections.py:238-254`
- `test_terminal_model_connections.test_a_session_locked_by_another_client_cannot_be_replaced` — `tests/test_terminal_model_connections.py:257-270`
- `test_terminal_model_connections.test_cancelling_slow_discovery_does_not_delay_process_exit` — `tests/test_terminal_model_connections.py:273-318`
- `test_terminal_model_connections.test_picker_standard_prices_keep_zero_separate_from_missing` — `tests/test_terminal_model_connections.py:321-328`

## test_terminal_safety.py（`tests/test_terminal_safety.py`，33 行）

- `test_terminal_safety` — 模块（`tests/test_terminal_safety.py:1-33`）
- `test_terminal_safety.CLEAR` — `tests/test_terminal_safety.py:8-8`
- `test_terminal_safety.CLIPBOARD` — `tests/test_terminal_safety.py:9-9`
- `test_terminal_safety.HYPERLINK` — `tests/test_terminal_safety.py:10-10`
- `test_terminal_safety.test_clean_keeps_text_newlines_and_tabs_but_no_terminal_sequences` — `tests/test_terminal_safety.py:13-15`
- `test_terminal_safety.test_escapes_in_a_reply_and_a_command_are_shown_as_text` — `tests/test_terminal_safety.py:18-33`

## test_terminal_startup_cleanup.py（`tests/test_terminal_startup_cleanup.py`，24 行）

- `test_terminal_startup_cleanup` — 模块（`tests/test_terminal_startup_cleanup.py:1-24`）
- `test_terminal_startup_cleanup.fcntl` — `tests/test_terminal_startup_cleanup.py:8-8`
- `test_terminal_startup_cleanup.test_failed_terminal_setup_closes_both_pty_descriptors` — `tests/test_terminal_startup_cleanup.py:12-24`
- `test_terminal_startup_cleanup.test_failed_terminal_setup_closes_both_pty_descriptors.fail` — `tests/test_terminal_startup_cleanup.py:17-18`

## test_terminal_theme.py（`tests/test_terminal_theme.py`，487 行）

- `test_terminal_theme` — 模块（`tests/test_terminal_theme.py:1-487`）
- `test_terminal_theme.test_background_replies` — `tests/test_terminal_theme.py:36-37`
- `test_terminal_theme.test_reports_can_split_at_every_byte_without_becoming_keys` — `tests/test_terminal_theme.py:42-53`
- `test_terminal_theme.test_slow_reports_survive_escape_timeout_but_escape_and_alt_keys_still_work` — `tests/test_terminal_theme.py:56-66`
- `test_terminal_theme.test_pasted_reports_remain_literal_text` — `tests/test_terminal_theme.py:70-79`
- `test_terminal_theme.Output` — `tests/test_terminal_theme.py:82-82`
- `test_terminal_theme.Output.__init__` — `tests/test_terminal_theme.py:83-84`
- `test_terminal_theme.Output.write_raw` — `tests/test_terminal_theme.py:86-87`
- `test_terminal_theme.test_negotiation_and_cleanup_restore_the_original_mode` — `tests/test_terminal_theme.py:92-113`
- `test_terminal_theme.test_late_capability_reply_does_not_override_explicit_theme` — `tests/test_terminal_theme.py:116-128`
- `test_terminal_theme.configure` — `tests/test_terminal_theme.py:133-138`
- `test_terminal_theme.test_notifications_preserve_a_draft_and_work_while_a_picker_is_open` — `tests/test_terminal_theme.py:141-176`
- `test_terminal_theme.test_auto_requests_fresh_background_without_blocking_or_eating_typeahead` — `tests/test_terminal_theme.py:179-199`
- `test_terminal_theme.test_repainting_history_preserves_scroll_selection_search_and_partial_stream` — `tests/test_terminal_theme.py:202-240`
- `test_terminal_theme.ColorTerminal` — `tests/test_terminal_theme.py:243-243`
- `test_terminal_theme.ColorTerminal.__init__` — `tests/test_terminal_theme.py:246-251`
- `test_terminal_theme.ColorTerminal._read` — `tests/test_terminal_theme.py:253-282`
- `test_terminal_theme.test_a_late_background_answer_recolours_the_trust_prompt_and_does_not_cancel_it` — `tests/test_terminal_theme.py:285-311`
- `test_terminal_theme.test_the_resume_picker_is_drawn_in_the_terminal_colours` — `tests/test_terminal_theme.py:315-335`
- `test_terminal_theme.test_fullscreen_cli_follows_or_rechecks_background_and_restores_terminal` — `tests/test_terminal_theme.py:339-373`
- `test_terminal_theme.test_exit_on_exception_disables_notifications_and_restores_parser` — `tests/test_terminal_theme.py:376-392`
- `test_terminal_theme.test_no_response_keeps_the_current_palette_and_input_usable` — `tests/test_terminal_theme.py:395-407`
- `test_terminal_theme.test_explicit_theme_at_startup_never_subscribes` — `tests/test_terminal_theme.py:411-424`
- `test_terminal_theme.test_plain_text_output_and_non_vt_input_do_not_send_terminal_queries` — `tests/test_terminal_theme.py:427-440`
- `test_terminal_theme.test_appearance_changes_while_the_model_works_do_not_interrupt_or_send_a_message` — `tests/test_terminal_theme.py:443-473`
- `test_terminal_theme.test_appearance_changes_while_the_model_works_do_not_interrupt_or_send_a_message.reply` — `tests/test_terminal_theme.py:447-450`
- `test_terminal_theme.test_other_keyboard_mouse_and_cursor_input_is_unchanged` — `tests/test_terminal_theme.py:478-487`

## test_tool_descriptions.py（`tests/test_tool_descriptions.py`，134 行）

- `test_tool_descriptions` — 模块（`tests/test_tool_descriptions.py:1-134`）
- `test_tool_descriptions.test_interactive_protocol_requires_description_and_returns_fresh_specs` — `tests/test_tool_descriptions.py:18-29`
- `test_tool_descriptions.test_question_tool_explains_how_to_match_options_to_one_question` — `tests/test_tool_descriptions.py:33-59`
- `test_tool_descriptions.test_descriptions_survive_all_providers_and_progress_toggle_without_extra_requests` — `tests/test_tool_descriptions.py:64-90`
- `test_tool_descriptions.test_headless_runs_omit_description_even_with_progress_updates` — `tests/test_tool_descriptions.py:94-108`
- `test_tool_descriptions.test_resuming_uses_the_current_interface_not_the_original_session` — `tests/test_tool_descriptions.py:111-122`
- `test_tool_descriptions.test_activity_prefers_a_bounded_plain_text_description_and_keeps_command_fallback` — `tests/test_tool_descriptions.py:125-134`

## test_transport.py（`tests/test_transport.py`，300 行）

- `test_transport` — 模块（`tests/test_transport.py:1-300`）
- `test_transport.finish_response` — `tests/test_transport.py:19-21`
- `test_transport.test_requests_stream_and_share_one_prompt_cache_key` — `tests/test_transport.py:24-35`
- `test_transport.test_replayed_done_executes_the_tool_once` — `tests/test_transport.py:39-60`
- `test_transport.test_replayed_done_executes_the_tool_once.replay` — `tests/test_transport.py:40-44`
- `test_transport.test_stream_replaces_indexed_items_but_preserves_unindexed_items` — `tests/test_transport.py:63-70`
- `test_transport.test_stream_replaces_indexed_items_but_preserves_unindexed_items.done` — `tests/test_transport.py:64-65`
- `test_transport.test_stream_off_and_cache_key_off_send_plain_requests` — `tests/test_transport.py:73-81`
- `test_transport.test_usage_limit_stops_without_retrying` — `tests/test_transport.py:84-106`
- `test_transport.test_failure_inside_the_stream` — `tests/test_transport.py:111-139`
- `test_transport.test_a_stream_that_ends_early_is_retried` — `tests/test_transport.py:142-164`
- `test_transport.test_chatgpt_sign_in_forces_streaming_and_drops_rejected_fields` — `tests/test_transport.py:167-181`
- `test_transport.test_api_key_is_used_when_auto_finds_no_sign_in` — `tests/test_transport.py:184-193`
- `test_transport.test_401_refreshes_the_sign_in_once_and_retries` — `tests/test_transport.py:196-223`
- `test_transport.test_signed_out_run_stops_with_a_login_hint` — `tests/test_transport.py:226-235`
- `test_transport.test_a_stream_without_content_type_is_read_as_a_stream` — `tests/test_transport.py:238-255`
- `test_transport.test_an_unreadable_response_is_retried_once_then_reported` — `tests/test_transport.py:258-285`
- `test_transport.test_an_https_request_reaches_the_network_on_every_python` — `tests/test_transport.py:288-300`

## test_trust.py（`tests/test_trust.py`，153 行）

- `test_trust` — 模块（`tests/test_trust.py:1-153`）
- `test_trust.outputs` — `tests/test_trust.py:19-20`
- `test_trust.test_the_tool_is_bash_with_a_command_description_and_timeout` — `tests/test_trust.py:24-31`
- `test_trust.test_commands_run_with_the_persons_permissions` — `tests/test_trust.py:34-46`
- `test_trust.test_a_new_session_records_whether_its_folder_is_trusted` — `tests/test_trust.py:50-62`
- `test_trust.test_a_trust_entry_edited_by_hand_into_something_else_is_asked_again` — `tests/test_trust.py:66-73`
- `test_trust.test_the_trust_question_says_there_is_no_sandbox_and_records_the_answer` — `tests/test_trust.py:76-89`
- `test_trust.test_an_untrusted_folders_agents_md_is_left_out` — `tests/test_trust.py:92-95`
- `test_trust.test_print_mode_in_an_undecided_folder_writes_and_leaves_its_instructions_out` — `tests/test_trust.py:98-113`
- `test_trust.test_print_mode_in_a_folder_without_instructions_says_nothing_about_trust` — `tests/test_trust.py:116-124`
- `test_trust.test_the_sandbox_flags_are_gone` — `tests/test_trust.py:128-131`
- `test_trust.test_looking_at_a_repository_does_not_run_its_fsmonitor` — `tests/test_trust.py:135-153`

## test_tui.py（`tests/test_tui.py`，381 行）

- `test_tui` — 模块（`tests/test_tui.py:1-381`）
- `test_tui.PNG` — `tests/test_tui.py:22-22`
- `test_tui.STYLE` — `tests/test_tui.py:23-23`
- `test_tui.pick` — `tests/test_tui.py:26-29`
- `test_tui.test_select_moves_with_arrows_filters_by_typing_and_cancels` — `tests/test_tui.py:32-38`
- `test_tui.test_pasted_text_and_images_become_placeholders_that_expand_when_sent` — `tests/test_tui.py:41-53`
- `test_tui.test_clipboard_image_on_macos` — `tests/test_tui.py:56-67`
- `test_tui.test_clipboard_image_on_macos.fake_run` — `tests/test_tui.py:57-61`
- `test_tui.test_replies_have_no_padding_around_them` — `tests/test_tui.py:70-77`
- `test_tui.test_html_export_has_messages_commands_output_and_images` — `tests/test_tui.py:80-94`
- `test_tui.test_replay_keeps_long_replies_and_pasted_context_tags` — `tests/test_tui.py:97-129`
- `test_tui.test_a_paste_without_text_attaches_the_clipboard_image_or_says_why_not` — `tests/test_tui.py:132-150`
- `test_tui.test_a_paste_without_text_attaches_the_clipboard_image_or_says_why_not.broken` — `tests/test_tui.py:146-147`
- `test_tui.test_an_empty_paste_in_the_terminal_puts_the_image_in_the_input` — `tests/test_tui.py:153-170`
- `test_tui.test_a_clipboard_that_cannot_be_read_is_not_an_empty_one` — `tests/test_tui.py:173-193`
- `test_tui.test_a_clipboard_that_cannot_be_read_is_not_an_empty_one.slow` — `tests/test_tui.py:174-175`
- `test_tui.test_a_clipboard_that_cannot_be_read_is_not_an_empty_one.absent` — `tests/test_tui.py:177-178`
- `test_tui.test_no_image_hint_does_not_suggest_mac_shortcuts_on_windows` — `tests/test_tui.py:196-202`
- `test_tui.TABBED` — `tests/test_tui.py:205-205`
- `test_tui.TAB_ROWS` — `tests/test_tui.py:206-206`
- `test_tui.test_select_tabs_show_one_list_at_a_time_and_arrows_move_between_them` — `tests/test_tui.py:209-217`
- `test_tui.test_select_tabs_search_every_list_and_name_the_list_typed_in` — `tests/test_tui.py:220-229`
- `test_tui.test_picker_body_draws_the_tabs_the_search_and_an_empty_list` — `tests/test_tui.py:232-247`
- `test_tui.test_picker_body_draws_the_tabs_the_search_and_an_empty_list.text` — `tests/test_tui.py:233-234`
- `test_tui.test_jumping_to_a_message_does_not_deadlock_with_output_being_printed` — `tests/test_tui.py:250-261`
- `test_tui.linked` — `tests/test_tui.py:264-279`
- `test_tui.linked.click` — `tests/test_tui.py:274-278`
- `test_tui.test_a_click_on_a_links_words_or_its_address_opens_it` — `tests/test_tui.py:282-300`
- `test_tui.test_a_link_can_be_clicked_where_rich_takes_the_terminal_for_a_legacy_windows_console` — `tests/test_tui.py:303-318`
- `test_tui.test_selecting_text_over_a_link_copies_it_and_opens_nothing` — `tests/test_tui.py:321-330`
- `test_tui.test_only_a_web_link_the_renderer_made_can_be_opened` — `tests/test_tui.py:333-353`
- `test_tui.test_a_link_is_opened_by_the_desktop_where_there_is_one` — `tests/test_tui.py:356-374`
- `test_tui.test_a_link_whose_words_are_its_address_is_shown_once` — `tests/test_tui.py:377-381`

## test_tui_audit.py（`tests/test_tui_audit.py`，237 行）

- `test_tui_audit` — 模块（`tests/test_tui_audit.py:1-237`）
- `test_tui_audit.test_killing_part_of_a_paste_removes_the_whole_token_and_yanks_it_intact` — `tests/test_tui_audit.py:21-38`
- `test_tui_audit.test_typing_inside_a_collapsed_paste_preserves_the_original_and_the_new_text` — `tests/test_tui_audit.py:41-54`
- `test_tui_audit.test_editor_receives_the_pasted_body_to_edit_not_its_placeholder` — `tests/test_tui_audit.py:57-71`
- `test_tui_audit.test_image_tokens_and_multiple_pastes_stay_whole_under_document_edits` — `tests/test_tui_audit.py:74-82`
- `test_tui_audit.test_removing_the_first_token_preserves_the_next_and_undo_redo_restore_complete_documents` — `tests/test_tui_audit.py:85-94`
- `test_tui_audit.test_cutting_a_partial_selection_copies_the_whole_token_for_yank` — `tests/test_tui_audit.py:97-101`
- `test_tui_audit.test_returning_a_paste_before_a_pasted_draft_preserves_both_placeholders` — `tests/test_tui_audit.py:104-117`
- `test_tui_audit.test_vi_word_delete_and_put_preserve_a_paste_and_the_next_token` — `tests/test_tui_audit.py:121-139`
- `test_tui_audit.test_unknown_commands_with_arguments_stay_in_the_input_and_do_not_call_the_model` — `tests/test_tui_audit.py:143-152`
- `test_tui_audit.test_a_leading_space_sends_literal_text_and_absolute_paths_remain_messages` — `tests/test_tui_audit.py:157-165`
- `test_tui_audit.test_a_failed_request_returns_all_pending_messages_before_the_draft_and_clears_the_inbox` — `tests/test_tui_audit.py:170-223`
- `test_tui_audit.test_small_picker_keeps_the_selected_choice_and_cancel_hint_visible` — `tests/test_tui_audit.py:226-237`

## test_tui_details.py（`tests/test_tui_details.py`，324 行）

- `test_tui_details` — 模块（`tests/test_tui_details.py:1-324`）
- `test_tui_details.screen` — `tests/test_tui_details.py:19-25`
- `test_tui_details.shown` — `tests/test_tui_details.py:28-29`
- `test_tui_details.test_a_command_stopped_with_esc_reads_as_ran_and_stopped` — `tests/test_tui_details.py:32-39`
- `test_tui_details.test_a_paste_counts_its_lines_as_an_editor_does` — `tests/test_tui_details.py:42-43`
- `test_tui_details.test_a_long_message_keeps_its_end_in_sight` — `tests/test_tui_details.py:46-50`
- `test_tui_details.test_at_suggestions_leave_out_what_tools_wrote` — `tests/test_tui_details.py:53-61`
- `test_tui_details.test_your_own_command_shows_most_of_its_output` — `tests/test_tui_details.py:64-70`
- `test_tui_details.test_context_says_whether_it_was_edited` — `tests/test_tui_details.py:73-88`
- `test_tui_details.test_a_command_typed_while_a_command_runs_leaves_its_line_to_finish` — `tests/test_tui_details.py:91-102`
- `test_tui_details.test_usage_tells_this_sessions_use_and_names_the_chatgpt_page_only_with_that_sign_in` — `tests/test_tui_details.py:105-116`
- `test_tui_details.test_up_brings_cleared_text_back_before_the_next_repaint` — `tests/test_tui_details.py:119-147`
- `test_tui_details.test_esc_esc_clears_the_input_and_up_brings_it_back` — `tests/test_tui_details.py:150-170`
- `test_tui_details.test_messages_a_stop_left_unsent_go_back_into_the_input_before_what_is_typed` — `tests/test_tui_details.py:173-195`
- `test_tui_details.test_up_on_an_empty_input_takes_back_a_queued_message_before_the_model_reads_it` — `tests/test_tui_details.py:198-219`
- `test_tui_details.test_ctrl_r_searches_what_was_sent_and_puts_the_pick_in_the_input` — `tests/test_tui_details.py:222-248`
- `test_tui_details.test_ctrl_g_writes_the_message_in_the_editor_and_shift_enter_is_a_new_line` — `tests/test_tui_details.py:251-274`
- `test_tui_details.test_a_failing_command_is_said_and_a_typo_is_not_turned_into_another_command` — `tests/test_tui_details.py:277-299`
- `test_tui_details.test_a_model_name_the_service_does_not_list_is_asked_about_not_saved` — `tests/test_tui_details.py:302-324`

## test_tui_fixes.py（`tests/test_tui_fixes.py`，910 行）

- `test_tui_fixes` — 模块（`tests/test_tui_fixes.py:1-910`）
- `test_tui_fixes.DARK` — `tests/test_tui_fixes.py:31-31`
- `test_tui_fixes.Sized` — `tests/test_tui_fixes.py:34-34`
- `test_tui_fixes.Sized.__init__` — `tests/test_tui_fixes.py:35-36`
- `test_tui_fixes.Sized.get_size` — `tests/test_tui_fixes.py:38-39`
- `test_tui_fixes.host` — `tests/test_tui_fixes.py:42-43`
- `test_tui_fixes.plain` — `tests/test_tui_fixes.py:46-47`
- `test_tui_fixes.screen` — `tests/test_tui_fixes.py:50-56`
- `test_tui_fixes.said` — `tests/test_tui_fixes.py:59-60`
- `test_tui_fixes.asked` — `tests/test_tui_fixes.py:63-64`
- `test_tui_fixes.back` — `tests/test_tui_fixes.py:67-68`
- `test_tui_fixes.started` — `tests/test_tui_fixes.py:71-76`
- `test_tui_fixes.test_the_models_command_shows_the_end_of_its_output_while_it_runs_and_ctrl_o_all_of_it` — `tests/test_tui_fixes.py:80-94`
- `test_tui_fixes.test_ctrl_o_shows_a_running_command_whole_with_every_line_of_a_heredoc` — `tests/test_tui_fixes.py:97-111`
- `test_tui_fixes.test_your_own_command_streams_its_output_to_the_screen` — `tests/test_tui_fixes.py:114-139`
- `test_tui_fixes.test_a_picker_open_during_a_turn_is_drawn_again_as_the_log_grows` — `tests/test_tui_fixes.py:143-162`
- `test_tui_fixes.test_backspace_takes_a_paste_placeholder_out_whole_and_the_history_keeps_the_text` — `tests/test_tui_fixes.py:166-188`
- `test_tui_fixes.test_a_retry_counts_down_and_says_what_the_service_said` — `tests/test_tui_fixes.py:192-207`
- `test_tui_fixes.test_transport_fallback_is_shown_once_without_a_retry_count` — `tests/test_tui_fixes.py:210-220`
- `test_tui_fixes.test_a_refused_connection_to_this_machine_is_said_soon_with_what_to_start` — `tests/test_tui_fixes.py:223-242`
- `test_tui_fixes.test_a_refused_key_is_fixed_with_login_in_the_terminal` — `tests/test_tui_fixes.py:245-251`
- `test_tui_fixes.test_a_resumed_session_reads_as_it_did_live` — `tests/test_tui_fixes.py:255-278`
- `test_tui_fixes.long_session` — `tests/test_tui_fixes.py:281-293`
- `test_tui_fixes.test_a_long_session_shows_its_last_steps_and_ctrl_o_draws_the_rest` — `tests/test_tui_fixes.py:296-316`
- `test_tui_fixes.test_images_are_counted_in_words` — `tests/test_tui_fixes.py:319-325`
- `test_tui_fixes.test_new_starts_on_a_clean_page_and_keeps_this_processes_model_and_effort` — `tests/test_tui_fixes.py:329-342`
- `test_tui_fixes.test_rows_with_wide_characters_line_up_in_pickers_and_the_menu` — `tests/test_tui_fixes.py:346-357`
- `test_tui_fixes.test_the_editor_opens_at_the_end_of_what_is_typed` — `tests/test_tui_fixes.py:361-369`
- `test_tui_fixes.footer` — `tests/test_tui_fixes.py:373-377`
- `test_tui_fixes.test_the_footer_keeps_the_cost_and_the_hint_before_the_bar_and_shell_mode_has_one_mark` — `tests/test_tui_fixes.py:380-389`
- `test_tui_fixes.test_esc_leaves_the_key_question_at_once` — `tests/test_tui_fixes.py:393-404`
- `test_tui_fixes.test_status_names_the_key_in_use_the_way_the_credentials_list_does` — `tests/test_tui_fixes.py:408-420`
- `test_tui_fixes.test_diff_all_covers_the_whole_session_and_says_which_range` — `tests/test_tui_fixes.py:424-438`
- `test_tui_fixes.test_a_drag_copies_the_text_not_the_thread_and_a_double_click_takes_a_word` — `tests/test_tui_fixes.py:442-466`
- `test_tui_fixes.test_a_copy_joins_what_was_wrapped_to_the_width_and_leaves_out_what_is_drawn_beside_it` — `tests/test_tui_fixes.py:469-493`
- `test_tui_fixes.test_a_drag_takes_the_cell_it_ends_on_and_a_click_takes_nothing` — `tests/test_tui_fixes.py:496-510`
- `test_tui_fixes.test_theme_auto_keeps_the_last_reported_palette_until_a_new_reply` — `tests/test_tui_fixes.py:514-523`
- `test_tui_fixes.test_undo_asks_with_keeping_the_files_first` — `tests/test_tui_fixes.py:527-542`
- `test_tui_fixes.test_ctrl_d_while_the_model_works_asks_in_a_flash_not_in_the_conversation` — `tests/test_tui_fixes.py:545-557`
- `test_tui_fixes.test_resizing_while_scrolled_back_keeps_the_place` — `tests/test_tui_fixes.py:560-570`
- `test_tui_fixes.test_folders_are_offered_after_an_at_sign` — `tests/test_tui_fixes.py:573-578`
- `test_tui_fixes.test_the_history_puts_this_folders_messages_first` — `tests/test_tui_fixes.py:581-588`
- `test_tui_fixes.test_the_headless_summary_is_one_line_the_terminal_wraps` — `tests/test_tui_fixes.py:591-601`
- `test_tui_fixes.test_a_backslash_before_the_cursor_starts_a_new_line` — `tests/test_tui_fixes.py:604-616`
- `test_tui_fixes.test_the_model_picker_takes_a_name_it_does_not_list` — `tests/test_tui_fixes.py:619-635`
- `test_tui_fixes.test_fork_goes_on_in_a_copy_and_leaves_the_session_as_it_was` — `tests/test_tui_fixes.py:639-656`
- `test_tui_fixes.test_vim_keys_in_the_input` — `tests/test_tui_fixes.py:659-685`
- `test_tui_fixes.test_search_measures_dense_matches_in_one_pass` — `tests/test_tui_fixes.py:688-709`
- `test_tui_fixes.test_search_measures_dense_matches_in_one_pass.measure` — `tests/test_tui_fixes.py:698-701`
- `test_tui_fixes.test_search_marks_the_matches_and_moves_between_them` — `tests/test_tui_fixes.py:712-735`
- `test_tui_fixes.test_alt_up_and_down_move_between_your_messages_and_end_goes_to_the_newest` — `tests/test_tui_fixes.py:738-755`
- `test_tui_fixes.test_resume_lists_this_folder_then_every_folder_and_renames_and_deletes` — `tests/test_tui_fixes.py:758-795`
- `test_tui_fixes.test_commands_of_your_own_are_in_the_menu_and_send_their_text` — `tests/test_tui_fixes.py:798-819`
- `test_tui_fixes.test_copy_takes_an_earlier_reply_or_a_code_block` — `tests/test_tui_fixes.py:822-841`
- `test_tui_fixes.test_ctrl_r_searches_what_was_sent_while_the_model_works_and_ctrl_l_redraws` — `tests/test_tui_fixes.py:844-863`
- `test_tui_fixes.test_leaving_says_the_tokens_and_the_cost` — `tests/test_tui_fixes.py:866-874`
- `test_tui_fixes.test_a_reply_stopped_midway_is_kept_for_the_model_as_in_the_browser` — `tests/test_tui_fixes.py:877-894`
- `test_tui_fixes.test_the_model_list_is_kept_and_fetched_again_behind_it_when_old` — `tests/test_tui_fixes.py:897-910`

## test_tui_mouse_selection.py（`tests/test_tui_mouse_selection.py`，128 行）

- `test_tui_mouse_selection` — 模块（`tests/test_tui_mouse_selection.py:1-128`）
- `test_tui_mouse_selection.log_with` — `tests/test_tui_mouse_selection.py:13-19`
- `test_tui_mouse_selection.send` — `tests/test_tui_mouse_selection.py:22-24`
- `test_tui_mouse_selection.drag` — `tests/test_tui_mouse_selection.py:27-35`
- `test_tui_mouse_selection.test_a_drag_over_cjk_text_selects_the_pointered_cells` — `tests/test_tui_mouse_selection.py:38-41`
- `test_tui_mouse_selection.test_reverse_drag_without_move_includes_emoji_on_legacy_mouse_up` — `tests/test_tui_mouse_selection.py:44-51`
- `test_tui_mouse_selection.test_the_release_cell_is_part_of_the_selection` — `tests/test_tui_mouse_selection.py:54-60`
- `test_tui_mouse_selection.test_non_left_click_leaves_selection_and_clipboard_unchanged` — `tests/test_tui_mouse_selection.py:64-77`
- `test_tui_mouse_selection.test_a_double_click_on_a_cjk_word_takes_the_word` — `tests/test_tui_mouse_selection.py:80-89`
- `test_tui_mouse_selection.test_a_double_click_on_an_ascii_word_copies_the_whole_word` — `tests/test_tui_mouse_selection.py:92-101`
- `test_tui_mouse_selection.test_a_drag_after_wide_characters_lines_up_with_the_pointer` — `tests/test_tui_mouse_selection.py:104-107`
- `test_tui_mouse_selection.test_a_click_on_the_edge_without_moving_does_not_scroll_the_log` — `tests/test_tui_mouse_selection.py:111-120`
- `test_tui_mouse_selection.test_a_mouse_event_below_the_lines_does_not_fail` — `tests/test_tui_mouse_selection.py:123-128`

## test_updates.py（`tests/test_updates.py`，172 行）

- `test_updates` — 模块（`tests/test_updates.py:1-172`）
- `test_updates.NEWER` — `tests/test_updates.py:13-13`
- `test_updates.publish` — `tests/test_updates.py:17-27`
- `test_updates.publish.publish` — `tests/test_updates.py:24-25`
- `test_updates.check` — `tests/test_updates.py:30-35`
- `test_updates.test_a_newer_release_is_named_with_the_command_that_installs_it` — `tests/test_updates.py:38-41`
- `test_updates.test_a_release_that_is_not_newer_or_not_a_plain_version_is_not_offered` — `tests/test_updates.py:45-48`
- `test_updates.test_versions_compare_as_numbers` — `tests/test_updates.py:51-55`
- `test_updates.test_trailing_zeros_do_not_make_a_new_release` — `tests/test_updates.py:58-62`
- `test_updates.test_oversized_cached_version_does_not_interrupt_startup` — `tests/test_updates.py:65-71`
- `test_updates.test_the_check_runs_once_a_day` — `tests/test_updates.py:74-79`
- `test_updates.test_sessions_that_start_together_check_once` — `tests/test_updates.py:82-101`
- `test_updates.test_sessions_that_start_together_check_once.count` — `tests/test_updates.py:85-87`
- `test_updates.test_sessions_that_start_together_check_once.together` — `tests/test_updates.py:92-94`
- `test_updates.test_a_failed_check_is_silent_and_waits_for_the_next_day` — `tests/test_updates.py:104-110`
- `test_updates.test_a_slow_index_does_not_delay_the_start` — `tests/test_updates.py:113-125`
- `test_updates.test_a_slow_index_does_not_delay_the_start.slow` — `tests/test_updates.py:116-118`
- `test_updates.test_a_damaged_state_file_counts_as_no_check` — `tests/test_updates.py:129-134`
- `test_updates.test_turned_off_there_is_no_check_and_no_line` — `tests/test_updates.py:138-149`
- `test_updates.test_the_terminal_shows_the_line_and_checks_at_start` — `tests/test_updates.py:152-162`
- `test_updates.test_a_headless_run_does_not_check` — `tests/test_updates.py:165-172`
- `test_updates.test_a_headless_run_does_not_check.refuse` — `tests/test_updates.py:166-167`

## test_upstream_faults.py（`tests/test_upstream_faults.py`，136 行）

- `test_upstream_faults` — 模块（`tests/test_upstream_faults.py:1-136`）
- `test_upstream_faults.anthropic_session` — `tests/test_upstream_faults.py:11-14`
- `test_upstream_faults.fast` — `tests/test_upstream_faults.py:17-20`
- `test_upstream_faults.test_a_claude_stream_cut_before_message_stop_is_retried_not_kept` — `tests/test_upstream_faults.py:23-34`
- `test_upstream_faults.test_claude_requests_leave_out_what_the_api_rejects` — `tests/test_upstream_faults.py:37-64`
- `test_upstream_faults.finished` — `tests/test_upstream_faults.py:67-71`
- `test_upstream_faults.test_responses_200_bodies_that_are_not_a_finished_response_are_retried` — `tests/test_upstream_faults.py:74-85`
- `test_upstream_faults.test_responses_requests_leave_out_reasoning_that_cannot_verify` — `tests/test_upstream_faults.py:88-98`
- `test_upstream_faults.chat_session` — `tests/test_upstream_faults.py:101-104`
- `test_upstream_faults.test_chat_json_replies_that_are_not_finished_are_retried` — `tests/test_upstream_faults.py:107-122`
- `test_upstream_faults.test_chat_requests_leave_out_empty_assistant_messages` — `tests/test_upstream_faults.py:125-136`

## test_user_input.py（`tests/test_user_input.py`，1064 行）

- `test_user_input` — 模块（`tests/test_user_input.py:1-1064`）
- `test_user_input.QUESTIONS` — `tests/test_user_input.py:17-17`
- `test_user_input.skip_file_checkpoints` — `tests/test_user_input.py:21-23`
- `test_user_input.ask` — `tests/test_user_input.py:26-27`
- `test_user_input.start` — `tests/test_user_input.py:30-39`
- `test_user_input.tool_results` — `tests/test_user_input.py:42-43`
- `test_user_input.result` — `tests/test_user_input.py:46-47`
- `test_user_input.wait_for_first` — `tests/test_user_input.py:50-52`
- `test_user_input.test_async_question_does_not_block_and_late_answer_is_a_new_message` — `tests/test_user_input.py:55-78`
- `test_user_input.test_an_answer_taken_back_before_the_model_reads_it_opens_its_question_again` — `tests/test_user_input.py:81-105`
- `test_user_input.test_sync_question_waits_for_valid_answer_not_a_queued_message` — `tests/test_user_input.py:108-134`
- `test_user_input.test_terminal_question_opens_by_itself_once_typing_pauses_and_keeps_the_draft` — `tests/test_user_input.py:137-174`
- `test_user_input.test_terminal_question_opens_by_itself_once_typing_pauses_and_keeps_the_draft.asks` — `tests/test_user_input.py:142-144`
- `test_user_input.test_terminal_card_lists_the_choices_once_it_is_left` — `tests/test_user_input.py:177-212`
- `test_user_input.test_terminal_highlight_is_not_an_answer_until_enter_or_its_number` — `tests/test_user_input.py:215-267`
- `test_user_input.test_terminal_questions_can_be_answered_with_the_mouse` — `tests/test_user_input.py:270-312`
- `test_user_input.test_terminal_one_click_sends_the_answer_to_a_single_question` — `tests/test_user_input.py:315-325`
- `test_user_input.test_terminal_declines_the_whole_request` — `tests/test_user_input.py:329-352`
- `test_user_input.test_terminal_answer_key_can_be_changed` — `tests/test_user_input.py:356-382`
- `test_user_input.test_terminal_answer_key_is_f2_when_the_setting_names_a_key_the_input_needs` — `tests/test_user_input.py:385-405`
- `test_user_input.answering` — `tests/test_user_input.py:408-414`
- `test_user_input.left` — `tests/test_user_input.py:417-423`
- `test_user_input.shown` — `tests/test_user_input.py:426-433`
- `test_user_input.reviewing` — `tests/test_user_input.py:436-439`
- `test_user_input.plain` — `tests/test_user_input.py:442-443`
- `test_user_input.rows` — `tests/test_user_input.py:446-450`
- `test_user_input.click` — `tests/test_user_input.py:453-461`
- `test_user_input.test_terminal_arrows_and_tab_move_between_questions_and_keep_each_answer` — `tests/test_user_input.py:464-508`
- `test_user_input.test_terminal_submit_goes_to_the_unanswered_question_and_leaving_keeps_what_was_typed` — `tests/test_user_input.py:511-542`
- `test_user_input.test_terminal_thread_shows_each_answer_under_its_question_and_worked_for_leaves_the_wait_out` — `tests/test_user_input.py:545-568`
- `test_user_input.drafted_terminal` — `tests/test_user_input.py:571-592`
- `test_user_input.drafted_terminal.finish` — `tests/test_user_input.py:575-577`
- `test_user_input.test_terminal_shows_a_late_answer_as_the_persons_reply_and_a_skip_with_its_question` — `tests/test_user_input.py:595-623`
- `test_user_input.test_terminal_up_takes_an_answer_back_to_its_question_not_into_the_input` — `tests/test_user_input.py:626-651`
- `test_user_input.test_stop_releases_the_wait_and_rejects_late_answers` — `tests/test_user_input.py:654-667`
- `test_user_input.test_invalid_request_and_explicit_skip` — `tests/test_user_input.py:670-680`
- `test_user_input.test_answer_during_work_reaches_the_next_step_once` — `tests/test_user_input.py:683-701`
- `test_user_input.test_disabled_questions_are_neither_advertised_nor_executed` — `tests/test_user_input.py:704-716`
- `test_user_input.test_global_questions_override_legacy_session_preference` — `tests/test_user_input.py:719-730`
- `test_user_input.test_headless_followup_does_not_advertise_or_run_the_tool` — `tests/test_user_input.py:733-746`
- `test_user_input.test_a_long_answer_wraps_under_itself_not_under_its_question` — `tests/test_user_input.py:749-759`
- `test_user_input.test_only_a_request_that_did_not_wait_names_itself_for_a_later_reply` — `tests/test_user_input.py:762-767`
- `test_user_input.test_only_an_answered_request_has_pairs_to_lay_out` — `tests/test_user_input.py:770-776`
- `test_user_input.test_rephrasing_does_not_create_a_second_request_and_wait_reuses_the_first` — `tests/test_user_input.py:780-804`
- `test_user_input.test_reply_just_before_wait_reaches_model_once_as_a_message` — `tests/test_user_input.py:808-830`
- `test_user_input.test_append_is_explicit_and_rejects_a_mixed_duplicate_group` — `tests/test_user_input.py:833-856`
- `test_user_input.test_wait_and_append_validate_distinct_argument_shapes` — `tests/test_user_input.py:864-866`
- `test_user_input.test_wait_by_id_never_selects_another_group_or_reuses_a_previous_answer` — `tests/test_user_input.py:869-894`
- `test_user_input.test_wait_by_id_never_selects_another_group_or_reuses_a_previous_answer.wait_for_second` — `tests/test_user_input.py:870-871`
- `test_user_input.test_untouched_requests_expire_before_the_next_queued_turn` — `tests/test_user_input.py:897-926`
- `test_user_input.test_untouched_requests_expire_before_the_next_queued_turn.old_wait` — `tests/test_user_input.py:898-899`
- `test_user_input.test_only_groups_drafted_at_the_end_of_their_own_turn_survive` — `tests/test_user_input.py:929-952`
- `test_user_input.test_only_groups_drafted_at_the_end_of_their_own_turn_survive.ask_group` — `tests/test_user_input.py:933-934`
- `test_user_input.test_late_draft_checks_cannot_preserve_a_different_group_or_hold_up_stop` — `tests/test_user_input.py:955-978`
- `test_user_input.test_unsuccessful_turn_and_reopened_answers_are_not_expired` — `tests/test_user_input.py:981-993`
- `test_user_input.test_terminal_expires_only_untouched_requests_and_keeps_the_editor` — `tests/test_user_input.py:997-1049`
- `test_user_input.test_terminal_expires_only_untouched_requests_and_keeps_the_editor.finish` — `tests/test_user_input.py:1000-1002`
- `test_user_input.test_terminal_wait_by_id_displays_the_original_titles_and_no_tool_json` — `tests/test_user_input.py:1052-1064`

## test_usercommands.py（`tests/test_usercommands.py`，91 行）

- `test_usercommands` — 模块（`tests/test_usercommands.py:1-91`）
- `test_usercommands.test_commands_come_from_files_skills_and_freehand_and_expand_with_their_arguments` — `tests/test_usercommands.py:12-35`
- `test_usercommands.test_run_headless_uses_session_workdir_for_hooks_renderer_and_commands` — `tests/test_usercommands.py:38-55`
- `test_usercommands.test_a_skill_named_in_the_middle_of_a_message_is_expanded` — `tests/test_usercommands.py:58-70`
- `test_usercommands.test_skill_combinations_and_code_examples` — `tests/test_usercommands.py:73-82`
- `test_usercommands.test_no_command_lookup_for_ordinary_messages` — `tests/test_usercommands.py:85-91`
- `test_usercommands.test_no_command_lookup_for_ordinary_messages.unexpected` — `tests/test_usercommands.py:86-87`

## test_ux_matrix.py（`tests/test_ux_matrix.py`，117 行）

- `test_ux_matrix` — 模块（`tests/test_ux_matrix.py:1-117`）
- `test_ux_matrix.test_cli_renders_cjk_markdown_and_survives_resize_across_terminal_widths` — `tests/test_ux_matrix.py:14-33`
- `test_ux_matrix.test_cli_rapid_interrupt_during_running_command_stays_clean` — `tests/test_ux_matrix.py:36-57`
- `test_ux_matrix.test_windows_without_git_bash_says_what_to_install_instead_of_starting` — `tests/test_ux_matrix.py:60-74`
- `test_ux_matrix.test_windows_with_git_bash_is_not_turned_away_and_acp_says_why_it_cannot_run` — `tests/test_ux_matrix.py:77-86`
- `test_ux_matrix.test_trace_finds_headless_session_in_cwd_and_check_keeps_toplevel_flags` — `tests/test_ux_matrix.py:89-117`

## test_vertex.py（`tests/test_vertex.py`，222 行）

- `test_vertex` — 模块（`tests/test_vertex.py:1-222`）
- `test_vertex.ROOT` — `tests/test_vertex.py:19-19`
- `test_vertex.google_home` — `tests/test_vertex.py:23-30`
- `test_vertex.sign_in` — `tests/test_vertex.py:33-35`
- `test_vertex.Creds` — `tests/test_vertex.py:38-38`
- `test_vertex.Creds.__init__` — `tests/test_vertex.py:39-40`
- `test_vertex.Creds.refresh` — `tests/test_vertex.py:42-45`
- `test_vertex.fake_google` — `tests/test_vertex.py:48-69`
- `test_vertex.fake_google.found` — `tests/test_vertex.py:54-58`
- `test_vertex.test_a_token_is_read_once_and_refreshed_when_it_has_expired_or_was_refused` — `tests/test_vertex.py:72-78`
- `test_vertex.test_no_sign_in_or_a_revoked_one_asks_for_gcloud_and_an_unreachable_google_is_worth_retrying` — `tests/test_vertex.py:81-96`
- `test_vertex.test_the_sign_in_is_looked_for_where_gcloud_keeps_it` — `tests/test_vertex.py:99-106`
- `test_vertex.login` — `tests/test_vertex.py:109-110`
- `test_vertex.new_config` — `tests/test_vertex.py:113-114`
- `test_vertex.test_login_vertex_names_the_project_and_saves_no_key` — `tests/test_vertex.py:117-125`
- `test_vertex.test_login_vertex_claude_takes_the_project_gcloud_is_set_to_and_says_when_the_sign_in_is_missing` — `tests/test_vertex.py:128-137`
- `test_vertex.test_without_the_library_or_with_a_project_that_cannot_be_nothing_changes` — `tests/test_vertex.py:140-149`
- `test_vertex.run_with_tokens` — `tests/test_vertex.py:152-160`
- `test_vertex.run_with_tokens.token` — `tests/test_vertex.py:156-158`
- `test_vertex.test_gemini_on_vertex_gets_the_google_token_as_a_bearer_and_a_new_one_when_it_is_refused` — `tests/test_vertex.py:163-176`
- `test_vertex.test_claude_on_vertex_goes_through_the_sdks_vertex_client_with_the_model_in_the_path` — `tests/test_vertex.py:179-192`
- `test_vertex.test_the_page_offers_vertex_without_a_key_and_its_connections_are_named_for_it` — `tests/test_vertex.py:195-213`
- `test_vertex.test_the_models_of_a_vertex_connection_are_typed_in_and_a_missing_sign_in_is_named` — `tests/test_vertex.py:216-222`

## test_web_attachments.py（`tests/test_web_attachments.py`，417 行）

- `test_web_attachments` — 模块（`tests/test_web_attachments.py:1-417`）
- `test_web_attachments.page` — `tests/test_web_attachments.py:13-13`
- `test_web_attachments.PREFIX` — `tests/test_web_attachments.py:14-14`
- `test_web_attachments.NAME` — `tests/test_web_attachments.py:15-15`
- `test_web_attachments.attachments` — `tests/test_web_attachments.py:19-32`
- `test_web_attachments.drop` — `tests/test_web_attachments.py:35-44`
- `test_web_attachments.test_wechat_drop_is_a_removable_card_and_sends_the_original_reference` — `tests/test_web_attachments.py:47-67`
- `test_web_attachments.test_document_only_send_does_not_run_a_slash_command` — `tests/test_web_attachments.py:70-77`
- `test_web_attachments.test_shift_drop_remains_an_explicit_editable_path` — `tests/test_web_attachments.py:80-84`
- `test_web_attachments.test_previews_do_not_block_send_or_cross_drafts_and_removal_wins` — `tests/test_web_attachments.py:87-104`
- `test_web_attachments.test_failed_send_restores_the_card_and_draft` — `tests/test_web_attachments.py:107-116`
- `test_web_attachments.test_cards_and_brand_copy_survive_reload_and_fit_small_windows` — `tests/test_web_attachments.py:119-153`
- `test_web_attachments.test_file_chips_stay_on_one_line_in_a_small_window_and_every_attachment_is_removed_the_same_way` — `tests/test_web_attachments.py:156-186`
- `test_web_attachments.test_queued_file_reference_can_be_taken_back_as_a_card` — `tests/test_web_attachments.py:189-209`
- `test_web_attachments.test_office_documents_send_local_references_not_text` — `tests/test_web_attachments.py:217-229`
- `test_web_attachments.test_text_mime_types_still_attach_contents_without_a_text_extension` — `tests/test_web_attachments.py:232-239`
- `test_web_attachments.test_failed_attachment_blocks_click_enter_and_queue_without_losing_draft` — `tests/test_web_attachments.py:243-270`
- `test_web_attachments.test_browser_office_document_stays_visible_as_failed_and_blocks_send` — `tests/test_web_attachments.py:273-292`
- `test_web_attachments.test_reloading_a_session_preserves_the_new_conversation_draft` — `tests/test_web_attachments.py:296-331`
- `test_web_attachments.test_reloading_a_session_preserves_the_new_conversation_draft.saved` — `tests/test_web_attachments.py:310-313`
- `test_web_attachments.test_a_draft_saved_in_another_tab_leaves_this_ones_attachments` — `tests/test_web_attachments.py:334-383`
- `test_web_attachments.test_a_draft_saved_in_another_tab_leaves_this_ones_attachments.open_other` — `tests/test_web_attachments.py:339-345`
- `test_web_attachments.test_a_draft_saved_in_another_tab_leaves_this_ones_attachments.type_in_other` — `tests/test_web_attachments.py:347-351`
- `test_web_attachments.test_a_draft_saved_in_another_tab_leaves_this_ones_attachments.saved` — `tests/test_web_attachments.py:353-356`
- `test_web_attachments.test_switching_chats_picks_up_draft_attachment_changes_from_another_tab` — `tests/test_web_attachments.py:386-417`
- `test_web_attachments.test_switching_chats_picks_up_draft_attachment_changes_from_another_tab.switch_after_save` — `tests/test_web_attachments.py:398-404`

## test_web_branch_picker.py（`tests/test_web_branch_picker.py`，182 行）

- `test_web_branch_picker` — 模块（`tests/test_web_branch_picker.py:1-182`）
- `test_web_branch_picker.client` — `tests/test_web_branch_picker.py:14-14`
- `test_web_branch_picker.chrome_page` — `tests/test_web_branch_picker.py:15-15`
- `test_web_branch_picker.CHIP` — `tests/test_web_branch_picker.py:16-16`
- `test_web_branch_picker.SEARCH` — `tests/test_web_branch_picker.py:17-17`
- `test_web_branch_picker.search` — `tests/test_web_branch_picker.py:20-23`
- `test_web_branch_picker.open_picker` — `tests/test_web_branch_picker.py:26-28`
- `test_web_branch_picker.in_view` — `tests/test_web_branch_picker.py:31-34`
- `test_web_branch_picker.test_all_branches_can_be_searched_and_main_selected` — `tests/test_web_branch_picker.py:38-109`
- `test_web_branch_picker.test_branch_picker_dismissal_search_reset_and_small_viewports` — `tests/test_web_branch_picker.py:112-149`
- `test_web_branch_picker.test_only_current_branch_still_offers_actions_and_localized_search` — `tests/test_web_branch_picker.py:152-168`
- `test_web_branch_picker.test_branch_names_are_not_translated_as_controls` — `tests/test_web_branch_picker.py:171-182`

## test_web_composer.py（`tests/test_web_composer.py`，858 行）

- `test_web_composer` — 模块（`tests/test_web_composer.py:1-858`）
- `test_web_composer.page` — `tests/test_web_composer.py:12-12`
- `test_web_composer.test_editing_the_oldest_draft_keeps_it_when_the_next_draft_is_saved` — `tests/test_web_composer.py:16-31`
- `test_web_composer.test_enter_steers_and_modified_enter_queues_without_breaking_ime_or_newlines` — `tests/test_web_composer.py:34-46`
- `test_web_composer.test_shift_enter_keeps_the_last_line_of_a_wrapped_draft_in_view` — `tests/test_web_composer.py:50-63`
- `test_web_composer.test_shift_enter_in_the_middle_of_a_long_list_keeps_the_edit_in_view` — `tests/test_web_composer.py:66-75`
- `test_web_composer.test_busy_composer_explains_both_intents_and_the_transport_fallback` — `tests/test_web_composer.py:78-85`
- `test_web_composer.test_new_conversation_uses_readme_lettering_and_a_large_logo_in_default_dark` — `tests/test_web_composer.py:88-103`
- `test_web_composer.test_a_new_session_page_writes_its_logo_then_brings_in_the_lettering_and_leaves_the_still_page` — `tests/test_web_composer.py:106-162`
- `test_web_composer.test_the_pen_reads_outlines_itself_as_the_browser_measures_them` — `tests/test_web_composer.py:165-189`
- `test_web_composer.test_a_steer_receipt_does_not_remove_an_earlier_queued_followup` — `tests/test_web_composer.py:192-197`
- `test_web_composer.test_a_queued_note_survives_the_current_turn_and_is_removed_when_its_own_turn_starts` — `tests/test_web_composer.py:200-206`
- `test_web_composer.test_failed_turn_returns_queued_text_and_images_to_the_composer` — `tests/test_web_composer.py:209-214`
- `test_web_composer.test_old_backend_cannot_silently_turn_queue_into_steer` — `tests/test_web_composer.py:218-237`
- `test_web_composer.test_composer_sends_explicit_intent_and_keeps_old_backend_steering` — `tests/test_web_composer.py:241-258`
- `test_web_composer.queued_session` — `tests/test_web_composer.py:262-284`
- `test_web_composer.queued_session.capture` — `tests/test_web_composer.py:269-271`
- `test_web_composer.say` — `tests/test_web_composer.py:287-288`
- `test_web_composer.test_model_chip_distinguishes_pending_effort_from_the_current_turn` — `tests/test_web_composer.py:291-304`
- `test_web_composer.test_pending_effort_shows_the_level_the_new_model_will_use` — `tests/test_web_composer.py:307-318`
- `test_web_composer.test_reopening_a_conversation_shows_the_reply_from_its_start` — `tests/test_web_composer.py:321-351`
- `test_web_composer.test_first_connection_recovers_an_expired_replay_without_reconnecting` — `tests/test_web_composer.py:354-384`
- `test_web_composer.test_first_connection_recovers_an_expired_replay_without_reconnecting.while_subscribed` — `tests/test_web_composer.py:368-373`
- `test_web_composer.queue_text` — `tests/test_web_composer.py:387-389`
- `test_web_composer.test_pending_message_stays_below_streaming_work_and_expands_full_text` — `tests/test_web_composer.py:392-430`
- `test_web_composer.test_switching_conversations_and_reloading_restores_authoritative_queue` — `tests/test_web_composer.py:433-449`
- `test_web_composer.test_a_failed_shell_command_returns_only_to_its_own_chat` — `tests/test_web_composer.py:454-489`
- `test_web_composer.reload_session` — `tests/test_web_composer.py:492-496`
- `test_web_composer.test_failed_followup_returns_to_its_own_draft_after_switch` — `tests/test_web_composer.py:500-526`
- `test_web_composer.test_reopening_before_a_returned_draft_syncs_does_not_duplicate_it` — `tests/test_web_composer.py:529-544`
- `test_web_composer.test_other_tab_restores_return_once_before_first_save_completes` — `tests/test_web_composer.py:547-580`
- `test_web_composer.test_reload_after_failed_draft_save_preserves_identical_text_once_each` — `tests/test_web_composer.py:583-596`
- `test_web_composer.test_restored_queue_can_take_back_exact_duplicate_with_files_and_images` — `tests/test_web_composer.py:599-624`
- `test_web_composer.test_failed_turn_restores_steer_and_image_before_a_newer_draft` — `tests/test_web_composer.py:627-644`
- `test_web_composer.test_delivery_does_not_remove_identical_deferred_followup_or_resurrect_it` — `tests/test_web_composer.py:647-663`
- `test_web_composer.test_late_send_acknowledgement_cannot_recreate_delivered_queue_card` — `tests/test_web_composer.py:666-684`
- `test_web_composer.test_withdrawal_during_navigation_restores_the_original_conversation_draft` — `tests/test_web_composer.py:687-706`
- `test_web_composer.test_failed_send_restores_attachments_before_newer_draft_even_after_reload` — `tests/test_web_composer.py:711-765`
- `test_web_composer.test_failed_send_restores_attachments_before_newer_draft_even_after_reload.draft` — `tests/test_web_composer.py:715-719`
- `test_web_composer.test_failed_send_restores_attachments_before_newer_draft_even_after_reload.check` — `tests/test_web_composer.py:721-724`
- `test_web_composer.test_first_message_stays_with_its_session_during_config` — `tests/test_web_composer.py:774-803`
- `test_web_composer.test_navigation_during_first_send_keeps_the_two_drafts_separate` — `tests/test_web_composer.py:807-838`
- `test_web_composer.test_opening_another_chat_while_a_send_waits_for_the_project_cancels_delivery` — `tests/test_web_composer.py:841-858`

## test_web_connection_checks.py（`tests/test_web_connection_checks.py`，166 行）

- `test_web_connection_checks` — 模块（`tests/test_web_connection_checks.py:1-166`）
- `test_web_connection_checks.client` — `tests/test_web_connection_checks.py:11-11`
- `test_web_connection_checks.chrome_page` — `tests/test_web_connection_checks.py:12-12`
- `test_web_connection_checks.STATUS` — `tests/test_web_connection_checks.py:13-13`
- `test_web_connection_checks.editor` — `tests/test_web_connection_checks.py:17-28`
- `test_web_connection_checks.save_address` — `tests/test_web_connection_checks.py:31-34`
- `test_web_connection_checks.test_check_runs_once_after_save_without_locking_and_can_be_retried` — `tests/test_web_connection_checks.py:37-60`
- `test_web_connection_checks.test_late_check_cannot_replace_new_check_or_unsaved_draft` — `tests/test_web_connection_checks.py:63-85`
- `test_web_connection_checks.test_result_is_scoped_to_its_connection_and_survives_reopening` — `tests/test_web_connection_checks.py:88-98`
- `test_web_connection_checks.test_timeout_is_nonblocking_and_late_success_does_not_clear_it` — `tests/test_web_connection_checks.py:101-113`
- `test_web_connection_checks.test_failed_check_is_inline_translated_and_does_not_undo_save` — `tests/test_web_connection_checks.py:116-125`
- `test_web_connection_checks.test_simple_add_and_key_replacement_share_checks_without_duplicate_discovery` — `tests/test_web_connection_checks.py:128-148`
- `test_web_connection_checks.test_first_model_does_not_replace_a_custom_model_draft` — `tests/test_web_connection_checks.py:151-166`

## test_web_copilot.py（`tests/test_web_copilot.py`，129 行）

- `test_web_copilot` — 模块（`tests/test_web_copilot.py:1-129`）
- `test_web_copilot.client` — `tests/test_web_copilot.py:14-14`
- `test_web_copilot.chrome_page` — `tests/test_web_copilot.py:15-15`
- `test_web_copilot.test_copilot_signin_missing_sdk_is_visible` — `tests/test_web_copilot.py:18-34`
- `test_web_copilot.test_form_ignores_signin_from_the_other_service` — `tests/test_web_copilot.py:38-53`
- `test_web_copilot.test_copilot_device_login_adds_connection_in_browser` — `tests/test_web_copilot.py:56-107`
- `test_web_copilot.test_copilot_device_login_adds_connection_in_browser.invoke` — `tests/test_web_copilot.py:60-68`
- `test_web_copilot.test_pending_copilot_failure_allows_retry` — `tests/test_web_copilot.py:110-129`
- `test_web_copilot.test_pending_copilot_failure_allows_retry.fail` — `tests/test_web_copilot.py:111-112`

## test_web_daily.py（`tests/test_web_daily.py`，440 行）

- `test_web_daily` — 模块（`tests/test_web_daily.py:1-440`）
- `test_web_daily.chrome_page` — `tests/test_web_daily.py:18-18`
- `test_web_daily.client` — `tests/test_web_daily.py:19-19`
- `test_web_daily.daily` — `tests/test_web_daily.py:23-31`
- `test_web_daily.hold_requests` — `tests/test_web_daily.py:34-38`
- `test_web_daily.hold_settings` — `tests/test_web_daily.py:41-44`
- `test_web_daily.terminal_requests` — `tests/test_web_daily.py:47-48`
- `test_web_daily.test_settings_responds_immediately_and_can_cancel_a_slow_open` — `tests/test_web_daily.py:51-58`
- `test_web_daily.test_settings_failed_load_retries_in_place` — `tests/test_web_daily.py:61-72`
- `test_web_daily.test_late_settings_open_cannot_replace_the_latest_page` — `tests/test_web_daily.py:75-81`
- `test_web_daily.test_search_results_refresh_cannot_swallow_a_click_in_progress` — `tests/test_web_daily.py:84-100`
- `test_web_daily.test_external_dialog_close_settles_and_does_not_close_a_replacement` — `tests/test_web_daily.py:103-113`
- `test_web_daily.test_hiding_a_loading_terminal_keeps_it_hidden_and_preserves_focus` — `tests/test_web_daily.py:117-132`
- `test_web_daily.test_repeated_terminal_open_does_not_create_multiple_shells` — `tests/test_web_daily.py:135-143`
- `test_web_daily.test_terminal_late_response_stays_with_its_original_conversation` — `tests/test_web_daily.py:147-169`
- `test_web_daily.test_hidden_sidebar_is_not_keyboard_reachable_and_escape_closes_the_top_layer` — `tests/test_web_daily.py:173-184`
- `test_web_daily.test_native_shortcuts_respect_the_same_modal_boundary_as_page_keys` — `tests/test_web_daily.py:187-206`
- `test_web_daily.test_slow_file_suggestions_cannot_return_after_the_person_moves_on` — `tests/test_web_daily.py:210-226`
- `test_web_daily.test_add_dir_and_remove_dir_change_the_web_file_picker` — `tests/test_web_daily.py:229-265`
- `test_web_daily.test_additional_folders_in_the_project_picker_before_the_first_message` — `tests/test_web_daily.py:268-293`
- `test_web_daily.test_terminal_failure_offers_retry_without_losing_the_draft` — `tests/test_web_daily.py:296-305`
- `test_web_daily.test_late_send_acknowledgement_cannot_restore_an_already_finished_spinner` — `tests/test_web_daily.py:309-328`
- `test_web_daily.test_shell_escape_during_process_start_is_not_lost` — `tests/test_web_daily.py:331-353`
- `test_web_daily.test_shell_escape_during_process_start_is_not_lost.run` — `tests/test_web_daily.py:338-343`
- `test_web_daily.test_shell_escape_during_process_start_is_not_lost.stop` — `tests/test_web_daily.py:345-347`
- `test_web_daily.test_settings_does_not_disable_the_files_panel_and_can_be_reopened` — `tests/test_web_daily.py:357-370`
- `test_web_daily.test_daily_round_trip_preserves_each_draft_and_attachment` — `tests/test_web_daily.py:374-440`
- `test_web_daily.test_daily_round_trip_preserves_each_draft_and_attachment.switch` — `tests/test_web_daily.py:402-410`

## test_web_dialogs.py（`tests/test_web_dialogs.py`，271 行）

- `test_web_dialogs` — 模块（`tests/test_web_dialogs.py:1-271`）
- `test_web_dialogs.page` — `tests/test_web_dialogs.py:13-13`
- `test_web_dialogs.pointer` — `tests/test_web_dialogs.py:16-17`
- `test_web_dialogs.click_at` — `tests/test_web_dialogs.py:20-22`
- `test_web_dialogs.preview` — `tests/test_web_dialogs.py:25-37`
- `test_web_dialogs.test_rewind_rows_keep_the_file_name_and_line_up_what_happens_to_each` — `tests/test_web_dialogs.py:40-67`
- `test_web_dialogs.test_compact_rewind_confirmation_and_file_toggle` — `tests/test_web_dialogs.py:71-92`
- `test_web_dialogs.test_rewind_names_kept_and_overwritten_changes_and_asks_to_revert_anyway` — `tests/test_web_dialogs.py:95-117`
- `test_web_dialogs.test_rewind_cancellation_never_confirms` — `tests/test_web_dialogs.py:121-133`
- `test_web_dialogs.test_rewind_preview_failure_retry_and_late_result` — `tests/test_web_dialogs.py:136-154`
- `test_web_dialogs.test_rewind_without_file_changes_and_enter_confirmation` — `tests/test_web_dialogs.py:157-164`
- `test_web_dialogs.test_image_preview_all_empty_space_closes_and_restores_focus` — `tests/test_web_dialogs.py:168-179`
- `test_web_dialogs.test_image_drag_does_not_close_and_stacked_preview_only_closes_itself` — `tests/test_web_dialogs.py:182-203`
- `test_web_dialogs.test_generic_dialog_outside_click_cancels_but_padding_and_drags_do_not` — `tests/test_web_dialogs.py:206-216`
- `test_web_dialogs.test_closing_parent_settles_its_nested_question` — `tests/test_web_dialogs.py:219-226`
- `test_web_dialogs.test_preview_failure_and_retry_keep_the_explicit_conversation_only_choice` — `tests/test_web_dialogs.py:229-244`
- `test_web_dialogs.test_conversation_only_does_not_wait_for_a_file_preview` — `tests/test_web_dialogs.py:247-257`
- `test_web_dialogs.test_rewind_defaults_to_conversation_without_requesting_a_preview` — `tests/test_web_dialogs.py:260-271`

## test_web_e2e.py（`tests/test_web_e2e.py`，1181 行）

- `test_web_e2e` — 模块（`tests/test_web_e2e.py:1-1181`）
- `test_web_e2e._find_chrome` — `tests/test_web_e2e.py:31-44`
- `test_web_e2e.CDPPage` — `tests/test_web_e2e.py:47-47`
- `test_web_e2e.CDPPage.live` — `tests/test_web_e2e.py:50-50`
- `test_web_e2e.CDPPage.__init__` — `tests/test_web_e2e.py:52-88`
- `test_web_e2e.CDPPage._wait_ws_url` — `tests/test_web_e2e.py:90-111`
- `test_web_e2e.CDPPage._handle_event` — `tests/test_web_e2e.py:113-122`
- `test_web_e2e.CDPPage.call` — `tests/test_web_e2e.py:124-144`
- `test_web_e2e.CDPPage.navigate` — `tests/test_web_e2e.py:146-150`
- `test_web_e2e.CDPPage.set_viewport` — `tests/test_web_e2e.py:152-156`
- `test_web_e2e.CDPPage.eval` — `tests/test_web_e2e.py:158-162`
- `test_web_e2e.CDPPage.wait_for` — `tests/test_web_e2e.py:164-180`
- `test_web_e2e.CDPPage.capture_failure` — `tests/test_web_e2e.py:182-201`
- `test_web_e2e.CDPPage.close` — `tests/test_web_e2e.py:203-215`
- `test_web_e2e.chrome_page` — `tests/test_web_e2e.py:219-224`
- `test_web_e2e.test_urls_built_with_an_asset_ticket_stay_good_while_the_page_is_open` — `tests/test_web_e2e.py:227-265`
- `test_web_e2e.test_urls_built_with_an_asset_ticket_stay_good_while_the_page_is_open.status` — `tests/test_web_e2e.py:238-243`
- `test_web_e2e.test_web_e2e_settings_inline_key_and_a_command_that_runs_without_a_question` — `tests/test_web_e2e.py:268-338`
- `test_web_e2e.test_web_e2e_amazon_bedrock_is_added_in_the_region_named` — `tests/test_web_e2e.py:341-376`
- `test_web_e2e.test_web_e2e_azure_openai_is_added_with_its_resource_and_deployment` — `tests/test_web_e2e.py:379-416`
- `test_web_e2e.test_web_e2e_vertex_ai_is_added_with_its_project_and_no_key` — `tests/test_web_e2e.py:419-455`
- `test_web_e2e.test_web_e2e_state_machine_fuzz_invariants` — `tests/test_web_e2e.py:458-528`
- `test_web_e2e.test_sse_last_event_id_replays_missed_events_without_full_reload` — `tests/test_web_e2e.py:531-559`
- `test_web_e2e.test_web_e2e_stress_session_scroll_ime_and_responsive_layout` — `tests/test_web_e2e.py:562-666`
- `test_web_e2e.test_web_e2e_a_command_stopped_by_the_person_reads_stopped_not_failed` — `tests/test_web_e2e.py:669-708`
- `test_web_e2e.test_web_e2e_the_page_an_error_names_can_be_opened` — `tests/test_web_e2e.py:711-738`
- `test_web_e2e._press` — `tests/test_web_e2e.py:741-743`
- `test_web_e2e._type` — `tests/test_web_e2e.py:746-748`
- `test_web_e2e._serve_page` — `tests/test_web_e2e.py:751-758`
- `test_web_e2e.test_web_e2e_the_model_is_picked_on_a_new_session_without_starting_one` — `tests/test_web_e2e.py:761-798`
- `test_web_e2e.test_web_e2e_up_and_down_go_through_sent_messages_and_back_to_the_draft` — `tests/test_web_e2e.py:801-834`
- `test_web_e2e.test_web_e2e_unsent_and_rewound_messages_come_back_without_replacing_the_input` — `tests/test_web_e2e.py:837-867`
- `test_web_e2e.test_web_e2e_a_queued_message_is_taken_back_before_the_model_reads_it` — `tests/test_web_e2e.py:870-888`
- `test_web_e2e.test_web_e2e_typing_with_nothing_focused_writes_in_the_input` — `tests/test_web_e2e.py:891-910`
- `test_web_e2e.test_web_e2e_a_failed_turn_is_tried_again_with_the_same_message` — `tests/test_web_e2e.py:913-952`
- `test_web_e2e.test_web_e2e_find_in_the_conversation_opens_folded_work_and_the_sidebar_searches_conversations` — `tests/test_web_e2e.py:955-1006`
- `test_web_e2e.test_web_e2e_the_composer_does_not_lose_or_misread_what_the_person_does` — `tests/test_web_e2e.py:1009-1071`
- `test_web_e2e.test_web_e2e_two_tabs_on_one_session_stay_in_step` — `tests/test_web_e2e.py:1074-1103`
- `test_web_e2e.test_web_e2e_the_opening_animation_is_on_the_chosen_theme` — `tests/test_web_e2e.py:1106-1140`
- `test_web_e2e.test_web_e2e_the_opening_animation_ends_as_the_sidebar_logo_and_plays_once_per_tab` — `tests/test_web_e2e.py:1143-1181`

## test_web_e2e_more.py（`tests/test_web_e2e_more.py`，968 行）

- `test_web_e2e_more` — 模块（`tests/test_web_e2e_more.py:1-968`）
- `test_web_e2e_more.PNG` — `tests/test_web_e2e_more.py:23-23`
- `test_web_e2e_more.page` — `tests/test_web_e2e_more.py:29-34`
- `test_web_e2e_more.serve` — `tests/test_web_e2e_more.py:37-50`
- `test_web_e2e_more.stop` — `tests/test_web_e2e_more.py:53-57`
- `test_web_e2e_more.send` — `tests/test_web_e2e_more.py:60-62`
- `test_web_e2e_more.key` — `tests/test_web_e2e_more.py:65-68`
- `test_web_e2e_more.IDLE` — `tests/test_web_e2e_more.py:71-71`
- `test_web_e2e_more.test_a_turn_run_by_another_process_is_followed_and_what_is_sent_meanwhile_stays` — `tests/test_web_e2e_more.py:74-101`
- `test_web_e2e_more.test_a_turn_run_by_another_process_is_followed_and_what_is_sent_meanwhile_stays.slow` — `tests/test_web_e2e_more.py:75-77`
- `test_web_e2e_more.NOTIFY` — `tests/test_web_e2e_more.py:104-104`
- `test_web_e2e_more.test_a_session_that_finishes_in_the_background_notifies_and_its_notification_opens_it` — `tests/test_web_e2e_more.py:109-134`
- `test_web_e2e_more.test_a_session_that_finishes_in_the_background_notifies_and_its_notification_opens_it.slow` — `tests/test_web_e2e_more.py:111-113`
- `test_web_e2e_more.DESKTOP_NOTIFY` — `tests/test_web_e2e_more.py:139-139`
- `test_web_e2e_more.NOTIFY_SWITCH` — `tests/test_web_e2e_more.py:147-147`
- `test_web_e2e_more.test_reply_notifications_default_to_desktop_only` — `tests/test_web_e2e_more.py:151-166`
- `test_web_e2e_more.test_in_the_desktop_app_a_finished_session_notifies_through_the_app` — `tests/test_web_e2e_more.py:169-215`
- `test_web_e2e_more.test_in_the_desktop_app_a_finished_session_notifies_through_the_app.slow` — `tests/test_web_e2e_more.py:170-172`
- `test_web_e2e_more.test_the_drawer_leaves_the_input_in_sight_and_closes_from_beside_it` — `tests/test_web_e2e_more.py:218-250`
- `test_web_e2e_more.test_overview_changes_follow_a_running_turn_and_an_undo` — `tests/test_web_e2e_more.py:253-296`
- `test_web_e2e_more.test_overview_changes_follow_a_running_turn_and_an_undo.finish` — `tests/test_web_e2e_more.py:256-258`
- `test_web_e2e_more.test_settings_ask_before_removing_or_replacing_and_say_what_they_did` — `tests/test_web_e2e_more.py:299-354`
- `test_web_e2e_more.Stalls` — `tests/test_web_e2e_more.py:357-357`
- `test_web_e2e_more.Stalls.__init__` — `tests/test_web_e2e_more.py:360-385`
- `test_web_e2e_more.Stalls.close` — `tests/test_web_e2e_more.py:387-390`
- `test_web_e2e_more.test_a_reply_stopped_midway_stays_and_the_model_goes_on_from_it` — `tests/test_web_e2e_more.py:393-409`
- `test_web_e2e_more.test_try_again_keeps_images_and_completed_steps` — `tests/test_web_e2e_more.py:413-474`
- `test_web_e2e_more.test_text_files_go_with_a_message_and_other_files_are_refused_or_given_as_paths` — `tests/test_web_e2e_more.py:477-499`
- `test_web_e2e_more.test_older_desktop_bridges_show_file_cards_without_native_previews` — `tests/test_web_e2e_more.py:502-514`
- `test_web_e2e_more._listed` — `tests/test_web_e2e_more.py:517-519`
- `test_web_e2e_more.test_sidebar_limits_apply_independently_without_limiting_history` — `tests/test_web_e2e_more.py:522-544`
- `test_web_e2e_more.test_the_sidebar_lists_every_project_and_session_and_search_finds_projects` — `tests/test_web_e2e_more.py:547-613`
- `test_web_e2e_more.test_sessions_are_pinned_and_archived_from_their_menu` — `tests/test_web_e2e_more.py:616-650`
- `test_web_e2e_more.test_slash_commands_that_are_messages_are_offered_and_sent_as_their_text` — `tests/test_web_e2e_more.py:653-673`
- `test_web_e2e_more.test_keys_toggle_the_sidebar_list_the_keys_rename_and_return_from_menus` — `tests/test_web_e2e_more.py:676-714`
- `test_web_e2e_more.test_the_conversation_is_not_read_out_word_by_word_and_every_button_has_a_name` — `tests/test_web_e2e_more.py:717-734`
- `test_web_e2e_more.test_the_model_chip_opens_one_panel_at_once_with_the_models_and_the_effort` — `tests/test_web_e2e_more.py:737-775`
- `test_web_e2e_more.test_the_model_chip_opens_one_panel_at_once_with_the_models_and_the_effort.slow` — `tests/test_web_e2e_more.py:742-745`
- `test_web_e2e_more.test_before_the_list_comes_the_panel_says_so_and_fills_in` — `tests/test_web_e2e_more.py:778-794`
- `test_web_e2e_more.test_before_the_list_comes_the_panel_says_so_and_fills_in.held` — `tests/test_web_e2e_more.py:781-783`
- `test_web_e2e_more.test_a_message_sent_while_a_chosen_project_loads_goes_there_and_its_conversation_stays_open` — `tests/test_web_e2e_more.py:797-821`
- `test_web_e2e_more.test_a_sidebar_reload_does_not_undo_a_project_that_is_still_loading` — `tests/test_web_e2e_more.py:824-862`
- `test_web_e2e_more.test_a_sidebar_reload_does_not_undo_a_project_that_is_still_loading.asked` — `tests/test_web_e2e_more.py:836-837`
- `test_web_e2e_more.test_an_image_queued_mid_turn_is_withdrawn_restored_and_delivered` — `tests/test_web_e2e_more.py:865-900`
- `test_web_e2e_more.test_an_image_queued_mid_turn_is_withdrawn_restored_and_delivered.held` — `tests/test_web_e2e_more.py:868-871`
- `test_web_e2e_more.test_stopping_returns_a_queued_image_to_the_composer` — `tests/test_web_e2e_more.py:903-921`
- `test_web_e2e_more.test_the_effort_buttons_are_those_the_picked_model_takes` — `tests/test_web_e2e_more.py:924-968`
- `test_web_e2e_more.test_the_effort_buttons_are_those_the_picked_model_takes.pick` — `tests/test_web_e2e_more.py:935-941`
- `test_web_e2e_more.test_the_effort_buttons_are_those_the_picked_model_takes.offered` — `tests/test_web_e2e_more.py:943-948`

## test_web_feel.py（`tests/test_web_feel.py`，370 行）

- `test_web_feel` — 模块（`tests/test_web_feel.py:1-370`）
- `test_web_feel.page` — `tests/test_web_feel.py:10-10`
- `test_web_feel.MOTION` — `tests/test_web_feel.py:12-12`
- `test_web_feel.STILL` — `tests/test_web_feel.py:13-13`
- `test_web_feel.RUNNING` — `tests/test_web_feel.py:14-14`
- `test_web_feel.moving` — `tests/test_web_feel.py:18-19`
- `test_web_feel.session` — `tests/test_web_feel.py:22-27`
- `test_web_feel.test_a_menu_grows_from_its_control_and_a_dialog_comes_forward` — `tests/test_web_feel.py:30-57`
- `test_web_feel.test_reduced_motion_leaves_everything_still` — `tests/test_web_feel.py:60-71`
- `test_web_feel.test_buttons_give_under_the_pointer` — `tests/test_web_feel.py:74-87`
- `test_web_feel.test_new_session_is_marked_only_while_no_session_is_open` — `tests/test_web_feel.py:90-97`
- `test_web_feel.test_one_turn_has_no_rail_of_marks_beside_it` — `tests/test_web_feel.py:100-108`
- `test_web_feel.test_the_model_in_use_is_listed_where_the_service_lists_none` — `tests/test_web_feel.py:111-122`
- `test_web_feel.test_archiving_and_deleting_can_be_undone_from_the_toast` — `tests/test_web_feel.py:125-141`
- `test_web_feel.test_back_to_latest_travels_and_keeps_following` — `tests/test_web_feel.py:144-153`
- `test_web_feel.test_making_a_connection_the_default_moves_its_badge_and_says_so` — `tests/test_web_feel.py:156-180`
- `test_web_feel.test_chinese_covers_the_settings_pages_and_the_pickers` — `tests/test_web_feel.py:183-212`
- `test_web_feel.test_before_a_model_is_connected_the_cursor_is_not_in_the_message_box_but_typing_goes_there` — `tests/test_web_feel.py:215-226`
- `test_web_feel.test_a_reply_flows_in_at_a_pace_a_person_can_read` — `tests/test_web_feel.py:229-256`
- `test_web_feel.test_a_finished_turn_shows_the_whole_reply_before_the_next_frame` — `tests/test_web_feel.py:259-273`
- `test_web_feel.test_returning_to_a_live_reply_skips_only_the_accumulated_text` — `tests/test_web_feel.py:276-287`
- `test_web_feel.DRAG` — `tests/test_web_feel.py:290-290`
- `test_web_feel.RING` — `tests/test_web_feel.py:296-296`
- `test_web_feel.TURNING` — `tests/test_web_feel.py:297-297`
- `test_web_feel.test_files_held_over_the_window_ring_the_input_in_the_logos_colours` — `tests/test_web_feel.py:301-315`
- `test_web_feel.test_external_progress_keeps_the_open_work_and_reading_position` — `tests/test_web_feel.py:318-354`
- `test_web_feel.test_watched_journal_append_does_not_jump_back_to_the_first_search_match` — `tests/test_web_feel.py:357-370`

## test_web_file_revert.py（`tests/test_web_file_revert.py`，62 行）

- `test_web_file_revert` — 模块（`tests/test_web_file_revert.py:1-62`）
- `test_web_file_revert.project` — `tests/test_web_file_revert.py:11-11`
- `test_web_file_revert.chrome_page` — `tests/test_web_file_revert.py:12-12`
- `test_web_file_revert.test_confirm_whole_file_and_put_it_back` — `tests/test_web_file_revert.py:16-62`

## test_web_file_review.py（`tests/test_web_file_review.py`，345 行）

- `test_web_file_review` — 模块（`tests/test_web_file_review.py:1-345`）
- `test_web_file_review.client` — `tests/test_web_file_review.py:20-20`
- `test_web_file_review.chrome_page` — `tests/test_web_file_review.py:21-21`
- `test_web_file_review.launches` — `tests/test_web_file_review.py:22-22`
- `test_web_file_review.CASES` — `tests/test_web_file_review.py:24-24`
- `test_web_file_review.chart_png` — `tests/test_web_file_review.py:36-54`
- `test_web_file_review.chart_png.chunk` — `tests/test_web_file_review.py:50-51`
- `test_web_file_review.office_examples` — `tests/test_web_file_review.py:57-108`
- `test_web_file_review.write_examples` — `tests/test_web_file_review.py:111-177`
- `test_web_file_review.review` — `tests/test_web_file_review.py:181-200`
- `test_web_file_review.right_click` — `tests/test_web_file_review.py:203-210`
- `test_web_file_review.shot` — `tests/test_web_file_review.py:213-218`
- `test_web_file_review.test_file_matrix_previews_menus_downloads_copy_and_finder` — `tests/test_web_file_review.py:221-282`
- `test_web_file_review.test_html_source_refresh_tabs_browser_actions_and_mobile` — `tests/test_web_file_review.py:285-345`

## test_web_files.py（`tests/test_web_files.py`，500 行）

- `test_web_files` — 模块（`tests/test_web_files.py:1-500`）
- `test_web_files.chrome_page` — `tests/test_web_files.py:20-20`
- `test_web_files.client` — `tests/test_web_files.py:24-30`
- `test_web_files.launches` — `tests/test_web_files.py:34-46`
- `test_web_files.launches.run` — `tests/test_web_files.py:38-42`
- `test_web_files.test_local_markdown_links_have_open_and_menu_buttons` — `tests/test_web_files.py:54-59`
- `test_web_files.test_local_links_allow_whitespace_around_destination` — `tests/test_web_files.py:66-72`
- `test_web_files.test_padded_destinations_keep_web_links_and_scheme_checks` — `tests/test_web_files.py:75-80`
- `test_web_files.test_nonlocal_schemes_do_not_become_file_controls` — `tests/test_web_files.py:87-89`
- `test_web_files.test_links_escape_attributes_and_keep_web_links_and_code_labels` — `tests/test_web_files.py:92-99`
- `test_web_files.test_link_labels_format_emphasis_without_changing_code_or_destinations` — `tests/test_web_files.py:105-109`
- `test_web_files.test_linked_images_keep_local_images_and_use_only_the_remote_label` — `tests/test_web_files.py:113-119`
- `test_web_files.test_linked_web_image_without_alt_uses_its_address_without_linking_or_loading_it` — `tests/test_web_files.py:122-125`
- `test_web_files.test_web_links_show_a_site_icon_only_for_public_hosts` — `tests/test_web_files.py:137-144`
- `test_web_files.test_code_hosts_get_their_own_mark_in_the_links_colour_and_no_request` — `tests/test_web_files.py:154-157`
- `test_web_files.test_a_users_own_site_on_a_code_host_keeps_its_own_icon` — `tests/test_web_files.py:160-162`
- `test_web_files.test_web_link_icon_keeps_its_first_character_and_bare_addresses_get_one_too` — `tests/test_web_files.py:165-171`
- `test_web_files.test_bare_urls_in_chinese_prose_and_wrappers` — `tests/test_web_files.py:183-187`
- `test_web_files.test_bare_urls_preserve_destinations_without_eating_prose` — `tests/test_web_files.py:198-203`
- `test_web_files.test_bare_url_detection_leaves_code_and_non_web_text_alone` — `tests/test_web_files.py:210-211`
- `test_web_files.test_bare_urls_do_not_swallow_adjacent_inline_markup_or_nest_links` — `tests/test_web_files.py:214-221`
- `test_web_files.test_files_resolve_against_current_workdir_and_survive_reload` — `tests/test_web_files.py:225-249`
- `test_web_files.test_invalid_missing_outside_and_symlink_paths_are_refused` — `tests/test_web_files.py:252-263`
- `test_web_files.test_open_settings_only_launches_the_user_config_on_request` — `tests/test_web_files.py:266-286`
- `test_web_files.test_about_opens_the_user_config_without_an_active_session` — `tests/test_web_files.py:289-304`
- `test_web_files.test_native_actions_are_authenticated_post_only_and_use_argv` — `tests/test_web_files.py:307-325`
- `test_web_files.test_programs_cannot_be_opened_and_html_downloads_cannot_execute` — `tests/test_web_files.py:328-351`
- `test_web_files.test_native_failures_and_linux_fallback` — `tests/test_web_files.py:354-371`
- `test_web_files.test_file_links_in_saved_and_streaming_replies` — `tests/test_web_files.py:375-462`
- `test_web_files.test_a_site_icon_that_fails_becomes_the_globe_and_stays_one` — `tests/test_web_files.py:465-484`
- `test_web_files.test_the_page_may_load_site_icons_and_nothing_else_remote` — `tests/test_web_files.py:487-494`
- `test_web_files.test_reply_file_rejects_named_home_before_lookup` — `tests/test_web_files.py:497-500`

## test_web_images.py（`tests/test_web_images.py`，544 行）

- `test_web_images` — 模块（`tests/test_web_images.py:1-544`）
- `test_web_images.page` — `tests/test_web_images.py:13-13`
- `test_web_images.attach_images` — `tests/test_web_images.py:16-39`
- `test_web_images.assert_fitted` — `tests/test_web_images.py:42-56`
- `test_web_images.test_image_tiles_are_compact_wrap_and_preserve_the_draft` — `tests/test_web_images.py:59-111`
- `test_web_images.test_image_preview_fits_both_axes_and_resizes_without_scrolling` — `tests/test_web_images.py:115-136`
- `test_web_images.test_message_images_use_fitted_preview_and_preserve_other_dialogs` — `tests/test_web_images.py:139-148`
- `test_web_images.test_broken_image_preview_can_be_closed` — `tests/test_web_images.py:151-160`
- `test_web_images.picture_rect` — `tests/test_web_images.py:163-167`
- `test_web_images.mouse` — `tests/test_web_images.py:170-171`
- `test_web_images.test_image_zoom_controls_pan_keyboard_and_reopen` — `tests/test_web_images.py:174-227`
- `test_web_images.test_image_wheel_and_trackpad_zoom_at_pointer_without_zooming_page` — `tests/test_web_images.py:231-253`
- `test_web_images.test_touch_pinch_zoom_and_cancel_keep_preview_open` — `tests/test_web_images.py:256-276`
- `test_web_images.test_zoom_limits_localization_and_observer_cleanup` — `tests/test_web_images.py:279-304`
- `test_web_images.attach_in_order` — `tests/test_web_images.py:307-313`
- `test_web_images.shown_picture` — `tests/test_web_images.py:316-318`
- `test_web_images.test_images_shown_together_step_with_buttons_and_arrow_keys` — `tests/test_web_images.py:321-366`
- `test_web_images.touch` — `tests/test_web_images.py:369-371`
- `test_web_images.swipe` — `tests/test_web_images.py:374-377`
- `test_web_images.test_touch_swipe_steps_through_images_that_fit_and_pans_a_zoomed_one` — `tests/test_web_images.py:380-434`
- `test_web_images.test_touch_swipe_passes_a_broken_image_and_leaves_a_single_image_alone` — `tests/test_web_images.py:437-464`
- `test_web_images.test_stepping_stays_within_one_message_or_reply_and_passes_a_broken_image` — `tests/test_web_images.py:467-508`
- `test_web_images.test_image_actions_copy_original_pixels_and_save_current_attachment` — `tests/test_web_images.py:511-544`

## test_web_interactions.py（`tests/test_web_interactions.py`，209 行）

- `test_web_interactions` — 模块（`tests/test_web_interactions.py:1-209`）
- `test_web_interactions.chrome_page` — `tests/test_web_interactions.py:14-14`
- `test_web_interactions.client` — `tests/test_web_interactions.py:15-15`
- `test_web_interactions.ui` — `tests/test_web_interactions.py:19-28`
- `test_web_interactions.wait_for_menu_animation` — `tests/test_web_interactions.py:31-33`
- `test_web_interactions.click_outside_menu` — `tests/test_web_interactions.py:36-38`
- `test_web_interactions.test_menu_pointer_and_escape_contract` — `tests/test_web_interactions.py:42-61`
- `test_web_interactions.test_tab_leaves_menu_instead_of_leaving_a_stale_popup` — `tests/test_web_interactions.py:65-73`
- `test_web_interactions.test_a_choice_in_a_menu_is_ticked_at_its_end_and_a_long_heading_does_not_stretch_the_menu` — `tests/test_web_interactions.py:76-100`
- `test_web_interactions.test_menu_keyboard_navigation_does_not_type_into_the_draft` — `tests/test_web_interactions.py:103-117`
- `test_web_interactions.test_model_picker_closes_when_keyboard_focus_moves_outside` — `tests/test_web_interactions.py:120-125`
- `test_web_interactions.test_resize_dismisses_popups_anchored_to_the_old_layout` — `tests/test_web_interactions.py:129-137`
- `test_web_interactions.test_opening_a_dialog_with_a_shortcut_dismisses_the_previous_menu` — `tests/test_web_interactions.py:140-151`
- `test_web_interactions.test_escape_in_search_only_closes_search_and_never_interrupts_the_turn` — `tests/test_web_interactions.py:154-169`
- `test_web_interactions.test_side_panel_keeps_keyboard_focus_after_switching_and_closing` — `tests/test_web_interactions.py:172-180`
- `test_web_interactions.test_seeded_pointer_sequences_keep_one_popup_and_preserve_the_draft` — `tests/test_web_interactions.py:183-209`

## test_web_languages.py（`tests/test_web_languages.py`，233 行）

- `test_web_languages` — 模块（`tests/test_web_languages.py:1-233`）
- `test_web_languages.locales` — `tests/test_web_languages.py:15-15`
- `test_web_languages.client` — `tests/test_web_languages.py:16-16`
- `test_web_languages.chrome_page` — `tests/test_web_languages.py:17-17`
- `test_web_languages.test_switch_languages_without_reloading_or_translating_content` — `tests/test_web_languages.py:20-63`
- `test_web_languages.test_packs_load_locally_and_keep_placeholders` — `tests/test_web_languages.py:66-115`
- `test_web_languages.test_runtime_language_change_keeps_state_and_refreshes_dynamic_labels` — `tests/test_web_languages.py:118-147`
- `test_web_languages.test_first_visit_uses_browser_preference_but_saved_choice_wins` — `tests/test_web_languages.py:150-160`
- `test_web_languages.test_delayed_startup_pack_updates_existing_controls_and_first_settings_render` — `tests/test_web_languages.py:163-182`
- `test_web_languages.test_german_controls_do_not_translate_code_or_filenames` — `tests/test_web_languages.py:185-200`
- `test_web_languages.test_english_keeps_browser_region` — `tests/test_web_languages.py:203-214`
- `test_web_languages.test_invalid_connection_region_shows_localized_example` — `tests/test_web_languages.py:217-233`

## test_web_layout.py（`tests/test_web_layout.py`，589 行）

- `test_web_layout` — 模块（`tests/test_web_layout.py:1-589`）
- `test_web_layout.chrome_page` — `tests/test_web_layout.py:12-12`
- `test_web_layout.client` — `tests/test_web_layout.py:13-13`
- `test_web_layout.menu_item` — `tests/test_web_layout.py:16-19`
- `test_web_layout.workspace_menu` — `tests/test_web_layout.py:22-24`
- `test_web_layout.pointer` — `tests/test_web_layout.py:27-28`
- `test_web_layout.click_at` — `tests/test_web_layout.py:31-33`
- `test_web_layout.click_control` — `tests/test_web_layout.py:36-39`
- `test_web_layout.press_enter` — `tests/test_web_layout.py:42-46`
- `test_web_layout.assert_three_header_icons` — `tests/test_web_layout.py:49-55`
- `test_web_layout.test_mark_unread_survives_sidebar_refresh_until_reviewed_or_opened` — `tests/test_web_layout.py:58-95`
- `test_web_layout.test_menu_triggers_toggle_with_real_pointer_and_keyboard_events` — `tests/test_web_layout.py:98-127`
- `test_web_layout.test_menu_focus_is_quiet_for_pointer_and_visible_for_keyboard` — `tests/test_web_layout.py:130-169`
- `test_web_layout.test_menu_focus_is_quiet_for_pointer_and_visible_for_keyboard.focus_style` — `tests/test_web_layout.py:134-137`
- `test_web_layout.test_panel_opens_immediately_and_ignores_closed_or_outdated_requests` — `tests/test_web_layout.py:172-206`
- `test_web_layout.test_settings_dismisses_only_a_complete_backdrop_click` — `tests/test_web_layout.py:209-230`
- `test_web_layout.test_header_has_three_aligned_icons_with_and_without_a_project` — `tests/test_web_layout.py:233-262`
- `test_web_layout.test_sidebar_section_titles_and_add_buttons_share_alignment` — `tests/test_web_layout.py:265-293`
- `test_web_layout.test_sidebar_search_and_inbox_are_reachable_without_project_tabs` — `tests/test_web_layout.py:296-312`
- `test_web_layout.test_workspace_menu_retains_git_editor_scripts_and_panels` — `tests/test_web_layout.py:315-383`
- `test_web_layout.test_start_page_keeps_project_and_composer_together_without_suggestions` — `tests/test_web_layout.py:386-406`
- `test_web_layout.test_long_workspace_menu_and_script_editor_fit_small_windows` — `tests/test_web_layout.py:409-431`
- `test_web_layout.test_grouped_settings_mobile_picker_shortcuts_and_chinese_labels` — `tests/test_web_layout.py:434-464`
- `test_web_layout.test_sidebar_resize_handle_hover_shows_only_a_thin_line` — `tests/test_web_layout.py:467-479`
- `test_web_layout.test_the_composer_keeps_to_the_column_of_the_text_at_every_width` — `tests/test_web_layout.py:482-493`
- `test_web_layout.test_grey_words_can_be_read_on_every_surface_of_both_themes` — `tests/test_web_layout.py:496-512`
- `test_web_layout.test_grey_words_can_be_read_on_every_surface_of_both_themes.light` — `tests/test_web_layout.py:499-502`
- `test_web_layout.test_type_and_corners_come_from_one_scale` — `tests/test_web_layout.py:515-522`
- `test_web_layout.test_long_names_give_way_and_leave_what_is_beside_them_whole` — `tests/test_web_layout.py:525-588`

## test_web_locales.py（`tests/test_web_locales.py`，75 行）

- `test_web_locales` — 模块（`tests/test_web_locales.py:1-75`）
- `test_web_locales.SCRIPT` — `tests/test_web_locales.py:10-10`
- `test_web_locales.locales` — `tests/test_web_locales.py:11-11`
- `test_web_locales.test_web_catalogs_match_source` — `tests/test_web_locales.py:14-15`
- `test_web_locales.demo` — `tests/test_web_locales.py:18-24`
- `test_web_locales.test_detect_unregistered_or_untranslated_label` — `tests/test_web_locales.py:34-46`
- `test_web_locales.test_translate_missing_keys_without_overwriting_on_bad_input` — `tests/test_web_locales.py:49-63`
- `test_web_locales.test_connection_examples_match_the_address_fields` — `tests/test_web_locales.py:66-75`

## test_web_math.py（`tests/test_web_math.py`，286 行）

- `test_web_math` — 模块（`tests/test_web_math.py:1-286`）
- `test_web_math.MD` — `tests/test_web_math.py:16-16`
- `test_web_math.ICONS` — `tests/test_web_math.py:17-17`
- `test_web_math.markdown` — `tests/test_web_math.py:20-30`
- `test_web_math.test_math_is_native_mathml_without_a_library` — `tests/test_web_math.py:71-79`
- `test_web_math.test_environments_have_real_rows_cells_and_alignment` — `tests/test_web_math.py:84-100`
- `test_web_math.test_unsupported_malformed_and_oversized_tex_remains_escaped_source` — `tests/test_web_math.py:110-114`
- `test_web_math.test_latex_code_is_highlighted_not_rendered_and_source_survives` — `tests/test_web_math.py:117-125`
- `test_web_math.test_delimiters_do_not_cross_code_or_eat_markdown_and_comments_end_at_newline` — `tests/test_web_math.py:128-137`
- `test_web_math.test_dollars_that_are_not_math_stay_as_written` — `tests/test_web_math.py:165-168`
- `test_web_math.test_math_style_is_scoped_to_its_group` — `tests/test_web_math.py:171-174`
- `test_web_math.math_of` — `tests/test_web_math.py:177-181`
- `test_web_math.test_a_short_formula_needs_no_operator_to_be_math` — `tests/test_web_math.py:187-189`
- `test_web_math.test_common_tex_is_set_rather_than_left_as_source` — `tests/test_web_math.py:226-227`
- `test_web_math.test_tex_outside_the_subset_is_still_shown_as_its_source` — `tests/test_web_math.py:234-236`
- `test_web_math.test_row_spacing_and_dollars_in_text_are_not_printed` — `tests/test_web_math.py:239-245`
- `test_web_math.test_array_rules_follow_the_column_spec_and_hline` — `tests/test_web_math.py:248-254`
- `test_web_math.test_a_bar_in_table_math_is_not_a_column_edge_and_a_norm_stays_a_norm` — `tests/test_web_math.py:257-265`
- `test_web_math.test_display_math_in_a_list_item_and_before_punctuation` — `tests/test_web_math.py:268-276`
- `test_web_math.test_a_numbered_environment_needs_no_dollars_but_only_on_its_own_lines` — `tests/test_web_math.py:279-285`

## test_web_math_ui.py（`tests/test_web_math_ui.py`，200 行）

- `test_web_math_ui` — 模块（`tests/test_web_math_ui.py:1-200`）
- `test_web_math_ui.page` — `tests/test_web_math_ui.py:9-9`
- `test_web_math_ui.SHOWCASE` — `tests/test_web_math_ui.py:11-11`
- `test_web_math_ui.show` — `tests/test_web_math_ui.py:33-34`
- `test_web_math_ui.test_native_math_layout_highlighting_and_no_remote_dependencies` — `tests/test_web_math_ui.py:37-65`
- `test_web_math_ui.test_streamed_code_recolours_without_losing_wrap_focus_or_copy` — `tests/test_web_math_ui.py:68-88`
- `test_web_math_ui.test_math_and_code_themes_and_horizontal_overflow_stay_local` — `tests/test_web_math_ui.py:91-112`
- `test_web_math_ui.test_math_in_document_preview_is_not_translated_as_ui_chrome` — `tests/test_web_math_ui.py:115-119`
- `test_web_math_ui.test_inline_limits_and_formula_source_copy` — `tests/test_web_math_ui.py:122-138`
- `test_web_math_ui.REPORTED` — `tests/test_web_math_ui.py:141-141`
- `test_web_math_ui.test_reported_math_is_set_aligned_and_ruled` — `tests/test_web_math_ui.py:173-199`

## test_web_model_metadata.py（`tests/test_web_model_metadata.py`，239 行）

- `test_web_model_metadata` — 模块（`tests/test_web_model_metadata.py:1-239`）
- `test_web_model_metadata.client` — `tests/test_web_model_metadata.py:15-15`
- `test_web_model_metadata.chrome_page` — `tests/test_web_model_metadata.py:16-16`
- `test_web_model_metadata.catalog` — `tests/test_web_model_metadata.py:20-28`
- `test_web_model_metadata.value` — `tests/test_web_model_metadata.py:31-32`
- `test_web_model_metadata.limits` — `tests/test_web_model_metadata.py:35-37`
- `test_web_model_metadata.choose` — `tests/test_web_model_metadata.py:40-42`
- `test_web_model_metadata.test_selecting_and_typing_fill_limits_and_unknown_models_clear_only_automatic_values` — `tests/test_web_model_metadata.py:45-69`
- `test_web_model_metadata.test_automatic_limits_save_per_model_and_existing_sessions_stay_unchanged` — `tests/test_web_model_metadata.py:72-95`
- `test_web_model_metadata.test_editing_and_clearing_saved_suggestions_updates_the_same_model` — `tests/test_web_model_metadata.py:98-125`
- `test_web_model_metadata.test_unsaved_custom_connection_can_fill_limits_without_loading_remote_models` — `tests/test_web_model_metadata.py:128-146`
- `test_web_model_metadata.test_existing_manual_connection_limits_are_not_replaced` — `tests/test_web_model_metadata.py:149-160`
- `test_web_model_metadata.test_removing_known_model_override_does_not_restore_it_from_catalog` — `tests/test_web_model_metadata.py:163-173`
- `test_web_model_metadata.test_late_metadata_cannot_overwrite_a_newer_model_or_manual_edit` — `tests/test_web_model_metadata.py:176-190`
- `test_web_model_metadata.test_lookup_failure_keeps_custom_model_usable` — `tests/test_web_model_metadata.py:193-204`
- `test_web_model_metadata.test_real_bundled_metadata_in_chinese_desktop_and_mobile` — `tests/test_web_model_metadata.py:207-239`

## test_web_model_picker.py（`tests/test_web_model_picker.py`，510 行）

- `test_web_model_picker` — 模块（`tests/test_web_model_picker.py:1-510`）
- `test_web_model_picker.client` — `tests/test_web_model_picker.py:19-19`
- `test_web_model_picker.chrome_page` — `tests/test_web_model_picker.py:20-20`
- `test_web_model_picker.model_service` — `tests/test_web_model_picker.py:21-21`
- `test_web_model_picker.CLAUDE` — `tests/test_web_model_picker.py:22-22`
- `test_web_model_picker.DEEPSEEK` — `tests/test_web_model_picker.py:23-23`
- `test_web_model_picker.services` — `tests/test_web_model_picker.py:26-33`
- `test_web_model_picker.activate` — `tests/test_web_model_picker.py:36-38`
- `test_web_model_picker.picker` — `tests/test_web_model_picker.py:41-44`
- `test_web_model_picker.choose` — `tests/test_web_model_picker.py:47-50`
- `test_web_model_picker.test_existing_chatgpt_signin_refreshes_composer_before_showing_ready` — `tests/test_web_model_picker.py:54-82`
- `test_web_model_picker.test_existing_chatgpt_signin_refreshes_composer_before_showing_ready.sign_in` — `tests/test_web_model_picker.py:55-57`
- `test_web_model_picker.test_settings_shows_the_conversations_connection_not_its_endpoint` — `tests/test_web_model_picker.py:85-101`
- `test_web_model_picker.test_favorites_follow_the_conversations_connection` — `tests/test_web_model_picker.py:106-132`
- `test_web_model_picker.STAR` — `tests/test_web_model_picker.py:135-135`
- `test_web_model_picker.HEADINGS` — `tests/test_web_model_picker.py:137-137`
- `test_web_model_picker.test_favorites_are_kept_per_connection` — `tests/test_web_model_picker.py:140-170`
- `test_web_model_picker.test_lists_kept_before_show_on_each_connection_until_it_has_its_own` — `tests/test_web_model_picker.py:173-194`
- `test_web_model_picker.test_pending_new_model_does_not_follow_a_default_connection_change` — `tests/test_web_model_picker.py:197-210`
- `test_web_model_picker.test_old_discovery_cannot_fill_or_finish_a_new_request_even_after_switching_back` — `tests/test_web_model_picker.py:214-249`
- `test_web_model_picker.test_unavailable_discovery_keeps_manual_input_without_advertising_global_history` — `tests/test_web_model_picker.py:253-283`
- `test_web_model_picker.test_unavailable_discovery_keeps_manual_input_without_advertising_global_history.unavailable` — `tests/test_web_model_picker.py:259-262`
- `test_web_model_picker.test_saved_new_model_is_restored_only_for_the_same_connection` — `tests/test_web_model_picker.py:286-304`
- `test_web_model_picker.test_default_change_before_creation_cannot_apply_a_pick_from_the_old_connection` — `tests/test_web_model_picker.py:307-317`
- `test_web_model_picker.test_first_message_uses_the_picker_at_send_time` — `tests/test_web_model_picker.py:321-360`
- `test_web_model_picker.test_first_send_keeps_draft_if_connection_is_deleted_or_edited` — `tests/test_web_model_picker.py:364-382`
- `test_web_model_picker.test_editing_a_connection_invalidates_its_cache_but_preserves_the_old_session` — `tests/test_web_model_picker.py:385-405`
- `test_web_model_picker.test_model_scope_is_shared_by_state_and_discovery_and_ignores_model_and_effort` — `tests/test_web_model_picker.py:408-420`
- `test_web_model_picker.test_discovery_from_a_new_default_cannot_be_shown_under_the_old_scope` — `tests/test_web_model_picker.py:423-434`
- `test_web_model_picker.test_model_scope_changes_with_connection_identity` — `tests/test_web_model_picker.py:441-447`
- `test_web_model_picker.test_gateway_model_scope_does_not_change_with_the_models_route` — `tests/test_web_model_picker.py:450-454`
- `test_web_model_picker.test_safe_discovery_errors_keep_manual_model_entry` — `tests/test_web_model_picker.py:461-483`
- `test_web_model_picker.test_persistent_is_an_explicit_choice_only_on_the_supported_model` — `tests/test_web_model_picker.py:486-510`

## test_web_model_picker_groups.py（`tests/test_web_model_picker_groups.py`，906 行）

- `test_web_model_picker_groups` — 模块（`tests/test_web_model_picker_groups.py:1-906`）
- `test_web_model_picker_groups.client` — `tests/test_web_model_picker_groups.py:17-17`
- `test_web_model_picker_groups.chrome_page` — `tests/test_web_model_picker_groups.py:18-18`
- `test_web_model_picker_groups.C_BASE` — `tests/test_web_model_picker_groups.py:21-21`
- `test_web_model_picker_groups.GEMINI` — `tests/test_web_model_picker_groups.py:22-22`
- `test_web_model_picker_groups.ROWS` — `tests/test_web_model_picker_groups.py:23-23`
- `test_web_model_picker_groups.CURRENT` — `tests/test_web_model_picker_groups.py:24-24`
- `test_web_model_picker_groups.SWITCH` — `tests/test_web_model_picker_groups.py:25-25`
- `test_web_model_picker_groups.ITEMS` — `tests/test_web_model_picker_groups.py:26-26`
- `test_web_model_picker_groups.CHIP` — `tests/test_web_model_picker_groups.py:27-27`
- `test_web_model_picker_groups.services` — `tests/test_web_model_picker_groups.py:30-39`
- `test_web_model_picker_groups.gate_models` — `tests/test_web_model_picker_groups.py:42-54`
- `test_web_model_picker_groups.gate_models.models` — `tests/test_web_model_picker_groups.py:47-50`
- `test_web_model_picker_groups.new_page` — `tests/test_web_model_picker_groups.py:57-59`
- `test_web_model_picker_groups.open_picker` — `tests/test_web_model_picker_groups.py:62-64`
- `test_web_model_picker_groups.browse` — `tests/test_web_model_picker_groups.py:67-70`
- `test_web_model_picker_groups.search` — `tests/test_web_model_picker_groups.py:73-75`
- `test_web_model_picker_groups.option` — `tests/test_web_model_picker_groups.py:78-80`
- `test_web_model_picker_groups.choose_group` — `tests/test_web_model_picker_groups.py:83-87`
- `test_web_model_picker_groups.clean` — `tests/test_web_model_picker_groups.py:90-92`
- `test_web_model_picker_groups.test_switcher_only_on_new_conversations_and_other_lists_load_on_demand` — `tests/test_web_model_picker_groups.py:95-125`
- `test_web_model_picker_groups.test_search_crosses_connections_and_clearing_it_restores_the_browsed_list` — `tests/test_web_model_picker_groups.py:128-149`
- `test_web_model_picker_groups.test_clicking_a_groups_row_activates_that_connection_for_the_first_message` — `tests/test_web_model_picker_groups.py:152-170`
- `test_web_model_picker_groups.test_enter_on_a_group_row_switches_connections_too` — `tests/test_web_model_picker_groups.py:173-194`
- `test_web_model_picker_groups.test_a_shared_model_is_marked_current_only_in_the_default_list` — `tests/test_web_model_picker_groups.py:197-221`
- `test_web_model_picker_groups.test_favorites_only_no_recent_read_write_or_reordering` — `tests/test_web_model_picker_groups.py:224-242`
- `test_web_model_picker_groups.test_slow_discovery_on_one_connection_does_not_replace_another_list` — `tests/test_web_model_picker_groups.py:245-265`
- `test_web_model_picker_groups.test_a_late_answer_is_not_drawn_into_a_reopened_panel` — `tests/test_web_model_picker_groups.py:268-286`
- `test_web_model_picker_groups.test_a_failing_connection_shows_its_error_inline_and_the_rest_still_work` — `tests/test_web_model_picker_groups.py:289-311`
- `test_web_model_picker_groups.test_a_failing_connection_shows_its_error_inline_and_the_rest_still_work.models` — `tests/test_web_model_picker_groups.py:294-297`
- `test_web_model_picker_groups.test_a_connection_without_a_default_model_saves_the_pick_and_activates` — `tests/test_web_model_picker_groups.py:314-339`
- `test_web_model_picker_groups.test_a_connection_without_a_default_model_saves_the_pick_and_activates.models` — `tests/test_web_model_picker_groups.py:321-322`
- `test_web_model_picker_groups.test_a_typed_custom_name_still_applies_to_the_default_connection` — `tests/test_web_model_picker_groups.py:342-358`
- `test_web_model_picker_groups.test_settings_changes_show_up_when_the_panel_is_opened_again` — `tests/test_web_model_picker_groups.py:361-385`
- `test_web_model_picker_groups.test_enter_right_after_opening_cannot_switch_from_a_namesake_group_row` — `tests/test_web_model_picker_groups.py:388-412`
- `test_web_model_picker_groups.test_a_star_click_in_a_group_rehighlights_that_groups_row` — `tests/test_web_model_picker_groups.py:415-428`
- `test_web_model_picker_groups.test_the_grouped_panel_in_chinese_shows_no_untranslated_chrome` — `tests/test_web_model_picker_groups.py:431-460`
- `test_web_model_picker_groups.test_the_grouped_panel_in_chinese_shows_no_untranslated_chrome.models` — `tests/test_web_model_picker_groups.py:438-439`
- `test_web_model_picker_groups.ON` — `tests/test_web_model_picker_groups.py:463-463`
- `test_web_model_picker_groups.test_picking_after_an_edit_elsewhere_does_not_overwrite_it` — `tests/test_web_model_picker_groups.py:467-498`
- `test_web_model_picker_groups.test_picking_after_an_edit_elsewhere_does_not_overwrite_it.models` — `tests/test_web_model_picker_groups.py:476-477`
- `test_web_model_picker_groups.test_an_overview_reload_during_the_pick_keeps_the_picked_model` — `tests/test_web_model_picker_groups.py:501-522`
- `test_web_model_picker_groups.test_a_slow_default_connection_does_not_hold_back_the_groups` — `tests/test_web_model_picker_groups.py:525-544`
- `test_web_model_picker_groups.test_a_late_group_answer_keeps_the_keyboard_highlight` — `tests/test_web_model_picker_groups.py:547-568`
- `test_web_model_picker_groups.click_at` — `tests/test_web_model_picker_groups.py:571-573`
- `test_web_model_picker_groups.test_a_late_group_answer_does_not_move_rows_under_the_pointer` — `tests/test_web_model_picker_groups.py:576-605`
- `test_web_model_picker_groups.test_short_windows_keep_the_panel_off_the_chip` — `tests/test_web_model_picker_groups.py:608-629`
- `test_web_model_picker_groups.test_namesake_options_are_distinguished_by_their_group` — `tests/test_web_model_picker_groups.py:632-645`
- `test_web_model_picker_groups.test_an_exact_id_another_connection_lists_is_highlighted_there` — `tests/test_web_model_picker_groups.py:648-669`
- `test_web_model_picker_groups.test_group_rows_are_styled_like_default_rows` — `tests/test_web_model_picker_groups.py:672-698`
- `test_web_model_picker_groups.test_a_keyless_openai_chat_connection_lists_models_in_its_group` — `tests/test_web_model_picker_groups.py:701-728`
- `test_web_model_picker_groups.test_a_keyless_openai_chat_connection_lists_models_in_its_group.models` — `tests/test_web_model_picker_groups.py:711-712`
- `test_web_model_picker_groups.test_typing_after_navigating_moves_the_highlight_to_the_first_match` — `tests/test_web_model_picker_groups.py:731-745`
- `test_web_model_picker_groups.test_typing_an_exact_id_of_a_group_wins_over_a_prefix_match_of_the_default_list` — `tests/test_web_model_picker_groups.py:748-773`
- `test_web_model_picker_groups.test_typing_an_id_the_default_list_also_lists_stays_on_the_default_connection` — `tests/test_web_model_picker_groups.py:776-800`
- `test_web_model_picker_groups.test_favorites_show_their_connection_and_route_in_the_list_and_composer` — `tests/test_web_model_picker_groups.py:803-840`
- `test_web_model_picker_groups.test_browsing_is_local_and_clicking_keeps_the_same_panel` — `tests/test_web_model_picker_groups.py:843-878`
- `test_web_model_picker_groups.test_a_conversation_moves_to_another_connections_model` — `tests/test_web_model_picker_groups.py:881-906`

## test_web_model_settings.py（`tests/test_web_model_settings.py`，679 行）

- `test_web_model_settings` — 模块（`tests/test_web_model_settings.py:1-679`）
- `test_web_model_settings.client` — `tests/test_web_model_settings.py:17-17`
- `test_web_model_settings.chrome_page` — `tests/test_web_model_settings.py:18-18`
- `test_web_model_settings.offline_discovery` — `tests/test_web_model_settings.py:22-23`
- `test_web_model_settings.open_models` — `tests/test_web_model_settings.py:26-28`
- `test_web_model_settings.fill` — `tests/test_web_model_settings.py:31-33`
- `test_web_model_settings.save` — `tests/test_web_model_settings.py:36-39`
- `test_web_model_settings.loaded` — `tests/test_web_model_settings.py:42-45`
- `test_web_model_settings.test_models_edits_defaults_without_changing_existing_session_or_other_settings` — `tests/test_web_model_settings.py:48-82`
- `test_web_model_settings.test_load_models_is_explicit_uses_saved_defaults_and_accepts_custom_ids` — `tests/test_web_model_settings.py:85-117`
- `test_web_model_settings.test_custom_connection_key_gateway_and_extra_parameters_round_trip` — `tests/test_web_model_settings.py:120-148`
- `test_web_model_settings.test_invalid_json_and_failed_save_preserve_draft_and_do_not_change_settings` — `tests/test_web_model_settings.py:151-169`
- `test_web_model_settings.test_general_keeps_limits_and_environment_folded_and_saves_only_them` — `tests/test_web_model_settings.py:172-188`
- `test_web_model_settings.test_invalid_connection_settings_do_not_partially_save` — `tests/test_web_model_settings.py:194-198`
- `test_web_model_settings.test_cancelled_signin_preserves_the_next_connection_form` — `tests/test_web_model_settings.py:203-232`
- `test_web_model_settings.test_empty_model_and_effort_restore_defaults_and_custom_chatgpt_auth_is_rejected` — `tests/test_web_model_settings.py:235-252`
- `test_web_model_settings.test_model_discovery_failure_keeps_custom_input_and_mobile_layout_fits` — `tests/test_web_model_settings.py:255-285`
- `test_web_model_settings.test_model_discovery_failure_keeps_custom_input_and_mobile_layout_fits.unavailable` — `tests/test_web_model_settings.py:256-257`
- `test_web_model_settings.test_gateway_can_configure_the_runtime_supported_anthropic_endpoint` — `tests/test_web_model_settings.py:289-296`
- `test_web_model_settings.test_slow_discovery_does_not_replace_choices_after_connection_changes` — `tests/test_web_model_settings.py:299-315`
- `test_web_model_settings.test_key_save_failure_is_explicit_and_unlocks_form_without_losing_key` — `tests/test_web_model_settings.py:318-332`
- `test_web_model_settings.test_advanced_can_load_new_connection_models_immediately_after_saving` — `tests/test_web_model_settings.py:335-350`
- `test_web_model_settings.test_model_configuration_has_chinese_labels_without_translating_model_ids` — `tests/test_web_model_settings.py:353-367`
- `test_web_model_settings.test_save_locks_the_submitted_form_until_defaults_are_written` — `tests/test_web_model_settings.py:370-386`
- `test_web_model_settings.click` — `tests/test_web_model_settings.py:389-393`
- `test_web_model_settings.edit` — `tests/test_web_model_settings.py:396-399`
- `test_web_model_settings.choose` — `tests/test_web_model_settings.py:402-405`
- `test_web_model_settings.pick` — `tests/test_web_model_settings.py:408-410`
- `test_web_model_settings.wait_editor` — `tests/test_web_model_settings.py:413-414`
- `test_web_model_settings.test_add_edit_discover_and_switch_independent_connections` — `tests/test_web_model_settings.py:417-469`
- `test_web_model_settings.test_finishing_connection_keeps_edits_saved_while_form_was_open` — `tests/test_web_model_settings.py:472-493`
- `test_web_model_settings.test_model_override_editor_roundtrips_and_removal_restores_connection_limits` — `tests/test_web_model_settings.py:496-527`
- `test_web_model_settings.test_dirty_switch_can_be_cancelled_without_losing_key_or_draft` — `tests/test_web_model_settings.py:530-548`
- `test_web_model_settings.test_nondefault_delete_requires_confirmation_and_preserves_saved_key` — `tests/test_web_model_settings.py:551-571`
- `test_web_model_settings.test_models_page_lists_each_connection_with_its_model_and_key_and_edits_the_one_picked` — `tests/test_web_model_settings.py:574-604`
- `test_web_model_settings.test_preset_match_uses_service_not_display_name` — `tests/test_web_model_settings.py:608-630`
- `test_web_model_settings.test_gateway_icon_is_generated_or_chosen_without_changing_the_model` — `tests/test_web_model_settings.py:633-679`

## test_web_no_project.py（`tests/test_web_no_project.py`，319 行）

- `test_web_no_project` — 模块（`tests/test_web_no_project.py:1-319`）
- `test_web_no_project.chrome_page` — `tests/test_web_no_project.py:15-15`
- `test_web_no_project.test_no_project_browser_turn_navigation_and_restore` — `tests/test_web_no_project.py:18-81`
- `test_web_no_project.test_desktop_restores_selection_or_starts_with_no_project` — `tests/test_web_no_project.py:85-108`
- `test_web_no_project.test_conversations_pagination_pins_archives_search_and_keyboard` — `tests/test_web_no_project.py:111-232`
- `test_web_no_project.test_pinned_conversations_activity_and_sticky_section_headings` — `tests/test_web_no_project.py:235-319`

## test_web_no_reasoning.py（`tests/test_web_no_reasoning.py`，66 行）

- `test_web_no_reasoning` — 模块（`tests/test_web_no_reasoning.py:1-66`）
- `test_web_no_reasoning.page` — `tests/test_web_no_reasoning.py:12-12`
- `test_web_no_reasoning.test_live_reasoning_is_not_rendered_or_used_as_status_regardless_of_old_preferences` — `tests/test_web_no_reasoning.py:16-37`
- `test_web_no_reasoning.test_history_hides_thoughts_while_preserving_answers_tool_titles_source_and_output` — `tests/test_web_no_reasoning.py:40-58`
- `test_web_no_reasoning.test_general_no_longer_offers_reasoning_display_controls` — `tests/test_web_no_reasoning.py:61-66`

## test_web_notices.py（`tests/test_web_notices.py`，155 行）

- `test_web_notices` — 模块（`tests/test_web_notices.py:1-155`）
- `test_web_notices.chrome_page` — `tests/test_web_notices.py:14-14`
- `test_web_notices.client` — `tests/test_web_notices.py:15-15`
- `test_web_notices.stopped` — `tests/test_web_notices.py:19-32`
- `test_web_notices.begin_rewind` — `tests/test_web_notices.py:35-40`
- `test_web_notices.test_rewind_refreshes_stale_busy_state_after_stop` — `tests/test_web_notices.py:43-48`
- `test_web_notices.test_rewind_error_notice_is_cleared_on_navigation` — `tests/test_web_notices.py:52-61`
- `test_web_notices.test_late_rewind_response_cannot_change_another_conversation` — `tests/test_web_notices.py:65-78`
- `test_web_notices.test_switch_while_confirming_rewind_never_targets_the_new_session` — `tests/test_web_notices.py:81-86`
- `test_web_notices.test_late_stop_failure_cannot_unstop_the_new_session` — `tests/test_web_notices.py:89-95`
- `test_web_notices.test_chinese_draft_larger_than_keepalive_byte_limit_saves` — `tests/test_web_notices.py:99-107`
- `test_web_notices.test_failed_draft_sync_retries_and_clears_the_warning` — `tests/test_web_notices.py:111-129`
- `test_web_notices.test_late_connection_probe_cannot_revive_old_session_or_notice` — `tests/test_web_notices.py:133-145`
- `test_web_notices.test_failed_connection_probe_does_not_pretend_running_turn_is_idle` — `tests/test_web_notices.py:148-155`

## test_web_pacer.py（`tests/test_web_pacer.py`，22 行）

- `test_web_pacer` — 模块（`tests/test_web_pacer.py:1-22`）
- `test_web_pacer.test_streamed_text_is_drawn_at_a_pace_the_machine_keeps_up_with` — `tests/test_web_pacer.py:12-22`

## test_web_panels.py（`tests/test_web_panels.py`，140 行）

- `test_web_panels` — 模块（`tests/test_web_panels.py:1-140`）
- `test_web_panels.WEB` — `tests/test_web_panels.py:14-14`
- `test_web_panels.run` — `tests/test_web_panels.py:17-26`
- `test_web_panels.screen` — `tests/test_web_panels.py:29-31`
- `test_web_panels.test_the_terminal_moves_its_cursor_erases_and_overwrites_as_a_shell_expects` — `tests/test_web_panels.py:34-37`
- `test_web_panels.test_colours_and_attributes_are_kept_per_cell` — `tests/test_web_panels.py:40-44`
- `test_web_panels.test_combining_marks_stay_with_their_base_across_writes_and_at_the_margin` — `tests/test_web_panels.py:47-59`
- `test_web_panels.test_marks_keep_the_base_style_and_do_not_displace_the_next_character` — `tests/test_web_panels.py:62-66`
- `test_web_panels.test_a_mark_without_a_base_does_not_consume_a_column_or_replace_existing_text` — `tests/test_web_panels.py:69-73`
- `test_web_panels.test_combining_runs_stay_bounded_without_advancing_or_forcing_an_early_wrap` — `tests/test_web_panels.py:76-80`
- `test_web_panels.test_wide_characters_take_two_cells_and_lines_wrap_at_the_edge` — `tests/test_web_panels.py:83-84`
- `test_web_panels.test_full_screen_programs_get_their_alternate_screen_and_scroll_region_back` — `tests/test_web_panels.py:87-92`
- `test_web_panels.test_lines_scrolled_off_stay_in_the_scrollback_and_resizing_keeps_the_last_lines` — `tests/test_web_panels.py:95-99`
- `test_web_panels.test_the_shell_s_questions_are_answered_and_keys_follow_its_cursor_mode` — `tests/test_web_panels.py:102-109`
- `test_web_panels.model_label` — `tests/test_web_panels.py:112-116`
- `test_web_panels.test_the_composer_names_a_model_as_people_say_it` — `tests/test_web_panels.py:128-129`
- `test_web_panels.test_diff_lines_carry_their_numbers_and_file_for_a_review_comment_and_are_coloured` — `tests/test_web_panels.py:132-140`

## test_web_polish.py（`tests/test_web_polish.py`，1024 行）

- `test_web_polish` — 模块（`tests/test_web_polish.py:1-1024`）
- `test_web_polish.page` — `tests/test_web_polish.py:11-11`
- `test_web_polish.turn` — `tests/test_web_polish.py:14-25`
- `test_web_polish.test_one_click_on_a_turns_line_shows_its_commands` — `tests/test_web_polish.py:28-38`
- `test_web_polish.test_what_a_turn_changed_sits_with_its_answer_above_its_copy_and_time` — `tests/test_web_polish.py:41-51`
- `test_web_polish.test_what_the_person_sent_is_a_bubble_on_the_right_as_wide_as_its_words` — `tests/test_web_polish.py:54-83`
- `test_web_polish.conversation` — `tests/test_web_polish.py:86-92`
- `test_web_polish.test_a_notice_is_as_wide_as_its_words_and_not_one_more_outlined_box_over_the_input` — `tests/test_web_polish.py:95-127`
- `test_web_polish.test_a_passing_notice_stands_clear_of_the_composer_and_over_the_conversation` — `tests/test_web_polish.py:130-161`
- `test_web_polish.test_a_failed_turn_is_read_in_plain_text_beside_a_red_mark_and_retried_with_a_button` — `tests/test_web_polish.py:164-184`
- `test_web_polish.test_a_failed_turn_is_tinted_as_the_retry_before_it_was_and_offers_to_try_again_in_chinese` — `tests/test_web_polish.py:187-205`
- `test_web_polish.test_the_send_button_steps_back_while_there_is_nothing_to_send` — `tests/test_web_polish.py:208-215`
- `test_web_polish.test_a_message_without_a_model_opens_the_way_to_connect_one_and_stays` — `tests/test_web_polish.py:218-233`
- `test_web_polish.test_the_theme_is_chosen_with_the_rest_of_the_appearance` — `tests/test_web_polish.py:236-266`
- `test_web_polish.test_the_switchers_enter_mark_is_on_the_row_enter_would_open` — `tests/test_web_polish.py:269-275`
- `test_web_polish.right_click` — `tests/test_web_polish.py:278-283`
- `test_web_polish.test_a_right_click_on_a_session_or_a_project_opens_its_menu` — `tests/test_web_polish.py:286-299`
- `test_web_polish.test_rename_project_from_menu_and_keyboard_keeps_the_open_conversation` — `tests/test_web_polish.py:302-336`
- `test_web_polish.test_enter_activates_a_project_row_in_the_sidebar_and_all_projects` — `tests/test_web_polish.py:339-353`
- `test_web_polish.test_settings_reads_as_a_preferences_window_of_grouped_rows` — `tests/test_web_polish.py:356-392`
- `test_web_polish.test_the_side_panel_has_its_tabs_in_its_header_and_never_opens_on_an_empty_preview` — `tests/test_web_polish.py:395-408`
- `test_web_polish.test_the_project_menu_offers_every_project_and_ticks_the_one_in_use` — `tests/test_web_polish.py:411-436`
- `test_web_polish.test_the_model_picker_says_names_as_people_do_and_which_service_offers_each` — `tests/test_web_polish.py:439-463`
- `test_web_polish.test_while_the_model_works_its_line_stays_at_the_foot_and_what_it_says_comes_in_above_it` — `tests/test_web_polish.py:466-502`
- `test_web_polish.test_while_the_model_works_its_line_stays_at_the_foot_and_what_it_says_comes_in_above_it.show` — `tests/test_web_polish.py:467-468`
- `test_web_polish.test_while_the_model_works_its_line_stays_at_the_foot_and_what_it_says_comes_in_above_it.say` — `tests/test_web_polish.py:470-472`
- `test_web_polish.test_work_folds_on_its_own_side_of_a_message_sent_meanwhile_however_the_session_is_opened` — `tests/test_web_polish.py:505-555`
- `test_web_polish.test_work_folds_on_its_own_side_of_a_message_sent_meanwhile_however_the_session_is_opened.tool` — `tests/test_web_polish.py:508-510`
- `test_web_polish.test_work_folds_on_its_own_side_of_a_message_sent_meanwhile_however_the_session_is_opened.sent` — `tests/test_web_polish.py:512-513`
- `test_web_polish.test_work_folds_on_its_own_side_of_a_message_sent_meanwhile_however_the_session_is_opened.say` — `tests/test_web_polish.py:515-516`
- `test_web_polish.test_work_folds_on_its_own_side_of_a_message_sent_meanwhile_however_the_session_is_opened.show` — `tests/test_web_polish.py:525-528`
- `test_web_polish.test_the_button_that_deletes_can_be_read_on_either_theme` — `tests/test_web_polish.py:558-577`
- `test_web_polish.test_the_window_edges_are_not_drag_regions_under_an_open_dialog_or_menu` — `tests/test_web_polish.py:580-596`
- `test_web_polish.test_a_working_conversation_is_seen_in_a_folded_project_and_its_dot_never_covers_a_title` — `tests/test_web_polish.py:599-626`
- `test_web_polish.test_folded_conversations_show_working_then_unread_until_reviewed` — `tests/test_web_polish.py:629-652`
- `test_web_polish.test_a_runs_dots_line_up_with_the_text_and_its_thread_runs_through_their_centres_between_them` — `tests/test_web_polish.py:655-686`
- `test_web_polish.test_a_projects_buttons_sit_at_the_right_of_its_line_not_beside_its_name` — `tests/test_web_polish.py:689-701`
- `test_web_polish.test_a_draft_changes_the_pen_without_moving_the_session` — `tests/test_web_polish.py:704-731`
- `test_web_polish.test_finished_and_reviewed_sessions_keep_their_places_in_both_lists` — `tests/test_web_polish.py:734-759`
- `test_web_polish.test_finished_and_reviewed_sessions_keep_their_places_in_both_lists.check` — `tests/test_web_polish.py:746-751`
- `test_web_polish.test_models_rows_wear_brand_marks_and_keep_lesser_actions_out_of_sight` — `tests/test_web_polish.py:762-782`
- `test_web_polish.test_a_newcomer_adds_a_service_by_picking_it_and_pasting_its_key` — `tests/test_web_polish.py:785-808`
- `test_web_polish.test_a_local_server_and_a_custom_endpoint_are_really_connected` — `tests/test_web_polish.py:811-871`
- `test_web_polish.test_a_gateway_is_not_taken_for_the_service_its_endpoint_once_named` — `tests/test_web_polish.py:874-887`
- `test_web_polish.test_a_project_shows_a_closed_folder_when_folded_and_an_open_one_when_open` — `tests/test_web_polish.py:890-906`
- `test_web_polish.test_a_menu_opened_while_the_new_session_page_is_drawn_again_stays_open` — `tests/test_web_polish.py:909-917`
- `test_web_polish.test_small_things_of_dialogs_and_settings_read_as_the_rest_does` — `tests/test_web_polish.py:920-939`
- `test_web_polish.test_the_find_bar_has_one_close_and_its_buttons_are_drawn_like_the_rest` — `tests/test_web_polish.py:942-956`
- `test_web_polish.test_a_list_that_goes_on_past_its_edge_fades_there_instead_of_ending_on_half_a_row` — `tests/test_web_polish.py:959-987`
- `test_web_polish.test_a_list_that_goes_on_past_its_edge_fades_there_instead_of_ending_on_half_a_row.edges` — `tests/test_web_polish.py:960-962`
- `test_web_polish.test_a_list_that_goes_on_past_its_edge_fades_there_instead_of_ending_on_half_a_row.fade` — `tests/test_web_polish.py:964-966`
- `test_web_polish.test_a_narrow_settings_window_stacks_what_does_not_fit_side_by_side` — `tests/test_web_polish.py:990-1023`

## test_web_preview.py（`tests/test_web_preview.py`，384 行）

- `test_web_preview` — 模块（`tests/test_web_preview.py:1-384`）
- `test_web_preview.client` — `tests/test_web_preview.py:18-18`
- `test_web_preview.launches` — `tests/test_web_preview.py:19-19`
- `test_web_preview.chrome_page` — `tests/test_web_preview.py:20-20`
- `test_web_preview.sample_pdf` — `tests/test_web_preview.py:23-49`
- `test_web_preview.preview` — `tests/test_web_preview.py:53-54`
- `test_web_preview.load_preview` — `tests/test_web_preview.py:57-75`
- `test_web_preview.open_pdf` — `tests/test_web_preview.py:78-80`
- `test_web_preview.menu_item` — `tests/test_web_preview.py:83-85`
- `test_web_preview.test_preview_default_and_context_actions` — `tests/test_web_preview.py:88-109`
- `test_web_preview.test_tabs_keep_pdf_mounted_scroll_refresh_and_keyboard` — `tests/test_web_preview.py:112-140`
- `test_web_preview.test_unsupported_document_stays_inline_and_file_browser_has_context_menu` — `tests/test_web_preview.py:143-157`
- `test_web_preview.test_linked_reply_images_activate_the_link_instead_of_the_picture_viewer` — `tests/test_web_preview.py:160-179`
- `test_web_preview.test_reply_image_opens_popup_with_keyboard_without_changing_sidebar` — `tests/test_web_preview.py:183-203`
- `test_web_preview.test_document_layout_and_responsive_chrome` — `tests/test_web_preview.py:207-233`
- `test_web_preview.test_image_file_entry_points_share_popup` — `tests/test_web_preview.py:237-261`
- `test_web_preview.test_image_symlink_with_document_name_uses_server_type` — `tests/test_web_preview.py:264-275`
- `test_web_preview.test_desktop_picture_menu_distinguishes_files_from_attachments` — `tests/test_web_preview.py:278-319`
- `test_web_preview.test_desktop_picture_menu_distinguishes_files_from_attachments.right_click` — `tests/test_web_preview.py:287-291`
- `test_web_preview.test_copy_web_link_keeps_the_address_and_does_not_open_it` — `tests/test_web_preview.py:322-366`
- `test_web_preview.test_link_copy_stays_reachable_in_a_scrollable_table_header` — `tests/test_web_preview.py:369-384`

## test_web_progress.py（`tests/test_web_progress.py`，128 行）

- `test_web_progress` — 模块（`tests/test_web_progress.py:1-128`）
- `test_web_progress.page` — `tests/test_web_progress.py:10-10`
- `test_web_progress.SWITCH` — `tests/test_web_progress.py:11-11`
- `test_web_progress.QUESTION` — `tests/test_web_progress.py:12-12`
- `test_web_progress.settings` — `tests/test_web_progress.py:15-17`
- `test_web_progress.checked` — `tests/test_web_progress.py:20-21`
- `test_web_progress.no_question` — `tests/test_web_progress.py:24-25`
- `test_web_progress.test_on_by_default_and_switches_without_a_cost_question` — `tests/test_web_progress.py:28-39`
- `test_web_progress.test_global_change_reaches_the_open_conversation_without_rewriting_its_config` — `tests/test_web_progress.py:42-66`
- `test_web_progress.test_failed_save_leaves_the_switch_as_it_was` — `tests/test_web_progress.py:69-79`
- `test_web_progress.test_chinese_label_and_mobile_layout` — `tests/test_web_progress.py:82-93`
- `test_web_progress.older_service` — `tests/test_web_progress.py:96-100`
- `test_web_progress.test_old_service_explains_restart_instead_of_showing_an_unsupported_switch` — `tests/test_web_progress.py:103-109`
- `test_web_progress.test_desktop_restart_is_explicit_and_failure_stays_visible_above_settings` — `tests/test_web_progress.py:112-128`

## test_web_retry.py（`tests/test_web_retry.py`，249 行）

- `test_web_retry` — 模块（`tests/test_web_retry.py:1-249`）
- `test_web_retry.page` — `tests/test_web_retry.py:9-9`
- `test_web_retry.begin` — `tests/test_web_retry.py:12-14`
- `test_web_retry.show` — `tests/test_web_retry.py:17-18`
- `test_web_retry.test_manual_retry_revives_only_the_last_fold_and_tracks_new_output` — `tests/test_web_retry.py:21-50`
- `test_web_retry.test_manual_retry_survives_reload_and_can_fail_again_or_stop` — `tests/test_web_retry.py:53-73`
- `test_web_retry.test_manual_retry_button_shows_pending_request_and_recovers_on_rejection` — `tests/test_web_retry.py:76-83`
- `test_web_retry.test_retry_removes_all_failed_blocks_and_preserves_completed_tools` — `tests/test_web_retry.py:86-106`
- `test_web_retry.test_diagnostics_are_visible_escaped_and_countdown_does_not_duplicate` — `tests/test_web_retry.py:109-126`
- `test_web_retry.test_a_retry_that_fails_again_at_once_keeps_one_box_in_place` — `tests/test_web_retry.py:129-152`
- `test_web_retry.test_network_status_restores_from_hello_and_is_translated` — `tests/test_web_retry.py:155-167`
- `test_web_retry.test_transport_fallback_is_visible_and_clears_failed_output` — `tests/test_web_retry.py:170-179`
- `test_web_retry.test_final_errors_clear_retry_and_keep_provider_guidance` — `tests/test_web_retry.py:182-188`
- `test_web_retry.test_terminal_failure_discards_unaccepted_streamed_blocks` — `tests/test_web_retry.py:191-200`
- `test_web_retry.test_manual_retry_ends_on_first_response_event_before_text` — `tests/test_web_retry.py:203-217`
- `test_web_retry.test_controller_snapshot_keeps_retry_until_progress_or_turn_end` — `tests/test_web_retry.py:220-233`
- `test_web_retry.test_a_retry_is_tinted_and_marked_as_a_notice_is_and_has_no_bar_down_its_side` — `tests/test_web_retry.py:236-249`

## test_web_rewind_compatibility.py（`tests/test_web_rewind_compatibility.py`，102 行）

- `test_web_rewind_compatibility` — 模块（`tests/test_web_rewind_compatibility.py:1-102`）
- `test_web_rewind_compatibility.project` — `tests/test_web_rewind_compatibility.py:12-12`
- `test_web_rewind_compatibility.chrome_page` — `tests/test_web_rewind_compatibility.py:13-13`
- `test_web_rewind_compatibility.finish` — `tests/test_web_rewind_compatibility.py:16-21`
- `test_web_rewind_compatibility.old_service` — `tests/test_web_rewind_compatibility.py:24-29`
- `test_web_rewind_compatibility.open_rewind` — `tests/test_web_rewind_compatibility.py:32-40`
- `test_web_rewind_compatibility.test_old_service_previews_the_selected_checkpoint_and_rewinds_real_files` — `tests/test_web_rewind_compatibility.py:44-66`
- `test_web_rewind_compatibility.test_old_service_does_not_substitute_the_latest_checkpoint_for_an_unrecorded_earlier_one` — `tests/test_web_rewind_compatibility.py:69-88`
- `test_web_rewind_compatibility.test_old_service_no_changes_is_not_reported_as_a_preview_failure` — `tests/test_web_rewind_compatibility.py:91-102`

## test_web_saved_model_lists.py（`tests/test_web_saved_model_lists.py`，425 行）

- `test_web_saved_model_lists` — 模块（`tests/test_web_saved_model_lists.py:1-425`）
- `test_web_saved_model_lists.client` — `tests/test_web_saved_model_lists.py:16-16`
- `test_web_saved_model_lists.chrome_page` — `tests/test_web_saved_model_lists.py:17-17`
- `test_web_saved_model_lists.ROWS` — `tests/test_web_saved_model_lists.py:18-18`
- `test_web_saved_model_lists.no_page_exceptions` — `tests/test_web_saved_model_lists.py:22-24`
- `test_web_saved_model_lists.offline_discovery` — `tests/test_web_saved_model_lists.py:28-29`
- `test_web_saved_model_lists.save_list` — `tests/test_web_saved_model_lists.py:32-35`
- `test_web_saved_model_lists.open_models` — `tests/test_web_saved_model_lists.py:38-40`
- `test_web_saved_model_lists.open_connection` — `tests/test_web_saved_model_lists.py:43-46`
- `test_web_saved_model_lists.MODES` — `tests/test_web_saved_model_lists.py:49-49`
- `test_web_saved_model_lists.STATUS` — `tests/test_web_saved_model_lists.py:50-50`
- `test_web_saved_model_lists.choose_mode` — `tests/test_web_saved_model_lists.py:53-55`
- `test_web_saved_model_lists.rows` — `tests/test_web_saved_model_lists.py:58-60`
- `test_web_saved_model_lists.switch_of` — `tests/test_web_saved_model_lists.py:63-65`
- `test_web_saved_model_lists.search` — `tests/test_web_saved_model_lists.py:68-70`
- `test_web_saved_model_lists.press_enter` — `tests/test_web_saved_model_lists.py:73-75`
- `test_web_saved_model_lists.wait_saved` — `tests/test_web_saved_model_lists.py:78-83`
- `test_web_saved_model_lists.test_choosing_starts_from_the_model_in_use_and_each_change_applies_at_once` — `tests/test_web_saved_model_lists.py:86-120`
- `test_web_saved_model_lists.test_the_chosen_list_follows_the_display_order` — `tests/test_web_saved_model_lists.py:123-143`
- `test_web_saved_model_lists.test_a_switch_answers_the_click_before_the_save_and_goes_back_when_the_save_fails` — `tests/test_web_saved_model_lists.py:146-168`
- `test_web_saved_model_lists.test_the_card_names_its_two_states_and_uses_the_apps_own_switches` — `tests/test_web_saved_model_lists.py:171-195`
- `test_web_saved_model_lists.test_a_big_discovery_is_listed_off_until_chosen` — `tests/test_web_saved_model_lists.py:198-217`
- `test_web_saved_model_lists.test_turning_a_model_on_keeps_focus_and_scroll` — `tests/test_web_saved_model_lists.py:220-256`
- `test_web_saved_model_lists.test_opening_the_models_card_adds_no_connection_models_request` — `tests/test_web_saved_model_lists.py:259-273`
- `test_web_saved_model_lists.test_the_conversation_picker_offers_the_saved_list_and_the_edit` — `tests/test_web_saved_model_lists.py:276-303`
- `test_web_saved_model_lists.test_the_conversation_picker_offers_the_saved_list_and_the_edit.unavailable` — `tests/test_web_saved_model_lists.py:277-278`
- `test_web_saved_model_lists.test_the_new_session_page_offers_the_saved_list` — `tests/test_web_saved_model_lists.py:306-317`
- `test_web_saved_model_lists.test_a_pending_pick_survives_a_list_edit` — `tests/test_web_saved_model_lists.py:320-342`
- `test_web_saved_model_lists.test_all_from_the_service_goes_back_to_discovery_and_remembers_the_choice` — `tests/test_web_saved_model_lists.py:345-369`
- `test_web_saved_model_lists.test_reopening_during_a_list_save_cannot_reuse_the_previous_reply` — `tests/test_web_saved_model_lists.py:373-408`
- `test_web_saved_model_lists.test_the_models_card_speaks_chinese` — `tests/test_web_saved_model_lists.py:411-425`

## test_web_sent_files.py（`tests/test_web_sent_files.py`，210 行）

- `test_web_sent_files` — 模块（`tests/test_web_sent_files.py:1-210`）
- `test_web_sent_files.page` — `tests/test_web_sent_files.py:12-12`
- `test_web_sent_files.attachments` — `tests/test_web_sent_files.py:13-13`
- `test_web_sent_files.sent` — `tests/test_web_sent_files.py:17-21`
- `test_web_sent_files.assert_message` — `tests/test_web_sent_files.py:24-31`
- `test_web_sent_files.test_sent_file_and_text_are_separate_live_after_reload_and_reopening` — `tests/test_web_sent_files.py:34-86`
- `test_web_sent_files.test_sent_file_and_text_are_separate_live_after_reload_and_reopening.fail_after_tool` — `tests/test_web_sent_files.py:39-42`
- `test_web_sent_files.test_images_wrap_above_files_and_text_live_and_after_reload` — `tests/test_web_sent_files.py:89-107`
- `test_web_sent_files.test_image_only_message_has_no_placeholder_bubble` — `tests/test_web_sent_files.py:110-115`
- `test_web_sent_files.test_file_only_message_has_a_pill_without_an_empty_bubble` — `tests/test_web_sent_files.py:118-125`
- `test_web_sent_files.test_old_messages_multiple_references_and_images_render_without_metadata` — `tests/test_web_sent_files.py:128-147`
- `test_web_sent_files.test_parser_preserves_prose_commands_code_and_whitespace` — `tests/test_web_sent_files.py:150-188`
- `test_web_sent_files.test_a_message_offers_copy_and_undo_but_no_edit` — `tests/test_web_sent_files.py:191-197`
- `test_web_sent_files.test_restoring_a_message_keeps_paths_out_of_current_draft` — `tests/test_web_sent_files.py:200-210`

## test_web_server_extras.py（`tests/test_web_server_extras.py`，343 行）

- `test_web_server_extras` — 模块（`tests/test_web_server_extras.py:1-343`）
- `test_web_server_extras.PNG` — `tests/test_web_server_extras.py:17-17`
- `test_web_server_extras._client` — `tests/test_web_server_extras.py:21-25`
- `test_web_server_extras.test_a_turn_another_process_runs_is_followed_and_a_message_sent_meanwhile_is_refused` — `tests/test_web_server_extras.py:28-61`
- `test_web_server_extras.test_a_turn_another_process_runs_is_followed_and_a_message_sent_meanwhile_is_refused.slow` — `tests/test_web_server_extras.py:29-31`
- `test_web_server_extras.Stalls` — `tests/test_web_server_extras.py:64-64`
- `test_web_server_extras.Stalls.__init__` — `tests/test_web_server_extras.py:67-93`
- `test_web_server_extras.Stalls.close` — `tests/test_web_server_extras.py:95-98`
- `test_web_server_extras.test_a_reply_stopped_midway_is_kept_for_the_model_and_the_history` — `tests/test_web_server_extras.py:101-125`
- `test_web_server_extras.test_images_of_a_message_come_back_with_a_rewind_and_are_sent_again` — `tests/test_web_server_extras.py:128-149`
- `test_web_server_extras.test_slash_commands_that_are_messages_are_listed_and_sent_as_their_text` — `tests/test_web_server_extras.py:152-176`
- `test_web_server_extras._listed` — `tests/test_web_server_extras.py:179-181`
- `test_web_server_extras.test_sidebar_skips_unrelated_histories_and_reuses_unchanged_summaries` — `tests/test_web_server_extras.py:184-229`
- `test_web_server_extras.test_sidebar_skips_unrelated_histories_and_reuses_unchanged_summaries.track` — `tests/test_web_server_extras.py:196-199`
- `test_web_server_extras.test_sidebar_assembles_only_visible_rows` — `tests/test_web_server_extras.py:232-248`
- `test_web_server_extras.test_sidebar_assembles_only_visible_rows.render` — `tests/test_web_server_extras.py:240-242`
- `test_web_server_extras.test_sessions_are_pinned_and_archived_and_the_sidebar_lists_every_project` — `tests/test_web_server_extras.py:251-303`
- `test_web_server_extras.test_a_service_that_needs_no_key_is_not_said_to_be_signed_out_and_models_are_listed_before_a_session` — `tests/test_web_server_extras.py:306-324`
- `test_web_server_extras.test_overview_keeps_activity_for_long_turns_beyond_the_first_page` — `tests/test_web_server_extras.py:327-343`

## test_web_service_tier.py（`tests/test_web_service_tier.py`，157 行）

- `test_web_service_tier` — 模块（`tests/test_web_service_tier.py:1-157`）
- `test_web_service_tier.client` — `tests/test_web_service_tier.py:14-14`
- `test_web_service_tier.chrome_page` — `tests/test_web_service_tier.py:15-15`
- `test_web_service_tier.TIER` — `tests/test_web_service_tier.py:16-16`
- `test_web_service_tier.offline_models` — `tests/test_web_service_tier.py:20-21`
- `test_web_service_tier.selected` — `tests/test_web_service_tier.py:24-25`
- `test_web_service_tier.test_tier_setting_round_trip_clear_and_existing_session_unchanged` — `tests/test_web_service_tier.py:28-53`
- `test_web_service_tier.test_model_override_inherits_and_protocol_switch_hides_and_clears_tiers` — `tests/test_web_service_tier.py:56-83`
- `test_web_service_tier.test_unknown_saved_tier_and_failed_save_preserve_draft` — `tests/test_web_service_tier.py:86-102`
- `test_web_service_tier.test_chatgpt_hint_and_mobile_layout` — `tests/test_web_service_tier.py:105-118`
- `test_web_service_tier.test_tier_control_is_translated_and_can_save_in_chinese` — `tests/test_web_service_tier.py:121-134`
- `test_web_service_tier.test_model_limit_suggestions_do_not_infer_or_scope_the_connection_tier` — `tests/test_web_service_tier.py:137-157`

## test_web_sessions.py（`tests/test_web_sessions.py`，27 行）

- `test_web_sessions` — 模块（`tests/test_web_sessions.py:1-27`）
- `test_web_sessions.test_browser_session_switching` — `tests/test_web_sessions.py:17-27`

## test_web_signin_notice.py（`tests/test_web_signin_notice.py`，49 行）

- `test_web_signin_notice` — 模块（`tests/test_web_signin_notice.py:1-49`）
- `test_web_signin_notice.client` — `tests/test_web_signin_notice.py:11-11`
- `test_web_signin_notice.chrome_page` — `tests/test_web_signin_notice.py:12-12`
- `test_web_signin_notice.test_signin_notice_scrolls_into_view` — `tests/test_web_signin_notice.py:16-49`
- `test_web_signin_notice.test_signin_notice_scrolls_into_view.login` — `tests/test_web_signin_notice.py:17-20`

## test_web_slow_service.py（`tests/test_web_slow_service.py`，564 行）

- `test_web_slow_service` — 模块（`tests/test_web_slow_service.py:1-564`）
- `test_web_slow_service.page` — `tests/test_web_slow_service.py:11-11`
- `test_web_slow_service.CONNECTED` — `tests/test_web_slow_service.py:15-15`
- `test_web_slow_service.HOLD` — `tests/test_web_slow_service.py:17-17`
- `test_web_slow_service.PROJECT` — `tests/test_web_slow_service.py:21-21`
- `test_web_slow_service.other` — `tests/test_web_slow_service.py:25-28`
- `test_web_slow_service.where` — `tests/test_web_slow_service.py:31-32`
- `test_web_slow_service.test_a_chosen_project_is_named_before_the_service_answers` — `tests/test_web_slow_service.py:35-47`
- `test_web_slow_service.test_a_refresh_meanwhile_does_not_lose_the_chosen_project` — `tests/test_web_slow_service.py:50-61`
- `test_web_slow_service.test_a_refresh_waiting_for_one_project_follows_the_next_choice_too` — `tests/test_web_slow_service.py:64-84`
- `test_web_slow_service.test_first_attachment_survives_reload_until_the_message_is_accepted` — `tests/test_web_slow_service.py:88-116`
- `test_web_slow_service.test_first_send_cleanup_keeps_another_tabs_newer_draft` — `tests/test_web_slow_service.py:120-152`
- `test_web_slow_service.test_a_word_being_composed_is_not_entered_twice_when_the_project_answers` — `tests/test_web_slow_service.py:155-169`
- `test_web_slow_service.test_starting_with_a_shell_command_keeps_text_typed_while_waiting` — `tests/test_web_slow_service.py:173-185`
- `test_web_slow_service.test_a_first_message_shows_it_is_on_its_way_and_says_when_it_was_not_sent` — `tests/test_web_slow_service.py:188-210`
- `test_web_slow_service.test_first_message_is_visible_through_opening_and_echoed_only_once` — `tests/test_web_slow_service.py:214-251`
- `test_web_slow_service.test_failed_first_message_restores_the_welcome_message_and_attachments` — `tests/test_web_slow_service.py:255-274`
- `test_web_slow_service.test_a_second_enter_does_not_start_another_session_for_a_shell_command` — `tests/test_web_slow_service.py:278-293`
- `test_web_slow_service.test_failed_shell_session_creation_releases_the_send_guard` — `tests/test_web_slow_service.py:296-302`
- `test_web_slow_service.test_a_message_does_not_go_to_the_project_before_when_the_chosen_one_does_not_open` — `tests/test_web_slow_service.py:305-324`
- `test_web_slow_service.test_current_conversation_tracks_the_stream_even_when_the_overview_is_stale` — `tests/test_web_slow_service.py:327-351`
- `test_web_slow_service.test_sidebar_times_sessions_from_the_request_even_after_completion` — `tests/test_web_slow_service.py:354-378`
- `test_web_slow_service.test_sidebar_batches_seen_updates_instead_of_saving_the_whole_list_per_row` — `tests/test_web_slow_service.py:381-393`
- `test_web_slow_service.test_event_burst_leaves_room_for_saving_and_refreshes_again_afterwards` — `tests/test_web_slow_service.py:396-406`
- `test_web_slow_service.test_leaving_an_opening_session_releases_its_connection_for_a_draft` — `tests/test_web_slow_service.py:409-428`
- `test_web_slow_service.test_switch_keeps_the_visible_chat_live_and_cancels_superseded_reads` — `tests/test_web_slow_service.py:431-453`
- `test_web_slow_service.test_live_replies_do_not_wait_for_a_project_overview` — `tests/test_web_slow_service.py:456-466`
- `test_web_slow_service.test_new_conversation_uses_the_open_session_project_while_the_sidebar_loads` — `tests/test_web_slow_service.py:470-491`
- `test_web_slow_service.test_a_late_project_cannot_take_over_a_newer_draft` — `tests/test_web_slow_service.py:495-513`
- `test_web_slow_service.test_a_slow_command_list_cannot_replace_the_next_sessions_commands` — `tests/test_web_slow_service.py:516-527`
- `test_web_slow_service.test_history_timeout_keeps_the_previous_session_and_allows_retry` — `tests/test_web_slow_service.py:530-541`
- `test_web_slow_service.test_activity_follows_a_turn_that_leaves_the_first_page` — `tests/test_web_slow_service.py:544-564`

## test_web_snapshot_repositories.py（`tests/test_web_snapshot_repositories.py`，86 行）

- `test_web_snapshot_repositories` — 模块（`tests/test_web_snapshot_repositories.py:1-86`）
- `test_web_snapshot_repositories.project` — `tests/test_web_snapshot_repositories.py:13-13`
- `test_web_snapshot_repositories.chrome_page` — `tests/test_web_snapshot_repositories.py:14-14`
- `test_web_snapshot_repositories.worktree_bytes` — `tests/test_web_snapshot_repositories.py:17-20`
- `test_web_snapshot_repositories.open_changes` — `tests/test_web_snapshot_repositories.py:23-25`
- `test_web_snapshot_repositories.set_language` — `tests/test_web_snapshot_repositories.py:28-29`
- `test_web_snapshot_repositories.test_undo_explains_the_block_and_individual_files_can_still_be_restored` — `tests/test_web_snapshot_repositories.py:33-60`
- `test_web_snapshot_repositories.test_rewind_preview_explains_why_only_the_conversation_can_go_back` — `tests/test_web_snapshot_repositories.py:64-86`

## test_web_snapshot_wait.py（`tests/test_web_snapshot_wait.py`，56 行）

- `test_web_snapshot_wait` — 模块（`tests/test_web_snapshot_wait.py:1-56`）
- `test_web_snapshot_wait.chrome_page` — `tests/test_web_snapshot_wait.py:9-9`
- `test_web_snapshot_wait.test_show_skipped_snapshot_for_a_completed_command` — `tests/test_web_snapshot_wait.py:12-38`
- `test_web_snapshot_wait.test_show_skipped_snapshot_for_a_completed_command.blocked` — `tests/test_web_snapshot_wait.py:16-18`
- `test_web_snapshot_wait.test_open_project_warms_before_creating_a_session` — `tests/test_web_snapshot_wait.py:41-56`

## test_web_storage.py（`tests/test_web_storage.py`，25 行）

- `test_web_storage` — 模块（`tests/test_web_storage.py:1-25`）
- `test_web_storage.test_storage_recovery` — `tests/test_web_storage.py:15-25`

## test_web_streamed_images.py（`tests/test_web_streamed_images.py`，163 行）

- `test_web_streamed_images` — 模块（`tests/test_web_streamed_images.py:1-163`）
- `test_web_streamed_images.page` — `tests/test_web_streamed_images.py:17-17`
- `test_web_streamed_images.IMAGE` — `tests/test_web_streamed_images.py:18-18`
- `test_web_streamed_images.reply_images` — `tests/test_web_streamed_images.py:22-39`
- `test_web_streamed_images.reply_images.read_image` — `tests/test_web_streamed_images.py:30-32`
- `test_web_streamed_images.stream` — `tests/test_web_streamed_images.py:42-44`
- `test_web_streamed_images.test_reply_image_loads_before_stream_ends_and_keeps_its_node` — `tests/test_web_streamed_images.py:48-75`
- `test_web_streamed_images.test_image_already_shown_at_block_end_does_not_revert_when_text_resumes` — `tests/test_web_streamed_images.py:78-85`
- `test_web_streamed_images.test_multiple_and_repeated_images_keep_their_own_nodes` — `tests/test_web_streamed_images.py:88-101`
- `test_web_streamed_images.test_pending_image_request_survives_more_streamed_text` — `tests/test_web_streamed_images.py:104-123`
- `test_web_streamed_images.test_pending_image_request_survives_more_streamed_text.delayed` — `tests/test_web_streamed_images.py:108-111`
- `test_web_streamed_images.test_failed_image_fallback_stays_stable_during_streaming` — `tests/test_web_streamed_images.py:126-136`
- `test_web_streamed_images.test_streamed_image_survives_source_deletion_and_path_reuse` — `tests/test_web_streamed_images.py:139-163`

## test_web_suggestions.py（`tests/test_web_suggestions.py`，454 行）

- `test_web_suggestions` — 模块（`tests/test_web_suggestions.py:1-454`）
- `test_web_suggestions.page` — `tests/test_web_suggestions.py:12-12`
- `test_web_suggestions.GHOST` — `tests/test_web_suggestions.py:13-13`
- `test_web_suggestions.SWITCH` — `tests/test_web_suggestions.py:14-14`
- `test_web_suggestions.setup` — `tests/test_web_suggestions.py:17-28`
- `test_web_suggestions.pause` — `tests/test_web_suggestions.py:31-32`
- `test_web_suggestions.test_no_request_by_default_while_busy_or_with_a_draft_and_settings_require_cost_consent` — `tests/test_web_suggestions.py:35-61`
- `test_web_suggestions.test_gray_suggestion_is_not_a_draft_and_only_tab_or_right_accept_without_sending` — `tests/test_web_suggestions.py:64-87`
- `test_web_suggestions.test_clearing_typed_text_restores_the_same_suggestion_without_another_request` — `tests/test_web_suggestions.py:90-100`
- `test_web_suggestions.test_sending_typed_text_does_not_restore_the_old_suggestion_while_waiting` — `tests/test_web_suggestions.py:103-114`
- `test_web_suggestions.test_ime_temporarily_hides_suggestions_and_escape_dismisses_them` — `tests/test_web_suggestions.py:117-141`
- `test_web_suggestions.test_late_responses_cannot_replace_typing_or_cross_turns_or_sessions` — `tests/test_web_suggestions.py:144-165`
- `test_web_suggestions.test_attachments_cancel_and_stale_sse_results_are_ignored_and_render_as_text` — `tests/test_web_suggestions.py:168-183`
- `test_web_suggestions.test_global_consent_and_mobile_layout_for_next_question` — `tests/test_web_suggestions.py:186-209`
- `test_web_suggestions.test_description_drives_live_status_without_reasoning_and_stops_cleanly` — `tests/test_web_suggestions.py:213-255`
- `test_web_suggestions.test_model_generated_status_and_suggestion_are_not_translated_as_interface_labels` — `tests/test_web_suggestions.py:258-269`
- `test_web_suggestions.test_accepted_suggestion_returns_when_draft_is_cleared_without_another_request` — `tests/test_web_suggestions.py:273-293`
- `test_web_suggestions.test_accepted_suggestion_does_not_return_after_a_turn_or_session_change_or_attachment` — `tests/test_web_suggestions.py:296-315`
- `test_web_suggestions.test_reloading_history_uses_only_a_still_running_tool_description` — `tests/test_web_suggestions.py:318-331`
- `test_web_suggestions.test_switching_away_preserves_ready_suggestion_but_still_cancels_pending_requests` — `tests/test_web_suggestions.py:334-352`
- `test_web_suggestions.test_real_session_navigation_and_reload_reuse_the_same_model_result` — `tests/test_web_suggestions.py:355-397`
- `test_web_suggestions.test_clicking_suggestion_area_only_focuses_editor_on_desktop_and_mobile` — `tests/test_web_suggestions.py:401-424`
- `test_web_suggestions.test_a_suggestion_leaves_the_placeholder_in_the_language_of_the_page` — `tests/test_web_suggestions.py:427-436`
- `test_web_suggestions.test_live_phases_follow_language_and_keep_one_clock` — `tests/test_web_suggestions.py:439-454`

## test_web_syntax.py（`tests/test_web_syntax.py`，99 行）

- `test_web_syntax` — 模块（`tests/test_web_syntax.py:1-99`）
- `test_web_syntax.highlight` — `tests/test_web_syntax.py:13-14`
- `test_web_syntax.token` — `tests/test_web_syntax.py:17-18`
- `test_web_syntax.test_languages_have_their_own_tokens_and_preserve_every_character` — `tests/test_web_syntax.py:60-63`
- `test_web_syntax.test_keywords_and_comment_syntax_do_not_leak_between_languages` — `tests/test_web_syntax.py:66-77`
- `test_web_syntax.test_unknown_or_plain_languages_are_not_guessed` — `tests/test_web_syntax.py:81-83`
- `test_web_syntax.test_large_blocks_are_plain_and_unfinished_strings_are_safe` — `tests/test_web_syntax.py:86-92`
- `test_web_syntax.test_file_previews_and_diffs_use_the_same_language_selection` — `tests/test_web_syntax.py:95-99`

## test_web_timeline.py（`tests/test_web_timeline.py`，491 行）

- `test_web_timeline` — 模块（`tests/test_web_timeline.py:1-491`）
- `test_web_timeline.page` — `tests/test_web_timeline.py:15-28`
- `test_web_timeline.history` — `tests/test_web_timeline.py:31-40`
- `test_web_timeline.draw` — `tests/test_web_timeline.py:43-50`
- `test_web_timeline.hover` — `tests/test_web_timeline.py:53-56`
- `test_web_timeline.test_turn_previews_jump_follow_scroll_and_clear` — `tests/test_web_timeline.py:59-86`
- `test_web_timeline.draw_long_reply` — `tests/test_web_timeline.py:89-94`
- `test_web_timeline.test_last_turn_jump_finishes_when_an_image_loads_mid_scroll` — `tests/test_web_timeline.py:98-114`
- `test_web_timeline.test_wheel_interrupts_a_timeline_jump` — `tests/test_web_timeline.py:117-130`
- `test_web_timeline.test_language_change_updates_open_timeline_and_keeps_the_original_excerpt` — `tests/test_web_timeline.py:133-142`
- `test_web_timeline.test_long_chat_groups_preview_list_keyboard_and_mobile` — `tests/test_web_timeline.py:145-192`
- `test_web_timeline.work_history` — `tests/test_web_timeline.py:195-202`
- `test_web_timeline.test_work_and_output_have_independent_bounded_scroll_areas` — `tests/test_web_timeline.py:205-237`
- `test_web_timeline.test_finishing_a_reply_keeps_the_reading_position_or_follows_the_bottom` — `tests/test_web_timeline.py:242-260`
- `test_web_timeline.test_live_output_does_not_drag_reader_back_to_bottom` — `tests/test_web_timeline.py:263-274`
- `test_web_timeline.test_find_uses_original_offsets_when_lowercasing_would_expand_a_letter` — `tests/test_web_timeline.py:277-283`
- `test_web_timeline.test_find_spans_inline_formatting_but_not_separate_lines_or_paragraphs` — `tests/test_web_timeline.py:286-304`
- `test_web_timeline.test_find_spans_inline_formatting_but_not_separate_lines_or_paragraphs.matches` — `tests/test_web_timeline.py:293-295`
- `test_web_timeline.test_find_defaults_to_messages_and_can_include_work_without_retyping` — `tests/test_web_timeline.py:307-331`
- `test_web_timeline.test_find_reveals_matches_inside_both_scroll_areas` — `tests/test_web_timeline.py:334-348`
- `test_web_timeline.test_find_searches_the_conversation_that_replaced_the_one_on_screen` — `tests/test_web_timeline.py:351-366`
- `test_web_timeline.test_find_searches_the_conversation_that_replaced_the_one_on_screen.said` — `tests/test_web_timeline.py:352-353`
- `test_web_timeline.test_find_searches_the_conversation_that_replaced_the_one_on_screen.count` — `tests/test_web_timeline.py:355-356`
- `test_web_timeline.test_history_replay_scrolls_only_once` — `tests/test_web_timeline.py:369-378`
- `test_web_timeline.test_history_replay_scrolls_only_once.layouts` — `tests/test_web_timeline.py:372-373`
- `test_web_timeline.long_session` — `tests/test_web_timeline.py:381-391`
- `test_web_timeline.test_older_turns_prepend_without_moving_the_reader_or_disturbing_a_live_reply` — `tests/test_web_timeline.py:394-414`
- `test_web_timeline.test_find_fetches_old_work_and_stale_pages_cannot_overwrite_a_session` — `tests/test_web_timeline.py:417-433`
- `test_web_timeline.test_up_recalls_unloaded_session_inputs_before_other_sessions_without_rendering_work` — `tests/test_web_timeline.py:436-454`
- `test_web_timeline.test_rapid_recall_shares_a_page_request_and_never_replaces_new_typing` — `tests/test_web_timeline.py:457-475`
- `test_web_timeline.test_old_search_finishing_after_navigation_keeps_the_new_match_count` — `tests/test_web_timeline.py:478-491`

## test_web_toasts.py（`tests/test_web_toasts.py`，105 行）

- `test_web_toasts` — 模块（`tests/test_web_toasts.py:1-105`）
- `test_web_toasts.page` — `tests/test_web_toasts.py:7-7`
- `test_web_toasts.above_modal` — `tests/test_web_toasts.py:10-13`
- `test_web_toasts.test_notification_stays_above_settings_and_nested_questions_and_survives_removal` — `tests/test_web_toasts.py:16-35`
- `test_web_toasts.test_existing_toast_is_raised_when_a_modal_opens_and_does_not_take_focus` — `tests/test_web_toasts.py:38-45`
- `test_web_toasts.test_default_notice_has_three_seconds_to_read_and_follows_theme` — `tests/test_web_toasts.py:48-65`
- `test_web_toasts.test_hover_and_keyboard_focus_pause_notifications` — `tests/test_web_toasts.py:68-82`
- `test_web_toasts.test_long_notification_fits_mobile_and_is_visible_above_settings` — `tests/test_web_toasts.py:85-93`
- `test_web_toasts.test_a_finished_session_notice_leads_with_a_check_and_offers_to_open_it` — `tests/test_web_toasts.py:96-105`

## test_web_tool_titles.py（`tests/test_web_tool_titles.py`，346 行）

- `test_web_tool_titles` — 模块（`tests/test_web_tool_titles.py:1-346`）
- `test_web_tool_titles.page` — `tests/test_web_tool_titles.py:9-9`
- `test_web_tool_titles.STEP` — `tests/test_web_tool_titles.py:10-10`
- `test_web_tool_titles.start` — `tests/test_web_tool_titles.py:13-18`
- `test_web_tool_titles.test_description_is_the_step_title_and_click_or_keyboard_reveals_exact_source_and_output` — `tests/test_web_tool_titles.py:21-42`
- `test_web_tool_titles.test_completed_history_uses_description_and_legacy_steps_keep_command_titles` — `tests/test_web_tool_titles.py:45-63`
- `test_web_tool_titles.test_failed_described_command_opens_source_and_error_without_losing_title` — `tests/test_web_tool_titles.py:66-73`
- `test_web_tool_titles.test_description_and_raw_source_are_plain_text_and_full_source_is_not_truncated` — `tests/test_web_tool_titles.py:76-84`
- `test_web_tool_titles.test_multiple_command_groups_have_no_count_headers_live_or_in_history` — `tests/test_web_tool_titles.py:87-112`
- `test_web_tool_titles.ASKED` — `tests/test_web_tool_titles.py:115-115`
- `test_web_tool_titles.QUESTIONS` — `tests/test_web_tool_titles.py:116-116`
- `test_web_tool_titles.ask` — `tests/test_web_tool_titles.py:120-126`
- `test_web_tool_titles.asked` — `tests/test_web_tool_titles.py:129-134`
- `test_web_tool_titles.REPLY` — `tests/test_web_tool_titles.py:137-137`
- `test_web_tool_titles.ANSWERS` — `tests/test_web_tool_titles.py:138-138`
- `test_web_tool_titles.reply` — `tests/test_web_tool_titles.py:142-149`
- `test_web_tool_titles.test_a_question_waits_as_a_sentence_and_its_answer_is_the_persons_reply` — `tests/test_web_tool_titles.py:152-178`
- `test_web_tool_titles.test_the_work_folds_on_each_side_of_an_answer_and_waiting_for_it_is_not_work` — `tests/test_web_tool_titles.py:181-199`
- `test_web_tool_titles.test_a_question_left_for_later_skipped_or_from_an_older_service_reads_plainly` — `tests/test_web_tool_titles.py:202-273`
- `test_web_tool_titles.test_wait_by_id_and_its_skip_list_the_original_questions` — `tests/test_web_tool_titles.py:276-283`
- `test_web_tool_titles.test_waiting_for_an_answer_is_said_in_the_language_of_the_interface` — `tests/test_web_tool_titles.py:286-295`
- `test_web_tool_titles.test_the_answers_are_one_bubble_that_shows_two_lines_of_a_long_question` — `tests/test_web_tool_titles.py:298-320`
- `test_web_tool_titles.test_a_long_sentence_from_the_model_gives_way_to_the_clock_beside_it` — `tests/test_web_tool_titles.py:323-345`

## test_web_ui.py（`tests/test_web_ui.py`，644 行）

- `test_web_ui` — 模块（`tests/test_web_ui.py:1-644`）
- `test_web_ui.client` — `tests/test_web_ui.py:18-18`
- `test_web_ui.page` — `tests/test_web_ui.py:19-19`
- `test_web_ui.chrome_page` — `tests/test_web_ui.py:20-20`
- `test_web_ui.test_local_link_type_icons_are_escaped_local_svg` — `tests/test_web_ui.py:29-36`
- `test_web_ui.test_preview_is_readonly_capped_authenticated_and_root_restricted` — `tests/test_web_ui.py:39-64`
- `test_web_ui._drag_text` — `tests/test_web_ui.py:67-72`
- `test_web_ui._row_edges` — `tests/test_web_ui.py:75-83`
- `test_web_ui.test_table_selection_from_either_margin_tracks_the_row` — `tests/test_web_ui.py:86-99`
- `test_web_ui.test_table_selection_in_file_preview` — `tests/test_web_ui.py:106-118`
- `test_web_ui.test_table_selection_in_context_drawer` — `tests/test_web_ui.py:121-130`
- `test_web_ui.test_table_selection_tolerates_drag_past_first_letter_but_allows_crossing_columns` — `tests/test_web_ui.py:133-158`
- `test_web_ui.test_table_selection_tolerates_drag_past_first_letter_but_allows_crossing_columns.pointer` — `tests/test_web_ui.py:149-151`
- `test_web_ui.test_markdown_task_checks_and_wrapped_text` — `tests/test_web_ui.py:161-172`
- `test_web_ui.test_markdown_fence_preview_source_and_copy_while_streaming` — `tests/test_web_ui.py:175-203`
- `test_web_ui.test_markdown_preview_keeps_nested_code_independent` — `tests/test_web_ui.py:206-216`
- `test_web_ui.test_code_toolbar_preserves_wrap_focus_scroll_selection_and_original_copy` — `tests/test_web_ui.py:219-250`
- `test_web_ui.test_work_summary_distinguishes_failed_from_stopped` — `tests/test_web_ui.py:253-278`
- `test_web_ui.test_preview_tabs_markdown_source_html_and_stale_requests` — `tests/test_web_ui.py:281-309`
- `test_web_ui.test_attachment_reads_stay_with_drafts_and_block_send` — `tests/test_web_ui.py:312-333`
- `test_web_ui.test_slow_attachment_survives_switch_away_and_back_before_completion` — `tests/test_web_ui.py:336-342`
- `test_web_ui.test_palette_keyboard_groups_search_race_and_no_model_command` — `tests/test_web_ui.py:345-368`
- `test_web_ui.test_closing_either_search_aborts_the_pending_fetch` — `tests/test_web_ui.py:371-384`
- `test_web_ui.test_model_favorites_keep_effort_and_custom_names` — `tests/test_web_ui.py:387-408`
- `test_web_ui.diff_fixture` — `tests/test_web_ui.py:411-418`
- `test_web_ui.test_quick_command_refreshes_changes_once` — `tests/test_web_ui.py:422-440`
- `test_web_ui.test_late_overview_refresh_does_not_replace_a_turn_diff` — `tests/test_web_ui.py:443-453`
- `test_web_ui.test_diff_split_wrap_folds_current_file_and_live_refresh_position` — `tests/test_web_ui.py:456-475`
- `test_web_ui.test_reading_position_resize_latest_and_mobile_layout` — `tests/test_web_ui.py:478-498`
- `test_web_ui.test_interface_visual_fixtures` — `tests/test_web_ui.py:501-540`
- `test_web_ui.test_pointer_panel_resize_persists_and_keyboard_reset` — `tests/test_web_ui.py:543-558`
- `test_web_ui.test_file_link_style_does_not_style_type_icons_as_code_or_reserve_menu_space` — `tests/test_web_ui.py:561-571`
- `test_web_ui.test_restored_images_wait_and_belong_to_original_draft` — `tests/test_web_ui.py:574-586`
- `test_web_ui.test_switcher_does_not_offer_no_project_as_a_project` — `tests/test_web_ui.py:589-603`
- `test_web_ui.test_new_conversation_closes_the_mobile_sidebar_and_preserves_project_draft` — `tests/test_web_ui.py:606-617`
- `test_web_ui.test_streamed_text_blocks_share_markdown_fences` — `tests/test_web_ui.py:621-636`
- `test_web_ui.test_welcome_tagline_is_valid_svg` — `tests/test_web_ui.py:639-644`

## test_web_usage.py（`tests/test_web_usage.py`，123 行）

- `test_web_usage` — 模块（`tests/test_web_usage.py:1-123`）
- `test_web_usage.chrome_page` — `tests/test_web_usage.py:9-9`
- `test_web_usage.client` — `tests/test_web_usage.py:10-10`
- `test_web_usage.FAKE_USAGE` — `tests/test_web_usage.py:13-13`
- `test_web_usage.test_usage_page_leads_with_the_total_and_shows_each_models_share` — `tests/test_web_usage.py:31-83`
- `test_web_usage.test_usage_page_opens_on_the_service_in_use_and_keeps_a_plan_apart_from_money_spent` — `tests/test_web_usage.py:86-123`

## test_web_user_input.py（`tests/test_web_user_input.py`，424 行）

- `test_web_user_input` — 模块（`tests/test_web_user_input.py:1-424`）
- `test_web_user_input.chrome_page` — `tests/test_web_user_input.py:8-8`
- `test_web_user_input.Finish` — `tests/test_web_user_input.py:11-11`
- `test_web_user_input.Finish.__init__` — `tests/test_web_user_input.py:13-15`
- `test_web_user_input.Finish.__call__` — `tests/test_web_user_input.py:17-19`
- `test_web_user_input.Finish.after_edit` — `tests/test_web_user_input.py:21-23`
- `test_web_user_input.test_question_survives_reload_and_answer_does_not_send_the_draft` — `tests/test_web_user_input.py:26-91`
- `test_web_user_input.test_inline_questions_keep_choices_in_one_column_on_wide_screens` — `tests/test_web_user_input.py:94-124`
- `test_web_user_input.test_sync_question_mirrors_another_tab_and_skips` — `tests/test_web_user_input.py:127-143`
- `test_web_user_input.test_other_answer_survives_collapse_without_interrupting_the_turn` — `tests/test_web_user_input.py:146-173`
- `test_web_user_input.test_phone_starts_with_one_line_and_keeps_long_options_readable` — `tests/test_web_user_input.py:176-202`
- `test_web_user_input.test_sidebar_badges_a_conversation_that_waits_for_answers` — `tests/test_web_user_input.py:205-248`
- `test_web_user_input.test_new_wait_does_not_move_the_draft_and_each_group_sends_separately` — `tests/test_web_user_input.py:251-300`
- `test_web_user_input.test_phone_promotes_the_same_group_and_skips_only_that_group` — `tests/test_web_user_input.py:303-353`
- `test_web_user_input.test_expiry_preserves_the_page_and_selection_in_another_window` — `tests/test_web_user_input.py:356-424`

## test_web_workbench.py（`tests/test_web_workbench.py`，706 行）

- `test_web_workbench` — 模块（`tests/test_web_workbench.py:1-706`）
- `test_web_workbench.chrome_page` — `tests/test_web_workbench.py:14-14`
- `test_web_workbench.client` — `tests/test_web_workbench.py:15-15`
- `test_web_workbench.start` — `tests/test_web_workbench.py:18-20`
- `test_web_workbench.test_sidebar_updates_skip_translated_history` — `tests/test_web_workbench.py:23-52`
- `test_web_workbench.test_closed_csv_preview_skips_localization_until_reopened` — `tests/test_web_workbench.py:55-76`
- `test_web_workbench.test_workbench_panels_file_csv_git_and_safe_review` — `tests/test_web_workbench.py:79-111`
- `test_web_workbench.test_port_change_restores_text_attachments_preferences_and_session` — `tests/test_web_workbench.py:114-131`
- `test_web_workbench.test_more_terminals_than_fit_keep_the_one_in_use_in_sight_and_show_no_scrollbar` — `tests/test_web_workbench.py:134-159`
- `test_web_workbench.test_terminal_does_not_send_model_messages_and_appearance_survives_reload` — `tests/test_web_workbench.py:162-187`
- `test_web_workbench.test_preview_uses_different_cookie_host_and_blocks_service_origin` — `tests/test_web_workbench.py:190-204`
- `test_web_workbench.test_native_and_page_search_use_the_same_switcher` — `tests/test_web_workbench.py:207-210`
- `test_web_workbench.test_remapped_shortcut_replaces_default_and_handles_document_events` — `tests/test_web_workbench.py:213-223`
- `test_web_workbench.test_sidebar_refresh_keeps_keyboard_focus` — `tests/test_web_workbench.py:226-232`
- `test_web_workbench.test_delayed_stream_greeting_does_not_steal_workbench_focus` — `tests/test_web_workbench.py:235-246`
- `test_web_workbench.test_overview_commits_shows_the_branch_and_settings_is_one_window` — `tests/test_web_workbench.py:249-285`
- `test_web_workbench.test_skill_settings_keep_shared_skills_read_only_and_separate_from_project` — `tests/test_web_workbench.py:288-305`
- `test_web_workbench.test_context_settings_are_opt_in_and_save_current_or_new_defaults` — `tests/test_web_workbench.py:308-333`
- `test_web_workbench.test_unstage_a_rename_restores_both_paths_and_keeps_other_files_staged` — `tests/test_web_workbench.py:336-357`
- `test_web_workbench.test_a_commit_message_being_written_survives_staging_and_goes_once_committed` — `tests/test_web_workbench.py:360-394`
- `test_web_workbench.test_files_shows_its_folder_as_steps_and_keeps_it_when_a_file_is_opened_and_closed` — `tests/test_web_workbench.py:397-422`
- `test_web_workbench.test_activity_finds_questions_even_in_folded_and_pinned_conversations` — `tests/test_web_workbench.py:425-471`
- `test_web_workbench.test_activity_waits_for_first_load_and_switches_tabs_without_another_request` — `tests/test_web_workbench.py:474-513`
- `test_web_workbench.test_activity_shows_known_work_before_history_and_expands_long_lists` — `tests/test_web_workbench.py:516-551`
- `test_web_workbench.test_activity_shows_what_runs_and_reviewing_folds_cards_away_with_undo` — `tests/test_web_workbench.py:554-618`
- `test_web_workbench.test_a_turn_says_what_it_is_doing` — `tests/test_web_workbench.py:621-639`
- `test_web_workbench.test_drive_paths_are_navigable_and_match_git_in_changed_files` — `tests/test_web_workbench.py:642-674`
- `test_web_workbench.test_drive_paths_are_navigable_and_match_git_in_changed_files.files` — `tests/test_web_workbench.py:650-656`
- `test_web_workbench.test_the_git_panel_of_a_folder_outside_a_repository_explains_and_offers_nothing_to_retry` — `tests/test_web_workbench.py:677-685`
- `test_web_workbench.test_git_names_an_untracked_file_as_a_person_would_and_offers_the_commit_once_something_is_staged` — `tests/test_web_workbench.py:688-706`

## test_winpty.py（`tests/test_winpty.py`，87 行）

- `test_winpty` — 模块（`tests/test_winpty.py:1-87`）
- `test_winpty.input_terminal` — `tests/test_winpty.py:14-22`
- `test_winpty.test_paste_handles_backpressure_and_times_out_only_when_full` — `tests/test_winpty.py:26-48`
- `test_winpty.test_paste_handles_backpressure_and_times_out_only_when_full.write` — `tests/test_winpty.py:32-37`
- `test_winpty.test_dispose_waits_for_a_late_watcher_before_releasing_the_process` — `tests/test_winpty.py:51-71`
- `test_winpty.test_dispose_waits_for_a_late_watcher_before_releasing_the_process.run_watcher` — `tests/test_winpty.py:62-65`
- `test_winpty.test_windows_nonempty_input_pipe_accepts_part_of_a_full_size_paste` — `tests/test_winpty.py:75-87`

## test_workbench.py（`tests/test_workbench.py`，560 行）

- `test_workbench` — 模块（`tests/test_workbench.py:1-560`）
- `test_workbench.client` — `tests/test_workbench.py:21-25`
- `test_workbench.create` — `tests/test_workbench.py:28-31`
- `test_workbench.get` — `tests/test_workbench.py:34-37`
- `test_workbench.post` — `tests/test_workbench.py:40-41`
- `test_workbench.git` — `tests/test_workbench.py:44-47`
- `test_workbench.test_state_survives_server_ports_and_merges_separate_drafts` — `tests/test_workbench.py:50-67`
- `test_workbench.test_explorer_independent_of_replies_and_symlink_boundaries` — `tests/test_workbench.py:70-83`
- `test_workbench.test_pdf_is_data_only_with_size_and_magic_checks` — `tests/test_workbench.py:86-97`
- `test_workbench.test_export_and_project_promotion_preserve_old_context` — `tests/test_workbench.py:100-116`
- `test_workbench.test_empty_and_trashed_sessions_keep_workspace_ownership` — `tests/test_workbench.py:119-136`
- `test_workbench.test_mcp_quotes_advanced_settings_and_skill_management` — `tests/test_workbench.py:139-159`
- `test_workbench.test_git_operations_and_isolated_worktree` — `tests/test_workbench.py:162-189`
- `test_workbench.test_git_panel_operates_on_the_selected_symbolic_link` — `tests/test_workbench.py:192-218`
- `test_workbench.test_discard_retargeted_link_preserves_edit_to_its_new_target` — `tests/test_workbench.py:221-238`
- `test_workbench.test_terminal_interaction_interrupt_and_owner_isolation` — `tests/test_workbench.py:241-261`
- `test_workbench.test_terminal_interaction_interrupt_and_owner_isolation.output` — `tests/test_workbench.py:248-249`
- `test_workbench.test_safe_undo_preserves_other_files_and_refuses_same_file_edit` — `tests/test_workbench.py:264-281`
- `test_workbench.test_safe_undo_refuses_ambiguous_overlapping_turns` — `tests/test_workbench.py:284-293`
- `test_workbench.test_health_invalid_config_backup_and_no_model_calls` — `tests/test_workbench.py:296-306`
- `test_workbench.test_returned_followups_survive_missed_events_until_their_draft_is_saved` — `tests/test_workbench.py:309-324`
- `test_workbench.test_state_bad_values_are_transactional` — `tests/test_workbench.py:327-333`
- `test_workbench.test_out_of_order_unload_writes_cannot_replace_newer_draft` — `tests/test_workbench.py:336-342`
- `test_workbench.test_explicit_project_move_leaves_original_context_and_empty_folder` — `tests/test_workbench.py:345-354`
- `test_workbench.test_legacy_or_unfinished_undo_is_not_assumed_to_be_this_sessions_work` — `tests/test_workbench.py:357-364`
- `test_workbench.test_git_commit_branch_remote_configuration_and_history` — `tests/test_workbench.py:367-391`
- `test_workbench.test_editor_argv_and_busy_folder_writes` — `tests/test_workbench.py:394-408`
- `test_workbench.test_activity_skips_headless_histories_but_usage_still_counts_them` — `tests/test_workbench.py:411-435`
- `test_workbench.test_activity_skips_headless_histories_but_usage_still_counts_them.track` — `tests/test_workbench.py:421-423`
- `test_workbench.test_activity_refresh_reuses_unchanged_files_and_observes_external_edits` — `tests/test_workbench.py:438-464`
- `test_workbench.test_activity_refresh_reuses_unchanged_files_and_observes_external_edits.track` — `tests/test_workbench.py:451-454`
- `test_workbench.test_app_inbox_keeps_outcomes_and_usage_is_local` — `tests/test_workbench.py:467-476`
- `test_workbench.test_active_terminal_keeps_its_session_and_workspace` — `tests/test_workbench.py:479-489`
- `test_workbench.test_compaction_settings_defaults_validation_and_current_session` — `tests/test_workbench.py:492-515`
- `test_workbench.test_windows_mcp_paths_and_quoted_assignments` — `tests/test_workbench.py:518-525`
- `test_workbench.test_missing_git_bash_leaves_conversation_idle` — `tests/test_workbench.py:528-536`
- `test_workbench.test_windows_folder_and_editor_share_the_system_launcher` — `tests/test_workbench.py:539-553`
- `test_workbench.test_a_folder_outside_any_repository_is_said_to_be_one_rather_than_a_failure` — `tests/test_workbench.py:556-560`

## test_worktree_files.py（`tests/test_worktree_files.py`，394 行）

- `test_worktree_files` — 模块（`tests/test_worktree_files.py:1-394`）
- `test_worktree_files.chrome_page` — `tests/test_worktree_files.py:23-23`
- `test_worktree_files.launches` — `tests/test_worktree_files.py:24-24`
- `test_worktree_files.project` — `tests/test_worktree_files.py:28-48`
- `test_worktree_files.project.scoped_path` — `tests/test_worktree_files.py:34-35`
- `test_worktree_files.add_worktree` — `tests/test_worktree_files.py:51-56`
- `test_worktree_files.endpoint` — `tests/test_worktree_files.py:59-60`
- `test_worktree_files.test_worktree_file_links_preview_download_and_reload` — `tests/test_worktree_files.py:63-78`
- `test_worktree_files.test_worktree_images_use_the_same_boundary` — `tests/test_worktree_files.py:81-90`
- `test_worktree_files.test_unrelated_repositories_parent_paths_and_symlink_escapes_stay_blocked` — `tests/test_worktree_files.py:93-112`
- `test_worktree_files.test_external_file_can_only_be_revealed_by_its_explicit_path` — `tests/test_worktree_files.py:115-145`
- `test_worktree_files.test_external_reveal_only_uses_the_file_manager` — `tests/test_worktree_files.py:149-177`
- `test_worktree_files.test_external_reveal_only_uses_the_file_manager.record` — `tests/test_worktree_files.py:160-164`
- `test_worktree_files.test_external_zip_menu_offers_only_reveal_and_copy` — `tests/test_worktree_files.py:180-207`
- `test_worktree_files.test_removed_worktree_is_not_kept_in_an_allowlist` — `tests/test_worktree_files.py:210-217`
- `test_worktree_files.test_stale_registration_does_not_authorize_replaced_directory` — `tests/test_worktree_files.py:220-225`
- `test_worktree_files.test_replaced_worktree_symlink_does_not_authorize_another_repository` — `tests/test_worktree_files.py:228-236`
- `test_worktree_files.test_a_git_pointer_without_registration_is_not_a_worktree` — `tests/test_worktree_files.py:239-247`
- `test_worktree_files.test_pdf_and_html_previews_use_the_worktree_boundary` — `tests/test_worktree_files.py:250-260`
- `test_worktree_files.test_new_worktrees_are_discovered_without_restarting_the_session` — `tests/test_worktree_files.py:263-268`
- `test_worktree_files.test_current_workdir_not_server_launch_directory_owns_worktrees` — `tests/test_worktree_files.py:271-282`
- `test_worktree_files.test_worktree_session_can_preview_another_worktree` — `tests/test_worktree_files.py:285-292`
- `test_worktree_files.test_git_failure_keeps_local_previews_and_refuses_external_files` — `tests/test_worktree_files.py:295-304`
- `test_worktree_files.test_git_failure_keeps_local_previews_and_refuses_external_files.unavailable` — `tests/test_worktree_files.py:299-300`
- `test_worktree_files.test_worktree_markdown_preview_and_context_actions` — `tests/test_worktree_files.py:308-367`
- `test_worktree_files.test_incomplete_or_inactive_worktree_listings_do_not_grant_access` — `tests/test_worktree_files.py:371-387`
- `test_worktree_files.test_incomplete_or_inactive_worktree_listings_do_not_grant_access.listing` — `tests/test_worktree_files.py:378-384`
- `test_worktree_files.test_worktree_session_can_preview_the_main_worktree` — `tests/test_worktree_files.py:390-394`

## test_wrap.py（`tests/test_wrap.py`，44 行）

- `test_wrap` — 模块（`tests/test_wrap.py:1-44`）
- `test_wrap.TEXT` — `tests/test_wrap.py:12-12`
- `test_wrap.lines` — `tests/test_wrap.py:16-19`
- `test_wrap.test_a_chinese_paragraph_fills_every_line_but_its_last` — `tests/test_wrap.py:22-27`
- `test_wrap.test_no_line_starts_with_closing_punctuation_or_ends_with_opening` — `tests/test_wrap.py:30-33`
- `test_wrap.test_importing_freehand_style_is_what_teaches_rich` — `tests/test_wrap.py:36-37`
- `test_wrap.test_english_still_wraps_at_spaces` — `tests/test_wrap.py:40-44`

## test_ws_proxy_ipv6.py（`tests/test_ws_proxy_ipv6.py`，52 行）

- `test_ws_proxy_ipv6` — 模块（`tests/test_ws_proxy_ipv6.py:1-52`）
- `test_ws_proxy_ipv6.test_proxy_connect_uses_an_unambiguous_authority` — `tests/test_ws_proxy_ipv6.py:13-29`
- `test_ws_proxy_ipv6.test_proxy_and_service_enforce_a_tls_floor` — `tests/test_ws_proxy_ipv6.py:35-52`

