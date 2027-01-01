//! What a tool call does, as far as rules care, and which of a rule's bans it runs into.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::{bans, Ban, EXCLUSIVE};
use crate::detect::{call_targets, shell_commands};
use crate::text::strip_quotes;

/// More of a command than this says nothing further about what it runs.
const READ: usize = 64 * 1024;

/// One command of a shell line, as run.
struct Command {
    /// Lower case, without its folder or `.exe`.
    program: String,
    /// The program that runs it: `npx` in `npx jest`.
    runner: String,
    args: Vec<String>,
    /// The folder it runs in.
    dir: PathBuf,
    /// The branch checked out there when it runs; empty if that cannot be told.
    branch: String,
}

/// A change to a file.
struct Edit {
    path: String,
    added: String,
    removed: String,
}

/// What a call does.
pub struct Call {
    commands: Vec<Command>,
    /// Files a shell line writes, moves or deletes.
    written: Vec<String>,
    edits: Vec<Edit>,
    cwd: PathBuf,
}

/// The branch checked out in the repository around `dir`. In a worktree `.git` is a file that says
/// where to look.
fn branch_of(dir: &Path) -> String {
    let head = dir.ancestors().find_map(|folder| {
        let git = folder.join(".git");
        if git.is_dir() {
            return Some(std::fs::read_to_string(git.join("HEAD")).unwrap_or_default());
        }
        let pointer = std::fs::read_to_string(&git).ok()?;
        let target = folder.join(pointer.strip_prefix("gitdir:")?.trim());
        Some(std::fs::read_to_string(target.join("HEAD")).unwrap_or_default())
    });
    head.and_then(|h| h.trim().strip_prefix("ref: refs/heads/").map(str::to_owned))
        .unwrap_or_default()
}

