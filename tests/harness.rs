//! Payloads recorded from each harness's real CLI, and what Reflector answers. Cursor, Devin, Kiro,
//! Augment, Amp and Factory Droid need a paid account: their payloads are the documented shapes.

mod common;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use common::*;
use reflector::harness;
use serde_json::{json, Value};

const RULE: &str = "When running `cp`, always check that the path exists first because missing paths fail.";
const GONE: &str = "cp: cannot stat '/missing': No such file or directory";

fn run(env: &Env, platform: &str, hook: &str, payload: Value) -> String {
    harness::run(&env.store, hook, &payload, platform)
        .unwrap()
        .unwrap_or_default()
}

fn json_of(out: &str) -> Value {
    serde_json::from_str(out.lines().last().unwrap_or("null")).unwrap_or(Value::Null)
}

/// A failed `cp` as each harness reports it, with the identifiers it uses.
fn failed_call(platform: &str, number: usize, cwd: &str) -> Value {
    let command = format!("cp /missing-{number} out");
    let id = format!("call_{number}");
    match platform {
        "gemini" => json!({
            "session_id": "s", "cwd": cwd, "hook_event_name": "AfterTool",
            "tool_name": "run_shell_command", "tool_input": { "command": command },
            "tool_response": { "llmContent": format!("<untrusted_context>\nOutput: {GONE}\nExit Code: 2\nProcess Group PGID: {number}\n</untrusted_context>"), "returnDisplay": GONE },
        }),
        "antigravity" => json!({
            "conversationId": "s", "rootConversationId": "s", "cwd": cwd, "stepIdx": number,
            "toolCall": { "id": id, "name": "run_command", "args": { "CommandLine": command } },
            "error": "", "result": format!("Command exited with code 2.\n\nCommand output:\n{GONE}\r\n"),
        }),
        "copilot" => json!({
            "session_id": "s", "cwd": cwd, "hook_event_name": "PostToolUse", "tool_use_id": id,
            "tool_name": "Bash", "tool_input": { "command": command },
            "tool_result": { "result_type": "success", "text_result_for_llm": format!("{GONE}\n<shellId: {number} completed with exit code 2>") },
        }),
        "qwen" => json!({
            "session_id": "s", "cwd": cwd, "hook_event_name": "PostToolUseFailure", "tool_use_id": id,
            "tool_name": "run_shell_command", "tool_input": { "command": command },
            "error": format!("Directory: (root)\nOutput (stdout and stderr combined): {GONE}\nExecution Error: (none)\nExit Code: 2\nSignal: (none)\nProcess Group PGID: (none)"),
        }),
        "junie" => json!({
            "session_id": "s", "cwd": "/home/x/.junie", "project_path": cwd, "hook_event_name": "PostToolUse",
            "tool_name": "Bash", "tool_use_id": id, "tool_input": { "command": command },
            "tool_response": json!({ "output": format!("Command finished with exit code 2.\nCommand output:\n{GONE}\n") }).to_string(),
        }),
        "goose" => json!({
            "session_id": "s", "working_dir": cwd, "event": "PostToolUseFailure", "tool_call_id": id,
            "tool_name": "shell", "tool_input": { "command": command },
            "error": format!("{GONE}\n\nCommand exited with code 2"),
        }),
        "crush" => json!({
            "session_id": "s", "cwd": cwd, "hook_event_name": "PostToolUse", "tool_use_id": id,
            "tool_name": "bash", "tool_input": { "command": command },
            "tool_response": format!("\n{GONE}\n\nExit code 2\n\n<cwd>{cwd}</cwd>"),
        }),
        "cursor" => json!({
            "conversation_id": "s", "session_id": "s", "hook_event_name": "postToolUse", "cursor_version": "3.9.16",
            "workspace_roots": [cwd], "tool_use_id": id, "tool_name": "Shell", "tool_input": { "command": command, "cwd": "" },
            "tool_output": json!({ "output": format!("{GONE}\n"), "exitCode": 2 }).to_string(),
        }),
        "devin" => json!({
            "session_id": "s", "prompt_id": "p", "hook_event_name": "PostToolUse", "tool_use_id": id,
            "tool_name": "exec", "tool_input": { "command": command },
            "tool_response": { "success": true, "output": format!("{GONE}\n\n\nExit code: 2"), "error": null },
        }),
        "kiro" => json!({
            "session_id": "s", "cwd": cwd, "hook_event_name": "PostToolUse",
            "tool_name": "execute_bash", "tool_input": { "command": command },
            "tool_response": { "success": false, "result": [GONE] },
        }),
        "augment" => json!({
            "conversation_id": "s", "workspace_roots": [cwd], "hook_event_name": "PostToolUse",
            "tool_name": "launch-process", "tool_input": { "command": command },
            "tool_output": GONE, "tool_error": "Command failed with exit code 2",
        }),
        // What plugins/amp.ts sends.
        "amp" => json!({
            "session_id": "s", "cwd": cwd, "tool_use_id": id,
            "tool_name": "Bash", "tool_input": { "cmd": command }, "error": GONE,
        }),
        other => panic!("no payload for {other}"),
    }
}

