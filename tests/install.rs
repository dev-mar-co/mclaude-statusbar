//! Install and uninstall cycle in a fake HOME. Also holds the static part of NFR-7;
//! the measured part lives in scripts/bench.sh.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{Env, FULL_INPUT, write_file};
use serde_json::{Value, json};

const OLD_COMMAND: &str = "bash ~/.claude/statusline-command.sh";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn script(env: &Env, name: &str, args: &[&str]) -> Output {
    Command::new("/bin/sh")
        .arg(root().join("scripts").join(name))
        .args(args)
        .env_clear()
        .env("HOME", &env.home)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap()
}

fn install(env: &Env) -> Output {
    script(env, "install.sh", &[env!("CARGO_BIN_EXE_mclaude-statusbar")])
}

fn settings_path(env: &Env) -> PathBuf {
    env.home.join(".claude/settings.json")
}

fn settings(env: &Env) -> Value {
    serde_json::from_slice(&fs::read(settings_path(env)).unwrap()).unwrap()
}

fn write_settings(env: &Env, value: &Value) {
    write_file(&settings_path(env), &value.to_string());
}

fn old_settings() -> Value {
    json!({"theme": "dark", "statusLine": {"type": "command", "command": OLD_COMMAND, "padding": 2}})
}

#[test]
fn install_points_status_line_to_a_working_binary_and_keeps_other_keys() {
    let env = Env::new("inst-a");
    write_settings(&env, &old_settings());
    let out = install(&env);
    assert!(out.status.success(), "{out:?}");

    let current = settings(&env);
    assert_eq!(current["theme"], "dark");
    let command = current["statusLine"]["command"].as_str().unwrap();
    assert_eq!(command, env.home.join(".local/bin/mclaude-statusbar").to_str().unwrap());

    let mut child = Command::new(command)
        .env_clear()
        .env("HOME", &env.home)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(FULL_INPUT.as_bytes()).unwrap();
    let line = child.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&line.stdout).starts_with("Opus 5.5 │ ctx "));
}

#[test]
fn install_keeps_a_backup_of_settings() {
    let env = Env::new("inst-b");
    write_settings(&env, &old_settings());
    assert!(install(&env).status.success());
    let backup = fs::read_dir(env.home.join(".claude"))
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("settings.json.bak-mclaude-"))
        .expect("backup file");
    let saved: Value = serde_json::from_slice(&fs::read(backup.path()).unwrap()).unwrap();
    assert_eq!(saved, old_settings());
}

