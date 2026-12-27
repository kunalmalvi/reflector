// Session state, global config and file locking.
//
// Everything lives in one per-user state directory so hooks (which receive a session id on stdin)
// and the CLI (which the agent or a slash command runs from a shell) always see the same files:
//
//   $REFLECTOR_DATA_DIR  or  $XDG_STATE_HOME/reflector  or  ~/.local/state/reflector
//   (Windows: %LOCALAPPDATA%\reflector)
//
// Versions before 0.5.0 used a "reflector-ai-agent" directory; it is moved on first use.
//
//   config.json              user settings (mode, threshold, tracked types, ...)
//   latest.json              most recent session per working directory, for CLI calls without --session
//   sessions/<id>.json       one file per conversation; deleted on /clear and pruned after ttl_hours

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export const MISTAKE_TYPES = ['tool_usage', 'reasoning', 'code', 'recall'];
export const MODES = ['auto', 'confirm', 'off'];

export const DEFAULT_CONFIG = Object.freeze({
  mode: 'auto', // auto: agent writes and activates rules; confirm: rules wait for /reflector approve; off: track only
  threshold: 3, // occurrences of the same pattern before a rule is requested
  track: { tool_usage: true, reasoning: true, code: true, recall: true },
  thresholds: {}, // per-type overrides, e.g. { "recall": 2 } because the user had to repeat themselves
  reminders: true, // inject a matching rule right before a tool call it applies to
  preflight: 'warn', // before re-running a call that already failed identically: warn | block | off
  stale_edit_guard: true, // warn/block re-editing a file after an edit failure until it is Read again
  thrash_threshold: 3, // consecutive tool failures before injecting a strategy pause (0 = off)
  max_rules: 12, // active rules per session; oldest auto rules are retired beyond this
  ttl_hours: 72, // session files older than this are pruned at session start
  memory: 'off', // 'project': keep rules that worked for this project and load them into new sessions
  memory_max: 20, // remembered rules per project
  memory_ttl_days: 30, // remembered rules not applied for this long are dropped
});

const DIR_NAME = 'reflector';
const LEGACY_DIR_NAME = 'reflector-ai-agent';

export function dataDir() {
  if (process.env.REFLECTOR_DATA_DIR) return path.resolve(process.env.REFLECTOR_DATA_DIR);
  const base =
    process.platform === 'win32' && process.env.LOCALAPPDATA
      ? process.env.LOCALAPPDATA
      : process.env.XDG_STATE_HOME || path.join(os.homedir(), '.local', 'state');
  return migrateLegacyDir(base);
}

// Move the pre-0.5.0 directory to the new name once. If the move fails (for example another
// process holds it), keep using the old directory so no rules or settings are lost.
export function migrateLegacyDir(base) {
  const current = path.join(base, DIR_NAME);
  const legacy = path.join(base, LEGACY_DIR_NAME);
  if (fs.existsSync(current) || !fs.existsSync(legacy)) return current;
  try {
    fs.renameSync(legacy, current);
    return current;
  } catch {
    return legacy;
  }
}

function ensureDir(dir) {
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  return dir;
}

export function sessionsDir() {
  return ensureDir(path.join(dataDir(), 'sessions'));
}

function safeId(id) {
  const s = String(id ?? '').trim();
  if (!s) throw new Error('missing session id');
  return s.replace(/[^A-Za-z0-9._-]/g, '_').slice(0, 128);
}

export function sessionPath(sessionId) {
  return path.join(sessionsDir(), `${safeId(sessionId)}.json`);
}

function readJson(file, fallback) {
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch {
    return fallback;
  }
}

const sleepBuf = new Int32Array(new SharedArrayBuffer(4));
function sleep(ms) {
  Atomics.wait(sleepBuf, 0, 0, ms);
}

// Windows refuses to replace a file that another process has open for a moment, so retry.
function replaceFile(from, to) {
  for (let attempt = 0; ; attempt++) {
    try {
      fs.renameSync(from, to);
      return;
    } catch (err) {
      if (attempt >= 20 || !['EPERM', 'EACCES', 'EBUSY'].includes(err.code)) throw err;
      sleep(10);
    }
  }
}

