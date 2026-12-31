//! CLAUDE.md sync and import, rule packs, analytics, verification and damaged files.

mod common;

use std::fs;

use common::*;
use reflector::memory::{load_memory, remember_rule, Remember};
use reflector::packs::{detect_repo_stack, install_into_memory, select_packs};
use reflector::sync::{extract_rules, sync_rules, verify_workspace, SyncRequest, SyncResult, MARKER_END, MARKER_START};

const PYTEST: &str = "When running `pytest`, always run it from backend because imports fail at the root.";
const PUSH: &str = "When pushing with `git push`, always pull with rebase first because stale pushes are rejected.";

fn sync(env: &Env, file: &str, rules: &[&str], superseded: &[&str], dry_run: bool) -> Result<SyncResult, String> {
    let rules: Vec<String> = rules.iter().map(|r| (*r).to_owned()).collect();
    let superseded: Vec<String> = superseded.iter().map(|r| (*r).to_owned()).collect();
    let cwd = env.repo.str();
    sync_rules(&SyncRequest {
        cwd: &cwd,
        file,
        rules: &rules,
        superseded: &superseded,
        dry_run,
    })
}

fn claude_md(env: &Env) -> String {
    fs::read_to_string(env.repo.join("CLAUDE.md")).unwrap()
}

#[test]
fn sync_adds_a_managed_block_and_keeps_manual_text() {
    let env = Env::new();
    let manual = "When running `pytest` in this repo, always run it from backend/ because root imports fail.";
    let typed =
        "When editing TypeScript files under `src/`, always run `npm run check` because syntax errors break CI.";
    fs::write(
        env.repo.join("CLAUDE.md"),
        format!("# Repo Notes\n\nManual guidance stays.\n\n- {manual}\n"),
    )
    .unwrap();

    let dry = sync(&env, "CLAUDE.md", &[manual, typed], &[], true).unwrap();
    assert_eq!((dry.synced.len(), dry.skipped.len()), (1, 1));
    assert!(!claude_md(&env).contains(MARKER_START));
    assert!(sync(&env, "CLAUDE.md", &[manual, typed], &[], false).unwrap().changed);
    assert!(claude_md(&env).contains("Manual guidance stays.") && claude_md(&env).contains(MARKER_END));
    assert!(
        !sync(&env, "CLAUDE.md", &[manual, typed], &[], false).unwrap().changed,
        "idempotent"
    );
    assert!(sync(&env, "../escape.md", &[typed], &[], false)
        .err()
        .unwrap()
        .contains("inside the project root"));

    env.session("s").prompt("start");
    let imported = env.cli(&["import", "CLAUDE.md", "--session", "s"]);
    assert!(imported.out.contains("Imported 2 rule(s)"), "{}", imported.out);
    assert!(env
        .cli(&["audit", "--session", "s"])
        .out
        .contains("Reflector managed block"));
}

#[test]
fn sync_keeps_earlier_rules_and_replaces_revised_wording() {
    let env = Env::new();
    sync(&env, "CLAUDE.md", &[PYTEST], &[], false).unwrap();
    sync(&env, "CLAUDE.md", &[PUSH], &[], false).unwrap();
    sync(&env, "CLAUDE.md", &[], &[], false).unwrap();
    assert!(claude_md(&env).contains(PYTEST) && claude_md(&env).contains(PUSH));
    let revised = PYTEST.replace("from backend", "from the backend directory");
    sync(&env, "CLAUDE.md", &[&revised], &[PYTEST], false).unwrap();
    let text = claude_md(&env);
    assert!(text.contains(&revised) && !text.contains(PYTEST) && text.contains(PUSH));
}

#[test]
fn sync_keeps_line_endings_and_hand_written_lines() {
    let env = Env::new();
    fs::write(
        env.repo.join("CLAUDE.md"),
        format!("# Notes\r\n\r\n{MARKER_START}\r\n- {PYTEST}\r\n- Ask before touching billing.\r\n{MARKER_END}\r\n"),
    )
    .unwrap();
    sync(&env, "CLAUDE.md", &[PUSH], &[], false).unwrap();
    assert_eq!(claude_md(&env), format!("# Notes\r\n\r\n{MARKER_START}\r\n- {PYTEST}\r\n- {PUSH}\r\n- Ask before touching billing.\r\n{MARKER_END}\r\n"));
}

