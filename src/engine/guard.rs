//! Checks before a tool call (preflight, stale edits, thrashing) and the log of recent calls used
//! to learn which retry fixed a failure.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use super::messages::same_program;
use super::normalize_file_key;
use crate::detect::{
    call_targets, changes_directory, only_looks, own_status, shell_commands, CallTargets, Joint, WRAPPERS,
};
use crate::state::{Attempt, Call, Config, Fix, OpenFailure, Pattern, PatternStatus, Preflight, State};
use crate::text::{fnv1a_hex, plural, truncate};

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

/// Whether `fix` ran what had failed: not a narrower thing that happens to pass, another command,
/// or the same one told to check or protect less.
pub fn is_real_fix(pattern: &Pattern, fix: &Fix) -> bool {
    // The same command with nothing done in between: it is flaky, and nothing fixed it.
    let flaky = !fix.failed_command.is_empty()
        && fix.failed_command == fix.worked_command
        && (fix.clean || fix.between.is_empty());
    // A tool that is not a shell has no command; `same_target` has seen to it being the same file.
    !fix.masked && !flaky && (fix.failed_command.is_empty() || reruns(pattern, fix))
}

/// The latest fix worth telling.
pub fn last_fix(pattern: &Pattern) -> Option<&Fix> {
    pattern.fixes.iter().rev().find(|f| is_real_fix(pattern, f))
}

/// A command of a line, taken apart.
struct Step {
    env: Vec<String>,
    /// The program and its arguments, without wrappers such as `time` and without redirections.
    words: Vec<String>,
    /// Run as another user.
    raised: bool,
}

impl Step {
    fn program(&self) -> &str {
        let first = self.words.first().map_or("", String::as_str);
        first.rsplit(['/', '\\']).next().unwrap_or(first)
    }

    /// `cd` and the like, which say where and with what the next command runs.
    fn is_setup(&self) -> bool {
        matches!(
            self.words.first().map(String::as_str),
            Some("cd" | "pushd" | "popd" | "export" | "source" | "." | "set" | "unset")
        )
    }
}

/// Programs a pipeline may end in that only cut down what was printed.
const FILTERS: &[&str] = &[
    "tail", "head", "grep", "tee", "cat", "less", "more", "wc", "sed", "awk", "sort", "uniq",
];

/// The commands of a line that do something, with what only shapes the output left out. `None` if
/// the line cannot be read, or was cut short when stored.
fn steps(line: &str) -> Option<Vec<Step>> {
    if line.ends_with('…') {
        return None;
    }
    let mut steps = Vec::new();
    let mut instead = false;
    for (joint, words) in shell_commands(line)? {
        // What follows `||`, and its pipeline, runs only if the command before it failed.
        instead = joint == Joint::Or || instead && joint == Joint::Pipe;
        if instead {
            continue;
        }
        let mut words = words.into_iter().peekable();
        let mut step = Step {
            env: Vec::new(),
            words: Vec::new(),
            raised: false,
        };
        while let Some(word) = words.next() {
            if step.words.is_empty() {
                if re!(r"^[A-Za-z_][A-Za-z0-9_]*=").is_match(&word) {
                    step.env.push(word);
                    continue;
                }
                step.raised |= matches!(word.as_str(), "sudo" | "doas");
                if WRAPPERS.contains(&word.as_str()) || word == "doas" {
                    while words
                        .next_if(|w| w.starts_with('-') || re!(r"^\d+[smh]?$").is_match(w))
                        .is_some()
                    {}
                    continue;
                }
            }
            if re!(r"^[0-9&]*[<>]").is_match(&word) {
                // `> log` names its file in the next word.
                if word.ends_with(['<', '>']) {
                    words.next();
                }
                continue;
            }
            step.words.push(word);
        }
        let filter = joint == Joint::Pipe && FILTERS.contains(&step.program());
        if !(filter || step.words.is_empty() && step.env.is_empty()) {
            steps.push(step);
        }
    }
    Some(steps)
}

/// Variables that say where to look or how to report. Any other that a fix adds may change what a
/// command checks, deletes or trusts, whatever its name suggests.
const SETTINGS: &[&str] = &[
    "APP_ENV",
    "CGO_ENABLED",
    "DEBUG",
    "DJANGO_SETTINGS_MODULE",
    "ENV",
    "GOPATH",
    "JAVA_HOME",
    "LANG",
    "LC_ALL",
    "NODE_ENV",
    "NODE_PATH",
    "PORT",
    "PYTHONPATH",
    "RAILS_ENV",
    "RUST_BACKTRACE",
    "TZ",
];

/// Whether a `NAME=value` may be added to a command. Pointing it at production is never a fix.
fn harmless_setting(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, value)| {
        SETTINGS.contains(&name) && !value.is_empty() && !re!(r"(?i)prod|live").is_match(value)
    })
}

