# WB-001 part A: task split

Spec: `docs/specs/WB-001.md` (approved by the PM on 2026-12-15 with every recommended default). This file covers part A only; part B is `docs/specs/WB-002.md`. Written by solution-architect, 2026-12-15.

Where this file differs from the spec's "Work packages by owner", this file wins.

Subagents cannot start other subagents, so the EM runs the waves in order. Within a wave every task touches files no other task touches. A task that finds it needs a file owned by another task, or a new dependency, stops and reports to the EM. It does not edit the file.

## 1. Waves

| Wave | Tasks (run in parallel) | Starts when |
|---|---|---|
| W0 | EM edits to `.claude/README.md` (section 7); tech-researcher verifies the crate pins (section 2.1) | now |
| W1 | B-01 workspace skeleton; D-01 toolchain pin, throwaway Postgres script, check command | W0 done |
| W2 | B-02 state machines, entities, error catalogue (C2); B-03 domain event schema (C3); B-04 policy snapshot and command (C4, C2); B-05 proto (C1); B-06 migration 0001 and runner (C6); Q-01 CI-01 checks | W1 merged locally |
| W2b | B-02b, B-03b, B-04b, B-05b, B-06b: apply the W2 decisions of section 9 (task list in 9.7) | W2 done |
| W3 | B-07 proto/domain conversions; B-08 OpenAPI (C5); Q-02 domain tests; Q-03 proto checks; Q-04 migration tests | W2b done |
| W4 | Q-06 conversion tests; Q-07 OpenAPI tests | W3 done |
| W5 | First Q-05 freeze checker. Then the review fix tasks of section 10.4 (W5a domain, migration and scripts; W5b proto, conversions and tests; W5c server, baseline bless and the remaining tests, plus the EM decision D44 of section 10.5). Then A-1 (architect): freeze record with the hashes Q-05's live test prints after the fixes, change procedure, fold decisions into `docs/p0`. Then the EM runs `scripts/check.sh`, and code-reviewer and security-reviewer read every diff | W4 done |

## 2. Contracts

Every later task depends on these. A change to a contract goes through the EM to the architect.

### 2.1 Workspace, toolchain, dependencies

- Root `Cargo.toml`: `[workspace]` with `resolver = "3"`, `members = ["crates/*"]` and `exclude = ["spikes"]`; `spikes/sp-03-tonic-tls` has its own `[workspace]`. `[workspace.package]`: `edition = "2024"`, `rust-version = "1.88"`, `publish = false`. Every third-party crate is pinned once in `[workspace.dependencies]`; crates use `dep.workspace = true`.
- `rust-toolchain.toml`: channel `1.99.0`, components `rustfmt` and `clippy`, profile `minimal`.
- `Cargo.lock` is committed. Only B-01 creates or changes `Cargo.toml` files and `Cargo.lock`. B-01 declares every dependency that wave 2 to wave 4 need, including dev-dependencies, so later tasks never touch them.
- The nine members and their kinds. Library crates: `wb-domain`, `wb-proto`, `wb-store`, `wb-workflow`. Binary crates: `wb-server`, `wb-daemon`, `wb-worker`, `wb-fake-agent`. Test-only library: `wb-acceptance` (an empty `src/lib.rs` and a `tests/` directory).
- Internal edges declared now. The set equals the allowed edges of `docs/p0/02` §3 exactly:
  - `wb-proto` and `wb-store` depend on `wb-domain`.
  - `wb-workflow` depends on `wb-domain` and `wb-store`.
  - `wb-server` depends on `wb-domain`, `wb-proto` (feature `grpc`), `wb-store` and `wb-workflow`.
  - `wb-daemon` depends on `wb-domain` and `wb-proto` (feature `grpc`).
  - `wb-worker` depends on `wb-domain` and `wb-proto` (no `grpc`).
  - `wb-domain`, `wb-fake-agent` and `wb-acceptance` have no internal dependency.
- Third-party dependencies at M0. The tech-researcher confirms the exact versions in W0. Without that report, B-01 takes the newest versions that build on 1.88 and lists them in its report.

  **W0 result (tech-researcher, 2026-12-15, crates.io; EM decisions on its conflicts).** Exact pins: `serde` 1.0.230, `serde_json` 1.0.157, `sha2` 0.11.3, `uuid` `~1.26` (newest 1.29 needs Rust 1.89; `serde` feature only in `wb-domain`, add `v4`/`v7` only where a task needs them), `time` 0.3.55, `prost`/`prost-types`/`prost-build` 0.14.6, `pbjson`/`pbjson-types`/`pbjson-build` 0.9.0, `protox` 0.10.0, `tonic`/`tonic-prost`/`tonic-prost-build` `=0.14.10`, `tokio-postgres` 0.7.19, `tokio` 1.54.2, `utoipa` 5.5.0. Decisions:
  - `sha2` 0.11 digests do not implement `LowerHex`: write hex with a per-byte `{:02x}` loop (same output as `{:x}`; replace every `{:x}` instruction below).
  - `utoipa` extension maps (`x-permission`, `x-permission-condition`) are a `HashMap`, so key order is random: B-08 serialises the document to `serde_json::Value`, sorts keys explicitly, then pretty-prints (A-28 depends on it).
  - `tonic` default features pull `axum` transitively. Keep the spike's feature set (defaults plus `tls-ring`) for `wb-proto/grpc`; "no axum" in `wb-server` means no direct dependency (CI-01 checks direct edges). B-01 reports `cargo tree` for `wb-server`.
  - `pbjson-types` adds `chrono` (alloc), `bytes` and `base64` to the `wb-worker` tree: allowed, B-01 lists them. B-05 maps well-known types with `extern_path(".google.protobuf", "::pbjson_types")`; if `tonic_prost_build` lacks `extern_path`, B-05 reports to the EM.
  - MSRV of transitive crates is unverified: B-01 proves `cargo +1.88.0 check --workspace --all-targets` if that toolchain is installed (`rustup toolchain list`), otherwise reports it as skipped.
  - JCS crate (`serde_jcs` 0.4.0) is NOT adopted; keep the hand-written sort of 2.7.
  - `wb-domain`: `serde` (derive), `serde_json`, `sha2`, `uuid` (serde), `time` (serde, formatting, parsing). No async runtime, DB or gRPC crate.
  - `wb-proto`: `prost` 0.14, `prost-types` 0.14, `pbjson`, `pbjson-types` (protobuf JSON mapping, version compatible with prost 0.14), `serde`, `serde_json`, `uuid`, `time` (for ID and timestamp conversion). Optional `tonic` =0.14.10 and `tonic-prost` =0.14.10. Build dependencies: `protox` 0.10, `prost-build` 0.14, `pbjson-build`, and an optional `tonic-prost-build` =0.14.10. Feature `grpc = ["dep:tonic", "dep:tonic-prost", "dep:tonic-prost-build"]`, so that a build without `grpc` pulls no `tonic*` crate at all. Fallback if pbjson does not support prost 0.14: `prost-reflect` with its serde feature, decided by the EM in W0.
  - `wb-store`: `tokio-postgres` (features `with-serde_json-1`, `with-uuid-1`, `with-time-0_3`, added by the EM after B-01; no TLS feature at M0), `serde_json`, `uuid`, `time`, `tokio` (rt), `sha2`. Dev-dependency: `tokio` (macros, rt-multi-thread).
  - `wb-server`: `utoipa` 5 (no axum integration at M0), `serde`, `serde_json`.
  - `wb-acceptance` dev-dependencies: `serde_json`, `sha2`.
  - Nothing else. In particular: no `axum`, `tonic` or `tokio` in `wb-server` yet; no `thiserror`; no `hex` (use `format!("{:x}", digest)`).

### 2.2 Module layout (files created by B-01; later tasks fill them and never edit `lib.rs` or `mod.rs`)

`crates/wb-domain/src/`:
- `lib.rs`: `pub mod ids; pub mod values; pub mod entity; pub mod state; pub mod error; pub mod command; pub mod event; pub mod policy;`
- `ids.rs`: complete in B-01.
- `values.rs`: complete in B-01.
- `state/mod.rs`: complete in B-01. It declares `pub mod run; pub mod task; pub mod execution;` and defines the four state enums of 2.4 plus `RowId`, `Step` and `TransitionError`, so that B-02, B-03, B-06 and B-08 all use the same names. B-01 leaves `run.rs`, `task.rs` and `execution.rs` empty.
- `entity.rs`, `error.rs`, `command.rs`, `event.rs`, `policy.rs`: empty in B-01.

Dependencies inside `wb-domain` in W2 run in one direction only:
- `event.rs` (B-03) uses `ids`, `values` and the `state` enums.
- `command.rs` and `policy.rs` (both B-04) use `ids` and `values`.
- `entity.rs` (B-02) uses `ids`, `values` and the `state` enums, and holds JSON documents (`content`, `payload`, `input`) as `serde_json::Value`.

No W2 task waits for another.

`crates/wb-proto/src/lib.rs`: B-05 owns it; it must declare `pub mod convert;` with an empty `convert.rs` for B-07.

`crates/wb-store/src/lib.rs`: B-06 owns it. `crates/wb-server/src/main.rs` and `crates/wb-server/src/api/`: B-08 owns them. The other binaries keep the B-01 stub `fn main() {}`.

### 2.3 Value types (`wb_domain::values`, B-01; frozen as part of C2)

- `NodeKind` serialises as `personal` or `shared`. `IsolationProfile` serialises as `process` or `container`. `CredentialMode` serialises as `cli-login` or `api-key`. Each type has `as_str()`, `FromStr` and serde, and any other string is an error.
- `AgentFrameworkId(String)` accepts exactly `^[a-z][a-z0-9-]{0,62}$`: a lowercase letter first, then lowercase letters, digits or hyphens, at most 63 characters (OQ-12). It has `parse`, `as_str` and serde through `parse`. Migration 0001 uses the same regular expression in a `CHECK` on `agent_framework.id`.
- IDs (`wb_domain::ids`): one newtype over `uuid::Uuid` per entity and support table of `docs/p0/07` §3, plus `StreamId`, `EventId`, `CommandId`, `WorkerId`, `BootId`. Each ID has:
  - `from_uuid(Uuid) -> Self` and `as_uuid(&self) -> Uuid`;
  - `FromStr` (any UUID text) and `Display` (lowercase hyphenated);
  - serde as that string.

  The domain never generates an ID (no clock, no randomness).

### 2.4 State machines (`wb_domain::state`; enums and `state/mod.rs` B-01, transition functions B-02; C2)

- State names, used by serde and by the migration's `CHECK` constraints, are the `docs/p0/05` names in snake_case:
  - `WorkflowRunState`: `created`, `validating`, `ready`, `running`, `completed`, `failed`, `cancelled`.
  - `WorkflowTaskState`: `pending`, `running`, `waiting_for_approval`, `retrying`, `suspended`, `completed`, `failed`, `skipped`, `cancelled`.
  - `AgentExecutionState`: `created`, `queued`, `assigned`, `running`, `waiting`, `completed`, `failed`, `cancelled`.
  - `RunSubState` (05 §2): `suspended`, `waiting_for_approval`, `retrying`, `waiting_for_execution`. An empty sub-state is `Option::None` in Rust and SQL `NULL`.
- Each module (`run`, `task`, `execution`) exports the following. `{State}`, `{Trigger}` and `{Guard}` are that machine's types.
  ```rust
  pub const ROWS: &[RowId];                          // every row id of the table, lettered variants separate: "T9(a)", "E10(c)"
  pub fn transition(from: Option<{State}>, trigger: {Trigger}, guard: &{Guard})
      -> Result<Step<{State}>, TransitionError>;     // from = None only for R1, T1, E1
  ```
- `state/mod.rs` defines `pub type RowId = &'static str;`, `pub struct Step<S> { pub to: S, pub row: RowId }` and `pub enum TransitionError { NoRow, GuardFailed { row: RowId } }`.
- `{Guard}` is a plain struct with public fields and `Default`. It holds the facts the guard column of `docs/p0/05` needs, for example fence current, cancel flag, budget left or idempotent. The function is pure: no IO, no clock, no randomness (CI-07 applies at M1).

### 2.5 Event schema (`wb_domain::event`, B-03; C3)

- `StreamKind`: `worker`, `daemon`, `run`, `node`.
- `EventType` has 28 variants, one per row of `docs/p0/06` §4. `as_str()` returns the names of that table (`EXECUTION_STARTED`, ...), which are the values of `platform_event.event_type`.
- `EventPayload` is an enum with one variant per `EventType`. `NODE_HEARTBEAT` is never stored (D-03): `PlatformEvent::new` rejects it, and its payload exists only for the proto `Heartbeat` conversion.
- The envelope struct has the fields of `docs/p0/06` §2, with `Option` where §2.1 makes a field optional.
- `pub fn PlatformEvent::new(envelope, payload, kind: StreamKind) -> Result<PlatformEvent, EventError>` is the only constructor. It rejects:
  - a field present or missing against the table of §2.1;
  - an event type not allowed on that stream kind (the "Stream" column of §4);
  - a payload variant that does not match `eventType`;
  - a value outside the closed vocabularies: `TASK_REJECTED.reason` (7 values) and `EXECUTION_PROGRESS.kind` (`turn`, `usage`, `policy.denied`, where `policy.denied` is allowed only on `daemon`). For `EXECUTION_CANCELLED.confirmed`, `false` is allowed only on the `run` stream.
- Closed vocabularies are Rust enums in the domain and `string` fields in proto, so the stored JSON shows the `docs/p0/06` words (for example `"reason":"capacity"`).
- `EXECUTION_FAILED.error.code` is a `String` in C3, not `ErrorCode`. Stored events must stay readable when the catalogue grows, and this keeps `event.rs` independent of `error.rs`. Only its format is checked: lowercase dotted (`^[a-z][a-z0-9_]*(\.[a-z0-9_]+)*$`).
- W2 decisions D1 and D2 (section 9.1) extend this contract: `new` also rejects the pure per-event rules listed in D2, and `EXECUTION_FAILED.reason` is a format-checked `String`.

### 2.6 Command (`wb_domain::command`, B-04; C2)

- `CommandType`: `DISPATCH_TASK`, `CANCEL_EXECUTION`, `STOP_WORKER`, `RESOLVE_APPROVAL`, `UPLOAD_ARTIFACT`. `as_str()` returns these names, which are the values of `command.command_type`.
- `Command` carries the envelope of `docs/p0/06` §7.1 (`nodeId`, `executionId`, `fence` per D-17) and a payload enum. It has four variants; `UPLOAD_ARTIFACT` has no payload in P0, and constructing it is an error.
- W2 decision D7 (section 9.2): `executionId` and `fence` are required on the envelope of all four commands and are not repeated in the domain payloads; `CANCEL_EXECUTION.reason` is the closed `CancelReason` (`user`, `timeout`).

### 2.7 Policy snapshot (`wb_domain::policy`, B-04; C4)

```rust
pub struct PolicySnapshot { /* every field of docs/p0/08 §3, camelCase in JSON, schemaVersion = 1 */ }
impl PolicySnapshot {
    pub fn from_json(bytes: &[u8]) -> Result<Self, PolicyError>;   // unknown field = error; runs validate; does not check hash
    pub fn validate(&self) -> Result<(), PolicyError>;              // rules of 08 §3 the types do not state (D6)
    pub fn canonical_json(&self) -> Vec<u8>;    // RFC 8785 (JCS), hash field excluded: the hash input, not parsed back
    pub fn to_json(&self) -> Vec<u8>;           // stored and sent form: JCS of the whole document, hash included
    pub fn compute_hash(&self) -> String;       // "sha256:" + lowercase hex of SHA-256(canonical_json)
    pub fn hash_matches(&self) -> bool;         // hash == compute_hash(); the daemon checks it
    pub fn sealed(self) -> Self;                // sets hash = compute_hash()
}
pub struct PolicyLayer { /* rule fields of 08 §3, every field Option; None = layer does not constrain */ }
pub fn merge(layers: &[PolicyLayer]) -> PolicyRules;   // pure; rules of 08 §3 and §4
```

