//! M6 SSE timing (`A-M6-02`…`A-M6-05`): the first frame, cursor semantics, reconnect replay, the heartbeat, and
//! per-subscriber cursors under reconnection.
//!
//! Ordering is asserted from sequence numbers, never from elapsed time: every expectation below is "the frame after
//! `last` is `last + 1`", so a slow or busy machine changes nothing. The only durations are *upper bounds* used to
//! prove absence (`no frame within N`) and one loose lower bound on a comment count at an **injected** heartbeat
//! (`ServerConfig::ping`), so the fifteen-second production interval is never waited for.
//!
//! The first-frame test deliberately uses a ten-second heartbeat and a two-second upper bound: `hello` is the first
//! element of `stream::iter`, not a timer product, so "it arrived before any ping" is a statement about order, not
//! about speed. Two seconds is far looser than any machine needs to poll one socket.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, Method, Request, StatusCode};
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};
use tower::ServiceExt;

use freehand_server::server::router_shared;
use freehand_server::sse::Session;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47831;
const SID: &str = "s1";

// ---- harness --------------------------------------------------------------------------------------------------------

fn fixture(ping: Duration) -> (Arc<Hub>, Arc<Session>) {
    let config = ServerConfig {
        ping,
        web_dir: None,
        ..ServerConfig::default()
    };
    let hub = Hub::new(PathBuf::from(r"C:\work"), "test-build", "0.1.3", config);
    hub.set_port(PORT);
    let session = Session::new(SID, json!({ "id": SID, "title": "timing", "busy": false }));
    hub.register_session(SID, Arc::clone(&session));
    (Arc::new(hub), session)
}

/// The events request. `last_event_id` goes in the reconnect header, `after` in the query, exactly as the front end
/// and a browser `EventSource` send them.
fn events_request(cookie: &str, after: Option<u64>, last_event_id: Option<u64>) -> Request<Body> {
    let mut uri = format!("/api/sessions/{SID}/events");
    if let Some(after) = after {
        uri.push_str(&format!("?after={after}"));
    }
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {cookie}"));
    if let Some(last) = last_event_id {
        builder = builder.header("last-event-id", last.to_string());
    }
    builder.body(Body::empty()).expect("request")
}

fn cookie_of(hub: &Hub) -> String {
    // 0.1.4: the token travels as `Bearer`, not in a cookie.
    hub.token.clone()
}

struct Frame {
    id: Option<u64>,
    data: Value,
}

fn parse_frame(raw: &str) -> Frame {
    let mut id = None;
    let mut data = String::new();
    for line in raw.split('\n') {
        if let Some(rest) = line.strip_prefix("id: ") {
            id = rest.parse().ok();
        } else if let Some(rest) = line.strip_prefix("data: ") {
            data.push_str(rest);
        }
    }
    Frame {
        id,
        data: serde_json::from_str(&data).expect("a JSON data line"),
    }
}

/// The next *message* frame, skipping `: ping` comment frames. The outer bound is a hang guard, not a timing claim.
async fn next_frame<S>(stream: &mut S, buffer: &mut String) -> Frame
where
    S: Stream<Item = Result<Bytes, axum::Error>> + Unpin,
{
    loop {
        if let Some(at) = buffer.find("\n\n") {
            let raw = buffer[..at].to_string();
            buffer.drain(..at + 2);
            if raw.starts_with(':') {
                continue; // `: ping` is a comment, never a message
            }
            return parse_frame(&raw);
        }
        let chunk = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .expect("an SSE frame within three seconds")
            .expect("stream open")
            .expect("chunk");
        buffer.push_str(&String::from_utf8_lossy(&chunk));
    }
}