/// What a command may need done before it can work.
const PREREQUISITES: &[&[&str]] = &[
    &["npm", "install"],
    &["npm", "ci"],
    &["npm", "run", "build"],
    &["pnpm", "install"],
    &["pnpm", "build"],
    &["pnpm", "run", "build"],
    &["yarn", "install"],
    &["yarn", "build"],
    &["bun", "install"],
    &["pip", "install", "-r"],
    &["pip3", "install", "-r"],
    &["uv", "sync"],
    &["poetry", "install"],
    &["bundle", "install"],
    &["composer", "install"],
    &["go", "mod", "download"],
    &["go", "build"],
    &["cargo", "build"],
    &["mkdir"],
    &["docker", "compose", "up"],
    &["docker-compose", "up"],
];

fn prerequisite(step: &Step) -> bool {
    if step.raised || !step.env.iter().all(|v| harmless_setting(v)) {
        return false;
    }
    let words: Vec<&str> = step.words.iter().map(String::as_str).collect();
    // A make target can be anything, so only the usual ways of preparing count.
    if let Some((&"make", targets)) = words.split_first() {
        return targets
            .iter()
            .all(|t| matches!(*t, "build" | "deps" | "setup" | "install" | "generate"));
    }
    PREREQUISITES.iter().any(|p| {
        words.starts_with(p) && {
            // Restoring what the project lists, not adding to it.
            let restores = matches!(
                p[0],
                "npm" | "pnpm" | "yarn" | "bun" | "uv" | "poetry" | "bundle" | "composer"
            ) && p.last() != Some(&"build");
            words[p.len()..].iter().all(|w| {
                matches!(
                    *w,
                    "-d" | "--build" | "--wait" | "--frozen-lockfile" | "--frozen" | "-q" | "--quiet"
                ) || !restores && !w.starts_with('-')
            })
        }
    })
}

/// The number of words that belong to a flag that may be added to `program` when running a command
/// again: flags that say where to look or how long to wait. `None` for any other flag.
fn addable(program: &str, flag: &str) -> Option<usize> {
    let (name, given) = flag.split_once('=').map_or((flag, false), |(name, _)| (name, true));
    let values = match (program, name) {
        // `-v` removes volumes in `docker compose down` and asks `make` for its version.
        ("pytest" | "go" | "cargo" | "curl" | "ssh" | "rsync", "-v")
        | (_, "--verbose" | "--no-cache" | "--no-color" | "--no-pager" | "--no-daemon" | "--")
        | (_, "--legacy-peer-deps" | "--prefer-offline" | "--offline")
        | ("pip" | "pip3", "--user")
        | ("mkdir", "-p" | "--parents")
        | ("cp", "-r" | "-R" | "--recursive") => 0,
        (_, "--prefix" | "--cwd" | "--rootdir" | "--workdir" | "--env-file" | "--directory")
        | (_, "--color" | "--timeout" | "--testTimeout" | "--test-threads")
        | ("git" | "make", "-C")
        | ("make" | "docker-compose" | "kubectl", "-f")
        | ("docker-compose", "--file")
        | ("kubectl", "-n" | "--namespace" | "--context")
        | ("psql", "-h" | "-p" | "-U" | "-d")
        | ("mysql", "-h" | "-P" | "-u") => 1,
        ("git", "-u" | "--set-upstream") => 2,
        _ => return None,
    };
    Some(if given { 0 } else { values })
}

/// `-f` names a file to these; elsewhere in Docker it means "by force".
fn docker_file(step: &Step, flag: &str) -> bool {
    step.program() == "docker"
        && matches!(step.words.get(1).map(String::as_str), Some("build" | "compose"))
        && matches!(flag, "-f" | "--file")
}

/// Whether `worked` asks of the program what `failed` asked, with at most harmless additions.
fn same_step(failed: &Step, worked: &Step, missing: bool) -> bool {
    let (old, new) = (failed.program(), worked.program());
    if old != new && !(missing && same_program(old, new)) {
        return false;
    }
    if worked.raised && !failed.raised
        || failed.env.iter().any(|v| !worked.env.contains(v))
        || worked
            .env
            .iter()
            .any(|v| !failed.env.contains(v) && !harmless_setting(v))
    {
        return false;
    }
    // Every word of the failed command again and in order; whatever else is there must be harmless.
    let mut wanted = failed.words.iter().skip(1).peekable();
    let mut run = worked.words.iter().skip(1).peekable();
    while let Some(word) = run.next() {
        if wanted.next_if(|w| *w == word).is_some() {
            continue;
        }
        if word.starts_with('-') {
            let Some(values) = addable(old, word).or_else(|| docker_file(failed, word).then_some(1)) else {
                return false;
            };
            for _ in 0..values {
                if run
                    .next_if(|v| wanted.peek() != Some(v) && !v.starts_with('-'))
                    .is_none()
                {
                    break;
                }
            }
        } else if !harmless_setting(word) {
            return false;
        }
    }
    wanted.next().is_none()
}

