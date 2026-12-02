import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import { EDIT_ERROR, EDIT_RULE, freshDataDir, session } from './helpers.mjs';
import { runCli } from '../scripts/lib/cli.mjs';
import { detectAcknowledgement } from '../scripts/lib/detect.mjs';
import { saveConfig } from '../scripts/lib/state.mjs';
import { capText, runHook } from '../scripts/lib/hooks.mjs';

beforeEach(() => freshDataDir());

function learnEditRule(s) {
  for (let i = 1; i <= 3; i++) s.failCall('Edit', { file_path: `/tmp/project/src/a${i}.ts`, old_string: 'x' }, EDIT_ERROR);
  s.stop(`Adding rule [p1]: "${EDIT_RULE}"`);
  s.prompt('continue');
}

test('subagents receive active rules; their prompts are not corrections; their reports can save rules', () => {
  const s = session();
  s.prompt('go');
  assert.equal(s.subStart(), '', 'no rules, no injection');
  learnEditRule(s);
  assert.match(s.subStart(), /Rules learned earlier in this session[\s\S]*r1\. When editing a file with the Edit tool/);
  for (let i = 0; i < 4; i++) assert.equal(s.subPrompt('No, that is wrong. I already told you to use the other file.'), null);
  assert.equal(s.state().patterns.filter((p) => p.source === 'prompt').length, 0);

  for (let i = 1; i <= 3; i++) s.failCall('Bash', { command: 'rg --foo x' }, 'rg: unrecognized flag --foo');
  const saved = s.subStop('Report: done.\nI noticed I made this mistake 3 times. Adding rule [p2]: "When searching with `rg`, never pass `--foo` because ripgrep has no such flag; check `rg --help` first."');
  assert.match(saved.systemMessage, /r2 active \(from subagent\)/);
  // Codex reports subagent turns through Stop with agent_id; they are never blocked.
  const viaStop = runHook('stop', { session_id: s.id, cwd: '/tmp/project', agent_id: 'sub-2', last_assistant_message: 'nothing', stop_hook_active: false }, 'codex');
  assert.equal(viaStop, null);
});

test('preflight warns before re-running a call that already failed identically', () => {
  const s = session();
  s.prompt('go');
  const call = { command: 'rg --foo x' };
  s.failCall('Bash', call, 'rg: unrecognized flag --foo');
  const { text } = s.pre('Bash', call);
  assert.match(text, /This exact call already failed once[\s\S]*No files were changed/);
  assert.equal(s.pre('Bash', { command: 'rg -n x' }).text, '', 'a different call is fine');
});

test('preflight ignores test reruns after a file change, flags them when nothing changed', () => {
  const s = session();
  s.prompt('go');
  const call = { command: 'pytest -q' };
  s.failCall('Bash', call, 'FAILED tests/test_a.py::test_x - AssertionError: assert 1 == 2\n1 failed');
  assert.match(s.pre('Bash', call).text, /already failed once[\s\S]*No files were changed/);
  s.pre('Edit', { file_path: '/tmp/project/app.py' });
  assert.equal(s.pre('Bash', call).text, '');
  s.pre('Bash', { command: "sed -i 's/1/2/' app.py" });
  assert.equal(s.pre('Bash', call).text, '');
});

test('preflight=block denies an immediate identical retry after two failures', () => {
  saveConfig({ preflight: 'block' });
  const s = session();
  s.prompt('go');
  const call = { command: 'fd pattern' };
  s.failCall('Bash', call, 'bash: fd: command not found');
  s.failCall('Bash', call, 'bash: fd: command not found');
  const out = runHook('pre-tool', { session_id: s.id, cwd: '/tmp/project', tool_name: 'Bash', tool_use_id: 'z', tool_input: call }, 'claude');
  assert.equal(out.hookSpecificOutput.permissionDecision, 'deny');
  assert.match(out.hookSpecificOutput.permissionDecisionReason, /already failed 2 times/);
});

