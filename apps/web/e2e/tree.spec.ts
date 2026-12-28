// WB-005 5A-33 to 5A-44: the tree (organizations, workspaces, projects), forms, refusals, paging,
// narrow width, stored text and a stubbed 500. Every test makes its own data through the API.
// The admin's lists grow during the run (every test adds organizations), so a row of the admin's
// list is found with `reveal` (Load more until it shows), never by assuming page one.
import type { Locator, Page } from "@playwright/test";
import { messages } from "../src/messages";
import { unique, type Api, type Role } from "./support/api";
import { expect, test } from "./support/fixtures";
import { diagnose, openAs, reveal, signOutButton } from "./support/ui";

declare global {
  interface Window {
    __x?: number;
  }
}

/** Clicks "Load more" until it is gone; each click waits for the rows to grow. */
async function loadAll(scope: Locator, rows: Locator) {
  const more = scope.getByRole("button", { name: messages.state.loadMore });
  await expect(rows.first()).toBeVisible();
  for (let guard = 0; guard < 100; guard += 1) {
    // The button is absent, or enabled (a fetch is not running).
    await expect
      .poll(() => more.evaluateAll((e) => e.length === 0 || !(e[0] as HTMLButtonElement).disabled))
      .toBe(true);
    if ((await more.count()) === 0) return;
    const before = await rows.count();
    await more.click();
    await expect
      .poll(async () => (await rows.count()) > before || (await more.count()) === 0)
      .toBe(true);
  }
  throw new Error("Load more did not end after 100 pages");
}

interface Hop {
  limit: string | null;
  cursor: string | null;
  next: string | null;
}

/** Records the GET list requests of one path: their `limit`, `cursor` and the answer's `nextCursor`. */
function trackPaging(page: Page, pathname: string): () => Promise<Hop[]> {
  const hops: Promise<Hop>[] = [];
  page.on("response", (res) => {
    const url = new URL(res.url());
    if (res.request().method() !== "GET" || url.pathname !== pathname) return;
    hops.push(
      res.json().then((body: { nextCursor?: string }) => ({
        limit: url.searchParams.get("limit"),
        cursor: url.searchParams.get("cursor"),
        next: body.nextCursor ?? null,
      })),
    );
  });
  return () => Promise.all(hops);
}

/** limit in 1..200 on every request; each cursor is the previous answer's; the last has none. */
function pagingIsRight(hops: Hop[]): boolean {
  return (
    hops.length > 1 &&
    hops.every((h, i) => {
      const limit = Number(h.limit);
      const expected = i === 0 ? null : (hops[i - 1]?.next ?? null);
      return h.limit !== null && limit >= 1 && limit <= 200 && h.cursor === expected;
    }) &&
    hops[hops.length - 1]?.next === null
  );
}

/** `count` calls of `make`, a few at a time (a hundred users or organizations, not one by one). */
async function many<T>(count: number, make: (i: number) => Promise<T>, width = 6): Promise<T[]> {
  const out: T[] = [];
  for (let start = 0; start < count; start += width) {
    const size = Math.min(width, count - start);
    out.push(...(await Promise.all(Array.from({ length: size }, (_, k) => make(start + k)))));
  }
  return out;
}

const dialogOf = (page: Page, title: string) => page.getByRole("dialog", { name: title });
const submitOf = (dialog: Locator) =>
  dialog.getByRole("button", { name: messages.form.submit, exact: true });

async function fillDialog(dialog: Locator, values: Record<string, string>) {
  for (const [label, value] of Object.entries(values)) {
    await dialog.getByLabel(label, { exact: true }).fill(value);
  }
}

/** A user who holds `role` in an organization (a fresh, non-installation-admin account). */
async function userWithRole(
  api: Api,
  scope: "organizations" | "workspaces",
  id: string,
  role: Role,
) {
  const user = await api.createUser();
  await api.setMember(scope, id, user.id, role);
  return user;
}

