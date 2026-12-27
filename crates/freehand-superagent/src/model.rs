//! Pure domain types for the SuperAgent layer (`docs/SuperAgent 接入 FreeHand-rs 设计方案.md` §3.2, §6.2, §8.2).
//!
//! Nothing in this module performs I/O. Types mirror the prototype's domain language (Trigger / Thread / Decision /
//! Ticket / Mandate / Assignment / Report). The policy engine (`policy.rs`), the store and the state writer
//! (`engine.rs`) share these definitions.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Report summary cap (32 KiB, §3.1).
pub const SUMMARY_MAX_BYTES: usize = 32 * 1024;
/// Trigger raw body cap (256 KiB, §3.1).
pub const RAW_MAX_BYTES: usize = 256 * 1024;
/// Report statuses the Worker may report (§6.2).
pub const REPORT_STATUSES: &[&str] = &["progress", "waiting", "ready", "blocked", "failed", "dropped"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Strength {
    Explicit,
    Inferred,
    None,
}

impl Strength {
    pub fn as_str(self) -> &'static str {
        match self {
            Strength::Explicit => "explicit",
            Strength::Inferred => "inferred",
            Strength::None => "none",
        }
    }
    pub fn parse(text: &str) -> Option<Strength> {
        match text {
            "explicit" => Some(Strength::Explicit),
            "inferred" => Some(Strength::Inferred),
            "none" => Some(Strength::None),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AcceptMode {
    Off,
    Observe,
    Auto,
}

impl AcceptMode {
    pub fn as_str(self) -> &'static str {
        match self {
            AcceptMode::Off => "off",
            AcceptMode::Observe => "observe",
            AcceptMode::Auto => "auto",
        }
    }
    pub fn parse(text: &str) -> Option<AcceptMode> {
        match text {
            "off" => Some(AcceptMode::Off),
            "observe" => Some(AcceptMode::Observe),
            "auto" => Some(AcceptMode::Auto),
            _ => None,
        }
    }
}

/// Ticket lifecycle state (§3.2: open/ended; not tied to an Executor session).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TicketState {
    Open,
    Ended,
}

impl TicketState {
    pub fn as_str(self) -> &'static str {
        match self {
            TicketState::Open => "open",
            TicketState::Ended => "ended",
        }
    }
    pub fn parse(text: &str) -> Option<TicketState> {
        match text {
            "open" => Some(TicketState::Open),
            "ended" => Some(TicketState::Ended),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssignmentStatus {
    Pending,
    Running,
    Ended,
}

impl AssignmentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            AssignmentStatus::Pending => "pending",
            AssignmentStatus::Running => "running",
            AssignmentStatus::Ended => "ended",
        }
    }
    pub fn parse(text: &str) -> Option<AssignmentStatus> {
        match text {
            "pending" => Some(AssignmentStatus::Pending),
            "running" => Some(AssignmentStatus::Running),
            "ended" => Some(AssignmentStatus::Ended),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportStatus {
    Progress,
    Waiting,
    Ready,
    Blocked,
    Failed,
    Dropped,
}

impl ReportStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ReportStatus::Progress => "progress",
            ReportStatus::Waiting => "waiting",
            ReportStatus::Ready => "ready",
            ReportStatus::Blocked => "blocked",
            ReportStatus::Failed => "failed",
            ReportStatus::Dropped => "dropped",
        }
    }
    pub fn parse(text: &str) -> Option<ReportStatus> {
        match text {
            "progress" => Some(ReportStatus::Progress),
            "waiting" => Some(ReportStatus::Waiting),
            "ready" => Some(ReportStatus::Ready),
            "blocked" => Some(ReportStatus::Blocked),
            "failed" => Some(ReportStatus::Failed),
            "dropped" => Some(ReportStatus::Dropped),
            _ => None,
        }
    }
}

/// One parsed `superagent-report` payload (sidecar file and summary block use the same shape).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportPayload {
    pub status: ReportStatus,
    pub summary: String,
    #[serde(default)]
    pub question: Option<String>,
    #[serde(default)]
    pub handback: bool,
}

