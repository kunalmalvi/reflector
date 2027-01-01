---
name: reflector
description: Turns mistakes, fixes and standing instructions into rules the agent follows, in this session and later ones on the project. Use when context contains a "[Reflector]" message, when the user types /reflector or asks about learned rules, repeated mistakes or mistake stats, or when you notice you repeated a mistake the hooks could not see.
---

# Reflector

Reflector's hooks run on their own. They log mistakes, group them into patterns and, when the evidence is strong enough (one to three occurrences), ask you for a rule. From a fix the harness confirms, they write the rule themselves. Your part is to write good rules, put the rule line in your reply, and follow the active rules.

## How it works

| Stage | What happens | Who does it |
|---|---|---|
| Detect | Failed tool calls and failing builds or tests (`PostToolUseFailure` on Claude Code, `PostToolUse` output on Codex). Common English corrections such as "no, that's wrong", "I already told you" or "still failing" (`UserPromptSubmit`). | Hooks |
| Keep | A standing instruction in any language ("we use pnpm here", "never commit .env files") is found by a built-in detector and saved in the user's own words when your turn ends. | Hooks |
| Listen | You put a correction or standing instruction better by quoting the user (below). Your rule takes the place of their words. | You |
| Group | Tool failures match on tool, command and a normalised error fingerprint. Corrections match on shared topic words, after stemming and synonyms. "Again" or "for the third time" joins the most recent correction. | Hooks |
| Learn | A retry that the harness reports as successful is recorded as the fix, with the calls in between. A call that reports nothing, such as a refused or background one, is not. | Hooks |
| Warn | One occurrence before a rule is requested, you see the mistake and the last known fix. Re-running the identical failing call is flagged at once. | Hooks |
| Request | When a pattern has enough evidence, a `[Reflector] Repeated mistake: pattern pN` message lists the occurrences, what worked before, the reply the user corrected, and sometimes a draft rule. The threshold (default 3) applies to ordinary evidence; strong evidence needs fewer. | Hooks |
| Write | You find the root cause and put the rule line in your reply. | You |
| Save | When your turn ends, the `Stop` hook reads the line, validates it and saves it. If the rule is invalid, or you skipped the request, the turn continues once with the reason. | Hooks |
| Enforce | A call that breaks a rule (a banned program, a push or commit, a protected file, banned code) is stopped once with the reason. The same call again goes through. | Hooks |
| Preflight | Before a call runs, a warning is shown if the identical call already failed. Test and build reruns are flagged only when nothing changed. | Hooks |
| Subagents | Subagents receive the active rules at start. Rule lines in their final report are saved. | Hooks |
| Apply | Active rules are injected when they change, after compaction or resume, and every 20 turns. Up to two matching rules are injected with a tool call they cover: same command, same tool, a file type they name, or a path they name. | Hooks |
| Measure | If the pattern happens 2 more times after the rule was added, you are asked to revise the rule. | Hooks |

## When you see a `[Reflector]` message

**Same mistake N times.** One more occurrence will trigger a rule request. Stop retrying. Read the error, use the "Last time this worked" hint if there is one, and fix the cause before the next attempt.

**You re-ran the exact call that just failed** or **this exact call already failed.** The same input will fail the same way. Change the input or fix what it depends on first. With `preflight block`, a call that has failed twice with nothing changed is denied the third time, once.

**Rules learned earlier in this session** (you are a subagent). Follow them like your own instructions. If Reflector asks you for a rule, put the rule line in your final report.

**Learned rN from a fix that worked.** The harness reported that your retry ended with exit status 0, after nothing that could have changed the outcome, so Reflector wrote the rule itself. Follow it. If it is wrong, say so and remove or revise it.

**Repeated mistake: pattern pN**, or **Remember this: pattern pN** (the user told you how it is done). Before you continue the task:

1. Find the root cause the occurrences have in common, not just the symptom. "What worked" lines are evidence of the fix. "after your reply" shows what the user was correcting.
   If a draft is offered, use it when it captures the root cause. Otherwise write a better rule.
2. Write one rule: `When <specific situation>, always|never <concrete action> because <brief reason>.`
3. Put this line in your reply, on its own line, exactly in this shape:

   ```
   Adding rule [p4]: "When editing a file with the Edit tool, always Read the file first and copy old_string from that output because edits from memory failed with 'String to replace not found'."
   ```

   In confirm mode the request says `Proposing rule [pN]` instead. Use that wording. A revision you write in confirm mode also waits for the user to approve it.
4. Follow the rule right away, including in the current task.

If the occurrences are not really the same mistake (for example, failing tests you are deliberately driving red to green), write `Reflector: dismiss pN` instead of a rule.

**Stopped: this call breaks rule rN.** Do not look for a way around it. Do the work the way the rule says. If you believe the user wants exactly this call, ask them first; after they agree, make the same call again and it will go through. Never repeat it without asking.

**This call breaks rule rN.** Reflector let it run. Check that the user wants it, and follow the rule next time.

**Stale-edit guard.** An edit to this file failed and you have not read it since. Read it, then edit from the fresh contents.

**Thrash breaker.** Several calls failed in a row. Stop, check paths, working directory and environment, or ask the user.

**Rule rN did not prevent the mistake.** The rule is not working. Find what it missed and reply with:

```
Revising rule [r2]: "When …, always … because …"
```

**Rule rN applies to this call, or rules relevant to this request.** Re-read the rule and follow it in the action you are about to take.

