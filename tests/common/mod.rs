#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const FULL_INPUT: &str = r#"{
  "session_id": "sess-a",
  "model": {"id": "claude-opus-5-5", "display_name": "Opus 5.5"},
  "context_window": {
    "context_window_size": 1000000,
    "used_percentage": 42.3,
    "current_usage": {"input_tokens": 10, "output_tokens": 50, "cache_creation_input_tokens": 90, "cache_read_input_tokens": 419900}
  },
  "rate_limits": {
    "five_hour": {"used_percentage": 12.0, "resets_at": 1},
    "seven_day": {"used_percentage": 34.0, "resets_at": 1}
  }
}"#;

pub struct Env {
    pub home: PathBuf,
}

impl Env {
    pub fn new(name: &str) -> Self {
        let home = std::env::temp_dir().join(format!("mclaude-t-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join(".claude/projects")).unwrap();
        Self { home }
    }

    pub fn projects(&self) -> PathBuf {
        self.home.join(".claude/projects")
    }

    pub fn state_dir(&self) -> PathBuf {
        self.home.join(".cache/mclaude-statusbar")
    }

    pub fn run(&self, stdin: &[u8]) -> (String, i32) {
        self.run_args(&[], stdin)
    }

    /// Output without colors or bars, for tests about the values themselves.
    pub fn run_args(&self, args: &[&str], stdin: &[u8]) -> (String, i32) {
        let (out, code) = self.run_env(args, stdin, &[("NO_COLOR", "1")]);
        (plain(&out), code)
    }

    /// The exact bytes printed by the binary.
    pub fn run_env(&self, args: &[&str], stdin: &[u8], vars: &[(&str, &str)]) -> (String, i32) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mclaude-statusbar"))
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("TZ", "UTC")
            .envs(vars.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // The binary may legitimately stop reading early, so a broken pipe is fine.
        let _ = child.stdin.take().unwrap().write_all(stdin);
        let out = child.wait_with_output().unwrap();
        (String::from_utf8_lossy(&out.stdout).into_owned(), out.status.code().unwrap_or(-1))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

/// Removes progress bars from a line, leaving the single spaces around them correct.
pub fn plain(line: &str) -> String {
    line.replace(['▓', '░'], "").replace("  ", " ")
}

pub fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}
