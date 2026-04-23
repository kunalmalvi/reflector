# Rule Validation

Criteria for validating generated rules before injection.

## Validation Checklist

For each generated rule, verify:

### Must Have

- [ ] **Actionable**: Clear, specific guidance that can be followed
- [ ] **Accurate**: Correctly addresses the mistake pattern
- [ ] **Concise**: Max 2 sentences

### Must Not

- [ ] **Contradict existing rules**: Check against active rules
- [ ] **Contradict core instructions**: Don't override system prompts
- [ ] **Too broad**: Rule should apply to specific situation
- [ ] **Too narrow**: Rule should be reusable within similar contexts

### Should Have

- [ ] **Rationale**: Brief explanation of why
- [ ] **Specificity**: Named tool/pattern/situation when applicable

## Validation Examples

### Good Rules

✓ "When reading file sizes, always use os.path.getsize() because os.path.getsize() is more reliable than parsing ls output"

✓ "When the user specifies a language, always use that language instead of assuming"

✓ "When using regex with user input, always escape special characters first because unescaped input can cause injection"

### Bad Rules (with fixes)

✗ "Always be careful" 
→ Too vague, not actionable

✗ "Never make mistakes"
→ Not specific, no guidance

✗ "When using any tool, always check documentation first"
→ Too broad

## Contradiction Check

Before adding a rule, check against existing:

```
Existing: "When language unspecified, ask user"
New: "When language unspecified, assume Python"

CONTRADICTION - do not add
```

Resolution options:
1. Refine the new rule to be additive
2. Combine into more specific rule
3. Ask user which takes precedence

## Fallback

If validation fails, generate new rule instead of adding invalid one.
Notify user: "I couldn't generate a valid rule for this pattern."