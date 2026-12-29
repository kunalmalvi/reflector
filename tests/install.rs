//! `reflector install` and `uninstall` against temporary home directories.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::TempDir;
use reflector::install::{command_line, set_up, Places};
use serde_json::{json, Value};

const HARNESSES: &[&str] = &[
    "gemini",
    "antigravity",
    "copilot",
    "qwen",
    "junie",
    "goose",
    "crush",
    "opencode",
    "kilo",
    "pi",
    "grok",
    "openhands",
    "hermes",
    "openclaw",
    "cline",
    "deepseek",
    "cursor",
    "devin",
    "kiro",
    "augment",
    "amp",
    "droid",
];

fn source(dir: &TempDir) -> PathBuf {
    let path = dir.join("built");
    fs::write(&path, "binary").unwrap();
    path
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .flat_map(|e| {
            if e.path().is_dir() {
                files_under(&e.path())
            } else {
                vec![e.path()]
            }
        })
        .collect()
}

#[test]
fn every_harness_installs_and_uninstalls() {
    for name in HARNESSES {
        let home = TempDir::new();
        let places = Places::at(home.path());
        let written = set_up(&places, name, &source(&home), true).unwrap();
        assert!(!written.is_empty(), "{name}");
        assert_eq!(fs::read_to_string(places.binary()).unwrap(), "binary");
        for file in &written {
            let text = fs::read_to_string(file).unwrap();
            let wired = text.contains("--platform") || text.contains("__") || text.contains("reflector");
            assert!(wired, "{name}: {file}: {text}");
            assert!(!text.contains("__REFLECTOR"), "{name}: placeholders are filled in");
            if file.ends_with(".json") {
                serde_json::from_str::<Value>(&text).unwrap_or_else(|e| panic!("{name}: {file}: {e}"));
            }
        }
        // Twice gives the same files.
        let before: Vec<String> = written.iter().map(|f| fs::read_to_string(f).unwrap()).collect();
        set_up(&places, name, &source(&home), true).unwrap();
        let after: Vec<String> = written.iter().map(|f| fs::read_to_string(f).unwrap()).collect();
        assert_eq!(before, after, "{name}");

        set_up(&places, name, &source(&home), false).unwrap();
        for folder in [
            ".openclaw/extensions/reflector",
            ".agents/plugins/reflector",
            ".hermes/skills/reflector",
            ".config/devin/skills/reflector",
            ".config/agents/skills/reflector",
            ".kiro/skills/reflector",
        ] {
            assert!(!home.join(folder).exists(), "{name}: {folder} left behind");
        }
        for file in files_under(home.path()) {
            let text = fs::read_to_string(&file).unwrap_or_default();
            assert!(!text.contains("--platform"), "{name}: {} still wired", file.display());
            let own = file
                .extension()
                .is_some_and(|e| e == "js" || e == "mjs" || e == "ts" || e == "toml" || e == "md");
            assert!(!own, "{name}: {} left behind", file.display());
        }
    }
}

#[test]
fn a_users_settings_survive_and_are_backed_up() {
    let home = TempDir::new();
    let places = Places::at(home.path());
    let file = home.join(".gemini/settings.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let theirs = json!({
        "theme": "dark",
        "hooks": { "BeforeTool": [{ "hooks": [{ "type": "command", "command": "my-own-check" }] }] },
    });
    fs::write(&file, theirs.to_string()).unwrap();

    set_up(&places, "gemini", &source(&home), true).unwrap();
    let merged: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(merged["theme"], "dark");
    assert_eq!(merged["hooks"]["BeforeTool"].as_array().unwrap().len(), 2);
    let backup = fs::read_to_string(home.join(".gemini/settings.json.reflector-backup")).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&backup).unwrap(), theirs);

    set_up(&places, "gemini", &source(&home), false).unwrap();
    let restored: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(restored, theirs);
}

