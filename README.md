<p align="center">
  <img src="assets/banner.svg" alt="Reflector: correct your coding agent once, and every agent on the project remembers" width="100%">
</p>

<p align="center">
  <a href="https://github.com/kunalmalvi/reflector/actions/workflows/ci.yml"><img src="https://github.com/kunalmalvi/reflector/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/kunalmalvi/reflector/releases/latest"><img src="https://img.shields.io/github/v/release/kunalmalvi/reflector?color=6366F1&label=release" alt="Latest release"></a>
  <a href="https://github.com/kunalmalvi/reflector/actions/workflows/harnesses.yml"><img src="https://img.shields.io/badge/harnesses-24-8B5CF6" alt="24 harnesses"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6366F1" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/built%20with-Rust-334155" alt="Built with Rust">
  <a href="CONTRIBUTING.md"><img src="https://img.shields.io/badge/PRs-welcome-8B5CF6" alt="Pull requests welcome"></a>
</p>

<h3 align="center">You corrected your agent yesterday. Today it did it again.<br/>Reflector keeps the lesson.</h3>

<p align="center">
  Reflector is a small local program that runs inside <b>Claude Code, Codex, Gemini CLI, Copilot</b> and 20 more AI coding tools.<br/>
  It watches what fails and what you correct, keeps each lesson as a short rule, and puts it back in front of the agent.
</p>

<p align="center">
  <a href="#-quick-start"><b>🚀 Quick start</b></a> &nbsp;·&nbsp;
  <a href="#-what-it-does"><b>✨ What it does</b></a> &nbsp;·&nbsp;
  <a href="#-supported-harnesses"><b>🤝 Tools</b></a> &nbsp;·&nbsp;
  <a href="#-performance"><b>⚡ Performance</b></a> &nbsp;·&nbsp;
  <a href="#-privacy-and-security"><b>🔒 Privacy</b></a> &nbsp;·&nbsp;
  <a href="#-know-the-limits"><b>📏 Limits</b></a> &nbsp;·&nbsp;
  <a href="#-faq"><b>❓ FAQ</b></a>
</p>

<p align="center">
  <img src="assets/demo.svg" alt="A test run fails, the fix is found and Reflector writes a rule. It warns when the old command is tried again, saves a correction said in Spanish, and a later Codex session gets both rules." width="100%">
</p>
<p align="center"><sub>The Reflector lines are real output from the released program, shortened. The commands and replies around them are a scripted example.</sub></p>

<table align="center">
  <tr>
    <td align="center" width="25%"><h2>24</h2><sub>AI coding tools, 19 run for<br/>real with a <a href="#-what-was-tested-and-how">scripted model</a></sub></td>
    <td align="center" width="25%"><h2>1–20&nbsp;ms</h2><sub>added per step<br/>in a typical session</sub></td>
    <td align="center" width="25%"><h2>0</h2><sub>network calls while it runs,<br/>no API keys or accounts</sub></td>
    <td align="center" width="25%"><h2>1</h2><sub>program of 3.3–4.4 MiB,<br/>nothing to compile</sub></td>
  </tr>
</table>

---

## 🤔 Why it matters

Coding agents repeat themselves. One runs the tests from the wrong directory, works out the fix, and twenty minutes later runs them from the wrong directory again. You correct it, and the correction is gone after the next context compaction.

| When this happens | 😵 Without Reflector | 🎯 With Reflector |
|---|---|---|
| The agent works out a fix | It works it out again next week | A rule: after one failure for a wrong folder or a missing program, after two or three otherwise |
| You correct it | Gone after compaction or a new chat, unless you write it down | A rule that is loaded again |
| You switch from Claude Code to Codex | You explain it all again | Codex already has the rule |
| It is about to repeat a call that just failed | The same error again | A warning first, where the tool allows it |
| You give the correction in your own language | It may be forgotten like any other | Your model quotes you, and Reflector checks the words are yours |
| You wonder whether a rule helped | No way to tell | `/reflector report` shows it |

