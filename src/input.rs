//! Tolerant reader for the status line JSON. Every field is optional and a wrong type
//! only loses that field, so one bad value never blanks the status line (REQ-8).

use serde_json::Value;

/// More than any legitimate payload; anything larger fails to parse and degrades to `?`.
pub const MAX_INPUT_BYTES: u64 = 1 << 20;
/// Values above 100 can be legitimate, but nothing sane reaches this.
const MAX_PERCENT: f64 = 1000.0;

#[derive(Debug, Default, Clone)]
pub struct Input {
    pub model: Option<String>,
    pub session_id: Option<String>,
    pub transcript_path: Option<String>,
    pub context_percent: Option<f64>,
    pub context_size: Option<u64>,
    pub context_used: Option<u64>,
    pub limit_5h: Option<f64>,
    pub limit_7d: Option<f64>,
}

fn string_at(value: &Value, pointer: &str) -> Option<String> {
    value.pointer(pointer)?.as_str().map(str::to_owned)
}

fn percent_at(value: &Value, pointer: &str) -> Option<f64> {
    value.pointer(pointer)?.as_f64().filter(|p| (0.0..=MAX_PERCENT).contains(p))
}

pub fn parse(bytes: &[u8]) -> Input {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return Input::default();
    };
    let usage = |name: &str| value.pointer(&format!("/context_window/current_usage/{name}")).and_then(Value::as_u64);
    let context_used = match (
        usage("input_tokens"),
        usage("cache_creation_input_tokens"),
        usage("cache_read_input_tokens"),
    ) {
        (None, None, None) => None,
        (input, creation, read) => Some(input.unwrap_or(0).saturating_add(creation.unwrap_or(0)).saturating_add(read.unwrap_or(0))),
    };
    Input {
        model: string_at(&value, "/model/display_name").or_else(|| string_at(&value, "/model/id")),
        session_id: string_at(&value, "/session_id"),
        transcript_path: string_at(&value, "/transcript_path"),
        context_percent: percent_at(&value, "/context_window/used_percentage"),
        context_size: value.pointer("/context_window/context_window_size").and_then(Value::as_u64),
        context_used,
        limit_5h: percent_at(&value, "/rate_limits/five_hour/used_percentage"),
        limit_7d: percent_at(&value, "/rate_limits/seven_day/used_percentage"),
    }
}
