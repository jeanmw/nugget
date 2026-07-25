import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { motion, AnimatePresence } from "framer-motion";
import type { SessionAskRow } from "@/lib/types";
import { renderMarkdown } from "@/lib/markdown";
import { useShortcut } from "@/lib/useShortcut";

const EXPANDED_KEY = "nugget.askbar.expanded";

/** Highest-priority live guidance, pinned above the input. The live
 *  slide-in panel used to be the only place guidance stayed put while the
 *  transcript scrolled; folding it into the bar keeps that job alive. */
export interface PinnedGuidance {
  id: number;
  emoji: string;
  text: string;
}

interface AskBarProps {
  /** null when there's no session context — the input stays visible but
   *  disabled rather than vanishing. */
  sessionId: string | null;
  asks: SessionAskRow[];
  onAsk: (question: string) => Promise<void>;
  /** null while the call is still running, which makes every ask a
   *  during-call ask. Comparing against this is how the during/after labels
   *  are derived — `origin` is never persisted, so there is nothing to read. */
  endedAt?: string | null;
  pinned?: PinnedGuidance | null;
  onDismissPinned?: (id: number) => void;
  /** Bump to expand the bar and focus the input — the pill's ask action
   *  fires `coaching:focus_ask` from a different window, so there is no
   *  shared state to drive this, only an event. */
  focusSignal?: number;
  /** Fired when the history is opened. Host-supplied so this component
   *  stays IPC-free — the telemetry call lives at the call site. */
  onHistoryOpened?: () => void;
}

function readExpandedPref(): boolean {
  try {
    return window.localStorage.getItem(EXPANDED_KEY) === "1";
  } catch {
    return false;
  }
}

/** An ask is a during-call ask when it predates the session's end. A live
 *  session has no end yet, so everything counts as during. */
export function askedDuringCall(
  createdAt: string,
  endedAt: string | null | undefined,
): boolean {
  if (!endedAt) return true;
  const asked = Date.parse(createdAt);
  const ended = Date.parse(endedAt);
  if (Number.isNaN(asked) || Number.isNaN(ended)) return true;
  return asked <= ended;
}

/** Ask surface pinned to the bottom of the window, collapsible up and down.
 *  Replaces the review page's right rail and the live slide-in panel so
 *  there is exactly one place to ask about a call, on every screen that
 *  shows one. The history spans the whole session — asks fired from the
 *  pill mid-call sit alongside ones typed afterwards. */
