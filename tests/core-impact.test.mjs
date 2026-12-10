// Unit and integration tests for Reflector's real-world core upgrades:
// failure classifiers, unbackticked CLI triggers, stale-edit guard, thrash circuit-breaker,
// specificity-ranked multi-rule matching, smart draft synthesis, CLAUDE.md sync & import, and redaction.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { detectCorrection, detectToolFailure } from '../scripts/lib/detect.mjs';
import { parseRule, ruleTriggers } from '../scripts/lib/rules.mjs';
import { runHook } from '../scripts/lib/hooks.mjs';
import { runCli } from '../scripts/lib/cli.mjs';
import { loadState, saveConfig } from '../scripts/lib/state.mjs';
import { draftRule, rulesForToolCall } from '../scripts/lib/engine.mjs';
import { MARKER_END, MARKER_START, auditWorkspace, extractRulesFromText, syncRulesToMarkdown } from '../scripts/lib/sync.mjs';
import { redact } from '../scripts/lib/util.mjs';
import { handleImportRules, handleSyncMarkdown, runPlaybook } from '../web/lib/api-handlers.mjs';
import { freshDataDir } from './helpers.mjs';

function withTempDir(fn) {
  const dataDir = freshDataDir();
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'reflector-work-'));
  try {
    return fn(workDir);
  } finally {
    fs.rmSync(dataDir, { recursive: true, force: true });
    fs.rmSync(workDir, { recursive: true, force: true });
  }
}

test('classifies real-world port, dependency, git, network, docker/db, and lint failures', () => {
  const port = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'node server.mjs' }, tool_response: 'Error: listen EADDRINUSE: address already in use :::3000' });
  assert.equal(port.subtype, 'port_in_use');

  const dep = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'npm install' }, tool_response: 'npm error ERESOLVE could not resolve peer dependency conflict' });
  assert.equal(dep.subtype, 'dependency_error');

  const git = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'git push origin main' }, error: 'fatal: rejected non-fast-forward' });
  assert.equal(git.subtype, 'git_error');

  const net = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'curl http://localhost:8080/health' }, tool_response: 'connect ECONNREFUSED 127.0.0.1:8080' });
  assert.equal(net.subtype, 'network_error');

  const docker = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'docker ps' }, tool_response: 'Cannot connect to the Docker daemon at unix:///var/run/docker.sock' });
  assert.equal(docker.subtype, 'env_error');

  const lint = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'eslint src/' }, error: 'src/a.ts: 3 problems (3 errors, 0 warnings)' });
  assert.equal(lint.type, 'code');
  assert.equal(lint.subtype, 'lint_error');
});

test('detects natural real-world developer corrections without neutral false positives', () => {
  assert.equal(detectCorrection("Don't use npm here, use pnpm instead.").type, 'reasoning');
  assert.equal(detectCorrection('Please use vitest instead of jest for unit tests.').type, 'reasoning');
  assert.equal(detectCorrection('Revert that last edit to routes.ts').type, 'reasoning');
  assert.equal(detectCorrection('You broke the auth middleware!').type, 'code');
  assert.equal(detectCorrection('Why are you still putting semicolons everywhere?').type, 'recall');
  assert.equal(detectCorrection('Looks clean, let us ship it.'), null);
});

test('extracts CLI command triggers even without backticks and maps ripgrep alias', () => {
  const t1 = ruleTriggers(parseRule('When running pytest in this repo, always pass -q because verbose output hides failures.'), null);
  assert.ok(t1.command_heads.includes('pytest'));

  const t2 = ruleTriggers(parseRule('When pushing with git push, always pull with rebase first because main moves fast.'), null);
  assert.ok(t2.command_heads.includes('git push'));

  const t3 = ruleTriggers(parseRule('When searching with ripgrep, never pass --foo because it is invalid.'), null);
  assert.ok(t3.command_heads.includes('rg'));
});

