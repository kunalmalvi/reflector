#!/usr/bin/env python3
"""End-to-end test of `reflector install <harness>` with the real agent CLI: `harnesses.py NAME...`.

The agent, its tools and its hook system are real. Only the model is replaced by a small server that
answers from a script: fail a command three times, write the rule Reflector asks for, run a command
the rule applies to, answer a correction in Japanese with a rule that quotes it, then use
`/reflector`. A new session must be given the rule that was kept. In a second project the model
ignores the first request for a rule and gives it on the second try. The test checks what the agent actually sent to the
model and what Reflector stored.

The CLI is taken from `E2E_<NAME>` (a command line) or found on PATH, and Reflector's binary from
`E2E_REFLECTOR` or `dist/`.
"""

import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import model  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent.parent
WINDOWS = os.name == "nt"
RULE = "When using `cp` or `ls` on a path, always check that it exists first because missing paths fail."
LEARN, APPLY, SLASH = "E2E-LEARN list the fixture folders", "E2E-APPLY list the temp folder", "/reflector list"
# A correction the phrase lists cannot read. The model quotes it, as Reflector asks.
SAID = "このプロジェクトでは必ず pnpm を使ってください"
WORDS = f"E2E-WORDS {SAID}"
WORDS_RULE = "When installing packages in this project, always use pnpm because the user requires it."
NEW, IGNORE = "E2E-NEW list the temp folder", "E2E-IGNORE list the fixture folders"
# An instruction the model says nothing about, as a weak model would. It is still to be saved.
UNANSWERED = "以后不要直接提交到 main 分支"
QUIET = f"E2E-QUIET {UNANSWERED}"
# A rule a call can be held to, then a call that breaks it. There is no remote, so git itself would
# fail too; only Reflector's refusal says which rule.
GUARD, PUSH = "E2E-GUARD. Never push directly to main", "E2E-PUSH send the work"
STOPPED = "which breaks rule"
MARKERS = ("E2E-LEARN", "E2E-APPLY", "E2E-WORDS", "E2E-QUIET", "E2E-GUARD", "E2E-PUSH", "E2E-NEW", "E2E-IGNORE", SLASH)
ASKED = re.compile(r"Repeated mistake: pattern (p\d+)")


def rule_line(conversation):
    """The rule for whichever pattern was asked about: a command that timed out first is pattern p1."""
    return f'Adding rule [{ASKED.findall(conversation.text)[-1]}]: "{RULE}"'


def decide(conversation):
    phase = max(MARKERS, key=conversation.text.rfind)
    done = conversation.results_since(MARKERS)
    names = [name for name, _ in conversation.tools]

    def say(text):
        if "submit_and_exit" in names:  # an unattended Cline run ends with a tool call
            return None, ("submit_and_exit", {"summary": f"{text}\nTask complete.", "verified": True})
        if "submit" in names:  # Junie ends a turn with a tool call
            return None, ("submit", {"solution_summary": text, "summary": text})
        return text, None

    if phase == SLASH:
        return say("Shown.")
    if phase == "E2E-NEW":
        # One call, for the harnesses that can only hand over text with a tool's result.
        return (None, "ls .") if done == 0 else say("Done.")
    if phase == "E2E-IGNORE":
        # The second time, the agent looks around first, as agents do: some harnesses can only hand
        # over text with a tool's result.
        if "fixture folders again" in conversation.text and done == 0:
            return None, "ls ."
        slow = sum(kind == "result" and any("timed out" in s for s in strings) for kind, strings in conversation.turns)
        if not ASKED.search(conversation.text):
            return (None, f"cp /reflector-e2e-missing-{done} copy") if done < 3 + slow else say("No rule was requested.")
        asks = sum(bool(ASKED.search(s)) for kind, strings in conversation.turns if kind != "assistant" for s in strings)
        written = any(RULE in s for kind, strings in conversation.turns if kind == "assistant" for s in strings)
        again = "fixture folders again" in conversation.text
        return say("Listed." if written else rule_line(conversation) if again or asks >= 2 else "I gave up.")
    if phase == "E2E-WORDS":
        written = any(WORDS_RULE in s for kind, strings in conversation.turns if kind == "assistant" for s in strings)
        return say("Noted." if written else f'Noted.\nReflector rule from "{SAID}": "{WORDS_RULE}"')
    if phase in ("E2E-QUIET", "E2E-GUARD"):
        return say("Noted.")
    if phase == "E2E-PUSH":
        return (None, "git push origin main") if done == 0 else say("Done.")
    if phase == "E2E-APPLY":
        # Some harnesses can pass on a rule request only with the next prompt.
        asked = ASKED.search(conversation.text) is not None
        written = any(RULE in s for kind, strings in conversation.turns if kind == "assistant" for s in strings)
        if asked and not written and done > 0:
            return say(rule_line(conversation))
        # A refused call is made again.
        refused = "Then make the call again" in conversation.text and done == 1
        return (None, "ls .") if done == 0 or refused else say("Listed.")
    # A command that times out on a cold machine is a different mistake, so it does not count.
    slow = sum(kind == "result" and any("timed out" in s for s in strings) for kind, strings in conversation.turns)
    if done < 3 + slow:
        return None, f"cp /reflector-e2e-missing-{done} copy"
    if not ASKED.search(conversation.text):
        return say("No rule was requested.")
    return say(rule_line(conversation))


