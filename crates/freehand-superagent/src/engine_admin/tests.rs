//! Administration unit tests: restart recovery reconciles settled Assignments and restarts interrupted ones.
//! Kept in their own file so `engine_admin.rs` stays under the 1,000-line ceiling (IT-13).

use super::*;
use crate::config::SuperAgentConfig;

fn sample_ticket(id: &str) -> Ticket {
    Ticket {
        id: id.into(),
        title: format!("工单 {id}"),
        state: TicketState::Open,
        short_name: format!("{id}-0000"),
        origin_trigger: None,
        batch: vec![],
        mandate: Mandate {
            policy_version: String::new(),
            strength: Strength::Explicit,
            scope: vec!["localfile:demo".into()],
            rules: vec![],
            sender: "youngwa".into(),
            source: "localfile".into(),
            scope_row: "localfile".into(),
            basis: "addressed".into(),
        },
        follows: vec!["localfile:demo".into()],
        session_id: None,
        workdir: "/tmp/demo".into(),
        created_at: 1.0,
        ended_at: None,
        ended_by: None,
        outcome: None,
        attention: None,
        delivery: None,
    }
}

fn sample_assignment(id: &str, ticket_id: &str, delivered_at: f64) -> Assignment {
    Assignment {
        id: id.into(),
        ticket_id: ticket_id.into(),
        status: AssignmentStatus::Running,
        pid: None,
        started_at: Some(delivered_at - 1.0),
        ended_at: None,
        end_reason: None,
        delivered_at: Some(delivered_at),
        pid_started: None,
        pid_image: None,
    }
}

fn sample_report(id: &str, ticket_id: &str, assignment_id: &str, status: ReportStatus, at: f64) -> Report {
    Report {
        id: id.into(),
        ticket_id: ticket_id.into(),
        assignment_id: assignment_id.into(),
        status,
        summary: "s".into(),
        question: None,
        at,
        source: "sidecar".into(),
        conflict: false,
        alt_status: None,
    }
}

fn sample_input(id: &str, ticket_id: &str) -> Input {
    Input {
        id: id.into(),
        ticket_id: ticket_id.into(),
        assignment_id: None,
        kind: "trigger".into(),
        body: "hello".into(),
        trigger_id: None,
        human: true,
        created_at: 25.0,
        delivered_at: None,
        read_at: None,
        held: false,
    }
}

#[test]
fn recover_distinguishes_settled_assignments_from_interrupted_ones() {
    let dir = std::env::temp_dir().join(format!("fh-sa-recover-{}-{}", std::process::id(), new_id("t")));
    let engine = Engine::open(&dir, SuperAgentConfig::default(), 1.0).unwrap();
    {
        let store = engine.raw_store();
        for id in ["tka", "tkb", "tkc"] {
            store.insert_ticket(&sample_ticket(id));
        }
        // tka: settled (waiting report, delivered before the report) with an undelivered Input.
        store.insert_assignment(&sample_assignment("a1", "tka", 10.0));
        store.insert_report(&sample_report("r1", "tka", "a1", ReportStatus::Waiting, 20.0));
        store.insert_input(&sample_input("ia1", "tka"));
        // tkb: delivered after the report -> busy -> restarted with the recovery note.
        store.insert_assignment(&sample_assignment("b1", "tkb", 30.0));
        store.insert_report(&sample_report("r2", "tkb", "b1", ReportStatus::Waiting, 20.0));
        // tkc: settled with nothing left to deliver -> no restart and no new Assignment.
        store.insert_assignment(&sample_assignment("c1", "tkc", 10.0));
        store.insert_report(&sample_report("r3", "tkc", "c1", ReportStatus::Ready, 20.0));
    }
    let count = engine.recover(30.0).unwrap();
    assert_eq!(count, 3);
    let store = engine.raw_store();
    assert_eq!(
        store.get_assignment("a1").unwrap().end_reason.as_deref(),
        Some("host_settled")
    );
    assert_eq!(
        store.get_assignment("b1").unwrap().end_reason.as_deref(),
        Some("host_restarted")
    );
    assert_eq!(
        store.get_assignment("c1").unwrap().end_reason.as_deref(),
        Some("host_settled")
    );
    let a_assignments = store.list_assignments("tka");
    assert_eq!(a_assignments.len(), 2);
    assert_eq!(a_assignments[1].status, AssignmentStatus::Pending);
    assert!(store.list_inputs("tka").iter().all(|input| input.kind != "recovery"));
    assert_eq!(store.pending_inputs("tka").len(), 1);
    let b_assignments = store.list_assignments("tkb");
    assert_eq!(b_assignments.len(), 2);
    assert_eq!(b_assignments[1].status, AssignmentStatus::Pending);
    let b_pending = store.pending_inputs("tkb");
    assert_eq!(b_pending.first().map(|input| input.kind.as_str()), Some("recovery"));
    assert_eq!(store.list_assignments("tkc").len(), 1);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
