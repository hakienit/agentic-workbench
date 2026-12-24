# WB-009 tasks: daemon as a service, database time limits, break-glass

Spec: `docs/specs/WB-009.md` (approved 2026-12-24, all recommendations). Architect: 2026-12-24. Security review of the break-glass design: done 2026-12-24, its nine findings are in the text below. Status 2026-12-24: B-01, C-01 and C-02 are built, not accepted; 2.4, 2.5, 2.7 and 2.8 are aligned with the code. New ADR: 0028. No new dependency, no new crate, no HTTP route, no change of C1 to C6.

"Believed" marks a fact about systemd, launchd or a hosted runner that nobody checked here. The task that needs it proves it.

## 1. Order

| Step | Tasks | Notes |
|---|---|---|
| 1 | A-01, B-01, C-01 | No common file. C-01 lands together with step 1 of C-03 and C-04 (they still expect schema version 1) |
| 2 | A-02, B-02 | A-02 needs A-01. B-02 needs B-01 |
| 2 | C-02 | Needs B-01 (`Db::connect_owner`) and C-01 (the triggers) |
| 3 | A-03, rest of C-03, rest of C-04 | A-03 needs A-02, the rest needs C-02 |

Everything can run beside E1 and E2 of WB-008 (`apps/web` only). One cargo build at a time on the Mac, so "parallel" means writing, not building. Each part is accepted on its own.

## 2. Contracts

### 2.1 Part A: the daemon flag (T-1)

`wb-daemon run [--data-dir <path>] [--launchd]`. With `--launchd`, exit codes 3 and 4 become 0. The text on stderr does not change. Codes 0, 1 and 2 stay. Another command with `--launchd`, or the flag twice, is a usage error (2). No wrapper: it would have to pass signals on.

### 2.2 Part A: units (T-2, T-3)

New directory `deploy/service/`:

| File | Installed as | Content that matters |
|---|---|---|
| `wb-daemon.user.service` | `~/.config/systemd/user/wb-daemon.service` | `ExecStart=/usr/local/bin/wb-daemon run`, `WantedBy=default.target` |
| `wb-daemon.system.service` | `/etc/systemd/system/wb-daemon.service`, root, 0644 | `User=wb-daemon`, `Group=wb-daemon`, `ExecStart=/usr/local/bin/wb-daemon run --data-dir /var/lib/wb-daemon`, `WantedBy=multi-user.target` |
| `wb-daemon.plist` | `~/Library/LaunchAgents/wb-daemon.plist`, 0600 | label `wb-daemon`; `ProgramArguments` `/usr/local/bin/wb-daemon`, `run`, `--launchd`; `RunAtLoad` true; `KeepAlive` `{SuccessfulExit: false}`; `ThrottleInterval` 10; `Umask` 63 (0077); `StandardErrorPath` and `StandardOutPath` `@HOME@/Library/Logs/wb-daemon/wb-daemon.log` |
| `README.md` | not installed | the written steps |

- Both systemd units: `Type=exec`, `Restart=on-failure`, `RestartSec=10`, `RestartPreventExitStatus=3 4`, `UMask=0077`, and `StartLimitIntervalSec=0` in `[Unit]`: no start limit, because the 10 s delay already bounds the load, and a server that is away for an hour must not leave the node stopped.
- `@HOME@` is replaced with `sed` in the install step, because launchd expands neither `~` nor variables.
- The binary is `/usr/local/bin/wb-daemon`, owned by root, 0755, for all three.
- No sandbox or hardening directive (out of scope).

The written steps, in this order for each unit: install the binary; (system) create the user without a login shell, then `install -d -m 0700 -o wb-daemon -g wb-daemon /var/lib/wb-daemon`; `enroll` with the token by `--token-file` or stdin, for the system unit `sudo -u wb-daemon /usr/local/bin/wb-daemon enroll --data-dir /var/lib/wb-daemon` (a token file is 0600, owned by the user that enrolls, here `wb-daemon`, and is deleted after use); (macOS) `install -d -m 0700 ~/Library/Logs/wb-daemon`; copy the unit; start; check with `status`.

| | Start | Start again after exit 3 or 4 | Log |
|---|---|---|---|
| user | `systemctl --user enable --now wb-daemon` | `systemctl --user restart wb-daemon` | `journalctl --user -u wb-daemon` |
| system | `sudo systemctl enable --now wb-daemon` | `sudo systemctl restart wb-daemon` | `sudo journalctl -u wb-daemon` |
| macOS | `launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/wb-daemon.plist` | `launchctl kickstart gui/$(id -u)/wb-daemon` | the file above |

