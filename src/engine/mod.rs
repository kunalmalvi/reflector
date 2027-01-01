//! Core logic: cluster mistakes into patterns, request rules at the threshold, store them, and
//! measure whether they work.
//!
//! * [`guard`] warns or blocks before a tool call and learns what fixed a failure.
//! * [`messages`] builds the text given to the agent and reads rules out of its reply.

pub mod guard;
pub mod messages;
pub mod quoted;

use self::guard::{changed_since, key_of};
use crate::detect::{call_targets, Detection};
use crate::rules::{
    hard_to_undo, live, parse_rule, reworded, rule_triggers, said_again, said_rule, same_kind, validate_rule, words_of,
};
use crate::state::{
    Config, EditFailure, FailedCall, MemoryMode, Mistake, MistakeType, Mode, OpenFailure, Pattern, PatternStatus,
    Revision, Rule, RuleStatus, Source, State, Triggers,
};
use crate::text::{now_iso, overlap, tokenize, truncate};

pub fn active_rules(state: &State) -> impl Iterator<Item = &Rule> {
    state.rules.iter().filter(|r| r.status == RuleStatus::Active)
}

fn bare_id(id: &str) -> String {
    let id = id.to_lowercase();
    id.strip_prefix('#').map(str::to_owned).unwrap_or(id)
}

pub fn rule_index(state: &State, id: &str) -> Option<usize> {
    let id = bare_id(id);
    state.rules.iter().position(|r| r.id == id)
}

pub fn pattern_index(state: &State, id: &str) -> Option<usize> {
    let id = bare_id(id);
    state.patterns.iter().position(|p| p.id == id)
}

pub fn mistake<'a>(state: &'a State, id: &str) -> Option<&'a Mistake> {
    state.mistakes.iter().find(|m| m.id == id)
}

pub fn latest_mistake<'a>(state: &'a State, pattern: &Pattern) -> Option<&'a Mistake> {
    pattern.mistake_ids.last().and_then(|id| mistake(state, id))
}

pub fn normalize_file_key(file: &str) -> String {
    let file = file.trim().replace('\\', "/");
    file.strip_prefix("./").map(str::to_owned).unwrap_or(file)
}

fn is_correction(kind: MistakeType) -> bool {
    matches!(kind, MistakeType::Reasoning | MistakeType::Recall)
}

fn compatible(a: MistakeType, b: MistakeType) -> bool {
    a == b || (is_correction(a) && is_correction(b))
}

/// Programs whose second word says what they do: `make lint` and `make docs` are different things,
/// while `cat a` and `cat b` are the same thing done to different files.
const SUBCOMMANDS: &[&str] = &[
    "apt",
    "apt-get",
    "brew",
    "bun",
    "cargo",
    "composer",
    "deno",
    "docker",
    "dotnet",
    "flutter",
    "gh",
    "git",
    "go",
    "gradle",
    "just",
    "kubectl",
    "make",
    "mix",
    "mvn",
    "npm",
    "npx",
    "nx",
    "pip",
    "pip3",
    "pnpm",
    "poetry",
    "rails",
    "rake",
    "systemctl",
    "task",
    "terraform",
    "turbo",
    "uv",
    "yarn",
];

fn doing(head: &str) -> &str {
    let program = head.split(' ').next().unwrap_or("");
    if SUBCOMMANDS.contains(&program) {
        head
    } else {
        program
    }
}

/// Whether `text` may take the place of a rule made of the user's words: it has to be about the same
/// thing. Where their words cannot be compared, as in another script, the user must just have spoken
/// about that rule.
pub fn may_reword(rule: &Rule, text: &str, turn: i64) -> bool {
    let Some(words) = words_of(&rule.text) else {
        return true;
    };
    let said = specific(&tokenize(words, 40));
    // Words of another language share none with an English rewrite of them.
    if said.is_empty() || !words.is_ascii() {
        return rule.reinstructed_turn == Some(turn) || !words.is_ascii();
    }
    // Another of the same kind, as yarn for pnpm, is the same matter.
    same_kind(words, text) || overlap(&said, &specific(&tokenize(text, 60))).shared > 0
}

/// Words that any instruction may hold, which say nothing about what it is about.
fn specific(keywords: &[String]) -> Vec<String> {
    let general = tokenize(
        "project repo repository codebase code file files always never use using write add make run user ask",
        40,
    );
    keywords.iter().filter(|k| !general.contains(k)).cloned().collect()
}

/// Dismissed patterns still match, so a false positive the user dismissed stays silent. A dismissal
/// says that one thing was no mistake: it takes more than a shared word to be the same thing again,
/// and it never silences an instruction or "I already told you".
fn match_pattern(state: &State, det: &Detection) -> Option<usize> {
    let patterns = &state.patterns;
    let mut best: Option<(usize, f64)> = None;
    let mut consider = |i: usize, score: f64| {
        if best.is_none_or(|(_, s)| score > s) {
            best = Some((i, score));
        }
    };
    if det.source == Source::Tool {
        if let Some(i) = patterns
            .iter()
            .position(|p| p.source == Source::Tool && p.key == det.key)
        {
            return Some(i);
        }
        for (i, p) in patterns.iter().enumerate() {
            if p.source != Source::Tool || p.kind != det.kind || p.subtype != det.subtype {
                continue;
            }
            if !p.tool.eq_ignore_ascii_case(&det.tool) || doing(&p.command_head) != doing(&det.command_head) {
                continue;
            }
            let similarity = overlap(&tokenize(&p.fingerprint, 20), &tokenize(&det.fingerprint, 20)).jaccard;
            if similarity >= 0.6 {
                consider(i, similarity);
            }
        }
        return best.map(|(i, _)| i);
    }
    if !det.key.is_empty() {
        if let Some(i) = patterns.iter().position(|p| p.key == det.key) {
            return Some(i);
        }
    }
    let related = |p: &Pattern| p.source != Source::Tool && compatible(p.kind, det.kind);
    let explicit = det.instruction || det.kind == MistakeType::Recall;
    for (i, p) in patterns.iter().enumerate().filter(|(_, p)| related(p)) {
        // "Always write tests in this project" is not about "always use pnpm in this project".
        let o = if det.instruction {
            overlap(&specific(&det.keywords), &specific(&p.keywords))
        } else {
            overlap(&det.keywords, &p.keywords)
        };
        let same = if p.status == PatternStatus::Dismissed {
            !explicit && (o.shared >= 2 && o.coef >= 0.5 || o.shared >= 1 && o.jaccard >= 1.0)
        } else {
            o.shared >= 2 || (o.shared >= 1 && o.coef >= 0.34)
        };
        if same {
            consider(i, o.coef);
        }
    }
    if let Some((i, _)) = best {
        return Some(i);
    }
    // "Again!" or "for the third time" with no shared words refers to the most recent correction.
    // A longer message that merely says "still" or "again" is about its own subject.
    if !det.repeat || !(det.ordinal > 0 || det.kind == MistakeType::Recall || det.keywords.len() <= 2) {
        return None;
    }
    patterns
        .iter()
        .enumerate()
        .filter(|(_, p)| related(p) && p.status != PatternStatus::Dismissed && p.last_turn >= state.clock.turn - 6)
        .rev()
        .max_by_key(|(_, p)| p.last_turn)
        .map(|(i, _)| i)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Tracking of this mistake type is off.
    NotTracked,
    Dismissed,
    Counted,
    /// A rule should be requested.
    Threshold,
    /// The pattern already has a rule and happened anyway.
    Recurrence,
    /// The rule has failed often enough to be rewritten.
    Revise,
}

