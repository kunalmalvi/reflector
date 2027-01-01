//! Command-line interface used by the `/reflector` slash command, the agent and the user.
//! [`run`] never exits the process and never prints, so hooks can reuse it.

mod project;
mod report;
mod session;

use std::io;

use crate::install::{self, Places};
use crate::state::{Meta, MistakeType, Store};
use crate::VERSION;

/// Where a command was issued from.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub cwd: String,
    pub platform: String,
    pub session_id: Option<String>,
}

pub struct Output {
    pub code: i32,
    pub out: String,
}

impl Output {
    pub fn ok(out: impl Into<String>) -> Output {
        Output {
            code: 0,
            out: out.into(),
        }
    }

    /// The command was understood but could not be done.
    pub fn failed(out: impl Into<String>) -> Output {
        Output {
            code: 1,
            out: out.into(),
        }
    }

    /// The command was called wrongly.
    pub fn usage(out: impl Into<String>) -> Output {
        Output {
            code: 2,
            out: out.into(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Flags {
    pub json: bool,
    pub all: bool,
    pub global: bool,
    pub proven: bool,
    pub memory: bool,
    pub dry_run: bool,
    pub session: Option<String>,
    pub limit: usize,
    pub key: Option<String>,
    pub cwd: Option<String>,
}

/// Flags and plain arguments, or the flag whose value is missing. Guessing would let the flag take
/// whatever follows, such as another flag, and so act on the wrong session.
fn parse_args(argv: &[String]) -> Result<(Flags, Vec<String>), String> {
    let mut flags = Flags {
        limit: 30,
        ..Flags::default()
    };
    let mut args = Vec::new();
    let mut it = argv.iter().peekable();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next_if(|v| !v.starts_with("--") && *v != "-s")
                .cloned()
                .ok_or_else(|| format!("{a} needs a value."))
        };
        match a.as_str() {
            "--json" => flags.json = true,
            "--all" => flags.all = true,
            "--global" => flags.global = true,
            "--proven" => flags.proven = true,
            "--memory" => flags.memory = true,
            "--dry-run" => flags.dry_run = true,
            "--session" | "-s" => flags.session = Some(value()?),
            "--limit" => flags.limit = to_int(&value()?).filter(|&n| n > 0).map_or(30, |n| n as usize),
            "--key" => flags.key = Some(value()?),
            "--cwd" => flags.cwd = Some(value()?),
            other => match other.strip_prefix("--session=") {
                Some(id) => flags.session = Some(id.to_owned()),
                None => args.push(other.to_owned()),
            },
        }
    }
    Ok((flags, args))
}

/// Commands whose arguments are prose, in which a word may start with a dash.
const TAKES_TEXT: &[&str] = &["add", "save-rule", "revise", "validate", "record"];

/// Stops a command that asks for something it would not get: `clear --help` and `forget all
/// --dry-run` must not delete.
fn not_understood(name: &str, flags: &Flags, args: &[String]) -> Option<Output> {
    let help_asked = |a: &String| a == "--help" || a == "-h";
    let prose = TAKES_TEXT.contains(&name);
    // Of a command that takes text: an id or a type, and then only the question.
    let leading = usize::from(matches!(name, "save-rule" | "revise" | "record"));
    let only_asks = args.len() <= leading + 1 && args.last().is_some_and(help_asked);
    if args.iter().any(help_asked) && (!prose || only_asks) {
        return Some(Output::ok(help()));
    }
    if let Some(option) = args.iter().find(|a| !prose && a.len() > 1 && a.starts_with('-')) {
        return Some(Output::usage(format!(
            "Unknown option \"{option}\". Nothing was changed."
        )));
    }
    let can_preview = matches!(name, "sync-md" | "install" | "uninstall");
    (flags.dry_run && !can_preview).then(|| Output::usage(format!("\"{name}\" has no --dry-run. Nothing was changed.")))
}

/// Digits only: "3abc" is a typo, not 3.
pub(crate) fn to_int(value: &str) -> Option<i64> {
    (!value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.parse().ok())
        .flatten()
}

pub(crate) fn mistake_type_list() -> String {
    MistakeType::ALL
        .iter()
        .map(|t| t.as_str())
        .collect::<Vec<_>>()
        .join("|")
}

/// Everything a command needs.
pub(crate) struct Command<'a> {
    pub store: &'a Store,
    pub ctx: &'a Context,
    pub flags: Flags,
    pub name: String,
    pub args: Vec<String>,
}

impl Command<'_> {
    pub fn arg(&self, i: usize) -> &str {
        self.args.get(i).map_or("", String::as_str)
    }

