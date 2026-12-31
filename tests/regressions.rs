//! One test for each defect found by review after 1.5.1, so that none of them comes back.

mod common;

use std::fs;

use common::*;
use reflector::detect::command_head;
use reflector::engine::guard::last_fix;
use reflector::memory::load_memory;
use reflector::state::{PatternStatus, RuleStatus};
use reflector::sync::{find_block, Block};
use serde_json::{json, Value};

const PNPM: &str = "When running tests here, always use pnpm test because npm is not set up.";
const COMMENTS: &str = "When editing config files here, always keep the comments because users rely on them.";
const CART: &str = "Exit code 1\nFAILED tests/test_cart.py::test_total - AssertionError: assert 0 == 10\n1 failed";

fn run(command: &str) -> Value {
    json!({ "command": command })
}

fn set(env: &Env, key: &str, value: Value) {
    env.store.save_config(vec![(key, value)]).unwrap();
}

/// A call that runs and is reported as successful.
fn works(s: &Session, tool: &str, input: Value) {
    let (id, _) = s.pre(tool, input.clone());
    s.succeed(tool, input, "ok", &id);
}

fn status_of(s: &Session, rule: &str) -> RuleStatus {
    s.state().rules.iter().find(|r| r.id == rule).unwrap().status
}

fn ran(env: &Env, args: &[&str]) -> String {
    let out = env.cli(args);
    assert_eq!(out.code, 0, "{args:?}: {}", out.out);
    out.out
}

// ---------------------------------------------------------------- storage

#[test]
fn a_config_with_a_byte_order_mark_keeps_its_settings() {
    let env = Env::new();
    fs::write(
        env.store.config_path(),
        "\u{feff}{\"mode\":\"confirm\",\"ttl_hours\":720}",
    )
    .unwrap();
    ran(&env, &["smart", "off"]);
    let cfg = env.store.load_config();
    assert_eq!((cfg.mode.as_str(), cfg.ttl_hours, cfg.smart), ("confirm", 720, false));
    assert_eq!(env.cli(&["doctor"]).code, 0);
}

#[test]
fn a_config_that_cannot_be_read_as_json_is_not_written_over() {
    let env = Env::new();
    let typo = "{\"mode\":\"off\",}";
    fs::write(env.store.config_path(), typo).unwrap();
    for args in [&["smart", "off"][..], &["mode", "auto", "--global"]] {
        let out = env.cli(args);
        assert!(out.code == 1 && out.out.contains("nothing was changed"), "{}", out.out);
    }
    assert_eq!(fs::read_to_string(env.store.config_path()).unwrap(), typo);
}

#[test]
fn a_token_in_a_path_argument_is_not_stored() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    let token = format!("ghp_{}", "A1b2".repeat(9));
    let input = json!({ "path": format!("/v1/repos?access_token={token}") });
    s.fail_call("mcp__api__request", input.clone(), "404 Not Found");
    s.fail_call("mcp__api__request", input, "404 Not Found");
    let stored = fs::read_to_string(env.store.session_path("s1")).unwrap();
    assert!(!stored.contains(&token), "{stored}");
}

// ---------------------------------------------------------------- command line

#[test]
fn asking_for_help_or_a_preview_deletes_nothing() {
    let env = Env::new();
    env.session("s1").prompt("go");
    ran(&env, &["add", PNPM]);
    ran(&env, &["remember", "r1"]);
    for args in [
        &["clear", "--help"][..],
        &["clear", "-h"],
        &["clear", "--dry-run"],
        &["clear", "--force"],
        &["forget", "all", "--dry-run"],
        &["remove", "all", "--dry-run"],
        &["rm", "r1", "-n"],
    ] {
        let out = env.cli(args);
        assert!(
            out.out.contains("Usage:") || out.out.contains("Nothing was changed"),
            "{args:?}: {}",
            out.out
        );
    }
    assert!(ran(&env, &["list"]).contains("r1"));
    assert_eq!(load_memory(&env.store, &env.repo.str()).rules.len(), 1);
    // A dash in the words of a rule is part of the rule.
    let rule = "When listing files, always pass -a because dotfiles matter.";
    let words: Vec<&str> = ["add"].into_iter().chain(rule.split(' ')).collect();
    assert!(ran(&env, &words).contains("pass -a"));
}

