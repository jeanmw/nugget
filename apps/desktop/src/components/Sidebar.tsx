import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import { useShortcut } from "@/lib/useShortcut";

const SIDEBAR_EXPANDED_KEY = "nugget.sidebar.expanded";

interface SidebarProps {
  /** Title shown in the rail when expanded. */
  title: string;
  /** Always-visible "Recommended next action" line shown at the top of
   *  the rail in both collapsed and expanded states. Optional. */
  pinned?: ReactNode;
  /** Body content shown only when expanded. */
  children: ReactNode;
}

/**
 * Anchored-toggleable right rail. Collapsed by default (~3rem icon-rail);
 * expands to ~22rem on click and persists the choice in localStorage.
 * The pinned slot stays visible at the top in both states so the
 * Recommended Next Action is always one glance away. Cmd+\ toggles.
 */
export default function Sidebar({
  title,
  pinned,
  children,
}: SidebarProps): JSX.Element {
  const [expanded, setExpanded] = useState(() => {
    try {
      return window.localStorage.getItem(SIDEBAR_EXPANDED_KEY) === "1";
    } catch {
      return false;
    }
  });

  useEffect(() => {
    try {
      window.localStorage.setItem(SIDEBAR_EXPANDED_KEY, expanded ? "1" : "0");
    } catch {
      /* ignore */
    }
  }, [expanded]);

  useShortcut("cmd+\\", () => setExpanded((v) => !v));

  return (
    <aside
      className={`flex flex-shrink-0 flex-col border-l border-border-subtle bg-surface-1 transition-[width] duration-200 ${
        expanded ? "w-[22rem]" : "w-12"
      }`}
      aria-label="Side panel"
    >
      <div className="flex items-center justify-between border-b border-border-subtle px-3 py-3">
        <button
          type="button"
          onClick={() => setExpanded((v) => !v)}
          className="flex h-7 w-7 items-center justify-center rounded text-text-muted transition-colors hover:bg-surface-2 hover:text-text-primary"
          aria-label={expanded ? "Collapse side panel" : "Expand side panel"}
          aria-expanded={expanded}
        >
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
            <path
              d={expanded ? "M10 4l-4 4 4 4" : "M6 4l4 4-4 4"}
              stroke="currentColor"
              strokeWidth="1.6"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </button>
        {expanded && (
          <span className="truncate text-xs font-semibold uppercase tracking-[0.12em] text-text-faint">
            {title}
          </span>
        )}
      </div>
      {pinned && (
        <div className={`border-b border-border-subtle ${expanded ? "px-4 py-3" : "px-2 py-3"}`}>
          {expanded ? (
            pinned
          ) : (
            <div
              className="flex justify-center text-text-muted"
              title="Recommended next action — expand the panel to read"
            >
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                <circle cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="1.5" />
                <path
                  d="M8 12l3 3 5-6"
                  stroke="currentColor"
                  strokeWidth="1.6"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
            </div>
          )}
        </div>
      )}
      {expanded && (
        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-4">{children}</div>
      )}
    </aside>
  );
}
