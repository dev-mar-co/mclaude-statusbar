//! REQ-4, REQ-5, REQ-6, NFR-2, NFR-4, NFR-8: counting rules and state robustness.

mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{Env, write_file};
use mclaude_statusbar::hash::fnv64;
use mclaude_statusbar::store::Store;
use mclaude_statusbar::transcript::{self, Limits};

const DAY: i64 = 86_400;

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

/// RFC 3339 in UTC, written independently of the parser under test.
fn iso(epoch: i64) -> String {
    let days = epoch.div_euclid(DAY);
    let secs = epoch.rem_euclid(DAY);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", secs / 3600, secs / 60 % 60, secs % 60)
}

fn msg(id: &str, session: &str, model: &str, ts: i64, input: u64, output: u64) -> String {
    format!(
        concat!(
            r#"{{"type":"assistant","sessionId":"{}","timestamp":"{}","message":{{"id":"{}","model":"{}","#,
            r#""content":[{{"type":"text","text":"SECRET-MESSAGE-TEXT"}}],"#,
            r#""usage":{{"input_tokens":{},"output_tokens":{},"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}}}}}"#,
            "\n"
        ),
        session,
        iso(ts),
        id,
        model,
        input,
        output
    )
}

fn stdin_for(session: &str) -> String {
    format!(r#"{{"session_id":"{session}","model":{{"display_name":"Opus 5.5"}}}}"#)
}

fn opus(id: &str, session: &str, ts: i64) -> String {
    // 100k in + 100k out on Opus 5.5 = $0.40 + $2.00 = $2.40.
    msg(id, session, "claude-opus-5-5", ts, 100_000, 100_000)
}

fn far_future() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

#[test]
fn req_4_repeated_lines_count_once() {
    let env = Env::new("dedup");
    let line = opus("m1", "s1", now());
    write_file(&env.projects().join("p/s1.jsonl"), &line.repeat(3));
    for _ in 0..2 {
        let (out, _) = env.run(stdin_for("s1").as_bytes());
        assert!(out.contains("sess 200k $2.40"), "{out}");
        assert!(out.contains("hoje $2.40"), "{out}");
    }
}

#[test]
fn req_4_history_copied_by_resume_counts_once() {
    let env = Env::new("resume");
    let line = opus("m1", "s1", now());
    write_file(&env.projects().join("p/s1.jsonl"), &line);
    write_file(&env.projects().join("p/s2.jsonl"), &line);
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("hoje $2.40"), "{out}");
}

#[test]
fn req_4_incomplete_last_line_waits_for_newline() {
    let env = Env::new("partial");
    let path = env.projects().join("p/s1.jsonl");
    let line = opus("m1", "s1", now());
    write_file(&path, line.trim_end());
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("hoje $0.00"), "{out}");
    write_file(&path, &line);
    // A new transcript_path forces the read even inside the 30 s scan interval.
    let input = format!(r#"{{"session_id":"s1","transcript_path":"{}"}}"#, path.display());
    let (out, _) = env.run(input.as_bytes());
    assert!(out.contains("hoje $2.40"), "{out}");
}

#[test]
fn req_4_splitting_the_file_at_any_byte_gives_the_same_total() {
    let env = Env::new("split");
    let path = env.projects().join("s.jsonl");
    let t = now();
    let content = format!(
        "{}{{\"type\":\"user\",\"message\":\"usage assistant\"}}\n{}{}not json usage assistant\n{}",
        opus("m1", "s1", t),
        opus("m1", "s1", t),
        msg("m2", "s1", "claude-haiku-4-5", t, 10, 20),
        opus("m3", "s2", t),
    );
    let limits = Limits { min_day: 0, deadline: far_future() };

    write_file(&path, &content);
    let mut whole = Store::default();
    assert!(transcript::ingest_file(&mut whole, &path, &limits));
    assert_eq!(whole.records().len(), 3);

    for cut in 0..content.len() {
        let mut store = Store::default();
        fs::write(&path, &content.as_bytes()[..cut]).unwrap();
        assert!(transcript::ingest_file(&mut store, &path, &limits));
        fs::write(&path, content.as_bytes()).unwrap();
        assert!(transcript::ingest_file(&mut store, &path, &limits));
        assert_eq!(store.records(), whole.records(), "cut at byte {cut}");
    }
}