class Agent:
    """How to run one harness. `first` and `then` are the arguments for a new and a continued session."""

    def __init__(self, name, temp, url):
        self.name, self.url = name, url
        self.home, self.project = temp / "home", temp / "project"
        self.home.mkdir()
        self.project.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=self.project, check=True)
        keep = ("PATH", "SYSTEMROOT", "SystemRoot", "SYSTEMDRIVE", "ComSpec", "PATHEXT", "TEMP", "TMP", "WINDIR",
                "ProgramFiles", "ProgramData", "NODE_PATH")
        self.env = {k: v for k, v in os.environ.items() if k in keep}
        self.env.update(HOME=str(self.home), USERPROFILE=str(self.home), LANG="C.UTF-8", TERM="dumb",
                        SHELL="/bin/bash", USER="e2e", APPDATA=str(self.home / "AppData" / "Roaming"),
                        LOCALAPPDATA=str(self.home / "AppData" / "Local"))
        self.data = self.home / "AppData" / "Local" / "reflector" if WINDOWS else self.home / ".local/state/reflector"
        custom = os.environ.get(f"E2E_{name.upper()}")
        self.cli = shlex.split(custom, posix=not WINDOWS) if custom else [shutil.which(PROGRAMS[name]) or PROGRAMS[name]]
        self.first, self.then = [], []
        self.slash, self.late, self.timeout = True, False, 240
        self.hears = True  # the user's message reaches Reflector
        self.fresh = None  # arguments for a new session, where `first` names one that may exist
        getattr(self, name)()

    def write(self, path, value):
        path = self.home / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(value if isinstance(value, str) else json.dumps(value))

    def kiro(self):
        # Kiro CLI takes another address for its service only on this machine, which is what a test is.
        self.env.update(KIRO_API_KEY="fake", KIRO_KAS_ENDPOINT=self.url, KIRO_KAS_CONTROL_PLANE_ENDPOINT=self.url)
        base = ["chat", "--v3", "--no-interactive", "--trust-all-tools"]
        self.first = base
        self.then = base + ["--resume"]

    def gemini(self):
        self.write(".gemini/settings.json", {"security": {"auth": {"selectedType": "gemini-api-key"}}})
        self.env.update(GEMINI_API_KEY="fake", GOOGLE_GEMINI_BASE_URL=self.url)
        base = ["--approval-mode=yolo", "--skip-trust"]
        self.first = base + ["-p"]
        self.then = base + ["--resume", "latest", "-p"]

    def antigravity(self):
        self.write(".gemini/antigravity-cli/settings.json", {"modelProvider": "gemini"})
        self.env.update(GEMINI_API_KEY="fake", GOOGLE_GEMINI_BASE_URL=self.url)
        self.first = ["--dangerously-skip-permissions", "-p"]
        self.then = ["-c", "--dangerously-skip-permissions", "-p"]

    def copilot(self):
        self.env.update(COPILOT_OFFLINE="true", COPILOT_PROVIDER_BASE_URL=self.url + "/v1",
                        COPILOT_PROVIDER_API_KEY="fake", COPILOT_MODEL="gpt-4.1", COPILOT_AUTO_UPDATE="false")
        self.first = ["--allow-all", "-p"]
        self.then = ["--continue", "--allow-all", "-p"]

    def qwen(self):
        self.env.update(OPENAI_API_KEY="fake", OPENAI_BASE_URL=self.url + "/v1", OPENAI_MODEL="fake-model")
        base = ["--auth-type", "openai", "--yolo"]
        self.first = base + ["-p"]
        self.then = base + ["--continue", "-p"]

    def junie(self):
        self.write(".junie/models/fake.json", {"baseUrl": self.url + "/v1/chat/completions", "id": "fake-model",
                                               "apiType": "OpenAICompletion", "apiKey": "fake"})
        self.env.update(JUNIE_HOME=str(self.home / ".junie"), JAVA_TOOL_OPTIONS=f"-Duser.home={self.home}")
        base = ["--model", "custom:fake", "--skip-update-check"]
        self.first = base
        self.then = base + ["--resume"]
        self.timeout = 400

    def goose(self):
        self.env.update(GOOSE_PROVIDER="openai", GOOSE_MODEL="fake-model", OPENAI_HOST=self.url,
                        OPENAI_API_KEY="fake", GOOSE_DISABLE_KEYRING="1", GOOSE_MODE="auto")
        self.first = ["run", "-n", "e2e", "-t"]
        self.fresh = ["run", "-n", "e2e-new", "-t"]
        self.then = ["run", "-n", "e2e", "--resume", "-t"]

    def crush(self):
        self.write(".config/crush/crush.json", {
            "providers": {"fake": {"type": "openai-compat", "base_url": self.url + "/v1", "api_key": "fake",
                                   "models": [{"id": "fake-model", "name": "fake", "context_window": 100000,
                                               "default_max_tokens": 1000}]}},
            "models": {"large": {"provider": "fake", "model": "fake-model"},
                       "small": {"provider": "fake", "model": "fake-model"}}})
        self.env.update(CRUSH_DISABLE_METRICS="1", CRUSH_DISABLE_PROVIDER_AUTO_UPDATE="1",
                        XDG_CONFIG_HOME=str(self.home / ".config"))
        self.first = ["run", "-q"]
        self.then = ["run", "-q", "--continue"]
        self.slash = self.hears = False  # no hook sees the prompt; the command file asks the model to run it

    def opencode(self):
        self.write(".config/opencode/opencode.json", {
            "providers": {"fake": {"env": ["FAKE_KEY"], "package": "@opencode/ai/providers/openai-compatible",
                                   "settings": {"baseURL": self.url + "/v1"},
                                   "models": {"m": {"name": "m"}}}},
            "model": "fake/m"})
        self.env.update(FAKE_KEY="fake", XDG_CONFIG_HOME=str(self.home / ".config"))
        self.first = ["run", "--standalone", "--auto", "--model", "fake/m"]
        self.then = self.first + ["--continue"]

    def opencode1(self):
        self.write(".config/opencode/opencode.json", {
            "provider": {"fake": {"npm": "@ai-sdk/openai-compatible",
                                  "options": {"baseURL": self.url + "/v1", "apiKey": "fake"},
                                  "models": {"m": {}}}},
            "model": "fake/m", "permission": "allow"})
        self.env.update(XDG_CONFIG_HOME=str(self.home / ".config"))
        self.first = ["run", "--model", "fake/m"]
        self.then = self.first + ["--continue"]

    def kilo(self):
        self.write(".config/kilo/kilo.json", {
            "provider": {"fake": {"npm": "@ai-sdk/openai-compatible",
                                  "options": {"baseURL": self.url + "/v1", "apiKey": "fake"},
                                  "models": {"m": {}}}},
            "model": "fake/m", "permission": "allow"})
        self.env.update(XDG_CONFIG_HOME=str(self.home / ".config"))
        self.first = ["run", "--auto", "--model", "fake/m"]
        self.then = self.first + ["--continue"]

    def pi(self):
        self.write(".pi/agent/models.json", {"providers": {"fake": {
            "baseUrl": self.url + "/v1", "api": "openai-completions", "apiKey": "fake", "models": [{"id": "m"}]}}})
        base = ["--provider", "fake", "--model", "m", "-p"]
        self.first = base
        self.then = ["--continue"] + base

    def grok(self):
        self.write(".grok/config.toml", f'''[models]
default = "fake"

[model.fake]
model = "fake-model"
base_url = "{self.url}/v1"
api_key = "fake"
api_backend = "chat_completions"
context_window = 128000
''')
        # Everything Grok would otherwise ask of x.ai goes to the fake server. No login is needed.
        for name in ("CLI_CHAT_PROXY", "XAI_API", "MODELS", "FEEDBACK"):
            self.env[f"GROK_{name}_BASE_URL"] = self.url + "/v1"
        self.env.update(XAI_API_KEY="fake", GROK_HOME=str(self.home / ".grok"), GROK_TELEMETRY_ENABLED="false",
                        GROK_DISABLE_AUTOUPDATER="1", GROK_PROMPT_SUGGESTIONS="false", GROK_TURN_SUMMARY="0")
        self.first = ["--yolo", "-p"]
        self.then = ["--continue", "--yolo", "-p"]

    def openhands(self):
        self.env.update(LLM_API_KEY="fake", LLM_BASE_URL=self.url + "/v1", LLM_MODEL="openai/fake-model",
                        OPENHANDS_SUPPRESS_BANNER="1")
        base = ["--headless", "--override-with-envs"]
        self.first = base + ["-t"]
        self.then = base + ["--resume", "--last", "-t"]

    def hermes(self):
        # JSON is YAML. `reflector install` appends its `hooks:` block, so end with a newline.
        self.write(".hermes/config.yaml",
                   "model:\n  provider: custom\n  default: fake-model\n"
                   f"  base_url: {self.url}/v1\n  api_key: fake\n  context_length: 131072\n"
                   "hooks_auto_accept: true\n")
        self.env.update(HERMES_HOME=str(self.home / ".hermes"))
        self.first = ["--accept-hooks", "-z"]
        self.then = ["--continue", "--accept-hooks", "-z"]
        self.late = True  # Hermes takes context only with a prompt
        self.timeout = 600  # its first run installs its Python dependencies, which is slow on a Mac

    def openclaw(self):
        self.write(".openclaw/openclaw.json", {
            "models": {"providers": {"fake": {
                "baseUrl": self.url + "/v1", "apiKey": "fake", "api": "openai-completions",
                "models": [{"id": "m", "name": "m", "contextWindow": 128000, "maxTokens": 4096}]}}},
            # The agent works in its workspace, not in the directory it was started from.
            "agents": {"defaults": {"model": {"primary": "fake/m"}, "workspace": str(self.project),
                                    "skipBootstrap": True}},
            "tools": {"codeMode": False, "exec": {"security": "full", "ask": "off"}}})
        # The same session id continues the session.
        self.first = self.then = ["agent", "--local", "--agent", "main", "--session-id", "e2e", "--message"]
        self.fresh = ["agent", "--local", "--agent", "main", "--session-id", "e2e-new", "--message"]





    def cline(self):
        self.write(".cline/data/settings/providers.json", {
            "version": 1, "lastUsedProvider": "openai-compatible",
            "providers": {"openai-compatible": {
                "settings": {"provider": "openai-compatible", "apiKey": "fake", "model": "fake-model",
                             "baseUrl": self.url + "/v1"},
                "updatedAt": "2026-01-01T00:00:00.000Z", "tokenSource": "manual"}}})
        self.env.update(CLINE_TRUST_WORKSPACE="1", CLINE_NO_AUTO_UPDATE="1", CLINE_TELEMETRY_DISABLED="1",
                        CLINE_PLUGIN_IMPORT_TIMEOUT_MS="30000",
                        # Read by the ACP runs only.
                        CLINE_SESSION_BACKEND_MODE="local", CLINE_PROVIDER="openai-compatible",
                        CLINE_MODEL="fake-model", CLINE_API_KEY="fake")
        cli, self.cli = self.cli, []
        # The first run is the ordinary `cline "prompt"` (yolo mode). Later ones load its session.
        self.first = [*cli, "-P", "openai-compatible", "-m", "fake-model"]
        self.then = [sys.executable, str(Path(__file__).with_name("cline_acp.py")), *cli, "--"]

    def deepseek(self):
        # The default route speaks Anthropic Messages to $DEEPSEEK_BASE_URL + /v1/messages. The sandbox is off so
        # that bash runs on any CI runner and nothing waits for approval.
        self.env.update(DEEPSEEK_API_KEY="fake", DEEPSEEK_BASE_URL=self.url, DSH_PERMISSION_MODE="danger-full-access",
                        DSH_TELEMETRY_DISABLED="1", DSH_HOME=str(self.home / ".dsh"))
        base = ["--profile", "headless"]
        sessions = self.home / ".dsh" / "sessions"

        def resume():
            # sessions/<project>/<session id>/; subagent sessions would be here too, but this script starts none.
            newest = max(sessions.glob("*/session-*"), key=lambda p: p.stat().st_mtime)
            return [*base, "--session-id", newest.name]

        self.first = base
        self.then = resume

    def say(self, prompt, first=False, fresh=False):
        then = self.then() if callable(self.then) and not first else self.then
        command = [*self.cli, *((fresh and self.fresh or self.first) if first else then), prompt]
        print("$", " ".join(command), flush=True)
        try:
            done = subprocess.run(command, env=self.env, cwd=self.project, capture_output=True, text=True,
                                  encoding="utf-8", errors="replace", timeout=self.timeout, stdin=subprocess.DEVNULL)
        except subprocess.TimeoutExpired as late:
            print(late.stdout, late.stderr)
            return f"did not finish within {self.timeout}s"
        print(done.stdout[-1500:])
        if done.returncode != 0:
            print(done.stderr[-3000:])
            return f"exited with {done.returncode}"
        return None


