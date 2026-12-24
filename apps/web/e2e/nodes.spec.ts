// WB-008 part E1 (task E-02): the Nodes page and the enrollment token dialog, 8E-01 to 8E-23 and
// 8E-36 to 8E-43. 8E-44 is the seed scan of this run (crates/wb-acceptance/tests/w_e2e_scan.rs).
//
// A token is a credential: every one made here goes into the seeds file, and no assertion takes it
// as an argument (a failure would copy it into the report). The page is asked for booleans.
import AxeBuilder from "@axe-core/playwright";
import type { BrowserContext, Locator, Page, Route } from "@playwright/test";
import { messages } from "../src/messages";
import {
  createAdminAccount,
  enrollDaemon,
  recordSeed,
  seedNodes,
  unique,
  type ApiUser,
  type Credentials,
  type Named,
  type NodeStatus,
  type Api,
} from "./support/api";
import { expect, test } from "./support/fixtures";
import { hold, liveRegion, openAs, signOutButton, type SignedIn } from "./support/ui";

const t = messages.nodes.token;
const NODES_API = "/api/v1/nodes";
const ENROLL_API = "/api/v1/node-enrollments";

const grid = (page: Page) => page.getByRole("grid", { name: messages.nodes.title, exact: true });
const region = (page: Page) =>
  page.getByRole("region", { name: messages.nodes.listTitle, exact: true });
// By the row header, whatever hides it from the accessibility tree (a modal does).
const rowHeader = (page: Page, name: string) =>
  page.locator('[role="rowheader"]').filter({ hasText: name });
const opener = (page: Page) => page.getByRole("button", { name: t.create, exact: true });
const dialogOf = (page: Page) => page.getByRole("dialog", { name: t.create });
const tokenField = (page: Page) =>
  dialogOf(page).getByRole("textbox", { name: t.tokenLabel, exact: true });
const submitButton = (page: Page) =>
  dialogOf(page).getByRole("button", { name: t.submit, exact: true });
// A select's trigger is named "<value> <label>".
const select = (page: Page, label: string) =>
  dialogOf(page).getByRole("button", { name: new RegExp(`${label}$`) });
const organizationSelect = (page: Page) => select(page, messages.nodes.organization);
const kindSelect = (page: Page) => select(page, messages.nodes.kind);

async function choose(page: Page, trigger: Locator, option: string) {
  await trigger.click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

async function optionsOf(page: Page, trigger: Locator): Promise<string[]> {
  await trigger.click();
  const options = page.getByRole("option");
  await expect(options.first()).toBeVisible();
  const texts = await options.allTextContents();
  await page.keyboard.press("Escape");
  await expect(options).toHaveCount(0);
  return texts;
}

/** A new user who is `viewer` in `count` new organizations. */
async function member(api: Api, count = 1): Promise<{ user: ApiUser; orgs: Named[] }> {
  const user = await api.createUser();
  const orgs: Named[] = [];
  for (let n = 0; n < count; n += 1) {
    const org = await api.createOrganization();
    await api.setMember("organizations", org.id, user.id, "viewer");
    orgs.push(org);
  }
  return { user, orgs };
}

async function openNodes(page: Page, signedIn: SignedIn, user: Credentials) {
  await openAs(page, signedIn, user, "/nodes");
  await expect(page.getByRole("heading", { level: 1, name: messages.nodes.title })).toBeVisible();
}

async function openDialog(page: Page) {
  await opener(page).click();
  await expect(dialogOf(page)).toBeVisible();
}

/** Submits the form and returns the token the server answered, recorded as a seed (8E-44). */
async function createToken(page: Page): Promise<{ token: string; expiresAt: string }> {
  const [response] = await Promise.all([
    page.waitForResponse(
      (r) => new URL(r.url()).pathname === ENROLL_API && r.request().method() === "POST",
    ),
    submitButton(page).click(),
  ]);
  expect(response.status()).toBe(201);
  const answer = (await response.json()) as { token: string; expiresAt: string };
  seedToken(answer.token);
  await expect(tokenField(page)).toBeVisible();
  return answer;
}

function seedToken(token: string) {
  recordSeed(token);
  recordSeed(token.split(".").at(-1) ?? "");
}

/** Whether the token, or its payload or secret part, is anywhere in the document. */
function tokenInPage(page: Page, token: string): Promise<boolean> {
  return page.evaluate((value) => {
    const parts = [value, ...value.split(".").slice(1)];
    const places = [
      document.documentElement.outerHTML,
      document.body.innerText,
      ...Array.from(
        document.querySelectorAll("input, textarea"),
        (i) => (i as HTMLInputElement).value,
      ),
    ];
    return places.some((place) => parts.some((part) => place.includes(part)));
  }, token);
}

const fieldHolds = (page: Page, token: string) =>
  tokenField(page).evaluate((el, value) => (el as HTMLInputElement).value === value, token);

/** Counts the API requests of a page and how many are still open. */
function watchRequests(page: Page) {
  const seen = { api: 0, nodes: 0, posts: 0, open: 0 };
  const isApi = (url: string) => new URL(url).pathname.startsWith("/api/");
  page.on("request", (r) => {
    if (!isApi(r.url())) return;
    seen.api += 1;
    seen.open += 1;
    if (new URL(r.url()).pathname === NODES_API) seen.nodes += 1;
    if (r.method() === "POST" && new URL(r.url()).pathname === ENROLL_API) seen.posts += 1;
  });
  const done = (r: { url(): string }) => {
    if (isApi(r.url())) seen.open -= 1;
  };
  page.on("requestfinished", done);
  page.on("requestfailed", done);
  const settled = () => expect.poll(() => seen.open).toBe(0);
  return { seen, settled };
}

const stub = (page: Page, pathname: string, method: string, answer: (route: Route) => unknown) =>
  page.route(
    (url) => url.pathname === pathname,
    async (route) => {
      if (route.request().method() !== method) await route.fallback();
      else await answer(route);
    },
  );

const failWith = (status: number, code: string, requestId: string) => (route: Route) =>
  route.fulfill({
    status,
    headers: { "content-type": "application/json", "x-request-id": requestId },
    body: JSON.stringify({ error: { code, message: "stubbed failure" } }),
  });

/** Presses Tab until `target` has the focus. */
async function tabTo(page: Page, target: Locator) {
  for (let n = 0; n < 40; n += 1) {
    if (await target.evaluate((el) => el === document.activeElement)) return;
    await page.keyboard.press("Tab");
  }
  throw new Error("the control was not reached by Tab in 40 presses");
}

const focusInDialog = (page: Page) =>
  page.evaluate(() => document.activeElement?.closest('[role="dialog"]') != null);

/** A second tab of the same browser session signs in as `user` through the login page. */
async function signInInAnotherTab(
  context: BrowserContext,
  signedIn: SignedIn,
  user: Credentials,
): Promise<void> {
  const other = await context.newPage();
  await signedIn(other, user);
  await expect(signOutButton(other)).toBeVisible();
  const cookie = (await other.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) recordSeed(cookie.value);
  await other.close();
}

interface Hold {
  hold(): void;
  release(): void;
  /** The id of the user the query cache holds. */
  cachedUser(): string | undefined;
  /** Whether the cache got its user after `hold` (also when it is the same user). */
  answeredSinceHold(): boolean;
  /** True once the signed-in header was missing from the document after `hold`. */
  gap: boolean;
}

/**
 * Lets a test keep React from rendering while the page goes on handling messages and answers: the
 * timers (TanStack Query tells its observers in one) and the MessagePort of React's scheduler are
 * queued from `hold` to `release`. Without it the order "the new /me answer before any render" is
 * luck. Add it before the page is opened; it acts on this page only.
 */
async function canHoldRendering(page: Page) {
  await page.addInitScript(() => {
    let holding = false;
    const queued: (() => void)[] = [];
    const timer = window.setTimeout.bind(window) as (...args: unknown[]) => number;
    window.setTimeout = ((...args: unknown[]) => {
      if (!holding) return timer(...args);
      queued.push(() => timer(...args));
      return 0;
    }) as typeof window.setTimeout;
    const post = MessagePort.prototype.postMessage as (...args: unknown[]) => void;
    MessagePort.prototype.postMessage = function (this: MessagePort, ...args: unknown[]) {
      if (holding) queued.push(() => post.apply(this, args));
      else post.apply(this, args);
    };
    interface Client {
      getQueryData?: (key: string[]) => { id: string } | undefined;
      getQueryState(key: string[]): { dataUpdatedAt: number } | undefined;
    }
    interface Fiber {
      memoizedProps?: { client?: Client };
      child?: Fiber;
      sibling?: Fiber;
    }
    let heldAt = Infinity;
    function queryClient(): Client {
      const root = document.getElementById("root") as unknown as Record<string, Fiber>;
      const queue = [root[Object.keys(root).find((k) => k.startsWith("__reactContainer"))!]!];
      while (queue.length > 0) {
        const fiber = queue.pop()!;
        const client = fiber.memoizedProps?.client;
        if (client?.getQueryData) return client;
        if (fiber.child) queue.push(fiber.child);
        if (fiber.sibling) queue.push(fiber.sibling);
      }
      throw new Error("the query client was not found");
    }
    const hold: Hold = {
      gap: false,
      hold() {
        holding = true;
        heldAt = Date.now();
        new MutationObserver(() => {
          if (!document.querySelector("header")) hold.gap = true;
        }).observe(document.body, { subtree: true, childList: true });
      },
      release() {
        holding = false;
        queued.splice(0).forEach((run) => run());
      },
      cachedUser: () => queryClient().getQueryData!(["me"])?.id,
      answeredSinceHold: () => (queryClient().getQueryState(["me"])?.dataUpdatedAt ?? 0) > heldAt,
    };
    (window as unknown as { wbHold: Hold }).wbHold = hold;
  });
}

const holding = <T>(page: Page, run: (hold: Hold) => T) =>
  page.evaluate(`(${run.toString()})(window.wbHold)`) as Promise<T>;

// 8E-01, 8E-02: the page and who reaches it --------------------------------------------------

for (const who of ["an installation admin", "an organization viewer"] as const) {
  test(`8E-01 ${who} follows "Nodes" to a page with one h1 and a title naming it @engines`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    const user = who === "an installation admin" ? admin : (await member(api)).user;
    await openAs(page, signedIn, user);
    const nav = page.getByRole("navigation", { name: messages.nav.label });
    await nav.getByRole("link", { name: messages.nav.nodes, exact: true }).click();
    await expect(page).toHaveURL(/\/nodes$/);
    await expect(page.locator("h1")).toHaveText(messages.nodes.title);
    await expect(page.locator("h1")).toHaveCount(1);
    await expect(page).toHaveTitle(`${messages.nodes.title} - ${messages.app.name}`);
    await expect(
      page.getByRole("heading", { level: 2, name: messages.nodes.listTitle }),
    ).toBeVisible();
  });
}