export default function AskBar({
  sessionId,
  asks,
  onAsk,
  endedAt,
  pinned,
  onDismissPinned,
  focusSignal,
  onHistoryOpened,
}: AskBarProps): JSX.Element {
  const [expanded, setExpanded] = useState(readExpandedPref);
  const [question, setQuestion] = useState("");
  const [isAsking, setIsAsking] = useState(false);
  const [pendingQuestion, setPendingQuestion] = useState<string | null>(null);
  const [askError, setAskError] = useState<string | null>(null);

  const scrollbackRef = useRef<HTMLDivElement>(null);
  const latestAskRef = useRef<HTMLLIElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);

  const toggle = useCallback(() => {
    setExpanded((v) => {
      const next = !v;
      try {
        window.localStorage.setItem(EXPANDED_KEY, next ? "1" : "0");
      } catch {
        /* ignore */
      }
      if (next) onHistoryOpened?.();
      return next;
    });
  }, [onHistoryOpened]);

  // Inherited from the review sidebar this bar replaces, so the chord keeps
  // meaning "show me the side content" rather than silently dying.
  useShortcut("cmd+\\", toggle);

  // Skip the initial mount so the bar doesn't steal focus on every page
  // load — only a genuine bump opens it.
  const lastFocusSignal = useRef(focusSignal);
  useEffect(() => {
    if (focusSignal === undefined || focusSignal === lastFocusSignal.current) {
      return;
    }
    lastFocusSignal.current = focusSignal;
    setExpanded(true);
    inputRef.current?.focus();
  }, [focusSignal]);

  // Drop the user at the pending question the moment it's submitted.
  useEffect(() => {
    if (!isAsking) return;
    const el = scrollbackRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [isAsking]);

  // Anchor a landed answer to the TOP of the scrollback so it reads from its
  // first line instead of dumping the user at the end of a long response.
  useLayoutEffect(() => {
    const container = scrollbackRef.current;
    const card = latestAskRef.current;
    if (!container || !card) return;
    container.scrollTop +=
      card.getBoundingClientRect().top - container.getBoundingClientRect().top;
  }, [asks.length]);

  async function handleSubmit(e: React.FormEvent): Promise<void> {
    e.preventDefault();
    const q = question.trim();
    if (!q || !sessionId || isAsking) return;
    setIsAsking(true);
    setPendingQuestion(q);
    setQuestion("");
    setAskError(null);
    if (!expanded) toggle();
    try {
      await onAsk(q);
    } catch (err) {
      setAskError(err instanceof Error ? err.message : String(err));
      setQuestion(q);
    } finally {
      setIsAsking(false);
      setPendingQuestion(null);
    }
  }

  return (
    <div className="sticky bottom-0 z-30 border-t border-border-subtle bg-surface-0/95 backdrop-blur">
      {pinned && (
        <div className="flex items-start gap-2 border-b border-border-subtle bg-accent/5 px-5 py-2">
          <span className="text-sm leading-none">{pinned.emoji}</span>
          <span className="min-w-0 flex-1 text-xs leading-snug text-text-primary">
            {pinned.text}
          </span>
          {onDismissPinned && (
            <button
              type="button"
              onClick={() => onDismissPinned(pinned.id)}
              aria-label="Dismiss guidance"
              className="shrink-0 rounded p-0.5 text-text-faint transition-colors hover:text-text-primary"
            >
              <svg width="12" height="12" viewBox="0 0 14 14" fill="none">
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
      )}

      <AnimatePresence initial={false}>
        {expanded && (
          <motion.div
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: "auto", opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ type: "spring", stiffness: 320, damping: 34 }}
            className="overflow-hidden"
          >
            <div
              ref={scrollbackRef}
              className="max-h-[40vh] overflow-y-auto px-5 pb-2 pt-4"
            >
              {asks.length === 0 && !isAsking ? (
                <p className="py-2 text-xs text-text-faint">
                  Ask anything about what was said — grounded answers from this
                  call&rsquo;s transcript.
                </p>
              ) : (
                <ul className="flex flex-col gap-4">
                  {asks.map((a, i) => (
                    <li
                      key={a.id}
                      ref={i === asks.length - 1 ? latestAskRef : undefined}
                      className="flex flex-col gap-1.5"
                    >
                      <div className="flex items-center gap-2">
                        <span className="text-[9px] uppercase tracking-[0.14em] text-text-faint">
                          {askedDuringCall(a.createdAt, endedAt)
                            ? "During call"
                            : "After call"}
                        </span>
                      </div>
                      <div className="text-xs font-semibold text-text-primary">
                        {a.question}
                      </div>
                      <div className="rounded-lg bg-surface-1 px-3 py-2 text-xs text-text-muted [&>p:first-child]:mt-0 [&>p:last-child]:mb-0 [&>ul:first-child]:mt-0 [&>ul:last-child]:mb-0">
                        {renderMarkdown(a.answer)}
                      </div>
                    </li>
                  ))}
                  {isAsking && pendingQuestion && (
                    <li className="flex flex-col gap-1.5">
                      <div className="text-xs font-semibold text-text-primary">
                        {pendingQuestion}
                      </div>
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
          </motion.div>
        )}
      </AnimatePresence>

      <form
        onSubmit={handleSubmit}
        className="flex items-end gap-2 px-5 py-2.5"
      >
        <button
          type="button"
          onClick={toggle}
          aria-expanded={expanded}
          aria-label={expanded ? "Hide ask history" : "Show ask history"}
          title={expanded ? "Collapse" : "Show ask history"}
          className="flex h-9 w-7 flex-shrink-0 items-center justify-center rounded text-text-faint transition-colors hover:bg-surface-1 hover:text-text-primary"
        >
          <svg
            width="14"
            height="14"
            viewBox="0 0 16 16"
            fill="none"
            aria-hidden="true"
            className={`transition-transform ${expanded ? "" : "rotate-180"}`}
          >
            <path
              d="M4 10l4-4 4 4"
              stroke="currentColor"
              strokeWidth="1.6"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </button>

        <textarea
          ref={inputRef}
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
              ? "Ask about this call…"
              : "Start or open a session to ask…"
          }
          disabled={!sessionId || isAsking}
          rows={1}
          className="min-h-[36px] flex-1 resize-none rounded-md bg-surface-1 px-3 py-2 text-xs text-text-primary placeholder:text-text-faint focus:outline-none focus:ring-1 focus:ring-accent/40"
        />

        <button
          type="submit"
          disabled={!sessionId || !question.trim() || isAsking}
          // Icon forced dark: the accent is yellow-green in dark mode and
          // gold in light, and a white arrow disappears on the former.
          className="flex h-9 w-9 flex-shrink-0 items-center justify-center rounded-md bg-accent text-[#0a0b0d] transition-opacity hover:opacity-90 disabled:opacity-40"
          aria-label="Send question"
          title="Send (Enter)"
        >
          <svg width="14" height="14" viewBox="0 0 14 14" fill="none">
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
  );
}
