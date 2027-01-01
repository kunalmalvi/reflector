//! The agent harnesses Reflector runs in. They name events, tools and fields in their own ways and
//! accept different answers. This module turns their hook payloads into the Claude Code shapes the
//! hooks are written against, and turns each answer back.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::detect::hash_input;
use crate::engine::guard::drop_call;
use crate::hooks::{read_tail, run_hook, turn_from_transcript};
use crate::install::{hooks_installed, Places};
use crate::state::{current_dir, Meta, Store};
use crate::text::{fnv1a_hex, ms_from_iso, redact, Re};

/// What a harness lets a hook do.
#[derive(Debug, Clone, Copy)]
pub struct Harness {
    /// The value of `--platform`.
    pub name: &'static str,
    pub title: &'static str,
    /// Events whose answer can put text in front of the model.
    injects: &'static [&'static str],
    /// A call that cannot be annotated is refused once, with the text as the reason.
    deny_to_inject: bool,
    /// The end of a turn can be held to ask for something.
    pub continues: bool,
    /// Reflector can read every message of a turn, not only the last.
    pub whole_turn: bool,
}

const EVERY_EVENT: &[&str] = &[
    "session-start",
    "user-prompt",
    "pre-tool",
    "post-tool",
    "subagent-start",
];

const fn full(name: &'static str, title: &'static str) -> Harness {
    Harness {
        name,
        title,
        injects: EVERY_EVENT,
        deny_to_inject: false,
        continues: true,
        whole_turn: true,
    }
}

impl Harness {
    /// `/reflector` output cannot be shown when the prompt is sent, so the turn is held to show it.
    pub fn holds_commands(self) -> bool {
        self.continues && !self.injects.contains(&"user-prompt")
    }

    /// Whether the harness can put text in front of the model at this event.
    pub fn can_inject(self, event: &str) -> bool {
        self.injects.contains(&event)
    }

    /// Whether a call that cannot be annotated is refused once to carry the text.
    pub fn refuses_to_inject(self) -> bool {
        self.deny_to_inject
    }

    /// Whether it says that a command ended with exit status 0, which a rule from a fix needs.
    pub fn reports_success(self) -> bool {
        !matches!(self.name, "gemini" | "crush" | "devin" | "droid" | "augment")
    }

    /// Whether hooks are told what the user typed.
    pub fn hears_user(self) -> bool {
        self.name != "crush"
    }

    /// Whether the user sees what a hook says to them.
    pub fn shows_notices(self) -> bool {
        !matches!(
            self.name,
            "antigravity"
                | "opencode"
                | "kilo"
                | "cline"
                | "deepseek"
                | "openclaw"
                | "goose"
                | "crush"
                | "openhands"
                | "hermes"
                | "cursor"
                | "devin"
                | "kiro"
        )
    }

    /// Whether a standing note can reach the model without a tool call being refused to carry it.
    pub fn takes_notes(self) -> bool {
        !self.deny_to_inject || self.injects.contains(&"user-prompt")
    }

    /// Their command files have the agent run `/reflector`, so the prompt hook must not run it too.
    fn agent_runs_commands(self) -> bool {
        matches!(self.name, "cursor" | "augment")
    }
}

pub const ALL: &[Harness] = &[
    full("claude", "Claude Code"),
    full("codex", "Codex CLI"),
    Harness {
        injects: &["session-start", "user-prompt", "post-tool"],
        ..full("gemini", "Gemini CLI")
    },
    Harness {
        // `pre-invocation` runs before every model call, so it also carries what tool hooks cannot.
        injects: &["session-start", "user-prompt", "pre-invocation"],
        ..full("antigravity", "Antigravity CLI")
    },
    full("copilot", "GitHub Copilot CLI"),
    full("qwen", "Qwen Code"),
    Harness {
        injects: &["user-prompt", "pre-tool", "post-tool"],
        whole_turn: false,
        ..full("junie", "JetBrains Junie CLI")
    },
    Harness {
        injects: &[],
        deny_to_inject: true,
        whole_turn: false,
        ..full("goose", "Goose")
    },
    Harness {
        injects: &["pre-tool", "post-tool"],
        continues: false,
        whole_turn: false,
        ..full("crush", "Crush")
    },
    full("opencode", "OpenCode"),
    full("kilo", "Kilo Code"),
    full("pi", "Pi"),
    // Their plugins carry text to the next point the harness accepts it.
    full("openclaw", "OpenClaw"),
    full("cline", "Cline"),
    full("deepseek", "DeepSeek Harness"),
    // Grok Build ignores what hooks print when a session starts and a prompt is sent.
    Harness {
        injects: &["pre-tool", "post-tool"],
        whole_turn: false,
        ..full("grok", "Grok Build")
    },
    // OpenHands reads context only when a prompt is sent; a tool call can only be refused.
    Harness {
        injects: &["user-prompt"],
        deny_to_inject: true,
        ..full("openhands", "OpenHands")
    },
    // Hermes reads context only from `pre_llm_call`. Its `pre_verify` holds a turn that edited files.
    Harness {
        injects: &["user-prompt"],
        deny_to_inject: true,
        ..full("hermes", "Hermes Agent")
    },
    // Cursor takes context when a session starts and after a call.
    Harness {
        injects: &["session-start", "post-tool"],
        ..full("cursor", "Cursor")
    },
    // Devin does not show the model what a hook says before a call.
    Harness {
        injects: &["session-start", "user-prompt", "post-tool"],
        whole_turn: false,
        ..full("devin", "Devin")
    },
    // Kiro cannot either. Its Stop hook gets no reply; the session log has it.
    Harness {
        injects: &["session-start", "user-prompt", "post-tool"],
        ..full("kiro", "Kiro")
    },
    // Augment runs its session, prompt and Stop hooks in the background.
    Harness {
        injects: &["post-tool"],
        continues: false,
        whole_turn: false,
        ..full("augment", "Augment")
    },
    // Its plugin carries text to the next point Amp accepts it.
    full("amp", "Amp"),
    // Factory Droid has no event for a failed call, and none for context before a call.
    Harness {
        injects: &["session-start", "user-prompt", "post-tool"],
        whole_turn: false,
        ..full("droid", "Factory Droid")
    },
];

/// Unknown names behave like Claude Code, whose protocol several harnesses copy.
pub fn get(name: &str) -> Harness {
    ALL.iter()
        .copied()
        .find(|h| h.name == name)
        .unwrap_or_else(|| full("claude", "Claude Code"))
}

/// Runs one hook event and returns what to print.
pub fn run(store: &Store, hook: &str, payload: &Value, platform: &str) -> io::Result<Option<String>> {
    let out = respond(store, hook, payload, platform)?;
    // A Claude Code hook that Cursor runs is one of Cursor's hooks too.
    let answerer = payload.get("cursor_version").map_or(platform, |_| "cursor");
    Ok(out.or_else(|| silence(answerer, hook).map(str::to_owned)))
}

