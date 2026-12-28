//! `reflector install <harness>`: wires Reflector into the harnesses that have no plugin system it
//! can use. Each gets the hooks in its own configuration format, pointing at a copy of this binary
//! in `~/.reflector/bin`. Existing settings are kept, and `uninstall` removes only Reflector's.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::harness;

/// Harnesses that install plugins themselves.
const NATIVE: &[(&str, &str)] = &[
    (
        "claude",
        "In Claude Code, run:\n  /plugin marketplace add kunalmalvi/reflector\n  /plugin install reflector@reflector",
    ),
    (
        "codex",
        "In a terminal, run:\n  codex plugin marketplace add kunalmalvi/reflector\n  codex plugin add reflector@reflector",
    ),
];

#[derive(Clone, Copy)]
enum Shell {
    /// `sh`, also where a harness brings its own on Windows.
    Posix,
    /// `sh`, or `cmd` on Windows.
    Cmd,
    /// `sh`, or PowerShell on Windows.
    Pwsh,
}

struct Target {
    name: &'static str,
    /// Program names that show the harness is present.
    programs: &'static [&'static str],
}

const TARGETS: &[Target] = &[
    Target {
        name: "gemini",
        programs: &["gemini"],
    },
    Target {
        name: "antigravity",
        programs: &["agy", "antigravity"],
    },
    Target {
        name: "copilot",
        programs: &["copilot"],
    },
    Target {
        name: "qwen",
        programs: &["qwen"],
    },
    Target {
        name: "junie",
        programs: &["junie"],
    },
    Target {
        name: "goose",
        programs: &["goose"],
    },
    Target {
        name: "crush",
        programs: &["crush"],
    },
    Target {
        name: "opencode",
        programs: &["opencode"],
    },
    Target {
        name: "kilo",
        programs: &["kilo", "kilocode"],
    },
    Target {
        name: "pi",
        programs: &["pi"],
    },
];

/// Where things are on this machine. Read once, so tests can point it anywhere.
pub struct Places {
    pub home: PathBuf,
    pub path: Vec<PathBuf>,
    pub windows: bool,
    vars: Vec<(String, String)>,
}

impl Places {
    pub fn from_env() -> Places {
        let vars: Vec<(String, String)> = std::env::vars().filter(|(_, v)| !v.is_empty()).collect();
        let home = vars
            .iter()
            .find(|(k, _)| k == if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(|(_, v)| PathBuf::from(v))
            .unwrap_or_else(std::env::temp_dir);
        let path = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        Places {
            home,
            path,
            windows: cfg!(windows),
            vars,
        }
    }

    pub fn at(home: &Path) -> Places {
        Places {
            home: home.to_path_buf(),
            path: Vec::new(),
            windows: cfg!(windows),
            vars: Vec::new(),
        }
    }

    fn var(&self, name: &str) -> Option<PathBuf> {
        self.vars.iter().find(|(k, _)| k == name).map(|(_, v)| PathBuf::from(v))
    }

    fn or_home(&self, var: &str, rest: &str) -> PathBuf {
        self.var(var).unwrap_or_else(|| self.home.join(rest))
    }

    fn config_home(&self) -> PathBuf {
        self.or_home("XDG_CONFIG_HOME", ".config")
    }

    /// The directory holding the harness's configuration.
    fn config_dir(&self, name: &str) -> PathBuf {
        match name {
            "gemini" => self
                .var("GEMINI_CLI_HOME")
                .unwrap_or_else(|| self.home.clone())
                .join(".gemini"),
            "antigravity" => self.home.join(".gemini").join("config"),
            "copilot" => self.or_home("COPILOT_HOME", ".copilot"),
            "qwen" => self.or_home("QWEN_HOME", ".qwen"),
            "junie" => self.or_home("JUNIE_HOME", ".junie"),
            "goose" => self.home.join(".agents"),
            "crush" => self.var("CRUSH_GLOBAL_CONFIG").unwrap_or_else(|| {
                match self.var("LOCALAPPDATA").filter(|_| self.windows) {
                    Some(local) if self.var("XDG_CONFIG_HOME").is_none() => local.join("crush"),
                    _ => self.config_home().join("crush"),
                }
            }),
            "opencode" => self.config_home().join("opencode"),
            "kilo" => self.config_home().join("kilo"),
            "pi" => self.or_home("PI_CODING_AGENT_DIR", ".pi/agent"),
            _ => self.home.clone(),
        }
    }

    fn detected(&self, target: &Target) -> bool {
        let shared = matches!(target.name, "antigravity" | "goose");
        let on_path = self.path.iter().any(|dir| {
            target.programs.iter().any(|program| {
                dir.join(program).is_file()
                    || (self.windows
                        && ["exe", "cmd", "bat"]
                            .iter()
                            .any(|e| dir.join(program).with_extension(e).is_file()))
            })
        });
        on_path || (!shared && self.config_dir(target.name).is_dir())
    }

    /// The copy of the binary that configurations point at.
    pub fn binary(&self) -> PathBuf {
        let name = if self.windows { "reflector.exe" } else { "reflector" };
        self.or_home("REFLECTOR_HOME", ".reflector").join("bin").join(name)
    }
}

// ---------------------------------------------------------------- the command to run

/// A shell command that starts `binary` with `args`.
fn command(places: &Places, shell: Shell, binary: &Path, args: &str) -> io::Result<String> {
    let mut path = binary.to_string_lossy().into_owned();
    if path.contains(['"', '`', '$', '%', '\n']) {
        return Err(io::Error::other(format!(
            "{path} has characters a shell would rewrite. Set REFLECTOR_HOME to a plainer directory."
        )));
    }
    Ok(match shell {
        Shell::Posix => {
            if places.windows {
                path = path.replace('\\', "/");
            }
            format!("\"{path}\" {args}")
        }
        Shell::Cmd => format!("\"{path}\" {args}"),
        Shell::Pwsh if places.windows => format!("& \"{path}\" {args}"),
        Shell::Pwsh => format!("\"{path}\" {args}"),
    })
}

// ---------------------------------------------------------------- files

/// What an install or uninstall does to one file.
enum Change {
    /// A file that is Reflector's alone.
    Own(PathBuf, String),
    /// A settings file shared with the user; `edit` adds or removes Reflector's part.
    Shared(PathBuf, Value),
}

fn write_atomically(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".reflector-tmp");
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}

