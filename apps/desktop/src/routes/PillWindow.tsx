import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  activeSessionId,
  askSession,
  dismissGuidanceCard,
  dismissNudge,
  expandToFull,
  resizeOverlay,
} from "@/lib/ipc";
import { renderMarkdown } from "@/lib/markdown";
import type { SessionAskRow } from "@/lib/types";
import type {
  GuidanceCardEvent,
  NudgeEvent,
  UtteranceEvent,
} from "@/lib/transcript";

// The pill floats compact for glanceable nudges, and grows wider AND taller
// when an answer drawer is open so the answer has room. The resize goes
// through Rust (resizeOverlay) so it re-anchors top-right and grows leftward,
// keeping the widened drawer on-screen instead of off the right edge.
const PILL_WIDTH_COMPACT = 360;
const PILL_WIDTH_EXPANDED = 480;
const PILL_HEIGHT_COMPACT = 240;
const PILL_HEIGHT_EXPANDED = 520;


/** Window route `/pill` — the compact coaching overlay. A tiny,
 *  always-on-top, non-dismissible window that floats during a call in
 *  "compact" coaching-window mode and shows just the nudges.
 *
 *  It is a SEPARATE window from the main app, so it can't read the main
 *  window's React state — it consumes the same Rust events the main
 *  window does (`coach:nudge`, `coach:guidance`) directly, and gets its
 *  elapsed clock from `coaching:overlay_started`. Controls: an inline Ask
 *  input (answers in a drawer that grows the pill in place), Expand (bring
 *  the full window forward without ending the call), Pause, and Stop (ask
 *  the live session to end + expand to the summary). */