impl ReportPayload {
    /// The contract line printed into the Worker prompt (§6.2); the same JSON is written to the sidecar file.
    pub fn contract_json(&self) -> String {
        json!({
            "status": self.status.as_str(),
            "summary": truncate_utf8(&self.summary, SUMMARY_MAX_BYTES),
            "question": self.question,
            "handback": self.handback,
        })
        .to_string()
    }
}

/// Truncate to at most `limit` bytes without splitting a UTF-8 scalar.
pub fn truncate_utf8(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Canonical JSON: object keys sorted recursively, no insignificant whitespace. Policy version hashes this.
pub fn canonical_json(value: &Value) -> String {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut ordered = BTreeMap::new();
                for (key, item) in map {
                    ordered.insert(key.clone(), sorted(item));
                }
                let mut out = serde_json::Map::new();
                for (key, item) in ordered {
                    out.insert(key, item);
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_string(&sorted(value)).unwrap_or_else(|_| "null".to_string())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Random lowercase hex (token / id material).
pub fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut buffer = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buffer);
    buffer.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `slug(title)` for the Ticket work directory: ASCII lowercase alnum and dash, at most 24 chars.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 24 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "ticket".to_string()
    } else {
        trimmed
    }
}

/// `short_name` = slug + 4 random hex chars (the work directory and branch name).
pub fn short_name(title: &str) -> String {
    format!("{}-{}", slug(title), random_hex(2))
}

pub fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", random_hex(6))
}

/// First non-empty line of `body`, used when a Source gives no title.
pub fn title_from_body(body: &str) -> String {
    body.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| truncate_utf8(line, 80))
        .unwrap_or_else(|| "untitled request".to_string())
}

/// Validate and normalise one report JSON value. `Err` describes which contract rule was broken.
pub fn parse_report_value(value: &Value) -> Result<ReportPayload, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "report is not a JSON object".to_string())?;
    let status_text = object
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| "report.status is missing or not a string".to_string())?;
    let status = ReportStatus::parse(status_text).ok_or_else(|| {
        format!(
            "report.status `{status_text}` is not one of {}",
            REPORT_STATUSES.join("|")
        )
    })?;
    let summary = object
        .get("summary")
        .and_then(Value::as_str)
        .ok_or_else(|| "report.summary is missing or not a string".to_string())?;
    let question = match object.get("question") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.is_empty() => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => return Err("report.question is not a string or null".to_string()),
    };
    if question.is_some() && !matches!(status, ReportStatus::Blocked | ReportStatus::Waiting) {
        return Err("report.question is only allowed for blocked or waiting".to_string());
    }
    let handback = match object.get("handback") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("report.handback is not a boolean".to_string()),
    };
    Ok(ReportPayload {
        status,
        summary: truncate_utf8(summary, SUMMARY_MAX_BYTES),
        question,
        handback,
    })
}

/// Parse a sidecar file's text (one report JSON document, no fences or comments).
pub fn parse_report_text(text: &str) -> Result<ReportPayload, String> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    let value: Value = serde_json::from_str(trimmed).map_err(|error| format!("report JSON: {error}"))?;
    parse_report_value(&value)
}

/// Find the last ```superagent-report fenced block in `summary` and take its last JSON line (§6.2).
pub fn extract_summary_block(summary: &str) -> Option<Result<ReportPayload, String>> {
    let lines: Vec<&str> = summary.lines().collect();
    let mut index = 0usize;
    let mut last: Option<Vec<&str>> = None;
    let mut current: Option<Vec<&str>> = None;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if trimmed.starts_with("```superagent-report") {
            current = Some(Vec::new());
            index += 1;
            continue;
        }
        if current.is_some() && trimmed.starts_with("```") {
            last = current.take();
            index += 1;
            continue;
        }
        if let Some(block) = current.as_mut() {
            block.push(lines[index]);
        }
        index += 1;
    }
    if let Some(block) = current {
        last = Some(block);
    }
    let block = last?;
    let line = block.iter().rev().find(|line| !line.trim().is_empty())?;
    Some(
        serde_json::from_str::<Value>(line.trim())
            .map_err(|e| format!("summary block JSON: {e}"))
            .and_then(|v| parse_report_value(&v)),
    )
}

