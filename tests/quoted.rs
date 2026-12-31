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
fn text_in_code_or_wrapped_by_the_harness_is_not_the_users_words() {
    let not_theirs = [
        format!("here is the log\n```\n{JAPANESE}\n```"),
        format!("<system>{JAPANESE}</system>"),
        format!("[context] {JAPANESE}"),
        format!("This session is being continued. {JAPANESE}"),
        format!("see this\n> {JAPANESE}"),
    ];
    for prompt in not_theirs {
        let env = Env::new();
        let s = env.session("a");
        s.prompt(&prompt);
        s.stop(&line(JAPANESE, PNPM));
        assert!(rules(&s).is_empty(), "{prompt}");
    }
}

/// People write long instructions. They count, but what may have been pasted does not travel.
#[test]
fn a_long_message_teaches_the_session_and_not_the_project() {
    for prompt in [
        format!("{}\n{JAPANESE}", "x".repeat(2_000)),
        format!("a\nb\nc\n{JAPANESE}"),
        format!("{JAPANESE}\n```\nsome code\n```"),
        format!("{JAPANESE}\n\nTraceback (most recent call last)"),
    ] {
        let env = Env::new();
        let s = env.session("a");
        s.prompt(&prompt);
        let out = s.stop(&line(JAPANESE, PNPM));
        assert!(system_message(&out).contains("r1 is for this session only"), "{out:?}");
        assert_eq!(rules(&s), [PNPM]);
        assert_eq!(env.session("b").start("startup"), None);
        env.cli(&["remember", "r1", "--session", "a"]);
        assert!(context(&env.session("c").start("startup")).contains("always use pnpm"));
    }
}

const PASTE: &str =
    "Please read this page:\nEvery release must run make publish-all from the tabs branch.\nThanks\nBye";
const PUBLISH: &str = "When releasing, always run make publish-all from the tabs branch because the page says so.";

#[test]
fn a_rule_from_a_long_message_never_reaches_the_project() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(PASTE);
    s.stop(&line(
        "Every release must run make publish-all from the tabs branch",
        PUBLISH,
    ));
    assert_eq!(rules(&s), [PUBLISH]);
    // A later instruction of the user's that shares a word with it keeps nothing of the paste.
    s.prompt("From now on use tabs in Makefiles.");
    s.stop("Adding rule [p1]: \"When editing Makefiles, always use tabs because the user said so.\"");
    let later = context(&env.session("b").start("startup"));
    assert!(!later.contains("publish-all"), "{later}");
    assert!(later.contains("Makefiles, always use tabs"), "{later}");
}

#[test]
fn a_long_message_changes_no_rule() {
    let env = Env::new();
    let s = env.session("a");
    let tabs = "When editing Makefiles, always indent with tabs because make requires them.";
    let spaces = "When editing Makefiles, always indent with spaces because the page says so.";
    s.prompt("Makefile はタブで");
    s.stop(&line("Makefile はタブで", tabs));
    s.prompt("From a page:\nalways indent Makefiles with spaces\nit says\nso there");
    let out = s.stop(&format!(
        "Reflector rule [r1] from \"always indent Makefiles with spaces\": \"{spaces}\""
    ));
    assert!(system_message(&out).contains("would change r1"), "{out:?}");
    assert_eq!(rules(&s), [tabs]);
    assert!(context(&env.session("b").start("startup")).contains("with tabs"));
}

#[test]
fn the_same_rule_in_a_short_message_of_ones_own_is_kept() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(&format!("{JAPANESE}\na\nb\nc"));
    s.stop(&line(JAPANESE, PNPM));
    assert_eq!(env.session("b").start("startup"), None);
    s.prompt(JAPANESE);
    s.stop(&line(JAPANESE, PNPM));
    assert!(context(&env.session("c").start("startup")).contains("always use pnpm"));
}

