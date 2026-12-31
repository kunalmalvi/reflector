//! The main loop: detect, request a rule, save it, inject it, measure it.

mod common;

use common::*;
use serde_json::json;

#[test]
fn repeated_failure_warns_requests_saves_injects_and_reminds() {
    let env = Env::new();
    let s = env.session("s1");
    s.start("startup");
    s.prompt("refactor the module");
    let out = s.three_edit_failures();
    assert_eq!(out[0], "");
    assert!(out[1].contains("Same mistake 2 times"), "{}", out[1]);
    assert!(
        out[2].contains("Repeated mistake: pattern p1 (tool_usage/edit_mismatch) happened 3 times"),
        "{}",
        out[2]
    );
    assert!(out[2].contains("Adding rule [p1]"));

    let saved = s.stop(&format!(
        "Done.\n\n**I noticed I made this mistake 3 times. Adding rule [p1]:** \"{EDIT_RULE}\""
    ));
    assert!(system_message(&saved).contains("r1 active"));
    assert!(saved.unwrap().get("decision").is_none());

    let next = s.prompt("next task");
    assert!(
        next.contains("Rules updated") && next.contains("r1. When editing a file with the Edit tool"),
        "{next}"
    );
    let readme = json!({ "file_path": "README.md" });
    assert!(s
        .pre("Edit", readme.clone())
        .1
        .contains("Rule r1 applies to this Edit call"));
    assert_eq!(s.pre("Edit", readme).1, "", "reminder has a per-turn cooldown");
}

#[test]
fn rule_stays_quiet_when_unrelated_and_survives_compaction() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.three_edit_failures();
    s.save_rule("p1", EDIT_RULE);
    s.prompt("next");
    assert_eq!(s.pre("Bash", json!({ "command": "ls" })).1, "");
    let restored = context(&s.start("compact"));
    assert!(
        restored.contains("restored after compaction") && restored.contains("r1."),
        "{restored}"
    );
}

#[test]
fn stop_nudges_once_when_the_request_is_ignored() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.three_edit_failures();
    let nudge = s.stop("Fixed the edits.").unwrap();
    assert_eq!(nudge["decision"], "block");
    assert!(nudge["reason"].as_str().unwrap().contains("pattern p1"));
    // Ignored again: the turn is not held a second time, and Reflector writes the rule itself.
    let out = s.stop_again("Still no rule.").unwrap();
    assert!(out.get("decision").is_none(), "{out}");
    assert!(system_message(&Some(out)).contains("as the model wrote no rule"));
    assert!(s.state().rules[0].plain);
}

#[test]
fn invalid_rule_is_rejected_with_reasons_and_the_turn_continues_once() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.three_edit_failures();
    let res = s
        .stop("Adding rule [p1]: \"When coding, always be careful because mistakes.\"")
        .unwrap();
    assert_eq!(res["decision"], "block");
    let reason = res["reason"].as_str().unwrap();
    assert!(
        reason.contains("could not save") && reason.contains("not actionable"),
        "{reason}"
    );
    assert!(s.state().rules.is_empty());
}

#[test]
fn corrections_group_and_count_for_the_third_time() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("write the config parser");
    s.stop("Here is a Python version of the config parser.");
    assert_eq!(s.prompt("No, it's Ruby, not Python."), "");
    let third = s.prompt("For the third time: the config parser is Ruby!");
    assert!(third.contains("Repeated mistake: pattern p1 (recall/"), "{third}");
    assert!(
        third.contains("after your reply: \"Here is a Python version"),
        "{third}"
    );
    let state = s.state();
    assert_eq!(state.patterns.len(), 1);
    assert_eq!(state.patterns[0].count, 3);
}