fn prompt(platform: &str, text: &str, cwd: &str) -> Value {
    match platform {
        "antigravity" => json!({
            "conversationId": "s", "rootConversationId": "s", "cwd": cwd, "invocationNum": 0, "lastUserInput": text,
        }),
        "goose" => json!({ "session_id": "s", "working_dir": cwd, "message": text }),
        "junie" => json!({ "session_id": "s", "cwd": "/home/x/.junie", "project_path": cwd, "prompt": text }),
        "cursor" => json!({
            "conversation_id": "s", "hook_event_name": "beforeSubmitPrompt", "cursor_version": "3.9.16",
            "workspace_roots": [cwd], "prompt": text,
        }),
        "augment" => json!({
            "conversation_id": "s", "hook_event_name": "PromptSubmit", "workspace_roots": [cwd], "user_prompt": text,
        }),
        "devin" => json!({ "session_id": "s", "hook_event_name": "UserPromptSubmit", "prompt": text }),
        _ => json!({ "session_id": "s", "cwd": cwd, "prompt": text }),
    }
}

const PLATFORMS: &[&str] = &[
    "gemini",
    "antigravity",
    "copilot",
    "qwen",
    "junie",
    "goose",
    "crush",
    "cursor",
    "devin",
    "kiro",
    "augment",
    "amp",
];

fn prompt_hook(platform: &str) -> &'static str {
    if platform == "antigravity" {
        "pre-invocation"
    } else {
        "user-prompt"
    }
}

#[test]
fn three_failures_in_any_harness_make_one_pattern() {
    for platform in PLATFORMS {
        let env = Env::new();
        let cwd = env.repo.str();
        run(&env, platform, prompt_hook(platform), prompt(platform, "go", &cwd));
        for number in 1..=3 {
            run(&env, platform, "post-tool", failed_call(platform, number, &cwd));
        }
        let state = env.session("s").state();
        assert_eq!(state.patterns.len(), 1, "{platform}: {:?}", state.patterns);
        assert_eq!(state.patterns[0].count, 3, "{platform}");
        assert_eq!(state.patterns[0].command_head, "cp", "{platform}");
        // Devin's payloads name no directory.
        if *platform != "devin" {
            assert_eq!(state.cwd, cwd, "{platform}");
        }
        assert_eq!(state.platform, *platform);
        let error = &state.mistakes[0].error;
        assert!(error.contains("cannot stat"), "{platform}: {error}");
        assert!(
            !error.contains("Exit") && !error.contains("PGID"),
            "{platform}: {error}"
        );
    }
}

#[test]
fn successful_calls_are_not_mistakes() {
    let env = Env::new();
    let cwd = env.repo.str();
    for (platform, field, value) in [
        (
            "gemini",
            "tool_response",
            json!({ "llmContent": "Output: (empty)\nProcess Group PGID: 1" }),
        ),
        (
            "copilot",
            "tool_result",
            json!({ "result_type": "success", "text_result_for_llm": "\n<shellId: 1 completed with exit code 0>" }),
        ),
        ("crush", "tool_response", json!("ok\n\n<cwd>/tmp</cwd>")),
        (
            "junie",
            "tool_response",
            json!({ "output": "Command finished with exit code 0.\n" }),
        ),
    ] {
        let mut payload =
            json!({ "session_id": platform, "cwd": cwd, "tool_name": "Bash", "tool_input": { "command": "cp . x" } });
        payload[field] = value;
        run(&env, platform, "post-tool", payload);
        assert!(env.session(platform).state().mistakes.is_empty(), "{platform}");
    }
}

/// The request for a rule arrives in the shape each harness reads.
#[test]
fn each_harness_is_answered_in_its_own_shape() {
    let asked = |platform: &str| {
        let env = Env::new();
        let cwd = env.repo.str();
        run(&env, platform, prompt_hook(platform), prompt(platform, "go", &cwd));
        let mut last = String::new();
        for number in 1..=3 {
            last = run(&env, platform, "post-tool", failed_call(platform, number, &cwd));
        }
        (env, json_of(&last))
    };
    let request = "Repeated mistake: pattern p1";
    let contains = |value: &Value| value.as_str().unwrap_or("").contains(request);

    assert!(contains(&asked("gemini").1["hookSpecificOutput"]["additionalContext"]));
    assert!(contains(&asked("qwen").1["hookSpecificOutput"]["additionalContext"]));
    assert!(contains(&asked("junie").1["hookSpecificOutput"]["additionalContext"]));
    assert!(contains(&asked("copilot").1["additionalContext"]));
    assert!(contains(&asked("crush").1["context"]));
    assert!(contains(&asked("cursor").1["additional_context"]));
    for platform in ["devin", "kiro", "augment", "amp"] {
        let out = asked(platform).1;
        assert!(
            contains(&out["hookSpecificOutput"]["additionalContext"]),
            "{platform}: {out}"
        );
        // Amp's plugin reads Claude Code's answers, which name a failure's own event.
        let event = if platform == "amp" {
            "PostToolUseFailure"
        } else {
            "PostToolUse"
        };
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], event, "{platform}");
    }

    // Antigravity cannot be told after a tool call; the next model call carries the request.
    let (env, out) = asked("antigravity");
    assert_eq!(out, Value::Null);
    let cwd = env.repo.str();
    let next = json!({ "conversationId": "s", "rootConversationId": "s", "cwd": cwd, "invocationNum": 1 });
    let out = json_of(&run(&env, "antigravity", "pre-invocation", next.clone()));
    assert!(
        contains(&out["injectSteps"][0]["systemMessage"]["systemMessage"]),
        "{out}"
    );
    assert_eq!(run(&env, "antigravity", "pre-invocation", next), "", "once");

    // Goose is told when the turn ends.
    let (env, out) = asked("goose");
    assert_eq!(out, Value::Null);
    let stop = json!({ "session_id": "s", "working_dir": env.repo.str(), "last_assistant_message": "Done." });
    let out = json_of(&run(&env, "goose", "stop", stop.clone()));
    assert_eq!(out["decision"], "block", "{out}");
    assert!(contains(&out["reason"]));
    assert_eq!(run(&env, "goose", "stop", stop), "", "asked once");
}

