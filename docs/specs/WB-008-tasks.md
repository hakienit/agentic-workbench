# WB-008 tasks: node channel (milestone M2)

**Status:** design and task split by the solution-architect, 2026-12-22. Spec: `docs/specs/WB-008.md` (approved by the PM on 2026-12-22, "Duyệt lần 21"; PM-22 (a), the "Enable" control, "Duyệt lần 22"). Part A is accepted (2026-12-23). Part B was checked against the code of part A and corrected on 2026-12-23; four criteria were added ("Duyệt lần 27"). Part B accepted (2026-12-23, "Duyệt lần 29"). Part C accepted (2026-12-23, "Duyệt lần 32"). Part D is accepted (2026-12-24, "Duyệt lần 36"). Part C was checked against the code of parts A and B and corrected on 2026-12-23, before its build; the contract is 2.17.
**Precedence:** ADRs, then `docs/p0`, then the spec, then this file. A task that finds a conflict stops and tells the EM.
**Not built or run:** this file was written without a shell. Section 8 lists what must be checked first.

## 1. Waves

Parts are accepted one at a time in the order A, B, C, D, with E1 at any point after A and E2 at any point after C. E1 may run beside B, and E2 beside D, because their files are disjoint. No task needs a later part. "One owner per file per wave" holds inside every row. On the dev machine, waves run with one cargo build at a time, whatever the table allows.

| Wave | Part | Tasks (parallel) | Starts when |
|---|---|---|---|
| A1 | A | A-01 backend, A-02 devops, A-03 qa | WB-003 D-3 is committed (it shares `openapi.json`, `openapi.rs`, `scripts/stack-check.sh` and `deploy/README.md` with this wave) |
| A2 | A | A-04 backend (server), A-05 backend (daemon), A-07 frontend (generated types only, first) | A1 and the addition of 2.3 are merged and green (except the planned C5 hash) |
| A2b | A | A-08 backend (server, store), A-09 devops | A2 merged. The two start in parallel; the final `stack-check.sh` run needs both |
| A3 | A | A-06 qa | A2 merged; its tests for 8A-37 and 8A-38 need A-08 and A-09 |
| E1.1 | E1 | E-01 frontend | A accepted |
| E1.2 | E1 | E-02 qa | E-01 merged |
| B1 | B | B-01 backend (store, server), B-02 backend (daemon), B-03 qa (step 1, then helpers and test bodies), B-04 devops | A accepted and the design review of section 5 done (both 2026-12-23) |
| B2 | B | B-03 qa (step 2: all tests green) | B-01, B-02 and B-03 step 1 merged; B-04 needs the test of 8B-13 for its final run |
| C1 | C | C-01a backend (store, routes), C-02 backend (daemon), C-03 qa (step 1, then helpers and test bodies) | B accepted and the security-reviewer has read 2.17. C-03 step 1 merges first |
| C2 | C | C-01b backend (node channel) | C-01a merged; it can be written against 2.17 before that |
| C3 | C | C-03 qa (step 2: all tests green) | C-01b and C-02 merged |
| E2.1 | E2 | E-03 frontend | C and E1 accepted |
| E2.2 | E2 | E-04 qa | E-03 merged |
| D1 | D | D-01 step 0 backend, D-03 step 1 qa; then D-01 backend (store, server), D-02 backend (daemon), D-03 bodies qa | C accepted (2026-12-23), design review of 2.18 |
| D2 | D | D-03 step 2 qa | D-01 and D-02 merged |

Gate per wave: `scripts/check.sh`; `scripts/check-web.sh` for E, A2 and A3; `scripts/check-extra.sh deny` for A1 (new crates); `scripts/stack-check.sh` at the end of A. Two planned red windows, both from the regenerated `openapi.json`: the live freeze test for C5, until the architect copies the hash after the regeneration of A-08 (`change-procedure.md` entry 4); and the generated-types check of `check-web.sh`, until A-07 lands. No push to `main` while either is red.

Gate inside B1: part B changes behavior that tests of part A rely on. B-03 step 1 makes those tests valid for both behaviors and is merged first; it must be green against the code of part A. B-01 and B-02 are then green on their own with fmt, clippy (with and without `failpoints`), the unit and store tests and the part A suites. `wb8_parts="a b"` in `check.sh` lands with step 2, so the ids of part B are expected only when their tests exist.

Gate inside part C: five tests of parts A and B assert what part C changes (C-03, step 1). Step 1 makes them valid for both behaviors and is merged first, green against the code of part B. C-01a, C-01b and C-02 are then each green on their own with fmt, clippy (with and without `failpoints`), the unit and store tests and the suites of parts A and B. `wb8_parts="a b c"` lands with step 2.

Why A-01 is one task: configuration, dependencies, the store functions and the API document are used by both A-04 and A-05 or by the gate, and only one task per wave may touch `Cargo.toml` and `Cargo.lock`.

## 2. Contracts

### 2.1 Configuration of `wb-server serve`

Read by `serve` only. `migrate`, `openapi` and `admin create` neither read nor require them.

| Variable | Rule | Default |
|---|---|---|
| `WB_NODE_GATEWAY_URL` | required; `https`, a host (DNS name or IPv4; no IPv6 in P0), optional port, no path (not even a final `/`), query, fragment or user info | none |
| `WB_MASTER_KEY_FILE` | required; an absolute path to a regular file holding exactly 64 lower-case hex characters and at most one final LF (32 bytes) | none |
| `WB_GRPC_ADDR` | socket address | `127.0.0.1:8443` (loopback, as `WB_HTTP_ADDR`; compose sets `0.0.0.0:8443`) |
| `WB_HEARTBEAT_MS` | 1000 to 60000 | 15000 |
| `WB_LEASE_HEARTBEATS` | 2 to 10 | 3 |
| `WB_RECONNECT_BACKOFF_MAX_MS` | 1000 to 300000 | 60000 |
| `WB_EVENT_ACK_TIMEOUT_MS` | 1000 to 300000 | 30000 |
| `WB_MAX_INFLIGHT_EVENTS` | 500 to 50000 | 5000 |
| `WB_NODE_CONNECTIONS_PER_ADDRESS` (part B) | 1 to 256 | 32 |

**`WB_NODE_CONNECTIONS_PER_ADDRESS`** (8B-16, approved by the PM on 2026-12-23): open connections of the node listener from one address (/64 for IPv6).
- Parsed by `integer` in `config.rs`; the error is that of its neighbours: `WB_NODE_CONNECTIONS_PER_ADDRESS`, `must be an integer within the documented range`. An empty value is an error.
- The cap of all connections stays 256 and is not configurable. The value 256 therefore switches the address cap off.
- `NodeConfig.connections_per_address`, passed to the listener as `Limits.per_address`.
- Compose names it, because the container gets only the variables that `compose.yaml` lists: `WB_NODE_CONNECTIONS_PER_ADDRESS: ${WB_NODE_CONNECTIONS_PER_ADDRESS:-32}`. `.env.example` has it as a comment line with the default.
- Plan two places per daemon: after a cut, the old connection can hold its place until the server notices, while the daemon already opens a new one. An operator therefore raises the value when more than about 15 daemons reach the server from one address: behind one NAT, behind an L4 edge, or through the port publishing of a container engine. The sign is a growing `wb_node_connections_refused_total` and the log line `node_connection_refused` with `limit="address"`, while daemons keep reconnecting.
- The cost: behind a shared address, one client without a certificate can fill all places of that address (each for up to 30 s, again and again) and so keep every daemon there out. With 256 it can fill the whole listener: that value removes this protection.
- The limit of 10 `Enroll` calls per minute and address stays as it is and gets no setting. Behind a shared address it covers the whole installation. It affects only enrollment, not running or reconnecting daemons; a throttled call leaves the token unused, and the person tries again after a minute. `wb_node_enroll_throttled_total` shows it.

Master key file mode: writable by group or others, refuse to start; readable by others, one `warn` line. Compose mounts mode 644 from the 700 directory `secrets/`, so the warning appears there and is expected; hosted uses 0400 or 0600. At load the server also checks that the CA certificate and the stored fingerprint match the unsealed key (ADR-0026).

`lease_ms = WB_HEARTBEAT_MS * WB_LEASE_HEARTBEATS`. `startup_grace = WB_RECONNECT_BACKOFF_MAX_MS + lease_ms` (ADR-0018 point 2). An error names the variable and never prints its value or the file content. The first two are checked before any bind (8A-01). The timings, `WB_MAX_INFLIGHT_EVENTS` and the address cap are used from part B on.

Order in `serve`: configuration, master key file, web build, database, CA (load or create, then verify), node listener bind, HTTP listener bind, serve both. The key file comes before the database, as built in A-01: a bad file fails without a connection. Nothing binds before the CA is verified. A stop signal drains both within the existing 30 s.

**Database URL (8A-37).** Read by `serve` and `admin create`. `migrate` and `openapi` ignore both variables.
- Exactly one of `WB_DATABASE_URL` and `WB_DATABASE_URL_FILE`. A variable that is present counts as set, also when it is empty. The error (`ConfigError.var`, then its text), so that the existing tests stay green:
  - none set: `WB_DATABASE_URL`, `is required (or WB_DATABASE_URL_FILE)`
  - both set: `WB_DATABASE_URL_FILE`, `must not be set together with WB_DATABASE_URL`
  - the one that is set is empty: that variable, `is required`
  - any file or content error: `WB_DATABASE_URL_FILE` and one of these texts (as built in A-08, accepted): `must be an absolute path`, `must be a readable regular file`, `must not be writable by group or others`, `must be at most 4096 bytes`, `must hold one line of UTF-8 text, with at most one final LF`, `must not be an empty file`
- `WB_DATABASE_URL_FILE`: absolute path to a regular file, not writable by group or others, at most 4096 bytes, UTF-8, at most one final LF, not empty. Same handling as `load_master_key`: check before opening, check the open handle again, bounded read. No warning for "readable by others", because the one warning of 8A-33 belongs to the master key.
- The content gets the same checks as the value of `WB_DATABASE_URL`, with no second parser. Every later database error names the variable that was used. No error or log holds the path, the content or the URL.

**Role check (8A-38).** `serve` only, after the schema check and before the installation switches are recorded, so before any write and any bind. `admin create` is not checked. One query in `wb-store`, over every role that `session_user` is a member of, itself included:

```sql
SELECT bool_or(r.rolsuper),
       bool_or(r.rolname IN ('pg_execute_server_program', 'pg_write_server_files')),
       bool_or(r.rolcreaterole),
       bool_or(r.oid = d.datdba),
       bool_or(r.oid = n.nspowner),
       bool_or(r.oid = c.relowner),
       bool_or(has_table_privilege(r.oid, c.oid, 'UPDATE, DELETE, TRUNCATE')
               OR has_any_column_privilege(r.oid, c.oid, 'UPDATE'))
  FROM pg_roles r, pg_database d,
       pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
 WHERE pg_has_role(session_user, r.oid, 'MEMBER')
   AND d.datname = current_database()
   AND c.oid = 'public.audit_record'::regclass;
```

The schema name is fixed, so that a `search_path` set on the role cannot point the check at another table.

The first true column gives the message `<variable>: the database role <rule>`. Columns and rules, in this order (rules 2, 3 and 5 added on 2026-12-22 after the security review):
1. `is a superuser`
2. `can become a superuser`: these two predefined roles reach the operating system user of the server
3. `can create roles`
4. `owns the database`
5. `owns the schema of audit_record`: the owner of a schema can drop a table in it without owning it, and the append-only triggers do not stop `DROP TABLE`
6. `owns audit_record`
7. `can change audit_record`

Rule 4 comes before rule 5 because schema `public` belongs to `pg_database_owner` by default (PostgreSQL 15 and newer), and the database owner is an implicit member of that role. Both rules are then true, also for a member of the owner role, and the message stays `owns the database`. A superuser is a member of every role, so all rules are true for it and rule 1 is reported.

`CREATEROLE` is refused on every server version, not only before 16, because the application role never needs it and one rule without a version branch can be tested on our PostgreSQL 17.

A membership counts like the right itself, because `SET ROLE` reaches it. A failed query, no row or a NULL also refuses, with `<variable>: the database role check failed: <reason>`; the reason is a fixed text or an SQLSTATE, never the URL.

**Compose.** The secret `wb_database_url` holds `postgres://wb_app:<content of wb_app_password>@postgres:5432/wb` without a final LF. `wb-server` mounts `wb_database_url` and `wb_master_key` only, and gets `WB_DATABASE_URL_FILE=/run/secrets/wb_database_url`. A restart and `admin create` in a second process read the same read-only file, so nothing is written in the container and no `tmpfs` is needed (ADR-0021, update 2026-12-22).

### 2.2 Test-only switches

Compiled only with the Cargo feature `failpoints` (which refuses a release profile). A normal build does not read these variables and holds `false` for the names. CI-11 covers both binaries.

`wb-server`, names for `WB_FAILPOINTS`: `node.ca_not_loaded`, `node.listener_down` (both only change `/readyz`), `node.auth_layer_off` (the layer lets every call through, control case of 8A-21).
`wb-server`, variable: `WB_TEST_NODE_CERT_TTL_SECONDS` (10 to 604800). Without it a node certificate lives 7 days.

`wb-daemon` cannot depend on `wb-store`, so it has its own `failpoints` feature and a small `failpoint.rs` with the same `compile_error!`. Variables: `WB_TEST_DAEMON_VERSION` (reported version; the server is 0.1.0, so 0.0.9 is one minor behind and 0.2.0 is outside), `WB_TEST_KEEPALIVE_MS` (interval and timeout of the HTTP/2 keepalive), `WB_TEST_SPOOL_CAP_BYTES` and `WB_TEST_EMIT_EVENTS` (part D). Name for `WB_FAILPOINTS` (comma-separated, as in `wb-server`): `daemon.renew_discard` (C-02, for 8C-22). While it is set, the daemon drops every certificate that `RenewCertificate` answers, before anything is written, and prints `the new certificate was discarded (failpoint)`. `failpoint.rs` stays the only file that reads a test variable; its unit test that scans the other files gets `renew.rs` and the name `WB_FAILPOINTS`, and `spool.rs` in part D. The two variables of part D are defined in 2.14. Part D adds no name for `WB_FAILPOINTS` on either side.

### 2.3 Dependencies

| Crate | Where | Need | To check in A-01 |
|---|---|---|---|
| `rcgen` 0.14.12 (as SP-03), no default features; `pem`, `ring`, `x509-parser` | `wb-server`, `wb-daemon` | make keys, CSRs and certificates | exact feature names; no `aws-lc-sys` in `Cargo.lock`; licence |
| `x509-parser` 0.18.1 | `wb-server`, `wb-daemon` | server: read SAN, EKU and serial of a client certificate, read the CSR; daemon: read the validity of `cert.pem` (`status`, and renewal in C-02) | same version as the one `rcgen` pulls; licences of its tree |
| `ring`, `zeroize` | `wb-server` | AES-256-GCM, wiping | already in the lock |
| `tokio-rustls`, `rustls` | `wb-daemon` | the CA probe of 2.6 | already in the lock; `ring` provider only |
| `rustix` (`fs`, `process`) | `wb-daemon` | effective uid, file lock, free disk | already in the lock |

`deny.toml` allows no exception without a PM reply. A refused licence stops the task. No `toml`, `crc32fast` or `sysinfo`. CI-01 needs no rule change: 02 §3 already allows `tonic` in both binaries. `wb-acceptance` gets these dev-dependencies, which CI-01 exempts from its third-party rules: `wb-proto` with `grpc`; `rcgen`; `tonic` (client with a chosen identity, calls to unknown paths, the fake server of 8A-17); `x509-parser` (read issued certificates, 8A-19, 8C-18); `rustls` and `tokio-rustls` (capture the listener certificate, 8A-30).

**Addition before A2 starts** (owner of A-01, one change of manifests and `Cargo.lock`): `x509-parser` in `wb-daemon`; `tonic`, `x509-parser`, `rustls`, `tokio-rustls` as dev-dependencies of `wb-acceptance`. All are workspace dependencies already in the lock, so no new crate enters. CI-01 has no rule for `x509-parser`, and allows it in `wb-daemon`.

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
4. Open a second connection with `tls_config_with_verifier(ClientTlsConfig::new(), pinned_verifier(<that certificate>))`, no identity. `pinned_verifier` (`enroll.rs`) is the standard WebPKI verifier with the pinned CA as its only root, plus a required `serverAuth` EKU. It checks chain, host, expiry and EKU.
5. Only then call `Enroll`. Compare `ca_certificate_pem` of the answer with the pinned one; different is an error.

Limits, as built: 10 s for the second connection (TCP, TLS and HTTP/2 together), then a separate 30 s for the `Enroll` call. There is no retry. From the moment the request is sent, every failure, also a bad answer or a failed write of the identity, ends with "The token may be used up: check the node list and create a new token." The one exception is `rate_limited`, which the server answers before it looks at the token (2.13). A failure before the send does not say it.

**Every connection of the daemon to the control plane** follows step 4 (security-reviewer, accepted 2026-12-22): `pinned_verifier` with the stored `ca.pem`. The client identity is added with `.identity()` on the `ClientTlsConfig`. `.ca_certificate()` is never used in `wb-daemon`. The probe of step 2 is the only exception; it never completes a handshake.

### 2.7 gRPC refusals (T-2)

`Status.message` is exactly the reason below, nothing else. The daemon compares code and reason. A message it does not know is treated as a lost connection.

| Where | Code | Reason | Daemon does |
|---|---|---|---|
| Layer: no certificate, no node SAN, no `clientAuth`, not valid yet | `UNAUTHENTICATED` | `certificate_required` | retry with backoff |
| Layer, or any call or message: certificate expired | `UNAUTHENTICATED` | `certificate_expired` | state `reenroll_required`, exit 4 |
| Any call or message: node `disabled` | `PERMISSION_DENIED` | `node_disabled` | write state, exit 3 |
| Any call or message: serial not accepted (2.10), except the `unavailable` cases of 2.17. For M4, `FetchSecret` and `UploadArtifact` also answer `unavailable` for a previous certificate after use, provided that nothing is served, `node.cert_refused` is written and the connection closes | `UNAUTHENTICATED` | `certificate_superseded` | state `reenroll_required`, exit 4 |
| `Enroll`: token unknown, used, expired, or creator disabled | `PERMISSION_DENIED` | `token_refused` (one reason, no oracle) | print, exit 1 |
| `Enroll`, `RenewCertificate`: bad CSR, over 4 KiB, not P-256, bad hostname; `RenewCertificate` before half of the life of the calling certificate (2.10) | `INVALID_ARGUMENT` | `bad_request` | `enroll`: print, exit 1. Renewal: print, the session goes on, again at the next check (2.11) |
| `Enroll`: address over the limit | `RESOURCE_EXHAUSTED` | `rate_limited` | print, exit 1 |
| `Hello`: version not accepted | `FAILED_PRECONDITION` | `upgrade_required` | state, retry at the backoff ceiling |
| Stream: `Hello` malformed or not first, a second `Hello`, a capability report over a limit, a message over the cap of 2.13 or one that does not decode, a message this part does not serve; second `Connect` on a connection; from part D a boot id that is taken, more than 1,000 `spool_streams` or a batch that breaks the form of 2.18 | `INVALID_ARGUMENT` | `protocol_violation` | log, retry |
| No message for one lease, also when no `Hello` came | `UNAVAILABLE` | `unavailable` | retry |
| Session replaced by a newer one (part B: any boot id; from C-01b: the same boot id at once, another boot id three heartbeat intervals after the first replacement) | `ABORTED` | `session_replaced` | retry after the backoff ceiling, never at once |
| From C-01b: the call or message that makes the server disable the node (`node.cert_reuse`, `node.duplicate_session`), and every other open session of that node | `PERMISSION_DENIED` | `node_disabled` (the audit record holds the cause; the peer is not told) | write state, exit 3 |
| `FetchSecret`, `UploadArtifact` at M2 | `PERMISSION_DENIED` | `not_dispatched` | not called at M2 |
| Database lost, server draining; from part B: node id and certificate serial over their budget, or all places of the accept check taken (2.13). From C-01b on, calls and `Hello` count per node, certificate serial and client address (`address_key`), and messages per session. Also from C-01b: the previous certificate after the current one was used, in a heartbeat, a report or a `recheck` (2.17 point 7), and in the exception of 2.17 rule (d); and a `Hello` on an older connection (2.17 point 8) | `UNAVAILABLE` | `unavailable` | retry with backoff, state `connecting` |
| `RenewCertificate` while the node is unsettled, while another task holds its node lock (2.17), on a connection without an open session, or with the previous certificate less than one heartbeat interval after the current one was issued (2.10) | `UNAVAILABLE` | `session_unsettled` | the session goes on; renewal tries again after one heartbeat interval |
| Placeholder quota of 2.18; the connection closes | `RESOURCE_EXHAUSTED` | `quarantine_flood` (the daemon also knows `stream_quota`, which the control plane does not send here, 2.18) | keep the spool, retry at the backoff ceiling |

`Connect` is `UNIMPLEMENTED` behind the layer in part A, `RenewCertificate` until C-01b. The accepted version rule is that of `docs/p0/01` §10.

