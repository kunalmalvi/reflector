//! The compiled program: entry points, exit codes, environment and concurrency.

mod common;

use std::io::Write;
use std::process::{Command, Output, Stdio};

use common::{start, TempDir};
use reflector::state::{Meta, Store};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_reflector");

fn command(data: &TempDir, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env("REFLECTOR_DATA_DIR", data.path())
        .current_dir(data.path());
    for name in [
        "REFLECTOR_MODE",
        "REFLECTOR_THRESHOLD",
        "REFLECTOR_MEMORY",
        "REFLECTOR_SESSION_ID",
        "REFLECTOR_DEBUG",
        "CLAUDE_SESSION_ID",
        "CODEX_THREAD_ID",
    ] {
        cmd.env_remove(name);
    }
    cmd
}

fn run(data: &TempDir, args: &[&str], stdin: &str) -> Output {
    let mut child = start(
        command(data, args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn hooks_exit_zero_and_stay_silent_on_bad_input() {
    let data = TempDir::new();
    for input in [
        "not json",
        "",
        "{}",
        "[1]",
        "null",
        "{\"session_id\": 7, \"tool_input\": 3}",
    ] {
        for event in ["user-prompt", "pre-tool", "post-tool", "stop", "no-such-hook"] {
            let out = run(&data, &["hook", event], input);
            assert_eq!(out.status.code(), Some(0), "{event} {input}");
            assert!(out.stderr.is_empty(), "{event} {input}");
        }
    }
    assert_eq!(stdout(&run(&data, &["hook", "stop"], "{}")), "");
}

#[test]
fn a_hook_prints_one_json_object() {
    let data = TempDir::new();
    let input = |n: u32| {
        json!({ "session_id": "s", "cwd": data.str(), "hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
            "tool_use_id": format!("t{n}"), "tool_input": { "command": "rg --foo x" }, "error": "rg: unrecognized flag --foo" })
        .to_string()
    };
    let outputs: Vec<String> = (1..=3)
        .map(|n| stdout(&run(&data, &["hook", "post-tool", "--platform", "claude"], &input(n))))
        .collect();
    assert_eq!(outputs[0], "");
    let third: serde_json::Value = serde_json::from_str(&outputs[2]).unwrap();
    assert_eq!(third["hookSpecificOutput"]["hookEventName"], "PostToolUseFailure");
}

#[test]
fn a_hook_payload_without_arguments_still_runs_the_hook() {
    let data = TempDir::new();
    let prompt =
        json!({ "session_id": "bare", "cwd": data.str(), "hook_event_name": "UserPromptSubmit", "prompt": "go" });
    let out = run(&data, &[], &prompt.to_string());
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout(&out).contains("Reflector rule from"), "{}", stdout(&out));
    assert_eq!(
        Store::at(data.path()).load_state("bare", &Meta::default()).clock.turn,
        1
    );
    // Anything else on standard input leaves the bare command as `status`.
    assert!(stdout(&run(&data, &[], "not a payload")).contains("Reflector: session bare"));
}

#[test]
fn a_bare_run_does_not_wait_for_standard_input_to_end() {
    let data = TempDir::new();
    let mut child = start(command(&data, &[]).stdin(Stdio::piped()).stdout(Stdio::null()));
    let held_open = child.stdin.take();
    let started = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(started.elapsed().as_secs() < 30, "still waiting for standard input");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    drop(held_open);
}

#[test]
fn exit_codes_and_selftest() {
    let data = TempDir::new();
    for platform in ["claude", "codex"] {
        let out = run(&data, &["selftest", platform], "");
        assert!(stdout(&out).contains("All checks passed"), "{}", stdout(&out));
    }
    assert_eq!(run(&data, &["help"], "").status.code(), Some(0));
    assert_eq!(run(&data, &["status"], "").status.code(), Some(1), "no session yet");
    run(&data, &["hook", "user-prompt"], r#"{"session_id":"s","prompt":"hi"}"#);
    assert_eq!(
        run(&data, &["mode", "banana", "--session", "s"], "").status.code(),
        Some(2)
    );
    assert_eq!(stdout(&run(&data, &["version"], "")).trim(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn environment_overrides_apply() {
    let data = TempDir::new();
    let out = command(&data, &["config", "--json"])
        .env("REFLECTOR_MODE", "confirm")
        .env("REFLECTOR_THRESHOLD", "5")
        .env("REFLECTOR_MEMORY", "project")
        .output()
        .unwrap();
    let config: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(
        (&config["mode"], &config["threshold"], &config["memory"]),
        (&json!("confirm"), &json!(5), &json!("project"))
    );
}

#[test]
fn a_lock_left_behind_by_a_dead_process_does_not_block() {
    let data = TempDir::new();
    let store = Store::at(data.path());
    std::fs::create_dir_all(store.sessions_dir()).unwrap();
    // A leftover lock file is unlocked, and a 0.x lock directory is ignored.
    std::fs::write(store.sessions_dir().join("s.json.flock"), "").unwrap();
    std::fs::create_dir(store.sessions_dir().join("s.json.lock")).unwrap();
    let out = run(
        &data,
        &["hook", "user-prompt"],
        &json!({ "session_id": "s", "cwd": data.str(), "prompt": "go" }).to_string(),
    );
    assert!(out.status.success());
    assert_eq!(store.load_state("s", &Meta::default()).clock.turn, 1);
}

#[test]
fn no_mistake_is_lost_when_many_hooks_run_at_once() {
    let data = TempDir::new();
    let count = 200;
    let children: Vec<_> = (0..count)
        .map(|i| {
            let mut child = start(
                command(&data, &["hook", "post-tool", "--platform", "claude"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null()),
            );
            let input = json!({ "session_id": "busy", "cwd": data.str(), "hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
                "tool_use_id": format!("t{i}"), "tool_input": { "command": format!("cmd{i}") }, "error": format!("cmd{i}: command not found") });
            child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
            child
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(
        Store::at(data.path())
            .load_state("busy", &Meta::default())
            .mistakes
            .len(),
        count
    );
}
