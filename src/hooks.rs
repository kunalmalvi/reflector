//! Hook handlers. Each takes the parsed stdin payload and returns the
//! JSON object to print, or nothing. A broken Reflector must never block the agent, so the binary
//! swallows errors from here.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::cli;
use crate::detect::{
    asks_now, call_targets, detect_acknowledgement, detect_correction, detect_tool_failure, hash_input,
    instruction_part, is_report, is_typed, lasting, leaves_unchanged, on_one_line, only_reads, ordered, start_dir,
    summarize_call, Detection,
};
use crate::engine::guard::{
    check_thrash, confirm_attempts, drop_call, end_turn, forget_failures, is_about, key_of, mark_call_failed,
    note_call, note_change, note_file_read, note_shell_read, preflight_check, stale_edit_guard, Announced,
};
use crate::engine::messages::{
    build_revision_request, build_rule_request, build_warning, parse_agent_reply, rules_block, rules_hash, Reply,
    CORRECTION_NOTE,
};
use crate::engine::quoted::{narrower, save_quoted};
use crate::engine::{
    active_rules, add_rule, dismiss_pattern, keep_words, learn_from_fixes, mark_injected, may_reword,
    normalize_file_key, note_applied, pattern_index, pending_patterns, propose_revision, ran_in, record_mistake,
    retired_note, revise_rule, rule_index, rules_for_tool_call, rules_relevant_to_prompt, write_plain_rules, Event,
    RuleSource,
};
use crate::memory::{load_into_session, load_memory, sends_elsewhere, sync_session};
use crate::rules::{hard_to_undo, live, parse_rule, validate_rule, words_of};
use crate::state::{
    Config, Enforce, FailedCall, MemoryMode, Meta, MistakeType, Mode, Pattern, PatternStatus, Rule, RuleStatus, Source,
    State, Store,
};
use crate::text::{one_line, plural, redact, redact_start, split_args, take_chars, truncate};

/// The note shown to the user for rules learned from fixes.
fn announce(learned: &[String]) -> Map<String, Value> {
    let mut out = Map::new();
    if !learned.is_empty() {
        let message = format!("Reflector: {}", learned.join(" | "));
        out.insert("systemMessage".to_owned(), Value::String(message));
    }
    out
}

const FULL_REFRESH_TURNS: i64 = 20;
/// Claude Code caps injected context at 10,000 characters; stay well under it.
const MAX_CONTEXT: usize = 9000;

/// How the answer to a `/reflector` prompt starts.
pub const COMMAND_RAN: &str = "[Reflector] The user ran a Reflector command";

pub const HOOKS: &[&str] = &[
    "session-start",
    "user-prompt",
    "pre-tool",
    "post-tool",
    "stop",
    "subagent-start",
    "subagent-stop",
    "session-end",
];

struct Hook<'a> {
    store: &'a Store,
    input: &'a Value,
    session_id: String,
    cwd: String,
    platform: &'a str,
}

impl Hook<'_> {
    fn text(&self, key: &str) -> &str {
        self.input.get(key).and_then(Value::as_str).unwrap_or("")
    }

    fn meta(&self) -> Meta {
        Meta::new(&self.cwd, self.platform)
    }

    fn exists(&self) -> bool {
        self.store.session_exists(&self.session_id)
    }

    fn update<T>(&self, work: impl FnOnce(&mut State) -> T) -> io::Result<T> {
        self.store.update_state(&self.session_id, &self.meta(), work)
    }

    fn load(&self) -> State {
        self.store.load_state(&self.session_id, &Meta::default())
    }

    fn settings(&self, state: &State) -> Config {
        self.store.load_config().for_session(state)
    }

    /// Hooks fired inside a subagent carry `agent_id`. Its "prompts" come from the parent agent,
    /// not the user, so they are never treated as corrections.
    fn is_subagent(&self) -> bool {
        !self.text("agent_id").is_empty()
    }
}

/// Whether the model is to be told how to record a correction the user makes.
fn listens(platform: &str, cfg: &Config) -> bool {
    cfg.mode != Mode::Off && cfg.smart && cfg.tracks(MistakeType::Recall) && crate::harness::get(platform).takes_notes()
}

pub fn cap_text(text: &str) -> String {
    if text.chars().count() <= MAX_CONTEXT {
        return text.to_owned();
    }
    format!(
        "{}\n[Reflector] (truncated; run /reflector status for the rest)",
        take_chars(text, MAX_CONTEXT - 80)
    )
}

fn context(event: &str, text: &str, mut extra: Map<String, Value>) -> Option<Value> {
    if !text.is_empty() {
        extra.insert(
            "hookSpecificOutput".to_owned(),
            json!({ "hookEventName": event, "additionalContext": cap_text(text) }),
        );
    }
    (!extra.is_empty()).then_some(Value::Object(extra))
}

// ---------------------------------------------------------------- SessionStart

fn session_start(hook: &Hook) -> io::Result<Option<Value>> {
    let cfg = hook.store.load_config();
    let source = match hook.text("source") {
        "" => "startup",
        s => s,
    };
    if source == "startup" {
        hook.store.prune_sessions(cfg.ttl_hours);
    }
    if source == "clear" && hook.exists() {
        hook.store.delete_state(&hook.session_id)?;
    }
    hook.store.touch_latest(&hook.session_id, &hook.cwd, hook.platform);
    // Nothing to load is nothing to write: no session or memory file is made for it.
    let home = Some(hook.load().home)
        .filter(|h| hook.exists() && !h.is_empty())
        .unwrap_or_else(|| hook.cwd.clone());
    let use_memory = cfg.memory != MemoryMode::Off && cfg.for_session(&hook.load()).mode != Mode::Off && {
        let memory = load_memory(hook.store, &home);
        !memory.rules.is_empty() || !memory.removed.is_empty()
    };
    if !hook.exists() && !use_memory {
        return Ok(None);
    }

    // Resumed or compacted: the earlier injections may be gone from context, so restore them.
    // With project memory on, rules that worked in earlier sessions are loaded first.
    let (text, loaded) = hook.update(|state| {
        let settings = cfg.for_session(state);
        // Memory is best effort: a failure here must not lose the session's own rules.
        let loaded = if use_memory {
            load_into_session(hook.store, state, &home, &cfg).unwrap_or(0)
        } else {
            0
        };
        let heading = if source == "compact" {
            "Active rules (restored after compaction)"
        } else if loaded > 0 && loaded == active_rules(state).count() {
            "Rules remembered for this project from earlier sessions"
        } else {
            "Active rules for this session"
        };
        let mut parts = vec![rules_block(state, heading)];
        let waiting: Vec<usize> = pending_patterns(state).filter(|_| settings.mode != Mode::Off).collect();
        for i in waiting {
            parts.push(build_rule_request(state, &state.patterns[i], &settings));
        }
        mark_injected(state);
        if source == "compact" && state.told_turn > 0 && listens(hook.platform, &settings) {
            parts.push(CORRECTION_NOTE.to_owned());
        }
        parts.retain(|p| !p.is_empty());
        (parts.join("\n\n"), loaded)
    })?;
    let mut extra = Map::new();
    if loaded > 0 {
        let message = format!(
            "Reflector: loaded {loaded} rule{} remembered for this project (/reflector memory)",
            plural(loaded)
        );
        extra.insert("systemMessage".to_owned(), Value::String(message));
    }
    Ok(context("SessionStart", &text, extra))
}