#[test]
fn unrelated_corrections_stay_apart_and_dismissed_patterns_stay_silent() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("start");
    s.prompt("No, wrong branch, use develop");
    s.prompt("That is wrong, the date format must be ISO 8601");
    assert_eq!(s.state().patterns.len(), 2);

    let t = env.session("s2");
    t.prompt("start");
    t.prompt("no, wrong file, use main.go");
    t.prompt("no, wrong file, main.go please");
    assert_eq!(env.cli(&["dismiss", "p1", "--session", "s2"]).code, 0);
    assert_eq!(t.prompt("no, wrong file again, main.go"), "");
    assert_eq!(t.state().patterns[0].status.as_str(), "dismissed");
}

#[test]
fn a_rule_that_keeps_failing_is_revised() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.learn_edit_rule();
    let first = s.fail_call("Edit", json!({ "file_path": "b.ts" }), EDIT_ERROR);
    assert!(first.contains("repeats pattern p1, which rule r1"), "{first}");
    let second = s.fail_call("Edit", json!({ "file_path": "c.ts" }), EDIT_ERROR);
    assert!(second.contains("Rule r1 did not prevent the mistake"), "{second}");
    let revised = s.stop("Revising rule [r1]: \"When editing any file with the Edit tool, always Read the exact lines again immediately before each edit because earlier reads went stale after my own edits.\"");
    assert!(system_message(&revised).contains("r1 revised"));
    let rule = &s.state().rules[0];
    assert_eq!((rule.recurrences, rule.history.len()), (0, 1));
}

#[test]
fn learns_what_fixed_a_failure_and_drafts_a_rule() {
    let env = Env::new();
    env.store.save_config(vec![("smart", json!(false))]).unwrap();
    let s = env.session("s1");
    s.prompt("run tests");
    s.fail_call("Bash", json!({ "command": "pytest -q" }), MISSING_MODULE);
    s.pre("Read", json!({ "file_path": "backend/conftest.py" }));
    let fix = json!({ "command": "cd backend && pytest -q" });
    let (id, _) = s.pre("Bash", fix.clone());
    s.succeed("Bash", fix, "ok", &id);
    s.stop("Tests pass.");
    s.prompt("add a test");
    let call = json!({ "command": "pytest -q tests/test_new.py" });
    let warn = s.fail_call("Bash", call.clone(), MISSING_MODULE);
    assert!(
        warn.contains("Last time this worked: Bash: cd backend && pytest -q"),
        "{warn}"
    );
    let (id, retry) = s.pre("Bash", call.clone());
    assert!(retry.contains("This exact call already failed once"), "{retry}");
    assert!(retry.contains("What worked before: Bash: cd backend && pytest -q"));
    let request = s.fail("Bash", call, MISSING_MODULE, &id);
    assert!(
        !request.contains("exact call that just failed"),
        "preflight already warned"
    );
    assert!(request.contains("What worked after an earlier failure: Bash: cd backend && pytest -q"));
    assert!(
        request.contains("When running `pytest`, always run it from the `backend` directory"),
        "{request}"
    );
}

#[test]
fn confirm_mode_proposes_and_approve_activates() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    env.cli(&["mode", "confirm", "--session", "s1"]);
    assert!(s.three_edit_failures()[2].contains("Proposing rule [p1]"));
    let out = s.stop(&format!("Proposing rule [p1]: \"{EDIT_RULE}\""));
    assert!(system_message(&out).contains("proposed"));
    assert_eq!(s.state().rules[0].status.as_str(), "proposed");
    assert!(env
        .cli(&["approve", "r1", "--session", "s1"])
        .out
        .contains("Activated r1"));
    assert_eq!(s.state().rules[0].status.as_str(), "active");
}

#[test]
fn codex_is_told_to_type_dollar_reflector() {
    // The Codex app rejects `/reflector`.
    let env = Env::new();
    let s = env.codex("s1");
    s.prompt("go");
    env.cli(&["mode", "confirm", "--session", "s1"]);
    s.prompt(
        "$reflector add 'When running `dist/reflector selftest`, always read its output because it lists each step.'",
    );
    let shown = s.prompt("$reflector remove r9");
    assert!(shown.contains("See $reflector list."), "{shown}");
    let listed = s.prompt("$reflector list");
    assert!(listed.contains("`dist/reflector selftest`"), "{listed}");
}

