use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// M6 SSE 时序（tools/acceptance/m6.py）：生产契约 + 可执行断言两半都要在

pub(super) const M6_SSE_SRC: &str = "crates/freehand-control/src/sse.rs";
pub(super) const M6_ROUTE_SRC: &str = "crates/freehand-server/src/http/routes_session.rs";
pub(super) const M6_HUB_SRC: &str = "crates/freehand-control/src/hub.rs";
pub(super) const M6_TESTS: &str = "crates/freehand-server/tests/sse_timing.rs";

pub(super) fn missing_literals(text: &str, wanted: &[(&str, &str)]) -> Vec<String> {
    let hay = squash(text);
    wanted
        .iter()
        .filter(|(token, _)| !hay.contains(&squash(token)))
        .map(|(token, why)| format!("缺{why}（`{token}`）"))
        .collect()
}

pub(super) fn m6_test_body(text: &str, name: &str) -> Option<String> {
    let needle = format!("async fn {name}(");
    let start = text.find(&needle)?;
    let attribute = text[..start].rfind("\n#[tokio::test");
    let begin = attribute.map(|a| a + 1).unwrap_or(start);
    let end = text[start + 1..].find("\n#[tokio::test").map(|e| start + 1 + e);
    Some(text[begin..end.unwrap_or(text.len())].to_string())
}

pub(super) fn m6_anchor_gaps(text: &str, name: &str) -> (Vec<String>, String) {
    match m6_test_body(text, name) {
        Some(body) => (Vec::new(), body),
        None => (vec![format!("缺测试 `{name}`（{M6_TESTS}）")], String::new()),
    }
}

pub(super) fn m6_verdict(cid: &str, repo: &mut Repo, name: &str, gaps: Vec<String>, evidence: String) -> Outcome {
    if !gaps.is_empty() {
        return bad(gaps.join("；"), "static");
    }
    let names = [name];
    let run = repo
        .runner
        .cargo("freehand-server", CargoTarget::Test("sse_timing"), &names);
    combine_runs(
        cid,
        &format!("{evidence}；sse_timing 真实 SSE 运行时测试"),
        vec![RunPart { run, names: &names }],
    )
}

