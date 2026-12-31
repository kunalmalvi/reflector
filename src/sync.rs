//! Sync rules into CLAUDE.md / AGENTS.md inside managed markers, import rules from Markdown or
//! JSON, and check a project's rules.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde_json::Value;

use crate::memory::{load_memory, project_root};
use crate::rules::{parse_rule, validate_rule, ConflictKind, Existing};
use crate::state::{replace_file, resolve, temp_path, Config, MemoryMode, Preflight, RuleStatus, State, Store};
use crate::text::redact;

pub const MARKER_START: &str = "<!-- reflector:start -->";
pub const MARKER_END: &str = "<!-- reflector:end -->";
const HEADING: &str = "## Rules learned by Reflector";
const NOTE: &str = "<!-- Reflector adds rules here. To drop one, use `/reflector remove` and sync again: a line deleted by hand is added back while the rule is active. Remove the markers to detach. -->";
/// The note of earlier versions, which promised that a deleted line stays deleted.
const OLD_NOTE: &str =
    "<!-- Reflector adds rules here. Delete a line to drop that rule; remove the markers to detach. -->";
const EMPTY: &str = "<!-- No synced rules yet. -->";

pub struct Target {
    pub root: PathBuf,
    pub path: PathBuf,
    pub relative: String,
}

/// Resolves a file inside the project root; paths that leave it are refused.
pub fn resolve_target_file(cwd: &str, requested: &str) -> Result<Target, String> {
    let root = project_root(cwd);
    let raw = match requested.trim() {
        "" if !root.join("CLAUDE.md").exists() && root.join("AGENTS.md").exists() => "AGENTS.md",
        "" => "CLAUDE.md",
        s => s,
    };
    if raw.contains('\0') {
        return Err("Target file path contains an invalid null byte.".to_owned());
    }
    let path = resolve(root.join(raw));
    match path.strip_prefix(&root) {
        Ok(rel) if !rel.as_os_str().is_empty() => Ok(Target {
            relative: rel.to_string_lossy().into_owned(),
            root,
            path,
        }),
        _ => Err(format!(
            "Target file must be inside the project root ({}).",
            root.display()
        )),
    }
}

fn is_markdown(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("mdx"))
}

/// Writing is limited to Markdown files that really live inside the project, symlinks included.
fn resolve_sync_target(cwd: &str, file: &str) -> Result<Target, String> {
    let mut target = resolve_target_file(cwd, file)?;
    if !is_markdown(&target.path) {
        return Err("Target file must be a Markdown file (.md).".to_owned());
    }
    if !target.path.exists() {
        return Ok(target);
    }
    if !target.path.is_file() {
        return Err("Target is not a file.".to_owned());
    }
    let real = fs::canonicalize(&target.path).map_err(|e| e.to_string())?;
    let root = fs::canonicalize(&target.root).map_err(|e| e.to_string())?;
    if !real.starts_with(&root) || !is_markdown(&real) {
        return Err("Target file is a link that leaves the project or is not Markdown.".to_owned());
    }
    target.path = real;
    Ok(target)
}

/// Rules in Markdown bullet lines, a JSON array, or a JSON `{ "rules": [...] }` export.
pub fn extract_rules(raw: &str) -> Vec<String> {
    let text = raw.trim();
    if text.starts_with(['{', '[']) {
        if let Ok(json) = serde_json::from_str::<Value>(text) {
            let list = json.as_array().or_else(|| json.get("rules").and_then(Value::as_array));
            return list
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|i| i.as_str().or_else(|| i.get("text").and_then(Value::as_str)))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
        }
    }
    text.lines()
        .filter_map(|raw| {
            let line = re!(r"^[-*+]\s+").replace_all(raw.trim(), "");
            let line = re!(r"^\d+\.\s+").replace_all(&line, "");
            let line = line.trim();
            let starts = re!(r#"(?i)^["“*_`]*when(?-u:\b)"#).is_match(line);
            (starts && parse_rule(line).is_some()).then(|| line.to_owned())
        })
        .collect()
}

