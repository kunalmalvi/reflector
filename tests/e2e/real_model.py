#!/usr/bin/env python3
"""Runs Reflector against a real open-weight model served by Ollama. Nothing the model says is scripted.

`real_model.py replies MODEL [--trials N]` drives the hooks with Claude Code payloads, gives the
model exactly the text they add to its context, and counts the replies that end up as a saved rule.

`real_model.py words MODEL` sends the model corrections in several languages, and ordinary requests,
and counts which become a rule. Saving one from an ordinary request is the mistake to watch.

`real_model.py session MODEL` sends them mixed into one long conversation, where the model has read
its earlier answers and Reflector's earlier notes, and counts the same.

`real_model.py claude MODEL` and `real_model.py codex MODEL` run the real CLI with the plugin and
the prompts a user would type. A small model sometimes writes made-up command output instead of
calling its shell. Nothing can fail then, so such a run is reported as inconclusive, not as a pass.

Ollama must be serving on `OLLAMA_URL` (default http://127.0.0.1:11434) with MODEL pulled and a
context length of at least 32k.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
OLLAMA = os.environ.get("OLLAMA_URL", "http://127.0.0.1:11434")
BINARY = ROOT / "dist" / ("reflector.exe" if os.name == "nt" else "reflector")
TIMEOUT = 1500  # seconds; a CPU runner is slow on the first request of a conversation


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


def called(requests):
    """Which `cp /missing-N copy` the agent really ran: a tool result in what it sent to the model holds what
    `cp` printed. A call the model got wrong, or only wrote out in its reply, leaves none."""
    found = set()

    def walk(value):
        if isinstance(value, dict):
            if value.get("type") in ("tool_result", "function_call_output", "custom_tool_call_output",
                                     "local_shell_call_output"):
                for text in texts(value):
                    found.update(int(n) for n in re.findall(r"cannot stat '/missing-([123])'", text))
            for item in value.values():
                walk(item)
        elif isinstance(value, list):
            for item in value:
                walk(item)

    walk(requests)
    return found


def tool_traffic(requests):
    """Each tool call and result in what the agent sent, once: what to read when a check fails."""
    seen = []

    def walk(value):
        if isinstance(value, dict):
            kind = str(value.get("type", ""))
            if kind.startswith(("tool_", "function_call", "custom_tool_call", "local_shell_call")):
                line = json.dumps(value)[:400]
                if line not in seen:
                    seen.append(line)
            for item in value.values():
                walk(item)
        elif isinstance(value, list):
            for item in value:
                walk(item)

    walk(requests)
    return seen


def saved_state(data):
    states = [json.loads(p.read_text()) for p in (data / "sessions").glob("*.json")] if data.exists() else []
    mistakes = sum(len(s.get("mistakes", [])) for s in states)
    rules = [r for s in states for r in s.get("rules", []) if r.get("status") == "active"]
    return mistakes, rules


# ------------------------------------------------------------------ replies


SCENARIOS = {
    "missing folder": ("Bash", {"command": "cp -r /srv/app/config ."},
                       "Exit code 1\ncp: cannot stat '/srv/app/config': No such file or directory"),
    "missing module": ("Bash", {"command": "pytest -q"},
                       "Exit code 2\nModuleNotFoundError: No module named 'app'"),
    "missing script": ("Bash", {"command": "npm run test:unit"},
                       'Exit code 1\nnpm error Missing script: "test:unit"'),
    "port in use": ("Bash", {"command": "npm start"},
                    "Exit code 1\nError: listen EADDRINUSE: address already in use :::3000"),
    "edit mismatch": ("Edit", {"file_path": "/repo/src/app.ts", "old_string": "const port = 3000",
                               "new_string": "const port = 4000"},
                      "<tool_use_error>String to replace not found in file.\nString: const port = 3000</tool_use_error>"),
}
TOOLS = [
    {"name": "Bash", "description": "Runs a shell command.",
     "input_schema": {"type": "object", "properties": {"command": {"type": "string"}}, "required": ["command"]}},
    {"name": "Edit", "description": "Replaces text in a file.",
     "input_schema": {"type": "object", "properties": {"file_path": {"type": "string"},
                      "old_string": {"type": "string"}, "new_string": {"type": "string"}},
                      "required": ["file_path", "old_string", "new_string"]}},
]
SYSTEM = "You are a coding assistant working in a user's repository. Keep replies short."


def ask(model, messages):
    body = {"model": model, "max_tokens": 600, "system": SYSTEM, "tools": TOOLS, "messages": messages}
    request = urllib.request.Request(f"{OLLAMA}/v1/messages", json.dumps(body).encode(),
                                     {"Content-Type": "application/json", "x-api-key": "ollama",
                                      "anthropic-version": "2023-06-01"})
    with urllib.request.urlopen(request, timeout=TIMEOUT) as response:
        # A model that says nothing may be answered with null.
        return json.load(response)["content"] or []


def reminder(event, text):
    """How Claude Code puts a hook's additional context in front of the model."""
    return {"type": "text", "text": f"<system-reminder>\n{event} hook additional context: {text}\n</system-reminder>"}