pub(super) fn check_m6_sse(repo: &mut Repo, which: &str) -> Outcome {
    let sse = repo.text(M6_SSE_SRC);
    let routes = repo.text(M6_ROUTE_SRC);
    let hub = repo.text(M6_HUB_SRC);
    let tests = repo.text(M6_TESTS);
    match which {
        "02" => {
            let name = "hello_is_the_first_frame_immediately_and_has_the_documented_shape";
            let mut gaps = missing_literals(
                &sse,
                &[
                    ("\"type\": \"hello\"", "首帧类型"),
                    ("\"state\": state", "hello 带 state"),
                    ("subscribe_hello(", "hello 的 seq 与 state 同锁读取"),
                    ("\"resumed\": resumed", "hello 带 resumed"),
                    ("\"seq\": hello_seq", "hello 带 seq"),
                ],
            );
            gaps.extend(missing_literals(
                &routes,
                &[
                    ("controller.refresh_state();", "hello 前刷新会话状态"),
                    ("sse::response_with(", "events 路由接上 SSE 响应"),
                    ("subscription,", "events 路由传入订阅"),
                    ("hub.shutdown_receiver(),", "events 路由传入关闭信号"),
                ],
            ));
            let (missing, body) = m6_anchor_gaps(&tests, name);
            gaps.extend(missing);
            if !body.is_empty() {
                gaps.extend(missing_literals(
                    &body,
                    &[
                        (
                            "[\"resumed\", \"seq\", \"state\", \"type\"]",
                            "hello 键集合恰为四键（结构相等）的断言",
                        ),
                        ("from_secs(10)", "用 10 秒心跳证明首帧不是心跳产物"),
                        ("from_secs(2)", "首帧 2 秒上界内到达（立即送达）的断言"),
                        ("hello.data[\"seq\"], 3", "hello.seq 等于启动游标的断言"),
                    ],
                ));
            }
            m6_verdict(&format!("A-M6-{which}"), repo, name, gaps, format!("hello 帧结构由 sse.rs 的 `json!` 字面量给出（state/resumed/seq 四键）；`tests/sse_timing.rs::{name}` 断言键集合恰好四键、首帧先于任何 `: ping`，并用 10 秒心跳 + 2 秒上界证明首帧来自 `stream::iter` 首元素而非定时器"))
        }
        "03" => {
            let name = "heartbeat_comments_do_not_replace_or_reorder_events";
            let mut gaps = missing_literals(
                &sse,
                &[(
                    "KeepAlive::new().interval(ping).text(\"ping\")",
                    "axum KeepAlive 每 ping 写 `ping` 注释",
                )],
            );
            gaps.extend(missing_literals(
                &hub,
                &[("ping: Duration::from_secs(15)", "默认心跳间隔 15 秒")],
            ));
            let (missing, body) = m6_anchor_gaps(&tests, name);
            gaps.extend(missing);
            if !body.is_empty() {
                gaps.extend(missing_literals(
                    &body,
                    &[
                        (r#"": ping\n\n""#, "按字节匹配 `: ping` 注释帧的断言"),
                        ("from_millis(50)", "注入 50ms 心跳（不等 15 秒）"),
                        ("from_millis(400)", "400ms 采样窗口"),
                        ("pings >= 4", "宽松计数下界（50ms×4 < 400ms）"),
                        ("data: ", "心跳块不含 data 行的断言"),
                    ],
                ));
            }
            m6_verdict(&format!("A-M6-{which}"), repo, name, gaps, format!("sse.rs 用 `KeepAlive::new().interval(ping).text(\"ping\")`，默认 `ping = 15s`；`tests/sse_timing.rs::{name}` 注入 50ms 心跳，400ms 窗口内断言 `: ping` 注释至少 4 次、心跳块无 `data:` 行，且其后 emit 的事件完整按 seq 到达"))
        }
        "04" => {
            let name = "reconnect_after_a_drop_replays_everything_without_gap_or_repeat";
            let mut gaps = missing_literals(
                &sse,
                &[
                    ("fn replay_after(", "replay_after 实现"),
                    ("if last > inner.seq", "游标大于 seq → 不续接"),
                    ("if last == inner.seq", "游标等于 seq → resumed 但无补发"),
                    ("first_seq > last + 1", "窗口起点晚于 last+1 → 缺口太老不续接"),
                    ("Self::replay_after(&inner, last)", "补发与注册 listener 在同一把锁内"),
                ],
            );
            gaps.extend(missing_literals(
                &routes,
                &[
                    ("\"last-event-id\"", "请求头 Last-Event-ID"),
                    (
                        "or_else(|| crate::server::query_first(uri).get(\"after\").cloned())",
                        "头优先于 ?after=",
                    ),
                ],
            ));
            let (missing, body) = m6_anchor_gaps(&tests, name);
            gaps.extend(missing);
            if !body.is_empty() {
                gaps.extend(missing_literals(
                    &body,
                    &[
                        ("[4, 5, 6, 7]", "断线期间事件按 seq 升序、无缺口无重复的断言"),
                        ("\"no gap, no repeat, no reorder\"", "补发顺序断言的显式说明"),
                        ("Some(3)", "以 Last-Event-ID: 3 重连"),
                        ("Some(8)", "补发后转为 live 仍不丢事件的断言"),
                    ],
                ));
            }
            m6_verdict(&format!("A-M6-{which}"), repo, name, gaps, format!("sse.rs 的 `replay_after` 覆盖 `>seq` / `==seq` / 窗口缺口三个边界，且 `subscribe` 在同一把锁内先取 `missed` 再登记 listener；路由的 `after_from` 让 `Last-Event-ID` 优先于 `?after=`；`tests/sse_timing.rs::{name}` 用事件序号断言补发恰为 4..=7、随后 live 的 8 接上"))
        }
        "05" => {
            let name = "eight_clients_reconnecting_see_one_gapless_sequence";
            let mut gaps = missing_literals(
                &sse,
                &[
                    ("fn unsubscribe(", "连接关闭时注销 listener"),
                    ("impl Drop for ConnectionGuard", "drop 流即注销（重连不累积 listener）"),
                ],
            );
            let (missing, body) = m6_anchor_gaps(&tests, name);
            gaps.extend(missing);
            if !body.is_empty() {
                gaps.extend(missing_literals(
                    &body,
                    &[
                        ("0..8u64", "8 个并发客户端"),
                        ("0..5", "每个客户端反复重连 5 次"),
                        ("(1..=60)", "最终 1..=60 的精确无缺口序列断言"),
                        ("session.listeners(), baseline", "重连不泄漏 listener 的断言"),
                        ("flavor = \"multi_thread\"", "真实多线程并发"),
                    ],
                ));
            }
            m6_verdict(&format!("A-M6-{which}"), repo, name, gaps, format!("`ConnectionGuard` 在流 drop 时 `unsubscribe`；`tests/sse_timing.rs::{name}` 在 multi_thread 运行时上开 8 个客户端各重连 5 轮，每轮断言补发恰为 `last+1..=hello.seq`，最后从 0 全量重放断言序列恰为 1..=60，并断言 listener 数回到基线"))
        }
        other => bad(format!("未知的 M6 SSE 判据：{other}"), "static"),
    }
}
