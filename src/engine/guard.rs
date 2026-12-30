//! Checks before a tool call (preflight, stale edits, thrashing) and the log of recent calls used
//! to learn which retry fixed a failure.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use super::normalize_file_key;
use crate::detect::{call_targets, changes_directory, only_looks, own_status, CallTargets};
use crate::state::{Attempt, Call, Config, Fix, OpenFailure, Pattern, PatternStatus, Preflight, State};
use crate::text::{plural, truncate};

pub struct Guard {
    pub text: String,
    /// Deny the call (`preflight block`).
    pub block: bool,
}

pub fn note_file_read(state: &mut State, files: &[String]) {
    for file in files {
        let key = normalize_file_key(file);
        if !key.is_empty() {
            state.files_read.insert(key, state.clock.tool_calls);
        }
    }
}

/// Codex has no Read tool and agents often read through the shell, so `cat`, `sed -n`, `rg`,
/// `Get-Content` and similar count as reading a file whose edit failed.
pub fn note_shell_read(state: &mut State, command: &str) {
    if state.edit_failures.is_empty() || command.is_empty() {
        return;
    }
    let failed: Vec<String> = state.edit_failures.keys().cloned().collect();
    for segment in re!(r"&&|\|\||[;|\n]").split(command) {
        let part = re!(r"\s*2>\s*(&1|/dev/null)").replace_all(segment, "");
        let part = part.trim();
        let reads = re!(
            r"^(?:(?:cat|head|tail|sed|nl|less|more|bat|rg|grep|awk|git\s+(?:diff|show))|(?i:get-content|gc|type|select-string|sls))(?-u:\b)"
        );
        if !reads.is_match(part) || part.contains('>') || re!(r"^sed(?-u:\b).*\s(-[a-z]*i|--in-place)").is_match(part) {
            continue;
        }
        let words: Vec<String> = part
            .split_whitespace()
            .map(|w| {
                let w = w.strip_prefix(['"', '\'']).unwrap_or(w);
                normalize_file_key(w.strip_suffix(['"', '\'']).unwrap_or(w))
            })
            .filter(|w| !w.is_empty())
            .collect();
        for key in &failed {
            let named = words
                .iter()
                .any(|w| w == key || w.ends_with(&format!("/{key}")) || key.ends_with(&format!("/{w}")));
            if named {
                note_file_read(state, std::slice::from_ref(key));
            }
        }
    }
}

/// Stops a file that failed an edit from being edited again without being read first.
pub fn stale_edit_guard(state: &mut State, tool: &str, input: &Value, cfg: &Config) -> Option<Guard> {
    if cfg.preflight == Preflight::Off || !cfg.stale_edit_guard {
        return None;
    }
    if !is_edit_tool(tool) {
        return None;
    }
    for file in call_targets(tool, input).files {
        let key = normalize_file_key(&file);
        let read_at = state.files_read.get(&key).copied().unwrap_or(0);
        let Some(failure) = state.edit_failures.get_mut(&key) else {
            continue;
        };
        if read_at > failure.call {
            continue;
        }
        let parts: Vec<&str> = key.split('/').collect();
        let short = parts[parts.len().saturating_sub(2)..].join("/");
        let text = format!(
            "[Reflector] Stale-edit guard: {tool} on `{short}` failed earlier ({}, turn {}) and the file has not been Read since.\n  Read `{short}` first and copy the exact lines from the fresh file contents before retrying {tool}.",
            failure.subtype, failure.turn
        );
        // Deny once per failed edit, so the guard can never lock a file for the session.
        let block = cfg.preflight == Preflight::Block && !failure.blocked;
        failure.blocked |= block;
        return Some(Guard { text, block });
    }
    None
}

/// The latest fix that ran what had failed, not merely another command of the same program.
pub fn last_fix(pattern: &Pattern) -> Option<&Fix> {
    pattern.fixes.iter().rev().find(|f| {
        f.failed_command
            .split_whitespace()
            .skip(1)
            .filter(|w| !w.starts_with('-'))
            .all(|w| f.worked_command.split_whitespace().any(|x| x == w))
    })
}

