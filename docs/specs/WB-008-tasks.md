# WB-008 tasks: node channel (milestone M2)

**Status:** design and task split by the solution-architect, 2026-12-22. Spec: `docs/specs/WB-008.md` (approved by the PM on 2026-12-22, "Duyệt lần 21"; PM-22 (a), the "Enable" control, "Duyệt lần 22").
**Precedence:** ADRs, then `docs/p0`, then the spec, then this file. A task that finds a conflict stops and tells the EM.
**Not built or run:** this file was written without a shell. Section 8 lists what must be checked first.

## 1. Waves

Parts are accepted one at a time in the order A, B, C, D, with E1 at any point after A and E2 at any point after C. E1 may run beside B, and E2 beside D, because their files are disjoint. No task needs a later part. "One owner per file per wave" holds inside every row. On the dev machine, waves run with one cargo build at a time, whatever the table allows.

| Wave | Part | Tasks (parallel) | Starts when |
|---|---|---|---|
| A1 | A | A-01 backend, A-02 devops, A-03 qa | WB-003 D-3 is committed (it shares `openapi.json`, `openapi.rs`, `scripts/stack-check.sh` and `deploy/README.md` with this wave) |
| A2 | A | A-04 backend (server), A-05 backend (daemon), A-07 frontend (generated types only, first) | A1 merged and green |
| A3 | A | A-06 qa | A2 merged |
| E1.1 | E1 | E-01 frontend | A accepted |
| E1.2 | E1 | E-02 qa | E-01 merged |
| B1 | B | B-01 backend (store, server), B-02 backend (daemon) | A accepted |
| B2 | B | B-03 qa | B1 merged |
| C1 | C | C-01 backend (store, server), C-02 backend (daemon) | B accepted |
| C2 | C | C-03 qa | C1 merged |
| E2.1 | E2 | E-03 frontend | C and E1 accepted |
| E2.2 | E2 | E-04 qa | E-03 merged |
| D1 | D | D-01 backend (store, server), D-02 backend (daemon) | C accepted |
| D2 | D | D-03 qa | D1 merged |

Gate per wave: `scripts/check.sh`; `scripts/check-web.sh` for E, A2 and A3; `scripts/check-extra.sh deny` for A1 (new crates); `scripts/stack-check.sh` at the end of A. Two planned red windows, both from the regenerated `openapi.json`: the live freeze test for C5, until the architect copies the hash at the end of A1 (`change-procedure.md` entry 4); and the generated-types check of `check-web.sh`, until A-07 lands. No push to `main` while either is red.

Why A-01 is one task: configuration, dependencies, the store functions and the API document are used by both A-04 and A-05 or by the gate, and only one task per wave may touch `Cargo.toml` and `Cargo.lock`.

## 2. Contracts

### 2.1 Configuration of `wb-server serve`

Read by `serve` only. `migrate`, `openapi` and `admin create` neither read nor require them.

| Variable | Rule | Default |
|---|---|---|
| `WB_NODE_GATEWAY_URL` | required; `https`, a host (DNS name or IP), optional port, no path, query or user info | none |
| `WB_MASTER_KEY_FILE` | required; a regular file holding exactly 64 lower-case hex characters and at most one final LF (32 bytes) | none |
| `WB_GRPC_ADDR` | socket address | `127.0.0.1:8443` (loopback, as `WB_HTTP_ADDR`; compose sets `0.0.0.0:8443`) |
| `WB_HEARTBEAT_MS` | 1000 to 60000 | 15000 |
| `WB_LEASE_HEARTBEATS` | 2 to 10 | 3 |
| `WB_RECONNECT_BACKOFF_MAX_MS` | 1000 to 300000 | 60000 |
| `WB_EVENT_ACK_TIMEOUT_MS` | 1000 to 300000 | 30000 |
| `WB_MAX_INFLIGHT_EVENTS` | 500 to 50000 | 5000 |

Master key file mode: writable by group or others, refuse to start; readable by others, one `warn` line. Compose mounts mode 644 from the 700 directory `secrets/`, so the warning appears there and is expected; hosted uses 0400 or 0600. At load the server also checks that the CA certificate and the stored fingerprint match the unsealed key (ADR-0026).

`lease_ms = WB_HEARTBEAT_MS * WB_LEASE_HEARTBEATS`. `startup_grace = WB_RECONNECT_BACKOFF_MAX_MS + lease_ms` (ADR-0018 point 2). An error names the variable and never prints its value or the file content. The first two are checked before any bind (8A-01). The last five are read from part B on.

Order in `serve`: configuration, database, master key, CA (load or create), node listener bind, HTTP listener bind, serve both. A stop signal drains both within the existing 30 s.

### 2.2 Test-only switches

Compiled only with the Cargo feature `failpoints` (which refuses a release profile). A normal build does not read these variables and holds `false` for the names. CI-11 covers both binaries.

`wb-server`, names for `WB_FAILPOINTS`: `node.ca_not_loaded`, `node.listener_down` (both only change `/readyz`), `node.auth_layer_off` (the layer lets every call through, control case of 8A-21).
`wb-server`, variable: `WB_TEST_NODE_CERT_TTL_SECONDS` (10 to 604800). Without it a node certificate lives 7 days.

`wb-daemon` cannot depend on `wb-store`, so it has its own `failpoints` feature and a small `failpoint.rs` with the same `compile_error!`. Variables: `WB_TEST_DAEMON_VERSION` (reported version), `WB_TEST_KEEPALIVE_MS`, `WB_TEST_SPOOL_CAP_BYTES` and `WB_TEST_EMIT_EVENTS` (part D). Name: `daemon.renew_discard` (part C: drop the new certificate after `RenewCertificate` answers, for 8C-22).

### 2.3 Dependencies

| Crate | Where | Need | To check in A-01 |
|---|---|---|---|
| `rcgen` 0.14.12 (as SP-03), no default features; `pem`, `ring`, `x509-parser` | `wb-server`, `wb-daemon` | make keys, CSRs and certificates | exact feature names; no `aws-lc-sys` in `Cargo.lock`; licence |
| `x509-parser` 0.18.1 | `wb-server` | read SAN, EKU and serial of a client certificate, read the CSR | same version as the one `rcgen` pulls; licences of its tree |
| `ring`, `zeroize` | `wb-server` | AES-256-GCM, wiping | already in the lock |
| `tokio-rustls`, `rustls` | `wb-daemon` | the CA probe of 2.6 | already in the lock; `ring` provider only |
| `rustix` (`fs`, `process`) | `wb-daemon` | effective uid, file lock, free disk | already in the lock |

`deny.toml` allows no exception without a PM reply. A refused licence stops the task. No `toml`, `crc32fast` or `sysinfo`. CI-01 needs no rule change: 02 §3 already allows `tonic` in both binaries. `wb-acceptance` gets `wb-proto` with `grpc` and `rcgen` as dev-dependencies.

### 2.4 Byte-exact values

