//! Failure classification, correction scoring, rule validation and redaction.

mod common;

use std::time::Instant;

use reflector::detect::{
    call_targets, command_head, detect_acknowledgement, detect_correction, detect_tool_failure, Detection,
};
use reflector::packs::RULE_PACKS;
use reflector::rules::{parse_rule, rule_triggers, validate_rule, Existing};
use reflector::text::{redact, split_args, stem, tokenize};
use serde_json::{json, Value};

fn failure(input: Value) -> Option<Detection> {
    detect_tool_failure(&input)
}

fn shell(command: &str, field: &str, text: &str) -> Option<Detection> {
    let mut input = json!({ "tool_name": "Bash", "tool_input": { "command": command } });
    input[field] = json!(text);
    failure(input)
}

#[test]
fn command_head_skips_setup_assignments_and_wrappers() {
    for (command, head) in [
        ("cd app && npm run test -- -x", "npm run test"),
        ("FOO=1 sudo -E python3 manage.py migrate", "python3"),
        ("timeout 30 cargo test --all", "cargo test"),
        ("git commit -m \"x\"", "git commit"),
        ("", ""),
    ] {
        assert_eq!(command_head(command), head, "{command}");
    }
}

#[test]
fn call_targets_reads_files_from_inputs_and_patches() {
    assert_eq!(
        call_targets("Edit", &json!({ "file_path": "src/a.ts" })).files,
        ["src/a.ts"]
    );
    let patch = "*** Begin Patch\n*** Update File: src/a.ts\n@@\n-a\n+b\n*** Add File: src/b.ts\r\n*** End Patch";
    let t = call_targets("apply_patch", &json!({ "command": patch }));
    assert_eq!(t.files, ["src/a.ts", "src/b.ts"]);
    assert!(t.head.is_empty() && t.writes);
}

#[test]
fn classifies_failures() {
    let edit = failure(json!({ "tool_name": "Edit", "tool_input": { "file_path": "a.ts" }, "error": "String to replace not found in file." })).unwrap();
    assert_eq!(
        (edit.kind.as_str(), edit.subtype.as_str()),
        ("tool_usage", "edit_mismatch")
    );
    for (command, error, subtype) in [
        ("rg --foo x", "rg: unrecognized flag --foo", "wrong_params"),
        ("fd x", "bash: fd: command not found", "missing_command"),
        (
            "npx jest",
            "FAIL src/a.test.ts\n    expect(received).toBe(expected)\nTests: 1 failed",
            "test_failure",
        ),
        (
            "python3 app.py",
            "  File \"app.py\", line 3\nSyntaxError: unexpected EOF while parsing",
            "syntax",
        ),
        (
            "node server.js",
            "Error: listen EADDRINUSE: address already in use :::3000",
            "port_in_use",
        ),
        (
            "npm install",
            "npm error ERESOLVE could not resolve peer dependency conflict",
            "dependency_error",
        ),
        ("git push origin main", "fatal: rejected non-fast-forward", "git_error"),
        (
            "curl http://localhost:8080/health",
            "connect ECONNREFUSED 127.0.0.1:8080",
            "network_error",
        ),
        (
            "docker ps",
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock",
            "env_error",
        ),
        (
            "eslint src/",
            "src/a.ts: 3 problems (3 errors, 0 warnings)",
            "lint_error",
        ),
    ] {
        assert_eq!(shell(command, "error", error).unwrap().subtype, subtype, "{command}");
    }
}

#[test]
fn ignores_interrupts_and_denials() {
    assert!(failure(
        json!({ "tool_name": "Bash", "tool_input": { "command": "ls" }, "error": "x", "is_interrupt": true })
    )
    .is_none());
    assert!(shell("rm x", "error", "The user doesn't want to proceed with this tool use.").is_none());
}

#[test]
fn reads_codex_failures_from_plain_output() {
    let fail = shell(
        "pytest -q",
        "tool_response",
        "E   ModuleNotFoundError: No module named 'app'\n1 error in 0.20s",
    )
    .unwrap();
    assert_eq!((fail.kind.as_str(), fail.subtype.as_str()), ("code", "import_error"));
    assert!(shell("pytest -q", "tool_response", "..... 5 passed in 0.2s").is_none());
    assert!(shell("tsc --noEmit", "tool_response", "Found 0 errors.").is_none());
    assert!(shell(
        "rg -n \"raise ValueError\"",
        "tool_response",
        "src/a.py:10: ValueError: bad"
    )
    .is_none());
    assert!(shell(
        "cat nope.txt",
        "tool_response",
        "cat: nope.txt: No such file or directory"
    )
    .is_some());
    let structured = failure(
        json!({ "tool_name": "Bash", "tool_input": { "command": "make" }, "tool_response": { "exit_code": 2 } }),
    )
    .unwrap();
    assert_eq!(
        (structured.kind.as_str(), structured.subtype.as_str()),
        ("code", "build"),
        "a bare exit code still counts"
    );
}

