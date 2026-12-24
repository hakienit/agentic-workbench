// E2E launcher (WB-005 tasks 2.7, T-W12 (a)): a database of its own, the admin, two real
// wb-server processes. It never runs cargo, never starts or stops the Postgres cluster, never
// touches port 5432, and never migrates the base database.
//
// Safety rules in this file:
// - Both database URLs must name 127.0.0.1 or localhost and the port of the throwaway cluster
//   (WB_PG_PORT, default 54329). A missing port (libpq would use 5432) and 5432 are refused.
// - A database is dropped only if its name is wb_e2e_<digits> and it is owned by the connecting
//   role. This run's database is dropped always; the leftover of another run only when that
//   run's process (the digits are a pid) is no longer alive.
// - Passwords reach psql, pg_dump and the servers through the environment or stdin, never argv.
// - globalTeardown is not run when globalSetup throws, so setup cleans up after itself.
// - WB-008 (tasks 2.1, 2.15): both servers get the node channel configuration, as the acceptance
//   harness gives it: a gateway URL and a gRPC address on a port of their own, one master key file
//   (the two servers share one database, so one CA, so one key), heartbeat 1000, lease 3, backoff
//   4000. The key file lies in a private temporary directory, outside `target/e2e`, so that the
//   seed scan of that directory can hold the key as a seed (line 2 of `seeds.txt`).
// - WB-008 E-02: nodes.spec.ts seeds `online` node rows that no daemon keeps alive, so both
//   servers (one database, two sweepers) get heartbeat 60000 and lease 10 instead: ten minutes.
import { spawn, spawnSync, type ChildProcess, type SpawnSyncReturns } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  chmodSync,
  closeSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  rmSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import http from "node:http";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("../../../", import.meta.url));
const OUT = path.join(ROOT, "target/e2e");
const WEB_DIR = path.join(ROOT, "apps/web/dist");
const BUILD_HINT =
  "cargo build -p wb-server --features failpoints --target-dir target/wb-acceptance";
const ADMIN_EMAIL = "admin@e2e.test";
const DB_NAME = /^wb_e2e_[0-9]+$/;
const STATE_KEY = Symbol.for("wb.e2e.launcher");

interface Pg {
  bin: string;
  base: URL;
  ownerUrl: URL;
  appUrl: URL;
}
interface State {
  pg: Pg;
  database: string;
  createdDatabase: boolean;
  /** Private directory of the master key file; removed at shutdown. */
  keyDir?: string;
  servers: { name: string; child: ChildProcess; exited: boolean }[];
}
type Holder = { [STATE_KEY]?: State };
const holder = globalThis as Holder;

function fail(message: string): never {
  throw new Error(`e2e globalSetup: ${message}`);
}

function need(name: string, hint = ""): string {
  const value = process.env[name];
  if (value === undefined || value === "") fail(`${name} is not set${hint}`);
  return value;
}

/** Parses one database URL and applies the host and port rules. */
function databaseUrl(name: string): URL {
  const raw = need(name);
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return fail(`${name} is not a URL`);
  }
  if (url.protocol !== "postgres:" && url.protocol !== "postgresql:") {
    fail(`${name} must be a postgres:// URL`);
  }
  if (url.hostname !== "127.0.0.1" && url.hostname !== "localhost") {
    fail(`${name} must name 127.0.0.1 or localhost`);
  }
  const wanted = process.env["WB_PG_PORT"] || "54329";
  if (url.port === "" || url.port === "5432") {
    fail(`${name} must name the port of the throwaway cluster (${wanted}), never 5432`);
  }
  if (url.port !== wanted) fail(`${name} must use port ${wanted} (WB_PG_PORT)`);
  return url;
}

function withDatabase(base: URL, database: string): URL {
  const url = new URL(base);
  url.pathname = `/${database}`;
  return url;
}

