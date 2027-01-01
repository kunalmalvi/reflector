//! Session state, global config and file locking.
//!
//! Everything lives in one per-user state directory so hooks (which receive a session id on stdin)
//! and the CLI (which the agent or a slash command runs from a shell) always see the same files:
//!
//! ```text
//! $REFLECTOR_DATA_DIR  or  $XDG_STATE_HOME/reflector  or  ~/.local/state/reflector
//! (Windows: %LOCALAPPDATA%\reflector)
//!
//! config.json              user settings (mode, threshold, tracked types, ...)
//! latest.json              most recent session per working directory, for CLI calls without --session
//! sessions/<id>.json       one file per conversation; deleted on /clear and pruned after ttl_hours
//! projects/<hash>.json     remembered rules per project (see memory.rs)
//! ```
//!
//! Versions before 0.5.0 used a "reflector-ai-agent" directory; it is moved on first use.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Map, Value};

use crate::json::Field;
use crate::text::{now_iso, now_ms};

str_enum!(
    pub enum MistakeType {
        ToolUsage = "tool_usage",
        Reasoning = "reasoning",
        Code = "code",
        Recall = "recall",
    }
);

str_enum!(
    /// `auto`: the agent writes and activates rules; `confirm`: rules wait for approval;
    /// `off`: mistakes are tracked only.
    pub enum Mode {
        Auto = "auto",
        Confirm = "confirm",
        Off = "off",
    }
);

str_enum!(
    pub enum Preflight {
        Warn = "warn",
        Block = "block",
        Off = "off",
    }
);

str_enum!(
    pub enum Enforce {
        Block = "block",
        Warn = "warn",
        Off = "off",
    }
);

str_enum!(
    pub enum MemoryMode {
        Off = "off",
        // Keep for the project only what a failing tool's output could not have written.
        Trusted = "trusted",
        // Also keep the model's rules that stopped a repeated mistake.
        Project = "project",
    }
);

str_enum!(
    pub enum PatternStatus {
        Tracking = "tracking",
        Pending = "pending",
        Ruled = "ruled",
        Dismissed = "dismissed",
    }
);

str_enum!(
    pub enum RuleStatus {
        Active = "active",
        Proposed = "proposed",
        Removed = "removed",
        Retired = "retired",
        Rejected = "rejected",
    }
);

str_enum!(
    /// Who noticed the mistake: a hook from a tool result, the user's words, or the agent itself.
    pub enum Source {
        Tool = "tool",
        Prompt = "prompt",
        Agent = "agent",
    }
);

// ---------------------------------------------------------------- records

record!(
    pub struct SessionSettings {
        mode: Option<Mode>,
        threshold: Option<i64>,
    }
);

record!(
    pub struct Clock {
        turn: i64,
        tool_calls: i64,
    }
);

record!(pub struct Mistake {
    id: String,
    kind as "type": MistakeType,
    subtype: String,
    source: Source,
    pattern_id: String,
    turn: i64,
    tool_call: i64,
    at: String,
    description: String,
    evidence: String,
    signals: Vec<String>,
    error: String,
    call_summary: String,
    command: String,
    input_hash: String,
    tool_use_id: String,
    context: String,
});

record!(
    /// The latest failure of a pattern, waiting for a retry that works.
    pub struct OpenFailure {
        call: i64,
        turn: i64,
        id: String,
        tool: String,
        head: String,
        files: Vec<String>,
        summary: String,
        command: String,
        // The subagent that made the call; empty for the main agent.
        agent: String,
        // The directory the call started in.
        dir: String,
        // A shell command before this one changed directory.
        after_cd: bool,
    }
);

record!(
    pub struct Fix {
        failed: String,
        worked: String,
        failed_command: String,
        worked_command: String,
        between: Vec<String>,
        turn: i64,
        // No file was changed between the failure and the success.
        clean: bool,
        verified: bool,
        call_id: String,
        // A pipe, `;`, `||` or `&` hid how the command itself ended.
        masked: bool,
        // Where both the failed and the working call started, when that was the project's root.
        dir: String,
    }
);

record!(pub struct Pattern {
    id: String,
    source: Source,
    kind as "type": MistakeType,
    subtype: String,
    key: String,
    tool: String,
    command_head: String,
    fingerprint: String,
    keywords: Vec<String>,
    count: i64,
    first_turn: i64,
    last_turn: i64,
    mistake_ids: Vec<String>,
    status: PatternStatus,
    requested_turn: Option<i64>,
    requests: i64,
    stop_nudged: bool,
    rule_id: Option<String>,
    warned: bool,
    fixes: Vec<Fix>,
    open: Option<OpenFailure>,
    // The user undid a rule for this pattern, so Reflector no longer writes one by itself.
    no_auto: bool,
    // The user said how this is to be done ("never …", "from now on …").
    instructed: bool,
    instruction_keywords: Vec<String>,
});

