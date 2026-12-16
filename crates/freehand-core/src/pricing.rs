//! Per-token pricing and model-name normalisation.
//!
//! Ported one-to-one from `agent.py` (`_per_million`, `PRICING`, `base_model`). The rates are produced by the same
//! divisions in the same order, so a cost computed here is the same double the Python runtime shows.

/// A request with more input tokens than this is billed entirely at its "long" rates.
pub const LONG_CONTEXT_ABOVE: u64 = 272_000;

/// The four rates of one price tier, USD **per token**.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rates {
    pub input: f64,
    pub cached_input: f64,
    pub cache_write: f64,
    pub output: f64,
}

const fn per_million(input: f64, cached_input: f64, cache_write: f64, output: f64) -> Rates {
    Rates {
        input: input / 1e6,
        cached_input: cached_input / 1e6,
        cache_write: cache_write / 1e6,
        output: output / 1e6,
    }
}

/// One model's price list: a standard tier and, for some models, a long-context tier.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pricing {
    pub base: Rates,
    pub long: Option<Rates>,
    pub long_above: u64,
}

const fn tier(base: Rates) -> Pricing {
    Pricing {
        base,
        long: None,
        long_above: LONG_CONTEXT_ABOVE,
    }
}

const fn tier_long(base: Rates, long: Rates) -> Pricing {
    Pricing {
        base,
        long: Some(long),
        long_above: LONG_CONTEXT_ABOVE,
    }
}

const fn tier_long_above(base: Rates, long: Rates, long_above: u64) -> Pricing {
    Pricing {
        base,
        long: Some(long),
        long_above,
    }
}

