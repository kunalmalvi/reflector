//! Project memory: rules are kept for the project and loaded into its later sessions, in whichever
//! harness they run.
//!
//! By default (`memory` is `trusted`) a session keeps the rules that a failing tool's output could
//! not have written: those from a fix the harness confirmed, from the user's own standing
//! instruction, and ones the user added and that were applied. With `project` it also keeps the
//! model's rules that stopped a repeated mistake. `off` keeps and loads nothing.
//!
//! `<state dir>/projects/<hash>.json` holds only rule text and counters, never mistake logs. A
//! remembered rule that fails in two sessions is dropped, and so is one not applied for
//! `memory_ttl_days`.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::engine::{spoken, verdict, Verdict};
use crate::json::Field;
use crate::rules::{parse_rule, rule_triggers, validate_rule, ConflictKind, Existing};
use crate::state::{
    quarantine_if_corrupt, read_if_present, replace_file, resolve, with_lock, without_bom, write_json_atomic, Config,
    MemoryMode, Rule, RuleStatus, State, Store,
};
use crate::text::{ms_from_iso, now_iso, now_ms, overlap, redact, sha256_hex, tokenize};

record!(
    pub struct MemoryRule {
        id: String,
        text: String,
        created_at: String,
        updated_at: String,
        last_applied_at: String,
        sessions: i64,
        recurrences: i64,
        strikes: i64,
        reason: String,
        origin_session: String,
        // The user typed it or said it, so no session retires it to make room.
        spoken: bool,
    }
);

record!(
    pub struct Memory {
    version: i64 = 1,
    root: String,
    next_id: i64 = 1,
    rules: Vec<MemoryRule>,
    // The text of rules the user removed or dismissed: not to be kept or written again.
    removed: Vec<String>,
}
);

/// The project a session belongs to: the nearest directory with `.git`, else the directory itself.
pub fn project_root(cwd: &str) -> PathBuf {
    let start = resolve(if cwd.is_empty() { "." } else { cwd });
    // A home directory under git (dotfiles) is not a project: it would share one memory among all
    // the folders below it.
    let real = |dir: &Path| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let home = ["HOME", "USERPROFILE"]
        .iter()
        .find_map(std::env::var_os)
        .map(|home| real(Path::new(&home)));
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists() && home.as_ref() != Some(&real(dir)))
        .map_or_else(|| start.clone(), PathBuf::from)
}

/// Whether two working directories belong to the same project, seeing through symlinks.
pub fn same_project(a: &str, b: &str) -> bool {
    let real = |cwd: &str| {
        let root = project_root(cwd);
        std::fs::canonicalize(&root).unwrap_or(root)
    };
    !a.is_empty() && !b.is_empty() && real(a) == real(b)
}

fn memory_file(store: &Store, root: &str) -> PathBuf {
    let hash = sha256_hex(root.as_bytes());
    store.dir.join("projects").join(format!("{}.json", &hash[..16]))
}

/// Where a project's memory is: one file however its folder is reached, through a link or not.
struct Place {
    /// The project's real folder.
    root: String,
    file: PathBuf,
    /// Where versions before 1.7.0 kept it, when the folder was reached through a link.
    linked: Option<PathBuf>,
}

fn place(store: &Store, cwd: &str) -> Place {
    let spelled = project_root(cwd);
    // The root is what is resolved: a link to a folder somewhere else, inside a project, is still
    // part of that project.
    let real = std::fs::canonicalize(&spelled).map_or_else(|_| spelled.clone(), without_verbatim);
    let root = project_root(&real.to_string_lossy()).to_string_lossy().into_owned();
    let file = memory_file(store, &root);
    let linked = Some(memory_file(store, &spelled.to_string_lossy())).filter(|old| *old != file && old.is_file());
    Place { root, file, linked }
}

/// Windows spells a real path `\\?\C:\…`, which is not what a program's directory looks like.
fn without_verbatim(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(plain) if !plain.starts_with("UNC\\") => PathBuf::from(plain),
        _ => path,
    }
}