fn read_settings(path: &Path) -> io::Result<Value> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(json!({})),
        Err(e) => return Err(e),
    };
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&text)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| {
            io::Error::other(format!(
                "{} is not plain JSON (comments or a syntax error). It was left unchanged.",
                path.display()
            ))
        })
}

fn is_ours(entry: &Value) -> bool {
    let text = entry.to_string();
    text.contains("reflector") && text.contains(" hook ") && text.contains("--platform ")
}

fn settings_are_ours(settings: &Value) -> bool {
    settings
        .get("hooks")
        .and_then(Value::as_object)
        .is_some_and(|events| events.values().filter_map(Value::as_array).flatten().any(is_ours))
}

/// Removes Reflector's entries from `{event: [entry, ...]}` and drops what that leaves empty.
fn strip_hooks(events: &mut Map<String, Value>) {
    for entries in events.values_mut() {
        if let Some(list) = entries.as_array_mut() {
            list.retain(|entry| !is_ours(entry));
        }
    }
    events.retain(|_, v| v.as_array().is_none_or(|a| !a.is_empty()));
}

/// Adds `addition` (`{"hooks": {event: [...]}}`) to the settings, replacing an earlier install.
/// An empty addition removes it.
fn merge(settings: &mut Value, addition: &Value) {
    let Some(root) = settings.as_object_mut() else {
        return;
    };
    let mut events = root
        .get("hooks")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    strip_hooks(&mut events);
    for (event, entries) in addition.get("hooks").and_then(Value::as_object).into_iter().flatten() {
        let list = events.entry(event.clone()).or_insert_with(|| json!([]));
        if let (Some(list), Some(entries)) = (list.as_array_mut(), entries.as_array()) {
            list.extend(entries.iter().cloned());
        }
    }
    if events.is_empty() {
        root.remove("hooks");
    } else {
        root.insert("hooks".to_owned(), Value::Object(events));
    }
}

fn pretty(value: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(value).unwrap_or_default())
}