/// Has this exact call already failed, with nothing changed since?
pub fn preflight_check(state: &mut State, input_hash: &str, dir: &str, cfg: &Config) -> Option<Guard> {
    if cfg.preflight == Preflight::Off || input_hash.is_empty() {
        return None;
    }
    let failed = state.failed_calls.get(input_hash)?;
    // A shell that has since moved runs the same words on other files.
    if !failed.dir.is_empty() && !dir.is_empty() && failed.dir != dir {
        return None;
    }
    let pattern = state.patterns.iter().find(|p| p.id == failed.pattern_id);
    if pattern.is_some_and(|p| p.status == PatternStatus::Dismissed) {
        return None;
    }
    let nothing_changed = state.last_write_call <= failed.call;
    // Running something again after editing is normal; only flag it when no file was written.
    if !nothing_changed {
        return None;
    }
    let times = if failed.count == 1 {
        "once".to_owned()
    } else {
        format!("{} time{}", failed.count, plural(failed.count as usize))
    };
    let reason = if failed.error.is_empty() {
        &failed.summary
    } else {
        &failed.error
    };
    let mut lines = vec![format!(
        "[Reflector] This exact call already failed {times} (last at turn {}): {}",
        failed.turn,
        truncate(reason, 160)
    )];
    lines.push("  No files were changed since then, so it will most likely fail the same way.".to_owned());
    if let Some(fix) = pattern.and_then(last_fix) {
        lines.push(format!("  What worked before: {}", truncate(&fix.worked, 140)));
    }
    lines.push("  Change the call or fix the cause first.".to_owned());
    let immediate =
        state.recent_calls.len() >= 2 && state.recent_calls[state.recent_calls.len() - 2].call == failed.call;
    // Deny once per failure: the cause may since have been fixed where Reflector cannot see it.
    let block = cfg.preflight == Preflight::Block && failed.count >= 2 && immediate && !failed.blocked;
    if block {
        if let Some(failed) = state.failed_calls.get_mut(input_hash) {
            failed.blocked = true;
        }
    }
    Some(Guard {
        text: lines.join("\n"),
        block,
    })
}

/// Consecutive failed calls around the one that just failed. Claude Code reports no success events,
/// so the run is read from the call log: any call without a failure breaks it.
fn failure_run<'a>(calls: &'a [Call], call_id: &str) -> &'a [Call] {
    let found = (!call_id.is_empty())
        .then(|| calls.iter().position(|c| c.id == call_id))
        .flatten();
    let Some(at) = found.or_else(|| calls.iter().rposition(|c| c.failed)) else {
        return &[];
    };
    if !calls[at].failed {
        return &[];
    }
    let in_run = |c: &Call| c.failed && c.turn == calls[at].turn;
    let from = calls[..at].iter().rposition(|c| !in_run(c)).map_or(0, |i| i + 1);
    let to = calls[at..]
        .iter()
        .position(|c| !in_run(c))
        .map_or(calls.len(), |i| at + i);
    &calls[from..to]
}

/// Circuit breaker for several tool failures in a row (guessing).
pub fn check_thrash(state: &mut State, cfg: &Config, call_id: &str) -> Option<String> {
    let limit = cfg.thrash_threshold;
    if limit < 2 {
        return None;
    }
    let run = failure_run(&state.recent_calls, call_id);
    let streak = run.len() as i64;
    if streak < limit || state.clock.tool_calls - state.last_thrash_call < limit {
        return None;
    }
    let recent: Vec<String> = run[run.len() - limit as usize..]
        .iter()
        .map(|c| truncate(&c.summary, 70))
        .collect();
    state.last_thrash_call = state.clock.tool_calls;
    state.thrash_alerts += 1;
    Some(format!(
        "[Reflector] Thrash breaker: {streak} consecutive tool failures ({}).\n  Pause and change strategy before the next call: inspect the full error message, verify file paths/working directory/environment fresh, or ask the user if constraints are unclear.",
        recent.join(" -> ")
    ))
}

