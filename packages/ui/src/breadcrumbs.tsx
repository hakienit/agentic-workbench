import { ChevronRight } from "lucide-react";
import type { ReactNode } from "react";
import {
  Breadcrumb as RacBreadcrumb,
  Breadcrumbs as RacBreadcrumbs,
  Link as RacLink,
} from "react-aria-components";
import { cx, focusRing } from "./styles";

export interface BreadcrumbsProps {
  /** Accessible name of the navigation landmark; "Breadcrumbs" by default. */
  "aria-label"?: string;
  /** Breadcrumb elements, the last one is the current page. */
  children: ReactNode;
}

export function Breadcrumbs({ "aria-label": label = "Breadcrumbs", children }: BreadcrumbsProps) {
  return (
    <nav aria-label={label}>
      <RacBreadcrumbs className="flex flex-wrap items-center gap-1 text-sm">
        {children}
      </RacBreadcrumbs>
    </nav>
  );
}

export interface BreadcrumbProps {
  /** Target of the crumb. The last crumb is the current page: it gets aria-current="page" and no link. */
  href?: string;
  children: ReactNode;
}

export function Breadcrumb({ href, children }: BreadcrumbProps) {
  return (
    <RacBreadcrumb className="flex min-w-0 items-center gap-1">
      {({ isCurrent }) => (
        <>
          <RacLink
            href={isCurrent ? undefined : href}
            className={cx(
              "rounded-sm wrap-anywhere",
              isCurrent
                ? "font-medium text-fg"
                : "text-accent underline underline-offset-2 data-hovered:text-accent-hover",
              focusRing,
            )}
          >
            {children}
          </RacLink>
          {!isCurrent && (
            <ChevronRight
              aria-hidden="true"
              focusable="false"
              className="size-4 shrink-0 text-fg-subtle"
            />
          )}
        </>
      )}
    </RacBreadcrumb>
  );
}
