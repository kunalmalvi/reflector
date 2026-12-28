<p align="center">
  <img src="assets/banner.svg" alt="Reflector: your coding agent learns from its own mistakes" width="100%">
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
  <b><a href="#supported-harnesses">Harnesses</a></b> ·
  <b><a href="#how-it-works">How it works</a></b> ·
  <b><a href="#commands">Commands</a></b> ·
  <b><a href="#privacy-and-security">Privacy</a></b> ·
  <b><a href="#faq">FAQ</a></b> ·
  <b><a href="CONTRIBUTING.md">Contribute</a></b>
</p>

---

## Your agent keeps making the same mistake

It runs the tests from the wrong folder. It fails. It tries again the same way. You tell it to stop. Ten minutes later it does it again.

**Reflector watches for that.** When the same mistake happens **3 times**, it asks the agent to write one specific rule, checks the rule, and puts it back in front of the agent right before the next time it matters.

```
When <situation>, always|never <action> because <reason>.
```

Reflector is **not a separate app**. It is a small plugin that your AI coding tool (the *harness*) runs through its hooks. The harness's own model writes the rules, so there is nothing extra to pay for and no API key.

## See it in action

Three failed test runs, then this is what the agent receives:

```text
[Reflector] Repeated mistake: pattern p1 (code/import_error) happened 3 times this session.
  - turn 1 (x3): Bash import error in `pytest`: ModuleNotFoundError: No module named 'app'
      call: Bash: pytest -q
Work out the root cause, then write ONE rule that would have prevented every occurrence:
  When <specific situation>, always|never <concrete action> because <brief reason>.
```

The agent answers with a rule, and Reflector saves it:

```text
Reflector: r1 active: When running `pytest` here, always run it from the backend directory
because imports fail at the root.
```

Later, `/reflector report` shows whether it worked:

| Rule | Before | After | Reminders | Verdict |
|---|---|---|---|---|
| r1: When running `pytest` here, always run it from the backend directory because imports fail at the root. | 3 | 0 | 1 | worked |

And it remembers what fixed it: `pytest -q` failed, `cd backend && pytest -q` worked.

## What you get

| Feature | What it does for you |
|---|---|
| 🎯 **Catches repeated failures** | Failed commands, failing builds and tests, and bad edits, grouped when the same error comes back. |
| 🗣️ **Hears your corrections** | "No, that's wrong", "I already told you", "it is still broken". |
| ⚠️ **Warns before the third strike** | And flags a blind re-run of the exact call that just failed. |
| 🔁 **Reminds at the right moment** | The rule comes back just before the next matching command or file edit. |
| 📈 **Checks its own work** | Counts whether each rule stopped the mistake, and asks for a better one if not. |
| 🧠 **Remembers, if you want** | Optional [project memory](#project-memory) carries proven rules into new sessions. |
| 🔒 **Stays on your machine** | No network, no telemetry, no account. Secrets are redacted before anything is stored. |
| 🛟 **Never gets in the way** | If Reflector itself has a problem, your agent keeps working. |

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

## How it works

```mermaid
flowchart LR
    A[Tool call fails<br>or you correct the agent] --> B{Same mistake<br>seen before?}
    B -->|2nd time| C[Early warning]
    B -->|3rd time| D[Ask the agent<br>for one rule]
    D --> E[Check the rule]
    E --> F[Save it]
    F --> G[Remind before the<br>next matching call]
    G --> H{Did it<br>happen again?}
    H -->|yes| I[Ask for a better rule]
    I --> E
    H -->|no| J[Rule worked]
```

| Stage | What happens |
|---|---|
| **Detect** | Failed tool calls, failing builds and tests, and corrections in your messages. Interrupts, permission denials and friendly messages ("no worries") are ignored. |
| **Group** | Two failures are the same mistake when the tool, command and error match, even if paths, line numbers and ids differ. Corrections group by topic. |
| **Learn the fix** | When a retry succeeds, Reflector records what changed, including the steps in between. |
| **Request** | At the threshold the agent sees every occurrence, what worked, and a draft rule when the evidence supports one. |
| **Validate** | A rule must be specific, short, safe and not contradict another. Rules that would weaken safety are refused. |
| **Apply** | Rules are restored after compaction, handed to subagents, and shown again before a matching command, tool, file type or path. |
| **Measure** | Recurrences are counted. After two, the agent is asked to revise the rule. |

Also included:

- **Stale-edit guard:** after an edit fails, editing that file again without reading it first is flagged.
- **Thrash breaker:** 3 failures in a row ask the agent to change strategy.
- **Preflight:** a call that already failed the same way is warned about before it runs, and can be blocked.

Details: [mistake classification](skills/reflector/references/mistake-classification.md) · [rule validation](skills/reflector/references/rule-validation.md)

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
| `threshold <N>` | How many times before a rule is requested (2–20) |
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

No. Your harness's model writes the rules as part of the normal conversation. A rule request adds a few hundred tokens when a mistake repeats.
</details>

<details>
<summary><b>Does it slow my agent down?</b></summary>

Each hook starts a small program that takes about 5 ms on Linux.
</details>

<details>
<summary><b>Will it learn the wrong thing?</b></summary>

It only asks for a rule after the same mistake repeats, you can see every rule with `/reflector list`, and `/reflector remove` or `dismiss` undoes it. Use `mode confirm` to approve each rule yourself.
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