#[derive(Debug, Clone, Copy)]
pub struct Outcome {
    pub event: Event,
    /// Index into `state.patterns`.
    pub pattern: Option<usize>,
    /// One occurrence before the threshold.
    pub warn: bool,
    /// Same input as the previous occurrence.
    pub identical: bool,
}

impl Outcome {
    fn silent(event: Event, pattern: Option<usize>) -> Outcome {
        Outcome {
            event,
            pattern,
            warn: false,
            identical: false,
        }
    }
}

fn new_pattern(state: &mut State, det: &Detection) -> usize {
    let turn = state.clock.turn;
    let pattern = Pattern {
        id: state.next_id('p'),
        source: det.source,
        kind: det.kind,
        subtype: det.subtype.clone(),
        key: det.key.clone(),
        tool: det.tool.clone(),
        command_head: det.command_head.clone(),
        fingerprint: det.fingerprint.clone(),
        keywords: det.keywords.clone(),
        first_turn: turn,
        last_turn: turn,
        ..Pattern::default()
    };
    state.patterns.push(pattern);
    state.patterns.len() - 1
}

/// A rule the user added that this mistake breaks.
fn covering_rule(state: &State, det: &Detection) -> Option<usize> {
    state
        .rules
        .iter()
        .position(|r| r.status == RuleStatus::Active && r.pattern_id.is_none() && covers(r, det))
}

/// How specifically a rule's command names the one run: 4 with the subcommand, 3 without, 0 not at all.
fn command_score(rule_command: &str, head: &str) -> i64 {
    let mut wanted = rule_command.split(' ');
    let mut run = head.split(' ');
    if head.is_empty() || wanted.next() != run.next() {
        return 0;
    }
    match wanted.next() {
        None => 3,
        sub if sub == run.next() => 4,
        Some(_) => 0,
    }
}

/// Windows paths match rules written with forward slashes.
fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

/// Whether `text` names `path` itself: `api.ts` is not named by `graphapi.ts` or `api.ts.bak`.
fn mentions(text: &str, path: &str) -> bool {
    let (text, path) = (slashes(text), slashes(path));
    let path = path.trim_start_matches("./");
    if path.is_empty() {
        return false;
    }
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    text.match_indices(path).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let starts = path.starts_with('/') || before.is_none_or(|c| !part(c) && c != '.');
        let mut after = text[at + path.len()..].chars();
        let ends = path.ends_with('/')
            || match after.next() {
                None => true,
                // The full stop of a sentence, not an extension.
                Some('.') => after.next().is_none_or(|c| !part(c)),
                Some(c) => !part(c),
            };
        starts && ends
    })
}

/// Whether a rule is about particular files, so that the file type alone says nothing.
fn names_files(triggers: &Triggers) -> bool {
    // `Node.js` is a name, not a file.
    let product = re!(r"(?i)^(node|next|nuxt|vue|react|express|nest|three|d3|chart)\.js$");
    triggers.paths.iter().any(|p| !p.contains('*') && !product.is_match(p))
}

/// Whether a command already has every option the rule says to always use.
fn followed(rule: &str, command: &str) -> bool {
    let Some(parsed) = parse_rule(rule) else { return false };
    let Some((_, asks)) = parsed.text.split_once(", always ") else {
        return false;
    };
    // What the rule warns against is not what it asks for.
    let end = [
        " instead",
        " rather ",
        " never ",
        " not ",
        " without ",
        " avoid",
        " because ",
    ]
    .iter()
    .filter_map(|word| asks.find(word))
    .min()
    .unwrap_or(asks.len());
    let asked: Vec<&str> = asks[..end]
        .split('`')
        .skip(1)
        .step_by(2)
        .flat_map(str::split_whitespace)
        .filter(|w| w.len() > 1 && w.starts_with('-'))
        .collect();
    !asked.is_empty()
        && asked
            .iter()
            .all(|option| command.split_whitespace().any(|w| w == *option))
}

fn chose_directory(command: &str) -> bool {
    command.trim_start().starts_with("cd ")
}

fn covers(rule: &Rule, det: &Detection) -> bool {
    let t = &rule.triggers;
    if t.at_root && (chose_directory(&det.command) || !messages::location_error(&det.subtype, &det.error)) {
        return false;
    }
    if det.source == Source::Tool {
        let head_hit = t.command_heads.iter().any(|h| command_score(h, &det.command_head) > 0);
        let tool_hit = t.tools.contains(&det.tool.to_lowercase());
        let path_hit = det.files.iter().any(|f| t.paths.iter().any(|p| mentions(f, p)));
        let kind_hit = !names_files(t) && det.files.iter().any(|f| t.extensions.contains(&extension(f)));
        if !(head_hit || tool_hit || path_hit || kind_hit) || (names_files(t) && !det.files.is_empty() && !path_hit) {
            return false;
        }
        // The same target is not enough: the mistake must also be about what the rule says. A test
        // that fails under `pytest` does not break a rule on how to run `pytest`, and neither does a
        // command that did what the rule asks.
        if followed(&rule.text, &det.command) {
            return false;
        }
        // Words that name the command, or that any failure would bring, say nothing.
        let mut generic = tokenize(&t.command_heads.join(" "), 40);
        generic.extend(tokenize("test build run command tool file error failure", 40));
        let says: Vec<String> = tokenize(&rule.text, 40)
            .into_iter()
            .filter(|word| !generic.contains(word))
            .collect();
        return overlap(&says, &det.keywords).shared >= 1;
    }
    let o = overlap(&t.keywords, &det.keywords);
    o.shared >= 2 || (o.shared >= 1 && o.coef >= 0.5)
}

