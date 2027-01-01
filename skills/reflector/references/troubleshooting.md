# Troubleshooting

Start with `/reflector doctor`. It shows the version and binary in use, and checks the state directory, the config file and the session lookup. `/reflector selftest`, or `/reflector selftest codex`, checks the program itself: it runs a scripted session through its hook handlers in a temporary directory and reports each step. It does not go through your harness, so it does not show that the harness runs the hooks. In Codex, type `$reflector` instead of `/reflector`. From a terminal, run `<plugin-root>/dist/reflector doctor` or `<plugin-root>/dist/reflector selftest`.

## Nothing happens

| Symptom | Cause | Fix |
|---|---|---|
| `doctor` says "no session found" | Hooks are not running | Claude Code: check `/plugin` shows the plugin enabled, then restart. Codex: open `/hooks` and trust the Reflector hooks. `codex exec` skips untrusted hooks silently. |
| Every hook fails with "No such file or directory", or on Windows without Git | Claude Code is older than 2.1.139 | Run `claude update` and restart. |
| "no binary for ..." | There is no prebuilt binary for this system | Run `cargo build --release` in the plugin directory. |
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
| A rule shows as proposed although mode is `auto` | It asks for something hard to undo, or seems to say the opposite of your words | `/reflector approve rN` if it is right, `/reflector reject rN` if not. `/reflector confirm-risky off` stops the check. |
| Proposed rules or revisions pile up | Confirm mode | `/reflector approve all`, or `/reflector mode auto` |
| "No Reflector session found for this directory" | The command changes a session and was run outside the project | Run it from the project directory, or pass `--session <id>`. |
| A call was stopped that should not have been | The rule was read too widely | Make the same call again, which goes through. `/reflector enforce warn` only warns; `/reflector remove rN` drops the rule. |
| A call that breaks a rule was not stopped | The rule is not plainly worded (it has a scope, an exception or a condition), is about something a call does not show, or the call hides it in a script | It stays a reminder. Word it plainly: "never push to main", "use pnpm, not npm", "never edit files in dist/". |
| A rule keeps being violated | The rule targets the symptom, not the cause | After 2 recurrences the agent is asked to revise it. You can also run `/reflector revise rN "..."`. |
| Too many rules | More than `max_rules` (12) | The least-applied rule that Reflector wrote by itself is retired. Rules you typed or said stay, even above the limit. Remove them with `/reflector remove rN`. |

## Sessions

| Symptom | Cause | Fix |
|---|---|---|
| Rules gone after `/clear` | `/clear` ends the session; only rules kept for the project return | `/reflector remember rN` before clearing, or `/reflector export` for a copy. |
| Rules still there after `/clear` | The harness does not tell hooks about `/clear` | `/reflector clear` |
| No rule written from a fix | The harness reports no exit status for a successful command, something other than looking around happened before the retry, the retry used a pipe or `;`, or the change was not a `cd` from the project's root or a renamed program | The model is asked for a rule after repeated failures. You can also `/reflector add` one. |
| Rules gone after compaction | They are not gone. `SessionStart(compact)` injects them again. | Run `/reflector list` to confirm. |
| A `*.corrupt-<timestamp>` file appeared | A session or project memory file could not be parsed, so it was moved aside and a fresh one started | Fix and rename it back, or delete it. Session files are pruned after `ttl_hours`. |
| `No session "..."` | The id given to `--session` does not exist | Leave `--session` out, or check the id with `reflector doctor`. |
| `sync-md` says a code block is never closed | A code fence in the file has no end, so a block added after it would be code | Close the fence, then sync again. |
| A deleted line comes back in `CLAUDE.md` | The rule is still active | `/reflector remove rN`, then `/reflector sync-md`. |
| No rules are written and `doctor` says the config is not valid | `config.json` has a typing mistake. It is left as it is, and nothing changes until it is fixed | Fix the file `doctor` names. |
| `sync-md` says the markers are unbalanced or repeated | The file has a start marker without an end marker, or two blocks | Leave exactly one `<!-- reflector:start -->` line followed by one `<!-- reflector:end -->` line. |
| CLI shows a different session | Several sessions in one directory | Pass `--session <id>`. The slash command does this for you on Claude Code. |

## Project memory

| Symptom | Cause | Fix |
|---|---|---|
| Rules did not carry over | By default only rules from a confirmed fix, your standing instruction, or your own `add` and `remember` are kept. Or memory is off, or a `cd` rule was learned below the project's root | `/reflector memory` shows the mode and what is kept. Keep a rule now with `/reflector remember rN`, or keep every proven rule with `/reflector memory on`. |
| A remembered rule is wrong for this project | It was learned in another context | `/reflector forget kN`. A remembered rule whose mistake comes back in two sessions without a revision is dropped automatically. |
| Rules load in the wrong project | Both directories share the same nearest `.git` | The project is the nearest `.git` directory. Use separate repositories, or `forget` the rule. |

## Files

All state is in the state directory: `$REFLECTOR_DATA_DIR`, or `$XDG_STATE_HOME/reflector`, or `~/.local/state/reflector`. On Windows it is `%LOCALAPPDATA%\reflector`. Data from versions before 0.5.0 (in a `reflector-ai-agent` directory) is moved there automatically.

- `sessions/<id>.json`: one file per conversation. It holds mistakes (prompt and error snippets, truncated, with obvious tokens redacted), patterns and rules.
- `config.json`: global settings.
- `latest.json`: the most recent session per directory.
- `projects/<hash>.json`: remembered rules per project, unless project memory is off.

Deleting the directory resets everything.
