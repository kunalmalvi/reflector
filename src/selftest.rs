//! End-to-end check of the installed copy: runs a scripted session through the real hook handlers
//! in a temporary state directory and reports each step. Used by `reflector selftest`.

use std::fs;

use serde_json::{json, Value};

use crate::hooks::run_hook;
use crate::state::{MemoryMode, Store};
use crate::text::now_ms;

/// Returns the exit code and the report.
pub fn selftest(platform: &str) -> (i32, String) {
    let dir = std::env::temp_dir().join(format!("reflector-selftest-{}-{}", std::process::id(), now_ms()));
    let mut results: Vec<(&str, bool)> = Vec::new();
    let error = match fs::create_dir_all(&dir) {
        Ok(()) => script(platform, &Store::at(&dir), &dir.to_string_lossy(), &mut results).err(),
        Err(e) => Some(e),
    };
    let _ = fs::remove_dir_all(&dir);
    if error.is_some() {
        results.push(("no errors", false));
    }
    let failed = results.iter().filter(|r| !r.1).count();
    let mut out = vec![format!("Reflector self-test ({platform} hook payloads):")];
    out.extend(
        results
            .iter()
            .map(|(name, ok)| format!("  {} {name}", if *ok { "ok  " } else { "FAIL" })),
    );
    if let Some(e) = error {
        out.push(format!("       {e}"));
    }
    out.push(if failed > 0 {
        format!("{failed} check(s) failed.")
    } else {
        "All checks passed.".to_owned()
    });
    (i32::from(failed > 0), out.join("\n"))
}