The steps also say: after `enroll --force`, always start the service again; `loginctl enable-linger` keeps a personal node running after logout and is off by default (PM-2); whoever sets `XDG_STATE_HOME` only in the shell must give `--data-dir` in the unit, else `enroll` and the service use two directories; the macOS log has no rotation; how to remove the service.

**9A-07, decided (PM, 2026-12-24, "Duyệt lần 38"; the spec is updated).** On macOS the delay is measured from start to start, because `ThrottleInterval` is believed to count from the last *start*. A daemon that ran for a minute and is killed may come back at once; a fast loop stays impossible. The test kills the daemon within 5 s of its start. Linux (9A-06) is unchanged.

### 2.3 Part A: jobs and guard

- `scripts/service-check.sh linux|macos` builds `wb-server` and `wb-daemon`, starts the throwaway cluster with `scripts/pg-test-cluster.sh`, installs the binary and the units by the commands of the README, and runs `cargo test -p wb-acceptance --test s_service -- --ignored --test-threads=1`. It removes nothing at the end: the runner is thrown away.
- **Guard, in the script and in the test, before anything else:** both `WB_SERVICE_TESTS=1` (set only in the two jobs) and `RUNNER_ENVIRONMENT=github-hosted`. Otherwise the script exits 1 and the test panics, with nothing installed. `scripts/check.sh` compiles the test and shows it as ignored.
- `ci.yml`: jobs `service-linux` (`ubuntu-24.04`, no container) and `service-macos` (`macos-26`), 60 minutes each. The setup steps are those of the existing jobs: pinned checkout, disk report, pinned toolchain, on macOS `brew install postgresql@17`. On Linux the preinstalled Postgres is used; the script fails when it is missing or older than 15. No secret, no `permissions`, no new action.
- `sudo` occurs only in `service-check.sh`, in the README and, after the guard, in `s_service.rs` (which runs the commands of the README).
- Believed, proved by the first run: a user manager is reachable after `loginctl enable-linger "$USER"` and `XDG_RUNTIME_DIR=/run/user/$(id -u)`; the `gui/<uid>` domain exists on a hosted Mac. If one fails, the task stops and reports it. The PM then decides; the test is not weakened quietly.

### 2.4 Part B: values and places (T-4)

All limits belong to the connections of `serve` and `admin create`, set in `Db::connect`. Not on the role: a role setting needs a migration, and it would also bind `psql` sessions.

| Limit | Value | Place |
|---|---|---|
| whole checkout | 10 s | `tokio::time::timeout` around `pool.get()` in `Db::client`; past it `StoreError::Unavailable("pool timeout")` |
| check of one connection | 5 s | pre-recycle hook, below |
| `statement_timeout` | 15 s | startup options |
| `idle_in_transaction_session_timeout` | 30 s | startup options |
| `tcp_user_timeout` | 15 s | `Config::tcp_user_timeout`, only when `get_tcp_user_timeout()` is `None` |
| one sweeper tick | 20 s | around `sweep` in `tick()`; use `gw.live.task_limit_ms`, which has this value and which tests can shorten |
| lock wait for one node in the sweeper | 2 s | `SET LOCAL lock_timeout` in the transaction of that node (`db::limit_lock_wait`) |

- **The URL wins.** Startup options become `-c statement_timeout=15000 -c idle_in_transaction_session_timeout=30000 <options of the URL>`. Postgres takes the last value of a name.
- **Warning at start.** `serve` reads `current_setting` of both names once after the connect. A value of 0 gives one `warn` line, `kind = db_limit_off`, with the name. `tcp_user_timeout=0` in a URL reads as "not set" in tokio-postgres 0.7.19, so it gets our 15 s and no warning is needed.
- **Silent database (9B-01, 9B-02).** Read from deadpool 0.13.1: `get()` drops a connection whose recycle step failed and tries the next one, so the limits add up today. Dropping the `get()` future gives permit and connection back, so the outer limit is safe. The hook replaces `RecyclingMethod::Verified` (then `Fast`):
  1. `silent_at` is a `Mutex<Option<Instant>>` shared with the hook.
  2. If the last good check of this connection (`metrics.recycled`, else `metrics.created`) is before `silent_at`, fail at once.
  3. Else run the empty query with a limit of 5 s. On expiry set `silent_at` to now and fail. On another error only fail.

  So the first silent connection costs 5 s, every other idle one nothing, and a new connection gets the rest of the 10 s. An expired check logs one `warn` line, `kind = db_check_silent`, in `wb-store`, because the pool drops the error of a hook.
