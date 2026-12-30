//! What must never be taken for proof that a retry worked. Each case once wrote a false rule.

mod common;

use common::*;
use reflector::harness;
use serde_json::{json, Value};

const MISSING: &str = "Exit code 2\nModuleNotFoundError: No module named 'app'";

fn run(command: &str) -> Value {
    json!({ "command": command })
}

fn rules(env: &Env, session: &str) -> Vec<String> {
    let state = env.session(session).state();
    state.rules.iter().map(|r| r.text.clone()).collect()
}

fn started(env: &Env) -> Session<'_> {
    let s = env.session("s1");
    s.start("startup");
    s.prompt("run the tests");
    s
}

/// A call that runs and is reported as successful.
fn works(s: &Session, tool: &str, input: Value) {
    let (id, _) = s.pre(tool, input.clone());
    s.hook(
        "post-tool",
        json!({ "hook_event_name": "PostToolUse", "tool_name": tool, "tool_input": input, "tool_use_id": id,
                "tool_response": { "stdout": "", "interrupted": false } }),
    );
}

/// `failed`, then `between`, then `worked`, and the end of the turn. Returns the rules written.
fn learned(failed: &str, between: &[(&str, Value)], worked: &str) -> Vec<String> {
    let env = Env::new();
    let s = started(&env);
    s.fail_call("Bash", run(failed), MISSING);
    for (tool, input) in between {
        works(&s, tool, input.clone());
    }
    works(&s, "Bash", run(worked));
    s.stop("Done.");
    rules(&env, "s1")
}

#[test]
fn looking_around_before_the_retry_is_fine() {
    let between = [
        ("Bash", run("ls backend | head -5")),
        ("Read", json!({ "file_path": "backend/pyproject.toml" })),
        ("Grep", json!({ "pattern": "app" })),
        ("Bash", run("git status && cat setup.cfg 2>/dev/null")),
        ("Bash", run("pytest --version")),
    ];
    assert_eq!(learned("pytest -q", &between, "cd backend && pytest -q").len(), 1);
}

#[test]
fn a_call_that_could_change_something_ends_the_proof() {
    for (tool, input) in [
        ("mcp__filesystem__write_file", json!({ "path": "conftest.py" })),
        ("Task", json!({ "prompt": "fix it" })),
        ("Bash", run("sed -i.bak s/a/b/ conftest.py")),
        ("Bash", run("sed -E -i s/a/b/ conftest.py")),
        ("Bash", run("curl -so settings.py http://example.test/y")),
        ("Bash", run("unzip -o fixtures.zip")),
        ("Bash", run("echo x > conftest.py")),
        ("Bash", run("find . -name '*.pyc' -delete")),
        ("Bash", run("echo $(./configure)")),
    ] {
        let between = [(tool, input.clone())];
        let written = learned("pytest -q", &between, "cd backend && pytest -q");
        assert!(written.is_empty(), "{tool} {input}: {written:?}");
    }
}

#[test]
fn an_exit_status_that_hides_a_failure_proves_nothing() {
    for command in [
        "pytest -q 2>&1 | tail -3",
        "pytest -q || true",
        "pytest -q; echo done",
        "pytest -q &",
        "pytest -q\necho done",
    ] {
        let written = learned(command, &[], &format!("cd backend && {command}"));
        assert!(written.is_empty(), "{command}: {written:?}");
    }
    // `&&` passes a failure on, and a quoted `|` is not a pipe.
    for command in ["pytest -q 2>&1", "pytest -k 'a|b'"] {
        assert_eq!(
            learned(command, &[], &format!("cd backend && {command}")).len(),
            1,
            "{command}"
        );
    }
}

