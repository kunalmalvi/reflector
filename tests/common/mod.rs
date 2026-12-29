#![allow(dead_code)] // each test binary uses its own subset

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use reflector::cli::{self, Context};
use reflector::hooks::run_hook;
use reflector::state::{Meta, State, Store};
use serde_json::{json, Value};

pub const EDIT_ERROR: &str =
    "<tool_use_error>String to replace not found in file.\nString: const x = 1</tool_use_error>";
pub const EDIT_RULE: &str = "When editing a file with the Edit tool, always Read the file first and copy old_string from that output because edits from memory failed with \"String to replace not found\".";
pub const PYTEST_RULE: &str = "When running `pytest` in this repo, always run it from the backend directory because running it from the root fails with ModuleNotFoundError.";
pub const MISSING_MODULE: &str = "Exit code 2\nModuleNotFoundError: No module named 'app'";

/// Starts a program, one at a time. macOS marks a new pipe close-on-exec in a second step, so a
/// program that another test starts in between keeps the pipe open, and this one never sees its
/// input end.
pub fn start(command: &mut Command) -> Child {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    command.spawn().unwrap()
}

/// A directory removed when the test ends.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("reflector-test-{}-{n}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    pub fn str(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A state directory and a git project, both fresh.
pub struct Env {
    pub data: TempDir,
    pub repo: TempDir,
    pub store: Store,
}

impl Env {
    pub fn new() -> Env {
        let data = TempDir::new();
        let repo = TempDir::new();
        fs::create_dir(repo.join(".git")).unwrap();
        let store = Store::at(data.path());
        Env { data, repo, store }
    }

    pub fn session(&self, id: &str) -> Session<'_> {
        Session {
            env: self,
            id: id.to_owned(),
            platform: "claude",
            cwd: self.repo.str(),
            calls: 0.into(),
        }
    }

    pub fn codex(&self, id: &str) -> Session<'_> {
        Session {
            platform: "codex",
            ..self.session(id)
        }
    }

    pub fn cli(&self, args: &[&str]) -> cli::Output {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let ctx = Context {
            cwd: self.repo.str(),
            platform: "unknown".to_owned(),
            session_id: None,
        };
        cli::run(&self.store, &args, &ctx)
    }
}

/// A scripted conversation driven through the real hook handlers.
pub struct Session<'a> {
    pub env: &'a Env,
    pub id: String,
    pub platform: &'static str,
    pub cwd: String,
    calls: AtomicUsize,
}

pub fn context(out: &Option<Value>) -> String {
    out.as_ref()
        .and_then(|o| o["hookSpecificOutput"]["additionalContext"].as_str())
        .unwrap_or("")
        .to_owned()
}

pub fn system_message(out: &Option<Value>) -> String {
    out.as_ref()
        .and_then(|o| o["systemMessage"].as_str())
        .unwrap_or("")
        .to_owned()
}

impl<'a> Session<'a> {
    pub fn in_dir(mut self, cwd: &Path) -> Session<'a> {
        self.cwd = cwd.to_string_lossy().into_owned();
        self
    }

    pub fn hook(&self, name: &str, extra: Value) -> Option<Value> {
        let mut input = json!({ "session_id": self.id, "cwd": self.cwd });
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        run_hook(&self.env.store, name, &input, self.platform).unwrap()
    }

    pub fn state(&self) -> State {
        self.env.store.load_state(&self.id, &Meta::default())
    }

    pub fn start(&self, source: &str) -> Option<Value> {
        self.hook("session-start", json!({ "source": source }))
    }

    pub fn prompt(&self, prompt: &str) -> String {
        context(&self.hook("user-prompt", json!({ "prompt": prompt })))
    }

    fn next_id(&self) -> String {
        format!("{}-call-{}", self.id, self.calls.fetch_add(1, Ordering::SeqCst))
    }

    /// Returns the call id and the injected text.
    pub fn pre(&self, tool: &str, input: Value) -> (String, String) {
        let id = self.next_id();
        let out = self.hook(
            "pre-tool",
            json!({ "tool_name": tool, "tool_input": input, "tool_use_id": id }),
        );
        (id, context(&out))
    }

    pub fn fail(&self, tool: &str, input: Value, error: &str, id: &str) -> String {
        let mut payload = json!({ "tool_name": tool, "tool_input": input, "tool_use_id": id });
        if self.platform == "codex" {
            payload["hook_event_name"] = json!("PostToolUse");
            payload["tool_response"] = json!(error);
        } else {
            payload["hook_event_name"] = json!("PostToolUseFailure");
            payload["error"] = json!(error);
        }
        context(&self.hook("post-tool", payload))
    }

    pub fn succeed(&self, tool: &str, input: Value, response: &str, id: &str) {
        self.hook(
            "post-tool",
            json!({ "hook_event_name": "PostToolUse", "tool_name": tool, "tool_input": input, "tool_use_id": id, "tool_response": response }),
        );
    }

    /// The call is announced, then fails.
    pub fn fail_call(&self, tool: &str, input: Value, error: &str) -> String {
        let (id, _) = self.pre(tool, input.clone());
        self.fail(tool, input, error, &id)
    }

    pub fn stop(&self, message: &str) -> Option<Value> {
        self.hook(
            "stop",
            json!({ "last_assistant_message": message, "stop_hook_active": false }),
        )
    }

    pub fn stop_again(&self, message: &str) -> Option<Value> {
        self.hook(
            "stop",
            json!({ "last_assistant_message": message, "stop_hook_active": true }),
        )
    }

    pub fn save_rule(&self, pattern: &str, rule: &str) -> Option<Value> {
        self.stop(&format!("Adding rule [{pattern}]: \"{rule}\""))
    }

    /// Three edit mismatches; returns what was injected after each.
    pub fn three_edit_failures(&self) -> Vec<String> {
        (1..=3)
            .map(|i| {
                self.fail_call(
                    "Edit",
                    json!({ "file_path": format!("src/a{i}.ts"), "old_string": "x" }),
                    EDIT_ERROR,
                )
            })
            .collect()
    }

    /// The edit rule learned and saved.
    pub fn learn_edit_rule(&self) {
        self.three_edit_failures();
        self.save_rule("p1", EDIT_RULE);
        self.prompt("continue");
    }

    /// One rule that stopped its mistake, plus further failures and a correction.
    pub fn record_history(&self) {
        let pytest = json!({ "command": "pytest -q" });
        let edit = json!({ "file_path": "src/routes.ts", "old_string": "app.get(\"/health\")" });
        let mismatch = "String to replace not found in file src/routes.ts";
        self.prompt("Run the backend tests.");
        for _ in 0..3 {
            self.fail_call("Bash", pytest.clone(), MISSING_MODULE);
        }
        self.save_rule("p1", PYTEST_RULE);
        self.prompt("Now update the routes and run pytest again.");
        self.pre("Bash", json!({ "command": "pytest -q tests" }));
        self.fail_call("Edit", edit.clone(), mismatch);
        self.pre("Read", json!({ "file_path": "src/routes.ts" }));
        self.pre(
            "Edit",
            json!({ "file_path": "src/routes.ts", "old_string": "router.get(\"/health\")" }),
        );
        self.prompt("No, I already told you to keep JSON responses camelCase.");
        self.fail_call("Edit", edit, mismatch);
        self.pre("Bash", json!({ "command": "git status" }));
    }
}
