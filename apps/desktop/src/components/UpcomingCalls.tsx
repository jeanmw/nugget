import { Fragment, useState } from "react";
import { useNavigate } from "react-router-dom";
import { open } from "@tauri-apps/plugin-shell";
import Button from "@/components/Button";
import Card from "@/components/Card";
import ModePickerModal from "@/components/ModePickerModal";
import { useActiveSession } from "@/context/ActiveSessionContext";
import {
  recordUpcomingCallStarted,
  startLiveSession,
  type UpcomingEvent,
} from "@/lib/ipc";
import type { SessionMode } from "@/lib/types";
import { useUpcomingEvents } from "@/lib/useUpcomingEvents";

const PREVIEW = 3; // Home
const INITIAL = 5; // Calls, before "Show more"

function fmtTime(ts: number): string {
  try {
    return new Intl.DateTimeFormat(undefined, {
      hour: "numeric",
      minute: "2-digit",
    }).format(new Date(ts));
  } catch {
    return new Date(ts).toLocaleTimeString();
  }
}

function dayGroup(ts: number): string {
  const startOfDay = (x: Date): number =>
    new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diffDays = Math.round(
    (startOfDay(new Date(ts)) - startOfDay(new Date())) / 86_400_000,
  );
  if (diffDays <= 0) return "Today";
  if (diffDays === 1) return "Tomorrow";
  try {
    return new Intl.DateTimeFormat(undefined, { weekday: "long" }).format(new Date(ts));
  } catch {
    return "Later";
  }
}

/** Mirror the session-title format used by the meeting/reminder flows so a
 *  session started here gets a complete title on first insert. */
function composeTitle(title: string): string | undefined {
  const trimmed = title.trim();
  if (!trimmed) return undefined;
  try {
    const stamp = new Intl.DateTimeFormat(undefined, {
      month: "short",
      day: "numeric",
      year: "numeric",
      hour: "numeric",
      minute: "2-digit",
    }).format(new Date());
    return `${trimmed} · ${stamp}`;
  } catch {
    return trimmed;
  }
}

/// Presentational Upcoming list (assumes `events` is non-empty). Renders
/// grouped Today/Tomorrow rows with Start-now (→ mode picker → record) and
/// Join. "full" adds a Show-more expander; "preview" caps at 3 with a
/// See-all. Headless — the caller supplies the section/heading.
export function UpcomingCallsList({
  events,
  variant,
  onSeeAll,
}: {
  events: UpcomingEvent[];
  variant: "full" | "preview";
  onSeeAll?: () => void;
}): JSX.Element {
  const navigate = useNavigate();
  const { refresh: refreshActiveSession } = useActiveSession();
  const [expanded, setExpanded] = useState(false);
  const [pending, setPending] = useState<UpcomingEvent | null>(null);
  const [starting, setStarting] = useState(false);

  const limit = variant === "preview" ? PREVIEW : expanded ? events.length : INITIAL;
  const shown = events.slice(0, limit);
  const hidden = events.length - shown.length;

  const groups: { day: string; items: UpcomingEvent[] }[] = [];
  for (const ev of shown) {
    const day = dayGroup(ev.start_ts);
    const last = groups[groups.length - 1];
    if (last && last.day === day) last.items.push(ev);
    else groups.push({ day, items: [ev] });
  }

  async function handlePick(mode: SessionMode): Promise<void> {
    if (!pending || starting) return;
    setStarting(true);
    try {
      void recordUpcomingCallStarted();
      const sid = await startLiveSession({ title: composeTitle(pending.title), mode });
      void refreshActiveSession();
      setPending(null);
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`);
    } catch (e) {
      console.error("Failed to start session from upcoming call:", e);
    } finally {
      setStarting(false);
    }
  }

  function join(ev: UpcomingEvent): void {
    if (ev.join_url) void open(ev.join_url).catch(() => {});
  }

  return (
    <>
      <Card className="mt-3 divide-y divide-border-subtle">
        {groups.map((g) => (
          <Fragment key={g.day}>
            <div className="bg-surface-1/40 px-4 py-1.5 text-[11px] uppercase tracking-wider text-text-faint">
              {g.day}
            </div>
            {g.items.map((ev) => (
              <div key={ev.id} className="flex items-center gap-3 px-4 py-3">
                <div className="w-16 shrink-0 text-xs text-text-faint">
                  {fmtTime(ev.start_ts)}
                </div>
                <div className="flex-1 truncate text-sm text-text-primary">{ev.title}</div>
                {ev.join_url && (
                  <Button size="sm" variant="ghost" onClick={() => join(ev)}>
                    Join
                  </Button>
                )}
                <Button size="sm" variant="primary" onClick={() => setPending(ev)}>
                  Start now
                </Button>
              </div>
            ))}
          </Fragment>
        ))}
      </Card>

      {variant === "full" && hidden > 0 && (
        <button
          type="button"
          onClick={() => setExpanded(true)}
          className="mt-2 text-xs text-text-muted transition-colors hover:text-text-primary"
        >
          Show {hidden} more
        </button>
      )}
      {variant === "preview" && onSeeAll && events.length > PREVIEW && (
        <button
          type="button"
          onClick={onSeeAll}
          className="mt-2 text-xs text-text-muted transition-colors hover:text-text-primary"
        >
          See all ({events.length}) →
        </button>
      )}

      <ModePickerModal
        open={pending !== null}
        onSelect={(mode) => void handlePick(mode)}
        onCancel={() => setPending(null)}
        meetingTitle={pending?.title}
        starting={starting}
      />
    </>
  );
}

/// Self-fetching Upcoming section for the Calls page: owns the hook, renders
/// its own "Upcoming" heading, and shows an empty state when connected with
/// nothing in the next 24h. Self-renders null when not connected (the
/// connect banner handles that nudge).
export default function UpcomingCalls(): JSX.Element | null {
  const { connected, events, loading } = useUpcomingEvents();

  if (!connected || (loading && events.length === 0)) return null;

  return (
    <section className="mt-8">
      <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">Upcoming</h2>
      {events.length === 0 ? (
        <p className="mt-2 text-xs text-text-faint">No calls in the next 24 hours.</p>
      ) : (
        <UpcomingCallsList events={events} variant="full" />
      )}
    </section>
  );
}