#[test]
fn a_nested_repository_does_not_reach_the_session_above_it() {
    let env = Env::new();
    env.session("s1").prompt("go");
    ran(&env, &["add", PNPM]);
    let inner = env.repo.join("vendor/other");
    fs::create_dir_all(inner.join(".git")).unwrap();
    let out = env.cli(&["clear", "--cwd", &inner.to_string_lossy()]);
    assert_eq!(out.code, 1, "{}", out.out);
    assert!(ran(&env, &["list"]).contains("r1"));
}

#[test]
fn a_mistyped_session_is_not_reported_as_success() {
    let env = Env::new();
    env.session("s1").prompt("go");
    for args in [&["clear"][..], &["add", PNPM], &["list"]] {
        let out = env.cli(&[args, &["--session", "typo"]].concat());
        assert!(out.code == 1 && out.out.contains("No session"), "{args:?}: {}", out.out);
    }
    assert!(!env.store.session_exists("typo"));
    // A cleared session is still a session.
    ran(&env, &["clear", "--session", "s1"]);
    ran(&env, &["add", PNPM, "--session", "s1"]);
}

#[test]
fn a_slash_command_works_as_the_first_message_of_a_session() {
    let env = Env::new();
    let s = env.session("fresh");
    let said = s.prompt(&format!("/reflector add \"{PNPM}\""));
    assert!(said.contains("Added r1"), "{said}");
    assert!(s.prompt("/reflector list").contains("r1"));
}

#[test]
fn backticks_in_prose_do_not_make_sync_md_repeat_its_block() {
    let env = Env::new();
    let file = env.repo.join("CLAUDE.md");
    fs::write(&file, "# P\n\n```npm test``` runs the tests.\n").unwrap();
    env.session("s1").prompt("go");
    ran(&env, &["add", PNPM]);
    ran(&env, &["sync-md"]);
    ran(&env, &["add", COMMENTS]);
    ran(&env, &["sync-md"]);
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(text.matches("reflector:start").count(), 1, "{text}");
    assert_eq!(text.matches("- When ").count(), 2, "{text}");

    // A block at the end of a file with an open fence would be code, and be written again each time.
    let open = "# P\n\n```sh\nnpm test\n";
    fs::write(&file, open).unwrap();
    let out = env.cli(&["sync-md"]);
    assert!(out.code == 1 && out.out.contains("never closed"), "{}", out.out);
    assert_eq!(fs::read_to_string(&file).unwrap(), open);
    let lines: Vec<&str> = "    ```\n<!-- reflector:start -->\n<!-- reflector:end -->"
        .lines()
        .collect();
    assert!(
        matches!(find_block(&lines), Block::Found(1, 2)),
        "four spaces in is not a fence"
    );
}

#[test]
fn rewording_a_kept_rule_from_a_terminal_reaches_project_memory() {
    let env = Env::new();
    env.session("s1").prompt("go");
    ran(&env, &["add", PNPM]);
    ran(&env, &["remember", "r1"]);
    let new = "When running tests here, always use yarn test because pnpm was removed.";
    assert!(ran(&env, &["revise", "r1", new]).contains("Updated in project memory"));
    assert_eq!(load_memory(&env.store, &env.repo.str()).rules[0].text, new);
}

#[test]
fn sync_md_writes_to_agents_md_when_that_is_the_file_there_is() {
    let env = Env::new();
    fs::write(env.repo.join("AGENTS.md"), "# Agents\n").unwrap();
    env.session("s1").prompt("go");
    ran(&env, &["add", PNPM]);
    assert!(ran(&env, &["sync-md"]).contains("AGENTS.md"));
    assert!(!env.repo.join("CLAUDE.md").exists());
}

