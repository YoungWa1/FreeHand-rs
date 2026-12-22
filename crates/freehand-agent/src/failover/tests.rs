use super::*;
use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;

use serde_json::json;

fn route(name: &str, priority: i64) -> Route {
    Route {
        name: name.into(),
        provider: "openai-chat".into(),
        api_base: format!("http://{name}.test/v1"),
        api_key_env: String::new(),
        model: format!("{name}-model"),
        priority,
        daily_budget: None,
        cooldown_s: 60,
    }
}

fn extras(routes: Vec<Route>, primary: &str) -> Extras {
    Extras {
        setup_version: 1,
        default_route: Some(primary.to_string()),
        routes,
        approval: Default::default(),
    }
}

fn reply() -> ModelReply {
    ModelReply::default()
}

fn fail(status: u16, code: Option<&str>, layer: &str) -> ModelFailure {
    let mut failure = ModelFailure::new(format!("HTTP {status}"));
    failure.status = status;
    failure.code = code.map(str::to_string);
    failure.layer = layer.to_string();
    failure
}

struct FakeClient {
    name: &'static str,
    script: Mutex<VecDeque<Result<ModelReply, ModelFailure>>>,
    calls: AtomicUsize,
}

impl FakeClient {
    fn new(name: &'static str, script: Vec<Result<ModelReply, ModelFailure>>) -> Arc<Self> {
        Arc::new(Self {
            name,
            script: Mutex::new(script.into()),
            calls: AtomicUsize::new(0),
        })
    }
}

impl ModelClient for FakeClient {
    fn call<'a>(
        &'a self,
        _items: &'a [Value],
        _cfg: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let next = lock(&self.script).pop_front();
        Box::pin(async move { next.unwrap_or_else(|| Ok(reply())) })
    }

    fn note(&self, _text: &str) -> Value {
        json!({"by": self.name})
    }
}

fn temp_home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fh-failover-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn client(
    home: &Path,
    extras: Extras,
    primary: &str,
    routes: Vec<(Route, Arc<FakeClient>)>,
    state: RouterState,
) -> Arc<FailoverClient> {
    let clients = routes
        .into_iter()
        .map(|(route, fake)| (route, fake as Arc<dyn ModelClient>))
        .collect();
    FailoverClient::new(
        extras,
        home.to_path_buf(),
        clients,
        Some(primary.to_string()),
        state,
        None,
    )
    .expect("at least one route")
}

#[tokio::test]
async fn a_401_switches_to_the_next_route_inside_one_call() {
    let home = temp_home("switch");
    let (a, b) = (route("a", 1), route("b", 2));
    let fa = FakeClient::new("a", vec![Err(fail(401, Some("invalid_api_key"), "request"))]);
    let fb = FakeClient::new("b", vec![Ok(reply())]);
    let fc = client(
        &home,
        extras(vec![a.clone(), b.clone()], "a"),
        "a",
        vec![(a.clone(), fa), (b.clone(), fb)],
        RouterState::default(),
    );
    let cfg = json!({});
    assert!(fc.call(&[], &cfg).await.is_ok());
    assert_eq!(fc.attempt_count(), 2, "one failed attempt on a, one success on b");
    let (state, active) = fc.state_snapshot();
    assert_eq!(active.as_deref(), Some("b"));
    assert_eq!(state.routes["a"].fail, 1);
    assert!(
        state.routes["a"].cooldown_until > now_secs() - 2,
        "401 cools the route for 1800s"
    );
    assert_eq!(state.routes["a"].consecutive_failures, 0);
    assert_eq!(state.routes["b"].ok, 1);
    assert_eq!(
        (state.calls_today("a", now_secs()), state.calls_today("b", now_secs())),
        (1, 1)
    );
    assert_eq!(
        fc.note("x"),
        json!({"by": "b"}),
        "formatting follows the route that answered"
    );
}

