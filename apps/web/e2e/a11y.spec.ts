// WB-005 5A-54 to 5A-61: accessibility (axe with the WCAG 2.0, 2.1 and 2.2 A and AA rule sets,
// keyboard, headings, live region) and client security (origins, font, CSP). The first test is the
// axe probe of the tasks file 2.7: if axe is blocked by the CSP it fails here, and the fallback
// (tag the 5A-54 tests @axe, drop the probe) is the one change allowed; 5A-61 never changes.
import AxeBuilder from "@axe-core/playwright";
import type { Locator, Page, Route } from "@playwright/test";
import { messages } from "../src/messages";
import { newPassword, unique, type Credentials } from "./support/api";
import { expect, test } from "./support/fixtures";
import {
  type Data,
  type SignedIn,
  hold,
  liveRegion,
  openAs,
  seedTree,
  signOutButton,
} from "./support/ui";

declare global {
  interface Window {
    __csp?: string[];
    wbCsp?: (violation: string) => void;
  }
}

// @axe-core/playwright takes the Page type of the top-level playwright-core (1.66), while
// @playwright/test 1.64 nests its own (1.64). The calls axe makes are the same in both (it never
// imports playwright at run time), so only the type is bridged.
const forAxe = (page: Page) =>
  page as unknown as ConstructorParameters<typeof AxeBuilder>[0]["page"];

const WCAG_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

const loginHeading = (page: Page) =>
  page.getByRole("heading", { level: 1, name: messages.login.title });
const regionOf = (page: Page, title: string) =>
  page.getByRole("region", { name: title, exact: true });

/** Presses Tab until `target` has the focus (a keyboard user's way to a control). */
async function tabTo(page: Page, target: Locator) {
  for (let n = 0; n < 80; n += 1) {
    if (await target.evaluate((el) => el === document.activeElement)) return;
    await page.keyboard.press("Tab");
  }
  throw new Error("the control was not reached by Tab in 80 presses");
}

// The probe -----------------------------------------------------------------------------------

test("5A-54 probe: axe runs under the CSP", async ({ page }) => {
  await page.addInitScript(() => {
    window.__csp = [];
    document.addEventListener("securitypolicyviolation", (e) => {
      window.__csp?.push(e.violatedDirective);
    });
  });
  await page.goto("/login");
  const r = await new AxeBuilder({ page: forAxe(page) }).withTags(WCAG_TAGS).analyze();
  expect(r.passes.length).toBeGreaterThan(0);
  expect(await page.evaluate(() => window.__csp)).toEqual([]);
});

// 5A-54: axe per screen and state -----------------------------------------------------------

async function axeViolations(page: Page): Promise<string[]> {
  const result = await new AxeBuilder({ page: forAxe(page) }).withTags(WCAG_TAGS).analyze();
  return result.violations.map(
    (v) =>
      `${v.id} x${String(v.nodes.length)}: ${v.nodes
        .slice(0, 3)
        .map((n) => JSON.stringify(n.target))
        .join(" ")}`,
  );
}

async function answer(page: Page, pathname: string, response: (route: Route) => Promise<void>) {
  await page.route((url) => url.pathname === pathname, response);
}

const emptyPage = async (route: Route) => {
  if (route.request().method() !== "GET") await route.fallback();
  else await route.fulfill({ json: { items: [] } });
};
const failedAnswer = async (route: Route) => {
  if (route.request().method() !== "GET") {
    await route.fallback();
    return;
  }
  await route.fulfill({
    status: 500,
    headers: { "content-type": "application/json", "x-request-id": "req-5a54" },
    body: JSON.stringify({ error: { code: "internal.error", message: "stubbed failure" } }),
  });
};

interface ListScreen {
  apiPath: string;
  open: (page: Page) => Promise<void>;
  region: (page: Page) => Locator;
  rows: (page: Page) => Locator;
  empty: string;
}

