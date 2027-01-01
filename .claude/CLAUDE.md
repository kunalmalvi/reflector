# CLAUDE.md: developer guide

One repository serves as a Claude Code plugin, a Codex plugin and, through `reflector install`, the integration for other harnesses. They share the program (`src/`), the skill (`skills/`) and the icons (`assets/`). Each platform has its own manifest and its own hooks file.

## Architecture

One binary, two modes:

- `reflector hook <event> --platform <harness>` reads the hook payload as JSON on stdin and prints the hook's JSON response. It always exits 0, so a Reflector bug can never block the agent. Set `REFLECTOR_DEBUG=1` to see errors.
- `reflector <command>` is the CLI that the slash command, the agent and the user call.

Codex and the slash command run `dist/reflector`, a small shell script that picks the binary for the platform. Claude Code hooks start `dist/reflector` directly (`command` plus `args`): on macOS and Linux that runs the script, and on Windows it runs `dist/reflector.exe`, so no shell is needed.

| Module | Responsibility |
|---|---|
| `detect.rs` | `detect_tool_failure()` (payload to a typed failure with an error fingerprint) and `detect_correction()` (prompt to a scored correction, and whether it is a standing instruction: phrases, reports, tasks and sentences around the model in `intent.rs`) |
| `enforce.rs`, `enforce/call.rs` | The guard: `bans()` reads what a rule forbids, and only when each sentence is one of the plain forms in `FORMS` (a rule half understood blocks wrong calls); `Call` reads what a tool call does (shell lines through `cd`, `git checkout`, subshells and here-documents; file edits); `Call::breaks()` matches them. A wrong stop is worse than a missed one: add the case to `enforce/tests.rs` |
| `intent.rs` | A linear model over hashed character and word pieces that tells standing instructions from other messages. Weights in `intent.bin`, trained by `examples/train_intent.rs` |
| `engine/mod.rs` | `record_mistake()` groups mistakes into patterns and returns the event (`Threshold`, `Recurrence`, `Revise`) with `warn` and `identical` flags. `needed()` sets how much evidence a rule takes, and `learn_from_fixes()` saves the rule a proven fix speaks for. Rule storage, ranking and verdicts. |
| `engine/guard.rs` | Preflight, stale-edit guard, thrash breaker, and the call log that learns what fixed a failure |
| `engine/messages.rs` | Request, warning, revision and reminder text, draft rules, the note about corrections, and `parse_agent_reply()` for the Stop hook |
| `engine/quoted.rs` | Rules the model wrote by quoting the user: `heard()` checks the words are in this turn's typed prompt, `save_quoted()` adds or replaces the rule. The check proves whose words they are, not what they mean: `says_opposite()` and `rules::hard_to_undo()` hold the plain risky cases for approval, and `unsaid()` names what the model added. |
| `rules.rs` | `parse_rule()`, `validate_rule()`, `rule_triggers()` (commands, tools, file types, paths) |
| `text.rs` | Regular expressions, redaction, tokenising with stemming and synonyms, fingerprints, argument splitting, timestamps, hashing |
| `state.rs` | Typed records, `Store` (state directory and environment), locking, atomic writes, corrupt-file recovery, config, latest-session pointer, pruning |
| `json.rs` | The `record!` and `str_enum!` macros: lenient decoding that keeps unknown fields |
| `memory.rs` | Project memory: load at session start, promote and strike at stop. The default `trusted` mode keeps nothing a tool's output could have written; see `keeps()`. |
| `hooks.rs` | One handler per event. Each returns the output object or nothing. |
| `cli/` | `run()` returns an exit code and text and never prints. The prompt hook reuses it. |
| `sync.rs`, `packs.rs`, `analytics.rs` | Managed block in `CLAUDE.md` / `AGENTS.md`, rule import, `verify`, `audit`; starter rule packs; per-project rollup |
| `selftest.rs` | `reflector selftest`: a scripted session through the real handlers |
| `harness.rs` | One `Harness` entry per supported harness. Turns its payloads into Claude Code's shapes, moves text to an event that can deliver it, and writes answers in its protocol. |
| `install.rs` | `reflector install` / `uninstall` / `harnesses`: each harness's configuration files. `plugins/` holds the JavaScript and TypeScript plugins it writes. |

To add a harness: add the entry in `harness.rs` and its files in `install.rs`, record real payloads in `tests/harness.rs`, add it to `tests/e2e/harnesses.py`, and say in `.github/plan.py` how CI installs it.

### Hook events

| Handler | Claude Code event | Codex event | Does |
|---|---|---|---|
| `session-start` | SessionStart | SessionStart | Loads remembered rules unless project memory is off. Prunes old sessions. Re-injects rules and pending requests after compact or resume. Deletes state on `clear`. |
| `user-prompt` | UserPromptSubmit | UserPromptSubmit | Ignored inside subagents (`agent_id`). Counts the turn, detects corrections, injects requests, rule changes and relevant rules, and on the first turn and every 20 after tells the model how to record a correction. Runs `/reflector …` prompts itself. |
| `pre-tool` | PreToolUse | PreToolUse | Counts and notes the tool call, and tracks it as a candidate fix if it retries an open failure. Runs the preflight check, and returns `permissionDecision: deny` in block mode. Injects up to two rules that match the call. A rule comes back in the same turn only after 15 more tool calls. |
| `post-tool` | PostToolUse, PostToolUseFailure | PostToolUse | Detects the failure (deduplicated by `tool_use_id`) and drops the candidate fix for that call. Injects a warning, request, recurrence or revision text. A success the harness reports confirms the candidate fix, and a rule is written from it only when the harness also reports exit status 0. |
| `stop` | Stop | Stop | With `agent_id` set it behaves like `subagent-stop`. Records an acknowledged mistake if the reply opens with one. Saves the `Adding rule [pN]`, `Revising rule [rN]` and `Reflector rule from "…"` lines (the last only from the final message) and `Reflector: dismiss pN` (nothing but dismissals when the mode is `off`; in confirm mode a revision is held in `pending_revision`). Blocks once when a rule is invalid or a request was ignored. Never blocks when `stop_hook_active` is set. |
| `subagent-start` | SubagentStart | SubagentStart | Injects the active rules into the subagent |
| `subagent-stop` | SubagentStop | SubagentStop | Saves rule lines from the subagent's final report. Never blocks. |
| `session-end` | SessionEnd | SessionEnd | Deletes state on `clear` or `logout` |

