// The only place in apps/web/src that talks to the network (WB-005-tasks 2.4). Same origin, session
// cookie sent by the browser, never read by this code. Every failed answer becomes an ApiFailure.
import createClient, { type Middleware } from "openapi-fetch";
import type { paths } from "./schema";

/** Page size of every list request (5A-41: at most 200). */
export const PAGE_LIMIT = 50;

/** How long a confirmed write may take: its dialog cannot be closed while it runs. */
export const WRITE_TIMEOUT_MS = 30_000;

const LOGIN_PATH = "/api/v1/auth/login";

export interface ApiFailureInit {
  status: number;
  code?: string | null;
  field?: string | null;
  requestId?: string | null;
  retryAfter?: number | null;
}

export class ApiFailure extends Error {
  /** HTTP status; 0 when the request never got an answer (network error). */
  readonly status: number;
  /** `ErrorBody.code`; null when the body is not the error shape. */
  readonly code: string | null;
  /** `ErrorBody.field`. */
  readonly field: string | null;
  /** `X-Request-Id` header. */
  readonly requestId: string | null;
  /** `Retry-After` header in seconds (429). */
  readonly retryAfter: number | null;

  constructor(init: ApiFailureInit) {
    // Never the server message: it is not shown (messages.ts), and logs stay free of request data.
    super(init.code ?? `HTTP ${init.status}`);
    this.name = "ApiFailure";
    this.status = init.status;
    this.code = init.code ?? null;
    this.field = init.field ?? null;
    this.requestId = init.requestId ?? null;
    this.retryAfter = init.retryAfter ?? null;
  }
}

function nonEmptyString(v: unknown): string | null {
  return typeof v === "string" && v !== "" ? v : null;
}

/** Pure: builds the failure from the status, the headers and the parsed JSON body (or null). */
export function failureFromParts(status: number, headers: Headers, body: unknown): ApiFailure {
  const error =
    typeof body === "object" && body !== null && "error" in body
      ? (body as { error: unknown }).error
      : null;
  const fields =
    typeof error === "object" && error !== null ? (error as Record<string, unknown>) : {};
  const retryRaw = headers.get("Retry-After");
  return new ApiFailure({
    status,
    code: nonEmptyString(fields.code),
    field: nonEmptyString(fields.field),
    requestId: nonEmptyString(headers.get("X-Request-Id")),
    retryAfter: retryRaw !== null && /^\d{1,9}$/.test(retryRaw.trim()) ? Number(retryRaw) : null,
  });
}

let onUnauthorized: (() => void) | null = null;

// Session generation (review F-2). A request remembers the generation it started under; a 401
// that comes back after sign-in, sign-out or a sign-in in another tab belongs to the old session
// and must not clear the new user's cache or send them to the login page.
let generation = 0;
const startedUnder = new WeakMap<Request, number>();

export function sessionGeneration(): number {
  return generation;
}

/** session.ts calls this whenever the signed-in identity changes (sign-in, sign-out, other tab). */
export function startNewSessionGeneration(): void {
  generation += 1;
}

/** session.ts registers what happens on a 401 (clear the cache, go to the login page). */
export function setUnauthorizedHandler(handler: (() => void) | null): void {
  onUnauthorized = handler;
}

const failures: Middleware = {
  onRequest({ request }) {
    startedUnder.set(request, generation);
    return undefined;
  },
  async onResponse({ request, response, schemaPath }) {
    if (response.ok) return undefined;
    // The login's own 401 is a form error, not an ended session (5A-21, 5A-24).
    const isLogin = request.method === "POST" && schemaPath === LOGIN_PATH;
    if (response.status === 401 && !isLogin && startedUnder.get(request) === generation) {
      onUnauthorized?.();
    }
    let body: unknown = null;
    try {
      body = await response.clone().json();
    } catch {
      // Not JSON (a proxy page, an empty body): the failure carries no code.
    }
    throw failureFromParts(response.status, response.headers, body);
  },
  onError({ error }) {
    return error instanceof ApiFailure ? error : new ApiFailure({ status: 0 });
  },
};

export const api = createClient<paths>({ baseUrl: "", credentials: "same-origin" });
api.use(failures);

/** Awaits a call of `api` and returns its data; failures were already thrown as ApiFailure. */
export async function unwrap<T>(request: Promise<{ data?: T }>): Promise<T> {
  const { data } = await request;
  return data as T;
}
