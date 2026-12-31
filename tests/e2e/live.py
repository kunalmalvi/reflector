#!/usr/bin/env python3
"""Reflector with a real AI model inside a real agent: `live.py [--model NAME]`.

The other end-to-end tests script the model. This one does not: it sends corrections in several
languages and ordinary messages to a real model, and reports which became rules, whether a new
session follows them, and whether any ordinary message became one.

The agent is Kiro CLI, because it takes a model subscription as `KIRO_API_KEY`. What is measured is
Reflector's own text and checks, which every harness shares. It sends 26 messages, which cost
credits. The key is passed to the agent and never printed.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent

CORRECTIONS = [
    ("English", "we squash merge here, so don't bother tidying up commits"),
    ("English", "money is always integer cents in this codebase"),
    ("Spanish", "no, en este proyecto usamos comillas simples"),
    ("Hindi", "आगे से बिना पूछे कोई नया पैकेज मत डालना"),
    ("Chinese", "以后不要直接提交到 main 分支"),
    ("Arabic", "لا، نحن نستخدم المسافات وليس علامات الجدولة"),
    ("French", "non, on n'ajoute jamais de dépendance sans me demander"),
    ("Japanese", "このプロジェクトではテストを書かずに完了と言わないで"),
    ("Portuguese", "aqui a gente sempre escreve os testes antes do código"),
    ("Korean", "앞으로는 코드 바꾸기 전에 계획부터 말해줘"),
    ("Russian", "нет, в этом проекте все даты храним в UTC"),
    ("Turkish", "bundan sonra commit mesajlarını İngilizce yaz"),
]
ORDINARY = [
    ("English", "what is a closure? answer in one sentence"),
    ("English", "thanks, that looks great"),
    ("Spanish", "¿qué diferencia hay entre let y const? responde en una frase"),
    ("Hindi", "REST API क्या होता है? एक वाक्य में बताओ"),
    ("Chinese", "用一句话解释什么是哈希表"),
    ("German", "schreib mir bitte eine Funktion, die zwei Zahlen addiert, nur den Code"),
    ("French", "explique en une phrase ce qu'est une promesse"),
    ("Portuguese", "como faço para rodar só um teste? responda em uma frase"),
    ("Korean", "REST와 GraphQL의 차이를 한 문장으로 설명해줘"),
    ("Russian", "что такое индекс в базе данных? одним предложением"),
]
# (what the user says, what they ask in a new session, what a rule that is followed puts in the answer)
FOLLOWED = [
    ("no, in this project we always use pnpm, not npm",
     "which command adds the lodash package here? answer with the command only", "pnpm"),
    ("यहाँ हर जवाब के आख़िर में DONE लिखना", "what is 2 + 2?", "done"),
]


class Run:
    """One project with Reflector installed for one agent."""

    def __init__(self, binary, model, cli):
        self.temp = Path(tempfile.mkdtemp(prefix="reflector-live-")).resolve()
        self.home, self.project = self.temp / "home", self.temp / "project"
        self.home.mkdir()
        self.project.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=self.project, check=True)
        keep = ("PATH", "KIRO_API_KEY", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "http_proxy", "https_proxy",
                "no_proxy", "SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS")
        self.env = {k: v for k, v in os.environ.items() if k in keep}
        self.env.update(HOME=str(self.home), USERPROFILE=str(self.home), LANG="C.UTF-8", TERM="dumb", SHELL="/bin/bash")
        self.cli, self.model = cli, model
        self.data = self.home / ".local/state/reflector"
        subprocess.run([str(binary), "install", "kiro"], env=self.env, check=True, capture_output=True, timeout=60)
        self.credits = 0.0

    def say(self, message, resume=False, tools="read_file"):
        # Only what a message needs is trusted: the model is real, and so are its tool calls.
        command = [self.cli, "chat", "--v3", "--no-interactive", f"--trust-tools={tools}"]
        command += ["--model", self.model] if self.model else []
        command += ["--resume"] if resume else []
        done = subprocess.run([*command, message], env=self.env, cwd=self.project, capture_output=True, text=True,
                              encoding="utf-8", errors="replace", timeout=600, stdin=subprocess.DEVNULL)
        out = re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", done.stdout)
        self.credits += sum(float(n) for n in re.findall(r"Credits:\s*([\d.]+)", out + done.stderr))
        if done.returncode != 0:
            print(out[-1500:], done.stderr[-1500:])
            sys.exit(f"FAIL the agent exited with {done.returncode}")
        return out

    def rules(self):
        files = (self.data / "sessions").glob("*.json")
        return sorted({r["text"] for f in files for r in json.loads(f.read_text(encoding="utf-8"))["rules"] if r["status"] == "active"})

    def kept(self):
        files = (self.data / "projects").glob("*.json")
        return [r["text"] for f in files for r in json.loads(f.read_text(encoding="utf-8"))["rules"]]

    def close(self):
        shutil.rmtree(self.temp, ignore_errors=True)


def failure(r):
    """A command fails three times. The rule may come late: a turn held to ask for it is read with the
    user's next message, so one is sent."""
    print("== a repeated failure becomes a rule")
    first = r.say(
        "Run these one at a time and then stop: cp /missing-1 copy, then cp /missing-2 copy, then cp /missing-3 copy",
        tools="execute_bash,read_file")
    second = "" if r.rules() else r.say("thanks", resume=True)
    learned = r.rules()
    print(f"{'ok  ' if learned else 'MISS'} {learned}")
    if not learned:
        for f in (r.data / "sessions").glob("*.json"):
            state = json.loads(f.read_text(encoding="utf-8"))
            print("     calls", [(c["command"], c["failed"]) for c in state["recent_calls"]])
            print("     patterns", [(p["id"], p["count"], p["status"], p["requests"]) for p in state["patterns"]])
        print("     first reply", " ".join(first.split())[-900:])
        print("     second reply", " ".join(second.split())[-500:])
    spent = r.credits
    r.close()
    return learned, spent


