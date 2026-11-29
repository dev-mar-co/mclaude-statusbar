//! Formats the single output line. Everything originating from input is sanitized here.

use crate::input::Input;

const SEPARATOR: &str = " │ ";
const MAX_MODEL_CHARS: usize = 40;
const CONTEXT_BAR_WIDTH: usize = 10;
const BAR_WIDTH: usize = 5;
const GREEN_UP_TO: f64 = 60.0;
const YELLOW_UP_TO: f64 = 85.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub tokens: u64,
    pub pico_usd: u128,
    /// At least one message used a model without a known price (REQ-5).
    pub unknown_cost: bool,
}

pub struct View<'a> {
    pub input: &'a Input,
    pub session: Option<Totals>,
    pub today: Option<Totals>,
    pub week: Option<Totals>,
    pub sandbox_full: bool,
    pub scanning: bool,
    pub color: bool,
}

/// Drops control characters and bidi overrides, which could rewrite the terminal (NFR-5).
pub fn sanitize(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(max_chars)
        .collect()
}

fn trim_decimal(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
}

/// `999`, `1.5k`, `420k`, `1.2M`, `1G`.
pub fn tokens(count: u64) -> String {
    const UNITS: [(f64, &str); 3] = [(1e9, "G"), (1e6, "M"), (1e3, "k")];
    let value = count as f64;
    for (scale, unit) in UNITS {
        // Round up to the next unit instead of ever printing "1000k".
        if value >= scale * 0.9995 {
            let scaled = value / scale;
            return if scaled >= 100.0 {
                format!("{scaled:.0}{unit}")
            } else {
                format!("{}{unit}", trim_decimal(scaled))
            };
        }
    }
    count.to_string()
}

/// Rounded to the nearest block, but any usage shows at least one and it never overflows.
fn bar(percent: f64, width: usize) -> String {
    let filled = (percent / 100.0 * width as f64).round() as usize;
    let filled = filled.clamp(usize::from(percent > 0.0), width);
    format!("{}{}", "▓".repeat(filled), "░".repeat(width - filled))
}

/// A bar for a real limit: its color tells how close the limit is.
fn limit_bar(percent: f64, width: usize, color: bool) -> String {
    let blocks = bar(percent, width);
    if !color {
        return blocks;
    }
    let code = match percent {
        p if p <= GREEN_UP_TO => "32",
        p if p <= YELLOW_UP_TO => "33",
        _ => "31",
    };
    format!("\u{1b}[{code}m{blocks}\u{1b}[0m")
}

/// A bar for the share of a wider window. Uncolored: being full is not a warning.
fn share_bar(part: &Totals, whole: Option<&Totals>) -> String {
    let whole = whole.map_or(0, |t| t.pico_usd);
    let percent = if whole == 0 { 0.0 } else { part.pico_usd as f64 / whole as f64 * 100.0 };
    bar(percent, BAR_WIDTH)
}

fn usd(totals: &Totals) -> String {
    let cents = (totals.pico_usd + 5_000_000_000) / 10_000_000_000;
    let lower_bound = if totals.unknown_cost { "≥" } else { "" };
    format!("{lower_bound}${}.{:02}", cents / 100, cents % 100)
}

fn context(input: &Input, color: bool) -> String {
    let Some(percent) = input.context_percent else {
        return "ctx --".to_owned();
    };
    let mut segment = format!("ctx {} {percent:.0}%", limit_bar(percent, CONTEXT_BAR_WIDTH, color));
    if let Some(size) = input.context_size {
        let used = input.context_used.unwrap_or((size as f64 * percent / 100.0) as u64);
        segment.push_str(&format!(" {}/{}", tokens(used), tokens(size)));
    }
    segment
}

fn limits(input: &Input, color: bool) -> Option<String> {
    let windows: Vec<String> = [("5h", input.limit_5h), ("7d", input.limit_7d)]
        .into_iter()
        .filter_map(|(name, value)| value.map(|v| format!("{name} {} {v:.0}%", limit_bar(v, BAR_WIDTH, color))))
        .collect();
    (!windows.is_empty()).then(|| windows.join(" "))
}

pub fn line(view: &View) -> String {
    let ellipsis = if view.scanning { "…" } else { "" };
    let session = match &view.session {
        Some(t) => format!("sess {} {} {}{ellipsis}", share_bar(t, view.today.as_ref()), tokens(t.tokens), usd(t)),
        None => "sess --".to_owned(),
    };
    let today = match &view.today {
        Some(t) => format!("hoje {} {}{ellipsis}", share_bar(t, view.week.as_ref()), usd(t)),
        None => "hoje --".to_owned(),
    };
    let week = match &view.week {
        Some(t) => format!("7d {}{ellipsis}", usd(t)),
        None => "7d --".to_owned(),
    };
    let model = view.input.model.as_deref().map(|m| sanitize(m, MAX_MODEL_CHARS)).filter(|m| !m.is_empty());

    let mut segments = Vec::with_capacity(8);
    if !view.sandbox_full {
        segments.push("⚠sbx".to_owned());
    }
    segments.push(model.unwrap_or_else(|| "?".to_owned()));
    segments.push(context(view.input, view.color));
    segments.push(session);
    segments.push(today);
    segments.push(week);
    segments.extend(limits(view.input, view.color));
    segments.join(SEPARATOR)
}
