import { useEffect, useRef } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { useSearchParams } from "react-router-dom";
import { useShortcut } from "@/lib/useShortcut";

export interface TabSpec {
  /** Stable id used in the `?tab=` query param. */
  id: string;
  /** Display label in the tablist. */
  label: string;
  /** Panel content to render when this tab is active. */
  content: ReactNode;
  /** Optional badge — e.g. count, dot, etc. — shown right of the label. */
  badge?: ReactNode;
}

interface TabsProps {
  tabs: TabSpec[];
  /** Defaults to the first tab if `?tab=` is missing or unrecognized. */
  defaultTabId?: string;
  /** Whether to register cmd+1..cmd+N hotkeys for the first 4 tabs.
   *  Defaults to true; pass false for tabs nested in dialogs. */
  hotkeys?: boolean;
}

/**
 * Accessible horizontal tabs with arrow-key navigation, `?tab=` deep
 * linking, and cmd+1..4 hotkeys (the first four tabs only — matches the
 * shortcut chord registry in `useShortcut.ts`). Active tab persists in
 * the URL so reloading or sharing a link lands on the same view.
 */
export default function Tabs({
  tabs,
  defaultTabId,
  hotkeys = true,
}: TabsProps): JSX.Element {
  const [searchParams, setSearchParams] = useSearchParams();
  const tabFromUrl = searchParams.get("tab");
  const validIds = tabs.map((t) => t.id);
  const activeId =
    tabFromUrl && validIds.includes(tabFromUrl)
      ? tabFromUrl
      : (defaultTabId ?? tabs[0]?.id ?? "");

  const tablistRef = useRef<HTMLDivElement>(null);

  const setActive = (id: string) => {
    const next = new URLSearchParams(searchParams);
    next.set("tab", id);
    setSearchParams(next, { replace: true });
  };

  // cmd+1..4 jump to the corresponding tab.
  useShortcut("cmd+1", () => {
    if (hotkeys && tabs[0]) setActive(tabs[0].id);
  });
  useShortcut("cmd+2", () => {
    if (hotkeys && tabs[1]) setActive(tabs[1].id);
  });
  useShortcut("cmd+3", () => {
    if (hotkeys && tabs[2]) setActive(tabs[2].id);
  });
  useShortcut("cmd+4", () => {
    if (hotkeys && tabs[3]) setActive(tabs[3].id);
  });

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    const idx = validIds.indexOf(activeId);
    if (idx < 0) return;
    const nextIdx =
      e.key === "ArrowLeft"
        ? (idx - 1 + tabs.length) % tabs.length
        : (idx + 1) % tabs.length;
    const nextId = tabs[nextIdx]!.id;
    setActive(nextId);
    // Move focus to the newly active tab so screen readers track.
    requestAnimationFrame(() => {
      const btn = tablistRef.current?.querySelector<HTMLButtonElement>(
        `[data-tab-id="${nextId}"]`,
      );
      btn?.focus();
    });
  };

  // If the URL ever contains an unknown tab id, normalize it on mount.
  useEffect(() => {
    if (tabFromUrl && !validIds.includes(tabFromUrl)) {
      setActive(activeId);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tabFromUrl]);

  const activeTab = tabs.find((t) => t.id === activeId) ?? tabs[0];

  return (
    <div className="flex flex-col">
      <div
        ref={tablistRef}
        role="tablist"
        aria-label="Sections"
        onKeyDown={onKeyDown}
        className="flex items-stretch gap-1 border-b border-border-subtle px-8"
      >
        {tabs.map((tab) => {
          const isActive = tab.id === activeId;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              data-tab-id={tab.id}
              aria-selected={isActive}
              tabIndex={isActive ? 0 : -1}
              onClick={() => setActive(tab.id)}
              className={`relative inline-flex items-center gap-2 px-4 py-3 text-sm font-medium transition-colors ${
                isActive
                  ? "text-text-primary"
                  : "text-text-muted hover:text-text-primary"
              }`}
            >
              <span>{tab.label}</span>
              {tab.badge !== undefined && tab.badge !== null && (
                <span className="text-xs">{tab.badge}</span>
              )}
              {isActive && (
                <span
                  className="absolute inset-x-0 -bottom-px h-[2px] bg-brand"
                  aria-hidden="true"
                />
              )}
            </button>
          );
        })}
      </div>
      <div role="tabpanel" aria-labelledby={activeTab?.id}>
        {activeTab?.content}
      </div>
    </div>
  );
}