export function writeJsonAtomic(file, value) {
  ensureDir(path.dirname(file));
  const tmp = `${file}.${process.pid}.${Date.now()}.tmp`;
  fs.writeFileSync(tmp, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600 });
  replaceFile(tmp, file);
}

// Move an unparsable file aside before it is written again, so its contents can be recovered.
export function quarantineIfCorrupt(file, isValid = (value) => value && typeof value === 'object') {
  let raw;
  try {
    raw = fs.readFileSync(file, 'utf8');
  } catch {
    return false;
  }
  try {
    if (isValid(JSON.parse(raw))) return false;
  } catch {
    /* not JSON */
  }
  try {
    fs.renameSync(file, `${file}.corrupt-${Date.now()}`);
  } catch {
    return false;
  }
  return true;
}

const STALE_LOCK_MS = 3000;
const LOCK_WAIT_MS = 4000;

// Hooks for parallel tool calls can run concurrently, so every read-modify-write holds a lock.
export function withLock(file, fn) {
  const lock = `${file}.lock`;
  ensureDir(path.dirname(file));
  // A lock is held for milliseconds. One older than STALE_LOCK_MS was left by a killed process, and
  // waiters outlast it, so its removal costs no update.
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      fs.mkdirSync(lock);
      break;
    } catch (err) {
      // Windows reports EPERM while another process is still removing the lock directory.
      if (err.code !== 'EEXIST' && !(process.platform === 'win32' && err.code === 'EPERM')) throw err;
      try {
        if (Date.now() - fs.statSync(lock).mtimeMs > STALE_LOCK_MS) fs.rmSync(lock, { recursive: true, force: true });
      } catch {
        /* lock vanished between checks */
      }
      if (Date.now() > deadline) throw new Error(`timed out waiting for lock ${lock}`);
      sleep(5 + Math.floor(Math.random() * 20));
    }
  }
  try {
    return fn();
  } finally {
    fs.rmSync(lock, { recursive: true, force: true, maxRetries: 5, retryDelay: 10 });
  }
}

// ---------------------------------------------------------------- config

export function configPath() {
  return path.join(dataDir(), 'config.json');
}

export function loadConfig() {
  const stored = readJson(configPath(), {});
  const cfg = {
    ...DEFAULT_CONFIG,
    ...stored,
    track: { ...DEFAULT_CONFIG.track, ...(stored.track || {}) },
    thresholds: { ...(stored.thresholds || {}) },
  };
  if (!['warn', 'block', 'off'].includes(cfg.preflight)) cfg.preflight = DEFAULT_CONFIG.preflight;
  if (!['off', 'project'].includes(cfg.memory)) cfg.memory = DEFAULT_CONFIG.memory;
  if (process.env.REFLECTOR_MEMORY && ['off', 'project'].includes(process.env.REFLECTOR_MEMORY)) cfg.memory = process.env.REFLECTOR_MEMORY;
  if (process.env.REFLECTOR_MODE && MODES.includes(process.env.REFLECTOR_MODE)) cfg.mode = process.env.REFLECTOR_MODE;
  const envThreshold = Number.parseInt(process.env.REFLECTOR_THRESHOLD ?? '', 10);
  if (envThreshold >= 2) cfg.threshold = envThreshold;
  if (!MODES.includes(cfg.mode)) cfg.mode = DEFAULT_CONFIG.mode;
  if (!Number.isInteger(cfg.threshold) || cfg.threshold < 2) cfg.threshold = DEFAULT_CONFIG.threshold;
  return cfg;
}

export function saveConfig(patch) {
  const file = configPath();
  return withLock(file, () => {
    quarantineIfCorrupt(file);
    const next = { ...readJson(file, {}), ...patch };
    writeJsonAtomic(file, next);
    return next;
  });
}

// Session-level overrides (from /reflector mode|threshold) win over the global config.
export function effectiveSettings(state, cfg = loadConfig()) {
  const sessionThreshold = state.settings?.threshold;
  return {
    ...cfg,
    mode: state.settings?.mode || cfg.mode,
    threshold: sessionThreshold || cfg.threshold,
    // A session-wide threshold replaces the per-type overrides.
    thresholds: sessionThreshold ? {} : cfg.thresholds || {},
  };
}

