//! Mistake detection: tool failures (from hook payloads) and user corrections (from prompts).
//! Everything here is deterministic and runs in a few milliseconds inside a hook.

use std::sync::LazyLock;

use std::path::Path;

use serde_json::Value;

use crate::intent::Marker;
use crate::state::{MistakeType, Source};
use crate::text::{
    fingerprint_error, first_error_line, fnv1a_hex, last_chars, normalize_error, one_line, redact, redact_clip,
    redact_start, take_chars, tokenize, truncate, unique, Re,
};

/// One detected mistake, before it is grouped into a pattern.
#[derive(Debug, Clone, Default)]
pub struct Detection {
    pub source: Source,
    pub kind: MistakeType,
    pub subtype: String,
    pub description: String,
    pub evidence: String,
    pub keywords: Vec<String>,
    pub signals: Vec<String>,
    /// Grouping key; tool failures always have one.
    pub key: String,
    // Tool failures.
    pub tool: String,
    pub tool_use_id: String,
    pub files: Vec<String>,
    pub command: String,
    pub command_head: String,
    pub call_summary: String,
    pub input_hash: String,
    pub error: String,
    pub fingerprint: String,
    /// A call that only looks, and found nothing: an answer rather than a mistake.
    pub probe: bool,
    // Corrections.
    pub score: f64,
    pub repeat: bool,
    /// The user said how it is to be done from now on.
    pub instruction: bool,
    /// Short enough, and not wrapped by the harness, to be the user's own words.
    pub typed: bool,
    pub ordinal: i64,
    /// What the agent said just before the correction.
    pub context: String,
}

// ---------------------------------------------------------------- tool calls

const RUN_COMMANDS: &[&str] = &[
    "python",
    "python3",
    "py",
    "node",
    "deno",
    "bun",
    "ruby",
    "php",
    "perl",
    "java",
    "javac",
    "kotlinc",
    "scala",
    "dotnet",
    "swift",
    "swiftc",
    "go",
    "cargo",
    "rustc",
    "gcc",
    "g++",
    "clang",
    "clang++",
    "make",
    "cmake",
    "ninja",
    "mvn",
    "gradle",
    "gradlew",
    "tsc",
    "jest",
    "vitest",
    "mocha",
    "pytest",
    "tox",
    "nox",
    "rspec",
    "rake",
    "mix",
    "elixir",
    "ghc",
    "stack",
    "cabal",
    "dart",
    "flutter",
    "eslint",
    "ruff",
    "mypy",
    "pyright",
    "flake8",
    "pylint",
    "phpunit",
    "ctest",
    "playwright",
    "cypress",
];
const PKG_RUNNERS: &[&str] = &[
    "npm", "pnpm", "yarn", "npx", "pnpx", "bunx", "uv", "poetry", "pipenv", "hatch", "pdm",
];
const READ_ONLY: &[&str] = &[
    "grep", "rg", "ag", "cat", "head", "tail", "less", "more", "ls", "find", "fd", "tree", "wc", "echo", "printf",
    "sed", "awk", "jq", "diff", "file", "stat", "which", "type",
];
pub(crate) const WRAPPERS: &[&str] = &[
    "sudo", "env", "time", "timeout", "nice", "command", "exec", "xargs", "nohup", "stdbuf",
];

/// How much of a command is read for its head and excerpts.
const COMMAND_WINDOW: usize = 4_000;

/// Whether a command head only looks at things, so that a non-zero status is an answer.
pub fn only_reads(head: &str) -> bool {
    let program = head.split(' ').next().unwrap_or("");
    READ_ONLY.contains(&program) || re!(r"^git (log|diff|show|blame|grep)").is_match(head)
}

fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn is_shell_tool(tool: &str) -> bool {
    re!(r"(?i)^(bash|shell|powershell|exec_command|local_shell|unified_exec)$").is_match(tool)
}

/// `command` as the shell reads its structure: each quoted or escaped part is a plain `q`, and
/// comments are gone. `None` if a quote is left open.
fn shell_skeleton(command: &str) -> Option<String> {
    let mut out = String::with_capacity(command.len());
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            // In `$'…'` a backslash escapes, the closing quote included.
            '$' if chars.as_str().starts_with('\'') => {
                chars.next();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        '\\' => {
                            chars.next();
                        }
                        _ => {}
                    }
                }
                out.push('q');
            }
            '\\' => {
                chars.next();
                out.push('q');
            }
            '\'' => {
                chars.by_ref().find(|&c| c == '\'')?;
                out.push('q');
            }
            '"' => loop {
                match chars.next()? {
                    '"' => {
                        out.push('q');
                        break;
                    }
                    '\\' => {
                        chars.next();
                    }
                    // Bash reads a quote inside `"${…}"` in ways not worth following.
                    '$' if chars.as_str().starts_with('{') => {
                        if chars.as_str().split('}').next()?.contains(['\'', '"']) {
                            return None;
                        }
                    }
                    _ => {}
                }
            },
            // A comment starts a word; `${#name}` and `a#b` do not.
            '#' if out.chars().next_back().is_none_or(|p| " \t\n;&|(".contains(p)) => {
                if chars.by_ref().any(|c| c == '\n') {
                    out.push('\n');
                }
            }
            c => out.push(c),
        }
    }
    Some(out)
}

/// Whether the exit status of `command` is that of everything it ran. A pipe, `;`, `||`, `&` or a
/// new line lets an earlier failure pass unseen; `&&` does not.
pub fn own_status(command: &str) -> bool {
    let Some(bare) = shell_skeleton(command.trim()) else {
        return false;
    };
    let bare = re!(r"[0-9]*>&[0-9]*-?|&>>?").replace_all(bare.trim(), " ");
    !bare.replace("&&", " ").contains(['|', ';', '&', '\n'])
}

/// Whether a command may move a shell that is kept from one call to the next.
pub fn changes_directory(command: &str) -> bool {
    re!(r"(?i)(?:^|[;&|({\n])[ \t]*(?:cd|pushd|popd|set-location|sl)(?:[ \t;&|\n]|$)").is_match(command)
}

/// Whether a call can only look, so that it cannot be why a later retry worked. What is not known
/// to be harmless counts as a change.
pub fn only_looks(tool: &str, command: &str) -> bool {
    every_part(tool, command, looks_only)
}

/// Whether a call leaves the files and services as they were: it only looks, or only runs checks.
pub fn leaves_unchanged(tool: &str, command: &str) -> bool {
    every_part(tool, command, |part| looks_only(part) || only_checks(part))
}

/// Runners that read the code and report on it.
const CHECKERS: &[&[&str]] = &[
    &["pytest"],
    &["jest"],
    &["vitest"],
    &["mocha"],
    &["rspec"],
    &["mypy"],
    &["pyright"],
    &["flake8"],
    &["pylint"],
    &["eslint"],
    &["ruff", "check"],
    &["cargo", "test"],
    &["cargo", "check"],
    &["cargo", "clippy"],
    &["go", "test"],
    &["go", "vet"],
    &["npm", "test"],
    &["pnpm", "test"],
    &["yarn", "test"],
];

/// Ways of running a program that do not change what it is asked to do.
const RUNNERS: &[&[&str]] = &[
    &["npx"],
    &["npm", "exec"],
    &["pnpm", "exec"],
    &["yarn"],
    &["bunx"],
    &["poetry", "run"],
    &["uv", "run"],
    &["pipenv", "run"],
    &["bundle", "exec"],
    &["python", "-m"],
    &["python3", "-m"],
    &["py", "-m"],
];

/// Whether a command only runs checks. A variable set for it, or a flag that says to fix, write or
/// update, can make a checker change things.
fn only_checks(part: &str) -> bool {
    let words: Vec<&str> = part.split_whitespace().collect();
    let checks = |words: &[&str]| {
        CHECKERS.iter().any(|checker| {
            words.len() >= checker.len() && base_name(words[0]) == checker[0] && words[1..checker.len()] == checker[1..]
        })
    };
    let runs_checker = checks(&words)
        || RUNNERS
            .iter()
            .any(|r| words.len() > r.len() && words.starts_with(r) && checks(&words[r.len()..]));
    let writes = |w: &&str| {
        matches!(*w, "-u" | "-w" | "-update")
            || [
                "--fix",
                "--write",
                "--apply",
                "--update",
                "--snapshot-update",
                "--force",
                "--regen",
                "--bless",
                "--accept",
            ]
            .iter()
            .any(|flag| w.starts_with(flag))
    };
    runs_checker && !words.iter().any(writes)
}

/// Whether `ok` holds for each command of a shell line that writes to no file, or whether the tool,
/// having no command, is one that only looks.
fn every_part(tool: &str, command: &str, ok: impl Fn(&str) -> bool) -> bool {
    if command.is_empty() {
        return re!(r"(?i)^(read|notebookread|grep|glob|ls|list_dir|list_directory|list_files|read_many_files|search|search_files|search_file_content|grep_search|find_by_name|codebase_search|webfetch|websearch|web_fetch|web_search|fetch|todowrite|todoread|update_plan|think|taskcreate|taskupdate|tasklist|taskget|toolsearch)$")
            .is_match(tool);
    }
    if !is_shell_tool(tool) || command.contains("$(") || command.contains('`') || command.contains("<(") {
        return false;
    }
    let Some(bare) = shell_skeleton(command) else {
        return false;
    };
    // Redirections that write nothing.
    let bare = re!(r"[0-9]*>&[0-9]+|(?:&|[0-9]*)>>?[ \t]*/dev/null").replace_all(&bare, " ");
    if bare.contains('>') {
        return false;
    }
    re!(r"&&|\|\||[;|&\n]").split(&bare).iter().all(|part| ok(part))
}

/// What joins a command to the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joint {
    Start,
    /// `&&`
    And,
    /// `;` or a new line
    Then,
    /// `||`
    Or,
    Pipe,
    /// `&`
    Back,
}

