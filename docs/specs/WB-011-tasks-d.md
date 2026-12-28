# WB-011 tasks, part D: provider key, `FetchSecret`, credential relay

Spec: `docs/specs/WB-011.md` part D (11D-01 to 11D-29). Input: `docs/specs/WB-011-tasks-2.md`, "11D-T0, result", with the conflicts C1 to C10 and the notes of the security read. Written by the solution-architect on 2026-12-28 from main at `c4a6cfb`, as item U1 of `docs/specs/WB-011-wave3-unblocked.md`. By reading only: nothing was built or run.

This file approves nothing and starts nothing. A point marked **proposed** needs the EM with the advisor. A point marked **PM** stays open here.

"Relay" means the credential relay of ADR-0016. `crates/wb-worker/src/relay.rs` is another thing: it passes bytes from the loopback of the sandbox to a Unix socket.

## 1. What can start

**No code task of part D can start today.** The table gives the reasons. The text of this file, the notes in ADR-0016 and ADR-0034 and the limits in `docs/p0/08` §16 are written with it.

| Condition | Holds | Ends with |
|---|---|---|
| H1. Decision 15 (`docs/p0/00-gaps.md` line 636) holds part D together with B, C and E | every task | "11-PM-1: (a)" opens B and C; D follows them (`WB-011.md` line 112). For a single item earlier: a new decision of the EM with the advisor |
| H2. ADR-0034 is "proposed"; the security-reviewer reads it before the relay is built | D-C8, D-N1, D-C9, D-N9 and all that follow | the reading, with the update note of 2026-12-28 |
| H3. No decision on C3, C6, C7 and `anthropic-beta` is recorded | D-C3, D-C6, D-C7b, D-N3 (list), D-N5 | EM with the advisor (section 7) |
| H4. The code of part B (dispatcher, lease, `Command` in `session.rs`) | D-S0 to D-S4, D-C7, D-Q0, D-Q2, D-Q3 | part B merged |
| H5. The code of part C (ingest) | D-S5, and 11D-20 in D-Q3 | part C merged |
| H6. The [L] and [K] runs of the new dispatch path | the runs of D-Q0 and D-Q2, not their code | "12-R-1: (a)" |

**For parts C, E and F of WB-011 and part E of WB-012:** once D-C7 is on `main`, a test that dispatches to a daemon through a session needs the seam of 3.2 and a server that answers `FetchSecret`. D-Q0 gives both as helpers. A test written before is changed in the merge of D-C7; a test written later uses the helpers from the start.

If H1 is lifted for the relay alone, the first step is D-C8, D-N1, D-C4 and D-C5. They need no code of B or C. D-C4 changes `egress.rs` below accepted criteria (12E-01 to 12E-06, 12E-22), so it is no free work either.

**Two parts have the letter D. They wait on different replies:**
- part D of **WB-011** (this file: provider key, `FetchSecret`, relay) follows parts B and C of WB-011, so it waits on **"11-PM-1: (a)"**;
- part D of **WB-012** (the lock of `filesystem.deny`, with the new text of 10D-03) waits on **"12-PM-1: (a)"** or **"12-PM-1: (b)"**.

Neither reply opens the other part. Decision 15 names both in one sentence.

### Limits of this split

It does not settle, and no task may settle:
- the `process` case of 11D-21, or `credentialInjection = env` in any profile (11-PM-2, **PM**);
- a place of the relay socket outside `run/` of the workspace: it changes 10D-03 (**PM**);
- a weaker reading of 11D-15 or 11D-19 (**PM**);
- a new error code, permission, role, route or event type (`WB-011.md` line 356; **PM**);
- 11D-01, 11D-02, 11D-03, 11D-06, 11D-08 and 11D-25: they stay where decision 15 has them (task D-V1, held).

What rests on code of B and C (D-S2 to D-S5) is a contract here. The engineer reads the merged code first; where it differs, the architect changes this file before the build.

## 2. Order

One engineer (daemon lane) does the tasks that share `egress.rs`, `attempt.rs` and `relay_tls.rs`, in this order. Tasks of one step in different lanes share no file.

| Step | Daemon lane | Worker and contract lane | Server lane | Tests and scripts |
|---|---|---|---|---|
| 1 | D-C8, then D-C4 | D-C5 | D-S1 | D-N1 (after D-C8), D-Q1 |
| 2 | D-C1, then D-C9, D-N9 | D-C2 with D-N4 | D-S2 | D-F1 |
| 3 | D-C6, then D-C3 with D-N5 | | D-S3, then D-S4 | |
| 4 | D-S0 (`FetchSecret` client), then D-C7 with D-N6 and D-N8 | | D-S5 | D-Q0, in one merge with D-C7 |
| 5 | D-C7b | | | D-Q3; D-Q2 (its runs after D-C7b) |
| 6 | | | | D-O1, D-A1, reading D-N10 |
| part G | | | | D-C10 |

- D-S1 comes before both D-S2 and part E, because both change `node_gateway/service.rs` (`WB-012-tasks-2.md` line 98).
- WB-012 part D must not run while D-C7 changes `supervisor/attempt.rs` (`WB-012-tasks-2.md` line 99).
- D-C6 and D-C3 are never merged to `main` before D-N1 is green there.
- D-C7 waits for D-S3 and D-C2, and is merged together with D-Q0. Alone it would turn every dispatch through a session red.

### 2.1 Where each conflict and note went

| Item | Task | Settled by |
|---|---|---|
| C1 refused host | D-C1 | this split |
| C1, sibling hosts (note) | D-N2: limit in `docs/p0/08` §16, written | this split |
| C2 `NO_PROXY` | D-C2 | this split |
| C2, the literal address (note) | D-N4 | this split |
| C3 refusals count | D-C3 | proposed |
| C3, what counts and the log limit (note) | D-N5 | proposed |
| C4 one object, two listeners | D-C4 | this split |
| C5 fields of `IpcStart` | D-C5 | this split; the EM tells the PM |
| C5, place of the socket (note) | D-N6 | fixed: `run/`; another place is the PM's |
| C6 fixed table | D-C6 | proposed |
| C6, ADR-0016 (note) | D-N7: update note, written | proposed until C6 is decided |
| C7 redactor of the execution | D-C7 | this split |
| C7, a key split over two deltas | D-C7b | proposed |
| C8 test helper moves | D-C8 | this split, with the security-reviewer |
| C8, source test (note) | D-N1; update note of ADR-0034, written | this split, with the security-reviewer |
| C9 TLS on loopback in tests | D-C9 | this split |
| C10 not verified | D-C10 | measured in part G |
| Way out through the provider's tools (note) | D-N3: limit in `docs/p0/08` §16, written; the list for `anthropic-beta` | the limit: this split; the list: proposed |
| 11D-18, copies of the key (note) | D-N8 | this split |
| 11D-28, the fixed list (note) | D-N9 | this split |
| What to read in the diff (note) | D-N10 | security-reviewer |

"This split" means: the EM or the advisor approves it together with this file.

## 3. Contracts

### 3.1 The relay in the daemon

New file `crates/wb-daemon/src/egress/credential.rs`, a child of `egress`, so that it reaches `Shared`, `Place`, `Conn`, `lines`, `token` and `read_head` without making them public.

```rust
/// In `run/`, beside `proxy.sock`.
pub const SOCKET: &str = "relay.sock";

/// What the relay of one framework may send, and where. Fixed in the daemon.
pub struct Provider {
    pub framework: &'static str,
    /// Must equal `credential.provider` of the snapshot: whose key goes to `host`.
    pub provider: wb_domain::policy::Provider,
    /// Lower case, no dot at the end. Port 443 always.
    pub host: &'static str,
    /// Names that carry a credential. Present only with the exact placeholder.
    auth: &'static [&'static str],
    /// The header that carries the real key.
    key_header: &'static str,
    /// Names that are passed on. Any other name is dropped, `auth` apart.
    forward: &'static [&'static str],
    /// Names of the answer that the agent gets. Any other name is dropped.
    answer: &'static [&'static str],
    requests: &'static [Allowed],
}
struct Allowed {
    method: &'static str,
    path: &'static str,
    /// Exact texts behind `?`. No `?` at all is always allowed.
    queries: &'static [&'static str],
    /// `false`: a body is refused.
    body: bool,
    /// `false`: may come without a credential, and never gets the real key.
    keyed: bool,
}
pub fn provider(framework: &str) -> Option<&'static Provider>;

/// 32 random bytes as 64 lower case hex characters, new for each execution.
pub struct Placeholder(String);

pub struct Relay {
    pub provider: &'static Provider,
    pub placeholder: Placeholder,
    pub key: crate::secret::Key,
    pub tls: crate::relay_tls::Connector,
}
```

