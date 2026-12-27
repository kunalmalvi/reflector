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

fn entries(file: &str) -> Vec<(String, Value)> {
    let hooks = json(file);
    hooks["hooks"]
        .as_object()
        .unwrap()
        .iter()
        .flat_map(|(event, groups)| {
            let list = groups
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|g| g["hooks"].as_array().unwrap());
            list.map(move |hook| (event.clone(), hook.clone()))
        })
        .collect()
}

#[test]
fn claude_hooks_start_the_program_without_a_shell() {
    for (event, hook) in entries("hooks/hooks.json") {
        assert_eq!(hook["command"], "${CLAUDE_PLUGIN_ROOT}/dist/reflector", "{event}");
        let args: Vec<&str> = hook["args"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            matches!(args[..], ["hook", name, "--platform", "claude"] if HOOKS.contains(&name)),
            "{event}: {args:?}"
        );
    }
}

#[test]
fn codex_hooks_run_the_launcher_and_the_windows_program() {
    for (event, hook) in entries("hooks/codex-hooks.json") {
        let command = hook["command"].as_str().unwrap();
        let name = command
            .split(" hook ")
            .nth(1)
            .and_then(|r| r.split(' ').next())
            .unwrap();
        assert!(HOOKS.contains(&name), "{event}: {command}");
        assert_eq!(
            command,
            format!("\"${{PLUGIN_ROOT}}/dist/reflector\" hook {name} --platform codex")
        );
        let windows = format!("cmd /c \"${{PLUGIN_ROOT}}\\dist\\reflector.exe\" hook {name} --platform codex");
        assert_eq!(hook["commandWindows"], windows, "{event}");
    }
}
