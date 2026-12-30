//! Routing pool: pick a route from `extras.json` for this run, and translate it into plain `freehand` flags.
//!
//! Selection order: routes not demoted first (a route below the 40% success line after 5 samples goes behind the
//! others), then priority (lower first), then the configured default route, then success rate (Laplace-smoothed),
//! then name. Routes cooling down after a failure, or whose daily budget is spent, are skipped. A route chosen
//! explicitly with `--route NAME` ignores priority/cooldown/budget (the person asked for it).

use crate::config::{today, Extras, Route, RouterState};

/// Success rate below which a route with at least this many samples is demoted behind the others.
pub const MIN_SAMPLES: u64 = 5;
pub const DEMOTE_BELOW: f64 = 0.40;

fn smoothed(ok: u64, fail: u64) -> f64 {
    (ok as f64 + 1.0) / (ok as f64 + fail as f64 + 2.0)
}

/// Why a route is unavailable right now (for `--report` / selection).
pub fn unavailable(route: &Route, state: &RouterState, now: u64) -> Option<String> {
    let entry = state.routes.get(&route.name);
    let cooling = entry.map(|e| e.cooldown_until > now).unwrap_or(false);
    if cooling {
        let until = entry.map(|e| e.cooldown_until).unwrap_or(now);
        return Some(format!("cooling down for {}s", until.saturating_sub(now)));
    }
    if let Some(budget) = route.daily_budget {
        let calls = state.calls_today(&route.name, now);
        if calls >= budget {
            return Some(format!("daily budget spent ({calls}/{budget})"));
        }
    }
    None
}

/// The route this run should use: explicit name wins (and must exist), else the best available route.
pub fn pick(extras: &Extras, state: &RouterState, explicit: Option<&str>, now: u64) -> Result<Option<Route>, String> {
    if let Some(name) = explicit {
        return extras
            .routes
            .iter()
            .find(|route| route.name == name)
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("no route named `{name}` in extras.json (see --routes)"));
    }
    let mut candidates: Vec<&Route> = extras
        .routes
        .iter()
        .filter(|route| unavailable(route, state, now).is_none())
        .collect();
    if candidates.is_empty() {
        return Ok(None);
    }
    candidates.sort_by(|a, b| {
        let key = |route: &Route| {
            let entry = state.routes.get(&route.name).cloned().unwrap_or_default();
            let samples = entry.ok + entry.fail;
            let demoted = samples >= MIN_SAMPLES && (entry.ok as f64 / samples as f64) < DEMOTE_BELOW;
            // The configured default route gets a small precedence bonus only when priorities tie.
            let preferred = extras.default_route.as_deref() == Some(route.name.as_str());
            (
                demoted,
                route.priority,
                if preferred { 0 } else { 1 },
                std::cmp::Reverse((smoothed(entry.ok, entry.fail) * 1e6) as i64),
            )
        };
        key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name))
    });
    Ok(candidates.first().map(|route| (*route).clone()))
}

/// Turn a route into `freehand` global flags. A flag the caller already passed is left to the caller's value.
pub fn route_flags(route: &Route, passthrough: &[String]) -> Vec<String> {
    let has = |flag: &str| {
        passthrough
            .iter()
            .any(|arg| arg == flag || arg.starts_with(&format!("{flag}=")))
    };
    let mut out = Vec::new();
    for (flag, value) in [
        ("--provider", &route.provider),
        ("--api-base", &route.api_base),
        ("--api-key-env", &route.api_key_env),
        ("--model", &route.model),
    ] {
        if !value.is_empty() && !has(flag) {
            out.push(flag.to_string());
            out.push(value.clone());
        }
    }
    out
}

