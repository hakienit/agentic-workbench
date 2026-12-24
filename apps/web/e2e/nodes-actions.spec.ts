// WB-008 part E2 (task E-04): activate, disable and enable on the Nodes page: 8E-24 to 8E-35, 8E-39,
// 8E-45 to 8E-54, and 8E-36 to 8E-43 for the three dialogs.
//
// Every test has an organization and users of its own. Node rows come from SQL (no route makes
// `unreachable`), from the real `wb-daemon` where the public-key hash matters, and from the real
// routes where a person disables or activates.
import type { Locator, Page, Request } from "@playwright/test";
import { messages } from "../src/messages";
import {
  Api,
  createAdminAccount,
  daemonMachine,
  enrollmentToken,
  seedNodes,
  sql,
  unique,
  type ApiUser,
  type Credentials,
  type Named,
  type NodeKind,
  type NodeStatus,
} from "./support/api";
import { expect, test } from "./support/fixtures";
import {
  axeViolations,
  failWith,
  hold,
  liveRegion,
  openAs,
  stub,
  tabTo,
  timeoutsFollowClock,
  watchCsp,
  type SignedIn,
} from "./support/ui";

const NODES_API = "/api/v1/nodes";
const WAITING = "Waiting for activation";
const ONLINE = "Online";
const DISABLED = "Disabled";

// The texts the criteria ask for, written out: a change of meaning in messages.ts fails here.
const SYSTEM_DISABLED = "The system disabled this node because its key may have been copied.";
const REGISTER_FIRST = `${SYSTEM_DISABLED} It must be registered again first.`;
const CHANGED_409 =
  "The node changed and was not activated. The list is being reloaded; check the node again.";
const CHANGED_OPEN =
  "The node changed while this dialog was open. Close it and check the node again.";
const COMPARE =
  "Compare this hash with the one wb-daemon status prints on the machine. Activate only if they are the same.";
const KEY_COPIED =
  "Do not enable a node whose key may have been copied. Leave it disabled and register it again.";
const AFTER_ENABLE: Record<NodeKind, string> = {
  shared: "It will wait for activation again. Start its daemon again on the machine.",
  personal: "It is allowed back online. Start its daemon again on the machine.",
};

type Action = "Activate" | "Disable" | "Enable";
type Who = "viewer" | "admin" | "installation admin";

const grid = (page: Page) => page.getByRole("grid", { name: messages.nodes.title, exact: true });
const row = (page: Page, name: string) => grid(page).getByRole("row", { name });
const statusCell = (page: Page, name: string) => row(page, name).getByRole("gridcell").nth(2);
// The control of a row is named after the node: "Disable <name>".
const control = (of: Locator, action: Action) =>
  of.getByRole("button", { name: new RegExp(`^${action} `) });
const dialog = (page: Page) => page.getByRole("alertdialog");
const confirmButton = (page: Page, action: Action) =>
  dialog(page).getByRole("button", { name: action, exact: true });
const cancelButton = (page: Page) =>
  dialog(page).getByRole("button", { name: messages.form.cancel, exact: true });
// The focus target around the alert and the list.
const listWrapper = (page: Page) =>
  page
    .locator("div[tabindex='-1']")
    .filter({ has: page.getByRole("heading", { level: 2, name: messages.nodes.listTitle }) });

/** The keyboard way to a row's button: the grid is one Tab stop, the arrows move inside it. */
async function keyboardTo(page: Page, name: string, action: Action) {
  const inGrid = () =>
    page.evaluate(() => document.activeElement?.closest('[role="grid"]') != null);
  for (let n = 0; n < 40 && !(await inGrid()); n += 1) await page.keyboard.press("Tab");
  expect(await inGrid(), "the grid is reached by Tab").toBe(true);
  const target = control(row(page, name), action);
  const reached = () => target.evaluate((el) => el === document.activeElement);
  for (let n = 0; n < 12 && !(await reached()); n += 1) await page.keyboard.press("ArrowRight");
  await expect(target).toBeFocused();
}

/** An organization of the test's own and a user in it. The installation admin is its org admin. */
async function scene(api: Api, who: Who): Promise<{ org: Named; user: ApiUser }> {
  const org = await api.createOrganization();
  const user = who === "installation admin" ? await createAdminAccount() : await api.createUser();
  await api.setMember("organizations", org.id, user.id, who === "viewer" ? "viewer" : "admin");
  return { org, user };
}

/** One seeded node with a name of its own. */
function seeded(
  org: Named,
  status: NodeStatus,
  more: Omit<Partial<Parameters<typeof seedNodes>[0]>, "organizationId" | "names" | "status"> = {},
) {
  const name = `node-${unique()}`;
  const [id] = seedNodes({ organizationId: org.id, names: [name], status, ...more });
  return { id: id!, name };
}

