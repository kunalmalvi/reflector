# Troubleshooting

Start with `/reflector doctor`. It checks the Node version, the state directory and the session lookup. Then run `/reflector selftest`, or `/reflector selftest codex`. It sends a scripted session through the installed hooks in a temporary directory and reports each step: warning, request, saving, injection, reminder, validation and compaction. On Codex, or from a terminal, run `node <plugin-root>/scripts/reflector.mjs doctor` or `node <plugin-root>/scripts/reflector.mjs selftest`.

## Nothing happens

| Symptom | Cause | Fix |
|---|---|---|
| `doctor` says "no session found" | Hooks are not running | Claude Code: check `/plugin` shows the plugin enabled, then restart. Codex: open `/hooks` and trust the Reflector hooks. Codex skips untrusted hooks silently. |
| Hooks run but nothing is logged | `node` is not on the PATH the agent uses | Install Node.js 18 or newer, or put it on that PATH. Hooks exit quietly when Node is missing. |
| Mistakes are logged but no rule is requested | Mode is `off`, the type is not tracked, or the count is below the threshold | Run `/reflector status`, then `/reflector enable`, `/reflector track <type> on`, or `/reflector threshold 2` |
| Hook errors needed for debugging | Errors are hidden so the agent is never blocked | Set `REFLECTOR_DEBUG=1` before starting the agent. Errors then go to stderr, which shows in the hook log (`claude --debug`, or the Codex hook output). |

## Detection

| Symptom | Cause | Fix |
|---|---|---|
| A neutral message counted as a correction | It contained strong correction phrasing | `/reflector dismiss pN`. Similar messages stay silent for the session. |
| Repeated corrections did not group | They share no topic words | Name the topic in the correction ("the config parser is Ruby"), or say "again". |
| Expected red-to-green test failures counted | The same assertion failed 3 times | The agent can reply `Reflector: dismiss pN`, or you can run `/reflector dismiss pN`. |
| Codex shell failures not detected | Codex passes shell output without an exit code, so Reflector looks for error signatures | Check `/reflector log`. Output from read-only commands (`grep`, `cat`, ...) is deliberately ignored. |

## Rules

| Symptom | Cause | Fix |
|---|---|---|
| "Rule not saved" | Failed a validation check | Read the reasons. See `rule-validation.md`. |
| The agent finished without writing the rule | It ignored the request | The Stop hook continues the turn once. The request is repeated once more on the next prompt. |
| Proposed rules pile up | Confirm mode | `/reflector approve all`, or `/reflector mode auto` |
| A rule keeps being violated | The rule targets the symptom, not the cause | After 2 recurrences the agent is asked to revise it. You can also run `/reflector revise rN "..."`. |
| Too many rules | More than `max_rules` (12) | The least-applied automatic rule is retired. Remove others with `/reflector remove rN`. |

## Sessions

| Symptom | Cause | Fix |
|---|---|---|
| Rules gone after `/clear` | By design: `/clear` ends the session | Use `/reflector export` before clearing to keep a copy. |
| Rules gone after compaction | They are not gone. `SessionStart(compact)` injects them again. | Run `/reflector list` to confirm. |
| A `*.corrupt-<timestamp>` file appeared | A session, config or project memory file could not be parsed, so it was moved aside and a fresh one started | Fix and rename it back, or delete it. Session files are pruned after `ttl_hours`. |
| `sync-md` says the markers are unbalanced or repeated | The file has a start marker without an end marker, or two blocks | Leave exactly one `<!-- reflector:start -->` line followed by one `<!-- reflector:end -->` line. |
| CLI shows a different session | Several sessions in one directory | Pass `--session <id>`. The slash command does this for you on Claude Code. |

## Project memory

| Symptom | Cause | Fix |
|---|---|---|
| Rules did not carry over | Memory is off (the default), or the rule never proved itself | `/reflector memory` shows the state. Turn it on with `/reflector memory on`, or keep a rule now with `/reflector remember rN`. |
| A remembered rule is wrong for this project | It was learned in another context | `/reflector forget kN`. A remembered rule that fails twice without a revision is dropped automatically. |
| Rules load in the wrong project | Both directories share the same nearest `.git` | The project is the nearest `.git` directory. Use separate repositories, or `forget` the rule. |

## Web console

| Symptom | Cause | Fix |
|---|---|---|
| "Missing or wrong access token" | The tab was opened without the `#token=` part, or the console restarted | Open the URL printed by the running console. |
| The console is empty | No agent session recorded for this project | Start the console from the project directory (or pass `--project DIR`) and run the agent there with the plugin enabled. It must use the same `REFLECTOR_DATA_DIR`. |
| "port 3000 is in use" | Another server owns the port | `console --port 3001` |

## Files

All state is in the state directory: `$REFLECTOR_DATA_DIR`, or `$XDG_STATE_HOME/reflector`, or `~/.local/state/reflector`. On Windows it is `%LOCALAPPDATA%\reflector`. Data from versions before 0.5.0 (in a `reflector-ai-agent` directory) is moved there automatically.

- `sessions/<id>.json`: one file per conversation. It holds mistakes (prompt and error snippets, truncated, with obvious tokens redacted), patterns and rules.
- `config.json`: global settings.
- `latest.json`: the most recent session per directory.
- `projects/<hash>.json`: remembered rules per project, only when project memory is on.

Deleting the directory resets everything.