    /// The directory a project command acts on.
    pub fn cwd(&self) -> String {
        self.flags
            .cwd
            .clone()
            .or_else(|| Some(self.ctx.cwd.clone()).filter(|c| !c.is_empty()))
            .unwrap_or_else(crate::state::current_dir)
    }

    pub fn resolve_session(&self, cwd: &str, anywhere: bool) -> Option<String> {
        let explicit = self.flags.session.as_deref().or(self.ctx.session_id.as_deref());
        self.store.resolve_session(explicit, cwd, anywhere)
    }

    /// An existing session keeps the directory its hooks recorded, wherever the CLI is run from.
    pub fn meta(&self, session_id: &str) -> Meta {
        let cwd = if self.store.session_exists(session_id) {
            ""
        } else {
            &self.ctx.cwd
        };
        Meta::new(cwd, &self.ctx.platform)
    }
}

pub fn help() -> String {
    format!(
        "Reflector {VERSION}: learns from repeated mistakes within a session.

Usage: reflector <command> [args] [--session <id>] [--json]

Harnesses
  harnesses                   Which AI coding harnesses are on this machine, and where Reflector is
  install <harness|all>       Add Reflector to a harness (gemini, copilot, qwen, opencode, pi, ...)
  uninstall <harness|all>     Remove it again, leaving your other settings
                              (--dry-run: show which files either would change)

Viewing
  status                      Overview: mode, counts, rules, patterns close to the threshold (default)
  list [--all]                Active and proposed rules (--all adds removed and retired ones)
  stats                       Mistake counts per type, every pattern, and rule effectiveness
  log [--limit N]             Full mistake log for this session
  report                      Session report: what went wrong, which rules worked, fixes learned, rules worth keeping
  export [--proven]           Active rules as Markdown, to paste into CLAUDE.md / AGENTS.md (--proven: only rules that worked)
  sync-md [file] [--proven] [--memory] [--dry-run]
                              Add rules to the managed block in CLAUDE.md or AGENTS.md (keeps existing and manual content)
  import <file> [--memory]    Import and validate rules from Markdown (CLAUDE.md/AGENTS.md) or JSON into session/memory

Managing rules
  add \"<rule>\"                Add your own rule (active immediately)
  remove <rN|all>             Remove a rule
  approve <rN|all>            Activate a proposed rule (confirm mode)
  reject <rN>                 Discard a proposed rule
  revise <rN> \"<rule>\"        Replace a rule's text
  validate \"<rule>\"           Check a rule without saving it
  dismiss <pN>                Mark a pattern as a false positive and stop tracking it

Agent use
  save-rule <pN> \"<rule>\"     Save the rule for a pattern (normally done automatically from the reply)
  record <type> \"<what went wrong>\" [--key K]
                              Log a mistake hooks cannot see (types: {types})

Settings (session only unless --global; those marked global always apply everywhere)
  mode [auto|confirm|off]     auto: rules activate at once; confirm: you approve each; off: track only
  enable | disable            Shortcuts for mode auto | mode off
  threshold [N]               Occurrences before a rule is requested for ordinary mistakes (default 3)
  confirm-risky [on|off]      Ask you before a rule the model wrote that deletes, deploys, force pushes or
                              the like, or says the opposite of your words (default on; always global)
  smart [on|off]              Learn sooner when the evidence is strong, and directly from a proven fix (always global)
  track <type> <on|off>       Turn tracking of one mistake type on or off (always global)
  type-threshold <type> <N|default>
                              Per-type threshold, e.g. recall 2 (always global)
  enforce <block|warn|off>    A tool call that breaks a rule is stopped once, warned about, or let be (global)
  preflight <warn|block|off>  Before re-running a call that already failed identically (always global)
  stale-guard <on|off>        Guard against re-editing a file after an edit failure without calling Read first (global)
  thrash <N|off>              Consecutive tool failures before firing a strategy pause circuit breaker (global)
  config                      Show the global config file and values
  clear                       Delete this session's mistakes and rules

Project memory (rules kept for the project and loaded into new sessions, in any harness)
  memory [trusted|on|off]     Show remembered rules, or set what is kept: trusted (default), every proven rule, none (global)
  remember <rN>               Keep a session rule for this project now, without waiting for it to prove itself
  forget <kN|all>             Delete remembered rules for this project
  audit                       Inspect project CLAUDE.md/AGENTS.md sync state, guardrails, and rule health
  verify                      Verify all rules in CLAUDE.md, AGENTS.md, and Project Memory for CI/pre-commit safety
  packs                       List curated starter rule packs and show stacks auto-detected for this repo
  pack install <id|detected> [--memory]
                              Install a starter rule pack (or all detected packs) into session or project memory
  analytics                   Cross-session effectiveness rollup, top failure hotspots, and promotion candidates
  doctor                      Check the installation, state directory and session lookup
  selftest [claude|codex]     Run a scripted session through the hooks in a temp directory

Rule format: When <situation>, always|never <guidance> because <rationale>.",
        types = MistakeType::ALL.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(", ")
    )
}