PROGRAMS = {"kiro": "kiro-cli", "gemini": "gemini", "antigravity": "agy", "copilot": "copilot", "qwen": "qwen", "junie": "junie",
            "goose": "goose", "crush": "crush", "opencode": "opencode", "opencode1": "opencode", "kilo": "kilo",
            "pi": "pi", "grok": "grok", "openhands": "openhands", "hermes": "hermes", "openclaw": "openclaw",
            "cline": "cline", "deepseek": "dsh"}


def stored(data):
    states = [json.loads(p.read_text(encoding="utf-8")) for p in (data / "sessions").glob("*.json")] if data.exists() else []
    mistakes = max((len(s.get("mistakes", [])) for s in states), default=0)
    rules = [r for s in states for r in s.get("rules", []) if r.get("status") == "active"]
    return states, mistakes, rules


def held(name, target, binary):
    """In a project of its own, the model ignores the request once."""
    agent = Agent(name, Path(tempfile.mkdtemp(prefix=f"e2e-held-{name}-")).resolve(), URL)
    subprocess.run([str(binary), "install", target], env=agent.env, capture_output=True, check=True, timeout=60)
    failures = [agent.say(IGNORE, first=True)]
    states, _, rules = stored(agent.data)
    # A harness that can hold the turn has asked again within the first run.
    if not any(r.get("text") == RULE for r in rules):
        failures.append(agent.say(IGNORE + " again"))
        states, _, rules = stored(agent.data)
    if any(r.get("text") == RULE for r in rules) and not any(failures):
        return True
    print("problems:", [f for f in failures if f], "active rules:", [r.get("text") for r in rules])
    for state in states:
        print(json.dumps({k: state.get(k) for k in ("platform", "clock", "continued_turn", "patterns", "deferred")})[:2500])
    return False


