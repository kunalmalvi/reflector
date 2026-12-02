# Self-Reflecting Agent Plugin - Requirements

> Status: implemented in 0.1.0. A few details differ from this draft. The agent writes the rule in its reply and the `Stop` hook saves it, because hooks cannot call an LLM themselves. `/reflector allow` became `/reflector mode auto|confirm|off`. Rules that keep failing are revised automatically. Since 0.4.0, opt-in project memory (off by default) keeps rules that proved themselves for later sessions. That is a deliberate, user-enabled exception to the "no cross-session persistence" non-requirement. See the README for the behaviour as built.

## Overview

A plugin that helps the agent learn from its own repeated mistakes within a session by auto-generating system prompt rules that guide future behavior in the same conversation.

## Problem

The agent sometimes makes the same mistake repeatedly within a session (e.g., wrong parameter order, missed edge case, wrong assumption). Each time it fails, the user points it out, but the agent doesn't learn from its pattern of mistakes within that session.

## Solution

Track mistake patterns in real-time. After detecting a repeated mistake (3+ occurrences), auto-generate a contextual system prompt rule that gets injected into the session's guidance, preventing future iterations of the same error.

## Definitions

### Session
A single conversation context from start to end. Rules persist for the duration of the conversation and are discarded when the session ends. A session ends when:
- User explicitly starts a new conversation
- Agent is restarted or context is cleared
- Conversation exceeds the context window and is summarizable (rules persist if summary preserves them)

### Mistake Types

| Type | Description | Detection Method |
|------|-------------|------------------|
| **Tool Usage** | Wrong tool, wrong parameters, failed command execution | Tool error response codes, explicit failure messages |
| **Reasoning** | Wrong assumption, missed edge case, flawed logic chain | User correction ("no, actually", "that's wrong because...") |
| **Code** | Syntax error, runtime error, incorrect API usage | Execution failure, test failure, compiler error |
| **Recall** | Forgot previous context, ignored earlier decision | User reference to prior discussion ("as I said before...") |

### Rule
A contextual system prompt guidance in format: "When [situation], always [guidance] because [rationale]"
- **Situation**: Trigger condition (e.g., "using regex with user input")
- **Guidance**: Required action (e.g., "escape special characters first")
- **Rationale**: Brief reason (e.g., "prevents injection attacks")

## Requirements

### 1. Mistake Tracking (Core)

1.1. Log every detected mistake with:
- Timestamp (conversation turn number)
- Mistake type (from table above)
- Brief description of the mistake
- User correction context (if available)

1.2. Maintain a rolling count per mistake type within session
- Count resets on new session
- No external storage required

1.3. Detect repeated patterns:
- Trigger threshold: 3+ occurrences of same mistake type within session
- Same type = same category + similar situation

### 2. Rule Generation

2.1. On 3rd occurrence, generate rule using LLM with prompt:
```
Given this repeated mistake pattern:
- Mistake type: {type}
- Occurrences: {count}
- Context: {brief description of situation}

Generate a system prompt rule in format: "When [situation], always [guidance] because [brief rationale]"

Keep it specific and actionable. Max 2 sentences.
```

2.2. Validate rule before injection:
- Must be actionable (clear guidance)
- Must be accurate (correctly addresses the mistake)
- Must not contradict existing rules

2.3. Store generated rule in session context

### 3. Rule Injection

3.1. Inject generated rule into session's working memory
- Do not persist beyond session
- Additive only (never overwrite existing guidance)

3.2. Apply rule automatically to future relevant situations
- Agent checks active rules before similar contexts

### 4. User Visibility

4.1. Notify user when rule is generated:
```
I noticed I made this mistake {count} times. Adding rule: "{rule}"
```

4.2. Allow user to override or remove rules:
- `/reflector remove` - remove specific rule
- `/reflector list` - show all active rules
- `/reflector allow` - approve rule generation (default: on)

4.3. Display active rules on demand via slash command

### Non-Requirements

- No cross-session persistence
- No automatic sharing of rules between projects
- No external storage required
- No automatic rule export/import

## Success Criteria

1. Agent detects repeated mistake patterns (3+) within a session
2. Generates contextual rules that are specific and actionable
3. Rules demonstrably reduce mistake recurrence
4. User has visibility and control over generated rules
5. Rules apply only to current session

## Timeline

MVP: 1-2 days
- Mistake tracking and detection
- Rule generation with LLM
- User notification
- Basic slash commands (/reflector)