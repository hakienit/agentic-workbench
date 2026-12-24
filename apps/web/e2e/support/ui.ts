// Helpers shared by the e2e specs (a spec cannot import another spec). Behaviour is the one the
// specs had before they were moved here; nothing in this file holds a secret.
import AxeBuilder from "@axe-core/playwright";
import type { Locator, Page, Route } from "@playwright/test";
import { messages } from "../../src/messages";
import type { Api, Credentials } from "./api";
import { expect } from "./fixtures";

export type SignedIn = (page: Page, user: Credentials) => Promise<void>;

// exact: the alert of a failed sign-out has a "Sign out again" button (5A-70).
export const signOutButton = (page: Page) =>
  page.getByRole("button", { name: messages.header.signOut, exact: true });

export const liveRegion = (page: Page) => page.locator("div[aria-live=polite][aria-atomic]");

/** Logs in through the page, then opens `path` (when given) as that user. */
export async function openAs(page: Page, signedIn: SignedIn, user: Credentials, path?: string) {
  await signedIn(page, user);
  await expect(signOutButton(page)).toBeVisible();
  if (path !== undefined) {
    await page.goto(path);
    await expect(signOutButton(page)).toBeVisible();
  }
}

/** Clicks "Load more" until `target` shows (lists are paged by 50 and tests share one database). */
export async function reveal(scope: Locator, target: Locator) {
  const more = scope.getByRole("button", { name: messages.state.loadMore });
  // The row may arrive with a refetch that still runs after the create: "not found" is never
  // concluded from one early look. Each round waits briefly for the row, then loads the next page
  // when the button is there and enabled (it is disabled while a fetch runs). Only a full minute
  // without the row fails.
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    const found = await expect(target)
      .toBeVisible({ timeout: 2_000 })
      .then(
        () => true,
        () => false,
      );
    if (found) return;
    if ((await more.count()) > 0 && (await more.isEnabled({ timeout: 1_000 }).catch(() => false))) {
      await more.click({ timeout: 2_000 }).catch(() => undefined);
    }
  }
  await expect(target).toBeVisible({ timeout: 1_000 });
}

/** Every request of `method` to `pathname` waits for release(); others pass. */
export async function hold(page: Page, pathname: string, method = "GET"): Promise<() => void> {
  let release: () => void = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(
    (url) => url.pathname === pathname,
    async (route) => {
      if (route.request().method() !== method) {
        await route.fallback();
        return;
      }
      await gate;
      await route.continue().catch(() => undefined);
    },
  );
  return release;
}

/**
 * For a page with `page.clock`: the native `AbortSignal.timeout` does not follow the fake clock, so
 * it is replaced by one that does. Call before `goto`.
 */
export async function timeoutsFollowClock(page: Page): Promise<void> {
  await page.addInitScript(() => {
    AbortSignal.timeout = (ms: number) => {
      const stop = new AbortController();
      setTimeout(() => stop.abort(new DOMException("timed out", "TimeoutError")), ms);
      return stop.signal;
    };
  });
}

export interface Data {
  org: { id: string; name: string };
  ws: { id: string; name: string };
  project: { id: string; name: string };
}

/** One organization, workspace and project of the E2E admin, with unique names. */
export async function seedTree(api: Api): Promise<Data> {
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  const project = await api.createProject(ws.id);
  return { org, ws, project };
}

export const stub = (
  page: Page,
  pathname: string,
  method: string,
  answer: (route: Route) => unknown,
) =>
  page.route(
    (url) => url.pathname === pathname,
    async (route) => {
      if (route.request().method() !== method) await route.fallback();
      else await answer(route);
    },
  );

export const failWith = (status: number, code: string, requestId: string) => (route: Route) =>
  route.fulfill({
    status,
    headers: { "content-type": "application/json", "x-request-id": requestId },
    body: JSON.stringify({ error: { code, message: "stubbed failure" } }),
  });

/** Presses Tab until `target` has the focus. */
export async function tabTo(page: Page, target: Locator) {
  for (let n = 0; n < 40; n += 1) {
    if (await target.evaluate((el) => el === document.activeElement)) return;
    await page.keyboard.press("Tab");
  }
  throw new Error("the control was not reached by Tab in 40 presses");
}

export async function axeViolations(page: Page): Promise<string[]> {
  // The Page type of @axe-core/playwright is of a newer playwright-core; see a11y.spec.ts.
  const forAxe = page as unknown as ConstructorParameters<typeof AxeBuilder>[0]["page"];
  const result = await new AxeBuilder({ page: forAxe })
    .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
    .analyze();
  return result.violations.map((v) => `${v.id}: ${JSON.stringify(v.nodes[0]?.target)}`);
}

/**
 * CSP violations and CSP console errors of a page. WebKit reports `style-src-attr inline` for every
 * `<select>` element, also one with no attribute at all on a page with no script of the app (the
 * test below proves it); React Aria's Select renders a hidden one. Only that report is set aside:
 * WebKit, directive `style-src-attr`, on a SELECT that carries no `style` attribute, and WebKit's
 * console line for a refused inline style. That line names no element, so the event is what tells
 * an inline style of the app from the report of the engine. Chromium sets nothing aside.
 */
export async function watchCsp(page: Page, engine: string) {
  const reports: { text: string; engineSelect: boolean }[] = [];
  const consoleErrors: string[] = [];
  await page.exposeFunction("wbCsp", (text: string, engineSelect: boolean) => {
    reports.push({ text, engineSelect });
  });
  await page.addInitScript(() => {
    const w = window as unknown as { wbCsp: (text: string, engineSelect: boolean) => void };
    document.addEventListener("securitypolicyviolation", (e) => {
      const target = e.target instanceof Element ? e.target : null;
      w.wbCsp(
        `${e.violatedDirective} ${e.blockedURI} on ${target?.nodeName ?? "?"}`,
        e.violatedDirective === "style-src-attr" &&
          target?.nodeName === "SELECT" &&
          !target.hasAttribute("style"),
      );
    });
  });
  page.on("console", (m) => {
    if (m.type() === "error" && /content.security.policy|refused to/i.test(m.text()))
      consoleErrors.push(m.text());
  });
  const inlineStyle = /^Refused to apply a stylesheet\b.*\bstyle-src\b/;
  return () => [
    ...reports.filter((r) => !(engine === "webkit" && r.engineSelect)).map((r) => r.text),
    ...consoleErrors
      .filter((text) => !(engine === "webkit" && inlineStyle.test(text)))
      .map((text) => `console ${text}`),
  ];
}
