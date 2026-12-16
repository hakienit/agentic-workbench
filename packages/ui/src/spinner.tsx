import { LoaderCircle } from "lucide-react";
import { cx } from "./styles";

export interface SpinnerProps {
  className?: string;
}

/** Decorative: the text beside it ("Loading…") carries the meaning; aria-hidden. */
export function Spinner({ className }: SpinnerProps) {
  return (
    <LoaderCircle
      aria-hidden="true"
      focusable="false"
      className={cx("size-4 shrink-0 animate-spin motion-reduce:animate-none", className)}
    />
  );
}