/// `dir` moved by `to`, without asking the file system.
fn moved(dir: &Path, to: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for part in dir.join(to).components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

/// A shell line as the parser can follow it, and the text each here-document writes into a file.
fn readable(line: &str) -> (String, Vec<(String, String)>) {
    let line = line.get(..line.floor_char_boundary_at(READ)).unwrap_or(line);
    let mut plain = String::new();
    let mut files: Vec<(String, String)> = Vec::new();
    let mut open: Option<(String, Option<String>, String)> = None;
    for text in line.lines() {
        if let Some((end, target, body)) = &mut open {
            if text.trim() == end {
                if let Some(target) = target.take() {
                    files.push((target, std::mem::take(body)));
                }
                open = None;
            } else {
                body.push_str(text);
                body.push('\n');
            }
            continue;
        }
        if let Some(found) = re!(r#"<<-?\s*["']?([A-Za-z_]+)["']?"#).captures(text) {
            let target = re!(r#">>?\s*["']?([^\s"'<>|;&]+)"#)
                .captures(text)
                .map(|c| c[1].to_owned());
            open = Some((found[1].to_owned(), target, String::new()));
            plain.push_str(&text.replace(found[0], ""));
        } else {
            plain.push_str(text);
        }
        plain.push('\n');
    }
    let plain =
        re!(r"\$\(\s*git (?:rev-parse --abbrev-ref HEAD|branch --show-current)\s*\)").replace_all(&plain, "HEAD");
    (flat(&plain), files)
}

trait Boundary {
    fn floor_char_boundary_at(&self, at: usize) -> usize;
}

impl Boundary for str {
    fn floor_char_boundary_at(&self, at: usize) -> usize {
        let mut at = at.min(self.len());
        while !self.is_char_boundary(at) {
            at -= 1;
        }
        at
    }
}

/// Substitutions replaced by a placeholder and subshell parentheses by `;`, outside quotes.
fn flat(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let (mut quote, mut substituting, mut backticked) = (None::<char>, 0_u32, false);
    while let Some(c) = chars.next() {
        if substituting > 0 {
            match c {
                '(' => substituting += 1,
                ')' => substituting -= 1,
                _ => {}
            }
            continue;
        }
        if backticked {
            backticked = c != '`';
            continue;
        }
        if c == '$' && quote != Some('\'') && chars.peek() == Some(&'(') {
            chars.next();
            substituting = 1;
            out.push('X');
            continue;
        }
        if c == '`' && quote != Some('\'') {
            backticked = true;
            out.push('X');
            continue;
        }
        match quote {
            Some(q) => {
                out.push(c);
                if c == '\\' && q == '"' {
                    out.extend(chars.next());
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    out.push(c);
                }
                '\\' => {
                    out.push(c);
                    out.extend(chars.next());
                }
                '(' | ')' => out.push_str(" ; "),
                c => out.push(c),
            },
        }
    }
    out
}

/// Where a shell line is while it is followed.
struct Shell {
    dir: PathBuf,
    /// Set by a `git checkout` or `git switch` earlier in the line.
    branch: Option<String>,
}

impl Call {
    /// Follows a shell line, looking into `sh -c "…"` and past `sudo`, `env` and the like.
    fn shell(&mut self, line: &str, shell: &mut Shell, depth: u8) {
        let (line, documents) = readable(line);
        for (file, body) in documents {
            let path = self.named(&shell.dir, &file);
            self.edits.push(Edit {
                path,
                added: body,
                removed: String::new(),
            });
        }
        for (_, raw) in shell_commands(line.trim()).unwrap_or_default() {
            let mut words: Vec<String> = Vec::with_capacity(raw.len());
            // Redirections write files. A quoted ">" is only text.
            let mut i = 0;
            while i < raw.len() {
                if let Some(found) = re!(r"^(?:\d|&)?>>?(.*)$").captures(&raw[i]) {
                    let target = if found[1].is_empty() {
                        raw.get(i + 1).map(|t| strip_quotes(t))
                    } else {
                        Some(strip_quotes(found[1]))
                    };
                    if let Some(target) = target.filter(|t| !t.starts_with('&') && t != "/dev/null") {
                        let named = self.named(&shell.dir, &target);
                        self.written.push(named);
                    }
                    i += if found[1].is_empty() { 2 } else { 1 };
                    continue;
                }
                words.push(strip_quotes(&raw[i]));
                i += 1;
            }
            self.command(&words, shell, depth);
        }
    }

    fn command(&mut self, words: &[String], shell: &mut Shell, depth: u8) {
        let unhooked = words
            .iter()
            .any(|w| w == "HUSKY=0" || w.to_ascii_lowercase().contains("core.hookspath=/dev/null"));
        let name = |word: &str| {
            let name = word.rsplit(['/', '\\']).next().unwrap_or(word).to_ascii_lowercase();
            re!(r"\.(?:exe|cmd|bat)$").replace_all(&name, "")
        };
        let mut at = 0;
        let mut sudo = false;
        while let Some(word) = words.get(at) {
            let program = name(word);
            if re!(r"^[A-Za-z_][A-Za-z0-9_]*=").is_match(word) {
                at += 1;
            } else if matches!(
                program.as_str(),
                "sudo"
                    | "env"
                    | "time"
                    | "nohup"
                    | "command"
                    | "exec"
                    | "xargs"
                    | "nice"
                    | "stdbuf"
                    | "timeout"
                    | "then"
                    | "do"
                    | "!"
            ) {
                sudo |= program == "sudo";
                at += 1;
                while words
                    .get(at)
                    .is_some_and(|w| w.starts_with('-') || re!(r"^\d+(?:\.\d+)?[smhd]?$").is_match(w))
                {
                    at += 1;
                }
            } else {
                break;
            }
        }
        let branch_in = |dir: &Path, shell: &Shell| shell.branch.clone().unwrap_or_else(|| branch_of(dir));
        if sudo {
            let (dir, branch) = (shell.dir.clone(), String::new());
            self.commands.push(Command {
                program: "sudo".to_owned(),
                runner: String::new(),
                args: Vec::new(),
                dir,
                branch,
            });
        }
        let Some(first) = words.get(at) else { return };
        let mut program = name(first);
        let mut args: Vec<String> = words[at + 1..].to_vec();
        if program == "cd" || program == "pushd" {
            if let Some(to) = args.iter().find(|a| !a.starts_with('-')) {
                shell.dir = moved(&shell.dir, to);
                shell.branch = None;
            }
            return;
        }
        if depth < 3 && matches!(program.as_str(), "sh" | "bash" | "zsh") {
            if let Some(script) = args
                .iter()
                .position(|a| a == "-c" || a == "-lc")
                .and_then(|i| args.get(i + 1))
            {
                let script = script.clone();
                self.shell(&script, shell, depth + 1);
                return;
            }
        }
        // `npx jest`, `pnpm exec jest`, `uv run pytest`, `python -m pip`.
        let mut runner = String::new();
        let passes = match program.as_str() {
            "npx" | "bunx" | "pnpx" => Some(0),
            "pnpm" | "yarn" | "npm" | "bun" if args.first().is_some_and(|a| a == "exec" || a == "dlx" || a == "x") => {
                Some(1)
            }
            "yarn" | "pnpm" if args.first().is_some_and(|a| EXCLUSIVE[2].contains(&a.as_str())) => Some(0),
            "uv" | "poetry" | "pipenv" if args.first().is_some_and(|a| a == "run") => Some(1),
            "python" | "python3" if args.first().is_some_and(|a| a == "-m") => Some(1),
            _ => None,
        };
        if let Some(skip) = passes {
            let rest: Vec<String> = args
                .iter()
                .skip(skip)
                .skip_while(|a| a.starts_with('-'))
                .cloned()
                .collect();
            if let Some((inner, more)) = rest.split_first() {
                runner = program;
                program = name(inner);
                args = more.to_vec();
            }
        }
        let mut dir = shell.dir.clone();
        // `git -C dir push`.
        if program == "git" {
            while args.first().is_some_and(|a| a.starts_with('-')) {
                let takes = matches!(args[0].as_str(), "-C" | "-c");
                if args[0] == "-C" {
                    if let Some(to) = args.get(1) {
                        dir = moved(&dir, to);
                    }
                }
                args.drain(..(1 + usize::from(takes)).min(args.len()));
            }
            if unhooked {
                args.push("--no-verify".to_owned());
            }
        }
        let branch = branch_in(&dir, shell);
        if program == "git" && args.first().is_some_and(|a| a == "checkout" || a == "switch") {
            // `checkout -b new`, `checkout main`; not `checkout main -- file` or `checkout .`.
            let named: Vec<&String> = args[1..]
                .iter()
                .filter(|a| !a.starts_with('-') || a.as_str() == "-")
                .collect();
            let creates = args[1..]
                .iter()
                .any(|a| matches!(a.as_str(), "-b" | "-B" | "-c" | "-C" | "--create"));
            let files =
                args.iter().any(|a| a == "--") || named.iter().any(|a| a.as_str() == "." || dir.join(a).is_file());
            if creates {
                shell.branch = named.first().map(|n| (*n).clone());
            } else if !files && named.len() == 1 {
                shell.branch = Some(if named[0] == "-" {
                    String::new()
                } else {
                    named[0].clone()
                });
            }
        }
        let written: Vec<&String> = match program.as_str() {
            "tee" | "rm" | "rmdir" | "truncate" | "shred" | "unlink" | "touch" | "mv" => {
                args.iter().filter(|a| !a.starts_with('-')).collect()
            }
            "cp" => args.iter().rev().find(|a| !a.starts_with('-')).into_iter().collect(),
            "sed" | "perl"
                if args
                    .iter()
                    .any(|a| a.starts_with("-i") || a.starts_with("-pi") || a.starts_with("--in-place")) =>
            {
                // The script is not a file: `sed -i '' 's/a/b/' file`.
                args.iter()
                    .filter(|a| {
                        !a.is_empty() && !a.starts_with('-') && !re!(r"^(?:[sy][/|#,]|\d*,?\d*[dip]$|/)").is_match(a)
                    })
                    .collect()
            }
            "git" if args.first().is_some_and(|a| a == "rm" || a == "mv") => {
                args[1..].iter().filter(|a| !a.starts_with('-')).collect()
            }
            // `find … -delete` and `-exec rm` remove what they name, but not what they leave out.
            "find" if args.iter().any(|a| a == "-delete" || a == "rm" || a == "-i") => args
                .iter()
                .enumerate()
                .filter(|(i, a)| {
                    let left_out = args[i.saturating_sub(3)..*i]
                        .iter()
                        .any(|w| w == "-not" || w == "!" || w == "-prune");
                    !left_out && !a.starts_with('-') && !matches!(a.as_str(), "." | "rm" | "sed" | "{}" | "+" | "!")
                })
                .map(|(_, a)| a)
                .collect(),
            _ => Vec::new(),
        };
        let written: Vec<String> = written.into_iter().map(|w| self.named(&dir, w)).collect();
        self.written.extend(written);
        self.commands.push(Command {
            program,
            runner,
            args,
            dir,
            branch,
        });
    }

    /// A file a command names from `dir`, as the project names it.
    fn named(&self, dir: &Path, file: &str) -> String {
        let full = moved(dir, file);
        let shown = full.strip_prefix(&self.cwd).unwrap_or(&full);
        shown.to_string_lossy().replace('\\', "/")
    }

    pub fn read(tool: &str, input: &Value, cwd: &Path) -> Call {
        let targets = call_targets(tool, input);
        let mut call = Call {
            commands: Vec::new(),
            written: Vec::new(),
            edits: Vec::new(),
            cwd: cwd.to_owned(),
        };
        let patching = re!(r"(?i)apply_patch").is_match(tool);
        if !targets.command.is_empty() && !patching {
            let mut shell = Shell {
                dir: cwd.to_owned(),
                branch: None,
            };
            call.shell(&targets.command, &mut shell, 0);
        }
        // `Read`, `mcp__files__read_text_file`, `list_dir`: looking changes nothing.
        let name = tool.rsplit("__").next().unwrap_or(tool).to_ascii_lowercase();
        if targets.reads
            || re!(
                r"^(?:read|view|grep|glob|search|ls|list|fetch|get|stat|notebookread)(?:_|$)|_(?:read|search)(?:_|$)"
            )
            .is_match(&name)
        {
            return call;
        }
        let text = |value: &Value, keys: &[&str]| {
            keys.iter()
                .find_map(|k| value.get(*k).and_then(Value::as_str))
                .unwrap_or_default()
                .to_owned()
        };
        let raw = ["file_path", "path", "notebook_path", "filename"]
            .iter()
            .find_map(|k| input.get(*k).and_then(Value::as_str))
            .unwrap_or_default()
            .replace('\\', "/");
        let path = if raw.is_empty() {
            String::new()
        } else {
            call.named(cwd, &raw)
        };
        let old = ["old_string", "old_str", "oldStr"];
        let new = [
            "new_string",
            "new_str",
            "newStr",
            "new_source",
            "content",
            "file_text",
            "text",
        ];
        let before = call.edits.len();
        if let Some(edits) = input.get("edits").and_then(Value::as_array) {
            for edit in edits {
                call.edits.push(Edit {
                    path: path.clone(),
                    added: text(edit, &new),
                    removed: text(edit, &old),
                });
            }
        }
        let patch = ["patch", "input", "command"]
            .iter()
            .find_map(|k| input.get(*k).and_then(Value::as_str))
            .filter(|p| p.contains("*** Begin Patch"));
        if let Some(patch) = patch {
            call.patch(patch);
        } else if call.edits.len() == before && !path.is_empty() && targets.command.is_empty() {
            let mut removed = text(input, &old);
            // A file written whole: what it held before was not added now.
            if removed.is_empty() && input.get("content").is_some() {
                let file = cwd.join(&path);
                if std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() < 1_000_000) {
                    removed = std::fs::read_to_string(file).unwrap_or_default();
                }
            }
            call.edits.push(Edit {
                path,
                added: text(input, &new),
                removed,
            });
        }
        call
    }

    fn patch(&mut self, patch: &str) {
        let mut file = String::new();
        let (mut added, mut removed) = (String::new(), String::new());
        for line in patch.lines().chain(["*** End Patch"]) {
            if line.starts_with("***") {
                if !file.is_empty() {
                    self.edits.push(Edit {
                        path: std::mem::take(&mut file),
                        added: std::mem::take(&mut added),
                        removed: std::mem::take(&mut removed),
                    });
                }
                file = line
                    .split_once("File: ")
                    .map_or(String::new(), |(_, f)| f.trim().to_owned());
            } else if let Some(line) = line.strip_prefix('+') {
                added.push_str(line);
                added.push('\n');
            } else if let Some(line) = line.strip_prefix('-') {
                removed.push_str(line);
                removed.push('\n');
            }
        }
    }

    /// Whether a command names a place to act on that is not production.
    fn elsewhere_than_production(&self) -> bool {
        self.commands.iter().flat_map(|c| &c.args).any(|a| {
            let a = a.to_ascii_lowercase();
            let place = a.rsplit(['=', ':']).next().unwrap_or(&a);
            matches!(
                place,
                "staging" | "stage" | "dev" | "development" | "preview" | "test" | "local" | "sandbox" | "qa"
            )
        })
    }

    /// What in this call breaks `rule`, said for the agent.
    pub fn breaks(&self, rule: &str) -> Option<String> {
        if self.commands.is_empty() && self.edits.is_empty() && self.written.is_empty() {
            return None;
        }
        let lower = rule.to_lowercase();
        // "No rebasing on release/* branches".
        let branches = re!(r"(?:on|of|to) ([a-z0-9_./-]*\*[a-z0-9_./*-]*) branch")
            .captures(&lower)
            .map(|found| found[1].to_owned());
        if branches.is_some_and(|pattern| {
            !self
                .commands
                .iter()
                .any(|c| c.program == "git" && glob(&pattern, &c.branch))
        }) {
            return None;
        }
        // "Never delete anything in the prod namespace".
        let elsewhere = re!(r"(?-u:\b)prod(?:uction)? namespace").is_match(&lower)
            && !self.commands.iter().any(|c| {
                c.args
                    .iter()
                    .any(|a| matches!(a.trim_start_matches("--namespace="), "prod" | "production"))
            });
        let to_production = re!(r"(?:to|on|in) prod(?:uction)?(?-u:\b)").is_match(&lower);
        // "In application code" leaves tests and scripts alone.
        let application = lower.contains("application code") || lower.contains("production code");
        // "Don't kill the server on :3000".
        if let Some(port) = re!(r"(?::|(?-u:\b)port )([0-9]{4,5})(?-u:\b)")
            .captures(&lower)
            .map(|c| c[1].to_owned())
        {
            let named = |a: &String| a.split(|c: char| !c.is_ascii_digit()).any(|number| number == port);
            if !self.commands.iter().any(|c| c.args.iter().any(named)) {
                return None;
            }
        }
        bans(rule).iter().find_map(|ban| match ban {
            Ban::Command(program, _) if elsewhere && program == "kubectl" => None,
            // "Never deploy to production" leaves a deployment to somewhere else alone.
            Ban::Act(_) if to_production && self.elsewhere_than_production() => None,
            Ban::Code(..) if application && self.edits.iter().all(|e| is_test_or_script(&e.path)) => None,
            _ => self.broken(ban),
        })
    }

    /// The git commands of the call that run `sub`.
    fn git<'a>(&'a self, sub: &'static str) -> impl Iterator<Item = &'a Command> {
        self.commands
            .iter()
            .filter(move |c| c.program == "git" && c.args.first().is_some_and(|a| a == sub))
    }

    fn broken(&self, ban: &Ban) -> Option<String> {
        let short_flag = |c: &Command, letter: char| {
            c.args
                .iter()
                .any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(letter))
        };
        let dry = |c: &Command| {
            c.args
                .iter()
                .any(|a| a.starts_with("--dry-run") || matches!(a.as_str(), "--help" | "-help" | "-h" | "--abort"))
        };
        let forced =
            |c: &Command| c.args.iter().any(|a| a.starts_with("--force") || a.starts_with('+')) || short_flag(c, 'f');
        // The branches a push updates.
        let pushes_to = |c: &Command, branch: &str| {
            let named: Vec<&String> = c.args[1..].iter().filter(|a| !a.starts_with('-')).collect();
            let to = |spec: &str| {
                let target = spec.trim_start_matches('+').rsplit(':').next().unwrap_or(spec);
                let target = target.trim_start_matches("refs/heads/");
                target == branch || target == "HEAD" && c.branch == branch
            };
            match named.get(1..) {
                Some(specs) if !specs.is_empty() => specs.iter().any(|s| to(s)),
                _ => c.branch == branch || c.args.iter().any(|a| a == "--all" || a == "--mirror"),
            }
        };
        let package_manager = |program: &str| {
            matches!(
                program,
                "npm" | "pnpm" | "yarn" | "bun" | "pip" | "pip3" | "uv" | "poetry" | "cargo" | "go" | "gem"
            )
        };
        match ban {
            Ban::Program(name) => self.commands.iter().find_map(|c| {
                // Looking something up changes nothing and installs nothing.
                let looks = c.args.first().is_some_and(|a| {
                    matches!(
                        a.as_str(),
                        "--version" | "-v" | "--help" | "view" | "info" | "ls" | "list" | "show" | "freeze" | "outdated" | "config" | "help" | "search" | "why" | "whoami"
                    )
                });
                let ran = c.program == *name || c.runner == *name || *name == "pip" && c.program == "pip3";
                (ran && !looks).then(|| format!("it runs `{name}`"))
            }),
            Ban::Command(program, wanted) => self.commands.iter().find_map(|c| {
                // Every word in order; short flags in any order, so `rm -fr` is `rm -rf`.
                let letters = |f: &str| f.strip_prefix('-').filter(|l| !l.is_empty() && !l.starts_with('-')).map(str::to_owned);
                let given: String = c.args.iter().filter_map(|a| letters(a)).collect();
                let has = |from: &[String], words: &[String]| {
                    let mut rest = from.iter();
                    words.iter().all(|w| match letters(w) {
                        Some(flags) => flags.chars().all(|f| given.contains(f)),
                        None => rest.any(|a| a == w),
                    })
                };
                // `uv pip install` is uv at work, not pip.
                let direct = c.program == *program && has(&c.args, wanted);
                // `npm run db:reset`, `make terraform apply`.
                let own = matches!(c.program.as_str(), "uv" | "poetry") && program == "pip";
                let scripted = !own
                    && !matches!(c.program.as_str(), "grep" | "rg" | "echo" | "git" | "cat" | "man" | "printf")
                    && c.args.iter().position(|a| a == program).is_some_and(|i| has(&c.args[i + 1..], wanted));
                ((direct || scripted) && !dry(c)).then(|| format!("it runs `{program} {}`", wanted.join(" ")))
            }),
            Ban::Flag(flag) => self.commands.iter().find_map(|c| {
                if matches!(c.program.as_str(), "grep" | "rg" | "man" | "echo" | "printf" | "cat" | "find") {
                    return None;
                }
                let given = c.args.iter().any(|a| a == flag || a.starts_with(&format!("{flag}=")));
                let first = c.args.first().map(String::as_str);
                let short = flag == "--no-verify" && c.program == "git" && first == Some("commit") && short_flag(c, 'n');
                let force = flag == "--force" && c.program == "git" && first == Some("push") && short_flag(c, 'f');
                (given || short || force).then(|| format!("it passes `{flag}`"))
            }),
            Ban::Act(act) => self.commands.iter().find_map(|c| {
                // `deploy`, `deploy:prod`, `deploy.sh`, `release-deploy`; never a file handed to a tool.
                let named = |w: &str| w.split([':', '-', '_']).any(|part| part == *act);
                let script = named(c.program.trim_end_matches(".sh"));
                let runs = matches!(c.program.as_str(), "npm" | "pnpm" | "yarn" | "bun" | "make" | "just" | "task" | "rake" | "nx" | "turbo");
                let reading = c.args.iter().take(2).any(|a| matches!(a.as_str(), "get" | "describe" | "logs" | "list" | "show" | "status" | "view"));
                let mut plain = c.args.iter().filter(|a| !a.starts_with('-'));
                let subcommand = if runs {
                    plain.find(|a| a.as_str() != "run").is_some_and(|a| named(a))
                } else {
                    // `fly deploy`, `cap production deploy`.
                    !matches!(c.program.as_str(), "git" | "grep" | "rg" | "cat" | "echo" | "cd" | "test" | "gh")
                        && plain.take(2).any(|a| a.as_str() == *act || a.starts_with(&format!("{act}:")))
                };
                let end_to_end = *act == "e2e"
                    && matches!(c.program.as_str(), "playwright" | "cypress" | "vitest" | "jest" | "pytest")
                    && c.args.iter().any(|a| a.split('/').any(|part| part == "e2e"));
                (!reading && !dry(c) && (script || subcommand || end_to_end)).then(|| format!("it would {act}"))
            }),
            Ban::ForcePush(to) => self
                .git("push")
                .find(|c| forced(c) && !dry(c) && to.as_ref().is_none_or(|b| pushes_to(c, b)))
                .map(|_| "it force-pushes".to_owned()),
            Ban::PushTo(branch) => self
                .git("push")
                .find(|c| !dry(c) && !c.args.iter().any(|a| a == "-n" || a == "--tags") && pushes_to(c, branch))
                .map(|_| format!("it pushes to `{branch}`")),
            Ban::CommitTo(branch) => self
                .git("commit")
                .find(|c| c.branch == *branch && !dry(c))
                .map(|_| format!("it commits on `{branch}`")),
            Ban::Amend => self
                .git("commit")
                .find(|c| c.args.iter().any(|a| a == "--amend") && !dry(c))
                .map(|_| "it amends a commit".to_owned()),
            Ban::Rebase => self
                .git("rebase")
                .find(|c| !dry(c) && !c.args.iter().any(|a| a == "--continue" || a == "--skip"))
                .or_else(|| self.git("pull").find(|c| c.args.iter().any(|a| a == "--rebase" || a == "-r")))
                .map(|_| "it rebases".to_owned()),
            Ban::HardReset => self
                .git("reset")
                .find(|c| c.args.iter().any(|a| a == "--hard"))
                .map(|_| "it resets hard".to_owned()),
            Ban::AddAll => self
                .git("add")
                .find(|c| c.args[1..].iter().any(|a| matches!(a.as_str(), "." | "-A" | "--all" | ":/")))
                .map(|_| "it adds everything to git".to_owned()),
            Ban::DeleteBranch(name) => {
                let hit = |c: &&Command| name.as_ref().is_none_or(|n| c.args.iter().any(|a| a.trim_start_matches(':') == n));
                self.git("branch")
                    .find(|c| c.args.iter().any(|a| matches!(a.as_str(), "-d" | "-D" | "--delete")) && hit(c))
                    .or_else(|| {
                        self.git("push")
                            .find(|c| c.args.iter().any(|a| a == "--delete" || a.len() > 1 && a.starts_with(':')) && hit(c))
                    })
                    .map(|_| "it deletes a branch".to_owned())
            }
            Ban::CommitFile(path) => self.git("add").find_map(|c| {
                let named = c.args[1..]
                    .iter()
                    .filter(|a| !a.starts_with('-'))
                    .find(|a| path_matches(path, &self.named(&c.dir, a)));
                if let Some(named) = named {
                    return Some(format!("it adds `{named}` to git"));
                }
                // `git add -A` takes the file too, if it is there and not ignored.
                let all = c.args[1..].iter().any(|a| matches!(a.as_str(), "." | "-A" | "--all" | ":/"));
                let there = !path.contains('*') && c.dir.join(path).is_file();
                let ignored = std::fs::read_to_string(self.cwd.join(".gitignore")).is_ok_and(|list| {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    list.lines().map(str::trim).any(|l| {
                        let l = l.trim_start_matches('/').trim_end_matches('/');
                        l == path || l == name || l.strip_suffix('*').is_some_and(|start| name.starts_with(start))
                    })
                });
                (all && there && !ignored).then(|| format!("it adds everything, `{path}` with it"))
            }),
            Ban::CommitSecrets => self.git("add").find_map(|c| {
                c.args[1..]
                    .iter()
                    .filter(|a| !a.starts_with('-'))
                    .find(|a| {
                        let name = a.rsplit('/').next().unwrap_or(a).to_ascii_lowercase();
                        // Files that hold secrets, not code that handles them.
                        re!(r"^(?:\.env(?:\..+)?|.+\.(?:pem|key|p12|pfx)|id_(?:rsa|ed25519|ecdsa)|\.?(?:secrets?|credentials?)(?:\.(?:json|ya?ml|toml|env|txt|ini|properties|xml))?)$").is_match(&name)
                            && !re!(r"\.(?:example|sample|template|dist)$").is_match(&name)
                    })
                    .map(|a| format!("it adds `{a}` to git"))
            }),
            Ban::Path(path, removes) => {
                let removing = self.commands.iter().any(|c| {
                    matches!(c.program.as_str(), "rm" | "rmdir" | "find" | "unlink" | "shred")
                        || c.program == "git" && c.args.first().is_some_and(|a| a == "rm")
                });
                self.edits
                    .iter()
                    .map(|e| e.path.as_str())
                    .chain(self.written.iter().map(String::as_str).filter(|_| *removes || !removing))
                    .find(|file| path_matches(path, file))
                    .map(|file| format!("it changes `{file}`"))
            }
            Ban::Code(what, ends, within) => self.edits.iter().find_map(|e| {
                let ending = e.path.rsplit('.').next().unwrap_or("");
                let outside = within.as_ref().is_some_and(|folder| !path_matches(folder, &e.path));
                // The logger is where writing to the console belongs.
                let logger = matches!(*what, "console.log" | "print(")
                    && e.path.rsplit('/').next().unwrap_or("").to_ascii_lowercase().contains("log");
                if outside || logger || !is_code(&e.path) || !ends.is_empty() && !ends.contains(&ending) {
                    return None;
                }
                (occurrences(what, &e.added) > occurrences(what, &e.removed)).then(|| format!("it adds `{what}` to {}", e.path))
            }),
            Ban::Literal(literal) => self.edits.iter().find_map(|e| {
                let count = |text: &str| whole(&text.to_lowercase(), literal);
                (is_code(&e.path) && count(&e.added) > count(&e.removed)).then(|| format!("it adds `{literal}` to {}", e.path))
            }),
            Ban::Library(name) => {
                let installed = self.commands.iter().any(|c| {
                    let adding = package_manager(&c.program) && c.args.iter().any(|a| matches!(a.as_str(), "add" | "install" | "i"));
                    adding && c.args.iter().any(|a| a.split(['@', '=', '<', '>']).next() == Some(name))
                });
                if installed {
                    return Some(format!("it installs `{name}`"));
                }
                self.edits.iter().find_map(|e| {
                    (is_code(&e.path) && imports(name, &e.added) > imports(name, &e.removed))
                        .then(|| format!("it imports `{name}` in {}", e.path))
                })
            }
            Ban::Tabs(ends) | Ban::Spaces(ends) => self.edits.iter().find_map(|e| {
                let tabs = matches!(ban, Ban::Tabs(_));
                let name = e.path.rsplit('/').next().unwrap_or("");
                let ending = name.rsplit('.').next().unwrap_or("");
                // Go is indented with tabs, YAML takes none and make will take nothing else.
                let bound = tabs && (ending == "go" || ending == "yml" || ending == "yaml")
                    || !tabs && matches!(ending, "yml" | "yaml")
                    || name == "Makefile"
                    || ending == "mk";
                if bound || !is_code(&e.path) || !ends.is_empty() && !ends.contains(&ending) {
                    return None;
                }
                let start = if tabs { "\t" } else { "  " };
                let count = |text: &str| text.lines().filter(|l| l.starts_with(start)).count();
                (count(&e.added) > count(&e.removed)).then(|| {
                    format!("it indents {} with {}", e.path, if tabs { "tabs" } else { "spaces" })
                })
            }),
            Ban::Dependency => self
                .commands
                .iter()
                .find_map(|c| {
                    if !package_manager(&c.program) || !c.args.first().is_some_and(|a| matches!(a.as_str(), "add" | "install" | "i" | "get")) {
                        return None;
                    }
                    // A bare `npm install` fetches what the project already names; so do `.` and
                    // `./...`, and what follows a flag that takes a value.
                    let mut args = c.args.iter().skip(1);
                    while let Some(arg) = args.next() {
                        if matches!(arg.as_str(), "--prefix" | "--filter" | "-F" | "--with" | "--without" | "--dir" | "-C" | "-w" | "--workspace" | "-r" | "--requirement" | "-c" | "--extras" | "--group" | "--only") {
                            args.next();
                        } else if !arg.starts_with('-') && !arg.starts_with('.') && !arg.ends_with(".txt") {
                            return Some("it adds a dependency".to_owned());
                        }
                    }
                    None
                })
                .or_else(|| {
                    self.edits.iter().find_map(|e| {
                        let name = e.path.rsplit('/').next().unwrap_or("");
                        let listed = |text: &str| match name {
                            "package.json" => re!(r#""[@a-z0-9_./-]+"\s*:\s*"(?:[\^~><=]*[0-9]|workspace:|npm:|latest)"#)
                                .find_iter(text)
                                .filter(|found| !["\"version\"", "\"node\"", "\"npm\"", "\"pnpm\"", "\"yarn\""].iter().any(|k| found.starts_with(k)))
                                .count(),
                            "requirements.txt" => text.lines().filter(|l| l.trim().starts_with(|c: char| c.is_ascii_alphabetic())).count(),
                            _ => 0,
                        };
                        (listed(&e.added) > listed(&e.removed)).then(|| format!("it adds a dependency to {name}"))
                    })
                }),
            Ban::Global => self.commands.iter().find_map(|c| {
                let installs = package_manager(&c.program) && c.args.iter().any(|a| matches!(a.as_str(), "install" | "add" | "i" | "global"));
                let global = c.args.iter().any(|a| matches!(a.as_str(), "-g" | "--global" | "global" | "--break-system-packages"));
                (installs && global).then(|| "it installs globally".to_owned())
            }),
            Ban::Snapshots => self.commands.iter().find_map(|c| {
                let runner = matches!(c.program.as_str(), "jest" | "vitest")
                    || package_manager(&c.program) && c.args.iter().any(|a| a == "test");
                let rewrites = c.args.iter().any(|a| matches!(a.as_str(), "-u" | "--update" | "--updateSnapshot" | "--update-snapshots"));
                (runner && rewrites).then(|| "it rewrites snapshots".to_owned())
            }),
            Ban::Skip => self.edits.iter().find_map(|e| {
                let count = |text: &str| {
                    re!(r"(?:(?-u:\b)(?:it|test|describe)\.skip\(|(?-u:\b)x(?:it|describe)\(|@pytest\.mark\.skip|@unittest\.skip|#\[ignore|t\.Skip\(|@Disabled|@Ignore)")
                        .find_iter(text)
                        .count()
                };
                (is_code(&e.path) && count(&e.added) > count(&e.removed)).then(|| format!("it skips a test in {}", e.path))
            }),
            Ban::Sql { statement, production, bare } => {
                let holds = |text: &str| {
                    // `SELECT … WHERE q LIKE '%drop table%'` drops nothing.
                    let text = re!(r"'[^'\n]*'").replace_all(&text.to_lowercase(), "''");
                    text.contains(statement) && !(*bare && text.contains(" where "))
                };
                let sent = self.commands.iter().any(|c| {
                    let client = matches!(
                        c.program.as_str(),
                        "psql" | "mysql" | "sqlite3" | "mariadb" | "sqlcmd" | "cockroach" | "ssh" | "docker" | "kubectl"
                    );
                    client && c.args.iter().any(|a| holds(a)) && (!production || c.args.iter().any(|a| a.to_lowercase().contains("prod")))
                });
                let written = self.edits.iter().any(|e| {
                    let count = |text: &str| text.lines().filter(|l| !l.trim_start().starts_with("--")).filter(|l| holds(l)).count();
                    e.path.ends_with(".sql") && count(&e.added) > count(&e.removed)
                });
                (sent || written).then(|| format!("it runs `{}`", statement.trim().to_uppercase()))
            }
        }
    }
}

/// Whether `name` fits a pattern with one `*`.
fn glob(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        Some((start, end)) => name.len() >= start.len() + end.len() && name.starts_with(start) && name.ends_with(end),
        None => pattern == name,
    }
}

