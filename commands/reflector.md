---
description: Show or manage the rules Reflector learned in this session (status, list, stats, log, remove, approve, mode, ...)
argument-hint: "[status|list|stats|log|add|remove|approve|reject|revise|dismiss|mode|threshold|smart|export|clear|doctor|help] [args]"
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/dist/reflector:*), Bash("${CLAUDE_PLUGIN_ROOT}/dist/reflector":*)
---

The user ran `/reflector $ARGUMENTS`.

Reflector's hook has normally run the command already. If your context has a `[Reflector]` message saying so, show its output in a code block and stop. Do not run the command again.

Only if there is no such message, run it with your shell tool and show the output. Use `status` when the arguments are empty.

- Bash: `"${CLAUDE_PLUGIN_ROOT}/dist/reflector" --session "${CLAUDE_SESSION_ID}" <arguments>`
- PowerShell: `& "${CLAUDE_PLUGIN_ROOT}/dist/reflector.exe" --session "${CLAUDE_SESSION_ID}" <arguments>`

Pass the arguments unchanged. Wrap rule text in single quotes.
Add no commentary unless the command failed. If it failed, say what to change in one sentence.
