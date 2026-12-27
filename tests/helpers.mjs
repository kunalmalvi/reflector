import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { runHook } from '../scripts/lib/hooks.mjs';
import { loadState } from '../scripts/lib/state.mjs';

export const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
export const ENTRY = path.join(ROOT, 'scripts', 'reflector.mjs');

// Fresh state directory per test.
export function freshDataDir() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'reflector-test-'));
  process.env.REFLECTOR_DATA_DIR = dir;
  delete process.env.REFLECTOR_MODE;
  delete process.env.REFLECTOR_THRESHOLD;
  return dir;
}

// A scripted session for one platform.
export function session(id = 's1', platform = 'claude', cwd = '/tmp/project') {
  const base = { session_id: id, cwd };
  const ctx = (out) => out?.hookSpecificOutput?.additionalContext || '';
  let n = 0;
  return {
    id,
    state: () => loadState(id),
    start: (source = 'startup') => runHook('session-start', { ...base, source }, platform),
    startText: (source = 'startup') => ctx(runHook('session-start', { ...base, source }, platform)),
    prompt: (prompt) => ctx(runHook('user-prompt', { ...base, prompt }, platform)),
    promptRaw: (prompt) => runHook('user-prompt', { ...base, prompt }, platform),
    pre: (tool_name, tool_input, tool_use_id = `call-${++n}`) => {
      const out = runHook('pre-tool', { ...base, tool_name, tool_input, tool_use_id }, platform);
      return { id: tool_use_id, text: ctx(out) };
    },
    fail: (tool_name, tool_input, error, tool_use_id) => {
      const payload =
        platform === 'codex'
          ? { ...base, hook_event_name: 'PostToolUse', tool_name, tool_input, tool_use_id, tool_response: error }
          : { ...base, hook_event_name: 'PostToolUseFailure', tool_name, tool_input, tool_use_id, error };
      return ctx(runHook('post-tool', payload, platform));
    },
    ok: (tool_name, tool_input, tool_response, tool_use_id) =>
      ctx(runHook('post-tool', { ...base, hook_event_name: 'PostToolUse', tool_name, tool_input, tool_use_id, tool_response }, platform)),
    // pre + failure for one call
    failCall(tool_name, tool_input, error) {
      const { id } = this.pre(tool_name, tool_input);
      return this.fail(tool_name, tool_input, error, id);
    },
    stop: (last_assistant_message, stop_hook_active = false) => runHook('stop', { ...base, last_assistant_message, stop_hook_active }, platform),
    subStart: (agent_id = 'sub-1') => ctx(runHook('subagent-start', { ...base, agent_id, agent_type: 'general-purpose' }, platform)),
    subPrompt: (prompt, agent_id = 'sub-1') => runHook('user-prompt', { ...base, prompt, agent_id }, platform),
    subStop: (last_assistant_message, agent_id = 'sub-1') => runHook('subagent-stop', { ...base, agent_id, last_assistant_message, stop_hook_active: false }, platform),
    end: (reason) => runHook('session-end', { ...base, reason }, platform),
  };
}

export const EDIT_ERROR = '<tool_use_error>String to replace not found in file.\nString: const x = 1</tool_use_error>';
export const EDIT_RULE = 'When editing a file with the Edit tool, always Read the file first and copy old_string from that output because edits from memory failed with "String to replace not found".';

export const PYTEST_RULE = 'When running `pytest` in this repo, always run it from the backend directory because running it from the root fails with ModuleNotFoundError.';

// A session history built through the real hooks: one rule that stopped its mistake and five failed calls.
export function recordedSession(cwd, id = 'recorded') {
  const s = session(id, 'claude', cwd);
  const pytest = { command: 'pytest -q' };
  const missing = "Exit code 2\nModuleNotFoundError: No module named 'app'";
  const edit = { file_path: 'src/routes.ts', old_string: 'app.get("/health")' };
  s.prompt('Run the backend tests.');
  for (let i = 0; i < 3; i++) s.failCall('Bash', pytest, missing);
  s.stop(`Adding rule [p1]: "${PYTEST_RULE}"`);
  s.prompt('Now update the routes and run pytest again.');
  s.pre('Bash', { command: 'pytest -q tests' });
  s.failCall('Edit', edit, 'String to replace not found in file src/routes.ts');
  s.pre('Read', { file_path: 'src/routes.ts' });
  s.pre('Edit', { file_path: 'src/routes.ts', old_string: 'router.get("/health")' });
  s.prompt('No, I already told you to keep JSON responses camelCase.');
  s.failCall('Edit', edit, 'String to replace not found in file src/routes.ts');
  s.pre('Bash', { command: 'git status' });
  return id;
}