test("5A-33 an installation admin creates an organization and its row appears", async ({
  page,
  admin,
  signedIn,
}) => {
  test.setTimeout(120_000);
  const suffix = unique();
  const name = `Org ${suffix}`;
  await openAs(page, signedIn, admin, "/");
  await page.getByRole("button", { name: messages.org.new }).click();
  const dialog = dialogOf(page, messages.org.new);
  await fillDialog(dialog, { [messages.field.slug]: `org-${suffix}`, [messages.field.name]: name });
  await submitOf(dialog).click();
  const region = page.getByRole("region", { name: messages.org.listTitle, exact: true });
  await reveal(region, region.getByRole("link", { name, exact: true }));
});

test("5A-33 an organization admin creates a workspace and its row appears", async ({
  page,
  api,
  signedIn,
}) => {
  const suffix = unique();
  const name = `Workspace ${suffix}`;
  const org = await api.createOrganization();
  const user = await userWithRole(api, "organizations", org.id, "admin");
  await openAs(page, signedIn, user, `/organizations/${org.id}`);
  await page.getByRole("button", { name: messages.ws.new }).click();
  const dialog = dialogOf(page, messages.ws.new);
  await fillDialog(dialog, { [messages.field.slug]: `ws-${suffix}`, [messages.field.name]: name });
  await submitOf(dialog).click();
  const list = page.getByRole("list", { name: messages.ws.listTitle });
  await expect(list.getByRole("link", { name, exact: true })).toBeVisible();
});

test("5A-33 a workspace maintainer creates a project and its row appears", async ({
  page,
  api,
  signedIn,
}) => {
  const suffix = unique();
  const name = `Project ${suffix}`;
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  const user = await userWithRole(api, "workspaces", ws.id, "maintainer");
  await openAs(page, signedIn, user, `/organizations/${org.id}/workspaces/${ws.id}`);
  await page.getByRole("button", { name: messages.project.new }).click();
  const dialog = dialogOf(page, messages.project.new);
  await fillDialog(dialog, {
    [messages.field.slug]: `proj-${suffix}`,
    [messages.field.name]: name,
  });
  await submitOf(dialog).click();
  const list = page.getByRole("list", { name: messages.project.listTitle });
  await expect(list.getByRole("link", { name, exact: true })).toBeVisible();
});

test("5A-34 a walk through the page leaves the three created audit records @engines", async ({
  page,
  api,
  admin,
  seed,
}, testInfo) => {
  test.setTimeout(180_000);
  const step = diagnose(page, testInfo);
  const suffix = unique();
  const orgName = `Walk Org ${suffix}`;
  const wsName = `Walk WS ${suffix}`;
  const projectName = `Walk Project ${suffix}`;
  const idAt = (pattern: RegExp) => pattern.exec(new URL(page.url()).pathname)?.[1] ?? "";

  step("sign in");
  await page.goto("/login");
  await page.getByLabel(messages.login.email).fill(admin.email);
  await page.getByLabel(messages.login.password, { exact: true }).fill(admin.password);
  await page.getByRole("button", { name: messages.login.submit }).click();
  await expect(signOutButton(page)).toBeVisible();
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) seed(cookie.value);

  step("create the organization");
  await page.getByRole("button", { name: messages.org.new }).click();
  let dialog = dialogOf(page, messages.org.new);
  await fillDialog(dialog, {
    [messages.field.slug]: `walk-org-${suffix}`,
    [messages.field.name]: orgName,
  });
  await submitOf(dialog).click();
  const region = page.getByRole("region", { name: messages.org.listTitle, exact: true });
  const orgLink = region.getByRole("link", { name: orgName, exact: true });
  step("find the organization row (reveal)");
  await reveal(region, orgLink);
  step("open the organization");
  await orgLink.click();
  await expect(page).toHaveURL(/\/organizations\/[^/]+$/);
  const orgId = idAt(/^\/organizations\/([^/]+)$/);

  step("create the workspace");
  await page.getByRole("button", { name: messages.ws.new }).click();
  dialog = dialogOf(page, messages.ws.new);
  await fillDialog(dialog, {
    [messages.field.slug]: `walk-ws-${suffix}`,
    [messages.field.name]: wsName,
  });
  await submitOf(dialog).click();
  const wsLink = page
    .getByRole("list", { name: messages.ws.listTitle })
    .getByRole("link", { name: wsName, exact: true });
  step("open the workspace");
  await wsLink.click();
  await expect(page).toHaveURL(/\/organizations\/[^/]+\/workspaces\/[^/]+$/);
  const wsId = idAt(/^\/organizations\/[^/]+\/workspaces\/([^/]+)$/);

  step("create the project");
  await page.getByRole("button", { name: messages.project.new }).click();
  dialog = dialogOf(page, messages.project.new);
  await fillDialog(dialog, {
    [messages.field.slug]: `walk-proj-${suffix}`,
    [messages.field.name]: projectName,
  });
  await submitOf(dialog).click();
  step("open the project");
  await page
    .getByRole("list", { name: messages.project.listTitle })
    .getByRole("link", { name: projectName, exact: true })
    .click();
  await expect(page).toHaveURL(/\/projects\/[^/]+$/);
  const projectId = idAt(/^\/projects\/([^/]+)$/);

  step("sign out");
  await signOutButton(page).click();
  await expect(page.getByRole("heading", { level: 1, name: messages.login.title })).toBeVisible();

  const wanted: Record<string, string> = {
    "organization.created": orgId,
    "workspace.created": wsId,
    "project.created": projectId,
  };
  expect(Object.values(wanted).every((id) => id !== "")).toBe(true);
  interface AuditRecord {
    action: string;
    targetId?: string;
    outcome: string;
  }
  const found = new Set<string>();
  let cursor: string | undefined;
  for (let n = 0; n < 20 && found.size < 3; n += 1) {
    step(`read audit records, page ${String(n + 1)}`);
    const query = new URLSearchParams({ limit: "200", ...(cursor ? { cursor } : {}) });
    const answer = await api.call<{ items: AuditRecord[]; nextCursor?: string }>(
      "GET",
      `/api/v1/audit-records?${query.toString()}`,
    );
    for (const r of answer.items) {
      if (
        r.outcome === "success" &&
        Object.hasOwn(wanted, r.action) &&
        r.targetId !== undefined &&
        wanted[r.action] === r.targetId
      ) {
        found.add(r.action);
      }
    }
    cursor = answer.nextCursor;
    if (cursor === undefined) break;
  }
  step("done");
  expect([...found].sort()).toEqual(Object.keys(wanted).sort());
});

