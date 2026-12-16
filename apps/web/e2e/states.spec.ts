// WB-005 5A-51 to 5A-53 and 5A-68: the four states of every list region (organizations, workspaces,
// projects, members, member picker, users). `page.route` is used only here, only on GET list
// requests, and only to hold, empty or fail them (the browser is the only thing that can show a
// loading or an error state of a server that answers at once). The empty state is real where the
// data allows it (a user with no membership, a new workspace, a workspace-scope member list); the
// rest of the empty cases are stubbed and listed in the report.
import type { Locator, Page } from "@playwright/test";
import { messages } from "../src/messages";
import { unique } from "./support/api";
import { expect, test } from "./support/fixtures";
import { type Data, hold, openAs, seedTree, signOutButton } from "./support/ui";

type RegionName =
  "organizations" | "workspaces" | "projects" | "members" | "member picker" | "users";
const REGIONS: RegionName[] = [
  "organizations",
  "workspaces",
  "projects",
  "members",
  "member picker",
  "users",
];

/** Every GET of `pathname` answers an empty page. */
async function answerEmpty(page: Page, pathname: string) {
  await page.route(
    (url) => url.pathname === pathname,
    async (route) => {
      if (route.request().method() !== "GET") {
        await route.fallback();
        return;
      }
      await route.fulfill({ json: { items: [] } });
    },
  );
}

const failure = (requestId: string) => ({
  status: 500,
  headers: { "content-type": "application/json", "x-request-id": requestId },
  body: JSON.stringify({ error: { code: "internal.error", message: "stubbed failure" } }),
});

/** The first GET of `pathname` answers 500 with `requestId`; later ones pass when `thenPass`. */
async function answerFailure(page: Page, pathname: string, requestId: string, thenPass: boolean) {
  let calls = 0;
  await page.route(
    (url) => url.pathname === pathname,
    async (route) => {
      if (route.request().method() !== "GET") {
        await route.fallback();
        return;
      }
      calls += 1;
      if (calls === 1 || !thenPass) await route.fulfill(failure(requestId));
      else await route.continue();
    },
  );
}

interface Plan {
  /** The pathname of the list request of the region. */
  apiPath: string;
  open: (page: Page) => Promise<void>;
  region: (page: Page) => Locator;
  /** A control of the region or its page that stays mounted in every state. */
  control: (page: Page) => Locator;
  rows: (page: Page) => Locator;
  empty: string;
}

/** Where each region lives, for the data of one test. */
function plan(name: RegionName, data: Data): Plan {
  const orgUrl = `/organizations/${data.org.id}`;
  const wsUrl = `${orgUrl}/workspaces/${data.ws.id}`;
  const regionOf = (title: string) => (page: Page) =>
    page.getByRole("region", { name: title, exact: true });
  const goto = (url: string) => async (page: Page) => {
    await page.goto(url);
  };
  switch (name) {
    case "organizations":
      return {
        apiPath: "/api/v1/organizations",
        open: goto("/"),
        region: regionOf(messages.org.listTitle),
        control: (p) => p.getByRole("button", { name: messages.org.new }),
        rows: (p) => regionOf(messages.org.listTitle)(p).getByRole("listitem"),
        empty: messages.org.emptyAdmin,
      };
    case "workspaces":
      return {
        apiPath: `/api/v1/organizations/${data.org.id}/workspaces`,
        open: goto(orgUrl),
        region: regionOf(messages.ws.listTitle),
        control: (p) => p.getByRole("button", { name: messages.ws.new }),
        rows: (p) => regionOf(messages.ws.listTitle)(p).getByRole("listitem"),
        empty: messages.ws.empty,
      };
    case "projects":
      return {
        apiPath: `/api/v1/workspaces/${data.ws.id}/projects`,
        open: goto(wsUrl),
        region: regionOf(messages.project.listTitle),
        control: (p) => p.getByRole("button", { name: messages.project.new }),
        rows: (p) => regionOf(messages.project.listTitle)(p).getByRole("listitem"),
        empty: messages.project.empty,
      };
    case "members":
      return {
        apiPath: `/api/v1/organizations/${data.org.id}/members`,
        open: goto(`${orgUrl}/members`),
        region: regionOf(messages.members.listTitle),
        control: (p) => p.getByRole("button", { name: messages.members.add }),
        rows: (p) => regionOf(messages.members.listTitle)(p).getByRole("rowheader"),
        empty: messages.members.emptyAdmin,
      };
    case "member picker": {
      const dialog = (p: Page) => p.getByRole("dialog", { name: messages.members.add });
      return {
        apiPath: "/api/v1/users",
        open: async (p) => {
          await p.goto(`${orgUrl}/members`);
          await p.getByRole("button", { name: messages.members.add }).click();
        },
        region: (p) =>
          dialog(p).getByRole("region", { name: messages.members.pickerTitle, exact: true }),
        control: (p) =>
          dialog(p).getByRole("button", { name: messages.members.addSubmit, exact: true }),
        rows: (p) => dialog(p).getByRole("rowheader"),
        empty: messages.members.pickerEmpty,
      };
    }
    case "users":
      return {
        apiPath: "/api/v1/users",
        open: goto("/users"),
        region: regionOf(messages.users.listTitle),
        control: (p) => p.getByRole("button", { name: messages.users.new }),
        rows: (p) => regionOf(messages.users.listTitle)(p).getByRole("rowheader"),
        empty: messages.users.empty,
      };
  }
}