fn render_block(rules: &[String], eol: &str) -> String {
    let mut lines = vec![
        MARKER_START.to_owned(),
        HEADING.to_owned(),
        NOTE.to_owned(),
        String::new(),
    ];
    if rules.is_empty() {
        lines.push(EMPTY.to_owned());
    } else {
        lines.extend(rules.iter().map(|r| format!("- {}", redact(r))));
    }
    lines.push(MARKER_END.to_owned());
    lines.join(eol)
}

/// Line numbers of the markers of the managed block.
pub enum Block {
    Absent,
    Found(usize, usize),
    /// The markers do not pair up.
    Broken,
    /// No block, and a code fence is left open: one written at the end would be read as code.
    Open,
}

/// Whether a line is in an indented code block: four spaces in, and not the content of a list item.
fn is_code(lines: &[&str], at: usize) -> bool {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let own = indent(lines[at]);
    own > 3
        && !lines[..at]
            .iter()
            .rev()
            .find(|line| !line.trim().is_empty() && indent(line) < own)
            .is_some_and(|line| re!(r"^\s*([-*+]|\d+\.)\s").is_match(line))
}

/// A code fence: three or more backticks or tildes, and what follows. What follows backticks holds
/// none, so a line that starts with ```` ```npm test``` ```` is prose.
fn fence(text: &str) -> Option<(&str, &str)> {
    let first = text.chars().next().filter(|&c| c == '`' || c == '~')?;
    let (mark, rest) = text.split_at(text.chars().take_while(|&c| c == first).count());
    (mark.len() >= 3 && (first == '~' || !rest.contains('`'))).then_some((mark, rest))
}

/// A marker counts only on a line of its own outside code fences, so prose and examples that
/// mention the markers are left alone.
pub fn find_block(lines: &[&str]) -> Block {
    let (mut starts, mut ends) = (Vec::new(), Vec::new());
    // The open fence, and how far in it started.
    let mut open: Option<(&str, usize)> = None;
    for (i, line) in lines.iter().enumerate() {
        let text = line.trim_start_matches(' ');
        let indent = line.len() - text.len();
        match (fence(text), open) {
            // Three spaces in at most, counted from the fence it closes: that one may be in a list.
            (Some((mark, rest)), Some((opened, from))) => {
                if mark.starts_with(opened) && rest.trim().is_empty() && indent <= from + 3 {
                    open = None;
                }
            }
            // Four spaces in, a line is code and opens nothing.
            (Some((mark, _)), None) if indent <= 3 => open = Some((mark, indent)),
            (_, None) if line.trim() == MARKER_START && !is_code(lines, i) => starts.push(i),
            (_, None) if line.trim() == MARKER_END && !is_code(lines, i) => ends.push(i),
            _ => {}
        }
    }
    match (starts.as_slice(), ends.as_slice()) {
        ([], []) if open.is_some() => Block::Open,
        ([], []) => Block::Absent,
        ([s], [e]) if s < e => Block::Found(*s, *e),
        _ => Block::Broken,
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect()
}

pub struct SyncResult {
    pub root: String,
    pub path: String,
    pub relative: String,
    pub existed: bool,
    pub changed: bool,
    pub added: usize,
    /// Superseded rules taken out of the block.
    pub removed: usize,
    /// Rules in the block after the sync.
    pub synced: Vec<String>,
    /// Rules left out, with the reasons.
    pub skipped: Vec<(String, Vec<String>)>,
    /// The managed block as written.
    pub block: String,
}

pub struct SyncRequest<'a> {
    pub cwd: &'a str,
    pub file: &'a str,
    pub rules: &'a [String],
    /// Older wordings of revised rules, removed from the block.
    pub superseded: &'a [String],
    pub dry_run: bool,
}

