import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { startLiveSession, acknowledgeMeeting } from "@/lib/ipc";
import type { SessionMode } from "@/lib/types";
import ModePickerModal from "@/components/ModePickerModal";
import { useActiveSession } from "@/context/ActiveSessionContext";

type MeetingApp = "zoom" | "teams" | "meet";

interface MeetingDetectedEvent {
  app: MeetingApp;
  display_name: string;
  /** Normalized title from the window/tab (meeting topic, calendar
   *  event, etc.) or null if none could be extracted. */
  meeting_title: string | null;
  /** "cold_start" when the app was already running when Nugget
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

/** Root-level listener for the backend's `meeting:detected` event.
 *  Shows a dismissable toast inviting the user to start recording.
 *  Consent-first: never auto-starts; always requires a click.
 *  Dismissing ("Not now") or starting a session acknowledges the
 *  meeting to the backend (`acknowledgeMeeting`), which suppresses both
 *  the `meeting:detected` event and the native banner for that app until
 *  the call ends — so one "no thanks" sticks for the whole call without
 *  an arbitrary time-based cooldown. The Rust side raises + focuses the
 *  main window when the native notification fires, so the toast appears
 *  in front without a separate click handler on the notification itself
 *  (tauri-plugin-notification v2 doesn't expose one cross-platform). */
export default function MeetingDetectedToast(): JSX.Element {
  const navigate = useNavigate();
  const { refresh: refreshActiveSession } = useActiveSession();
  const [visible, setVisible] = useState<MeetingDetectedEvent | null>(null);
  const [starting, setStarting] = useState(false);
  const [pickerOpen, setPickerOpen] = useState(false);

  useEffect(() => {
    const unlisteners: UnlistenFn[] = [];
    // Passive live detection → gentle bottom-left toast (consent-first).
    // The backend already suppresses acknowledged meetings, so any event
    // that reaches us is one we should surface.
    listen<MeetingDetectedEvent>("meeting:detected", (event) => {
      setVisible(event.payload);
    })
      .then((u) => unlisteners.push(u))
      .catch(() => {});
    // Explicit "Start call" click on the native OS banner → jump straight
    // to the mode picker (Rust emits this from
    // request_start_from_notification). A click is an explicit start
    // intent, so we skip the intermediate toast.
    listen<MeetingDetectedEvent>("meeting:start_requested", (event) => {
      setVisible(event.payload);
      setPickerOpen(true);
    })
      .then((u) => unlisteners.push(u))
      .catch(() => {});
    return () => {
      unlisteners.forEach((u) => u());
    };
  }, []);

  async function handlePickerSelect(
    mode: SessionMode,
    context?: { notes: string; company: string },
  ): Promise<void> {
    if (!visible || starting) return;
    setStarting(true);
    try {
      const sid = await startLiveSession({
        title: composeTitle(visible.meeting_title),
        mode,
        callContext: context?.notes,
        companyDomain: context?.company,
      });
      void refreshActiveSession();
      // Don't re-prompt for this call once we're recording it.
      void acknowledgeMeeting(visible.app);
      setPickerOpen(false);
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
    void acknowledgeMeeting(visible.app);
    setVisible(null);
  }

  return (
    <>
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
                Starts a Nugget session with live coaching. Nothing leaves
                your device unless you export.
              </p>
              <div className="mt-3 flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => setPickerOpen(true)}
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

      <ModePickerModal
        open={pickerOpen}
        onSelect={(mode, context) => void handlePickerSelect(mode, context)}
        onCancel={() => setPickerOpen(false)}
        meetingTitle={visible?.meeting_title}
        starting={starting}
      />
    </>
  );
}