#[test]
fn quoted_markers_are_ignored_and_unbalanced_markers_stop_the_sync() {
    let env = Env::new();
    let doc = format!("# Doc\n\nThe block runs from `{MARKER_START}` to `{MARKER_END}`.\n\n```\n{MARKER_START}\nexample\n{MARKER_END}\n```\n");
    fs::write(env.repo.join("CLAUDE.md"), &doc).unwrap();
    sync(&env, "CLAUDE.md", &[PUSH], &[], false).unwrap();
    assert!(claude_md(&env).starts_with(doc.trim_end()));
    for doc in [
        format!("{MARKER_START}\n\nMy notes.\n"),
        format!("{MARKER_END}\nMy notes.\n{MARKER_START}\n"),
        format!("{MARKER_START}\n{MARKER_END}\n{MARKER_START}\n{MARKER_END}\n"),
    ] {
        fs::write(env.repo.join("CLAUDE.md"), &doc).unwrap();
        assert!(sync(&env, "CLAUDE.md", &[PUSH], &[], false)
            .err()
            .unwrap()
            .contains("unbalanced or repeated"));
        assert_eq!(claude_md(&env), doc);
    }
}

#[test]
fn sync_writes_only_markdown_inside_the_project() {
    let env = Env::new();
    fs::write(env.repo.join("pre-commit"), "#!/bin/sh\n").unwrap();
    assert!(sync(&env, "pre-commit", &[PUSH], &[], false)
        .err()
        .unwrap()
        .contains("Markdown"));
    assert_eq!(fs::read_to_string(env.repo.join("pre-commit")).unwrap(), "#!/bin/sh\n");
    fs::create_dir(env.repo.join("dir.md")).unwrap();
    assert!(sync(&env, "dir.md", &[PUSH], &[], false)
        .err()
        .unwrap()
        .contains("not a file"));
    #[cfg(unix)]
    {
        let outside = TempDir::new();
        fs::write(outside.join("keep.md"), "keep").unwrap();
        std::os::unix::fs::symlink(outside.join("keep.md"), env.repo.join("link.md")).unwrap();
        assert!(sync(&env, "link.md", &[PUSH], &[], false)
            .err()
            .unwrap()
            .contains("leaves the project"));
        assert_eq!(fs::read_to_string(outside.join("keep.md")).unwrap(), "keep");
    }
}

#[test]
fn rules_are_extracted_from_markdown_and_json() {
    let json = "[\"When running `tsc`, always pass `--noEmit` because build emits clutter.\"]";
    assert_eq!(extract_rules(json).len(), 1);
    assert_eq!(
        extract_rules(&format!("{{\"rules\":[{{\"text\":\"{PUSH}\"}}]}}")),
        [PUSH]
    );
    assert_eq!(extract_rules(&format!("1. {PUSH}\n- not a rule")), [PUSH]);
}

#[test]
fn packs_are_detected_installed_once_and_kept_in_memory() {
    let env = Env::new();
    for (file, body) in [
        ("package.json", "{}"),
        ("pyproject.toml", "[project]"),
        ("Dockerfile", "FROM scratch"),
    ] {
        fs::write(env.repo.join(file), body).unwrap();
    }
    let detected = detect_repo_stack(&env.repo.str()).recommended();
    assert_eq!(
        detected,
        ["core-editing", "node-ts", "python", "git-safety", "docker-db"]
    );
    env.session("s").record_history();
    let listed = env.cli(&["packs"]).out;
    assert!(listed.contains("node-ts") && listed.contains("[detected]"));
    assert!(env
        .cli(&["pack", "install", "node-ts", "--session", "s"])
        .out
        .contains("Installed 3 rule(s) from node-ts into session."));
    assert!(env
        .cli(&["pack", "install", "node-ts", "--session", "s"])
        .out
        .contains("Installed 0 rule(s) from node-ts into session (3 skipped"));
    assert_eq!(env.cli(&["pack", "install", "nope", "--session", "s"]).code, 2);
    let packs = select_packs("detected", &env.repo.str()).unwrap();
    let installed = install_into_memory(&env.store, &env.repo.str(), &packs).unwrap();
    assert!(installed.added >= 9);
    assert_eq!(load_memory(&env.store, &env.repo.str()).rules.len(), installed.added);
}