/// Insertion order matters: `base_model`'s suffix search keeps the first of equally long matches.
pub static PRICING: &[(&str, Pricing)] = &[
    (
        "gpt-6.2-astra",
        tier_long(per_million(8.0, 0.40, 10.0, 40.0), per_million(16.0, 0.80, 20.0, 60.0)),
    ),
    (
        "gpt-6.2-sol",
        tier_long(per_million(2.0, 0.10, 2.50, 10.0), per_million(4.0, 0.20, 5.0, 15.0)),
    ),
    (
        "gpt-6.1-sol",
        tier_long(per_million(2.0, 0.10, 2.50, 10.0), per_million(4.0, 0.20, 5.0, 15.0)),
    ),
    (
        "gpt-6.1-terra",
        tier_long(per_million(1.0, 0.05, 1.25, 5.0), per_million(2.0, 0.10, 2.50, 7.50)),
    ),
    (
        "gpt-6-astra",
        tier_long(per_million(10.0, 1.0, 12.50, 50.0), per_million(20.0, 2.0, 25.0, 75.0)),
    ),
    (
        "gpt-6-sol",
        tier_long(per_million(2.0, 0.20, 2.50, 10.0), per_million(4.0, 0.40, 5.0, 15.0)),
    ),
    (
        "gpt-6-luna",
        tier_long(
            per_million(0.10, 0.01, 0.125, 0.50),
            per_million(0.20, 0.02, 0.25, 0.75),
        ),
    ),
    // promotional price
    (
        "gpt-5.6-sol",
        tier_long(per_million(4.0, 0.40, 5.0, 20.0), per_million(8.0, 0.80, 10.0, 30.0)),
    ),
    (
        "gpt-5.6-terra",
        tier_long(per_million(2.0, 0.20, 2.50, 12.0), per_million(4.0, 0.40, 5.0, 18.0)),
    ),
    (
        "gpt-5.6-luna",
        tier_long(per_million(0.20, 0.02, 0.25, 1.20), per_million(0.40, 0.04, 0.50, 1.80)),
    ),
    // Anthropic list prices (read 2026-10-06): input, cache read, 5-minute cache write, output.
    ("claude-fable-5-2", tier(per_million(8.0, 0.20, 10.0, 40.0))),
    ("claude-fable-5-1", tier(per_million(10.0, 0.25, 12.50, 50.0))),
    ("claude-fable-5", tier(per_million(10.0, 1.0, 12.50, 50.0))),
    ("claude-opus-5-5", tier(per_million(4.0, 0.20, 5.0, 20.0))),
    ("claude-opus-5", tier(per_million(5.0, 0.50, 6.25, 25.0))),
    ("claude-opus-4-8", tier(per_million(5.0, 0.50, 6.25, 25.0))),
    ("claude-opus-4-7", tier(per_million(5.0, 0.50, 6.25, 25.0))),
    ("claude-opus-4-6", tier(per_million(5.0, 0.50, 6.25, 25.0))),
    ("claude-sonnet-4-6", tier(per_million(3.0, 0.30, 3.75, 15.0))),
    ("claude-sonnet-5-5", tier(per_million(2.0, 0.20, 2.50, 10.0))),
    ("claude-sonnet-5", tier(per_million(2.0, 0.20, 2.50, 10.0))),
    (
        "claude-haiku-5-5",
        tier_long_above(
            per_million(0.10, 0.01, 0.125, 0.50),
            per_million(0.50, 0.05, 0.625, 2.50),
            100_000,
        ),
    ),
    ("claude-haiku-4-5", tier(per_million(1.0, 0.10, 1.25, 5.0))),
    ("claude-sonnet-4-5", tier(per_million(3.0, 0.30, 3.75, 15.0))),
    ("claude-opus-4-5", tier(per_million(5.0, 0.50, 6.25, 25.0))),
    // Google Gemini, DeepSeek, Moonshot/Kimi, Z.ai/GLM, MiniMax, xAI: input, cache read, cache write, output.
    ("gemini-4-neon", tier(per_million(3.00, 0.15, 3.00, 15.00))),
    ("gemini-4-hydrogen", tier(per_million(1.50, 0.075, 1.50, 7.50))),
    ("gemini-4-carbon", tier(per_million(2.00, 0.10, 2.00, 10.00))),
    ("gemini-4-argon", tier(per_million(2.00, 0.10, 2.00, 10.00))),
    (
        "gemini-2.5-pro",
        tier_long_above(
            per_million(1.25, 0.125, 1.25, 10.0),
            per_million(2.50, 0.25, 2.50, 15.0),
            200_000,
        ),
    ),
    ("gemini-2.5-flash", tier(per_million(0.30, 0.03, 0.30, 2.50))),
    ("gemini-2.5-flash-lite", tier(per_million(0.10, 0.01, 0.10, 0.40))),
    ("deepseek-v4-pro", tier(per_million(0.66, 0.022, 0.66, 1.98))),
    ("deepseek-v4.1-flash", tier(per_million(0.15, 0.003, 0.15, 0.60))),
    ("deepseek-v4-flash", tier(per_million(0.15, 0.003, 0.15, 0.60))),
    ("deepseek-chat", tier(per_million(0.28, 0.028, 0.28, 0.42))),
    ("deepseek-reasoner", tier(per_million(0.28, 0.028, 0.28, 0.42))),
    ("kimi-k3.1-pro", tier(per_million(2.00, 0.20, 2.00, 10.00))),
    ("kimi-k3", tier(per_million(2.00, 0.20, 3.00, 10.00))),
    ("kimi-k2.7-code", tier(per_million(0.60, 0.10, 0.60, 3.50))),
    ("kimi-k2.6", tier(per_million(0.60, 0.10, 0.60, 3.00))),
    ("qwen3.8-max", tier(per_million(2.00, 0.25, 2.50, 6.00))),
    ("qwen3.8-flash", tier(per_million(0.15, 0.016, 0.20, 0.47))),
    ("glm-5.3", tier(per_million(1.40, 0.26, 1.40, 4.40))),
    ("glm-5", tier(per_million(1.00, 0.20, 1.00, 3.20))),
    ("glm-4.7", tier(per_million(0.60, 0.11, 0.60, 2.20))),
    (
        "minimax-m3",
        tier_long_above(
            per_million(0.30, 0.06, 0.30, 1.20),
            per_million(0.60, 0.12, 0.60, 2.40),
            512_000,
        ),
    ),
    ("minimax-m3.1-flash", tier(per_million(0.15, 0.015, 0.15, 0.60))),
    ("mistral-large-4", tier(per_million(0.70, 0.07, 0.70, 2.10))),
    ("gpt-oss-120b", tier(per_million(0.15, 0.075, 0.15, 0.60))),
    (
        "grok-4.7",
        tier_long_above(
            per_million(2.00, 0.50, 2.00, 6.00),
            per_million(4.00, 1.00, 4.00, 12.00),
            200_000,
        ),
    ),
    ("grok-4", tier(per_million(3.00, 0.75, 3.00, 15.00))),
];

/// Harbor's flat prices, `$10 / $1 / $50` per million tokens (`harbor.FreehandAgent._config`).
///
/// These are the literals of the Python dict, not `per_million(10.0, 1.0, 10.0, 50.0)` re-derived: upstream
/// multiplies by exactly these doubles, so the bits the benchmark records are the bits here.
pub const HARBOR_INPUT: f64 = 1e-5;
pub const HARBOR_CACHED_INPUT: f64 = 1e-6;
pub const HARBOR_OUTPUT: f64 = 5e-5;
/// Harbor's dict has no `cache_write` key, and `agent.Agent.sending` falls back to the input rate for it.
pub const HARBOR_CACHE_WRITE: f64 = HARBOR_INPUT;

