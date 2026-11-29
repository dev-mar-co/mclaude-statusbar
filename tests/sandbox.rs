//! NFR-1, NFR-2, NFR-3: negative tests. Each one runs the real binary, which
//! applies its sandbox and then attempts the forbidden operation itself.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

const SECRET: &str = "sk-fake-credential-do-not-leak";

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mclaude-sbx-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".claude/projects/p")).unwrap();
        fs::write(dir.join(".claude/.credentials.json"), SECRET).unwrap();
        fs::write(dir.join(".claude/projects/p/ok.txt"), "allowed-content").unwrap();
        fs::write(dir.join("outside.txt"), SECRET).unwrap();
        Self(dir)
    }

    fn selftest(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_mclaude-statusbar"))
            .arg("selftest")
            .env_clear()
            .env("HOME", &self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn line_ok(output: &Output, key: &str) -> bool {
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().any(|l| l == format!("{key}: blocked"))
}

#[test]
fn nfr_1_socket_and_connect_are_denied() {
    let home = Home::new("net");
    let out = home.selftest();
    assert!(line_ok(&out, "socket"), "{out:?}");
    assert!(line_ok(&out, "connect"), "{out:?}");
}

#[test]
fn nfr_2_credentials_and_outside_files_cannot_be_read() {
    let home = Home::new("fs");
    let out = home.selftest();
    assert!(line_ok(&out, "credentials"), "{out:?}");
    assert!(line_ok(&out, "outside"), "{out:?}");
    assert!(line_ok(&out, "projects-write"), "{out:?}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains(SECRET));
    assert!(!home.0.join(".claude/projects/.mclaude-selftest").exists());
}

#[test]
fn nfr_2_projects_remain_readable_and_state_writable() {
    let home = Home::new("allowed");
    let out = home.selftest();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.lines().any(|l| l == "projects: readable"), "{text}");
    assert!(text.lines().any(|l| l == "state: writable"), "{text}");
}

#[test]
fn nfr_2_claude_config_dir_is_respected() {
    let home = Home::new("cfgdir");
    let cfg = home.0.join("custom");
    fs::create_dir_all(cfg.join("projects")).unwrap();
    fs::write(cfg.join(".credentials.json"), SECRET).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mclaude-statusbar"))
        .arg("selftest")
        .env_clear()
        .env("HOME", &home.0)
        .env("CLAUDE_CONFIG_DIR", &cfg)
        .output()
        .unwrap();
    assert!(line_ok(&out, "credentials"), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|l| l == "projects: readable"),
        "{out:?}"
    );
}

#[test]
fn nfr_3_exec_and_clone_are_denied() {
    let home = Home::new("exec");
    let out = home.selftest();
    assert!(line_ok(&out, "execve"), "{out:?}");
    assert!(line_ok(&out, "clone"), "{out:?}");
}

#[test]
fn nfr_1_2_3_selftest_succeeds_overall() {
    let home = Home::new("all");
    let out = home.selftest();
    assert!(out.status.success(), "{out:?}");
}

// --- Findings from the independent audit (T9) ---

#[test]
fn nfr_2_metadata_changes_kill_and_ioctl_are_denied() {
    let home = Home::new("meta");
    let out = home.selftest();
    for key in ["chmod", "kill", "ioctl"] {
        assert!(line_ok(&out, key), "{key}: {out:?}");
    }
}

#[test]
fn nfr_2_symlinked_projects_cannot_widen_access() {
    let home = Home::new("linkproj");
    let projects = home.0.join(".claude/projects");
    fs::remove_dir_all(&projects).unwrap();
    std::os::unix::fs::symlink(home.0.join(".claude"), &projects).unwrap();
    let out = home.selftest();
    assert!(line_ok(&out, "credentials"), "{out:?}");
}

#[test]
fn nfr_2_symlinked_state_dir_cannot_widen_access_or_chmod_the_target() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new("linkstate");
    let claude = home.0.join(".claude");
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir_all(home.0.join(".cache")).unwrap();
    std::os::unix::fs::symlink(&claude, home.0.join(".cache/mclaude-statusbar")).unwrap();
    let out = home.selftest();
    assert!(line_ok(&out, "credentials"), "{out:?}");
    assert_eq!(fs::metadata(&claude).unwrap().permissions().mode() & 0o777, 0o755);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.lines().any(|l| l == "state: writable"), "{text}");
}

#[test]
fn nfr_2_clean_install_without_credentials_or_projects_is_not_a_failure() {
    let home = Home::new("clean");
    fs::remove_dir_all(home.0.join(".claude")).unwrap();
    let out = home.selftest();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.lines().any(|l| l == "credentials: absent"), "{text}");
}