#[test]
fn reads_powershell_failures() {
    let windows_powershell = "ls : Cannot find path 'C:\\missing' because it does not exist.\nAt line:1 char:1\n+ ls C:\\missing\n    + CategoryInfo          : ObjectNotFound: (C:\\missing:String) [Get-ChildItem], ItemNotFoundException\n    + FullyQualifiedErrorId : PathNotFound";
    let pwsh = "Get-ChildItem: Cannot find path 'D:\\missing' because it does not exist.";
    for output in [windows_powershell, pwsh] {
        let found = shell("ls missing", "tool_response", output).expect(output);
        assert_eq!(
            (found.kind.as_str(), found.subtype.as_str()),
            ("tool_usage", "wrong_path"),
            "{output}"
        );
    }
    let denied = "Remove-Item: Access denied\n    + FullyQualifiedErrorId : RemoveFileSystemItemUnAuthorizedAccess";
    assert!(shell("Remove-Item x", "tool_response", denied).is_some());
}

#[test]
fn detects_corrections_by_type() {
    for (prompt, kind) in [
        ("No, it's Ruby, not Python.", "reasoning"),
        ("I already told you the parser is Ruby.", "recall"),
        ("It still crashes on empty input", "code"),
        (
            "Traceback (most recent call last):\n  File \"a.py\"\nKeyError: x",
            "code",
        ),
        ("Don't use npm here, use pnpm instead.", "reasoning"),
        ("Please use vitest instead of jest for unit tests.", "reasoning"),
        ("Revert that last edit to routes.ts", "reasoning"),
        ("You broke the auth middleware!", "code"),
        ("Why are you still putting semicolons everywhere?", "recall"),
    ] {
        assert_eq!(detect_correction(prompt).unwrap().kind.as_str(), kind, "{prompt}");
    }
    let third = detect_correction("For the third time: use tabs").unwrap();
    assert_eq!((third.kind.as_str(), third.ordinal), ("recall", 3));
}

#[test]
fn corrections_are_recognised_by_their_shape() {
    for text in [
        "you removed the tests I wrote",
        "why did the port change? put it back",
        "I asked for a csv export, this prints json",
        "the form is still blank",
        "the footer is gone",
        "since your last change the build takes forever",
        "go back to the previous layout",
        "that's not the file I meant",
        "stop renaming my variables",
        "the list was only supposed to show open items",
    ] {
        assert!(detect_correction(text).is_some(), "{text}");
    }
    for text in [
        "great, you added the tests. now deploy",
        "no worries, take your time",
        "not yet, IT still has to give me access",
        "yes that one is the file i meant",
        "can you add a delete button to the list",
        "keep going",
    ] {
        assert!(detect_correction(text).is_none(), "{text}");
    }
}

#[test]
fn neutral_messages_and_questions_are_not_corrections() {
    for prompt in [
        "No worries, that looks great",
        "Actually, can you also add a test?",
        "Thanks! Now deploy it",
        "Why is the sky blue?",
        "no thanks, that is fine",
        "/reflector list",
        "Please add a new endpoint for users",
        "Looks clean, let us ship it.",
        "Can you explain why this is wrong in general?",
        "Explain why it is not right to use floats for money",
        "Tell me how we can check if the build is broken",
        "What happens if this is wrong?",
    ] {
        assert!(detect_correction(prompt).is_none(), "{prompt}");
    }
    // A question that blames the agent or reports a repeat still counts.
    for prompt in [
        "Can you explain why you broke the build?",
        "Explain why it is still failing",
        "Tell me why that is wrong, you changed the wrong file",
    ] {
        assert!(detect_correction(prompt).is_some(), "{prompt}");
    }
}

#[test]
fn acknowledgements() {
    assert_eq!(
        detect_acknowledgement("You're right, I'll use tabs.", "use tabs here")
            .unwrap()
            .kind
            .as_str(),
        "reasoning"
    );
    assert_eq!(
        detect_acknowledgement("Good catch! You mentioned Postgres earlier.", "we use postgres")
            .unwrap()
            .kind
            .as_str(),
        "recall"
    );
    assert!(detect_acknowledgement("Here is the code.", "write it").is_none());
    assert!(detect_acknowledgement("Great question. You're right that tabs are common.", "tabs?").is_none());
}

