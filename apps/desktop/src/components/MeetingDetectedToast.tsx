import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { startLiveSession } from "@/lib/ipc";

type MeetingApp = "zoom" | "teams" | "meet";

interface MeetingDetectedEvent {
  app: MeetingApp;
  display_name: string;
  /** Normalized title from the window/tab (meeting topic, calendar
   *  event, etc.) or null if none could be extracted. */
  meeting_title: string | null;
  /** "cold_start" when the app was already running when Discovery
   *  launched; "live" when we caught it opening during the session. */
  source: "cold_start" | "live";
}

/** Matches the backend's `default_session_title` format
 *  ("Apr 20, 2026 · 2:32 PM") using Intl so locale-aware users still
 *  get a sensible string. We compose it client-side on click so the
 *  session gets a complete title on first insert — avoids a visible
 *  "Untitled" flash followed by a rename IPC. */
function dateStamp(): string {
  try {
    return new Intl.DateTimeFormat(undefined, {
      month: "short",
      day: "numeric",
      year: "numeric",
      hour: "numeric",
      minute: "2-digit",
    }).format(new Date());
  } catch {
    return new Date().toLocaleString();
  }
}

function composeTitle(meetingTitle: string | null): string | undefined {
  const trimmed = (meetingTitle ?? "").trim();
  if (!trimmed) return undefined; // backend will fill in the date default
  return `${trimmed} · ${dateStamp()}`;
}

const COOLDOWN_MIN = 15;
const COOLDOWN_STORAGE_PREFIX = "discovery.meeting-detected.dismissed.";

/** ms epoch of the last dismiss for this app, or 0. */
function lastDismissed(app: MeetingApp): number {
  try {
    const raw = localStorage.getItem(COOLDOWN_STORAGE_PREFIX + app);
    return raw ? parseInt(raw, 10) || 0 : 0;
  } catch {
    return 0;
  }
}

function markDismissed(app: MeetingApp): void {
  try {
    localStorage.setItem(COOLDOWN_STORAGE_PREFIX + app, String(Date.now()));
  } catch {
    // ignore
  }
}

/** Root-level listener for the backend's `meeting:detected` event.
 *  Shows a dismissable toast inviting the user to start recording.
 *  Consent-first: never auto-starts; always requires a click.
 *  Per-app 15-minute cooldown after a dismiss so we don't re-nag during
 *  the same meeting when the user actively said "no thanks". */
/** Grace window after a detection in which a window-focus event is
 *  interpreted as "user clicked the native notification to come here".
 *  Long enough to account for OS animation latency, short enough that
 *  randomly clicking Discovery in the dock 10 minutes later doesn't
 *  surprise-start a session. */
const NOTIFICATION_FOCUS_GRACE_MS = 60_000;

export default function MeetingDetectedToast(): JSX.Element {
  const navigate = useNavigate();
  const [visible, setVisible] = useState<MeetingDetectedEvent | null>(null);
  const [starting, setStarting] = useState(false);
  /** Timestamp of the most recent detection event. If the window
   *  regains focus within NOTIFICATION_FOCUS_GRACE_MS of this, we
   *  interpret that as "user clicked the notification" and auto-start. */
  const lastDetectedAtRef = useRef<number>(0);
  /** Guard against double-starting if focus + explicit Start both fire. */
  const autoStartedRef = useRef(false);

  useEffect(() => {
    let unlisten: UnlistenFn | undefined;
    listen<MeetingDetectedEvent>("meeting:detected", (event) => {
      const payload = event.payload;
      const cooldownElapsedMs = Date.now() - lastDismissed(payload.app);
      if (cooldownElapsedMs < COOLDOWN_MIN * 60 * 1000) {
        return; // still within dismiss cooldown
      }
      lastDetectedAtRef.current = Date.now();
      autoStartedRef.current = false;
      setVisible(payload);
    })
      .then((u) => {
        unlisten = u;
      })
      .catch(() => {});
    return () => {
      unlisten?.();
    };
  }, []);

  // When Discovery regains window focus shortly after a detection, treat
  // it as "the user clicked the native notification to come here" and
  // auto-start the session. Gives a true one-click flow from OS
  // notification → recording session with the meeting title, which is
  // what tauri-plugin-notification v2 can't give us directly (no
  // cross-platform click handler on the notification itself).
  useEffect(() => {
    function onFocus(): void {
      if (autoStartedRef.current || starting) return;
      if (!visible) return;
      const sinceDetected = Date.now() - lastDetectedAtRef.current;
      if (sinceDetected > NOTIFICATION_FOCUS_GRACE_MS) return;
      autoStartedRef.current = true;
      void handleStart();
    }
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
    // `handleStart` is stable enough; we deliberately don't list it as a
    // dep to avoid re-attaching on every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [visible, starting]);

  async function handleStart(): Promise<void> {
    if (!visible || starting) return;
    setStarting(true);
    try {
      const title = composeTitle(visible.meeting_title);
      const sid = await startLiveSession(title);
      setVisible(null);
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`);
    } catch (e) {
      console.error("Failed to start session from meeting prompt:", e);
    } finally {
      setStarting(false);
    }
  }

  function handleDismiss(): void {
    if (!visible) return;
    markDismissed(visible.app);
    setVisible(null);
  }

  return (
    <AnimatePresence>
      {visible && (
        <motion.div
          initial={{ opacity: 0, y: 16, scale: 0.97 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={{ opacity: 0, y: 10, scale: 0.97 }}
          transition={{ type: "spring", stiffness: 380, damping: 32 }}
          className="fixed bottom-6 left-6 z-50 flex max-w-sm items-start gap-4 rounded-2xl border border-accent/30 bg-surface-1 px-5 py-4 shadow-2xl shadow-black/40"
        >
          <div className="mt-0.5 text-2xl leading-none">🎙️</div>
          <div className="flex-1">
            <div className="text-sm font-semibold text-text-primary">
              {visible.display_name} is running — want to record this call?
            </div>
            {visible.meeting_title && (
              <p className="mt-1 truncate text-xs text-text-primary">
                &ldquo;{visible.meeting_title}&rdquo;
              </p>
            )}
            <p className="mt-1 text-xs text-text-muted">
              Starts a Discovery session with live coaching. Nothing leaves
              your device unless you export.
            </p>
            <div className="mt-3 flex items-center gap-2">
              <button
                type="button"
                onClick={() => void handleStart()}
                disabled={starting}
                className="rounded-md bg-accent px-3 py-1.5 text-xs font-semibold text-[#0a0b0d] transition-opacity hover:opacity-90 disabled:opacity-60"
              >
                {starting ? "Starting…" : "Start session"}
              </button>
              <button
                type="button"
                onClick={handleDismiss}
                className="rounded-md px-3 py-1.5 text-xs text-text-muted transition-colors hover:bg-surface-2 hover:text-text-primary"
              >
                Not now
              </button>
            </div>
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
