#!/usr/bin/env python3
"""End-to-end test with a real agent CLI: `agents.py claude` or `agents.py codex`.

`--installed` installs the plugin with the agent's own plugin commands instead of loading it from
the checkout, and `--from-github` installs what is published on GitHub, exactly as the README says.

`--without-git` is for Claude Code on a Windows machine with no Git: it has no Bash tool then and
runs commands in PowerShell.

The agent, its tools and its hook system are real. Only the model is replaced by a small server
that answers from a script: fail a command three times, write the rule Reflector asks for, run a
command the rule applies to, then use `/reflector`. The test checks what the agent actually sent
to the model. The `/reflector` run keeps permissions on, so it must not depend on a tool call.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
WITHOUT_GIT = "--without-git" in sys.argv
FROM_GITHUB = "--from-github" in sys.argv
INSTALLED = FROM_GITHUB or "--installed" in sys.argv
# The installed runs check a rule in the final message, the others one written between tool calls.
RULE_IN_FINAL_MESSAGE = INSTALLED
RULE = "When using `cp` or `ls` on a path, always check that it exists first because missing paths fail."
LEARN, APPLY = "E2E-LEARN list the fixture folders", "E2E-APPLY list the temp folder"
SLASH = "The user ran `/reflector list`"  # from commands/reflector.md
MARKERS = ("E2E-LEARN", "E2E-APPLY", SLASH)
REQUESTS = []


def texts(value):
    """Every string inside a request, so checks do not depend on the API's nesting."""
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for item in value.values():
            yield from texts(item)
    elif isinstance(value, list):
        for item in value:
            yield from texts(item)


def decide(conversation, results_since_prompt, phase):
    """Returns (text, command): either may be None."""
    if phase == "slash":
        return ("Shown.", None)
    if phase == "apply":
        return (None, "ls .") if results_since_prompt == 0 else ("Listed.", None)
    if results_since_prompt < 3:
        return (None, f"cp /reflector-e2e-missing-{results_since_prompt} copy")
    if "Repeated mistake: pattern p1" not in conversation:
        return ("No rule was requested.", None)
    line = f'I noticed I made this mistake 3 times. Adding rule [p1]: "{RULE}"'
    if RULE_IN_FINAL_MESSAGE:
        return (line, None)
    # Models often write the rule and carry on working, so it is not in their last message.
    return (line, "ls .") if results_since_prompt == 3 else ("Done.", None)


def phase_of(conversation):
    latest = max(MARKERS, key=conversation.rfind)
    return {"E2E-APPLY": "apply", SLASH: "slash"}.get(latest, "learn")


def is_new_request(value):
    return any(marker in text for text in texts(value) for marker in MARKERS)


# ------------------------------------------------------------------ Anthropic Messages API


def shell_of(body):
    tools = {t.get("name") for t in body.get("tools", [])}
    return next((name for name in ("Bash", "PowerShell") if name in tools), None)


def claude_reply(body):
    if not shell_of(body):
        return ("ok", None)  # side requests such as titles
    conversation = "\n".join(texts(body["messages"]))
    results = 0
    for message in body["messages"]:
        content = message.get("content")
        parts = content if isinstance(content, list) else [{"type": "text", "text": content}]
        if is_new_request([p for p in parts if p.get("type") == "text"]):
            results = 0
        results += sum(p.get("type") == "tool_result" for p in parts)
    return decide(conversation, results, phase_of(conversation))


def claude_events(text, command, model, number, shell):
    message = {"id": f"msg_{number}", "type": "message", "role": "assistant", "model": model, "content": [],
               "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": 1, "output_tokens": 1}}
    yield "message_start", {"type": "message_start", "message": message}
    blocks = []
    if text is not None:
        blocks.append(({"type": "text", "text": ""}, {"type": "text_delta", "text": text}))
    if command is not None:
        blocks.append(({"type": "tool_use", "id": f"toolu_{number}", "name": shell, "input": {}},
                       {"type": "input_json_delta", "partial_json": json.dumps({"command": command})}))
    for index, (block, delta) in enumerate(blocks):
        yield "content_block_start", {"type": "content_block_start", "index": index, "content_block": block}
        yield "content_block_delta", {"type": "content_block_delta", "index": index, "delta": delta}
        yield "content_block_stop", {"type": "content_block_stop", "index": index}
    stop = "end_turn" if command is None else "tool_use"
    yield "message_delta", {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None},
                            "usage": {"output_tokens": 1}}
    yield "message_stop", {"type": "message_stop"}


# ------------------------------------------------------------------ OpenAI Responses API


def shell_call(tools, command):
    """Names the shell tool the way this Codex version declares it."""
    for tool in tools:
        name = tool.get("name")
        properties = (tool.get("parameters") or {}).get("properties", {})
        if name in ("exec_command", "shell_command", "shell", "local_shell"):
            if "cmd" in properties:
                return name, {"cmd": command}
            if properties.get("command", {}).get("type") == "array":
                return name, {"command": ["bash", "-lc", command]}
            return name, {"command": command}
    sys.exit(f"FAIL no shell tool offered: {[t.get('name') or t.get('type') for t in tools]}")


