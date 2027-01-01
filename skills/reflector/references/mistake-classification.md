# Mistake classification

How Reflector detects, types and groups mistakes. The logic lives in `src/detect.rs` (detection) and `src/engine/mod.rs` (grouping).

## Sources

| Source | Hook | Platform |
|---|---|---|
| Failed tool call | `PostToolUseFailure` (`error` field) | Claude Code |
| Failed tool call | `PostToolUse`: exit code or error fields in `tool_response`, or error signatures in shell output | Codex |
| User correction | `UserPromptSubmit` | Both |
| Agent acknowledgement | `Stop`: the reply opens with "You're right", "My mistake", "Good catch", "I misread" ... and the previous prompt was not already detected | Both |
| Self-report | `reflector record <type> "<description>"` | Both |

Looking for a file that is not there is how a project gets explored, so a command or tool that only reads and finds nothing is not counted the first time. The very same look again, with no file changed, is.

These are not counted as mistakes: prompts inside subagents (`agent_id` set, because they come from the parent agent), user interrupts, permission denials ("the user doesn't want to proceed"), slash commands, and output from read-only shell commands (`grep`, `rg`, `cat`, `git diff`, ...) unless it shows "command not found", "no such file" or `fatal:`.

## Types and subtypes

### tool_usage

| Subtype | Typical signal |
|---|---|
| `edit_mismatch` | Edit / apply_patch: "String to replace not found", "failed to find expected lines" |
| `ambiguous_edit` | Edit: old string matches more than once |
| `read_before_edit` | Edit / Write: "File has not been read yet" |
| `stale_file` | File modified since it was read |
| `wrong_path` | Read / shell: no such file, does not exist, ENOENT |
| `missing_command` | Shell: command not found, not recognized |
| `wrong_params` | Unknown or invalid flag, usage text, missing argument, MCP call errors |
| `timeout`, `permission` | Timed out; permission denied or EACCES |
| `port_in_use`, `dependency_error` | Address already in use; package versions cannot be resolved |
| `git_error` | Merge conflict, not a git repository, non-fast-forward |
| `network_error`, `env_error` | Connection refused or reset; no Docker daemon, missing database or table |
| `failed_command` | Any other failing shell command that is not a build, run or test |
| `failed_request` | WebFetch / WebSearch errors |

### code

Failures of commands that build, run, lint or test code. These include `python`, `node`, `go`, `cargo`, `tsc`, `pytest`, `jest`, `vitest`, `make`, `mvn`, `gradle`, `eslint`, `ruff`, `mypy`, and `npm|pnpm|yarn|bun run|test|build`.

| Subtype | Typical signal |
|---|---|
| `syntax` | SyntaxError, parse error, unexpected token, IndentationError |
| `type_error` | `error TS…`, TypeError, mismatched types, AttributeError |
| `test_failure` | FAILED, assertion errors, "N failed" |
| `import_error` | ModuleNotFoundError, cannot find module, unresolved import |
| `runtime` | Traceback, uncaught exception, panic, segfault |
| `lint_error` | Any failure of `eslint`, `ruff`, `biome`, `prettier`, `flake8`, `pylint`, `clippy`, `golangci-lint` |
| `build` | Any other failure of these commands |

A user message that says the code is broken ("there's a bug", "it still crashes", "same error", or a pasted stack trace) is also typed `code`, with subtype `logic_bug`, `test_failure` or `syntax`.

### reasoning

Explicit correction language from the user:

- Starts with "no," or "nope,". Friendly openers such as "no worries" and "no thanks" do not count.
- "that's wrong / incorrect / not what I asked"
- "you misunderstood …"
- "you missed / overlooked …" and "don't assume / stop guessing", only together with another signal such as "again"
- "wrong file / function / language / branch …"
- "stop using / adding …"

Subtypes: `wrong_assumption`, `missed_edge`, `flawed_logic`.

### recall

The user points back at something they already said:

- "as I said / mentioned / told you"
- "I already told you", "I specifically asked"
- "you forgot / ignored …"
- "we already agreed", only together with another signal such as "again"
- "for the third time"

Subtypes: `forgot_preference`, `forgot_context`, `contradicted`.

## Scoring user corrections

