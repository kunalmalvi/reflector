// Pure API handler logic for the Reflector web workbench.
// Directly invokes the real Reflector engine, hooks, CLI, validator, and memory modules.

import fs from 'node:fs';
import path from 'node:path';
import {
  MISTAKE_TYPES,
  deleteState,
  effectiveSettings,
  loadConfig,
  loadState,
  sessionExists,
  sessionsDir,
  thresholdFor,
  touchLatest,
  updateState,
} from '../../scripts/lib/state.mjs';
import { activeRules, ruleVerdict } from '../../scripts/lib/engine.mjs';
import { runHook } from '../../scripts/lib/hooks.mjs';
import { VERSION, runCli } from '../../scripts/lib/cli.mjs';
import { ruleTriggers, validateRule } from '../../scripts/lib/rules.mjs';
import { loadMemory, projectRoot } from '../../scripts/lib/memory.mjs';
import { selftest } from '../../scripts/lib/selftest.mjs';
import { splitArgs } from '../../scripts/lib/util.mjs';

export const ALLOWED_HOOKS = new Set([
  'session-start',
  'user-prompt',
  'pre-tool',
  'post-tool',
  'stop',
  'subagent-start',
  'subagent-stop',
  'session-end',
]);

export const DEMO_SESSION_ID = 'demo-session';

export function listSessions() {
  const dir = sessionsDir();
  const entries = [];
  for (const name of fs.readdirSync(dir)) {
    if (!name.endsWith('.json') || name.includes('.corrupt-')) continue;
    const file = path.join(dir, name);
    try {
      const raw = JSON.parse(fs.readFileSync(file, 'utf8'));
      if (!raw || typeof raw !== 'object' || !raw.session_id) continue;
      entries.push({
        session_id: raw.session_id,
        platform: raw.platform || 'unknown',
        updated_at: raw.updated_at || raw.created_at || '',
        turns: raw.clock?.turn || 0,
        tool_calls: raw.clock?.tool_calls || 0,
        mistakes: Array.isArray(raw.mistakes) ? raw.mistakes.length : 0,
        active_rules: Array.isArray(raw.rules) ? raw.rules.filter((r) => r.status === 'active').length : 0,
        patterns: Array.isArray(raw.patterns) ? raw.patterns.length : 0,
      });
    } catch {
      /* ignore corrupt or temp files */
    }
  }
  return entries.sort((a, b) => String(b.updated_at).localeCompare(String(a.updated_at)));
}

export function seedDemoSession(cwd = process.cwd(), force = false) {
  if (force && sessionExists(DEMO_SESSION_ID)) {
    deleteState(DEMO_SESSION_ID);
  }
  if (!force && listSessions().length > 0) {
    return listSessions()[0].session_id;
  }

  const base = { session_id: DEMO_SESSION_ID, cwd };
  runHook('session-start', { ...base, source: 'startup' }, 'claude');
  runHook('user-prompt', { ...base, prompt: 'Run the backend pytest suite and check for failures.' }, 'claude');

  for (let i = 1; i <= 3; i++) {
    const id = `demo-pytest-${i}`;
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: id, tool_input: { command: 'pytest -q' } }, 'claude');
    runHook(
      'post-tool',
      {
        ...base,
        hook_event_name: 'PostToolUseFailure',
        tool_name: 'Bash',
        tool_use_id: id,
        tool_input: { command: 'pytest -q' },
        error: "Exit code 2\nModuleNotFoundError: No module named 'app'",
      },
      'claude',
    );
  }

  runHook(
    'stop',
    {
      ...base,
      stop_hook_active: false,
      last_assistant_message:
        'I noticed I made this mistake 3 times. Adding rule [p1]: "When running `pytest` in this repo, always run it from the backend directory because running it from the root fails with ModuleNotFoundError."',
    },
    'claude',
  );

  runHook('user-prompt', { ...base, prompt: 'Now run pytest tests and update src/routes.ts.' }, 'claude');
  runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'demo-pytest-ok', tool_input: { command: 'pytest -q tests' } }, 'claude');

  for (let i = 1; i <= 2; i++) {
    const id = `demo-edit-${i}`;
    runHook(
      'pre-tool',
      { ...base, tool_name: 'Edit', tool_use_id: id, tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' } },
      'claude',
    );
    runHook(
      'post-tool',
      {
        ...base,
        hook_event_name: 'PostToolUseFailure',
        tool_name: 'Edit',
        tool_use_id: id,
        tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' },
        error: 'String to replace not found in file src/routes.ts',
      },
      'claude',
    );
  }

  touchLatest(DEMO_SESSION_ID, cwd, 'claude');
  return DEMO_SESSION_ID;
}

