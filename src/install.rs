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
    Target {
        name: "grok",
        programs: &["grok"],
    },
    Target {
        name: "openhands",
        programs: &["openhands"],
    },
    Target {
        name: "hermes",
        programs: &["hermes"],
    },
    Target {
        name: "openclaw",
        programs: &["openclaw"],
    },
    Target {
        name: "cline",
        programs: &["cline"],
    },
    Target {
        name: "deepseek",
        programs: &["dsh"],
    },
    Target {
        name: "cursor",
        programs: &["cursor", "cursor-agent"],
    },
    Target {
        name: "devin",
        programs: &["devin"],
    },
    Target {
        name: "kiro",
        programs: &["kiro", "kiro-cli"],
    },
    Target {
        name: "augment",
        programs: &["auggie"],
    },
    Target {
        name: "amp",
        programs: &["amp"],
    },
    Target {
        name: "droid",
        programs: &["droid"],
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
            "grok" => self.or_home("GROK_HOME", ".grok"),
            // The CLI reads hooks from the home directory whatever else it keeps elsewhere.
            "openhands" => self.home.join(".openhands"),
            "hermes" => {
                self.var("HERMES_HOME")
                    .unwrap_or_else(|| match self.var("LOCALAPPDATA").filter(|_| self.windows) {
                        Some(local) => local.join("hermes"),
                        None => self.home.join(".hermes"),
                    })
            }
            "openclaw" => self.var("OPENCLAW_STATE_DIR").unwrap_or_else(|| {
                self.var("OPENCLAW_HOME")
                    .unwrap_or_else(|| self.home.clone())
                    .join(".openclaw")
            }),
            "cline" => self.or_home("CLINE_DIR", ".cline"),
            "deepseek" => self.or_home("DSH_HOME", ".dsh"),
            "cursor" => self.home.join(".cursor"),
            "devin" => match self.var("APPDATA").filter(|_| self.windows) {
                Some(data) => data.join("devin"),
                None => self.home.join(".config").join("devin"),
            },
            "kiro" => self.home.join(".kiro"),
            // Auggie's own order.
            "augment" => self
                .var("AUGGIE_CODING_AGENT_DIR")
                .unwrap_or_else(|| self.or_home("AUGMENT_CACHE_DIR", ".augment")),
            "amp" => self.home.join(".config").join("amp"),
            "droid" => self.home.join(".factory"),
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

/// The path, if no shell needs it quoted, with forward slashes: the one form that starts a program in
/// cmd, PowerShell and bash alike.
fn plain_path(binary: &Path) -> io::Result<String> {
    let path = binary.to_string_lossy().replace('\\', "/");
    if path.chars().all(|c| c.is_alphanumeric() || "/:._-~".contains(c)) {
        return Ok(path);
    }
    Err(io::Error::other(format!(
        "{path} would need quoting, which differs between the shells this harness may use. Set REFLECTOR_HOME to a directory without spaces or special characters."
    )))
}

/// A command for a harness that may use one of several shells on Windows. A wrong guess there can end
/// in the exit status that blocks a call.
fn any_shell(places: &Places, binary: &Path, args: &str) -> io::Result<String> {
    if places.windows {
        Ok(format!("{} {args}", plain_path(binary)?))
    } else {
        command(places, Shell::Posix, binary, args)
    }
}

/// Kiro blocks a call or a prompt when its hook exits with anything but 0, as a missing program
/// would. This command always succeeds.
fn never_failing(places: &Places, binary: &Path, args: &str) -> io::Result<String> {
    if !places.windows {
        return Ok(format!("{} || true", command(places, Shell::Posix, binary, args)?));
    }
    // Which shell runs it on Windows is not documented: this starts in cmd and in PowerShell.
    let path = plain_path(binary)?.replace('/', "\\");
    Ok(format!("cmd /c \"{path} {args} & exit /b 0\""))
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
    text.contains("reflector") && text.contains("hook") && text.contains("--platform")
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
            } else {
                // Folders that were only Reflector's go too; `remove_dir` leaves any that hold more.
                let mine = |dir: &&Path| {
                    dir.file_name()
                        .is_some_and(|name| name == "reflector" || name == "hooks")
                };
                for dir in path.ancestors().skip(1).take_while(mine) {
                    if fs::remove_dir(dir).is_err() {
                        break;
                    }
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

/// The hooks of a harness that starts a program with a list of arguments, without a shell.
fn direct(binary: &Path, name: &str, events: &[(&str, &str)], timeout: u64) -> Value {
    let mut hooks = Map::new();
    for (event, hook) in events {
        let entry = json!({
            "type": "command",
            "command": binary.to_string_lossy(),
            "args": ["hook", hook, "--platform", name],
            "timeout": timeout,
        });
        hooks.insert((*event).to_owned(), json!([{ "hooks": [entry] }]));
    }
    json!({ "hooks": hooks })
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

/// A skill that makes `/reflector` work, whether or not the prompt hook has seen the command.
fn skill(places: &Places, skills: PathBuf, shell: Shell, binary: &Path) -> io::Result<Change> {
    let program = command(places, shell, binary, "<instruction>")?;
    Ok(Change::Own(
        skills.join("reflector").join("SKILL.md"),
        format!(
            "---\nname: reflector\ndescription: {ABOUT}\n---\nReflector's hook has normally run the command already. If your context has a `[Reflector]` message with its output, show that output in a code block and stop. Otherwise run this with your shell tool, with `status` for an empty instruction, and show the output:\n\n{program}\n"
        ),
    ))
}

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
            // Qwen starts the program itself when given `args`, so Windows quoting cannot get in the way.
            Change::Shared(dir.join("settings.json"), direct(binary, name, CLAUDE_EVENTS, 10)),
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
        "grok" => {
            // A subagent's start cannot be told anything: Grok ignores what that hook prints.
            let events: Vec<(&str, &str)> = CLAUDE_EVENTS
                .iter()
                .copied()
                .filter(|(event, _)| *event != "SubagentStart")
                .collect();
            // Grok runs hooks in PowerShell on Windows, unless GROK_SHELL says otherwise.
            vec![
                Change::Own(
                    dir.join("hooks").join("reflector.json"),
                    pretty(&nested(places, Shell::Pwsh, binary, name, &events, 10)?),
                ),
                // Grok rejects a slash command it does not know.
                Change::Own(
                    dir.join("commands").join("reflector.md"),
                    format!("---\ndescription: {ABOUT}\n---\n/reflector $ARGUMENTS\n"),
                ),
            ]
        }
        "openhands" => {
            let mut hooks = Map::new();
            // An unknown event name makes OpenHands reject the whole file.
            for (event, hook) in [
                ("SessionStart", "session-start"),
                ("UserPromptSubmit", "user-prompt"),
                ("PreToolUse", "pre-tool"),
                ("PostToolUse", "post-tool"),
                ("Stop", "stop"),
            ] {
                // Python's `shell=True`: `sh`, or `cmd` on Windows.
                let entry = json!({ "type": "command", "command": run(Shell::Cmd, hook)?, "timeout": 10 });
                hooks.insert(event.to_owned(), json!([{ "matcher": "*", "hooks": [entry] }]));
            }
            vec![Change::Shared(dir.join("hooks.json"), json!({ "hooks": hooks }))]
        }
        "hermes" => {
            let mut block = String::from("hooks:\n");
            for (event, hook) in [
                ("on_session_start", "session-start"),
                ("pre_llm_call", "user-prompt"),
                ("pre_tool_call", "pre-tool"),
                ("post_tool_call", "post-tool"),
                ("pre_verify", "stop"),
                ("post_llm_call", "stop"),
            ] {
                // Hermes splits the command itself and starts it without a shell. A JSON string is
                // also a YAML one.
                let command = json!(run(Shell::Cmd, hook)?);
                block.push_str(&format!("  {event}:\n    - command: {command}\n      timeout: 10\n"));
            }
            let program = command(places, Shell::Cmd, binary, "<instruction>")?;
            vec![
                // Hermes rejects a slash command it does not know; a skill makes one.
                Change::Own(
                    dir.join("skills").join("reflector").join("SKILL.md"),
                    format!(
                        "---\nname: reflector\ndescription: {ABOUT}\n---\nReflector's hook has normally run the command already. If your context has a `[Reflector]` message with its output, show that output in a code block and stop. Otherwise run this with the terminal tool, with `status` for an empty instruction, and show the output:\n\n{program}\n"
                    ),
                ),Change::Shared(dir.join("config.yaml"), Value::String(block))]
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
        "openclaw" => {
            let plugin_dir = dir.join("extensions").join("reflector");
            let config = places
                .var("OPENCLAW_CONFIG_PATH")
                .unwrap_or_else(|| dir.join("openclaw.json"));
            vec![
                Change::Own(
                    plugin_dir.join("index.js"),
                    plugin(include_str!("../plugins/openclaw/index.js"), name, binary),
                ),
                Change::Own(
                    plugin_dir.join("openclaw.plugin.json"),
                    include_str!("../plugins/openclaw/openclaw.plugin.json").to_owned(),
                ),
                Change::Own(
                    plugin_dir.join("package.json"),
                    include_str!("../plugins/openclaw/package.json").to_owned(),
                ),
                Change::Shared(
                    config,
                    json!({ "enabled": true, "hooks": { "allowConversationAccess": true } }),
                ),
            ]
        }
        "cline" => vec![Change::Own(
            dir.join("plugins").join("reflector.js"),
            plugin(include_str!("../plugins/cline.js"), name, binary),
        )],
        "deepseek" => {
            let file = dir.join("plugins").join("reflector.mjs");
            // A YAML single-quoted string takes every character but the quote, which is doubled.
            let quoted = file.to_string_lossy().replace('\'', "''");
            let patch = format!("- insert:\n    - id: reflector\n      name: '{quoted}'\n");
            vec![
                Change::Own(file, plugin(include_str!("../plugins/deepseek.mjs"), name, binary)),
                Change::Shared(dir.join("cordis.patch.yml"), Value::String(patch)),
            ]
        }
        "cursor" => {
            let mut hooks = Map::new();
            for (event, hook) in [
                ("sessionStart", "session-start"),
                ("beforeSubmitPrompt", "user-prompt"),
                ("preToolUse", "pre-tool"),
                ("postToolUse", "post-tool"),
                ("postToolUseFailure", "post-tool"),
                // Stop does not say what the agent answered.
                ("afterAgentResponse", "agent-response"),
                ("stop", "stop"),
                ("subagentStop", "subagent-stop"),
                ("sessionEnd", "session-end"),
            ] {
                let command = any_shell(places, binary, &format!("hook {hook} --platform {name}"))?;
                hooks.insert(event.to_owned(), json!([{ "command": command, "timeout": 10 }]));
            }
            let cli = command(places, Shell::Pwsh, binary, "<arguments>")?;
            vec![
                Change::Shared(dir.join("hooks.json"), json!({ "version": 1, "hooks": hooks })),
                Change::Own(
                    dir.join("commands").join("reflector.md"),
                    format!("Run this with your terminal tool and show its output in a code block, with no other commentary. The words after `/reflector` are the arguments; use `status` when there are none.\n\n{cli}\n"),
                ),
            ]
        }
        "devin" => {
            let mut hooks = Map::new();
            // Devin has no event for a failed call or for a subagent.
            for (event, hook) in CLAUDE_EVENTS
                .iter()
                .filter(|(event, _)| !event.starts_with("Subagent") && *event != "PostToolUseFailure")
            {
                let command = any_shell(places, binary, &format!("hook {hook} --platform {name}"))?;
                let entry = json!({ "type": "command", "command": command, "timeout": 10 });
                hooks.insert((*event).to_owned(), json!([{ "hooks": [entry] }]));
            }
            vec![
                Change::Shared(dir.join("config.json"), json!({ "hooks": hooks })),
                skill(places, dir.join("skills"), Shell::Pwsh, binary)?,
            ]
        }
        "kiro" => {
            let hooks = [
                ("SessionStart", "session-start"),
                ("UserPromptSubmit", "user-prompt"),
                ("PreToolUse", "pre-tool"),
                ("PostToolUse", "post-tool"),
                ("Stop", "stop"),
            ]
            .iter()
            .map(|(trigger, hook)| {
                let command = never_failing(places, binary, &format!("hook {hook} --platform {name}"))?;
                Ok(json!({
                    "name": format!("reflector-{hook}"),
                    "trigger": trigger,
                    "action": { "type": "command", "command": command },
                    "timeout": 10,
                }))
            })
            .collect::<io::Result<Vec<Value>>>()?;
            vec![
                Change::Own(
                    dir.join("hooks").join("reflector.json"),
                    pretty(&json!({ "version": "v1", "hooks": hooks })),
                ),
                skill(places, dir.join("skills"), Shell::Pwsh, binary)?,
            ]
        }
        "augment" => {
            let events = [
                ("SessionStart", "session-start"),
                ("PromptSubmit", "user-prompt"),
                ("PreToolUse", "pre-tool"),
                ("PostToolUse", "post-tool"),
                ("Stop", "stop"),
                ("SessionEnd", "session-end"),
            ];
            // Augment counts hook timeouts in milliseconds.
            let mut settings = nested(places, Shell::Cmd, binary, name, &events, 10_000)?;
            // Without this, Stop does not say what the agent answered.
            settings["hooks"]["Stop"][0]["metadata"] = json!({ "includeConversationData": true });
            let cli = command(places, Shell::Pwsh, binary, "$ARGUMENTS")?;
            vec![
                Change::Shared(dir.join("settings.json"), settings),
                Change::Own(
                    dir.join("commands").join("reflector.md"),
                    format!("---\ndescription: {ABOUT}\n---\nRun this with your shell tool and show its output in a code block, with no other commentary. Use `status` when there are no arguments.\n\n{cli}\n"),
                ),
            ]
        }
        "amp" => vec![
            Change::Own(
                dir.join("plugins").join("reflector.ts"),
                plugin(include_str!("../plugins/amp.ts"), name, binary),
            ),
            // Where Amp reads a user's skills.
            skill(
                places,
                places.home.join(".config").join("agents").join("skills"),
                Shell::Pwsh,
                binary,
            )?,
        ],
        "droid" => {
            let events: Vec<(&str, &str)> = CLAUDE_EVENTS
                .iter()
                .copied()
                .filter(|(event, _)| !event.starts_with("Subagent") && *event != "PostToolUseFailure")
                .collect();
            let cli = command(places, Shell::Cmd, binary, "$ARGUMENTS")?;
            vec![
                Change::Shared(
                    dir.join("settings.json"),
                    nested(places, Shell::Cmd, binary, name, &events, 10)?,
                ),
                Change::Own(
                    dir.join("commands").join("reflector.md"),
                    format!("---\ndescription: {ABOUT}\n---\nReflector's hook has normally run the command already. If your context has a `[Reflector]` message with its output, show that output in a code block and stop. Otherwise run this with your shell tool, with `status` when there are no arguments, and show the output:\n\n{cli}\n"),
                ),
            ]
        }
        _ => Vec::new(),
    })
}

/// A plugin's source with the harness name and binary path filled in.
fn plugin(source: &str, name: &str, binary: &Path) -> String {
    source
        .replace("__REFLECTOR_BINARY__", &json!(binary.to_string_lossy()).to_string())
        .replace("__REFLECTOR_PLATFORM__", &json!(name).to_string())
}

/// OpenHands reads either `{"hooks": {...}}` or the events at the top level. A wrapper added to a
/// file of the second kind would hide the user's own hooks, so that kind is edited in place.
fn apply_openhands(change: &Change, install: bool) -> io::Result<String> {
    let Change::Shared(path, addition) = change else {
        return apply(change, install);
    };
    let before = read_settings(path)?;
    let flat = before
        .as_object()
        .is_some_and(|root| !root.is_empty() && !root.contains_key("hooks"));
    if !flat {
        return apply(change, install);
    }
    edit_flat(path, addition, install, "openhands")
}

/// Adds or removes Reflector's entries in a file that has the events at its top level.
fn edit_flat(path: &Path, addition: &Value, install: bool, name: &str) -> io::Result<String> {
    let before = read_settings(path)?;
    let mut settings = before.clone();
    if let Some(events) = settings.as_object_mut() {
        strip_hooks(events);
        let added = addition.get("hooks").and_then(Value::as_object);
        for (event, entries) in added.into_iter().flatten().filter(|_| install) {
            // The file may spell an event `pre_tool_use`; having both spellings is an error.
            let snake = snake_case(event);
            let key = if events.contains_key(&snake) {
                snake
            } else {
                event.clone()
            };
            let list = events.entry(key).or_insert_with(|| json!([]));
            if let (Some(list), Some(entries)) = (list.as_array_mut(), entries.as_array()) {
                list.extend(entries.iter().cloned());
            }
        }
    }
    if settings != before {
        let mut backup = path.as_os_str().to_owned();
        backup.push(".reflector-backup");
        if install && !Path::new(&backup).exists() && !before.to_string().contains(&format!("--platform {name}")) {
            fs::copy(path, backup)?;
        }
        write_atomically(path, &pretty(&settings))?;
    }
    Ok(path.display().to_string())
}

fn snake_case(event: &str) -> String {
    let mut snake = String::new();
    for c in event.chars() {
        if c.is_ascii_uppercase() && !snake.is_empty() {
            snake.push('_');
        }
        snake.push(c.to_ascii_lowercase());
    }
    snake
}

/// Cursor's file also states a version. An empty list of hooks is kept rather than none.
fn apply_cursor(change: &Change, install: bool) -> io::Result<String> {
    let done = apply(change, install)?;
    let Change::Shared(path, _) = change else {
        return Ok(done);
    };
    if path.exists() {
        let mut settings = read_settings(path)?;
        let before = settings.clone();
        if let Some(root) = settings.as_object_mut() {
            root.entry("version").or_insert_with(|| json!(1));
            root.entry("hooks").or_insert_with(|| json!({}));
        }
        if settings != before {
            write_atomically(path, &pretty(&settings))?;
        }
    }
    Ok(done)
}

/// Droid ignores the hooks in `settings.json` once there is a `hooks.json`. Reflector never creates
/// that file, so as not to hide the user's hooks, and joins it where it exists.
fn apply_droid(change: &Change, install: bool) -> io::Result<String> {
    let Change::Shared(path, addition) = change else {
        return apply(change, install);
    };
    let hooks_file = path.with_file_name("hooks.json");
    if !hooks_file.exists() {
        return apply(change, install);
    }
    // An earlier install may be in `settings.json`.
    if fs::read_to_string(path).is_ok_and(|text| text.contains("--platform droid")) {
        apply(change, false)?;
    }
    if read_settings(&hooks_file)?.get("hooks").is_some() {
        apply(&Change::Shared(hooks_file, addition.clone()), install)
    } else {
        edit_flat(&hooks_file, addition, install, "droid")
    }
}

const YAML_BEGIN: &str = "# >>> reflector: added by `reflector install hermes`";
const YAML_END: &str = "# <<< reflector";

/// Hermes keeps its hooks in `config.yaml`. Reflector adds a marked block and never rewrites the
/// rest; a file that already has hooks is left alone.
fn apply_hermes(change: &Change, install: bool) -> io::Result<String> {
    let Change::Shared(path, Value::String(block)) = change else {
        return apply(change, install);
    };
    let before = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut kept = String::new();
    let mut inside = false;
    for line in before.split_inclusive('\n') {
        match line.trim_end() {
            YAML_BEGIN => inside = true,
            YAML_END if inside => inside = false,
            // `hooks: {}` is the empty default; a second `hooks:` key would break the file.
            "hooks: {}" if install && !inside => {}
            _ if !inside => kept.push_str(line),
            _ => {}
        }
    }
    let ours_left = kept.contains("--platform hermes");
    let other_hooks = kept.lines().any(|line| line.starts_with("hooks:"));
    if inside || (install && other_hooks) || (!install && ours_left) {
        return Err(io::Error::other(format!(
            "{} was left unchanged. {}:\n\n{block}",
            path.display(),
            if install {
                "It already has a `hooks:` section; add these events to it"
            } else {
                "Remove Reflector's commands from its `hooks:` section; they are"
            }
        )));
    }
    if install {
        if !kept.is_empty() && !kept.ends_with('\n') {
            kept.push('\n');
        }
        kept.push_str(&format!("{YAML_BEGIN}\n{block}{YAML_END}\n"));
    }
    if kept != before && (install || path.exists()) {
        write_atomically(path, &kept)?;
    }
    Ok(path.display().to_string())
}

/// OpenClaw's settings name the plugins that may run. Reflector adds its own entry, and joins the
/// allow list only if the user already keeps one, since creating it would restrict other plugins.
fn apply_openclaw(change: &Change, install: bool) -> io::Result<String> {
    let Change::Shared(path, entry) = change else {
        return apply(change, install);
    };
    if !install && !path.exists() {
        return Ok(path.display().to_string());
    }
    let before = read_settings(path)?;
    let mut settings = before.clone();
    let Some(root) = settings.as_object_mut() else {
        return Ok(path.display().to_string());
    };
    let plugins = root.entry("plugins").or_insert_with(|| json!({}));
    let Some(plugins) = plugins.as_object_mut() else {
        return Err(io::Error::other(format!(
            "{}: `plugins` is not an object",
            path.display()
        )));
    };
    if let Some(entries) = plugins.entry("entries").or_insert_with(|| json!({})).as_object_mut() {
        if install {
            entries.insert("reflector".to_owned(), entry.clone());
        } else {
            entries.remove("reflector");
        }
    }
    if let Some(allow) = plugins.get_mut("allow").and_then(Value::as_array_mut) {
        let restricted = !allow.is_empty();
        allow.retain(|name| name != "reflector");
        if install && restricted {
            allow.push(json!("reflector"));
        }
    }
    if plugins
        .get("entries")
        .and_then(Value::as_object)
        .is_some_and(Map::is_empty)
    {
        plugins.remove("entries");
    }
    if plugins.is_empty() {
        root.remove("plugins");
    }
    if settings != before {
        let mut backup = path.as_os_str().to_owned();
        backup.push(".reflector-backup");
        if install && path.exists() && !Path::new(&backup).exists() {
            fs::copy(path, backup)?;
        }
        write_atomically(path, &pretty(&settings))?;
    }
    Ok(path.display().to_string())
}

/// DeepSeek Harness reads a YAML list of changes to its setup. Reflector appends a marked item, only
/// to a file whose top level is such a list: a broken file would stop the harness from starting.
fn apply_patch_list(change: &Change, install: bool) -> io::Result<String> {
    let Change::Shared(path, Value::String(block)) = change else {
        return apply(change, install);
    };
    let before = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut kept = String::new();
    let mut inside = false;
    for line in before.split_inclusive('\n') {
        match line.trim_end() {
            YAML_BEGIN => inside = true,
            YAML_END if inside => inside = false,
            _ if !inside => kept.push_str(line),
            _ => {}
        }
    }
    let list = kept
        .lines()
        .all(|line| line.trim().is_empty() || line.starts_with(['-', ' ', '\t', '#']));
    if inside || (install && !list) {
        return Err(io::Error::other(format!(
            "{} was left unchanged because it is not a plain list. Add this item to it:\n\n{block}",
            path.display()
        )));
    }
    if install {
        if !kept.is_empty() && !kept.ends_with('\n') {
            kept.push('\n');
        }
        kept.push_str(&format!("{YAML_BEGIN}\n{block}{YAML_END}\n"));
    }
    if kept != before && (install || path.exists()) {
        // An empty file would be read as no list at all.
        if kept.trim().is_empty() {
            fs::remove_file(path)?;
        } else {
            write_atomically(path, &kept)?;
        }
    }
    Ok(path.display().to_string())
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
            // The flag and name are one string in a shell command, two in a list of arguments.
            Change::Shared(path, _) => fs::read_to_string(path).is_ok_and(|text| {
                let squeezed: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                text.contains("reflector")
                    && (squeezed.contains(&format!("--platform{name}"))
                        || squeezed.contains(&format!("--platform\",\"{name}\"")))
            }),
        })
    })
}

