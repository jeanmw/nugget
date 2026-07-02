import { useEffect, useState } from "react";
import Button from "@/components/Button";
import Card from "@/components/Card";
import { getSettings, updateSettings } from "@/lib/ipc";
import { useGoogleCalendar } from "@/lib/useGoogleCalendar";

const LEAD_OPTIONS = [
  { label: "1 min", seconds: 60 },
  { label: "2 min", seconds: 120 },
  { label: "5 min", seconds: 300 },
];

/// Settings card for the opt-in Google Calendar integration. Connect /
/// disconnect / status come from the shared `useGoogleCalendar` hook (also
/// used by the connect banner); this card additionally owns the reminder
/// lead-time control, persisted through the generic settings patch.
export default function GoogleCalendarSection(): JSX.Element {
  const { status, connecting, error, connect, disconnect } = useGoogleCalendar();
  const [leadSeconds, setLeadSeconds] = useState(300);

  useEffect(() => {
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
  }, []);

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
                onClick={() => void disconnect()}
              >
                Disconnect
              </Button>
            ) : (
              <Button
                size="sm"
                variant="primary"
                disabled={connecting}
                onClick={() => void connect()}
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
