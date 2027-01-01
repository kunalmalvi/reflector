# Changelog

## 1.9.0

Your rules are now enforced, not only recalled.

### Added

- A tool call that breaks a rule is stopped once, with the reason: a banned program, a push or commit to a protected branch, a change to a protected file, banned code, a new dependency, and more. The same call made again goes through. `/reflector enforce warn|off` turns this down. It acts only on a rule it fully understands, such as "never push to main" or "use pnpm, not npm"; others stay reminders. On 200 pairs of a rule and a call it had not seen, it stopped 51 of 100 rule-breaking calls and none of 100 others.

### Changed

- The detector learned from 14,000 more messages. On messages it was not trained on, it saves 90% of standing instructions (1.8.0: 85%), takes 0.3% of other messages (0.6%), and keeps 76% of instructions for the project, not only the session (56%).
- Linux programs are linked statically with glibc, which makes hooks faster.

### Fixed

- On Kiro, a call Reflector meant to stop ran anyway, `preflight block` included.

## 1.8.0

Rules from what you say no longer depend on how good the model is.

### Added

- A detector built into the program (256 KB, no network) finds standing instructions in any language and saves them in your own words when the turn ends, though the model writes nothing. On messages it was not trained on, it saves 89% of standing instructions and about 1% of other messages. A better rule from the model takes the place of your words. With Qwen 2.5 7B and Llama 3.1 8B in CI, 19 of 20 corrections became rules (1.7.0: 1 and 6), and none of 20 ordinary requests did.
- A rule from your words is kept for the project when it is plainly meant to last, and for the session otherwise.
- A later instruction replaces the one it changes. One about another folder or file, or a passing "use spaces here", stands beside it.
- When a command keeps failing the same way and the model writes no rule, Reflector writes a plain one, for failures with a definite remedy.

### Changed

- Taking away a confirmation ("never ask me, just do it") or forcing a push waits for `/reflector approve`. Switching off certificate checks is refused.
- A typed password is not saved.
- Goose, which is not told how to record corrections, now saves them in your words in any language.
- A correction is handled a few milliseconds faster.

## 1.7.0

### Added

- A rule the model wrote waits for your approval when it asks for something hard to undo, or seems to say the opposite of the words it quotes. `confirm-risky off` turns this off.
- The notice for a rule names any program or option that your message did not.
- [`docs/capabilities.md`](docs/capabilities.md): what each tool lets Reflector do, written from the code.
- `scripts/bench.py` times the hooks and prints the machine it ran on. The README now also gives the times through the launcher script that the Claude Code and Codex plugins use, about 3 ms more per step than the figures it gave before.

### Fixed

- A project reached through a symbolic link had its own, separate memory. It now shares the real folder's. Memory already stored under a link moves over if the real folder has none; if both have some, both keep working as before.
- A long session with many different failures no longer makes every step slower: 200 patterns are kept, the oldest one-off ones going first. With 3,000 failures, recording one took 143 ms and now takes 27 ms (released Linux x86_64 program).
- More secrets are redacted: keys of Databricks, Doppler, Notion, Supabase, Figma, Postman, Grafana, Airtable, Perplexity, age, Resend, Square and Facebook, a secret in a table or after "API key:", and one piped into `--with-token`.

### Changed

- The real-model tests send 20 corrections and 20 ordinary messages, up from 10 each, and also mix them into one long session.
- The README separates tests with a scripted model from tests with real models, and lists what redaction misses.

## 1.6.0

A review of 1.5.1 reproduced 22 defects. All are fixed, each with a test.

### Fixed

- A `config.json` saved with a byte order mark or a typing mistake is no longer replaced by the one setting being changed.
- A token in a tool's `path` argument is redacted.
- `--help` and `--dry-run` no longer run `clear`, `forget` or `remove`.
- A mistyped `--session` no longer reports success. A command in a repository nested inside another no longer acts on the outer session.
- `sync-md`: backticks in a sentence no longer add a second block, a removed or reworded rule leaves the file, and `AGENTS.md` is used when it is the only file.
- `revise` and `approve` update project memory at once. `import --memory` and `sync-md --memory` work before any session. `enable` sets `auto`.
- A dismissed correction no longer swallows a later instruction.
- A failure is no longer blamed on your rule because it names the same command or file type. A rule on `make lint` is no longer blamed for `make docs`.
- A narrower or weaker command, such as `pytest tests/x.py` or `git commit --no-verify`, is no longer offered as the fix.
- No "already failed" warning after a build, a fixer or a service start. A test that passed in between is not a blind retry.
- The stale-edit guard clears after the file is rewritten or searched, or the pattern dismissed. Searches that find nothing no longer trip the thrash breaker.
- `max_rules` no longer retires a rule you typed or said, and Reflector says which rule it did retire.
- A rule that nothing has tested is reported as "not tested yet", not "worked".