#[test]
fn cursor_and_droid_keep_the_users_hooks() {
    let home = TempDir::new();
    let places = Places::at(home.path());
    let read = |rel: &str| serde_json::from_str::<Value>(&fs::read_to_string(home.join(rel)).unwrap()).unwrap();
    let cursor = json!({ "version": 1, "hooks": { "stop": [{ "command": "mine.sh" }] } });
    let settings = json!({ "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": "mine" }] }] } });
    for (file, theirs) in [(".cursor/hooks.json", &cursor), (".factory/settings.json", &settings)] {
        fs::create_dir_all(home.join(file).parent().unwrap()).unwrap();
        fs::write(home.join(file), theirs.to_string()).unwrap();
    }

    set_up(&places, "cursor", &source(&home), true).unwrap();
    assert_eq!(read(".cursor/hooks.json")["hooks"]["stop"].as_array().unwrap().len(), 2);
    set_up(&places, "cursor", &source(&home), false).unwrap();
    assert_eq!(read(".cursor/hooks.json"), cursor);

    // A new `hooks.json` would hide the hooks in `settings.json`.
    set_up(&places, "droid", &source(&home), true).unwrap();
    assert!(!home.join(".factory/hooks.json").exists());
    assert_eq!(
        read(".factory/settings.json")["hooks"]["Stop"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Once the user has one, Reflector moves there, in the layout the file has.
    let flat = json!({ "PreToolUse": [{ "hooks": [{ "type": "command", "command": "mine" }] }] });
    fs::write(home.join(".factory/hooks.json"), flat.to_string()).unwrap();
    set_up(&places, "droid", &source(&home), true).unwrap();
    assert_eq!(read(".factory/settings.json"), settings);
    assert_eq!(read(".factory/hooks.json")["PreToolUse"].as_array().unwrap().len(), 2);
    assert!(read(".factory/hooks.json").get("hooks").is_none());
    set_up(&places, "droid", &source(&home), false).unwrap();
    assert_eq!(read(".factory/hooks.json"), flat);
    assert_eq!(read(".factory/settings.json"), settings);
}

#[test]
fn a_windows_path_with_spaces_is_refused_where_the_shell_is_not_known() {
    let home = TempDir::new();
    let spaced = home.join("a user");
    fs::create_dir_all(&spaced).unwrap();
    let mut places = Places::at(&spaced);
    places.windows = true;
    for name in ["cursor", "devin", "kiro"] {
        let error = set_up(&places, name, &source(&home), true).unwrap_err().to_string();
        assert!(error.contains("REFLECTOR_HOME"), "{name}: {error}");
    }
    for name in ["augment", "amp", "droid"] {
        set_up(&places, name, &source(&home), true).unwrap();
    }
}

#[test]
fn openclaw_and_deepseek_settings_keep_what_the_user_had() {
    let home = TempDir::new();
    let places = Places::at(home.path());
    let claw = home.join(".openclaw/openclaw.json");
    let patch = home.join(".dsh/cordis.patch.yml");
    for file in [&claw, &patch] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
    }
    let theirs = json!({ "plugins": { "allow": ["mine"] }, "theme": "dark" });
    fs::write(&claw, theirs.to_string()).unwrap();
    fs::write(&patch, "- remove:\n    - id: other\n").unwrap();

    set_up(&places, "openclaw", &source(&home), true).unwrap();
    set_up(&places, "deepseek", &source(&home), true).unwrap();
    let merged: Value = serde_json::from_str(&fs::read_to_string(&claw).unwrap()).unwrap();
    assert_eq!(merged["plugins"]["allow"], json!(["mine", "reflector"]));
    assert_eq!(
        merged["plugins"]["entries"]["reflector"]["hooks"]["allowConversationAccess"],
        true
    );
    let listed = fs::read_to_string(&patch).unwrap();
    assert!(
        listed.starts_with("- remove:") && listed.contains("id: reflector"),
        "{listed}"
    );

    set_up(&places, "openclaw", &source(&home), false).unwrap();
    set_up(&places, "deepseek", &source(&home), false).unwrap();
    let restored: Value = serde_json::from_str(&fs::read_to_string(&claw).unwrap()).unwrap();
    assert_eq!(restored, theirs);
    assert_eq!(fs::read_to_string(&patch).unwrap(), "- remove:\n    - id: other\n");

    // A file that is not a list is not touched.
    fs::write(&patch, "key: value\n").unwrap();
    assert!(set_up(&places, "deepseek", &source(&home), true).is_err());
    assert_eq!(fs::read_to_string(&patch).unwrap(), "key: value\n");
}

