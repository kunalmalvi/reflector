---
description: Show or manage the rules Reflector learned in this session (status, list, stats, log, remove, approve, mode, ...)
argument-hint: "[status|list|stats|log|add|remove|approve|reject|revise|dismiss|mode|threshold|export|clear|doctor|help] [args]"
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/dist/reflector:*), Bash("${CLAUDE_PLUGIN_ROOT}/dist/reflector":*), PowerShell(& "${CLAUDE_PLUGIN_ROOT}/dist/reflector":*), PowerShell(${CLAUDE_PLUGIN_ROOT}/dist/reflector:*)
---

The user ran `/reflector $ARGUMENTS`.

Run exactly one command with your shell tool and show its output in a code block. Use `status` when the arguments are empty.

- Bash: `"${CLAUDE_PLUGIN_ROOT}/dist/reflector" --session "${CLAUDE_SESSION_ID}" <arguments>`
- PowerShell: the same command with `& ` in front of it.

Pass the arguments unchanged. Wrap rule text in single quotes. Inside it, write a single quote as `'\''` in Bash and as `''` in PowerShell.

Add no commentary unless the command failed. If it failed, say what to change in one sentence.
