//! `reflector hook <event> [--platform <harness>]` reads the hook payload as JSON on stdin and
//! prints the hook's JSON response. `reflector <command>` is the CLI (`reflector help`).

use std::io::{IsTerminal, Read, Write};
use std::panic;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use reflector::cli;
use reflector::harness;
use reflector::hooks::detect_platform;
use reflector::state::{current_dir, Store};

fn read_stdin() -> String {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return String::new();
    }
    let mut data = Vec::new();
    let _ = stdin.lock().read_to_end(&mut data);
    String::from_utf8_lossy(&data).into_owned()
}

/// Standard input, or nothing if it does not end in time. Some tool runners leave it open, and a
/// bare `reflector` must not wait for them.
fn read_stdin_within(limit: Duration) -> Option<String> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || send.send(read_stdin()));
    receive.recv_timeout(limit).ok()
}

fn debug_enabled() -> bool {
    std::env::var_os("REFLECTOR_DEBUG").is_some_and(|v| !v.is_empty())
}

/// Claude Code before 2.1.139 ignores the `args` of a hook and starts the program bare, so a hook
/// payload on standard input is recognised by its event name.
fn event_of(raw: &str) -> Option<&'static str> {
    let input: serde_json::Value = serde_json::from_str(raw).ok()?;
    input.get("session_id")?;
    Some(match input.get("hook_event_name")?.as_str()? {
        "SessionStart" => "session-start",
        "UserPromptSubmit" => "user-prompt",
        "PreToolUse" => "pre-tool",
        "PostToolUse" | "PostToolUseFailure" => "post-tool",
        "Stop" => "stop",
        "SubagentStart" => "subagent-start",
        "SubagentStop" => "subagent-stop",
        "SessionEnd" => "session-end",
        _ => return None,
    })
}

/// Hooks always exit 0: a Reflector bug must never block the agent.
fn hook(name: &str, args: &[String], raw: Option<String>) {
    let flag = args
        .iter()
        .position(|a| a == "--platform")
        .and_then(|i| args.get(i + 1));
    let platform = detect_platform(flag.map(String::as_str));
    if !debug_enabled() {
        panic::set_hook(Box::new(|_| {}));
    }
    let outcome = panic::catch_unwind(|| -> Result<(), String> {
        let raw = raw.unwrap_or_else(read_stdin);
        if raw.trim().is_empty() {
            return Ok(());
        }
        let input = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if let Some(out) = harness::run(&Store::from_env(), name, &input, &platform).map_err(|e| e.to_string())? {
            writeln!(std::io::stdout(), "{out}").map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    if let Ok(Err(e)) = outcome {
        if debug_enabled() {
            eprintln!("reflector {name}: {e}");
        }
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
        let raw = read_stdin_within(Duration::from_secs(2)).unwrap_or_default();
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