const BAD_INPUT = [
  { kind: "an empty name", field: messages.field.name, values: { name: "" } },
  { kind: "a whitespace-only name", field: messages.field.name, values: { name: "   " } },
  {
    kind: "a name of 201 characters",
    field: messages.field.name,
    values: { name: "n".repeat(201) },
  },
  { kind: "an uppercase slug", field: messages.field.slug, values: { slug: "Upper-Slug" } },
  {
    kind: "a name with a bidi control character",
    field: messages.field.name,
    values: { name: "Bad\u202Ename" },
  },
  {
    kind: "a repository URL that is not https",
    field: messages.field.repoUrl,
    values: { repoUrl: "http://example.com/repo" },
  },
] as const;

for (const bad of BAD_INPUT) {
  test(`5A-35 ${bad.kind} shows the server error on the field and adds no row`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    const suffix = unique();
    const org = await api.createOrganization();
    const ws = await api.createWorkspace(org.id);
    await openAs(page, signedIn, admin, `/organizations/${org.id}/workspaces/${ws.id}`);
    await page.getByRole("button", { name: messages.project.new }).click();
    const dialog = dialogOf(page, messages.project.new);
    const values: Record<string, string> = {
      slug: `proj-${suffix}`,
      name: `Project ${suffix}`,
      repoUrl: "",
      ...bad.values,
    };
    await fillDialog(dialog, {
      [messages.field.slug]: values["slug"] ?? "",
      [messages.field.name]: values["name"] ?? "",
      [messages.field.repoUrl]: values["repoUrl"] ?? "",
    });
    await submitOf(dialog).click();
    const input = dialog.getByLabel(bad.field, { exact: true });
    await expect(input).toHaveAttribute("aria-invalid", "true");
    await expect(input).toHaveAccessibleDescription(messages.errors["input.invalid"]);
    const projects = await api.call<{ items: unknown[] }>(
      "GET",
      `/api/v1/workspaces/${ws.id}/projects`,
    );
    expect(projects.items, "no project was created").toHaveLength(0);
  });
}