fn extension(file: &str) -> String {
    let base = file.rsplit(['/', '\\']).next().unwrap_or(file).to_lowercase();
    if base == "dockerfile" {
        return base;
    }
    match base.rfind('.') {
        Some(i) if i > 0 => base[i + 1..].to_owned(),
        _ => String::new(),
    }
}

/// Records one detected mistake and says what should happen next.
pub fn record_mistake(state: &mut State, det: &Detection, cfg: &Config) -> Outcome {
    if !cfg.tracks(det.kind) {
        return Outcome::silent(Event::NotTracked, None);
    }
    let turn = state.clock.turn;
    let call = state.clock.tool_calls;
    let index = match match_pattern(state, det) {
        Some(i) if state.patterns[i].status == PatternStatus::Dismissed => {
            return Outcome::silent(Event::Dismissed, Some(i));
        }
        Some(i) => i,
        None => new_pattern(state, det),
    };

    let before = latest_mistake(state, &state.patterns[index]);
    let edited_since = before.is_some_and(|m| state.last_write_call > m.tool_call);
    // A call that has since worked and fails again is flaky, not blindly repeated.
    let identical = !det.input_hash.is_empty()
        && state.failed_calls.contains_key(&det.input_hash)
        && before.is_some_and(|m| {
            m.input_hash == det.input_hash && !changed_since(state, m.tool_call, &key_of(state, &det.input_hash))
        });
    // Edit, run, fail, edit again is how code gets written: one occurrence per turn.
    let iterating = det.source == Source::Tool
        && det.kind == MistakeType::Code
        && det.subtype != "import_error"
        && edited_since
        && before.is_some_and(|m| m.turn == turn)
        && state.patterns[index].open.is_some();
    let mistake = Mistake {
        id: state.next_id('m'),
        kind: det.kind,
        subtype: det.subtype.clone(),
        source: det.source,
        pattern_id: state.patterns[index].id.clone(),
        turn,
        tool_call: call,
        at: now_iso(),
        description: det.description.clone(),
        evidence: det.evidence.clone(),
        signals: det.signals.clone(),
        error: det.error.clone(),
        call_summary: det.call_summary.clone(),
        command: det.command.clone(),
        input_hash: det.input_hash.clone(),
        tool_use_id: det.tool_use_id.clone(),
        context: det.context.clone(),
        ..Mistake::default()
    };

    let p = &mut state.patterns[index];
    if det.source == Source::Tool {
        let ran = state.recent_calls.iter().rev().find(|c| {
            (!det.tool_use_id.is_empty() && c.id == det.tool_use_id)
                || (c.id.is_empty() && c.input_hash == det.input_hash)
        });
        p.open = Some(OpenFailure {
            call: ran.map_or(call, |c| c.call),
            agent: ran.map_or_else(String::new, |c| c.agent.clone()),
            dir: ran.map_or_else(String::new, |c| c.dir.clone()),
            turn,
            id: det.tool_use_id.clone(),
            tool: det.tool.clone(),
            head: det.command_head.clone(),
            files: det.files.clone(),
            summary: det.call_summary.clone(),
            command: det.command.clone(),
            ..OpenFailure::default()
        });
    }
    if iterating {
        p.last_turn = turn;
        p.mistake_ids.push(mistake.id.clone());
        state.mistakes.push(mistake);
        remember_failure(state, det, index);
        return Outcome::silent(Event::Counted, Some(index));
    }
    // "I already told you" says this is at least the second time, whatever Reflector saw.
    let told_before = cfg.smart && det.kind == MistakeType::Recall && det.repeat;
    p.count = (p.count + 1).max(det.ordinal).max(if told_before { 2 } else { 0 });
    if det.instruction && det.typed {
        p.instructed = true;
        p.instruction_keywords.extend(det.keywords.iter().cloned());
    }
    p.last_turn = turn;
    p.mistake_ids.push(mistake.id.clone());
    state.mistakes.push(mistake);
    for keyword in &det.keywords {
        if !p.keywords.contains(keyword) {
            p.keywords.push(keyword.clone());
        }
    }
    p.keywords.truncate(24);
    // Recall outranks reasoning: "I already told you" means the earlier correction was not retained.
    if is_correction(p.kind) && det.kind == MistakeType::Recall && p.kind != MistakeType::Recall {
        p.kind = MistakeType::Recall;
        p.subtype = det.subtype.clone();
    }

    // A mistake that an unlinked rule already covers is a violation of that rule.
    if p.status != PatternStatus::Ruled && p.rule_id.is_none() {
        if let Some(r) = covering_rule(state, det) {
            state.rules[r].pattern_id = Some(state.patterns[index].id.clone());
            state.patterns[index].rule_id = Some(state.rules[r].id.clone());
            state.patterns[index].status = PatternStatus::Ruled;
        }
    }

    let threshold = needed(state, index, det, cfg);
    let event = advance(state, index, threshold, cfg);
    let fixable = is_fixable(state, index);
    let p = &mut state.patterns[index];
    // Warn one occurrence early so the next attempt can avoid it.
    let warn = event == Event::Counted
        && p.status == PatternStatus::Tracking
        && cfg.mode != Mode::Off
        && fixable
        && p.count == threshold - 1
        && p.count >= 2
        && !p.warned;
    if warn {
        p.warned = true;
    }
    if det.source == Source::Tool {
        remember_failure(state, det, index);
    }
    Outcome {
        event,
        pattern: Some(index),
        warn,
        identical,
    }
}

