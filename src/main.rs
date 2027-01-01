//! `reflector hook <event> [--platform <harness>]` reads the hook payload as JSON on stdin and
//! prints the hook's JSON response. `reflector <command>` is the CLI (`reflector help`).

use std::io::{ErrorKind, IsTerminal, Read, Write};
use std::panic;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use reflector::cli;
use reflector::harness;
use reflector::hooks::detect_platform;
use reflector::state::{current_dir, Store};

/// How long standard input may stay silent without ending.
const SILENCE: Duration = Duration::from_secs(2);
/// How long all of it may take to arrive.
const ALL_INPUT: Duration = Duration::from_secs(4);

/// Standard input, or nothing if it does not end in time. Some tool runners leave it open, and
/// neither a hook nor a bare `reflector` must wait for them.
fn read_stdin() -> Option<String> {
    if std::io::stdin().is_terminal() {
        return Some(String::new());
    }
    let (send, receive) = mpsc::channel();
    let reader = thread::Builder::new().spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let chunk = match stdin.read(&mut buffer) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Ok(n) if n > 0 => Some(buffer[..n].to_vec()),
                _ => None,
            };
            let last = chunk.is_none();
            if send.send(chunk).is_err() || last {
                break;
            }
        }
    });
    reader.ok()?;
    let started = Instant::now();
    let mut data = Vec::new();
    loop {
        let left = ALL_INPUT.checked_sub(started.elapsed())?;
        match receive.recv_timeout(left.min(SILENCE)).ok()? {
            Some(chunk) => data.extend(chunk),
            None => return Some(String::from_utf8_lossy(&data).into_owned()),
        }
    }
}

/// Replaces `\u` escapes of surrogates that have no partner, as JavaScript writes for a string cut in
/// the middle of an emoji, with the replacement character.
fn without_lone_surrogates(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let unit = |at: usize| {
        let digits = bytes.get(at..at + 6)?.strip_prefix(b"\\u")?;
        u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    };
    let mut out = String::with_capacity(raw.len());
    let (mut copied, mut at) = (0, 0);
    while let Some(found) = raw.get(at..).and_then(|rest| rest.find('\\')) {
        at += found;
        match unit(at) {
            Some(0xD800..=0xDBFF) if matches!(unit(at + 6), Some(0xDC00..=0xDFFF)) => at += 12,
            Some(0xD800..=0xDFFF) => {
                out.push_str(&raw[copied..at]);
                out.push_str("\\ufffd");
                at += 6;
                copied = at;
            }
            // Past the escaped character, so that the second of `\\` does not start an escape.
            _ => at += 2,
        }
    }
    out.push_str(&raw[copied..]);
    out
}

fn parse_payload(raw: &str) -> serde_json::Result<Value> {
    serde_json::from_str(raw).or_else(|e| serde_json::from_str(&without_lone_surrogates(raw)).map_err(|_| e))
}

fn debug_enabled() -> bool {
    std::env::var_os("REFLECTOR_DEBUG").is_some_and(|v| !v.is_empty())
}

/// Claude Code before 2.1.139, and others that run its plugins, ignore the `args` of a hook and start
/// the program bare, so a hook payload on standard input is recognised by its event name.
fn event_of(raw: &str) -> Option<&'static str> {
    let input = parse_payload(raw).ok()?;
    // Cursor names the session and the events its own way. Printing the CLI's text to one of its
    // permission hooks would block the call.
    if input.get("cursor_version").is_none() {
        input.get("session_id")?;
    }
    Some(match input.get("hook_event_name")?.as_str()? {
        "SessionStart" | "sessionStart" => "session-start",
        "UserPromptSubmit" | "beforeSubmitPrompt" => "user-prompt",
        "PreToolUse" | "preToolUse" => "pre-tool",
        "PostToolUse" | "PostToolUseFailure" | "postToolUse" | "postToolUseFailure" => "post-tool",
        "Stop" | "stop" => "stop",
        "SubagentStart" | "subagentStart" => "subagent-start",
        "SubagentStop" | "subagentStop" => "subagent-stop",
        "SessionEnd" | "sessionEnd" => "session-end",
        _ => return None,
    })
}

/// A hook exits 0 whatever goes wrong, so that a Reflector bug never blocks the agent. The one
/// exception is a call refused on purpose on a harness that only listens to the exit status.
fn hook(name: &str, args: &[String], raw: Option<String>) {
    let flag = args
        .iter()
        .position(|a| a == "--platform")
        .and_then(|i| args.get(i + 1));
    let platform = detect_platform(flag.map(String::as_str));
    if !debug_enabled() {
        panic::set_hook(Box::new(|_| {}));
    }
    // A Claude Code hook that Cursor runs is answered as Cursor's, even when it fails.
    let mut answerer = platform.clone();
    let outcome = panic::catch_unwind(panic::AssertUnwindSafe(|| -> Result<Option<String>, String> {
        let raw = raw.or_else(read_stdin).ok_or("standard input did not end")?;
        if raw.trim().is_empty() {
            return Ok(None);
        }
        let input = parse_payload(&raw).map_err(|e| e.to_string())?;
        if input.get("cursor_version").is_some() {
            "cursor".clone_into(&mut answerer);
        }
        harness::run(&Store::from_env(), name, &input, &platform).map_err(|e| e.to_string())
    }));
    if let Ok(Err(e)) = &outcome {
        if debug_enabled() {
            eprintln!("reflector {name}: {e}");
        }
    }
    // Some hooks must be answered even when there was nothing to read, or something went wrong.
    let out = outcome.ok().and_then(Result::ok).flatten();
    if let Some(reason) = out.as_deref().and_then(|out| harness::refusal(&answerer, name, out)) {
        eprintln!("{reason}");
        std::process::exit(2);
    }
    if let Some(out) = out.or_else(|| harness::silence(&answerer, name).map(str::to_owned)) {
        let _ = writeln!(std::io::stdout(), "{out}");
    }
}

fn main() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if args.first().is_some_and(|a| a == "hook") {
        let name = args.get(1).map_or("", String::as_str);
        hook(name, &args, None);
        return;
    }
    if args.is_empty() {
        let raw = read_stdin().unwrap_or_default();
        if let Some(name) = event_of(&raw) {
            hook(name, &args, Some(raw));
            return;
        }
    }
    let ctx = cli::Context {
        cwd: current_dir(),
        platform: detect_platform(None),
        session_id: None,
    };
    let result = cli::run(&Store::from_env(), &args, &ctx);
    // A closed pipe (for example `reflector help | head`) is not an error.
    let _ = writeln!(std::io::stdout(), "{}", result.out);
    std::process::exit(result.code);
}
