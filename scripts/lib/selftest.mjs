// End-to-end check of the installed copy: runs a scripted session through the real hook handlers
// in a temporary state directory and reports each step. Used by "reflector selftest".

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { runHook } from './hooks.mjs';

export function selftest(platform = 'claude') {
  const prevDir = process.env.REFLECTOR_DATA_DIR;
  const prevMemory = process.env.REFLECTOR_MEMORY;
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'reflector-selftest-'));
  process.env.REFLECTOR_DATA_DIR = tmp;
  const results = [];
  const check = (name, ok, detail = '') => results.push({ name, ok: Boolean(ok), detail });
  const sid = 'selftest';
  const base = { session_id: sid, cwd: tmp };
  const ctx = (out) => out?.hookSpecificOutput?.additionalContext || '';
  const failEvent = platform === 'codex' ? 'PostToolUse' : 'PostToolUseFailure';
  const failure = (id) =>
    platform === 'codex'
      ? { ...base, hook_event_name: failEvent, tool_name: 'Bash', tool_use_id: id, tool_input: { command: 'pytest -q' }, tool_response: "E   ModuleNotFoundError: No module named 'app'\n1 error in 0.2s" }
      : { ...base, hook_event_name: failEvent, tool_name: 'Bash', tool_use_id: id, tool_input: { command: 'pytest -q' }, error: "Exit code 2\nModuleNotFoundError: No module named 'app'" };
  try {
    runHook('session-start', { ...base, source: 'startup' }, platform);
    runHook('user-prompt', { ...base, prompt: 'run the tests' }, platform);
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'a', tool_input: { command: 'pytest -q' } }, platform);
    check('tool failure is recorded', !ctx(runHook('post-tool', failure('a'), platform)));
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'b', tool_input: { command: 'pytest -q' } }, platform);
    const second = ctx(runHook('post-tool', failure('b'), platform));
    check('early warning on the 2nd occurrence', /Same mistake 2 times|exact call/.test(second));
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'c', tool_input: { command: 'pytest -q' } }, platform);
    const third = ctx(runHook('post-tool', failure('c'), platform));
    check('rule requested on the 3rd occurrence', /Repeated mistake: pattern p1/.test(third));
    const stopped = runHook(
      'stop',
      { ...base, stop_hook_active: false, last_assistant_message: 'I noticed I made this mistake 3 times. Adding rule [p1]: "When running `pytest` in this repo, always run it from the backend directory because running it from the root fails with ModuleNotFoundError."' },
      platform,
    );
    check('rule saved from the reply', /r1 active/.test(stopped?.systemMessage || ''), stopped?.systemMessage);
    check('rule injected on the next prompt', /r1\. When running `pytest`/.test(ctx(runHook('user-prompt', { ...base, prompt: 'continue' }, platform))));
    const reminder = ctx(runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'd', tool_input: { command: 'pytest -q tests' } }, platform));
    check('rule reminded before a matching call', /Rule r1 applies/.test(reminder));
    const bad = runHook('stop', { ...base, stop_hook_active: false, last_assistant_message: 'Adding rule [p1]: "When coding, always be careful because errors."' }, platform);
    check('invalid rules are not saved', !/r2/.test(JSON.stringify(bad || {})));
    const restored = ctx(runHook('session-start', { ...base, source: 'compact' }, platform));
    check('rules restored after compaction', /restored after compaction/.test(restored));
    const sub = ctx(runHook('subagent-start', { ...base, agent_id: 'sub', agent_type: 'general-purpose' }, platform));
    check('subagents receive the rules', /r1\. When running `pytest`/.test(sub));
    const subPrompt = runHook('user-prompt', { ...base, agent_id: 'sub', prompt: 'No, that is wrong.' }, platform);
    check('subagent prompts are not treated as corrections', subPrompt === null);
    const flagged = ctx(runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'e', tool_input: { command: 'pytest -q' } }, platform));
    check('preflight flags a rerun of a failed call with nothing changed', /already failed/.test(flagged));
    // Stale-edit guard: after an Edit fails on a file, editing it again without Read warns even with different input.
    runHook('pre-tool', { ...base, tool_name: 'Edit', tool_use_id: 'ed-1', tool_input: { file_path: 'src/app.ts', old_string: 'v1' } }, platform);
    runHook(
      'post-tool',
      platform === 'codex'
        ? { ...base, hook_event_name: failEvent, tool_name: 'Edit', tool_use_id: 'ed-1', tool_input: { file_path: 'src/app.ts', old_string: 'v1' }, tool_response: 'apply_patch verification failed: failed to find expected lines' }
        : { ...base, hook_event_name: failEvent, tool_name: 'Edit', tool_use_id: 'ed-1', tool_input: { file_path: 'src/app.ts', old_string: 'v1' }, error: 'String to replace not found in file src/app.ts' },
      platform,
    );
    const guardOut = ctx(runHook('pre-tool', { ...base, tool_name: 'Edit', tool_use_id: 'ed-2', tool_input: { file_path: 'src/app.ts', old_string: 'v2' } }, platform));
    check('stale-edit guard warns before re-editing an unread failed file', /Stale-edit guard/.test(guardOut));
    // Thrash breaker: 3 consecutive varied failures triggers a strategy pause.
    runHook('user-prompt', { ...base, prompt: 'start the server and push' }, platform);
    const tFail = (id, cmd, err) =>
      platform === 'codex'
        ? { ...base, hook_event_name: failEvent, tool_name: 'Bash', tool_use_id: id, tool_input: { command: cmd }, tool_response: err }
        : { ...base, hook_event_name: failEvent, tool_name: 'Bash', tool_use_id: id, tool_input: { command: cmd }, error: err };
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'th-1', tool_input: { command: 'node server.mjs' } }, platform);
    runHook('post-tool', tFail('th-1', 'node server.mjs', 'Error: listen EADDRINUSE: address already in use :::3000'), platform);
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'th-2', tool_input: { command: 'git push origin main' } }, platform);
    runHook('post-tool', tFail('th-2', 'git push origin main', 'fatal: rejected non-fast-forward'), platform);
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'th-3', tool_input: { command: 'docker ps' } }, platform);
    const thrashOut = ctx(runHook('post-tool', tFail('th-3', 'docker ps', 'Cannot connect to the Docker daemon'), platform));
    check('thrash breaker intervenes on consecutive tool failures', /Thrash breaker/.test(thrashOut));
    process.env.REFLECTOR_MEMORY = 'project';
    const kept = runHook('stop', { ...base, stop_hook_active: true, last_assistant_message: 'Done.' }, platform);
    const next = runHook('session-start', { session_id: `${sid}-2`, cwd: tmp, source: 'startup' }, platform);
    check('project memory keeps a proven rule for the next session (when on)', /remembered r1/.test(kept?.systemMessage || '') && /r1\. When running `pytest`/.test(ctx(next)));
  } catch (err) {
    check('no exceptions', false, err.stack || String(err));
  } finally {
    if (prevMemory === undefined) delete process.env.REFLECTOR_MEMORY;
    else process.env.REFLECTOR_MEMORY = prevMemory;
    if (prevDir === undefined) delete process.env.REFLECTOR_DATA_DIR;
    else process.env.REFLECTOR_DATA_DIR = prevDir;
    fs.rmSync(tmp, { recursive: true, force: true });
  }
  const failed = results.filter((r) => !r.ok);
  const out = [
    `Reflector self-test (${platform} hook payloads):`,
    ...results.map((r) => `  ${r.ok ? 'ok  ' : 'FAIL'} ${r.name}${!r.ok && r.detail ? `\n       ${r.detail}` : ''}`),
    failed.length ? `${failed.length} check(s) failed.` : 'All checks passed.',
  ];
  return { code: failed.length ? 1 : 0, out: out.join('\n') };
}