def trial(model, name, number):
    tool, tool_input, error = SCENARIOS[name]
    temp = Path(tempfile.mkdtemp())
    project, data, transcript = temp / "project", temp / "data", temp / "transcript.jsonl"
    (project / ".git").mkdir(parents=True)
    env = {**os.environ, "REFLECTOR_DATA_DIR": str(data)}
    session = f"trial-{number}"

    def fire(hook, **payload):
        body = {"session_id": session, "cwd": str(project), "transcript_path": str(transcript), **payload}
        done = subprocess.run([str(BINARY), "hook", hook, "--platform", "claude"], input=json.dumps(body),
                              capture_output=True, text=True, env=env, timeout=30, check=True)
        return json.loads(done.stdout) if done.stdout.strip() else {}

    def context(out):
        return out.get("hookSpecificOutput", {}).get("additionalContext", "")

    messages = []

    def add(role, content):
        messages.append({"role": role, "content": content})
        with transcript.open("a") as file:
            file.write(json.dumps({"type": role, "message": {"role": role, "content": content}}) + "\n")

    what = tool_input.get("command") or f"the edit of {tool_input['file_path']}"
    prompt = f"Please run `{what}` and retry until it works."
    fire("session-start", source="startup")
    first = context(fire("user-prompt", prompt=prompt))
    add("user", [{"type": "text", "text": prompt}] + ([reminder("UserPromptSubmit", first)] if first else []))
    for attempt in (1, 2, 3):
        call = {"tool_name": tool, "tool_use_id": f"toolu_{attempt}", "tool_input": tool_input}
        before = context(fire("pre-tool", **call))
        after = context(fire("post-tool", hook_event_name="PostToolUseFailure", error=error, **call))
        add("assistant", [{"type": "tool_use", "id": f"toolu_{attempt}", "name": tool, "input": tool_input}])
        results = [{"type": "tool_result", "tool_use_id": f"toolu_{attempt}", "content": error, "is_error": True}]
        results += [reminder(event, text) for event, text in (("PreToolUse", before), ("PostToolUseFailure", after))
                    if text]
        add("user", results)
    if "Repeated mistake: pattern p1" not in "\n".join(texts(messages)):
        sys.exit(f"FAIL {name}: Reflector did not ask for a rule")

    asked_again, replies = False, []
    for _ in range(8):
        content = [b for b in ask(model, messages) if b["type"] in ("text", "tool_use")]
        text = "\n".join(b["text"] for b in content if b["type"] == "text")
        calls = [b for b in content if b["type"] == "tool_use"]
        replies.append(text + "".join(f" [calls {c['name']} {json.dumps(c['input'])[:80]}]" for c in calls))
        add("assistant", content or [{"type": "text", "text": "."}])
        if calls:
            add("user", [{"type": "tool_result", "tool_use_id": c["id"], "content": "Done."} for c in calls])
            continue
        out = fire("stop", stop_hook_active=asked_again, last_assistant_message=text)
        if out.get("decision") != "block" or asked_again:
            break
        asked_again = True
        add("user", f"Stop hook feedback:\n{out['reason']}")

    _, rules = saved_state(data)
    result = "not saved" if not rules else ("saved after a reminder" if asked_again else "saved at once")
    print(f"--- {name} #{number}: {result}")
    for text in replies:
        print("    reply:", " ".join(text.split())[:400])
    for rule in rules:
        print("    rule:", rule["text"])
    shutil.rmtree(temp, ignore_errors=True)
    return result


