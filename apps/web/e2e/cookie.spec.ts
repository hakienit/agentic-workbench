// WB-005 5A-62 and 5A-63 (discovery, ĐX-58): does the browser keep the session cookie, which has
// `Secure`, on http://127.0.0.1 and http://localhost? The test asserts the page, never the
// Set-Cookie header and never page.request: the user logs in through the page, the page is
// reloaded, and the signed-in header must still show (the page's own call to /me answered 200).
//
// A case that fails after the first step (the login page loads) is a candidate finding (PM-13), not a
// flake: with a dropped cookie the first list call may answer 401 and send the page back to login,
// so the failure can show in the "log in" step as well as after the reload. Whoever records it adds
// `test.fail(<condition>, "ĐX-58 finding <date>")` to that case; none is set before a real run.
import type { Page } from "@playwright/test";
import { messages } from "../src/messages";
import type { Credentials } from "./support/api";
import { expect, test, type HostForm } from "./support/fixtures";

const HOSTS: HostForm[] = ["127.0.0.1", "localhost"];

async function loginAndReload(
  page: Page,
  origin: string,
  user: Credentials & { displayName: string },
  seed: (value: string) => void,
) {
  await test.step(`the login page loads from ${origin} (a failure here is a setup error)`, async () => {
    await page.goto(`${origin}/login`);
    await expect(page.getByRole("heading", { level: 1, name: messages.login.title })).toBeVisible();
  });
  await test.step("log in through the page", async () => {
    await page.getByLabel(messages.login.email).fill(user.email);
    await page.getByLabel(messages.login.password, { exact: true }).fill(user.password);
    await page.getByRole("button", { name: messages.login.submit }).click();
    await expect(page.getByText(messages.header.signedInAs(user.displayName))).toBeVisible();
  });
  const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
  if (cookie) seed(cookie.value);
  await test.step("reload: the browser kept the cookie and the page is still signed in", async () => {
    await page.reload();
    await expect(page.getByText(messages.header.signedInAs(user.displayName))).toBeVisible();
  });
}

for (const form of HOSTS) {
  test(`5A-62 the login survives a reload on ${form} @engines`, async ({
    page,
    api,
    hostURL,
    seed,
  }) => {
    const user = await api.createUser();
    await loginAndReload(page, hostURL(form), user, seed);
  });
}

for (const form of HOSTS) {
  test(`5A-63 the login survives a reload in Google Chrome on ${form} @chrome`, async ({
    page,
    api,
    hostURL,
    seed,
  }) => {
    const user = await api.createUser();
    await loginAndReload(page, hostURL(form), user, seed);
  });
}
