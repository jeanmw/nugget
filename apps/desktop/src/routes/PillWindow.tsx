import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useRef, useState } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { expandToFull } from "@/lib/ipc";
import type { GuidanceCardEvent, NudgeEvent } from "@/lib/transcript";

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

const MAX_ITEMS = 12;

export default function PillWindow(): JSX.Element {
  const [items, setItems] = useState<FeedItem[]>([]);
  const [elapsedSec, setElapsedSec] = useState(0);
  const startedAtRef = useRef<number | null>(null);
  const seqRef = useRef(0);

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
          severity: "info",
        };
        setItems((prev) => [item, ...prev].slice(0, MAX_ITEMS));
      }),
    );

    // Belt-and-suspenders: if the session completes (e.g. auto-stop) the
    // Rust side hides us, but clear state too.
    unlisteners.push(
      listen("session:complete", () => {
        setItems([]);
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
        {/* The window is undecorated, so the whole header is the drag
            handle. Tauri only starts a drag when the click target itself
            carries data-tauri-drag-region, so the non-interactive children
            (dot + timer) are pointer-events-none — clicks pass through to
            this div and drag. The buttons keep pointer events, so they
            click instead of dragging. */}
        <div
          data-tauri-drag-region
          className="flex cursor-grab select-none items-center justify-between gap-2 px-3 py-2 active:cursor-grabbing"
        >
          <div className="pointer-events-none flex items-center gap-2">
            <span
              className="rec-dot h-2 w-2 rounded-full"
              style={{ backgroundColor: "var(--color-signal-critical)" }}
            />
            <span className="font-mono text-[11px] tabular-nums text-text-muted">
              {formatElapsed(elapsedSec)}
            </span>
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => void expandToFull()}
              className="rounded-full bg-surface-2 px-2.5 py-1 text-[11px] font-medium text-text-primary transition-colors hover:bg-surface-2/70"
            >
              Ask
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

        {/* Nudge stack, newest on top. */}
        <div className="min-h-0 flex-1 overflow-y-auto px-2 py-2">
          {items.length === 0 ? (
            <div className="flex h-full items-center justify-center text-[12px] text-text-faint">
              Listening…
            </div>
          ) : (
            <AnimatePresence initial={false}>
              {items.map((item) => (
                <motion.div
                  key={item.key}
                  initial={{ opacity: 0, y: -6 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0 }}
                  transition={{ duration: 0.18 }}
                  className="mb-1.5 flex items-start gap-2 rounded-lg bg-surface-2/60 px-2.5 py-2"
                >
                  <span
                    className="mt-1 h-1.5 w-1.5 shrink-0 rounded-full"
                    style={{ backgroundColor: dotColor(item.severity) }}
                  />
                  <span className="text-[12px] leading-snug text-text-primary">
                    {item.emoji ? `${item.emoji} ` : ""}
                    {item.text}
                  </span>
                </motion.div>
              ))}
            </AnimatePresence>
          )}
        </div>
      </div>
    </div>
  );
}
