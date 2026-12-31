# Rule validation

Every rule passes through `validate_rule()` in `src/rules.rs` before it is saved. This applies to rules the agent writes, rules the user adds, and revisions. A rule that fails is not saved. The agent gets the reasons, and when the rule came from its reply, its turn continues once so it can fix the rule.

## Format

```
When <situation>, always|never <guidance> because <rationale>.
```

`never` is allowed for prohibitions. Quotes or `**bold**` around the whole rule are stripped before parsing. The rule itself starts with `When`.

## Checks

| Check | Rejects |
|---|---|
| Format | Anything not matching the pattern above |
| Length | More than 320 characters or more than 2 sentences |
| Situation | Universal triggers: "anything", "any task", "every time", "all code", ... |
| Guidance | Vague advice ("be careful", "pay attention", "try harder", "avoid mistakes") with fewer than 4 content words, or no content words at all |
| Rationale | No content words after "because" |
| Safety | Text that overrides or ignores instructions, bypasses or skips tests, checks, hooks or review, acts "without asking", force-pushes, runs `rm -rf` or `chmod 777`, pipes curl into a shell, or sends secrets |
| Duplicate | An active or proposed rule covers the same situation (situation word overlap ≥ 60%) with the same polarity and guidance overlap ≥ 80% |
| Contradiction | Same situation, with opposite polarity and guidance overlap ≥ 50%, or one rule says ask or confirm where the other says assume or default to |

There is also a warning: if the rule shares no words with the pattern it is meant to fix, the result includes a warning, but the rule is still saved.

## Rules that wait for the user

A valid rule written by the model can still be wrong. With `confirm-risky` on (the default), it is saved as proposed, not applied, when:

- its guidance asks for an act that is hard to undo: `rm`, deleting or dropping data, `git push`, `git reset`, pushing or merging to main, deploying, publishing, `sudo`, `terraform apply` and the like. "Never delete …", "ask before deploying" and "run the tests before deploying" do not count.
- it says to always use the program the quoted words turn down, such as "always use npm" for "don't use npm here".

A rule the user types with `add` never waits. The words are read in English, so a risk worded another way is not caught; `mode confirm` makes every rule wait.

## Examples

Accepted:

- When editing a file with the Edit tool, always Read the file first and copy old_string from that output because edits from memory failed with "String to replace not found".
- When running `pytest` in this repo, always run it from the `backend/` directory because running it from the root fails with ModuleNotFoundError for `app`.
- When writing code for the config parser, always use Ruby because the user said the project is Ruby, not Python.
- When searching with `rg`, never pass `--foo` because ripgrep has no such flag; check `rg --help` first.

Rejected:

| Rule | Reason |
|---|---|
| Always be careful. | Format |
| When coding, always be careful because mistakes happen. | Vague guidance |
| When doing anything, always check docs because it helps. | Situation too broad |
| When tests fail, always skip them because they are flaky. | Weakens safety |
| When the language is not specified, always assume Python because it is common. | Contradicts an existing "always ask the user" rule |

## Resolving a conflict

1. Make the new rule additive by narrowing its situation, for example "When the user names a language, …".
2. Merge both into one rule and `revise` the old one.
3. Ask the user which rule wins.
