import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { motion, AnimatePresence } from "framer-motion";
import type {
  GuidanceCardRow,
  GuidanceKind,
  SessionAskRow,
} from "@/lib/types";

const KIND_LABEL: Record<GuidanceKind, string> = {
  follow_up: "Follow up on",
  might_be_missing: "You might be missing",
  verify: "Verify",
  ask_back: "Ask them",
  anticipate: "Heads up",
  surface: "Cover this",
};

/** Tiny markdown renderer for the ask-answer surface.
 *
 *  The models hand back standard markdown (bold, dash lists, paragraphs
 *  separated by blank lines). We don't need full markdown — no links,
 *  no images, no headings — so a dependency like react-markdown is
 *  overkill. This covers the three shapes the prompts actually produce:
 *   - Paragraphs separated by blank lines
 *   - Dash-prefixed list items (sequential `- foo` lines become a <ul>)
 *   - `**bold**` and `*italic*` inline
 *  Everything else (raw text including `[mm:ss]` citations) passes
 *  through untouched.
 */
function renderInline(text: string, keyPrefix: string): React.ReactNode[] {
  // Split on **bold** and *italic* markers, preserving the markers.
  const parts = text.split(/(\*\*[^*]+?\*\*|\*[^*]+?\*)/g);
  return parts
    .filter((p) => p.length > 0)
    .map((part, i) => {
      const key = `${keyPrefix}-${i}`;
      if (part.startsWith("**") && part.endsWith("**")) {
        return (
          <strong key={key} className="font-semibold text-text-primary">
            {part.slice(2, -2)}
          </strong>
        );
      }
      if (
        part.startsWith("*") &&
        part.endsWith("*") &&
        part.length >= 3
      ) {
        return <em key={key}>{part.slice(1, -1)}</em>;
      }
      return <span key={key}>{part}</span>;
    });
}

function renderMarkdown(text: string): React.ReactNode[] {
  const blocks = text.trim().split(/\n\s*\n/);
  const nodes: React.ReactNode[] = [];
  blocks.forEach((block, blockIdx) => {
    const lines = block.split("\n");
    const isList = lines.every((l) => /^\s*[-*]\s+/.test(l));
    if (isList && lines.length > 0) {
      nodes.push(
        <ul
          key={`b-${blockIdx}`}
          className="my-1 list-disc space-y-1 pl-4"
        >
          {lines.map((line, li) => (
            <li key={li}>
              {renderInline(
                line.replace(/^\s*[-*]\s+/, ""),
                `b-${blockIdx}-l-${li}`,
              )}
            </li>
          ))}
        </ul>,
      );
    } else {
      // Single newlines inside a paragraph become soft breaks.
      const withBreaks: React.ReactNode[] = [];
      lines.forEach((line, li) => {
        if (li > 0) withBreaks.push(<br key={`br-${blockIdx}-${li}`} />);
        withBreaks.push(...renderInline(line, `b-${blockIdx}-l-${li}`));
      });
      nodes.push(
        <p key={`b-${blockIdx}`} className="my-1 leading-relaxed">
          {withBreaks}
        </p>,
      );
    }
  });
  return nodes;
}

interface GuidancePanelProps {
  cards: GuidanceCardRow[];
  asks: SessionAskRow[];
  /** null when there's no session context (demo screens, pre-start); the
   *  ask input stays visible but disabled in that case. */
  sessionId: string | null;
  isOpen: boolean;
  onToggle: () => void;
  onDismiss: (id: number) => void;
  onAsk: (question: string) => Promise<void>;
  /** Hide the dismiss button and the empty-state hint in read-only views. */
  readOnly?: boolean;
  /** When true, suppress the floating right-edge "Ask Nugget" tab — the
   *  host (e.g. ReviewSession's Sidebar) is providing its own open
   *  trigger, so the floating tab would just overlap. The slide-in panel
   *  itself still renders normally when isOpen is true. */
  hideTrigger?: boolean;
  /** Optional compact-overlay toggle, shown in the panel header. Only
   *  passed during a live session in compact mode — gives a reachable
   *  toggle when the panel covers the rest of the window. */
  overlayVisible?: boolean;
  onToggleOverlay?: () => void;
}

