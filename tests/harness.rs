//! Payloads recorded from each harness's real CLI, and what Reflector answers.

mod common;

use common::*;
use reflector::harness;
use serde_json::{json, Value};

const RULE: &str = "When running `ls`, always check that the path exists first because missing paths fail.";
const GONE: &str = "ls: cannot access '/missing': No such file or directory";

fn run(env: &Env, platform: &str, hook: &str, payload: Value) -> String {
    harness::run(&env.store, hook, &payload, platform)
        .unwrap()
        .unwrap_or_default()
}

fn json_of(out: &str) -> Value {
    serde_json::from_str(out.lines().last().unwrap_or("null")).unwrap_or(Value::Null)
}

/// A failed `ls` as each harness reports it, with the identifiers it uses.
fn failed_call(platform: &str, number: usize, cwd: &str) -> Value {
    let command = format!("ls /missing-{number}");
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
        _ => json!({ "session_id": "s", "cwd": cwd, "prompt": text }),
    }
}

const PLATFORMS: &[&str] = &["gemini", "antigravity", "copilot", "qwen", "junie", "goose", "crush"];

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
        assert_eq!(state.patterns[0].command_head, "ls", "{platform}");
        assert_eq!(state.cwd, cwd, "{platform}");
        assert_eq!(state.platform, *platform);
        let error = &state.mistakes[0].error;
        assert!(error.contains("cannot access"), "{platform}: {error}");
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
            json!({ "session_id": platform, "cwd": cwd, "tool_name": "Bash", "tool_input": { "command": "ls ." } });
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
    let call =
        json!({ "session_id": "s", "cwd": cwd, "tool_name": "run_shell_command", "tool_input": { "command": "ls ." } });
    assert_eq!(run(&env, "gemini", "pre-tool", call.clone()), "");
    let mut after = call;
    after["tool_response"] = json!({ "llmContent": "Output: a" });
    let out = json_of(&run(&env, "gemini", "post-tool", after));
    let context = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or("");
    assert!(context.contains("Rule r1 applies to this Bash call"), "{out}");
}

#[test]
fn goose_refuses_a_call_once_to_remind_of_a_rule() {
    let env = Env::new();
    let cwd = env.repo.str();
    run(&env, "goose", "user-prompt", prompt("goose", "go", &cwd));
    env.cli(&["add", RULE, "--session", "s"]);
    let call = json!({ "session_id": "s", "working_dir": cwd, "tool_call_id": "c1", "tool_name": "shell", "tool_input": { "command": "ls ." } });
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
