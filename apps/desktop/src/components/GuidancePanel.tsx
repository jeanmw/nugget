import { motion, AnimatePresence } from "framer-motion";
import type { GuidanceCardRow, GuidanceKind } from "@/lib/types";

const KIND_LABEL: Record<GuidanceKind, string> = {
  follow_up: "Follow up on",
  might_be_missing: "You might be missing",
  verify: "Verify",
};

interface GuidancePanelProps {
  cards: GuidanceCardRow[];
  isOpen: boolean;
  onToggle: () => void;
  onDismiss: (id: number) => void;
  /** Hide the dismiss button and the empty-state hint in read-only views. */
  readOnly?: boolean;
}

export default function GuidancePanel({
  cards,
  isOpen,
  onToggle,
  onDismiss,
  readOnly = false,
}: GuidancePanelProps): JSX.Element {
  const visibleCards = cards.filter((c) => !c.dismissed);

  return (
    <>
      {/* Collapsed tab — always visible so the panel can be reopened. */}
      <button
        type="button"
        onClick={onToggle}
        className={`fixed right-0 top-24 z-20 flex items-center gap-2 rounded-l-lg border border-r-0 border-border-subtle bg-surface-1 px-3 py-2 text-xs text-text-muted shadow-sm transition-all hover:bg-surface-2 ${
          isOpen ? "translate-x-full opacity-0 pointer-events-none" : ""
        }`}
        aria-label="Open additional guidance"
      >
        <span className="text-base leading-none">💡</span>
        <span className="font-medium">Guidance</span>
        {visibleCards.length > 0 && (
          <span className="inline-flex h-5 min-w-[20px] items-center justify-center rounded-full bg-accent/20 px-1.5 text-[10px] font-semibold text-accent">
            {visibleCards.length}
          </span>
        )}
      </button>

      <AnimatePresence>
        {isOpen && (
          <motion.aside
            initial={{ x: "100%" }}
            animate={{ x: 0 }}
            exit={{ x: "100%" }}
            transition={{ type: "spring", stiffness: 280, damping: 32 }}
            className="fixed right-0 top-0 z-20 flex h-screen w-[360px] max-w-[90vw] flex-col border-l border-border-subtle bg-surface-0 shadow-2xl shadow-black/30"
          >
            <header className="flex items-center justify-between border-b border-border-subtle px-5 py-4">
              <div className="flex items-center gap-2">
                <span className="text-base leading-none">💡</span>
                <h2 className="text-sm font-semibold text-text-primary">
                  Additional guidance
                </h2>
              </div>
              <button
                type="button"
                onClick={onToggle}
                className="rounded p-1 text-text-faint transition-colors hover:bg-surface-1 hover:text-text-primary"
                aria-label="Close guidance panel"
              >
                <svg
                  width="16"
                  height="16"
                  viewBox="0 0 16 16"
                  fill="none"
                  xmlns="http://www.w3.org/2000/svg"
                >
                  <path
                    d="M4 4l8 8M12 4l-8 8"
                    stroke="currentColor"
                    strokeWidth="1.5"
                    strokeLinecap="round"
                  />
                </svg>
              </button>
            </header>

            <div className="flex-1 overflow-y-auto px-5 py-4">
              {visibleCards.length === 0 ? (
                <p className="mt-10 text-center text-xs text-text-faint">
                  {readOnly
                    ? "No guidance was surfaced during this session."
                    : "Guidance will appear here as the call unfolds."}
                </p>
              ) : (
                <ul className="flex flex-col gap-3">
                  <AnimatePresence initial={false}>
                    {visibleCards.map((card) => (
                      <motion.li
                        key={card.id}
                        layout
                        initial={{ opacity: 0, y: -8, scale: 0.98 }}
                        animate={{ opacity: 1, y: 0, scale: 1 }}
                        exit={{
                          opacity: 0,
                          x: 40,
                          transition: { duration: 0.18 },
                        }}
                        transition={{
                          type: "spring",
                          stiffness: 400,
                          damping: 30,
                        }}
                        className="group relative rounded-xl border border-border-subtle bg-surface-1 px-4 py-3 shadow-sm"
                      >
                        <div className="flex items-start gap-3">
                          <span className="mt-0.5 text-xl leading-none">
                            {card.emoji}
                          </span>
                          <div className="min-w-0 flex-1">
                            <div className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                              {KIND_LABEL[card.kind] ?? card.kind}
                            </div>
                            <p className="mt-1 text-sm leading-relaxed text-text-primary">
                              {card.text}
                            </p>
                            {card.evidenceQuote && (
                              <p className="mt-2 line-clamp-2 text-xs italic text-text-muted">
                                &ldquo;{card.evidenceQuote}&rdquo;
                              </p>
                            )}
                          </div>
                          {!readOnly && (
                            <button
                              type="button"
                              onClick={() => onDismiss(card.id)}
                              className="flex-shrink-0 rounded p-1 text-text-faint opacity-0 transition-opacity hover:bg-surface-2 hover:text-text-primary group-hover:opacity-100"
                              aria-label="Dismiss"
                              title="Dismiss"
                            >
                              <svg
                                width="14"
                                height="14"
                                viewBox="0 0 14 14"
                                fill="none"
                              >
                                <path
                                  d="M3.5 3.5l7 7M10.5 3.5l-7 7"
                                  stroke="currentColor"
                                  strokeWidth="1.5"
                                  strokeLinecap="round"
                                />
                              </svg>
                            </button>
                          )}
                        </div>
                      </motion.li>
                    ))}
                  </AnimatePresence>
                </ul>
              )}
            </div>
          </motion.aside>
        )}
      </AnimatePresence>
    </>
  );
}