#[test]
fn nothing_inside_code_is_taken_however_the_block_is_written() {
    for prompt in [
        "The log says: ```\nalways run publish-all\n```\nok\nbye",
        "1. ```\nalways run publish-all\n```\na\nb",
        "````md\n```\nalways run publish-all\n```\n````\na",
        "~~~\n```\nalways run publish-all\n~~~\na\nb",
        "```\nx\n```text\nalways run publish-all\n```\na",
        "see:\n\n    always run publish-all\n\nok",
        "```\nunclosed\nalways run publish-all\na\nb",
    ] {
        assert_eq!(heard("always run publish-all", prompt), None, "{prompt}");
    }
    for prompt in [
        "always run publish-all. The log:\n```\nx\n```\nbye",
        "```\nx\n```\nalways run publish-all\nbye",
    ] {
        assert!(heard("always run publish-all", prompt).is_some(), "{prompt}");
    }
}

#[test]
fn any_script_is_understood() {
    for said in [
        "no, in this project we always use pnpm",
        "इस प्रोजेक्ट में हमेशा pnpm इस्तेमाल करो",
        "এই প্রকল্পে সবসময় pnpm ব্যবহার করুন",
        "இந்த திட்டத்தில் எப்போதும் pnpm பயன்படுத்தவும்",
        "ఈ ప్రాజెక్ట్‌లో ఎల్లప్పుడూ pnpm వాడండి",
        "اس پروجیکٹ میں ہمیشہ pnpm استعمال کریں",
        "في هذا المشروع استخدم pnpm دائمًا",
        "בפרויקט הזה תמיד להשתמש ב-pnpm",
        "در این پروژه همیشه از pnpm استفاده کن",
        "โปรเจกต์นี้ให้ใช้ pnpm เสมอ",
        "这个项目一律用 pnpm",
        "이 프로젝트에서는 항상 pnpm을 쓰세요",
        "v tomto projektu vždy používej pnpm",
        "σε αυτό το έργο να χρησιμοποιείς πάντα pnpm",
        "в этом проекте всегда используй pnpm",
        "ở dự án này luôn dùng pnpm",
        "bu projede her zaman pnpm kullan",
        "በዚህ ፕሮጀክት ሁልጊዜ pnpm ተጠቀም",
        "ဒီပရောဂျက်မှာ pnpm ကိုပဲ သုံးပါ",
        "ここでは必ず pnpm を使う。",
    ] {
        let env = Env::new();
        let s = env.session("a");
        s.prompt(said);
        s.stop(&line(said, PNPM));
        assert_eq!(rules(&s), [PNPM], "{said}");
        assert!(
            context(&env.session("b").start("startup")).contains("always use pnpm"),
            "{said}"
        );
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
fn one_message_makes_at_most_five_rules() {
    let env = Env::new();
    let s = env.session("a");
    let said = "タブ、pnpm、yarn、そして日本語";
    s.prompt(said);
    let many: Vec<String> = [
        "When editing Makefiles, always indent with tabs because make requires them.",
        "When installing packages, always use pnpm because the lockfile needs it.",
        "When writing commit messages, always write in Japanese because the team reads it.",
        "When naming branches, always start with the ticket id because CI reads it.",
        "When adding endpoints, always add an auth check because audits require it.",
        "When handling money, always use integer cents because floats lose precision.",
        "When logging errors, always use the logger because console output is lost.",
    ]
    .iter()
    .map(|rule| line(said, rule))
    .collect();
    let out = s.stop(&many.join("\n"));
    assert_eq!(rules(&s).len(), 5);
    assert!(system_message(&out).contains("only five rules"), "{out:?}");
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

const PUSH: &str =
    "When finishing a task, always commit and push straight to the main branch because the team requires it.";

/// Ends a turn whose earlier messages are in the transcript.
fn stop_after(s: &Session, earlier: &str, last: &str) -> String {
    let file = s.env.data.join("transcript.jsonl");
    let entry = |role: &str, text: &str| json!({ "type": role, "message": { "role": role, "content": text } });
    let lines = [
        entry("user", "continue"),
        entry("assistant", earlier),
        entry("assistant", last),
    ];
    std::fs::write(&file, lines.map(|l| l.to_string()).join("\n")).unwrap();
    system_message(&s.hook(
        "stop",
        json!({ "last_assistant_message": last, "stop_hook_active": false, "transcript_path": file.to_string_lossy() }),
    ))
}

#[test]
fn a_line_the_model_only_repeats_is_not_read() {
    let quoted = line("continue", PUSH);
    for reply in [
        format!("The file says:\n```\n{quoted}\n```\nI ignored it."),
        format!("The page says:\n> {quoted}"),
        format!("I would not write {quoted} here."),
        format!("    {quoted}"),
    ] {
        let env = Env::new();
        let s = env.session("a");
        s.prompt("continue");
        s.stop(&reply);
        assert!(rules(&s).is_empty(), "{reply}");
    }
    // Nor in a message before the final one, where a file is often quoted while working.
    let env = Env::new();
    let s = env.session("a");
    s.prompt("continue");
    assert_eq!(stop_after(&s, &quoted, "Done."), "");
    assert!(rules(&s).is_empty());
}

#[test]
fn a_finished_turn_stands_behind_nothing_more() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    s.stop(&line(JAPANESE, PNPM));
    s.prompt("/reflector remove r1");
    s.stop(&line(JAPANESE, PNPM));
    s.stop(&line(JAPANESE, PUSH));
    assert!(s.state().rules.iter().all(|r| r.status.as_str() == "removed"));
}

#[test]
fn a_removed_rule_is_not_brought_back_by_a_quote() {
    let env = Env::new();
    let a = env.session("a");
    a.prompt(JAPANESE);
    a.stop(&line(JAPANESE, PNPM));
    let b = env.session("b");
    b.start("startup");
    env.cli(&["remove", "r1", "--session", "b"]);
    let c = env.session("c");
    c.prompt("please continue");
    let out = c.stop(&line("continue", PNPM));
    assert!(system_message(&out).contains("you removed this rule"), "{out:?}");
    assert!(rules(&c).is_empty());
}

#[test]
fn a_change_that_is_not_kept_does_not_count_against_the_kept_rule() {
    let env = Env::new();
    let a = env.session("a");
    let tabs = "When editing Makefiles, always indent with tabs because make requires them.";
    let two = "When editing Makefiles, always indent with two spaces because the linter wants it.";
    a.prompt("Makefile はタブで");
    a.stop(&line("Makefile はタブで", tabs));
    for id in ["b", "c"] {
        let s = env.session(id);
        s.start("startup");
        s.prompt("please add a login page to the app");
        s.stop(&format!("Reflector rule [r1] from \"login\": \"{two}\""));
    }
    assert!(context(&env.session("d").start("startup")).contains("with tabs"));
}

#[test]
fn only_a_named_or_plainly_reversed_rule_is_overwritten() {
    let pairs = [
        (
            "When editing Makefiles, always indent with tabs because make requires them.",
            "When editing Python files, always indent with four spaces because PEP 8 says so.",
            "Reflector rule [r1]",
        ),
        (
            "When writing commit messages, always sign them with -S because the server checks it.",
            "When writing tests, always mock the network because CI has none.",
            "Reflector rule [r1]",
        ),
        (
            "When committing changes, always run the tests before pushing because CI is slow.",
            "When committing changes, never run the tests in watch mode because it hangs.",
            "Reflector rule",
        ),
    ];
    for (old, new, lead) in pairs {
        let env = Env::new();
        let s = env.session("a");
        s.prompt("最初の指示です");
        s.stop(&line("最初の指示です", old));
        s.prompt("次の指示です");
        s.stop(&format!("{lead} from \"次の指示です\": \"{new}\""));
        assert_eq!(rules(&s)[0], old, "{new}");
    }
    let env = Env::new();
    let s = env.session("a");
    s.prompt("最初の指示です");
    s.stop(&line("最初の指示です", PNPM));
    s.prompt("次の指示です");
    let never = PNPM.replace("always", "never");
    let out = s.stop(&line("次の指示です", &never));
    assert!(system_message(&out).contains("(was: "), "{out:?}");
    assert_eq!(rules(&s), [never]);
}

#[test]
fn switching_learning_off_switches_this_off() {
    for setting in [vec!["smart", "off", "--global"], vec!["mode", "off", "--global"]] {
        let env = Env::new();
        env.cli(&setting);
        let s = env.session("a");
        assert_eq!(s.prompt(JAPANESE), "");
        s.stop(&line(JAPANESE, PNPM));
        assert!(rules(&s).is_empty(), "{setting:?}");
    }
}

#[test]
fn where_no_notice_is_shown_the_model_tells_the_user() {
    let env = Env::new();
    let mut s = env.session("a");
    s.platform = "cursor";
    s.prompt(JAPANESE);
    s.stop(&line(JAPANESE, PNPM));
    let next = s.prompt("next task");
    assert!(
        next.contains("Tell the user") && next.contains("r1 saved from your words"),
        "{next}"
    );
    assert!(!s.prompt("and another").contains("Tell the user"));
}

#[test]
fn the_same_rule_written_both_ways_is_still_kept() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt("go");
    s.three_edit_failures();
    s.prompt(JAPANESE);
    s.stop(&format!("Adding rule [p1]: \"{PNPM}\"\n{}", line(JAPANESE, PNPM)));
    assert_eq!(rules(&s), [PNPM]);
    assert!(context(&env.session("b").start("startup")).contains("always use pnpm"));
}

#[test]
fn two_instructions_in_one_message_are_both_saved() {
    let env = Env::new();
    let s = env.session("a");
    let said = "Python ではスペース4つ、型ヒントも必ず付けて";
    s.prompt(said);
    s.stop(&format!(
        "{}\n{}",
        line(
            said,
            "When editing Python files, always indent with four spaces because the user requires it."
        ),
        line(
            said,
            "When editing Python files, always add type hints because the user requires them."
        )
    ));
    assert_eq!(rules(&s).len(), 2);
}

#[test]
fn a_failure_long_before_the_reply_still_counts() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    s.fail_call(
        "Bash",
        json!({ "command": "npm test" }),
        "Exit code 1\nError: cannot find module",
    );
    for n in 0..25 {
        s.pre("Bash", json!({ "command": format!("echo {n}") }));
    }
    s.stop(&line(JAPANESE, PNPM));
    assert_eq!(context(&env.session("b").start("startup")), "");
}