/// The commands of a shell line as words, split where the shell splits them: never inside quotes.
/// `None` for what cannot be followed by reading it: substitutions, here-documents, subshells and
/// quotes left open.
pub fn shell_commands(line: &str) -> Option<Vec<(Joint, Vec<String>)>> {
    let mut commands = Vec::new();
    let (mut words, mut word, mut joint) = (Vec::new(), String::new(), Joint::Start);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let joins = match c {
            '\'' | '"' => {
                word.push(c);
                loop {
                    let inner = chars.next()?;
                    word.push(inner);
                    if inner == c {
                        break;
                    }
                    if c == '"' && inner == '\\' {
                        word.push(chars.next()?);
                    }
                    if c == '"' && (inner == '`' || inner == '$' && chars.peek() == Some(&'(')) {
                        return None;
                    }
                }
                continue;
            }
            '\\' => {
                // At the end of a line it joins the next one to this.
                if chars.next_if_eq(&'\n').is_none() {
                    word.push(c);
                    word.extend(chars.next());
                }
                continue;
            }
            '`' | '(' | ')' => return None,
            '<' if next == Some('<') => return None,
            '#' if word.is_empty() => {
                while chars.next_if(|&c| c != '\n').is_some() {}
                continue;
            }
            '&' if next == Some('&') => {
                chars.next();
                Some(Joint::And)
            }
            // `2>&1` and `&>` redirect.
            '&' if word.ends_with('>') || next == Some('>') => None,
            '&' => Some(Joint::Back),
            '|' if next == Some('|') => {
                chars.next();
                Some(Joint::Or)
            }
            '|' => {
                chars.next_if_eq(&'&');
                Some(Joint::Pipe)
            }
            ';' | '\n' => Some(Joint::Then),
            _ => None,
        };
        if joins.is_none() && !c.is_whitespace() {
            word.push(c);
            continue;
        }
        if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if let Some(joins) = joins {
            if !words.is_empty() {
                commands.push((joint, std::mem::take(&mut words)));
                joint = joins;
            } else if joins != Joint::Then {
                // A new line after `&&`, `||` or `|` does not end the command.
                joint = joins;
            }
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    if !words.is_empty() {
        commands.push((joint, words));
    }
    Some(commands)
}

fn looks_only(part: &str) -> bool {
    let all: Vec<&str> = part.split_whitespace().collect();
    let words: Vec<&str> = all
        .iter()
        .copied()
        .skip_while(|w| re!(r"^[A-Za-z_][A-Za-z0-9_]*=").is_match(w))
        .collect();
    let Some((&program, mut rest)) = words.split_first() else {
        // `NAME=value` on its own changes the shell.
        return all.is_empty();
    };
    // `git -C dir status`
    while program == "git" && matches!(rest.first(), Some(&("-C" | "--no-pager"))) {
        let skip = if rest[0] == "-C" { 2 } else { 1 };
        rest = rest.get(skip..).unwrap_or(&[]);
    }
    let has = |flags: &[&str]| rest.iter().any(|w| flags.iter().any(|f| w.starts_with(f)));
    // A one-letter flag, also among others: `-ni`.
    let short = |letter: char| {
        rest.iter()
            .any(|w| w.starts_with('-') && !w.starts_with("--") && w.contains(letter))
    };
    let first = rest.first().copied().unwrap_or("");
    // `python --version` asks a program about itself.
    if !rest.is_empty() && rest.iter().all(|w| matches!(*w, "--version" | "--help" | "-V")) {
        return true;
    }
    match program.to_ascii_lowercase().as_str() {
        "ls" | "dir" | "cat" | "head" | "tail" | "grep" | "wc" | "stat" | "file" | "which" | "type" | "pwd"
        | "echo" | "printf" | "cd" | "test" | "[" | "du" | "df" | "basename" | "dirname" | "realpath" | "readlink"
        | "uname" | "whoami" | "date" | "printenv" | "true" | "get-childitem" | "get-content" | "get-location"
        | "select-string" | "test-path" => true,
        "rg" | "ag" => !has(&["--pre"]),
        "tree" => !short('o'),
        "sort" => !short('o') && !has(&["--output"]),
        "find" => !has(&["-delete", "-exec", "-ok", "-fprint", "-fls"]),
        "fd" => !short('x') && !short('X') && !has(&["--exec"]),
        "command" => first == "-v",
        "sed" => short('n') && !short('i') && !has(&["--in-place"]),
        "git" => match first {
            "status" | "log" | "diff" | "show" | "rev-parse" | "ls-files" | "blame" | "grep" => !has(&["--output"]),
            "branch" | "remote" => rest[1..]
                .iter()
                .all(|w| matches!(*w, "-a" | "-r" | "-v" | "-vv" | "--all")),
            _ => false,
        },
        "npm" | "pnpm" | "yarn" => matches!(first, "ls" | "list") || rest == ["run"],
        "pip" | "pip3" => matches!(first, "list" | "show" | "freeze"),
        _ => false,
    }
}

/// The directory a call starts in: the hook's, moved by a working directory among the arguments.
pub fn start_dir(cwd: &str, input: &Value) -> String {
    // Antigravity says `Cwd`.
    let given = ["workdir", "dir_path", "directory", "cwd", "Cwd", "working_dir"]
        .iter()
        .find_map(|key| input.get(*key).and_then(Value::as_str))
        .filter(|d| !d.is_empty() && *d != ".");
    let joined = match given {
        Some(dir) => Path::new(cwd).join(dir).to_string_lossy().into_owned(),
        None => cwd.to_owned(),
    };
    let trimmed = joined.trim_end_matches(['/', '\\']);
    trimmed.strip_suffix("/.").unwrap_or(trimmed).to_owned()
}

/// A command as it is stored, on one line: a new line that ends a command stays visible as `;`, or
/// `cd web` on one line and `npm test` on the next would read as one command.
pub fn on_one_line(command: &str) -> String {
    if let Some(commands) = shell_commands(command) {
        let mut line = String::new();
        for (joint, words) in commands {
            line.push_str(match joint {
                _ if line.is_empty() => "",
                Joint::Start | Joint::Then => "; ",
                Joint::And => " && ",
                Joint::Or => " || ",
                Joint::Pipe => " | ",
                Joint::Back => " & ",
            });
            line.push_str(&words.join(" "));
        }
        return one_line(&line);
    }
    let joined = re!(r"\\\r?\n").replace_all(command, " ");
    let joined = re!(r"(&&|\|\||\||;)[ \t\r]*\n").replace_all(&joined, "${1} ");
    one_line(&re!(r"[ \t\r]*\n\s*").replace_all(joined.trim(), "; "))
}

/// First meaningful words of a shell command: `cd app && npm run test -- -x` -> `npm run test`.
pub fn command_head(command: &str) -> String {
    // Before anything is cut or lowercased: a token may be the second word (`npm token …`).
    let command = redact_start(command, COMMAND_WINDOW);
    let segments: Vec<&str> = re!(r"&&|\|\||;|\n")
        .split(command.trim())
        .into_iter()
        .map(str::trim)
        // Agents often head a command with a line saying what it is for.
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .collect();
    let setup = re!(r"^(cd|pushd|popd|export|source|\.|set|unset)(?-u:\b)");
    let Some(segment) = segments
        .iter()
        .find(|s| !setup.is_match(s))
        .or_else(|| segments.first())
    else {
        return String::new();
    };
    let words: Vec<&str> = segment
        .split_whitespace()
        .filter(|w| !re!(r"^[A-Z_][A-Z0-9_]*=").is_match(w))
        .collect();
    // Sliced rather than removed from the front, which would be quadratic on a very long command.
    let mut words = &words[..];
    while words.first().is_some_and(|w| WRAPPERS.contains(w)) {
        let options = words[1..].iter().take_while(|w| w.starts_with('-')).count();
        words = &words[1 + options..];
        if words.first().is_some_and(|w| re!(r"^\d+[smh]?$").is_match(w)) {
            words = &words[1..];
        }
    }
    let Some(first) = words.first().filter(|w| !w.contains("[redacted")) else {
        return String::new();
    };
    let exe = re!(r"(?i)\.(exe|cmd|bat)$").replace_all(base_name(first), "");
    let depth = if PKG_RUNNERS.contains(&exe.as_str()) || matches!(exe.as_str(), "git" | "go" | "cargo") {
        2
    } else {
        1
    };
    let mut parts = vec![exe.as_str()];
    for word in &words[1..] {
        if word.starts_with(['-', '<', '>', '|', '&'])
            || word.contains(['\\', '/', '.', '=', ':'])
            || word.contains("[redacted")
            || parts.len() > depth
        {
            break;
        }
        parts.push(word);
    }
    take_chars(&parts.join(" ").to_lowercase(), 60).to_owned()
}

/// What a tool call touches: the command and any file paths (including paths inside a Codex patch).
#[derive(Debug, Clone, Default)]
pub struct CallTargets {
    pub tool: String,
    pub head: String,
    pub command: String,
    pub files: Vec<String>,
    pub writes: bool,
    pub reads: bool,
    /// May change what the next run sees: file writes, installs, git state changes.
    pub changes: bool,
}

fn command_of(input: &Value) -> String {
    let text = |key: &str| input.get(key).and_then(Value::as_str);
    if let Some(c) = text("command").or_else(|| text("cmd")) {
        return c.to_owned();
    }
    match input.get("command").and_then(Value::as_array) {
        Some(parts) => parts
            .iter()
            .map(|p| p.as_str().map_or_else(|| p.to_string(), str::to_owned))
            .collect::<Vec<_>>()
            .join(" "),
        None => String::new(),
    }
}

/// A path as it may be kept. What a tool calls a path can be a URL with a token in it. The end is
/// what names the file, so that is the part kept of a very long one.
fn stored_path(path: &str) -> String {
    const KEPT: usize = 400;
    // Read well past what is kept, so that a credential across the cut is seen whole.
    let path = last_chars(path, KEPT + 4_000);
    let clean = if path.contains("://") || path.contains('?') {
        redact(path)
    } else {
        // Name by name, so that `[token=uuid]` in a folder's name does not swallow the file's.
        path.split_inclusive(['/', '\\'])
            .map(|piece| {
                let name = piece.trim_end_matches(['/', '\\']);
                format!("{}{}", redact(name), &piece[name.len()..])
            })
            .collect()
    };
    last_chars(&clean, KEPT).to_owned()
}

pub fn call_targets(tool: &str, input: &Value) -> CallTargets {
    let command = command_of(input);
    let mut files: Vec<String> = ["file_path", "path", "notebook_path", "filename"]
        .iter()
        .filter_map(|k| input.get(*k).and_then(Value::as_str).map(str::to_owned))
        .collect();
    let is_patch_tool = re!(r"(?i)apply_patch").is_match(tool);
    let patch = input
        .get("patch")
        .and_then(Value::as_str)
        .or_else(|| input.get("input").and_then(Value::as_str))
        .unwrap_or(if is_patch_tool { &command } else { "" });
    for g in re!(r"(?Rm)^\*\*\* (?:Update|Add|Delete) File: ([^\r\n]+)$").captures_all(patch) {
        files.push(g[1].trim().to_owned());
    }
    let is_patch = is_patch_tool || re!(r"(?m)^\*\*\* Begin Patch").is_match(patch);
    let writes = is_patch
        || re!(r"(?i)^(edit|multiedit|write|notebookedit|str_replace|create_file|apply_patch)$").is_match(tool);
    let change_command = re!(
        r"(^|[\s;&|(])(sed -i|perl -p?i|tee|mv|cp|rm|mkdir|touch|chmod|ln|patch|git (apply|am|checkout|switch|restore|reset|stash|pull|merge|rebase|cherry-pick)|npm (i|install|ci|uninstall|update)|pnpm (i|install|add|remove|update)|yarn( add| install| remove)?(?-u:\b)|bun (i|install|add)|pip3? install|uv (add|sync|pip)|poetry (add|install|lock)|bundle( install)?(?-u:\b)|go (get|mod)|cargo (add|update)|brew install|apt(-get)? install|make (clean|install)|(?i:set-content|add-content|out-file|new-item|remove-item|move-item|copy-item|rename-item|clear-content))(\s|$)|[^<>&0-9]>{1,2}\s*[^\s&>]"
    );
    let changes = writes || (!is_patch && change_command.is_match(&command));
    CallTargets {
        tool: tool.to_owned(),
        head: if is_patch {
            String::new()
        } else {
            command_head(&command)
        },
        command: if is_patch { String::new() } else { command },
        files: unique(files.iter().map(|f| stored_path(f))),
        writes,
        reads: re!(r"(?i)^(read|view|notebookread)$").is_match(tool),
        changes,
    }
}

/// One-line description of a call, used as evidence of what failed and what worked.
pub fn summarize_call(tool: &str, input: &Value) -> String {
    let t = call_targets(tool, input);
    if !t.command.is_empty() {
        let command = redact_start(&t.command, COMMAND_WINDOW);
        return truncate(&format!("{}: {}", t.tool, one_line(&command)), 160);
    }
    if !t.files.is_empty() {
        let short: Vec<String> = t
            .files
            .iter()
            .map(|f| {
                let parts: Vec<&str> = f.split(['/', '\\']).collect();
                parts[parts.len().saturating_sub(2)..].join("/")
            })
            .collect();
        return truncate(&format!("{} {}", t.tool, redact(&short.join(", "))), 160);
    }
    let text = |key: &str| input.get(key).and_then(Value::as_str).filter(|s| !s.is_empty());
    match text("url").or_else(|| text("query")) {
        Some(url) => truncate(
            &format!("{} {}", t.tool, one_line(&redact_start(url, COMMAND_WINDOW))),
            160,
        ),
        None => truncate(&t.tool, 160),
    }
}

/// Identifies a call: the same tool with the same input. What an agent writes to describe a command
/// changes from one try to the next and changes nothing about what runs, so it is left out.
pub fn hash_input(tool: &str, input: &Value) -> String {
    let runs = input.get("command").or_else(|| input.get("cmd")).is_some();
    match input.as_object().filter(|_| runs) {
        Some(fields) => {
            let mut fields = fields.clone();
            fields.remove("description");
            fields.remove("justification");
            fnv1a_hex(&format!("{tool}\0{}", Value::Object(fields)))
        }
        None => fnv1a_hex(&format!("{tool}\0{input}")),
    }
}

// ---------------------------------------------------------------- tool failures

fn is_run_command(head: &str) -> bool {
    let mut words = head.split(' ');
    let exe = words.next().unwrap_or("");
    let sub = words.next().unwrap_or("");
    if RUN_COMMANDS.contains(&exe) {
        return true;
    }
    PKG_RUNNERS.contains(&exe)
        && (re!(r"^(test|run|build|exec|start|lint|check|typecheck|jest|vitest|tsc|pytest|x)?$").is_match(sub)
            || exe.ends_with('x'))
}

/// PowerShell's error records, for agents that run commands in it on Windows.
const POWERSHELL_SIGNALS: &str =
    r"(?i)cannot find path '[^'\r\n]*' because it does not exist|FullyQualifiedErrorId\s*:|CategoryInfo\s*:\s*\w+:";

/// Error signatures for shell output that arrives without an exit code (Codex).
static TEXT_FAILURE_SIGNALS: LazyLock<Vec<Re>> = LazyLock::new(|| {
    [
        r"(?i)command not found|is not recognized as (an internal or external command|the name of a cmdlet)",
        r"(?i)no such file or directory|cannot find the path|ENOENT",
        r"Traceback \(most recent call last\)",
        r"(?m)^\s*(E\s{2,})?[A-Z][A-Za-z]*(Error|Exception)(?-u:\b)[:\s]",
        r"(?Rm)^(ERROR|FAIL)(?-u:\b)|(?-u:\b)[1-9]\d* errors?(?-u:\b)( in |,|$)",
        r"(?m)npm ERR!|^npm error ",
        r"(?im)^\s*error(\[E\d+\])?:\s",
        r":\d+:\d+:\s*error:|error TS\d+:",
        r"(?m)^fatal: ",
        r"(?i)permission denied",
        r"(?m)^\s*FAILED(?-u:\b)|(?-u:\b)[1-9]\d* (failed|failing)(?-u:\b)|Tests?:\s+[1-9]\d* failed",
        r"panicked at|Segmentation fault|core dumped",
        r"(?im)^(Process )?exit(ed)?( with)? (code|status):?\s*[1-9]",
        r"(?i)apply_patch verification failed|failed to find expected lines|patch (rejected|failed)",
        r"(?-u:\b)(EADDRINUSE|ECONNREFUSED|ENOTFOUND|ERESOLVE|SQLITE_BUSY)(?-u:\b)",
        r#"(?i)CONFLICT \([^)]+\):|Cannot connect to the Docker daemon|relation "[^"]+" does not exist"#,
        POWERSHELL_SIGNALS,
    ]
    .iter()
    .map(|p| Re::new(p))
    .collect()
});

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(_) => true,
    }
}