- **Public key hash** (`pubkey_sha256`, `pubkeySha256`): lower-case hex SHA-256 of the DER `SubjectPublicKeyInfo`. 64 characters.
- **CA fingerprint** (`ca_sha256`, `fingerprint_sha256`): lower-case hex SHA-256 of the CA certificate DER.
- **Enrollment token**: `wbenroll1.<P>.<S>`. `P` is base64url without padding of the JSON `{"url":"<WB_NODE_GATEWAY_URL>","ca_sha256":"<hex>","node_type":"personal"|"shared"}`. `S` is base64url without padding of 32 random bytes. `EnrollRequest.token_secret` is the text `S`. `token_hash` is the lower-case hex SHA-256 of the ASCII bytes of `S`.
- **Certificate serial**: 16 random bytes, first byte forced into 0x01 to 0x7f, stored and sent as 32 lower-case hex characters.
- **CA certificate**: ECDSA P-256, `CA:true`, path length 0, key usage `keyCertSign`, `not_before` = now minus 5 minutes, life 10 years.
- **Listener certificate**: a new key and certificate at each `serve`, only in memory; `CA:false`, EKU `serverAuth` only, SAN = host of `WB_NODE_GATEWAY_URL` as DNS name or IP; `not_before` = now minus 5 minutes; ends with the CA, so uptime cannot outlive it. The server sends leaf then CA in the handshake (needed by 2.6).
- **Node certificate**: `CA:false`, EKU `clientAuth` only, one SAN URI `urn:wb:node:<node_id>`, subject empty or fixed, `not_before` = now (the same server verifies it, so no skew margin).

### 2.5 CA at rest (ADR-0026)