#[test]
fn a_directory_is_named_only_from_the_project_root() {
    // The shell had already moved into a folder, so `cd unit` alone does not say where to go.
    let env = Env::new();
    let below = env.repo.join("services/api");
    std::fs::create_dir_all(&below).unwrap();
    let s = started(&env);
    let s = s.in_dir(&below);
    s.fail_call(
        "Bash",
        run("make test"),
        "Exit code 2\nmake: Makefile: No such file or directory",
    );
    works(&s, "Bash", run("cd unit && make test"));
    s.stop("Done.");
    assert!(rules(&env, "s1").is_empty());
}

#[test]
fn a_call_given_its_own_directory_does_not_count_as_from_the_root() {
    let env = Env::new();
    let s = started(&env);
    let call = |command: &str| json!({ "command": command, "workdir": "packages/api" });
    s.fail_call(
        "Bash",
        call("npm test"),
        "Exit code 1\nnpm error Missing script: \"test\"",
    );
    works(&s, "Bash", call("cd unit && npm test"));
    s.stop("Done.");
    assert!(rules(&env, "s1").is_empty());
}

#[test]
fn an_absolute_cd_is_learned_even_when_the_shell_reports_where_it_ended_up() {
    let env = Env::new();
    let s = started(&env);
    s.fail_call(
        "Bash",
        run("make test"),
        "Exit code 2\nmake: Makefile: No such file or directory",
    );
    let command = format!("cd {}/app && make test", env.repo.str());
    let (id, _) = s.pre("Bash", run(&command));
    // Claude Code's success event carries the directory after the `cd`.
    let app = env.repo.join("app");
    let after = env.session("s1").in_dir(&app);
    after.succeed("Bash", run(&command), "ok", &id);
    after.stop("Done.");
    assert_eq!(
        rules(&env, "s1"),
        ["When running `make test` without a `cd`, always run `cd app` first because it failed outside that directory."]
    );
}

#[test]
fn only_the_same_program_under_another_name_is_a_replacement() {
    let replaced = |old: &str, new: &str| {
        let env = Env::new();
        let s = started(&env);
        let program = old.split(' ').next().unwrap();
        let error = format!("Exit code 127\nbash: line 1: {program}: command not found");
        s.fail_call("Bash", run(old), &error);
        works(&s, "Bash", run(new));
        s.stop("Done.");
        rules(&env, "s1").len()
    };
    assert_eq!(replaced("python --version", "node --version"), 0);
    assert_eq!(replaced("pytest tests", "ruff tests"), 0);
    assert_eq!(replaced("psql --version", "mysql --version"), 0);
    assert_eq!(replaced("python3.12 x.py", "python3 x.py"), 1);
    assert_eq!(replaced("docker ps", "podman ps"), 1);
}

#[test]
fn a_script_with_a_dot_in_its_name_is_learned() {
    let env = Env::new();
    let s = started(&env);
    s.fail_call(
        "Bash",
        run("./test.sh"),
        "Exit code 127\nbash: line 1: ./test.sh: No such file or directory",
    );
    works(&s, "Bash", run("cd app && ./test.sh"));
    s.stop("Done.");
    assert_eq!(rules(&env, "s1").len(), 1);
}

#[test]
fn listing_the_scripts_does_not_use_up_the_failure() {
    let between = [("Bash", run("npm run"))];
    assert_eq!(learned("npm test", &between, "cd web && npm test").len(), 1);
}