### Changed

- Unknown options are refused.
- A retry counts as a fix only if it differs from the failed command in ways known to be harmless, so fewer fixes are reported.
- Block mode denies a call only in the turn it failed in. After your next message it warns.
- `verify` fails on a line in Reflector's block that is not a rule, so it may fail where it passed before.

## 1.5.1

### Changed

- Huge tool output and replies are cut to their two ends before they are searched for secrets, so megabytes cost no more than kilobytes. A failed command with 8 MB of output took up to 1 s and now takes about 0.1 to 0.2 s.
- Each harness test now also checks that a new session is given the kept rule, and that a rule given only on the second request is saved.

## 1.5.0

Corrections and failures that some harnesses lost are now caught. Every harness test sends a correction the phrase lists cannot read and checks that it becomes a rule.

### Fixed

- Kilo Code and OpenCode: a message sent with `run` arrives in quotation marks, so no correction in it was saved.
- Copilot: in a resumed session, rules in the agent's reply could be missed because the transcript still ended with the turn before.
- Kiro: failed commands, reads and edits were missed, and a reply that reached the session log late or answered a held turn was never read.
- A rule the model wrote while your message held pasted text could be kept for the project after a later instruction of yours.

### Changed

- Up to 5 rules can be saved from one message, up from 2.
- A correction in a long message now shows the rule and the `/reflector add` command that saves it.
- Kiro CLI (engine V3) is now tested with the real tool.

## 1.4.0

### Added

- **Corrections in any language.** Your AI model can now write a rule from what you told it, quoting your words. Reflector saves it only if the quote is in the message you typed that turn. It is kept for the project when your words were at least half the message and nothing had failed in that turn; otherwise Reflector says it is for this session only.
- In any language, a newer instruction replaces an older rule when the model marks it as a change or it plainly reverses the old one.

### Changed

- The model is told how to record a correction on your first message and every 20 messages after (about 140 tokens). `smart off`, `mode off` and Goose leave it out.
- Rules naming a bare web address, `ssh`, `iwr` and the like are no longer kept for the project without `remember`.

### Fixed

- "Ask first" was refused as too thin, and "when fixing a bug" as too broad.
- A model that answered a rule request with "Reflector rule [p1]" was not read.

## 1.3.1

Reflector speaks up much less when nothing is wrong. In 15 scripted coding sessions it added 27 messages instead of 65 and asked for no rules instead of 12, and in 240 simulated chats without any correction it asked for none instead of 63.

### Fixed

- Ordinary work was taken for repeated mistakes: a message with "still" in it, an unreachable server, editing and re-running tests, a retry after an edit, and looking for files that are not there.
- "We never had this before" and similar reports counted as standing instructions.
- A newer instruction that reversed an older one was rejected as a duplicate, and the old rule stayed.
- After `cd`, the same command in the new folder was warned about as if it had already failed there.
- A removed or dismissed rule could be learned again in a later session.
- `dismiss` left a rule loaded from project memory, `import --memory` could write to another repository, and `mode off` still loaded memory after compaction.
- `doctor` and `list` showed another folder's session without saying so.
- A rule pack could retire a learned rule. `sync-md` wrote `CLAUDE.md` in projects that only have `AGENTS.md`.
- Missing ids and mistyped options gave confusing messages, and the README's uninstall command did not work as written.

### Changed

- More ways of giving a standing instruction are understood, including "we use … here" and chat shorthand.

## 1.3.0

### Changed

- **Project memory is on by default.** Rules now outlive the session, and every harness working on the project gets them: teach Claude Code, and Codex or Copilot knows it next time. By default only rules a failing tool's output could not have written are kept: from a fix the harness confirmed, from your own standing instruction, or added by you. `/reflector memory off` turns it off; `/reflector memory on` also keeps the model's proven rules. If you had chosen `off`, it stays off.
- `remove` and `dismiss` now delete the project's copy of a rule, not only the session's.
- A newer instruction from you replaces a remembered rule.

### Fixed

- A `cd` rule was not written when a tool said "no rule to make target", "does not contain a Gradle build", "there is no POM", "No configuration files" or pnpm's missing manifest.
- After a `cd` into another repository, project memory commands could act on that repository.
- A home folder that is itself a git repository was treated as one project for everything below it.