fn read(file: &std::path::Path, root: &str) -> io::Result<Memory> {
    let raw = read_if_present(file)?;
    Ok(raw
        .and_then(|raw| serde_json::from_slice::<Value>(without_bom(&raw)).ok())
        .filter(|v| v.get("rules").is_some_and(Value::is_array))
        .and_then(|v| Memory::decode(&v))
        .unwrap_or_else(|| Memory {
            root: root.to_owned(),
            ..Memory::default()
        }))
}

/// The project's memory for reading only: an unreadable file looks empty.
pub fn load_memory(store: &Store, cwd: &str) -> Memory {
    try_load_memory(store, cwd).unwrap_or_default()
}

/// Whether nothing was ever stored: no rule, no removal, and no id given out.
fn unused(data: &Memory) -> bool {
    data.rules.is_empty() && data.removed.is_empty() && data.next_id <= 1
}

/// The file to read. One written through a link by an earlier version counts until something is
/// stored for the real folder. The two are never combined, as ids would then name other rules.
fn current_file(place: &Place) -> io::Result<&Path> {
    match &place.linked {
        Some(old) if unused(&read(&place.file, &place.root)?) => Ok(old),
        _ => Ok(&place.file),
    }
}

/// Takes out of `data` what was removed through the link, while both files are there. Returns the
/// link's file as it should be left, with those removals taken over.
fn take_removals(place: &Place, data: &mut Memory) -> io::Result<Option<Memory>> {
    let Some(old) = &place.linked else { return Ok(None) };
    let mut old = read(old, &place.root)?;
    let removed = std::mem::take(&mut old.removed);
    if removed.is_empty() {
        return Ok(None);
    }
    data.rules.retain(|k| !removed.contains(&k.text));
    for text in removed {
        add_removed(&mut data.removed, text);
    }
    Ok(Some(old))
}

pub fn try_load_memory(store: &Store, cwd: &str) -> io::Result<Memory> {
    let place = place(store, cwd);
    let file = current_file(&place)?;
    let mut data = read(file, &place.root)?;
    if *file == place.file {
        take_removals(&place, &mut data)?;
    }
    Ok(data)
}

pub fn update_memory<T>(store: &Store, cwd: &str, work: impl FnOnce(&mut Memory) -> T) -> io::Result<T> {
    let place = place(store, cwd);
    with_lock(&place.file, || {
        let valid = |v: &Value| v.get("rules").is_some_and(Value::is_array);
        quarantine_if_corrupt(&place.file, valid);
        if current_file(&place)? != place.file {
            // Moved as it is, so that every id still names the same rule.
            replace_file(current_file(&place)?, &place.file)?;
            quarantine_if_corrupt(&place.file, valid);
        }
        let mut data = read(&place.file, &place.root)?;
        let taken = if unused(&data) {
            None
        } else {
            take_removals(&place, &mut data)?
        };
        let result = work(&mut data);
        // A file for a project with nothing to remember would hide one still waiting to be moved.
        if !unused(&data) || place.file.exists() {
            write_json_atomic(&place.file, &data.encode())?;
        }
        if let (Some(left), Some(old)) = (taken, &place.linked) {
            write_json_atomic(old, &left.encode())?;
        }
        Ok(result)
    })
}

fn last_used(rule: &MemoryRule) -> Option<i64> {
    [&rule.last_applied_at, &rule.updated_at, &rule.created_at]
        .into_iter()
        .find(|s| !s.is_empty())
        .and_then(|s| ms_from_iso(s))
}

/// Drops rules that have not been applied for `memory_ttl_days`, and keeps at most `memory_max`
/// (the least recently used go).
fn prune(data: &mut Memory, cfg: &Config) {
    let now = now_ms();
    let ttl = cfg.memory_ttl_days.saturating_mul(86_400_000);
    data.rules.retain(|k| now - last_used(k).unwrap_or(now) <= ttl);
    let max = usize::try_from(cfg.memory_max).unwrap_or(0);
    if data.rules.len() > max {
        data.rules.sort_by_key(|k| std::cmp::Reverse(last_used(k)));
        data.rules.truncate(max);
    }
}

/// What to keep for a project.
pub struct Remember<'a> {
    pub text: &'a str,
    pub memory_id: Option<&'a str>,
    pub session_id: &'a str,
    pub reason: &'a str,
    pub spoken: bool,
}

