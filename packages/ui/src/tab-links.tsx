import { Link } from "react-aria-components";
import { cx, focusRing } from "./styles";

export interface TabLinkItem {
  id: string;
  href: string;
  label: string;
}

export interface TabLinksProps {
  /** Accessible name of the navigation landmark (for example "Organization sections"). */
  "aria-label": string;
  items: TabLinkItem[];
  /** id of the item for the page shown: it gets aria-current="page". */
  current: string;
}

/**
 * Navigation links styled as tabs. These are real links (each tab is its own URL), not an
 * ARIA tablist: the current one carries aria-current, and middle-click works.
 */
export function TabLinks({ "aria-label": label, items, current }: TabLinksProps) {
  return (
    <nav aria-label={label}>
      <ul className="flex flex-wrap gap-x-4 border-b border-border">
        {items.map((item) => {
          const isCurrent = item.id === current;
          return (
            <li key={item.id} className="min-w-0">
              <Link
                href={item.href}
                aria-current={isCurrent ? "page" : undefined}
                className={cx(
                  "-mb-px inline-flex min-h-9 items-center border-b-2 px-1 text-sm font-medium wrap-anywhere",
                  isCurrent
                    ? "border-accent text-fg"
                    : "border-transparent text-fg-muted data-hovered:border-border-strong data-hovered:text-fg",
                  focusRing,
                )}
              >
                {item.label}
              </Link>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}
