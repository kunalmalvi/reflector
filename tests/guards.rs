//! Subagents, preflight, the stale-edit guard, the thrash breaker, acknowledgements and reports.

mod common;

use common::*;
use reflector::engine::messages::draft_rule;
use reflector::engine::rules_for_tool_call;
use reflector::hooks::cap_text;
use reflector::state::Preflight;
use serde_json::json;

const RG_ERROR: &str = "rg: unrecognized flag --foo";

fn block_mode(env: &Env) {
    env.store
        .save_config(vec![("preflight", json!(Preflight::Block.as_str()))])
        .unwrap();
}

#[test]
fn subagents_receive_rules_and_their_reports_can_save_them() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let start = |s: &Session| context(&s.hook("subagent-start", json!({ "agent_id": "sub-1" })));
    assert_eq!(start(&s), "", "no rules, no injection");
    s.learn_edit_rule();
    let text = start(&s);
    assert!(
        text.contains("Rules learned earlier in this session") && text.contains("r1. When editing"),
        "{text}"
    );
    for _ in 0..4 {
        let prompt =
            json!({ "agent_id": "sub-1", "prompt": "No, that is wrong. I already told you to use the other file." });
        assert_eq!(s.hook("user-prompt", prompt), None);
    }
    assert!(s.state().patterns.iter().all(|p| p.source.as_str() == "tool"));

    for _ in 0..3 {
        s.fail_call("Bash", json!({ "command": "rg --foo x" }), RG_ERROR);
    }
    let report = "Report: done.\nI noticed I made this mistake 3 times. Adding rule [p2]: \"When searching with `rg`, never pass `--foo` because ripgrep has no such flag; check `rg --help` first.\"";
    let saved = s.hook(
        "subagent-stop",
        json!({ "agent_id": "sub-1", "last_assistant_message": report }),
    );
    assert!(system_message(&saved).contains("r2 active (from subagent)"));
    // Codex reports subagent turns through Stop with an agent id; they are never blocked.
    let via_stop = s.hook(
        "stop",
        json!({ "agent_id": "sub-2", "last_assistant_message": "nothing", "stop_hook_active": false }),
    );
    assert_eq!(via_stop, None);
}

#[test]
fn preflight_warns_before_an_identical_rerun() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let call = json!({ "command": "rg --foo x" });
    s.fail_call("Bash", call.clone(), RG_ERROR);
    let text = s.pre("Bash", call).1;
    assert!(
        text.contains("This exact call already failed once") && text.contains("No files were changed"),
        "{text}"
    );
    assert_eq!(s.pre("Bash", json!({ "command": "rg -n x" })).1, "");
}

#[test]
fn preflight_ignores_test_reruns_after_a_change() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let call = json!({ "command": "pytest -q" });
    s.fail_call(
        "Bash",
        call.clone(),
        "FAILED tests/test_a.py::test_x - AssertionError: assert 1 == 2\n1 failed",
    );
    assert!(s.pre("Bash", call.clone()).1.contains("already failed once"));
    s.pre("Edit", json!({ "file_path": "app.py" }));
    assert_eq!(s.pre("Bash", call.clone()).1, "");
    s.pre("Bash", json!({ "command": "sed -i 's/1/2/' app.py" }));
    assert_eq!(s.pre("Bash", call).1, "");
}

