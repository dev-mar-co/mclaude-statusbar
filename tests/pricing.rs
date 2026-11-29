//! REQ-3, REQ-5. Expected values were computed by hand from the official pricing page
//! (2026-11-06), never from the table in src/pricing.rs.

use mclaude_statusbar::pricing::{Flags, Usage, cost_pico, model_key};

const M: u64 = 1_000_000;
const STD: Flags = Flags { fast: false, geo_us: false };

/// Dollars to picodollars.
fn usd(value: f64) -> u128 {
    (value * 1e12).round() as u128
}

fn cost(model: &str, usage: Usage, flags: Flags) -> Option<u128> {
    cost_pico(model_key(model), &usage, flags)
}

#[test]
fn req_3_every_table_row_sums_to_hand_computed_total() {
    let one_of_each = Usage { input: M, output: M, cache_write_5m: M, cache_write_1h: M, cache_read: M };
    let rows: [(&str, f64); 18] = [
        ("claude-fable-5-1", 92.75),
        ("claude-mythos-5-1", 92.75),
        ("claude-fable-5", 93.5),
        ("claude-mythos-5", 93.5),
        ("claude-opus-5-5", 37.2),
        ("claude-opus-5", 46.75),
        ("claude-opus-4-8", 46.75),
        ("claude-opus-4-7", 46.75),
        ("claude-opus-4-6", 46.75),
        ("claude-opus-4-5", 46.75),
        ("claude-sonnet-5-5", 18.6),
        ("claude-sonnet-5", 18.7),
        ("claude-sonnet-4-6", 28.05),
        ("claude-sonnet-4-5", 28.05),
        ("claude-haiku-4-5", 9.35),
        ("claude-opus-5-5[1m]", 37.2),
        ("claude-opus-4-5-20251101", 46.75),
        ("claude-sonnet-5-5[1m]", 18.6),
    ];
    for (model, total) in rows {
        assert_eq!(cost(model, one_of_each, STD), Some(usd(total)), "{model}");
    }
}

#[test]
fn req_3_each_field_uses_its_own_price() {
    let base = Usage::default();
    let cases = [
        (Usage { input: M, ..base }, 4.0),
        (Usage { output: M, ..base }, 20.0),
        (Usage { cache_write_5m: M, ..base }, 5.0),
        (Usage { cache_write_1h: M, ..base }, 8.0),
        (Usage { cache_read: M, ..base }, 0.2),
    ];
    for (usage, expected) in cases {
        assert_eq!(cost("claude-opus-5-5", usage, STD), Some(usd(expected)), "{usage:?}");
    }
}

#[test]
fn req_3_sonnet_5_5_cache_read_follows_pricing_page() {
    let usage = Usage { cache_read: M, ..Usage::default() };
    assert_eq!(cost("claude-sonnet-5-5", usage, STD), Some(usd(0.10)));
}

#[test]
fn req_3_haiku_5_5_tier_boundary_counts_whole_prompt() {
    let at_limit = Usage { input: 50_000, cache_read: 50_000, ..Usage::default() };
    assert_eq!(cost("claude-haiku-5-5", at_limit, STD), Some(usd(0.0055)));

    let over = Usage { input: 50_000, cache_read: 50_001, ..Usage::default() };
    assert_eq!(cost("claude-haiku-5-5", over, STD), Some(27_500_050_000));

    // Cache writes count toward the prompt length, and output does not.
    let writes = Usage { input: 1, cache_write_1h: 100_000, ..Usage::default() };
    assert_eq!(cost("claude-haiku-5-5", writes, STD), Some(usd(0.1000005)));
    let output_only = Usage { input: 100_000, output: M, ..Usage::default() };
    assert_eq!(cost("claude-haiku-5-5", output_only, STD), Some(usd(0.51)));
}

#[test]
fn req_3_fast_doubles_all_categories_on_eligible_models() {
    let fast = Flags { fast: true, geo_us: false };
    let usage = Usage { input: M, output: M, ..Usage::default() };
    assert_eq!(cost("claude-opus-5-5", usage, fast), Some(usd(48.0)));
    assert_eq!(cost("claude-opus-5", usage, fast), Some(usd(60.0)));
    assert_eq!(cost("claude-opus-4-8", usage, fast), Some(usd(60.0)));
    let read = Usage { cache_read: M, ..Usage::default() };
    assert_eq!(cost("claude-opus-5-5", read, fast), Some(usd(0.40)));
}

#[test]
fn req_3_fast_is_ignored_on_ineligible_models() {
    let fast = Flags { fast: true, geo_us: false };
    let usage = Usage { input: M, output: M, ..Usage::default() };
    assert_eq!(cost("claude-sonnet-5-5", usage, fast), Some(usd(12.0)));
    assert_eq!(cost("claude-opus-4-7", usage, fast), Some(usd(30.0)));
}

#[test]
fn req_3_us_geo_applies_only_from_4_6_onward() {
    let geo = Flags { fast: false, geo_us: true };
    let usage = Usage { input: M, ..Usage::default() };
    assert_eq!(cost("claude-opus-5-5", usage, geo), Some(usd(4.4)));
    assert_eq!(cost("claude-sonnet-4-6", usage, geo), Some(usd(3.3)));
    assert_eq!(cost("claude-opus-4-5", usage, geo), Some(usd(5.0)));
    assert_eq!(cost("claude-haiku-4-5", usage, geo), Some(usd(1.0)));
}

#[test]
fn req_3_fast_and_geo_stack() {
    let both = Flags { fast: true, geo_us: true };
    let usage = Usage { input: M, ..Usage::default() };
    assert_eq!(cost("claude-opus-5-5", usage, both), Some(usd(8.8)));
}

#[test]
fn req_5_unknown_and_retired_models_have_no_price() {
    let usage = Usage { input: M, ..Usage::default() };
    for model in ["claude-opus-4-1", "claude-opus-4", "claude-sonnet-4", "gpt-x", "", "claude-future-9"] {
        assert_eq!(cost(model, usage, STD), None, "{model}");
    }
}

#[test]
fn req_3_suffixes_combine_and_non_ascii_ids_do_not_panic() {
    let usage = Usage { input: M, ..Usage::default() };
    assert_eq!(cost("claude-opus-4-5-20251101[1m]", usage, STD), Some(usd(5.0)));
    for model in ["ééééééééé", "aéééééééééé", "é-20251101", "日本語のモデル名です"] {
        assert_eq!(cost(model, usage, STD), None, "{model}");
    }
}