#[test]
fn a_command_described_differently_is_still_the_same_call() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let call = |description: &str| json!({ "command": "pytest -q", "description": description });
    s.fail_call("Bash", call("Run the tests"), MISSING_MODULE);
    let (_, warned) = s.pre("Bash", call("Try the tests again"));
    assert!(warned.contains("This exact call already failed once"), "{warned}");
}

#[test]
fn mode_off_tracks_and_a_tool_call_is_counted_once() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    env.cli(&["disable", "--session", "s1"]);
    assert!(s.three_edit_failures().iter().all(|t| !t.contains("Repeated mistake")));
    assert_eq!(s.state().mistakes.len(), 3);
    s.fail("Edit", json!({ "file_path": "a.ts" }), EDIT_ERROR, "same");
    s.fail("Edit", json!({ "file_path": "a.ts" }), EDIT_ERROR, "same");
    assert_eq!(s.state().mistakes.len(), 4);
}

#[test]
fn clear_deletes_the_session_and_other_exits_keep_it() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.hook("session-end", json!({ "reason": "prompt_input_exit" }));
    assert!(env.store.session_exists("s1"));
    s.hook("session-end", json!({ "reason": "clear" }));
    assert!(!env.store.session_exists("s1"));
}

#[test]
fn codex_reads_failures_from_output_runs_commands_and_confirms_fixes() {
    let env = Env::new();
    let s = env.codex("codex-1");
    s.prompt("go");
    let patch = "*** Begin Patch\n*** Update File: src/a.ts\n@@\n-old\n+new\n*** End Patch";
    let fixed = "*** Begin Patch\n*** Update File: src/a.ts\n@@\n-const a = 1\n+const a = 2\n*** End Patch";
    s.fail_call(
        "apply_patch",
        json!({ "command": patch }),
        "apply_patch verification failed: Failed to find expected lines in src/a.ts",
    );
    s.pre("Bash", json!({ "command": "sed -n 1,80p src/a.ts" }));
    let (id, _) = s.pre("apply_patch", json!({ "command": fixed }));
    s.succeed(
        "apply_patch",
        json!({ "command": fixed }),
        "Success. Updated the following files:\nM src/a.ts",
        &id,
    );
    assert_eq!(s.state().patterns[0].fixes.len(), 1);
    let out = s.prompt("/reflector stats");
    assert!(
        out.contains("already been executed") && out.contains("tool_usage    1"),
        "{out}"
    );
}

#[test]
fn the_reflector_command_is_run_by_the_prompt_hook() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    for prompt in ["/reflector list", "/reflector:reflector"] {
        let out = s.prompt(prompt);
        assert!(out.contains("already been executed"), "{out}");
    }
    assert!(s
        .prompt("/reflector add \"When pushing with `git push`, always pull first because pushes get rejected.\"")
        .contains("Added r1"));
    assert_eq!(s.state().clock.turn, 1, "commands are not turns");
}

#[test]
fn corrupt_session_file_is_moved_aside() {
    let env = Env::new();
    let s = env.session("broken");
    std::fs::create_dir_all(env.store.sessions_dir()).unwrap();
    std::fs::write(env.store.session_path("broken"), "{not json").unwrap();
    s.prompt("hello");
    let kept = std::fs::read_dir(env.store.sessions_dir())
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("broken.json.corrupt-"));
    assert!(kept);
    assert_eq!(s.state().clock.turn, 1);
}

