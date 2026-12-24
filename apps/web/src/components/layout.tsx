// The frame of every signed-in page: header with the user and Sign out, main landmark, live region.
import { Button, Link, Spinner } from "@workbench/ui";
import { useEffect, useRef, useState } from "react";
import { Outlet, useLocation } from "react-router";
import { messages } from "../messages";
import { signOut, useCurrentUser } from "../session";
import { LiveRegion } from "./live-region";

export function Layout() {
  const me = useCurrentUser();
  const { pathname } = useLocation();
  const [signingOut, setSigningOut] = useState(false);
  const mainRef = useRef<HTMLElement>(null);
  const shownPath = useRef(pathname);

  // After a client-side route change, move focus to the new page's h1 so keyboard and screen reader
  // users start at the top of the page (WCAG 2.4.3). Not on first load, and not when the focus is in
  // an open dialog.
  useEffect(() => {
    if (shownPath.current === pathname) return;
    shownPath.current = pathname;
    if (document.activeElement?.closest('[role="dialog"], [role="alertdialog"]')) return;
    const h1 = mainRef.current?.querySelector("h1");
    if (!h1) return;
    h1.tabIndex = -1;
    h1.focus({ preventScroll: true });
  }, [pathname]);

  return (
    <div className="flex min-h-dvh flex-col bg-canvas text-fg">
      <header className="border-b border-border bg-surface">
        <div className="mx-auto flex max-w-5xl flex-wrap items-center justify-between gap-x-6 gap-y-2 px-4 py-3">
          <div className="flex min-w-0 flex-wrap items-center gap-x-6 gap-y-2">
            <span className="text-base font-semibold text-heading">{messages.app.name}</span>
            <nav aria-label={messages.nav.label}>
              <ul className="flex flex-wrap gap-x-4 gap-y-1">
                <li>
                  <Link href="/" aria-current={pathname === "/" ? "page" : undefined}>
                    {messages.nav.organizations}
                  </Link>
                </li>
                <li>
                  <Link href="/nodes" aria-current={pathname === "/nodes" ? "page" : undefined}>
                    {messages.nav.nodes}
                  </Link>
                </li>
                {/* PM-10 (a): hidden by what GET /me says; the server still decides (403). */}
                {me.isInstallationAdmin && (
                  <li>
                    <Link href="/users" aria-current={pathname === "/users" ? "page" : undefined}>
                      {messages.nav.users}
                    </Link>
                  </li>
                )}
              </ul>
            </nav>
          </div>
          <div className="flex min-w-0 flex-wrap items-center gap-3">
            <span className="min-w-0 text-sm text-fg-muted wrap-anywhere">
              {messages.header.signedInAs(me.displayName)}
            </span>
            <Button
              variant="secondary"
              isDisabled={signingOut}
              onPress={() => {
                setSigningOut(true);
                void signOut();
              }}
            >
              {signingOut && <Spinner />}
              {messages.header.signOut}
            </Button>
          </div>
        </div>
      </header>
      <main
        ref={mainRef}
        className="mx-auto flex w-full min-w-0 max-w-5xl flex-1 flex-col gap-6 px-4 py-6 [&_h1]:outline-0"
      >
        <LiveRegion>
          <Outlet />
        </LiveRegion>
      </main>
    </div>
  );
}
