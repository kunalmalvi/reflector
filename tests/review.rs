//! Regressions found by reviewing behaviour against the README.

mod common;

use common::*;
use reflector::memory::load_memory;
use serde_json::json;

const PUSH: &str = "When running git push, always run git pull --rebase first because the push gets rejected.";

fn rule_count(s: &Session) -> usize {
    s.state().rules.iter().filter(|r| r.status.as_str() == "active").count()
}

fn status_of(s: &Session, pattern: usize) -> &'static str {
    s.state().patterns[pattern].status.as_str()
}

#[test]
fn a_rule_about_one_subcommand_ignores_failures_of_another() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    env.cli(&["add", PUSH, "--session", "s1"]);
    for name in ["nope", "nope2"] {
        let out = s.fail_call(
            "Bash",
            json!({ "command": format!("git checkout {name}") }),
            "error: pathspec did not match",
        );
        assert!(!out.contains("rule r1"), "{out}");
    }
    assert_eq!(s.state().rules[0].recurrences, 0);
}

#[test]
fn commands_that_change_a_session_never_reach_another_project() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    env.cli(&["add", PUSH, "--session", "s1"]);
    let elsewhere = TempDir::new();
    let run = |args: &[&str]| env.cli(&[args, &["--cwd", &elsewhere.str()]].concat());
    for args in [
        &["clear"][..],
        &["remove", "all"],
        &["dismiss", "p1"],
        &["threshold", "2"],
    ] {
        let out = run(args);
        assert_eq!(out.code, 1, "{args:?}: {}", out.out);
    }
    assert_eq!(rule_count(&s), 1);
    assert!(
        run(&["status"]).out.contains("session s1"),
        "reading still finds the latest session"
    );
    assert_eq!(
        env.cli(&["remove", "all"]).out,
        "Removed r1.",
        "the project's own directory works"
    );
}

#[test]
fn global_settings_need_no_session() {
    let env = Env::new();
    assert!(env.cli(&["threshold", "5", "--global"]).out.contains("global default"));
    assert!(env.cli(&["mode", "off", "--global"]).out.contains("global default"));
    let cfg = env.store.load_config();
    assert_eq!((cfg.threshold, cfg.mode.as_str()), (5, "off"));
}

#[test]
fn a_typed_rule_is_saved_as_typed() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let rules = [
        "When listing branches, always pass --all because remote branches get missed.",
        "When running git commit, always pass -s because the DCO check needs a sign-off.",
        "When editing the user's config, always back it up because it can't be rebuilt.",
        "When editing files in `src\\api\\`, always update the OpenAPI spec because clients are generated.",
    ];
    for (i, rule) in rules.iter().enumerate() {
        let typed = if i % 2 == 0 {
            format!("/reflector add {rule}")
        } else {
            format!("/reflector add \"{rule}\"")
        };
        let out = s.prompt(&typed);
        assert!(out.contains(rule), "{out}");
    }
    let revised = "When listing branches, always pass -a because remote branches get missed.";
    assert!(s.prompt(&format!("/reflector revise r1 '{revised}'")).contains(revised));
}

#[test]
fn confirm_mode_holds_rules_and_revisions_until_approved() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    env.cli(&["mode", "confirm", "--session", "s1"]);
    s.three_edit_failures();
    s.stop(&format!("Proposing rule [p1]: \"{EDIT_RULE}\""));
    let edit = || s.fail_call("Edit", json!({ "file_path": "b.ts" }), EDIT_ERROR);
    assert!(!edit().contains("rule r1"), "a proposal is not in force");
    edit();
    assert_eq!(s.state().rules[0].recurrences, 0);

    env.cli(&["approve", "r1", "--session", "s1"]);
    let rewrite =
        "When editing with the Edit tool, always re-read the exact lines before each edit because they change.";
    let out = system_message(&s.stop(&format!("Revising rule [r1]: \"{rewrite}\"")));
    assert!(out.contains("revision proposed"), "{out}");
    assert_eq!(s.state().rules[0].text, EDIT_RULE, "unchanged until approved");
    assert!(env
        .cli(&["status", "--session", "s1"])
        .out
        .contains("proposed revision"));
    assert!(env
        .cli(&["approve", "r1", "--session", "s1"])
        .out
        .contains("Revised r1"));
    assert_eq!(s.state().rules[0].text, rewrite);
    s.stop(&format!("Revising rule [r1]: \"{EDIT_RULE}\""));
    assert!(env.cli(&["reject", "r1", "--session", "s1"]).out.contains("unchanged"));
    assert_eq!(s.state().rules[0].text, rewrite);
}

#[test]
fn a_disabled_session_neither_asks_for_nor_saves_rules() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.three_edit_failures();
    s.prompt("/reflector disable");
    let out = s.fail_call("Edit", json!({ "file_path": "b.ts" }), EDIT_ERROR);
    assert!(!out.contains("Repeated mistake"), "{out}");
    assert!(!context(&s.start("compact")).contains("Repeated mistake"));
    assert!(!s.prompt("continue").contains("Repeated mistake"));
    s.save_rule("p1", EDIT_RULE);
    assert!(s.state().rules.is_empty());
}