#[test]
fn session_files_written_by_earlier_releases_keep_working() {
    let env = Env::new();
    std::fs::create_dir_all(env.store.sessions_dir()).unwrap();
    let old = json!({
        "version": 1, "session_id": "old", "clock": { "turn": 2, "tool_calls": 0 }, "settings": {},
        "seen_tool_use_ids": [], "mistakes": [], "patterns": [], "injected": { "rules_hash": "", "turn": -1 },
        "next_id": { "m": 1, "p": 1, "r": 2 }, "written_by_a_future_field": { "keep": true },
        "rules": [{ "id": "r1", "status": "active", "source": "user",
            "text": "When running `pytest`, always run it from backend/ because imports fail at the root.",
            "triggers": { "keywords": ["pytest"], "command_heads": ["pytest"], "tools": [] } }]
    });
    std::fs::write(env.store.session_path("old"), old.to_string()).unwrap();
    let s = env.session("old");
    assert!(s.prompt("run tests").contains("r1. When running `pytest`"));
    assert_eq!(s.state().version, 3);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(env.store.session_path("old")).unwrap()).unwrap();
    assert_eq!(
        saved["written_by_a_future_field"]["keep"], true,
        "unknown fields are preserved"
    );
}

#[test]
fn cli_manages_rules() {
    let env = Env::new();
    env.session("cli").prompt("go");
    let run = |args: &[&str]| env.cli(&[args, &["--session", "cli"]].concat());
    assert!(run(&[
        "add",
        "When the language is not specified, always ask the user because assuming caused rework."
    ])
    .out
    .contains("Added r1"));
    assert_eq!(
        run(&[
            "add",
            "When the language is not specified, always assume Python because it is common."
        ])
        .code,
        1
    );
    assert!(run(&["list"]).out.contains("r1"));
    assert!(run(&["export"]).out.starts_with("## Rules learned by Reflector"));
    assert!(run(&["threshold", "2"]).out.contains("Threshold for this session: 2"));
    assert_eq!(run(&["threshold", "1"]).code, 2);
    assert!(run(&["remove", "r1"]).out.contains("Removed r1"));
    assert!(run(&["bogus"]).out.contains("Unknown command"));
    let json: serde_json::Value = serde_json::from_str(&run(&["status", "--json"]).out).unwrap();
    assert_eq!(json["settings"]["threshold"], 2);
    assert_eq!(json["session_id"], "cli");
}

#[test]
fn data_from_the_old_directory_name_moves_over() {
    let base = TempDir::new();
    std::fs::create_dir_all(base.join("reflector-ai-agent/sessions")).unwrap();
    std::fs::write(base.join("reflector-ai-agent/config.json"), "{\"mode\":\"confirm\"}").unwrap();
    assert_eq!(
        reflector::state::migrate_legacy_dir(base.path()),
        base.join("reflector")
    );
    assert!(base.join("reflector/config.json").exists());
    assert!(!base.join("reflector-ai-agent").exists());
    assert_eq!(
        reflector::state::migrate_legacy_dir(base.path()),
        base.join("reflector")
    );
}

#[test]
fn a_settings_file_with_a_typing_mistake_turns_no_rule_on_and_prunes_nothing() {
    let env = Env::new();
    std::fs::write(env.data.join("config.json"), "{\"mode\":\"off\",}").unwrap();
    let s = env.session("s1");
    s.prompt("go");
    s.three_edit_failures();
    s.stop(&format!("Adding rule [p1]: \"{EDIT_RULE}\""));
    assert!(s.state().rules.is_empty());
    assert_eq!(env.store.load_config().ttl_hours, 0);
    // An empty file is no settings at all.
    std::fs::write(env.data.join("config.json"), "\n").unwrap();
    assert_eq!(env.store.load_config().ttl_hours, 72);
}

#[test]
fn a_later_dismiss_from_the_model_does_not_undo_a_saved_rule() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.three_edit_failures();
    s.stop(&format!("Adding rule [p1]: \"{EDIT_RULE}\""));
    s.prompt("what next?");
    s.stop("Reflector: dismiss p1");
    assert_eq!(s.state().rules[0].status.as_str(), "active");
    // The user can.
    env.cli(&["dismiss", "p1", "--session", "s1"]);
    assert_eq!(s.state().rules[0].status.as_str(), "removed");
}