// ---------------------------------------------------------------- UserPromptSubmit

/// The arguments of a `/reflector` prompt. Rule text is taken as typed: splitting it like a shell
/// line would drop words that look like flags, apostrophes and backslashes.
fn command_args(line: &str) -> Vec<String> {
    let next = |s: &str| {
        let s = s.trim_start();
        let end = s.find(char::is_whitespace).unwrap_or(s.len());
        (s[..end].to_owned(), s[end..].trim().to_owned())
    };
    let (name, rest) = next(line);
    let leading = match name.to_lowercase().as_str() {
        "" => return vec!["status".to_owned()],
        "add" | "validate" => 0,
        "revise" | "save-rule" => 1,
        _ => return split_args(line),
    };
    let mut args = vec![name];
    let mut text = rest;
    for _ in 0..leading {
        let (id, remainder) = next(&text);
        args.push(id);
        text = remainder;
    }
    for quote in ['"', '\''] {
        if let Some(inner) = text.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)) {
            text = if quote == '"' {
                inner.replace("\\\"", "\"")
            } else {
                inner.replace("'\\''", "'")
            };
            break;
        }
    }
    args.push(text);
    args.retain(|a| !a.is_empty());
    args
}

fn user_prompt(hook: &Hook) -> io::Result<Option<Value>> {
    if hook.is_subagent() {
        return Ok(None);
    }
    let prompt = hook.text("prompt");

    // "/reflector ..." (or "$reflector ..." on Codex, which has no plugin slash commands) is run
    // here, so it needs no shell tool and no permission.
    if hook.platform != "unknown" {
        let command = re!(r"(?i)^\s*[/$]reflector(?:-ai-agent)?(?::reflector)?(?:\s+([\s\S]*))?$");
        if let Some(g) = command.captures(prompt) {
            let args = command_args(g[1]);
            let started = hook.exists().then(|| hook.load().home).filter(|home| !home.is_empty());
            let ctx = cli::Context {
                cwd: started.unwrap_or_else(|| hook.cwd.clone()),
                platform: hook.platform.to_owned(),
                // Not typed, so it need not exist yet; a `--session` in the command still wins.
                session_id: Some(hook.session_id.clone()),
            };
            let res = cli::run(hook.store, &args, &ctx);
            hook.store.touch_latest(&hook.session_id, &hook.cwd, hook.platform);
            // The session must exist for a harness that shows the output later. The words of the
            // message before this one stand behind no rule written now.
            if crate::harness::get(hook.platform).holds_commands() || hook.exists() {
                hook.update(|state| {
                    state.last_prompt.typed = false;
                    state.last_prompt.pasted = false;
                })?;
            }
            let text = format!(
                "{COMMAND_RAN} and it has already been executed. Show this output to the user exactly, in a code block, with no other commentary:\n\n{}",
                res.out
            );
            return Ok(context("UserPromptSubmit", &text, Map::new()));
        }
    }

    let (text, learned) = hook.update(|state| on_prompt(hook, state, prompt))?;
    hook.store.touch_latest(&hook.session_id, &hook.cwd, hook.platform);
    Ok(context("UserPromptSubmit", &text, announce(&learned)))
}

/// The text for the model, and the rules learned because the last turn's retries held.
fn on_prompt(hook: &Hook, state: &mut State, prompt: &str) -> (String, Vec<String>) {
    let cfg = hook.settings(state);
    if hook.platform == "codex" {
        settle_codex(hook, state);
    }
    let fixed = end_turn(state);
    let mut learned = learn_from_fixes(state, &fixed, &cfg);
    // A turn that was interrupted, or a harness that reports no end of turn.
    if state.last_prompt.instruction {
        let removed = load_memory(hook.store, home_of(hook, state)).removed;
        learned.extend(keep_words(state, &removed, &cfg));
    }
    let reply_before = if state.last_reply.turn == state.clock.turn {
        state.last_reply.excerpt.clone()
    } else {
        String::new()
    };
    state.clock.turn += 1;
    let turn = state.clock.turn;
    let mut parts = Vec::new();

    let detected = detect_correction(prompt);
    state.last_prompt.turn = turn;
    state.last_prompt.text = truncate(&redact_start(prompt, 600), 600);
    state.last_prompt.detected = detected.is_some();
    state.last_prompt.instruction = detected.as_ref().is_some_and(|d| d.instruction && d.typed);
    state.last_prompt.typed = is_typed(prompt);
    state.last_prompt.lasting = state.last_prompt.instruction && {
        let said = instruction_part(prompt);
        let said = said.as_deref().unwrap_or(prompt);
        // A model cannot dismiss what is worded as an order for every time.
        let plain = ordered(said) || !said.is_ascii() && lasting(said);
        plain && !asks_now(said) && !is_report(said)
    };
    state.last_prompt.pasted = !state.last_prompt.typed;
    if let Some(mut det) = detected {
        det.context = reply_before;
        let outcome = record_mistake(state, &det, &cfg);
        if let Some(p) = outcome.pattern {
            if outcome.warn {
                parts.push(build_warning(state, &state.patterns[p], false));
            }
            let rule = state.patterns[p]
                .rule_id
                .as_deref()
                .and_then(|id| rule_index(state, id));
            // A new instruction about what a rule covers makes a rewrite of it the user's wish. Their
            // own words stand as they are: new ones are saved beside them, or take their place.
            let written = |r: &usize| words_of(&state.rules[*r].text).is_none();
            if let Some(r) = rule.filter(|_| det.instruction && det.typed).filter(written) {
                state.rules[r].reinstructed_turn = Some(turn);
            }
            match (outcome.event, rule) {
                (Event::Threshold, _) => parts.push(build_rule_request(state, &state.patterns[p], &cfg)),
                (Event::Revise, Some(r)) => {
                    parts.push(build_revision_request(state, &state.rules[r], Some(&state.patterns[p])));
                }
                (Event::Recurrence, Some(r))
                    if det.instruction && det.typed && words_of(&state.rules[r].text).is_none() =>
                {
                    let rule = &state.rules[r];
                    parts.push(format!(
                        "[Reflector] The user just gave an instruction about what rule {} covers:\n  \"{}\"\nIf it changes the rule, the user wins. Put this line in your reply: Revising rule [{}]: \"When …, always … because …\"\nIf it is something else, leave the rule and write: Reflector rule from \"<their words, copied exactly>\": \"When …, always … because …\"",
                        rule.id, rule.text, rule.id
                    ));
                }
                (Event::Recurrence, Some(r)) if !det.instruction => {
                    parts.push(format!(
                        "[Reflector] The user's correction repeats pattern {}, which rule {} should prevent. Re-read it and apply it now:\n  \"{}\"",
                        state.patterns[p].id, state.rules[r].id, state.rules[r].text
                    ));
                    note_applied(state, r, false);
                }
                _ => {}
            }
        }
    }

    // Re-ask for rules that were requested earlier but never written (at most twice).
    let waiting: Vec<usize> = pending_patterns(state).collect();
    for i in waiting {
        let p = &mut state.patterns[i];
        if p.requested_turn.unwrap_or(0) < turn && p.requests < 2 && cfg.mode != Mode::Off {
            p.requests += 1;
            p.requested_turn = Some(turn);
            p.stop_nudged = false;
            parts.push(build_rule_request(state, &state.patterns[i], &cfg));
        }
    }
    for i in 0..state.rules.len() {
        let r = &mut state.rules[i];
        let due = r.status == RuleStatus::Active
            && r.needs_revision
            && r.pending_revision.is_none()
            && cfg.mode != Mode::Off
            && r.revision_requested_turn.unwrap_or(0) < turn
            && r.revision_requests < 2;
        if due {
            r.revision_requests += 1;
            r.revision_requested_turn = Some(turn);
            r.revision_nudged = false; // each request may be enforced once
            let pattern = state.rules[i]
                .pattern_id
                .as_deref()
                .and_then(|id| pattern_index(state, id));
            parts.push(build_revision_request(
                state,
                &state.rules[i],
                pattern.map(|p| &state.patterns[p]),
            ));
        }
    }

    // A request already says what to write; the note waits for a turn without one.
    let asked = parts.iter().any(|p| p.contains("rule [") && p.contains(": \"When "));
    let changed = rules_hash(state) != state.injected.rules_hash;
    let stale = active_rules(state).next().is_some() && turn - state.injected.turn >= FULL_REFRESH_TURNS;
    if changed || stale {
        parts.push(rules_block(
            state,
            if changed {
                "Rules updated"
            } else {
                "Reminder of active rules"
            },
        ));
        mark_injected(state);
    } else {
        let relevant = rules_relevant_to_prompt(state, take_chars(prompt, 20_000), 2);
        if !relevant.is_empty() {
            let listed: Vec<String> = relevant
                .iter()
                .map(|&i| format!("  {}. {}", state.rules[i].id, state.rules[i].text))
                .collect();
            parts.push(format!(
                "[Reflector] Rules relevant to this request:\n{}",
                listed.join("\n")
            ));
            for i in relevant {
                note_applied(state, i, false);
            }
        }
    }
    let due = state.told_turn == 0 || turn - state.told_turn >= FULL_REFRESH_TURNS;
    // A harness that does not pass the message on has no words to check a quote against.
    if due && !asked && !prompt.trim().is_empty() && listens(hook.platform, &cfg) {
        state.told_turn = turn;
        parts.push(CORRECTION_NOTE.to_owned());
    }
    // Where the harness shows no notices, the model is the one to say what was saved.
    let untold = std::mem::take(&mut state.untold);
    if !untold.is_empty() {
        parts.push(format!(
            "[Reflector] Tell the user in one short line what was saved since their last message: {}",
            untold.join(" | ")
        ));
    }
    parts.retain(|p| !p.is_empty());
    (parts.join("\n\n"), learned)
}

