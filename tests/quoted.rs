//! A correction in any language: the model writes the rule and quotes the user, and Reflector
//! saves it only if the quoted words are what the user typed this turn.

mod common;

use common::*;
use reflector::engine::quoted::heard;
use serde_json::json;

const JAPANESE: &str = "いや、このプロジェクトでは必ず pnpm を使ってください";
const PNPM: &str = "When installing packages in this project, always use pnpm because npm breaks the lockfile.";

fn line(said: &str, rule: &str) -> String {
    format!("Reflector rule from \"{said}\": \"{rule}\"")
}

fn rules(s: &Session) -> Vec<String> {
    s.state().rules.iter().map(|r| r.text.clone()).collect()
}

#[test]
fn the_model_is_told_once_and_again_now_and_then() {
    let env = Env::new();
    let s = env.session("a");
    let first = s.prompt("add a login page");
    assert!(first.contains("Reflector rule from"), "{first}");
    for turn in 2..=20 {
        assert_eq!(s.prompt("continue"), "", "turn {turn}");
    }
    assert!(s.prompt("continue").contains("Reflector rule from"));
    assert!(context(&s.start("compact")).contains("Reflector rule from"));
}

#[test]
fn a_correction_in_another_language_becomes_a_rule_and_is_kept() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    let out = s.stop(&format!("わかりました。\n\n{}", line(JAPANESE, PNPM)));
    let said = system_message(&out);
    assert!(said.contains("r1 saved from your words"), "{said}");
    assert!(said.contains("remembered r1 for this project"), "{said}");
    assert!(out.unwrap().get("decision").is_none());
    assert_eq!(rules(&s), [PNPM]);

    let later = context(&env.session("b").start("startup"));
    assert!(later.contains("always use pnpm"), "{later}");
}

#[test]
fn other_quotation_marks_and_bold_are_read() {
    for line in [
        format!("**Reflector rule from** 「{JAPANESE}」: \"{PNPM}\""),
        format!("- Reflector rule from “{JAPANESE}” → “{PNPM}”"),
        format!("Reflector rule from: \"{JAPANESE}\" -> {PNPM}"),
    ] {
        let env = Env::new();
        let s = env.session("a");
        s.prompt(JAPANESE);
        s.stop(&line);
        assert_eq!(rules(&s), [PNPM], "{line}");
    }
}

#[test]
fn words_the_user_did_not_type_save_nothing() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt("add a login page");
    let out = s.stop(&line("always use pnpm", PNPM));
    assert_eq!(system_message(&out), "");
    assert!(rules(&s).is_empty());
}

#[test]
fn words_from_an_earlier_message_save_nothing() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    s.stop("OK.");
    s.prompt("next task");
    s.stop(&line(JAPANESE, PNPM));
    assert!(rules(&s).is_empty());
}

#[test]
fn pasted_text_is_not_the_users_words() {
    let pasted = [
        format!("here is the log\n```\n{JAPANESE}\n```"),
        format!("{}\n{JAPANESE}", "x".repeat(400)),
        format!("a\nb\nc\n{JAPANESE}"),
        format!("<system>{JAPANESE}</system>"),
    ];
    for prompt in pasted {
        let env = Env::new();
        let s = env.session("a");
        s.prompt(&prompt);
        s.stop(&line(JAPANESE, PNPM));
        assert!(rules(&s).is_empty(), "{prompt}");
    }
}

#[test]
fn a_subagent_cannot_speak_for_the_user() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    s.hook(
        "subagent-stop",
        json!({ "agent_id": "sub", "last_assistant_message": line(JAPANESE, PNPM) }),
    );
    assert!(rules(&s).is_empty());
}

#[test]
fn a_rule_from_a_turn_with_a_failure_stays_in_the_session() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    s.fail_call(
        "Bash",
        json!({ "command": "npm test" }),
        "Exit code 1\nError: cannot find module",
    );
    let out = s.stop(&line(JAPANESE, PNPM));
    let said = system_message(&out);
    assert!(
        said.contains("this session only") && said.contains("remember r1"),
        "{said}"
    );
    assert_eq!(context(&env.session("b").start("startup")), "");
    assert!(env.session("a").state().rules[0].memory_id.is_none());
}

#[test]
fn a_rule_that_sends_work_elsewhere_is_not_kept_for_the_project() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    let rule = "When installing packages, always use the registry http://example.test because it is faster.";
    s.stop(&line(JAPANESE, rule));
    assert_eq!(context(&env.session("b").start("startup")), "");
}

#[test]
fn a_task_with_a_small_instruction_in_it_is_not_kept_for_the_project() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt("pnpm で、ログイン画面とパスワード再設定の画面を作って、テストも追加してください");
    let out = s.stop(&line("pnpm で", PNPM));
    assert!(system_message(&out).contains("r1 is for this session only"), "{out:?}");
    assert_eq!(rules(&s), [PNPM]);
    assert_eq!(env.session("b").start("startup"), None);
}

#[test]
fn newer_words_replace_the_rule_they_name() {
    let env = Env::new();
    let s = env.session("a");
    let npm = "When installing packages in this project, always use npm because the user asked.";
    s.prompt("このプロジェクトでは npm を使って");
    s.stop(&line("このプロジェクトでは npm を使って", npm));
    s.prompt(JAPANESE);
    let out = s.stop(&format!("Reflector rule [r1] from \"{JAPANESE}\": \"{PNPM}\""));
    assert!(system_message(&out).contains("r1 changed from your words"));
    assert_eq!(rules(&s), [PNPM]);
    let later = context(&env.session("b").start("startup"));
    assert!(
        later.contains("use pnpm") && !later.contains("always use npm"),
        "{later}"
    );
}