function listScreens(d: Data): Record<string, ListScreen> {
  const orgUrl = `/organizations/${d.org.id}`;
  const goto = (url: string) => async (page: Page) => {
    await page.goto(url);
  };
  const picker = (p: Page) => p.getByRole("dialog", { name: messages.members.add });
  return {
    organizations: {
      apiPath: "/api/v1/organizations",
      open: goto("/"),
      region: (p) => regionOf(p, messages.org.listTitle),
      rows: (p) => regionOf(p, messages.org.listTitle).getByRole("listitem"),
      empty: messages.org.emptyAdmin,
    },
    organization: {
      apiPath: `/api/v1/organizations/${d.org.id}/workspaces`,
      open: goto(orgUrl),
      region: (p) => regionOf(p, messages.ws.listTitle),
      rows: (p) => regionOf(p, messages.ws.listTitle).getByRole("listitem"),
      empty: messages.ws.empty,
    },
    workspace: {
      apiPath: `/api/v1/workspaces/${d.ws.id}/projects`,
      open: goto(`${orgUrl}/workspaces/${d.ws.id}`),
      region: (p) => regionOf(p, messages.project.listTitle),
      rows: (p) => regionOf(p, messages.project.listTitle).getByRole("listitem"),
      empty: messages.project.empty,
    },
    "organization members": {
      apiPath: `/api/v1/organizations/${d.org.id}/members`,
      open: goto(`${orgUrl}/members`),
      region: (p) => regionOf(p, messages.members.listTitle),
      rows: (p) => regionOf(p, messages.members.listTitle).getByRole("rowheader"),
      empty: messages.members.emptyAdmin,
    },
    "member picker": {
      apiPath: "/api/v1/users",
      open: async (p) => {
        await p.goto(`${orgUrl}/members`);
        await p.getByRole("button", { name: messages.members.add }).click();
      },
      region: (p) =>
        picker(p).getByRole("region", { name: messages.members.pickerTitle, exact: true }),
      rows: (p) => picker(p).getByRole("rowheader"),
      empty: messages.members.pickerEmpty,
    },
    "workspace members": {
      apiPath: `/api/v1/workspaces/${d.ws.id}/members`,
      open: goto(`${orgUrl}/workspaces/${d.ws.id}/members`),
      region: (p) => regionOf(p, messages.members.listTitle),
      rows: (p) => regionOf(p, messages.members.listTitle).getByRole("rowheader"),
      empty: messages.members.emptyAdmin,
    },
    "project members": {
      apiPath: `/api/v1/projects/${d.project.id}/members`,
      open: goto(`/projects/${d.project.id}/members`),
      region: (p) => regionOf(p, messages.members.listTitle),
      rows: (p) => regionOf(p, messages.members.listTitle).getByRole("rowheader"),
      empty: messages.members.emptyAdmin,
    },
    users: {
      apiPath: "/api/v1/users",
      open: goto("/users"),
      region: (p) => regionOf(p, messages.users.listTitle),
      rows: (p) => regionOf(p, messages.users.listTitle).getByRole("rowheader"),
      empty: messages.users.empty,
    },
  };
}

for (const state of ["loading", "empty", "error", "data"] as const) {
  for (const name of [
    "organizations",
    "organization",
    "workspace",
    "organization members",
    "workspace members",
    "project members",
    "member picker",
    "users",
  ]) {
    test(`5A-54 ${name} in the ${state} state has no axe violation`, async ({
      page,
      api,
      admin,
      signedIn,
    }) => {
      const d = await seedTree(api);
      const screen = listScreens(d)[name];
      if (screen === undefined) throw new Error(`no screen ${name}`);
      // Members exist exactly at one scope: a new workspace or project has none, so the data
      // state needs one (the organization has its creator).
      if (state === "data" && name === "workspace members") {
        await api.setMember("workspaces", d.ws.id, (await api.createUser()).id, "viewer");
      }
      if (state === "data" && name === "project members") {
        await api.setMember("projects", d.project.id, (await api.createUser()).id, "viewer");
      }
      await openAs(page, signedIn, admin);
      let release = () => {};
      if (state === "loading") release = await hold(page, screen.apiPath);
      if (state === "empty") await answer(page, screen.apiPath, emptyPage);
      if (state === "error") await answer(page, screen.apiPath, failedAnswer);
      await screen.open(page);
      const region = screen.region(page);
      if (state === "loading") await expect(region.getByRole("status")).toBeVisible();
      if (state === "empty")
        await expect(region.getByText(screen.empty, { exact: true })).toBeVisible();
      if (state === "error") await expect(region.getByRole("alert")).toBeVisible();
      if (state === "data") await expect(screen.rows(page).first()).toBeVisible();
      expect(await axeViolations(page)).toEqual([]);
      release();
    });
  }
}