/// Harbor's price list with **no long tier** (`long: None`): every long-context branch in this crate is inert
/// for it, which is why a 2M-token request is still billed at the flat rate.
pub const HARBOR: Pricing = Pricing {
    base: Rates {
        input: HARBOR_INPUT,
        cached_input: HARBOR_CACHED_INPUT,
        cache_write: HARBOR_CACHE_WRITE,
        output: HARBOR_OUTPUT,
    },
    long: None,
    long_above: LONG_CONTEXT_ABOVE,
};

/// One call's token counts, as `agent.Agent.call_model` reads them out of a response's `usage`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub cached: u64,
    pub written: u64,
    pub output: u64,
}

/// A cost and whether it is known at all: `meta.cost_known` upstream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cost {
    pub usd: f64,
    pub known: bool,
}

impl Usage {
    /// Input neither read from nor written to the prompt cache (`agent.Agent.call_model`; `max(..., 0)` there).
    pub fn plain(&self) -> u64 {
        self.input.saturating_sub(self.cached).saturating_sub(self.written)
    }
}

/// `agent.Agent.call_model`: one rate tier applied to the four buckets.
pub fn cost_at(rates: &Rates, usage: &Usage) -> f64 {
    usage.plain() as f64 * rates.input
        + usage.cached as f64 * rates.cached_input
        + usage.written as f64 * rates.cache_write
        + usage.output as f64 * rates.output
}

/// Harbor's cost: always flat, always known.
///
/// The long tier cannot apply here, and that is structural rather than a flag: `harbor.FreehandAgent._config` pins
/// `pricing_per_token` to a dict with no `long` key, and `agent.LONG_CONTEXT_ABOVE` only consults `pr["long"]` when
/// `pr.get("long")` is truthy. No threshold is read, so even `input > LONG_CONTEXT_ABOVE` stays flat.
/// `known` is `true` because `pr` is never falsy on this path: `agent.LONG_CONTEXT_ABOVE` takes the `if pr:` arm and
/// `agent.LONG_CONTEXT_ABOVE` (the only place that clears `cost_known`) is unreachable.
pub fn harbor_cost(usage: &Usage) -> Cost {
    Cost {
        usd: cost_at(&HARBOR.base, usage),
        known: true,
    }
}

/// The built-in table's cost, long tier included: the path ordinary models still take (`agent.Agent.call_model`).
/// `None` when the model has no built-in price (the caller then falls back to a price the service reported).
pub fn table_cost(model: &str, usage: &Usage) -> Option<Cost> {
    let pricing = lookup(&base_model(model))?;
    let rates = match pricing.long {
        Some(long) if usage.input > pricing.long_above => long,
        _ => pricing.base,
    };
    Some(Cost {
        usd: cost_at(&rates, usage),
        known: true,
    })
}

/// Python's `round(x, 6)`, which `agent.Agent.account` applies to the running `cost_usd`.
///
/// Both sides round the exact decimal expansion correctly with ties to even, so this is the same double.
pub fn round6(value: f64) -> f64 {
    format!("{value:.6}").parse().unwrap_or(value)
}

/// The built-in price for an already-normalised (lower-case) model name.
pub fn lookup(name: &str) -> Option<&'static Pricing> {
    PRICING.iter().find(|(k, _)| *k == name).map(|(_, v)| v)
}

/// Family prefixes stripped by [`base_model`], in the order the Python runtime tries them.
const FAMILIES: [&str; 8] = [
    "claude-",
    "gemini-",
    "deepseek-",
    "kimi-",
    "qwen",
    "glm-",
    "minimax-",
    "grok-",
];

