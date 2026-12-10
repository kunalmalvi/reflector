// Pure API handler logic for the Reflector web workbench.
// Directly invokes the real Reflector engine, detection, hooks, CLI, validator, and memory modules.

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
  saveConfig,
  sessionExists,
  sessionsDir,
  thresholdFor,
  touchLatest,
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
import { runHook } from '../../scripts/lib/hooks.mjs';
import { VERSION, runCli } from '../../scripts/lib/cli.mjs';
import { ruleTriggers, validateRule } from '../../scripts/lib/rules.mjs';
import { loadMemory, projectRoot, rememberRule } from '../../scripts/lib/memory.mjs';
import { auditWorkspace, extractRulesFromText, syncRulesToMarkdown, verifyWorkspaceRules } from '../../scripts/lib/sync.mjs';
import { detectRepoStack, installPack } from '../../scripts/lib/packs.mjs';
import { computeWorkspaceAnalytics } from '../../scripts/lib/analytics.mjs';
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

// In-memory ring buffer of dispatched hook traces per session for live trace inspection.
const traceStore = new Map();
const MAX_TRACE_ENTRIES = 80;

function recordTrace(sessionId, entry) {
  const list = traceStore.get(sessionId) || [];
  list.unshift({
    id: `tr-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
    at: new Date().toISOString(),
    ...entry,
  });
  if (list.length > MAX_TRACE_ENTRIES) list.length = MAX_TRACE_ENTRIES;
  traceStore.set(sessionId, list);
  return list[0];
}

export function getTrace(sessionId) {
  return traceStore.get(sessionId) || [];
}

export function clearTrace(sessionId) {
  traceStore.delete(sessionId);
}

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
    clearTrace(DEMO_SESSION_ID);
  }
  if (!force && listSessions().length > 0) {
    return listSessions()[0].session_id;
  }

  const base = { session_id: DEMO_SESSION_ID, cwd };
  const fire = (hook, payload, label) => {
    const start = performance.now();
    const out = runHook(hook, { ...base, ...payload }, 'claude');
    const ms = Number((performance.now() - start).toFixed(2));
    recordTrace(DEMO_SESSION_ID, {
      hook,
      platform: 'claude',
      label,
      duration_ms: ms,
      input: payload,
      output: out,
    });
    return out;
  };

  fire('session-start', { source: 'startup' }, 'Session started');
  fire('user-prompt', { prompt: 'Run the backend pytest suite and verify API routes.' }, 'Prompt: run backend pytest');

  // 1st failure + successful recovery so Reflector learns the fix
  fire('pre-tool', { tool_name: 'Bash', tool_use_id: 'demo-p1', tool_input: { command: 'pytest -q' } }, 'Bash: pytest -q');
  fire(
    'post-tool',
    {
      hook_event_name: 'PostToolUseFailure',
      tool_name: 'Bash',
      tool_use_id: 'demo-p1',
      tool_input: { command: 'pytest -q' },
      error: "Exit code 2\nModuleNotFoundError: No module named 'app'",
    },
    'Failure #1: ModuleNotFoundError',
  );
  fire('pre-tool', { tool_name: 'Bash', tool_use_id: 'demo-p-fix', tool_input: { command: 'cd backend && pytest -q' } }, 'Retry: cd backend && pytest -q');
  fire('stop', { stop_hook_active: true, last_assistant_message: 'Ran pytest from backend directory and tests passed.' }, 'Turn end (confirms fix)');

  // 2nd & 3rd failures -> early warning + threshold rule request with learned fix & draft
  fire('user-prompt', { prompt: 'Re-run pytest after updating the health endpoint.' }, 'Prompt: re-run pytest');
  for (let i = 2; i <= 3; i++) {
    const id = `demo-p${i}`;
    fire('pre-tool', { tool_name: 'Bash', tool_use_id: id, tool_input: { command: 'pytest -q' } }, `Bash: pytest -q (#${i})`);
    fire(
      'post-tool',
      {
        hook_event_name: 'PostToolUseFailure',
        tool_name: 'Bash',
        tool_use_id: id,
        tool_input: { command: 'pytest -q' },
        error: "Exit code 2\nModuleNotFoundError: No module named 'app'",
      },
      `Failure #${i}: ModuleNotFoundError`,
    );
  }

  fire(
    'stop',
    {
      stop_hook_active: false,
      last_assistant_message:
        'I noticed I made this mistake 3 times. Adding rule [p1]: "When running `pytest` in this repo, always run it from the backend directory because running it from the root fails with ModuleNotFoundError."',
    },
    'Stop: saved rule r1 from reply',
  );

  // Next prompt injects r1 and matching pre-tool triggers r1 reminder -> verdict = worked
  fire('user-prompt', { prompt: 'Now update src/routes.ts and check pytest again.' }, 'Prompt: update routes & test');
  fire('pre-tool', { tool_name: 'Bash', tool_use_id: 'demo-p-ok', tool_input: { command: 'pytest -q tests' } }, 'PreToolUse: r1 reminder fired');

  // Pattern p2: Edit mismatch at 2/3 with a learned fix (Read before Edit) so draftRule() is populated!
  fire('pre-tool', { tool_name: 'Edit', tool_use_id: 'demo-e1', tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' } }, 'Edit src/routes.ts (#1)');
  fire(
    'post-tool',
    {
      hook_event_name: 'PostToolUseFailure',
      tool_name: 'Edit',
      tool_use_id: 'demo-e1',
      tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' },
      error: 'String to replace not found in file src/routes.ts',
    },
    'Failure #1: Edit mismatch',
  );
  fire('pre-tool', { tool_name: 'Read', tool_use_id: 'demo-r1', tool_input: { file_path: 'src/routes.ts' } }, 'Read src/routes.ts');
  fire('pre-tool', { tool_name: 'Edit', tool_use_id: 'demo-e-fix', tool_input: { file_path: 'src/routes.ts', old_string: 'router.get("/health")' } }, 'Edit src/routes.ts (succeeded)');
  fire('stop', { stop_hook_active: true, last_assistant_message: 'Updated src/routes.ts after reading it.' }, 'Turn end (confirms Read->Edit fix)');

  fire('user-prompt', { prompt: 'No, I already told you to keep JSON responses camelCase in api handlers.' }, 'Prompt: user recall correction');

  fire('pre-tool', { tool_name: 'Edit', tool_use_id: 'demo-e2', tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' } }, 'Edit src/routes.ts (#2)');
  fire(
    'post-tool',
    {
      hook_event_name: 'PostToolUseFailure',
      tool_name: 'Edit',
      tool_use_id: 'demo-e2',
      tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' },
      error: 'String to replace not found in file src/routes.ts',
    },
    'Failure #2: Edit mismatch (early warning)',
  );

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
    const draft = p.status !== 'ruled' ? draftRule(state, p) : null;
    return {
      ...p,
      threshold: thresholdFor(settings, p.type),
      last_description: lastMistake?.description || '',
      draft_rule: draft,
    };
  });

  const learnedFixes = state.patterns.flatMap((p) =>
    (p.fixes || []).map((f, idx) => ({
      id: `${p.id}-fix-${idx + 1}`,
      pattern_id: p.id,
      type: p.type,
      subtype: p.subtype,
      failed: f.failed,
      worked: f.worked,
      between: f.between || [],
      turn: f.turn,
    })),
  );

  const mem = loadMemory(cwd);
  const report = runCli(['report', '--session', targetId], { cwd, platform: state.platform }).out;
  const exportAll = runCli(['export', '--session', targetId], { cwd, platform: state.platform }).out;
  const exportProven = runCli(['export', '--proven', '--session', targetId], { cwd, platform: state.platform }).out;
  const failedToolCalls = state.mistakes.filter((m) => m.source === 'tool').length;
  const remindersFired = state.rules.reduce((sum, r) => sum + (r.applied || 0), 0);
  const workspaceAudit = auditWorkspace(cwd, state, config);

  return {
    version: VERSION,
    session_id: targetId,
    sessions: listSessions(),
    state: {
      ...state,
      rules: enrichedRules,
      patterns: enrichedPatterns,
    },
    learned_fixes: learnedFixes,
    trace: getTrace(targetId),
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
      reminders_fired: remindersFired,
      thrash_alerts: state.thrash_alerts || 0,
    },
    settings,
    config,
    config_path: configPath(),
    memory: {
      enabled: config.memory === 'project',
      project_root: projectRoot(cwd),
      rules: mem.rules || [],
    },
    workspace_audit: workspaceAudit,
    packs: detectRepoStack(cwd),
    analytics: computeWorkspaceAnalytics(cwd),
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

export function deleteSessionById(sessionId, cwd = process.cwd()) {
  if (!sessionId || !sessionExists(sessionId)) {
    return { status: 404, body: { error: `Session "${sessionId}" not found.` } };
  }
  deleteState(sessionId);
  clearTrace(sessionId);
  const remaining = listSessions();
  const nextId = remaining[0]?.session_id || seedDemoSession(cwd, false);
  return { status: 200, body: { deleted: sessionId, snapshot: buildSnapshot(nextId, cwd) } };
}

export function dispatchHook({ sessionId, hook, platform = 'claude', payload = {}, label = '', cwd = process.cwd() } = {}) {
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
  const start = performance.now();
  const hookOutput = runHook(hook, input, plat);
  const durationMs = Number((performance.now() - start).toFixed(2));
  const traceEntry = recordTrace(sid, {
    hook,
    platform: plat,
    label: label || `${hook} (${plat})`,
    duration_ms: durationMs,
    input: payload,
    output: hookOutput,
  });

  return {
    status: 200,
    body: {
      hook,
      platform: plat,
      duration_ms: durationMs,
      input,
      output: hookOutput,
      trace_entry: traceEntry,
      snapshot: buildSnapshot(sid, cwd),
    },
  };
}

// Multi-step end-to-end playbooks demonstrating real Reflector workflows in one click.
export function runPlaybook({ playbook, sessionId, platform = 'claude', cwd = process.cwd() } = {}) {
  const sid = String(sessionId || DEMO_SESSION_ID).trim();
  const plat = platform === 'codex' ? 'codex' : 'claude';
  const suffix = Date.now().toString(36).slice(-4);
  const failEvent = plat === 'codex' ? 'PostToolUse' : 'PostToolUseFailure';
  const steps = [];

  const exec = (hook, payload, label) => {
    const res = dispatchHook({ sessionId: sid, hook, platform: plat, payload, label, cwd });
    steps.push({
      label,
      hook,
      duration_ms: res.body.duration_ms,
      output: res.body.output,
    });
    return res.body.output;
  };

  if (playbook === 'edit-threshold-and-save') {
    const uid = `pb-edit-${suffix}`;
    exec('pre-tool', { tool_name: 'Edit', tool_use_id: uid, tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' } }, '1. PreToolUse: Edit src/routes.ts');
    exec(
      'post-tool',
      plat === 'codex'
        ? { hook_event_name: failEvent, tool_name: 'Edit', tool_use_id: uid, tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' }, tool_response: 'Error: String to replace not found in file src/routes.ts' }
        : { hook_event_name: failEvent, tool_name: 'Edit', tool_use_id: uid, tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' }, error: 'String to replace not found in file src/routes.ts' },
      '2. PostToolUseFailure: hits threshold -> rule requested',
    );
    exec(
      'stop',
      {
        stop_hook_active: false,
        last_assistant_message:
          'I noticed I made this mistake 3 times. Adding rule [p2]: "When changing a file with the Edit tool, always Read the current file contents right before the edit and copy old_string from that output because stale edits fail with String to replace not found."',
      },
      '3. Stop: agent writes rule -> validated & activated',
    );
    exec('pre-tool', { tool_name: 'Edit', tool_use_id: `${uid}-check`, tool_input: { file_path: 'src/users.ts', old_string: 'export function list()' } }, '4. PreToolUse: rule reminder fires before next Edit');
  } else if (playbook === 'correction-and-ack') {
    exec('user-prompt', { prompt: 'Use pnpm instead of npm in this workspace.' }, '1. User prompt without trigger words');
    exec('stop', { stop_hook_active: false, last_assistant_message: "You're right, my mistake — I'll use pnpm going forward." }, '2. Stop: agent acknowledgement caught by detectAcknowledgement()');
    exec('user-prompt', { prompt: 'No, I already told you for the third time to use pnpm instead of npm!' }, '3. User prompt: ordinal boost lifts count to 3 -> rule requested');
  } else if (playbook === 'compaction-and-subagent') {
    exec('session-start', { source: 'compact' }, '1. SessionStart (compact): restores active rules');
    exec('subagent-start', { agent_id: `sub-${suffix}`, agent_type: 'explore' }, '2. SubagentStart: propagates session rules to subagent');
    exec('user-prompt', { agent_id: `sub-${suffix}`, prompt: 'No, that is wrong — check the other folder.' }, '3. Subagent prompt: safely ignored as non-user correction');
  } else if (playbook === 'preflight-blind-retry') {
    const cmd = `tsc --noEmit --project tsconfig.${suffix}.json`;
    const u1 = `pb-pf-1-${suffix}`;
    const u2 = `pb-pf-2-${suffix}`;
    const u3 = `pb-pf-3-${suffix}`;
    exec('pre-tool', { tool_name: 'Bash', tool_use_id: u1, tool_input: { command: cmd } }, '1. PreToolUse: tsc attempt #1');
    exec('post-tool', { hook_event_name: failEvent, tool_name: 'Bash', tool_use_id: u1, tool_input: { command: cmd }, error: 'error TS5058: The specified path does not exist.', tool_response: 'error TS5058: The specified path does not exist.' }, '2. Failure #1 recorded');
    exec('pre-tool', { tool_name: 'Bash', tool_use_id: u2, tool_input: { command: cmd } }, '3. PreToolUse: identical retry #2 flagged before execution');
    exec('post-tool', { hook_event_name: failEvent, tool_name: 'Bash', tool_use_id: u2, tool_input: { command: cmd }, error: 'error TS5058: The specified path does not exist.', tool_response: 'error TS5058: The specified path does not exist.' }, '4. Failure #2 recorded (early warning)');
    exec('pre-tool', { tool_name: 'Bash', tool_use_id: u3, tool_input: { command: cmd } }, '5. PreToolUse: immediate retry #3 (warns or blocks if preflight=block)');
  } else if (playbook === 'stale-edit-and-thrash') {
    const f = `src/auth-${suffix}.ts`;
    const e1 = `pb-st-1-${suffix}`;
    const e2 = `pb-st-2-${suffix}`;
    const b1 = `pb-th-1-${suffix}`;
    const b2 = `pb-th-2-${suffix}`;
    exec('user-prompt', { prompt: `Patch ${f}, restart dev server, and push branch` }, '1. UserPromptSubmit: start fresh turn');
    exec('pre-tool', { tool_name: 'Edit', tool_use_id: e1, tool_input: { file_path: f, old_string: 'const token = req.headers.auth' } }, `2. PreToolUse: Edit ${f} (attempt #1)`);
    exec('post-tool', { hook_event_name: failEvent, tool_name: 'Edit', tool_use_id: e1, tool_input: { file_path: f, old_string: 'const token = req.headers.auth' }, error: `String to replace not found in file ${f}`, tool_response: `apply_patch verification failed: failed to find expected lines in ${f}` }, '3. Failure #1: Edit mismatch recorded');
    exec('pre-tool', { tool_name: 'Edit', tool_use_id: e2, tool_input: { file_path: f, old_string: 'const token = req.headers.authorization' } }, '4. PreToolUse: Stale-edit guard catches re-edit without Read');
    exec('pre-tool', { tool_name: 'Bash', tool_use_id: b1, tool_input: { command: 'node server.mjs' } }, '5. PreToolUse: start dev server');
    exec('post-tool', { hook_event_name: failEvent, tool_name: 'Bash', tool_use_id: b1, tool_input: { command: 'node server.mjs' }, error: 'Error: listen EADDRINUSE: address already in use :::3000', tool_response: 'Error: listen EADDRINUSE: address already in use :::3000' }, '6. Failure #2: port_in_use (EADDRINUSE)');
    exec('pre-tool', { tool_name: 'Bash', tool_use_id: b2, tool_input: { command: 'git push origin main' } }, '7. PreToolUse: git push');
    exec('post-tool', { hook_event_name: failEvent, tool_name: 'Bash', tool_use_id: b2, tool_input: { command: 'git push origin main' }, error: 'fatal: rejected non-fast-forward', tool_response: 'fatal: rejected non-fast-forward' }, '8. Failure #3: Thrash circuit-breaker intervenes');
  } else if (playbook === 'env-recovery-draft') {
    const u1 = `pb-env-1-${suffix}`;
    const u2 = `pb-env-2-${suffix}`;
    exec('pre-tool', { tool_name: 'Bash', tool_use_id: u1, tool_input: { command: `npm test -- auth-${suffix}` } }, '1. PreToolUse: npm test without NODE_ENV');
    exec('post-tool', { hook_event_name: failEvent, tool_name: 'Bash', tool_use_id: u1, tool_input: { command: `npm test -- auth-${suffix}` }, error: 'Error: DATABASE_URL is required when NODE_ENV is not test', tool_response: 'Error: DATABASE_URL is required when NODE_ENV is not test' }, '2. Failure #1 recorded');
    exec('pre-tool', { tool_name: 'Bash', tool_use_id: u2, tool_input: { command: `NODE_ENV=test npm test -- auth-${suffix}` } }, '3. Retry: NODE_ENV=test npm test');
    exec('stop', { stop_hook_active: true, last_assistant_message: 'Passed with NODE_ENV=test.' }, '4. Stop: confirms env-var fix & synthesizes evidence draft rule');
  } else {
    return { status: 400, body: { error: `Unknown playbook "${playbook}".` } };
  }

  return {
    status: 200,
    body: {
      playbook,
      platform: plat,
      steps,
      snapshot: buildSnapshot(sid, cwd),
    },
  };
}

// Read-only Dry-Run Inspection Lab: evaluate prompts, tool calls, or agent replies without mutating session state.
export function handleInspect({ kind, sessionId, cwd = process.cwd(), prompt = '', reply = '', toolName = 'Bash', toolInput = {}, errorText = '' } = {}) {
  const sid = sessionId && sessionExists(sessionId) ? sessionId : listSessions()[0]?.session_id || DEMO_SESSION_ID;
  const state = loadState(sid, { cwd });
  const settings = effectiveSettings(state);

  if (kind === 'prompt') {
    const correction = detectCorrection(prompt);
    const relevantRules = rulesRelevantToPrompt(state, prompt, 5).map((r) => ({ id: r.id, text: r.text }));
    return {
      status: 200,
      body: {
        kind: 'prompt',
        correction,
        relevant_rules: relevantRules,
      },
    };
  }

  if (kind === 'tool') {
    const inputObj = toolInput && typeof toolInput === 'object' ? toolInput : {};
    const targets = callTargets(toolName, inputObj);
    const rankedMatches = rulesForToolCall(state, toolName, inputObj, { max: 3, ignoreCooldown: true }).map((m) => ({
      id: m.rule.id,
      text: m.rule.text,
      score: m.score,
      reasons: m.reasons,
      triggers: m.rule.triggers,
    }));
    const matchedRule = rankedMatches[0] || null;
    const hash = hashInput(toolName, inputObj);
    const preflight = preflightCheck(state, hash, settings);
    const guard = staleEditGuard(state, toolName, inputObj, settings);
    const failureDetection = errorText
      ? detectToolFailure({ tool_name: toolName, tool_input: inputObj, error: errorText })
      : null;
    return {
      status: 200,
      body: {
        kind: 'tool',
        targets,
        input_hash: hash,
        matched_rule: matchedRule,
        matched_rules: rankedMatches,
        preflight,
        stale_edit_guard: guard,
        failure_detection: failureDetection,
      },
    };
  }

  if (kind === 'reply') {
    const acknowledgement = detectAcknowledgement(reply, prompt || 'Please use tabs instead of spaces.');
    return {
      status: 200,
      body: {
        kind: 'reply',
        acknowledgement,
      },
    };
  }

  return { status: 400, body: { error: 'Unsupported inspect kind. Use prompt, tool, or reply.' } };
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

export function handleUpdateConfig({ patch = {}, sessionId, cwd = process.cwd() } = {}) {
  const current = loadConfig();
  const clean = {};

  if (patch.mode !== undefined) {
    if (!MODES.includes(patch.mode)) return { status: 400, body: { error: `Invalid mode "${patch.mode}".` } };
    clean.mode = patch.mode;
  }
  if (patch.threshold !== undefined) {
    const n = Number.parseInt(patch.threshold, 10);
    if (!Number.isInteger(n) || n < 2 || n > 20) return { status: 400, body: { error: 'Threshold must be between 2 and 20.' } };
    clean.threshold = n;
  }
  if (patch.preflight !== undefined) {
    if (!['warn', 'block', 'off'].includes(patch.preflight)) return { status: 400, body: { error: 'Preflight must be warn, block, or off.' } };
    clean.preflight = patch.preflight;
  }
  if (patch.stale_edit_guard !== undefined) {
    clean.stale_edit_guard = Boolean(patch.stale_edit_guard);
  }
  if (patch.thrash_threshold !== undefined) {
    const n = Number.parseInt(patch.thrash_threshold, 10);
    if (!Number.isInteger(n) || (n !== 0 && (n < 2 || n > 10))) {
      return { status: 400, body: { error: 'thrash_threshold must be 0 (off) or between 2 and 10.' } };
    }
    clean.thrash_threshold = n;
  }
  if (patch.reminders !== undefined) {
    clean.reminders = Boolean(patch.reminders);
  }
  if (patch.memory !== undefined) {
    if (!['off', 'project'].includes(patch.memory)) return { status: 400, body: { error: 'Memory must be off or project.' } };
    clean.memory = patch.memory;
  }
  if (patch.max_rules !== undefined) {
    const n = Number.parseInt(patch.max_rules, 10);
    if (!Number.isInteger(n) || n < 1 || n > 50) return { status: 400, body: { error: 'max_rules must be between 1 and 50.' } };
    clean.max_rules = n;
  }
  if (patch.ttl_hours !== undefined) {
    const n = Number.parseInt(patch.ttl_hours, 10);
    if (!Number.isInteger(n) || n < 1 || n > 720) return { status: 400, body: { error: 'ttl_hours must be between 1 and 720.' } };
    clean.ttl_hours = n;
  }
  if (patch.memory_max !== undefined) {
    const n = Number.parseInt(patch.memory_max, 10);
    if (!Number.isInteger(n) || n < 1 || n > 100) return { status: 400, body: { error: 'memory_max must be between 1 and 100.' } };
    clean.memory_max = n;
  }
  if (patch.memory_ttl_days !== undefined) {
    const n = Number.parseInt(patch.memory_ttl_days, 10);
    if (!Number.isInteger(n) || n < 1 || n > 365) return { status: 400, body: { error: 'memory_ttl_days must be between 1 and 365.' } };
    clean.memory_ttl_days = n;
  }
  if (patch.track && typeof patch.track === 'object') {
    const nextTrack = { ...current.track };
    for (const t of MISTAKE_TYPES) {
      if (t in patch.track) nextTrack[t] = Boolean(patch.track[t]);
    }
    clean.track = nextTrack;
  }
  if (patch.thresholds && typeof patch.thresholds === 'object') {
    const nextThresholds = { ...(current.thresholds || {}) };
    for (const t of MISTAKE_TYPES) {
      if (!(t in patch.thresholds)) continue;
      const val = patch.thresholds[t];
      if (val === '' || val === null || val === 'default') {
        delete nextThresholds[t];
      } else {
        const n = Number.parseInt(val, 10);
        if (!Number.isInteger(n) || n < 2 || n > 20) {
          return { status: 400, body: { error: `Per-type threshold for ${t} must be 2–20 or default.` } };
        }
        nextThresholds[t] = n;
      }
    }
    clean.thresholds = nextThresholds;
  }

  saveConfig(clean);
  const sid = sessionId && sessionExists(sessionId) ? sessionId : listSessions()[0]?.session_id || DEMO_SESSION_ID;
  return {
    status: 200,
    body: {
      config: loadConfig(),
      snapshot: buildSnapshot(sid, cwd),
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

  if (argv.some((arg) => arg === '--cwd' || arg.startsWith('--cwd='))) {
    return { status: 400, body: { error: 'The --cwd flag is not permitted through the HTTP API.' } };
  }

  const sid = sessionId && sessionExists(sessionId) ? sessionId : listSessions()[0]?.session_id || DEMO_SESSION_ID;
  const needsSession = ![
    'help',
    '-h',
    '--help',
    'version',
    '--version',
    'doctor',
    'selftest',
    'config',
    'track',
    'memory',
    'forget',
    'type-threshold',
    'preflight',
    'stale-guard',
    'thrash',
    'audit',
    'verify',
    'packs',
    'analytics',
  ].includes(argv[0].toLowerCase());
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

export function handleSyncMarkdown({ sessionId, file = 'CLAUDE.md', proven = false, includeMemory = false, dryRun = true, cwd = process.cwd() } = {}) {
  const sid = sessionId && sessionExists(sessionId) ? sessionId : listSessions()[0]?.session_id || DEMO_SESSION_ID;
  const state = loadState(sid, { cwd });
  const sessionRules = activeRules(state)
    .filter((r) => !proven || ruleVerdict(state, r) === 'worked')
    .map((r) => r.text);
  const memoryRules = includeMemory ? loadMemory(cwd).rules.map((k) => k.text) : [];
  const combined = [...sessionRules, ...memoryRules];
  try {
    const result = syncRulesToMarkdown({ cwd, file, rules: combined, dryRun: Boolean(dryRun) });
    return {
      status: 200,
      body: {
        ...result,
        snapshot: buildSnapshot(sid, cwd),
      },
    };
  } catch (err) {
    return { status: 400, body: { error: err.message } };
  }
}

export function handleImportRules({ sessionId, text = '', target = 'session', cwd = process.cwd() } = {}) {
  const sid = sessionId && sessionExists(sessionId) ? sessionId : listSessions()[0]?.session_id || DEMO_SESSION_ID;
  const candidates = extractRulesFromText(text);
  if (!candidates.length) {
    return { status: 400, body: { error: 'No valid Reflector rules found. Format: "When <situation>, always|never <guidance> because <rationale>."' } };
  }
  const added = [];
  const skipped = [];
  if (target === 'memory') {
    const cfg = loadConfig();
    for (const ruleText of candidates) {
      const res = rememberRule(cwd, { text: ruleText, session_id: sid }, cfg, { reason: 'import' });
      if (res.created) added.push({ id: res.memoryRule.id, text: res.memoryRule.text });
      else skipped.push({ text: ruleText, reasons: res.errors || ['Already remembered in project memory.'] });
    }
  } else {
    updateState(sid, { cwd }, (state) => {
      const settings = effectiveSettings(state);
      for (const ruleText of candidates) {
        const res = addRule(state, ruleText, { source: 'user', settings });
        if (res.ok) added.push({ id: res.rule.id, text: res.rule.text });
        else skipped.push({ text: ruleText, reasons: res.errors });
      }
    });
  }
  return {
    status: 200,
    body: {
      target,
      added_count: added.length,
      skipped_count: skipped.length,
      added,
      skipped,
      snapshot: buildSnapshot(sid, cwd),
    },
  };
}

export function handleInstallPack({ sessionId, packId = 'detected', target = 'session', cwd = process.cwd() } = {}) {
  const sid = sessionId && sessionExists(sessionId) ? sessionId : listSessions()[0]?.session_id || DEMO_SESSION_ID;
  let result;
  if (target === 'memory') {
    result = installPack({ packId, target: 'memory', cwd });
  } else {
    updateState(sid, { cwd }, (state) => {
      const settings = effectiveSettings(state);
      result = installPack({ packId, target: 'session', state, settings, cwd });
    });
  }
  if (!result?.ok) {
    return { status: 400, body: { error: result?.error || 'Could not install rule pack.' } };
  }
  return {
    status: 200,
    body: {
      ...result,
      snapshot: buildSnapshot(sid, cwd),
    },
  };
}

export function handleVerifyRules({ cwd = process.cwd() } = {}) {
  return {
    status: 200,
    body: verifyWorkspaceRules(cwd),
  };
}