record!(
    /// When a rule is relevant: prompt words, commands, tools, file types and paths.
    pub struct Triggers {
        keywords: Vec<String>,
        command_heads: Vec<String>,
        tools: Vec<String>,
        extensions: Vec<String>,
        paths: Vec<String>,
        // About a command run without choosing a directory; one that starts with `cd` is left alone.
        at_root: bool,
    }
);

record!(
    pub struct Revision {
        text: String,
        recurrences: i64,
        at: String,
    }
);

record!(
    pub struct Rule {
        id: String,
        text: String,
        status: RuleStatus,
        source: String,
        pattern_id: Option<String>,
        mistake_type: Option<MistakeType>,
        triggers: Triggers,
        created_turn: i64,
        created_call: i64,
        created_at: String,
        applied: i64,
        baseline: i64,
        recurrences: i64,
        needs_revision: bool,
        history: Vec<Revision>,
        memory_id: Option<String>,
        remember: bool,
        last_reminded_turn: Option<i64>,
        last_reminded_call: Option<i64>,
        last_recurrence_turn: Option<i64>,
        revision_requested_turn: Option<i64>,
        revision_first_turn: Option<i64>,
        revision_requests: i64,
        revision_nudged: bool,
        // A rewrite by the agent that waits for the user (confirm mode).
        pending_revision: Option<String>,
        revised_text_pending: bool,
        // Written by Reflector from a fix the harness confirmed.
        proven: bool,
        // Its present wording is the model's rewrite, not yet seen by the user.
        model_revised: bool,
        reinstructed_turn: Option<i64>,
        memory_applied_synced: i64,
        memory_recurrences_synced: i64,
        memory_struck: bool,
        // Written from words the user typed, which were most of that message, in a turn where
        // nothing had failed: kept for the project like a typed instruction.
        user_words: bool,
        // Written while the message held more than the user's own typing: nothing they type later
        // makes it their instruction.
        after_paste: bool,
        // Written from words quoted out of the user's message.
        from_quote: bool,
        // Written by Reflector from the kind of failure alone, because the model wrote none.
        plain: bool,
    }
);

record!(
    pub struct Injected {
    rules_hash: String,
    turn: i64 = -1,
}
);

record!(
    pub struct Call {
        id: String,
        call: i64,
        turn: i64,
        tool: String,
        head: String,
        files: Vec<String>,
        summary: String,
        command: String,
        failed: bool,
        input_hash: String,
        agent: String,
        // Its exit status has been looked up (Codex).
        settled: bool,
        // The directory it started in.
        dir: String,
        // A shell command before this one changed directory.
        after_cd: bool,
        // A look that found nothing: an answer, not one of a run of failures.
        probe: bool,
        // What it does, so that the same command written another way is known again.
        work: String,
    }
);

record!(pub struct FailedCall {
    count: i64,
    call: i64,
    turn: i64,
    kind as "type": MistakeType,
    pattern_id: String,
    error: String,
    summary: String,
    // Preflight has denied a retry of this failure.
    blocked: bool,
    // The directory it was run in.
    dir: String,
});

record!(
    pub struct EditFailure {
        call: i64,
        turn: i64,
        count: i64,
        subtype: String,
        error: String,
        blocked: bool,
        pattern_id: String,
    }
);

record!(
    pub struct LastPrompt {
    turn: i64 = -1,
    text: String,
    detected: bool,
    // The user typed how something is to be done from now on.
    instruction: bool,
    // Short and unwrapped enough to be the user's own words.
    typed: bool,
    // Too long or too wrapped for that.
    pasted: bool,
    // Its words are plainly about later tasks too.
    lasting: bool,
}
);

record!(
    pub struct LastReply {
    turn: i64 = -1,
    excerpt: String,
}
);

record!(
    /// A retry of a failed call; confirmed as a fix when no failure arrives for it.
    pub struct Attempt {
        pattern_id: String,
        id: String,
        call: i64,
        summary: String,
        command: String,
        input_hash: String,
        // The harness reported that the call ran and did not fail.
        seen: bool,
        // It also reported exit status 0, which is what a rule may be learned from.
        verified: bool,
        // Same turn, and every call since the failure could only look.
        clean: bool,
        // Its exit status may not be its own (see `Fix`).
        masked: bool,
        dir: String,
    }
);

record!(
    pub struct NextId {
    m: i64 = 1,
    p: i64 = 1,
    r: i64 = 1,
}
);

pub const STATE_VERSION: i64 = 3;

