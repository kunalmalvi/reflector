# Troubleshooting

Common issues and solutions.

## Rule Generation Issues

### Problem: Rules too generic

**Symptom**: Generated rules apply to everything
**Cause**: Mistake context too vague
**Fix**: Be more specific when logging mistake context

### Problem: Rules contradict each other

**Symptom**: Multiple rules with opposing guidance
**Cause**: Different mistake types generating conflicting rules
**Fix**: Review active rules before adding new one

### Problem: Too many rules generated

**Symptom**: Rule list grows indefinitely
**Cause**: Threshold too low (3 is correct)
**Fix**: Ensure same-type detection is accurate before triggering

## Detection Issues

### Problem: False positive corrections

**Symptom**: User provides info, not correction, triggers detection
**Cause**: Misinterpreting neutral feedback as correction
**Fix**: Require explicit correction language ("no", "wrong", "actually not")

### Problem: Not detecting mistakes

**Symptom**: User says same thing multiple times, no detection
**Cause**: Context matching too strict
**Fix**: Relax similarity matching to same category

## Session Issues

### Problem: Rules persist across sessions

**Symptom**: Rules appear in new conversation
**Cause**: In-memory storage persisting
**Fix**: Clear rule list on session start/end

### Problem: Rules lost mid-session

**Symptom**: Rules disappear, repeats happen
**Cause**: Context window overflow
**Fix**: Re-add rules when detected in conversation history

## Debug Commands

| Command | Shows |
|---------|-------|
| `/reflector stats` | All mistake counts |
| `/reflector list` | All active rules |
| Debug mode | Full mistake log |

## Getting Help

If issues persist:
1. Run `/reflector stats` to see mistake data
2. Run `/reflector list` to see rules
3. Consider disabling with `/reflector disable`
4. Report issue with reproduction steps