test("8E-02 /nodes without a session shows the login page", async ({ page }) => {
  await page.goto("/nodes");
  await expect(page.getByRole("heading", { level: 1, name: messages.login.title })).toBeVisible();
  const url = new URL(page.url());
  expect(url.pathname).toBe("/login");
  expect(url.searchParams.get("next")).toBe("/nodes");
});

// 8E-03 to 8E-10: the list ---------------------------------------------------------------------

test("8E-03 only the nodes of the caller's organization are listed, with name, kind, organization and status", async ({
  page,
  api,
  signedIn,
}) => {
  const { user, orgs } = await member(api);
  const org = orgs[0]!;
  const foreign = await api.createOrganization();
  const id = unique();
  seedNodes({ organizationId: org.id, names: [`mine-${id}`], status: "online" });
  seedNodes({ organizationId: foreign.id, names: [`foreign-${id}`], status: "online" });
  await openNodes(page, signedIn, user);

  await expect(grid(page).getByRole("columnheader")).toHaveText([
    messages.field.name,
    messages.nodes.kind,
    messages.nodes.organization,
    messages.nodes.status,
  ]);
  const row = grid(page).getByRole("row", { name: `mine-${id}` });
  await expect(row.getByRole("rowheader")).toHaveText(`mine-${id}`);
  await expect(row.getByRole("gridcell")).toHaveText([
    messages.nodes.kinds.shared,
    org.name,
    messages.nodes.statuses.online,
  ]);
  await expect(grid(page).getByRole("rowheader")).toHaveCount(1);
  await expect(page.locator("body")).not.toContainText(`foreign-${id}`);
});

test("8E-03 the owner of a personal node without a membership sees it, with the organization id", async ({
  page,
  api,
  signedIn,
}) => {
  const user = await api.createUser();
  const org = await api.createOrganization();
  const name = `own-${unique()}`;
  seedNodes({
    organizationId: org.id,
    names: [name],
    kind: "personal",
    status: "online",
    ownerUserId: user.id,
  });
  await openNodes(page, signedIn, user);
  await expect(grid(page).getByRole("row", { name }).getByRole("gridcell")).toHaveText([
    messages.nodes.kinds.personal,
    org.id,
    messages.nodes.statuses.online,
  ]);
});

const STATUS_TEXT: Record<NodeStatus, string> = {
  pending: "Waiting for activation",
  online: "Online",
  unreachable: "Unreachable",
  disabled: "Disabled",
};

for (const status of Object.keys(STATUS_TEXT) as NodeStatus[]) {
  test(`8E-04 a ${status} node has its status written in words`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, orgs } = await member(api);
    const name = `node-${unique()}`;
    seedNodes({ organizationId: orgs[0]!.id, names: [name], status });
    await openNodes(page, signedIn, user);
    await expect(grid(page).getByRole("row", { name }).getByRole("gridcell").last()).toHaveText(
      STATUS_TEXT[status],
    );
  });
}

test("8E-05 a held list request shows a loading status", async ({ page, api, signedIn }) => {
  const { user } = await member(api);
  await openAs(page, signedIn, user);
  const release = await hold(page, NODES_API);
  await page.goto("/nodes");
  await expect(region(page).getByRole("status")).toHaveText(messages.state.loading);
  release();
  await expect(region(page).getByRole("status")).toHaveCount(0);
});

