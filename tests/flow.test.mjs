import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { EDIT_ERROR, EDIT_RULE, ENTRY, freshDataDir, session } from './helpers.mjs';
import { runCli } from '../scripts/lib/cli.mjs';
import { sessionPath } from '../scripts/lib/state.mjs';

const run = promisify(execFile);
let dataDir;
beforeEach(() => {
  dataDir = freshDataDir();
});

function threeEditFailures(s) {
  const out = [];
  for (let i = 1; i <= 3; i++) out.push(s.failCall('Edit', { file_path: `/tmp/project/src/a${i}.ts`, old_string: 'x' }, EDIT_ERROR));
  return out;
}

test('repeated tool failure: warn at 2, request at 3, save from reply, inject, remind', () => {
  const s = session();
  s.start();
  s.prompt('refactor the module');
  const [first, second, third] = threeEditFailures(s);
  assert.equal(first, '');
  assert.match(second, /Same mistake 2 times/);
  assert.match(third, /Repeated mistake: pattern p1 \(tool_usage\/edit_mismatch\) happened 3 times/);
  assert.match(third, /Adding rule \[p1\]/);

  const saved = s.stop(`Done.\n\n**I noticed I made this mistake 3 times. Adding rule [p1]:** "${EDIT_RULE}"`);
  assert.match(saved.systemMessage, /r1 active/);
  assert.equal(saved.decision, undefined);

  assert.match(s.prompt('next task'), /Rules updated[\s\S]*r1\. When editing a file with the Edit tool/);
  assert.match(s.pre('Edit', { file_path: '/tmp/project/README.md' }).text, /Rule r1 applies to this Edit call/);
  assert.equal(s.pre('Edit', { file_path: '/tmp/project/README.md' }).text, '', 'reminder has a per-turn cooldown');
});

test('rule stays quiet when unrelated and survives compaction', () => {
  const s = session();
  s.prompt('go');
  threeEditFailures(s);
  s.stop(`Adding rule [p1]: "${EDIT_RULE}"`);
  s.prompt('next');
  assert.equal(s.pre('Bash', { command: 'ls' }).text, '');
  assert.match(s.start('compact')?.hookSpecificOutput?.additionalContext, /restored after compaction[\s\S]*r1\./);
});

test('stop hook nudges once when the request is ignored, never when stop_hook_active', () => {
  const s = session();
  s.prompt('go');
  threeEditFailures(s);
  const nudge = s.stop('Fixed the edits.');
  assert.equal(nudge.decision, 'block');
  assert.match(nudge.reason, /pattern p1/);
  assert.equal(s.stop('Still no rule.', true), null);
});

test('invalid rule is rejected with reasons and the turn continues once', () => {
  const s = session();
  s.prompt('go');
  threeEditFailures(s);
  const res = s.stop('Adding rule [p1]: "When coding, always be careful because mistakes."');
  assert.equal(res.decision, 'block');
  assert.match(res.reason, /could not save[\s\S]*not actionable/);
  assert.equal(s.state().rules.length, 0);
});