async function openNodes(page: Page, signedIn: SignedIn, user: Credentials) {
  await openAs(page, signedIn, user, "/nodes");
  await expect(grid(page)).toBeVisible();
}

async function open(page: Page, name: string, action: Action) {
  await control(row(page, name), action).click();
  await expect(dialog(page)).toBeVisible();
}

async function confirm(page: Page, action: Action) {
  await confirmButton(page, action).click();
  await expect(dialog(page)).toHaveCount(0);
}

/** The POSTs of the three actions a page sends. */
function watchActions(page: Page): Request[] {
  const sent: Request[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && /\/nodes\/[^/]+\/(activate|disable|enable)$/.test(r.url()))
      sent.push(r);
  });
  return sent;
}

const actionPath = (nodeId: string, action: Action) =>
  `${NODES_API}/${nodeId}/${action.toLowerCase()}`;

const answerTo = (page: Page, nodeId: string, action: Action) =>
  page.waitForResponse(
    (r) =>
      r.request().method() === "POST" && new URL(r.url()).pathname === actionPath(nodeId, action),
  );

/** Whether `control` can no longer be used: gone, disabled or aria-disabled. */
async function unusable(button: Locator): Promise<boolean> {
  if ((await button.count()) === 0) return true;
  return (await button.isDisabled()) || (await button.getAttribute("aria-disabled")) === "true";
}

/** A node in the state the action starts from: the status, and a scene whose user may do it. */
const START: Record<Action, { status: NodeStatus; who: Who; after: string }> = {
  Activate: { status: "pending", who: "installation admin", after: ONLINE },
  Disable: { status: "online", who: "admin", after: DISABLED },
  Enable: { status: "disabled", who: "admin", after: WAITING },
};
const ACTIONS = Object.keys(START) as Action[];
const done = (action: Action, name: string) => `${action}d node ${name}.`;

async function startOf(api: Api, action: Action, name?: string) {
  const { status, who } = START[action];
  const { org, user } = await scene(api, who);
  const nodeName = name ?? `node-${unique()}`;
  const [id] = seedNodes({
    organizationId: org.id,
    names: [nodeName],
    status,
    // A person disabled it, so that "Enable" is allowed.
    ...(status === "disabled" ? { disabledBy: user.id } : {}),
  });
  return { org, user, node: { id: id!, name: nodeName } };
}

// 8E-24 to 8E-28, 8E-35: activate ----------------------------------------------------------------

test("8E-24 a user who is not an installation admin has no Activate on a waiting shared node", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "admin");
  const node = seeded(org, "pending");
  await openNodes(page, signedIn, user);
  // The row has its controls: the one that is missing is "Activate".
  await expect(control(row(page, node.name), "Disable")).toBeVisible();
  await expect(control(row(page, node.name), "Activate")).toHaveCount(0);
});

for (const what of ["personal", "online", "unreachable", "disabled"] as const) {
  test(`8E-24 an installation admin has no Activate on a ${what} node`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { org, user } = await scene(api, "installation admin");
    const waiting = seeded(org, "pending");
    const other =
      what === "personal"
        ? seeded(org, "pending", { kind: "personal", ownerUserId: user.id })
        : seeded(org, what);
    await openNodes(page, signedIn, user);
    await expect(control(row(page, waiting.name), "Activate")).toBeVisible();
    await expect(row(page, other.name)).toBeVisible();
    await expect(control(row(page, other.name), "Activate")).toHaveCount(0);
  });
}

/** A shared node registered by the real daemon, waiting for activation. */
async function registered(api: Api, org: Named) {
  const machine = daemonMachine();
  machine.enroll(await enrollmentToken(api, { kind: "shared", organizationId: org.id }));
  return { machine, ...machine.status() };
}

/** The same node registered again on another machine: a new key and a new hash. */
async function registerAgain(api: Api, org: Named, nodeId: string): Promise<string> {
  const machine = daemonMachine();
  try {
    machine.enroll(
      await enrollmentToken(api, {
        kind: "shared",
        organizationId: org.id,
        reenrollNodeId: nodeId,
      }),
    );
    return machine.status().pubkeySha256;
  } finally {
    machine.remove();
  }
}

const onlyRow = (page: Page) =>
  grid(page)
    .getByRole("row")
    .filter({ has: page.getByRole("rowheader") });

test("8E-25 the activate dialog shows name, organization and the hash that wb-daemon status prints @engines", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "installation admin");
  const { machine, nodeId, pubkeySha256 } = await registered(api, org);
  try {
    expect(pubkeySha256).toMatch(/^[0-9a-f]{64}$/);
    await openNodes(page, signedIn, user);
    const name = (await onlyRow(page).getByRole("rowheader").textContent()) ?? "";
    await control(onlyRow(page), "Activate").click();
    await expect(page.getByRole("alertdialog", { name: "Activate node" })).toBeVisible();
    for (const text of [name, org.name, nodeId, COMPARE]) {
      await expect(dialog(page)).toContainText(text);
    }
    await expect(dialog(page).getByText(pubkeySha256, { exact: true })).toBeVisible();
  } finally {
    machine.remove();
  }
});

