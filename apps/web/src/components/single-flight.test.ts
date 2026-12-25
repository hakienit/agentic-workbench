// 7A-13 to 7A-15: the shared guard and its five users.
import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import { createSingleFlight } from "./single-flight";

const deferred = <T = void>() => {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
};

describe("createSingleFlight", () => {
  it("7A-14 a second call while the task is pending does not run it", async () => {
    const run = createSingleFlight();
    const gate = deferred();
    const task = vi.fn(() => gate.promise);
    const first = run(task);
    const onBusy = vi.fn();
    expect(await run(task, onBusy)).toBeUndefined();
    expect(task).toHaveBeenCalledTimes(1);
    expect(onBusy).toHaveBeenCalledTimes(1);
    gate.resolve();
    await first;
  });

  it("7A-14 two calls in one tick run the task once", async () => {
    const run = createSingleFlight();
    const task = vi.fn(() => Promise.resolve());
    await Promise.all([run(task), run(task)]);
    expect(task).toHaveBeenCalledTimes(1);
  });

  it("is released after the task resolves, and returns its result", async () => {
    const run = createSingleFlight();
    const task = vi.fn(() => Promise.resolve(7));
    expect(await run(task)).toBe(7);
    expect(await run(task)).toBe(7);
    expect(task).toHaveBeenCalledTimes(2);
  });

  it("7A-15 is released after the task rejects, and the rejection reaches the caller", async () => {
    const run = createSingleFlight();
    const task = vi.fn().mockRejectedValueOnce(new Error("boom")).mockResolvedValueOnce("ok");
    await expect(run(task)).rejects.toThrow("boom");
    expect(await run(task)).toBe("ok");
    expect(task).toHaveBeenCalledTimes(2);
  });

  it("stays busy, and pending, after a task that called hold", async () => {
    const seen: boolean[] = [];
    const run = createSingleFlight((p) => seen.push(p));
    await run(async (hold) => hold());
    const task = vi.fn(() => Promise.resolve());
    expect(await run(task)).toBeUndefined();
    expect(task).not.toHaveBeenCalled();
    expect(seen).toEqual([true]);
  });

  it("reports pending true while running and false after, and not for an ignored call", async () => {
    const seen: boolean[] = [];
    const run = createSingleFlight((p) => seen.push(p));
    const gate = deferred();
    const first = run(() => gate.promise);
    await run(() => Promise.resolve());
    expect(seen).toEqual([true]);
    gate.resolve();
    await first;
    expect(seen).toEqual([true, false]);
  });
});

describe("7A-13 the submit handlers share the guard", () => {
  const files = ["../pages/login.tsx", "../components/create-dialog.tsx", "../pages/members.tsx"];
  for (const f of files) {
    const src = readFileSync(new URL(f, import.meta.url), "utf8");
    it(`${f} has no own guard ref and imports the shared hook`, () => {
      expect(src).not.toMatch(/\b(inFlight|retryInFlight|busy)\s*=\s*useRef/);
      expect(src).toMatch(
        /import \{[^}]*\buseSingleFlight\b[^}]*\} from "(\.\.\/components|\.)\/single-flight"/,
      );
    });
  }
});