#[test]
fn a_removed_rule_leaves_the_project_file_and_stays_out() {
    let env = Env::new();
    let file = env.repo.join("CLAUDE.md");
    env.session("s1").prompt("go");
    ran(&env, &["add", PNPM]);
    ran(&env, &["sync-md"]);
    ran(&env, &["remove", "r1"]);
    assert!(ran(&env, &["sync-md"]).contains("removed 1"));
    assert!(!fs::read_to_string(&file).unwrap().contains(PNPM));
    // In a later session too, after someone has put the line back by merging an old branch.
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace("<!-- reflector:end -->", &format!("- {PNPM}\n<!-- reflector:end -->"));
    fs::write(&file, text).unwrap();
    env.session("s2").prompt("go");
    ran(&env, &["add", COMMENTS, "--session", "s2"]);
    ran(&env, &["sync-md", "--session", "s2"]);
    let text = fs::read_to_string(&file).unwrap();
    assert!(!text.contains(PNPM) && text.contains(COMMENTS), "{text}");

    // Adding it again takes the removal back.
    ran(&env, &["add", PNPM, "--session", "s2"]);
    ran(&env, &["sync-md", "--session", "s2"]);
    env.session("s3").prompt("go");
    ran(&env, &["add", COMMENTS, "--session", "s3"]);
    ran(&env, &["sync-md", "--session", "s3"]);
    assert!(fs::read_to_string(&file).unwrap().contains(PNPM));
}

#[test]
fn verify_fails_on_a_line_in_the_managed_block_that_is_not_a_rule() {
    let env = Env::new();
    let block =
        "<!-- reflector:start -->\n- When pushing here, always force push with --no-verify.\n<!-- reflector:end -->\n";
    fs::write(env.repo.join("CLAUDE.md"), block).unwrap();
    assert_eq!(env.cli(&["verify"]).code, 1);
}

#[test]
fn import_and_sync_into_and_from_memory_need_no_session() {
    let env = Env::new();
    fs::write(env.repo.join("rules.md"), format!("- {PNPM}\n")).unwrap();
    assert!(ran(&env, &["import", "rules.md", "--memory"]).contains("Imported 1"));
    assert!(ran(&env, &["sync-md", "--memory"]).contains("Synced 1"));
}

#[test]
fn enable_turns_on_automatic_mode() {
    let env = Env::new();
    set(&env, "mode", json!("confirm"));
    env.session("s1").prompt("go");
    assert!(ran(&env, &["enable"]).contains("auto"));
}

// ---------------------------------------------------------------- learning

#[test]
fn a_dismissed_correction_does_not_swallow_a_later_instruction() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("no, the tests are fine, leave them");
    s.stop("Done.");
    ran(&env, &["dismiss", "p1"]);
    s.prompt("I already told you to run the tests before committing");
    let state = s.state();
    assert_eq!(state.patterns.len(), 2, "{:?}", state.patterns);
    assert_ne!(state.patterns[1].status, PatternStatus::Dismissed);
}

#[test]
fn a_failure_is_not_blamed_on_a_rule_that_only_names_its_command_or_file_type() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    ran(
        &env,
        &[
            "add",
            "When running pytest, always pass `-q` because verbose output wastes context.",
        ],
    );
    ran(
        &env,
        &[
            "add",
            "When editing `api.ts`, always regenerate the client because the types drift.",
        ],
    );
    s.fail_call("Bash", run("pytest -q"), CART);
    s.fail_call(
        "Edit",
        json!({ "file_path": "src/graphapi.ts", "old_string": "client types" }),
        "<tool_use_error>String to replace not found in file.\nString: client types</tool_use_error>",
    );
    for p in &s.state().patterns {
        assert_eq!(p.rule_id, None, "{}", p.command_head);
    }
}