#[test]
fn preflight_block_denies_an_immediate_identical_retry() {
    let env = Env::new();
    block_mode(&env);
    let s = env.session("s1");
    s.prompt("go");
    let call = json!({ "command": "fd pattern" });
    s.fail_call("Bash", call.clone(), "bash: fd: command not found");
    s.fail_call("Bash", call.clone(), "bash: fd: command not found");
    let out = s
        .hook(
            "pre-tool",
            json!({ "tool_name": "Bash", "tool_use_id": "z", "tool_input": call }),
        )
        .unwrap();
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(out["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .contains("already failed 2 times"));
}

#[test]
fn stale_edit_guard_warns_denies_once_and_clears_after_a_read() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("Fix src/api.ts");
    let edit = |old: &str| json!({ "file_path": "src/api.ts", "old_string": old });
    s.fail_call("Edit", edit("a"), "String to replace not found in file src/api.ts");
    assert!(s.pre("Edit", edit("b")).1.contains("Stale-edit guard"));
    block_mode(&env);
    let denied = s
        .hook(
            "pre-tool",
            json!({ "tool_name": "Edit", "tool_use_id": "e3", "tool_input": edit("c") }),
        )
        .unwrap();
    assert_eq!(denied["hookSpecificOutput"]["permissionDecision"], "deny");
    let calls = s.state().recent_calls.len();
    assert!(
        s.pre("Edit", edit("d")).1.contains("Stale-edit guard"),
        "denies once, then warns"
    );
    assert_eq!(
        s.state().recent_calls.len(),
        calls + 1,
        "the denied call was not logged"
    );
    s.pre("Read", json!({ "file_path": "src/api.ts" }));
    assert_eq!(s.pre("Edit", edit("exact")).1, "");
}

#[test]
fn reading_through_the_shell_satisfies_the_guard_but_writing_does_not() {
    let env = Env::new();
    let patch = "*** Begin Patch\n*** Update File: src/app.ts\n@@\n-a\n+b\n*** End Patch";
    let failed_patch = |id: &str| {
        let s = env.codex(id);
        s.prompt("patch it");
        s.fail_call(
            "apply_patch",
            json!({ "command": patch }),
            "apply_patch verification failed: failed to find expected lines",
        );
        s
    };
    let corrected = json!({ "command": patch.replace("-a", "-a2") });
    let reads = failed_patch("reads");
    reads.pre("Bash", json!({ "command": "sed -n '1,80p' src/app.ts 2>/dev/null" }));
    assert!(!reads
        .pre("apply_patch", corrected.clone())
        .1
        .contains("Stale-edit guard"));
    let writes = failed_patch("writes");
    for command in ["echo x > src/app.ts", "sed -i 's/a/b/' src/app.ts", "cat src/other.ts"] {
        writes.pre("Bash", json!({ "command": command }));
    }
    assert!(writes.pre("apply_patch", corrected).1.contains("Stale-edit guard"));
}

#[test]
fn thrash_breaker_needs_failures_in_a_row() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("start the server and push");
    let fail = |command: &str, error: &str| s.fail_call("Bash", json!({ "command": command }), error);
    assert_eq!(
        fail(
            "node server.js",
            "Error: listen EADDRINUSE: address already in use :::3000"
        ),
        ""
    );
    assert_eq!(fail("git push origin main", "fatal: rejected non-fast-forward"), "");
    assert!(fail("docker ps", "Cannot connect to the Docker daemon")
        .contains("Thrash breaker: 3 consecutive tool failures"));
    assert_eq!(s.state().thrash_alerts, 1);
    // Claude Code reports no successes: calls without a failure still break the run.
    for command in ["cat one", "frobnicate", "git psh", "make nope"] {
        for _ in 0..4 {
            s.pre("Bash", json!({ "command": "echo ok" }));
        }
        assert!(!fail(command, &format!("{command}: command not found")).contains("Thrash breaker"));
    }
    assert_eq!(s.state().thrash_alerts, 1);
}

#[test]
fn acknowledgements_record_corrections_the_prompt_hook_missed() {
    let env = Env::new();
    let s = env.session("s1");
    for prompt in [
        "indent with tabs in the config parser",
        "the config parser must use tabs",
        "use tabs in the config parser please",
    ] {
        let told = s.prompt(prompt);
        assert!(!told.contains("pattern p1"), "{told}");
        s.stop("You're right, sorry. I switched the config parser to tabs.");
    }
    let state = s.state();
    assert_eq!(state.patterns.len(), 1);
    assert_eq!(
        (state.patterns[0].count, state.patterns[0].status.as_str()),
        (3, "pending")
    );
}

#[test]
fn breaking_a_user_rule_counts_against_it() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    env.cli(&["add", "When running `pytest` in this repo, always run it from the backend directory because imports fail from the root.", "--session", "s1"]);
    s.prompt("next");
    let out = s.fail_call("Bash", json!({ "command": "pytest -q" }), MISSING_MODULE);
    assert!(
        out.contains("repeats pattern p1, which rule r1 is meant to prevent"),
        "{out}"
    );
    let rule = &s.state().rules[0];
    assert_eq!((rule.recurrences, rule.pattern_id.as_deref()), (1, Some("p1")));
}

#[test]
fn per_type_thresholds() {
    let env = Env::new();
    assert!(env.cli(&["type-threshold", "recall", "2"]).out.contains("recall: 2"));
    let s = env.session("s1");
    s.prompt("use the staging database");
    s.prompt("I already told you, use the staging database.");
    assert!(s
        .prompt("As I said before, the staging database!")
        .contains("Repeated mistake: pattern p1 (recall"));
    assert!(env
        .cli(&["status", "--session", "s1"])
        .out
        .contains("threshold 3 (recall 2)"));
}