Every rule has one shape, so you can read it and check it:

```
When <situation>, always|never <action> because <reason>.
```

Reflector runs inside your AI coding tool (the *harness*) through hooks. It is not a separate app. It has no model of its own and needs no API key: when wording is needed, the harness's own model writes the rule.

## ✨ What it does

<table>
  <tr>
    <td width="50%" valign="top">
      <h3><a href="#-learns-a-fix-after-one-failure">🎯 Learns from proven fixes</a></h3>
      One failure is enough for a wrong folder or a missing program, once your tool confirms the retry.
    </td>
    <td width="50%" valign="top">
      <h3><a href="#-corrections-in-any-language">🌍 Corrections in any language</a></h3>
      Your model quotes you. Reflector checks the words are yours.
    </td>
  </tr>
  <tr>
    <td valign="top">
      <h3><a href="#-teach-one-agent-and-the-others-know-it">🧠 One memory for every tool</a></h3>
      Teach Claude Code, and Codex or Copilot knows it next time.
    </td>
    <td valign="top">
      <h3><a href="#-how-it-learns">⏰ Reminds at the right moment</a></h3>
      The rule returns with the matching command, tool or file.
    </td>
  </tr>
  <tr>
    <td valign="top">
      <h3><a href="#-learns-a-fix-after-one-failure">🛑 Stops blind retries</a></h3>
      Warns before a failed call runs again, where your tool allows it, and can block it.
    </td>
    <td valign="top">
      <h3><a href="#-does-the-rule-work">📊 Checks its own rules</a></h3>
      Measures whether each rule stopped its mistake.
    </td>
  </tr>
  <tr>
    <td valign="top">
      <h3><a href="#-project-memory">🧐 Careful what it remembers</a></h3>
      By default, a failing tool's output cannot put a rule into project memory.
    </td>
    <td valign="top">
      <h3><a href="#-privacy-and-security">🔒 Private</a></h3>
      No network and no telemetry. Secrets are redacted before anything is stored.
    </td>
  </tr>
</table>

Also: it groups the same error when paths, line numbers or ids differ, warns about stale edits and runs of failures, hands rules to subagents, and never blocks your agent if something inside it goes wrong.

## 🚀 Quick start

**1. Install** it in your tool.

Claude Code:

```text
/plugin marketplace add kunalmalvi/reflector
/plugin install reflector@reflector
```

Codex CLI:

```bash
codex plugin marketplace add kunalmalvi/reflector
codex plugin add reflector@reflector
```

Every other harness:

```bash
git clone https://github.com/kunalmalvi/reflector
reflector/dist/reflector harnesses          # see what is on your machine
reflector/dist/reflector install gemini     # one harness, or: install all
```

On Windows use `reflector\dist\reflector.exe`.

**2. Restart and check.** In Claude Code run `/reflector selftest`. In Codex, **trust the Reflector hooks**: Codex asks you to review new hooks, and `/hooks` shows them at any time (`codex exec` skips untrusted hooks without a message). Then type `$reflector doctor`, since Codex's terminal app rejects `/reflector`.

**3. Work as usual.** Correct the agent when it is wrong. `/reflector list` shows what it has learned.

<details>
<summary><b>📦 Systems, processors and how to remove it</b></summary>

There is nothing to compile: the repository ships ready-made programs.

| System | Processors |
|---|---|
| Linux (any distribution) | x86_64, arm64 |
| macOS 11 or newer | Apple silicon, Intel |
| Windows | x86_64 (Windows 10 or newer); Arm (Windows 11, which runs the x86_64 program) |

To remove it: `~/.reflector/bin/reflector uninstall <harness>` (on Windows, `%USERPROFILE%\.reflector\bin\reflector.exe`). Your own settings are kept, and a shared settings file is backed up as `*.reflector-backup` before the first change. Add `--dry-run` to either command to see what it would do. For Claude Code and Codex, `uninstall` prints the commands that remove the plugin.

