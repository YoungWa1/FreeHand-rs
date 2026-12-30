//! Server-sent events for a session. Ported from `server.Handler.events` and `control.Controller.__init__`.
//!
//! The shape is a shared [`EventLog`] (a sequence number, a 500-event replay window, and one channel per open
//! connection) and one `mpsc::UnboundedSender` per connection. A broadcast channel cannot express this contract:
//! its receiver drops the oldest events when it lags, and subscribing plus replaying is two operations, so an
//! `emit` between them is lost or delivered twice. Here both happen under one lock ([`EventLog::subscribe`]).
//!
//! The first frame is `hello` with the session state, whether replay resumed, and the sequence number it starts
//! from. A comment line `: ping` every `ping` of idle time keeps proxies and sleeping laptops from dropping the
//! stream. Frames are `id: {seq}\n` plus `data: {json}\n\n`; the JSON is single-line and does not escape non-ASCII,
//! matching `ensure_ascii=False`.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::http::{header, HeaderValue};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::stream::{self, Stream, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc::{self, Receiver, Sender};

/// `control.Controller.__init__`: the replay window, 500 events — not 509.
pub const BUFFER: usize = 500;

/// How many frames one connection may have in flight before it is considered stalled.
///
/// The queue was unbounded: a browser tab in a breakpoint, a laptop that closed its lid, or a client that simply never
/// reads kept every event of the turn. A stalled listener is dropped instead, which ends its stream; the page
/// reconnects with `Last-Event-ID` and [`EventLog::replay_after`] fills the gap from the 500-event window — the same
/// recovery a dropped connection gets.
pub const LISTENER_QUEUE: usize = 4096;

struct Inner {
    seq: u64,
    /// Shared, not copied: one `emit` hands the same event to the window and to every listener, so the event is
    /// built once and a listener costs an `Arc` bump instead of a deep `Value` clone.
    buffer: VecDeque<Arc<Value>>,
    listeners: Vec<(u64, Sender<Arc<Value>>)>,
    next_connection: u64,
    state: Value,
}

/// The session's event history and live listeners. One lock covers `emit` (increment, buffer, hand out to listeners),
/// `subscribe` (replay + register + read seq and state) and `state`, so none of them can observe a half-updated view.
pub struct EventLog {
    inner: Mutex<Inner>,
}

impl std::fmt::Debug for EventLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.lock();
        f.debug_struct("EventLog")
            .field("seq", &inner.seq)
            .field("buffered", &inner.buffer.len())
            .field("listeners", &inner.listeners.len())
            .finish()
    }
}

impl EventLog {
    pub fn new(state: Value) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                seq: 0,
                buffer: VecDeque::with_capacity(BUFFER),
                listeners: Vec::new(),
                next_connection: 0,
                state,
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `control.Controller.__init__`: number the event, keep it in the window, then hand it to every listener.
    ///
    /// The whole loop stays inside the one lock: `try_send` never blocks (the queue is bounded, so a full one is a
    /// failure), and holding the lock means neither the listener table nor the event is copied — a listener gets an
    /// `Arc` bump — and a stalled listener is removed in place rather than through a second lock pass. A failed send
    /// means the connection is gone and is ignored, like `except: pass`; dropping its sender ends the stream, and the
    /// reconnect replays the missed events from `buffer`.
    pub fn emit(&self, mut event: Value) -> u64 {
        let mut inner = self.lock();
        inner.seq += 1;
        let seq = inner.seq;
        if let Value::Object(map) = &mut event {
            map.insert("seq".to_string(), json!(seq));
        }
        let event = Arc::new(event);
        inner.buffer.push_back(Arc::clone(&event));
        while inner.buffer.len() > BUFFER {
            inner.buffer.pop_front();
        }
        inner
            .listeners
            .retain(|(_, listener)| listener.try_send(Arc::clone(&event)).is_ok());
        seq
    }

    /// A live-only event (0.2.1 `questions.watch`): no `seq`, not kept in the replay window, handed to every
    /// listener like `emit` does. Upstream's `question_drafts` check goes straight to each connection's inbox and
    /// never enters `buffer`; a late subscriber must not replay it, and a page ignores it without a sequence number.
    pub fn broadcast(&self, event: Value) {
        let event = Arc::new(event);
        let mut inner = self.lock();
        inner
            .listeners
            .retain(|(_, listener)| listener.try_send(Arc::clone(&event)).is_ok());
    }

    pub fn state(&self) -> Value {
        self.lock().state.clone()
    }

    pub fn set_state(&self, state: Value) {
        self.lock().state = state;
    }

    pub fn seq(&self) -> u64 {
        self.lock().seq
    }

    pub fn listeners(&self) -> usize {
        self.lock().listeners.len()
    }

