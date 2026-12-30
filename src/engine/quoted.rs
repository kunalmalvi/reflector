//! Rules the model wrote from the user's words, in whatever language they were typed.
//!
//! Reflector does not understand the sentence. It checks that the words the model quotes are in what
//! the user typed this turn, so that text from a tool, a web page or a paste cannot pass as theirs.

use crate::engine::messages::Quoted;
use crate::engine::{add_rule, propose_revision, revise_rule, rule_index, RuleSource};
use crate::memory::sends_elsewhere;
use crate::rules::{live, parse_rule, validate_rule, ConflictKind, ParsedRule};
use crate::state::{Config, MistakeType, Mode, PatternStatus, RuleStatus, Source, State};
use crate::text::{overlap, tokenize, truncate};

/// More rules than this from one message are not one person's instructions.
const PER_TURN: usize = 2;
/// Less than this says nothing about what was asked. A Chinese or Japanese character counts twice.
const SHORTEST_QUOTE: usize = 4;

/// Scripts written without spaces between words, or with endings joined to them.
fn joins_words(c: char) -> bool {
    matches!(c,
        '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1100}'..='\u{11FF}' | '\u{1780}'..='\u{17FF}'
        | '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{3FFFF}')
}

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

/// The stretches of `text` between quotation marks: somebody else's words, as often as not.
fn quotations(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for mark in ['"', '\''] {
        let mut open = None;
        for (i, _) in text.match_indices(mark) {
            let before = text[..i].chars().next_back();
            let after = text[i + 1..].chars().next();
            // An apostrophe sits inside a word; a single quotation mark does not.
            let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            match open {
                None if mark == '"' || edge(before) => open = Some(i),
                Some(start) if mark == '"' || edge(after) => {
                    spans.push((start, i));
                    open = None;
                }
                _ => {}
            }
        }
    }
    spans
}

