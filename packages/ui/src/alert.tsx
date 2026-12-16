import { CircleAlert, CircleCheck, TriangleAlert } from "lucide-react";
import type { ComponentPropsWithoutRef } from "react";
import { cx } from "./styles";

export type AlertVariant = "danger" | "warning";

export interface AlertProps extends ComponentPropsWithoutRef<"div"> {
  variant?: AlertVariant;
}

const tone: Record<AlertVariant, string> = {
  danger: "border-danger bg-danger-subtle text-danger-fg",
  warning: "border-warning bg-warning-bg text-warning",
};

/** Error or warning message, announced at once (role="alert"). Icon plus text, never colour alone. */
export function Alert({ variant = "danger", className, children, ...props }: AlertProps) {
  const Icon = variant === "danger" ? CircleAlert : TriangleAlert;
  return (
    <div
      {...props}
      role="alert"
      className={cx(
        "flex items-start gap-2 rounded-md border p-3 text-sm",
        tone[variant],
        className,
      )}
    >
      <Icon aria-hidden="true" focusable="false" className="mt-0.5 size-4 shrink-0" />
      <div className="min-w-0 wrap-anywhere">{children}</div>
    </div>
  );
}

export type StatusVariant = "neutral" | "success";

export interface StatusProps extends ComponentPropsWithoutRef<"div"> {
  variant?: StatusVariant;
}

/** Non-urgent message such as "Loading…" or a success note (role="status", polite). */
export function Status({ variant = "neutral", className, children, ...props }: StatusProps) {
  return (
    <div
      {...props}
      role="status"
      className={cx(
        "flex items-center gap-2 text-sm",
        variant === "success" ? "text-success" : "text-fg-muted",
        className,
      )}
    >
      {variant === "success" && (
        <CircleCheck aria-hidden="true" focusable="false" className="size-4 shrink-0" />
      )}
      <div className="min-w-0 wrap-anywhere">{children}</div>
    </div>
  );
}
