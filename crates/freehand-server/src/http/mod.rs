//! HTTP plumbing: authorisation extractors, the reply envelope, and the routes themselves.

pub mod auth;
pub mod body;

pub use freehand_control::http::{blocking, reply};
pub mod routes_actions;
pub mod routes_extras;
pub mod routes_files;
pub mod routes_linked;
pub mod routes_misc;
pub mod routes_projects;
pub mod routes_reply_image;
pub mod routes_rewind;
pub mod routes_search;
pub mod routes_session;
pub mod routes_settings;
pub mod routes_settings_open;
pub mod routes_terminal;
pub mod routes_workbench;