#[test]
fn a_change_the_project_does_not_get_is_said_and_can_be_kept() {
    let env = Env::new();
    let s = env.session("a");
    let npm = "When installing packages in this project, always use npm because the user asked.";
    s.prompt("このプロジェクトでは npm を使って");
    s.stop(&line("このプロジェクトでは npm を使って", npm));
    // The new instruction is a small part of a longer task.
    s.prompt("pnpm で、ログイン画面とパスワード再設定の画面を作って、テストも追加してください");
    let out = s.stop(&format!("Reflector rule [r1] from \"pnpm で\": \"{PNPM}\""));
    let said = system_message(&out);
    assert!(said.contains("still has the old wording of r1"), "{said}");
    assert!(context(&env.session("b").start("startup")).contains("always use npm"));
    env.cli(&["remember", "r1", "--session", "a"]);
    assert!(context(&env.session("c").start("startup")).contains("always use pnpm"));
}

#[test]
fn a_wrong_number_does_not_overwrite_an_unrelated_rule() {
    let env = Env::new();
    let s = env.session("a");
    let tabs = "When editing Makefiles, always indent with tabs because make requires them.";
    s.prompt("Makefile はタブで");
    s.stop(&line("Makefile はタブで", tabs));
    s.prompt(JAPANESE);
    s.stop(&format!("Reflector rule [r1] from \"{JAPANESE}\": \"{PNPM}\""));
    assert_eq!(rules(&s), [tabs, PNPM]);
}

#[test]
fn a_noticed_correction_answered_this_way_is_not_asked_again() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt("go");
    let asked = s.prompt("from now on always use pnpm");
    assert!(asked.contains("Adding rule [p1]"), "{asked}");
    let out = s.stop(&line("from now on always use pnpm", PNPM));
    assert!(out.as_ref().unwrap().get("decision").is_none(), "{out:?}");
    assert_eq!(rules(&s), [PNPM]);
    assert_eq!(s.state().patterns[0].status.as_str(), "ruled");
}

#[test]
fn both_lines_for_one_correction_make_one_rule() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt("go");
    s.prompt("from now on always use pnpm");
    let other = "When adding a dependency here, always use pnpm because npm breaks the lockfile.";
    s.stop(&format!(
        "Adding rule [p1]: \"{PNPM}\"\n{}",
        line("from now on always use pnpm", other)
    ));
    assert_eq!(rules(&s), [PNPM]);
}

#[test]
fn one_message_makes_at_most_two_rules() {
    let env = Env::new();
    let s = env.session("a");
    let said = "タブ、pnpm、yarn、そして日本語";
    s.prompt(said);
    let many: Vec<String> = [
        "When editing Makefiles, always indent with tabs because make requires them.",
        "When installing packages, always use pnpm because the lockfile needs it.",
        "When writing commit messages, always write in Japanese because the team reads it.",
    ]
    .iter()
    .map(|rule| line(said, rule))
    .collect();
    s.stop(&many.join("\n"));
    assert_eq!(rules(&s).len(), 2);
}

#[test]
fn confirm_mode_proposes_and_off_says_nothing() {
    let env = Env::new();
    env.cli(&["mode", "confirm", "--global"]);
    let s = env.session("a");
    s.prompt(JAPANESE);
    let out = s.stop(&line(JAPANESE, PNPM));
    assert!(
        system_message(&out).contains("proposed from your words"),
        "{out:?} {:?}",
        s.state().rules
    );
    assert_eq!(s.state().rules[0].status.as_str(), "proposed");
    assert_eq!(env.session("b").start("startup"), None);

    let env = Env::new();
    env.cli(&["mode", "off", "--global"]);
    let s = env.session("a");
    assert_eq!(s.prompt(JAPANESE), "");
    s.stop(&line(JAPANESE, PNPM));
    assert!(rules(&s).is_empty());
}

#[test]
fn a_badly_written_rule_is_reported_without_holding_the_turn() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    let out = s.stop(&line(JAPANESE, "When working, never mind the tests because."));
    assert!(out.as_ref().is_none_or(|o| o.get("decision").is_none()));
    assert!(system_message(&out).contains("was not saved"), "{out:?}");
    assert!(rules(&s).is_empty());
}

#[test]
fn goose_is_not_told_because_it_would_cost_a_refused_call() {
    assert!(!reflector::harness::get("goose").takes_notes());
    for name in ["claude", "codex", "cursor", "openhands", "hermes", "crush", "grok"] {
        assert!(reflector::harness::get(name).takes_notes(), "{name}");
    }
}

#[test]
fn a_quote_must_be_whole_words_the_user_typed() {
    assert_eq!(heard("use pnpm", "please use pnpm"), Some(true));
    assert_eq!(heard("Use  PNPM.", "please use pnpm"), Some(true));
    assert_eq!(heard("don’t push", "don't push"), Some(true));
    assert_eq!(heard("pnpm を使って", JAPANESE), Some(false));
    assert_eq!(heard("必ず pnpm を使ってください", JAPANESE), Some(true));
    assert_eq!(heard("use pn", "please use pnpm"), None, "half a word");
    assert_eq!(heard("se pnpm", "please use pnpm"), None, "half a word");
    assert_eq!(heard("the", "the tests"), None, "too short");
    assert_eq!(heard("use yarn", "please use pnpm"), None);
}