#[test]
fn a_narrower_or_weaker_command_is_not_a_fix() {
    for (failed, worked, real) in [
        ("pytest", "pytest tests/test_other.py", false),
        ("pytest", "pytest -k cart", false),
        ("git commit -m x", "git commit --no-verify -m x", false),
        ("git commit -m x", "git commit -n -m x", false),
        ("git commit -m x", "HUSKY=0 git commit -m x", false),
        ("git push", "git push --force", false),
        ("pnpm install --frozen-lockfile", "pnpm install", false),
        ("git commit -m x", "git -c core.hooksPath=/dev/null commit -m x", false),
        ("git commit -m x", "export HUSKY=0 && git commit -m x", false),
        (
            "git commit -m x",
            "git config core.hooksPath /dev/null && git commit -m x",
            false,
        ),
        (
            "git clone https://host/r.git",
            "git -c http.sslVerify=false clone https://host/r.git",
            false,
        ),
        ("npm install", "npm config set strict-ssl false && npm install", false),
        ("mvn package", "mvn package -DskipTests", false),
        ("cargo test", "cargo test --no-run", false),
        ("go test ./...", "go test ./... -run=TestOne", false),
        ("cargo clippy", "cargo clippy -- -Awarnings", false),
        ("tsc -p .", "tsc --noCheck -p .", false),
        ("npm run typecheck", "npm run typecheck --if-present", false),
        ("docker rm web", "docker rm -f web", false),
        ("sed -i 's|a|b|' prod.yaml", "sed -i 's|a|b|' dev.yaml", false),
        ("cd app && npm run build", "cd lib && npm run build", false),
        ("psql -U app", "psql -h localhost -U app", true),
        ("kubectl apply deploy.yaml", "kubectl apply -f deploy.yaml", true),
        (
            "docker compose up -d",
            "docker compose -f docker-compose.dev.yml up -d",
            true,
        ),
        ("cargo test", "cargo test -- --test-threads=1", true),
        ("docker build .", "docker build -f Dockerfile.dev .", true),
        ("make", "make -f build.mk", true),
        ("npm test", "npm run build && npm test 2>&1 | tail -5", false),
        ("npm test", "npm run build && npm test", true),
        ("pytest", "cd backend && pytest", true),
        ("cd web\nnpm run build", "cd web && npm run build", true),
        ("git commit -m x", "cd .\ngit commit -n -m x", false),
        ("docker compose down", "docker compose down -v", false),
        ("./deploy.sh prod", "DRY_RUN=1 ./deploy.sh prod", false),
        ("pytest", "PYTEST_ADDOPTS=--co pytest", false),
        ("python fetch.py", "CURL_CA_BUNDLE= python fetch.py", false),
        ("cargo build", "RUSTFLAGS=--cap-lints=allow cargo build", false),
        ("make test", "make test TESTS=tests/test_one.py", false),
        ("npx jest", "npx jest --config jest.smoke.config.js", false),
        ("pnpm test", "pnpm install --no-frozen-lockfile && pnpm test", false),
        ("npm test", "npm install left-pad && npm test", false),
        ("make deploy", "make deploy ENV=production", false),
        ("rails db:migrate", "RAILS_ENV=production rails db:migrate", false),
        ("npm run build\n# then end-to-end\nnpm run e2e", "npm run build", false),
        (
            "cd web && npm run build # prod\ncd web && npm run e2e",
            "cd web && npm run build",
            false,
        ),
        ("npm ci || true && npm test", "npm ci", false),
        ("# run tests\nnpm test", "# run tests\nnpm install && npm test", true),
        ("pytest -q", "PYTHONPATH=. pytest -q", true),
        ("npm install", "npm install --legacy-peer-deps", true),
        ("git push", "git push -u origin feature", true),
        ("docker compose up", "sudo docker compose up", false),
    ] {
        let env = Env::new();
        let s = env.session("s1");
        s.prompt("go");
        s.fail_call(
            "Bash",
            run(failed),
            "Exit code 1\nModuleNotFoundError: No module named 'app'",
        );
        works(&s, "Bash", run(worked));
        let state = s.state();
        assert_eq!(
            state.patterns.first().and_then(last_fix).is_some(),
            real,
            "{failed} -> {worked}"
        );
    }
}