- Canonical JSON sorts object keys explicitly, recursively, by UTF-16 code units. It must not rely on `serde_json::Map` order, because a crate enabling `serde_json/preserve_order` anywhere in the workspace would silently change the hash.
- C4 contains no floating-point fields. Timestamps use one fixed RFC 3339 UTC form documented in `policy.rs`; the A-25 vector freezes it.

### 2.8 Proto (`proto/workbench/node/v1/`, B-05; C1)

- One package, `workbench.node.v1`, holds every file, including the worker IPC.
- Suggested files: `gateway.proto` (service and transport messages), `event.proto` (envelope, `EventType`, 28 payloads), `command.proto` (envelope, `CommandType`, 4 payloads), `artifact.proto`, `worker_ipc.proto`.
- Service `NodeGateway` has exactly `Enroll`, `RenewCertificate`, `Connect`, `UploadArtifact` and `FetchSecret`, with the shapes of `docs/p0/06` §13. A comment marks `Poll` and `Report` as reserved names. `wb-proto` must not define them as RPCs.
- Naming:
  - Each payload is called `<EventType in PascalCase>Payload`, for example `NodeRegisteredPayload` or `EventsDiscardedPayload`. `NODE_HEARTBEAT` is the transport message `Heartbeat`.
  - Command payloads are `DispatchTaskPayload`, `CancelExecutionPayload`, `StopWorkerPayload` and `ResolveApprovalPayload`.
  - Enum values carry the enum prefix: `EVENT_TYPE_EXECUTION_STARTED`, `COMMAND_TYPE_UPLOAD_ARTIFACT`. The first value is `<PREFIX>_UNSPECIFIED = 0`.
- Worker IPC: message `WorkerIpc` with a oneof whose field names are the frame names of `docs/p0/04` §4.2 in snake_case: `hello`, `start`, `cancel`, `resolve_approval`, `event`. Their message types are prefixed `Ipc` (`IpcHello`, `IpcStart`, `IpcCancel`, `IpcResolveApproval`), because `Hello` already exists in `DaemonMessage`. The `event` frame carries `PlatformEvent`.
- `wb-proto` public API:
  ```rust
  pub mod pb { /* generated workbench.node.v1 types, with pbjson serde impls */ }
  pub const FILE_DESCRIPTOR_SET: &[u8];     // encoded google.protobuf.FileDescriptorSet of proto/
  // feature "grpc": pb::node_gateway_server / node_gateway_client, generated with build_transport(false)
  pub mod convert;                          // filled by B-07
  ```
- `build.rs` compiles with `protox` (no `protoc`). It reads `CARGO_FEATURE_GRPC` to decide whether to generate service code.
- Wire types:
  - IDs are `string`, holding the lowercase hyphenated UUID.
  - Times are `google.protobuf.Timestamp`; the stored JSON form is RFC 3339.
  - `sequence`, `fence` and `attempt` are `uint64`.
  - The stored payload JSON is part of C3, so these choices are frozen with it. Its exact form is W2 decision D8 (section 9.3).

### 2.9 Proto lint rules (CI-05 without `buf`, OQ-8 (b); checked on `FILE_DESCRIPTOR_SET`)

- L1: syntax `proto3`.
- L2: package `workbench.node.v1`, and file names `workbench/node/v1/<lower_snake>.proto`.
- L3: message, enum, service and RPC names are PascalCase.
- L4: field and oneof names are lower_snake_case.
- L5: enum values are UPPER_SNAKE_CASE and prefixed with the enum name in UPPER_SNAKE_CASE. The value 0 is `<PREFIX>_UNSPECIFIED`.
- L6: no `required` field, and no field number in 19000 to 19999.
- L7: no RPC named `Poll` or `Report`.
- Not applied: `buf`'s RPC request and response naming rule. `Connect` and `UploadArtifact` use the message names of `docs/p0/06` §13.

Breaking rules, comparing the committed baseline to the current descriptor:
- No message, enum, service or RPC is removed.
- No field number changes name, type, label or oneof membership, and no field disappears without its number becoming `reserved`.
- No enum value number changes or disappears.
- No RPC changes its request type, response type or streaming mode.
- Adding a message, field, enum value or RPC is allowed.

### 2.10 Proto and domain conversions (`wb_proto::convert`, B-07)

```rust
pub fn event_from_proto(e: pb::PlatformEvent, kind: StreamKind) -> Result<wb_domain::event::PlatformEvent, ConvertError>; // calls PlatformEvent::new
pub fn event_to_proto(e: &wb_domain::event::PlatformEvent) -> pb::PlatformEvent;
pub fn heartbeat_from_proto(h: pb::Heartbeat) -> Result<wb_domain::event::Heartbeat, ConvertError>;
pub fn heartbeat_to_proto(h: &wb_domain::event::Heartbeat) -> pb::Heartbeat;
pub fn command_from_proto(c: pb::Command) -> Result<wb_domain::command::Command, ConvertError>;
pub fn command_to_proto(c: &wb_domain::command::Command) -> Result<pb::Command, ConvertError>; // fallible: input must parse as AgentExecutionInput (D8)
pub fn payload_to_json(p: &EventPayload) -> serde_json::Value;          // protobuf JSON mapping (lowerCamelCase), what platform_event.payload stores
pub fn payload_from_json(t: EventType, v: serde_json::Value) -> Result<EventPayload, ConvertError>;
```

`wb-store` never sees proto types (the edge is forbidden). It receives `serde_json::Value`.

### 2.11 Migration runner and Postgres (B-06, D-01; C6)

```rust
// crates/wb-store/src/lib.rs re-exports these from crates/wb-store/src/migrate.rs
pub struct Migration { pub version: u32, pub name: String, pub sql: String }
pub fn embedded() -> Vec<Migration>;                     // include_str! of crates/wb-store/migrations/NNNN_<slug>.sql
pub async fn migrate(owner_url: &str) -> Result<MigrateReport, MigrateError>;   // = migrate_with(owner_url, &embedded())
pub async fn migrate_with(owner_url: &str, migrations: &[Migration]) -> Result<MigrateReport, MigrateError>;
pub struct MigrateReport { pub applied: Vec<u32>, pub already_applied: Vec<u32> }
pub enum MigrateError {
    Connect(String),
    ChecksumMismatch { version: u32, recorded: String, current: String },
    UnknownVersion { version: u32 },                    // DB has a version this binary does not know
    Sql { version: u32, sqlstate: Option<String>, message: String },   // version 0 = a runner step outside any migration (lock, tracking table, tracking read); D15
}
```

- The file is `crates/wb-store/migrations/0001_baseline.sql`. The checksum is the lowercase hex SHA-256 of the exact file bytes.
- Algorithm, in this order:
  1. Take session advisory lock `pg_advisory_lock(0x7762_5f6d_6967_7261)` on one connection.
  2. Run `CREATE TABLE IF NOT EXISTS schema_migration (version integer PRIMARY KEY, name text NOT NULL, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())`.
  3. Compare every recorded row with `migrations`. A mismatch returns `ChecksumMismatch` and a recorded version the binary does not know returns `UnknownVersion`, both before anything is applied.
  4. Apply each missing version in its own transaction, together with its tracking row.
  5. Unlock.
- Migration files contain no `BEGIN` or `COMMIT`. The lock is released when the connection closes, so a crash cannot leave it held. `wb-store` exposes no `tokio_postgres` type (`docs/p0/02` §5).
- Roles. These names are fixed in 0001 and therefore frozen:
  - The owner is whichever role runs `migrate`. It owns the database and is not a superuser. It may create `citext`, which is a trusted extension, as the database owner, which needs Postgres 15 or newer.
  - `wb_app` is the application role. 0001 grants it DML on every table of 07 §3. On `agent_definition`, `workflow_definition` and `agent_execution` it gets no `DELETE` (D45 for `agent_execution`). On `platform_event`, `audit_record` and `execution_policy_snapshot` it gets only `SELECT` and `INSERT`; on `schema_migration` it gets only `SELECT`. It gets no DDL and owns nothing. (Note 2026-12-24: migration 0002 of WB-009 revokes `UPDATE` and `DELETE` on `pki_ca`, so `wb_app` has only `SELECT` and `INSERT` there.)
  - 0001 fails with a clear error if `wb_app` does not exist. The operator, the compose file (M1) or the D-01 script creates it.
- Immutability triggers (`BEFORE UPDATE OR DELETE` raising an error):
  - They sit on `platform_event`, `audit_record` and `execution_policy_snapshot`.
  - Triggers on `agent_definition` and `workflow_definition` allow only `archived_at` to change.
  - The break-glass exception of 08 §12a is not in 0001. It comes with its own later migration, which is an additive change.
- 0001 creates exactly the 28 tables of 07 §3.1 to §3.7: `organization`, `workspace`, `project`, `app_user`, `user_session`, `membership`, `execution_node`, `node_capability`, `enrollment_token`, `pki_ca`, `node_project_consent`, `agent_framework`, `agent_definition`, `workflow_definition`, `workflow_run`, `workflow_task`, `workflow_timer`, `approval`, `agent_execution`, `execution_policy_snapshot`, `worker_instance`, `event_stream`, `platform_event`, `command`, `evidence_artifact`, `secret_ref`, `secret_fetch`, `audit_record`.
- Enums are `text` with `CHECK`, using the values of 2.3, 2.4 and 2.6.
- Seed: the seven `agent_framework` rows, with only `claude-code` having `enabled = true` (OQ-13 (a)).
- Test environment (OQ-7 (a)). Production names `WB_DATABASE_URL` and `WB_MIGRATION_DATABASE_URL` stay for `wb-server` at M1. Tests read only these two names, so a test can never pick up a production-shaped variable:
  - `WB_TEST_OWNER_DATABASE_URL`: role `wb_owner`, which has `CREATEDB`.
  - `WB_TEST_APP_DATABASE_URL`: role `wb_app`.
- The test helper refuses to connect in these cases:
  - Either variable is missing.
  - The URL has no explicit port, or the port is 5432.
  - The host is not `127.0.0.1`, `localhost`, `::1` or a socket path.

  In every refusal case the test fails; it never skips.
- Each test creates its own database `wb_t_<pid>_<n>` owned by `wb_owner`, connects to it as owner or as app, and drops it at the end.
- Postgres pin for tests: major 17, minimum 15.

### 2.12 Throwaway cluster script (`scripts/pg-test-cluster.sh`, D-01)

- Subcommands: `start | stop | destroy | env`.
- Never uses the PM's cluster:
  - At start it unsets `PGHOST`, `PGPORT`, `PGDATA`, `PGUSER`, `PGDATABASE`, `PGPASSWORD` and `PGSERVICE`.
  - It calls binaries only by absolute path from `WB_PG_BIN` (default `/opt/homebrew/opt/postgresql@17/bin`) and checks that `postgres --version` reports major 17, or at least 15 when `WB_PG_BIN` is overridden.
  - It uses port `WB_PG_PORT` (default 54329) and refuses 5432.
  - It listens only on `127.0.0.1` and puts the Unix socket directory inside the data directory.
  - It stops by data directory (`pg_ctl -D`), never by process name.
- `WB_PG_DIR` defaults to `${TMPDIR:-/tmp}/wb-pg-test-54329`. `destroy` removes it only if a marker file written by `start` exists.
- Authentication is `scram-sha-256` with random passwords. `start` writes the superuser password file and `$WB_PG_DIR/env` with mode 0600, then:
  1. creates roles `wb_owner` (LOGIN CREATEDB) and `wb_app` (LOGIN);
  2. creates database `wb_owner` owned by `wb_owner`;
  3. prints `source $WB_PG_DIR/env`, which exports the two `WB_TEST_*` URLs.

### 2.13 The single check command (`scripts/check.sh`, D-01; OQ-5 (a))

Run from the repository root:

```
scripts/check.sh    # every check; takes no options
```

When the two `WB_TEST_*` variables are unset, the script sources `$WB_PG_DIR/env`. If they are still unset, it fails and names `scripts/pg-test-cluster.sh start`. It has no "skip the database" mode, because the spec requires the DB tests to fail, not skip.

Steps, stopping at the first failure:
1. `cargo fmt --all --check`.
2. `cargo clippy --workspace --all-targets -- -D warnings`.
3. `cargo check --workspace --all-targets` (A-01).
4. `cargo test --workspace` (A-02 to A-42).
5. `cargo run -q -p wb-server -- openapi | diff -u crates/wb-server/openapi.json -` (A-28).

The script exits non-zero on any failure. M1 wires the same command into `.github/workflows`.

### 2.14 CI-01 rules (Q-01; source of truth `docs/p0/02` §3; any edit to the rule table needs architect review)

- Internal edges: allowed = section 2.1, plus `wb-acceptance` may depend on the seven product crates. Any other edge of any kind (normal, build or dev) fails and names `from -> to`. That includes:
  - the 30 CẤM cells of the 02 §3 matrix;
  - any crate depending on `wb-acceptance` or `wb-fake-agent`;
  - any workspace member outside the nine.
- The Tauri row has no cases until `apps/desktop` exists. When it does, its allowed list is empty.
- Third-party rules check direct normal and build dependencies, and dev-dependencies of the product crates. `wb-acceptance` dev-dependencies are exempt.
  - Postgres client (`tokio-postgres`, `postgres`, `sqlx`, `diesel`, `deadpool-postgres`, `bb8-postgres`): only `wb-store`.
  - `tonic`: only `wb-proto`, `wb-server` and `wb-daemon`. It must also be absent from `cargo tree -p wb-worker -e normal,build`. The match is on the exact crate name `tonic`; `tonic-build` and `tonic-prost` count only where they are listed.
  - HTTP framework (`axum`, `actix-web`, `warp`, `rocket`, `poem`, `salvo`, `tide`): only `wb-server`.
  - HTTP client (`reqwest`, `ureq`, `isahc`, `surf`, `attohttpc`, `curl`, `hyper`, `hyper-util`): none in `wb-worker`, directly or in its normal tree.
- Checker shape, so that the scratch-change criteria test pure functions on mutated input:
  ```rust
  fn check(metadata: &serde_json::Value, worker_tree: &[String]) -> Vec<String>  // violations, each naming the edge or rule
  ```
  The live run feeds `cargo metadata --format-version 1` and `cargo tree -p wb-worker -e normal,build --prefix none --format {p}`.

### 2.15 Freeze record (A-1 writes it; Q-05 checks it)

- `docs/p0/contracts/freeze.json`:
  ```json
  { "procedure": "docs/p0/contracts/change-procedure.md",
    "contracts": [ { "id": "C1", "name": "...", "owners": ["docs/p0/06-event-protocol.md"], "status": "candidate",
                     "paths": ["proto/workbench/node/v1"], "sha256": "<64 lowercase hex>" } ] }
  ```
- Paths per contract:
  - C1: `proto/workbench/node/v1`, `crates/wb-proto/tests/baseline/workbench.node.v1.binpb`. Owners 06 and 04.
  - C2: `crates/wb-domain/src/{lib.rs, ids.rs, values.rs, entity.rs, error.rs, command.rs}` and `crates/wb-domain/src/state`. Owners 02, 05 and 09.
  - C3: `crates/wb-domain/src/event.rs`. Owner 06.
  - C4: `crates/wb-domain/src/policy.rs`. Owner 08.
  - C5: `crates/wb-server/openapi.json`. Owners 02 and 08.
  - C6: `crates/wb-store/migrations/0001_baseline.sql`. Owner 07.