for (const name of REGIONS) {
  test(`5A-51 the ${name} region shows a loading status while its request is held`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    const p = plan(name, await seedTree(api));
    await openAs(page, signedIn, admin);
    const release = await hold(page, p.apiPath);
    await p.open(page);
    const status = p.region(page).getByRole("status");
    await expect(status).toHaveCount(1);
    await expect(status).toContainText(messages.state.loading);
    // The header and the controls of the page stay mounted while the list loads.
    await expect(signOutButton(page)).toBeVisible();
    await expect(p.control(page)).toBeVisible();
    release();
    await expect(p.rows(page).first()).toBeVisible();
    await expect(status).toHaveCount(0);
  });
}

test("5A-52 the organizations region tells a user with no membership to ask an administrator", async ({
  page,
  api,
  signedIn,
}) => {
  const user = await api.createUser();
  await openAs(page, signedIn, user);
  const region = page.getByRole("region", { name: messages.org.listTitle, exact: true });
  await expect(region.getByText(messages.org.emptyMember, { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: messages.org.new })).toHaveCount(0);
});

test("5A-52 the organizations region tells an installation admin with none to create the first (stubbed empty answer)", async ({
  page,
  admin,
  signedIn,
}) => {
  await openAs(page, signedIn, admin);
  await answerEmpty(page, "/api/v1/organizations");
  await page.goto("/");
  const region = page.getByRole("region", { name: messages.org.listTitle, exact: true });
  await expect(region.getByText(messages.org.emptyAdmin, { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: messages.org.new })).toBeVisible();
});

test("5A-52 the workspaces region of a new organization names the next action", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const org = await api.createOrganization();
  await openAs(page, signedIn, admin);
  await page.goto(`/organizations/${org.id}`);
  const region = page.getByRole("region", { name: messages.ws.listTitle, exact: true });
  await expect(region.getByText(messages.ws.empty, { exact: true })).toBeVisible();
});

test("5A-52 the projects region of a new workspace names the next action", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  await openAs(page, signedIn, admin);
  await page.goto(`/organizations/${org.id}/workspaces/${ws.id}`);
  const region = page.getByRole("region", { name: messages.project.listTitle, exact: true });
  await expect(region.getByText(messages.project.empty, { exact: true })).toBeVisible();
});

test("5A-52 the members region of a new workspace names the next action", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  // Members exist exactly at one scope: a new workspace has none (an organization has its creator).
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  await openAs(page, signedIn, admin);
  await page.goto(`/organizations/${org.id}/workspaces/${ws.id}/members`);
  const region = page.getByRole("region", { name: messages.members.listTitle, exact: true });
  await expect(region.getByText(messages.members.emptyAdmin, { exact: true })).toBeVisible();
});

test("5A-52 the member picker names the next action (stubbed empty answer)", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const p = plan("member picker", await seedTree(api));
  await openAs(page, signedIn, admin);
  await answerEmpty(page, p.apiPath);
  await p.open(page);
  await expect(p.region(page).getByText(p.empty, { exact: true })).toBeVisible();
});

test("5A-52 the users region names the next action (stubbed empty answer)", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const p = plan("users", await seedTree(api));
  await openAs(page, signedIn, admin);
  await answerEmpty(page, p.apiPath);
  await p.open(page);
  await expect(p.region(page).getByText(p.empty, { exact: true })).toBeVisible();
});

for (const name of REGIONS) {
  test(`5A-53 the ${name} region shows an alert with the mapped text and a Retry control on a 500`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    const requestId = `req-5a53-${unique()}`;
    const p = plan(name, await seedTree(api));
    await openAs(page, signedIn, admin);
    await answerFailure(page, p.apiPath, requestId, false);
    await p.open(page);
    const region = p.region(page);
    const alert = region.getByRole("alert");
    await expect(alert).toHaveCount(1);
    await expect(alert).toHaveText(messages.errors.generic(requestId));
    await expect(region.getByRole("button", { name: messages.state.retry })).toBeVisible();
  });
}

for (const name of REGIONS) {
  test(`5A-68 Retry of the ${name} region shows the rows after a next request that answers 200`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    const p = plan(name, await seedTree(api));
    await openAs(page, signedIn, admin);
    await answerFailure(page, p.apiPath, `req-5a68-${unique()}`, true);
    await p.open(page);
    const region = p.region(page);
    await expect(region.getByRole("alert")).toHaveCount(1);
    await region.getByRole("button", { name: messages.state.retry }).click();
    await expect(p.rows(page).first()).toBeVisible();
    await expect(region.getByRole("alert")).toHaveCount(0);
  });
}
