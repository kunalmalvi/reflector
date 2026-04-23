# Reflector AI Agent

A Codex/Claude Code plugin that helps the agent learn from its own repeated mistakes within a session by auto-generating system prompt rules.

## Why Reflector AI Agent?

The agent sometimes makes the same mistake repeatedly within a session:
- **Wrong parameter order** for a tool
- **Missed edge case** the user has to point out
- **Wrong assumption** (e.g., assumes Python when user uses Ruby)
- **Forgets preferences** the user mentioned earlier

Each time it fails, the user corrects it—but the agent doesn't learn within that session. Reflector AI Agent fixes this by tracking mistake patterns and generating guidance rules after 3+ repeated mistakes.

## Features

| Feature | Description |
|---------|-------------|
| **Mistake Tracking** | Classifies mistakes as tool_usage, reasoning, code, or recall |
| **Auto-Rule Generation** | Creates contextual guidance after 3+ repeated mistakes |
| **Session-Only** | Rules apply only to current conversation, never persisted |
| **User Control** | Full visibility and control over generated rules |
| **Notifications** | Informs user when rules are generated |

## Installation

### For Claude Code

#### Option 1: Via Plugin Marketplace

1. Open Claude Code settings
2. Navigate to Plugins
3. Search for "Reflector AI Agent"
4. Click Install

#### Option 2: Manual Installation

```bash
# Create plugin directory
mkdir -p ~/.claude/plugins/cache/kunalmalvi/self-reflector

# Clone this repository
git clone https://github.com/kunalmalvi/reflector-ai-agent.git ~/.claude/plugins/cache/kunalmalvi/self-reflector

# Or symlink your local development copy
ln -s /path/to/ai-assist ~/.claude/plugins/cache/kunalmalvi/self-reflector
```

#### Option 3: Via installed_plugins.json

Add to your `~/.claude/plugins/installed_plugins.json`:

```json
{
  "version": 2,
  "plugins": {
    "self-reflector@kunalmalvi": [
      {
        "scope": "user",
        "installPath": "C:\\Users\\YourName\\.claude\\plugins\\cache\\kunalmalvi\\self-reflector",
        "version": "0.0.1",
        "installedAt": "2026-04-23T00:00:00.000Z"
      }
    ]
  }
}
```

### For Codex

```bash
# Copy to Codex plugins directory
cp -r .codex-plugin ~/codex-plugins/self-reflector/
cp -r skills/self-reflector ~/codex-plugins/self-reflector/skills/
```

## Quick Start

Once installed, the plugin activates automatically. Just work normally—when you correct the agent 3+ times for the same type of mistake, it will:

1. Detect the repeated pattern
2. Generate a contextual rule
3. Inject it into session memory
4. Notify you:

```
I noticed I made this mistake 3 times. Adding rule:
"When language is not specified, always ask the user because
assuming a language leads to errors."
```

## Commands

Use these slash commands to control the plugin:

| Command | Description |
|---------|-------------|
| `/reflector list` | Show all active rules for this session |
| `/reflector remove [n]` | Remove rule #n from active rules |
| `/reflector disable` | Disable auto-generation for this session |
| `/reflector enable` | Re-enable auto-generation for this session |
| `/reflector stats` | Show mistake statistics for this session |
| `/reflector clear` | Clear all mistakes and rules |

## How It Works

### Mistake Detection

The plugin listens for these signals:

| Mistake Type | Signal | Example |
|--------------|--------|----------|
| `tool_usage` | Tool error response | Wrong parameters, wrong tool |
| `reasoning` | User correction | "No, that's wrong because..." |
| `code` | Execution/test failure | Syntax error, runtime crash |
| `recall` | User reference to prior context | "I told you this earlier..." |

### Rule Generation Flow

```
Turn 1-2: Mistake detected → Log mistake with context
Turn 3:   Threshold reached → Generate rule via LLM
         ↓
         Validate rule (actionable? accurate? not contradictory?)
         ↓
         Inject into session memory → Notify user
Turn 4+:  Apply rule before similar situations
```

### Rule Format

Generated rules follow this format:

```
"When [situation], always [guidance] because [rationale]"
```

**Example rules:**

- `When language is not specified, always ask the user because assuming leads to errors.`
- `When using regex with user input, always escape special characters first because unescaped input causes injection.`
- `When the user states a preference, always remember it for the session because repeating questions frustrates users.`

## Examples

### Example 1: Language Assumption

```
You: Create a function to parse this config
Agent: [assumes Python, writes Python code]
You: It's Ruby, not Python
Agent: [assumes Python again]
You: I already said Ruby. For the third time...
Agent: → Generates rule: "When language unspecified, always ask user"
```

### Example 2: Wrong Tool Parameters

```
You: Fetch this URL
Agent: [uses wrong curl syntax]
Agent: [tool error - wrong parameter order]
Agent: [same error again]
Agent: [same error third time]
Agent: → Generates rule: "When using curl, always use -X before URL"
```

### Example 3: Forgetting Preferences

```
You: I prefer using TypeScript strict mode
Agent: [acknowledges]
You: [later discussing types]
Agent: [ignores preference]
You: As I mentioned earlier, TypeScript strict mode...
Agent: [ignores again]
Agent: [mentions preference a third time]
Agent: → Generates rule: "When user states preference, always remember it"
```

## Configuration

### Adjusting Threshold

By default, rules generate after 3 mistakes. To adjust, add to your plugin config:

```json
{
  "self-reflector": {
    "threshold": 3
  }
}
```

### Enabling/Disabling Types

To disable tracking certain mistake types:

```json
{
  "self-reflector": {
    "track": {
      "tool_usage": true,
      "reasoning": true,
      "code": true,
      "recall": true
    }
  }
}
```

## Reference

### Files

```
reflector-ai-agent/
├── .codex-plugin/              # Codex plugin
│   ├── plugin.json            # Main manifest
│   ├── .app.json             # App metadata
│   └── assets/
│       ├── app-icon.png
│       └── app-icon.svg
├── .claude-plugin/             # Claude Code plugin
│   └── plugin.json           # Simple manifest
├── skills/reflector-ai-agent/     # Shared skill
│   ├── SKILL.md             # Main skill file
│   └── references/
│       ├── mistake-classification.md
│       ├── rule-validation.md
│       └── troubleshooting.md
└── docs/brainstorms/         # Requirements doc
```

### Skill Triggers

This skill activates when user messages contain:
- Corrections or negations ("no", "wrong", "actually not")
- References to prior context ("as I said", "I told you", "earlier")
- The slash commands (`/reflector *`)

### Limitations

- **Session-only**: Rules are lost when the session ends
- **No external storage**: All state is in-memory
- **Threshold**: Minimum 3 mistakes to trigger (prevents false positives)

## Troubleshooting

### Rules Not Generating

1. Check `/reflector stats` — are mistakes being logged?
2. Ensure corrections are explicit (not neutral information)
3. Try `/reflector enable` if accidentally disabled

### Too Many Rules

- Rules are likely too generic
- Check mistake classification in `references/mistake-classification.md`

### Rules Not Applying

- Rules persist only in session memory
- If context window overflows, rules may be lost

**Full troubleshooting guide:** See `skills/self-reflector/references/troubleshooting.md`

## Contributing

1. Fork the repository
2. Create a feature branch
3. Make changes
4. Update documentation
5. Submit a pull request

## License

MIT License — see [LICENSE](LICENSE) for details.

## Credits

- Built by [Kunal Malvi](https://github.com/kunalmalvi)
- Inspired by self-improving AI systems