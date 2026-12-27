//! SQLite store (`$FREEHAND_SUPERAGENT_STATE_DIR/superagent.sqlite3`, §3.1/§3.2): WAL, `user_version`, single writer.
//!
//! Opening mirrors the workbench precedent (`freehand-workbench/src/workbench/tools.rs:204-247`): bundled
//! rusqlite, `busy_timeout = 10s`, `journal_mode=WAL`, `synchronous=NORMAL`, schema migrations by
//! `PRAGMA user_version`. Only `engine.rs` calls the write methods; they are `pub(crate)` for that reason.

use std::path::Path;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::model::*;
pub use crate::store_rows::SourceRow;
use crate::store_rows::*;

pub const SCHEMA_VERSION: i64 = 4;

pub struct Store {
    conn: Connection,
}

const SCHEMA_V1: &str = "\
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sources (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1,
  config TEXT NOT NULL DEFAULT '{}', state TEXT NOT NULL DEFAULT '{}', error TEXT, updated_at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS threads (
  key TEXT PRIMARY KEY, source_id TEXT NOT NULL, kind TEXT NOT NULL DEFAULT '', repo TEXT NOT NULL DEFAULT '',
  number TEXT NOT NULL DEFAULT '', title TEXT NOT NULL DEFAULT '', url TEXT NOT NULL DEFAULT '',
  meta TEXT NOT NULL DEFAULT '{}', created_at REAL NOT NULL, updated_at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS triggers (
  id TEXT PRIMARY KEY, source_id TEXT NOT NULL, thread_keys TEXT NOT NULL DEFAULT '[]', kind TEXT NOT NULL DEFAULT '',
  actor TEXT NOT NULL DEFAULT '', actor_kind TEXT NOT NULL DEFAULT 'human', addressed INTEGER NOT NULL DEFAULT 0,
  body TEXT NOT NULL DEFAULT '', raw TEXT NOT NULL DEFAULT '{}', at REAL NOT NULL, received_at REAL NOT NULL,
  disposition TEXT NOT NULL DEFAULT 'new');
CREATE TABLE IF NOT EXISTS decisions (
  id TEXT PRIMARY KEY, thread_key TEXT, trigger_ids TEXT NOT NULL DEFAULT '[]', kind TEXT NOT NULL,
  strength TEXT, reason TEXT NOT NULL DEFAULT '', rules TEXT NOT NULL DEFAULT '[]', policy_version TEXT NOT NULL DEFAULT '',
  assessor TEXT NOT NULL DEFAULT 'rule', would_accept INTEGER NOT NULL DEFAULT 0, at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS tickets (
  id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', state TEXT NOT NULL, short_name TEXT NOT NULL,
  origin_trigger TEXT, batch TEXT NOT NULL DEFAULT '[]', mandate TEXT NOT NULL, follows TEXT NOT NULL DEFAULT '[]',
  session_id TEXT, workdir TEXT NOT NULL DEFAULT '', created_at REAL NOT NULL, ended_at REAL, ended_by TEXT, outcome TEXT);
CREATE TABLE IF NOT EXISTS assignments (
  id TEXT PRIMARY KEY, ticket_id TEXT NOT NULL, status TEXT NOT NULL, pid INTEGER,
  started_at REAL, ended_at REAL, end_reason TEXT);
CREATE TABLE IF NOT EXISTS reports (
  id TEXT PRIMARY KEY, ticket_id TEXT NOT NULL, assignment_id TEXT NOT NULL, status TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '', question TEXT, at REAL NOT NULL, source TEXT NOT NULL,
  conflict INTEGER NOT NULL DEFAULT 0, alt_status TEXT);
CREATE TABLE IF NOT EXISTS inputs (
  id TEXT PRIMARY KEY, ticket_id TEXT NOT NULL, assignment_id TEXT, kind TEXT NOT NULL, body TEXT NOT NULL,
  trigger_id TEXT, human INTEGER NOT NULL DEFAULT 0, created_at REAL NOT NULL, delivered_at REAL, read_at REAL);
CREATE TABLE IF NOT EXISTS subscriptions (
  ticket_id TEXT NOT NULL, thread_key TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'own',
  created_at REAL NOT NULL, dropped_at REAL, PRIMARY KEY (ticket_id, thread_key));
CREATE TABLE IF NOT EXISTS effects (
  id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, key TEXT NOT NULL, payload TEXT NOT NULL DEFAULT '{}',
  attempts INTEGER NOT NULL DEFAULT 0, due_at REAL NOT NULL, last_error TEXT,
  state TEXT NOT NULL DEFAULT 'pending', UNIQUE (kind, key));
CREATE TABLE IF NOT EXISTS replies (
  id TEXT PRIMARY KEY, ticket_id TEXT NOT NULL, source_id TEXT NOT NULL, channel TEXT NOT NULL,
  purpose TEXT NOT NULL, body TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'queued', attempts INTEGER NOT NULL DEFAULT 0,
  error TEXT, created_at REAL NOT NULL, sent_at REAL);
CREATE TABLE IF NOT EXISTS policy_versions (version TEXT PRIMARY KEY, snapshot TEXT NOT NULL, at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY AUTOINCREMENT, at REAL NOT NULL, kind TEXT NOT NULL, ticket_id TEXT, data TEXT NOT NULL DEFAULT '{}');
CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS health (name TEXT PRIMARY KEY, state TEXT NOT NULL, detail TEXT NOT NULL DEFAULT '', at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS idx_triggers_thread ON triggers (received_at);
CREATE INDEX IF NOT EXISTS idx_assignments_ticket ON assignments (ticket_id);
CREATE INDEX IF NOT EXISTS idx_assignments_status ON assignments (status);
CREATE INDEX IF NOT EXISTS idx_inputs_ticket ON inputs (ticket_id, delivered_at);
CREATE INDEX IF NOT EXISTS idx_events_at ON events (at);
CREATE INDEX IF NOT EXISTS idx_replies_ticket ON replies (ticket_id, created_at);
";

/// v2 (prototype core/stage.ts + assignments.interrupted alignment): Ticket attention and Input delivery
/// failure, Assignment delivery time, Thread last activity, and the held flag for automatic Inputs.
const SCHEMA_V2: &str = "ALTER TABLE tickets ADD COLUMN attention TEXT;
ALTER TABLE tickets ADD COLUMN delivery_error TEXT;
ALTER TABLE tickets ADD COLUMN delivery_at REAL;
ALTER TABLE assignments ADD COLUMN delivered_at REAL;
ALTER TABLE threads ADD COLUMN last_at REAL NOT NULL DEFAULT 0;
ALTER TABLE inputs ADD COLUMN held INTEGER NOT NULL DEFAULT 0;
";

/// v3 (prototype Decision.dismissed): a person marking an unavailable Decision as handled.
const SCHEMA_V3: &str = "ALTER TABLE decisions ADD COLUMN dismissed INTEGER NOT NULL DEFAULT 0;";

/// v4 (review R1/S-3): the process identity stored next to an Assignment's pid, so `kill_tree` verifies the
/// process it is about to kill. Rows from older builds keep NULL and fall back to the image-name check only.
const SCHEMA_V4: &str = "ALTER TABLE assignments ADD COLUMN pid_started TEXT;
ALTER TABLE assignments ADD COLUMN pid_image TEXT;
";

impl Store {
    /// Open (creating) the database, apply WAL and the v1 migration; a newer schema refuses to open.
    pub fn open(path: &Path) -> Result<Store, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        let conn = Connection::open(path).map_err(|error| format!("sqlite open {}: {error}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(10))
            .map_err(|error| format!("sqlite busy_timeout: {error}"))?;
        let _: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .map_err(|error| format!("sqlite journal_mode: {error}"))?;
        conn.execute_batch("PRAGMA synchronous=NORMAL;")
            .map_err(|error| format!("sqlite synchronous: {error}"))?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|error| format!("sqlite user_version: {error}"))?;
        if version > SCHEMA_VERSION {
            return Err(format!(
                "{} has schema version {version}, newer than this build ({SCHEMA_VERSION})",
                path.display()
            ));
        }
        if version < 1 {
            let tx = conn
                .unchecked_transaction()
                .map_err(|error| format!("sqlite migration begin: {error}"))?;
            tx.execute_batch(SCHEMA_V1)
                .map_err(|error| format!("sqlite migration v1: {error}"))?;
            tx.execute_batch("PRAGMA user_version=1;")
                .map_err(|error| format!("sqlite migration version: {error}"))?;
            tx.commit()
                .map_err(|error| format!("sqlite migration commit: {error}"))?;
        }
        if version < 2 {
            let tx = conn
                .unchecked_transaction()
                .map_err(|error| format!("sqlite migration begin: {error}"))?;
            tx.execute_batch(SCHEMA_V2)
                .map_err(|error| format!("sqlite migration v2: {error}"))?;
            tx.execute_batch("PRAGMA user_version=2;")
                .map_err(|error| format!("sqlite migration version: {error}"))?;
            tx.commit()
                .map_err(|error| format!("sqlite migration commit: {error}"))?;
        }
        if version < 3 {
            let tx = conn
                .unchecked_transaction()
                .map_err(|error| format!("sqlite migration begin: {error}"))?;
            tx.execute_batch(SCHEMA_V3)
                .map_err(|error| format!("sqlite migration v3: {error}"))?;
            tx.execute_batch("PRAGMA user_version=3;")
                .map_err(|error| format!("sqlite migration version: {error}"))?;
            tx.commit()
                .map_err(|error| format!("sqlite migration commit: {error}"))?;
        }
        if version < 4 {
            let tx = conn
                .unchecked_transaction()
                .map_err(|error| format!("sqlite migration begin: {error}"))?;
            tx.execute_batch(SCHEMA_V4)
                .map_err(|error| format!("sqlite migration v4: {error}"))?;
            tx.execute_batch("PRAGMA user_version=4;")
                .map_err(|error| format!("sqlite migration version: {error}"))?;
            tx.commit()
                .map_err(|error| format!("sqlite migration commit: {error}"))?;
        }
        // The state database holds Ticket text and Issue bodies: keep it (and its WAL sidecars) owner-only
        // even when the panel is disabled or the daemon runs with `--once` (review S-2).
        crate::config::restrict_once(path, false);
        for suffix in ["-wal", "-shm"] {
            let mut sidecar = path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let sidecar = std::path::PathBuf::from(sidecar);
            if sidecar.is_file() {
                crate::config::restrict_once(&sidecar, false);
            }
        }
        Ok(Store { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// One `sources` row.
impl Store {
    // ---- meta / kv ---------------------------------------------------------------------------------------------
    pub fn get_meta(&self, key: &str) -> Option<String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key=?1", params![key], |row| row.get(0))
            .optional()
            .ok()
            .flatten()
    }
    pub fn set_meta(&self, key: &str, value: &str) {
        let _ = self.conn.execute(
            "INSERT INTO meta (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        );
    }
    pub fn get_kv(&self, key: &str) -> Option<Value> {
        self.conn
            .query_row("SELECT value FROM kv WHERE key=?1", params![key], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .ok()
            .flatten()
            .map(|text| parse_value(&text))
    }
    pub fn set_kv(&self, key: &str, value: &Value, now: f64) {
        let _ = self.conn.execute("INSERT INTO kv (key,value,updated_at) VALUES (?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at", params![key, json_text(value), now]);
    }

    // ---- sources -----------------------------------------------------------------------------------------------
    pub fn upsert_source(&self, id: &str, kind: &str, enabled: bool, config: &Value, now: f64) {
        let _ = self.conn.execute(
            "INSERT INTO sources (id,kind,enabled,config,state,updated_at) VALUES (?1,?2,?3,?4,'{}',?5) \
             ON CONFLICT(id) DO UPDATE SET kind=excluded.kind, enabled=excluded.enabled, config=excluded.config, updated_at=excluded.updated_at",
            params![id, kind, enabled as i64, json_text(config), now],
        );
    }
    pub fn get_source(&self, id: &str) -> Option<SourceRow> {
        self.conn
            .query_row(
                "SELECT id,kind,enabled,config,state,error,updated_at FROM sources WHERE id=?1",
                params![id],
                row_source,
            )
            .optional()
            .ok()
            .flatten()
    }
    pub fn list_sources(&self) -> Vec<SourceRow> {
        let Ok(mut statement) = self
            .conn
            .prepare("SELECT id,kind,enabled,config,state,error,updated_at FROM sources ORDER BY id")
        else {
            return Vec::new();
        };
        let rows = statement.query_map([], row_source);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn set_source_state(&self, id: &str, state: &Value, now: f64) {
        let _ = self.conn.execute(
            "UPDATE sources SET state=?2, updated_at=?3 WHERE id=?1",
            params![id, json_text(state), now],
        );
    }
    pub fn set_source_error(&self, id: &str, error: Option<&str>, now: f64) {
        let _ = self.conn.execute(
            "UPDATE sources SET error=?2, updated_at=?3 WHERE id=?1",
            params![id, error, now],
        );
    }

    // ---- threads / triggers ------------------------------------------------------------------------------------
    pub fn upsert_thread(&self, thread: &ThreadRow) {
        let _ = self.conn.execute(
            "INSERT INTO threads (key,source_id,kind,repo,number,title,url,meta,created_at,updated_at,last_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(key) DO UPDATE SET kind=CASE WHEN excluded.kind<>'' THEN excluded.kind ELSE threads.kind END, title=CASE WHEN excluded.title<>'' THEN excluded.title ELSE threads.title END, url=CASE WHEN excluded.url<>'' THEN excluded.url ELSE threads.url END, meta=excluded.meta, updated_at=excluded.updated_at, last_at=MAX(threads.last_at, excluded.last_at)",
            params![thread.key, thread.source_id, thread.kind, thread.repo, thread.number, thread.title, thread.url, json_text(&thread.meta), thread.created_at, thread.updated_at, thread.last_at],
        );
    }
    /// Every Thread row, newest activity first (panel Triggers tab).
    pub fn threads_list(&self) -> Vec<ThreadRow> {
        let Ok(mut statement) = self.conn.prepare(
            "SELECT key,source_id,kind,repo,number,title,url,meta,created_at,updated_at,last_at FROM threads ORDER BY last_at DESC, updated_at DESC",
        ) else {
            return Vec::new();
        };
        let rows = statement.query_map([], |row| {
            let meta: String = row.get(7)?;
            Ok(ThreadRow {
                key: row.get(0)?,
                source_id: row.get(1)?,
                kind: row.get(2)?,
                repo: row.get(3)?,
                number: row.get(4)?,
                title: row.get(5)?,
                url: row.get(6)?,
                meta: parse_value(&meta),
                created_at: row.get(8)?,
                updated_at: row.get(9)?,
                last_at: row.get(10)?,
            })
        });
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn get_thread(&self, key: &str) -> Option<ThreadRow> {
        self.conn
            .query_row(
                "SELECT key,source_id,kind,repo,number,title,url,meta,created_at,updated_at,last_at FROM threads WHERE key=?1",
                params![key],
                |row| {
                    let meta: String = row.get(7)?;
                    Ok(ThreadRow {
                        key: row.get(0)?,
                        source_id: row.get(1)?,
                        kind: row.get(2)?,
                        repo: row.get(3)?,
                        number: row.get(4)?,
                        title: row.get(5)?,
                        url: row.get(6)?,
                        meta: parse_value(&meta),
                        created_at: row.get(8)?,
                        updated_at: row.get(9)?,
                        last_at: row.get(10)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }
    /// Ticket ids subscribed to this Thread (from the subscriptions table), for read-only context.
    pub fn thread_subscriptions(&self, thread_key: &str) -> Vec<(String, String)> {
        let Ok(mut statement) = self.conn.prepare(
            "SELECT ticket_id,kind FROM subscriptions WHERE thread_key=?1 AND dropped_at IS NULL ORDER BY created_at",
        ) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![thread_key], |row| Ok((row.get(0)?, row.get(1)?)));
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    /// `INSERT OR IGNORE`: a re-delivered Trigger keeps its first row and reports `false` (idempotent, §4.3).
    pub fn insert_trigger_if_new(&self, trigger: &Trigger) -> bool {
        self.conn.execute(
            "INSERT OR IGNORE INTO triggers (id,source_id,thread_keys,kind,actor,actor_kind,addressed,body,raw,at,received_at,disposition) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![trigger.id, trigger.source_id, json_text(&trigger.thread_keys), trigger.kind, trigger.actor, trigger.actor_kind, trigger.addressed as i64, trigger.body, json_text(&trigger.raw), trigger.at, trigger.received_at, trigger.disposition],
        ).map(|changed| changed > 0).unwrap_or(false)
    }
    pub fn get_trigger(&self, id: &str) -> Option<Trigger> {
        self.conn
            .query_row(
                &format!("SELECT {TRIGGER_COLS} FROM triggers WHERE id=?1"),
                params![id],
                row_trigger,
            )
            .optional()
            .ok()
            .flatten()
    }
    pub fn set_trigger_disposition(&self, id: &str, disposition: &str) {
        let _ = self.conn.execute(
            "UPDATE triggers SET disposition=?2 WHERE id=?1",
            params![id, disposition],
        );
    }
    pub fn list_triggers(&self, limit: usize) -> Vec<Trigger> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {TRIGGER_COLS} FROM triggers ORDER BY received_at DESC, rowid DESC LIMIT ?1"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![limit as i64], row_trigger);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn recent_triggers_for_thread(&self, thread_key: &str, limit: usize) -> Vec<Trigger> {
        let Ok(mut statement) = self.conn.prepare(&format!("SELECT {TRIGGER_COLS} FROM triggers WHERE thread_keys LIKE ?1 ORDER BY received_at DESC, rowid DESC LIMIT ?2")) else { return Vec::new() };
        let pattern = like_pattern(thread_key);
        let rows = statement.query_map(params![pattern, limit as i64], row_trigger);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }

    // ---- decisions ---------------------------------------------------------------------------------------------
    pub fn insert_decision(&self, decision: &Decision) {
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO decisions (id,thread_key,trigger_ids,kind,strength,reason,rules,policy_version,assessor,would_accept,at,dismissed) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![decision.id, decision.thread_key, json_text(&decision.trigger_ids), decision.kind, decision.strength.map(Strength::as_str), decision.reason, json_text(&decision.rules), decision.policy_version, decision.assessor, decision.would_accept as i64, decision.at, decision.dismissed as i64],
        );
    }
    pub fn list_decisions(&self, limit: usize) -> Vec<Decision> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {DECISION_COLS} FROM decisions ORDER BY at DESC, rowid DESC LIMIT ?1"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![limit as i64], row_decision);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn get_decision(&self, id: &str) -> Option<Decision> {
        self.conn
            .query_row(
                &format!("SELECT {DECISION_COLS} FROM decisions WHERE id=?1"),
                params![id],
                row_decision,
            )
            .optional()
            .ok()
            .flatten()
    }
    /// A person marks an unavailable Decision as handled (prototype Decision.dismissed).
    pub fn dismiss_decision(&self, id: &str) -> Option<Decision> {
        let changed = self
            .conn
            .execute(
                "UPDATE decisions SET dismissed=1 WHERE id=?1 AND kind='unavailable'",
                params![id],
            )
            .unwrap_or(0);
        if changed == 0 {
            return None;
        }
        self.get_decision(id)
    }
    pub fn decisions_for_trigger(&self, trigger_id: &str) -> Vec<Decision> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {DECISION_COLS} FROM decisions WHERE trigger_ids LIKE ?1 ORDER BY at DESC, rowid DESC"
        )) else {
            return Vec::new();
        };
        let pattern = like_pattern(trigger_id);
        let rows = statement.query_map(params![pattern], row_decision);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }

    // ---- tickets / assignments / reports -----------------------------------------------------------------------
    pub fn insert_ticket(&self, ticket: &Ticket) {
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO tickets (id,title,state,short_name,origin_trigger,batch,mandate,follows,session_id,workdir,created_at,ended_at,ended_by,outcome,attention,delivery_error,delivery_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
            params![ticket.id, ticket.title, ticket.state.as_str(), ticket.short_name, ticket.origin_trigger, json_text(&ticket.batch), json_text(&ticket.mandate), json_text(&ticket.follows), ticket.session_id, ticket.workdir, ticket.created_at, ticket.ended_at, ticket.ended_by, ticket.outcome, ticket.attention.as_ref().map(json_text), ticket.delivery.as_ref().map(|d| d.error.clone()), ticket.delivery.as_ref().map(|d| d.at)],
        );
    }
    pub fn save_ticket(&self, ticket: &Ticket) {
        let _ = self.conn.execute(
            "UPDATE tickets SET title=?2,state=?3,short_name=?4,origin_trigger=?5,batch=?6,mandate=?7,follows=?8,session_id=?9,workdir=?10,created_at=?11,ended_at=?12,ended_by=?13,outcome=?14,attention=?15,delivery_error=?16,delivery_at=?17 WHERE id=?1",
            params![ticket.id, ticket.title, ticket.state.as_str(), ticket.short_name, ticket.origin_trigger, json_text(&ticket.batch), json_text(&ticket.mandate), json_text(&ticket.follows), ticket.session_id, ticket.workdir, ticket.created_at, ticket.ended_at, ticket.ended_by, ticket.outcome, ticket.attention.as_ref().map(json_text), ticket.delivery.as_ref().map(|d| d.error.clone()), ticket.delivery.as_ref().map(|d| d.at)],
        );
    }
    pub fn get_ticket(&self, id: &str) -> Option<Ticket> {
        self.conn
            .query_row(
                &format!("SELECT {TICKET_COLS} FROM tickets WHERE id=?1"),
                params![id],
                row_ticket,
            )
            .optional()
            .ok()
            .flatten()
    }
    pub fn list_tickets(&self, state: Option<TicketState>) -> Vec<Ticket> {
        match state {
            Some(state) => {
                let Ok(mut statement) = self.conn.prepare(&format!(
                    "SELECT {TICKET_COLS} FROM tickets WHERE state=?1 ORDER BY created_at DESC"
                )) else {
                    return Vec::new();
                };
                let rows = statement.query_map(params![state.as_str()], row_ticket);
                match rows {
                    Ok(rows) => rows.flatten().collect(),
                    Err(_) => Vec::new(),
                }
            }
            None => {
                let Ok(mut statement) = self
                    .conn
                    .prepare(&format!("SELECT {TICKET_COLS} FROM tickets ORDER BY created_at DESC"))
                else {
                    return Vec::new();
                };
                let rows = statement.query_map([], row_ticket);
                match rows {
                    Ok(rows) => rows.flatten().collect(),
                    Err(_) => Vec::new(),
                }
            }
        }
    }
    pub fn ticket_for_trigger(&self, trigger_id: &str) -> Option<Ticket> {
        self.conn.query_row(&format!("SELECT {TICKET_COLS} FROM tickets WHERE origin_trigger=?1 OR batch LIKE ?2 ORDER BY created_at LIMIT 1"), params![trigger_id, format!("%\"{}\"%", trigger_id)], row_ticket).optional().ok().flatten()
    }
    /// Ticket subscribed to this Thread and still listening (not person-stopped): follow-up / resume target.
    pub fn subscribed_ticket_on_thread(&self, thread_key: &str) -> Option<Ticket> {
        self.conn.query_row(
            &format!("SELECT {} FROM tickets t JOIN subscriptions s ON s.ticket_id=t.id WHERE s.thread_key=?1 AND s.dropped_at IS NULL ORDER BY t.created_at DESC LIMIT 1", TICKET_COLS.split(", ").map(|c| format!("t.{c}")).collect::<Vec<_>>().join(", ")),
            params![thread_key], row_ticket,
        ).optional().ok().flatten()
    }
    pub fn add_subscription(&self, ticket_id: &str, thread_key: &str, kind: &str, now: f64) {
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO subscriptions (ticket_id,thread_key,kind,created_at) VALUES (?1,?2,?3,?4)",
            params![ticket_id, thread_key, kind, now],
        );
    }
    pub fn drop_subscriptions(&self, ticket_id: &str, now: f64) {
        let _ = self.conn.execute(
            "UPDATE subscriptions SET dropped_at=?2 WHERE ticket_id=?1 AND dropped_at IS NULL",
            params![ticket_id, now],
        );
    }
    pub fn active_subscriptions(&self, ticket_id: &str) -> Vec<(String, String)> {
        let Ok(mut statement) = self.conn.prepare(
            "SELECT thread_key,kind FROM subscriptions WHERE ticket_id=?1 AND dropped_at IS NULL ORDER BY created_at",
        ) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![ticket_id], |row| Ok((row.get(0)?, row.get(1)?)));
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    /// Threads with a live subscription for a Source (what the GitHub poller watches, §4.3).
    pub fn subscribed_thread_keys(&self) -> Vec<(String, String)> {
        let Ok(mut statement) = self.conn.prepare("SELECT DISTINCT s.thread_key, t.source_id FROM subscriptions s JOIN tickets t ON t.id=s.ticket_id WHERE s.dropped_at IS NULL") else { return Vec::new() };
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn insert_assignment(&self, assignment: &Assignment) {
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO assignments (id,ticket_id,status,pid,pid_started,pid_image,started_at,ended_at,end_reason,delivered_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![assignment.id, assignment.ticket_id, assignment.status.as_str(), assignment.pid.map(i64::from), assignment.pid_started, assignment.pid_image, assignment.started_at, assignment.ended_at, assignment.end_reason, assignment.delivered_at],
        );
    }
    pub fn save_assignment(&self, assignment: &Assignment) {
        let _ = self.conn.execute(
            "UPDATE assignments SET ticket_id=?2,status=?3,pid=?4,pid_started=?5,pid_image=?6,started_at=?7,ended_at=?8,end_reason=?9,delivered_at=?10 WHERE id=?1",
            params![
                assignment.id,
                assignment.ticket_id,
                assignment.status.as_str(),
                assignment.pid.map(i64::from),
                assignment.pid_started,
                assignment.pid_image,
                assignment.started_at,
                assignment.ended_at,
                assignment.end_reason,
                assignment.delivered_at
            ],
        );
    }
    pub fn get_assignment(&self, id: &str) -> Option<Assignment> {
        self.conn
            .query_row(
                &format!("SELECT {ASSIGNMENT_COLS} FROM assignments WHERE id=?1"),
                params![id],
                row_assignment,
            )
            .optional()
            .ok()
            .flatten()
    }
    pub fn list_assignments(&self, ticket_id: &str) -> Vec<Assignment> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {ASSIGNMENT_COLS} FROM assignments WHERE ticket_id=?1 ORDER BY rowid"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![ticket_id], row_assignment);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn assignments_with_status(&self, status: AssignmentStatus) -> Vec<Assignment> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {ASSIGNMENT_COLS} FROM assignments WHERE status=?1 ORDER BY rowid"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![status.as_str()], row_assignment);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn pending_assignment(&self, ticket_id: &str) -> Option<Assignment> {
        self.list_assignments(ticket_id)
            .into_iter()
            .find(|assignment| assignment.status == AssignmentStatus::Pending)
    }
    pub fn running_assignment(&self, ticket_id: &str) -> Option<Assignment> {
        self.list_assignments(ticket_id)
            .into_iter()
            .find(|assignment| assignment.status == AssignmentStatus::Running)
    }
    /// The most recently inserted Assignment, which is the one the Ticket's stage is derived from.
    pub fn latest_assignment(&self, ticket_id: &str) -> Option<Assignment> {
        self.list_assignments(ticket_id).into_iter().last()
    }
    /// The report of the Ticket's latest Assignment (prototype core/model.ts latestAssignment().report).
    pub fn latest_assignment_report(&self, ticket_id: &str) -> Option<(ReportStatus, f64)> {
        let latest = self.latest_assignment(ticket_id)?;
        self.report_for_assignment(&latest.id)
            .map(|report| (report.status, report.at))
    }
    /// The latest person Trigger Input on the Ticket, compared with a blocked/failed report (waitsForPerson).
    pub fn latest_human_trigger_at(&self, ticket_id: &str) -> Option<f64> {
        self.list_inputs(ticket_id)
            .into_iter()
            .filter(|input| input.kind == "trigger" && input.human)
            .map(|input| input.created_at)
            .fold(None, |latest: Option<f64>, at| {
                Some(latest.map_or(at, |value| value.max(at)))
            })
    }
    /// Hold back automated Inputs still waiting for delivery (a blocked/failed report arrived first).
    pub fn hold_pending_automatic_inputs(&self, ticket_id: &str) {
        let _ = self.conn.execute(
            "UPDATE inputs SET held=1 WHERE ticket_id=?1 AND delivered_at IS NULL AND human=0",
            params![ticket_id],
        );
    }
    /// Release held Inputs so they are delivered with the next Assignment (a person's message lifted the wait).
    pub fn release_held_inputs(&self, ticket_id: &str) {
        let _ = self.conn.execute(
            "UPDATE inputs SET held=0 WHERE ticket_id=?1 AND held=1 AND delivered_at IS NULL",
            params![ticket_id],
        );
    }
    /// Mark the next automated Input as held when the Ticket is waiting for a person (insert then hold).
    pub fn hold_input(&self, input_id: &str) {
        let _ = self
            .conn
            .execute("UPDATE inputs SET held=1 WHERE id=?1", params![input_id]);
    }
    pub fn running_assignment_count(&self) -> usize {
        self.assignments_with_status(AssignmentStatus::Running).len()
    }

    pub fn insert_report(&self, report: &Report) {
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO reports (id,ticket_id,assignment_id,status,summary,question,at,source,conflict,alt_status) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![report.id, report.ticket_id, report.assignment_id, report.status.as_str(), report.summary, report.question, report.at, report.source, report.conflict as i64, report.alt_status],
        );
    }
    pub fn list_reports(&self, ticket_id: &str) -> Vec<Report> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {REPORT_COLS} FROM reports WHERE ticket_id=?1 ORDER BY at, rowid"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![ticket_id], row_report);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn latest_report(&self, ticket_id: &str) -> Option<Report> {
        self.list_reports(ticket_id).into_iter().last()
    }
    /// A report tied to an exact assignment (used to guard repeated finalisation).
    pub fn report_for_assignment(&self, assignment_id: &str) -> Option<Report> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {REPORT_COLS} FROM reports WHERE assignment_id=?1 ORDER BY at DESC, rowid DESC LIMIT 1"
                ),
                params![assignment_id],
                row_report,
            )
            .optional()
            .ok()
            .flatten()
    }

    // ---- inputs ------------------------------------------------------------------------------------------------
    pub fn insert_input(&self, input: &Input) {
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO inputs (id,ticket_id,assignment_id,kind,body,trigger_id,human,created_at,delivered_at,read_at,held) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![input.id, input.ticket_id, input.assignment_id, input.kind, input.body, input.trigger_id, input.human as i64, input.created_at, input.delivered_at, input.read_at, input.held as i64],
        );
    }
    pub fn save_input(&self, input: &Input) {
        let _ = self.conn.execute(
            "UPDATE inputs SET assignment_id=?2,delivered_at=?3,read_at=?4,held=?5 WHERE id=?1",
            params![
                input.id,
                input.assignment_id,
                input.delivered_at,
                input.read_at,
                input.held as i64
            ],
        );
    }
    pub fn list_inputs(&self, ticket_id: &str) -> Vec<Input> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {INPUT_COLS} FROM inputs WHERE ticket_id=?1 ORDER BY created_at, rowid"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![ticket_id], row_input);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    /// Undelivered Inputs that are not held back while the Ticket waits for a person (prototype 003).
    pub fn pending_inputs(&self, ticket_id: &str) -> Vec<Input> {
        let pending: Vec<Input> = self
            .list_inputs(ticket_id)
            .into_iter()
            .filter(|input| input.delivered_at.is_none() && !input.held)
            .collect();
        let (recovery, rest): (Vec<Input>, Vec<Input>) =
            pending.into_iter().partition(|input| input.kind == "recovery");
        recovery.into_iter().chain(rest).collect()
    }
    pub fn inputs_for_assignment(&self, assignment_id: &str) -> Vec<Input> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {INPUT_COLS} FROM inputs WHERE assignment_id=?1 ORDER BY created_at, rowid"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![assignment_id], row_input);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn mark_inputs_read(&self, assignment_id: &str, now: f64) {
        let _ = self.conn.execute(
            "UPDATE inputs SET read_at=?2 WHERE assignment_id=?1 AND read_at IS NULL",
            params![assignment_id, now],
        );
    }
    /// Crash recovery (§6.5): inputs of an interrupted Assignment become pending again for the recovery run.
    pub fn reset_inputs_for_recovery(&self, assignment_id: &str) {
        let _ = self.conn.execute(
            "UPDATE inputs SET assignment_id=NULL, delivered_at=NULL, read_at=NULL WHERE assignment_id=?1",
            params![assignment_id],
        );
    }
    pub fn input_for_trigger(&self, ticket_id: &str, trigger_id: &str) -> Option<Input> {
        self.list_inputs(ticket_id)
            .into_iter()
            .rev()
            .find(|input| input.trigger_id.as_deref() == Some(trigger_id))
    }

    // ---- effects ----------------------------------------------------------------------------------------------
    /// Enqueue an effect; same `(kind,key)` coalesces onto the existing row (§3.2).
    pub fn enqueue_effect(&self, kind: &str, key: &str, payload: &Value, due_at: f64) -> i64 {
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO effects (kind,key,payload,attempts,due_at,state) VALUES (?1,?2,?3,0,?4,'pending')",
            params![kind, key, json_text(payload), due_at],
        );
        self.conn
            .query_row(
                "SELECT id FROM effects WHERE kind=?1 AND key=?2",
                params![kind, key],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(0)
    }
    pub fn get_effect(&self, id: i64) -> Option<Effect> {
        self.conn
            .query_row(
                &format!("SELECT {EFFECT_COLS} FROM effects WHERE id=?1"),
                params![id],
                row_effect,
            )
            .optional()
            .ok()
            .flatten()
    }
    pub fn save_effect(&self, effect: &Effect) {
        let _ = self.conn.execute(
            "UPDATE effects SET payload=?2,attempts=?3,due_at=?4,last_error=?5,state=?6 WHERE id=?1",
            params![
                effect.id,
                json_text(&effect.payload),
                effect.attempts as i64,
                effect.due_at,
                effect.last_error,
                effect.state
            ],
        );
    }
    pub fn due_effects(&self, now: f64) -> Vec<Effect> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {EFFECT_COLS} FROM effects WHERE state='pending' AND due_at<=?1 ORDER BY id"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![now], row_effect);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn pending_effects(&self) -> Vec<Effect> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {EFFECT_COLS} FROM effects WHERE state='pending' ORDER BY id"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map([], row_effect);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }

    // ---- replies ----------------------------------------------------------------------------------------------
    pub fn insert_reply(&self, reply: &Reply) {
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO replies (id,ticket_id,source_id,channel,purpose,body,state,attempts,error,created_at,sent_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![reply.id, reply.ticket_id, reply.source_id, reply.channel, reply.purpose, reply.body, reply.state, reply.attempts as i64, reply.error, reply.created_at, reply.sent_at],
        );
    }
    pub fn get_reply(&self, id: &str) -> Option<Reply> {
        self.conn
            .query_row(
                &format!("SELECT {REPLY_COLS} FROM replies WHERE id=?1"),
                params![id],
                row_reply,
            )
            .optional()
            .ok()
            .flatten()
    }
    pub fn save_reply(&self, reply: &Reply) {
        let _ = self.conn.execute(
            "UPDATE replies SET body=?2,state=?3,attempts=?4,error=?5,sent_at=?6 WHERE id=?1",
            params![
                reply.id,
                reply.body,
                reply.state,
                reply.attempts as i64,
                reply.error,
                reply.sent_at
            ],
        );
    }
    pub fn list_replies(&self, ticket_id: &str) -> Vec<Reply> {
        let Ok(mut statement) = self.conn.prepare(&format!(
            "SELECT {REPLY_COLS} FROM replies WHERE ticket_id=?1 ORDER BY created_at, rowid"
        )) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![ticket_id], row_reply);
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    /// Oldest reply not yet sent or dropped: replies for one Ticket keep order (§3.2).
    pub fn oldest_pending_reply(&self, ticket_id: &str) -> Option<Reply> {
        self.list_replies(ticket_id)
            .into_iter()
            .find(|reply| !matches!(reply.state.as_str(), "sent" | "dropped"))
    }
    pub fn has_pending_result_reply(&self, ticket_id: &str) -> bool {
        self.list_replies(ticket_id)
            .into_iter()
            .any(|reply| reply.purpose == "result" && !matches!(reply.state.as_str(), "sent" | "dropped"))
    }

    // ---- policy versions / events / health ---------------------------------------------------------------------
    /// Saved Policy versions, newest first (panel Settings history).
    pub fn policy_history(&self) -> Vec<(String, Value, f64)> {
        let Ok(mut statement) = self
            .conn
            .prepare("SELECT version,snapshot,at FROM policy_versions ORDER BY at DESC, rowid DESC LIMIT 50")
        else {
            return Vec::new();
        };
        let rows = statement.query_map([], |row| {
            let snapshot: String = row.get(1)?;
            Ok((row.get(0)?, parse_value(&snapshot), row.get(2)?))
        });
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn insert_policy_version(&self, version: &str, snapshot: &Value, at: f64) {
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO policy_versions (version,snapshot,at) VALUES (?1,?2,?3)",
            params![version, json_text(snapshot), at],
        );
    }
    pub fn get_policy_version(&self, version: &str) -> Option<Value> {
        self.conn
            .query_row(
                "SELECT snapshot FROM policy_versions WHERE version=?1",
                params![version],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|text| parse_value(&text))
    }
    pub fn append_event(&self, at: f64, kind: &str, ticket_id: Option<&str>, data: &Value) {
        let _ = self.conn.execute(
            "INSERT INTO events (at,kind,ticket_id,data) VALUES (?1,?2,?3,?4)",
            params![at, kind, ticket_id, json_text(data)],
        );
    }
    pub fn list_events(&self, limit: usize, since_id: i64) -> Vec<(i64, f64, String, Option<String>, Value)> {
        let Ok(mut statement) = self
            .conn
            .prepare("SELECT id,at,kind,ticket_id,data FROM events WHERE id>?1 ORDER BY id DESC LIMIT ?2")
        else {
            return Vec::new();
        };
        let rows = statement.query_map(params![since_id, limit as i64], |row| {
            let data: String = row.get(4)?;
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, parse_value(&data)))
        });
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn prune_events_before(&self, cutoff: f64) -> usize {
        self.conn
            .execute("DELETE FROM events WHERE at<?1", params![cutoff])
            .unwrap_or(0)
    }
    pub fn set_health(&self, name: &str, state: &str, detail: &str, now: f64) {
        let _ = self.conn.execute(
            "INSERT INTO health (name,state,detail,at) VALUES (?1,?2,?3,?4) ON CONFLICT(name) DO UPDATE SET state=excluded.state, detail=excluded.detail, at=excluded.at",
            params![name, state, detail, now],
        );
    }
    pub fn list_health(&self) -> Vec<(String, String, String, f64)> {
        let Ok(mut statement) = self
            .conn
            .prepare("SELECT name,state,detail,at FROM health ORDER BY name")
        else {
            return Vec::new();
        };
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)));
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
    pub fn health(&self, name: &str) -> Option<(String, String, f64)> {
        self.conn
            .query_row(
                "SELECT state,detail,at FROM health WHERE name=?1",
                params![name],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .ok()
            .flatten()
    }
}