test("8E-06 with no visible node the text names the enrollment token as the next action", async ({
  page,
  api,
  signedIn,
}) => {
  const { user } = await member(api);
  await openNodes(page, signedIn, user);
  await expect(
    region(page).getByText("No nodes yet. Create an enrollment token to register one."),
  ).toBeVisible();
  await expect(opener(page)).toBeVisible();
  await expect(grid(page)).toHaveCount(0);
});

test("8E-07 a failed list shows an alert with Retry", async ({ page, api, signedIn }) => {
  const { user } = await member(api);
  await openAs(page, signedIn, user);
  await stub(page, NODES_API, "GET", failWith(500, "internal.error", "req-8e07"));
  await page.goto("/nodes");
  await expect(region(page).getByRole("alert")).toHaveText(messages.errors.generic("req-8e07"));
  await expect(region(page).getByRole("button", { name: messages.state.retry })).toBeVisible();
  await expect(grid(page)).toHaveCount(0);
});

test("8E-08 Retry after a failed list shows the rows", async ({ page, api, signedIn }) => {
  const { user, orgs } = await member(api);
  const name = `node-${unique()}`;
  seedNodes({ organizationId: orgs[0]!.id, names: [name] });
  await openAs(page, signedIn, user);
  let fail = true;
  await stub(page, NODES_API, "GET", (route) =>
    fail ? failWith(500, "internal.error", "req-8e08")(route) : route.fallback(),
  );
  await page.goto("/nodes");
  await expect(region(page).getByRole("alert")).toBeVisible();
  fail = false;
  await region(page).getByRole("button", { name: messages.state.retry }).click();
  await expect(rowHeader(page, name)).toBeVisible();
});

test('8E-09 "Load more" until it disappears shows every node once', async ({
  page,
  api,
  signedIn,
}) => {
  const { user, orgs } = await member(api);
  const names = Array.from({ length: 101 }, (_, n) => `page-${unique()}-${String(n)}`);
  seedNodes({ organizationId: orgs[0]!.id, names });
  await openNodes(page, signedIn, user);
  const rows = grid(page).getByRole("rowheader");
  const more = region(page).getByRole("button", { name: messages.state.loadMore });
  for (const loaded of [50, 100]) {
    await expect(rows).toHaveCount(loaded);
    await more.click();
  }
  await expect(rows).toHaveCount(101);
  await expect(more).toHaveCount(0);
  expect((await rows.allTextContents()).sort()).toEqual([...names].sort());
});

test("8E-10 a node registered while the list is open appears within 15 seconds without a reload", async ({
  page,
  api,
  signedIn,
}) => {
  const { user, orgs } = await member(api);
  await openNodes(page, signedIn, user);
  await expect(region(page).getByText(messages.nodes.empty)).toBeVisible();
  let loads = 0;
  page.on("load", () => (loads += 1));
  const name = `late-${unique()}`;
  seedNodes({ organizationId: orgs[0]!.id, names: [name] });
  await expect(rowHeader(page, name)).toBeVisible({ timeout: 15_000 });
  expect(loads, "the page was reloaded").toBe(0);
});

// 8E-11 to 8E-13: the refresh -------------------------------------------------------------------

/** An open list on a test clock, left without any input since the page was loaded. */
async function openOnClock(page: Page, signedIn: SignedIn, user: Credentials, name: string) {
  await openAs(page, signedIn, user);
  await page.clock.install();
  const requests = watchRequests(page);
  await page.goto("/nodes");
  await expect(rowHeader(page, name)).toBeVisible();
  await requests.settled();
  return requests;
}

for (const then of ["more time passes", "the network goes and returns"] as const) {
  test(`8E-11 after 5 idle minutes no request is sent when ${then} @engines`, async ({
    page,
    context,
    api,
    signedIn,
  }) => {
    const { user, orgs } = await member(api);
    const name = `node-${unique()}`;
    seedNodes({ organizationId: orgs[0]!.id, names: [name] });
    await page.addInitScript(() => {
      const w = window as unknown as { wbOnline: number };
      w.wbOnline = 0;
      window.addEventListener("online", () => (w.wbOnline += 1));
    });
    const { seen, settled } = await openOnClock(page, signedIn, user, name);

    // It does refresh: at once, and still after four minutes without input.
    let before = seen.nodes;
    await page.clock.runFor(10_000);
    await expect.poll(() => seen.nodes).toBeGreaterThan(before);
    await page.clock.runFor(4 * 60_000);
    await settled();
    before = seen.nodes;
    await page.clock.runFor(10_000);
    await expect.poll(() => seen.nodes).toBeGreaterThan(before);

    await page.clock.runFor(60_000);
    await settled();
    const idle = seen.api;
    if (then === "the network goes and returns") {
      await context.setOffline(true);
      await context.setOffline(false);
      await expect
        .poll(() => page.evaluate(() => (window as unknown as { wbOnline: number }).wbOnline))
        .toBeGreaterThan(0);
    }
    await page.clock.runFor(10 * 60_000);
    // A round trip of our own, so a request the page had started is counted by now.
    await page.evaluate(() => fetch("/healthz").then((r) => r.status));
    await settled();
    expect(seen.api - idle, "API requests of an idle page").toBe(0);

    // Input resumes the refresh: the counter is alive, so the zero above means something.
    before = seen.nodes;
    await page.mouse.move(20, 20);
    await page.mouse.move(40, 40);
    await page.clock.runFor(10_000);
    await expect.poll(() => seen.nodes).toBeGreaterThan(before);
  });
}

test("8E-12 a failed background refresh keeps the rows and adds an alert with Retry", async ({
  page,
  api,
  signedIn,
}) => {
  const { user, orgs } = await member(api);
  const name = `node-${unique()}`;
  seedNodes({ organizationId: orgs[0]!.id, names: [name] });
  const { settled } = await openOnClock(page, signedIn, user, name);
  let failures = 0;
  let fail = true;
  await stub(page, NODES_API, "GET", (route) =>
    fail
      ? failWith(500, "internal.error", `req-8e12-${String((failures += 1))}`)(route)
      : route.fallback(),
  );
  const alert = region(page).getByRole("alert");
  await page.clock.runFor(10_000);
  await expect(alert).toHaveText(messages.errors.generic("req-8e12-1"));
  await expect(rowHeader(page, name)).toBeVisible();

  // While refreshes keep failing the alert keeps the first text, so it is not announced again.
  await settled();
  await page.clock.runFor(10_000);
  await expect.poll(() => failures).toBeGreaterThan(1);
  await settled();
  await expect(alert).toHaveText(messages.errors.generic("req-8e12-1"));

  fail = false;
  await region(page).getByRole("button", { name: messages.state.retry }).click();
  await expect(alert).toHaveCount(0);
  await expect(rowHeader(page, name)).toBeVisible();

  // After a success the next failure is a new one.
  await settled();
  fail = true;
  const next = failures + 1;
  await page.clock.runFor(10_000);
  await expect(alert).toHaveText(messages.errors.generic(`req-8e12-${String(next)}`));
});

