# What each tool lets Reflector do

Written from `src/harness.rs` by `tests/capabilities.rs`. Do not edit by hand.

| Tool | Run with the real program | Sees your messages | Adds text with your message | Adds text before a tool call | Learns from a confirmed fix | Reads the whole turn | Holds a turn to ask for a rule | Shows you a "saved" notice |
|---|---|---|---|---|---|---|---|---|
| Claude Code | yes | yes | yes | yes | yes | yes | yes | yes |
| Codex CLI | yes | yes | yes | yes | yes | yes | yes | yes |
| Gemini CLI | yes | yes | yes | no, after it | no | yes | yes | yes |
| Antigravity CLI | yes | yes | yes | no, after it | yes | yes | yes | no |
| GitHub Copilot CLI | yes | yes | yes | yes | yes | yes | yes | yes |
| Qwen Code | yes | yes | yes | yes | yes | yes | yes | yes |
| JetBrains Junie CLI | yes | yes | yes | yes | yes | last reply only | yes | yes |
| Goose | yes | yes | no | by refusing it once | yes | last reply only | yes | no |
| Crush | yes | no | no | yes | no | last reply only | no | no |
| OpenCode | yes | yes | yes | yes | yes | yes | yes | no |
| Kilo Code | yes | yes | yes | yes | yes | yes | yes | no |
| Pi | yes | yes | yes | yes | yes | yes | yes | yes |
| OpenClaw | yes | yes | yes | yes | yes | yes | yes | no |
| Cline | yes | yes | yes | yes | yes | yes | yes | no |
| DeepSeek Harness | yes | yes | yes | yes | yes | yes | yes | no |
| Grok Build | yes | yes | no | yes | yes | last reply only | yes | yes |
| OpenHands | yes | yes | yes | by refusing it once | yes | yes | yes | no |
| Hermes Agent | yes | yes | yes | by refusing it once | yes | yes | yes | no |
| Cursor | no | yes | no | no, after it | yes | yes | yes | no |
| Devin | no | yes | yes | no, after it | no | last reply only | yes | no |
| Kiro | yes | yes | yes | no, after it | yes | yes | yes | no |
| Augment | no | yes | no | no, after it | no | last reply only | no | yes |
| Amp | no | yes | yes | yes | yes | yes | yes | yes |
| Factory Droid | no | yes | yes | no, after it | no | last reply only | yes | yes |

- Claude Code and Codex CLI are plugins. The others are set up with `reflector install <name>`.
- "Run with the real program" means CI installs Reflector into the tool and checks that a rule is asked for, saved, applied and given to the next session. A scripted stand-in plays the AI model.
- Kiro was run as the CLI with engine V3, not as the IDE or Kiro Web.
- Where a column says no, Reflector uses the next event the tool does accept, or leaves that feature out.
