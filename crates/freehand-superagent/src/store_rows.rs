//! Row mapping helpers for `store.rs`: column lists and JSON-column decoding. Split out so every production
//! source file stays under the repository's 1,000-line limit.

use rusqlite::Row;
use serde_json::Value;

use crate::model::*;

pub(crate) fn json_text<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

pub(crate) fn parse_json<T: serde::de::DeserializeOwned>(text: &str) -> T {
    serde_json::from_str(text).unwrap_or_else(|_| serde_json::from_str("null").expect("null parses for defaults"))
}

pub(crate) fn parse_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceRow {
    pub id: String,
    pub kind: String,
    pub enabled: bool,
    pub config: Value,
    pub state: Value,
    pub error: Option<String>,
    pub updated_at: f64,
}

pub(crate) fn row_source(row: &Row<'_>) -> rusqlite::Result<SourceRow> {
    let config: String = row.get(3)?;
    let state: String = row.get(4)?;
    Ok(SourceRow {
        id: row.get(0)?,
        kind: row.get(1)?,
        enabled: row.get::<_, i64>(2)? != 0,
        config: parse_value(&config),
        state: parse_value(&state),
        error: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

pub(crate) fn row_trigger(row: &Row<'_>) -> rusqlite::Result<Trigger> {
    let threads: String = row.get(2)?;
    let raw: String = row.get(8)?;
    Ok(Trigger {
        id: row.get(0)?,
        source_id: row.get(1)?,
        thread_keys: parse_json(&threads),
        kind: row.get(3)?,
        actor: row.get(4)?,
        actor_kind: row.get(5)?,
        addressed: row.get::<_, i64>(6)? != 0,
        body: row.get(7)?,
        raw: parse_value(&raw),
        at: row.get(9)?,
        received_at: row.get(10)?,
        disposition: row.get(11)?,
    })
}

pub(crate) const TRIGGER_COLS: &str =
    "id, source_id, thread_keys, kind, actor, actor_kind, addressed, body, raw, at, received_at, disposition";
pub(crate) const TICKET_COLS: &str = "id, title, state, short_name, origin_trigger, batch, mandate, follows, session_id, workdir, created_at, ended_at, ended_by, outcome, attention, delivery_error, delivery_at";
pub(crate) const ASSIGNMENT_COLS: &str =
    "id, ticket_id, status, pid, pid_started, pid_image, started_at, ended_at, end_reason, delivered_at";
pub(crate) const REPORT_COLS: &str =
    "id, ticket_id, assignment_id, status, summary, question, at, source, conflict, alt_status";
pub(crate) const INPUT_COLS: &str =
    "id, ticket_id, assignment_id, kind, body, trigger_id, human, created_at, delivered_at, read_at, held";
pub(crate) const DECISION_COLS: &str =
    "id, thread_key, trigger_ids, kind, strength, reason, rules, policy_version, assessor, would_accept, at, dismissed";
pub(crate) const EFFECT_COLS: &str = "id, kind, key, payload, attempts, due_at, last_error, state";
pub(crate) const REPLY_COLS: &str =
    "id, ticket_id, source_id, channel, purpose, body, state, attempts, error, created_at, sent_at";

pub(crate) fn default_mandate() -> Mandate {
    Mandate {
        policy_version: String::new(),
        strength: Strength::None,
        scope: Vec::new(),
        rules: Vec::new(),
        sender: String::new(),
        source: String::new(),
        scope_row: String::new(),
        basis: String::new(),
    }
}

pub(crate) fn row_ticket(row: &Row<'_>) -> rusqlite::Result<Ticket> {
    let state: String = row.get(2)?;
    let batch: String = row.get(5)?;
    let mandate: String = row.get(6)?;
    let follows: String = row.get(7)?;
    Ok(Ticket {
        id: row.get(0)?,
        title: row.get(1)?,
        state: TicketState::parse(&state).unwrap_or(TicketState::Open),
        short_name: row.get(3)?,
        origin_trigger: row.get(4)?,
        batch: parse_json(&batch),
        mandate: serde_json::from_str(&mandate).unwrap_or_else(|_| default_mandate()),
        follows: parse_json(&follows),
        session_id: row.get(8)?,
        workdir: row.get(9)?,
        created_at: row.get(10)?,
        ended_at: row.get(11)?,
        ended_by: row.get(12)?,
        outcome: row.get(13)?,
        attention: {
            let text: Option<String> = row.get(14)?;
            text.as_deref().and_then(|value| serde_json::from_str(value).ok())
        },
        delivery: {
            let error: Option<String> = row.get(15)?;
            let at: Option<f64> = row.get(16)?;
            error.map(|error| DeliveryFailure {
                error,
                at: at.unwrap_or(0.0),
            })
        },
    })
}

pub(crate) fn row_assignment(row: &Row<'_>) -> rusqlite::Result<Assignment> {
    let status: String = row.get(2)?;
    Ok(Assignment {
        id: row.get(0)?,
        ticket_id: row.get(1)?,
        status: AssignmentStatus::parse(&status).unwrap_or(AssignmentStatus::Ended),
        pid: row.get::<_, Option<i64>>(3)?.map(|value| value as u32),
        pid_started: row.get(4)?,
        pid_image: row.get(5)?,
        started_at: row.get(6)?,
        ended_at: row.get(7)?,
        end_reason: row.get(8)?,
        delivered_at: row.get(9)?,
    })
}

pub(crate) fn row_report(row: &Row<'_>) -> rusqlite::Result<Report> {
    let status: String = row.get(3)?;
    Ok(Report {
        id: row.get(0)?,
        ticket_id: row.get(1)?,
        assignment_id: row.get(2)?,
        status: ReportStatus::parse(&status).unwrap_or(ReportStatus::Failed),
        summary: row.get(4)?,
        question: row.get(5)?,
        at: row.get(6)?,
        source: row.get(7)?,
        conflict: row.get::<_, i64>(8)? != 0,
        alt_status: row.get(9)?,
    })
}

pub(crate) fn row_input(row: &Row<'_>) -> rusqlite::Result<Input> {
    Ok(Input {
        id: row.get(0)?,
        ticket_id: row.get(1)?,
        assignment_id: row.get(2)?,
        kind: row.get(3)?,
        body: row.get(4)?,
        trigger_id: row.get(5)?,
        human: row.get::<_, i64>(6)? != 0,
        created_at: row.get(7)?,
        delivered_at: row.get(8)?,
        read_at: row.get(9)?,
        held: row.get::<_, i64>(10)? != 0,
    })
}

pub(crate) fn row_decision(row: &Row<'_>) -> rusqlite::Result<Decision> {
    let trigger_ids: String = row.get(2)?;
    let strength: Option<String> = row.get(4)?;
    let rules: String = row.get(6)?;
    Ok(Decision {
        id: row.get(0)?,
        thread_key: row.get(1)?,
        trigger_ids: parse_json(&trigger_ids),
        kind: row.get(3)?,
        strength: strength.as_deref().and_then(Strength::parse),
        reason: row.get(5)?,
        rules: parse_json(&rules),
        policy_version: row.get(7)?,
        assessor: row.get(8)?,
        would_accept: row.get::<_, i64>(9)? != 0,
        at: row.get(10)?,
        dismissed: row.get::<_, i64>(11)? != 0,
    })
}

pub(crate) fn row_effect(row: &Row<'_>) -> rusqlite::Result<Effect> {
    let payload: String = row.get(3)?;
    Ok(Effect {
        id: row.get(0)?,
        kind: row.get(1)?,
        key: row.get(2)?,
        payload: parse_value(&payload),
        attempts: row.get::<_, i64>(4)? as u32,
        due_at: row.get(5)?,
        last_error: row.get(6)?,
        state: row.get(7)?,
    })
}

pub(crate) fn row_reply(row: &Row<'_>) -> rusqlite::Result<Reply> {
    Ok(Reply {
        id: row.get(0)?,
        ticket_id: row.get(1)?,
        source_id: row.get(2)?,
        channel: row.get(3)?,
        purpose: row.get(4)?,
        body: row.get(5)?,
        state: row.get(6)?,
        attempts: row.get::<_, i64>(7)? as u32,
        error: row.get(8)?,
        created_at: row.get(9)?,
        sent_at: row.get(10)?,
    })
}
