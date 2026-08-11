import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { startCallFromPicker } from "@/lib/startSession";
import ModePickerModal from "@/components/ModePickerModal";
import type { PickerSelection } from "@/components/ModePickerModal";
import { useActiveSession } from "@/context/ActiveSessionContext";

/** Payload of the Rust calendar poller's `calendar:meeting_soon` event. */
interface MeetingSoonEvent {
  event_id: string;
  title: string;
  start_ts: number;
  join_url: string | null;
  lead_seconds: number;
  attendee_emails: string[];
}

/** Mirror of MeetingDetectedToast's title composition so a session started
 *  from a reminder gets a complete title on first insert. */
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

function composeTitle(title: string): string | undefined {
  const trimmed = title.trim();
  if (!trimmed) return undefined;
  return `${trimmed} · ${dateStamp()}`;
}

/** Root-level listener for the calendar poller's `calendar:meeting_soon`
 *  event — a Granola-style heads-up a few minutes before a calendar event
 *  starts. Consent-first: shows a dismissable toast → mode picker → start,
 *  never auto-starting (mirrors MeetingDetectedToast). The Rust poller
 *  dedupes per event, so any event that reaches us is one to surface. */
export default function CalendarReminderToast(): JSX.Element {
  const navigate = useNavigate();
  const { refresh: refreshActiveSession } = useActiveSession();
  const [visible, setVisible] = useState<MeetingSoonEvent | null>(null);
  const [starting, setStarting] = useState(false);
  const [pickerOpen, setPickerOpen] = useState(false);

  useEffect(() => {
    const unlisteners: UnlistenFn[] = [];
    listen<MeetingSoonEvent>("calendar:meeting_soon", (event) => {
      setVisible(event.payload);
    })
      .then((u) => unlisteners.push(u))
      .catch(() => {});
    // Native-banner "Start call" click: skip the toast, open the picker
    // straight away (an explicit "start now", mirroring meeting:start_requested).
    listen<MeetingSoonEvent>("calendar:start_requested", (event) => {
      setVisible(event.payload);
      setPickerOpen(true);
    })
      .then((u) => unlisteners.push(u))
      .catch(() => {});
    return () => {
      unlisteners.forEach((u) => u());
    };
  }, []);

  async function handlePickerSelect(selection: PickerSelection): Promise<void> {
    if (!visible || starting) return;
    setStarting(true);
    try {
      const sid = await startCallFromPicker(selection, {
        title: composeTitle(visible.title),
        // Pulls any notes saved against this event in the Upcoming list.
        calendarEventId: visible.event_id,
        // Without this, a call started from the toast keys nothing: the
        // Upcoming list is the only other surface that supplies attendee
        // emails, and event prep no longer persists a derived domain.
        attendeeEmails: visible.attendee_emails,
      });
      void refreshActiveSession();
      setPickerOpen(false);
      setVisible(null);
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`);
    } catch (e) {
      console.error("Failed to start session from calendar reminder:", e);
    } finally {
      setStarting(false);
    }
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
            <div className="mt-0.5 text-2xl leading-none">📅</div>
            <div className="flex-1">
              <div className="text-sm font-semibold text-text-primary">
                Upcoming call, want to record it?
              </div>
              {visible.title && (
                <p className="mt-1 truncate text-xs text-text-primary">
                  &ldquo;{visible.title}&rdquo;
                </p>
              )}
              <p className="mt-1 text-xs text-text-muted">
                Starting soon. Starts a Nugget session with live coaching.
                Nothing leaves your device unless you export.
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
                  onClick={() => setVisible(null)}
                  className="rounded-md px-3 py-1.5 text-xs text-text-muted transition-colors hover:bg-surface-2 hover:text-text-primary"
                >
                  Dismiss
                </button>
              </div>
            </div>
          </motion.div>
        )}
      </AnimatePresence>

      <ModePickerModal
        open={pickerOpen}
        onSelect={(selection) => void handlePickerSelect(selection)}
        onCancel={() => setPickerOpen(false)}
        meetingTitle={visible?.title}
        starting={starting}
      />
    </>
  );
}
