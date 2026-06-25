import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { expandToFull } from "@/lib/ipc";
import type {
  GuidanceCardEvent,
  NudgeEvent,
  UtteranceEvent,
} from "@/lib/transcript";


/** Window route `/pill` — the compact coaching overlay. A tiny,
 *  always-on-top, non-dismissible window that floats during a call in
 *  "compact" coaching-window mode and shows just the nudges.
 *
 *  It is a SEPARATE window from the main app, so it can't read the main
 *  window's React state — it consumes the same Rust events the main
 *  window does (`coach:nudge`, `coach:guidance`) directly, and gets its
 *  elapsed clock from `coaching:overlay_started`. Controls are minimal:
 *  Ask (bring the full window forward without ending the call) and Stop
 *  (ask the live session to end + expand to the summary). */

type FeedItem = {
  key: string;
  emoji: string;
  text: string;
  /** "critical" | "warn" | "info" for nudges; guidance is always "info". */
  severity: string;
  /** A short slice of the evidence quote, for reference at a glance. */
  quote?: string;
};

const severityColor: Record<string, string> = {
  critical: "var(--color-signal-critical)",
  warn: "var(--color-signal-warn)",
  info: "var(--color-accent)",
};

function dotColor(severity: string): string {
  return severityColor[severity] ?? severityColor.info!;
}