/// What a hook prints when there is nothing to say, or Reflector failed. Cursor blocks a call whose
/// permission hook prints what it cannot read, so it is always answered.
pub fn silence(platform: &str, hook: &str) -> Option<&'static str> {
    (platform == "cursor").then_some(match hook {
        "pre-tool" => r#"{"permission":"allow"}"#,
        "user-prompt" => r#"{"continue":true}"#,
        _ => "{}",
    })
}

fn respond(store: &Store, hook: &str, payload: &Value, platform: &str) -> io::Result<Option<String>> {
    let mut harness = get(platform);
    // A harness with its own protocol is named in the answer's shape only; others keep the name
    // they were given, which the session state records.
    let mut platform = if platform.is_empty() { harness.name } else { platform };
    let set = |name: &str| std::env::var_os(name).is_some();
    let wired = |name: &str| hooks_installed(&Places::from_env(), name);
    // Cursor also runs the hooks of Claude Code plugins, with its own payloads. With its own hooks
    // in place, that second run would record everything twice.
    let cursor = payload.get("cursor_version").is_some();
    let imported = cursor && harness.name == "claude";
    if imported {
        if wired("cursor") {
            return Ok(None);
        }
        harness = get("cursor");
        platform = harness.name;
    } else if !cursor && matches!(harness.name, "claude" | "cursor") && set("GROK_HOOK_EVENT") {
        // Grok Build does the same, and runs Cursor's hooks too.
        if wired("grok") {
            return Ok(None);
        }
        if harness.name == "cursor" {
            harness = get("grok");
            platform = harness.name;
        }
    }
    // Factory Droid and Devin can install Claude Code plugins as well.
    if harness.name == "claude"
        && [("DROID_PLUGIN_ROOT", "droid"), ("DEVIN_PLUGIN_ROOT", "devin")]
            .iter()
            .any(|(var, name)| set(var) && wired(name))
    {
        return Ok(None);
    }
    let Some((hook, mut input)) = incoming(harness, hook, payload) else {
        return Ok(None);
    };
    if hook == "agent-response" {
        if harness.name == "cursor" {
            keep_reply(store, &input)?;
        }
        return Ok(None);
    }
    // A turn that was stopped never reached Stop; its replies are not part of the next one.
    if harness.name == "cursor" && hook == "user-prompt" && store.session_exists(text(&input, "session_id")) {
        store.update_state(text(&input, "session_id"), &Meta::default(), |state| {
            state.replies.clear()
        })?;
    }
    if harness.name == "kiro" && hook == "user-prompt" {
        read_held_turn(store, &input, platform)?;
    }
    if hook == "stop" {
        before_stop(store, harness, &mut input);
    }
    let out = if hook == "pre-invocation" {
        None
    } else {
        run_hook(store, hook, &input, platform)?
    };
    let out = deliver(store, harness, hook, &input, out)?;
    // Cursor reads Claude Code's answers from a Claude Code hook.
    if imported {
        return Ok(out.map(|out| out.to_string()));
    }
    Ok(outgoing(harness, hook, out))
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

// ---------------------------------------------------------------- what the harness sends

fn tool_name(native: &str) -> &str {
    match native {
        "bash"
        | "shell"
        | "run_shell_command"
        | "run_command"
        | "run_terminal_command"
        | "execute_bash"
        | "terminal"
        | "exec"
        | "shell_command"
        | "launch-process"
        | "Shell"
        | "Execute" => "Bash",
        "powershell" | "execute_pwsh" => "PowerShell",
        "read" | "read_file" | "view" | "view_file" | "open" | "open_entire_file" => "Read",
        "edit"
        | "replace"
        | "edit_file"
        | "str_replace"
        | "search_replace"
        | "str-replace-editor"
        | "replace_file_content" => "Edit",
        "write" | "write_file" | "write_to_file" | "create" | "create_file" | "Create" | "fs_write" | "fs_append"
        | "save-file" => "Write",
        "multi_edit" | "multiedit" | "multi_replace_file_content" => "MultiEdit",
        "ApplyPatch" => "apply_patch",
        other => other,
    }
}

const ARGUMENTS: &[(&str, &[&str])] = &[
    ("command", &["CommandLine", "cmd"]),
    (
        "file_path",
        &["filePath", "path", "Path", "target_file", "TargetFile", "AbsolutePath"],
    ),
    (
        "old_string",
        &["oldString", "old_str", "oldStr", "before", "Target", "oldText"],
    ),
    (
        "new_string",
        &["newString", "new_str", "newStr", "after", "Replacement", "newText"],
    ),
    ("content", &["file_text", "Content"]),
    ("patch", &["patchText"]),
];

/// The arguments of a tool call under the names Claude Code uses.
fn tool_input(native: &Value) -> Value {
    let Some(mut map) = native.as_object().cloned() else {
        return native.clone();
    };
    for (name, aliases) in ARGUMENTS {
        if !map.contains_key(*name) {
            if let Some(found) = aliases.iter().find_map(|alias| map.get(*alias).cloned()) {
                map.insert((*name).to_owned(), found);
            }
        }
    }
    Value::Object(map)
}

/// The exit status a harness writes into the text of a shell tool's result.
fn exit_code(harness: Harness, output: &str) -> Option<i64> {
    let marker: &Re = match harness.name {
        "gemini" | "qwen" => re!(r"(?m)^Exit Code: (\d+)\s*$"),
        "copilot" => re!(r"<shellId: \S+ completed with exit code (\d+)>\s*\z"),
        "antigravity" => re!(r"\ACommand exited with code (\d+)\."),
        "junie" => re!(r"\ACommand finished with exit code (\d+)\."),
        "crush" => re!(r"(?m)^Exit code (\d+)\s*$"),
        // Only the closing line: a command may print such a line itself.
        "devin" => re!(r"(?m)^Exit code: (\d+)\s*\z"),
        "kiro" => re!(r"(?m)^Exit Code: (\d+)\s*\z"),
        _ => return None,
    };
    marker
        .captures_all(output)
        .last()
        .and_then(|found| found[1].parse().ok())
}

/// The output without the harness's own report lines, so the same error reads the same each time.
fn clean(output: &str) -> String {
    let report = re!(
        r"(?m)^(?:</?untrusted_context>|Directory: .*|Signal: .*|Process Group PGID: .*|Execution Error: \(none\)|Exit Code: \d+|Exit code:? \d+|Command (?:exited|finished) with (?:exit )?code \d+\.?|Command output:|<cwd>.*</cwd>|<shellId: .*>)[ \t\r]*(?:\n|$)"
    );
    let label = re!(r"(?m)^Output(?: \(stdout and stderr combined\))?: ");
    label.replace_all(&report.replace_all(output, ""), "").trim().to_owned()
}

/// The strings of `[{"type": "text", "text": ...}]`, or the string itself.
fn parts_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// A failed command that printed nothing still needs an error text.
fn or_exit_code(output: String, code: Option<i64>) -> String {
    match code {
        Some(code) if code != 0 && output.trim().is_empty() => format!("Command failed with status {code}"),
        _ => output,
    }
}

/// Grok Build reports a result as `{"type": <tool>, ...}`. One over 128 KiB arrives as a cut string.
fn grok_result(response: &Value) -> (String, bool) {
    match text(response, "type") {
        "Bash" => {
            let code = response.get("exit_code").and_then(Value::as_i64);
            let shown = text(response, "output_for_prompt");
            // The first line is Grok's own `exit: N`.
            let output = match shown.split_once('\n') {
                Some((first, rest)) if first.starts_with("exit: ") => rest,
                _ => shown,
            };
            let failed = code.is_some_and(|c| c != 0) && text(response, "signal") != "backgrounded";
            (or_exit_code(output.to_owned(), code.filter(|_| failed)), failed)
        }
        "SearchReplace" | "ReadFile" => {
            let error = response.as_object().into_iter().flatten().find(|(kind, _)| {
                !matches!(
                    kind.as_str(),
                    "type" | "EditsApplied" | "FileContent" | "ImageContent" | "PdfPageImages"
                )
            });
            match error {
                Some((kind, value)) => (
                    format!(
                        "{kind}: {}",
                        value.as_str().map_or_else(|| value.to_string(), str::to_owned)
                    ),
                    true,
                ),
                None => (String::new(), false),
            }
        }
        _ => (response.as_str().unwrap_or("").to_owned(), false),
    }
}

/// An OpenHands observation: `{"content": [...], "is_error": bool, "exit_code": N}`.
fn openhands_result(response: &Value) -> (String, bool) {
    let code = response.get("exit_code").and_then(Value::as_i64);
    // -1 marks a command that is still running.
    let failed_code = code.filter(|c| *c != 0 && *c != -1);
    let failed = failed_code.is_some() || response.get("is_error") == Some(&Value::Bool(true));
    let output = response.get("content").map(parts_text).unwrap_or_default();
    (or_exit_code(output, failed_code), failed)
}

/// Hermes puts a JSON string in `extra.result` and its own verdict in `extra.status`.
fn hermes_result(extra: &Value) -> (String, bool) {
    let raw = text(extra, "result");
    let result = serde_json::from_str::<Value>(raw).unwrap_or(Value::Null);
    let code = result.get("exit_code").and_then(Value::as_i64).filter(|c| *c != 0);
    let failed = text(extra, "status") == "error" || code.is_some();
    let listed = ["output", "error"]
        .iter()
        .map(|key| text(&result, key))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let output = if result.is_object() && (!listed.is_empty() || code.is_some()) {
        listed
    } else {
        raw.to_owned()
    };
    (or_exit_code(output, code), failed)
}

/// A failed call that said nothing still needs an error text.
fn or_failed(output: String, failed: bool) -> String {
    if failed && output.trim().is_empty() {
        "The tool call failed".to_owned()
    } else {
        output
    }
}

/// Cursor's `tool_output` is a JSON string, `{"output": ..., "exitCode": N}` for a shell command.
fn cursor_result(raw: &Value) -> (String, bool) {
    let result = raw
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| raw.clone());
    let code = result.get("exitCode").and_then(Value::as_i64).filter(|c| *c != 0);
    (or_exit_code(text(&result, "output").to_owned(), code), code.is_some())
}

