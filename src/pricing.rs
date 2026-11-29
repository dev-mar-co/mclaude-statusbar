//! Offline price table (REQ-3). Integer arithmetic only: a price in micro-USD per MTok
//! multiplied by a token count is exactly a number of picodollars.
//! Source: https://platform.claude.com/docs/en/about-claude/pricing

use crate::hash::fnv64;

pub const PRICES_AS_OF: &str = "2026-11-06";

const HAIKU_TIER_PROMPT_LIMIT: u64 = 100_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
}

impl Usage {
    /// Tokens shown to the user: cache reads repeat the context on every turn, so they
    /// are billed but not displayed (see the spec glossary).
    pub fn displayed_tokens(&self) -> u64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h
    }

    fn prompt(&self) -> u64 {
        self.input + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    pub fast: bool,
    pub geo_us: bool,
}

#[derive(Clone, Copy)]
struct Rates {
    input: u64,
    output: u64,
    write_5m: u64,
    write_1h: u64,
    read: u64,
}

#[derive(Clone, Copy)]
struct Model {
    key: u32,
    rates: Rates,
    /// Rates above HAIKU_TIER_PROMPT_LIMIT, when the model has a long-prompt tier.
    long_prompt: Option<Rates>,
    fast_eligible: bool,
    geo_eligible: bool,
}

/// Rates in USD cents per MTok would lose the sub-cent prices, so use micro-USD.
const fn rates(input: u64, output: u64, write_5m: u64, write_1h: u64, read: u64) -> Rates {
    Rates { input, output, write_5m, write_1h, read }
}

const FABLE_5_1: Rates = rates(10_000_000, 50_000_000, 12_500_000, 20_000_000, 250_000);
const FABLE_5: Rates = rates(10_000_000, 50_000_000, 12_500_000, 20_000_000, 1_000_000);
const OPUS_5_5: Rates = rates(4_000_000, 20_000_000, 5_000_000, 8_000_000, 200_000);
const OPUS_5: Rates = rates(5_000_000, 25_000_000, 6_250_000, 10_000_000, 500_000);
const SONNET_5_5: Rates = rates(2_000_000, 10_000_000, 2_500_000, 4_000_000, 100_000);
const SONNET_5: Rates = rates(2_000_000, 10_000_000, 2_500_000, 4_000_000, 200_000);
const SONNET_4: Rates = rates(3_000_000, 15_000_000, 3_750_000, 6_000_000, 300_000);
const HAIKU_5_5: Rates = rates(100_000, 500_000, 125_000, 200_000, 10_000);
const HAIKU_5_5_LONG: Rates = rates(500_000, 2_500_000, 625_000, 1_000_000, 50_000);
const HAIKU_4_5: Rates = rates(1_000_000, 5_000_000, 1_250_000, 2_000_000, 100_000);

const fn model(id: &str, rates: Rates, fast_eligible: bool, geo_eligible: bool) -> Model {
    Model { key: key_of(id.as_bytes()), rates, long_prompt: None, fast_eligible, geo_eligible }
}

const MODELS: &[Model] = &[
    model("claude-opus-5-5", OPUS_5_5, true, true),
    model("claude-sonnet-5-5", SONNET_5_5, false, true),
    Model {
        key: key_of(b"claude-haiku-5-5"),
        rates: HAIKU_5_5,
        long_prompt: Some(HAIKU_5_5_LONG),
        fast_eligible: false,
        geo_eligible: true,
    },
    model("claude-fable-5-1", FABLE_5_1, false, true),
    model("claude-mythos-5-1", FABLE_5_1, false, true),
    model("claude-fable-5", FABLE_5, false, true),
    model("claude-mythos-5", FABLE_5, false, true),
    model("claude-opus-5", OPUS_5, true, true),
    model("claude-opus-4-8", OPUS_5, true, true),
    model("claude-opus-4-7", OPUS_5, false, true),
    model("claude-opus-4-6", OPUS_5, false, true),
    model("claude-opus-4-5", OPUS_5, false, false),
    model("claude-sonnet-5", SONNET_5, false, true),
    model("claude-sonnet-4-6", SONNET_4, false, true),
    model("claude-sonnet-4-5", SONNET_4, false, false),
    model("claude-haiku-4-5", HAIKU_4_5, false, false),
];

const fn key_of(id: &[u8]) -> u32 {
    let hash = fnv64(id);
    (hash ^ (hash >> 32)) as u32
}

/// Removes the `[1m]` context suffix and a `-YYYYMMDD` date suffix.
fn normalize(raw: &str) -> &str {
    let id = raw.split('[').next().unwrap_or(raw);
    match id.rsplit_once('-') {
        Some((head, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => id,
    }
}

/// Stable key stored in the state file instead of the model name.
pub fn model_key(raw: &str) -> u32 {
    key_of(normalize(raw).as_bytes())
}

/// Cost in picodollars, or None when the model is not in the table (REQ-5).
pub fn cost_pico(key: u32, usage: &Usage, flags: Flags) -> Option<u128> {
    let model = MODELS.iter().find(|m| m.key == key)?;
    let rates = match model.long_prompt {
        Some(long) if usage.prompt() > HAIKU_TIER_PROMPT_LIMIT => long,
        _ => model.rates,
    };
    let tokens = |count: u64, rate: u64| u128::from(count) * u128::from(rate);
    let mut total = tokens(usage.input, rates.input)
        + tokens(usage.output, rates.output)
        + tokens(usage.cache_write_5m, rates.write_5m)
        + tokens(usage.cache_write_1h, rates.write_1h)
        + tokens(usage.cache_read, rates.read);
    if flags.fast && model.fast_eligible {
        total *= 2;
    }
    if flags.geo_us && model.geo_eligible {
        total = total * 11 / 10;
    }
    Some(total)
}