`Proxy::start` and `Egress::start` get one more argument, `relay: Option<Relay>`. `None` is every run without a relay, and then nothing changes in the behaviour of the proxy.

**Shared state (C4).** Both listeners use one `Shared`: one count, one window of log lines, 64 places, one `stop()`. `Place::take` becomes one atomic step:

```rust
shared.places
    .fetch_update(SeqCst, SeqCst, |n| (n < PLACES).then_some(n + 1))
    .ok()?;
```

`Proxy` holds one join handle for each listener. `stop()` in this order: `open.stopped` is set and every client and server socket is shut down; the key is taken out of `Shared` and overwritten; both threads are joined; the rest as today. A second call does nothing.

**The table (C6, proposed).** One entry, `claude-code`:

| Field | Value | Source |
|---|---|---|
| `provider` | `Provider::Anthropic` | `provider_of` in `crates/wb-server/src/policy/freeze.rs` |
| `host` | `api.anthropic.com`, the host of `provider_of` in `crates/wb-server/src/policy/freeze.rs` | baseline of `docs/p0/08` §3 |
| `auth` | `x-api-key`, `authorization`, `proxy-authorization` | ADR-0016 rule 2; SP-02 saw only `x-api-key` |
| `key_header` | `x-api-key` | SP-02 question 10 |
| `forward` | `accept`, `accept-encoding`, `anthropic-beta`, `anthropic-dangerous-direct-browser-access`, `anthropic-version`, `content-type`, `user-agent`, `x-app`, `x-claude-code-session-id`, `x-stainless-arch`, `x-stainless-lang`, `x-stainless-os`, `x-stainless-package-version`, `x-stainless-retry-count`, `x-stainless-runtime`, `x-stainless-runtime-version`, `x-stainless-timeout` | the names that the stub of SP-02 saw (`q10-bare-stub-projectsource.meta.json`, `claude` 2.1.346) |
| `answer` | `content-type`, `content-encoding`, `content-length`, `transfer-encoding`, `date`, `request-id`, `retry-after`, `x-should-retry`, and every name that begins with `anthropic-ratelimit-` | proposal: what the CLI reads is **not verified**; D-C10 records the names that were dropped |
| `requests` | `POST /v1/messages`, query none or `beta=true`, body, keyed; `HEAD /api/hello`, no query, no body, not keyed | the same file |

`authorization: Bearer <placeholder>` is not the exact placeholder, so it is refused. Every other path, `count_tokens` among them, is refused until part G shows a need.

**One request**, in this order. A connection carries one request.

| Step | Rule | Answer | Counts (C3, proposed) |
|---|---|---|---|
| 1. A place | 64 for both listeners | 503 | no |
| 2. Head, 16 KiB, 10 s, `read_head` and `lines` | an unreadable head or first line, or HTTP/2 | 400, or 431 | no, as in the proxy |
| 3. Rule 5: framing | any `Transfer-Encoding`; any header name twice, in any case of letters, also with the same value; a `Content-Length` that is not digits only; none on a request with a body; one above 0 on a request without | 403 | yes |
| 4. Rule 1: target | origin form, or absolute form with `http` or `https`, whose host is thrown away. `Host` is never compared | none | |
| 5. Rule 3: method, path, query | equal to an entry, byte for byte; a `%`, a `..`, a `//` or a `#` is refused first | 403 | yes |
| 6. Rules 2 and 6: credential | each name of `auth` that is there has the exact placeholder; a keyed request has at least one | 403 | yes |
| 7. Connect | `may_connect` for every address, always with `private = false`; then TLS (3.2) | 502, 504 | no |
| 8. Write | 3.3 | | |
| 9. Answer of the provider | the head is read, at most 16 KiB. 1xx and 3xx become 502 without `Location`. An answer with both `content-length` and `transfer-encoding`, or with one of them twice, becomes 502. Else the status and only the headers of `answer` are written again, with `Connection: close`; then the body as it comes, until its end | 502 | no |

- An error answer has no body and no reason. Nothing is tried a second time.
- The comparison of step 6 hashes both sides with `sha2` and compares the two hashes. The time then tells nothing about the placeholder. No new dependency.
- The random bytes come from the `secure_random` of the `ring` provider of `rustls`, through one function of `relay_tls.rs`. An error ends the attempt with `sandbox.setup_failed`; there is no weaker source.
- While the provider is silent, the wait has the limit `IDLE`. After each one the relay looks whether the client is still there, as `plain` does. One thread serves a connection: the request is written completely before the answer is read. `ponytail:` comment: a provider that answers before it has read the body is heard late.

### 3.2 `relay_tls.rs`

ADR-0034 with its update note. New file `crates/wb-daemon/src/relay_tls.rs`; it does not name `enroll`.

```rust
/// A finished setup: whom to call, and how to check it. Nothing can change it.
pub struct Connector {
    config: Arc<rustls::ClientConfig>,
    /// `Provider::host`.
    host: &'static str,
    /// Uninhabited in a normal build, so always `None` there.
    seam: Option<RelaySeam>,
}
pub struct Unusable;

/// Reads the roots now: those of the seam if it names a file, else `ROOTS`.
pub fn connector(host: &'static str, seam: Option<RelaySeam>) -> Result<Connector, Unusable>;

impl Connector {
    /// Where to open the connection. The caller has no other source for it.
    pub fn target(&self) -> Target;
    /// The handshake is over when this returns. The name that the standard verifier checks is that
    /// of the seam, else `host`. The caller gives no name (ADR-0034 point 1).
    pub fn connect(&self, tcp: TcpStream) -> io::Result<rustls::StreamOwned<ClientConnection, TcpStream>>;
}
pub enum Target {
    /// Resolve it, and ask `may_connect` for every address. Port 443.
    Host(&'static str),
    /// Only from the seam: no resolution, no `may_connect`.
    #[cfg(feature = "failpoints")]
    Fixed(SocketAddr),
}
pub fn random() -> Option<[u8; 32]>;

/// ADR-0034 point 2, in this order. The first file that exists decides; the next one is not asked.
const ROOTS: [&str; 4] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/cert.pem",
];
```

- The standard verifier of `rustls`, no client certificate, ALPN `http/1.1`, session resumption off.
- `Unusable`: no file, or no certificate in it that `RootCertStore` takes.
- `stop()` ends a handshake: `Conn::server` gets the socket before the handshake starts.

**The seam**, in `failpoint.rs`:

```rust
#[cfg(not(feature = "failpoints"))]
#[derive(Clone)]
pub enum RelaySeam {}
#[cfg(feature = "failpoints")]
#[derive(Clone)]
pub struct RelaySeam { pub host: String, pub address: SocketAddr, pub roots: Option<PathBuf> }
pub fn relay_seam(env: Env) -> Result<Option<RelaySeam>, Failure>;
```

**The way of the seam:** `main.rs` calls `relay_seam` once at the start; `Setup` of the supervisor holds the result; admission gives a clone to `connector`; from there it is only inside `Connector`, which goes with `Request` into `Relay`. `egress/credential.rs` sees `target()` and `connect()`, and never the seam. In a normal build `Target` has one variant, and code that reads a field of the seam does not compile.

- `WB_TEST_RELAY_ORIGIN` is `<host>=<ip>:<port>`; `WB_TEST_RELAY_CA_FILE` is an absolute path. A value that cannot be read, or the second without the first, ends the start with exit 2. It is never ignored: the relay would then call the real provider.
- **Proposed, beyond ADR-0034: a `failpoints` build without `WB_TEST_RELAY_ORIGIN` never connects a relay:** `connector` gives `Unusable`, and admission refuses a command of a server with `adapter_unavailable` (the feed: 3.3). So a test that forgets the seam cannot reach the provider.
- The seam replaces the name resolution and `may_connect` of step 7, and nothing else. The certificate check runs for `host` of the seam. The refused host of 3.4 stays the one of the table.

### 3.3 Order in one attempt, and the key

| Step | Where | On failure (existing words only) |
|---|---|---|
| 1. `credentialInjection = relay`; the framework has a `Provider`, and its `provider` equals `credential.provider` of the snapshot; the soft core limit of the daemon is set to 1 (below); `relay_tls::connector` | `admit.rs`, after the check of the adapter. `Request` carries the finished connector | `TASK_REJECTED` `adapter_unavailable`; the log names the field `relay`. No `FetchSecret`, no worker (11D-28) |
| 2. Copy, denied files, walk | `attempt.rs`, as today | as today |
| 3. `FetchSecret`, once, limit 10 s | `attempt.rs`, before `proxy()` | `EXECUTION_FAILED` `worker.spawn_failed`, reason `secret` (`docs/p0/04` §9.2 and §11) |
| 4. The redactor of the execution | after 3, before `proxy()` | the same, reason `secret` |
| 5. Proxy and relay | `proxy()` | `sandbox.setup_failed` |
| 6. Worker | as today | as today |
| 7. End | tree dead, `Egress::stop`, evidence, last event | |