- Hash:
  1. Expand each path to every regular file beneath it, recursively.
  2. Write each file as its repository-relative path with `/`.
  3. Sort the files by those paths, bytewise.
  4. Take the lowercase hex SHA-256 of the concatenation of `<path>\n<lowercase hex SHA-256 of file bytes>\n`.
- Checker shapes:
  ```rust
  fn check_freeze(repo_root: &Path, record: &serde_json::Value) -> Vec<String>  // A-41: names each artifact whose hash differs
  fn validate_record(repo_root: &Path, record: &serde_json::Value) -> Vec<String> // A-42
  ```
- `validate_record` checks every condition below:
  - There are exactly six entries, with ids C1 to C6, each once.
  - `owners` is non-empty, and each owner file exists under `docs/p0/`.
  - `status` is `candidate` or `frozen`.
  - `paths` is non-empty and each path exists.
  - `sha256` is 64 lowercase hex characters.
  - The procedure file exists and contains three headings: `## Additive only after G1`, `## Review by the owning section` and `## Spike-forced changes`.
- When the live check fails, it prints the computed hashes so the architect can update the record.

### 2.16 OpenAPI (B-08, Q-07; C5)

- `wb-server openapi` prints the document to stdout and exits 0. The document is OpenAPI 3.1 JSON, pretty-printed with 2 spaces, with a trailing newline, and byte-identical on every run.
- `wb-server` with no or unknown arguments prints usage and exits 2. M0 has no other subcommand.
- The committed copy is `crates/wb-server/openapi.json`.
- The route table lives in Rust (`crates/wb-server/src/api/routes.rs`, `pub const ROUTES: &[RouteSpec]`). The M1 router and CI-08 are built from this same table.
- Each operation has extension `x-permission` with exactly one rule label. It may also have `x-permission-condition`, a free text that copies the extra condition of `docs/p0/08` §2.
  - Labels are the permission names of 08 §2, plus four labels for 08 §2 rules that are not permissions: `public`, `authenticated` ("người dùng"), `node.owner` ("chỉ chủ node") and `metrics.bearer`. They name existing rules and add no permission.
- Error schema: `{ "error": { "code": string, "message": string, "field"?: string } }`. Error responses:
  - 400 on routes with a body;
  - 401 on every route except the `public` and `metrics.bearer` ones;
  - 403 on routes with a permission;
  - 404 on routes with a path parameter;
  - 409 on state-changing routes, per 02 §6.1.
- Full request and response bodies (OQ-12, C5 (a)): the AT-01 routes (1, 4 to 10 below) and the AT-16 routes (49, 51, 53, 59 to 61). Fields come from 07 §3 and 06 §2, in camelCase. Other routes declare a generic object body; adding a real schema later is an additive change.
- The exact set of (method, path, `x-permission`). `{scope}` rows are expanded to `organizations`, `workspaces` and `projects`, keeping `{id}`. 66 routes:

| # | Method and path | x-permission |
|---|---|---|
| 1 | POST /api/v1/auth/login | public |
| 2 | POST /api/v1/auth/logout | authenticated |
| 3 | GET /api/v1/me | authenticated |
| 4 | GET /api/v1/organizations | authenticated (condition: filtered by membership) |
| 5 | POST /api/v1/organizations | org.create |
| 6 | GET /api/v1/organizations/{orgId}/workspaces | scope.read |
| 7 | POST /api/v1/organizations/{orgId}/workspaces | org.manage |
| 8 | GET /api/v1/workspaces/{wsId}/projects | scope.read |
| 9 | GET /api/v1/projects/{projectId} | scope.read |
| 10 | POST /api/v1/workspaces/{wsId}/projects | project.create |
| 11, 12 | GET, POST /api/v1/users | user.manage |
| 13 | POST /api/v1/users/{userId}/disable | user.manage |
| 14 | POST /api/v1/users/{userId}/reset-password | user.manage |
| 15 to 17 | GET /api/v1/{organizations,workspaces,projects}/{id}/members | scope.read |
| 18 to 20 | PUT /api/v1/{organizations,workspaces,projects}/{id}/members/{userId} | member.manage |
| 21 to 23 | DELETE /api/v1/{organizations,workspaces,projects}/{id}/members/{userId} | member.manage |
| 24 | POST /api/v1/node-enrollments | node.enroll_personal (condition: kind `shared`, or re-enrolling a shared node, needs node.enroll_shared; re-enrolling a personal node only by its owner) |
| 25 | POST /api/v1/nodes/{nodeId}/activate | node.enroll_shared |
| 26 | GET /api/v1/nodes | node.read |
| 27 | GET /api/v1/nodes/{nodeId} | node.read |
| 28 | POST /api/v1/nodes/{nodeId}/disable | node.revoke (condition: or the node owner; writes disabled_by) |
| 29 | POST /api/v1/nodes/{nodeId}/enable | node.revoke (condition: or the node owner when disabled_by is the owner) |
| 30 | GET /api/v1/nodes/{nodeId}/trust-grants | node.owner |
| 31 | GET /api/v1/agent-frameworks | authenticated |
| 32 | GET /api/v1/projects/{projectId}/agent-definitions | scope.read |
| 33 | GET /api/v1/agent-definitions/{id} | scope.read |
| 34 | POST /api/v1/projects/{projectId}/agent-definitions | agent.edit |
| 35 to 37 | GET /api/v1/{organizations,workspaces,projects}/{id}/execution-policy | scope.read |
| 38 | PUT /api/v1/organizations/{id}/execution-policy | policy.edit (condition: organization scope admin only; D40, P-3) |
| 39, 40 | PUT /api/v1/{workspaces,projects}/{id}/execution-policy | policy.edit |
| 41 | GET /api/v1/provider-keys | secret.write |
| 42, 43 | PUT, DELETE /api/v1/provider-keys/{provider} | secret.write |
| 44 to 46 | GET, PUT, DELETE /api/v1/projects/{projectId}/git-credential | secret.write_project |
| 47 | GET /api/v1/projects/{projectId}/workflow-definitions | scope.read |
| 48 | POST /api/v1/projects/{projectId}/workflow-definitions | agent.edit |
| 49 | POST /api/v1/projects/{projectId}/workflow-runs | run.submit (Idempotency-Key header required; 202) |
| 50 | GET /api/v1/projects/{projectId}/workflow-runs | run.read |
| 51 | GET /api/v1/workflow-runs/{runId} | run.read |
| 52 | POST /api/v1/workflow-runs/{runId}/cancel | run.cancel |
| 53 | GET /api/v1/workflow-runs/{runId}/events | run.read |
| 54 | GET /api/v1/workflow-runs/{runId}/stream | run.read |
| 55 | POST /api/v1/workflow-tasks/{taskId}/resolve | task.retry_suspended |
| 56 | GET /api/v1/approvals | run.read |
| 57, 58 | POST /api/v1/approvals/{id}/grant, /reject | approval.decide |
| 59 | GET /api/v1/workflow-runs/{runId}/evidence | evidence.read |
| 60 | GET /api/v1/evidence/{evidenceId} | evidence.read |
| 61 | GET /api/v1/evidence/{evidenceId}/content | evidence.read |
| 62 | GET /api/v1/audit-records | audit.read |
| 63 | GET /api/v1/openapi.json | authenticated |
| 64, 65 | GET /healthz, GET /readyz | public |
| 66 | GET /metrics | metrics.bearer |

Local mode serves the same shapes (`docs/p0/08` §2: no bypass branch). At M0 nothing is served.

## 3. Tasks

Every task: read `docs/specs/WB-001.md`, this file and the `docs/p0` sections named in the task. Stay inside the listed files. Report the commands you ran with their output. A check you could not run is reported as skipped.

### W1

**B-01 workspace skeleton.** Owner `backend-engineer`. Tier `standard`. securityReview `true` (dependency set; the feature gate keeps `tonic` out of `wb-worker`).
- Files: `Cargo.toml` (root); `Cargo.lock`; `crates/{wb-domain,wb-proto,wb-store,wb-workflow,wb-server,wb-daemon,wb-worker,wb-fake-agent,wb-acceptance}/Cargo.toml`; `crates/wb-domain/src/{lib.rs,ids.rs,values.rs,entity.rs,error.rs,command.rs,event.rs,policy.rs}`; `crates/wb-domain/src/state/{mod.rs,run.rs,task.rs,execution.rs}`; `crates/wb-proto/src/lib.rs` (a one-line placeholder that B-05 replaces); `crates/wb-store/src/lib.rs` (placeholder, B-06 replaces); `crates/wb-workflow/src/lib.rs`; `crates/wb-server/src/main.rs` (placeholder, B-08 replaces); `crates/wb-daemon/src/main.rs`; `crates/wb-worker/src/main.rs`; `crates/wb-fake-agent/src/main.rs`; `crates/wb-acceptance/src/lib.rs`.
- Do:
  - Contracts 2.1, 2.2 and 2.3, plus the enums and types of `state/mod.rs` in 2.4.
  - The `grpc` feature of `wb-proto` exactly as in 2.1.
  - Inline unit tests in `values.rs` are allowed; the acceptance tests are Q-02's.
- Before handing over, run these and report their output:
  - `cargo tree -p wb-worker -e normal,build --prefix none --format {p}`, which must show no crate named exactly `tonic`;
  - `cargo tree -p wb-server -e normal`, which must show `tonic`.

  If feature unification leaks `tonic` into the worker, stop and report.
- Covers: A-01 and A-02 (made true), A-03 (made true). Proven by D-01 and Q-01.

**D-01 toolchain, Postgres script, check command.** Owner `devops-engineer`. Tier `critical`: it creates roles and starts a database server on the PM's machine, where another cluster runs on 5432. securityReview `true`: password files, port guard, stopping by data directory.
- Files: `rust-toolchain.toml`, `scripts/pg-test-cluster.sh`, `scripts/check.sh`.
- Do: contracts 2.1 (toolchain), 2.12 and 2.13. Both scripts use `#!/usr/bin/env bash` and `set -euo pipefail`, and pass `shellcheck` if it is installed (report if it is not).
- Run on this machine: `start`, `env`, `psql` as `wb_app` with `select 1`, `stop`, `destroy`. Prove that nothing touched port 5432.
- Covers: A-01 (step 3 of check.sh), A-28 (step 5), precondition P-1.

### W2

**B-02 state machines, entities, error catalogue (C2).** Owner `backend-engineer`. Tier `critical` (fence, lease and Suspended guards). securityReview `true`.
- Files: `crates/wb-domain/src/state/{run.rs,task.rs,execution.rs}`, `crates/wb-domain/src/entity.rs`, `crates/wb-domain/src/error.rs`.
- Do: contract 2.4 for every row of `docs/p0/05` §2 to §4, reading the full tables rather than summaries. Use the enums B-01 put in `state/mod.rs`; do not edit that file.
- `error.rs`: `pub enum ErrorCode` with `pub const ALL: &[ErrorCode]`, `as_str()` (the dotted code of `docs/p0/09` §1) and `retry_class() -> RetryClass`, using the classes of 09 §1.
- `entity.rs`: one struct per table of 07 §3, with fields from the column lists and types from 2.3 and 2.4.
- Covers: A-14, A-15, A-18 (code). Tests in Q-02.

**B-03 domain event schema (C3).** Owner `backend-engineer`. Tier `critical` (tenancy fields per stream kind, ADR-0015). securityReview `true`.
- Files: `crates/wb-domain/src/event.rs`.
- Do: contract 2.5, from `docs/p0/06` §2, §2.1 and §4. Each payload struct carries the fields of the §4 "Payload chính" column. Size limits (§10) are not validated here.
- Covers: A-21 and A-23 (rules), and the domain side of A-19 and A-20. Tests in Q-06.

**B-04 policy snapshot and command (C4, C2).** Owner `backend-engineer`. Tier `critical` (permission merge; the daemon checks the hash later; commands carry the fence). securityReview `true`.
- Files: `crates/wb-domain/src/policy.rs`, `crates/wb-domain/src/command.rs`.
- Do:
  - Contract 2.7, from `docs/p0/08` §3 and §4. `secrets` must stay empty: `from_json` accepts an empty array only (08 §3, SR-04).
  - Contract 2.6, from `docs/p0/06` §7. `DispatchTask` carries the `PolicySnapshot` and its hash.
- Covers: A-24, A-25, A-26 (code) and the domain side of A-22. Tests in Q-02 and Q-06.

**B-05 proto (C1).** Owner `backend-engineer`. Tier `critical`: the envelope fixes the fence and tenancy fields on the wire, the descriptor is the source of the per-method allowlist (SEC-26), and the request shapes of `Enroll` and `FetchSecret` become frozen. securityReview `true`.
- Files: `proto/workbench/node/v1/*.proto`, `crates/wb-proto/build.rs`, `crates/wb-proto/src/lib.rs`, `crates/wb-proto/src/convert.rs` (empty).
- Do: contracts 2.8 and 2.9, from `docs/p0/06` §2, §4, §7 and §13 and `docs/p0/04` §4.2. Follow `build_transport(false)` as SP-03 showed (`spikes/sp-03-tonic-tls/` as reference, not as a dependency). `cargo build -p wb-worker` must not compile `tonic`.
- Covers: A-07 to A-11 (code), and the base of A-12 and A-13. Tests in Q-03.

**B-06 migration 0001 and runner (C6).** Owner `backend-engineer`. Tier `critical` (Postgres migration, role grants, advisory-lock concurrency, tenancy foreign keys). securityReview `true`.
- Files: `crates/wb-store/migrations/0001_baseline.sql`, `crates/wb-store/src/lib.rs`, `crates/wb-store/src/migrate.rs`.
- Do: contract 2.11, from `docs/p0/07` §1 to §5 and §7.
  - Composite tenancy foreign keys (§2).
  - The cycles between `project` and `secret_ref` are closed with `ALTER TABLE ... ADD CONSTRAINT` after both tables exist.
  - `NULLS NOT DISTINCT` where §3 says so.
  - Every unique key, index, partial index and `CHECK` listed in §3.
- Test locally against the D-01 cluster. D-01 runs in W1, so the script exists.
- Covers: A-30 to A-40 (code). Tests in Q-04.

**Q-01 CI-01 checks.** Owner `qa-engineer`. Tier `standard`. securityReview `false`.
- Files: `crates/wb-acceptance/tests/ci01_deps.rs`.
- Do: contract 2.14. The rule table is a `const` in this file, with a header comment pointing to `docs/p0/02` §3. Feed the live run from `cargo metadata` and from the `cargo tree` command of 2.14, both started with `env!("CARGO")`.
- Tests:
  - A-02: the member set equals the nine.
  - A-03: the live skeleton passes.
  - A-04: a parameterised test over the 30 CẤM cells, each injected into the live metadata JSON; the output names the edge.
  - A-05: `wb-acceptance` or `wb-fake-agent` as a dependency of each product crate.
  - A-06: five cases. Postgres client outside `wb-store`; `tonic` outside the three allowed crates; `tonic` in the worker tree; HTTP framework outside `wb-server`; HTTP client in `wb-worker`.
- Covers: A-02, A-03, A-04, A-05, A-06.

### W3

