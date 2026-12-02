import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { EDIT_ERROR, EDIT_RULE, freshDataDir, session } from './helpers.mjs';
import { runCli } from '../scripts/lib/cli.mjs';
import { loadMemory, projectRoot } from '../scripts/lib/memory.mjs';
import { saveConfig } from '../scripts/lib/state.mjs';

let dataDir;
beforeEach(() => {
  dataDir = freshDataDir();
});

// A session where the Edit rule is learned and then proves itself (no recurrence, used afterwards).
function proveEditRule(s) {
  s.start();
  s.prompt('refactor');
  for (let i = 1; i <= 3; i++) s.failCall('Edit', { file_path: `/tmp/project/src/a${i}.ts`, old_string: 'x' }, EDIT_ERROR);
  s.stop(`Adding rule [p1]: "${EDIT_RULE}"`);
  s.prompt('continue');
  for (let i = 0; i < 5; i++) s.pre('Edit', { file_path: `/tmp/project/src/b${i}.ts` });
  return s.stop('All edits applied.');
}

test('memory is off by default: nothing is kept across sessions', () => {
  proveEditRule(session('a'));
  assert.equal(loadMemory('/tmp/project').rules.length, 0);
  assert.equal(session('b').startText(), '');
});

test('with memory on, a proven rule is kept and loaded into the next session of the same project', () => {
  assert.match(runCli(['memory', 'on']).out, /Project memory is on/);
  const stopped = proveEditRule(session('a'));
  assert.match(stopped.systemMessage, /remembered r1 for this project as k1/);
  const mem = loadMemory('/tmp/project');
  assert.equal(mem.rules.length, 1);
  assert.equal(mem.rules[0].text, EDIT_RULE);

  const b = session('b');
  const out = b.start();
  assert.match(out.systemMessage, /loaded 1 rule remembered for this project/);
  assert.match(out.hookSpecificOutput.additionalContext, /Rules remembered for this project from earlier sessions[\s\S]*r1\. When editing a file with the Edit tool/);
  assert.match(b.pre('Edit', { file_path: '/tmp/project/x.ts' }).text, /Rule r1 applies/);
  assert.equal(b.state().rules[0].source, 'memory');

  // Loading is idempotent across resume/compaction.
  b.start('compact');
  assert.equal(b.state().rules.length, 1);
  // Subagents of the new session get it too.
  assert.match(b.subStart(), /r1\. When editing a file with the Edit tool/);
});

test('rules from one project do not load in another', () => {
  saveConfig({ memory: 'project' });
  proveEditRule(session('a'));
  assert.equal(session('c', 'claude', '/tmp/other-project').startText(), '');
});

test('project root is the nearest directory containing .git', () => {
  const repo = path.join(dataDir, 'repo');
  fs.mkdirSync(path.join(repo, '.git'), { recursive: true });
  fs.mkdirSync(path.join(repo, 'packages', 'api'), { recursive: true });
  assert.equal(projectRoot(path.join(repo, 'packages', 'api')), repo);
});

test('unproven rules are not kept automatically; remember keeps one on request', () => {
  saveConfig({ memory: 'project' });
  const s = session('a');
  s.start();
  s.prompt('go');
  for (let i = 1; i <= 3; i++) s.failCall('Edit', { file_path: `/tmp/project/a${i}.ts` }, EDIT_ERROR);
  s.stop(`Adding rule [p1]: "${EDIT_RULE}"`);
  assert.equal(loadMemory('/tmp/project').rules.length, 0, 'not proven yet');
  assert.match(runCli(['remember', 'r1', '--session', 'a']).out, /Kept r1 for this project as k1/);
  assert.match(runCli(['remember', 'r1', '--session', 'a']).out, /already kept/);
  assert.equal(loadMemory('/tmp/project').rules.length, 1);
});

test('a remembered rule that keeps failing is struck and dropped after two sessions', () => {
  saveConfig({ memory: 'project' });
  proveEditRule(session('a'));
  for (const id of ['b', 'c']) {
    const s = session(id);
    s.start();
    s.prompt('go');
    s.failCall('Edit', { file_path: `/tmp/project/${id}1.ts` }, EDIT_ERROR);
    s.failCall('Edit', { file_path: `/tmp/project/${id}2.ts` }, EDIT_ERROR); // second recurrence: revision requested
    s.stop('Done.', true); // turn ends without a revision
    s.prompt('next');
    s.stop('Still no revision.', true);
  }
  assert.equal(loadMemory('/tmp/project').rules.length, 0);
  assert.equal(session('d').startText(), '');
});

test('revising a remembered rule updates the project copy and clears strikes', () => {
  saveConfig({ memory: 'project' });
  proveEditRule(session('a'));
  const s = session('b');
  s.start();
  s.prompt('go');
  s.failCall('Edit', { file_path: '/tmp/project/x1.ts' }, EDIT_ERROR);
  s.failCall('Edit', { file_path: '/tmp/project/x2.ts' }, EDIT_ERROR);
  const revised = 'When editing a file with the Edit tool, always Read the exact lines again right before each edit because earlier reads went stale after my own edits.';
  const out = s.stop(`Revising rule [r1]: "${revised}"`);
  assert.match(out.systemMessage, /r1 revised[\s\S]*updated remembered rule k1/);
  const k = loadMemory('/tmp/project').rules[0];
  assert.equal(k.text, revised);
  assert.equal(k.strikes, 0);
});

test('forget, memory listing, and session-only remove', () => {
  saveConfig({ memory: 'project' });
  proveEditRule(session('a'));
  assert.match(runCli(['memory', '--cwd', '/tmp/project']).out, /Project memory: on[\s\S]*k1  When editing a file/);
  const b = session('b');
  b.start();
  assert.match(runCli(['remove', 'r1', '--session', 'b']).out, /session only[\s\S]*forget k1/);
  assert.equal(loadMemory('/tmp/project').rules.length, 1);
  assert.match(runCli(['forget', 'k1', '--cwd', '/tmp/project']).out, /Forgot 1/);
  assert.equal(loadMemory('/tmp/project').rules.length, 0);
  assert.equal(runCli(['forget', 'k9', '--cwd', '/tmp/project']).code, 1);
});

test('remembered rules expire when unused and duplicates are not stored twice', () => {
  saveConfig({ memory: 'project', memory_ttl_days: 30 });
  proveEditRule(session('a'));
  proveEditRule(session('a2')); // same rule proven again
  assert.equal(loadMemory('/tmp/project').rules.length, 1);
  const file = fs.readdirSync(path.join(dataDir, 'projects')).map((f) => path.join(dataDir, 'projects', f))[0];
  const data = JSON.parse(fs.readFileSync(file, 'utf8'));
  data.rules[0].last_applied_at = new Date(Date.now() - 40 * 86400000).toISOString();
  fs.writeFileSync(file, JSON.stringify(data));
  assert.equal(session('z').startText(), '');
  assert.equal(loadMemory('/tmp/project').rules.length, 0);
});
