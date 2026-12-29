//! Shared contracts of the FreeHand Rust port.
//!
//! Everything here is a one-to-one port of `src/freehand/runtime/agent.py`'s pure layer. Behaviour is not "close
//! to" the Python original: it is checked against fixtures the original produces (`tools/gen_fixtures.py`), so the
//! two runtimes cannot drift apart silently.

pub mod activity;
pub mod attachments;
pub mod command_groups;
pub mod config;
pub mod copilot;
pub mod event_kind;
pub mod fsutil;
pub mod gate;
pub mod google_auth;
pub mod hash;
pub mod imagefiles;
pub mod jsonnum;
pub mod jsonpy;
pub mod lock;
pub mod modelmetadata;
pub mod paths;
pub mod pricing;
pub mod prompt;
pub mod py;
pub mod safepath;
pub mod secrets;
pub mod shellenv;
pub mod text;
pub mod tokens;
pub mod tools;
pub mod win;

pub use config::{default_config, keys, Config, Settings};
pub use paths::{compare_key, normalize_path, resolve as resolve_path, same_path, strip_verbatim};
pub use pricing::{
    base_model, harbor_cost, lookup as lookup_pricing, round6, table_cost, Cost, Pricing, Rates, Usage, HARBOR,
    HARBOR_CACHED_INPUT, HARBOR_CACHE_WRITE, HARBOR_INPUT, HARBOR_OUTPUT, LONG_CONTEXT_ABOVE, PRICING,
};
pub use tools::{invalid_arguments, tool_specs};

/// The runtime version, mirrored by the Python reader and by `Cargo.toml` (the upstream track this port is
/// aligned to, `0.2.0`; the port's own release number lives in [`APP_VERSION`]).
pub const VERSION: &str = "0.2.0";
/// The upstream release this port is equivalent to: the version the wire protocol, on-disk formats and parity
/// fixtures speak (User-Agent `freehand/0.2.0`, exported documents, `result.md`, …).
pub const PRODUCT_VERSION: &str = "0.2.0";
/// The release version of this build: `PRODUCT_VERSION` plus the port's own build number (`0.2.0.6`). It is what
/// `freehand-rs --version`, the About panel and "Check for Updates" compare, so an installed 0.2.0.6 is not
/// mistaken for older than the 0.2.0.6 release. `desktop/scripts/package-exe.ps1 -ProductVersion` rewrites this
/// line for every package.
pub const APP_VERSION: &str = "0.2.0.7";

/// Map a 32-bit status (an internal code or a relayed child-process code such as `freehand update`'s installer)
/// onto the 8-bit process exit code without letting an out-of-range value truncate to zero and look like success:
/// 256 used to become 0, and a Windows NTSTATUS like 0xC0000135 lost its high bits. Negative codes keep their
/// low byte (`-1` -> 255), matching what Python's `sys.exit(-1)` does; anything else outside 0..=255 is 1.
pub fn exit_status_u8(code: i32) -> u8 {
    if (0..=255).contains(&code) {
        code as u8
    } else if (-255..0).contains(&code) {
        (code & 0xff) as u8
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_version_extends_the_upstream_version() {
        assert!(APP_VERSION == PRODUCT_VERSION || APP_VERSION.starts_with(&format!("{PRODUCT_VERSION}.")));
        assert_eq!(PRODUCT_VERSION, VERSION);
    }

    #[test]
    fn the_product_version_matches_the_workspace_package_version() {
        // `Cargo.toml` (workspace.package.version) and the constants above cannot be made one literal in stable
        // const eval, so this test is the single-source guard: bumping one without the other fails here.
        assert_eq!(PRODUCT_VERSION, env!("CARGO_PKG_VERSION"));
        assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn out_of_range_exit_codes_never_truncate_to_zero() {
        assert_eq!(exit_status_u8(0), 0);
        assert_eq!(exit_status_u8(255), 255);
        assert_eq!(exit_status_u8(256), 1, "256 must not truncate to 0");
        assert_eq!(exit_status_u8(0xC000_0135u32 as i32), 1, "an NTSTATUS keeps failing");
        assert_eq!(exit_status_u8(-1), 255, "Python's sys.exit(-1)");
        assert_eq!(exit_status_u8(-256), 1);
    }
}