**B-07 proto and domain conversions.** Owner `backend-engineer`. Tier `critical`: it is the parse path for untrusted node input carrying fence and tenancy fields; the rules themselves live in `PlatformEvent::new`. securityReview `true`.
- Files: `crates/wb-proto/src/convert.rs`.
- Do: contract 2.10. Every proto-to-domain path goes through the domain constructors. An unknown enum number, `*_UNSPECIFIED`, a missing required field, or a malformed UUID or timestamp is a `ConvertError`, never a panic.
- W2 decisions (section 9) that shape this task:
  - D7: `command_from_proto` rejects a missing envelope `execution_id` or `fence` (proto3 `optional`, absent), and a payload copy of `execution_id` or `fence` (`CancelExecutionPayload`, `StopWorkerPayload`, `ResolveApprovalPayload`, and `AgentExecutionInput` inside `DISPATCH_TASK`) that differs from the envelope; `command_to_proto` writes the payload copies from the envelope and rejects a `DISPATCH_TASK` input whose `executionId` or `fence` differs. `CancelExecutionPayload.reason` maps to `CancelReason`.
  - D8: `payload_to_json` is `serde_json::to_value` of the pbjson payload message and nothing else; `payload_from_json` is the reverse. Free-form fields (`Struct`, `Value`) convert through pbjson with no number rewriting, so numbers come back as `f64`; a non-finite number from the wire is a `ConvertError`. `DispatchTaskPayload.input` is the pbjson JSON of `AgentExecutionInput`; `command_to_proto` returns `ConvertError` when it does not parse as one.
  - D2: `EXECUTION_FAILED.reason` is a string passed through; the rules live in `PlatformEvent::new`.
- Covers: A-19 to A-23 (code). Tests in Q-06.

**B-08 OpenAPI (C5).** Owner `backend-engineer`. Tier `critical`: the route-to-permission map becomes frozen and feeds CI-08 at M1. securityReview `true`.
- Files: `crates/wb-server/src/main.rs`, `crates/wb-server/src/api/{mod.rs,routes.rs,dto.rs,openapi.rs}`, `crates/wb-server/openapi.json`.
- Do: contract 2.16. Generate `openapi.json` with the command; never edit it by hand. The DTOs for the full-body routes use the domain value and state types of 2.3 and 2.4.
- W2 decisions (section 9) that shape the DTOs:
  - D16: the run DTO (routes 49, 51) has `idempotencyKey` as a required string; the request still takes it from the `Idempotency-Key` header.
  - D8: the event DTO of route 53 is built from the stored row, never from pbjson JSON. `eventType` uses the 06 §4 names (`EXECUTION_STARTED`, not `EVENT_TYPE_...`); `sequence`, `fence` and `schemaVersion` are JSON integers; ids are lowercase UUID strings; `occurredAt` and `recordedAt` are RFC 3339 `date-time` strings; `source` is `{type, id}`; `payload` is an object with no declared schema, holding the stored D8 form. `disposition` is included as `accepted` or `fenced`; `quarantined` rows are never returned (07 §3.6).
- Covers: A-27, A-28 (code). Tests in Q-07.

**Q-02 domain tests.** Owner `qa-engineer`. Tier `standard`. securityReview `false`.
- Files: `crates/wb-domain/tests/{transitions.rs,values.rs,errors.rs,policy.rs}` and `crates/wb-domain/tests/fixtures/{policy_snapshot.json,policy_snapshot.canonical.json,policy_snapshot.sha256}`.
- Do:
  - A-14: transcribe every row of 05 §2 to §4 yourself, as a second pair of hands; the parameterised cases must also equal `ROWS`.
  - A-15: no-row pairs return `NoRow`.
  - A-16 and A-17: all accepted strings, plus rejected ones. Include an uppercase string, a leading digit, a trailing space, 64 characters and the empty string, and check that the seven A-39 ids parse.
  - A-18: the code-to-class table transcribed from 09 §1 equals `ErrorCode::ALL` and `retry_class`.
  - A-14 also covers D12: T11 and T12 (each trigger: execution Completed, execution failed with no retry, output rejected with no budget, `evidence_wait` fired, lease expired with no budget) from WaitingForApproval as well as from Running. The row count stays 34.
  - A-24: a fixture that sets every field of 08 §3. The round trip is `from_json(&s.to_json()) == s` (D4); also assert that `to_json()` without its `hash` member equals `canonical_json()`.
  - A-25: write the canonical file by hand per RFC 8785 and compute the vector with `shasum -a 256`. Changing each non-`hash` field changes the hash; changing `hash` does not.
  - A-26: one case per merge rule, plus the D5 cases: `shell.mode` most restrictive (deny > allowlist > approval); `repoAgentConfig` `allow` only when every setting tier says `allow`; a boolean `true` in one tier and unset in the others gives `Some(true)`, while an org `false` with a project `true` gives `Some(false)`.
- Covers: A-14, A-15, A-16, A-17, A-18, A-24, A-25, A-26.

**Q-03 proto checks.** Owner `qa-engineer`. Tier `standard`. securityReview `false`.
- Files: `crates/wb-proto/tests/descriptor.rs`, `crates/wb-proto/tests/proto_check.rs`, `crates/wb-proto/tests/baseline/workbench.node.v1.binpb`.
- Do:
  - `proto_check.rs` holds `fn lint(&FileDescriptorSet) -> Vec<String>` and `fn breaking(baseline, current) -> Vec<String>` per 2.9.
  - A-07: lint of the live descriptor is empty.
  - A-12: an in-memory mutation of the descriptor (remove a field; renumber a field) makes `breaking` non-empty.
  - A-13: adding a field with a new number keeps it empty.
  - The live breaking test compares the committed baseline to the current descriptor. `WB_BLESS_PROTO_BASELINE=1 cargo test -p wb-proto --test proto_check` rewrites the baseline; run it once now, after B-05b (W2b) has removed `StreamPosition.first_seq` (D9), so the baseline never contains it.
  - `descriptor.rs`:
    - A-08: the full method paths equal the five, and there is no `Poll` or `Report`.
    - A-09: 27 payload messages, plus `Heartbeat`, by the naming rule in 2.8.
    - A-10: the four command payloads, and `COMMAND_TYPE_UPLOAD_ARTIFACT` with no payload message.
    - A-11: `WorkerIpc` oneof names equal the 04 §4.2 frames.
- Covers: A-07 to A-13.