/// How the two report sources resolved (§6.2 table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportResolution {
    pub payload: Option<ReportPayload>,
    /// `sidecar`, `block`, or `none`.
    pub source: &'static str,
    pub conflict: bool,
    pub alt_status: Option<String>,
    /// `ok`, `warn`, or `error` for the `health(report)` entry.
    pub health: &'static str,
    pub detail: String,
}

/// Apply the sidecar-first table from §6.2. Both `Err` strings are diagnostics only.
pub fn resolve_report(
    sidecar: Option<Result<ReportPayload, String>>,
    block: Option<Result<ReportPayload, String>>,
) -> ReportResolution {
    let sidecar_ok = sidecar.as_ref().and_then(|r| r.as_ref().ok()).cloned();
    let sidecar_err = sidecar.and_then(|r| r.err());
    let block_ok = block.as_ref().and_then(|r| r.as_ref().ok()).cloned();
    let block_err = block.and_then(|r| r.err());
    match (sidecar_ok, block_ok) {
        (Some(side), Some(blk)) => {
            if side == blk {
                ReportResolution {
                    payload: Some(side),
                    source: "sidecar",
                    conflict: false,
                    alt_status: None,
                    health: "ok",
                    detail: "sidecar and summary block agree".to_string(),
                }
            } else {
                ReportResolution {
                    alt_status: Some(blk.status.as_str().to_string()),
                    payload: Some(side),
                    source: "sidecar",
                    conflict: true,
                    health: "warn",
                    detail: "sidecar and summary block differ; sidecar wins".to_string(),
                }
            }
        }
        (Some(side), None) => ReportResolution {
            payload: Some(side),
            source: "sidecar",
            conflict: false,
            alt_status: None,
            health: "warn",
            detail: if block_err.is_some() {
                "sidecar valid, summary block invalid".to_string()
            } else {
                "sidecar valid, summary block missing".to_string()
            },
        },
        (None, Some(blk)) => ReportResolution {
            payload: Some(blk),
            source: "block",
            conflict: false,
            alt_status: None,
            health: "warn",
            detail: if sidecar_err.is_some() {
                "summary block valid, sidecar invalid".to_string()
            } else {
                "summary block valid, sidecar missing".to_string()
            },
        },
        (None, None) => ReportResolution {
            payload: None,
            source: "none",
            conflict: false,
            alt_status: None,
            health: "error",
            detail: format!(
                "no usable report (sidecar: {}; summary block: {})",
                sidecar_err.as_deref().unwrap_or("missing"),
                block_err.as_deref().unwrap_or("missing")
            ),
        },
    }
}

/// One Trigger row (`triggers` table). `id` is the Source-native id, making re-delivery idempotent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trigger {
    pub id: String,
    pub source_id: String,
    pub thread_keys: Vec<String>,
    pub kind: String,
    pub actor: String,
    /// human | bot | ci
    pub actor_kind: String,
    pub addressed: bool,
    pub body: String,
    pub raw: Value,
    pub at: f64,
    pub received_at: f64,
    pub disposition: String,
}

impl Trigger {
    /// The admission/receive scope: issues | pulls | comments | ci | localfile.
    pub fn scope(&self) -> String {
        if let Some(scope) = self.raw.get("scope").and_then(Value::as_str) {
            return scope.to_string();
        }
        match self.kind.as_str() {
            "issue" | "request" => {
                if self.source_id.starts_with("localfile") {
                    "localfile".to_string()
                } else {
                    "issues".to_string()
                }
            }
            "pull" | "pr" => "pulls".to_string(),
            "ci" => "ci".to_string(),
            "comment" | "review" => {
                if self.source_id.starts_with("localfile") {
                    "localfile".to_string()
                } else {
                    "comments".to_string()
                }
            }
            _ => self.kind.clone(),
        }
    }
    pub fn is_human(&self) -> bool {
        self.actor_kind == "human"
    }
}

/// One `threads` row. Thread key is `github:<owner/repo>#<n>` or `localfile:<thread>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadRow {
    pub key: String,
    pub source_id: String,
    pub kind: String,
    pub repo: String,
    pub number: String,
    pub title: String,
    pub url: String,
    pub meta: Value,
    pub created_at: f64,
    pub updated_at: f64,
    /// Last time a Trigger reached this Thread (prototype 003 Threads; drives ordering and panel display).
    pub last_at: f64,
}

