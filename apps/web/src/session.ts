// Session and query cache (WB-005-tasks 2.4). The session cookie is HttpOnly: this code never sees it.
// The password lives in the login form's local state until submit and is never stored or logged.
import { QueryClient, useQuery } from "@tanstack/react-query";
import { createContext, useContext } from "react";
import { api, setUnauthorizedHandler, unwrap } from "./api/client";
import type { components } from "./api/schema";
import { safeNext } from "./routing/next";

export type Me = components["schemas"]["UserDto"];

export const ME_KEY = ["me"] as const;
const LOGIN = "/login";

export const queryClient = new QueryClient({
  defaultOptions: {
    // No retries: a 4xx never improves, and the states of a list region must show at once (5A-53).
    queries: { retry: false, staleTime: 30_000, refetchOnWindowFocus: false },
  },
});

/** Router state of the login page after a 401 on a signed-in session (5A-27). */
export interface LoginState {
  ended: true;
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
  // Read before clear(): "ended" only when a user was signed in (5A-24 shows no such text to a visitor).
  const ended = queryClient.getQueryData(ME_KEY) !== undefined;
  queryClient.clear();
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

export async function signIn(email: string, password: string, next: string | null): Promise<void> {
  const me = await unwrap(api.POST("/api/v1/auth/login", { body: { email, password } }));
  // Nothing of an earlier user may stay in the cache (5A-30).
  queryClient.clear();
  queryClient.setQueryData(ME_KEY, me);
  go(safeNext(next));
}

export async function signOut(): Promise<void> {
  if (signingOut) return;
  signingOut = true;
  try {
    await api.POST("/api/v1/auth/logout");
  } catch {
    // Any outcome ends the session on this side (5A-28).
  }
  queryClient.clear();
  go(LOGIN);
  signingOut = false;
}

/** A page restored from the back/forward cache is stale; reload it so the guard asks /me (5A-29). */
export function reloadOnBfcacheRestore(): void {
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) window.location.reload();
  });
}
