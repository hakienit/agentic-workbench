// WB-005 5A-20 to 5A-32: login, session, sign-out and client secrets, against the real wb-server.
// Every test makes its own users and organizations through the API (support/api.ts). A password
// or a cookie value never goes into an `expect` argument or a title: a failed assertion prints
// its arguments into report.json, which the CI-10 scan (5A-64) reads. Such checks compare to a
// boolean.
import type { Page, Response as PwResponse } from "@playwright/test";
import { messages } from "../src/messages";
import { newPassword, unique, type Api, type Credentials } from "./support/api";
import { expect, test } from "./support/fixtures";
import { liveRegion, reveal, signOutButton } from "./support/ui";

declare global {
  interface Window {
    __wbRecorder?: { start: () => void; texts: string[] };
  }
}

const loginHeading = (page: Page) =>
  page.getByRole("heading", { level: 1, name: messages.login.title });
const signInButton = (page: Page) => page.getByRole("button", { name: messages.login.submit });
async function fillLogin(page: Page, email: string, password: string) {
  await page.getByLabel(messages.login.email).fill(email);
  await page.getByLabel(messages.login.password, { exact: true }).fill(password);
}

/** Logs in through the form. The header is the evidence; the cookie jar is only read to seed it. */
async function loginByForm(page: Page, user: Credentials, seed: (v: string) => void) {
  await page.goto("/login");
  await expect(loginHeading(page)).toBeVisible();
  await fillLogin(page, user.email, user.password);
  await signInButton(page).click();
  await expect(signOutButton(page)).toBeVisible();
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) seed(cookie.value);
}

/** Request URLs of one method whose path matches (a count of what the browser really sent). */
function watch(page: Page, method: string, match: (pathname: string) => boolean): string[] {
  const seen: string[] = [];
  page.on("request", (r) => {
    if (r.method() === method && match(new URL(r.url()).pathname)) seen.push(r.url());
  });
  return seen;
}

/** One organization, workspace and project of the E2E admin, with unique names. */
async function makeTree(api: Api) {
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  const project = await api.createProject(ws.id);
  return { org, ws, project };
}

test("5A-20 a right email and password shows the display name in the header", async ({
  page,
  api,
  seed,
}) => {
  const user = await api.createUser();
  await page.goto("/login");
  await fillLogin(page, user.email, user.password);
  await signInButton(page).click();
  await expect(page.getByText(messages.header.signedInAs(user.displayName))).toBeVisible();
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) seed(cookie.value);
});

for (const kind of ["a wrong password", "an unknown email", "a disabled account"] as const) {
  test(`5A-21 ${kind} shows one alert with the same text`, async ({ page, api, seed }) => {
    const user = await api.createUser();
    let email = user.email;
    let password = user.password;
    if (kind === "a wrong password") {
      password = newPassword();
      seed(password);
    } else if (kind === "an unknown email") {
      email = `nobody-${unique()}@e2e.test`;
    } else {
      await api.call("POST", `/api/v1/users/${user.id}/disable`);
    }
    await page.goto("/login");
    await fillLogin(page, email, password);
    await signInButton(page).click();
    const alert = page.getByRole("alert");
    await expect(alert).toHaveCount(1);
    await expect(alert).toHaveText(messages.login.failed);
    await expect(signOutButton(page)).toHaveCount(0);
  });
}

test("5A-22 the third attempt for one email shows the Retry-After seconds", async ({
  page,
  api,
  throttleURL,
  seed,
}) => {
  const user = await api.createUser();
  const isLogin = (r: PwResponse) =>
    r.request().method() === "POST" && new URL(r.url()).pathname === "/api/v1/auth/login";
  const attempt = async (password: string) => {
    await fillLogin(page, user.email, password);
    const [response] = await Promise.all([
      page.waitForResponse(isLogin),
      signInButton(page).click(),
    ]);
    return response;
  };
  await page.goto(`${throttleURL}/login`);
  await expect(loginHeading(page)).toBeVisible();
  for (const n of [1, 2]) {
    const wrong = newPassword();
    seed(wrong);
    expect((await attempt(wrong)).status(), `attempt ${String(n)} is a plain 401`).toBe(401);
  }
  const third = await attempt(user.password);
  expect(third.status(), "the third attempt is throttled").toBe(429);
  const seconds = Number(await third.headerValue("retry-after"));
  expect(Number.isInteger(seconds) && seconds >= 1, "Retry-After is whole seconds >= 1").toBe(true);
  await expect(page.getByRole("alert")).toHaveText(messages.errors.rateLimited(seconds));
});

