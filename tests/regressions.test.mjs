import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { ENTRY, freshDataDir, session } from './helpers.mjs';
import { configPath, dataDir, loadConfig, loadState, saveConfig } from '../scripts/lib/state.mjs';
import { MARKER_END, MARKER_START, syncRulesToMarkdown } from '../scripts/lib/sync.mjs';
import { loadMemory, rememberRule } from '../scripts/lib/memory.mjs';
import { RULE_PACKS } from '../scripts/lib/packs.mjs';
import { detectCorrection, detectToolFailure } from '../scripts/lib/detect.mjs';
import { redact } from '../scripts/lib/util.mjs';
import { runCli } from '../scripts/lib/cli.mjs';

const PYTEST = 'When running `pytest`, always run it from backend because imports fail at the root.';
const PUSH = 'When pushing with `git push`, always pull with rebase first because stale pushes are rejected.';
const PATCH = '*** Begin Patch\n*** Update File: src/app.ts\n@@\n-a\n+b\n*** End Patch';

function withProject(fn) {
  const data = freshDataDir();
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'reflector-project-'));
  fs.mkdirSync(path.join(repo, '.git'));
  try {
    fn(repo);
  } finally {
    for (const d of [data, repo]) fs.rmSync(d, { recursive: true, force: true });
  }
}

const claudeMd = (repo) => fs.readFileSync(path.join(repo, 'CLAUDE.md'), 'utf8');

test('syncing keeps rules already in the managed block and replaces revised wording', () =>
  withProject((repo) => {
    syncRulesToMarkdown({ cwd: repo, rules: [PYTEST] });
    syncRulesToMarkdown({ cwd: repo, rules: [PUSH] });
    syncRulesToMarkdown({ cwd: repo, rules: [] });
    assert.match(claudeMd(repo), /pytest[\s\S]*git push/);
    const revised = PYTEST.replace('from backend', 'from the backend directory');
    syncRulesToMarkdown({ cwd: repo, rules: [revised], superseded: [PYTEST] });
    assert.ok(claudeMd(repo).includes(revised));
    assert.ok(!claudeMd(repo).includes(PYTEST));
    assert.ok(claudeMd(repo).includes(PUSH));
  }));

test('syncing only writes Markdown files that live inside the project', () =>
  withProject((repo) => {
    const hook = path.join(repo, 'pre-commit');
    fs.writeFileSync(hook, '#!/bin/sh\n');
    assert.throws(() => syncRulesToMarkdown({ cwd: repo, file: 'pre-commit', rules: [PUSH] }), /Markdown/);
    assert.equal(fs.readFileSync(hook, 'utf8'), '#!/bin/sh\n');
    const outside = path.join(os.tmpdir(), `reflector-outside-${process.pid}.md`);
    fs.writeFileSync(outside, 'keep');
    try {
      fs.symlinkSync(outside, path.join(repo, 'link.md'));
    } catch {
      return; // symlinks need extra rights on Windows
    }
    try {
      assert.throws(() => syncRulesToMarkdown({ cwd: repo, file: 'link.md', rules: [PUSH] }), /leaves the project/);
      assert.equal(fs.readFileSync(outside, 'utf8'), 'keep');
    } finally {
      fs.rmSync(outside, { force: true });
    }
  }));

function failedPatch(repo) {
  const s = session('guard', 'codex', repo);
  s.prompt('patch it');
  s.failCall('apply_patch', { command: PATCH }, 'apply_patch verification failed: failed to find expected lines');
  return s;
}

const corrected = { command: PATCH.replace('-a', '-a2') };

test('reading a file through the shell satisfies the stale-edit guard', () =>
  withProject((repo) => {
    saveConfig({ preflight: 'block' });
    const s = failedPatch(repo);
    s.pre('Bash', { command: "sed -n '1,80p' src/app.ts 2>/dev/null" });
    assert.doesNotMatch(s.pre('apply_patch', corrected).text, /Stale-edit guard/);
  }));

test('writing to a file or reading another one does not satisfy the guard', () =>
  withProject((repo) => {
    const s = failedPatch(repo);
    for (const command of ['echo x > src/app.ts', "sed -i 's/a/b/' src/app.ts", 'cat src/other.ts']) s.pre('Bash', { command });
    assert.match(s.pre('apply_patch', corrected).text, /Stale-edit guard/);
  }));

test('the stale-edit guard denies once, so a file can never be locked for the session', () =>
  withProject((repo) => {
    saveConfig({ preflight: 'block' });
    const s = failedPatch(repo);
    const calls = s.state().clock.tool_calls;
    assert.equal(s.pre('apply_patch', corrected).text, ''); // denied: the reason is not additionalContext
    assert.equal(s.state().recent_calls.length, calls); // a denied call never ran
    assert.match(s.pre('apply_patch', corrected).text, /Stale-edit guard/); // warned, allowed
  }));

test('syncing keeps Windows line endings and hand-written lines inside the block', () =>
  withProject((repo) => {
    const file = path.join(repo, 'CLAUDE.md');
    fs.writeFileSync(file, `# Notes\r\n\r\n${MARKER_START}\r\n- ${PYTEST}\r\n- Ask before touching billing.\r\n${MARKER_END}\r\n`);
    syncRulesToMarkdown({ cwd: repo, rules: [PUSH] });
    assert.equal(claudeMd(repo), `# Notes\r\n\r\n${MARKER_START}\r\n- ${PYTEST}\r\n- ${PUSH}\r\n- Ask before touching billing.\r\n${MARKER_END}\r\n`);
  }));