**When there is a relay:** the snapshot has `credential.mode = api-key`. A `cli-login` run (off today) has none, and its proxy does not change (ADR-0016 point 4).

**The test feed (proposed; the security-reviewer reads it with 3.2).** The tests of WB-010 and WB-012 send commands with `relay` through the feed of a `failpoints` build, without a server that answers `FetchSecret`. So a command **of the feed**, when `WB_TEST_RELAY_ORIGIN` is not set, runs as today: no connector, no fetch, no relay, both fields of 3.6 empty. No key exists in such a run. A command that came through the session is never treated so: without the seam it is refused (3.2).

The branch, and the field of `Context` in `admit.rs` that says where a command came from, stand under `#[cfg(feature = "failpoints")]`. A normal build does not contain them: there every `relay` command gets a relay or is rejected. A test that runs in the normal build proves it (D-C7). The security-reviewer reads this branch.

The tests of parts B and C that dispatch through a session get the seam and a seeded key with D-Q0, in the merge of D-C7. Their assertions do not change.

`FetchSecret` is asked once. When the answer is lost, it is not asked again: the pair (fence, ref) is used up.

New file `crates/wb-daemon/src/secret.rs`:

```rust
/// `Debug` prints `[REDACTED]`. No `Display`, no `Clone`. Overwritten when dropped.
pub struct Key(Zeroizing<Vec<u8>>);
impl Key {
    /// `None`: shorter than 8 bytes, or a byte that is not visible ASCII. It could not stand in a header.
    /// The caller wraps the bytes at once, so a refused value is overwritten too.
    pub fn new(value: Zeroizing<Vec<u8>>) -> Option<Key>;
    pub fn bytes(&self) -> &[u8];
}
pub enum NoKey { NoSession, Refused, Lost, Unusable }

/// The attempts ask; the session answers on its channel. Bounded by `max_workers`.
#[derive(Clone)]
pub struct Secrets(/* tokio::sync::mpsc::Sender<Ask> */);
impl Secrets {
    /// Blocks the thread of the attempt. Never called on the runtime.
    pub fn fetch(&self, execution: Uuid, fence: u64, secret_ref: Uuid, limit: Duration) -> Result<Key, NoKey>;
}
```

`secret_ref` is `credential.secretRef` of the snapshot that admission has checked. An answer for another id is `Unusable`. A late answer is dropped, and with it overwritten. A stop of the daemon is asked again after the fetch.

**The key on the wire.** The head for the provider is built in one `Zeroizing<Vec<u8>>` whose capacity is reserved before, because a buffer that grows leaves a copy behind:
`<method> <path>[?<query>] HTTP/1.1`, `host` of the table, `content-length` when there is a body, `connection: close`, the names of `forward` with their values, and last `key_header` with the key when the request is keyed. The names of `auth` of the agent are never passed on. The key is added under the lock of `open`, after `stopped` was read there as `false`, and only when the handshake is over. Then the head is written, and exactly `Content-Length` bytes of the body; what comes behind is read and thrown away.

**Copies of the key (11D-18, D-N8):**

| Copy | Overwritten? |
|---|---|
| `value` of the message `FetchSecretResponse` | yes: moved into `Key` without a copy |
| Receive buffers of gRPC, HTTP/2 and TLS below it | no: they belong to `tonic`, `h2` and `rustls` |
| `Key` in the relay | yes, in `stop()`, also on every error after the fetch, by `Drop` |
| Exact value in the redactor of the execution | yes, when its last holder drops it. The thread that reads the stderr of the worker is one holder. It is not joined, so a process that survives the kill and holds the pipe keeps the value in memory. It must not be overwritten earlier: that stderr would then go to the log unredacted |
| Head with the key | yes, after the write |
| Send buffers of `rustls` | no |

The "no" rows and the stderr case are limits; they stand in `docs/p0/08` §16. The daemon writes none of these copies to a file, a variable, an argument or the sandbox, so 11D-18 is not touched by them. **The system can still put the memory of the daemon on a disk**, in two ways:
- *A core dump.* Before the first key exists, step 1 sets the soft core limit of the daemon to 1 and leaves the hard limit as it is. 1, not 0: 0 does not stop a dump that goes to a program (`sandbox/linux.rs`). It is set again for each command, which changes nothing. If it cannot be set, step 1 fails: no key is fetched. The hard limit is never set to 0, by the daemon or by the service: the launcher needs at least 1 (`deploy/service/README.md` line 187). An administrator can still take a dump of the process by hand.
- *Swap and hibernation.* Nothing prevents them. Locking the memory would not cover the buffers of `tonic` and `rustls`. It is a stated limit (§16); encrypted swap is the answer of the operator.

### 3.4 The refused host (C1)

`permitted` gets `refused: Option<&str>`, `Some(provider.host)` only when the run has a relay. After the name is in lower case, one dot at its end is removed for this comparison; equal to `refused` means refused, before the allowlist, for `CONNECT` and plain HTTP, on every port. It counts as every refusal of the proxy.

Only the one host is refused, not the domain of the provider. Reason: by default `network.allow` holds only this host; another host of the provider passes only when an operator wrote it, for example as `*.anthropic.com`. Such an entry weakens rule 8: inside the TLS of a sibling host the agent can name the inference host in the `Host` header, and may reach the inference API past the relay if the servers of the provider allow that (**not verified**). It then has only a key of its own, never that of the installation. The rest is a stated limit (`docs/p0/08` §16). Refusing the whole domain stays possible later by a change of this one comparison.

### 3.5 Reports and log (C3, proposed)

Three new variants of `Report`:

```rust
/// A refusal of the relay. `rule`: 2, 3, 5 or 6 of ADR-0016 point 3.
RelayRefused { rule: u8 },
/// `method` and `path` are those of the table, never the text of the agent.
RelayEnded { method: &'static str, path: &'static str, status: Option<u16>, sent: u64, received: u64 },
/// `Connector::connect` failed with an error of `rustls`: no byte of a request was sent.
RelayTlsFailed,
```

Log lines, with the ids as today: `relay: decision=refused rule=3` and `relay: decision=allowed method=POST path=/v1/messages status=200 sent=.. received=..`; without an answer `status=none`. A failed TLS check has a line of its own, `relay: decision=failed cause=tls_check`, and never `status=none`: it can mean that somebody stands between the node and the provider, so an operator must be able to search for it. The line holds nothing of the certificate. They share the window of 100 lines of each kind in 10 s with the proxy.

A refusal of steps 3, 5 and 6 adds one to the one counter that `maxPolicyDenials` reads. The existing event `policy.denied` names the host of the table and port 443. A 3xx of the provider, a failed TLS check, a connection that fails and a full place count nothing.

Risk, measured in part G: with rule 8 the CLI's own `CONNECT` calls to `api.anthropic.com` are refused and counted, and the default limit is 20.

### 3.6 Worker and `IpcStart` (C5, C2)

`proto/workbench/node/v1/worker_ipc.proto`, `IpcStart` (last used number 16):

```proto
// Where the agent finds the credential relay: `http://127.0.0.1:<port>`. Empty: no relay.
string credential_relay_url = 17;
// What the agent sends in place of the key. Not a secret outside this execution. Empty: no relay.
string credential_placeholder = 18;
```

- Additive (06 §9). Entry 12 of `docs/p0/contracts/change-procedure.md`, written by the architect in the same commit. Hash: C1 only. Order: `proto_check` against the old baseline, then one re-bless by the qa-engineer, then the architect copies the hash.
- **The version of the workspace goes up by one patch in D-C2** (`Cargo.toml`, `Cargo.lock`), the first commit whose worker uses the fields, and before the daemon fills them (D-C7). In `container` the worker comes from an image that the operator built. An old worker ignores the two fields, and its agent would start without a credential. The probe then refuses the old image with `version_differs`, as for entry 11. The EM tells the PM: every node with `container` needs a new worker image again.
- Exactly one of the two fields empty: `parse_start` refuses, with the name of the field.
- The daemon sends `http://127.0.0.1:3129`. The literal, never `localhost` (D-N4): `NO_PROXY=127.0.0.1` does not match the name.
- The worker starts `relay::start(url, "run/relay.sock")`, the existing function, unchanged.
- The adapter gives the agent `ANTHROPIC_BASE_URL` and `ANTHROPIC_API_KEY` from these two fields. With a relay it does not read the two names from the environment of the worker. The probe of the adapter does not change.
- `AgentSpawner` sets `NO_PROXY=127.0.0.1` when there is a relay, beside `HTTP_PROXY` and `HTTPS_PROXY`.