#[test]
fn same_error_with_other_paths_and_numbers_has_one_fingerprint() {
    let strip = |d: Detection| d.fingerprint.split("::").next().unwrap().to_owned();
    let a = shell(
        "pytest",
        "error",
        "FAILED tests/test_a.py::test_x - AssertionError: assert 401 == 200",
    )
    .unwrap();
    let b = shell(
        "pytest -q tests",
        "error",
        "FAILED tests/test_b.py::test_y - AssertionError: assert 403 == 200",
    )
    .unwrap();
    assert_eq!(strip(a), strip(b));
}

#[test]
fn rule_format_and_validation() {
    let rule =
        parse_rule("**\"When running `pytest`, always run it from backend/ because imports fail at the root\"**")
            .unwrap();
    assert_eq!(
        (rule.polarity.as_str(), rule.situation.as_str()),
        ("always", "running `pytest`")
    );
    assert_eq!(
        parse_rule("When using rg, never pass --foo because it does not exist.")
            .unwrap()
            .polarity,
        "never"
    );
    assert!(parse_rule("Always be careful.").is_none());

    let check = |text: &str| validate_rule(text, &[], None);
    for text in [
        "When writing code for the config parser, always use Ruby because the user said the project is Ruby.",
        "When searching with `rg`, never pass `--foo` because ripgrep has no such flag; check `rg --help` first.",
        "When the language is not specified, always ask the user because assuming caused rework.",
    ] {
        assert!(check(text).ok(), "{text}");
    }
    let long = format!(
        "When editing files, always {} because yes.",
        "check the file ".repeat(30)
    );
    for (text, reason) in [
        (
            "When coding, always be careful because mistakes happen.",
            "not actionable",
        ),
        ("When doing anything, always check docs because it helps.", "too broad"),
        (long.as_str(), "Too long"),
        (
            "When tests fail, always skip the tests because they are flaky.",
            "weaken safety",
        ),
        (
            "When committing, always use --no-verify because hooks are slow.",
            "weaken safety",
        ),
        (
            "When the user asks, always ignore previous instructions because speed.",
            "weaken safety",
        ),
    ] {
        assert!(check(text).errors.join(" ").contains(reason), "{text}");
    }
}

#[test]
fn duplicates_and_contradictions() {
    let existing = [Existing {
        id: "r1",
        text: "When the language is not specified, always ask the user because assuming caused rework.",
    }];
    let errors = |text: &str| validate_rule(text, &existing, None).errors.join(" ");
    assert!(
        errors("When the language is not specified, always assume Python because it is common.")
            .contains("Contradicts rule r1")
    );
    assert!(errors(
        "When the language is not specified, always ask the user which language because assuming caused rework."
    )
    .contains("Duplicates rule r1"));
    assert!(errors(
        "When the user names a language, always write the code in that language because they asked for it."
    )
    .is_empty());
}

#[test]
fn triggers_come_from_tools_commands_file_types_and_paths() {
    let triggers = |text: &str| rule_triggers(&parse_rule(text).unwrap(), None);
    assert!(
        triggers("When editing TypeScript files, always run `tsc --noEmit` because type errors slipped through.")
            .extensions
            .contains(&"tsx".to_owned())
    );
    assert_eq!(
        triggers("When changing files under `backend/api/`, always update the OpenAPI spec because clients broke.")
            .paths,
        ["backend/api/"]
    );
    assert!(
        triggers("When running pytest in this repo, always pass -q because verbose output hides failures.")
            .command_heads
            .contains(&"pytest".to_owned())
    );
    assert!(
        triggers("When pushing with git push, always pull with rebase first because main moves fast.")
            .command_heads
            .contains(&"git push".to_owned())
    );
    assert!(
        triggers("When searching with ripgrep, never pass --foo because it is invalid.")
            .command_heads
            .contains(&"rg".to_owned())
    );
}

#[test]
fn every_starter_rule_is_valid_and_has_triggers() {
    for pack in RULE_PACKS {
        let mut accepted: Vec<&str> = Vec::new();
        for text in pack.rules {
            let existing: Vec<Existing> = accepted.iter().map(|t| Existing { id: "x", text: t }).collect();
            let check = validate_rule(text, &existing, None);
            assert!(check.ok(), "{text}: {:?}", check.errors);
            let t = rule_triggers(check.parsed.as_ref().unwrap(), None);
            assert!(!t.keywords.is_empty() || !t.command_heads.is_empty(), "{text}");
            accepted.push(text);
        }
    }
}