def codex_reply(body):
    items = body.get("input", [])
    conversation = "\n".join(texts(items))
    results = 0
    for item in items:
        if item.get("type") == "message" and item.get("role") == "user" and is_new_request(item):
            results = 0
        results += item.get("type") in ("function_call_output", "custom_tool_call_output")
    return decide(conversation, results, phase_of(conversation))


def codex_events(text, command, tools, number):
    response = {"id": f"resp_{number}", "object": "response", "status": "in_progress", "output": []}
    yield "response.created", {"type": "response.created", "response": response}
    items = []
    if text is not None:
        items.append({"type": "message", "id": f"msg_{number}", "role": "assistant", "status": "completed",
                      "content": [{"type": "output_text", "text": text, "annotations": []}]})
    if command is not None:
        name, arguments = shell_call(tools, command)
        items.append({"type": "function_call", "id": f"fc_{number}", "call_id": f"call_{number}", "name": name,
                      "arguments": json.dumps(arguments), "status": "completed"})
    for index, item in enumerate(items):
        yield "response.output_item.added", {"type": "response.output_item.added", "output_index": index,
                                             "item": item}
        yield "response.output_item.done", {"type": "response.output_item.done", "output_index": index, "item": item}
    usage = {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2,
             "input_tokens_details": {"cached_tokens": 0}, "output_tokens_details": {"reasoning_tokens": 0}}
    done = {**response, "status": "completed", "output": items, "usage": usage}
    yield "response.completed", {"type": "response.completed", "response": done}


# ------------------------------------------------------------------ server


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def json(self, value):
        data = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.json({"data": [], "models": []})

    def do_HEAD(self):
        self.send_response(200)
        self.end_headers()

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.headers.get("Content-Encoding") == "zstd":
            raw = subprocess.run(["zstd", "-d"], input=raw, capture_output=True, check=True).stdout
        body = json.loads(raw or b"{}")
        if "count_tokens" in self.path:
            return self.json({"input_tokens": 1})
        if "/messages" in self.path:
            REQUESTS.append(body)
            text, command = claude_reply(body)
            events = claude_events(text, command, body.get("model", "model"), len(REQUESTS), shell_of(body))
            if not body.get("stream"):
                return self.json({"id": "msg_0", "type": "message", "role": "assistant", "model": body.get("model"),
                                  "content": [{"type": "text", "text": "ok"}], "stop_reason": "end_turn",
                                  "usage": {"input_tokens": 1, "output_tokens": 1}})
        elif "/responses" in self.path:
            REQUESTS.append(body)
            text, command = codex_reply(body)
            events = codex_events(text, command, body.get("tools", []), len(REQUESTS))
        else:
            return self.json({})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        for name, data in events:
            self.wfile.write(f"event: {name}\ndata: {json.dumps(data)}\n\n".encode())
        self.wfile.flush()


# ------------------------------------------------------------------ the test


def run(command, env, cwd):
    print("$", " ".join(command), flush=True)
    program = shutil.which(command[0]) or command[0]  # npm installs `.cmd` shims on Windows
    try:
        done = subprocess.run([program, *command[1:]], env=env, cwd=cwd, capture_output=True, text=True,
                              encoding="utf-8", errors="replace", timeout=240, stdin=subprocess.DEVNULL)
    except subprocess.TimeoutExpired as late:
        for output in (late.stdout, late.stderr):
            print(output[-3000:] if output else "(no output)")
        for request in REQUESTS[-2:]:
            print("request:", json.dumps(request.get("input") or request.get("messages"))[-3000:])
        dump_transcripts(Path(env.get("CODEX_HOME") or env["CLAUDE_CONFIG_DIR"]))
        sys.exit(f"FAIL {command[0]} did not finish within 240s, after {len(REQUESTS)} model requests")
    print(done.stdout[-3000:])
    if done.returncode != 0:
        print(done.stderr[-3000:])
        sys.exit(f"FAIL {command[0]} exited with {done.returncode} after {len(REQUESTS)} model requests")


def dump_transcripts(root):
    """The shape of each transcript line, to see what a Stop hook can read."""
    for path in sorted(root.rglob("*.jsonl")):
        print("TRANSCRIPT", path.relative_to(root))
        for line in path.read_text(encoding="utf-8", errors="replace").splitlines()[:80]:
            entry = json.loads(line)
            body = next((entry[k] for k in ("message", "payload") if isinstance(entry.get(k), dict)), entry)
            content = body.get("content")
            kinds = [c.get("type") for c in content if isinstance(c, dict)] if isinstance(content, list) else []
            flags = [k for k in ("isMeta", "isSidechain", "isCompactSummary") if entry.get(k)]
            sample = next((t for t in texts(content if content is not None else body.get("message")) if len(t) > 12), "")
            print(" ", entry.get("type"), body.get("type"), body.get("role"), kinds, flags, repr(sample[:90]))


