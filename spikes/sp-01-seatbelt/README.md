# SP-01 Seatbelt spike (credential-free part)

Throwaway spike code, not product code. It answers the parts of `docs/p0/08-security-sandbox.md` section 7
(S-01..S-11) that can run without the real `claude` CLI and without a real account. Findings:
`docs/p0/spikes/sp-01-seatbelt.md`.

## Safety rules the runner follows

- Fake `HOME` and decoy credentials under a scratch root; the stand-in agent is `standin/wb-sp01-agent.c`.
  The real `~/.claude`, `~/.ssh`, `~/.aws`, login keychain and the real `claude` are never touched or launched.
- Keychain tests use two throwaway keychains created with `security create-keychain` in the scratch root;
  every `security` call names the keychain file explicitly; both are deleted at the end, and the user
  keychain search list is compared before and after.
- Network: only loopback listeners the runner starts, plus attempts to blocked addresses that the profile
  must stop (192.0.2.1 is TEST-NET-1, `.invalid` names). No external service is contacted.
- Launcher probes (`open`, `osascript`, `launchctl`) run only inside a profile, never as an unsandboxed control,
  with harmless payloads (touch a marker in the scratch root, `-g -j` on an already running app, a nonexistent
  app name); cleanup runs `launchctl remove <label>` in case one got through. The only unsandboxed calls are
  `sandbox-exec` itself (nesting control), `security` on the throwaway keychains, `ps`/`lsof`/the `findenv` scan
  for survivor discovery, and `launchctl list/remove/bootout` for verification and cleanup.
- Cleanup (exit or SIGINT): kills the survivor/decoy pids it recorded, deletes the keychains, removes
  `/private/tmp/wb-sp01-*` markers and reports what it removed.

## Run

```sh
./run.sh                 # macOS only; scratch root /private/tmp/wb-sp01.XXXXXX (kept for inspection, delete it yourself)
./run.sh /canonical/dir  # or choose the root (must be a real path, SBPL matches resolved paths)
```

Needs `/usr/bin/cc` (Xcode command line tools) and Node 22+ (spike uses Node 26 here). Takes about one
minute. Exit status is always 0; read `UNEXPECTED:` at the end of the output, and `<root>/logs/`:

- `results.json` every probe: argv, expectation, exit code, stdout, stderr, verdict
- `sandbox-denials.txt` Seatbelt violations from `log show`, filtered to the probe process names

`results/` holds the output of the run quoted in the note (paths replaced by `$ROOT`).

## Layout

- `profiles/final.sb` draft final SBPL profile (deny default, parameters via `sandbox-exec -D`)
- `profiles/snippets/*.sb` variants appended to `final.sb` by the runner (nesting attempt, SecurityServer,
  one keychain file, LaunchServices positive control)
- `standin/wb-sp01-agent.c` one probe per call, prints one JSON line (read/write/rename, tcp/udp/unix,
  bind, getaddrinfo, mach `bootstrap_look_up`, `sandbox_init`, `task_for_pid`, `KERN_PROCARGS2`,
  setsid + double fork, `findenv` daemon-side survivor scan)
- `run.mjs` plays the daemon: fixtures, loopback listeners, allowlist proxy, probes S-01..S-11, cleanup

## Seeing violations

```sh
/usr/bin/log stream --style compact --predicate 'sender == "Sandbox" AND eventMessage CONTAINS "deny"'
/usr/bin/log show --last 5m --style compact --predicate 'sender == "Sandbox" AND eventMessage CONTAINS "Sandbox: wb-sp01-agent("'
```

Always filter on the process name: an unfiltered Sandbox log contains every other app on the machine. In the
shell `log` may be shadowed (zsh builtin); call `/usr/bin/log`.

## Real-CLI part (2026-12-15)

`real-cli/run_real.py` runs the real `claude` (and, credential-free, `codex`) ONLY under `sandbox-exec` with
`profiles/real-cli/base.sb` plus named snippets (`kc-*.sb` open the Keychain, `git-clt.sb` opens the Command Line Tools).
`final.sb` and `run.mjs` are unchanged. Needs `SP01_WORK` (scratch root outside the repo) and an already logged-in
`claude`; imports `../../sp-02-claude-cli/redact.py`. `run_real.py setup` builds the clean repo, the harmless-payload
repo and the decoys; `run NAME --snip a,b --repo clean|mal [--lean] [--proxy2]` is one `claude` run (counter file
refuses the 31st); `sbx NAME -- cmd` runs any command under the profile; `check` is the residue check; `summarize.py`
builds `results/real-cli/summary.json` and `denials-union.txt`. Results are redacted (`results/real-cli/`). Findings:
`docs/p0/spikes/sp-01-seatbelt.md` section 10. Hard rules of the session: payloads only touch scratch markers or open/stat
scratch decoys; no real credential is read; never run `security find-*-password` or `dump-keychain`.
