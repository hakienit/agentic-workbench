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
| W3 | B-07 proto/domain conversions; B-08 OpenAPI (C5); Q-02 domain tests; Q-03 proto checks; Q-04 migration tests | W2 done |
| W4 | Q-06 conversion tests; Q-07 OpenAPI tests | W3 done |
| W5 | First Q-05 freeze checker. Then A-1 (architect): freeze record with the hashes Q-05's live test prints, change procedure, fold decisions into `docs/p0`. Then the EM runs `scripts/check.sh`, and code-reviewer and security-reviewer read every diff | W4 done |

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
  - `wb-domain`: `serde` (derive), `serde_json`, `sha2`, `uuid` (serde), `time` (serde, formatting, parsing). No async runtime, DB or gRPC crate.
  - `wb-proto`: `prost` 0.14, `prost-types` 0.14, `pbjson`, `pbjson-types` (protobuf JSON mapping, version compatible with prost 0.14), `serde`, `serde_json`, `uuid`, `time` (for ID and timestamp conversion). Optional `tonic` =0.14.10 and `tonic-prost` =0.14.10. Build dependencies: `protox` 0.10, `prost-build` 0.14, `pbjson-build`, and an optional `tonic-prost-build` =0.14.10. Feature `grpc = ["dep:tonic", "dep:tonic-prost", "dep:tonic-prost-build"]`, so that a build without `grpc` pulls no `tonic*` crate at all. Fallback if pbjson does not support prost 0.14: `prost-reflect` with its serde feature, decided by the EM in W0.
  - `wb-store`: `tokio-postgres` (no TLS feature at M0), `tokio` (rt), `sha2`. Dev-dependency: `tokio` (macros, rt-multi-thread).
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

### 2.6 Command (`wb_domain::command`, B-04; C2)

- `CommandType`: `DISPATCH_TASK`, `CANCEL_EXECUTION`, `STOP_WORKER`, `RESOLVE_APPROVAL`, `UPLOAD_ARTIFACT`. `as_str()` returns these names, which are the values of `command.command_type`.
- `Command` carries the envelope of `docs/p0/06` §7.1 (`nodeId`, `executionId`, `fence` per D-17) and a payload enum. It has four variants; `UPLOAD_ARTIFACT` has no payload in P0, and constructing it is an error.

### 2.7 Policy snapshot (`wb_domain::policy`, B-04; C4)