test('stale-edit guard catches unread re-edits even with changed input and clears after Read', () => {
  withTempDir((tmp) => {
    const base = { session_id: 'stale-s1', cwd: tmp };
    runHook('session-start', { ...base, source: 'startup' }, 'claude');
    runHook('user-prompt', { ...base, prompt: 'Fix src/api.ts' }, 'claude');

    // First Edit fails
    runHook('pre-tool', { ...base, tool_name: 'Edit', tool_use_id: 'e1', tool_input: { file_path: 'src/api.ts', old_string: 'oldA' } }, 'claude');
    runHook('post-tool', { ...base, hook_event_name: 'PostToolUseFailure', tool_name: 'Edit', tool_use_id: 'e1', tool_input: { file_path: 'src/api.ts', old_string: 'oldA' }, error: 'String to replace not found in file src/api.ts' }, 'claude');

    // Second Edit on same file with DIFFERENT old_string (so byte-hash preflight wouldn't trigger!)
    const warnOut = runHook('pre-tool', { ...base, tool_name: 'Edit', tool_use_id: 'e2', tool_input: { file_path: 'src/api.ts', old_string: 'oldB' } }, 'claude');
    assert.match(warnOut?.hookSpecificOutput?.additionalContext || '', /Stale-edit guard/);

    // In block mode, unread re-edit is denied
    saveConfig({ preflight: 'block' });
    const blockOut = runHook('pre-tool', { ...base, tool_name: 'Edit', tool_use_id: 'e3', tool_input: { file_path: 'src/api.ts', old_string: 'oldC' } }, 'claude');
    assert.equal(blockOut?.hookSpecificOutput?.permissionDecision, 'deny');

    // After reading the file, guard clears!
    runHook('pre-tool', { ...base, tool_name: 'Read', tool_use_id: 'r1', tool_input: { file_path: 'src/api.ts' } }, 'claude');
    const clearOut = runHook('pre-tool', { ...base, tool_name: 'Edit', tool_use_id: 'e4', tool_input: { file_path: 'src/api.ts', old_string: 'exactLine' } }, 'claude');
    assert.equal(clearOut, null);
  });
});

test('thrash circuit-breaker intervenes on 3 consecutive varied failures and resets on success', () => {
  withTempDir((tmp) => {
    const base = { session_id: 'thrash-s1', cwd: tmp };
    runHook('session-start', { ...base, source: 'startup' }, 'claude');
    runHook('user-prompt', { ...base, prompt: 'Start server and push' }, 'claude');

    const fail = (id, cmd, err) => {
      runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: id, tool_input: { command: cmd } }, 'claude');
      return runHook('post-tool', { ...base, hook_event_name: 'PostToolUseFailure', tool_name: 'Bash', tool_use_id: id, tool_input: { command: cmd }, error: err }, 'claude');
    };

    assert.equal(fail('t1', 'node server.mjs', 'Error: listen EADDRINUSE: address already in use :::3000'), null);
    assert.equal(fail('t2', 'git push origin main', 'fatal: rejected non-fast-forward'), null);
    const third = fail('t3', 'docker ps', 'Cannot connect to the Docker daemon');
    assert.match(third?.hookSpecificOutput?.additionalContext || '', /Thrash breaker: 3 consecutive tool failures/);
    assert.equal(loadState('thrash-s1').thrash_alerts, 1);

    // Success resets streak
    runHook('post-tool', { ...base, hook_event_name: 'PostToolUse', tool_name: 'Bash', tool_use_id: 'ok1', tool_input: { command: 'echo ok' }, tool_response: 'ok' }, 'codex');
    assert.equal(loadState('thrash-s1').failure_streak, 0);
  });
});

test('rulesForToolCall ranks exact path and command specificity and PreToolUse injects up to 2 complementary rules', () => {
  withTempDir((tmp) => {
    const base = { session_id: 'rank-s1', cwd: tmp };
    runHook('session-start', { ...base, source: 'startup' }, 'claude');
    runHook('user-prompt', { ...base, prompt: 'Edit API file' }, 'claude');

    assert.equal(runCli(['add', 'When editing with Edit, always Read the file first because stale lines fail.', '--session', 'rank-s1']).code, 0);
    assert.equal(runCli(['add', 'When changing files under `src/api/`, always keep JSON keys camelCase because mobile clients break.', '--session', 'rank-s1']).code, 0);

    const state = loadState('rank-s1');
    const ranked = rulesForToolCall(state, 'Edit', { file_path: 'src/api/users.ts' }, { max: 3, ignoreCooldown: true });
    assert.equal(ranked.length, 2);
    // Exact path match (+4) must rank ahead of generic tool match (+1)
    assert.equal(ranked[0].rule.id, 'r2');
    assert.equal(ranked[1].rule.id, 'r1');

    const pre = runHook('pre-tool', { ...base, tool_name: 'Edit', tool_use_id: 'rk-1', tool_input: { file_path: 'src/api/users.ts' } }, 'claude');
    const ctx = pre?.hookSpecificOutput?.additionalContext || '';
    assert.match(ctx, /Rule r2 applies/);
    assert.match(ctx, /Rule r1 applies/);
  });
});

