#!/usr/bin/env python3
"""`cline_acp.py CLINE... -- PROMPT`: one more prompt in the newest Cline session, over ACP.

`cline --id` always opens the terminal UI, so a second unattended run has no command-line form. The
Agent Client Protocol (`cline --acp`, JSON-RPC lines on stdio) can load a saved session instead.
"""

import json
import os
import subprocess
import sys
from pathlib import Path


def newest_session():
    root = Path(os.environ.get("CLINE_DIR") or Path.home() / ".cline") / "data" / "sessions"
    # Session ids start with the time in milliseconds, so the last name is the newest.
    names = sorted(p.name for p in root.iterdir() if p.is_dir()) if root.is_dir() else []
    if not names:
        sys.exit(f"no Cline session under {root}")
    return names[-1]


def main():
    # A Windows console encoding cannot print every language.
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    split = sys.argv.index("--")
    cli, prompt = sys.argv[1:split], sys.argv[split + 1]
    session = newest_session()
    agent = subprocess.Popen([*cli, "--acp", "--auto-approve", "true"], stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace")

    def send(message):
        agent.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        agent.stdin.flush()

    def call(number, method, params):
        send({"id": number, "method": method, "params": params})
        while True:
            line = agent.stdout.readline()
            if not line:
                sys.exit(f"cline --acp closed during {method}")
            try:
                message = json.loads(line)
            except ValueError:
                print(line, end="")
                continue
            if "method" in message:
                if "id" in message:  # a request from the agent; nothing should need one
                    send({"id": message["id"], "error": {"code": -32601, "message": "not supported"}})
                elif message["method"] == "session/update":
                    update = message.get("params", {}).get("update", {})
                    if update.get("sessionUpdate") == "agent_message_chunk":
                        print(update.get("content", {}).get("text", ""), end="", flush=True)
            elif message.get("id") == number:
                if "error" in message:
                    sys.exit(f"{method} failed: {message['error']}")
                return message.get("result")

    call(1, "initialize", {"protocolVersion": 1, "clientCapabilities": {}})
    call(2, "session/load", {"sessionId": session, "cwd": os.getcwd(), "mcpServers": []})
    call(3, "session/prompt", {"sessionId": session, "prompt": [{"type": "text", "text": prompt}]})
    print()
    agent.stdin.close()
    try:
        agent.wait(timeout=15)
    except subprocess.TimeoutExpired:
        agent.kill()


if __name__ == "__main__":
    main()