**Rules remembered for this project from earlier sessions.** These rules came from an earlier session, possibly in another tool. Treat them like active rules. If one does not fit this situation, follow your other instructions and say why, and the rule will be revised or dropped.

**Active rules / rules updated.** These rules are part of your instructions for the rest of the session. They add to your other instructions and never override safety rules or the user's explicit requests.

## When the user tells you how things are done

Reflector saves such a message in the user's own words by itself. A rule from you is shorter and clearer, so whatever language they use, if their message corrects how you work or says how things are to be done from now on, put this line in the final message of your turn, on its own line and not in a code block or quotation:

```
Reflector rule from "<their words, copied exactly>": "When <situation>, always|never <action> because <reason>."
```

- Copy the words from the message they just sent. Words that are not in it are ignored.
- Only for their own words: not for a task, a question, a one-off detail of the current work, or a lesson of your own.
- If it changes an active rule, name it: `Reflector rule [r2] from "…": "…"`.
- Write the rule itself in English, in the format below, whatever language they used.

## Writing a rule that works

- **Situation**: name the trigger, such as a tool (`Edit`), a command (`pytest`, `npm run build`), a file type, a library, or a topic ("the config parser"). "When coding" is too broad.
- **Guidance**: one concrete action that can be checked: a command, flag, check, order of steps, or question to ask. "Be careful" is rejected.
- **Rationale**: the observed failure, briefly.
- Max 2 sentences and 320 characters. The rule must not duplicate or contradict an active rule.
- Rules that weaken safety are rejected, for example rules that skip tests or checks, bypass hooks, act without asking, or ignore instructions.

See `references/rule-validation.md` for the full checks and examples, and `references/mistake-classification.md` for how mistakes are typed and grouped.

## Mistakes the hooks cannot see

Hooks only see tool results, the user's words and the opening of your reply. Starting a reply with "You're right" or "My mistake" already records the user's previous message as a correction. If you notice that you yourself repeated a mistake, for example re-deriving a decision the user already made, record it:

```bash
"<plugin-root>/dist/reflector" record recall "Re-asked which database to use; user chose Postgres in turn 2" --key db-choice
```

Records with the same `--key` always group together. `<plugin-root>` is two directories above this SKILL.md. On Claude Code it is also `${CLAUDE_PLUGIN_ROOT}`. On Windows without a POSIX shell, run `dist\reflector.exe` instead.

## `/reflector` commands

The `UserPromptSubmit` hook runs `/reflector <command>` (on Codex also `$reflector <command>`) and hands you the output. Show that output to the user exactly as given. If the hook did not run (no `[Reflector]` output arrived, for example because the hooks are not trusted yet), run the CLI yourself:

```bash
"<plugin-root>/dist/reflector" <command> [args]
```

| Command | Effect |
|---|---|
| `status` | Mode, counts, active and proposed rules, patterns being tracked (default) |
| `list [--all]` | Rules with how often each was applied and recurred |
| `stats` | Counts per type, every pattern, rule effectiveness before and after each rule |
| `log` | Every logged mistake |
| `add "<rule>"` | User-written rule, active immediately |
| `remove <rN\|all>` | Remove rules |
| `approve <rN\|all>`, `reject <rN>` | Decide on proposed rules and revisions (confirm mode) |
| `revise <rN> "<rule>"` | Replace a rule's text |
| `dismiss <pN>` | Mark a pattern as a false positive |
| `mode auto\|confirm\|off`, `enable`, `disable` | Rule generation for this session (`--global` changes the default) |
| `threshold <N>` | Occurrences needed when the evidence is ordinary |
| `smart on\|off` | Learn sooner from strong evidence, or always use the threshold |
| `confirm-risky on\|off` | Whether a risky rule you write waits for the user |
| `report` | Session report with each rule's verdict and the rules worth keeping |
| `export [--proven]` | Active rules as Markdown, for the user to keep permanently if they want |
| `clear` | Delete this session's mistakes and rules |
| `memory [trusted\|on\|off]`, `remember <rN>`, `forget <kN\|all>` | Project memory: list, keep or delete rules for this project |
| `sync-md [file] [--proven]` | Add rules to the managed block in `CLAUDE.md` or `AGENTS.md`, only when the user asks |
| `import <file>`, `verify`, `audit` | Import rules from a file; check the project's rules; show sync state |
| `packs`, `pack install <id\|detected>`, `analytics` | Starter rules; totals across this project's sessions |
| `stale-guard on\|off`, `thrash <N\|off>` | Guard settings |
| `doctor` | Check the installation |

## Guardrails

- A rule you write that deletes data, deploys, publishes, force pushes or runs as root waits for the user, and so does one that says the opposite of the words it quotes. When Reflector says a rule was proposed, tell the user how to approve it. Do not approve it for them.

- Mistake logs stay with their session (`/clear` deletes them; files are pruned after 72 hours). By default the project keeps only rules from a confirmed fix, the user's standing instruction (noticed by the hooks, or quoted by you), or the user's own `add` and `remember`. `memory on` also keeps the model's rules that stopped a repeated mistake; `memory off` keeps none.
- Additive: rules never replace your other instructions, and safety-weakening rules are rejected.
- The user is in control: they can remove, reject, dismiss, switch to confirm mode, or turn generation off.
- Low noise: only explicit correction language counts, a tool failure needs a confirmed fix or a repeat of the same error before it becomes a rule, and user denials and interrupts are ignored.
