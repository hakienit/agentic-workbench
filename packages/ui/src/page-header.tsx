import type { ReactNode } from "react";

export interface PageHeaderProps {
  /** The page's one h1; also use it in document.title. */
  title: string;
  description?: ReactNode;
  /** Primary actions (for example a "New …" button), right-aligned, wrapping on narrow screens. */
  actions?: ReactNode;
}

/** Page heading block. Renders the only h1 of a page. */
export function PageHeader({ title, description, actions }: PageHeaderProps) {
  return (
    <header className="flex flex-wrap items-start justify-between gap-4">
      <div className="min-w-0 flex-1">
        <h1 className="text-2xl font-semibold text-heading wrap-anywhere">{title}</h1>
        {description && <p className="mt-1 text-sm text-fg-muted wrap-anywhere">{description}</p>}
      </div>
      {actions && <div className="flex shrink-0 flex-wrap items-center gap-2">{actions}</div>}
    </header>
  );
}
