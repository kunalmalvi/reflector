//! The marked block Reflector adds to Hermes's and DeepSeek Harness's YAML. There is no YAML parser
//! here, so the rest of the file is never rewritten: the block is added only to a file it cannot
//! break, and removed only while it is exactly what was written.

use serde_json::json;

use super::doc::BOM;
use super::own::hook_event;

const HERMES_BEGIN: &str = "# >>> reflector: added by `reflector install hermes`";
/// Versions 1.1.0 and 1.2.0 marked DeepSeek's block with Hermes's line.
const DEEPSEEK_BEGIN: &str = "# >>> reflector: added by `reflector install deepseek`";
const END: &str = "# <<< reflector";

const HERMES_EVENTS: &[(&str, &str)] = &[
    ("on_session_start", "session-start"),
    ("pre_llm_call", "user-prompt"),
    ("pre_tool_call", "pre-tool"),
    ("post_tool_call", "post-tool"),
    ("pre_verify", "stop"),
    ("post_llm_call", "stop"),
];

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Hermes,
    DeepSeek,
}

impl Kind {
    fn begins(self, line: &str) -> bool {
        match self {
            Kind::Hermes => line == HERMES_BEGIN,
            Kind::DeepSeek => line == DEEPSEEK_BEGIN || line == HERMES_BEGIN,
        }
    }
}

/// Hermes's block: `run` gives the command for each of Reflector's events.
pub fn hermes_block<E>(mut run: impl FnMut(&str) -> Result<String, E>) -> Result<String, E> {
    let mut block = String::from("hooks:\n");
    for (event, hook) in HERMES_EVENTS {
        // Hermes splits the command itself and starts it without a shell. A JSON string is also a
        // YAML one.
        let command = json!(run(hook)?);
        block.push_str(&format!("  {event}:\n    - command: {command}\n      timeout: 10\n"));
    }
    Ok(block)
}

/// DeepSeek's block: one item of its list of changes.
pub fn deepseek_block(plugin: &str) -> String {
    // A YAML single-quoted string takes every character but the quote, which is doubled.
    let quoted = plugin.replace('\'', "''");
    format!("- insert:\n    - id: reflector\n      name: '{quoted}'\n")
}

/// Whether the lines between the markers are what `install` writes, for whatever program path.
fn as_written(kind: Kind, body: &str) -> bool {
    match kind {
        Kind::Hermes => {
            let mut commands = body
                .lines()
                .filter_map(|line| line.strip_prefix("    - command: "))
                .map(|quoted| serde_json::from_str::<String>(quoted).ok());
            hermes_block(|hook| {
                commands
                    .next()
                    .flatten()
                    .filter(|command| hook_event(command, "hermes") == Some(hook))
                    .ok_or(())
            })
            .is_ok_and(|block| block == body)
        }
        Kind::DeepSeek => body
            .lines()
            .nth(2)
            .and_then(|line| line.strip_prefix("      name: '")?.strip_suffix('\''))
            .map(|quoted| quoted.replace("''", "'"))
            .is_some_and(|path| path.ends_with("reflector.mjs") && deepseek_block(&path) == body),
    }
}

/// Where the marked block is, as byte offsets, and its lines.
struct Block {
    start: usize,
    end: usize,
    body: String,
}

fn find(kind: Kind, text: &str) -> Result<Option<Block>, ()> {
    let mut found: Option<Block> = None;
    let mut open: Option<(usize, String)> = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = at + if line.starts_with(BOM) { BOM.len_utf8() } else { 0 };
        at += line.len();
        let line = line.trim_start_matches(BOM).trim_end();
        match &mut open {
            None if kind.begins(line) => open = Some((start, String::new())),
            None => {}
            Some((from, body)) if line == END => {
                if found.is_some() {
                    return Err(());
                }
                found = Some(Block {
                    start: *from,
                    end: at,
                    body: std::mem::take(body),
                });
                open = None;
            }
            Some((_, body)) => {
                body.push_str(line);
                body.push('\n');
            }
        }
    }
    match open {
        Some(_) => Err(()),
        None => Ok(found),
    }
}

/// Whether the file has Reflector's marked block, changed or not.
pub fn marked(kind: Kind, text: &str) -> bool {
    !matches!(find(kind, text), Ok(None))
}

/// Whether the file runs Reflector, marked or not.
pub fn mentions(kind: Kind, text: &str) -> bool {
    text.lines()
        .map(|line| line.trim_start_matches(BOM).trim())
        .any(|line| {
            kind.begins(line)
                || (!line.starts_with('#')
                    && match kind {
                        Kind::Hermes => line.contains("reflector") && line.contains("--platform hermes"),
                        Kind::DeepSeek => {
                            line.starts_with("name:") && line.replace('\\', "/").contains("plugins/reflector.mjs")
                        }
                    })
        })
}

/// The key of a line that starts a mapping entry, and what follows the colon.
fn key_of(line: &str) -> Option<(&str, &str)> {
    let first = line.chars().next()?;
    let (key, rest) = if first == '"' || first == '\'' {
        let close = line[1..].find(first)? + 1;
        let key = &line[1..close];
        // Escapes could spell anything, `hooks` included.
        if key.contains('\\') {
            return None;
        }
        (key, line[close + 1..].trim_start().strip_prefix(':')?)
    } else {
        if "{}[]&*!|>%@`#,".contains(first) || ["- ", "? ", ": "].iter().any(|s| line.starts_with(s)) {
            return None;
        }
        let colon = line
            .match_indices(':')
            .map(|(i, _)| i)
            .find(|&i| line[i + 1..].chars().next().is_none_or(char::is_whitespace))?;
        let key = line[..colon].trim_end();
        // `<<` merges another mapping in, which may hold `hooks`.
        if key.contains(" #") || key == "<<" {
            return None;
        }
        (key, &line[colon + 1..])
    };
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some((key, rest.trim()))
}