/// How many occurrences this one asks for before a rule is requested. The configured threshold is
/// for ordinary evidence; a failure that cannot fix itself needs one fewer, and an instruction from
/// the user needs none to be repeated.
fn needed(state: &State, index: usize, det: &Detection, cfg: &Config) -> i64 {
    let pattern = &state.patterns[index];
    let usual = cfg.threshold_for(pattern.kind);
    if !cfg.smart {
        return usual;
    }
    if det.instruction {
        return 1;
    }
    let sooner = (usual - 1).max(2).min(usual);
    if det.source != Source::Tool {
        return if det.repeat { sooner } else { usual };
    }
    // A command that cannot work until something about how it is run changes. Failed edits have the
    // stale-edit guard instead.
    let deterministic = re!(r"(?i)^(bash|shell|powershell|exec_command|local_shell|unified_exec)$").is_match(&det.tool)
        && matches!(
            det.subtype.as_str(),
            "missing_command" | "wrong_params" | "permission" | "port_in_use" | "import_error" | "dependency_error"
        );
    // The same call again with nothing changed in between: it was not going to work.
    let ids = &pattern.mistake_ids;
    let same_thing = ids.len() >= 2
        && mistake(state, &ids[ids.len() - 2])
            .is_some_and(|before| before.error == det.error || before.input_hash == det.input_hash);
    let blind_retry = ids.len() >= 2
        && state.failed_calls.contains_key(&det.input_hash)
        && mistake(state, &ids[ids.len() - 2]).is_some_and(|before| {
            before.input_hash == det.input_hash
                && !changed_since(state, before.tool_call, &key_of(state, &det.input_hash))
        });
    if deterministic && same_thing || blind_retry {
        sooner
    } else {
        usual
    }
}

/// Saves the rule a proven fix speaks for, without asking the model. Returns what to tell the user.
///
/// Proof is narrow on purpose: the same turn, no file changed, exit status 0 reported by the harness,
/// and a change that says how the command is run. Nothing a tool printed goes into the rule.
pub fn learn_from_fixes(state: &mut State, patterns: &[String], cfg: &Config) -> Vec<String> {
    let mut learned = Vec::new();
    if !cfg.smart || cfg.mode == Mode::Off {
        return learned;
    }
    for id in patterns {
        let Some(index) = pattern_index(state, id) else {
            continue;
        };
        let pattern = &state.patterns[index];
        let plain = pattern
            .rule_id
            .as_deref()
            .and_then(|id| rule_index(state, id))
            .filter(|&r| {
                state.rules[r].plain && state.rules[r].status == RuleStatus::Active && cfg.mode != Mode::Confirm
            });
        let open = matches!(pattern.status, PatternStatus::Tracking | PatternStatus::Pending) || plain.is_some();
        let Some(fix) = pattern
            .fixes
            .last()
            .filter(|f| open && f.clean && f.verified && !f.masked && !pattern.no_auto)
        else {
            continue;
        };
        let error = latest_mistake(state, pattern).map_or("", |m| m.error.as_str());
        let Some((text, at_root)) = messages::proven_rule(pattern, fix, error) else {
            continue;
        };
        // Said once and undone: not to be said again.
        let undone = state.rules.iter().any(|r| {
            r.text == text
                && matches!(
                    r.status,
                    RuleStatus::Removed | RuleStatus::Rejected | RuleStatus::Retired
                )
        });
        if undone || state.undone.contains(&text) {
            continue;
        }
        let saved = match plain {
            Some(r) => {
                let plain_id = state.rules[r].id.clone();
                revise_rule(state, &plain_id, &text)
            }
            None => add_rule(state, &text, Some(id), RuleSource::Auto, cfg),
        };
        if let Ok(saved) = saved {
            if let Some(r) = rule_index(state, &saved.rule.id) {
                state.rules[r].triggers.at_root = at_root;
                state.rules[r].proven = true;
            }
            let how = if saved.rule.status == RuleStatus::Proposed {
                let command = crate::text::command_word(&state.platform);
                format!(
                    "proposed {} (approve with {command} approve {})",
                    saved.rule.id, saved.rule.id
                )
            } else {
                format!("learned {}", saved.rule.id)
            };
            learned.push(format!(
                "{how} from a fix that worked: {}{}",
                truncate(&saved.rule.text, 160),
                retired_note(saved.retired.as_deref())
            ));
        }
    }
    learned
}

/// A test or program that cannot reach a service on this machine can learn to start it first. A
/// download that fails, or a `curl` waiting for a server to come up, teaches nothing.
fn is_fixable(state: &State, index: usize) -> bool {
    let p = &state.patterns[index];
    if p.subtype != "network_error" {
        return true;
    }
    let fetches =
        re!(r"^(curl|wget|git|apt|apt-get|brew|docker|pip3?|(npm|pnpm|yarn|bun) (i|install|ci|add|update))(?-u:\b)");
    !fetches.is_match(&p.command_head)
        && latest_mistake(state, p).is_some_and(|m| {
            re!(r"localhost|127\.0\.0\.1|0\.0\.0\.0|::1(?-u:\b)").is_match(&format!("{} {}", m.command, m.error))
        })
}

/// Moves a pattern through tracking, pending and ruled after a new occurrence.
fn advance(state: &mut State, index: usize, needed: i64, cfg: &Config) -> Event {
    let turn = state.clock.turn;
    let mut event = Event::Counted;
    let rule = state.patterns[index]
        .rule_id
        .as_deref()
        .and_then(|id| rule_index(state, id))
        .filter(|&r| matches!(state.rules[r].status, RuleStatus::Active | RuleStatus::Proposed));
    let p = &mut state.patterns[index];
    if p.status == PatternStatus::Ruled {
        match rule {
            // Not in force until the user approves it.
            Some(r) if state.rules[r].status == RuleStatus::Proposed => {}
            Some(r) => {
                let rule = &mut state.rules[r];
                rule.recurrences += 1;
                rule.last_recurrence_turn = Some(turn);
                event = Event::Recurrence;
                // The user's own words are not the model's to rewrite.
                let own = words_of(&rule.text).is_some();
                if rule.recurrences >= 2 && !rule.needs_revision && cfg.mode != Mode::Off && !own {
                    rule.needs_revision = true;
                    rule.revision_nudged = false;
                    rule.revision_requested_turn = Some(turn);
                    rule.revision_requests += 1;
                    rule.revision_first_turn = Some(turn);
                    event = Event::Revise;
                }
            }
            // The rule was removed or rejected: start counting afresh.
            None => {
                p.status = PatternStatus::Tracking;
                p.rule_id = None;
                p.count = 1;
            }
        }
    }
    let fixable = is_fixable(state, index);
    let p = &mut state.patterns[index];
    if p.status == PatternStatus::Tracking && p.count >= needed && cfg.mode != Mode::Off && fixable {
        p.status = PatternStatus::Pending;
    }
    if p.status == PatternStatus::Pending && cfg.mode != Mode::Off {
        event = Event::Threshold;
        p.requested_turn = Some(turn);
        p.requests += 1;
        p.stop_nudged = false;
    }
    event
}

