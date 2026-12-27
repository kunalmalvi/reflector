// API handlers for the Reflector web console. They read and change the same state files the hooks
// write, limited to the sessions of one project. Nothing here creates or simulates agent activity.

import fs from 'node:fs';
import path from 'node:path';
import {
  MISTAKE_TYPES,
  MODES,
  configPath,
  deleteState,
  effectiveSettings,
  loadConfig,
  loadState,
  newState,
  saveConfig,
  sessionExists,
  sessionsDir,
  thresholdFor,
  updateState,
} from '../../scripts/lib/state.mjs';
import {
  activeRules,
  addRule,
  draftRule,
  preflightCheck,
  ruleVerdict,
  rulesForToolCall,
  rulesRelevantToPrompt,
  staleEditGuard,
} from '../../scripts/lib/engine.mjs';
import {
  callTargets,
  detectAcknowledgement,
  detectCorrection,
  detectToolFailure,
  hashInput,
} from '../../scripts/lib/detect.mjs';
import { VERSION, runCli } from '../../scripts/lib/cli.mjs';
import { ruleTriggers, validateRule } from '../../scripts/lib/rules.mjs';
import { loadMemory, projectRoot, rememberRule, sameProject } from '../../scripts/lib/memory.mjs';
import { auditWorkspace, extractRulesFromText, syncRulesToMarkdown, verifyWorkspaceRules } from '../../scripts/lib/sync.mjs';
import { detectRepoStack, installPack } from '../../scripts/lib/packs.mjs';
import { computeWorkspaceAnalytics } from '../../scripts/lib/analytics.mjs';
import { selftest } from '../../scripts/lib/selftest.mjs';
import { splitArgs } from '../../scripts/lib/util.mjs';

// CLI commands that act on the project or the global config and work before any session exists.
const SESSIONLESS_COMMANDS = new Set([
  'help', '-h', '--help', 'version', '--version', 'doctor', 'selftest', 'config', 'console', 'track',
  'memory', 'forget', 'type-threshold', 'preflight', 'stale-guard', 'thrash', 'audit', 'verify', 'packs', 'analytics',
]);

const NO_SESSION = 'No agent session is recorded for this project yet. Run Claude Code or Codex here with the Reflector plugin enabled.';

export function listSessions(cwd = process.cwd()) {
  const dir = sessionsDir();
  const entries = [];
  for (const name of fs.readdirSync(dir)) {
    if (!name.endsWith('.json')) continue;
    try {
      const raw = JSON.parse(fs.readFileSync(path.join(dir, name), 'utf8'));
      if (!raw?.session_id || !sameProject(raw.cwd, cwd)) continue;
      entries.push({
        session_id: raw.session_id,
        platform: raw.platform || 'unknown',
        updated_at: raw.updated_at || raw.created_at || '',
        active_rules: (raw.rules || []).filter((r) => r.status === 'active').length,
      });
    } catch {
      /* unreadable or half-written file */
    }
  }
  return entries.sort((a, b) => String(b.updated_at).localeCompare(String(a.updated_at)));
}

// The requested session when it belongs to this project, otherwise the latest one, otherwise null.
function resolveSession(sessionId, cwd) {
  const sessions = listSessions(cwd);
  return (sessions.find((s) => s.session_id === sessionId) || sessions[0])?.session_id || null;
}