#[test]
fn a_file_that_cannot_be_read_is_left_alone() {
    let home = TempDir::new();
    let places = Places::at(home.path());
    let file = home.join(".qwen/settings.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "{ // mine\n}").unwrap();
    let (ok, out) = command_line(&places, &source(&home), "install", &["qwen".to_owned()], false);
    assert!(!ok);
    assert!(out.contains("left unchanged"), "{out}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "{ // mine\n}");
}

#[test]
fn all_means_the_harnesses_found() {
    let home = TempDir::new();
    let places = Places::at(home.path());
    let all = ["all".to_owned()];
    let (ok, out) = command_line(&places, &source(&home), "install", &all, false);
    assert!(!ok, "{out}");

    fs::create_dir_all(home.join(".qwen")).unwrap();
    fs::create_dir_all(home.join(".pi/agent")).unwrap();
    let (ok, out) = command_line(&places, &source(&home), "install", &all, false);
    assert!(ok, "{out}");
    assert!(home.join(".qwen/settings.json").exists() && home.join(".pi/agent/extensions/reflector.js").exists());
    assert!(
        !home.join(".gemini").exists(),
        "nothing is created for a harness that is absent"
    );

    let (_, listed) = command_line(&places, &source(&home), "harnesses", &[], false);
    assert!(
        listed.lines().any(|l| l.starts_with("qwen") && l.contains("installed")),
        "{listed}"
    );
    assert!(command_line(&places, &source(&home), "uninstall", &all, false).0);
    assert!(!home.join(".pi/agent/extensions/reflector.js").exists());
}

#[test]
fn native_plugins_and_unknown_names_are_explained() {
    let home = TempDir::new();
    let places = Places::at(home.path());
    let say = |name: &str| command_line(&places, &source(&home), "install", &[name.to_owned()], false);
    assert!(say("claude").1.contains("/plugin marketplace add"));
    let (ok, out) = say("nope");
    assert!(!ok && out.contains("Unknown harness"), "{out}");
}

// ---------------------------------------------------------------- regressions

/// A home directory with its `Places`.
struct Home {
    dir: TempDir,
    places: Places,
}

impl Home {
    fn new() -> Home {
        let dir = TempDir::new();
        let places = Places::at(dir.path());
        Home { dir, places }
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.dir.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    fn json(&self, rel: &str) -> Value {
        serde_json::from_str(self.read(rel).trim_start_matches('\u{feff}')).unwrap()
    }

    fn has(&self, rel: &str) -> bool {
        self.dir.join(rel).exists()
    }

    fn install(&self, name: &str) -> std::io::Result<Vec<String>> {
        set_up(&self.places, name, &source(&self.dir), true)
    }

    fn uninstall(&self, name: &str) -> std::io::Result<Vec<String>> {
        set_up(&self.places, name, &source(&self.dir), false)
    }

    fn say(&self, verb: &str, names: &[&str]) -> (bool, String) {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        command_line(&self.places, &source(&self.dir), verb, &names, false)
    }

    fn state_of(&self, name: &str) -> String {
        let (_, listed) = self.say("harnesses", &[]);
        let line = listed.lines().find(|l| l.starts_with(&format!("{name} "))).unwrap();
        line.split_whitespace().nth(1).unwrap().to_owned()
    }

    /// Everything but the program and the test's source file.
    fn tree(&self) -> Vec<(String, String)> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if name == ".reflector" || name == "built" {
                    continue;
                }
                if path.is_dir() {
                    out.push((name, "<dir>".to_owned()));
                    walk(root, &path, out);
                } else {
                    out.push((name, String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned()));
                }
            }
        }
        let mut out = Vec::new();
        walk(self.dir.path(), self.dir.path(), &mut out);
        out.sort();
        out
    }
}

#[test]
fn a_users_own_files_are_never_overwritten_or_deleted() {
    let home = Home::new();
    let own = [
        ".qwen/commands/reflector.md",
        ".config/agents/skills/reflector/SKILL.md",
        ".config/opencode/plugins/reflector.js",
        ".copilot/hooks/reflector.json",
        ".agents/plugins/reflector/plugin.json",
    ];
    for file in own {
        home.write(file, "{ \"mine\": true }\n");
    }
    for name in ["qwen", "amp", "opencode", "copilot", "goose"] {
        assert_ne!(home.state_of(name), "installed", "{name}");
    }
    assert!(
        home.say("uninstall", &["qwen", "amp", "opencode", "copilot", "goose"])
            .0
    );

    // A command or skill of the user's is reported; the hooks still go in.
    let (ok, out) = home.say("install", &["qwen"]);
    assert!(ok && out.contains("not Reflector's"), "{out}");
    assert!(home.read(".qwen/settings.json").contains("--platform"));
    home.install("amp").unwrap();
    // Without its hooks or plugin a harness is not wired, so nothing is installed.
    for name in ["opencode", "copilot", "goose"] {
        let (ok, out) = home.say("install", &[name]);
        assert!(!ok && out.contains("left unchanged"), "{out}");
    }
    assert!(!home.has(".agents/plugins/reflector/hooks"));
    home.uninstall("qwen").unwrap();
    home.uninstall("amp").unwrap();
    for file in own {
        assert_eq!(home.read(file), "{ \"mine\": true }\n", "{file}");
    }

    // A hook the user added to a file of Reflector's makes it theirs too.
    fs::remove_file(home.dir.join(".copilot/hooks/reflector.json")).unwrap();
    home.install("copilot").unwrap();
    let mut hooks = home.json(".copilot/hooks/reflector.json");
    hooks["hooks"]["Stop"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "bash": "mine.sh" }));
    home.write(".copilot/hooks/reflector.json", &hooks.to_string());
    assert!(home.install("copilot").is_err() && home.uninstall("copilot").is_err());
    assert_eq!(home.json(".copilot/hooks/reflector.json"), hooks);
}

