# Mistake Classification

Detailed classification of mistake types and their detection patterns.

## Mistake Types

### tool_usage

Wrong tool selection, wrong parameters, or failed command execution.

| Subtype | Description | Detection |
|---------|------------|----------|
| wrong_tool | Used wrong tool for task | Tool produces wrong output |
| wrong_params | Correct tool, wrong parameters | Tool error message |
| wrong_order | Correct tool, parameters in wrong order | Tool error / unexpected output |
| missing_param | Required parameter omitted | Tool error about missing required param |

**Detection signals:**
- Tool returns error code
- Tool returns unexpected message
- User says "use X tool instead"
- User says "the command syntax is wrong"

### reasoning

Wrong assumptions, missed edge cases, flawed logic.

| Subtype | Description | Detection |
|---------|------------|----------|
| wrong_assumption | Assumed something incorrect | User correction with correct info |
| missed_edge | Didn't consider edge case | Code fails on edge case |
| flawed_logic | Logic chain has error | User identifies flaw |
| premature | Assumed success without verification | Action fails silently |

**Detection signals:**
- User says "no, actually..."
- User says "that doesn't work because..."
- User provides correction
- User explains what was missed

### code

Syntax, runtime, or logical errors in generated code.

| Subtype | Description | Detection |
|---------|------------|----------|
| syntax | Language syntax error | Compiler/parser error |
| runtime | Code crashes | Execution error |
| api_wrong | Wrong API usage | API error response |
| logic_bug | Logic produces wrong output | Test/user identifies bug |

**Detection signals:**
- Compiler output shows syntax error
- Runtime error in execution
- Test suite fails
- User says "there's a bug"

### recall

Forgot or ignored previous context.

| Subtype | Description | Detection |
|---------|------------|----------|
| forgot_preference | Forgot stated preference | User references earlier |
| forgot_context | Forgot earlier discussion | User says "as I said before" |
| ignored_example | Ignored user's example | User shows earlier example |
| contradicted | Contradicted earlier statement | User points out contradiction |

**Detection signals:**
- User says "I already told you..."
- User says "as I mentioned earlier..."
- User quotes earlier message
- User says "I specifically said..."

## Detection Priority

When multiple signals appear, prioritize:

1. **code** (clearest signal - execution failure)
2. **tool_usage** (clear signal - tool error)
3. **recall** (user explicitly references prior)
4. **reasoning** (user provides correction)

## Similarity Matching

Two mistakes are "same type" if:
- Same type category, AND
- Similar situation/context (determined by keyword matching)

Example similarity groups:
- "wrong_tool:regex" + "wrong_tool:json" = same (both wrong_tool)
- "reasoning:language" + "reasoning:format" = different (different contexts)