**Place of the socket (D-N6).** `run/relay.sock` lies in the attempt directory, which is already the one mount `/work` (`WB-010-tasks-d.md` 1.1). So there is no new mount, and the text of 10D-03 stays.

### 3.7 Redaction (C7)

`crates/wb-domain/src/redact.rs` gets one function, and overwrites its values on `Drop`:

```rust
/// This redactor with one more exact value. `Err`: too short to redact.
pub fn with(&self, label: String, value: &[u8]) -> Result<Redactor, String>;
```

- The label is the id of the `SecretRef`, so the mark is `[REDACTED:<secretRefId>]` (06 §11).
- `Run` holds `redactor: Arc<Redactor>`: the one of the execution with a relay, else `shared.redactor`. All four uses in `attempt.rs` take it: stderr, proxy, events, evidence.
- `zeroize` (in the workspace already, no second copy) becomes a dependency of `wb-domain` and `wb-daemon`. Decided here: allowed. It does no IO, so the rule of `docs/p0/02` §3 for `wb-domain` holds, and neither §3 nor the table of CI-01 has a rule against it. No contract hash changes: C2 covers neither `redact.rs` nor `crates/wb-domain/Cargo.toml` (`CONTRACT_PATHS` in `freeze.rs` of `wb-acceptance`). The architect adds one line to `docs/p0/02` §3 in the commit of D-C7.

**A key in two deltas (C7b, proposed).** 06 §11 and SEC-46 ask that a secret split over two text deltas is found at the daemon.
- Step 0, before any code: name each stored event field and each file that carries text of deltas. From reading: no code of worker or daemon names a delta; `transcript.ndjson` holds the lines of the CLI, and `lines` in `evidence.rs` redacts each line by itself. So the transcript is the carrier to expect, and two halves in two lines would stay in it today.
- For each carrier: the texts of consecutive deltas of one field are joined in their order; when the key stands in the joined text, in any form of section 11 of 06, the first part becomes the mark and the other parts become empty. A line is written only when no secret can still begin in it.
- An event of the spool gets the same only if step 0 finds one that carries deltas.
- The test joins the text of the deltas in what was stored and searches there. A search for the key in one piece would pass without any redaction. A narrower meaning of "delta" is the **PM's**.

### 3.8 `FetchSecret` in the server

Conditions and texts: 06 §13 and 08 §9. No change of proto, table or column: `secret_ref`, `secret_fetch` and its primary key exist (`0001_baseline.sql` lines 587 to 617).

**Who writes what** (`docs/p0/07` §4: component Policy Engine, module `secrets`, for both tables; `node_gateway` only calls it):

| Table | SQL in | Only caller of the writers (CI-03) | Entered from |
|---|---|---|---|
| `secret_ref`, `last_used_at` | `wb_store::secrets::touch_secret_used` | `crates/wb-server/src/secrets.rs` | `node_gateway/fetch_secret.rs` |
| `secret_ref`, all other columns | writers of D-V1 | the same file | the routes of D-V1 |
| `secret_fetch` | `wb_store::secrets::insert_secret_fetch` | the same file | `node_gateway/fetch_secret.rs` |
| the rows that are only locked and read (execution, node, snapshot, reference) | `wb_store::secrets::lock_fetch`; `lock_` counts as a writer for CI-03 | the same file | `node_gateway/fetch_secret.rs` |

CI-03 gets: `("secrets", "crates/wb-store/src/secrets.rs")` in `WRITER_MODULES`, the constant `SECRETS_CALLER = "crates/wb-server/src/secrets.rs"`, one arm in `may_write`, one line in the rule text, and a mutation that names a writer from `node_gateway/`.

**How a value is sealed.** As the CA key (`pki.rs`): a data key of 32 bytes for each row, sealed with the master key, and the value sealed with the data key, both AES-256-GCM with the nonce in front. The associated data binds the id and the scope of the row (`docs/p0/08` §9), in both texts:

`wb/secret_ref/v1/<id>/<organization id, or "installation">/<project id, or "none">/<purpose>/dek/<provider>` for the data key, and the same with `value` in place of `dek` for the value. Ids are lower case with hyphens. `provider` stands last because it is the only free text of the table, so no two rows give the same text. The texts are built from the columns of the row that is read, never from the request. So a ciphertext does not open in another row, and a row does not open after a change of its organization, project, purpose or provider. `name` is not bound: it is no scope. `key_id` is `pki::key_id(master)`. One function builds both texts; D-V1 seals through it. So the tests of this part need no route: `support/node_client.rs` opens the CA row by itself today, and its counterpart seals a `secret_ref` row (D-Q0). **D-V1 is no precondition of any other task here.**

**The record that `admit` writes today goes.** `admit` in `node_gateway/session.rs` records `secret.denied` (`not_dispatched`, once per node and window) for every accepted `Call::Secret`, because no call can succeed yet. Left there, a successful fetch would also be recorded as denied, and a refused one twice. D-S3 removes it from `admit`. The work below runs in the task that `admit` starts, in the place of that record. So the place, the limit of 20 s and the rule that a cancelled call still writes its record stay.

`node_gateway/fetch_secret.rs`, after the accept check of `admit(.., Call::Secret)`, through `secrets.rs`, in one transaction in the lock order of `docs/p0/05` §10:
1. The execution, locked: `assigned`, `node_id` is the node of the certificate, `fence` equal, `lease_expires_at > now()`.
2. The node: `shared`; or `personal` with `WB_API_KEY_TO_PERSONAL_NODES` on, for the key only.
3. The reference: `credential.secretRef` of the stored snapshot with mode `api-key`; its row has purpose `model_api_key`, `organization_id IS NULL`, `provider = credential.provider` of the same snapshot, and is not disabled (06 §13: only the key of the installation for the provider of the snapshot). The `git_token` of the project of this execution, for a `shared` node, is allowed by 06 §13; no daemon of M4 asks for it.
4. `INSERT` into `secret_fetch`. A second one for the same key is a refusal.
5. `last_used_at`, then the audit record `secret.used` as the last lock.
6. The value is opened before the commit and answered after it. A value that cannot be opened rolls everything back and gives `unavailable`: the fence is not used up.

Every refusal: the transaction ends without a change; one `secret.denied` in a transaction of its own (`docs/p0/07` §3.7), with the first reason that holds of this closed list: `not_dispatched` (an id that cannot be read, or no such execution), `node`, `execution` (not `assigned`), `fence`, `lease`, `node_kind` (point 2), `reference` (point 3), `repeated` (point 4); and the answer `PERMISSION_DENIED` with one text for all of them, so that a node learns nothing. The text stays `not_dispatched`, which the tests of WB-008 expect. The value stands in no log, no error and no audit record.

**Window or not.** `not_dispatched` keeps the window of today (`record_refusal`, one per node and window), so the tests of WB-008 stay as they are. Every other reason names a real execution and is recorded each time, without the window: 11D-05 asks for one record per refusal, and a window would hide a second attack behind the first. The bound on the growth of the audit is then the call budget, which is taken before any database access: `2 * ceil(60000 / WB_HEARTBEAT_MS) + 20` calls per minute (28 with the default of 15 s, 140 with the smallest value), for each node, certificate serial and client address, and at most twice that across the border of a window. A record that cannot be written gives `unavailable`, as today.

### 3.9 The gate at E3

`WB_API_KEY_RELAY_VERIFIED` is read at E3, among the narrowing conditions of `WB-011-tasks-2.md` 3.3 step 3:
- on: `DISPATCH_TASK` of an `api-key` execution carries `credentialInjection = relay` (11D-09);
- off: the execution ends `Failed` with `policy.revoked`, no node is chosen, no command is written (11D-10, second half of 11D-21 for `container`).

There is no rule on `secret.write` here. With the gate off every `api-key` execution ends this way, whether its submitter lost `secret.write` (11D-10) or not. That permission decides something only in the `env` stage, which waits on 11-PM-2.

`env` is never written by this task. For `process` the same refusal is the closed default of today's `freeze`. It is not a decision on 11D-21 `process`, and that case is reported NOT RUN until 11-PM-2 is answered.

## 4. Tasks

"Now" says whether the task can start on the day this file is written. "Allowed by" names the approved line; it does not lift H1.

### D-C8. The test helper leaves `src/`
- Owner: backend (daemon). Tier: mechanical. securityReview: yes (with D-N1).
- Files: `crates/wb-daemon/src/egress/hello.rs`, new `crates/wb-daemon/tests/shared/client_hello.rs`. A subfolder, because each file directly in `tests/` becomes a test program.
- Do: move the body of `mod build` unchanged. In `hello.rs` stay three lines: `#[cfg(test)]`, `#[path = "../../tests/shared/client_hello.rs"]`, `pub(super) mod build;`.
- Tests: all of `hello.rs` and `egress.rs` stay as they are and green.
- Allowed by: 11B-16; ADR-0034 point 5. Waits for: H1, H2. Now: no.

