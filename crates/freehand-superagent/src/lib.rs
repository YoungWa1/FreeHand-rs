//! SuperAgent layer for FreeHand-rs: a resident ticket / authorization / scheduling system around the existing
//! FreeHand runtime (`docs/SuperAgent 接入 FreeHand-rs 设计方案.md`).
//!
//! Layout (§2.3): pure types (`model`, `policy`), the SQLite single writer (`store`, `engine*`), polling Sources
//! (`sources`), the assessment client (`assess`), the Worker process contract (`executor`, `runner`), the
//! persistent effect queue (`effects`), loopback panel (`panel`), the daemon (`runtime`), diagnostics
//! (`doctor`) and the CLI (`cli`). The upstream-equivalence core crates are not modified; `freehand-rs` only
//! dispatches the `superagent` subcommand here (`docs/18` differences are registered separately).

pub mod assess;
pub mod cli;
pub mod config;
pub mod doctor;
pub mod effects;
pub mod engine;
pub mod engine_admin;
pub mod engine_queries;
pub mod engine_views;
pub mod executor;
pub mod log;
pub mod model;
pub mod panel;
pub mod policy;
pub mod process_id;
pub mod runner;
pub mod runtime;
pub mod sources;
pub mod store;
mod store_rows;
