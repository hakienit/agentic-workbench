---
name: threat-model
description: >
  STRIDE pass for trust boundaries in the AI Agentic Testing Workbench (Rust platform), with the
  ASVS level 2 and OWASP Top 10 for LLM applications checks (versions **Chưa xác minh** until security-reviewer
  confirms), mapped to code and docs. Use when reviewing a change that touches authentication, permissions,
  secrets, process spawning, sandbox, or AI agents.
---

Used by security-reviewer. Rank findings with `.claude/skills/severity-rubric/SKILL.md`.

1. List the trust boundaries the diff touches (table below); check docs/p0/08-security-sandbox.md §14 for context.
2. For each boundary, ask S, T, R, I, D, E in one line: attacker, asset, control present in code or ADR, gap.
3. Run the matching checks below; open code and ADRs, do not trust prose. Prove each finding with file:line.
4. Report per boundary: threats found, ranked findings, controls verified, what was not checked.

## Boundaries and where the control lives

Ranh giới tin cậy (trust boundaries B1–B5, A, B, C) and locations per docs/p0/08-security-sandbox.md §14:

| Boundary | Description | Control and ADR |
| -------- | ----------- | --------------- |
| **B1** (Z0 ↔ Z1) | Browser/Tauri ↔ listener UI (HTTP/SSE) | Session cookie: `HttpOnly`, `Secure` (not on `http://` loopback, WB-003 D-3), `SameSite=Lax`, SHA-256 hash in DB; rate limit login; `Origin` and JSON-only checks for CSRF (ADR-0010 §2, docs/p0/08 §11); CSP and XSS sanitization of agent output (docs/p0/08 §13, §16); 404 for objects outside membership, never 403 (docs/p0/08 §2) |
| **B2** (Z2 ↔ Z1) | Daemon node ↔ listener node (gRPC mTLS) | mTLS with CA pinning, no cross-node event acceptance (ADR-0015 §1–§3, §8), fence and tenancy checks (ADR-0005, docs/p0/08 §2 `fence` column), quota backpressure (docs/p0/08 §8, docs/p0/06 §5.1) |
| **B3** (Z2 ↔ Z3) | Daemon ↔ worker IPC; worker MCP socket | Worker stream isolation by `streamId`, `fence`, `executionId` per command (mục 04 §4.1–4.3); fd-only file ops in daemon (docs/p0/08 §2 `filesystem`); worker sandbox OS or container before spawn (docs/p0/08 §6–§7) |
| **B4** (Z3 ↔ Z4) | Worker egress ↔ LLM provider and git host | Egress proxy allowlist (docs/p0/08 §8), no IP literals unless `allowIpLiterals`, no private ranges unless `allowPrivateRanges`; relay credential per ADR-0016 (verify 8 rules: upstream fixed, header allowlist, method/path, no redirect, parse+reserialize, placeholder diffing, no logging, no model host in `CONNECT`); SNI matching host; log all decisions (ADR-0011 for git via shared node) |
| **B5** (Z2 ↔ git) | Shared node ↔ git host | URL scheme https only; git config frozen (`protocol.allow=never`, hooks disabled `core.hooksPath=/dev/null`); token via credential helper, not URL or `extraHeader`; no submodule, no LFS smudge; git version pinned to patch against code-execution CVEs; sandbox for clone process (docs/p0/08 §9a) |
| **A** (repo ↔ agent in Z3) | Repo content (untrusted) ↔ agent | Hooks disabled; no submodule execution; repo-agent-config: `ignore` by default (docs/p0/08 §13, §6 for each OS profile). Redaction of secrets in event payload, logs, artifacts (docs/p0/08 §9: two layers, daemon redacts exact match + base64/URL variants + patterns; control plane redacts organization and install keys); evidence HTML served with `sandbox`, CSP, `attachment` download (docs/p0/08 §13) |
| **B** (Z1 ↔ Postgres + artifact) | wb-server ↔ DB and artifact storage | Two Postgres roles: owner (wb-server migrate only, one-time at boot), app (running server); audit_record immutable via trigger and role; audit hash chain HMAC with key in `WB_AUDIT_KEY_FILE` outside DB; artifact hash verified before read (ADR-0010 §3–4, docs/p0/08 §12) |
| **C** (Z2 personal ↔ node) | Personal node owner ↔ local node setup | Local accounts only (no OIDC in P0, ADR-0010 §1); CLI credential not read by platform; no API key to personal nodes by default (`WB_API_KEY_TO_PERSONAL_NODES` flag, ADR-0016); local trust grants only (ADR-0010 §2, docs/p0/08 §2 node.enroll_personal and trust-grants routes) |

