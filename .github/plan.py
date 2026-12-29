#!/usr/bin/env python3
"""Decides what CI runs, and writes it to `GITHUB_OUTPUT`.

macOS runners queue long and hold up every other result, so the macOS checks run only for a new major
version (X.0.0) or when a run is started by hand with "macos" ticked. The macOS binaries are built
only when the program changed (or for those two cases): otherwise the committed ones still stand.
"""

import json
import os
import re
import subprocess

GITHUB = "https://github.com/"
ANTIGRAVITY = "google-antigravity/antigravity-cli/releases/download/1.6.4/"
CRUSH = "charmbracelet/crush/releases/download/v1.2.1/crush_1.2.1_"
GOOSE = "aaif-goose/goose/releases/download/v1.64.0/goose-x86_64-"
JUNIE = "JetBrains/junie/releases/download/4327.13/junie-eap-4327.13-"
KILO = "Kilo-Org/kilocode/releases/download/v7.11.3/kilo-"
OPENCODE = "anomalyco/opencode/releases/download/"
OPENHANDS = "OpenHands/OpenHands-CLI/releases/download/1.16.0/openhands-"
PI = "earendil-works/pi/releases/download/v1.12.0/pi-"

NPM = {
    "gemini": "@google/gemini-cli@0.74.1",
    "copilot": "@github/copilot@1.0.129",
    "qwen": "@qwen-code/qwen-code@0.33.1",
    "openclaw": "openclaw@2026.12.21",
    "cline": "cline@3.0.77",
    "deepseek": "@deepseek-ai/dsh@0.4.0-rc.1",
}
# name -> {system: (path on GitHub, program inside the archive, name to run it by)}
RELEASE = {
    "antigravity": {
        "linux": (ANTIGRAVITY + "agy_cli_linux_x64.tar.gz", "antigravity", "agy"),
        "macos": (ANTIGRAVITY + "agy_cli_mac_x64.tar.gz", "antigravity", "agy"),
        "windows": (ANTIGRAVITY + "agy_cli_windows_x64.zip", "antigravity.exe", "agy.exe"),
    },
    # No Windows: Junie itself stops with "Incorrect function" on the runner, with or without Reflector.
    "junie": {
        "linux": (JUNIE + "linux-amd64.zip", "junie-app/bin/junie", "junie"),
        "macos": (JUNIE + "macos-amd64.zip", "MacOS/junie", "junie"),
    },
    "goose": {
        "linux": (GOOSE + "unknown-linux-gnu.tar.bz2", "goose", "goose"),
        "macos": (GOOSE + "apple-darwin.tar.bz2", "goose", "goose"),
        "windows": (GOOSE + "pc-windows-msvc.zip", "goose.exe", "goose.exe"),
    },
    "crush": {
        "linux": (CRUSH + "Linux_x86_64.tar.gz", "crush", "crush"),
        "macos": (CRUSH + "Darwin_x86_64.tar.gz", "crush", "crush"),
        "windows": (CRUSH + "Windows_x86_64.zip", "crush.exe", "crush.exe"),
    },
    "opencode": {
        "linux": (OPENCODE + "v2.6.7/opencode-linux-x64.tar.gz", "opencode", "opencode"),
        "macos": (OPENCODE + "v2.6.7/opencode-darwin-x64.zip", "opencode", "opencode"),
        "windows": (OPENCODE + "v2.6.7/opencode-windows-x64.zip", "opencode.exe", "opencode.exe"),
    },
    "opencode1": {"linux": (OPENCODE + "v1.19.6/opencode-linux-x64.tar.gz", "opencode", "opencode")},
    "kilo": {
        "linux": (KILO + "linux-x64.tar.gz", "kilo", "kilo"),
        "macos": (KILO + "darwin-x64.zip", "kilo", "kilo"),
        "windows": (KILO + "windows-x64.zip", "kilo.exe", "kilo.exe"),
    },
    "pi": {
        "linux": (PI + "linux-x64.tar.gz", "pi", "pi"),
        "macos": (PI + "darwin-x64.tar.gz", "pi", "pi"),
        "windows": (PI + "windows-x64.zip", "pi.exe", "pi.exe"),
    },
    "openhands": {
        "linux": (OPENHANDS + "linux-x86_64", "", "openhands"),
        "macos": (OPENHANDS + "macos-intel", "", "openhands"),
    },
}
HERMES = ("curl -fsSL https://hermesagent.com/install.sh | bash -s -- --skip-setup --no-gateway-service "
          "--skip-browser --skip-computer-use --branch v1.1.2")