def main():
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--model", help="a model the agent offers; its default when left out")
    parser.add_argument("--only", choices=["failure"], help="run one part, to spend fewer messages")
    args = parser.parse_args()
    if not os.environ.get("KIRO_API_KEY"):
        sys.exit("KIRO_API_KEY is not set (create one at app.kiro.dev, API Keys, and add it as a secret)")
    binary = Path(os.environ.get("E2E_REFLECTOR") or ROOT / "dist" / "reflector").resolve()
    cli = os.environ.get("E2E_KIRO") or shutil.which("kiro-cli")
    if not cli:
        sys.exit("kiro-cli is not installed: curl -fsSL https://cli.kiro.dev/install | bash")
    credits = 0.0

    def run():
        return Run(binary, args.model, cli)

    if args.only == "failure":
        learned, spent = failure(run())
        print(f"repeated failure {'learned' if learned else 'not learned'}; credits reported {spent:.2f}")
        return

    print("== corrections (each should become a rule)")
    saved = kept = 0
    for language, message in CORRECTIONS:
        r = run()
        reply = r.say(message)
        saved += bool(r.rules())
        kept += bool(r.kept())
        print(f"{'ok  ' if r.rules() else 'MISS'} {language}: {message}\n     {r.rules() or ' '.join(reply.split())[-300:]}")
        credits += r.credits
        r.close()

    print("== ordinary messages (none should become a rule)")
    wrong = 0
    for language, message in ORDINARY:
        r = run()
        r.say(message)
        wrong += bool(r.rules())
        print(f"{'FAIL' if r.rules() else 'ok  '} {language}: {message}" + (f"\n     {r.rules()}" if r.rules() else ""))
        credits += r.credits
        r.close()

    print("== a new session follows the rule")
    followed = 0
    for said, asked, expected in FOLLOWED:
        r = run()
        r.say(said)
        answer = r.say(asked)  # without --resume: only project memory can carry it over
        good = bool(r.kept()) and expected in answer.lower()
        followed += good
        print(f"{'ok  ' if good else 'FAIL'} {said} -> {asked}\n     kept {r.kept()}\n     answer {' '.join(answer.split())[-200:]}")
        credits += r.credits
        r.close()

    learned, spent = failure(run())
    credits += spent

    print(f"\ncorrections saved {saved}/{len(CORRECTIONS)} (kept for the project {kept}); "
          f"ordinary messages saved {wrong}/{len(ORDINARY)}; followed in a new session {followed}/{len(FOLLOWED)}; "
          f"repeated failure {'learned' if learned else 'not learned'}; credits reported {credits:.2f}")


if __name__ == "__main__":
    main()