export function buildSnapshot(sessionId, cwd = process.cwd()) {
  const sid = resolveSession(sessionId, cwd);
  const state = sid ? loadState(sid) : newState('', { cwd });
  const settings = effectiveSettings(state);
  const config = loadConfig();

  const counts = Object.fromEntries(MISTAKE_TYPES.map((t) => [t, 0]));
  for (const m of state.mistakes) counts[m.type] = (counts[m.type] || 0) + 1;

  const rules = state.rules.map((r) => ({
    ...r,
    after_recurrences: (r.history || []).reduce((sum, h) => sum + (h.recurrences || 0), 0) + (r.recurrences || 0),
    verdict: ruleVerdict(state, r),
  }));

  const patterns = state.patterns.map((p) => ({
    ...p,
    threshold: thresholdFor(settings, p.type),
    last_description: state.mistakes.find((m) => m.id === p.mistake_ids.at(-1))?.description || '',
    draft_rule: p.status !== 'ruled' ? draftRule(state, p) : null,
  }));

  const learnedFixes = state.patterns.flatMap((p) =>
    (p.fixes || []).map((f) => ({ pattern_id: p.id, failed: f.failed, worked: f.worked, between: f.between || [] })),
  );

  const output = (...argv) => (sid ? runCli([...argv, '--session', sid], { cwd }).out : '');
  const memory = loadMemory(cwd);
  const failedToolCalls = state.mistakes.filter((m) => m.source === 'tool').length;

  return {
    version: VERSION,
    session_id: sid,
    project_root: projectRoot(cwd),
    sessions: listSessions(cwd),
    state: { ...state, rules, patterns },
    activity: [...(state.activity || [])].reverse(),
    learned_fixes: learnedFixes,
    counts,
    summary: {
      turns: state.clock.turn,
      tool_calls: state.clock.tool_calls,
      mistakes: state.mistakes.length,
      failed_tool_calls: failedToolCalls,
      failure_rate: state.clock.tool_calls ? Math.round((100 * failedToolCalls) / state.clock.tool_calls) : 0,
      active_rules: activeRules(state).length,
      proposed_rules: state.rules.filter((r) => r.status === 'proposed').length,
      tracked_patterns: state.patterns.filter((p) => p.status === 'tracking' || p.status === 'pending').length,
      pending_patterns: state.patterns.filter((p) => p.status === 'pending').length,
      learned_fixes: learnedFixes.length,
      reminders_fired: state.rules.reduce((sum, r) => sum + (r.applied || 0), 0),
      thrash_alerts: state.thrash_alerts || 0,
    },
    settings,
    config,
    config_path: configPath(),
    memory: { enabled: config.memory === 'project', project_root: projectRoot(cwd), rules: memory.rules },
    workspace_audit: auditWorkspace(cwd, state, config),
    packs: detectRepoStack(cwd),
    analytics: computeWorkspaceAnalytics(cwd),
    report: output('report'),
    export_all: output('export'),
    export_proven: output('export', '--proven'),
  };
}

const ok = (body) => ({ status: 200, body });
const fail = (status, error) => ({ status, body: { error } });

export function deleteSessionById(sessionId, cwd = process.cwd()) {
  if (!listSessions(cwd).some((s) => s.session_id === sessionId)) return fail(404, `Session "${sessionId}" not found in this project.`);
  deleteState(sessionId);
  return ok({ deleted: sessionId, snapshot: buildSnapshot(null, cwd) });
}

export function clearActivity(sessionId, cwd = process.cwd()) {
  const sid = resolveSession(sessionId, cwd);
  if (!sid) return fail(409, NO_SESSION);
  updateState(sid, {}, (state) => {
    state.activity = [];
  });
  return ok({ snapshot: buildSnapshot(sid, cwd) });
}

// Read-only dry run of the detectors and matchers against the selected session.
export function handleInspect({ kind, sessionId, cwd = process.cwd(), prompt = '', reply = '', toolName = 'Bash', toolInput = {}, errorText = '' } = {}) {
  const sid = resolveSession(sessionId, cwd);
  const state = sid ? loadState(sid) : newState('', { cwd });
  const settings = effectiveSettings(state);

  if (kind === 'prompt') {
    if (!String(prompt).trim()) return fail(400, 'Enter a prompt to analyze.');
    return ok({
      kind,
      correction: detectCorrection(String(prompt)),
      relevant_rules: rulesRelevantToPrompt(state, String(prompt), 5).map((r) => ({ id: r.id, text: r.text })),
    });
  }

  if (kind === 'tool') {
    const input = toolInput && typeof toolInput === 'object' ? toolInput : {};
    const matched = rulesForToolCall(state, toolName, input, { max: 3, ignoreCooldown: true }).map((m) => ({
      id: m.rule.id,
      text: m.rule.text,
      score: m.score,
      reasons: m.reasons,
      triggers: m.rule.triggers,
    }));
    const hash = hashInput(toolName, input);
    return ok({
      kind,
      targets: callTargets(toolName, input),
      input_hash: hash,
      matched_rules: matched,
      preflight: preflightCheck(state, hash, settings),
      stale_edit_guard: staleEditGuard(state, toolName, input, settings),
      failure_detection: errorText ? detectToolFailure({ tool_name: toolName, tool_input: input, error: String(errorText) }) : null,
    });
  }

  if (kind === 'reply') {
    if (!String(prompt).trim() || !String(reply).trim()) return fail(400, 'Enter both the previous prompt and the reply.');
    return ok({ kind, acknowledgement: detectAcknowledgement(String(reply), String(prompt)) });
  }

  return fail(400, 'Unsupported inspect kind. Use prompt, tool, or reply.');
}

