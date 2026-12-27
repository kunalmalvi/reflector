// Opt-in project memory: rules that proved themselves in one session are kept for the project
// and loaded into later sessions. Off unless config.memory is "project".
//
//   <state dir>/projects/<hash>.json   { root, rules: [{ id, text, ... }] }
//
// Only rule text and counters are stored, never mistake logs. A remembered rule that fails in two
// sessions is dropped, and one not applied for memory_ttl_days is dropped too.

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { dataDir, withLock } from './state.mjs';
import { parseRule, ruleTriggers, validateRule } from './rules.mjs';
import { redact } from './util.mjs';

const DAY = 24 * 3600 * 1000;

// The project a session belongs to: the nearest directory with .git, else the cwd itself.
export function projectRoot(cwd) {
  let dir = path.resolve(cwd || process.cwd());
  const start = dir;
  for (;;) {
    if (fs.existsSync(path.join(dir, '.git'))) return dir;
    const parent = path.dirname(dir);
    if (parent === dir) return start;
    dir = parent;
  }
}

function realPath(p) {
  try {
    return fs.realpathSync(p);
  } catch {
    return path.resolve(p);
  }
}

export function sameProject(a, b) {
  return Boolean(a && b) && realPath(projectRoot(a)) === realPath(projectRoot(b));
}

function memoryFile(root) {
  const hash = crypto.createHash('sha256').update(root).digest('hex').slice(0, 16);
  return path.join(dataDir(), 'projects', `${hash}.json`);
}

function read(file, root) {
  try {
    const data = JSON.parse(fs.readFileSync(file, 'utf8'));
    if (data && Array.isArray(data.rules)) return data;
  } catch {
    /* missing or unreadable: start empty */
  }
  return { version: 1, root, next_id: 1, rules: [] };
}

function write(file, data) {
  fs.mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  const tmp = `${file}.${process.pid}.${Date.now()}.tmp`;
  fs.writeFileSync(tmp, `${JSON.stringify(data, null, 2)}\n`, { mode: 0o600 });
  fs.renameSync(tmp, file);
}

export function loadMemory(cwd) {
  const root = projectRoot(cwd);
  return read(memoryFile(root), root);
}

export function updateMemory(cwd, fn) {
  const root = projectRoot(cwd);
  const file = memoryFile(root);
  return withLock(file, () => {
    const data = read(file, root);
    const result = fn(data);
    write(file, data);
    return result;
  });
}

// Drop rules that have not been applied for ttlDays, and keep at most max (least recently used go).
function prune(data, cfg) {
  const now = Date.now();
  const dropped = [];
  data.rules = data.rules.filter((k) => {
    const last = Date.parse(k.last_applied_at || k.updated_at || k.created_at) || now;
    const keep = now - last <= cfg.memory_ttl_days * DAY;
    if (!keep) dropped.push(k);
    return keep;
  });
  if (data.rules.length > cfg.memory_max) {
    data.rules.sort((a, b) => Date.parse(b.last_applied_at || b.created_at) - Date.parse(a.last_applied_at || a.created_at));
    dropped.push(...data.rules.splice(cfg.memory_max));
  }
  return dropped;
}

// Save or update a session rule in project memory. Returns { memoryRule, created, duplicateOf }.
export function rememberRule(cwd, rule, cfg, { reason = 'proven' } = {}) {
  return updateMemory(cwd, (data) => {
    const now = new Date().toISOString();
    const text = redact(rule.text);
    let k = rule.memory_id ? data.rules.find((x) => x.id === rule.memory_id) : null;
    if (!k) {
      const check = validateRule(text, { existing: data.rules.map((x) => ({ ...x, status: 'active' })) });
      if (check.conflict?.kind === 'duplicate') k = data.rules.find((x) => x.id === check.conflict.rule.id);
      else if (!check.ok) return { memoryRule: null, created: false, errors: check.errors };
    }
    let created = false;
    if (!k) {
      k = { id: `k${data.next_id++}`, text, created_at: now, sessions: 0, recurrences: 0, strikes: 0, reason, origin_session: rule.session_id || '' };
      data.rules.push(k);
      created = true;
    }
    k.updated_at = now;
    k.last_applied_at = now;
    prune(data, cfg);
    return { memoryRule: k, created };
  });
}