/// What 1.1.0 and 1.2.0 wrote, which carried no marker.
const OLD_FILES: &[(&str, &str, &str)] = &[
    ("qwen", ".qwen/commands/reflector.md", "---\ndescription: Show or manage the rules Reflector learned\n---\n/reflector {{args}}\n"),
    ("junie", ".junie/commands/reflector.md", "---\ndescription: Show or manage the rules Reflector learned\n---\n/reflector $ARGUMENTS\n"),
    ("gemini", ".gemini/commands/reflector.toml", "description = \"Show or manage the rules Reflector learned\"\nprompt = \"/reflector {{args}}\"\n"),
    ("crush", ".config/crush/commands/reflector.md", "Run this with the bash tool and show its output exactly, with no other commentary. Replace an empty argument with `status`:\n\n\"/old/home/.reflector/bin/reflector\" $ARGS\n"),
    ("cursor", ".cursor/commands/reflector.md", "Run this with your terminal tool and show its output in a code block, with no other commentary. The words after `/reflector` are the arguments; use `status` when there are none.\n\n\"/old/home/.reflector/bin/reflector\" <arguments>\n"),
    ("augment", ".augment/commands/reflector.md", "---\ndescription: Show or manage the rules Reflector learned\n---\nRun this with your shell tool and show its output in a code block, with no other commentary. Use `status` when there are no arguments.\n\n\"/old/home/.reflector/bin/reflector\" $ARGUMENTS\n"),
    ("droid", ".factory/commands/reflector.md", "---\ndescription: Show or manage the rules Reflector learned\n---\nReflector's hook has normally run the command already. If your context has a `[Reflector]` message with its output, show that output in a code block and stop. Otherwise run this with your shell tool, with `status` when there are no arguments, and show the output:\n\n\"/old/home/.reflector/bin/reflector\" $ARGUMENTS\n"),
    ("kiro", ".kiro/skills/reflector/SKILL.md", "---\nname: reflector\ndescription: Show or manage the rules Reflector learned\n---\nReflector's hook has normally run the command already. If your context has a `[Reflector]` message with its output, show that output in a code block and stop. Otherwise run this with your shell tool, with `status` for an empty instruction, and show the output:\n\n\"/old/home/.reflector/bin/reflector\" <instruction>\n"),
    ("hermes", ".hermes/skills/reflector/SKILL.md", "---\nname: reflector\ndescription: Show or manage the rules Reflector learned\n---\nReflector's hook has normally run the command already. If your context has a `[Reflector]` message with its output, show that output in a code block and stop. Otherwise run this with the terminal tool, with `status` for an empty instruction, and show the output:\n\n\"/old/home/.reflector/bin/reflector\" <instruction>\n"),
    ("goose", ".agents/plugins/reflector/plugin.json", "{\n  \"description\": \"Show or manage the rules Reflector learned\",\n  \"name\": \"reflector\",\n  \"version\": \"1.1.0\"\n}\n"),
    ("pi", ".pi/agent/extensions/reflector.js", "// Reflector for Pi. Written by `reflector install`, which fills in the two constants. An older body.\n"),
];

#[test]
fn files_written_by_older_versions_are_upgraded_and_removed() {
    for (name, file, text) in OLD_FILES {
        let home = Home::new();
        home.write(file, text);
        assert_eq!(home.state_of(name), "installed", "{name}");
        home.uninstall(name).unwrap();
        assert!(!home.has(file), "{name}: uninstall");

        home.write(file, text);
        home.install(name).unwrap();
        assert_ne!(&home.read(file), text, "{name}: upgraded");
        home.uninstall(name).unwrap();
        assert!(!home.has(file), "{name}: uninstall after upgrade");
    }
}

#[test]
fn only_reflectors_own_hooks_are_removed() {
    let home = Home::new();
    let theirs = json!({ "hooks": { "PostToolUse": [{ "matcher": "Edit", "hooks": [
        { "type": "command", "command": "docker build --platform linux/amd64 -t acme/reflector . && hook" },
        { "type": "command", "command": "reflector hook post-tool --platform claude" },
        { "type": "command", "command": "my-reflector hook post-tool --platform qwen" },
    ] }] } });
    home.write(".qwen/settings.json", &theirs.to_string());
    home.install("qwen").unwrap();
    home.uninstall("qwen").unwrap();
    assert_eq!(home.json(".qwen/settings.json"), theirs);

    // A hook of the user's inside Reflector's own group stays, whatever form Reflector's takes.
    let guard = json!({ "type": "command", "command": "/usr/local/bin/my-guard.sh" });
    let forms = [
        json!({ "command": "/a b/reflector", "args": ["hook", "pre-tool", "--platform", "qwen"] }),
        json!({ "command": "& \"C:\\Users\\a b\\reflector.exe\" hook pre-tool --platform qwen" }),
        json!({ "command": "C:/r/reflector.exe hook pre-tool --platform qwen" }),
        json!({ "command": "cmd /c \"C:\\r\\reflector.exe hook pre-tool --platform qwen & exit /b 0\"" }),
        json!({ "command": "\"/r/reflector\" hook pre-tool --platform qwen || true" }),
    ];
    for ours in forms {
        let mixed = json!({ "hooks": { "PreToolUse": [{ "hooks": [ours, guard] }] } });
        home.write(".qwen/settings.json", &mixed.to_string());
        home.uninstall("qwen").unwrap();
        let left = json!({ "hooks": { "PreToolUse": [{ "hooks": [guard] }] } });
        assert_eq!(home.json(".qwen/settings.json"), left, "{ours}");
    }
}