/// `{"success": bool, "output": ..., "error": ...}`, as Devin and Factory Droid report a result.
fn flagged_result(response: &Value) -> (String, bool) {
    let failed = response.get("success") == Some(&Value::Bool(false));
    let output = response.as_str().unwrap_or_else(|| {
        ["output", "error"]
            .iter()
            .map(|key| text(response, key))
            .find(|s| !s.is_empty())
            .unwrap_or("")
    });
    (or_failed(output.to_owned(), failed), failed)
}

/// Kiro's CLI (from 3.x) sends the text in `tool_response` and says in `tool_response_details`
/// whether the call worked. Its IDE sends only a string; older builds sent one object.
fn kiro_result(payload: &Value) -> (String, bool) {
    let response = payload.get("tool_response").unwrap_or(&Value::Null);
    let said = |value: Option<&Value>| value.and_then(|v| v.get("success")) == Some(&Value::Bool(false));
    let failed = said(Some(response)) || said(payload.get("tool_response_details"));
    let result = if response.is_object() {
        response.get("result")
    } else {
        Some(response)
    };
    let output = match result {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(output)) => output.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                let words = item.as_str().or_else(|| item.get("text").and_then(Value::as_str));
                words.map_or_else(|| item.to_string(), str::to_owned)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(other) => other.to_string(),
    };
    // The heading and the note about its own sandbox say nothing about what failed.
    let report =
        re!(r"(?m)\A[ \t]*Output:[ \t]*\r?\n|^This command failed while running with the OS sandbox enabled\..*$");
    let output = report.split(&output).concat().trim().to_owned();
    (or_failed(output, failed), failed)
}

/// Augment reports a failure in `tool_error`, next to what the tool printed.
fn augment_result(payload: &Value) -> (String, bool) {
    let output = payload.get("tool_output").map(parts_text).unwrap_or_default();
    let error = text(payload, "tool_error");
    if error.trim().is_empty() {
        return (output, false);
    }
    (format!("{output}\n{error}").trim().to_owned(), true)
}