record!(
    pub struct State {
    version: i64 = STATE_VERSION,
    session_id: String,
    platform: String,
    cwd: String,
    created_at: String,
    updated_at: String,
    settings: SessionSettings,
    clock: Clock,
    seen_tool_use_ids: Vec<String>,
    mistakes: Vec<Mistake>,
    patterns: Vec<Pattern>,
    rules: Vec<Rule>,
    injected: Injected,
    next_id: NextId,
    recent_calls: Vec<Call>,
    failed_calls: BTreeMap<String, FailedCall>,
    files_read: BTreeMap<String, i64>,
    edit_failures: BTreeMap<String, EditFailure>,
    thrash_alerts: i64,
    last_thrash_call: i64 = -99,
    last_write_call: i64,
    // The last call that could have changed something.
    last_unsafe_call: i64,
    // The last call that may have changed files or services, which command it ran, and the last such
    // call by any other command. Kept apart from `recent_calls`, which holds only a few.
    last_change_call: i64,
    last_change_hash: String,
    other_change_call: i64,
    // The directory the session started in.
    home: String,
    // Rules the user removed in this project before: Reflector does not write them again.
    undone: Vec<String>,
    // Some command has changed directory, which a shell kept between calls remembers.
    shell_moved: bool,
    last_prompt: LastPrompt,
    // The turn in which the model was last told how to record a correction. 0: never.
    told_turn: i64,
    // The last turn in which a call failed.
    failed_turn: i64 = -1,
    // What was saved from the user's words where the harness cannot show them a notice.
    untold: Vec<String>,
    attempts: Vec<Attempt>,
    last_reply: LastReply,
    preflight_warned: Option<String>,
        // Calls already stopped for breaking a rule, as "rule:call": the same call again goes through.
        stopped: Vec<String>,
    // Text waiting for an event at which the harness can show it to the model.
    deferred: Vec<String>,
    // Text already given to the model by refusing a call.
    delivered: Vec<String>,
    // Calls refused and not yet made again (their input hashes).
    refused_calls: Vec<String>,
    // The turn whose end was last held back.
    continued_turn: i64 = -1,
    // Replies of the turn, from a harness whose Stop hook does not carry them.
    replies: Vec<String>,
}
);

impl State {
    pub fn new(session_id: &str, meta: &Meta) -> State {
        let now = now_iso();
        State {
            session_id: session_id.to_owned(),
            platform: meta.platform.clone().unwrap_or_else(|| "unknown".to_owned()),
            cwd: meta.cwd.clone().unwrap_or_else(current_dir),
            created_at: now.clone(),
            updated_at: now,
            ..State::default()
        }
    }

    pub fn next_id(&mut self, kind: char) -> String {
        let slot = match kind {
            'm' => &mut self.next_id.m,
            'p' => &mut self.next_id.p,
            _ => &mut self.next_id.r,
        };
        let n = *slot;
        *slot += 1;
        format!("{kind}{n}")
    }

    /// Forgets the oldest mistakes that happened once, then the oldest that happened more often, so
    /// that a long session stays quick. What a rule, a dismissal or an instruction stands on stays.
    fn trim_patterns(&mut self, max: usize) {
        for once in [true, false] {
            let mut spare = self.patterns.len().saturating_sub(max);
            self.patterns.retain(|p| {
                let needed = p.status != PatternStatus::Tracking || p.rule_id.is_some() || p.instructed || p.no_auto;
                let goes = spare > 0 && !needed && (!once || p.count <= 1);
                spare -= usize::from(goes);
                !goes
            });
        }
    }

    /// Keeps the file small.
    fn trim(&mut self) {
        fn cap<T>(v: &mut Vec<T>, max: usize) {
            if v.len() > max {
                v.drain(..v.len() - max);
            }
        }
        fn cap_oldest<T>(map: &mut BTreeMap<String, T>, max: usize, age: impl Fn(&T) -> i64) {
            if map.len() > max {
                let mut keys: Vec<(i64, String)> = map.iter().map(|(k, v)| (age(v), k.clone())).collect();
                keys.sort();
                for (_, key) in keys.into_iter().take(map.len() - max) {
                    map.remove(&key);
                }
            }
        }
        self.trim_patterns(200);
        cap(&mut self.seen_tool_use_ids, 300);
        cap(&mut self.mistakes, 500);
        cap(&mut self.recent_calls, 20);
        cap(&mut self.attempts, 20);
        cap(&mut self.refused_calls, 16);
        cap_oldest(&mut self.failed_calls, 100, |f| f.call);
        cap_oldest(&mut self.files_read, 120, |call| *call);
        cap_oldest(&mut self.edit_failures, 60, |e| e.call);
    }
}