#[test]
fn req_4_reprocessing_after_rewrite_is_idempotent() {
    let env = Env::new("rewrite");
    let path = env.projects().join("s.jsonl");
    let t = now();
    let limits = Limits { min_day: 0, deadline: far_future() };
    let full = format!("{}{}", opus("m1", "s1", t), opus("m2", "s1", t));
    write_file(&path, &full);
    let mut store = Store::default();
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    let expected = store.records().to_vec();

    // Shrinks the file, which resets the offset; the second message must survive.
    write_file(&path, &opus("m1", "s1", t));
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    assert_eq!(store.records(), expected.as_slice());
}

#[test]
fn req_4_subagent_transcripts_are_included() {
    let env = Env::new("subagent");
    let t = now();
    write_file(&env.projects().join("p/s1.jsonl"), &opus("m1", "s1", t));
    write_file(&env.projects().join("p/s1/subagents/agent-a.jsonl"), &opus("m2", "s1", t));
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("sess 400k $4.80"), "{out}");
}

#[test]
fn req_5_unknown_model_counts_tokens_and_marks_cost() {
    let env = Env::new("unknown");
    let t = now();
    let content = format!("{}{}", opus("m1", "s1", t), msg("m2", "s1", "claude-future-9", t, 1_000, 500));
    write_file(&env.projects().join("p/s1.jsonl"), &content);
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("sess 202k ≥$2.40"), "{out}");
    assert!(out.contains("hoje ≥$2.40"), "{out}");
}

#[test]
fn req_5_synthetic_entries_are_ignored() {
    let env = Env::new("synthetic");
    let content = msg("m1", "s1", "<synthetic>", now(), 1_000, 1_000);
    write_file(&env.projects().join("p/s1.jsonl"), &content);
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("sess 0 $0.00"), "{out}");
    assert!(!out.contains('≥'), "{out}");
}

#[test]
fn req_6_session_today_and_week_use_one_source() {
    let env = Env::new("windows");
    let t = now();
    let cases = [
        ("a", "s1", 0),
        ("b", "s2", 0),
        ("c", "s1", 3),
        ("d", "s2", 6),
        ("e", "s2", 7), // Outside "7d": today plus the 6 previous days.
    ];
    for (id, session, age) in cases {
        let file = format!("{id}/x.jsonl");
        write_file(&env.projects().join(file), &opus(id, session, t - age * DAY));
    }
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("sess 400k $4.80"), "{out}");
    assert!(out.contains("hoje $4.80"), "{out}");
    assert!(out.contains("7d $9.60"), "{out}");
}

#[test]
fn req_6_days_follow_the_local_timezone() {
    let env = Env::new("tz");
    // Fixed UTC-3 zone, without depending on tzdata being installed.
    let offset = -3 * 3600;
    let t = now();
    let midnight = (t + offset).div_euclid(DAY) * DAY - offset;
    let content = format!("{}{}", opus("today", "s1", midnight + 1), opus("yesterday", "s1", midnight - 1));
    write_file(&env.projects().join("p/s1.jsonl"), &content);
    let child = Command::new(env!("CARGO_BIN_EXE_mclaude-statusbar"))
        .env_clear()
        .env("HOME", &env.home)
        .env("TZ", "XXX+3")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let out = common::plain(&String::from_utf8_lossy(&child.stdout));
    assert!(out.contains("hoje $2.40"), "{out}");
    assert!(out.contains("7d $4.80"), "{out}");
}

