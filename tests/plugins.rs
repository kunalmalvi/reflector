//! The JavaScript plugins, run under Node with the built program. Skipped where there is no Node.
//! The slow stand-in for the program needs a POSIX shell.

#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use common::TempDir;
use reflector::state::Store;
use serde_json::json;

#[test]
fn plugins_behave() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node not found: skipped");
        return;
    }
    let dir = TempDir::new();
    let data = TempDir::new();
    Store::at(data.path())
        .save_config(vec![("preflight", json!("block"))])
        .unwrap();

    // Notes each call and takes a while to answer.
    let slow = dir.join("slow.sh");
    let log = dir.join("slow.log");
    fs::write(
        &slow,
        format!(
            "#!/bin/sh\n{{ echo \"$2\"; cat; echo; }} >> '{}'\nexec sleep 0.3\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&slow, fs::Permissions::from_mode(0o755)).unwrap();

    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/plugins");
    for (file, binary) in [
        ("opencode.js", env!("CARGO_BIN_EXE_reflector")),
        ("cline.js", slow.to_str().unwrap()),
    ] {
        let plugin = fs::read_to_string(format!("{source}/{file}"))
            .unwrap()
            .replace("__REFLECTOR_BINARY__", &json!(binary).to_string())
            .replace(
                "__REFLECTOR_PLATFORM__",
                &json!(file.trim_end_matches(".js")).to_string(),
            );
        fs::write(dir.join(&file.replace(".js", ".mjs")), plugin).unwrap();
    }

    let out = Command::new("node")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/plugins.mjs"))
        .arg(dir.path())
        .env("REFLECTOR_DATA_DIR", data.path())
        .env_remove("REFLECTOR_MODE")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