/** libpq variables for one URL: the password stays out of every command line. */
function pgEnv(url: URL, pg: { bin: string }): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {
    PATH: `${pg.bin}:${process.env["PATH"] ?? ""}`,
    PGHOST: url.hostname,
    PGPORT: url.port,
    PGUSER: decodeURIComponent(url.username),
    PGPASSWORD: decodeURIComponent(url.password),
    PGDATABASE: decodeURIComponent(url.pathname.slice(1)),
  };
  const sslmode = url.searchParams.get("sslmode");
  if (sslmode) env["PGSSLMODE"] = sslmode;
  return env;
}

function run(what: string, result: SpawnSyncReturns<string>): string {
  if (result.error || result.status !== 0) {
    const detail = (result.stderr || result.error?.message || "").trim().split("\n")[0] ?? "";
    fail(`${what} failed (exit ${String(result.status)}): ${detail}`);
  }
  return result.stdout;
}

function psql(pg: Pg, url: URL, sql: string): string {
  return run(
    "psql",
    spawnSync(path.join(pg.bin, "psql"), ["-X", "-q", "-At", "-v", "ON_ERROR_STOP=1"], {
      env: pgEnv(url, pg),
      input: sql,
      encoding: "utf8",
    }),
  );
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

function dropDatabase(pg: Pg, name: string): void {
  if (!DB_NAME.test(name)) fail(`refusing to drop a database named ${name}`);
  psql(pg, pg.ownerUrl, `DROP DATABASE IF EXISTS "${name}" WITH (FORCE);`);
}

/** Leftovers of earlier runs: our own name pattern, our own role, a process that is gone. */
function dropLeftovers(pg: Pg): void {
  const names = psql(
    pg,
    pg.ownerUrl,
    "SELECT datname FROM pg_database WHERE datname ~ '^wb_e2e_[0-9]+$' AND pg_get_userbyid(datdba) = current_user;",
  )
    .split("\n")
    .filter((name) => name !== "");
  for (const name of names) {
    const pid = Number(name.slice("wb_e2e_".length));
    // Our own name too: a stale database of an earlier process that had this pid.
    if (pid === process.pid || !alive(pid)) dropDatabase(pg, name);
  }
}

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const probe = net.createServer();
    probe.once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const address = probe.address();
      probe.close(() => {
        if (address !== null && typeof address === "object") resolve(address.port);
        else reject(new Error("no port"));
      });
    });
  });
}

/** `count` loopback ports that differ from each other. */
async function freePorts(count: number): Promise<number[]> {
  const ports: number[] = [];
  while (ports.length < count) {
    const port = await freePort();
    if (!ports.includes(port)) ports.push(port);
  }
  return ports;
}

function healthy(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const req = http.get({ host: "127.0.0.1", port, path: "/healthz", timeout: 2000 }, (res) => {
      res.resume();
      resolve(res.statusCode === 200);
    });
    req.once("error", () => resolve(false));
    req.once("timeout", () => {
      req.destroy();
      resolve(false);
    });
  });
}