fn reruns(pattern: &Pattern, fix: &Fix) -> bool {
    let (Some(failed), Some(worked)) = (steps(&fix.failed_command), steps(&fix.worked_command)) else {
        return false;
    };
    let (setup, work): (Vec<&Step>, Vec<&Step>) = failed.iter().partition(|s| s.is_setup());
    let (new_setup, new_work): (Vec<&Step>, Vec<&Step>) = worked.iter().partition(|s| s.is_setup());
    let same = |a: &Step, b: &Step| a.words == b.words && a.env == b.env;
    // Another folder is another target, unless the folder was what was wrong.
    if pattern.subtype != "wrong_path" && !setup.iter().all(|s| new_setup.iter().any(|n| same(s, n))) {
        return false;
    }
    let added_setup = new_setup.iter().filter(|n| !setup.iter().any(|s| same(s, n)));
    let safe_setup = |s: &Step| match s.words.first().map(String::as_str) {
        Some("export") => s.words[1..].iter().all(|w| harmless_setting(w)),
        Some("set" | "unset") => false,
        _ => true,
    };
    let missing = pattern.subtype == "missing_command";
    !work.is_empty()
        && added_setup.into_iter().all(|s| safe_setup(s))
        && work.iter().all(|f| new_work.iter().any(|w| same_step(f, w, missing)))
        && new_work
            .iter()
            .all(|w| prerequisite(w) || work.iter().any(|f| same_step(f, w, missing)))
}

/// What a call does, so that the same command written another way is known again: `cd .`, where
/// its output goes and how much of it is shown make no difference.
pub(crate) fn work_key(command: &str, input_hash: &str) -> String {
    let work: Vec<String> = steps(command)
        .unwrap_or_default()
        .iter()
        .filter(|s| s.words != ["cd", "."])
        .map(|s| format!("{}|{}|{}", s.raised, s.env.join(" "), s.words.join(" ")))
        .collect();
    if work.is_empty() {
        input_hash.to_owned()
    } else {
        fnv1a_hex(&work.join("\n"))
    }
}

/// The key of the latest call with this input.
pub(crate) fn key_of(state: &State, input_hash: &str) -> String {
    let call = state.recent_calls.iter().rev().find(|c| c.input_hash == input_hash);
    call.map(|c| c.work.clone())
        .filter(|work| !work.is_empty())
        .unwrap_or_else(|| input_hash.to_owned())
}

/// Notes that the call about to run may change files or services.
pub(crate) fn note_change(state: &mut State, work: &str) {
    if state.last_change_hash != work {
        state.other_change_call = state.last_change_call;
        work.clone_into(&mut state.last_change_hash);
    }
    state.last_change_call = state.clock.tool_calls;
}

/// Whether anything that could matter has happened since call number `call`. Doing `work` again
/// changes nothing by itself.
pub(crate) fn changed_since(state: &State, call: i64, work: &str) -> bool {
    let other = if state.last_change_hash == work {
        state.other_change_call
    } else {
        state.last_change_call
    };
    state.last_write_call > call || other > call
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
    // Running something again after an edit, a build or an install is normal.
    if changed_since(state, failed.call, &key_of(state, input_hash)) {
        return None;
    }
    let this_turn = failed.turn == state.clock.turn;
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
    lines.push(
        if this_turn {
            "  No files were changed since then, so it will most likely fail the same way."
        } else {
            // The user may have started a service or changed something in another window.
            "  Reflector saw no change since then. Unless something changed outside, it will fail the same way."
        }
        .to_owned(),
    );
    if let Some(fix) = pattern.and_then(last_fix) {
        lines.push(format!("  What worked before: {}", truncate(&fix.worked, 140)));
    }
    lines.push("  Change the call or fix the cause first.".to_owned());
    let immediate =
        state.recent_calls.len() >= 2 && state.recent_calls[state.recent_calls.len() - 2].call == failed.call;
    // Deny once per failure: the cause may since have been fixed where Reflector cannot see it.
    let block = cfg.preflight == Preflight::Block && failed.count >= 2 && immediate && this_turn && !failed.blocked;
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
fn failure_run<'a>(calls: &'a [Call], call_id: &str) -> Vec<&'a Call> {
    // A search that found nothing neither adds to a run nor ends it.
    let calls: Vec<&Call> = calls.iter().filter(|c| !c.probe).collect();
    let found = (!call_id.is_empty())
        .then(|| calls.iter().position(|c| c.id == call_id))
        .flatten();
    let Some(at) = found.or_else(|| calls.iter().rposition(|c| c.failed)) else {
        return Vec::new();
    };
    if !calls[at].failed {
        return Vec::new();
    }
    let in_run = |c: &Call| c.failed && c.turn == calls[at].turn;
    let from = calls[..at].iter().rposition(|c| !in_run(c)).map_or(0, |i| i + 1);
    let to = calls[at..]
        .iter()
        .position(|c| !in_run(c))
        .map_or(calls.len(), |i| at + i);
    calls[from..to].to_vec()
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
        work: work_key(&targets.command, new.input_hash),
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
        if state.last_unsafe_call == dropped.call {
            state.last_unsafe_call = state
                .recent_calls
                .iter()
                .rev()
                .find(|c| !only_looks(&c.tool, &c.command))
                .map_or(0, |c| c.call);
        }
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