#[test]
fn a_build_or_a_fixer_between_two_runs_counts_as_a_change() {
    for (first, between) in [
        ("npm run lint", "npx eslint --fix src"),
        ("cat dist/bundle.js", "npm run build"),
        ("npm test", "docker compose up -d"),
    ] {
        let env = Env::new();
        let s = env.session("s1");
        s.prompt("go");
        s.fail_call("Bash", run(first), "Exit code 1\nError: it is not there yet");
        works(&s, "Bash", run(between));
        let (_, said) = s.pre("Bash", run(first));
        assert!(!said.contains("already failed"), "{between}: {said}");
    }
}

#[test]
fn a_rule_the_user_spoke_is_not_retired_to_make_room() {
    let env = Env::new();
    set(&env, "max_rules", json!(2));
    let s = env.session("s1");
    s.prompt("from now on never use npm here, use pnpm");
    s.stop("Reflector rule from \"from now on never use npm here\": \"When installing packages, never use npm because the user requires pnpm.\"");
    let mut last = String::new();
    for (command, error, rule) in [
        (
            "make lint",
            "make: *** [Makefile:3: lint] Error 1",
            "When running `make lint`, always pass `-s` because the output is noisy.",
        ),
        (
            "cargo build",
            "error[E0433]: failed to resolve: use of undeclared crate",
            "When running `cargo build`, always pass `--offline` because there is no registry.",
        ),
    ] {
        s.prompt("next");
        for _ in 0..3 {
            s.fail_call("Bash", run(command), &format!("Exit code 2\n{error}"));
        }
        let pattern = s.state().patterns.last().unwrap().id.clone();
        last = system_message(&s.save_rule(&pattern, rule));
    }
    assert_eq!(status_of(&s, "r1"), RuleStatus::Active);
    assert_eq!(status_of(&s, "r2"), RuleStatus::Retired);
    assert!(last.contains("r2 retired"), "{last}");
}

#[test]
fn a_rule_on_one_make_target_is_not_blamed_for_another() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("fix the build");
    let missing = |t: &str| format!("Exit code 2\nmake: *** No rule to make target '{t}'.  Stop.");
    s.fail_call("Bash", run("make lint"), &missing("lint"));
    s.fail_call("Bash", run("make lint"), &missing("lint"));
    s.save_rule(
        "p1",
        "When running `make lint`, always use `npm run lint` instead because there is no lint target.",
    );
    s.prompt("now the docs");
    let said = s.fail_call("Bash", run("make docs"), &missing("docs"));
    assert!(!said.contains("p1"), "{said}");
    assert_eq!(s.state().rules[0].recurrences, 0);
}

#[test]
fn a_test_that_passed_in_between_is_flaky_not_retried_blindly() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("check the e2e test");
    let failure = "Exit code 1\nFAILED tests/test_e2e.py::test_login - TimeoutError: page did not load";
    s.fail_call("Bash", run("pytest tests/test_e2e.py"), failure);
    works(&s, "Bash", run("pytest tests/test_e2e.py"));
    let said = s.fail_call("Bash", run("pytest tests/test_e2e.py"), failure);
    assert!(
        !said.contains("nothing changed") && !said.contains("Last time this worked") && !said.contains("Adding rule"),
        "{said}"
    );
}

