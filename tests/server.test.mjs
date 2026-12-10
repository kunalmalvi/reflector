import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { freshDataDir } from './helpers.mjs';
import {
  DEMO_SESSION_ID,
  buildSnapshot,
  dispatchHook,
  handleCli,
  handleSelfTest,
  handleValidate,
  seedDemoSession,
} from '../web/lib/api-handlers.mjs';
import { createAppServer } from '../server.mjs';

test('demo session seeds active rule r1 and tracked pattern p2', () => {
  const dir = freshDataDir();
  try {
    const id = seedDemoSession(dir, false);
    assert.equal(id, DEMO_SESSION_ID);
    const snap = buildSnapshot(id, dir);
    assert.equal(snap.summary.active_rules, 1);
    assert.equal(snap.summary.mistakes, 5);
    assert.equal(snap.state.rules[0].id, 'r1');
    assert.equal(snap.state.rules[0].verdict, 'worked');
    assert.equal(snap.state.patterns.length, 2);
    assert.equal(snap.state.patterns[1].count, 2);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('dispatchHook advances pattern to threshold and rejects unsupported hook names', () => {
  const dir = freshDataDir();
  try {
    seedDemoSession(dir, false);
    const bad = dispatchHook({ sessionId: DEMO_SESSION_ID, hook: 'invalid-hook', cwd: dir });
    assert.equal(bad.status, 400);

    dispatchHook({
      sessionId: DEMO_SESSION_ID,
      hook: 'pre-tool',
      platform: 'claude',
      payload: { tool_name: 'Edit', tool_use_id: 'edit-3', tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' } },
      cwd: dir,
    });
    const res = dispatchHook({
      sessionId: DEMO_SESSION_ID,
      hook: 'post-tool',
      platform: 'claude',
      payload: {
        hook_event_name: 'PostToolUseFailure',
        tool_name: 'Edit',
        tool_use_id: 'edit-3',
        tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' },
        error: 'String to replace not found in file src/routes.ts',
      },
      cwd: dir,
    });
    assert.equal(res.status, 200);
    assert.match(res.body.output?.hookSpecificOutput?.additionalContext || '', /Repeated mistake: pattern p2/);
    assert.equal(res.body.snapshot.summary.mistakes, 6);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('handleValidate validates rules and returns triggers, handleCli adds rules', () => {
  const dir = freshDataDir();
  try {
    seedDemoSession(dir, false);
    const invalid = handleValidate({ text: 'When coding, always be careful because errors.', sessionId: DEMO_SESSION_ID, cwd: dir });
    assert.equal(invalid.body.ok, false);
    assert.ok(invalid.body.errors.length > 0);

    const validText = 'When editing TypeScript files in `src/api/`, always run `npm run check` before committing because syntax errors break CI.';
    const valid = handleValidate({ text: validText, sessionId: DEMO_SESSION_ID, cwd: dir });
    assert.equal(valid.body.ok, true);
    assert.ok(valid.body.triggers.extensions.includes('ts'));
    assert.ok(valid.body.triggers.paths.includes('src/api/'));

    const added = handleCli({ command: `add "${validText}"`, sessionId: DEMO_SESSION_ID, cwd: dir });
    assert.equal(added.body.code, 0);
    assert.equal(added.body.snapshot.summary.active_rules, 2);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('handleSelfTest executes claude hook suite and HTTP server serves UI and API', async () => {
  const dir = freshDataDir();
  const server = createAppServer({ cwd: dir });
  try {
    const st = handleSelfTest('claude');
    assert.equal(st.body.code, 0);
    assert.equal(st.body.passed, st.body.total);
    assert.ok(st.body.total >= 10);

    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    const { port } = server.address();
    const base = `http://127.0.0.1:${port}`;

    const htmlRes = await fetch(`${base}/`);
    assert.equal(htmlRes.status, 200);
    const html = await htmlRes.text();
    assert.match(html, /Reflector — Self-Reflecting Agent Workbench/);

    const stateRes = await fetch(`${base}/api/state`);
    assert.equal(stateRes.status, 200);
    const stateJson = await stateRes.json();
    assert.equal(stateJson.session_id, DEMO_SESSION_ID);
    assert.equal(stateJson.summary.active_rules, 1);

    const healthRes = await fetch(`${base}/api/health`);
    assert.equal(healthRes.status, 200);
    assert.deepEqual(await healthRes.json(), { ok: true });
  } finally {
    await new Promise((resolve) => server.close(resolve));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
