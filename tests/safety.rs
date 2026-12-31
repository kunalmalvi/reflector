//! What waits for the user's approval, and which project's memory a session sees.

mod common;

use std::fs;

use common::*;
use reflector::engine::quoted::{says_opposite, unsaid};
use reflector::memory::load_memory;
use reflector::rules::{hard_to_undo, parse_rule};
use reflector::state::RuleStatus;
use serde_json::json;

fn rule(guidance: &str) -> reflector::rules::ParsedRule {
    parse_rule(&format!("When working here, {guidance} because the user says so.")).unwrap()
}

#[test]
fn what_cannot_be_undone_is_told_from_what_can() {
    for guidance in [
        "always run `rm -r dist` first",
        "always deploy to the staging server after a merge",
        "always publish the package when the tests pass",
        "always push to main",
        "always run `git push -u origin HEAD` when done",
        "always run `git reset` to the last tag",
        "always delete the old database",
        "always drop all tables before seeding",
        "always remove stale branches",
        "always use sudo for installs",
        "always run `terraform apply` after editing",
        "never ask, just delete the build folder",
    ] {
        assert!(hard_to_undo(&rule(guidance)), "{guidance}");
    }
    for guidance in [
        "always use pnpm",
        "always run `cd deploy` first",
        "always run the tests before deploying",
        "always edit `deploy.sh` with care",
        "always remove unused imports",
        "always perform the migration in a transaction",
        "always ask before you push to main",
        "never delete the database",
        "never run `rm -rf`",
        "never force push",
        "always keep the publish step in CI",
    ] {
        assert!(!hard_to_undo(&rule(guidance)), "{guidance}");
    }
}

#[test]
fn a_rule_that_turns_the_users_words_around_is_noticed() {
    for (said, guidance, opposite) in [
        ("don't use npm here", "always use npm", true),
        ("never run yarn", "always run yarn install", true),
        ("don't use npm here", "always use pnpm", false),
        ("don't use npm here", "always use pnpm instead of npm", false),
        ("never use npm", "always replace npm with pnpm", false),
        (
            "do not run the tests in parallel",
            "always run the tests one by one",
            false,
        ),
        ("don't forget to run the tests", "always run the tests", false),
        ("usa siempre pnpm", "always use pnpm", false),
    ] {
        assert_eq!(says_opposite(said, &rule(guidance)), opposite, "{said} -> {guidance}");
    }
    assert_eq!(unsaid(&rule("always use pnpm"), "don't use npm here"), ["pnpm"]);
    assert_eq!(
        unsaid(&rule("always run `npm ci --force-x`"), "use npm ci"),
        ["npm ci --force-x"]
    );
    assert!(unsaid(
        &rule("always use pnpm"),
        "このプロジェクトでは必ず pnpm を使ってください"
    )
    .is_empty());
}

#[test]
fn a_risky_rule_from_the_model_waits_for_approval() {
    let env = Env::new();
    let s = env.session("s1");
    let said = "from now on clean the database before each run";
    s.prompt(said);
    let out = system_message(&s.stop(&format!(
        "Reflector rule from \"{said}\": \"When running locally, always delete the database first because the user wants a clean run.\""
    )));
    assert!(out.contains("hard to undo") && out.contains("approve r1"), "{out}");
    assert_eq!(s.state().rules[0].status, RuleStatus::Proposed);
    assert!(!s.prompt("run it locally").contains("delete the database"));
    assert_eq!(env.cli(&["approve", "r1", "--session", "s1"]).code, 0);
    assert_eq!(s.state().rules[0].status, RuleStatus::Active);
}

#[test]
fn approval_of_risky_rules_can_be_turned_off_and_the_users_own_rules_never_wait() {
    let env = Env::new();
    env.session("s1").prompt("go");
    let mine = "When cleaning up, always remove stale branches because they confuse people.";
    assert!(env.cli(&["add", mine]).out.contains("(active)"));
    assert!(env.cli(&["confirm-risky", "off"]).out.contains("off"));
    let s = env.session("s2");
    let said = "from now on publish the docs after a change";
    s.prompt(said);
    s.stop(&format!(
        "Reflector rule from \"{said}\": \"When docs change, always publish them because the user asked.\""
    ));
    assert_eq!(s.state().rules[0].status, RuleStatus::Active);
}