#[test]
fn path_rules_match_windows_paths() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    env.cli(&[
        "add",
        "When changing `backend/api/`, always update the OpenAPI spec because clients are generated.",
        "--session",
        "s1",
    ]);
    assert!(s
        .pre("Edit", json!({ "file_path": "C:\\repo\\backend\\api\\users.ts" }))
        .1
        .contains("Rule r1 applies"));
}

#[test]
fn a_rule_from_a_reply_ends_at_its_closing_quote() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.three_edit_failures();
    s.stop(&format!("Adding rule [p1]: \"{EDIT_RULE}\" I will read a.ts now."));
    assert_eq!(
        s.state().rules[0].text,
        EDIT_RULE,
        "inner quotes stay, trailing prose goes"
    );
    for rule in [
        "When publishing, always run `make dist` because CI reads `dist`",
        "When adding a package, always add __init__ because imports need __init__",
    ] {
        let out = env.cli(&["add", rule, "--session", "s1"]).out;
        assert!(out.ends_with(&format!("{rule}.")), "{out}");
    }
}

#[test]
fn a_glob_in_a_rule_survives_the_reply() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.three_edit_failures();
    let rule =
        "When editing `src/**/*.ts` with the Edit tool, always Read the file first because old_string was stale.";
    s.stop(&format!(
        "**I noticed I made this mistake 3 times. Adding rule [p1]:** \"{rule}\""
    ));
    assert_eq!(s.state().rules[0].text, rule);
}

#[test]
fn removing_a_rule_keeps_the_dismissal() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.learn_edit_rule();
    env.cli(&["dismiss", "p1", "--session", "s1"]);
    env.cli(&["remove", "r1", "--session", "s1"]);
    assert!(s.three_edit_failures().iter().all(|t| !t.contains("Repeated mistake")));
    assert_eq!(status_of(&s, 0), "dismissed");
}

#[test]
fn each_revision_request_is_enforced() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.learn_edit_rule();
    for file in ["b.ts", "c.ts"] {
        s.fail_call("Edit", json!({ "file_path": file }), EDIT_ERROR);
    }
    assert_eq!(s.stop("Done.").unwrap()["decision"], "block");
    s.prompt("next");
    assert_eq!(
        s.stop("Done.").unwrap()["decision"],
        "block",
        "the repeated request blocks once too"
    );
}

#[test]
fn memory_keeps_only_applied_user_rules_and_can_remember_again() {
    let env = Env::new();
    env.cli(&["memory", "on"]);
    let s = env.session("s1");
    s.start("startup");
    s.prompt("go");
    env.cli(&["add", PUSH, "--session", "s1"]);
    for _ in 0..6 {
        s.pre("Bash", json!({ "command": "ls" }));
    }
    s.stop("Done.");
    let remembered = || load_memory(&env.store, &env.repo.str()).rules.len();
    assert_eq!(remembered(), 0, "never applied");
    env.cli(&["remember", "r1", "--session", "s1"]);
    env.cli(&["forget", "all"]);
    assert!(env.cli(&["remember", "r1", "--session", "s1"]).out.contains("Kept r1"));
    assert_eq!(remembered(), 1);
}

#[test]
fn a_call_codex_reports_as_working_is_no_longer_flagged() {
    let env = Env::new();
    let s = env.codex("c1");
    s.prompt("go");
    let call = json!({ "command": "rg --foo x" });
    s.fail_call(
        "Bash",
        call.clone(),
        "rg: unrecognized flag --foo\nexit status 2\nfatal: bad",
    );
    let (id, warned) = s.pre("Bash", call.clone());
    assert!(warned.contains("already failed"), "{warned}");
    s.succeed("Bash", call.clone(), "ok", &id);
    assert_eq!(s.pre("Bash", call).1, "");
}

#[test]
fn powershell_reads_and_writes_count() {
    let env = Env::new();
    let s = env.codex("c1");
    s.prompt("go");
    let patch = |old: &str| json!({ "command": format!("*** Begin Patch\n*** Update File: src/app.ts\n@@\n-{old}\n+b\n*** End Patch") });
    s.fail_call(
        "apply_patch",
        patch("a"),
        "apply_patch verification failed: failed to find expected lines",
    );
    s.pre("Bash", json!({ "command": "Get-Content src\\app.ts" }));
    assert!(!s.pre("apply_patch", patch("c")).1.contains("Stale-edit guard"));
    let call = json!({ "command": "pytest -q" });
    s.fail_call(
        "Bash",
        call.clone(),
        "FAILED tests/test_a.py::test_x - AssertionError\n1 failed",
    );
    s.pre("Bash", json!({ "command": "Set-Content app.py 'x = 2'" }));
    assert_eq!(s.pre("Bash", call).1, "", "a PowerShell write counts as a change");
}