for (const state of ["the form", "the token"] as const) {
  test(`8E-13 a refresh that changes the list leaves the dialog with ${state} open and focused`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, orgs } = await member(api);
    const name = `node-${unique()}`;
    seedNodes({ organizationId: orgs[0]!.id, names: [name] });
    await openOnClock(page, signedIn, user, name);
    await openDialog(page);
    let token = "";
    if (state === "the token") token = (await createToken(page)).token;
    else await submitButton(page).focus();
    expect(await focusInDialog(page)).toBe(true);

    const late = `late-${unique()}`;
    seedNodes({ organizationId: orgs[0]!.id, names: [late] });
    await page.clock.runFor(10_000);
    await expect(rowHeader(page, late)).toHaveCount(1);
    await expect(dialogOf(page)).toBeVisible();
    expect(await focusInDialog(page), "focus left the dialog").toBe(true);
    if (token !== "") expect(await fieldHolds(page, token)).toBe(true);
  });
}

// 8E-14 to 8E-19: the token dialog ---------------------------------------------------------------

test("8E-14 a user who is not an installation admin is offered only the kind personal", async ({
  page,
  api,
  signedIn,
}) => {
  const { user } = await member(api);
  await openNodes(page, signedIn, user);
  await openDialog(page);
  expect(await optionsOf(page, kindSelect(page))).toEqual([messages.nodes.kinds.personal]);
});

test("8E-14 an installation admin is offered personal and shared", async ({
  page,
  admin,
  signedIn,
}) => {
  await openNodes(page, signedIn, admin);
  await openDialog(page);
  expect(await optionsOf(page, kindSelect(page))).toEqual([
    messages.nodes.kinds.personal,
    messages.nodes.kinds.shared,
  ]);
});

for (const who of ["a user", "an installation admin"] as const) {
  test(`8E-15 ${who} with no organization is told what to do and can send no request`, async ({
    page,
    api,
    signedIn,
  }) => {
    const isAdmin = who === "an installation admin";
    const user = isAdmin ? await createAdminAccount() : await api.createUser();
    const requests = watchRequests(page);
    await openNodes(page, signedIn, user);
    await openDialog(page);
    await expect(
      dialogOf(page).getByText(isAdmin ? t.noOrganizationAdmin : t.noOrganizationMember),
    ).toBeVisible();
    await expect(submitButton(page)).toHaveCount(0);
    await expect(dialogOf(page).locator("form")).toHaveCount(0);
    await expect(dialogOf(page).getByRole("button")).toHaveText([messages.form.cancel]);
    await page.keyboard.press("Enter");
    await requests.settled();
    expect(requests.seen.posts).toBe(0);
  });
}

test("8E-16 the chosen organization and kind are sent, and the token is shown with its terms @engines", async ({
  page,
  api,
  signedIn,
}) => {
  const account = await createAdminAccount();
  const orgs = [await api.createOrganization(), await api.createOrganization()];
  for (const org of orgs) await api.setMember("organizations", org.id, account.id, "viewer");
  await openNodes(page, signedIn, account);
  await openDialog(page);
  await choose(page, organizationSelect(page), orgs[1]!.name);
  await choose(page, kindSelect(page), messages.nodes.kinds.shared);
  const sent = page.waitForRequest((r) => new URL(r.url()).pathname === ENROLL_API);
  const { token, expiresAt } = await createToken(page);
  expect((await sent).postDataJSON()).toEqual({ kind: "shared", organizationId: orgs[1]!.id });

  // The token view names what was sent: the kind and the organization.
  await expect(
    dialogOf(page).getByText(`${messages.nodes.kinds.shared} · ${orgs[1]!.name}`, { exact: true }),
  ).toBeVisible();
  expect(await fieldHolds(page, token), "the field holds the token").toBe(true);
  await expect(tokenField(page)).toHaveAttribute("readonly", "");
  const when = await page.evaluate(
    (at) =>
      new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(
        new Date(at),
      ),
    expiresAt,
  );
  await expect(tokenField(page)).toHaveAccessibleDescription(`It works once and expires ${when}.`);
  await expect(dialogOf(page)).toContainText(
    "Closing this dialog loses the token. The token stays valid until it is used or expires.",
  );
  // Once: nowhere but in that field.
  expect(
    await page.evaluate((v) => document.body.innerText.includes(v), token),
    "the token is also in the page text",
  ).toBe(false);
});

test("8E-16 with exactly one organization it is preselected", async ({ page, api, signedIn }) => {
  const { user, orgs } = await member(api);
  await openNodes(page, signedIn, user);
  await openDialog(page);
  await expect(organizationSelect(page)).toContainText(orgs[0]!.name);
});

test("8E-16 with two organizations none is preselected and nothing is sent without a choice", async ({
  page,
  api,
  signedIn,
}) => {
  const { user } = await member(api, 2);
  const requests = watchRequests(page);
  await openNodes(page, signedIn, user);
  await openDialog(page);
  await expect(organizationSelect(page)).toContainText(t.organizationPlaceholder);
  await submitButton(page).click();
  await expect(dialogOf(page).getByRole("alert")).toHaveText(t.chooseOrganization);
  await requests.settled();
  expect(requests.seen.posts).toBe(0);
});

// An empty organization list is asked for again when the dialog is opened.
test("8E-15 an organization joined after the page was opened is offered when the dialog opens again", async ({
  page,
  api,
  signedIn,
}) => {
  const user = await api.createUser();
  await openNodes(page, signedIn, user);
  await openDialog(page);
  await expect(dialogOf(page).getByText(t.noOrganizationMember)).toBeVisible();
  await dialogOf(page).getByRole("button", { name: messages.form.cancel }).click();
  await expect(dialogOf(page)).toHaveCount(0);

  const joined = await api.createOrganization();
  await api.setMember("organizations", joined.id, user.id, "viewer");
  await openDialog(page);
  await expect(organizationSelect(page)).toContainText(joined.name);
});

// Asked for by the EM. The page asks again only when the list it holds is empty.
test("8E-16 with one organization at page load, one joined later is offered when the dialog opens again", async ({
  page,
  api,
  signedIn,
}) => {
  const { user, orgs } = await member(api);
  await openNodes(page, signedIn, user);
  await openDialog(page);
  expect(await optionsOf(page, organizationSelect(page))).toEqual([orgs[0]!.name]);
  await dialogOf(page).getByRole("button", { name: messages.form.cancel }).click();
  await expect(dialogOf(page)).toHaveCount(0);

  const joined = await api.createOrganization();
  await api.setMember("organizations", joined.id, user.id, "viewer");
  await openDialog(page);
  await organizationSelect(page).click();
  await expect(page.getByRole("option", { name: joined.name, exact: true })).toBeVisible();
});

test("8E-17 the instructions give wb-daemon enroll with no part of the token and say standard input @engines", async ({
  page,
  api,
  signedIn,
}) => {
  const { user } = await member(api);
  await openNodes(page, signedIn, user);
  await openDialog(page);
  const { token } = await createToken(page);
  await expect(dialogOf(page).locator("code")).toHaveText("wb-daemon enroll");
  await expect(dialogOf(page)).toContainText(
    "Paste the token when asked. Give it on standard input only, never as a command argument.",
  );
  const inText = await dialogOf(page).evaluate(
    (el, value) =>
      value
        .split(".")
        .slice(1)
        .some((part) => el.textContent?.includes(part)),
    token,
  );
  expect(inText, "a part of the token is in the text of the dialog").toBe(false);
});