test("8E-26 confirming sends the hash of the dialog and the row stops waiting", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "installation admin");
  const { machine, nodeId, pubkeySha256 } = await registered(api, org);
  try {
    await openNodes(page, signedIn, user);
    await control(onlyRow(page), "Activate").click();
    await expect(dialog(page).getByText(pubkeySha256)).toBeVisible();
    const answered = answerTo(page, nodeId, "Activate");
    await confirm(page, "Activate");
    const response = await answered;
    expect(response.request().postDataJSON()).toEqual({ pubkeySha256 });
    expect(response.status()).toBe(200);
    await expect(onlyRow(page).getByRole("gridcell").nth(2)).toHaveText(ONLINE);
    await expect(control(onlyRow(page), "Activate")).toHaveCount(0);
  } finally {
    machine.remove();
  }
});

for (const action of ["Activate", "Disable"] as const) {
  test(`8E-27 cancelling the ${action.toLowerCase()} dialog sends no request`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, node } = await startOf(api, action);
    const sent = watchActions(page);
    await openNodes(page, signedIn, user);
    await open(page, node.name, action);
    await cancelButton(page).click();
    await expect(dialog(page)).toHaveCount(0);
    await page.evaluate(() => fetch("/healthz").then((r) => r.status));
    expect(sent).toHaveLength(0);
  });
}

test("8E-28 a node registered again while the dialog is open is not activated, and the list reloads", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "installation admin");
  const { machine, nodeId, pubkeySha256 } = await registered(api, org);
  try {
    await openNodes(page, signedIn, user);
    await control(onlyRow(page), "Activate").click();
    await expect(dialog(page).getByText(pubkeySha256)).toBeVisible();

    // No list answer reaches the page until the confirm: the dialog cannot learn of the change.
    const release = await hold(page, NODES_API);
    await registerAgain(api, org, nodeId);
    await expect(dialog(page).getByText(pubkeySha256), "premise: the old hash").toBeVisible();
    expect(await unusable(confirmButton(page, "Activate")), "premise: confirm works").toBe(false);
    const answered = answerTo(page, nodeId, "Activate");
    const reload = page.waitForRequest(
      (r) => r.method() === "GET" && new URL(r.url()).pathname === NODES_API,
    );
    await confirm(page, "Activate");
    expect((await answered).status()).toBe(409);
    await expect(page.getByRole("alert")).toHaveCount(1);
    await expect(page.getByRole("alert")).toHaveText(CHANGED_409);
    await reload;
    release();
    await expect(onlyRow(page).getByRole("gridcell").nth(2)).toHaveText(WAITING);
  } finally {
    machine.remove();
  }
});

test("8E-35 a refresh that brings another hash stops the confirm and says the node changed", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "installation admin");
  const { machine, nodeId, pubkeySha256 } = await registered(api, org);
  try {
    const sent = watchActions(page);
    await openAs(page, signedIn, user);
    await page.clock.install();
    await page.goto("/nodes");
    await control(onlyRow(page), "Activate").click();
    await expect(dialog(page).getByText(pubkeySha256)).toBeVisible();
    expect(await unusable(confirmButton(page, "Activate")), "premise: confirm works").toBe(false);

    const next = await registerAgain(api, org, nodeId);
    expect(next).not.toBe(pubkeySha256);
    const refreshed = page.waitForResponse(
      async (r) =>
        new URL(r.url()).pathname === NODES_API && (await r.text().catch(() => "")).includes(next),
    );
    await page.clock.runFor(10_000);
    await refreshed;
    await expect(dialog(page).getByRole("alert")).toHaveText(CHANGED_OPEN);
    await expect(confirmButton(page, "Activate")).toHaveAttribute("aria-disabled", "true");

    // The old hash comes back: the dialog still cannot confirm.
    sql(`UPDATE execution_node SET pubkey_sha256 = '${pubkeySha256}' WHERE id = '${nodeId}';`);
    const back = page.waitForResponse(
      async (r) =>
        new URL(r.url()).pathname === NODES_API &&
        (await r.text().catch(() => "")).includes(pubkeySha256),
    );
    await page.clock.runFor(10_000);
    await back;
    await expect(dialog(page).getByRole("alert")).toHaveText(CHANGED_OPEN);
    await expect(confirmButton(page, "Activate")).toHaveAttribute("aria-disabled", "true");
    await confirmButton(page, "Activate")
      .click({ force: true, timeout: 1_000 })
      .catch(() => undefined);
    await page.evaluate(() => fetch("/healthz").then((r) => r.status));
    expect(sent).toHaveLength(0);
  } finally {
    machine.remove();
  }
});

