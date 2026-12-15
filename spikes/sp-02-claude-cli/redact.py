"""Redactor for SP-02. Everything the runner saves goes through Redactor.text/.line first.

Throwaway spike code (not product code). Maps ids to stable placeholders inside one run so that
tool_use ids and parent_tool_use_id links stay checkable (R2 evidence).
"""
import json
import os
import re

HOME = os.path.expanduser("~")
USER = os.path.basename(HOME)
# key names whose string value is replaced wholesale (account / identity fields)
SENSITIVE_KEY = re.compile(
    r"(?i)(e-?mail|organi[sz]ation|org_?(name|id|uuid)|account|user_?id|device_?id|secret|password|"
    r"credential|authorization|^token$|access_?token|refresh_?token|auth_?token|oauth|^api_?key$)"
)
UUID = re.compile(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b")
EMAIL = re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
ID_PREFIXES = ("toolu_", "msg_", "req_")
ID_RE = re.compile(r"\b(toolu|msg|req)_[A-Za-z0-9]{8,}\b")
SECRET = re.compile(r"sk-ant-[A-Za-z0-9_-]+|Bearer\s+[A-Za-z0-9._~+/=-]{12,}")
OWNER_TOOLING = re.compile(r"(?i)\b(ponytail|caveman|headroom|rtk)\w*")
PORT = re.compile(r"(127\.0\.0\.1|localhost):\d{2,5}")


class Redactor:
    def __init__(self, paths=None):
        # ordered: longest first so $WORK wins over $HOME
        self.paths = sorted((paths or {}).items(), key=lambda kv: -len(kv[0]))
        self.ids = {}

    def _map(self, kind, raw):
        key = (kind, raw)
        if key not in self.ids:
            self.ids[key] = sum(1 for k in self.ids if k[0] == kind) + 1
        return self.ids[key]

    def text(self, s):
        for real, ph in self.paths:
            s = s.replace(real, ph)
        s = SECRET.sub("<secret>", s)
        s = EMAIL.sub("<email>", s)
        s = UUID.sub(lambda m: f"<uuid-{self._map('uuid', m.group(0))}>", s)
        s = ID_RE.sub(lambda m: f"{m.group(1)}_<{self._map(m.group(1), m.group(0))}>", s)
        s = PORT.sub(r"\1:<port>", s)
        s = OWNER_TOOLING.sub("<owner-tool>", s)
        s = s.replace(HOME, "$HOME")
        s = re.sub(r"-private-tmp-claude-501-s-\d+-scratchpad-sp02-work", "-$WORK", s)
        s = re.sub(r"\b\d{12}\b", "<sid>", s)
        s = re.sub(rf"\b{re.escape(USER)}\b", "<user>", s)
        return s

    def obj(self, o, key=None):
        if isinstance(o, dict):
            return {self.text(k): self.obj(v, k) for k, v in o.items()}
        if isinstance(o, list):
            return [self.obj(v, key) for v in o]
        if isinstance(o, str):
            if key and SENSITIVE_KEY.search(key) and key != "apiKeySource":
                return "<redacted>"
            return self.text(o)
        return o

    @staticmethod
    def collapse_init(o):
        """system/init lists the owner's skills, slash commands, plugins and claude.ai connectors: keep the keys, drop the names."""
        if isinstance(o, dict) and o.get("type") == "system" and o.get("subtype") == "init":
            for k in ("slash_commands", "terminal_slash_commands", "skills", "plugins", "additional_directories"):
                if isinstance(o.get(k), list):
                    o[k] = [f"<{len(o[k])} entries not kept>"]
            if isinstance(o.get("mcp_servers"), list):
                o["mcp_servers"] = [s if s.get("source") == "project" or s.get("name") in ("stub", "projstub")
                                    else {"name": "<owner mcp server or connector>", "status": s.get("status")} for s in o["mcp_servers"]]
            if isinstance(o.get("tools"), list):
                o["tools"] = [t for t in o["tools"] if not str(t).startswith("mcp__") or str(t).startswith(("mcp__stub__", "mcp__projstub__"))]
        if isinstance(o, dict) and o.get("type") == "system" and str(o.get("subtype", "")).startswith("hook_"):
            for k in ("output", "stdout", "stderr"):  # owner's hook output (their tooling), keep shape only
                if isinstance(o.get(k), str) and o[k]:
                    o[k] = f"<owner hook output, {len(o[k])} chars not kept>"
        return o

    def line(self, raw):
        """One stdout line. JSON is re-serialised compactly; anything else goes through text()."""
        raw = raw.rstrip("\n")
        try:
            return json.dumps(self.obj(self.collapse_init(json.loads(raw))), ensure_ascii=False, separators=(",", ":"))
        except ValueError:
            return self.text(raw)


if __name__ == "__main__":  # self-check
    r = Redactor({"/tmp/w": "$WORK"})
    out = r.line(json.dumps({"session_id": "123e4567-e89b-12d3-a456-426614174000", "email": "a@b.co",
                             "cwd": "/tmp/w/repo", "id": "toolu_01ABCDEFGHIJ", "x": f"{HOME}/y {USER}",
                             "usage": {"input_tokens": 3}, "k": "sk-ant-abc123", "u": "http://127.0.0.1:5555/v1"}))
    d = json.loads(out)
    assert d["session_id"] == "<uuid-1>" and d["email"] == "<redacted>" and d["cwd"] == "$WORK/repo", d
    assert d["id"] == "toolu_<1>" and d["x"] == "$HOME/y <user>" and d["usage"]["input_tokens"] == 3, d
    assert d["k"] == "<secret>" and d["u"] == "http://127.0.0.1:<port>/v1", d
    print("redact self-check ok")
