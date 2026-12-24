// Session and query cache (WB-005-tasks 2.4). The session cookie is HttpOnly: this code never sees it.
// The password lives in the login form's local state until submit and is never stored or logged.
import { QueryClient, useQuery } from "@tanstack/react-query";
import { createContext, useContext, useSyncExternalStore } from "react";
import { toFailure } from "./api/errors";
import { api, setUnauthorizedHandler, startNewSessionGeneration, unwrap } from "./api/client";
import type { components } from "./api/schema";
import { safeNext } from "./routing/next";

export type Me = components["schemas"]["UserDto"];

export const ME_KEY = ["me"] as const;
const LOGIN = "/login";

export const queryClient = new QueryClient({
  defaultOptions: {
    // No retries: a 4xx never improves, and the states of a list region must show at once (5A-53).
    // A reconnect is not user input: it must not keep an idle session alive (8E-11).
    queries: {
      retry: false,
      staleTime: 30_000,
      refetchOnWindowFocus: false,
      refetchOnReconnect: false,
    },
  },
});

/**
 * The one way the data of a session is dropped: 401, sign-in, sign-out, another tab. Not
 * `queryClient.clear()`: it tells no mounted observer, so a session guard that has not rendered in
 * between keeps the old user. A watched query is emptied in place and asks for nothing by itself; an
 * unwatched one is removed, because its key holds ids.
 */
function dropSessionData(): void {
  const cache = queryClient.getQueryCache();
  for (const query of cache.getAll()) {
    if (query.getObserversCount() > 0) query.reset();
    else cache.remove(query);
  }
  queryClient.getMutationCache().clear();
}

/**
 * Router state of the login page after a 401 on a signed-in session (5A-27). It is kept in
 * `history.state` by the router, so it survives a reload. The sign-out failure notice is not here:
 * see `useSignOutFailed`.
 */
export interface LoginState {
  ended?: true;
}

// The sign-out failure notice (review M-2) lives in this variable only: not in router state (which
// survives a reload), not in storage, not in the URL. A reload resets it, as it should.
let signOutFailedFlag = false;
const signOutFailedListeners = new Set<() => void>();

function setSignOutFailed(value: boolean): void {
  if (signOutFailedFlag === value) return;
  signOutFailedFlag = value;
  signOutFailedListeners.forEach((l) => l());
}

/** Snapshot of the notice flag (also what the unit tests read). */
export function isSignOutFailed(): boolean {
  return signOutFailedFlag;
}

/** The logout request did not reach the server and the user has not signed out cleanly since. */
export function useSignOutFailed(): boolean {
  return useSyncExternalStore(
    (listener) => {
      signOutFailedListeners.add(listener);
      return () => void signOutFailedListeners.delete(listener);
    },
    isSignOutFailed,
    () => false,
  );
}

/** For the login page: the notice ends when the user leaves the page (not on a StrictMode remount). */
export function clearSignOutFailedWhenLoginLeft(): void {
  setTimeout(() => {
    if (window.location.pathname !== LOGIN) setSignOutFailed(false);
  }, 0);
}

/** The retry of the login page ended cleanly: no session is left on the server. */
export function signOutRetryDone(): void {
  setSignOutFailed(false);
}

type Navigate = (to: string, options: { replace: true; state?: LoginState }) => void;
let navigateFn: Navigate | null = null;

/** App registers the router's navigate function, so the 401 path and sign-out can leave a page. */
export function registerNavigate(fn: Navigate | null): void {
  navigateFn = fn;
}

function go(to: string, state?: LoginState): void {
  if (navigateFn) navigateFn(to, { replace: true, state });
  else window.location.replace(to);
}

let signingOut = false;

setUnauthorizedHandler(() => {
  if (signingOut) return;
  // Read before the drop: "ended" only when a user was signed in (5A-24 shows no such text to a visitor).
  const ended = queryClient.getQueryData(ME_KEY) !== undefined;
  dropSessionData();
  const { pathname, search } = window.location;
  // Parallel 401s: the first one already moved to the login page; do not nest `next`.
  if (pathname === LOGIN) return;
  go(`${LOGIN}?next=${encodeURIComponent(pathname + search)}`, ended ? { ended: true } : undefined);
});

export function useMe() {
  return useQuery({
    queryKey: ME_KEY,
    queryFn: () => unwrap(api.GET("/api/v1/me")),
    staleTime: 5 * 60_000,
  });
}

