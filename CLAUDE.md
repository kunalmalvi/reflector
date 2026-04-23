# CLAUDE.md - Developer Guide

This plugin works for both Codex and Claude Code.

## Plugin Structure

```
ai-assist/
├── .codex-plugin/           # Codex plugin config
│   ├── plugin.json         # Codex manifest
│   ├── .app.json           # App config
│   └── assets/
│       └── app-icon.png
├── .claude-plugin/          # Claude Code plugin config
│   └── plugin.json         # Claude Code manifest
├── skills/reflector-ai-agent/   # Shared skill (works for both)
│   ├── SKILL.md
│   └── references/
│       ├── mistake-classification.md
│       ├── rule-validation.md
│       └── troubleshooting.md
└── docs/brainstorms/
    └── self-reflecting-agent-requirements.md
```

## Key Differences

| Aspect | Codex | Claude Code |
|--------|-------|-------------|
| Config dir | `.codex-plugin/` | `.claude-plugin/` |
| Config file | `plugin.json` | `plugin.json` |
| Skill dir | `skills/` | `skills/` |

The skill (`skills/reflector-ai-agent/SKILL.md`) works for both platforms.

## Development

1. Edit `.codex-plugin/plugin.json` for Codex-specific config
2. Edit `.claude-plugin/plugin.json` for Claude Code config
3. Edit `skills/reflector-ai-agent/SKILL.md` for the main skill (shared)

## Testing

Copy the plugin dirs to your test environment and restart the agent.

## Publishing

1. Update version in both `plugin.json` files
2. Update README with install instructions
3. Package for distribution