#[tokio::test]
async fn a_429_retries_the_same_route_then_cools_it_and_the_next_call_switches() {
    let home = temp_home("retry");
    let (a, b) = (route("a", 1), route("b", 2));
    let fa = FakeClient::new(
        "a",
        vec![Err(fail(429, None, "request")), Err(fail(429, None, "request"))],
    );
    let fb = FakeClient::new("b", vec![Ok(reply())]);
    let fc = client(
        &home,
        extras(vec![a.clone(), b.clone()], "a"),
        "a",
        vec![(a.clone(), fa), (b.clone(), fb)],
        RouterState::default(),
    );
    let cfg = json!({});
    let first = match fc.call(&[], &cfg).await {
        Ok(_) => panic!("expected a failure"),
        Err(error) => error,
    };
    assert_eq!(first.status, 429);
    let (state, active) = fc.state_snapshot();
    assert_eq!(
        active.as_deref(),
        Some("a"),
        "first retry-class failure keeps the route"
    );
    assert_eq!(state.routes["a"].cooldown_until, 0);
    assert_eq!(state.routes["a"].consecutive_failures, 1);
    let second = match fc.call(&[], &cfg).await {
        Ok(_) => panic!("expected a failure"),
        Err(error) => error,
    };
    assert_eq!(second.status, 429);
    let (state, active) = fc.state_snapshot();
    assert!(
        state.routes["a"].cooldown_until > 0,
        "second consecutive failure cools the route (600s)"
    );
    assert_eq!(state.routes["a"].consecutive_failures, 0);
    assert_eq!(active, None);
    assert!(fc.call(&[], &cfg).await.is_ok(), "third call goes to b");
    assert_eq!(fc.attempt_count(), 3);
    assert_eq!(fc.state_snapshot().0.routes["b"].ok, 1);
}

#[tokio::test]
async fn a_fatal_request_error_is_returned_untouched_and_does_not_penalise_the_route() {
    let home = temp_home("fatal");
    let a = route("a", 1);
    let fa = FakeClient::new(
        "a",
        vec![Err(fail(400, Some("invalid_request_error"), "request")), Ok(reply())],
    );
    let fc = client(
        &home,
        extras(vec![a.clone()], "a"),
        "a",
        vec![(a.clone(), fa)],
        RouterState::default(),
    );
    let cfg = json!({});
    let error = match fc.call(&[], &cfg).await {
        Ok(_) => panic!("expected a failure"),
        Err(error) => error,
    };
    assert_eq!(
        (error.status, error.code.as_deref()),
        (400, Some("invalid_request_error"))
    );
    let (state, active) = fc.state_snapshot();
    assert_eq!(active.as_deref(), Some("a"));
    assert_eq!(state.routes["a"].fail, 0, "a request error is not a route failure");
    assert_eq!(state.routes["a"].cooldown_until, 0);
    assert!(
        fc.call(&[], &cfg).await.is_ok(),
        "the same route serves the repaired request"
    );
    assert_eq!(fc.attempt_count(), 2);
}

#[tokio::test]
async fn a_spent_daily_budget_moves_the_next_call_to_another_route() {
    let home = temp_home("budget");
    let (mut a, b) = (route("a", 1), route("b", 2));
    a.daily_budget = Some(1);
    let fa = FakeClient::new("a", vec![Ok(reply()), Ok(reply())]);
    let fb = FakeClient::new("b", vec![Ok(reply())]);
    let fc = client(
        &home,
        extras(vec![a.clone(), b.clone()], "a"),
        "a",
        vec![(a.clone(), fa), (b.clone(), fb)],
        RouterState::default(),
    );
    let cfg = json!({});
    assert!(fc.call(&[], &cfg).await.is_ok());
    assert!(fc.call(&[], &cfg).await.is_ok());
    let (state, active) = fc.state_snapshot();
    assert_eq!(state.calls_today("a", now_secs()), 1);
    assert_eq!(state.calls_today("b", now_secs()), 1);
    assert_eq!(active.as_deref(), Some("b"));
}

