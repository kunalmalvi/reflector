//! The agent harnesses Reflector runs in. They name events, tools and fields in their own ways and
//! accept different answers. This module turns their hook payloads into the Claude Code shapes the
//! hooks are written against, and turns each answer back.

use std::io;
use std::thread;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::engine::guard::drop_call;
use crate::hooks::run_hook;
use crate::state::{Meta, Store};
use crate::text::{fnv1a_hex, Re};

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
    pub fn deny_to_inject(self) -> bool {
        self.deny_to_inject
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
    let harness = get(platform);
    // A harness with its own protocol is named in the answer's shape only; others keep the name
    // they were given, which the session state records.
    let platform = if platform.is_empty() { harness.name } else { platform };
    let Some((hook, mut input)) = incoming(harness, hook, payload) else {
        return Ok(None);
    };
    if hook == "stop" {
        before_stop(store, harness, &mut input);
    }
    let out = if hook == "pre-invocation" {
        None
    } else {
        run_hook(store, hook, &input, platform)?
    };
    let out = deliver(store, harness, hook, &input, out)?;
    Ok(outgoing(harness, out))
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

// ---------------------------------------------------------------- what the harness sends

fn tool_name(native: &str) -> &str {
    match native {
        "bash" | "shell" | "run_shell_command" | "run_command" | "run_terminal_command" | "execute_bash" => "Bash",
        "powershell" => "PowerShell",
        "read" | "read_file" | "view" | "open" | "open_entire_file" => "Read",
        "edit" | "replace" | "edit_file" | "str_replace" | "search_replace" => "Edit",
        "write" | "write_file" | "create" | "create_file" => "Write",
        "multi_edit" | "multiedit" => "MultiEdit",
        other => other,
    }
}

const ARGUMENTS: &[(&str, &[&str])] = &[
    ("command", &["CommandLine", "cmd"]),
    ("file_path", &["filePath", "path", "Path"]),
    ("old_string", &["oldString", "old_str", "before", "Target", "oldText"]),
    (
        "new_string",
        &["newString", "new_str", "after", "Replacement", "newText"],
    ),
    ("content", &["file_text", "Content"]),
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
        "copilot" => re!(r"<shellId: \S+ completed with exit code (\d+)>\s*$"),
        "antigravity" => re!(r"\ACommand exited with code (\d+)\."),
        "junie" => re!(r"\ACommand finished with exit code (\d+)\."),
        "crush" => re!(r"(?m)^Exit code (\d+)\s*$"),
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
        r"(?m)^(?:</?untrusted_context>|Directory: .*|Signal: .*|Process Group PGID: .*|Execution Error: \(none\)|Exit Code: \d+|Exit code \d+|Command (?:exited|finished) with (?:exit )?code \d+\.?|Command output:|<cwd>.*</cwd>|<shellId: .*>)[ \t\r]*(?:\n|$)"
    );
    let label = re!(r"(?m)^Output(?: \(stdout and stderr combined\))?: ");
    label.replace_all(&report.replace_all(output, ""), "").trim().to_owned()
}

/// The text of a tool result and whether the harness marked it as failed.
fn result_of(harness: Harness, payload: &Value) -> (String, bool) {
    let error = text(payload, "error");
    if !error.trim().is_empty() {
        return (error.to_owned(), true);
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
        input.insert("tool_response".to_owned(), json!({ "success": true }));
        input.remove("error");
    }
}

/// Text Reflector itself put into the conversation, which some harnesses report as a new prompt.
fn own_words(prompt: &str) -> bool {
    let start = prompt.trim_start();
    start.starts_with("[Reflector]") || start.starts_with("Reflector could not save")
}

/// The payload in Claude Code's shape and the hook that should read it.
fn incoming(harness: Harness, hook: &str, payload: &Value) -> Option<(&'static str, Value)> {
    let mut hook = crate::hooks::HOOKS
        .iter()
        .copied()
        .chain(["pre-invocation"])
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
            let mut prompt = prompt.trim();
            // `opencode run` hands over an argument with spaces in quotes.
            if let Some(inner) = prompt.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
                if inner.starts_with('/') {
                    prompt = inner;
                }
            }
            if own_words(prompt) {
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
            let arguments = tool_input(input.get("tool_input").unwrap_or(&Value::Null));
            input.insert("tool_input".to_owned(), arguments);
            if hook == "post-tool" {
                outcome(harness, payload, &mut input);
            }
        }
        _ => {}
    }
    Some((hook, Value::Object(input)))
}

/// Copilot writes its transcript a moment after the turn ends.
fn wait_for_transcript(path: &str) {
    for _ in 0..15 {
        let written = std::fs::read(path).ok().is_some_and(|bytes| {
            let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64 * 1024)..]).into_owned();
            tail.rfind("\"agentStop\"")
                .is_some_and(|stop| tail.rfind("\"user.message\"").is_none_or(|prompt| stop > prompt))
        });
        if written {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn before_stop(store: &Store, harness: Harness, input: &mut Value) {
    if harness.name == "copilot" {
        wait_for_transcript(text(input, "transcript_path"));
    }
    // Goose does not say that it is already continuing because of a Stop hook.
    if harness.name == "goose" {
        let session = text(input, "session_id").to_owned();
        if store.session_exists(&session) {
            let state = store.load_state(&session, &Meta::default());
            input["stop_hook_active"] = json!(state.continued_turn == state.clock.turn);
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
    let always = matches!(harness.name, "claude" | "codex" | "qwen" | "opencode" | "kilo" | "pi");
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
    let (inject, deny) = store.update_state(session, &Meta::default(), |state| {
        if let Some(fresh) = fresh.filter(|_| worth_keeping) {
            if !state.deferred.contains(&fresh) {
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
        if harness.deny_to_inject && hook == "stop" {
            let (commands, rest) = std::mem::take(&mut state.deferred)
                .into_iter()
                .partition::<Vec<_>, _>(|t| t.starts_with(crate::hooks::COMMAND_RAN));
            state.deferred = rest;
            if !commands.is_empty() {
                state.continued_turn = state.clock.turn;
            }
            return (Vec::new(), commands);
        }
        if !(harness.deny_to_inject && hook == "pre-tool") || denied {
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
            drop_call(state);
        }
        (Vec::new(), new)
    })?;

    if !inject.is_empty() {
        out.insert(
            "hookSpecificOutput".to_owned(),
            json!({ "additionalContext": crate::hooks::cap_text(&inject.join("\n\n")) }),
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
            json!({ "permissionDecision": "deny", "permissionDecisionReason": reason }),
        );
    }
    Ok(nonempty(out))
}

/// The answer in the harness's own shape, ready to print.
fn outgoing(harness: Harness, out: Option<Value>) -> Option<String> {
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
        "crush" => {
            if let Some(context) = context {
                put("context", json!(context));
            }
            if let Some(reason) = deny {
                put("decision", json!("deny"));
                put("reason", json!(reason));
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