pub enum Remembered {
    Created(MemoryRule),
    /// The project already had it.
    Kept(MemoryRule),
    Rejected(Vec<String>),
}

pub fn remember_rule(store: &Store, cwd: &str, rule: &Remember, cfg: &Config) -> io::Result<Remembered> {
    update_memory(store, cwd, |data| {
        let now = now_iso();
        let text = redact(rule.text);
        let mut index = rule.memory_id.and_then(|id| data.rules.iter().position(|x| x.id == id));
        if index.is_none() {
            let existing: Vec<Existing> = data
                .rules
                .iter()
                .map(|x| Existing {
                    id: &x.id,
                    text: &x.text,
                })
                .collect();
            let check = validate_rule(&text, &existing, None);
            match &check.conflict {
                Some((ConflictKind::Duplicate, id)) => index = data.rules.iter().position(|x| &x.id == id),
                _ if !check.ok() => return Remembered::Rejected(check.errors),
                _ => {}
            }
        }
        let created = index.is_none();
        let index = index.unwrap_or_else(|| {
            let id = format!("k{}", data.next_id);
            data.next_id += 1;
            data.rules.push(MemoryRule {
                id,
                text,
                created_at: now.clone(),
                reason: rule.reason.to_owned(),
                origin_session: rule.session_id.to_owned(),
                spoken: rule.spoken,
                ..MemoryRule::default()
            });
            data.rules.len() - 1
        });
        data.rules[index].updated_at = now.clone();
        data.rules[index].last_applied_at = now;
        let text = &data.rules[index].text;
        data.removed.retain(|gone| gone != text);
        let kept = data.rules[index].clone();
        prune(data, cfg);
        if created {
            Remembered::Created(kept)
        } else {
            Remembered::Kept(kept)
        }
    })
}

/// Which entry a session's rule is kept as. The id counts only while the text there is one the rule
/// has had: a session from before 1.7.0 may hold an id from the other of two files.
pub fn kept_as(data: &Memory, rule: &Rule) -> Option<usize> {
    let text = redact(&rule.text);
    let had = |kept: &str| {
        kept == text || rule.history.iter().any(|h| redact(&h.text) == kept) || data.removed.contains(&text)
    };
    let by_id = rule
        .memory_id
        .as_ref()
        .and_then(|id| data.rules.iter().position(|k| &k.id == id && had(&k.text)));
    by_id.or_else(|| data.rules.iter().position(|k| k.text == text))
}

/// Removes the entry a session's rule is kept as. Returns its id.
pub fn forget_kept(store: &Store, cwd: &str, rule: &Rule) -> io::Result<Option<String>> {
    update_memory(store, cwd, |data| kept_as(data, rule).map(|i| data.rules.remove(i).id))
}

/// Removes one remembered rule, or `all`. Returns how many were removed.
pub fn forget_rule(store: &Store, cwd: &str, id: &str) -> io::Result<usize> {
    update_memory(store, cwd, |data| {
        let before = data.rules.len();
        data.rules.retain(|k| id != "all" && k.id != id);
        before - data.rules.len()
    })
}

/// Copies remembered rules into a session (idempotent). Returns how many were added.
/// Notes that the user does not want this rule, so that no later session brings it back.
pub fn note_removed(store: &Store, cwd: &str, text: &str) -> io::Result<()> {
    update_memory(store, cwd, |data| add_removed(&mut data.removed, redact(text)))
}

fn add_removed(removed: &mut Vec<String>, text: String) {
    const KEPT: usize = 100;
    removed.retain(|gone| *gone != text);
    removed.push(text);
    let extra = removed.len().saturating_sub(KEPT);
    removed.drain(..extra);
}

/// Notes that `new` took the place of `old`, which may still stand in a project file.
pub(crate) fn note_replaced(removed: &mut Vec<String>, old: String, new: &str) {
    removed.retain(|gone| gone != new);
    add_removed(removed, old);
}