/// One-line description for `--doctor` / `--routes`.
pub fn describe(route: &Route, state: &RouterState, now: u64) -> String {
    let entry = state.routes.get(&route.name).cloned().unwrap_or_default();
    let mut line = format!(
        "{}  provider={} model={} base={} key_env={} priority={}",
        route.name,
        if route.provider.is_empty() {
            "(default)"
        } else {
            &route.provider
        },
        if route.model.is_empty() {
            "(default)"
        } else {
            &route.model
        },
        if route.api_base.is_empty() {
            "(default)"
        } else {
            &route.api_base
        },
        if route.api_key_env.is_empty() {
            "(none)"
        } else {
            &route.api_key_env
        },
        route.priority,
    );
    if entry.ok + entry.fail > 0 {
        line.push_str(&format!("  ok={} fail={}", entry.ok, entry.fail));
    }
    if !entry.last_error.is_empty() {
        line.push_str(&format!("  last={}", entry.last_error));
    }
    if let Some(budget) = route.daily_budget {
        line.push_str(&format!("  today={}/{}", state.calls_today(&route.name, now), budget));
    }
    if let Some(why) = unavailable(route, state, now) {
        line.push_str(&format!("  [{why}]"));
    }
    if today(now) == 0 {
        line.push_str("  [warn: clock is at epoch day 0]");
    }
    line
}

