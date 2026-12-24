// WB-005 5A-45 to 5A-50: the Members tab of a scope. Locators follow the screen's contract: the
// table is the grid named "Members"; a row is found by the email (the row header); the role select
// is the button named "Role of <Name> (<email>)"; Remove is the button named
// "Remove <Name> (<email>)", and the dialog's own confirm button is "Remove" (exact).
import type { Locator, Page } from "@playwright/test";
import { messages } from "../src/messages";
import type { ApiUser, Role } from "./support/api";
import { expect, test } from "./support/fixtures";
import { hold, liveRegion, openAs, reveal, timeoutsFollowClock } from "./support/ui";

const membersGrid = (page: Page) =>
  page.getByRole("grid", { name: messages.members.listTitle, exact: true });
const labelOf = (user: Pick<ApiUser, "displayName" | "email">) =>
  `${user.displayName} (${user.email})`;

async function chooseRole(page: Page, select: Locator, role: Role) {
  await select.click();
  await page.getByRole("option", { name: messages.role[role], exact: true }).click();
}

interface MembersAnswer {
  items: { userId: string; role: Role }[];
}

for (const scope of ["organizations", "workspaces", "projects"] as const) {
  test(`5A-45 the Members tab of ${scope.slice(0, -1)} scope shows email, display name and role of two members`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    const org = await api.createOrganization();
    const ws = await api.createWorkspace(org.id);
    const project = await api.createProject(ws.id);
    const a = await api.createUser();
    const b = await api.createUser();
    const ids = { organizations: org.id, workspaces: ws.id, projects: project.id };
    const paths = {
      organizations: `/organizations/${org.id}/members`,
      workspaces: `/organizations/${org.id}/workspaces/${ws.id}/members`,
      projects: `/projects/${project.id}/members`,
    };
    // Members exist exactly at one scope: an organization already has its creator, so one more
    // makes two; a workspace and a project start empty and get two.
    const expected: { user: Pick<ApiUser, "displayName" | "email">; role: Role }[] = [
      { user: a, role: "maintainer" },
    ];
    await api.setMember(scope, ids[scope], a.id, "maintainer");
    if (scope === "organizations") {
      expected.push({ user: { displayName: "", email: admin.email }, role: "admin" });
    } else {
      await api.setMember(scope, ids[scope], b.id, "viewer");
      expected.push({ user: b, role: "viewer" });
    }
    await openAs(page, signedIn, admin, paths[scope]);
    const grid = membersGrid(page);
    await expect(grid.getByRole("rowheader")).toHaveCount(2);
    for (const { user, role } of expected) {
      const row = grid.getByRole("row", { name: user.email });
      await expect(row).toBeVisible();
      await expect(row.getByRole("rowheader")).toHaveText(user.email);
      if (user.displayName !== "") await expect(row).toContainText(user.displayName);
      await expect(
        row.getByRole("button", { name: messages.members.roleOf("").trim() }),
      ).toContainText(messages.role[role]);
    }
  });
}

test("5A-46 an installation admin picks a user and a role and the table shows them", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  test.setTimeout(120_000);
  const org = await api.createOrganization();
  const user = await api.createUser();
  await openAs(page, signedIn, admin, `/organizations/${org.id}/members`);
  await page.getByRole("button", { name: messages.members.add }).click();
  const dialog = page.getByRole("dialog", { name: messages.members.add });
  await expect(
    dialog.getByRole("region", { name: messages.members.pickerTitle, exact: true }),
  ).toBeVisible();
  const row = dialog
    .getByRole("grid", { name: messages.members.user, exact: true })
    .getByRole("row", { name: user.email });
  await reveal(dialog, row);
  await row.click();
  await chooseRole(page, dialog.getByRole("button", { name: messages.field.role }), "maintainer");
  await dialog.getByRole("button", { name: messages.members.addSubmit, exact: true }).click();

  const added = membersGrid(page).getByRole("row", { name: user.email });
  await expect(added).toBeVisible();
  await expect(
    added.getByRole("button", { name: messages.members.roleOf(labelOf(user)) }),
  ).toContainText(messages.role.maintainer);
});

test("5A-46 an added member whose answer is lost is said so and the list is read again", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  test.setTimeout(120_000);
  const org = await api.createOrganization();
  const user = await api.createUser();
  await openAs(page, signedIn, admin, `/organizations/${org.id}/members`);
  await page.getByRole("button", { name: messages.members.add }).click();
  const dialog = page.getByRole("dialog", { name: messages.members.add });
  const row = dialog
    .getByRole("grid", { name: messages.members.user, exact: true })
    .getByRole("row", { name: user.email });
  await reveal(dialog, row);
  await row.click();
  await chooseRole(page, dialog.getByRole("button", { name: messages.field.role }), "maintainer");
  // The server does it; the answer does not arrive.
  await page.route(
    (url) => url.pathname === `/api/v1/organizations/${org.id}/members/${user.id}`,
    async (route) => {
      await route.fetch();
      await route.abort("failed");
    },
  );
  const reload = page.waitForRequest(
    (r) =>
      r.method() === "GET" &&
      new URL(r.url()).pathname === `/api/v1/organizations/${org.id}/members`,
  );
  await dialog.getByRole("button", { name: messages.members.addSubmit, exact: true }).click();
  await expect(dialog.getByRole("alert")).toHaveText(messages.form.noAnswer);
  await reload;
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(membersGrid(page).getByRole("row", { name: user.email })).toBeVisible();
});

