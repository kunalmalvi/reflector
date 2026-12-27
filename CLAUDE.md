# CLAUDE.md: developer guide

One repository serves as both a Claude Code plugin and a Codex plugin. Both share the engine (`scripts/`), the skill (`skills/`) and the icons (`assets/`). Each platform has its own manifest and its own hooks file.

## Architecture

`scripts/reflector.mjs` is the only executable. It runs in one of two modes:

- `node scripts/reflector.mjs hook <event> --platform claude|codex` reads the hook payload as JSON on stdin and prints the hook's JSON response. It always exits 0, so a Reflector bug can never block the agent. Set `REFLECTOR_DEBUG=1` to see errors.
- `node scripts/reflector.mjs <command>` runs the CLI that the slash command, the agent and the user call.

| Module | Responsibility |
|---|---|
| `lib/detect.mjs` | `detectToolFailure()` (payload → typed failure with error fingerprint) and `detectCorrection()` (prompt → scored correction) |
| `lib/engine.mjs` | `recordMistake()` groups mistakes into patterns and returns the event (`threshold`, `recurrence`, `revise`) plus `warn` and `identical` flags. `noteCall()`, `markCallFailed()` and `confirmAttempts()` learn fixes, and `draftRule()` builds a rule from them. Also rule storage, the request, warning, revision and reminder text, and `parseAgentReply()` for the Stop hook. |
| `lib/rules.mjs` | `parseRule()`, `validateRule()`, `ruleTriggers()` (commands, tools, file types, paths) |
| `lib/util.mjs` | Tokenising with stemming and synonyms, error fingerprints, redaction, argument splitting |
| `lib/memory.mjs` | Opt-in project memory: `projectRoot()`, `loadIntoSession()` (SessionStart), `syncSession()` (Stop: promote, record use, revisions, strikes), `rememberRule()`, `forgetRule()` |
| `lib/selftest.mjs` | `reflector selftest`: a scripted session through the real handlers |
| `lib/state.mjs` | State directory, `updateState()` (lock, then read-modify-write, then atomic rename), migration of older files, corrupt-file recovery, config, latest-session pointer, pruning |
| `lib/hooks.mjs` | One handler per event. Each returns the output object or `null`. |
| `lib/cli.mjs` | `runCli(argv)` returns `{ code, out }` and never prints. Codex's prompt hook reuses it. |
| `lib/sync.mjs` | Managed block in `CLAUDE.md` / `AGENTS.md`, rule import, `verify` and `audit` |
| `lib/packs.mjs`, `lib/analytics.mjs` | Starter rule packs; per-project rollup |

### Web console

`server.mjs` (auth, routing, static files) calls `web/lib/api-handlers.mjs`, which reads and changes the same state files as the hooks. `web/app.js` is the client. Keep these properties, which `tests/server.test.mjs` covers:

- Every `/api/` route except `/api/health` requires the bearer token, and POSTs require `application/json`.
- Handlers only touch sessions whose `cwd` belongs to the console's project.
- No sample or simulated data. An empty project shows an empty console.

### Hook events

| Handler | Claude Code event | Codex event | Does |
|---|---|---|---|
| `session-start` | SessionStart | SessionStart | Loads remembered rules when project memory is on. Prunes old sessions. Re-injects rules and pending requests after compact or resume. Deletes state on `clear`. |
| `user-prompt` | UserPromptSubmit | UserPromptSubmit | Ignored inside subagents (`agent_id`). Counts the turn, detects corrections, injects requests, rule changes and relevant rules. On Codex it also runs `/reflector …` prompts. |
| `pre-tool` | PreToolUse | PreToolUse | Counts and notes the tool call, and tracks it as a candidate fix if it retries an open failure. Runs the preflight check, and returns `permissionDecision: deny` in block mode. Injects a rule that matches the call, at most once per turn. |
| `post-tool` | PostToolUseFailure | PostToolUse | Detects the failure (deduplicated by `tool_use_id`) and drops the candidate fix for that call. Injects a warning, request, recurrence or revision text. On Codex, a success confirms the candidate fix. |
| `stop` | Stop | Stop | With `agent_id` set it behaves like `subagent-stop`. Records an acknowledged mistake if the reply opens with one. Saves the `Adding rule [pN]` and `Revising rule [rN]` lines and `Reflector: dismiss pN`. Blocks once when a rule is invalid or a request was ignored. Never blocks when `stop_hook_active` is set. |
| `subagent-start` | SubagentStart | SubagentStart | Injects the active rules into the subagent |
| `subagent-stop` | SubagentStop | SubagentStop | Saves rule lines from the subagent's final report. Never blocks. |
| `session-end` | SessionEnd | SessionEnd | Deletes state on `clear` or `logout` |