/// Notes a failed call for the preflight check and the stale-edit guard.
/// The directory the failed call was run in, as noted before it ran.
pub(crate) fn ran_in(state: &State, det: &Detection) -> String {
    state
        .recent_calls
        .iter()
        .rev()
        .find(|c| !det.tool_use_id.is_empty() && c.id == det.tool_use_id || c.input_hash == det.input_hash)
        .map_or_else(String::new, |c| c.dir.clone())
}

fn remember_failure(state: &mut State, det: &Detection, index: usize) {
    let (turn, call) = (state.clock.turn, state.clock.tool_calls);
    let edit_failure = matches!(
        det.subtype.as_str(),
        "edit_mismatch" | "stale_file" | "read_before_edit" | "ambiguous_edit"
    );
    if edit_failure {
        for file in &det.files {
            let key = normalize_file_key(file);
            if key.is_empty() {
                continue;
            }
            let count = state.edit_failures.get(&key).map_or(0, |e| e.count) + 1;
            state.edit_failures.insert(
                key,
                EditFailure {
                    call,
                    turn,
                    count,
                    subtype: det.subtype.clone(),
                    error: det.error.clone(),
                    pattern_id: state.patterns[index].id.clone(),
                    ..EditFailure::default()
                },
            );
        }
    }
    if !det.input_hash.is_empty() {
        let count = state.failed_calls.get(&det.input_hash).map_or(0, |f| f.count) + 1;
        let dir = ran_in(state, det);
        let failed = FailedCall {
            dir,
            count,
            call,
            turn,
            kind: det.kind,
            pattern_id: state.patterns[index].id.clone(),
            error: det.error.clone(),
            summary: det.call_summary.clone(),
            ..FailedCall::default()
        };
        state.failed_calls.insert(det.input_hash.clone(), failed);
    }
}

pub fn mark_injected(state: &mut State) {
    state.injected.rules_hash = messages::rules_hash(state);
    state.injected.turn = state.clock.turn;
    let turn = state.clock.turn;
    for r in state.rules.iter_mut().filter(|r| r.status == RuleStatus::Active) {
        r.last_reminded_turn = Some(turn);
    }
}

/// Indexes of rules whose situation overlaps a new prompt and that were not shown recently.
pub fn rules_relevant_to_prompt(state: &State, prompt: &str, max: usize) -> Vec<usize> {
    let tokens = tokenize(prompt, 40);
    let turn = state.clock.turn;
    let mut found: Vec<(usize, f64)> = state
        .rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.status == RuleStatus::Active && r.last_reminded_turn.unwrap_or(-99) < turn - 2)
        .filter_map(|(i, r)| {
            let o = overlap(&r.triggers.keywords, &tokens);
            (o.shared >= 2 || (o.shared >= 1 && o.coef >= 0.5)).then_some((i, o.coef))
        })
        .collect();
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    found.into_iter().take(max).map(|(i, _)| i).collect()
}

/// Indexes of rules that apply to an upcoming tool call, most specific first: exact path, command
/// with subcommand, command, file type, tool name.
pub fn rules_for_tool_call(state: &State, tool: &str, input: &serde_json::Value, max: usize) -> Vec<usize> {
    let target = call_targets(tool, input);
    let tool = target.tool.to_lowercase();
    let turn = state.clock.turn;
    // The call about to run has been noted: it may be in a folder the shell moved into.
    let below = state
        .recent_calls
        .last()
        .is_some_and(|c| !c.dir.is_empty() && !state.home.is_empty() && !guard::at_root(state, &c.dir));
    let mut matches: Vec<(usize, i64)> = Vec::new();
    for (i, r) in state
        .rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.status == RuleStatus::Active)
    {
        let t = &r.triggers;
        if t.at_root && (below || chose_directory(&target.command)) {
            continue;
        }
        let by_command = t
            .command_heads
            .iter()
            .map(|h| command_score(h, &target.head))
            .max()
            .unwrap_or(0);
        let mut score = by_command;
        if t.tools.contains(&tool) {
            score += 1;
        }
        let path_hit = t.paths.iter().any(|p| {
            target.files.iter().any(|f| mentions(f, p)) || (!target.command.is_empty() && mentions(&target.command, p))
        });
        if path_hit {
            score += 4;
        }
        if target.writes
            && (path_hit || !names_files(t))
            && target.files.iter().any(|f| t.extensions.contains(&extension(f)))
        {
            score += 2;
        }
        let recently =
            r.last_reminded_turn == Some(turn) && state.clock.tool_calls - r.last_reminded_call.unwrap_or(-99) < 15;
        if score == 0 || recently {
            continue;
        }
        // Between equally specific rules, prefer the user's own and those that worked.
        let own = matches!(r.source.as_str(), "user" | "memory");
        let priority = score * 4 + if own { 2 } else { 0 } + i64::from(verdict(state, r) == Verdict::Worked);
        matches.push((i, priority));
    }
    // Between equals the newer one, which is what the user wants now.
    matches.sort_by_key(|m| std::cmp::Reverse((m.1, state.rules[m.0].created_turn, m.0)));
    matches.into_iter().take(max).map(|(i, _)| i).collect()
}

pub fn note_applied(state: &mut State, rule: usize, via_tool: bool) {
    let (turn, call) = (state.clock.turn, state.clock.tool_calls);
    let r = &mut state.rules[rule];
    r.applied += 1;
    r.last_reminded_turn = Some(turn);
    if via_tool {
        r.last_reminded_call = Some(call);
    }
}

