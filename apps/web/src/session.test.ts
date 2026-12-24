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

/** Like the real one: a post reaches the other channels of the same name, never the poster. */
class FakeChannel {
  static all: FakeChannel[] = [];
  onmessage: ((event: { data: unknown }) => void) | null = null;
  closed = false;
  constructor(readonly name: string) {
    FakeChannel.all.push(this);
  }
  postMessage(data: unknown) {
    for (const ch of FakeChannel.all) {
      if (ch !== this && !ch.closed && ch.name === this.name) ch.onmessage?.({ data });
    }
  }
  close() {
    this.closed = true;
  }
}

describe("session", () => {
  let session: SessionModule;
  let client: ClientModule;
  let location: { pathname: string; search: string; origin: string; reload: Mock<() => void> };
  let windowListeners: Map<string, (event: unknown) => void>;
  let navigate: Mock<Navigate>;
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(async () => {
    vi.resetModules();
    location = {
      pathname: "/organizations/o1",
      search: "?a=1",
      origin: "http://localhost",
      reload: vi.fn<() => void>(),
    };
    windowListeners = new Map();
    vi.stubGlobal("window", {
      location,
      addEventListener: (type: string, listener: (event: unknown) => void) =>
        windowListeners.set(type, listener),
    });
    FakeChannel.all = [];
    vi.stubGlobal("BroadcastChannel", FakeChannel);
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

  it("a network reconnect refetches nothing, so it keeps no idle session alive (8E-11)", () => {
    expect(session.queryClient.getDefaultOptions().queries?.refetchOnReconnect).toBe(false);
  });

  describe("other tabs (M-1, L-4)", () => {
    /** The "other tab": a second channel of the same name, which only posts. */
    const otherTab = () => new FakeChannel("wb-session");
    const tabMessage = (type: string) => otherTab().postMessage({ type });

    it("signed-in elsewhere: clears the cache and reloads the CURRENT page for the guard (no login form)", () => {
      const stop = session.listenForSessionChanges();
      session.queryClient.setQueryData(session.ME_KEY, me);
      session.queryClient.setQueryData(["organizations"], { items: [{ name: "OldUser" }] });
      tabMessage("signed-in");
      expect(session.queryClient.getQueryCache().getAll()).toHaveLength(0);
      expect(navigate).toHaveBeenCalledTimes(1);
      expect(navigate).toHaveBeenCalledWith("/organizations/o1?a=1", {
        replace: true,
        state: undefined,
      });
      stop();
    });

    it("signed-in elsewhere: the mounted guard drops the old user and asks /me again", async () => {
      const { QueryObserver } = await import("@tanstack/react-query");
      const stop = session.listenForSessionChanges();
      session.queryClient.setQueryData(session.ME_KEY, me);
      // What the session guard is (useMe): a mounted reader of ME_KEY.
      const guard = new QueryObserver(session.queryClient, {
        queryKey: session.ME_KEY,
        queryFn: () => client.unwrap(client.api.GET("/api/v1/me")),
        staleTime: 300_000,
      });
      const seen: (string | undefined)[] = [];
      const unsubscribe = guard.subscribe((r) => seen.push(r.data?.displayName));
      fetchMock.mockResolvedValueOnce(jsonResponse(200, { ...me, id: "2", displayName: "Bob" }));
      tabMessage("signed-in");
      await vi.waitFor(() => expect(guard.getCurrentResult().data?.displayName).toBe("Bob"));
      expect(fetchMock).toHaveBeenCalledTimes(1);
      // The old user is dropped first. A render may miss that step: app.test.ts covers the switch.
      expect(seen[0]).toBeUndefined();
      unsubscribe();
      stop();
    });

    /** The session guard as useMe mounts it, with a signed-in first user. */
    async function mountedGuard() {
      const { QueryObserver } = await import("@tanstack/react-query");
      session.queryClient.setQueryData(session.ME_KEY, me);
      const guard = new QueryObserver(session.queryClient, {
        queryKey: session.ME_KEY,
        queryFn: () => client.unwrap(client.api.GET("/api/v1/me")),
        staleTime: 300_000,
      });
      return { guard, unmount: guard.subscribe(() => {}) };
    }

    it("signed-out then signed-in with no wait: the mounted guard asks /me and gets the second user", async () => {
      const stop = session.listenForSessionChanges();
      const { guard, unmount } = await mountedGuard();
      fetchMock.mockImplementation(() =>
        Promise.resolve(jsonResponse(200, { ...me, id: "2", displayName: "Bob" })),
      );
      tabMessage("signed-out");
      tabMessage("signed-in");
      await vi.waitFor(() => expect(guard.getCurrentResult().data?.displayName).toBe("Bob"));
      expect(fetchMock).toHaveBeenCalledTimes(1);
      expect(navigate.mock.calls.map(([, o]) => o.state)).toEqual([undefined, undefined]);
      unmount();
      stop();
    });

    it("signed-out elsewhere: the mounted guard drops the user and nothing is asked again", async () => {
      const stop = session.listenForSessionChanges();
      const { guard, unmount } = await mountedGuard();
      tabMessage("signed-out");
      expect(guard.getCurrentResult().data).toBeUndefined();
      await new Promise((resolve) => setTimeout(resolve, 0)); // a request would be out by now
      expect(fetchMock).not.toHaveBeenCalled();
      unmount();
      stop();
    });

    // No render between two events: what counts is what each one tells the mounted guard.
    const EVENTS = ["401", "signed-out", "signed-in", "own sign-out"] as const;
    it.each(EVENTS.flatMap((a) => EVENTS.map((b) => [a, b] as const)))(
      "%s then %s ends with the right user",
      async (first, second) => {
        const stop = session.listenForSessionChanges();
        const answerMe: (() => void)[] = [];
        fetchMock.mockImplementation((request: Request) => {
          const { pathname } = new URL(request.url);
          if (pathname === "/api/v1/me")
            return new Promise<Response>((resolve) =>
              answerMe.push(() => resolve(jsonResponse(200, { ...me, displayName: "Bob" }))),
            );
          if (pathname === "/api/v1/auth/logout")
            return Promise.resolve(new Response(null, { status: 204 }));
          return Promise.resolve(unauthenticated());
        });
        const { guard, unmount } = await mountedGuard();
        session.queryClient.setQueryData(["workspaces", "old-id"], { items: [] });
        session.queryClient.getMutationCache().build(session.queryClient, {});
        const fire = {
          "401": () => client.api.GET("/api/v1/organizations").catch(() => {}),
          "signed-out": () => tabMessage("signed-out"),
          "signed-in": () => tabMessage("signed-in"),
          "own sign-out": () => session.signOut(),
        };
        const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

        await fire[first]();
        await fire[second]();
        await settle();
        answerMe.forEach((answer) => answer());
        await settle();

        const signedIn = second === "signed-in";
        expect(guard.getCurrentResult().data?.displayName).toBe(signedIn ? "Bob" : undefined);
        // Only a sign-in asks for /me: an emptied query asks for nothing by itself.
        expect(answerMe).toHaveLength([first, second].filter((e) => e === "signed-in").length);
        expect(location.pathname === "/login").toBe(!signedIn);
        const targets = navigate.mock.calls.map(([to]) => to);
        expect(targets.filter((to) => to.includes("next=%2Flogin"))).toEqual([]);
        // "Your session has ended" only where the request of a signed-in user was refused.
        expect(navigate.mock.calls.some(([, o]) => o.state?.ended)).toBe(first === "401");
        // Nothing but the watched query is left: no old id in a key, no mutation.
        const keys = session.queryClient.getQueryCache().getAll();
        expect(keys.map((q) => q.queryKey)).toEqual([session.ME_KEY]);
        expect(session.queryClient.getMutationCache().getAll()).toHaveLength(0);
        unmount();
        stop();
      },
    );

    it("signed-in elsewhere while on the login page: follows a safe next, else /", () => {
      const stop = session.listenForSessionChanges();
      location.pathname = "/login";
      location.search = "?next=%2Fprojects%2Fp1";
      tabMessage("signed-in");
      expect(navigate).toHaveBeenLastCalledWith("/projects/p1", {
        replace: true,
        state: undefined,
      });
      location.pathname = "/login"; // the mock navigate moved it
      location.search = "?next=%2F%2Fevil.example";
      tabMessage("signed-in");
      expect(navigate).toHaveBeenLastCalledWith("/", { replace: true, state: undefined });
      location.pathname = "/login";
      location.search = "";
      tabMessage("signed-in");
      expect(navigate).toHaveBeenLastCalledWith("/", { replace: true, state: undefined });
      stop();
    });

    it("signed-in elsewhere forgets a stale sign-out failure (it would end the new session)", async () => {
      const stop = session.listenForSessionChanges();
      fetchMock.mockResolvedValueOnce(new Response("x", { status: 500 }));
      await session.signOut();
      expect(session.isSignOutFailed()).toBe(true);
      tabMessage("signed-in");
      expect(session.isSignOutFailed()).toBe(false);
      stop();
    });

    it("signed-out elsewhere: clears the cache and goes to /login with the page as next", () => {
      const stop = session.listenForSessionChanges();
      session.queryClient.setQueryData(["organizations"], { items: [] });
      tabMessage("signed-out");
      expect(session.queryClient.getQueryCache().getAll()).toHaveLength(0);
      expect(navigate).toHaveBeenCalledTimes(1);
      expect(navigate).toHaveBeenCalledWith("/login?next=%2Forganizations%2Fo1%3Fa%3D1", {
        replace: true,
        state: undefined,
      });
      stop();
    });

    it("signed-out elsewhere while on /login: stays, no nested next", () => {
      const stop = session.listenForSessionChanges();
      location.pathname = "/login";
      tabMessage("signed-out");
      expect(navigate).not.toHaveBeenCalled();
      stop();
    });

    it("ignores other messages", () => {
      const stop = session.listenForSessionChanges();
      session.queryClient.setQueryData(["marker"], 1);
      otherTab().postMessage({ type: "hello" });
      otherTab().postMessage(null);
      otherTab().postMessage("signed-in");
      expect(navigate).not.toHaveBeenCalled();
      expect(session.queryClient.getQueryData(["marker"])).toBe(1);
      stop();
    });

    it("a tab does not react to its own posts, and only a type is posted", async () => {
      const stop = session.listenForSessionChanges();
      const seen: unknown[] = [];
      const watcher = otherTab();
      watcher.onmessage = (e) => seen.push(e.data);
      fetchMock.mockResolvedValueOnce(jsonResponse(200, me));
      location.pathname = "/login";
      await session.signIn("a@b.c", "pw", "/");
      fetchMock.mockResolvedValueOnce(new Response(null, { status: 204 }));
      await session.signOut();
      expect(navigate).toHaveBeenCalledTimes(2); // one per own action, none from the channel
      expect(seen).toEqual([{ type: "signed-in" }, { type: "signed-out" }]);
      stop();
    });

    it("the cleanup closes the channel; a closed channel no longer reacts", () => {
      const stop = session.listenForSessionChanges();
      const mine = FakeChannel.all[0];
      stop();
      expect(mine?.closed).toBe(true);
      tabMessage("signed-in");
      expect(navigate).not.toHaveBeenCalled();
    });

    it("does nothing where BroadcastChannel does not exist", async () => {
      vi.stubGlobal("BroadcastChannel", undefined);
      const stop = session.listenForSessionChanges();
      expect(() => stop()).not.toThrow();
      fetchMock.mockResolvedValueOnce(new Response(null, { status: 204 }));
      await expect(session.signOut()).resolves.toBeUndefined();
    });
  });

  describe("reloadOnBfcacheRestore (5A-29)", () => {
    it("reloads a page restored from the back/forward cache, not a normal pageshow", () => {
      session.reloadOnBfcacheRestore();
      const onPageShow = windowListeners.get("pageshow");
      expect(onPageShow).toBeDefined();
      onPageShow?.({ persisted: false });
      expect(location.reload).not.toHaveBeenCalled();
      onPageShow?.({ persisted: true });
      expect(location.reload).toHaveBeenCalledTimes(1);
    });
  });
});