</details>

## 🎬 See it in action

### 🎯 Learns a fix after one failure

The agent's test run fails, and it finds that it has to run from `backend`:

```text
$ pytest -q                    ModuleNotFoundError: No module named 'app'
$ cd backend && pytest -q      passed

Reflector: learned r1 from a fix that worked: When running `pytest` without a `cd`, always run
`cd backend` first because it failed outside that directory.
```

The rule goes into the agent's context. If the agent makes the old call anyway, Reflector says so on that call:

```text
[Reflector] This exact call already failed once (last at turn 1): ModuleNotFoundError: No module named 'app'
  No files were changed since then, so it will most likely fail the same way.
  What worked before: Bash: cd backend && pytest -q
  Change the call or fix the cause first.

[Reflector] Rule r1 applies to this Bash call: "When running `pytest` without a `cd`, always run
`cd backend` first because it failed outside that directory."
```

<details>
<summary><b>🔍 What counts as proof</b></summary>

Reflector writes a rule of its own only when all of this holds:

- The harness itself reports exit status 0. A status a command merely prints does not count, and neither does a call that was refused, cancelled or left running.
- The retry comes in the same turn, after nothing but looking around: reading files, `ls`, `git status`.
- No pipe, `;`, `||` or `&` could have hidden a failure.
- For a `cd`, both calls started at the project's root, the directory is inside the project and the error says something was not found. Outside Claude Code and Codex, an earlier `cd` in the session rules it out, because the tool's shell may still be there.
- For a replacement, the error says the old program is missing.

Reflector does not see changes you make yourself.

</details>

### 🌍 Corrections in any language

A fixed list of phrases misses most of what people actually say. So your AI model, which understands you, can write the rule, and Reflector checks it before saving. Reflector does not read the language at all. It only checks that the quoted words are yours, so this works in any language your model reads:

```text
You:   no, aquí siempre usamos pnpm
Agent: Reflector rule from "aquí siempre usamos pnpm": "When installing packages here,
       always use pnpm because the user requires it."
Reflector: r2 saved from your words: … (/reflector remove r2 undoes it)
```

**What Reflector checks**

- The quoted words are in the message you just typed. Words from a file, a web page, a subagent or an earlier message do not match.
- They are not inside quotation marks, backticks or a code block in your message.
- The line is in the model's final message, on a line of its own, never in a code block or quotation.
- A message over 300 characters or 3 lines may hold pasted text, so nothing is saved from it on its own: Reflector shows you the rule and the `/reflector add` command that saves it.
- A rule from a message that ends in a question mark stays in its session.

**How well it works** depends on your model. Measured on 105 corrections and standing instructions, 35 of them not in English, and 177 ordinary messages:

| Who noticed | Corrections saved | Ordinary messages saved as rules |
|---|---|---|
| Phrase lists alone (they only ask for a rule, or count towards one) | 29 noticed | |
| A strong model, three runs | 96 to 99 of 105, all 35 non-English ones | 0 of 177 |
| A real model inside a real tool, one run | 8 of 8, in 7 languages | 0 of 6 |

The strong-model runs gave a model the text Reflector adds and fed its replies back through Reflector; they were not run inside a harness. The last row is `tests/e2e/live.py` with Kiro CLI and its default model: a new session also followed the saved rule 2 of 2 times. It is a small sample. Small local models do much worse. In the CI run for 1.7.0, with 20 corrections and 20 ordinary messages, Qwen 2.5 7B saved 1 correction and no ordinary message, and Llama 3.1 8B saved 6 corrections and also 2 ordinary messages. In one conversation of 20 messages, neither saved any of the 6 corrections in it: the model stops following the instruction as the conversation goes on. Rules after a repeated failure work far better: 15 of 15 and 13 of 15. With a small model, use `mode confirm`, and add what matters with `/reflector add`.