fn script<'a>(platform: &str, store: &Store, cwd: &str, results: &mut Vec<(&'a str, bool)>) -> std::io::Result<()> {
    let codex = platform == "codex";
    let base = |session: &str, extra: Value| {
        let mut input = json!({ "session_id": session, "cwd": cwd });
        if let (Some(input), Some(extra)) = (input.as_object_mut(), extra.as_object()) {
            input.extend(extra.clone());
        }
        input
    };
    let hook = |name: &str, extra: Value| run_hook(store, name, &base("selftest", extra), platform);
    let context = |out: &Option<Value>| {
        out.as_ref()
            .and_then(|o| o["hookSpecificOutput"]["additionalContext"].as_str())
            .unwrap_or("")
            .to_owned()
    };
    let text = |out: std::io::Result<Option<Value>>| out.map(|o| context(&o));
    let pre = |id: &str, tool: &str, input: Value| {
        text(hook(
            "pre-tool",
            json!({ "tool_name": tool, "tool_use_id": id, "tool_input": input }),
        ))
    };
    let fail = |id: &str, tool: &str, input: Value, error: &str| {
        let mut payload = json!({ "tool_name": tool, "tool_use_id": id, "tool_input": input });
        payload["hook_event_name"] = json!(if codex { "PostToolUse" } else { "PostToolUseFailure" });
        payload[if codex { "tool_response" } else { "error" }] = json!(error);
        text(hook("post-tool", payload))
    };
    let stop = |message: &str, active: bool| {
        hook(
            "stop",
            json!({ "stop_hook_active": active, "last_assistant_message": message }),
        )
    };
    let pytest = json!({ "command": "pytest -q" });
    let missing = if codex {
        "E   ModuleNotFoundError: No module named 'app'\n1 error in 0.2s"
    } else {
        "Exit code 2\nModuleNotFoundError: No module named 'app'"
    };
    let rule = "r1. When running `pytest`";
    let mut check = |name: &'a str, ok: bool| results.push((name, ok));

    hook("session-start", json!({ "source": "startup" }))?;
    hook("user-prompt", json!({ "prompt": "run the tests" }))?;
    pre("a", "Bash", pytest.clone())?;
    check(
        "tool failure is recorded",
        fail("a", "Bash", pytest.clone(), missing)?.is_empty(),
    );
    pre("b", "Bash", pytest.clone())?;
    let second = fail("b", "Bash", pytest.clone(), missing)?;
    check(
        "a command that cannot work as run needs no third try",
        second.contains("Repeated mistake: pattern p1"),
    );
    let stopped = stop(
        "Adding rule [p1]: \"When running `pytest` in this repo, always run it from the backend directory because running it from the root fails with ModuleNotFoundError.\"",
        false,
    )?;
    let saved = stopped.as_ref().and_then(|o| o["systemMessage"].as_str()).unwrap_or("");
    check("rule saved from the reply", saved.contains("r1 active"));
    let next = text(hook("user-prompt", json!({ "prompt": "continue" })))?;
    check("rule injected on the next prompt", next.contains(rule));
    let reminder = pre("d", "Bash", json!({ "command": "pytest -q tests" }))?;
    check(
        "rule reminded before a matching call",
        reminder.contains("Rule r1 applies"),
    );
    let bad = stop(
        "Adding rule [p1]: \"When coding, always be careful because errors.\"",
        false,
    )?;
    check(
        "invalid rules are not saved",
        !bad.is_some_and(|o| o.to_string().contains("r2")),
    );
    let restored = text(hook("session-start", json!({ "source": "compact" })))?;
    check(
        "rules restored after compaction",
        restored.contains("restored after compaction"),
    );
    let sub = text(hook(
        "subagent-start",
        json!({ "agent_id": "sub", "agent_type": "general-purpose" }),
    ))?;
    check("subagents receive the rules", sub.contains(rule));
    let sub_prompt = hook(
        "user-prompt",
        json!({ "agent_id": "sub", "prompt": "No, that is wrong." }),
    )?;
    check("subagent prompts are not treated as corrections", sub_prompt.is_none());
    let flagged = pre("e", "Bash", pytest.clone())?;
    check(
        "preflight flags a rerun of a failed call with nothing changed",
        flagged.contains("already failed"),
    );

    pre("ed-1", "Edit", json!({ "file_path": "src/app.ts", "old_string": "v1" }))?;
    let edit_error = if codex {
        "apply_patch verification failed: failed to find expected lines"
    } else {
        "String to replace not found in file src/app.ts"
    };
    fail(
        "ed-1",
        "Edit",
        json!({ "file_path": "src/app.ts", "old_string": "v1" }),
        edit_error,
    )?;
    let guarded = pre("ed-2", "Edit", json!({ "file_path": "src/app.ts", "old_string": "v2" }))?;
    check(
        "stale-edit guard warns before re-editing an unread failed file",
        guarded.contains("Stale-edit guard"),
    );

    hook("user-prompt", json!({ "prompt": "start the server and push" }))?;
    let mut thrash = String::new();
    for (id, command, error) in [
        (
            "th-1",
            "node server.js",
            "Error: listen EADDRINUSE: address already in use :::3000",
        ),
        ("th-2", "git push origin main", "fatal: rejected non-fast-forward"),
        ("th-3", "docker ps", "Cannot connect to the Docker daemon"),
    ] {
        pre(id, "Bash", json!({ "command": command }))?;
        thrash = fail(id, "Bash", json!({ "command": command }), error)?;
    }
    check(
        "thrash breaker intervenes on consecutive tool failures",
        thrash.contains("Thrash breaker"),
    );

    let other = |name: &str, extra: Value| run_hook(store, name, &base("selftest-fix", extra), platform);
    other("user-prompt", json!({ "prompt": "run the tests" }))?;
    let call = |id: &str, command: &str| json!({ "tool_name": "Bash", "tool_use_id": id, "tool_input": { "command": command } });
    let mut failed = call("x", "npm test");
    failed["hook_event_name"] = json!(if codex { "PostToolUse" } else { "PostToolUseFailure" });
    failed[if codex { "tool_response" } else { "error" }] = json!("Error: no test files found in this directory");
    other("pre-tool", call("x", "npm test"))?;
    other("post-tool", failed)?;
    other("pre-tool", call("y", "cd web && npm test"))?;
    let mut passed = call("y", "cd web && npm test");
    passed["hook_event_name"] = json!("PostToolUse");
    passed["tool_response"] = if codex {
        json!("12 passed")
    } else {
        json!({ "stdout": "12 passed" })
    };
    let at_once = other("post-tool", passed)?;
    // Codex tells hooks no exit status; Reflector reads it from the transcript.
    let transcript = std::path::Path::new(cwd).join("rollout.jsonl");
    let shown = json!({ "payload": { "type": "function_call_output", "call_id": "y",
                                     "output": "Process exited with code 0\nOutput:\n" } });
    fs::write(&transcript, shown.to_string())?;
    let done = if codex {
        json!({ "last_assistant_message": "All tests pass.", "transcript_path": transcript.to_string_lossy() })
    } else {
        json!({ "last_assistant_message": "All tests pass." })
    };
    let learned = other("stop", done)?;
    // Said when the success arrives, or when the turn ends on Codex.
    let announced = [at_once, learned]
        .iter()
        .any(|out| out.as_ref().is_some_and(|o| o.to_string().contains("learned r1")));
    let saved = store
        .load_state("selftest-fix", &Default::default())
        .rules
        .iter()
        .any(|r| r.text.contains("run `cd web` first"));
    check("a fix that worked becomes a rule after one failure", announced && saved);

    let mut remembering = store.clone();
    remembering.memory = Some(MemoryMode::Project);
    let done = json!({ "stop_hook_active": true, "last_assistant_message": "Done." });
    let kept = run_hook(&remembering, "stop", &base("selftest", done), platform)?;
    let start = run_hook(
        &remembering,
        "session-start",
        &base("selftest-2", json!({ "source": "startup" })),
        platform,
    )?;
    check(
        "project memory keeps a proven rule for the next session (when on)",
        kept.is_some_and(|o| o.to_string().contains("remembered r1"))
            && context(&start).contains("When running `pytest` in this repo"),
    );
    Ok(())
}
