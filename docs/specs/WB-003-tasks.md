# WB-003: task split

Spec: `docs/specs/WB-003.md`, approved by the PM on 2026-12-15 with every recommended default (PM-1 (a), PM-2 (b), PM-3 (b), PM-4 (a), T-1 to T-17). Written by solution-architect, 2026-12-15. Where this file differs from the spec, this file wins. Two differences: no type is added to `wb-domain`, because every `wb-domain` file is in the frozen C2 (the role function, the HTTP error codes and the secret wrappers live in `wb-server`); and the metrics are hand-written Prometheus text instead of the `prometheus` crate of T-10 (a), which needs the PM's confirmation (section 9 item 7). Updated 2026-12-15 with the W0 result: section 9 records each decision and its reason; the contracts of section 2 and the tasks of section 3 already read as decided.

Subagents cannot start other subagents, so the EM runs the waves in order. Within a wave every task touches files no other task touches. A task that finds it needs a file owned by another task, or a new dependency, stops and reports to the EM. It does not edit the file. Where a task in a wave calls a function that a sibling task of the same wave writes, the full signature is in section 2 and the dependency is named in the task; the EM merges the wave, then runs `cargo check --workspace --all-targets` before the next wave.

Gates per wave. W2 and W3 are gated by `cargo check --workspace --all-targets` and the unit tests of the touched crates: much of what they write is not reachable from `main` until W4, and `wb-server` is a binary crate, so clippy's `dead_code` would fire. The full `scripts/check.sh` (with `clippy -D warnings`) gates the end of each part. An item written in part A that only part B uses (`validate::slug`, `description`, `repo_url`, `role`; `ApiError::last_admin`, `not_found_field`; `guard::Target::Scope`) carries `#[expect(dead_code, reason = "used by B-12 or B-13")]`; the part B task that first uses it removes the attribute (a stale `expect` fails the build, so none is forgotten).

Parts A, B and C are accepted separately and in that order. Waves W1 to W4 build part A, W5 and W6 part B, W7 part C. The EM asks the PM to accept a part when its criteria pass by `scripts/check.sh` and its reviews are done.

## 1. Waves

| Wave | Part | Tasks (run in parallel) | Starts when |
|---|---|---|---|
| W0 | - | R-01 tech-researcher (questions of section 2.1; done 2026-12-15, section 9); E-1 EM edits to `.claude/README.md` (section 7) | now |
| W1 | A | B-01 dependencies, versions and module layout; A-1 architect folds T-3, T-5, T-6, T-8, T-9, T-12, T-14 into `docs/p0` | W0 done |
| W2 | A | B-02 C5 change; B-03 config, logging, metrics; B-04 store core (pool, auth, audit, scope reads, schema check, failpoint); B-05 auth primitives (password, throttle, token); B-06 policy function; B-07 HTTP primitives (error, extractors, validation); Q-01 OpenAPI tests to 67 routes; Q-02 acceptance harness; D-01 `scripts/check.sh` | W1 merged |
| W3 | A | B-08 server wiring (middleware stack, state, router, guard, session layer, ops routes, serve) | W2 merged |
| W4 | A | B-09 auth handlers, `admin create`, `main.rs`, mount list; B-10 users and audit routes; Q-03 part A tests. Then A-2 (C5 hash in `freeze.json`), EM runs `scripts/check.sh`, code-reviewer and security-reviewer read every diff, PM accepts part A | W3 merged |
| W5 | B | B-11 tenancy store writes and the `projects` module | part A accepted |
| W6 | B | B-12 tenancy routes and the mount list; B-13 member routes; Q-04 part B tests. Then EM check, reviews, PM accepts part B | W5 merged |
| W7 | C | B-14 `wb-workflow` lint and empty `orchestrator`, `--version` of daemon and worker; Q-05 guard checks (CI-02, CI-03, CI-06 (c), CI-07, CI-11, versions, seed scan, access log). Then EM check, reviews, PM accepts part C | part B accepted |

## 2. Contracts

Every later task depends on these. A change to a contract goes through the EM to the architect.

### 2.1 Dependencies (W0 questions, then B-01)

Only B-01 creates or changes any `Cargo.toml` and `Cargo.lock`. B-01 declares every dependency that W2 to W7 need, including dev-dependencies, so later tasks never touch them. Every third-party crate is pinned once in `[workspace.dependencies]`.

Already resolved in `Cargo.lock` (through `tonic` 0.14.10 and `tokio-postgres` 0.7.19): `axum` 0.8.9, `axum-core` 0.5.6, `tower` 0.5.3, `hyper` 1.13.1, `hyper-util` 0.1.22, `http` 1.6.0, `http-body` 1.1.0, `http-body-util` 0.1.5, `bytes` 1.12.2, `matchit` 0.8.4, `base64` 0.22.1 and 0.23.1, `getrandom` 0.2.17 and 0.4.4, `rand` 0.10.5, `rand_core` 0.10.1, `tracing` 0.1.45, `uuid` 1.26.1, `time` 0.3.55, `tokio` 1.54.2, `libc` 0.2.191, `async-trait` 0.1.92. Pin exactly these, so no second copy enters the tree.

Declarations (final, from the W0 result; reasons in section 9). In `[workspace.dependencies]` the entry carries the version and `default-features = false` where stated (a member cannot turn off defaults that the workspace entry turns on); the member line carries the features.

| Crate | Workspace entry | Declared by | Features in the member |
|---|---|---|---|
| `axum` | `{ version = "0.8.9", default-features = false }` | `wb-server` | `http1`, `tokio`, `matched-path` (no `json`, no `query`, no `macros`, no `tracing`) |
| `tokio` | existing `1.54.2` | `wb-server` | `rt-multi-thread`, `macros`, `net`, `signal`, `sync`, `time` |
| `tower` | `"0.5.3"` | `wb-server` | `util` |
| `tracing` | `"0.1.45"` | `wb-server` | default |
| `argon2` | `"0.6.0"` | `wb-server` | default (`alloc`, `getrandom`, `password-hash`); never `parallel` |
| `getrandom` | `"0.4.4"` | `wb-server` | none |
| `base64` | `"0.22.1"` | `wb-server`; `wb-acceptance` (dev) | default |
| `rpassword` | `"7.5.5"` | `wb-server` | none |
| `uuid` | existing `~1.26` | `wb-server`, `wb-store` | `v7`; `wb-acceptance` (dev) none |
| `time` | existing `0.3.55` | `wb-server` | `formatting` (stated, not left to unification through `wb-domain`) |
| `sha2`, `serde`, `serde_json` | existing | `wb-server`; `sha2`, `serde_json` also `wb-acceptance` (dev) | as today |
| `deadpool-postgres` | `"0.14.2"` | `wb-store` | default (`rt_tokio_1`) |
| `tokio-postgres` | existing `0.7.19` | `wb-acceptance` (dev) | as the workspace entry |
| `tokio` (dev) | existing | `wb-acceptance` | `rt-multi-thread`, `macros`, `process`, `time`, `net` |
| `hyper` | `"1.13.1"` | `wb-acceptance` (dev) | `client`, `http1` |
| `hyper-util` | `"0.1.22"` | `wb-acceptance` (dev) | `client-legacy`, `http1`, `tokio` |
| `http-body-util` | `"0.1.5"` | `wb-acceptance` (dev) | none |
| `http` | `"1.6.0"` | `wb-acceptance` (dev) | default |
| `bytes` | `"1.12.2"` | `wb-acceptance` (dev) | default |

Also:
- Root `[workspace.package]`: add `version = "0.1.0"`; every member gets `version.workspace = true` (3C-08).
- Features: `wb-store` `failpoints = []`; `wb-server` `failpoints = ["wb-store/failpoints"]`.
- `wb-workflow`, `wb-daemon`, `wb-worker`, `wb-domain`, `wb-proto`: no new dependency.
- `wb-acceptance` dev-dependencies are outside the third-party rules of CI-01 (WB-001 2.14); nothing else may depend on `wb-acceptance`.