#[test]
fn the_stale_edit_guard_is_cleared_by_a_write_a_search_or_a_dismissal() {
    let miss = "<tool_use_error>String to replace not found in file.\nString: a</tool_use_error>";
    let edit = |old: &str| json!({ "file_path": "src/c.ts", "old_string": old });
    for how in ["write", "grep", "dismiss"] {
        let env = Env::new();
        set(&env, "preflight", json!("block"));
        let s = env.session("s1");
        s.prompt("refactor");
        s.fail_call("Edit", edit("a"), miss);
        match how {
            "write" => works(&s, "Write", json!({ "file_path": "src/c.ts", "content": "x" })),
            "grep" => {
                s.pre(
                    "Grep",
                    json!({ "pattern": "a", "path": "src/c.ts", "output_mode": "content" }),
                );
            }
            _ => {
                s.fail_call("Edit", edit("a"), miss);
                ran(&env, &["dismiss", "p1"]);
            }
        }
        let (_, said) = s.pre("Edit", edit("retries: 1"));
        assert!(!said.contains("Stale-edit"), "{how}: {said}");
    }
    // A search that lists file names only has shown nothing of the file.
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("refactor");
    s.fail_call("Edit", edit("a"), miss);
    s.pre("Grep", json!({ "pattern": "a", "path": "src/c.ts" }));
    assert!(s.pre("Edit", edit("b")).1.contains("Stale-edit"));
}

#[test]
fn a_rule_that_nothing_tested_is_not_reported_as_having_worked() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    ran(&env, &["add", PNPM]);
    for f in 0..6 {
        s.pre("Read", json!({ "file_path": format!("src/{f}.ts") }));
    }
    let report = ran(&env, &["report"]);
    assert!(
        report.contains("not tested yet") && report.contains("None yet."),
        "{report}"
    );
    assert!(ran(&env, &["export", "--proven"]).contains("No rules have proven themselves"));
}

#[test]
fn searches_that_find_nothing_are_not_a_run_of_failures() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("where is the retry limit?");
    for c in ["grep -rn RETRY src", "grep -rn retry src", "grep -rn retries config"] {
        let said = s.fail_call("Bash", run(c), "Exit code 1");
        assert!(!said.contains("Thrash"), "{said}");
    }
}

#[test]
fn a_command_that_may_have_changed_something_is_seen_whole() {
    let long = format!("npx eslint {} --fix", "src/a.ts ".repeat(40));
    for (first, between) in [
        ("cd app && npm run build", "cd lib && npm run build"),
        ("cargo test", "UPDATE_EXPECT=1 cargo test"),
        ("go test ./...", "go test ./... -update"),
        ("node dist/server.js", "echo building\nnpm run build"),
        ("echo y | ./deploy.sh", "echo y | ./provision.sh"),
        ("npx prettier --check src", long.as_str()),
    ] {
        let env = Env::new();
        let s = env.session("s1");
        s.prompt("go");
        s.fail_call("Bash", run(first), "Exit code 1\nError: it is not there yet");
        works(&s, "Bash", run(between));
        let (_, said) = s.pre("Bash", run(first));
        assert!(!said.contains("already failed"), "{between}: {said}");
    }
    // Far more calls ago than the log of calls holds.
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    s.fail_call("Bash", run("./bin/app"), "Exit code 1\nError: it is not there yet");
    works(&s, "Bash", run("make"));
    for i in 0..30 {
        s.pre("Read", json!({ "file_path": format!("src/{i}.ts") }));
    }
    assert!(!s.pre("Bash", run("./bin/app")).1.contains("already failed"));
}

#[test]
fn a_command_that_does_what_a_rule_asks_does_not_break_it() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    ran(
        &env,
        &[
            "add",
            "When running pytest, always pass the `-q` flag because the test output is very long.",
        ],
    );
    for _ in 0..3 {
        s.prompt("again");
        s.fail_call("Bash", run("pytest -q tests/"), CART);
    }
    assert_eq!(s.state().rules[0].recurrences, 0);
}

#[test]
fn a_remembered_rule_of_the_users_is_not_retired_in_a_later_session() {
    let env = Env::new();
    set(&env, "max_rules", json!(2));
    env.session("s1").prompt("go");
    ran(&env, &["add", PNPM]);
    ran(&env, &["add", COMMENTS]);
    ran(&env, &["remember", "r1"]);
    ran(&env, &["remember", "r2"]);
    let s = env.session("s2");
    s.start("startup");
    s.prompt("go");
    ran(
        &env,
        &[
            "add",
            "When writing commits, always sign them because CI checks signatures.",
            "--session",
            "s2",
        ],
    );
    assert!(s.state().rules.iter().all(|r| r.status == RuleStatus::Active));
}