## ASVS Level 2 (scope: control plane API and web UI; version **Chưa xác minh** – security-reviewer confirms)

Applies per topics from docs/p0/08-security-sandbox.md §14:
- **Authentication & session** (§11, ADR-0010): Argon2id password hashing (OWASP params, verify when code written), 12-char minimum, no defaults; session token 256 bits in `wb_session` cookie, SHA-256 in DB, 12-hour absolute expiry, 30-min idle.
- **Access control** (§2): every route has exactly one permission rule; default-deny; no IDOR via object ID (resolve project from stored object, not request); 404 not 403 for out-of-scope objects.
- **Input validation** (§5, §13): repo path, file names, URL in `project.repo_url` (https only); SQL: prepared statements only; CSV, HTML, PDF report injection.
- **Cryptography** (§9, §10): AES-256-GCM envelope for secrets, master key in file (ADR-0007, ADR-0011); mTLS key pinning; no plaintext secrets in env or build args.
- **Logging and error handling** (§12, §9): audit codes not values; error messages do not leak scope membership.
- **Data protection** (§9): secret metadata only (name, scope, timestamp, last 4 chars); redaction of event payload and logs.
- **Configuration** (§6): no default accounts; `WB_CLI_LOGIN_ENABLED`, `WB_API_KEY_TO_PERSONAL_NODES`, `WB_API_KEY_RELAY_VERIFIED` as env flags only, not API-mutable (ADR-0007, ADR-0016).

## OWASP Top 10 for LLM Applications (2025 edition; version **Chưa xác minh** – security-reviewer confirms exact ID/name)

- **LLM01 Prompt injection** (§13, §8): repo files and test output are untrusted input; output never merged or executed without user approval (`approval.decide`); no hook/MCP auto-load in repo; command SHA256 in approval request.
- **LLM02 Sensitive information disclosure** (§9, §11): agent env is credential-free; no vault secrets in prompts; `cli-login` credential not read by platform; `api-key` not in env after relay verified (ADR-0016 §6); redaction masks exact key and variants in output.
- **LLM05 Insecure output handling** (§13): agent output escaped; patches and diffs exclude sensitive paths; no credentials in hook setup; evidence HTML served with sandbox and CSP.
- **LLM06 Excessive agency** (§2–§5): write jobs only in workspace; network allowlist by host/port; sandbox (docs/p0/08 §6–§7); approval for shell outside list (§5); tool and resource limits (`limits` in snapshot, docs/p0/08 §3); `credential.mode` and `isolation` fixed at execution start.

## Checklist

- [ ] Every new route in `crates/wb-server/src/` has a permission rule (CI-08 test lists all routes).
- [ ] No secret reaches a child process that does not need it (ADR-0007, ADR-0011).
- [ ] Every new file/path input confined to its root (workspace, artifact dir, `~/.claude` for credential helper).
- [ ] Redaction applied where event/log/artifact may carry secret (daemon first, control plane second).
- [ ] Every finding has file:line, concrete attack scenario, and fix.
- [ ] Node isolation checked: `node_id` in DISPATCH_TASK, fence and lease bounds, no cross-node event acceptance.

## Pitfalls

- A route missing from the permission rule list is not safe by default (CI-08 must fail if any route is unclassified).
- Mutable snapshot checked at dispatch time (Validating E2, re-check at dispatch E3 and task T9(b)) but worker applies sandbox based on immutable snapshot copy.
- Local mode has one admin, no session-based isolation, but same route rules as hosted.
- gRPC `Enroll` has no client cert check; all other gRPC methods require valid cert (ADR-0014, ADR-0017). SP-03 added test SEC-26 for path and cert combinations.
- Sandbox profiles per OS (mục 6): macOS `process` pending SP-01 results; Linux `process` and `container` both use namespace + Landlock + seccomp; Windows agents only via container (ADR-0003).
- Shared node enroll requires CSR, single-use token, internal CA, short-lived cert (ADR-0017).