// ---------------------------------------------------------------- PreToolUse

/// What the user said in passing may have been about the task then at hand.
fn earlier(rule: &Rule) -> &'static str {
    if words_of(&rule.text).is_some() && !rule.user_words && rule.memory_id.is_none() {
        " (said earlier in this session; what the user asks for now comes first)"
    } else {
        ""
    }
}

/// Whether a search shows the lines it finds, so that the agent has read what is in the file.
/// Claude Code's `Grep` shows only file names unless asked for content.
fn shows_lines(tool: &str, input: &Value) -> bool {
    re!(r"(?i)^(grep|grep_search|search_file_content)$").is_match(tool)
        && match input.get("output_mode").and_then(Value::as_str) {
            Some(mode) => mode == "content",
            None => tool != "Grep",
        }
}

fn pre_tool(hook: &Hook) -> io::Result<Option<Value>> {
    if !hook.exists() {
        return Ok(None);
    }
    let tool = hook.text("tool_name");
    let tool_input = hook.input.get("tool_input").unwrap_or(&Value::Null);
    let id = hook.text("tool_use_id");
    let (text, blocked, broke) = hook.update(|state| {
        let missed = if hook.platform == "codex" {
            settle_codex(hook, state)
        } else {
            String::new()
        };
        state.clock.tool_calls += 1;
        let targets = call_targets(tool, tool_input);
        let command = if targets.command.is_empty() {
            String::new()
        } else {
            truncate(&on_one_line(&redact_start(&targets.command, 400)), 200)
        };
        let hash = hash_input(tool, tool_input);
        note_call(
            state,
            &Announced {
                id,
                agent: hook.text("agent_id"),
                targets: &targets,
                summary: &summarize_call(tool, tool_input),
                command: &command,
                input_hash: &hash,
                dir: &start_dir(&hook.cwd, tool_input),
            },
        );
        if targets.reads || shows_lines(tool, tool_input) {
            note_file_read(state, &targets.files);
        } else {
            note_shell_read(state, &targets.command);
        }
        let cfg = hook.settings(state);
        let mut parts = Vec::new();
        parts.extend((!missed.is_empty()).then_some(missed));
        let mut blocked = false;
        let mut skipped = None;
        let guard = preflight_check(
            state,
            &hash_input(tool, tool_input),
            &start_dir(&hook.cwd, tool_input),
            &cfg,
        )
        .or_else(|| stale_edit_guard(state, tool, tool_input, &cfg));
        if let Some(guard) = guard {
            parts.push(guard.text);
            let call = if id.is_empty() {
                format!("call-{}", state.clock.tool_calls)
            } else {
                id.to_owned()
            };
            state.preflight_warned = Some(call);
            blocked = guard.block;
        }
        // A call that breaks a rule is stopped once: made again, it goes through.
        let mut broke = None;
        if cfg.enforce != Enforce::Off && !blocked && cfg.mode != Mode::Off {
            let call = crate::enforce::Call::read(tool, tool_input, Path::new(&hook.cwd));
            let found = state
                .rules
                .iter()
                .enumerate()
                .filter(|(_, r)| r.status == RuleStatus::Active)
                .find_map(|(i, r)| Some((i, call.breaks(&r.text)?)));
            if let Some((i, why)) = found {
                note_applied(state, i, true);
                let (rule, said) = (state.rules[i].id.clone(), state.rules[i].text.clone());
                let key = format!("{rule}:{hash}");
                if cfg.enforce == Enforce::Block && !state.stopped.contains(&key) {
                    state.stopped.push(key);
                    if state.stopped.len() > 50 {
                        state.stopped.remove(0);
                    }
                    broke = Some((i, rule, why, said));
                    blocked = true;
                } else {
                    parts.push(format!("[Reflector] This call breaks rule {rule}: \"{said}\" ({why})."));
                    skipped = Some(i);
                }
            }
        }
        if blocked {
            drop_call(state);
        } else {
            if targets.changes {
                state.last_write_call = state.clock.tool_calls;
            }
            // Judged from the command as given: the stored copy is cut short and on one line.
            if targets.changes || !leaves_unchanged(tool, &targets.command) {
                let work = key_of(state, &hash);
                note_change(state, &work);
            }
        }
        if cfg.reminders {
            for i in rules_for_tool_call(state, tool, tool_input, 2)
                .into_iter()
                .filter(|&i| Some(i) != skipped && broke.as_ref().is_none_or(|b| b.0 != i))
            {
                note_applied(state, i, true);
                let r = &state.rules[i];
                parts.push(format!(
                    "[Reflector] Rule {} applies to this {tool} call: \"{}\"{}",
                    r.id,
                    r.text,
                    earlier(r)
                ));
            }
        }
        (parts.join("\n\n"), blocked, broke)
    })?;
    if let Some((_, rule, why, said)) = broke {
        let reason = format!(
            "[Reflector] Stopped: {why}, which breaks rule {rule}: \"{said}\"\nDo it another way that follows the rule. If the user wants exactly this, ask them; the same call will then go through."
        );
        return Ok(Some(json!({
            "systemMessage": format!("Reflector stopped a call that breaks {rule}: {why}. /reflector enforce warn only warns."),
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": cap_text(&reason),
            }
        })));
    }
    if blocked {
        let reason = format!(
            "{text}\n(Blocked by Reflector preflight=block. Change the call; the user can turn this off with /reflector preflight warn.)"
        );
        return Ok(Some(json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": cap_text(&reason),
            }
        })));
    }
    Ok(context("PreToolUse", &text, Map::new()))
}

