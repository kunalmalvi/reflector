//! Rules the model wrote from the user's words, in whatever language they were typed.
//!
//! Reflector does not understand the sentence. It checks that the words the model quotes are in what
//! the user typed this turn, so that text from a tool, a web page or a paste cannot pass as theirs.

use crate::engine::messages::Quoted;
use crate::engine::RuleSource;
use crate::engine::{add_rule, propose_revision, revise_rule, rule_index};
use crate::memory::sends_elsewhere;
use crate::rules::{live, parse_rule, validate_rule, ParsedRule};
use crate::state::{Config, Mode, PatternStatus, RuleStatus, Source, State};
use crate::text::{overlap, tokenize, truncate};

/// More rules than this from one message are not one person's instructions.
const PER_TURN: usize = 2;
/// Fewer letters and digits than this say nothing about what was asked.
const SHORTEST_QUOTE: usize = 4;

/// The same sentence however it was typed: case, spacing and quotation marks aside.
fn plain(text: &str) -> String {
    let marked: String = text
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '’' | '‘' => '\'',
            '“' | '”' | '„' | '«' | '»' | '「' | '」' | '『' | '』' => '"',
            c => c,
        })
        .collect();
    marked.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

/// Whether `said` is in `prompt`, and if so whether it is at least half of it. Whole words only,
/// where the script has spaces between words.
pub fn heard(said: &str, prompt: &str) -> Option<bool> {
    let (said, prompt) = (plain(said), plain(prompt));
    let said = said.trim_matches(|c: char| !c.is_alphanumeric());
    if letters(said) < SHORTEST_QUOTE {
        return None;
    }
    let inside = |a: Option<char>, b: Option<char>| {
        a.is_some_and(|c| c.is_ascii_alphanumeric()) && b.is_some_and(|c| c.is_ascii_alphanumeric())
    };
    let found = prompt.match_indices(said).any(|(i, found)| {
        !inside(prompt[..i].chars().next_back(), said.chars().next())
            && !inside(said.chars().next_back(), prompt[i + found.len()..].chars().next())
    });
    found.then(|| letters(said) * 2 >= letters(&prompt))
}

/// A rule for a narrower situation is an exception to the old one, not its replacement.
pub fn narrower(old: &str, new: &ParsedRule) -> bool {
    let Some(old) = parse_rule(old) else {
        return false;
    };
    let was = tokenize(&old.situation, 20);
    let now = tokenize(&new.situation, 20);
    now.iter().any(|w| !was.contains(w)) && was.iter().all(|w| now.contains(w))
}

fn current(status: RuleStatus) -> bool {
    matches!(status, RuleStatus::Active | RuleStatus::Proposed)
}

/// The older rule these words change: the one the model names, or one the new text contradicts.
fn replaced(state: &State, quoted: &Quoted, new: &ParsedRule) -> Option<usize> {
    let words = |rule: &ParsedRule| tokenize(&format!("{} {}", rule.situation, rule.guidance), 40);
    let named = quoted
        .replaces
        .as_deref()
        .and_then(|id| rule_index(state, id))
        // A number picked at random must not overwrite an unrelated rule.
        .filter(|&i| parse_rule(&state.rules[i].text).is_some_and(|old| overlap(&words(&old), &words(new)).shared > 0));
    named
        .or_else(|| {
            let conflict = validate_rule(&new.text, &live(&state.rules), None).conflict?;
            rule_index(state, &conflict.1)
        })
        .filter(|&i| {
            let rule = &state.rules[i];
            current(rule.status) && rule.created_turn != state.clock.turn && !narrower(&rule.text, new)
        })
}

/// A rule saved, or why not, for the user to read.
pub struct Heard {
    /// The rule's id when one was added or changed.
    pub id: Option<String>,
    pub note: String,
}

/// Saves one rule written from the user's words. Says nothing when the words are not theirs, or the
/// rule is already there.
pub fn save_quoted(state: &mut State, quoted: &Quoted, cfg: &Config) -> Option<Heard> {
    let turn = state.clock.turn;
    if cfg.mode == Mode::Off || state.last_prompt.turn != turn || !state.last_prompt.typed {
        return None;
    }
    let mostly = heard(&quoted.said, &state.last_prompt.text)?;
    let refused = |errors: Vec<String>| {
        Some(Heard {
            id: None,
            note: format!(
                "a rule from your words was not saved: {}",
                truncate(errors.first().map_or("", String::as_str), 160)
            ),
        })
    };
    let Some(parsed) = parse_rule(&quoted.text) else {
        return refused(validate_rule(&quoted.text, &[], None).errors);
    };
    // Saved already, or a second wording of what this turn saved.
    let words = tokenize(&parsed.text, 40);
    let mut this_turn = state
        .rules
        .iter()
        .filter(|r| current(r.status) && r.created_turn == turn);
    if live(&state.rules).iter().any(|r| r.text == parsed.text)
        || this_turn.clone().count() >= PER_TURN
        || this_turn.any(|r| overlap(&words, &tokenize(&r.text, 40)).coef >= 0.6)
    {
        return None;
    }
    // After a failure the rule may be the model's own lesson, so it stays in this session.
    let failed = state.recent_calls.iter().any(|c| c.turn == turn && c.failed)
        || state
            .mistakes
            .iter()
            .any(|m| m.turn == turn && m.source == Source::Tool);
    let keep = mostly && !failed && !sends_elsewhere(&parsed.text);

    if let Some(old) = replaced(state, quoted, &parsed) {
        let id = state.rules[old].id.clone();
        let held = cfg.mode == Mode::Confirm && state.rules[old].status == RuleStatus::Active;
        let result = if held {
            propose_revision(state, &id, &parsed.text)
        } else {
            revise_rule(state, &id, &parsed.text)
        };
        return match result {
            Ok(res) if held => Some(Heard {
                id: None,
                note: format!(
                    "{id} change proposed from your words (approve with /reflector approve {id}): {}",
                    truncate(&res.rule.text, 140)
                ),
            }),
            Ok(res) => {
                if let Some(i) = rule_index(state, &id) {
                    let rule = &mut state.rules[i];
                    rule.reinstructed_turn = Some(turn);
                    rule.model_revised = !keep;
                    rule.user_words = keep;
                    rule.remember = false;
                }
                state.last_prompt.detected = true;
                Some(Heard {
                    note: format!("{id} changed from your words: {}", truncate(&res.rule.text, 140)),
                    id: Some(id),
                })
            }
            Err(errors) => refused(errors),
        };
    }

    // The correction the prompt hook noticed this turn is answered by this rule.
    let pattern = state
        .patterns
        .iter()
        .rev()
        .find(|p| {
            p.source == Source::Prompt
                && p.last_turn == turn
                && matches!(p.status, PatternStatus::Tracking | PatternStatus::Pending)
        })
        .map(|p| p.id.clone());
    match add_rule(state, &parsed.text, pattern.as_deref(), RuleSource::Auto, cfg) {
        Ok(res) => {
            let id = res.rule.id.clone();
            if let Some(i) = rule_index(state, &id) {
                state.rules[i].user_words = keep;
            }
            state.last_prompt.detected = true;
            let how = if res.rule.status == RuleStatus::Proposed {
                format!("proposed from your words (approve with /reflector approve {id})")
            } else {
                "saved from your words".to_owned()
            };
            Some(Heard {
                note: format!(
                    "{id} {how}: {} (/reflector remove {id} undoes it)",
                    truncate(&res.rule.text, 140)
                ),
                id: Some(id),
            })
        }
        Err(errors) => refused(errors),
    }
}