/// Split a Thread key into repository and number for the threads row (github:owner/repo#12).
pub fn split_thread_key(key: &str) -> (String, String) {
    let Some(rest) = key.strip_prefix("github:") else {
        return (String::new(), String::new());
    };
    match rest.rsplit_once('#') {
        Some((repo, number)) => (repo.to_string(), number.to_string()),
        None => (rest.to_string(), String::new()),
    }
}

/// Open question for a person, carried by a blocked/waiting Report (prototype 003 Attention).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attention {
    pub id: String,
    pub question: String,
    pub trigger_id: Option<String>,
}

/// The latest failed delivery of an Input to the Ticket's Worker, until a delivery succeeds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeliveryFailure {
    pub error: String,
    pub at: f64,
}

/// Immutable Mandate carried by every Ticket (created only by Eval's accept).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mandate {
    pub policy_version: String,
    pub strength: Strength,
    /// Thread keys the mandate's scope covers.
    pub scope: Vec<String>,
    pub rules: Vec<String>,
    pub sender: String,
    pub source: String,
    pub scope_row: String,
    /// addressed | followup | admission | bot | resume
    pub basis: String,
}

/// One Ticket row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    pub id: String,
    pub title: String,
    pub state: TicketState,
    pub short_name: String,
    pub origin_trigger: Option<String>,
    pub batch: Vec<String>,
    pub mandate: Mandate,
    pub follows: Vec<String>,
    pub session_id: Option<String>,
    pub workdir: String,
    pub created_at: f64,
    pub ended_at: Option<f64>,
    pub ended_by: Option<String>,
    pub outcome: Option<String>,
    /// Open question waiting for a person; cleared by a ready report, a question-less report or the Ticket's end.
    pub attention: Option<Attention>,
    /// Input delivery failure shown as person/delivery until a later delivery succeeds.
    pub delivery: Option<DeliveryFailure>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Assignment {
    pub id: String,
    pub ticket_id: String,
    pub status: AssignmentStatus,
    pub pid: Option<u32>,
    /// Creation marker of the process named by `pid`, recorded when this daemon spawned it (review R1/S-3).
    /// `None` for rows written before the column existed: the executor then only accepts a known FreeHand
    /// image before killing anything.
    pub pid_started: Option<String>,
    /// Executable file name of the process named by `pid` (see `pid_started`).
    pub pid_image: Option<String>,
    pub started_at: Option<f64>,
    pub ended_at: Option<f64>,
    pub end_reason: Option<String>,
    /// When the Assignment's Inputs were handed to the Worker (prototype 003 Assignment deliveredAt).
    pub delivered_at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub id: String,
    pub ticket_id: String,
    pub assignment_id: String,
    pub status: ReportStatus,
    pub summary: String,
    pub question: Option<String>,
    pub at: f64,
    pub source: String,
    pub conflict: bool,
    pub alt_status: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub id: String,
    pub ticket_id: String,
    pub assignment_id: Option<String>,
    pub kind: String,
    pub body: String,
    pub trigger_id: Option<String>,
    pub human: bool,
    pub created_at: f64,
    pub delivered_at: Option<f64>,
    pub read_at: Option<f64>,
    /// Held back while the Ticket waits for a person: recorded, but not delivered (prototype Tickets.addInput).
    pub held: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub id: String,
    pub thread_key: Option<String>,
    pub trigger_ids: Vec<String>,
    pub kind: String,
    pub strength: Option<Strength>,
    pub reason: String,
    pub rules: Vec<String>,
    pub policy_version: String,
    pub assessor: String,
    pub would_accept: bool,
    pub at: f64,
    /// An unavailable Decision a person marked as handled in the panel (prototype Decision.dismissed).
    pub dismissed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    pub id: i64,
    pub kind: String,
    pub key: String,
    pub payload: Value,
    pub attempts: u32,
    pub due_at: f64,
    pub last_error: Option<String>,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub id: String,
    pub ticket_id: String,
    pub source_id: String,
    pub channel: String,
    pub purpose: String,
    pub body: String,
    pub state: String,
    pub attempts: u32,
    pub error: Option<String>,
    pub created_at: f64,
    pub sent_at: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TicketStage {
    PersonDelivery,
    PersonAnswer,
    PersonReview,
    PersonBlocked,
    PersonFailed,
    WorkingQueued,
    Idle,
    Working,
    Ended,
}

impl TicketStage {
    pub fn as_str(self) -> &'static str {
        match self {
            TicketStage::PersonDelivery => "person/delivery",
            TicketStage::PersonAnswer => "person/answer",
            TicketStage::PersonReview => "person/review",
            TicketStage::PersonBlocked => "person/blocked",
            TicketStage::PersonFailed => "person/failed",
            TicketStage::WorkingQueued => "working/queued",
            TicketStage::Idle => "idle",
            TicketStage::Working => "working",
            TicketStage::Ended => "ended",
        }
    }
    /// Whether the stage asks for a person's attention (the panel's first question, §8.2).
    pub fn needs_person(self) -> bool {
        matches!(
            self,
            TicketStage::PersonDelivery
                | TicketStage::PersonAnswer
                | TicketStage::PersonReview
                | TicketStage::PersonBlocked
                | TicketStage::PersonFailed
        )
    }
}

