import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useRef, useState } from "react";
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

// Keep the overlay glanceable: only the most recent few nudges, no
// scrolling. Older coaching lives in the full app's feed / transcript.
const MAX_ITEMS = 3;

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
        // Newest on top, capped — glanceable without scrolling.
        setItems((prev) => [item, ...prev].slice(0, MAX_ITEMS));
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
        setItems((prev) => [item, ...prev].slice(0, MAX_ITEMS));
      }),
    );

    // Belt-and-suspenders: if the session completes (e.g. auto-stop) the
    // Rust side hides us, but clear state too.
    unlisteners.push(
      listen("session:complete", () => {
        setItems([]);
        setLatestPartial("");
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

        {/* Nudge stack, newest on top. Clicking anywhere here opens the
            full app window (without focusing Ask). Drag stays on the
            header above. */}
        <div
          onClick={() => void expandToFull(false)}
          title="Click to open the full window"
          className="min-h-0 flex-1 cursor-pointer overflow-y-auto px-2 py-2"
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
              {items.map((item, i) => (
                <motion.div
                  key={item.key}
                  initial={{ opacity: 0, y: -6 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0 }}
                  transition={{ duration: 0.18 }}
                  className={`mb-1.5 rounded-lg border-l-[3px] bg-surface-2 px-3 py-2.5 ${
                    i === 0 ? "" : "opacity-80"
                  }`}
                  style={{ borderLeftColor: dotColor(item.severity) }}
                >
                  <div
                    className={`leading-snug text-text-primary ${
                      i === 0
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
              ))}
            </AnimatePresence>
          )}
        </div>
      </div>
    </div>
  );
}