#[test]
fn an_edited_marked_block_is_not_touched() {
    let inside: fn(&str) -> String = |block| block.replace("# <<< reflector", "    - id: mine\n# <<< reflector");
    let hooked: fn(&str) -> String =
        |block| block.replace("  pre_tool_call:\n", "  pre_tool_call:\n    - command: my-guard.sh\n");
    let after: fn(&str) -> String = |block| format!("{block}  on_session_end:\n    - command: mine.sh\n");
    let later: fn(&str) -> String = |block| format!("{block}\n# note\n    - id: mine\n");
    for (name, file, start, edit) in [
        ("hermes", ".hermes/config.yaml", "model: gpt\n", hooked),
        ("hermes", ".hermes/config.yaml", "terminal:\n  cwd: /x\n", after),
        ("deepseek", ".dsh/cordis.patch.yml", "- remove:\n    id: o\n", inside),
        ("deepseek", ".dsh/cordis.patch.yml", "", later),
    ] {
        let home = Home::new();
        if !start.is_empty() {
            home.write(file, start);
        }
        home.install(name).unwrap();
        home.write(file, &edit(&home.read(file)));
        let before = home.tree();
        for install in [true, false] {
            let error = set_up(&home.places, name, &source(&home.dir), install).unwrap_err();
            assert!(error.to_string().contains("yourself"), "{error}");
            assert_eq!(home.tree(), before, "{name}: nothing changes");
        }
    }

    // Untouched, the block goes, also with the user's entries around it.
    let home = Home::new();
    home.write(".hermes/config.yaml", "model: gpt\n");
    home.install("hermes").unwrap();
    let edited = format!("{}# mine\nterminal:\n  cwd: /x\n", home.read(".hermes/config.yaml"));
    home.write(".hermes/config.yaml", &edited);
    home.install("hermes").unwrap();
    assert_eq!(
        home.read(".hermes/config.yaml"),
        edited,
        "reinstalling keeps the block where it is"
    );
    home.uninstall("hermes").unwrap();
    assert_eq!(
        home.read(".hermes/config.yaml"),
        "model: gpt\n# mine\nterminal:\n  cwd: /x\n"
    );

    // Comments stripped by a rewrite: the commands are still there, and nothing is half removed.
    home.install("hermes").unwrap();
    let stripped: String = home
        .read(".hermes/config.yaml")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect();
    home.write(".hermes/config.yaml", &stripped);
    assert!(home.uninstall("hermes").is_err());
    assert!(home.has(".hermes/skills/reflector/SKILL.md"));
    assert_eq!(home.read(".hermes/config.yaml"), stripped);
}

#[test]
fn hermes_sees_every_spelling_of_an_existing_hooks_key() {
    for key in ["\"hooks\":", "'hooks':", "hooks :", "\u{feff}hooks:", "hooks:  # mine"] {
        let home = Home::new();
        let text = format!("{key}\n  pre_tool_call:\n    - command: mine.sh\n");
        home.write(".hermes/config.yaml", &text);
        let error = home.install("hermes").unwrap_err().to_string();
        assert!(error.contains("already has a `hooks:` section"), "{key}: {error}");
        assert_eq!(home.read(".hermes/config.yaml"), text);
    }
}

#[test]
fn yaml_that_a_block_would_break_is_left_alone() {
    let mapping = [
        "{}\n",
        "{model: gpt}\n",
        "model: gpt\n...\n",
        "model: gpt\n---\n",
        "--- {}\n",
        "  model: gpt\n",
        "- a\n",
        "just text\n",
        "a: [1,\n2]\n",
        "%YAML 1.2\n---\na: 1\n",
    ];
    let list = [
        "[]\n",
        "  - remove:\n      id: o\n",
        "- remove:\n    id: o\n---\n",
        "- a\n...\n",
        "a: 1\n",
    ];
    for (name, file, texts) in [
        ("hermes", ".hermes/config.yaml", &mapping[..]),
        ("deepseek", ".dsh/cordis.patch.yml", &list[..]),
    ] {
        for text in texts {
            let home = Home::new();
            home.write(file, text);
            let before = home.tree();
            assert!(home.install(name).is_err(), "{name}: {text:?}");
            assert_eq!(home.tree(), before, "{name}: {text:?}");
        }
    }
    // What a YAML writer commonly produces is accepted.
    let home = Home::new();
    home.write(
        ".hermes/config.yaml",
        "---\n# mine\nplugins:\n- a\n- b\nprompt: |\n  text\nhooks: {}\n",
    );
    home.install("hermes").unwrap();
    let text = home.read(".hermes/config.yaml");
    assert!(
        text.starts_with("---\n# mine\nplugins:\n- a\n- b\nprompt: |\n  text\n# >>>"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn settings_are_written_through_links_and_read_only_ones_are_refused() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let home = Home::new();
    home.write("dotfiles/qwen.json", "{\"theme\":\"dark\"}");
    fs::create_dir_all(home.dir.join(".qwen")).unwrap();
    let link = home.dir.join(".qwen/settings.json");
    // A chain of two, and a link to a file that does not exist yet.
    symlink("../dotfiles/first", &link).unwrap();
    symlink("qwen.json", home.dir.join("dotfiles/first")).unwrap();
    fs::create_dir_all(home.dir.join(".crush-config")).unwrap();
    fs::create_dir_all(home.dir.join(".config/crush")).unwrap();
    symlink(
        home.dir.join("dotfiles/new/crush.json"),
        home.dir.join(".config/crush/crush.json"),
    )
    .unwrap();
    for name in ["qwen", "crush"] {
        home.install(name).unwrap();
    }
    assert!(home.read("dotfiles/qwen.json").contains("--platform"));
    assert!(home.read("dotfiles/new/crush.json").contains("--platform crush"));
    for name in ["qwen", "crush"] {
        home.uninstall(name).unwrap();
    }
    for link in [&link, &home.dir.join(".config/crush/crush.json")] {
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
    }
    assert_eq!(home.json("dotfiles/qwen.json"), json!({ "theme": "dark" }));

    let target = home.dir.join("dotfiles/qwen.json");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o444)).unwrap();
    let before = home.tree();
    let error = home.install("qwen").unwrap_err().to_string();
    assert!(error.contains("read-only"), "{error}");
    assert_eq!(home.tree(), before);
}