// 8E-29 to 8E-34: disable -------------------------------------------------------------------------

test("8E-29 every node that is not disabled has Disable, a disabled one has none", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "viewer");
  const enabled = [
    seeded(org, "pending"),
    seeded(org, "online"),
    seeded(org, "unreachable"),
    seeded(org, "online", { kind: "personal", ownerUserId: user.id }),
  ];
  const off = seeded(org, "disabled");
  await openNodes(page, signedIn, user);
  for (const node of enabled) await expect(control(row(page, node.name), "Disable")).toBeVisible();
  await expect(row(page, off.name)).toBeVisible();
  await expect(control(row(page, off.name), "Disable")).toHaveCount(0);
});

for (const kind of ["shared", "personal"] as const) {
  test(`8E-30 the disable dialog names the ${kind} node and says its connection is cut at once`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { org, user } = await scene(api, "admin");
    const node = seeded(org, "online", { kind, ownerUserId: user.id });
    await openNodes(page, signedIn, user);
    await open(page, node.name, "Disable");
    await expect(page.getByRole("alertdialog", { name: "Disable node" })).toBeVisible();
    for (const text of [
      node.name,
      messages.nodes.kinds[kind],
      org.name,
      node.id,
      "Its connection is cut at once.",
    ]) {
      await expect(dialog(page)).toContainText(text);
    }
  });
}

test("8E-30 two nodes with one name are told apart and the action reaches the chosen one @engines", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "admin");
  const name = `node-${unique()}`;
  const [first, second] = seedNodes({
    organizationId: org.id,
    names: [name, name],
    status: "online",
  });
  const single = seeded(org, "online");
  await openNodes(page, signedIn, user);

  const short = (id: string) => `ID ${id.slice(0, 8)}…${id.slice(-4)}`;
  expect(short(first!), "premise: the short ids differ").not.toBe(short(second!));
  const rowOf = (id: string) =>
    grid(page)
      .getByRole("row")
      .filter({ hasText: short(id) });
  for (const id of [first!, second!]) {
    await expect(rowOf(id).getByRole("rowheader")).toHaveText(`${name}${short(id)}`);
    await expect(
      rowOf(id).getByRole("button", { name: `Disable ${name} (${short(id)})`, exact: true }),
    ).toBeVisible();
  }
  // A name that occurs once: no id line and no id in the button's name.
  await expect(row(page, single.name).getByRole("rowheader")).toHaveText(single.name);
  await expect(
    grid(page).getByRole("button", { name: `Disable ${single.name}`, exact: true }),
  ).toBeVisible();

  await rowOf(second!)
    .getByRole("button", { name: /^Disable / })
    .click();
  await expect(dialog(page)).toContainText(second!);
  await expect(dialog(page)).not.toContainText(first!);
  await confirm(page, "Disable");
  await expect(rowOf(second!).getByRole("gridcell").nth(2)).toHaveText(DISABLED);
  await expect(rowOf(first!).getByRole("gridcell").nth(2)).toHaveText(ONLINE);
});

test("8E-31 confirming disable shows Disabled without a page reload", async ({
  page,
  api,
  signedIn,
}) => {
  const { user, node } = await startOf(api, "Disable");
  await openNodes(page, signedIn, user);
  let loads = 0;
  page.on("load", () => (loads += 1));
  await open(page, node.name, "Disable");
  await confirm(page, "Disable");
  await expect(statusCell(page, node.name)).toHaveText(DISABLED);
  await expect(control(row(page, node.name), "Disable")).toHaveCount(0);
  expect(loads).toBe(0);
});

for (const action of ["Activate", "Disable"] as const) {
  test(`8E-32 ${action.toLowerCase()} without the permission says not allowed and leaves the row`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { org, user } = await scene(api, action === "Activate" ? "installation admin" : "viewer");
    const node = seeded(org, START[action].status);
    await openNodes(page, signedIn, user);
    // A viewer gets the server's own 403; an installation admin can only get a stubbed one.
    if (action === "Activate") {
      await stub(
        page,
        actionPath(node.id, action),
        "POST",
        failWith(403, "auth.forbidden", "req-8e32"),
      );
    }
    const before = await statusCell(page, node.name).textContent();
    await open(page, node.name, action);
    const answered = answerTo(page, node.id, action);
    await confirm(page, action);
    expect((await answered).status()).toBe(403);
    await expect(page.getByRole("alert")).toHaveCount(1);
    await expect(page.getByRole("alert")).toContainText(messages.errors["auth.forbidden"]);
    await expect(statusCell(page, node.name)).toHaveText(before ?? "");
    await expect(control(row(page, node.name), action)).toBeVisible();
    await expect(row(page, node.name), "the focus is on the row").toBeFocused();
  });
}

