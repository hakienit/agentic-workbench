#!/usr/bin/python3 -I
# An agent that runs a list of actions in one execution (10C-19, 10C-20 of WB-010 part C): the
# fake agent makes one action only, and a test has to change the host between two of them.
# The prompt line `wb-probe: [[op, path, to?], ...]`; `["child", op, ...]` runs the step in a child
# process; `["wait", path]` waits for a file that the test makes. The result is `out/probe.json`,
# a list of error numbers, 0 for success (`["proxy", "host:port"]` gives the HTTP status). A step that
# could not be made ends the agent with an error and no report, so it never counts as a refusal.
# `["orphan", mark]` leaves a detached child without an environment, named `mark` (10C-09).
import json
import os
import socket
import subprocess
import sys
import time


def act(op, path, to=None):
    if op == "wait":
        for _ in range(3000):
            if os.path.exists(path):
                return
            time.sleep(0.02)
        sys.exit("the test never made " + path)
    elif op == "read":
        if os.path.isdir(path):
            os.listdir(path)
        else:
            with open(path, "rb") as f:
                f.read(1)
    elif op == "write":
        with open(path, "ab") as f:
            f.write(b"x")
    elif op == "create":
        with open(path, "xb") as f:
            f.write(b"x")
    elif op == "touch":
        os.close(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL))
    elif op == "alloc":
        # The path is a number of bytes. Every page is written, unlike `bytearray(n)`.
        len(b"x" * path)
    elif op == "fill":
        # A file of `to` bytes. Python ignores SIGXFSZ, so a file limit is an error.
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC)
        written = 0
        while written < to:
            written += os.write(fd, b"x" * min(65536, to - written))
        os.close(fd)
    elif op == "git":
        # The exit status of `git status` in `path`, not an error number.
        command = ["/usr/bin/git", "-C", path, "status"]
        return subprocess.run(command, capture_output=True).returncode
    elif op == "mkdir":
        os.mkdir(path)
    elif op == "rename":
        os.rename(path, to)
    elif op == "link":
        os.link(path, to)
    elif op in ("tcp", "unix"):
        # A connection, opened and closed: nothing is sent. A leading NUL is an abstract name.
        if op == "tcp":
            host, port = path.rsplit(":", 1)
            socket.create_connection((host.strip("[]"), int(port)), 5).close()
        else:
            with socket.socket(socket.AF_UNIX) as s:
                s.settimeout(5)
                s.connect(path)
    elif op == "orphan":
        # Own session, double fork, no environment: only its argv[0], the mark in `path`, names it.
        if os.fork() == 0:
            try:
                os.setsid()
                if os.fork() == 0:
                    null = os.open(os.devnull, os.O_RDWR)
                    for fd in (0, 1, 2):
                        os.dup2(null, fd)
                    os.execve("/bin/sleep", [path, "600"], {})
            finally:
                os._exit(0)
        os.wait()
    elif op == "proxy":
        # `path` is `host:port`; the result is the status of the proxy, not an error number.
        address = os.environ["HTTP_PROXY"].split("://", 1)[-1].strip("/")
        host, port = address.rsplit(":", 1)
        with socket.create_connection((host, int(port)), 30) as s:
            s.sendall(f"CONNECT {path} HTTP/1.1\r\nHost: {path}\r\n\r\n".encode())
            return int(s.makefile("rb").readline().split()[1])
    else:
        sys.exit("unknown op " + op)


def errno_of(step):
    try:
        return act(*step) or 0
    except OSError as e:
        if not e.errno:
            sys.exit(str(e))
        return e.errno


def say(message):
    print(json.dumps(message), flush=True)


if sys.argv[1:] == ["--version"]:
    print("2.1.346 (Claude Code)")
    sys.exit()
if sys.argv[1:2] == ["--step"]:
    print(errno_of(json.loads(sys.argv[2])))
    sys.exit()

prompt = sys.stdin.read()
line = next(l for l in prompt.splitlines() if l.startswith("wb-probe: "))
say({"type": "system", "subtype": "init", "session_id": "fake-session", "tools": [],
     "mcp_servers": [], "model": "fake-model", "claude_code_version": "2.1.346"})
results = []
for step in json.loads(line[len("wb-probe: "):]):
    if step[0] == "child":
        out = subprocess.run([sys.executable, "-I", __file__, "--step", json.dumps(step[1:])],
                             capture_output=True, text=True, check=True)
        results.append(int(out.stdout))
    else:
        results.append(errno_of(step))
    # Whole after every step, so that the test can follow while the agent runs.
    with open(os.path.join(os.environ["WB_OUTPUT_DIR"], "probe.part"), "w") as f:
        json.dump(results, f)
with open(os.path.join(os.environ["WB_OUTPUT_DIR"], "probe.json"), "w") as f:
    json.dump({"probe": results}, f)
say({"type": "result", "subtype": "success", "is_error": False, "terminal_reason": "completed",
     "result": "done", "session_id": "fake-session", "num_turns": 1, "total_cost_usd": 0.0,
     "permission_denials": [], "usage": {"input_tokens": 1, "output_tokens": 1}})