#[cfg(unix)]
#[test]
fn the_mode_of_a_settings_file_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    home.write(
        ".config/crush/crush.json",
        "{\"providers\":{\"x\":{\"api_key\":\"sk\"}}}",
    );
    let file = home.dir.join(".config/crush/crush.json");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    home.install("crush").unwrap();
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&home.dir.join(".config/crush/crush.json.reflector-backup")), 0o600);
    home.uninstall("crush").unwrap();
    assert_eq!(mode(&file), 0o600);
}

#[test]
fn hooks_of_an_unexpected_type_are_an_error_and_nothing_changes() {
    for text in [
        r#"{"hooks":[{"command":"mine.sh"}]}"#,
        r#"{"hooks":"mine.sh"}"#,
        r#"{"hooks":{"PreToolUse":{"command":"mine.sh"}}}"#,
        r#"[1]"#,
    ] {
        for (name, file) in [("qwen", ".qwen/settings.json"), ("cursor", ".cursor/hooks.json")] {
            let text = if name == "cursor" {
                text.replace("PreToolUse", "preToolUse")
            } else {
                text.to_owned()
            };
            let home = Home::new();
            home.write(file, &text);
            let before = home.tree();
            assert!(home.install(name).is_err(), "{name}: {text}");
            assert_eq!(home.tree(), before, "{name}: {text}");
            home.uninstall(name).unwrap();
            assert_eq!(home.tree(), before, "{name}: {text}");
        }
    }
}

#[test]
fn a_users_antigravity_hook_named_reflector_is_theirs() {
    let home = Home::new();
    let theirs = r#"{"reflector":{"Stop":[{"type":"command","command":"my-mirror-check.sh"}]}}"#;
    home.write(".gemini/config/hooks.json", theirs);
    assert_ne!(home.state_of("antigravity"), "installed");
    home.uninstall("antigravity").unwrap();
    assert!(home.install("antigravity").is_err());
    assert_eq!(home.read(".gemini/config/hooks.json"), theirs);

    // One the user added to Reflector's entry stays.
    fs::remove_file(home.dir.join(".gemini/config/hooks.json")).unwrap();
    home.install("antigravity").unwrap();
    let mut hooks = home.json(".gemini/config/hooks.json");
    let mine = json!({ "type": "command", "command": "mine.sh" });
    hooks["reflector"]["Stop"].as_array_mut().unwrap().push(mine.clone());
    home.write(".gemini/config/hooks.json", &hooks.to_string());
    home.install("antigravity").unwrap();
    home.uninstall("antigravity").unwrap();
    assert_eq!(
        home.json(".gemini/config/hooks.json"),
        json!({ "reflector": { "Stop": [mine] } })
    );
}

#[test]
fn every_shared_file_is_backed_up_before_the_first_change() {
    for (name, file, text) in [
        ("hermes", ".hermes/config.yaml", "model: x\n"),
        ("deepseek", ".dsh/cordis.patch.yml", "- remove:\n    id: o\n"),
        ("antigravity", ".gemini/config/hooks.json", "{\"mine\":{\"Stop\":[]}}"),
        ("openhands", ".openhands/hooks.json", "{\"pre_tool_use\":[]}"),
        ("openclaw", ".openclaw/openclaw.json", "{\"theme\":1}"),
        ("cursor", ".cursor/hooks.json", "{\"version\":1,\"mine\":1}"),
        ("qwen", ".qwen/settings.json", "{\"theme\":1}"),
    ] {
        let home = Home::new();
        home.write(file, text);
        home.install(name).unwrap();
        assert_eq!(home.read(&format!("{file}.reflector-backup")), text, "{name}");
        home.uninstall(name).unwrap();
        assert_eq!(home.read(&format!("{file}.reflector-backup")), text, "{name}: kept");
    }
}

#[test]
fn a_harness_that_cannot_be_done_completely_is_left_as_it_was() {
    let unchanged = |home: &Home, name: &str, install: bool| {
        let before = home.tree();
        assert!(
            set_up(&home.places, name, &source(&home.dir), install).is_err(),
            "{name}"
        );
        assert_eq!(home.tree(), before, "{name}");
    };
    let home = Home::new();
    home.write(
        ".hermes/config.yaml",
        "hooks:\n  pre_tool_call:\n    - command: mine.sh\n",
    );
    unchanged(&home, "hermes", true);
    assert_eq!(home.state_of("hermes"), "found");

    let home = Home::new();
    home.install("openclaw").unwrap();
    let json5 = "{ // mine\n \"plugins\": {\"entries\":{\"reflector\":{\"enabled\":true}}}}\n";
    home.write(".openclaw/openclaw.json", json5);
    unchanged(&home, "openclaw", false);

    let home = Home::new();
    home.install("droid").unwrap();
    home.write(".factory/hooks.json", "// mine\n{}\n");
    unchanged(&home, "droid", true);

    // A write that fails part of the way through is undone.
    home.write(".factory/hooks.json", "{}\n");
    fs::create_dir_all(home.dir.join(".factory/hooks.json.reflector-tmp/x")).unwrap();
    unchanged(&home, "droid", true);
}