const FORMS = [
  "login",
  "create organization",
  "create workspace",
  "create project",
  "set member",
  "create user",
] as const;

for (const form of FORMS) {
  test(`5A-23 a double activation of the ${form} form sends one request`, async ({
    page,
    api,
    admin,
    signedIn,
    seed,
  }) => {
    test.setTimeout(120_000);
    const suffix = unique();
    const dialog = (title: string) => page.getByRole("dialog", { name: title });
    const submit = (title: string, label: string = messages.form.submit) =>
      dialog(title).getByRole("button", { name: label, exact: true });
    const fill = async (title: string, values: Record<string, string>) => {
      for (const [label, value] of Object.entries(values)) {
        await dialog(title).getByLabel(label, { exact: true }).fill(value);
      }
    };

    if (form === "login") {
      const user = await api.createUser();
      const seen = watch(page, "POST", (p) => p === "/api/v1/auth/login");
      await page.goto("/login");
      await fillLogin(page, user.email, user.password);
      await signInButton(page).dblclick();
      await expect(signOutButton(page)).toBeVisible();
      expect(seen).toHaveLength(1);
      const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
      if (cookie) seed(cookie.value);
      return;
    }

    await signedIn(page, admin);
    await expect(signOutButton(page)).toBeVisible();

    if (form === "create organization") {
      await page.goto("/");
      await page.getByRole("button", { name: messages.org.new }).click();
      await fill(messages.org.new, {
        [messages.field.slug]: `org-${suffix}`,
        [messages.field.name]: `Org ${suffix}`,
      });
      const seen = watch(page, "POST", (p) => p === "/api/v1/organizations");
      await submit(messages.org.new).dblclick();
      await expect(liveRegion(page)).toHaveText(
        messages.done.created("organization", `Org ${suffix}`),
      );
      expect(seen).toHaveLength(1);
    } else if (form === "create workspace") {
      const org = await api.createOrganization();
      await page.goto(`/organizations/${org.id}`);
      await page.getByRole("button", { name: messages.ws.new }).click();
      await fill(messages.ws.new, {
        [messages.field.slug]: `ws-${suffix}`,
        [messages.field.name]: `WS ${suffix}`,
      });
      const seen = watch(page, "POST", (p) => p === `/api/v1/organizations/${org.id}/workspaces`);
      await submit(messages.ws.new).dblclick();
      await expect(liveRegion(page)).toHaveText(messages.done.created("workspace", `WS ${suffix}`));
      expect(seen).toHaveLength(1);
    } else if (form === "create project") {
      const org = await api.createOrganization();
      const ws = await api.createWorkspace(org.id);
      await page.goto(`/organizations/${org.id}/workspaces/${ws.id}`);
      await page.getByRole("button", { name: messages.project.new }).click();
      await fill(messages.project.new, {
        [messages.field.slug]: `proj-${suffix}`,
        [messages.field.name]: `Project ${suffix}`,
      });
      const seen = watch(page, "POST", (p) => p === `/api/v1/workspaces/${ws.id}/projects`);
      await submit(messages.project.new).dblclick();
      await expect(liveRegion(page)).toHaveText(
        messages.done.created("project", `Project ${suffix}`),
      );
      expect(seen).toHaveLength(1);
    } else if (form === "set member") {
      const org = await api.createOrganization();
      const user = await api.createUser();
      await page.goto(`/organizations/${org.id}/members`);
      await page.getByRole("button", { name: messages.members.add }).click();
      const picker = dialog(messages.members.add);
      const grid = picker.getByRole("grid", { name: messages.members.user, exact: true });
      const row = grid.getByRole("row", { name: user.email });
      await reveal(picker, row);
      await row.click();
      const seen = watch(
        page,
        "PUT",
        (p) => p === `/api/v1/organizations/${org.id}/members/${user.id}`,
      );
      await submit(messages.members.add, messages.members.addSubmit).dblclick();
      await expect(liveRegion(page)).toHaveText(
        messages.done.memberSet(user.displayName, messages.role.viewer),
      );
      expect(seen).toHaveLength(1);
    } else {
      const password = newPassword();
      seed(password);
      await page.goto("/users");
      await page.getByRole("button", { name: messages.users.new }).click();
      const displayName = `Dbl ${suffix}`;
      await fill(messages.users.new, {
        [messages.field.email]: `dbl-${suffix}@e2e.test`,
        [messages.field.displayName]: displayName,
        [messages.field.password]: password,
      });
      const seen = watch(page, "POST", (p) => p === "/api/v1/users");
      await submit(messages.users.new).dblclick();
      await expect(liveRegion(page)).toHaveText(messages.done.created("user", displayName));
      expect(seen).toHaveLength(1);
    }
  });
}