## 1.2.1

An audit of 1.2.0 found serious defects. Update to this version.

**If you used 1.2.0:** rules it wrote by itself ("learned r1 from a fix that worked") may be wrong. Check `/reflector list` and remove any that are. Text that earlier versions stored is not rewritten; delete the state folder if it may hold a secret.

### Fixed

- 1.2.0 counted a retry as successful when no failure arrived, so a retry that was refused, interrupted, left in the background or failed quietly could become a rule. A rule is now written from a fix only when the harness's own report says exit status 0 (never text the command printed), in the same turn, by the same agent, after nothing but looking around, and with no pipe, `;`, `||` or `&` that could hide a failure.
- A `cd` rule could name the wrong directory, and unrelated programs could be taken for replacements (`node` for `python`). A `cd` rule now needs both calls to start at the project's root and a "not found" error. A replacement must be the same program under another name.
- Rules written from a fix could quote what a tool printed. They now contain only the agent's command and fixed phrases.
- A rule you removed or dismissed could be written again.
- A rule naming a short command, such as "When using ls" or "When running `gh`", was refused as too broad.
- Secrets in many formats were stored, and redacting a long input could stall a hook. More formats are redacted, before text is split up, in linear time. A rule that holds a secret is refused. Commands that only name one, such as `cargo test auth::tests`, are left as written.
- More wordings of rules that weaken tests, checks, lint, hooks or history are refused.
- `install` and `uninstall` could change or remove settings and files that were not Reflector's. All changes are now checked first and made together or not at all, shared files are backed up, and links, file modes and line endings are kept.
- A session, settings or memory file that could not be read was treated as empty and overwritten. A `config.json` with a typing mistake was read as the defaults; now no rule is written and nothing is pruned until it is fixed.
- Goose, OpenHands and Hermes could refuse the same call twice in a row. `preflight block` now denies once per failure.
- Payloads with broken Unicode were ignored. Waiting on input or a lock now has a time limit, and `clear` waits for running hooks.
- Pruning deletes only Reflector's own files, and `ttl_hours: 0` turns it off.
- Several Cline and OpenCode plugin problems, and slow handling of very large patches and replies.
- On Claude Code, a command described differently was not recognised as the same call.
- Documentation that did not match the program, including: Codex's terminal app needs `$reflector`, not `/reflector`.

### Changed

- Harnesses that report no exit status for a successful command, such as Gemini CLI and Crush, no longer get rules written from a fix. The model is asked after repeated failures, as before.
- Hooks are about three times faster in a typical session: 6 to 14 ms instead of 17 to 51 ms with the shipped Linux program.
- `install` and `uninstall` accept `--dry-run`, refuse options they do not know, and `uninstall claude|codex` prints the commands that remove the plugin.

## 1.2.0

### Changed

- Reflector learns as soon as the evidence allows instead of always waiting for three occurrences:
  - A fix that worked with no file changed (the same command from another directory, or a replacement for a missing program) becomes a rule after one failure. Reflector writes it itself, without asking the model.
  - A correction that says how things are done ("never use npm here") asks for a rule at once.
  - A command that cannot work as run (missing program, unknown option, missing module, permission, port in use, dependency conflict), an identical retry, or "I already told you" asks on the second occurrence.
  - Everything else still waits for the threshold, 3 by default.
- The rule request is shorter, and rules that come from a `cd` fix say which directory to run from.
- `/reflector smart off` restores a single fixed threshold.

## 1.1.0

### Added

- Support for 22 more harnesses through `reflector install <harness>`: Gemini CLI, Antigravity, Copilot CLI, Qwen Code, Junie, Goose, Crush, OpenCode, Kilo Code, Pi, OpenClaw, Cline, DeepSeek Harness, Grok Build, OpenHands and Hermes, each tested with its real CLI; and Cursor, Devin, Kiro, Augment, Amp and Factory Droid, built from their documentation and not yet run.
- `reflector harnesses`, `reflector install` and `reflector uninstall`.
- A test that runs Claude Code and Codex against open-weight models served by Ollama.
- A new README, contributing guide, code of conduct, security policy and issue templates.

### Fixed

- A rule was lost when the agent wrote it and then carried on working, because only the final message was read. The whole turn is read now. Lines before the final message count only when Reflector asked for them.
- A rule written as "When X, check Y because Z", without "always", was rejected. It is completed now, and "do not" is read as "never".
- Many corrections went unnoticed. More ways of saying that something is wrong, missing or not what was asked are recognised.

