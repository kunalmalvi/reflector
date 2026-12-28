<p align="center">
  <img src="assets/banner.svg" alt="Reflector: self-learning guardrails for AI coding agents" width="100%">
</p>

<p align="center">
  <a href="https://github.com/kunalmalvi/reflector/releases/latest"><img src="https://img.shields.io/github/v/release/kunalmalvi/reflector?color=6366F1&label=release" alt="Latest release"></a>
  <a href="https://github.com/kunalmalvi/reflector/actions/workflows/ci.yml"><img src="https://github.com/kunalmalvi/reflector/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/kunalmalvi/reflector/actions/workflows/harnesses.yml"><img src="https://img.shields.io/badge/harnesses-24-8B5CF6" alt="24 harnesses"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-22C55E" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/built%20with-Rust-orange" alt="Built with Rust">
</p>

<p align="center">
  <b><a href="#quick-start">Quick start</a></b> ·
  <b><a href="#how-it-learns">How it learns</a></b> ·
  <b><a href="#supported-harnesses">Harnesses</a></b> ·
  <b><a href="#commands">Commands</a></b> ·
  <b><a href="#privacy-and-security">Privacy</a></b> ·
  <b><a href="#faq">FAQ</a></b> ·
  <b><a href="CONTRIBUTING.md">Contribute</a></b>
</p>

---

## Why Reflector

Coding agents repeat themselves. One runs the tests from the wrong directory, works out the fix, and twenty minutes later runs them from the wrong directory again. You correct it, and the correction is gone after the next context compaction.

Reflector closes that loop. It runs inside your AI coding tool (the *harness*) through hooks, watches what fails and what you correct, keeps what it learns as short, checkable rules, and puts the right rule in front of the agent before the next matching action.

```
When <situation>, always|never <action> because <reason>.
```

It is not a separate app. It has no model of its own and needs no API key: when wording is needed, the harness's own model writes the rule.

## How it learns

Reflector acts as soon as the evidence is strong enough, and waits when it is not.

| Evidence | When a rule is created |
|---|---|
| **A fix that worked** with no file changed: the same command from another directory, or another program in place of a missing one | **After one failure.** Reflector writes the rule itself, with no extra model call |
| **You say how it is done**: "never use npm here", "from now on …" | **After that one message** |
| **A command that cannot work as run** (missing program, unknown option, missing module, permission, port in use), an identical retry, or "I already told you" | **Second occurrence** |
| Anything less certain, such as failing tests or failed edits | Third occurrence (configurable) |

It is conservative about what counts as proof. A retry after you or the agent changed a file proves nothing about the command, and neither does narrowing a test run, so neither creates a rule.

## See it in action

The agent's test run fails, and it finds that it has to run from `backend`:

```text
$ pytest -q                    ModuleNotFoundError: No module named 'app'
$ cd backend && pytest -q      passed
```

At the end of the turn Reflector reports:

```text
Reflector: learned r1 from a fix that worked: When running `pytest`, always run it from the
`backend` directory because it failed with "ModuleNotFoundError: No module named 'app'".
```

The next time the agent is about to repeat the mistake, it is told before the command runs:

```text
[Reflector] This exact call already failed once (last at turn 1): ModuleNotFoundError: No module named 'app'
  No files were changed since then, so it will most likely fail the same way.
  What worked before: Bash: cd backend && pytest -q

[Reflector] Rule r1 applies to this Bash call: "When running `pytest`, always run it from the `backend` directory ..."
```

And `/reflector report` shows whether each rule worked:

| Rule | Before | After | Reminders | Verdict |
|---|---|---|---|---|
| r1: When running `pytest`, always run it from the `backend` directory ... | 1 | 0 | 1 | worked |

## Capabilities