Expected new crates in `Cargo.lock` (B-01 reports the real list from the lockfile diff): `argon2` 0.6.0, `password-hash` 0.6.1 (0.6.0 is yanked), `phc` 0.6.1, `base64ct` 1.8.3, `blake2` 0.11.0, `deadpool-postgres` 0.14.2 with the `deadpool` and `deadpool-runtime` versions it resolves (the researcher's 0.13.1 and 0.3.1 are the pins of 0.15.0, not of 0.14.2), `rpassword` 7.5.5, `rtoolbox` 0.0.6, `signal-hook-registry` 1.4.9. Anything else that appears is reported by name, with the crate that pulls it, before the EM merges.

Must NOT be declared by anyone in WB-003 (each is either not needed or hand-written; section 9 says which): `tracing-subscriber`, `prometheus`, `lazy_static`, `tower-http`, `thiserror`, `anyhow`, `secrecy`, `fail`, `rand`, `rand_core`, `password-hash`, `phc` (use the `argon2::` re-exports), `serde_urlencoded`, `serde_path_to_error`, `url`, `hex`, `subtle`, `zeroize`, `ureq`, `reqwest`, `libc`; `deadpool-postgres` or `tokio-postgres` in `wb-server` (CI-01). One conditional exception: if B-01 finds that a type of 2.7 is not reachable through any `argon2::` path, B-01 itself declares `password-hash` 0.6.1 (or `phc` 0.6.1) in `wb-server` with no features (already in the tree through `argon2`, so no new crate) and reports it. Otherwise, if a task finds it needs one of these, it stops and reports to the EM.

Where the contracts of section 2 need something a crate would usually give, it is hand-written in the named file: lower-case hex of the session id (`token.rs`), constant-time compare of the metrics bearer token (`ops.rs`, XOR-fold over equal-length bytes, length difference is a plain mismatch), the `WB_PUBLIC_URL` parser (`config.rs`), the query parser (`extract.rs`, 2.12), the cookie header parser (`session.rs`), the `occurredAt` text with 6 fractional digits (`wb-store` `audit.rs`, from the `OffsetDateTime` parts, no `time` feature), the log `ts` (`logging.rs`), the Prometheus text (`metrics.rs`).

**W0 questions for the tech-researcher** (each answer: exact version, licence, MSRV, and whether it builds on Rust 1.88 and 1.99.0). All thirteen were answered on 2026-12-15; the answers and the decisions taken on them are in section 9.
1. `axum` 0.8.9 as resolved by `tonic` 0.14.10: which features does `tonic` already enable; does a direct dependency with `http1, json, query, tokio, matched-path` add a second copy? Is `axum::extract::MatchedPath` available in a middleware added with `Router::layer` (outer layer), or only with `Router::route_layer`? What does a fallback or `method_not_allowed_fallback` see? Does `axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())` work in 0.8.9?
2. `argon2` (RustCrypto): newest version that builds on 1.88; how it generates a salt (`password-hash` `SaltString::generate` and which `rand_core` it wants); PHC string output. The current OWASP Password Storage Cheat Sheet Argon2id configurations (memory, iterations, parallelism), quoted from the sheet with its date. Do not answer from memory.
3. `deadpool-postgres`: newest version compatible with `tokio-postgres` 0.7.19 and Rust 1.88; how to build a pool from a URL string with `NoTls`; how `sslmode` in the URL behaves with `NoTls` (does `require` fail at connect, does `prefer` fall back to clear text).
4. `prometheus` crate: newest version on 1.88; default features to turn off (`protobuf`?) so that only the text encoder is built; licence.
5. `tracing-subscriber`: version, and whether its `json` feature can emit exactly the fields `ts, level, service, version, instance_id, kind, msg, target` at the top level; if not, confirm that a hand-written `FormatEvent` (or `Layer`) with `serde_json` is the smaller path.
6. `base64` 0.22.1: confirm `URL_SAFE_NO_PAD` engine; why two versions are in the lockfile and which one `wb-server` should name.
7. CSPRNG for 32-byte session tokens and the Argon2 salt: `getrandom` 0.4.4 (`fill`) directly, or `rand_core` `OsRng`; which one `argon2` already pulls.
8. No-echo terminal prompt for `wb-server admin create` (T-5): `rpassword` (version, licence, dependencies), or `libc` termios by hand; which is smaller given the current tree.
9. Postgres 17 (minimum 15): does `INSERT ... ON CONFLICT (user_id, organization_id, workspace_id, project_id) DO UPDATE` infer the unique index `membership_scope_key` created `NULLS NOT DISTINCT`, and does it then treat two NULL `workspace_id` as a conflict? Cite the Postgres documentation.
10. clippy `disallowed-methods`: is `clippy.toml` looked up from the crate's manifest directory upward (so `crates/wb-workflow/clippy.toml` applies to `wb-workflow` only under `cargo clippy --workspace`)? What does clippy on Rust 1.99.0 do with an entry whose path does not resolve in the crate (`rand::random` while `wb-workflow` has no `rand`): ignored, warning, or error under `-D warnings`; is there an `allow-invalid` key, and since which version?
11. HTTP client for the harness in `wb-acceptance` dev-dependencies: `hyper-util` legacy client (already in the lockfile) with `http-body-util`, or `ureq`. Requirements: set any `Host` and `Origin` header by hand (421 tests), send a body that is not valid UTF-8 and an arbitrary `Content-Type`, read `Set-Cookie` raw, no cookie jar, no redirects. Recommend the one that adds fewest crates.
12. A common-password list: source, licence (must allow redistribution in the repository), size; we bundle only the entries of 12 or more characters, lower-cased. Recommend one.
13. `matchit` 0.8.4 (axum 0.8.9 router): can routes with different parameter names at the same segment be registered together (`/api/v1/projects/{projectId}` and `/api/v1/projects/{id}/members`; `/api/v1/organizations/{orgId}/workspaces` and `/api/v1/organizations/{id}/members`)? Does `MatchedPath` return the registered string exactly? The C5 paths are frozen and 3C-07 asserts `{projectId}`. (Answered: the pairs register together; no mapping through `ROUTES` is needed. B-08 proves the byte-exact template by a unit test, section 9 item 14.)

### 2.2 Module layout (files created empty by B-01; later tasks fill them and never edit `mod.rs` or `lib.rs`)

`crates/wb-server/src/`:
- `main.rs`: B-09 (B-01 adds only the `mod` lines: `mod api; mod config; mod logging; mod metrics; mod node_gateway; mod policy; mod projects;`).
- `config.rs`, `logging.rs`, `metrics.rs`: B-03.
- `policy.rs`: B-06.
- `projects.rs`: B-11.
- `node_gateway/mod.rs`: B-01, one doc comment ("gRPC listener of M2; empty at M1"), nothing else (3C-01).
- `api/mod.rs`: B-01: `pub mod audit; pub mod auth; pub mod dto; pub mod error; pub mod extract; pub mod guard; pub mod members; pub mod middleware; pub mod mounts; pub mod openapi; pub mod ops; pub mod router; pub mod routes; pub mod serve; pub mod state; pub mod tenancy; pub mod validate;`
- `api/routes.rs`, `api/dto.rs`, `api/openapi.rs`, `crates/wb-server/openapi.json`: B-02.
- `api/error.rs`, `api/extract.rs`, `api/validate.rs`: B-07.
- `api/middleware.rs`, `api/state.rs`, `api/router.rs`, `api/guard.rs`, `api/ops.rs`, `api/serve.rs`, `api/auth/session.rs`: B-08.
- `api/mounts.rs`, `api/planned-routes.txt`: B-09 in W4, then B-12 in W6.
- `api/auth/mod.rs`: B-01: `pub mod handlers; pub mod password; pub mod session; pub mod throttle; pub mod token; pub mod users;`
- `api/auth/password.rs`, `api/auth/throttle.rs`, `api/auth/token.rs`, `api/auth/common-passwords.txt`: B-05.
- `api/auth/handlers.rs`: B-09. `api/auth/users.rs`, `api/audit.rs`: B-10.
- `api/tenancy.rs`: B-12. `api/members.rs`: B-13.

Why `serve.rs` sits in `api/`: CI-02 allows `axum` only under `crates/wb-server/src/api/` (3C-01), and binding the listener uses `axum::serve`.

`crates/wb-store/src/`:
- `lib.rs`: B-01 adds `pub mod audit; pub mod auth; pub mod db; pub mod failpoint; pub mod projects;` and `pub use db::{Db, StoreError};` next to the existing `migrate` lines.
- `db.rs`, `failpoint.rs`, `auth.rs`, `audit.rs`, and the schema check in `migrate.rs`: B-04. `projects.rs`: the read functions by B-04 (W2), the write functions by B-11 (W5).

`crates/wb-workflow/src/`: `lib.rs` gets `pub mod orchestrator;` (B-01); `orchestrator.rs` and `crates/wb-workflow/clippy.toml`: B-14.

`crates/wb-daemon/src/main.rs`, `crates/wb-worker/src/main.rs`: B-14.

`crates/wb-acceptance/tests/`: `support/` (Q-02), test files of Q-01 (only `crates/wb-server/tests/openapi.rs`), Q-03, Q-04, Q-05 as listed in their tasks.

### 2.3 Configuration (environment; A-1 records it in `docs/p0/01` §9.1)

Read once at start by `config::Config::from_env(lookup: &dyn Fn(&str) -> Option<String>) -> Result<Config, ConfigError>` (pure; the lookup is `std::env::var` in `main`, a map in unit tests). `ConfigError` names the variable and never prints a value.

| Variable | Used by | Default | Rule |
|---|---|---|---|
| `WB_DATABASE_URL` | `serve`, `admin create` | required | app role URL. No TLS to Postgres at M1 (T-11): `Db::connect` (2.5) refuses `sslmode=require` with an error naming `sslmode`; `verify-ca`, `verify-full` and any unknown value fail to parse and are refused the same way; `disable`, `prefer` and no `sslmode` all connect in clear text, and the startup line says `db_tls` `off` (2.10). `WB_MIGRATION_DATABASE_URL` does not go through `Db::connect`, so `migrate` does not apply this refusal (unchanged WB-001 code) |
| `WB_MIGRATION_DATABASE_URL` | `migrate` only | required for `migrate` | `serve` and `admin create` exit 1 if it is set, naming it (3A-01) |
| `WB_PUBLIC_URL` | `serve` | required | `https://host[:port]`, or `http://` only with host `127.0.0.1` or `localhost`; anything else exits 1 (3A-03); no path other than `/`, no query, no user info |
| `WB_HTTP_ADDR` | `serve` | `0.0.0.0:8080` | socket address |
| `WB_SESSION_ABSOLUTE_TTL_SECONDS` | `serve` | `43200` | integer 1 to 604800 |
| `WB_SESSION_IDLE_TTL_SECONDS` | `serve` | `1800` | integer 1 to 86400, at most the absolute TTL |
| `WB_LOGIN_FAIL_LIMIT` | `serve` | `5` | integer 1 to 1000000 |
| `WB_LOGIN_ADDR_PER_MINUTE` | `serve` | `20` | integer 1 to 1000000 |
| `WB_METRICS_TOKEN` | `serve` | empty | empty: `/metrics` answers 404 |
| `WB_LOG_LEVEL` | all | `info` | `error`, `warn`, `info`, `debug`, `trace` |
| `WB_LOG_FORMAT` | all | `json` | `json` or `text`; the harness always uses `json` |
| `WB_CLI_LOGIN_ENABLED` | `serve` | `true` | `true` or `false`; only read and audited at M1 (3A-31) |
| `WB_API_KEY_TO_PERSONAL_NODES` | `serve` | `false` | as above |
| `WB_API_KEY_RELAY_VERIFIED` | `serve` | `false` | as above |
| `WB_FAILPOINTS` | `serve`, feature `failpoints` only | empty | comma-separated failpoint names; ignored (never read) in a build without the feature |

`WB_MASTER_KEY_FILE` and `WB_AUDIT_KEY_FILE` are not read at M1 (T-12). Any other `WB_` variable is ignored.

### 2.4 Commands (`main.rs`, T-5)

- `wb-server serve`: start sequence in `api::serve::run` (2.10).
- `wb-server migrate`: `wb_store::migrate(&WB_MIGRATION_DATABASE_URL)`; exit 0 on success, 1 on error with the `MigrateError` text (3A-04).
- `wb-server admin create --email <email> --display-name <name>`: reads the password as one line from stdin; when stdin is a terminal, prompts twice without echo and refuses a mismatch. The password is never an argument. Creates an active installation admin through `api::auth::handlers::admin_create`; exit 0, or 1 with a reason (password rule, duplicate email, database). Audited `user.created`, `actor_type` `system` (3A-09 to 3A-11, 3A-26).
- `wb-server openapi`: unchanged.
- `wb-server --version` (and `wb-daemon --version`, `wb-worker --version`): prints `<binary> <CARGO_PKG_VERSION>` and a newline to stdout, exit 0 (3C-08).
- No argument, an unknown one, or extra ones: usage to stderr, exit 2 (the existing test `contract_wb_server_without_arguments_exits_2_with_usage` stays green; the unit test in `main.rs` that treats `serve` as unknown is changed by B-09).
- Exit codes: 0 success, 1 runtime or configuration error, 2 usage.

### 2.5 `wb-store` API (B-04 and B-11)

Errors (`db.rs`):

```rust
pub enum StoreError {
    Unavailable(String),                       // pool or connection failure, SQLSTATE class 08, 57P
    UniqueViolation { constraint: String },    // 23505
    ForeignKey { constraint: String },         // 23503
    Check { constraint: String },              // 23514, 23502
    Failpoint(&'static str),
    Config(&'static str),                      // the database URL is refused (Db::connect); fixed text, never the URL
    Other(String),
}
```

`Display` prints the variant, the SQLSTATE and the constraint name only. It never prints the Postgres `DETAIL` or `message`, because they carry row values (for example the duplicate email). `impl From<tokio_postgres::Error>` and `From<deadpool_postgres::PoolError>`.

Pool (`db.rs`):

```rust
pub struct Db { /* deadpool_postgres::Pool */ }
impl Db {
    pub async fn connect(url: &str, max_size: usize) -> Result<Db, StoreError>;
    pub async fn client(&self) -> Result<Conn, StoreError>;
    pub async fn ping(&self) -> Result<(), StoreError>;                    // SELECT 1
    pub fn target(&self) -> &str;   // "<host>:<port>/<dbname>" from the parsed Config, for the startup log; never user or password
}
```

`Db::connect` (T-11), in this order:
1. `url.parse::<tokio_postgres::Config>()`. A parse error becomes `StoreError::Config("database URL does not parse; sslmode, if set, must be disable or prefer")`. The tokio-postgres error text is not used: some of its parse messages quote characters of the input, which may be the password. `verify-ca` and `verify-full` end here.
2. `match cfg.get_ssl_mode()` (checked in the 0.7.19 source; `SslMode` is `#[non_exhaustive]` with `Disable`, `Prefer`, `Require`; the default when the URL has no `sslmode` is `Prefer`): `Disable` or `Prefer`: call `cfg.ssl_mode(SslMode::Disable)`, so no SSLRequest is ever sent; `Require` and any other value: `StoreError::Config("sslmode=require is refused: no TLS to Postgres at M1")`.
3. Build the pool from that `Config`: `deadpool_postgres::Manager::from_config(cfg, tokio_postgres::NoTls, ManagerConfig { recycling_method: RecyclingMethod::Fast })`, then `Pool::builder(mgr).max_size(max_size).runtime(Runtime::Tokio1).build()`. The URL string is not kept. The call names are the researcher's reading of the 0.15.0 docs; B-04 follows the 0.14.2 API where it differs. The order of the four steps and the two error texts are the contract.
4. `ping()` once. The pool is lazy, so without it an unreachable database would show only at the first request; with it `serve` and `admin create` exit 1 at start (3A-02).

`serve` uses `max_size` 16, `admin create` 1.

CI-01 allows `tokio-postgres` and `deadpool-postgres` only in `wb-store`, so `wb-server` never names a type of those crates. `tokio_postgres::GenericClient` is sealed and not implemented by a pooled connection, and `.transaction()` on a pooled connection returns `deadpool_postgres::Transaction`, so the store uses the deadpool types. `db.rs` re-exports what callers need:

```rust
pub type Conn = deadpool_postgres::Object;
pub type Tx<'a> = deadpool_postgres::Transaction<'a>;
pub use deadpool_postgres::GenericClient;                      // sealed; Sync is a supertrait
pub async fn begin(conn: &mut Conn) -> Result<Tx<'_>, StoreError>;   // conn.transaction()
pub async fn commit(tx: Tx<'_>) -> Result<(), StoreError>;           // so callers never see tokio_postgres::Error
```

(`Db::client` returns `Conn`.) A `Tx` dropped without `commit` rolls back. Every read takes `c: &impl GenericClient` (written `c` below); every write takes `tx: &Tx<'_>` (written `tx`), so no write runs outside a transaction. A caller passes `&tx` inside a transaction. Outside one it passes the pooled connection as `&conn` (`Conn` is `deadpool_postgres::Object`, which implements `deadpool_postgres::GenericClient` itself; `&*conn` does not compile: B-01 probed deadpool-postgres 0.14.2). B-04 states the form in the doc comment of `Conn`. Ids are UUIDv7, generated in the store.

Naming rule for CI-03 (3C-02): a function that writes starts with `insert_`, `update_`, `upsert_`, `delete_`, `revoke_`, `set_` or `touch_`; readers start with `get_`, `list_`, `count_`, `latest_` or are `scope_chain`, `schema_status`, `append`. `audit::append` may be called from any module. Callers name write functions by full path (`wb_store::auth::insert_user(...)`); `use wb_store::auth` and `use wb_store::projects` (or of an item in them) are forbidden in `wb-server`, so CI-03 can find every call by text.

`failpoint.rs`:

```rust
#[cfg(feature = "failpoints")] pub fn armed(name: &str) -> bool; // reads WB_FAILPOINTS once (OnceLock)
#[cfg(not(feature = "failpoints"))] pub const fn armed(_: &str) -> bool { false }
```

Failpoints at M1: `store.audit_fail` (inside `audit::append`, before the insert; returns `StoreError::Failpoint("store.audit_fail")`). A-1 adds it to the FJ-5 list of `docs/p0/10` §7.3.

`auth.rs` (writers called only from `crate::api::auth::*`):

```rust
pub struct UserRow { pub id: Uuid, pub email: String, pub display_name: String, pub password_hash: String,
                     pub status: UserStatus, pub is_installation_admin: bool,
                     pub created_at: OffsetDateTime, pub last_login_at: Option<OffsetDateTime> }
pub struct SessionUser { pub session_id: String, pub user: UserRow, pub last_seen_at: OffsetDateTime }
pub async fn count_users(c) -> Result<i64, StoreError>;
pub async fn get_user(c, id: Uuid) -> Result<Option<UserRow>, StoreError>;
pub async fn get_user_by_email(c, email: &str) -> Result<Option<UserRow>, StoreError>;   // citext compare
pub async fn list_users(c, after: Option<Uuid>, limit: i64) -> Result<Vec<UserRow>, StoreError>; // id ascending
pub async fn insert_user(tx, email: &str, display_name: &str, password_hash: &str, is_installation_admin: bool) -> Result<UserRow, StoreError>;
pub async fn set_user_status(tx, id: Uuid, status: UserStatus) -> Result<Option<UserRow>, StoreError>;
pub async fn set_password_hash(tx, id: Uuid, password_hash: &str) -> Result<Option<UserRow>, StoreError>;
pub async fn set_last_login(tx, id: Uuid) -> Result<(), StoreError>;
pub async fn insert_session(tx, session_id: &str, user_id: Uuid, absolute_ttl_seconds: i64) -> Result<(), StoreError>; // expires_at = now() + ttl
pub async fn get_session_user(c, session_id: &str, idle_ttl_seconds: i64) -> Result<Option<SessionUser>, StoreError>;
    // not revoked, expires_at > now(), last_seen_at > now() - idle, user active; Postgres clock only
pub async fn touch_session(c, session_id: &str, min_interval_seconds: i64) -> Result<(), StoreError>;
    // UPDATE ... SET last_seen_at = now() WHERE id = $1 AND last_seen_at < now() - interval; autocommit is allowed for this one write
pub async fn revoke_session(tx, session_id: &str) -> Result<bool, StoreError>;
pub async fn revoke_user_sessions(tx, user_id: Uuid) -> Result<u64, StoreError>;
```

`touch_session` interval: `min(60, idle_ttl / 2)` seconds, at least 1 (T-3).

`audit.rs`:

```rust
pub struct NewAudit<'a> {
    pub organization_id: Option<Uuid>,
    pub actor_type: ActorType,            // wb_domain::entity
    pub actor_id: Option<Uuid>,
    pub action: &'a str,                  // names of 2.11
    pub target_type: &'a str,             // "app_user", "organization", "workspace", "project", "membership", "audit_record", "installation"
    pub target_id: Option<String>,
    pub outcome: AuditOutcome,
    pub correlation_id: Option<Uuid>,
    pub details: serde_json::Value,       // object; integers, strings, bools, null only; no secret
    pub client_ip: Option<IpAddr>,
}
pub struct AuditRow { /* every column of audit_record */ }
pub async fn append(tx: &Tx<'_>, rec: &NewAudit<'_>) -> Result<AuditRow, StoreError>;
pub async fn list_audit(c, before_seq: Option<i64>, limit: i64) -> Result<Vec<AuditRow>, StoreError>; // chain_seq descending
pub async fn latest_audit(c, action: &str) -> Result<Option<AuditRow>, StoreError>;
```

`append` is the last statement of its transaction, in four statements (PM-3 (b), ADR-0020):
1. `SELECT pg_advisory_xact_lock(0x7762_5f61_7564_6974)` (the ASCII bytes of `wb_audit`). It is the last lock the transaction takes; no caller takes a lock after `append`.
2. `SELECT chain_seq, hash FROM audit_record ORDER BY chain_seq DESC LIMIT 1`, and `SELECT now()`. No row: `chain_seq` 1 and `prev_hash` 32 zero bytes.
3. `hash = SHA-256(prev_hash || canonical_json(record))`, computed in Rust.
4. `INSERT` with explicit `id`, `chain_seq`, `occurred_at` (the `now()` read in step 2), `prev_hash`, `hash`.

Canonical JSON of a record: one JSON object with exactly the keys `actorId, actorType, action, chainSeq, clientIp, correlationId, details, id, occurredAt, organizationId, outcome, targetId, targetType`, keys sorted by byte value at every level (including inside `details`), no whitespace, absent values as `null`, UUIDs lower-case hyphenated, `occurredAt` as RFC 3339 UTC with exactly 6 fractional digits and `Z` (formatted by hand from the parts of the UTC `OffsetDateTime`, `{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z` with microseconds = `nanosecond() / 1000`; no `time` feature), `clientIp` as its text form, integers as JSON integers, no floats anywhere. The function `audit::canonical_json(&AuditRow) -> Vec<u8>` is public and unit-tested with a fixed record and its expected bytes.

`projects.rs` reads (B-04, W2; used by the guard):

```rust
pub enum ScopeRef { Organization(Uuid), Workspace(Uuid), Project(Uuid) }
pub struct ScopeChain {
    pub organization_id: Uuid, pub workspace_id: Option<Uuid>, pub project_id: Option<Uuid>,
    pub org_role: Option<MemberRole>, pub workspace_role: Option<MemberRole>, pub project_role: Option<MemberRole>,
}
pub async fn scope_chain(c, user_id: Uuid, scope: ScopeRef) -> Result<Option<ScopeChain>, StoreError>;
    // None: the object does not exist or is archived. The roles are the caller's membership rows at each level.
```

`projects.rs` writes and lists (B-11, W5; writers called only from `crate::projects`):

```rust
pub async fn insert_organization(tx, slug: &str, name: &str) -> Result<OrgRow, StoreError>;
pub async fn insert_workspace(tx, org: Uuid, slug: &str, name: &str) -> Result<WorkspaceRow, StoreError>;
pub async fn insert_project(tx, org: Uuid, ws: Uuid, slug: &str, name: &str, description: Option<&str>,
                            repo_url: Option<&str>, created_by: Uuid) -> Result<ProjectRow, StoreError>;
pub async fn upsert_membership(tx, user: Uuid, org: Uuid, ws: Option<Uuid>, project: Option<Uuid>,
                               role: MemberRole, created_by: Uuid) -> Result<MembershipRow, StoreError>;
    // INSERT ... ON CONFLICT (user_id, organization_id, workspace_id, project_id) DO UPDATE SET role = EXCLUDED.role
    // (W0 question 9: the NULLS NOT DISTINCT index is inferred and two NULL workspace_id conflict; read from the
    //  Postgres 15 and 17 source, not stated in the docs, so B-11's store test is the proof)
pub async fn delete_membership(tx, user: Uuid, org: Uuid, ws: Option<Uuid>, project: Option<Uuid>) -> Result<Option<MembershipRow>, StoreError>;
pub async fn lock_organization(tx, org: Uuid) -> Result<bool, StoreError>;   // SELECT ... FOR UPDATE
pub async fn count_org_admins(tx, org: Uuid) -> Result<i64, StoreError>;     // org-level rows with role admin
pub async fn get_project(c, id: Uuid) -> Result<Option<ProjectRow>, StoreError>;
pub async fn list_organizations_for(c, user: Uuid, after: Option<Uuid>, limit: i64) -> Result<Vec<OrgRow>, StoreError>;
    // organizations where the user has a membership at any level; id ascending
pub async fn list_workspaces(c, org: Uuid, after: Option<Uuid>, limit: i64) -> Result<Vec<WorkspaceRow>, StoreError>;
pub async fn list_projects(c, ws: Uuid, after: Option<Uuid>, limit: i64) -> Result<Vec<ProjectRow>, StoreError>;
pub async fn list_members(c, scope: &ScopeChain, after: Option<Uuid>, limit: i64) -> Result<Vec<MembershipRow>, StoreError>;
    // rows exactly at that scope (not inherited), joined with app_user for email and display name; user_id ascending
```

Rows are plain structs with the table columns (B-11 defines `OrgRow`, `WorkspaceRow`, `ProjectRow`, `MembershipRow` with `email` and `display_name`).

Schema check (`migrate.rs`, B-04):

```rust
pub enum SchemaStatus { Current, Missing, Behind { db: u32, binary: u32 }, Ahead { db: u32, binary: u32 }, ChecksumMismatch { version: u32 } }
pub async fn schema_status(c) -> Result<SchemaStatus, StoreError>; // reads schema_migration with the app role (it has SELECT)
```

### 2.6 Session token and cookie (T-3, ADR-0010)

- Token: 32 bytes from the OS CSPRNG, encoded base64url without padding (43 characters). The cookie value is that string.
- `user_session.id` = lower-case hex SHA-256 of the ASCII bytes of the cookie value (64 characters; the frozen CHECK).
- A cookie value that does not match `^[A-Za-z0-9_-]{43}$` is treated as no session (401 on a session route) without a database query.
- Set on login: `Set-Cookie: wb_session=<value>; HttpOnly; Secure; SameSite=Lax; Path=/` (no `Domain`, no `Max-Age`, no `Expires`: the server decides expiry).
- Cleared on logout and on `POST /me/password`: `Set-Cookie: wb_session=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0`.
- The cookie value is never logged, never stored, never in an audit record. `token.rs` exposes `struct SessionToken(String)` with `Debug` printing `SessionToken(<redacted>)`, `fn generate() -> SessionToken`, `fn parse(&str) -> Option<SessionToken>`, `fn session_id(&self) -> String`, `fn cookie_header(&self) -> HeaderValue` and `fn clear_cookie_header() -> HeaderValue`.

### 2.7 Passwords (T-2, ADR-0010)

- Argon2id, version 0x13, stored as the PHC string (`$argon2id$v=19$m=19456,t=2,p=1$...`). Constants in `password.rs`, named and not taken from `Default`: `M_COST_KIB: u32 = 19456`, `T_COST: u32 = 2`, `P_COST: u32 = 1`, output 32 bytes, salt 16 bytes. Source, OWASP Password Storage Cheat Sheet (source commit `4d7a5dbd`, 2026-12-13, read 2026-12-15): "Use Argon2id with a minimum configuration of 19 MiB of memory, an iteration count of 2, and 1 degree of parallelism." The security-reviewer signs the numbers.
- Build: `Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(M_COST_KIB, T_COST, P_COST, Some(32))?)`. Hash with the crate's own salt: `PasswordHasher::hash_password(password_bytes)` with the default `getrandom` feature draws a 16-byte salt from the OS (`phc::Salt::generate()` is the explicit form if the 0.6.0 API needs one). Verify by parsing the stored PHC string and calling `PasswordVerifier::verify_password`; the parameters come from the stored string, so raising them later keeps old hashes valid. Every type is named through `argon2::` re-exports; no direct `password-hash` or `phc` dependency. If an item B-05 needs is not re-exported, B-05 stops and reports (adding `password-hash` 0.6.1 with no features would add no crate to the tree, but only B-01 edits Cargo files).
- No `parallel` feature: p=1, and the hashing pool is bounded by the semaphore below. Worst case memory is about 19 MiB times the permits.
- Rules (`password.rs`, `fn check_new(password: &str, email: &str) -> Result<(), &'static str>`): at least 12 Unicode scalar values, at most 1024 bytes, not only whitespace, not in the bundled list (compared lower-cased), not equal to the email (case-insensitive). The error is a fixed reason text, never the password.
- The bundled list `common-passwords.txt` (B-05, `include_str!`): source SecLists, file `Passwords/Common-Credentials/xato-net-10-million-passwords-100000.txt` at commit `c205c36a445bff37f8e58a9ec829105cd4975c58`; kept are the entries of 12 or more Unicode scalar values, lower-cased, de-duplicated, sorted, one per line. Header lines start with `#` (an entry that itself starts with `#` is dropped) and name the source URL with that commit, the author (Mark Burnett, 2015), the SecLists licence (MIT, covering the collection), and the data licence as found: "public domain per the author's 2015 statement, quoted second-hand; Chưa xác minh". B-05 records the final entry count in the header and in its report. The PM or the EM decides before any release whether that legal basis is enough (WB-004 licence item PM-7).
- Hashing and verifying run in `tokio::task::spawn_blocking` behind a `tokio::sync::Semaphore` of `std::thread::available_parallelism()` permits: `struct Hasher { fn new() -> Hasher; async fn hash(&self, pw: Secret) -> Result<String, HashError>; async fn verify(&self, pw: Secret, phc: Option<&str>) -> bool }`. `phc = None` (unknown email) verifies against a dummy PHC string made at start, so the time does not reveal whether the email exists.
- `struct Secret(String)`: `Debug` prints `Secret(<redacted>)`; no `Display`; no `Serialize`. Request DTOs that carry a password keep the hand-written redacting `Debug` (as `LoginRequest`).
- The API creates non-admin users only. Installation admins come only from `wb-server admin create` (PM-4 (a)).

### 2.8 Login throttle (T-6, T-8)

In memory, one `Throttle` per server, behind a `std::sync::Mutex` (`throttle.rs`):

```rust
pub struct Throttle { /* limits + maps */ }
pub enum Verdict { Allow, Limited { retry_after_seconds: u64 } }
impl Throttle {
    pub fn new(fail_limit: u32, addr_per_minute: u32) -> Throttle;
    pub fn check(&self, email_lower: &str, addr: IpAddr, now: Instant) -> Verdict; // counts the attempt for the address
    pub fn record_failure(&self, email_lower: &str, now: Instant);
    pub fn record_success(&self, email_lower: &str);
}
```

- Per address: at most `addr_per_minute` attempts in any 60-second window; the next answers 429 with `Retry-After` = seconds until the oldest attempt leaves the window.
- Per email: after `fail_limit` consecutive failures, every attempt answers 429 until `last_failure + min(2 s * 2^(failures - fail_limit), 900 s)`; the right password does not get through during that time (3A-17). Success resets the email. A throttled attempt is not a failure and does not extend the delay.
- Client address is the socket peer only; forwarded headers are ignored (T-8; weak behind an edge proxy, documented in A-1).
- Maps are capped at 100 000 entries each; when full, the oldest entry is dropped. `ponytail:` the cap bounds memory; a distributed flood is out of scope (spec risk list). Lost on restart (accepted, T-6).

### 2.9 HTTP: error body, codes, status matrix (T-15)

Error body: `{"error":{"code":string,"message":string,"field"?:string}}`, unchanged C5 `ErrorResponse`. `field` only when one field is at fault. No request id in the body (02 §6.1, 09 §5 as changed on 2026-12-15); the id is in `X-Request-Id`.

Codes (`api/error.rs`, a separate set outside `wb_domain::error::ErrorCode`):

| Status | `code` | `field` | Message (fixed text, no value from the request) |
|---|---|---|---|
| 400 | `input.invalid` | the field, when known | which rule failed |
| 401 | `auth.unauthenticated` | - | "authentication required", or for login "invalid email or password" (identical body in the three cases of 3A-15) |
| 403 | `auth.forbidden` | - | "not allowed" |
| 403 | `request.origin_mismatch` | - | "origin not allowed" |
| 404 | `not_found` | `userId` only in 3B-11 | "not found" |
| 409 | `conflict.duplicate` | `slug` or `email` | "already exists" |
| 409 | `conflict.last_admin` | - | "an organization needs at least one admin" |
| 413 | `request.too_large` | - | "request body too large" |
| 415 | `request.unsupported_media_type` | - | "content type must be application/json" |
| 421 | `request.misdirected` | - | "host not served" |
| 429 | `rate.limited` | - | "too many attempts"; header `Retry-After: <seconds>` |
| 500 | `internal.error` | - | "internal error" (detail only in the log, without values) |
| 503 | `service.not_ready` | - | the failed check names, comma-separated (M1: `database`) |

`ApiError` (`error.rs`) is the one error type of handlers and layers: `pub struct ApiError { status: StatusCode, code: &'static str, message: &'static str, field: Option<String>, retry_after: Option<u64> }` with constructors per row (`ApiError::invalid(field: Option<&str>, msg)`, `unauthenticated()`, `login_failed()`, `forbidden()`, `origin_mismatch()`, `not_found()`, `not_found_field(f)`, `duplicate(field)`, `last_admin()`, `too_large()`, `unsupported_media_type()`, `misdirected()`, `rate_limited(secs)`, `internal()`, `not_ready(&'static str)`), `impl IntoResponse`, and `impl From<StoreError>` (`UniqueViolation` on a slug or email constraint becomes `duplicate` with that field; anything else `internal`, logged with the store error's `Display`).

Status matrix, by predicates on `RouteSpec` (B-02 implements them in `routes.rs` and declares them in `openapi.rs`; Q-01 tests them):

| Status | Declared on |
|---|---|
| 400 | request body present, or a list route (`limit`, `cursor`) |
| 401 | `permission.needs_session()`, plus `login` and `getMetrics` |
| 403 | `permission.can_refuse()`, plus every method other than GET (the `Origin` check) |
| 404 | a path parameter, plus `getMetrics` (token not configured) |
| 409 | every method other than GET (unchanged) |
| 413, 415 | every method other than GET |
| 421, 500 | every operation |
| 429 (with `Retry-After` header) | `login` only |
| 503 | `getReadyz` only |

Not declared: the 404 of an unmounted route (it is not served yet, 3B-27) and the 404 that replaces 405 (below).

Router behaviour that every task relies on:
- A path that matches no mounted route, and a mounted path with a method that is not mounted, both answer 404 `not_found` (`fallback` and `method_not_allowed_fallback`). No 405 is ever sent.
- A path parameter that is not a UUID answers 404 `not_found` (no 400: the object cannot exist).
- A query that does not parse answers 400 `input.invalid` with `field` `limit` or `cursor`.
- Every 4xx and 5xx body is the error body above, including the ones the framework would make itself (3B-29).

### 2.10 Middleware stack and start sequence (B-08)

Order, outermost first; each step answers by itself and stops the request when it refuses:
1. Request id: a UUIDv7 per request, in the request extensions and in `X-Request-Id` of every response, including 421 and 404 (3B-29).
2. Access log and metrics: one log line per request with `kind` `access`, `method`, `route` (the matched route pattern from `MatchedPath`, or `<unmatched>`), `status`, `duration_ms`, `request_id`; never the raw path, the query, a header value or a body (3C-07). Increments `wb_http_requests_total{route,method,status}` with the same `route` value; `method` is one of `GET`, `HEAD`, `POST`, `PUT`, `DELETE`, `PATCH`, `OPTIONS`, else `OTHER`, so a client cannot grow the label set. `MatchedPath` is visible here because steps 1 to 5 are added with `Router::layer`, which runs after routing and also wraps both fallbacks (W0 question 1, read from the axum 0.8.9 source). Never wrap the finished `Router` from outside: routing has not run there. For an unmatched path `MatchedPath` is absent and the value is `<unmatched>`. Conditional fallback, used only if B-08's unit test of this step fails: the session layer (step 6) records the route into a response extension that this step reads.
3. Host check: the `Host` header must be one of: the authority of `WB_PUBLIC_URL`, `127.0.0.1:<listen port>`, `localhost:<listen port>`. Otherwise 421 (3A-07). Applies to every route, `/healthz` included (consequence for WB-004: health probes and scrapers send one of these hosts).
4. `Origin` and content type, for every method other than GET and HEAD: `Origin` must equal the origin of `WB_PUBLIC_URL`; when that host is `127.0.0.1` or `localhost`, the other loopback form with the same scheme and port is accepted too. Missing or other: 403 `request.origin_mismatch`. When the request has a body (`Content-Length` above 0, or `Transfer-Encoding`), `Content-Type` must be `application/json` (parameters such as `charset=utf-8` allowed): otherwise 415. A POST without a body needs no `Content-Type` (3A-08).
5. Body limit 64 KiB: a larger `Content-Length` answers 413 at once; `ApiBody` reads at most 64 KiB and answers 413 beyond (T-7).
6. Session layer (`api::auth::session`, a `route_layer`): finds the `RouteSpec` of the matched (method, path) in `ROUTES`; if `permission.needs_session()`, resolves the `wb_session` cookie (2.6) with `get_session_user`, calls `touch_session`, and puts a `Caller` into the request extensions; no valid session: 401 `auth.unauthenticated`. No `ROUTES` row for the (method, path): pass the request through unchanged, so a method that is not mounted reaches the 404 fallback of 2.9 (a mounted route without a row cannot exist once CI-08 is green). This case does occur: `Router::route_layer` wraps each MethodRouter's own fallback, so a wrong method on a mounted path runs this layer.
7. Handler, in this order: path parameters (`IdPath`, 404 when not a UUID); `guard::check` exactly once (2.13) unless its label is `public`, `authenticated` or `metrics.bearer`; then the body (`ApiBody::parse`, 2.12) and query; then the work. Authorization comes before body validation, so a caller without the permission gets 403 or 404 (and the `denied` record of 3B-05), never a 400 that confirms the route accepted the input shape.

`router::build` assembles in this order: one `.route(path, method_router)` per distinct path (registering one path twice panics in axum, so mounts are grouped by path first); `.method_not_allowed_fallback(not_found)` (it applies only to MethodRouters registered before the call); `.fallback(not_found)`; `.route_layer(step 6)`; then `.layer(...)` for steps 5 to 1, so step 1 is the outermost. B-08 unit tests prove, with `tower::ServiceExt::oneshot`: a wrong method on a mounted path answers 404 `not_found` with `X-Request-Id`; a bad `Host` on that request and on an unmatched path answers 421; the access line of a request to `/api/v1/projects/{uuid}` carries `route` byte-equal to `/api/v1/projects/{projectId}`, and an unmatched path carries `<unmatched>`. The ordering of `method_not_allowed_fallback` against the layers is derived from source, not tested upstream, hence these tests.

The listener is served with connect info (`SocketAddr`), so `extract::ClientIp` is the socket peer: `axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(signal)` (both available with the features of 2.1; the combination is believed to compile and B-08 confirms).

`api::serve::run(config: Config, mounts: Vec<Mount>) -> Result<(), ServeError>` (start sequence of `serve`; every refusal exits 1 before binding):
1. Configuration already validated by `Config::from_env` (3A-01, 3A-03).
2. `Db::connect(&WB_DATABASE_URL, 16)` (2.5: refuses `sslmode=require`, pings once), then `schema_status`: anything but `Current` exits 1 naming the versions or the migration (3A-02). A refused URL or a database that cannot be reached at start also exits 1, the message prefixed `WB_DATABASE_URL: ` and never containing the URL.
3. The three switches: compare with `details` of `latest_audit("install.config_changed")`; different or none: append one record, `actor_type` `system`, `details` `{"cliLoginEnabled":b,"apiKeyToPersonalNodes":b,"apiKeyRelayVerified":b}` (3A-31).
4. Build the router from `mounts` (2.14), bind `WB_HTTP_ADDR`, log one line `kind` `startup` with the bound address, the version, the public URL, `db` = `Db::target()` and `db_tls` = `"off"` (T-11: the operator sees that the database link is clear text), then serve until SIGTERM or SIGINT, then drain and exit 0.

### 2.11 Audit actions and refusals (T-9; A-1 records the names in `docs/p0/08` §12)

| Action | When | `target_type` / `target_id` | Organization | `details` |
|---|---|---|---|---|
| `auth.login` | every login attempt that reaches the credential check or the throttle | `app_user` / user id when the email exists, else none | none | `{"reason": "ok" or "bad_password" or "unknown_email" or "disabled" or "throttled"}`; never the email when it does not exist (it may be a mistyped password), never the password or token |
| `user.created` | `POST /users`, `admin create` | `app_user` / new id | none | `{"isInstallationAdmin": bool}` |
| `user.disabled` | disable | `app_user` / id | none | `{"sessionsRevoked": n}` |
| `user.password_reset` | reset-password | `app_user` / id | none | `{"sessionsRevoked": n}` |
| `user.password_changed` | `POST /me/password` | `app_user` / caller | none | `{"sessionsRevoked": n}` |
| `organization.created` | create | `organization` / id | its id | `{"slug": s}` |
| `workspace.created` | create | `workspace` / id | org id | `{"slug": s}` |
| `project.created` | create | `project` / id | org id | `{"slug": s, "workspaceId": id}` |
| `membership.set` | `PUT .../members/{userId}` | `membership` / membership id | org id | `{"userId": id, "role": r, "scope": "organization" or "workspace" or "project"}` |
| `membership.removed` | `DELETE .../members/{userId}` | `membership` / membership id | org id | `{"userId": id, "scope": ...}` |
| `audit.read` | `GET /audit-records` answered 200 | `audit_record` / none | none | `{"limit": n}` |
| `install.config_changed` | `serve` start, values differ or no earlier record | `installation` / none | none | the three switches |

- Success records are appended in the same transaction as the action, as its last statement; if `append` fails, the action rolls back and the answer is 500 (3A-27, 3B-07).
- A 403 on a state-changing route appends one record with the action the caller attempted, `outcome` `denied`, in its own transaction after the refused one rolled back (3B-05). A 401 or 404 appends nothing, except login.
- Failed logins append `outcome` `denied` in their own transaction. If that append fails, login answers 500.
- `actor_type` `user` with the caller's id for HTTP actions; `system` with no id for `admin create` and `install.config_changed`. `client_ip` is the socket peer for HTTP actions.

### 2.12 Extractors and validation (B-07)

- `ApiBody`: an extractor that only reads the raw bytes (2.10 step 5); `fn parse<T: DeserializeOwned>(&self) -> Result<T, ApiError>` parses with `serde_json::from_slice::<T>`, called by the handler after `guard::check` (2.10 step 7); every DTO has `deny_unknown_fields`. Syntax error, wrong type or invalid UTF-8: 400 `input.invalid` without `field`; `unknown field` or `missing field`: 400 with `field` set to the name serde reports. `ponytail:` the field name is taken from serde's message text (`unknown field \`x\``); a structured error path needs `serde_path_to_error`, add it if the message format changes.
- No `axum::Json` and no `axum::extract::Query` (the `json` and `query` features are off, 2.1). Responses with a JSON body go through `pub fn json_response<T: Serialize>(status: StatusCode, body: &T) -> Response` in `extract.rs`: `serde_json::to_vec`, header `Content-Type: application/json`; a serialisation failure answers `ApiError::internal()`.
- `PageQuery { limit: i64, cursor: Option<String> }`, parsed by hand from `uri.query()` (`PageQuery::from_uri(&Uri) -> Result<PageQuery, ApiError>`): split on `&`, each pair on the first `=`; keys other than `limit` and `cursor` are ignored; a key given twice is 400 with that `field`; no percent-decoding is done, so a value containing `%` or `+` is 400 with that `field` (neither a decimal `limit` nor a base64url cursor needs encoding); an empty value is 400 with that `field`. `limit`: ASCII digits only, default 50, 1 to 200, else 400 `field` `limit`. Cursor: base64url without padding of either 16 bytes (a UUID, for id-ordered lists) or 8 bytes big-endian (a `chain_seq`, for audit). `fn uuid_cursor(&self) -> Result<Option<Uuid>, ApiError>` and `fn seq_cursor(&self) -> Result<Option<i64>, ApiError>`; a wrong length or encoding is 400 `field` `cursor`. `nextCursor` is present only when the page is full (`items.len() == limit`) and is the cursor of the last item.
- `IdPath`: path parameters read with `axum::extract::RawPathParams` (no feature needed) and parsed with `Uuid::parse_str`; not a UUID, or any rejection, is 404.
- `ClientIp(IpAddr)`: from `ConnectInfo<SocketAddr>`.
- `validate.rs` (pure, unit-tested): `slug(field, s)`: `^[a-z][a-z0-9-]{0,62}$`; `name(field, s)`: 1 to 200 Unicode scalar values after trimming, no control and no bidi characters (the set of `docs/p0/08` §3 `abs-path`), stored trimmed; `description`: at most 2000, same character rule, empty means none; `email`: 3 to 254 bytes, exactly one `@`, no whitespace, no control characters, stored as given (the column is `citext`); `repo_url`: the D29 rules of `wb_domain::command` (absolute `https://`, host present, no user info, no fragment), reimplemented here because that function is private in the frozen C2; `role(s)`: one of the four role names, else 400 `field` `role`.

### 2.13 Permission check (B-06, B-08)

`policy.rs` (pure, no IO; unit tests prove 3B-18):

```rust
pub struct ScopeRoles { pub org: Option<MemberRole>, pub workspace: Option<MemberRole>, pub project: Option<MemberRole> }
pub enum Decision { Allow, Deny, Hidden }
pub fn role_grants(role: MemberRole, perm: Permission) -> bool;      // the role table of docs/p0/08 §2
pub fn is_installation_permission(perm: Permission) -> bool;         // user.manage, org.create, secret.write, audit.read, node.enroll_shared
pub fn decide(perm: Permission, is_installation_admin: bool, roles: Option<&ScopeRoles>) -> Decision;
```

`decide`: an installation permission is `Allow` when `is_installation_admin`, else `Deny` (no scope). A scoped permission with `roles` absent or all three `None` is `Hidden`; when any role on the chain grants the permission it is `Allow`; otherwise `Deny` (every role holds `scope.read`, so a member who lacks the permission sees 403, not 404). Roles inherit downward: the organization role applies to every workspace and project of it, the workspace role to its projects. `is_installation_admin` gives nothing at scope level (PM-2 (b)).

`guard.rs`, the one function every handler with a permission label calls:

```rust
pub enum Target { Installation, Scope(wb_store::projects::ScopeRef) }
pub async fn check(state: &AppState, caller: &Caller, perm: Permission, target: Target,
                   deny_action: Option<&'static str>) -> Result<Option<ScopeChain>, ApiError>;
```

It loads the chain with `wb_store::projects::scope_chain` (object missing: 404), calls `policy::decide`, maps `Deny` to 403 and `Hidden` to 404, and on `Deny` with `deny_action` set appends the `denied` record of 2.11 in its own transaction (append failure: 500). Handlers pass `deny_action` on state-changing routes and `None` on reads. It returns the chain on `Allow` so the handler uses the stored organization and workspace ids, never ids from the body (3B-01, 3B-19).

### 2.14 Router, mounts, planned routes (B-08, B-09, B-12)

```rust
// api/router.rs
pub struct Mount { pub method: routes::Method, pub path: &'static str, pub handler: axum::routing::MethodRouter<AppState> }
pub fn build(state: AppState, mounts: Vec<Mount>) -> axum::Router;   // groups by path, applies 2.10
pub fn check_mounted(mounted: &[(routes::Method, &str)], planned: &[(routes::Method, &str)]) -> Vec<String>;
    // empty when: every mounted pair is a ROUTES row and is not planned; mounted ∪ planned = ROUTES; no duplicate.
    // Each problem is one line naming the (method, path).
pub fn planned() -> Vec<(routes::Method, &'static str)>;              // parses planned-routes.txt (include_str!)
```

- `api/planned-routes.txt`: one `METHOD /path` per line, the ROUTES rows not mounted, sorted. After part A it holds 54 lines; after part B 38.
- `api/mounts.rs`: `pub fn all() -> Vec<Mount>` concatenating `ops::mounts()`, `auth::handlers::mounts()`, `auth::users::mounts()`, `audit::mounts()` (part A), then `tenancy::mounts()` and `members::mounts()` (part B); and `pub const MAX_PLANNED: usize` (54, then 38). Its unit tests: `check_mounted(all(), planned())` is empty (3B-24) and `planned().len() <= MAX_PLANNED` (3B-27, "can only shrink"; lowering the constant is the only allowed edit).
- Every handler module exposes `pub fn mounts() -> Vec<Mount>`.

Mounted at the end of part A (13): `POST /api/v1/auth/login`, `POST /api/v1/auth/logout`, `GET /api/v1/me`, `POST /api/v1/me/password`, `GET /api/v1/users`, `POST /api/v1/users`, `POST /api/v1/users/{userId}/disable`, `POST /api/v1/users/{userId}/reset-password`, `GET /api/v1/audit-records`, `GET /api/v1/openapi.json`, `GET /healthz`, `GET /readyz`, `GET /metrics`. Added in part B (16): `GET` and `POST /api/v1/organizations`, `GET` and `POST /api/v1/organizations/{orgId}/workspaces`, `GET` and `POST /api/v1/workspaces/{wsId}/projects`, `GET /api/v1/projects/{projectId}`, and the nine `members` routes.

`AppState` (`api/state.rs`, `Clone`, cheap): `db: wb_store::Db`, `config: Arc<Config>`, `hasher: Arc<Hasher>`, `throttle: Arc<Throttle>`, `metrics: Arc<Metrics>`, `listen_port: u16`. `Caller` (request extension): `user_id: Uuid`, `email: String`, `display_name: String`, `is_installation_admin: bool`, `session_id: String`.

### 2.15 Routes of WB-003 (C5 after B-02)

All bodies JSON with `deny_unknown_fields`. Errors: the matrix of 2.9 applies to every route; listed below are the cases each route produces. Local and hosted mode answer the same (3B-28).

```
POST /api/v1/auth/login                      Permission: public (08 §2)
Body: { "email": string, "password": string }
200: UserDto; Set-Cookie of 2.6; a valid session cookie sent with the request is revoked first (3A-14)
Errors: 400 input.invalid, 401 auth.unauthenticated (wrong password, unknown email, disabled: identical bodies),
        403 request.origin_mismatch, 413, 415, 429 rate.limited + Retry-After
Audit: auth.login, every attempt (2.11)

POST /api/v1/auth/logout                     Permission: authenticated
Body: none. 204; revokes the session; clears the cookie
Errors: 401, 403 request.origin_mismatch

GET /api/v1/me                               Permission: authenticated
200: UserDto. Errors: 401

POST /api/v1/me/password                     Permission: authenticated (new, PM-4 (a), 08 §2)
Body: ChangePasswordRequest { "currentPassword": string, "newPassword": string }
204; sets the hash, revokes every session of the caller in the same transaction, clears the cookie
Errors: 400 input.invalid field newPassword (rules of 2.7), 401, 403 auth.forbidden (wrong current password; nothing changes; audited denied),
        403 request.origin_mismatch, 413, 415
Audit: user.password_changed

GET /api/v1/users?limit&cursor               Permission: user.manage (installation)
200: UserPage { "items": UserDto[], "nextCursor"?: string }   (id ascending)
Errors: 400 limit|cursor, 401, 403 auth.forbidden

POST /api/v1/users                           Permission: user.manage
Body: CreateUserRequest { "email": string, "displayName": string 1-200, "password": string }
201: UserDto (isInstallationAdmin false; never a password or hash field)
Errors: 400 field email|displayName|password, 401, 403 (audited denied user.created), 409 conflict.duplicate field email, 413, 415
Audit: user.created

POST /api/v1/users/{userId}/disable          Permission: user.manage
Body: none. 200: UserDto (status disabled); revokes every session of that user in the same transaction
Errors: 401, 403 (audited denied), 404
Audit: user.disabled

POST /api/v1/users/{userId}/reset-password   Permission: user.manage
Body: ResetPasswordRequest { "password": string }
200: UserDto; sets the hash; revokes every session of that user in the same transaction
Errors: 400 field password, 401, 403 (audited denied), 404, 413, 415
Audit: user.password_reset

GET /api/v1/audit-records?limit&cursor       Permission: audit.read (installation)
200: AuditRecordPage { "items": AuditRecordDto[], "nextCursor"?: string } newest first (chain_seq descending)
Errors: 400 limit|cursor, 401, 403 auth.forbidden (not audited: a read)
Audit: audit.read, in the same transaction as the read

GET /api/v1/openapi.json                     Permission: authenticated. 200: the committed document
GET /healthz                                 Permission: public. 200 {"status":"ok"} without touching the database
GET /readyz                                  Permission: public. 200 {"status":"ok"} when ping and schema_status Current; else 503 service.not_ready "database"
GET /metrics                                 Permission: metrics.bearer. Token empty: 404. Header "Authorization: Bearer <token>" compared in
                                             constant time; wrong or missing: 401. 200 text/plain; version=0.0.4; charset=utf-8 with wb_http_requests_total and wb_auth_logins_total{outcome}
```

Part B:

```
GET /api/v1/organizations?limit&cursor       Permission: authenticated, filtered by membership at any level
200: OrganizationPage (id ascending). Errors: 400 limit|cursor, 401

POST /api/v1/organizations                   Permission: org.create (installation)
Body: CreateOrganizationRequest { "slug", "name" }
201: OrganizationDto; same transaction: membership admin for the caller, created_by caller (PM-2 (b))
Errors: 400 field slug|name, 401, 403 (audited denied organization.created), 409 conflict.duplicate field slug (slugs are unique across the installation), 413, 415
Audit: organization.created

GET /api/v1/organizations/{orgId}/workspaces?limit&cursor   Permission: scope.read on the organization
200: WorkspacePage. Errors: 400, 401, 404 (no role at the organization)

POST /api/v1/organizations/{orgId}/workspaces               Permission: org.manage on the organization
Body: CreateWorkspaceRequest { "slug", "name" }
201: WorkspaceDto (organizationId from the path's stored row)
Errors: 400 field slug|name or unknown field, 401, 403 (audited denied workspace.created), 404, 409 duplicate slug in the organization, 413, 415
Audit: workspace.created

GET /api/v1/workspaces/{wsId}/projects?limit&cursor          Permission: scope.read on the workspace
GET /api/v1/projects/{projectId}                             Permission: scope.read on the project
POST /api/v1/workspaces/{wsId}/projects                      Permission: project.create on the workspace
Body: CreateProjectRequest { "slug", "name", "description"?, "repoUrl"? }
201: ProjectDto (organizationId and workspaceId from the stored workspace row; created_by caller)
Errors: as for workspaces; 409 duplicate slug in the workspace
Audit: project.created

GET /api/v1/{scope}/{id}/members?limit&cursor   scope ∈ organizations, workspaces, projects. Permission: scope.read
200: MembershipPage { "items": MembershipDto[], "nextCursor"? }; rows exactly at that scope

PUT /api/v1/{scope}/{id}/members/{userId}       Permission: member.manage
Body: PutMemberRequest { "role": "admin"|"maintainer"|"operator"|"viewer" }
200: MembershipDto. Org-level change away from admin of the last admin: 409 conflict.last_admin (lock the organization row first, T-16)
Errors: 400 field role, 401, 403 (audited denied membership.set), 404 (no role on the scope), 404 field userId (unknown user), 409, 413, 415
Audit: membership.set

DELETE /api/v1/{scope}/{id}/members/{userId}    Permission: member.manage
204. Last org-level admin: 409 conflict.last_admin
Errors: 401, 403 (audited denied membership.removed), 404 (no role on the scope; unknown user; no such membership), 409
Audit: membership.removed
```

New or changed DTOs (B-02, `dto.rs`; schema names are part of C5):
- `UserDto` gains `"status": "active"|"disabled"`.
- `UserPage`, `CreateUserRequest` (Debug redacts `password`), `ResetPasswordRequest` (redacts), `ChangePasswordRequest` (redacts both).
- `MembershipDto { userId, email, displayName, role, organizationId, workspaceId?, projectId?, createdAt }`, `MembershipPage`, `PutMemberRequest { role }` (the schema lists the four values; the Rust field is `String`, checked by `validate::role`, so a wrong value is 400 with `field` `role`).
- `AuditRecordDto { id, chainSeq, organizationId?, occurredAt, actorType, actorId?, action, targetType, targetId?, outcome, correlationId?, details, clientIp? }`, `AuditRecordPage`. Hashes are not exposed at M1.
- `getMe`, `listUsers`, `createUser`, `disableUser` (response), `resetUserPassword`, the members routes, `listAuditRecords`: generic bodies replaced by these schemas (additive, change-procedure "Generic bodies").

### 2.16 Logging and metrics (B-03)

- `logging::init(format, level, service: &'static str, version: &'static str, instance_id: Uuid)`: JSON lines on stdout, one object per line with exactly the top-level keys `ts` (RFC 3339 UTC, millisecond precision, `Z`, as `docs/p0/09` §6), `level`, `service`, `version`, `instance_id`, `kind`, `msg`, `target`, plus event fields; `kind` defaults to `log`. Text format only when `WB_LOG_FORMAT=text`. Panics are logged through the same writer (3A-32).
- Implementation, no new crate: `logging.rs` implements `tracing::Subscriber` itself (`tracing` 0.1.45 is in the tree) and installs it with `tracing::subscriber::set_global_default`. `tracing-subscriber` cannot rename `timestamp` to `ts` or `message` to `msg` (W0 question 5), and M1 uses events only, no spans. Rules: `enabled` compares the level with `WB_LOG_LEVEL` and returns `false` for every span callsite; `new_span` still returns a fixed `Id::from_u64(1)` and `record`, `record_follows_from`, `enter`, `exit` do nothing, so spans that dependencies create (hyper, h2, deadpool) are tolerated and ignored; `event` collects the fields with a `tracing::field::Visit` into a `serde_json::Map`, maps `message` to `msg`, takes `kind` from a field of that name, never lets any other event field replace one of the eight fixed keys (the colliding field is dropped), and writes the object plus `\n` with one `write_all` on a locked stdout. Panics: `std::panic::set_hook` emits one `error` event with `kind` `panic`, the payload text and the location. Records of the `log` crate (tokio-postgres) are not bridged and so not printed.
- Never logged: request bodies, query strings, header values, cookie values, passwords, tokens, the database URL with its password (log `Db::target()` only, 2.5, never the URL text).
- `metrics::Metrics`, hand-written Prometheus text exposition, no crate (two series at M1; T-10 (c), section 9 item 7):

```rust
pub struct Metrics { /* Mutex<BTreeMap<(String, &'static str, u16), u64>>, one AtomicU64 per login outcome */ }
impl Metrics {
    pub fn new() -> Metrics;
    pub fn http_request(&self, route: &str, method: &str, status: u16); // method capped here as 2.10 step 2;
        // &str, not axum's Method: CI-02 allows axum only under api/ (3C-01)
    pub fn login(&self, outcome: &'static str);   // "ok", "bad_password", "unknown_email", "disabled", "throttled" (2.11)
    pub fn render(&self) -> String;
}
```

`render` writes, for each family, `# HELP`, `# TYPE <name> counter`, then one line per series sorted by labels, label values escaped (`\` as `\\`, `"` as `\"`, newline as `\n`); `wb_auth_logins_total` always lists its five outcomes, zero included. The `route` label takes only registered templates and `<unmatched>`, so the set is bounded by the route table. `/metrics` answers with `Content-Type: text/plain; version=0.0.4; charset=utf-8`.

### 2.17 Harness (Q-02; used by Q-03, Q-04, Q-05)

`crates/wb-acceptance/tests/support/` (a module each test file includes with `mod support;`):
- Database: reuses `crates/wb-store/tests/common/mod.rs` through `#[path = "../../../wb-store/tests/common/mod.rs"] mod db;` (`TestDb::create`, owner and app URLs, seeds). Missing `WB_TEST_*` variables fail the test, never skip it.
- Binary: `WB_SERVER_BIN` if set, else `<workspace>/target/wb-acceptance/debug/wb-server`, built with `--features failpoints` by `scripts/check.sh` (D-01). Missing binary: the test fails with the build command in the message. The harness never builds it and never uses `CARGO_BIN_EXE_*` (that name does not exist in `wb-acceptance`, and a dev-dependency on `wb-server` is impossible).
- `Server::start(opts: ServerOpts) -> Server`: `ServerOpts` carries the owner and app URLs explicitly (from a `TestDb` in most tests; from the second cluster in FJ-4), so the harness never reads or sets process environment for them. It picks a free loopback port, runs `wb-server migrate` with the owner URL once per database, starts `wb-server serve` with the app URL, `WB_PUBLIC_URL` (`http://127.0.0.1:<port>` by default, or the hosted form of 3B-28), the limits (`WB_LOGIN_FAIL_LIMIT=1000000`, `WB_LOGIN_ADDR_PER_MINUTE=1000000` unless the test sets them), `WB_METRICS_TOKEN` when asked, `WB_FAILPOINTS` when asked; stdout and stderr to a per-test log directory under `target/wb-acceptance/logs/<test name>/`; waits for `/healthz`. `Server::restart()` (FJ-3), `Server::stop()`.
- Hosted form for 3B-28: `WB_PUBLIC_URL=https://wb.test` and requests carrying `Host: wb.test` and `Origin: https://wb.test` over plain HTTP to the loopback port (TLS is the edge proxy's job, 01 §4.2).
- `Client`: sends any method, path, headers (it sets `Host` and `Origin` as a browser would unless the test overrides them), raw body bytes; keeps the last `wb_session` value it received; returns status, headers and body bytes. Built on the `hyper-util` legacy client (`hyper_util::client::legacy::Client::builder(TokioExecutor::new()).pool_max_idle_per_host(0).build_http()`) with `http_body_util::Full<bytes::Bytes>` bodies: zero new crates (all in the lock through `tonic`), `Host` set by hand is kept (the builder adds one only when absent), no cookie jar, no redirect following. `pool_max_idle_per_host(0)` so a restarted server (FJ-3) never meets a stale pooled connection. `Set-Cookie` is read raw with `headers().get_all(SET_COOKIE)`.
- `admin_create(db, email, password_line) -> Output` runs the command with the password on stdin.
- Seeds: every `Server` registers its seeds (the test passwords, every cookie value the `Client` received, the metrics token). `Server::finish().await` (called at the end of every test) stops the server, checks that every stdout line parses as the JSON object of 2.16 (3A-32), then scans the log directory, a `pg_dump --data-only` of the test database (`$WB_PG_BIN/pg_dump` with the owner URL) and the test's artifact directory (empty at M1) for every seed (3C-06). A found seed fails the test naming the file and line or the table. `Drop` without `finish` panics unless the thread is already panicking. The scan runs before `TestDb` drops the database.
- Test names start with the criterion id: `t3a01_...`, `t3b24_...`, `t3c06_...`, `ci02_...`, so the output of `scripts/check.sh` shows which criteria ran (3C-09).

## 3. Tasks

**R-01 Crate pins and facts**
- Owner: tech-researcher. Tier: standard. securityReview: false.
- Files: none (report to the EM).
- Do: answer the thirteen questions of 2.1 with sources; flag any answer that changes a contract of section 2.
- Covers: inputs for B-01, B-05, B-11, Q-02, Q-05.
- Status: done 2026-12-15; folded into sections 2, 3 and 9 by the solution-architect.

**E-1 README lines**
- Owner: EM. Files: `.claude/README.md` (section 7).

**A-1 Fold the technical answers into `docs/p0`**
- Owner: solution-architect. Tier: standard. securityReview: true (security sections).
- Files: `docs/p0/01-system-context-deployment.md` (§9.1), `docs/p0/08-security-sandbox.md` (§11, §12), `docs/p0/09-error-handling-observability.md` (§9), `docs/p0/10-implementation-plan-acceptance-tests.md` (§7.3), `docs/adr/0010-local-accounts-sessions-audit-hash-chain.md` (status line only, a dated note pointing to the aligned text).
- Do: 01 §9.1: the variables of 2.3 (new: session TTLs, throttle limits, `WB_FAILPOINTS`; `WB_MASTER_KEY_FILE` not required until the ticket that uses it). 08 §11: password input from stdin or a no-echo terminal prompt (T-5, aligning 08 §11, ADR-0010 and 01 §9.1), cookie format of 2.6, throttle of 2.8 and the T-8 limit behind an edge proxy, the Host and Origin rules of 2.10. 08 §12: the action table of 2.11 and the refusal rule. 09 §9: `/readyz` checks at M1 (T-12). 10 §7.3: failpoint `store.audit_fail` in FJ-5, harness of 2.17 (T-13, T-14).
- Covers: the documentation gaps listed in the spec; no criterion.
- Status: done 2026-12-15, together with the W0 fold. Also touched, because W0 decisions changed them: `docs/p0/09` §6 (own `tracing::Subscriber` at M1) and §7 (hand-written text, label caps), `docs/p0/10` §7.2 (native harness of 2.17), and one wrong cross-reference in ADR-0020 ("hợp đồng 2.6" read 2.5). No C1 to C6 file changed.

**B-01 Dependencies, versions, module layout**
- Owner: backend-engineer. Tier: mechanical. securityReview: true (new dependencies).
- Files: `Cargo.toml`, `Cargo.lock`, every `crates/*/Cargo.toml`, `crates/wb-server/src/main.rs` (only the `mod` lines of 2.2), `crates/wb-server/src/api/mod.rs`, `crates/wb-server/src/api/auth/mod.rs`, `crates/wb-server/src/node_gateway/mod.rs`, the empty files of 2.2, `crates/wb-store/src/lib.rs`, `crates/wb-workflow/src/lib.rs`.
- Do: 2.1 and 2.2, exactly the table of 2.1; nothing from its "must NOT" list. Empty files hold one doc comment naming the task that fills them. Report: the lockfile diff as a list of added crates with versions (compare with the expected list of 2.1; name the crate that pulls any surprise), `cargo tree -p wb-server -e normal`, `cargo tree -e features` for the three binaries (no `failpoints`, no `axum/json`, no `axum/query`, no `argon2/parallel`), and two source checks in the fetched crates under `~/.cargo/registry/src/` after resolving: (a) in `argon2-0.6.0`, whether `PasswordHash` (or its 0.6 name), `PasswordHasher`, `PasswordVerifier`, `Params`, `Algorithm`, `Version` and, if needed, `Salt` are reachable through some `argon2::` path (B-05 needs them; if not, apply the conditional exception of 2.1); (b) in `deadpool-postgres-0.14.2`, which type implements `deadpool_postgres::GenericClient` (`ClientWrapper` or `Object`), so the `&*conn` or `&conn` form of 2.5 is fixed before W2. Prove `cargo +1.88.0 check --workspace --all-targets` if that toolchain is installed, else report it skipped; `rtoolbox` 0.0.6 declares no MSRV and `time` 0.3.55 declares exactly 1.88, so this check is the only proof for them. If `deadpool-postgres` 0.14.2 does not resolve with `tokio-postgres` 0.7.19 or does not build, stop and report; the EM decides on 0.15.0.
- Covers: base for every criterion; 3C-08 (shared version).

**B-02 C5 change: route 67, statuses, typed bodies**
- Owner: backend-engineer. Tier: critical. securityReview: true (C5, permission labels).
- Files: `crates/wb-server/src/api/routes.rs`, `crates/wb-server/src/api/dto.rs`, `crates/wb-server/src/api/openapi.rs`, `crates/wb-server/openapi.json`.
- Do: add `POST /api/v1/me/password` (`changeMyPassword`, tag `auth`, label `authenticated`, body `ChangePasswordRequest`, 204) after `getMe`; the status matrix of 2.9 as `RouteSpec` predicates and their declarations (with `Retry-After` on login's 429); the DTOs of 2.15; widen the 409 description. Update the inline tests of `routes.rs` and `openapi.rs` (66 becomes 67; the health and metrics assertions follow the matrix). Regenerate `openapi.json` with `cargo run -q -p wb-server -- openapi > crates/wb-server/openapi.json`. Do not edit `docs/p0/contracts/freeze.json`: the live freeze test is red from this merge until A-2 (the planned red window).
- Covers: 3A-25 (route), 3B-29 (declared shapes), T-15; with Q-01.

**B-03 Configuration, logging, metrics**
- Owner: backend-engineer. Tier: standard. securityReview: true (refusals, secrets in logs).
- Files: `crates/wb-server/src/config.rs`, `crates/wb-server/src/logging.rs`, `crates/wb-server/src/metrics.rs`.
- Do: 2.3 (with unit tests for every rule, including that `ConfigError` text never contains a value), 2.16.
- Unit tests for 2.16: a JSON line has exactly the eight keys plus event fields, `message` becomes `msg`, an event field named `ts` does not replace `ts`, a span created before an event does not break the line; `render` output for a fixed set of counts is compared byte for byte, including escaping and a method outside the known set counted as `OTHER`.
- Covers: 3A-01, 3A-03 (rules), 3A-32 (format), 3A-33 (rendering).

**B-04 Store core**
- Owner: backend-engineer. Tier: critical. securityReview: true (audit chain, sessions, concurrency).
- Files: `crates/wb-store/src/db.rs`, `crates/wb-store/src/failpoint.rs`, `crates/wb-store/src/auth.rs`, `crates/wb-store/src/audit.rs`, `crates/wb-store/src/projects.rs` (reads only), `crates/wb-store/src/migrate.rs` (schema check only), new test files `crates/wb-store/tests/store_auth.rs`, `crates/wb-store/tests/store_audit.rs`.
- Do: 2.5. Tests on the throwaway cluster: `append` from 20 concurrent transactions gives consecutive `chain_seq` and a linked `prev_hash` (the store-level half of 3A-28); a rolled-back transaction consumes no `chain_seq`; `canonical_json` fixed vector; session expiry by the Postgres clock; `StoreError` `Display` of a unique violation contains no row value; `Db::connect` refuses `sslmode=require` and `sslmode=verify-full` with `StoreError::Config`, connects with no `sslmode` and with `sslmode=prefer`, and no error text contains the URL or its password (2.5). The first compile also settles the `&*conn` or `&conn` call form of 2.5; report it.
- Covers: 3A-02 (status), 3A-13, 3A-21, 3A-27 and 3B-07 (failpoint), 3A-28, 3A-31 (latest record).

**B-05 Auth primitives**
- Owner: backend-engineer. Tier: critical. securityReview: true (passwords, tokens, throttle).
- Files: `crates/wb-server/src/api/auth/password.rs`, `crates/wb-server/src/api/auth/throttle.rs`, `crates/wb-server/src/api/auth/token.rs`, `crates/wb-server/src/api/auth/common-passwords.txt` (built as 2.7 says, with its header).
- Do: 2.6, 2.7, 2.8 with unit tests (rules per case, PHC prefix `$argon2id$v=19$m=19456,t=2,p=1$`, verify against the dummy, a hash made with other parameters still verifies, throttle windows with an injected `Instant`, token format and session id). Tokens: `getrandom::fill(&mut [0u8; 32])`, encoded with `base64::engine::general_purpose::URL_SAFE_NO_PAD`; a `getrandom` error is a 500, never a weaker fallback. Download the SecLists file at the pinned commit into a scratch directory, filter it there, and commit only the filtered file; record the entry count.
- Covers: 3A-09, 3A-10, 3A-17 (logic), 3A-20 (malformed value), 3A-23 (password rules).

**B-06 Policy function**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/policy.rs`.
- Do: 2.13 first block. Unit tests transcribe the role table of `docs/p0/08` §2 independently and compare every (role, permission) pair; tests for inheritance and for `Hidden` versus `Deny`.
- Covers: 3B-18 (fully, by unit test), 3B-03, 3B-04, 3B-16, 3B-17 (logic).

**B-07 HTTP primitives**
- Owner: backend-engineer. Tier: standard. securityReview: true (input validation at the trust boundary).
- Files: `crates/wb-server/src/api/error.rs`, `crates/wb-server/src/api/extract.rs`, `crates/wb-server/src/api/validate.rs`.
- Do: 2.9 (`ApiError` and codes), 2.12. Unit tests per rule and per code.
- Covers: 3B-19, 3B-22, 3B-23 (rules), 3B-29 (body).

**B-08 Server wiring**
- Owner: backend-engineer. Tier: critical. securityReview: true (Host, Origin, session resolution, default deny, guard).
- Files: `crates/wb-server/src/api/middleware.rs`, `crates/wb-server/src/api/state.rs`, `crates/wb-server/src/api/router.rs`, `crates/wb-server/src/api/guard.rs`, `crates/wb-server/src/api/ops.rs`, `crates/wb-server/src/api/serve.rs`, `crates/wb-server/src/api/auth/session.rs`.
- Do: 2.10, 2.13 (guard), 2.14 (`Mount`, `build`, `check_mounted`, `planned`), `ops::mounts()` for `/healthz`, `/readyz`, `/metrics`, `/api/v1/openapi.json`. Unit tests in `router.rs`: `check_mounted` on a list with an extra scratch route names it (3B-25), on a missing row, on a duplicate; the router tests of 2.10 (wrong method gives 404 with `X-Request-Id`, bad `Host` gives 421 on a wrong method and on an unmatched path, `MatchedPath` byte-equal to the C5 template, `<unmatched>`). Unit tests for the Host and Origin rules, and for the metrics bearer compare (right token, wrong token of the same length, different length).
- Covers: 3A-02 (refusal), 3A-05, 3A-06, 3A-07, 3A-08, 3A-20, 3A-21 (layer), 3A-31, 3A-33, 3B-24, 3B-25, 3B-26, 3B-29, 3C-07.

**B-09 Auth handlers, commands, mount list**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/api/auth/handlers.rs`, `crates/wb-server/src/main.rs`, `crates/wb-server/src/api/mounts.rs`, `crates/wb-server/src/api/planned-routes.txt`.
- Do: login, logout, `GET /me`, `POST /me/password`, `admin_create` (2.4, 2.15, 2.11); the commands of 2.4. Password input of `admin create` in `main.rs`: `std::io::stdin().is_terminal()` (`std::io::IsTerminal`) decides; terminal: `rpassword::prompt_password` twice, a mismatch exits 1; not a terminal: read one line from stdin, strip one trailing `\n` or `\r\n` only, nothing else (rpassword's behaviour on a non-terminal is undocumented, so it is never called then). The value goes straight into `Secret`; `mounts::all()` with `MAX_PLANNED = 54` and the 54-line planned list. Depends on B-10 in the same wave only through `auth::users::mounts()` and `audit::mounts()` (2.14).
- Covers: 3A-04, 3A-09 to 3A-16, 3A-18, 3A-19, 3A-25, 3A-26 (CLI), 3B-24, 3B-27 (list), 3C-08 (`wb-server`).

**B-10 Users and audit routes**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/api/auth/users.rs`, `crates/wb-server/src/api/audit.rs`.
- Do: the four users routes and `GET /audit-records` of 2.15, each with one `guard::check` call.
- Covers: 3A-22, 3A-23, 3A-24, 3A-26 (HTTP), 3A-27, 3A-29, 3A-30.

**B-11 Tenancy writes and the `projects` module**
- Owner: backend-engineer. Tier: critical. securityReview: true (tenancy, concurrency, last admin).
- Files: `crates/wb-store/src/projects.rs` (writes and lists), `crates/wb-server/src/projects.rs`, new test file `crates/wb-store/tests/store_projects.rs`.
- Do: the writers of 2.5 (upsert by `ON CONFLICT`, W0 question 9 answered yes; the store test below is the proof); `crate::projects` holds one function per write route (`create_organization`, `create_workspace`, `create_project`, `set_membership`, `remove_membership`) that opens the transaction, writes, applies T-16 (`lock_organization` then `count_org_admins` before changing an org-level admin row), appends the audit record last and commits. Store tests: two concurrent identical upserts leave one row, run for an organization-level membership (NULL `workspace_id` and `project_id`) and for a workspace-level one; two concurrent removals of the last two admins leave one.
- Covers: 3B-06, 3B-07, 3B-09, 3B-12, 3B-15, 3B-21.

**B-12 Tenancy routes**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/api/tenancy.rs`, `crates/wb-server/src/api/mounts.rs`, `crates/wb-server/src/api/planned-routes.txt`.
- Do: the seven tenancy routes of 2.15; add `tenancy::mounts()` and `members::mounts()` to `all()`; remove the 16 part B rows from the planned list; `MAX_PLANNED = 38`. Depends on B-13 in the same wave only through `members::mounts()`.
- Covers: 3B-01 to 3B-04, 3B-08, 3B-10, 3B-16, 3B-17, 3B-19, 3B-20, 3B-22, 3B-23, 3B-27.

**B-13 Member routes**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-server/src/api/members.rs`.
- Do: the nine members routes of 2.15 through `crate::projects`.
- Covers: 3B-04, 3B-11 to 3B-15.

**B-14 Part C code**
- Owner: backend-engineer. Tier: mechanical. securityReview: false.
- Files: `crates/wb-workflow/src/orchestrator.rs`, `crates/wb-workflow/clippy.toml`, `crates/wb-daemon/src/main.rs`, `crates/wb-worker/src/main.rs`.
- Do: `orchestrator.rs` holds one doc comment (T-17), no logic. `clippy.toml`: `disallowed-methods` for `std::time::SystemTime::now`, `std::time::Instant::now`, `rand::random`, `rand::rng`, `uuid::Uuid::new_v4`, `uuid::Uuid::now_v7`, each with a reason ("workflow code takes time and randomness from its context", `docs/p0/05`). `rand::thread_rng` is not listed: it does not exist in `rand` 0.10.5 (`rand::rng` replaced it). Every `rand::*` and `uuid::*` entry carries `allow-invalid = true`, for example `{ path = "rand::random", reason = "...", allow-invalid = true }`: clippy resolves paths against every crate loaded in the compilation (`rand` reaches `wb-workflow` through `wb-store` and `tokio-postgres`), and `uuid::Uuid::new_v4` does not resolve without the `v4` feature, which would print a warning that `-D warnings` may turn into an error. The two `std` entries always resolve and keep `allow-invalid` off, so a typo there still shows. `--version` and usage in the daemon and worker (2.4); nothing else in them.
- Covers: 3C-03 (config), 3C-08 (daemon, worker).

**Q-01 OpenAPI tests to 67 routes**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-server/tests/openapi.rs`.
- Do: add row 67 to the transcribed table (66 becomes 67); assert the status matrix of 2.9 per operation from the transcribed table, independently of `routes.rs`; assert `Retry-After` on login's 429. Merges in the same wave as B-02.
- Covers: 3B-29 (declared), T-15.

**Q-02 Acceptance harness**
- Owner: qa-engineer. Tier: critical. securityReview: true (seed scan, process spawning).
- Files: `crates/wb-acceptance/tests/support/mod.rs`, `crates/wb-acceptance/tests/support/server.rs`, `crates/wb-acceptance/tests/support/client.rs`, `crates/wb-acceptance/tests/support/scan.rs`, `crates/wb-acceptance/tests/harness_selftest.rs`.
- Do: 2.17. The self-test proves the scan on a fixed log file with a planted seed and on a clean one, and the JSON-line check on a bad line, without a server.
- Covers: 3A-32 and 3C-06 (mechanism), base for Q-03 to Q-05.

**Q-03 Part A tests**
- Owner: qa-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-acceptance/tests/a_startup.rs`, `a_postgres_down.rs`, `a_http_edges.rs`, `a_accounts_cli.rs`, `a_sessions.rs`, `a_throttle.rs`, `a_users.rs`, `a_audit.rs`, `a_logs_metrics.rs` (all under `crates/wb-acceptance/tests/`).
- Do: one test per criterion, parameterised per case. `a_postgres_down.rs` uses its own cluster and never stops the shared one: it runs `scripts/pg-test-cluster.sh start` with `WB_PG_PORT=54331` and `WB_PG_DIR=$TMPDIR/wb-pg-test-54331` set on that child process only, reads the two URLs from the `env` file the script writes, passes them in `ServerOpts` (no `TestDb`, so `crates/wb-store/tests/common/mod.rs` is not touched), uses `stop` and `start` for FJ-4, and `destroy` at the end. `a_throttle.rs` is the only file with small limits. 3A-28 sends 20 concurrent audited requests and reads `audit_record` with the owner URL.
- Covers: 3A-01 to 3A-33.

**Q-04 Part B tests**
- Owner: qa-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-acceptance/tests/b_tenancy.rs`, `b_members.rs`, `b_input.rs`, `b_routes.rs`, `b_at01.rs`.
- Do: one test per criterion. `b_routes.rs`: for every `ROUTES` row (parsed from the committed `openapi.json`, not from code) assert 401 without a session on mounted non-public rows (3B-26), 404 on planned rows and that the planned set equals `planned-routes.txt` (3B-27), and the error body and `X-Request-Id` for each status seen in parts A and B (3B-29). 3B-20 notes that organization slugs are unique across the installation, so the "another parent" case is proved for workspaces and projects. `b_at01.rs` runs the AT-01 sequence in the local and the hosted configuration (3B-28).
- Covers: 3B-01 to 3B-17, 3B-19 to 3B-29 (3B-18 is proved by B-06's unit tests; 3B-24 and 3B-25 also by B-08's and B-09's unit tests).

**Q-05 Part C guard checks**
- Owner: qa-engineer. Tier: standard. securityReview: true (CI guards).
- Files: `crates/wb-acceptance/tests/ci02_modules.rs`, `ci03_writers.rs`, `ci06_migrations.rs`, `ci07_clippy.rs`, `ci11_features.rs`, `c_seed_scan.rs`, `c_access_log.rs`; and `crates/wb-server/tests/version.rs`, `crates/wb-daemon/tests/version.rs`, `crates/wb-worker/tests/version.rs` (each runs its own binary through `CARGO_BIN_EXE_<name>`, which exists only in the binary's own crate, and compares with `env!("CARGO_PKG_VERSION")`, the shared workspace version).
- Do: each checker is a pure function over file paths and text, run on the real tree (exits clean) and on mutated input (names the file and line), as WB-001 did. CI-02 rules of 3C-01 (framework id literals allowed after `#[cfg(test)]` and under `tests/`). CI-03: every call `wb_store::auth::<writer>(` only under `crates/wb-server/src/api/auth/`, `wb_store::projects::<writer>(` only in `crates/wb-server/src/projects.rs`, and no `use wb_store::auth` or `use wb_store::projects` anywhere in `wb-server` (2.5 naming rule). CI-07: a temporary crate under the test's temp directory with a copy of `crates/wb-workflow/clippy.toml` and a file calling only `SystemTime::now()` (no `rand` call: the temporary crate has no dependency, so it needs no registry fetch), `cargo clippy -- -D warnings` fails on that line. CI-11: `cargo tree -e features` for `wb-server`, `wb-daemon`, `wb-worker` with default features lists neither `failpoints` nor `temporal-spike`. 3C-08: the three `version.rs` tests. 3C-06: a server whose test prints a seed to the log fails the scan, naming the place. 3C-07: request `/api/v1/projects/<id>?token=secret-value`, read the access line.
- Covers: 3C-01 to 3C-08.

**D-01 Check command**
- Owner: devops-engineer. Tier: standard. securityReview: true (CI).
- Files: `scripts/check.sh`.
- Do: before `cargo test --workspace`, a step `cargo build -q -p wb-server --features failpoints --target-dir target/wb-acceptance` and `export WB_SERVER_BIN=target/wb-acceptance/debug/wb-server` (absolute path). Add `cargo clippy -p wb-server --features failpoints --target-dir target/wb-acceptance -- -D warnings`, so the feature-only code is linted too. Keep every existing step. The second cluster for FJ-4 is started and stopped by the test itself, not by this script. Every step prints its `==>` line.
- Covers: 3C-09; 3C-04 (the failpoints build never shares the default target directory).

**A-2 C5 hash at the end of part A**
- Owner: solution-architect. Tier: mechanical. securityReview: false.
- Files: `docs/p0/contracts/freeze.json` (the C5 `sha256` only), `docs/p0/contracts/change-procedure.md` (entry 1 status to "built").
- Do: after W4 is merged and `cargo run -q -p wb-server -- openapi` is byte-identical to the committed file, copy the hash that the live freeze test prints into C5, nothing else.
- Covers: closes the red window; WB-001 A-28, A-41 green.
- Note (2026-12-15): the R2 change (entry 2 of "Changes recorded after G1" in `change-procedure.md`) changes the C1 and C3 hashes and has its own red window. If it lands before A-2, a C1 or C3 difference at A-2 belongs to entry 2, not to an unreviewed change; A-2 still copies only C5, and the live freeze test turns green only after both updates.

## 4. Coverage

Every criterion has a code task and a test. "unit" means the test lives in the code task's own module, because the logic is in a binary crate that `wb-acceptance` cannot import.

| Criteria | Code | Test |
|---|---|---|
| 3A-01, 3A-03 | B-03, B-09 | Q-03 `a_startup` |
| 3A-02 | B-04, B-08 | Q-03 `a_startup` |
| 3A-04 | B-09 | Q-03 `a_startup` |
| 3A-05, 3A-06 | B-08 | Q-03 `a_postgres_down` |
| 3A-07, 3A-08 | B-08 | Q-03 `a_http_edges`; unit in B-08 |
| 3A-09 to 3A-11 | B-05, B-09 | Q-03 `a_accounts_cli` |
| 3A-12 to 3A-16, 3A-18 to 3A-21 | B-04, B-05, B-08, B-09 | Q-03 `a_sessions` |
| 3A-17 | B-05, B-09 | Q-03 `a_throttle`; unit in B-05 |
| 3A-22 to 3A-25 | B-09, B-10 | Q-03 `a_users` |
| 3A-26 to 3A-31 | B-04, B-08, B-09, B-10 | Q-03 `a_audit` |
| 3A-32, 3A-33 | B-03, B-08 | Q-03 `a_logs_metrics`; Q-02 line check in every test |
| 3B-01 to 3B-10 | B-06, B-08, B-11, B-12 | Q-04 `b_tenancy` |
| 3B-11 to 3B-17 | B-06, B-11, B-13 | Q-04 `b_members` |
| 3B-18 | B-06 | unit in B-06 only (no black-box form exists; 3B-03, 3B-16, 3B-17 exercise it end to end) |
| 3B-19 to 3B-23 | B-07, B-11, B-12 | Q-04 `b_input` |
| 3B-24, 3B-25 | B-08, B-09, B-12 | unit in B-08 (`check_mounted`) and `mounts.rs`; Q-04 `b_routes` (black-box form of 3B-24) |
| 3B-26, 3B-27, 3B-29 | B-08, B-09, B-12 | Q-04 `b_routes`; Q-01 for the declared statuses |
| 3B-28 | all part B code | Q-04 `b_at01` |
| 3C-01, 3C-02, 3C-05 | tree as built | Q-05 `ci02_modules`, `ci03_writers`, `ci06_migrations` |
| 3C-03 | B-14 | Q-05 `ci07_clippy` |
| 3C-04 | B-01, B-04, D-01 | Q-05 `ci11_features` |
| 3C-06 | Q-02 | Q-02 in every test; Q-05 `c_seed_scan` |
| 3C-07 | B-08 | Q-05 `c_access_log` |
| 3C-08 | B-01, B-09, B-14 | Q-05 `version.rs` in each of the three binary crates |
| 3C-09 | D-01 | the EM runs `scripts/check.sh` |

Counts: 33 + 29 + 9 = 71. Criteria without a QA black-box test, by construction: 3B-18 (unit only) and 3B-25 (a test on mutated input, unit only). 3C-09 is proved by running the command. No criterion is uncovered.

## 5. Risks and who verifies them

| Risk | Where | Verifies |
|---|---|---|
| Login flood exhausts CPU and memory through Argon2id | B-05 semaphore, B-09 | security-reviewer |
| Timing reveals whether an email exists | B-05 dummy hash, B-09 | security-reviewer (no test measures time) |
| Session fixation, revocation gaps on disable, reset, password change | B-09, B-10 | security-reviewer; Q-03 3A-14, 3A-22, 3A-25 |
| Postgres `DETAIL` (row values such as emails) leaks into logs or responses | B-04 `StoreError` `Display`, B-07 mapping | code-reviewer; B-04 unit test; Q-02 seed scan |
| Secrets in logs: cookie, password, metrics token, database URL password | B-03, B-08, B-09 | security-reviewer; Q-02 seed scan on every test |
| Audit deadlock or gap: a lock taken after the audit lock, or `chain_seq` read before the lock | B-04 `append`, B-11 | code-reviewer; B-04 and Q-03 3A-28 concurrency tests |
| Denied audit lost because it shares the refused transaction | B-08 guard | code-reviewer; Q-04 3B-05 |
| Two concurrent removals leave an organization without an admin | B-11 row lock | code-reviewer; B-11 store test |
| `ON CONFLICT` does not infer the `NULLS NOT DISTINCT` index (W0: it does, read from the Postgres source, not the docs) | B-11 | B-11 store test with NULL scope columns |
| A database URL with `sslmode=require` connects in clear text, or an error prints the URL with its password | B-04 `Db::connect` | security-reviewer; B-04 unit tests |
| `sslmode=prefer` or no `sslmode` connects in clear text by design at M1; an operator may read `prefer` as "TLS when possible" | B-04, A-1 (`docs/p0/01` §9.1 says so) | accepted at M1 (T-11: no TLS to Postgres, internal compose network); TLS to Postgres with the hosted-deployment ticket |
| Argon2id cost: 19 MiB per hash times the semaphore permits; parameters weaker than the OWASP minimum by mistake | B-05 constants | security-reviewer signs m=19456, t=2, p=1; B-05 PHC prefix test |
| Access log or metrics show the raw path, or a client grows the `method` label without bound | B-08 step 2, B-03 `Metrics` | B-08 `MatchedPath` and `<unmatched>` tests; B-03 `OTHER` test; Q-05 3C-07 |
| Hand-written logging subscriber drops or breaks lines when a dependency opens spans | B-03 | B-03 unit test with a span; Q-02 JSON-line check on every test (3A-32) |
| The bundled password list's data licence is second-hand ("public domain", Chưa xác minh) | B-05 | PM or EM decision before release (WB-004 PM-7); recorded in the file header |
| Ids from the body reach a write (cross-tenant row) | B-12, B-13 | security-reviewer; Q-04 3B-19 |
| A route mounted outside the table, or a handler that forgets the guard | B-08 session layer, every handler | CI-08 tests; code-reviewer reads every handler for its one `guard::check` |
| Failpoint code in a release build | B-01, B-04, D-01 | Q-05 3C-04 |
| Host check breaks health probes and scrapers behind compose (WB-004) | B-08 | recorded for WB-004 |
| Unknown login emails stored in audit (they may be passwords) | B-09 | security-reviewer |
| In-memory throttle resets on restart; weak per-address limit behind an edge proxy | B-05 | accepted (T-6, T-8), recorded by A-1 |
| Every login attempt, throttled ones included, appends an audit row under the one global audit lock, so an anonymous flood from many addresses grows `audit_record` and serialises every audited write | B-09 | accepted at M1 (20 attempts a minute per address bound one source; a distributed flood is out of scope, spec risk list); security-reviewer confirms; revisit with the hosted-deployment ticket (sample or aggregate throttled attempts) |
| Test port race (the harness picks a free port, then the server binds it) | Q-02 | retry once on bind failure; known ceiling |
| C5 freeze test red between B-02 and A-2 | B-02, A-2 | EM keeps the window inside part A |

Security-reviewer reads before part A acceptance: B-04 (`append`, sessions), B-05, B-08, B-09, B-10, Q-02 (scan). Before part B: B-06, B-11, B-12, B-13. Before part C: Q-05 (CI-02, CI-03), D-01. Code-reviewer reads every diff.

## 6. Ambiguities and decisions taken here

1. **Request id in the error body.** `docs/p0/09` §5 put it in the body; 3A-15 needs byte-identical bodies across three failed logins. Decided: header only; 02 §6.1 and 09 §5 changed on 2026-12-15. 3B-29 holds as written.
2. **405.** A mounted path with another method answers 404, not 405, so that planned routes on a partly mounted path answer 404 (3B-27).
3. **Host check on `/healthz`, `/readyz`, `/metrics`.** 3A-07 says "any route", so they are included; WB-004 must send an accepted host from probes and scrapers.
4. **3B-20 "another parent" for organizations.** Organization slugs are unique across the installation (frozen 0001), so the case applies to workspaces and projects only.
5. **3B-27 "66 routes".** Reads 67 after PM-4 (a); 38 stay unmounted after part B.
6. **No `wb-domain` additions.** The spec's work package listed them; they would change the frozen C2 (`lib.rs`). `MemberRole`, `ActorType`, `AuditOutcome`, `UserStatus` and `Redacted` already exist; the rest lives in `wb-server`.
7. **Admin disabling themself.** Not forbidden; `wb-server admin create` recovers a locked-out installation (PM-4 (a)).
8. **`GET /organizations/{orgId}/workspaces` for a member of one workspace only.** 404: `scope.read` is checked at the organization, and a workspace role does not reach upward.

## 7. EM actions outside `docs/`

- `.claude/README.md`: move the TS half of CI-04 and the JS half of CI-12 from M1 to WB-005; mark the paths that WB-003 creates as existing when part A is accepted (`crates/wb-acceptance/tests/support/`, the new `wb-server` and `wb-store` modules).
- After each part: run `scripts/check.sh`, hand the diffs to code-reviewer and security-reviewer, then ask the PM to accept that part.

## 8. Gates not runnable on the dev machine

- Linux run of parts A to C (WB-001 B-06 resource; arrives with the Linux CI runner).
- Hosted CI on Linux and macOS, `cargo deny`, release build in CI: WB-004.
- Compose `/healthz` and `/readyz`: WB-004 (no container runtime here).
- Cookie `Secure` on `http://127.0.0.1` in Chrome, Firefox, Safari (ĐX-58): WB-005.
- MSRV 1.88 build, if that toolchain is not installed (B-01 reports). It is the only proof for `rtoolbox` 0.0.6 (no declared MSRV) and `time` 0.3.55 (declares exactly 1.88).
- Whether `-D warnings` turns clippy's invalid-path warning into an error: not tested; `allow-invalid = true` makes the question moot for the `rand` and `uuid` entries (B-14).
- `cargo deny` licence check of the new crates (`rpassword` and `rtoolbox` are Apache-2.0 only; `matchit` lists `MIT AND BSD-3-Clause`; all inside PM-7 (a)): WB-004.
- Timing equality of login failures: read by the security-reviewer, not measured.

## 9. W0 result and decisions

R-01 (tech-researcher) answered the thirteen questions of 2.1 on 2026-12-15 from crates.io, docs.rs, upstream sources and the OWASP sheet, without compiling anything. The architect checked three facts in the local registry sources: `tokio_postgres::Config::get_ssl_mode` and the `SslMode` variants (0.7.19), and that `RawPathParams`, `Router::method_not_allowed_fallback` and `Router::route_layer` need no extra axum feature while `MatchedPath` needs `matched-path` and `ConnectInfo` needs `tokio` (axum 0.8.9). The `deadpool-postgres` source was not available locally. Decisions, each folded into section 2 or 3:

1. **axum 0.8.9, `default-features = false`, features `http1`, `tokio`, `matched-path` only.** Same version as `tonic`'s copy, so no second copy; the defaults would add `form`, `original-uri`, `tower-log`, `tracing`. `json` and `query` are off: 2.12 already parses bodies from raw bytes with `serde_json`, and the two query keys are parsed by hand (2.12). This keeps out `serde_path_to_error`, `serde_urlencoded`, `form_urlencoded` and `ryu` (whose `BSL-1.0` is outside the PM-7 (a) list).
2. **argon2 0.6.0, default features, PHC output, m=19456 t=2 p=1 as named constants, salt from the crate, no `parallel`.** These are the OWASP minimum ("Use Argon2id with a minimum configuration of 19 MiB of memory, an iteration count of 2, and 1 degree of parallelism.") and the crate default. Pinning them as constants keeps a later default change in the crate from changing our hashes silently. The salt comes from the crate's auto-salt through `getrandom` 0.4, not `SaltString` and `OsRng`, which the 0.6 docs no longer show. The security-reviewer signs the numbers (2.7).
3. **deadpool-postgres 0.14.2.** 0.15.0 is 13 days old, and its one breaking change (optional `dbname`) does not matter when the pool is built from a parsed `tokio_postgres::Config`. B-01 verifies that it resolves with `tokio-postgres` 0.7.19 and builds; otherwise it stops and the EM takes 0.15.0.
4. **Store transaction types are deadpool's (2.5).** `tokio_postgres::GenericClient` is sealed and not implemented by a pooled connection, and `.transaction()` on one returns `deadpool_postgres::Transaction`. So `Tx<'a>` = `deadpool_postgres::Transaction<'a>`, and `GenericClient` is re-exported from `deadpool_postgres` (sealed, `Sync` supertrait). Reads take `c: &impl GenericClient`; a caller passes `&tx`, or the pooled connection in the one form that B-01 reads from the fetched 0.14.2 source and B-04 confirms at first compile.
5. **`sslmode`: refuse `require`, treat `prefer` and absent as clear text. This changes the EM's wording, which also refused `prefer`.** tokio-postgres parses a missing `sslmode` as `Prefer`, so a parsed `Config` cannot tell "absent" from an explicit `prefer`. No URL in the tests or scripts carries `sslmode`, so refusing `Prefer` would refuse every existing URL, the harness's included. `prefer` means "TLS if available"; with no TLS at M1 it is clear text by definition, so accepting it does not fail open. `require` is the only value that asks for a guarantee, and it is refused with an error naming `sslmode`. `verify-ca` and `verify-full` are parse errors in 0.7.19 and are refused with a fixed text. `Db::connect` sets `SslMode::Disable` on the parsed config, so no SSLRequest is ever sent, and it pings once at start (2.3, 2.5, 2.10).
6. **Logging: own `tracing::Subscriber`, zero new crates (2.16).** `tracing-subscriber`'s `json` cannot emit `ts` and `msg`, and M1 has events only. Spans opened by dependencies are tolerated and ignored. `docs/p0/09` §6 is noted accordingly by A-1.
7. **Metrics: hand-written Prometheus text, zero new crates (2.16). This departs from the PM-approved T-10 default (a) `prometheus` and is flagged to the PM.** M1 has two series families, and the text format of two counters is about 40 lines. `prometheus` 0.14.0 would add `lazy_static` and pull `thiserror` into the `wb-server` graph. Revisit when histograms arrive (`wb_http_request_duration_seconds` of 09 §7). The `method` label is capped to seven known methods plus `OTHER`. If the PM keeps (a), the revert is: `prometheus = { version = "0.14.0", default-features = false }` declared by `wb-server` (adds `prometheus` and `lazy_static`), and `Metrics` wraps a `prometheus::Registry` behind the same four methods, so no caller changes.
8. **getrandom 0.4.4, `getrandom::fill`, for the 32-byte session token.** It is already in the tree and shared with `uuid` `v7` and `argon2`. `rand` and `rand_core` stay undeclared.
9. **base64 0.22.1, `URL_SAFE_NO_PAD`.** It is the copy `tonic` uses. 0.23.1 (through `postgres-protocol`) is not named.
10. **rpassword 7.5.5 for the no-echo prompt; `std::io::IsTerminal` in `main.rs` decides between prompt and stdin (B-09).** It adds two crates (`rpassword`, `rtoolbox`, both Apache-2.0), against about 20 lines of `unsafe` termios code that would need its own security review. Its behaviour on a non-terminal is undocumented, so it is never called then.
11. **Harness client: `hyper-util` legacy client with `hyper`, `http-body-util`, `http`, `bytes` as `wb-acceptance` dev-dependencies, `pool_max_idle_per_host(0)` (2.1, 2.17).** All five are already in the lock, so it adds zero crates; `ureq` would add new ones.
12. **Common-password list: SecLists `xato-net-10-million-passwords-100000.txt` at commit `c205c36a445bff37f8e58a9ec829105cd4975c58`, lower-cased, entries of 12 or more characters only (2.7).** It is the only candidate without a share-alike licence (Probable-Wordlists is CC BY-SA 4.0). The data's public-domain status is quoted second-hand (Chưa xác minh); the PM or EM decides before release whether that is enough (WB-004 PM-7). B-05 measures and records the entry count. If the count is very small, B-05 reports it and the EM may take the 1 000 000-entry file of the same source.
13. **clippy (B-14, Q-05, B-08):** `allow-invalid = true` on every `rand::*` and `uuid::*` entry, `rand::rng` instead of the non-existent `rand::thread_rng`, and CI-07's temporary crate calls only `SystemTime::now`. Clippy resolves paths against all loaded crates and `rand` is loaded in `wb-workflow`. Steps 1 to 5 of 2.10 use `Router::layer`, because `MatchedPath` is set only after routing. B-08 unit tests cover the wrong-method behaviour under `route_layer`, the `method_not_allowed_fallback` ordering, and the byte-exact `MatchedPath`.
14. **matchit: the frozen C5 paths register as they are; no mapping through `ROUTES` (2.1 question 13, 2.10 step 2).** matchit 0.8.4 normalises parameter names and conflicts only on identical normalised shapes; the researcher found none among the C5 paths. The response-extension workaround of 2.10 step 2 remains only as a fallback if B-08's test fails.

Corrections made while folding: R-01 said "twelve questions" (there are thirteen). 2.1 lacked the harness's HTTP dev-dependencies and named crates now not used. `Db::connect` was synchronous and could not ping. `Tx` and `GenericClient` named tokio-postgres types that a pooled connection cannot produce. `metrics.rs` would have named an `axum` type outside `api/` (CI-02). Clippy listed `rand::thread_rng`. B-11's upsert form and the step 2 fallback were conditional on answers now given.

Not proven by W0; each is proven by the named task: any compile on 1.88 or 1.99.0 (B-01). argon2's default parameters at the 0.6.0 tag (read on `master`; our constants make this moot). prometheus and tracing-subscriber internals (read on `master`; neither is used). The deadpool `GenericClient` implementor (B-01 source read) and the 0.14.2 builder names (B-04). The `argon2` 0.6.0 re-exports (B-01 source read). `with_graceful_shutdown` together with connect info (B-08). Whether clippy's invalid-path warning fails `-D warnings` (moot under `allow-invalid`).
