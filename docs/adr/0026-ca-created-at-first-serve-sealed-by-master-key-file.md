# 0026: The internal CA is created at the first `serve` and sealed by a master key file

Status: accepted (solution-architect, under the PM approval of WB-008 of 2026-12-22)
Ticket: WB-008

## Context
- ADR-0017 and `docs/p0/08-security-sandbox.md` §9, §10 fix one internal CA (ECDSA P-256) whose key is encrypted with the master key. They do not say when the CA is made, the bytes stored, what a wrong or lost key does, or how long the CA and listener certificates live.
- `pki_ca` exists since migration 0001, with a unique index that allows one active row.
- WB-008 needs two servers started at once on an empty database to end with one CA (8A-02).

## Decision
1. `wb-server serve` loads the active CA, or creates it when none exists. The insert relies on the unique index; the loser reads the winner's row. There is no separate command.
2. The master key is 32 random bytes in the file named by `WB_MASTER_KEY_FILE`, written as 64 lower-case hex characters. Only `serve` reads it. A file writable by group or others is refused. A file readable by others gives a warning, not a refusal: compose mounts a file of mode 644 whose protection on the host is the 700 directory `secrets/`. Hosted installations use mode 0400 or 0600, owned by the server's user.
3. The CA key is sealed with AES-256-GCM (`ring`) under a random data key, and the data key under the master key. Associated data names the table, the row id and the part, so a value cannot be moved to another row. `key_id` is a short hash of the master key. Exact bytes: `docs/specs/WB-008-tasks.md` 2.5.
4. At each load the server checks that the public key of the CA certificate belongs to the unsealed key and that the stored fingerprint is that of the certificate. A mismatch, or a master key that does not match, stops `serve` with an error naming the variable. The server never replaces a CA it cannot open.
5. The CA lives 10 years. The listener certificate is made anew at each start, its key stays in memory, and it ends with the CA, so a long uptime cannot outlive it. A node certificate lives 7 days.

## Consequences
- Easier: the first start needs one secret file and no order of commands. Secrets of later milestones can use the same envelope.
- Harder: a restore needs both the database dump and the master key. Store them apart. A lost key cannot be recovered: an operator with the owner role sets `retired_at` on the row, the next `serve` makes a new CA, and every node is enrolled again.
- Rotation of the CA and of the master key is not built. The envelope allows re-wrapping the data key without touching the CA key.
- Security: a database dump alone does not give the CA key. Whoever has both the dump and the file can issue node certificates.
- Postgres migration: none. Roles: unchanged.
- Local (compose): `scripts/gen-secrets.sh` makes the file, mounted as a compose secret. Hosted: the operator supplies the same file; the behaviour is the same.
- Reversible: point 1 can become a command later without data change. The stored format is the less reversible part; the version text in the associated data allows a second format beside it.

## Alternatives
- A command `wb-server pki init`: explicit, but one more step that every harness and installation can forget, and the race still needs the index.
- The CA key in its own file, outside the database: simpler sealing, but two servers must then share a file and the backup has two independent parts that can diverge.
- A key service or keychain: right for hosted later; needs an external service that self-hosted P0 does not have.