Platform differences to keep in mind:

- Kiro takes a refusal only from exit status 2, so `main.rs` exits with it for a stopped call, and the installed `pre-tool` command lets that one status through.
- Kiro CLI (V3) says whether a call worked in `tool_response_details`, runs Stop once a turn (so a held turn's answer is read with the next message), and hands Stop no reply: it is read from `~/.kiro/sessions/`. `tests/e2e/model.py` speaks its service, through `KIRO_KAS_ENDPOINT`, which Kiro honours only for this machine.

- Codex has no `PostToolUseFailure`. Its shell `tool_response` is the raw output text with no exit code, so failures are recognised by error signatures. The exit status is read from the session transcript.
- Codex rejects some universal output fields on some events. For example, `suppressOutput` is rejected on PreToolUse and PostToolUse. Only emit `hookSpecificOutput.additionalContext`, `systemMessage`, and `decision`/`reason`.
- Codex exports `PLUGIN_ROOT` (and `CLAUDE_PLUGIN_ROOT`) to hooks. Claude Code exports `CLAUDE_PLUGIN_ROOT`.
- On Windows, Claude Code uses PowerShell when Git is not installed, so hooks must not depend on a shell. Codex uses `commandWindows`, run by cmd or PowerShell.
- Claude Code caps injected `additionalContext` at 10,000 characters. `cap_text()` keeps every injection under 9,000.
- Claude Code auto-loads `hooks/hooks.json`. Do not also list it in `.claude-plugin/plugin.json`, or it loads twice.

## Tests

`docs/capabilities.md` is generated: after a change to a harness, run `UPDATE_DOCS=1 cargo test --test capabilities`. `scripts/bench.py` times the hooks.

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
python3 scripts/smoke.py            # manifest hook commands, on this platform
python3 tests/e2e/agents.py claude  # needs the `claude` CLI; `codex` for Codex
```

`tests/common/mod.rs` has `Env` and `Session`, which drive the real hook handlers against a fresh state directory and git project. Add a test there for any behaviour change. `tests/e2e/agents.py` runs a real agent with a scripted model server, and checks what the agent sent to the model.

## Testing hooks by hand

Use a scratch state directory and pipe payloads in:

```bash
export REFLECTOR_DATA_DIR=$(mktemp -d)
cargo build --release
R=target/release/reflector
echo '{"session_id":"s1","cwd":"/tmp/p","prompt":"start"}' | $R hook user-prompt --platform claude
for i in 1 2 3; do
  echo '{"session_id":"s1","cwd":"/tmp/p","hook_event_name":"PostToolUseFailure","tool_name":"Edit","tool_use_id":"t'$i'","tool_input":{"file_path":"a.ts"},"error":"String to replace not found in file."}' \
    | $R hook post-tool --platform claude
done   # the second call, an identical retry, already prints the rule request
echo '{"session_id":"s1","cwd":"/tmp/p","stop_hook_active":false,"last_assistant_message":"Adding rule [p1]: \"When editing with Edit, always Read the file first because old_string was stale.\""}' \
  | $R hook stop --platform claude
$R --session s1 stats
```

## Conventions

- Dependencies: `serde_json` and `regex-automata` only. Ask before adding another.
- Hooks must stay fast (a few milliseconds) and must never block the agent.
- Regular expressions go through `re!` (compiled once, linear time, no lookaround). Use `(?-u:\b)` and `(?-u:\w)` for ASCII word boundaries.
- Every state mutation goes through `Store::update_state()`. Parallel tool calls run their hooks concurrently.
- Redact before writing anything that came from a prompt or tool output (`text::redact`).
- The detector is trained on `data/intent/train.tsv`: `cargo run --release --example train_intent` rewrites `src/intent.bin`. Tune on `dev.tsv` only; `test.tsv` and `test-more.tsv` are for scoring. `cargo test --release --test intent -- --nocapture` prints the figures the README quotes.
- New detection phrases go in `SIGNALS` / `TEXT_FAILURE_SIGNALS` in `detect.rs`. Document them in `skills/reflector/references/mistake-classification.md`.
- New validation checks go in `rules.rs` and `references/rule-validation.md`.

## Releasing

1. Bump `version` in `Cargo.toml`, `.claude-plugin/plugin.json` and `.codex-plugin/plugin.json`, and add a `CHANGELOG.md` entry. `cargo test` fails if the versions differ.
2. Push and let CI finish. Run `scripts/vendor.sh <run-id>` to put that run's binaries into `dist/`, then commit. The marketplaces install from the repository, so this commit is what users get.
3. After merging, publish the GitHub release `vX.Y.Z`. `.github/workflows/release.yml` attaches the binaries and checksums from `dist/`, then installs the plugin from GitHub and runs it in real Claude Code and Codex.

## README style

`README.md` follows the style of [RepoQuiver](https://github.com/kunalmalvi/repoquiver): emoji on headings and the menu. Use emoji without variation selectors (U+FE0F), which would end up in the link names. A heading with an emoji is linked as `#-its-name`.