test("8E-18 the token given to wb-daemon enroll on stdin registers a node that appears in the list", async ({
  page,
  api,
  signedIn,
}) => {
  const { user, orgs } = await member(api);
  await openNodes(page, signedIn, user);
  await openDialog(page);
  const { token } = await createToken(page);
  enrollDaemon(token);
  await dialogOf(page).getByRole("button", { name: t.close }).click();
  await expect(grid(page).getByRole("rowheader")).toHaveCount(1, { timeout: 15_000 });
  await expect(grid(page).getByRole("gridcell").nth(0)).toHaveText(messages.nodes.kinds.personal);
  await expect(grid(page).getByRole("gridcell").nth(1)).toHaveText(orgs[0]!.name);
});

for (const way of ["Close", "Escape"] as const) {
  test(`8E-19 after ${way} the token is nowhere in the page and reopening starts an empty form`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, orgs } = await member(api, 2);
    await openNodes(page, signedIn, user);
    await openDialog(page);
    await choose(page, organizationSelect(page), orgs[1]!.name);
    const { token } = await createToken(page);
    expect(await tokenInPage(page, token), "the check sees the token while shown").toBe(true);
    if (way === "Close") await dialogOf(page).getByRole("button", { name: t.close }).click();
    else await page.keyboard.press("Escape");
    await expect(dialogOf(page)).toHaveCount(0);
    expect(await tokenInPage(page, token)).toBe(false);

    await openDialog(page);
    await expect(tokenField(page)).toHaveCount(0);
    await expect(organizationSelect(page)).toContainText(t.organizationPlaceholder);
    await expect(submitButton(page)).toBeVisible();
    expect(await tokenInPage(page, token)).toBe(false);
  });
}

// 8E-20 to 8E-23: where the token must not be, and the request -------------------------------

/**
 * Which places of the page hold `secret`. The query client is module state, so it is taken from
 * the props of its provider in the React tree; not finding it is an error, never "not there".
 */
function holders(page: Page, secret: string): Promise<Record<string, boolean>> {
  return page.evaluate((value) => {
    interface Fiber {
      memoizedProps?: { client?: Client };
      child?: Fiber;
      sibling?: Fiber;
    }
    interface Client {
      getQueryCache(): { getAll(): { queryKey: unknown; state: unknown }[] };
      getMutationCache(): { getAll(): { options: unknown; state: unknown }[] };
    }
    const root = document.getElementById("root") as unknown as Record<string, Fiber>;
    const key = Object.keys(root).find((k) => k.startsWith("__reactContainer"));
    const queue: Fiber[] = key ? [root[key]!] : [];
    let client: Client | undefined;
    while (queue.length > 0 && client === undefined) {
      const fiber = queue.pop()!;
      if (fiber.memoizedProps?.client?.getQueryCache) client = fiber.memoizedProps.client;
      if (fiber.child) queue.push(fiber.child);
      if (fiber.sibling) queue.push(fiber.sibling);
    }
    if (client === undefined) throw new Error("the query client was not found");
    const has = (x: unknown) => (JSON.stringify(x) ?? "").includes(value);
    return {
      url: decodeURIComponent(location.href).includes(value),
      historyState: has(history.state),
      localStorage: has(Object.entries(localStorage)),
      sessionStorage: has(Object.entries(sessionStorage)),
      cookie: document.cookie.includes(value),
      queryCache: has(
        client
          .getQueryCache()
          .getAll()
          .map((q) => [q.queryKey, q.state]),
      ),
      mutationCache: has(
        client
          .getMutationCache()
          .getAll()
          .map((m) => [m.options, m.state]),
      ),
    };
  }, secret);
}

test("8E-20 no URL, history state, storage, query cache or console holds the token @engines", async ({
  page,
  api,
  signedIn,
}) => {
  const urls: string[] = [];
  const logs: string[] = [];
  page.on("request", (r) => urls.push(r.url()));
  page.on("framenavigated", (f) => urls.push(f.url()));
  page.on("console", (m) => logs.push(m.text()));
  page.on("pageerror", (e) => logs.push(e.message));
  const { user } = await member(api);
  await openNodes(page, signedIn, user);
  await openDialog(page);
  const { token } = await createToken(page);
  await dialogOf(page).getByRole("button", { name: t.close }).click();
  await expect(dialogOf(page)).toHaveCount(0);

  const secret = token.split(".").at(-1)!;
  const nowhere = {
    url: false,
    historyState: false,
    localStorage: false,
    sessionStorage: false,
    cookie: false,
    queryCache: false,
    mutationCache: false,
  };
  expect(await holders(page, token)).toEqual(nowhere);
  expect(await holders(page, secret)).toEqual(nowhere);
  const leaked = (lines: string[]) =>
    lines.some((line) => line.includes(token) || line.includes(secret));
  expect(leaked(urls), "the token is in a URL").toBe(false);
  expect(leaked(logs), "the token is in the console").toBe(false);

  // The same checks find a value that is there: they can fail.
  const marker = `planted-${unique()}`;
  await page.evaluate((value) => {
    localStorage.setItem("wb-test", value);
    sessionStorage.setItem("wb-test", value);
    document.cookie = `wb_test=${value}`;
    history.replaceState({ value }, "", `/nodes#${value}`);
    console.log(value);
    const root = document.getElementById("root") as unknown as Record<string, unknown>;
    const stack = [root[Object.keys(root).find((k) => k.startsWith("__reactContainer"))!]];
    while (stack.length > 0) {
      const fiber = stack.pop() as {
        memoizedProps?: { client?: unknown };
        child?: unknown;
        sibling?: unknown;
      };
      const client = fiber.memoizedProps?.client as
        | {
            setQueryData?: (key: string[], data: string) => void;
            getMutationCache(): { build(c: unknown, o: unknown): unknown };
          }
        | undefined;
      if (client?.setQueryData) {
        client.setQueryData(["planted"], value);
        client.getMutationCache().build(client, { mutationKey: [value] });
        return;
      }
      if (fiber.child) stack.push(fiber.child);
      if (fiber.sibling) stack.push(fiber.sibling);
    }
  }, marker);
  expect(await holders(page, marker)).toEqual({
    url: true,
    historyState: true,
    localStorage: true,
    sessionStorage: true,
    cookie: true,
    queryCache: true,
    mutationCache: true,
  });
  await expect.poll(() => logs.includes(marker)).toBe(true);
});

test("8E-21 a sign-out in another tab shows the login page without the token @engines", async ({
  page,
  context,
  api,
  signedIn,
}) => {
  const { user } = await member(api);
  await openNodes(page, signedIn, user);
  await openDialog(page);
  const { token } = await createToken(page);
  const other = await context.newPage();
  await other.goto("/");
  await signOutButton(other).click();
  await expect(page.getByRole("heading", { level: 1, name: messages.login.title })).toBeVisible();
  await expect(dialogOf(page)).toHaveCount(0);
  expect(await tokenInPage(page, token)).toBe(false);
});