/// The text of a tool result and whether the harness marked it as failed.
fn result_of(harness: Harness, payload: &Value) -> (String, bool) {
    let error = text(payload, "error");
    if !error.trim().is_empty() {
        return (error.to_owned(), true);
    }
    let null = Value::Null;
    match harness.name {
        "grok" => return grok_result(payload.get("tool_response").unwrap_or(&null)),
        "openhands" => return openhands_result(payload.get("tool_response").unwrap_or(&null)),
        "hermes" => return hermes_result(payload.get("extra").unwrap_or(&null)),
        "devin" | "droid" => return flagged_result(payload.get("tool_response").unwrap_or(&null)),
        "kiro" => return kiro_result(payload),
        "augment" => return augment_result(payload),
        "cursor" => {
            let message = text(payload, "error_message");
            if !message.is_empty() {
                return (message.to_owned(), true);
            }
            if let Some(output) = payload.get("tool_output") {
                return cursor_result(output);
            }
        }
        _ => {}
    }
    let response = match harness.name {
        "antigravity" => payload.get("result"),
        "copilot" => payload.get("tool_result"),
        "goose" => payload.get("tool_output"),
        _ => payload.get("tool_response"),
    };
    let Some(mut response) = response.cloned() else {
        return (String::new(), false);
    };
    // Junie sends the object as a JSON string.
    if let Some(parsed) = response
        .as_str()
        .filter(|s| s.starts_with('{'))
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
    {
        response = parsed;
    }
    if let Some(plain) = response.as_str() {
        return (plain.to_owned(), false);
    }
    let output = ["text_result_for_llm", "llmContent", "output"]
        .iter()
        .find_map(|key| response.get(*key).and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();
    let reported = response.pointer("/error/message").and_then(Value::as_str);
    let failed = reported.is_some() || text(&response, "result_type") == "failure";
    (reported.map_or(output, str::to_owned), failed)
}

/// What a harness says about a shell command that it did not mark as failed.
#[derive(Debug, PartialEq)]
enum Stated {
    /// It exited with status 0.
    Zero,
    /// It is still running, was cancelled or was stopped by a signal.
    Unfinished,
    Nothing,
}

/// Reads only the place where the harness itself reports the status. A command can print anything,
/// a status line or JSON holding `exit_code` included, so what it printed is never taken for that.
/// Gemini CLI and Crush report no status for a success, nor do Devin, Droid or Augment as far as
/// their documentation says, so for them nothing printed can stand in for one.
fn stated(harness: Harness, payload: &Value, output: &str) -> Stated {
    use Stated::{Nothing, Unfinished, Zero};
    let null = Value::Null;
    let at = |key: &str| payload.get(key).unwrap_or(&null);
    let parsed = |value: &Value| {
        value
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .unwrap_or_else(|| value.clone())
    };
    let zero = |value: &Value, key: &str| value.get(key).and_then(Value::as_i64) == Some(0);
    let when = |is_zero: bool| if is_zero { Zero } else { Nothing };
    // Harnesses that head or end every finished command with its status.
    let marked = |found: bool| match exit_code(harness, output) {
        Some(0) if found => Zero,
        Some(_) => Nothing,
        None => Unfinished,
    };
    let stopped = || {
        let start = output
            .trim_start()
            .trim_start_matches("<untrusted_context>")
            .trim_start();
        start.starts_with("Command was ") && start.contains("cancelled")
            || re!(r"(?m)^Signal: (?:[1-9]\d*|SIG[A-Z]+)\s*$").is_match(output)
    };
    match harness.name {
        "gemini" if stopped() => Unfinished,
        "qwen" => {
            // The closing lines of a report that starts as Qwen's reports do.
            let closing = re!(
                r"(?s)\ADirectory: .*\nExit Code: 0\nSignal: (?:\(none\)|0)\n(?:Background PIDs: [^\n]*\n)?Process Group PGID: [^\n]*\s*\z"
            );
            if stopped() {
                Unfinished
            } else {
                when(closing.is_match(output))
            }
        }
        "copilot" | "antigravity" | "junie" => marked(true),
        "goose" => {
            let report = at("tool_output");
            let status = report.pointer("/structuredContent/exit_code").and_then(Value::as_i64);
            when(status == Some(0) && report.get("isError") != Some(&Value::Bool(true)))
        }
        "grok" => {
            let response = at("tool_response");
            match text(response, "signal") {
                "" => when(text(response, "type") == "Bash" && zero(response, "exit_code")),
                _ => Unfinished,
            }
        }
        "openhands" => {
            let response = at("tool_response");
            match response.get("exit_code").and_then(Value::as_i64) {
                Some(-1) => Unfinished,
                status => when(status == Some(0) && response.get("is_error") != Some(&Value::Bool(true))),
            }
        }
        "hermes" => {
            let result = parsed(payload.pointer("/extra/result").unwrap_or(&null));
            // A command handed to the background answers with exit code 0 and its process.
            if result.get("session_id").is_some() {
                Unfinished
            } else {
                when(zero(&result, "exit_code"))
            }
        }
        "cursor" => when(zero(&parsed(at("tool_output")), "exitCode")),
        "kiro" => when(
            payload
                .pointer("/tool_response_details/result/exit_code")
                .and_then(Value::as_i64)
                == Some(0),
        ),
        // Reflector's own plugins say what the harness told them.
        "opencode" | "kilo" | "pi" | "openclaw" | "cline" | "deepseek" | "amp" => {
            let response = at("tool_response");
            if response.get("interrupted") == Some(&Value::Bool(true)) {
                Unfinished
            } else {
                when(zero(response, "exit_code"))
            }
        }
        _ => Nothing,
    }
}

/// Fills in `error` or a successful `tool_response`, the two shapes the post-tool hook reads.
fn outcome(harness: Harness, payload: &Value, input: &mut Map<String, Value>) {
    let (output, marked) = result_of(harness, payload);
    let shell = matches!(
        input.get("tool_name").and_then(Value::as_str),
        Some("Bash" | "PowerShell")
    );
    let failed = marked || (shell && exit_code(harness, &output).is_some_and(|code| code != 0));
    if failed {
        let cleaned = clean(&output);
        let error = if cleaned.is_empty() { output } else { cleaned };
        input.insert("hook_event_name".to_owned(), json!("PostToolUseFailure"));
        input.insert("error".to_owned(), json!(error));
    } else {
        input.insert("hook_event_name".to_owned(), json!("PostToolUse"));
        let response = match shell.then(|| stated(harness, payload, &output)) {
            Some(Stated::Zero) => json!({ "success": true, "exit_code": 0 }),
            Some(Stated::Unfinished) => json!({ "success": true, "interrupted": true }),
            _ => json!({ "success": true }),
        };
        input.insert("tool_response".to_owned(), response);
        input.remove("error");
    }
}

/// `opencode run` and `kilo run` hand over a message with spaces in quotation marks, with its own
/// marks escaped. Left so, everything the user says would read as a quotation.
fn run_argument(harness: Harness, prompt: &str) -> Option<String> {
    if !matches!(harness.name, "opencode" | "kilo") {
        return None;
    }
    let inner = prompt.strip_prefix('"')?.strip_suffix('"')?;
    let wrapped = inner.match_indices('"').all(|(i, _)| inner[..i].ends_with('\\'));
    wrapped.then(|| inner.replace("\\\"", "\""))
}

/// Text Reflector itself put into the conversation, which some harnesses report as a new prompt.
fn own_words(prompt: &str) -> bool {
    let start = prompt.trim_start();
    start.starts_with("[Reflector]") || start.starts_with("Reflector could not save")
}

/// OpenHands has one tool for reading and changing files; its `command` says which is meant.
fn openhands_editor(input: &mut Map<String, Value>) {
    let Some(mut arguments) = input.get("tool_input").and_then(Value::as_object).cloned() else {
        return;
    };
    let name = match arguments.remove("command").as_ref().and_then(Value::as_str) {
        Some("view") => "read",
        Some("create") => "write",
        _ => "edit",
    };
    input.insert("tool_name".to_owned(), json!(name));
    input.insert("tool_input".to_owned(), Value::Object(arguments));
}

/// Hermes puts a skill's text where the user's `/reflector list` was. This is what they typed.
fn invoked_skill(prompt: &str) -> Option<String> {
    prompt
        .trim_start()
        .strip_prefix("[IMPORTANT: The user has invoked the \"reflector\" skill")?;
    let instruction = prompt
        .rsplit_once("User instruction: ")
        .map_or("", |(_, rest)| rest.lines().next().unwrap_or(""));
    Some(format!("/reflector {instruction}").trim_end().to_owned())
}

/// What Hermes' agent said since the user last spoke, oldest first.
fn hermes_turn(extra: &Value) -> Vec<String> {
    let mut said = Vec::new();
    let history = extra.get("conversation_history").and_then(Value::as_array);
    for message in history.into_iter().flatten().rev() {
        let words = message.get("content").map(parts_text).unwrap_or_default();
        match text(message, "role") {
            "assistant" if !words.is_empty() => said.push(words),
            // Reflector's own request to continue arrives as a user message.
            "user" if !own_words(&words) => break,
            _ => {}
        }
    }
    said.reverse();
    said
}

/// Where the OpenHands CLI saves the events of a conversation.
fn openhands_events(session: &str) -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let conversations = var("OPENHANDS_CONVERSATIONS_DIR").or_else(|| {
        var("OPENHANDS_PERSISTENCE_DIR")
            .or_else(|| var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| h.join(".openhands")))
            .map(|dir| dir.join("conversations"))
    })?;
    // The directory is the conversation id without its dashes.
    let id: String = session.chars().filter(char::is_ascii_alphanumeric).collect();
    (!id.is_empty()).then(|| conversations.join(id).join("events"))
}

