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
async fn a_zero_cooldown_switch_failure_is_not_retried_inside_the_same_call() {
    let home = temp_home("zero-cooldown-switch");
    let mut a = route("a", 1);
    a.cooldown_s = 0;
    let mut b = route("b", 2);
    b.cooldown_s = 0;
    let fa = FakeClient::new("a", vec![Err(fail(401, Some("invalid_api_key"), "request"))]);
    let fb = FakeClient::new("b", vec![Ok(reply())]);
    let fc = client(
        &home,
        extras(vec![a.clone(), b.clone()], "a"),
        "a",
        vec![(a.clone(), fa.clone()), (b.clone(), fb.clone())],
        RouterState::default(),
    );
    assert!(fc.call(&[], &json!({})).await.is_ok());
    assert_eq!(
        fa.calls.load(Ordering::Relaxed),
        1,
        "a failed route with cooldown 0 is tried once"
    );
    assert_eq!(fb.calls.load(Ordering::Relaxed), 1);
    assert_eq!(fc.attempt_count(), 2, "no extra attempts were charged");
    let (state, active) = fc.state_snapshot();
    assert_eq!(active.as_deref(), Some("b"));
    assert_eq!(
        state.calls_today("a", now_secs()),
        1,
        "a's daily budget is charged once"
    );
    assert_eq!(state.calls_today("b", now_secs()), 1);

    // A pool where the only route fails: one attempt, then the failure itself is reported.
    let single_home = temp_home("zero-cooldown-single");
    let mut solo = route("solo", 1);
    solo.cooldown_s = 0;
    let fs = FakeClient::new("solo", vec![Err(fail(401, Some("invalid_api_key"), "request"))]);
    let fc = client(
        &single_home,
        extras(vec![solo.clone()], "solo"),
        "solo",
        vec![(solo.clone(), fs.clone())],
        RouterState::default(),
    );
    let error = match fc.call(&[], &json!({})).await {
        Ok(_) => panic!("expected the 401"),
        Err(error) => error,
    };
    assert_eq!(error.status, 401);
    assert_eq!(
        fs.calls.load(Ordering::Relaxed),
        1,
        "the dead route is not picked again in the same call"
    );
    assert_eq!(fc.attempt_count(), 1);
    let (state, _) = fc.state_snapshot();
    assert_eq!(state.calls_today("solo", now_secs()), 1);
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&single_home);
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

#[tokio::test]
async fn an_item_formatted_before_the_first_call_does_not_hijack_the_priority_order() {
    let home = temp_home("pre-call-sticky");
    // Alphabetical order ("alpha" first) is the opposite of priority ("zeta" wins).
    let alpha = route("alpha", 10);
    let zeta = route("zeta", 1);
    let fa = FakeClient::new("alpha", vec![]);
    let fz = FakeClient::new("zeta", vec![]);
    let alpha_client = fa.clone() as Arc<dyn ModelClient>;
    let zeta_client = fz.clone() as Arc<dyn ModelClient>;
    let fc = FailoverClient::new(
        extras(vec![alpha.clone(), zeta.clone()], "zeta"),
        home,
        vec![(alpha, alpha_client), (zeta, zeta_client)],
        None,
        RouterState::default(),
        None,
    )
    .expect("two routes");
    // The first item formatting happens before any call (`agent.rs` `client.user(&task)`): it must not pin a route.
    let _ = fc.user("hi");
    let _ = fc.note("hi");
    let (_, active) = fc.state_snapshot();
    assert_eq!(active, None, "formatting does not pin a route before choose()");
    assert!(fc.call(&[], &json!({})).await.is_ok());
    let (state, active) = fc.state_snapshot();
    assert_eq!(active.as_deref(), Some("zeta"), "the first call honours priority");
    assert_eq!(fz.calls.load(Ordering::Relaxed), 1);
    assert_eq!(fa.calls.load(Ordering::Relaxed), 0);
    assert_eq!(state.calls_today("zeta", now_secs()), 1);
    assert_eq!(fc.note("x"), json!({"by": "zeta"}));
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

#[tokio::test]
async fn the_routes_cooldown_s_tunes_the_failover_cooldown() {
    let home = temp_home("cooldown-tuning");
    let mut a = route("a", 1);
    a.cooldown_s = 120;
    let b = route("b", 2);
    let fa = FakeClient::new("a", vec![Err(fail(401, Some("invalid_api_key"), "request"))]);
    let fb = FakeClient::new("b", vec![Ok(reply())]);
    let fc = client(
        &home,
        extras(vec![a.clone(), b.clone()], "a"),
        "a",
        vec![(a.clone(), fa), (b.clone(), fb)],
        RouterState::default(),
    );
    assert!(fc.call(&[], &json!({})).await.is_ok());
    let (state, _) = fc.state_snapshot();
    let now = now_secs();
    let remaining = state.routes["a"].cooldown_until.saturating_sub(now);
    assert!(
        remaining > 3_500 && remaining <= 3_600,
        "cooldown_s=120 doubles the 1800s 401 schedule, got {remaining}s"
    );
}

#[tokio::test]
async fn concurrent_clients_cannot_overspend_a_daily_budget() {
    let home = temp_home("toctou");
    let mut a = route("a", 1);
    a.daily_budget = Some(1);
    let mut b = route("b", 2);
    b.daily_budget = Some(1);
    let ex = extras(vec![a.clone(), b.clone()], "a");
    config::save(&home, &ex).unwrap();
    let fa = FakeClient::new("a", vec![]);
    let fb = FakeClient::new("b", vec![]);
    let barrier = Arc::new(std::sync::Barrier::new(6));
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let home = home.clone();
            let ex = ex.clone();
            let a = a.clone();
            let b = b.clone();
            let fa = Arc::clone(&fa);
            let fb = Arc::clone(&fb);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let fc = FailoverClient::new(
                    ex,
                    home,
                    vec![(a, fa as Arc<dyn ModelClient>), (b, fb as Arc<dyn ModelClient>)],
                    Some("a".to_string()),
                    RouterState::default(),
                    None,
                )
                .unwrap();
                barrier.wait();
                runtime.block_on(fc.call(&[], &json!({}))).is_ok()
            })
        })
        .collect();
    let admitted = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .filter(|admitted| *admitted)
        .count();
    assert_eq!(admitted, 2, "only one attempt per route may pass its budget of one");
    assert_eq!(fa.calls.load(Ordering::Relaxed), 1);
    assert_eq!(fb.calls.load(Ordering::Relaxed), 1);
    let state = config::load_state(&home);
    assert_eq!(state.calls_today("a", now_secs()), 1);
    assert_eq!(state.calls_today("b", now_secs()), 1);
}