// A failed premise is not the result under test: the order the test needs did not happen. The hold
// is measured in Chromium and WebKit; only the hosted run has Firefox.
const PREMISE =
  "PREMISE, not the result under test (holding timers and MessagePort is measured in Chromium and WebKit only; check the hold in this browser first)";

// The second user's /me is answered before React renders anything: the order in which the guard
// sees one user replaced by another with nothing in between. How fast /me is decides it by itself
// only by luck, so the rendering is held and both sides of the premise are checked.
for (const events of ["a sign-in", "a sign-out and a sign-in", "a 401 and a sign-in"] as const) {
  test(`8E-21 ${events} as another user in another tab, handled before React renders, drops the token and the first user's name @engines`, async ({
    page,
    context,
    api,
    signedIn,
  }) => {
    // An installation admin with one organization of their own, so that a token can be made.
    const first = await createAdminAccount();
    const firstOrg = await api.createOrganization();
    await api.setMember("organizations", firstOrg.id, first.id, "viewer");
    const { user: second, orgs } = await member(api);
    await canHoldRendering(page);
    await openNodes(page, signedIn, first);
    await openDialog(page);
    const { token } = await createToken(page);
    const firstHeader = page.getByText(messages.header.signedInAs(first.displayName));

    await holding(page, (h) => h.hold());
    if (events === "a 401 and a sign-in") {
      // The next background refresh (within 10 s) learns that the session ended.
      await page.route(
        (url) => url.pathname === NODES_API,
        failWith(401, "auth.unauthenticated", "req-8e21"),
        { times: 1 },
      );
      await expect
        .poll(() => holding(page, (h) => h.cachedUser()), {
          message: `${PREMISE}: the 401 emptied the cache`,
          timeout: 15_000,
        })
        .toBeUndefined();
    }
    if (events === "a sign-out and a sign-in") {
      const other = await context.newPage();
      await other.goto("/");
      await signOutButton(other).click();
      await expect(
        other.getByRole("heading", { level: 1, name: messages.login.title }),
      ).toBeVisible();
      await other.close();
    }
    await signInInAnotherTab(context, signedIn, second);

    // The premise: the page has the second user's /me and has rendered nothing of it.
    await expect
      .poll(() => holding(page, (h) => h.cachedUser()), {
        message: `${PREMISE}: the cache holds the second user`,
      })
      .toBe(second.id);
    await expect(firstHeader, `${PREMISE}: nothing of the second user is rendered yet`).toHaveCount(
      1,
    );
    await expect(dialogOf(page), `${PREMISE}: the dialog is still rendered`).toHaveCount(1);
    await holding(page, (h) => h.release());

    await expect(page.getByText(messages.header.signedInAs(second.displayName))).toBeVisible();
    expect(
      await holding(page, (h) => h.gap),
      `${PREMISE}: no render between the two users took the signed-in page away`,
    ).toBe(false);
    await expect(dialogOf(page)).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText(first.displayName);
    await expect(page.locator("body")).not.toContainText(firstOrg.name);
    expect(await tokenInPage(page, token), "the first user's token is still in the page").toBe(
      false,
    );
    // The dialog is the second user's: their one organization, and no shared kind.
    await openDialog(page);
    await expect(organizationSelect(page)).toContainText(orgs[0]!.name);
    expect(await optionsOf(page, kindSelect(page))).toEqual([messages.nodes.kinds.personal]);
  });
}

// The slow order (/me is kept back until the page has rendered the empty state), and the same user
// signing in again, on either timing.
for (const [who, order] of [
  ["another user", "after the empty state is rendered"],
  ["the same user", "after the empty state is rendered"],
  ["the same user", "handled before React renders"],
] as const) {
  test(`8E-21 a sign-in as ${who} in another tab, ${order}, drops the dialog and the token @engines`, async ({
    page,
    context,
    api,
    signedIn,
  }) => {
    const { user } = await member(api);
    const next = who === "the same user" ? user : (await member(api)).user;
    const held = order === "handled before React renders";
    await canHoldRendering(page);
    await openNodes(page, signedIn, user);
    await openDialog(page);
    const { token } = await createToken(page);
    const header = page.getByText(messages.header.signedInAs(user.displayName));

    let release = () => {};
    if (held) await holding(page, (h) => h.hold());
    else release = await hold(page, "/api/v1/me");
    await signInInAnotherTab(context, signedIn, next);
    if (held) {
      await expect
        .poll(() => holding(page, (h) => h.answeredSinceHold()), {
          message: `${PREMISE}: /me was answered again`,
        })
        .toBe(true);
      await expect(dialogOf(page), `${PREMISE}: the dialog is still rendered`).toHaveCount(1);
      await holding(page, (h) => h.release());
    } else {
      await expect(header, "premise: the empty state is rendered").toHaveCount(0);
      release();
    }

    await expect(page.getByText(messages.header.signedInAs(next.displayName))).toBeVisible();
    if (held) {
      expect(
        await holding(page, (h) => h.gap),
        `${PREMISE}: no render took the signed-in page away`,
      ).toBe(false);
    }
    await expect(dialogOf(page)).toHaveCount(0);
    if (next !== user) await expect(page.locator("body")).not.toContainText(user.displayName);
    expect(await tokenInPage(page, token), "the token is still in the page").toBe(false);
  });
}

test("8E-16 a failed reload of the organizations shows an alert with Retry above a form that stays usable @engines", async ({
  page,
  api,
  signedIn,
}) => {
  const { user, orgs } = await member(api);
  await openNodes(page, signedIn, user);
  await openDialog(page);
  await dialogOf(page).getByRole("button", { name: messages.form.cancel }).click();
  await expect(dialogOf(page)).toHaveCount(0);

  // From here the first page says there is a second one, and the second one fails.
  let fail = true;
  await stub(page, "/api/v1/organizations", "GET", async (route) => {
    if (!new URL(route.request().url()).searchParams.has("cursor")) {
      const answer = await route.fetch();
      await route.fulfill({
        response: answer,
        json: { ...((await answer.json()) as object), nextCursor: "page-2" },
      });
    } else if (fail) await failWith(500, "internal.error", "req-8e16")(route);
    else await route.fulfill({ json: { items: [] } });
  });
  await openDialog(page);
  const alert = dialogOf(page).getByRole("alert");
  const retry = dialogOf(page).getByRole("button", { name: messages.state.retry });
  await expect(alert).toHaveText(messages.errors.generic("req-8e16"));
  await expect(retry).toBeVisible();
  await expect(organizationSelect(page)).toContainText(orgs[0]!.name);
  await expect(submitButton(page)).toBeVisible();
  const top = async (of: Locator) => (await of.boundingBox())!.y;
  expect(await top(alert)).toBeLessThan(await top(organizationSelect(page)));

  fail = false;
  // By keyboard: the button holds the focus when it goes away with its alert. (A click does not
  // focus a button in WebKit, so it would prove nothing.)
  await tabTo(page, retry);
  await page.keyboard.press("Enter");
  await expect(alert).toHaveCount(0);
  await expect(retry).toHaveCount(0);
  await expect(submitButton(page)).toBeVisible();
  // At once, not polled: without the move to the dialog, WebKit has the focus on <body> here and
  // gets it back only later.
  expect(await focusInDialog(page), "focus left the dialog").toBe(true);
  await page.keyboard.press("Escape");
  await expect(dialogOf(page)).toHaveCount(0);
});