test("5A-23 pressing Enter twice in the login password field sends one login request", async ({
  page,
  api,
  seed,
}) => {
  const user = await api.createUser();
  const seen = watch(page, "POST", (p) => p === "/api/v1/auth/login");
  await page.goto("/login");
  await fillLogin(page, user.email, user.password);
  await page.getByLabel(messages.login.password, { exact: true }).focus();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expect(signOutButton(page)).toBeVisible();
  expect(seen).toHaveLength(1);
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) seed(cookie.value);
});

test("5A-23 two requestSubmit calls on the login form in one task send one login request", async ({
  page,
  api,
  seed,
}) => {
  const user = await api.createUser();
  const seen = watch(page, "POST", (p) => p === "/api/v1/auth/login");
  await page.goto("/login");
  await fillLogin(page, user.email, user.password);
  // requestSubmit() skips the disabled button, so only the page's own guard can stop the second.
  await page.locator("form").evaluate((form: HTMLFormElement) => {
    form.requestSubmit();
    form.requestSubmit();
  });
  await expect(signOutButton(page)).toBeVisible();
  expect(seen).toHaveLength(1);
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) seed(cookie.value);
});

for (const target of [
  "the organization list",
  "an organization",
  "a workspace",
  "a project",
] as const) {
  test(`5A-24 without a session ${target} opens the login page`, async ({ page, api }) => {
    const { org, ws, project } = await makeTree(api);
    const path = {
      "the organization list": "/",
      "an organization": `/organizations/${org.id}`,
      "a workspace": `/organizations/${org.id}/workspaces/${ws.id}`,
      "a project": `/projects/${project.id}`,
    }[target];
    await page.goto(path);
    await expect(loginHeading(page)).toBeVisible();
    expect(new URL(page.url()).pathname).toBe("/login");
    await expect(page.getByText(messages.login.sessionEnded)).toHaveCount(0);
  });
}

test("5A-25 after a login the project page of the opened URL is shown", async ({
  page,
  api,
  admin,
  seed,
}) => {
  const { project } = await makeTree(api);
  await page.goto(`/projects/${project.id}`);
  await expect(loginHeading(page)).toBeVisible();
  await fillLogin(page, admin.email, admin.password);
  await signInButton(page).click();
  await expect(page.getByRole("heading", { level: 1, name: project.name })).toBeVisible();
  expect(new URL(page.url()).pathname).toBe(`/projects/${project.id}`);
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) seed(cookie.value);
});

for (const [kind, target] of [
  ["an absolute URL", "https://evil.example/x"],
  ["a protocol-relative URL", "//evil.example/x"],
  ["a backslash form", "/\\evil.example/x"],
  ["a javascript: URL", "javascript:alert(1)"],
] as const) {
  test(`5A-26 a return target that is ${kind} leads to the organization list`, async ({
    page,
    admin,
    baseURL,
    seed,
  }) => {
    const origin = new URL(baseURL ?? "").origin;
    const foreign: string[] = [];
    page.on("request", (r) => {
      const url = new URL(r.url());
      if (url.protocol.startsWith("http") && url.origin !== origin) foreign.push(url.host);
    });
    await page.goto(`/login?next=${encodeURIComponent(target)}`);
    await expect(loginHeading(page)).toBeVisible();
    await fillLogin(page, admin.email, admin.password);
    await signInButton(page).click();
    await expect(
      page.getByRole("heading", { level: 1, name: messages.org.listTitle }),
    ).toBeVisible();
    expect(new URL(page.url()).origin).toBe(origin);
    expect(new URL(page.url()).pathname).toBe("/");
    expect(foreign, "no request left the page's origin").toEqual([]);
    const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
    if (cookie) seed(cookie.value);
  });
}