// ---------------------------------------------------------------- PostToolUse / PostToolUseFailure

/// What a result event says about a call.
enum Ran {
    Failed(Box<Detection>),
    /// `verified`: the harness reported exit status 0.
    Worked {
        verified: bool,
    },
    /// Refused, cancelled or still running.
    Unknown,
}

fn ran(hook: &Hook) -> Ran {
    let event = hook.text("hook_event_name");
    let null = Value::Null;
    let response = hook.input.get("tool_response").unwrap_or(&null);
    let tool_input = hook.input.get("tool_input").unwrap_or(&null);
    // Claude Code reports failures with their own event, so the text of a success is not searched.
    let success_event = hook.platform == "claude" && event == "PostToolUse";
    if !success_event {
        if let Some(det) = detect_tool_failure(hook.input) {
            return Ran::Failed(Box::new(det));
        }
    }
    let set = |value: &Value, key: &str| value.get(key) == Some(&Value::Bool(true));
    let unfinished = set(tool_input, "run_in_background")
        || set(tool_input, "is_background")
        || set(tool_input, "start_in_background")
        || set(tool_input, "background")
        || set(hook.input, "is_interrupt")
        || set(response, "interrupted")
        || response.get("backgroundTaskId").is_some();
    if event == "PostToolUseFailure" || unfinished {
        return Ran::Unknown;
    }
    let shell = re!(r"(?i)^(bash|shell|powershell|exec_command|local_shell|unified_exec)$");
    let verified = shell.is_match(hook.text("tool_name"))
        && match hook.platform {
            // Some commands may exit with 1 and still count as a success.
            "claude" => response.get("returnCodeInterpretation").is_none(),
            // Not told to hooks; read from the transcript when the turn ends.
            "codex" => false,
            _ => response.get("exit_code").and_then(Value::as_i64) == Some(0),
        };
    Ran::Worked { verified }
}

/// What Codex showed the model for each call in `ids`: exit status and output. Hooks are told
/// neither.
fn codex_results(transcript: &str, ids: &[String]) -> HashMap<String, (i64, String)> {
    let mut results = HashMap::new();
    if transcript.is_empty() || ids.is_empty() {
        return results;
    }
    let Ok(text) = read_tail(Path::new(transcript)) else {
        return results;
    };
    let wanted = |line: &&str| line.contains("function_call_output") && ids.iter().any(|id| line.contains(id.as_str()));
    for line in text.lines().filter(wanted) {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let payload = entry.get("payload").unwrap_or(&entry);
        let Some(id) = payload.get("call_id").and_then(Value::as_str) else {
            continue;
        };
        let Some(output) = payload.get("output") else {
            continue;
        };
        let output = output.as_str().map_or_else(|| output.to_string(), str::to_owned);
        let report = serde_json::from_str::<Value>(&output).ok().filter(Value::is_object);
        let (code, body) = match &report {
            // A JSON report: its own status field, never what the command printed into it.
            Some(report) => (
                report
                    .pointer("/metadata/exit_code")
                    .or_else(|| report.get("exit_code"))
                    .and_then(Value::as_i64),
                report.get("output").and_then(Value::as_str).unwrap_or(""),
            ),
            None => {
                // The status heads the report, ahead of anything the command printed.
                let (head, body) = output.split_once("Output:\n").unwrap_or((output.as_str(), ""));
                let status = re!(r"Process exited with code (\d+)");
                (status.captures(head).and_then(|found| found[1].parse().ok()), body)
            }
        };
        if let Some(code) = code {
            results.insert(id.to_owned(), (code, take_chars(body, 8000).to_owned()));
        }
    }
    results
}

/// A Codex failure whose text matches no known error goes unseen when it happens. The transcript has
/// its status once the model has read the result; this records what was missed and returns what to
/// tell the model about it.
fn settle_codex(hook: &Hook, state: &mut State) -> String {
    let turn = state.clock.turn;
    let shell = re!(r"(?i)^(bash|shell|powershell|exec_command|local_shell|unified_exec)$");
    let open: Vec<String> = state
        .recent_calls
        .iter()
        .filter(|c| !c.settled && !c.failed && c.turn == turn && !c.id.is_empty() && shell.is_match(&c.tool))
        .map(|c| c.id.clone())
        .collect();
    let results = codex_results(hook.text("transcript_path"), &open);
    let mut parts = Vec::new();
    for id in open {
        let Some((code, output)) = results.get(&id) else {
            continue;
        };
        let Some(call) = state.recent_calls.iter_mut().find(|c| c.id == id) else {
            continue;
        };
        call.settled = true;
        let call = call.clone();
        // A search that found nothing answered; a signal means someone stopped the command.
        if matches!(code, 0 | 130 | 137 | 143) || only_reads(&call.head) {
            continue;
        }
        let failed = json!({
            "tool_name": call.tool, "tool_use_id": id, "tool_input": { "command": call.command },
            "hook_event_name": "PostToolUseFailure", "error": format!("Exit code {code}\n{output}"),
        });
        if let Some(mut det) = detect_tool_failure(&failed) {
            det.input_hash = call.input_hash;
            parts.push(on_failure(hook, state, &det, &id, &call.tool));
        }
    }
    parts.retain(|p| !p.is_empty());
    parts.join("\n\n")
}

/// Settles this turn's Codex fixes now that their exit statuses can be read: status 0 proves one,
/// anything else shows it was not a fix. Returns the patterns with a proven one.
fn verify_codex_fixes(state: &mut State, transcript: &str) -> Vec<String> {
    let turn = state.clock.turn;
    let ids: Vec<String> = state
        .patterns
        .iter()
        .flat_map(|p| &p.fixes)
        .filter(|f| f.turn == turn && !f.call_id.is_empty())
        .map(|f| f.call_id.clone())
        .collect();
    let results = codex_results(transcript, &ids);
    let code_of = |id: &str| results.get(id).map(|r| r.0);
    let mut proven = Vec::new();
    for p in &mut state.patterns {
        p.fixes
            .retain(|f| f.turn != turn || code_of(&f.call_id).is_none_or(|code| code == 0));
        let mut found = false;
        for fix in p.fixes.iter_mut().filter(|f| f.turn == turn && !f.verified) {
            fix.verified = code_of(&fix.call_id) == Some(0);
            found |= fix.verified;
        }
        if found {
            proven.push(p.id.clone());
        }
    }
    proven
}