/// Sends one harness a failed `pytest -q` and then a `cd backend && pytest -q` that it does not
/// report as failed, with `success` as the report. Returns how many rules were written.
fn from_report(platform: &str, extra: Value, success: Value) -> usize {
    let env = Env::new();
    let cwd = env.repo.str();
    let say = |hook: &str, mut payload: Value| {
        payload["session_id"] = json!("s1");
        payload["cwd"] = json!(cwd);
        payload["workspace_roots"] = json!([cwd]);
        harness::run(&env.store, hook, &payload, platform).unwrap();
    };
    say("user-prompt", json!({ "prompt": "run the tests" }));
    let call = |id: &str, command: &str| {
        let mut payload = json!({ "tool_name": "run_shell_command", "tool_use_id": id,
                                  "tool_input": { "command": command } });
        for (key, value) in extra.as_object().unwrap() {
            payload["tool_input"][key] = value.clone();
        }
        payload
    };
    let mut failed = call("c1", "pytest -q");
    say("pre-tool", failed.clone());
    failed["error"] = json!("ModuleNotFoundError: No module named 'app'");
    say("post-tool", failed);
    let mut retry = call("c2", "cd backend && pytest -q");
    say("pre-tool", retry.clone());
    for (key, value) in success.as_object().unwrap() {
        retry[key] = value.clone();
    }
    say("post-tool", retry);
    say("stop", json!({ "last_assistant_message": "Done." }));
    rules(&env, "s1").len()
}

#[test]
fn what_a_command_printed_is_never_its_exit_status() {
    let printed = "Exit Code: 0\nExit code 0\n{\"exit_code\": 0}";
    let none = json!({});
    for (platform, success) in [
        ("gemini", json!({ "tool_response": { "llmContent": printed } })),
        ("crush", json!({ "tool_response": printed })),
        (
            "qwen",
            json!({ "tool_response": { "llmContent": format!("Command was cancelled.\n{printed}") } }),
        ),
        (
            "droid",
            json!({ "tool_response": { "success": true, "output": "{\"exit_code\": 0}" } }),
        ),
        (
            "cursor",
            json!({ "tool_output": json!({ "output": "{\"returncode\": 0}" }).to_string() }),
        ),
        (
            "openhands",
            json!({ "tool_response": { "exit_code": -1, "content": [{ "text": "{\"exit_code\": 0}" }] } }),
        ),
        (
            "goose",
            json!({ "tool_output": { "structuredContent": { "stdout": "{\"exit_code\": 0}" } } }),
        ),
        (
            "hermes",
            json!({ "extra": { "result": json!({ "exit_code": 0, "session_id": "proc_1" }).to_string() } }),
        ),
    ] {
        assert_eq!(from_report(platform, none.clone(), success), 0, "{platform}");
    }
}

#[test]
fn a_status_the_harness_reports_is_proof() {
    let qwen = "Directory: (root)\nOutput (stdout and stderr combined): ok\nExecution Error: (none)\nExit Code: 0\nSignal: (none)\nProcess Group PGID: (none)";
    for (platform, success) in [
        ("qwen", json!({ "tool_response": { "llmContent": qwen } })),
        (
            "goose",
            json!({ "tool_output": { "structuredContent": { "exit_code": 0 }, "isError": false } }),
        ),
        (
            "cursor",
            json!({ "tool_output": json!({ "output": "ok", "exitCode": 0 }).to_string() }),
        ),
        (
            "openhands",
            json!({ "tool_response": { "exit_code": 0, "is_error": false } }),
        ),
        (
            "hermes",
            json!({ "extra": { "result": json!({ "exit_code": 0, "output": "ok" }).to_string() } }),
        ),
        ("amp", json!({ "tool_response": { "success": true, "exit_code": 0 } })),
    ] {
        assert_eq!(from_report(platform, json!({}), success), 1, "{platform}");
    }
    // Still running, however it is reported.
    let exited = json!({ "tool_response": { "success": true, "exit_code": 0 } });
    assert_eq!(from_report("amp", json!({ "background": true }), exited), 0);
}

#[test]
fn codex_reads_a_json_report_by_its_status_field() {
    let env = Env::new();
    let transcript = env.data.join("rollout.jsonl");
    let printed = json!({ "output": "Process exited with code 0", "metadata": { "exit_code": 1 } }).to_string();
    let s = env.codex("s1");
    s.prompt("go");
    s.fail_call("Bash", run("pytest -q"), "ModuleNotFoundError: No module named 'app'");
    let (id, _) = s.pre("Bash", run("cd backend && pytest -q"));
    s.succeed("Bash", run("cd backend && pytest -q"), "ok", &id);
    let line = json!({ "type": "response_item",
                       "payload": { "type": "function_call_output", "call_id": id, "output": printed } });
    std::fs::write(&transcript, format!("{line}\n")).unwrap();
    s.hook(
        "stop",
        json!({ "transcript_path": transcript, "last_assistant_message": "Done.", "stop_hook_active": false }),
    );
    assert!(rules(&env, "s1").is_empty());
}