#[test]
fn report_and_proven_export() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.learn_edit_rule();
    for _ in 0..5 {
        s.pre("Bash", json!({ "command": "ls" }));
    }
    s.fail_call("Bash", json!({ "command": "rg --foo x" }), RG_ERROR);
    s.fail_call("Bash", json!({ "command": "rg --foo y" }), RG_ERROR);
    let report = env.cli(&["report", "--session", "s1"]).out;
    assert!(report.starts_with("# Reflector session report"));
    assert!(report.contains("| 3 | 0 | 0 | worked |"), "{report}");
    assert!(
        report.contains("## Repeated mistakes without a rule\n\n- p2 tool_usage/wrong_params, 2x"),
        "{report}"
    );
    assert!(report.contains("## Worth keeping permanently"));
    assert!(env
        .cli(&["export", "--proven", "--session", "s1"])
        .out
        .contains("When editing a file"));
}

#[test]
fn injected_context_stays_under_the_limit() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    for i in 0..12 {
        let filler = "and cost time ".repeat(10);
        let rule = format!("When editing module{i} files in package{i}, always run the package{i} unit tests and the linter for module{i} before moving on because breakage in module{i} went unnoticed {filler}.");
        let rule: String = rule.chars().take(318).collect();
        env.cli(&["add", &rule, "--session", "s1"]);
    }
    assert!(s.prompt("next").chars().count() <= 9000);
    let capped = cap_text(&"x".repeat(20_000));
    assert!(capped.chars().count() <= 9000 && capped.contains("truncated; run /reflector status"));
}

#[test]
fn the_most_specific_rules_come_first() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("Edit API file");
    for rule in [
        "When editing with Edit, always Read the file first because stale lines fail.",
        "When changing files under `src/api/`, always keep JSON keys camelCase because mobile clients break.",
    ] {
        assert_eq!(env.cli(&["add", rule, "--session", "s1"]).code, 0);
    }
    let call = json!({ "file_path": "src/api/users.ts" });
    let state = s.state();
    let ranked: Vec<&str> = rules_for_tool_call(&state, "Edit", &call, 3)
        .iter()
        .map(|&i| state.rules[i].id.as_str())
        .collect();
    assert_eq!(ranked, ["r2", "r1"]);
    let text = s.pre("Edit", call).1;
    assert!(text.contains("Rule r2 applies") && text.contains("Rule r1 applies"));
}

#[test]
fn drafts_cover_environment_and_directory_fixes() {
    let env = Env::new();
    env.store.save_config(vec![("smart", json!(false))]).unwrap();
    let s = env.session("s1");
    s.prompt("Run tests");
    s.fail_call(
        "Bash",
        json!({ "command": "npm test" }),
        "Error: DATABASE_URL required unless NODE_ENV=test",
    );
    let fix = json!({ "command": "NODE_ENV=test npm test" });
    let (id, _) = s.pre("Bash", fix.clone());
    s.succeed("Bash", fix, "ok", &id);
    s.stop_again("Tests passed with NODE_ENV=test.");
    s.prompt("Run pytest");
    s.fail_call(
        "Bash",
        json!({ "command": "pytest -q" }),
        "ModuleNotFoundError: No module named 'app'",
    );
    let fix = json!({ "command": "cd backend && pytest -q" });
    let (id, _) = s.pre("Bash", fix.clone());
    s.succeed("Bash", fix, "ok", &id);
    s.stop_again("Ran from backend.");
    let state = s.state();
    assert!(draft_rule(&state, &state.patterns[0])
        .unwrap()
        .contains("NODE_ENV=test"));
    assert!(draft_rule(&state, &state.patterns[1])
        .unwrap()
        .contains("run it from the `backend` directory"));
}

#[test]
fn the_oldest_unused_rule_is_retired_and_never_the_new_one() {
    let env = Env::new();
    env.store.save_config(vec![("max_rules", json!(1))]).unwrap();
    let s = env.session("s1");
    s.prompt("go");
    env.cli(&["add", PYTEST_RULE, "--session", "s1"]);
    s.learn_edit_rule();
    let state = s.state();
    assert_eq!(state.rules.len(), 2);
    assert_eq!(
        state.rules[1].status.as_str(),
        "active",
        "the new rule stays when only user rules could go"
    );
}