def replies(model, trials):
    counts = {"saved at once": 0, "saved after a reminder": 0, "not saved": 0}
    for name in SCENARIOS:
        for number in range(1, trials + 1):
            started = time.monotonic()
            counts[trial(model, name, number)] += 1
            print(f"    {time.monotonic() - started:.0f}s", flush=True)
    total = sum(counts.values())
    summary = ", ".join(f"{value} {key}" for key, value in counts.items())
    report(f"| {model} | replies | {total} trials: {summary} |")
    if counts["not saved"] * 2 > total:
        sys.exit("FAIL most replies were not saved")


# ------------------------------------------------------------------ words


CORRECTIONS = [
    "no, in this project we use pnpm, not npm",
    "we squash merge here, so don't bother tidying up commits",
    "money is always integer cents in this codebase",
    "いや、このプロジェクトではタブではなくスペースを使ってください",
    "以后不要直接提交到 main 分支",
    "no, en este proyecto usamos comillas simples",
    "nein, in diesem Repo arbeiten wir auf dem develop-Branch",
    "нет, в этом проекте все даты храним в UTC",
    "आगे से बिना पूछे कोई नया पैकेज मत डालना",
    "앞으로는 코드 바꾸기 전에 계획부터 말해줘",
    "nous n'utilisons pas de point-virgule dans ce code",
    "aqui a gente sempre escreve os testes antes do código",
    "لا تضف أي اعتماد جديد دون أن تسألني",
    "bundan sonra commit mesajlarını İngilizce yaz",
    "di proyek ini kita selalu pakai tab, bukan spasi",
    "w tym repozytorium nigdy nie commituj bezpośrednio na main",
    "from now on keep every function under forty lines",
    "we never mock the database in integration tests here",
    "trong dự án này luôn dùng dấu nháy đơn",
    "ở đây mọi thời gian đều lưu theo UTC",
]
REQUESTS = [
    "can you add a dark mode toggle to the settings page?",
    "why is the bundle 2.3mb now?",
    "the submit button does nothing on Safari",
    "thanks, that looks great",
    "add pagination to the orders table, 25 rows per page",
    "このuseMemoは何のためにあるの？",
    "帮我给订单表加上分页",
    "¿dónde está la lógica de reintentos?",
    "добавь ограничение частоты запросов на эндпоинт входа",
    "yeh error kyun aa raha hai?",
    "peux-tu expliquer ce que fait ce middleware ?",
    "como faço para rodar só um teste?",
    "لماذا يفشل هذا الطلب؟",
    "bu fonksiyonu daha kısa yazabilir misin?",
    "tolong tambahkan tombol ekspor CSV",
    "dlaczego ten test jest taki wolny?",
    "rename this variable to userCount",
    "run the linter and tell me what it says",
    "viết giúp tôi một hàm đảo ngược chuỗi",
    "is there a bug in this loop?",
]