test("5A-27 a session revoked on the server shows the login page with the session ended text", async ({
  page,
  api,
  request,
  baseURL,
  seed,
}) => {
  const user = await api.createUser();
  const org = await api.createOrganization({ name: `Revoked Org ${unique()}` });
  await api.setMember("organizations", org.id, user.id, "viewer");
  await loginByForm(page, user, seed);
  const orgLink = page.getByRole("link", { name: org.name });
  await expect(orgLink).toBeVisible();

  // Another client ends this very session: its own request, with the session cookie and Origin.
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  expect(cookie, "the browser holds a session cookie").toBeDefined();
  const logout = await request.post(`${baseURL ?? ""}/api/v1/auth/logout`, {
    headers: { Cookie: `wb_session=${cookie?.value ?? ""}`, Origin: baseURL ?? "" },
  });
  expect(logout.status()).toBe(204);

  await orgLink.click();
  await expect(loginHeading(page)).toBeVisible();
  await expect(page.getByText(messages.login.sessionEnded)).toBeVisible();
  await expect(page.locator("body")).not.toContainText(org.name);
});

test("5A-28 sign-out shows the login page @engines", async ({ page, api, seed }) => {
  const user = await api.createUser();
  await loginByForm(page, user, seed);
  await signOutButton(page).click();
  await expect(loginHeading(page)).toBeVisible();
  expect(new URL(page.url()).pathname).toBe("/login");
  await expect(signOutButton(page)).toHaveCount(0);
});

// @engines: Chromium under Playwright has no bfcache, so only Firefox and WebKit can fail this
// case without reloadOnBfcacheRestore.
test("5A-29 the Back button after sign-out shows the login page and no organization data @engines", async ({
  page,
  api,
  seed,
}) => {
  const user = await api.createUser();
  const org = await api.createOrganization({ name: `Back Org ${unique()}` });
  await api.setMember("organizations", org.id, user.id, "viewer");
  await loginByForm(page, user, seed);
  // A second page by a full page load, so that Back crosses documents and an earlier entry.
  await page.goto(`/organizations/${org.id}`);
  await expect(page.getByRole("heading", { level: 1, name: org.name })).toBeVisible();
  await signOutButton(page).click();
  await expect(loginHeading(page)).toBeVisible();

  await page.goBack();
  await expect(loginHeading(page)).toBeVisible();
  await expect(signOutButton(page)).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText(org.name);
});

test("5A-29 the Back button after a client-side navigation and sign-out shows the login page and no organization data", async ({
  page,
  api,
  seed,
}) => {
  const user = await api.createUser();
  const org = await api.createOrganization({ name: `Back Org ${unique()}` });
  await api.setMember("organizations", org.id, user.id, "viewer");
  await loginByForm(page, user, seed);
  // The same document all the way (no page load, so no bfcache involved): the org page is
  // reached by clicking the link, and Back returns to a client route of the same document.
  await page.getByRole("link", { name: org.name, exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: org.name, exact: true })).toBeVisible();
  await signOutButton(page).click();
  await expect(loginHeading(page)).toBeVisible();

  await page.goBack();
  // Back landed on "/" and the guard sent it to the login page: wait for that redirect first, so
  // the checks below cannot pass on the page that was shown before Back rendered.
  await expect(page).toHaveURL(/\/login\?next=%2F$/);
  await expect(loginHeading(page)).toBeVisible();
  await expect(signOutButton(page)).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText(org.name);
});

// 5A-70 (replaces the "any outcome" reading of 5A-28): a sign-out always ends in the login page
// with the cache cleared; when POST /auth/logout is not a 2xx or a 401 the page also says that the
// session may still be active. The answer is stubbed in the browser (page.route on the logout path
// only): the real server would answer 204. The abort case stands for a network error or timeout
// (the 10 s timeout itself is never waited for).
const LOGOUT = "/api/v1/auth/logout";
const logoutPath = (url: URL) => url.pathname === LOGOUT;