#[test]
fn analytics_covers_only_this_project() {
    let env = Env::new();
    env.session("s").record_history();
    let elsewhere = TempDir::new();
    fs::create_dir(elsewhere.join(".git")).unwrap();
    env.session("other").in_dir(elsewhere.path()).record_history();
    let data = reflector::analytics::compute(&env.store, &env.repo.str());
    let t = &data.totals;
    assert_eq!((t.sessions, t.proven_rules, t.effectiveness_rate()), (1, 1, Some(100)));
    assert!(t.tool_calls >= 9 && t.failed_calls >= 5 && t.mistakes >= 6 && t.failure_rate() > 0);
    assert!(
        data.hotspots.iter().any(|h| h.label.starts_with("Bash · ")),
        "hotspots name the tool"
    );
    assert_eq!(data.promotion_candidates.len(), 1);
    let json: serde_json::Value = serde_json::from_str(&env.cli(&["analytics", "--json"]).out).unwrap();
    assert_eq!(json["totals"]["sessions"], 1);
}

#[test]
fn verify_flags_duplicates_and_secrets() {
    let env = Env::new();
    let rule =
        "When running `npm run build` in this repo, always run `npm run lint` first because syntax errors break CI.";
    sync(&env, "CLAUDE.md", &[rule], &[], false).unwrap();
    assert_eq!(env.cli(&["verify"]).code, 0);
    fs::write(env.repo.join("AGENTS.md"), format!("- {rule}\n")).unwrap();
    let dup = verify_workspace(&env.store, &env.repo.str());
    assert_eq!((dup.errors(), dup.issues.len()), (0, 1));
    let token = format!("{}_{}", "ghp", "z".repeat(28));
    let leaked = format!(
        "- {rule}\n- When pushing to GitHub with `git push`, always pass token {token} because auth is required.\n"
    );
    fs::write(env.repo.join("AGENTS.md"), leaked).unwrap();
    let out = env.cli(&["verify"]);
    assert_eq!(out.code, 1);
    assert!(
        out.out.contains("secret-like credential") && !out.out.contains(&token),
        "{}",
        out.out
    );
}

#[test]
fn a_damaged_config_is_left_alone_and_damaged_memory_is_set_aside() {
    let env = Env::new();
    env.store
        .save_config(vec![("threshold", serde_json::json!(5))])
        .unwrap();
    fs::write(env.store.config_path(), "{\"threshold\": 5,").unwrap();
    assert_eq!(env.cli(&["doctor"]).code, 1);
    // Writing over it would lose what the user set.
    let said = env.cli(&["preflight", "block"]);
    assert!(
        said.code == 1 && said.out.contains("nothing was changed"),
        "{}",
        said.out
    );
    assert_eq!(
        fs::read_to_string(env.store.config_path()).unwrap(),
        "{\"threshold\": 5,"
    );
    let has = |dir: &std::path::Path, prefix: &str| {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(prefix))
    };
    let keep = |text: &str| {
        let rule = Remember {
            text,
            memory_id: None,
            session_id: "",
            reason: "test",
            spoken: false,
        };
        remember_rule(&env.store, &env.repo.str(), &rule, &env.store.load_config()).unwrap();
    };
    keep(PYTEST);
    let projects = env.data.join("projects");
    let file = fs::read_dir(&projects)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .unwrap();
    fs::write(&file, "{\"rules\": [").unwrap();
    keep(PUSH);
    assert!(has(
        &projects,
        &format!("{}.corrupt-", file.file_name().unwrap().to_string_lossy())
    ));
    assert_eq!(load_memory(&env.store, &env.repo.str()).rules.len(), 1);
}

#[test]
fn numeric_settings_reject_trailing_garbage() {
    let env = Env::new();
    for args in [
        &["threshold", "3abc"][..],
        &["type-threshold", "recall", "2x"],
        &["thrash", "5z"],
    ] {
        env.session("s").prompt("go");
        assert_eq!(env.cli(&[args, &["--session", "s"]].concat()).code, 2, "{args:?}");
    }
}
