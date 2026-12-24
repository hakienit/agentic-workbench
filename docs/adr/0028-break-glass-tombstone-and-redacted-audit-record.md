# 0028: Break-glass replaces content with a tombstone, and the audit chain accepts it only with a matching record

Status: accepted (PM, 2026-12-24, `docs/p0/00-gaps.md` "Duyệt lần 37"), through `docs/specs/WB-009.md` PM-5 (a) and PM-7 (a). The security-reviewer accepted the design on 2026-12-24 and still reads migration 0002 before its merge. Extends ADR-0010 and ADR-0020.
Ticket: WB-009

## Context
- 08 §12a (D-16) allows one exception to immutable data: a leaked secret is replaced by a tombstone. It says neither how the database limits the exception nor how a checker of the hash chain treats a changed audit record.
- `hash` of an audit record covers `details` (ADR-0020). After a redaction the stored hash no longer matches.

## Decision
1. The row triggers of `platform_event` and `audit_record` allow one UPDATE: by a role that owns the table, with `wb.break_glass` set to `on`, of `payload` or `details` only, from content that is no tombstone to an exact tombstone. Quarantine placeholders and `data.break_glass` records cannot be changed. DELETE, TRUNCATE and policy snapshots stay refused.
2. The tombstone holds a marker, a time and a reason code from a closed list. It holds no hash of the removed content.
3. `hash` and `prev_hash` of a redacted record are never recalculated.
4. The same transaction appends a `data.break_glass` record. It holds the SHA-256 of the new content: of the tombstone for an event, of the whole record after the redaction for an audit record.
5. A checker accepts a record whose `hash` does not match only if its `details` is a tombstone and exactly one later, intact `data.break_glass` record names it and holds the matching SHA-256. An audit record that a `data.break_glass` record names must be a tombstone, also when its own `hash` matches; otherwise the old content was put back. The job of the keyed chain (ADR-0010) uses the same rule.

## Consequences
- The chain stays linked, and the fields of a redacted record that were not removed stay protected by the later record.
- The original content of that record can never be verified again.
- The triggers stop accidents and the application role. The database owner can disable them, and until the chain has a key also forge the record. The command therefore prints `chain_seq` and `hash`, to be kept outside the database.
- The old `hash` still allows someone who knows all other fields to confirm a guess of a weak secret.
- Postgres migration: 0002, additive; C6 is unchanged. Roles: owner only, nothing new for `wb_app`. Local and hosted behave the same.
- Reversible for the future (a migration restores the old triggers), not for rows already redacted.

Note 2026-12-24 (C-01 and C-02 built; the decision is unchanged):
- Migration 0002 takes EXCLUSIVE locks on `execution_node`, `event_stream`, `platform_event` and `audit_record` first. The limit of 10 s applies to each table, so the wait can reach about 40 s before the migration fails. So it cannot deadlock with a running `serve`.
- The command checks before `redact` and before `search` that the six append-only triggers exist, are enabled and call the expected function. Otherwise it refuses. This finds a disabled trigger; it does not stop the database owner.
- When the commit gives an error, the redaction may be stored, and `chain_seq` and `hash` are not printed. The operator runs the command again. If the target is redacted already, that run exits 1 and prints both values of the `data.break_glass` record on stderr, or says that no such record names the target. An error before the commit ends with "nothing was changed".

## Alternatives
- Recalculate the chain from the redacted record on: every later hash changes, and hashes kept outside become worthless.
- Never change audit records: rejected with PM-5 (a), a secret there would stay for ever.
- Store the changes in a side table and filter on read: the secret stays in the table.