test("5A-36 an existing slug shows the duplicate text on the slug field and adds no row", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const suffix = unique();
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  await api.createProject(ws.id, { slug: `dup-${suffix}`, name: `First ${suffix}` });
  await openAs(page, signedIn, admin, `/organizations/${org.id}/workspaces/${ws.id}`);
  await page.getByRole("button", { name: messages.project.new }).click();
  const dialog = dialogOf(page, messages.project.new);
  await fillDialog(dialog, {
    [messages.field.slug]: `dup-${suffix}`,
    [messages.field.name]: `Second ${suffix}`,
  });
  await submitOf(dialog).click();
  const slug = dialog.getByLabel(messages.field.slug, { exact: true });
  await expect(slug).toHaveAttribute("aria-invalid", "true");
  await expect(slug).toHaveAccessibleDescription(messages.errors["conflict.duplicate"]);
  const projects = await api.call<{ items: unknown[] }>(
    "GET",
    `/api/v1/workspaces/${ws.id}/projects`,
  );
  expect(projects.items, "still one project").toHaveLength(1);
});

for (const action of [
  "a maintainer creating a workspace",
  "an operator creating a project",
  "a viewer creating a project",
  "a maintainer setting a member",
  "a maintainer removing a member",
] as const) {
  test(`5A-37 ${action} gets one not-allowed alert`, async ({ page, api, signedIn }) => {
    const suffix = unique();
    const org = await api.createOrganization();
    const ws = await api.createWorkspace(org.id);
    const role: Role = action.startsWith("a maintainer")
      ? "maintainer"
      : action.startsWith("an operator")
        ? "operator"
        : "viewer";
    const actor = await userWithRole(api, "organizations", org.id, role);
    const alert = page.getByRole("alert");

    if (action === "a maintainer creating a workspace") {
      await openAs(page, signedIn, actor, `/organizations/${org.id}`);
      await page.getByRole("button", { name: messages.ws.new }).click();
      const dialog = dialogOf(page, messages.ws.new);
      await fillDialog(dialog, {
        [messages.field.slug]: `ws-${suffix}`,
        [messages.field.name]: `WS ${suffix}`,
      });
      await submitOf(dialog).click();
    } else if (action.endsWith("creating a project")) {
      await openAs(page, signedIn, actor, `/organizations/${org.id}/workspaces/${ws.id}`);
      await page.getByRole("button", { name: messages.project.new }).click();
      const dialog = dialogOf(page, messages.project.new);
      await fillDialog(dialog, {
        [messages.field.slug]: `proj-${suffix}`,
        [messages.field.name]: `Project ${suffix}`,
      });
      await submitOf(dialog).click();
    } else {
      const target = await userWithRole(api, "organizations", org.id, "viewer");
      await openAs(page, signedIn, actor, `/organizations/${org.id}/members`);
      const grid = page.getByRole("grid", { name: messages.members.listTitle, exact: true });
      const row = grid.getByRole("row", { name: target.email });
      await expect(row).toBeVisible();
      const label = `${target.displayName} (${target.email})`;
      if (action === "a maintainer setting a member") {
        await row.getByRole("button", { name: messages.members.roleOf(label) }).click();
        await page.getByRole("option", { name: messages.role.operator, exact: true }).click();
      } else {
        await row
          .getByRole("button", { name: messages.members.removeNamed(label), exact: true })
          .click();
        await page
          .getByRole("alertdialog")
          .getByRole("button", { name: messages.members.confirm, exact: true })
          .click();
      }
    }
    await expect(alert).toHaveCount(1);
    await expect(alert).toHaveText(messages.errors["auth.forbidden"]);
  });
}

test('5A-38 "New organization" is not in the page for a user who is not an installation admin', async ({
  page,
  api,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const user = await userWithRole(api, "organizations", org.id, "admin");
  await openAs(page, signedIn, user, "/");
  await expect(page.getByRole("link", { name: org.name, exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: messages.org.new })).toHaveCount(0);
});

test('5A-38 "Add member" is not in the page for a user who is not an installation admin', async ({
  page,
  api,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const user = await userWithRole(api, "organizations", org.id, "admin");
  await openAs(page, signedIn, user, `/organizations/${org.id}/members`);
  await expect(
    page.getByRole("grid", { name: messages.members.listTitle, exact: true }),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: messages.members.add })).toHaveCount(0);
});

