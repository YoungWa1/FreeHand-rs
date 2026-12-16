"""A-M6-02…A-M6-05 的机械判定：SSE 首帧、心跳、断线补发、并发订阅。

判据本身是运行时时序，本仓库不启动服务、不执行 cargo；所以每条判据都要求**两半证据同时成立**：

1. 生产契约：从 Rust 源码读到的帧结构 / 心跳配置 / 补发边界 / 订阅与补发同锁；
2. 可执行证据：`crates/freehand-server/tests/sse_timing.rs` 里对应测试函数存在，且其断言正是判据
   点名的那条（键集合、`: ping` 字面量、补发区间、8 客户端重连）。

第 2 半由 `cargo test` 真正执行；本脚本只证明断言在那里、且不是别的东西。
任一半缺失即 `auto-fail`——缺测试比缺源码更糟，不能算过。

时序口径（对应验收要求"不依赖真实时间"）：测试里的 duration 只有两种用法——防挂起的上界
（`from_secs(2)` / `from_secs(3)` / `from_millis(120)`），以及注入的短心跳（`from_millis(50)`）上的
宽松计数下界（`pings >= 4`）。顺序断言全部来自 seq，不来自 sleep。
"""

from __future__ import annotations

def _squash(text: str) -> str:
    """Whitespace-insensitive comparison: `cargo fmt` may re-wrap an assertion without changing it."""
    return " ".join(text.split())

PASS = "auto-pass"
FAIL = "auto-fail"

SSE_SRC = "crates/freehand-server/src/sse.rs"
ROUTE_SRC = "crates/freehand-server/src/http/routes_session.rs"
HUB_SRC = "crates/freehand-server/src/hub.rs"
TESTS = "crates/freehand-server/tests/sse_timing.rs"

# 判据编号 → 测试函数名。测试名就是判据的机械锚点。
ANCHORS = {
    "02": "hello_is_the_first_frame_immediately_and_has_the_documented_shape",
    "03": "heartbeat_comments_do_not_replace_or_reorder_events",
    "04": "reconnect_after_a_drop_replays_everything_without_gap_or_repeat",
    "05": "eight_clients_reconnecting_see_one_gapless_sequence",
}


def _missing(text: str, wanted: dict[str, str]) -> list[str]:
    """`wanted` maps a literal to why it matters; the result names every literal that is absent."""
    return [f"缺{why}（`{token}`）" for token, why in wanted.items() if _squash(token) not in _squash(text)]


def _test_body(text: str, name: str) -> str | None:
    """One test's attribute line plus its source, up to the next test attribute (or EOF)."""
    start = text.find(f"async fn {name}(")
    if start < 0:
        return None
    # The `#[tokio::test(...)]` line matters: it carries the runtime flavor for the concurrency test.
    attribute = text.rfind("\n#[tokio::test", 0, start)
    begin = attribute + 1 if attribute >= 0 else start
    end = text.find("\n#[tokio::test", start + 1)
    return text[begin : end if end > 0 else len(text)]


def _verdict(gaps: list[str], evidence: str) -> tuple[str, str, str]:
    if gaps:
        return FAIL, "；".join(gaps), "existence"
    return PASS, evidence, "existence"


def _anchor_gaps(text: str, cid: str) -> tuple[list[str], str]:
    """The per-criterion test must exist; its body is returned for the caller's literal checks."""
    name = ANCHORS[cid]
    body = _test_body(text, name)
    if body is None:
        return [f"缺测试 `{name}`（{TESTS}）"], ""
    return [], body


# ---- A-M6-02：首帧 hello{state,resumed,seq} 结构相等，且不依赖心跳 ------------------------------------------


def _hello(repo) -> tuple[str, str, str]:
    sse = repo.text(SSE_SRC)
    routes = repo.text(ROUTE_SRC)
    tests = repo.text(TESTS)
    gaps = _missing(
        sse,
        {
            '"type": "hello"': "首帧类型",
        # The hello frame's state now comes from `subscribe_hello`, which reads `seq` and `state` under one lock (a
        # second `state()` call would pair a stale `seq` with a newer state, and Rust's `Mutex` is not reentrant).
        '"state": state': "hello 带 state",
        "subscribe_hello(": "hello 的 seq 与 state 同锁读取",
            '"resumed": resumed': "hello 带 resumed",
            '"seq": subscription.seq': "hello 带 seq",
        },
    )
    gaps += _missing(
        routes,
        {
            "controller.refresh_state();": "hello 前刷新会话状态",
            "sse::response(&controller.session(), after, hub.config.ping)": "events 路由接上 SSE 响应",
        },
    )
    missing, body = _anchor_gaps(tests, "02")
    gaps += missing
    if body:
        gaps += _missing(
            body,
            {
                '["resumed", "seq", "state", "type"]': "hello 键集合恰为四键（结构相等）的断言",
                "from_secs(10)": "用 10 秒心跳证明首帧不是心跳产物",
                "from_secs(2)": "首帧 2 秒上界内到达（立即送达）的断言",
                'hello.data["seq"], 3': "hello.seq 等于启动游标的断言",
            },
        )
    return _verdict(
        gaps,
        "hello 帧结构由 sse.rs 的 `json!` 字面量给出（state/resumed/seq 四键）；"
        f"`tests/sse_timing.rs::{ANCHORS['02']}` 断言键集合恰好四键、首帧先于任何 `: ping`，"
        "并用 10 秒心跳 + 2 秒上界证明首帧来自 `stream::iter` 首元素而非定时器",
    )


