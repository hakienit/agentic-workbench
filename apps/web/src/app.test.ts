// The tree under the session guard belongs to one user. There is no DOM in the unit setup, so this
// pins what React decides a remount by: the key of what the guard returns. A `/me` answer for another
// user can arrive with no loading state between, so nothing else unmounts the first user's pages.
import type { ReactElement } from "react";
import { describe, expect, it, vi } from "vitest";
import { startNewSessionGeneration } from "./api/client";
import { RequireSession } from "./app";
import { useMe, type Me } from "./session";

vi.mock("./session", async (original) => ({
  ...(await original<typeof import("./session")>()),
  useMe: vi.fn(),
}));

const user = (id: string, displayName: string) => ({ id, displayName }) as Me;

/** What the guard returns for this answer of `/me` (it calls no other hook). */
function treeFor(me: Me): ReactElement {
  vi.mocked(useMe).mockReturnValue({ data: me } as ReturnType<typeof useMe>);
  return RequireSession();
}

describe("RequireSession", () => {
  it("remounts everything under it for another user, with no loading state between", () => {
    const first = treeFor(user("u1", "Ann"));
    const second = treeFor(user("u2", "Bob"));
    expect(second.type).toBe(first.type);
    expect(second.key).not.toBe(first.key);
  });

  it("remounts for a new session of the same user", () => {
    const before = treeFor(user("u1", "Ann"));
    startNewSessionGeneration();
    expect(treeFor(user("u1", "Ann")).key).not.toBe(before.key);
  });

  it("keeps the tree for a new answer about the same user in the same session", () => {
    expect(treeFor(user("u1", "Ann B.")).key).toBe(treeFor(user("u1", "Ann")).key);
  });
});