`pki_ca.key_ciphertext` and `wrapped_dek` are each `nonce(12) || AES-256-GCM ciphertext || tag(16)`. The CA key (PKCS#8 DER) is sealed with a random 32-byte data key; the data key is sealed with the master key. Associated data: `wb/pki_ca/v1/<pki_ca.id>/key` and `wb/pki_ca/v1/<pki_ca.id>/dek`. `key_id` is the first 16 hex characters of SHA-256(`wb-master-key-id-v1` || master key).

Load or create, one transaction:

```sql
SELECT ... FROM pki_ca WHERE retired_at IS NULL;                       -- found: open it
INSERT INTO pki_ca (...) VALUES (...) ON CONFLICT DO NOTHING;
SELECT ... FROM pki_ca WHERE retired_at IS NULL;                       -- after the insert, in a new statement
```

The loser of a race opens the winner's row (8A-02). A different `key_id` or a failed open stops `serve` with a message that names `WB_MASTER_KEY_FILE`. It never creates a second CA.

### 2.6 CA pin bootstrap in `wb-daemon enroll`

SP-03 did not test this. It is the riskiest new mechanism of part A.

1. Parse the token locally. A bad shape is a usage error.
2. Probe: open TCP and TLS to `url` with no client certificate and a verifier that records the presented chain and then always returns an error. The handshake therefore never completes and no application data is sent. The verifier type is private to the probe.
3. Take the one presented certificate whose DER hash equals `ca_sha256`. None: fail with "CA does not match the token".
   The probe has a 10 s limit for connect and handshake together, and refuses a chain of more than 4 certificates or 16 KiB.
4. Open a second connection with `ClientTlsConfig::new().ca_certificate(<that PEM>)`, no `.domain_name()`, no identity. The standard verifier checks chain, host, expiry and EKU.
5. Only then call `Enroll`. Compare `ca_certificate_pem` of the answer with the pinned one; different is an error.

### 2.7 gRPC refusals (T-2)

`Status.message` is exactly the reason below, nothing else. The daemon compares code and reason. A message it does not know is treated as a lost connection.

| Where | Code | Reason | Daemon does |
|---|---|---|---|
| Layer: no certificate, no node SAN, no `clientAuth` | `UNAUTHENTICATED` | `certificate_required` | retry with backoff |
| Any call or message: node `disabled` | `PERMISSION_DENIED` | `node_disabled` | write state, exit 3 |
| Any call or message: serial not accepted (2.10) | `UNAUTHENTICATED` | `certificate_superseded` | state `reenroll_required`, exit 4 |
| `Enroll`: token unknown, used, expired, or creator disabled | `PERMISSION_DENIED` | `token_refused` (one reason, no oracle) | print, exit 1 |
| `Enroll`, `RenewCertificate`: bad CSR, over 4 KiB, not P-256, bad hostname | `INVALID_ARGUMENT` | `bad_request` | print, exit 1; renewal retries hourly |
| `Enroll`: address over the limit | `RESOURCE_EXHAUSTED` | `rate_limited` | print, exit 1 |
| `Hello`: version not accepted | `FAILED_PRECONDITION` | `upgrade_required` | state, retry at the backoff ceiling |
| `Hello`: missing, second, malformed, foreign boot id | `INVALID_ARGUMENT` | `protocol_violation` | log, retry |
| Session replaced by the same boot id | `ABORTED` | `session_replaced` | the live session continues |
| `FetchSecret`, `UploadArtifact` at M2 | `PERMISSION_DENIED` | `not_dispatched` | not called at M2 |
| Database lost, server draining | `UNAVAILABLE` | `unavailable` | retry |
| `RenewCertificate` while unsettled | `UNAVAILABLE` | `session_unsettled` | retry after one heartbeat interval |
| Quotas of 2.14 | `RESOURCE_EXHAUSTED` | `quarantine_flood`, `stream_quota` | keep the spool, retry at the backoff ceiling |

`Connect` is `UNIMPLEMENTED` behind the layer in part A, `RenewCertificate` until part C. The accepted version rule is that of `docs/p0/01` §10.

Certificates that fail TLS (other CA, expired, server-only EKU) never reach a handler (8A-23).

### 2.8 HTTP API (C5)

All six routes get typed bodies in A-01, in one regeneration. Routes are mounted when built: `POST /node-enrollments`, `GET /nodes`, `GET /nodes/{nodeId}` in part A; `activate`, `disable`, `enable` in part C. `MAX_PLANNED` goes 38, 35, 32. Common errors (400, 401, 413, 415, 421, 500) follow WB-003-tasks 2.9.

```
POST /api/v1/node-enrollments                       operation createNodeEnrollment
Permission: node.enroll_personal (kind personal) or node.enroll_shared (kind shared), and scope.read on the
            organization or workspace; an installation admin needs scope.read too (PM-2 (b))
Body CreateNodeEnrollmentRequest (no other field):
  { "kind": "personal"|"shared", "organizationId": uuid, "workspaceId"?: uuid, "reenrollNodeId"?: uuid }
201 NodeEnrollmentDto, Cache-Control: no-store:
  { "token": string, "kind": ..., "organizationId": uuid, "workspaceId": uuid|null,
    "reenrollNodeId": uuid|null, "expiresAt": timestamp }
Errors: 403 permission.denied; 404 scope or node not visible (new status on this operation);
        400 workspaceId together with reenrollNodeId, or kind/organizationId different from that node

GET /api/v1/nodes?limit&cursor                      operation listNodes      Permission: node.read
200 NodePage: { "items": NodeDto[], "nextCursor": string|null }   (paging as the other lists)
GET /api/v1/nodes/{nodeId}                          operation getNode        Permission: node.read
200 NodeDto; 404 not visible

POST /api/v1/nodes/{nodeId}/activate                operation activateNode   Permission: node.enroll_shared
Body ActivateNodeRequest: { "pubkeySha256": string, 64 lower-case hex }
200 NodeDto; 403; 404; 409 conflict.concurrent_change (hash differs, or not a shared pending enrolled node)
POST /api/v1/nodes/{nodeId}/disable                 operation disableNode    Permission: owner or node.revoke
200 NodeDto; 403; 404; 409 already disabled (except the T-15 case)
POST /api/v1/nodes/{nodeId}/enable                  operation enableNode     Permission: node.revoke, or the
            owner when disabled_by is the owner
200 NodeDto; 403; 404; 409 conflict.concurrent_change (not disabled);
        409 conflict.reenroll_required (disabled by the system and not enrolled again since; new code)

NodeDto: { "id": uuid, "organizationId": uuid, "workspaceId": uuid|null, "name": string,
  "kind": "personal"|"shared", "ownerUserId": uuid|null,
  "status": "pending"|"online"|"unreachable"|"disabled", "pubkeySha256": string|null,
  "daemonVersion": string|null, "os": string|null, "arch": string|null,
  "capacityTotal": int, "capacityUsed": int, "lastHeartbeatAt": timestamp|null, "enrolledAt": timestamp|null,
  "disabledAutomatically": bool }      status = 'disabled' AND disabled_by IS NULL
```

The order of checks is: visible (else 404), permitted (else 403), state (else 409). The document test bans the word `tokenSecret`, so the field is `token`. `/readyz` gains the check names `node_ca` and `node_listener`.

### 2.9 Module layout and ownership

- `crates/wb-store/src/nodes.rs`: SQL of `execution_node`, `node_capability`, `enrollment_token`, `pki_ca`. `crates/wb-store/src/events.rs`: SQL of `event_stream`, `platform_event`.
- `crates/wb-server/src/node_gateway/`: `pki.rs` (seal, CA, issue), `layer.rs`, `enroll.rs`, `admin.rs` (functions called by the HTTP handlers), `service.rs` (tonic trait), then `session.rs` and `sweeper.rs` (part B), `ingest.rs` (part D). Only these call the writers of the two store modules (07 §4; CI-03 enforces it).
- `crates/wb-server/src/api/nodes.rs`: handlers; no SQL, no tonic.
- `crates/wb-daemon/src/`: `main.rs`, `identity.rs`, `state.rs`, `enroll.rs`, `failpoint.rs`, then `session.rs` (B), `renew.rs` (C), `spool.rs` (D).

### 2.10 SQL that matters for races

Lock order: `enrollment_token`, `app_user`, `execution_node`, `event_stream`, audit lock last. Every "exactly one" is a conditional write whose row count decides, in the transaction that also writes the event and the audit record. All times are database time.

```sql
-- Token use (8A-14, 15, 16). 0 rows: token_refused.
UPDATE enrollment_token t SET used_at = now() FROM app_user u
 WHERE t.token_hash = $1 AND t.used_at IS NULL AND t.expires_at > now()
   AND u.id = t.created_by AND <u is not disabled, the predicate of login>
RETURNING t.*;
-- Then, in the same transaction: read the creator's row FOR SHARE and memberships, and run the policy
-- function that created the token (2.8) again: permission of the kind or of the re-enrolled node, and
-- scope.read on the scope. No longer allowed: roll back (the token stays unused), token_refused.
-- A bad CSR after this commits the token use alone (8A-18). A database error rolls everything back.

-- Re-enroll: never lifts disabled.
UPDATE execution_node SET cert_serial = $2, prev_cert_serial = NULL, cert_first_used_at = NULL,
  cert_expires_at = $3, pubkey_sha256 = $4, enrolled_at = now(), activated_at = NULL, activated_by = NULL,
  status = CASE WHEN status = 'disabled' THEN 'disabled' WHEN kind = 'shared' THEN 'pending' ELSE 'online' END
 WHERE id = $1;

-- Accept a call or message (S = the serial of the connection). 0 rows: read the row, answer 2.7.
... WHERE id = $1 AND status <> 'disabled'
      AND (cert_serial = $S OR (prev_cert_serial = $S AND cert_first_used_at IS NULL))

-- First use, on an accepted Hello.
UPDATE execution_node SET cert_first_used_at = now()
 WHERE id = $1 AND cert_serial = $S AND cert_first_used_at IS NULL;

-- Back online: 1 row writes NODE_AVAILABLE. Unreachable: 1 row writes NODE_UNAVAILABLE.
UPDATE execution_node SET status = 'online' WHERE id = $1 AND status = 'unreachable' RETURNING id;
UPDATE execution_node SET status = 'unreachable'
 WHERE id = $1 AND status = 'online'
   AND greatest(last_heartbeat_at, enrolled_at) < now() - $lease
   AND (now() >= $grace_until OR last_heartbeat_at >= $grace_from) RETURNING id;

-- Disable: 1 row writes NODE_UNAVAILABLE (disabled) and node.disabled.
UPDATE execution_node SET status = 'disabled', disabled_by = $actor, disabled_at = now()
 WHERE id = $1 AND status <> 'disabled' RETURNING id;
-- T-15, only when the first statement gave 0 rows and the actor holds node.revoke: 1 row writes
-- node.disabled and no event; 0 rows is 409.
UPDATE execution_node SET disabled_by = $actor
 WHERE id = $1 AND status = 'disabled' AND disabled_by = owner_user_id AND owner_user_id <> $actor RETURNING id;
-- Automatic disable (cert_reuse, duplicate_session): the first statement with disabled_by = NULL.
-- disabled_at is always set. The T-15 statement cannot match it, so no person can turn an automatic
-- disable into a manual one.

-- Node stream number, then the platform_event insert.
UPDATE event_stream SET last_seq = last_seq + 1 WHERE stream_id = $1 RETURNING last_seq;

-- Activate: 0 rows is 409.
UPDATE execution_node SET status = 'online', activated_at = now(), activated_by = $actor
 WHERE id = $1 AND kind = 'shared' AND status = 'pending' AND enrolled_at IS NOT NULL
   AND activated_at IS NULL AND pubkey_sha256 = $2;

-- Enable: 0 rows is 409; read the row to choose the code of 2.8. Clears the activation (T-23).
UPDATE execution_node SET status = CASE kind WHEN 'shared' THEN 'pending' ELSE 'online' END,
  activated_at = NULL, activated_by = NULL, disabled_by = NULL, disabled_at = NULL
 WHERE id = $1 AND status = 'disabled' AND <permission condition re-checked on disabled_by>
   AND (disabled_by IS NOT NULL OR enrolled_at > disabled_at);
```

`RenewCertificate` locks the node row (`FOR UPDATE`), then decides: disabled, refuse; unsettled (2.12), `UNAVAILABLE` `session_unsettled`, and the daemon retries after one heartbeat interval; `S = cert_serial`, issue; `S = prev_cert_serial` and never first-used, issue again (8C-22); `S = prev_cert_serial` and first-used, set `disabled` with `disabled_by` NULL and audit `node.cert_reuse` (8C-21); else refuse. Issue sets `prev_cert_serial = S`, the new serial, expiry and `pubkey_sha256`, and clears `cert_first_used_at`. `RenewCertificate` and `Connect` pass the layer even with a superseded serial and do the serial check themselves, so that reuse is seen: a `Hello` with `S = prev_cert_serial` after first use is also `node.cert_reuse` (ADR-0027 point 6). Any other serial is `certificate_superseded` and audited as `node.cert_refused`, windowed.

`GET` lists filter by membership inside the query, as the WB-003 lists do.

### 2.11 Files of the daemon

Data directory: `--data-dir`, else `WB_DAEMON_DATA_DIR`, else the defaults of `docs/p0/01` §9.2. Directories 0700, files 0600, written as a temporary file in the same directory, `fsync`, rename, `fsync` of the directory. `run` holds an exclusive lock on `<data>/lock`; a second `run` on the same directory exits 1.

Checks at the start of `enroll` and `run`: the effective user is not root; the data directory, `identity/` and `identity.new/` are real directories (no symlink), owned by the effective user, with no group or other access. Else exit 1, naming the path. Files are created with exclusive create at mode 0600, never opened if they exist. The token `url` passes the rules of `WB_NODE_GATEWAY_URL` (2.1) and has no quote, backslash or control character before it reaches `node.toml`. `node_id` is parsed as a UUID, from the answer and from the file, before it is used in a path.

- `identity/key.pem` (PKCS#8), `cert.pem`, `ca.pem`.
- `identity/node.toml`, exactly two lines, values are a UUID and a URL so no escaping is needed: `node_id = "<uuid>"` and `control_plane_url = "<url>"`. Written last: its presence means "enrolled".
- Renewal writes key and certificate together into `identity.new/` and swaps by rename, so a crash leaves one complete pair. At start a complete `identity.new/` wins if `identity/` is missing.
- `state.json`: `{"state": "connected"|"connecting"|"pending"|"disabled"|"upgrade_required"|"reenroll_required", "heartbeatIntervalMs": n, "reconnectBackoffMaxMs": n, "updatedAt": "..."}`. It serves `status` and the next start. A missing or bad file means defaults. It never blocks a start (T-22).

CLI: `enroll [--token-file <f>] [--force] [--data-dir <d>]`, `run [--data-dir <d>]`, `status [--data-dir <d>]`. Any positional argument to `enroll` is a usage error (exit 2) that does not echo it. `status` prints `key: value` lines: `node_id`, `control_plane_url`, `pubkey_sha256` (from the current key), `cert_not_after`, `state`. An expired certificate prints `state: reenroll_required` whatever the file says. Logs go to stderr and never hold a token, key or CSR.

### 2.12 Session rules (part B and C)

- First message is `Hello`; answer `Welcome` with the values of 2.1. Then heartbeats every `heartbeatIntervalMs`. Each heartbeat runs the accept check of 2.10, so a disabled node loses its stream within one heartbeat even if the in-process signal is missed.
- `CapabilityReport` and the capabilities of `Hello` replace the whole set in one transaction (delete, insert). At M2 the daemon reports only OS, architecture and version, no isolation profile and no adapter (8B-03).
- A `pending` node connects, reports and stays `pending`. The sweeper reads only `online` rows, so `pending` is never `unreachable` (T-4).
- The sweeper ticks once per heartbeat interval, one transaction per node. It runs from the start (05 §10 step 4), but until `$grace_until` it skips a node that has not sent a heartbeat since `$grace_from` (ADR-0018 point 2). `$grace_from` is the start, or the moment the database came back after a failed tick; `$grace_until` is `startup_grace` later. ponytail: grace is per process; P0 runs one control plane.
- Sessions live in one in-process map by node id. `disable` signals the session after commit.
- A new `Hello` with the same boot id closes the old session at once (`session_replaced`). With another boot id, ADR-0027 applies: the old session is kept for three heartbeat intervals but its messages are not processed. A message read later than one interval after the new `Hello` disables the node (`node.duplicate_session`). Messages inside the first interval are dropped: they can be data a killed daemon left in the socket (8C-24). Both deadlines are fixed when a session is first replaced; later `Hello`s do not move them. The duplicate check runs before the serial check. While a replaced session is open the node is unsettled and gets no renewal; M4 adds no dispatch and no `FetchSecret`.
- Every message, also `EventBatch`, runs the accept check of 2.10 in the transaction that stores its effect.
- Capabilities: at most 64 per report, key at most 128 bytes, value at most 4 KiB. More is `protocol_violation`, and the stored set stays.
- HTTP/2 keepalive on both sides: every 60 s (ADR-0002), timeout 20 s. The silent-relay case of 8B-09 shortens the daemon side with `WB_TEST_KEEPALIVE_MS`. The server also closes a session with no message for one lease.
- Backoff: random in `[0, min(ceiling, 2^n s)]`, the ceiling from the last `Welcome`, reset after an accepted `Hello`.
- `max_workers` is reported from one constant (1) until M3 reads `daemon.toml`; no `daemon.toml` is read at M2.

### 2.13 Audit actions

Rules of 08 §12 apply. No token, key or CSR in `details`. The table is in 08 §12 ("Hành động của node ở M2").

`node.token_created`, `node.enrolled`, `node.reenrolled`, `node.activated`, `node.disabled`, `node.enabled`, `node.cert_renewed`, `node.cert_reuse`, `node.duplicate_session`; refusals `node.enroll_refused`, `node.enroll_throttled`, `node.cert_refused`, `node.quarantine_flood`, `secret.denied`, `event.quarantined`, `event.stream_owner`. Refusals write the first of each 60 s window per (address or node, action), with the window type of WB-003; the rest is counted in metrics.

`Enroll` limit: 10 per minute per address (/64 for IPv6), checked before the token (8A-20). Reuse `Throttle::new(u32::MAX, 10)` with a constant key. Known limit: daemons behind one NAT or edge proxy share the limit. The counter `wb_node_enroll_throttled_total` shows it.

Limits of the node listener: TLS handshake 10 s; 256 open connections, more are closed at accept and counted in `wb_node_connections_refused_total`; a connection with no client certificate lives at most 30 s; request body at most 16 KiB for `Enroll` and `RenewCertificate` (limited body in the layer), 4 MiB for `Connect`. ponytail: one global cap, per-address caps if one address fills it.

### 2.14 Spool (part D)

Structure as `docs/p0/04` §10. Bytes:

- Directory `spool/<stream_id>/`, segments `<first_seq, 20 digits>.seg`, at most 16 MiB.
- Record: `len` u32 little-endian, `crc` u32 little-endian, `len` bytes of protobuf `PlatformEvent`. `crc` is CRC-32 (IEEE) over the 4 `len` bytes then the payload. `len` above 65536 is corrupt. The CRC is a small table in `spool.rs`.
- `meta` is JSON `{"kind":"daemon","workerId":null,"lastSeq":n,"ackedSeq":n}`, replaced by rename on acknowledgement and before a segment is deleted. On open, `lastSeq` is the larger of `meta` and the last good record.
- Open: a bad record at the end of the last segment is cut off. A bad record elsewhere is not cut: records before it are sent, the directory stays, an error is logged and health is `degraded`.
- `fsync` after 50 ms or 64 events. An event is sent only after its `fsync`.
- Cap 1 GiB. Above 80 percent: `degraded`, `spool_high`, capacity 0.
- After `enroll` changes the node id (an ordinary token with `--force`), a non-empty `spool/` is renamed `spool-<old node id>/`: those streams belong to the old node.

Test hook: `WB_TEST_EMIT_EVENTS=<n>[:<payload bytes>]` appends `n` `EXECUTION_FAILED` events with invented workspace, project, run, task and execution ids and fence 1 to the daemon stream at start.

Ingest per batch, in one transaction: lock the `event_stream` row; owner check; for each event duplicate (skip), gap (stop, `StreamRewind from_seq = last_seq + 1`), else insert and advance. A `daemon` stream is created bound to the node on `Hello` (own boot id, and old ones named in `spool_streams`), by `INSERT ... ON CONFLICT DO NOTHING` then a check of kind and node. At M2 no pair (execution, node) exists, so step 4 of 06 §5 stores a placeholder for every event: `{reason, claimedEventId, eventType, bytes, sha256}`. `EventAck` follows the commit. An event for an execution that does exist cannot occur at M2; it is answered as a placeholder too, and M4 adds the accept path.

Quotas per node in a one-hour window (06 §5.1), counted from stored rows so that a restart does not reset them: at the 1,001st placeholder the session closes with `RESOURCE_EXHAUSTED` `quarantine_flood`, every `Hello` is refused so until the window has passed, and `node.quarantine_flood` is audited once. Above 20 new boot streams: an old stream gets `Rejected (stream_quota)` with `retry_after_ms` and no row; a `Hello` whose own boot id would be the 21st is refused with `RESOURCE_EXHAUSTED` `stream_quota`. The daemon keeps its spool and retries at the backoff ceiling.

### 2.15 Test harness

- `support/server.rs`: `serve_env` adds a generated master key file, `WB_NODE_GATEWAY_URL=https://127.0.0.1:<port>`, `WB_GRPC_ADDR` with a second free port, and the timings heartbeat 1000, lease 3, backoff 4000. `Server` gains `node_port()`.
- `support/daemon.rs`: `Daemon::{enroll(server, token), run, kill, status, data_dir}`; binary `WB_DAEMON_BIN`, else `target/wb-acceptance/debug/wb-daemon`.
- `support/relay.rs`: TCP relay with `cut`, `silence`, `half_close(direction)`, `restore`.
- `support/node_client.rs`: a tonic client with a chosen identity, able to send any message; certificates from any CA with `rcgen`.
- Test names `t8aNN_`, `t8bNN_`, `t8cNN_`, `t8dNN_`; e2e titles start with the id.
- `scripts/check.sh` builds both failpoints binaries into `target/wb-acceptance` and expects ids only for accepted or running parts.

### 2.16 Web

- Route `/nodes`, header link "Nodes", title and one `h1` "Nodes". Data from `GET /nodes`, organization names from the existing lookup, `isInstallationAdmin` from the session data.
- Refresh every 10 s while the document is visible, with every loaded page; it stops 5 minutes after the last pointer or key input and resumes on input. A failed refresh keeps the rows and shows an alert.
- The token lives only in the state of the dialog. It is not put in the query cache, the URL, storage or a log. It is dropped on close, on unmount and on session end.
- Command shown: `wb-daemon enroll`, then "paste the token when asked".
- Names: a helper escapes bidirectional and control characters as `\u{XXXX}`. React escapes markup.
- Actions update from the returned `NodeDto`, then invalidate the list. A dialog holds the hash it showed and compares it with each refresh (8E-35).

## 3. Tasks

**A-01 Base: dependencies, configuration, API document, store functions**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `Cargo.toml`, `Cargo.lock`, `crates/wb-server/{Cargo.toml,openapi.json}`, `crates/{wb-daemon,wb-acceptance}/Cargo.toml` (the second only for the dev-dependencies of 2.3), `crates/wb-server/src/{config.rs,main.rs}`, `crates/wb-server/src/api/{state.rs,routes.rs,dto.rs,openapi.rs}`, `crates/wb-store/src/{lib.rs,nodes.rs,events.rs}`, `crates/wb-store/tests/store_nodes.rs`.
- Do: 2.1 (parse all, use later), 2.3, typed bodies of 2.8, the SQL of 2.10 for tokens, enroll, lists, CA and node stream. The file mode rule of 2.1; the creator recheck and the enable condition of 2.10 (store functions with tests); the code `conflict.reenroll_required` and the field `disabledAutomatically`. Feature `failpoints` for `wb-daemon`. Keep the `serve`-only rule of the two required variables. Stop on a refused licence or on `aws-lc-sys`.
- Covers: 8A-01 (configuration half), 02, 14, 15, 16, 32, 33.

**A-02 Stack and scripts**
- Owner: devops-engineer. Tier: critical. securityReview: true.
- Files: `compose.yaml`, `.env.example`, `deploy/wb-entrypoint.sh`, `scripts/{gen-secrets,stack-check,check}.sh`, `.github/workflows/ci.yml`, `deploy/README.md`.
- Do: secret `wb_master_key`: 32 random bytes as 64 hex (the script makes 24 bytes for the passwords today, so the length becomes a parameter), existing file modes, never overwrite an existing one. `deploy/README.md`: the key is the fourth secret; store its backup apart from the database dump, because both together allow anyone to issue node certificates; the modes of 2.1. Also `WB_MASTER_KEY_FILE=/run/secrets/wb_master_key`, `WB_GRPC_ADDR=0.0.0.0:8443`, required `WB_NODE_GATEWAY_URL`, port `127.0.0.1:${WB_HOST_NODE_PORT:-8443}:8443`. `stack-check.sh`: both ports on loopback only, ports from 18080 to 18999, new expected count. `check.sh`: second failpoints build and the `t8` ids. No new secret on `wb-migrate`. The entrypoint needs a change only if `admin` would require the new variables; it must not. Record the duration of the Linux job (section 6).
- Covers: 8A-28.

**A-03 Harness for the new configuration, and architecture checks**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/support/{mod,server}.rs`, `crates/wb-acceptance/tests/{ci03_writers,ci11_features,a_startup}.rs`, `apps/web/e2e/global-setup.ts`.
- Do: 2.15 for the server; the same variables for both e2e servers; CI-03 rows `nodes` and `events` with caller `crates/wb-server/src/node_gateway/`; CI-11 control for the daemon.
- Covers: keeps the WB-003 to WB-007 suites green.

**A-04 Node gateway: PKI, listener, layer, Enroll, routes**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/node_gateway/{mod,pki,layer,enroll,admin,service}.rs`, `crates/wb-server/src/api/{mod,nodes,serve,ops,mounts,guard,state,router}.rs`, `crates/wb-server/src/{policy,metrics}.rs`, `crates/wb-server/src/api/planned-routes.txt`.
- Do: 2.4, 2.5, 2.7 (part A rows), 2.8 (three routes), 2.13 with the listener limits and both counters. Check the CA against its key at load (2.1). Call the policy recheck inside the `Enroll` transaction. The layer uses the SP-03 allowlist by full path. Unit tests: seal and open, wrong key, issued certificate fields, allowlist against the descriptor.
- Covers: 8A-01 to 07, 09 to 11, 13 to 16, 18 to 27, 29, 30, 32, 34, 36 (server side).

**A-05 Daemon: enroll and status**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/{main,identity,state,enroll,failpoint}.rs`.
- Do: 2.6 with its limits, 2.11 with its start checks (root refused for `enroll` too), each with a unit test. At a terminal, prompt and read one line without echo (T-19); otherwise read one line of stdin. Without `--force` an existing identity is refused before any connection.
- `run` exists in part A only as the start checks of 2.11, then exits 1 with "not available yet"; B-02 adds the rest. 8A-35 needs both commands.
- Covers: 8A-08, 12, 13, 17, 31, 35.

**A-06 Acceptance tests of part A**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/{n_enroll,n_gateway}.rs`, `crates/wb-acceptance/tests/n_common/mod.rs`, `crates/wb-acceptance/tests/support/{mod,daemon,node_client}.rs`, `crates/wb-acceptance/tests/c_seed_scan.rs`.
- Do: one test per id, in local and hosted configuration for the routes as 3B-28 does. 8A-17 proves with a fake server that no `Enroll` arrived; extra case: the server presents the genuine CA certificate with a leaf that CA did not sign. Bad token URL and a `node_id` that is no UUID are cases of 8A-31. 8A-36: `Connect` is not built in part A, so the "already connected daemon" is an open mTLS connection that still gets its `PERMISSION_DENIED` from `FetchSecret`. The root and other-owner cases of 8A-35 follow the rule of 8B-13: unit test, and Linux as root or reported as not run.
- Covers: 8A-01 to 8A-27, 29 to 36.

**A-07 Generated API types**
- Owner: frontend-engineer. Tier: mechanical. securityReview: false.
- Files: `apps/web/src/api/schema.d.ts`.
- Do: `npm run gen:api` as soon as A-01 is merged. No other change.
- Covers: the drift check of `check-web.sh`.

**E-01 Nodes page and token dialog**
- Owner: frontend-engineer. Tier: critical. securityReview: true (shows a credential).
- Files: `apps/web/src/pages/nodes.tsx`, `apps/web/src/components/{enroll-dialog.tsx,visible-text.ts,visible-text.test.ts,use-idle-refresh.ts,use-idle-refresh.test.ts}`, `apps/web/src/{app.tsx,messages.ts}`, `apps/web/src/components/layout.tsx`.
- Do: 2.16. Reuse `ListRegion`, `LiveRegion`, `single-flight.ts`, `ApiFailure`, the page-title helper.
- Covers: 8E-01 to 23, 36 to 43 for the list and the token dialog.

**E-02 e2e of step E1**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `apps/web/e2e/nodes.spec.ts`, `apps/web/e2e/{global-setup.ts,support/api.ts,support/fixtures.ts,support/ui.ts}`, `scripts/web/summary.mjs`.
- Do: seed node rows in all four states by SQL in the throwaway database (no route can make `unreachable`). Use the real daemon binary for "the token works". Record the token as a seed.
- Covers: 8E-01 to 23, 44, 36 to 43 (E1 part).

**B-01 Sessions, heartbeat, sweeper**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/node_gateway/{mod,service,session,sweeper}.rs`, `crates/wb-server/src/api/serve.rs`, `crates/wb-server/src/metrics.rs`, `crates/wb-store/src/{nodes,events}.rs`, `crates/wb-store/tests/store_nodes.rs`.
- Do: 2.12 without duplicate detection (a new session simply replaces the old), the heartbeat and sweeper SQL of 2.10, the accept check on every message, the capability caps. Metrics `wb_grpc_streams_active`, `wb_nodes{status}`.
- Covers: 8B-01, 02, 04 to 08, 10 to 12, 14, 15.

**B-02 Daemon: run and reconnect**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/{main,session,state,failpoint}.rs`.
- Do: root check first, lock, connect, heartbeat, capability, backoff, state file.
- Covers: 8B-01, 03, 05, 07 to 09, 11 to 13.

**B-03 Acceptance tests of part B**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/n_channel.rs`, `crates/wb-acceptance/tests/support/{mod,relay,node_client}.rs`.
- Do: one test per id. 8B-13 as root cannot run on the Mac without `sudo`: unit-test the decision with an injected uid, and run the real case in the Linux job if it has root in a container; else report it as not run. T-16: one manual run of 10 idle minutes at default timings, recorded by the EM.
- Covers: 8B-01 to 15.

**C-01 Activate, disable, enable, renew, reuse detection**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/node_gateway/{admin,enroll,service,session,pki}.rs`, `crates/wb-server/src/api/{nodes,mounts,guard}.rs`, `crates/wb-server/src/policy.rs`, `crates/wb-server/src/api/planned-routes.txt`, `crates/wb-store/src/nodes.rs`, `crates/wb-store/tests/store_nodes.rs`.
- Do: routes of 2.8 with the enable condition, automatic disables that leave `disabled_by` NULL (so `disabledAutomatically` is true), renewal of 2.10, duplicate rules of 2.12 in the given order. T-15: a disable by a holder of `node.revoke` on a node its owner disabled replaces `disabled_by` and is audited, without a second event.
- Covers: 8C-01 to 07, 09 to 14, 16, 18 to 24, 27 to 31.

**C-02 Daemon: renew, stop, re-enroll**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/{main,renew,session,enroll,identity,failpoint}.rs`.
- Do: renew at start and hourly after two thirds of the life, counted from the time of issue; check every second when the life is under one hour (test build). Swap, then reconnect with the same boot id. Exit codes of 2.7. `enroll --force` replaces the identity whatever `state.json` says, and resets it to `connecting`; with an ordinary token the machine becomes a new node (8C-32).
- Covers: 8C-08, 12, 15, 17, 22, 24, 25, 32.

**C-03 Acceptance tests of part C**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/n_lifecycle.rs`, `crates/wb-acceptance/tests/support/{daemon,node_client}.rs`.
- Do: one test per id except 8C-26. 8C-08 checks a marker file under `spool/` is untouched, since the spool arrives in part D. 8C-11 reads the state from the answer of `enable`: a personal node with no daemon turns `unreachable` at the next sweep, which is correct. 8C-24 kills the daemon while it is sending.
- Covers: 8C-01 to 25, 27 to 32.

**E-03 Activate, disable and enable on the page**
- Owner: frontend-engineer. Tier: critical. securityReview: true.
- Files: `apps/web/src/pages/nodes.tsx`, `apps/web/src/components/node-action-dialog.tsx`, `apps/web/src/messages.ts`; `packages/ui/src/dialog.tsx` only if it must change.
- Do: one dialog component with three texts, on the existing `ConfirmDialog` of `packages/ui`. Activate shows the full hash and blocks confirm when it changes. "Enable" on every disabled row, with the text of 8E-46, plus the text of 8E-54 when `disabledAutomatically` is true. On 409 `conflict.reenroll_required` the alert says that the system disabled this node because its key may have been copied and that it must be registered again first; the row is unchanged. Move focus to the row or list after success.
- Covers: 8E-24 to 35, 45 to 54, 36 to 43 for the three dialogs.

**E-04 e2e of step E2**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `apps/web/e2e/nodes-actions.spec.ts`, `apps/web/e2e/support/{api,ui}.ts`, `scripts/web/summary.mjs`.
- Do: compare the hash on the page with `wb-daemon status`. For 8E-47 personal, assert the state the server returned. For 8E-48 run disable, enable, then look for "Activate". For 8E-53 and 8E-54 seed an automatic disable by SQL (`disabled_by` NULL, `disabled_at` after `enrolled_at`).
- Covers: 8E-24 to 35, 45 to 54, 36 to 43 (E2 part).

**D-01 Ingest of daemon streams**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/node_gateway/{ingest,session,service,mod}.rs`, `crates/wb-store/src/events.rs`, `crates/wb-store/tests/store_events.rs`.
- Do: ingest of 2.14 with the accept check inside the ingest transaction and the two quotas, acks at most 200 ms after commit, windowed audits.
- Covers: 8D-01, 04 to 07, 10, 11.

**D-02 Daemon spool**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/{spool,session,enroll,failpoint,main}.rs`.
- Do: spool of 2.14, sending window, batches of at most 500 events and 1 MiB encoded, rewind, test hook. Unit tests: cut last record, bad middle record, reopen after all segments are gone.
- Covers: 8D-01 to 03, 08, 09, 8C-26.

**D-03 Acceptance tests of part D**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/n_spool.rs`, `crates/wb-acceptance/tests/support/{daemon,node_client}.rs`.
- Covers: 8D-01 to 11, 8C-26.

## 4. Criterion to task to test

The test of an id carries the id in its name. A row with several ids has one test per id.

| Criterion | Built by | Proved by |
|---|---|---|
| 8A-01, 8A-02 | A-01, A-04 | A-06 `n_gateway.rs` |
| 8A-03, 8A-04, 8A-05, 8A-06, 8A-07 | A-04 | A-06 `n_enroll.rs` |
| 8A-08, 8A-12, 8A-13, 8A-17 | A-05 (8A-13 also A-04) | A-06 `n_enroll.rs` |
| 8A-09, 8A-10, 8A-11 | A-04 | A-06 `n_enroll.rs` |
| 8A-14, 8A-15, 8A-16 | A-01, A-04 | A-06 `n_enroll.rs` |
| 8A-18, 8A-19, 8A-20 | A-04 | A-06 `n_enroll.rs` |
| 8A-21, 8A-22, 8A-23, 8A-24 | A-04 | A-06 `n_gateway.rs` |
| 8A-25, 8A-26 | A-01, A-04 | A-06 `n_enroll.rs` |
| 8A-27 | A-04, A-05 | A-06 `c_seed_scan.rs` |
| 8A-28 | A-02 | A-02 `scripts/stack-check.sh` |
| 8A-29, 8A-30 | A-04 | A-06 `n_gateway.rs` |
| 8B-01, 8B-05, 8B-07, 8B-08, 8B-11, 8B-12 | B-01, B-02 | B-03 `n_channel.rs` |
| 8B-02, 8B-04, 8B-06, 8B-10, 8B-14 | B-01 | B-03 `n_channel.rs` |
| 8B-03, 8B-09 | B-02 | B-03 `n_channel.rs` |
| 8B-13 | B-02 | B-02 unit test; B-03 on Linux as root |
| 8C-01, 8C-02, 8C-03, 8C-04, 8C-05 | C-01 | C-03 `n_lifecycle.rs` |
| 8C-06, 8C-07, 8C-09, 8C-10, 8C-11 | C-01 | C-03 `n_lifecycle.rs` |
| 8C-08, 8C-15, 8C-17, 8C-25 | C-02 | C-03 `n_lifecycle.rs` |
| 8C-12, 8C-22, 8C-24 | C-01, C-02 | C-03 `n_lifecycle.rs` |
| 8C-13, 8C-14, 8C-16, 8C-18, 8C-19 | C-01 | C-03 `n_lifecycle.rs` |
| 8C-20, 8C-21, 8C-23 | C-01 | C-03 `n_lifecycle.rs` |
| 8C-26 | D-01, D-02 | D-03 `n_spool.rs`; accepted with part D |
| 8A-31, 8A-35 | A-05 | A-06 `n_enroll.rs`, A-05 unit tests |
| 8A-32 | A-01, A-04 | A-06 `n_enroll.rs` |
| 8A-33 | A-01 | A-06 `n_gateway.rs` |
| 8A-34, 8A-36 | A-04 | A-06 `n_gateway.rs` |
| 8B-15 | B-01 | B-03 `n_channel.rs` |
| 8C-27, 8C-28, 8C-29, 8C-30, 8C-31 | C-01 (8C-27, 8C-28 also A-01) | C-03 `n_lifecycle.rs` |
| 8C-32 | C-02 | C-03 `n_lifecycle.rs` |
| 8D-10, 8D-11 | D-01 (8D-11 also D-02) | D-03 `n_spool.rs` |
| 8E-53, 8E-54 | A-01, C-01, E-03 | E-04 `nodes-actions.spec.ts` |
| 8D-01 | D-01, D-02 | D-03 `n_spool.rs` |
| 8D-02, 8D-03, 8D-08, 8D-09 | D-02 | D-03 `n_spool.rs` |
| 8D-04, 8D-05, 8D-06, 8D-07 | D-01 | D-03 `n_spool.rs` |
| 8E-01, 8E-02, 8E-03, 8E-04, 8E-05, 8E-06, 8E-07, 8E-08, 8E-09 | E-01 | E-02 `nodes.spec.ts` |
| 8E-10, 8E-11, 8E-12, 8E-13 | E-01 | E-02 `nodes.spec.ts` |
| 8E-14, 8E-15, 8E-16, 8E-17, 8E-18, 8E-19, 8E-20, 8E-21, 8E-22, 8E-23 | E-01 | E-02 `nodes.spec.ts` |
| 8E-24, 8E-25, 8E-26, 8E-27, 8E-28, 8E-35 | E-03 | E-04 `nodes-actions.spec.ts` |
| 8E-29, 8E-30, 8E-31, 8E-32, 8E-33, 8E-34 | E-03 | E-04 `nodes-actions.spec.ts` |
| 8E-36, 8E-37, 8E-38, 8E-39, 8E-40, 8E-41, 8E-42, 8E-43 | E-01, then E-03 | E-02, then E-04 |
| 8E-44 | E-01 | E-02 with `w_e2e_scan.rs` |
| 8E-45, 8E-46, 8E-47, 8E-48, 8E-49, 8E-50, 8E-51, 8E-52 | E-03 (8E-48 also C-01) | E-04 `nodes-actions.spec.ts` |

Total: 36 + 15 + 32 + 11 + 54 = 148 ids.

## 5. Risks and who verifies them

| Risk | Verified by |
|---|---|
| The probe of 2.6 must never complete a handshake or send data; no accept-all verifier may be reachable elsewhere | security-reviewer, 8A-17 |
| CA key: only encrypted at rest, never logged; loss of the master key means every node re-enrolls (ADR-0026) | security-reviewer, 8A-02, 8A-27 |
| The layer is fail closed; the off switch exists only in a failpoints build | security-reviewer, 8A-21, CI-11 |
| `RenewCertificate` skips the serial check of the layer: it must do its own | security-reviewer, 8C-21, 22 |
| False `node.duplicate_session` after a kill (buffered messages, a relay that releases late). The settling interval of 2.12 reduces it and does not remove it. The cost is an admin "Enable" | code-reviewer, 8C-23, 24 |
| Lock order and one event per transition | code-reviewer, store tests with two connections |
| An enrolled node floods placeholders or streams: capped at 1,000 and 20 per hour in D-01 | security-reviewer, 8D-10, 11 |
| "Enable" puts a cloned identity back to work | security-reviewer, 8C-27, 28 |
| A token on the page is a credential for one hour | security-reviewer, 8E-19 to 21, 44 |
| A crash between key and certificate writes would lose the node identity | code-reviewer, `identity.new` swap, 8C-22 |

## 6. Gates, disk and CI time

Cannot run on the dev machine: the Linux x86_64 job; 8B-13 as real root; the daemon on Linux paths. They run only in hosted CI or are reported as not run. AT-02 is only partly covered: real isolation profile, `AdapterHealth` and the reference scenario on an N-1 daemon need M3 and M4.

Disk: two failpoints binaries share `target/wb-acceptance`. Check free space before A1 and use the lean profile variables.

CI time: M2 adds one more binary build, `rcgen` and `x509-parser`, and tests that wait on real timers (heartbeat 1 s, unreachable after 3 s, start-up grace 7 s, certificate lives of tens of seconds). The added minutes are not measured. Rule: the EM records the duration of the Linux job at the end of each part. Above 45 of the 60 minutes, A-02's owner moves the `n_*` tests into a second Linux job before the next part starts. Never raise the limit instead.

## 7. Decisions

| T | Decision | Reason |
|---|---|---|
| T-1 | Build part D last, in M2 (Q-1 (a)). See below | permanent code, but no real event until M4 |
| T-2 | gRPC status plus fixed reason text (2.7) | no change of C1 |
| T-3 | Failpoints-only variables (2.2); the timings are normal configuration | a release build cannot weaken a certificate or a check |
| T-4 | Personal node `online` at enroll; `pending` never `unreachable` | ADR-0017 point 5; the sweeper reads `online` only |
| T-5 | Keep the rule of 01 §10; the test build reports another version | proves both sides without an old release |
| T-6 | 10 per minute per address, `rate_limited`, before the token | reuses the login throttle; the token stays unused |
| T-7 | The names of 2.13; refusals once per window | no audit flood from anonymous callers |
| T-8 | CA made at the first `serve`; harness, compose and `.env.example` change in wave A1 | no extra command; the index settles the race |
| T-9 | `organizationId` required, `workspaceId` optional, `scope.read` needed also by an installation admin, else 404; checks `node_ca`, `node_listener` | PM-2 (b) gives no implicit role |
| T-10 | Placeholder and new-boot-stream quotas ship in D-01; the other quotas stay with AT-09 (M4) | these two protect paths that exist at M2 (security-reviewer) |
| T-11 | `Enroll` does not refuse a shared node on macOS | the dispatcher decides by capability, not by OS |
| T-12 | `Enroll` stays in `NodeGateway` on one listener | SP-03 passed on Linux too; R1 did not occur |
| T-13 | CI-03 rows for both store modules in A-03; CI-02 unchanged | the module places of 02 §4 hold |
| T-14 | Both `PERMISSION_DENIED`; `FetchSecret` also audits `secret.denied`, windowed; `UploadArtifact` logs only | only one of them asks for a secret |
| T-15 | An admin disable replaces `disabled_by` | otherwise the owner could undo it |
| T-16 | One manual 10 minute idle run at default timings in part B; keepalive stays at 60 s | ADR-0002 fixes 60 s or more; too long for the suite |
| T-17 | Refresh 10 s, visible only, stop after 5 idle minutes | the page must not keep a session alive |
| T-18 | 409 `conflict.concurrent_change` for both activate cases | the client does the same thing: reload |
| T-19 | Prompt and read one line without echo | the token stays off the screen and out of argv |
| T-20 | Not stored now; a nullable column with the ticket that shows it | nobody reads it at M2; `status` and logs have it |
| T-21 | Extend the WB-005 launcher in E-02; `unreachable` and `disabled` rows by SQL | no route makes them |
| T-22 | Yes, a new `run` always connects; `state.json` is for `status` | the server decides |
| T-23 | Yes, "Enable" clears `activated_at` and `activated_by` | else the shared node could never be activated again |

Further decisions: a renewal also updates `pubkey_sha256`, because `status` prints the current key and a waiting node would otherwise be impossible to activate after 7 days. The release certificate life is fixed at 7 days, not configurable. `enroll --force` with an ordinary token makes a new node. Both are written into 08 §10 where they add to it.

**T-1 in full.** At M2 the spool of a real daemon stays empty. Every event of a daemon stream needs a workspace, project, run, task, execution and fence of at least 1, and nothing is dispatched before M4. Part D can therefore only carry records that the test hook invents, and the server files each one as a quarantined placeholder. Permanent code: the spool format and its crash recovery, replay, acknowledgement, rewind, stream ownership, batch limits, `spool_high` and the placeholder path. Throwaway: the hook and the assertion that everything is quarantined. Not proved: the accept path, fencing and the other quotas, which AT-09 proves at M4. Part D is thus not mostly scaffolding. It is early work with no visible use before M4.

The PM decided Q-1 to Q-3 on 2026-12-22, all (a) (`docs/p0/00-gaps.md`, "Duyệt lần 23").

**Q-1, decided (a).** 8C-26 belongs to part C but needs part D.
Part D stays in M2, and 8C-26 is accepted with part D, not with part C. Not chosen: moving both to M4.

**Q-2, decided (a).** `NodeDto` gets `disabledAutomatically`, and the "Enable" dialog says that the system disabled the node. An automatic disable is the only one that leaves `disabled_by` empty, so this needs no migration and no new query. The field does not tell certificate reuse from a duplicate session; the audit record does. The owner of a personal node cannot lift an automatic disable (`node.revoke` is needed), and "Enable" answers 409 until the node is enrolled again.

**Q-3, decided (a).** ADR-0027 is accepted.

**What an administrator does with an automatically disabled node.** Two ways, both ending in a new key:
1. Without the API: leave the old node disabled, create a new token on the screen, and run `wb-daemon enroll --force` on the trusted machine. It becomes a new node; a shared one is then activated. The old row stays in the list as "Disabled".
2. Keeping the node id: a re-enrollment token through `POST /node-enrollments` with `reenrollNodeId` (the owner for a personal node, an installation admin for a shared one), `wb-daemon enroll --force`, then "Enable" on the screen by a holder of `node.revoke`, then "Activate" if shared, then start the daemon.

Way 1 is the one to write in the operator text, since way 2 needs a hand-made API call.

## 8. Contract changes, records and open checks

| Contract | Change |
|---|---|
| C1, C2, C3, C4 | none expected. If A-01 finds a missing field in `wb-domain`, it stops |
| C5 | additive, one regeneration in A-01: `change-procedure.md` entry 4 |
| C6 | none; no new migration |

Documents changed with this design: ADR-0026 and ADR-0027; AT-02 and FJ-5 in `docs/p0/10`; 02 §6.2; 04 §10 (spool bytes; no ADR, since 04 already decided the structure); 08 §2, §10 and §12; the default of `WB_GRPC_ADDR` in 01 §9.1; `change-procedure.md` entry 4.

To check first, because no shell was available: `rcgen` features and licences of new crates; whether ADR 0026 or 0027 is taken on another branch; the login predicate for a disabled user; free disk; how `tonic` 0.14.10 sets a handshake timeout and accepts a wrapped listener for the connection cap.
