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
        ] {
            assert!(!home.join(folder).exists(), "{name}: {folder} left behind");
        }
        for file in files_under(home.path()) {
            let text = fs::read_to_string(&file).unwrap_or_default();
            assert!(!text.contains("--platform"), "{name}: {} still wired", file.display());
            let own = file
                .extension()
                .is_some_and(|e| e == "js" || e == "mjs" || e == "toml" || e == "md");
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
    let (ok, out) = command_line(&places, &source(&home), "install", &["qwen".to_owned()]);
    assert!(!ok);
    assert!(out.contains("left unchanged"), "{out}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "{ // mine\n}");
}

#[test]
fn all_means_the_harnesses_found() {
    let home = TempDir::new();
    let places = Places::at(home.path());
    let all = ["all".to_owned()];
    let (ok, out) = command_line(&places, &source(&home), "install", &all);
    assert!(!ok, "{out}");

    fs::create_dir_all(home.join(".qwen")).unwrap();
    fs::create_dir_all(home.join(".pi/agent")).unwrap();
    let (ok, out) = command_line(&places, &source(&home), "install", &all);
    assert!(ok, "{out}");
    assert!(home.join(".qwen/settings.json").exists() && home.join(".pi/agent/extensions/reflector.js").exists());
    assert!(
        !home.join(".gemini").exists(),
        "nothing is created for a harness that is absent"
    );

    let (_, listed) = command_line(&places, &source(&home), "harnesses", &[]);
    assert!(
        listed.lines().any(|l| l.starts_with("qwen") && l.contains("installed")),
        "{listed}"
    );
    assert!(command_line(&places, &source(&home), "uninstall", &all).0);
    assert!(!home.join(".pi/agent/extensions/reflector.js").exists());
}

#[test]
fn native_plugins_and_unknown_names_are_explained() {
    let home = TempDir::new();
    let places = Places::at(home.path());
    let say = |name: &str| command_line(&places, &source(&home), "install", &[name.to_owned()]);
    assert!(say("claude").1.contains("/plugin marketplace add"));
    let (ok, out) = say("nope");
    assert!(!ok && out.contains("Unknown harness"), "{out}");
}
