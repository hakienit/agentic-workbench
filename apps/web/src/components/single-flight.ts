// One guard for "run this async action at most once at a time" (5A-23). It replaces the hand-written
// ref + pending state + finally block of the submit handlers. The in-flight flag is a plain variable,
// not React state: two activations in one tick must run the task once.
import { useState } from "react";

/** `hold` keeps the guard busy for good: see createSingleFlight. */
type Task<T> = (hold: () => void) => Promise<T>;

export type SingleFlight = <T>(task: Task<T>, onBusy?: () => void) => Promise<T | undefined>;

/**
 * Pure core. `run(task)` starts the task unless one is in flight; the flag is released when the task
 * settles, by resolve or by reject (a rejection reaches the caller), unless the task called `hold`.
 * A form that goes away after a success calls it: it stays mounted and enabled until the router or
 * the dialog has rendered, and an activation in that moment must send nothing (5A-23). Never call it
 * in a form that stays: nothing releases the flag, a new mount gets a new guard. A call made while busy does not
 * start the task, calls `onBusy` and resolves at once with `undefined` (it does not wait for the first
 * call: the callers' behaviour was "return" before this guard existed). `onPending` follows the flag.
 */
export function createSingleFlight(onPending?: (pending: boolean) => void): SingleFlight {
  let busy = false;
  return async (task, onBusy) => {
    if (busy) {
      onBusy?.();
      return undefined;
    }
    busy = true;
    onPending?.(true);
    let held = false;
    try {
      return await task(() => {
        held = true;
      });
    } finally {
      if (!held) {
        busy = false;
        onPending?.(false);
      }
    }
  };
}

/**
 * `run` is stable across renders. `pending` is true while a task runs (for the spinner and
 * `aria-disabled`); pass `trackPending = false` when the caller does not render it, so the guard
 * causes no extra render. The choice is fixed for the life of the component.
 */
export function useSingleFlight(trackPending = true): { run: SingleFlight; pending: boolean } {
  const [pending, setPending] = useState(false);
  const [run] = useState(() => createSingleFlight(trackPending ? setPending : undefined));
  return { run, pending };
}