export function forgetRule(cwd, id) {
  return updateMemory(cwd, (data) => {
    if (id === 'all') {
      const n = data.rules.length;
      data.rules = [];
      return n;
    }
    const before = data.rules.length;
    data.rules = data.rules.filter((k) => k.id !== id);
    return before - data.rules.length;
  });
}

// Copy remembered rules into a session (idempotent). Returns the rules added.
export function loadIntoSession(state, cwd, cfg, nextRuleId) {
  const added = [];
  const dropped = updateMemory(cwd, (data) => {
    const gone = prune(data, cfg);
    for (const k of data.rules) {
      if (state.rules.some((r) => r.memory_id === k.id)) continue;
      const parsed = parseRule(k.text);
      if (!parsed) continue;
      const rule = {
        id: nextRuleId(),
        text: parsed.text,
        status: 'active',
        source: 'memory',
        memory_id: k.id,
        pattern_id: null,
        mistake_type: null,
        triggers: ruleTriggers(parsed, null),
        created_turn: state.clock.turn,
        created_call: state.clock.tool_calls,
        created_at: new Date().toISOString(),
        applied: 0,
        baseline: 0,
        recurrences: 0,
        needs_revision: false,
        history: [],
      };
      state.rules.push(rule);
      added.push(rule);
      k.sessions = (k.sessions || 0) + 1;
    }
    return gone;
  });
  return { added, dropped };
}

// End-of-turn bookkeeping for a session that uses memory: promote rules that worked, record use,
// and strike remembered rules that failed. Returns human-readable notes.
export function syncSession(state, cwd, cfg, verdictOf) {
  const notes = [];
  const toPromote = state.rules.filter((r) => {
    if (r.status !== 'active' || r.memory_id || r.source === 'memory') return false;
    if (verdictOf(r) !== 'worked') return false;
    return (r.baseline || 0) >= 2 || r.source === 'user' || r.remember;
  });
  for (const r of toPromote) {
    const res = rememberRule(cwd, { ...r, session_id: state.session_id }, cfg);
    if (res.memoryRule) {
      r.memory_id = res.memoryRule.id;
      if (res.created) notes.push(`remembered ${r.id} for this project as ${res.memoryRule.id}`);
    }
  }
  const linked = state.rules.filter((r) => r.memory_id);
  if (!linked.length) return notes;
  updateMemory(cwd, (data) => {
    const now = new Date().toISOString();
    for (const r of linked) {
      const k = data.rules.find((x) => x.id === r.memory_id);
      if (!k) continue;
      if ((r.applied || 0) > (r.memory_applied_synced || 0)) {
        k.last_applied_at = now;
        r.memory_applied_synced = r.applied;
      }
      if (r.revised_text_pending) {
        k.text = redact(r.text);
        k.strikes = 0;
        k.updated_at = now;
        r.revised_text_pending = false;
        notes.push(`updated remembered rule ${k.id}`);
      }
      const newRecurrences = (r.recurrences || 0) - (r.memory_recurrences_synced || 0);
      if (newRecurrences > 0) {
        k.recurrences = (k.recurrences || 0) + newRecurrences;
        r.memory_recurrences_synced = r.recurrences;
      }
      // Strike only once the agent had a turn to revise it and did not.
      if (r.needs_revision && !r.memory_struck && (r.revision_first_turn ?? r.revision_requested_turn ?? state.clock.turn) < state.clock.turn) {
        r.memory_struck = true;
        k.strikes = (k.strikes || 0) + 1;
        if (k.strikes >= 2) {
          data.rules = data.rules.filter((x) => x !== k);
          r.memory_id = null;
          notes.push(`dropped remembered rule ${k.id}: it failed in 2 sessions`);
        }
      }
    }
  });
  return notes;
}
