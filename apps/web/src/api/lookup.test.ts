// F-04 unit tests of the pure helpers of the name walks (DEP-4). Criterion tests are QA's.
import { describe, expect, it } from "vitest";
import { findById, MAX_WALK_PAGES, nameOf } from "./lookup";

const item = (id: string) => ({ id, name: `name-${id}` });

describe("findById", () => {
  it("stops at the hit and sends the previous cursor each time", async () => {
    const calls: (string | undefined)[] = [];
    const pages = new Map([
      [undefined, { items: [item("a")], nextCursor: "c1" }],
      ["c1", { items: [item("b")], nextCursor: "c2" }],
      ["c2", { items: [item("c")] }],
    ]);
    const found = await findById(async (cursor) => {
      calls.push(cursor);
      return pages.get(cursor) ?? { items: [] };
    }, "b");
    expect(found).toEqual(item("b"));
    expect(calls).toEqual([undefined, "c1"]);
  });

  it("returns null when the pages run out", async () => {
    const found = await findById(async () => ({ items: [item("a")] }), "zzz");
    expect(found).toBeNull();
  });

  it("gives up after MAX_WALK_PAGES pages", async () => {
    let calls = 0;
    const found = await findById(async () => {
      calls += 1;
      return { items: [], nextCursor: "next" };
    }, "x");
    expect(found).toBeNull();
    expect(calls).toBe(MAX_WALK_PAGES);
  });

  it("stops the walk at an aborted signal and sends no further request", async () => {
    const controller = new AbortController();
    const calls: (string | undefined)[] = [];
    const walk = findById(
      async (cursor, signal) => {
        calls.push(cursor);
        expect(signal).toBe(controller.signal);
        controller.abort();
        return { items: [item("a")], nextCursor: "c1" };
      },
      "zzz",
      controller.signal,
    );
    await expect(walk).rejects.toThrow();
    expect(calls).toEqual([undefined]);
  });

  it("does not start when the signal is already aborted", async () => {
    const controller = new AbortController();
    controller.abort();
    let calls = 0;
    await expect(
      findById(
        async () => {
          calls += 1;
          return { items: [] };
        },
        "x",
        controller.signal,
      ),
    ).rejects.toThrow();
    expect(calls).toBe(0);
  });

  it("lets a failed request through", async () => {
    await expect(
      findById(async () => {
        throw new Error("boom");
      }, "x"),
    ).rejects.toThrow("boom");
  });
});

describe("nameOf", () => {
  it("shows the generic text while pending, the id when nothing was found, else the name", () => {
    expect(nameOf(undefined, "id-1", "Organization")).toBe("Organization");
    expect(nameOf(null, "id-1", "Organization")).toBe("id-1");
    expect(nameOf({ name: "Acme" }, "id-1", "Organization")).toBe("Acme");
  });
});
