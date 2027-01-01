//! The text Reflector puts into the agent's context, and the reader for what the agent writes back.

use std::collections::HashSet;
use std::hash::Hash;

use super::guard::last_fix;
use super::{active_rules, latest_mistake, mistake};
use crate::rules::words_of;
use crate::rules::{complete_rule, live, parse_rule, validate_rule};
use crate::state::{Config, Fix, Mode, Pattern, PatternStatus, Rule, Source, State};
use crate::text::{strip_quotes, truncate, unique};

pub fn build_warning(state: &State, pattern: &Pattern, identical: bool) -> String {
    let last = latest_mistake(state, pattern);
    let mut lines = Vec::new();
    if identical {
        let call = last.map_or("", |m| {
            if m.call_summary.is_empty() {
                &m.description
            } else {
                &m.call_summary
            }
        });
        lines.push(format!(
            "[Reflector] You re-ran the exact call that just failed ({}). Change the input or fix the cause before trying again.",
            truncate(call, 120)
        ));
    }
    if pattern.status == PatternStatus::Tracking && pattern.warned && pattern.count >= 2 {
        lines.push(format!(
            "[Reflector] Same mistake {} times (pattern {}, {}/{}): {}",
            pattern.count,
            pattern.id,
            pattern.kind,
            pattern.subtype,
            truncate(last.map_or("", |m| &m.description), 160)
        ));
        if let Some(fix) = last_fix(pattern) {
            let after = if fix.between.is_empty() {
                String::new()
            } else {
                format!(" (after: {})", fix.between.join("; "))
            };
            lines.push(format!(
                "  Last time this worked: {}{after}",
                truncate(&fix.worked, 140)
            ));
        }
        lines.push(
            "  Stop and find the cause before the next attempt. One more and Reflector will ask for a rule.".to_owned(),
        );
    }
    lines.join("\n")
}

fn quote_code(s: &str, max: usize) -> String {
    format!("`{}`", truncate(&s.replace('`', "'"), max))
}

