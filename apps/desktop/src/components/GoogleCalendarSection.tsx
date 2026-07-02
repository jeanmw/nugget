import { useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-shell";
import Button from "@/components/Button";
import Card from "@/components/Card";
import {
  disconnectGoogleCalendar,
  getGoogleCalendarStatus,
  getSettings,
  googleCalendarStart,
  updateSettings,
  type GoogleCalendarStatus,
} from "@/lib/ipc";

const LEAD_OPTIONS = [
  { label: "1 min", seconds: 60 },
  { label: "2 min", seconds: 120 },
  { label: "5 min", seconds: 300 },
];

const CONNECT_TIMEOUT_MS = 3 * 60 * 1000;
const POLL_MS = 2000;

/// Settings card for the opt-in Google Calendar integration. Manages its
/// own connect/disconnect/status via the dedicated commands (the OAuth
/// callback lands on the backend, so "Connect" opens the consent URL then
/// polls status until connected). Lead time persists through the generic
/// settings patch.
export default function GoogleCalendarSection(): JSX.Element {
  const [status, setStatus] = useState<GoogleCalendarStatus | null>(null);
  const [connecting, setConnecting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [leadSeconds, setLeadSeconds] = useState(120);
  const pollRef = useRef<number | null>(null);

  const refresh = useCallback(async (): Promise<GoogleCalendarStatus | null> => {
    try {
      const s = await getGoogleCalendarStatus();
      setStatus(s);
      return s;
    } catch {
      return null;
    }
  }, []);

  useEffect(() => {
    void refresh();
    getSettings()
      .then((raw) => {
        const gc = (
          raw as {
            integrations?: { google_calendar?: { reminder_lead_seconds?: number } };
          }
        ).integrations?.google_calendar;
        if (gc && typeof gc.reminder_lead_seconds === "number") {
          setLeadSeconds(gc.reminder_lead_seconds);
        }
      })
      .catch(() => {});
    return () => {
      if (pollRef.current) window.clearInterval(pollRef.current);
    };
  }, [refresh]);

  const handleConnect = useCallback(async (): Promise<void> => {
    setError(null);
    setConnecting(true);
    try {
      const authUrl = await googleCalendarStart();
      await open(authUrl);
      const started = Date.now();
      if (pollRef.current) window.clearInterval(pollRef.current);
      pollRef.current = window.setInterval(() => {
        void refresh().then((s) => {
          const timedOut = Date.now() - started > CONNECT_TIMEOUT_MS;
          if (s?.connected || timedOut) {
            if (pollRef.current) window.clearInterval(pollRef.current);
            pollRef.current = null;
            setConnecting(false);
            if (!s?.connected && timedOut) {
              setError("Connection timed out — try again.");
            }
          }
        });
      }, POLL_MS);
    } catch (e) {
      setConnecting(false);
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [refresh]);

  const handleDisconnect = useCallback(async (): Promise<void> => {
    setError(null);
    try {
      await disconnectGoogleCalendar();
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [refresh]);

  function setLead(seconds: number): void {
    setLeadSeconds(seconds);
    void updateSettings({
      integrations: { google_calendar: { reminder_lead_seconds: seconds } },
    });
  }

  const connected = status?.connected ?? false;

  return (
    <section className="mt-10">
      <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
        Google Calendar
      </h2>
      <p className="mt-1 text-xs text-text-faint">
        Connect your calendar and Nugget notifies you a few minutes before each
        meeting, so you never forget to record. Read-only access to event times
        and titles; disconnect any time and access is revoked.
      </p>
      <Card className="mt-3">
        <div className="flex items-center justify-between px-6 py-4">
          <div>
            <div className="text-sm text-text-primary">
              {connected ? "Connected" : "Not connected"}
            </div>
            <div className="text-xs text-text-faint">
              {connected && status?.email
                ? status.email
                : "Get a heads-up before calls start."}
            </div>
          </div>
          <div className="flex gap-2">
            {connected ? (
              <Button
                size="sm"
                variant="ghost"
                onClick={() => void handleDisconnect()}
              >
                Disconnect
              </Button>
            ) : (
              <Button
                size="sm"
                variant="primary"
                disabled={connecting}
                onClick={() => void handleConnect()}
              >
                {connecting ? "Connecting…" : "Connect"}
              </Button>
            )}
          </div>
        </div>
        {connected && (
          <div className="flex items-center justify-between border-t border-border-subtle px-6 py-4">
            <div>
              <div className="text-sm text-text-primary">
                Remind me before a call
              </div>
              <div className="text-xs text-text-faint">
                How early the reminder fires.
              </div>
            </div>
            <div className="flex gap-2">
              {LEAD_OPTIONS.map((opt) => (
                <Button
                  key={opt.seconds}
                  size="sm"
                  variant={leadSeconds === opt.seconds ? "primary" : "ghost"}
                  onClick={() => setLead(opt.seconds)}
                >
                  {opt.label}
                </Button>
              ))}
            </div>
          </div>
        )}
      </Card>
      {error && <p className="mt-2 text-xs text-red-400">{error}</p>}
    </section>
  );
}