/** The caller loses sight of the node while the dialog is open: the server answers 404. */
async function notFoundAfterLosingSight(page: Page, api: Api, signedIn: SignedIn, action: Action) {
  const { org, user, node } = await startOf(api, action);
  await openNodes(page, signedIn, user);
  await open(page, node.name, action);
  // No refresh until the confirm: a list without the node would stop an "Activate" (8E-35).
  const release = await hold(page, NODES_API);
  await api.removeMember("organizations", org.id, user.id);
  const answered = answerTo(page, node.id, action);
  await confirm(page, action);
  expect((await answered).status()).toBe(404);
  release();
  await expect(page.getByRole("alert")).toContainText(messages.errors.not_found);
  await expect(page.getByRole("rowheader").filter({ hasText: node.name })).toHaveCount(0);
  // The row is gone: the focus is on the list.
  await expect(listWrapper(page)).toBeFocused();
}

for (const action of ["Activate", "Disable"] as const) {
  test(`8E-33 ${action.toLowerCase()} of a node the caller no longer sees says not found and drops the row`, async ({
    page,
    api,
    signedIn,
  }) => {
    await notFoundAfterLosingSight(page, api, signedIn, action);
  });
}

/** A double click, then Enter, on confirm while the request is held. */
async function oneRequestOnly(page: Page, api: Api, signedIn: SignedIn, action: Action) {
  const { user, node } = await startOf(api, action);
  const sent = watchActions(page);
  await openNodes(page, signedIn, user);
  await open(page, node.name, action);
  const release = await hold(page, actionPath(node.id, action), "POST");
  const answered = answerTo(page, node.id, action);
  await confirmButton(page, action).dblclick();
  await page.keyboard.press("Enter");
  await confirmButton(page, action)
    .press("Enter", { timeout: 1_000 })
    .catch(() => undefined);
  await expect.poll(() => sent.length).toBeGreaterThan(0);
  release();
  expect((await answered).status()).toBe(200);
  await expect(dialog(page)).toHaveCount(0);
  await page.evaluate(() => fetch("/healthz").then((r) => r.status));
  expect(sent).toHaveLength(1);
}

for (const action of ["Activate", "Disable"] as const) {
  test(`8E-34 a double confirm of ${action.toLowerCase()} sends one request`, async ({
    page,
    api,
    signedIn,
  }) => {
    await oneRequestOnly(page, api, signedIn, action);
  });
}

/** Escape and an outside click while the answer is held: the dialog stays, one request. */
async function staysWhilePending(page: Page, api: Api, signedIn: SignedIn, action: Action) {
  const { user, node } = await startOf(api, action);
  const sent = watchActions(page);
  await openNodes(page, signedIn, user);
  await open(page, node.name, action);
  const release = await hold(page, actionPath(node.id, action), "POST");
  const answered = answerTo(page, node.id, action);
  await confirmButton(page, action).click();
  await expect.poll(() => sent.length).toBe(1);
  const frames = () =>
    page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  await page.mouse.click(5, 5);
  await frames();
  await expect(dialog(page), "an outside click closed the dialog").toBeVisible();
  await expect(cancelButton(page)).toBeDisabled();
  // After an outside click the focus comes back into the dialog; Escape needs it there.
  await expect
    .poll(() => page.evaluate(() => !!document.activeElement?.closest('[role="alertdialog"]')))
    .toBe(true);
  await page.keyboard.press("Escape");
  await frames();
  await expect(dialog(page), "Escape closed the dialog").toBeVisible();
  release();
  expect((await answered).status()).toBe(200);
  await expect(dialog(page)).toHaveCount(0);
  expect(sent).toHaveLength(1);
}

for (const action of ["Activate", "Disable"] as const) {
  test(`8E-34 the ${action.toLowerCase()} dialog cannot be closed while its request runs @engines`, async ({
    page,
    api,
    signedIn,
  }) => {
    await staysWhilePending(page, api, signedIn, action);
  });
}

for (const action of ACTIONS) {
  test(`8E-34 a ${action.toLowerCase()} without an answer ends after 30 s with an alert and a reload`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, node } = await startOf(api, action);
    await openAs(page, signedIn, user);
    await timeoutsFollowClock(page);
    await page.clock.install();
    await page.goto("/nodes");
    await open(page, node.name, action);
    await hold(page, actionPath(node.id, action), "POST");
    const sent = watchActions(page);
    await confirmButton(page, action).click();
    await expect.poll(() => sent.length).toBe(1);
    // A hidden tab does not refresh by itself: a list read from here on is the reload.
    await page.evaluate(() => {
      Object.defineProperty(document, "visibilityState", { get: () => "hidden" });
      window.dispatchEvent(new Event("visibilitychange"));
    });
    let reads = 0;
    page.on("request", (r) => {
      if (new URL(r.url()).pathname === NODES_API) reads += 1;
    });
    await page.clock.runFor(25_000);
    await expect(dialog(page), "still waiting after 25 s").toBeVisible();
    expect(reads, "premise: the list is not refreshed while the tab is hidden").toBe(0);
    // The server may have applied it: what the reload brings must reach the row.
    sql(`UPDATE execution_node SET name = name || ' seen' WHERE id = '${node.id}';`);

    await page.clock.runFor(6_000);
    await expect(dialog(page)).toHaveCount(0);
    await expect(page.getByRole("alert")).toHaveText(messages.form.noAnswer);
    await expect(row(page, `${node.name} seen`)).toBeVisible();
    await expect(row(page, `${node.name} seen`), "the focus is on the row").toBeFocused();
    expect(sent).toHaveLength(1);
  });
}

