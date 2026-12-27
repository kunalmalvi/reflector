import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { ENTRY, PYTEST_RULE, freshDataDir, recordedSession, session } from './helpers.mjs';
import { loadState, sessionsDir } from '../scripts/lib/state.mjs';
import { createAppServer } from '../server.mjs';

const RULE = 'When editing TypeScript files in `src/api/`, always run `npm run check` before committing because syntax errors break CI.';

function project() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'reflector-project-'));
  fs.mkdirSync(path.join(dir, '.git'));
  return dir;
}

// A console for one project with a fresh state directory.
async function withConsole(fn) {
  const data = freshDataDir();
  const repo = project();
  const server = createAppServer({ cwd: repo, token: 'secret' });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const base = `http://127.0.0.1:${server.address().port}`;
  const request = async (route, body, headers = {}) => {
    const res = await fetch(base + route, {
      method: body === undefined ? 'GET' : 'POST',
      headers: { Authorization: 'Bearer secret', 'Content-Type': 'application/json', ...headers },
      body: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body),
    });
    const type = res.headers.get('content-type') || '';
    return { status: res.status, headers: res.headers, body: type.includes('json') ? await res.json() : await res.text() };
  };
  try {
    await fn({ repo, request, port: server.address().port });
  } finally {
    await new Promise((resolve) => server.close(resolve));
    for (const d of [data, repo]) fs.rmSync(d, { recursive: true, force: true });
  }
}

test('the API rejects requests without the token and cross-origin simple requests', () =>
  withConsole(async ({ repo, request }) => {
    recordedSession(repo);
    const add = { command: `add "${RULE.replace(/`/g, '')}"`, sessionId: 'recorded' };
    for (const auth of ['', 'Bearer wrong']) {
      assert.equal((await request('/api/cli', add, { Authorization: auth })).status, 401);
      assert.equal((await request('/api/state', undefined, { Authorization: auth })).status, 401);
    }
    assert.equal((await request('/api/cli', add, { 'Content-Type': 'text/plain' })).status, 415);
    assert.equal((await request('/api/cli', 'not json')).status, 400);
    assert.equal((await request('/api/cli', 'null', {})).status, 400);
    assert.equal(loadState('recorded').rules.length, 1);
    assert.equal((await request('/api/cli', add)).status, 200);
    assert.equal(loadState('recorded').rules.length, 2);
  }));

test('a console without agent sessions stays empty and creates nothing', () =>
  withConsole(async ({ request }) => {
    const snap = await request('/api/state');
    assert.equal(snap.status, 200);
    assert.equal(snap.body.session_id, null);
    assert.deepEqual(snap.body.sessions, []);
    assert.equal(snap.body.summary.mistakes, 0);
    for (const command of ['status', 'add "x"', 'clear']) assert.equal((await request('/api/cli', { command })).status, 409);
    assert.equal((await request('/api/cli', { command: 'config' })).status, 200);
    assert.deepEqual(fs.readdirSync(sessionsDir()), []);
    for (const route of ['/api/demo/reset', '/api/playbook', '/api/hook', '/api/sessions']) {
      assert.equal((await request(route, {})).status, 404, route);
    }
  }));

test('the console only sees and changes sessions of its own project', () =>
  withConsole(async ({ repo, request }) => {
    const other = project();
    recordedSession(repo, 'mine');
    recordedSession(other, 'theirs');
    const snap = (await request('/api/state?session=theirs')).body;
    assert.equal(snap.session_id, 'mine');
    assert.deepEqual(snap.sessions.map((s) => s.session_id), ['mine']);
    assert.equal(snap.analytics.totals.sessions, 1);
    assert.equal((await request('/api/sessions/delete', { sessionId: 'theirs' })).status, 404);
    await request('/api/cli', { command: 'clear', sessionId: 'theirs' });
    for (const command of ['clear --session theirs', 'clear -s theirs', 'clear --session=theirs']) {
      assert.equal((await request('/api/cli', { command })).status, 400, command);
    }
    assert.equal(loadState('theirs').rules.length, 1);
    fs.rmSync(other, { recursive: true, force: true });
  }));