/// Assert that no *message* frame shows up for a while. Heartbeat comments are skipped, so this says "the server had
/// nothing to replay", not "the socket was silent".
async fn expect_silence<S>(stream: &mut S, buffer: &mut String)
where
    S: Stream<Item = Result<Bytes, axum::Error>> + Unpin,
{
    let seen = tokio::time::timeout(Duration::from_millis(120), async {
        loop {
            if let Some(at) = buffer.find("\n\n") {
                let raw = buffer[..at].to_string();
                buffer.drain(..at + 2);
                if raw.starts_with(':') {
                    continue;
                }
                return Some(raw);
            }
            match stream.next().await {
                Some(Ok(chunk)) => buffer.push_str(&String::from_utf8_lossy(&chunk)),
                _ => return None,
            }
        }
    })
    .await;
    assert!(seen.is_err(), "expected no message frame, got {seen:?}");
}

// ---- A-M6-02: the first frame, immediately, with the documented shape ----------------------------------------------

#[tokio::test(flavor = "current_thread")]
async fn hello_is_the_first_frame_immediately_and_has_the_documented_shape() {
    // A heartbeat the test will never see: if `hello` needed a timer, this stream would stay empty for ten seconds
    // and the two-second bound below would fail.
    let (hub, session) = fixture(Duration::from_secs(10));
    for delta in 0..3 {
        session.emit(json!({ "type": "text", "delta": delta }));
    }
    let app = router_shared(hub.clone());
    let cookie = cookie_of(&hub);

    let response = send(&app, events_request(&cookie, Some(1), None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream; charset=utf-8"
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(response.headers()[header::CONNECTION], "close");
    assert!(
        response.headers().get(header::CONTENT_LENGTH).is_none(),
        "a stream has no length"
    );

    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = tokio::time::timeout(Duration::from_secs(2), next_frame(&mut stream, &mut buffer))
        .await
        .expect("hello is the first frame, before any heartbeat");

    // `hello{state,resumed,seq}` — exactly these four keys, none extra (`docs/03-interfaces-server.md` §5.3).
    assert_eq!(hello.id, Some(3), "hello carries the seq it starts from");
    let keys: Vec<&str> = {
        let mut keys: Vec<&str> = hello
            .data
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        keys
    };
    assert_eq!(keys, ["resumed", "seq", "state", "type"]);
    assert_eq!(hello.data["type"], "hello");
    assert_eq!(hello.data["resumed"], true, "after=1 is inside the window");
    assert_eq!(hello.data["seq"], 3);
    assert_eq!(hello.data["state"]["id"], SID);
    assert_eq!(hello.data["state"]["busy"], false);

    // The replay follows the hello frame, in order, still without a heartbeat.
    let first = tokio::time::timeout(Duration::from_secs(2), next_frame(&mut stream, &mut buffer))
        .await
        .expect("the first missed event follows hello at once");
    assert_eq!(first.id, Some(2), "after=1 replays seq > 1");
    let second = tokio::time::timeout(Duration::from_secs(2), next_frame(&mut stream, &mut buffer))
        .await
        .expect("the second missed event follows");
    assert_eq!(second.id, Some(3));
}

// ---- A-M6-04: the `after` cursor is exclusive, and the header wins ------------------------------------------------

#[tokio::test(flavor = "current_thread")]
async fn after_cursor_semantics_are_exclusive_with_header_precedence() {
    let (hub, session) = fixture(Duration::from_millis(50));
    for delta in 1..=5 {
        session.emit(json!({ "type": "text", "delta": delta }));
    }
    let app = router_shared(hub.clone());
    let cookie = cookie_of(&hub);

    // `after=N` means "I have seen N", so the replay starts at N+1; the four boundaries of `replay_after`.
    let cases: &[(u64, bool, Option<u64>)] = &[
        (0, true, Some(1)),
        (1, true, Some(2)),
        (4, true, Some(5)),
        (5, true, None),  // == seq: resumed, nothing missed
        (6, false, None), // beyond seq: the client is from another run
        (10, false, None),
    ];
    for (after, resumed, next) in cases {
        let response = send(&app, events_request(&cookie, Some(*after), None)).await;
        let mut stream = response.into_body().into_data_stream();
        let mut buffer = String::new();
        let hello = next_frame(&mut stream, &mut buffer).await;
        assert_eq!(hello.data["resumed"], *resumed, "after={after}");
        assert_eq!(hello.data["seq"], 5, "after={after}");
        match next {
            Some(want) => {
                let frame = next_frame(&mut stream, &mut buffer).await;
                assert_eq!(frame.id, Some(*want), "after={after} replays seq > {after}");
            }
            None => expect_silence(&mut stream, &mut buffer).await,
        }
    }

    // `Last-Event-ID` wins over `?after=` (`server.Handler.get`): the header names 3, the query names 0, so the replay
    // starts at 4.
    let response = send(&app, events_request(&cookie, Some(0), Some(3))).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(hello.data["resumed"], true);
    let first = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(first.id, Some(4), "the header, not the query, is the cursor");
    let second = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(second.id, Some(5));

    // A non-numeric cursor means "no cursor", not a 400.
    let response = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/sessions/{SID}/events?after=not-a-number"))
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {cookie}"))
        .body(Body::empty())
        .expect("request");
    let response = send(&app, response).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(hello.data["resumed"], false);
}

// ---- A-M6-04: a dropped connection replays everything, with no gap and no repeat -----------------------------------

#[tokio::test(flavor = "current_thread")]
async fn reconnect_after_a_drop_replays_everything_without_gap_or_repeat() {
    let (hub, session) = fixture(Duration::from_secs(30));
    let app = router_shared(hub.clone());
    let cookie = cookie_of(&hub);

    // First connection: hello at seq 0, then three live events.
    let response = send(&app, events_request(&cookie, None, None)).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(hello.data["seq"], 0);
    for delta in 1..=3u64 {
        session.emit(json!({ "type": "text", "delta": delta }));
        let frame = next_frame(&mut stream, &mut buffer).await;
        assert_eq!(frame.id, Some(delta), "live event {delta}");
    }

    // The connection drops. The client only knows it saw seq 3.
    drop(stream);

    // Events emitted while the client is away.
    for delta in 4..=7u64 {
        session.emit(json!({ "type": "text", "delta": delta }));
    }

    // Reconnect the way a browser does: `Last-Event-ID: 3`.
    let response = send(&app, events_request(&cookie, None, Some(3))).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(hello.data["resumed"], true, "the gap is inside the 500-event window");
    assert_eq!(hello.data["seq"], 7, "hello names the seq the stream starts from");

    // Everything missed, in order, exactly once.
    let mut replayed = Vec::new();
    for want in 4..=7 {
        let frame = next_frame(&mut stream, &mut buffer).await;
        assert_eq!(frame.id, Some(want), "replay is gapless and ascending");
        assert_eq!(frame.data["delta"], want, "the payload is the event, not a placeholder");
        replayed.push(frame.id.expect("id"));
    }
    assert_eq!(replayed, [4, 5, 6, 7], "no gap, no repeat, no reorder");

    // Still live after the replay: the subscription took over exactly where the replay ended.
    session.emit(json!({ "type": "text", "delta": 8 }));
    let live = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(live.id, Some(8), "the live half continues from the replay");
    assert_eq!(live.data["delta"], 8);
}

// ---- A-M6-05: eight clients reconnecting repeatedly see one sequence -----------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eight_clients_reconnecting_see_one_gapless_sequence() {
    let (hub, session) = fixture(Duration::from_millis(50));
    let app = router_shared(hub.clone());
    let cookie = cookie_of(&hub);
    let baseline = session.listeners();

    // Twenty events before anyone connects: the first rounds have something to replay.
    for delta in 1..=20 {
        session.emit(json!({ "type": "text", "delta": delta }));
    }

    // Eight clients, five reconnections each, all at once. A round records the hello seq and the replay it got;
    // the assertion is exact, so emit interleaving cannot make it flaky.
    let mut clients = Vec::new();
    for index in 0..8u64 {
        let app = app.clone();
        let cookie = cookie.clone();
        clients.push(tokio::spawn(async move {
            let mut last = 0u64;
            let mut rounds: Vec<(u64, Vec<u64>)> = Vec::new();
            for round in 0..5 {
                let response = app
                    .clone()
                    .oneshot(events_request(&cookie, Some(last), None))
                    .await
                    .expect("response");
                let mut stream = response.into_body().into_data_stream();
                let mut buffer = String::new();
                let hello = next_frame(&mut stream, &mut buffer).await;
                let hello_seq = hello.data["seq"].as_u64().expect("seq");
                assert_eq!(
                    hello.data["resumed"], true,
                    "client {index} round {round}: cursor {last} is inside the window"
                );
                // The replay must be exactly `last + 1 ..= hello_seq`: no hole, no repeat, no extra.
                let mut ids = Vec::new();
                for want in (last + 1)..=hello_seq {
                    let frame = next_frame(&mut stream, &mut buffer).await;
                    assert_eq!(
                        frame.id,
                        Some(want),
                        "client {index} round {round}: replay after {last} is contiguous"
                    );
                    assert_eq!(frame.data["delta"], want, "the payload matches its seq");
                    ids.push(want);
                }
                rounds.push((hello_seq, ids));
                last = hello_seq;
                drop(stream); // unregisters the listener under the guard
                tokio::task::yield_now().await;
            }
            (index, rounds, last)
        }));
    }

    // More events while the clients are reconnecting: the rounds above may or may not see them.
    let emitter = tokio::spawn({
        let session = Arc::clone(&session);
        async move {
            for delta in 21..=60 {
                session.emit(json!({ "type": "text", "delta": delta }));
                tokio::task::yield_now().await;
            }
        }
    });

    let mut highest = 0u64;
    for client in clients {
        let (index, rounds, _last) = client.await.expect("client task");
        let _ = index;
        assert_eq!(rounds.len(), 5, "client {index} reconnected five times");
        // Across its own rounds the cursor only advances, and each round's window is contiguous.
        let mut previous = 0u64;
        for (seq, ids) in rounds {
            assert!(seq >= previous, "client {index}: hello seq never goes back");
            let expected_first = (previous < seq).then_some(previous + 1);
            assert_eq!(
                ids.first().copied(),
                expected_first,
                "client {index}: contiguous replay"
            );
            previous = seq;
        }
        highest = highest.max(previous);
    }
    emitter.await.expect("emitter");
    assert!(highest <= 60, "no client saw a seq the log never reached");

    // A final full replay from 0: one sequence, 1..=60, in order, exactly once.
    let response = send(&app, events_request(&cookie, Some(0), None)).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(hello.data["seq"], 60);
    let mut ids = Vec::new();
    for _ in 1..=60 {
        ids.push(next_frame(&mut stream, &mut buffer).await.id.expect("id"));
    }
    assert_eq!(
        ids,
        (1..=60).collect::<Vec<_>>(),
        "no gap and no repeat across 60 events"
    );

    // No listener leaked: every dropped stream unregistered itself.
    drop(stream);
    assert_eq!(
        session.listeners(),
        baseline,
        "reconnections do not accumulate listeners"
    );
}

// ---- order against the controller's event journal -------------------------------------------------------------------

/// `A-M6-02`/`A-M6-05`: what the stream says is what the controller wrote, in the same order.
///
/// "Journal" here is the controller's event log — the ring buffer `subscribe` replays from and the seq every frame
/// carries. `log/journal.jsonl` is a different artifact: the agent writes it per *turn* (`kind: user/assistant/…`)
/// and `control::history` rebuilds a UI transcript from it; it never carries a seq, so it cannot be the order source
/// for a stream whose contract is "seq strictly ascending". Both the emitted order and the replayed order are checked
/// against the same `Controller::emit` return values.
#[tokio::test(flavor = "current_thread")]
async fn stream_order_matches_the_controller_event_journal() {
    let (hub, session) = fixture(Duration::from_secs(30));
    let controller = hub.registered(SID).expect("the seeded controller");
    let app = router_shared(hub.clone());
    let cookie = cookie_of(&hub);

    // Emit through the real controller path (`emit`, not a bare log append): the seq it returns is the contract.
    let kinds = ["text", "reasoning", "tool_start", "tool_end", "text", "turn_end"];
    let mut emitted: Vec<(u64, String)> = Vec::new();
    for (index, kind) in kinds.iter().enumerate() {
        let seq = controller.emit(json!({ "type": kind, "index": index }));
        emitted.push((seq, (*kind).to_string()));
    }
    // The controller advanced its log exactly once per emit.
    assert_eq!(session.seq(), emitted.len() as u64);

    // The replay order (what a fresh subscriber would draw) ...
    let mut replayed = controller.subscribe(Some(0));
    let journal: Vec<(u64, String)> = replayed
        .take_missed()
        .into_iter()
        .map(|event| {
            (
                event["seq"].as_u64().expect("seq"),
                event["type"].as_str().expect("type").to_string(),
            )
        })
        .collect();
    drop(replayed);
    assert_eq!(journal, emitted, "the controller journal is the emitted order");

    // ... and the SSE frame order must be the same sequence, with the same `type` at each seq.
    let response = send(&app, events_request(&cookie, Some(0), None)).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(hello.data["seq"], emitted.len() as u64);
    let mut frames = Vec::new();
    for want in 1..=emitted.len() as u64 {
        let frame = next_frame(&mut stream, &mut buffer).await;
        assert_eq!(frame.id, Some(want), "the stream ascends one at a time");
        frames.push((
            frame.id.expect("id"),
            frame.data["type"].as_str().expect("type").to_string(),
        ));
    }
    assert_eq!(frames, emitted, "the wire order equals the journal order");
}

// ---- A-M6-03: the heartbeat is a comment, and it never displaces an event -------------------------------------------

#[tokio::test(flavor = "current_thread")]
async fn heartbeat_comments_do_not_replace_or_reorder_events() {
    // The interval is injected (50 ms) instead of the production fifteen seconds; the count is a loose lower bound
    // (400 ms at 50 ms / ping leaves room for a heavily loaded machine), never an exact instant.
    let (hub, session) = fixture(Duration::from_millis(50));
    let app = router_shared(hub.clone());
    let cookie = cookie_of(&hub);

    let response = send(&app, events_request(&cookie, None, None)).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();

    // hello first, before any comment: its `id: 0` line is written by `stream::iter`, not by the keep-alive timer.
    let hello = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(hello.id, Some(0));
    assert_eq!(hello.data["type"], "hello");
    assert!(!buffer.contains(": ping"), "no heartbeat can precede hello: {buffer:?}");

    // Then collect raw bytes for 400 ms: nothing is emitted, so what arrives is comments only.
    let mut raw = String::new();
    let _ = tokio::time::timeout(Duration::from_millis(400), async {
        while let Some(chunk) = stream.next().await {
            raw.push_str(&String::from_utf8_lossy(&chunk.expect("chunk")));
        }
    })
    .await;

    let pings = raw.matches(": ping\n\n").count();
    assert!(
        pings >= 4,
        "400 ms at a 50 ms heartbeat is at least four pings, saw {pings}"
    );
    // A comment has no `data:` line: it is not a message the front end would render.
    for block in raw.split("\n\n").filter(|block| block.starts_with(':')) {
        assert!(
            !block.contains("data: "),
            "a heartbeat block is not a message: {block:?}"
        );
    }

    // An event emitted between heartbeats arrives intact and in order, after the hello the stream already sent.
    session.emit(json!({ "type": "text", "delta": "after-ping" }));
    let mut buffer = raw;
    let frame = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(frame.id, Some(1), "the event keeps its seq, the ping is not one");
    assert_eq!(frame.data["type"], "text");
    assert_eq!(frame.data["delta"], "after-ping");
    assert_eq!(frame.data["seq"], 1);
}