/// What the agent said in this turn, oldest first. The Stop payload of OpenHands has none of it.
fn openhands_turn(session: &str) -> Vec<String> {
    let Some(entries) = openhands_events(session).and_then(|dir| fs::read_dir(dir).ok()) else {
        return Vec::new();
    };
    // `event-00012-<id>.json`: the names sort in the order of the conversation.
    let mut files: Vec<PathBuf> = entries.filter_map(|e| Some(e.ok()?.path())).collect();
    files.sort();
    let mut said = Vec::new();
    for file in files.iter().rev() {
        let Some(event) = fs::read_to_string(file)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        else {
            continue;
        };
        let message = event
            .pointer("/llm_message/content")
            .map(parts_text)
            .unwrap_or_default();
        match (text(&event, "kind"), text(&event, "source")) {
            ("MessageEvent", "agent") => said.push(message),
            ("MessageEvent", "user") => break,
            // An earlier Stop has read what comes before its own feedback.
            ("MessageEvent", _) if message.starts_with("[Stop hook feedback]") => break,
            ("ActionEvent", "agent") => {
                if text(&event, "tool_name") == "finish" {
                    let closing = event.pointer("/action/message").and_then(Value::as_str);
                    said.extend(closing.map(str::to_owned));
                }
                said.extend(event.get("thought").map(parts_text));
            }
            _ => {}
        }
    }
    said.retain(|s| !s.trim().is_empty());
    said.reverse();
    said
}

/// The longest part of a reply that is kept.
const MAX_REPLY: usize = 9000;

/// Keeps what Cursor's `afterAgentResponse` reports, for the end of the turn.
fn keep_reply(store: &Store, input: &Value) -> io::Result<()> {
    let session = text(input, "session_id");
    let reply = text(input, "text");
    if reply.trim().is_empty() || !store.session_exists(session) {
        return Ok(());
    }
    // A rule line comes at the end of a long reply.
    let skipped = reply.chars().count().saturating_sub(MAX_REPLY);
    let reply = redact(&reply.chars().skip(skipped).collect::<String>());
    store.update_state(session, &Meta::default(), |state| {
        state.replies.push(reply);
        let excess = state.replies.len().saturating_sub(12);
        state.replies.drain(..excess);
    })
}

/// What Cursor's agent said in this turn, oldest first: the transcript, then any reply it lacks.
fn cursor_turn(store: &Store, session: &str, transcript: &str) -> Vec<String> {
    let mut said = turn_from_transcript(transcript, false);
    if store.session_exists(session) {
        let kept = store.update_state(session, &Meta::default(), |state| std::mem::take(&mut state.replies));
        for reply in kept.unwrap_or_default() {
            if !said.iter().any(|s| redact(s).trim() == reply.trim()) {
                said.push(reply);
            }
        }
    }
    said
}

/// What Kiro's agent said in this turn, oldest first, from the log it keeps in
/// `~/.kiro/sessions/<project>/<session>/messages.jsonl`.
fn kiro_turn(session: &str) -> Vec<String> {
    // The id names a directory.
    let plain = session.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if session.is_empty() || session.starts_with('.') || !plain {
        return Vec::new();
    }
    let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) else {
        return Vec::new();
    };
    let log = fs::read_dir(PathBuf::from(home).join(".kiro").join("sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|project| project.path().join(session).join("messages.jsonl"))
        .find(|log| log.is_file());
    let Some(log) = log else {
        return Vec::new();
    };
    // Kiro can run Stop a moment before the reply reaches its log: wait until the turn ends with
    // words and nothing more is being written.
    const LONGEST: Duration = Duration::from_millis(1500);
    let started = Instant::now();
    let mut before = None;
    loop {
        let size = fs::metadata(&log).map_or(0, |m| m.len());
        let (said, answered) = kiro_said(&read_tail(&log).unwrap_or_default());
        if (answered && before == Some(size)) || started.elapsed() >= LONGEST {
            return said;
        }
        before = Some(size);
        thread::sleep(Duration::from_millis(50));
    }
}

/// The words of the newest turn in a Kiro log, and whether they are the last thing in it.
fn kiro_said(tail: &str) -> (Vec<String>, bool) {
    let mut said = Vec::new();
    let mut answered = None;
    for line in tail.lines().rev() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(payload) = entry.get("payload") else {
            continue;
        };
        match (text(payload, "type"), text(payload, "operationType")) {
            ("turn_start", _) => break,
            ("assistant", "Say") => {
                answered.get_or_insert(true);
                said.extend(payload.get("content").map(parts_text));
            }
            ("user" | "agent_note" | "tool_call" | "tool_result", _) => {
                answered.get_or_insert(false);
            }
            _ => {}
        }
    }
    said.retain(|s| !s.trim().is_empty());
    said.reverse();
    (said, answered == Some(true))
}