/// A directory inside the project that a command moved into: `cd DIR && <the same command>`.
pub fn moved_into(failed: &str, worked: &str, cwd: &str) -> Option<String> {
    let found = re!(r#"^cd\s+(?:"([^"]+)"|'([^']+)'|([\w./\\:~-]+))\s*&&\s*(.+)$"#).captures(worked.trim())?;
    if found[4].trim() != failed.trim() || failed.trim().is_empty() {
        return None;
    }
    let given = [found[1], found[2], found[3]].concat().replace('\\', "/");
    let root = cwd.replace('\\', "/");
    let root = root.trim_end_matches('/');
    let drive = root.as_bytes().get(1) == Some(&b':');
    // Git Bash writes `C:/work` as `/c/work`.
    let given = match given.as_bytes() {
        [b'/', letter, b'/', ..] if drive && letter.is_ascii_alphabetic() => {
            format!("{}:{}", *letter as char, &given[2..])
        }
        _ => given,
    };
    let mut dir = given.as_str();
    if dir.starts_with('/') || dir.starts_with('~') || dir.as_bytes().get(1) == Some(&b':') {
        // Inside the project only, and said relative to it. Windows paths ignore case.
        let head = dir.get(..root.len()).filter(|_| !root.is_empty())?;
        if !(head == root || drive && head.eq_ignore_ascii_case(root)) {
            return None;
        }
        dir = dir[root.len()..].strip_prefix('/')?;
    }
    // A name the rule can hold as it is.
    if !re!(r"^[\w./-]+$").is_match(dir) {
        return None;
    }
    let dir = dir.trim_start_matches("./").trim_end_matches('/');
    let elsewhere = dir.is_empty() || dir == "." || dir.starts_with('-') || dir.split('/').any(|part| part == "..");
    (!elsewhere).then(|| dir.to_owned())
}

/// Whether the error says something was not where the command looked. A failing test, a lint or a
/// syntax error says nothing about the directory.
pub fn location_error(subtype: &str, error: &str) -> bool {
    if matches!(
        subtype,
        "test_failure" | "lint_error" | "type_error" | "syntax" | "runtime" | "missing_command"
    ) {
        return false;
    }
    matches!(subtype, "wrong_path" | "import_error")
        || re!(
            r"(?i)no such file|cannot find|could ?n[o']t (find|locate|open)|not found|does not exist|missing script|no tests? (files )?(found|ran|collected|specified)|no test files|no targets specified|no rule to make target|does not contain a gradle build|there is no pom in|no configuration files|no_importer_manifest|not a git repository|enoent|no [\w.-]+ found"
        )
        .is_match(error)
}

/// Programs that look at things or change files; running one instead of another command is not a fix.
const NOT_A_REPLACEMENT: &[&str] = &[
    "cat", "head", "tail", "less", "more", "grep", "rg", "find", "fd", "ls", "tree", "wc", "stat", "file", "which",
    "type", "echo", "printf", "man", "code", "vim", "vi", "nano", "rm", "mv", "cp", "chmod", "chown", "sed", "awk",
];

/// Whether the error says that `program` itself is not there.
fn says_missing(error: &str, program: &str) -> bool {
    let error = error.to_lowercase();
    let program = program.to_lowercase();
    let forms = [
        format!("{program}: command not found"),
        format!("command not found: {program}"),
        format!("{program}: not found"),
        format!("'{program}' is not recognized"),
        format!("env: {program}: no such file"),
        format!("env: '{program}': no such file"),
    ];
    forms.iter().any(|form| {
        error.match_indices(form.as_str()).any(|(at, _)| {
            // `ipython: command not found` is not about `python`.
            !error[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
    })
}

/// A program that does not exist here and the one that took its place, with the same arguments.
pub fn replaced_program(subtype: &str, error: &str, failed: &str, worked: &str) -> Option<(String, String)> {
    if subtype != "missing_command" {
        return None;
    }
    let (old, arguments) = failed.trim().split_once(' ')?;
    let (new, same) = worked.trim().split_once(' ')?;
    let program = re!(r"^[A-Za-z0-9_][A-Za-z0-9_.+-]*$");
    let usable = |name: &str| program.is_match(name) && !NOT_A_REPLACEMENT.contains(&name);
    (old != new
        && arguments == same
        && usable(old)
        && usable(new)
        && same_program(old, new)
        && says_missing(error, old))
    .then(|| (old.to_owned(), new.to_owned()))
}

/// Whether two names are one program: a version suffix, or a stand-in that takes the same
/// arguments. That `node --version` works says nothing about how to run `python --version`.
pub(super) fn same_program(old: &str, new: &str) -> bool {
    fn family(name: &str) -> &str {
        match name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
            "py" => "python",
            "nodejs" => "node",
            "podman" => "docker",
            "fdfind" => "fd",
            "batcat" => "bat",
            "gmake" => "make",
            "clang" => "gcc",
            "clang++" => "g++",
            other => other,
        }
    }
    family(old) == family(new)
}

/// The rule a verified fix speaks for, and whether it is about running from outside a directory.
/// Its words are the agent's own command and fixed phrases.
pub fn proven_rule(pattern: &Pattern, fix: &Fix, error: &str) -> Option<(String, bool)> {
    let head = pattern.command_head.as_str();
    // The program's name may hold dots, as `test.sh` and `python3.12` do.
    let plain = re!(r"^[A-Za-z0-9_+.-]*[A-Za-z0-9][A-Za-z0-9_+.-]*( [A-Za-z0-9_:+-]+){0,2}$");
    if !plain.is_match(head) {
        return None;
    }
    let moved = (!fix.dir.is_empty()).then(|| moved_into(&fix.failed_command, &fix.worked_command, &fix.dir));
    if let Some(dir) = moved.flatten() {
        // Looking around says nothing about how to do things here.
        let program = fix.failed_command.split_whitespace().next().unwrap_or("");
        let looks = NOT_A_REPLACEMENT.contains(&program) || matches!(program, "test" | "diff" | "pwd" | "cd");
        return (!looks && location_error(&pattern.subtype, error)).then(|| {
            let text = format!(
                "When running `{head}` without a `cd`, always run `cd {dir}` first because it failed outside that directory."
            );
            (text, true)
        });
    }
    let (old, new) = replaced_program(&pattern.subtype, error, &fix.failed_command, &fix.worked_command)?;
    let text = format!("When running `{old}`, always use `{new}` instead because `{old}` is not installed here.");
    Some((text, false))
}

/// `NAME=value` settings the working command added in front of the failing one.
fn env_prefix_fix(failed: &str, worked: &str) -> Option<String> {
    let g = re!(r"^((?:[A-Z_][A-Z0-9_]*=[^\s]+\s+)+)(.+)$").captures(worked.trim())?;
    (!re!(r"^[A-Z_][A-Z0-9_]*=").is_match(failed.trim())).then(|| g[1].trim().to_owned())
}

/// A rule the evidence supports, offered to the agent as a starting point.
pub fn draft_rule(state: &State, pattern: &Pattern) -> Option<String> {
    let fix = last_fix(pattern).filter(|_| pattern.source == Source::Tool)?;
    let error =
        latest_mistake(state, pattern).map_or(String::new(), |m| truncate(&m.error.replace(['"', '`'], "'"), 90));
    let because = if error.is_empty() {
        "because it failed repeatedly otherwise".to_owned()
    } else {
        format!("because it failed with \"{error}\"")
    };
    let between = |tools: &crate::text::Re, commands: &crate::text::Re| {
        fix.between.iter().any(|b| tools.is_match(b) || commands.is_match(b))
    };
    let read = between(
        re!(r"(?i)^(read|view|cat)(?-u:\b)"),
        re!(r"(?i)^bash: (cat|sed -n|head|tail)(?-u:\b)"),
    );
    let searched = between(
        re!(r"(?i)^(glob|grep|ls)(?-u:\b)"),
        re!(r"(?i)^bash: (ls|find|fd|rg)(?-u:\b)"),
    );
    let freed_port = fix
        .between
        .iter()
        .any(|b| re!(r"(?i)(?-u:\b)(lsof|kill|pkill|fuser)(?-u:\b)").is_match(b));
    let tool = &pattern.tool;
    let head = |fallback: &str| {
        if pattern.command_head.is_empty() {
            fallback.to_owned()
        } else {
            pattern.command_head.clone()
        }
    };

    let draft = if read && re!(r"(?i)edit|patch|write|str_replace").is_match(tool) {
        format!("When changing a file with the {tool} tool, always read the current file contents right before the edit and copy the text to replace from that output {because}.")
    } else if searched && pattern.subtype == "wrong_path" {
        format!("When opening files with {tool}, always verify the exact path using Glob or Grep first {because}.")
    } else if freed_port && pattern.subtype == "port_in_use" {
        format!(
            "When starting {}, always check and stop any process already bound to the port first {because}.",
            quote_code(&head("the dev server"), 30)
        )
    } else if let Some(dir) = (!fix.dir.is_empty())
        .then(|| moved_into(&fix.failed_command, &fix.worked_command, &fix.dir))
        .flatten()
    {
        let head = head(fix.failed_command.split_whitespace().next().unwrap_or(""));
        format!(
            "When running {}, always run it from the {} directory {because}.",
            quote_code(&head, 30),
            quote_code(&dir, 60)
        )
    } else if let Some((old, new)) = replaced_program(
        &pattern.subtype,
        latest_mistake(state, pattern).map_or("", |m| m.error.as_str()),
        &fix.failed_command,
        &fix.worked_command,
    ) {
        format!(
            "When running {}, always use {} instead {because}.",
            quote_code(&old, 30),
            quote_code(&new, 30)
        )
    } else if !fix.worked_command.is_empty()
        && !fix.failed_command.is_empty()
        && fix.worked_command != fix.failed_command
    {
        let head = head(fix.failed_command.split_whitespace().next().unwrap_or(""));
        match env_prefix_fix(&fix.failed_command, &fix.worked_command) {
            Some(vars) => format!(
                "When running {}, always set {} ({}) {because}.",
                quote_code(&head, 30),
                quote_code(&vars, 40),
                quote_code(&fix.worked_command, 60)
            ),
            None => format!(
                "When running {}, always use {} instead of {} {because}.",
                quote_code(&head, 30),
                quote_code(&fix.worked_command, 70),
                quote_code(&fix.failed_command, 70)
            ),
        }
    } else {
        return None;
    };
    validate_rule(&draft, &live(&state.rules), Some(pattern))
        .ok()
        .then_some(draft)
}

struct Group<'a> {
    description: &'a str,
    context: &'a str,
    turns: Vec<i64>,
    calls: Vec<&'a str>,
}

/// Occurrences with identical descriptions are folded together; the inputs that differ are shown.
fn occurrences(state: &State, pattern: &Pattern) -> String {
    let ids = &pattern.mistake_ids;
    let mut groups: Vec<Group> = Vec::new();
    for m in ids[ids.len().saturating_sub(12)..]
        .iter()
        .filter_map(|id| mistake(state, id))
    {
        match groups.iter_mut().find(|g| g.description == m.description) {
            Some(g) => {
                g.turns.push(m.turn);
                if !m.call_summary.is_empty() && !g.calls.contains(&m.call_summary.as_str()) {
                    g.calls.push(&m.call_summary);
                }
            }
            None => groups.push(Group {
                description: &m.description,
                context: &m.context,
                turns: vec![m.turn],
                calls: if m.call_summary.is_empty() {
                    vec![]
                } else {
                    vec![&m.call_summary]
                },
            }),
        }
    }
    let mut lines = Vec::new();
    for g in &groups[groups.len().saturating_sub(5)..] {
        let times = if g.turns.len() > 1 {
            format!(" (x{})", g.turns.len())
        } else {
            String::new()
        };
        let turns: Vec<String> = unique(g.turns.iter().copied())
            .iter()
            .map(ToString::to_string)
            .collect();
        lines.push(format!(
            "  - turn {}{times}: {}",
            turns.join(", "),
            truncate(g.description, 200)
        ));
        if !g.calls.is_empty() {
            let shown: Vec<String> = g.calls[g.calls.len().saturating_sub(3)..]
                .iter()
                .map(|c| truncate(c, 110))
                .collect();
            let s = if g.calls.len() > 1 { "s" } else { "" };
            lines.push(format!("      call{s}: {}", shown.join(" | ")));
        }
        if !g.context.is_empty() {
            lines.push(format!("      after your reply: \"{}\"", truncate(g.context, 140)));
        }
    }
    lines.join("\n")
}

pub fn build_rule_request(state: &State, pattern: &Pattern, cfg: &Config) -> String {
    let confirm = cfg.mode == Mode::Confirm;
    let verb = if confirm { "Proposing rule" } else { "Adding rule" };
    let place = if crate::harness::get(&state.platform).whole_turn {
        "your reply"
    } else {
        "the final message of your turn"
    };
    // The user has just said how it is to be done: there is nothing to work out, only to write down.
    if pattern.instructed && pattern.count < 2 && pattern.source == Source::Prompt {
        let existing: Vec<String> = active_rules(state).map(|r| format!("  {}. {}", r.id, r.text)).collect();
        let existing = match existing.is_empty() {
            true => String::new(),
            false => format!(
                "\nExisting rules (do not contradict or duplicate):\n{}",
                existing.join("\n")
            ),
        };
        let id = &pattern.id;
        // Where the words leave no doubt there is nothing to dismiss.
        let sure = state.last_prompt.lasting;
        let unless = match sure {
            true => String::new(),
            false => format!(" If it is only about the current task, write \"Reflector: dismiss {id}\" instead."),
        };
        return format!(
            "[Reflector] The user said how this is to be done (pattern {id}). Follow it. In {place}, on its own line:\n  {verb} [{id}]: \"When <situation>, always|never <action> because <reason>.\"\nWrite it in English.{unless}{existing}"
        );
    }
    let heading = if pattern.count < 2 {
        format!(
            "[Reflector] Remember this: pattern {} ({}/{}). The user said how it is to be done.",
            pattern.id, pattern.kind, pattern.subtype
        )
    } else {
        format!(
            "[Reflector] Repeated mistake: pattern {} ({}/{}) happened {} times this session.",
            pattern.id, pattern.kind, pattern.subtype, pattern.count
        )
    };
    let mut lines = vec![heading, occurrences(state, pattern)];
    if let Some(f) = last_fix(pattern) {
        let after = if f.between.is_empty() {
            String::new()
        } else {
            let steps: Vec<String> = f.between.iter().map(|b| truncate(b, 60)).collect();
            format!(", after: {}", steps.join("; "))
        };
        lines.push(format!(
            "What worked after an earlier failure: {}{after}",
            truncate(&f.worked, 140)
        ));
    }
    lines.push("Work out the root cause, then write ONE rule that would have prevented every occurrence:".to_owned());
    lines.push("  When <specific situation>, always|never <concrete action> because <brief reason>.".to_owned());
    lines.push("Name the tool, command, file type or topic. Max 2 sentences. Add to existing guidance; never weaken safety rules.".to_owned());
    if let Some(draft) = draft_rule(state, pattern) {
        lines.push(format!(
            "A draft from the evidence (improve it if the root cause is different): {draft}"
        ));
    }
    if active_rules(state).next().is_some() {
        lines.push("Existing rules (do not contradict or duplicate):".to_owned());
        lines.extend(active_rules(state).map(|r| format!("  {}. {}", r.id, r.text)));
    }
    lines.push(format!(
        "Put this line in {place}, on its own line, so Reflector can save it when the turn ends:"
    ));
    lines.push(format!("  {verb} [{}]: \"When …, always … because …\"", pattern.id));
    lines.push(
        if confirm {
            "The user approves it. Then apply it."
        } else {
            "It becomes active immediately. Apply it from now on, starting with the current task."
        }
        .to_owned(),
    );
    lines.push(format!(
        "If these were not really the same mistake, write \"Reflector: dismiss {}\" instead.",
        pattern.id
    ));
    lines.retain(|l| !l.is_empty());
    lines.join("\n")
}

pub fn build_revision_request(state: &State, rule: &Rule, pattern: Option<&Pattern>) -> String {
    let mut lines = vec![
        format!(
            "[Reflector] Rule {} did not prevent the mistake. It recurred {} times since it was added:",
            rule.id, rule.recurrences
        ),
        format!("  \"{}\"", rule.text),
    ];
    if let Some(last) = pattern.and_then(|p| latest_mistake(state, p)) {
        lines.push(format!(
            "  Latest: turn {}: {}",
            last.turn,
            truncate(&last.description, 200)
        ));
    }
    lines.push("Find what the rule missed and rewrite it. Put this line in your reply, on its own line:".to_owned());
    lines.push(format!("  Revising rule [{}]: \"When …, always … because …\"", rule.id));
    lines.join("\n")
}

/// Tells the model how to record a correction. It reads any language; Reflector only checks that the
/// quoted words are the user's.
pub const CORRECTION_NOTE: &str = "[Reflector] If a message from the user, in any language, corrects how you work or says how things are to be done from now on, put this line in the final message of your turn, on its own line and not in a code block, so it is remembered:\n  Reflector rule from \"<their words, copied exactly>\": \"When <situation>, always|never <action> because <reason>.\"\nWrite the rule in English. Only for the user's own words: not for a task, a question, a one-off detail or your own lesson. To change a rule listed above, write \"Reflector rule [r1] from …\" with its number.";

/// Identifies the set of active rules, to tell whether it changed since it was last injected.
pub fn rules_hash(state: &State) -> String {
    active_rules(state)
        .map(|r| format!("{}:{}", r.id, r.text))
        .collect::<Vec<_>>()
        .join("|")
}

pub fn rules_block(state: &State, heading: &str) -> String {
    if active_rules(state).next().is_none() {
        return String::new();
    }
    let mut lines = vec![format!(
        "[Reflector] {heading}. They were learned from earlier mistakes; follow them:"
    )];
    lines.extend(active_rules(state).map(|r| format!("  {}. {}", r.id, r.text)));
    if active_rules(state).any(|r| words_of(&r.text).is_some()) {
        lines.push(
            "What the user asks for now comes before any of these, and of two that disagree, their later words win."
                .to_owned(),
        );
    }
    lines.join("\n")
}

// ---------------------------------------------------------------- reading the agent's reply

#[derive(Debug, Default)]
pub struct Reply {
    /// (pattern id, rule text)
    pub adds: Vec<(Option<String>, String)>,
    /// (rule id, rule text)
    pub revisions: Vec<(String, String)>,
    pub dismissals: Vec<String>,
    /// Rules the model wrote from the user's words, which it quotes.
    pub quoted: Vec<Quoted>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Quoted {
    /// The rule this one changes, if the model names it.
    pub replaces: Option<String>,
    /// What the model says the user typed.
    pub said: String,
    pub text: String,
}

impl Reply {
    pub fn is_empty(&self) -> bool {
        self.adds.is_empty() && self.revisions.is_empty() && self.dismissals.is_empty() && self.quoted.is_empty()
    }

    /// Adds the lines of `later` that are not here yet, so a repeated line is read once.
    pub fn merge(&mut self, later: Reply) {
        fn add<T: Clone + Eq + Hash>(into: &mut Vec<T>, from: Vec<T>) {
            let mut seen: HashSet<T> = into.iter().cloned().collect();
            into.extend(from.into_iter().filter(|item| seen.insert(item.clone())));
        }
        add(&mut self.adds, later.adds);
        add(&mut self.revisions, later.revisions);
        add(&mut self.dismissals, later.dismissals);
        add(&mut self.quoted, later.quoted);
    }
}

/// The rule in what follows the colon. Prose after the closing quote is not part of it, while quotes
/// inside the rule are.
fn quoted_rule(captured: &str) -> String {
    let captured = captured.trim();
    let (close, body) = match captured.strip_prefix('"') {
        Some(body) => ('"', body),
        None => match captured.strip_prefix('“') {
            Some(body) => ('”', body),
            None => return strip_quotes(captured),
        },
    };
    let complete = |inner: &str| {
        inner.ends_with(['.', '!'])
            && inner.matches('"').count().is_multiple_of(2)
            && parse_rule(&complete_rule(inner)).is_some()
    };
    let end = body
        .match_indices(close)
        .map(|(i, _)| i)
        .take_while(|&i| i <= 1000)
        .find(|&i| complete(&body[..i]))
        .or_else(|| body.rfind(close));
    strip_quotes(end.map_or(body, |i| &body[..i]))
}

pub fn parse_agent_reply(message: &str) -> Reply {
    let mut reply = Reply::default();
    // The character and length of the code fence that is open.
    let mut fence: Option<(char, usize)> = None;
    for raw in message.lines() {
        let marker = raw.trim_start();
        let tick = marker.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = tick.map_or(0, |t| marker.chars().take_while(|&c| c == t).count());
        match (fence, tick) {
            // A block closes on its own mark, at least as long, with nothing after it.
            (Some((open, length)), Some(t)) if t == open && run >= length && marker[run..].trim().is_empty() => {
                fence = None;
            }
            // ``` `npm test` ``` on one line is inline code, not the start of a block.
            (None, Some(t)) if run >= 3 && !(t == '`' && marker[run..].contains('`')) => fence = Some((t, run)),
            _ => {}
        }
        // A quoted rule is read only where the model says it itself: at the start of a line, not in
        // a code block or a quotation, where a file's or a web page's words would be.
        let own_line = fence.is_none()
            && re!(r"(?i)^(?:\s*(?:[-*+]|\d+[.)])\s+|\s{0,3}(?:#{1,6}\s+)?)(?:\*\*|__|`)?reflector rule").is_match(raw);
        // Markdown bold goes from the lead-in only: a quoted rule may hold a glob such as `src/**/*.ts`.
        let (lead, rule) = raw.split_at(raw.find(['"', '“']).unwrap_or(raw.len()));
        let lead = re!(r"^[\s>*+-]+|\*\*").replace_all(lead, " ");
        let line = format!("{lead}{rule}");
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            continue;
        }
        // Small models drop the brackets, and mix the note's "Reflector rule" into the answer to a
        // request.
        let revise = re!(r"(?i)revising rule\s*\[?\s*#?(r\d+)(?-u:\b)\s*\]?\s*:\s*(.+)$");
        let add = re!(
            r"(?i)(?:i noticed .*?\.\s*)?(adding|proposing|reflector) rule\s*\[?\s*#?(p\d+)(?-u:\b)\s*\]?\s*:\s*(.+)$"
        );
        let loose = re!(r#"(?i)(?:i noticed .*?\.\s*)?(adding|proposing) rule\s*:\s*(["“].+)$"#);
        // The quote may be in any language, with that language's quotation marks.
        let quoting = re!(
            r#"(?i)reflector rule\s*(?:\[\s*#?(r\d+)\s*\]\s*)?from\s*[:：]?\s*["“「『«„](.+)["”」』»“]\s*(?::|：|->|→|=>)\s*(["“]?\s*when\s.+)$"#
        );
        if let Some(g) = quoting.captures(&line).filter(|_| own_line) {
            reply.quoted.push(Quoted {
                replaces: Some(g[1].to_lowercase()).filter(|id| !id.is_empty()),
                said: g[2].trim().to_owned(),
                text: complete_rule(&quoted_rule(g[3])),
            });
        } else if let Some(g) = revise.captures(&line) {
            reply
                .revisions
                .push((g[1].to_lowercase(), complete_rule(&quoted_rule(g[2]))));
        } else if let Some(g) = add.captures(&line) {
            reply
                .adds
                .push((Some(g[2].to_lowercase()), complete_rule(&quoted_rule(g[3]))));
        } else if let Some(g) = loose.captures(&line) {
            reply.adds.push((None, complete_rule(&quoted_rule(g[2]))));
        }
        for g in re!(r"(?i)reflector:\s*dismiss\s+#?(p\d+)").captures_all(&line) {
            reply.dismissals.push(g[1].to_lowercase());
        }
    }
    reply
}