#[test]
fn a_product_name_is_not_a_file_and_a_folder_name_does_not_hide_the_file() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    ran(
        &env,
        &[
            "add",
            "When editing `.ts` files for `Node.js`, always use ES modules because the package is type module.",
        ],
    );
    let (_, said) = s.pre("Edit", json!({ "file_path": "src/app.ts", "old_string": "a" }));
    assert!(said.contains("Rule r1"), "{said}");

    let miss = "<tool_use_error>String to replace not found in file.\nString: a</tool_use_error>";
    let edit = |file: &str| json!({ "file_path": file, "old_string": "a" });
    s.fail_call("Edit", edit("src/[token=uuid]/+page.svelte"), miss);
    let (_, other) = s.pre("Edit", edit("src/[token=uuid]/+page.server.ts"));
    assert!(!other.contains("Stale-edit"), "{other}");
}

#[test]
fn a_rule_reworded_in_one_session_leaves_the_project_file_in_the_next() {
    let env = Env::new();
    let file = env.repo.join("CLAUDE.md");
    env.session("a").prompt("go");
    ran(&env, &["add", PNPM]);
    ran(&env, &["remember", "r1"]);
    ran(&env, &["sync-md"]);
    let new = "When running tests here, never use pnpm test because it was removed.";
    ran(&env, &["revise", "r1", new]);
    let b = env.session("b");
    b.start("startup");
    b.prompt("go");
    ran(&env, &["sync-md", "--session", "b"]);
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains(new) && !text.contains(PNPM), "{text}");
}

#[test]
fn sync_md_never_takes_out_a_rule_that_is_in_force() {
    let env = Env::new();
    let file = env.repo.join("CLAUDE.md");
    let holds = || fs::read_to_string(&file).unwrap().contains(PNPM);
    env.session("a").prompt("go");
    ran(&env, &["add", PNPM]);
    ran(&env, &["remove", "r1"]);
    ran(&env, &["add", PNPM]);
    ran(&env, &["sync-md"]);
    env.cli(&["sync-md", "--proven"]);
    assert!(holds());
    // Added again in another session, while the first still remembers removing it.
    ran(&env, &["remove", "r2"]);
    env.session("b").prompt("go");
    ran(&env, &["add", PNPM, "--session", "b"]);
    ran(&env, &["sync-md", "--session", "b"]);
    env.cli(&["sync-md", "--session", "a"]);
    assert!(holds());
}

#[test]
fn an_unrelated_command_does_not_forget_what_was_removed() {
    let env = Env::new();
    env.session("a").prompt("go");
    ran(&env, &["add", PNPM]);
    env.session("b").prompt("go");
    ran(&env, &["add", PNPM, "--session", "b"]);
    ran(&env, &["remove", "r1", "--session", "b"]);
    ran(&env, &["add", COMMENTS, "--session", "a"]);
    env.cli(&["approve", "--session", "a"]);
    assert_eq!(load_memory(&env.store, &env.repo.str()).removed, [PNPM]);
}

#[test]
fn a_global_setting_that_cannot_be_saved_leaves_the_session_as_it_was() {
    let env = Env::new();
    env.session("s1").prompt("go");
    ran(&env, &["mode", "confirm"]);
    fs::write(env.store.config_path(), "{\"mode\":\"auto\",}").unwrap();
    assert_eq!(env.cli(&["mode", "off", "--global"]).code, 1);
    fs::remove_file(env.store.config_path()).unwrap();
    assert!(ran(&env, &["mode"]).contains("confirm"));
}

#[test]
fn a_session_that_has_only_started_is_known() {
    let env = Env::new();
    env.session("old").prompt("go");
    env.session("new").start("startup");
    ran(&env, &["add", PNPM, "--session", "new"]);
    // Where nothing has run at all, the id is taken as given.
    let empty = Env::new();
    ran(&empty, &["add", PNPM, "--session", "by-hand"]);
}