// ---------------------------------------------------------------- config

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub mode: Mode,
    /// Occurrences of the same pattern before a rule is requested.
    pub threshold: i64,
    /// Learn sooner when the evidence is strong, and directly from a proven fix.
    pub smart: bool,
    /// A rule the model wrote that asks for something hard to undo, or seems to say the opposite of
    /// the words it quotes, waits for the user's approval.
    pub confirm_risky: bool,
    pub track: BTreeMap<String, bool>,
    /// Per-type overrides of `threshold`.
    pub thresholds: BTreeMap<String, i64>,
    /// Inject a matching rule right before a tool call it applies to.
    pub reminders: bool,
    pub preflight: Preflight,
    /// What happens to a tool call that breaks a rule: stopped once, warned about, or nothing.
    pub enforce: Enforce,
    pub stale_edit_guard: bool,
    /// Consecutive tool failures before asking for a strategy change (0 = off).
    pub thrash_threshold: i64,
    /// Active rules per session; the least-used automatic rule is retired beyond this.
    pub max_rules: i64,
    pub ttl_hours: i64,
    pub memory: MemoryMode,
    pub memory_max: i64,
    pub memory_ttl_days: i64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: Mode::Auto,
            threshold: 3,
            smart: true,
            confirm_risky: true,
            track: MistakeType::ALL.iter().map(|t| (t.as_str().to_owned(), true)).collect(),
            thresholds: BTreeMap::new(),
            reminders: true,
            preflight: Preflight::Warn,
            enforce: Enforce::Block,
            stale_edit_guard: true,
            thrash_threshold: 3,
            max_rules: 12,
            ttl_hours: 72,
            memory: MemoryMode::Trusted,
            memory_max: 20,
            memory_ttl_days: 30,
        }
    }
}

impl Config {
    fn from_stored(stored: &Map<String, Value>) -> Config {
        let mut cfg = Config::default();
        macro_rules! read {
            ($($field:ident),*) => {$(
                if let Some(v) = stored.get(stringify!($field)).and_then(Field::decode) {
                    cfg.$field = v;
                }
            )*};
        }
        read!(
            mode,
            threshold,
            thresholds,
            reminders,
            preflight,
            stale_edit_guard,
            thrash_threshold
        );
        read!(max_rules, ttl_hours, memory, memory_max, memory_ttl_days, smart);
        read!(confirm_risky, enforce);
        if let Some(track) = stored.get("track").and_then(BTreeMap::<String, bool>::decode) {
            cfg.track.extend(track);
        }
        cfg
    }

    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        macro_rules! write {
            ($($field:ident),*) => {$( map.insert(stringify!($field).to_owned(), self.$field.encode()); )*};
        }
        write!(
            mode,
            threshold,
            track, thresholds, reminders, preflight, stale_edit_guard
        );
        write!(
            thrash_threshold,
            max_rules,
            ttl_hours, memory, memory_max, memory_ttl_days, smart
        );
        write!(confirm_risky, enforce);
        Value::Object(map)
    }

    pub fn tracks(&self, kind: MistakeType) -> bool {
        self.track.get(kind.as_str()).copied().unwrap_or(true)
    }

    pub fn threshold_for(&self, kind: MistakeType) -> i64 {
        match self.thresholds.get(kind.as_str()) {
            Some(&n) if n >= 2 => n,
            _ => self.threshold,
        }
    }

    /// Session-level overrides (from `mode` and `threshold`) win over the global config.
    pub fn for_session(&self, state: &State) -> Config {
        let mut cfg = self.clone();
        if let Some(mode) = state.settings.mode {
            cfg.mode = mode;
        }
        if let Some(threshold) = state.settings.threshold.filter(|&n| n > 0) {
            cfg.threshold = threshold;
            // A session-wide threshold replaces the per-type overrides.
            cfg.thresholds.clear();
        }
        cfg
    }
}

// ---------------------------------------------------------------- paths

pub fn current_dir() -> String {
    std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_owned())
}

/// Absolute path with `.` and `..` removed, without touching the file system (no symlink lookup).
pub fn resolve(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        PathBuf::from(current_dir()).join(path)
    };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

const DIR_NAME: &str = "reflector";
const LEGACY_DIR_NAME: &str = "reflector-ai-agent";

/// Moves the pre-0.5.0 directory to the new name once. If the move fails (for example another
/// process holds it), the old directory stays in use so no rules or settings are lost.
pub fn migrate_legacy_dir(base: &Path) -> PathBuf {
    let current = base.join(DIR_NAME);
    let legacy = base.join(LEGACY_DIR_NAME);
    if current.exists() || !legacy.exists() {
        return current;
    }
    match fs::rename(&legacy, &current) {
        Ok(()) => current,
        Err(_) => legacy,
    }
}

fn env_text(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

// ---------------------------------------------------------------- files

pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

pub fn temp_path(file: &Path) -> PathBuf {
    let mut name: OsString = file.as_os_str().to_owned();
    name.push(format!(".{}.{}.tmp", std::process::id(), now_ms()));
    PathBuf::from(name)
}

fn suffixed(file: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = file.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Windows refuses to replace a file that another process has open for a moment, so retry.
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempt = 0;
    loop {
        match fs::rename(from, to) {
            Err(e) if attempt < 20 && e.kind() == io::ErrorKind::PermissionDenied => {
                attempt += 1;
                thread::sleep(Duration::from_millis(10));
            }
            result => {
                if result.is_err() {
                    let _ = fs::remove_file(from);
                }
                return result;
            }
        }
    }
}

pub fn write_json_atomic(file: &Path, value: &Value) -> io::Result<()> {
    use std::io::Write;
    let text = serde_json::to_string_pretty(value)?;
    if let Some(dir) = file.parent() {
        create_private_dir(dir)?;
    }
    let tmp = temp_path(file);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&tmp).and_then(|mut out| {
        out.write_all(text.as_bytes())?;
        out.write_all(b"\n")
    });
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    replace_file(&tmp, file)
}