test('5A-38 the "Users" link is not in the navigation for a user who is not an installation admin', async ({
  page,
  api,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const user = await userWithRole(api, "organizations", org.id, "admin");
  await openAs(page, signedIn, user, "/");
  const nav = page.getByRole("navigation", { name: messages.nav.label });
  await expect(nav.getByRole("link", { name: messages.nav.organizations })).toBeVisible();
  await expect(nav.getByRole("link", { name: messages.nav.users })).toHaveCount(0);
});

for (const kind of [
  "an organization id that does not exist",
  "an organization without a membership",
]) {
  test(`5A-39 ${kind} shows the same not-found text`, async ({ page, api, signedIn }) => {
    const own = await api.createOrganization();
    const user = await userWithRole(api, "organizations", own.id, "viewer");
    const foreign = await api.createOrganization();
    const orgId =
      kind === "an organization without a membership" ? foreign.id : crypto.randomUUID();
    await openAs(page, signedIn, user, `/organizations/${orgId}`);
    await expect(page.getByText(messages.state.notFound, { exact: true })).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);
  });
}

test("5A-40 a user whose only membership is one workspace sees the not-found state of the organization", async ({
  page,
  api,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  const user = await userWithRole(api, "workspaces", ws.id, "viewer");
  await openAs(page, signedIn, user, `/organizations/${org.id}`);
  await expect(page.getByText(messages.state.notFound, { exact: true })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("5A-41 120 organizations come by Load more, 50 per request, each with the previous cursor", async ({
  page,
  api,
  signedIn,
}) => {
  test.setTimeout(300_000);
  const suffix = unique();
  const user = await api.createUser();
  const names = await many(120, async (i) => {
    const org = await api.createOrganization({ name: `Bulk ${suffix} ${String(i)}` });
    await api.setMember("organizations", org.id, user.id, "viewer");
    return org.name;
  });
  const hops = trackPaging(page, "/api/v1/organizations");
  await signedIn(page, user);
  const region = page.getByRole("region", { name: messages.org.listTitle, exact: true });
  const links = region.getByRole("link");
  await loadAll(region, links);
  const shown = await links.allTextContents();
  expect(shown).toHaveLength(120);
  expect(new Set(shown).size, "120 distinct rows").toBe(120);
  expect(names.every((n) => shown.includes(n))).toBe(true);
  expect(pagingIsRight(await hops()), "limit <= 200 and the cursor of the previous answer").toBe(
    true,
  );
});

test("5A-41 120 members come by Load more, 50 per request, each with the previous cursor", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  test.setTimeout(300_000);
  const org = await api.createOrganization();
  // The creator is the 120th member.
  const users = await many(119, async () => {
    const user = await api.createUser();
    await api.setMember("organizations", org.id, user.id, "viewer");
    return user.email;
  });
  await signedIn(page, admin);
  await expect(signOutButton(page)).toBeVisible();
  const hops = trackPaging(page, `/api/v1/organizations/${org.id}/members`);
  await page.goto(`/organizations/${org.id}/members`);
  const grid = page.getByRole("grid", { name: messages.members.listTitle, exact: true });
  const emails = grid.getByRole("rowheader");
  await loadAll(
    page.getByRole("region", { name: messages.members.listTitle, exact: true }),
    emails,
  );
  const shown = await emails.allTextContents();
  expect(shown).toHaveLength(120);
  expect(new Set(shown).size, "120 distinct rows").toBe(120);
  expect(users.every((e) => shown.includes(e))).toBe(true);
  expect(pagingIsRight(await hops()), "limit <= 200 and the cursor of the previous answer").toBe(
    true,
  );
});

for (const list of ["the Users page", "the member picker"] as const) {
  test(`5A-41 120 users in ${list} come by Load more, 50 per request, each with the previous cursor`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    test.setTimeout(300_000);
    const users = await many(120, async () => (await api.createUser()).email);
    await signedIn(page, admin);
    await expect(signOutButton(page)).toBeVisible();
    const hops = trackPaging(page, "/api/v1/users");
    let scope: Locator;
    let rows: Locator;
    if (list === "the Users page") {
      await page.goto("/users");
      scope = page.getByRole("region", { name: messages.users.listTitle, exact: true });
      rows = page
        .getByRole("grid", { name: messages.users.title, exact: true })
        .getByRole("rowheader");
    } else {
      const org = await api.createOrganization();
      await page.goto(`/organizations/${org.id}/members`);
      await page.getByRole("button", { name: messages.members.add }).click();
      scope = dialogOf(page, messages.members.add);
      rows = scope
        .getByRole("grid", { name: messages.members.user, exact: true })
        .getByRole("rowheader");
    }
    await loadAll(scope, rows);
    const shown = await rows.allTextContents();
    expect(new Set(shown).size, "no row twice").toBe(shown.length);
    // The list is installation-wide and other tests add users: all 120 of this test show once.
    expect(users.every((e) => shown.filter((s) => s === e).length === 1)).toBe(true);
    expect(pagingIsRight(await hops()), "limit <= 200 and the cursor of the previous answer").toBe(
      true,
    );
  });
}

test("5A-42 a 200-character name and a 2000-character description do not scroll at 320 px", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const name = `Long${"x".repeat(196)}`;
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  const project = await api.createProject(ws.id, { name, description: "d".repeat(2000) });
  await page.setViewportSize({ width: 320, height: 800 });
  const noHorizontalScroll = () =>
    page.evaluate(
      () =>
        document.documentElement.scrollWidth <= document.documentElement.clientWidth &&
        document.body.scrollWidth <= document.body.clientWidth,
    );

  await openAs(page, signedIn, admin, `/organizations/${org.id}/workspaces/${ws.id}`);
  await expect(
    page
      .getByRole("list", { name: messages.project.listTitle })
      .getByRole("link", { name, exact: true }),
  ).toBeVisible();
  expect(await noHorizontalScroll(), "the project list scrolls sideways").toBe(true);

  await page.goto(`/projects/${project.id}`);
  await expect(page.getByRole("heading", { level: 1, name, exact: true })).toBeVisible();
  await expect(page.getByText("d".repeat(2000), { exact: true })).toBeVisible();
  expect(await noHorizontalScroll(), "the project page scrolls sideways").toBe(true);
});

test("5A-43 a stored name and description are shown as text and run no script", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const name = `<img src=x onerror="window.__x=1"> ${unique()}`;
  const description = "<script>window.__x=2</script>";
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  const project = await api.createProject(ws.id, { name, description });
  await openAs(page, signedIn, admin, `/organizations/${org.id}/workspaces/${ws.id}`);
  await expect(
    page
      .getByRole("list", { name: messages.project.listTitle })
      .getByRole("link", { name, exact: true }),
  ).toBeVisible();
  expect(await page.evaluate(() => window.__x)).toBeUndefined();

  await page.goto(`/projects/${project.id}`);
  await expect(page.getByRole("heading", { level: 1, name, exact: true })).toBeVisible();
  await expect(page.getByText(description, { exact: true })).toBeVisible();
  await expect(page.locator('main img[src="x"], main script')).toHaveCount(0);
  expect(await page.evaluate(() => window.__x)).toBeUndefined();
});

