import { useEffect, useState } from "react";
import {
  getSettings,
  recordCalendarPromptDismissed,
  updateSettings,
} from "@/lib/ipc";
import { useGoogleCalendar } from "@/lib/useGoogleCalendar";

const SNOOZE_MS = 14 * 24 * 60 * 60 * 1000;
const CONFIRM_MS = 4000;

/** Calm top-of-app banner nudging the user to connect Google Calendar.
 *  Shows only when the integration is not connected and the user hasn't
 *  dismissed it — the ✕ snoozes it ~2 weeks (it comes back), "Don't show
 *  again" hides it permanently. Both persist in settings. Connect reuses
 *  the shared `useGoogleCalendar` hook, so it's identical to the Settings
 *  flow. When a banner-initiated connect succeeds it briefly shows a
 *  confirmation before disappearing, so the user gets clear feedback
 *  instead of the banner silently vanishing. Mounted in AppShell above the
 *  nav; self-renders null when it shouldn't appear. */
export default function GoogleCalendarConnectBanner(): JSX.Element | null {
  const { status, connecting, connect } = useGoogleCalendar();
  const [gateReady, setGateReady] = useState(false);
  const [suppressed, setSuppressed] = useState(true);
  const [connectClicked, setConnectClicked] = useState(false);
  const [justConnected, setJustConnected] = useState(false);

  useEffect(() => {
    getSettings()
      .then((raw) => {
        const gc = (
          raw as {
            integrations?: {
              google_calendar?: {
                connect_prompt_dismissed?: boolean;
                connect_prompt_snooze_until?: number | null;
              };
            };
          }
        ).integrations?.google_calendar;
        const dismissed = gc?.connect_prompt_dismissed === true;
        const snoozeUntil =
          typeof gc?.connect_prompt_snooze_until === "number"
            ? gc.connect_prompt_snooze_until
            : null;
        const snoozed = snoozeUntil !== null && Date.now() < snoozeUntil;
        setSuppressed(dismissed || snoozed);
      })
      .catch(() => setSuppressed(true))
      .finally(() => setGateReady(true));
  }, []);

  // When a connect started from THIS banner lands, show a brief "connected"
  // confirmation, then fade out.
  useEffect(() => {
    if (connectClicked && status?.connected) {
      setConnectClicked(false);
      setJustConnected(true);
      const t = window.setTimeout(() => setJustConnected(false), CONFIRM_MS);
      return () => window.clearTimeout(t);
    }
    return undefined;
  }, [connectClicked, status?.connected]);

  function snooze(): void {
    setSuppressed(true);
    void updateSettings({
      integrations: {
        google_calendar: { connect_prompt_snooze_until: Date.now() + SNOOZE_MS },
      },
    });
    void recordCalendarPromptDismissed(false);
  }

  function never(): void {
    setSuppressed(true);
    void updateSettings({
      integrations: { google_calendar: { connect_prompt_dismissed: true } },
    });
    void recordCalendarPromptDismissed(true);
  }

  if (justConnected) {
    return (
      <div
        role="status"
        className="flex items-center justify-center gap-2 border-b border-border-subtle bg-surface-2 px-4 py-2 text-sm text-text-primary"
      >
        <span className="text-base leading-none">✅</span>
        <span>
          Google Calendar connected. You&apos;ll get a heads-up before your calls.
        </span>
      </div>
    );
  }

  // Wait until we know both the dismiss state and the connection status;
  // never show the prompt when already connected.
  if (!gateReady || suppressed || status === null || status.connected) {
    return null;
  }

  return (
    <div
      role="status"
      className="flex items-center justify-center gap-3 border-b border-border-subtle bg-surface-2 px-4 py-2 text-sm text-text-primary"
    >
      <span className="text-base leading-none">📅</span>
      <span>Connect Google Calendar to get a heads-up before every call.</span>
      <button
        type="button"
        onClick={() => {
          setConnectClicked(true);
          void connect();
        }}
        disabled={connecting}
        className="rounded bg-brand px-3 py-1 text-xs font-medium text-white transition-opacity hover:opacity-90 disabled:opacity-60"
      >
        {connecting ? "Connecting…" : "Connect"}
      </button>
      <button
        type="button"
        onClick={never}
        className="rounded px-2 py-1 text-xs text-text-muted transition-colors hover:text-text-primary"
      >
        Don&apos;t show again
      </button>
      <button
        type="button"
        onClick={snooze}
        aria-label="Dismiss"
        className="ml-0.5 rounded px-2 py-1 text-text-muted transition-colors hover:text-text-primary"
      >
        ✕
      </button>
    </div>
  );
}
