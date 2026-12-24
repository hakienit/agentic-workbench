// The refresh of a list that must not keep an idle session alive (T-17, 8E-11): every 10 s until
// 5 minutes pass without pointer or key input, again after the next input. "Only while the document
// is visible" is TanStack Query's own rule for `refetchInterval`.
import { useEffect, useState } from "react";

export const REFRESH_MS = 10_000;
export const IDLE_LIMIT_MS = 5 * 60_000;

const INPUT_EVENTS = ["pointerdown", "pointermove", "keydown", "wheel"] as const;
// Capture: a component that stops propagation must not make its user look idle.
const LISTEN = { capture: true, passive: true } as const;

/**
 * Pure core. `onChange(false)` after IDLE_LIMIT_MS without input on `target`, `onChange(true)` at
 * the start and on every input (a state setter ignores a repeated value). Returns the cleanup.
 */
export function watchIdle(target: EventTarget, onChange: (active: boolean) => void): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const onInput = () => {
    clearTimeout(timer);
    timer = setTimeout(() => onChange(false), IDLE_LIMIT_MS);
    onChange(true);
  };
  for (const type of INPUT_EVENTS) target.addEventListener(type, onInput, LISTEN);
  onInput();
  return () => {
    clearTimeout(timer);
    for (const type of INPUT_EVENTS) target.removeEventListener(type, onInput, LISTEN);
  };
}

/** The `refetchInterval` of a query that follows the rule above. */
export function useIdleRefresh(): number | false {
  const [active, setActive] = useState(true);
  useEffect(() => watchIdle(document, setActive), []);
  return active ? REFRESH_MS : false;
}
