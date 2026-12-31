#!/usr/bin/env python3
"""Times Reflector's hooks and prints the machine they ran on: `bench.py [program]`.

Every time includes starting the program, which is what a harness waits for. The program defaults to
`dist/reflector`, which is what the Claude Code and Codex plugins run: on Linux and macOS a shell
script that picks the binary for the machine. Name a binary, such as
`dist/reflector-linux-x86_64`, to time it without the script. Nothing outside a temporary folder is
read or written.
"""

import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUNS = 100


def cpu():
    try:
        if sys.platform == "linux":
            for line in Path("/proc/cpuinfo").read_text().splitlines():
                if line.startswith(("model name", "Model")):
                    return line.split(":", 1)[1].strip()
        if sys.platform == "darwin":
            return subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True,
                                  text=True, check=True).stdout.strip()
    except (OSError, subprocess.SubprocessError):
        pass
    return platform.processor() or "unknown"


def memory():
    try:
        return f"{os.sysconf('SC_PAGE_SIZE') * os.sysconf('SC_PHYS_PAGES') / 2**30:.0f} GiB"
    except (AttributeError, ValueError, OSError):
        return "unknown"


class Bench:
    def __init__(self, program):
        self.program = str(program)
        temp = Path(tempfile.mkdtemp(prefix="reflector-bench-"))
        self.project = temp / "project"
        (self.project / ".git").mkdir(parents=True)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("REFLECTOR_")}
        self.env.update(REFLECTOR_DATA_DIR=str(temp / "data"), HOME=str(temp), USERPROFILE=str(temp))

    def hook(self, name, session="bench", **payload):
        """Seconds one hook takes."""
        body = json.dumps({"session_id": session, "cwd": str(self.project), **payload}).encode()
        started = time.perf_counter()
        subprocess.run([self.program, "hook", name, "--platform", "claude"], input=body, env=self.env,
                       capture_output=True, check=True, timeout=60)
        return time.perf_counter() - started

    def row(self, label, name, payload, session="bench"):
        times = sorted(self.hook(name, session, **payload(i)) * 1000 for i in range(RUNS))
        print(f"| {label} | {statistics.median(times):.1f} ms | {times[int(RUNS * 0.95)]:.1f} ms |", flush=True)


def call(command, number, **more):
    return {"tool_name": "Bash", "tool_input": {"command": command}, "tool_use_id": f"t{number}", **more}


def failed(command, number, error):
    return call(command, number, hook_event_name="PostToolUseFailure", error=f"Exit code 1\n{error}")


def main():
    default = ROOT / "dist" / ("reflector.exe" if os.name == "nt" else "reflector")
    bench = Bench(Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else default)
    version = subprocess.run([bench.program, "version"], capture_output=True, text=True, check=True).stdout.strip()
    print(f"Reflector {version}, run as {Path(bench.program).name}")
    print(f"System: {platform.system()} {platform.release()} ({platform.machine()})")
    print(f"CPU: {cpu()}, {os.cpu_count()} logical processors")
    print(f"Memory: {memory()}")
    print(f"Runs per step: {RUNS}\n")

    print("| Step | Median | 95th percentile |\n|---|---|---|")
    bench.row("Session start", "session-start", lambda i: {"source": "startup"})
    bench.row("Your message", "user-prompt", lambda i: {"prompt": "add a settings page with a dark mode toggle"})
    bench.row("Your message, a correction", "user-prompt",
              lambda i: {"prompt": "no, that is wrong, from now on always use pnpm"})
    bench.row("Before a tool call", "pre-tool", lambda i: call(f"ls {i}", i))
    bench.row("After a tool call", "post-tool",
              lambda i: call(f"ls {i}", i, hook_event_name="PostToolUse", tool_response="ok"))
    bench.row("After a failure", "post-tool",
              lambda i: failed(f"cat {i}.txt", f"f{i}", "cat: x: No such file or directory"))
    bench.row("End of a turn", "stop",
              lambda i: {"last_assistant_message": "Done. " * 200, "stop_hook_active": False})

    print("\n| 8 MB of | Failed tool | Your message | Reply |\n|---|---|---|---|")
    for label, unit in [("log lines", "INFO request handled id=12345 path=/a/b.js\n"), ("tokens", "token="),
                        ("headers", "Authorization: ")]:
        text = unit * (8_000_000 // len(unit))
        times = (bench.hook("post-tool", **failed("npm test", label, text)),
                 bench.hook("user-prompt", prompt=text),
                 bench.hook("stop", last_assistant_message=text, stop_hook_active=False))
        print(f"| {label} | " + " | ".join(f"{t:.2f} s" for t in times) + " |", flush=True)

    for number in range(500):
        command = f"make target-{'abcdefghij'[number % 10]}{number}x"
        bench.hook("pre-tool", "long", **call(command, number))
        bench.hook("post-tool", "long", **failed(command, number, f"make: *** No rule for x{number}. Stop."))
    print("\nAfter 500 different failures in one session:\n\n| Step | Median | 95th percentile |\n|---|---|---|")
    bench.row("Before a tool call", "pre-tool", lambda i: call(f"ls {i}", 1000 + i), "long")
    bench.row("End of a turn", "stop", lambda i: {"last_assistant_message": "Done.", "stop_hook_active": False},
              "long")


if __name__ == "__main__":
    main()
