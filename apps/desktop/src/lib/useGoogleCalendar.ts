import { useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-shell";
import {
  disconnectGoogleCalendar,
  getGoogleCalendarStatus,
  googleCalendarStart,
  type GoogleCalendarStatus,
} from "@/lib/ipc";

const CONNECT_TIMEOUT_MS = 3 * 60 * 1000;
const POLL_MS = 2000;

export interface UseGoogleCalendar {
  /** null until the first status fetch resolves. */
  status: GoogleCalendarStatus | null;
  connecting: boolean;
  error: string | null;
  connect: () => Promise<void>;
  disconnect: () => Promise<void>;
  refresh: () => Promise<GoogleCalendarStatus | null>;
}

/// Shared Google Calendar connection state + actions, used by both the
/// Settings card and the connect banner so they stay in sync. `connect`
/// opens the consent URL (the OAuth callback lands on the backend) and
/// polls status until connected or timeout.
export function useGoogleCalendar(): UseGoogleCalendar {
  const [status, setStatus] = useState<GoogleCalendarStatus | null>(null);
  const [connecting, setConnecting] = useState(false);
  const [error, setError] = useState<string | null>(null);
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
    return () => {
      if (pollRef.current) window.clearInterval(pollRef.current);
    };
  }, [refresh]);

  const connect = useCallback(async (): Promise<void> => {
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

  const disconnect = useCallback(async (): Promise<void> => {
    setError(null);
    try {
      await disconnectGoogleCalendar();
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [refresh]);

  return { status, connecting, error, connect, disconnect, refresh };
}