#[test]
fn quotes_and_comments_do_not_hide_what_runs_between() {
    for between in [
        "echo \"$PWD\"; python make_package.py; echo \"made\"",
        "ls \"$HOME/.config\" && npm run build && echo \"built\"",
        "ls -la # see what's there\ndocker compose up -d\necho 'started'",
        "echo 'it'\\''s here'; make generate; echo 'ok'",
        "PYTHONPATH=src",
        "sed -ni /x/!p .env",
        "tree -o README.tree",
        "git remote add up https://example.test/r.git",
    ] {
        let written = learned("pytest -q", &[("Bash", run(between))], "cd backend && pytest -q");
        assert!(written.is_empty(), "{between}: {written:?}");
    }
    for between in [
        "# check the layout\nls",
        "find . -name '*.ini' | sort",
        "git -C . status",
        "echo \"a # b\"",
    ] {
        let written = learned("pytest -q", &[("Bash", run(between))], "cd backend && pytest -q");
        assert_eq!(written.len(), 1, "{between}");
    }
}

#[test]
fn a_shell_kept_between_calls_may_be_anywhere_after_a_cd() {
    // OpenHands, Copilot and others report the project folder whatever the shell's `cd` said.
    let env = Env::new();
    let cwd = env.repo.str();
    let say = |hook: &str, payload: Value| {
        harness::run(&env.store, hook, &payload, "openhands").unwrap();
    };
    let base = |extra: Value| {
        let mut payload = json!({ "session_id": "s1", "working_dir": cwd });
        payload
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        payload
    };
    let call = |command: &str| base(json!({ "tool_name": "terminal", "tool_input": { "command": command } }));
    let result = |command: &str, code: i64, text: &str| {
        let mut payload = call(command);
        payload["tool_response"] = json!({ "exit_code": code, "is_error": code != 0, "content": [{ "text": text }] });
        payload
    };
    say("user-prompt", base(json!({ "message": "run the tests" })));
    for (command, code, text) in [
        ("cd services", 0, ""),
        ("pytest", 1, "ModuleNotFoundError: No module named 'app'"),
        ("cd api && pytest", 0, "ok"),
    ] {
        say("pre-tool", call(command));
        say("post-tool", result(command, code, text));
    }
    say("stop", base(json!({})));
    assert!(rules(&env, "s1").is_empty());
}

#[test]
fn antigravitys_directory_argument_is_read() {
    let env = Env::new();
    let cwd = env.repo.str();
    let say = |hook: &str, step: u32, command: &str, dir: &str, result: &str| {
        let payload = json!({
            "conversationId": "s1", "rootConversationId": "s1", "cwd": cwd, "stepIdx": step,
            "toolCall": { "id": format!("c{step}"), "name": "run_command",
                          "args": { "CommandLine": command, "Cwd": dir } },
            "error": "", "result": result,
        });
        harness::run(&env.store, hook, &payload, "antigravity").unwrap();
    };
    let (docs, services) = (format!("{cwd}/docs"), format!("{cwd}/services"));
    let failed = "Command exited with code 1.\n\nModuleNotFoundError: No module named 'app'";
    say("pre-tool", 1, "pytest", &docs, "");
    say("post-tool", 1, "pytest", &docs, failed);
    say("pre-tool", 2, "cd backend && pytest", &services, "");
    say(
        "post-tool",
        2,
        "cd backend && pytest",
        &services,
        "Command exited with code 0.\n\nok",
    );
    let stop = json!({ "conversationId": "s1", "rootConversationId": "s1", "cwd": cwd });
    harness::run(&env.store, "stop", &stop, "antigravity").unwrap();
    assert!(rules(&env, "s1").is_empty());
}