- **Sweeper, one held row.** A node row that another session holds costs 2 s and one `node_sweep_failed` line; the tick goes on with the next node. Known ceiling: about 10 held rows use up the 20 s of a tick, and the rest waits for a later tick.
- **`Db::connect_owner(url)`**: same parsing and refusals, pool size 1, `-c statement_timeout=0 -c idle_in_transaction_session_timeout=30000` put *after* the options of the URL, so both values always hold. The idle limit stays on: a network lost between `append` and `COMMIT` must not hold the audit lock. Used by break-glass only. `migrate` keeps its own connection; C-01 adds `SET statement_timeout = 0` there (9B-06).
- **9B-08.** One helper, `api::state::log_lost_record`, runs the write of a refusal record. It logs one `tracing::error!(kind = "audit_failed", error, action)` line when the write fails, and also when the caller stops waiting before the write ends; then the error goes on as today. The line says "not confirmed written", because a `COMMIT` without an answer may have been stored. Users of the helper: `append_alone` of the API (guard, recheck of memberships, login) and `commit_refusal`, `record_refusal` and `note_refusal` of the node gateway. A cancelled statement (57014) already maps to 500.
- **Not through the helper, on purpose:** `event.quarantined`, `event.integrity` and `node.quarantine_flood` of the ingest. They are in the transaction of their batch. When the append fails, the whole batch rolls back, the session ends with `unavailable` (`node_session_refused`, cause `database`), the window slot is given back, and the daemon sends the batch again.
- Order of the limits: 15 s in Postgres is below 20 s in the server tasks and 30 s of a request, so for a single statement Postgres gives up first when it can hear us. A task that also waits for its connection (10 s) can reach its own 20 s limit first; that is safe, because the dropped transaction rolls back.
- Known effect: a burst that waits over 15 s for the audit lock gets 500 (spec, Risks).

T-5: `crates/wb-acceptance/tests/support/relay.rs` in front of the test cluster (`silence`, `restore`). `wb-store` includes the same file with `#[path]`; only the tokio dev features grow. Tests shorten the Postgres limits with `options=` in the URL. No failpoint.

### 2.5 Part C: command line

```
wb-server break-glass redact (--event <stream uuid>,<seq> | --audit <record uuid>)
    --reason <code> --ticket <ref> --operator <name> --confirm
wb-server break-glass search
```

- Each option once, in any order, with exactly one target. `--secret-ref` and `--artifact` of 08 §12a do not exist yet and are usage errors.
- Reason codes: `secret_leaked`, `secret_suspected`. The list is closed, in SQL and in Rust. A code for another purpose, such as personal data, widens what break-glass is for: it needs the PM and a migration.
- `--ticket`: `[A-Za-z0-9._/#-]`, 1 to 32 characters; the usage text says "never the secret", because the value is stored for ever. `--operator`: 1 to 100 characters; letters, digits, space and `. - _ @ '`, not only spaces. A value that looks like a key is a usage error: in either option `AKIA`, `ghp_`, `github_pat_`, or `sk-` at the start of a word (`task-12` is fine); in `--operator` also a word over 40 characters.
- `search` takes its value from a prompt without echo, asked once, or from one line of stdin. It shares the line reader of `admin create`: one `\n`, and one `\r` before it, are removed, nothing else is trimmed. 8 characters to 4096 bytes, valid UTF-8. A multi-line secret is searched by one of its lines.
- Exit codes: 0 done (also "nothing found"); 2 for a wrong command line, including a missing confirmation or an option value outside the lists above; 1 for everything refused or failed later. A bad search value is also 1, before any connection: it is never on the command line. No logging is installed; errors go to stderr.
- Environment: `WB_MIGRATION_DATABASE_URL` only. Refused with 1, for `redact` and for `search`: a missing variable, a schema that is not current (`schema_status`), a session whose role does not own `platform_event` and `audit_record`, one of the six triggers of 2.7 missing, disabled or calling another function.

### 2.6 Part C: tombstone, record and hashed bytes (T-6)

Tombstone, exactly these three keys (names of 08 §12a):