function pause(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

interface ServerConfig {
  name: string;
  failLimit: string;
}

async function startServer(
  state: State,
  bin: string,
  config: ServerConfig,
  port: number,
  nodePort: number,
  masterKeyFile: string,
) {
  const dir = path.join(OUT, "logs", config.name);
  mkdirSync(dir, { recursive: true });
  const out = openSync(path.join(dir, "stdout.log"), "w", 0o600);
  const err = openSync(path.join(dir, "stderr.log"), "w", 0o600);
  const child = spawn(bin, ["serve"], {
    // Explicit environment: nothing of the runner's own (WB_E2E_*, WB_TEST_*) reaches a server.
    env: {
      PATH: process.env["PATH"] ?? "",
      WB_HTTP_ADDR: `127.0.0.1:${String(port)}`,
      WB_PUBLIC_URL: `http://127.0.0.1:${String(port)}`,
      WB_DATABASE_URL: state.pg.appUrl.href,
      WB_WEB_DIR: WEB_DIR,
      WB_LOG_FORMAT: "json",
      WB_LOGIN_FAIL_LIMIT: config.failLimit,
      WB_LOGIN_ADDR_PER_MINUTE: "1000000",
      WB_NODE_GATEWAY_URL: `https://127.0.0.1:${String(nodePort)}`,
      WB_GRPC_ADDR: `127.0.0.1:${String(nodePort)}`,
      WB_MASTER_KEY_FILE: masterKeyFile,
      WB_HEARTBEAT_MS: "60000",
      WB_LEASE_HEARTBEATS: "10",
      WB_RECONNECT_BACKOFF_MAX_MS: "4000",
    },
    stdio: ["ignore", out, err],
  });
  closeSync(out);
  closeSync(err);
  const entry = { name: config.name, child, exited: false };
  child.once("exit", () => {
    entry.exited = true;
  });
  state.servers.push(entry);
  const deadline = Date.now() + 30_000;
  while (!(await healthy(port))) {
    if (entry.exited) fail(`server ${config.name} exited at start; see ${dir}`);
    if (Date.now() > deadline)
      fail(`server ${config.name} did not answer /healthz in 30 s; see ${dir}`);
    await pause(100);
  }
}

function stopServers(state: State): Promise<void> {
  return Promise.all(
    state.servers.map(
      (entry) =>
        new Promise<void>((resolve) => {
          if (entry.exited) return resolve();
          entry.child.once("exit", () => resolve());
          entry.child.kill("SIGTERM");
          setTimeout(() => {
            if (!entry.exited) entry.child.kill("SIGKILL");
          }, 10_000).unref();
        }),
    ),
  ).then(() => undefined);
}

/**
 * Stops the servers, optionally dumps the data (for the seed scan), drops this run's database.
 * Safe to call twice and after a half-finished setup.
 */
export async function shutdown({ dump }: { dump: boolean }): Promise<void> {
  const state = holder[STATE_KEY];
  if (state === undefined) return;
  delete holder[STATE_KEY];
  await stopServers(state);
  if (state.keyDir !== undefined) rmSync(state.keyDir, { recursive: true, force: true });
  if (!state.createdDatabase) return;
  try {
    if (dump) {
      const file = path.join(OUT, "db.sql");
      const fd = openSync(file, "w", 0o600);
      chmodSync(file, 0o600);
      try {
        run(
          "pg_dump",
          spawnSync(path.join(state.pg.bin, "pg_dump"), ["--data-only", "--no-owner"], {
            env: pgEnv(withDatabase(state.pg.base, state.database), state.pg),
            stdio: ["ignore", fd, "pipe"],
            encoding: "utf8",
          }) as SpawnSyncReturns<string>,
        );
      } finally {
        closeSync(fd);
      }
    }
  } finally {
    dropDatabase(state.pg, state.database);
  }
}

export default async function globalSetup(): Promise<void> {
  const bin = need("WB_SERVER_BIN", `; build it with: ${BUILD_HINT}`);
  if (!existsSync(bin)) fail(`WB_SERVER_BIN does not exist: ${bin}; build it with: ${BUILD_HINT}`);
  const ownerBase = databaseUrl("WB_TEST_OWNER_DATABASE_URL");
  const appBase = databaseUrl("WB_TEST_APP_DATABASE_URL");
  if (ownerBase.host !== appBase.host) fail("the owner and app URLs must name the same server");
  if (!existsSync(path.join(WEB_DIR, "index.html"))) {
    fail(`${WEB_DIR}/index.html is missing; run: npm run build`);
  }
  const pgBin = process.env["WB_PG_BIN"] || "/opt/homebrew/opt/postgresql@17/bin";
  const database = `wb_e2e_${String(process.pid)}`;
  const pg: Pg = {
    bin: pgBin,
    base: ownerBase,
    ownerUrl: ownerBase,
    appUrl: withDatabase(appBase, database),
  };
  const state: State = { pg, database, createdDatabase: false, servers: [] };
  holder[STATE_KEY] = state;
  // Best effort when the runner dies without teardown: no orphan servers (the database is a
  // leftover that the next run drops, its pid being gone).
  process.once("exit", () => {
    for (const entry of state.servers) if (!entry.exited) entry.child.kill("SIGKILL");
  });

  try {
    rmSync(OUT, { recursive: true, force: true });
    mkdirSync(path.join(OUT, "logs"), { recursive: true });

    dropLeftovers(pg);
    psql(pg, pg.ownerUrl, `CREATE DATABASE "${database}" OWNER wb_owner;`);
    state.createdDatabase = true;
    const migrationUrl = withDatabase(ownerBase, database);
    run(
      "wb-server migrate",
      spawnSync(bin, ["migrate"], {
        env: { PATH: process.env["PATH"] ?? "", WB_MIGRATION_DATABASE_URL: migrationUrl.href },
        encoding: "utf8",
      }),
    );

    // 2.1: exactly 64 lower-case hex characters, mode 0600 (not writable by group or others).
    const masterKey = randomBytes(32).toString("hex");
    state.keyDir = mkdtempSync(path.join(tmpdir(), "wb-e2e-key-"));
    const masterKeyFile = path.join(state.keyDir, "master.key");
    writeFileSync(masterKeyFile, masterKey, { mode: 0o600 });
    chmodSync(masterKeyFile, 0o600);

    const password = randomBytes(24).toString("base64url");
    const seeds = path.join(OUT, "seeds.txt");
    const fd = openSync(seeds, "w", 0o600);
    chmodSync(seeds, 0o600);
    try {
      // Line 1 is the admin password (the scan test reads it); line 2 is the master key.
      writeSync(fd, `${password}\n${masterKey}\n`);
    } finally {
      closeSync(fd);
    }
    run(
      "wb-server admin create",
      spawnSync(bin, ["admin", "create", "--email", ADMIN_EMAIL, "--display-name", "E2E Admin"], {
        env: { PATH: process.env["PATH"] ?? "", WB_DATABASE_URL: pg.appUrl.href },
        input: `${password}\n`,
        encoding: "utf8",
      }),
    );

    const [mainPort, throttlePort, mainNodePort, throttleNodePort] = (await freePorts(4)) as [
      number,
      number,
      number,
      number,
    ];
    await startServer(
      state,
      bin,
      { name: "main", failLimit: "1000000" },
      mainPort,
      mainNodePort,
      masterKeyFile,
    );
    await startServer(
      state,
      bin,
      { name: "throttle", failLimit: "2" },
      throttlePort,
      throttleNodePort,
      masterKeyFile,
    );

    process.env["WB_E2E_URL"] = `http://127.0.0.1:${String(mainPort)}`;
    process.env["WB_E2E_THROTTLE_URL"] = `http://127.0.0.1:${String(throttlePort)}`;
    process.env["WB_E2E_ADMIN_EMAIL"] = ADMIN_EMAIL;
    process.env["WB_E2E_ADMIN_PASSWORD"] = password;
    process.env["WB_E2E_SEEDS"] = seeds;
    // For support/api.ts: node rows by SQL, a second admin, the real daemon (WB-008 E-02).
    // The URL holds a password, so it travels in the environment only.
    process.env["WB_E2E_DATABASE_URL"] = pg.appUrl.href;
    process.env["WB_E2E_PG_BIN"] = pg.bin;
    process.env["WB_E2E_DAEMON_BIN"] =
      process.env["WB_DAEMON_BIN"] || path.join(path.dirname(bin), "wb-daemon");
  } catch (error) {
    await shutdown({ dump: false }).catch(() => undefined);
    throw error;
  }
}