// 8E-45 to 8E-54: enable --------------------------------------------------------------------------

test("8E-45 each disabled node has Enable and no other node has one", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "viewer");
  const off = [
    seeded(org, "disabled"),
    seeded(org, "disabled", { kind: "personal", ownerUserId: user.id, disabledBy: user.id }),
  ];
  const on = [seeded(org, "pending"), seeded(org, "online"), seeded(org, "unreachable")];
  await openNodes(page, signedIn, user);
  for (const node of off) await expect(control(row(page, node.name), "Enable")).toBeVisible();
  for (const node of on) {
    await expect(row(page, node.name)).toBeVisible();
    await expect(control(row(page, node.name), "Enable")).toHaveCount(0);
  }
});

for (const kind of ["shared", "personal"] as const) {
  test(`8E-46 the enable dialog of a ${kind} node names it and says what follows`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { org, user } = await scene(api, "admin");
    const node = seeded(org, "disabled", { kind, ownerUserId: user.id, disabledBy: user.id });
    await openNodes(page, signedIn, user);
    await open(page, node.name, "Enable");
    await expect(page.getByRole("alertdialog", { name: "Enable node" })).toBeVisible();
    for (const text of [
      node.name,
      messages.nodes.kinds[kind],
      org.name,
      node.id,
      AFTER_ENABLE[kind],
      KEY_COPIED,
    ]) {
      await expect(dialog(page)).toContainText(text);
    }
  });
}

for (const kind of ["shared", "personal"] as const) {
  for (const how of ["disabled by a person", "enrolled again since it was disabled"] as const) {
    test(`8E-47 enabling a ${kind} node ${how} shows the state the server returns`, async ({
      page,
      api,
      signedIn,
    }) => {
      const { org, user } = await scene(api, "admin");
      const node = seeded(org, "disabled", {
        kind,
        ownerUserId: user.id,
        ...(how === "disabled by a person" ? { disabledBy: user.id } : { enrolledSince: true }),
      });
      await openNodes(page, signedIn, user);
      let loads = 0;
      page.on("load", () => (loads += 1));
      await open(page, node.name, "Enable");
      const answered = answerTo(page, node.id, "Enable");
      await confirm(page, "Enable");
      const returned = (await (await answered).json()) as { status: string };
      expect(returned.status).toBe(kind === "shared" ? "pending" : "online");
      await expect(statusCell(page, node.name)).toHaveText(kind === "shared" ? WAITING : ONLINE);
      await expect(control(row(page, node.name), "Enable")).toHaveCount(0);
      expect(loads).toBe(0);
    });
  }
}

test("8E-48 a shared node activated before, disabled and enabled again has Activate", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "installation admin");
  const pubkeySha256 = unique().repeat(7).slice(0, 64).padEnd(64, "0");
  const node = seeded(org, "pending", { pubkeySha256 });
  const admin = await Api.signIn({ email: user.email, password: user.password });
  await admin.call("POST", actionPath(node.id, "Activate"), { pubkeySha256 });
  await admin.dispose();
  await openNodes(page, signedIn, user);
  await expect(control(row(page, node.name), "Activate"), "premise: activated").toHaveCount(0);
  for (const action of ["Disable", "Enable"] as const) {
    await open(page, node.name, action);
    await confirm(page, action);
    await expect(statusCell(page, node.name)).toHaveText(action === "Disable" ? DISABLED : WAITING);
  }
  await expect(control(row(page, node.name), "Activate")).toBeVisible();
});

