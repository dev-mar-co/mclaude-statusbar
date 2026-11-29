#![deny(unsafe_code)]

use std::io::{self, Read, Write};
use std::panic;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mclaude_statusbar::input::{self, Input, MAX_INPUT_BYTES};
use mclaude_statusbar::paths::Paths;
use mclaude_statusbar::pricing::PRICES_AS_OF;
use mclaude_statusbar::hash::fnv64;
use mclaude_statusbar::render::{self, View};
use mclaude_statusbar::sandbox::{self, Applied};
use mclaude_statusbar::store::{RETENTION_DAYS, Store, Summary};
use mclaude_statusbar::transcript::{self, Limits};

fn epoch_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Time allowed for reading transcripts in one run (NFR-8).
const INGEST_BUDGET: Duration = Duration::from_millis(50);

/// Brings the state up to date and returns the totals, or None without a state directory.
fn usage_totals(paths: &Paths, input: &Input) -> Option<(Summary, bool)> {
    let (projects, state_dir) = (paths.projects.as_ref()?, paths.state_dir.as_ref()?);
    let today = transcript::local_day(epoch_secs() as i64);
    let mut store = Store::load(state_dir);
    let limits = Limits { min_day: today - RETENTION_DAYS, deadline: Instant::now() + INGEST_BUDGET };
    transcript::refresh(&mut store, projects, state_dir, input.transcript_path.as_deref(), &limits);
    store.prune(limits.min_day);
    if store.is_dirty() {
        // A failed save only means this work is repeated next time.
        let _ = store.save(state_dir);
    }
    let session = fnv64(input.session_id.as_deref().unwrap_or("").as_bytes());
    Some((store.summarize(session, today), store.incomplete))
}

fn status_line(paths: &Paths, applied: Applied) -> String {
    let mut stdin = Vec::new();
    // A read failure leaves partial bytes, which simply degrade to `?` (REQ-8).
    let _ = io::stdin().lock().take(MAX_INPUT_BYTES).read_to_end(&mut stdin);
    let input = input::parse(&stdin);
    let totals = usage_totals(paths, &input);
    render::line(&View {
        input: &input,
        session: totals.filter(|_| input.session_id.is_some()).map(|(s, _)| s.session),
        today: totals.map(|(s, _)| s.today),
        week: totals.map(|(s, _)| s.week),
        sandbox_full: applied.full(),
        scanning: totals.is_some_and(|(_, scanning)| scanning),
        // The no-color.org convention: set and non-empty disables colors.
        color: std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty()),
    })
}

fn main() -> ExitCode {
    // The status line must never go blank, so panics degrade instead of printing (REQ-8).
    panic::set_hook(Box::new(|_| {}));

    let mut paths = Paths::from_env();
    paths.prepare();
    let policy = paths.policy();
    let applied = sandbox::apply(&policy);

    let argument = std::env::args_os().nth(1);
    match argument.as_deref().and_then(|a| a.to_str()) {
        Some("--version") => {
            println!("mclaude-statusbar {} (precos de {PRICES_AS_OF})", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("selftest") => {
            if sandbox::selftest(applied, paths.config_dir.as_deref(), &policy, &mut io::stdout()) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        _ => {
            let line = panic::catch_unwind(|| status_line(&paths, applied)).unwrap_or_else(|_| "? │ ctx -- │ erro".to_owned());
            // Nothing useful can be done if the terminal side has already gone away.
            let _ = writeln!(io::stdout(), "{line}");
            ExitCode::SUCCESS
        }
    }
}