// ---------------------------------------------------------------- learning what fixed a failure

fn first_word(s: &str) -> &str {
    s.split(' ').next().unwrap_or("")
}

/// `files` are those of `call`, as a set: a patch may name very many.
fn same_target(open: &OpenFailure, call: &CallTargets, files: &HashSet<&String>) -> bool {
    if !open.tool.eq_ignore_ascii_case(&call.tool) {
        return false;
    }
    if !open.head.is_empty() {
        return first_word(&call.head) == first_word(&open.head);
    }
    if !open.files.is_empty() {
        return open.files.iter().any(|f| files.contains(f));
    }
    true
}

/// Whether a result event with `id` and `hash` is about the call recorded as `attempt`. Some
/// harnesses give no id, or give it only with the result.
pub fn is_about(attempt: &Attempt, id: &str, hash: &str) -> bool {
    if !id.is_empty() && !attempt.id.is_empty() {
        attempt.id == id
    } else {
        !hash.is_empty() && attempt.input_hash == hash
    }
}

/// A call that is about to run, as the hook describes it.
pub struct Announced<'a> {
    pub id: &'a str,
    /// The subagent making it; empty for the main agent.
    pub agent: &'a str,
    pub targets: &'a CallTargets,
    pub summary: &'a str,
    /// The command as it may be stored: redacted, on one line.
    pub command: &'a str,
    pub input_hash: &'a str,
    pub dir: &'a str,
}

/// Remembers a call about to run and, if it retries an open failure, tracks it as a candidate fix.
pub fn note_call(state: &mut State, new: &Announced) {
    let &Announced {
        agent,
        targets,
        command,
        ..
    } = new;
    let call = Call {
        after_cd: state.shell_moved,
        dir: new.dir.to_owned(),
        input_hash: new.input_hash.to_owned(),
        id: new.id.to_owned(),
        agent: agent.to_owned(),
        call: state.clock.tool_calls,
        turn: state.clock.turn,
        tool: targets.tool.clone(),
        head: targets.head.clone(),
        files: targets.files.clone(),
        summary: new.summary.to_owned(),
        command: command.to_owned(),
        ..Call::default()
    };
    let files: HashSet<&String> = targets.files.iter().collect();
    // Claude Code reports where its shell is, and Codex starts a new one for each call. Elsewhere a
    // `cd` may still be in force without the hook's directory showing it.
    let directory_known = matches!(state.platform.as_str(), "claude" | "codex") || !call.after_cd;
    for p in &state.patterns {
        let Some(open) = &p.open else { continue };
        // A missing program is fixed by another one with the same arguments.
        let replaced = p.subtype == "missing_command"
            && open.command.split_once(' ').map(|c| c.1) == command.split_once(' ').map(|c| c.1)
            && !command.is_empty();
        if p.status == PatternStatus::Dismissed
            || open.agent != agent
            || !(same_target(open, targets, &files) || replaced)
        {
            continue;
        }
        state.attempts.retain(|a| a.pattern_id != p.id);
        state.attempts.push(Attempt {
            pattern_id: p.id.clone(),
            id: call.id.clone(),
            call: call.call,
            summary: call.summary.clone(),
            command: call.command.clone(),
            input_hash: call.input_hash.clone(),
            clean: open.turn == call.turn && state.last_write_call <= open.call && state.last_unsafe_call <= open.call,
            masked: !own_status(&targets.command),
            // A directory is only worth naming when both calls started at the project's root.
            dir: if directory_known && open.dir == call.dir && at_root(state, &call.dir) {
                call.dir.clone()
            } else {
                String::new()
            },
            ..Attempt::default()
        });
    }
    if !only_looks(&targets.tool, &targets.command) {
        state.last_unsafe_call = call.call;
    }
    state.shell_moved |= changes_directory(&targets.command);
    state.recent_calls.push(call);
}

/// Where the session started, or the top of a repository.
pub(crate) fn at_root(state: &State, dir: &str) -> bool {
    !dir.is_empty() && (dir == state.home.trim_end_matches(['/', '\\']) || Path::new(dir).join(".git").exists())
}