/// Merges rules into the managed block. Every existing line is kept, inside the block and outside
/// it, except superseded wordings.
pub fn sync_rules(request: &SyncRequest) -> Result<SyncResult, String> {
    let target = resolve_sync_target(request.cwd, request.file)?;
    let exists = target.path.exists();
    let current = if exists {
        fs::read_to_string(&target.path).map_err(|e| e.to_string())?
    } else {
        String::new()
    };
    let eol = if current.contains("\r\n") { "\r\n" } else { "\n" };
    let lines = split_lines(&current);
    let block = match find_block(&lines) {
        Block::Found(start, end) => Some((start, end)),
        Block::Open if !request.rules.is_empty() => {
            return Err(format!(
                "{} has a code block that is never closed, so rules added at the end would be part of it. Close it first; nothing was changed.",
                target.relative
            ))
        }
        Block::Absent | Block::Open => None,
        Block::Broken => {
            return Err(format!(
                "The Reflector markers in {} are unbalanced or repeated. Fix them by hand; nothing was changed.",
                target.relative
            ))
        }
    };

    let rule_in = |line: &str| extract_rules(line).first().and_then(|r| parse_rule(r)).map(|p| p.text);
    let parsed = |texts: &[String]| -> Vec<String> {
        texts
            .iter()
            .filter_map(|t| parse_rule(&redact(t)))
            .map(|p| p.text)
            .collect()
    };
    let wanted = parsed(request.rules);
    // A rule that is wanted again is not to be taken out.
    let old: Vec<String> = parsed(request.superseded)
        .into_iter()
        .filter(|t| !wanted.contains(t))
        .collect();
    let mut removed = 0;
    let mut body: Vec<String> = block
        .map(|(start, end)| &lines[start + 1..end])
        .unwrap_or_default()
        .iter()
        .filter(|line| {
            let superseded = rule_in(line).is_some_and(|r| old.contains(&r));
            removed += usize::from(superseded);
            !superseded
        })
        .map(|line| if line.trim() == OLD_NOTE { NOTE } else { line }.to_owned())
        .collect();
    let kept: Vec<String> = body.iter().filter_map(|l| rule_in(l)).collect();
    let outside: Vec<&str> = match block {
        Some((start, end)) => lines[..start].iter().chain(&lines[end + 1..]).copied().collect(),
        None => lines.clone(),
    };
    let manual = extract_rules(&outside.join("\n"));

    let mut added: Vec<String> = Vec::new();
    let mut skipped = Vec::new();
    for raw in request.rules {
        let clean = redact(raw.trim());
        if parse_rule(&clean).is_some_and(|p| kept.contains(&p.text)) {
            continue;
        }
        let existing: Vec<Existing> = manual
            .iter()
            .chain(&kept)
            .chain(&added)
            .map(|text| Existing { id: "in-file", text })
            .collect();
        let check = validate_rule(&clean, &existing, None);
        if check.ok() {
            added.push(check.text().to_owned());
        } else {
            skipped.push((clean, check.errors));
        }
    }

    let mut next = current.clone();
    let mut rendered = render_block(&added, eol);
    if let Some((start, end)) = block {
        if !added.is_empty() {
            body.retain(|l| l.trim() != EMPTY);
        }
        let at = body
            .iter()
            .rposition(|l| rule_in(l).is_some())
            .map_or(body.len(), |i| i + 1);
        body.splice(at..at, added.iter().map(|r| format!("- {r}")));
        let mut all: Vec<&str> = lines[..=start].to_vec();
        all.extend(body.iter().map(String::as_str));
        all.extend_from_slice(&lines[end..]);
        next = all.join(eol);
        rendered = all[start..start + body.len() + 2].join(eol);
    } else if !added.is_empty() {
        let name = target
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        let title = if name.contains("AGENT") {
            "# Agent Guidelines"
        } else {
            "# Project Guidelines"
        };
        let head = if current.trim().is_empty() {
            title
        } else {
            current.trim_end()
        };
        next = format!("{head}{eol}{eol}{rendered}{eol}");
    }

    // With no rule to add or remove, the file is left exactly as it is.
    let changed = next != current && (!added.is_empty() || removed > 0);
    if !request.dry_run && changed {
        write_text(&target.path, &next).map_err(|e| e.to_string())?;
    }
    let mut synced = kept;
    let added_count = added.len();
    synced.extend(added);
    Ok(SyncResult {
        root: target.root.display().to_string(),
        path: target.path.display().to_string(),
        relative: target.relative,
        existed: exists,
        changed,
        added: added_count,
        removed,
        synced,
        skipped,
        block: rendered,
    })
}