export default function GuidancePanel({
  cards,
  asks,
  sessionId,
  isOpen,
  onToggle,
  onDismiss,
  onAsk,
  readOnly = false,
  hideTrigger = false,
  overlayVisible,
  onToggleOverlay,
}: GuidancePanelProps): JSX.Element {
  // During a live call the panel is the high-value pin board: show only
  // high-priority guidance so normal cards (which still appear inline in the
  // transcript) don't reclutter it. In read-only review we show everything so
  // the full session is available.
  const visibleCards = cards.filter(
    (c) => !c.dismissed && (readOnly || c.priority === "high"),
  );

  const [question, setQuestion] = useState("");
  const [isAsking, setIsAsking] = useState(false);
  // While the ask is in flight we clear the input but keep a copy of the
  // question so the loading UI can render the question + a skeleton
  // answer where the real answer will land.
  const [pendingQuestion, setPendingQuestion] = useState<string | null>(null);
  const [askError, setAskError] = useState<string | null>(null);
  const scrollbackRef = useRef<HTMLDivElement>(null);
  const latestAskRef = useRef<HTMLLIElement>(null);
  const askInputRef = useRef<HTMLTextAreaElement>(null);

  // The moment a question is submitted, drop the user at the pending question
  // + skeleton (which renders at the bottom) so they see it accepted. Guarded
  // to fire only on the true edge so it never overrides the answer anchor
  // below when isAsking flips back to false.
  useEffect(() => {
    if (!isAsking) return;
    const el = scrollbackRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [isAsking]);

  // When an answer lands, anchor the newest Q&A to the TOP of the scrollback
  // so the response reads from its first line — not bottom-anchored, which
  // dropped the user at the end of a long answer. useLayoutEffect runs before
  // paint, so there's no scroll flash.
  useLayoutEffect(() => {
    const container = scrollbackRef.current;
    const card = latestAskRef.current;
    if (!container || !card) return;
    container.scrollTop +=
      card.getBoundingClientRect().top - container.getBoundingClientRect().top;
  }, [asks.length]);

  // Focus the ask input whenever the panel opens — lets the compact
  // overlay's "Ask" action land the user straight in the question box.
  useEffect(() => {
    if (isOpen) askInputRef.current?.focus();
  }, [isOpen]);

  async function handleSubmit(e: React.FormEvent): Promise<void> {
    e.preventDefault();
    const q = question.trim();
    if (!q || !sessionId || isAsking) return;
    setIsAsking(true);
    setPendingQuestion(q);
    setQuestion(""); // clear input immediately so the pending card is the only echo
    setAskError(null);
    try {
      await onAsk(q);
    } catch (err) {
      setAskError(err instanceof Error ? err.message : String(err));
      // On failure, restore the question so the user can retry without
      // having to retype.
      setQuestion(q);
    } finally {
      setIsAsking(false);
      setPendingQuestion(null);
    }
  }

  return (
    <>
      {/* Collapsed tab — hidden when the host is providing its own
          open trigger (e.g. ReviewSession's Sidebar). Also hidden below
          the `sm` breakpoint (640px) — at narrow widths the tab
          overlaps the page content, and the slide-in panel itself takes
          the whole window anyway. */}
      {!hideTrigger && (
        <button
          type="button"
          onClick={onToggle}
          className={`fixed right-0 top-24 z-50 hidden items-center gap-2 rounded-l-lg border border-r-0 border-border-subtle bg-surface-1 px-3 py-2 text-xs text-text-muted shadow-sm transition-all hover:bg-surface-2 sm:flex ${
            isOpen ? "translate-x-full opacity-0 pointer-events-none" : ""
          }`}
          aria-label="Open Ask Nugget"
        >
          <span className="text-base leading-none">💡</span>
          <span className="font-medium">Ask Nugget</span>
          {visibleCards.length > 0 && (
            <span className="inline-flex h-5 min-w-[20px] items-center justify-center rounded-full bg-accent/20 px-1.5 text-[10px] font-semibold text-accent">
              {visibleCards.length}
            </span>
          )}
        </button>
      )}

      <AnimatePresence>
        {isOpen && (
          <motion.aside
            initial={{ x: "100%" }}
            animate={{ x: 0 }}
            exit={{ x: "100%" }}
            transition={{ type: "spring", stiffness: 280, damping: 32 }}
            className="fixed right-0 top-0 z-50 flex h-screen w-full flex-col border-l border-border-subtle bg-surface-0 shadow-2xl shadow-black/30 sm:w-[360px] sm:max-w-[90vw]"
          >
            <header className="flex items-center justify-between border-b border-border-subtle px-5 py-4">
              <div className="flex items-center gap-2">
                <span className="text-base leading-none">💡</span>
                <h2 className="text-sm font-semibold text-text-primary">
                  Ask Nugget
                </h2>
              </div>
              <div className="flex items-center gap-1">
                {onToggleOverlay && (
                  <button
                    type="button"
                    onClick={onToggleOverlay}
                    title={
                      overlayVisible
                        ? "Hide the floating nudge overlay"
                        : "Show the floating nudge overlay"
                    }
                    className={`inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium transition-colors ${
                      overlayVisible
                        ? "bg-accent/15 text-accent hover:bg-accent/25"
                        : "text-text-muted hover:bg-surface-1 hover:text-text-primary"
                    }`}
                  >
                    Overlay {overlayVisible ? "on" : "off"}
                  </button>
                )}
                <button
                  type="button"
                  onClick={onToggle}
                  className="flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-text-muted transition-colors hover:bg-surface-1 hover:text-text-primary"
                  aria-label="Collapse Ask Nugget panel"
                  title="Collapse"
                >
                <span>Collapse</span>
                <svg
                  width="14"
                  height="14"
                  viewBox="0 0 16 16"
                  fill="none"
                  aria-hidden="true"
                  xmlns="http://www.w3.org/2000/svg"
                >
                  <path
                    d="M6 4l4 4-4 4"
                    stroke="currentColor"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                </svg>
                </button>
              </div>
            </header>

            <div className="flex min-h-0 flex-1 flex-col">
              {/* Top: guidance cards */}
              <div className="flex-1 overflow-y-auto px-5 py-4">
                {visibleCards.length === 0 ? (
                  <p className="mt-6 text-center text-xs text-text-faint">
                    {readOnly
                      ? "No guidance was surfaced during this session."
                      : "Key guidance will surface here — most moments stay quiet."}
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

              {/* Bottom: Ask a question */}
              <div className="flex min-h-0 flex-col border-t border-border-subtle bg-surface-0">
                <div className="px-5 pt-4">
                  <div className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                    Ask a question
                  </div>
                </div>

                <div
                  ref={scrollbackRef}
                  className="max-h-64 min-h-0 flex-1 overflow-y-auto px-5 py-3"
                >
                  {asks.length === 0 && !isAsking ? (
                    <p className="py-2 text-xs text-text-faint">
                      Ask anything about what was said — grounded answers with
                      timestamps.
                    </p>
                  ) : (
                    <ul className="flex flex-col gap-3">
                      {asks.map((a, i) => (
                        <li
                          key={a.id}
                          ref={i === asks.length - 1 ? latestAskRef : undefined}
                          className="flex flex-col gap-1.5"
                        >
                          <div className="text-[11px] font-semibold text-text-primary">
                            {a.question}
                          </div>
                          <div className="rounded-lg bg-surface-1 px-3 py-2 text-xs text-text-muted [&>p:first-child]:mt-0 [&>p:last-child]:mb-0 [&>ul:first-child]:mt-0 [&>ul:last-child]:mb-0">
                            {renderMarkdown(a.answer)}
                          </div>
                        </li>
                      ))}
                      {isAsking && pendingQuestion && (
                        <li className="flex flex-col gap-1.5">
                          <div className="text-[11px] font-semibold text-text-primary">
                            {pendingQuestion}
                          </div>
                          {/* Skeleton answer: three shimmer bars of
                              decreasing width so the eye lands in the
                              right slot while the real answer loads. */}
                          <div className="flex flex-col gap-1.5 rounded-lg bg-surface-1 px-3 py-2.5">
                            <div className="h-2 w-[92%] animate-pulse rounded bg-surface-2" />
                            <div className="h-2 w-[76%] animate-pulse rounded bg-surface-2 [animation-delay:120ms]" />
                            <div className="h-2 w-[58%] animate-pulse rounded bg-surface-2 [animation-delay:240ms]" />
                            <div className="mt-1 flex items-center gap-1.5 text-[10px] text-text-faint">
                              <span className="inline-flex h-1.5 w-1.5 animate-pulse rounded-full bg-accent" />
                              <span>Reading the transcript…</span>
                            </div>
                          </div>
                        </li>
                      )}
                    </ul>
                  )}
                  {askError && (
                    <p className="mt-2 text-xs text-signal-error">{askError}</p>
                  )}
                </div>

                {/* Ask form renders in both live and review modes — one of the
                    key use cases is asking questions of past sessions, which
                    wasn't possible while this was gated on !readOnly. */}
                <form
                  onSubmit={handleSubmit}
                  className="flex items-end gap-2 border-t border-border-subtle px-5 py-3"
                >
                    <textarea
                      ref={askInputRef}
                      value={question}
                      onChange={(e) => setQuestion(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && !e.shiftKey) {
                          e.preventDefault();
                          void handleSubmit(e);
                        }
                      }}
                      placeholder={
                        sessionId
                          ? "What did she say about pricing?"
                          : "Start or open a session to ask…"
                      }
                      disabled={!sessionId || isAsking}
                      rows={1}
                      className="min-h-[36px] flex-1 resize-none rounded-md bg-surface-1 px-3 py-2 text-xs text-text-primary placeholder:text-text-faint focus:outline-none focus:ring-1 focus:ring-accent/40"
                    />
                    <button
                      type="submit"
                      disabled={!sessionId || !question.trim() || isAsking}
                      // Icon is forced dark (not text-surface-0) because the
                      // accent background is yellow-green in dark mode and
                      // gold in light mode — white arrow reads fine on the
                      // latter but is hard to see on the former. Dark works
                      // on both (~15:1 dark-mode, ~6:1 light-mode).
                      className="flex h-9 w-9 flex-shrink-0 items-center justify-center rounded-md bg-accent text-[#0a0b0d] transition-opacity hover:opacity-90 disabled:opacity-40"
                      aria-label="Send question"
                      title="Send (Enter)"
                    >
                      <svg
                        width="14"
                        height="14"
                        viewBox="0 0 14 14"
                        fill="none"
                      >
                        <path
                          d="M1.5 7h11M7 1.5l5.5 5.5L7 12.5"
                          stroke="currentColor"
                          strokeWidth="1.5"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                        />
                      </svg>
                    </button>
                </form>
              </div>
            </div>
          </motion.aside>
        )}
      </AnimatePresence>
    </>
  );
}