**Q-04 migration tests.** Owner `qa-engineer`. Tier `critical` (proves role grants and the concurrency rule). securityReview `true` (the connection guards protect the PM's own cluster).
- Files: `crates/wb-store/tests/migration.rs`, `crates/wb-store/tests/common/mod.rs`.
- Do: the helper and guards of 2.11.
  - A-30: check the 28 table names (not a count: `schema_migration` makes 29) and `server_version_num >= 150000`.
  - A-31: `migrate_with` with one byte changed returns `ChecksumMismatch`; the table list and the tracking rows are unchanged.
  - A-32: two `migrate` calls joined concurrently on a fresh DB give one tracking row; exactly one report has `applied == [1]` and the other has an empty `applied`.
  - A-33: 42501.
  - A-34: six cases, 42501.
  - A-35: the trigger error, and the row is unchanged.
  - A-36: 23503.
  - A-37: 23505.
  - A-38: 23505.
  - A-39 and A-40: the seed.
  - D16 and D17 (W2b): an insert of `project` without `created_by` and of `workflow_run` without `idempotency_key` answers 23502; a `worker_instance` row without `started_at`, `daemon_boot_id` and `isolation_profile` is accepted.
  - Missing variables fail the test with a message naming `scripts/pg-test-cluster.sh`.
- Covers: A-30 to A-40.

### W4

**Q-06 conversion tests.** Owner `qa-engineer`. Tier `standard`. securityReview `false`.
- Files: `crates/wb-proto/tests/convert.rs`.
- Do:
  - Samples follow the D8 normal form: numbers inside free-form JSON (`output`, `input.context`, ...) are floats (`1.0`, not `1`); `DispatchTaskPayload.input` is pbjson JSON of `AgentExecutionInput` (64-bit integers as strings, defaults omitted).
  - A-19: one sample per event type, round-tripped through proto binary. `NODE_HEARTBEAT` goes through `heartbeat_*`.
  - A-20: the 27 stored types, round-tripped through `payload_to_json` and `payload_from_json`. Also assert the D8 facts: lowerCamelCase keys, a 64-bit integer as a JSON string, `TASK_DISPATCHED.leaseExpiresAt` with `+00:00`, a default value omitted.
  - A-21: an unknown `reason`, an unknown `kind`, `policy.denied` on the worker stream, and `confirmed = false` on the worker and daemon streams; each is rejected.
  - A-22: the four commands, round-tripped. Also: a proto payload `execution_id` or `fence` that differs from the envelope is rejected, and so is a missing envelope `fence` (D7).
  - A-23: one broken envelope per stream kind, for example a `node` event with `workspaceId`; each is rejected. Also one case per D2 rule: `sequence` 0, `schemaVersion` 0, a wrong `correlationId`, a wrong `source.type`, a run-stream `TASK_DISPATCHED` without `executionId`, a worker-stream `EVIDENCE_CREATED` under `_daemon/` and a daemon one outside it, and a worker-stream `EXECUTION_FAILED` with `finalWorkerSeq`.
- Covers: A-19 to A-23.

**Q-07 OpenAPI tests.** Owner `qa-engineer`. Tier `standard`. securityReview `false`.
- Files: `crates/wb-server/tests/openapi.rs`.
- Do: run `env!("CARGO_BIN_EXE_wb-server") openapi`.
  - A-27: transcribe the 66 rows of 2.16 yourself from 02 §6.2 and 08 §2, then assert set equality of (method, path) and exactly one `x-permission` per operation.
  - A-28: the output is byte-identical to `crates/wb-server/openapi.json`, and two runs are identical.
- Covers: A-27, A-28.

### W5

**A-1 freeze record and docs.** Owner `solution-architect`. Docs only.
- Files:
  - `docs/p0/contracts/freeze.json` and `docs/p0/contracts/change-procedure.md`.
  - `docs/p0/06-event-protocol.md` §9: a pointer to the lint list in 2.9, plus the wire types of 2.8.
  - `docs/p0/07-schema-data-ownership.md` §5 and §7: role `wb_app`, `schema_migration`, runner choice.
  - `docs/p0/01-system-context-deployment.md` §8: Postgres 17.
  - `docs/p0/08-security-sandbox.md` §2 and `docs/p0/02-component-module-boundary.md` §6.2: the four rule labels and the `x-permission` / `x-permission-condition` extensions of 2.16. Mục 08 wins on conflict, so the labels must be written there before they are frozen in C5.
- The procedure states the following:
  - Before G1, the owning section reviews any change.
  - After G1, change is additive only (06 §9, 07 §7, 02 §6.1).
  - The owning section in the record reviews each change.
  - For a spike-forced change, the PM decides when it touches 05 or 06 and the architect decides otherwise. R1 to R4 are the reopen register.
  - An edit to the CI-01 rule table needs architect review.
  - The procedure explains how to update a hash.
- Status is `candidate` for all six contracts. The architect sets `frozen` when the PM accepts part A (G1, OQ-2 (b)). Done 2026-12-15: all six are `frozen`, hashes unchanged.
- Optional: an ADR (next free number; 0020 was taken by the interim audit chain on 2026-12-15) for the migration runner, `schema_migration`, the `wb_app` name and the Postgres 17 pin, if the EM wants it (section 6).
- Covers: A-41, A-42 (record).

**Q-05 freeze checker.** Owner `qa-engineer`. Tier `standard`. securityReview `false`. It runs before A-1, which takes the hashes from its output.
- Files: `crates/wb-acceptance/tests/freeze.rs`.
- Do: contract 2.15.
  - A-41: a temp-dir fixture with six fake artifacts and a matching record; changing one artifact makes `check_freeze` fail, naming it.
  - A-42: a valid fixture passes. Each broken variant fails: five or seven entries, a duplicate id, a bad status, a missing owner file, a missing procedure, and a procedure missing one heading.
  - The live test runs both functions on the real `docs/p0/contracts/freeze.json`. When the record is missing or wrong, it prints the computed hash of each contract. It is red until A-1 lands, which is the only red window in the plan. The EM runs `scripts/check.sh` after A-1.
- Covers: A-41, A-42.

## 4. Coverage

| Criterion | Code | Test or command |
|---|---|---|
| A-01 | B-01 | D-01 `scripts/check.sh` step 3 |
| A-02 to A-06 | B-01 | Q-01 |
| A-07 to A-13 | B-05 | Q-03 |
| A-14, A-15, A-18 | B-02 | Q-02 |
| A-16, A-17 | B-01 | Q-02 |
| A-19 to A-23 | B-03, B-04 (commands, A-22), B-07 | Q-06 |
| A-24 to A-26 | B-04 | Q-02 |
| A-27, A-28 | B-08 | Q-07; A-28 also check.sh step 5 |
| A-29 | none | Not covered: moved to the first ticket that creates `apps/web` (OQ-11 (a)) |
| A-30 to A-40 | B-06 | Q-04 (needs D-01 cluster) |
| A-41, A-42 | A-1 | Q-05 |

## 5. Risks and who verifies them

- **The PM's own Postgres 14 cluster on 5432.** D-01 and Q-04 guard against it: no libpq defaults, absolute binary paths, port refusal, stopping by data directory. Verified by the security-reviewer reading D-01, and by the EM running `start`/`stop` with `lsof -i :5432` before and after.
- **Role grants and triggers (A-33 to A-35).** A wrong grant cannot be fixed by editing 0001 after G1; it needs migration 0002. The security-reviewer reads B-06 and checks:
  - `wb_app` has no DDL and no `UPDATE` or `DELETE` on the three immutable tables;
  - the owner is not a superuser;
  - the break-glass branch is absent.
- **Migration concurrency.** The advisory lock is session-level, and every check runs under the lock before any apply. The code-reviewer checks for a check-then-lock race; A-32 proves the rule.
- **Canonical JSON drift.** Key order must not depend on `serde_json` features unified by another crate. The code-reviewer checks for explicit sorting; A-25 holds a vector made by hand.
- **`tonic` in the worker through feature unification.** `cargo build --workspace` builds `wb-proto` with `grpc` for every member. The CI-01 tree check uses `-p wb-worker`. The M1 release build must build `wb-worker` with `-p`. The devops-engineer handles this at M1.
- **Validation of node input.** B-03 and B-07 must reject, never panic. Verified by the security-reviewer and Q-06.
- **Freezing a large surface.** Hashing domain source files means any refactor, `rustfmt` included, needs a record update after G1. This is intended (owner review), but it costs effort. The architect reviews the cost at M1.
- **Unverified tool pins** (`pbjson` with prost 0.14, `utoipa` 5 on 1.88, `protox` 0.10). The tech-researcher checks them in W0. A fallback changes tests only, never contracts.

## 6. Ambiguities resolved here (report to the EM)

- **Owners of the checks.** The checks are Rust integration tests in existing crates, because A-02 forbids a tenth crate. So qa-engineer owns them, not devops as the spec's work packages said. devops-engineer owns `scripts/` and `rust-toolchain.toml`.
- **CI-01 rule table.** It lives in the test file (Q-01), not in `docs/`, and edits to it need architect review. The Tauri row is empty until `apps/desktop` exists. `wb-acceptance` may depend on the seven product crates; nothing may depend on `wb-acceptance` or `wb-fake-agent`.
- **Worker IPC.** It goes into package `workbench.node.v1` (file `worker_ipc.proto`), with `Ipc`-prefixed message types to avoid the clash with `Hello`.
- **Closed vocabularies and enums.** Closed vocabularies are proto `string` fields validated in the domain, so the stored JSON shows the 06 §4 words. `EventType` and `CommandType` are proto enums with the prefixed value names.
- **A-21, the `confirmed` case.** "Outside the closed vocabulary" for the boolean `EXECUTION_CANCELLED.confirmed` means `false` on a non-`run` stream.
- **A-19 and A-20 for `NODE_HEARTBEAT`.** A-19 covers it through the `Heartbeat` message. A-20 covers the 27 stored types only, because a heartbeat is never stored.
- **Stream kind.** It is an explicit argument of `event_from_proto`. The envelope does not carry it, and C1 is not changed.
- **"Exactly one permission name" (A-27).** Rows with two rules carry one label plus `x-permission-condition`. Rules that are not permissions get the four labels `public`, `authenticated`, `node.owner` and `metrics.bearer`.
- **`{scope}` rows.** They expand to three paths each, keeping `{id}`.
- **Role names in 0001.** `wb_app` is fixed, and the owner is whoever runs `migrate`. Tests use `WB_TEST_OWNER_DATABASE_URL` and `WB_TEST_APP_DATABASE_URL`, not the production names. This decision is not in `docs/p0`; A-1 folds it into 07 §5. It is an ADR candidate (next free number; 0020 is the interim audit chain).
- **Break-glass trigger branch.** It is deferred to its own migration and is not in 0001.
- **`EXECUTION_FAILED.error.code`.** It is a format-checked `String` in C3, not the closed `ErrorCode` enum, so stored events survive catalogue growth.
- **Shared types inside `wb-domain`.** The state enums, including `RunSubState` (values from 05 §2), are written in W1, and `command.rs` goes with `policy.rs`, so that the W2 tasks do not wait on each other.
- **No database skip.** `scripts/check.sh` has no mode that skips the database tests, because the spec requires them to fail, not skip.
- **Freeze record format and location.** `docs/p0/contracts/`. Each contract can have several owner sections.
- **OQ-2 (b) versus the old text.** It replaces "R1 to R6"/"R1 to R7" as reopen conditions with R1 to R4 (recorded in WB-001 and WB-002). It also replaces the old "M0 and G1" paragraph of the Definition of Done (edited in WB-001).

## 7. EM actions outside `docs/` (the architect may not edit these)

- `.claude/README.md`:
  - The CI table: CI-01, the OpenAPI half of CI-04, CI-05 (descriptor tests, not `buf`) and CI-06 (a), (b), (f), (g) are on at M0 (OQ-4 (b)).
  - The qa-engineer owned paths become `crates/*/tests/**` and `crates/wb-acceptance/**` (OQ-10 (a)).
  - The devops-engineer owned paths add `scripts/` and `rust-toolchain.toml`.
  - The "Cargo workspace" row says "six Rust binaries", but the layout has three product binaries plus `wb-fake-agent`.
  - The migration tool row becomes "own runner in `wb-store` on `tokio-postgres`" (OQ-6 (a)).
- Stale "proposed" labels inside `docs/p0/00-traceability.md` line 5 and inside sections 01 to 08 (the "Quyết định nền" lines). Those sections already defer to the ADR Status lines and `00-overview.md` §3. The architect can sweep them in a separate docs task if the EM wants.

## 8. Gates that cannot run on this machine

- Linux runs of everything (criterion B-06 of WB-002).
- The hosted CI pipeline (`.github/workflows`, M1).
- `buf lint` and `buf breaking` (not installed; replaced by descriptor tests, re-evaluated at M1).
- TypeScript drift (A-29, M1).
- CI-06 (c), (d) and (e) (later releases and the `wb-server` start check).
- Docker-based Postgres (no Docker or Podman here).

## 9. W2 decisions (solution-architect, 2026-12-15)

Answers to the questions raised by the W2 build (B-02 to B-06). They amend the contracts of section 2; where they differ, this section wins. Wave W2b (9.7) applies them in code before W3. None needs an ADR: each pins a rule that `docs/p0` already owns, and the owning section is edited where its text changes.

### 9.1 Event schema (C3)

- **D1. Daemon stream rows.** Every event type that 06 §4 allows on the daemon stream has a fence, so `PlatformEvent::new` always applies the "daemon, event about an execution" row of 06 §2.1. Node-only events (`NODE_REGISTERED`, `NODE_UNAVAILABLE`, `NODE_AVAILABLE`) go on the `node` stream only. The "daemon, node-only" row stays: it is the shape of a `quarantined` placeholder (06 §5), whose claimed ids failed the checks. Ingest writes a placeholder as a `PlatformEventRow` with `organizationId` and `nodeId` only, never through `PlatformEvent::new`. 06 §2.1 annotated.
- **D2. Pure rules move into `PlatformEvent::new`; stateful rules stay with ingest.** 06 §5 says run and node streams never pass ingest, so a rule kept only in ingest would never run for them. B-07 also parses untrusted node input through `new`. `new` additionally rejects, each with its own `EventError` variant:
  1. `sequence < 1` or `schemaVersion < 1` (06 §2).
  2. `correlationId` different from `workflowRunId` on the worker, daemon and run streams, or from `nodeId` on the node stream (06 §2, G-18, ĐX-06-2).
  3. `source.type` not allowed for the stream kind: worker stream `worker` or `agent`; daemon stream `daemon`; run and node streams `platform` (06 §2, single writer of 06 §3).
  4. On the run stream, an event type whose Fence column is "có" without `executionId` (06 §2.1 run row: fence "khi có execution").
  5. `EVIDENCE_CREATED` with `logicalPath` under `_daemon/` on the worker stream, or not under it on the daemon stream; on the daemon stream the envelope `workerId` is required (06 §4).
  6. Daemon-only payload fields off the daemon stream: `EXECUTION_FAILED.workerSpawned`, `finalWorkerSeq`, `exitCode`, `signal`, and `reason = rejected`; `EXECUTION_CANCELLED.finalWorkerSeq` (06 §4).

  `EXECUTION_FAILED.reason` becomes a format-checked `String` (`^[a-z][a-z0-9_]*$`), like `error.code`. The current two-value enum would refuse valid events: 04 §11 defines 14 values (`exit`, `signal`, `exit_without_result`, `protocol`, `hung`, `workspace`, `secret`, `daemon_restart`, `setup`, `self_check`, `stall`, `rejected`, `drain_timeout`, `disabled`), and the worker runtime sets it too (`node.shutdown`).

  Left to ingest (06 §5 steps 0 to 6; workstream WS-06 of 10 §2): stream owner, sequence continuity and `StreamRewind`, session node, negotiated `eventType` and `schemaVersion` range, sizes and attempt quota, fence currency and the (execution, fence) pair, referenced ids (step 4a), tenancy ids against the DB (step 5), second redaction. The EM copies this list into the ingest ticket's acceptance criteria so none is lost.
- **D3. `AGENT_DELEGATED` stays minimal:** `{childExecutionId, parentExecutionId, purpose}`, as 06 §4 (the owner of C3) says. `subagentName` and `delegationRef` of 03 §7 come later as optional fields with new numbers when SP-02 question 1 (R2) answers: additive, no `schemaVersion` bump (06 §9). That change touches 06, so the PM decides it then (9.6). 03 annotated.

### 9.2 Policy snapshot and commands (C4, C2)

- **D4. A-24 round trip** is `from_json(&s.to_json()) == s`. `canonical_json()` excludes `hash`, so it is the hash input only and is not parsed back; `to_json()` without its `hash` member equals `canonical_json()`. A-24 in `WB-001.md` reworded; contract 2.7 shows the built API.
- **D5. Merge rules**, checked against 08 §2 ("quyền hiệu lực của một execution là giao của mọi tầng; deny ở bất kỳ tầng nào thắng") and 08 §3:
  - `shell.mode`: the most restrictive wins, deny > allowlist > approval. Under `approval` a command outside `allow` waits for a human; under `allowlist` it is a violation; under `deny` there is no shell (08 §5). So `approval` is the loosest mode, and the built order is right.
  - `repoAgentConfig`: `allow` only when every tier that sets it says `allow` (it loosens, like the booleans).
  - Allow lists intersect by exact element match; a wildcard is not narrowed, so the result is narrower, never wider. Deny lists union. Numbers take the minimum.
  - Unset means "this tier does not constrain", and `merge` keeps that for every field. For the scalars that loosen (`allowIpLiterals`, `allowPrivateRanges`, `allowPlainHttp`, `repoAgentConfig`, `shell.mode`) the caller makes it fail closed: 07 §3.1 says an empty `organization.default_policy` is the installation baseline, so the M1 policy module fills each of these five that the organization document leaves unset from its 08 §3 default (`false`, `false`, `false`, `ignore`, `deny`). A loosening is then on only when the organization tier turns it on. Allow lists and numeric limits are not filled: when no tier sets one, `PolicyRules` returns `None` and the caller applies the 08 §3 default. `merge` does not change.
  - The subset check of 08 §4 (requirement inside the ceiling of organization, workspace and project, else Validating fails) is not `merge`; it belongs to the M1 Policy Engine. What an unset organization ceiling means for an allow list in that check was PM item P-1 (9.6), answered (b) on 2026-12-15.
- **D6. Extra validation in `policy.rs`**, each justified:
  - `secretRef` present exactly when `credential.mode = api-key`: 08 §3 ("chỉ khi api-key") and 08 §4 (`api-key` always uses the settings key).
  - `repoAgentConfig = allow` needs `isolation = process`: 08 §4.
  - Paths absolute, no `..`, no NUL, at most 4096 bytes: a fail-closed reading of `abs-path` (08 §3). POSIX only, a known ceiling (no Windows `process` profile in P0, 08 §6.3).
  - Host is an exact lowercase DNS name or `*.` plus a suffix (08 §3, §8). Ports non-empty and non-zero: the frozen snapshot holds resolved ports; the 443 default of 08 §8 is applied by the policy module. An all-digit host (an IPv4 literal) passes the syntax check; the egress proxy (M2) must match it only when `allowIpLiterals` is true. security-reviewer checks this at M2.
  - Integers at most 2^53 − 1: JCS (RFC 8785, chosen by 2.7) writes numbers as IEEE 754 doubles.
  - 1 MiB document limit: 06 §10 caps a command at 1 MiB, and the snapshot travels inside `DISPATCH_TASK`.
  - Nothing flagged.
- **D7. Command envelope.**
  - `executionId` and `fence` are required on the envelope of all four commands: each targets one execution (06 §7.1 "có với mọi command gắn execution"; the `STOP_WORKER` payload names `executionId` and a fence, 06 §7.2). Domain payloads do not repeat them. The proto payloads `CancelExecutionPayload`, `StopWorkerPayload` and `ResolveApprovalPayload` keep their copies, because 06 §7.2 lists them and 04 §4.2 forwards the `RESOLVE_APPROVAL` payload to the worker as is. B-07 checks that copy and envelope are equal. The fourth copy is inside `DISPATCH_TASK`: `AgentExecutionInput.execution_id` and `fence` (command.proto fields 1 and 10) must equal the envelope too, checked by B-07 on the parsed input. `attempt` has no envelope value and is not compared.
  - The `STOP_WORKER` fence is the fence of that worker (06 §7.2), usually older than the current fence by design; the daemon targets by `workerId`.
  - `CANCEL_EXECUTION.reason` is closed: `user` or `timeout` (04 §4.2, §12; 05 E11 branches on `timeout`). The domain gets `CancelReason` (`str_enum`); proto keeps `string`. `node_shutdown` exists only in `IpcCancel`, set by the daemon. The proto comment "user or timeout" was right.
  - Confirmed: `fence` in `1..=i64::MAX` (the first dispatch raises it from 0, 07 §3.5; stored as `bigint`); `deadline > issuedAt` (every deadline of 05 and 06 is a positive delay after issue); `idempotencyKey` 1 to 255 printable ASCII bytes (the 06 §7.1 keys are ids, numbers and `:`). The control plane never writes a command that fails these. A daemon that cannot convert a command drops it and logs telemetry; for a `DISPATCH_TASK` the lease rules of 05 §8 then apply.

### 9.3 Proto and stored JSON (C1, C3)

- **D8. Stored payload JSON.** `platform_event.payload` holds exactly what `pbjson` 0.9 writes for the payload message (06 §9: "ánh xạ JSON chuẩn của protobuf"), produced only by `payload_to_json`:
  - lowerCamelCase keys; 64-bit integers as JSON strings; 32-bit integers as numbers; `bytes` as base64.
  - A field with its default value is omitted; a proto3 `optional` field is written whenever set, even to 0 or `false`. Absent means default.
  - `Timestamp` is RFC 3339 with `+00:00`. The protobuf JSON spec has writers emit `Z` and readers accept any offset, so this is valid but not the spec's writer form. Only `TASK_DISPATCHED.leaseExpiresAt` is affected. A later library that writes `Z` is not a break: stored rows are never rewritten and readers accept both.
  - No payload message has a proto enum field (closed vocabularies are strings), so `EVENT_TYPE_...` names never reach the stored payload. The envelope columns of `platform_event` come from domain values (`EventType::as_str()` and so on). pbjson JSON of an envelope or a transport message is neither a stored form nor an API form.
  - Free-form fields stay `google.protobuf.Struct` and `Value`: the stored JSON is real, queryable JSON, where a JSON string would store escaped text. Their numbers are IEEE 754 doubles, so integers above 2^53 lose precision, a known ceiling as in C4. The normal form is whatever pbjson writes after a round trip; B-07 rewrites no number on write (the read side is amended by D21). Expected, not yet proven: every such number comes back as an `f64` in the domain `serde_json::Value` (`1` becomes `1.0`). B-07 proves this with a unit test first and reports to the EM if pbjson behaves otherwise; the Q-06 sample rule follows what it finds.
  - `DispatchTaskPayload.input` (a domain `Value`) is the pbjson JSON of `AgentExecutionInput` in that normal form. `command_from_proto` produces it; `command_to_proto` parses it and fails when it is not an `AgentExecutionInput`. Contract 2.10 changes accordingly: `command_to_proto` returns `Result`.
  - 06 §9 records these facts. Q-06 asserts them, so a library upgrade that changes the writer is seen.
- **D9. Proto fields beyond the docs.**
  - Confirmed, with their source: `EnrollRequest {token_secret, csr_der, node_info}` (08 §10 `Enroll(token, csr, node_info)`; only the 256-bit secret part travels, the DB keeps its hash); `NodeInfo {hostname, os, arch, daemon_version}` (columns of 07 §3.2); `EnrollResponse` and `RenewCertificateResponse` (certificate, CA, serial, expiry, node id: 08 §10); `Capacity` (04 §7.2); `AgentToolCallPayload.truncated` and `original_bytes` (06 §10); the `ExecutionProgressPayload` counters, `host`, `port` and `denials` (06 §4); `WorkspaceDescriptor {repo_path | repo_url, revision}` (01 §5.4; `revision` is the commit the daemon checks out, 04 §9.1; the control plane writes it and `context.repo.commit` of 03 §3.1 from the same value, so the daemon never reads prompt context); `IpcStart.egress_proxy_url` and `sandbox_check_paths` (04 §4.2).
  - Removed: `StreamPosition.first_seq`. 06 §6 lists `(streamId, kind, lastSeq)` and nothing consumes it. Before G1 removal is free; after G1 the number could only be `reserved`. Adding it back later is additive.
  - 06 §9 lists these additions as part of C1.
- **D10. Secrets in proto messages.** `EnrollRequest.token_secret` and `FetchSecretResponse.value` are never serialised to JSON, logged or stored. Rule: these two messages have no JSON mapping at all. B-05b passes both to `pbjson_build::Builder::exclude`, so they have no `Serialize` or `Deserialize` impl (a compile-time guarantee); keeps the redacting `Debug`; and adds a unit test in `lib.rs` that the generated serde file contains no impl for either type. If `exclude` does not exist in pbjson-build 0.9, B-05b stops and reports. Holding the value in memory (zeroize, the non-printing newtype of 08 §9) belongs to the daemon and gateway tickets at M1 and M2; security-reviewer checks it there.

### 9.4 State machines, errors, entities (C2)

- **D11. No `validation.*` codes in `ErrorCode` yet.** `ErrorCode` is the catalogue that 05 §6.2 looks up for an execution's retry class. R4 writes a run failure (`workflow_run.failure`), never an execution error, so no retry lookup needs them. The ticket that builds Validating (M1) names the codes in 09 §1 and adds them to `ErrorCode` with a `validation` class (09 §1: "lớp không retry: policy và lỗi validation"). A-18 ties 09 §1 to `ErrorCode::ALL`, so both move together, and adding a variant is additive. One Validating failure already has a code: `policy.unsupported` (08 §4). 09 §1 annotated.
- **D12. T11 and T12 also apply from WaitingForApproval.** 05 has E8 and E9 from Waiting (the execution can complete or fail while the approval is open), and 05 §7 says "Worker chết trong lúc chờ: `Approval` chuyển Cancelled, rồi áp luật retry", whose no-budget branch is T12. So when the current execution reaches Completed or Failed while the task is WaitingForApproval, the open `Approval` moves to Cancelled in the same step, and the task takes T6, T8, T11 or T12 exactly as from Running (T8 keeps the approval Pending, as its row says). Every path ends where the execution outcome dictates, so there is no product choice and the architect closes the gap. Row ids do not change; A-14 keeps 34 rows. 05 §3 amended. Known ceiling: when the execution completes while evidence is still pending, the task stays WaitingForApproval (approval Cancelled) until T11 or the `evidence_wait` T12, and the derived run `sub_state` shows `waiting_for_approval` meanwhile. Rare (the agent is blocked on the approval) and cosmetic; revisit if the UI needs it.
- **D13. Confirmed:**
  - Lease expiry of an idempotent task with no infrastructure budget left: E9 (`lease.expired`), then T12 (05 §6.2, infrastructure row: "Hết ngân sách: E9, T12"). The fence still rises at once, as in E10(b) (ADR-0005 point 7), so the old worker is fenced. `EXECUTION_LEASE_EXPIRED.decision` gets a fourth value, `fail`, for this path (none of `requeue`, `suspend`, `never_sent` fits; free before G1). 05 E9 trigger cell, 05 §8 table and 06 §4 amended.
  - Infrastructure failure of a non-idempotent task whose agent may have run: T8 whatever the budget (05 §6.3; 09 rows 3 and 5). T8 is a human decision, not an automatic retry, so it spends no budget. It still needs `retry_allowed`: a task that lists the code in `non_retryable_errors` goes to T12.
  - A cancel caused by `execution_timeout` ends in E9 `limit.wall_clock`, then T12, also when `cancel_grace` fires unconfirmed (05 E11 exception).
  - Lease expiry of a non-idempotent task: the execution does not move. `execution::transition` returns `GuardFailed { row: "E10(b)" }` and the orchestrator applies T8 only. Caller contract: that result means "no execution row applies", not an error.
- **D14. Confirmed:** the task machine does not recheck the fence for `AttemptFailed`, `OutputRejected`, `ExecutionCompleted` and `LeaseExpired`. Caller contract (`wb-workflow`, M1): raise them only from a `Step` that `execution::transition` returned in the same transaction, or from the lease sweeper under the row lock; never straight from an event.

### 9.5 Migration 0001 (C6)

0001 is still editable: G1 is not declared and nothing is merged.

- **D15. Accepted:** lock, tracking-table and tracking-read failures are `MigrateError::Sql { version: 0, .. }`. Version 0 means "a runner step outside any migration"; real versions start at 1. A negative recorded version gives `UnknownVersion { version: 0 }`. Contract 2.11 annotated.
- **D16. Creator columns are NOT NULL**, as `entity.rs` already has them: `project.created_by`, `agent_definition.created_by`, `workflow_definition.created_by`, `enrollment_token.created_by`, `secret_ref.created_by` and `workflow_run.submitted_by`. Only API routes with a signed-in user write these rows (routes 10, 24, 34, 41 to 46, 48 and 49 of 2.16, rules in 08 §2; 08 §9: keys are written only through the API), and users are never hard-deleted (07 §1). `membership.created_by` stays nullable on both sides, because the first membership can come from an operator command. The full entity-to-SQL diff found two more:
  - `workflow_run.idempotency_key` becomes NOT NULL in SQL and `String` in `entity.rs`: route 49 requires the header and R1 checks it, and a NULL key would escape the unique key `(project_id, idempotency_key)`.
  - `enrollment_token` gets `CHECK (node_kind <> 'personal' OR owner_user_id IS NOT NULL)`: 08 §10 stores the owner of a personal node in the token, as `execution_node` already checks.
  07 §1 annotated.
- **D17. `worker_instance.started_at`, `daemon_boot_id` and `isolation_profile` become nullable** (SQL, and `Option` in `entity.rs`). 07 §3.5 creates the row the first time a `workerId` is seen. That can be `WORKER_EXITED`, `EVENTS_DISCARDED`, a daemon-stream event of a later boot, or the first worker-stream event, and none of those carries the start time, the spawning boot or the profile. `WORKER_STARTED` fills them: `occurredAt`, the boot id (= the daemon stream id), `isolation`. `attempt`, `fence`, `node_id` and `agent_execution_id` stay NOT NULL: ingest step 4 has already matched the pair to a `DISPATCH_TASK`, whose `input.attempt` gives the attempt. 07 §3.5 annotated.
- **D18. Additions beyond 07**, each justified:
  - PostgreSQL 15 or newer: `NULLS NOT DISTINCT` (07 §3.1; A-30; 2.11).
  - `wb_app` exists, is not the runner, and has no SUPERUSER, CREATEROLE, CREATEDB or BYPASSRLS: 07 §5 ("chỉ có DML"), 2.11. Fail closed.
  - `REVOKE CREATE ON SCHEMA public FROM PUBLIC` and `REVOKE TEMPORARY ON DATABASE ... FROM PUBLIC`: 07 §5 (no DDL for the application role). Both need the runner to own the database, which 2.11 states.
  - `project UNIQUE (id, organization_id)`: the target of the `secret_ref` tenancy key, the 07 §2 rule for a table with no workspace column.
  - `CHECK (project_id IS NULL OR workspace_id IS NOT NULL)` on `membership` and `agent_definition`: composite keys are MATCH SIMPLE, so without it a row with a project and no workspace would skip the tenancy key (07 §2).
  - `secret_ref` checks: 07 §3.7 (`project_id` exactly for `git_token`; a project needs an organization).
  - `command` check (`DISPATCH_TASK` has `agent_execution_id` and `fence`): needed by the partial unique key of 07 §3.6. Not tightened to the other command types: `Command::new` already enforces D7, and 07 does not ask for it.
  - `evidence_artifact`: `sha256` nullable until stored, `CHECK (status <> 'stored' OR (sha256 IS NOT NULL AND stored_at IS NOT NULL))`, and the key `(created_stream_id, created_seq)` to `platform_event` (07 §3.7 "event `EVIDENCE_CREATED` gốc"). Watch: the partition plan in 07 "Quyết định mở" changes the `platform_event` key, and this foreign key must move with it. The partition ticket owns that.
  - `pki_ca` partial unique index (at most one active CA): 07 §3.2 "đúng một hàng có `retired_at` rỗng".
  - `membership.role` check: the four roles of 08 §2, by the enum rule of 07 §1.
  - TRUNCATE triggers on the immutable and versioned tables, and no DELETE grant on the definitions: 07 §5. `wb_app` has no TRUNCATE grant either.
  - `agent_framework.adapter_impl` nullable for the four frameworks with no adapter in P0 (07 §3.3 seeds them).
  - Nothing flagged.

### 9.6 Items for the PM

None blocks W2b or W3.

- **P-1 (needed before the M1 Policy Engine ticket).** A new installation's organization has no policy, and 07 §3.1 says that means the 08 §3 baseline. The baseline allow lists are empty (`tools.allow`, `shell.allow`, `readOnly`, `mcpServers`), and `network.allow` is only the model provider. 08 §4 makes Validating fail when an agent's requirement is not inside the organization, workspace and project ceiling. Read literally, a fresh install rejects every agent that needs a tool until an admin writes an organization policy. The docs do not say whether that is intended. Options:
  - (a) Literal: an unset ceiling list is the baseline list. Fail closed. The admin must list tools, shell commands and extra hosts at organization level before the first run, including the reference scenario.
  - (b) An unset ceiling list does not constrain; the agent definition and the task decide within the tiers that do set the list. `network.allow` keeps its baseline (08 §3 says explicitly "chỉ host của nhà cung cấp"), and the five loosening scalars of D5 keep theirs. Hosts, `shell.mode` and the booleans stay closed by default; tool names, exact argv lists and platform MCP servers follow the agent definition.
  - Architect recommends (b): tools still run inside the sandbox, proxy and shell gate, and (a) blocks the first run for no security gain over those layers. Approve with "P-1: (b)" or "P-1: (a)".
  - **Answer (PM, 2026-12-15): (b)**, in the reply "Chấp nhận WB-001 phần A, 3 phần còn lại theo đề xuất của em". When an organization has no policy, or its policy does not set a list, the organization tier puts no limit on `tools.allow`, `shell.allow` and `mcpServers` in the 08 §4 ceiling check; `network.allow` keeps its baseline, and hosts, `shell.mode` and the loosening flags stay closed by default. Recorded in 08 §3 ("Trần của organization chưa đặt"), with pointers in 08 §4 and 07 §3.1. It is a rule of the M1 Policy Engine: `merge`, `policy.rs` and the C4 hash do not change. Not stated by the answer: `filesystem.readOnly`, the fourth list that 9.6 names (the first sentence of (b) reads as unconstrained, the last names only the three lists). Architect proposal, pending the PM: 08 §3 applies the strict reading to it (unset ceiling = `[]`) until the PM answers.
- **Conditional, later.** When SP-02 question 1 (R2) answers, the shape of `AGENT_DELEGATED` changes 06, so the PM decides under the change procedure. Options then: (a) add `subagentName` and `delegationRef` as optional fields (expected if the spike finds a stable delegate id); (b) keep the payload and tie children by order of appearance, so AC-08 asserts less (10 §4, SP-02 row 1).

### 9.7 Wave W2b

All five run in parallel; each owns its files alone. Tier `critical` and securityReview `true` for all (C1 to C4 and C6 surfaces). Each reports the commands it ran (`cargo fmt --check`, `cargo clippy -D warnings`, `cargo test -p <crate>`; B-06b also against the D-01 cluster).

| Task | Owner | Files | Do |
|---|---|---|---|
| B-02b | backend-engineer | `crates/wb-domain/src/state/task.rs`, `crates/wb-domain/src/entity.rs` | D12: T11 and every T12 trigger also from WaitingForApproval (`no_retry`, `ExecutionCompleted`, `EvidenceWaitExpired`); update the module doc. D16: `WorkflowRun.idempotency_key: String`. D17: `WorkerInstance.started_at`, `daemon_boot_id`, `isolation_profile` as `Option`. Unit tests for the new from-states. |
| B-03b | backend-engineer | `crates/wb-domain/src/event.rs` | D2 rules 1 to 6 in `new`, one `EventError` variant each, messages that name the rule and never echo input; `EXECUTION_FAILED.reason` as a format-checked `String`; D13: `LeaseDecision::Fail` (`fail`); module doc rewritten (the "not checked here" paragraph goes). Unit test per rule. |
| B-04b | backend-engineer | `crates/wb-domain/src/command.rs` | D7: `CancelReason` (`user`, `timeout`) replaces the free-text `reason` of `CancelExecutionPayload`. `policy.rs` does not change. |
| B-05b | backend-engineer | `proto/workbench/node/v1/gateway.proto`, `proto/workbench/node/v1/event.proto`, `crates/wb-proto/build.rs`, `crates/wb-proto/src/lib.rs` | D9: remove `StreamPosition.first_seq` (no baseline exists yet, so no `reserved`). Comments: `ExecutionFailedPayload.reason` points to 04 §11 (D2); `ExecutionLeaseExpiredPayload.decision` adds `fail` (D13). D10: `exclude` the two secret messages from pbjson, plus the `lib.rs` test. D8: the `json_mapping_is_protobuf_json` test in `lib.rs` checks envelope JSON but its comment calls it "Frozen facts (C3)"; envelope JSON is not a stored form, so move the assertions to a payload message (for example `TaskDispatchedPayload`: `attempt` as a string, `leaseExpiresAt` with `+00:00`, an omitted default). Must finish before Q-03 blesses the baseline. |
| B-06b | backend-engineer | `crates/wb-store/migrations/0001_baseline.sql` | D16: NOT NULL on the six creator columns and on `workflow_run.idempotency_key`; the `enrollment_token` owner check. D17: `worker_instance` columns nullable. `migrate.rs` does not change. |

### 9.8 EM note after W2b

B-03b asked whether `node.shutdown` conflicts with the `reason` format `^[a-z][a-z0-9_]*$`. It does not: `node.shutdown` is an `error.code` (dotted, 09 §1); the `reason` values for it are `drain_timeout` and `disabled` (04 §11). The IPC `Cancel` message keeps the three values `user | timeout | node_shutdown` (04 §4.2); only the `CANCEL_EXECUTION` command uses `CancelReason` (`user | timeout`, D7).

## 10. Review decisions (D19 to D45; solution-architect, 2026-12-15; D44 by the EM)

Independent reviewers produced 31 findings on part A (indices 0 to 30 of the review list). This section decides each one, before the freeze record (A-1) is written. Where this section differs from sections 2 and 9, this section wins. 0001, the proto and the domain types are still editable (G1 not declared), so each fix below is free now and would be non-additive after G1.

No ADR: every decision pins a rule that a `docs/p0` section already owns (07 §2 and §5, 06 §2 and §7.2, 05 §4.1, §6 and §8, 08 §2 and §3, 09 §1), and the owning section is edited where its text changes. Two items need the PM (P-2 and P-3, 10.3). Neither blocks W5 or the freeze: what is built now is correct under every option. Both were answered on 2026-12-15 (10.3).

### 10.1 Contract impact

A fix that changes a frozen-candidate contract is listed here, so that A-1 computes the hashes after W5:
- C1 (proto and baseline): D35.
- C2 (`command.rs`, `error.rs`, `state/`): D29, D30, D32, D33, D34, D35, D36, D37.
- C3 (`event.rs`): D20, D25.
- C4 (`policy.rs`): D28, D42.
- C5 (`openapi.json`): D40. D27 must not change it.
- C6 (`0001_baseline.sql`): D19, D23, D24, D45.
- No contract hash (rule text only): D21 and D26 (`convert.rs`), D39 (`migrate.rs`), D38 (scripts), D31 and D41 (tests).

### 10.2 Decisions

- **D19 (index 0). Accepted, with two amendments.** 07 §5 says the application role has only DML; 0001 must prove it instead of trusting that each REVOKE worked (a REVOKE that does nothing is only a WARNING). 0001 ends with a DO block that raises an exception when any of these holds:
  - `has_schema_privilege('wb_app', 'public', 'CREATE')`;
  - `has_database_privilege('wb_app', current_database(), 'CREATE')` or `'TEMP'`;
  - `wb_app` is a member of any role (`pg_auth_members` with `member = 'wb_app'::regrole`), which covers `GRANT wb_owner TO wb_app` and `pg_write_all_data`;
  - `has_table_privilege('wb_app', t, p)` for `p` in UPDATE, DELETE, TRUNCATE and `t` in `platform_event`, `audit_record`, `execution_policy_snapshot`, `schema_migration`; and TRUNCATE, TRIGGER or REFERENCES on any table of the schema;
  - `wb_app` owns any relation, any schema or any database;
  - `current_user` does not own the database, or has no ownership of schema `public` through membership. Amendment 1: on PostgreSQL 15 and newer a new database's `public` is owned by `pg_database_owner`, so test `pg_has_role(current_user, nspowner, 'MEMBER')`, never `nspowner = current_user`.

  Amendment 2: the reviewer's QA case (grant CREATE on `public` to PUBLIC) stays green on the D-01 cluster, because 0001's own REVOKE removes it there. The test grants directly to the role instead (`GRANT CREATE ON SCHEMA public TO wb_app`, and `GRANT CREATE ON DATABASE <test db> TO wb_app` as a second case; the owner of the test database can run both) and expects 0001 to fail, leaving none of the 28 tables and no tracking row. The runner does not start failing on WARNING notices (the closing check makes that unnecessary). 07 §5 annotated.
- **D20 (index 1). Accepted.** 06 §4 makes `_daemon/` on the worker stream a protocol violation, and the prefix test must run on a normalised path. `PlatformEvent::new` checks `EVIDENCE_CREATED` as follows, one `EventError` variant per rule:
  - `logicalPath`: 1 to 1024 bytes; relative (no leading `/`); segments split on `/`, each 1 to 255 bytes and none equal to `.` or `..`; no backslash; no control character (U+0000 to U+001F, U+007F, U+0080 to U+009F). The prefix rule of D2 rule 5 compares the first segment with `_daemon`.
  - `sha256` is 64 lowercase hex characters; `APPROVAL_REQUIRED.commandSha256` gets the same rule.
  - `mediaType` is 1 to 255 bytes with no control character.
  - `sizeBytes` is part of D25.
  06 §2.1 annotated.
- **D21 (index 2). Accepted; it amends D8 on the read side only.** Postgres `jsonb` re-renders an exponent number such as `1.765e+18` as an integer literal, which pbjson then refuses. `payload_from_json` walks the value before deserialising and rewrites every integer JSON number outside ±(2^53 − 1) as an `f64` number. This is safe because pbjson writes every 64-bit proto integer as a JSON string, so a bare integer that large can only sit in a free-form `Struct`/`Value` field. The writer does not change. `convert.rs` is in no contract hash; the stored-form text of 06 §9 records the rule.
- **D22 (indices 3 and 4). Accepted as planned.** The live freeze test stays red until A-1 writes the record. A-1 runs after every W5 task, because D19 to D42 change the hashes of C1 to C6. The EM then runs `scripts/check.sh` end to end; the gate is not reported green before that.
- **D23 (indices 5, 6, 15). Modified.** 07 §2 (ĐX-07-2) has the database hold copied tenancy keys consistent with `project`. The decision extends that to every reference that selects authority: who runs the work, under which policy, with which definition. Changes:
  - New unique keys: `execution_node UNIQUE (id, organization_id)`, `agent_definition UNIQUE (id, organization_id)`, `workflow_definition UNIQUE (id, project_id)`, `execution_policy_snapshot UNIQUE (id, project_id, credential_mode)`.
  - `execution_policy_snapshot`: replace the single-column `project_id` key with `FOREIGN KEY (project_id, organization_id) REFERENCES project (id, organization_id)`; keep `organization_id REFERENCES organization`.
  - Organization-scoped composite keys `(x, organization_id)`: `node_project_consent.node_id`, `agent_execution.node_id`, `command.node_id`, `enrollment_token.reenroll_node_id` and `used_by_node_id` (all to `execution_node`), `workflow_task.agent_definition_id` and `agent_execution.agent_definition_id` (to `agent_definition`). Organization, not project, because nodes and agent definitions can serve a whole organization.
  - Project-scoped: `workflow_run (workflow_definition_id, project_id)` to `workflow_definition`; `agent_execution.policy_snapshot_id` per D24.
  - Nullable referencing columns are MATCH SIMPLE: a NULL `node_id` is not checked, which is intended.
  - Not enforced by the database, recorded in 07 §2: same-project children that the single writer creates from the parent row in one transaction (run to task to execution to approval, timer, evidence, worker instance, event stream); `secret_fetch` (no tenancy columns, and an installation-level `secret_ref` has a NULL `organization_id`, Q-15), which the `FetchSecret` ticket checks in its transaction (06 §13) with a test; `last_rejected_node_id`, `worker_instance.node_id` and `secret_fetch.node_id`, which ingest and `FetchSecret` check against the session node. An A-36-style test per new key answers 23503.
- **D24 (index 7). Accepted, with the copy bound to the snapshot instead of dropped.** 08 §2: the snapshot is frozen when the execution is created and never changes; the link to it must not change either. 0001 adds:
  - `CHECK ((policy_snapshot_id IS NULL) = (credential_mode IS NULL))` on `agent_execution`, so MATCH SIMPLE cannot skip the key below;
  - `FOREIGN KEY (policy_snapshot_id, project_id, credential_mode) REFERENCES execution_policy_snapshot (id, project_id, credential_mode)`: the copy can never differ from the snapshot, and the snapshot belongs to the execution's project;
  - a `BEFORE UPDATE OF policy_snapshot_id, credential_mode` trigger on `agent_execution` that raises `restrict_violation` when `OLD.policy_snapshot_id IS NOT NULL` and either column changes (set once).
  Keeping the column avoids a C2 `entity.rs` change and a 07 column removal. 07 §5 records the invariant.
- **D25 (indices 8, 16). Modified.** `PlatformEvent::new` bounds every node-supplied counter that lands in a Postgres column, each with its own `EventError` variant: `sequence`, `fence`, `finalWorkerSeq`, `fromSeq`, `toSeq` and `sizeBytes` at most `i64::MAX`; `attempt` at most `i32::MAX` (`agent_execution.attempt` and `worker_instance.attempt` are `integer`). `fence >= 1` only on the worker and daemon streams. The reviewer's `fence >= 1` everywhere is wrong for the run stream: E2 sets fence 0, so `WORKFLOW_TASK_STATE_CHANGED` of T2, an E11 from Queued or an E9 `policy.revoked` legitimately carry fence 0 (06 §2.1 run row: fence "khi có execution"). 06 §2.1 annotated.
- **D26 (index 9). Accepted, the "ignore" variant.** 06 §2: `recordedAt` is set by the control plane at insert and "giá trị producer gửi bị bỏ qua". `event_from_proto` sets `recorded_at: None` whatever the wire carries; it does not return an error. Ingest step 6 already writes `recordedAt = now()`. 06 §2.1 notes it.
- **D27 (index 10). Accepted.** ADR-0010 and 08 §11: no secret in logs. `LoginRequest` gets a hand-written `Debug` that prints `password: "[REDACTED]"`, plus a unit test. Not a wrapper type, so the utoipa schema and `openapi.json` (C5) do not change; A-28 proves it.
- **D28 (index 11). Accepted, slightly wider.** D6 is amended, because C4 freezes the accepted character set and narrowing it after G1 is not additive:
  - `is_safe_abs_path` also rejects control characters (U+0000 to U+001F, U+007F, U+0080 to U+009F), `"`, backslash (the SBPL string escape), and the bidi and direction marks U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069. It is also used for `WorkspaceDescriptor.repoPath`, so one edit covers both.
  - `tools.allow`, `tools.deny` and `mcpServers` match `^[a-z][a-z0-9_-]*(\.[a-z0-9_-]+)*$`, at most 128 bytes: 03 §3.3 makes tool names a closed lowercase dotted vocabulary (`fs.read`, `platform.<tên>`).
  - Known ceiling: a real directory whose name has `"` or `\` cannot be listed. Fail closed; loosening later is additive.
  - 08 §6.2 adds that the SBPL generator (M2) escapes every interpolated path and refuses one it cannot represent; 08 §3 annotated. The A-25 fixture string `/tmp/ü"q` becomes a non-ASCII path without `"` (for example `/tmp/üq`), and the hand-made vector is recomputed (free before G1).
- **D29 (index 12). Accepted.** 06 §11 (commands never carry a secret) and 08 §9a (token never in the URL). `WorkspaceDescriptor::validate` requires `https://`, then a non-empty host, and rejects an authority containing `@` (userinfo), any whitespace or control character anywhere, and more than 2048 bytes. 08 §9a records the same rule for the M1 project API (checked at save; the daemon checks again).
- **D30 (index 13). Accepted for the identity and mode copies; tools and permissions get a recorded rule.** 03 §3.1: `credentialMode`, `tools` and `permissions` are a projection of the snapshot; 08 wins on conflict. Checks:
  - `Command::new` (`command.rs`): for `DISPATCH_TASK`, `authorization.policySnapshotId`, when set, equals `policy_snapshot.id`.
  - `convert.rs` (both directions, on the parsed `AgentExecutionInput`): `policySnapshotId == policy_snapshot.id` and `credentialMode == policy_snapshot.credential.mode`.
  - Tools and permissions: the snapshot is the only authority for enforcement (08 §2 tier 7: the adapter is advisory; the sandbox, proxy and shell gate read the snapshot). A subset check of the projection against the snapshot belongs to the worker runtime ticket (M2), before `validate`. 03 §3.1 annotated.
  - New `CommandError` and `ConvertError` cases; A-22 cases in Q-09.
- **D31 (index 14). Accepted as is.** C1 guard: `breaking_field` reports `presence changed` when `proto3_optional` differs. A-12 case on `Command.fence`.
- **D32 (index 17). Accepted, with the fact defined so that the caller can always set it.** 05 §4.1 defers the daemon's end-of-attempt events, not the worker's. `ExecutionGuard::stream_order_satisfied` means: "the event carries no `finalWorkerSeq`, or the worker stream is ingested up to it, or that stream is closed by `Fenced` or `Rejected`". A worker-stream event therefore always sets it true. It is required by `ExecutionCompleted` (E8, unchanged), `ExecutionFailed` (E9, E10(a)) and `CancelConfirmed` (E11, and E9 for a timeout cancel). It is not required by `CancelGraceExpired`, `WorkerStreamRejected`, `LeaseExpired` or `PolicyRevoked`. Caller contract (as in D13): `GuardFailed` with `fence_current` true and `stream_order_satisfied` false means "store in `deferred_exit` and recheck at each worker-stream ingest", not an error. 05 §4.1 annotated.
- **D33 (index 18). Accepted.** 05 §6.3: a non-idempotent task retries automatically only on a positive fact that the agent never ran, and a rejected output proves that it ran. `output_rejected` returns T6 only when `retry_allowed && budget_left && idempotent`, else T12. Validating (05 §2.1) already forces that budget to 0; this is the second line. 05 §6.3 annotated.
- **D34 (index 19). Accepted.** 05 §6.2: the catalogue lookup yields a class and a retry flag. `ErrorCode::retryable_by_default(&self) -> bool` maps the 09 §1 column "Retry mặc định":
  - true: "có", "có (node khác)", "có, tôn trọng retry-after nếu có", and "theo mục 05 §6.3, §8" (`node.unreachable`, `lease.expired`; the 05 guard facts `idempotent`, `agent_never_ran` and budget decide the rest).
  - false: "trong suốt" (`platform.unavailable`, a transport-level code that never reaches the workflow), "không", "không tự động" (`artifact.*`), "không bao giờ" and the "không" of `event.integrity` and `event.quarantined`.
  - The caller computes `retry_allowed` = this flag, then `non_retryable_errors`, then `retryable_errors` (05 §6.2; 09 §1: an override never opens class `policy`).
  Contract 2.4 and A-18 gain the flag: `error.rs` exports it, and Q-10 transcribes the column. 09 §1 annotated.
- **D35 (index 20). Accepted: the hash goes on the wire.** 05 §7 (`RESOLVE_APPROVAL (fence f, commandSha256)`), 03 §6 ("Gate chỉ nhận quyết định có `approvalRequestId`, `fence` và `commandSha256` khớp") and 08 §2 all require it; 06 §7.2 and 04 §4.2 only omit it, so the docs decide. Changes:
  - The domain `ResolveApprovalPayload` gets a required `command_sha256: String`, 64 lowercase hex.
  - Proto `ResolveApprovalPayload` and `IpcResolveApproval` get `string command_sha256` with a new field number (the next free one in each message).
  - `convert.rs` copies it both ways.
  - The worker gate compares it with the held call (M2, already in 03 §6).
  - 06 §7.2, 06 §9 and 04 §4.2 annotated. Ordering: Q-12 re-blesses the `.binpb` baseline after F-06.
- **D36 (index 21). Accepted.** 05 T9(b) ("Người có quyền ... có audit") and T10 ("Người có quyền", guard "Có audit"), and 08 §2 route 85 (`task.retry_suspended` for both). T9(b) requires `resolve_permitted && narrowing_conditions_hold && audit_recorded`. T10 requires `resolve_permitted && audit_recorded`. 05 T9 and T10 guard cells annotated.
- **D37 (index 22). The architect decides option (a) for the code now; the PM confirms (P-2, 10.3). PM-confirmed on 2026-12-15: P-2 (a).** 05 §6.2 applies `non_retryable_errors` to the retry decision, and lease expiry carries the code `lease.expired` (09 §1, source control plane). Decision:
  - Idempotent task: T6/E10(b) only when `retry_allowed && budget_left`. Otherwise the existing budget-exhausted path applies: fence raised at once, E9 `lease.expired`, T12, `decision = fail`.
  - Non-idempotent task: T8, whatever the override. T8 is not a retry: the execution may still run with its current fence, and failing the task now would skip the cancel path that T10 requires for a live execution.
  - Both `lease_expired` functions take `retry_allowed`, and the two "open question" tests in `tests/transitions.rs` are rewritten.
  - The code is right under the other PM option too, because option (b) only adds a save-time rule (additive, M1 Validating ticket). The PM item does not block the freeze. 05 §8 annotated.
- **D38 (indices 23, 26). Accepted as is.** `pg-test-cluster.sh` rejects a port with a leading zero before the 5432 and range checks. `check.sh` runs `unset WB_BLESS_PROTO_BASELINE` near the top.
- **D39 (index 24). Modified.** A statement timeout is not set, because a later data migration may legitimately run long. Changes:
  - Before `pg_advisory_lock`, the runner runs `SET lock_timeout = '10min'` only when `current_setting('lock_timeout')` is `0`, so a URL `options=-c lock_timeout=...` (used by the test) wins. It resets the setting after the lock is taken.
  - A lock timeout (SQLSTATE 55P03) returns `MigrateError::Sql { version: 0, sqlstate: Some("55P03"), message: "migration lock held by another session" }`.
  - Known ceiling: a second runner that waits behind a migration longer than 10 minutes fails with this error and can be rerun.
  - Contract 2.11 annotated by this decision; C6 is not affected.
- **D40 (index 25). Accepted.** 02 §6.2 row 204 limits the extra condition to the organization scope ("organization: chỉ `admin`"). Changes:
  - Only `PUT /organizations/{id}/execution-policy` keeps `x-permission-condition`, with the existing text "organization scope admin only".
  - The workspace and project rows are plain `policy.edit`.
  - Contract 2.16 rows 38 to 40 are edited, and the routes.rs test "conditions are the seven" becomes five.
  - 08 §2 route row annotated with the same condition, so that C5 does not rest on 02 alone (08 wins on conflict).
  - Which admin that is (the `admin` role at organization scope, or the installation admin that 08 §2 tier 1 names as the granter of the organization ceiling) is PM item P-3 (10.3). The condition is free text, so the frozen C5 text stays valid under either answer; the M1 router implements the answer. Answered (b) on 2026-12-15: the installation admin.
- **D41 (index 28). Accepted, the test variant.** `descriptor.rs` lists `proto/workbench/node/v1/*.proto` on disk and asserts that the set equals the files of `FILE_DESCRIPTOR_SET`. `build.rs` does not change.
- **D42 (index 30). Accepted, the normalising variant.** `merge` sorts and deduplicates the `ports` of every `network.allow` element before it intersects. The validation of the snapshot does not change. An a26 case covers the reordered list.
- **D43 (indices 27, 29). Deferred.**
  - Index 27: test-only duplication in `migrate.rs`. The inline guard still refuses port 5432 and non-local hosts, and no contract is affected. The first `wb-store` ticket at M1 (ingest) deletes the inline database tests and adds `keep` to `common::TestDb`.
  - Index 29: run-stream events are written only by the control plane and never parsed from node input, so a malformed `user` actor is a control-plane bug, not an attack surface. The orchestrator ticket (M1) validates the actor id when kind is `user`, in `PlatformEvent::new` for the run stream. The stored JSON shape does not change.

### 10.3 Items for the PM

- **P-2 (D37; does not block W5 or G1).** A task definition can list `lease.expired` in `retry.non_retryable_errors`. The docs do not say what that means for lease expiry, which has no failure event. Options:
  - (a) Honour it: an idempotent task whose node is lost past the lease fails (E9, T12) instead of running a new attempt. A non-idempotent task still goes to Suspended, because its attempt may still be running.
  - (b) Refuse it: `lease.expired` (and `node.unreachable`) cannot be overridden. The definition is rejected at save, as 09 §1 already does for `policy.*` in `retryable_errors`.

  The architect recommends (a): it does what the author declared, and it is already built in W5. Approve with "P-2: (a)" or "P-2: (b)". With (b), the M1 Validating ticket adds the save-time rule; nothing built in W5 changes.

  **Answer (PM, 2026-12-15): (a)**, in the reply "Chấp nhận WB-001 phần A, 3 phần còn lại theo đề xuất của em". D37 stands as built. Recorded in 05 E9 and §8, and in 09 §1 and §2 row 2. No save-time rule is added.
- **P-3 (D40; does not block W5 or G1; needed before the M1 policy route).** Who may change the policy ceiling of an organization? 02 §6.2 says "organization: chỉ `admin`". 08 §2 tier 1 names "admin cài đặt" as the granter of that tier, but 08 §2 does not list policy editing among the installation-level permissions. Options:
  - (a) The `admin` role at organization scope. An organization's own admin can raise its own ceiling, inside the installation switches of 08 §2.
  - (b) The installation admin only. An organization admin can then only narrow, at workspace and project level. This fits a ceiling that an operator sets for each organization in a shared installation.

  In local mode (one admin) both are the same. The architect recommends (b) for the hosted case, because a ceiling that its own subject can raise is not a ceiling. Approve with "P-3: (a)" or "P-3: (b)".

  **Answer (PM, 2026-12-15): (b)**, in the same reply. At organization scope the caller must hold `policy.edit` there (the `x-permission`, unchanged) and be the installation admin (`is_installation_admin`, the meaning of the condition); an organization `admin` without the flag cannot, and narrows at workspace and project level. Not stated: whether the installation admin gets membership in every organization; the M1 policy-route ticket decides, security-reviewer checks. One rule, no local branch: in a local install the single admin is the installation admin (08 §11). No new permission name; `x-permission` stays `policy.edit`, and the frozen `x-permission-condition` text `organization scope admin only` stays valid, so C5 and its hash do not change. Recorded in 08 §2 and 02 §6.2. The M1 router implements it.
- P-1 (9.6): answered (b) on 2026-12-15 (see 9.6).

### 10.4 Wave W5 fix tasks

Order:
1. W5a: F-01 to F-05 and F-08, all in parallel.
2. W5b: F-06, Q-08, Q-10, Q-11. F-06 needs the F-03 payload field. Q tasks write against the contracts above.
3. W5c: F-07, Q-09, Q-12 (blesses the baseline), Q-13. They need a compiling `wb-proto`, so they start after F-06. `wb-server` depends on `wb-proto`, and F-07 regenerates `openapi.json` with the binary.
4. Q-05's live test prints the new hashes, A-1 writes the record, and the EM runs `scripts/check.sh`.

From W5a until F-06 lands, `cargo test --workspace` is expected red:
- `wb-proto`, and every crate that depends on it, does not compile until F-06, because of the new required field of D35.
- The A-25 vector fails until Q-11.
- The transition, migration and OpenAPI expectations fail until Q-08, Q-10 and Q-13.

Each engineer task runs `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test -p <its crate>` (`--lib` where a QA file is still red) and reports the output. securityReview is `true` for every task except Q-09 to Q-13.

| Task | Owner | Tier | Files | Indices | Contract |
|---|---|---|---|---|---|
| F-01 | backend-engineer | critical | `crates/wb-store/migrations/0001_baseline.sql`, `crates/wb-store/src/migrate.rs` | 0, 5, 6, 7, 15, 24 | C6 |
| F-02 | backend-engineer | critical | `crates/wb-domain/src/event.rs` | 1, 8, 16 | C3 |
| F-03 | backend-engineer | critical | `crates/wb-domain/src/command.rs` | 12, 13 (authorization), 20 (domain) | C2 |
| F-04 | backend-engineer | critical | `crates/wb-domain/src/policy.rs` | 11, 30 | C4 |
| F-05 | backend-engineer | critical | `crates/wb-domain/src/state/execution.rs`, `crates/wb-domain/src/state/task.rs`, `crates/wb-domain/src/error.rs` | 17, 18, 19, 21, 22 | C2 |
| F-06 | backend-engineer | critical | `proto/workbench/node/v1/command.proto`, `proto/workbench/node/v1/worker_ipc.proto`, `crates/wb-proto/src/convert.rs` | 2, 9, 13 (input), 20 (wire) | C1 |
| F-07 | backend-engineer | critical | `crates/wb-server/src/api/dto.rs`, `crates/wb-server/src/api/routes.rs`, `crates/wb-server/openapi.json` (regenerated) | 10, 25 | C5 |
| F-08 | devops-engineer | critical | `scripts/pg-test-cluster.sh`, `scripts/check.sh` | 23, 26 | none |
| Q-08 | qa-engineer | critical | `crates/wb-store/tests/migration.rs`, `crates/wb-store/tests/common/mod.rs` | tests for 0, 5, 6, 7, 15, 24 | none |
| Q-09 | qa-engineer | standard | `crates/wb-proto/tests/convert.rs` | tests for 1, 2, 8, 9, 12, 13, 16, 20 | none |
| Q-10 | qa-engineer | standard | `crates/wb-domain/tests/transitions.rs`, `crates/wb-domain/tests/errors.rs` | tests for 17, 18, 19, 21, 22 | none |
| Q-11 | qa-engineer | standard | `crates/wb-domain/tests/policy.rs`, `crates/wb-domain/tests/fixtures/{policy_snapshot.json,policy_snapshot.canonical.json,policy_snapshot.sha256}` | tests for 11, 30 | none |
| Q-12 | qa-engineer | standard | `crates/wb-proto/tests/proto_check.rs`, `crates/wb-proto/tests/descriptor.rs`, `crates/wb-proto/tests/baseline/workbench.node.v1.binpb` | 14, 28; bless for 20 | C1 (baseline) |
| Q-13 | qa-engineer | standard | `crates/wb-server/tests/openapi.rs` | tests for 25 | none |
| A-1 | solution-architect | n/a | as in section 3 W5 | 3, 4 | records C1 to C6 |

Deferred: 27 and 29 (D43).

Added in W5c: D44 (10.5) extends D21 to `command_to_proto` in F-06's `crates/wb-proto/src/convert.rs` (no contract hash) and flips one Q-09 case in `crates/wb-proto/tests/convert.rs`.

**F-01 migration 0001 and runner.**
- 0001:
  - D19: closing DO block after the grants.
  - D23: unique keys and composite foreign keys. Cross-table keys that need the target table to exist first go in the "Cycles" section with `ALTER TABLE ... ADD CONSTRAINT`.
  - D24: CHECK, composite key and set-once trigger; the trigger function uses `SET search_path = pg_catalog` like the others.
- `migrate.rs`: D39.
- Unit tests in `migrate.rs` only where pure. Run against the D-01 cluster.

**F-02 event rules.**
- D20 and D25 in `PlatformEvent::new`, one `EventError` variant per rule. Messages name the rule and never echo input.
- Add a unit test per rule, including the reviewer's bypass strings: `./_daemon/x`, `x/../_daemon/x`, `../../etc/passwd`, `/abs`, NUL, newline, `sha256 = "zz"`, `size_bytes = u64::MAX`, `mediaType` with CRLF, `fence = u64::MAX`, `sequence = u64::MAX`, worker-stream `fence = 0`, and run-stream `fence = 0` (accepted).
- Update the module doc.

**F-03 command.**
- D29: `WorkspaceDescriptor::validate`.
- D30: authorization snapshot id check, new `CommandError` variant.
- D35: `ResolveApprovalPayload.command_sha256` (required, format checked).
- Inline unit tests for each. `wb-proto` stops compiling until F-06; run `cargo test -p wb-domain`.

**F-04 policy.**
- D28: `is_safe_abs_path` character set; tool and MCP name format in `validate`, each with a `PolicyError` that names the field.
- D42: port normalisation in `merge`.
- Inline unit tests for both. The A-25 fixture belongs to Q-11.

**F-05 state machines and catalogue.**
- D32: `execution_failed` and `cancel_end` for `CancelConfirmed`; rewrite the doc comment of `stream_order_satisfied`.
- D33: `output_rejected`.
- D36: T9(b) and T10 guards; the `resolve_permitted` and `audit_recorded` doc comments name both rows.
- D37: `retry_allowed` in both `lease_expired` functions.
- D34: `retryable_by_default`.
- Update the module docs and the inline unit tests, including `non_idempotent_never_retries_without_positive_evidence`, which must keep `retry_allowed = true` for the `OutputRejected` case.

**F-06 proto and conversions.**
- D35: field `command_sha256` in both messages (next free number; no renumbering), copied both ways in `convert.rs`.
- D21: read-side rewrite in `payload_from_json`.
- D26: `recorded_at: None` in `event_from_proto`.
- D30: input `policySnapshotId` and `credentialMode` checks in `command_from_proto` and `command_to_proto`.
- Unit test of D21 in `convert.rs`: re-render a stored payload the way `jsonb` does (integer literal, no exponent) and read it back.

**F-07 server.**
- D27: hand-written `Debug` for `LoginRequest`, with a unit test that the formatted string does not contain the password.
- D40: condition only on the organization row, with its text unchanged. Update the inline test count.
- Runs in W5c: building `wb-server` needs `wb-proto` to compile again (F-06).
- Regenerate `openapi.json` with `cargo run -q -p wb-server -- openapi`; never edit it by hand.

**F-08 scripts.**
- D38.
- Prove `WB_PG_PORT=012470 scripts/pg-test-cluster.sh start` refuses before any `initdb`, with `lsof -i :5432` before and after.
- `shellcheck` if installed.

**Q-08 migration tests.**
- D19: two cases (direct `GRANT CREATE ON SCHEMA public TO wb_app`; `GRANT CREATE ON DATABASE` to `wb_app`). 0001 fails, leaving none of the 28 tables and no tracking row.
- D23: one 23503 case per new composite key, as `wb_app`, crossing organizations or projects.
- D24: an UPDATE of `policy_snapshot_id` or `credential_mode` after set gives the trigger error (23001). A `credential_mode` different from the snapshot's gives 23503. A snapshot id with NULL mode gives 23514.
- D39: a session as `wb_app` holds the lock key; `migrate` with `options=-c lock_timeout=1s` in the owner URL returns `Sql { version: 0, sqlstate: Some("55P03") }`. If the helper of `common/mod.rs` must learn to add the option, it stays inside the 2.11 guards.
- Fix any existing case the new keys break.

**Q-09 conversion tests.**
- A-23 additions: the F-02 bypass strings and bounds through `event_from_proto` on the worker stream; run-stream fence 0 accepted; a wire `recordedAt` comes back `None` (D26).
- A-20 addition: the `jsonb`-style payload (D21).
- A-22 additions:
  - `input.policySnapshotId`, `input.credentialMode` or `authorization.policySnapshotId` different from the snapshot (D30);
  - a `repoUrl` with userinfo, a space or a CR (D29);
  - `RESOLVE_APPROVAL` round trip carrying `commandSha256`, and a malformed one rejected (D35).

**Q-10 domain transition tests.**
- D32: `ExecutionFailed` and `CancelConfirmed` with `stream_order_satisfied = false` give `GuardFailed`; `CancelGraceExpired` does not need it.
- D33: the exhaustive `OutputRejected` expectation becomes `allowed && budget && idempotent`.
- D36: add `resolve_permitted` and `audit_recorded` to the `needed` lists of T9(b) and T10.
- D37: replace the two "open question" cases with the decided rule (idempotent and `retry_allowed = false`: E9 and T12; not idempotent: T8 and execution `GuardFailed { row: "E10(b)" }`).
- D34: `errors.rs` transcribes the 09 §1 column into an expected `(code, bool)` table, equal to `retryable_by_default` for every `ErrorCode::ALL`.

**Q-11 policy tests.**
- D28: rejected paths (each character class), rejected tool and MCP names, and the `repoPath` case.
- Rewrite the A-25 fixture without `"` and recompute the vector by hand per RFC 8785 with `shasum -a 256`.
- D42: an a26 case with `[443, 8443]` against `[8443, 443]`.

**Q-12 proto checks.**
- D31: the `presence changed` rule in `breaking_field`, and an A-12 case that clears `proto3_optional` and `oneof_index` on `Command.fence`.
- D41: a `descriptor.rs` test comparing the files on disk with the descriptor.
- After F-06, re-bless the baseline once with `WB_BLESS_PROTO_BASELINE=1 cargo test -p wb-proto --test proto_check`, then run it again without the variable.

**Q-13 OpenAPI tests.** Rows 38 to 40 as amended by D40: only the organization row expects a condition.

**Reviewers before merge.**
- security-reviewer reads F-01 (closing check, keys, trigger), F-02, F-03, F-04, F-06 and F-07. It checks:
  - that no rule echoes input in an error;
  - that the D19 check cannot pass while `wb_app` holds any DDL or owner path;
  - that the D28 character set is applied to every path field of the snapshot.
- code-reviewer reads every diff. It checks that no fix weakened an existing rule and that F-06 did not renumber a proto field.

### 10.5 EM decision D44 (W5c)

D21 extends to commands. `command_to_proto` applies the same rewrite (integers outside +-(2^53-1) become floats) to the stored `DISPATCH_TASK` input before parsing it, because the `command.payload` column is `jsonb` and re-renders large floats as integer literals exactly like `platform_event.payload`. Reason: F-06 raised it, the reviewer's scenario (index 2) is the same. A free-form integer >= 2^53 in an agent input is therefore not refused on read. The `fence` field is a typed value outside the free-form `input.context`, so it is not floated. Q-09's test `a22_open_question_a_command_input_integer_at_or_above_2_pow_53_is_still_refused` is flipped to assert this behaviour.

### 10.6 Decision D45 (W5e)

- **D45. The four findings of the second security review of 0001 are accepted.** They extend D19, D23 and D24 and change C6. Findings are numbered as in Q-08b, not by the indices of the first review list. Q-08b in `crates/wb-store/tests/migration.rs` tests each one. 07 §2 and §5 annotated.
  - Finding 0, `agent_execution` loses `DELETE`. The set-once trigger of D24 fires on `UPDATE` only, so `DELETE` plus `INSERT` of the same id (or `MERGE ... DELETE`) would bind the execution to another snapshot.
  - Finding 1, `command (workflow_run_id, organization_id)` and `command (agent_execution_id, organization_id)` become composite foreign keys, with `UNIQUE (id, organization_id)` on `workflow_run` and `agent_execution`. Without them, a command of one organization could name a run or an execution of another organization.
  - Finding 2, the closing check refuses `CREATE` on any schema except `pg_*` and `information_schema`. A schema named like the role is first in `search_path` (`"$user"`) and would shadow unqualified table names.
  - Finding 3, the closing check also refuses four grants that it missed before:
    - `INSERT` at table or column level on `schema_migration`;
    - `UPDATE` at column level on the three append-only tables and `schema_migration` (`has_table_privilege` does not see it);
    - any default ACL entry granting `wb_app`, because it would grant privileges on future objects;
    - any parameter ACL entry granting `wb_app`, because `SET` on `session_replication_role` turns off every trigger.

    Default and parameter ACL entries that grant `PUBLIC` are not checked.