```rust
pub struct PolicySnapshot { /* every field of docs/p0/08 §3, camelCase in JSON, schemaVersion = 1 */ }
impl PolicySnapshot {
    pub fn from_json(bytes: &[u8]) -> Result<Self, PolicyError>;   // unknown field = error
    pub fn canonical_json(&self) -> Vec<u8>;    // RFC 8785 (JCS), hash field excluded
    pub fn compute_hash(&self) -> String;       // "sha256:" + lowercase hex of SHA-256(canonical_json)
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
  - The stored payload JSON is part of C3, so these choices are frozen with it.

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
pub fn command_to_proto(c: &wb_domain::command::Command) -> pb::Command;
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
    Sql { version: u32, sqlstate: Option<String>, message: String },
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
  - `wb_app` is the application role. 0001 grants it DML on every table of 07 §3. On `platform_event`, `audit_record` and `execution_policy_snapshot` it gets only `SELECT` and `INSERT`; on `schema_migration` it gets only `SELECT`. It gets no DDL and owns nothing.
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
| 38 to 40 | PUT /api/v1/{organizations,workspaces,projects}/{id}/execution-policy | policy.edit (condition: organization scope admin only) |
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
- Covers: A-19 to A-23 (code). Tests in Q-06.

**B-08 OpenAPI (C5).** Owner `backend-engineer`. Tier `critical`: the route-to-permission map becomes frozen and feeds CI-08 at M1. securityReview `true`.
- Files: `crates/wb-server/src/main.rs`, `crates/wb-server/src/api/{mod.rs,routes.rs,dto.rs,openapi.rs}`, `crates/wb-server/openapi.json`.
- Do: contract 2.16. Generate `openapi.json` with the command; never edit it by hand. The DTOs for the full-body routes use the domain value and state types of 2.3 and 2.4.
- Covers: A-27, A-28 (code). Tests in Q-07.

**Q-02 domain tests.** Owner `qa-engineer`. Tier `standard`. securityReview `false`.
- Files: `crates/wb-domain/tests/{transitions.rs,values.rs,errors.rs,policy.rs}` and `crates/wb-domain/tests/fixtures/{policy_snapshot.json,policy_snapshot.canonical.json,policy_snapshot.sha256}`.
- Do:
  - A-14: transcribe every row of 05 §2 to §4 yourself, as a second pair of hands; the parameterised cases must also equal `ROWS`.
  - A-15: no-row pairs return `NoRow`.
  - A-16 and A-17: all accepted strings, plus rejected ones. Include an uppercase string, a leading digit, a trailing space, 64 characters and the empty string, and check that the seven A-39 ids parse.
  - A-18: the code-to-class table transcribed from 09 §1 equals `ErrorCode::ALL` and `retry_class`.
  - A-24: a fixture that sets every field of 08 §3.
  - A-25: write the canonical file by hand per RFC 8785 and compute the vector with `shasum -a 256`. Changing each non-`hash` field changes the hash; changing `hash` does not.
  - A-26: one case per merge rule.
- Covers: A-14, A-15, A-16, A-17, A-18, A-24, A-25, A-26.

**Q-03 proto checks.** Owner `qa-engineer`. Tier `standard`. securityReview `false`.
- Files: `crates/wb-proto/tests/descriptor.rs`, `crates/wb-proto/tests/proto_check.rs`, `crates/wb-proto/tests/baseline/workbench.node.v1.binpb`.
- Do:
  - `proto_check.rs` holds `fn lint(&FileDescriptorSet) -> Vec<String>` and `fn breaking(baseline, current) -> Vec<String>` per 2.9.
  - A-07: lint of the live descriptor is empty.
  - A-12: an in-memory mutation of the descriptor (remove a field; renumber a field) makes `breaking` non-empty.
  - A-13: adding a field with a new number keeps it empty.
  - The live breaking test compares the committed baseline to the current descriptor. `WB_BLESS_PROTO_BASELINE=1 cargo test -p wb-proto --test proto_check` rewrites the baseline; run it once now.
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
  - Missing variables fail the test with a message naming `scripts/pg-test-cluster.sh`.
- Covers: A-30 to A-40.

### W4

**Q-06 conversion tests.** Owner `qa-engineer`. Tier `standard`. securityReview `false`.
- Files: `crates/wb-proto/tests/convert.rs`.
- Do:
  - A-19: one sample per event type, round-tripped through proto binary. `NODE_HEARTBEAT` goes through `heartbeat_*`.
  - A-20: the 27 stored types, round-tripped through `payload_to_json` and `payload_from_json`. Also assert lowerCamelCase keys.
  - A-21: an unknown `reason`, an unknown `kind`, `policy.denied` on the worker stream, and `confirmed = false` on the worker and daemon streams; each is rejected.
  - A-22: the four commands, round-tripped.
  - A-23: one broken envelope per stream kind, for example a `node` event with `workspaceId`; each is rejected.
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
- Status is `candidate` for all six contracts. The architect sets `frozen` when the PM accepts part A (G1, OQ-2 (b)).
- Optional: ADR-0020 for the migration runner, `schema_migration`, the `wb_app` name and the Postgres 17 pin, if the EM wants it (section 6).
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
- **Role names in 0001.** `wb_app` is fixed, and the owner is whoever runs `migrate`. Tests use `WB_TEST_OWNER_DATABASE_URL` and `WB_TEST_APP_DATABASE_URL`, not the production names. This decision is not in `docs/p0`; A-1 folds it into 07 §5. It is an ADR candidate (ADR-0020).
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