for (const way of ["a double click", "two presses of Enter"] as const) {
  test(`8E-22 ${way} on submit sends exactly one request, and the selects wait`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user } = await member(api);
    const requests = watchRequests(page);
    await openNodes(page, signedIn, user);
    await openDialog(page);
    const release = await hold(page, ENROLL_API, "POST");
    const answered = page.waitForResponse((r) => new URL(r.url()).pathname === ENROLL_API);
    if (way === "a double click") await submitButton(page).dblclick();
    else {
      await submitButton(page).focus();
      await page.keyboard.press("Enter");
      await page.keyboard.press("Enter");
    }
    await expect.poll(() => requests.seen.posts).toBeGreaterThan(0);
    await expect(organizationSelect(page)).toBeDisabled();
    await expect(kindSelect(page)).toBeDisabled();
    release();
    seedToken(((await (await answered).json()) as { token: string }).token);
    await expect(tokenField(page)).toBeVisible();
    await requests.settled();
    expect(requests.seen.posts).toBe(1);
  });
}

for (const [status, code, text] of [
  [403, "auth.forbidden", messages.errors["auth.forbidden"]],
  [404, "not_found", messages.errors.not_found],
  [500, "internal.error", messages.errors.generic("req-8e23")],
] as const) {
  test(`8E-23 a ${String(status)} answer shows one alert and no token`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user } = await member(api);
    await openNodes(page, signedIn, user);
    await openDialog(page);
    await stub(page, ENROLL_API, "POST", failWith(status, code, "req-8e23"));
    await submitButton(page).click();
    await expect(dialogOf(page).getByRole("alert")).toHaveText(text);
    await expect(page.getByRole("alert")).toHaveCount(1);
    await expect(tokenField(page)).toHaveCount(0);
    await expect(submitButton(page)).toBeVisible();
  });
}

// 8E-36 to 8E-43: accessibility and client security ------------------------------------------

async function axeViolations(page: Page): Promise<string[]> {
  // The Page type of @axe-core/playwright is of a newer playwright-core; see a11y.spec.ts.
  const forAxe = page as unknown as ConstructorParameters<typeof AxeBuilder>[0]["page"];
  const result = await new AxeBuilder({ page: forAxe })
    .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
    .analyze();
  return result.violations.map((v) => `${v.id}: ${JSON.stringify(v.nodes[0]?.target)}`);
}

for (const state of ["loading", "empty", "error", "data"] as const) {
  test(`8E-36 the page in the ${state} state has no axe violation`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, orgs } = await member(api);
    if (state === "data") seedNodes({ organizationId: orgs[0]!.id, names: [`axe-${unique()}`] });
    await openAs(page, signedIn, user);
    let release = () => {};
    if (state === "loading") release = await hold(page, NODES_API);
    if (state === "error")
      await stub(page, NODES_API, "GET", failWith(500, "internal.error", "req-8e36"));
    await page.goto("/nodes");
    const shown = {
      loading: region(page).getByRole("status"),
      empty: region(page).getByText(messages.nodes.empty),
      error: region(page).getByRole("alert"),
      data: grid(page),
    }[state];
    await expect(shown).toBeVisible();
    expect(await axeViolations(page)).toEqual([]);
    release();
  });
}

for (const state of ["form", "list of kinds", "error", "token", "no organization"] as const) {
  test(`8E-36 the token dialog with the ${state} has no axe violation`, async ({
    page,
    api,
    signedIn,
  }) => {
    const user = state === "no organization" ? await api.createUser() : (await member(api)).user;
    await openNodes(page, signedIn, user);
    await openDialog(page);
    if (state === "form") await expect(submitButton(page)).toBeVisible();
    if (state === "no organization")
      await expect(dialogOf(page).getByText(t.noOrganizationMember)).toBeVisible();
    if (state === "list of kinds") {
      await kindSelect(page).click();
      await expect(page.getByRole("option").first()).toBeVisible();
    }
    if (state === "error") {
      await stub(page, ENROLL_API, "POST", failWith(403, "auth.forbidden", "req-8e36"));
      await submitButton(page).click();
      await expect(dialogOf(page).getByRole("alert")).toBeVisible();
    }
    if (state === "token") await createToken(page);
    expect(await axeViolations(page)).toEqual([]);
  });
}

test("8E-37 a token is created with the keyboard only @engines", async ({
  page,
  api,
  signedIn,
}) => {
  const { user } = await member(api, 2);
  await openNodes(page, signedIn, user);
  await tabTo(page, opener(page));
  await page.keyboard.press("Enter");
  await expect(dialogOf(page)).toBeVisible();
  await tabTo(page, organizationSelect(page));
  await page.keyboard.press("Enter");
  await expect(page.getByRole("option").first()).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("option")).toHaveCount(0);
  await expect(organizationSelect(page)).not.toContainText(t.organizationPlaceholder);
  await tabTo(page, submitButton(page));
  const answered = page.waitForResponse((r) => new URL(r.url()).pathname === ENROLL_API);
  await page.keyboard.press("Enter");
  seedToken(((await (await answered).json()) as { token: string }).token);
  await expect(tokenField(page)).toBeFocused();
  await tabTo(page, dialogOf(page).getByRole("button", { name: t.close }));
  await page.keyboard.press("Enter");
  await expect(dialogOf(page)).toHaveCount(0);
  await expect(opener(page)).toBeFocused();
});

for (const state of ["form", "token"] as const) {
  test(`8E-38 Escape closes the ${state} dialog opened by keyboard and returns the focus @engines`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user } = await member(api);
    await openNodes(page, signedIn, user);
    await tabTo(page, opener(page));
    await page.keyboard.press("Enter");
    await expect(dialogOf(page)).toBeVisible();
    if (state === "token") await createToken(page);
    // An outside click does not lose the dialog (the token is shown once).
    await page.mouse.click(5, 5);
    await expect.poll(() => focusInDialog(page)).toBe(true);
    await expect(dialogOf(page)).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialogOf(page)).toHaveCount(0);
    await expect(opener(page)).toBeFocused();
  });
}

test("8E-40 a created token is announced in a polite live region, without the token", async ({
  page,
  api,
  signedIn,
}) => {
  const { user } = await member(api);
  await openNodes(page, signedIn, user);
  await expect(liveRegion(page)).toHaveText("");
  await openDialog(page);
  const { token } = await createToken(page);
  // Behind a modal the page's region is inert: the dialog's own status speaks.
  await expect(dialogOf(page).getByRole("status")).toHaveText("Enrollment token created.");
  await expect(liveRegion(page)).toHaveText("Enrollment token created.");
  await expect(liveRegion(page)).toHaveAttribute("aria-live", "polite");
  const inRegions = await page.evaluate(
    (value) =>
      Array.from(document.querySelectorAll('[aria-live], [role="status"], [role="alert"]')).some(
        (el) =>
          value
            .split(".")
            .slice(1)
            .some((part) => el.textContent?.includes(part)),
      ),
    token,
  );
  expect(inRegions, "a live region holds the token").toBe(false);
});