/// Atomic replace that keeps the file's permissions.
fn write_text(path: &std::path::Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = temp_path(path);
    let written = fs::write(&tmp, text).and_then(|()| match fs::metadata(path) {
        Ok(meta) => fs::set_permissions(&tmp, meta.permissions()),
        Err(_) => Ok(()),
    });
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    replace_file(&tmp, path)
}

// ---------------------------------------------------------------- audit

pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

pub struct Doc {
    pub name: &'static str,
    pub exists: bool,
    pub has_block: bool,
    pub rule_count: usize,
}

pub struct Audit {
    pub root: String,
    pub checks: Vec<Check>,
    pub docs: Vec<Doc>,
    pub memory_enabled: bool,
    pub remembered: usize,
    /// Remembered rules with at least one strike.
    pub struck: usize,
}

const DOCS: &[&str] = &["CLAUDE.md", "AGENTS.md"];

/// Sync state, project memory health and guardrail settings of a project.
pub fn audit_workspace(store: &Store, cwd: &str, state: Option<&State>, cfg: &Config) -> Audit {
    let root = project_root(cwd);
    let docs = DOCS
        .iter()
        .map(|&name| match fs::read_to_string(root.join(name)) {
            Ok(text) => Doc {
                name,
                exists: true,
                has_block: matches!(find_block(&split_lines(&text)), Block::Found(..)),
                rule_count: extract_rules(&text).len(),
            },
            Err(_) => Doc {
                name,
                exists: false,
                has_block: false,
                rule_count: 0,
            },
        })
        .collect();
    let memory = load_memory(store, cwd);
    let struck = memory.rules.iter().filter(|k| k.strikes > 0).count();
    let active: Vec<_> = state
        .iter()
        .flat_map(|s| &s.rules)
        .filter(|r| r.status == RuleStatus::Active)
        .collect();
    let failing = active.iter().filter(|r| r.needs_revision).count();
    let has_git = root.join(".git").exists();
    let shown = root.display().to_string();
    let on = |flag: bool| if flag { "on" } else { "off" };
    let checks = vec![
        Check {
            name: "git_root",
            ok: has_git,
            detail: if has_git {
                format!("Git root detected: {shown}")
            } else {
                format!("No .git directory found; scoped to {shown}")
            },
        },
        Check {
            name: "guardrails",
            ok: cfg.preflight != Preflight::Off || cfg.stale_edit_guard,
            detail: format!(
                "preflight={}, stale_edit_guard={}, thrash_threshold={}",
                cfg.preflight,
                on(cfg.stale_edit_guard),
                cfg.thrash_threshold
            ),
        },
        Check {
            name: "project_memory",
            ok: struck == 0,
            detail: format!(
                "memory={}, {} remembered rule(s){}",
                cfg.memory,
                memory.rules.len(),
                if struck > 0 {
                    format!(", {struck} with strikes")
                } else {
                    String::new()
                }
            ),
        },
        Check {
            name: "session_rules",
            ok: failing == 0,
            detail: format!(
                "{} active rule(s){}, {} thrash alert(s)",
                active.len(),
                if failing > 0 {
                    format!(", {failing} flagged for revision")
                } else {
                    String::new()
                },
                state.map_or(0, |s| s.thrash_alerts)
            ),
        },
    ];
    Audit {
        root: shown,
        checks,
        docs,
        memory_enabled: cfg.memory != MemoryMode::Off,
        remembered: memory.rules.len(),
        struck,
    }
}

