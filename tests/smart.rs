//! Learning as soon as the evidence allows.

mod common;

use common::*;
use serde_json::{json, Value};

const PYTEST: &str = "Exit code 2\nModuleNotFoundError: No module named 'app'";

fn run(command: &str) -> Value {
    json!({ "command": command })
}

fn rules(s: &Session) -> Vec<String> {
    s.state().rules.iter().map(|r| r.text.clone()).collect()
}

/// A failure, then the command that worked, then the end of the turn.
fn failed_then_worked(s: &Session, failed: &str, error: &str, worked: &str) -> String {
    s.fail_call("Bash", run(failed), error);
    s.pre("Bash", run(worked));
    system_message(&s.stop("Done."))
}

#[test]
fn a_moved_command_is_learned_after_one_failure() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("run the tests");
    let said = failed_then_worked(&s, "pytest -q", PYTEST, "cd backend && pytest -q");
    assert!(said.contains("learned r1"), "{said}");
    assert!(rules(&s)[0].starts_with("When running `pytest`, always run it from the `backend` directory because"));
    s.prompt("again");
    assert!(s.pre("Bash", run("pytest -q")).1.contains("Rule r1 applies"));
}

#[test]
fn a_missing_program_replaced_by_another_is_learned() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let said = failed_then_worked(
        &s,
        "python app.py",
        "Exit code 127\npython: command not found",
        "python3 app.py",
    );
    assert!(said.contains("learned r1"), "{said}");
    assert!(
        rules(&s)[0].starts_with("When running `python`, always use `python3` instead"),
        "{:?}",
        rules(&s)
    );
}

#[test]
fn a_changed_file_or_another_command_proves_nothing() {
    for (between, worked) in [
        (Some("Edit"), "cd backend && pytest -q"),
        (None, "pytest -q -k one_test"),
        (None, "pytest -q tests/test_other.py"),
    ] {
        let env = Env::new();
        let s = env.session("s1");
        s.prompt("go");
        s.fail_call("Bash", run("pytest -q"), PYTEST);
        if let Some(tool) = between {
            let (id, _) = s.pre(tool, json!({ "file_path": "app.py" }));
            s.succeed(tool, json!({ "file_path": "app.py" }), "ok", &id);
        }
        s.pre("Bash", run(worked));
        s.stop("Done.");
        assert!(rules(&s).is_empty(), "{between:?} {worked}: {:?}", rules(&s));
    }
}

#[test]
fn looking_around_is_never_learned() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    failed_then_worked(
        &s,
        "ls src",
        "ls: cannot access 'src': No such file or directory",
        "cd app && ls src",
    );
    assert!(rules(&s).is_empty(), "{:?}", rules(&s));
}

#[test]
fn confirm_mode_only_proposes_what_a_fix_shows() {
    let env = Env::new();
    env.store.save_config(vec![("mode", json!("confirm"))]).unwrap();
    let s = env.session("s1");
    s.prompt("go");
    let said = failed_then_worked(&s, "pytest -q", PYTEST, "cd backend && pytest -q");
    assert!(said.contains("/reflector approve r1"), "{said}");
    assert_eq!(s.state().rules[0].status.as_str(), "proposed");
}

#[test]
fn a_command_that_cannot_work_as_run_is_asked_about_on_the_second_try() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    assert_eq!(s.fail_call("Bash", run("pytest -q"), PYTEST), "");
    let second = s.fail_call("Bash", run("pytest -q"), PYTEST);
    assert!(second.contains("Repeated mistake: pattern p1"), "{second}");
}

#[test]
fn an_instruction_from_the_user_is_asked_about_at_once() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("set up the project");
    let out = s.prompt("No, that is wrong. Never use npm here, use pnpm.");
    assert!(
        out.contains("Remember this: pattern p1") && out.contains("Adding rule [p1]"),
        "{out}"
    );
}

#[test]
fn standing_instructions_are_recognised_and_feature_requests_are_not() {
    use reflector::detect::detect_correction;
    for text in [
        "from now on use tabs",
        "please never commit directly to main",
        "we always use pnpm here, not npm",
        "remember to run the migrations first",
    ] {
        assert!(detect_correction(text).is_some_and(|d| d.instruction), "{text}");
    }
    for text in [
        "can you make the button always visible",
        "add a setting so users never lose drafts",
        "the header should never overlap the menu",
        "what happens if we never call close?",
        "we should log every failed payment from now on, new rule",
    ] {
        assert!(!detect_correction(text).is_some_and(|d| d.instruction), "{text}");
    }
}

#[test]
fn saying_it_was_said_before_counts_the_first_time() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("add a button");
    let out = s.prompt("I already told you, the button goes on the left.");
    assert_eq!(s.state().patterns[0].count, 2, "{out}");
}

#[test]
fn smart_off_keeps_the_plain_count() {
    let env = Env::new();
    env.store.save_config(vec![("smart", json!(false))]).unwrap();
    let s = env.session("s1");
    s.prompt("go");
    for _ in 0..2 {
        assert!(!s
            .fail_call("Bash", run("pytest -q"), PYTEST)
            .contains("Repeated mistake"));
    }
    assert!(s
        .fail_call("Bash", run("pytest -q"), PYTEST)
        .contains("Repeated mistake"));
    let out = s.prompt("No, that is wrong. Never use npm here, use pnpm.");
    assert!(!out.contains("Remember this"), "{out}");
    assert_eq!(env.cli(&["smart", "on"]).out, "Smart learning on (global).");
}
