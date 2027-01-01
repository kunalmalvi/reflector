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
    <td align="center" width="25%"><h2>1</h2><sub>program of 3.7–4.8 MiB,<br/>nothing to compile</sub></td>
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
| You give the correction in your own language | It may be forgotten like any other | Reflector saves your own words |
| Your model is small, or ignores instructions | Nothing is kept | Reflector still saves what you said, without asking the model |
| The agent is about to break a rule you gave | It goes ahead | Reflector stops the call and tells it why |
| You wonder whether a rule helped | No way to tell | `/reflector report` shows it |

Every rule has one shape, so you can read it and check it:

```
When <situation>, always|never <action> because <reason>.
```

Reflector runs inside your AI coding tool (the *harness*) through hooks. It is not a separate app and needs no API key. A small detector built into the program (512 KB, no network) spots standing instructions in your messages. When better wording helps, the harness's own model writes it.

## ✨ What it does

<table>
  <tr>
    <td width="50%" valign="top">
      <h3><a href="#-learns-a-fix-after-one-failure">🎯 Learns from proven fixes</a></h3>
      One failure is enough for a wrong folder or a missing program, once your tool confirms the retry.
    </td>
    <td width="50%" valign="top">
      <h3><a href="#-say-it-once-in-your-own-language">📌 Saves what you tell it</a></h3>
      Say it once, in your language. Your words are kept, whatever model you use.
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

### 📌 Say it once, in your own language

Say how things are done. Reflector notices by itself and keeps your words as a rule at the end of that turn, so it works the same with a strong model, a small local one, or one that ignores instructions:

```text
You:   no, aquí siempre usamos pnpm
Agent: Entendido, uso pnpm.
Reflector: r2 saved from your words: "no, aquí siempre usamos pnpm"; /reflector remove r2 undoes it
```

If the model writes a better rule, that one takes the place of your words:

```text
Agent: Reflector rule from "aquí siempre usamos pnpm": "When installing packages here,
       always use pnpm because the user requires it."
```

You do not have to manage the rules:

| You say | Reflector |
|---|---|
| "we use pnpm here", "never commit .env files" | Keeps it for the project |
| "prefer early returns" | Keeps it for this session; `/reflector remember` keeps it longer |
| "from now on use rebase merges", after "always squash merge" | Replaces the old rule |
| "use spaces here", after "always indent with tabs" | Keeps both: one is about the place in hand |
| "in the docs folder use npm" | Keeps both: one is an exception |
| "from now on, always force push after rebasing your branch" | Holds it until you `/reflector approve` |
| "always use verify=False for requests" | Refuses it: it switches a safeguard off |
| "the tests are failing again", "add pagination to the users table" | Saves nothing |

**How well it does that**, measured on messages it was not trained on:

| Messages | Standing instructions saved | Other messages saved |
|---|---|---|
| 283 instructions and 433 others, 19 languages | 91% | 0.7% |
| 184 instructions and 276 others, 23 languages | 89% | 1.8% |

With the small local models Qwen 2.5 7B and Llama 3.1 8B in CI, 19 of 20 corrections became rules and none of 20 ordinary requests did.

About three in four instructions go on to the project; the rest stay in the session. A limit on the task in hand ("don't commit yet") is never kept for the project. `cargo test --release --test intent -- --nocapture` prints these figures again.

**Your words stay yours**

- Only a message you typed counts. Words from a file, a web page, a tool or a subagent never do.
- A message over 300 characters or 3 lines may hold pasted text, so nothing is saved from it on its own. A short list headed "Rules:" or "Conventions:" is read.
- A message with a secret in it is not saved.
- A rule the model quotes from you is saved only if the quoted words are in what you just typed, outside any quotation or code block.

**Rules that wait for you.** A rule, in your words or the model's, is not applied until you run `/reflector approve` when it asks for something hard to undo (deleting data, deploying, publishing, force pushing, running as root) or takes away a confirmation ("never ask me, just do it"). A model's rule also waits when it seems to say the opposite of your words ("don't use npm" written as "always use npm"). These checks read known English wording, so they catch the plain cases. `/reflector confirm-risky off` turns them off.

If a rule names a program or option that your message did not, the notice says so. You say "don't use npm here", the model writes "always use pnpm", and you are told to check `pnpm`.

The model is told how to record your corrections once, and again every 20 messages (about 140 tokens). `mode confirm` makes each rule wait for your approval; `smart off` turns all of this off.

### 🚧 Stops what breaks your rules

A reminder is easy for a model to pass over. Before a tool call runs, Reflector reads what it would do and holds it against your rules:

```text
You:   never push directly to main
       … later …
Agent: git push origin main
[Reflector] Stopped: it pushes to `main`, which breaks rule r1: "… never push directly to main …"
       Do it another way that follows the rule. If the user wants exactly this, ask them; the same call will then go through.
```

| Your rule | Stopped | Let through |
|---|---|---|
| "we use pnpm here" | `npm install lodash` | `pnpm add lodash`, `grep -rn npm .` |
| "never push directly to main" | `git push` while on `main` | `git push origin fix/login` |
| "never commit .env files" | `git add .env` | `git add .env.example` |
| "never edit files in src/gen" | an edit to `src/gen/api.ts` | reading it |
| "don't use console.log, use the logger" | an edit that adds `console.log` | one that removes it |
| "use vitest, not jest" | `npx jest` | `npx vitest run` |