/// The model's own name without a gateway or provider prefix: `gw-gpt-6-astra` -> `gpt-6-astra`.
///
/// Mirrors the Python string surgery exactly: split at the first `@`, keep the last `/` segment, cut at the first
/// `:`, lower-case, prefer an exact table hit, then the first family prefix, then the longest `-`-suffixed key.
pub fn base_model(model: &str) -> String {
    let name = model.split('@').next().unwrap_or("");
    let after_slash = name.rsplit('/').next().unwrap_or("");
    let slug = after_slash.split(':').next().unwrap_or("");
    let low = slug.to_lowercase();
    if lookup(&low).is_some() {
        return low;
    }
    for fam in FAMILIES {
        if let Some(i) = low.find(fam) {
            return low[i..].to_string();
        }
    }
    let mut best: Option<&str> = None;
    for (k, _) in PRICING {
        if low.ends_with(&format!("-{k}")) && best.is_none_or(|b| k.len() > b.len()) {
            best = Some(k);
        }
    }
    best.unwrap_or(slug).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_keeps_every_model_with_its_long_threshold() {
        assert_eq!(PRICING.len(), 52);
        assert_eq!(lookup("gpt-6-astra").unwrap().long_above, 272_000);
        assert_eq!(lookup("claude-haiku-5-5").unwrap().long_above, 100_000);
        assert_eq!(lookup("minimax-m3").unwrap().long_above, 512_000);
        assert_eq!(lookup("grok-4.7").unwrap().long_above, 200_000);
    }

    #[test]
    fn rates_are_divisions_not_literals() {
        // 0.1/1e6 and the literal 1e-7 differ by one ulp; the division is what the Python table does.
        let r = per_million(0.10, 0.01, 0.125, 0.50);
        assert_eq!(r.input.to_bits(), (0.10f64 / 1e6).to_bits());
        assert_ne!(r.input.to_bits(), 1e-7f64.to_bits());
    }

    #[test]
    fn harbor_is_flat_ten_one_fifty() {
        // $10 / $1 / $50 per million tokens; cache_write has no entry and falls back to input.
        assert_eq!(HARBOR_INPUT.to_bits(), 1e-5f64.to_bits());
        assert_eq!(HARBOR_CACHED_INPUT.to_bits(), 1e-6f64.to_bits());
        assert_eq!(HARBOR_OUTPUT.to_bits(), 5e-5f64.to_bits());
        assert_eq!(HARBOR_CACHE_WRITE.to_bits(), HARBOR_INPUT.to_bits());
        // The table divides, so check the two spellings agree bit-for-bit (10/1e6 == 1e-5).
        let divided = per_million(10.0, 1.0, 10.0, 50.0);
        assert_eq!(divided.input.to_bits(), HARBOR_INPUT.to_bits());
        assert_eq!(divided.cached_input.to_bits(), HARBOR_CACHED_INPUT.to_bits());
        assert_eq!(divided.output.to_bits(), HARBOR_OUTPUT.to_bits());
    }

    #[test]
    fn harbor_has_no_long_tier() {
        assert!(HARBOR.long.is_none());
        let one_million = Usage {
            input: 1_000_000,
            ..Usage::default()
        };
        assert_eq!(harbor_cost(&one_million).usd, 10.0);
        let big = Usage {
            input: 4_000_000,
            cached: 1_000_000,
            written: 1_000_000,
            output: 1_000_000,
        };
        // 2M plain * 1e-5 + 1M cached * 1e-6 + 1M written * 1e-5 + 1M out * 5e-5
        let expected: f64 = 2_000_000.0 * 1e-5 + 1_000_000.0 * 1e-6 + 1_000_000.0 * 1e-5 + 1_000_000.0 * 5e-5;
        assert_eq!(harbor_cost(&big).usd.to_bits(), expected.to_bits());
        assert!(harbor_cost(&big).known);
    }

    #[test]
    fn ordinary_models_keep_their_long_tier() {
        let under = Usage {
            input: 100_000,
            ..Usage::default()
        };
        // gpt-6-astra: base $10/M input, long $20/M above 272_000.
        assert_eq!(table_cost("gpt-6-astra", &under).unwrap().usd, 1.0);
        let long = Usage {
            input: 400_000,
            ..Usage::default()
        };
        let priced = table_cost("gpt-6-astra", &long).unwrap();
        let expected: f64 = 400_000.0 * 2e-5;
        assert_eq!(priced.usd.to_bits(), expected.to_bits());
        assert!(table_cost("totally-unknown-model", &base_usage()).is_none());
    }

    fn base_usage() -> Usage {
        Usage {
            input: 1_000,
            ..Usage::default()
        }
    }

    #[test]
    fn round6_matches_pythons_round() {
        assert_eq!(round6(5.6), 5.6);
        assert_eq!(round6(2.72), 2.72);
        assert_eq!(round6(0.0), 0.0);
        // 0.1 + 0.2 = 0.30000000000000004 upstream too; round(_, 6) normalises it.
        assert_eq!(round6(0.1 + 0.2), 0.3);
    }

    #[test]
    fn base_model_strips_gateway_prefixes() {
        assert_eq!(base_model("gw-gpt-6-astra"), "gpt-6-astra");
        assert_eq!(base_model("deepseek/deepseek-reasoner"), "deepseek-reasoner");
        assert_eq!(base_model("my-gateway-claude-opus-5-5"), "claude-opus-5-5");
        assert_eq!(base_model("gw/gpt-6-astra@team-a"), "gpt-6-astra");
        assert_eq!(base_model("totally-unknown"), "totally-unknown");
        assert_eq!(base_model(""), "");
    }
}