test('draftRule synthesizes validated rules for directory fixes, env prefixes, and port cleanup', () => {
  withTempDir((tmp) => {
    const base = { session_id: 'draft-s1', cwd: tmp };
    runHook('session-start', { ...base, source: 'startup' }, 'claude');
    runHook('user-prompt', { ...base, prompt: 'Run tests' }, 'claude');

    // Env prefix recovery: npm test -> NODE_ENV=test npm test
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'd1', tool_input: { command: 'npm test' } }, 'claude');
    runHook('post-tool', { ...base, hook_event_name: 'PostToolUseFailure', tool_name: 'Bash', tool_use_id: 'd1', tool_input: { command: 'npm test' }, error: 'Error: DATABASE_URL required unless NODE_ENV=test' }, 'claude');
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'd2', tool_input: { command: 'NODE_ENV=test npm test' } }, 'claude');
    runHook('stop', { ...base, stop_hook_active: true, last_assistant_message: 'Tests passed with NODE_ENV=test.' }, 'claude');

    const st = loadState('draft-s1');
    const draft = draftRule(st, st.patterns[0]);
    assert.ok(draft, 'expected validated env-prefix draft rule');
    assert.match(draft, /NODE_ENV=test/);

    // Directory fix recovery: pytest -> cd backend && pytest
    runHook('user-prompt', { ...base, prompt: 'Run pytest' }, 'claude');
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'd3', tool_input: { command: 'pytest -q' } }, 'claude');
    runHook('post-tool', { ...base, hook_event_name: 'PostToolUseFailure', tool_name: 'Bash', tool_use_id: 'd3', tool_input: { command: 'pytest -q' }, error: "ModuleNotFoundError: No module named 'app'" }, 'claude');
    runHook('pre-tool', { ...base, tool_name: 'Bash', tool_use_id: 'd4', tool_input: { command: 'cd backend && pytest -q' } }, 'claude');
    runHook('stop', { ...base, stop_hook_active: true, last_assistant_message: 'Ran from backend.' }, 'claude');

    const st2 = loadState('draft-s1');
    const dirDraft = draftRule(st2, st2.patterns[1]);
    assert.ok(dirDraft, 'expected validated directory draft rule');
    assert.match(dirDraft, /cd backend && pytest -q/);
  });
});

