import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getSettings, startLiveSession } from "@/lib/ipc";
import PreCallDialog, {
  type PreCallResult,
} from "@/components/PreCallDialog";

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
 *  the same meeting when the user actively said "no thanks". The Rust
 *  side raises + focuses the main window when the native notification
 *  fires, so the toast appears in front without a separate click
 *  handler on the notification itself (tauri-plugin-notification v2
 *  doesn't expose one cross-platform on desktop). */
export default function MeetingDetectedToast(): JSX.Element {
  const navigate = useNavigate();
  const [visible, setVisible] = useState<MeetingDetectedEvent | null>(null);
  const [starting, setStarting] = useState(false);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [founderContextIsSet, setFounderContextIsSet] = useState(false);

  useEffect(() => {
    let unlisten: UnlistenFn | undefined;
    listen<MeetingDetectedEvent>("meeting:detected", (event) => {
      const payload = event.payload;
      const cooldownElapsedMs = Date.now() - lastDismissed(payload.app);
      if (cooldownElapsedMs < COOLDOWN_MIN * 60 * 1000) {
        return;
      }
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

  // Read founder-context presence once per mount so the pre-call
  // dialog knows whether to enable Auto-suggest.
  useEffect(() => {
    getSettings()
      .then((raw) => {
        const ctx = (
          raw as { founder?: { what_youre_working_on?: string | null } }
        ).founder?.what_youre_working_on;
        setFounderContextIsSet(Boolean(ctx && ctx.trim().length > 0));
      })
      .catch(() => {});
  }, []);

  function handleOpenDialog(): void {
    if (!visible || starting) return;
    setDialogOpen(true);
  }

  async function handleDialogStart(result: PreCallResult): Promise<void> {
    if (!visible || starting) return;
    setDialogOpen(false);
    setStarting(true);
    try {
      const sid = await startLiveSession({
        title: result.title,
        callPlan: result.callPlan.length > 0 ? result.callPlan : undefined,
        plannedDurationSec: result.plannedDurationSec ?? undefined,
      });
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
                onClick={handleOpenDialog}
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
      <PreCallDialog
        open={dialogOpen && visible !== null}
        defaultTitle={
          (visible && composeTitle(visible.meeting_title)) ?? ""
        }
        founderContextIsSet={founderContextIsSet}
        onStart={handleDialogStart}
        onCancel={() => setDialogOpen(false)}
      />
    </AnimatePresence>
  );
}