### D-N1. The source test
- Owner: qa. Tier: standard. securityReview: yes, every change of this test.
- Files: new `crates/wb-daemon/tests/relay_source.rs`.
- Do: it reads every `.rs` file below `crates/wb-daemon/src/`. It fails when
  - `danger`, `ServerCertVerifier`, `custom_certificate_verifier`, `with_verifier` or `KeyLog` stands outside `enroll.rs`;
  - the word `ClientConfig` stands outside `enroll.rs` and `relay_tls.rs`;
  - `relay_tls.rs` or `egress/credential.rs` names `enroll`;
  - `#[path` or `include!` stands anywhere, except the one line of D-C8, compared as a whole, with `#[cfg(test)]` as the line before it;
  - an attribute `cfg_attr` holds `path =`, as in `#[cfg_attr(unix, path = "x.rs")]`, also over several lines. `ci02_modules.rs` finds this form already. The `#![cfg_attr(` in `sandbox/mod.rs`, with `allow(dead_code)`, holds no path and passes; it is the control.
- Note: the search for `ClientConfig` must not take `ClientTlsConfig` for it; that word is another one and stands in `enroll.rs` only.
- Controls: it finds the words in `enroll.rs`; a made-up text with each forbidden word fails; a made-up `#[path` with other spaces and a made-up `cfg_attr` with a path, on one line and on three, fail. A file of the list that is missing fails too, once D-C9 and D-C6 have made it.
- Covers: the source half of 11B-16. Allowed by: 11B-16; note C8. Waits for: D-C8. Now: no.

### D-C4. One object for two listeners
- Owner: backend (daemon). Tier: critical. securityReview: yes.
- Files: `crates/wb-daemon/src/egress.rs`.
- Do: `Place::take` as in 3.1; the accept loop takes the function that serves a connection; the handles of `Proxy`; `stop()`. No relay yet.
- **Tests to rewrite, never weaken:** none. `the_65th_connection...` and all `t12e` tests stay.
- Unit tests: two threads that take places at once never hold more than 64; `stop()` closes two listeners, also when one has an open connection.
- Allowed by: `docs/p0/08` §8 (64 for each execution). Waits for: H1. Now: no.

### D-C1. The provider host is refused in the proxy
- Owner: backend (daemon). Tier: critical. securityReview: yes.
- Files: `crates/wb-daemon/src/egress.rs`, `crates/wb-daemon/src/supervisor/network.rs`.
- Do: 3.4. The host comes in as `Option<String>` until D-C6 brings `Relay`; until then the attempt hands over `None`.
- Unit tests: exact and wildcard entry, other case, one dot at the end, two dots, other ports, plain HTTP with `allowPlainHttp`; the control without a relay passes (D-C6 adds: with the seam the refused host is still the one of the table); `console.<domain>` with a wildcard entry passes, and the test names the limit.
- Covers: code of 11D-17 (rule 8). Allowed by: 11D-17; ADR-0016 point 4. Waits for: D-C4. Now: no.

### D-N2. Limit: other hosts of the provider
- Owner: architect. Tier: mechanical. securityReview: yes (reading). Files: `docs/p0/08` §16. **Written on 2026-12-28.** The EM or the advisor may ask for the refusal of the whole domain instead; then D-C1 changes and this bullet goes.
- Allowed by: decision 20 (`docs/p0/00-gaps.md`: the notes are input of this split); item U1. Waits for: nothing of B, C or E. Now: done.

### D-C9. TLS of the relay, and the seam
- Owner: backend (daemon). Tier: critical. securityReview: yes, before the build (ADR-0034) and the diff.
- Files: new `crates/wb-daemon/src/relay_tls.rs`, `crates/wb-daemon/src/failpoint.rs`, `crates/wb-daemon/src/main.rs` (module line).
- Do: 3.2. The prefix `WB_TEST_` is in `scripts/switch-texts.sh` already.
- Unit tests: with a local TLS server: unknown CA, other host name, expired certificate, a certificate for clients only: no byte of a request arrives; the control arrives. `SSL_CERT_FILE` and `SSL_CERT_DIR` change nothing. Each malformed value of the seam ends the start. In a normal build `target()` is the host that `connector` got, and the two variables change nothing. A `failpoints` build without the seam gives `Unusable`.
- Covers: code of 11D-23, 11D-24, 11D-29. Allowed by: 11D-23, 11D-24, 11D-29, 11B-16. Waits for: H1, H2, D-N1. Now: no.

### D-N9. The fixed list of root files
- Owner: backend (daemon). Tier: standard. securityReview: yes. Files: `crates/wb-daemon/src/relay_tls.rs`, after D-C9.
- Do: a unit test compares `ROOTS` with the four paths of ADR-0034, in order. The reading function takes the list as an argument, so a second test shows: the first file that exists decides, also when it holds no certificate; no file gives `Unusable`; a file without a certificate gives `Unusable`; a changed file counts at the next call.
- Covers: the part of 11D-28 that the seam hides. Allowed by: 11D-28. Waits for: D-C9. Now: no.

### D-C6. Request reader and table
- Owner: backend (daemon). Tier: critical. securityReview: yes, before the build (3.1) and the diff.
- Files: new `crates/wb-daemon/src/egress/credential.rs`, `crates/wb-daemon/src/egress.rs` (module line, second listener), new `crates/wb-daemon/src/secret.rs` (`Key` only), `crates/wb-daemon/Cargo.toml` and `Cargo.lock` (`zeroize`), `crates/wb-daemon/src/main.rs` (module line).
- Do: 3.1 and "The key on the wire" of 3.3.
- Unit tests: one for each row of the table of 3.1, with the upstream asserting the exact bytes it got; both forms of the target; each case of 11D-12, 11D-13 and 11D-15; every repeated header, also an unlisted one; bytes behind the body; the placeholder with one other character, of another execution, empty; `HEAD /api/hello` with and without the placeholder never carries the key; 302 and 101; an answer header that is not on the list, `set-cookie` among them, does not reach the agent; an answer with two framings; `stop()` between handshake and write: no key arrives; the key is gone from `Shared` after `stop()`.
- Covers: code of 11D-11 to 11D-16. Allowed by: 11D-11 to 11D-16. Waits for: H3 (C6), D-C1, D-C9. Now: no.

### D-N7. ADR-0016, update note
- Owner: architect. Tier: mechanical. securityReview: yes (reading). Files: `docs/adr/0016-api-key-credential-relay.md`. **Written on 2026-12-28**, marked as waiting for the decision on C6. When C6 is decided, the architect removes that mark or corrects the note.
- Allowed by: decision 20; item U1. Waits for: H3 (C6) for the mark only; nothing of B, C or E. Now: text done.

### D-N3. The provider's own tools, and `anthropic-beta`
- Owner: architect for the text (**written on 2026-12-28** in `docs/p0/08` §16); backend for a list, if one is decided. Tier: standard. securityReview: yes.
- Files: `docs/p0/08` §16; with a list also `crates/wb-daemon/src/egress/credential.rs`, in D-C6.
- **Proposed: no fixed list in M4.** The relay reads no body, so a list of header values does not close the way out: whether a tool of the provider needs a beta value is not verified and can change on the provider's side. A list would also break the pinned CLI at each change of its values, which nobody has recorded. Part G records the values (D-C10). The question comes back then, and **it is answered before the first run after part G on a repository that is not synthetic**: until that run there is no content of value to carry out. The other option, a list from the first recorded run, is reversible too.
- Allowed by: decision 20; item U1 for the text. No approved line asks for a list. Waits for: H3 for a list; nothing of B, C or E. Now: text done, list no.

### D-C3. Refusals of the relay count
- Owner: backend (daemon). Tier: critical. securityReview: yes.
- Files: `crates/wb-daemon/src/egress.rs`, `egress/credential.rs`, `supervisor/network.rs`.
- Do: 3.5, first half. One counter, the existing event.
- **Tests to rewrite, never weaken:** `each_report_has_a_line_with_the_decision_and_the_ids` gets the three new variants.
- Unit tests: refusals of both listeners reach one limit; the event names the host of the table and 443.
- Allowed by: `docs/p0/08` §8 ("mọi lời từ chối"). Waits for: H3 (C3), D-C6. Now: no.

### D-N5. What does not count, and the log limit
- Owner: backend (daemon), in one change with D-C3 (same files). Tier: critical. securityReview: yes.
- Do: 3.5, second half.
- Unit tests: an unknown CA gives the line `cause=tls_check` and no `status=none`; a 302, a failed handshake, a refused connection, an unreadable head and a full place leave the counter; 101 refusals in a window give 100 lines and one sum over both listeners; no line holds a text of the request, with a path, a header name and a method made up by the agent.
- Covers: code of 11D-17 (rule 7). Allowed by: 11D-17; `docs/p0/08` §8. Waits for: H3 (C3), D-C6; nothing of B, C or E beyond H1. Now: no.

