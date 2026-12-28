// Helpers shared by the e2e specs (a spec cannot import another spec). Behaviour is the one the
// specs had before they were moved here; nothing in this file holds a secret.
import AxeBuilder from "@axe-core/playwright";
import type { Locator, Page, Route, TestInfo } from "@playwright/test";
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

/**
 * Diagnostics for a test that failed once with "Target page, context or browser has been closed"
 * and nothing else to go on (5A-34 on webkit, hosted linux). Call first in the test, before any
 * `goto`; it returns `step(name)`. Every line goes to stdout, which reaches report.json. The
 * 5A-64 scan reads it only when Playwright passes (check-web.sh stops on a failing run first) and
 * matches whole seeds only, so the lines are kept clean here, not by the scan: a line holds a step
 * name, a time, a URL path (never its query, see `where`), an event name and the text of the
 * page's own error. That text is masked first (a `?query` and any run of 32 or more token
 * characters are replaced) and then cut to 300 characters. `step(name)` prints its argument
 * verbatim, so a name must be a constant, never a value from the page, an API or a secret.
 *
 * Read the last "start" line without a later "end": that step was running when the target died.
 * "crash" is a page crash; "browser disconnected" is a dead browser process (every page of the
 * worker goes with it); "page closed" or "context closed" without "browser disconnected" means
 * only the page or its context closed. These events print only while the body still runs: not
 * after step("done") (the last call of the test) and not once the body has thrown (the teardown
 * of a failed assertion closes the page too).
 * Each prints once.
 */
export function diagnose(page: Page, testInfo: TestInfo): (name: string) => void {
  const t0 = Date.now();
  const worker = `w${String(testInfo.workerIndex)}r${String(testInfo.repeatEachIndex)}`;
  const tag = `[diag ${testInfo.project.name} ${testInfo.title.slice(0, 5)} ${worker}]`;
  let current: { name: string; at: number } | null = null;
  const said = new Set<string>();
  let finished = false;
  // Mask before the cut: a cut inside a token would leave a part that no longer looks like one.
  const cap = (text: string) =>
    text
      .replace(/\?[^\s"')]+/g, "?[query]")
      .replace(/[\w.-]{32,}/g, "[long value]")
      .replace(/\s+/g, " ")
      .slice(0, 300);
  const where = () => {
    try {
      return new URL(page.url()).pathname;
    } catch {
      return "?";
    }
  };
  const say = (line: string) => console.log(`${tag} +${String(Date.now() - t0)}ms ${line}`);
  // Prints the first time only; `abnormal` events print only while the test body still runs.
  const once = (event: string, text: () => string, abnormal: boolean) => {
    if (said.has(event) || (abnormal && (finished || testInfo.errors.length > 0))) return;
    said.add(event);
    say(`${event} during step "${current?.name ?? "none yet"}" at ${where()}: ${text()}`);
  };
  const browser = page.context().browser();
  page.on("crash", () => once("page crash", () => "the renderer crashed", true));
  // "page closed" without "browser disconnected" means only the page or its context closed.
  page.on("close", () => once("page closed", () => "the page is closed", true));
  page.on("pageerror", (e) => once("pageerror", () => cap(e.message), false));
  // One slot: WebKit's known "Refused to apply a stylesheet" line (see watchCsp) must not take it.
  page.on("console", (m) => {
    if (m.type() === "error" && !/^Refused to apply a stylesheet\b/.test(m.text()))
      once("console error", () => cap(m.text()), false);
  });
  page.context().on("close", () => once("context closed", () => "the context is closed", true));
  browser?.on("disconnected", () =>
    once("browser disconnected", () => "the browser is gone", true),
  );

  return (name) => {
    finished = name === "done";
    const now = Date.now();
    if (current) say(`end "${current.name}" after ${String(now - current.at)}ms`);
    current = { name, at: now };
    say(`start "${name}"`);
  };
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