/// Whether `reflector install <name>` has wired the hooks of that harness.
pub fn hooks_installed(places: &Places, name: &str) -> bool {
    let files: &[&str] = match name {
        "grok" => &["hooks/reflector.json"],
        "devin" => &["config.json"],
        "droid" => &["settings.json", "hooks.json"],
        _ => &["hooks.json"],
    };
    let flag = format!("--platform {name}");
    files
        .iter()
        .any(|file| fs::read_to_string(places.config_dir(name).join(file)).is_ok_and(|text| text.contains(&flag)))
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
        .map(|change| match name {
            "antigravity" => apply_named(change, install),
            "openclaw" => apply_openclaw(change, install),
            "deepseek" => apply_patch_list(change, install),
            "openhands" => apply_openhands(change, install),
            "hermes" => apply_hermes(change, install),
            "cursor" => apply_cursor(change, install),
            "droid" => apply_droid(change, install),
            _ => apply(change, install),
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
                    if install && name == "hermes" {
                        lines.push("Hermes asks you to approve each command once. A run with no terminal needs --accept-hooks.".to_owned());
                    }
                    if install && name == "kiro" {
                        lines.push("Kiro CLI reads these hooks in V3 (--v3). Kiro IDE reads hooks only from a project: copy the .json file into its .kiro/hooks folder, unless you also run the CLI there.".to_owned());
                    }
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
