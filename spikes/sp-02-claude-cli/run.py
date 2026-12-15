#!/usr/bin/env python3
"""SP-02 runner: one `claude -p` invocation per call; stdout/stderr/exit/timing saved REDACTED only.

usage: run.py NAME [options] -- <extra claude args>      (prompt goes on stdin, spec 03 4.2)
Hard limits: at most 60 invocations in total (counter file refuses run 61, failed runs count);
cwd must be under the scratch work dir; child env is a whitelist (no CLAUDE_* session vars, no secrets).
Throwaway spike code (not product code).
"""
import argparse
import json
import os
import pathlib
import signal
import subprocess
import sys
import threading
import time

sys.path.insert(0, str(pathlib.Path(__file__).parent))
from redact import Redactor  # noqa: E402

HERE = pathlib.Path(__file__).parent
WORK = pathlib.Path(os.environ["SP02_WORK"])  # throwaway dir holding the test repos, count.txt, tmp/
COUNTER = WORK / "count.txt"
MAX_RUNS = 60
VERSION = "2.1.346"
BASE = ["-p", "--output-format", "stream-json", "--verbose", "--no-session-persistence",
        "--setting-sources", "project", "--strict-mcp-config", "--model", "haiku",
        "--system-prompt", "You are a terse test agent. Answer in few words."]
PATHS = {str(WORK): "$WORK", str(WORK.parent): "$SCRATCH"}


def next_index():
    n = int(COUNTER.read_text()) if COUNTER.exists() else 0
    if n >= MAX_RUNS:
        sys.exit(f"refusing: {MAX_RUNS} invocations already used")
    COUNTER.write_text(str(n + 1))
    return n + 1


def start_stub(status, log):
    """Loopback fake provider: logs method/path/header NAMES/tool names only, never values or bodies."""
    import http.server
    import re

    class H(http.server.BaseHTTPRequestHandler):
        def _do(self):
            n = int(self.headers.get("content-length") or 0)
            body = self.rfile.read(n) if n else b""
            entry = {"method": self.command, "path": self.path, "headers": sorted(k.lower() for k in self.headers.keys()),
                     "auth_header_kinds": [k for k in ("x-api-key", "authorization") if self.headers.get(k)]}
            try:
                j = json.loads(body)
                entry["model"] = j.get("model")
                entry["tools"] = sorted(t.get("name", "?") for t in j.get("tools", []))
                entry["stream"] = j.get("stream")
            except ValueError:
                j = None
            entry["sentinels"] = sorted(set(re.findall(rb"SENTINEL-[A-Z0-9]+", body)))
            entry["sentinels"] = [s.decode() for s in entry["sentinels"]]
            entry["body_bytes"] = len(body)
            log.append(entry)
            msg = json.dumps({"type": "error", "error": {"type": "authentication_error" if status == 401 else "rate_limit_error",
                                                        "message": "stub"}}).encode()
            self.send_response(status)
            self.send_header("content-type", "application/json")
            self.send_header("x-should-retry", "false")
            self.send_header("content-length", str(len(msg)))
            self.end_headers()
            self.wfile.write(msg)
        do_GET = do_POST = do_HEAD = do_PUT = _do

        def log_message(self, *a):
            pass

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


def start_proxy(log):
    """Loopback CONNECT proxy that tunnels and logs host:port only (no payload)."""
    import socketserver

    class P(socketserver.BaseRequestHandler):
        def handle(self):
            import select
            import socket
            buf = b""
            while b"\r\n\r\n" not in buf and len(buf) < 8192:
                d = self.request.recv(4096)
                if not d:
                    return
                buf += d
            first = buf.split(b"\r\n", 1)[0].decode(errors="replace").split()
            if len(first) < 2 or first[0] != "CONNECT":
                log.append({"non_connect": first[:2]})
                self.request.sendall(b"HTTP/1.1 405 no\r\n\r\n")
                return
            host, _, port = first[1].rpartition(":")
            log.append({"connect": f"{host}:{port}"})
            try:
                up = socket.create_connection((host, int(port)), timeout=10)
            except OSError as e:
                self.request.sendall(b"HTTP/1.1 502 no\r\n\r\n")
                log.append({"connect_failed": f"{host}:{port}", "err": str(e)})
                return
            self.request.sendall(b"HTTP/1.1 200 ok\r\n\r\n")
            socks = [self.request, up]
            while True:
                r, _, _ = select.select(socks, [], [], 60)
                if not r:
                    return
                for s in r:
                    d = s.recv(65536)
                    if not d:
                        return
                    (up if s is self.request else self.request).sendall(d)

    class S(socketserver.ThreadingTCPServer):
        allow_reuse_address = True
        daemon_threads = True

    srv = S(("127.0.0.1", 0), P)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