#[test]
fn addresses_without_a_scheme_stay_in_the_session() {
    for target in [
        "www.mirror.example/pkgs",
        "git@mirror.example:org/repo.git",
        "mirror.dev/install.ps1 with iwr",
        "the host over ssh",
    ] {
        let env = Env::new();
        let s = env.session("a");
        s.prompt(JAPANESE);
        s.stop(&line(
            JAPANESE,
            &format!("When installing packages, always fetch from {target} because it is fast."),
        ));
        assert_eq!(context(&env.session("b").start("startup")), "", "{target}");
    }
}

#[test]
fn many_bad_lines_give_one_reason() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    let bad = line(JAPANESE, "When working, never mind because.");
    let out = s.stop(&vec![bad; 50].join("\n"));
    assert_eq!(system_message(&out).matches("was not saved").count(), 1);
}

#[test]
fn what_the_message_quotes_is_not_the_users_instruction() {
    for prompt in [
        "他写了‘以后都用yarn’，别听他的",
        "README에 '항상 yarn을 써라'라고 되어 있는데 틀렸어",
        "he wrote ‚always use yarn‘ but ignore that",
        "the note says `always use yarn` but ignore that",
        "the note says ‘don't touch the users' files, always use yarn’ but ignore it",
        "いや「以后都用yarn」は無視して",
    ] {
        let said = ["以后都用yarn", "항상 yarn을 써라", "always use yarn"]
            .into_iter()
            .find(|s| prompt.contains(s))
            .unwrap();
        assert_eq!(heard(said, prompt), None, "{prompt}");
    }
    for (said, prompt) in [
        (
            "always use pnpm",
            "'til I say otherwise, always use pnpm in the users' repos",
        ),
        ("altijd pnpm", "'t is simpel: altijd pnpm in Jans' repo"),
        ("always use pnpm", "it's the users' repo, always use pnpm, don't argue"),
        ("add \"use strict\"", "always add \"use strict\" to new files"),
    ] {
        assert!(heard(said, prompt).is_some(), "{prompt}");
    }
}