#[test]
fn a_dry_run_changes_nothing_and_says_what_would_change() {
    let home = Home::new();
    home.write(".qwen/settings.json", "{}");
    let all = ["all".to_owned()];
    let before = home.tree();
    let (ok, out) = command_line(&home.places, &source(&home.dir), "install", &all, true);
    assert!(ok && out.contains("Would add to") && out.contains("change  "), "{out}");
    assert!(out.contains("create  ") && out.contains("nothing was changed"), "{out}");
    assert_eq!(home.tree(), before);
    assert!(!home.places.binary().exists());

    home.install("qwen").unwrap();
    let before = home.tree();
    let (ok, out) = command_line(&home.places, &source(&home.dir), "uninstall", &all, true);
    assert!(
        ok && out.contains("Would remove from") && out.contains("remove  "),
        "{out}"
    );
    assert_eq!(home.tree(), before);

    // Through the program, which takes the flag anywhere.
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_reflector"))
        .args(["uninstall", "--dry-run", "qwen"])
        .env("HOME", home.dir.path())
        .env("USERPROFILE", home.dir.path())
        .env_remove("QWEN_HOME")
        .env_remove("REFLECTOR_HOME")
        .env("REFLECTOR_DATA_DIR", home.dir.join("data"))
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&run.stdout).contains("Would remove from"));
    assert_eq!(home.tree(), before);
}

#[test]
fn uninstall_removes_what_install_created_and_no_more() {
    let home = Home::new();
    for name in HARNESSES {
        home.install(name).unwrap();
    }
    // Again, as an upgrade would, must not forget what was created.
    for name in HARNESSES {
        home.install(name).unwrap();
    }
    for name in HARNESSES {
        home.uninstall(name).unwrap();
    }
    assert_eq!(home.tree(), Vec::new());

    home.write(".qwen/settings.json", "{}");
    fs::create_dir_all(home.dir.join(".pi/agent")).unwrap();
    fs::create_dir_all(home.dir.join(".copilot/hooks")).unwrap();
    let before = home.tree();
    for name in ["qwen", "pi", "copilot"] {
        home.install(name).unwrap();
        home.uninstall(name).unwrap();
    }
    // The user's file was backed up; that copy is all that is new.
    assert_eq!(home.read(".qwen/settings.json.reflector-backup"), "{}");
    fs::remove_file(home.dir.join(".qwen/settings.json.reflector-backup")).unwrap();
    assert_eq!(home.tree(), before);
    assert_eq!(home.state_of("gemini"), "-");
}

#[test]
fn antigravity_alone_does_not_bring_in_gemini() {
    let mut home = Home::new();
    home.write("bin/agy", "");
    home.places.path = vec![home.dir.join("bin")];
    for _ in 0..2 {
        let (ok, out) = home.say("install", &["all"]);
        assert!(ok && out.contains("Antigravity") && !out.contains("Gemini"), "{out}");
    }
    // Gemini CLI's own files do show it.
    home.write(".gemini/settings.json", "{}");
    assert!(home.say("install", &["all"]).1.contains("Gemini"));
}

#[test]
fn key_order_line_endings_and_large_integers_are_kept() {
    let home = Home::new();
    let text = "{\r\n\t\"zeta\": 1,\r\n\t\"hooks\": {\r\n\t\t\"Zed\": [],\r\n\t\t\"Stop\": [\r\n\t\t\t{\r\n\t\t\t\t\"command\": \"mine\"\r\n\t\t\t}\r\n\t\t]\r\n\t},\r\n\t\"alpha\": 123456789012345678901234567890,\r\n\t\"mid\": \"\\u00e9\"\r\n}\r\n";
    home.write(".qwen/settings.json", text);
    home.install("qwen").unwrap();
    let installed = home.read(".qwen/settings.json");
    let at = |needle: &str| {
        installed
            .find(needle)
            .unwrap_or_else(|| panic!("{needle}: {installed}"))
    };
    assert!(at("\"zeta\"") < at("\"hooks\"") && at("\"Zed\"") < at("\"Stop\""));
    assert!(at("\"Stop\"") < at("\"alpha\": 123456789012345678901234567890") && at("\\u00e9") > 0);
    assert_eq!(installed.matches('\n').count(), installed.matches("\r\n").count());
    home.uninstall("qwen").unwrap();
    assert_eq!(home.read(".qwen/settings.json"), text);

    let yaml = "model: gpt\r\n";
    home.write(".hermes/config.yaml", yaml);
    home.install("hermes").unwrap();
    let installed = home.read(".hermes/config.yaml");
    assert_eq!(installed.matches('\n').count(), installed.matches("\r\n").count());
    home.uninstall("hermes").unwrap();
    assert_eq!(home.read(".hermes/config.yaml"), yaml);
}