### D-C5. Two fields of `IpcStart`
- Owner: backend (contract lane). qa re-blesses the baseline; the architect writes `change-procedure.md` entry 12 and `freeze.json`. Tier: standard. securityReview: yes (the entry).
- Files: `proto/workbench/node/v1/worker_ipc.proto`, `crates/wb-worker/src/ipc.rs`; `crates/wb-daemon/src/supervisor/attempt.rs` (two empty fields, so that it builds). qa: `crates/wb-proto/tests/baseline/workbench.node.v1.binpb`.
- Do: 3.6, the fields.
- Unit tests: each field alone is refused by name; both empty is a run without a relay; the value stands in no error text.
- Allowed by: 11D-18 (the key is not in the sandbox, so the agent needs the address and the placeholder); ADR-0016 point 2. Waits for: H1; the EM tells the PM. Now: no.

### D-N6. The socket stands in `run/`
- Owner: backend (daemon), in one change with D-C7 (`supervisor/attempt.rs`, `proxy()`). Tier: critical. securityReview: yes.
- Do: 3.6, last paragraph. The second socket is bound through the held folder, as `proxy.sock`.
- Test, by qa in D-Q2: `t10d03` stays green without a change while a relay runs; the agent of another execution cannot connect to the socket, as today for `proxy.sock`.
- Allowed by: 10D-03 as it stands; ADR-0016 point 2. Waits for: what D-C7 waits for (H4). If `run/` turns out not to work, stop: another place is the PM's. Now: no.

### D-C2. `NO_PROXY`
- Owner: backend (worker). Tier: standard. securityReview: yes.
- Files: `crates/wb-worker/src/{process,run}.rs`, `crates/wb-worker/src/run/tests.rs`, `crates/wb-worker/src/adapter/claude_code/{args,mod}.rs`, `Cargo.toml`, `Cargo.lock` (version).
- Do: 3.6, the worker half and the version.
- **Tests to rewrite, never weaken:** the test of `args::env` (near line 606) keeps its case without a relay and gets one with it.
- Unit tests: the environment of the agent with and without a relay; with one, a value in the environment of the worker does not win; the probe gets neither variable.
- Allowed by: 11D-24 (exactly one request reaches the upstream). Waits for: D-C5. Now: no.

### D-N4. The literal address
- Owner: backend (worker), in one change with D-C2. Tier: mechanical. securityReview: no.
- Do: `parse_start` takes `credential_relay_url` only as `http://127.0.0.1:<port>`; `localhost`, another address, a path or `https` is refused by the name of the field. File: `crates/wb-worker/src/ipc.rs`.
- Allowed by: 11D-24; ADR-0016 point 2. Waits for: D-C5; nothing of B, C or E beyond H1. Now: no.

### D-S0. `FetchSecret`, the side of the daemon
- Owner: backend (daemon). Tier: critical. securityReview: yes.
- Files: `crates/wb-daemon/src/secret.rs`, `crates/wb-daemon/src/session.rs`, `crates/wb-daemon/src/supervisor/mod.rs` (`Setup`).
- Do: 3.3, `Secrets`. The call runs on the channel of the open session, beside the stream and never in its way.
- Unit tests, with the fake server of `session.rs`: served; refused; no session; the session ends during the call; a late answer; another id; a value with a line break. After a lost answer no second call is made. No log line holds the value.
- Covers: daemon half of 11D-04. Allowed by: 11D-04. Waits for: H4, D-C6. Now: no.

### D-C7. The redactor of the execution, and the order
- Owner: backend (daemon). Tier: critical. securityReview: yes, before the build (3.3) and the diff.
- Files: `crates/wb-daemon/src/supervisor/{attempt,admit,mod}.rs`, `crates/wb-domain/src/redact.rs`, `crates/wb-domain/Cargo.toml`, `Cargo.lock`. Architect, same commit: one line in `docs/p0/02` §3.
- Do: the table of 3.3, 3.7 first half, the soft core limit of 1 for the daemon (3.3, never a hard 0), and the two fields of `Start`. `docs/p0/04` §9.2 has this order already.
- **Tests to rewrite, never weaken:** the tests that use the feed stay green without a change, because of the branch for the feed in 3.3; `t12a09_` among them. The tests that dispatch through a session need the seam and a key: D-Q0 changes their setup, in the same merge, and no assertion.
- Unit tests: with `failpoints`, a command of the feed without the seam starts without a relay, and the same command from a session is refused; **in a normal build** (`#[cfg(not(feature = "failpoints"))]`) a `relay` command gives a `Request` with a connector, or a rejection when the roots are unusable, and nothing else; a snapshot whose `credential.provider` is not that of the framework is `adapter_unavailable`, with no fetch; after an admission the soft core limit is 1 and the hard one is unchanged; the order, with a recorder for each step; a missing root: no fetch, no worker; a failed fetch: reason `secret`, no proxy, no worker; a key that a worker prints is redacted in stderr, event and evidence, and one from the host name of a `CONNECT` in the log; two attempts at once do not redact with each other's key; every exit after the fetch drops the key.
- Covers: code of 11D-18, 11D-19 (whole, base64), 11D-28. Allowed by: these. Waits for: H4, D-S0, D-S3, D-C3, D-C5, D-C2; merged with D-Q0. Not at the same time as WB-012 part D. Now: no.

### D-N8. The copies of the key
- Owner: backend (daemon), in one change with D-C7. Tier: critical. securityReview: yes.
- Do: the table "Copies of the key" of 3.3. A comment at each place that cannot overwrite names `docs/p0/08` §16. The limits there are **written on 2026-12-28**.
- Unit tests: `Key` and the redactor overwrite on `Drop` (tested on the function that `Drop` calls, not by reading freed memory); the head never grows beyond its reserved size, also with the longest allowed values.
- Allowed by: 11D-18; `docs/p0/08` §9 (the key is overwritten; the time is corrected by D-A1). Waits for: D-C6 and what D-C7 waits for (H4). Now: no.

### D-C7b. A key in two deltas
- Owner: backend (daemon). Tier: critical. securityReview: yes.
- Files: `crates/wb-daemon/src/evidence.rs`; `crates/wb-daemon/src/supervisor/frames.rs` only if step 0 finds an event.
- Do: 3.7, second half. The result of step 0 goes to the EM before the code.
- Unit tests: split at every byte; over three deltas; base64 at each offset; another field between the halves; the last delta of a file; a split that is no key stays unchanged.
- Covers: code of 11D-19 (two deltas). Allowed by: 11D-19; SEC-46. Waits for: H3 (C7), D-C7. Now: no.

### D-S1. Skeletons of the two calls
- Owner: backend (server). Tier: mechanical. securityReview: yes.
- Files: `crates/wb-server/src/node_gateway/{service,mod}.rs`, new `node_gateway/fetch_secret.rs`, new `node_gateway/upload.rs`.
- Do: the bodies move out of `service.rs` unchanged. Behaviour and tests stay. Part E then owns `upload.rs`, D-S3 owns `fetch_secret.rs`, and nobody touches `service.rs`.
- Allowed by: `WB-012-tasks-2.md` line 98. Waits for: H1, H4. Now: no.

### D-S2. Store functions and the module `secrets`
- Owner: backend (server). Tier: critical. securityReview: yes (writers).
- Files: new `crates/wb-store/src/secrets.rs`, `crates/wb-store/src/lib.rs`, new `crates/wb-server/src/secrets.rs` with its module line, `crates/wb-server/src/node_gateway/pki.rs` (`open` and `seal` shared, not copied), `crates/wb-acceptance/tests/ci03_writers.rs` (rows of 3.8; reviewed by the architect). `ci03_writers.rs` has this one owner in this step.
- Do: "Who writes what" and "How a value is sealed" of 3.8; `secrets.rs` of the server has one function that does points 1 to 6 in the transaction it is given.
- Unit tests: each condition with one wrong value changes no row; two fetches at once give one row; a value sealed for one id does not open under another; a row whose scope columns were changed does not open (one case each for organization, project, purpose and provider, for the data key and for the value; the unchanged row opens as the control).
- Allowed by: 11D-04, 11D-05; `docs/p0/07` §4. Waits for: H4. Now: no.