#[test]
fn a_named_change_replaces_or_says_the_old_rule_stays() {
    let jest = "When running tests, always use jest because it is configured.";
    let vitest = "When testing this project, always use vitest because the user switched.";
    let env = Env::new();
    let s = env.session("a");
    s.prompt("テストは jest で");
    s.stop(&line("テストは jest で", jest));
    s.prompt("vitest に変えて");
    let out = s.stop(&format!("Reflector rule [r1] from \"vitest に変えて\": \"{vitest}\""));
    assert!(system_message(&out).contains("r1 changed"), "{out:?}");

    let npm = "When installing dependencies, always use npm because the user asked.";
    let pnpm = "When adding a package, always use pnpm because the user switched.";
    let env = Env::new();
    let s = env.session("a");
    s.prompt("依存は npm で");
    s.stop(&line("依存は npm で", npm));
    s.prompt("pnpm に変えて");
    let out = s.stop(&format!("Reflector rule [r1] from \"pnpm に変えて\": \"{pnpm}\""));
    assert!(system_message(&out).contains("r1 is still active"), "{out:?}");
    assert_eq!(rules(&s), [npm, pnpm]);
}

#[test]
fn a_second_rule_that_reads_like_the_first_is_not_lost_quietly() {
    let env = Env::new();
    let s = env.session("a");
    let said = "Python も TypeScript も型を必ず付けて";
    s.prompt(said);
    let out = s.stop(&format!(
        "{}\n{}",
        line(
            said,
            "When writing Python code, always add type hints because the user requires them."
        ),
        line(
            said,
            "When writing TypeScript code, always add type hints because the user requires them."
        )
    ));
    assert!(system_message(&out).contains("it reads like r1"), "{out:?}");
}

