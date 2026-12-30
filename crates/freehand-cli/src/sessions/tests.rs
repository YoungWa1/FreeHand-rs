use super::*;

/// `civil_from_days` on the two instants a test can check without a clock.
#[test]
fn civil_dates_match_the_epoch() {
    assert_eq!(freehand_core::civil::civil_from_days(0), (1970, 1, 1));
    assert_eq!(freehand_core::civil::civil_from_days(19_000), (2022, 1, 8));
}

/// The listing's `f"{n:,}"`: every third digit gets a separator.
#[test]
fn thousands_separates_every_three_digits() {
    assert_eq!(thousands(0), "0");
    assert_eq!(thousands(999), "999");
    assert_eq!(thousands(1_000), "1,000");
    assert_eq!(thousands(1_234_567), "1,234,567");
}
