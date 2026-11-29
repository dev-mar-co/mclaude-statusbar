//! End-to-end behaviour of the real binary, driven through stdin with a fake HOME.

mod common;

use common::{Env, FULL_INPUT, plain};
use mclaude_statusbar::input::Input;
use mclaude_statusbar::render::{self, Totals, View};

#[test]
fn req_1_prints_one_line_with_all_segments() {
    let env = Env::new("req1");
    let (out, code) = env.run(FULL_INPUT.as_bytes());
    assert_eq!(code, 0);
    assert_eq!(out.matches('\n').count(), 1, "{out}");
    assert!(out.starts_with("Opus 5.5 │ ctx 42% 420k/1M │ sess "), "{out}");
    assert!(out.contains(" │ hoje "), "{out}");
    assert!(out.contains(" │ 7d "), "{out}");
}

#[test]
fn req_2_null_context_shows_placeholder() {
    let env = Env::new("req2");
    let input = r#"{"model":{"display_name":"Opus 5.5"},"context_window":{"used_percentage":null,"context_window_size":1000000,"current_usage":null}}"#;
    let (out, code) = env.run(input.as_bytes());
    assert_eq!(code, 0);
    assert!(out.contains("ctx --"), "{out}");
    assert!(!out.contains('%'), "{out}");
}

#[test]
fn req_7_rate_limits_shown_when_present() {
    let env = Env::new("req7a");
    let (out, _) = env.run(FULL_INPUT.as_bytes());
    assert!(out.contains("│ 5h 12% 7d 34%"), "{out}");
}

