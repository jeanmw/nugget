import { useCallback, useEffect, useState } from "react";
import { AlertTriangle } from "lucide-react";
import Button from "@/components/Button";
import Card from "@/components/Card";
import {
  getPermissionStatus,
  openMicrophoneSettings,
  openNotificationSettings,
  openScreenRecordingSettings,
  type PermissionState,
  type PermissionStatus,
} from "@/lib/ipc";

type PermKey = "mic" | "screen_recording" | "notifications";

interface PermMeta {
  key: PermKey;
  label: string;
  blurb: string;
  /** Capture-critical permissions drive the proactive banner. */
  critical: boolean;
  open: () => Promise<void>;
}

const PERMS: PermMeta[] = [
  {
    key: "mic",
    label: "Microphone",
    blurb: "Captures your side of the call.",
    critical: true,
    open: openMicrophoneSettings,
  },
  {
    key: "screen_recording",
    label: "Screen Recording",
    blurb: "Captures the other person's audio (macOS).",
    critical: true,
    open: openScreenRecordingSettings,
  },
  {
    key: "notifications",
    label: "Notifications",
    blurb: "Meeting + coaching alerts.",
    critical: false,
    open: openNotificationSettings,
  },
];

/** Fetch permission status on mount and re-check when the window regains
 *  focus — so the UI clears itself after the user fixes a permission in
 *  System Settings and comes back. */
function usePermissionStatus(): {
  status: PermissionStatus | null;
  refresh: () => void;
} {
  const [status, setStatus] = useState<PermissionStatus | null>(null);
  const refresh = useCallback(() => {
    getPermissionStatus()
      .then(setStatus)
      .catch(() => {});
  }, []);
  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);
  return { status, refresh };
}

function StatusPill({ state }: { state: PermissionState }): JSX.Element {
  const map: Record<PermissionState, { label: string; cls: string }> = {
    granted: { label: "On", cls: "bg-signal-ok/15 text-signal-ok" },
    denied: { label: "Off", cls: "bg-signal-warn/15 text-signal-warn" },
    unknown: { label: "Not set", cls: "bg-surface-2 text-text-faint" },
  };
  const s = map[state];
  return (
    <span className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${s.cls}`}>
      {s.label}
    </span>
  );
}

/** Passive permissions-health section for Settings. */
export function PermissionsSection(): JSX.Element {
  const { status } = usePermissionStatus();
  return (
    <Card className="mt-3">
      {PERMS.map((p, i) => {
        const state = status?.[p.key] ?? "unknown";
        return (
          <div
            key={p.key}
            className={`flex items-center justify-between gap-4 px-6 py-4 ${
              i > 0 ? "border-t border-border-subtle" : ""
            }`}
          >
            <div className="min-w-0">
              <div className="flex items-center gap-2 text-sm text-text-primary">
                {p.label}
                <StatusPill state={state} />
              </div>
              <div className="mt-0.5 text-xs text-text-faint">{p.blurb}</div>
            </div>
            {state !== "granted" && (
              <Button size="sm" variant="ghost" onClick={() => void p.open()}>
                Open Settings
              </Button>
            )}
          </div>
        );
      })}
    </Card>
  );
}

/** Proactive banner shown (e.g. on Home) when a capture-critical
 *  permission is off, so the user fixes it before a call rather than
 *  discovering a half-recorded session. Dismissible; re-checks on focus. */
export function PermissionBanner(): JSX.Element | null {
  const { status } = usePermissionStatus();
  const [dismissed, setDismissed] = useState(false);

  if (!status || dismissed) return null;
  const missing = PERMS.filter(
    (p) => p.critical && status[p.key] !== "granted",
  );
  if (missing.length === 0) return null;

  const names = missing.map((m) => m.label).join(" and ");
  return (
    <div className="mb-4 flex items-start gap-3 rounded-lg border border-signal-warn/40 bg-signal-warn/10 px-4 py-3">
      <AlertTriangle size={16} className="mt-0.5 shrink-0 text-signal-warn" />
      <div className="min-w-0 flex-1">
        <div className="text-sm font-medium text-text-primary">
          {names} {missing.length > 1 ? "are" : "is"} off
        </div>
        <div className="mt-0.5 text-xs leading-relaxed text-text-muted">
          Calls won&rsquo;t record fully until you grant{" "}
          {missing.length > 1 ? "these" : "this"}. Enable in System Settings,
          then fully quit and relaunch Nugget.
        </div>
        <div className="mt-2 flex flex-wrap items-center gap-2">
          {missing.map((m) => (
            <Button
              key={m.key}
              size="sm"
              variant="secondary"
              onClick={() => void m.open()}
            >
              Open {m.label} settings
            </Button>
          ))}
          <button
            type="button"
            onClick={() => setDismissed(true)}
            className="text-xs text-text-faint underline-offset-2 transition-colors hover:text-text-muted hover:underline"
          >
            Dismiss
          </button>
        </div>
      </div>
    </div>
  );
}