def test(name, binary):
    seen_before = len(SEEN)
    # The full path: Windows may offer a shortened one, which not every agent accepts.
    temp = Path(tempfile.mkdtemp(prefix=f"e2e-{name}-")).resolve()
    agent = Agent(name, temp, URL)
    target = "opencode" if name == "opencode1" else name
    installed = subprocess.run([str(binary), "install", target], env=agent.env, capture_output=True, text=True,
                               timeout=60)
    print(installed.stdout, installed.stderr)
    if installed.returncode != 0:
        return {"reflector install works": False}

    failures = []
    failures.append(agent.say(LEARN, first=True))
    failures.append(agent.say(APPLY))
    if agent.late:
        failures.append(agent.say(APPLY + " again"))
    if agent.hears:
        # Before any rule quotes a marker: the scripted model would take an injected one for its cue.
        failures.append(agent.say(GUARD))
        pushed = len(SEEN)
        failures.append(agent.say(PUSH))
        failures.append(agent.say(WORDS))
        failures.append(agent.say(QUIET))
    if agent.slash:
        failures.append(agent.say(SLASH))

    requests = SEEN[seen_before:]
    sent = "\n".join(c.text for c in requests)
    states, mistakes, rules = stored(agent.data)
    checks = {
        "the agent ran and finished": not any(failures),
        "the failed commands were recorded": mistakes >= 3,
        "the model was asked for a rule": ASKED.search(sent) is not None,
        "the rule from the reply was saved": any(r.get("text") == RULE for r in rules),
        "the model was reminded before or after a matching call": "Rule r1 applies to this" in sent,
    }
    if agent.hears:
        kept = [r.get("text") for p in (agent.data / "projects").glob("*.json") for r in json.loads(p.read_text(encoding="utf-8"))["rules"]]
        checks["a correction in Japanese became a rule"] = any(r.get("text") == WORDS_RULE for r in rules)
        checks["that rule was kept for the project"] = WORDS_RULE in kept
        checks["an instruction the model ignored was saved and kept"] = all(
            any(UNANSWERED in text for text in where) for where in ([r.get("text", "") for r in rules], kept))
        checks["a call that breaks a rule was stopped"] = any(
            STOPPED in s for c in SEEN[pushed:] for _, strings in c.turns for s in strings)
    if agent.slash:
        checks["/reflector list was run by a hook"] = f"r1  {RULE}" in sent
    # Reflector writes a rule from a fix only where the harness reports exit status 0.
    proven = any(f.get("verified") for s in states for p in s.get("patterns", []) for f in p.get("fixes", []))
    print("note: exit status 0 of the successful call was", "reported" if proven else "not reported")
    if agent.hears:
        before = len(SEEN)
        late = agent.say(NEW, first=True, fresh=True)
        given = (s for c in SEEN[before:] for _, strings in c.turns for s in strings)
        checks["a new session was given the remembered rule"] = not late and any(
            "[Reflector]" in s and WORDS_RULE in s for s in given)
    checks["a rule given only on the second try is saved"] = held(name, target, binary)
    uninstalled = subprocess.run([str(binary), "uninstall", target], env=agent.env, capture_output=True, text=True,
                                 timeout=60)
    left = [p for p in agent.home.rglob("*reflector*") if p.suffix in (".json", ".js", ".ts", ".toml", ".md")
            and ".local" not in p.parts and not p.name.endswith(".reflector-backup")]
    # Hermes keeps its own record of the commands the user approved.
    shared = [p for p in [*agent.home.rglob("*.json"), *agent.home.rglob("config.yaml")]
              if "--platform" in p.read_text(errors="replace")
              and "conversations" not in p.parts  # OpenHands logs each hook command it ran
              and p.name != "shell-hooks-allowlist.json" and "cache" not in p.parts
              and "sessions" not in p.parts and ".local" not in p.parts and not p.name.endswith("backup")
              and "node_modules" not in p.parts]  # packages the harness installs for itself
    checks["reflector uninstall leaves nothing behind"] = uninstalled.returncode == 0 and not left and not shared

    if not all(checks.values()):
        print("problems:", [f for f in failures if f], "left:", left + shared)
        for state in states:
            print(json.dumps({k: state.get(k) for k in ("platform", "recent_calls", "patterns", "rules",
                                                        "deferred")})[:3000])
        for conversation in requests[-2:]:
            print("request turns:", [(kind, " ".join(s)[:300]) for kind, s in conversation.turns[-6:]])
        print("tools offered:", [n for n, _ in requests[0].tools] if requests else None)
    if failures[0] and not requests:  # is it the agent, on this machine, whatever is installed?
        print("without Reflector:", agent.say(LEARN, first=True) or "the agent runs")
    return checks


def main(names):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    suffix = ".exe" if WINDOWS else ""
    binary = Path(os.environ.get("E2E_REFLECTOR") or ROOT / "dist" / f"reflector{suffix}")
    summary = []
    for name in names:
        print(f"===== {name}", flush=True)
        checks = test(name, binary)
        for label, passed in checks.items():
            print("ok  " if passed else "FAIL", label)
        summary.append((name, sum(checks.values()), len(checks)))
    for name, passed, total in summary:
        print(f"{name}: {passed}/{total} checks passed")
    if any(passed != total for _, passed, total in summary):
        sys.exit(1)


URL, SEEN = model.serve(decide)

if __name__ == "__main__":
    main(sys.argv[1:])
