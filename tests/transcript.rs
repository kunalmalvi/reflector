//! Rules written before the final message of a turn.

mod common;

use std::fs;

use common::*;
use serde_json::{json, Value};

const RULE: &str = "When running `cp`, always check that the path exists first because missing paths fail.";

fn line(rule: &str, pattern: &str) -> String {
    format!("I noticed I made this mistake 3 times. Adding rule [{pattern}]: \"{rule}\"")
}

/// The entries Claude Code writes, one content block each.
fn claude(role: &str, block: Value) -> Value {
    json!({ "type": role, "message": { "role": role, "content": [block] } })
}

fn said(text: &str) -> Value {
    claude("assistant", json!({ "type": "text", "text": text }))
}

fn tool_result() -> Value {
    claude(
        "user",
        json!({ "type": "tool_result", "tool_use_id": "t", "content": "ok" }),
    )
}

fn prompt(text: &str) -> Value {
    json!({ "type": "user", "message": { "role": "user", "content": text } })
}

fn write(env: &Env, name: &str, entries: &[Value]) -> String {
    let path = env.data.join(name);
    let lines: Vec<String> = entries.iter().map(Value::to_string).collect();
    fs::write(&path, lines.join("\n")).unwrap();
    path.to_string_lossy().into_owned()
}

/// A session in which Reflector has just asked for a rule.
fn asked(env: &Env) -> Session<'_> {
    let s = env.session("s1");
    s.prompt("go");
    for name in ["a", "b", "c"] {
        s.fail_call(
            "Bash",
            json!({ "command": format!("cp /missing-{name} out") }),
            "cp: cannot stat: No such file or directory",
        );
    }
    s
}

fn stop(s: &Session, transcript: &str, last: &str, active: bool) -> Option<Value> {
    s.hook(
        "stop",
        json!({ "transcript_path": transcript, "last_assistant_message": last, "stop_hook_active": active }),
    )
}

fn rules(s: &Session) -> Vec<String> {
    s.state().rules.iter().map(|r| r.text.clone()).collect()
}

#[test]
fn a_rule_written_before_more_tool_calls_is_saved() {
    let env = Env::new();
    let s = asked(&env);
    let transcript = write(
        &env,
        "t.jsonl",
        &[
            prompt("go"),
            said(&line(RULE, "p1")),
            claude(
                "assistant",
                json!({ "type": "tool_use", "id": "t", "name": "Bash", "input": {} }),
            ),
            tool_result(),
            said("Done."),
        ],
    );
    let out = stop(&s, &transcript, "Done.", false);
    assert!(system_message(&out).contains("r1 active"), "{out:?}");
    assert!(out.unwrap().get("decision").is_none(), "the model is not asked again");
    assert_eq!(rules(&s), [RULE]);
}

#[test]
fn a_codex_rollout_is_read_too() {
    let env = Env::new();
    let s = asked(&env);
    let message = |role: &str, kind: &str, text: &str| {
        json!({ "type": "response_item",
                "payload": { "type": "message", "role": role, "content": [{ "type": kind, "text": text }] } })
    };
    let transcript = write(
        &env,
        "rollout.jsonl",
        &[
            message("user", "input_text", "go"),
            message("assistant", "output_text", &line(RULE, "p1")),
            json!({ "type": "response_item", "payload": { "type": "function_call", "name": "shell" } }),
            message("developer", "input_text", "[Reflector] context"),
            message("assistant", "output_text", "Done."),
        ],
    );
    stop(&s, &transcript, "Done.", false);
    assert_eq!(rules(&s), [RULE]);
}

#[test]
fn earlier_turns_and_quoted_lines_are_not_saved() {
    let env = Env::new();
    let s = asked(&env);
    let other = "When editing `a.rs`, always read it first because edits failed.";
    let transcript = write(
        &env,
        "t.jsonl",
        &[
            prompt("an earlier turn"),
            said(&line(RULE, "p1")),
            prompt("show me the docs"),
            // Quoted while working: no open request for p7 or for a revision.
            said(&format!("{}\nRevising rule [r1]: \"{other}\"", line(other, "p7"))),
            tool_result(),
            said("That is the example."),
        ],
    );
    let out = stop(&s, &transcript, "That is the example.", true);
    assert!(rules(&s).is_empty(), "{out:?}");
}

#[test]
fn a_line_read_twice_and_a_corrected_line_cause_no_complaint() {
    let env = Env::new();
    let s = asked(&env);
    let transcript = write(
        &env,
        "t.jsonl",
        &[
            prompt("go"),
            said("Adding rule [p1]: \"be careful\""),
            tool_result(),
            said(&line(RULE, "p1")),
        ],
    );
    // The final message differs from the transcript entry, as when it has several text blocks.
    let out = stop(&s, &transcript, &format!("{}\nThat is all.", line(RULE, "p1")), false);
    assert_eq!(rules(&s), [RULE]);
    assert!(out.unwrap().get("decision").is_none());
}

#[test]
fn feedback_from_the_stop_hook_ends_what_was_already_read() {
    let env = Env::new();
    let s = asked(&env);
    let feedback = json!({ "type": "user", "isMeta": true,
                           "message": { "role": "user", "content": "Stop hook feedback:\nwrite the rule" } });
    let transcript = write(
        &env,
        "t.jsonl",
        &[
            prompt("go"),
            said("Adding rule [p1]: \"be careful\""),
            feedback,
            said(&line(RULE, "p1")),
        ],
    );
    let out = stop(&s, &transcript, &line(RULE, "p1"), true);
    assert_eq!(system_message(&out), format!("Reflector: r1 active: {RULE}"));
}

#[test]
fn a_subagent_rule_written_mid_task_is_saved() {
    let env = Env::new();
    let s = asked(&env);
    let mut entries = vec![
        prompt("do the task"),
        said(&line(RULE, "p1")),
        tool_result(),
        said("Report."),
    ];
    for entry in &mut entries {
        entry["isSidechain"] = json!(true);
    }
    let transcript = write(&env, "agent.jsonl", &entries);
    s.hook(
        "subagent-stop",
        json!({ "agent_id": "a1", "agent_transcript_path": transcript, "last_assistant_message": "Report." }),
    );
    assert_eq!(rules(&s), [RULE]);
}

#[test]
fn a_rule_that_leaves_out_always_is_completed() {
    for (written, saved) in [
        (
            "When running pytest, ensure the 'app' module is installed because imports fail.",
            "When running pytest, always ensure the 'app' module is installed because imports fail.",
        ),
        (
            "When running npm test, do not guess the script name because it fails.",
            "When running npm test, never guess the script name because it fails.",
        ),
    ] {
        let env = Env::new();
        let s = asked(&env);
        let out = s.stop(&line(written, "p1"));
        assert_eq!(rules(&s), [saved], "{out:?}");
    }
    let env = Env::new();
    let s = asked(&env);
    s.stop(&line("When running ls, maybe look around because it fails.", "p1"));
    assert!(rules(&s).is_empty(), "other wording is still asked for again");
}