#[test]
fn harnesses_that_can_continue_a_turn_are_asked_to() {
    for (platform, decision) in [
        ("gemini", "deny"),
        ("antigravity", "continue"),
        ("copilot", "block"),
        ("crush", ""),
        ("devin", "block"),
        ("augment", ""),
        ("amp", "block"),
    ] {
        let env = Env::new();
        let cwd = env.repo.str();
        run(&env, platform, prompt_hook(platform), prompt(platform, "go", &cwd));
        for number in 1..=3 {
            run(&env, platform, "post-tool", failed_call(platform, number, &cwd));
        }
        let stop = match platform {
            "antigravity" => json!({ "conversationId": "s", "rootConversationId": "s", "cwd": cwd }),
            _ => json!({ "session_id": "s", "cwd": cwd, "last_assistant_message": "Done." }),
        };
        let out = json_of(&run(&env, platform, "stop", stop));
        assert_eq!(out["decision"].as_str().unwrap_or(""), decision, "{platform}: {out}");
    }
}

#[test]
fn a_rule_is_saved_from_each_harness_and_reaches_the_next_call() {
    let env = Env::new();
    let cwd = env.repo.str();
    let line = format!("Adding rule [p1]: \"{RULE}\"");
    run(&env, "gemini", "user-prompt", prompt("gemini", "go", &cwd));
    for number in 1..=3 {
        run(&env, "gemini", "post-tool", failed_call("gemini", number, &cwd));
    }
    run(
        &env,
        "gemini",
        "stop",
        json!({ "session_id": "s", "cwd": cwd, "prompt_response": line }),
    );
    assert_eq!(env.session("s").state().rules[0].text, RULE);

    // Gemini has no context before a call, so the reminder follows it.
    let call = json!({ "session_id": "s", "cwd": cwd, "tool_name": "run_shell_command", "tool_input": { "command": "cp . x" } });
    assert_eq!(run(&env, "gemini", "pre-tool", call.clone()), "");
    let mut after = call;
    after["tool_response"] = json!({ "llmContent": "Output: a" });
    let out = json_of(&run(&env, "gemini", "post-tool", after));
    let context = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or("");
    assert!(context.contains("Rule r1 applies to this Bash call"), "{out}");
}

#[test]
fn copilot_stop_waits_for_a_transcript_that_does_not_exist_yet() {
    let env = Env::new();
    let cwd = env.repo.str();
    run(&env, "copilot", "user-prompt", prompt("copilot", "go", &cwd));
    for number in 1..=3 {
        run(&env, "copilot", "post-tool", failed_call("copilot", number, &cwd));
    }
    // On the first turn of a session Copilot creates the file only after it has started the Stop hook.
    let transcript = env.repo.join("events.jsonl");
    let said = json!({ "type": "assistant.message", "data": { "content": format!("Adding rule [p1]: \"{RULE}\"") } });
    let ended = json!({ "type": "hook.start", "data": { "hookType": "agentStop" } });
    let path = transcript.clone();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        fs::write(path, format!("{said}\n{ended}\n")).unwrap();
    });
    let stop = json!({ "session_id": "s", "cwd": cwd, "transcript_path": transcript.to_str().unwrap() });
    run(&env, "copilot", "stop", stop);
    writer.join().unwrap();
    assert_eq!(env.session("s").state().rules[0].text, RULE);
}

/// Seen with Copilot CLI 1.0.129 in a resumed session: the file still ends with the turn before.
#[test]
fn copilot_stop_waits_for_this_turn_not_the_one_before() {
    let env = Env::new();
    let cwd = env.repo.str();
    run(&env, "copilot", "user-prompt", prompt("copilot", "go", &cwd));
    for number in 1..=3 {
        run(&env, "copilot", "post-tool", failed_call("copilot", number, &cwd));
    }
    let transcript = env.repo.join("events.jsonl");
    let event =
        |kind: &str, at: &str, data: Value| json!({ "type": kind, "timestamp": at, "data": data }).to_string() + "\n";
    let user = |at: &str| event("user.message", at, json!({ "content": "go" }));
    let said = |at: &str, words: &str| event("assistant.message", at, json!({ "content": words }));
    let ended = |at: &str| event("hook.start", at, json!({ "hookType": "agentStop" }));
    let before = user("2026-01-01T00:00:00.000Z")
        + &said("2026-01-01T00:00:01.000Z", "Done.")
        + &ended("2026-01-01T00:00:01.100Z");
    fs::write(&transcript, &before).unwrap();
    let whole = before
        + &user("2026-01-01T00:05:00.000Z")
        + &said("2026-01-01T00:05:01.000Z", &format!("Adding rule [p1]: \"{RULE}\""))
        + &ended("2026-01-01T00:05:01.100Z");
    let path = transcript.clone();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        fs::write(path, whole).unwrap();
    });
    let stop = json!({
        "session_id": "s", "cwd": cwd, "transcript_path": transcript.to_str().unwrap(),
        "timestamp": "2026-01-01T00:05:01.100Z",
    });
    run(&env, "copilot", "stop", stop);
    writer.join().unwrap();
    assert_eq!(env.session("s").state().rules[0].text, RULE);
}

