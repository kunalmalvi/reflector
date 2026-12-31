//! Failures of the machine and of the harness: unreadable files, stuck input and locks, odd
//! payloads, repeated refusals, shared directories and very large inputs.

mod common;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

use common::*;
use reflector::detect::CallTargets;
use reflector::engine::guard::{note_call, Announced};
use reflector::engine::messages::Reply;
use reflector::harness;
use reflector::state::{Meta, OpenFailure, Pattern, State, Store};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_reflector");
const RULE: &str = "When running `npm test`, always run `npm ci` first because tests fail otherwise.";

fn command(data: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args).env("REFLECTOR_DATA_DIR", data).current_dir(data);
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
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

fn feed(mut cmd: Command, stdin: &[u8]) -> Output {
    let mut child = start(&mut cmd);
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

fn run(data: &Path, args: &[&str], stdin: &str) -> Output {
    feed(command(data, args), stdin.as_bytes())
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

// ---------------------------------------------------------------- unreadable files

/// A link to itself cannot be read, even by root, and would be replaced by a write.
#[cfg(unix)]
fn make_unreadable(file: &Path) {
    let _ = fs::remove_file(file);
    std::os::unix::fs::symlink(file.file_name().unwrap(), file).unwrap();
    assert_ne!(fs::read(file).unwrap_err().kind(), std::io::ErrorKind::NotFound);
}

#[cfg(unix)]
fn untouched(file: &Path) -> bool {
    fs::symlink_metadata(file).unwrap().file_type().is_symlink()
}

#[cfg(unix)]
#[test]
fn an_unreadable_session_is_never_replaced() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let file = env.store.session_path("s1");
    make_unreadable(&file);

    for args in [&["add", RULE][..], &["status"], &["mode", "off"]] {
        let out = env.cli(&[args, &["--session", "s1"]].concat());
        assert_eq!(out.code, 1, "{args:?}: {}", out.out);
        assert!(out.out.contains("cannot read"), "{}", out.out);
    }
    let prompt = json!({ "session_id": "s1", "cwd": env.repo.str(), "prompt": "no, that is wrong" });
    let out = run(env.data.path(), &["hook", "user-prompt"], &prompt.to_string());
    assert_eq!((out.status.code(), text(&out).as_str()), (Some(0), ""));
    assert!(untouched(&file));
}

#[cfg(unix)]
#[test]
fn unreadable_settings_are_neither_replaced_nor_taken_for_the_defaults() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    assert_eq!(env.cli(&["mode", "confirm", "--global", "--session", "s1"]).code, 0);
    let before = fs::read(env.store.session_path("s1")).unwrap();
    let config = env.store.config_path();
    make_unreadable(&config);

    for args in [
        &["smart", "off"][..],
        &["mode", "auto", "--global"],
        &["config"],
        &["add", RULE, "--session", "s1"],
    ] {
        let out = env.cli(args);
        assert_eq!(out.code, 1, "{args:?}: {}", out.out);
        assert!(out.out.contains("cannot read"), "{}", out.out);
    }
    assert!(env.cli(&["doctor"]).out.contains("FAIL cannot read"));
    // In defaults mode this rule would be active at once instead of waiting for approval.
    for event in ["session-start", "user-prompt", "pre-tool", "post-tool", "stop"] {
        let input = json!({ "session_id": "s1", "cwd": env.repo.str(), "prompt": "go", "source": "startup",
            "tool_name": "Bash", "tool_input": { "command": "ls" }, "error": "boom", "last_assistant_message": "done" });
        let out = run(env.data.path(), &["hook", event], &input.to_string());
        assert_eq!(out.status.code(), Some(0), "{event}");
    }
    assert!(untouched(&config));
    assert_eq!(fs::read(env.store.session_path("s1")).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn unreadable_project_memory_is_never_replaced() {
    let env = Env::new();
    let cwd = env.repo.str();
    env.session("s1").prompt("go");
    assert_eq!(env.cli(&["memory", "on"]).code, 0);
    assert_eq!(env.cli(&["add", RULE, "--session", "s1"]).code, 0);
    assert_eq!(env.cli(&["remember", "r1", "--session", "s1"]).code, 0);
    let file = fs::read_dir(env.data.join("projects"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .unwrap();
    make_unreadable(&file);

    for args in [
        &["memory"][..],
        &["forget", "all"],
        &["verify"],
        &["audit"],
        &["analytics"],
    ] {
        let out = env.cli(args);
        assert_eq!(out.code, 1, "{args:?}: {}", out.out);
        assert!(out.out.contains("cannot read"), "{}", out.out);
    }
    assert!(reflector::memory::try_load_memory(&env.store, &cwd).is_err());
    // The session still works without it.
    let s = env.session("s2");
    s.start("startup");
    s.prompt("go");
    s.stop("done");
    assert!(untouched(&file));
}

// ---------------------------------------------------------------- repeated refusals

fn answer(env: &Env, platform: &str, hook: &str, payload: Value) -> String {
    harness::run(&env.store, hook, &payload, platform)
        .unwrap()
        .unwrap_or_default()
}

fn refused(out: &str) -> bool {
    out.contains(r#""deny""#) || out.contains(r#""block""#)
}

/// What `platform` sends before a call.
fn call(platform: &str, cwd: &str, id: &str, command: &str) -> Value {
    let tool = if platform == "goose" { "shell" } else { "terminal" };
    json!({ "session_id": "s", "cwd": cwd, "working_dir": cwd, "tool_use_id": id, "tool_call_id": id,
        "tool_name": tool, "tool_input": { "command": command }, "extra": { "tool_call_id": id } })
}

fn say(platform: &str, env: &Env, words: &str) {
    let cwd = env.repo.str();
    let payload = json!({ "session_id": "s", "cwd": cwd, "working_dir": cwd, "prompt": words, "message": words,
        "extra": { "user_message": words } });
    answer(env, platform, "user-prompt", payload);
}

fn report_failure(platform: &str, env: &Env, id: &str, command: &str) {
    let mut payload = call(platform, &env.repo.str(), id, command);
    match platform {
        "openhands" => {
            payload["tool_response"] = json!({ "content": "Error: missing module", "is_error": true, "exit_code": 1 });
        }
        "hermes" => {
            let result = json!({ "exit_code": 1, "output": "Error: missing module" }).to_string();
            payload["extra"] = json!({ "status": "error", "tool_call_id": id, "result": result });
        }
        _ => payload["error"] = json!("Error: missing module"),
    }
    answer(env, platform, "post-tool", payload);
}

#[test]
fn an_identical_call_is_never_refused_twice_in_a_row_to_deliver_text() {
    for platform in ["goose", "openhands", "hermes"] {
        let env = Env::new();
        let cwd = env.repo.str();
        say(platform, &env, "go");
        env.cli(&["add", RULE, "--session", "s"]);
        for turn in 0..3 {
            say(platform, &env, &format!("next thing {turn}"));
        }
        let before = |id: &str, command: &str| answer(&env, platform, "pre-tool", call(platform, &cwd, id, command));
        // Each call is made again if refused, as the refusal asks, and only then runs.
        let made = |id: &str, command: &str| {
            if refused(&before(id, command)) {
                assert!(!refused(&before(id, command)), "{platform}: {command} refused twice");
            }
        };
        made("ls", "ls");
        made("a", "npm test");
        report_failure(platform, &env, "a", "npm test");
        say(platform, &env, "run it again");
        say(platform, &env, "go on");

        // A warning and a reminder are waiting: one refusal delivers them, and the retry passes.
        let tries: Vec<bool> = (1..=4)
            .map(|i| refused(&before(&format!("b{i}"), "npm test")))
            .collect();
        assert_eq!(tries[1..], [false, false, false], "{platform}: {tries:?}");
        assert!(tries[0], "{platform}: nothing was delivered");
    }
}

#[test]
fn a_retry_after_a_preflight_refusal_is_not_refused_for_text() {
    for platform in ["goose", "openhands", "hermes"] {
        let env = Env::new();
        let cwd = env.repo.str();
        say(platform, &env, "go");
        env.cli(&["preflight", "block", "--session", "s"]);
        let before = |id: &str| answer(&env, platform, "pre-tool", call(platform, &cwd, id, "npm test"));
        for id in ["a", "b"] {
            // A warning before the second attempt refuses it once; only then does it run.
            if refused(&before(id)) {
                assert!(!refused(&before(id)), "{platform}");
            }
            report_failure(platform, &env, id, "npm test");
        }
        // Preflight refuses the third attempt. Nothing may refuse the one after it.
        let tries: Vec<bool> = (1..=3).map(|i| refused(&before(&format!("c{i}")))).collect();
        assert_eq!(tries, [true, false, false], "{platform}");
    }
}

#[test]
fn preflight_block_denies_once_per_failure() {
    let env = Env::new();
    env.store.save_config(vec![("preflight", json!("block"))]).unwrap();
    let s = env.session("s1");
    s.prompt("go");
    let input = json!({ "command": "curl localhost:3000" });
    let denied = |id: &str| {
        s.hook(
            "pre-tool",
            json!({ "tool_name": "Bash", "tool_use_id": id, "tool_input": input }),
        )
        .is_some_and(|out| out["hookSpecificOutput"]["permissionDecision"] == "deny")
    };
    s.fail_call("Bash", input.clone(), "Connection refused");
    s.fail_call("Bash", input.clone(), "Connection refused");
    assert!(denied("c1"));
    assert!(!denied("c2"), "the same failure does not deny again");
    // It failed once more, so there is a new failure to deny a retry of.
    s.fail("Bash", input.clone(), "Connection refused", "c2");
    assert!(denied("c3"));
    assert!(!denied("c4"));
    // The user speaks: what failed may work now, so it is only warned about.
    s.fail("Bash", input.clone(), "Connection refused", "c4");
    s.prompt("I started the server, try again");
    assert!(!denied("c5"), "no deny after the user's next message");
}

// ---------------------------------------------------------------- payloads, input and locks

#[test]
fn a_payload_with_a_lone_surrogate_is_read() {
    let data = TempDir::new();
    let store = Store::at(data.path());
    // What `JSON.stringify` writes for a string cut in the middle of an emoji. The escaped
    // backslash before `ud800` is text and stays.
    let payload = r#"{"session_id":"s","hook_event_name":"PostToolUseFailure","tool_name":"Bash",
        "tool_input":{"command":"npm test \\ud800"},"error":"npm ERR! boom \ud83d and \udd25 but \ud83d\udd25"}"#;
    assert!(run(data.path(), &["hook", "post-tool"], payload).status.success());
    let state = store.load_state("s", &Meta::default());
    assert_eq!(state.mistakes.len(), 1);
    assert!(
        state.mistakes[0].error.contains("boom \u{fffd} and \u{fffd} but 🔥"),
        "{}",
        state.mistakes[0].error
    );
    assert!(
        state.mistakes[0].command.ends_with(r"\ud800"),
        "{}",
        state.mistakes[0].command
    );

    // Also when a harness starts the program without arguments.
    let prompt = r#"{"session_id":"s","hook_event_name":"UserPromptSubmit","prompt":"go \ud83d"}"#;
    assert!(text(&run(data.path(), &[], prompt)).contains("UserPromptSubmit"));
    assert_eq!(store.load_state("s", &Meta::default()).clock.turn, 1);
}

/// Runs a hook whose standard input is never closed, and returns what it printed.
fn with_open_input(data: &Path, platform: &str) -> String {
    let mut child = start(&mut command(data, &["hook", "pre-tool", "--platform", platform]));
    let mut held_open = child.stdin.take().unwrap();
    held_open.write_all(br#"{"session_id":"s"}"#).unwrap();
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "still waiting for standard input"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().unwrap();
    drop(held_open);
    assert!(out.status.success());
    text(&out)
}

#[test]
fn a_hook_does_not_wait_for_standard_input_to_end() {
    let data = TempDir::new();
    assert_eq!(with_open_input(data.path(), "claude"), "");
    assert_eq!(
        with_open_input(data.path(), "cursor").trim(),
        r#"{"permission":"allow"}"#
    );
}

fn hold_lock(file: &Path) -> fs::File {
    let mut name = file.as_os_str().to_owned();
    name.push(".flock");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(name)
        .unwrap();
    lock.lock().unwrap();
    lock
}

#[test]
fn a_hook_does_not_wait_forever_for_a_lock() {
    let env = Env::new();
    env.session("s").prompt("go");
    let file = env.store.session_path("s");
    let before = fs::read(&file).unwrap();
    let held = hold_lock(&file);
    let input = json!({ "session_id": "s", "tool_name": "Bash", "tool_input": { "command": "ls" } }).to_string();
    for (platform, expected) in [("claude", ""), ("cursor", r#"{"permission":"allow"}"#)] {
        let started = Instant::now();
        let out = run(env.data.path(), &["hook", "pre-tool", "--platform", platform], &input);
        assert!(started.elapsed() < Duration::from_secs(20), "{platform}");
        assert_eq!((out.status.code(), text(&out).trim()), (Some(0), expected));
    }
    // A Claude Code hook that Cursor runs is answered as Cursor's.
    let imported = json!({ "session_id": "s", "cursor_version": "3", "tool_name": "Shell",
        "workspace_roots": [env.repo.str()], "conversation_id": "s", "tool_input": { "command": "ls" } });
    let out = run(
        env.data.path(),
        &["hook", "pre-tool", "--platform", "claude"],
        &imported.to_string(),
    );
    assert_eq!(text(&out).trim(), r#"{"permission":"allow"}"#);
    assert_eq!(fs::read(&file).unwrap(), before);
    drop(held);
}

#[test]
fn clear_waits_for_the_hook_at_work() {
    let env = Env::new();
    env.session("s1").prompt("go");
    let file = env.store.session_path("s1");
    let held = hold_lock(&file);
    let mut clear = start(&mut command(env.data.path(), &["clear", "--session", "s1"]));
    std::thread::sleep(Duration::from_millis(500));
    assert!(clear.try_wait().unwrap().is_none(), "cleared under a running hook");
    // The hook writes, as it would, before it lets go.
    fs::write(&file, fs::read(&file).unwrap()).unwrap();
    drop(held);
    assert!(clear.wait().unwrap().success());
    assert!(!file.exists());
}

#[cfg(unix)]
#[test]
fn a_failed_write_leaves_no_temporary_file() {
    let env = Env::new();
    env.session("s1").prompt("go");
    assert_eq!(env.cli(&["add", RULE, "--session", "s1"]).code, 0);
    let file = env.store.session_path("s1");
    let before = fs::read(&file).unwrap();
    // No file may grow beyond one block.
    let mut shell = Command::new("bash");
    shell
        .args([
            "-c",
            "trap '' XFSZ; ulimit -f 1; exec \"$0\" hook user-prompt --platform claude",
            BIN,
        ])
        .env("REFLECTOR_DATA_DIR", env.data.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    assert!(feed(shell, br#"{"session_id":"s1","prompt":"hi"}"#).status.success());
    assert_eq!(fs::read(&file).unwrap(), before, "the write was meant to fail");
    let left: Vec<String> = fs::read_dir(env.store.sessions_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert_eq!(left, Vec::<String>::new());
}

#[test]
fn a_flag_without_a_value_is_rejected() {
    let env = Env::new();
    for id in ["s1", "s2"] {
        env.session(id).prompt(&format!("/reflector add {RULE}"));
    }
    for args in [
        &["remove", "all", "--key"][..],
        &["remove", "all", "--key", "--session", "s1"],
        &["remove", "all", "--session"],
        &["remove", "all", "-s"],
        &["log", "--limit"],
        &["status", "--cwd"],
    ] {
        let out = env.cli(args);
        assert_eq!(out.code, 2, "{args:?}: {}", out.out);
        assert!(out.out.contains("needs a value"), "{}", out.out);
    }
    for typed in ["/reflector remove all --key", "/reflector clear --limit"] {
        let shown = env.session("s1").prompt(typed);
        assert!(shown.contains("needs a value"), "{shown}");
    }
    for id in ["s1", "s2"] {
        assert_eq!(env.session(id).state().rules[0].status.as_str(), "active", "{id}");
    }
}

// ---------------------------------------------------------------- pruning

#[cfg(unix)]
fn age(path: &Path, days: u64) {
    let then = SystemTime::now() - Duration::from_secs(days * 86_400);
    fs::File::open(path).unwrap().set_modified(then).unwrap();
}

#[cfg(unix)]
#[test]
fn pruning_removes_only_reflectors_own_files() {
    let data = TempDir::new();
    let store = Store::at(data.path());
    let sessions = store.sessions_dir();
    fs::create_dir_all(sessions.join("2026")).unwrap();
    fs::create_dir_all(sessions.join("old.json.lock")).unwrap();
    let state = r#"{"session_id":"old","mistakes":[]}"#;
    let ours = [
        "old.json",
        "old.json.12.1700000000000.tmp",
        "old.json.corrupt-1700000000000",
        "gone.json.flock",
    ];
    let others = [
        "2026/rollout.jsonl",
        "theirs.json",
        "notes.txt",
        "rollout.jsonl",
        "old.json.bak",
        "a b.json",
        "x.json.tmp",
    ];
    for name in ours.iter().chain(&others) {
        let content = if *name == "theirs.json" {
            r#"{"messages":[]}"#
        } else {
            state
        };
        fs::write(sessions.join(name), content).unwrap();
        age(&sessions.join(name), 10);
    }
    age(&sessions.join("2026"), 10);
    age(&sessions.join("old.json.lock"), 10);

    assert_eq!(store.prune_sessions(0), 0, "0 means never");
    assert_eq!(store.prune_sessions(-1), 0);
    assert!(sessions.join("old.json").exists());

    assert_eq!(store.prune_sessions(72), ours.len() + 1);
    for name in ours {
        assert!(!sessions.join(name).exists(), "{name}");
    }
    for name in others {
        assert!(sessions.join(name).exists(), "{name}");
    }
}

#[test]
fn a_ttl_of_zero_keeps_other_sessions() {
    let env = Env::new();
    env.store.save_config(vec![("ttl_hours", json!(0))]).unwrap();
    env.session("old").prompt("go");
    let file = env.store.session_path("old");
    fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(7200))
        .unwrap();
    env.session("new").start("startup");
    assert!(file.exists());
}

// ---------------------------------------------------------------- very large inputs

#[test]
fn matching_two_large_patches_is_fast() {
    let files = |dir: &str| (0..60_000).map(|i| format!("{dir}/file{i}.py")).collect::<Vec<_>>();
    let mut state = State::default();
    state.patterns.push(Pattern {
        id: "p1".to_owned(),
        open: Some(OpenFailure {
            tool: "apply_patch".to_owned(),
            files: files("aaaaaaaaaaaaaaaa"),
            ..OpenFailure::default()
        }),
        ..Pattern::default()
    });
    let mut targets = CallTargets {
        tool: "apply_patch".to_owned(),
        files: files("aaaaaaaaaaaaaaab"),
        ..CallTargets::default()
    };
    let started = Instant::now();
    note_call(
        &mut state,
        &Announced {
            id: "t1",
            agent: "",
            targets: &targets,
            summary: "",
            command: "",
            input_hash: "",
            dir: "",
        },
    );
    assert!(state.attempts.is_empty());
    targets.files.push("aaaaaaaaaaaaaaaa/file59999.py".to_owned());
    note_call(
        &mut state,
        &Announced {
            id: "t2",
            agent: "",
            targets: &targets,
            summary: "",
            command: "",
            input_hash: "",
            dir: "",
        },
    );
    assert_eq!(state.attempts.len(), 1);
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
}

#[test]
fn merging_very_many_reply_lines_is_fast() {
    let lines = |from: usize| Reply {
        dismissals: (from..from + 60_000).map(|i| format!("p{i}")).collect(),
        ..Reply::default()
    };
    let started = Instant::now();
    let mut reply = lines(0);
    reply.merge(lines(30_000));
    assert_eq!(reply.dismissals.len(), 90_000);
    assert_eq!(
        (&reply.dismissals[0][..], &reply.dismissals[89_999][..]),
        ("p0", "p89999")
    );
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
}

// ---------------------------------------------------------------- Copilot

#[test]
fn copilot_stop_waits_only_where_there_is_something_to_wait_for() {
    let env = Env::new();
    let transcript = env.data.join("events.jsonl");
    // Never finished, and larger than the part that is looked at.
    fs::write(&transcript, "{\"type\":\"user.message\"}\n".repeat(200_000)).unwrap();
    let stop = |session: &str, path: &Path| {
        let payload = json!({ "session_id": session, "cwd": env.repo.str(), "transcript_path": path });
        let started = Instant::now();
        answer(&env, "copilot", "stop", payload);
        started.elapsed()
    };
    assert!(stop("nobody", &transcript) < Duration::from_secs(1));
    env.session("s").prompt("go");
    assert!(stop("s", &env.data.join("no-such-session/events.jsonl")) < Duration::from_secs(1));
    assert!(stop("s", &transcript) < Duration::from_secs(10));
}