fn apply(change: &Change, install: bool) -> io::Result<String> {
    match change {
        Change::Own(path, text) => {
            if install {
                write_atomically(path, text)?;
            } else if let Err(e) = fs::remove_file(path) {
                if e.kind() != io::ErrorKind::NotFound {
                    return Err(e);
                }
            }
            Ok(path.display().to_string())
        }
        Change::Shared(path, addition) => {
            if !install && !path.exists() {
                return Ok(path.display().to_string());
            }
            let mut settings = read_settings(path)?;
            let before = settings.clone();
            let empty = json!({});
            merge(&mut settings, if install { addition } else { &empty });
            if settings != before {
                let mut backup = path.as_os_str().to_owned();
                backup.push(".reflector-backup");
                // What the user had before Reflector first touched it.
                if install && path.exists() && !Path::new(&backup).exists() && !settings_are_ours(&before) {
                    fs::copy(path, backup)?;
                }
                write_atomically(path, &pretty(&settings))?;
            }
            Ok(path.display().to_string())
        }
    }
}

// ---------------------------------------------------------------- per harness

/// The hooks of a harness that uses the `{event: [{hooks: [{type, command}]}]}` layout.
fn nested(
    places: &Places,
    shell: Shell,
    binary: &Path,
    name: &str,
    events: &[(&str, &str)],
    timeout: u64,
) -> io::Result<Value> {
    let mut hooks = Map::new();
    for (event, hook) in events {
        let run = command(places, shell, binary, &format!("hook {hook} --platform {name}"))?;
        hooks.insert(
            (*event).to_owned(),
            json!([{ "hooks": [{ "type": "command", "command": run, "timeout": timeout }] }]),
        );
    }
    Ok(json!({ "hooks": hooks }))
}

const CLAUDE_EVENTS: &[(&str, &str)] = &[
    ("SessionStart", "session-start"),
    ("UserPromptSubmit", "user-prompt"),
    ("PreToolUse", "pre-tool"),
    ("PostToolUse", "post-tool"),
    ("PostToolUseFailure", "post-tool"),
    ("Stop", "stop"),
    ("SubagentStart", "subagent-start"),
    ("SubagentStop", "subagent-stop"),
    ("SessionEnd", "session-end"),
];

const ABOUT: &str = "Show or manage the rules Reflector learned";