fn dispatch(mut cmd: Command) -> io::Result<Output> {
    match cmd.name.as_str() {
        "help" | "-h" | "--help" => return Ok(Output::ok(help())),
        "version" | "--version" => return Ok(Output::ok(VERSION)),
        verb @ ("install" | "uninstall" | "harnesses") => {
            let (ok, out) = install::command_line(
                &Places::from_env(),
                &install::this_binary()?,
                verb,
                &cmd.args,
                cmd.flags.dry_run,
            );
            return Ok(if ok { Output::ok(out) } else { Output::failed(out) });
        }
        _ => {}
    }
    // Every other command shows or changes settings, which must not be taken for the defaults.
    if !matches!(cmd.name.as_str(), "doctor" | "selftest") {
        cmd.store.try_load_config()?;
    }
    if let Some(output) = project::run(&cmd)? {
        return Ok(output);
    }
    let cwd = cmd.flags.cwd.clone().unwrap_or_else(|| cmd.ctx.cwd.clone());
    let reads = matches!(
        cmd.name.as_str(),
        "status" | "list" | "stats" | "log" | "export" | "report" | "validate"
    );
    let Some(session_id) = cmd.resolve_session(&cwd, reads) else {
        if let Some(output) = project::global_setting(&cmd)? {
            return Ok(output);
        }
        cmd.store.check_latest()?;
        // Project memory can be written into the project's files before any session has run.
        if cmd.name == "sync-md" && cmd.flags.memory {
            return session::run_without_session(&cmd);
        }
        return Ok(Output::failed(
            "No Reflector session found for this directory. Run the command from the project the agent works in, or pass --session <id>. Run \"reflector doctor\" for details.",
        ));
    };
    // A mistyped id must not look like success, nor start a session that no agent will ever read.
    // In a folder with no session at all, such as where hooks have not run, an id is taken as given.
    let typed = cmd.flags.session.as_deref() == Some(session_id.as_str());
    let unknown = typed
        && cmd.ctx.session_id.as_deref() != Some(session_id.as_str())
        && !cmd.store.session_known(&session_id)
        && (cmd.name == "clear" || cmd.store.resolve_session(None, &cwd, false).is_some());
    if unknown {
        return Ok(Output::failed(format!(
            "No session \"{session_id}\". Nothing was changed. Leave --session out to use this project's latest one."
        )));
    }
    cmd.name = match cmd.name.as_str() {
        "rm" | "delete" => "remove".to_owned(),
        _ => cmd.name,
    };
    let borrowed = reads && !cmd.flags.json && cmd.resolve_session(&cwd, false).is_none();
    let mut output = session::run(&cmd, &session_id)?;
    if borrowed {
        let from = cmd.store.load_state(&session_id, &Meta::default()).home;
        if !from.is_empty() {
            let note = format!("No session for this folder. This is the latest one, from {from}");
            // Kept out of sight in Markdown that may be pasted into a project file.
            let note = if cmd.name == "export" {
                format!("<!-- {note} -->")
            } else {
                note
            };
            output.out = format!("{note}\n{}", output.out);
        }
    }
    Ok(output)
}

/// Runs one command line (without the program name).
pub fn run(store: &Store, argv: &[String], ctx: &Context) -> Output {
    let (flags, mut args) = match parse_args(argv) {
        Ok(parsed) => parsed,
        Err(message) => return Output::usage(message),
    };
    let name = if args.is_empty() {
        "status".to_owned()
    } else {
        args.remove(0).to_lowercase()
    };
    if let Some(output) = not_understood(&name, &flags, &args) {
        return output;
    }
    dispatch(Command {
        store,
        ctx,
        flags,
        name,
        args,
    })
    .unwrap_or_else(|e| Output::failed(format!("reflector: {e}")))
}
