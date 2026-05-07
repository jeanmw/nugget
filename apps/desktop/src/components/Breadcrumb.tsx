import { Link } from "react-router-dom";
import type { ReactNode } from "react";

export interface Crumb {
  label: ReactNode;
  /** Render as a link when set; the last crumb in a chain is typically
   *  the current page and so omits `to`. */
  to?: string;
}

interface BreadcrumbProps {
  items: Crumb[];
}

/**
 * Compact breadcrumb chain rendered above the page title in PageHeader's
 * `leading` slot. Last crumb is the current page (rendered as text); the
 * preceding ones are links back up the hierarchy.
 */
export default function Breadcrumb({ items }: BreadcrumbProps): JSX.Element | null {
  if (items.length === 0) return null;
  return (
    <nav
      aria-label="Breadcrumb"
      className="flex items-center gap-1.5 text-xs text-text-faint"
    >
      <ol className="flex items-center gap-1.5">
        {items.map((crumb, i) => {
          const isLast = i === items.length - 1;
          return (
            <li key={i} className="flex items-center gap-1.5">
              {crumb.to && !isLast ? (
                <Link
                  to={crumb.to}
                  className="rounded transition-colors hover:text-text-muted"
                >
                  {crumb.label}
                </Link>
              ) : (
                <span
                  className={isLast ? "text-text-muted" : ""}
                  aria-current={isLast ? "page" : undefined}
                >
                  {crumb.label}
                </span>
              )}
              {!isLast && (
                <span aria-hidden="true" className="text-text-faint/60">
                  ›
                </span>
              )}
            </li>
          );
        })}
      </ol>
    </nav>
  );
}