export function handleValidate({ text = '', sessionId, cwd = process.cwd() } = {}) {
  const sid = resolveSession(sessionId, cwd);
  const res = validateRule(String(text), { existing: sid ? loadState(sid).rules : [] });
  return ok({
    ok: res.ok,
    errors: res.errors,
    warnings: res.warnings,
    parsed: res.parsed,
    triggers: res.parsed ? ruleTriggers(res.parsed, null) : null,
    conflict: res.conflict ? { kind: res.conflict.kind, rule_id: res.conflict.rule.id, rule_text: res.conflict.rule.text } : null,
  });
}

const NUMBER_SETTINGS = {
  threshold: [2, 20],
  max_rules: [1, 50],
  ttl_hours: [1, 720],
  memory_max: [1, 100],
  memory_ttl_days: [1, 365],
};
const CHOICE_SETTINGS = { mode: MODES, preflight: ['warn', 'block', 'off'], memory: ['off', 'project'] };

export function handleUpdateConfig({ patch = {}, sessionId, cwd = process.cwd() } = {}) {
  if (!patch || typeof patch !== 'object') return fail(400, 'patch must be an object.');
  const current = loadConfig();
  const clean = {};

  for (const [key, choices] of Object.entries(CHOICE_SETTINGS)) {
    if (patch[key] === undefined) continue;
    if (!choices.includes(patch[key])) return fail(400, `${key} must be one of: ${choices.join(', ')}.`);
    clean[key] = patch[key];
  }
  for (const [key, [min, max]] of Object.entries(NUMBER_SETTINGS)) {
    if (patch[key] === undefined) continue;
    const n = Number(patch[key]);
    if (!Number.isInteger(n) || n < min || n > max) return fail(400, `${key} must be between ${min} and ${max}.`);
    clean[key] = n;
  }
  if (patch.thrash_threshold !== undefined) {
    const n = Number(patch.thrash_threshold);
    if (!Number.isInteger(n) || (n !== 0 && (n < 2 || n > 10))) return fail(400, 'thrash_threshold must be 0 (off) or between 2 and 10.');
    clean.thrash_threshold = n;
  }
  for (const key of ['reminders', 'stale_edit_guard']) {
    if (patch[key] !== undefined) clean[key] = Boolean(patch[key]);
  }
  if (patch.track && typeof patch.track === 'object') {
    clean.track = { ...current.track };
    for (const t of MISTAKE_TYPES) if (t in patch.track) clean.track[t] = Boolean(patch.track[t]);
  }
  if (patch.thresholds && typeof patch.thresholds === 'object') {
    clean.thresholds = { ...current.thresholds };
    for (const t of MISTAKE_TYPES) {
      if (!(t in patch.thresholds)) continue;
      const value = patch.thresholds[t];
      if (value === '' || value === null || value === 'default') {
        delete clean.thresholds[t];
        continue;
      }
      const n = Number(value);
      if (!Number.isInteger(n) || n < 2 || n > 20) return fail(400, `Per-type threshold for ${t} must be 2–20 or default.`);
      clean.thresholds[t] = n;
    }
  }

  saveConfig(clean);
  return ok({ config: loadConfig(), snapshot: buildSnapshot(sessionId, cwd) });
}

export function handleCli({ command = 'status', sessionId, cwd = process.cwd() } = {}) {
  const raw = String(command || '').trim();
  if (!raw) return fail(400, 'Command cannot be empty.');
  let argv = splitArgs(raw);
  if (argv[0] && /^\/?reflector(?::reflector)?$/i.test(argv[0])) argv = argv.slice(1);
  if (!argv.length) argv = ['status'];
  // These flags would reach outside the console's project.
  const override = argv.find((a) => a === '-s' || /^--(cwd|session)(=|$)/.test(a));
  if (override) return fail(400, `The ${override.split('=')[0]} flag is not permitted through the HTTP API.`);

  const sid = resolveSession(sessionId, cwd);
  const sessionless = SESSIONLESS_COMMANDS.has(argv[0].toLowerCase());
  // Without this check the CLI would fall back to the latest session of any project.
  if (!sid && !sessionless) return fail(409, NO_SESSION);
  const full = sid && !sessionless ? [...argv, '--session', sid] : argv;
  const res = runCli(full, { cwd, sessionId: sid || undefined, platform: 'unknown' });

  return ok({ command: argv.join(' '), code: res.code, out: res.out, snapshot: buildSnapshot(sid, cwd) });
}