#[tokio::test]
async fn a_stream_layer_failure_is_retried_in_place_not_switched() {
    let home = temp_home("stream");
    let (a, b) = (route("a", 1), route("b", 2));
    let fa = FakeClient::new("a", vec![Err(fail(200, None, "stream")), Ok(reply())]);
    let fb = FakeClient::new("b", vec![Ok(reply())]);
    let fc = client(
        &home,
        extras(vec![a.clone(), b.clone()], "a"),
        "a",
        vec![(a.clone(), fa), (b.clone(), fb)],
        RouterState::default(),
    );
    let cfg = json!({});
    assert!(fc.call_streaming(&[], &cfg, None).await.is_err());
    assert_eq!(
        fc.state_snapshot().1.as_deref(),
        Some("a"),
        "a stream failure never switches mid-reply"
    );
    assert!(fc.call_streaming(&[], &cfg, None).await.is_ok());
    assert_eq!(fc.attempt_count(), 2);
    assert_eq!(fc.state_snapshot().0.routes["a"].ok, 1);
}

#[tokio::test]
async fn when_every_route_is_cooling_the_error_says_so_without_attempting() {
    let home = temp_home("none");
    let (a, b) = (route("a", 1), route("b", 2));
    let mut state = RouterState::default();
    let far = now_secs() + 10_000;
    for name in ["a", "b"] {
        let entry = freehand_routing::config::RouteState {
            cooldown_until: far,
            ..Default::default()
        };
        state.routes.insert(name.to_string(), entry);
    }
    let fa = FakeClient::new("a", vec![]);
    let fb = FakeClient::new("b", vec![]);
    let fc = client(
        &home,
        extras(vec![a.clone(), b.clone()], "a"),
        "a",
        vec![(a, fa), (b, fb)],
        state,
    );
    let cfg_empty = json!({});
    let error = match fc.call(&[], &cfg_empty).await {
        Ok(_) => panic!("expected a failure"),
        Err(error) => error,
    };
    assert!(
        error.message.contains("no routing-pool route is available"),
        "{}",
        error.message
    );
    assert_eq!(fc.attempt_count(), 0);
}

#[test]
fn wrap_only_keeps_routes_with_the_sessions_transcript_api_and_a_model() {
    let home = temp_home("wrap");
    let mut a = route("a", 1);
    a.api_key_env = "A_KEY".into();
    let mut b = route("b", 2);
    b.provider = "anthropic".into(); // different transcript format: never mixed
    let mut c = route("c", 3); // compatible provider but no model and not primary
    c.model.clear();
    let d = route("d", 4);
    let extras = extras(vec![a.clone(), b, c, d.clone()], "a");
    config::save(&home, &extras).unwrap();
    let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sink = Arc::clone(&seen);
    let base_cfg = json!({"provider": "openai-chat", "model": "base-model", "api_base": "http://base/v1"});
    let wrapped = wrap(&base_cfg, &home.join("extras.json"), Some("a".into()), move |cfg| {
        lock(&sink).push(cfg.clone());
        Ok(FakeClient::new("route", vec![]) as Arc<dyn ModelClient>)
    })
    .unwrap();
    assert!(wrapped.is_some());
    let calls = seen.lock().unwrap();
    assert_eq!(calls.len(), 2, "only a and d are compatible and have models: {calls:?}");
    assert_eq!(calls[0]["model"], "a-model");
    assert_eq!(calls[0]["api_base"], "http://a.test/v1");
    assert_eq!(calls[0]["provider"], "openai-chat");
    assert_eq!(calls[1]["model"], "d-model");
    assert_eq!(calls[0]["api_key_env"], "A_KEY");
    assert_eq!(calls[1]["api_base"], "http://d.test/v1");
}

#[test]
fn wrap_returns_none_for_copilot_and_for_routes_empty_pools() {
    let home = temp_home("copilot");
    config::save(&home, &extras(vec![route("a", 1)], "a")).unwrap();
    let copilot = json!({"provider": "copilot"});
    let none = wrap(&copilot, &home.join("extras.json"), None, |_| {
        unreachable!("copilot never fails over")
    })
    .unwrap();
    assert!(none.is_none());
    let empty = Extras::default();
    config::save(&home, &empty).unwrap();
    let base = json!({"provider": "openai-chat", "model": "m"});
    let none = wrap(&base, &home.join("extras.json"), None, |_| unreachable!("no routes")).unwrap();
    assert!(none.is_none());
}
