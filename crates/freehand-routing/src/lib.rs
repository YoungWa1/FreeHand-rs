//! Shared routing-pool model: configuration (`extras.json`), per-route state (`extras-state.json`), selection and
//! failure classification. Used by the optional wrapper (`freehand-extras`) and, when `FREEHAND_EXTRAS_ROUTING` names
//! a plan, by the agent's request-level failover client (`freehand-agent::failover`).
//!
//! Nothing here reads credentials: keys stay in `auth.json` / the environment, and this crate only knows their
//! variable names. Without a plan file every consumer behaves exactly as if the pool did not exist.

pub mod classify;
pub mod config;
pub mod router;