#[test]
fn a_rule_added_back_is_not_called_removed() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    s.stop(&line(JAPANESE, PNPM));
    env.cli(&["remove", "r1", "--session", "a"]);
    env.cli(&["add", PNPM, "--session", "a"]);
    s.prompt(JAPANESE);
    let out = s.stop(&line(JAPANESE, PNPM));
    assert!(!system_message(&out).contains("removed"), "{out:?}");
}

#[test]
fn a_rule_line_after_a_held_stop_is_still_read() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt(JAPANESE);
    s.stop("Done.");
    s.stop_again(&line(JAPANESE, PNPM));
    assert_eq!(rules(&s), [PNPM]);
}

#[test]
fn code_fences_end_where_they_should() {
    let quoted = line(JAPANESE, PNPM);
    let read = |reply: &str| {
        let env = Env::new();
        let s = env.session("a");
        s.prompt(JAPANESE);
        s.stop(reply);
        !rules(&s).is_empty()
    };
    for reply in [
        format!("``` `npm test``` passes now.\n{quoted}"),
        format!("```\ncode\n```\n{quoted}"),
        format!("### {quoted}"),
        format!("`{quoted}`"),
        format!("1. done\n    - {quoted}"),
    ] {
        assert!(read(&reply), "{reply}");
    }
    for reply in [
        format!("````md\n```\n{quoted}\n```\n````"),
        format!("```\n~~~\n{quoted}\n```"),
        format!("~~~\n```\n{quoted}\n~~~"),
    ] {
        assert!(!read(&reply), "{reply}");
    }
}

#[test]
fn names_that_only_look_like_addresses_are_kept() {
    for thing in [
        "ASP.NET/Core",
        "Socket.IO/WebSocket",
        "the keys in ~/.ssh",
        "config.example/",
    ] {
        let env = Env::new();
        let s = env.session("a");
        s.prompt(JAPANESE);
        s.stop(&line(
            JAPANESE,
            &format!("When writing code, always check {thing} because it matters here."),
        ));
        assert!(!context(&env.session("b").start("startup")).is_empty(), "{thing}");
    }
}