function formatElapsed(seconds: number): string {
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m.toString().padStart(2, "0")}:${s.toString().padStart(2, "0")}`;
}

/** A short reference slice of the evidence quote. The card also truncates
 *  visually; this just bounds what we hold. Empty → undefined so the row
 *  is omitted. */
function quoteSnippet(quote: string | null | undefined): string | undefined {
  const trimmed = (quote ?? "").trim();
  if (!trimmed) return undefined;
  return trimmed.length > 120 ? `${trimmed.slice(0, 120)}…` : trimmed;
}

// The newest words land at the END of an interim utterance, so for a long
// line keep the tail (with a leading ellipsis) — that's what's being spoken
// right now, which is what proves live capture.
const PARTIAL_MAX = 90;
function partialTail(text: string): string {
  const t = text.trim();
  return t.length > PARTIAL_MAX ? `…${t.slice(-PARTIAL_MAX)}` : t;
}

// Keep the full call's nudge history in the overlay (chat-log style:
// oldest at top, newest at the bottom, scroll up for history). The cap is
// only a memory backstop — a debounced call never approaches it.
const MAX_ITEMS = 200;

// "At bottom" tolerance, in px. Below this gap from the bottom we treat the
// feed as stuck-to-bottom and auto-scroll new nudges into view.
const STICK_THRESHOLD = 24;

export default function PillWindow(): JSX.Element {
  const [items, setItems] = useState<FeedItem[]>([]);
  const [elapsedSec, setElapsedSec] = useState(0);
  const [paused, setPaused] = useState(false);
  // Latest live transcription (interim or final), shown only in the pre-nudge
  // state as proof the system is actually capturing. Cleared on a fresh call.
  const [latestPartial, setLatestPartial] = useState("");
  const startedAtRef = useRef<number | null>(null);
  const seqRef = useRef(0);
  // Header drag uses a movement threshold so a plain click / double-click
  // isn't swallowed by an OS window drag (which would block dblclick).
  const dragOriginRef = useRef<{ x: number; y: number } | null>(null);

  // Chat-log scroll plumbing. The feed sticks to the bottom (newest) by
  // default; if the user scrolls up to read history we stop auto-scrolling
  // and count how many nudges arrived unseen so a jump-to-latest pill can
  // surface them without yanking the view.
  const feedRef = useRef<HTMLDivElement>(null);
  const stuckToBottomRef = useRef(true);
  const lastKeyRef = useRef<string | null>(null);
  const [unseen, setUnseen] = useState(0);

  function scrollFeedToBottom(): void {
    const el = feedRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }

  function onFeedScroll(): void {
    const el = feedRef.current;
    if (!el) return;
    const atBottom =
      el.scrollHeight - el.scrollTop - el.clientHeight <= STICK_THRESHOLD;
    stuckToBottomRef.current = atBottom;
    if (atBottom && unseen > 0) setUnseen(0);
  }

  function jumpToLatest(): void {
    stuckToBottomRef.current = true;
    setUnseen(0);
    scrollFeedToBottom();
  }

  // When a new nudge arrives: if we're stuck to the bottom, keep the newest
  // in view; if the user has scrolled up, leave their position alone and tally
  // the unseen arrival. Keyed on the newest item's identity (not length) so it
  // still fires once the feed plateaus at MAX_ITEMS. Runs before paint so
  // there's no flicker.
  useLayoutEffect(() => {
    const lastKey = items.length > 0 ? items[items.length - 1]!.key : null;
    const prevKey = lastKeyRef.current;
    lastKeyRef.current = lastKey;
    if (!lastKey || lastKey === prevKey) return; // reset or no new arrival
    if (stuckToBottomRef.current) {
      scrollFeedToBottom();
    } else {
      setUnseen((n) => n + 1);
    }
  }, [items]);

  function onHeaderMouseDown(e: React.MouseEvent): void {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button")) return;
    dragOriginRef.current = { x: e.clientX, y: e.clientY };
  }

  function onHeaderMouseMove(e: React.MouseEvent): void {
    const origin = dragOriginRef.current;
    if (!origin) return;
    if (Math.hypot(e.clientX - origin.x, e.clientY - origin.y) > 4) {
      dragOriginRef.current = null;
      void getCurrentWindow().startDragging();
    }
  }

  function clearDrag(): void {
    dragOriginRef.current = null;
  }

  useEffect(() => {
    document.body.classList.add("pill-window");
    return () => document.body.classList.remove("pill-window");
  }, []);

  // Local elapsed clock, anchored to the start time the Rust side sends
  // when it shows the overlay. Ticks every second regardless so the
  // timer stays live even if the window was already open.
  useEffect(() => {
    const tick = setInterval(() => {
      if (startedAtRef.current != null) {
        setElapsedSec(Math.max(0, Math.floor((Date.now() - startedAtRef.current) / 1000)));
      }
    }, 1000);
    return () => clearInterval(tick);
  }, []);

  useEffect(() => {
    const unlisteners: Array<Promise<() => void>> = [];

    unlisteners.push(
      listen<{ started_at_ms: number }>("coaching:overlay_started", (e) => {
        startedAtRef.current = e.payload.started_at_ms;
        setElapsedSec(
          Math.max(0, Math.floor((Date.now() - e.payload.started_at_ms) / 1000)),
        );
        // Fresh call — clear any stale nudges from a previous session.
        setItems([]);
        setLatestPartial("");
        setPaused(false);
        setUnseen(0);
        stuckToBottomRef.current = true;
      }),
    );

    // Live transcription heartbeat. transcript:utterance is emitted globally
    // for every interim + final utterance, so it reaches this separate window
    // with no extra plumbing. We only surface it in the pre-nudge state.
    unlisteners.push(
      listen<UtteranceEvent>("transcript:utterance", (e) => {
        const text = partialTail(e.payload.text);
        if (text) setLatestPartial(text);
      }),
    );

    // Stay in sync with the main window's pause state.
    unlisteners.push(
      listen<{ paused: boolean }>("coaching:paused", (e) => {
        setPaused(e.payload.paused);
      }),
    );

    // Theme: this is a separate window with its own document, so a
    // mid-session theme switch in the main window doesn't reach it.
    // Re-apply on mount and follow theme:changed broadcasts.
    document.documentElement.setAttribute(
      "data-theme",
      localStorage.getItem("nugget-theme") ?? "dark",
    );
    unlisteners.push(
      listen<string>("theme:changed", (e) => {
        document.documentElement.setAttribute("data-theme", e.payload);
      }),
    );

    unlisteners.push(
      listen<NudgeEvent>("coach:nudge", (e) => {
        const n = e.payload;
        seqRef.current += 1;
        const item: FeedItem = {
          key: `n-${seqRef.current}`,
          emoji: n.emoji,
          text: n.text,
          severity: n.severity,
          quote: quoteSnippet(n.evidence_quote),
        };
        // Newest at the bottom (chat-log); the layout effect keeps it in view.
        setItems((prev) => [...prev, item].slice(-MAX_ITEMS));
      }),
    );

    unlisteners.push(
      listen<GuidanceCardEvent>("coach:guidance", (e) => {
        const g = e.payload;
        seqRef.current += 1;
        const item: FeedItem = {
          key: `g-${seqRef.current}`,
          emoji: g.emoji,
          text: g.text,
          // High-priority guidance stands out from normal "info" cards.
          severity: g.priority === "high" ? "warn" : "info",
          quote: quoteSnippet(g.evidenceQuote),
        };
        setItems((prev) => [...prev, item].slice(-MAX_ITEMS));
      }),
    );

    // Belt-and-suspenders: if the session completes (e.g. auto-stop) the
    // Rust side hides us, but clear state too.
    unlisteners.push(
      listen("session:complete", () => {
        setItems([]);
        setLatestPartial("");
        setUnseen(0);
        stuckToBottomRef.current = true;
        startedAtRef.current = null;
      }),
    );

    return () => {
      unlisteners.forEach((p) => void p.then((un) => un()));
    };
  }, []);

  return (
    <div className="flex h-screen w-screen flex-col bg-transparent p-2">
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-2xl border border-white/10 bg-surface-1 shadow-pill">
        {/* The window is undecorated; the header is the drag handle.
            onMouseDown starts an OS window drag unless the press landed on
            a button (see startWindowDrag). */}
        <div
          onMouseDown={onHeaderMouseDown}
          onMouseMove={onHeaderMouseMove}
          onMouseUp={clearDrag}
          onMouseLeave={clearDrag}
          className="flex cursor-grab select-none items-center justify-between gap-2 px-3 py-2 active:cursor-grabbing"
        >
          <div className="flex items-center gap-2">
            <span
              className={paused ? "h-2 w-2 rounded-full" : "rec-dot h-2 w-2 rounded-full"}
              style={{
                backgroundColor: paused
                  ? "var(--color-text-faint)"
                  : "var(--color-signal-critical)",
              }}
            />
            <span className="font-mono text-[11px] tabular-nums text-text-muted">
              {paused ? "Paused" : formatElapsed(elapsedSec)}
            </span>
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => void expandToFull(true)}
              className="rounded-full bg-surface-2 px-2.5 py-1 text-[11px] font-medium text-text-primary transition-colors hover:bg-surface-2/70"
            >
              Ask
            </button>
            <button
              type="button"
              onClick={() => void emit("coaching:request_pause_toggle")}
              className="rounded-full bg-surface-2 px-2.5 py-1 text-[11px] font-medium text-text-primary transition-colors hover:bg-surface-2/70"
            >
              {paused ? "Resume" : "Pause"}
            </button>
            <button
              type="button"
              onClick={() => void emit("coaching:request_stop")}
              className="rounded-full bg-signal-critical/15 px-2.5 py-1 text-[11px] font-medium text-signal-critical transition-colors hover:bg-signal-critical/25"
            >
              Stop
            </button>
          </div>
        </div>

        <div className="h-px bg-border-subtle" />

        {/* Nudge feed — chat-log order: oldest at top, newest at the bottom.
            The feed sticks to the bottom so a new nudge is always visible on
            arrival; if the user scrolls up to read history, new nudges don't
            yank the view — the jump-to-latest pill surfaces them instead.
            Clicking the feed opens the full window; drag stays on the header. */}
        <div className="relative min-h-0 flex-1">
          <div
            ref={feedRef}
            onScroll={onFeedScroll}
            onClick={() => void expandToFull(false)}
            title="Click to open the full window"
            className="h-full cursor-pointer overflow-y-auto px-2 py-2"
          >
            {items.length === 0 ? (
              <div className="flex h-full flex-col">
                <div className="flex flex-1 flex-col items-center justify-center px-4 text-center">
                  <span
                    className="listening-dot mb-3 h-2.5 w-2.5 rounded-full"
                    style={{
                      backgroundColor: "var(--color-accent)",
                      color: "var(--color-accent)",
                    }}
                  />
                  <div className="text-[15px] font-semibold leading-none text-text-primary">
                    Listening
                  </div>
                  <div className="mt-1.5 text-[12px] leading-snug text-text-faint">
                    Nudges will appear here when something comes up
                  </div>
                </div>
                {latestPartial ? (
                  <div className="shrink-0 truncate px-1 pb-0.5 text-[11px] italic leading-snug text-text-faint">
                    {latestPartial}
                  </div>
                ) : null}
              </div>
            ) : (
              <AnimatePresence initial={false}>
                {items.map((item, i) => {
                  const isNewest = i === items.length - 1;
                  return (
                    <motion.div
                      key={item.key}
                      initial={{ opacity: 0, y: 6 }}
                      animate={{ opacity: 1, y: 0 }}
                      exit={{ opacity: 0 }}
                      transition={{ duration: 0.18 }}
                      className={`mb-1.5 rounded-lg border-l-[3px] bg-surface-2 px-3 py-2.5 ${
                        isNewest ? "" : "opacity-80"
                      }`}
                      style={{ borderLeftColor: dotColor(item.severity) }}
                    >
                      <div
                        className={`leading-snug text-text-primary ${
                          isNewest
                            ? "text-[15px] font-semibold"
                            : "text-[13px] font-medium"
                        }`}
                      >
                        {item.emoji ? `${item.emoji} ` : ""}
                        {item.text}
                      </div>
                      {item.quote ? (
                        <div className="mt-1 truncate text-[12px] italic leading-snug text-text-muted">
                          &ldquo;{item.quote}&rdquo;
                        </div>
                      ) : null}
                    </motion.div>
                  );
                })}
              </AnimatePresence>
            )}
          </div>

          {/* Jump-to-latest — only while scrolled up with unseen arrivals. */}
          <AnimatePresence>
            {unseen > 0 ? (
              <motion.button
                type="button"
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: 6 }}
                transition={{ duration: 0.15 }}
                onClick={(e) => {
                  e.stopPropagation();
                  jumpToLatest();
                }}
                className="absolute inset-x-0 bottom-2 mx-auto flex w-fit items-center gap-1 rounded-full px-3 py-1 text-[11px] font-semibold shadow-pill"
                style={{ backgroundColor: "var(--color-accent)", color: "#0a0b0d" }}
              >
                {unseen === 1 ? "New nudge" : `${unseen} new nudges`}
                <span aria-hidden>↓</span>
              </motion.button>
            ) : null}
          </AnimatePresence>
        </div>
      </div>
    </div>
  );
}