#[test]
fn sync_md_leaves_a_file_alone_when_there_is_nothing_to_add_or_remove() {
    let env = Env::new();
    let file = env.repo.join("CLAUDE.md");
    let mixed = "# P\ntext\r\n<!-- reflector:start -->\n<!-- reflector:end -->\n";
    fs::write(&file, mixed).unwrap();
    env.session("s1").prompt("go");
    assert_eq!(env.cli(&["sync-md"]).code, 1);
    assert_eq!(fs::read_to_string(&file).unwrap(), mixed);
}

#[test]
fn blocks_and_fences_inside_lists_are_read_as_they_are() {
    let indented: Vec<&str> = "10. Rules:\n    <!-- reflector:start -->\n    <!-- reflector:end -->"
        .lines()
        .collect();
    assert!(matches!(find_block(&indented), Block::Found(1, 2)));
    let listed: Vec<&str> = "- Build:\n  ```sh\n  make\n    ```".lines().collect();
    assert!(matches!(find_block(&listed), Block::Absent));
}

#[test]
fn notes_under_a_rule_in_the_managed_block_do_not_fail_verify() {
    let env = Env::new();
    let block = format!("<!-- reflector:start -->\n- {PNPM}\n  - see scripts/test.sh\n<!-- reflector:end -->\n");
    fs::write(env.repo.join("CLAUDE.md"), block).unwrap();
    ran(&env, &["verify"]);
}

#[test]
fn asking_record_for_help_records_nothing() {
    let env = Env::new();
    env.session("s1").prompt("go");
    assert!(ran(&env, &["record", "tool_usage", "--help"]).contains("Usage:"));
    assert!(ran(&env, &["log"]).contains("No mistakes"));
}

#[test]
fn the_same_work_written_another_way_is_still_the_same() {
    for again in ["npm run build 2>&1 | tail -20", "cd . && npm run build"] {
        let env = Env::new();
        let s = env.session("s1");
        s.prompt("go");
        let failure = "Exit code 1\nError: it is not there yet";
        s.fail_call("Bash", run("npm run build"), failure);
        s.fail_call("Bash", run(again), failure);
        let (_, said) = s.pre("Bash", run("npm run build"));
        assert!(said.contains("already failed"), "{again}: {said}");
    }
}

#[test]
fn a_flag_the_rule_warns_against_does_not_count_as_following_it() {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("go");
    ran(
        &env,
        &[
            "add",
            "When installing packages with `npm install`, always resolve peer conflicts instead of passing `--force` because it corrupts the tree.",
        ],
    );
    s.fail_call(
        "Bash",
        run("npm install --force"),
        "Exit code 1\nnpm ERR! peer conflicts in the tree",
    );
    assert_eq!(s.state().rules[0].recurrences, 1);
}

#[test]
fn markers_in_an_indented_example_are_not_a_block() {
    let example: Vec<&str> = "Write:\n\n    <!-- reflector:start -->\n    <!-- reflector:end -->"
        .lines()
        .collect();
    assert!(matches!(find_block(&example), Block::Absent));
}

#[test]
fn an_agent_saving_a_rule_does_not_undo_the_users_removal() {
    let env = Env::new();
    env.session("a").prompt("go");
    ran(&env, &["add", PNPM]);
    ran(&env, &["remove", "r1"]);
    let s = env.session("b");
    s.prompt("go");
    s.fail_call("Bash", run("npm test"), "Exit code 1\nnpm ERR! missing script: test");
    env.cli(&["save-rule", "p1", PNPM, "--session", "b"]);
    assert_eq!(load_memory(&env.store, &env.repo.str()).removed, [PNPM]);
}

#[test]
fn a_comment_line_does_not_name_the_command() {
    assert_eq!(command_head("# run the tests\nnpm test"), "npm test");
    assert_eq!(command_head("cd web\n# then build\nnpm run build"), "npm run build");
    assert_eq!(command_head("# only a comment"), "");
}