/// Checks that the text is one block-style document at column 0, a mapping or a list, so that an
/// entry added at the end stays valid. Returns the keys of the mapping.
fn keys_of_document(text: &str, list: bool) -> Result<Vec<&str>, &'static str> {
    let shape = if list {
        "Its top level is not a list in block style"
    } else {
        "Its top level is not a mapping in block style"
    };
    let mut keys = Vec::new();
    let mut content = false;
    let mut started = false;
    // A key with its value on the lines below may have a list there, not indented.
    let mut open = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let marker = |m: &str| {
            line.strip_prefix(m)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        };
        if marker("---") || marker("...") {
            let rest = line[3..].trim();
            if marker("---") && !content && !started && (rest.is_empty() || rest.starts_with('#')) {
                started = true;
                continue;
            }
            return Err("It has a document marker (`---` or `...`)");
        }
        if line.starts_with([' ', '\t']) {
            if !content {
                return Err("Its top level is indented");
            }
            continue;
        }
        content = true;
        let item = line == "-" || line.starts_with("- ");
        if list {
            if !item {
                return Err(shape);
            }
        } else if item {
            if !open {
                return Err(shape);
            }
        } else {
            let (key, value) = key_of(line).ok_or(shape)?;
            open = value.is_empty() || value.starts_with(['#', '&', '!']);
            keys.push(key);
        }
    }
    Ok(keys)
}

/// Whether the first line after the block that says anything starts a new entry, so that none of it
/// belongs to the block.
fn stands_alone(kind: Kind, after: &str) -> bool {
    after
        .lines()
        .find(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .is_none_or(|line| !line.starts_with([' ', '\t']) && (kind == Kind::DeepSeek || !line.starts_with('-')))
}

/// The file with Reflector's block added or, with `block` empty, removed. An error says why the file
/// has to stay as it is and what to do about it.
pub fn edit(kind: Kind, before: &str, block: &str, install: bool) -> Result<String, String> {
    let by_hand = |why: &str| {
        format!(
            "{why}. Remove Reflector's lines and its two marker lines yourself, keeping your own, and run this again"
        )
    };
    let old = find(kind, before).map_err(|()| by_hand("Reflector's marker lines do not pair up"))?;
    let (head, tail) = match &old {
        Some(old) => {
            if !as_written(kind, &old.body) {
                return Err(by_hand("The lines between Reflector's markers were changed"));
            }
            if !stands_alone(kind, &before[old.end..]) {
                return Err(by_hand(
                    "The indented lines after Reflector's block belong to it, and would move elsewhere without it",
                ));
            }
            (&before[..old.start], &before[old.end..])
        }
        None => (before, ""),
    };
    let rest = format!("{head}{tail}");
    if !install {
        if mentions(kind, &rest) {
            return Err(by_hand("It runs Reflector outside a marked block"));
        }
        return Ok(if old.is_some() { rest } else { before.to_owned() });
    }

    // A byte order mark stays at the very start.
    let (bom, rest) = match rest.strip_prefix(BOM) {
        Some(rest) => ("\u{feff}", rest),
        None => ("", rest.as_str()),
    };
    let add = |why: &str| {
        let what = match kind {
            Kind::Hermes => "Add these events to its `hooks:` section",
            Kind::DeepSeek => "Add this item to its list",
        };
        format!("{why}. {what}:\n\n{block}")
    };
    let keys = keys_of_document(rest, kind == Kind::DeepSeek).map_err(add)?;
    // `hooks: {}` is the empty default; a second `hooks:` key would break the file.
    let empty_default = |line: &str| kind == Kind::Hermes && line.trim_start_matches(BOM).trim_end() == "hooks: {}";
    let defaults = rest.lines().filter(|line| empty_default(line)).count();
    if kind == Kind::Hermes && keys.iter().filter(|key| **key == "hooks").count() > defaults {
        return Err(add("It already has a `hooks:` section"));
    }
    if mentions(kind, rest) {
        return Err(by_hand("It already runs Reflector outside a marked block"));
    }

    let newline = if before.contains("\r\n") { "\r\n" } else { "\n" };
    let begin = match kind {
        Kind::Hermes => HERMES_BEGIN,
        Kind::DeepSeek => DEEPSEEK_BEGIN,
    };
    let marked = format!("{begin}\n{block}{END}\n").replace('\n', newline);
    let keep = |part: &str| -> String { part.split_inclusive('\n').filter(|line| !empty_default(line)).collect() };
    let head = keep(head.strip_prefix(BOM).unwrap_or(head));
    let tail = keep(tail);
    let gap = if head.is_empty() || head.ends_with('\n') {
        ""
    } else {
        newline
    };
    Ok(format!("{bom}{head}{gap}{marked}{tail}"))
}

/// Whether nothing is left in the file.
pub fn blank(text: &str) -> bool {
    text.trim_start_matches(BOM).trim().is_empty()
}