test('acknowledgement in the reply records a correction the prompt hook missed', () => {
  assert.equal(detectAcknowledgement("You're right, I'll use tabs.", 'use tabs here').type, 'reasoning');
  assert.equal(detectAcknowledgement('Good catch! You mentioned Postgres earlier.', 'we use postgres').type, 'recall');
  assert.equal(detectAcknowledgement('Here is the code.', 'write it'), null);
  assert.equal(detectAcknowledgement("Great question. You're right that tabs are common.", 'tabs?'), null);

  const s = session();
  for (const p of ['indent with tabs in the config parser', 'the config parser must use tabs', 'use tabs in the config parser please']) {
    assert.equal(s.prompt(p), '');
    s.stop("You're right, sorry. I switched the config parser to tabs.");
  }
  const st = s.state();
  assert.equal(st.patterns.length, 1);
  assert.equal(st.patterns[0].count, 3);
  assert.equal(st.patterns[0].status, 'pending', 'the third acknowledgement triggers a rule request');
});

test('a mistake covered by a user-added rule counts as a violation of that rule', () => {
  const s = session();
  s.prompt('go');
  runCli(['add', 'When running `pytest` in this repo, always run it from the backend directory because imports fail from the root.', '--session', s.id]);
  s.prompt('next');
  const out = s.failCall('Bash', { command: 'pytest -q' }, "Exit code 2\nModuleNotFoundError: No module named 'app'");
  assert.match(out, /repeats pattern p1, which rule r1 is meant to prevent/);
  const rule = s.state().rules[0];
  assert.equal(rule.recurrences, 1);
  assert.equal(rule.pattern_id, 'p1');
});

test('per-type thresholds: recall can trigger at 2', () => {
  assert.match(runCli(['type-threshold', 'recall', '2']).out, /recall: 2/);
  const s = session();
  s.prompt('use the staging database');
  s.prompt('I already told you, use the staging database.');
  const out = s.prompt('As I said before, the staging database!');
  assert.match(out, /Repeated mistake: pattern p1 \(recall/);
  assert.match(runCli(['status', '--session', s.id]).out, /threshold 3 \(recall 2\)/);
});

test('report summarises rules, open patterns and fixes; export --proven keeps rules that worked', () => {
  const s = session();
  s.prompt('go');
  learnEditRule(s);
  for (let i = 0; i < 5; i++) s.pre('Bash', { command: 'ls' });
  s.failCall('Bash', { command: 'rg --foo x' }, 'rg: unrecognized flag --foo');
  s.failCall('Bash', { command: 'rg --foo y' }, 'rg: unrecognized flag --foo');
  const report = runCli(['report', '--session', s.id]).out;
  assert.match(report, /^# Reflector session report/);
  assert.match(report, /\| r1: When editing a file with the Edit tool[^\n]*\| 3 \| 0 \| \d+ \| worked \|/);
  assert.match(report, /## Repeated mistakes without a rule\n\n- p2 tool_usage\/wrong_params, 2x/);
  assert.match(report, /## Worth keeping permanently[\s\S]*- When editing a file with the Edit tool/);
  assert.match(runCli(['export', '--proven', '--session', s.id]).out, /When editing a file with the Edit tool/);
});

test('injected context is capped below the 10,000 character limit', () => {
  const s = session();
  s.prompt('go');
  for (let i = 0; i < 12; i++) {
    runCli(['add', `When editing module${i} files in package${i}, always run the package${i} unit tests and the linter for module${i} before moving on because breakage in module${i} went unnoticed ${'and cost time '.repeat(10)}.`.slice(0, 318), '--session', s.id]);
  }
  const out = s.prompt('next');
  assert.ok(out.length <= 9000, `length ${out.length}`);
  const capped = capText('x'.repeat(20000));
  assert.ok(capped.length <= 9000);
  assert.match(capped, /truncated; run \/reflector status/);
});