    /// `replay_after` (`control.Controller.replay_after`), boundaries included:
    ///
    /// * `last > seq` → `None` (the client is from a previous run; its seq means nothing here);
    /// * `last == seq` → `Some([])` (resumed, nothing missed);
    /// * an empty window, or a window that starts after `last + 1` → `None` (the gap is too old);
    /// * otherwise the buffered events with `seq > last`.
    fn replay_after(inner: &Inner, last: u64) -> Option<Vec<Arc<Value>>> {
        if last > inner.seq {
            return None;
        }
        if last == inner.seq {
            return Some(Vec::new());
        }
        match inner.buffer.front() {
            None => None,
            Some(first) => {
                let first_seq = first.get("seq").and_then(Value::as_u64).unwrap_or(0);
                // `last < seq` here, so `last + 1` cannot overflow.
                if first_seq > last + 1 {
                    None
                } else {
                    Some(
                        inner
                            .buffer
                            .iter()
                            .filter(|event| event.get("seq").and_then(Value::as_u64).unwrap_or(0) > last)
                            .cloned()
                            .collect(),
                    )
                }
            }
        }
    }

    /// Replay and registration under one lock (`server.Handler.events`). This is the whole point of not using a
    /// broadcast channel: no `emit` can slip between reading the missed events and adding the listener.
    pub fn subscribe(self: &Arc<Self>, after: Option<u64>) -> Subscription {
        self.subscribe_hello(after).0
    }

    /// [`EventLog::subscribe`] that also reads the state the `hello` frame carries, under the same lock.
    ///
    /// The frame's `seq` and `state` then describe one instant: the count it starts from and the state as of that
    /// count. Two separate reads (`subscribe` then `state()`) also cost two lock acquisitions and can answer with a
    /// state from a later event than the `seq` they pair it with — the reason `hello` used to be "the state of some
    /// moment after replay".
    pub fn subscribe_hello(self: &Arc<Self>, after: Option<u64>) -> (Subscription, Value) {
        self.subscribe_hello_with(after, None)
    }

    /// `subscribe_hello` with a per-connection cleanup (0.2.1): `on_subscribe` runs under the subscribe lock once
    /// the listener is registered and returns the `unwatch` cleanup the guard runs when the connection ends. The
    /// server's `c.listeners.append(inbox.put); c.questions.watch(inbox.put)` under one controller lock is the
    /// same pairing: no turn can finish between the listener existing and the question watch being registered.
    pub fn subscribe_hello_with(
        self: &Arc<Self>,
        after: Option<u64>,
        on_subscribe: Option<Box<dyn FnOnce() -> Box<dyn FnOnce() + Send + Sync> + Send>>,
    ) -> (Subscription, Value) {
        let (sender, receiver) = mpsc::channel(LISTENER_QUEUE);
        let mut inner = self.lock();
        let missed = after.and_then(|last| Self::replay_after(&inner, last));
        inner.next_connection += 1;
        let id = inner.next_connection;
        inner.listeners.push((id, sender));
        let seq = inner.seq;
        let state = inner.state.clone();
        let cleanup = on_subscribe.map(|hook| hook());
        drop(inner);
        (
            Subscription {
                seq,
                missed,
                receiver,
                guard: ConnectionGuard {
                    log: Arc::clone(self),
                    id,
                    cleanup,
                },
            },
            state,
        )
    }

    fn unsubscribe(&self, id: u64) {
        self.lock().listeners.retain(|(other, _)| *other != id);
    }
}

/// One open connection: its hello sequence number, the events to replay, the live channel, and the cleanup guard.
pub struct Subscription {
    pub seq: u64,
    missed: Option<Vec<Arc<Value>>>,
    receiver: Receiver<Arc<Value>>,
    guard: ConnectionGuard,
}

impl Subscription {
    /// `resumed` is whether `Last-Event-ID` (or `?after=`) named a point this log can continue from at all.
    pub fn resumed(&self) -> bool {
        self.missed.is_some()
    }

    pub fn take_missed(&mut self) -> Vec<Value> {
        self.missed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|event| event.as_ref().clone())
            .collect()
    }

    /// The next live event as JSON. Used by non-SSE interfaces over the same event log (the ACP server).
    pub async fn recv(&mut self) -> Option<Value> {
        self.receiver.recv().await.map(|event| event.as_ref().clone())
    }

    /// The live half of the stream, holding the guard so dropping the response unregisters the listener.
    pub fn live(self) -> impl Stream<Item = Result<Event, Infallible>> {
        self.live_after(0)
    }

    /// [`Subscription::live`], dropping events whose seq is at or below `min_seq` — those already belong to the
    /// `hello.snapshot` a replacement connection was opened with.
    pub fn live_after(self, min_seq: u64) -> impl Stream<Item = Result<Event, Infallible>> {
        let Subscription { receiver, guard, .. } = self;
        stream::unfold(
            (receiver, guard, min_seq),
            |(mut receiver, guard, min_seq)| async move {
                loop {
                    let event = receiver.recv().await?;
                    if event
                        .get("seq")
                        .and_then(Value::as_u64)
                        .is_some_and(|seq| seq <= min_seq)
                    {
                        continue;
                    }
                    return Some((Ok(frame(&event)), (receiver, guard, min_seq)));
                }
            },
        )
    }
}