fn changes(places: &Places, name: &str, binary: &Path) -> io::Result<Vec<Change>> {
    let dir = places.config_dir(name);
    let run = |shell, hook: &str| command(places, shell, binary, &format!("hook {hook} --platform {name}"));
    Ok(match name {
        "gemini" => {
            let events = [
                ("SessionStart", "session-start"),
                ("BeforeAgent", "user-prompt"),
                ("BeforeTool", "pre-tool"),
                ("AfterTool", "post-tool"),
                ("AfterAgent", "stop"),
                ("SessionEnd", "session-end"),
            ];
            vec![
                // Gemini counts hook timeouts in milliseconds.
                Change::Shared(
                    dir.join("settings.json"),
                    nested(places, Shell::Pwsh, binary, name, &events, 10_000)?,
                ),
                Change::Own(
                    dir.join("commands").join("reflector.toml"),
                    format!("description = \"{ABOUT}\"\nprompt = \"/reflector {{{{args}}}}\"\n"),
                ),
            ]
        }
        "antigravity" => {
            let flat = |hook: &str| -> io::Result<Value> {
                Ok(json!({ "type": "command", "command": run(Shell::Cmd, hook)?, "timeout": 10 }))
            };
            let hooks = json!({
                "SessionStart": [flat("session-start")?],
                "PreInvocation": [flat("pre-invocation")?],
                "PreToolUse": [{ "matcher": "*", "hooks": [flat("pre-tool")?] }],
                "PostToolUse": [{ "matcher": "*", "hooks": [flat("post-tool")?] }],
                "Stop": [flat("stop")?],
            });
            // The file is keyed by hook name, so Reflector's entry is one key.
            vec![Change::Shared(dir.join("hooks.json"), json!({ "reflector": hooks }))]
        }
        "copilot" => {
            let mut hooks = Map::new();
            for (event, hook) in CLAUDE_EVENTS {
                let entry = json!({
                    "type": "command",
                    "bash": run(Shell::Posix, hook)?,
                    "powershell": run(Shell::Pwsh, hook)?,
                    "timeoutSec": 10,
                });
                hooks.insert((*event).to_owned(), json!([entry]));
            }
            vec![Change::Own(
                dir.join("hooks").join("reflector.json"),
                pretty(&json!({ "version": 1, "hooks": hooks })),
            )]
        }
        "qwen" => vec![
            Change::Shared(
                dir.join("settings.json"),
                nested(places, Shell::Cmd, binary, name, CLAUDE_EVENTS, 10)?,
            ),
            Change::Own(
                dir.join("commands").join("reflector.md"),
                format!("---\ndescription: {ABOUT}\n---\n/reflector {{{{args}}}}\n"),
            ),
        ],
        "junie" => {
            let events: Vec<(&str, &str)> = CLAUDE_EVENTS
                .iter()
                .copied()
                .filter(|(event, _)| !event.starts_with("Subagent") && *event != "PostToolUseFailure")
                .collect();
            vec![
                Change::Shared(
                    dir.join("config.json"),
                    nested(places, Shell::Cmd, binary, name, &events, 10)?,
                ),
                Change::Own(
                    dir.join("commands").join("reflector.md"),
                    format!("---\ndescription: {ABOUT}\n---\n/reflector $ARGUMENTS\n"),
                ),
            ]
        }
        "goose" => {
            let events: Vec<(&str, &str)> = CLAUDE_EVENTS
                .iter()
                .copied()
                .filter(|(event, _)| !event.starts_with("Subagent"))
                .collect();
            let plugin = dir.join("plugins").join("reflector");
            vec![
                Change::Own(
                    plugin.join("plugin.json"),
                    pretty(&json!({ "name": "reflector", "version": crate::VERSION, "description": ABOUT })),
                ),
                Change::Own(
                    plugin.join("hooks").join("hooks.json"),
                    pretty(&nested(places, Shell::Posix, binary, name, &events, 10)?),
                ),
            ]
        }
        "crush" => {
            let mut hooks = Map::new();
            for (event, hook) in [
                ("SessionStart", "session-start"),
                ("TurnStart", "user-prompt"),
                ("PreToolUse", "pre-tool"),
                ("PostToolUse", "post-tool"),
                ("PostToolUseFailure", "post-tool"),
                ("TurnEnd", "stop"),
                ("SessionEnd", "session-end"),
            ] {
                hooks.insert(
                    event.to_owned(),
                    json!([{ "command": run(Shell::Posix, hook)?, "timeout": 10 }]),
                );
            }
            let cli = command(places, Shell::Posix, binary, "$ARGS")?;
            vec![
                Change::Shared(dir.join("crush.json"), json!({ "hooks": hooks })),
                Change::Own(
                    dir.join("commands").join("reflector.md"),
                    format!("Run this with the bash tool and show its output exactly, with no other commentary. Replace an empty argument with `status`:\n\n{cli}\n"),
                ),
            ]
        }
        "opencode" => vec![Change::Own(
            dir.join("plugins").join("reflector.js"),
            plugin(include_str!("../plugins/opencode.js"), name, binary),
        )],
        "kilo" => vec![Change::Own(
            dir.join("plugin").join("reflector.js"),
            plugin(include_str!("../plugins/opencode.js"), name, binary),
        )],
        "pi" => vec![Change::Own(
            dir.join("extensions").join("reflector.js"),
            plugin(include_str!("../plugins/pi.js"), name, binary),
        )],
        _ => Vec::new(),
    })
}

/// A plugin's source with the harness name and binary path filled in.
fn plugin(source: &str, name: &str, binary: &Path) -> String {
    source
        .replace("__REFLECTOR_BINARY__", &json!(binary.to_string_lossy()).to_string())
        .replace("__REFLECTOR_PLATFORM__", &json!(name).to_string())
}

/// Antigravity's file is keyed by hook name, not by event.
fn apply_named(change: &Change, install: bool) -> io::Result<String> {
    let Change::Shared(path, addition) = change else {
        return apply(change, install);
    };
    if !install && !path.exists() {
        return Ok(path.display().to_string());
    }
    let mut settings = read_settings(path)?;
    let before = settings.clone();
    if let Some(root) = settings.as_object_mut() {
        root.remove("reflector");
        if install {
            root.insert("reflector".to_owned(), addition["reflector"].clone());
        }
    }
    if settings != before {
        write_atomically(path, &pretty(&settings))?;
    }
    Ok(path.display().to_string())
}