/// What to add to a message when saving a rule pushed another one out.
pub(crate) fn retired_note(retired: Option<&str>) -> String {
    retired.map_or_else(String::new, |id| {
        format!(" [{id} retired to stay within max_rules, see /reflector list --all]")
    })
}

/// What to do about a kind of failure, in Reflector's own words: nothing a tool printed. Only for
/// kinds with something definite to do; a failing test or build has nothing to say about later ones.
fn remedy(subtype: &str) -> Option<&'static str> {
    Some(match subtype {
        "missing_command" => "check that the program is installed first",
        "wrong_params" => "check its options with `--help` first",
        "permission" => "check the file permissions first",
        "port_in_use" => "check for a process already on the port first",
        "import_error" | "dependency_error" => "check that the dependencies are installed and the import path is right",
        _ => return None,
    })
}

/// Writes a rule for a repeated failure that the model was asked about and wrote nothing for, so
/// that a weak model still ends up with one. Returns what to tell the user.
pub fn write_plain_rules(state: &mut State, held: bool, cfg: &Config) -> Vec<String> {
    if !cfg.smart || cfg.mode == Mode::Off {
        return Vec::new();
    }
    let turn = state.clock.turn;
    let cannot_hold = !crate::harness::get(&state.platform).continues;
    let due: Vec<usize> = pending_patterns(state)
        .filter(|&i| {
            let p = &state.patterns[i];
            // Asked, and asked again: at the held end of the turn, or with a later message.
            let ignored = held && p.stop_nudged && p.requested_turn == Some(turn)
                || p.requests >= 2 && (cannot_hold || p.requested_turn.unwrap_or(turn) < turn);
            p.source == Source::Tool && !p.no_auto && ignored
        })
        .collect();
    let mut notes = Vec::new();
    for i in due {
        let pattern = &state.patterns[i];
        let edits = matches!(
            pattern.subtype.as_str(),
            "edit_mismatch" | "stale_file" | "read_before_edit" | "ambiguous_edit"
        );
        let text = if edits {
            format!(
                "When editing a file with the {} tool, always read the current file right before the edit because the text to replace has to match it.",
                pattern.tool
            )
        } else {
            let head = &pattern.command_head;
            let Some(remedy) = remedy(&pattern.subtype).filter(|_| !head.is_empty() && !head.contains('`')) else {
                continue;
            };
            format!("When running `{head}`, always {remedy} because it kept failing in this session.")
        };
        if state.undone.contains(&text) {
            continue;
        }
        let id = pattern.id.clone();
        let Ok(saved) = add_rule(state, &text, Some(&id), RuleSource::Auto, cfg) else {
            continue;
        };
        if let Some(r) = rule_index(state, &saved.rule.id) {
            state.rules[r].plain = true;
        }
        let how = if saved.rule.status == RuleStatus::Proposed {
            format!("proposed (approve with /reflector approve {})", saved.rule.id)
        } else {
            "added".to_owned()
        };
        notes.push(format!(
            "{} {how}, as the model wrote no rule: {}{}",
            saved.rule.id,
            truncate(&saved.rule.text, 140),
            retired_note(saved.retired.as_deref())
        ));
    }
    notes
}

/// A request that needs no answer any more. A pattern that has its rule keeps it.
fn settle(state: &mut State, pattern: usize) {
    if state.patterns[pattern].status == PatternStatus::Pending {
        state.patterns[pattern].status = PatternStatus::Tracking;
    }
}

