import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { freshDataDir, session } from './helpers.mjs';
import { saveConfig } from '../scripts/lib/state.mjs';
import { syncRulesToMarkdown } from '../scripts/lib/sync.mjs';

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
