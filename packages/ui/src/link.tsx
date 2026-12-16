import { Link as RacLink, type LinkProps } from "react-aria-components";
import { cx, focusRing, withBase } from "./styles";

/** Navigation link. Client-side routing needs RouterProvider at the app root. */
export function Link(props: LinkProps) {
  return (
    <RacLink
      {...props}
      className={withBase(
        cx(
          "rounded-sm text-accent underline underline-offset-2 wrap-anywhere data-hovered:text-accent-hover",
          "data-disabled:cursor-default data-disabled:text-fg data-disabled:no-underline",
          focusRing,
        ),
        props.className,
      )}
    />
  );
}
