#!/usr/bin/env python3
"""Aggregate results/real-cli/*.meta.json + *.denials.txt into summary.json and denials-union.txt (already redacted inputs)."""
import collections, json, pathlib, re
R = pathlib.Path(__file__).resolve().parent.parent / "results" / "real-cli"
runs, union = [], collections.defaultdict(set)
for m in sorted(R.glob("*.meta.json")):
    j = json.loads(m.read_text())
    runs.append({k: j.get(k) for k in ("name", "repo", "snippets", "exit", "timed_out", "logged_in", "denial_count", "cfg_diff", "proxy2_seen")}
                | {"result": (j.get("result") or {}).get("text"), "sandbox_enabled": (j.get("init") or {}).get("sandbox_enabled")})
    if not j["name"].startswith("s06"):
        for ln in (R / f"{j['name']}.denials.txt").read_text().splitlines():
            mm = re.match(r"\s*\d+\s+(\S+)\s+(\S+)\s+(.*)", ln)
            if mm:
                union[(mm.group(2), mm.group(3).strip(), mm.group(1))].add(j["name"])
(R / "summary.json").write_text(json.dumps(runs, indent=1))
with open(R / "denials-union.txt", "w") as f:
    f.write("# denied operations seen across claude runs (redacted): op / target / process / number of runs\n")
    for (op, tgt, proc), names in sorted(union.items()):
        f.write(f"{op}\t{tgt}\t{proc}\t{len(names)}\n")
print(len(runs), "runs;", len(union), "distinct denied (op,target,process)")