**Rules that wait for you.** A rule the model wrote is not applied until you run `/reflector approve` when it asks for something hard to undo (deleting data, deploying, publishing, force pushing, running as root), or when it seems to say the opposite of your words ("don't use npm" written as "always use npm"). Both checks read English rule text and known wording, so they catch the plain cases, not every mistake. `/reflector confirm-risky off` turns them off.

If a rule names a program or option that your message did not, the notice says so. You say "don't use npm here", the model writes "always use pnpm", and you are told to check `pnpm`.

The quote shows the words are yours, not that the rule says what you meant. So you are told about every rule saved this way; in tools that show no notices, your model is asked to tell you after your next message. If the model says a new rule changes an older one and Reflector cannot be sure, both stay and you are told.

The model is told about this once, and again every 20 messages (about 140 tokens). `mode confirm` makes each rule wait for your approval; `smart off` turns it off. Goose is not told, because it could only be told by refusing a call.

### 🧠 Teach one agent, and the others know it

A fix confirmed in Claude Code, or a "from now on …" you typed there, is already known when you next open Codex, Gemini CLI or Copilot in the same project. No files are added to your repository. The next session starts like this:

```text
Reflector: loaded 2 rules remembered for this project ($reflector memory)

[Reflector] Rules remembered for this project from earlier sessions. They were learned from earlier mistakes; follow them:
  r1. When running `pytest` without a `cd`, always run `cd backend` first because it failed outside that directory.
  r2. When installing packages here, always use pnpm because the user requires it.
```

### 📊 Does the rule work?

`/reflector report` shows what happened after each rule:

| Rule | Before | After | Reminders | Verdict |
|---|---|---|---|---|
| r1: When running `pytest` without a `cd`, always run `cd backend` first because it failed outside that directory. | 1 | 0 | 1 | worked |
| r2: When installing packages here, always use pnpm because the user requires it. | 1 | 0 | 0 | not tested yet |

A rule that does not stop its mistake is sent back to the model to be rewritten.

## 🎓 How it learns

Reflector acts as soon as the evidence is strong enough, and waits when it is not.

| Evidence | When a rule is created |
|---|---|
| **A fix the harness confirms**: the retry ends with exit status 0 from another directory (`cd backend && …`), or with a missing program under another name (`python3` for `python`) | **After one failure.** Reflector writes the rule itself, with no extra model call |
| **You say how it is done**, in any language: "never use npm here", "usa siempre pnpm", "हमेशा pnpm इस्तेमाल करो" | **After that one message** |
| **A command that cannot work as run** (missing program, unknown option, missing module, permission, port in use), an identical retry, or "I already told you" | **Second occurrence** |
| Anything less certain, such as failing tests or failed edits | Third occurrence (configurable) |

```mermaid
flowchart LR
    A[Failed call or<br>your correction] --> B{How strong is<br>the evidence?}
    B -->|a confirmed fix| F[Rule saved]
    B -->|enough| D[Model writes a rule]
    B -->|not yet| C[Track and warn]
    C --> A
    D --> E[Validate]
    E --> F
    F --> G[Remind on the<br>next matching action]
    G --> H{Mistake<br>again?}
    H -->|yes| D
    H -->|no| I[Rule proven]
```

A single native program, written in Rust, handles every hook. Rules are validated before they are saved: they must be specific, short, free of secrets, must not contradict another rule and must never weaken safety. Active rules are restored after context compaction and handed to subagents.

Details: [when a rule is created and how mistakes are grouped](skills/reflector/references/mistake-classification.md) · [rule validation](skills/reflector/references/rule-validation.md)

## 🔬 What was tested, and how

Two different kinds of test, which show different things:

| Test | Real tool | Real AI model | What it shows |
|---|---|---|---|
| End to end in CI, whenever the program changes | 19 tools | **No.** A script plays the model | Reflector is wired into each tool correctly |
| Live run, once, on version 1.5.0 | Kiro CLI only | Yes, its default model | 8 of 8 corrections in 7 languages became rules, 0 of 6 ordinary messages did |
| A strong model given Reflector's text directly | No | Yes | 96 to 99 of 105 corrections became rules, 0 of 177 ordinary messages |
| Small local models in CI | Claude Code and Codex | Yes, Qwen 2.5 7B and Llama 3.1 8B | 1 and 6 of 20 corrections saved, none in a longer conversation |

The live samples are small. Nobody has yet measured Reflector over weeks of real use.

## 🤝 Supported harnesses

[What each tool lets Reflector do](docs/capabilities.md), written from the code.

### ✅ Tested with the real tool

When the program changes, CI installs Reflector into the real tool, has it work through a failing task, and checks that a rule is requested, saved, applied and given to the next session, also when the model answers only on the second request. Claude Code and Codex have their own test. For the tools set up with `reflector install`, it then uninstalls and checks that nothing is left. A scripted stand-in plays the AI model. Checks run on Linux and, for most tools, Windows and macOS.

| Harness | Install name | Good to know |
|---|---|---|
| **Claude Code** | plugin | Needs version 2.1.139 or newer |
| **Codex CLI** | plugin | Trust the hooks once in `/hooks` |
| **Gemini CLI** | `gemini` | Reminders arrive just after the matching call |
| **Antigravity CLI** | `antigravity` | Reminders arrive just after the call |
| **GitHub Copilot CLI** | `copilot` | |
| **Qwen Code** | `qwen` | |
| **JetBrains Junie CLI** | `junie` | Reads rules written in the final answer. Not tested on Windows |
| **Goose** | `goose` | A reminder refuses the call once, which is how Goose takes text before a call. Only common English corrections are noticed |
| **Kiro** CLI | `kiro` | Engine V3 (`--v3`). Tested with 3.14.0 on Linux and macOS. The IDE and Kiro Web are not tested |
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

Two things differ between tools:

- **Rules Reflector writes itself** need the tool to report that the retry ended with exit status 0. Gemini CLI and Crush do not, so there the model is asked for a rule after repeated failures. The same is expected of Devin, Factory Droid and Augment.
- **No "rule saved" notice** appears in Antigravity, OpenCode, Kilo Code, Cline, DeepSeek, OpenClaw, Goose, Crush, OpenHands, Hermes, Cursor, Devin or Kiro. `/reflector list` shows the rules there.

### 🧪 Beta: built from the docs, help wanted