test("5A-54 login in the data state has no axe violation", async ({ page }) => {
  await page.goto("/login");
  await expect(loginHeading(page)).toBeVisible();
  expect(await axeViolations(page)).toEqual([]);
});

test("5A-54 login in the error state has no axe violation", async ({ page, api, seed }) => {
  const user = await api.createUser();
  const wrong = newPassword();
  seed(wrong);
  await page.goto("/login");
  await page.getByLabel(messages.login.email).fill(user.email);
  await page.getByLabel(messages.login.password, { exact: true }).fill(wrong);
  await page.getByRole("button", { name: messages.login.submit }).click();
  await expect(page.getByRole("alert")).toHaveText(messages.login.failed);
  expect(await axeViolations(page)).toEqual([]);
});

test("5A-54 login in the loading state has no axe violation", async ({ page, api }) => {
  const user = await api.createUser();
  // The held login is never released: it must not reach the server (a session nobody recorded).
  await hold(page, "/api/v1/auth/login", "POST");
  await page.goto("/login");
  await page.getByLabel(messages.login.email).fill(user.email);
  await page.getByLabel(messages.login.password, { exact: true }).fill(user.password);
  await page.getByRole("button", { name: messages.login.submit }).click();
  await expect(page.getByRole("button", { name: messages.login.submit })).toBeDisabled();
  expect(await axeViolations(page)).toEqual([]);
});

for (const state of ["loading", "error", "data"] as const) {
  test(`5A-54 project details in the ${state} state has no axe violation`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    const d = await seedTree(api);
    await openAs(page, signedIn, admin);
    const apiPath = `/api/v1/projects/${d.project.id}`;
    let release = () => {};
    if (state === "loading") release = await hold(page, apiPath);
    if (state === "error") await answer(page, apiPath, failedAnswer);
    await page.goto(`/projects/${d.project.id}`);
    if (state === "loading") await expect(page.getByRole("status")).toBeVisible();
    if (state === "error") await expect(page.getByRole("alert")).toBeVisible();
    if (state === "data") {
      await expect(page.getByRole("heading", { level: 1, name: d.project.name })).toBeVisible();
      await expect(page.getByText(messages.project.detailsTitle, { exact: true })).toBeVisible();
    }
    expect(await axeViolations(page)).toEqual([]);
    release();
  });
}

test("5A-54 the not-found page in the data state has no axe violation", async ({
  page,
  admin,
  signedIn,
}) => {
  await openAs(page, signedIn, admin, `/no-such-page-${unique()}`);
  await expect(
    page.getByRole("heading", { level: 1, name: messages.state.notFoundTitle }),
  ).toBeVisible();
  expect(await axeViolations(page)).toEqual([]);
});

test("5A-54 an open create dialog in the data state has no axe violation", async ({
  page,
  admin,
  signedIn,
}) => {
  await openAs(page, signedIn, admin, "/");
  await page.getByRole("button", { name: messages.org.new }).click();
  await expect(page.getByRole("dialog", { name: messages.org.new })).toBeVisible();
  expect(await axeViolations(page)).toEqual([]);
});

test("5A-54 an open create dialog in the error state has no axe violation", async ({
  page,
  admin,
  signedIn,
}) => {
  await openAs(page, signedIn, admin, "/");
  await page.getByRole("button", { name: messages.org.new }).click();
  const dialog = page.getByRole("dialog", { name: messages.org.new });
  await dialog.getByLabel(messages.field.name, { exact: true }).fill("Missing slug");
  await dialog.getByRole("button", { name: messages.form.submit, exact: true }).click();
  await expect(dialog.getByLabel(messages.field.slug, { exact: true })).toHaveAttribute(
    "aria-invalid",
    "true",
  );
  expect(await axeViolations(page)).toEqual([]);
});