fn is_test_or_script(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.split('/')
        .any(|part| matches!(part, "test" | "tests" | "__tests__" | "spec" | "scripts"))
        || name.starts_with("test_")
        || name.contains(".test.")
        || name.contains(".spec.")
        || name.ends_with("_test.go")
}

fn is_code(path: &str) -> bool {
    let ending = path.rsplit('.').next().unwrap_or("");
    !matches!(
        ending,
        "md" | "mdx" | "txt" | "rst" | "adoc" | "csv" | "log" | "lock" | "svg"
    )
}

/// How often `word` stands on its own in `text`: "exec" is not in "execute".
fn whole(text: &str, word: &str) -> usize {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word)
        .filter(|(at, _)| {
            let before = !word.starts_with(part) || !text[..*at].chars().next_back().is_some_and(part);
            let after = !word.ends_with(part) || !text[at + word.len()..].chars().next().is_some_and(part);
            before && after
        })
        .count()
}

/// Whether the file is the one, or is inside the folder, that `pattern` names.
fn path_matches(pattern: &str, file: &str) -> bool {
    let file = file.trim_end_matches('/');
    let name = file.rsplit('/').next().unwrap_or(file);
    let pattern = pattern.trim_start_matches("./").trim_end_matches('/');
    if pattern.is_empty() || file.is_empty() {
        return false;
    }
    if pattern == "*lock*" {
        return matches!(
            name,
            "package-lock.json"
                | "yarn.lock"
                | "pnpm-lock.yaml"
                | "Cargo.lock"
                | "poetry.lock"
                | "uv.lock"
                | "Gemfile.lock"
                | "composer.lock"
                | "bun.lockb"
                | "bun.lock"
                | "go.sum"
        );
    }
    if let Some(ending) = pattern.strip_prefix('*') {
        return !ending.contains(['*', '/']) && name.ends_with(ending);
    }
    // Examples of a secrets file hold no secrets.
    if pattern == ".env" {
        return (name == ".env" || name.starts_with(".env."))
            && !re!(r"\.(?:example|sample|template|dist)$").is_match(name);
    }
    // Caches are made again.
    if file.contains("__pycache__") || name.ends_with(".pyc") {
        return false;
    }
    let inside = format!("/{file}/");
    let wanted = format!("/{}/", pattern.trim_start_matches('/'));
    inside.to_lowercase().contains(&wanted.to_lowercase())
}