/** A signed-in user who sees one organization; returns what must vanish from the page. */
async function signedInWithOrg(
  page: Page,
  api: Api,
  seed: (value: string) => void,
): Promise<{ user: Credentials & { displayName: string }; orgName: string }> {
  const user = await api.createUser();
  const org = await api.createOrganization({ name: `Signout Org ${unique()}` });
  await api.setMember("organizations", org.id, user.id, "viewer");
  await loginByForm(page, user, seed);
  await expect(page.getByRole("link", { name: org.name, exact: true })).toBeVisible();
  return { user, orgName: org.name };
}

/** The login page after a sign-out: nothing of the old user in the body, URL or storage. */
async function expectCleanLoginPage(
  page: Page,
  old: { user: Credentials & { displayName: string }; orgName: string },
) {
  await expect(loginHeading(page)).toBeVisible();
  await expect(signOutButton(page)).toHaveCount(0);
  const body = page.locator("body");
  await expect(body).not.toContainText(old.orgName);
  await expect(body).not.toContainText(old.user.displayName);
  await expect(body).not.toContainText(messages.header.signedInAs(""));
  expect(new URL(page.url()).pathname).toBe("/login");
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  const leaked = await page.evaluate(
    ({ secret, cookieValue }) => {
      const places = [
        location.href,
        JSON.stringify(Object.entries(localStorage)),
        JSON.stringify(Object.entries(sessionStorage)),
      ].join("\n");
      return {
        storageEntries: localStorage.length + sessionStorage.length,
        secret: places.includes(secret),
        cookie: cookieValue !== "" && places.includes(cookieValue),
        search: location.search,
      };
    },
    { secret: old.user.password, cookieValue: cookie?.value ?? "" },
  );
  expect(leaked.storageEntries, "storage is empty").toBe(0);
  expect(leaked.secret, "the password is in the URL or storage").toBe(false);
  expect(leaked.cookie, "the cookie value is in the URL or storage").toBe(false);
  expect(leaked.search, "the login URL carries no query").toBe("");
}

const failedAlert = (page: Page) => page.getByRole("alert");

for (const status of [500, 403, 429] as const) {
  test(`5A-70 a logout answered ${String(status)} shows the login page with one sign-out-failed alert`, async ({
    page,
    api,
    seed,
  }) => {
    const old = await signedInWithOrg(page, api, seed);
    await page.route(logoutPath, (route) =>
      route.fulfill({
        status,
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ error: { code: "internal.error", message: "stubbed" } }),
      }),
    );
    await signOutButton(page).click();
    await expect(failedAlert(page)).toHaveCount(1);
    await expect(failedAlert(page)).toContainText(messages.login.signOutFailed);
    await expect(
      failedAlert(page).getByRole("button", { name: messages.login.signOutAgain }),
    ).toBeVisible();
    await expectCleanLoginPage(page, old);
  });
}

test("5A-70 a logout request that is aborted (network error) shows the same alert", async ({
  page,
  api,
  seed,
}) => {
  const old = await signedInWithOrg(page, api, seed);
  await page.route(logoutPath, (route) => route.abort("failed"));
  await signOutButton(page).click();
  await expect(failedAlert(page)).toHaveCount(1);
  await expect(failedAlert(page)).toContainText(messages.login.signOutFailed);
  await expect(
    failedAlert(page).getByRole("button", { name: messages.login.signOutAgain }),
  ).toBeVisible();
  await expectCleanLoginPage(page, old);
});

for (const status of [204, 401] as const) {
  test(`5A-70 a logout answered ${String(status)} shows the login page and no alert`, async ({
    page,
    api,
    seed,
  }) => {
    const old = await signedInWithOrg(page, api, seed);
    await page.route(logoutPath, (route) =>
      status === 204
        ? route.fulfill({ status })
        : route.fulfill({
            status,
            headers: { "content-type": "application/json" },
            body: JSON.stringify({
              error: { code: "auth.unauthenticated", message: "stubbed" },
            }),
          }),
    );
    await signOutButton(page).click();
    await expectCleanLoginPage(page, old);
    await expect(failedAlert(page)).toHaveCount(0);
    await expect(page.getByRole("button", { name: messages.login.signOutAgain })).toHaveCount(0);
    await expect(page.getByText(messages.login.sessionEnded)).toHaveCount(0);
  });
}