/// Saves the user's own words as a rule when the turn's message said how work is to be done and no
/// model wrote a rule from it, so that nothing depends on how good the model is. Returns what to
/// tell the user.
pub fn keep_words(state: &mut State, removed: &[String], cfg: &Config) -> Option<String> {
    let turn = state.last_prompt.turn;
    let due = state.last_prompt.instruction && state.last_prompt.typed;
    if !due || !cfg.smart || cfg.mode == Mode::Off || !cfg.tracks(MistakeType::Recall) {
        return None;
    }
    // Once for each message.
    state.last_prompt.instruction = false;
    let pattern = state
        .patterns
        .iter()
        .rposition(|p| p.source == Source::Prompt && p.last_turn == turn)?;
    if state.patterns[pattern].status == PatternStatus::Dismissed {
        return None;
    }
    // A model that wrote or revised a rule for this message has answered it. A rule for something
    // else in the same turn, as for a command that failed, is no answer.
    let id = state.patterns[pattern].id.clone();
    let about = specific(&tokenize(&state.last_prompt.text, 40));
    let answered = state.rules.iter().any(|r| {
        let written = r.created_turn == turn && !r.proven && !r.plain && words_of(&r.text).is_none();
        let mine = r.pattern_id.as_deref() == Some(id.as_str())
            || r.from_quote
            || overlap(&about, &specific(&tokenize(&r.text, 60))).shared > 0;
        live_status(r.status) && (written && mine || r.reinstructed_turn == Some(turn) && r.pending_revision.is_some())
    });
    if answered {
        // Nothing more to ask for.
        settle(state, pattern);
        return None;
    }
    // A task asked in the same message is no part of the instruction.
    let message = &state.last_prompt.text;
    let words = crate::text::one_line(&crate::detect::instruction_part(message).unwrap_or_else(|| message.clone()));
    if message.contains("[redacted") {
        settle(state, pattern);
        return Some("a rule from your words was not saved: they hold a secret".to_owned());
    }
    let text = said_rule(&words);
    let like = |other: &str| words_of(other).is_some_and(|old| said_again(old, &words));
    // Said twice, so it is meant for good: it becomes the newest, and is kept for the project. A task
    // asked twice, as "update the README", is still a task.
    if let Some(i) = state.rules.iter().position(|r| live_status(r.status) && like(&r.text)) {
        let mut rule = state.rules.remove(i);
        let meant =
            crate::detect::for_good(&words) || crate::detect::ordered(&words) && !crate::detect::asks_now(&words);
        let held = rule.status == RuleStatus::Proposed;
        rule.user_words |= meant && !crate::memory::sends_elsewhere(&words);
        rule.created_turn = turn;
        let r = rule.id.clone();
        let note = if held {
            Some(format!("{r} still waits for /reflector approve {r}"))
        } else {
            let kept = rule.user_words && rule.memory_id.is_none() && cfg.memory != MemoryMode::Off;
            kept.then(|| format!("{r} heard again, so it is kept for this project"))
        };
        state.rules.push(rule);
        settle(state, pattern);
        return note;
    }
    let gone = removed.iter().chain(&state.undone).any(|t| like(t))
        || state
            .rules
            .iter()
            .any(|r| like(&r.text) && matches!(r.status, RuleStatus::Removed | RuleStatus::Rejected));
    if gone {
        settle(state, pattern);
        return Some("you removed this rule before; /reflector add brings it back".to_owned());
    }
    let lasts = crate::detect::for_good(&words);
    // The same instruction with a detail changed takes the place of the old one. What is kept for the
    // project gives way only to words meant to last, or that correct it: "use spaces here" is about
    // the place in hand.
    let corrects = crate::detect::corrects(message) && !crate::detect::asks_now(&words);
    let older = state.rules.iter().position(|r| {
        live_status(r.status)
            && words_of(&r.text).is_some_and(|old| reworded(old, &words))
            && (lasts || corrects || !(r.user_words || r.memory_id.is_some()))
    });
    let replaces_kept = older.is_some_and(|i| state.rules[i].user_words || state.rules[i].memory_id.is_some());
    // A pattern that has a rule keeps it: the new words stand beside it.
    let id = state.patterns[pattern].id.clone();
    let link = (state.patterns[pattern].status != PatternStatus::Ruled).then_some(id.as_str());
    let written = match older {
        Some(i) => {
            let old = state.rules[i].id.clone();
            revise_rule(state, &old, &text)
        }
        None => add_rule(state, &text, link, RuleSource::Auto, cfg),
    };
    if older.is_some() {
        settle(state, pattern);
    }
    let saved = match written {
        Ok(saved) => saved,
        // Said before: nothing to add.
        Err(errors) if errors.iter().any(|e| e.starts_with("Duplicates")) => {
            settle(state, pattern);
            return None;
        }
        Err(errors) => {
            settle(state, pattern);
            return Some(format!("a rule from your words was not saved: {}", errors.join(" ")));
        }
    };
    // Kept for the project only when plainly meant for later tasks too.
    let sure = (lasts || replaces_kept) && !crate::memory::sends_elsewhere(&words);
    if let Some(i) = rule_index(state, &saved.rule.id) {
        state.rules[i].user_words = sure;
    }
    let r = &saved.rule.id;
    let kept = if saved.rule.status == RuleStatus::Proposed {
        format!(". It is not in force until you /reflector approve {r}, as following it could not be undone")
    } else if sure || cfg.memory == MemoryMode::Off {
        format!("; /reflector remove {r} undoes it")
    } else {
        format!(" for this session; /reflector remember {r} keeps it, /reflector remove {r} undoes it")
    };
    Some(format!(
        "{r} saved from your words: \"{}\"{kept}{}",
        truncate(&words, 140),
        retired_note(saved.retired.as_deref())
    ))
}

/// Whether the rule itself says that the user's words are behind it.
pub(crate) fn spoken(rule: &Rule) -> bool {
    rule.source == "user" || rule.user_words || rule.from_quote
}

/// Retires the least used rule that Reflector came up with by itself. What the user said or typed
/// stays, even above `max_rules`; so does the rule just added.
fn retire_overflow(state: &mut State, max_rules: i64, added: &str) -> Option<String> {
    if active_rules(state).count() as i64 <= max_rules {
        return None;
    }
    let told: Vec<String> = state
        .patterns
        .iter()
        .filter(|p| p.instructed || p.source == Source::Prompt)
        .map(|p| p.id.clone())
        .collect();
    // Words Reflector is sure of stay, as does what the user added. What it caught in passing can be
    // caught again.
    let spoken = |r: &Rule| match words_of(&r.text) {
        Some(_) => r.user_words,
        None => spoken(r) || r.pattern_id.as_ref().is_some_and(|p| told.contains(p)),
    };
    let victim = state
        .rules
        .iter_mut()
        .filter(|r| r.status == RuleStatus::Active && !spoken(r) && r.id != added)
        // One kept for the project has proven itself before: it goes after the new ones.
        .min_by_key(|r| (r.source == "memory", r.applied, r.created_turn))?;
    victim.status = RuleStatus::Retired;
    let (id, pattern) = (victim.id.clone(), victim.pattern_id.clone());
    if let Some(p) = pattern.and_then(|p| pattern_index(state, &p)) {
        state.patterns[p].no_auto = true;
    }
    Some(id)
}

