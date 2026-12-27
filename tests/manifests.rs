//! The plugin manifests and hook files agree with the program.

use std::path::PathBuf;

use reflector::hooks::HOOKS;
use serde_json::Value;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn json(path: &str) -> Value {
    let text = std::fs::read_to_string(root().join(path)).unwrap();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn manifest_versions_match_the_program() {
    for path in [".claude-plugin/plugin.json", ".codex-plugin/plugin.json"] {
        assert_eq!(json(path)["version"], reflector::VERSION, "{path}");
    }
    json(".claude-plugin/marketplace.json");
}

#[test]
fn every_hook_entry_runs_the_launcher_with_a_known_event() {
    for (file, variable, platform) in [
        ("hooks/hooks.json", "${CLAUDE_PLUGIN_ROOT}", "claude"),
        ("hooks/codex-hooks.json", "${PLUGIN_ROOT}", "codex"),
    ] {
        let hooks = json(file);
        for (event, groups) in hooks["hooks"].as_object().unwrap() {
            for hook in groups
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|g| g["hooks"].as_array().unwrap())
            {
                let command = hook["command"].as_str().unwrap();
                let name = command
                    .split(" hook ")
                    .nth(1)
                    .and_then(|r| r.split(' ').next())
                    .unwrap();
                assert!(HOOKS.contains(&name), "{event}: {command}");
                assert_eq!(
                    command,
                    format!("\"{variable}/dist/reflector\" hook {name} --platform {platform}")
                );
                if platform == "codex" {
                    let windows = hook["commandWindows"].as_str().unwrap();
                    assert!(windows.ends_with(&format!("hook {name} --platform codex")), "{windows}");
                }
            }
        }
    }
}
