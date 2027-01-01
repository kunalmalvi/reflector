//! `reflector install <harness>`: wires Reflector into the harnesses that have no plugin system it
//! can use. Each gets the hooks in its own configuration format, pointing at a copy of this binary
//! in `~/.reflector/bin`. Existing settings are kept, and `uninstall` removes only Reflector's.
//! Every change to a harness is worked out and checked first ([`plan`]), then made together.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::harness;

mod doc;
mod edit;
mod files;
mod own;
mod yaml;

use doc::{Node, Style, BOM};
use files::{Action, Edit, Record};
use own::Kind;

/// Harnesses that install plugins themselves: the name, how to add Reflector, how to remove it.
const NATIVE: &[(&str, &str, &str)] = &[
    (
        "claude",
        "In Claude Code, run:\n  /plugin marketplace add kunalmalvi/reflector\n  /plugin install reflector@reflector",
        "In Claude Code, run:\n  /plugin uninstall reflector@reflector",
    ),
    (
        "codex",
        "In a terminal, run:\n  codex plugin marketplace add kunalmalvi/reflector\n  codex plugin add reflector@reflector",
        "In a terminal, run:\n  codex plugin remove reflector@reflector",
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
    /// Empty if the environment does not say.
    pub home: PathBuf,
    pub path: Vec<PathBuf>,
    pub windows: bool,
    vars: Vec<(String, OsString)>,
}

/// A relative directory in a configuration would mean another one wherever the harness is started.
fn absolute(path: &OsStr) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path))
}

