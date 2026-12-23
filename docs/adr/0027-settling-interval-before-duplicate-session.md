# 0027: A replaced session gets one heartbeat interval before its messages count as a duplicate identity

Status: accepted (PM, 2026-12-22, `docs/p0/00-gaps.md` "Duyệt lần 23"; WB-008 Q-3 (a)). Refines ADR-0017 point 4. Reviewed by the security-reviewer on 2026-12-22; the rules it required are in the decision.
Ticket: WB-008

Note (2026-12-23, design review of WB-008 part B; the decision is unchanged): this ADR takes effect with task C-01. In part B a new session replaces the old one whatever its `bootId`, and two copies of one identity are not detected. The security-reviewer and the EM accept this on two conditions: no release and no hosted use before part C is accepted, and M4 needs C-01.

## Context
- ADR-0017 point 4 disables a node when an old session sends any message after the `Hello` of a new session with another `bootId`. It states that a killed and restarted daemon never meets this rule, because the old session sends nothing more.
- That is not always true. Messages a killed daemon wrote can still sit in socket buffers, and the server may read them after the new `Hello`. The node would be disabled without cause (criterion 8C-24).

## Decision
1. After a new `Hello` with another `bootId`, messages of the old session are read and dropped for one heartbeat interval. They are never processed.
2. A message read after that interval disables the node and audits `node.duplicate_session`, as in ADR-0017.
3. The old session is closed three heartbeat intervals after it was first replaced. Both deadlines of a session are fixed at its first replacement; a further `Hello` never extends them.
4. The duplicate check runs before the serial check, so an old session with a superseded certificate is still seen as a duplicate.
5. A node is unsettled while a replaced session of it is open. An unsettled node gets no certificate renewal. From M4 it also gets no dispatch and no `FetchSecret`.
6. A `Hello` that uses the previous serial after the current one was first used disables the node and audits `node.cert_reuse`, as `RenewCertificate` does. ADR-0017 only refused it. Any other serial that does not match is refused and audited once per window.
7. The rest of ADR-0017 point 4 is unchanged. A new session with the same `bootId` closes the old one at once.

## Consequences
- Two live daemons with one identity are still found: each sends a heartbeat every interval, so the older one is caught in the second interval.
- Detection is later by one interval (15 s by default). During it the old session has no effect, and point 5 keeps the new one from extending its identity.
- A network that holds packets longer than one interval can still cause a false alarm. So can an identity directory restored from an old backup (point 6). The node must then be enrolled again before "Enable" works (`docs/p0/08-security-sandbox.md` §10).
- A copy that also has the `bootId` is still not detected (PH-04).
- Postgres migration: none. Local (compose) and hosted behave the same.
- Reversible: constants and order of checks in the session code.

## Alternatives
- The strict rule of ADR-0017: detects at once, but can disable nodes after an ordinary crash.- Close the old session at the new `Hello`: no false alarm, but two live daemons would replace each other for ever without being found.