/// Every route that may serve a call right now, best first (the same ordering as [`pick`], without the default's
/// tie-break bonus counting as more than a tie-break). `allow` filters by session compatibility — the request-level
/// failover only mixes routes that speak the same transcript format.
pub fn ordered_available<F: Fn(&Route) -> bool>(
    extras: &Extras,
    state: &RouterState,
    now: u64,
    allow: F,
) -> Vec<Route> {
    let mut candidates: Vec<&Route> = extras
        .routes
        .iter()
        .filter(|route| allow(route) && unavailable(route, state, now).is_none())
        .collect();
    candidates.sort_by(|a, b| {
        let key = |route: &Route| {
            let entry = state.routes.get(&route.name).cloned().unwrap_or_default();
            let samples = entry.ok + entry.fail;
            let demoted = samples >= MIN_SAMPLES && (entry.ok as f64 / samples as f64) < DEMOTE_BELOW;
            let preferred = extras.default_route.as_deref() == Some(route.name.as_str());
            (
                demoted,
                route.priority,
                if preferred { 0 } else { 1 },
                std::cmp::Reverse((smoothed(entry.ok, entry.fail) * 1e6) as i64),
            )
        };
        key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name))
    });
    candidates.into_iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(name: &str, priority: i64) -> Route {
        Route {
            name: name.into(),
            provider: "openai-chat".into(),
            api_base: format!("http://{name}.test/v1"),
            api_key_env: format!("{}_KEY", name.to_uppercase()),
            model: format!("{name}-model"),
            priority,
            daily_budget: None,
            cooldown_s: 60,
        }
    }

    fn extras(routes: Vec<Route>) -> Extras {
        Extras {
            setup_version: 1,
            default_route: None,
            routes,
            approval: Default::default(),
        }
    }

    #[test]
    fn lower_priority_wins_and_ties_break_on_the_default_route_then_name() {
        let mut a = route("a", 5);
        let b = route("b", 1);
        a.priority = 5;
        let cfg = extras(vec![a, b]);
        let state = RouterState::default();
        assert_eq!(pick(&cfg, &state, None, 1_000).unwrap().unwrap().name, "b");
        let mut tie = extras(vec![route("z", 1), route("m", 1)]);
        tie.default_route = Some("z".into());
        assert_eq!(
            pick(&tie, &RouterState::default(), None, 1_000).unwrap().unwrap().name,
            "z"
        );
    }

    #[test]
    fn a_cooling_route_is_skipped_until_its_cooldown_passes() {
        let cfg = extras(vec![route("a", 1), route("b", 2)]);
        let mut state = RouterState::default();
        state.record(&cfg.routes[0], false, 1_000);
        assert_eq!(pick(&cfg, &state, None, 1_010).unwrap().unwrap().name, "b");
        assert_eq!(pick(&cfg, &state, None, 1_061).unwrap().unwrap().name, "a");
    }

    #[test]
    fn a_spent_daily_budget_is_skipped_and_resets_the_next_day() {
        let mut a = route("a", 1);
        a.daily_budget = Some(2);
        let cfg = extras(vec![a, route("b", 2)]);
        let mut state = RouterState::default();
        state.record(&cfg.routes[0], true, 1_000);
        state.record(&cfg.routes[0], true, 1_001);
        assert_eq!(pick(&cfg, &state, None, 1_002).unwrap().unwrap().name, "b");
        assert_eq!(pick(&cfg, &state, None, 1_000 + 86_400).unwrap().unwrap().name, "a");
    }

    #[test]
    fn a_route_below_forty_percent_after_five_samples_is_demoted_behind_a_worse_priority() {
        let mut a = route("a", 1);
        let mut b = route("b", 9);
        a.cooldown_s = 0;
        b.cooldown_s = 0;
        let cfg = extras(vec![a, b]);
        let mut state = RouterState::default();
        for i in 0..5 {
            state.record(&cfg.routes[0], i == 0, 1_000 + i);
        }
        // a: 1/5 = 20% < 40% after 5 samples -> b (0 samples, priority 9) is preferred.
        assert_eq!(pick(&cfg, &state, None, 2_000).unwrap().unwrap().name, "b");
    }

    #[test]
    fn an_explicit_route_is_used_even_when_cooling_and_unknown_names_are_errors() {
        let cfg = extras(vec![route("a", 1)]);
        let mut state = RouterState::default();
        state.record(&cfg.routes[0], false, 1_000);
        assert_eq!(pick(&cfg, &state, Some("a"), 1_010).unwrap().unwrap().name, "a");
        assert!(pick(&cfg, &state, Some("missing"), 1_010)
            .unwrap_err()
            .contains("no route named"));
    }

    #[test]
    fn route_flags_do_not_override_flags_the_caller_passed() {
        let r = route("a", 1);
        let flags = route_flags(&r, &["--model".into(), "mine".into()]);
        assert!(flags.contains(&"--provider".to_string()));
        assert!(!flags.iter().any(|f| f == "--model"), "caller model wins: {flags:?}");
        let flags = route_flags(&r, &["--api-base=http://mine".into()]);
        assert!(!flags.iter().any(|f| f == "--api-base"));
        let flags = route_flags(&r, &[]);
        assert_eq!(flags.len(), 8);
    }

    #[test]
    fn state_counters_roll_over_with_the_day_and_failures_set_cooldown() {
        let r = route("a", 1);
        let mut state = RouterState::default();
        state.record(&r, false, 86_400 + 5);
        let entry = state.routes.get("a").unwrap();
        assert_eq!((entry.calls_today, entry.ok, entry.fail), (1, 0, 1));
        assert_eq!(entry.cooldown_until, 86_400 + 65);
        state.record(&r, true, 2 * 86_400 + 1);
        let entry = state.routes.get("a").unwrap();
        assert_eq!((entry.calls_today, entry.ok, entry.fail), (1, 1, 1));
    }

    #[test]
    fn ordered_available_filters_by_api_and_skips_cooling_routes() {
        let cfg = extras(vec![route("a", 2), route("b", 1), route("c", 3)]);
        let mut state = RouterState::default();
        state.record(&cfg.routes[1], false, 1_000);
        let list = ordered_available(&cfg, &state, 1_010, |r| r.name != "a");
        assert_eq!(list.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), vec!["c"]);
        let list = ordered_available(&cfg, &state, 2_000, |_| true);
        assert_eq!(
            list.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["b", "a", "c"]
        );
    }

    #[test]
    fn describe_mentions_budget_and_unavailability() {
        let mut a = route("a", 1);
        a.daily_budget = Some(1);
        let mut state = RouterState::default();
        state.record(&a, false, 1_000);
        let line = describe(&a, &state, 1_010);
        assert!(line.contains("cooling down"), "{line}");
        assert!(line.contains("today=1/1"), "{line}");
        assert!(line.contains("ok=0 fail=1"), "{line}");
    }
}