/// The contents of a file, or `None` if there is none. A file that is there but cannot be read is an
/// error: taking it for empty would replace it, losing what it holds.
pub fn read_if_present(file: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(file) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io::Error::new(e.kind(), format!("cannot read {}: {e}", file.display()))),
    }
}

/// Some editors on Windows start a UTF-8 file with a byte order mark, which JSON does not allow.
pub(crate) fn without_bom(raw: &[u8]) -> &[u8] {
    raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw)
}

/// Whether a settings file holds something that cannot be understood. An empty one holds nothing.
pub(crate) fn unreadable_settings(raw: &[u8]) -> bool {
    parse_object(raw).is_none() && !without_bom(raw).iter().all(u8::is_ascii_whitespace)
}

fn parse_object(raw: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice(without_bom(raw)) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// The JSON object in a file; empty if there is no file or it holds something else.
fn read_object(file: &Path) -> io::Result<Map<String, Value>> {
    Ok(read_if_present(file)?
        .and_then(|raw| parse_object(&raw))
        .unwrap_or_default())
}

pub fn read_json_object(file: &Path) -> Option<Map<String, Value>> {
    parse_object(&fs::read(file).ok()?)
}

/// Moves an unparsable file aside before it is written again, so its contents can be recovered.
pub fn quarantine_if_corrupt(file: &Path, is_valid: impl Fn(&Value) -> bool) {
    let Ok(raw) = fs::read(file) else { return };
    if serde_json::from_slice::<Value>(without_bom(&raw)).is_ok_and(|v| is_valid(&v)) {
        return;
    }
    let _ = fs::rename(file, suffixed(file, &format!(".corrupt-{}", now_ms())));
}

/// How long a waiter puts up with a lock under which nothing gets written.
const STALL: Duration = Duration::from_millis(2500);
/// The longest wait in any case, however busy the queue.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// Waits for the lock while the holders make progress, which shows as `file` being written. Many
/// hooks in a queue on a slow machine may take long in all; one stuck holder is given up on soon.
fn lock_within(lock: fs::File, file: &Path, stall: Duration) -> io::Result<fs::File> {
    match lock.try_lock() {
        Ok(()) => return Ok(lock),
        Err(fs::TryLockError::WouldBlock) => {}
        Err(fs::TryLockError::Error(e)) => return Err(e),
    }
    // A thread does the blocking wait, so that the system wakes it as soon as the lock is free. If
    // it gets the lock after we stopped waiting, sending fails and drops, and so releases, the lock.
    let (send, receive) = mpsc::channel();
    thread::Builder::new().spawn(move || send.send(lock.lock().map(|()| lock)))?;
    let stamp = || fs::metadata(file).ok().map(|m| (m.modified().ok(), m.len()));
    let started = Instant::now();
    let (mut last, mut since) = (stamp(), started);
    loop {
        match receive.recv_timeout(Duration::from_millis(50)) {
            Ok(locked) => return locked,
            Err(RecvTimeoutError::Disconnected) => return Err(io::Error::other("could not lock")),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = stamp();
        if now != last {
            (last, since) = (now, Instant::now());
        }
        if since.elapsed() >= stall || started.elapsed() >= LONGEST_WAIT {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} is locked by another process", file.display()),
            ));
        }
    }
}

/// Hooks for parallel tool calls run concurrently, so every read-modify-write holds an exclusive
/// operating-system lock on `<file>.flock`. Waiters are woken as soon as it is free, and the system
/// releases it if the holder dies. A holder that hangs is not waited for: see [`lock_within`].
pub fn with_lock<T>(file: &Path, work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    with_lock_within(file, STALL, work)
}

fn with_lock_within<T>(file: &Path, stall: Duration, work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    if let Some(dir) = file.parent() {
        create_private_dir(dir)?;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let _lock = lock_within(options.open(suffixed(file, ".flock"))?, file, stall)?;
    work() // `_lock` is closed, and so released, on return
}

// ---------------------------------------------------------------- store

/// What the caller knows about a session being updated.
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub cwd: Option<String>,
    pub platform: Option<String>,
}

impl Meta {
    pub fn new(cwd: &str, platform: &str) -> Meta {
        Meta {
            cwd: (!cwd.is_empty()).then(|| cwd.to_owned()),
            platform: Some(platform.to_owned()),
        }
    }
}