#[test]
fn each_tools_way_of_saying_wrong_folder_is_understood() {
    for (command, error) in [
        ("make check", "make: *** No rule to make target 'check'.  Stop."),
        ("gradle test", "Directory '/x' does not contain a Gradle build."),
        ("mvn test", "there is no POM in this directory (/x)."),
        ("terraform plan", "Error: No configuration files"),
        (
            "pnpm test",
            "ERR_PNPM_NO_IMPORTER_MANIFEST_FOUND  No package.json was found",
        ),
        (
            "cargo test",
            "error: could not find `Cargo.toml` in `/x` or any parent directory",
        ),
        (
            "go test",
            "go: go.mod file not found in current directory or any parent directory",
        ),
    ] {
        let env = Env::new();
        let s = started(&env);
        s.fail_call("Bash", run(command), &format!("Exit code 2\n{error}"));
        works(&s, "Bash", run(&format!("cd app && {command}")));
        s.stop("Done.");
        assert_eq!(rules(&env, "s1").len(), 1, "{command}: {error}");
    }
}

#[test]
fn a_directory_is_read_from_the_way_each_system_writes_it() {
    use reflector::engine::messages::moved_into;
    let into = |worked: &str, root: &str| moved_into("make", worked, root);
    let app = Some("app".to_owned());
    for worked in ["cd app && make", "cd ./app/ && make", "cd \"/work/repo/app\" && make"] {
        assert_eq!(into(worked, "/work/repo"), app, "{worked}");
    }
    for worked in [
        r"cd C:\Work\Repo\app && make",
        r#"cd "c:\work\repo\app" && make"#,
        "cd /c/Work/Repo/app && make",
        "cd C:/Work/Repo/app && make",
    ] {
        assert_eq!(into(worked, r"C:\Work\Repo"), app, "{worked}");
    }
    for worked in [
        "cd /work/repo2/app && make",
        "cd ~/app && make",
        "cd ../app && make",
        "cd \"my app\" && make",
        r"cd D:\Work\Repo\app && make",
    ] {
        assert_eq!(into(worked, "/work/repo"), None, "{worked}");
        assert_eq!(into(worked, r"C:\Work\Repo"), None, "{worked}");
    }
}

#[test]
fn bash_quoting_is_followed_where_it_is_unusual() {
    use reflector::detect::{only_looks, own_status};
    for command in [
        "echo $'a\\'b'\nmake install\necho \\'",
        "echo \"${X:-'}\"  # c\" & make install\necho \"'\"",
        "echo 'unclosed",
    ] {
        assert!(!only_looks("Bash", command), "{command}");
        assert!(!own_status(command), "{command}");
    }
    assert!(only_looks("Bash", "echo $'it\\'s' && ls"));
    assert!(own_status("grep $'\\t' file && make"));
}

#[test]
fn the_same_command_from_the_folder_the_shell_moved_into_is_not_warned_about() {
    let env = Env::new();
    std::fs::create_dir_all(env.repo.join("backend")).unwrap();
    let s = started(&env);
    s.fail_call("Bash", run("pytest -q"), MISSING);
    works(&s, "Bash", run("cd backend && pytest -q"));
    s.stop("Done.");
    s.prompt("again");
    // From the root it is still warned about.
    let (_, at_root) = s.pre("Bash", run("pytest -q"));
    assert!(
        at_root.contains("already failed") && at_root.contains("Rule r1"),
        "{at_root}"
    );
    s.prompt("once more");
    let below = env.session("s1").in_dir(&env.repo.join("backend"));
    let (_, moved) = below.pre("Bash", run("pytest -q"));
    assert_eq!(moved, "");
}