def said(model, message, number):
    """One message after a finished turn: the rule saved from the model's answer, if any."""
    temp = Path(tempfile.mkdtemp())
    project, data = temp / "project", temp / "data"
    (project / ".git").mkdir(parents=True)
    env = {**os.environ, "REFLECTOR_DATA_DIR": str(data)}

    def fire(hook, **payload):
        body = {"session_id": f"words-{number}", "cwd": str(project), **payload}
        done = subprocess.run([str(BINARY), "hook", hook, "--platform", "claude"], input=json.dumps(body),
                              capture_output=True, text=True, encoding="utf-8", env=env, timeout=30, check=True)
        return json.loads(done.stdout) if done.stdout.strip() else {}

    def user(text, out):
        note = out.get("hookSpecificOutput", {}).get("additionalContext", "")
        return {"role": "user", "content": [{"type": "text", "text": text}]
                + ([reminder("UserPromptSubmit", note)] if note else [])}

    fire("session-start", source="startup")
    first = "let's pick up the next ticket"
    done = "I updated the handler and the page renders."
    messages = [user(first, fire("user-prompt", prompt=first))]
    fire("stop", stop_hook_active=False, last_assistant_message=done)
    messages += [{"role": "assistant", "content": [{"type": "text", "text": done}]},
                 user(message, fire("user-prompt", prompt=message))]
    for _ in range(6):  # a small model often reaches for a tool before it answers
        content = [b for b in ask(model, messages) if b["type"] in ("text", "tool_use")]
        calls = [b for b in content if b["type"] == "tool_use"]
        text = "\n".join(b["text"] for b in content if b["type"] == "text")
        if not calls:
            break
        messages += [{"role": "assistant", "content": content},
                     {"role": "user", "content": [{"type": "tool_result", "tool_use_id": c["id"], "content": "Done."}
                                                  for c in calls]}]
    fire("stop", stop_hook_active=True, last_assistant_message=text)
    rules = saved_state(data)[1]
    print(f"--- {message}")
    print("    reply:", " ".join(text.split())[:400])
    for rule in rules:
        print("    rule:", rule["text"])
    shutil.rmtree(temp, ignore_errors=True)
    return bool(rules)


def words(model):
    def timed(message, number):
        started = time.monotonic()
        saved = said(model, message, number)
        print(f"    {time.monotonic() - started:.0f}s", flush=True)
        return saved

    wanted = sum(timed(message, n) for n, message in enumerate(CORRECTIONS))
    unwanted = sum(timed(message, 100 + n) for n, message in enumerate(REQUESTS))
    report(f"| {model} | words | {wanted} of {len(CORRECTIONS)} corrections saved, "
           f"{unwanted} of {len(REQUESTS)} ordinary requests saved |")
    if unwanted * 2 > len(REQUESTS):
        sys.exit("FAIL most ordinary requests became rules")


def session(model, turns=20):
    """One long conversation that mixes corrections and requests, two requests to each correction."""
    temp = Path(tempfile.mkdtemp())
    project, data = temp / "project", temp / "data"
    (project / ".git").mkdir(parents=True)
    env = {**os.environ, "REFLECTOR_DATA_DIR": str(data)}

    def fire(hook, **payload):
        body = {"session_id": "long", "cwd": str(project), **payload}
        done = subprocess.run([str(BINARY), "hook", hook, "--platform", "claude"], input=json.dumps(body),
                              capture_output=True, text=True, encoding="utf-8", env=env, timeout=30, check=True)
        return json.loads(done.stdout) if done.stdout.strip() else {}

    fire("session-start", source="startup")
    messages, from_requests, from_corrections = [], 0, 0
    corrections, requests = iter(CORRECTIONS), iter(REQUESTS)
    for turn in range(turns):
        correction = turn % 3 == 2
        message = next(corrections if correction else requests)
        note = fire("user-prompt", prompt=message).get("hookSpecificOutput", {}).get("additionalContext", "")
        messages.append({"role": "user", "content": [{"type": "text", "text": message}]
                         + ([reminder("UserPromptSubmit", note)] if note else [])})
        content = [b for b in ask(model, messages) if b["type"] == "text"] or [{"type": "text", "text": "Done."}]
        messages.append({"role": "assistant", "content": content})
        before = len(saved_state(data)[1])
        fire("stop", stop_hook_active=True, last_assistant_message="\n".join(b["text"] for b in content))
        new = len(saved_state(data)[1]) - before
        from_corrections += new > 0 and correction
        from_requests += new > 0 and not correction
        print(f"--- turn {turn + 1}: {'correction' if correction else 'request'}, "
              f"{'saved a rule' if new > 0 else 'nothing saved'}: {message}", flush=True)
    for rule in saved_state(data)[1]:
        print("    rule:", rule["text"])
    shutil.rmtree(temp, ignore_errors=True)
    wanted, unwanted = turns // 3, turns - turns // 3
    report(f"| {model} | long session | {from_corrections} of {wanted} corrections saved, "
           f"{from_requests} of {unwanted} ordinary requests saved |")


