use super::*;

#[test]
fn proxy_user_info_is_masked_up_to_the_last_at() {
    assert_eq!(proxy_display("http://alice:s3cret@proxy:8080"), "http://***@proxy:8080");
    // A password may contain '@' unencoded; everything up to the last one is user information.
    assert_eq!(proxy_display("socks5://u:p@ss@host:1080"), "socks5://***@host:1080");
    // No user information, or no scheme: shown as written.
    assert_eq!(proxy_display("http://proxy:8080"), "http://proxy:8080");
    assert_eq!(proxy_display("proxy:8080"), "proxy:8080");
}

#[test]
fn bytes_use_the_upstream_units_and_ceiling() {
    assert_eq!(fmt_bytes(0), "0 B");
    assert_eq!(fmt_bytes(1023), "1023 B");
    assert_eq!(fmt_bytes(1024), "1.0 KB");
    assert_eq!(fmt_bytes(1536), "1.5 KB");
    assert_eq!(fmt_bytes(1024 * 1024), "1.0 MB");
    assert_eq!(fmt_bytes(1024 * 1024 * 1024), "1.0 GB");
    // GB is the ceiling: no TB, the value keeps growing instead.
    assert_eq!(fmt_bytes(2 * 1024 * 1024 * 1024), "2.0 GB");
}

#[test]
fn prices_are_shown_per_million_with_two_decimals() {
    let astra = lookup_pricing("gpt-6-astra").unwrap();
    let row = pricing_row("gpt-6-astra", astra);
    assert!(row.starts_with("gpt-6-astra"));
    assert!(row.contains("10.00"));
    assert!(row.contains("long 20.00/2.00/25.00/75.00 above 272000"), "{row}");
    let flat = lookup_pricing("claude-opus-4-6").unwrap();
    assert!(!pricing_row("claude-opus-4-6", flat).contains("long"));
}

#[test]
fn the_provider_filter_folds_api_names_and_vendors() {
    assert_eq!(provider_filter("Anthropic").unwrap(), Some("anthropic"));
    assert_eq!(provider_filter("openai-chat").unwrap(), Some("openai"));
    assert_eq!(provider_filter("zai").unwrap(), Some("glm"));
    assert_eq!(provider_filter("all").unwrap(), None);
    assert!(provider_filter("nope").is_err());
    assert_eq!(family_of("gpt-oss-120b"), "openai");
    assert_eq!(family_of("grok-4.7"), "xai");
    assert_eq!(family_of("claude-opus-5-5"), "anthropic");
}

#[test]
fn the_stats_table_keeps_the_upstream_column_widths() {
    let mut totals = Totals::default();
    totals.add("s1", Some("gpt-6-astra"), 2, 1_000_000, 500_000, 0, 100_000, Some(12.5));
    let rows = report(&[("Freehand|gpt-6-astra".to_string(), totals)], false);
    assert_eq!(
        rows[0],
        "          sessions   calls     input  cached    output  est. cost at API prices"
    );
    assert_eq!(
        rows[1],
        "Freehand         1       2     1.00M     50%    0.100M  $12.50"
    );
}

#[test]
fn an_unpriced_model_is_counted_not_priced() {
    let mut totals = Totals::default();
    totals.add("s1", Some("unknown-model"), 1, 2_000, 0, 0, 10, None);
    assert_eq!(totals.unpriced, 2_000);
    assert_eq!(totals.cost, 0.0);
    let rows = report(&[("Freehand|unknown-model".to_string(), totals)], true);
    assert_eq!(
        rows[0],
        "                          sessions   calls     input  cached    output  est. cost at API prices"
    );
    assert!(rows[1].starts_with("Freehand · unknown-model"), "{}", rows[1]);
    assert!(rows[1].ends_with("$0.00 + unpriced"), "{}", rows[1]);
}