#[test]
fn uninstall_restores_the_previous_status_line_exactly() {
    let env = Env::new("inst-c");
    write_settings(&env, &old_settings());
    assert!(install(&env).status.success());
    let out = script(&env, "uninstall.sh", &[]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(settings(&env), old_settings());
    assert!(!env.home.join(".local/bin/mclaude-statusbar").exists());
}

#[test]
fn reinstalling_does_not_lose_the_original_status_line() {
    let env = Env::new("inst-d");
    write_settings(&env, &old_settings());
    assert!(install(&env).status.success());
    assert!(install(&env).status.success());
    assert!(script(&env, "uninstall.sh", &[]).status.success());
    assert_eq!(settings(&env), old_settings());
}

#[test]
fn install_without_prior_status_line_is_undone_by_removing_the_key() {
    let env = Env::new("inst-e");
    write_settings(&env, &json!({"theme": "dark"}));
    assert!(install(&env).status.success());
    assert!(settings(&env).get("statusLine").is_some());
    assert!(script(&env, "uninstall.sh", &[]).status.success());
    assert_eq!(settings(&env), json!({"theme": "dark"}));
}

#[test]
fn install_creates_settings_when_absent() {
    let env = Env::new("inst-f");
    assert!(install(&env).status.success());
    assert!(settings(&env)["statusLine"]["command"].is_string());
}

#[test]
fn install_refuses_invalid_settings_and_changes_nothing() {
    let env = Env::new("inst-g");
    write_file(&settings_path(&env), "{ not json");
    let out = install(&env);
    assert!(!out.status.success());
    assert_eq!(fs::read_to_string(settings_path(&env)).unwrap(), "{ not json");
    assert!(!env.home.join(".local/bin/mclaude-statusbar").exists());
}

#[test]
fn uninstall_leaves_a_status_line_changed_by_the_user_alone() {
    let env = Env::new("inst-h");
    write_settings(&env, &old_settings());
    assert!(install(&env).status.success());
    let mine = json!({"statusLine": {"type": "command", "command": "my-own-line"}});
    write_settings(&env, &mine);
    assert!(script(&env, "uninstall.sh", &[]).status.success());
    assert_eq!(settings(&env), mine);
}

#[test]
fn nfr_7_no_daemon_refresh_interval_or_scheduler_is_configured() {
    let env = Env::new("inst-i");
    assert!(install(&env).status.success());
    let status_line = &settings(&env)["statusLine"];
    assert!(status_line.get("refreshInterval").is_none(), "{status_line}");

    for name in ["install.sh", "uninstall.sh"] {
        let text = fs::read_to_string(root().join("scripts").join(name)).unwrap();
        for word in ["crontab", "systemctl", "nohup", "refreshInterval\":"] {
            assert!(!text.contains(word), "{name} mentions {word}");
        }
    }
}

#[test]
fn nfr_7_benchmark_script_enforces_the_targets() {
    let text = fs::read_to_string(root().join("scripts/bench.sh")).unwrap();
    assert!(text.contains("TARGET_P95_MS, TARGET_RSS_KIB, TARGET_BYTES = 5.0, 8 * 1024, 2 * 1024 * 1024"));
    assert!(text.contains("sys.exit(1)"));
}

// --- Findings from the independent audit (T9) ---

#[test]
fn install_works_when_home_contains_a_space() {
    let env = Env::new("inst space");
    write_settings(&env, &old_settings());
    assert!(install(&env).status.success());
    let command = settings(&env)["statusLine"]["command"].as_str().unwrap().to_owned();
    let out = Command::new("/bin/sh")
        .args(["-c", &format!("{command} --version")])
        .env_clear()
        .env("HOME", &env.home)
        .output()
        .unwrap();
    assert!(out.status.success(), "{command}: {out:?}");
    assert!(script(&env, "uninstall.sh", &[]).status.success());
    assert_eq!(settings(&env), old_settings());
}

#[test]
fn symlinked_settings_stay_a_symlink_and_receive_the_change() {
    let env = Env::new("inst-link");
    let real = env.home.join("dotfiles/settings.json");
    write_file(&real, &old_settings().to_string());
    fs::create_dir_all(env.home.join(".claude")).unwrap();
    std::os::unix::fs::symlink(&real, settings_path(&env)).unwrap();
    assert!(install(&env).status.success());
    assert!(fs::symlink_metadata(settings_path(&env)).unwrap().file_type().is_symlink());
    let saved: Value = serde_json::from_slice(&fs::read(&real).unwrap()).unwrap();
    assert!(saved["statusLine"]["command"].as_str().unwrap().contains("mclaude-statusbar"));
    assert!(script(&env, "uninstall.sh", &[]).status.success());
    assert!(fs::symlink_metadata(settings_path(&env)).unwrap().file_type().is_symlink());
    let restored: Value = serde_json::from_slice(&fs::read(&real).unwrap()).unwrap();
    assert_eq!(restored, old_settings());
}

#[test]
fn settings_keep_non_ascii_text_and_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new("inst-utf8");
    write_settings(&env, &json!({"nota": "ação"}));
    fs::set_permissions(settings_path(&env), fs::Permissions::from_mode(0o600)).unwrap();
    assert!(install(&env).status.success());
    assert!(fs::read_to_string(settings_path(&env)).unwrap().contains("ação"));
    assert_eq!(fs::metadata(settings_path(&env)).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn new_settings_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new("inst-new");
    assert!(install(&env).status.success());
    assert_eq!(fs::metadata(settings_path(&env)).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn nfr_1_no_project_script_uses_the_network() {
    for entry in fs::read_dir(root().join("scripts")).unwrap().flatten() {
        let text = fs::read_to_string(entry.path()).unwrap();
        for tool in ["curl", "wget", "http://", "https://"] {
            assert!(!text.contains(tool), "{:?} mentions {tool}", entry.file_name());
        }
    }
}

#[test]
fn upgrading_and_uninstalling_remove_the_old_refresh_script() {
    let env = Env::new("inst-old");
    let old = env.home.join(".local/bin/mclaude-status-refresh");
    write_file(&old, "#!/bin/sh\n");
    assert!(install(&env).status.success());
    assert!(!old.exists(), "install must remove it");

    write_file(&old, "#!/bin/sh\n");
    assert!(script(&env, "uninstall.sh", &[]).status.success());
    assert!(!old.exists(), "uninstall must remove it");
}