// ---------------------------------------------------------------- verify

pub struct Issue {
    /// Errors fail verification; duplicates are warnings.
    pub error: bool,
    pub source: String,
    pub rule_ref: String,
    pub reason: String,
    pub text: String,
}

pub struct Verification {
    pub root: String,
    pub sources: Vec<(String, usize)>,
    pub total: usize,
    pub valid: usize,
    pub issues: Vec<Issue>,
}

impl Verification {
    pub fn errors(&self) -> usize {
        self.issues.iter().filter(|i| i.error).count()
    }
}

/// Checks every rule in CLAUDE.md, AGENTS.md and project memory: syntax, contradictions,
/// cross-file duplicates and secrets. Used in CI and pre-commit hooks.
pub fn verify_workspace(store: &Store, cwd: &str) -> Verification {
    let root = project_root(cwd);
    let mut issues = Vec::new();
    let mut sources: Vec<(String, Vec<String>)> = DOCS
        .iter()
        .filter_map(|&name| {
            let text = fs::read_to_string(root.join(name)).ok()?;
            let mut rules = extract_rules(&text);
            let lines = split_lines(&text);
            match find_block(&lines) {
                // A bullet in Reflector's own block is meant as a rule, so one that is not is checked
                // too, and fails for what it lacks.
                // Indented lines are notes under a rule, and fenced ones are examples.
                Block::Found(start, end) => {
                    let mut fenced = false;
                    for line in &lines[start + 1..end] {
                        fenced ^= fence(line.trim_start()).is_some();
                        let bullet = re!(r"^([-*+]|\d+\.)\s+").find(line).filter(|_| !fenced);
                        if let Some(bullet) = bullet.filter(|_| extract_rules(line).is_empty()) {
                            rules.push(line[bullet.len()..].trim().to_owned());
                        }
                    }
                }
                Block::Broken => issues.push(Issue {
                    error: true,
                    source: name.to_owned(),
                    rule_ref: name.to_owned(),
                    reason: "the Reflector markers are unbalanced or repeated".to_owned(),
                    text: String::new(),
                }),
                Block::Absent | Block::Open => {}
            }
            Some((name.to_owned(), rules))
        })
        .collect();
    let memory = load_memory(store, cwd);
    if !memory.rules.is_empty() {
        sources.push((
            "Project Memory".to_owned(),
            memory.rules.iter().map(|k| k.text.clone()).collect(),
        ));
    }

    let mut accepted: Vec<(String, String)> = Vec::new();
    for (source, rules) in &sources {
        for (i, raw) in rules.iter().enumerate() {
            let rule_ref = format!("{source} #{}", i + 1);
            let mut issue = |error, reason: String, text: String| {
                issues.push(Issue {
                    error,
                    source: source.clone(),
                    rule_ref: rule_ref.clone(),
                    reason,
                    text,
                });
            };
            if redact(raw) != *raw {
                issue(
                    true,
                    "Rule contains a secret-like credential or token; redact before committing.".to_owned(),
                    redact(raw),
                );
                continue;
            }
            let existing: Vec<Existing> = accepted.iter().map(|(id, text)| Existing { id, text }).collect();
            let check = validate_rule(raw, &existing, None);
            if check.ok() {
                accepted.push((rule_ref, check.text().to_owned()));
            } else {
                let duplicate = matches!(check.conflict, Some((ConflictKind::Duplicate, _)));
                issue(!duplicate, check.errors.join("; "), raw.clone());
            }
        }
    }
    Verification {
        root: root.display().to_string(),
        total: sources.iter().map(|(_, r)| r.len()).sum(),
        sources: sources.iter().map(|(name, r)| (name.clone(), r.len())).collect(),
        valid: accepted.len(),
        issues,
    }
}