/// The payload in Claude Code's shape and the hook that should read it.
fn incoming(harness: Harness, hook: &str, payload: &Value) -> Option<(&'static str, Value)> {
    let mut hook = crate::hooks::HOOKS
        .iter()
        .copied()
        .chain(["pre-invocation", "agent-response"])
        .find(|name| *name == hook)?;
    if matches!(harness.name, "claude" | "codex") {
        return Some((hook, payload.clone()));
    }
    let mut input = payload.as_object()?.clone();
    let set = |input: &mut Map<String, Value>, key: &str, value: &str| {
        if !value.is_empty() {
            input.insert(key.to_owned(), json!(value));
        }
    };

    if text(payload, "session_id").is_empty() {
        set(&mut input, "session_id", text(payload, "sessionId"));
    }
    match harness.name {
        "junie" => set(&mut input, "cwd", text(payload, "project_path")),
        "goose" => {
            set(&mut input, "cwd", text(payload, "working_dir"));
            set(&mut input, "prompt", text(payload, "message"));
            set(&mut input, "tool_use_id", text(payload, "tool_call_id"));
        }
        "gemini" => set(&mut input, "last_assistant_message", text(payload, "prompt_response")),
        "cursor" | "augment" => {
            set(&mut input, "session_id", text(payload, "conversation_id"));
            if let Some(root) = payload.pointer("/workspace_roots/0").and_then(Value::as_str) {
                set(&mut input, "cwd", root);
            }
            if harness.name == "augment" {
                set(&mut input, "prompt", text(payload, "user_prompt"));
                if let Some(reply) = payload.pointer("/conversation/agentTextResponse") {
                    set(&mut input, "last_assistant_message", reply.as_str().unwrap_or(""));
                }
            } else {
                match hook {
                    "stop" => {
                        // Nothing follows a turn that the user stopped or that failed.
                        if !matches!(text(payload, "status"), "" | "completed") {
                            return None;
                        }
                        if payload.get("loop_count").and_then(Value::as_i64).is_some_and(|n| n > 0) {
                            input.insert("stop_hook_active".to_owned(), json!(true));
                        }
                    }
                    "subagent-stop" => set(&mut input, "last_assistant_message", text(payload, "summary")),
                    // A refused call is a decision, Reflector's own refusals included.
                    "post-tool" if text(payload, "failure_type") == "permission_denied" => return None,
                    _ => {}
                }
            }
        }
        // Devin's payloads name no directory; its hooks get one in the environment.
        "devin" if text(payload, "cwd").is_empty() => {
            let project = std::env::var("DEVIN_PROJECT_DIR").ok().filter(|d| !d.is_empty());
            set(&mut input, "cwd", &project.unwrap_or_else(current_dir));
        }
        // Some builds of the Kiro IDE send an empty prompt and set this instead.
        "kiro" if hook == "user-prompt" && text(payload, "prompt").is_empty() => {
            set(&mut input, "prompt", &std::env::var("USER_PROMPT").unwrap_or_default());
        }
        "grok" => {
            // Stop also fires as the session closes, when there is no turn to act on.
            if hook == "stop" && !matches!(text(payload, "reason"), "" | "end_turn") {
                return None;
            }
            set(
                &mut input,
                "last_assistant_message",
                text(payload, "lastAssistantMessage"),
            );
            input.insert(
                "stop_hook_active".to_owned(),
                json!(payload.get("stopHookActive") == Some(&Value::Bool(true))),
            );
            // Set only inside a subagent, which has a session of its own.
            set(&mut input, "agent_id", text(payload, "subagentType"));
            // The transcript is a log of editor protocol updates, which Reflector does not read.
            input.remove("transcript_path");
            if text(payload, "source") == "load" {
                set(&mut input, "source", "resume");
            }
        }
        "openhands" => {
            set(&mut input, "cwd", text(payload, "working_dir"));
            set(&mut input, "prompt", text(payload, "message"));
            if matches!(hook, "pre-tool" | "post-tool") {
                match text(payload, "tool_name") {
                    // Neither does anything, and refusing `finish` would only delay the answer.
                    "finish" | "think" => return None,
                    "file_editor" => openhands_editor(&mut input),
                    _ => {}
                }
            }
        }
        "hermes" => {
            let null = Value::Null;
            let extra = payload.get("extra").unwrap_or(&null);
            if text(extra, "platform") == "subagent" {
                set(&mut input, "agent_id", text(payload, "session_id"));
            }
            set(&mut input, "tool_use_id", text(extra, "tool_call_id"));
            match hook {
                "user-prompt" => {
                    let prompt = extra.get("user_message").map(parts_text).unwrap_or_default();
                    set(&mut input, "prompt", &invoked_skill(&prompt).unwrap_or(prompt));
                }
                // A refused call, Reflector's own refusals included, is reported here too.
                "post-tool" if text(extra, "status") == "blocked" => return None,
                "stop" if text(payload, "hook_event_name") == "post_llm_call" => {
                    // The turn is over: save its rules, but ask for nothing.
                    input.insert("turn_messages".to_owned(), json!(hermes_turn(extra)));
                    input.insert("stop_hook_active".to_owned(), json!(true));
                }
                "stop" => set(&mut input, "last_assistant_message", text(extra, "final_response")),
                _ => {}
            }
            if text(payload, "tool_name") == "patch" {
                set(&mut input, "tool_name", "edit");
            }
        }
        "antigravity" => {
            let conversation = text(payload, "conversationId");
            let root = text(payload, "rootConversationId");
            let root = if root.is_empty() { conversation } else { root };
            set(&mut input, "session_id", root);
            if let Some(workspace) = payload.pointer("/workspacePaths/0").and_then(Value::as_str) {
                set(&mut input, "cwd", workspace);
            }
            set(&mut input, "transcript_path", text(payload, "transcriptPath"));
            set(&mut input, "prompt", text(payload, "lastUserInput"));
            input.insert(
                "stop_hook_active".to_owned(),
                json!(payload.get("continuationActive") == Some(&Value::Bool(true))),
            );
            if conversation != root {
                // A subagent shares its parent's session.
                set(&mut input, "agent_id", conversation);
                hook = match hook {
                    "session-start" => "subagent-start",
                    "stop" => "subagent-stop",
                    "pre-invocation" => return None,
                    other => other,
                };
                set(&mut input, "agent_transcript_path", text(payload, "transcriptPath"));
            }
            if hook == "pre-invocation" && payload.get("invocationNum").and_then(Value::as_i64) == Some(0) {
                hook = "user-prompt";
            }
            if let Some(call) = payload.get("toolCall") {
                set(&mut input, "tool_name", text(call, "name"));
                input.insert("tool_input".to_owned(), call.get("args").cloned().unwrap_or_default());
                let step = payload.get("stepIdx").and_then(Value::as_i64).unwrap_or(0);
                set(&mut input, "tool_use_id", &format!("{}-{step}", text(call, "id")));
            }
        }
        _ => {}
    }

    match hook {
        "session-start" => {
            if matches!(text(payload, "source"), "" | "new") {
                set(&mut input, "source", "startup");
            }
        }
        "user-prompt" => {
            let added = re!(r"(?s)<hook_context>.*?</hook_context>");
            let prompt = added.replace_all(input.get("prompt").and_then(Value::as_str).unwrap_or(""), "");
            let prompt = prompt.trim();
            let unwrapped = run_argument(harness, prompt);
            let prompt = unwrapped.as_deref().unwrap_or(prompt);
            if own_words(prompt) {
                return None;
            }
            // Counting it as a turn would ask again for rules the command may be about to settle.
            if harness.agent_runs_commands() && re!(r"(?i)^[/$]reflector(?-u:\b)").is_match(prompt) {
                return None;
            }
            input.insert("prompt".to_owned(), json!(prompt));
        }
        "pre-tool" | "post-tool" => {
            // Junie ends a turn with a tool call that is not one.
            let native = input.get("tool_name").and_then(Value::as_str).unwrap_or("").to_owned();
            if harness.name == "junie" && native == "submit" {
                return None;
            }
            input.insert("tool_name".to_owned(), json!(tool_name(&native)));
            let mut arguments = tool_input(input.get("tool_input").unwrap_or(&Value::Null));
            // Kiro's write tools call the new content `text`.
            if harness.name == "kiro" && native.starts_with("fs_") {
                if let Some(map) = arguments.as_object_mut() {
                    if let Some(content) = map.get("text").cloned() {
                        map.entry("content").or_insert(content);
                    }
                }
            }
            input.insert("tool_input".to_owned(), arguments);
            if hook == "post-tool" {
                outcome(harness, payload, &mut input);
            }
        }
        _ => {}
    }
    Some((hook, Value::Object(input)))
}