/// The state directory plus the environment overrides that apply to it.
#[derive(Debug, Clone)]
pub struct Store {
    pub dir: PathBuf,
    pub mode: Option<Mode>,
    pub threshold: Option<i64>,
    pub memory: Option<MemoryMode>,
    /// Session the CLI acts on when `--session` is not given.
    pub session: Option<String>,
}

impl Store {
    /// A store in `dir` that ignores the process environment.
    pub fn at(dir: impl Into<PathBuf>) -> Store {
        Store {
            dir: dir.into(),
            mode: None,
            threshold: None,
            memory: None,
            session: None,
        }
    }

    pub fn from_env() -> Store {
        let dir = match env_text("REFLECTOR_DATA_DIR") {
            Some(dir) => resolve(dir),
            None => {
                let base = env_text("LOCALAPPDATA")
                    .filter(|_| cfg!(windows))
                    .or_else(|| env_text("XDG_STATE_HOME"))
                    .map(PathBuf::from)
                    .unwrap_or_else(|| {
                        let home = env_text(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                            .map(PathBuf::from)
                            .unwrap_or_else(std::env::temp_dir);
                        home.join(".local").join("state")
                    });
                migrate_legacy_dir(&base)
            }
        };
        Store {
            dir,
            mode: env_text("REFLECTOR_MODE").and_then(|v| Mode::parse(&v)),
            threshold: env_text("REFLECTOR_THRESHOLD")
                .and_then(|v| v.parse().ok())
                .filter(|&n| n >= 2),
            memory: env_text("REFLECTOR_MEMORY").and_then(|v| MemoryMode::parse(&v)),
            session: ["REFLECTOR_SESSION_ID", "CLAUDE_SESSION_ID", "CODEX_THREAD_ID"]
                .iter()
                .find_map(|name| env_text(name)),
        }
    }

    // ------------------------------------------------------------ config

    pub fn config_path(&self) -> PathBuf {
        self.dir.join("config.json")
    }

    /// The settings in force. An unreadable file reads as the defaults, so whatever writes must use
    /// [`Store::try_load_config`] or go through [`Store::update_state`], which fail instead.
    pub fn load_config(&self) -> Config {
        self.settings(read_if_present(&self.config_path()).ok().flatten().as_deref())
    }

    pub fn try_load_config(&self) -> io::Result<Config> {
        Ok(self.settings(read_if_present(&self.config_path())?.as_deref()))
    }

    /// A settings file with a typing mistake must not read as no settings, or `{"mode":"off",}`
    /// would turn rules on and a longer `ttl_hours` would be forgotten: until it is fixed, no
    /// rule is written and nothing is pruned.
    fn settings(&self, raw: Option<&[u8]>) -> Config {
        let stored = raw.and_then(parse_object);
        let broken = raw.is_some_and(unreadable_settings);
        let mut cfg = self.effective(&stored.unwrap_or_default());
        if broken {
            cfg.mode = self.mode.unwrap_or(Mode::Off);
            cfg.ttl_hours = 0;
        }
        cfg
    }

    fn effective(&self, stored: &Map<String, Value>) -> Config {
        let mut cfg = Config::from_stored(stored);
        cfg.mode = self.mode.unwrap_or(cfg.mode);
        cfg.memory = self.memory.unwrap_or(cfg.memory);
        cfg.threshold = self.threshold.unwrap_or(cfg.threshold);
        if cfg.threshold < 2 {
            cfg.threshold = Config::default().threshold;
        }
        cfg
    }

    /// Changes some settings and keeps the rest. A file that cannot be understood is left as it is:
    /// writing over it would lose every setting the user put there.
    pub fn save_config(&self, patch: Vec<(&str, Value)>) -> io::Result<()> {
        let file = self.config_path();
        with_lock(&file, || {
            let raw = read_if_present(&file)?.unwrap_or_default();
            if unreadable_settings(&raw) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "{} is not valid JSON, so nothing was changed. Fix or delete it, then run this again.",
                        file.display()
                    ),
                ));
            }
            let mut stored = parse_object(&raw).unwrap_or_default();
            for (key, value) in patch {
                stored.insert(key.to_owned(), value);
            }
            write_json_atomic(&file, &Value::Object(stored))
        })
    }

    // ------------------------------------------------------------ sessions

    pub fn sessions_dir(&self) -> PathBuf {
        self.dir.join("sessions")
    }

    pub fn session_path(&self, session_id: &str) -> PathBuf {
        let safe: String = session_id
            .trim()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .take(128)
            .collect();
        self.sessions_dir().join(format!("{safe}.json"))
    }

    pub fn session_exists(&self, session_id: &str) -> bool {
        !session_id.trim().is_empty() && self.session_path(session_id).exists()
    }

    /// Whether there is or was such a session: the lock file stays when a session is cleared.
    pub fn session_known(&self, session_id: &str) -> bool {
        // A session that has started but saved nothing yet is named among the latest ones.
        let latest = || {
            let data = read_json_object(&self.latest_path()).unwrap_or_default();
            let by_cwd = data.get("by_cwd").and_then(Value::as_object);
            by_cwd
                .into_iter()
                .flat_map(Map::values)
                .chain(data.get("any"))
                .any(|entry| entry.get("session_id").and_then(Value::as_str) == Some(session_id))
        };
        self.session_exists(session_id) || suffixed(&self.session_path(session_id), ".flock").exists() || latest()
    }

    /// The session for reading only: an unreadable file looks like a new session.
    pub fn load_state(&self, session_id: &str, meta: &Meta) -> State {
        self.try_load_state(session_id, meta)
            .unwrap_or_else(|_| State::new(session_id, meta))
    }

    pub fn try_load_state(&self, session_id: &str, meta: &Meta) -> io::Result<State> {
        let file = self.session_path(session_id);
        let Some(raw) = read_if_present(&file)? else {
            return Ok(State::new(session_id, meta));
        };
        let value: Option<Value> = serde_json::from_slice(without_bom(&raw)).ok();
        let valid = value
            .as_ref()
            .is_some_and(|v| v.get("mistakes").is_some_and(Value::is_array));
        let Some(mut state) = value.filter(|_| valid).as_ref().and_then(State::decode) else {
            // Keep the unparsable file for inspection instead of silently overwriting it.
            fs::rename(&file, suffixed(&file, &format!(".corrupt-{}", now_ms())))?;
            return Ok(State::new(session_id, meta));
        };
        if state.session_id.is_empty() {
            state.session_id = session_id.to_owned();
        }
        state.version = state.version.max(STATE_VERSION);
        Ok(state)
    }

    pub fn save_state(&self, state: &mut State) -> io::Result<()> {
        state.updated_at = now_iso();
        state.trim();
        write_json_atomic(&self.session_path(&state.session_id), &state.encode())
    }

    pub fn update_state<T>(&self, session_id: &str, meta: &Meta, work: impl FnOnce(&mut State) -> T) -> io::Result<T> {
        if session_id.trim().is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "missing session id"));
        }
        let file = self.session_path(session_id);
        with_lock(&file, || {
            // Writing on the strength of the defaults would, for one, activate rules that the
            // unreadable settings say must wait for approval.
            read_if_present(&self.config_path())?;
            let mut state = self.try_load_state(session_id, meta)?;
            if let Some(cwd) = &meta.cwd {
                state.cwd = cwd.clone();
                if state.home.is_empty() {
                    state.home = cwd.clone();
                }
            }
            if let Some(platform) = meta.platform.as_ref().filter(|p| *p != "unknown") {
                state.platform = platform.clone();
            }
            let result = work(&mut state);
            self.save_state(&mut state)?;
            Ok(result)
        })
    }

    /// Waits for hooks already at work on the session, so that none writes it back afterwards.
    pub fn delete_state(&self, session_id: &str) -> io::Result<()> {
        let file = self.session_path(session_id);
        if !file.try_exists()? && !suffixed(&file, ".flock").try_exists()? {
            return Ok(());
        }
        with_lock(&file, || match fs::remove_file(&file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        })
    }

    // ------------------------------------------------------------ latest-session pointer

    fn latest_path(&self) -> PathBuf {
        self.dir.join("latest.json")
    }

    /// The pointer is a convenience, so a failure to update it is ignored.
    pub fn touch_latest(&self, session_id: &str, cwd: &str, platform: &str) {
        let file = self.latest_path();
        let _ = with_lock_within(&file, Duration::from_millis(500), || {
            let mut data = read_object(&file)?;
            let entry = serde_json::json!({ "session_id": session_id, "platform": platform, "at": now_iso() });
            let mut by_cwd = data
                .get("by_cwd")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if !cwd.is_empty() {
                by_cwd.insert(resolve(cwd).to_string_lossy().into_owned(), entry.clone());
            }
            if by_cwd.len() > 200 {
                let mut keys: Vec<(String, String)> = by_cwd
                    .iter()
                    .map(|(k, v)| (v["at"].as_str().unwrap_or_default().to_owned(), k.clone()))
                    .collect();
                keys.sort();
                for (_, key) in keys.into_iter().take(by_cwd.len() - 200) {
                    by_cwd.remove(&key);
                }
            }
            data.insert("by_cwd".to_owned(), Value::Object(by_cwd));
            data.insert("any".to_owned(), entry);
            write_json_atomic(&file, &Value::Object(data))
        });
    }

    /// Why `resolve_session` may have found nothing: the latest-session file cannot be read.
    pub fn check_latest(&self) -> io::Result<()> {
        read_if_present(&self.latest_path()).map(drop)
    }

    /// Session resolution for CLI calls: explicit flag, environment, then the latest session for this
    /// directory (walking up to parent directories, but never out of a repository). With `anywhere`,
    /// the latest session of any directory is the last resort; that is for commands that only read.
    pub fn resolve_session(&self, explicit: Option<&str>, cwd: &str, anywhere: bool) -> Option<String> {
        let explicit = explicit.filter(|s| !(s.is_empty() || s.starts_with("${") && s.ends_with('}')));
        if let Some(id) = explicit.map(str::to_owned).or_else(|| self.session.clone()) {
            return Some(id);
        }
        let data = read_json_object(&self.latest_path())?;
        let id_of = |v: &Value| v.get("session_id")?.as_str().map(str::to_owned);
        let by_cwd = data.get("by_cwd").and_then(Value::as_object);
        // Hooks and shells may spell the same directory differently (symlinks).
        let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let mut dir = Some(resolve(cwd));
        while let Some(current) = dir {
            let found = by_cwd.and_then(|m| {
                m.get(current.to_string_lossy().as_ref()).or_else(|| {
                    let target = real(&current);
                    m.iter()
                        .filter(|(key, _)| real(Path::new(key)) == target)
                        .max_by_key(|(_, v)| v["at"].as_str().unwrap_or_default().to_owned())
                        .map(|(_, v)| v)
                })
            });
            if let Some(id) = found.and_then(id_of) {
                return Some(id);
            }
            // A repository is a project of its own: the session above it belongs to another.
            if current.join(".git").exists() {
                break;
            }
            dir = current.parent().map(Path::to_path_buf);
        }
        data.get("any").filter(|_| anywhere).and_then(id_of)
    }

    /// Removes sessions not written for `ttl_hours` (0 or less: never), and what they left behind.
    /// Only files named as Reflector names them go: the data directory may be shared.
    pub fn prune_sessions(&self, ttl_hours: i64) -> usize {
        let ttl = u64::try_from(ttl_hours).unwrap_or(0).saturating_mul(3600);
        // Unreadable settings may say to keep sessions longer than the default.
        if ttl == 0 || read_if_present(&self.config_path()).is_err() {
            return 0;
        }
        let Ok(entries) = fs::read_dir(self.sessions_dir()) else {
            return 0;
        };
        let older_than = |time: SystemTime, secs: u64| {
            SystemTime::now()
                .duration_since(time)
                .is_ok_and(|age| age.as_secs() > secs)
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let Ok(modified) = meta.modified() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(kind) = own_file(&name) else { continue };
            let path = entry.path();
            // Lock directories are from 0.x; everything else Reflector writes is a plain file.
            let gone = match kind {
                OwnFile::LockDir => meta.is_dir() && older_than(modified, 60) && fs::remove_dir_all(&path).is_ok(),
                _ if !meta.is_file() => false,
                // A lock file goes once its session is gone.
                OwnFile::Lock(session) => {
                    older_than(modified, 60)
                        && !self.sessions_dir().join(session).exists()
                        && fs::remove_file(&path).is_ok()
                }
                OwnFile::Session => older_than(modified, ttl) && is_state(&path) && fs::remove_file(&path).is_ok(),
                OwnFile::Leftover => older_than(modified, ttl) && fs::remove_file(&path).is_ok(),
            };
            removed += usize::from(gone);
        }
        removed
    }
}

