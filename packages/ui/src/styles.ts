import { composeRenderProps } from "react-aria-components";

/** Join class names, dropping falsy parts. */
export function cx(...parts: (string | false | null | undefined)[]): string {
  return parts.filter(Boolean).join(" ");
}

/**
 * Keyboard focus ring (WCAG 2.4.7, 2.4.11). React Aria sets data-focus-visible only for
 * keyboard focus. outline-0 first: outline-none would also zero the style the ring relies on.
 */
export const focusRing =
  "outline-0 data-focus-visible:outline-2 data-focus-visible:outline-offset-2 data-focus-visible:outline-focus";

/** Merge the base classes with a caller className that is a string or a render-prop function. */
export function withBase<T>(base: string, className: string | ((values: T) => string) | undefined) {
  return composeRenderProps(className, (cls) => cx(base, cls));
}