type FeedItem = {
  key: string;
  /** Monotonic arrival number — lets the stick-to-bottom logic tell a
   *  genuinely new arrival from a dismissal changing the feed's tail. */
  seq: number;
  /** Which table the item's dbId points at (dismiss routing). */
  kind: "nudge" | "guidance";
  /** Persisted row id for dismiss; absent when the Rust insert failed. */
  dbId?: number;
  emoji: string;
  /** Recognition title ("Confirm next steps", "Pause", the author's rule
   *  name) — the glanceable "what kind of moment" layer. The title
   *  carries the category so the body can be pure advice. */
  title: string;
  text: string;
  /** "critical" | "suggestion" | "warn" | "info" — critical is the
   *  interrupt tier and renders louder. */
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

/** Interrupt tier — the rare, earned-attention class (pacing, commitment
 *  moments). Everything else is ambient and stays visually quiet. */
function isInterrupt(severity: string): boolean {
  return severity === "critical";
}

/** Fallback family titles for guidance cards whose event predates the
 *  Rust-stamped `label` (same four-word vocabulary as nudges). */
function cardTitle(label: string | undefined, kind: string): string {
  const stamped = label?.trim();
  if (stamped) return stamped;
  return kind === "anticipate" ? "Pause" : "Get specific";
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
  const lastSeqRef = useRef<number | null>(null);
  const answerScrollRef = useRef<HTMLDivElement>(null);
  const [unseen, setUnseen] = useState(0);

  // ── Ask-in-pill drawer ──────────────────────────────────────────────
  // Ask a question without leaving the meeting: the input is always present;
  // submitting opens a drawer with the answer. The pill holds only the most
  // recent Q&A — the full history lives in the main window / review.
  const [question, setQuestion] = useState("");
  const [isAsking, setIsAsking] = useState(false);
  const [answer, setAnswer] = useState<SessionAskRow | null>(null);
  // Echoed above the skeleton while the ask is in flight.
  const [pendingQuestion, setPendingQuestion] = useState<string | null>(null);
  const [askError, setAskError] = useState<string | null>(null);

  // The drawer is open (and the pill grown) whenever there's something to
  // show: a request in flight, an answer, or an error.
  const askOpen = isAsking || answer != null || askError != null;

  // On each new answer or in-flight follow-up, snap the answer scroll back to
  // the top so the user reads from the question/start rather than wherever the
  // previous answer was left scrolled.
  useEffect(() => {
    answerScrollRef.current?.scrollTo({ top: 0 });
  }, [answer, pendingQuestion]);

  async function handleAskSubmit(e: React.FormEvent): Promise<void> {
    e.preventDefault();
    const q = question.trim();
    if (!q || isAsking) return;
    setIsAsking(true);
    setPendingQuestion(q);
    setQuestion("");
    setAskError(null);
    setAnswer(null);
    try {
      // The pill is a separate window with no access to the main window's
      // session state, so resolve the active session from Rust at ask time.
      const sid = await activeSessionId();
      if (!sid) {
        setAskError("No active call to ask about.");
        setQuestion(q); // restore so the user can retry without retyping
        return;
      }
      const row = await askSession({
        sessionId: sid,
        question: q,
        origin: "pill",
      });
      setAnswer(row);
    } catch (err) {
      setAskError(err instanceof Error ? err.message : String(err));
      setQuestion(q);
    } finally {
      setIsAsking(false);
      setPendingQuestion(null);
    }
  }

  function closeAsk(): void {
    setAnswer(null);
    setPendingQuestion(null);
    setAskError(null);
  }

  // Grow the pill while the drawer is open so the answer is readable; shrink
  // back to compact when it closes. Routed through Rust so it re-anchors the
  // pill top-right on each resize — the pill hugs the right screen edge, so a
  // plain setSize from a fixed top-left origin would push the extra width
  // off-screen. Re-anchoring makes it grow leftward and stay fully visible.
  useEffect(() => {
    const w = askOpen ? PILL_WIDTH_EXPANDED : PILL_WIDTH_COMPACT;
    const h = askOpen ? PILL_HEIGHT_EXPANDED : PILL_HEIGHT_COMPACT;
    void resizeOverlay(w, h);
  }, [askOpen]);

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
  // the unseen arrival. Keyed on the newest item's monotonic seq (not length,
  // not key) so it still fires once the feed plateaus at MAX_ITEMS AND so a
  // dismissal — which changes the tail without anything arriving — never
  // scrolls the view or inflates the unseen count. Runs before paint so
  // there's no flicker.
  useLayoutEffect(() => {
    const lastSeq = items.length > 0 ? items[items.length - 1]!.seq : null;
    const prevSeq = lastSeqRef.current;
    lastSeqRef.current = lastSeq;
    if (lastSeq == null) return; // reset
    if (prevSeq != null && lastSeq <= prevSeq) return; // dismissal, not arrival
    if (stuckToBottomRef.current) {
      scrollFeedToBottom();
    } else {
      setUnseen((n) => n + 1);
    }
  }, [items]);

  /** Remove one feed item locally and record the dismissal. Dismissing a
   *  feed ITEM only — the pill window itself stays non-dismissible
   *  mid-call. Optimistic and fire-and-forget: the item never comes back
   *  on IPC failure (it's an instrumentation write, not user data). */
  function dismissItem(item: FeedItem): void {
    setItems((prev) => prev.filter((i) => i.key !== item.key));
    if (item.dbId != null) {
      const record = item.kind === "nudge" ? dismissNudge : dismissGuidanceCard;
      record(item.dbId).catch(() => undefined);
    }
  }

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
        // Reset the ask drawer so the pill opens compact on a new call.
        setAnswer(null);
        setPendingQuestion(null);
        setIsAsking(false);
        setAskError(null);
        setQuestion("");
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
      localStorage.getItem("nugget-theme") ?? "light",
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
          seq: seqRef.current,
          kind: "nudge",
          dbId: n.id ?? undefined,
          emoji: n.emoji,
          title: (n.label ?? "").trim(),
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
          seq: seqRef.current,
          kind: "guidance",
          dbId: g.id,
          emoji: g.emoji,
          title: cardTitle(g.label, g.kind),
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
        setAnswer(null);
        setPendingQuestion(null);
        setIsAsking(false);
        setAskError(null);
        setQuestion("");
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
              onClick={() => void expandToFull(false)}
              className="rounded-full bg-surface-2 px-2.5 py-1 text-[11px] font-medium text-text-primary transition-colors hover:bg-surface-2/70"
              title="Open the full window"
            >
              Expand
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
            onClick={() => {
              // While the answer drawer is open the user is reading/closing an
              // answer — a stray click near it must NOT open the main window.
              if (!askOpen) void expandToFull(false);
            }}
            title={askOpen ? undefined : "Click to open the full window"}
            className={`h-full overflow-y-auto px-2 py-2 ${
              askOpen ? "" : "cursor-pointer"
            }`}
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
                      className={`group relative mb-1.5 rounded-lg border-l-[3px] px-3 py-2.5 ${
                        isInterrupt(item.severity)
                          ? "bg-surface-2 ring-1 ring-inset ring-signal-critical/30"
                          : "bg-surface-2"
                      } ${isNewest ? "" : "opacity-70"}`}
                      style={{ borderLeftColor: dotColor(item.severity) }}
                    >
                      {/* Per-item dismiss — absolutely positioned so the
                          nudge text never reflows, hover-only so the feed
                          stays glanceable. stopPropagation keeps the click
                          off the feed's open-full-window handler; the feed
                          isn't a drag region (drag lives on the header). */}
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          dismissItem(item);
                        }}
                        aria-label="Dismiss"
                        title="Dismiss"
                        className="absolute right-1 top-1 flex h-4 w-4 items-center justify-center rounded text-text-faint opacity-0 transition-opacity hover:bg-surface-1 hover:text-text-primary group-hover:opacity-100"
                      >
                        <svg
                          width="10"
                          height="10"
                          viewBox="0 0 16 16"
                          fill="none"
                          aria-hidden="true"
                        >
                          <path
                            d="M4 4l8 8M12 4l-8 8"
                            stroke="currentColor"
                            strokeWidth="1.5"
                            strokeLinecap="round"
                          />
                        </svg>
                      </button>
                      {/* Title line: the recognition layer — the plain-word
                          category is what the attention-poor founder glances
                          at first, so it renders LARGER than the body's
                          supporting advice (Pass-2.1). Interrupt titles take
                          the tier color; ambient stay muted. */}
                      {item.title ? (
                        <div
                          className={`mb-0.5 font-bold uppercase tracking-[0.12em] ${
                            isNewest ? "text-[13px]" : "text-[11px]"
                          }`}
                          style={{
                            color: isInterrupt(item.severity)
                              ? dotColor(item.severity)
                              : "var(--color-text-muted)",
                          }}
                        >
                          {item.emoji ? `${item.emoji} ` : ""}
                          {item.title}
                        </div>
                      ) : null}
                      <div
                        className={`leading-snug text-text-primary ${
                          isNewest
                            ? "text-[14px] font-medium"
                            : "text-[12px] font-normal"
                        }`}
                      >
                        {!item.title && item.emoji ? `${item.emoji} ` : ""}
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

        {/* Answer drawer — only while there's something to show (a request in
            flight, an answer, or an error). Its own scroll, so a nudge landing
            in the feed above never scrolls the answer away. */}
        <AnimatePresence initial={false}>
          {askOpen ? (
            <motion.div
              key="ask-drawer"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={{ duration: 0.15 }}
              className="flex min-h-0 flex-[2] flex-col border-t border-border-subtle"
            >
              <div className="flex items-center justify-between px-3 pt-2">
                <span className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                  Answer
                </span>
                <button
                  type="button"
                  onClick={(e) => {
                    // Guard against the click bubbling to any container-level
                    // expand handler, and give a comfortable tap target so the
                    // close never misses onto the feed's open-full-window area.
                    e.stopPropagation();
                    closeAsk();
                  }}
                  className="-mr-1.5 flex h-7 w-7 items-center justify-center rounded text-text-faint transition-colors hover:bg-surface-2 hover:text-text-primary"
                  aria-label="Close answer"
                  title="Close"
                >
                  <svg width="14" height="14" viewBox="0 0 14 14" fill="none">
                    <path
                      d="M3.5 3.5l7 7M10.5 3.5l-7 7"
                      stroke="currentColor"
                      strokeWidth="1.5"
                      strokeLinecap="round"
                    />
                  </svg>
                </button>
              </div>
              <div
                ref={answerScrollRef}
                className="min-h-0 flex-1 overflow-y-auto px-3 pb-2.5"
              >
                {(answer?.question ?? pendingQuestion) ? (
                  <div className="mb-1.5 text-[11px] font-semibold text-text-primary">
                    {answer ? answer.question : pendingQuestion}
                  </div>
                ) : null}
                {isAsking ? (
                  <div className="flex flex-col gap-1.5 rounded-lg bg-surface-2 px-3 py-2.5">
                    <div className="h-2 w-[92%] animate-pulse rounded bg-surface-1" />
                    <div className="h-2 w-[76%] animate-pulse rounded bg-surface-1 [animation-delay:120ms]" />
                    <div className="h-2 w-[58%] animate-pulse rounded bg-surface-1 [animation-delay:240ms]" />
                    <div className="mt-1 flex items-center gap-1.5 text-[10px] text-text-faint">
                      <span className="inline-flex h-1.5 w-1.5 animate-pulse rounded-full bg-accent" />
                      <span>Reading the transcript…</span>
                    </div>
                  </div>
                ) : answer ? (
                  <div className="rounded-lg bg-surface-2 px-3 py-2 text-[12px] leading-snug text-text-muted [&>p:first-child]:mt-0 [&>p:last-child]:mb-0 [&>ul:first-child]:mt-0 [&>ul:last-child]:mb-0">
                    {renderMarkdown(answer.answer)}
                  </div>
                ) : null}
                {askError ? (
                  <p className="mt-1.5 text-[11px] text-signal-error">{askError}</p>
                ) : null}
              </div>
            </motion.div>
          ) : null}
        </AnimatePresence>

        {/* Ask input — always present so a question is one click away. */}
        <form
          onSubmit={handleAskSubmit}
          className="flex shrink-0 items-end gap-1.5 border-t border-border-subtle px-2.5 py-2"
        >
          <textarea
            value={question}
            onChange={(e) => setQuestion(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void handleAskSubmit(e);
              }
            }}
            placeholder="Ask about the call…"
            disabled={isAsking}
            rows={1}
            className="max-h-16 min-h-[32px] flex-1 resize-none rounded-md bg-surface-2 px-2.5 py-1.5 text-[12px] text-text-primary placeholder:text-text-faint focus:outline-none focus:ring-1 focus:ring-accent/40"
          />
          <button
            type="submit"
            disabled={!question.trim() || isAsking}
            className="flex h-8 w-8 flex-shrink-0 items-center justify-center rounded-md bg-accent text-[#0a0b0d] transition-opacity hover:opacity-90 disabled:opacity-40"
            aria-label="Ask"
            title="Ask (Enter)"
          >
            <svg width="13" height="13" viewBox="0 0 14 14" fill="none">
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
  );
}