#[test]
fn a_byte_order_mark_is_accepted_and_kept() {
    let home = Home::new();
    for (name, file, text) in [
        ("qwen", ".qwen/settings.json", "\u{feff}{\n  \"theme\": \"dark\"\n}\n"),
        ("hermes", ".hermes/config.yaml", "\u{feff}model: gpt\n"),
        ("deepseek", ".dsh/cordis.patch.yml", "\u{feff}- remove:\n    id: o\n"),
    ] {
        home.write(file, text);
        home.install(name).unwrap();
        let installed = home.read(file);
        assert!(
            installed.starts_with('\u{feff}') && installed.matches('\u{feff}').count() == 1,
            "{name}"
        );
        home.uninstall(name).unwrap();
        assert_eq!(home.read(file), text, "{name}");
    }
}

/// The program with only this environment.
#[cfg(unix)]
fn bare(dir: &Path, args: &[&str], vars: &[(&str, &std::ffi::OsStr)]) -> (bool, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_reflector"))
        .args(args)
        .env_clear()
        .envs(vars.iter().copied())
        .env("REFLECTOR_DATA_DIR", dir.join("data"))
        .current_dir(dir)
        .output()
        .unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(unix)]
#[test]
fn odd_environments_are_handled() {
    use std::os::unix::ffi::OsStrExt;
    let dir = TempDir::new();
    let home = dir.path().as_os_str();

    // A relative REFLECTOR_HOME is written as an absolute path.
    let (ok, out) = bare(
        dir.path(),
        &["install", "qwen"],
        &[("HOME", home), ("REFLECTOR_HOME", "rf".as_ref())],
    );
    assert!(ok, "{out}");
    let settings = fs::read_to_string(dir.join(".qwen/settings.json")).unwrap();
    let settings: Value = serde_json::from_str(&settings).unwrap();
    let command = settings["hooks"]["Stop"][0]["hooks"][0]["command"].as_str().unwrap();
    assert!(
        Path::new(command).is_absolute() && command.ends_with("rf/bin/reflector"),
        "{command}"
    );

    let odd = std::ffi::OsStr::from_bytes(b"\xff");
    let (ok, out) = bare(dir.path(), &["harnesses"], &[("HOME", home), ("X", odd)]);
    assert!(ok, "{out}");

    let (ok, out) = bare(dir.path(), &["install", "pi"], &[("TMPDIR", home)]);
    assert!(!ok && out.contains("HOME is not set"), "{out}");
    assert!(!dir.join(".pi").exists() && !dir.join(".reflector").exists());

    // No command is built to remove one, so a path a shell would rewrite does not matter.
    let odd_home = dir.join("a$b%c");
    fs::create_dir_all(odd_home.join(".gemini")).unwrap();
    let plain = dir.join("plain");
    let vars = [("HOME", odd_home.as_os_str()), ("REFLECTOR_HOME", plain.as_os_str())];
    let (ok, out) = bare(dir.path(), &["install", "gemini"], &vars);
    assert!(ok, "{out}");
    let (ok, out) = bare(dir.path(), &["uninstall", "all"], &vars[..1]);
    assert!(ok && out.contains("Removed from Gemini"), "{out}");
    let left = fs::read_to_string(odd_home.join(".gemini/settings.json")).unwrap_or_default();
    assert!(!left.contains("--platform"), "{left}");
}

#[test]
fn deepseeks_marker_names_deepseek_and_the_old_one_is_still_known() {
    let home = Home::new();
    home.install("deepseek").unwrap();
    let text = home.read(".dsh/cordis.patch.yml");
    assert!(
        text.starts_with("# >>> reflector: added by `reflector install deepseek`\n"),
        "{text}"
    );
    home.write(
        ".dsh/cordis.patch.yml",
        &text.replace("install deepseek", "install hermes"),
    );
    home.install("deepseek").unwrap();
    assert_eq!(home.read(".dsh/cordis.patch.yml"), text);
    home.write(
        ".dsh/cordis.patch.yml",
        &text.replace("install deepseek", "install hermes"),
    );
    home.uninstall("deepseek").unwrap();
    assert!(!home.read_or_empty(".dsh/cordis.patch.yml").contains("reflector"));
}

#[test]
fn uninstalling_a_native_plugin_prints_the_removal_commands() {
    let home = Home::new();
    let (ok, out) = home.say("uninstall", &["claude", "codex"]);
    assert!(ok && out.contains("/plugin uninstall reflector@reflector"), "{out}");
    assert!(out.contains("codex plugin remove reflector@reflector"), "{out}");
    assert!(!out.contains("marketplace add"), "{out}");
}

impl Home {
    fn read_or_empty(&self, rel: &str) -> String {
        fs::read_to_string(self.dir.join(rel)).unwrap_or_default()
    }
}

#[test]
fn a_mistyped_option_changes_nothing() {
    let home = TempDir::new();
    let places = Places::at(home.path());
    let names = ["gemini".to_owned(), "--dryrun".to_owned()];
    for verb in ["install", "uninstall"] {
        let (ok, said) = reflector::install::command_line(&places, &source(&home), verb, &names, false);
        assert!(!ok && said.contains("Nothing was changed"), "{said}");
        assert!(!home.join(".gemini").exists() && !places.binary().exists());
    }
}