test('corrections group across reasoning and recall and count "for the third time"', () => {
  const s = session();
  s.prompt('write the config parser');
  s.stop('Here is a Python version of the config parser.');
  assert.equal(s.prompt("No, it's Ruby, not Python."), '');
  const third = s.prompt('For the third time: the config parser is Ruby!');
  assert.match(third, /Repeated mistake: pattern p1 \(recall\//);
  assert.match(third, /after your reply: "Here is a Python version/);
  const st = s.state();
  assert.equal(st.patterns.length, 1);
  assert.equal(st.patterns[0].count, 3);
});

test('unrelated corrections stay in separate patterns', () => {
  const s = session();
  s.prompt('start');
  s.prompt('No, wrong branch, use develop');
  s.prompt('That is wrong, the date format must be ISO 8601');
  assert.equal(s.state().patterns.length, 2);
});

test('dismissed patterns stay silent', () => {
  const s = session();
  s.prompt('start');
  s.prompt('no, wrong file, use main.go');
  s.prompt('no, wrong file, main.go please');
  assert.equal(runCli(['dismiss', 'p1', '--session', s.id]).code, 0);
  assert.equal(s.prompt('no, wrong file again, main.go'), '');
  assert.equal(s.state().patterns[0].status, 'dismissed');
});

test('rule that keeps failing is flagged for revision, and revision resets the count', () => {
  const s = session();
  s.prompt('go');
  threeEditFailures(s);
  s.stop(`Adding rule [p1]: "${EDIT_RULE}"`);
  s.prompt('continue');
  assert.match(s.failCall('Edit', { file_path: 'b.ts' }, EDIT_ERROR), /repeats pattern p1, which rule r1/);
  assert.match(s.failCall('Edit', { file_path: 'c.ts' }, EDIT_ERROR), /Rule r1 did not prevent the mistake/);
  const revised = s.stop('Revising rule [r1]: "When editing any file with the Edit tool, always Read the exact lines again immediately before each edit because earlier reads went stale after my own edits."');
  assert.match(revised.systemMessage, /r1 revised/);
  const rule = s.state().rules[0];
  assert.equal(rule.recurrences, 0);
  assert.equal(rule.history.length, 1);
});

test('learns what fixed a failure and drafts a rule from it', () => {
  const s = session();
  s.prompt('run tests');
  const err = "Exit code 2\nModuleNotFoundError: No module named 'app'";
  s.failCall('Bash', { command: 'pytest -q' }, err);
  s.pre('Read', { file_path: '/tmp/project/backend/conftest.py' });
  s.pre('Bash', { command: 'cd backend && pytest -q' });
  s.stop('Tests pass.');
  s.prompt('add a test');
  const warn = s.failCall('Bash', { command: 'pytest -q tests/test_new.py' }, err);
  assert.match(warn, /Last time this worked: Bash: cd backend && pytest -q/);
  const retry = s.pre('Bash', { command: 'pytest -q tests/test_new.py' });
  assert.match(retry.text, /This exact call already failed once[\s\S]*What worked before: Bash: cd backend && pytest -q/);
  const req = s.fail('Bash', { command: 'pytest -q tests/test_new.py' }, err, retry.id);
  assert.doesNotMatch(req, /exact call that just failed/, 'preflight already warned');
  assert.match(req, /What worked after an earlier failure: Bash: cd backend && pytest -q/);
  assert.match(req, /A draft from the evidence[^\n]*When running `pytest`, always use `cd backend && pytest -q` instead of `pytest -q`/);
});

test('confirm mode proposes, approve activates', () => {
  const s = session();
  s.prompt('go');
  runCli(['mode', 'confirm', '--session', s.id]);
  const [, , req] = threeEditFailures(s);
  assert.match(req, /Proposing rule \[p1\]/);
  assert.match(s.stop(`Proposing rule [p1]: "${EDIT_RULE}"`).systemMessage, /proposed/);
  assert.equal(s.state().rules[0].status, 'proposed');
  assert.match(runCli(['approve', 'r1', '--session', s.id]).out, /Activated r1/);
  assert.equal(s.state().rules[0].status, 'active');
});

test('mode off tracks without requesting rules', () => {
  const s = session();
  s.prompt('go');
  runCli(['disable', '--session', s.id]);
  const out = threeEditFailures(s);
  assert.ok(out.every((t) => !/Repeated mistake/.test(t)));
  assert.equal(s.state().mistakes.length, 3);
});

test('duplicate tool_use_id is counted once', () => {
  const s = session();
  s.prompt('go');
  s.fail('Edit', { file_path: 'a.ts' }, EDIT_ERROR, 'same');
  s.fail('Edit', { file_path: 'a.ts' }, EDIT_ERROR, 'same');
  assert.equal(s.state().mistakes.length, 1);
});

test('/clear deletes the session; other exits keep it for resume', () => {
  const s = session();
  s.prompt('go');
  s.end('prompt_input_exit');
  assert.ok(fs.existsSync(sessionPath(s.id)));
  s.end('clear');
  assert.ok(!fs.existsSync(sessionPath(s.id)));
});

test('Codex: failures from output text, /reflector handled in the prompt hook, success confirms a fix', () => {
  const s = session('codex-1', 'codex');
  s.prompt('go');
  const patch = '*** Begin Patch\n*** Update File: src/a.ts\n@@\n-old\n+new\n*** End Patch';
  const fixed = '*** Begin Patch\n*** Update File: src/a.ts\n@@\n-const a = 1\n+const a = 2\n*** End Patch';
  s.failCall('apply_patch', { command: patch }, 'apply_patch verification failed: Failed to find expected lines in src/a.ts');
  s.pre('Bash', { command: 'sed -n 1,80p src/a.ts' });
  const { id } = s.pre('apply_patch', { command: fixed });
  s.ok('apply_patch', { command: fixed }, 'Success. Updated the following files:\nM src/a.ts', id);
  assert.equal(s.state().patterns[0].fixes.length, 1);
  const out = s.prompt('/reflector stats');
  assert.match(out, /already been executed[\s\S]*tool_usage\s+1/);
});

test('corrupt session file is moved aside, not overwritten', () => {
  const s = session('broken');
  fs.mkdirSync(path.join(dataDir, 'sessions'), { recursive: true });
  fs.writeFileSync(sessionPath('broken'), '{not json');
  s.prompt('hello');
  const files = fs.readdirSync(path.join(dataDir, 'sessions'));
  assert.ok(files.some((f) => f.startsWith('broken.json.corrupt-')));
  assert.equal(s.state().clock.turn, 1);
});

test('older session files are migrated', () => {
  fs.mkdirSync(path.join(dataDir, 'sessions'), { recursive: true });
  const old = { version: 1, session_id: 'old', clock: { turn: 2, tool_calls: 0 }, settings: {}, seen_tool_use_ids: [], mistakes: [], patterns: [], injected: { rules_hash: '', turn: -1 }, next_id: { m: 1, p: 1, r: 2 }, rules: [{ id: 'r1', status: 'active', source: 'user', text: 'When running `pytest`, always run it from backend/ because imports fail at the root.', triggers: { keywords: ['pytest'], command_heads: ['pytest'], tools: [] } }] };
  fs.writeFileSync(sessionPath('old'), JSON.stringify(old));
  const s = session('old');
  assert.match(s.prompt('run tests'), /r1\. When running `pytest`/);
  assert.equal(s.state().version, 3);
});

test('parallel hook processes do not lose updates', async () => {
  const s = session('par');
  s.prompt('go');
  const payload = (i) => JSON.stringify({ session_id: 'par', cwd: '/tmp/project', hook_event_name: 'PostToolUseFailure', tool_name: 'Bash', tool_use_id: `p${i}`, tool_input: { command: 'rg --foo x' }, error: 'rg: unrecognized flag --foo' });
  await Promise.all(
    Array.from({ length: 6 }, (_, i) => {
      const child = execFile(process.execPath, [ENTRY, 'hook', 'post-tool', '--platform', 'claude'], { env: { ...process.env } });
      child.stdin.end(payload(i));
      return new Promise((resolve) => child.on('exit', resolve));
    }),
  );
  assert.equal(s.state().mistakes.length, 6);
});

test('hook entry point exits 0 and prints nothing on bad input', async () => {
  for (const input of ['not json', '', '{}']) {
    const child = execFile(process.execPath, [ENTRY, 'hook', 'user-prompt'], { env: { ...process.env } });
    let out = '';
    child.stdout.on('data', (d) => (out += d));
    child.stdin.end(input);
    const code = await new Promise((resolve) => child.on('exit', resolve));
    assert.equal(code, 0);
    assert.equal(out, '');
  }
});

test('CLI commands and selftest', async () => {
  const s = session('cli');
  s.prompt('go');
  const c = (...a) => runCli([...a, '--session', 'cli']);
  assert.match(c('add', 'When the language is not specified, always ask the user because assuming caused rework.').out, /Added r1/);
  assert.equal(c('add', 'When the language is not specified, always assume Python because it is common.').code, 1);
  assert.match(c('list').out, /r1/);
  assert.match(c('export').out, /^## Rules learned by Reflector/);
  assert.match(c('threshold', '2').out, /Threshold for this session: 2/);
  assert.equal(c('threshold', '1').code, 2);
  assert.match(c('remove', 'r1').out, /Removed r1/);
  assert.match(c('bogus').out, /Unknown command/);
  const { stdout } = await run(process.execPath, [ENTRY, 'selftest'], { env: { ...process.env } });
  assert.match(stdout, /All checks passed/);
  const codex = await run(process.execPath, [ENTRY, 'selftest', 'codex'], { env: { ...process.env } });
  assert.match(codex.stdout, /All checks passed/);
});

test('data from the old reflector-ai-agent directory moves to the new name', async () => {
  const { migrateLegacyDir } = await import('../scripts/lib/state.mjs');
  const base = fs.mkdtempSync(path.join(dataDir, 'base-'));
  fs.mkdirSync(path.join(base, 'reflector-ai-agent', 'sessions'), { recursive: true });
  fs.writeFileSync(path.join(base, 'reflector-ai-agent', 'config.json'), '{"mode":"confirm"}');
  assert.equal(migrateLegacyDir(base), path.join(base, 'reflector'));
  assert.ok(fs.existsSync(path.join(base, 'reflector', 'config.json')));
  assert.ok(!fs.existsSync(path.join(base, 'reflector-ai-agent')));
  // Nothing to move, or already moved: the new directory is used.
  assert.equal(migrateLegacyDir(base), path.join(base, 'reflector'));
});
