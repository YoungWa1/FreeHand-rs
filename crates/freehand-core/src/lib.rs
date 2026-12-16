//! Shared contracts of the FreeHand Rust port.
//!
//! Everything here is a one-to-one port of `src/freehand/runtime/agent.py`'s pure layer. Behaviour is not "close
//! to" the Python original: it is checked against fixtures the original produces (`tools/gen_fixtures.py`), so the
//! two runtimes cannot drift apart silently.

pub mod activity;
pub mod config;
pub mod copilot;
pub mod fsutil;
pub mod hash;
pub mod jsonnum;
pub mod jsonpy;
pub mod lock;
pub mod modelmetadata;
pub mod paths;
pub mod pricing;
pub mod prompt;
pub mod py;
pub mod text;
pub mod tokens;
pub mod tools;
pub mod win;

pub use config::{default_config, Config};
pub use paths::{compare_key, normalize_path, resolve as resolve_path, same_path, strip_verbatim};
pub use pricing::{
    base_model, harbor_cost, lookup as lookup_pricing, round6, table_cost, Cost, Pricing, Rates, Usage, HARBOR,
    HARBOR_CACHED_INPUT, HARBOR_CACHE_WRITE, HARBOR_INPUT, HARBOR_OUTPUT, LONG_CONTEXT_ABOVE, PRICING,
};
pub use tools::{invalid_arguments, tool_specs};

/// The runtime version, mirrored by the Python reader and by `Cargo.toml`.
pub const VERSION: &str = "0.1.5";
pub const PRODUCT_VERSION: &str = "0.1.5";