| Capability | What it does |
|---|---|
| **Failure detection** | Failed commands, builds, tests and edits, grouped when the same error returns even if paths, line numbers or ids differ |
| **Correction detection** | "That's wrong", "I already told you", "it is still broken", "use tabs, like the rest of the file" |
| **Evidence-based learning** | One, two or three occurrences, depending on how certain the lesson is |
| **Timely reminders** | The rule returns right before the next matching command, tool, file type or path |
| **Guardrails** | Warns about blind retries, stale edits and runs of failures; can block an identical retry |
| **Self-correction** | Measures whether each rule stopped its mistake and asks for a better one if not |
| **Memory** | Optional [project memory](#project-memory) carries proven rules into new sessions |
| **Privacy** | No network, no telemetry, no account. Secrets are redacted before anything is stored |
| **Fail-open** | A problem inside Reflector never blocks your agent |

## Quick start

### Claude Code

```text
/plugin marketplace add kunalmalvi/reflector
/plugin install reflector@reflector
```

Restart Claude Code, then run `/reflector selftest`.

### Codex CLI

```bash
codex plugin marketplace add kunalmalvi/reflector
codex plugin add reflector@reflector
```

Start a session, open `/hooks`, and **trust the Reflector hooks** (Codex skips untrusted hooks without any message). Then type `/reflector doctor`.

### Every other harness

```bash
git clone https://github.com/kunalmalvi/reflector
reflector/dist/reflector harnesses          # see what is on your machine
reflector/dist/reflector install gemini     # one harness, or: install all
```

On Windows use `reflector\dist\reflector.exe`. Restart your harness afterwards.

There is **nothing to compile**: the repository ships ready-made programs.

| System | Processors |
|---|---|
| Linux (any distribution) | x86_64, arm64 |
| macOS 11 or newer | Apple silicon, Intel |
| Windows 10 or newer | x86_64 (arm64 through emulation) |

**Removing it** is just as easy: `reflector uninstall <harness>`. Your own settings are kept, and a shared settings file is backed up as `*.reflector-backup` before the first change.

## Supported harnesses

### Tested with the real tool

Every change is checked in CI: Reflector is installed, the real tool works through a failing task, and we confirm that a rule is requested, saved and applied, then uninstalled. A scripted stand-in plays the AI model. Checks run on Linux and, for most tools, Windows. macOS is checked for new major versions.

| Harness | Install name | Good to know |
|---|---|---|
| **Claude Code** | plugin | Needs version 2.1.139 or newer |
| **Codex CLI** | plugin | Trust the hooks once in `/hooks` |
| **Gemini CLI** | `gemini` | Reminders arrive just after the matching call |
| **Antigravity CLI** | `antigravity` | Reminders arrive just after the call; no "rule saved" notice |
| **GitHub Copilot CLI** | `copilot` | |
| **Qwen Code** | `qwen` | |
| **JetBrains Junie CLI** | `junie` | Reads rules written in the final answer. Not tested on Windows |
| **Goose** | `goose` | A reminder refuses the call once, which is Goose's only way to pass text |
| **Crush** | `crush` | Cannot see your messages, so no corrections are learned |
| **OpenCode** 1 and 2 | `opencode` | |
| **Kilo Code** | `kilo` | |
| **Pi** | `pi` | |
| **OpenClaw** | `openclaw` | After a shell command, a missing rule is requested with your next message |
| **Cline CLI** | `cline` | |
| **DeepSeek Harness** | `deepseek` | |
| **Grok Build** | `grok` | Rules arrive with tool results. Tested on Linux |
| **OpenHands** | `openhands` | A reminder refuses the call once. Tested on Linux |
| **Hermes Agent** | `hermes` | Approve the hooks when asked. Tested on Linux |

### Beta: built from the docs, help wanted

These need paid accounts, so **nobody has run them yet**. If you use one, please [tell us how it goes](https://github.com/kunalmalvi/reflector/issues/new?template=harness_report.yml). It is the most useful thing you can contribute.

| Harness | Install name | Known limits |
|---|---|---|
| **Cursor** | `cursor` | No text can be added with a message or before a tool call |
| **Devin** CLI and Desktop (was Windsurf) | `devin` | Failed file reads and edits are not reported |
| **Kiro** | `kiro` | CLI engine V3. The IDE reads hooks only from the project folder |
| **Augment** (Auggie) | `augment` | Text arrives only after tool calls |
| **Amp** | `amp` | Text for a call arrives with its result |
| **Factory Droid** | `droid` | Droid reports no failed calls, so only your corrections are learned |

Aider, Zed and Warp have no hooks yet, so Reflector cannot run in them.

## Architecture

```mermaid
flowchart LR
    A[Failed call or<br>your correction] --> B{How strong is<br>the evidence?}
    B -->|a fix that worked| F[Rule saved]
    B -->|enough| D[Model writes a rule]
    B -->|not yet| C[Track and warn]
    C --> A
    D --> E[Validate]
    E --> F
    F --> G[Remind before the<br>next matching action]
    G --> H{Mistake<br>again?}
    H -->|yes| D
    H -->|no| I[Rule proven]
```

A single native program, written in Rust, handles every hook. Rules are validated before they are saved: they must be specific, short, free of secrets, must not contradict another rule and must never weaken safety. Active rules are restored after context compaction and handed to subagents.

Details: [when a rule is created and how mistakes are grouped](skills/reflector/references/mistake-classification.md) · [rule validation](skills/reflector/references/rule-validation.md)

## Commands

Type `/reflector <command>` in your harness (Codex also accepts `$reflector`). In a terminal, run the program from your project folder: `~/.reflector/bin/reflector <command>` after `install`, or `dist/reflector <command>` in a clone.

| Command | What it does |
|---|---|
| `status` | Mode, counts, rules and patterns close to the threshold (the default) |
| `list [--all]` | Your rules, with how often each was used and recurred |
| `report` | What went wrong, which rules worked, fixes learned, rules worth keeping |
| `stats` · `log` | Counts per type · the full mistake log |
| `add "<rule>"` | Add your own rule |
| `revise <rN> "<rule>"` · `remove <rN\|all>` | Change or delete rules |
| `dismiss <pN>` | "That was not a mistake" |
| `mode auto\|confirm\|off` | Apply rules at once, approve each one, or only track |
| `approve <rN>` · `reject <rN>` | Decide on proposed rules (confirm mode) |
| `threshold <N>` | Occurrences needed when the evidence is ordinary (2–20) |
| `smart on\|off` | Learn sooner from strong evidence, or always use the threshold |
| `preflight warn\|block\|off` | What to do before re-running a failed call |
| `export [--proven]` · `sync-md` | Copy rules into `CLAUDE.md` or `AGENTS.md` |
| `import <file>` · `verify` | Load rules from a file · check rules, for CI |
| `packs` · `pack install <id>` | Starter rules for your project's languages |
| `memory [on\|off]` · `remember <rN>` · `forget <kN>` | Project memory |
| `doctor` · `selftest` | Check the installation |
| `harnesses` · `install` · `uninstall` | Set up other harnesses (terminal) |

<details>
<summary><b>More commands and options</b></summary>

| Command | What it does |
|---|---|
| `validate "<rule>"` | Check a rule without saving it |
| `enable` · `disable` | Same as `mode auto` · `mode off` |
| `track <type> on\|off` | Stop or resume tracking `tool_usage`, `reasoning`, `code` or `recall` |
| `type-threshold <type> <N\|default>` | A different threshold for one type |
| `stale-guard on\|off` · `thrash <N\|off>` | Stale-edit guard · thrash breaker |
| `audit` · `analytics` | Project guardrail state · totals across sessions |
| `config` · `clear` | Show settings · delete this session's mistakes and rules |

`mode` and `threshold` apply to the current session. Add `--global` to change the default. A command that changes a session only acts on the session of the current folder; use `--session <id>` otherwise.

</details>

## Project memory

Off by default. Turn it on with `/reflector memory on`.

- **What is kept:** only rules that proved themselves (they stopped their mistake), or rules you keep with `/reflector remember rN`.
- **Where:** one file per project in your state folder. Only rule text and counters. Nothing is written into your repository.
- **Self-correcting:** a remembered rule that fails twice without being revised is dropped, and unused rules expire after 30 days.
- **In control:** `/reflector memory` lists them, `/reflector forget kN` deletes them.

## Configuration

<details>
<summary><b>config.json and environment variables</b></summary>

Defaults live in `config.json` in the state folder:

```json
{
  "mode": "auto",
  "threshold": 3,
  "smart": true,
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

| Variable | Effect |
|---|---|
| `REFLECTOR_MODE`, `REFLECTOR_THRESHOLD`, `REFLECTOR_MEMORY` | Override the settings for every session |
| `REFLECTOR_DATA_DIR` | State folder. Default: `~/.local/state/reflector` (`%LOCALAPPDATA%\reflector` on Windows) |
| `REFLECTOR_HOME` | Where `install` puts the program. Default: `~/.reflector` |
| `REFLECTOR_SESSION_ID` | The session the terminal command acts on |
| `REFLECTOR_DEBUG=1` | Show hook errors |

</details>

## Privacy and security

- **Local only.** The program makes no network connections.
- **Session-only unless you opt in.** One file per conversation, deleted on `/clear`, pruned after 72 hours.
- **Secrets are redacted** before anything is written: API keys, GitHub and Slack tokens, JWTs, private keys, passwords in URLs, and values such as `AWS_SECRET_ACCESS_KEY=`. On Linux and macOS, only you can read the files.
- **Rules cannot weaken safety.** Rules that try to skip checks, override instructions or leak secrets are refused.
- **Fails open.** A problem inside Reflector never blocks your agent.

Found a security problem? See [SECURITY.md](SECURITY.md).

## FAQ

<details>
<summary><b>Does it cost extra?</b></summary>

No. Rules learned from a fix cost nothing, because Reflector writes them itself. Otherwise your harness's model writes the rule as part of the normal conversation, which adds a few hundred tokens.
</details>

<details>
<summary><b>Does it slow my agent down?</b></summary>

Each hook starts a small program that takes about 5 ms on Linux.
</details>

<details>
<summary><b>Will it learn the wrong thing?</b></summary>

It creates rules on its own only from proof: a retry that worked with no file changed. You can see every rule with `/reflector list`, undo one with `/reflector remove` or `dismiss`, approve each rule yourself with `mode confirm`, or turn early learning off with `smart off`.
</details>

<details>
<summary><b>Does it catch every correction?</b></summary>

No. It recognises common ways of saying something is wrong, and also notices when the agent replies "You're right". Some phrasings slip through. Use `reflector record` to log one yourself.
</details>

<details>
<summary><b>Nothing happens. What now?</b></summary>

Run `/reflector doctor`, then `/reflector selftest`. On Codex, check that the hooks are trusted in `/hooks`. See [troubleshooting](skills/reflector/references/troubleshooting.md).
</details>

<details>
<summary><b>I used Reflector 0.x.</b></summary>

Update and restart. Your settings, sessions and memory are read as they are. Node.js is no longer needed and the web console was removed.
</details>

## Building from source

Needs Rust 1.89 or newer.

```bash
cargo test
cargo build --release      # target/release/reflector
python3 scripts/smoke.py   # runs the plugin's hook commands
```

<details>
<summary><b>Repository layout</b></summary>

```
src/                     The program (see .claude/CLAUDE.md for each module)
plugins/                 Plugins written by `reflector install` for some harnesses
hooks/  commands/        Claude Code and Codex hooks and the /reflector command
skills/reflector/        Skill instructions and references
.claude-plugin/          Claude Code manifest and marketplace
.codex-plugin/           Codex manifest
dist/                    Ready-made programs with checksums
tests/                   Rust tests; tests/e2e/ drives the real harnesses
scripts/                 smoke.py and vendor.sh
.github/                 CI workflows and templates
```

</details>

## Contributing

Contributions are welcome, from a typo fix to a new harness. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and our [Code of Conduct](CODE_OF_CONDUCT.md).

The easiest way to help: **try a beta harness** and [report what happens](https://github.com/kunalmalvi/reflector/issues/new?template=harness_report.yml).

## License

[MIT](LICENSE). Free to use, change and share.

<p align="center">
  Built by <a href="https://github.com/kunalmalvi">Kunal Malvi</a>. If Reflector saves you from one repeated mistake, a ⭐ helps others find it.
</p>