```json
{"redacted_by_break_glass": true, "at": "2026-12-24T10:20:30.123456Z", "reason": "secret_leaked"}
```

`at` is `now()` of the transaction in the form of ADR-0020. There is no hash of the removed content (PM-7 (a)).

The `data.break_glass` record: actor `system` without id; `organization_id` of the target; `target_type` `platform_event` with `target_id` `<stream>,<seq>`, or `audit_record` with the record id; outcome `success`; no `client_ip`. `details`: `{"reason", "ticket", "operator", "newContentSha256"}`.

`newContentSha256` is 64 lowercase hex characters, SHA-256 over:
- event: the canonical JSON (rule of ADR-0020) of the tombstone;
- audit record: `canonical_json(record)` **after** the redaction, all 13 keys with the tombstone as `details`. The old `hash` can no longer be checked, so without this the other 12 fields of the record would be unprotected from then on. No old content goes into it.

**Checker rule** (ADR-0028), the same in both checkers (`a_common::verify_chain`, `store_audit.rs`) and later in the job of the keyed chain. `chain_seq` and `prev_hash` are checked as today. A record whose `hash` does not match passes only if all of this holds:
1. its `details` is an exact tombstone;
2. exactly one record has action `data.break_glass`, target type `audit_record` and its id as target;
3. that record comes later, its outcome is `success`, and its own `hash` matches;
4. its `newContentSha256` matches the redacted record as stored now.

The reverse also holds: an audit record that a `data.break_glass` record names must be a tombstone, also when its own `hash` matches. Otherwise the check fails: somebody put the old content back.

### 2.7 Part C: migration `0002_break_glass_redaction.sql`

```sql
SET LOCAL lock_timeout = '10s';
LOCK TABLE execution_node, event_stream, platform_event, audit_record IN EXCLUSIVE MODE;

CREATE FUNCTION wb_is_tombstone(v jsonb) RETURNS boolean
LANGUAGE sql IMMUTABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT CASE WHEN jsonb_typeof(v) = 'object' THEN
    coalesce(v - ARRAY['redacted_by_break_glass', 'at', 'reason'] = '{}'::jsonb
      AND v -> 'redacted_by_break_glass' = 'true'::jsonb
      AND jsonb_typeof(v -> 'at') = 'string'
      AND v ->> 'at' ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{6}Z$'
      AND v ->> 'reason' IN ('secret_leaked', 'secret_suspected'), false)
  ELSE false END
$$;

-- The argument is the one column that may change.
CREATE FUNCTION wb_redaction_only() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  col text := TG_ARGV[0];
  o jsonb;
  n jsonb;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    o := to_jsonb(OLD);
    n := to_jsonb(NEW);
    IF current_setting('wb.break_glass', true) = 'on'
       AND pg_has_role(current_user, (SELECT relowner FROM pg_catalog.pg_class WHERE oid = TG_RELID), 'USAGE')
       AND o - col = n - col
       AND NOT public.wb_is_tombstone(o -> col)
       AND public.wb_is_tombstone(n -> col)
       AND o ->> 'disposition' IS DISTINCT FROM 'quarantined'
       AND o ->> 'action' IS DISTINCT FROM 'data.break_glass' THEN
      RETURN NEW;
    END IF;
  END IF;
  RAISE EXCEPTION '% on % is not allowed: the table is append-only', TG_OP, TG_TABLE_NAME
    USING ERRCODE = '23001';
END
$$;

CREATE OR REPLACE TRIGGER platform_event_immutable BEFORE UPDATE OR DELETE ON platform_event
    FOR EACH ROW EXECUTE FUNCTION wb_redaction_only('payload');
CREATE OR REPLACE TRIGGER audit_record_immutable BEFORE UPDATE OR DELETE ON audit_record
    FOR EACH ROW EXECUTE FUNCTION wb_redaction_only('details');

CREATE INDEX event_stream_node_created_idx ON event_stream (node_id, created_at);
CREATE INDEX execution_node_last_boot_idx ON execution_node (last_boot_id);
REVOKE UPDATE, DELETE ON pki_ca FROM wb_app;
```