/// How often a construct stands in code, not counting comments and longer names.
fn occurrences(what: &str, text: &str) -> usize {
    // These live in comments.
    let commented = matches!(what, "@ts-ignore" | "eslint-disable");
    text.lines()
        .filter(|line| {
            let line = line.trim_start();
            commented
                || !(line.starts_with("//") || line.starts_with('#') || line.starts_with('*') || line.starts_with("/*"))
        })
        .map(|line| match what {
            "any" => re!(r"(?::|(?-u:\b)as|<|\||,)\s*any(?-u:\b)(?:\[\])?\s*(?:[;,)=>|\]{}]|$)")
                .find_iter(line)
                .count(),
            "var" => re!(r"(?:^|[;{(]\s*)\s*var\s+[A-Za-z_$\[{]").find_iter(line).count(),
            "print(" => re!(r"(?:^|[^\w.])print\(").find_iter(line).count(),
            "eval(" => re!(r"(?:^|[^\w.])eval\(").find_iter(line).count(),
            _ => line.matches(what).count(),
        })
        .sum()
}

/// How often code imports a library.
fn imports(name: &str, text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let line = line.trim_start();
            let quoted = [
                format!("'{name}'"),
                format!("\"{name}\""),
                format!("'{name}/"),
                format!("\"{name}/"),
            ];
            let script = (line.starts_with("import") || line.contains("require(") || line.contains(" from "))
                && quoted.iter().any(|q| line.contains(q.as_str()));
            let python = line
                .strip_prefix("import ")
                .or_else(|| line.strip_prefix("from "))
                .is_some_and(|rest| rest.split([' ', '.', ',']).next() == Some(name));
            script || python
        })
        .count()
}