export function buildSnapshot(sessionId, cwd = process.cwd()) {
  const sessions = listSessions();
  const targetId = sessionId && sessionExists(sessionId) ? sessionId : sessions[0]?.session_id || seedDemoSession(cwd, false);
  const state = loadState(targetId, { cwd, platform: 'claude' });
  const settings = effectiveSettings(state);
  const config = loadConfig();

  const counts = Object.fromEntries(MISTAKE_TYPES.map((t) => [t, 0]));
  for (const m of state.mistakes) counts[m.type] = (counts[m.type] || 0) + 1;

  const enrichedRules = state.rules.map((r) => {
    const after = (r.history || []).reduce((sum, h) => sum + (h.recurrences || 0), 0) + (r.recurrences || 0);
    return {
      ...r,
      after_recurrences: after,
      verdict: ruleVerdict(state, r),
    };
  });

  const enrichedPatterns = state.patterns.map((p) => {
    const lastMistake = state.mistakes.find((m) => m.id === p.mistake_ids.at(-1));
    return {
      ...p,
      threshold: thresholdFor(settings, p.type),
      last_description: lastMistake?.description || '',
    };
  });

  const mem = loadMemory(cwd);
  const report = runCli(['report', '--session', targetId], { cwd, platform: state.platform }).out;
  const exportAll = runCli(['export', '--session', targetId], { cwd, platform: state.platform }).out;
  const exportProven = runCli(['export', '--proven', '--session', targetId], { cwd, platform: state.platform }).out;

  return {
    version: VERSION,
    session_id: targetId,
    sessions: listSessions(),
    state: {
      ...state,
      rules: enrichedRules,
      patterns: enrichedPatterns,
    },
    counts,
    summary: {
      turns: state.clock.turn,
      tool_calls: state.clock.tool_calls,
      mistakes: state.mistakes.length,
      active_rules: activeRules(state).length,
      proposed_rules: state.rules.filter((r) => r.status === 'proposed').length,
      tracked_patterns: state.patterns.filter((p) => p.status === 'tracking' || p.status === 'pending').length,
    },
    settings,
    config,
    memory: {
      enabled: config.memory === 'project',
      project_root: projectRoot(cwd),
      rules: mem.rules || [],
    },
    report,
    export_all: exportAll,
    export_proven: exportProven,
  };
}

export function createNewSession({ sessionId, platform = 'claude', cwd = process.cwd() } = {}) {
  const cleanId = String(sessionId || `session-${Date.now().toString(36)}`)
    .trim()
    .replace(/[^A-Za-z0-9._-]/g, '-')
    .slice(0, 64);
  if (!cleanId) throw new Error('Session ID cannot be empty.');
  const plat = platform === 'codex' ? 'codex' : 'claude';
  updateState(cleanId, { cwd, platform: plat }, (state) => {
    state.platform = plat;
    state.cwd = cwd;
  });
  touchLatest(cleanId, cwd, plat);
  return buildSnapshot(cleanId, cwd);
}