**Which refusals close the connection** (from B-01 on; the mechanism is in 2.13):
- Closes: every refusal of the layer (`certificate_required`, `certificate_expired`), and every refusal of the accept check, in a call or in a session (`node_disabled`, `certificate_expired`, `certificate_superseded`). Also a session that ends because of one lease of silence, although its reason is `unavailable`: a silent peer must not keep its place. From C-01b also the two cases of `unavailable` for the previous certificate after use (2.17 point 7 and the exception of rule (d)), and the `unavailable` for a `Hello` on an older connection (2.17 point 8). From D-01 also `quarantine_flood`, and a session that ends because the client does not read (`unavailable`, cause `not_reading`).
- Does not close: `not_dispatched`, `bad_request`, `rate_limited`, `token_refused`, `protocol_violation`, `upgrade_required`, `session_replaced`, `session_unsettled`, and `unavailable` for any other cause. These end the call or the stream only. The daemon opens a new connection for every attempt anyway.

With the failpoint `node.auth_layer_off`, a call without a certificate has no `NodeIdentity`. `Connect` then answers `INVALID_ARGUMENT` `protocol_violation` and opens no session; `RenewCertificate` answers `INVALID_ARGUMENT` `bad_request` and issues nothing; `FetchSecret` and `UploadArtifact` answer `not_dispatched` as in part A.

Certificates that fail TLS (other CA, expired, server-only EKU) never reach a handler (8A-23).

**A TLS alert never stops the daemon** (decided 2026-12-23; `docs/p0/04` §7.3 said the opposite and is corrected). It is a lost connection: state `connecting`, retry with backoff.
- Reason: anybody on the network path can send a plain alert before the server is authenticated, and the error text does not tell whether an alert was authenticated. Stopping on it would let a stranger switch nodes off. Only two things stop the daemon for good: its own clock against `cert.pem`, and a reason of the table above over gRPC, after `pinned_verifier` accepted the server.
- When a real alert can occur: the certificate has expired by the clock of the server but not by the clock of the daemon (on a new connection the TLS layer refuses it before our layer does); or `cert.pem` is damaged or of another CA while `ca.pem` still matches the server. If the server has a new CA (database replaced), the daemon refuses the server first and no alert is involved.
- Printed, with `; next attempt in <n> ms` after it: `the connection was lost` when the alert comes after the connect (TLS 1.3, the usual case); `cannot connect to the control plane: the connection failed` when it comes before; `cannot connect to the control plane: the server certificate was not accepted` for a server of another CA. The text of the alert is never printed.
- Cost: with such a certificate the daemon retries until its own clock passes the end of the certificate, or without end if the server has another CA, at most once per backoff wait, and `status` shows `connecting`. The person checks the clock, then runs `wb-daemon enroll --force` with a new token.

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
Errors: 403 auth.forbidden; 404 scope or node not visible (new status on this operation);
        400 workspaceId together with reenrollNodeId, or kind/organizationId different from that node

GET /api/v1/nodes?limit&cursor                      operation listNodes      Permission: node.read
x-permission-condition: filtered by membership, or the owner of a personal node
200 NodePage: { "items": NodeDto[], "nextCursor"?: string }   (absent on the last page, as the other lists)
GET /api/v1/nodes/{nodeId}                          operation getNode        Permission: node.read
x-permission-condition: or the owner of a personal node
200 NodeDto; 404 not visible (the owner of a personal node sees it without a membership; 08 section 2)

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

**The three routes of part C, as C-01a builds them** (checked against `api/nodes.rs`, `guard.rs` and `policy.rs`):
- `guard::check` is not used for them: it answers 404 to the owner of a personal node without a membership. The handler does what `create_enrollment` does: `get_node_visible` (else 404), then `scope_chain` of the stored scope, which may be `None`. `can_revoke = policy::decide(NodeRevoke, <admin flag>, roles) == Allow`. `is_owner` = the node is `personal` and `owner_user_id` is the caller.
- `activate`: `policy::decide(NodeEnrollShared, <admin flag>, None)`. `disable`: `is_owner || can_revoke`. `enable`: the same test first, then the store function decides again on the row. `activate` and `enable` lock the node row and then read the rights of the caller again (active, admin flag, roles) in the same transaction; rights that are gone give `NotPermitted`, which is 403 as well.
- Every 403 goes through `guard::append_denied_on` with the node id and `node.activated`, `node.disabled` or `node.enabled`. `metrics::WRITE_ACTIONS` already has the three names.
- `activate` reads its body after the permission. A `pubkeySha256` that is not 64 lower-case hex characters is 400 with that field.
- 409: two new constructors in `error.rs`, because the text of `conflict_changed` speaks of an account. `node_conflict()` has the code `conflict.concurrent_change`, `reenroll_required()` has `conflict.reenroll_required`.
- "Enable" of a personal node writes `NODE_AVAILABLE` in its transaction: the node is `online` again after a `NODE_UNAVAILABLE` (06 §4), as a re-enrollment does. "Enable" of a shared node gives `pending` and writes no event. Its later activation writes none either, so its event history does not show the return; the node row does.

**C5 does not change in part C.** The bodies, the statuses (200, 401, 403, 404, 409, 413, 415, 421, 500; 400 on `activate`), the permission texts and the 409 text of "Enable" are in `openapi.json` since A-01 (`change-procedure.md` entry 4, rules "Generic bodies" and "Error codes"). Mounting a route changes `planned-routes.txt` only, which is not part of the document. `routes.rs` and `openapi.rs` are therefore not edited, and in `dto.rs` only the `#[allow(dead_code)]` of `ActivateNodeRequest` goes: no doc comment, no attribute that reaches the schema. Gate: `cargo run -q -p wb-server -- openapi | diff -u crates/wb-server/openapi.json -` is empty and the freeze test is green. A difference stops the task. Once these routes are served, the rule "Generic bodies" no longer allows a change of their bodies other than an addition.

The order of checks is: visible (else 404), permitted (else 403), state (else 409). The document test bans the word `tokenSecret`, so the field is `token`. `/readyz` gains the check names `node_ca` and `node_listener`.

### 2.9 Module layout and ownership

- `crates/wb-store/src/nodes.rs`: SQL of `execution_node`, `node_capability`, `enrollment_token`, `pki_ca`. `crates/wb-store/src/events.rs`: SQL of `event_stream`, `platform_event`.
- `crates/wb-server/src/node_gateway/`: `pki.rs` (seal, CA, issue), `layer.rs`, `enroll.rs`, `admin.rs` (functions called by the HTTP handlers), `service.rs` (tonic trait), then `session.rs` and `sweeper.rs` (part B), `renew.rs` (C-01b), `ingest.rs` (part D). Only these call the writers of the two store modules (07 §4; CI-03 enforces it).
- `crates/wb-server/src/api/nodes.rs`: handlers; no SQL, no tonic.
- `crates/wb-daemon/src/`: `main.rs`, `identity.rs`, `state.rs`, `enroll.rs`, `failpoint.rs`, then `session.rs` (B), `renew.rs` (C), `spool.rs` (D).

### 2.10 SQL that matters for races

Lock order: the node lock of 2.17 (in memory), a database connection, then `enrollment_token`, `app_user`, `execution_node`, `event_stream`, audit lock last. Every "exactly one" is a conditional write whose row count decides, in the transaction that also writes the event and the audit record. All times are database time.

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

-- Accept a call or message (S = the serial, N = the not_after of the certificate of the connection).
-- 0 rows: read the row, answer 2.7. Both date checks are needed: cert_expires_at is the date of the
-- current certificate only, N covers a connection that still uses the previous one.
... WHERE id = $1 AND status <> 'disabled'
      AND cert_expires_at > now() AND $N > now()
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

-- Activate, disable and enable lock the node row first (update_node_disabled does it itself). Without
-- it, an "Enable" that commits between the two statements of a disable gives 409 and the node stays on.
-- Activate and enable then read the rights of the caller again; gone is 403.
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

The accept check is the store function `get_node_accept(node_id, serial, not_after)` in `nodes.rs`. It returns the organization id with one of: accepted, disabled, expired, previous serial after first use, other serial, unknown node (answered as other serial). An expired certificate is refused as expired before reuse is considered, as TLS does on a new connection.

rustls does not check the dates again when it resumes a session, and an open connection outlives its certificate. So the layer also checks the dates of the client certificate on each request (part A), before it marks the connection as certified.

`RenewCertificate` locks the node row with `get_node_accept(.., lock = true)` (`FOR NO KEY UPDATE`: no key column changes, so `FOR UPDATE` is not needed), then decides by the verdict, in this order:
1. `Disabled`, `Expired`, `OtherSerial`, `UnknownNode`: refuse (2.7).
2. `SupersededAfterUse` (`S = prev_cert_serial` and the current one was used): automatic disable, audit `node.cert_reuse` (8C-21). Also while the node is unsettled. The one exception is in 2.17 rule (d).
3. `Accepted`, and the node is unsettled (2.12), or this connection has no open session in the map: `session_unsettled`.
   - `Accepted`, but less than half of the calling certificate's own life has passed (server clock): `bad_request`, nothing stored.
   - `Accepted` with `S = prev_cert_serial`, and the current certificate was issued less than one heartbeat interval ago: `session_unsettled`.
4. `Accepted`: read the CSR (`bad_request`, nothing stored), issue. `Accepted` covers `S = cert_serial` and `S = prev_cert_serial` never first-used, so one statement serves both, and 8C-22 needs no case of its own:

```sql
UPDATE execution_node SET prev_cert_serial = $S, cert_serial = $new, cert_expires_at = $end,
  pubkey_sha256 = $hash, cert_first_used_at = NULL WHERE id = $1;
```

**Why step 3 has these rules** (security review of the part C design, 2026-12-23, HIGH). Without them the holder of a stolen current certificate S could take the node over and nothing would be disabled:
- Attack A: renew S to T and T to T2 without a `Hello`. S is then neither current nor previous, the real daemon gets `certificate_superseded` and exits 4, T2 connects. Now T reaches half of its life only when S has expired, or later.
- Attack B: renew with S between the renewal of the daemon to N and its first `Hello` with N, so that N is unknown. The daemon connects with N at once, so inside the interval.
- Added by the architect, agreed by the security-reviewer on 2026-12-23: "no open session" in step 3. With the other two rules alone, the holder of S can renew S again after every interval from half-life on and never send `Hello`. The real daemon, which first asks at two thirds, then mostly gets `session_unsettled` until S expires, and the last T connects. With this rule the thief needs a session of its own. That marks the session of the running daemon, whose next late heartbeat disables the node. The daemon always renews inside a session (2.11), so it costs nothing.

Where the times come from; no migration:
- Life of the calling certificate: `notBefore` and `notAfter` of the certificate itself. `issue_node` sets `notBefore` to the time of issue, without backdating. `NodeIdentity` gets `not_before`, which `read_identity` already reads (`pki.rs`). Compared with the clock of the server process, which also set it.
- Issue time of the current certificate: `cert_expires_at - gw.cert_ttl`, same clock. This holds because the life is one constant for all node certificates; whoever makes it configurable adds a column. Certificates hold whole seconds, so the interval can be up to 1 s short: nothing at 15 s, but it can be almost empty at a heartbeat of 1000 ms, so tests of this rule use 5000 ms.

The layer does not read the serial. The first check of `Connect` (`admit`, without a lock) refuses a superseded certificate in part B; from C-01b it lets `SupersededAfterUse` go on to `Hello`, and only the transaction of `Hello`, under the row lock, disables the node (ADR-0027 point 6). Any other serial is `certificate_superseded` and audited as `node.cert_refused`, windowed.

**Which calls can disable a node** (rule for C-01b): `Hello` and `RenewCertificate` with `SupersededAfterUse`, and a late message of a replaced session (2.12). Never `FetchSecret`, `UploadArtifact`, a `Connect` without `Hello`, a heartbeat or a report: these are only refused.

`GET` lists filter by membership inside the query, as the WB-003 lists do.

**Part B, statements of B-01.** `NodeIdentity` (`pki.rs`) has only `node_id` and `serial` in part A; B-01 adds `not_after`, which `read_identity` already reads.

```sql
-- get_node_accept. In a transaction that stores something: with FOR NO KEY UPDATE, first statement.
-- For FetchSecret, UploadArtifact and the first check of Connect: without the lock.
SELECT organization_id, status, cert_serial, prev_cert_serial, cert_first_used_at IS NOT NULL,
       cert_expires_at > now() AND $2 > now()
  FROM execution_node WHERE id = $1 [FOR NO KEY UPDATE];
-- Order of the decision: no row, other serial; disabled; a NULL in cert_serial or cert_expires_at, other
-- serial; expired; then the serial. A NULL never accepts.

-- Hello, after the check, in the same transaction (then first use, back online, capabilities).
UPDATE execution_node SET last_boot_id = $2, daemon_version = $3, protocol_version = $4,
  capacity_total = $5, capacity_used = $6, last_heartbeat_at = now() WHERE id = $1;
-- Heartbeat, after the check, in the same transaction (then back online).
UPDATE execution_node SET capacity_total = $2, capacity_used = $3, last_heartbeat_at = now() WHERE id = $1;

-- Capabilities, whole set.
DELETE FROM node_capability WHERE node_id = $1;
INSERT INTO node_capability (node_id, key, value, reported_at) VALUES ($1, $2, $3, now());

-- Sweeper: candidates without a lock, then one transaction per node with the "Unreachable" statement
-- above. That statement repeats the whole condition, so a heartbeat that commits first wins.
SELECT id FROM execution_node WHERE status = 'online'
   AND greatest(last_heartbeat_at, enrolled_at) < now() - $lease;
-- Gauge wb_nodes, once per tick.
SELECT status, count(*) FROM execution_node GROUP BY status;
```

- "Back online" runs on an accepted `Hello` and on an accepted heartbeat. Otherwise a session that outlives a sweep would stay `unreachable` while it is connected.
- `greatest` ignores a NULL `last_heartbeat_at`, so a personal node that never connected becomes `unreachable` one lease after its enrollment, once the grace is over. This is intended (T-4).
- `$grace_from` is `SELECT now()` of the first tick that succeeds, at the start, again after a failed tick, and again when a tick comes more than one lease after the last good tick (a laptop that slept, a database that hung). `$grace_until` is that time plus `startup_grace_ms()`.
- An event is written in the same transaction: stream number, then `insert_platform_event`, as `enroll.rs` does for `NODE_REGISTERED`. `events.rs` already has all functions.
- Re-enrollment (`node_gateway/enroll.rs`): when `update_node_reenrolled` turns an `unreachable` personal node `online`, `NODE_AVAILABLE` is written in the same transaction. The status before the update is read in that transaction; the token use has already locked the row. A shared node becomes `pending` and an `online` one stays `online`: no event.
- `certificate_superseded` is audited as `node.cert_refused` (08 §12, `certSerial` in the details), once per node and window: the answer does not depend on the record. Part B uses `note_refusal`; from C-01b it is `record_refusal` with its error logged (`audit_failed`), so a write that fails or is cut by the time limit gives the slot back and the next refusal is recorded. The organization is that of the row, or none for an unknown node. `disabled` and `expired` are logged only.
- No handler holds one database connection while it waits for a second. A refusal drops its transaction and its connection before it writes the audit record, as `enroll.rs` does.
- `capacity_total` is `Capacity.max_workers` and `capacity_used` is `Capacity.running_workers`. Values above the range of `integer` are stored as its maximum. A heartbeat without `capacity` keeps both columns and only moves the time. The other fields of `Capacity` are not stored in M2.

### 2.11 Files of the daemon

Data directory: `--data-dir`, else `WB_DAEMON_DATA_DIR`, else the defaults of `docs/p0/01` §9.2. Directories 0700, files 0600, written as a temporary file in the same directory, `fsync`, rename, `fsync` of the directory. `run` holds an exclusive lock on `<data>/lock`; a second `run` on the same directory exits 1.

Checks at the start of `enroll` and `run`: the effective user is not root; the data directory, `identity/` and `identity.new/` are real directories (no symlink), owned by the effective user, with no group or other access. Else exit 1, naming the path. Files are created with exclusive create at mode 0600, never opened if they exist. The token `url` passes the rules of `WB_NODE_GATEWAY_URL` (2.1) and has no quote, backslash or control character before it reaches `node.toml`. `node_id` is parsed as a UUID, from the answer and from the file, before it is used in a path.

