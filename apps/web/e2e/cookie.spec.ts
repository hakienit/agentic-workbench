// WB-005 5A-62 and 5A-63 (discovery, ĐX-58) and WB-003 3A-37: does the browser keep the session
// cookie on http://127.0.0.1 and http://localhost? Over http on loopback the cookie has no `Secure`
// (WB-003 amendment D-3). The tests assert the page, never the Set-Cookie header and never
// page.request: the user logs in through the page, the page is reloaded, and the signed-in header
// must still show (the page's own call to /me answered 200).
//
// A case that fails after the first step (the login page loads) is a candidate finding (PM-13), not a
// flake: with a dropped cookie the first list call may answer 401 and send the page back to login,
// so the failure can show in the "log in" step as well as after the reload. Whoever records it adds
// `test.fail(<condition>, "ĐX-58 finding <date>")` to that case; none is set before a real run.
import type { Page } from "@playwright/test";
import { once } from "node:events";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { messages } from "../src/messages";
import type { Credentials } from "./support/api";
import { expect, test, type HostForm } from "./support/fixtures";
import { signOutButton } from "./support/ui";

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

// 3A-37, the upgrade case: a build before D-3 set a `Secure` cookie over http, and the browser may
// still hold it. Not a secret: a made-up value that no server session has.
const OLD = "old-secure-cookie";

/** Sets that cookie from a real http response, on a port of its own (cookies ignore the port). */
async function oldBuild(form: HostForm) {
  const servers: Server[] = [];
  let port = 0;
  for (const address of form === "localhost" ? ["127.0.0.1", "::1"] : ["127.0.0.1"]) {
    const server = createServer((_, res) => {
      res.setHeader("Set-Cookie", `wb_session=${OLD}; Path=/; Secure; HttpOnly; SameSite=Lax`);
      res.end("seeded");
    });
    try {
      await once(server.listen(port, address), "listening");
    } catch (error) {
      if (address === "::1") continue; // no IPv6 loopback here
      throw error;
    }
    port = (server.address() as AddressInfo).port;
    servers.push(server);
  }
  return {
    url: `http://${form}:${port}/`,
    close: () => {
      for (const server of servers) {
        server.closeAllConnections();
        server.close();
      }
    },
  };
}

for (const form of HOSTS) {
  test(`3A-37 an old Secure wb_session on ${form} does not block sign-in or sign-out @engines`, async ({
    page,
    api,
    hostURL,
    seed,
    browserName,
  }) => {
    const origin = hostURL(form);
    const user = await api.createUser();
    const holdsOld = async () =>
      (await page.context().cookies()).some((c) => c.name === "wb_session" && c.value === OLD);

    const old = await oldBuild(form);
    try {
      await page.goto(old.url);
      const kept = await holdsOld();
      // WebKit's answer depends on the OS (macOS 26 never stores it), so only these two
      // assertions are left out there; everything after them applies to every engine.
      const assertsOld = browserName !== "webkit";
      if (assertsOld) expect(kept, "the old cookie is stored").toBe(true);

      const login = page.waitForRequest((r) => new URL(r.url()).pathname === "/api/v1/auth/login");
      await loginAndReload(page, origin, user, seed);
      const sent = ((await (await login).allHeaders())["cookie"] ?? "").includes(OLD);
      console.log(
        `3A-37 ${browserName} ${form}: ${kept && sent ? "old Secure cookie stored and sent with the sign-in" : `old cookie not exercised (stored: ${kept}, sent: ${sent})`}`,
      );
      if (assertsOld) expect(sent, "the sign-in request carried the old cookie").toBe(true);
      expect(await holdsOld(), "the old value is gone after the sign-in").toBe(false);

      await signOutButton(page).click();
      const loginHeading = page.getByRole("heading", { level: 1, name: messages.login.title });
      await expect(loginHeading).toBeVisible();
      // The clearing cookie worked; a server-side revocation alone would pass the steps below.
      // A boolean, so that a failure prints no cookie value.
      await expect
        .poll(async () => (await page.context().cookies()).some((c) => c.name === "wb_session"), {
          message: "the browser holds no wb_session cookie after the sign-out",
        })
        .toBe(false);
      await page.reload();
      await expect(loginHeading).toBeVisible();
      // The login page alone does not prove it: a page behind the session guard must end there too.
      await page.goto(`${origin}/`);
      await expect(loginHeading).toBeVisible();
    } finally {
      old.close();
    }
  });
}