/// The failure text in a hook payload, if the call failed.
fn extract_failure(input: &Value) -> Option<String> {
    if truthy(input.get("is_interrupt")) {
        return None;
    }
    if let Some(error) = input
        .get("error")
        .and_then(Value::as_str)
        .filter(|e| !e.trim().is_empty())
    {
        return Some(error.to_owned());
    }
    match input.get("tool_response") {
        Some(Value::Object(resp)) => {
            let code = ["exit_code", "exitCode", "returncode", "return_code"]
                .iter()
                .find_map(|k| resp.get(*k).filter(|v| !v.is_null()))
                .and_then(Value::as_i64);
            let flag = |k: &str, want: bool| resp.get(k) == Some(&Value::Bool(want));
            if flag("interrupted", true) {
                return None;
            }
            let flagged = flag("is_error", true)
                || flag("isError", true)
                || flag("success", false)
                || code.is_some_and(|c| c != 0);
            let has_error = resp.get("error").and_then(Value::as_str).is_some_and(|e| !e.is_empty());
            if !flagged && !has_error {
                return None;
            }
            let mut parts: Vec<String> = ["error", "stderr", "message", "output", "stdout"]
                .iter()
                .filter_map(|k| resp.get(*k).and_then(Value::as_str).map(str::to_owned))
                .collect();
            if let Some(content) = resp.get("content").filter(|c| truthy(Some(c))) {
                parts.push(content.to_string());
            }
            parts.retain(|p| !p.trim().is_empty());
            Some(if parts.is_empty() {
                format!(
                    "exit code {}",
                    code.map_or_else(|| "unknown".to_owned(), |c| c.to_string())
                )
            } else {
                parts.join("\n")
            })
        }
        Some(Value::String(resp)) if !resp.trim().is_empty() => {
            // Codex passes shell output as plain text without an exit code.
            let tool_input = input.get("tool_input").unwrap_or(&Value::Null);
            let head = command_head(&command_of(tool_input));
            let exe = head.split(' ').next().unwrap_or("");
            let sample = if resp.chars().count() > 6000 {
                format!("{}\n{}", take_chars(resp, 3000), last_chars(resp, 3000))
            } else {
                resp.clone()
            };
            // Search output that merely contains error text is not a failure.
            if READ_ONLY.contains(&exe) || re!(r"^git (log|diff|show|blame|grep)").is_match(&head) {
                let start = sample.split('\n').take(5).collect::<Vec<_>>().join("\n");
                let hard =
                    re!(r"(?im)command not found|is not recognized as|no such file or directory|^fatal: |ENOENT");
                let powershell = re!(POWERSHELL_SIGNALS).is_match(&start);
                return (hard.is_match(&start) || powershell).then_some(sample);
            }
            TEXT_FAILURE_SIGNALS
                .iter()
                .any(|re| re.is_match(&sample))
                .then_some(sample)
        }
        _ => None,
    }
}