fn copy_binary(places: &Places, source: &Path) -> io::Result<PathBuf> {
    let target = places.binary();
    let same = fs::canonicalize(source)
        .ok()
        .zip(fs::canonicalize(&target).ok())
        .is_some_and(|(a, b)| a == b);
    if same {
        return Ok(target);
    }
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = target.with_extension("new");
    fs::copy(source, &temp)?;
    // Windows cannot replace a running program, but can move it aside.
    if places.windows && target.exists() {
        let old = target.with_extension("old");
        let _ = fs::remove_file(&old);
        fs::rename(&target, &old)?;
    }
    fs::rename(&temp, &target)?;
    Ok(target)
}

fn target(name: &str) -> Option<&'static Target> {
    TARGETS.iter().find(|t| t.name == name)
}

fn installed(places: &Places, name: &str) -> bool {
    changes(places, name, &places.binary()).is_ok_and(|changes| {
        changes.iter().any(|change| match change {
            Change::Own(path, _) => path.exists(),
            Change::Shared(path, _) => fs::read_to_string(path)
                .is_ok_and(|text| text.contains(&format!("--platform {name}")) && text.contains("reflector")),
        })
    })
}

/// Wires Reflector into one harness, or removes it. `source` is the binary to copy.
pub fn set_up(places: &Places, name: &str, source: &Path, install: bool) -> io::Result<Vec<String>> {
    let binary = if install {
        copy_binary(places, source)?
    } else {
        places.binary()
    };
    changes(places, name, &binary)?
        .iter()
        .map(|change| {
            if name == "antigravity" {
                apply_named(change, install)
            } else {
                apply(change, install)
            }
        })
        .collect()
}

fn list(places: &Places) -> String {
    let mut lines = vec!["Harness       State          Name".to_owned()];
    for t in TARGETS {
        let state = if installed(places, t.name) {
            "installed"
        } else if places.detected(t) {
            "found"
        } else {
            "-"
        };
        lines.push(format!("{:<13} {state:<14} {}", t.name, harness::get(t.name).title));
    }
    for (name, _) in NATIVE {
        lines.push(format!("{name:<13} {:<14} {}", "own plugins", harness::get(name).title));
    }
    lines.push("\nAdd Reflector with \"reflector install <harness>\", or to every harness found with \"reflector install all\".".to_owned());
    lines.join("\n")
}

/// The `harnesses`, `install` and `uninstall` commands: (succeeded, what to print).
pub fn command_line(places: &Places, source: &Path, verb: &str, names: &[String]) -> (bool, String) {
    if verb == "harnesses" || names.is_empty() {
        return (verb == "harnesses", list(places));
    }
    let install = verb == "install";
    let mut wanted: Vec<&str> = Vec::new();
    for name in names {
        if name == "all" {
            wanted.extend(
                TARGETS
                    .iter()
                    .filter(|t| {
                        if install {
                            places.detected(t)
                        } else {
                            installed(places, t.name)
                        }
                    })
                    .map(|t| t.name),
            );
        } else {
            wanted.push(name);
        }
    }
    if wanted.is_empty() {
        return (false, format!("No harness found.\n\n{}", list(places)));
    }
    let mut ok = true;
    let mut lines = Vec::new();
    for name in wanted {
        let title = harness::get(name).title;
        if let Some((_, how)) = NATIVE.iter().find(|(n, _)| *n == name) {
            lines.push((*how).to_owned());
        } else if target(name).is_none() {
            ok = false;
            lines.push(format!(
                "Unknown harness \"{name}\". Run \"reflector harnesses\" for the list."
            ));
        } else {
            match set_up(places, name, source, install) {
                Ok(files) => {
                    let done = if install { "Added to" } else { "Removed from" };
                    lines.push(format!("{done} {title}:"));
                    lines.extend(files.iter().map(|f| format!("  {f}")));
                }
                Err(e) => {
                    ok = false;
                    lines.push(format!("{title}: {e}"));
                }
            }
        }
    }
    if ok && install {
        lines.push("Restart the harness to load Reflector.".to_owned());
    }
    (ok, lines.join("\n"))
}

/// The program to copy: this one.
pub fn this_binary() -> io::Result<PathBuf> {
    std::env::current_exe().map(|p| {
        // Linux reports a replaced binary as "name (deleted)".
        match p
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|n| n.strip_suffix(" (deleted)"))
        {
            Some(name) => p.with_file_name(name),
            None => p,
        }
    })
}
