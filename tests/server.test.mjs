import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { freshDataDir } from './helpers.mjs';
import {
  DEMO_SESSION_ID,
  buildSnapshot,
  createNewSession,
  deleteSessionById,
  dispatchHook,
  handleCli,
  handleInspect,
  handleSelfTest,
  handleUpdateConfig,
  handleValidate,
  runPlaybook,
  seedDemoSession,
} from '../web/lib/api-handlers.mjs';
import { createAppServer } from '../server.mjs';

test('demo session seeds active rule r1, learned fixes, and evidence-backed draft rule for p2', () => {
  const dir = freshDataDir();
  try {
    const id = seedDemoSession(dir, true);
    assert.equal(id, DEMO_SESSION_ID);
    const snap = buildSnapshot(id, dir);
    assert.equal(snap.summary.active_rules, 1);
    assert.equal(snap.state.rules[0].id, 'r1');
    assert.equal(snap.state.rules[0].verdict, 'worked');
    assert.ok(snap.learned_fixes.length >= 2);
    const p2 = snap.state.patterns.find((p) => p.id === 'p2');
    assert.ok(p2);
    assert.equal(p2.count, 2);
    assert.match(p2.draft_rule || '', /When changing a file with the Edit tool/);
    assert.ok(snap.trace.length > 5);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('playbooks execute multi-step hook flows and populate event trace', () => {
  const dir = freshDataDir();
  try {
    seedDemoSession(dir, true);
    const res = runPlaybook({
      playbook: 'edit-threshold-and-save',
      sessionId: DEMO_SESSION_ID,
      platform: 'claude',
      cwd: dir,
    });
    assert.equal(res.status, 200);
    assert.equal(res.body.steps.length, 4);
    assert.equal(res.body.snapshot.summary.active_rules, 2);

    const ack = runPlaybook({
      playbook: 'correction-and-ack',
      sessionId: DEMO_SESSION_ID,
      platform: 'claude',
      cwd: dir,
    });
    assert.equal(ack.status, 200);
    assert.match(ack.body.steps[2].output?.hookSpecificOutput?.additionalContext || '', /Repeated mistake/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('dry-run inspection lab evaluates prompts, tool calls, and agent acknowledgements without mutating state', () => {
  const dir = freshDataDir();
  try {
    seedDemoSession(dir, true);
    const before = buildSnapshot(DEMO_SESSION_ID, dir).summary.mistakes;

    const promptRes = handleInspect({
      kind: 'prompt',
      sessionId: DEMO_SESSION_ID,
      prompt: 'No, I already told you for the third time to run pytest from backend!',
      cwd: dir,
    });
    assert.equal(promptRes.status, 200);
    assert.equal(promptRes.body.correction.type, 'recall');
    assert.equal(promptRes.body.correction.ordinal, 3);

    const toolRes = handleInspect({
      kind: 'tool',
      sessionId: DEMO_SESSION_ID,
      toolName: 'Bash',
      toolInput: { command: 'pytest -q tests' },
      errorText: "ModuleNotFoundError: No module named 'app'",
      cwd: dir,
    });
    assert.equal(toolRes.status, 200);
    assert.equal(toolRes.body.matched_rule?.id, 'r1');
    assert.equal(toolRes.body.failure_detection?.subtype, 'import_error');

    const replyRes = handleInspect({
      kind: 'reply',
      sessionId: DEMO_SESSION_ID,
      prompt: 'Use tabs instead of spaces.',
      reply: "You're right, my mistake — switching to tabs.",
      cwd: dir,
    });
    assert.equal(replyRes.status, 200);
    assert.ok(replyRes.body.acknowledgement);

    const after = buildSnapshot(DEMO_SESSION_ID, dir).summary.mistakes;
    assert.equal(after, before);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('global config policy update, rule validation, CLI commands, and session lifecycle work cleanly', () => {
  const dir = freshDataDir();
  try {
    seedDemoSession(dir, true);
    const cfgRes = handleUpdateConfig({
      patch: {
        threshold: 4,
        preflight: 'block',
        track: { recall: true, reasoning: false },
        thresholds: { recall: 2 },
      },
      sessionId: DEMO_SESSION_ID,
      cwd: dir,
    });
    assert.equal(cfgRes.status, 200);
    assert.equal(cfgRes.body.config.threshold, 4);
    assert.equal(cfgRes.body.config.preflight, 'block');
    assert.equal(cfgRes.body.config.track.reasoning, false);
    assert.equal(cfgRes.body.config.thresholds.recall, 2);

    const badHook = dispatchHook({ sessionId: DEMO_SESSION_ID, hook: 'not-a-hook', cwd: dir });
    assert.equal(badHook.status, 400);

    const validText = 'When editing TypeScript files in `src/api/`, always run `npm run check` before committing because syntax errors break CI.';
    const valid = handleValidate({ text: validText, sessionId: DEMO_SESSION_ID, cwd: dir });
    assert.equal(valid.body.ok, true);
    assert.ok(valid.body.triggers.extensions.includes('ts'));

    const added = handleCli({ command: `add "${validText}"`, sessionId: DEMO_SESSION_ID, cwd: dir });
    assert.equal(added.body.code, 0);
    assert.equal(added.body.snapshot.summary.active_rules, 2);

    const created = createNewSession({ sessionId: 'sprint-42', platform: 'codex', cwd: dir });
    assert.equal(created.session_id, 'sprint-42');
    assert.equal(created.state.platform, 'codex');

    const del = deleteSessionById('sprint-42', dir);
    assert.equal(del.status, 200);
    assert.equal(del.body.deleted, 'sprint-42');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('handleSelfTest executes claude hook suite and HTTP server serves upgraded UI and API routes', async () => {
  const dir = freshDataDir();
  const server = createAppServer({ cwd: dir });
  try {
    const st = handleSelfTest('claude');
    assert.equal(st.body.code, 0);
    assert.equal(st.body.passed, st.body.total);

    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    const { port } = server.address();
    const base = `http://127.0.0.1:${port}`;

    const htmlRes = await fetch(`${base}/`);
    assert.equal(htmlRes.status, 200);
    assert.match(await htmlRes.text(), /Detection &amp; Rule Lab/);

    const inspectRes = await fetch(`${base}/api/inspect`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ kind: 'prompt', prompt: 'No, that is wrong.' }),
    });
    assert.equal(inspectRes.status, 200);
    const inspectJson = await inspectRes.json();
    assert.equal(inspectJson.correction.type, 'reasoning');

    const blockedCwd = handleCli({ command: 'audit --cwd /etc', sessionId: DEMO_SESSION_ID, cwd: dir });
    assert.equal(blockedCwd.status, 400);
    assert.match(blockedCwd.body.error, /--cwd/);

    const { default: http } = await import('node:http');
    const traversalStatus = await new Promise((resolve, reject) => {
      const req = http.request({ host: '127.0.0.1', port, path: '/assets/..%2fpackage.json', method: 'GET' }, (res) => {
        res.resume();
        resolve(res.statusCode);
      });
      req.on('error', reject);
      req.end();
    });
    assert.equal(traversalStatus, 403);
  } finally {
    await new Promise((resolve) => server.close(resolve));
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