test("5A-54 an open confirm dialog in the data state has no axe violation", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const d = await seedTree(api);
  await openAs(page, signedIn, admin, `/organizations/${d.org.id}/members`);
  await page
    .getByRole("grid", { name: messages.members.listTitle, exact: true })
    .getByRole("button", { name: messages.members.remove })
    .click();
  await expect(page.getByRole("alertdialog")).toBeVisible();
  expect(await axeViolations(page)).toEqual([]);
});

// 5A-55 to 5A-58: keyboard, focus, headings, live region ------------------------------------

test("5A-55 login and the creation of an organization complete with the keyboard only", async ({
  page,
  admin,
  seed,
}) => {
  const suffix = unique();
  const name = `Keys ${suffix}`;
  await page.goto("/login");
  await expect(loginHeading(page)).toBeVisible();
  await tabTo(page, page.getByLabel(messages.login.email));
  await page.keyboard.type(admin.email);
  await page.keyboard.press("Tab");
  await page.keyboard.type(admin.password);
  await tabTo(page, page.getByRole("button", { name: messages.login.submit }));
  await page.keyboard.press("Enter");
  await expect(signOutButton(page)).toBeVisible();
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) seed(cookie.value);

  await tabTo(page, page.getByRole("button", { name: messages.org.new }));
  await page.keyboard.press("Space");
  const dialog = page.getByRole("dialog", { name: messages.org.new });
  await expect(dialog).toBeVisible();
  await tabTo(page, dialog.getByLabel(messages.field.slug, { exact: true }));
  await page.keyboard.type(`keys-${suffix}`);
  await page.keyboard.press("Tab");
  await page.keyboard.type(name);
  await tabTo(page, dialog.getByRole("button", { name: messages.form.submit, exact: true }));
  await page.keyboard.press("Enter");
  await expect(liveRegion(page)).toHaveText(messages.done.created("organization", name));
});

interface Flow {
  name: string;
  path: (d: Data) => string;
  trigger: string;
  kind: string;
  fields: (suffix: string, password: string) => Record<string, string>;
  created: (suffix: string) => string;
}

const FLOWS: Flow[] = [
  {
    name: "organization",
    path: () => "/",
    trigger: messages.org.new,
    kind: "organization",
    fields: (s) => ({ [messages.field.slug]: `org-${s}`, [messages.field.name]: `Org ${s}` }),
    created: (s) => `Org ${s}`,
  },
  {
    name: "workspace",
    path: (d) => `/organizations/${d.org.id}`,
    trigger: messages.ws.new,
    kind: "workspace",
    fields: (s) => ({ [messages.field.slug]: `ws-${s}`, [messages.field.name]: `WS ${s}` }),
    created: (s) => `WS ${s}`,
  },
  {
    name: "project",
    path: (d) => `/organizations/${d.org.id}/workspaces/${d.ws.id}`,
    trigger: messages.project.new,
    kind: "project",
    fields: (s) => ({
      [messages.field.slug]: `proj-${s}`,
      [messages.field.name]: `Project ${s}`,
    }),
    created: (s) => `Project ${s}`,
  },
  {
    name: "user",
    path: () => "/users",
    trigger: messages.users.new,
    kind: "user",
    fields: (s, password) => ({
      [messages.field.email]: `flow-${s}@e2e.test`,
      [messages.field.displayName]: `Flow ${s}`,
      [messages.field.password]: password,
    }),
    created: (s) => `Flow ${s}`,
  },
];

for (const flow of FLOWS) {
  test(`5A-56 Escape closes the ${flow.name} dialog opened by keyboard and returns the focus to its opener`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    const d = await seedTree(api);
    await openAs(page, signedIn, admin, flow.path(d));
    const trigger = page.getByRole("button", { name: flow.trigger });
    await tabTo(page, trigger);
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog", { name: flow.trigger });
    await expect(dialog).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    // The focus is restored asynchronously: wait for it.
    await expect(trigger).toBeFocused();
  });
}

