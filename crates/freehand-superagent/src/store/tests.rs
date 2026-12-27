//! Store unit tests: schema upgrade, idempotent row inserts, effect coalescing and reply/event ordering. Kept in
//! their own file so `store.rs` stays a readable catalogue of the SQL the single writer runs.

use super::*;

fn temp_db() -> (std::path::PathBuf, Store) {
    let dir = std::env::temp_dir().join(format!("fh-sa-store-{}-{}", std::process::id(), random_hex(3)));
    let path = dir.join("superagent.sqlite3");
    let store = Store::open(&path).unwrap();
    (dir, store)
}

#[test]
fn upgrades_a_v1_database_to_v2_and_round_trips_new_columns() {
    let dir = std::env::temp_dir().join(format!("fh-sa-store-upgrade-{}-{}", std::process::id(), random_hex(3)));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("superagent.sqlite3");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch("PRAGMA user_version=1;").unwrap();
    }
    let store = Store::open(&path).unwrap();
    let version: i64 = store
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let ticket = Ticket {
        id: "tk1".into(),
        title: "t".into(),
        state: TicketState::Open,
        short_name: "t-0001".into(),
        origin_trigger: None,
        batch: vec![],
        mandate: default_mandate(),
        follows: vec!["localfile:demo".into()],
        session_id: None,
        workdir: "/tmp/t".into(),
        created_at: 1.0,
        ended_at: None,
        ended_by: None,
        outcome: None,
        attention: Some(Attention {
            id: "at1".into(),
            question: "which branch?".into(),
            trigger_id: None,
        }),
        delivery: Some(DeliveryFailure {
            error: "worker did not start".into(),
            at: 2.0,
        }),
    };
    store.insert_ticket(&ticket);
    assert_eq!(store.get_ticket("tk1"), Some(ticket.clone()));
    store.save_ticket(&Ticket {
        attention: None,
        delivery: None,
        ..ticket.clone()
    });
    let saved = store.get_ticket("tk1").unwrap();
    assert!(saved.attention.is_none() && saved.delivery.is_none());
    let assignment = Assignment {
        id: "as1".into(),
        ticket_id: "tk1".into(),
        status: AssignmentStatus::Running,
        pid: Some(4242),
        pid_started: Some("133000000000000000".into()),
        pid_image: Some("freehand-rs.exe".into()),
        started_at: Some(1.0),
        ended_at: None,
        end_reason: None,
        delivered_at: Some(3.0),
    };
    store.insert_assignment(&assignment);
    let stored = store.get_assignment("as1").unwrap();
    assert_eq!(stored.delivered_at, Some(3.0));
    // The process identity survives a round trip: without it the executor would refuse to kill (R1/S-3).
    assert_eq!(stored.pid, Some(4242));
    assert_eq!(stored.pid_started.as_deref(), Some("133000000000000000"));
    assert_eq!(stored.pid_image.as_deref(), Some("freehand-rs.exe"));
    let input = Input {
        id: "in1".into(),
        ticket_id: "tk1".into(),
        assignment_id: None,
        kind: "trigger".into(),
        body: "bot note".into(),
        trigger_id: None,
        human: false,
        created_at: 1.0,
        delivered_at: None,
        read_at: None,
        held: true,
    };
    store.insert_input(&input);
    assert!(store.pending_inputs("tk1").is_empty(), "held inputs are not pending");
    store.release_held_inputs("tk1");
    assert_eq!(store.pending_inputs("tk1").len(), 1);
    let thread = ThreadRow {
        key: "localfile:demo".into(),
        source_id: "localfile".into(),
        kind: "localfile".into(),
        repo: String::new(),
        number: String::new(),
        title: "demo".into(),
        url: String::new(),
        meta: serde_json::json!({}),
        created_at: 1.0,
        updated_at: 5.0,
        last_at: 5.0,
    };
    store.upsert_thread(&thread);
    let loaded = store.get_thread("localfile:demo").unwrap();
    assert_eq!(loaded.last_at, 5.0);
    assert_eq!(loaded.title, "demo");
    let decision = Decision {
        id: "d1".into(),
        thread_key: None,
        trigger_ids: vec!["t1".into()],
        kind: "unavailable".into(),
        strength: Some(Strength::Inferred),
        reason: "评估不可用".into(),
        rules: vec![],
        policy_version: "v".into(),
        assessor: "model".into(),
        would_accept: false,
        at: 1.0,
        dismissed: false,
    };
    store.insert_decision(&decision);
    assert!(!store.get_decision("d1").unwrap().dismissed);
    let accepted = Decision {
        id: "d2".into(),
        kind: "accept".into(),
        ..decision.clone()
    };
    store.insert_decision(&accepted);
    assert!(
        store.dismiss_decision("d2").is_none(),
        "only unavailable decisions can be dismissed"
    );
    let dismissed = store.dismiss_decision("d1").unwrap();
    assert!(dismissed.dismissed);
    assert!(store.dismiss_decision("missing").is_none());
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opens_with_wal_and_schema_version() {
    let (dir, store) = temp_db();
    let journal: String = store
        .conn()
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(journal.to_lowercase(), "wal");
    let version: i64 = store
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    drop(store);
    // Re-open is idempotent.
    let again = Store::open(&dir.join("superagent.sqlite3")).unwrap();
    let version: i64 = again
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trigger_insert_is_idempotent_and_round_trips() {
    let (dir, store) = temp_db();
    let trigger = Trigger {
        id: "localfile:a".into(),
        source_id: "localfile".into(),
        thread_keys: vec!["localfile:demo".into()],
        kind: "request".into(),
        actor: "youngwa".into(),
        actor_kind: "human".into(),
        addressed: true,
        body: "fix it".into(),
        raw: serde_json::json!({"scope":"localfile"}),
        at: 10.0,
        received_at: 11.0,
        disposition: "new".into(),
    };
    assert!(store.insert_trigger_if_new(&trigger));
    assert!(!store.insert_trigger_if_new(&trigger));
    let got = store.get_trigger("localfile:a").unwrap();
    assert_eq!(got, trigger);
    assert_eq!(store.list_triggers(10).len(), 1);
    assert_eq!(store.recent_triggers_for_thread("localfile:demo", 5).len(), 1);
    store.set_source_state("localfile", &serde_json::json!({"cursor": 2}), 12.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn effects_coalesce_and_due_order_holds() {
    let (dir, store) = temp_db();
    let a = store.enqueue_effect("launch", "k1", &serde_json::json!({"x": 1}), 100.0);
    let b = store.enqueue_effect("launch", "k1", &serde_json::json!({"x": 2}), 200.0);
    assert_eq!(a, b);
    assert_eq!(store.get_effect(a).unwrap().payload["x"], 1);
    store.enqueue_effect("reply", "k2", &serde_json::json!({}), 50.0);
    let due = store.due_effects(150.0);
    assert_eq!(due.len(), 2);
    assert_eq!(due[0].kind, "launch");
    assert_eq!(due[1].kind, "reply");
    assert_eq!(store.due_effects(49.0).len(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reply_order_and_events_health_round_trip() {
    let (dir, store) = temp_db();
    let mk = |id: &str, at: f64| Reply {
        id: id.into(),
        ticket_id: "t1".into(),
        source_id: "localfile".into(),
        channel: "localfile:demo".into(),
        purpose: "result".into(),
        body: "b".into(),
        state: "queued".into(),
        attempts: 0,
        error: None,
        created_at: at,
        sent_at: None,
    };
    store.insert_reply(&mk("r1", 1.0));
    store.insert_reply(&mk("r2", 2.0));
    assert_eq!(store.oldest_pending_reply("t1").unwrap().id, "r1");
    let mut first = store.get_reply("r1").unwrap();
    first.state = "sent".into();
    first.sent_at = Some(3.0);
    store.save_reply(&first);
    assert_eq!(store.oldest_pending_reply("t1").unwrap().id, "r2");
    assert!(store.has_pending_result_reply("t1"));
    store.append_event(1.0, "ticket.created", Some("t1"), &serde_json::json!({"a": 1}));
    assert_eq!(store.list_events(10, 0).len(), 1);
    store.set_health("executor", "ok", "", 2.0);
    assert_eq!(store.health("executor").unwrap().0, "ok");
    store.set_health("executor", "warn", "stalled", 3.0);
    assert_eq!(store.health("executor").unwrap().1, "stalled");
    let _ = std::fs::remove_dir_all(&dir);
}
