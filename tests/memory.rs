//! Opt-in project memory.

mod common;

use common::*;
use reflector::memory::{load_memory, project_root};
use serde_json::json;

fn with_memory() -> Env {
    let env = Env::new();
    assert!(env.cli(&["memory", "on"]).out.contains("Project memory is on"));
    env
}

/// The edit rule is learned and then proves itself: no recurrence, used afterwards.
fn prove_edit_rule(env: &Env, id: &str) -> String {
    let s = env.session(id);
    s.start("startup");
    s.prompt("refactor");
    s.learn_edit_rule();
    for i in 0..5 {
        s.pre("Edit", json!({ "file_path": format!("src/b{i}.ts") }));
    }
    system_message(&s.stop("All edits applied."))
}

fn remembered(env: &Env) -> Vec<reflector::memory::MemoryRule> {
    load_memory(&env.store, &env.repo.str()).rules
}

#[test]
fn memory_is_off_by_default() {
    let env = Env::new();
    prove_edit_rule(&env, "a");
    assert!(remembered(&env).is_empty());
    assert_eq!(env.session("b").start("startup"), None);
}

#[test]
fn a_proven_rule_loads_into_the_next_session() {
    let env = with_memory();
    assert!(prove_edit_rule(&env, "a").contains("remembered r1 for this project as k1"));
    assert_eq!(remembered(&env)[0].text, EDIT_RULE);

    let b = env.session("b");
    let out = b.start("startup");
    assert!(system_message(&out).contains("loaded 1 rule remembered for this project"));
    assert!(context(&out).contains("Rules remembered for this project from earlier sessions"));
    assert!(b
        .pre("Edit", json!({ "file_path": "x.ts" }))
        .1
        .contains("Rule r1 applies"));
    assert_eq!(b.state().rules[0].source, "memory");
    b.start("compact");
    assert_eq!(b.state().rules.len(), 1, "loading is idempotent");
    let sub = context(&b.hook("subagent-start", json!({ "agent_id": "s" })));
    assert!(sub.contains("r1. When editing a file with the Edit tool"));

    let elsewhere = TempDir::new();
    assert_eq!(
        env.session("c").in_dir(elsewhere.path()).start("startup"),
        None,
        "other projects"
    );
}

#[test]
fn project_root_is_the_nearest_git_directory() {
    let base = TempDir::new();
    std::fs::create_dir_all(base.join("repo/.git")).unwrap();
    std::fs::create_dir_all(base.join("repo/packages/api")).unwrap();
    assert_eq!(
        project_root(&base.join("repo/packages/api").to_string_lossy()),
        base.join("repo")
    );
}

#[test]
fn remember_keeps_an_unproven_rule_on_request() {
    let env = with_memory();
    let s = env.session("a");
    s.prompt("go");
    s.three_edit_failures();
    s.save_rule("p1", EDIT_RULE);
    assert!(remembered(&env).is_empty(), "not proven yet");
    assert!(env
        .cli(&["remember", "r1", "--session", "a"])
        .out
        .contains("Kept r1 for this project as k1"));
    assert!(env
        .cli(&["remember", "r1", "--session", "a"])
        .out
        .contains("already kept"));
    assert_eq!(remembered(&env).len(), 1);
}

#[test]
fn a_remembered_rule_that_keeps_failing_is_dropped() {
    let env = with_memory();
    prove_edit_rule(&env, "a");
    for id in ["b", "c"] {
        let s = env.session(id);
        s.start("startup");
        s.prompt("go");
        s.fail_call("Edit", json!({ "file_path": format!("{id}1.ts") }), EDIT_ERROR);
        s.fail_call("Edit", json!({ "file_path": format!("{id}2.ts") }), EDIT_ERROR);
        s.stop_again("Done.");
        s.prompt("next");
        s.stop_again("Still no revision.");
    }
    assert!(remembered(&env).is_empty());
    assert_eq!(env.session("d").start("startup"), None);
}

#[test]
fn revising_a_remembered_rule_updates_the_project_copy() {
    let env = with_memory();
    prove_edit_rule(&env, "a");
    let s = env.session("b");
    s.start("startup");
    s.prompt("go");
    s.fail_call("Edit", json!({ "file_path": "x1.ts" }), EDIT_ERROR);
    s.fail_call("Edit", json!({ "file_path": "x2.ts" }), EDIT_ERROR);
    let revised = "When editing a file with the Edit tool, always Read the exact lines again right before each edit because earlier reads went stale after my own edits.";
    let out = system_message(&s.stop(&format!("Revising rule [r1]: \"{revised}\"")));
    assert!(
        out.contains("r1 revised") && out.contains("updated remembered rule k1"),
        "{out}"
    );
    let k = &remembered(&env)[0];
    assert_eq!((k.text.as_str(), k.strikes), (revised, 0));
}

#[test]
fn forget_list_and_session_only_remove() {
    let env = with_memory();
    prove_edit_rule(&env, "a");
    let listing = env.cli(&["memory"]).out;
    assert!(
        listing.contains("Project memory: on") && listing.contains("k1  When editing a file"),
        "{listing}"
    );
    env.session("b").start("startup");
    let removed = env.cli(&["remove", "r1", "--session", "b"]).out;
    assert!(
        removed.contains("session only") && removed.contains("forget k1"),
        "{removed}"
    );
    assert_eq!(remembered(&env).len(), 1);
    assert!(env.cli(&["forget", "k1"]).out.contains("Forgot 1"));
    assert!(remembered(&env).is_empty());
    assert_eq!(env.cli(&["forget", "k9"]).code, 1);
}

#[test]
fn unused_rules_expire_and_duplicates_are_stored_once() {
    let env = with_memory();
    prove_edit_rule(&env, "a");
    prove_edit_rule(&env, "a2");
    assert_eq!(remembered(&env).len(), 1);
    let file = std::fs::read_dir(env.data.join("projects"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .unwrap();
    let mut data: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let forty_days_ago = reflector::text::now_ms() - 40 * 86_400_000;
    data["rules"][0]["last_applied_at"] = json!(reflector::text::iso_from_ms(forty_days_ago));
    std::fs::write(&file, data.to_string()).unwrap();
    assert_eq!(env.session("z").start("startup"), None);
    assert!(remembered(&env).is_empty());
}
