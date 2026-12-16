// WB-005 5A-65 to 5A-67: the Users screen (PM-16 (a)). The password typed in the dialog is a
// throwaway; it is recorded as a seed (CI-10) and compared to booleans only.
import type { Page } from "@playwright/test";
import { messages } from "../src/messages";
import { Api, newPassword, unique } from "./support/api";
import { expect, test } from "./support/fixtures";
import { openAs, reveal } from "./support/ui";

const usersGrid = (page: Page) =>
  page.getByRole("grid", { name: messages.users.title, exact: true });

/** Accounts whose email equals `email` ignoring case, read through the API (every page). */
async function accountsWithEmail(api: Api, email: string): Promise<number> {
  let count = 0;
  let cursor: string | undefined;
  for (let n = 0; n < 50; n += 1) {
    const query = new URLSearchParams({ limit: "200", ...(cursor ? { cursor } : {}) });
    const answer = await api.call<{ items: { email: string }[]; nextCursor?: string }>(
      "GET",
      `/api/v1/users?${query.toString()}`,
    );
    count += answer.items.filter((u) => u.email.toLowerCase() === email.toLowerCase()).length;
    cursor = answer.nextCursor;
    if (cursor === undefined) break;
  }
  return count;
}

async function openNewUser(page: Page) {
  await page.getByRole("button", { name: messages.users.new }).click();
  return page.getByRole("dialog", { name: messages.users.new });
}

test("5A-65 a created user is listed and the password is shown nowhere", async ({
  page,
  admin,
  signedIn,
  seed,
}) => {
  test.setTimeout(120_000);
  const suffix = unique();
  const email = `new-${suffix}@e2e.test`;
  const password = newPassword();
  seed(password);
  await openAs(page, signedIn, admin, "/users");
  const dialog = await openNewUser(page);
  await dialog.getByLabel(messages.field.email, { exact: true }).fill(email);
  await dialog.getByLabel(messages.field.displayName, { exact: true }).fill(`New ${suffix}`);
  await dialog.getByLabel(messages.field.password, { exact: true }).fill(password);
  await dialog.getByRole("button", { name: messages.form.submit, exact: true }).click();

  const region = page.getByRole("region", { name: messages.users.listTitle, exact: true });
  const row = usersGrid(page).getByRole("row", { name: email });
  await reveal(region, row);
  await expect(row).toContainText(`New ${suffix}`);

  const leaked = await page.evaluate(
    (secret) =>
      document.documentElement.outerHTML.includes(secret) ||
      document.body.innerText.includes(secret) ||
      Array.from(document.querySelectorAll("input")).some((i) => i.value.includes(secret)),
    password,
  );
  expect(leaked, "the password is in the page").toBe(false);
});

for (const kind of [
  "an email that exists in another letter case",
  "a password of fewer than 12 characters",
] as const) {
  test(`5A-66 ${kind} shows the server error on the field and adds no row`, async ({
    page,
    api,
    admin,
    signedIn,
    seed,
  }) => {
    const suffix = unique();
    const existing = await api.createUser({ email: `Mixed-${suffix}@e2e.test` });
    const duplicate = kind === "an email that exists in another letter case";
    const email = duplicate ? `mixed-${suffix}@e2e.test` : `short-${suffix}@e2e.test`;
    // Built at run time: a literal here would be copied into a failure's source excerpt (CI-10).
    // 10 random characters: below the 12 the server demands.
    const password = duplicate ? newPassword() : newPassword().slice(0, 10);
    seed(password);
    await openAs(page, signedIn, admin, "/users");
    const dialog = await openNewUser(page);
    const passwordField = dialog.getByLabel(messages.field.password, { exact: true });
    // The password field is a password field, for a new password, and never prefilled.
    await expect(passwordField).toHaveAttribute("type", "password");
    await expect(passwordField).toHaveAttribute("autocomplete", "new-password");
    await expect(passwordField).toHaveValue("");
    await dialog.getByLabel(messages.field.email, { exact: true }).fill(email);
    await dialog.getByLabel(messages.field.displayName, { exact: true }).fill(`Bad ${suffix}`);
    await passwordField.fill(password);
    await dialog.getByRole("button", { name: messages.form.submit, exact: true }).click();

    const field = dialog.getByLabel(duplicate ? messages.field.email : messages.field.password, {
      exact: true,
    });
    await expect(field).toHaveAttribute("aria-invalid", "true");
    await expect(field).toHaveAccessibleDescription(
      duplicate ? messages.errors["conflict.duplicate"] : messages.errors["input.invalid"],
    );
    // No account was added: one with the existing email, none with the rejected one.
    expect(await accountsWithEmail(api, existing.email)).toBe(1);
    if (!duplicate) {
      await expect(Api.signIn({ email, password })).rejects.toThrow();
    }
  });
}

test("5A-67 a user who is not an installation admin opening Users sees the not-allowed state", async ({
  page,
  api,
  signedIn,
}) => {
  const org = await api.createOrganization();
  const user = await api.createUser();
  await api.setMember("organizations", org.id, user.id, "admin");
  await openAs(page, signedIn, user, "/users");
  await expect(page.getByText(messages.state.notAllowed, { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: messages.users.new })).toHaveCount(0);
});