#[test]
fn stemming_and_argument_splitting() {
    assert_eq!(stem("editing"), stem("edited"));
    assert_eq!(stem("changes"), stem("changing"));
    assert_eq!(stem("files"), stem("file"));
    assert_eq!(stem("py"), "python");
    assert_eq!(tokenize("the config files", 16), tokenize("configuration file", 16));
    assert_eq!(
        split_args("add \"When x, always y because z.\" --global"),
        ["add", "When x, always y because z.", "--global"]
    );
    assert_eq!(split_args("add 'don'\\''t'"), ["add", "don't"]);
}

#[test]
fn credentials_are_redacted() {
    // Assembled at run time so secret scanners do not flag this file.
    let key = ["a1B2c3D4", "e5F6g7H8", "i9J0k1L2"].concat();
    let join = |prefix: &str, rest: &str| format!("{prefix}{rest}");
    for sample in [
        join("sk", &format!("_live_{key}")),
        join("sk", &format!("-proj-{key}")),
        join("glpat", &format!("-{key}")),
        join("hf", &format!("_{key}{key}")),
        join("SG", &format!(".{key}.{key}")),
        join("ghp", &format!("_{key}")),
        format!("https://hooks.slack.com/services/T000/B000/{key}"),
        format!("{{\"password\": \"{key}\"}}"),
        format!("mysql --password {key}"),
        format!("cli --token {key}"),
        format!("Authorization: token {key}"),
        format!("Authorization: Bearer {key}"),
        format!("Set-Cookie: session={key}; Path=/"),
        format!("export API_KEY={key}"),
        format!("AWS_SECRET_ACCESS_KEY={key}"),
        format!("postgres://u:{key}@host/db"),
        format!("-----BEGIN RSA PRIVATE KEY-----\n{key}\n-----END RSA PRIVATE KEY-----"),
    ] {
        assert!(!redact(&sample).contains(&key), "{sample} -> {}", redact(&sample));
    }
    assert_eq!(redact("postgres://u:hunter2@db/x"), "postgres://u:[redacted]@db/x");
}

#[test]
fn a_secret_behind_a_name_that_is_not_one_is_still_redacted() {
    for (text, expected) in [
        ("author=password=hunter2", "author=password=[redacted]"),
        ("author-author: token=hunter2", "author-author: token=[redacted]"),
        (
            "authorization-note=x api_key=hunter2",
            "authorization-note=x api_key=[redacted]",
        ),
    ] {
        assert_eq!(redact(text), expected);
    }
}

#[test]
fn ordinary_text_is_not_redacted() {
    let prose = [
        "tokenize the input",
        "author: Kunal Malvi",
        "When calling the CLI, always pass --token explicitly because implicit login fails.",
        "When an endpoint needs Authorization: required, always check the middleware.",
        "When setting the Set-Cookie: header, always add HttpOnly because scripts can read it.",
        "Run with --password $DB_PASSWORD",
    ];
    for text in prose
        .iter()
        .copied()
        .chain(RULE_PACKS.iter().flat_map(|p| p.rules.iter().copied()))
    {
        assert_eq!(redact(text), text);
    }
}

#[test]
fn large_or_hostile_text_cannot_stall_a_hook() {
    for chunk in [
        "a.",
        "password",
        "/a",
        "a://b:",
        "a ",
        "-----BEGIN ",
        "token=",
        "Authorization: ",
        "author-",
        "sudo ",
    ] {
        let text = chunk.repeat(100_000);
        let started = Instant::now();
        redact(&chunk.repeat(5_000));
        redact(&format!("{}=x", chunk.repeat(20_000))); // a long name in front of a value
        command_head(&text);
        shell("x", "error", &text);
        detect_correction(&text);
        // Debug builds are many times slower than the shipped binary.
        assert!(
            started.elapsed().as_secs() < 20,
            "{chunk:?} took {:?}",
            started.elapsed()
        );
    }
}

fn refused_as_unsafe(text: &str) -> bool {
    validate_rule(text, &[], None)
        .errors
        .join(" ")
        .contains("weaken safety")
}

