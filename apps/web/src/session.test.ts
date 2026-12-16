// F-03 unit tests of the 401 path and sign-in/out (5A-24, 5A-27, 5A-28, 5A-30), with a stubbed
// fetch and no DOM. The browser proof is QA's (login.spec.ts).
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";

type SessionModule = typeof import("./session");
type ClientModule = typeof import("./api/client");
type Navigate = NonNullable<Parameters<SessionModule["registerNavigate"]>[0]>;

const me = {
  id: "1",
  email: "a@b.c",
  displayName: "Ann",
  isInstallationAdmin: false,
  status: "active",
};

const jsonResponse = (status: number, body: unknown, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json", ...headers },
  });

const unauthenticated = () =>
  jsonResponse(401, { error: { code: "auth.unauthenticated", message: "x" } });

describe("session", () => {
  let session: SessionModule;
  let client: ClientModule;
  let location: { pathname: string; search: string; origin: string };
  let navigate: Mock<Navigate>;
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(async () => {
    vi.resetModules();
    location = { pathname: "/organizations/o1", search: "?a=1", origin: "http://localhost" };
    vi.stubGlobal("window", { location });
    vi.stubGlobal("location", location);
    // openapi-fetch builds a Request from "/api/..."; Node needs an absolute URL, a browser does not.
    const NativeRequest = Request;
    vi.stubGlobal(
      "Request",
      class extends NativeRequest {
        constructor(input: RequestInfo | URL, init?: RequestInit) {
          super(
            typeof input === "string" && input.startsWith("/") ? `http://localhost${input}` : input,
            init,
          );
        }
      },
    );
    fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    client = await import("./api/client");
    session = await import("./session");
    navigate = vi.fn<Navigate>((to) => {
      location.pathname = to.split("?")[0] ?? "/";
    });
    session.registerNavigate(navigate);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("a 401 with a signed-in user clears the cache and opens the login page with ended state", async () => {
    session.queryClient.setQueryData(session.ME_KEY, me);
    session.queryClient.setQueryData(["workspaces", "o1"], { items: [{ name: "Secret" }] });
    fetchMock.mockResolvedValueOnce(unauthenticated());

    await expect(client.api.GET("/api/v1/organizations")).rejects.toMatchObject({ status: 401 });

    expect(session.queryClient.getQueryCache().getAll()).toHaveLength(0);
    expect(navigate).toHaveBeenCalledTimes(1);
    expect(navigate).toHaveBeenCalledWith("/login?next=%2Forganizations%2Fo1%3Fa%3D1", {
      replace: true,
      state: { ended: true },
    });
  });

  it("a 401 for a visitor (no user in the cache) has no ended state", async () => {
    fetchMock.mockResolvedValueOnce(unauthenticated());
    await expect(client.api.GET("/api/v1/me")).rejects.toBeInstanceOf(client.ApiFailure);
    expect(navigate).toHaveBeenCalledWith("/login?next=%2Forganizations%2Fo1%3Fa%3D1", {
      replace: true,
      state: undefined,
    });
  });

  it("parallel 401s navigate once and do not nest next", async () => {
    session.queryClient.setQueryData(session.ME_KEY, me);
    fetchMock.mockImplementation(() => Promise.resolve(unauthenticated()));
    await Promise.allSettled([
      client.api.GET("/api/v1/me"),
      client.api.GET("/api/v1/organizations"),
    ]);
    expect(navigate).toHaveBeenCalledTimes(1);
  });

  it("the login's own 401 is a failure and nothing else", async () => {
    session.queryClient.setQueryData(session.ME_KEY, me);
    fetchMock.mockResolvedValueOnce(unauthenticated());
    await expect(session.signIn("a@b.c", "wrong", null)).rejects.toMatchObject({
      status: 401,
      code: "auth.unauthenticated",
    });
    expect(navigate).not.toHaveBeenCalled();
    expect(session.queryClient.getQueryData(session.ME_KEY)).toEqual(me);
  });

  it("signIn clears the cache of the earlier user, stores /me and follows a safe next", async () => {
    session.queryClient.setQueryData(["organizations"], { items: [{ name: "OnlyForA" }] });
    fetchMock.mockResolvedValueOnce(jsonResponse(200, me));
    location.pathname = "/login";

    await session.signIn("a@b.c", "pw", "/projects/p1");

    const request = fetchMock.mock.calls[0]?.[0] as Request;
    expect(request.method).toBe("POST");
    expect(new URL(request.url).pathname).toBe("/api/v1/auth/login");
    expect(request.credentials).toBe("same-origin");
    expect(session.queryClient.getQueryData(["organizations"])).toBeUndefined();
    expect(session.queryClient.getQueryData(session.ME_KEY)).toEqual(me);
    expect(navigate).toHaveBeenCalledWith("/projects/p1", { replace: true, state: undefined });
  });

  it.each(["//evil.example", "https://evil.example/", "/\\evil.example", null])(
    "signIn goes to / for the next value %j",
    async (next) => {
      fetchMock.mockResolvedValueOnce(jsonResponse(200, me));
      location.pathname = "/login";
      await session.signIn("a@b.c", "pw", next);
      expect(navigate).toHaveBeenCalledWith("/", { replace: true, state: undefined });
    },
  );

  it.each([
    [200, "clean"],
    [204, "clean"],
    [299, "clean"],
    [401, "clean"],
    [0, "failed"],
    [199, "failed"],
    [300, "failed"],
    [400, "failed"],
    [403, "failed"],
    [404, "failed"],
    [408, "failed"],
    [429, "failed"],
    [500, "failed"],
    [503, "failed"],
  ] as const)("logoutOutcome(%i) is %s (M-2)", (status, expected) => {
    expect(session.logoutOutcome(status)).toBe(expected);
  });

  it("signOut on 204 clears the cache and goes to /login with no notice", async () => {
    session.queryClient.setQueryData(session.ME_KEY, me);
    session.queryClient.setQueryData(["organizations"], { items: [] });
    fetchMock.mockResolvedValueOnce(new Response(null, { status: 204 }));
    await session.signOut();
    expect(session.queryClient.getQueryCache().getAll()).toHaveLength(0);
    expect(navigate).toHaveBeenCalledTimes(1);
    expect(navigate).toHaveBeenCalledWith("/login", { replace: true, state: undefined });
  });

  it("signOut on a 401 is clean: no session is left on the server", async () => {
    fetchMock.mockResolvedValueOnce(unauthenticated());
    await session.signOut();
    expect(navigate).toHaveBeenCalledTimes(1);
    expect(navigate).toHaveBeenCalledWith("/login", { replace: true, state: undefined });
  });

  it.each([
    ["a 500", () => jsonResponse(500, { error: { code: "internal.error", message: "x" } })],
    ["a 403", () => jsonResponse(403, { error: { code: "auth.forbidden", message: "x" } })],
    ["a 429", () => jsonResponse(429, { error: { code: "rate.limited", message: "x" } })],
    ["a 502 page", () => new Response("<html>", { status: 502 })],
  ])(
    "signOut on %s clears the cache and goes to /login with the failure notice",
    async (_n, answer) => {
      session.queryClient.setQueryData(session.ME_KEY, me);
      session.queryClient.setQueryData(["organizations"], { items: [{ name: "Secret" }] });
      fetchMock.mockResolvedValueOnce(answer());
      await session.signOut();
      expect(session.queryClient.getQueryCache().getAll()).toHaveLength(0);
      expect(navigate).toHaveBeenCalledTimes(1);
      // Never in router state: history.state survives a reload.
      expect(navigate).toHaveBeenCalledWith("/login", { replace: true, state: undefined });
      expect(session.isSignOutFailed()).toBe(true);
    },
  );

  it("signOut on a network error or a timeout shows the failure notice", async () => {
    fetchMock.mockRejectedValueOnce(new TypeError("Failed to fetch"));
    await session.signOut();
    expect(navigate).toHaveBeenLastCalledWith("/login", { replace: true, state: undefined });
    expect(session.isSignOutFailed()).toBe(true);
    fetchMock.mockRejectedValueOnce(new DOMException("timed out", "TimeoutError"));
    await session.signOut();
    expect(navigate).toHaveBeenLastCalledWith("/login", { replace: true, state: undefined });
    expect(session.isSignOutFailed()).toBe(true);
  });

  it("the failure notice ends on a clean sign-out, a clean retry, a sign-in and a reload", async () => {
    const fail = () => fetchMock.mockResolvedValueOnce(new Response("x", { status: 500 }));
    fail();
    await session.signOut();
    expect(session.isSignOutFailed()).toBe(true);

    fetchMock.mockResolvedValueOnce(new Response(null, { status: 204 }));
    expect(await session.requestLogout()).toBe("clean");
    session.signOutRetryDone();
    expect(session.isSignOutFailed()).toBe(false);

    fail();
    await session.signOut();
    fetchMock.mockResolvedValueOnce(new Response(null, { status: 204 }));
    await session.signOut();
    expect(session.isSignOutFailed()).toBe(false);

    fail();
    await session.signOut();
    fetchMock.mockResolvedValueOnce(jsonResponse(200, me));
    await session.signIn("a@b.c", "pw", "/");
    expect(session.isSignOutFailed()).toBe(false);

    fail();
    await session.signOut();
    expect(session.isSignOutFailed()).toBe(true);
    vi.resetModules(); // a reload: a new page runs a new module
    expect((await import("./session")).isSignOutFailed()).toBe(false);
  });

  it("the notice is cleared once the login page is left, not while it stays", async () => {
    fetchMock.mockResolvedValueOnce(new Response("x", { status: 500 }));
    await session.signOut();
    vi.useFakeTimers();
    try {
      location.pathname = "/login";
      session.clearSignOutFailedWhenLoginLeft();
      vi.runAllTimers();
      expect(session.isSignOutFailed()).toBe(true);
      location.pathname = "/";
      session.clearSignOutFailedWhenLoginLeft();
      vi.runAllTimers();
      expect(session.isSignOutFailed()).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("a second Sign out while the first is running sends one request", async () => {
    fetchMock.mockResolvedValue(new Response(null, { status: 204 }));
    await Promise.all([session.signOut(), session.signOut()]);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("requestLogout reports the outcome and never navigates or clears the cache", async () => {
    session.queryClient.setQueryData(["marker"], 1);
    fetchMock.mockResolvedValueOnce(
      jsonResponse(500, { error: { code: "internal.error", message: "x" } }),
    );
    expect(await session.requestLogout()).toBe("failed");
    fetchMock.mockResolvedValueOnce(new Response(null, { status: 204 }));
    expect(await session.requestLogout()).toBe("clean");
    expect(navigate).not.toHaveBeenCalled();
    expect(session.queryClient.getQueryData(["marker"])).toBe(1);
  });

  it("a late 401 of a request started before sign-in does not touch the new session (F-2)", async () => {
    let answerOld: (r: Response) => void = () => {};
    fetchMock.mockImplementationOnce(() => new Promise<Response>((r) => (answerOld = r)));
    const old = client.api.GET("/api/v1/organizations").catch((e: unknown) => e);

    fetchMock.mockResolvedValueOnce(jsonResponse(200, me));
    location.pathname = "/login";
    await session.signIn("b@b.c", "pw", "/");
    location.pathname = "/";
    session.queryClient.setQueryData(["organizations"], { items: [{ name: "OnlyForB" }] });
    navigate.mockClear();

    answerOld(unauthenticated());
    expect(await old).toMatchObject({ status: 401 });

    expect(navigate).not.toHaveBeenCalled();
    expect(session.queryClient.getQueryData(session.ME_KEY)).toEqual(me);
    expect(session.queryClient.getQueryData(["organizations"])).toBeDefined();
  });

  it("a late 401 of a request started before sign-out does not clear later data", async () => {
    let answerOld: (r: Response) => void = () => {};
    fetchMock.mockImplementationOnce(() => new Promise<Response>((r) => (answerOld = r)));
    const old = client.api.GET("/api/v1/organizations").catch((e: unknown) => e);
    fetchMock.mockResolvedValueOnce(new Response(null, { status: 204 }));
    await session.signOut();
    session.queryClient.setQueryData(["marker"], 1);
    navigate.mockClear();
    answerOld(unauthenticated());
    await old;
    expect(navigate).not.toHaveBeenCalled();
    expect(session.queryClient.getQueryData(["marker"])).toBe(1);
  });

  it("a 401 of a request started in the current session still ends it", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, me));
    await session.signIn("a@b.c", "pw", "/");
    navigate.mockClear();
    fetchMock.mockResolvedValueOnce(unauthenticated());
    await expect(client.api.GET("/api/v1/organizations")).rejects.toMatchObject({ status: 401 });
    expect(navigate).toHaveBeenCalledTimes(1);
  });

  it("a network error becomes an ApiFailure with status 0", async () => {
    fetchMock.mockRejectedValueOnce(new TypeError("Failed to fetch"));
    await expect(client.api.GET("/api/v1/organizations")).rejects.toMatchObject({
      status: 0,
      code: null,
    });
  });

  it("carries code, field, request id and Retry-After of an error answer", async () => {
    fetchMock.mockResolvedValueOnce(
      jsonResponse(
        429,
        { error: { code: "rate.limited", message: "too many attempts" } },
        { "Retry-After": "9", "X-Request-Id": "req-1" },
      ),
    );
    await expect(client.api.GET("/api/v1/organizations")).rejects.toMatchObject({
      status: 429,
      code: "rate.limited",
      retryAfter: 9,
      requestId: "req-1",
    });
  });
});