export function dispatchHook({ sessionId, hook, platform = 'claude', payload = {}, cwd = process.cwd() } = {}) {
  if (!ALLOWED_HOOKS.has(hook)) {
    return { status: 400, body: { error: `Unsupported hook "${hook}". Allowed: ${[...ALLOWED_HOOKS].join(', ')}` } };
  }
  const sid = String(sessionId || DEMO_SESSION_ID).trim();
  const plat = platform === 'codex' ? 'codex' : 'claude';
  const input = {
    ...(payload && typeof payload === 'object' ? payload : {}),
    session_id: sid,
    cwd: payload?.cwd || cwd,
  };
  const hookOutput = runHook(hook, input, plat);
  return {
    status: 200,
    body: {
      hook,
      platform: plat,
      input,
      output: hookOutput,
      snapshot: buildSnapshot(sid, cwd),
    },
  };
}

export function handleValidate({ text = '', sessionId, cwd = process.cwd() } = {}) {
  const existing = sessionId && sessionExists(sessionId) ? loadState(sessionId, { cwd }).rules : [];
  const res = validateRule(String(text), { existing });
  const triggers = res.parsed ? ruleTriggers(res.parsed, null) : null;
  return {
    status: 200,
    body: {
      ok: res.ok,
      errors: res.errors,
      warnings: res.warnings,
      parsed: res.parsed,
      triggers,
      conflict: res.conflict ? { kind: res.conflict.kind, rule_id: res.conflict.rule.id, rule_text: res.conflict.rule.text } : null,
    },
  };
}

export function handleCli({ command = 'status', sessionId, cwd = process.cwd() } = {}) {
  const raw = String(command || '').trim();
  if (!raw) {
    return { status: 400, body: { error: 'Command cannot be empty.' } };
  }
  let argv = splitArgs(raw);
  if (argv[0] && /^(\/)?reflector(?::reflector)?$/i.test(argv[0])) {
    argv = argv.slice(1);
  }
  if (!argv.length) argv = ['status'];

  const sid = sessionId && sessionExists(sessionId) ? sessionId : listSessions()[0]?.session_id || DEMO_SESSION_ID;
  const needsSession = !['help', '-h', '--help', 'version', '--version', 'doctor', 'selftest', 'config', 'track', 'memory', 'forget', 'type-threshold', 'preflight'].includes(
    argv[0].toLowerCase(),
  );
  const fullArgv = needsSession && !argv.includes('--session') && !argv.includes('-s') ? [...argv, '--session', sid] : argv;
  const res = runCli(fullArgv, { cwd, sessionId: sid, platform: 'claude' });
  const nextSessionId = sessionExists(sid) ? sid : listSessions()[0]?.session_id || seedDemoSession(cwd, false);

  return {
    status: 200,
    body: {
      command: argv.join(' '),
      code: res.code,
      out: res.out,
      snapshot: buildSnapshot(nextSessionId, cwd),
    },
  };
}

export function handleSelfTest(platform = 'claude') {
  const plat = platform === 'codex' ? 'codex' : 'claude';
  const res = selftest(plat);
  const checks = res.out
    .split('\n')
    .filter((line) => /^\s+(ok|FAIL)\s+/.test(line))
    .map((line) => {
      const m = line.match(/^\s+(ok|FAIL)\s+(.+)$/);
      return { ok: m[1] === 'ok', name: m[2].trim() };
    });
  return {
    status: 200,
    body: {
      platform: plat,
      code: res.code,
      passed: checks.filter((c) => c.ok).length,
      total: checks.length,
      checks,
      out: res.out,
    },
  };
}

export function handleDoctor(sessionId, cwd = process.cwd()) {
  const sid = sessionId || listSessions()[0]?.session_id || DEMO_SESSION_ID;
  const res = runCli(['doctor', '--session', sid, '--cwd', cwd], { cwd, sessionId: sid });
  return {
    status: 200,
    body: {
      code: res.code,
      out: res.out,
    },
  };
}
