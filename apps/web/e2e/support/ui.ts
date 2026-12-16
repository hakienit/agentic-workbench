// Helpers shared by the e2e specs (a spec cannot import another spec). Behaviour is the one the
// specs had before they were moved here; nothing in this file holds a secret.
import type { Locator, Page } from "@playwright/test";
import { messages } from "../../src/messages";
import type { Api, Credentials } from "./api";
import { expect } from "./fixtures";

export type SignedIn = (page: Page, user: Credentials) => Promise<void>;

// exact: the alert of a failed sign-out has a "Sign out again" button (5A-70).
export const signOutButton = (page: Page) =>
  page.getByRole("button", { name: messages.header.signOut, exact: true });

export const liveRegion = (page: Page) => page.locator("div[aria-live=polite][aria-atomic]");

/** Logs in through the page, then opens `path` (when given) as that user. */
export async function openAs(page: Page, signedIn: SignedIn, user: Credentials, path?: string) {
  await signedIn(page, user);
  await expect(signOutButton(page)).toBeVisible();
  if (path !== undefined) {
    await page.goto(path);
    await expect(signOutButton(page)).toBeVisible();
  }
}

/** Clicks "Load more" until `target` shows (lists are paged by 50 and tests share one database). */
export async function reveal(scope: Locator, target: Locator) {
  const more = scope.getByRole("button", { name: messages.state.loadMore });
  // The row may arrive with a refetch that still runs after the create: "not found" is never
  // concluded from one early look. Each round waits briefly for the row, then loads the next page
  // when the button is there and enabled (it is disabled while a fetch runs). Only a full minute
  // without the row fails.
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    const found = await expect(target)
      .toBeVisible({ timeout: 2_000 })
      .then(
        () => true,
        () => false,
      );
    if (found) return;
    if ((await more.count()) > 0 && (await more.isEnabled({ timeout: 1_000 }).catch(() => false))) {
      await more.click({ timeout: 2_000 }).catch(() => undefined);
    }
  }
  await expect(target).toBeVisible({ timeout: 1_000 });
}

/** Every request of `method` to `pathname` waits for release(); others pass. */
export async function hold(page: Page, pathname: string, method = "GET"): Promise<() => void> {
  let release: () => void = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(
    (url) => url.pathname === pathname,
    async (route) => {
      if (route.request().method() !== method) {
        await route.fallback();
        return;
      }
      await gate;
      await route.continue().catch(() => undefined);
    },
  );
  return release;
}

export interface Data {
  org: { id: string; name: string };
  ws: { id: string; name: string };
  project: { id: string; name: string };
}

/** One organization, workspace and project of the E2E admin, with unique names. */
export async function seedTree(api: Api): Promise<Data> {
  const org = await api.createOrganization();
  const ws = await api.createWorkspace(org.id);
  const project = await api.createProject(ws.id);
  return { org, ws, project };
}