/// Whether `said` is in `prompt`, and if so whether it is at least half of it. Whole words only,
/// where the script puts spaces between words, and not from a quotation inside the message.
pub fn heard(said: &str, prompt: &str) -> Option<bool> {
    let unquoted: Vec<&str> = prompt.lines().filter(|l| !l.trim_start().starts_with('>')).collect();
    let (said, prompt) = (plain(said), plain(&unquoted.join("\n")));
    let said = said.trim_matches(|c: char| !c.is_alphanumeric());
    let weight: usize = said
        .chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| 1 + usize::from(joins_words(c)))
        .sum();
    if weight < SHORTEST_QUOTE {
        return None;
    }
    let cut = |a: Option<char>, b: Option<char>| {
        let spaced = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() && !joins_words(c));
        spaced(a) && spaced(b)
    };
    let spans = quotations(&prompt);
    let found = prompt.match_indices(said).any(|(i, found)| {
        let end = i + found.len();
        !cut(prompt[..i].chars().next_back(), said.chars().next())
            && !cut(said.chars().next_back(), prompt[end..].chars().next())
            && !spans.iter().any(|&(open, close)| open < i && end <= close)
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

/// How far two rules are about the same situation, and ask for the same thing.
fn alike(a: &ParsedRule, b: &ParsedRule) -> (f64, f64) {
    let of = |x: &str, y: &str| overlap(&tokenize(x, 20), &tokenize(y, 20)).coef;
    (of(&a.situation, &b.situation), of(&a.guidance, &b.guidance))
}

/// The older rule these words change: the one the model names, or one the new text simply reverses.
/// Anything less certain must not overwrite a rule.
fn replaced(state: &State, quoted: &Quoted, new: &ParsedRule) -> Option<usize> {
    let changes = |i: usize, named: bool| {
        let rule = &state.rules[i];
        current(rule.status)
            && rule.created_turn != state.clock.turn
            && !narrower(&rule.text, new)
            && parse_rule(&rule.text).is_some_and(|old| {
                let (situation, guidance) = alike(&old, new);
                if named {
                    situation >= 0.6
                } else {
                    old.polarity != new.polarity && situation >= 0.8 && guidance >= 0.8
                }
            })
    };
    match &quoted.replaces {
        Some(id) => rule_index(state, id).filter(|&i| changes(i, true)),
        None => (0..state.rules.len()).find(|&i| changes(i, false)),
    }
}

/// A rule saved, or why not, for the user to read.
pub struct Heard {
    /// The rule's id when one was added or changed.
    pub id: Option<String>,
    pub note: String,
}

fn refused(reason: &str) -> Option<Heard> {
    Some(Heard {
        id: None,
        note: format!("a rule from your words was not saved: {}", truncate(reason, 200)),
    })
}

/// Saves one rule written from the user's words. `removed` is what the user removed from this
/// project. Says nothing when the words are not theirs, or the rule is already there.
pub fn save_quoted(state: &mut State, quoted: &Quoted, removed: &[String], cfg: &Config) -> Option<Heard> {
    let turn = state.clock.turn;
    if cfg.mode == Mode::Off || !cfg.smart || !cfg.tracks(MistakeType::Recall) || state.last_prompt.turn != turn {
        return None;
    }
    let mostly = heard(&quoted.said, &state.last_prompt.text);
    if !state.last_prompt.typed {
        return match mostly.filter(|_| state.last_prompt.pasted) {
            Some(_) => {
                refused("a message over 300 characters or 3 lines is taken for a paste; /reflector add saves it")
            }
            None => None,
        };
    }
    let mostly = mostly?;
    let Some(parsed) = parse_rule(&quoted.text) else {
        let errors = validate_rule(&quoted.text, &[], None).errors;
        return refused(errors.first().map_or("", String::as_str));
    };
    let was_removed = removed.contains(&parsed.text)
        || state.undone.contains(&parsed.text)
        || state
            .rules
            .iter()
            .any(|r| r.text == parsed.text && matches!(r.status, RuleStatus::Removed | RuleStatus::Rejected));
    if was_removed {
        return refused("you removed this rule before; /reflector add brings it back");
    }
    // After a failure the rule may be the model's own lesson, so it stays in this session.
    let failed = state.failed_turn == turn
        || state
            .mistakes
            .iter()
            .any(|m| m.turn == turn && m.source == Source::Tool);
    let keep = mostly && !failed && !sends_elsewhere(&parsed.text);

    // The same instruction, already written this turn: the user's words now stand behind it.
    let same = state.rules.iter().position(|r| {
        current(r.status)
            && r.created_turn == turn
            && parse_rule(&r.text).is_some_and(|old| {
                let (situation, guidance) = alike(&old, &parsed);
                old.polarity == parsed.polarity && (guidance >= 0.8 || guidance >= 0.6 && situation >= 0.6)
            })
    });
    if let Some(i) = same {
        if keep {
            state.rules[i].user_words = true;
            state.rules[i].model_revised = false;
        }
        return None;
    }
    let from_words = state
        .rules
        .iter()
        .filter(|r| r.created_turn == turn && current(r.status))
        .count();
    if from_words >= PER_TURN || live(&state.rules).iter().any(|r| r.text == parsed.text) {
        return None;
    }

    if let Some(old) = replaced(state, quoted, &parsed) {
        let id = state.rules[old].id.clone();
        let before = state.rules[old].text.clone();
        let held = cfg.mode == Mode::Confirm && state.rules[old].status == RuleStatus::Active;
        let result = if held {
            propose_revision(state, &id, &parsed.text)
        } else {
            revise_rule(state, &id, &parsed.text)
        };
        return match result {
            Ok(_) if held => Some(Heard {
                id: None,
                note: format!(
                    "{id} change proposed from your words (approve with /reflector approve {id}): {}",
                    truncate(&parsed.text, 140)
                ),
            }),
            Ok(res) => {
                if let Some(i) = rule_index(state, &id) {
                    let rule = &mut state.rules[i];
                    rule.reinstructed_turn = Some(turn);
                    rule.model_revised = !keep;
                    rule.user_words = keep;
                    rule.remember = false;
                    // A wording the project is not to have neither replaces its copy nor counts
                    // against it.
                    rule.revised_text_pending &= keep;
                }
                state.last_prompt.detected = true;
                Some(Heard {
                    note: format!(
                        "{id} changed from your words: {} (was: {})",
                        truncate(&res.rule.text, 140),
                        truncate(&before, 100)
                    ),
                    id: Some(id),
                })
            }
            Err(errors) => refused(errors.first().map_or("", String::as_str)),
        };
    }

    // Already covered by an older rule.
    if validate_rule(&parsed.text, &live(&state.rules), None)
        .conflict
        .is_some_and(|(kind, _)| kind == ConflictKind::Duplicate)
    {
        return None;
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
        Err(errors) => refused(errors.first().map_or("", String::as_str)),
    }
}