export const MeContext = createContext<Me | null>(null);

/** The signed-in user, for components under the session guard. */
export function useCurrentUser(): Me {
  const me = useContext(MeContext);
  if (me === null) throw new Error("useCurrentUser outside the session guard");
  return me;
}

// Other tabs of the same browser (review L-4). The message is only a type: no user, no data.
type SessionMessage = "signed-in" | "signed-out";
const CHANNEL = "wb-session";
let channel: BroadcastChannel | null = null;

function getChannel(): BroadcastChannel | null {
  if (typeof BroadcastChannel === "undefined") return null;
  channel ??= new BroadcastChannel(CHANNEL);
  return channel;
}

function tell(type: SessionMessage): void {
  getChannel()?.postMessage({ type });
}

/**
 * Another tab of this browser signed in or out (the cookie is shared, so the session changed under
 * this tab too). Everything this tab holds belongs to the old session: drop it.
 * - `signed-out`: go to the login page, keeping the current page as `next`.
 * - `signed-in`: the cookie is valid now, so do not show a login form. Navigate to the page the tab
 *   is on (replace); a tab already on /login follows its `next`.
 * The channel never delivers a tab's own posts. Returns the cleanup.
 */
export function listenForSessionChanges(): () => void {
  const ch = getChannel();
  if (ch === null) return () => {};
  ch.onmessage = (event: MessageEvent<unknown>) => {
    const type = (event.data as { type?: unknown } | null)?.type;
    if (type !== "signed-in" && type !== "signed-out") return;
    startNewSessionGeneration();
    dropSessionData();
    const { pathname, search } = window.location;
    if (type === "signed-in") {
      // The mounted guard and page ask again, with the new cookie. A sign-out asks for nothing.
      void queryClient.refetchQueries({ type: "active" });
      // A "Sign out again" on this tab would end the new session of the other tab.
      setSignOutFailed(false);
      go(
        pathname === LOGIN ? safeNext(new URLSearchParams(search).get("next")) : pathname + search,
      );
    } else if (pathname !== LOGIN) {
      go(`${LOGIN}?next=${encodeURIComponent(pathname + search)}`);
    }
  };
  return () => {
    ch.close();
    if (channel === ch) channel = null;
  };
}

export async function signIn(email: string, password: string, next: string | null): Promise<void> {
  const me = await unwrap(api.POST("/api/v1/auth/login", { body: { email, password } }));
  // Nothing of an earlier user may stay in the cache (5A-30), and a late answer of an older
  // request must not touch the new session.
  startNewSessionGeneration();
  dropSessionData();
  queryClient.setQueryData(ME_KEY, me);
  setSignOutFailed(false);
  tell("signed-in");
  go(safeNext(next));
}

export type LogoutOutcome = "clean" | "failed";

/**
 * Pure: what the logout answer means (M-2, PM 2026-12-16). Only a 2xx or a 401 (no session left on
 * the server) is clean. A network error or timeout (status 0), a 5xx, a 403, a 429 or any other 4xx
 * means the server may still hold the session.
 */
export function logoutOutcome(status: number): LogoutOutcome {
  return (status >= 200 && status < 300) || status === 401 ? "clean" : "failed";
}

const LOGOUT_TIMEOUT_MS = 10_000;

/** POST /auth/logout and classify the outcome. Never throws. */
export async function requestLogout(): Promise<LogoutOutcome> {
  // A 401 of this request must not run the "session ended" path of the client middleware.
  const wasSigningOut = signingOut;
  signingOut = true;
  try {
    await api.POST("/api/v1/auth/logout", { signal: AbortSignal.timeout(LOGOUT_TIMEOUT_MS) });
    return "clean";
  } catch (e) {
    return logoutOutcome(toFailure(e).status);
  } finally {
    signingOut = wasSigningOut;
  }
}

export async function signOut(): Promise<void> {
  if (signingOut) return;
  const outcome = await requestLogout();
  // Whatever the outcome, this tab never shows the old user's data again (5A-28, 5A-30).
  startNewSessionGeneration();
  dropSessionData();
  tell("signed-out");
  setSignOutFailed(outcome === "failed");
  go(LOGIN);
}

/** A page restored from the back/forward cache shows the state of before sign-out; reload it so the guard asks /me again (5A-29). */
export function reloadOnBfcacheRestore(): void {
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) window.location.reload();
  });
}