/// The files Reflector writes to `sessions/`.
enum OwnFile<'a> {
    /// `<id>.json`
    Session,
    /// `<id>.json.flock`, with the name of its session file.
    Lock(&'a str),
    /// `<id>.json.lock/`
    LockDir,
    /// `<id>.json.<pid>.<ms>.tmp` and `<id>.json.corrupt-<ms>`
    Leftover,
}

fn own_file(name: &str) -> Option<OwnFile<'_>> {
    // The id is cleaned by `session_path`, so it has no other characters and is not longer.
    let id =
        |s: &str| (1..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let at = name.rfind(".json")?;
    let (stem, rest) = (&name[..at], &name[at + ".json".len()..]);
    if !id(stem) {
        return None;
    }
    Some(match rest {
        "" => OwnFile::Session,
        ".flock" => OwnFile::Lock(&name[..name.len() - rest.len()]),
        ".lock" => OwnFile::LockDir,
        _ => {
            let corrupt = rest.strip_prefix(".corrupt-").is_some_and(number);
            let temp = rest
                .strip_prefix('.')
                .and_then(|r| r.strip_suffix(".tmp"))
                .and_then(|r| r.split_once('.'))
                .is_some_and(|(pid, ms)| number(pid) && number(ms));
            return (corrupt || temp).then_some(OwnFile::Leftover);
        }
    })
}

/// Whether a `.json` file holds a session, as opposed to another program's data.
fn is_state(file: &Path) -> bool {
    fs::read(file)
        .ok()
        .and_then(|raw| parse_object(&raw))
        .is_some_and(|map| map.get("mistakes").is_some_and(Value::is_array))
}