/**
 * CSP violations and CSP console errors of a page. WebKit reports `style-src-attr inline` for every
 * `<select>` element, also one with no attribute at all on a page with no script of the app (the
 * test below proves it); React Aria's Select renders a hidden one. Only that report is set aside:
 * WebKit, directive `style-src-attr`, on a SELECT that carries no `style` attribute, and WebKit's
 * console line for a refused inline style. That line names no element, so the event is what tells
 * an inline style of the app from the report of the engine. Chromium sets nothing aside.
 */
async function watchCsp(page: Page, engine: string) {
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

test("8E-41 the page and the dialog raise no CSP violation and stay on their origin @engines", async ({
  page,
  api,
  signedIn,
  baseURL,
  browserName,
}) => {
  const violations = await watchCsp(page, browserName);
  const origin = new URL(baseURL ?? "").origin;
  const foreign: string[] = [];
  page.on("request", (r) => {
    if (new URL(r.url()).origin !== origin) foreign.push(new URL(r.url()).protocol);
  });
  const { user, orgs } = await member(api);
  seedNodes({ organizationId: orgs[0]!.id, names: [`csp-${unique()}`] });
  await openNodes(page, signedIn, user);
  await expect(grid(page)).toBeVisible();
  await openDialog(page);
  await optionsOf(page, organizationSelect(page));
  await optionsOf(page, kindSelect(page));
  await createToken(page);
  await dialogOf(page).getByRole("button", { name: t.close }).click();
  await openDialog(page);
  await page.keyboard.press("Escape");
  await page.waitForLoadState("networkidle");
  expect(violations()).toEqual([]);
  expect(foreign, "requests to another origin").toEqual([]);

  // The watcher does report real violations, also on a select.
  await page.evaluate(() => {
    document.body.insertAdjacentHTML(
      "beforeend",
      '<p style="color: red">x</p><select style="color: red"></select>',
    );
  });
  // WebKit adds its own report for the styled select, so this counts targets, not reports.
  await expect
    .poll(() => [...new Set(violations().filter((v) => v.startsWith("style-src-attr")))].sort())
    .toEqual(["style-src-attr inline on P", "style-src-attr inline on SELECT"]);

  // Another CSP error is reported by both halves, the console one included.
  await page.evaluate(() => {
    document.body.insertAdjacentHTML("beforeend", '<img src="http://other.invalid/x" alt="">');
  });
  await expect
    .poll(() =>
      violations()
        .filter((v) => v.includes("other.invalid"))
        .map((v) => v.split(" ")[0]),
    )
    .toEqual(expect.arrayContaining(["img-src", "console"]));
});

test("8E-41 control: WebKit alone reports a style violation for a bare select @engines", async ({
  page,
  browserName,
}) => {
  const csp = (await page.request.get("/login")).headers()["content-security-policy"] ?? "";
  expect(csp).toContain("default-src 'self'");
  await page.addInitScript(() => {
    const w = window as unknown as { wbSeen: string[] };
    w.wbSeen = [];
    document.addEventListener("securitypolicyviolation", (e) => w.wbSeen.push(e.violatedDirective));
  });
  await stub(page, "/csp-control", "GET", (route) =>
    route.fulfill({
      contentType: "text/html",
      headers: { "content-security-policy": csp },
      body: "<!doctype html><select><option>a</option></select>",
    }),
  );
  await page.goto("/csp-control");
  const seen = () => page.evaluate(() => (window as unknown as { wbSeen: string[] }).wbSeen);
  // Measured on macOS. WebKit on Linux has not been measured, so there it may also be silent.
  if (browserName !== "webkit") expect(await seen()).toEqual([]);
  else if (process.platform === "darwin") await expect.poll(seen).toEqual(["style-src-attr"]);
  else expect([[], ["style-src-attr"]]).toContainEqual(await seen());
});

const BIDI = "\u061c\u200e\u200f\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069";
const escaped = (text: string) =>
  Array.from(
    text,
    (c) => `\\u{${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}}`,
  ).join("");
// Soft hyphen, joiners, word joiner, byte order mark and a tag character: they show as nothing.
const INVISIBLE = "\u00ad\u034f\u200b\u200c\u200d\u2060\ufeff\u{e0041}";

for (const [what, raw, shown] of [
  [
    "markup",
    '<img src="x" onerror="window.wbPwned=1"><b>bold</b>',
    '<img src="x" onerror="window.wbPwned=1"><b>bold</b>',
  ],
  ["bidirectional controls", `a${BIDI}b`, `a${escaped(BIDI)}b`],
  ["invisible characters", `a${INVISIBLE}b`, `a${escaped(INVISIBLE)}b`],
  [
    "control characters",
    "a\u0001\u0007\t\n\r\u001b\u007f\u009bb",
    `a${escaped("\u0001\u0007\t\n\r\u001b\u007f\u009b")}b`,
  ],
] as const) {
  test(`8E-42 a node name holding ${what} is shown as text`, async ({ page, api, signedIn }) => {
    const { user, orgs } = await member(api);
    const suffix = unique();
    seedNodes({ organizationId: orgs[0]!.id, names: [raw + suffix] });
    await openNodes(page, signedIn, user);
    const header = grid(page).getByRole("rowheader");
    await expect(header).toHaveCount(1);
    expect(await header.textContent()).toBe(shown + suffix);
    await expect(header.locator("*")).toHaveCount(0);
    expect(await page.evaluate(() => (window as { wbPwned?: number }).wbPwned)).toBeUndefined();
    // Nothing of the table carries a raw character, attributes included.
    const rawLeft = await grid(page).evaluate(
      (el, hidden) => Array.from(hidden).some((c) => el.outerHTML.includes(c)),
      what === "markup" ? "" : raw.slice(1, -1).replace(/[\t\n\r]/g, ""),
    );
    expect(rawLeft, "a hidden character is in the table").toBe(false);
  });
}

const noPageScroll = (page: Page) =>
  page.evaluate(() => {
    const e = document.documentElement;
    return e.scrollWidth <= e.clientWidth;
  });

test("8E-43 a 255 character node name makes no horizontal page scroll at 320 px @engines", async ({
  page,
  api,
  signedIn,
}) => {
  await page.setViewportSize({ width: 320, height: 640 });
  const { user, orgs } = await member(api);
  const name = unique().padEnd(255, "W");
  seedNodes({ organizationId: orgs[0]!.id, names: [name] });
  await openNodes(page, signedIn, user);
  await expect(rowHeader(page, name)).toBeVisible();
  expect(await noPageScroll(page), "page").toBe(true);
  await openDialog(page);
  expect(await noPageScroll(page), "form dialog").toBe(true);
  await createToken(page);
  expect(await noPageScroll(page), "token dialog").toBe(true);
});