export function thresholdFor(settings, type) {
  const n = Number.parseInt(settings.thresholds?.[type], 10);
  return Number.isInteger(n) && n >= 2 ? n : settings.threshold;
}

// ---------------------------------------------------------------- session state

export const STATE_VERSION = 3;

export function newState(sessionId, meta = {}) {
  const now = new Date().toISOString();
  return {
    version: STATE_VERSION,
    session_id: String(sessionId),
    platform: meta.platform || 'unknown',
    cwd: meta.cwd || process.cwd(),
    created_at: now,
    updated_at: now,
    settings: { mode: null, threshold: null },
    clock: { turn: 0, tool_calls: 0 },
    seen_tool_use_ids: [],
    mistakes: [],
    patterns: [],
    rules: [],
    injected: { rules_hash: '', turn: -1 },
    next_id: { m: 1, p: 1, r: 1 },
    recent_calls: [], // last tool calls: { id, call, turn, tool, summary, key }
    failed_calls: {}, // input hash -> { count, call, turn, type, pattern_id, error, summary }
    files_read: {}, // normalized file path -> tool_call index of last Read
    edit_failures: {}, // normalized file path -> { call, turn, count, subtype, error }
    thrash_alerts: 0, // total circuit-breaker strategy pauses fired
    last_thrash_call: -99,
    last_write_call: 0, // tool-call index of the last file write, to spot reruns with nothing changed
    last_prompt: { turn: -1, text: '', detected: false },
    attempts: [], // retries of a failed call, confirmed as fixes when they do not fail
    last_reply: { turn: -1, excerpt: '' },
    activity: [], // hook outputs shown to the agent, newest last
  };
}

export function sessionExists(sessionId) {
  return fs.existsSync(sessionPath(sessionId));
}

// Fill in fields added by later versions so older session files keep working.
export function migrateState(state, sessionId, meta = {}) {
  const base = newState(sessionId, meta);
  for (const [k, v] of Object.entries(base)) {
    if (state[k] === undefined || state[k] === null) state[k] = v;
  }
  state.settings = { ...base.settings, ...state.settings };
  state.clock = { ...base.clock, ...state.clock };
  state.injected = { ...base.injected, ...state.injected };
  state.next_id = { ...base.next_id, ...state.next_id };
  for (const p of state.patterns) {
    p.fixes ??= [];
    p.warned ??= false;
    p.keywords ??= [];
    p.mistake_ids ??= [];
  }
  for (const r of state.rules) {
    r.history ??= [];
    r.applied ??= 0;
    r.recurrences ??= 0;
    r.triggers = { keywords: [], command_heads: [], tools: [], extensions: [], paths: [], ...(r.triggers || {}) };
  }
  state.version = STATE_VERSION;
  return state;
}

export function loadState(sessionId, meta = {}) {
  const file = sessionPath(sessionId);
  let raw;
  try {
    raw = fs.readFileSync(file, 'utf8');
  } catch {
    return newState(sessionId, meta);
  }
  let state;
  try {
    state = JSON.parse(raw);
  } catch {
    state = null;
  }
  if (!state || typeof state !== 'object' || !Array.isArray(state.mistakes)) {
    // Keep the unreadable file for inspection instead of silently overwriting it.
    try {
      fs.renameSync(file, `${file}.corrupt-${Date.now()}`);
    } catch {
      /* ignore */
    }
    return newState(sessionId, meta);
  }
  if (state.version > STATE_VERSION) return state; // written by a newer Reflector; leave its shape alone
  return migrateState(state, sessionId, meta);
}