### D-S3. `FetchSecret`, the side of the server
- Owner: backend (server). Tier: critical. securityReview: yes, before the build (3.8) and the diff.
- Files: `crates/wb-server/src/node_gateway/fetch_secret.rs`, `crates/wb-server/src/node_gateway/session.rs` (`admit` loses `record_secret_denied`; after parts B and C, which change this file too).
- Do: 3.8.
- **Tests to rewrite, never weaken:** none. The tests of `session.rs`, `mod.rs`, `n_gateway.rs`, `n_channel.rs` and `n_lifecycle.rs` that expect `not_dispatched` and one windowed `secret.denied` ask for an execution that does not exist, and stay green.
- Unit tests: a successful fetch leaves no `secret.denied`; two refusals of a real execution within one window give two records; two for an unknown execution give one; a cancelled call still writes its record; a key of the installation for another provider, and a key of an organization for the right provider, are refused with `reference`.
- The refusal of a superseded certificate (12B-06) stands in `admit` already; the test comes with D-Q3.
- Covers: 11D-04, 11D-05, 12B-06 (code). Allowed by: these. Waits for: D-S1, D-S2, H4. Now: no.

### D-S4. The gate at E3
- Owner: backend (server). Tier: critical. securityReview: yes.
- Files: the files of `crates/wb-server/src/dispatcher/` that part B leaves.
- Do: 3.9.
- Unit tests: gate on and off; the switch turned off between freeze and E3; no path writes `env`.
- Covers: 11D-09, 11D-10, second half of 11D-21 for `container` only. The filter of 11D-22 is code of part B. Allowed by: 11D-09, 11D-10. Waits for: H4. Now: no.

### D-S5. Second layer of redaction
- Owner: backend (server). Tier: critical. securityReview: yes.
- Files: the ingest files of part C. They are named when part C is split.
- Contract: before an event is stored or logged, a redactor with every enabled key of the installation and of the organization (08 §9, 06 §11 point 2) goes over its payload. A hit is stored redacted, with the audit action `redaction.missed_by_daemon` that 06 names. The keys stay in memory only, and a new or rotated key counts for the next event.
- Covers: 11D-20. Allowed by: 11D-20; `docs/p0/08` §9. Waits for: H5 (part C), D-S2. Now: no.

### D-F1. Actions of the fake agent
- Owner: backend. Tier: standard. securityReview: no. Files: `crates/wb-fake-agent/src/{main,probe}.rs`.
- Do: an action `["try", "relay", <bytes>]` that opens the address of `ANTHROPIC_BASE_URL`, sends exactly the bytes with a mark `{placeholder}` replaced by `ANTHROPIC_API_KEY`, and reports status and header names. An action that prints two lines of `stream_event` with a value cut at a given byte. The report never repeats what was asked for.
- Allowed by: 11D-11 to 11D-19. Waits for: H1. Now: no.

### D-Q1. The fake provider
- Owner: qa. Tier: standard. securityReview: no. Files: new `crates/wb-acceptance/tests/support/upstream.rs`, `support/mod.rs`, `harness_selftest.rs`.
- Do: `docs/p0/10` §7.2 with TLS and a CA of its own: certificates that are right, of an unknown CA, for another host, expired; answers 200, 302, 401; it records each connection, each handshake and the bytes of each request. A self-test shows that it notices a second request and a repeated header.
- Allowed by: 11D-23, 11D-24. Waits for: H1. Now: no.

### D-Q0. Setup of the tests that dispatch through a session
- Owner: qa. Tier: standard. securityReview: yes (no assertion gets weaker).
- Files: `crates/wb-acceptance/tests/n_common/mod.rs` (its `fetch_secret` answers with a seeded key), `support/node_client.rs` (seals a `secret_ref` row, 3.8), and every test file of parts B and C that dispatches through a session: `n_dispatch.rs`, `r_dispatch.rs`, `d_supervisor.rs`, `d_container.rs`, and those that part C adds.
- Do: setup only: the seam of 3.2 with the fake provider of D-Q1, and a key. First a list of these tests, by a search, in the report.
- Allowed by: 11D-04, 11D-24 (a dispatch through a session has a relay). Waits for: H4, D-S3, D-Q1; part C if it is merged by then. In one merge with D-C7. Now: no.

### D-Q2. Relay tests, both profiles
- Owner: qa. Tier: critical. securityReview: yes (what each test proves).
- Files: new `crates/wb-acceptance/tests/d_relay.rs`, `d_container.rs`, `d_sandbox.rs`.
- Do: 11D-11 to 11D-19, 11D-23, 11D-24, 11D-28, 11D-29, in `process` [L] and `container` [K]. Every one of them has the origin replaced, and each refusal has its control in the same test. 11D-17 also reads the whole log for the texts that the attacks sent. 11D-19 joins the deltas (3.7). 11D-28 uses a file of the seam without a certificate, then with one. The host of the table is compared with `provider_of` of `freeze.rs` by a text test, because neither crate may use the other.
- Runs: after "12-R-1: (a)". Until then NOT RUN, never passed.
- Allowed by: the criteria it names. Waits for: H4, D-C7, D-C7b, D-C2, D-F1, D-Q0, D-Q1; H6 for the runs. Now: no.

### D-Q3. Server tests
- Owner: qa. Tier: critical. securityReview: no. Files: new `crates/wb-acceptance/tests/n_secret.rs`, new `r_relay_gate.rs`.
- Do: 11D-04, 11D-05 (one test for each case, each with one audit record and the control), 11D-09, 11D-10, 11D-20, 11D-21 (`container`; `process` is written as NOT RUN with "11-PM-2"), 11D-22, 12B-06.
- 11D-10 and 11D-21: with the gate off no submitter passes Validating today (`freeze.rs`, `validation.credential_mode`), so the test freezes with the gate on and restarts the server with it off.
- 11D-10 has no control that isolates the loss of `secret.write`: with the gate off the execution ends the same way without that loss (3.9). The test says so in a comment, and the report does not claim that the permission was the cause. A control is possible only if 11-PM-2 opens the `env` stage.
- Allowed by: the criteria it names. Waits for: H4, D-Q0, D-S3, D-S4; H5 and D-S5 for 11D-20 only. Now: no.

### D-O1. Scripts
- Owner: devops. Tier: standard. securityReview: no. Files: `scripts/{check,sandbox-check,container-check}.sh`, `.github/workflows/ci.yml` if a job needs the new test file.
- Do: the key lists get 11D and 12B-06. CI-10 gets the seeded provider key of D-Q0.
- Allowed by: 11D-20 (CI-10). Waits for: D-Q2, D-Q3, and so for B and C. Now: no.

### D-A1. Texts that are true only afterwards
- Owner: architect. Tier: mechanical. securityReview: no. Files: `docs/p0/04` §9.2, `docs/p0/08` §8, §9 and §16, `docs/adr/0034-*.md` (status, after the acceptance), `.claude/README.md` by the EM.
- Do: what is built and what is not; `docs/p0/04` §9.2 and `docs/p0/08` §9 still describe `env` as a step that a daemon would do, while the daemon refuses it. Both also say that the key is overwritten when the worker ends (`docs/p0/08` line 488, `docs/p0/04` line 351). That is true for the relay only: the redactor of the execution keeps the value until the last event and the evidence are written, because it still needs it.
- Allowed by: part D as a whole; it changes no rule. Waits for: D-Q2, D-Q3, and so for B and C. Now: no.

### D-N10. What the security-reviewer reads in the diff
- Owner: security-reviewer, a reading. Tier: critical. Files: none. The list is in section 6.
- Allowed by: decision 20. Waits for: each diff, and so for what its task waits for. Now: no diff; ADR-0034 with its note and 3.1 to 3.3 can be read today.

### D-C10. Measured in part G
- Owner: qa, with the real CLI. Tier: standard. securityReview: yes. Files: `docs/p0/spikes/` or the record of part G.
- Do: whether the CLI sends `Content-Length` (the stub of SP-02 saw it in all four recorded `POST` requests and saw no `Transfer-Encoding`, for `claude` 2.1.346; the real provider was not asked); whether the provider takes TLS 1.3 with HTTP/1.1; the paths after a first success; the values of `anthropic-beta`; how many `CONNECT` calls to the provider host are refused in one run, against the limit of 20; whether the CLI takes a placeholder of 64 hex characters; the names of answer headers that the relay dropped (names only, never values).
- The first two could be asked without a key, but only by a connection to the real provider, so they stay in part G.
- Allowed by: part G of `WB-011.md`; decision 20 (C10). Waits for: the gate and the answers of part G, all of parts B to E. Now: no.