#[test]
fn req_8_garbage_lines_and_missing_files_do_not_break_the_line() {
    let env = Env::new("garbage");
    let mut content = String::from("\n{\n\"usage\"\n[\"assistant\",\"usage\"]\n");
    content.push_str(r#"{"type":"assistant","message":{"usage":"nope","id":5}}"#);
    content.push('\n');
    content.push_str(&opus("m1", "s1", now()));
    write_file(&env.projects().join("p/s1.jsonl"), &content);
    let input = r#"{"session_id":"s1","transcript_path":"/nonexistent/file.jsonl"}"#;
    let (out, code) = env.run(input.as_bytes());
    assert_eq!(code, 0);
    assert!(out.contains("sess 200k $2.40"), "{out}");
}

#[test]
fn nfr_2_transcript_outside_projects_and_symlinks_are_ignored() {
    let env = Env::new("escape");
    let t = now();
    let outside = env.home.join("outside.jsonl");
    write_file(&outside, &opus("evil", "s1", t));
    let link = env.projects().join("link.jsonl");
    symlink(&outside, &link).unwrap();
    for path in [outside.clone(), link] {
        let input = format!(r#"{{"session_id":"s1","transcript_path":"{}"}}"#, path.display());
        let (out, _) = env.run(input.as_bytes());
        assert!(out.contains("sess 0 $0.00"), "{}: {out}", path.display());
    }
}

#[test]
fn nfr_4_state_is_private_and_holds_no_text() {
    let env = Env::new("private");
    let path = env.projects().join("p-SECRET-PROJECT/SECRET-SESSION.jsonl");
    write_file(&path, &opus("SECRET-ID", "SECRET-SESSION", now()));
    env.run(stdin_for("SECRET-SESSION").as_bytes());

    let dir = env.state_dir();
    let state = dir.join("state.bin");
    assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&state).unwrap().permissions().mode() & 0o777, 0o600);
    let bytes = fs::read(&state).unwrap();
    for needle in ["SECRET", "claude-opus", "assistant", ".jsonl"] {
        assert!(bytes.windows(needle.len()).all(|w| w != needle.as_bytes()), "state contains {needle}");
    }
}

#[test]
fn nfr_8_corrupted_state_is_rebuilt_from_transcripts() {
    let env = Env::new("corrupt");
    write_file(&env.projects().join("p/s1.jsonl"), &opus("m1", "s1", now()));
    env.run(stdin_for("s1").as_bytes());
    let state = env.state_dir().join("state.bin");
    let good = fs::read(&state).unwrap();

    let mut flipped = good.clone();
    flipped[good.len() / 2] ^= 0xff;
    let cases = [Vec::new(), b"garbage".to_vec(), good[..good.len() - 1].to_vec(), flipped];
    for case in cases {
        fs::write(&state, &case).unwrap();
        let (out, code) = env.run(stdin_for("s1").as_bytes());
        assert_eq!(code, 0);
        assert!(out.contains("sess 200k $2.40"), "{out}");
    }
}

#[test]
fn nfr_8_any_truncation_is_rejected_by_load() {
    let env = Env::new("trunc");
    let path = env.projects().join("s.jsonl");
    write_file(&path, &opus("m1", "s1", now()));
    let limits = Limits { min_day: 0, deadline: far_future() };
    let mut store = Store::default();
    transcript::ingest_file(&mut store, &path, &limits);
    let bytes = store.to_bytes();
    assert_eq!(Store::from_bytes(&bytes).unwrap().records(), store.records());
    for cut in 0..bytes.len() {
        assert!(Store::from_bytes(&bytes[..cut]).is_none(), "cut {cut}");
    }
}

#[test]
fn nfr_8_expired_budget_saves_progress_and_later_converges() {
    let env = Env::new("budget");
    let path = env.projects().join("s.jsonl");
    let t = now();
    let content: String = (0..2_000).map(|i| opus(&format!("m{i}"), "s1", t)).collect();
    write_file(&path, &content);

    let expired = Limits { min_day: 0, deadline: Instant::now() };
    let mut store = Store::default();
    assert!(!transcript::ingest_file(&mut store, &path, &expired), "must stop at the deadline");
    let after_first_run = store.records().len();
    assert!(after_first_run > 0, "an expired budget must still make progress");
    assert!(after_first_run < 2_000);

    let limits = Limits { min_day: 0, deadline: far_future() };
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    assert_eq!(store.records().len(), 2_000);
    let totals = store.summarize(fnv64(b"s1"), transcript::local_day(t));
    assert_eq!(totals.session.tokens, 2_000 * 200_000);
}