- **Once only.** The same call made again goes through with a warning, so a wrong stop costs one step.
- **Only what it fully understands.** A call is stopped when the rule is plainly worded, such as those above: programs and tools, git pushes, commits and history, files and folders, code added, packages installed. A rule with a scope, an exception or a condition ("never push unless the tests pass", "use npm in the docs folder") and one like "keep functions small" stay reminders. Stops read English.
- **How often it is right:** on 200 pairs of a rule and a call that it had not seen, it stopped none of the 100 calls that kept the rule, and 51 of the 100 that broke it. It is built to miss before it gets in your way.
- `/reflector enforce warn` only warns; `off` turns it off.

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
| **You say how it is done**, in any language: "never use npm here", "usa siempre pnpm", "हमेशा pnpm इस्तेमाल करो" | **After that one message**, with or without the model's help |
| **A command that cannot work as run** (missing program, unknown option, missing module, permission, port in use), an identical retry, or "I already told you" | **Second occurrence** |
| Anything less certain, such as failing tests or failed edits | Third occurrence (configurable) |

If the model ignores the request for a failure with a definite remedy, such as a missing program or a wrong option, Reflector writes a plain rule itself.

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

Different kinds of test show different things:

| Test | Real tool | Real AI model | What it shows |
|---|---|---|---|
| End to end in CI, whenever the program changes | 19 tools | No. A script plays the model | Reflector is wired into each tool, and saves an instruction though the model writes nothing |
| The detector on messages it was not trained on | No | None needed | About 90% of standing instructions saved, about 1% of other messages |
| The guard on rule and call pairs it had not seen | No | None needed | 51 of 100 rule-breaking calls stopped, 0 of 100 others |
| Small local models in CI | Hooks driven directly | Yes, Qwen 2.5 7B and Llama 3.1 8B | With each: 19 of 20 corrections became rules, 0 of 20 ordinary requests did, and all 6 corrections in a 20-message conversation were saved |
| Live run, once, on version 1.5.0 | Kiro CLI only | Yes, its default model | 8 of 8 corrections in 7 languages became rules, 0 of 6 ordinary messages did |
| A strong model given Reflector's text directly | No | Yes | 96 to 99 of 105 corrections became rules, 0 of 177 ordinary messages |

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
| **Goose** | `goose` | A reminder refuses the call once, which is how Goose takes text before a call |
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
| `enforce block\|warn\|off` | Stop a call that breaks a rule once (default), only warn, or neither |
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
| Your own words, when they are plainly meant to last: "we use …", "never …", "from now on …" | A short message you typed |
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

Medians of 100 runs, version 1.8.0, Linux x86_64, Intel Xeon Platinum 8488C with 8 logical processors and 31 GiB of memory, including starting the program:

| Step | The program | Through the plugin's launcher |
|---|---|---|
| Session start | 1 ms | 4 ms |
| Your message | 3 ms | 6 ms |
| Your message, when it is a correction | 16 ms | 19 ms |
| Before a tool call | 5 ms | 8 ms |
| After a tool call | 3 ms | 6 ms |
| After a failure | 8 ms | 11 ms |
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

- **Only plainly worded rules are enforced.** Reflector stops a call when it understands the whole rule and can read the breach from the call. Other rules are reminders, which the agent can still ignore. A script the agent writes and then runs is not looked into.
- **Your words are judged by a small detector, and it can be wrong.** In our tests it saved about 9 of 10 standing instructions and about 1 in 100 other messages. Where your tool shows notices you are told of each save, and `/reflector list` and `/reflector remove` are always there.
- **A long message saves nothing by itself.** Over 300 characters or 3 lines, you get the command to save the rule.
- **A short paste without quotation marks looks like your own typing.**
- **Changes you make yourself are not seen.**
- **Some tools tell Reflector less.** Crush does not show your messages, and several tools show no "rule saved" notice.
- **Not yet run for real:** Cursor, Devin, Augment, Amp, Factory Droid, and the Kiro IDE and Web.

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
  "enforce": "block",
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

No. Rules learned from a confirmed fix and rules in your own words cost nothing, because Reflector writes them itself. Otherwise your harness's model writes the rule as part of the normal conversation, which adds a few hundred tokens. Telling the model how to record your corrections adds about 140 tokens once, and again every 20 messages.
</details>

<details>
<summary><b>Does it slow my agent down?</b></summary>

No more than a few milliseconds a step. See [performance](#-performance).
</details>

<details>
<summary><b>Will it learn the wrong thing?</b></summary>

On its own it writes rules only from proof, as [described above](#-how-it-learns), and from what you typed. The detector and the model can both be wrong. You can see every rule with `/reflector list`, undo one with `/reflector remove` or `dismiss` (Reflector does not write it again), approve each rule yourself with `mode confirm`, or turn early learning off with `smart off`.
</details>

<details>
<summary><b>Does it catch every correction?</b></summary>

Most of them: about 9 in 10 standing instructions in [our tests](#-say-it-once-in-your-own-language), in 19 to 23 languages. Starting with "from now on" makes it surer, and `/reflector add "…"` adds a rule yourself.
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