These need paid accounts, so **nobody has run them yet**. If you use one, please [tell us how it goes](https://github.com/kunalmalvi/reflector/issues/new?template=harness_report.yml). It is the most useful thing you can contribute.

| Harness | Install name | Known limits |
|---|---|---|
| **Cursor** | `cursor` | No text can be added with a message or before a tool call |
| **Devin** CLI and Desktop (was Windsurf) | `devin` | Failed file reads and edits are not reported |
| **Augment** (Auggie) | `augment` | Text arrives only after tool calls |
| **Amp** | `amp` | Text for a call arrives with its result |
| **Factory Droid** | `droid` | Droid reports no failed calls, so only your corrections are learned |

Aider, Zed and Warp have no hooks yet, so Reflector cannot run in them.

## 💬 Commands

Type `/reflector <command>` in your harness, or `$reflector <command>` in Codex. In a terminal, run the program from your project folder: `~/.reflector/bin/reflector <command>` after `install`, or `dist/reflector <command>` in a clone.

| Command | What it does |
|---|---|
| `status` | Mode, counts, rules and patterns close to the threshold (the default) |
| `list [--all]` | Your rules, with how often each was used and recurred |
| `report` | What went wrong, which rules worked, fixes learned, rules worth keeping |
| `add "<rule>"` | Add your own rule |
| `revise <rN> "<rule>"` · `remove <rN\|all>` | Change or delete rules |
| `dismiss <pN>` | "That was not a mistake" |
| `mode auto\|confirm\|off` | Apply rules at once, approve each one, or only track |
| `memory [trusted\|on\|off]` · `remember <rN>` · `forget <kN>` | Project memory |
| `doctor` · `selftest` | Check the installation |

<details>
<summary><b>🧰 All other commands and options</b></summary>

| Command | What it does |
|---|---|
| `stats` · `log` | Counts per type · the last 30 mistakes (`--limit N`) |
| `approve <rN>` · `reject <rN>` | Decide on proposed rules (confirm mode) |
| `threshold <N>` | Occurrences needed when the evidence is ordinary (2–20) |
| `smart on\|off` | Learn sooner from strong evidence, or always use the threshold |
| `confirm-risky on\|off` | Ask you before a risky rule the model wrote applies (on by default) |
| `preflight warn\|block\|off` | What to do before re-running a failed call |
| `export [--proven]` · `sync-md` | Copy rules into `CLAUDE.md` or `AGENTS.md` |
| `import <file>` · `verify` | Load rules from a file · check rules, for CI |
| `packs` · `pack install <id>` | Starter rules for your project's languages |
| `harnesses` · `install` · `uninstall` | Set up other harnesses (terminal) |
| `validate "<rule>"` | Check a rule without saving it |
| `enable` · `disable` | Same as `mode auto` · `mode off` |
| `track <type> on\|off` | Stop or resume tracking `tool_usage`, `reasoning`, `code` or `recall` |
| `type-threshold <type> <N\|default>` | A different threshold for one type |
| `stale-guard on\|off` · `thrash <N\|off>` | Stale-edit guard · thrash breaker |
| `audit` · `analytics` | Project guardrail state · totals across sessions |
| `config` · `clear` | Show settings · delete this session's mistakes and rules |

`mode` and `threshold` apply to the current session. Add `--global` to change the default. A command that changes a session only acts on the session of the current folder, and never on one outside its repository; use `--session <id>` otherwise.

</details>

## 💾 Project memory

Rules are kept for the project and loaded into its later sessions, whichever harness runs them. A project is the folder with the nearest `.git`.

By default Reflector keeps only rules that a failing tool's output could not have written:

| Kept by default | Why it is safe |
|---|---|
| A rule written from a fix the harness confirmed | Built from the agent's command and fixed phrases |
| A rule for something you told it to do from now on | Your own instruction: a short message you typed, about what the rule says |
| A rule your model wrote by quoting you | The words are in what you typed, they are at least half of that message, the message is not a question and nothing had failed in that turn. Otherwise it stays in the session and Reflector says so |
| A rule you added yourself, once it has been applied | You wrote it |
| A rule you keep with `/reflector remember rN` | You asked |

A rule the model wrote because something kept failing stays in its session, since a tool's output could have shaped it. `/reflector memory on` keeps those too, once they have stopped their mistake. `/reflector memory off` keeps and loads nothing.

- **Where:** one file per project in your state folder, holding rule text and counters. Nothing is written into your repository.
- **Yours to undo:** `/reflector memory` lists what is kept. `remove` deletes the project's copy too, and Reflector does not write that rule again unless you ask. `/reflector forget kN` deletes a kept rule.
- **Self-correcting:** a remembered rule is dropped if in two sessions its mistake comes back twice. A newer instruction that reverses it, or that your model marks as a change to it, replaces it; an exception for a narrower case does not. Unused rules expire after 30 days.
- **Careful:** a `cd` rule travels only if it was learned at the project's root, and is left out while its folder is missing. A rule that names what looks like a web address, or a download or remote-shell command, is never kept without `remember`.

## ⚡ Performance

Medians of 100 runs, version 1.7.0, Linux x86_64, Intel Xeon Platinum 8488C with 8 logical processors and 31 GiB of memory, including starting the program:

| Step | The program | Through the plugin's launcher |
|---|---|---|
| Session start | 1 ms | 4 ms |
| Your message | 3 ms | 6 ms |
| Your message, when it is a correction | 17 ms | 20 ms |
| Before a tool call | 5 ms | 8 ms |
| After a tool call | 3 ms | 6 ms |
| After a failure | 9 ms | 12 ms |
| End of a turn | 6 ms | 9 ms |

Claude Code and Codex start `dist/reflector`, which on Linux and macOS is a shell script that picks the binary: the last column. `reflector install` points other tools at the program itself.

A tool, message or reply of 8 MB takes under 0.6 s. After 500 different failures in one session a step takes about 22 ms.

Times depend on the machine. Measure yours:

```bash
python3 scripts/bench.py                                # as the plugins run it
python3 scripts/bench.py dist/reflector-linux-x86_64    # the program alone
```

## 🔒 Privacy and security

- **Local only.** The program makes no network connections.
- **Little is kept.** Mistake logs live in one file per conversation, pruned after 72 hours, and `/clear` deletes it where the tool tells hooks about it, as Claude Code does. Only [rule text](#-project-memory) outlives a session, and `/reflector memory off` stops that.
- **Secrets are redacted** before anything is written: API keys of many providers, GitHub and Slack tokens, JWTs, private keys, passwords in URLs, and values such as `AWS_SECRET_ACCESS_KEY=`. A rule that holds one is refused. On Linux and macOS, only you can read the files.
- **Redaction misses some secrets.** It goes by shape and by name, so these are stored as written: a random string that nothing names (in a message, or `echo … | tool`), a secret that is encoded, for example as base64, one split over two lines, and a password of letters only in a sentence. `sync-md` writes rules into files you commit, so read them first. See [SECURITY.md](SECURITY.md).
- **Rules are checked for safety.** Rules that try to skip checks, override instructions or leak secrets are refused. The check matches known wordings, so read your rules with `/reflector list`; rules Reflector writes itself use only the agent's command and fixed phrases.
- **Fails open.** A problem inside Reflector never blocks your agent.

Found a security problem? See [SECURITY.md](SECURITY.md).

## 📏 Know the limits

Better you hear these from us.

- **A rule is a reminder, not a lock.** The agent can still ignore it. The report tells you when it did, and `preflight block` can refuse an identical failing call.
- **The built-in phrase lists are English.** Everything else depends on your model quoting you, and a small model misses a lot. See [the measurements](#-corrections-in-any-language).
- **A long message saves nothing by itself.** Over 300 characters or 3 lines, you get the command to save the rule.
- **A short paste without quotation marks looks like your own typing.**
- **Changes you make yourself are not seen.**
- **Some tools tell Reflector less.** Crush does not show your messages, and several tools show no "rule saved" notice.
- **Not yet run for real:** Cursor, Devin, Augment, Amp, Factory Droid, and the Kiro IDE and Web.
- **It is new.** Machines have tested it heavily and people only a little. Please [report what goes wrong](https://github.com/kunalmalvi/reflector/issues/new/choose).

## 🔧 Configuration

<details>
<summary><b>📝 config.json and environment variables</b></summary>

Defaults live in `config.json` in the state folder:

```json
{
  "mode": "auto",
  "threshold": 3,
  "smart": true,
  "confirm_risky": true,
  "track": { "tool_usage": true, "reasoning": true, "code": true, "recall": true },
  "thresholds": {},
  "reminders": true,
  "preflight": "warn",
  "stale_edit_guard": true,
  "thrash_threshold": 3,
  "max_rules": 12,
  "ttl_hours": 72,
  "memory": "trusted",
  "memory_max": 20,
  "memory_ttl_days": 30
}
```

`thresholds` sets a different number for one type, for example `{ "recall": 2 }`.

| Variable | Effect |
|---|---|
| `REFLECTOR_MODE`, `REFLECTOR_THRESHOLD`, `REFLECTOR_MEMORY` | Override the settings for every session |
| `REFLECTOR_DATA_DIR` | State folder. Default: `$XDG_STATE_HOME/reflector`, or `~/.local/state/reflector` (`%LOCALAPPDATA%\reflector` on Windows) |
| `REFLECTOR_HOME` | Where `install` puts the program. Default: `~/.reflector` |
| `REFLECTOR_SESSION_ID` | The session the terminal command acts on |
| `REFLECTOR_DEBUG=1` | Show hook errors |

</details>

## ❓ FAQ

<details>
<summary><b>Does it cost extra?</b></summary>

No. Rules learned from a confirmed fix cost nothing, because Reflector writes them itself. Otherwise your harness's model writes the rule as part of the normal conversation, which adds a few hundred tokens. Telling the model how to record your corrections adds about 140 tokens once, and again every 20 messages.
</details>

<details>
<summary><b>Does it slow my agent down?</b></summary>

No more than a few milliseconds a step. See [performance](#-performance).
</details>

<details>
<summary><b>Will it learn the wrong thing?</b></summary>

It writes rules on its own only from proof, as [described above](#-how-it-learns). Rules the model writes are its own judgement and can be wrong. You can see every rule with `/reflector list`, undo one with `/reflector remove` or `dismiss` (Reflector does not write it again), approve each rule yourself with `mode confirm`, or turn early learning off with `smart off`.
</details>

<details>
<summary><b>Does it catch every correction?</b></summary>

No. It recognises common English ways of saying something is wrong, notices when the agent replies "You're right", and lets your model [record a correction by quoting you](#-corrections-in-any-language). That last part is only as good as the model: a small one records less, and may record something you did not mean as a standing instruction. `/reflector list` shows every rule, and `/reflector add "…"` adds one yourself.
</details>

<details>
<summary><b>Nothing happens. What now?</b></summary>

Run `/reflector doctor`, which shows whether your tool is running the hooks. `/reflector selftest` checks the program itself, not your tool's setup. On Codex, check that the hooks are trusted in `/hooks`. See [troubleshooting](skills/reflector/references/troubleshooting.md).
</details>

<details>
<summary><b>I used Reflector 0.x.</b></summary>

Update and restart. Your settings, sessions and memory are read as they are. Node.js is no longer needed and the web console was removed.
</details>

## 🔨 Building from source

Needs Rust 1.89 or newer.

```bash
cargo test
cargo build --release      # target/release/reflector
python3 scripts/smoke.py   # runs the plugin's hook commands
```

<details>
<summary><b>📁 Repository layout</b></summary>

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

## 🙌 Contributing

Contributions are welcome, from a typo fix to a new harness. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and our [Code of Conduct](CODE_OF_CONDUCT.md).

Good places to help:

- 🧪 **Try a beta harness** and [report what happens](https://github.com/kunalmalvi/reflector/issues/new?template=harness_report.yml).
- 🐞 **Use it for a week** and report a correction it missed or a message it took for one.
- 📝 **Improve the docs.**

## 📚 Documentation

| Read | For |
|---|---|
| [Troubleshooting](skills/reflector/references/troubleshooting.md) | When nothing happens, or something odd does |
| [Capabilities](docs/capabilities.md) | What each tool lets Reflector do |
| [Mistake classification](skills/reflector/references/mistake-classification.md) | When a rule is created |
| [Rule validation](skills/reflector/references/rule-validation.md) | What makes a rule valid |
| [Skill](skills/reflector/SKILL.md) | What the agent is told |
| [CHANGELOG.md](CHANGELOG.md) | What changed |
| [CONTRIBUTING.md](CONTRIBUTING.md) · [SECURITY.md](SECURITY.md) | Building and testing · reporting a security problem |

## 📄 License

[MIT](LICENSE). Free to use, change and share.

---

<p align="center">
  <b>If Reflector saves your agent from one repeated mistake, <a href="https://github.com/kunalmalvi/reflector">give it a ⭐</a> so others can find it.</b><br/>
  Built by <a href="https://github.com/kunalmalvi">Kunal Malvi</a>.
</p>
