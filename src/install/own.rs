//! What is Reflector's: the hooks it runs and the files it writes. Nothing else is ever changed or
//! removed.

use serde_json::Value;

use super::doc::{Node, BOM};

/// Carried by the commands and skills `install` writes.
const MARK: &str = "Written by `reflector install`. Changes made here are overwritten.";

/// A file that `install` writes and that is Reflector's alone.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// A plugin's source. Every version has said who wrote it in its first lines.
    Plugin,
    /// A command or skill: `/reflector` for the user, not needed for the hooks. It carries the
    /// marker, or is what 1.1.0 and 1.2.0 wrote, which had none.
    Command,
    /// JSON that holds Reflector's hooks and nothing else.
    Hooks,
    /// The JSON that describes a plugin.
    Manifest,
}

impl Kind {
    /// Whether the harness is not wired without this file.
    pub fn essential(self) -> bool {
        self != Kind::Command
    }
}

/// Whether the file holding `found` is Reflector's, where `install` would write `expected`.
pub fn owns(found: &str, expected: &str, kind: Kind, platform: &str) -> bool {
    let found = found.strip_prefix(BOM).unwrap_or(found);
    match kind {
        Kind::Plugin => {
            found.starts_with("// Reflector for ")
                && found
                    .lines()
                    .take(2)
                    .any(|line| line.contains("Written by `reflector install`"))
        }
        Kind::Command => found.lines().any(is_mark) || canonical(found) == canonical(expected),
        Kind::Hooks => Node::parse(found).is_some_and(|doc| only_hooks(&doc, platform)),
        Kind::Manifest => {
            // A later version of the same manifest is still Reflector's.
            let unversioned = |text: &str| {
                let mut value: Value = serde_json::from_str(text).ok()?;
                value.as_object_mut()?.remove("version");
                Some(value)
            };
            unversioned(found).is_some_and(|value| Some(value) == unversioned(expected))
        }
    }
}

fn is_mark(line: &str) -> bool {
    let line = line.trim();
    line.strip_prefix("# ").is_some_and(|rest| rest == MARK)
        || line
            .strip_prefix("<!-- ")
            .and_then(|rest| rest.strip_suffix(" -->"))
            .is_some_and(|rest| rest == MARK)
}

/// A command or skill with the marker, where the harness does not read it as part of the text.
pub fn marked(text: &str) -> String {
    if let Some(rest) = text.strip_prefix("---\n") {
        format!("---\n# {MARK}\n{rest}")
    } else if text.starts_with("description = ") {
        format!("# {MARK}\n{text}")
    } else {
        format!("{text}<!-- {MARK} -->\n")
    }
}

/// The text without the marker, and without the path to the program, which differs between machines.
fn canonical(text: &str) -> String {
    text.lines()
        .filter(|line| !is_mark(line))
        .map(
            |line| match program_and_args(line).filter(|_| line.trim_start_matches("& ").starts_with('"')) {
                Some((program, args)) if is_program(program) => format!("reflector{args}\n"),
                _ => format!("{line}\n"),
            },
        )
        .collect()
}

/// The first word of a shell command, quoted or not, and the rest.
fn program_and_args(line: &str) -> Option<(&str, &str)> {
    // PowerShell runs a quoted path with `&`.
    let line = line.strip_prefix("& ").unwrap_or(line);
    match line.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"'),
        None => line.find(' ').map(|space| line.split_at(space)),
    }
}

fn is_program(path: &str) -> bool {
    matches!(path.rsplit(['/', '\\']).next(), Some("reflector" | "reflector.exe"))
}

/// The event, if the shell command is `reflector hook <event> --platform <platform>` in a form
/// `install` writes.
pub fn hook_event<'a>(command: &'a str, platform: &str) -> Option<&'a str> {
    let mut line = command.trim();
    if let Some(inner) = line
        .strip_prefix("cmd /c \"")
        .and_then(|l| l.strip_suffix(" & exit /b 0\""))
    {
        line = inner;
    }
    let line = ["|| true", "|| [ $? -ne 2 ] || exit 2"]
        .iter()
        .find_map(|end| line.strip_suffix(end))
        .unwrap_or(line);
    let (program, args) = program_and_args(line)?;
    match args.split_whitespace().collect::<Vec<_>>()[..] {
        ["hook", event, "--platform", name] if name == platform && is_program(program) => Some(event),
        _ => None,
    }
}

/// Whether this object is one hook that runs Reflector.
pub fn is_hook(node: &Node, platform: &str) -> bool {
    let text = |key: &str| node.get(key).and_then(Node::text);
    if let Some(command) = text("command") {
        let Some(args) = node.get("args") else {
            return hook_event(&command, platform).is_some();
        };
        // A program started without a shell, with its arguments in a list.
        let args: Vec<Option<String>> = args.items().into_iter().flatten().map(Node::text).collect();
        return is_program(&command)
            && matches!(&args[..], [Some(hook), Some(_), Some(flag), Some(name)]
                if hook == "hook" && flag == "--platform" && name == platform);
    }
    // Copilot takes one command per shell.
    let shells: Vec<String> = ["bash", "powershell"].iter().filter_map(|key| text(key)).collect();
    !shells.is_empty() && shells.iter().all(|command| hook_event(command, platform).is_some())
}

/// Whether anything in here runs Reflector.
pub fn contains_hook(node: &Node, platform: &str) -> bool {
    is_hook(node, platform)
        || match node {
            Node::Object(members) => members.iter().any(|m| contains_hook(&m.value, platform)),
            Node::Array(items) => items.iter().any(|item| contains_hook(item, platform)),
            Node::Scalar(_) => false,
        }
}

/// A hooks file with nothing in it but what Reflector writes.
fn only_hooks(doc: &Node, platform: &str) -> bool {
    let keys = |node: &Node, allowed: &[&str]| {
        node.members()
            .is_some_and(|members| members.iter().all(|m| allowed.contains(&m.key.as_str())))
    };
    fn entry(node: &Node, platform: &str, keys: &dyn Fn(&Node, &[&str]) -> bool) -> bool {
        if let Some(inner) = node.get("hooks") {
            keys(node, &["hooks", "matcher", "metadata"])
                && inner
                    .items()
                    .is_some_and(|items| items.iter().all(|i| entry(i, platform, keys)))
        } else if let Some(action) = node.get("action") {
            keys(node, &["name", "trigger", "action", "timeout"])
                && keys(action, &["type", "command"])
                && is_hook(action, platform)
        } else {
            keys(
                node,
                &["type", "command", "args", "bash", "powershell", "timeout", "timeoutSec"],
            ) && is_hook(node, platform)
        }
    }
    let all = |list: &Node| {
        list.items()
            .is_some_and(|items| items.iter().all(|i| entry(i, platform, &keys)))
    };
    keys(doc, &["version", "hooks"])
        && contains_hook(doc, platform)
        && match doc.get("hooks") {
            Some(Node::Object(events)) => events.iter().all(|m| all(&m.value)),
            Some(list) => all(list),
            None => false,
        }
}
