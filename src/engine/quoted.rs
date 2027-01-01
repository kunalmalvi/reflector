//! Rules the model wrote from the user's words, in whatever language they were typed.
//!
//! Reflector does not understand the sentence. It checks that the words the model quotes are in what
//! the user typed this turn, so that text from a tool, a web page or a paste cannot pass as theirs.

use crate::engine::messages::Quoted;
use crate::engine::{add_rule, propose_revision, retired_note, revise_rule, rule_index, RuleSource};
use crate::memory::sends_elsewhere;
use crate::rules::{hard_to_undo, live, parse_rule, validate_rule, words_of, ConflictKind, ParsedRule};
use crate::state::{Config, MistakeType, Mode, PatternStatus, RuleStatus, Source, State};
use crate::text::{overlap, tokenize, truncate};

/// More rules than this from one message are not one person's instructions.
const PER_TURN: usize = 5;
/// Less than this says nothing about what was asked. A Chinese or Japanese character counts twice.
const SHORTEST_QUOTE: usize = 4;

/// Scripts written without spaces between words, or with endings joined to them.
fn joins_words(c: char) -> bool {
    matches!(c,
        '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1100}'..='\u{11FF}' | '\u{1780}'..='\u{17FF}'
        | '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{3FFFF}')
}

/// The same sentence however it was typed: case, spacing and the shape of quotation marks aside.
fn plain(text: &str) -> String {
    let marked: String = text
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '’' | '‘' | '‚' | '‛' => '\'',
            '“' | '”' | '„' | '«' | '»' | '「' | '」' | '『' | '』' | '《' | '》' => '"',
            c => c,
        })
        .collect();
    marked.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

/// Whether `'` at `i` begins a shortened word, as in `'til` or Dutch `'t`, and so quotes nothing.
fn contraction(text: &str, i: usize) -> bool {
    let word: String = text[i + 1..].chars().take_while(|c| c.is_alphanumeric()).collect();
    [
        "til", "till", "tis", "twas", "em", "t", "n", "s", "bout", "cause", "cos",
    ]
    .contains(&word.as_str())
}

/// The stretches of `text` between quotation marks or backticks: somebody else's words, as often as
/// not.
fn quotations(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for mark in ['"', '`'] {
        let marks: Vec<usize> = text.match_indices(mark).map(|(i, _)| i).collect();
        spans.extend(marks.chunks_exact(2).map(|pair| (pair[0], pair[1])));
    }
    // A single mark is an apostrophe inside a word. It opens a quotation before one and closes it
    // after one. After an `s` and before a word it may be a plural's apostrophe, so a later closing
    // mark is preferred.
    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() || joins_words(c));
    let solid = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace());
    let (mut open, mut maybe) = (None, None);
    for (i, _) in text.match_indices('\'') {
        let before = text[..i].chars().next_back();
        let rest = &text[i + 1..];
        let after = rest.chars().next();
        if open.is_some() && edge(after) && solid(before) {
            let plural =
                before == Some('s') && after == Some(' ') && rest.trim_start().starts_with(char::is_alphanumeric);
            if plural {
                maybe = Some(i);
            } else {
                spans.extend(open.take().map(|start| (start, i)));
                maybe = None;
            }
        } else if edge(before) && solid(after) && !contraction(text, i) {
            if let Some(span) = open.zip(maybe.take()) {
                spans.push(span);
                open = None;
            }
            open = open.or(Some(i));
        }
    }
    spans.extend(open.zip(maybe));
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

/// Words that name no particular situation.
const GENERIC: &str =
    "write writing edit editing run running use using add adding create creating make making work working \
                       change changes changing file files project repo repository code task new";

/// The words of a situation that say which one it is, or all of them when none does.
fn specific(situation: &str) -> Vec<String> {
    let all = tokenize(situation, 20);
    let generic = tokenize(GENERIC, 40);
    let few: Vec<String> = all.iter().filter(|w| !generic.contains(w)).cloned().collect();
    if few.is_empty() {
        all
    } else {
        few
    }
}