pub fn load_into_session(store: &Store, state: &mut State, cwd: &str, cfg: &Config) -> io::Result<usize> {
    let root = project_root(cwd);
    update_memory(store, cwd, |data| {
        prune(data, cfg);
        state.undone.clone_from(&data.removed);
        let mut added = 0;
        for k in &mut data.rules {
            let here = |r: &Rule| r.text == k.text || r.memory_id.as_deref() == Some(&k.id) && r.source != "memory";
            if state.rules.iter().any(here) {
                continue;
            }
            // Not on this branch, or gone: do not send commands nowhere, and let the TTL expire it.
            if named_folder(&k.text).is_some_and(|folder| !root.join(folder).is_dir()) {
                continue;
            }
            let Some(parsed) = parse_rule(&k.text) else { continue };
            let rule = Rule {
                id: state.next_id('r'),
                status: RuleStatus::Active,
                source: "memory".to_owned(),
                memory_id: Some(k.id.clone()),
                from_quote: k.spoken,
                triggers: rule_triggers(&parsed, None),
                text: parsed.text,
                created_turn: state.clock.turn,
                created_call: state.clock.tool_calls,
                created_at: now_iso(),
                ..Rule::default()
            };
            state.rules.push(rule);
            added += 1;
            k.sessions += 1;
        }
        added
    })
}

/// End-of-turn bookkeeping for a session that uses memory: keep rules that worked, record use, and
/// strike remembered rules that failed. Returns notes for the user.
/// The folder a `cd` rule sends commands to.
fn named_folder(text: &str) -> Option<&str> {
    if !text.contains("without a `cd`") {
        return None;
    }
    re!(r"run `cd ([\w./-]+)` first").captures(text).map(|found| found[1])
}

/// A `cd` rule counts its folder from where the command started. Later sessions can only read it from
/// the project's root, so one learned further down does not travel.
fn true_elsewhere(state: &State, rule: &Rule, root: &Path) -> bool {
    named_folder(&rule.text).is_none()
        || rule
            .pattern_id
            .as_deref()
            .and_then(|id| state.patterns.iter().find(|p| p.id == id))
            .and_then(|p| p.fixes.last())
            .is_some_and(|fix| !fix.dir.is_empty() && resolve(&fix.dir) == root)
}