/// Records a failed call and returns what to tell the model about it.
fn on_failure(hook: &Hook, state: &mut State, det: &Detection, id: &str, tool: &str) -> String {
    if !id.is_empty() {
        if state.seen_tool_use_ids.iter().any(|seen| seen == id) {
            return String::new();
        }
        state.seen_tool_use_ids.push(id.to_owned());
    }
    mark_call_failed(state, id, tool, &det.input_hash);
    // A search that finds nothing is an answer, not a failure.
    if !det.probe {
        state.failed_turn = state.clock.turn;
    }
    // Looking for something that is not there is how a project gets explored. Only the very same
    // look again, with nothing changed, is a mistake.
    if det.probe && !det.input_hash.is_empty() {
        let changed = state.last_write_call;
        if state.failed_calls.get(&det.input_hash).is_none_or(|f| changed > f.call) {
            let seen = FailedCall {
                dir: ran_in(state, det),
                count: 1,
                call: state.clock.tool_calls,
                turn: state.clock.turn,
                kind: det.kind,
                error: det.error.clone(),
                summary: det.call_summary.clone(),
                ..FailedCall::default()
            };
            state.failed_calls.insert(det.input_hash.clone(), seen);
            let look = state.recent_calls.iter_mut().rev().find(|c| {
                if id.is_empty() {
                    c.input_hash == det.input_hash
                } else {
                    c.id == id
                }
            });
            if let Some(look) = look {
                look.probe = true;
            }
            return String::new();
        }
    }
    // A call taken for a success until its status was read is no fix after all.
    for p in &mut state.patterns {
        p.fixes.retain(|f| id.is_empty() || f.call_id != id);
    }
    let cfg = hook.settings(state);
    let outcome = record_mistake(state, det, &cfg);
    // Preflight already told the agent before the call ran; don't repeat it after.
    let identical = outcome.identical && (id.is_empty() || state.preflight_warned.as_deref() != Some(id));
    let mut parts = Vec::new();
    if let Some(p) = outcome.pattern {
        let rule = state.patterns[p].rule_id.as_deref().and_then(|r| rule_index(state, r));
        match (outcome.event, rule) {
            (Event::Counted, _) if outcome.warn || identical => {
                parts.push(build_warning(state, &state.patterns[p], identical));
            }
            (Event::Threshold, _) => {
                let mut request = build_rule_request(state, &state.patterns[p], &cfg);
                if identical {
                    let unwarned = Pattern {
                        warned: false,
                        status: PatternStatus::Pending,
                        ..state.patterns[p].clone()
                    };
                    request = format!("{}\n\n{request}", build_warning(state, &unwarned, true));
                }
                parts.push(request);
            }
            (Event::Revise, Some(r)) => {
                parts.push(build_revision_request(state, &state.rules[r], Some(&state.patterns[p])));
            }
            (Event::Recurrence, Some(r)) => {
                note_applied(state, r, true);
                parts.push(format!(
                    "[Reflector] This failure repeats pattern {}, which rule {} is meant to prevent:\n  \"{}\"\nApply the rule before retrying.",
                    state.patterns[p].id, state.rules[r].id, state.rules[r].text
                ));
            }
            _ => {}
        }
    }
    // No thrash message on top of a rule or revision request for this call.
    if !matches!(outcome.event, Event::Threshold | Event::Revise) {
        parts.extend(check_thrash(state, &cfg, id));
    }
    parts.retain(|p| !p.is_empty());
    parts.join("\n\n")
}

fn post_tool(hook: &Hook) -> io::Result<Option<Value>> {
    let id = hook.text("tool_use_id");
    let hash = hash_input(
        hook.text("tool_name"),
        hook.input.get("tool_input").unwrap_or(&Value::Null),
    );
    let det = match ran(hook) {
        Ran::Failed(det) => det,
        outcome => {
            if !hook.exists() {
                return Ok(None);
            }
            let state = hook.load();
            let retried = state.attempts.iter().any(|a| is_about(a, id, &hash));
            let worked = matches!(outcome, Ran::Worked { .. });
            // Whoever has just written a file knows what is in it: no edit of it is stale any more.
            let written: Vec<String> = Some(call_targets(
                hook.text("tool_name"),
                hook.input.get("tool_input").unwrap_or(&Value::Null),
            ))
            .filter(|t| worked && t.writes)
            .map(|t| t.files.iter().map(|f| normalize_file_key(f)).collect())
            .unwrap_or_default();
            let rewrote = written.iter().any(|f| state.edit_failures.contains_key(f));
            if !(retried || rewrote || worked && state.failed_calls.contains_key(&hash)) {
                return Ok(None);
            }
            let learned = hook.update(|state| {
                let Ran::Worked { verified } = outcome else {
                    state.attempts.retain(|a| !is_about(a, id, &hash));
                    return Vec::new();
                };
                for attempt in state.attempts.iter_mut().filter(|a| is_about(a, id, &hash)) {
                    attempt.seen = true;
                    attempt.verified = verified;
                }
                for attempt in state.attempts.clone().iter().filter(|a| a.seen) {
                    forget_failures(state, attempt);
                }
                state.failed_calls.remove(&hash);
                for file in &written {
                    state.edit_failures.remove(file);
                }
                let fixed = confirm_attempts(state, |_, a| a.seen);
                let cfg = hook.settings(state);
                learn_from_fixes(state, &fixed, &cfg)
            })?;
            return Ok(context("PostToolUse", "", announce(&learned)));
        }
    };
    let text = hook.update(|state| on_failure(hook, state, &det, id, hook.text("tool_name")))?;
    let event = match hook.text("hook_event_name") {
        "" => "PostToolUse",
        name => name,
    };
    Ok(context(event, &text, Map::new()))
}

// ---------------------------------------------------------------- Stop

/// What the agent has said in the current turn, oldest first. The Stop payload holds only the final
/// message, and a rule is often written before the agent goes on working.
fn said_in_turn(transcript: &str, last: &str, subagent: bool) -> Vec<String> {
    let mut said = match transcript {
        "" => Vec::new(),
        path => turn_from_transcript(path, subagent),
    };
    // The final message may not have reached the transcript yet.
    if !last.is_empty() && !said.iter().any(|text| text.trim() == last.trim()) {
        said.push(last.to_owned());
    }
    said
}

/// The end of a session log, where the current turn is.
pub(crate) fn read_tail(file: &Path) -> io::Result<String> {
    const TAIL: u64 = 4 * 1024 * 1024;
    let mut handle = std::fs::File::open(file)?;
    let size = handle.metadata()?.len();
    handle.seek(SeekFrom::Start(size.saturating_sub(TAIL)))?;
    let mut buf = Vec::new();
    handle.take(TAIL).read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub(crate) fn turn_from_transcript(file: &str, subagent: bool) -> Vec<String> {
    let Ok(tail) = read_tail(Path::new(file)) else {
        return Vec::new();
    };
    let mut texts: Vec<String> = Vec::new();
    for line in tail.lines().rev() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match transcript_entry(&entry, subagent) {
            Entry::Said(text) if !text.is_empty() => texts.push(text),
            Entry::Start => break,
            _ => {}
        }
    }
    texts.reverse();
    texts
}

enum Entry {
    /// Words of the agent.
    Said(String),
    /// Where the turn, or the part of it not yet read, begins.
    Start,
    Other,
}

