import type { ReactNode } from "react";

interface PageHeaderProps {
  title: ReactNode;
  subtitle?: ReactNode;
  actions?: ReactNode;
  /** Reserved for the Phase C breadcrumb slot. */
  leading?: ReactNode;
}

export default function PageHeader({
  title,
  subtitle,
  actions,
  leading,
}: PageHeaderProps): JSX.Element {
  return (
    <header className="border-b border-border-subtle bg-surface-0 px-4 py-3 sm:px-8 sm:py-5">
      <div className="mx-auto max-w-6xl">
        {leading && <div className="mb-2">{leading}</div>}
        <div className="flex items-start justify-between gap-3">
          <div className="min-w-0 flex-1">
            <h1 className="truncate font-display text-base font-bold leading-tight text-text-primary sm:text-2xl">
              {title}
            </h1>
            {subtitle && (
              <div className="mt-1 text-xs text-text-muted sm:text-sm">
                {subtitle}
              </div>
            )}
          </div>
          {actions && (
            <div className="flex items-center gap-2">{actions}</div>
          )}
        </div>
      </div>
    </header>
  );
}
