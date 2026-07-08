import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { AnimatePresence, motion } from "framer-motion";
import { useActiveSession } from "@/context/ActiveSessionContext";
import { closeCoachingOverlay, getSettings, stopLiveSession } from "@/lib/ipc";
import Button from "@/components/Button";
import ModeBadge from "@/components/ModeBadge";

/** Formats seconds elapsed as MM:SS, or H:MM:SS once past an hour — mirrors
 *  the call-length readout LiveSession renders during a live session. */
function formatElapsed(startedAt: string): string {
  const startMs = new Date(startedAt).getTime();
  const elapsedSec = Math.max(0, Math.floor((Date.now() - startMs) / 1000));
  const hours = Math.floor(elapsedSec / 3600);
  const minutes = Math.floor((elapsedSec % 3600) / 60);
  const seconds = elapsedSec % 60;
  const mm = String(minutes).padStart(2, "0");
  const ss = String(seconds).padStart(2, "0");
  return hours > 0 ? `${hours}:${mm}:${ss}` : `${mm}:${ss}`;
}

/**
 * App-wide "a call is recording" indicator, mounted in AppShell so it
 * persists across every route — navigating to Modes/Settings/etc never
 * hides the fact that a session is live. Self-renders null whenever
 * there's no active session, and also in compact coaching-window mode
 * (the floating pill already plays this role there, so showing both
 * would be redundant chrome).
 */
export default function SessionBar(): JSX.Element | null {
  const { active, refresh } = useActiveSession();
  const navigate = useNavigate();
  const [compactMode, setCompactMode] = useState(false);
  const [elapsed, setElapsed] = useState("");

  // Mirrors LiveSession.tsx's read of ui.coaching_window_mode — there's no
  // shared settings hook/store today, so read + cast locally like every
  // other call site does.
  useEffect(() => {
    let cancelled = false;
    getSettings()
      .then((raw) => {
        if (cancelled) return;
        const ui = (raw as { ui?: { coaching_window_mode?: string } }).ui;
        setCompactMode(ui?.coaching_window_mode === "compact");
      })
      .catch(() => {
        if (!cancelled) setCompactMode(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!active) return;
    setElapsed(formatElapsed(active.started_at));
    const interval = setInterval(() => {
      setElapsed(formatElapsed(active.started_at));
    }, 1000);
    return () => clearInterval(interval);
  }, [active]);

  if (!active || compactMode) return null;

  const handleBackToCall = (): void => {
    navigate(`/session/${active.session_id}?sid=${active.session_id}`);
  };

  const handleStop = async (): Promise<void> => {
    try {
      // The app-wide bar only ever exposes a manual Stop — no auto-stop
      // wiring lives here (that's LiveSession's meeting-detector/cap
      // listeners), so this is always a user-initiated stop.
      await stopLiveSession(active.session_id, "user_stop");
    } catch {
      // Still navigate even if the stop call fails — mirrors LiveSession's
      // handleStop, which never lets a failed stop trap the user mid-call.
    }
    // Mirrors LiveSession's handleStop: tear down the overlay on a real
    // stop regardless of which surface (in-call button vs. this app-wide
    // bar) triggered it, so stopping from here doesn't orphan the pill.
    void closeCoachingOverlay();
    void refresh();
    navigate(`/session/${active.session_id}`);
  };

  return (
    <AnimatePresence>
      <motion.div
        initial={{ opacity: 0, y: -8 }}
        animate={{ opacity: 1, y: 0 }}
        exit={{ opacity: 0, y: -8 }}
        transition={{ duration: 0.2 }}
        className="sticky top-0 z-50 border-b border-border-subtle bg-surface-1"
      >
        <div className="mx-auto flex max-w-6xl items-center gap-3 px-8 py-2">
          <span
            aria-hidden="true"
            className="h-2 w-2 shrink-0 animate-pulse rounded-full bg-signal-critical"
          />
          <span className="text-sm font-medium text-text-primary">Recording</span>
          <span className="text-sm tabular-nums text-text-muted">{elapsed}</span>
          <ModeBadge mode={active.mode} size="sm" />
          <div className="ml-auto flex items-center gap-2">
            <Button size="sm" variant="outline" onClick={handleBackToCall}>
              Back to call
            </Button>
            <Button size="sm" variant="danger" onClick={() => void handleStop()}>
              Stop
            </Button>
          </div>
        </div>
      </motion.div>
    </AnimatePresence>
  );
}
