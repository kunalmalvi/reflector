import { test } from 'node:test';
import assert from 'node:assert/strict';
import { callTargets, commandHead, detectCorrection, detectToolFailure } from '../scripts/lib/detect.mjs';

test('commandHead skips cd, env assignments and wrappers', () => {
  assert.equal(commandHead('cd app && npm run test -- -x'), 'npm run test');
  assert.equal(commandHead('FOO=1 sudo -E python3 manage.py migrate'), 'python3');
  assert.equal(commandHead('timeout 30 cargo test --all'), 'cargo test');
  assert.equal(commandHead('git commit -m "x"'), 'git commit');
  assert.equal(commandHead(''), '');
});

test('callTargets reads files from Edit input and Codex patches', () => {
  assert.deepEqual(callTargets('Edit', { file_path: 'src/a.ts' }).files, ['src/a.ts']);
  const patch = '*** Begin Patch\n*** Update File: src/a.ts\n@@\n-a\n+b\n*** Add File: src/b.ts\n*** End Patch';
  const t = callTargets('apply_patch', { command: patch });
  assert.deepEqual(t.files, ['src/a.ts', 'src/b.ts']);
  assert.equal(t.head, '');
  assert.equal(t.writes, true);
});

test('classifies Claude tool failures', () => {
  const edit = detectToolFailure({ tool_name: 'Edit', tool_input: { file_path: 'a.ts' }, error: 'String to replace not found in file.' });
  assert.equal(edit.type, 'tool_usage');
  assert.equal(edit.subtype, 'edit_mismatch');
  const flag = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'rg --foo x' }, error: 'rg: unrecognized flag --foo' });
  assert.equal(flag.subtype, 'wrong_params');
  const missing = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'fd x' }, error: 'bash: fd: command not found' });
  assert.equal(missing.subtype, 'missing_command');
  const test1 = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'npx jest' }, error: 'FAIL src/a.test.ts\n  ● adds\n    expect(received).toBe(expected)\nTests: 1 failed' });
  assert.equal(test1.type, 'code');
  assert.equal(test1.subtype, 'test_failure');
  const syntax = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'python3 app.py' }, error: '  File "app.py", line 3\n    def x(\nSyntaxError: unexpected EOF while parsing' });
  assert.equal(syntax.subtype, 'syntax');
});

test('ignores interrupts and user denials', () => {
  assert.equal(detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'ls' }, error: 'x', is_interrupt: true }), null);
  assert.equal(detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'rm x' }, error: "The user doesn't want to proceed with this tool use." }), null);
});

test('detects Codex failures from plain shell output', () => {
  const fail = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'pytest -q' }, tool_response: "E   ModuleNotFoundError: No module named 'app'\n1 error in 0.20s" });
  assert.equal(fail.type, 'code');
  assert.equal(fail.subtype, 'import_error');
  assert.equal(detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'pytest -q' }, tool_response: '..... 5 passed in 0.2s' }), null);
  assert.equal(detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'tsc --noEmit' }, tool_response: 'Found 0 errors.' }), null);
  // Search output that merely contains error text is not a failure.
  assert.equal(detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'rg -n "raise ValueError"' }, tool_response: 'src/a.py:10: ValueError: bad' }), null);
  assert.ok(detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'cat nope.txt' }, tool_response: 'cat: nope.txt: No such file or directory' }));
});

test('same error with different paths and numbers gets the same fingerprint', () => {
  const a = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'pytest' }, error: "FAILED tests/test_a.py::test_x - AssertionError: assert 401 == 200" });
  const b = detectToolFailure({ tool_name: 'Bash', tool_input: { command: 'pytest -q tests' }, error: "FAILED tests/test_b.py::test_y - AssertionError: assert 403 == 200" });
  assert.equal(a.fingerprint.replace(/::\S+/, ''), b.fingerprint.replace(/::\S+/, ''));
});

test('detects corrections by type', () => {
  assert.equal(detectCorrection("No, it's Ruby, not Python.").type, 'reasoning');
  assert.equal(detectCorrection('I already told you the parser is Ruby.').type, 'recall');
  assert.equal(detectCorrection('It still crashes on empty input').type, 'code');
  assert.equal(detectCorrection('Traceback (most recent call last):\n  File "a.py"\nKeyError: x').type, 'code');
  const third = detectCorrection('For the third time: use tabs');
  assert.equal(third.type, 'recall');
  assert.equal(third.ordinal, 3);
});

test('does not treat neutral messages as corrections', () => {
  for (const p of ['No worries, that looks great', 'Actually, can you also add a test?', 'Thanks! Now deploy it', 'Why is the sky blue?', 'no thanks, that is fine', '/reflector list', 'Please add a new endpoint for users']) {
    assert.equal(detectCorrection(p), null, p);
  }
});