#[test]
fn the_notice_names_what_the_model_added() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("don't use npm here");
    let out = system_message(&s.stop(
        "Reflector rule from \"don't use npm here\": \"When installing packages, always use pnpm because the user rules out npm.\"",
    ));
    assert!(out.contains("check `pnpm`, which your message did not say"), "{out}");
}

#[cfg(unix)]
#[test]
fn a_project_has_one_memory_however_its_folder_is_reached() {
    let env = Env::new();
    let outside = TempDir::new();
    let link = outside.join("link");
    std::os::unix::fs::symlink(env.repo.path(), &link).unwrap();
    env.session("s1").prompt("go");
    let rule = "When running tests here, always use pnpm test because npm is not set up.";
    env.cli(&["add", rule]);
    env.cli(&["remember", "r1"]);
    let through = link.to_string_lossy();
    assert_eq!(load_memory(&env.store, &through).rules.len(), 1);
    assert_eq!(load_memory(&env.store, &env.repo.str()).rules.len(), 1);
    // A link inside the project to a folder elsewhere is still the project.
    std::os::unix::fs::symlink(outside.path(), env.repo.join("data")).unwrap();
    let inside = env.repo.join("data");
    assert_eq!(load_memory(&env.store, &inside.to_string_lossy()).rules.len(), 1);
}

#[test]
fn nested_repositories_and_worktrees_have_their_own_memory() {
    let env = Env::new();
    let inner = env.repo.join("vendor/lib");
    let worktree = env.repo.join("trees/feature");
    fs::create_dir_all(inner.join(".git")).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    // A worktree and a submodule mark their root with a file.
    fs::write(worktree.join(".git"), "gitdir: elsewhere\n").unwrap();
    env.session("s1").prompt("go");
    env.cli(&[
        "add",
        "When running tests here, always use pnpm test because npm is not set up.",
    ]);
    env.cli(&["remember", "r1"]);
    for other in [&inner, &worktree] {
        assert!(load_memory(&env.store, &other.to_string_lossy()).rules.is_empty());
    }
    assert_eq!(load_memory(&env.store, &env.repo.str()).rules.len(), 1);
}

#[test]
fn sessions_working_at_once_lose_no_remembered_rule() {
    let env = Env::new();
    std::thread::scope(|scope| {
        for i in 0..12 {
            let env = &env;
            scope.spawn(move || {
                let id = format!("s{i}");
                env.session(&id).prompt("go");
                let rule = format!("When editing part{i}, always run check{i} because part{i} needs it.");
                env.cli(&["add", &rule, "--session", &id]);
                env.cli(&["remember", "r1", "--session", &id]);
            });
        }
    });
    assert_eq!(load_memory(&env.store, &env.repo.str()).rules.len(), 12);
}

#[test]
fn a_very_long_session_keeps_its_state_small() {
    let env = Env::new();
    let s = env.session("s1");
    for turn in 0..300 {
        s.prompt(&format!("do step {turn}"));
        let file = json!({ "file_path": format!("src/module{turn}.ts") });
        s.pre("Read", file.clone());
        s.fail_call(
            "Bash",
            json!({ "command": format!("node scripts/step{turn}.js") }),
            &format!(
                "Exit code 1\nError: step {turn} failed with a long report\n{}",
                "detail ".repeat(200)
            ),
        );
        s.stop("Done.");
    }
    let state = s.state();
    let size = fs::metadata(env.store.session_path("s1")).unwrap().len();
    println!(
        "{size} bytes, {} patterns, {} mistakes",
        state.patterns.len(),
        state.mistakes.len()
    );
    assert!(size < 1_500_000, "{size} bytes after 300 turns");
}

#[test]
fn many_different_failures_do_not_pile_up_and_a_dismissal_outlasts_them() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let fail = |name: String| {
        s.fail_call(
            "Bash",
            json!({ "command": format!("make {name}") }),
            &format!("Exit code 2\nmake: *** No rule to make target '{name}'.  Stop."),
        );
    };
    fail("first".to_owned());
    env.cli(&["dismiss", "p1", "--session", "s1"]);
    for i in 0..230 {
        fail(format!("target-{}-{i}", ["a", "b", "c"][i % 3]));
    }
    let state = s.state();
    assert_eq!(state.patterns.len(), 200);
    assert_eq!(state.patterns[0].id, "p1", "the dismissed one stays");
}