/// Seen with Kilo Code 7.11.3: `kilo run` wraps the message in quotation marks.
#[test]
fn a_message_kilo_wraps_in_quotation_marks_is_still_the_users() {
    for platform in ["kilo", "opencode"] {
        for (sent, said) in [
            (
                r#""このプロジェクトでは必ず pnpm を使ってください""#,
                "このプロジェクトでは必ず pnpm を使ってください",
            ),
            (
                r#""always add \"use strict\" to new files""#,
                "always add \"use strict\" to new files",
            ),
        ] {
            let env = Env::new();
            let cwd = env.repo.str();
            run(&env, platform, "user-prompt", prompt(platform, sent, &cwd));
            assert_eq!(env.session("s").state().last_prompt.text, said);
        }
        // Quoted words inside a message of one's own are left alone.
        let env = Env::new();
        let sent = r#""yes" means "no" here"#;
        run(&env, platform, "user-prompt", prompt(platform, sent, &env.repo.str()));
        assert_eq!(env.session("s").state().last_prompt.text, sent);
    }
}

#[test]
fn goose_refuses_a_call_once_to_remind_of_a_rule() {
    let env = Env::new();
    let cwd = env.repo.str();
    run(&env, "goose", "user-prompt", prompt("goose", "go", &cwd));
    env.cli(&["add", RULE, "--session", "s"]);
    let call = json!({ "session_id": "s", "working_dir": cwd, "tool_call_id": "c1", "tool_name": "shell", "tool_input": { "command": "cp . x" } });
    let out = json_of(&run(&env, "goose", "pre-tool", call.clone()));
    assert_eq!(out["decision"], "block", "{out}");
    assert!(out["reason"].as_str().unwrap().contains(RULE));
    let mut again = call;
    again["tool_call_id"] = json!("c2");
    assert_eq!(run(&env, "goose", "pre-tool", again), "");
}

#[test]
fn reflector_does_not_read_its_own_words_as_the_users() {
    let env = Env::new();
    let cwd = env.repo.str();
    run(&env, "copilot", "user-prompt", prompt("copilot", "go", &cwd));
    let own = "[Reflector] Repeated mistake: that is wrong, you broke it again";
    assert_eq!(run(&env, "copilot", "user-prompt", prompt("copilot", own, &cwd)), "");
    assert!(env.session("s").state().mistakes.is_empty());

    let wrapped = "<hook_context>Active rules</hook_context>\n\nthat is wrong";
    run(&env, "gemini", "user-prompt", prompt("gemini", wrapped, &cwd));
    let state = env.session("s").state();
    assert_eq!(state.mistakes[0].description, "that is wrong");
}

#[test]
fn an_antigravity_subagent_shares_the_session() {
    let env = Env::new();
    let cwd = env.repo.str();
    run(&env, "antigravity", "pre-invocation", prompt("antigravity", "go", &cwd));
    let mut call = failed_call("antigravity", 1, &cwd);
    call["conversationId"] = json!("child");
    run(&env, "antigravity", "post-tool", call);
    let state = env.session("s").state();
    assert_eq!(state.mistakes.len(), 1);
    assert_eq!(state.clock.turn, 1);
}

#[test]
fn junies_closing_call_is_not_a_tool_call() {
    let env = Env::new();
    let cwd = env.repo.str();
    let call = json!({ "session_id": "s", "project_path": cwd, "tool_name": "submit", "tool_input": {} });
    assert_eq!(run(&env, "junie", "pre-tool", call), "");
    assert_eq!(env.session("s").state().clock.tool_calls, 0);
}

#[test]
fn hermes_runs_reflector_from_its_skill_message() {
    let env = Env::new();
    let cwd = env.repo.str();
    let say = |text: &str| {
        run(
            &env,
            "hermes",
            "user-prompt",
            json!({ "session_id": "s", "cwd": cwd, "extra": { "user_message": text } }),
        )
    };
    say("go");
    let skill = "[IMPORTANT: The user has invoked the \"reflector\" skill, indicating they want you to follow its instructions.]\n\nbody\n\nUser instruction: list";
    let out = json_of(&say(skill));
    assert!(
        out["context"]
            .as_str()
            .unwrap_or("")
            .contains("The user ran a Reflector command"),
        "{out}"
    );
}

/// Runs the program as a harness does, with `home` as the user's home directory.
fn program(env: &Env, home: &Path, args: &[&str], stdin: &str) -> String {
    program_with(env, home, args, stdin, &[])
}