test("5A-70 Sign out again with the stub changed to 204 removes the alert and focuses the email field", async ({
  page,
  api,
  seed,
}) => {
  const old = await signedInWithOrg(page, api, seed);
  let answer = 500;
  await page.route(logoutPath, (route) =>
    route.fulfill({
      status: answer,
      ...(answer === 500
        ? {
            headers: { "content-type": "application/json" },
            body: JSON.stringify({ error: { code: "internal.error", message: "stubbed" } }),
          }
        : {}),
    }),
  );
  await signOutButton(page).click();
  await expect(failedAlert(page)).toHaveCount(1);
  answer = 204;
  await page.getByRole("button", { name: messages.login.signOutAgain }).click();
  await expect(failedAlert(page)).toHaveCount(0);
  // The focus moves after the request answers: wait for it.
  await expect(page.getByLabel(messages.login.email)).toBeFocused();
  await expectCleanLoginPage(page, old);
});

test("5A-70 Sign out again with the stub still at 500 leaves one alert, announced again, focus on the retry button", async ({
  page,
  api,
  seed,
}) => {
  await signedInWithOrg(page, api, seed);
  let logouts = 0;
  await page.route(logoutPath, (route) => {
    logouts += 1;
    return route.fulfill({
      status: 500,
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ error: { code: "internal.error", message: "stubbed" } }),
    });
  });
  await signOutButton(page).click();
  await expect(failedAlert(page)).toHaveCount(1);
  expect(logouts).toBe(1);
  // The alert node stays (it is a live region); the text inside it is re-inserted on each failed
  // retry, and that is what a screen reader announces again. Mark the paragraph that holds the
  // message now: after the second failure it must be a new element.
  const message = failedAlert(page).locator("p", { hasText: messages.login.signOutFailed });
  await expect(message).toHaveCount(1);
  await message.evaluate((el) => {
    el.setAttribute("data-first-text", "1");
  });
  const retry = page.getByRole("button", { name: messages.login.signOutAgain });
  await retry.click();
  await expect.poll(() => logouts).toBe(2);
  await expect(failedAlert(page).locator("[data-first-text]")).toHaveCount(0, {
    timeout: 10_000,
  });
  await expect(failedAlert(page)).toHaveCount(1);
  await expect(message).toHaveCount(1);
  await expect(message).toHaveText(messages.login.signOutFailed);
  await expect(retry).toBeFocused();
});

test("5A-70 a reload after a failed sign-out shows the login page without the alert", async ({
  page,
  api,
  seed,
}) => {
  const old = await signedInWithOrg(page, api, seed);
  await page.route(logoutPath, (route) =>
    route.fulfill({
      status: 500,
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ error: { code: "internal.error", message: "stubbed" } }),
    }),
  );
  await signOutButton(page).click();
  await expect(failedAlert(page)).toHaveCount(1);
  await page.reload();
  await expect(loginHeading(page)).toBeVisible();
  await expect(failedAlert(page)).toHaveCount(0);
  await expect(page.getByText(messages.login.signOutFailed)).toHaveCount(0);
  await expectCleanLoginPage(page, old);
});

test("5A-30 a sign-out in one page of a browser context sends the other page to the login page", async ({
  page,
  context,
  api,
  seed,
}) => {
  const user = await api.createUser();
  const org = await api.createOrganization({ name: `Tabs Org ${unique()}` });
  await api.setMember("organizations", org.id, user.id, "viewer");
  await loginByForm(page, user, seed);
  // Page B shares the cookies of page A (one context) and shows the signed-in app.
  const other = await context.newPage();
  await other.goto("/");
  await expect(signOutButton(other)).toBeVisible();
  await expect(other.getByRole("link", { name: org.name, exact: true })).toBeVisible();

  await signOutButton(page).click();
  await expect(loginHeading(page)).toBeVisible();
  // The channel message reaches B: it drops its data and leaves for the login page.
  await expect(loginHeading(other)).toBeVisible();
  await expect(signOutButton(other)).toHaveCount(0);
  expect(new URL(other.url()).pathname).toBe("/login");
  await expect(other.locator("body")).not.toContainText(org.name);
});

test("5A-30 a sign-in in one page of a browser context takes the other page from the login page to the app", async ({
  page,
  context,
  api,
  seed,
}) => {
  const user = await api.createUser();
  // Page B waits on the login page (no session yet); page A signs in.
  const other = await context.newPage();
  await other.goto("/login");
  await expect(loginHeading(other)).toBeVisible();
  await loginByForm(page, user, seed);

  await expect(signOutButton(other)).toBeVisible();
  expect(new URL(other.url()).pathname).not.toBe("/login");
  await expect(loginHeading(other)).toHaveCount(0);
  // B did not send A back to the login page.
  await expect(signOutButton(page)).toBeVisible();
  expect(new URL(page.url()).pathname).not.toBe("/login");
});