/// Kiro runs Stop once in a turn. What its agent answered when Reflector held the turn is read when
/// the next message is sent.
fn read_held_turn(store: &Store, input: &Value, platform: &str) -> io::Result<()> {
    let session = text(input, "session_id");
    if !store.session_exists(session) {
        return Ok(());
    }
    let state = store.load_state(session, &Meta::default());
    if state.continued_turn != state.clock.turn {
        return Ok(());
    }
    let said = kiro_turn(session);
    if said.is_empty() {
        return Ok(());
    }
    let mut stop = input.clone();
    stop["turn_messages"] = json!(said);
    stop["stop_hook_active"] = json!(true);
    run_hook(store, "stop", &stop, platform)?;
    store.update_state(session, &Meta::default(), |state| state.continued_turn = -1)
}

/// Copilot writes its transcript a moment after the turn ends: the file may not exist yet, or may
/// still end with the turn before. `ended` is when this turn's Stop began, in milliseconds.
fn wait_for_transcript(path: &str, ended: Option<i64>) {
    const LONGEST: Duration = Duration::from_millis(1500);
    const TAIL: u64 = 64 * 1024;
    if !Path::new(path).parent().is_some_and(Path::is_dir) {
        return;
    }
    let started = Instant::now();
    let mut read_at = None;
    loop {
        if let Ok(mut file) = fs::File::open(path) {
            let Ok(size) = file.metadata().map(|m| m.len()) else {
                return;
            };
            // Read again only when the file has grown.
            if read_at != Some(size) {
                read_at = Some(size);
                let mut bytes = Vec::new();
                if file.seek(SeekFrom::Start(size.saturating_sub(TAIL))).is_err()
                    || file.take(TAIL).read_to_end(&mut bytes).is_err()
                {
                    return;
                }
                if turn_written(&String::from_utf8_lossy(&bytes), ended) {
                    return;
                }
            }
        }
        if started.elapsed() >= LONGEST {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Whether the transcript already holds the Stop of this turn.
fn turn_written(tail: &str, ended: Option<i64>) -> bool {
    let Some(stop) = tail.rfind("\"agentStop\"") else {
        return false;
    };
    if tail.rfind("\"user.message\"").is_some_and(|prompt| prompt > stop) {
        return false;
    }
    let Some(ended) = ended else { return true };
    // The Stop of the turn before looks the same: only its time tells them apart.
    let line = &tail[tail[..stop].rfind('\n').map_or(0, |i| i + 1)..];
    let line = line.lines().next().unwrap_or("");
    let written = serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|entry| entry.get("timestamp").and_then(Value::as_str).and_then(ms_from_iso));
    written.is_none_or(|at| at + 20 >= ended)
}

fn before_stop(store: &Store, harness: Harness, input: &mut Value) {
    // Without a session there is nothing the transcript could add to.
    if harness.name == "copilot" && store.session_exists(text(input, "session_id")) {
        let ended = input
            .get("timestamp")
            .and_then(|at| at.as_i64().or_else(|| ms_from_iso(at.as_str()?)));
        wait_for_transcript(text(input, "transcript_path"), ended);
    }
    if harness.name == "openhands" {
        let said = openhands_turn(text(input, "session_id"));
        input["turn_messages"] = json!(said);
    }
    // These do not say that they are already continuing because of a Stop hook. Cursor counts its
    // follow-ups, but its CLI may not report the prompts that would start the count again.
    let after_turn = harness.name == "hermes" && input.get("stop_hook_active").is_some();
    if matches!(harness.name, "goose" | "openhands" | "hermes" | "cursor" | "kiro") && !after_turn {
        let session = text(input, "session_id").to_owned();
        if store.session_exists(&session) {
            let state = store.load_state(&session, &Meta::default());
            if state.continued_turn == state.clock.turn {
                input["stop_hook_active"] = json!(true);
            }
        }
    }
    // Cursor and Kiro hand Stop no reply, and Droid only names a transcript.
    if matches!(harness.name, "cursor" | "kiro" | "droid") {
        let session = text(input, "session_id");
        let transcript = text(input, "transcript_path");
        let said = match harness.name {
            "cursor" => cursor_turn(store, session, transcript),
            "kiro" => kiro_turn(session),
            _ => turn_from_transcript(transcript, false),
        };
        // Nothing is asked for where the answer could not be read.
        if said.is_empty() {
            input["stop_hook_active"] = json!(true);
        }
        if harness.name != "droid" {
            input["turn_messages"] = json!(said);
        }
    }
}

// ---------------------------------------------------------------- what the harness is told

/// Moves text to an event at which the harness can show it to the model.
fn deliver(
    store: &Store,
    harness: Harness,
    hook: &str,
    input: &Value,
    out: Option<Value>,
) -> io::Result<Option<Value>> {
    let session = text(input, "session_id");
    let mut out = out.and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let nonempty = |out: Map<String, Value>| (!out.is_empty()).then_some(Value::Object(out));
    let always = matches!(
        harness.name,
        "claude" | "codex" | "qwen" | "opencode" | "kilo" | "pi" | "openclaw" | "cline" | "deepseek" | "amp"
    );
    if always || !store.session_exists(session) {
        return Ok(nonempty(out));
    }
    let fresh = out
        .get("hookSpecificOutput")
        .and_then(|o| o.get("additionalContext"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    if fresh.is_some() {
        out.remove("hookSpecificOutput");
    }
    let denied = out.contains_key("hookSpecificOutput");
    let holds_stop = harness.continues && hook == "stop" && out.get("decision").is_some();

    // Where only a refused call can carry text, advice after a failure is not worth one. Rule
    // requests reach such a harness when the turn ends.
    let worth_keeping = !harness.deny_to_inject || hook != "post-tool";
    let call = (harness.deny_to_inject && hook == "pre-tool").then(|| {
        let arguments = input.get("tool_input").unwrap_or(&Value::Null);
        hash_input(text(input, "tool_name"), arguments)
    });
    let (inject, deny) = store.update_state(session, &Meta::default(), |state| {
        // This exact call was refused and is being made again, as asked. It is not refused a second
        // time just to say something: what is waiting stays for another call.
        let again = call
            .as_ref()
            .and_then(|call| state.refused_calls.iter().position(|refused| refused == call))
            .map(|i| state.refused_calls.remove(i))
            .is_some();
        if let Some(fresh) = fresh.filter(|_| worth_keeping) {
            if again {
                // It is about this call, which the refusal has spoken for.
                state.delivered.push(fnv1a_hex(&fresh));
            } else if !state.deferred.contains(&fresh) {
                state.deferred.push(fresh);
            }
        }
        if holds_stop {
            state.continued_turn = state.clock.turn;
        }
        if harness.injects.contains(&hook) {
            return (std::mem::take(&mut state.deferred), Vec::new());
        }
        // A command's output cannot wait for a tool call: hold the turn open to show it.
        if harness.holds_commands() && hook == "stop" {
            let (commands, rest) = std::mem::take(&mut state.deferred)
                .into_iter()
                .partition::<Vec<_>, _>(|t| t.starts_with(crate::hooks::COMMAND_RAN));
            state.deferred = rest;
            if !commands.is_empty() {
                state.continued_turn = state.clock.turn;
            }
            return (Vec::new(), commands);
        }
        let Some(call) = &call else {
            return (Vec::new(), Vec::new());
        };
        // Preflight refused it.
        if denied {
            state.refused_calls.push(call.clone());
        }
        if denied || again {
            return (Vec::new(), Vec::new());
        }
        // Once each, so that the call made again goes through.
        let waiting = std::mem::take(&mut state.deferred);
        let new: Vec<String> = waiting
            .into_iter()
            .filter(|t| !state.delivered.contains(&fnv1a_hex(t)))
            .collect();
        if !new.is_empty() {
            state.delivered.extend(new.iter().map(|t| fnv1a_hex(t)));
            state.refused_calls.push(call.clone());
            drop_call(state);
        }
        (Vec::new(), new)
    })?;

    if !inject.is_empty() {
        out.insert(
            "hookSpecificOutput".to_owned(),
            json!({
                "hookEventName": event_name(hook),
                "additionalContext": crate::hooks::cap_text(&inject.join("\n\n")),
            }),
        );
    }
    if !deny.is_empty() && hook == "stop" {
        out.insert("decision".to_owned(), json!("block"));
        out.insert("reason".to_owned(), json!(crate::hooks::cap_text(&deny.join("\n\n"))));
    } else if !deny.is_empty() {
        let reason = format!(
            "{}\n\nThen make the call again, following this.",
            crate::hooks::cap_text(&deny.join("\n\n"))
        );
        out.insert(
            "hookSpecificOutput".to_owned(),
            json!({ "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason }),
        );
    }
    Ok(nonempty(out))
}

/// The Claude Code name of a hook's event.
fn event_name(hook: &str) -> &str {
    match hook {
        "session-start" => "SessionStart",
        "user-prompt" => "UserPromptSubmit",
        "pre-tool" => "PreToolUse",
        "post-tool" => "PostToolUse",
        "stop" => "Stop",
        other => other,
    }
}

/// The reason a call is refused, for a harness that takes a refusal from the exit status and not
/// from the answer: Kiro blocks a call when its hook fails, and shows the agent what it wrote to
/// standard error.
pub fn refusal(platform: &str, hook: &str, out: &str) -> Option<String> {
    if platform != "kiro" || hook != "pre-tool" {
        return None;
    }
    let out: Value = serde_json::from_str(out).ok()?;
    let specific = out.get("hookSpecificOutput")?;
    (specific.get("permissionDecision")?.as_str()? == "deny")
        .then(|| specific.get("permissionDecisionReason")?.as_str().map(str::to_owned))
        .flatten()
}

/// The answer in the harness's own shape, ready to print.
fn outgoing(harness: Harness, hook: &str, out: Option<Value>) -> Option<String> {
    let out = out?;
    let specific = |key: &str| {
        out.get("hookSpecificOutput")
            .and_then(|o| o.get(key))
            .and_then(Value::as_str)
    };
    let context = specific("additionalContext");
    let deny = specific("permissionDecisionReason").filter(|_| specific("permissionDecision") == Some("deny"));
    let block = out
        .get("reason")
        .and_then(Value::as_str)
        .filter(|_| harness.continues && text(&out, "decision") == "block");
    let message = out.get("systemMessage").and_then(Value::as_str);

    let mut reply = Map::new();
    let mut put = |key: &str, value: Value| {
        reply.insert(key.to_owned(), value);
    };
    match harness.name {
        "gemini" => {
            if let Some(context) = context {
                put("hookSpecificOutput", json!({ "additionalContext": context }));
            }
            if let Some(reason) = deny.or(block) {
                put("decision", json!("deny"));
                put("reason", json!(reason));
            }
            if let Some(message) = message {
                put("systemMessage", json!(message));
            }
        }
        // Unknown keys make Antigravity discard the whole answer.
        "antigravity" => {
            if let Some(context) = context {
                put(
                    "injectSteps",
                    json!([{ "systemMessage": { "systemMessage": context } }]),
                );
            } else if let Some(reason) = deny {
                put("decision", json!("deny"));
                put("reason", json!(reason));
            } else if let Some(reason) = block {
                put("decision", json!("continue"));
                put("reason", json!(reason));
            }
        }
        "copilot" => {
            if let Some(context) = context {
                put("additionalContext", json!(context));
            }
            if let Some(reason) = deny {
                put("permissionDecision", json!("deny"));
                put("permissionDecisionReason", json!(reason));
            }
            if let Some(reason) = block {
                put("decision", json!("block"));
                put("reason", json!(reason));
            }
        }
        "goose" => {
            if let Some(reason) = deny.or(block) {
                put("decision", json!("block"));
                put("reason", json!(reason));
            }
        }
        // Grok Build reads Claude Code's shape, so it takes the default below.
        "openhands" => {
            if let Some(context) = context {
                put("additionalContext", json!(context));
            }
            if let Some(reason) = deny.or(block) {
                put("decision", json!("deny"));
                put("reason", json!(reason));
            }
        }
        "hermes" => {
            if let Some(context) = context {
                put("context", json!(context));
            }
            if let Some(reason) = deny.or(block) {
                put("decision", json!("block"));
                put("reason", json!(reason));
            }
        }
        "crush" => {
            if let Some(context) = context {
                put("context", json!(context));
            }
            if let Some(reason) = deny {
                put("decision", json!("deny"));
                put("reason", json!(reason));
            }
        }
        // A permission hook's answer must always carry its verdict.
        "cursor" => {
            if let Some(context) = context {
                put("additional_context", json!(context));
            }
            if hook == "pre-tool" {
                put("permission", json!(if deny.is_some() { "deny" } else { "allow" }));
            }
            if hook == "user-prompt" {
                put("continue", json!(true));
            }
            // Its models have been seen to read only one of the two.
            if let Some(reason) = deny {
                put("user_message", json!(reason));
                put("agent_message", json!(reason));
            }
            if let Some(reason) = block {
                put("followup_message", json!(reason));
            }
        }
        // These two events take plain text; JSON would reach the model as it is.
        "kiro" if matches!(hook, "session-start" | "user-prompt") => return context.map(str::to_owned),
        "devin" => {
            if context.is_some() {
                put("hookSpecificOutput", out["hookSpecificOutput"].clone());
            }
            if let Some(reason) = deny.or(block) {
                put("decision", json!("block"));
                put("reason", json!(reason));
            }
        }
        "kiro" => {
            if let Some(specific) = out.get("hookSpecificOutput") {
                put("hookSpecificOutput", specific.clone());
            }
            if let Some(reason) = block {
                put("decision", json!("block"));
                put("reason", json!(reason));
            }
        }
        // Its Stop hook runs in the background and cannot hold the turn.
        "augment" => {
            if let Some(specific) = out.get("hookSpecificOutput") {
                put("hookSpecificOutput", specific.clone());
            }
            if let Some(message) = message {
                put("systemMessage", json!(message));
            }
        }
        _ => return Some(out.to_string()),
    }
    let answer = (!reply.is_empty()).then(|| Value::Object(reply).to_string());
    match message.filter(|_| harness.name == "copilot") {
        // Copilot shows progress lines that precede the answer.
        Some(message) => {
            let progress = json!({ "type": "progress", "message": message }).to_string();
            Some(answer.map_or(progress.clone(), |a| format!("{progress}\n{a}")))
        }
        None => answer,
    }
}