export function saveState(state) {
  state.updated_at = new Date().toISOString();
  if (state.seen_tool_use_ids.length > 300) state.seen_tool_use_ids = state.seen_tool_use_ids.slice(-300);
  if (state.mistakes.length > 500) state.mistakes = state.mistakes.slice(-500);
  if (state.recent_calls.length > 20) state.recent_calls = state.recent_calls.slice(-20);
  if (state.attempts.length > 20) state.attempts = state.attempts.slice(-20);
  const hashes = Object.keys(state.failed_calls || {});
  if (hashes.length > 100) {
    hashes
      .sort((a, b) => state.failed_calls[a].call - state.failed_calls[b].call)
      .slice(0, hashes.length - 100)
      .forEach((h) => delete state.failed_calls[h]);
  }
  const readFiles = Object.keys(state.files_read || {});
  if (readFiles.length > 120) {
    readFiles
      .sort((a, b) => state.files_read[a] - state.files_read[b])
      .slice(0, readFiles.length - 120)
      .forEach((f) => delete state.files_read[f]);
  }
  const editFails = Object.keys(state.edit_failures || {});
  if (editFails.length > 60) {
    editFails
      .sort((a, b) => state.edit_failures[a].call - state.edit_failures[b].call)
      .slice(0, editFails.length - 60)
      .forEach((f) => delete state.edit_failures[f]);
  }
  writeJsonAtomic(sessionPath(state.session_id), state);
}

export function updateState(sessionId, meta, fn) {
  const file = sessionPath(sessionId);
  return withLock(file, () => {
    const state = loadState(sessionId, meta);
    if (meta?.cwd) state.cwd = meta.cwd;
    if (meta?.platform && meta.platform !== 'unknown') state.platform = meta.platform;
    const result = fn(state);
    saveState(state);
    return result;
  });
}

export function deleteState(sessionId) {
  fs.rmSync(sessionPath(sessionId), { force: true });
}

export function nextId(state, kind) {
  const n = state.next_id[kind]++;
  return `${kind === 'm' ? 'm' : kind === 'p' ? 'p' : 'r'}${n}`;
}

// ---------------------------------------------------------------- latest-session pointer

function latestPath() {
  return path.join(dataDir(), 'latest.json');
}

export function touchLatest(sessionId, cwd, platform) {
  const file = latestPath();
  try {
    withLock(file, () => {
      const data = readJson(file, { by_cwd: {} });
      const entry = { session_id: String(sessionId), platform, at: new Date().toISOString() };
      data.by_cwd = data.by_cwd || {};
      if (cwd) data.by_cwd[path.resolve(cwd)] = entry;
      data.any = entry;
      const keys = Object.keys(data.by_cwd);
      if (keys.length > 200) {
        keys
          .sort((a, b) => String(data.by_cwd[a].at).localeCompare(String(data.by_cwd[b].at)))
          .slice(0, keys.length - 200)
          .forEach((k) => delete data.by_cwd[k]);
      }
      writeJsonAtomic(file, data);
    });
  } catch {
    /* the pointer is a convenience; never fail a hook over it */
  }
}

// Session resolution for CLI calls: explicit flag, env, then the latest session for this directory
// (walking up to parent directories), then the latest session anywhere.
export function resolveSessionId(explicit, cwd = process.cwd()) {
  const fromEnv = process.env.REFLECTOR_SESSION_ID || process.env.CLAUDE_SESSION_ID || process.env.CODEX_THREAD_ID;
  const candidate = explicit && !/^\$\{.*\}$/.test(explicit) ? explicit : fromEnv;
  if (candidate) return String(candidate);
  const data = readJson(latestPath(), null);
  if (!data) return null;
  let dir = path.resolve(cwd);
  for (;;) {
    if (data.by_cwd?.[dir]) return data.by_cwd[dir].session_id;
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return data.any?.session_id || null;
}

export function pruneSessions(ttlHours) {
  const dir = sessionsDir();
  const cutoff = Date.now() - ttlHours * 3600 * 1000;
  let removed = 0;
  for (const name of fs.readdirSync(dir)) {
    const file = path.join(dir, name);
    try {
      const st = fs.statSync(file);
      const stale = name.endsWith('.lock') ? st.mtimeMs < Date.now() - 60000 : st.mtimeMs < cutoff;
      if (stale) {
        fs.rmSync(file, { recursive: true, force: true });
        removed++;
      }
    } catch {
      /* ignore races */
    }
  }
  return removed;
}