test('markers quoted in prose or code fences are not treated as the managed block', () =>
  withProject((repo) => {
    const doc = `# Doc\n\nThe block runs from \`${MARKER_START}\` to \`${MARKER_END}\`.\n\n\`\`\`\n${MARKER_START}\nexample\n${MARKER_END}\n\`\`\`\n`;
    fs.writeFileSync(path.join(repo, 'CLAUDE.md'), doc);
    syncRulesToMarkdown({ cwd: repo, rules: [PUSH] });
    assert.ok(claudeMd(repo).startsWith(doc.trimEnd()));
    assert.ok(claudeMd(repo).trimEnd().endsWith(MARKER_END));
  }));

test('unbalanced or repeated markers stop the sync instead of losing text', () =>
  withProject((repo) => {
    for (const doc of [`${MARKER_START}\n\nMy notes.\n`, `${MARKER_END}\nMy notes.\n${MARKER_START}\n`, `${MARKER_START}\n${MARKER_END}\n${MARKER_START}\n${MARKER_END}\n`]) {
      fs.writeFileSync(path.join(repo, 'CLAUDE.md'), doc);
      assert.throws(() => syncRulesToMarkdown({ cwd: repo, rules: [PUSH] }), /unbalanced or repeated/);
      assert.equal(claudeMd(repo), doc);
    }
  }));

test('a corrupt config or project memory file is set aside, never silently overwritten', () =>
  withProject((repo) => {
    saveConfig({ threshold: 5 });
    fs.writeFileSync(configPath(), '{"threshold": 5,');
    assert.equal(runCli(['doctor']).code, 1);
    saveConfig({ preflight: 'block' });
    assert.ok(fs.readdirSync(dataDir()).some((f) => f.startsWith('config.json.corrupt-')));

    rememberRule(repo, { text: PYTEST }, loadConfig());
    const projects = path.join(dataDir(), 'projects');
    const [file] = fs.readdirSync(projects);
    fs.writeFileSync(path.join(projects, file), '{"rules": [');
    rememberRule(repo, { text: PUSH }, loadConfig());
    assert.ok(fs.readdirSync(projects).some((f) => f.startsWith(`${file}.corrupt-`)));
    assert.equal(loadMemory(repo).rules.length, 1);
  }));

test('common credential formats are redacted', () => {
  // Assembled at runtime so secret scanners do not flag this file.
  const key = ['a1B2c3D4', 'e5F6g7H8', 'i9J0k1L2'].join('');
  const samples = [
    `${'sk'}_live_${key}`,
    `${'glpat'}-${key}`,
    `${'hf'}_${key}${key}`,
    `${'SG'}.${key}.${key}`,
    `https://hooks.slack.com/services/T000/B000/${key}`,
    `{"password": "${key}"}`,
    `mysql --password ${key}`,
    `cli --token ${key}`,
    `Authorization: token ${key}`,
    `Authorization: Bearer ${key}`,
    `Set-Cookie: session=${key}; Path=/`,
    `export API_KEY=${key}`,
    `postgres://u:${key}@host/db`,
  ];
  for (const sample of samples) assert.ok(!redact(sample).includes(key), `${sample} -> ${redact(sample)}`);
});

test('redaction leaves ordinary text and every starter rule unchanged', () => {
  const prose = [
    'When calling the CLI, always pass --token explicitly because implicit login fails.',
    'When an endpoint needs Authorization: required, always check the middleware.',
    'When setting the Set-Cookie: header, always add HttpOnly because scripts can read it.',
    'author: Kunal Malvi',
    'Run with --password $DB_PASSWORD',
  ];
  for (const text of [...prose, ...RULE_PACKS.flatMap((p) => p.rules)]) assert.equal(redact(text), text);
});

test('very large or hostile tool output cannot stall a hook', () => {
  for (const chunk of ['a.', 'password', '/a', 'a://b:', 'a ', '-----BEGIN ']) {
    const text = chunk.repeat(200000);
    const started = Date.now();
    redact(chunk.repeat(5000));
    detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'x' }, error: text });
    detectCorrection(text.slice(0, 20000));
    assert.ok(Date.now() - started < 2000, `${JSON.stringify(chunk)} took ${Date.now() - started} ms`);
  }
});

test('numeric settings reject trailing garbage', () =>
  withProject(() => {
    for (const argv of [['threshold', '3abc'], ['type-threshold', 'recall', '2x'], ['thrash', '5z']]) {
      assert.equal(runCli([...argv, '--session', 's']).code, 2, argv.join(' '));
    }
  }));

test('no mistake is lost when many hooks run at once', async () => {
  const data = freshDataDir();
  const count = 60;
  const run = (i) =>
    new Promise((resolve) => {
      const child = spawn(process.execPath, [ENTRY, 'hook', 'post-tool', '--platform', 'claude'], { env: { ...process.env, REFLECTOR_DATA_DIR: data } });
      child.on('close', resolve);
      child.stdin.end(JSON.stringify({ session_id: 'busy', cwd: data, hook_event_name: 'PostToolUseFailure', tool_name: 'Bash', tool_use_id: `t${i}`, tool_input: { command: `cmd${i}` }, error: `cmd${i}: command not found` }));
    });
  try {
    await Promise.all(Array.from({ length: count }, (_, i) => run(i)));
    assert.equal(loadState('busy').mistakes.length, count);
  } finally {
    fs.rmSync(data, { recursive: true, force: true });
  }
});