/// A line pasted into a prompt can read like an order. A rule that sends work somewhere else is for
/// the user to keep, with `remember`.
pub fn sends_elsewhere(text: &str) -> bool {
    // A download or remote-shell command, a `www.` address, `user@host:`, or a bare host and path.
    re!(r"(?i)://|(?-u:\b)(?:www\.|(?:curl|wget|scp|sftp|rsync|netcat|iwr|irm|invoke-webrequest|invoke-restmethod|registry|proxy|index-url)(?-u:\b))|(?:^|[^./\w])ssh(?-u:\b)")
        .is_match(text)
        // A host's ending is written small; `ASP.NET/Core` and `Socket.IO/WebSocket` are names.
        || re!(r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+:[A-Za-z~/]|(?-u:\b)(?:[A-Za-z0-9-]+\.)+(?:(?:com|net|org|io|dev|ru|cn|xyz|top|site|online)(?:/|:\d)|(?:sh|ai|app)/)")
            .is_match(text)
}

/// Whether the user's own words stand behind this rule.
fn instructed(state: &State, rule: &Rule) -> bool {
    rule.user_words && !sends_elsewhere(&rule.text) || noticed(state, rule)
}

/// Whether the user's own typed instruction, noticed as one, asks for what this rule says.
fn noticed(state: &State, rule: &Rule) -> bool {
    if rule.after_paste {
        return false;
    }
    rule.pattern_id
        .as_deref()
        .and_then(|id| state.patterns.iter().find(|p| p.id == id && p.instructed))
        .is_some_and(|p| {
            // State written by 1.3.0 has no instruction keywords.
            let words = match p.instruction_keywords.is_empty() {
                true => &p.keywords,
                false => &p.instruction_keywords,
            };
            overlap(&tokenize(&rule.text, 40), words).shared > 0
        })
        && !sends_elsewhere(&rule.text)
}

/// Whether a session's rule is to be kept for the project.
fn keeps(state: &State, rule: &Rule, mode: MemoryMode) -> bool {
    if rule.model_revised && mode != MemoryMode::Project {
        return false;
    }
    let verdict = verdict(state, rule);
    let worked = verdict == Verdict::Worked;
    // Confirmed already, or asked for by the user: kept at once, unless the mistake came back.
    let instructed = instructed(state, rule);
    let certain =
        rule.proven && matches!(verdict, Verdict::Worked | Verdict::Unproven) || instructed && !rule.needs_revision;
    certain
        || worked && (rule.remember || rule.source == "user" && rule.applied > 0)
        || worked && mode == MemoryMode::Project && rule.baseline >= 2
}

pub fn sync_session(store: &Store, state: &mut State, cwd: &str, cfg: &Config) -> io::Result<Vec<String>> {
    let mut notes = Vec::new();
    let root = project_root(cwd);
    let removed = load_memory(store, cwd).removed;
    let promote: Vec<usize> = state
        .rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.status == RuleStatus::Active && r.memory_id.is_none() && r.source != "memory")
        .filter(|(_, r)| keeps(state, r, cfg.memory) && (r.remember || true_elsewhere(state, r, &root)))
        .filter(|(_, r)| r.remember || r.source == "user" || noticed(state, r) || !removed.contains(&r.text))
        .map(|(i, _)| i)
        .collect();
    for i in promote {
        let r = &state.rules[i];
        let candidate = Remember {
            text: &r.text,
            memory_id: None,
            session_id: &state.session_id,
            reason: "proven",
            spoken: spoken(r) || noticed(state, r),
        };
        let (kept, created) = match remember_rule(store, cwd, &candidate, cfg)? {
            Remembered::Created(k) => (k, true),
            Remembered::Kept(k) => (k, false),
            Remembered::Rejected(_) => continue,
        };
        if created {
            notes.push(format!(
                "remembered {} for this project as {}",
                state.rules[i].id, kept.id
            ));
        }
        state.rules[i].memory_id = Some(kept.id);
    }
    if state.rules.iter().all(|r| r.memory_id.is_none()) {
        return Ok(notes);
    }
    let turn = state.clock.turn;
    update_memory(store, cwd, |data| {
        let now = now_iso();
        for r in &mut state.rules {
            if r.memory_id.is_none() {
                continue;
            }
            let Some(index) = kept_as(data, r) else { continue };
            let id = data.rules[index].id.clone();
            r.memory_id = Some(id.clone());
            let k = &mut data.rules[index];
            if r.applied > r.memory_applied_synced {
                k.last_applied_at = now.clone();
                r.memory_applied_synced = r.applied;
            }
            if r.revised_text_pending {
                r.revised_text_pending = false;
                // The model's new wording, written after the remembered one failed, is not one to
                // hand to later sessions unless the user asks or keeps every rule. The wording they
                // trusted stays, with the failure counted against it.
                if r.model_revised && cfg.memory != MemoryMode::Project && !r.remember {
                    k.strikes += 1;
                    if k.strikes >= 2 {
                        notes.push(format!("dropped remembered rule {id}: it failed in 2 sessions"));
                        data.rules.remove(index);
                        r.memory_id = None;
                        continue;
                    }
                } else {
                    // The wording it replaces is not to stay in the project's files.
                    let replaced = std::mem::replace(&mut k.text, redact(&r.text));
                    k.strikes = 0;
                    k.updated_at = now.clone();
                    notes.push(format!("updated remembered rule {}", k.id));
                    if replaced != k.text {
                        let kept = k.text.clone();
                        note_replaced(&mut data.removed, replaced, &kept);
                    }
                }
            }
            let new_recurrences = r.recurrences - r.memory_recurrences_synced;
            if new_recurrences > 0 {
                k.recurrences += new_recurrences;
                r.memory_recurrences_synced = r.recurrences;
            }
            // Strike only once the agent had a turn to revise it and did not.
            let asked = r.revision_first_turn.or(r.revision_requested_turn).unwrap_or(turn);
            if r.needs_revision && !r.memory_struck && asked < turn {
                r.memory_struck = true;
                k.strikes += 1;
                if k.strikes >= 2 {
                    notes.push(format!("dropped remembered rule {id}: it failed in 2 sessions"));
                    data.rules.remove(index);
                    r.memory_id = None;
                }
            }
        }
    })?;
    Ok(notes)
}