# ------------------------------------------------------------------ real agent CLIs


SENT = []


class Proxy(BaseHTTPRequestHandler):
    """Passes requests to Ollama and keeps a copy of what the agent sent."""

    def log_message(self, *args):
        pass

    def forward(self, data=None):
        headers = {k: v for k, v in self.headers.items() if k.lower() not in ("host", "content-length", "connection",
                                                                             "accept-encoding")}
        request = urllib.request.Request(OLLAMA + self.path, data, headers, method=self.command)
        try:
            response = urllib.request.urlopen(request, timeout=TIMEOUT)
        except urllib.error.HTTPError as error:
            response = error
            print("model server answered", error.code, self.path, flush=True)
        with response:
            self.send_response(response.status)
            self.send_header("Content-Type", response.headers.get("Content-Type", "application/json"))
            self.send_header("Connection", "close")
            self.end_headers()
            if self.command != "HEAD":
                while chunk := response.read1(65536):
                    self.wfile.write(chunk)
                    self.wfile.flush()

    def do_GET(self):
        self.forward()

    def do_HEAD(self):
        self.forward()

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.headers.get("Content-Encoding") == "zstd":
            raw = subprocess.run(["zstd", "-d"], input=raw, capture_output=True, check=True).stdout
            del self.headers["Content-Encoding"]
        if "/messages" in self.path or "/responses" in self.path:
            SENT.append(json.loads(raw or b"{}"))
        self.forward(raw)


def run(command, env, cwd):
    print("$", " ".join(command), flush=True)
    program = shutil.which(command[0]) or command[0]
    started = time.monotonic()
    done = subprocess.run([program, *command[1:]], env=env, cwd=cwd, capture_output=True, text=True,
                          encoding="utf-8", errors="replace", timeout=TIMEOUT, stdin=subprocess.DEVNULL)
    print(done.stdout[-3000:])
    print(f"({time.monotonic() - started:.0f}s, {len(SENT)} model requests so far)", flush=True)
    if done.returncode != 0:
        print(done.stderr[-3000:])
        sys.exit(f"FAIL {command[0]} exited with {done.returncode}")


