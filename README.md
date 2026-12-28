# Reflector

A plugin for AI coding harnesses that makes the agent learn from mistakes it repeats within a session. It works with Claude Code, Codex, Gemini CLI, Copilot, OpenCode, Cline, OpenClaw and [many more](#supported-harnesses). It is not a standalone tool: the harness runs it through hooks, and the harness's own model writes the rules.

Hooks watch for failed tool calls, failing builds and tests, and user corrections ("no, that's wrong", "I already told you", "still failing"). When the same mistake happens 3 times, the agent is asked to write one specific rule:

```
When <situation>, always|never <guidance> because <rationale>.
```

Reflector validates the rule and injects it into the session. It surfaces the rule again right before the next matching tool call, and asks for a revision if the mistake keeps happening anyway.

It also learns from what worked. When a failed call is retried and the retry succeeds, Reflector records the change. Repeated mistakes then come with that evidence and a draft rule built from it. Reflector also warns one occurrence before the threshold and flags blind retries of the exact call that just failed.

It also covers cases the basic loop would miss:

- **Before the call:** a call that already failed identically gets a warning before it runs. A test rerun is only flagged when nothing changed since the failure.
- **Stale edits:** after an edit fails, editing that file again without reading it first is flagged. Reading it through the shell (`cat`, `sed -n`, `rg`) counts. With `preflight block` the first such attempt is denied.
- **Thrashing:** 3 tool calls failing in a row, in one turn, ask the agent to change strategy.
- **Subagents:** they receive the session's rules when they start.
- **Admissions:** a reply that opens with "You're right" counts as a correction, even when the user's message had no trigger words.
- **Your own rules:** a mistake that breaks a rule you added counts against that rule.
- **Report:** `/reflector report` shows which rules worked and which are worth keeping.

```
I noticed I made this mistake 3 times. Adding rule [p1]: "When editing a file with the Edit tool,
always Read the file first and copy old_string from that output because edits from memory failed
with 'String to replace not found'."
```

By default, rules apply only to the current conversation. With [project memory](#project-memory-opt-in) turned on, rules that proved themselves carry over to later sessions in the same project. Reflector is a single native program written in Rust. It needs no network access, no API key and no language runtime of its own.

## Supported harnesses

Claude Code and Codex install Reflector as a plugin. For every other harness, one command wires it in (see [Other harnesses](#other-harnesses)).

**Tested with the real CLI.** CI installs Reflector, drives the harness through a failing task against a scripted model, and checks that a rule is requested, saved and applied, then uninstalls.

| Harness | Name | What differs |
|---|---|---|
| Claude Code | plugin | |
| Codex CLI | plugin | |
| Gemini CLI | `gemini` | A rule reminder arrives just after the matching call. |
| Antigravity CLI | `antigravity` | A reminder arrives just after the call. No "rule saved" messages. |
| GitHub Copilot CLI | `copilot` | |
| Qwen Code | `qwen` | |
| JetBrains Junie CLI | `junie` | Only rules written in the final answer are read. |
| Goose | `goose` | Goose takes text only from a refused call or a held turn, so a reminder refuses the call once. |
| Crush | `crush` | No corrections from your messages, and a turn cannot be held to ask again. |
| OpenCode 1 and 2 | `opencode` | |
| Kilo Code | `kilo` | |
| Pi | `pi` | |
| OpenClaw | `openclaw` | After a shell command OpenClaw gives no extra turn, so a missing rule is asked for with your next prompt. |
| Cline CLI | `cline` | |
| DeepSeek Harness | `deepseek` | |
| Grok Build | `grok` | Grok ignores text at session start and prompt time, so rules arrive with tool results. |
| OpenHands | `openhands` | Context arrives with prompts. A reminder refuses the call once. |
| Hermes Agent | `hermes` | As OpenHands. A rule request may arrive with your next prompt. Approve the hooks when Hermes asks. |

**Built from the vendor's documentation, not run.** These need a paid account, so nothing here has been tried against the real product. Treat them as beta.

| Harness | Name | Known limits |
|---|---|---|
| Cursor | `cursor` | No text can be added with a prompt or before a tool call. |
| Devin CLI and Devin Desktop (formerly Windsurf) | `devin` | Failed file reads and edits are not reported. |
| Kiro | `kiro` | CLI engine V3. The IDE reads hooks only from the project, so copy the file there. |
| Augment (Auggie) | `augment` | A turn cannot be held, and text arrives only after tool calls. |
| Amp | `amp` | Text for a call arrives with its result. |
| Factory Droid | `droid` | **Droid reports no failed calls**, so only your corrections are learned from. |

Aider, Zed and Warp have no hooks, so Reflector cannot run in them.

## How it works

```
 PostToolUseFailure / PostToolUse ─┐
 UserPromptSubmit (corrections) ───┼─► detect ─► group into patterns ─► count ≥ threshold?
 reflector record (self-report) ───┘                                         │
                                                                             ▼
 PreToolUse ◄─ remind before matching call ◄─ active rules ◄─ Stop: parse + validate the rule line
 SessionStart(compact/resume) ◄─ re-inject                          ▲            │ invalid or missing
 UserPromptSubmit ◄─ inject on change / relevance                    └── continue the turn once ◄┘
```

| Stage | Mechanism |
|---|---|
| **Detect** | Tool failures come from `PostToolUseFailure` on Claude Code and from `PostToolUse` output on Codex. A failure is typed `tool_usage` or, when a build, run or test command fails, `code`. User corrections are scored from explicit phrasing and typed `reasoning`, `recall` or `code`. Interrupts, permission denials and neutral messages ("no worries") are ignored. |
| **Group** | Tool failures group when the tool, command and normalised error fingerprint match, so the *same* error must repeat. Corrections group when they share topic words, after stemming and synonyms (`editing`/`edited`, `py`/`python`). "Again" or "for the third time" joins the latest correction, and "for the Nth time" lifts the count to N. |
| **Learn fixes** | Every tool call is noted in `PreToolUse`. A retry of a failed call that does not fail is recorded as the fix, together with the calls in between (for example a `Read` before the `Edit` that then worked). |
| **Warn early** | On the occurrence before the threshold, the agent sees the mistake and the last known fix. Re-running the identical failing call is flagged immediately. |
| **Preflight** | `PreToolUse` checks whether the exact same call already failed. For tool misuse it always warns. For a test or build command it warns only if no file was written, nothing was installed and git state didn't change since. With `preflight block`, an immediate identical retry after two failures is denied. |
| **Acknowledgements** | When the agent's reply opens with "You're right", "My mistake", "Good catch" or similar, the user's previous message is recorded as a correction. This catches corrections without trigger words, such as "use tabs". |
| **Request** | At the threshold, the hook adds the occurrences (identical ones folded, differing inputs listed), what worked, the reply the user was correcting, and a draft rule when the evidence supports one. |
| **Save** | The agent writes the rule line anywhere in its reply, also before further tool calls. The `Stop` hook parses it, validates it (format, specificity, length, safety, duplicates, contradictions) and saves it. If the rule is invalid or missing, the turn continues once with the reason. |
| **Apply** | The full rule list is injected when it changes, after compaction or resume, and every 20 turns. A single rule is injected before a tool call it covers and when a prompt touches its topic. A call is covered when it uses the same command (`pytest`), the same tool (`Edit`), a file type the rule names ("TypeScript files" matches an edit of `App.tsx`), or a path the rule names (`` `backend/api/` ``). |
| **Subagents** | `SubagentStart` gives each subagent the active rules. Its own "prompts" come from the parent agent, so they are never treated as corrections. Rule lines in a subagent's final report are saved. |
| **Measure** | Recurrences after a rule was added are counted, including mistakes that break a rule you added yourself. At 2, the agent is asked to revise the rule. `/reflector stats` and `/reflector report` show the count before and after each rule, with a verdict. |

Details: [mistake classification](skills/reflector/references/mistake-classification.md) · [rule validation](skills/reflector/references/rule-validation.md) · [troubleshooting](skills/reflector/references/troubleshooting.md)

## Install

The plugin ships prebuilt binaries in [`dist/`](dist), so there is nothing to compile.

| Platform | Architectures |
|---|---|
| Linux (static, any distribution) | x86_64, arm64 |
| macOS 11 or newer | Apple silicon, Intel |
| Windows 10 or newer | x86_64 (also runs on arm64 through emulation) |

Claude Code 2.1.139 or newer is required. Older versions fail to start the hooks when the plugin path contains a space. Git for Windows is not needed.

### Claude Code

```
/plugin marketplace add kunalmalvi/reflector
/plugin install reflector@reflector
```

Restart Claude Code, then run `/reflector selftest` to confirm everything works. To work from a local checkout instead, run `claude --plugin-dir /path/to/your/checkout`.

Saving a rule needs no tool call, because the rule is read from the reply.

### Codex

```bash
codex plugin marketplace add kunalmalvi/reflector
codex plugin add reflector@reflector
```

Start a new session, open `/hooks` and trust the Reflector hooks. Codex skips untrusted hooks without any message. Then type `/reflector doctor` as a prompt to confirm that the hooks are running, and `/reflector selftest codex` to check the full flow.

### Other harnesses

Get the repository (it contains the prebuilt program), then name the harness:

```bash
git clone https://github.com/kunalmalvi/reflector
reflector/dist/reflector harnesses          # what is on this machine
reflector/dist/reflector install gemini     # one harness, or: install all
```

On Windows, run `reflector\dist\reflector.exe` instead. Restart the harness afterwards.

`install` copies the program to `~/.reflector/bin` and adds its hooks or plugin to the harness's own configuration. Your settings are kept, and a shared settings file is backed up as `*.reflector-backup` before the first change. `reflector uninstall <harness>` removes only what was added. To update, pull and run `install` again.

### Upgrading from 0.x

Update the plugin and restart the agent. Settings, session files and project memory in the state directory are read as they are. Codex asks you to trust the hooks again because their commands changed. Node.js is no longer used, and the web console is gone.

## Commands

Claude Code: `/reflector <command>` (also `/reflector:reflector` if another plugin has a `reflector` command). Codex: type `/reflector <command>` or `$reflector <command>` as a prompt. From a terminal: `dist/reflector <command>` in the plugin directory. Run it from your project directory, or pass `--session <id>`: a command that changes a session only acts on the session of the current directory.

| Command | Description |
|---|---|
| `status` | Mode, counts, active and proposed rules, patterns being tracked (default) |
| `list [--all]` | Rules, with how often each was applied and recurred |
| `stats` | Counts per type, all patterns, rule effectiveness before and after each rule |
| `log [--limit N]` | Full mistake log |
| `add "<rule>"` | Add your own rule |
| `remove <rN\|all>` | Remove rules |
| `approve <rN\|all>` / `reject <rN>` | Decide on proposed rules and revisions (confirm mode) |
| `revise <rN> "<rule>"` | Replace a rule |
| `validate "<rule>"` | Check a rule without saving it |
| `dismiss <pN>` | Mark a pattern as a false positive |
| `mode auto\|confirm\|off` | `auto`: rules activate at once. `confirm`: you approve each rule, and each revision the agent writes. `off`: track only. |
| `enable` / `disable` | Same as `mode auto` / `mode off` |
| `threshold <N>` | Occurrences before a rule is requested (2–20) |
| `track <type> on\|off` | Stop or resume tracking one type |
| `type-threshold <type> <N\|default>` | Per-type threshold, e.g. `recall 2` |
| `preflight warn\|block\|off` | What to do before re-running a call that already failed identically |
| `report` | Session report: mistakes, failed-call rate, each rule's before/after and verdict, fixes learned, rules worth keeping |
| `export [--proven]` | Active rules as Markdown, to paste into `CLAUDE.md` or `AGENTS.md`. `--proven` keeps only rules that stopped their mistake. |
| `clear` | Delete this session's mistakes and rules |
| `memory [on\|off]` | List rules remembered for this project, or turn project memory on or off |
| `remember <rN>` | Keep a session rule for this project now |
| `forget <kN\|all>` | Delete remembered rules for this project |
| `config` / `doctor` | Show the settings / check the installation |
| `selftest [claude\|codex]` | Run a scripted session through the hooks in a temporary directory |
| `stale-guard on\|off` / `thrash <N\|off>` | Turn the stale-edit guard or the thrash breaker on or off |
| `sync-md [file] [--proven] [--memory] [--dry-run]` | Add rules to a managed block in `CLAUDE.md` or `AGENTS.md`. Existing lines, inside and outside the block, are kept. Only Markdown files inside the project can be written. |
| `import <file> [--memory]` | Validate and import rules from a Markdown or JSON file in the project |
| `verify` | Check the rules in `CLAUDE.md`, `AGENTS.md` and project memory. Exits 1 on invalid, contradicting or secret-bearing rules, so it works in CI. |
| `audit` | Show the project's sync state and guardrail settings |
| `packs` / `pack install <id\|detected> [--memory]` | List or install the bundled starter rules for the stacks found in the repository |
| `analytics` | Totals, rule effectiveness and failure hotspots across this project's sessions |

`mode` and `threshold` apply to the current session. Add `--global` to change the default instead.

## Project memory (opt-in)

Off by default. Turn it on with `/reflector memory on`, which is a global setting.

- **What is kept:** a rule is kept when it stopped a mistake it was written for. That means it came from a pattern seen at least twice, was in use afterwards, and the mistake didn't recur. Rules you add yourself are kept once they have been applied without the mistake recurring. `/reflector remember rN` keeps a rule right away.
- **Where:** `<state dir>/projects/<hash>.json`, one file per project. The project is the nearest directory containing `.git`. Only the rule text and counters are stored, never prompts or error output. Nothing is written into your repository.
- **Loading:** new sessions in the project start with these rules. Claude Code shows "loaded N rules remembered for this project". Subagents get them too.
- **Self-correcting:** a remembered rule is tracked like any other. If it fails in a session and isn't revised, it gets a strike, and after 2 strikes it is dropped. A revision updates the project copy. Rules not applied for `memory_ttl_days` (default 30) expire, and at most `memory_max` (20) are kept.
- **Control:** `/reflector memory` lists the rules with their use, recurrence and strike counts. `/reflector forget kN` (or `forget all`) deletes them. `/reflector remove rN` removes a remembered rule for the current session only.

Remembered rules are injected into every new session in the project. Review them with `/reflector memory` now and then. The same safety validation applies to them as to every rule.

## Configuration

Global defaults live in `config.json` in the state directory. Change them with the CLI (`mode … --global`, `threshold … --global`, `track …`) or edit the file:

```json
{
  "mode": "auto",
  "threshold": 3,
  "track": { "tool_usage": true, "reasoning": true, "code": true, "recall": true },
  "thresholds": { "recall": 2 },
  "reminders": true,
  "preflight": "warn",
  "stale_edit_guard": true,
  "thrash_threshold": 3,
  "max_rules": 12,
  "ttl_hours": 72,
  "memory": "off",
  "memory_max": 20,
  "memory_ttl_days": 30
}
```

| Environment variable | Effect |
|---|---|
| `REFLECTOR_MODE`, `REFLECTOR_THRESHOLD`, `REFLECTOR_MEMORY` | Override the config for every session (`REFLECTOR_MEMORY=project` or `off`) |
| `REFLECTOR_DATA_DIR` | State directory. Default: `$XDG_STATE_HOME/reflector` or `~/.local/state/reflector` (`%LOCALAPPDATA%\reflector` on Windows). Data from before 0.5.0 in a `reflector-ai-agent` directory is moved there automatically. |
| `REFLECTOR_SESSION_ID` | Session the CLI acts on. By default the CLI uses the latest session in the current directory. |
| `REFLECTOR_DEBUG=1` | Print hook errors to stderr. Hooks never block the agent. |

## Privacy and limits

- **Session-only unless you opt in.** State is one JSON file per conversation. `/clear` deletes it. Other exits keep it so `--resume` restores the rules. Files are pruned after `ttl_hours`. Nothing is sent anywhere.
- Mistake logs keep truncated prompt and error snippets. Obvious credentials are redacted before they are written: API keys, GitHub and Slack tokens, JWTs, PEM private keys, passwords in URLs, and values of variables such as `AWS_SECRET_ACCESS_KEY=` or `password:`. Files are created with mode `0600`.
- Unreadable session files are moved aside as `*.corrupt-<timestamp>` rather than overwritten. Files from older versions are migrated on load.
- Detection is deterministic pattern matching, so it misses corrections phrased without correction language. Use `reflector record` for those, and `dismiss` for false positives.
- An acknowledgement is only read from the opening of the reply (the first 240 characters), so "you're right that X is faster" later in an answer does not count. It still needs the threshold's worth of occurrences before a rule is requested.
- A retry counts as a fix only if no failure arrives for it. On Claude Code that is confirmed at the end of the turn or 4 calls later. On Codex, the success event confirms it right away.
- On Codex, shell output arrives without an exit code, so failures are recognised by error signatures. Output from read-only commands such as `grep` and `cat` is ignored unless it shows "command not found" or "no such file".
- Each hook starts the binary once, which takes about 5 ms on Linux.
- Pattern matching runs in time proportional to the input, and only the start and end of very large tool output are read.

## Repository layout

```
.claude-plugin/          Claude Code manifest and marketplace entry (also read by Codex)
.codex-plugin/           Codex manifest
hooks/hooks.json         Claude Code hooks
hooks/codex-hooks.json   Codex hooks
commands/reflector.md    /reflector slash command (Claude Code)
skills/reflector/        Skill instructions and references
dist/                    Launcher script and the prebuilt binaries, with checksums
src/                     The program (see .claude/CLAUDE.md for the modules)
tests/                   Rust tests; tests/e2e/ drives real Claude Code and Codex
scripts/                 smoke.py (runs the manifest hook commands), vendor.sh (updates dist/)
.github/workflows/ci.yml Tests on Linux, macOS and Windows, builds and checks the binaries
```

## Building from source

Needs Rust 1.89 or newer.

```bash
cargo test
cargo build --release      # target/release/reflector
python3 scripts/smoke.py   # runs the hook commands of both manifests
```

`dist/reflector` falls back to `target/release/reflector` when there is no prebuilt binary for your platform.

## Contributing

1. Fork the repository and create a feature branch.
2. Make your change. See [.claude/CLAUDE.md](.claude/CLAUDE.md) for the architecture and how to test hooks by hand.
3. Run `cargo fmt && cargo clippy --all-targets -- -D warnings && cargo test`.
4. Update the docs, then open a pull request.

## License

MIT. See [LICENSE](LICENSE).

Built by [Kunal Malvi](https://github.com/kunalmalvi).