/// `server.Handler.get`: the listener list must not grow with every reconnection.
struct ConnectionGuard {
    log: Arc<EventLog>,
    id: u64,
    cleanup: Option<Box<dyn FnOnce() + Send + Sync>>,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        // `finally: c.questions.unwatch(inbox.put)`: run before the listener goes away.
        if let Some(cleanup) = self.cleanup.take() {
            cleanup();
        }
        self.log.unsubscribe(self.id);
    }
}

/// A session as far as the event stream is concerned: its id, its event log, and whether a turn is running.
#[derive(Debug)]
pub struct Session {
    id: String,
    log: Arc<EventLog>,
    busy: AtomicBool,
}

impl Session {
    pub fn new(id: impl Into<String>, state: Value) -> Arc<Self> {
        Arc::new(Self {
            id: id.into(),
            log: EventLog::new(state),
            busy: AtomicBool::new(false),
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn emit(&self, event: Value) -> u64 {
        self.log.emit(event)
    }

    /// A live-only event (no `seq`, not in the replay window); see [`EventLog::broadcast`].
    pub fn broadcast(&self, event: Value) {
        self.log.broadcast(event)
    }

    pub fn state(&self) -> Value {
        self.log.state()
    }

    pub fn set_state(&self, state: Value) {
        self.log.set_state(state)
    }

    pub fn seq(&self) -> u64 {
        self.log.seq()
    }

    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    pub fn set_busy(&self, busy: bool) {
        self.busy.store(busy, Ordering::SeqCst)
    }

    pub fn subscribe(&self, after: Option<u64>) -> Subscription {
        self.log.subscribe(after)
    }

    /// Replay, registration and the `hello` state under one lock (see [`EventLog::subscribe_hello`]).
    pub fn subscribe_hello(&self, after: Option<u64>) -> (Subscription, Value) {
        self.log.subscribe_hello(after)
    }

    /// `subscribe_hello` with a per-connection cleanup (0.2.1); see [`EventLog::subscribe_hello_with`].
    pub fn subscribe_hello_with(
        &self,
        after: Option<u64>,
        on_subscribe: Option<Box<dyn FnOnce() -> Box<dyn FnOnce() + Send + Sync> + Send>>,
    ) -> (Subscription, Value) {
        self.log.subscribe_hello_with(after, on_subscribe)
    }

    pub fn listeners(&self) -> usize {
        self.log.listeners()
    }
}

/// The `events()` reply (`server.Handler.events`): `hello`, then any missed events, then live ones, with a `: ping`
/// comment whenever the stream has been idle for *ping*.
///
/// The `hello` frame's `seq` and `state` are read under the subscription lock itself
/// ([`EventLog::subscribe_hello`]): Python's `state()` takes the same `RLock` again a moment later, and Rust's `Mutex`
/// is not reentrant, so the natural port would either deadlock or pair a `seq` with a state from a later event.
pub fn response(
    session: &Arc<Session>,
    after: Option<u64>,
    ping: Duration,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> Response {
    let (subscription, state) = session.subscribe_hello(after);
    response_with(subscription, state, None, ping, shutdown)
}

/// `events()` reply for an already-subscribed stream: optionally carries a recent-history replacement `snapshot` in
/// `hello`, and skips any queued live event up to the snapshot's sequence number.
pub fn response_with(
    mut subscription: Subscription,
    state: Value,
    snapshot: Option<Value>,
    ping: Duration,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> Response {
    let resumed = subscription.resumed();
    let hello_seq = snapshot
        .as_ref()
        .and_then(|value| value.get("seq").and_then(Value::as_u64))
        .unwrap_or(subscription.seq);
    let mut hello = json!({
        "type": "hello",
        "state": state,
        "resumed": resumed,
        "seq": hello_seq,
    });
    if let Some(snapshot) = snapshot {
        if let Value::Object(map) = &mut hello {
            map.insert("snapshot".to_string(), snapshot);
        }
    }
    let mut head: Vec<Event> = Vec::with_capacity(1 + BUFFER);
    head.push(frame(&hello));
    head.extend(subscription.take_missed().iter().map(frame));
    // End the stream when the server starts its graceful shutdown (F45/F83): an open SSE connection never
    // finishes on its own, so axum's `with_graceful_shutdown` would otherwise wait forever.
    let stop = async move {
        if *shutdown.borrow() {
            return;
        }
        while shutdown.changed().await.is_ok() {
            if *shutdown.borrow() {
                return;
            }
        }
    };
    let body = stream::iter(head.into_iter().map(Ok))
        .chain(subscription.live_after(hello_seq))
        .take_until(stop);
    let sse = Sse::new(body).keep_alive(KeepAlive::new().interval(ping).text("ping"));
    let mut response = sse.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // Same envelope headers as every JSON reply (X D12).
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    // A stream has no length; remove anything a wrapper may have added.
    headers.remove(header::CONTENT_LENGTH);
    response
}

/// `server.Handler.get`: `id:` only when the event carries a sequence number (every event of this server does).
fn frame(event: &Value) -> Event {
    let data = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_string());
    match event.get("seq").and_then(Value::as_u64) {
        Some(seq) => Event::default().id(seq.to_string()).data(data),
        None => Event::default().data(data),
    }
}