Platform differences to keep in mind:

- Codex has no `PostToolUseFailure`. Its Bash `tool_response` is the raw output text with no exit code, so `extractFailure()` falls back to error signatures.
- Codex rejects some universal output fields on some events. For example, `suppressOutput` is rejected on PreToolUse and PostToolUse. Only emit `hookSpecificOutput.additionalContext`, `systemMessage`, and `decision`/`reason`.
- Codex exports `PLUGIN_ROOT` (and `CLAUDE_PLUGIN_ROOT`) to hooks. Claude Code exports `CLAUDE_PLUGIN_ROOT`.
- Claude Code caps injected `additionalContext` at 10,000 characters. `capText()` keeps every injection under 9,000.
- Claude Code auto-loads `hooks/hooks.json`. Do not also list it in `.claude-plugin/plugin.json`, or it loads twice.

## Tests

```bash
npm run check     # syntax of every module, manifest JSON, version consistency
npm test          # node:test suite in tests/ (no dependencies)
npm run selftest  # scripted session for claude and codex payloads
```

`tests/helpers.mjs` has `session(id, platform)`, which drives the real hook handlers in-process against a fresh state directory. Add a flow test there for any behaviour change. CI runs all three commands on Node 18, 20 and 22.

## Testing hooks by hand

Use a scratch state directory and pipe payloads in:

```bash
export REFLECTOR_DATA_DIR=$(mktemp -d)
R=scripts/reflector.mjs
echo '{"session_id":"s1","cwd":"/tmp/p","prompt":"start"}' | node $R hook user-prompt --platform claude
for i in 1 2 3; do
  echo '{"session_id":"s1","cwd":"/tmp/p","hook_event_name":"PostToolUseFailure","tool_name":"Edit","tool_use_id":"t'$i'","tool_input":{"file_path":"a.ts"},"error":"String to replace not found in file."}' \
    | node $R hook post-tool --platform claude
done   # the third call prints the rule request
echo '{"session_id":"s1","cwd":"/tmp/p","stop_hook_active":false,"last_assistant_message":"Adding rule [p1]: \"When editing with Edit, always Read the file first because old_string was stale.\""}' \
  | node $R hook stop --platform claude
node $R --session s1 stats
```

Syntax-check every module with `for f in scripts/reflector.mjs scripts/lib/*.mjs; do node --check "$f"; done`. `node --check` checks only the first file it is given.

To try the plugin itself:

- Claude Code: `claude --plugin-dir .`
- Codex: `codex plugin marketplace add "$PWD"`, then `codex plugin add reflector@reflector`, then trust the hooks in `/hooks`.

## Conventions

- Zero dependencies and Node 18+ only. Hooks must stay fast (about 60 ms) and synchronous.
- Every state mutation goes through `updateState()`. Parallel tool calls run their hooks concurrently.
- `runHook()` appends every non-empty hook output to `state.activity` (redacted, last 50).
- Redact before writing anything that came from a prompt or tool output (`redact()` in `util.mjs`).
- New detection phrases go in `SIGNALS` / `TEXT_FAILURE_SIGNALS` in `detect.mjs`. Document them in `skills/reflector/references/mistake-classification.md`.
- New validation checks go in `rules.mjs` and `references/rule-validation.md`.

## Releasing

1. Bump `version` in `.claude-plugin/plugin.json`, `.codex-plugin/plugin.json`, `package.json` and `VERSION` in `scripts/lib/cli.mjs`. `npm run check` fails if they differ.
2. Update the README if commands or configuration changed.
3. Tag the release. Both marketplaces install from the repository root.