#[test]
fn req_7_rate_limit_segment_disappears_when_absent() {
    let env = Env::new("req7b");
    let (out, _) = env.run(br#"{"model":{"display_name":"Opus 5.5"}}"#);
    assert!(!out.contains("5h"), "{out}");
}

#[test]
fn req_7_single_window_is_shown_alone() {
    let env = Env::new("req7c");
    let input = r#"{"rate_limits":{"seven_day":{"used_percentage":50.4,"resets_at":1}}}"#;
    let (out, _) = env.run(input.as_bytes());
    assert!(out.contains("│ 7d 50%"), "{out}");
    assert!(!out.contains("5h"), "{out}");
}

#[test]
fn req_8_invalid_input_still_prints_and_exits_zero() {
    let env = Env::new("req8");
    let cases: [&[u8]; 6] = [
        b"",
        b"{\"model\":",
        b"\xff\xfe\x00binary\x01",
        b"null",
        b"[1,2,3]",
        br#"{"model":7,"context_window":"x","rate_limits":[],"session_id":{}}"#,
    ];
    for case in cases {
        let (out, code) = env.run(case);
        assert_eq!(code, 0, "{case:?}");
        assert!(out.starts_with("? │ ctx -- │"), "{case:?} -> {out}");
    }
}

#[test]
fn nfr_5_control_bytes_are_removed_from_output() {
    let env = Env::new("nfr5");
    let input = r#"{"model":{"display_name":"E\u001b]0;pwn\u0007vil\u009b\u202e\n\tname"}}"#;
    let (out, _) = env.run(input.as_bytes());
    assert_eq!(out.matches('\n').count(), 1, "{out:?}");
    for bad in ['\u{1b}', '\u{7}', '\u{9b}', '\u{202e}', '\t'] {
        assert!(!out.contains(bad), "{out:?}");
    }
    assert!(out.starts_with("E]0;pwnvilname │"), "{out:?}");
}

#[test]
fn nfr_5_long_model_name_is_truncated() {
    let env = Env::new("nfr5b");
    let input = format!(r#"{{"model":{{"display_name":"{}"}}}}"#, "x".repeat(500));
    let (out, _) = env.run(input.as_bytes());
    assert!(out.split(" │ ").next().unwrap().chars().count() <= 40, "{out}");
}

#[test]
fn nfr_6_inactive_sandbox_is_visible() {
    let input = Input::default();
    let view = View { input: &input, session: None, today: None, week: None, sandbox_full: false, scanning: false, color: false };
    assert!(render::line(&view).starts_with("⚠sbx │ "));
    let view = View { sandbox_full: true, ..view };
    assert!(!render::line(&view).contains("⚠sbx"));
}

#[test]
fn nfr_6_real_binary_reports_active_sandbox() {
    let env = Env::new("nfr6");
    let (out, _) = env.run(FULL_INPUT.as_bytes());
    assert!(!out.contains("⚠sbx"), "{out}");
}

#[test]
fn req_5_unknown_model_cost_gets_lower_bound_marker() {
    let input = Input::default();
    let week = Totals { tokens: 1_500, pico_usd: 1_230_000_000_000, unknown_cost: true };
    let known = Totals { unknown_cost: false, ..week };
    let view = View { input: &input, session: Some(known), today: Some(known), week: Some(week), sandbox_full: true, scanning: false, color: false };
    let line = plain(&render::line(&view));
    assert!(line.contains("sess 1.5k $1.23"), "{line}");
    assert!(line.contains("hoje $1.23"), "{line}");
    assert!(line.contains("7d ≥$1.23"), "{line}");
}

#[test]
fn nfr_8_scanning_marker_is_shown() {
    let input = Input::default();
    let totals = Totals { tokens: 0, pico_usd: 0, unknown_cost: false };
    let view = View { input: &input, session: Some(totals), today: Some(totals), week: Some(totals), sandbox_full: true, scanning: true, color: false };
    assert!(render::line(&view).contains("7d $0.00…"));
}

const GREEN: &str = "\u{1b}[32m";
const YELLOW: &str = "\u{1b}[33m";
const RED: &str = "\u{1b}[31m";
const RESET: &str = "\u{1b}[0m";

fn limits_input(context: f64, five_hour: f64, seven_day: f64) -> Input {
    Input {
        context_percent: Some(context),
        limit_5h: Some(five_hour),
        limit_7d: Some(seven_day),
        ..Input::default()
    }
}

fn line_for(input: &Input, color: bool) -> String {
    render::line(&View { input, session: None, today: None, week: None, sandbox_full: true, scanning: false, color })
}

#[test]
fn req_10_context_and_limits_show_bars_matching_their_percent() {
    let line = line_for(&limits_input(42.0, 12.0, 34.0), false);
    assert!(line.contains("ctx ▓▓▓▓░░░░░░ 42%"), "{line}");
    assert!(line.contains("5h ▓░░░░ 12%"), "{line}");
    assert!(line.contains("7d ▓▓░░░ 34%"), "{line}");
}

#[test]
fn req_10_bar_edges() {
    let line = line_for(&limits_input(0.0, 0.2, 150.0), false);
    assert!(line.contains("ctx ░░░░░░░░░░ 0%"), "empty at zero: {line}");
    assert!(line.contains("5h ▓░░░░ 0%"), "any usage shows a block: {line}");
    assert!(line.contains("7d ▓▓▓▓▓ 150%"), "never overflows: {line}");
}

#[test]
fn req_10_cost_bars_show_share_of_the_wider_window() {
    let input = Input::default();
    let totals = |dollars: u128| Totals { tokens: 1_000, pico_usd: dollars * 1_000_000_000_000, unknown_cost: false };
    let view = View {
        input: &input,
        session: Some(totals(2)),
        today: Some(totals(4)),
        week: Some(totals(16)),
        sandbox_full: true,
        scanning: false,
        color: true,
    };
    let line = render::line(&view);
    assert!(line.contains("sess ▓▓▓░░ 1k $2.00"), "half of today: {line}");
    assert!(line.contains("hoje ▓░░░░ $4.00"), "a quarter of the week: {line}");
    assert!(line.contains(" 7d $16.00"), "no reference for the week: {line}");
    assert!(!line.contains('\u{1b}'), "a full share bar is not a warning: {line:?}");
}

#[test]
fn req_10_share_bars_handle_zero_and_session_larger_than_today() {
    let input = Input::default();
    let zero = Totals::default();
    let big = Totals { tokens: 1, pico_usd: 9_000_000_000_000, unknown_cost: false };
    let small = Totals { tokens: 1, pico_usd: 1_000_000_000_000, unknown_cost: false };
    let view = View { input: &input, session: Some(zero), today: Some(zero), week: Some(zero), sandbox_full: true, scanning: false, color: false };
    let line = render::line(&view);
    assert!(line.contains("sess ░░░░░ 0 $0.00") && line.contains("hoje ░░░░░ $0.00"), "{line}");
    // A session that began yesterday can exceed today's total.
    let view = View { session: Some(big), today: Some(small), ..view };
    assert!(render::line(&view).contains("sess ▓▓▓▓▓ 1 $9.00"));
}

#[test]
fn req_10_colors_follow_thresholds() {
    let cases = [(60.0, GREEN), (61.0, YELLOW), (85.0, YELLOW), (86.0, RED)];
    for (percent, color) in cases {
        let line = line_for(&limits_input(percent, percent, percent), true);
        assert_eq!(line.matches(color).count(), 3, "{percent}: {line:?}");
        assert_eq!(line.matches(RESET).count(), 3, "{percent}: {line:?}");
    }
}

#[test]
fn req_10_real_binary_colors_by_default_and_honors_no_color() {
    let env = Env::new("req10");
    let (out, code) = env.run_env(&[], FULL_INPUT.as_bytes(), &[]);
    assert_eq!(code, 0);
    assert!(out.contains(&format!("ctx {GREEN}▓▓▓▓░░░░░░{RESET} 42%")), "{out:?}");

    let (out, _) = env.run_env(&[], FULL_INPUT.as_bytes(), &[("NO_COLOR", "1")]);
    assert!(!out.contains('\u{1b}'), "{out:?}");
    assert!(out.contains("ctx ▓▓▓▓░░░░░░ 42%"), "{out:?}");

    // The convention says an empty NO_COLOR does not count.
    let (out, _) = env.run_env(&[], FULL_INPUT.as_bytes(), &[("NO_COLOR", "")]);
    assert!(out.contains(GREEN), "{out:?}");
}

#[test]
fn nfr_5_escapes_from_input_never_appear_even_with_colors_on() {
    let env = Env::new("nfr5color");
    let input = r#"{"model":{"display_name":"E\u001b[31mvil"},"context_window":{"used_percentage":90}}"#;
    let (out, _) = env.run_env(&[], input.as_bytes(), &[]);
    assert!(out.starts_with("E[31mvil │"), "{out:?}");
    assert_eq!(out.matches('\u{1b}').count(), 2, "only our own color and reset: {out:?}");
}

#[test]
fn nfr_1_there_is_no_availability_segment_or_ingest_command() {
    let env = Env::new("nostatus");
    // A snapshot left by an older version must be ignored.
    std::fs::create_dir_all(env.state_dir()).unwrap();
    let old = env.state_dir().join("status.json");
    std::fs::write(&old, r#"{"api":"operational","code":"operational","fetched_at":1}"#).unwrap();
    let (out, code) = env.run(FULL_INPUT.as_bytes());
    assert_eq!(code, 0);
    assert!(!out.contains("api "), "{out}");

    // The old subcommand no longer exists: it just renders a line and stores nothing.
    let response = r#"{"components":[{"name":"Claude API","status":"major_outage"},{"name":"Claude Code","status":"major_outage"}]}"#;
    let before = std::fs::read(&old).unwrap();
    let (out, code) = env.run_args(&["ingest-status"], response.as_bytes());
    assert_eq!(code, 0);
    assert!(out.starts_with("? │ ctx --"), "{out}");
    assert_eq!(std::fs::read(&old).unwrap(), before);
}