/// A rule that was stored or changed.
#[derive(Debug, Clone)]
pub struct Saved {
    pub rule: Rule,
    pub warnings: Vec<String>,
    /// Rule retired to stay within `max_rules`.
    pub retired: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleSource {
    /// Written by the agent for a pattern.
    Auto,
    /// Typed by the user.
    User,
}

/// Validates and stores a rule. The error lists why it was rejected.
pub fn add_rule(
    state: &mut State,
    text: &str,
    pattern_id: Option<&str>,
    source: RuleSource,
    cfg: &Config,
) -> Result<Saved, Vec<String>> {
    let index = pattern_id.and_then(|id| pattern_index(state, id));
    if let (Some(id), None) = (pattern_id, index) {
        return Err(vec![format!("Unknown pattern {id}.")]);
    }
    let pattern = index.map(|i| state.patterns[i].clone());
    let result = validate_rule(text, &live(&state.rules), pattern.as_ref());
    let Some(parsed) = result.parsed.as_ref().filter(|_| result.ok()) else {
        return Err(result.errors);
    };
    let proposed =
        source == RuleSource::Auto && (cfg.mode == Mode::Confirm || cfg.confirm_risky && hard_to_undo(parsed));
    let rule = Rule {
        id: state.next_id('r'),
        text: parsed.text.clone(),
        status: if proposed {
            RuleStatus::Proposed
        } else {
            RuleStatus::Active
        },
        source: if source == RuleSource::User { "user" } else { "auto" }.to_owned(),
        pattern_id: pattern.as_ref().map(|p| p.id.clone()),
        mistake_type: pattern.as_ref().map(|p| p.kind),
        triggers: rule_triggers(parsed, pattern.as_ref()),
        created_turn: state.clock.turn,
        created_call: state.clock.tool_calls,
        created_at: now_iso(),
        baseline: pattern.as_ref().map_or(0, |p| p.count),
        after_paste: after_paste(state),
        ..Rule::default()
    };
    if let Some(i) = index {
        state.patterns[i].status = PatternStatus::Ruled;
        state.patterns[i].rule_id = Some(rule.id.clone());
    }
    state.rules.push(rule.clone());
    let retired = if proposed {
        None
    } else {
        retire_overflow(state, cfg.max_rules, &rule.id)
    };
    Ok(Saved {
        rule,
        warnings: result.warnings,
        retired,
    })
}

/// Whether this turn's message may hold pasted or generated text.
fn after_paste(state: &State) -> bool {
    state.last_prompt.turn == state.clock.turn && state.last_prompt.pasted
}

pub fn revise_rule(state: &mut State, id: &str, text: &str) -> Result<Saved, Vec<String>> {
    let index = rule_index(state, id)
        .filter(|&r| matches!(state.rules[r].status, RuleStatus::Active | RuleStatus::Proposed))
        .ok_or_else(|| vec![format!("No active rule {id}.")])?;
    let rule_id = state.rules[index].id.clone();
    let pattern = state.rules[index]
        .pattern_id
        .as_deref()
        .and_then(|p| pattern_index(state, p))
        .map(|p| state.patterns[p].clone());
    let others: Vec<_> = live(&state.rules).into_iter().filter(|r| r.id != rule_id).collect();
    let result = validate_rule(text, &others, pattern.as_ref());
    let Some(parsed) = result.parsed.clone().filter(|_| result.ok()) else {
        return Err(result.errors);
    };
    let (turn, call) = (state.clock.turn, state.clock.tool_calls);
    let pasted = after_paste(state);
    let rule = &mut state.rules[index];
    rule.after_paste |= pasted;
    rule.history.push(Revision {
        text: std::mem::take(&mut rule.text),
        recurrences: rule.recurrences,
        at: now_iso(),
        ..Revision::default()
    });
    if rule.memory_id.is_some() {
        rule.revised_text_pending = true;
        rule.memory_recurrences_synced = 0;
        rule.memory_struck = false;
    }
    rule.triggers = rule_triggers(&parsed, pattern.as_ref());
    rule.text = parsed.text;
    rule.proven = false;
    rule.plain = false;
    rule.user_words = false;
    rule.model_revised = false;
    rule.pending_revision = None;
    rule.recurrences = 0;
    rule.needs_revision = false;
    rule.created_turn = turn;
    rule.created_call = call;
    Ok(Saved {
        rule: rule.clone(),
        warnings: result.warnings,
        retired: None,
    })
}

/// Checks a rewrite and keeps it aside until the user approves it.
pub fn propose_revision(state: &mut State, id: &str, text: &str) -> Result<Saved, Vec<String>> {
    let saved = revise_rule(&mut state.clone(), id, text)?;
    if let Some(i) = rule_index(state, id) {
        state.rules[i].pending_revision = Some(saved.rule.text.clone());
    }
    Ok(saved)
}

/// Recurrences since the rule was first added, across revisions.
pub fn recurrences_after(rule: &Rule) -> i64 {
    rule.history.iter().map(|h| h.recurrences).sum::<i64>() + rule.recurrences
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Worked,
    Unproven,
    /// Recurred, but not often enough to need a rewrite.
    Partly,
    Failing,
}

pub fn verdict(state: &State, rule: &Rule) -> Verdict {
    if rule.needs_revision {
        return Verdict::Failing;
    }
    if recurrences_after(rule) > 0 {
        return Verdict::Partly;
    }
    // A rule that answers no mistake and was never brought up has shown nothing.
    if rule.pattern_id.is_none() && rule.applied == 0 {
        return Verdict::Unproven;
    }
    let exposure = (state.clock.tool_calls - rule.created_call).max(0) + rule.applied;
    if exposure >= 5 || rule.applied >= 1 {
        Verdict::Worked
    } else {
        Verdict::Unproven
    }
}

/// Whether a rule has stopped a mistake that was seen.
pub fn stopped_mistake(state: &State, rule: &Rule) -> bool {
    rule.pattern_id.is_some() && verdict(state, rule) == Verdict::Worked
}

pub fn set_rule_status(state: &mut State, index: usize, status: RuleStatus) {
    state.rules[index].status = status;
    if !matches!(status, RuleStatus::Removed | RuleStatus::Rejected) {
        return;
    }
    let rule = &state.rules[index];
    let linked = rule.pattern_id.as_deref().and_then(|p| pattern_index(state, p));
    if let Some(p) = linked {
        state.patterns[p].no_auto = true;
        state.patterns[p].instructed = false;
        if state.patterns[p].rule_id.as_deref() == Some(state.rules[index].id.as_str()) {
            state.patterns[p].rule_id = None;
            if state.patterns[p].status != PatternStatus::Dismissed {
                state.patterns[p].status = PatternStatus::Tracking;
                state.patterns[p].count = 0;
            }
        }
    }
}

/// "That was not a mistake": stops tracking it and takes back a rule Reflector made for it.
pub fn dismiss_pattern(state: &mut State, id: &str) -> Option<usize> {
    let index = pattern_index(state, id)?;
    state.patterns[index].status = PatternStatus::Dismissed;
    state.patterns[index].instructed = false;
    let dismissed = state.patterns[index].id.clone();
    state.edit_failures.retain(|_, failure| failure.pattern_id != dismissed);
    let rule = state.patterns[index]
        .rule_id
        .as_deref()
        .and_then(|r| rule_index(state, r))
        .filter(|&r| state.rules[r].source == "auto" && live_status(state.rules[r].status));
    if let Some(r) = rule {
        set_rule_status(state, r, RuleStatus::Removed);
    }
    Some(index)
}

fn live_status(status: RuleStatus) -> bool {
    matches!(status, RuleStatus::Active | RuleStatus::Proposed)
}

pub fn pending_patterns(state: &State) -> impl Iterator<Item = usize> + '_ {
    state
        .patterns
        .iter()
        .enumerate()
        .filter(|(_, p)| p.status == PatternStatus::Pending)
        .map(|(i, _)| i)
}
