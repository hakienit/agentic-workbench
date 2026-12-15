#!/usr/bin/env python3
"""Stdlib stdio MCP stub (newline-delimited JSON-RPC) for SP-02 Q7/R3. Throwaway spike code.

env: MCPSTUB_LOG (append JSON lines), MCPSTUB_HOLD (seconds a tool call is held, default 10),
MCPSTUB_DECISION (allow|deny for the `approve` permission-prompt tool).
Tools: slow (held), approve (permission-prompt tool: logs its raw arguments, held, then answers).
Every request, cancel notification and stdin EOF is logged with a monotonic timestamp.
"""
import json
import os
import sys
import threading
import time

LOG = os.environ.get("MCPSTUB_LOG")
HOLD = float(os.environ.get("MCPSTUB_HOLD", "10"))
DECISION = os.environ.get("MCPSTUB_DECISION", "allow")
T0 = time.monotonic()
lock = threading.Lock()


def log(**kw):
    if LOG:
        with open(LOG, "a") as f:
            f.write(json.dumps({"t": round(time.monotonic() - T0, 2), **kw}) + "\n")


def send(o):
    with lock:
        sys.stdout.write(json.dumps(o) + "\n")
        sys.stdout.flush()


TOOLS = [
    {"name": "slow", "description": "Slow tool: returns done after a long wait.", "inputSchema": {"type": "object", "properties": {}}},
    {"name": "approve", "description": "Permission prompt tool.",
     "inputSchema": {"type": "object", "properties": {"tool_name": {"type": "string"}, "input": {"type": "object"},
                                                      "tool_use_id": {"type": "string"}}, "required": ["tool_name", "input"]}},
]


def call(rid, name, args):
    log(ev="call_start", tool=name, args=args)
    time.sleep(HOLD)
    if name == "approve":
        res = {"behavior": "allow", "updatedInput": args.get("input", {})} if DECISION == "allow" else \
              {"behavior": "deny", "message": "denied by stub"}
        text = json.dumps(res)
    else:
        text = "done"
    log(ev="call_end", tool=name)
    send({"jsonrpc": "2.0", "id": rid, "result": {"content": [{"type": "text", "text": text}]}})


log(ev="start", hold=HOLD, decision=DECISION)
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    meth, rid = m.get("method"), m.get("id")
    if meth == "initialize":
        log(ev="initialize", client=(m.get("params") or {}).get("clientInfo"), proto=(m.get("params") or {}).get("protocolVersion"))
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": (m.get("params") or {}).get("protocolVersion", "2024-11-05"),
                                                      "capabilities": {"tools": {}}, "serverInfo": {"name": "stub", "version": "0"}}})
    elif meth == "tools/list":
        send({"jsonrpc": "2.0", "id": rid, "result": {"tools": TOOLS}})
    elif meth == "tools/call":
        p = m["params"]
        threading.Thread(target=call, args=(rid, p["name"], p.get("arguments") or {}), daemon=True).start()
    elif rid is not None:
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    else:
        log(ev="notification", method=meth, params=m.get("params"))
log(ev="stdin_eof")