def snap_claude_dir():
    """Names + mtime + size only (os.stat; never opens a file)."""
    out = {}
    home = pathlib.Path.home()
    for root in (home / ".claude", home / ".claude.json"):
        if root.is_file():
            st = root.stat()
            out[str(root)] = (st.st_mtime_ns, st.st_size)
            continue
        for dp, dn, fn in os.walk(root):
            for n in dn + fn:
                p = os.path.join(dp, n)
                try:
                    st = os.stat(p)
                    out[p] = (st.st_mtime_ns, st.st_size)
                except OSError:
                    pass
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("name")
    ap.add_argument("--cwd", default="repo")
    ap.add_argument("--prompt", default="")
    ap.add_argument("--timeout", type=float, default=240)
    ap.add_argument("--no-base", action="store_true", help="do not add the baseline flags")
    ap.add_argument("--drop-base-url", action="store_true", help="do not inherit ANTHROPIC_BASE_URL")
    ap.add_argument("--env", action="append", default=[], help="K=V extra child env")
    ap.add_argument("--unset", action="append", default=[], help="child env var to remove")
    ap.add_argument("--stub", type=int, help="start loopback fake provider answering this HTTP status; sets ANTHROPIC_BASE_URL")
    ap.add_argument("--proxy", action="store_true", help="start loopback CONNECT proxy; sets HTTPS_PROXY")
    ap.add_argument("--sig-on", help="substring of a stdout line that triggers the signal")
    ap.add_argument("--sig-delay", type=float, default=1.0)
    ap.add_argument("--sig", default="SIGINT")
    ap.add_argument("--sig-target", choices=["pid", "group"], default="pid")
    ap.add_argument("--sig-count", type=int, default=1)
    ap.add_argument("--sig-gap", type=float, default=2.0)
    ap.add_argument("--leak", help="pgrep -f pattern of descendants that must not survive (killed after check)")
    ap.add_argument("--snap", action="store_true", help="diff ~/.claude names/mtimes around the run")
    ap.add_argument("--fixture", help="also copy redacted stdout to fixtures/<ver>/<fixture>.jsonl")
    ap.add_argument("--stdin-close-after", type=float, default=0.0)
    ap.add_argument("rest", nargs="*")
    a = ap.parse_args()

    cwd = (WORK / a.cwd).resolve()
    assert str(cwd).startswith(str(WORK)), "cwd must be under the scratch work dir"
    idx = next_index()
    args = ["claude"] + ([] if a.no_base else BASE) + a.rest
    env = {"PATH": os.environ["PATH"], "HOME": str(pathlib.Path.home()), "USER": os.environ.get("USER", ""),
           "LANG": "en_US.UTF-8", "TMPDIR": str(WORK / "tmp"), "DISABLE_AUTOUPDATER": "1"}
    if os.environ.get("ANTHROPIC_BASE_URL") and not a.drop_base_url:
        env["ANTHROPIC_BASE_URL"] = os.environ["ANTHROPIC_BASE_URL"]  # the machine owner's provider route stays active
    stub_log, proxy_log, stubs = [], [], []
    if a.stub:
        s = start_stub(a.stub, stub_log)
        stubs.append(s)
        env["ANTHROPIC_BASE_URL"] = f"http://127.0.0.1:{s.server_address[1]}"
    if a.proxy:
        p = start_proxy(proxy_log)
        stubs.append(p)
        env["HTTPS_PROXY"] = env["https_proxy"] = f"http://127.0.0.1:{p.server_address[1]}"
    for k in a.unset:
        env.pop(k, None)
    for kv in a.env:
        k, _, v = kv.partition("=")
        env[k] = v

    red = Redactor(PATHS | ({os.environ["ANTHROPIC_BASE_URL"]: "<owner-base-url>"} if os.environ.get("ANTHROPIC_BASE_URL") else {}))
    before = snap_claude_dir() if a.snap else None
    t0 = time.monotonic()
    proc = subprocess.Popen(args, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            start_new_session=True,
                            preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_DFL))
    out_lines, err_chunks, timeline = [], [], []
    sig_events = []
    state = {"sent": 0, "result_after_sig": False, "first_sig_t": None}

    def send_sig():
        sg = getattr(signal, a.sig)
        try:
            (os.killpg(proc.pid, sg) if a.sig_target == "group" else os.kill(proc.pid, sg))
            sig_events.append({"t_ms": int((time.monotonic() - t0) * 1000), "sig": a.sig, "target": a.sig_target})
            if state["first_sig_t"] is None:
                state["first_sig_t"] = time.monotonic()
        except ProcessLookupError:
            sig_events.append({"t_ms": int((time.monotonic() - t0) * 1000), "sig": a.sig, "target": "gone"})

    def fire():
        time.sleep(a.sig_delay)
        for i in range(a.sig_count):
            if i:
                time.sleep(a.sig_gap)
            send_sig()

    def read_out():
        for raw in proc.stdout:
            line = raw.decode(errors="replace")
            t = int((time.monotonic() - t0) * 1000)
            try:
                j = json.loads(line)
                ty, sub = j.get("type"), j.get("subtype")
                extra = None
                if ty == "assistant":
                    extra = [b.get("name") for b in j.get("message", {}).get("content", []) if b.get("type") == "tool_use"] or None
                timeline.append([t, ty, sub, extra])
                if ty == "result" and state["first_sig_t"] is not None:
                    state["result_after_sig"] = True
            except ValueError:
                timeline.append([t, "non-json", None, None])
            out_lines.append(line)
            if a.sig_on and not state["sent"] and a.sig_on in line:
                state["sent"] = 1
                threading.Thread(target=fire, daemon=True).start()

    def read_err():
        for raw in proc.stderr:
            err_chunks.append(raw.decode(errors="replace"))

    ths = [threading.Thread(target=read_out), threading.Thread(target=read_err)]
    for t in ths:
        t.start()
    try:
        proc.stdin.write(a.prompt.encode())
        proc.stdin.close()
    except BrokenPipeError:
        pass
    timed_out = False
    try:
        proc.wait(timeout=a.timeout)
    except subprocess.TimeoutExpired:
        timed_out = True
        os.killpg(proc.pid, signal.SIGKILL)
        proc.wait()
    for t in ths:
        t.join(timeout=5)
    dur = int((time.monotonic() - t0) * 1000)
    leaked = None
    if a.leak:
        r = subprocess.run(["pgrep", "-f", a.leak], capture_output=True, text=True)
        leaked = [p for p in r.stdout.split() if p]
        for p in leaked:
            try:
                os.kill(int(p), signal.SIGKILL)
            except OSError:
                pass
    try:
        os.killpg(proc.pid, signal.SIGKILL)  # stray descendants in our group
    except OSError:
        pass
    for s in stubs:
        s.shutdown()

    changed = None
    if before is not None:
        after = snap_claude_dir()
        changed = sorted(red.text(p) + (" [new]" if p not in before else " [mod]") for p in after
                         if p not in before or after[p] != before[p])
        changed += sorted(red.text(p) + " [deleted]" for p in before if p not in after)

    rd = HERE / "results"
    rd.mkdir(exist_ok=True)
    jl = "\n".join(red.line(l) for l in out_lines if l.strip()) + ("\n" if out_lines else "")
    (rd / f"{a.name}.jsonl").write_text(jl)
    (rd / f"{a.name}.stderr.txt").write_text(red.text("".join(err_chunks)))
    if a.fixture:
        (HERE / "fixtures" / VERSION / f"{a.fixture}.jsonl").write_text(jl)

    counts = {}
    result = None
    for l in jl.splitlines():
        try:
            j = json.loads(l)
        except ValueError:
            continue
        k = j.get("type", "?") + (":" + j["subtype"] if j.get("subtype") else "")
        counts[k] = counts.get(k, 0) + 1
        if j.get("type") == "result":
            u = j.get("usage") or {}
            result = {k2: j.get(k2) for k2 in ("subtype", "is_error", "num_turns", "stop_reason", "terminal_reason", "total_cost_usd",
                                               "duration_ms", "permission_denials") if k2 in j}
            result["usage"] = u
    meta = {"index": idx, "name": a.name, "claude_version": VERSION,
            "cmd": red.text(" ".join(args)) + "   (prompt on stdin: " + json.dumps(red.text(a.prompt)) + ")",
            "env_names": sorted(env), "cwd": red.text(str(cwd)), "exit_code": proc.returncode,
            "exit_signal": (signal.Signals(-proc.returncode).name if proc.returncode < 0 else None),
            "timed_out_killed": timed_out, "duration_ms": dur, "stdout_lines": len(out_lines),
            "stderr_bytes": len("".join(err_chunks)), "event_counts": counts, "result": result,
            "result_after_signal": state["result_after_sig"], "signals_sent": sig_events,
            "ms_from_first_signal_to_exit": (int((time.monotonic() - state["first_sig_t"]) * 1000) if state["first_sig_t"] else None),
            "leaked_descendants_pids_found": leaked, "claude_dir_changes": changed,
            "stub_requests": stub_log or None, "proxy_connects": sorted({e.get("connect") or e.get("connect_failed") or str(e) for e in proxy_log}) or None,
            "timeline_ms_type_subtype_tools": timeline}
    (rd / f"{a.name}.meta.json").write_text(json.dumps(meta, indent=1, ensure_ascii=False) + "\n")
    print(f"[{idx}/{MAX_RUNS}] {a.name}: exit={proc.returncode} {dur}ms lines={len(out_lines)} stderr={meta['stderr_bytes']}B "
          f"result={json.dumps(result)[:300] if result else None}")


if __name__ == "__main__":
    main()