Each signal adds weight: 2 for strong phrases, 1.5 for medium, 1 for weak ones such as a leading "actually" or "why did you". A repeat marker ("again", "still", "every time") adds 1 when another signal is present. A message counts as a correction at a total of 2 or more. A weak phrase on its own, such as "Actually, can you also add a test?", does not count. A request for an explanation, such as "Can you explain why this is wrong?", does not count either, unless it blames the agent ("why you broke it") or reports a repeat ("still", "again").

"For the Nth time" adds recall weight and lifts the pattern's count to at least N, because the user is telling you how many times it has happened.

## Standing instructions

Apart from the word lists, a small model built into the program reads each typed message and tells whether it says how work is to be done from now on, in any language. Such a message becomes a rule in the user's own words when the turn ends, unless the model has written a better one:

```
When working in this project, always follow the user's instruction "…" because they said so.
```

- Not taken: questions, tasks, reports of something going wrong ("the chart disappears when I resize"), limits on the task in hand ("don't commit yet"), and anything that is not typed.
- A task in the same message is left out of the rule. Several sentences that belong together are kept whole.
- Kept for the project when plainly meant to last; otherwise for the session, and `/reflector remember rN` keeps it.
- Replaces an earlier rule that it changes: another choice between the same things, a new version or limit, "always" turned to "never", or saying that something is no longer needed. A rule about another folder, file or numbered item stands beside it, and so does a passing remark such as "use spaces here" beside a rule kept for the project.
- Refused: secrets and wordings that weaken a safeguard. Held for `/reflector approve`: acts that cannot be undone, and taking away a confirmation.

## Quoted by the model

The model can put the user's words better, and reaches what the detector misses, by quoting the user:

```
Reflector rule from "<their words>": "When …, always|never … because …"
```

The line is read only in the final message, at the start of a line, outside code blocks and quotations. It is accepted only when the quoted words are in the message of this turn, not wrapped by the harness, and not inside quotation marks or backticks there. From a message over 300 characters or 3 lines, or one with a code block or traceback, nothing is saved: the user is shown the `/reflector add` command. They must be at least 4 letters or digits (a Chinese, Japanese, Korean or Thai character counts twice). They must be whole words, except in Chinese, Japanese, Korean and Thai, whose words run together or take endings. At most 5 rules are saved this way from one message. Subagents cannot use it. A rule you removed is not brought back.

The rule is kept for the project when the quote is at least half the message, the message does not end in a question mark, no call failed in that turn (a search that found nothing is not a failure), and the rule names nothing that looks like a web address or a download or remote-shell command.

An older rule is replaced only when the model names it and both are about the same situation, or the new rule plainly reverses it. Otherwise both stay, and you are told when the model named one.

## Grouping into patterns

Two mistakes belong to the same pattern when:

- **Tool failures**: the tool, the command head (for example `npm run test` or `pytest`), the subtype and the error fingerprint all match. The fingerprint is the first error line with paths, numbers, quoted values and hex ids replaced. If the fingerprints differ but share at least 60% of their words (Jaccard), they still match.
- **Corrections and self-reports**: the types are compatible (reasoning and recall group together, and a group becomes `recall` once the user says "I already told you") and the messages share topic words. That means 2 or more shared words, or 1 shared word that covers at least a third of the smaller set of words. A repeat marker with no shared words joins the most recent correction from the last 6 turns. A self-report with `--key` always joins the pattern with the same key.

Because tool failures must repeat the *same* error, three different failing tests while you work through a task count as three separate patterns. The same assertion failing three times counts as one.

## Learning what fixed a failure

Every tool call is noted in `PreToolUse`. After a tool failure, the pattern keeps an *open failure*. The next call by the same agent that targets the same thing is a candidate fix: the same tool with the same program or file, or, for a missing program, the same arguments with another program.

A candidate becomes a fix only when the harness reports that it worked. A call that reports nothing (refused, cancelled, or still running in the background) is dropped at the end of the turn, and a failure reported for it discards it at once. On Codex, whose hooks are not told the exit status, it is read from the session transcript when the turn ends.

A success that neither runs the failed command again nor swaps its program, such as `npm run` after `npm test`, leaves the failure open.

A fix is shown to you only if it runs what had failed again. It may add a `cd`, a preparing step such as `npm install`, and a few flags and variables that say where to look, such as `-f compose.yml` or `PYTHONPATH=.`. Anything else it adds or leaves out, such as a test file, `--force`, `--no-verify` or `sudo`, means it is not offered.