for (const flow of FLOWS) {
  test(`5A-58 a created ${flow.name} puts the success text in the persistent live region`, async ({
    page,
    api,
    admin,
    signedIn,
    seed,
  }) => {
    const suffix = unique();
    const password = newPassword();
    seed(password);
    const d = await seedTree(api);
    await openAs(page, signedIn, admin, flow.path(d));
    const region = liveRegion(page);
    await expect(region).toHaveCount(1);
    const before = await region.elementHandle();
    await page.getByRole("button", { name: flow.trigger }).click();
    const dialog = page.getByRole("dialog", { name: flow.trigger });
    for (const [label, value] of Object.entries(flow.fields(suffix, password))) {
      await dialog.getByLabel(label, { exact: true }).fill(value);
    }
    await dialog.getByRole("button", { name: messages.form.submit, exact: true }).click();
    const text = messages.done.created(flow.kind, flow.created(suffix));
    await expect(region).toHaveText(text);
    // The same element that was in the page before the create: not one added for the message.
    expect(await before?.evaluate((el, t) => el.isConnected && el.textContent === t, text)).toBe(
      true,
    );
  });
}

// Screens shared by 5A-57, 5A-59 and 5A-61 -------------------------------------------------------

interface Screen {
  name: string;
  signedIn: boolean;
  path: (d: Data) => string;
  heading: (d: Data) => string;
  /** Uses the page: opens and closes the dialogs it has, or makes a failed login. */
  use: (page: Page, d: Data, seed: (value: string) => void) => Promise<void>;
}

const openAndEscape = async (page: Page, button: string, dialogName: string) => {
  await page.getByRole("button", { name: button }).click();
  await expect(page.getByRole("dialog", { name: dialogName })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: dialogName })).toHaveCount(0);
};
const nothing = async () => {};

const SCREENS: Screen[] = [
  {
    name: "login",
    signedIn: false,
    path: () => "/login",
    heading: () => messages.login.title,
    use: async (page, _d, seed) => {
      const wrong = newPassword();
      seed(wrong);
      await page.getByLabel(messages.login.email).fill(`nobody-${unique()}@e2e.test`);
      await page.getByLabel(messages.login.password, { exact: true }).fill(wrong);
      await page.getByRole("button", { name: messages.login.submit }).click();
      await expect(page.getByRole("alert")).toBeVisible();
    },
  },
  {
    name: "organizations",
    signedIn: true,
    path: () => "/",
    heading: () => messages.org.listTitle,
    use: (page) => openAndEscape(page, messages.org.new, messages.org.new),
  },
  {
    name: "organization",
    signedIn: true,
    path: (d) => `/organizations/${d.org.id}`,
    heading: (d) => d.org.name,
    use: (page) => openAndEscape(page, messages.ws.new, messages.ws.new),
  },
  {
    name: "organization members",
    signedIn: true,
    path: (d) => `/organizations/${d.org.id}/members`,
    heading: (d) => d.org.name,
    use: async (page) => {
      await openAndEscape(page, messages.members.add, messages.members.add);
      const grid = page.getByRole("grid", { name: messages.members.listTitle, exact: true });
      await grid.getByRole("button", { name: messages.members.remove }).click();
      await expect(page.getByRole("alertdialog")).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(page.getByRole("alertdialog")).toHaveCount(0);
    },
  },
  {
    name: "workspace",
    signedIn: true,
    path: (d) => `/organizations/${d.org.id}/workspaces/${d.ws.id}`,
    heading: (d) => d.ws.name,
    use: (page) => openAndEscape(page, messages.project.new, messages.project.new),
  },
  {
    name: "workspace members",
    signedIn: true,
    path: (d) => `/organizations/${d.org.id}/workspaces/${d.ws.id}/members`,
    heading: (d) => d.ws.name,
    use: (page) => openAndEscape(page, messages.members.add, messages.members.add),
  },
  {
    name: "project",
    signedIn: true,
    path: (d) => `/projects/${d.project.id}`,
    heading: (d) => d.project.name,
    use: nothing,
  },
  {
    name: "project members",
    signedIn: true,
    path: (d) => `/projects/${d.project.id}/members`,
    heading: (d) => d.project.name,
    use: (page) => openAndEscape(page, messages.members.add, messages.members.add),
  },
  {
    name: "users",
    signedIn: true,
    path: () => "/users",
    heading: () => messages.users.title,
    use: (page) => openAndEscape(page, messages.users.new, messages.users.new),
  },
  {
    name: "not found",
    signedIn: true,
    path: () => "/no-such-page",
    heading: () => messages.state.notFoundTitle,
    use: nothing,
  },
];