/// One line of a transcript, in the layout of any harness Reflector reads.
fn transcript_entry(entry: &Value, subagent: bool) -> Entry {
    let flagged = |name: &str| entry.get(name) == Some(&Value::Bool(true));
    // A subagent's entries inside the parent's transcript are not the parent's words.
    if flagged("isSidechain") && !subagent {
        return Entry::Other;
    }
    // Claude Code and Qwen Code nest the message in `message`, Codex in `payload`, Copilot in `data`.
    let message = ["message", "payload", "data"]
        .iter()
        .find_map(|key| entry.get(*key).filter(|m| m.is_object()))
        .unwrap_or(entry);
    let kind = entry.get("type").and_then(Value::as_str).unwrap_or("");
    let role = match kind {
        "assistant.message" | "gemini" | "PLANNER_RESPONSE" => "assistant",
        "user.message" | "USER_INPUT" => "user",
        "SYSTEM_MESSAGE" => "system",
        "tool_result" | "system" => "",
        // Cursor puts the role beside `message`.
        _ => message
            .get("role")
            .or_else(|| entry.get("role"))
            .and_then(Value::as_str)
            .unwrap_or(kind),
    };
    let content = message.get("content").or_else(|| message.get("parts"));
    let parts: Vec<&Value> = content
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let part_type = |part: &Value| part.get("type").and_then(Value::as_str).unwrap_or("").to_owned();
    let tool_result = parts
        .iter()
        .any(|c| part_type(c) == "tool_result" || c.get("functionResponse").is_some());
    let text = match content.and_then(Value::as_str) {
        Some(s) => s.to_owned(),
        None => parts
            .iter()
            .filter(|c| matches!(part_type(c).as_str(), "" | "text" | "input_text" | "output_text"))
            .filter_map(|c| c.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
    };
    // Feedback from a Stop hook ends the part of the turn an earlier Stop has read.
    let feedback = ["Stop hook", "<hook_prompt", "[Reflector]", "Reflector could not save"]
        .iter()
        .any(|start| text.trim_start().starts_with(start));
    match role {
        "assistant" | "model" => Entry::Said(text),
        "system" if feedback => Entry::Start,
        // Other notes an agent adds by itself do not end the turn.
        "user" if !tool_result && (feedback || !flagged("isMeta")) => Entry::Start,
        _ => Entry::Other,
    }
}

/// The rule lines of a turn. Lines before the final message count only when they answer an open
/// request, so a rule the agent merely quoted while working is not saved.
fn turn_reply(state: &State, said: &[String]) -> Reply {
    let Some((last, earlier)) = said.split_last() else {
        return Reply::default();
    };
    let pending =
        |id: &str| pattern_index(state, id).is_some_and(|i| state.patterns[i].status == PatternStatus::Pending);
    let mut reply = parse_agent_reply(&earlier.join("\n"));
    reply.adds.retain(|(id, _)| match id {
        Some(id) => pending(id),
        None => pending_patterns(state).next().is_some(),
    });
    reply
        .revisions
        // Asked for because the rule failed, or because the user said something new about it.
        .retain(|(id, _)| {
            rule_index(state, id).is_some_and(|i| {
                state.rules[i].needs_revision || state.rules[i].reinstructed_turn == Some(state.clock.turn)
            })
        });
    reply.dismissals.retain(|id| pending(id));
    // A line quoting the user counts only in the final message.
    reply.quoted.clear();
    reply.merge(parse_agent_reply(last));
    // A line without a pattern id answers a request; with none open it is only a quotation.
    if pending_patterns(state).next().is_none() {
        reply.adds.retain(|(id, _)| id.is_some());
    }
    reply
}

/// Whether an active or proposed rule already says this.
fn already_saved(state: &State, text: &str) -> bool {
    parse_rule(text).is_some_and(|parsed| live(&state.rules).iter().any(|r| r.text == parsed.text))
}

/// Saves the rule lines and dismissals of a reply. Returns what was saved and what was rejected.
/// A rule that the user's instruction of this turn overrides: one the new text repeats in the other
/// direction or contradicts, or the rule already standing for the same request.
fn overridden(state: &State, pattern: Option<usize>, text: &str) -> Option<String> {
    let asked = state.last_prompt.turn == state.clock.turn && state.last_prompt.instruction;
    let parsed = parse_rule(text).filter(|_| asked)?;
    // Only the rule written for this turn's instruction: not one the model wrote for a failure.
    let mine = &state.patterns[pattern?];
    if !mine.instructed || mine.last_turn != state.clock.turn {
        return None;
    }
    let mut targets = live(&state.rules);
    if let Some(standing) = &mine.rule_id {
        targets.retain(|r| r.id == standing);
    }
    let id = validate_rule(text, &targets, None).conflict?.1;
    let rule = &state.rules[rule_index(state, &id)?];
    if narrower(&rule.text, &parsed) {
        return None;
    }
    (rule.text != parsed.text).then_some(id)
}

fn apply_reply(state: &mut State, reply: &Reply, cfg: &Config, subagent: bool) -> (Vec<String>, Vec<String>) {
    let from = if subagent { " (from subagent)" } else { "" };
    let mut saved = Vec::new();
    let mut problems: Vec<(Option<String>, String)> = Vec::new();
    for id in &reply.dismissals {
        // A dismissal is said instead of a rule. Once a rule is saved, only the user undoes it
        // (`/reflector dismiss`): small models write the line again for no reason.
        let settled = pattern_index(state, id).is_some_and(|i| {
            matches!(
                state.patterns[i].status,
                PatternStatus::Dismissed | PatternStatus::Ruled
            )
        });
        // Where the user plainly said how work is to be done, a model cannot wave that away.
        let plain = state.last_prompt.turn == state.clock.turn
            && state.last_prompt.lasting
            && pattern_index(state, id).is_some_and(|i| state.patterns[i].last_turn == state.clock.turn);
        if settled || plain {
            continue;
        }
        if let Some(p) = dismiss_pattern(state, id) {
            saved.push(format!("pattern {} dismissed", state.patterns[p].id));
        }
    }
    let off = cfg.mode == Mode::Off;
    let mut revisions = reply.revisions.clone();
    for (pattern, text) in reply.adds.iter().filter(|_| !off) {
        if pattern.is_none() && already_saved(state, text) {
            continue;
        }
        let pid = pattern.clone().or_else(|| {
            // A line without a pattern id belongs to the most recent request.
            pending_patterns(state)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .max_by_key(|&i| (!state.patterns[i].instructed, state.patterns[i].requested_turn))
                .map(|i| state.patterns[i].id.clone())
        });
        let known = pid.as_deref().and_then(|id| pattern_index(state, id));
        if let Some(old) = overridden(state, known, text) {
            let turn = state.clock.turn;
            if let Some(r) = rule_index(state, &old) {
                state.rules[r].reinstructed_turn = Some(turn);
            }
            if let Some(i) = known {
                state.patterns[i].status = PatternStatus::Ruled;
                state.patterns[i].rule_id = Some(old.clone());
            }
            revisions.push((old, text.clone()));
            continue;
        }
        if known
            .is_some_and(|i| state.patterns[i].status == PatternStatus::Ruled && state.patterns[i].rule_id.is_some())
        {
            // Saved in the user's words or written by Reflector, and now the model has put it
            // properly. Otherwise the line was repeated.
            let turn = state.clock.turn;
            let own = known
                .and_then(|i| state.patterns[i].rule_id.clone())
                .and_then(|id| rule_index(state, &id));
            let own = own.filter(|&r| {
                let said = words_of(&state.rules[r].text).is_some() && state.rules[r].created_turn == turn;
                cfg.mode != Mode::Confirm && (state.rules[r].plain || said)
            });
            let better = parse_rule(text).filter(|rule| !cfg.confirm_risky || !hard_to_undo(rule));
            if let Some((r, _)) = own.zip(better) {
                let id = state.rules[r].id.clone();
                if revise_rule(state, &id, text).is_ok() {
                    if let Some(r) = rule_index(state, &id) {
                        state.rules[r].plain = false;
                    }
                    saved.push(format!("{id} reworded{from}: {}", truncate(text, 140)));
                }
            }
            continue;
        }
        match add_rule(state, text, pid.as_deref(), RuleSource::Auto, cfg) {
            Ok(res) => {
                let how = if res.rule.status == RuleStatus::Proposed && !subagent {
                    let why = if cfg.mode == Mode::Confirm {
                        ""
                    } else {
                        ", as it asks for something hard to undo"
                    };
                    format!("proposed{why} (approve with /reflector approve {})", res.rule.id)
                } else {
                    res.rule.status.to_string()
                };
                let length = if subagent { 120 } else { 140 };
                saved.push(format!(
                    "{} {how}{from}: {}{}",
                    res.rule.id,
                    truncate(&res.rule.text, length),
                    retired_note(res.retired.as_deref())
                ));
            }
            Err(errors) => problems.push((
                pid.clone(),
                format!(
                    "[{}] \"{}\": {}",
                    pid.as_deref().unwrap_or("rule"),
                    truncate(&redact(text), 160),
                    errors.join(" ")
                ),
            )),
        }
    }
    for (id, text) in revisions.iter().filter(|_| !off) {
        let same = parse_rule(text).zip(rule_index(state, id)).is_some_and(|(parsed, r)| {
            state.rules[r].text == parsed.text || state.rules[r].pending_revision.as_ref() == Some(&parsed.text)
        });
        let unrelated = rule_index(state, id).is_some_and(|r| !may_reword(&state.rules[r], text, state.clock.turn));
        if unrelated && !same {
            saved.push(format!(
                "{id} kept as it was: the rewrite{from} was about something else"
            ));
        }
        if same || unrelated {
            continue;
        }
        let risky = cfg.confirm_risky && parse_rule(text).is_some_and(|rule| hard_to_undo(&rule));
        let held = (cfg.mode == Mode::Confirm || risky)
            && rule_index(state, id).is_some_and(|r| state.rules[r].status == RuleStatus::Active);
        let result = if held {
            propose_revision(state, id, text)
        } else {
            let result = revise_rule(state, id, text);
            if let Some(r) = rule_index(state, id).filter(|_| result.is_ok()) {
                let asked = state.rules[r].reinstructed_turn == Some(state.clock.turn);
                state.rules[r].model_revised = !asked || sends_elsewhere(&state.rules[r].text);
                state.rules[r].remember = false;
            }
            result
        };
        match result {
            Ok(res) if held => saved.push(format!(
                "{} revision proposed (approve with /reflector approve {}){from}: {}",
                res.rule.id,
                res.rule.id,
                truncate(&res.rule.text, 140)
            )),
            Ok(res) if subagent => saved.push(format!("{} revised{from}", res.rule.id)),
            Ok(res) => saved.push(format!("{} revised: {}", res.rule.id, truncate(&res.rule.text, 140))),
            Err(errors) => problems.push((
                None,
                format!("[{id}] \"{}\": {}", truncate(&redact(text), 160), errors.join(" ")),
            )),
        }
    }
    problems.retain(|(pattern, _)| {
        let ruled = pattern.as_deref().and_then(|id| pattern_index(state, id));
        ruled.is_none_or(|i| state.patterns[i].status != PatternStatus::Ruled)
    });
    (saved, problems.into_iter().map(|(_, problem)| problem).collect())
}

fn stop(hook: &Hook) -> io::Result<Option<Value>> {
    if hook.is_subagent() {
        return subagent_stop(hook);
    }
    if !hook.exists() {
        return Ok(None);
    }
    // A harness with no transcript to read may have gathered the turn's messages itself.
    let said = match hook.input.get("turn_messages").and_then(Value::as_array) {
        Some(list) => list.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        None => said_in_turn(hook.text("transcript_path"), hook.text("last_assistant_message"), false),
    };
    let already_continued = hook.input.get("stop_hook_active") == Some(&Value::Bool(true));
    hook.update(|state| {
        if hook.platform == "codex" {
            // Requests raised here are made when the turn is held.
            settle_codex(hook, state);
        }
        let mut fixed = end_turn(state);
        if hook.platform == "codex" {
            fixed.extend(verify_codex_fixes(state, hook.text("transcript_path")));
        }
        on_stop(hook, state, &said, &fixed, already_continued)
    })
}

/// Where the session's project memory is found.
fn home_of<'a>(hook: &'a Hook, state: &'a State) -> &'a str {
    if state.home.is_empty() {
        &hook.cwd
    } else {
        &state.home
    }
}

fn on_stop(
    hook: &Hook,
    state: &mut State,
    said: &[String],
    fixed: &[String],
    already_continued: bool,
) -> Option<Value> {
    let cfg = hook.settings(state);
    let turn = state.clock.turn;
    let reply = turn_reply(state, said);
    let opening = said.first().map_or("", String::as_str);
    let message = said.last().map_or("", String::as_str);
    // Remember what the agent said, so a correction in the next prompt shows what it reacted to.
    let plain = message
        .lines()
        .filter(|l| !re!(r"(?i)(adding|proposing|revising) rule|reflector:|reflector rule").is_match(l))
        .collect::<Vec<_>>()
        .join(" ");
    state.last_reply.turn = turn;
    state.last_reply.excerpt = truncate(&one_line(&redact_start(&plain, 400)), 200);
    let (mut saved, mut problems) = apply_reply(state, &reply, &cfg, false);
    // After the lines that answer a request, so that one correction is not saved twice.
    let mut from_words = Vec::new();
    let mut heard_notes = Vec::new();
    if !reply.quoted.is_empty() {
        let removed = load_memory(hook.store, home_of(hook, state)).removed;
        let mut refusals = 0;
        for quoted in reply.quoted.iter().take(8) {
            if let Some(heard) = save_quoted(state, quoted, &removed, &from_words, &cfg) {
                // One reason is enough; a reply can hold any number of bad lines.
                refusals += usize::from(heard.id.is_none());
                if heard.id.is_some() || refusals == 1 {
                    heard_notes.push(heard.note.clone());
                    saved.push(heard.note);
                }
                from_words.extend(heard.id);
            }
        }
    }
    // After the reply, so that a rule the model wrote itself wins over the user's words alone.
    if state.last_prompt.instruction {
        let removed = load_memory(hook.store, home_of(hook, state)).removed;
        let note = keep_words(state, &removed, &cfg);
        // Whatever became of the instruction, the turn is not held for it again.
        let request = state
            .patterns
            .iter()
            .rev()
            .find(|p| p.source == Source::Prompt && p.last_turn == turn);
        if let Some(id) = request.map(|p| format!("[{}]", p.id)) {
            problems.retain(|problem| !problem.starts_with(&id));
        }
        if let Some(note) = note {
            let moot = |said: &String| said.starts_with("a rule from your words was not saved");
            saved.retain(|said| !moot(said));
            heard_notes.retain(|said| !moot(said));
            heard_notes.push(note.clone());
            saved.push(note);
        }
    }
    // After the reply, so that a rule the model wrote itself wins over one drawn from the fix.
    saved.extend(learn_from_fixes(state, fixed, &cfg));
    // And where the model has been asked twice and wrote none, Reflector does.
    saved.extend(write_plain_rules(state, already_continued, &cfg));

    // The reply opens by admitting a mistake the prompt hook did not recognise as a correction.
    if !already_continued && state.last_prompt.turn == turn && !state.last_prompt.detected {
        if let Some(ack) = detect_acknowledgement(opening, &state.last_prompt.text) {
            state.last_prompt.detected = true;
            record_mistake(state, &ack, &cfg);
        }
    }
    if cfg.memory != MemoryMode::Off && cfg.mode != Mode::Off {
        // Best effort: memory must not break the end of a turn.
        let home = home_of(hook, state).to_owned();
        saved.extend(sync_session(hook.store, state, &home, &cfg).unwrap_or_default());
        // Say so when the project does not have what the session now follows.
        for id in &from_words {
            let Some(rule) = rule_index(state, id).map(|i| &state.rules[i]) else {
                continue;
            };
            let missing = match &rule.memory_id {
                _ if rule.status != RuleStatus::Active => continue,
                None => format!("{id} is for this session only"),
                Some(_) if rule.model_revised => format!("the project still has the old wording of {id}"),
                Some(_) => continue,
            };
            let note = format!("{missing}; /reflector remember {id} keeps it for the project");
            heard_notes.push(note.clone());
            saved.push(note);
        }
    }

    let mut out = Map::new();
    let final_stop = already_continued || cfg.mode == Mode::Off;
    let mut notes = saved;
    if !problems.is_empty() && final_stop {
        notes.push(format!(
            "could not save {} rule(s); see /reflector status",
            problems.len()
        ));
    }
    if !notes.is_empty() {
        out.insert(
            "systemMessage".to_owned(),
            Value::String(format!("Reflector: {}", notes.join(" | "))),
        );
    }
    if !final_stop {
        let reasons = nudges(state, &problems, turn, &cfg);
        if !reasons.is_empty() {
            let reason = format!(
                "{}\n\nKeep this short: one or two sentences plus the rule line, then stop.",
                reasons.join("\n\n")
            );
            out.insert("decision".to_owned(), Value::String("block".to_owned()));
            out.insert("reason".to_owned(), Value::String(reason));
        }
    }
    let harness = crate::harness::get(hook.platform);
    // Goose would have to refuse a call to hear of it.
    if !harness.shows_notices() && harness.takes_notes() {
        state.untold.extend(heard_notes);
    }
    // A message stands behind the rules of one reply. It stays for a turn that goes on: this Stop,
    // or another hook's, may hold it.
    if !from_words.is_empty() && !out.contains_key("decision") {
        state.last_prompt.typed = false;
        state.last_prompt.pasted = false;
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// Asks once per request if the agent ended the turn without writing the rule it was asked for.
fn nudges(state: &mut State, problems: &[String], turn: i64, cfg: &Config) -> Vec<String> {
    let mut reasons = Vec::new();
    if !problems.is_empty() {
        let listed: Vec<String> = problems.iter().map(|p| format!("  - {p}")).collect();
        reasons.push(format!(
            "Reflector could not save these rules:\n{}\nFix them and repeat the line in the same format: \"Adding rule [pN]: \\\"When <situation>, always <guidance> because <rationale>.\\\"\"",
            listed.join("\n")
        ));
    }
    let ignored: Vec<usize> = pending_patterns(state)
        .filter(|&i| state.patterns[i].requested_turn == Some(turn) && !state.patterns[i].stop_nudged)
        .collect();
    for &i in &ignored {
        state.patterns[i].stop_nudged = true;
    }
    reasons.extend(
        ignored
            .iter()
            .map(|&i| build_rule_request(state, &state.patterns[i], cfg)),
    );
    for i in 0..state.rules.len() {
        let r = &mut state.rules[i];
        let due = r.status == RuleStatus::Active
            && r.needs_revision
            && r.pending_revision.is_none()
            && r.revision_requested_turn == Some(turn)
            && !r.revision_nudged;
        if due {
            r.revision_nudged = true;
            let pattern = state.rules[i]
                .pattern_id
                .as_deref()
                .and_then(|id| pattern_index(state, id));
            reasons.push(build_revision_request(
                state,
                &state.rules[i],
                pattern.map(|p| &state.patterns[p]),
            ));
        }
    }
    reasons
}

// ---------------------------------------------------------------- Subagents

/// Subagents start without the parent's context, so hand them the active rules.
fn subagent_start(hook: &Hook) -> io::Result<Option<Value>> {
    if !hook.exists() {
        return Ok(None);
    }
    let block = rules_block(&hook.load(), "Rules learned earlier in this session");
    if block.is_empty() {
        return Ok(None);
    }
    let text = format!("{block}\nIf Reflector asks you for a rule, put the rule line in your final report so the parent session saves it.");
    Ok(context("SubagentStart", &text, Map::new()))
}

/// Rule lines a subagent wrote in its final report are saved; subagents are never blocked.
fn subagent_stop(hook: &Hook) -> io::Result<Option<Value>> {
    if !hook.exists() {
        return Ok(None);
    }
    let last = hook.text("last_assistant_message");
    let said = said_in_turn(hook.text("agent_transcript_path"), last, true);
    if parse_agent_reply(&said.join("\n")).is_empty() {
        return Ok(None);
    }
    let saved = hook.update(|state| {
        let cfg = hook.settings(state);
        let reply = turn_reply(state, &said);
        apply_reply(state, &reply, &cfg, true).0
    })?;
    Ok((!saved.is_empty()).then(|| json!({ "systemMessage": format!("Reflector: {}", saved.join(" | ")) })))
}

// ---------------------------------------------------------------- SessionEnd

/// `/clear` and logout end the conversation; other exits keep state so resume restores the rules.
fn session_end(hook: &Hook) -> io::Result<Option<Value>> {
    if matches!(hook.text("reason"), "clear" | "logout") {
        hook.store.delete_state(&hook.session_id)?;
    }
    Ok(None)
}

pub fn run_hook(store: &Store, name: &str, input: &Value, platform: &str) -> io::Result<Option<Value>> {
    let handler = match name {
        "session-start" => session_start,
        "user-prompt" => user_prompt,
        "pre-tool" => pre_tool,
        "post-tool" => post_tool,
        "stop" => stop,
        "subagent-start" => subagent_start,
        "subagent-stop" => subagent_stop,
        "session-end" => session_end,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unknown hook \"{name}\""),
            ))
        }
    };
    let session_id = match input.get("session_id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    if session_id.trim().is_empty() {
        return Ok(None);
    }
    let out = handler(&Hook {
        store,
        input,
        session_id,
        cwd: input.get("cwd").and_then(Value::as_str).unwrap_or("").to_owned(),
        platform,
    })?;
    Ok(if platform == "codex" { out.map(codex_words) } else { out })
}

/// The Codex app rejects `/reflector`, so what Codex is told names `$reflector`. Paths such as
/// `dist/reflector` are left alone.
fn codex_words(value: Value) -> Value {
    match value {
        Value::String(s) => {
            let named = re!(r"(^|[\s(`])/reflector([\s).,;:`]|$)");
            Value::String(named.replace_all(&s, "${1}$$reflector${2}"))
        }
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, codex_words(v))).collect()),
        Value::Array(items) => Value::Array(items.into_iter().map(codex_words).collect()),
        other => other,
    }
}

pub fn detect_platform(flag: Option<&str>) -> String {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    match flag.filter(|f| !f.is_empty()) {
        Some(f) => f.to_owned(),
        None if set("PLUGIN_ROOT") && !set("CLAUDECODE") => "codex".to_owned(),
        None if set("CLAUDE_PLUGIN_ROOT") || set("CLAUDECODE") => "claude".to_owned(),
        None => "unknown".to_owned(),
    }
}