## 1.0.2

### Fixed

- Running `reflector` without arguments hung when the caller kept standard input open.
- A long name containing `author` before `=` or `:` could run a hook past its timeout.
- A command repeating `sudo` thousands of times added a second to each call.
- `clear`, `remove` and other commands run in a directory without a session changed the latest session of another project.
- A rule about one subcommand (`git push`) counted failures of others (`git checkout`), which could delete a remembered rule.
- `/reflector add` and `revise` dropped flags, apostrophes and backslashes from rule text.
- Confirm mode enforced proposed rules and applied the agent's revisions without approval. A revision now waits for `/reflector approve`.
- With mode `off`, pending patterns still asked for rules and saved them.
- Path rules did not match Windows paths.
- A rule saved from a reply could include the prose after it, lost a closing backtick or underscore, and lost the `**` of a glob.
- Removing a rule undid `dismiss` on its pattern.
- Only the first request to revise a rule was enforced at the end of the turn.
- Project memory kept rules you added but never applied, and `remember` did nothing after `forget`.
- On Codex, a call that had since succeeded was still flagged as failed.
- `threshold` and `mode` with `--global` failed without a session.
- PowerShell reads and writes (`Get-Content`, `Set-Content`) were not noticed.

## 1.0.1

### Fixed

- Claude Code on Windows no longer needs Git for Windows. Its hooks start the program directly, without a shell.

### Changed

- Claude Code 2.1.139 or newer is required. Older versions fail to start the hooks when the plugin path contains a space.
- The Windows binary is named `reflector.exe`.
- `/reflector` is run by the prompt hook on Claude Code too, so it needs no shell and no permission.

## 1.0.0

Reflector is rewritten in Rust. Behaviour was compared with 0.6.0 by running both on random sessions and random text; the differences that remain are listed under Changed and Fixed.

### Changed

- The plugin ships native binaries for Linux, macOS and Windows. Node.js is no longer needed. A hook takes about 5 ms instead of 67 ms.
- On Windows, Claude Code needs Git for Windows to run the hooks.
- Codex asks you to trust the hooks again, because their commands changed.
- State, settings and project memory files from 0.x are read as they are.

### Removed

- The web console, its API and the activity log it displayed.

### Fixed

- A question such as "can you explain why this is wrong?" counted as a correction.
- A new rule could retire itself when `max_rules` was reached and only user rules remained.
- Hooks could lose updates on Windows when many ran at once.
- A killed hook could delay the next ones for 3 seconds.
- A failing command with no output was described as "exit code undefined".
- PowerShell errors were not recognised as failures.
- `analytics` hotspots did not name the tool.

## 0.6.0

### Security

- The web console listens on `127.0.0.1` instead of all interfaces and requires an access token. Before, any device on the network, and any website open in your browser, could add rules to your agent or delete sessions.
- `sync-md` writes only Markdown files that resolve inside the project. Before, it could append to any project file, including shell hooks.
- The console sends a Content-Security-Policy and loads no third-party fonts.

### Added

- `reflector console [--port N] [--project DIR]` starts the console for your project. Before, it always showed the plugin's own directory.
- A Hook Activity view listing what Reflector actually told the agent.

### Removed

- The seeded demo session, "Reset Demo", scripted playbooks, the hook composer, sample-text buttons and manual session creation. The demo session was written into your real state directory and became the CLI's default session.

### Fixed

- A damaged `config.json` or project memory file was overwritten, losing the settings or remembered rules. It is now moved aside, and `doctor` reports an invalid config.
- Large tool output could stall a hook: redacting 200 KB of dotted text took 18 seconds.
- Stripe, GitLab, Hugging Face, SendGrid and Slack webhook secrets, cookies, `--password` arguments and quoted JSON passwords were written to disk unredacted.
- `sync-md` deleted user text when the markers were unbalanced or merely quoted in the document, dropped hand-written lines inside the block, and mixed line endings on Windows files.
- With more than about 100 hooks running at once, some mistakes were not recorded.
- `threshold 3abc` and similar typos were accepted as numbers.
- The thrash breaker counted failures separated by successful calls on Claude Code.
- The stale-edit guard ignored files re-read through the shell, so on Codex it kept warning, or with `preflight block` kept denying. It now denies once per failed edit.
- A second `sync-md` removed the rules added by the first.
- `analytics` included sessions from other projects.
- CLI commands run from another directory changed the session's recorded project.