impl Places {
    pub fn from_env() -> Places {
        // `vars` would panic on a value that is not UTF-8, wherever it is.
        let vars: Vec<(String, OsString)> = std::env::vars_os()
            .filter(|(_, v)| !v.is_empty())
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v)))
            .collect();
        let home = vars
            .iter()
            .find(|(k, _)| k == if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(|(_, v)| absolute(v))
            .unwrap_or_default();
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
        self.vars.iter().find(|(k, _)| k == name).map(|(_, v)| absolute(v))
    }

    fn or_home(&self, var: &str, rest: &str) -> PathBuf {
        self.var(var).unwrap_or_else(|| self.home.join(rest))
    }

    /// Where `install` keeps the program and the record of what it created.
    fn own_dir(&self) -> PathBuf {
        self.or_home("REFLECTOR_HOME", ".reflector")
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
        let on_path = self.path.iter().any(|dir| {
            target.programs.iter().any(|program| {
                dir.join(program).is_file()
                    || (self.windows
                        && ["exe", "cmd", "bat"]
                            .iter()
                            .any(|e| dir.join(program).with_extension(e).is_file()))
            })
        });
        on_path
            || match target.name {
                // Their directories are shared with others.
                "antigravity" | "goose" => false,
                // Antigravity's files are in Gemini's directory, so those alone say nothing of Gemini.
                "gemini" => fs::read_dir(self.config_dir("gemini")).is_ok_and(|entries| {
                    let names: Vec<OsString> = entries.flatten().map(|e| e.file_name()).collect();
                    names.is_empty()
                        || names.iter().any(|name| {
                            let name = name.to_string_lossy();
                            name != "config" && !name.starts_with("antigravity")
                        })
                }),
                name => self.config_dir(name).is_dir(),
            }
    }

    /// The copy of the binary that configurations point at.
    pub fn binary(&self) -> PathBuf {
        let name = if self.windows { "reflector.exe" } else { "reflector" };
        self.own_dir().join("bin").join(name)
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
/// would. This command always succeeds, except that before a tool call the status Reflector gives to
/// refuse one (2) gets through. Not on Windows, where that has not been tried.
fn never_failing(places: &Places, binary: &Path, args: &str) -> io::Result<String> {
    if !places.windows {
        let keeps = if args.starts_with("hook pre-tool ") {
            "[ $? -ne 2 ] || exit 2"
        } else {
            "true"
        };
        return Ok(format!("{} || {keeps}", command(places, Shell::Posix, binary, args)?));
    }
    // Which shell runs it on Windows is not documented: this starts in cmd and in PowerShell.
    let path = plain_path(binary)?.replace('/', "\\");
    Ok(format!("cmd /c \"{path} {args} & exit /b 0\""))
}

// ---------------------------------------------------------------- what each harness gets

/// What an install or uninstall does to one file.
enum Change {
    /// A file that is Reflector's alone.
    Own(PathBuf, String, Kind),
    /// A settings file shared with the user, and what Reflector adds to it.
    Shared(PathBuf, Value),
}

/// A command or skill that makes `/reflector` work.
fn command_file(path: PathBuf, text: &str) -> Change {
    Change::Own(path, own::marked(text), Kind::Command)
}

/// A file of hooks that holds nothing but Reflector's.
fn hooks_file(path: PathBuf, hooks: &Value) -> Change {
    Change::Own(path, pretty(hooks), Kind::Hooks)
}

/// A plugin, with the harness name and binary path filled in.
fn plugin_file(path: PathBuf, source: &str, name: &str, binary: &Path) -> Change {
    let text = source
        .replace("__REFLECTOR_BINARY__", &json!(binary.to_string_lossy()).to_string())
        .replace("__REFLECTOR_PLATFORM__", &json!(name).to_string());
    Change::Own(path, text, Kind::Plugin)
}

fn pretty(value: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(value).unwrap_or_default())
}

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
    Ok(command_file(
        skills.join("reflector").join("SKILL.md"),
        &format!(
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
                command_file(
                    dir.join("commands").join("reflector.toml"),
                    &format!("description = \"{ABOUT}\"\nprompt = \"/reflector {{{{args}}}}\"\n"),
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
            vec![hooks_file(
                dir.join("hooks").join("reflector.json"),
                &json!({ "version": 1, "hooks": hooks }),
            )]
        }
        "qwen" => vec![
            // Qwen starts the program itself when given `args`, so Windows quoting cannot get in the way.
            Change::Shared(dir.join("settings.json"), direct(binary, name, CLAUDE_EVENTS, 10)),
            command_file(
                dir.join("commands").join("reflector.md"),
                &format!("---\ndescription: {ABOUT}\n---\n/reflector {{{{args}}}}\n"),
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
                command_file(
                    dir.join("commands").join("reflector.md"),
                    &format!("---\ndescription: {ABOUT}\n---\n/reflector $ARGUMENTS\n"),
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
                    Kind::Manifest,
                ),
                hooks_file(
                    plugin.join("hooks").join("hooks.json"),
                    &nested(places, Shell::Posix, binary, name, &events, 10)?,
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
                command_file(
                    dir.join("commands").join("reflector.md"),
                    &format!("Run this with the bash tool and show its output exactly, with no other commentary. Replace an empty argument with `status`:\n\n{cli}\n"),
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
                hooks_file(
                    dir.join("hooks").join("reflector.json"),
                    &nested(places, Shell::Pwsh, binary, name, &events, 10)?,
                ),
                // Grok rejects a slash command it does not know.
                command_file(
                    dir.join("commands").join("reflector.md"),
                    &format!("---\ndescription: {ABOUT}\n---\n/reflector $ARGUMENTS\n"),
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
            let block = yaml::hermes_block(|hook| run(Shell::Cmd, hook))?;
            let program = command(places, Shell::Cmd, binary, "<instruction>")?;
            vec![
                // Hermes rejects a slash command it does not know; a skill makes one.
                command_file(
                    dir.join("skills").join("reflector").join("SKILL.md"),
                    &format!(
                        "---\nname: reflector\ndescription: {ABOUT}\n---\nReflector's hook has normally run the command already. If your context has a `[Reflector]` message with its output, show that output in a code block and stop. Otherwise run this with the terminal tool, with `status` for an empty instruction, and show the output:\n\n{program}\n"
                    ),
                ),
                Change::Shared(dir.join("config.yaml"), Value::String(block)),
            ]
        }
        "opencode" => vec![plugin_file(
            dir.join("plugins").join("reflector.js"),
            include_str!("../plugins/opencode.js"),
            name,
            binary,
        )],
        "kilo" => vec![plugin_file(
            dir.join("plugin").join("reflector.js"),
            include_str!("../plugins/opencode.js"),
            name,
            binary,
        )],
        "pi" => vec![plugin_file(
            dir.join("extensions").join("reflector.js"),
            include_str!("../plugins/pi.js"),
            name,
            binary,
        )],
        "openclaw" => {
            let plugin_dir = dir.join("extensions").join("reflector");
            let config = places
                .var("OPENCLAW_CONFIG_PATH")
                .unwrap_or_else(|| dir.join("openclaw.json"));
            vec![
                plugin_file(
                    plugin_dir.join("index.js"),
                    include_str!("../plugins/openclaw/index.js"),
                    name,
                    binary,
                ),
                Change::Own(
                    plugin_dir.join("openclaw.plugin.json"),
                    include_str!("../plugins/openclaw/openclaw.plugin.json").to_owned(),
                    Kind::Manifest,
                ),
                Change::Own(
                    plugin_dir.join("package.json"),
                    include_str!("../plugins/openclaw/package.json").to_owned(),
                    Kind::Manifest,
                ),
                Change::Shared(
                    config,
                    json!({ "enabled": true, "hooks": { "allowConversationAccess": true } }),
                ),
            ]
        }
        "cline" => vec![plugin_file(
            dir.join("plugins").join("reflector.js"),
            include_str!("../plugins/cline.js"),
            name,
            binary,
        )],
        "deepseek" => {
            let file = dir.join("plugins").join("reflector.mjs");
            let patch = yaml::deepseek_block(&file.to_string_lossy());
            vec![
                plugin_file(file, include_str!("../plugins/deepseek.mjs"), name, binary),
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
                command_file(
                    dir.join("commands").join("reflector.md"),
                    &format!("Run this with your terminal tool and show its output in a code block, with no other commentary. The words after `/reflector` are the arguments; use `status` when there are none.\n\n{cli}\n"),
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
                hooks_file(
                    dir.join("hooks").join("reflector.json"),
                    &json!({ "version": "v1", "hooks": hooks }),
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
                command_file(
                    dir.join("commands").join("reflector.md"),
                    &format!("---\ndescription: {ABOUT}\n---\nRun this with your shell tool and show its output in a code block, with no other commentary. Use `status` when there are no arguments.\n\n{cli}\n"),
                ),
            ]
        }
        "amp" => vec![
            plugin_file(
                dir.join("plugins").join("reflector.ts"),
                include_str!("../plugins/amp.ts"),
                name,
                binary,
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
                command_file(
                    dir.join("commands").join("reflector.md"),
                    &format!("---\ndescription: {ABOUT}\n---\nReflector's hook has normally run the command already. If your context has a `[Reflector]` message with its output, show that output in a code block and stop. Otherwise run this with your shell tool, with `status` when there are no arguments, and show the output:\n\n{cli}\n"),
                ),
            ]
        }
        _ => Vec::new(),
    })
}

// ---------------------------------------------------------------- planning

/// Adds or removes Reflector's part of the JSON in `text`. Returns the new text, and a remark for the
/// user.
fn edit_json(
    text: &str,
    install: bool,
    name: &str,
    change: impl FnOnce(&mut Node) -> Result<Option<String>, String>,
) -> Result<(String, Option<String>), String> {
    let body = text.strip_prefix(BOM).unwrap_or(text);
    let parsed = if body.trim().is_empty() {
        Some(Node::Object(Vec::new()))
    } else {
        Node::parse(body).filter(|doc| doc.members().is_some())
    };
    let Some(mut doc) = parsed else {
        if install {
            return Err("It is not plain JSON (comments or a syntax error)".to_owned());
        }
        // There is nothing to remove from a file that does not mention Reflector. OpenClaw's entry
        // is a name; everywhere else it is a command.
        if !text.contains("reflector") || (name != "openclaw" && !text.contains("--platform")) {
            return Ok((text.to_owned(), None));
        }
        return Err(
            "It is not plain JSON (comments or a syntax error). Remove Reflector's entries by hand and run this again"
                .to_owned(),
        );
    };
    let before = doc.clone();
    let mut remark = change(&mut doc)?;
    let after = if doc == before {
        text.to_owned()
    } else {
        Style::of(text).render(&doc)
    };
    if !install && runs_reflector(&after, name) {
        remark = Some("it still runs Reflector in a way `install` did not write; remove that by hand".to_owned());
    }
    Ok((after, remark))
}

/// The new content of the shared file at `path`.
fn edited(
    name: &str,
    path: &Path,
    text: &str,
    addition: &Value,
    install: bool,
) -> Result<(String, Option<String>), String> {
    let block = addition.as_str().unwrap_or_default();
    match name {
        "hermes" => yaml::edit(yaml::Kind::Hermes, text, block, install).map(|after| (after, None)),
        "deepseek" => yaml::edit(yaml::Kind::DeepSeek, text, block, install).map(|after| (after, None)),
        _ => edit_json(text, install, name, |root| {
            // OpenHands, and Droid in `hooks.json`, read the events at the top level too. A wrapper
            // added to such a file would hide the user's own hooks.
            let flat = root.get("hooks").is_none()
                && match name {
                    "openhands" => root.members().is_some_and(|m| !m.is_empty()),
                    "droid" => path.file_name().is_some_and(|file| file == "hooks.json"),
                    _ => false,
                };
            match name {
                "openclaw" => return edit::openclaw(root, addition, install),
                "antigravity" => edit::antigravity(root, addition, install),
                "cursor" => edit::cursor(root, addition, install),
                _ if flat => edit::flat_hooks(root, addition, install, name),
                _ => edit::hooks(root, addition, install, name),
            }
            .map(|()| None)
        }),
    }
}

/// Whether a shared file with this content holds nothing.
fn blank(name: &str, text: &str) -> bool {
    if yaml::blank(text) {
        return true;
    }
    Node::parse(text.trim_start_matches(BOM)).is_some_and(|doc| {
        doc.members().is_some_and(|members| {
            members.iter().all(|m| {
                name == "cursor"
                    && (m.key == "version" || (m.key == "hooks" && m.value.members().is_some_and(Vec::is_empty)))
            })
        })
    })
}

/// Whether a file that is not as `install` left it still runs Reflector.
fn runs_reflector(text: &str, name: &str) -> bool {
    Node::parse(text.trim_start_matches(BOM)).is_some_and(|doc| own::contains_hook(&doc, name))
        || text.contains(&format!("const PLATFORM = \"{name}\""))
        // The program itself being run, not a path that has the word in it.
        || text.lines().any(|line| {
            let marker = format!("--platform {name}");
            line.split_once(&marker).is_some_and(|(before, _)| {
                re!(r#"(?i)(?:^|[/\\"' \t])reflector(?:\.exe)?\\*["']?[ \t]+hook[ \t]+[a-z-]+[ \t]+$"#).is_match(before)
            })
        })
}

/// Whether a shared file already has something of Reflector's.
fn holds_reflector(name: &str, text: &str) -> bool {
    match name {
        "hermes" => yaml::mentions(yaml::Kind::Hermes, text),
        "deepseek" => yaml::marked(yaml::Kind::DeepSeek, text),
        "openclaw" => Node::parse(text.trim_start_matches(BOM)).is_some_and(|doc| edit::openclaw_entry(&doc)),
        _ => runs_reflector(text, name),
    }
}

/// What installing or uninstalling one harness will do.
#[derive(Default)]
struct Plan {
    actions: Vec<Action>,
    /// The files that get, or hold, something of Reflector's.
    files: Vec<PathBuf>,
    /// Every file looked at, to tidy the directories above them.
    seen: Vec<PathBuf>,
    notes: Vec<String>,
}

impl Plan {
    /// A file that is Reflector's alone. Returns whether a file the harness needs is the user's.
    fn own(&mut self, path: &Path, expected: &str, kind: Kind, name: &str, install: bool) -> io::Result<bool> {
        self.seen.push(path.to_path_buf());
        let found = match fs::read(path) {
            Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
        };
        let ours = found.as_deref().map(|found| own::owns(found, expected, kind, name));
        if ours == Some(false) {
            let shown = path.display();
            if kind.essential() && install {
                return Err(io::Error::other(format!(
                    "{shown} is not Reflector's, or was changed since Reflector wrote it. It was left unchanged and nothing was installed. Move it elsewhere and run this again."
                )));
            }
            if kind.essential() && found.is_some_and(|found| runs_reflector(&found, name)) {
                return Err(io::Error::other(format!(
                    "{shown} was changed since Reflector wrote it and still runs it. Nothing was removed. Move your changes elsewhere, delete the file and run this again."
                )));
            }
            self.notes.push(format!("left {shown} alone: it is not Reflector's"));
            return Ok(kind.essential());
        }
        if install {
            self.files.push(path.to_path_buf());
            if found.as_deref() != Some(expected) {
                self.actions.push(Action {
                    path: path.to_path_buf(),
                    shared: false,
                    edit: Edit::Write {
                        text: expected.to_owned(),
                        backup: false,
                    },
                });
            }
        } else if found.is_some() {
            self.files.push(path.to_path_buf());
            self.actions.push(Action {
                path: path.to_path_buf(),
                shared: false,
                edit: Edit::Remove,
            });
        }
        Ok(false)
    }

    /// A settings file shared with the user.
    fn shared(&mut self, name: &str, path: &Path, addition: &Value, install: bool, record: &Record) -> io::Result<()> {
        self.seen.push(path.to_path_buf());
        let before = files::read(path)?;
        if !install && before.is_none() {
            return Ok(());
        }
        let text = before.as_deref().unwrap_or_default();
        let (after, remark) = edited(name, path, text, addition, install)
            .map_err(|why| io::Error::other(format!("{} was left unchanged. {why}", path.display())))?;
        if let Some(remark) = remark {
            self.notes.push(format!("{}: {remark}", path.display()));
        }
        if before.is_some() && after == text {
            if install {
                self.files.push(path.to_path_buf());
            }
            return Ok(());
        }
        // A link is the user's doing, so the file behind it stays.
        let link = fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
        // DeepSeek Harness would read an empty file as no list at all, so none is left behind.
        let remove = !install && !link && blank(name, &after) && (name == "deepseek" || record.has_file(path));
        let edit = if remove {
            Edit::Remove
        } else {
            // Worth keeping a copy of, unless all there is in it is Reflector's.
            let backup = !holds_reflector(name, text)
                || edited(name, path, text, addition, false).map_or(true, |(rest, _)| !blank(name, &rest));
            Edit::Write { text: after, backup }
        };
        self.files.push(path.to_path_buf());
        self.actions.push(Action {
            path: path.to_path_buf(),
            shared: true,
            edit,
        });
        Ok(())
    }
}

/// Works out every change for one harness and checks that it can be made. Nothing is written.
fn plan(places: &Places, name: &str, install: bool, record: &Record) -> io::Result<Plan> {
    // Removing needs no command, so a path that a shell would rewrite is no obstacle.
    let binary = if install {
        places.binary()
    } else {
        PathBuf::from("reflector")
    };
    if install && binary.to_str().is_none() {
        return Err(io::Error::other(format!(
            "{} is not UTF-8, which a configuration cannot hold. Set REFLECTOR_HOME to another directory.",
            binary.display()
        )));
    }
    let changes = changes(places, name, &binary)?;
    let mut plan = Plan::default();
    let mut theirs = false;
    for change in &changes {
        if let Change::Own(path, text, kind) = change {
            theirs |= plan.own(path, text, *kind, name, install)?;
        }
    }
    for change in &changes {
        let Change::Shared(path, addition) = change else {
            continue;
        };
        match name {
            // These settings may then be for a plugin of the user's, of the same name.
            "openclaw" | "deepseek" if !install && theirs => {}
            // With the plugin's files gone, only an entry that reads as `install` wrote it.
            "openclaw"
                if !install
                    && plan.files.is_empty()
                    && !files::read(path)?.is_some_and(|text| holds_reflector(name, &text)) => {}
            // Droid ignores the hooks in `settings.json` once there is a `hooks.json`. Reflector never
            // creates that file, so as not to hide the user's hooks, and joins it where it exists.
            "droid" => {
                let hooks = path.with_file_name("hooks.json");
                let moved = hooks.exists();
                plan.shared(name, path, addition, install && !moved, record)?;
                if moved {
                    plan.shared(name, &hooks, addition, install, record)?;
                }
            }
            _ => plan.shared(name, path, addition, install, record)?,
        }
    }
    for action in &plan.actions {
        files::check(action)?;
    }
    // Install: a plugin before the settings that name it. Uninstall: the settings first.
    plan.actions.sort_by_key(|action| action.shared == install);
    Ok(plan)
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

fn check_home(places: &Places) -> io::Result<()> {
    if places.home.as_os_str().is_empty() {
        let name = if places.windows { "USERPROFILE" } else { "HOME" };
        return Err(io::Error::other(format!(
            "{name} is not set, so there is no telling where the harnesses keep their settings. Nothing was changed."
        )));
    }
    Ok(())
}

/// Carries out a plan, and keeps the record of what was created.
fn apply(places: &Places, source: &Path, install: bool, plan: &Plan) -> io::Result<()> {
    let record_path = places.own_dir().join("install.json");
    let mut record = Record::load(&record_path);
    let created: Vec<&Path> = plan
        .actions
        .iter()
        .filter(|a| a.shared && !a.path.exists())
        .map(|a| a.path.as_path())
        .collect();
    if install {
        copy_binary(places, source).map_err(|e| io::Error::new(e.kind(), format!("copying the program: {e}")))?;
    }
    let made = files::execute(&plan.actions)?;
    let text = |path: &Path| path.to_str().map(str::to_owned);
    if install {
        record.files.extend(created.into_iter().filter_map(text));
        record.dirs.extend(made.iter().filter_map(|dir| text(dir)));
    } else {
        // Folders named after Reflector that held its files were its own, also from before there
        // was a record; `remove_dir` leaves any that hold more.
        let named = |dir: &Path| dir.file_name().is_some_and(|n| n == "reflector");
        for action in plan.actions.iter().filter(|a| !a.shared) {
            for dir in action.path.ancestors().skip(1) {
                let ours = named(dir) || (dir.ends_with("hooks") && dir.parent().is_some_and(named));
                if !ours || fs::remove_dir(dir).is_err() {
                    break;
                }
            }
        }
        for path in &plan.seen {
            if let Some(path) = text(path) {
                record.files.remove(&path);
            }
            record.prune(path);
        }
    }
    // Without the record an uninstall only leaves more behind, so failing to keep it is no failure.
    let _ = record.save(&record_path);
    Ok(())
}

/// Wires Reflector into one harness, or removes it: the files concerned, and remarks for the user.
/// With `dry_run`, the files are described and left as they are.
fn run(
    places: &Places,
    name: &str,
    source: &Path,
    install: bool,
    dry_run: bool,
) -> io::Result<(Vec<String>, Vec<String>)> {
    check_home(places)?;
    let record = Record::load(&places.own_dir().join("install.json"));
    let plan = plan(places, name, install, &record)?;
    let files = if dry_run {
        let copy = install.then(|| format!("copy    this program to {}", places.binary().display()));
        let changes = plan
            .actions
            .iter()
            .map(|a| format!("{:<7} {}", a.verb(), a.path.display()));
        copy.into_iter().chain(changes).collect()
    } else {
        apply(places, source, install, &plan)?;
        plan.files.iter().map(|f| f.display().to_string()).collect()
    };
    Ok((files, plan.notes))
}

/// Wires Reflector into one harness, or removes it. `source` is the binary to copy.
pub fn set_up(places: &Places, name: &str, source: &Path, install: bool) -> io::Result<Vec<String>> {
    run(places, name, source, install, false).map(|(files, _)| files)
}

fn target(name: &str) -> Option<&'static Target> {
    TARGETS.iter().find(|t| t.name == name)
}

/// Whether anything of Reflector's is in the harness's files.
fn installed(places: &Places, name: &str) -> bool {
    let Ok(changes) = changes(places, name, Path::new("reflector")) else {
        return false;
    };
    let read = |path: &Path| {
        fs::read(path)
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    };
    // For OpenClaw the plugin's files tell: the entry may be for a plugin of the user's.
    let wired = |path: &Path| name != "openclaw" && read(path).is_some_and(|text| holds_reflector(name, &text));
    changes.iter().any(|change| match change {
        Change::Own(path, expected, kind) => read(path).is_some_and(|found| {
            own::owns(&found, expected, *kind, name) || (kind.essential() && runs_reflector(&found, name))
        }),
        Change::Shared(path, _) => wired(path) || (name == "droid" && wired(&path.with_file_name("hooks.json"))),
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
    check_home(places).is_ok()
        && files
            .iter()
            .any(|file| fs::read_to_string(places.config_dir(name).join(file)).is_ok_and(|text| text.contains(&flag)))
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
    for (name, ..) in NATIVE {
        lines.push(format!("{name:<13} {:<14} {}", "own plugins", harness::get(name).title));
    }
    lines.push("\nAdd Reflector with \"reflector install <harness>\", or to every harness found with \"reflector install all\".".to_owned());
    lines.join("\n")
}

/// The `harnesses`, `install` and `uninstall` commands: (succeeded, what to print).
pub fn command_line(places: &Places, source: &Path, verb: &str, names: &[String], dry_run: bool) -> (bool, String) {
    // A mistyped `--dry-run` must not turn a look into a change.
    if let Some(option) = names.iter().find(|name| name.starts_with('-')) {
        return (false, format!("Unknown option \"{option}\". Nothing was changed."));
    }
    if let Err(e) = check_home(places) {
        return (false, e.to_string());
    }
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
        return match install {
            true => (false, format!("No harness found.\n\n{}", list(places))),
            false => (
                true,
                "Reflector is not installed in any harness. Nothing to remove.".to_owned(),
            ),
        };
    }
    let mut ok = true;
    let mut lines = Vec::new();
    for name in wanted {
        let title = harness::get(name).title;
        if let Some((_, add, remove)) = NATIVE.iter().find(|(n, ..)| *n == name) {
            lines.push((*if install { add } else { remove }).to_owned());
        } else if target(name).is_none() {
            ok = false;
            lines.push(format!(
                "Unknown harness \"{name}\". Run \"reflector harnesses\" for the list."
            ));
        } else {
            match run(places, name, source, install, dry_run) {
                Ok((files, notes)) => {
                    let done = match (install, dry_run) {
                        (true, false) => "Added to",
                        (false, false) => "Removed from",
                        (true, true) => "Would add to",
                        (false, true) => "Would remove from",
                    };
                    if files.is_empty() {
                        lines.push(format!("{title}: nothing of Reflector's to remove."));
                    } else {
                        lines.push(format!("{done} {title}:"));
                        lines.extend(files.iter().map(|f| format!("  {f}")));
                    }
                    lines.extend(notes.iter().map(|note| format!("  Note: {note}")));
                    if install && !dry_run && name == "hermes" {
                        lines.push("Hermes asks you to approve each command once. A run with no terminal needs --accept-hooks.".to_owned());
                    }
                    if install && !dry_run && name == "kiro" {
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
    if dry_run {
        lines.push("Dry run: nothing was changed.".to_owned());
    } else if ok && install {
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