test("5A-30 after a user switch no name of the first user appears in the page", async ({
  page,
  api,
  seed,
}) => {
  const a = await api.createUser();
  const b = await api.createUser();
  const orgA = await api.createOrganization({ name: `Only-A ${unique()}` });
  const orgB = await api.createOrganization({ name: `Only-B ${unique()}` });
  await api.setMember("organizations", orgA.id, a.id, "viewer");
  await api.setMember("organizations", orgB.id, b.id, "viewer");

  // Records the page text on every DOM change once start() is called (one document: the
  // sign-out and the second login are client navigations).
  await page.addInitScript(() => {
    const texts: string[] = [];
    let on = false;
    const observer = new MutationObserver(() => {
      if (on) texts.push(document.body.textContent ?? "");
    });
    observer.observe(document, { subtree: true, childList: true, characterData: true });
    window.__wbRecorder = {
      start: () => {
        on = true;
      },
      texts,
    };
  });

  await loginByForm(page, a, seed);
  await expect(page.getByRole("link", { name: orgA.name })).toBeVisible();
  await signOutButton(page).click();
  await expect(loginHeading(page)).toBeVisible();

  await page.evaluate(() => window.__wbRecorder?.start());
  await fillLogin(page, b.email, b.password);
  await signInButton(page).click();
  await expect(page.getByRole("link", { name: orgB.name })).toBeVisible();
  const cookieB = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookieB) seed(cookieB.value);

  const texts = await page.evaluate(() => window.__wbRecorder?.texts ?? []);
  expect(texts.length, "the recorder saw the page change").toBeGreaterThan(0);
  expect(
    texts.some((t) => t.includes(orgA.name)),
    "text of user A appeared after B's login started",
  ).toBe(false);
  expect(
    texts.some((t) => t.includes(orgB.name)),
    "the recorder saw user B's own data",
  ).toBe(true);
});

test("5A-31 neither storage, URLs nor console hold the password or the cookie value", async ({
  page,
  admin,
  signedIn,
}) => {
  const urls: string[] = [];
  const logs: string[] = [];
  page.on("framenavigated", (f) => urls.push(f.url()));
  page.on("request", (r) => urls.push(r.url()));
  page.on("console", (m) => logs.push(m.text()));
  page.on("pageerror", (e) => logs.push(e.message));

  await signedIn(page, admin);
  await expect(signOutButton(page)).toBeVisible();
  const suffix = unique();
  await page.getByRole("button", { name: messages.org.new }).click();
  const dialog = page.getByRole("dialog", { name: messages.org.new });
  await dialog.getByLabel(messages.field.slug, { exact: true }).fill(`org-${suffix}`);
  await dialog.getByLabel(messages.field.name, { exact: true }).fill(`Org ${suffix}`);
  await dialog.getByRole("button", { name: messages.form.submit, exact: true }).click();
  await expect(liveRegion(page)).toHaveText(messages.done.created("organization", `Org ${suffix}`));

  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  const cookieValue = cookie?.value ?? "";
  expect(cookieValue.length > 0, "the browser holds a session cookie").toBe(true);
  const stored = await page.evaluate(() =>
    JSON.stringify([
      Object.entries(localStorage),
      Object.entries(sessionStorage),
      history.state,
      document.cookie,
      location.href,
    ]),
  );
  const haystack = [stored, ...urls, ...logs].join("\n");
  expect(
    haystack.includes(admin.password),
    "the password is in storage, a URL or the console",
  ).toBe(false);
  expect(
    haystack.includes(cookieValue),
    "the cookie value is in storage, a URL or the console",
  ).toBe(false);
});

test("5A-32 document.cookie does not contain wb_session", async ({ page, api, seed }) => {
  const user = await api.createUser();
  await loginByForm(page, user, seed);
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  expect(cookie?.httpOnly, "the session cookie is HttpOnly").toBe(true);
  const visible = await page.evaluate(() => document.cookie);
  expect(visible.includes("wb_session")).toBe(false);
});