- **All table locks first**, in the order in which the transactions of `serve` first lock these tables. Without this the statements below lock in another order and can deadlock with a running `serve`. EXCLUSIVE, although they need less: `serve` starts with row locks (table mode ROW SHARE), and the ingest writes an event before its stream. Only EXCLUSIVE stops such a transaction at its first lock. Reads go on. `lock_timeout` applies to each table, so the wait for the four can add up to about 40 s. Past the limit the migration fails with 55P03 and applies nothing; run it again. The lock is a safety net: the upgrade order below stays.
- Not `SECURITY DEFINER`: `current_user` must be the caller. A test checks that no function in `public` is. `pg_temp` stands last in the `search_path`, because Postgres searches it first when it is not named; a temporary table could then hide `pg_class`. A NULL in the condition falls through to the refusal. `CREATE OR REPLACE TRIGGER` leaves no moment without a trigger. The error text is that of `wb_forbid_mutation`.
- No `\d` in the pattern: it can also match digits outside ASCII.
- Unchanged: the `TRUNCATE` triggers, both triggers of `execution_policy_snapshot`, every grant on `platform_event` and `audit_record`.
- On `pki_ca`, `wb_app` keeps SELECT and INSERT only.
- A closing `DO` block fails the migration unless all of this holds (six triggers in total):
  - both row triggers exist, are enabled and call `wb_redaction_only`;
  - the `TRUNCATE` triggers of `platform_event` and `audit_record` and both triggers of `execution_policy_snapshot` exist, are enabled and call `wb_forbid_mutation` (enabled is `tgenabled` `O` or `A`);
  - `wb_app` is a member of no role: the check of 0001 on `pg_auth_members`, repeated, because the owner test of the trigger rests on it;
  - `wb_app` has neither UPDATE nor DELETE on `platform_event`, `audit_record` and `pki_ca` (columns included).
- **The older "next migration" items go in here.** Risk is low: the application only inserts into `pki_ca`, every UPDATE on it in tests runs as the owner, and both tables of the indexes are small. The columns already exist. If one of the three causes trouble in review, take it out; nothing in part C needs it.
- `migrate.rs`: `embedded()` lists version 2, and `SET statement_timeout = 0` runs after the connect. Upgrade order as today: stop `serve`, migrate, start.
- **C6 is frozen and stays so.** C6 is the file `0001_baseline.sql` only. A new file with a higher number is the way `change-procedure.md` prescribes; no hash changes. Recorded there as entry 5; the security-reviewer reads it, because it touches triggers and grants. If WB-010 needs a migration, it takes 0003.

### 2.8 Part C: transaction and search

`wb_store::break_glass`: `get_refusal` (schema, role and the six triggers; before both commands), `set_event_tombstone`, `set_audit_tombstone`, `get_redaction_record`, `list_event_page`, `list_audit_page`. The names satisfy the CI-03 prefixes. `crates/wb-server/src/break_glass.rs` is the only allowed caller and names the full path.

One redaction, one transaction:
1. `BEGIN`; `SET LOCAL wb.break_glass = 'on'`; `SET LOCAL lock_timeout = '30s'`.
2. `SELECT organization_id, public.wb_is_tombstone(<column>), <disposition or action> ... FOR UPDATE`. The old content is not selected. Unknown, already redacted, quarantined, `data.break_glass`: refuse with a fixed text.
3. `UPDATE` the one column. An audit record is then read again with `list_audit` in the same transaction, for the hash: the same row mapping as the checkers, so no second one that could differ.
4. `audit::append`, last; it holds the audit lock until the commit. Its failure rolls everything back (9C-04).
5. `COMMIT`, then print. Two failures here, both exit 1:
   - The commit gives an error: the text says that the redaction may be stored. Run the same command again; "redacted already" means that it was, and that run also prints the `chain_seq` and `hash` of the record. The error text names both.
   - stdout cannot be written after the commit: stderr says "committed" and gets the full report, with `chain_seq` and `hash`.

A run on a target that is redacted already exits 1 and prints on stderr `record of that redaction: chain_seq <n> hash <hex>`, or `no data.break_glass record names this target`. Every error of the redaction before its commit ends with `nothing was changed`.

Lock order as everywhere: rows first, audit lock last. No deadlock with `serve`: it never updates these rows and takes the audit lock last too.

Printed after success: the target, `chain_seq` and `hash` (hex) of the new record with the advice to keep them outside the database, "rotate the secret now", and the list "What break-glass ... cannot" of the spec in short form.