fn program_with(env: &Env, home: &Path, args: &[&str], stdin: &str, vars: &[(&str, &str)]) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_reflector"));
    command
        .args(args)
        .env("REFLECTOR_DATA_DIR", env.data.path())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .current_dir(env.repo.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in [
        "REFLECTOR_MODE",
        "REFLECTOR_THRESHOLD",
        "REFLECTOR_MEMORY",
        "GROK_HOOK_EVENT",
        "DROID_PLUGIN_ROOT",
        "DEVIN_PLUGIN_ROOT",
        "CLAUDECODE",
        "CLAUDE_PLUGIN_ROOT",
        "PLUGIN_ROOT",
    ] {
        command.env_remove(name);
    }
    command.envs(vars.iter().copied());
    let mut child = start(&mut command);
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{args:?}");
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

/// Three failed calls, which leave a pattern asking for a rule.
fn fail_thrice(env: &Env, platform: &str) {
    let cwd = env.repo.str();
    run(env, platform, "user-prompt", prompt(platform, "go", &cwd));
    for number in 1..=3 {
        run(env, platform, "post-tool", failed_call(platform, number, &cwd));
    }
}

fn cursor_event(env: &Env, fields: Value) -> Value {
    let mut payload =
        json!({ "conversation_id": "s", "cursor_version": "3.9.16", "workspace_roots": [env.repo.str()] });
    payload
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    payload
}

#[test]
fn cursor_always_answers_its_permission_hooks() {
    let env = Env::new();
    let call = |command: &str| {
        cursor_event(
            &env,
            json!({ "tool_name": "Shell", "tool_use_id": command, "tool_input": { "command": command } }),
        )
    };
    let allow = r#"{"permission":"allow"}"#;
    // Before there is any session, and when nothing is learned.
    assert_eq!(run(&env, "cursor", "pre-tool", call("cp a b")), allow);
    let out = run(&env, "cursor", "user-prompt", prompt("cursor", "go", &env.repo.str()));
    assert_eq!(json_of(&out), json!({ "continue": true }));
    assert_eq!(run(&env, "cursor", "pre-tool", call("cp a b")), allow);
    let aborted = cursor_event(&env, json!({ "status": "aborted", "loop_count": 0 }));
    assert_eq!(run(&env, "cursor", "stop", aborted), "{}");
    // Nothing to read, not even a session id.
    assert_eq!(run(&env, "cursor", "pre-tool", json!({})), allow);

    // A blocked call says why in both fields. It is blocked after failing twice in a row.
    env.cli(&["preflight", "block", "--session", "s"]);
    for attempt in ["first", "second"] {
        let mut failed = call("rg --foo x");
        failed["tool_use_id"] = json!(attempt);
        run(&env, "cursor", "pre-tool", failed.clone());
        failed["tool_output"] = json!(r#"{"output":"rg: unrecognized flag --foo","exitCode":2}"#);
        run(&env, "cursor", "post-tool", failed);
    }
    let out = json_of(&run(&env, "cursor", "pre-tool", call("rg --foo x")));
    assert_eq!(out["permission"], "deny", "{out}");
    assert!(out["user_message"].as_str().unwrap().contains("already failed"));
    assert_eq!(out["user_message"], out["agent_message"]);
}

#[test]
fn a_refused_call_in_cursor_is_not_a_mistake() {
    let env = Env::new();
    run(&env, "cursor", "user-prompt", prompt("cursor", "go", &env.repo.str()));
    let failure = |kind: &str| {
        cursor_event(
            &env,
            json!({ "hook_event_name": "postToolUseFailure", "tool_name": "Write", "tool_use_id": kind,
                "tool_input": { "file_path": "a.ts" }, "error_message": "EACCES: permission denied, open 'a.ts'",
                "failure_type": kind, "is_interrupt": false }),
        )
    };
    run(&env, "cursor", "post-tool", failure("permission_denied"));
    assert!(env.session("s").state().mistakes.is_empty());
    run(&env, "cursor", "post-tool", failure("error"));
    assert_eq!(env.session("s").state().mistakes.len(), 1);
}

#[test]
fn cursor_is_asked_and_heard_through_its_reply() {
    let stop = |env: &Env, loops: u32| {
        let payload = cursor_event(
            env,
            json!({ "status": "completed", "loop_count": loops, "transcript_path": null }),
        );
        json_of(&run(env, "cursor", "stop", payload))
    };
    let reply = |env: &Env, text: &str| {
        let payload = cursor_event(env, json!({ "text": text }));
        assert_eq!(run(env, "cursor", "agent-response", payload), "{}");
    };

    // A reply Reflector cannot read would make asking pointless.
    let env = Env::new();
    fail_thrice(&env, "cursor");
    assert_eq!(stop(&env, 0), json!({}));

    reply(&env, "Done.");
    let out = stop(&env, 0);
    assert!(
        out["followup_message"].as_str().unwrap_or("").contains("pattern p1"),
        "{out}"
    );
    reply(&env, "Done again.");
    assert_eq!(stop(&env, 1), json!({}));

    reply(&env, &format!("Adding rule [p1]: \"{RULE}\""));
    stop(&env, 0);
    assert_eq!(env.session("s").state().rules[0].text, RULE);
}

#[test]
fn cursor_transcripts_are_read() {
    let env = Env::new();
    fail_thrice(&env, "cursor");
    let transcript = env.data.join("transcript.jsonl");
    let line = |role: &str, text: &str| {
        json!({ "role": role, "message": { "content": [{ "type": "text", "text": text }] } }).to_string()
    };
    let lines = [
        line("user", "go"),
        line("assistant", &format!("Adding rule [p1]: \"{RULE}\"")),
        line("assistant", "Done."),
    ];
    fs::write(&transcript, lines.join("\n")).unwrap();
    let payload = cursor_event(&env, json!({ "status": "completed", "transcript_path": transcript }));
    run(&env, "cursor", "stop", payload);
    assert_eq!(env.session("s").state().rules[0].text, RULE);
}

#[test]
fn a_claude_plugin_that_cursor_runs_records_once() {
    let env = Env::new();
    let home = common::TempDir::new();
    let cwd = env.repo.str();
    let claude = ["hook", "post-tool", "--platform", "claude"];
    let mut last = String::new();
    program(
        &env,
        home.path(),
        &["hook", "user-prompt", "--platform", "claude"],
        &prompt("cursor", "go", &cwd).to_string(),
    );
    for number in 1..=3 {
        last = program(
            &env,
            home.path(),
            &claude,
            &failed_call("cursor", number, &cwd).to_string(),
        );
    }
    // Cursor's compatibility layer reads Claude Code's answers.
    let out = json_of(&last);
    let context = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or("");
    assert!(context.contains("pattern p1"), "{out}");
    assert_eq!(env.session("s").state().platform, "cursor");

    // Started bare, as by a host that ignores `args`: still a hook, never the CLI's text.
    let mut before = failed_call("cursor", 4, &cwd);
    before["hook_event_name"] = json!("preToolUse");
    before["tool_input"] = json!({ "command": "true" });
    before.as_object_mut().unwrap().remove("tool_output");
    let allow = r#"{"permission":"allow"}"#;
    assert_eq!(program(&env, home.path(), &[], &before.to_string()), allow);

    // With Cursor's own hooks in place, the plugin's stay out of the way.
    fs::create_dir_all(home.join(".cursor")).unwrap();
    fs::write(
        home.join(".cursor/hooks.json"),
        r#"{"hooks":{"stop":[{"command":"reflector hook stop --platform cursor"}]}}"#,
    )
    .unwrap();
    let mistakes = env.session("s").state().mistakes.len();
    assert_eq!(
        program(&env, home.path(), &claude, &failed_call("cursor", 5, &cwd).to_string()),
        "{}"
    );
    assert_eq!(env.session("s").state().mistakes.len(), mistakes);
    let pre = ["hook", "pre-tool", "--platform", "claude"];
    assert_eq!(program(&env, home.path(), &pre, &before.to_string()), allow);
}

#[test]
fn a_claude_plugin_that_droid_or_devin_runs_records_once() {
    for (variable, file) in [
        ("DROID_PLUGIN_ROOT", ".factory/settings.json"),
        ("DEVIN_PLUGIN_ROOT", ".config/devin/config.json"),
    ] {
        let env = Env::new();
        let home = common::TempDir::new();
        let payload = json!({ "session_id": "s", "cwd": env.repo.str(), "prompt": "go" }).to_string();
        let args = ["hook", "user-prompt", "--platform", "claude"];
        let name = if variable.starts_with("DROID") {
            "droid"
        } else {
            "devin"
        };
        fs::create_dir_all(home.join(file).parent().unwrap()).unwrap();
        fs::write(home.join(file), format!("reflector hook stop --platform {name}")).unwrap();
        // Devin keeps its configuration under %APPDATA% on Windows.
        let data = home.join(".config").to_string_lossy().into_owned();
        program_with(
            &env,
            home.path(),
            &args,
            &payload,
            &[(variable, "x"), ("APPDATA", &data)],
        );
        assert!(!env.store.session_exists("s"), "{name}");
        program(&env, home.path(), &args, &payload);
        assert!(env.store.session_exists("s"), "{name}");
    }
}

#[test]
fn cursor_is_answered_even_when_reflector_cannot_read_the_payload() {
    let env = Env::new();
    for input in ["not json", "", "{}", "[1]"] {
        let out = program(
            &env,
            env.data.path(),
            &["hook", "pre-tool", "--platform", "cursor"],
            input,
        );
        assert_eq!(out, r#"{"permission":"allow"}"#, "{input}");
    }
}

#[test]
fn the_kiro_ide_reports_a_result_as_text() {
    let env = Env::new();
    let cwd = env.repo.str();
    let call = |number: u32, result: String| {
        let mut payload = failed_call("kiro", number as usize, &cwd);
        payload["tool_response"] = json!(result);
        run(&env, "kiro", "post-tool", payload);
        env.session("s").state().mistakes.len()
    };
    run(&env, "kiro", "user-prompt", prompt("kiro", "go", &cwd));
    assert_eq!(call(1, "Output:\nExit Code: 2 is printed\nExit Code: 0".to_owned()), 0);
    assert_eq!(call(2, format!("Output:\n{GONE}\nExit Code: 2")), 1);
}

/// Recorded from Kiro CLI 3.14.0: the status is in `tool_response_details`, not in the text.
#[test]
fn the_kiro_cli_says_beside_the_text_whether_a_call_worked() {
    let env = Env::new();
    let cwd = env.repo.str();
    let call = |number: u32, tool: &str, input: Value, response: &str, details: Value| {
        let id = format!("tooluse_{number}");
        let base = json!({
            "session_id": "s", "cwd": cwd, "tool_name": tool, "tool_input": input, "tool_use_id": id,
        });
        let mut pre = base.clone();
        pre["hook_event_name"] = json!("PreToolUse");
        run(&env, "kiro", "pre-tool", pre);
        let mut post = base;
        post["hook_event_name"] = json!("PostToolUse");
        post["tool_response"] = json!(response);
        post["tool_response_details"] = details;
        run(&env, "kiro", "post-tool", post);
        env.session("s").state()
    };
    run(&env, "kiro", "user-prompt", prompt("kiro", "go", &cwd));
    let failed = |code: Value| json!({ "success": false, "result": code });

    let state = call(
        1,
        "read_file",
        json!({ "path": "nope.txt" }),
        "Caught error reading: ENOENT: no such file or directory, stat 'nope.txt'",
        failed(json!({})),
    );
    // Looking for what is not there is a mistake only when repeated.
    assert!(state.recent_calls.last().unwrap().failed);
    assert_eq!(state.mistakes.len(), 0);
    let state = call(
        2,
        "str_replace",
        json!({ "path": "app.ts", "oldStr": "a", "newStr": "b" }),
        "Caught an error while replacing string: String 'a' not found in app.ts",
        failed(json!({})),
    );
    assert_eq!(state.mistakes.len(), 1);
    // The note Kiro adds after the status when its sandbox is on.
    let state = call(
        3,
        "execute_bash",
        json!({ "command": "python app.py" }),
        "Output:\nbash: python: command not found\n\n\nExit Code: 127\n\nThis command failed while running with the OS sandbox enabled. Sandbox restrictions may have contributed; the exact cause could not be determined.",
        failed(json!({ "exit_code": 127 })),
    );
    assert_eq!(state.mistakes.len(), 2);
    let error = &state.mistakes[1].error;
    assert!(!error.contains("sandbox") && error.contains("python"), "{error}");

    // A retry the harness reports as exit status 0 proves the fix.
    let state = call(
        4,
        "execute_bash",
        json!({ "command": "python3 app.py" }),
        "Output:\nok\n\nExit Code: 0",
        json!({ "success": true, "result": { "exit_code": 0 } }),
    );
    assert_eq!(state.rules.len(), 1, "{:?}", state.patterns);
    assert!(state.rules[0].text.contains("`python3`"), "{}", state.rules[0].text);
}

/// A status a command prints is not the harness's own.
#[test]
fn what_a_command_prints_is_no_status_on_kiro() {
    let env = Env::new();
    let cwd = env.repo.str();
    run(&env, "kiro", "user-prompt", prompt("kiro", "go", &cwd));
    for (id, command, response, success) in [
        (
            "a",
            "python app.py",
            "Output:\nbash: python: command not found\nExit Code: 127",
            false,
        ),
        ("b", "python3 app.py", "Output:\nExit Code: 0\n\nExit Code: 0", true),
    ] {
        let base = json!({
            "session_id": "s", "cwd": cwd, "tool_name": "execute_bash", "tool_use_id": id,
            "tool_input": { "command": command },
        });
        run(&env, "kiro", "pre-tool", base.clone());
        let mut post = base;
        post["tool_response"] = json!(response);
        post["tool_response_details"] = json!({ "success": success });
        run(&env, "kiro", "post-tool", post);
    }
    assert!(env.session("s").state().rules.is_empty());
}

/// Kiro adds what these events print to the context as it is.
#[test]
fn kiro_takes_plain_text_before_a_turn() {
    let env = Env::new();
    let cwd = env.repo.str();
    run(&env, "kiro", "user-prompt", prompt("kiro", "go", &cwd));
    env.cli(&["add", RULE, "--session", "s"]);
    let out = run(&env, "kiro", "user-prompt", prompt("kiro", "go on", &cwd));
    assert!(out.starts_with("[Reflector]") && out.contains(RULE), "{out}");
}

/// Seen with Kiro CLI 3.14.0: Stop can run before the reply is in the log.
#[test]
fn a_reply_that_reaches_kiros_log_late_is_still_read() {
    let env = Env::new();
    let home = common::TempDir::new();
    fail_thrice(&env, "kiro");
    let log = home.join(".kiro/sessions/0123abcd/s/messages.jsonl");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let record = |payload: Value| json!({ "id": "1", "timestamp": "t", "payload": payload }).to_string() + "\n";
    let before = record(json!({ "type": "turn_start" }))
        + &record(json!({ "type": "assistant", "operationType": "Say", "content": "I will look." }))
        + &record(json!({ "type": "tool_call" }))
        + &record(json!({ "type": "tool_result" }));
    fs::write(&log, &before).unwrap();
    let reply = record(
        json!({ "type": "assistant", "operationType": "Say", "content": format!("Adding rule [p1]: \"{RULE}\"") }),
    );
    let late = {
        let (log, whole) = (log.clone(), before + &reply);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            fs::write(log, whole).unwrap();
        })
    };
    let stop = json!({ "hook_event_name": "Stop", "session_id": "s", "cwd": env.repo.str() }).to_string();
    program(&env, home.path(), &["hook", "stop", "--platform", "kiro"], &stop);
    late.join().unwrap();
    assert_eq!(env.session("s").state().rules.len(), 1);
}

/// Seen with Kiro CLI 3.14.0: after a held Stop, no second Stop runs.
#[test]
fn what_kiro_answers_to_a_held_turn_is_read_with_the_next_message() {
    let env = Env::new();
    let home = common::TempDir::new();
    fail_thrice(&env, "kiro");
    let log = home.join(".kiro/sessions/0123abcd/s/messages.jsonl");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let record = |payload: Value| json!({ "id": "1", "timestamp": "t", "payload": payload }).to_string() + "\n";
    let say = |words: &str| record(json!({ "type": "assistant", "operationType": "Say", "content": words }));
    let turn = record(json!({ "type": "turn_start" })) + &say("I gave up.");
    fs::write(&log, &turn).unwrap();
    let stop = json!({ "hook_event_name": "Stop", "session_id": "s", "cwd": env.repo.str() }).to_string();
    let held = json_of(&program(
        &env,
        home.path(),
        &["hook", "stop", "--platform", "kiro"],
        &stop,
    ));
    assert_eq!(held["decision"], "block", "{held}");

    let answer = say(&format!("Adding rule [p1]: \"{RULE}\""));
    fs::write(&log, turn + &answer + &record(json!({ "type": "turn_end" }))).unwrap();
    assert!(env.session("s").state().rules.is_empty());
    let next = prompt("kiro", "go on", &env.repo.str()).to_string();
    let told = program(&env, home.path(), &["hook", "user-prompt", "--platform", "kiro"], &next);
    assert_eq!(env.session("s").state().rules.len(), 1);
    assert!(told.contains(RULE), "{told}");
}

#[test]
fn kiros_reply_is_read_from_its_session_log() {
    let env = Env::new();
    let home = common::TempDir::new();
    fail_thrice(&env, "kiro");
    let stop = json!({ "hook_event_name": "Stop", "session_id": "s", "cwd": env.repo.str() }).to_string();
    let args = ["hook", "stop", "--platform", "kiro"];
    // No log, so nothing is asked for.
    assert_eq!(program(&env, home.path(), &args, &stop), "");

    let log = home.join(".kiro/sessions/0123abcd/s/messages.jsonl");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let record = |payload: Value| json!({ "id": "1", "timestamp": "t", "payload": payload }).to_string() + "\n";
    let say = |kind: &str, text: &str| record(json!({ "type": "assistant", "operationType": kind, "content": text }));
    let turn = record(json!({ "type": "turn_start" }));
    fs::write(&log, turn.clone() + &say("Say", "Done.")).unwrap();
    let out = json_of(&program(&env, home.path(), &args, &stop));
    assert_eq!(out["decision"], "block", "{out}");
    assert!(out["reason"].as_str().unwrap().contains("pattern p1"));

    // Reasoning is not the reply, and an earlier turn is not this one.
    let line = format!("Adding rule [p1]: \"{RULE}\"");
    fs::write(&log, say("Say", &line) + &turn + &say("Reasoning", &line)).unwrap();
    program(&env, home.path(), &args, &stop);
    assert!(env.session("s").state().rules.iter().all(|r| r.text != RULE));
    fs::write(&log, turn + &say("Say", &line)).unwrap();
    program(&env, home.path(), &args, &stop);
    assert_eq!(env.session("s").state().rules[0].text, RULE);
}

#[test]
fn augment_saves_rules_at_stop_and_leaves_commands_to_the_agent() {
    let env = Env::new();
    let cwd = env.repo.str();
    fail_thrice(&env, "augment");
    let command = prompt(
        "augment",
        "/reflector add \"When testing, always run it because.\"",
        &cwd,
    );
    assert_eq!(run(&env, "augment", "user-prompt", command), "");
    assert!(env.session("s").state().rules.is_empty());

    let stop = json!({ "hook_event_name": "Stop", "conversation_id": "s", "workspace_roots": [cwd],
        "agent_stop_cause": "end_turn",
        "conversation": { "userPrompt": "go", "agentTextResponse": format!("Adding rule [p1]: \"{RULE}\""), "agentCodeResponse": [] } });
    let out = json_of(&run(&env, "augment", "stop", stop));
    assert!(out.get("decision").is_none(), "{out}");
    assert_eq!(env.session("s").state().rules[0].text, RULE);
}

/// Factory Droid reports no failed calls, so corrections are what it learns from.
#[test]
fn droid_saves_rules_from_its_transcript() {
    let env = Env::new();
    let cwd = env.repo.str();
    let mut asked = String::new();
    for _ in 0..3 {
        let text = "that is wrong, you did not run the tests";
        asked = run(&env, "droid", "user-prompt", prompt("droid", text, &cwd));
    }
    let out = json_of(&asked);
    assert_eq!(out["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit", "{out}");
    let transcript = env.data.join("droid.jsonl");
    let stop = json!({ "hook_event_name": "Stop", "session_id": "s", "cwd": cwd,
        "transcript_path": transcript, "stop_hook_active": false });
    // Its format is not documented: where no reply is found, the turn is not held.
    fs::write(&transcript, "{\"kind\":\"other\"}\n").unwrap();
    assert!(json_of(&run(&env, "droid", "stop", stop.clone()))
        .get("decision")
        .is_none());

    let entry = json!({ "type": "message", "message": { "role": "assistant",
        "content": [{ "type": "text", "text": format!("Adding rule [p1]: \"{RULE}\"") }] } });
    fs::write(&transcript, entry.to_string()).unwrap();
    run(&env, "droid", "stop", stop);
    assert_eq!(env.session("s").state().rules[0].text, RULE);

    let edit = json!({ "session_id": "s", "cwd": cwd, "tool_name": "Create",
        "tool_input": { "file_path": "a.txt", "content": "x" }, "tool_response": { "filePath": "a.txt", "success": true } });
    let mistakes = env.session("s").state().mistakes.len();
    run(&env, "droid", "post-tool", edit);
    assert_eq!(env.session("s").state().mistakes.len(), mistakes);
}
