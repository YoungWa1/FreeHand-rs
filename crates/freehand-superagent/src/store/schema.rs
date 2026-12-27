//! The database schema and its migrations: `SCHEMA_V1` (the initial tables) plus the `ALTER TABLE` batches that
//! `Store::open` replays up to `SCHEMA_VERSION` (§3.2). Kept apart from `store.rs` so the single writer's row
//! accessors stay readable next to the SQL they run.

pub(super) const SCHEMA_V1: &str = "\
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
pub(super) const SCHEMA_V2: &str = "ALTER TABLE tickets ADD COLUMN attention TEXT;
ALTER TABLE tickets ADD COLUMN delivery_error TEXT;
ALTER TABLE tickets ADD COLUMN delivery_at REAL;
ALTER TABLE assignments ADD COLUMN delivered_at REAL;
ALTER TABLE threads ADD COLUMN last_at REAL NOT NULL DEFAULT 0;
ALTER TABLE inputs ADD COLUMN held INTEGER NOT NULL DEFAULT 0;
";

/// v3 (prototype Decision.dismissed): a person marking an unavailable Decision as handled.
pub(super) const SCHEMA_V3: &str = "ALTER TABLE decisions ADD COLUMN dismissed INTEGER NOT NULL DEFAULT 0;";

/// v4 (review R1/S-3): the process identity stored next to an Assignment's pid, so `kill_tree` verifies the
/// process it is about to kill. Rows from older builds keep NULL and fall back to the image-name check only.
pub(super) const SCHEMA_V4: &str = "ALTER TABLE assignments ADD COLUMN pid_started TEXT;
ALTER TABLE assignments ADD COLUMN pid_image TEXT;
";
