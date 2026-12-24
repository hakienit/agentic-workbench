// API helper of the e2e specs (WB-005 tasks 2.7): creates users, organizations, workspaces,
// projects and memberships through the real API, so a test starts from its own data.
//
// Secrets: every password this file generates and every wb_session value it sees goes into the
// seeds file (WB_E2E_SEEDS), which the CI-10 scan (5A-64) reads. An error text never holds a
// request body, a cookie or a password: only the method, the path, the status and the code.
import { request, type APIRequestContext } from "@playwright/test";
import { spawnSync } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import { appendFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

export const ROLES = ["admin", "maintainer", "operator", "viewer"] as const;
export type Role = (typeof ROLES)[number];
export type Scope = "organizations" | "workspaces" | "projects";

export interface Credentials {
  email: string;
  password: string;
}
export interface ApiUser extends Credentials {
  id: string;
  displayName: string;
}
export interface Named {
  id: string;
  slug: string;
  name: string;
}

/** A per-call random suffix: slugs are unique per installation, and tests share one database. */
export function unique(): string {
  return randomBytes(5).toString("hex");
}

/** A fresh password (24 random bytes, base64url). Recorded as a seed by the caller. */
export function newPassword(): string {
  return randomBytes(24).toString("base64url");
}

export function requireEnv(name: string): string {
  const value = process.env[name];
  if (value === undefined || value === "") {
    throw new Error(
      `${name} is not set (the e2e globalSetup exports it; run through playwright test)`,
    );
  }
  return value;
}

/** Appends one secret to the seeds file; the scan of 5A-64 looks for it everywhere else. */
export function recordSeed(value: string): void {
  appendFileSync(requireEnv("WB_E2E_SEEDS"), `${value}\n`);
}

export function sessionCookieValue(setCookie: string[]): string | null {
  for (const line of setCookie) {
    const match = /^wb_session=([^;]*)/.exec(line);
    if (match?.[1]) return match[1];
  }
  return null;
}

export class Api {
  private constructor(
    private readonly http: APIRequestContext,
    private readonly cookie: string | null,
    readonly baseURL: string,
  ) {}

  /** A client with no session (login checks, 401 cases). */
  static async anonymous(baseURL: string = requireEnv("WB_E2E_URL")): Promise<Api> {
    return new Api(await Api.context(baseURL), null, baseURL);
  }

  /** Signs in through POST /api/v1/auth/login and keeps the session cookie (recorded as a seed). */
  static async signIn(
    credentials: Credentials,
    baseURL: string = requireEnv("WB_E2E_URL"),
  ): Promise<Api> {
    const http = await Api.context(baseURL);
    const response = await http.post("/api/v1/auth/login", { data: credentials });
    if (response.status() !== 200) {
      const status = response.status();
      await http.dispose();
      throw new Error(`POST /api/v1/auth/login: HTTP ${String(status)}`);
    }
    const value = sessionCookieValue(
      response
        .headersArray()
        .filter((h) => h.name.toLowerCase() === "set-cookie")
        .map((h) => h.value),
    );
    if (value === null) {
      await http.dispose();
      throw new Error("POST /api/v1/auth/login: no wb_session cookie in the answer");
    }
    recordSeed(value);
    return new Api(http, `wb_session=${value}`, baseURL);
  }

  /** The installation admin that globalSetup created. */
  static async admin(baseURL: string = requireEnv("WB_E2E_URL")): Promise<Api> {
    return Api.signIn(
      { email: requireEnv("WB_E2E_ADMIN_EMAIL"), password: requireEnv("WB_E2E_ADMIN_PASSWORD") },
      baseURL,
    );
  }

  private static async context(baseURL: string): Promise<APIRequestContext> {
    // The state-changing rules want an Origin equal to the public URL.
    return request.newContext({ baseURL, extraHTTPHeaders: { Origin: baseURL } });
  }

  dispose(): Promise<void> {
    return this.http.dispose();
  }

  /** One JSON call; a status outside `ok` throws a message with the status and code only. */
  async call<T>(
    method: "GET" | "POST" | "PUT" | "DELETE",
    path: string,
    data?: unknown,
    ok: number[] = [200, 201, 204],
  ): Promise<T> {
    const response = await this.http.fetch(path, {
      method,
      ...(data === undefined ? {} : { data }),
      ...(this.cookie === null ? {} : { headers: { Cookie: this.cookie } }),
    });
    const status = response.status();
    if (!ok.includes(status)) {
      let code = "?";
      try {
        const body = (await response.json()) as { error?: { code?: unknown } };
        if (typeof body.error?.code === "string") code = body.error.code;
      } catch {
        // not JSON: the status is all there is
      }
      throw new Error(`${method} ${path}: HTTP ${String(status)} ${code}`);
    }
    return (status === 204 ? undefined : await response.json()) as T;
  }

  /** POST /users as the admin. Password and display name are generated unless given. */
  async createUser(
    fields: { email?: string; displayName?: string; password?: string } = {},
  ): Promise<ApiUser> {
    const suffix = unique();
    const user: Credentials & { displayName: string } = {
      email: fields.email ?? `user-${suffix}@e2e.test`,
      displayName: fields.displayName ?? `E2E User ${suffix}`,
      password: fields.password ?? newPassword(),
    };
    recordSeed(user.password);
    const created = await this.call<{ id: string }>("POST", "/api/v1/users", user);
    return { ...user, id: created.id };
  }

  async createOrganization(fields: { slug?: string; name?: string } = {}): Promise<Named> {
    const suffix = unique();
    const body = { slug: fields.slug ?? `org-${suffix}`, name: fields.name ?? `Org ${suffix}` };
    return { ...body, ...(await this.call<{ id: string }>("POST", "/api/v1/organizations", body)) };
  }

  async createWorkspace(
    organizationId: string,
    fields: { slug?: string; name?: string } = {},
  ): Promise<Named> {
    const suffix = unique();
    const body = {
      slug: fields.slug ?? `ws-${suffix}`,
      name: fields.name ?? `Workspace ${suffix}`,
    };
    const path = `/api/v1/organizations/${organizationId}/workspaces`;
    return { ...body, ...(await this.call<{ id: string }>("POST", path, body)) };
  }

  async createProject(
    workspaceId: string,
    fields: { slug?: string; name?: string; description?: string; repoUrl?: string } = {},
  ): Promise<Named> {
    const suffix = unique();
    const body = {
      ...fields,
      slug: fields.slug ?? `proj-${suffix}`,
      name: fields.name ?? `Project ${suffix}`,
    };
    const path = `/api/v1/workspaces/${workspaceId}/projects`;
    return { ...body, ...(await this.call<{ id: string }>("POST", path, body)) };
  }

  /** PUT /{scope}/{id}/members/{userId}: adds the user or changes the role. */
  async setMember(scope: Scope, scopeId: string, userId: string, role: Role): Promise<void> {
    await this.call("PUT", `/api/v1/${scope}/${scopeId}/members/${userId}`, { role });
  }

  async removeMember(scope: Scope, scopeId: string, userId: string): Promise<void> {
    await this.call("DELETE", `/api/v1/${scope}/${scopeId}/members/${userId}`);
  }
}

// WB-008 E-02 -----------------------------------------------------------------------------------

export type NodeKind = "personal" | "shared";
export type NodeStatus = "pending" | "online" | "unreachable" | "disabled";

const literal = (value: string) => `'${value.replaceAll("'", "''")}'`;

/** One SQL script in the database of this run. The password goes in the environment, never argv. */
export function sql(statements: string): void {
  const url = new URL(requireEnv("WB_E2E_DATABASE_URL"));
  const result = spawnSync(
    path.join(requireEnv("WB_E2E_PG_BIN"), "psql"),
    ["-X", "-q", "-v", "ON_ERROR_STOP=1"],
    {
      env: {
        PGHOST: url.hostname,
        PGPORT: url.port,
        PGUSER: decodeURIComponent(url.username),
        PGPASSWORD: decodeURIComponent(url.password),
        PGDATABASE: url.pathname.slice(1),
        PGCLIENTENCODING: "UTF8",
      },
      input: statements,
      encoding: "utf8",
    },
  );
  if (result.status !== 0) {
    throw new Error(`psql failed: ${result.stderr?.split("\n")[0] ?? "did not start"}`);
  }
}

/**
 * Node rows in any status, with their `node` event stream (no route can make `unreachable`).
 * One row per name. A personal node needs `ownerUserId`. A `disabled` row without `disabledBy` is
 * one the system disabled (SEC-36); `enrolledSince` says it was registered again after that.
 * Returns the ids in the order of the names.
 */
export function seedNodes(fields: {
  organizationId: string;
  names: string[];
  kind?: NodeKind;
  status?: NodeStatus;
  ownerUserId?: string;
  disabledBy?: string;
  enrolledSince?: boolean;
  pubkeySha256?: string;
}): string[] {
  const { organizationId, names, kind = "shared", status = "pending", ownerUserId } = fields;
  if (kind === "personal" && ownerUserId === undefined) throw new Error("personal: no owner");
  const owner = kind === "personal" ? literal(ownerUserId ?? "") : "NULL";
  const by = fields.disabledBy === undefined ? "NULL" : literal(fields.disabledBy);
  const disabled = status === "disabled";
  const hash = literal(fields.pubkeySha256 ?? randomBytes(32).toString("hex"));
  const enrolled = fields.enrolledSince ? "now()" : "now() - interval '1 hour'";
  const at = (yes: boolean, when = "now()") => (yes ? when : "NULL");
  const ids = names.map(() => randomUUID());
  const statements = names.map((name, n) => {
    const id = literal(ids[n]!);
    return `
      INSERT INTO execution_node (id, organization_id, name, kind, owner_user_id, status,
        pubkey_sha256, enrolled_at, activated_at, last_heartbeat_at, disabled_at, disabled_by)
      VALUES (${id}, ${literal(organizationId)}, ${literal(name)}, ${literal(kind)}, ${owner},
        ${literal(status)}, ${hash}, ${enrolled}, ${at(status === "online" || status === "unreachable")},
        ${at(status === "online")}, ${at(disabled, "now() - interval '30 minutes'")}, ${by});
      INSERT INTO event_stream (stream_id, kind, organization_id, node_id)
      VALUES (${id}, 'node', ${literal(organizationId)}, ${id});`;
  });
  sql(`BEGIN;${statements.join("")}\nCOMMIT;`);
  return ids;
}

/** A second installation admin, by `wb-server admin create`: it belongs to no organization. */
export async function createAdminAccount(): Promise<ApiUser> {
  const suffix = unique();
  const user = {
    email: `admin-${suffix}@e2e.test`,
    displayName: `E2E Admin ${suffix}`,
    password: newPassword(),
  };
  recordSeed(user.password);
  const result = spawnSync(
    requireEnv("WB_SERVER_BIN"),
    ["admin", "create", "--email", user.email, "--display-name", user.displayName],
    {
      env: { WB_DATABASE_URL: requireEnv("WB_E2E_DATABASE_URL") },
      input: `${user.password}\n`,
      encoding: "utf8",
    },
  );
  if (result.status !== 0) throw new Error(`admin create: exit ${String(result.status)}`);
  const api = await Api.signIn({ email: user.email, password: user.password });
  const { id } = await api.call<{ id: string }>("GET", "/api/v1/me");
  await api.dispose();
  return { ...user, id };
}

/** Records an enrollment token, and its secret part, for the seed scan (8E-44). */
export function recordToken(token: string): void {
  recordSeed(token);
  recordSeed(token.split(".").at(-1) ?? "");
}

/** `POST /node-enrollments` by `api`; the token is recorded as a seed. */
export async function enrollmentToken(
  api: Api,
  body: { kind: NodeKind; organizationId: string; reenrollNodeId?: string },
): Promise<string> {
  const { token } = await api.call<{ token: string }>("POST", "/api/v1/node-enrollments", body);
  recordToken(token);
  return token;
}

/** A machine of the real `wb-daemon`: a data directory of its own, gone after `remove`. */
export function daemonMachine() {
  const root = mkdtempSync(path.join(tmpdir(), "wb-e2e-daemon-"));
  const run = (command: "enroll" | "status", input = ""): string => {
    const result = spawnSync(
      requireEnv("WB_E2E_DAEMON_BIN"),
      [command, "--data-dir", path.join(root, "data")],
      { env: { HOME: root }, cwd: root, input, encoding: "utf8", timeout: 60_000 },
    );
    if (result.status !== 0) {
      const why = (result.stderr ?? "").replaceAll(input.trim() || "\0", "[token]").trim();
      throw new Error(`wb-daemon ${command}: exit ${String(result.status)}: ${why}`);
    }
    return result.stdout;
  };
  const line = (out: string, key: string) => {
    const value = new RegExp(`^${key}: (\\S+)$`, "m").exec(out)?.[1];
    if (value === undefined) throw new Error(`wb-daemon status: no ${key}`);
    return value;
  };
  return {
    /** The token goes on stdin. */
    enroll: (token: string) => void run("enroll", `${token}\n`),
    status: () => {
      const out = run("status");
      return { nodeId: line(out, "node_id"), pubkeySha256: line(out, "pubkey_sha256") };
    },
    remove: () => rmSync(root, { recursive: true, force: true }),
  };
}

/** `wb-daemon enroll` on a machine that is removed at once. */
export function enrollDaemon(token: string): void {
  const machine = daemonMachine();
  try {
    machine.enroll(token);
  } finally {
    machine.remove();
  }
}