test("5A-44 a 500 on create-project shows the fixed text with the request id", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const suffix = unique();
  const requestId = `req-5a44-${suffix}`;
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  await openAs(page, signedIn, admin, `/organizations/${org.id}/workspaces/${ws.id}`);
  // The failpoint is read once at server start (it would fail the login's audit write too), so the
  // answer is stubbed in the browser; only the POST is held, the list GET passes.
  await page.route(
    (url) => url.pathname === `/api/v1/workspaces/${ws.id}/projects`,
    async (route) => {
      if (route.request().method() !== "POST") {
        await route.fallback();
        return;
      }
      await route.fulfill({
        status: 500,
        headers: { "content-type": "application/json", "x-request-id": requestId },
        body: JSON.stringify({ error: { code: "internal.error", message: "stubbed failure" } }),
      });
    },
  );
  await page.getByRole("button", { name: messages.project.new }).click();
  const dialog = dialogOf(page, messages.project.new);
  await fillDialog(dialog, {
    [messages.field.slug]: `proj-${suffix}`,
    [messages.field.name]: `Project ${suffix}`,
  });
  await submitOf(dialog).click();
  const alert = page.getByRole("alert");
  await expect(alert).toHaveCount(1);
  await expect(alert).toHaveText(messages.errors.generic(requestId));
});