test("5A-47 a role changed in the row shows the new role after the answer", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const user = await api.createUser();
  await api.setMember("organizations", org.id, user.id, "viewer");
  await openAs(page, signedIn, admin, `/organizations/${org.id}/members`);
  const row = membersGrid(page).getByRole("row", { name: user.email });
  const select = row.getByRole("button", { name: messages.members.roleOf(labelOf(user)) });
  await expect(select).toContainText(messages.role.viewer);
  await chooseRole(page, select, "operator");
  await expect(select).toContainText(messages.role.operator);
  await expect(liveRegion(page)).toHaveText(
    messages.done.memberSet(user.displayName, messages.role.operator),
  );
  const members = await api.call<MembersAnswer>("GET", `/api/v1/organizations/${org.id}/members`);
  expect(members.items.find((m) => m.userId === user.id)?.role).toBe("operator");
});

test("5A-48 Remove and a confirmed dialog that names the user removes the row", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const user = await api.createUser();
  await api.setMember("organizations", org.id, user.id, "viewer");
  await openAs(page, signedIn, admin, `/organizations/${org.id}/members`);
  const row = membersGrid(page).getByRole("row", { name: user.email });
  await row
    .getByRole("button", { name: messages.members.removeNamed(labelOf(user)), exact: true })
    .click();
  const confirm = page.getByRole("alertdialog");
  await expect(confirm).toContainText(messages.members.removeConfirm(labelOf(user)));
  await confirm.getByRole("button", { name: messages.members.confirm, exact: true }).click();
  await expect(liveRegion(page)).toHaveText(messages.done.memberRemoved(user.displayName));
  await expect(row).toHaveCount(0);
  const members = await api.call<MembersAnswer>("GET", `/api/v1/organizations/${org.id}/members`);
  expect(members.items.some((m) => m.userId === user.id)).toBe(false);
});

test("5A-48 a removal in flight cannot be dismissed and ends after 30 s with an alert", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const user = await api.createUser();
  await api.setMember("organizations", org.id, user.id, "viewer");
  await openAs(page, signedIn, admin);
  await timeoutsFollowClock(page);
  await page.clock.install();
  await page.goto(`/organizations/${org.id}/members`);
  await membersGrid(page)
    .getByRole("row", { name: user.email })
    .getByRole("button", { name: messages.members.removeNamed(labelOf(user)), exact: true })
    .click();
  const dialog = page.getByRole("alertdialog");
  await hold(page, `/api/v1/organizations/${org.id}/members/${user.id}`, "DELETE");
  const sent = page.waitForRequest((r) => r.method() === "DELETE");
  await dialog.getByRole("button", { name: messages.members.confirm, exact: true }).click();
  await sent;
  await page.mouse.click(5, 5);
  await expect
    .poll(() => page.evaluate(() => !!document.activeElement?.closest('[role="alertdialog"]')))
    .toBe(true);
  await page.keyboard.press("Escape");
  await page.clock.runFor(25_000);
  await expect(dialog, "still waiting after 25 s").toBeVisible();

  await page.clock.runFor(6_000);
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveText(messages.form.noAnswer);
  await expect(membersGrid(page).getByRole("row", { name: user.email })).toBeVisible();
});

test("5A-49 Remove and a cancelled dialog sends no DELETE and the row stays", async ({
  page,
  api,
  admin,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const user = await api.createUser();
  await api.setMember("organizations", org.id, user.id, "viewer");
  await openAs(page, signedIn, admin, `/organizations/${org.id}/members`);
  const deletes: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "DELETE") deletes.push(r.url());
  });
  const row = membersGrid(page).getByRole("row", { name: user.email });
  await row
    .getByRole("button", { name: messages.members.removeNamed(labelOf(user)), exact: true })
    .click();
  const confirm = page.getByRole("alertdialog");
  await expect(confirm).toContainText(messages.members.removeConfirm(labelOf(user)));
  await confirm.getByRole("button", { name: messages.members.cancel, exact: true }).click();
  await expect(confirm).toHaveCount(0);
  await expect(row).toBeVisible();
  expect(deletes, "no DELETE request was sent").toEqual([]);
});

for (const action of ["removes themselves", "lowers their own role"] as const) {
  test(`5A-50 the only admin of an organization who ${action} sees the last-admin text`, async ({
    page,
    api,
    admin,
    signedIn,
  }) => {
    // A new organization has its creator (the E2E admin) as its one active admin.
    const org = await api.createOrganization();
    await openAs(page, signedIn, admin, `/organizations/${org.id}/members`);
    const row = membersGrid(page).getByRole("row", { name: admin.email });
    await expect(row).toBeVisible();
    if (action === "removes themselves") {
      await row.getByRole("button", { name: messages.members.remove }).click();
      await page
        .getByRole("alertdialog")
        .getByRole("button", { name: messages.members.confirm, exact: true })
        .click();
    } else {
      await chooseRole(
        page,
        row.getByRole("button", { name: messages.members.roleOf("").trim() }),
        "maintainer",
      );
    }
    const alert = page.getByRole("alert");
    await expect(alert).toHaveCount(1);
    await expect(alert).toHaveText(messages.errors["conflict.last_admin"]);
  });
}