/// A call Reflector denied never runs, so it must not count as a success or become a learned fix.
pub fn drop_call(state: &mut State) {
    if let Some(dropped) = state.recent_calls.pop() {
        state.attempts.retain(|a| a.call != dropped.call);
    }
}

/// A failure arrived for this call, so it was not a fix.
pub fn mark_call_failed(state: &mut State, tool_use_id: &str, tool: &str, input_hash: &str) {
    let calls = &mut state.recent_calls;
    let found = calls
        .iter()
        .rposition(|c| !tool_use_id.is_empty() && c.id == tool_use_id)
        .or_else(|| {
            calls
                .iter()
                .rposition(|c| !c.failed && !input_hash.is_empty() && c.input_hash == input_hash)
        })
        .or_else(|| {
            calls
                .iter()
                .rposition(|c| !c.failed && tool_use_id.is_empty() && c.tool == tool)
        });
    if let Some(i) = found {
        calls[i].failed = true;
    }
    state.attempts.retain(|a| !is_about(a, tool_use_id, input_hash));
}

/// A call that worked no longer counts as failed, and an edit that worked clears its file.
pub fn forget_failures(state: &mut State, attempt: &Attempt) {
    let Some(call) = state.recent_calls.iter().find(|c| c.call == attempt.call) else {
        return;
    };
    let (hash, edited) = (
        call.input_hash.clone(),
        is_edit_tool(&call.tool).then(|| call.files.clone()),
    );
    state.failed_calls.remove(&hash);
    for file in edited.unwrap_or_default() {
        state.edit_failures.remove(&normalize_file_key(&file));
    }
}

fn is_edit_tool(tool: &str) -> bool {
    re!(r"(?i)^(edit|multiedit|str_replace|notebookedit|apply_patch)$").is_match(tool)
}

/// Ends a turn: attempts seen to work become fixes, and the rest are forgotten. Silence is not
/// success, since a call that was refused, cancelled or is still running reports nothing.
pub fn end_turn(state: &mut State) -> Vec<String> {
    let fixed = confirm_attempts(state, |_, a| a.seen);
    state.attempts.clear();
    fixed
}

/// Records as fixes the attempts `succeeded` accepts.
/// Returns the patterns that got a fix.
pub fn confirm_attempts(state: &mut State, succeeded: impl Fn(&State, &Attempt) -> bool) -> Vec<String> {
    let (confirmed, waiting): (Vec<Attempt>, Vec<Attempt>) = std::mem::take(&mut state.attempts)
        .into_iter()
        .partition(|a| succeeded(state, a));
    state.attempts = waiting;
    let turn = state.clock.turn;
    let mut fixed = Vec::new();
    for a in confirmed {
        forget_failures(state, &a);
        let Some(p) = state.patterns.iter_mut().find(|p| p.id == a.pattern_id) else {
            continue;
        };
        let Some(open) = &p.open else { continue };
        // A success that neither runs the failed command again nor swaps its program, such as
        // `npm run` after `npm test`, leaves the failure open for the retry that follows.
        let related = open.command.is_empty()
            || a.command.ends_with(&open.command)
            || a.command.split_once(' ').map(|c| c.1) == open.command.split_once(' ').map(|c| c.1);
        let open = open.clone();
        if related {
            p.open = None;
        }
        let between: Vec<String> = state
            .recent_calls
            .iter()
            .filter(|c| c.call > open.call && c.call < a.call)
            .map(|c| c.summary.clone())
            .collect();
        fixed.push(p.id.clone());
        p.fixes.push(Fix {
            call_id: a.id.clone(),
            clean: a.clean,
            verified: a.verified,
            masked: a.masked,
            dir: a.dir,
            failed: open.summary,
            worked: a.summary,
            failed_command: open.command,
            worked_command: a.command,
            between: between[between.len().saturating_sub(3)..].to_vec(),
            turn,
            ..Fix::default()
        });
        if p.fixes.len() > 3 {
            p.fixes.drain(..p.fixes.len() - 3);
        }
    }
    fixed
}
