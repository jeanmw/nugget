import { useCallback, useEffect, useState } from "react";
import type { ReactNode } from "react";
import { useShortcut } from "@/lib/useShortcut";

const SIDEBAR_EXPANDED_KEY = "nugget.sidebar.expanded";

// Below this window width the expanded 22rem rail leaves the main column too
// cramped to read (it's the app's own default window width — see
// tauri.conf.json), so we auto-collapse the rail and restore the user's saved
// preference once there's room again. `min-w-0` + `overflow-x-auto` on the
// tab strip already stop the earlier tab-overlap; this is the readability half.
const COMFORTABLE_MIN_PX = 900;

function readExpandedPref(): boolean {
  try {
    return window.localStorage.getItem(SIDEBAR_EXPANDED_KEY) === "1";
  } catch {
    return false;
  }
}

function isNarrow(): boolean {
  try {
    return window.matchMedia(`(max-width: ${COMFORTABLE_MIN_PX - 1}px)`).matches;
  } catch {
    return false;
  }
}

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
  // Effective open state: the saved preference, but never open while the
  // window is too narrow to show the rail without cramping the main column.
  const [expanded, setExpanded] = useState(
    () => readExpandedPref() && !isNarrow(),
  );

  // A toggle is an explicit user choice, so it persists. The width-driven
  // auto-collapse below must NOT persist, or widening the window back would
  // no longer restore the rail.
  const toggle = useCallback(() => {
    setExpanded((v) => {
      const next = !v;
      try {
        window.localStorage.setItem(SIDEBAR_EXPANDED_KEY, next ? "1" : "0");
      } catch {
        /* ignore */
      }
      return next;
    });
  }, []);

  // Collapse when the window crosses below the comfortable width; restore the
  // saved preference when it crosses back above. Fires only on threshold
  // crossings, so manual toggles between crossings are preserved, and neither
  // transition writes to localStorage.
  useEffect(() => {
    const mq = window.matchMedia(`(max-width: ${COMFORTABLE_MIN_PX - 1}px)`);
    const apply = () => setExpanded(mq.matches ? false : readExpandedPref());
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, []);

  useShortcut("cmd+\\", toggle);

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
          onClick={toggle}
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