Search: pages of 500 by key, `(stream_id, seq) > ($1, $2)` and `chain_seq > $1`, plain `SELECT` only. The process walks every string and key of `payload` and `details` and looks for:
- the value;
- its JSON-escaped form, escaped once and twice, for JSON that is stored inside a string;
- its URL-encoded form, everything but `A-Z a-z 0-9 - . _ ~` encoded, with upper-case and with lower-case hex;
- its base64 core at the three offsets (skip 0, 1 or 2 leading bytes, encode the whole groups of 3 that remain, no padding), standard and URL-safe alphabet.

JSON numbers are compared too, by their text and with the plain value only. The pages therefore select `<column>::text`, and the numbers are read from that text outside its strings: `serde_json` turns a number above 64 bits into a float and loses digits. Do not turn on `arbitrary_precision`; it would change every crate of the build. Unit test: a secret of 30 digits stored as a number is found.

One line per place, `event <stream>,<seq>` or `audit <id>`, usable as the argument of `redact`. Then always a line `N found.` with the limits: a secret split over several events is not found, and the other places of the spec were not searched. A second line follows: "The value is compared exactly, with case and spaces. Found forms: plain, JSON-escaped, URL-encoded, base64 without line breaks. Other encodings and cut texts can be missed. Rows stored while the search ran can be missing: run it again. 0 found is no proof." The search is not audited: it changes nothing, and whoever holds the owner URL can read the tables anyway.

The search is no snapshot: each page is a statement of its own, so rows written while it runs can be missed. Rotate the secret first, then search, and search again after the last redaction. `deploy/README.md` says this too, and what to do after an uncertain commit (step 5).

### 2.9 T-7 and T-8

- T-7: no other audit column holds text typed by a caller. `action` and `target_type` are fixed names, `target_id` holds ids made by the server, `correlation_id` is made by the server (all writers read, 2026-12-24). Typed text is in `details` only.
- T-8: in the entrypoint the branch `migrate)` becomes `migrate | break-glass)`. The owner password stays mounted in `wb-migrate` and `postgres` only.

```
docker compose run --rm --no-deps wb-migrate break-glass redact --event <stream>,<seq> --reason secret_leaked --ticket <ref> --operator <name> --confirm
docker compose run --rm --no-deps wb-migrate break-glass search
```

For the search value use the prompt, or a 0600 file with `run -T ... < file`, deleted after use. Never `echo <secret> |`: it stays in the shell history. Outside compose never type the owner URL on a command line. The container is new and is removed; `serve` keeps running and never sees the owner URL.

## 3. Tasks