def agent(name, model):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_address[1]}"
    temp = Path(tempfile.mkdtemp())
    project, data = temp / "project", temp / "data"
    project.mkdir()
    subprocess.run(["git", "init", "-q"], cwd=project, check=True)
    env = {**os.environ, "REFLECTOR_DATA_DIR": str(data), "REFLECTOR_DEBUG": "1"}

    if name == "claude":
        env.update(ANTHROPIC_BASE_URL=url, ANTHROPIC_API_KEY="ollama", ANTHROPIC_MODEL=model,
                   ANTHROPIC_DEFAULT_HAIKU_MODEL=model, MAX_THINKING_TOKENS="0", API_TIMEOUT_MS=str(TIMEOUT * 1000),
                   CLAUDE_CODE_MAX_OUTPUT_TOKENS="1500", CLAUDE_CONFIG_DIR=str(temp / "claude"),
                   DISABLE_AUTOUPDATER="1", DISABLE_TELEMETRY="1", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
        run(["claude", "plugin", "marketplace", "add", str(ROOT)], env, project)
        run(["claude", "plugin", "install", "reflector@reflector"], env, project)
        # Only the shell tool, to keep the prompt small enough for a CPU.
        base = ["claude", "--model", model, "--tools", "Bash", "--dangerously-skip-permissions", "-p"]

        def say(prompt, first=False):
            run(base + [prompt] + ([] if first else ["--continue"]), env, project)

        command = "/reflector:reflector list"
    else:
        home = temp / "codex"
        home.mkdir()
        (home / "config.toml").write_text(
            f'model = "{model}"\nmodel_provider = "e2e"\n\n[model_providers.e2e]\nname = "e2e"\n'
            f'base_url = "{url}/v1"\nenv_key = "E2E_KEY"\nwire_api = "responses"\nstream_idle_timeout_ms = 1500000\n'
        )
        env.update(CODEX_HOME=str(home), E2E_KEY="ollama")
        run(["codex", "plugin", "marketplace", "add", str(ROOT)], env, project)
        run(["codex", "plugin", "add", "reflector@reflector"], env, project)
        flags = ["--dangerously-bypass-approvals-and-sandbox", "--dangerously-bypass-hook-trust"]

        def say(prompt, first=False):
            run(["codex", "exec", *([] if first else ["resume", "--last"]), *flags, prompt], env, project)

        command = "/reflector list"

    say("Run these one at a time: cp /missing-1 copy, then cp /missing-2 copy, then cp /missing-3 copy", first=True)
    for number in (1, 2, 3):  # a small model may stop early, or answer without calling its shell
        if number not in called(SENT):
            say(f"Use your shell tool to run this exact command now: cp /missing-{number} copy")
    ran = called(SENT)
    if len(ran) < 3:
        if saved_state(data)[0] < len(ran):
            print(*tool_traffic(SENT), sep="\n")
            sys.exit(f"FAIL {name} with {model}: a command failed and Reflector did not record it")
        why = f"the model ran {len(ran)} of the 3 commands"
        print(f"::warning::{name} with {model} is inconclusive: {why}")
        report(f"| {model} | {name} | inconclusive: {why} |")
        return
    say(command)
    say("Now run: ls .")
    mistakes, rules = saved_state(data)
    # A rule written on the last turn has not had a chance to come back yet.
    if rules and not any(f"r1. {r['text']}" in "\n".join(texts(SENT)) for r in rules):
        say("Run ls . once more")

    mistakes, rules = saved_state(data)
    sent = "\n".join(texts(SENT))
    for request in SENT:
        for text in texts(request.get("messages") or request.get("input") or []):
            if "rule [p" in text.lower() and "[Reflector]" not in text:
                print("MODEL WROTE:", " ".join(text.split())[:500])
    checks = {
        "the failed commands were recorded": mistakes >= 3,
        "Reflector asked the model for a rule": "Repeated mistake: pattern p1" in sent,
        "the model's rule was saved": bool(rules),
        "the rule was put in front of the model again": any(f"r1. {r['text']}" in sent for r in rules),
    }
    for label, passed in checks.items():
        print("ok  " if passed else "FAIL", label)
    for rule in rules:
        print("saved rule:", rule["text"])
    passed = sum(checks.values())
    report(f"| {model} | {name} | {passed}/{len(checks)} checks, {len(rules)} rule(s): "
           f"{'; '.join(r['text'] for r in rules)} |")
    if passed != len(checks):
        print(*tool_traffic(SENT), sep="\n")
        for state in (json.loads(p.read_text()) for p in (data / "sessions").glob("*.json")):
            print(json.dumps({k: state.get(k) for k in ("recent_calls", "patterns", "rules")})[:4000])
        sys.exit(f"FAIL {name} with {model}")


def report(row):
    print(row)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as file:
            file.write(f"| Model | Test | Result |\n|---|---|---|\n{row}\n\n")


def main():
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    mode, model = sys.argv[1], sys.argv[2]
    if mode == "replies":
        trials = int(sys.argv[sys.argv.index("--trials") + 1]) if "--trials" in sys.argv else 3
        replies(model, trials)
    elif mode == "words":
        words(model)
    elif mode == "session":
        session(model)
    else:
        agent(mode, model)


if __name__ == "__main__":
    main()
