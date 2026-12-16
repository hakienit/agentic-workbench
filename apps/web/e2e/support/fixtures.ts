// The `test` and `expect` of every e2e spec (WB-005 tasks 2.7): specs import them from here,
// never from @playwright/test.
//
// The URLs come from process.env at test time, not from playwright.config.ts: the config is
// evaluated before globalSetup runs, so it cannot know the ports. `baseURL` is therefore a
// fixture that reads WB_E2E_URL when a test starts.
//
// The fixture callback is named `provide`, not Playwright's usual `use`: react-hooks/rules-of-hooks
// reads `use(...)` as a React hook.
import { test as base, expect, type Page } from "@playwright/test";
import { messages } from "../../src/messages";
import { Api, recordSeed, requireEnv, type Credentials } from "./api";

export type HostForm = "127.0.0.1" | "localhost";

interface Fixtures {
  /** The `throttle` server (WB_LOGIN_FAIL_LIMIT=2): 5A-22 only. */
  throttleURL: string;
  /** The main server under the other host form (5A-62, 5A-63). */
  hostURL: (form: HostForm) => string;
  /** The installation admin created by globalSetup. */
  admin: Credentials;
  /** An API client signed in as that admin, closed after the test. */
  api: Api;
  /** Records a secret in the seeds file, so the scan of 5A-64 looks for it. */
  seed: (value: string) => void;
  /** Logs in through the login page and records the session cookie value as a seed. */
  signedIn: (page: Page, user: Credentials) => Promise<void>;
}

export const test = base.extend<Fixtures>({
  // Overrides the built-in option: the config sets none, and this one is read per test.
  // eslint-disable-next-line no-empty-pattern
  baseURL: async ({}, provide) => {
    await provide(requireEnv("WB_E2E_URL"));
  },

  // eslint-disable-next-line no-empty-pattern
  throttleURL: async ({}, provide) => {
    await provide(requireEnv("WB_E2E_THROTTLE_URL"));
  },

  // eslint-disable-next-line no-empty-pattern
  hostURL: async ({}, provide) => {
    const main = new URL(requireEnv("WB_E2E_URL"));
    await provide((form) => {
      const url = new URL(main);
      url.hostname = form;
      return url.origin;
    });
  },

  // eslint-disable-next-line no-empty-pattern
  admin: async ({}, provide) => {
    await provide({
      email: requireEnv("WB_E2E_ADMIN_EMAIL"),
      password: requireEnv("WB_E2E_ADMIN_PASSWORD"),
    });
  },

  // eslint-disable-next-line no-empty-pattern
  api: async ({}, provide) => {
    const api = await Api.admin();
    try {
      await provide(api);
    } finally {
      await api.dispose();
    }
  },

  // eslint-disable-next-line no-empty-pattern
  seed: async ({}, provide) => {
    await provide(recordSeed);
  },

  signedIn: async ({ seed }, provide) => {
    await provide(async (page, user) => {
      await page.goto("/login");
      await page.getByLabel(messages.login.email).fill(user.email);
      await page.getByLabel(messages.login.password, { exact: true }).fill(user.password);
      await page.getByRole("button", { name: messages.login.submit }).click();
      // The cookie is HttpOnly and never read by the page: the browser's jar is the evidence.
      await expect
        .poll(async () => (await page.context().cookies()).some((c) => c.name === "wb_session"), {
          message: "the browser holds a wb_session cookie after login",
        })
        .toBe(true);
      const cookie = (await page.context().cookies()).find((c) => c.name === "wb_session");
      if (cookie) seed(cookie.value);
    });
  },
});

export { expect };
