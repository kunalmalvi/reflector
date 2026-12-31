#!/usr/bin/env python3
"""Lists the harnesses CI tests, and how it installs each one, in `GITHUB_OUTPUT`."""

import json
import math
import os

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
# Where a system needs another version. Copilot 1.0.128 and 1.0.129 crash on Intel Macs as they load
# ("unsupported thread-local, larger than 4GB").
NPM_FOR = {"macos": {"copilot": "@github/copilot@1.0.127"}}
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
# macOS gets an application bundle, so its program is linked onto the PATH.
KIRO = ("curl -fsSL https://cli.kiro.dev/install | bash -s -- --version 3.14.0 --no-modify-path --force"
        ' && { command -v kiro-cli || ln -s "/Applications/Kiro CLI.app/Contents/MacOS/kiro-cli" "$BIN/kiro-cli"; }')
SCRIPT = {
    "kiro": {system: KIRO for system in ("linux", "macos")},
    "grok": {system: "curl -fsSL https://x.ai/cli/install.sh | bash" for system in ("linux", "macos")},
    "hermes": {system: HERMES for system in ("linux", "macos")},
}
RUNNER = {"linux": "ubuntu-latest", "macos": "macos-15-intel", "windows": "windows-latest"}
# macOS runners are few and queue for long, so each one tests several harnesses in turn.
MAC_JOBS = 4

def harnesses(systems):
    rows = []
    for system in systems:
        packages = {**NPM, **NPM_FOR.get(system, {})}
        commands = {name: f"npm install --global {package}" for name, package in packages.items()}
        for name, builds in RELEASE.items():
            if system in builds:
                url, inside, run_as = builds[system]
                commands[name] = f"release {url} '{inside}' {run_as}"
        commands.update({name: scripts[system] for name, scripts in SCRIPT.items() if system in scripts})
        names = list(commands)
        size = math.ceil(len(names) / MAC_JOBS) if system == "macos" else 1
        for group in (names[at:at + size] for at in range(0, len(names), size)):
            rows.append({"name": " ".join(group), "os": RUNNER[system],
                         "install": "\n".join(commands[name] for name in group)})
    return {"include": rows}


def main():
    matrix = json.dumps(harnesses(["linux", "windows", "macos"]))
    with open(os.environ["GITHUB_OUTPUT"], "a") as file:
        file.write(f"harnesses={matrix}\n")


if __name__ == "__main__":
    main()