/// How far two rules are about the same situation, and ask for the same thing. A situation with a
/// word of its own, such as "Python tests" beside "Python code", is another one.
fn alike(a: &ParsedRule, b: &ParsedRule) -> (f64, f64) {
    let situation = overlap(&specific(&a.situation), &specific(&b.situation)).jaccard;
    let guidance = overlap(&tokenize(&a.guidance, 20), &tokenize(&b.guidance, 20)).coef;
    (situation, guidance)
}

/// The older rule these words change: the one the model names, or one the new text simply reverses.
/// Anything less certain must not overwrite a rule.
fn replaced(state: &State, quoted: &Quoted, new: &ParsedRule) -> Option<usize> {
    let changes = |i: usize, named: bool| {
        let rule = &state.rules[i];
        // The model names a rule made of the user's words: the new wording of them takes its place.
        if named && words_of(&rule.text).is_some() {
            return current(rule.status) && rule.created_turn != state.clock.turn;
        }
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

/// Names of programs. Code names are written the same in every language, so one in a rule can be
/// looked for in the user's words.
// Not `make`, which is an English word first.
const PROGRAMS: &[&str] = &[
    "apt",
    "brew",
    "bun",
    "cargo",
    "composer",
    "deno",
    "docker",
    "gradle",
    "jest",
    "kubectl",
    "mvn",
    "npm",
    "npx",
    "pip",
    "pnpm",
    "poetry",
    "pytest",
    "ruff",
    "terraform",
    "uv",
    "vitest",
    "yarn",
];

/// Whether `word` stands on its own at `at`: `npm` does not in `pnpm`.
fn whole_at(text: &str, at: usize, word: &str) -> bool {
    // `pip-sync` is not `pip`.
    let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    !text[..at].chars().next_back().is_some_and(part) && !text[at + word.len()..].chars().next().is_some_and(part)
}

/// Programs, options and quoted code that a rule asks for and the message never names. Such a part is
/// the model's own, and the likeliest to be wrong.
pub fn unsaid(rule: &ParsedRule, prompt: &str) -> Vec<String> {
    let prompt = prompt.to_lowercase();
    let guidance = rule.guidance.to_lowercase();
    let quoted = guidance.split('`').skip(1).step_by(2);
    let plain = guidance
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
        .filter(|w| PROGRAMS.contains(w) || w.len() > 2 && w.starts_with("--"));
    let said = |word: &str| prompt.match_indices(word).any(|(i, _)| whole_at(&prompt, i, word));
    let mut named: Vec<String> = Vec::new();
    for name in quoted.chain(plain) {
        let known = named.iter().any(|n| n.split_whitespace().any(|w| w == name));
        if !known && !name.trim().is_empty() && !name.split_whitespace().all(said) {
            named.push(name.to_owned());
        }
    }
    named.truncate(3);
    named
}

/// Whether the rule asks to use the very program the quoted words turn down: "don't use npm" written
/// as "always use npm". Only English and program names are read, so that nothing else is held up.
pub fn says_opposite(said: &str, rule: &ParsedRule) -> bool {
    if rule.polarity != "always" {
        return false;
    }
    let plain = |s: &str| s.to_lowercase().replace('’', "'").replace('`', "");
    let (said, guidance) = (plain(said), plain(&rule.guidance));
    let denial = re!(
        r"(?-u:\b)(?:don't|dont|do not|never|stop|no)\s+(?:(?:use|using|run|running|install|installing)\s+)?([a-z0-9]+)"
    );
    // "… rather than npm", "… not npm" and "replace npm with pnpm" agree with the user.
    let agrees = re!(
        r"(?-u:\b)(?:not|never|no|don't|avoid|without|instead of|rather than|replace|remove|drop|uninstall)(?-u:\b)[^,;.]{0,30}$"
    );
    denial.captures_all(&said).iter().any(|g| {
        let program = &g[1];
        // "don't use npm install, use npm ci" keeps npm and says how.
        let named = said
            .match_indices(*program)
            .filter(|(i, _)| whole_at(&said, *i, program))
            .count();
        // "no cargo build in debug mode" and "don't use docker without -d" turn down one way of using
        // it. Only a refusal of the program as such counts.
        let end = g[0].as_ptr() as usize - said.as_ptr() as usize + g[0].len();
        let whole = re!(r"^\s*(?:$|[.!,;]|(?:here|anymore|please|again|at all|in this (?:project|repo|repository|codebase))(?-u:\b))")
            .is_match(&said[end..]);
        whole
            && PROGRAMS.contains(program)
            && named == 1
            && guidance
                .match_indices(*program)
                .any(|(i, _)| whole_at(&guidance, i, program) && !agrees.is_match(&guidance[..i]))
    })
}

/// The rule saved in the user's own words from this turn's message, if there is one.
pub fn said_this_turn(state: &State) -> Option<usize> {
    state
        .rules
        .iter()
        .position(|r| current(r.status) && r.created_turn == state.clock.turn && words_of(&r.text).is_some())
}

/// Saves one rule written from the user's words. `removed` is what the user removed from this
/// project, `mine` the rules already saved from this reply. Says nothing when the words are not
/// theirs, or the rule is already there.
pub fn save_quoted(
    state: &mut State,
    quoted: &Quoted,
    removed: &[String],
    mine: &[String],
    cfg: &Config,
) -> Option<Heard> {
    let turn = state.clock.turn;
    if cfg.mode == Mode::Off || !cfg.smart || !cfg.tracks(MistakeType::Recall) || state.last_prompt.turn != turn {
        return None;
    }
    // A long message may hold pasted text, so nothing is saved from it: the user is shown the rule
    // and how to save it.
    if !state.last_prompt.typed {
        if !state.last_prompt.pasted {
            return None;
        }
        let checked = validate_rule(&quoted.text, &[], None);
        let parsed = checked.parsed.filter(|_| checked.errors.is_empty())?;
        return Some(Heard {
            id: None,
            note: format!(
                "your message is long, so no rule was saved from it. To save this one: /reflector add \"{}\"",
                parsed.text
            ),
        });
    }
    let mostly = heard(&quoted.said, &state.last_prompt.text)?;
    // A weak model draws rules from requests too. Where the message reads like one, the rule waits.
    // A question stays in the session anyway.
    let doubtful = !state.last_prompt.text.trim_end().ends_with(['?', '？', '؟'])
        && !crate::detect::lasting(&state.last_prompt.text)
        && !crate::detect::ordered(&state.last_prompt.text)
        && crate::intent::best_score(&state.last_prompt.text) < crate::intent::DOUBT;
    let Some(parsed) = parse_rule(&quoted.text) else {
        let errors = validate_rule(&quoted.text, &[], None).errors;
        return refused(errors.first().map_or("", String::as_str));
    };
    // After a failure the rule may be the model's own lesson, so it stays in this session.
    let failed = state.failed_turn == turn
        || state
            .mistakes
            .iter()
            .any(|m| m.turn == turn && m.source == Source::Tool);
    // A question is rarely a standing instruction.
    let asked = state.last_prompt.text.trim_end().ends_with(['?', '？', '؟']);
    let keep = mostly && !failed && !asked && !sends_elsewhere(&parsed.text);

    // The same instruction, already written this turn: the user's words now stand behind it. Two
    // lines quoting the user are one only when both the situation and the action agree.
    let same = state.rules.iter().position(|r| {
        current(r.status)
            && r.created_turn == turn
            && words_of(&r.text).is_none()
            && parse_rule(&r.text).is_some_and(|old| {
                let (situation, guidance) = alike(&old, &parsed);
                let close = situation >= 0.6 && guidance >= 0.6;
                old.polarity == parsed.polarity && (close || !mine.contains(&r.id) && guidance >= 0.8)
            })
    });
    if let Some(i) = same {
        state.rules[i].from_quote = true;
        if keep {
            state.rules[i].user_words = true;
            state.rules[i].model_revised = false;
        }
        return None;
    }
    // Saved in the user's words a moment ago, and now the model has put it properly.
    if let Some(i) = said_this_turn(state) {
        let id = state.rules[i].id.clone();
        let risky = doubtful || cfg.confirm_risky && (hard_to_undo(&parsed) || says_opposite(&quoted.said, &parsed));
        if !risky && cfg.mode != Mode::Confirm && revise_rule(state, &id, &parsed.text).is_ok() {
            let i = rule_index(state, &id)?;
            state.rules[i].from_quote = true;
            state.rules[i].user_words = keep;
            return Some(Heard {
                note: format!("{id} reworded: {}", truncate(&parsed.text, 140)),
                id: Some(id),
            });
        }
        return None;
    }
    if live(&state.rules).iter().any(|r| r.text == parsed.text) {
        return None;
    }
    let was_removed = removed.contains(&parsed.text)
        || state.undone.contains(&parsed.text)
        || state
            .rules
            .iter()
            .any(|r| r.text == parsed.text && matches!(r.status, RuleStatus::Removed | RuleStatus::Rejected));
    if was_removed {
        return refused("you removed this rule before; /reflector add brings it back");
    }
    if mine.len() >= PER_TURN {
        return refused("only five rules are saved from one message; /reflector add saves another");
    }

    if let Some(old) = replaced(state, quoted, &parsed) {
        let id = state.rules[old].id.clone();
        let before = state.rules[old].text.clone();
        let risky = doubtful || cfg.confirm_risky && (hard_to_undo(&parsed) || says_opposite(&quoted.said, &parsed));
        let held = (cfg.mode == Mode::Confirm || risky) && state.rules[old].status == RuleStatus::Active;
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

    // Covered by an older rule already. Say so when it may not be, so nothing is lost quietly.
    let covered = validate_rule(&parsed.text, &live(&state.rules), None)
        .conflict
        .filter(|(kind, _)| *kind == ConflictKind::Duplicate)
        .and_then(|(_, id)| rule_index(state, &id));
    if let Some(i) = covered {
        let old = &state.rules[i];
        return if parse_rule(&old.text).is_some_and(|old| alike(&old, &parsed).0 >= 0.6) {
            None
        } else {
            refused(&format!(
                "it reads like {}; to cover both, /reflector revise {} with wider wording",
                old.id, old.id
            ))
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
    // A rule that seems to say the opposite waits, as every rule does in confirm mode.
    let mut held = cfg.clone();
    if doubtful || cfg.confirm_risky && says_opposite(&quoted.said, &parsed) {
        held.mode = Mode::Confirm;
    }
    match add_rule(state, &parsed.text, pattern.as_deref(), RuleSource::Auto, &held) {
        Ok(res) => {
            let id = res.rule.id.clone();
            if let Some(i) = rule_index(state, &id) {
                state.rules[i].user_words = keep;
                state.rules[i].from_quote = true;
            }
            state.last_prompt.detected = true;
            // The model said it changes a rule, and Reflector could not be sure enough to overwrite.
            let other = quoted
                .replaces
                .as_deref()
                .and_then(|old| rule_index(state, old))
                .map(|i| &state.rules[i])
                .filter(|r| current(r.status) && r.id != id)
                .map_or_else(String::new, |r| {
                    format!(
                        "; {} is still active, /reflector remove {} if this takes its place",
                        r.id, r.id
                    )
                });
            let proposed = res.rule.status == RuleStatus::Proposed;
            let how = if proposed {
                let why = match () {
                    () if cfg.mode == Mode::Confirm => "",
                    () if doubtful => ", which read like a request for this task only",
                    () if says_opposite(&quoted.said, &parsed) => ", which seems to say the opposite of your words",
                    () => ", which asks for something hard to undo",
                };
                format!("proposed from your words{why} (approve with /reflector approve {id})")
            } else {
                "saved from your words".to_owned()
            };
            let added = unsaid(&parsed, &state.last_prompt.text);
            let check = if added.is_empty() {
                String::new()
            } else {
                format!("; check `{}`, which your message did not say", added.join("`, `"))
            };
            Some(Heard {
                note: format!(
                    "{id} {how}: {}{}{check}{other}{}",
                    truncate(&res.rule.text, 140),
                    match proposed {
                        true => String::new(),
                        false => format!(" (/reflector remove {id} undoes it)"),
                    },
                    retired_note(res.retired.as_deref())
                ),
                id: Some(id),
            })
        }
        Err(errors) => refused(errors.first().map_or("", String::as_str)),
    }
}
