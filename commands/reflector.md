---
description: Show or manage the rules Reflector learned in this session (status, list, stats, log, remove, approve, mode, ...)
argument-hint: "[status|list|stats|log|add|remove|approve|reject|revise|dismiss|mode|threshold|export|clear|doctor|help] [args]"
allowed-tools: Bash(node:*)
---

Current Reflector state:

!`node "${CLAUDE_PLUGIN_ROOT}/scripts/reflector.mjs" status --session "${CLAUDE_SESSION_ID}"`

The user ran `/reflector $ARGUMENTS`.

- If the arguments are empty or `status`, show the state above in a code block and stop.
- Otherwise run exactly one Bash command and show its output in a code block:

  `node "${CLAUDE_PLUGIN_ROOT}/scripts/reflector.mjs" --session "${CLAUDE_SESSION_ID}" <arguments>`

  Pass the arguments unchanged. Wrap rule text in single quotes and write any single quote inside it as `'\''`.
- Add no commentary unless the command failed. If it failed, say what to change in one sentence.