/** Opens the screen (signing in first when it needs a session) and waits until it has settled. */
async function showScreen(page: Page, signedIn: SignedIn, admin: Credentials, s: Screen, d: Data) {
  if (s.signedIn) await openAs(page, signedIn, admin);
  await page.goto(s.path(d));
  await expect(page.locator("h1")).toHaveText(s.heading(d));
  await expect(page.getByRole("status")).toHaveCount(0);
}

for (const s of SCREENS) {
  test(`5A-57 the ${s.name} page has one h1 and a title with its name`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    const d = await seedTree(api);
    await showScreen(page, signedIn, admin, s, d);
    await expect(page.locator("h1")).toHaveCount(1);
    await expect.poll(() => page.title()).toContain(s.heading(d));
  });
}

for (const s of SCREENS) {
  test(`5A-59 every request of the ${s.name} page has the origin of the page`, async ({
    page,
    api,
    admin,
    signedIn,
    baseURL,
  }) => {
    const origin = new URL(baseURL ?? "").origin;
    const foreign: string[] = [];
    const odd: string[] = [];
    page.on("request", (r) => {
      const url = new URL(r.url());
      if (url.protocol === "http:" || url.protocol === "https:") {
        if (url.origin !== origin) foreign.push(url.host);
      } else if (url.protocol !== "data:" && url.protocol !== "blob:") {
        odd.push(url.protocol);
      }
    });
    const d = await seedTree(api);
    await showScreen(page, signedIn, admin, s, d);
    await page.waitForLoadState("networkidle");
    expect(foreign, "requests to another origin").toEqual([]);
    expect(odd, "requests of an unexpected scheme").toEqual([]);
  });
}

test("5A-60 the login page requests the Inter font from its own origin and gets 200", async ({
  page,
  baseURL,
}) => {
  const isFont = (url: string) => /\/assets\/inter-.*\.woff2$/.test(new URL(url).pathname);
  const [font] = await Promise.all([
    page.waitForResponse((r) => isFont(r.url())),
    page.goto("/login"),
  ]);
  expect(new URL(font.url()).origin).toBe(new URL(baseURL ?? "").origin);
  expect(font.status()).toBe(200);
});

// 5A-61: no CSP violation and no CSP console error ---------------------------------------------

/** Collects `securitypolicyviolation` events (even across page loads) and CSP console errors. */
async function watchCsp(page: Page): Promise<() => string[]> {
  const found: string[] = [];
  await page.exposeFunction("wbCsp", (violation: string) => {
    found.push(`securitypolicyviolation ${violation}`);
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      window.wbCsp?.(`${e.violatedDirective} ${e.blockedURI}`);
    });
  });
  page.on("console", (m) => {
    if (m.type() === "error" && /content.security.policy|refused to/i.test(m.text())) {
      found.push(`console ${m.text()}`);
    }
  });
  return () => found;
}

for (const s of SCREENS) {
  test(`5A-61 the ${s.name} page raises no CSP violation and no CSP console error`, async ({
    page,
    api,
    admin,
    signedIn,
    seed,
  }) => {
    const violations = await watchCsp(page);
    const d = await seedTree(api);
    await showScreen(page, signedIn, admin, s, d);
    await s.use(page, d, seed);
    expect(violations()).toEqual([]);
  });
}

test("5A-61 the login page and the organization list raise no CSP violation @engines", async ({
  page,
  admin,
  seed,
}) => {
  const violations = await watchCsp(page);
  await page.goto("/login");
  await expect(loginHeading(page)).toBeVisible();
  await page.getByLabel(messages.login.email).fill(admin.email);
  await page.getByLabel(messages.login.password, { exact: true }).fill(admin.password);
  await page.getByRole("button", { name: messages.login.submit }).click();
  await expect(page.getByRole("heading", { level: 1, name: messages.org.listTitle })).toBeVisible();
  await expect(page.getByRole("status")).toHaveCount(0);
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) seed(cookie.value);
  expect(violations()).toEqual([]);
});