/// Build a JSON-array LIKE pattern `%"<escaped>"%` without backslash char literals in source.
fn like_pattern(text: &str) -> String {
    let quote = char::from(34);
    let slash = char::from(92);
    let mut out = String::new();
    out.push('%');
    out.push(quote);
    for ch in text.chars() {
        if ch == quote || (ch as u32) == slash as u32 {
            out.push(slash);
        }
        out.push(ch);
    }
    out.push(quote);
    out.push('%');
    out
}

impl Store {
    /// `BEGIN IMMEDIATE`: the single-writer transaction used for multi-table state changes (§3.1).
    pub fn begin_immediate(&self) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|error| format!("sqlite begin: {error}"))
    }
    pub fn commit(&self) -> Result<(), String> {
        self.conn
            .execute_batch("COMMIT")
            .map_err(|error| format!("sqlite commit: {error}"))
    }
    pub fn rollback(&self) {
        let _ = self.conn.execute_batch("ROLLBACK");
    }
    /// Re-arm an existing effect (re-evaluation / retry paths) rather than coalescing onto a finished row.
    pub fn reset_effect(&self, kind: &str, key: &str, payload: &Value, due_at: f64) {
        let _ = self.conn.execute(
            "INSERT INTO effects (kind,key,payload,attempts,due_at,last_error,state) VALUES (?1,?2,?3,0,?4,NULL,'pending') \
             ON CONFLICT(kind,key) DO UPDATE SET payload=excluded.payload, attempts=0, due_at=excluded.due_at, last_error=NULL, state='pending'",
            params![kind, key, json_text(payload), due_at],
        );
    }
}

impl Store {
    /// Live subscriptions joined with their Ticket state: `(thread_key, source_id, all_ended, last_ended_at)`.
    pub fn subscribed_thread_status(&self) -> Vec<(String, String, bool, Option<f64>)> {
        let Ok(mut statement) = self.conn.prepare(
            "SELECT s.thread_key, t.source_id, MIN(CASE WHEN t.state='open' THEN 0 ELSE 1 END), MAX(t.ended_at) \
             FROM subscriptions s JOIN tickets t ON t.id=s.ticket_id WHERE s.dropped_at IS NULL GROUP BY s.thread_key, t.source_id",
        ) else { return Vec::new() };
        let rows = statement.query_map([], |row| {
            let all_closed: i64 = row.get(2)?;
            Ok((row.get(0)?, row.get(1)?, all_closed != 0, row.get(3)?))
        });
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }
}
#[cfg(test)]
mod tests {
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
}