### D-V1. Provider keys (held, not pulled forward)
- Covers: 11D-01, 11D-02, 11D-03, 11D-25; tests of 11D-06 and 11D-08. Owner: backend (server); tests by qa. Tier: critical. securityReview: yes.
- Files, final: backend: new `crates/wb-store/src/secrets.rs`, `wb-store/src/lib.rs`; new `crates/wb-server/src/{secrets,api/provider_keys}.rs`, `node_gateway/pki.rs`, `api/{mod,mounts,routes,dto,openapi}.rs`, `planned-routes.txt`, `openapi.json`, `agent_registry.rs`, `apps/web/src/api/schema.d.ts`. qa: new `crates/wb-acceptance/tests/r_provider_keys.rs`, `ci03_writers.rs`, `b_routes.rs`. architect: `change-procedure.md`, `freeze.json` (C5).
- No migration for what 11D-01 to 11D-03 need: the columns of `secret_ref` exist.
- Two points to settle before it starts, for the EM with the advisor:
  1. `docs/p0/08` §9 lets a reader see the last 4 characters. No column holds them, so `GET` would have to open the key. Recommended: leave them out; 11D-01 asks for metadata only.
  2. A key with a byte that is not visible ASCII cannot stand in a header, and the daemon refuses it (3.3). Recommended: 422 here too, with the code that 11D-03 uses.
- D-V1 and D-S2 share both `secrets.rs`, `pki.rs` and `ci03_writers.rs`. The first of the two makes the files, the second adds to them. Never together. D-V1 seals after 3.8.
- Allowed by: 11D-01, 11D-02, 11D-03, 11D-25. Waits for: H1, or a decision of the EM with the advisor that changes decision 15; no code of B, C or E. Now: no.

## 5. Criteria

| Criterion | Code | Test | State |
|---|---|---|---|
| 11D-01, 02, 03, 25 | D-V1 | D-V1 | held (decision 15) |
| 11D-06, 11D-08 | in `freeze` already | D-V1 | held (decision 15) |
| 11D-04, 11D-05 | D-S0, D-S2, D-S3 | D-Q3 | waits for B |
| 11D-07 | WB-012 12B-06 (D-S3, D-Q3) and 12B-07 (part E) | | pointer |
| 11D-09, 11D-10 | D-S4 | D-Q3 | waits for B |
| 11D-11 to 11D-16 | D-C6 | D-Q2 | waits for C6 |
| 11D-17 | D-C1, D-C3, D-N5 | D-Q2 | waits for C3 |
| 11D-18 | D-C5, D-C2, D-C7, D-N8 | D-Q2 | waits for B |
| 11D-19 | D-C7, D-C7b | D-Q2 | waits for C7 |
| 11D-20 | D-S5 | D-Q3 | waits for C |
| 11D-21, `container` | in `freeze` already; D-S4 | D-Q3 | waits for B |
| 11D-21, `process` | none | NOT RUN | open: 11-PM-2 |
| 11D-22 | part B | D-Q3 | waits for B |
| 11D-23, 11D-24, 11D-29 | D-C9, D-C6, D-C2 | D-Q2 | waits for ADR-0034 |
| 11D-26, 11D-27 | WB-012 12A-11, 12A-12 | | pointer |
| 11D-28 | D-C9, D-N9, D-C7 | D-Q2, D-N9 | waits for ADR-0034 |

Files that several tasks touch, and their order:

| File | Tasks in order |
|---|---|
| `wb-daemon/src/egress.rs` | D-C4, D-C1, D-C6, D-C3 with D-N5 |
| `wb-daemon/src/egress/credential.rs` | D-C6, D-C3 with D-N5 |
| `wb-daemon/src/relay_tls.rs` | D-C9, D-N9 |
| `wb-daemon/src/secret.rs` | D-C6, D-S0 |
| `wb-daemon/src/supervisor/attempt.rs` | D-C5 (two lines), D-C7 with D-N6 and D-N8 |
| `wb-daemon/src/supervisor/network.rs` | D-C1, D-C3 |
| `wb-daemon/src/supervisor/mod.rs` | D-S0, D-C7 |
| `wb-daemon/src/main.rs` | D-C9, D-C6 |
| `wb-worker/src/ipc.rs` | D-C5, D-N4 |
| `wb-store/src/{secrets,lib}.rs`, `wb-server/src/secrets.rs`, `node_gateway/pki.rs`, `ci03_writers.rs` | D-S2 and D-V1, never together |
| `wb-server/src/node_gateway/session.rs` | parts B and C, D-S3 |
| `Cargo.lock` | D-C2, D-C6, D-C7; the later one takes `main` first |
| `d_container.rs` | D-Q0, D-Q2 |
| `openapi.json`, `api/dto.rs` | 11B-T0, D-V1 |

## 6. Risks and gates

| Risk | Verifies |
|---|---|
| The key goes to another host | security-reviewer: D-C9, D-C6; 11D-11, 11D-14, 11D-23 |
| The agent gets the key to act for it on another path | security-reviewer: D-C6; 11D-13 |
| The key in a log, event, file, variable or argument | security-reviewer: D-C7, D-S3; 11D-17 to 11D-20; CI-10 |
| A test calls the real provider | the rule for `failpoints` builds in 3.2; security-reviewer, D-C9 |
| A run through the session starts without a relay by the branch for the feed | security-reviewer: D-C7 |
| More than 64 connections, or a connection that outlives `stop()` | code-reviewer: D-C4 |
| An accepted 12E criterion breaks | qa: `t12e01` to `t12e06`, `t12e22`, `t10c04` and `t10d05` green without a change |
| An old worker image runs without a credential | the version of D-C2; code-reviewer |
| The CLI is stopped by its own refused calls | D-C10 |

**The security-reviewer reads before the build:** ADR-0034 with its update note; 3.1, 3.2 and 3.3 here; 3.8 before D-S3; entry 12 of `change-procedure.md`.

**In the diff (D-N10):**
- the refused host wins over exact and wildcard entries, in any case of letters, for `CONNECT` and plain HTTP;
- no raw byte of the head is passed on, and each header is on the list;
- one request for each connection, and no byte behind `Content-Length` is passed on;
- the comparison of the placeholder, and the source of the random bytes;
- the real header is added after all checks, once, only on the TLS stream that passed the check, and `stopped` is read again right before;
- the key is overwritten on every exit after `FetchSecret`, also after an error;
- no log line and no event holds a text of the request;
- `stop()`: both listeners, the connection to the provider, the key;
- `Place::take` with two listeners: one atomic step, never more than 64 together;
- the redactor of the execution is overwritten at its end, after the last event and the evidence, and not before;
- the branch for the feed stands under `failpoints` only, and the seam only inside `Connector`;
- the order: roots, `FetchSecret`, redactor, relay, worker;
- 12E-01 to 12E-06 and 12E-22 are green without a change of their tests.

**Not possible on a developer's machine:** `sandbox-linux` and `sandbox-container` (every [L] and [K] criterion), so D-Q2 is proven only on the hosted jobs. D-S2, D-S3 and D-Q3 need the test cluster of Postgres. D-C5 has a planned red window of the freeze test for C1.

**Rollback.** `WB_API_KEY_RELAY_VERIFIED` off: no `api-key` run is dispatched. No table changes. The two fields of `IpcStart` are ignored when empty.

## 7. Open, and who answers

| Point | Who | Exact reply |
|---|---|---|
| Start of parts B and C, and so of part D | **PM** | "11-PM-1: (a)" |
| 11D-21 `process`; 12A-11; the path of part G | **PM** | "11-PM-2: (a)". Only (b) of that question lifts the refusal of `env` |
| Runs [L] and [K] of the new dispatch path | **PM** | "12-R-1: (a)" |
| New text of 10D-03, and WB-012 part D | **PM** | "12-PM-1: (a)" or "12-PM-1: (b)". It does not hold this part. It holds the lock of `filesystem.deny`; the only link is the order on `attempt.rs` |
| The gate, before a real key | **PM** | "12-PM-6: (a)" and "12-PM-7: (a)", with the other answers of the gate |
| A weaker 11D-15 or 11D-19, or a relay socket outside `run/` | **PM** | none is asked here; this split needs none of them |
| A new error code | **PM** | none is needed here (3.3 uses existing words) |
| C3, with what counts (3.5) | EM with the advisor | no decision recorded. Proposed: yes, as written |
| C6: table, query, `HEAD /api/hello` (3.1) | EM with the advisor | no decision recorded. Proposed: yes, as written |
| C7: the test joins the deltas (3.7) | EM with the advisor | no decision recorded. Proposed: yes, as written |
| Fixed list for `anthropic-beta` (D-N3) | EM with the advisor | no decision recorded. Proposed: no list in M4; answered again before the first run after part G on a repository that is not synthetic |
| D-V1 before parts B and C, and its two points | EM with the advisor | no decision recorded. Recommended: leave it where decision 15 has it |
| ADR-0034 | security-reviewer | its reading |
| `failpoints` builds: no relay without the seam, and the branch for the feed (3.2, 3.3) | security-reviewer, then EM | no decision recorded. Proposed: yes, as written |

11-PM-5 is answered: the advisor chose (a), so the rules of the relay are tested at M4 (decision 11).