Fixes are used in three places:

- **Early warning** (one occurrence before a rule is requested): "Last time this worked: …".
- **Rule request**: "What worked after an earlier failure: …".
- **Draft rule**: an edit failure fixed after a read becomes "always read the current file contents right before the edit". A command fixed by a different command becomes "always use `X` instead of `Y`". Drafts are offered only if they pass validation.

A failure of the same call as the previous failure in its pattern, with no file changed in between, is a *blind retry*. Two calls are the same when the tool and its input match; the description an agent gives a command is ignored.

## Preflight

`PreToolUse` hashes the tool name and input, and looks the hash up in the session's failed calls.

- `tool_usage` failures, such as a wrong flag, a missing command or a wrong path, warn on every identical rerun.
- `code` failures, such as tests and builds, warn only if nothing changed since the failure. "Changed" means a file tool or `apply_patch`, or any command that does more than look or run checks, such as a build, an install, a fixer (`eslint --fix`) or starting a service.
- With `preflight block`, a call that failed twice identically, with nothing changed since, is denied once when it is made again immediately, in the same turn. After your next message it only warns.

## Linking to user rules

A mistake whose pattern has no rule is checked against active rules you added (rules with no pattern).

- **Tool mistakes** match when the command, tool, path or file type matches the rule's triggers and the rule shares a word with the mistake, beyond the command's name. A rule that names a file matches only that file, and a command that has every option the rule asks for does not break it.
- **Corrections** match on keyword overlap.

A match links the pattern to that rule and counts as a recurrence, so your own rules get the same before/after tracking and revision requests.

## Pattern lifecycle

`tracking` → `pending` (threshold reached; a rule is requested) → `ruled` (a rule was saved).

- If the rule is removed or rejected, the pattern goes back to `tracking` with a count of 0.
- If the pattern happens again while the rule is active, the rule's `recurrences` count goes up. At 2 recurrences, you are asked for a revision.
- `dismissed` patterns are kept so that similar events stay silent.

## What does not count towards a rule

- **Editing and running again.** A test, build, type or lint failure that follows an edit, in the same turn and with no success in between, is one occurrence.
- **A server elsewhere that cannot be reached.** A download, install, push or fetch that fails on the network never asks for a rule. A refused connection to this machine does, since the service can be started.
- **A bare "still".** "Still broken" repeats the last complaint; "the page is still blank for me" does not.

## When a rule is created

How many occurrences are needed depends on how strong the evidence is. The threshold is 3 unless you change it.

| Evidence | Rule created |
|---|---|
| A fix the harness confirms (all the conditions below) | After 1 failure, written by Reflector from the fix |
| A correction that says how it is done ("never …", "from now on …", "we always …") | Asked for at once |
| A shell command that cannot work as run (missing program, unknown option, missing module, permission, port in use, dependency conflict), an identical retry with nothing changed, or "I already told you" | Asked for on occurrence 2 (threshold minus 1) |
| Anything else, such as failing tests or failed edits | Asked for at the threshold |

Reflector writes a rule from a fix only when all of these hold:

- The harness's own report says the retry exited with status 0. Nothing the command printed counts. Gemini CLI and Crush report no status for a success, so they get no rules of this kind.
- The retry is in the same turn, by the same agent, and every call since the failure could only look: read and search tools, and shell commands such as `ls`, `cat`, `grep`, `git status` or `--version`. Anything else counts as a possible change, MCP tools and subagents included.
- The retry's exit status is its own: no `|`, `;`, `||`, `&` or new line.
- It is one of these two changes:
  - **A directory.** The same command worked after `cd <dir> &&`. Both calls started at the project's root (where the session started, or the top of a repository), the directory is inside the project, and the error says something was not found. Claude Code and Codex say where each command starts; in other harnesses, which may keep one shell between calls, no such rule is written once a command has changed directory: "When running `pytest` without a `cd`, always run `cd backend` first because it failed outside that directory."
  - **A replacement.** The error says a program is missing, and the same arguments worked with the same program under another name, such as `python3` for `python`, `pip3` for `pip` or `podman` for `docker`: "When running `python`, always use `python3` instead because `python` is not installed here."

The text comes from the agent's command and fixed phrases, never from tool output. A rule you removed, rejected or dismissed is not written again.

`smart off` uses the threshold for everything and writes no rule on its own.
