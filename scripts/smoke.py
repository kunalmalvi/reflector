#!/usr/bin/env python3
"""Runs the hook commands of the plugin manifests the way each agent does on this platform.

Claude Code starts the program named by `command` with `args`, without a shell; on Windows that
finds the `.exe`. Codex runs the command string with `sh`, and on Windows runs `commandWindows`
through cmd or PowerShell.
"""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WINDOWS = os.name == "nt"
RULE = "When running `pytest` here, always run it from backend because imports fail at the root."


def shells(platform):
    """(label, function that turns a manifest entry's command into a process invocation)."""
    if platform == "claude":
        return [("direct start", lambda command, args: [command + (".exe" if WINDOWS else ""), *args])]
    if WINDOWS:
        return [
            ("cmd", lambda command, args: f'cmd.exe /C "{command}"'),
            ("powershell", lambda command, args: ["powershell", "-NoProfile", "-Command", command]),
        ]
    return [("sh", lambda command, args: ["sh", "-c", command])]


def scenario(platform, label, invoke):
    file = "hooks/hooks.json" if platform == "claude" else "hooks/codex-hooks.json"
    variable = "CLAUDE_PLUGIN_ROOT" if platform == "claude" else "PLUGIN_ROOT"
    hooks = json.loads((ROOT / file).read_text())["hooks"]
    with tempfile.TemporaryDirectory() as temp:
        project = Path(temp) / "project"
        (project / ".git").mkdir(parents=True)
        env = {**os.environ, variable: str(ROOT), "REFLECTOR_DATA_DIR": str(Path(temp) / "data")}

        def fire(event, **payload):
            entry = hooks[event][0]["hooks"][0]
            command = entry["commandWindows"] if WINDOWS and platform == "codex" else entry["command"]
            command = command.replace("${%s}" % variable, str(ROOT))
            body = {"session_id": "smoke", "cwd": str(project), **payload}
            run_as = invoke(command, entry.get("args", []))
            done = subprocess.run(run_as, input=json.dumps(body), capture_output=True, text=True, env=env, timeout=60)
            if done.returncode != 0 or done.stderr.strip():
                sys.exit(f"FAIL {platform}/{label} {event}: exit {done.returncode}\n{command}\n{done.stderr}")
            return json.loads(done.stdout) if done.stdout.strip() else {}

        def context(out):
            return out.get("hookSpecificOutput", {}).get("additionalContext", "")

        def expect(condition, what, out):
            if not condition:
                sys.exit(f"FAIL {platform}/{label}: {what}: {out}")

        fire("SessionStart", source="startup")
        fire("UserPromptSubmit", prompt="run the tests")
        for number in (1, 2, 3):
            call = {"tool_name": "Bash", "tool_use_id": f"t{number}", "tool_input": {"command": "pytest -q"}}
            fire("PreToolUse", **call)
            error = "Exit code 2\nModuleNotFoundError: No module named 'app'"
            if platform == "claude":
                out = fire("PostToolUseFailure", hook_event_name="PostToolUseFailure", error=error, **call)
            else:
                out = fire("PostToolUse", hook_event_name="PostToolUse", tool_response=error, **call)
        expect("Repeated mistake: pattern p1" in context(out), "no rule request", out)
        out = fire("Stop", stop_hook_active=False, last_assistant_message=f'Adding rule [p1]: "{RULE}"')
        expect("r1 active" in out.get("systemMessage", ""), "rule not saved", out)
        call = {"tool_name": "Bash", "tool_use_id": "t9", "tool_input": {"command": "pytest -q tests"}}
        out = fire("PreToolUse", **call)
        expect("Rule r1 applies" in context(out), "no reminder", out)
        out = fire("SubagentStart", agent_id="a", agent_type="general-purpose")
        expect("r1." in context(out), "subagent did not get the rule", out)
        fire("SubagentStop", agent_id="a", last_assistant_message="done")
        fire("SessionEnd", reason="other")
    print(f"ok   {platform} hooks via {label}")


for agent in ("claude", "codex"):
    for name, run in shells(agent):
        scenario(agent, name, run)