for (const who of ["a viewer", "the owner of a personal node an admin disabled"] as const) {
  test(`8E-49 enable by ${who} says not allowed and leaves the row`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { org, user } = await scene(api, "viewer");
    const boss = await api.createUser();
    await api.setMember("organizations", org.id, boss.id, "admin");
    const node =
      who === "a viewer"
        ? seeded(org, "disabled", { disabledBy: boss.id })
        : seeded(org, "disabled", { kind: "personal", ownerUserId: user.id, disabledBy: boss.id });
    await openNodes(page, signedIn, user);
    await open(page, node.name, "Enable");
    const answered = answerTo(page, node.id, "Enable");
    await confirm(page, "Enable");
    expect((await answered).status()).toBe(403);
    await expect(page.getByRole("alert")).toHaveCount(1);
    await expect(page.getByRole("alert")).toContainText(messages.errors["auth.forbidden"]);
    await expect(statusCell(page, node.name)).toHaveText(DISABLED);
    await expect(control(row(page, node.name), "Enable")).toBeVisible();
    await expect(row(page, node.name), "the focus is on the row").toBeFocused();
  });
}

test("8E-50 enable of a node the caller no longer sees says not found and drops the row", async ({
  page,
  api,
  signedIn,
}) => {
  await notFoundAfterLosingSight(page, api, signedIn, "Enable");
});

test("8E-51 cancelling the enable dialog sends no request", async ({ page, api, signedIn }) => {
  const { user, node } = await startOf(api, "Enable");
  const sent = watchActions(page);
  await openNodes(page, signedIn, user);
  await open(page, node.name, "Enable");
  await cancelButton(page).click();
  await expect(dialog(page)).toHaveCount(0);
  await page.evaluate(() => fetch("/healthz").then((r) => r.status));
  expect(sent).toHaveLength(0);
});

test("8E-52 a double confirm of enable sends one request", async ({ page, api, signedIn }) => {
  await oneRequestOnly(page, api, signedIn, "Enable");
});

test("8E-52 the enable dialog cannot be closed while its request runs @engines", async ({
  page,
  api,
  signedIn,
}) => {
  await staysWhilePending(page, api, signedIn, "Enable");
});

test("8E-53 enable of a node the system disabled says to register it again and leaves the row", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "admin");
  const node = seeded(org, "disabled");
  await openNodes(page, signedIn, user);
  await open(page, node.name, "Enable");
  const answered = answerTo(page, node.id, "Enable");
  await confirm(page, "Enable");
  expect((await answered).status()).toBe(409);
  await expect(page.getByRole("alert")).toHaveCount(1);
  await expect(page.getByRole("alert")).toHaveText(REGISTER_FIRST);
  await expect(statusCell(page, node.name)).toHaveText(DISABLED);
  await expect(control(row(page, node.name), "Enable")).toBeVisible();
  await expect(row(page, node.name), "the focus is on the row").toBeFocused();
});

test("8E-54 the enable dialog says the system disabled the node, only when it did", async ({
  page,
  api,
  signedIn,
}) => {
  const { org, user } = await scene(api, "admin");
  const bySystem = seeded(org, "disabled");
  const byPerson = seeded(org, "disabled", { disabledBy: user.id });
  await openNodes(page, signedIn, user);
  await open(page, bySystem.name, "Enable");
  await expect(dialog(page)).toContainText(SYSTEM_DISABLED);
  await cancelButton(page).click();
  await expect(dialog(page)).toHaveCount(0);
  await open(page, byPerson.name, "Enable");
  await expect(dialog(page)).toContainText(byPerson.id);
  await expect(dialog(page)).not.toContainText("The system disabled");
});

// 8E-36 to 8E-43 for the three dialogs -----------------------------------------------------------

for (const action of ACTIONS) {
  test(`8E-36 the ${action.toLowerCase()} dialog and the page after it have no axe violation`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, node } = await startOf(api, action);
    await openNodes(page, signedIn, user);
    await open(page, node.name, action);
    expect(await axeViolations(page)).toEqual([]);
    await confirm(page, action);
    await expect(statusCell(page, node.name)).toHaveText(START[action].after);
    expect(await axeViolations(page)).toEqual([]);
  });

  test(`8E-37 ${action.toLowerCase()} completes with the keyboard only @engines`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, node } = await startOf(api, action);
    await openNodes(page, signedIn, user);
    await keyboardTo(page, node.name, action);
    await page.keyboard.press("Enter");
    await expect(dialog(page)).toBeVisible();
    await tabTo(page, confirmButton(page, action));
    await page.keyboard.press("Enter");
    await expect(dialog(page)).toHaveCount(0);
    await expect(statusCell(page, node.name)).toHaveText(START[action].after);
  });

  test(`8E-38 Escape closes the ${action.toLowerCase()} dialog and returns the focus to its opener @engines`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, node } = await startOf(api, action);
    await openNodes(page, signedIn, user);
    const opener = control(row(page, node.name), action);
    await keyboardTo(page, node.name, action);
    await page.keyboard.press("Enter");
    await expect(dialog(page)).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialog(page)).toHaveCount(0);
    await expect(opener).toBeFocused();
  });

  test(`8E-39 after ${action.toLowerCase()} removes its own control the focus stays in the node list @engines`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, node } = await startOf(api, action);
    await openNodes(page, signedIn, user);
    const opener = control(row(page, node.name), action);
    await keyboardTo(page, node.name, action);
    await page.keyboard.press("Enter");
    await tabTo(page, confirmButton(page, action));
    await page.keyboard.press("Enter");
    await expect(dialog(page)).toHaveCount(0);
    await expect(statusCell(page, node.name)).toHaveText(START[action].after);
    await expect(opener).toHaveCount(0);
    await expect(row(page, node.name), "the focus goes to the row of the node").toBeFocused();
    // And it stays: the refreshed list must not drop it afterwards.
    await page.waitForLoadState("networkidle");
    await expect(row(page, node.name)).toBeFocused();
  });

  test(`8E-40 a successful ${action.toLowerCase()} is said in a polite live region`, async ({
    page,
    api,
    signedIn,
  }) => {
    const { user, node } = await startOf(api, action);
    await openNodes(page, signedIn, user);
    await expect(liveRegion(page)).toHaveText("");
    await open(page, node.name, action);
    await confirm(page, action);
    await expect(liveRegion(page)).toHaveText(done(action, node.name));
    await expect(liveRegion(page)).toHaveAttribute("aria-live", "polite");
  });
}