def main(agent):
    # Agents print characters such as "✔" that a Windows console encoding cannot show.
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_address[1]}"

    source = "kunalmalvi/reflector" if FROM_GITHUB else str(ROOT)
    temp = Path(tempfile.mkdtemp())
    project, data = temp / "project", temp / "data"
    project.mkdir()
    if WITHOUT_GIT:
        if shutil.which("git") or shutil.which("bash", path=os.environ.get("ProgramFiles", "") + "\\Git\\bin"):
            sys.exit("FAIL --without-git needs Git to be absent")
        (project / ".git").mkdir()
    else:
        subprocess.run(["git", "init", "-q"], cwd=project, check=True)
    env = {**os.environ, "REFLECTOR_DATA_DIR": str(data), "REFLECTOR_DEBUG": "1"}

    if agent == "claude":
        env.update(ANTHROPIC_BASE_URL=url, ANTHROPIC_API_KEY="e2e-key", DISABLE_AUTOUPDATER="1",
                   DISABLE_TELEMETRY="1", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
                   CLAUDE_CONFIG_DIR=str(temp / "claude"))
        if WITHOUT_GIT:
            env.pop("CLAUDE_CODE_GIT_BASH_PATH", None)
        plugin = ["--plugin-dir", str(ROOT)]
        if INSTALLED:
            run(["claude", "plugin", "marketplace", "add", source], env, project)
            run(["claude", "plugin", "install", "reflector@reflector"], env, project)
            run(["claude", "plugin", "list"], env, project)
            plugin = []
        base = ["claude", *plugin, "--dangerously-skip-permissions", "-p"]
        run(base + [LEARN], env, project)
        run(base + [APPLY, "--continue"], env, project)
        run(["claude", *plugin, "-p", "/reflector:reflector list", "--continue"], env, project)
    else:
        home = temp / "codex"
        home.mkdir()
        (home / "config.toml").write_text(
            'model = "gpt-5"\nmodel_provider = "e2e"\n\n[model_providers.e2e]\nname = "e2e"\n'
            f'base_url = "{url}/v1"\nenv_key = "E2E_KEY"\nwire_api = "responses"\n'
        )
        env.update(CODEX_HOME=str(home), E2E_KEY="e2e-key")
        run(["codex", "plugin", "marketplace", "add", source], env, project)
        run(["codex", "plugin", "add", "reflector@reflector"], env, project)
        flags = ["--dangerously-bypass-approvals-and-sandbox", "--dangerously-bypass-hook-trust"]
        run(["codex", "exec", *flags, LEARN], env, project)
        run(["codex", "exec", "resume", "--last", *flags, APPLY], env, project)
        run(["codex", "exec", "resume", "--last", *flags, "/reflector list"], env, project)

    dump_transcripts(temp)
    sent = "\n".join(t for request in REQUESTS for t in texts(request))
    states = [json.loads(p.read_text()) for p in (data / "sessions").glob("*.json")] if data.exists() else []
    rules = [r for s in states for r in s.get("rules", []) if r.get("status") == "active"]
    shell = "PowerShell" if WITHOUT_GIT else "Bash"
    checks = {
        "the failed commands were recorded": any(len(s.get("mistakes", [])) >= 3 for s in states),
        "the agent sent the model Reflector's rule request": "Repeated mistake: pattern p1" in sent,
        "the rule from the reply was saved": any(r.get("text") == RULE for r in rules),
        "the rule was injected into a later turn": f"r1. {RULE}" in sent,
        "the model was reminded before a matching call": f"Rule r1 applies to this {shell} call" in sent,
    }
    listed = f"r1  {RULE}"
    if WITHOUT_GIT:
        offered = {shell_of(r) for r in REQUESTS} - {None}
        checks["Claude Code offered PowerShell and no Bash tool"] = offered == {"PowerShell"}
    ran = "The user ran a Reflector command and it has already been executed"
    checks["/reflector list was run by the prompt hook"] = ran in sent and listed in sent
    for name, passed in checks.items():
        print("ok  " if passed else "FAIL", name)
    if not all(checks.values()):
        for request in REQUESTS[-1:]:
            for message in request.get("messages", []):
                for block in message.get("content", []) if isinstance(message.get("content"), list) else []:
                    if block.get("type") == "tool_result" and block.get("is_error"):
                        print("tool error:", json.dumps(block)[:600])
        for state in states:
            print(json.dumps({k: state.get(k) for k in ("platform", "recent_calls", "mistakes", "rules")})[:4000])
        outputs = [item for r in REQUESTS for item in r.get("input", []) if item.get("type") == "function_call_output"]
        for item in outputs[-3:]:
            print("tool output the agent reported:", json.dumps(item)[:1500])
        sys.exit(f"FAIL {agent}: {len(REQUESTS)} model requests")
    print(f"{agent}: all checks passed with {len(REQUESTS)} model requests")


main(sys.argv[1])