- `identity/key.pem` (PKCS#8), `cert.pem`, `ca.pem`.
- `identity/node.toml`, exactly two lines, values are a UUID and a URL so no escaping is needed: `node_id = "<uuid>"` and `control_plane_url = "<url>"`. Written last: its presence means "enrolled".
- Renewal writes key and certificate together into `identity.new/` and swaps by rename, so a crash leaves one complete pair. At start a complete `identity.new/` wins if `identity/` is missing.
- As built in A-05 and accepted: `enroll --force` moves the old set to `identity.old/` during the swap and removes it at the end; the start checks cover `identity.old/` too and remove a leftover. A successful `enroll` removes `state.json`. A bad URL inside a token is a bad token (usage error, exit 2, no connection). On Linux the default directory is `$XDG_STATE_HOME/wb-daemon`, else `$HOME/.local/state/wb-daemon`, else (neither variable holds an absolute path) `/var/lib/wb-daemon`, which the operator creates for the daemon's user because root is refused. A hostname that is empty or not UTF-8 is sent as `unknown`.
- **Two locks.** `lock` is held by `run` for its whole life and means "one daemon". `enroll.lock` guards every read-then-write of the identity directories: `enroll`, the crash recovery at start, and renewal. `enroll` never takes `lock`, so `enroll --force` beside a running daemon stays possible. A process that needs both takes `lock` first.
- **Renewal under `enroll.lock`** (C-02). Take it without waiting, before the key is made and before `RenewCertificate` is called, and hold it to the end of the swap. If it is busy or cannot be read, print one fixed line, skip and try at the next check. After taking it, read `identity/` again: when its certificate is not the one this process loaded, do not renew (else the renewal of the old node would overwrite the new identity); log it and exit 1 with "identity changed, start again" (`Failure::Failed`; `Failure::IdentityChanged` is exit 4 and stays for the refusal of the server).
- **Renewal in the daemon, step by step** (C-02; `docs/p0/04` §6):
  1. Only during a session, after `Welcome`, on the `Channel` of that session (`Node::open` returns it too). Heartbeats go on while the call runs.
  2. When: `Loaded` gets `not_before` (`state.rs`). Due when the local clock is past `not_before + 2/3 * (not_after - not_before)`; the server sets `not_before` to the time of issue. The first check is right after the first `Welcome` of the process, then once an hour, or every second when the life of the certificate is under one hour. The timer belongs to the process, and a reconnect does not reset it: a daemon whose clock is days ahead asks once an hour, and the server answers `bad_request` until half of the life has passed on its own clock (2.10). Accepted limit: the timer can stand still while the machine sleeps, so a laptop that wakes in the last hour of its certificate may have to enroll again.
  3. Take `enroll.lock` as above, check the identity, make a P-256 key and the CSR (the code of `enroll.rs`, shared), call `RenewCertificate` with a limit of 30 s.
  4. Accept the answer only if the certificate is for the new key, as `enroll.rs` does, and it is signed by the stored CA (`ca.pem`) and ends later than the certificate in use. It must also have `clientAuth`, the node id of this node in its URI name, and a `not_before` that is not after the end of the certificate in use. Every line printed is a fixed text: no status message, no field of the answer. The signature check is `verify_signature(Some(<public key of the CA>))` of `x509-parser`, which needs its feature `verify`; `wb-daemon` gets it today only when it is built together with `wb-server`, so its own `Cargo.toml` names it (`ring` is already in the tree). The response has no CA field. `ca.pem` and `node.toml` are written again with the content that was read; a renewal never changes the CA or the node id.
  5. `identity::store`, release the lock. Then drop the stream and the channel, read nothing more from them, and connect at once, without a backoff wait, with the new certificate and the same boot id. From here on the old certificate is not used again, also when this connect fails. The server can still answer `unavailable` on the old stream (2.17 point 7); nobody reads it, so it causes no wait and no change of state. For this the renewal is a branch of the session loop, not a task of its own: when `store` has returned, the session ends with "connect again at once", whatever the old stream holds. If the old stream ends first, while the call still runs, the call is dropped with the session and the normal backoff follows with S; N was never used, so that is the case of 8C-22.
  6. `state.json` holds the hash of the key in use, so it is written again after the swap although `state` is unchanged (`Report` forgets what it wrote). Else `status` would ignore the file and show `connecting`.
  - Refusals of the call: `node_disabled` exits 3, `certificate_expired` and `certificate_superseded` exit 4, as on the stream. `session_unsettled`, `unavailable`, a timeout or a lost call: again after one heartbeat interval, or at the next session. `bad_request`, a bad answer or a failed `store`: one line on stderr, the session goes on, again at the next check of step 2 (hourly, or every second for a short life). `bad_request` is never fatal here: it also means "too early" (2.10).
- **A swap that is interrupted** (`identity::store` and `recover` as built; nothing new is needed). In every case the server has issued N and N was never used, so S is still accepted:
  - before `identity/` is moved away: the daemon starts with S and renews again (8C-22). `identity.new/` stays as a closed leftover until the next `store`, which removes it.
  - after `identity/` was moved to `identity.old/` and before the second rename: `recover` completes the swap, the daemon starts with N.
  - after both renames: the daemon starts with N; `recover` removes `identity.old/`.
  - `store` returns an error in a running daemon: it goes on with S. If the disk already holds N, the next check finds another certificate than the one in use and exits 1 with "identity changed, start again"; the restart uses N.
  - The daemon uses N only after `store` has returned, so after the `fsync`. It can therefore never come back to S after N was used, which would be `node.cert_reuse`. Only a restored backup can do that (ADR-0027, consequences).
- Not built in part C: the report `degraded` / `cert_expiring` of `docs/p0/04` §6. No criterion names it and the server does not store `health` in M2. It comes with the ticket that reads `health`.
- `state.json` also holds `pubkeySha256` of the key in use. `status` and the next start ignore the file when it is not the hash of the current key, so a daemon that still runs with a replaced identity cannot mark the new one as disabled.
- `state.json`: `{"state": "connected"|"connecting"|"pending"|"disabled"|"upgrade_required"|"reenroll_required", "heartbeatIntervalMs": n, "reconnectBackoffMaxMs": n, "updatedAt": "..."}`. It serves `status` and the next start. A missing or bad file means defaults. It never blocks a start (T-22).
- As built in part A: `state.rs` reads `state` only, ignores `pubkeySha256`, and nothing writes the file. B-02 adds the writer and the check of `pubkeySha256`; a file without that field is ignored.

**`run` (B-02), in this order:**
1. The start checks (root first). They also finish an interrupted swap under `enroll.lock`, and release that lock again; if it is busy, they skip this. Then `lock`: if it is busy, `run` tries again for a short time, because `status` holds it for a moment when it tests it. Still busy: exit 1, `another wb-daemon runs on this data directory`.
2. Take `enroll.lock` without waiting; busy: exit 1, `an enroll or a renewal is running on this data directory, try again` (`enroll` itself prints the same). Finish an interrupted swap, read the identity, release the lock. None: exit 1, `not enrolled: run wb-daemon enroll first`, and no connection.
3. Before every attempt, compare the end of `cert.pem` with the local clock. Expired: state `reenroll_required`, exit 4, no connection.
4. Connect, `Hello`, session (2.12). Every attempt is a new connection.
5. SIGTERM or SIGINT ends the stream, writes the state `connecting`, exit 0.

As built in B-02 and accepted by the architect (2026-12-23):
- The recovery in step 1 runs before `lock` is taken. This does not break "take `lock` first" of the two locks: that rule is for a process that holds both at once, and here `enroll.lock` is released before `lock` is tried.
- A new `run` writes `connecting` over any stored state, also `disabled`: it always connects and the server decides (T-22). `status` shows `disabled` again after the refusal.
- Limits: 10 s for the connection, then 30 s for the call and `Welcome` together.
- At a stop the daemon ends its side of the stream and waits up to 2 s for the server to end the other side.

Decided after the code review of B-02 and B-03 (the code-reviewer accepts both after fixes, reported by the EM):
- `status` prints one more line (EM decision): `process: running`, `process: not running` or `process: unknown` (the test failed). It comes from a test of `lock`, released at once, because `state.json` keeps `connected` after a kill or a power cut. `status` still creates no file: without a `lock` file the answer is `not running`.
- Exit 4 prints `identity changed, start again` when the hash of the stored key is no longer that of the key in use (an `enroll --force` ran beside the daemon); otherwise the text that asks for a new enrollment. The exit code is 4 in both cases. The renewal check of C-02 uses the same text with exit 1.
- As built: before exit 4 the daemon waits up to 5 s for `enroll.lock` and then reads the hash of the stored key, because the server can refuse the old certificate before `enroll --force` has stored the new identity. A SIGTERM in this wait takes effect only as the process exits with 4.

Exit codes: 0 stopped by a signal, 1 failed, 2 usage, 3 `node_disabled`, 4 `reenroll_required`. Part A has only 0, 1 and 2, so `Failure` gets two variants. The state is written when it changes, not at each heartbeat. A state file that cannot be written is one warning on stderr, not a stop.

CLI: `enroll [--token-file <f>] [--force] [--data-dir <d>]`, `run [--data-dir <d>]` (`[--launchd]` since WB-009 A-01), `status [--data-dir <d>]`. Any positional argument to `enroll` is a usage error (exit 2) that does not echo it. `status` prints `key: value` lines: `node_id`, `control_plane_url`, `pubkey_sha256` (from the current key), `cert_not_after` (read from `cert.pem` with `x509-parser`; it is not copied into `node.toml`), `state`. An expired certificate prints `state: reenroll_required` whatever the file says. Logs go to stderr and never hold a token, key or CSR.

### 2.12 Session rules (part B and C)

**Order on the `Connect` stream in part B:**

| Step | Server | Daemon |
|---|---|---|
| 1 | layer: certificate and dates | opens a connection, calls `Connect` with the `Hello` already in the request stream |
| 2 | in this order: take the one-`Connect` flag of the connection, the budget of the node and serial, a place of the accept check (2.13), then `get_node_accept` without a lock; give the place back. A refusal is the status of the call | |
| 3 | answers the call at once, before it reads `Hello`, so no client can wait on both sides. Later refusals are the last item of the stream | handles a refusal of the call and of the stream in the same way |
| 4 | reads the first message. Anything but `Hello` is `protocol_violation` | |
| 5 | checks without the database. `upgrade_required`: `protocol_version` other than 1, or a version outside the rule of 01 §10. `protocol_violation`: `binary_version` not three numbers or over 32 bytes, `boot_id` not a UUID, `capacity` absent, a capability rule broken | |
| 6 | one transaction: accept check with the lock, `Hello` update, first use, back online with its event, capabilities; commit | |
| 7 | puts the session in the map; an older session of the node ends with `session_replaced` | |
| 8 | sends `Welcome` | writes state `connected` with the two values; resets the backoff at the first heartbeat tick after it |
| 9 | per message: type and content checked, budget, then one transaction with the accept check, then the next message is read | first heartbeat one interval after `Welcome`, then every interval |

- `Welcome` in part B: new `session_id`, `accepted_protocol_version` 1, no `acks`, the timings and `max_in_flight_events` of 2.1, database time.
- The daemon does not learn from `Welcome` whether a node is `pending`: the message has no such field. It writes `connected` in both cases; `pending` in `state.json` stays unused until a contract carries it. The nodes page shows the real status.
- `EventBatch` and `CommandReceipt` are `protocol_violation` until D-01 and M4. `Hello.running` and `spool_streams` are not read in part B. The check of 06 §5 that a boot id is not a foreign stream or worker comes with D-01, when such rows can exist. From D-01 on, `EventBatch` and `spool_streams` follow 2.18; `CommandReceipt` waits for M4. The log lines below get the reason `quarantine_flood` and the cause `not_reading`.
- **A decoded message does not live across an `await`.** The code that receives it checks it, copies what it needs into its own small values and drops it, all before the first `await`. A small message can be large in memory (an empty event is 2 bytes on the wire and several hundred decoded), so at most one such message exists per runtime thread.
- **Size of a capability report.** The limits of 8B-15 (64 entries, key 128 bytes, value 4 KiB) hold for each entry, and the whole message, `Hello` or `CapabilityReport`, must also fit in the 64 KiB of 2.13. So 64 entries of 4 KiB are not possible together; the daemon of M2 sends three short ones. An entry limit is found by our check, the message cap by `tonic` before our code sees the message (`OUT_OF_RANGE` on the request stream). The server answers both, and a message that does not decode, with `INVALID_ARGUMENT` `protocol_violation`, never with the text of `tonic`. In both cases nothing is stored. 8B-15 is unchanged: each of its three cases fits in 64 KiB.
- **Drop guards.** The map entry, the gauge and the address place are each owned by a value that gives them back in `Drop`, held by the session or the connection. So they are given back also when the client cancels, a task panics, or the global cap refuses a connection that already took its address place.
- Messages of a session are handled one at a time, so a session uses at most one database connection and a flood waits in the HTTP/2 window.
- Capability rules, besides the three limits below: the key is not empty and holds only `a-z`, `0-9`, `.`, `_`, `-` and `/`; no key twice; the value is present, its size is that of its JSON text, and it holds no NUL character (`jsonb` refuses it). A NaN or an infinity makes `serde_json::to_value` fail, which is a breach too, never a stored `null`. A breach is `protocol_violation` before any write, never a database error.
- The daemon reports three capabilities, each a JSON string: `host/os`, `host/arch`, `daemon/version`. OS and architecture in the node row come from `Enroll`; the version comes from `Hello`.
- The stop signal of the server ends every session with `unavailable`; otherwise an open stream would hold the drain of 30 s. A database error ends the session with `unavailable`.
- The session leaves the map only if the entry is still its own (compare the session id).
- Known gap until C-01: two running copies of one identity replace each other and are not detected. The wait of `session_replaced` (2.7) keeps this slow, and `node_session_replaced` shows it. Accepted by the security-reviewer and the EM on 2026-12-23 with two conditions: no release and no hosted use before part C is accepted, and M4 needs C-01 (ADR-0027, note).

Log lines, JSON as the others, no certificate, key, or text of the peer: `node_session_started` (info: `node_id`, `session_id`, `daemon_version`), `node_session_ended` (info: `node_id`, `session_id`, `reason` = `closed`, `silent`, `server_stopping`, `session_replaced`, `protocol_violation`, `upgrade_required`, `node_disabled`, `certificate_expired`, `certificate_superseded` or `unavailable`), `node_session_refused` (warn, once per node and 60 s: `node_id`, `reason`; for an `unavailable` also `cause` = `budget`, `busy` or `database`, from C-01b also `time_limit`, `superseded` and `older_connection`; the last is written outside the window, 2.17 point 8), `node_session_replaced` (warn, once per node and 60 s, only when the new session has another boot id: `node_id`, both session ids; one line after a restart of the daemon is normal, a repeated one is not), `node_available` and `node_unreachable` (info and warn: `node_id`), `node_sweep_failed` (error, database error text), `node_connection_refused` (warn, once per 60 s and limit: `limit` = `all` or `address`, address). The daemon writes plain lines to stderr, without `tracing`.

Metrics: gauge `wb_grpc_streams_active` (sessions after `Welcome`; lowered by a drop guard), gauge `wb_nodes{status}` with the four statuses always present, set by the sweeper. After a failed tick the last values stay. `wb_node_heartbeat_age_seconds{node_id}` of 09 is not built in M2: no criterion needs it, and the nodes page shows the last heartbeat.

**Rules:**
- First message is `Hello`; answer `Welcome` with the values of 2.1. Then heartbeats every `heartbeatIntervalMs`. Each heartbeat runs the accept check of 2.10, so a disabled node loses its stream within one heartbeat even if the in-process signal is missed.
- `CapabilityReport` and the capabilities of `Hello` replace the whole set in one transaction (delete, insert). At M2 the daemon reports only OS, architecture and version, no isolation profile and no adapter (8B-03).
- A `pending` node connects, reports and stays `pending`. The sweeper reads only `online` rows, so `pending` is never `unreachable` (T-4).
- The sweeper ticks once per heartbeat interval, one transaction per node. It runs from the start (05 §10 step 4), but until `$grace_until` it skips a node that has not sent a heartbeat since `$grace_from` (ADR-0018 point 2). `$grace_from` is the start, or the moment the database came back after a failed tick, or a tick that comes more than one lease after the last good one; `$grace_until` is `startup_grace` later. ponytail: grace is per process; P0 runs one control plane.
- Sessions live in one in-process map by node id: one session in part B, all open sessions of the node from C-01b. `disable` signals them after commit (2.17).
- A new `Hello` with the same boot id closes the old session at once (`session_replaced`). With another boot id, ADR-0027 applies: the old session is kept for three heartbeat intervals but its messages are not processed. A message read later than one interval after the new `Hello` disables the node (`node.duplicate_session`). Messages inside the first interval are dropped: they can be data a killed daemon left in the socket (8C-24). Both deadlines are fixed when a session is first replaced; later `Hello`s do not move them. The duplicate check runs before the serial check. While a replaced session is open the node is unsettled and gets no renewal; M4 adds no dispatch and no `FetchSecret`. The details are in 2.17.
- Every message, also `EventBatch`, runs the accept check of 2.10 in the transaction that stores its effect.
- Capabilities: at most 64 per report, key at most 128 bytes, value at most 4 KiB. More is `protocol_violation`, and the stored set stays.
- HTTP/2 keepalive on both sides: every 60 s (ADR-0002), timeout 20 s. The silent-relay case of 8B-09 shortens the daemon side with `WB_TEST_KEEPALIVE_MS`. The server also closes a session with no message for one lease; the clock starts when the stream opens, so it also ends a stream that never sends `Hello`.
- Backoff: random in `[0, min(ceiling, 2^n s)]`, the ceiling from the last `Welcome` (also from `state.json` at the start, 60 s without one), reset at the first heartbeat tick after `Welcome`, not at `Welcome` itself: a faulty server that sends `Welcome` and ends the stream each time would otherwise get about two attempts per second. `upgrade_required` and `session_replaced` wait the whole ceiling. The daemon takes the heartbeat interval (1000 to 60000) and the ceiling (1000 to 300000) from `Welcome` or `state.json` only within the ranges of 2.1; a value outside is replaced by its default (15000, 60000), each on its own.
- `max_workers` is reported from one constant (1) until M3 reads `daemon.toml`; no `daemon.toml` is read at M2.

### 2.13 Audit actions

Rules of 08 §12 apply. No token, key or CSR in `details`. The table is in 08 §12 ("Hành động của node ở M2").

`node.token_created`, `node.enrolled`, `node.reenrolled`, `node.activated`, `node.disabled`, `node.enabled`, `node.cert_renewed`, `node.cert_reuse`, `node.duplicate_session`; refusals `node.enroll_refused`, `node.enroll_throttled`, `node.cert_refused`, `node.quarantine_flood`, `secret.denied`, `event.quarantined`, `event.integrity` (reason `event_id_mismatch`), `event.stream_owner` (reason `boot_id_taken` for a refused `Hello`). Refusals write the first of each 60 s window per (address or node, action), with the window type of WB-003; the rest is counted in metrics.

An automatic disable writes one record, `node.cert_reuse` or `node.duplicate_session` (actor `node`, outcome `success`, `certSerial` of the caller), and the event `NODE_UNAVAILABLE` `disabled`. It writes no `node.disabled`, which is the record of the route, and no `node.cert_refused`. It is never windowed: the row can change only once.

`Enroll` limit: 10 per minute per address (/64 for IPv6), checked before the token (8A-20). Reuse `Throttle::new(u32::MAX, 10)` with a constant key. Known limit: daemons behind one NAT or edge proxy share the limit. The counter `wb_node_enroll_throttled_total` shows it.

Limits of the node listener: TLS handshake 10 s; 256 open connections, more are closed at accept and counted in `wb_node_connections_refused_total`; a connection is closed when no request with a valid node certificate has arrived within 30 s, also when the TLS client has a certificate; request body at most 16 KiB for every unary RPC (`Enroll`, `RenewCertificate`, `FetchSecret`; limited body in the layer), message at most 4 MiB for the streaming ones (`Connect`, `UploadArtifact`) in part A, 64 KiB from B-01 on.

From B-01 on:
- At most `WB_NODE_CONNECTIONS_PER_ADDRESS` open connections per address (2.1; the key is that of `address_key`, /64 for IPv6), under the global 256; more are closed at accept and counted in the same counter. A refused connection takes no global place. The place of an address is given back when the `NodeStream` is dropped, on every path, and the entry of an address with no connection is removed.
- One `Connect` per connection, for its whole life. The flag is taken before the accept check and never given back, also when the call is refused or the stream has ended. A second call is `protocol_violation`; the first goes on. The daemon opens a new connection for every attempt, so it never meets this.
- **Message cap: 64 KiB** (`MAX_STREAM_MESSAGE`). `tonic` has one value for the whole service, so it also holds for `UploadArtifact`, which reads nothing before M4. Part D sets it to 65,544, so that one event of 64 KiB fits in its wrappers, and does not raise it further (2.18). Whoever does must first count the events in the encoded bytes, before they are decoded. The gRPC clients of the daemon also accept messages of at most 64 KiB; a later part that needs more raises it there.
- **Budget per node and certificate serial: `2 * ceil(60000 / WB_HEARTBEAT_MS) + 20` per minute**, which is 28 at the default, 140 in the test harness (1000 ms) and 22 at 60000 ms. In memory, keyed by node id and serial of the certificate of the connection, so that the holder of a copied, superseded certificate cannot use up the budget of the real node. A fixed window of one minute from the first count; an entry whose window is over is removed when a new one is added. `Connect`, every message of a stream, `FetchSecret` and `UploadArtifact` count one each, before any database access. Over the budget: `unavailable`, and an open session ends. ponytail: a fixed window allows twice the budget across its border.
  - **From C-01b on** (security review, 2026-12-23): calls and `Hello` count per node, certificate serial and client address (`address_key`). The worst case holds per serial, address and minute. By address, so that a thief elsewhere cannot keep the daemon out and so escape the `Hello` that disables the node. Messages after an accepted `Hello` count in a budget of that session, same size and same window (from D-01 on all but `EventBatch`, 2.18). A late message of a marked session is judged even over the budget. A marked session therefore never ends because of its budget; the messages it drops touch no database, and the first late one ends it. Reason: otherwise the holder of a copy of S uses up the shared budget and the real daemon never sends the late message that disables the node.
  - Size of the map: one entry per (node, serial, address) that made a counted call in its current window. A new entry needs a TLS handshake with an unexpired certificate of our CA from that address, so there are at most as many entries as such handshakes in about the last minute. There is no fixed cap: a cap would let one certificate holder with many addresses (IPv6 /64s) lock out other nodes. An entry is about 200 bytes; at 1,000 handshakes per second that is 60,000 entries, about 12 MB (calculated, not measured). Entries whose window is over are removed when a new one is added, but the map is scanned at most once per second, so that many entries do not make each insert slow; an entry thus stays at most until the first insert after 61 s.
  - Worst case for one serial, address and minute. A session costs 2 counts (`Connect`, `Hello`), so at most 14 sessions, each with 28 messages: 14 `Connect`, 14 `Hello` and 392 messages, 420 in all, against 28 in part B. At 1000 ms: 70 sessions of 140, 9,940. At 60000 ms: 11 sessions of 22, 264. Twice that across a window border, and twice again while two serials are accepted (S and an unused N). This partly reopens the finding of part B, with a bound: sessions are still limited per node, serial and address, the first checks share 4 places whatever the number of addresses, only the newest session of a node does database work, one message at a time, so one node uses at most one connection of the pool for it. Audit records do not grow: refusals stay windowed per node and action, and a disable happens once.
  - A normal reconnect does not meet it. A restart of the server empties it, and one attempt costs 2 (`Connect`, `Hello`) beside 4 heartbeats per minute. If the database is down, the backoff gives about 8 attempts in the first minute (average waits 0.5, 1, 2, 4, 8, 16, 30 s), so about 20 of 28. A daemon that does exceed it goes on with its backoff and gets in with the next window.
  - Unknown paths touch no database and do not count. `RenewCertificate` counts one from C-01b on; until then it touches no database.
- **When a connection counts as certified** (from C-01b): when `admit` or `RenewCertificate` has seen the verdict `Accepted`, no longer when the layer has read a certificate. A connection that only calls unknown paths, or whose node is disabled or superseded, therefore ends after 30 s.
- **Places of the accept check: 4**, one semaphore for `FetchSecret`, `UploadArtifact`, the first check of `Connect` and, from C-01b, the whole work of `RenewCertificate`; held for the check and, for `FetchSecret`, its audit record. Taken without waiting; none free: `unavailable`. The pool has 16 connections, so these calls can never use up the pool. When many daemons return at once after a restart, some are refused and come back with their backoff.
- A connection with a cause that closes (2.7) ends 1 s after the first such cause, so the answer still reaches the client. Mechanism: a `Notify` in `NodeConnInfo`, and in `NodeStream` one boxed future "notified, then sleep 1 s" that `poll_read` and `poll_write` poll beside the deadline. An idle connection always has a pending read, so it wakes. Calls inside that second are checked and refused like any other.

### 2.14 Spool (part D)

Structure as `docs/p0/04` §10. Bytes:

Corrected 2026-12-23 against the code of parts A to C. The messages between daemon and server are in 2.18.

- Directory `spool/<stream_id>/` (0700), segments `<first_seq, 20 digits>.seg` (0600), at most 16 MiB. `spool/` is made at the first append, so a daemon without events has none (every real daemon of M2).
- Record: `len` u32 little-endian, `crc` u32 little-endian, `len` bytes of protobuf `PlatformEvent`. `crc` is CRC-32 (IEEE) over the 4 `len` bytes then the payload. `len` above 65536 is corrupt. No CRC crate is in `Cargo.lock`; the CRC is a bitwise loop of a few lines in `spool.rs`, without a table, checked against the known value of `123456789` (`cbf43926`).
- **No `meta` file for a daemon stream.** Its kind is known, its number of the last event is needed only by the process that writes it, and a new process has a new stream. The acknowledged number lives in memory. After a restart it is the first number of the oldest segment minus 1: a segment is deleted only when all of it is acknowledged. The cost is that at most one segment per stream is sent again and answered as a duplicate; a damaged stream is sent again from its oldest segment at every start. Worker streams need `meta` (`workerId`, `finalWorkerSeq`) and get it in M3; a directory without `meta` is then a daemon stream.
- Append: write all records of the call, with one `fsync` per segment touched (of the directory too for a new segment); only then can they be sent. If a write or `fsync` fails, the file is cut back to its old length and the caller gets the error; after a cut-back that removes a new segment, the directory is synced. If the cut or that sync fails, the own stream takes no more events in this process. The timer of 50 ms or 64 events comes with the first live source (M3).
- Open reads only the last segment of each stream; the others are checked while they are sent. A record that reaches past the end of the last segment, or a rest that is all zero, is cut off. Any other bad record (CRC, `len`, a record that does not decode, another stream id or number than expected, a missing segment), and an ack above the last readable number of any stream (2.18), is **damage**: nothing is cut, the records before it are sent, the directory stays, health is `degraded`, one fixed line is printed per start. From the moment damage is found, no segment of that stream is deleted.
- Junk after the last record of an older segment is found only when the segment would be deleted. The later records are still sent; that segment and all later ones stay.
- Damage has no reason word in `docs/p0/04` §7.2, so `degraded` is sent without a reason (with `spool_high` when that holds too). If a word is needed, `spool_damaged` in 04 and in the closed list of `wb-domain` is a later change (C3, additive).
- A segment is deleted as soon as the acknowledgement covers its last record, oldest first, after it was read again and found intact. When none is left, the directory of an old boot is removed; the own stream starts a new segment at its next append. An empty directory of an old boot is removed at the start.
- Cap 1 GiB, counted as the size of all segments. Above 80 percent: `degraded`, `spool_high`, `max_workers` 0, in `Hello` and `Heartbeat`; `spool_used_percent` is set. At 100 percent an append fails; nothing is dropped.
- `spool/node_id` (written with `identity::write_file`) names the node the streams belong to. When it differs from `node.toml` at the start of `run` (an ordinary token with `--force`), `run` renames `spool/` to `spool-<old node id>/` while it holds `lock`, and prints one line. `enroll` does not touch the spool: a daemon can still be writing it. If the target exists, or stream directories exist without a readable `node_id`, `run` exits 1 and changes nothing. `spool/node_id` is valid only as a UUID, otherwise exit 1; it is never used in a path before that check. It is written before the first stream directory. The rename target is checked without following links.
- A segment is opened without following links and without blocking; one that is not a regular file of this user with mode 0600 is damage. A segment name is 20 digits and `.seg` with a number from 1 to 2^62; every other name is a foreign file. Only segments are deleted, and a directory is removed only when empty, never recursively. A foreign file therefore keeps its directory; without segments it is not declared.
- The data directory must be on a local disk.
- A name in `spool/` that is not a UUID is left alone. `spool/` or a stream directory that is a link, belongs to another user or is open to others: `spool/` stops the start as `identity/` does (`start_checks`); a stream directory is treated as damage.

Test hook: `WB_TEST_EMIT_EVENTS=<n>[:<payload bytes>]` appends `n` `EXECUTION_FAILED` events with the node id of this node, invented organization, workspace, project, run, task and execution ids and fence 1 to the own stream, before the first connection. `correlationId` is the invented run id, else the server answers `invalid` and not `not_dispatched`. The payload bytes are the length of `error.message`. It then prints `<n> test events are in the spool`. If they do not fit, `run` exits 1. `WB_TEST_SPOOL_CAP_BYTES` replaces the 1 GiB.

A rewind changes no file of the spool: the stream is only held (2.18).

Residuals (reviews of D-02, 2026-12-23):
- A damaged `len` near the end of the last segment counts as torn, and good records behind it (under 64 KiB) go with it.
- A slow start with many large streams does not react to SIGTERM. It goes to the M3 item that moves the disk work off the thread.

Left out on purpose: `meta`, the 50 ms timer, the 16 MiB kept for the daemon stream and the back pressure on workers (all M3), more than one batch in flight, `Welcome.acks`.

### 2.15 Test harness

- `support/server.rs`: `serve_env` adds a generated master key file, `WB_NODE_GATEWAY_URL=https://127.0.0.1:<port>`, `WB_GRPC_ADDR` with a second free port, and the timings heartbeat 1000, lease 3, backoff 4000. `Server` gains `node_port()`.
- `support/daemon.rs`: `Daemon::{enroll, status, data_dir, ...}` as built in part A; binary `WB_DAEMON_BIN`, else `target/wb-acceptance/debug/wb-daemon`. B-03 adds `run` (a child process, with extra variables for the switches of 2.2; stderr is kept for `assert_clean_logs`), `kill` (SIGKILL) and `wait` (exit code). No criterion needs SIGTERM; a test that wants it runs `kill -TERM <pid>`, without a new dependency.
- Marker of a run as root, printed by `t8a35_...` and `t8b13_...` after their checks passed, exactly: `RAN AS ROOT: 8A-35` and `RAN AS ROOT: 8B-13`. B-04 looks for these lines only.
- `support/relay.rs` (new in B-03): TCP relay with `cut`, `silence`, `half_close(direction)`, `restore`. It counts the connections and the time of each. The gateway URL of the token must name the relay's port on 127.0.0.1.
- Part C: `Session::open` of `node_client.rs` already sends any `Hello`, so a test chooses the boot id. C-03 adds `renew(channel, csr_der)`, which returns the certificate or the status, on a channel where the test holds an open session (2.10 step 3), and a `ClientId` made from the answer and its key. `Daemon::run` takes `("WB_FAILPOINTS", "daemon.renew_discard")` as any other variable. Tests of time rules use a heartbeat of 5000 ms, so that one interval is far above the delays of a slow runner; the budget is then 44 per minute.
- Part D: the helpers and the fake `Connect` are listed under D-03. A test of the spool waits for a line of the daemon (2.18), not for rows of the server.
- `support/node_client.rs`: a tonic client with a chosen identity; certificates from any CA with `rcgen`. B-03 adds a `Connect` session helper that sends any message and reads the answers and the final status, and a TLS client that finishes the handshake and then sends nothing.
- Test names `t8aNN_`, `t8bNN_`, `t8cNN_`, `t8dNN_`; e2e titles start with the id.
- `scripts/check.sh` builds both failpoints binaries into `target/wb-acceptance` and expects ids only for accepted or running parts.

### 2.16 Web

- Route `/nodes`, header link "Nodes", title and one `h1` "Nodes". Data from `GET /nodes`, organization names from the existing lookup, `isInstallationAdmin` from the session data. The owner of a personal node may have no membership, so the lookup may not know its organization: show the organization id then, not an error.
- Refresh every 10 s while the document is visible, with every loaded page; it stops 5 minutes after the last pointer or key input and resumes on input. A failed refresh keeps the rows and shows an alert. Limit (code review of E-01, 2026-12-24): the list is in order of creation, so with more than 50 visible nodes a new one is behind "Load more". Newest first needs a change of the server; not in this ticket.
- The token lives only in the state of the dialog. It is not put in the query cache, the URL, storage or a log. It is dropped on close, on unmount and on session end.
- Command shown: `wb-daemon enroll`, then "paste the token when asked".
- Names: a helper escapes bidirectional and control characters as `\u{XXXX}`. React escapes markup.
- Actions update from the returned `NodeDto`, then invalidate the list. A dialog holds the hash it showed and compares it with each refresh (8E-35).

### 2.17 Part C: disabling, duplicates and renewal on the server

Written 2026-12-23 against the code of parts A and B. "C-01" elsewhere in this file means C-01a and C-01b together; where a rule needs the node channel it is C-01b.

**Interface between the tasks.** C-01a owns the store functions; C-01b and nobody else calls them from the channel.

```rust
// wb-store/src/nodes.rs (C-01a). All take the row lock by their UPDATE.
pub async fn update_node_activated(tx: &Tx<'_>, node_id: Uuid, actor: Uuid, pubkey_sha256: &str)
    -> Result<Option<NodeRow>, StoreError>;                       // None: 409
pub enum DisableOutcome {
    Disabled { node: Box<NodeRow>, at: OffsetDateTime },          // writes the event and the audit record
    TakenOver(Box<NodeRow>),                                      // T-15: audit record, no event
    NotChanged,                                                   // 409
}
/// actor None: automatic, `disabled_by` stays NULL; `can_revoke` is then false.
pub async fn update_node_disabled(tx: &Tx<'_>, node_id: Uuid, actor: Option<Uuid>, can_revoke: bool)
    -> Result<DisableOutcome, StoreError>;
/// `NodeAccept` gets three fields, all `None` or false for an unknown node:
///   cert_expires_at: Option<OffsetDateTime>, last_boot_id: Option<Uuid>,
///   previous: bool   // the calling serial is `prev_cert_serial`
pub struct RenewedCert<'a> { pub serial: &'a str, pub expires_at: OffsetDateTime, pub pubkey_sha256: &'a str }
/// `used`: the serial of the calling certificate. Only after `get_node_accept(.., true)` said Accepted.
pub async fn update_node_renewed(tx: &Tx<'_>, node_id: Uuid, used: &str, new: &RenewedCert<'_>)
    -> Result<(), StoreError>;

// wb-server/src/node_gateway/admin.rs (C-01a). Each is one transaction with its audit record, and with
// an event where 2.8 names one: `activate` writes none, nor does `enable` of a shared node or a T-15
// take-over. `activate` and `enable` read the rights of the caller again after the row lock.
pub enum ActivateOutcome { Activated(Box<NodeRow>), Conflict /* 409 */, NotPermitted /* 403 */ }
pub async fn activate(gw: &Gateway, caller: &Caller, node_id: Uuid, pubkey_sha256: &str) -> Result<ActivateOutcome, StoreError>;
pub async fn disable(gw: Arc<Gateway>, caller: Caller, node_id: Uuid, can_revoke: bool) -> Result<Option<NodeRow>, StoreError>;
pub async fn enable(gw: &Gateway, caller: &Caller, node_id: Uuid) -> Result<EnableOutcome, StoreError>;

// wb-server/src/node_gateway/session.rs (C-01b). Starts a task and returns at once.
pub(super) fn recheck(self: &Arc<Gateway>, node_id: Uuid);
```

C-01a merges without `recheck`: until then a disabled node loses its stream at its next message (the accept check of B-01). C-01b adds the one call in `admin::disable`. The daemon (C-02) depends only on the statuses of 2.7 and the proto, and tests against its own fake server.

**The node lock.** One `tokio::sync::Mutex` per node id, in `Live`. An entry is made at the first `Hello` or `RenewCertificate` of a node id that our CA named in an unexpired certificate, whatever the verdict; it is not removed. `ponytail:` one small entry per known node and process.

| Who | Takes the node lock | Holds under it |
|---|---|---|
| `Hello` | waits | its transaction and the map entry together |
| `RenewCertificate` | `try_lock`; busy is `session_unsettled` | the unsettled check and its transaction |
| `recheck` | waits | nothing but the signal to the sessions of the map |
| heartbeat, report, late message of a replaced session, `Enroll`, activate, disable, enable, sweeper | never | |

Rule (a), lock order: **the node lock is taken before a database connection, and nobody waits for the node lock while holding a connection, a row lock or a place.** `RenewCertificate` holds a place, and that is why it never waits. Whoever disables a node commits, gives the connection back and only then calls `recheck`. So there is no cycle: a holder of the node lock waits for the database, and nobody in the database waits for a node lock.

Rule (a), limit: everything done under the node lock, with the wait for it, runs inside `Live::within_limit` (20 s). `within_limit` goes around the whole handling of every message of a session, not only `Hello`, because it is the same call. Past it the session ends with `unavailable`, cause `time_limit`. A limit that cuts a `COMMIT` leaves an unknown result, and each is safe: `Hello` committed without a session (the daemon comes again); renewal committed without an answer (8C-22); an automatic disable committed without `recheck` (the next message is refused).

**What a session does from C-01b on:**
1. The map holds all open sessions of a node: session id, boot id, and whether and when it was replaced. A `Hello` that is accepted, under the node lock: ends every session with the same boot id, marks every other session that is not yet marked with the time of now, adds itself. A mark is never changed. The guard of a session removes its own entry only.
2. A node is unsettled while its map entry holds a marked session.
3. A session that is told of its mark drops the message it is working on (its transaction rolls back) and from then on only reads. So what a dead daemon left behind is read at once and not after a slow database call; without this rule a slow database could make a leftover look late.
4. A message read by a marked session, before its content is looked at: less than one heartbeat interval after the mark, dropped; later, a duplicate, also when the session is over its budget (2.13). The session ends with `session_replaced` three intervals after the mark.
5. A duplicate: one transaction, `get_node_accept(.., true)` with the serial of that session. `Accepted` or `SupersededAfterUse`: automatic disable, `node.duplicate_session`. Any other verdict: refused as in 2.7 and nothing is disabled.
6. `recheck(node)` tells every open session, marked or not, to run the accept check without a lock at its next free moment. It ends as the verdict says, or goes on when it is `Accepted`. If the check fails or passes its limit, the session ends with `unavailable`. If `recheck` cannot get the node lock in 20 s, it signals the sessions anyway. The signal carries no claim, so a needless one does no harm.
7. A heartbeat or report on a session that is not marked and gets `SupersededAfterUse` does not disable. It is audited as `node.cert_refused`, answered with `unavailable`, and the connection closes. A live daemon then comes back with a new `Hello`, which decides. The check of point 6 answers `SupersededAfterUse` in the same way, on a marked session too: `certificate_superseded` would stop the real daemon (exit 4) before it can trip the rule. The audit details keep the reason `certificate_superseded`; the log line `node_session_refused` has the cause `superseded`.
8. **A `Hello` on an older connection** (code review of C-01b; agreed by the security-reviewer on 2026-12-23; accepted by the PM, "Duyệt lần 32", because the PM approved ADR-0027). A `Hello` whose verdict is `Accepted` is refused when an open, unmarked session with another boot id has a connection that was accepted later than the connection of this `Hello`. This is decided under the node lock and the row lock, after the verdict and before anything is stored: no `last_boot_id`, first use, capabilities, event or mark. Every other verdict is handled as before, so reuse still disables. The answer is `unavailable` and the connection closes.
   - The rule does not apply to the first use of the current certificate. It refuses at most one `Hello` per node within the longer of 60 s and twice the reconnect backoff ceiling; a further one is accepted and marks as today.
   - Each refusal writes `node_session_refused` with the cause `older_connection`, outside the log window.
   - Reason: the network drops while daemon A sends `Hello`, A is killed, B starts and connects, then the kernel sends the `Hello` of A again. Without the rule B is marked and its second heartbeat disables the node.
9. **A check that spans the interval** (code review of C-01b; agreed by the security-reviewer on 2026-12-23). If the check of a marked session began less than one interval after the mark, ends one interval or more after it, and says `Accepted`, the session ends with `session_replaced` and no further message of it is judged. Any other result of the check is answered as before.

Rule (b), a committed disable closes the open stream within one heartbeat:
- `admin::disable` runs in a task of its own (as `Enroll`), so a client that hangs up cannot separate the commit from `recheck`. The answer does not wait for `recheck`.
- A `Hello` in progress either locks the row after the disable and is refused, or before it; then it holds the node lock until it is in the map, `recheck` waits for that lock, and finds it there. There is no third order.
- An automatic disable calls `recheck` too, so the other copy is closed as well.
- The heartbeat check stays as the second line. With a database that does not answer, the bound is the 20 s of `within_limit`, not one heartbeat.
- The test of 8C-06 must hold a session that sends nothing after the disable. With heartbeats it would only prove the check of B-01.

Rule (c), which rule can disable an honest node, and what proves that it does not:

| Honest case | Why it is not disabled | Proof |
|---|---|---|
| Daemon killed and started again (8C-24) | leftovers are read inside the first interval (points 3 and 4) | 8C-24; unit test `messages_of_a_replaced_session_inside_the_first_interval_are_dropped`, with a second case where the database is locked when the new `Hello` comes; control: the same message after the interval disables |
| Renewal whose answer was lost (8C-22) | N was never used, so S is still accepted and is issued again | 8C-22, with `daemon.renew_discard` and with the client of the tests |
| Network flap, a late message on the old session | same boot id: the old session is ended, never marked | unit test `a_second_hello_of_the_same_boot_ends_the_old_session_and_disables_nothing` |
| Reconnect right after renewal, a heartbeat of the old session arrives between the commit of `Hello` and the end of the old session | point 7: `unavailable`, on the old connection only, which the daemon has already dropped (2.11 step 5) | unit test `a_heartbeat_with_the_previous_certificate_is_refused_and_does_not_disable`; 8C-17 for the whole path |
| `enroll --force` on another machine while the old daemon still runs | the serial of the old session is neither the current nor the previous one, so point 5 refuses it | unit test `a_session_of_a_node_enrolled_again_is_refused_and_does_not_disable` |
| The `Hello` of a killed daemon A arrives after its successor B has connected | point 8: refused before anything is stored, B is not marked | unit test `a_late_hello_of_an_older_connection_changes_nothing_and_only_once`: the row and the map are unchanged, the connection closes, B's later heartbeats are accepted. Controls: a second such `Hello` within the period is accepted and marks; the first use of the current certificate is accepted; the previous certificate after use still disables |
| A slow check of a marked session holds up the reading of leftovers until the interval is over | point 9: the session ends, nothing more is judged | unit test `a_leftover_behind_a_slow_check_disables_nothing`. Controls: a check that ends inside the interval leaves the session open, and a late message then disables; another verdict is answered as before |
| Attempt 1 with S was given up by the daemon and is still being handled when N is used | the client is gone, so the session ends before it reads `Hello`; the work of the server is limited to 20 s | none; residual below |

Residual false alarms, which ADR-0027 accepts ("a network that holds packets longer than one interval"):
- The most likely real case: the network is cut, the daemon is killed and started again during the cut, and the kernel of the machine sends the last heartbeats of the dead process again more than one interval after the new `Hello`. It needs a cut shorter than the lease (else the server has closed the old session) and a heartbeat written during it.
- A restored backup of the identity directory.
- Two late `Hello`s of dead processes inside one window of point 8, for example after two kills during one network cut: the second one marks the live session. Point 8 allows it on purpose, so that a thief cannot keep the daemon out.
- The cost is a new enrollment and "Enable" by an admin. Requiring two late messages at some distance would remove the first case and would delay detection by one more interval. Not chosen: it changes ADR-0027 for a rare case. The metric to look at is the number of `node.duplicate_session` records after network cuts.

Rule (d), no stranger can cause an automatic disable. All of these hold at the moment of the disable: TLS has proven the private key of the certificate; the certificate is of our CA, for this node, not expired (`accept` answers `Expired` before it looks at the serial); its serial is the current or the directly previous one of the row, read under the row lock. A client without a certificate, with one of another CA, an expired one, one from before a re-enrollment (`prev_cert_serial` is NULL then) or one that is two renewals old changes nothing. Unit test `only_the_current_or_the_previous_certificate_can_disable_the_node`, one case each. Not covered: whoever holds the current or previous key can switch the node off. That is the purpose of the rule. A party on the network path can delay packets of a daemon that was really killed until they look late; it can also do this at any ordinary restart of the daemon, by holding back its last message.

**Rule (d), exception for held-back bytes. Decided**: approved by the PM on 2026-12-23 (`docs/p0/00-gaps.md`, "Duyệt lần 30"; amendment under 8C-33 in the spec), because it narrows 8C-20, 8C-21 and 8C-29. The case (security review, MEDIUM): somebody on the network path holds back the bytes of a connection with `Hello` or `RenewCertificate` under S, resets the side of the daemon, lets it renew and use N, then releases the old bytes. The server would see reuse and disable an honest node.
- `SupersededAfterUse` in `Hello` or `RenewCertificate` does not disable when both conditions below hold; it is then answered with `unavailable`, never `certificate_superseded`, audited as `node.cert_refused`, and the connection closes. A live daemon comes back on a newer connection, where condition 2 fails and the node is disabled.
  1. the boot id of this `Hello`, or of the accepted `Hello` on the same connection, equals `last_boot_id`: it is the same process;
  2. the connection was accepted before the connection on which the current certificate was first used.
- Any doubt disables: a `RenewCertificate` on a connection without an accepted `Hello`, or a first use that this process has not seen (after a restart of the server no old connection exists).
- Condition 2 is an addition of the architect, agreed by the security-reviewer on 2026-12-23. With condition 1 alone, a thief who knows the boot id renews S to T and sends `Hello` with T and that boot id. The session of the real daemon then ends unmarked, and when the daemon comes back with S it would be refused and not disable anything: the thief keeps the node. With condition 2 the daemon comes on a new connection and the node is disabled. Held-back bytes always meet condition 2, because the daemon finished that TLS handshake before it opened the connection for N.
- Built with: `NodeConnInfo` keeps the time of accept (`Instant`) and, after an accepted `Hello`, the boot id and session id; the node entry in `Live` keeps the time of accept of the connection that first used the current certificate, written under the node lock. No column, no message field.
- **Where the boot id can be read.** Parts A to C: memory of the daemon, the TLS stream, `execution_node.last_boot_id`. Not in `state.json`, `identity/`, logs of either side, `status`, API, events or audit; C-01b and C-02 keep it so. Part D writes it to the disk: the stream of a daemon is its boot id (06 §3), so it names `spool/<stream_id>/`; `docs/p0/04` also puts it into `workers/*.json` and the container label `wb.boot_id` (M3). A copy of the data directory then has S and the boot id. Because of condition 2 this does not switch the exception on for a thief on a new connection, so part D needs no other stream id. The rule of point 8 is not affected either: it compares boot ids of open sessions and times of connections, never a stored stream. An old boot id in `spool_streams` is data to send and never identifies a process. It does make the known gap PH-04 easier to reach (a copy with the boot id replaces a session without a mark): the security review of part D (2026-12-23) makes PH-04 a condition of M4 (section 8).
- Tests: 8C-20 and 8C-29 use another boot id, 8C-21 a fresh connection without `Hello`; the three stay as strict as they are for every copy that is not the same process.

Rule (e), an interrupted swap on the daemon: 2.11.

**`RenewCertificate`** (`renew.rs`), in a task of its own as `admit`: budget, a place (`try_acquire`), the node lock (`try_lock`), then the transaction of 2.10 and the audit record `node.cert_renewed`. The answer has the certificate, serial and end; no CA certificate, because the message has no such field. A refusal by the verdict closes the connection (2.7); `bad_request` and `session_unsettled` do not.

**`admit` from C-01b:** sets `certified` on `Accepted` and `layer.rs` no longer does; lets `Connect` go on with `SupersededAfterUse`, without `certified`, so that such a connection ends after 30 s when no `Hello` comes. A stream let in with `SupersededAfterUse` that ends without a `Hello` is audited as `node.cert_refused`. `admit` also logs its own `time_limit` line without the log window. That line needs no window: at most four calls run at once and each takes 20 s to write it.

**Database limits.** Part C does not make the open items at the end of this file worse. It closes a part of the first: the work of a session gets the 20 s limit. The sweeper and the checkout of the pool stay as they are.

### 2.18 Part D: the contract between server, daemon and tests

Written 2026-12-23 against `06cc857`. No change of C1 to C6: every message and field exists in `gateway.proto`, and placeholders are rows of `platform_event`. The spool on disk is 2.14.

**Messages.** The daemon has at most one `EventBatch` without an answer per session, and the server gives every accepted-in-form batch exactly one answer. So `maxInFlightEvents` (at least 500) can never be exceeded by an honest daemon, a heartbeat waits behind at most one batch, and nobody needs a queue.

| Message | Rule |
|---|---|
| `Hello.spool_streams` | the old daemon streams with unsent or unacknowledged events, kind `DAEMON`, oldest first, at most 1,000; the own stream is not named. The server keeps the ids for the session. Entries of another kind are ignored, also when their id is no UUID. More than 1,000 entries, or a `DAEMON` entry whose id is no UUID: `protocol_violation` |
| `Welcome.acks` | stays empty; the daemon does not read it. A batch that was stored already costs one duplicate answer |
| `EventBatch` | 1 to 500 events of **one** stream, numbers consecutive, from 1 up. Anything else is `protocol_violation`, nothing is stored. A `stream_id` that is no UUID, or a number above `i64::MAX`, is `protocol_violation`; number arithmetic is checked. Answers carry the parsed UUID, never the received text |
| `EventAck{stream_id, acked_seq}` | after the commit, at once. `acked_seq` is the highest number stored |
| `StreamRewind{stream_id, from_seq}` | the batch starts after `last_seq + 1`; `from_seq = last_seq + 1`; nothing is stored |
| `Rejected{stream_id, seq, reason, retry_after_ms}` | `stream_owner` (the stream is not of this node, or was neither declared nor is the own one) or `stream_quota`; `seq` is the first of the batch. Nothing is stored, the stream is not touched, the session goes on |
| end of the stream, `RESOURCE_EXHAUSTED` `quarantine_flood` | when the hour is full after a batch, also one that fitted; after its `EventAck`, if anything of it is stored |

**Size.** `MAX_STREAM_MESSAGE` becomes 65,544 bytes: one event of 65,536 and the 8 bytes of its two wrappers. The daemon fills a batch up to 500 events or that size, whichever comes first, so 06 §10 (500 events, 1 MiB) holds with room.
- **Counting events before the decode is not built, because the cap is not raised.** The HIGH condition of the design review asks for the count before a larger cap. 65,544 bytes hold 32,770 empty events against 32,766 today, so the vector doubles to 65,536 places: about 60 MB per thread instead of 30 MB (calculated). The security-reviewer accepts that (2026-12-23); any higher cap still needs the count first. After the decode the server refuses more than 500 events before it copies anything.
- Cost: about one round trip per 64 KiB. A full spool of 1 GiB is 16,384 batches. This is enough for M2, where no real event exists. If M4 needs larger batches, the count comes first: `fields()` in `layer.rs` already reads the wire format, on the body of `Connect`.

**Server, one batch** (`ingest.rs`, called from `drive` inside `within_limit`):
1. Without the database: the form rules above. Each event becomes a small value (number, claimed event id, type name, reason, and length and SHA-256 of the re-encoded event, not of the received bytes: unknown fields are gone) and the decoded message is dropped before the first `await` (2.12).
2. Wait for one of **4 ingest places** (`INGEST_PLACES`, a fair semaphore of its own), holding nothing. The wait also ends on the stop of the server, a gone client, and a mark or end of the session; else a shutdown could take 20 s longer. Then take a connection.
3. The accept check with the row lock. A refusal is answered as for a heartbeat; it never disables.
4. Lock the stream only if it is a daemon stream of this node. If not: a row exists, or the id is taken (below), or it is neither the own boot id nor declared: `Rejected (stream_owner)`. Else create it, within the quota of 20, with `ON CONFLICT DO NOTHING`; no row made is `stream_owner` too.
5. First number above `last_seq + 1`: `StreamRewind`. Numbers up to `last_seq` are duplicates: compare the stored claimed event id; a difference is audited as `event.integrity` (windowed, reason `event_id_mismatch`) and still acknowledged.
6. New events: as many placeholders as the hour still allows, in one `INSERT ... SELECT FROM unnest`, then `last_seq`. Audit records last: this step writes `event.quarantined` (windowed) and, when the hour is full, `node.quarantine_flood`. `event.quarantined` and `event.integrity` also carry `certSerial` and the client address, as `node.quarantine_flood` does. Commit, then the answer. When the hour is full, the session ends after the answer; the connection closes. This also holds for a batch of duplicates only: it is acknowledged, then the session ends.

A row is created at the first batch of a stream, not at `Hello` (06 §5 step 0). `Hello` refuses an own boot id that is **taken**: it is a `worker_instance`, a stream that is not a daemon stream of this node, or `last_boot_id` of another node. That is `protocol_violation`, audited as `event.stream_owner` (reason `boot_id_taken`), nothing stored. The last case covers a node that has connected and has no event yet.

**Placeholder row:** new `event_id`, `event_type` the claimed name or `UNKNOWN`, `schema_version` 1, organization and node of the session, `source_type` `daemon`, `source_id` the node id, new `correlation_id`, `occurred_at` database time, `disposition` `quarantined`, every other id and the fence NULL. Payload `{reason, claimedEventId, eventType, bytes, sha256}`; `claimedEventId` is null when it is no UUID. `reason` is `invalid` (`event_from_proto` refuses it, or another node id) or `not_dispatched`. No text of the sender is stored. Every reader that shows or acts on events filters on `disposition`.

**Quotas**, counted from rows under the row lock of the node, one-hour window:
- **Neither quota refuses a `Hello` while the node has an open session in `Live`, marked or not, whatever its boot id.** This is decided under the node lock. Such a `Hello` is accepted and marks or ends the other sessions as in 2.17. It creates no row; both quotas still hold at each batch. Reason (security review, HIGH): else a thief with S fills a quota while the daemon is offline and stays connected, and the returning daemon is refused before anything is marked, so the copy is never detected.
- 1,000 placeholders. While the last hour has 1,000 and no session of the node is open, a `Hello` with the verdict `Accepted` is refused with `quarantine_flood`. A batch after which the last hour has 1,000 placeholders or more is acknowledged as far as it was stored, writes `node.quarantine_flood`, and ends the session with `quarantine_flood`, also when all of it fitted. The record is windowed like every refusal (2.13), since a node with an open session can now reach this point again and again. It uses `Slot`: reserve under the row lock, append in the batch transaction, `keep()` only after the commit. If one batch writes several actions, each has its own slot.
- 20 new daemon streams. A declared or own stream above it gets `Rejected (stream_quota)`; `retry_after_ms` is the time until the oldest of the 20 leaves the window.
  - **Decided by the PM** (2026-12-24; it changes ADR-0015 point 9; required by the security-reviewer, 2026-12-23): "The stream quota never refuses a `Hello`, because a `Hello` creates no row. It acts only at the batch, with `Rejected (stream_quota)`. Only the placeholder quota refuses a `Hello`, and only while the node has no open session." There is then no exception for `last_boot_id` and no status `stream_quota`. Reason: a thief who fills 20 streams and leaves still owns `last_boot_id`, can come back for seconds each hour to fill them again, and renews before S expires while the daemon is refused in between.
- The check in `Hello` comes after the verdict and `older_connection` and before anything is stored. Reuse of a certificate therefore still disables. The refused `Hello` closes its connection and writes no audit record.
- The status has no `retryAfterMs` (T-2): the daemon waits the backoff ceiling.
- Residuals: a node refused for a quota has no session, so it cannot renew for up to an hour, and a certificate that ends in that hour needs a new enrollment. As soon as a thief and the daemon are both connected, 2.17 applies.
- Residual: the placeholder lockout can be repeated every hour. A thief can so keep the daemon out until S expires, and renew in between. Trace: `node.quarantine_flood` with the address, the node `unreachable`, and a `node.cert_renewed` the daemon did not ask for. To be solved, or accepted by the PM, before M4, together with PH-04.

**Budget.** An `EventBatch` does not count in the budget of the session. What bounds it: one message at a time, one unmarked session per node, 4 places for the whole server, taken in order of arrival, and no empty batch. A batch that stores no new event counts in a second window, 1,200 per minute; above it the session that sent it ends with `unavailable`, cause `budget`. The window of 1,200 belongs to the node and is shared by its sessions, so a reconnect does not empty it; a marked session never ends because of it. The answer to that batch is sent first, so a daemon that repeats many duplicates after a restart still makes progress in each session. Heartbeats and reports count as before. The rate of 06 §5.1 (2,000 events per second) stays with AT-09 (T-10).

**Answers and the client.** The channel to the client gets room for 8. The session never waits for it: with fewer than 2 free places before a message is read, it ends with `unavailable`, cause `not_reading`, and the connection closes (2.7).

**Daemon, sending** (`session.rs`):
- Old streams by name (UUIDv7, so by age), the own stream last. One stream is sent until it is empty or held. A batch goes out with `try_send`; if the channel is full it is tried again at the next turn of the loop.
- `EventAck` for the stream in flight: go on after it, delete what is acknowledged. A rewind never acknowledges or deletes. Any `StreamRewind` for the stream in flight holds it for 1 h and prints `events are held: the control plane asks for acknowledged events`, whatever its number, also for numbers that were not acknowledged: a batch starts right after the acknowledged number, so a correct server sends one only when it has lost acknowledged events, for example after its database was restored from an older backup. The daemon has deleted those events, so the stream stays in the spool and an operator must decide.
- **Ack above the last readable number** (EM and both reviewers, 2026-12-23): on any stream, also the own one, it is treated as damage; the own stream then takes no more events in this process. This holds also when no damage was found before, because the server has numbers that are no longer readable here (a damaged record, a restored backup, a disk that lost an `fsync`). Nothing is deleted there, the stream counts as sent for this run, later streams go on, and health is `degraded`. Without this rule the session would end each time: a thief with the boot id, or one unreadable record, would keep the node out until a restart.
- **Held:** a stream is not sent for a time, kept in the memory of the process, also across a reconnect. `stream_quota`: `retry_after_ms`, at least 1 s, at most 1 h. One hour for: `stream_owner`, a reason that is not known, any rewind, or an ack that brings no progress. The first of each kind prints one fixed line. A held stream is tried again at the latest at the next heartbeat tick after its time. Damage is not a hold: what is readable is sent, the rest is not tried again before the next start. Old streams beyond the 1,000 that `Hello` names wait for the next session.
- No answer within `eventAckTimeoutMs` of `Welcome` (1,000 to 300,000, else 30,000): the session ends as lost, with the normal backoff. An answer for another stream: the same.
- A session that was accepted while a quota is full is an ordinary session for the daemon. Stream quota: its own events get `Rejected (stream_quota)` and wait in the spool, old streams that have a row go on, and heartbeats go on. Placeholder quota: its first batch ends the session with `quarantine_flood`, and it waits the backoff ceiling; without events it stays connected.
- When the last event is acknowledged, it prints `all events of the spool are stored`. Tests wait for this line. It is not printed while a stream is damaged.
- No line holds a stream id, because it is a boot id (2.17 rule (d)), nor an event id or content.

**Rules, each with its proof.** U is a unit test of the named task.

(a) *Nothing is lost or stored twice.* The daemon deletes only what an `EventAck` covers, and the server acknowledges only after the commit. (stream, number) is the primary key, and numbers up to `last_seq` are skipped.

| Death at | What follows | Proof |
|---|---|---|
| write, before `fsync` | the torn record is cut; it was never sent | 8D-03; U D-02 `a_file_cut_at_every_byte_of_the_last_record_keeps_the_earlier_ones` |
| after `fsync`, before or while sending | sent by the next session or process | 8D-01, 8D-02 |
| server before the commit | nothing stored, sent again | U D-01 `a_batch_that_is_cut_before_the_commit_is_stored_by_the_next_one` |
| server or network after the commit, before the ack | sent again, all duplicates, acknowledged | 8D-04 |
| daemon after the ack, before or in the middle of the delete | the rest is sent again and acknowledged | U D-02 `a_delete_cut_after_each_step_sends_only_duplicates` |
| rename of `spool/` | one rename: before it the start does it again, after it a new `spool/` is made | U D-02 |
| rename of `meta` | does not exist (2.14) | |

(b) *Disk and foreign files.* Full disk or full spool: the append fails as a whole, the numbers have no gap, sending and deleting go on (deleting needs no write, so a full disk frees itself). Unreadable or damaged stream: kept, sent as far as it is readable, `degraded`. Foreign names: untouched. U D-02, one case each; 8D-08 for the 80 percent.

(c) *Order.* Old streams by age, then the own one. A held stream is passed over, so it blocks no other, and it is tried at most once an hour. U D-02 `a_held_stream_does_not_stop_the_next_one`, one case for each kind of holding, with a fake server that counts the batches.

(d) *Something happens in the middle of a batch.* The transaction ends before the change or is refused after it; without an ack the daemon sends again.
- Renewal: the session ends at once (2.11 step 5), and the next one starts at the last acknowledged number, with the same boot id. U D-02 `a_renewal_during_a_batch_sends_it_again`.
- Reconnect with the same boot id: the old session is ended and its transaction rolls back. If its `COMMIT` was already on the way, the row lock lets the new session see the rows as duplicates. U D-01.
- `recheck` or a disable: the row lock orders them. The batch is stored before the disable, or refused. The signal is read after the batch. U D-01 `a_disable_during_a_batch_ends_the_session_and_leaves_no_half_batch`.
- A mark by another process: the batch is dropped without an answer (2.17 point 3). A batch on a marked session counts like any message: later than one interval, it disables.

(e) *Load.* Ingest holds at most 4 of the 16 connections, `PLACES` 4, `Enroll` 4, so 4 are always left for heartbeats and the HTTP API as far as these three are concerned. After an outage 256 nodes wait in order; at an assumed 50 ms per batch the last one waits about 3 s (calculated, not measured). A wait past 20 s ends the session with `unavailable`, and the backoff spreads the return. The open items before hosted use do not get worse, with one exception: when the database goes silent, 4 more connections can hang for 20 s. U D-01 `ingest_never_takes_more_than_its_places`: the places are held, a batch waits without a connection, and a heartbeat of another node is stored.
- Residual: a batch can delay a heartbeat of its own session by up to 20 s. The default is safe (15 + 20 s against a lease of 45 s). With `WB_HEARTBEAT_MS` below about 7000 a long wait for a place can make an honest node `unreachable` until its next heartbeat; nothing is lost or disabled.

(f) *Lock order.* Ingest place, connection, `execution_node`, `event_stream`, audit lock. It is the order of 2.10. One batch names one stream, so no transaction waits for two streams. The node lock of 2.17 is taken by `Hello` only, before all of these; `Hello` takes no ingest place. U D-01 with two connections: two nodes that claim one new stream, one row, one `stream_owner`.

(g) *Content.* Server: only values that were parsed or computed are stored or logged. Daemon: the spool can hold secrets; 0700 and 0600, start checks as for `identity/`, nothing of it in a log, `status` or `state.json`. Redaction before the disk write (04 §10) comes with the first real event; the hook invents its text. `spool-<old node id>/` is never deleted by the daemon. 8D-07; the seed scan of `assert_clean_logs` with the hook text as a seed.

**Can an honest daemon reach a quota?**

| Quota | Honest daemon | What the owner sees and does |
|---|---|---|
| 1,000 placeholders | not at M2 without the hook. From M4 only by a software fault: valid events are `accepted` and do not count | node `unreachable`; daemon line "the control plane limits this node"; audit `node.quarantine_flood`. Repair or stop the daemon; the block ends by itself within an hour. No event is lost. Operator text: "If this daemon sent nothing, treat it as a copy: disable the node and enroll again." |
| 20 streams | only boots **with events** count, so a restart loop without events never does. From M3: 20 such boots in an hour, or more than 20 old boots after an outage | after an outage: nothing, the node stays online and the rest follows within the hour. The same after a new restart: its own events wait |

**Store functions** (`wb-store/src/events.rs`, D-01; names as CI-03 wants them): `lock_daemon_stream`, `get_stream_id_taken`, `insert_daemon_stream`, `count_new_daemon_streams`, `count_quarantined`, `list_claimed_event_ids`, `insert_quarantined`, `update_daemon_stream_seq`. No migration: `platform_event_node_only_idx` serves the placeholder count. `event_stream` has no index by node; `ponytail:` it is scanned only when a stream is created or a new boot id says `Hello`. The check of a taken boot id has no index on `execution_node.last_boot_id` either. The next migration that is opened anyway adds both, `(node_id, created_at)` and `(last_boot_id)`.

**What part C does not limit:** from half-life on, the holder of S can renew once, then again once per heartbeat interval as long as the new certificate is not used: at most about 4 `node.cert_renewed` records per minute at the default. Accepted for P0: it is an enrolled, named node, and the record says so.

**Residual: a thief that is not detected.**
- While the real daemon stays off until S expires, a thief is not detected. If the daemon comes back earlier with S, the reuse disables the node.
- Attack B is narrowed, not closed: if the first `Hello` of the daemon with N comes later than one interval after the issue (an outage, a crash, or somebody on the network path who delays it), the holder of S can open a session and renew. N is then unknown, the daemon exits 4 and nothing is disabled. The trace is a second `node.cert_renewed` and a daemon that asks for a new enrollment; that enrollment locks the thief out.
- The holder of S can use up the budget of calls of S, so that the daemon cannot renew and must enroll again after S expires. A thief behind the same address as the daemon (same machine, NAT, or a proxy before the listener) can still use up the budget of S, keep a disconnected daemon out, renew and hold the node undetected. Trace: the log cause `budget` and a `node.cert_renewed` the daemon did not ask for. To be solved before hosted use behind a proxy.
- A certificate holder with very many addresses can keep the 4 places busy, so that other daemons get `unavailable`. Trace: the log cause `busy`. To be solved before hosted use.

## 3. Tasks

**A-01 Base: dependencies, configuration, API document, store functions**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `Cargo.toml`, `Cargo.lock`, `crates/wb-server/{Cargo.toml,openapi.json}`, `crates/{wb-daemon,wb-acceptance}/Cargo.toml` (the second only for the dev-dependencies of 2.3), `crates/wb-server/src/{config.rs,main.rs}`, `crates/wb-server/src/api/{state.rs,routes.rs,dto.rs,openapi.rs}`, `crates/wb-store/src/{lib.rs,nodes.rs,events.rs}`, `crates/wb-store/tests/store_nodes.rs`.
- Do: 2.1 (parse all, use later), 2.3, typed bodies of 2.8, the SQL of 2.10 for tokens, enroll, lists, CA and node stream. The file mode rule of 2.1; the creator recheck and the enable condition of 2.10 (store functions with tests); the code `conflict.reenroll_required` and the field `disabledAutomatically`. Feature `failpoints` for `wb-daemon`. Keep the `serve`-only rule of the two required variables. Stop on a refused licence or on `aws-lc-sys`.
- As built (2026-12-22, reported by the EM): also changed `crates/wb-server/tests/openapi.rs` (404 for `createNodeEnrollment`). The security-reviewer accepts wave A1 with conditions, now in A-04 and A-05. Open: the addition of 2.3.
- Covers: 8A-01 (configuration half), 02, 14, 15, 16, 32, 33.

**A-02 Stack and scripts**
- Owner: devops-engineer. Tier: critical. securityReview: true.
- Files: `compose.yaml`, `.env.example`, `deploy/wb-entrypoint.sh`, `scripts/{gen-secrets,stack-check,check}.sh`, `.github/workflows/ci.yml`, `deploy/README.md`.
- Do: secret `wb_master_key`: 32 random bytes as 64 hex (the script makes 24 bytes for the passwords today, so the length becomes a parameter), existing file modes, never overwrite an existing one. `deploy/README.md`: the key is the fourth secret; store its backup apart from the database dump, because both together allow anyone to issue node certificates; the modes of 2.1. Also `WB_MASTER_KEY_FILE=/run/secrets/wb_master_key`, `WB_GRPC_ADDR=0.0.0.0:8443`, required `WB_NODE_GATEWAY_URL`, port `127.0.0.1:${WB_HOST_NODE_PORT:-8443}:8443`. `stack-check.sh`: both ports on loopback only, ports from 18080 to 18999, new expected count. `check.sh`: second failpoints build and the `t8` ids. No new secret on `wb-migrate`. The entrypoint needs a change only if `admin` would require the new variables; it must not. Record the duration of the Linux job (section 6).
- As built (2026-12-22, reported by the EM): also changed `scripts/pipeline-check.sh` (static total 73).
- Covers: 8A-28.

**A-03 Harness for the new configuration, and architecture checks**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/support/{mod,server}.rs`, `crates/wb-acceptance/tests/{ci03_writers,ci11_features,a_startup}.rs`, `apps/web/e2e/global-setup.ts`.
- Do: 2.15 for the server; the same variables for both e2e servers; CI-03 rows `nodes` and `events` with caller `crates/wb-server/src/node_gateway/`; CI-11 control for the daemon.
- Covers: keeps the WB-003 to WB-007 suites green.

**A-04 Node gateway: PKI, listener, layer, Enroll, routes**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/node_gateway/{mod,pki,layer,enroll,admin,service}.rs`, `crates/wb-server/src/api/{mod,nodes,serve,ops,mounts,guard,state,router}.rs`, `crates/wb-server/src/{policy,metrics,config}.rs`, `crates/wb-server/src/api/{dto.rs,planned-routes.txt}` (`config.rs` and `dto.rs` only to remove `dead_code` allowances that are no longer needed and to convert rows; no schema change).
- Do: 2.4, 2.5, 2.7 (part A rows), 2.8 (three routes), 2.13 with the listener limits and both counters. Check the CA against its key at load (2.1). Call the policy recheck inside the `Enroll` transaction. The layer uses the SP-03 allowlist by full path. Unit tests: seal and open, wrong key, issued certificate fields, allowlist against the descriptor.
- Security conditions (security-reviewer, 2026-12-22):
  1. Order for a token: `scope.read` on the scope of the token first (404), then the kind (403). `policy::decide(NodeEnrollShared)` passes an installation admin without a role, so it is not enough alone. For a re-enrollment, also check `scope.read` on the scope stored in the node row: `get_node_visible` does not prove it.
  2. One policy function serves the route and the closure of `update_enrollment_token_used`. `NodeEnrollPersonal` never goes through `guard::check`, which answers 500 for it by design.
  3. A re-enrollment token stores the node's own `workspace_id`. At `Enroll`, kind, owner, organization, workspace and node id come from the token row, never from the request. A shared node gets no owner.
  4. Commit the token use after a bad CSR (8A-18). Roll back on a database error, and when `update_node_reenrolled` returns `None`. Use only the public key of the CSR. Bound and check all four `NodeInfo` strings: hostname at most 255 bytes, the other three at most 64, none with control characters.
  5. Always open and verify the CA row that `insert_ca_if_absent` returns, also when this server inserted it. Wipe an unused candidate key. Log the fingerprint when a CA is created. Bind nothing before that (8A-34).
  6. Take the master key out of `config` before `AppState::new`, so no HTTP handler holds it. Drop it once the CA is open.
  7. Add `node` (`execution_node`) to `guard::target_type`, and `node.activated`, `node.disabled`, `node.enabled`, `node.token_created` to the sorted `WRITE_ACTIONS`. The denied record of `node.token_created` for a re-enrollment names the node.
  8. `/readyz` proves the listener (8A-29): `node_listener` holds only while the accept task runs. The stack check reads only `docker inspect` (8A-28), so the compose health check depends on it.
- As built, accepted: an empty hostname is a bad request and uses up the token, like the other cases of 8A-18. A re-enrollment request whose fields contradict the node answers 400 naming the field, but only after the 404 and 403 checks, so that it tells nothing about a node the caller cannot see. Refusal records have no organization in part A: for `Enroll` this stays so (the token may be unknown), for `secret.denied` B-01 fills it from the accept check.
- Done (2026-12-22, reported by the EM): the 16 KiB cap also covers `FetchSecret`, and an expired certificate gets the reason `certificate_expired`.
- Covers: 8A-01 to 07, 09 to 11, 13 to 16, 18 to 27, 29, 30, 32, 34, 36 (server side).

**A-05 Daemon: enroll and status**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/{main,identity,state,enroll,failpoint}.rs`.
- Do: 2.6 with its limits, 2.11 with its start checks (root refused for `enroll` too), each with a unit test. At a terminal, prompt and read one line without echo (T-19); otherwise read one line of stdin. Without `--force` an existing identity is refused before any connection.
- Security conditions (security-reviewer, 2026-12-22): the `compile_error!` guard of `failpoint.rs` exists before any `WB_TEST_*` variable is read. The token URL follows the same rules as `parse_gateway_url` of `wb-server`, with the same test cases (the crates cannot share code, so the cases are copied). The probe verifier that accepts nothing stays private to the probe; the second connection uses `pinned_verifier`, never `.ca_certificate()` (2.6).
- `run` exists in part A only as the start checks of 2.11, then exits 1 with "not available yet"; B-02 adds the rest. 8A-35 needs both commands.
- Covers: 8A-08, 12, 13, 17, 31, 35.

**A-06 Acceptance tests of part A**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/{n_enroll,n_gateway}.rs`, `crates/wb-acceptance/tests/n_common/mod.rs`, `crates/wb-acceptance/tests/support/{mod,daemon,node_client}.rs`, `crates/wb-acceptance/tests/{c_seed_scan,a_logs_metrics}.rs`, `crates/wb-acceptance/tests/b_common/mod.rs`, `scripts/check.sh` (only the expected ids 37 and 38) (`a_logs_metrics.rs` and `b_common/mod.rs`: `wb_authz_denied_total` has 12 series after A-04, not 8).
- Do: one test per id, in local and hosted configuration for the routes as 3B-28 does. 8A-17 proves with a fake server that no `Enroll` arrived; extra case: the server presents the genuine CA certificate with a leaf that CA did not sign. Bad token URL and a `node_id` that is no UUID are cases of 8A-31. 8A-36: `Connect` is not built in part A, so the "already connected daemon" is an open mTLS connection that still gets its `PERMISSION_DENIED` from `FetchSecret`. The root and other-owner cases of 8A-35 follow the rule of 8B-13: unit test, and Linux as root or reported as not run.
- 8A-37 (file and variable cases) and 8A-38 go into `n_gateway.rs`, with 2.1 as the contract. 8A-37 runs `serve` and `admin create`. 8A-38 uses `WB_TEST_SUPER_DATABASE_URL` (A-09) through the existing `check_local_url` guard, only to make and drop uniquely named roles and to change the throwaway database of the test. Each role is a member of `wb_app`, so that it passes the schema check, plus one right: SUPERUSER; owner of the database; owner of `audit_record`; UPDATE, DELETE, TRUNCATE, UPDATE of one column; one of these through another role. Six more cases (2026-12-22, rules 2, 3 and 5 of 2.1; `{r}` is the role of the URL, `{g}` a second role, "through" means `GRANT {g} TO {r} WITH INHERIT FALSE`): `GRANT pg_execute_server_program TO {r}`; `pg_write_server_files` granted to `{g}`, through; `ALTER ROLE {r} CREATEROLE`; `{g}` with CREATEROLE, through; `ALTER SCHEMA public OWNER TO {r}`; `ALTER SCHEMA public OWNER TO {g}`, through. The cases for the database owner keep `owns the database`. The test also checks that no audit row was written. A missing variable fails the test, it does not skip it. Register the superuser password as a seed of the secret scan. This task also adds the Rust ids 37 and 38 to the expected list of `scripts/check.sh`. The test for 8A-25 gets the case of an owner without a membership (sees the node, gets 404 for a re-enrollment token) and of a shared node (not seen).
- Covers: 8A-01 to 8A-27, 29 to 38 (8A-37 without its stack case).

**A-07 Generated API types**
- Owner: frontend-engineer. Tier: mechanical. securityReview: false.
- Files: `apps/web/src/api/schema.d.ts`.
- Do: `npm run gen:api` as soon as A-01 is merged. No other change. Run it once more after A-08; a condition text should not change the types, and the drift check proves it.
- Covers: the drift check of `check-web.sh`.

**A-08 Database URL from a file, role check, condition texts**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/{config,main}.rs`, `crates/wb-server/src/api/{serve,routes}.rs`, `crates/wb-server/openapi.json` (regenerated), `crates/wb-server/tests/openapi.rs` (the two rows get a condition, 5 becomes 7), `crates/wb-store/src/db.rs`, one test file in `crates/wb-store/tests/`. If the role reader fits better in another store module, tell the EM first.
- Do: "Database URL" and "Role check" of 2.1; the two texts of 2.8, exactly. `Config` keeps the name of the variable that was used, for the later errors (`serve.rs`, `main.rs`). Unit tests: both, none, empty, each file rule, no path or content in an error. Store test with the two existing test roles: `wb_owner` is refused, `wb_app` passes, and `wb_app` is refused after `wb_owner` grants it UPDATE, DELETE, TRUNCATE or one column in the throwaway database. The superuser, separate-owner and membership cases need the URL of A-09 and are in A-06. Tell the EM when `openapi.json` is final; the architect then copies the C5 hash.
- The harness and the e2e servers keep `WB_DATABASE_URL`; no change there. A developer who runs `serve` with the owner role is now refused, as intended.
- As built (2026-12-22, reported by the EM), results of the role check on a real cluster. Accepted: `wb_app`. Refused: the database owner; a superuser; a member of the owner role without inherit; a separate owner of `audit_record`; `wb_app` with UPDATE, DELETE, TRUNCATE or UPDATE of one column; a member of a role with UPDATE; a member of `pg_write_all_data`. The C5 hash is copied.
- Reviewed (security-reviewer, 2026-12-22): A-08 and A-09 are accepted, with no critical or high finding. Two gaps in the role query, one medium and one low, are closed before the trial branch, by rules 2, 3 and 5 of 2.1. To do: the query and the texts in `crates/wb-store/src/db.rs`, and these cases in `crates/wb-store/tests/store_role_check.rs`, each direct and through a role membership without inherit: `pg_execute_server_program`, `pg_write_server_files`, `CREATEROLE`, owner of schema `public`. The existing cases keep their texts. Not built when this was written.
- Two older conditions close when 8A-37 is green in both `n_gateway.rs` and `stack-check.sh stack`: condition C1 of the M1 sign-off (not contract C1), and R-3 of WB-004.
- Covers: 8A-37 (server), 8A-38, the condition texts of 8A-25.

**A-09 Compose stack: URL file**
- Owner: devops-engineer. Tier: critical. securityReview: true.
- Files: `compose.yaml`, `deploy/wb-entrypoint.sh`, `scripts/{gen-secrets,stack-check,pipeline-check,pg-test-cluster}.sh`, `deploy/README.md`. Not `check.sh`: A-06 changes it together with the tests, so it stays green in between.
- Do:
  1. `gen-secrets.sh`: fifth file `wb_database_url`, written after `wb_app_password` with the content of 2.1, mode 644, never printed. An existing installation gets it from its existing password. If the file exists and does not match `wb_app_password`, stop, name both files, never a value, and create nothing.
  2. `compose.yaml`: `wb-server` mounts `wb_database_url` instead of `wb_app_password`, and gets `WB_DATABASE_URL_FILE`. `postgres` and `wb-migrate` do not change; neither mounts the new secret. No `tmpfs`.
  3. Entrypoint, `serve | admin`: unset `WB_MIGRATION_DATABASE_URL`, then `exec`. It reads no secret and sets no URL. It does not unset `WB_DATABASE_URL`, so that the server refuses both together. `migrate` does not change.
  4. `stack-check.sh`: new check `8A-37`: read the environment of process 1 and `Config.Env` of `docker inspect` for `wb-server`; no name `WB_DATABASE_URL`, no value with `postgres://` or `postgresql://`; control: process 1 has `WB_DATABASE_URL_FILE`. Compare whole names (`grep -qx` on the part before `=`), because `WB_DATABASE_URL` is a prefix of `WB_DATABASE_URL_FILE`. On failure print names only, never values. The control of 4B-24 changes to `WB_DATABASE_URL_FILE`. 4B-23 checks that `wb_database_url` is readable, and that `wb_owner_password` and `wb_app_password` are absent.
  5. Update the secret lists, fixtures and totals of `stack-check.sh` (`stack`: 32 becomes 33) and `pipeline-check.sh` (`static`: 73 becomes 79, as built, in the run of the EM on 2026-12-22; the last case, `password-length`, comes from the security review). In `pipeline-check.sh` the affected ids are 4A-25 (exact mount lists and fixtures), 4A-27 (the new file is not hex: compare it with the URL built from `wb_app_password`; "pairwise different" stays for the other four; add the mismatch case), 4A-28, 4A-29 and 4A-31 (one more file each).
  6. `pg-test-cluster.sh`: `env` also exports `WB_TEST_SUPER_DATABASE_URL` for `wb_super` (127.0.0.1, the cluster port, database `postgres`), in the same private file. A cluster made before this change needs one `destroy` and `start`; this touches only the throwaway cluster of the script.
  7. `deploy/README.md`: an existing installation runs `scripts/gen-secrets.sh` once before the next `up`; changing the `wb_app` password means the database role and both files; `serve` refuses an owner or superuser role.
- To run without A-08: steps 1 to 3 and 6, and `pipeline-check.sh`. The stack becomes healthy only with the server of A-08.
- Covers: 8A-37 (stack case), 8A-28 stays green.

**E-01 Nodes page and token dialog**
- Owner: frontend-engineer. Tier: critical. securityReview: true (shows a credential).
- Files: `apps/web/src/pages/nodes.tsx`, `apps/web/src/components/{enroll-dialog.tsx,visible-text.ts,visible-text.test.ts,use-idle-refresh.ts,use-idle-refresh.test.ts}`, `apps/web/src/{app.tsx,messages.ts}`, `apps/web/src/components/layout.tsx`.
- Do: 2.16. Reuse `ListRegion`, `LiveRegion`, `single-flight.ts`, `ApiFailure`, the page-title helper.
- Covers: 8E-01 to 23, 36 to 43 for the list and the token dialog.

**E-02 e2e of step E1**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `apps/web/e2e/nodes.spec.ts`, `apps/web/e2e/{global-setup.ts,support/api.ts,support/fixtures.ts,support/ui.ts}`, `scripts/web/summary.mjs`.
- Do: seed node rows in all four states by SQL in the throwaway database (no route can make `unreachable`). Once B-01 is merged, the sweeper turns a seeded `online` row without heartbeats to `unreachable`: start that server with `WB_HEARTBEAT_MS=60000` and `WB_LEASE_HEARTBEATS=10`. A seeded `online` node also needs its `event_stream` row (kind `node`), else the sweeper cannot write its event. Use the real daemon binary for "the token works". Record the token as a seed.
- Covers: 8E-01 to 23, 44, 36 to 43 (E1 part).

**B-01 Sessions, heartbeat, sweeper**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/node_gateway/{mod,layer,pki,enroll,service,session,sweeper}.rs`, `crates/wb-server/src/{config,metrics}.rs`, `crates/wb-server/src/api/serve.rs`, `crates/wb-store/src/nodes.rs`, `crates/wb-store/tests/store_nodes.rs`. No manifest and no `Cargo.lock`: every need is met (`tokio` has `sync`; `mod.rs` already writes a `Stream` by hand; a capability value becomes JSON with `serde_json::to_value`). `events.rs` already has the functions; a missing one is added there by this task only.
- Do: 2.12 without duplicate detection (a new session simply replaces the old), the statements "Part B" of 2.10, the refusals and closing rule of 2.7 and 2.13, the setting of 2.1. In `config.rs` remove the two `allow(dead_code)` of `lease_ms` and `startup_grace_ms`. The sweeper runs inside the future that `Gateway::serve` returns, so it ends with the listener; the same future passes the stop signal on to the sessions. Metrics and log lines of 2.12; the whole-text unit tests in `metrics.rs` change with them.
- Unit and store tests of this task: the count per address with the /64 rule and its release; the close mark on an idle connection; the second `Connect`; the order of the accept decision; heartbeat against sweeper with two connections, exactly one event; the grace; a capability set with a NUL, a repeated key or an entry too many leaves the old set. The unit tests in `mod.rs` that send several refused calls on one connection open one per call.
- Security conditions (security-reviewer, 2026-12-22), built in this order and before any other work of `Connect`:
  1. `get_node_accept` (2.10): `crates/wb-store/src/nodes.rs`, tests in `store_nodes.rs`. `service.rs` calls it first in `Connect`, `FetchSecret` and `UploadArtifact`; `session.rs` calls it for every message, in the transaction that stores the effect. `RenewCertificate` stays `UNIMPLEMENTED`; C-01 starts it with the same function. Until C-01, "previous serial after first use" is refused as `certificate_superseded`.
  2. Closing a refused connection: a mark in `NodeConnInfo`, set by `layer.rs` (whenever the layer refuses a request), `service.rs` and `session.rs`, read by `NodeStream` in `mod.rs`. The mark must also wake a connection that is idle.
  3. One `Connect` per connection: a flag in `NodeConnInfo` (`mod.rs`), taken in `service.rs`. No store function.
  4. The cap per address (`WB_NODE_CONNECTIONS_PER_ADDRESS`, default 32): `Incoming` in `mod.rs`, with the address key that `Enroll` refusals already use. No store function.
  5. `secret.denied` gets the organization that `get_node_accept` returns.
- Security conditions of the design review (security-reviewer, 2026-12-23), with the severity of the finding:
  6. HIGH: message cap of 64 KiB, and no decoded message across an `await` (2.12, 2.13). Built before any other work on the stream.
  7. MEDIUM: the budget per node and serial, the order flag, budget, place, accept check, and the 4 places (2.13).
  8. MEDIUM: one lease of silence also closes the connection (2.7).
  9. LOW: `NODE_AVAILABLE` at the re-enrollment of an `unreachable` personal node (2.10).
  10. The audit `node.cert_refused`, the line `node_session_replaced`, the drop guards, NULL refuses, one database connection at a time (2.10, 2.12).
- Unit and store tests for 6 to 10: the budget formula and window with a passed-in time; a refused call over the budget or without a free place makes no database access; each guard after a cancel and after a refusal by the global cap; a node row with NULL certificate columns; the event of 9, once and only for that case.
- As built and accepted by the code-reviewer after fixes (reported by the EM): `get_node_accept` has a `lock` parameter for the two forms of 2.10. In the sweep, a node that cannot be written is logged and skipped; a lost database still fails the tick. The refusal check and its audit record run in a spawned task, so a client that cancels cannot suppress the record. Measured: an `EventBatch` of 65,534 bytes with empty events peaks at 30.3 MB while it is decoded.
- Covers: 8B-01, 02, 04 to 08, 10 to 12, 14 to 18.

**B-02 Daemon: run and reconnect**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/{main,session,state,enroll,identity,failpoint}.rs`, `crates/wb-daemon/Cargo.toml`, root `Cargo.toml`, `Cargo.lock`. This task is the only owner of the two root files in part B. `enroll.rs` changes only to share `connect` and `pinned_verifier`, with an optional identity; `identity.rs` gets the function for `lock` and shares the atomic `write_file` with `state.rs`.
- Dependencies: no new crate. `tokio` features `macros`, `signal`, `sync`; `uuid` feature `v7` for the boot id. The random part of the backoff comes from the low 32 bits of a new UUIDv7, so `getrandom` is not needed. No `tracing`.
- Do: `run` of 2.11, the daemon side of 2.12 and 2.7, the state file with `pubkeySha256`, exit codes 3 and 4, SIGTERM. The unit test in `main.rs` that expects "run is not available yet" changes. A status or message the daemon does not know is a lost connection.
- Unit tests of this task: every wait is within `[0, ceiling]`; `state.json` of another key is ignored; `lock` busy; an expired certificate makes no connection; each reason of 2.7 gives its state and exit code; the text of a server status is never printed as it came (fixed texts only).
- Security condition (security-reviewer, 2026-12-22): connect with `pinned_verifier` over the stored `ca.pem` and `.identity()`, never `.ca_certificate()` (2.6).
- Security conditions of the design review (security-reviewer, 2026-12-23, all LOW), each with a unit test:
  1. `write_file` (`identity.rs`) removes a leftover `.<name>.tmp` before `create_new`; "not found" is no error. Else one crash blocks every later write of `state.json`. `create_new` stays, so a link is never followed.
  2. Timings from `Welcome` and `state.json` only within the ranges of 2.1, else the default (2.12).
  3. Fixed texts for every server or transport error, also in `enroll`: `connect` prints the chain of causes today (`causes`). After `cannot connect to the control plane: ` only `timed out`, `the server certificate was not accepted` or `the connection failed`. The probe follows the same rule.
  4. Every read of a `WB_TEST_*` variable is in `failpoint.rs`, behind the feature; the other files call its functions, which are constants without the feature.
- Covers: 8B-01, 03, 05, 07 to 09, 11 to 13, 18.

**B-03 Acceptance tests of part B**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/{n_channel,n_gateway,n_enroll}.rs`, `crates/wb-acceptance/tests/n_common/mod.rs`, `crates/wb-acceptance/tests/support/{mod,relay,node_client,daemon,server}.rs`, `scripts/check.sh`; `crates/wb-acceptance/Cargo.toml` only for features of present dependencies, and never `Cargo.lock`.
- **Step 1, merged first, green against the code of part A.** Make the tests of part A valid for part B, without weakening what they prove:
  - 8A-36: `WB_NODE_CONNECTIONS_PER_ADDRESS=256` for this server (part A ignores the unknown variable).
  - 8A-21, 8A-22, 8A-23 and `node_a_body_over_16_kib...`: a new connection for each call that is refused with a closing reason. In 8A-23 the first refused answer on the open connection must be exactly `certificate_expired`; the later methods are each called on a connection that resumes the session, and `connects() == 2` is checked before the certificate ends.
  - The control of 8A-22 calls `FetchSecret` with a certificate for a node that is not in the database and expects `not_dispatched`. Part B answers `certificate_superseded`. Use an enrolled node there. Look for the same in the 16 KiB test.
  - The budget of 2.13 (22 per minute at the heartbeat below) would stop two tests that call `FetchSecret` in a loop. 8A-36: the 255 other connections call an unknown path with the certificate and expect `UNIMPLEMENTED`; this certifies the connection in the layer without the database. 8A-23: the wait for the end of the certificate also polls an unknown path, until the answer is `certificate_expired`. Both hold in part A too.
  - 8A-35: the control for `run` expects "not available yet". Expect exit 1 and none of the refusal texts of the start checks. The root branch prints the marker of 2.15.
  - The servers of `n_enroll.rs` and `n_gateway.rs`: heartbeat 60000 and lease 10, so that the sweeper does not change a node whose daemon does not run. This matters for the lists that expect `online` and for event counts.
- **30 seconds without a certificate (gap of 8A-36).** One test in `n_gateway.rs` with the real default, named `node_...` because no new criterion covers it: a client that finished TLS without a certificate, and one with a valid certificate that sends no request, are closed after 29 to 40 s; a connection that made one accepted call at the start still answers after that. The unit test of part A covers only a silent TCP client with a short limit.
- **Step 2.** One test per id, and `check.sh`: `wb8_parts="a b"`, last id 18 for b and 33 for c. Notes:
  - 8B-13 needs no database: write an identity whose URL is the `Sink`. As root: exit 1, "refusing to run as root", and the sink saw no connection. As another user: the same directory makes a connection (control), and the root case is printed as NOT RUN.
  - 8B-16: set the cap to 3. The second address 127.0.0.2 exists on Linux; on macOS that half is NOT RUN, as for 8A-20, and the unit test of B-01 covers the count per address.
  - 8B-18: `WB_TEST_NODE_CERT_TTL_SECONDS`, real daemon; exit code 4 and the output of `status`. Take a life longer than one heartbeat interval, so that the session is open when the certificate ends.
  - 8B-10 counts events after the restart and also shows that the sweeper works again after the grace.
  - T-16: one manual run of 10 idle minutes at default timings, recorded by the EM.
- **Conditions of the design review (2026-12-23), step 2.** Tests named `node_...`, since no criterion names them:
  - Message cap: a report of 17 entries of just under 4 KiB, each within its limits, is `protocol_violation` and the stored set stays; the same with 10 entries is stored (control).
  - Budget: heartbeat 60000, one node calls `FetchSecret` 22 times (`not_dispatched`), then gets `unavailable`; a second node is still answered. The calls go one after the other and within one minute.
  - Budget and serial: enroll a node again, use up the budget with the superseded certificate (the answers go from `certificate_superseded` to `unavailable`; a new connection for each call), then the current certificate still connects, gets `Welcome` and its heartbeat is stored.
  - `check.sh`: build `wb-server` and `wb-daemon` without features in the default target directory (`cargo test` does not surely build both), then fail if one of them contains `WB_TEST_` or `WB_FAILPOINTS` (`grep -a`). Control: the two failpoints binaries must contain `WB_TEST_`, else the search proves nothing. This runs after B-02 is merged, because the daemon has no such variable before.
- Covers: 8B-01 to 18, the 30 s gap of 8A-36, and the test half of the root gap of 8A-35.

**B-04 Setting in the stack, and the root refusal in the Linux job**
- Owner: devops-engineer. Tier: standard. securityReview: true (a step that runs as root).
- Files: `compose.yaml`, `.env.example`, `deploy/README.md`, `.github/workflows/ci.yml`, `scripts/root-refusal-check.sh` (new), `scripts/pipeline-check.sh`, `scripts/stack-check.sh`.
- Do, setting: the compose and `.env.example` lines of 2.1. In `deploy/README.md`, next to the node port: two places per daemon, so raise the value above about 15 daemons behind one address; its sign; its cost (one client without a certificate can fill all places of a shared address, and 256 removes this protection); and that the `Enroll` limit of 10 per minute is then shared by all machines behind the address and has no setting.
- Do, root refusal: the `linux` job already runs as root in its container and drops to `wb` only for the "Check" step. So no `sudo`, no new permission and no new job. After "Check", one step calls `scripts/root-refusal-check.sh`:
  1. Exit 1 unless the uid is 0 and `/.dockerenv` or `GITHUB_ACTIONS` shows a throwaway container, so nobody runs it as root on a workstation by mistake.
  2. Find the test binaries `n_enroll` and `n_channel` that "Check" built (`target/debug/deps`, newest file without extension). Build nothing: no `cargo` runs as root. A missing binary is a failure.
  3. Run `t8a35_...` and `t8b13_...` with `--nocapture`. Each must report exactly 1 passed test and print its marker line of 2.15. Anything else is a failure, also when no test matches.
  4. The script and its step stay free of `cargo`, secrets and database variables (condition of the design review, 2026-12-23).
- The local copy of the job (`stack-check.sh linux`) runs the script after `linux_check_cmd`, so it can be proved on the Mac before any push. In `pipeline-check.sh`, add the script to the file lists of 4A-30 and of the check near line 1070. 4A-13 still holds: the step contains no `cargo` gate.
- This amends `docs/specs/WB-004-tasks.md` 2.13 and the check 4B-20: one more command after the one written there, which itself does not change.
- Depends on B-03 for `t8b13_...`: the work starts in B1, but the script and its CI step are merged with or after B-03 step 2, because a missing test is a failure.
- Covers: the setting of 8B-16 in the stack; 8A-35 and 8B-13 as real root.

C-01 is cut in two (2026-12-23). The reason: two critical changes of different kinds, permissions and SQL on one side, locks and time rules on the other, each with its own security review; and the tests of 11 criteria can turn green after the first. C-02 and C-03 step 1 wait for neither. The cost is one line of `admin.rs` that C-01b adds later. `enroll.rs`, `guard.rs` and `policy.rs`, named here before, need no change; `pki.rs` needs one field (C-01b).

**C-01a Activate, disable, enable; store functions of part C**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-store/src/nodes.rs`, `crates/wb-store/tests/store_nodes.rs`, `crates/wb-server/src/node_gateway/admin.rs`, `crates/wb-server/src/api/{nodes,mounts,error}.rs`, `crates/wb-server/src/api/dto.rs` (only the `#[allow(dead_code)]` of `ActivateNodeRequest` goes), `crates/wb-server/src/api/planned-routes.txt` (three rows go, `MAX_PLANNED` 32 in `mounts.rs`).
- Do: the store functions (with the three new fields of `NodeAccept`) and the three functions of `admin.rs` of 2.17, the routes of 2.8. `update_node_enabled` exists since A-01. T-15: a disable by a holder of `node.revoke` on a node its owner disabled replaces `disabled_by` and is audited, without a second event. `admin::disable` is one task with `within_limit`. Store tests with two connections: disable against heartbeat, disable against re-enrollment, two disables at once (one event). No change of C5 (2.8).
- Covers: 8C-01 to 05, 07, 10, 11, 13, 14, 27, 28.

**C-01b Node channel: node lock, duplicates, reuse, renewal**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/node_gateway/{session,service,layer,mod,pki,renew}.rs` (`renew.rs` is new; `pki.rs` only for `not_before` in `NodeIdentity`; the unit test in `mod.rs` that expects `UNIMPLEMENTED` changes), and one call of `recheck` in `admin.rs`.
- Do: 2.17 whole, 2.10 and the lines "from C-01b" of 2.7 and 2.13. Build the node lock first; duplicate detection relies on it (condition from the code review of B-01: today two `Hello`s at once can commit in one order and enter the map in the other).
- ADR-0027 takes effect with this task; M4 needs it.
- Conditions of the reviews of part B, all in 2.10, 2.13 and 2.17: budget, place and accept check for `RenewCertificate`; `certified` after the accept check; `node.cert_refused` gives its slot back; the `time_limit` line without the log window.
- Unit tests: the five named in the tables of 2.17; two `Hello`s at once end with the map and `last_boot_id` naming the same session; a disable committed while a `Hello` waits for the row closes that session; a node lock that is held past the limit gives `unavailable` and is free again; `RenewCertificate` over the budget and without a place takes no connection.
- Unit tests from the security review of the design (heartbeat 5000):
  - attack A: S past half of its life renews to T; T then gets `bad_request` and the row is unchanged;
  - attack B: after S renewed to N, S gets `session_unsettled` inside the interval and the row still names N; after the interval it gets a certificate;
  - a renewal without an open session on its connection gets `session_unsettled`, and one with the previous certificate after use still disables;
  - calls that use up the budget of S do not end the open session of the daemon, and its late message disables the node also over the session budget;
  - `recheck` with a node lock that stays held signals after the limit; a failed check ends the session with `unavailable`;
  - a stream with `SupersededAfterUse` that ends without `Hello` leaves one `node.cert_refused`;
  - with the budget of S used up from address A, `Connect` and `Hello` with S from address B are still judged, and disable the node if T was used;
  - a heartbeat with S on an unmarked session after T was used gets `unavailable`, the connection closes, one `node.cert_refused` exists and the node is enabled; the next `Hello` with S disables it;
  - the exception of rule (d): bytes held back on the older connection with the same boot id get `unavailable`, the connection closes and the node stays enabled; after this refusal, the same boot id with S on a new connection disables the node; another boot id on the older connection disables too.
- The boot id appears in no log line, event or audit record.
- Covers: 8C-06, 09, 12, 16, 18 to 24, 29 to 31.

**C-02 Daemon: renew, stop, re-enroll**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/Cargo.toml` (feature `verify` of `x509-parser`; `Cargo.lock` if it changes), `crates/wb-daemon/src/{main,renew,session,enroll,state,failpoint}.rs`. `renew.rs` is new. `identity.rs` needs no change: `store`, `recover` and `lock_enroll` are used as built.
- Do: "Renewal in the daemon, step by step" and "A swap that is interrupted" of 2.11, and `session_unsettled` of 2.7. In `session.rs`: `Node::open` also returns the `Channel`, the identity of `Node` can change, the hash in `Report` is owned, and one new `Next` that connects again at once. `replaced()` keeps comparing with the identity in use, so after a renewal with the new one. In `enroll.rs`: the code that makes key and CSR and that checks a certificate against a key is shared with `renew.rs`.
- Unit tests with the fake server, which gets a `RenewCertificate`: a busy lock skips; an identity replaced meanwhile exits 1 and is unchanged (8C-33); the second `Connect` has the new certificate and the same boot id, and no call after it has the old one; `session_unsettled` keeps the session and is tried again; `status` shows `connected` after a swap; a certificate for another key, one signed by another CA and one that ends no later than the one in use (one case each) change nothing on the disk; `bad_request` keeps the session and is tried again at the next check, not at once; an old stream that ends with `unavailable` right after the renewal answer causes no wait, no `connecting` in `state.json` and no line about a next attempt; a refusal with a foreign text prints only our fixed text; a swap cut at each point of 2.11.
- `enroll --force` replaces the identity whatever `state.json` says, and removes that file (built in A-05); with an ordinary token the machine becomes a new node (8C-32).
- The boot id stays in memory and in `Hello`: no file, log line or `status` line shows it (2.17 rule (d)).
- Security condition (security-reviewer, 2026-12-22): the renewal call and the reconnect after it use `pinned_verifier` over the stored `ca.pem` and `.identity()`, never `.ca_certificate()` (2.6).
- Covers: 8C-08, 12, 15, 17, 22, 24, 25, 32, 33.

**C-03 Acceptance tests of part C**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/n_lifecycle.rs` (new), `crates/wb-acceptance/tests/{n_gateway,n_channel,b_routes,w_static}.rs`, `crates/wb-acceptance/tests/support/{daemon,node_client}.rs`, `scripts/check.sh` (step 2).
- **Step 1, merged before C-01a.** Five tests assert what part C changes. Make them true for both behaviors:
  - `b_routes.rs` `t3b24_...`: exactly 32 mounted rows, now "at least 32". `w_static.rs` `t5a16_...`: exactly 35 planned rows, now "at most 35". The comparison of the served rows with `planned-routes.txt` stays exact, so nothing is lost meanwhile.
  - `n_gateway.rs` 8A-36: the 255 connections are certified by accepted calls (`FetchSecret`) and not by an unknown path. One node has 140 calls per minute at heartbeat 1000, so use two nodes.
  - `n_gateway.rs` `node_a_connection_without_a_certified_request_...`: take out the part that says an unknown path certifies.
  - `n_channel.rs` `certified()` (8B-16): use `FetchSecret` too.
  - 8A-23 needs no change, against what this file said before: its connections are certified by `FetchSecret`. The 16 KiB test needs none either: its body of zeros does not decode, so `RenewCertificate` never reaches the CSR.
- **Before C-01b lands, qa can write** the bodies of all 32 tests and the helpers of 2.15 against 2.7, 2.8 and 2.17. 8C-01 to 05, 07, 10, 11, 13, 27 (with a row disabled by SQL) and 28 can turn green after C-01a.
- **Step 2:** all green; `b_routes.rs` and `w_static.rs` exact again (35 mounted, `MAX_PLANNED` 32); a connection that only calls an unknown path is closed after 30 s; `wb8_parts="a b c"` with id 26 of part C left out by name until part D, as 8A-28 is.
- Do: one test per id except 8C-26. How the harder ones are proven:
  - 8C-06: a session of `node_client` at heartbeat 10000 that sends nothing after the disable; closed in under 10 s with `node_disabled`.
  - 8C-08 checks a marker file under `spool/` is untouched, since the spool arrives in part D.
  - 8C-11 reads the state from the answer of `enable`: a personal node with no daemon turns `unreachable` at the next sweep, which is correct.
  - Every client that renews (8C-16, 18, 19, 20, 21, 22, 29) holds an open session on that channel and waits half of the test life first: a life of 30 s, so renew after 15 s and up to 15 s are left for the use of S. The life must be the same at the enrollment and at the renewal. 8C-30 and 8C-09 need no wait, because their refusal comes before the rule of half-life; 8C-30 asserts `session_unsettled`.
  - 8C-21: the renewal with the previous certificate comes on a new connection without `Hello`. 8C-20 and 8C-29 use another boot id than the session that used the new certificate.
  - 8C-20, 8C-29: `Connect` with the `Hello` in the request stream. 8C-20 reads the refusal and the status, 8C-29 the audit record. A call without `Hello` is refused and disables nothing.
  - 8C-22: with `daemon.renew_discard` the node gets at least two `node.cert_renewed` records and stays `online`; started again without it, the daemon renews and connects. S still ends at its own end, so use a life of 60 s: due at 40 s, a new certificate about once per heartbeat interval, and time left for the restart. Between two of them the daemon can get `session_unsettled`, also for three intervals after the restart; both are correct.
  - 8C-23, 8C-30, 8C-31: `node_client`, two or three boot ids, heartbeat 5000. Open each connection right before its `Hello`: a `Hello` on a connection older than that of the open session is refused (2.17 point 8). In 8C-31 the third `Hello` comes at about 4 s and the message of the first session at about 6.5 s, so it is late only when counted from the first replacement.
  - 8C-24 kills the daemon while it is sending, five times. What the kernel still holds is chance; the unit test of C-01b is the exact proof.
  - 8C-15 to 8C-17: `WB_TEST_NODE_CERT_TTL_SECONDS=30`, so a renewal after about 20 s. 8C-25: a life of 10 s, waited out before the start.
  - 8C-33: an ordinary token, not a re-enrollment token. With the second the server refuses the old certificate first and the daemon ends with exit 4, so the renewal never falls due.
- Covers: 8C-01 to 25, 27 to 33.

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
- Files: `crates/wb-proto/src/lib.rs` (step 0 only), `crates/wb-server/src/node_gateway/{ingest,session,mod}.rs` (`ingest.rs` is new), `crates/wb-store/src/events.rs`, `crates/wb-store/tests/store_events.rs`. `service.rs`, `layer.rs` and `enroll.rs` need no change.
- **Step 0, merged alone before D-01 and D-02 go on:** `pub use prost::Message;` in `wb-proto/src/lib.rs`. Neither binary has `prost` of its own; both need `encode_to_vec`, the daemon and the tests also `decode` and `encoded_len`. No `Cargo.toml` and no `Cargo.lock` changes, so the two tasks share no file.
- Do: the server half of 2.18. In `session.rs`: `Hello.spool_streams` in `read`, the placeholder quota and the taken boot id in the `Hello` transaction, `EventBatch` in `drive`, the room of the answer channel, `quarantine_flood` in `End::refused`. In `mod.rs`: `MAX_STREAM_MESSAGE` 65,544. `CommandReceipt` stays `protocol_violation`.
- Unit tests: those named in 2.18; an event of exactly 65,536 bytes passes and one message of 65,545 does not; 501 events, no event, two streams, a gap inside the batch and number 0 are `protocol_violation`; a batch that crosses 1,000; a flooded node whose old certificate still disables it; a new boot id while the stream window is full and no session is open is accepted, and its batch gets `Rejected (stream_quota)`; the boot id appears in no log line, event payload or audit record.
- Unit tests from the security review of part D (heartbeat 5000): for each quota, a second process says `Hello` while the filling session is open; it is accepted, creates no row, and a late message of the first session disables the node. With the placeholder quota full, the same `Hello` without an open session is refused. A batch whose commit fails gives its audit slots back. A batch that reaches exactly 1,000 is acknowledged whole, leaves one record and ends the session. A number of `i64::MAX` + 1 and a `stream_id` that is no UUID are `protocol_violation`; an upper-case `stream_id` is answered in its parsed form. More than 1,200 batches without a new event end the session, also when they are spread over two sessions of the node. A stop while a batch waits for a place ends the session at once.
- Security condition (design review of part B, 2026-12-23, HIGH): no cap above 64 KiB before the events are counted in the encoded bytes. The security-reviewer accepts the 8 bytes of 2.18 and nothing above them.
- Covers: 8D-01, 04 to 07, 10, 11, 8C-26.

**D-02 Daemon spool**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/{spool,session,identity,failpoint,main}.rs` (`spool.rs` is new). `identity.rs`: `spool/` in `start_checks`, and `sync_dir`, `present`, `check_dir` become `pub`. `enroll.rs`, `renew.rs` and `state.rs` need no change; `status` prints no new line.
- Do: the spool of 2.14, the daemon half of 2.18, the two test variables in `failpoint.rs` (its scan of the other files gets `spool.rs`). In `session.rs` a message after `Welcome` no longer always ends the session: the three answers are handled, everything else ends it as today.
- File work is synchronous on the one thread of the daemon. `ponytail:` one `fsync` per append and one delete per segment; M3 moves it off the thread when workers share the loop, the reading at the start included, so that SIGTERM works during a slow start.
- Security conditions (2026-12-23), all in 2.14: `node_id` as a UUID before any use in a path; the rename target, segments and stream directories without following links; delete by name, never recursively. One unit test each: a `node_id` with `../`, a rename target that is a dangling link, a segment that is a link, a FIFO or mode 0644, a foreign file in a drained directory.
- Changes from the reviews (2026-12-23), built and accepted, one unit test each:
  - an ack above the last readable number, three cases: an old stream damaged at its second record, an old stream whose last records are cleanly missing, and the own stream. The session stays, the next stream is sent, no file is deleted, health is `degraded`; the own stream then refuses an append;
  - a rewind, with a number below, at and above the acknowledged one: the stream is held, no file is deleted;
  - segment names with the numbers 0 and 2^62 + 1 are foreign files;
  - a cut-back that removes a new segment syncs the directory, and a failure closes the own stream.
- Unit tests: those named in 2.18; a hook event passes `event_from_proto` as a daemon event; damage in the middle, a missing segment, a record of another stream; a full disk through a spool cap; no answer within the time ends the session; an unknown reason holds; the fake server of `session.rs` gets scripted answers to a batch.
- Covers: 8D-01 to 03, 08, 09, 11, 8C-26.

**D-03 Acceptance tests of part D**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/n_spool.rs` (new), `crates/wb-acceptance/tests/n_common/mod.rs`, `crates/wb-acceptance/tests/n_lifecycle.rs` (step 1), `crates/wb-acceptance/tests/support/{daemon,node_client}.rs`, `scripts/check.sh` (step 2).
- **Step 1, merged before D-02.** One test of today turns red: 8C-08 makes `spool/` with the mode of the umask, and the new start check refuses it. Make it 0700; the marker file stays, as a foreign file. Nothing else was found by reading: no test asserts the whole data directory after `run`, the report of 17 entries is still over the cap, an empty `EventBatch` and `CommandReceipt` stay `protocol_violation`, `Welcome.acks` stays empty, there is no new route. The unit tests of the daemon that change with it belong to D-02 (`failpoint.rs`, fake server).
- **Before D-01 and D-02 land, qa can write** all 12 bodies and the helpers against 2.14 and 2.18: a batch of invented events for `Session` (`node_client.rs`), `spool_files()` and a writer of one half record (`daemon.rs`), and `Connect` in the fake control plane of `n_common/mod.rs`: `Welcome`, record every message with its encoded length, answer batches or not. 8D-04 to 07 and 10 need only D-01; 8D-08 and 09 only D-02.
- **Step 2:** all green; `wb8_parts="a b c d"`, and `c26` leaves the list of exceptions.
- How the harder ones are proven. Every wait ends on a line or a file of the daemon, or on an answer to the test client, never on a time:
  - 8D-01, 8D-02: relay `cut`, `run` with the hook, wait for `test events are in the spool`. 8D-02 then kills it, sees the segments still there, and starts it again without the hook. After `restore` wait for `all events of the spool are stored`; then read the rows, and for 8D-02 that the old directory is gone.
  - 8D-03: as 8D-02; between kill and start, cut the last segment in the middle of its last record. One event fewer is stored.
  - 8D-06: node A stores 3 events first. Three cases for B: `Hello` with the boot id of A, A's stream declared and sent, and sent without a declaration. Then A sends number 4 and gets its ack. A fourth: A has connected and has no event.
  - 8D-07: a known text in the payload; it is in no column, log or audit record. The placeholder has the SHA-256 of the event.
  - 8D-08, 8D-09: the fake control plane, because the server stores no `health` in M2 and sees no batch size from outside. 8D-08: a cap of 200,000 bytes, events of 1,000 bytes up to about 85 percent, no answers. 8D-09: once 600 small events, once 20 events of 60,000 bytes; assert that no batch exceeds 500 events or 1 MiB, and that all arrive. With the cap of 65,544 bytes a batch of hook events is full before it has 500, so this test does not reach that limit. Only very small events do: unit tests of D-02 `a_batch_holds_at_most_500_events_and_fits_the_message_limit` (`spool.rs`) and `old_streams_are_sent_by_age_and_removed_when_acknowledged` (`session.rs`).
  - 8D-10: insert 1,000 placeholders as the owner with `recorded_at` 59 min 40 s ago, open a session **before** that insert, then send one event. The rows cannot be changed later (append-only). After the final status of that session a `Hello` at once is refused; after the 20 s one is accepted. No other session of the node may be open, or the `Hello` is accepted (2.18). One audit record.
  - 8D-11: insert 20 daemon streams as the owner; one node per case, so that no session of the first is open in the second. Case 1, `node_client`: a declared stream gets `Rejected`, no row. Case 2, the daemon with the hook, a new process: it connects, its own stream gets `Rejected`, and its segments are unchanged; wait for its fixed line about the held stream.
  - 8C-26: events in the spool with the relay cut, stop, `enroll --force` with a re-enrollment token, start.
  - Keep every test below 1,000 placeholders per node, except 8D-10: the 1,000th ends the session.
- Covers: 8D-01 to 11, 8C-26.

**Order of part D.** D-01 step 0 and D-03 step 1 first, both small. Then D-01, D-02 and the bodies of D-03 at the same time; no file has two owners. D-03 step 2 last.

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
| 8A-28 | A-02 | `scripts/stack-check.sh` only; `check.sh` leaves id 28 out of its expected list |
| 8A-29, 8A-30 | A-04 | A-06 `n_gateway.rs` |
| 8B-01, 8B-05, 8B-07, 8B-08, 8B-11, 8B-12 | B-01, B-02 | B-03 `n_channel.rs` |
| 8B-02, 8B-04, 8B-06, 8B-10, 8B-14 | B-01 | B-03 `n_channel.rs` |
| 8B-03, 8B-09 | B-02 | B-03 `n_channel.rs` |
| 8B-13 | B-02 | B-03 `n_channel.rs`; as real root by B-04 `scripts/root-refusal-check.sh` in the Linux job |
| 8B-16 | B-01, B-04 | B-03 `n_channel.rs` (second address on Linux only), B-01 unit test |
| 8B-17 | B-01 | B-03 `n_channel.rs` |
| 8B-18 | B-01, B-02 | B-03 `n_channel.rs` |
| 8C-01, 8C-02, 8C-03, 8C-04, 8C-05 | C-01a | C-03 `n_lifecycle.rs` |
| 8C-07, 8C-10, 8C-11 | C-01a | C-03 `n_lifecycle.rs` |
| 8C-06, 8C-09 | C-01b (8C-06 also C-01a) | C-03 `n_lifecycle.rs` |
| 8C-08, 8C-15, 8C-17, 8C-25 | C-02 | C-03 `n_lifecycle.rs` |
| 8C-12, 8C-22, 8C-24 | C-01b, C-02 | C-03 `n_lifecycle.rs`; 8C-24 also a unit test of C-01b |
| 8C-13, 8C-14 | A-04, C-01a | C-03 `n_lifecycle.rs` |
| 8C-16, 8C-18, 8C-19 | C-01b (re-enrollment of 8C-19: A-04) | C-03 `n_lifecycle.rs` |
| 8C-20, 8C-21, 8C-23 | C-01b | C-03 `n_lifecycle.rs` |
| 8C-26 | D-01, D-02 | D-03 `n_spool.rs`; accepted with part D |
| 8A-31, 8A-35 | A-05 | A-06 `n_enroll.rs`, A-05 unit tests |
| 8A-32 | A-01, A-04 | A-06 `n_enroll.rs` |
| 8A-33 | A-01 | A-06 `n_gateway.rs` |
| 8A-34, 8A-36 | A-04 | A-06 `n_gateway.rs` |
| 8A-37 | A-08, A-09 | A-06 `n_gateway.rs` (variable and file cases); `scripts/stack-check.sh` (environment case) |
| 8A-38 | A-08 | A-06 `n_gateway.rs`, A-08 store test |
| 8B-15 | B-01 | B-03 `n_channel.rs` |
| 8C-27, 8C-28 | A-01, C-01a; the cause comes from C-01b | C-03 `n_lifecycle.rs` |
| 8C-29, 8C-30, 8C-31 | C-01b | C-03 `n_lifecycle.rs` |
| 8C-32, 8C-33 | C-02 | C-03 `n_lifecycle.rs` |
| 8D-10, 8D-11 | D-01 (8D-11 also D-02) | D-03 `n_spool.rs`; rows of the last hour are inserted by SQL |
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

Total: 38 + 18 + 33 + 11 + 54 = 154 ids.

## 5. Risks and who verifies them

| Risk | Verified by |
|---|---|
| The probe of 2.6 must never complete a handshake or send data; no accept-all verifier may be reachable elsewhere | security-reviewer, 8A-17 |
| CA key: only encrypted at rest, never logged; loss of the master key means every node re-enrolls (ADR-0026) | security-reviewer, 8A-02, 8A-27 |
| The layer is fail closed; the off switch exists only in a failpoints build | security-reviewer, 8A-21, CI-11 |
| The layer does not check the serial of any call: `RenewCertificate` must run the accept check under the row lock before it issues | security-reviewer, 8C-09, 21, 22 |
| An automatic disable by somebody without the current or previous key, or of a node enrolled again elsewhere | security-reviewer, 2.17 rule (d) and its unit test |
| A disable that misses a `Hello` in progress, or a node lock that is never given back | code-reviewer and security-reviewer, 2.17 rules (a) and (b), unit tests of C-01b |
| A swap on the daemon that ends with the old certificate after the new one was used | code-reviewer, 2.11, unit tests of C-02 |
| False `node.duplicate_session` after a kill (buffered messages, a relay that releases late). The settling interval of 2.12 reduces it and does not remove it. The cost is an admin "Enable" | code-reviewer, 8C-23, 24 |
| Lock order and one event per transition | code-reviewer, store tests with two connections |
| An enrolled node floods placeholders or streams: capped at 1,000 and 20 per hour in D-01 | security-reviewer, 8D-10, 11 |
| A copy of the certificate fills a quota to hide from the detection of duplicates. A `Hello` is never refused for a quota while a session is open; the placeholder lockout by a copy that leaves is a residual, to be solved or accepted before M4 | security-reviewer, 2.18, unit tests of D-01 |
| An event is deleted on the daemon before the server has committed it, or two streams wait for each other | code-reviewer, 2.18 (a) and (f), 8D-01, 02, 04 |
| Event content reaches a log, or the spool is open to others | security-reviewer, 2.18 (g), 8D-07 |
| Many nodes send after an outage and take the pool | code-reviewer, 2.18 (e) |
| "Enable" puts a cloned identity back to work | security-reviewer, 8C-27, 28 |
| A token on the page is a credential for one hour | security-reviewer, 8E-19 to 21, 44 |
| A crash between key and certificate writes would lose the node identity | code-reviewer, `identity.new` swap, 8C-22 |

**Security review of the part B design: accepted with conditions by the security-reviewer on 2026-12-23; the EM accepts all of them.** One HIGH (message cap), two MEDIUM (budget and places; places per daemon) and the LOW ones are now conditions of B-01 to B-04 and D-01. Also accepted: a replaced session waits the whole ceiling, `state.json` never says `pending`, and two copies of one identity are not detected before C-01, on condition that there is no release and no hosted use before part C is accepted and that M4 needs C-01. No condition needs a new acceptance criterion.

**Security review of the code of B-01 and B-04: accepted by the security-reviewer on 2026-12-23 with one condition** (reported by the EM): the budget is keyed by node id and serial (2.13), built in B-01 and tested in B-03. All conditions of the design review for these two tasks are met in the code. The message cap stays at 64 KiB: each worker thread holds at most one decoded message, so the peak is about 30 MB times the number of threads (calculated, not measured). One further condition goes to C-01 (`certified` after the accept check). The condition on the budget is met in the code (`session.rs:70` and `:219`, 2026-12-23); its acceptance test is part of B-03.

**Security review of the code of B-02: accepted by the security-reviewer on 2026-12-23** (reported by the EM), with four low findings that are being fixed. The reviewer agrees that a TLS alert never stops the daemon (2.7).

**Security review of the part C design: accepted with conditions by the security-reviewer on 2026-12-23; the EM accepts all five.** One HIGH (renewal with a stolen certificate, 2.10), two MEDIUM (held-back bytes, 2.17 rule (d); budget of a session, 2.13), two LOW (2.17; 2.11 step 4). They are conditions of C-01a, C-01b, C-02 and C-03. Second review on the same day: the security-reviewer agrees with the two additions of the architect ("no open session" in 2.10 step 3, condition 2 of the exception), with the answer `unavailable` (2.17 point 7 and rule (d)) and the budget per address (2.13, MEDIUM); the EM accepts. The PM approved the exception of rule (d) on 2026-12-23 ("Duyệt lần 30"). The design of C-01b is closed, with nothing open.

**Reviews of the code of C-01a and of C-02 (2026-12-23, reported by the EM):** the security-reviewer and the code-reviewer accept both. Their findings were fixed by the backend engineers, and both reviewers accept the fixes (2026-12-23). `enable` and `activate` read the rights of the caller again without `FOR KEY SHARE` on the user: accepted by the security-reviewer, because of the lock order of 2.10 (`app_user` before `execution_node`). What the reviews changed in this file: 2.7 (`certificate_superseded`, for M4), 2.8, 2.10, 2.11, 2.17 and the open items before hosted use.

**Reviews of the code of C-01b (2026-12-23, reported by the EM):** the security-reviewer and the code-reviewer accept it. Two rules against disabling an honest node came out of the code review (2.17 points 8 and 9). The security-reviewer agreed to their text; they are being built and are not reviewed yet as code. The PM is told of point 8 with the acceptance request.

**Security review of the part D design (2026-12-23, reported by the EM):** one HIGH (a quota at `Hello` hides a copy), one MEDIUM (batches that store nothing), the rest LOW. The EM accepts all; they are in 2.13, 2.14, 2.18, D-01 and D-02. Second review on the same day: the security-reviewer releases the quotas with two required changes, both in 2.18: the stream quota never refuses a `Hello` (decided by the PM, 2026-12-24), and the window of 1,200 belongs to the node. The reviewer agrees to two additions of the architect: `node.quarantine_flood` is windowed, and the batch above the 1,200 is answered before the session ends.

**Reviews of the code of D-02 (2026-12-23, reported by the EM):** the security-reviewer and the code-reviewer accept it with changes, which the engineer builds now: an ack above the last readable number is damage on every stream, a rewind never acknowledges or deletes, the range of segment names, the sync after a cut-back (2.14, 2.18, D-02). Two residuals are in 2.14; one case joins PH-04 (section 8). Both reviewers accept the fixes (2026-12-23).

**Reviews of the code of D-01 (2026-12-23, reported by the EM):** the security-reviewer and the code-reviewer accept it as built, without a stream check at `Hello` (2.18, decided by the PM, 2026-12-24). For the PM before M4: the placeholder lockout that can be repeated every hour, and PH-04 (section 8).

The design review of part B looked at:
1. The accept check: present in every handler and first in every transaction that stores; the order disabled, expired, serial; an expired or replaced certificate on a session that stays open (2.7, 2.10).
2. Closing: the list of 2.7, the 1 s after the first refusal, the wake of an idle connection.
3. The places per address: given back on every path, no growth of the map, the /64 rule, and what a shared address means (2.1, 2.13).
4. Time and load: one lease without a message or `Hello`; one message at a time; the pool of the database when many sessions send, and when an enrolled node repeats `FetchSecret`, which now reads the node row each time.
5. `Hello` and capabilities as untrusted input: the rules of 2.12, what reaches the log, `jsonb` and the page.
6. Two copies of one identity before C-01: they replace each other without detection. Part B is not released without part C; confirm that this is acceptable between the two.
7. The lock order of 2.10 with `Enroll`, the session and the sweeper, and one event per change.
8. The failpoint `node.auth_layer_off` with `Connect`: no identity, no session.
9. The daemon: only `pinned_verifier`; no text of the server on the terminal; content and mode of `state.json`; exit code 4 decided by the local clock.
10. The step that runs as root (B-04): only binaries built in the same job, no secret, no new permission.

## 6. Gates, disk and CI time

Cannot run on the dev machine: the Linux x86_64 job; a second loopback address on macOS (8A-20, 8B-16). The cases for the root user run in the Linux job from B-04 on, and locally only in the container of `stack-check.sh linux`. What does not run is reported as not run. AT-02 is only partly covered: real isolation profile, `AdapterHealth` and the reference scenario on an N-1 daemon need M3 and M4.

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
| C5 | additive, regenerated in A-01 and again in A-08 (two condition texts): `change-procedure.md` entry 4 |
| C6 | none; no new migration |

Part D (checked 2026-12-23): C1 to C6 do not change. `wb-proto/src/lib.rs` gets one re-export, which is no part of C1.

Documents changed with this design: ADR-0026 and ADR-0027; AT-02 and FJ-5 in `docs/p0/10`; 02 §6.2; 04 §10 (spool bytes; no ADR, since 04 already decided the structure); 08 §2, §10 and §12; the default of `WB_GRPC_ADDR` in 01 §9.1; `change-procedure.md` entry 4.

**Criteria approved after the design** (PM, 2026-12-23, `docs/p0/00-gaps.md` "Duyệt lần 27"): 8B-16, 8B-17, 8B-18 and 8C-33. Their text is in the spec; they count in the 154.

**Shared address, decided with 8B-16.** Behind Docker port publishing or an L4 edge, all daemons can reach the server from one address. The cap per address is therefore a setting, `WB_NODE_CONNECTIONS_PER_ADDRESS` (2.1). Not chosen: trusting a forwarded address (PROXY protocol), which needs a trusted-edge setting and a parser before TLS.

For later tickets (note 2026-12-24: WB-009 takes over the service units, the `pki_ca` revoke and, in the list "Open, before hosted use" below, the limits of the sweeper, `statement_timeout`, `tcp_user_timeout`, the whole checkout and ingest. Designed in `docs/specs/WB-009-tasks.md`, not built; each item stays open until its part is accepted. launchd gets a daemon flag, not a wrapper):
- Taken over by WB-009 part A: the one that writes the service units of `wb-daemon` (systemd and launchd, `docs/p0/01` §3; deferred in `docs/specs/WB-004.md`). A unit must not restart the daemon on exit codes 3 (disabled) and 4 (must enroll again). systemd has `RestartPreventExitStatus=3 4`. To check for launchd: `KeepAlive` is believed to tell only success from failure, so it may need a small wrapper. The unit also needs a restart delay of some seconds, because `run` exits 1 at once while an `enroll` waits at its prompt. After `enroll --force` beside a running daemon, exit 4 leaves the service stopped, so the operator text must say to start it again.
- The next migration that is opened anyway revokes UPDATE and DELETE on `pki_ca` from `wb_app` (LOW, older than this work). The operator step of ADR-0026 for a lost key uses the owner role, so it still works.
- A ticket that adds archiving of an organization or workspace disables the nodes of that scope in the same transaction.

To check first, because no shell was available: `rcgen` features and licences of new crates; whether ADR 0026 or 0027 is taken on another branch; the login predicate for a disabled user; free disk; how `tonic` 0.14.10 sets a handshake timeout and accepts a wrapped listener for the connection cap.

**Time limits of database work, as built (2026-12-23, after the security review of the spawned tasks).** The accept check, the token work of `Enroll` and the throttled record each have a limit of 20 s inside their task. `admit` and `Enroll` then answer `unavailable`, and the place is free again. The pool checks a connection before it hands it out (`Verified`, limit 5 s), so a connection with an unanswered query is discarded; the cost is one round trip per checkout for the whole server. The 5 s apply to each connection, not to the whole checkout. The 20 s of `Enroll` start when it has a place, so a caller can wait longer than the 30 s of the daemon, and its task can still commit and use up the token. When the limit cuts a `COMMIT`, the enrollment may hold although the client got `unavailable`; a retry with the same token gets `token_refused`.

Open, before hosted use or before a database on another host, whichever comes first (accepted until then by the security-reviewer, 2026-12-23):
- A time limit for the writes of a session and for the sweeper. The session part is built by C-01b (2.17); the sweeper stays open. Session writes share the pool of 16 connections with the HTTP API, so when the network to the database goes silent, 16 waiting heartbeats can block the whole server. A sweeper that hangs marks no node `unreachable`.
- A `statement_timeout` for the role of `serve`, so that discarded connections do not pile up in Postgres. It ends lock waits, but it does not help when the network is silent. For that case `tcp_user_timeout` in `db.rs` works on Linux only, so a limit in the server is needed as well. Corrected 2026-12-24: `db.rs` sets neither value today; WB-009 part B adds both, per connection and not on the role.
- One limit for the whole checkout around `pool.get()` in `Db::client`, and all idle connections discarded when a check times out. Today 16 silent connections are tried one after another, about 80 s.
- Before hosted use behind a proxy (security review of the part C design, 2026-12-23): a thief behind the same address as the daemon (same machine, NAT, or a proxy before the listener) can still use up the budget of S, keep a disconnected daemon out, renew and hold the node undetected (2.17, residual). Trace: the log cause `budget` and a `node.cert_renewed` the daemon did not ask for.
- Before hosted use (security review of C-01a, 2026-12-23): a certificate holder with very many addresses can keep the 4 places busy, so that other daemons get `unavailable` (2.17, residual). Trace: the log cause `busy`.
- Measure the size of the budget map before hosted use (2.13; the bound there is calculated).
- Ingest (part D) joins the items on database limits above: up to 4 more connections can hang for 20 s. `statement_timeout` matters more, because a batch that is cut can go on in Postgres.

Conditions from the security review of the part D design (2026-12-23):
- M3, before the first real event: redaction before the write to the spool (04 §10).
- M4, before anything is dispatched: PH-04 (a copy that also has the boot id) and the placeholder lockout that is repeated every hour (2.18, residual) are solved, or accepted by the PM. PH-04 includes this case: a thief with the boot id who takes numbers first can make the daemon delete events that were never stored as its own, because the server answers them as duplicates. Trace: `event.integrity`.

Condition of M4 (security review of the part C design, 2026-12-23): before anything is dispatched, `Enroll` calls `recheck` after its commit, so that a session with the replaced certificate ends at once and not at its next message. For the same ticket, agreed in the security review of C-01a: once the daemon calls `FetchSecret` or `UploadArtifact`, `SupersededAfterUse` there is answered with `unavailable`, nothing is served, `node.cert_refused` is written and the connection closes (2.7), else the real daemon would exit 4 before its `Hello` can disable the node.

Conditions of C-01b (LOW, both reviewers; written into 2.10 and 2.17 on 2026-12-23): `node.cert_refused` gives its slot back when the limit cuts the write (`session.rs`, call `record_refusal` and log its error), so that the next refusal is recorded. The `time_limit` line at the end of `admit` is written without the log window, so that a lost record always leaves a trace.