SCRIPT = {
    "grok": {system: "curl -fsSL https://x.ai/cli/install.sh | bash" for system in ("linux", "macos")},
    "hermes": {system: HERMES for system in ("linux", "macos")},
}
RUNNER = {"linux": "ubuntu-latest", "macos": "macos-15-intel", "windows": "windows-latest"}
# What scripts/vendor.sh puts into dist/: runner -> "target=file name" pairs.
BUILDS = {
    "ubuntu-latest": "x86_64-unknown-linux-musl=reflector-linux-x86_64",
    "ubuntu-24.04-arm": "aarch64-unknown-linux-musl=reflector-linux-aarch64",
    # An Intel Mac links both architectures, and its runners queue far less than Apple silicon ones.
    "macos-15-intel": "x86_64-apple-darwin=reflector-darwin-x86_64 aarch64-apple-darwin=reflector-darwin-aarch64",
    "windows-latest": "x86_64-pc-windows-msvc=reflector.exe",
}


def major(cargo_toml):
    found = re.search(r'^version = "(\d+)\.', cargo_toml, re.M)
    return found and found[1]


def new_major_version(base):
    """Whether Cargo.toml has a higher major version than at `base`."""
    if not base:
        return False
    old = subprocess.run(["git", "show", f"{base}:Cargo.toml"], capture_output=True, text=True).stdout
    return bool(old) and major(old) != major(open("Cargo.toml").read())


def program_changed(base):
    """Whether what goes into the binaries differs from `base`. Yes, if that cannot be told."""
    if not base:
        return True
    diff = ["git", "diff", "--quiet", base, "HEAD", "--", "src", "Cargo.toml", "Cargo.lock"]
    return subprocess.run(diff, capture_output=True).returncode != 0


def harnesses(systems):
    rows = []
    for system in systems:
        commands = {name: f"npm install --global {package}" for name, package in NPM.items()}
        for name, builds in RELEASE.items():
            if system in builds:
                url, inside, run_as = builds[system]
                commands[name] = f"release {url} '{inside}' {run_as}"
        commands.update({name: scripts[system] for name, scripts in SCRIPT.items() if system in scripts})
        rows += [{"name": name, "os": RUNNER[system], "install": command} for name, command in commands.items()]
    return {"include": rows}


def main():
    base = os.environ.get("BASE", "")
    if base:
        subprocess.run(["git", "fetch", "-q", "--depth=1", "origin", base], check=False)
    macos = os.environ.get("ASKED") == "true" or new_major_version(base)
    mac_build = macos or program_changed(base)
    systems = ["linux", "windows"] + (["macos"] if macos else [])
    runners = [RUNNER[s] for s in systems]
    builds = [{"os": runner, "targets": targets} for runner, targets in BUILDS.items()
              if mac_build or not runner.startswith("macos")]
    # Apple silicon has its own runner, used for the macOS checks only.
    smoke = runners + ["ubuntu-24.04-arm"] + (["macos-latest"] if macos else [])
    out = {"os": json.dumps(runners), "build": json.dumps(builds), "smoke": json.dumps(smoke),
           "harnesses": json.dumps(harnesses(systems))}
    with open(os.environ["GITHUB_OUTPUT"], "a") as file:
        file.writelines(f"{key}={value}\n" for key, value in out.items())
    print(f"macOS checks: {str(macos).lower()}, macOS build: {str(mac_build).lower()}")


if __name__ == "__main__":
    main()