test("8E-41 the three dialogs raise no CSP violation and stay on their origin @engines", async ({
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
  const { org, user } = await scene(api, "installation admin");
  const node = seeded(org, "pending");
  await openNodes(page, signedIn, user);
  for (const action of ["Activate", "Disable", "Enable"] as const) {
    await open(page, node.name, action);
    await confirm(page, action);
    await expect(statusCell(page, node.name)).toHaveText(START[action].after);
  }
  await page.waitForLoadState("networkidle");
  expect(violations()).toEqual([]);
  expect(foreign, "requests to another origin").toEqual([]);
});

const BIDI = "\u061c\u200e\u200f\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069";
const escaped = (text: string) =>
  Array.from(
    text,
    (c) => `\\u{${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}}`,
  ).join("");

for (const [what, raw, shown, hidden] of [
  [
    "markup",
    '<img src="x" onerror="window.wbPwned=1"><b>bold</b>',
    '<img src="x" onerror="window.wbPwned=1"><b>bold</b>',
    "",
  ],
  ["bidirectional controls", `a${BIDI}b`, `a${escaped(BIDI)}b`, BIDI],
] as const) {
  for (const action of ACTIONS) {
    test(`8E-42 a name holding ${what} is shown as text in the ${action.toLowerCase()} dialog and after it`, async ({
      page,
      api,
      signedIn,
    }) => {
      const suffix = unique();
      const { user } = await startOf(api, action, raw + suffix);
      await openNodes(page, signedIn, user);
      await expect(onlyRow(page).getByRole("rowheader")).toHaveText(shown + suffix);
      const clean = async (of: Locator) => {
        await expect(of).toContainText(shown + suffix);
        await expect(of.locator("img, b")).toHaveCount(0);
        // Attributes too: no raw character anywhere in the markup.
        const left = await of.evaluate(
          (el, chars) => Array.from(chars).some((c) => el.outerHTML.includes(c)),
          hidden,
        );
        expect(left, "a hidden character is in the markup").toBe(false);
      };
      // The names of the row's buttons hold the name as well.
      await clean(grid(page));
      await control(onlyRow(page), action).click();
      await clean(dialog(page));
      await confirm(page, action);
      await clean(liveRegion(page));
      expect(await page.evaluate(() => (window as { wbPwned?: number }).wbPwned)).toBeUndefined();
    });
  }
}

const noPageScroll = (page: Page) =>
  page.evaluate(() => {
    const e = document.documentElement;
    return e.scrollWidth <= e.clientWidth;
  });

for (const action of ACTIONS) {
  test(`8E-43 a 255 character name makes no horizontal page scroll in the ${action.toLowerCase()} dialog at 320 px @engines`, async ({
    page,
    api,
    signedIn,
  }) => {
    await page.setViewportSize({ width: 320, height: 640 });
    const name = unique().padEnd(255, "W");
    const { user } = await startOf(api, action, name);
    await openNodes(page, signedIn, user);
    expect(await noPageScroll(page), "page").toBe(true);
    await control(onlyRow(page), action).click();
    await expect(dialog(page)).toContainText(name);
    expect(await noPageScroll(page), "dialog").toBe(true);
    // The dialog itself must not scroll sideways either: its overlay would hide that from the page.
    expect(
      await dialog(page).evaluate(
        (el) => el.parentElement!.scrollWidth <= el.parentElement!.clientWidth,
      ),
      "the dialog's panel",
    ).toBe(true);
    await confirm(page, action);
    await expect(liveRegion(page)).toHaveText(done(action, name));
    expect(await noPageScroll(page), "page after the action").toBe(true);
  });
}