/// Inputs to the deterministic stage derivation, assembled from the Ticket rows by the store
/// (prototype core/stage.ts order table).
#[derive(Debug, Clone, Default)]
pub struct StageInputs {
    /// The report of the latest Assignment, when that Assignment produced one.
    pub latest_report: Option<ReportStatus>,
    /// The Ticket has at least one Assignment.
    pub has_assignment: bool,
    /// The latest Assignment is still pending its launch.
    pub latest_pending: bool,
    /// The latest Assignment has ended.
    pub latest_ended: bool,
    /// The latest Assignment is running.
    pub running: bool,
    /// blocked/failed latest report with no person Trigger since (prototype waitsForPerson).
    pub waits_for_person: bool,
}

/// Whether a Ticket waits for a person: its latest Assignment reported blocked or failed and no person
/// Trigger Input arrived after that report. A person message, a retry (a new Assignment) or a later
/// report lifts it (prototype core/model.ts waitsForPerson).
pub fn waits_for_person(latest_report: Option<(ReportStatus, f64)>, latest_human_trigger_at: Option<f64>) -> bool {
    let Some((status, at)) = latest_report else {
        return false;
    };
    if !matches!(status, ReportStatus::Blocked | ReportStatus::Failed) {
        return false;
    }
    !matches!(latest_human_trigger_at, Some(human_at) if human_at > at)
}

/// Retry is offered only for an open Ticket stalled on a blocked/failed report without a newer human
/// follow-up, or whose Input delivery failed (prototype core/stage.ts canRetry).
pub fn can_retry(ticket: &Ticket, waits_for_person: bool) -> bool {
    ticket.state != TicketState::Ended && (waits_for_person || ticket.delivery.is_some())
}

