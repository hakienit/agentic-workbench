import {
  Button as RacButton,
  composeRenderProps,
  type ButtonProps as RacButtonProps,
} from "react-aria-components";
import { Spinner } from "./spinner";
import { cx, focusRing, withBase } from "./styles";

export type ButtonVariant = "primary" | "secondary" | "danger";

export interface ButtonProps extends RacButtonProps {
  variant?: ButtonVariant;
}

/** Wrap a press handler so it does nothing while pending. Pure; unit tested. */
export function blockWhilePending<A extends unknown[]>(
  isPending: boolean | undefined,
  handler: ((...args: A) => void) | undefined,
): ((...args: A) => void) | undefined {
  return isPending && handler ? () => {} : handler;
}

const base = cx(
  "inline-flex min-h-9 min-w-9 items-center justify-center gap-2 rounded-md px-4 py-1.5",
  "text-sm font-medium select-none transition-transform",
  "data-pressed:scale-[0.98] data-disabled:cursor-not-allowed data-disabled:opacity-50",
  "aria-disabled:cursor-progress aria-disabled:data-pressed:scale-100",
  focusRing,
);

const variants: Record<ButtonVariant, string> = {
  primary: "bg-accent text-on-accent data-hovered:bg-accent-hover",
  secondary: "border border-border-strong bg-surface text-fg data-hovered:bg-surface-muted",
  danger: "bg-danger text-on-accent data-hovered:bg-danger-hover",
};

/**
 * Action button. isPending shows a spinner and blocks presses. It is not forwarded to React
 * Aria: its pending announcer leaves role="img" nodes whose aria-labelledby dangles (axe
 * role-img-alt). Pending is aria-disabled instead, so the button keeps focus; a submit
 * button becomes type="button" so Enter in a field cannot resubmit. Announce progress in
 * the caller's live region.
 */
export function Button({
  variant = "primary",
  className,
  children,
  isPending,
  onPress,
  onPressStart,
  onPressEnd,
  onPressUp,
  onPressChange,
  onClick,
  type,
  ...props
}: ButtonProps) {
  return (
    <RacButton
      {...props}
      type={isPending && type === "submit" ? "button" : type}
      aria-disabled={isPending || props["aria-disabled"]}
      onPress={blockWhilePending(isPending, onPress)}
      onPressStart={blockWhilePending(isPending, onPressStart)}
      onPressEnd={blockWhilePending(isPending, onPressEnd)}
      onPressUp={blockWhilePending(isPending, onPressUp)}
      onPressChange={blockWhilePending(isPending, onPressChange)}
      onClick={blockWhilePending(isPending, onClick)}
      className={withBase(cx(base, variants[variant]), className)}
    >
      {composeRenderProps(children, (child) => (
        <>
          {isPending && <Spinner />}
          {child}
        </>
      ))}
    </RacButton>
  );
}