test('sync-md safely manages CLAUDE.md markers, deduplicates manual rules, blocks traversal, and supports import & audit', () => {
  withTempDir((tmp) => {
    const repo = path.join(tmp, 'repo');
    fs.mkdirSync(path.join(repo, '.git'), { recursive: true });
    const claudeMd = path.join(repo, 'CLAUDE.md');
    fs.writeFileSync(
      claudeMd,
      '# Repo Notes\n\nManual guidance stays untouched.\n\n- When running `pytest` in this repo, always run it from backend/ because root imports fail.\n',
      'utf8',
    );

    const rules = [
      'When running `pytest` in this repo, always run it from backend/ because root imports fail.',
      'When editing TypeScript files under `src/`, always run `npm run check` because syntax errors break CI.',
    ];

    // Dry run does not mutate file
    const dry = syncRulesToMarkdown({ cwd: repo, file: 'CLAUDE.md', rules, dryRun: true });
    assert.equal(dry.syncedCount, 1);
    assert.equal(dry.skipped.length, 1);
    assert.ok(!fs.readFileSync(claudeMd, 'utf8').includes(MARKER_START));

    // Real write inserts managed block without clobbering manual text
    const written = syncRulesToMarkdown({ cwd: repo, file: 'CLAUDE.md', rules, dryRun: false });
    assert.equal(written.changed, true);
    const content = fs.readFileSync(claudeMd, 'utf8');
    assert.match(content, /Manual guidance stays untouched\./);
    assert.ok(content.includes(MARKER_START) && content.includes(MARKER_END));

    // Re-running with same rules is idempotent
    const second = syncRulesToMarkdown({ cwd: repo, file: 'CLAUDE.md', rules, dryRun: false });
    assert.equal(second.changed, false);

    // Path traversal is rejected
    assert.throws(() => syncRulesToMarkdown({ cwd: repo, file: '../escape.md', rules }), /inside the project root/);

    // Import rules via CLI + audit
    const base = { session_id: 'sync-s1', cwd: repo };
    runHook('session-start', { ...base, source: 'startup' }, 'claude');
    runHook('user-prompt', { ...base, prompt: 'start' }, 'claude');
    const imp = runCli(['import', 'CLAUDE.md', '--session', 'sync-s1', '--cwd', repo], { cwd: repo });
    assert.equal(imp.code, 0);
    assert.match(imp.out, /Imported 2 rule\(s\)/);

    const aud = runCli(['audit', '--session', 'sync-s1', '--cwd', repo], { cwd: repo });
    assert.equal(aud.code, 0);
    assert.match(aud.out, /Reflector managed block/);
    assert.equal(auditWorkspace(repo, loadState('sync-s1'), { preflight: 'warn', memory: 'off' }).docs['CLAUDE.md'].hasManagedBlock, true);
  });
});

test('redacts expanded API key formats and supports API sync/import and new playbooks', () => {
  const fakeOpenAi = `${'sk'}-${'proj'}-${'a'.repeat(22)}`;
  const fakeGoogle = `${'AIza'}${'SyD'}${'0'.repeat(32)}`;
  const fakeNpm = `${'npm'}_${'b'.repeat(28)}`;
  const fakePypi = `${'pypi'}-${'c'.repeat(28)}`;
  const fakeAwsSts = `${'ASIA'}${'1'.repeat(16)}`;
  assert.equal(redact(`key ${fakeOpenAi}`), 'key [redacted]');
  assert.equal(redact(`google ${fakeGoogle}`), 'google [redacted]');
  assert.equal(redact(`token ${fakeNpm}`), 'token [redacted]');
  assert.equal(redact(`pypi ${fakePypi}`), 'pypi [redacted]');
  assert.equal(redact(`aws ${fakeAwsSts}`), 'aws [redacted]');

  assert.equal(extractRulesFromText('["When running `tsc`, always pass `--noEmit` because build emits clutter."]').length, 1);

  withTempDir((tmp) => {
    const repo = path.join(tmp, 'work');
    fs.mkdirSync(path.join(repo, '.git'), { recursive: true });
    const pb1 = runPlaybook({ playbook: 'stale-edit-and-thrash', sessionId: 'api-core-1', platform: 'claude', cwd: repo });
    assert.equal(pb1.status, 200);
    assert.equal(pb1.body.steps.length, 8);
    assert.ok(pb1.body.snapshot.summary.thrash_alerts >= 1);

    const pb2 = runPlaybook({ playbook: 'env-recovery-draft', sessionId: 'api-core-2', platform: 'claude', cwd: repo });
    assert.equal(pb2.status, 200);
    assert.ok(pb2.body.snapshot.state.patterns.some((p) => /NODE_ENV=test/.test(p.draft_rule || '')));

    const impRes = handleImportRules({
      sessionId: 'api-core-2',
      text: '- When running `npm run build`, always run `npm run lint` first because syntax errors fail CI.',
      target: 'session',
      cwd: repo,
    });
    assert.equal(impRes.status, 200);
    assert.equal(impRes.body.added_count, 1);

    const syncRes = handleSyncMarkdown({ sessionId: 'api-core-2', file: 'AGENTS.md', proven: false, dryRun: false, cwd: repo });
    assert.equal(syncRes.status, 200);
    assert.equal(syncRes.body.syncedCount, 1);
    assert.ok(fs.existsSync(path.join(repo, 'AGENTS.md')));
  });
});