/// Derive the Ticket stage. Rules follow prototype core/stage.ts in order; the first matching row wins.
pub fn ticket_stage(ticket: &Ticket, inputs: &StageInputs) -> TicketStage {
    if ticket.state == TicketState::Ended {
        return TicketStage::Ended;
    }
    if ticket.delivery.is_some() {
        return TicketStage::PersonDelivery;
    }
    if ticket.attention.is_some() {
        return TicketStage::PersonAnswer;
    }
    match inputs.latest_report {
        Some(ReportStatus::Ready) => return TicketStage::PersonReview,
        Some(ReportStatus::Blocked) if inputs.waits_for_person => return TicketStage::PersonBlocked,
        Some(ReportStatus::Failed) if inputs.waits_for_person => return TicketStage::PersonFailed,
        _ => {}
    }
    if !inputs.has_assignment || inputs.latest_pending {
        return TicketStage::WorkingQueued;
    }
    if inputs.latest_report == Some(ReportStatus::Waiting) || inputs.latest_ended {
        return TicketStage::Idle;
    }
    TicketStage::Working
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(status: &str, summary: &str) -> ReportPayload {
        ReportPayload {
            status: ReportStatus::parse(status).unwrap(),
            summary: summary.to_string(),
            question: None,
            handback: false,
        }
    }

    #[test]
    fn report_contract_validates_status_question_and_summary() {
        let ok = json!({"status":"blocked","summary":"need input","question":"which branch?","handback":false});
        assert_eq!(parse_report_value(&ok).unwrap().status, ReportStatus::Blocked);
        assert!(parse_report_value(&json!({"status":"working","summary":"x"})).is_err());
        assert!(parse_report_value(&json!({"status":"ready","summary":"x","question":"why?"})).is_err());
        assert!(parse_report_value(&json!({"status":"ready","summary":123})).is_err());
        assert!(
            !parse_report_value(&json!({"status":"ready","summary":"ok"}))
                .unwrap()
                .handback
        );
    }

    #[test]
    fn summary_block_takes_the_last_block_and_last_line() {
        let summary = "hi\n```superagent-report\n{\"status\":\"progress\",\"summary\":\"old\"}\n```\nmid\n```superagent-report\n{\"status\":\"ready\",\"summary\":\"new\"}\n```\nbye";
        let parsed = extract_summary_block(summary).unwrap().unwrap();
        assert_eq!(parsed.status, ReportStatus::Ready);
        assert_eq!(parsed.summary, "new");
        assert!(extract_summary_block("no block").is_none());
        let open = "x\n```superagent-report\n{\"status\":\"ready\",\"summary\":\"pending\"}\n";
        assert_eq!(extract_summary_block(open).unwrap().unwrap().summary, "pending");
    }

    #[test]
    fn report_resolution_table_matches_section_6_2() {
        let side = payload("ready", "side");
        let other = payload("failed", "block");
        let same = resolve_report(Some(Ok(side.clone())), Some(Ok(side.clone())));
        assert_eq!((same.source, same.health, same.conflict), ("sidecar", "ok", false));
        let conflict = resolve_report(Some(Ok(side.clone())), Some(Ok(other.clone())));
        assert_eq!(conflict.payload.unwrap().summary, "side");
        assert!(conflict.conflict);
        assert_eq!(conflict.alt_status.as_deref(), Some("failed"));
        assert_eq!(conflict.health, "warn");
        let only_side = resolve_report(Some(Ok(side)), None);
        assert_eq!((only_side.source, only_side.health), ("sidecar", "warn"));
        let only_block = resolve_report(Some(Err("bad".into())), Some(Ok(other)));
        assert_eq!(only_block.source, "block");
        assert_eq!(only_block.payload.unwrap().summary, "block");
        assert_eq!(only_block.health, "warn");
        let none = resolve_report(Some(Err("bad".into())), Some(Err("bad2".into())));
        assert!(none.payload.is_none());
        assert_eq!(none.health, "error");
        assert!(none.detail.contains("bad") && none.detail.contains("bad2"));
    }

    fn sample_ticket() -> Ticket {
        Ticket {
            id: "t1".into(),
            title: "x".into(),
            state: TicketState::Open,
            short_name: "x-0000".into(),
            origin_trigger: Some("tr".into()),
            batch: vec!["tr".into()],
            mandate: Mandate {
                policy_version: "v".into(),
                strength: Strength::Explicit,
                scope: vec!["localfile:demo".into()],
                rules: vec![],
                sender: "a".into(),
                source: "localfile".into(),
                scope_row: "localfile".into(),
                basis: "addressed".into(),
            },
            follows: vec![],
            session_id: None,
            workdir: "/tmp/x".into(),
            created_at: 1.0,
            ended_at: None,
            ended_by: None,
            outcome: None,
            attention: None,
            delivery: None,
        }
    }

    #[test]
    fn stage_follows_prototype_order_and_first_match_wins() {
        let mut ticket = sample_ticket();
        assert_eq!(
            ticket_stage(&ticket, &StageInputs::default()),
            TicketStage::WorkingQueued
        );
        let running = StageInputs {
            has_assignment: true,
            running: true,
            ..Default::default()
        };
        assert_eq!(ticket_stage(&ticket, &running), TicketStage::Working);
        let waiting = StageInputs {
            has_assignment: true,
            latest_ended: true,
            latest_report: Some(ReportStatus::Waiting),
            ..Default::default()
        };
        assert_eq!(ticket_stage(&ticket, &waiting), TicketStage::Idle);
        let blocked_waiting = StageInputs {
            has_assignment: true,
            latest_ended: true,
            latest_report: Some(ReportStatus::Blocked),
            waits_for_person: true,
            ..Default::default()
        };
        assert_eq!(ticket_stage(&ticket, &blocked_waiting), TicketStage::PersonBlocked);
        let blocked_followed = StageInputs {
            has_assignment: true,
            latest_pending: true,
            latest_report: Some(ReportStatus::Blocked),
            ..Default::default()
        };
        assert_eq!(ticket_stage(&ticket, &blocked_followed), TicketStage::WorkingQueued);
        let failed_waiting = StageInputs {
            latest_report: Some(ReportStatus::Failed),
            waits_for_person: true,
            ..Default::default()
        };
        assert_eq!(ticket_stage(&ticket, &failed_waiting), TicketStage::PersonFailed);
        let review = StageInputs {
            has_assignment: true,
            latest_ended: true,
            latest_report: Some(ReportStatus::Ready),
            ..Default::default()
        };
        assert_eq!(ticket_stage(&ticket, &review), TicketStage::PersonReview);
        ticket.delivery = Some(DeliveryFailure {
            error: "worker not started".into(),
            at: 2.0,
        });
        assert_eq!(ticket_stage(&ticket, &running), TicketStage::PersonDelivery);
        ticket.delivery = None;
        ticket.attention = Some(Attention {
            id: "at-1".into(),
            question: "which branch?".into(),
            trigger_id: None,
        });
        assert_eq!(ticket_stage(&ticket, &review), TicketStage::PersonAnswer);
        ticket.attention = None;
        ticket.state = TicketState::Ended;
        ticket.outcome = Some("ready".into());
        assert_eq!(ticket_stage(&ticket, &StageInputs::default()), TicketStage::Ended);
        assert!(TicketStage::PersonAnswer.needs_person());
        assert!(!TicketStage::Working.needs_person());
        assert!(!TicketStage::Ended.needs_person());
    }
    #[test]
    fn waits_for_person_needs_blocked_or_failed_and_no_newer_human_trigger() {
        assert!(!waits_for_person(None, None));
        assert!(!waits_for_person(Some((ReportStatus::Ready, 10.0)), None));
        assert!(!waits_for_person(Some((ReportStatus::Waiting, 10.0)), None));
        assert!(waits_for_person(Some((ReportStatus::Blocked, 10.0)), None));
        assert!(waits_for_person(Some((ReportStatus::Failed, 10.0)), Some(9.0)));
        assert!(!waits_for_person(Some((ReportStatus::Blocked, 10.0)), Some(11.0)));
        assert!(waits_for_person(Some((ReportStatus::Failed, 10.0)), Some(10.0)));
    }

    #[test]
    fn retry_eligibility_is_limited_to_waiting_blocked_failed_or_delivery_failure() {
        let mut ticket = sample_ticket();
        assert!(!can_retry(&ticket, false));
        assert!(can_retry(&ticket, true));
        ticket.delivery = Some(DeliveryFailure {
            error: "x".into(),
            at: 1.0,
        });
        assert!(can_retry(&ticket, false));
        ticket.state = TicketState::Ended;
        assert!(!can_retry(&ticket, true));
    }
    #[test]
    fn canonical_json_sorts_keys_and_hash_is_stable() {
        let a = json!({"b": 1, "a": {"z": 2, "y": [3, {"q": 1, "p": 2}]}});
        let b = json!({"a": {"y": [3, {"p": 2, "q": 1}], "z": 2}, "b": 1});
        assert_eq!(canonical_json(&a), canonical_json(&b));
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn short_names_and_slugs_are_branch_safe() {
        assert_eq!(slug("Fix the Login bug!"), "fix-the-login-bug");
        assert_eq!(slug("修复 bug"), "bug");
        assert_eq!(slug("!!!"), "ticket");
        let name = short_name("Fix login");
        let (prefix, suffix) = name.rsplit_once('-').unwrap();
        assert_eq!(prefix, "fix-login");
        assert_eq!(suffix.len(), 4);
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