fn classify(tool: &str, head: &str, text: &str) -> (MistakeType, &'static str) {
    use MistakeType::{Code, ToolUsage};
    let t = text.to_lowercase();
    let has = |re: &Re| re.is_match(&t);
    if re!(r"(?i)^(edit|multiedit|str_replace|notebookedit|apply_patch)$").is_match(tool) {
        let subtype = if has(re!(r"not been read|read it first|must read")) {
            "read_before_edit"
        } else if has(re!(
            r"not found|no match|did not match|failed to find|verification failed"
        )) {
            "edit_mismatch"
        } else if has(re!(r"not unique|multiple (matches|occurrences)|found \d+ matches")) {
            "ambiguous_edit"
        } else if has(re!(r"modified since|has been modified|changed on disk")) {
            "stale_file"
        } else {
            "wrong_params"
        };
        return (ToolUsage, subtype);
    }
    if re!(r"(?i)^(write|create_file)$").is_match(tool) {
        let read_first = has(re!(r"not been read|read it first"));
        return (ToolUsage, if read_first { "read_before_edit" } else { "wrong_params" });
    }
    if re!(r"(?i)^(read|view|glob|grep|ls|notebookread)$").is_match(tool) {
        let missing = has(re!(r"does not exist|no such file|not found|enoent"));
        return (ToolUsage, if missing { "wrong_path" } else { "wrong_params" });
    }
    if re!(r"(?i)^(bash|shell|powershell|exec_command|local_shell|unified_exec)$").is_match(tool) {
        let shell_rules: [(&Re, &'static str); 6] = [
            (
                re!(r"(?m)command not found|is not recognized as|^(?:/bin/)?(?:ba|da)?sh: [0-9]+: [^ \n:]+: not found"),
                "missing_command",
            ),
            (
                re!(
                    r"unknown (option|flag|command|argument|switch|subcommand)|unrecognized (option|argument|arguments|flag|subcommand)|invalid (option|argument|flag|switch|value for)|illegal option|usage:|requires an argument|no such (option|subcommand)|unexpected argument|missing (required )?argument"
                ),
                "wrong_params",
            ),
            (
                re!(r"(?-u:\b)eaddrinuse(?-u:\b)|address already in use|port \d+ is already in use"),
                "port_in_use",
            ),
            (re!(r"timed? ?out|timeout"), "timeout"),
            (
                re!(r"permission denied|(?-u:\b)eacces(?-u:\b)|operation not permitted"),
                "permission",
            ),
            (
                re!(
                    r"(?-u:\b)eresolve(?-u:\b)|peer dep|could not resolve dependency|no matching distribution|resolutionimpossible|version solving failed|lockfile.*out of date"
                ),
                "dependency_error",
            ),
        ];
        // A command whose job is to reach another machine, and could not.
        if re!(r"^(curl|wget|apt|apt-get|brew|(npm|pnpm|yarn|bun) (i|install|ci|add|update|view|info|audit|outdated)|pip3? (install|download)|uv (add|sync|pip)|poetry (add|install|lock|update)|git (push|pull|fetch|clone|ls-remote)|go (get|mod)|docker (pull|push))(?-u:\b)")
            .is_match(head)
            // Being refused access is the agent's to solve, by another remote or account.
            && !has(re!(r"permission to [^\n]{1,100}? denied"))
            && has(re!(
                r"tunnel connection failed|proxyerror|could not resolve host|failed to connect|couldn't connect|connection (refused|reset|timed out)|(?-u:\b)(econnrefused|enotfound|econnreset|etimedout|eai_again|e403)(?-u:\b)|temporary failure in name resolution|network is unreachable|403 forbidden|returned error: (403|429|5[0-9][0-9])|502 bad gateway|503 service unavailable|429 too many requests"
            ))
        {
            return (ToolUsage, "network_error");
        }
        if let Some((_, subtype)) = shell_rules.iter().find(|(re, _)| has(re)) {
            return (ToolUsage, subtype);
        }
        if re!(r"^git(?-u:\b)").is_match(head)
            && has(re!(
                r"merge conflict|conflict \(|not a git repository|non-fast-forward|uncommitted changes|would be overwritten|detached head|already exists"
            ))
        {
            return (ToolUsage, "git_error");
        }
        if has(re!(
            r"(?-u:\b)(?:econnrefused|enotfound|econnreset)(?-u:\b)|socket hang up|502 bad gateway|503 service unavailable|429 too many requests"
        )) {
            return (ToolUsage, "network_error");
        }
        if has(re!(
            r#"cannot connect to the docker daemon|no such container|(?-u:\b)sqlite_busy(?-u:\b)|relation "[^"]+" does not exist|database .* does not exist"#
        )) {
            return (ToolUsage, "env_error");
        }
        if is_run_command(head) {
            if re!(r"^(eslint|ruff|biome|prettier|flake8|pylint|clippy|golangci-lint)(?-u:\b)").is_match(head) {
                return (Code, "lint_error");
            }
            let code_rules: [(&Re, &'static str); 5] = [
                (
                    re!(r"syntaxerror|syntax error|unexpected token|parse error|indentationerror|unexpected (end|eof)"),
                    "syntax",
                ),
                (
                    re!(
                        r"error ts\d+|typeerror|type error|mismatched types|cannot find name|is not assignable|has no attribute|attributeerror"
                    ),
                    "type_error",
                ),
                (
                    re!(r"assert|expect\(|(?-u:\b)failed(?-u:\b)|failing|tests? failed"),
                    "test_failure",
                ),
                (
                    re!(
                        r"modulenotfounderror|cannot find module|no module named|importerror|could not resolve|unresolved import"
                    ),
                    "import_error",
                ),
                (
                    re!(r"traceback|exception|panicked|segmentation fault|uncaught|unhandled"),
                    "runtime",
                ),
            ];
            let subtype = code_rules.iter().find(|(re, _)| has(re)).map_or("build", |(_, s)| s);
            return (Code, subtype);
        }
        let missing = has(re!(
            r"no such file or directory|cannot find (the )?path|enoent|does not exist"
        ));
        return (ToolUsage, if missing { "wrong_path" } else { "failed_command" });
    }
    if re!(r"(?i)^(webfetch|websearch|fetch)$").is_match(tool) {
        return (ToolUsage, "failed_request");
    }
    (ToolUsage, "wrong_params")
}

/// Reads a `PostToolUse` or `PostToolUseFailure` payload. Interrupts and user denials are not
/// mistakes.
pub fn detect_tool_failure(input: &Value) -> Option<Detection> {
    // Redacted before clipping, which could cut a credential in two and hide its shape.
    let text = redact_clip(&extract_failure(input)?);
    let denial = re!(
        r"(?i)user (doesn't|does not) want|was (rejected|denied) by the user|user (rejected|denied|declined)|permission to use .* (was )?denied|operation (was )?cancell?ed by (the )?user|interrupted by user"
    );
    if denial.is_match(&text) {
        return None; // the user said no; that is a decision, not an agent mistake
    }
    let tool = input
        .get("tool_name")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .unwrap_or("unknown")
        .to_owned();
    let tool_input = input.get("tool_input").unwrap_or(&Value::Null);
    let targets = call_targets(&tool, tool_input);
    let head = targets.head.clone();
    let (kind, subtype) = classify(&tool, &head, &text);
    let fingerprint = fingerprint_error(&text);
    let error = truncate(&one_line(&first_error_line(&text)), 180);
    // Redacted whole: the file tag below keeps only a piece, too short to be recognised later.
    let target = ["file_path", "path", "url"]
        .iter()
        .find_map(|k| tool_input.get(*k).and_then(Value::as_str))
        .map_or_else(String::new, |t| redact_start(t, COMMAND_WINDOW));
    let at = if head.is_empty() {
        String::new()
    } else {
        format!(" in `{}`", truncate(&head, 40))
    };
    let file = if target.is_empty() {
        String::new()
    } else {
        format!(" [{}]", truncate(base_name(&target), 50))
    };
    let words = subtype.replace('_', " ");
    let shown = redact_start(&targets.command, COMMAND_WINDOW);
    let command = truncate(&on_one_line(&shown), 200);
    let evidence = [shown.as_str(), target.as_str(), error.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" | ");
    // A test failure's fingerprint is only its name; the error line supplies the words.
    let line = normalize_error(&first_error_line(&text));
    let keywords = tokenize(
        &format!("{head} {words} {}", re!(r"<(?-u:\w)+>").replace_all(&line, " ")),
        10,
    );
    Some(Detection {
        source: Source::Tool,
        kind,
        subtype: subtype.to_owned(),
        tool_use_id: input
            .get("tool_use_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        files: targets.files,
        command,
        call_summary: summarize_call(&tool, tool_input),
        input_hash: hash_input(&tool, tool_input),
        key: format!("{}|{head}|{subtype}|{fingerprint}", tool.to_lowercase()),
        description: truncate(&format!("{tool} {words}{at}: {error}{file}"), 220),
        evidence: truncate(&one_line(&evidence), 300),
        probe: matches!(subtype, "wrong_path" | "failed_command") && only_looks(&tool, &targets.command),
        command_head: head,
        fingerprint,
        keywords,
        error,
        tool,
        ..Detection::default()
    })
}

// ---------------------------------------------------------------- user corrections

struct Signal {
    kind: MistakeType,
    weight: f64,
    pattern: Re,
    /// Matched against the original prompt (case matters) instead of its lowercase head.
    raw: bool,
}

static SIGNALS: LazyLock<Vec<Signal>> = LazyLock::new(|| {
    use MistakeType::{Code, Reasoning, Recall};
    let signal = |kind, weight, pattern: &str| Signal {
        kind,
        weight,
        // `\b` is the ASCII word boundary.
        pattern: Re::new(&pattern.replace(r"\b", r"(?-u:\b)")),
        raw: false,
    };
    let mut all = vec![
        // recall: the user points back at something already said
        signal(
            Recall,
            2.0,
            r"\b(as|like) i (already |just |have |had )?(said|mentioned|told you|explained|asked|wrote|noted|specified|stated)\b",
        ),
        signal(
            Recall,
            2.0,
            r"\bi (already|just|literally|specifically|explicitly|clearly|did) (said|say|told|tell|mentioned|asked|explained|wrote|specified|stated)\b",
        ),
        signal(Recall, 2.0, r"\bi('ve| have)? (told|asked) you\b"),
        signal(
            Recall,
            2.0,
            r"\byou (forgot|ignored|didn't remember|didn't listen|didn't read|keep forgetting|keep ignoring|are ignoring|missed what i)\b",
        ),
        signal(
            Recall,
            2.0,
            r"\b(remember|recall) (that |when )?i (said|told|asked|mentioned)\b",
        ),
        signal(
            Recall,
            1.5,
            r"\bwe (already )?(discussed|agreed|decided|covered|established) (this|that|on|it)\b",
        ),
        signal(
            Recall,
            1.5,
            r"\b(re-?read|go back to|look at) (what i (said|wrote)|my (earlier|previous|last|original) (message|instructions?|request))\b",
        ),
        signal(Recall, 2.0, r"\bi said\b.{1,60}\bnot\b"),
        signal(Recall, 2.0, r"\bwhy are you still\b"),
        // reasoning: wrong assumption, flawed logic, missed case
        signal(Reasoning, 2.0, r"^\s*(no|nope|nah|wrong)\s*[,.!:;-]"),
        signal(
            Reasoning,
            2.0,
            r"\b(that's|that is|this is|it's|it is|you're|you are|that was|this was) (wrong|incorrect|not (right|correct|true|accurate|what i (asked|wanted|meant|said)))\b",
        ),
        signal(Reasoning, 2.0, r"\bnot what i (asked|meant|wanted|said|requested)\b"),
        signal(
            Reasoning,
            2.0,
            r"\byou (misunderstood|misread|misinterpreted|got (it|that|this) wrong|assumed wrong|made (a|an|the) (wrong )?assumption)\b",
        ),
        signal(
            Reasoning,
            2.0,
            r"\b(?:don't|do not|never) use .{1,40}\b(?:use|switch to|prefer)\b",
        ),
        signal(Reasoning, 2.0, r"\b(?:please )?use .{1,35} instead of\b"),
        signal(
            Reasoning,
            2.0,
            r"\b(?:revert|undo|roll ?back) (?:that|this|those|the last|your)\b",
        ),
        signal(
            Reasoning,
            1.5,
            r"\byou (missed|overlooked|didn't (consider|handle|account for|check|think about))\b",
        ),
        signal(
            Reasoning,
            1.5,
            r"\b(don't|do not|stop|quit) (assume|assuming|guess|guessing|making assumptions|inventing|making (things|stuff) up)\b",
        ),
        signal(
            Reasoning,
            1.5,
            r"\bwrong (file|function|method|class|approach|assumption|answer|language|version|path|directory|folder|branch|tool|command|api|library|package|framework|module|endpoint|repo|database|table|value|format|order)\b",
        ),
        signal(
            Reasoning,
            1.5,
            r"\b(that|this|it) (doesn't|does not|won't|will not|can't|cannot) work because\b",
        ),
        signal(
            Reasoning,
            1.5,
            r"\bstop (using|doing|adding|changing|writing|creating|calling|putting)\b",
        ),
        signal(Reasoning, 1.0, r"\bthat's not (it|how|why|right)\b"),
        signal(Reasoning, 1.0, r"^\s*actually[,\s]"),
        signal(
            Reasoning,
            1.0,
            r"\bwhy (did|would|do) you (use|add|change|assume|do|pick|choose|delete|remove)\b",
        ),
        // code: the produced code is broken
        signal(
            Code,
            2.0,
            r"\b(there's|there is|still|you (added|introduced)|has|have) (a |another )?(bug|regression)\b",
        ),
        signal(Code, 2.0, r"\b(you|that|this|it) broke\b"),
        signal(
            Code,
            2.0,
            r"\b(it|this|that|the (code|script|app|build|test|tests|function|page|program|query)|tests?) (still )?(crash(es|ed)?|throws?|threw|fails?|failed|is failing|are failing|breaks|broke|(doesn't|does not|won't|didn't) (compile|build|run|work)|is broken|is not working|isn't working|not working)\b",
        ),
        signal(
            Code,
            2.0,
            r"\bstill (broken|failing|crashing|not working|doesn't work|does not work|getting (an |the )?(same )?error)\b",
        ),
        signal(
            Code,
            2.0,
            r"\b(same|another|new) (error|exception|failure|stack ?trace)\b",
        ),
    ];
    // Shapes rather than phrases. A clause opener keeps "the chart you added" apart from "you added".
    const OPEN: &str = r"(?:^|[.!?;:\n—]\s*|,\s*|\s-\s*)(?:(?:so|and|but|um|uh|hmm|wait|also)[, ]+)?";
    // The agent is told what it did.
    all.push(signal(
        Reasoning,
        2.0,
        r"\b(?:you|u)(?:'ve| have| had)?(?: just| also| only| completely| literally| even| still| went and)? (?:broke|broken|deleted|removed|overwrote|clobbered|wiped|skipped|ignored|invented|hard-?coded|swapped|force[- ]pushed|forgot|misread|misnamed|went ahead|made (?:that|it|this|them) up|left (?:out|off))\b",
    ));
    all.push(signal(
        Reasoning,
        2.0,
        &format!(r"{OPEN}(?:you|u)(?:'ve| have| had)?(?: just| only| also| actually)? (?:replaced|added|changed|edited|renamed|moved|rewrote|ran|run|used|put|installed|closed|typed|translated|patched|answered|assumed|committed|pushed|stopped|updated|created|converted|wrote|made|dropped|left)\b"),
    ));
    all.push(signal(
        Reasoning,
        2.0,
        r"\byou(?:'re| are) (?:still |now |just )?(?:editing|solving|parsing|looking|using|doing|changing|ignoring|guessing|overwriting|testing|reading|running|writing|going in circles)\b",
    ));
    all.push(signal(
        Reasoning,
        2.0,
        r"\byou (?:closed|ran|run|used|edited|picked|chose|changed|deleted|opened|have|got|took) (?:\S+ )?wrong\b",
    ));
    // The user points at what they asked for.
    all.push(signal(
        Recall,
        2.0,
        r"\bi (?:only |just |did |specifically |already )?(?:asked|said|told|meant|wanted|mentioned|described|specified|explained|requested)\b",
    ));
    all.push(signal(
        Recall,
        2.0,
        r"\b(?:i (?:never|didn't|did not) (?:say|ask|tell)|nobody (?:said|asked)|i gave you|on purpose|(?:was|for) a reason|(?:was|were) (?:only )?(?:supposed|meant) to|supposed to be)\b",
    ));
    all.push(signal(
        Recall,
        2.0,
        r"\b(?:we (?:don't|do not|never) use .{1,30}\bhere|everything else (?:here )?(?:is|uses)|the rest of (?:this|the) (?:repo|file|project|code(?:base)?) (?:is|uses))\b",
    ));
    all.push(signal(
        Reasoning,
        2.0,
        &format!(r"{OPEN}(?:you|u) (?:didn't|did not) (?:update|run|add|remove|fix|include|test|read|save|commit|rename|write)\b"),
    ));
    all.push(signal(
        Reasoning,
        2.0,
        r"\bwhy (?:did|would) you (?:(?:delete|remove|overwrite|rewrite|rename|revert) (?:my|our)|(?:touch|overwrite) (?:my|our|the))\b",
    ));
    all.push(signal(Reasoning, 2.0, r"^\s*not that (?:one|[a-z]+),\s"));
    // Put it the way it was.
    all.push(signal(
        Reasoning,
        2.0,
        r"\b(?:put|change|switch|roll|bring) (?:that|it|them|this|those|these|the .{1,30}?) back\b",
    ));
    all.push(signal(
        Reasoning,
        2.0,
        r"\b(?:go|change|switch|revert) back to (?:the )?(?:previous|old|original|earlier|last|how)\b",
    ));
    all.push(signal(
        Reasoning,
        2.0,
        r"\b(?:scrap|undo|redo|revert) (?:all (?:of )?)?(?:that|this|it|those|these)\b|^\s*(?:please )?(?:revert|undo)\s*[.!]*\s*$|\brestore\b.{0,80}\b(?:gone|deleted|removed)\b",
    ));
    // Not the right thing.
    all.push(signal(
        Reasoning,
        2.0,
        &format!(r"{OPEN}(?:that's|thats|this is|it's|its) not\b|^\s*(?:wrong\b|not (?:quite|like that|this|the)\b)"),
    ));
    all.push(signal(
        Reasoning,
        2.0,
        r"\b(?:(?:this|that|it)(?:'s| is)? (?:much |way |even )?(?:worse|over-?engineered)|worse than|there(?:'s| is) no such|that (?:method|function|flag|option|command) (?:doesn't|does not) exist)\b|^\s*too much\b",
    ));
    all.push(signal(
        Reasoning,
        2.0,
        &format!(r"{OPEN}(?:please )?(?:stop|quit) [a-z]+ing\b"),
    ));
    all.push(signal(
        Reasoning,
        2.0,
        r"^\s*(?:(?:wait|um|uh|hmm)[, ]+)?(?:why (?:is|are) there\b|why did (?:the|my) .{1,60}?\b(?:change|jump|disappear|move)\b)|\bin (?:this|the) diff\b",
    ));
    // It does not work, or something is gone.
    all.push(signal(
        Code,
        2.0,
        r"\bstill (?:blank|white|empty|there|wrong|broken|missing|the same|showing|happening|getting|seeing|slow|not|no|does|doesn't|failing|crashing)\b",
    ));
    all.push(signal(
        Code,
        2.0,
        r"\b(?:(?:same|identical) (?:\S+ )?(?:as|to) (?:before|last time)|stopped working|(?:no longer|can't|cannot|won't|doesn't) .{0,30}\banymore|worked .{0,30}\b(?:ago|before)|does (?:absolutely )?nothing)\b",
    ));
    all.push(signal(
        Code,
        2.0,
        r"\b(?:(?:is|are) (?:just |now |all )?gone|vanished|disappeared|made .{1,40}?\bdisappear|got (?:clobbered|deleted|wiped|overwritten)|where did (?:the|my) .{1,30}?\bgo)\b",
    ));
    all.push(signal(
        Code,
        2.0,
        r"\b(?:since|after|before|because of) (?:your|that|the last) (?:\S+ )?(?:change|edit|tweak|rename|update|commit|refactor|fix|reorgani[sz]ation|patch)\b|\byour (?:\S+ )?(?:change|edit|tweak|fix|rename|update|refactor|patch|regex|version|code) (?:made|broke|rejects|removed|deleted|doesn't|does not)\b",
    ));
    all.push(signal(
        Recall,
        2.0,
        r"\b(?:told you|i did (?:ask|say|tell)|as (?:i )?(?:asked|requested))\b",
    ));
    all.push(signal(
        Reasoning,
        2.0,
        r"\b(?:did you (?:actually|even)|you just (?:put|added|deleted|removed|changed|ran|wrote|made|did|broke|committed|pushed|overwrote)|you(?:'ve| have) been [a-z]+ing|(?:and|but) you (?:wrote|wired|used|added|made|put|said|changed)|what you (?:told me|said) (?:it )?(?:would|will))\b",
    ));
    all.push(signal(
        Code,
        2.0,
        r"\b(?:(?:it|this|that) (?:does ?n'?t|does not) (?:even )?(?:compile|solve|fix|match)|it keeps [a-z]+ing|still (?:references|uses|shows|says|returns|gets|has (?:the|a|an|no|that))|never (?:exits|renders|loads|stops|returns|finishes)|didn't (?:move|change|update) at all|spins forever)\b",
    ));
    all.push(signal(
        Code,
        2.0,
        r"(?:^|[.!?;:\n]\s*)now (?:nothing\b|[^.?!\n]{1,40}\b(?:won't|doesn't|can't|cannot)\b)|\b(?:opens|fires|sends|shows|renders|submits|appears|runs|loads) twice now\b",
    ));
    // A standing instruction, complaint or not. Feature requests ("never cache this") are left alone.
    all.push(signal(
        Recall,
        2.0,
        r"(?:^|[.!?;:]\s*)from now on\b|^\s*(?:use|run|do|put|write|commit|name|keep)\b.{0,60}\bfrom now on\b|^\s*(?:(?:ok|okay|and|also)[,. ]+)?(?:please (?:always|never) |we (?:always|never) (?:use|run|write|put|commit|push|name|keep) |remember to |(?:you should )?(?:never|always) (?:use|run|commit|push|edit|touch) )",
    ));
    all.push(signal(
        Reasoning,
        2.0,
        r"^\s*(?:please )?(?:do not|don't) use [\w./-]+ here\b",
    ));
    all.push(Signal {
        raw: true,
        ..signal(Code, 2.0, r"(?m)Traceback \(most recent call last\)|^\s*[A-Z](?-u:\w)*(Error|Exception):\s|error TS\d+:|npm ERR!|panicked at|Uncaught (?-u:\w)*Error")
    });
    all
});

/// Words that leave no doubt that something is to be done from now on. The model in `intent` reads
/// every other way of saying it.
static STANDING: LazyLock<Re> = LazyLock::new(|| {
    Re::new(concat!(
        r"(?:^|[.!;]\s+|(?:^|[.!;]\s+)(?:ok|okay|also|and)[, ]+(?:and )?)(?:",
        r"from here on(?-u:\b)|going forward,|make it a rule(?-u:\b)|note for (?:the )?future(?-u:\b)|remember:|keep in mind that(?-u:\b)",
        r"|in (?:the )?future,? (?:please )?(?:don't|do not|always|never|use|run|keep|write|show|ask)(?-u:\b)",
        r"|whenever you (?:add|write|create|change|edit|touch|modify|commit|rename|update)(?-u:\b)[^.?!\n]{0,60}, (?:please |also )?(?:update|add|run|write|regenerate|make sure|keep|use)(?-u:\b)",
        r"|(?:please )?(?:don't|do not) ever(?-u:\b)",
        r"|(?:please )?(?:always|never) (?:format|ask|install|log)(?-u:\b)",
        r"|we (?:always|never) (?:use|run|do|add|edit|change|commit|push|write|put|name|keep|ask|check|read|touch|create|delete|remove|format|start|call|install|modify|deploy|test|log|rebase|squash|merge|pin|prefix|sort|import|export)(?-u:\b)",
        r"|we (?:don't|do not) use [a-z0-9_./-]+ (?:here|in this (?:repo|project|codebase))(?-u:\b)",
        r"|(?:do not|don't) use [a-z0-9_./-]+ in this (?:repo|project|codebase)(?-u:\b)",
        r"|we use [^.?!\n]{1,40}? (?:here|in this (?:repo|project|codebase))(?-u:\b)",
        r"|(?:in|for) this (?:repo|repository|project|codebase),? we (?:use|write|name|keep|put|don't|do not|never|always|prefer)(?-u:\b)",
        r"|our (?:convention|style|standard) is(?-u:\b)",
        r")|^\s*this (?:repo|project|codebase) uses (?:[a-z0-9_./-]+ ?){1,3}[.!]*\s*$",
    ))
});

/// "Always", "never" and "remember to" where they open a sentence or follow "no," or "wrong,".
static ORDERED: LazyLock<Re> = LazyLock::new(|| {
    Re::new(
        r"(?-u:\b)(?:(?:do not|don't) use [a-z0-9_./-]+ here)(?-u:\b)|(?:^|[.;:!?,] ?)(?:(?:ok|okay|and|also|so|no|but)[,. ]+)?(?:please )?(?:remember (?:that|to|this)|(?:(?:we|you should|you must|make sure to|i want you to) )?(?:always|never) (?:use|run|do|add|edit|change|commit|push|write|put|name|keep|ask|check|read|touch|create|delete|remove|format|start|call|install|modify))(?-u:\b)|^(?:please )?(?:do not|don't) use [a-z0-9_./-]+[.!]*$|^(?:please )?prefer |(?-u:\b)(?:after|before) (?:every|each) [a-z]+,? (?:you )?(?:run|check|update|format|lint|test|commit|add|write|ask)(?-u:\b)",
    )
});

/// "In this project", in the languages it is most often typed in.
static HERE: LazyLock<Re> = LazyLock::new(|| {
    Re::new(concat!(
        r"(?:in|for) (?:this|our) (?:project|repo|repository|codebase|code base|app|crate|package|monorepo|service)(?-u:\b)",
        r"|(?:i|we) always (?:have|keep|run|do) (?:it|that|them|this)(?-u:\b)",
        r"|(?:en|para) (?:este|esta|nuestro) (?:proyecto|repo|repositorio)|(?:neste|nesse|nosso) (?:projeto|repo|repositório)",
        r"|(?:dans|pour) (?:ce|notre) (?:projet|repo|dépôt)|(?:in|für) (?:diesem|dieses|unserem) (?:projekt|repo|repository|codebase)",
        r"|(?:in|per) (?:questo|questa) (?:progetto|repo|repository)|(?:in|voor) (?:dit|deze|ons) (?:project|repo|codebase)",
        r"|w (?:tym|naszym) (?:projekcie|repo|repozytorium)|в (?:этом|нашем) (?:проекте|репозитории|репо)",
        r"|[ув] (?:цьому|нашому) (?:проєкті|проекті|репозиторії|репо)|bu (?:projede|repoda|depoda)",
        r"|(?:في|بهذا) (?:هذا )?(?:المشروع|المستودع|الريبو)|इस (?:प्रोजेक्ट|रिपो|कोडबेस) में|is (?:project|repo) (?:mein|me)(?-u:\b)",
        r"|di (?:proyek|repo|project) ini|(?:trong|ở) (?:dự án|repo) này|trong repo|dự án này|ใน(?:โปรเจกต์|โปรเจค|รีโป)นี้",
        r"|(?:这个|本)(?:项目|仓库|代码库)|このプロジェクト|このリポジトリ|이 (?:프로젝트|저장소|리포)",
    ))
});

/// Words that tie a request to the task in hand: it says nothing about later ones.
static FOR_NOW: LazyLock<Re> = LazyLock::new(|| {
    Re::new(concat!(
        r"(?-u:\b)(?:for now|for the moment|for the time being|right now|this time|today|tonight|temporarily|yet|never ?mind",
        r"|(?:this|that) (?:pr|task|change|commit|ticket|one|session|step|run)|as it is|as is",
        r"|for now|por ahora|de momento|por el momento|esta vez|por enquanto|por agora|desta vez|dessa vez|pour l'instant|pour le moment",
        r"|cette fois|pas encore|per ora|per adesso|stavolta|questa volta|voorlopig|deze keer|nog niet|na razie|tym razem",
        r"|erstmal|erst einmal|vorerst|diesmal|noch nicht|ainda|todav|sekarang|kali ini|dulu|abhi|filhal|is baar",
        r"|bu sefer|henüz)(?-u:\b)",
        r"|şimdi|пока (?:что|не)|на этот раз|в этот раз|сейчас|поки що|цього разу|зараз|هذه المرة|حاليا|حالياً|الآن فقط|مؤقت",
        r"|अभी|फिलहाल|इस बार|bây giờ|lúc này|lần này|tạm thời|ตอนนี้|ครั้งนี้|ก่อนนะ|现在|現在|暂时|暫時|这次|這次|本次|目前|先别|先不|先別",
        r"|今回|今は|いまは|とりあえず|一旦|まだ|이번|지금|일단|아직",
    ))
});

/// "Always" and "never", and the ways of saying that this is how things are done here.
static LASTING: LazyLock<Re> = LazyLock::new(|| {
    Re::new(concat!(
        r"(?-u:\b)(?:always|never|we (?:use|don't use|do not use|write|keep|name|prefer|deploy|ship|commit|merge|squash|rebase|test|store|log)",
        r"|convention|as a rule|house rule|our (?:rule|standard|style|policy)|our [a-z]+ (?:follow|use)s?",
        r"|(?:every time|whenever) (?:you|we)",
        r"|(?:we|you) no longer|(?:we|you) (?:don't|do not) [^.?!]{0,60}(?:anymore|any more)",
        r"|we follow|prefer [a-z0-9_-]+(?: [a-z0-9_-]+)? over |for all (?:tests|files|code|commits|components)",
        r"|keep (?:[a-z]+ )?(?:functions|files|methods|classes|lines) (?:under|below|shorter than)",
        r"|(?:use|name) (?:snake_case|camelcase|pascalcase|kebab-case) for|our [a-z]+ (?:names|messages) ",
        r"|when you (?:create|add|write) (?:a|an)|(?:after|before) (?:every|each) (?:change|edit|commit|push|merge)",
        r"|before (?:committing|pushing|merging)(?: anything)?,? (?:always|run|check|make|format|lint|ask|show|update|test)",
        r"|siempre|nunca|jamás|usamos|sempre|nunca|toujours|jamais|nous (?:n')?utilis\w+|on (?:n')?utilise",
        r"|immer|niemals|wir (?:verwenden|nutzen|benutzen)|mai|usiamo|altijd|nooit|we gebruiken|zawsze|nigdy|używamy",
        r"|selalu|jangan pernah|kita pakai|hamesha|kabhi|her zaman|asla|hiçbir zaman)(?-u:\b)",
        r"|всегда|никогда|используем|завжди|ніколи|використовуємо|دائما|دائماً|أبدا|أبداً|نستخدم|हमेशा|कभी|luôn|đừng bao giờ",
        r"|เสมอ|ทุกครั้ง|总是|總是|一律|永远|永遠|从不|從不|都要|都用|必ず|常に|いつも|絶対|항상|절대|무조건",
        r"|alltid|aldrig|altid|aldri|aina|koskaan|vždy|nikdy|întotdeauna|niciodată|mindig|soha|πάντα|ποτέ|תמיד|לעולם",
        r"|همیشه|هرگز|ہمیشہ|সবসময়|কখনো|எப்போதும்|ஒருபோதும்|ఎల్లప్పుడూ|ఎప్పుడూ|नेहमी|kila wakati|daima|sentiasa|palagi|lagi",
        r"|винаги|никога|увек|никад|uvijek|nikad|sempre",
    ))
});

/// Standing instructions whatever the detector makes of them: a message that only picks a code style
/// or what the project uses, one that says the project has moved to something else, one that says
/// never to let secrets or personal data out, and a few short forms the detector is unsure of.
static PLAINLY: LazyLock<Re> = LazyLock::new(|| {
    Re::new(concat!(
        r"^(?:please )?(?:(?:(?:use|indent with) (?:tabs|spaces|(?:2|4|two|four) spaces|single quotes|double quotes)(?: for indent(?:ation|ing))?",
        r"|use [a-z0-9_:.-]+ for (?:[a-z0-9_-]+ ){1,3}(?:in|across) (?:this|our) (?:crate|repo|repository|project|codebase|package|monorepo|service))(?: please)?[.!]*$",
        r"|never (?:log|print|commit|hardcode|hard-code|expose|store|leak) (?:[a-z0-9_'-]+ ){0,4}(?:password|token|secret|credential|api key|private key|email address|card number|personal data|pii)s?(?-u:\b)",
        r"|(?:do not|don't) (?:add (?:any )?(?:code )?comments(?: to (?:the |my )?code)?|skip (?:the |any )?tests?)[.!]*$",
        r"|(?:do not|don't) (?:commit|push|merge|deploy|install|delete)(?: [a-z0-9_]+)? without asking(?: me)?(?: first)?[.!]*$",
        r"|(?:do not|don't) use [a-z0-9_.()-]+,? use (?:the |a )?[a-z0-9_.()-]+(?: instead)?[.!]*$",
        r"|(?:set|make|keep) (?:the )?(?:max(?:imum)? )?line length (?:to |at )?[0-9]+(?: characters| chars)? in (?:this|our) (?:project|repo|codebase)[.!]*$",
        r"|we(?:'ve| have)? (?:now )?(?:moved|switched|migrated) (?:from [a-z0-9_-]+(?:\.[a-z0-9_-]+)* )?(?:over )?to [a-z0-9_-]+(?:\.[a-z0-9_-]+)*[.!]*$",
        r"|(?:let's|forget what i said about [a-z0-9_ ]{1,30},?) (?:use |we use )?(?:tabs|spaces|pnpm|npm|yarn|bun|pip|uv|poetry|jest|vitest|single quotes|double quotes)(?: instead)?[.!]*$)",
        r"|^(?:can|could|would|will) you (?:please )?(?:make sure (?:that )?(?:you )?(?:to )?)?(?:always|never) ",
        r"|^bitte (?:immer|nie|niemals) |^(?:请)?(?:永远)?(?:不要|别|禁止)提交|^(?:这个项目|本项目|这个仓库|本仓库)(?:用|使用)",
        r"|^(?:não use|não usar|no uses|no usar) [a-z0-9_.-]+ (?:neste|nesse|en este) (?:projeto|proyecto)|^(?:ahora|agora) usamos [a-z0-9_.-]+",
    ))
});

/// Whether a message is plainly about every later time too, not only the task in hand.
pub fn lasting(prompt: &str) -> bool {
    let lower = take_chars(&prompt.to_lowercase(), 700).replace(['’', '‘'], "'");
    let spelled = spelled_out(&lower);
    FROM_NOW_ON.is_match(&spelled)
        || !FOR_NOW.is_match(&spelled)
            && [&*LASTING, &*HERE, &*STANDING, &*PLAINLY]
                .iter()
                .any(|phrase| phrase.is_match(&spelled))
}

/// Whether a standing instruction is sure enough to outlive the session: it asks for nothing now,
/// and it says it is for every time or there is next to no doubt about it. A remark about something
/// in particular ("use a constant here", "page size 20") is not taken on the detector's word alone.
pub fn for_good(prompt: &str) -> bool {
    if is_report(prompt) {
        return false;
    }
    let particular = || {
        prompt.chars().any(|c| c.is_ascii_digit())
            || re!(r"(?i)(?-u:\b)(?:here|this|that|these|those)(?-u:\b)").is_match(prompt)
    };
    // "That file" means nothing in a later session.
    let points = re!(
        r"(?i)(?-u:\b)(?:that|this) (?:file|command|function|folder|directory|script|method|class|line|test|module|table|branch|flag|thing)(?-u:\b)"
    );
    !asks_now(prompt)
        && !points.is_match(prompt)
        && (lasting(prompt) || crate::intent::score(prompt) > crate::intent::KEEP && !particular())
}

/// Whether a message also asks for something to be done now: "we don't use redux anymore, remove the
/// leftover files". Read in English.
pub fn asks_now(prompt: &str) -> bool {
    let lower = take_chars(&prompt.to_lowercase(), 700).replace(['’', '‘'], "'");
    if PLAINLY.is_match(&lower) {
        return false;
    }
    let task = re!(
        r"^(?:(?:please|now|also|then|can you|could you|go ahead and)\s+)*(?:remove|delete|rename|add|fix|create|implement|update|change|move|refactor|write|make|run|build|install|switch|replace|convert|check|show|generate|clean|use)\s+(?:(?:the|this|that|these|those|it|them|a|an|my)(?-u:\b)|[a-z0-9_./-]+\s+(?:in|to|from) (?:this|the)(?-u:\b))"
    );
    // "Whenever you add a feature, add a test for it" is one instruction, not a task with a remark.
    let terms = re!(
        r"^\s*(?:(?:please|also|and|so|ok|okay|no)[, ]+)*(?:always|never|from now on|going forward|(?:whenever|when|every time|each time) (?:you|we|a|an)|(?:before|after) (?:every|each|[a-z]+ing)|if (?:you|a|an))(?-u:\b)"
    );
    // "When you're done" and "if you have time" speak of the task in hand.
    let once = re!(
        r"^\s*(?:(?:please|also|and|so|ok|okay)[, ]+)*(?:(?:when|once|after|before) (?:you|we)(?:'re| are| finish| have)|if you (?:can|could|have|get|want|like|don't mind)|never ?mind)(?-u:\b)"
    );
    re!(r"[.!?;]+(?:\s+|$)|\n")
        .split(&lower)
        .into_iter()
        .filter(|sentence| !terms.is_match(sentence) || once.is_match(sentence))
        .flat_map(|sentence| re!(r"[,:]\s+|\s(?:so|and|then)\s+").split(sentence))
        .any(|clause| {
            task.is_match(clause)
                && ![&*LASTING, &*HERE, &*STANDING]
                    .iter()
                    .any(|phrase| phrase.is_match(clause))
        })
}

/// "I need a script that …", "add a retry to the client" and "run `npm test` until it passes" ask
/// for something now; "I want a summary with every change" and "run the linter before committing" set
/// terms.
fn asks_for_a_thing(head: &str) -> bool {
    (re!(r"^(?:(?:hey|hi|hello|ok|okay|so|now|please)[!,. ]+)*(?:(?:i (?:need|want|would like)|i'd like|(?:(?:can|could) you )?(?:make|write|build|create)) (?:a|an)|(?:(?:can|could) you )?(?:add|implement) (?:a|an|another)|(?:(?:can|could) you )?(?:run|execute|rerun|re-run|retry)) ")
        .is_match(head)
        || re!(r"(?-u:\b)until (?:it|they|that|the [a-z]+) (?:works?|pass(?:es)?|succeeds?|is green|are green)(?-u:\b)")
            .is_match(head))
        && !re!(r"(?-u:\b)(?:every|each|always|never|from now on|whenever|when|before|after)(?-u:\b)").is_match(head)
}

/// A message without the words it opens with in answer to what came before: "no, wait, …".
pub(crate) fn without_opener(text: &str) -> &str {
    // "no" and "wait" open a sentence of their own only with a mark after them: "no magic numbers".
    let opener = re!(
        r"(?i)^\s*(?:(?:(?:no wait|actually|btw|hey|so)(?:\s*[,.!:;—-]+\s*|\s+)|(?:no|nope|nah|wrong|sorry|my bad|my mistake|i was wrong|correction|wait|hmm|ok|okay|oh|nein|non|não|нет|いや|아니)\s*[,.!:;—-]+\s*))+"
    );
    opener.find(text).map_or(text, |found| &text[found.len()..])
}

/// Whether a message tells of something going wrong: "whenever you resize the window the chart
/// disappears". That it says "always" or "we use" does not make it an instruction.
pub fn is_report(prompt: &str) -> bool {
    let lower = take_chars(&prompt.to_lowercase(), 700).replace(['’', '‘'], "'");
    let spelled = spelled_out(&lower);
    if [&*FROM_NOW_ON, &*ORDERED, &*PLAINLY]
        .iter()
        .any(|phrase| phrase.is_match(&spelled))
    {
        return false;
    }
    // "We retry a job when it fails" and "if a test is flaky, quarantine it" say what is done about
    // trouble: only what the sentence states counts, not the case it speaks of.
    let stated = re!(r"^(we [a-z]+ [^.!?;,]*?) (?:when|if|in case|unless) [^.!?;]*").replace_all(&spelled, "${1}");
    let stated = re!(r"(^|[.!?;] )(?:if|when|whenever|in case|once|unless) [^,.!?;]*,").replace_all(&stated, "${1}");
    // "Every bug that breaks production gets a test" names which bugs.
    let stated =
        re!(r"(?-u:\b)(?:that|which) (?:fails|breaks|crashes|throws|failed|broke)(?-u:\b)").replace_all(&stated, "");
    let trouble = re!(concat!(
        r"(?-u:\b)(?:fails|(?:is|are|keeps?|still) failing|(?:it|build|test|tests|job|ci|deploy) failed|throws|threw",
        r"|crash(?:es|ed|ing)?|disappears?|breaks|broke|broken|flaky|segfaults?|stuck|times? out|timed out|errors? out",
        r"|(?:doesn't|does not|isn't|is not|aren't|are not|won't|will not) (?:being )?(?:work(?:ing)?|applied|load(?:ing)?|saved|called|render(?:ed|ing)?|shown|updat(?:ed|ing))",
        r"|not working|(?:never|not) [a-z0-9_ ]{0,40}(?:properly|correctly)|(?:re)?formats the whole",
        r"|never (?:updates|loads|works|renders|fires|returns|finishes|completes|resolves|refreshes|shows|appears|runs|arrives|resets|closes|triggers|saves|gets|stops|starts|connects|responds|matches|changes|clears))(?-u:\b)",
        r"|ビルドが失敗|エラーになる|エラーが出|失敗します|失敗する|报错|出错了|失败了|не работает|падает|no funciona|ne marche pas",
        r"|funktioniert nicht|não funciona|não está funcionando",
    ));
    if !trouble.is_match(&stated) {
        return false;
    }
    // An instruction about trouble says what to do about it: "when the build fails, don't retry".
    let directs = re!(
        r"(?:^|[.;:,!?] *)(?:(?:please|then|also|just|and) )?(?:always|never|don't|do not|use|stop|run|add|write|update|check|ask|show|tell|explain|log|keep|make|fix|retry|open|create|skip|report)(?-u:\b)|(?-u:\b)(?:must|should|shouldn't|have to|need to|needs to|make sure|going forward|please)(?-u:\b)"
    );
    !directs.is_match(&stated)
}

/// Whether a message opens by taking back what was said: "actually no, …", "sorry, …". "No, use
/// spaces here" corrects the place in hand, not the project.
pub fn corrects(prompt: &str) -> bool {
    let takes_back = re!(
        r"(?i)^\s*(?:(?:ok|okay|oh|hmm|so|hey|btw)\s*[,.!:;—-]*\s*)?(?:no|nope|nah|wrong|actually|wait|sorry|my bad|my mistake|i was wrong|correction|nein|non|não|нет|いや|아니)(?:\s*[,.!:;—-]+|\s+(?:wait|no)(?-u:\b))"
    );
    let lower = prompt.to_lowercase();
    let here = lower.trim_end_matches(['.', '!']).ends_with(" here");
    takes_back.is_match(prompt) && (!here || lower.contains("we "))
}

/// Whether a message is worded as an order for every time: "from now on", "we never", "don't use X".
pub fn ordered(prompt: &str) -> bool {
    let spelled = spelled_out(&take_chars(&prompt.to_lowercase(), 700).replace(['’', '‘'], "'"));
    [&*STANDING, &*FROM_NOW_ON, &*ORDERED, &*PLAINLY]
        .iter()
        .any(|phrase| phrase.is_match(&spelled))
}

/// Sentences of a message. A full stop after a number opens an item of a list, and ends nothing.
fn sentences(text: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let end = at + c.len_utf8();
        let abbreviated = || {
            let before = &text[..at];
            ["e.g", "i.e", "etc", "vs"].iter().any(|w| before.ends_with(w))
                || c == '.'
                    && before
                        .rsplit('\n')
                        .next()
                        .is_some_and(|l| l.trim().parse::<u32>().is_ok())
        };
        let ends = matches!(c, '。' | '！' | '？' | '\n')
            || matches!(c, '.' | '!' | '?' | ';')
                && chars.peek().is_none_or(|&(_, next)| next.is_whitespace())
                && !abbreviated();
        if ends {
            sentences.push(text[start..end].trim());
            start = end;
        }
    }
    sentences.push(text[start..].trim());
    sentences.retain(|s| !s.is_empty());
    sentences
}

/// The sentences of a message that say how work is to be done, if the message holds others too: a
/// task, a question or a complaint in the same breath is no part of the rule. What follows an
/// instruction to limit or finish it, as "Except for the generated clients.", stays with it.
pub fn instruction_part(prompt: &str) -> Option<String> {
    if is_list(prompt) {
        return None;
    }
    let (kept, all) = instructions(prompt);
    let whole = kept == all;
    (!kept.is_empty() && !whole).then(|| kept.join(" "))
}

/// The sentences of a message that say how work is to be done, and how many sentences it has.
fn instructions(prompt: &str) -> (Vec<&str>, Vec<&str>) {
    let sentences = sentences(prompt);
    let other = |s: &str| {
        let lower = s.to_lowercase();
        s.ends_with(['?', '？', '؟']) || asks_now(s) || asks_for_a_thing(&lower) || is_report(s)
    };
    let instructs = |s: &str| lasting(s) || ordered(s) || crate::intent::score(without_opener(s)) > crate::intent::SAVE;
    let adds = |s: &str| {
        let lower = s.to_lowercase();
        re!(r"^(?:except|unless|but|only|instead|use|open|and|or|not|no|that (?:means|applies|includes)|this (?:applies|includes)|also (?:for|in)|for|in|otherwise|including|even)(?-u:\b)")
            .is_match(&lower)
            || re!(r"(?-u:\b)instead(?-u:\b)").is_match(&lower)
    };
    let mut kept = Vec::new();
    let mut following = false;
    for &sentence in &sentences {
        following = !other(sentence) && (instructs(sentence) || following && adds(sentence));
        if following {
            kept.push(sentence);
        } else if let Some(at) = re!(r"(?i),\s*(?:please|so|can you|could you)(?-u:\b)")
            .find_iter(sentence)
            .next()
        {
            // "We use vitest, please fix them" says what is used before it asks.
            let stated = &sentence[..at.as_ptr() as usize - sentence.as_ptr() as usize];
            if !other(stated) && instructs(stated) {
                kept.push(stated);
            }
        }
    }
    (kept, sentences)
}

/// "From now on", in the languages it is most often typed in.
static FROM_NOW_ON: LazyLock<Re> = LazyLock::new(|| {
    Re::new(concat!(
        r"(?-u:\b)(?:from now on|a partir de ahora|de ahora en adelante|a partir de agora|de agora em diante|daqui pra frente",
        r"|ab jetzt|ab sofort|von nun an|d'ora in poi|da ora in avanti|vanaf nu|od teraz|mulai sekarang|ke depannya|bundan sonra|aage se|ab se)(?-u:\b)",
        r"|à partir de maintenant|désormais|dorénavant|с этого момента|впредь|отныне|відтепер|надалі|من الآن|अब से|आगे से",
        r"|từ giờ|từ nay|ต่อไปนี้|จากนี้ไป|以后|以後|从现在起|今后|今後は|これからは|앞으로는|이제부터",
    ))
});

/// Chat shorthand in the form the patterns are written for.
fn spelled_out(text: &str) -> String {
    let text = re!(r"(?-u:\b)(don|doesn|didn|isn|wasn|aren)t(?-u:\b)").replace_all(text, "${1}'t");
    let text = re!(r"(?-u:\b)thats(?-u:\b)").replace_all(&text, "that's");
    let text = re!(r"(?-u:\b)(you)(re|ve)(?-u:\b)").replace_all(&text, "${1}'${2}");
    let text = re!(r"(?-u:\b)(pls|plz)(?-u:\b)").replace_all(&text, "please");
    re!(r"(^|\s)u(\s)").replace_all(&text, "${1}you${2}")
}

/// "Explain why this is wrong" asks a question; it does not say the agent did something wrong.
/// A request that blames the agent or mentions a repeat is still a correction.
fn is_explanation_request(head: &str) -> bool {
    let asks = re!(
        r"^\s*(?:(?:hey|so|and|also|ok|okay)[,\s]+)?(?:(?:can|could|would|will) you (?:please )?|please )?(?:explain|tell me (?:why|how|what|whether|if|when)|describe|help me understand|walk me through|clarify|teach me|what happens (?:if|when)|how (?:do|would|can) (?:i|we) (?:know|tell|check) (?:if|whether))(?-u:\b)"
    );
    let blames = re!(
        r"(?-u:\b)(again|still|your|you(?:'ve| have)? (?:did|didn't|added|removed|changed|broke|used|wrote|made|deleted|ran|skipped|missed|overwrote|assumed|renamed|replaced|rewrote|chose|picked|put|forgot|ignored|keep|said)|i (?:said|told|asked|already))(?-u:\b)"
    );
    asks.is_match(head) && !blames.is_match(head)
}

fn is_command(prompt: &str) -> bool {
    prompt.trim_start().starts_with(['/', '$'])
}

/// A short list of rules someone typed out: a first line that says it is one, then a rule a line.
fn is_list(prompt: &str) -> bool {
    let mut lines = prompt.lines().map(str::trim).filter(|line| !line.is_empty());
    let headed = lines.next().is_some_and(|first| {
        first.ends_with(':')
            && re!(r"(?i)(?-u:\b)(?:rules?|conventions?|guidelines?|preferences|remember)(?-u:\b)").is_match(first)
    });
    headed && lines.all(|line| re!(r"^(?:[-*•]|[0-9]{1,2}[.)])\s").is_match(line))
}

/// Short enough, and not wrapped by the harness, to be the user's own words.
pub fn is_typed(prompt: &str) -> bool {
    let p = prompt.trim();
    !p.is_empty()
        && !is_command(p)
        && p.chars().count() <= 300
        && (p.lines().count() <= 3 || p.lines().count() <= 10 && is_list(p))
        // Harnesses wrap what they send themselves; pasted material is long or fenced.
        && !p.starts_with(['<', '['])
        && !p.contains("```")
        && !re!(r"(?m)Traceback \(most recent call last\)|^\s*[A-Z][A-Za-z0-9_]*(Error|Exception):\s|error TS\d+:|npm ERR!|panicked at")
            .is_match(p)
        && !["Another Claude session", "This session is being continued", "Stop hook feedback"]
            .iter()
            .any(|w| p.starts_with(w))
}

fn correction(prompt: &str) -> Detection {
    let shown = one_line(&redact_start(prompt, 300));
    Detection {
        source: Source::Prompt,
        description: truncate(&shown, 200),
        evidence: truncate(&shown, 300),
        ..Detection::default()
    }
}

/// Whether the words as they stand say how work is to be done.
fn says_how(text: &str) -> bool {
    let lower = take_chars(&text.to_lowercase(), 700).replace(['’', '‘'], "'");
    let spelled = spelled_out(&lower);
    let has = |phrase: &Re| phrase.is_match(&spelled);
    // "Don't commit yet" is for the task in hand.
    if has(&FOR_NOW) && !has(&FROM_NOW_ON) || is_report(text) {
        return false;
    }
    if has(&PLAINLY) {
        return true;
    }
    let marker = if [&*STANDING, &*FROM_NOW_ON, &*ORDERED].into_iter().any(has) {
        Marker::Order
    } else if has(&HERE) {
        Marker::Here
    } else {
        Marker::None
    };
    crate::intent::standing(text, marker)
}

/// Scores a prompt for explicit correction language.
pub fn detect_correction(prompt: &str) -> Option<Detection> {
    if prompt.trim().is_empty() || is_command(prompt) {
        return None; // slash or skill commands are instructions, not feedback
    }
    // Redacted before lowercasing and tokenising, which would disguise a credential. Only the start
    // of a long prompt is read.
    let clean = redact_start(prompt, 20_000);
    let lower = clean.to_lowercase().replace(['’', '‘'], "'");
    let head = take_chars(&lower, 700);
    let neutral = re!(
        r"^\s*(no (worries|problem|prob|rush|pressure|deadline|preference|complaints|need to (apologi[sz]e|worry))|no,? (thanks|thank you|that's (fine|great|good|perfect|ok|okay|all)|not yet|nothing|we (don't|do not) have)|not bad|(nope|nah),? (no |nothing|not yet|(that's|looks) (fine|good|great)))"
    );
    // "Great, you added the tests" reports what was done without faulting it.
    let praise = re!(
        r"^\s*(?:(?:oh|ok|okay|yes|yep)[,! ]+)?(?:great|thanks|thank you|nice|perfect|awesome|excellent|amazing|brilliant|love (?:it|this)|good (?:job|work)|great (?:job|work)|lgtm|looks (?:good|great))(?-u:\b)"
    );
    let complaint = re!(r"(?-u:\b)(but|however|wrong|again|still|not|broke|broken|except)(?-u:\b)");
    // Whether this says how work is to be done from now on, in any language: as a whole, without the
    // words it opens with, or in a sentence of its own.
    let standing = is_typed(prompt) && !asks_for_a_thing(head) && {
        let core = without_opener(&clean);
        says_how(&clean) || core.len() < clean.len() && says_how(core) || {
            let (kept, all) = instructions(&clean);
            all.len() > 1 && kept.iter().any(|sentence| says_how(sentence))
        }
    };
    if !standing {
        if (neutral.is_match(head) || praise.is_match(head)) && !complaint.is_match(head) {
            return None;
        }
        if is_explanation_request(head) {
            return None;
        }
    }

    // Order: recall, reasoning, code.
    let mut scores = [0.0_f64; 3];
    let slot = |kind| match kind {
        MistakeType::Recall => 0,
        MistakeType::Reasoning => 1,
        _ => 2,
    };
    let raw = take_chars(&clean, 20_000);
    // Phrases that contain a correction's words without being one.
    let harmless = re!(
        r"(?-u:\b)(?:i (?:just )?wanted to (?:ask|say|know|check|thank|see|let)|the one i (?:meant|mentioned|asked for|wanted)|(?:yes|yep|yeah)[,! ]+(?:that|this)(?: [a-z]+){0,4} i (?:meant|mentioned|asked for|wanted)|(?:from now on|from here on|going forward),? the (?:app|site|page|ui|api|server|service|system|product) (?:should|must|shall|will|needs to)|still not sure|that's not (?:a )?(?:problem|bad|urgent|necessary|needed|an issue))(?-u:\b)"
    );
    let head = &*harmless.replace_all(head, " ");
    let head = &*spelled_out(head);
    let mut matched: Vec<String> = Vec::new();
    let mut stripped = head.to_owned();
    for s in SIGNALS.iter() {
        if let Some(found) = s.pattern.find(if s.raw { raw } else { head }) {
            scores[slot(s.kind)] += s.weight;
            matched.push(take_chars(found.trim(), 60).to_owned());
            stripped = stripped.replacen(&found.to_lowercase(), " ", 1);
        }
    }

    if standing {
        scores[0] += 2.0;
        matched.push("standing instruction".to_owned());
    }

    let mut ordinal = 0;
    let ordinal_re = re!(
        r"(?-u:\b)for the (second|2nd|third|3rd|fourth|4th|fifth|5th|sixth|6th|nth|umpteenth|hundredth|millionth|last|\d+(st|nd|rd|th)) time(?-u:\b)"
    );
    if let Some(g) = ordinal_re.captures(head) {
        ordinal = match g[1] {
            "second" | "2nd" => 2,
            "third" | "3rd" => 3,
            "fourth" | "4th" => 4,
            "fifth" | "5th" => 5,
            "sixth" | "6th" => 6,
            word => {
                let digits: String = word.chars().take_while(char::is_ascii_digit).collect();
                digits.parse().unwrap_or(3)
            }
        };
        scores[0] += 2.0;
        matched.push(g[0].to_owned());
        stripped = stripped.replacen(g[0], " ", 1);
    }
    let total: f64 = scores.iter().sum();
    let repeat = ordinal > 0
        || re!(r"(?-u:\b)(again|why are you still|you(?:'re| are) still|still (?:doing|using|adding|putting|ignoring|forgetting|making|broken|failing|fails?|crashing|breaks|wrong|not working|doesn't work|does not work|the same|getting (?:an |the )?(?:same )?error)|once more|another time|keep (doing|making|getting|using|adding|ignoring|forgetting)|every (single )?time|how many times|repeatedly|(?:i|we)(?:'ve| have)? (?:already|just) (?:told|said|asked|mentioned|explained)|(?:already|just) told you)(?-u:\b)")
            .is_match(head);
    let score = total + if repeat && total > 0.0 { 1.0 } else { 0.0 };
    if score < 2.0 {
        return None;
    }

    // Highest score wins; code outranks recall, which outranks reasoning.
    let kind = [
        (MistakeType::Code, scores[2]),
        (MistakeType::Recall, scores[0]),
        (MistakeType::Reasoning, scores[1]),
    ]
    .into_iter()
    .reduce(|best, next| if next.1 > best.1 { next } else { best })
    .map_or(MistakeType::Reasoning, |(kind, _)| kind);
    let has = |re: &Re| re.is_match(head);
    let subtype = match kind {
        MistakeType::Recall if has(re!(r"prefer|style|always use|convention")) => "forgot_preference",
        MistakeType::Recall if has(re!(r"said|told|mentioned|asked")) => "forgot_context",
        MistakeType::Recall => "contradicted",
        MistakeType::Code if has(re!(r"test")) => "test_failure",
        MistakeType::Code if has(re!(r"syntax|compile")) => "syntax",
        MistakeType::Code => "logic_bug",
        _ if has(re!(r"assum|guess")) => "wrong_assumption",
        _ if has(re!(r"missed|overlooked|edge|case|didn't (consider|handle)")) => "missed_edge",
        _ => "flawed_logic",
    };
    let mut signals = unique(matched);
    signals.truncate(4);
    Some(Detection {
        kind,
        subtype: subtype.to_owned(),
        score,
        signals,
        repeat,
        instruction: standing,
        typed: is_typed(prompt),
        ordinal,
        keywords: tokenize(&stripped, 12),
        ..correction(prompt)
    })
}

// ---------------------------------------------------------------- the agent admitting a mistake

/// Returns a correction for the user's previous prompt when the agent's reply opens by
/// acknowledging a mistake, so corrections without trigger words ("use tabs") are still caught.
/// Only the start of the reply counts, so "you're right that X is faster" deep in an answer does not.
pub fn detect_acknowledgement(reply: &str, prompt: &str) -> Option<Detection> {
    if prompt.trim().is_empty() || is_command(prompt) {
        return None;
    }
    let normalized = take_chars(reply.trim_start(), 240).replace(['’', '‘'], "'");
    // Agents also say "good catch" and "you're right" to a bug report or a question. There the words
    // count only for a short remark, which is what a correction without trigger words looks like.
    let agrees = re!(r"(?i)^[\s*_>-]*(?:(?:yes|ah|oh|okay|ok)[,!. ]+)?(?:good catch|you(?:'re| are) (?:\w+ )?right)");
    let long = prompt.trim_end().ends_with('?') || prompt.split_whitespace().count() > 10;
    if agrees.is_match(&normalized) && long {
        return None;
    }
    let opener = re!(
        r"(?i)^(?:[\s*_>-]*)(?:(?:yes|ah|oh|okay|ok)[,!. ]+)?(?:you(?:'re| are) (?:absolutely |completely |totally |quite )?right|my (?:mistake|bad|apologies)|i apologi[sz]e|apologies|sorry(?: about that| for (?:the|that))?[,!. ]|good catch|oops|i (?:misread|misunderstood|overlooked|missed|forgot|ignored)|that was (?:my|a) mistake)"
    );
    let found = opener.find(&normalized)?;
    let recall = re!(
        r"(?i)(?-u:\b)(you (?:said|mentioned|told me|asked|specified)|as you (?:said|mentioned)|i forgot|i ignored|earlier (?:message|instruction))(?-u:\b)"
    );
    let (kind, subtype) = if recall.is_match(&normalized) {
        (MistakeType::Recall, "forgot_context")
    } else {
        (MistakeType::Reasoning, "acknowledged")
    };
    Some(Detection {
        kind,
        subtype: subtype.to_owned(),
        score: 2.0,
        signals: vec![format!("agent: {}", take_chars(found.trim(), 40))],
        keywords: tokenize(prompt, 12),
        ..correction(prompt)
    })
}

#[cfg(test)]
mod tests {
    use regex_automata::meta::Regex;

    use super::*;
    use crate::prefilter::{may_match, required};

    /// A phrase pattern is compiled only for a message that holds one of its literal strings. That
    /// must never change an answer, in any language.
    #[test]
    fn no_phrase_is_missed_in_any_language() {
        let messages: Vec<String> = ["train", "dev", "test", "test-more"]
            .iter()
            .flat_map(|name| {
                let file = format!("{}/data/intent/{name}.tsv", env!("CARGO_MANIFEST_DIR"));
                let data = std::fs::read_to_string(file).unwrap();
                let messages = data.lines().filter_map(|line| line.split('\t').nth(1));
                messages.map(str::to_lowercase).collect::<Vec<_>>()
            })
            .collect();
        for phrase in [&FOR_NOW, &LASTING, &HERE, &ORDERED, &FROM_NOW_ON, &STANDING] {
            let literals = required(phrase.pattern()).expect("every phrase needs a literal");
            let regex = Regex::new(phrase.pattern()).unwrap();
            let mut matched = 0;
            for message in messages.iter().filter(|m| regex.is_match(m.as_str())) {
                assert!(may_match(&literals, message), "{message}: {literals:?}");
                matched += 1;
            }
            assert!(matched > 50, "{matched} matches: {}", phrase.pattern());
        }
    }
}
