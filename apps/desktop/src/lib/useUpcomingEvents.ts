import { useCallback, useEffect, useState } from "react";
import { getUpcomingCalendarEvents, type UpcomingEvent } from "@/lib/ipc";

/** 7-day horizon for the Upcoming list (server clamps to ≤7d). Seven days is
 *  the natural cap: within a week each weekday label ("Wednesday", …) is
 *  unambiguous, so the day-grouped list stays readable without dated headers. */
const WINDOW_MINUTES = 7 * 24 * 60;

export interface UseUpcomingEvents {
  connected: boolean;
  events: UpcomingEvent[];
  loading: boolean;
  refresh: () => Promise<void>;
}

/// Fetches the next 7 days of calendar events for the Upcoming surfaces
/// (Calls + Home). Refreshes on mount and whenever the window regains
/// focus — matching how Sessions/Home already re-fetch — so the list stays
/// current without a poller. Events are ephemeral (never stored).
export function useUpcomingEvents(): UseUpcomingEvents {
  const [connected, setConnected] = useState(false);
  const [events, setEvents] = useState<UpcomingEvent[]>([]);
  const [loading, setLoading] = useState(true);

  const refresh = useCallback(async (): Promise<void> => {
    try {
      const r = await getUpcomingCalendarEvents(WINDOW_MINUTES);
      setConnected(r.connected);
      setEvents(r.events ?? []);
    } catch {
      // Transient failure — keep the prior list rather than flashing empty.
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const onFocus = (): void => void refresh();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refresh]);

  return { connected, events, loading, refresh };
}