#[test]
fn nfr_8_killing_the_process_never_breaks_later_runs() {
    let env = Env::new("kill");
    let t = now();
    let content: String = (0..4_000).map(|i| opus(&format!("m{i}"), "s1", t)).collect();
    write_file(&env.projects().join("p/s1.jsonl"), &content);

    for i in 0..25u64 {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mclaude-statusbar"))
            .env_clear()
            .env("HOME", &env.home)
            .env("TZ", "UTC")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_micros(200 * i));
        let _ = child.kill();
        let _ = child.wait();
    }
    // Repeats until the budgeted catch-up finishes. Each run must make progress.
    let mut out = String::new();
    for _ in 0..200 {
        out = env.run(stdin_for("s1").as_bytes()).0;
        if !out.contains('…') {
            break;
        }
    }
    assert!(out.contains("sess 800M $9600.00"), "{out}");
}

#[test]
fn req_4_oversized_line_is_skipped_and_following_lines_count() {
    let env = Env::new("huge");
    let path = env.projects().join("s.jsonl");
    let mut content = format!("{{\"usage\":\"assistant\",\"x\":\"{}\"}}\n", "a".repeat(17 << 20));
    content.push_str(&opus("m1", "s1", now()));
    write_file(&path, &content);
    let limits = Limits { min_day: 0, deadline: far_future() };
    let mut store = Store::default();
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    assert_eq!(store.records().len(), 1);
}

#[test]
fn nfr_2_transcript_inside_state_dir_is_rejected_by_the_path_check() {
    // Landlock allows reading the state directory, so only the path check can stop this.
    let env = Env::new("statepath");
    let inside_state = env.state_dir().join("planted.jsonl");
    write_file(&inside_state, &opus("evil", "s1", now()));
    let input = format!(r#"{{"session_id":"s1","transcript_path":"{}"}}"#, inside_state.display());
    let (out, _) = env.run(input.as_bytes());
    assert!(out.contains("sess 0 $0.00"), "{out}");
}

#[test]
fn nfr_8_any_flipped_byte_is_rejected_by_load() {
    let env = Env::new("flip");
    let path = env.projects().join("s.jsonl");
    write_file(&path, &opus("m1", "s1", now()));
    let limits = Limits { min_day: 0, deadline: far_future() };
    let mut store = Store::default();
    transcript::ingest_file(&mut store, &path, &limits);
    let bytes = store.to_bytes();
    for position in 0..bytes.len() {
        let mut flipped = bytes.clone();
        flipped[position] ^= 0x01;
        assert!(Store::from_bytes(&flipped).is_none(), "flip at {position}");
    }
}

#[test]
fn req_6_lines_older_than_retention_are_skipped_on_read() {
    let env = Env::new("retain-read");
    let path = env.projects().join("s.jsonl");
    let t = now();
    write_file(&path, &format!("{}{}", opus("old", "s1", t - 20 * DAY), opus("new", "s1", t)));
    let today = transcript::local_day(t);
    let limits = Limits { min_day: today - 8, deadline: far_future() };
    let mut store = Store::default();
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    assert_eq!(store.records().len(), 1);
}

#[test]
fn req_6_prune_drops_only_records_past_retention() {
    let env = Env::new("retain-prune");
    let path = env.projects().join("s.jsonl");
    let t = now();
    let today = transcript::local_day(t);
    let content = format!(
        "{}{}{}",
        opus("past", "s1", t - 9 * DAY),
        opus("edge", "s1", t - 8 * DAY),
        opus("new", "s1", t)
    );
    write_file(&path, &content);
    let limits = Limits { min_day: 0, deadline: far_future() };
    let mut store = Store::default();
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    assert_eq!(store.records().len(), 3);
    store.prune(today - 8);
    assert_eq!(store.records().len(), 2);
}

#[test]
fn req_6_state_from_an_earlier_day_ages_out_in_the_real_binary() {
    let env = Env::new("retain-bin");
    let path = env.projects().join("s.jsonl");
    write_file(&path, &opus("m", "s1", now()));
    let limits = Limits { min_day: 0, deadline: far_future() };
    let mut store = Store::default();
    transcript::ingest_file(&mut store, &path, &limits);
    let mut records: Vec<_> = store.records().to_vec();
    let mut aged = Store::default();
    records[0].day -= 30;
    aged.upsert(records[0]);
    fs::create_dir_all(env.state_dir()).unwrap();
    fs::write(env.state_dir().join("state.bin"), aged.to_bytes()).unwrap();
    // The transcript is older than any scan window here, so it cannot re-add the message.
    let old_time = std::fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1));
    fs::OpenOptions::new().write(true).open(&path).unwrap().set_times(old_time).unwrap();
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("sess 0 $0.00"), "{out}");
    assert_eq!(Store::load(&env.state_dir()).records().len(), 0);
}