export function handleSelfTest(platform = 'claude') {
  const plat = platform === 'codex' ? 'codex' : 'claude';
  const res = selftest(plat);
  const checks = res.out
    .split('\n')
    .map((line) => line.match(/^\s+(ok|FAIL)\s+(.+)$/))
    .filter(Boolean)
    .map((m) => ({ ok: m[1] === 'ok', name: m[2].trim() }));
  return ok({ platform: plat, code: res.code, passed: checks.filter((c) => c.ok).length, total: checks.length, checks, out: res.out });
}

export function handleDoctor(sessionId, cwd = process.cwd()) {
  const sid = resolveSession(sessionId, cwd);
  const res = runCli(['doctor', ...(sid ? ['--session', sid] : []), '--cwd', cwd], { cwd });
  return ok({ code: res.code, out: res.out });
}

export function handleSyncMarkdown({ sessionId, file = 'CLAUDE.md', proven = false, includeMemory = false, dryRun = true, cwd = process.cwd() } = {}) {
  const sid = resolveSession(sessionId, cwd);
  const state = sid ? loadState(sid) : newState('', { cwd });
  const sessionRules = activeRules(state)
    .filter((r) => !proven || ruleVerdict(state, r) === 'worked')
    .map((r) => r.text);
  const memoryRules = includeMemory ? loadMemory(cwd).rules.map((k) => k.text) : [];
  const rules = [...sessionRules, ...memoryRules];
  if (!rules.length) return fail(400, proven ? 'No proven rules to sync yet.' : 'No rules to sync.');
  try {
    const superseded = state.rules.flatMap((r) => (r.history || []).map((h) => h.text));
    const result = syncRulesToMarkdown({ cwd, file, rules, superseded, dryRun: Boolean(dryRun) });
    return ok({ ...result, snapshot: buildSnapshot(sid, cwd) });
  } catch (err) {
    return fail(400, err.message);
  }
}

export function handleImportRules({ sessionId, text = '', target = 'session', cwd = process.cwd() } = {}) {
  const candidates = extractRulesFromText(text);
  if (!candidates.length) {
    return fail(400, 'No valid Reflector rules found. Format: "When <situation>, always|never <guidance> because <rationale>."');
  }
  const sid = resolveSession(sessionId, cwd);
  if (!sid && target !== 'memory') return fail(409, NO_SESSION);
  const added = [];
  const skipped = [];
  if (target === 'memory') {
    const cfg = loadConfig();
    for (const ruleText of candidates) {
      const res = rememberRule(cwd, { text: ruleText, session_id: sid || '' }, cfg, { reason: 'import' });
      if (res.created) added.push({ id: res.memoryRule.id, text: res.memoryRule.text });
      else skipped.push({ text: ruleText, reasons: res.errors || ['Already remembered in project memory.'] });
    }
  } else {
    updateState(sid, {}, (state) => {
      const settings = effectiveSettings(state);
      for (const ruleText of candidates) {
        const res = addRule(state, ruleText, { source: 'user', settings });
        if (res.ok) added.push({ id: res.rule.id, text: res.rule.text });
        else skipped.push({ text: ruleText, reasons: res.errors });
      }
    });
  }
  return ok({ target, added_count: added.length, skipped_count: skipped.length, added, skipped, snapshot: buildSnapshot(sid, cwd) });
}

export function handleInstallPack({ sessionId, packId = 'detected', target = 'session', cwd = process.cwd() } = {}) {
  const sid = resolveSession(sessionId, cwd);
  let result;
  if (target === 'memory') {
    result = installPack({ packId, target: 'memory', cwd });
  } else {
    if (!sid || !sessionExists(sid)) return fail(409, NO_SESSION);
    updateState(sid, {}, (state) => {
      result = installPack({ packId, target: 'session', state, settings: effectiveSettings(state), cwd });
    });
  }
  if (!result?.ok) return fail(400, result?.error || 'Could not install rule pack.');
  return ok({ ...result, snapshot: buildSnapshot(sid, cwd) });
}

export function handleVerifyRules({ cwd = process.cwd() } = {}) {
  return ok(verifyWorkspaceRules(cwd));
}