**A-01 Flag `--launchd`**
- Owner: backend-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-daemon/src/main.rs`.
- Do 2.1 with unit tests of `parse` and of the exit codes 0 to 4 with and without the flag.
- Covers: 9A-05, 9A-09 (product side).

**A-02 Units, steps, script, jobs**
- Owner: devops-engineer. Tier: standard. securityReview: true (CI, `sudo`, service user).
- Files: `deploy/service/*` (new), `scripts/service-check.sh` (new), `.github/workflows/ci.yml`, `scripts/pipeline-check.sh`.
- Do 2.2 and 2.3. `pipeline-check.sh`: each new job calls only `scripts/service-check.sh <os>`, and `WB_SERVICE_TESTS` occurs in no other job. Static checks of the unit files (9A-10) may live here too.
- Gates: `check-extra.sh workflow-lint`, `pipeline-check.sh static`. `plutil -lint` on the Mac only reads the file and is allowed.
- Covers: 9A-01 to 9A-10 (product side).

**A-03 Service tests**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/s_service.rs` (new).
- Real server and throwaway cluster on the runner. Exit 3: disable the node. Exit 4: `enroll --force`. Kill: `SIGKILL`. Exit 1: an `enroll` that waits at its prompt holds the data directory, so `run` exits 1 at once; end the `enroll` and the next start must hold. "No new process" is watched for 30 s. All tests `#[ignore]` and guarded.
- Covers: 9A-01 to 9A-10. Proved only in the hosted jobs.

**B-01 Limits**
- Owner: backend-engineer. Tier: critical. securityReview: false.
- Files: `crates/wb-store/src/db.rs`, `crates/wb-store/Cargo.toml` (dev features only), `crates/wb-store/tests/store_limits.rs` (new), `crates/wb-server/src/node_gateway/sweeper.rs`, `crates/wb-server/src/api/serve.rs`, `crates/wb-server/src/api/state.rs`, `crates/wb-server/src/node_gateway/mod.rs` (the helper of 9B-08).
- Do 2.4. Tests in `store_limits.rs`: 9B-01 with 16 idle connections (answer between 9 and 12 s), 9B-02, URL wins, `connect_owner` reads `statement_timeout` 0 and the idle limit 30 s although the URL sets other values, 9B-07 on the built `Config`.
- Covers: 9B-01, 02, 06 (break-glass half), 07; product side of 03, 04, 05, 08.

**B-02 Acceptance tests of part B**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/o_limits.rs` (new).
- 9B-03: the owner holds a row lock, `pg_stat_activity` shows the statement gone. 9B-04: four sessions of `node_client.rs`, no row after the release. 9B-05: relay before Postgres, `silence` for more than 20 s, `restore`. 9B-08: the owner holds the audit lock; one state change, one refused write. One case for `db_limit_off`.
- Covers: 9B-03, 04, 05, 08.

**C-01 Migration 0002**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-store/migrations/0002_break_glass_redaction.sql` (new), `crates/wb-store/src/migrate.rs`, `crates/wb-store/tests/migration.rs`, `crates/wb-store/tests/store_auth.rs`, `crates/wb-store/src/events.rs` (only the two comments that wait for these indexes).
- Do 2.7. Tests that need an unknown future version use 9999, so the next migration does not break them.
- New cases, for both tables unless one is named. "Refused" is SQLSTATE 23001.
  - 9C-07 twice: with the grants as they are, and in a throwaway database where the owner granted UPDATE on both tables to `wb_app`. There, with `wb.break_glass = 'on'` and an exact tombstone, the trigger itself must refuse with 23001.
  - Every case of 9C-08. The variable unset, empty and `true`: refused.
  - A valid tombstone together with a change of each other column in turn: refused.
  - New value SQL NULL, JSON `null`, an array, a scalar, a tombstone with an extra key, a missing key, a wrong type, another reason: refused.
  - As owner with the variable on: DELETE, TRUNCATE, `TRUNCATE event_stream CASCADE`, any change of a policy snapshot: refused. `INSERT ... ON CONFLICT DO UPDATE` that is not an exact redaction: refused. With an exact one it is the same UPDATE and passes.
  - The closing block: the migration fails when one of the named triggers is disabled or missing, or `wb_app` is a member of a role.
  - After the revoke, `wb_app` still creates and reads the CA (`wb_store::nodes`); the existing start tests of `serve` stay green.
  - Upgrade of a database at version 1 with rows. `migrate` waits longer than a `statement_timeout` given in the URL.
- Covers: 9C-07, 9C-08, 9B-06 (`migrate` half).

**C-02 The command**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-store/src/break_glass.rs` (new), `crates/wb-store/src/lib.rs`, `crates/wb-store/src/audit.rs` (visibility of helpers only), `crates/wb-store/tests/store_audit.rs`, `crates/wb-server/src/break_glass.rs` (new), `crates/wb-server/src/main.rs`.
- Do 2.5, 2.6, 2.8. The searched value is held in the existing `Secret` type and is in no error text.
- Covers: 9C-01 to 9C-06, 9C-10 to 9C-13.

**C-03 Container and compose**
- Owner: devops-engineer. Tier: standard. securityReview: true (owner password).
- Files: `deploy/wb-entrypoint.sh`, `scripts/stack-check.sh`, `deploy/README.md`.
- Step 1, with C-01: 4B-21 expects version 2. Step 2, after C-02: 2.9 with its rules for the search value and the owner URL, the two commands, "rotate first" and "search again after the last redaction" (2.8) in the README, one stack check that `break-glass search` runs in the one-off container and that `serve` still has no owner secret (4B-23).
- `scripts/pipeline-check.sh` belongs to A-02. If its entrypoint check needs a change, A-02 makes it.

**C-04 Acceptance tests of part C**
- Owner: qa-engineer. Tier: critical. securityReview: false.
- Files: `crates/wb-acceptance/tests/o_break_glass.rs` (new), `a_startup.rs`, `a_common/mod.rs`, `ci03_writers.rs` (all under `crates/wb-acceptance/tests/`).
- Step 1, with C-01: `a_startup.rs` expects versions 1 and 2 and uses 9999 as the future one. Step 2, with C-02: the module `break_glass` in `WRITER_MODULES` and `may_write` (architect agrees to this rule change), the checker rule of 2.6, the tests.
- 9C-04 uses `WB_FAILPOINTS=store.audit_fail`. 9C-09 replays through `node_client.rs`, twice: after the redaction, and while the redaction waits for the audit lock (the owner holds it). In the second case, after the release, the redaction succeeds, the replay is answered as a duplicate, and the one row holds the tombstone. 9C-05 also has the case of a named record that is no tombstone but matches its own `hash`: the check fails. 9C-10 looks for the seed in stdout, stderr and in the bytes the command sent to Postgres, recorded by a small proxy in the test file (no TLS there); `relay.rs` stays as it is.
- Covers: 9C-01 to 9C-13.

## 4. Criteria

| Criterion | Product | Test |
|---|---|---|
| 9A-01 to 9A-10 | A-01, A-02 | A-03 `s_service.rs`, hosted only |
| 9B-01, 02, 07 | B-01 | B-01 `store_limits.rs` |
| 9B-03, 04, 05, 08 | B-01 | B-02 `o_limits.rs` |
| 9B-06 | B-01, C-01 | `store_limits.rs`, `migration.rs` |
| 9C-07, 08 | C-01 | C-01 `migration.rs` |
| 9C-01 to 06, 09 to 13 | C-02 | C-04 `o_break_glass.rs`; 9C-05 also `store_audit.rs` |

31 criteria. If part B is accepted before C-01 is merged, the `migrate` half of 9B-06 moves to the acceptance of part C.

## 5. Risks and who verifies

| Risk | Who |
|---|---|
| The trigger lets something else through: other column, second change, `wb_app`, `SET ROLE`, NULL logic | security-reviewer, C-01 before merge |
| The old content or the searched value leaks into output, an error, an argument or a statement | security-reviewer, C-02, 9C-10 |
| The checker rule accepts a forged record. The unkeyed chain cannot stop the database owner (ADR-0020) | security-reviewer, ADR-0028, 9C-05 |
| A service test runs on a person's machine | security-reviewer, code-reviewer: the guard is the first statement in script and test |
| A 15 s limit breaks work that is slow today | code-reviewer: look for long statements of `serve`; full suite |
| The hook throws away healthy connections, or hands out one with an unanswered query | code-reviewer, 9B-01, 9B-02, the existing test in `store_audit.rs` |
| The owner password reaches `serve` | security-reviewer, C-03, 4B-23 |
| Written steps and script drift apart | code-reviewer compares both in A-02 |

## 6. Gates

`scripts/check.sh` for A-01, A-03, B and C; `check-extra.sh workflow-lint` and `pipeline-check.sh static` for A-02 and C-03; `stack-check.sh` in Colima for C-03. Not possible locally: everything of `s_service.rs`. It needs a hosted run, so part A cannot be accepted before its branch is pushed, and a push needs the approval that `CLAUDE.md` asks for. Never proven: start after a reboot (PM-6 (a)), the effect of `tcp_user_timeout`.

## 7. Decisions

| Id | Decision |
|---|---|
| T-1 | flag `--launchd` on `run` (2.1) |
| T-2 | delay 10 s, no start limit, places in 2.2 |
| T-3 | `--data-dir /var/lib/wb-daemon` in the unit and at `enroll` |
| T-4 | values and places in 2.4, per connection, the URL wins |
| T-5 | the existing relay |
| T-6 | 2.5 to 2.8, ADR-0028 |
| T-7 | no other column |
| T-8 | one-off `wb-migrate` container |

Rollback: A removes files; B is one commit; C needs a new migration that puts `wb_forbid_mutation` back on both triggers. Rows that were redacted stay redacted.

## 8. Records

- C1 to C6: no change. `change-procedure.md` entry 5 records migration 0002.
- Changed with this design: ADR-0028 (new) and a note in ADR-0020; 01 §9.1 and §9.2; 06 §11; 07 §7; 08 §12, §12a and §16; 09 §6; `WB-008-tasks.md` section 8.
- Stays open from that section: the hosted-use items that are not database limits (session budget behind one address, busy places, size of the budget map).
- Decision of the EM, 2026-12-24 (B-01): `tracing` is a normal dependency of `wb-store`, not only for tests. The pool drops the errors of its checks without a line, so the store itself logs `db_check_silent`. The crate was already in the workspace.
- Follow-up, not in this ticket (security review of C-01, 2026-12-24, low): `serve` checks at start that the six append-only triggers exist and are enabled. The break-glass command checks it before each redaction and each search; a trigger disabled by hand or by a restore that stopped halfway is unnoticed until then.
- For the M4 ticket: blob redaction before any evidence is stored (PM-3 (a)); every reader of `payload` accepts a tombstone.