#[test]
fn looking_for_files_that_are_not_there_is_not_a_mistake() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("look around");
    for file in ["docker-compose.yml", ".env", "package.json"] {
        let command = json!({ "command": format!("cat {file}") });
        let said = s.fail_call("Bash", command, &format!("cat: {file}: No such file or directory"));
        assert!(
            !said.contains("Repeated mistake") && !said.contains("Same mistake"),
            "{said}"
        );
    }
    assert!(s.state().mistakes.is_empty());
}

#[test]
fn the_very_same_empty_lookup_again_and_again_is_one() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("look around");
    let command = json!({ "command": "cat .env" });
    let error = "cat: .env: No such file or directory";
    s.fail_call("Bash", command.clone(), error);
    assert!(s.pre("Bash", command.clone()).1.contains("already failed once"));
    s.fail("Bash", command.clone(), error, "again");
    let said = s.fail_call("Bash", command, error);
    assert!(said.contains("Repeated mistake"), "{said}");
}

#[test]
fn a_folder_without_a_session_says_whose_it_shows() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let elsewhere = TempDir::new();
    let ctx = reflector::cli::Context {
        cwd: elsewhere.str(),
        platform: "unknown".to_owned(),
        session_id: None,
    };
    let run = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        reflector::cli::run(&env.store, &args, &ctx).out
    };
    assert!(run(&["list"]).starts_with("No session for this folder."));
    assert!(run(&["export"]).starts_with("<!-- No session for this folder."));
    assert!(run(&["doctor"]).contains("warn no session found for this folder"));
    assert!(!env.cli(&["list"]).out.contains("No session for this folder"));
}

#[test]
fn a_rule_pack_leaves_learned_rules_alone() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.three_edit_failures();
    s.save_rule("p1", EDIT_RULE);
    std::fs::write(env.data.join("config.json"), "{\"max_rules\":2}").unwrap();
    let said = env.cli(&["pack", "install", "node-ts", "--session", "s1"]).out;
    assert!(said.contains("left out"), "{said}");
    assert_eq!(s.state().rules[0].status.as_str(), "active");
}

#[test]
fn an_agent_agreeing_with_a_bug_report_is_no_correction() {
    use reflector::detect::detect_acknowledgement;
    for (reply, prompt) in [
        (
            "Good catch. The query is missing a filter.",
            "search still returns deleted items, can you track it down?",
        ),
        (
            "You're right, it lexically sorts.",
            "sorting by price on the products page puts one hundred before twenty",
        ),
    ] {
        assert!(detect_acknowledgement(reply, prompt).is_none(), "{prompt}");
    }
    assert!(detect_acknowledgement("You're right, using tabs.", "use tabs here").is_some());
    assert!(detect_acknowledgement("My mistake, fixing it.", "why did the deploy script change like that?").is_some());
}

#[test]
fn a_local_service_that_is_down_teaches_something_and_polling_does_not() {
    let asked = |command: &str, error: &str| {
        let env = Env::new();
        let s = env.session("s1");
        s.prompt("go");
        (0..3).any(|_| {
            s.fail_call("Bash", json!({ "command": command }), error)
                .contains("Repeated mistake")
        })
    };
    let refused = "Error: connect ECONNREFUSED 127.0.0.1:5432";
    assert!(asked("npm test", refused));
    assert!(!asked(
        "curl -sSf http://localhost:3000/health",
        "curl: (7) Failed to connect to localhost port 3000: Connection refused"
    ));
    assert!(!asked(
        "git push origin main",
        "fatal: unable to access 'https://127.0.0.1:9/x/': Failed to connect to 127.0.0.1 port 9"
    ));
    assert!(!asked("npm test", "Error: getaddrinfo ENOTFOUND api.example.test"));
}