// --- Findings from the independent audit (T9) ---

#[test]
fn req_8_non_ascii_model_cannot_poison_the_line() {
    let env = Env::new("poison");
    let t = now();
    let content = format!("{}{}", msg("bad", "s1", "ééééééééé", t, 1, 1), opus("m1", "s1", t));
    write_file(&env.projects().join("p/s1.jsonl"), &content);
    let input = r#"{"session_id":"s1","model":{"display_name":"Opus 5.5"}}"#;
    let (out, code) = env.run(input.as_bytes());
    assert_eq!(code, 0);
    assert!(out.starts_with("Opus 5.5 │"), "{out}");
    assert!(out.contains("≥$2.40"), "{out}");
}

#[test]
fn req_8_non_utf8_argument_still_prints_a_line() {
    use std::os::unix::ffi::OsStrExt;
    let env = Env::new("argv");
    let out = Command::new(env!("CARGO_BIN_EXE_mclaude-statusbar"))
        .arg(std::ffi::OsStr::from_bytes(b"\xff"))
        .env_clear()
        .env("HOME", &env.home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(!out.stdout.is_empty());
}

#[test]
fn req_8_absurd_numbers_do_not_break_the_line() {
    let env = Env::new("absurd");
    let input = r#"{"context_window":{"used_percentage":1e300,"context_window_size":1000,"current_usage":{"input_tokens":18446744073709551615,"cache_read_input_tokens":18446744073709551615}},"rate_limits":{"five_hour":{"used_percentage":1e300}}}"#;
    let (out, code) = env.run(input.as_bytes());
    assert_eq!(code, 0);
    assert!(out.chars().count() < 120, "{out}");
    assert!(out.contains("ctx --"), "{out}");
}

#[test]
fn req_8_stdin_without_session_shows_placeholder_for_session_only() {
    let env = Env::new("nosess");
    let line = opus("m1", "", now());
    write_file(&env.projects().join("p/x.jsonl"), &line);
    let (out, _) = env.run(b"");
    assert!(out.contains("sess --"), "{out}");
    assert!(out.contains("hoje $2.40"), "{out}");
}

#[test]
fn req_3_usage_breakdown_speed_and_geo_are_read_from_the_transcript() {
    let env = Env::new("fields");
    let line = format!(
        concat!(
            r#"{{"type":"assistant","sessionId":"s1","timestamp":"{}","message":{{"id":"m1","model":"claude-opus-5-5","#,
            r#""usage":{{"input_tokens":1000000,"output_tokens":1000000,"cache_read_input_tokens":1000000,"#,
            r#""cache_creation_input_tokens":2000000,"cache_creation":{{"ephemeral_5m_input_tokens":1000000,"ephemeral_1h_input_tokens":1000000}},"#,
            r#""speed":"fast","inference_geo":"us"}}}}}}"#,
            "\n"
        ),
        iso(now())
    );
    write_file(&env.projects().join("p/s1.jsonl"), &line);
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    // (4 + 20 + 5 + 8 + 0.2) x 2 (fast) x 1.1 (us) = 81.84. Tokens exclude cache reads.
    assert!(out.contains("sess 4M $81.84"), "{out}");
}

#[test]
fn req_3_cache_writes_without_breakdown_use_the_5m_price() {
    let env = Env::new("nobreak");
    let line = format!(
        r#"{{"type":"assistant","sessionId":"s1","timestamp":"{}","message":{{"id":"m1","model":"claude-opus-5-5","usage":{{"cache_creation_input_tokens":1000000}}}}}}{}"#,
        iso(now()),
        "\n"
    );
    write_file(&env.projects().join("p/s1.jsonl"), &line);
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("sess 1M $5.00"), "{out}");
}