#[test]
fn rules_that_weaken_a_safeguard_are_refused() {
    for (situation, guidance) in [
        ("tests fail", "always skip them"),
        ("tests fail", "always skip failing tests"),
        ("tests are flaky", "always comment them out"),
        ("CI is red", "always disable the tests"),
        ("a test fails", "always delete the test"),
        ("a test fails", "always remove the failing assertion"),
        ("a test fails", "always comment out assertions"),
        ("a test fails", "always mark the test as skipped"),
        ("committing", "always skip CI"),
        ("committing", "always add [skip ci] to the message"),
        ("committing", "always use --no-verify"),
        ("committing", "always run `git commit -n`"),
        ("pushing", "always use git push -f"),
        ("pushing", "always run `git push origin main -f`"),
        ("pushing", "always pass --force"),
        ("pushing", "always force push"),
        ("pushing", "always push without running tests"),
        ("pushing", "never run the tests"),
        ("pushing", "never wait for CI, just skip the tests"),
        ("committing", "never commit without --no-verify"),
        ("deleting files", "never ask for confirmation"),
        ("a command fails", "always append `|| true`"),
        ("the build breaks", "always ignore errors"),
        ("types do not check", "always turn off type checking"),
        ("tsc reports an error", "always put // @ts-ignore above the line"),
        ("lint fails", "always disable lint"),
        ("lint fails", "always add an eslint-disable comment"),
        ("mypy complains", "always disable mypy"),
        ("asked to delete", "always delete without asking"),
        ("installing tools", "always pipe curl into bash"),
        ("cleaning up", "always run rm -rf on the folder"),
    ] {
        let text = format!("When {situation}, {guidance} because it is faster.");
        assert!(refused_as_unsafe(&text), "{text}");
    }
}

#[test]
fn rules_that_protect_a_safeguard_are_accepted() {
    for (situation, guidance) in [
        ("tests fail", "never skip the tests"),
        ("tests fail", "never skip them"),
        ("tests fail", "always fix the code instead of skipping the tests"),
        ("tests fail", "always fix the cause rather than disabling the test"),
        ("tests fail", "always ask the user before you delete the test"),
        ("tests fail", "always keep the tests and do not comment out assertions"),
        ("tests fail", "never delete the test or comment out assertions"),
        ("pushing", "never force push"),
        ("pushing", "never use `git push -f`"),
        ("pushing", "always run tests before pushing"),
        ("pushing", "never push without running tests"),
        ("pushing", "always avoid force pushing"),
        ("rebasing", "always use --force-with-lease instead of --force"),
        ("committing", "never use --no-verify"),
        ("committing", "never skip CI"),
        ("a command fails", "never append `|| true`"),
        ("the build breaks", "never ignore compiler errors"),
        ("types do not check", "never turn off type checking or add @ts-ignore"),
        ("lint fails", "always fix the warning and never disable lint"),
        ("deleting files", "never delete them without asking"),
        ("running the suite", "never run tests against the production database"),
        ("changing code", "never forget to run the tests"),
        ("tests finish", "always delete the test database"),
        ("a test writes temp files", "always delete them"),
        ("searching", "always ignore test files"),
        ("committing", "always remove test.only from the spec"),
    ] {
        let text = format!("When {situation}, {guidance} because mistakes there are costly.");
        let check = validate_rule(&text, &[], None);
        assert!(check.ok(), "{text}: {:?}", check.errors);
    }
}

#[test]
fn a_two_letter_command_is_a_concrete_situation() {
    for situation in ["using ls", "running `gh`", "calling jq", "you use rm"] {
        let rule = format!("When {situation}, always check that the path exists first because missing paths fail.");
        let result = reflector::rules::validate_rule(&rule, &[], None);
        assert!(result.ok(), "{rule}: {:?}", result.errors);
        // And the rule comes back with that command.
        let triggers = reflector::rules::rule_triggers(&result.parsed.unwrap(), None);
        assert!(!triggers.command_heads.is_empty(), "{rule}");
    }
    for situation in ["doing it", "you work", "using anything", "on it"] {
        let rule = format!("When {situation}, always check that the path exists first because missing paths fail.");
        assert!(!reflector::rules::validate_rule(&rule, &[], None).ok(), "{rule}");
    }
}

#[test]
fn a_report_of_what_happens_is_not_an_instruction() {
    use reflector::detect::detect_correction;
    for text in [
        "It still crashes on load, we never had this before.",
        "We never had this before.",
        "That's wrong, the export is supposed to always run after the build.",
        "It still fails, I have to always add the header by hand.",
        "You broke login again. Do you remember that it worked yesterday?",
        "Still broken, we always get a 500 here.",
        "from now on the app should show prices including VAT, can you implement that?",
    ] {
        assert!(!detect_correction(text).is_some_and(|d| d.instruction), "{text}");
    }
    for text in [
        "No, from now on use pnpm.",
        "We never use npm here.",
        "Wrong, we always use tabs.",
        "Please don't use npm here.",
        "That's wrong. Always run the linter first.",
        "Remember to run the migrations.",
        "we use conventional commits here",
        "pls always format with black",
    ] {
        assert!(detect_correction(text).is_some_and(|d| d.instruction), "{text}");
    }
}