test('activity lists what the hooks really told the agent', () =>
  withConsole(async ({ repo, request }) => {
    const s = session('live', 'claude', repo);
    s.prompt('Run the tests.');
    assert.deepEqual(loadState('live').activity, []);
    for (let i = 0; i < 3; i++) s.failCall('Bash', { command: 'pytest -q' }, "ModuleNotFoundError: No module named 'app'");
    s.stop(`Adding rule [p1]: "${PYTEST_RULE}"`);
    const { activity } = (await request('/api/state')).body;
    assert.ok(activity.some((a) => a.hook === 'post-tool' && /Repeated mistake: pattern p1/.test(a.text)));
    assert.ok(activity.some((a) => a.hook === 'stop' && /r1 active/.test(a.text)));
    const cleared = await request('/api/activity/clear', { sessionId: 'live' });
    assert.deepEqual(cleared.body.snapshot.activity, []);
  }));

test('config, validation, inspection and self-test routes', () =>
  withConsole(async ({ repo, request }) => {
    recordedSession(repo);
    const cfg = await request('/api/config', { patch: { threshold: 4, preflight: 'block', thresholds: { recall: 2 } } });
    assert.equal(cfg.body.config.threshold, 4);
    assert.equal(cfg.body.config.thresholds.recall, 2);
    for (const patch of [{ threshold: 1 }, { threshold: '4abc' }, { mode: 'yolo' }]) {
      assert.equal((await request('/api/config', { patch })).status, 400);
    }
    const valid = await request('/api/validate', { text: RULE });
    assert.equal(valid.body.ok, true);
    const before = loadState('recorded').mistakes.length;
    const inspect = await request('/api/inspect', { kind: 'tool', toolName: 'Bash', toolInput: { command: 'pytest -q tests' } });
    assert.equal(inspect.body.matched_rules[0].id, 'r1');
    assert.equal((await request('/api/inspect', { kind: 'reply', reply: "You're right." })).status, 400);
    assert.equal(loadState('recorded').mistakes.length, before);
    const st = await request('/api/selftest', { platform: 'claude' });
    assert.equal(st.body.passed, st.body.total);
    assert.equal((await request('/api/cli', { command: 'audit --cwd /etc' })).status, 400);
  }));

test('static files carry security headers and cannot be traversed', () =>
  withConsole(async ({ request, port }) => {
    const html = await request('/', undefined, { Authorization: '' });
    assert.equal(html.status, 200);
    assert.match(html.headers.get('content-security-policy'), /default-src 'self'/);
    assert.equal(html.headers.get('x-frame-options'), 'DENY');
    assert.doesNotMatch(html.body, /https:\/\/fonts\./);
    const status = await new Promise((resolve, reject) => {
      http.get({ host: '127.0.0.1', port, path: '/assets/..%2fpackage.json' }, (res) => resolve(res.resume().statusCode)).on('error', reject);
    });
    assert.equal(status, 403);
  }));

test('"reflector console" serves the current project on loopback and prints a token URL', async () => {
  const data = freshDataDir();
  const repo = project();
  const env = { ...process.env, REFLECTOR_DATA_DIR: data, REFLECTOR_CONSOLE_HOST: '', REFLECTOR_CONSOLE_TOKEN: '' };
  const child = spawn(process.execPath, [ENTRY, 'console', '--port', '0'], { cwd: repo, env });
  try {
    const url = await new Promise((resolve, reject) => {
      let out = '';
      const timer = setTimeout(() => reject(new Error(`no URL printed: ${out}`)), 10000);
      child.stdout.on('data', (chunk) => {
        out += chunk;
        const m = out.match(/Open: (http:\/\/127\.0\.0\.1:\d+)\/#token=([\w-]{32})/);
        if (m) {
          clearTimeout(timer);
          resolve({ base: m[1], token: m[2] });
        }
      });
    });
    const res = await fetch(`${url.base}/api/state`, { headers: { Authorization: `Bearer ${url.token}` } });
    assert.equal((await res.json()).project_root, fs.realpathSync(repo));
  } finally {
    // Windows cannot remove a directory that is still a process's working directory.
    const exited = child.exitCode === null ? new Promise((resolve) => child.once('exit', resolve)) : null;
    child.kill('SIGKILL');
    await exited;
    for (const d of [data, repo]) fs.rmSync(d, { recursive: true, force: true });
  }
});
