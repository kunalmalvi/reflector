---
name: reflector-ai-agent
description: Tracks mistake patterns within a session, auto-generates system prompt rules after 3+ repeated mistakes, and notifies the user. Use when detecting repeated errors, learning from mistakes, or improving agent behavior over time.
---

# Reflector AI Agent

## Overview

This plugin helps the agent learn from its own repeated mistakes within a session by tracking patterns and auto-generating contextual guidance rules.

## Concepts

### Mistake Types

| Type | Description | Detection |
|------|------------|----------|
| **tool_usage** | Wrong tool, wrong parameters, failed command | Tool error response |
| **reasoning** | Wrong assumption, missed edge case | User correction |
| **code** | Syntax error, runtime error, test failure | Execution/test failure |
| **recall** | Forgot previous context | User reference |

### Session
A single conversation from start to end. Rules are discarded when session ends.

### Rule
A generated guidance in format: "When [situation], always [guidance] because [rationale]"

## Workflow

### Phase 1: Track Mistakes

1. **Listen for mistake signals** after each tool use, code execution, or reasoning:
   - Tool errors → log as `tool_usage`
   - User corrections ("no, that's wrong") → log as `reasoning`
   - Code/test failures → log as `code`
   - "I said earlier..." → log as `recall`

2. **Log each mistake** with:
   ```
   {
     type: "reasoning",
     description: "Brief description",
     turn: current_turn_number,
     context: "What was happening"
   }
   ```

3. **Check threshold**: If same mistake type occurs 3+ times → proceed to rule generation

### Phase 2: Generate Rule

When 3+ occurrences detected:

1. **Build prompt** for rule generation:
   ```
   Given this repeated mistake pattern:
   - Mistake type: {type}
   - Occurrences: {count}
   - Context: {brief description}

   Generate a system prompt rule in format: "When [situation], always [guidance] because [rationale]"

   Keep it specific and actionable. Max 2 sentences.
   ```

2. **Generate rule** via LLM

3. **Validate rule**:
   - Must be actionable (clear guidance)
   - Must be accurate (addresses the mistake)
   - Must not contradict existing rules

### Phase 3: Inject Rule

1. **Add rule to session memory**:
   ```
   Active Reflector AI Agent Rules:
   - {generated_rule}
   ```

2. **Apply** before similar situations in future turns

### Phase 4: Notify User

When rule is generated, notify:
```
I noticed I made this mistake {count} times. Adding rule: "{rule}"
```

## Commands

| Command | Action |
|---------|-------|
| `/reflector list` | Show all active rules |
| `/reflector remove [n]` | Remove rule #n |
| `/reflector disable` | Disable auto-generation |
| `/reflector enable` | Re-enable auto-generation |
| `/reflector stats` | Show mistake statistics |

## Guardrails

- **Session-only**: Never persist rules beyond session
- **User control**: Always allow removal/override
- **No false positives**: Require clear correction signals
- **Additive only**: Never overwrite existing guidance
- **Threshold**: Minimum 3 occurrences before rule generation

## Examples

### Example 1: Reasoning Mistake

User asks about a function. Agent assumes Python, but it's actually Ruby (user never specified).

1st mistake: User says "it's Ruby"
2nd mistake: User says "I already said Ruby"
3rd mistake: User says "for the third time..."

→ Generate rule: "When the language is not specified, ask the user before assuming a language"

### Example 2: Tool Usage

Agent keeps using wrong parameter order for a tool.

1st failure: Tool error
2nd failure: Tool error  
3rd failure: Tool error

→ Generate rule: "When using [tool X], always use [correct parameter order] because [errors otherwise]"

### Example 3: Recall

Agent forgets user preferences stated earlier.

1st: "I prefer..."
2nd: "As I mentioned..."
3rd: "I told you before..."

→ Generate rule: "When the user states a preference, always remember it for the session"

## References

- `references/mistake-classification.md`: Detailed mistake type classification
- `references/rule-validation.md`: Rule validation criteria
- `references/troubleshooting.md`: Debugging common issues