import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IDLE_LIMIT_MS, watchIdle } from "./use-idle-refresh";

describe("watchIdle", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  function start() {
    const target = new EventTarget();
    let active: boolean | undefined;
    const stop = watchIdle(target, (value) => (active = value));
    return { target, stop, active: () => active };
  }

  it("turns idle after 5 minutes without input, not before", () => {
    const t = start();
    expect(t.active()).toBe(true);
    vi.advanceTimersByTime(IDLE_LIMIT_MS - 1);
    expect(t.active()).toBe(true);
    vi.advanceTimersByTime(1);
    expect(t.active()).toBe(false);
  });

  it.each(["pointerdown", "pointermove", "keydown", "wheel"])(
    "%s restarts the 5 minutes and ends the idle time",
    (type) => {
      const t = start();
      vi.advanceTimersByTime(IDLE_LIMIT_MS - 1);
      t.target.dispatchEvent(new Event(type));
      vi.advanceTimersByTime(IDLE_LIMIT_MS - 1);
      expect(t.active()).toBe(true);
      vi.advanceTimersByTime(1);
      expect(t.active()).toBe(false);
      t.target.dispatchEvent(new Event(type));
      expect(t.active()).toBe(true);
    },
  );

  it("does nothing after the cleanup", () => {
    const t = start();
    t.stop();
    vi.advanceTimersByTime(IDLE_LIMIT_MS);
    expect(t.active()).toBe(true);
    expect(vi.getTimerCount()).toBe(0);
    t.target.dispatchEvent(new Event("keydown"));
    expect(vi.getTimerCount()).toBe(0);
  });
});