#[tokio::test]
async fn a_state_write_failure_fails_the_call_before_sending() {
    let home = temp_home("write-failure");
    let a = route("a", 1);
    // A directory where the state file belongs makes every write fail.
    std::fs::create_dir_all(config::state_path(&home)).unwrap();
    let fa = FakeClient::new("a", vec![Ok(reply())]);
    let fc = client(
        &home,
        extras(vec![a.clone()], "a"),
        "a",
        vec![(a.clone(), fa)],
        RouterState::default(),
    );
    let error = match fc.call(&[], &json!({})).await {
        Ok(_) => panic!("an uncounted request must not be sent"),
        Err(error) => error,
    };
    assert!(
        error.message.contains("routing pool state could not be updated"),
        "the state error is surfaced instead of swallowed: {}",
        error.message
    );
    assert_eq!(fc.attempt_count(), 0);
    assert_eq!(fc.state_snapshot().0.routes.len(), 0);
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn a_failure_whose_state_write_failed_still_cools_and_clears_the_active_route() {
    let home = temp_home("failure-write");
    let (a, b) = (route("a", 1), route("b", 2));
    let fa = FakeClient::new("a", vec![]);
    let fb = FakeClient::new("b", vec![]);
    let fc = client(
        &home,
        extras(vec![a.clone(), b.clone()], "a"),
        "a",
        vec![(a.clone(), fa), (b.clone(), fb)],
        RouterState::default(),
    );
    fc.choose().await.unwrap();
    // Sabotage state persistence after the attempt was counted.
    let path = config::state_path(&home);
    let _ = std::fs::remove_file(&path);
    std::fs::create_dir_all(&path).unwrap();

    let failure = fail(401, Some("invalid_api_key"), "request");
    let cooled = fc.note_failure(&a, &failure, FailureClass::Switch).await;
    assert!(cooled, "a 401 still cools the route in memory when saving fails");
    let (state, active) = fc.state_snapshot();
    assert_eq!(active, None, "the bad route is no longer sticky");
    assert!(state.routes["a"].cooldown_until > now_secs() - 2);
    assert_eq!(state.routes["a"].fail, 1);

    let error = match fc.call(&[], &json!({})).await {
        Ok(_) => panic!("the unsaved state cannot silently be dropped"),
        Err(error) => error,
    };
    assert!(error.message.contains("routing pool state could not be updated"));
    let _ = std::fs::remove_dir_all(&home);
}