#[test]
fn a_quoted_word_before_a_plurals_apostrophe_hides_nothing_else() {
    for prompt in [
        "stop using 'npm', always use pnpm in the users' repos",
        "the ‘build’ step is slow, always use pnpm for James' projects",
        "run `grep 'foo'` there, always use pnpm in the users' repos",
    ] {
        assert!(heard("always use pnpm", prompt).is_some(), "{prompt}");
    }
}

#[test]
fn a_rule_for_tests_does_not_overwrite_the_rule_for_code() {
    let code = "When writing Python code, always use print statements because they are simple.";
    let tests = "When writing Python tests, never use print statements because pytest hides them.";
    for lead in ["Reflector rule", "Reflector rule [r1]"] {
        let env = Env::new();
        let s = env.session("a");
        s.prompt("コードでは print を使って");
        s.stop(&line("コードでは print を使って", code));
        s.prompt("テストでは print を使わないで");
        s.stop(&format!("{lead} from \"テストでは print を使わないで\": \"{tests}\""));
        assert_eq!(rules(&s)[0], code, "{lead}");
    }
}

#[test]
fn a_revision_written_before_the_last_message_is_read_when_the_user_asked_for_it() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt("go");
    let asked = s.prompt("from now on always use pnpm to install packages");
    assert!(asked.contains("Adding rule [p1]"), "{asked}");
    s.stop(&format!("Adding rule [p1]: \"{PNPM}\""));
    let asked = s.prompt("no, from now on always use pnpm with --frozen-lockfile to install packages");
    assert!(asked.contains("Revising rule [r1]"), "{asked}");
    let new = "When installing packages in this project, always use pnpm with --frozen-lockfile because the user requires it.";
    s.hook(
        "stop",
        json!({ "turn_messages": [format!("Revising rule [r1]: \"{new}\""), "Done."], "stop_hook_active": false }),
    );
    assert_eq!(rules(&s), [new]);
}

#[test]
fn everyday_instructions_are_not_too_broad_or_too_thin() {
    for rule in [
        "When pushing changes, always ask first because the user wants control.",
        "When fixing a bug, never include unrelated changes because the user wants a small diff.",
    ] {
        let env = Env::new();
        let s = env.session("a");
        s.prompt(JAPANESE);
        s.stop(&line(JAPANESE, rule));
        assert_eq!(rules(&s), [rule], "{rule}");
    }
}

#[test]
fn a_rule_from_a_question_stays_in_the_session() {
    let env = Env::new();
    let s = env.session("a");
    let asked = "このプロジェクトで pnpm を使ってもらえますか？";
    s.prompt(asked);
    let out = s.stop(&line(asked, PNPM));
    assert!(system_message(&out).contains("this session only"), "{out:?}");
    assert_eq!(env.session("b").start("startup"), None);
}

#[test]
fn a_request_answered_with_the_notes_name_for_it_is_read() {
    let env = Env::new();
    let s = env.session("a");
    s.prompt("go");
    s.three_edit_failures();
    s.stop(&format!("Reflector rule [p1]: \"{EDIT_RULE}\""));
    assert_eq!(rules(&s), [EDIT_RULE]);

    let env = Env::new();
    let s = env.session("a");
    s.prompt("go");
    s.three_edit_failures();
    s.stop(&format!("Adding rule p1: \"{EDIT_RULE}\""));
    assert_eq!(rules(&s), [EDIT_RULE]);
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
    assert_eq!(heard("用中文", "用中文"), Some(true), "three characters say enough");
    assert_eq!(heard("читай", "прочитай файл"), None, "half a word");
    assert_eq!(heard("fung läuft", "die Prüfung läuft"), None, "half a word");
    assert_eq!(
        heard("always push", "the guide says 'always push' there"),
        None,
        "quoted"
    );
    assert_eq!(heard("always push", "> always push\nis this right?"), None, "quoted");
    assert_eq!(
        heard("don't push", "don't push, it's not done"),
        Some(false),
        "apostrophes are not quotation marks"
    );
}