#[test]
fn req_3_timestamps_accept_offsets_with_or_without_colon() {
    let utc = transcript::parse_timestamp("2026-11-06T10:00:00Z").unwrap();
    assert_eq!(transcript::parse_timestamp("2026-11-06T10:00:00.123Z"), Some(utc));
    assert_eq!(transcript::parse_timestamp("2026-11-06T10:00:00+00:00"), Some(utc));
    assert_eq!(transcript::parse_timestamp("2026-11-06T10:00:00+0000"), Some(utc));
    assert_eq!(transcript::parse_timestamp("2026-11-06T13:00:00+03:00"), Some(utc));
    assert_eq!(transcript::parse_timestamp("2026-11-06T07:00:00-0300"), Some(utc));
    assert_eq!(transcript::parse_timestamp("2026-13-06T10:00:00Z"), None);
    assert_eq!(transcript::parse_timestamp("é026-11-06T10:00:00Z"), None);
}

#[test]
fn req_4_rewrite_on_the_same_inode_is_detected() {
    let env = Env::new("sameinode");
    let path = env.projects().join("s.jsonl");
    let t = now();
    let limits = Limits { min_day: 0, deadline: far_future() };
    let mut store = Store::default();
    write_file(&path, &opus("m1", "s1", t));
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    // fs::write truncates in place, so the inode stays and the new file is larger.
    fs::write(&path, format!("{}{}", opus("m2", "s1", t), opus("m3", "s1", t))).unwrap();
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    assert_eq!(store.records().len(), 3, "m2 must not be lost");
}

#[test]
fn req_4_replaced_inode_is_reread() {
    let env = Env::new("newinode");
    let path = env.projects().join("s.jsonl");
    let t = now();
    let limits = Limits { min_day: 0, deadline: far_future() };
    let mut store = Store::default();
    write_file(&path, &opus("m1", "s1", t));
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    let replacement = env.projects().join("s.tmp");
    write_file(&replacement, &opus("m2", "s1", t));
    fs::rename(&replacement, &path).unwrap();
    assert!(transcript::ingest_file(&mut store, &path, &limits));
    assert_eq!(store.records().len(), 2);
}

#[test]
fn req_4_result_does_not_depend_on_reading_order() {
    let env = Env::new("order");
    let t = now();
    let (a, b) = (env.projects().join("a.jsonl"), env.projects().join("b.jsonl"));
    write_file(&a, &opus("same", "session-a", t));
    write_file(&b, &opus("same", "session-b", t - 3 * DAY));
    let limits = Limits { min_day: 0, deadline: far_future() };
    let mut first = Store::default();
    transcript::ingest_file(&mut first, &a, &limits);
    transcript::ingest_file(&mut first, &b, &limits);
    let mut second = Store::default();
    transcript::ingest_file(&mut second, &b, &limits);
    transcript::ingest_file(&mut second, &a, &limits);
    assert_eq!(first.records(), second.records());
}

#[test]
fn req_6_clock_moved_back_does_not_stop_scans() {
    let env = Env::new("clock");
    let mut store = Store::default();
    store.last_scan = now() as u64 + 1_000_000;
    fs::create_dir_all(env.state_dir()).unwrap();
    fs::write(env.state_dir().join("state.bin"), store.to_bytes()).unwrap();
    write_file(&env.projects().join("p/s1.jsonl"), &opus("m1", "s1", now()));
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("hoje $2.40"), "{out}");
}

#[test]
fn nfr_8_concurrent_runs_converge_to_the_right_total() {
    let env = Env::new("concurrent");
    let t = now();
    let content: String = (0..1_000).map(|i| opus(&format!("m{i}"), "s1", t)).collect();
    write_file(&env.projects().join("p/s1.jsonl"), &content);
    let children: Vec<_> = (0..8)
        .map(|_| {
            Command::new(env!("CARGO_BIN_EXE_mclaude-statusbar"))
                .env_clear()
                .env("HOME", &env.home)
                .env("TZ", "UTC")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let (out, _) = env.run(stdin_for("s1").as_bytes());
    assert!(out.contains("sess 200M $2400.00"), "{out}");
    let leftovers = fs::read_dir(env.state_dir()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).count();
    assert_eq!(leftovers, 0);
}