# ---- A-M6-03：心跳是 `: ping` 注释，15 秒一次，且不吞事件 ----------------------------------------------------


def _ping(repo) -> tuple[str, str, str]:
    sse = repo.text(SSE_SRC)
    hub = repo.text(HUB_SRC)
    tests = repo.text(TESTS)
    gaps = _missing(
        sse,
        {
            'KeepAlive::new().interval(ping).text("ping")': "axum KeepAlive 每 ping 写 `ping` 注释",
        },
    )
    gaps += _missing(
        hub,
        {
            "ping: Duration::from_secs(15)": "默认心跳间隔 15 秒",
        },
    )
    missing, body = _anchor_gaps(tests, "03")
    gaps += missing
    if body:
        gaps += _missing(
            body,
            {
                r'": ping\n\n"': "按字节匹配 `: ping` 注释帧的断言",
                "from_millis(50)": "注入 50ms 心跳（不等 15 秒）",
                "from_millis(400)": "400ms 采样窗口",
                "pings >= 4": "宽松计数下界（50ms×4 < 400ms）",
                "data: ": "心跳块不含 data 行的断言",
            },
        )
    return _verdict(
        gaps,
        "sse.rs 用 `KeepAlive::new().interval(ping).text(\"ping\")`，默认 `ping = 15s`；"
        f"`tests/sse_timing.rs::{ANCHORS['03']}` 注入 50ms 心跳，400ms 窗口内断言 `: ping\\n\\n` 至少 4 次、"
        "心跳块无 `data:` 行，且其后 emit 的事件完整按 seq 到达",
    )


# ---- A-M6-04：Last-Event-ID 后补发，seq 无缺口无重复 ---------------------------------------------------------


def _replay(repo) -> tuple[str, str, str]:
    sse = repo.text(SSE_SRC)
    routes = repo.text(ROUTE_SRC)
    tests = repo.text(TESTS)
    gaps = _missing(
        sse,
        {
            "fn replay_after(": "replay_after 实现",
            "if last > inner.seq": "游标大于 seq → 不续接",
            "if last == inner.seq": "游标等于 seq → resumed 但无补发",
            "first_seq > last + 1": "窗口起点晚于 last+1 → 缺口太老不续接",
            "Self::replay_after(&inner, last)": "补发与注册 listener 在同一把锁内",
        },
    )
    gaps += _missing(
        routes,
        {
            '"last-event-id"': "请求头 Last-Event-ID",
            'or_else(|| crate::server::query_first(uri).get("after").cloned())': "头优先于 ?after=",
        },
    )
    missing, body = _anchor_gaps(tests, "04")
    gaps += missing
    if body:
        gaps += _missing(
            body,
            {
                "[4, 5, 6, 7]": "断线期间事件按 seq 升序、无缺口无重复的断言",
                '"no gap, no repeat, no reorder"': "补发顺序断言的显式说明",
                "Some(3)": "以 Last-Event-ID: 3 重连",
                "Some(8)": "补发后转为 live 仍不丢事件的断言",
            },
        )
    return _verdict(
        gaps,
        "sse.rs 的 `replay_after` 覆盖 `>seq` / `==seq` / 窗口缺口三个边界，且 `subscribe` 在同一把锁内"
        "先取 `missed` 再登记 listener；路由的 `after_from` 让 `Last-Event-ID` 优先于 `?after=`；"
        f"`tests/sse_timing.rs::{ANCHORS['04']}` 用事件序号断言补发恰为 4..=7、随后 live 的 8 接上",
    )


# ---- A-M6-05：8 客户端反复重连，seq 无缺口无重复 -------------------------------------------------------------


def _concurrent(repo) -> tuple[str, str, str]:
    sse = repo.text(SSE_SRC)
    tests = repo.text(TESTS)
    gaps = _missing(
        sse,
        {
            "fn unsubscribe(": "连接关闭时注销 listener",
            "impl Drop for ConnectionGuard": "drop 流即注销（重连不累积 listener）",
        },
    )
    missing, body = _anchor_gaps(tests, "05")
    gaps += missing
    if body:
        gaps += _missing(
            body,
            {
                "0..8u64": "8 个并发客户端",
                "0..5": "每个客户端反复重连 5 次",
                "(1..=60)": "最终 1..=60 的精确无缺口序列断言",
                "session.listeners(), baseline": "重连不泄漏 listener 的断言",
                'flavor = "multi_thread"': "真实多线程并发",
            },
        )
    return _verdict(
        gaps,
        "`ConnectionGuard` 在流 drop 时 `unsubscribe`；"
        f"`tests/sse_timing.rs::{ANCHORS['05']}` 在 multi_thread 运行时上开 8 个客户端各重连 5 轮，"
        "每轮断言补发恰为 `last+1..=hello.seq`，最后从 0 全量重放断言序列恰为 1..=60，并断言 listener 数回到基线",
    )


CHECKS = {
    "02": _hello,
    "03": _ping,
    "04": _replay,
    "05": _concurrent,
}


def verdict(repo, which: str) -> tuple[str, str, str]:
    """`repo` needs `.text(rel)`; `which` is `02`…`05`."""
    if which not in CHECKS:
        raise ValueError(f"未知的 M6 SSE 判据：{which}")
    return CHECKS[which](repo)
