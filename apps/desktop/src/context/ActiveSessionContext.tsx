import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
} from "react";
import type { ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { getActiveSession, type ActiveSessionInfo } from "../lib/ipc";

export interface ActiveSessionState {
  active: ActiveSessionInfo | null;
  refresh: () => Promise<void>;
}

const ActiveSessionContext = createContext<ActiveSessionState | null>(null);

/** Tauri events that signal a live call ended, so the bar can clear even
 *  when the stop happens somewhere other than the LiveSession stop button
 *  (e.g. a dropped stream, or the call ending from the overlay). There is
 *  no reliable "session started" event emitted to the main window today —
 *  `run_live_recording` never emits one — so the start path instead calls
 *  `refresh()` directly after `startLiveSession` resolves (see Home.tsx). */
const STOP_EVENTS = ["session:complete", "session:stream_lost"] as const;

/** Backoff before re-attempting a failed `get_active_session`. Short enough
 *  that a live call's bar reappears well within a stop-worthy window. */
const REFRESH_RETRY_MS = 5_000;

/** App-root source of truth for "is a call live right now," independent
 *  of the current route. Session start/stop don't reliably reach here via
 *  Tauri events, so callers that mutate session state (Home.tsx after
 *  `startLiveSession`, LiveSession.tsx after `stopLiveSession`) should
 *  call `refresh()` explicitly in addition to the passive event listeners
 *  below. */
export function ActiveSessionProvider(props: {
  children: ReactNode;
}): JSX.Element {
  const [active, setActive] = useState<ActiveSessionInfo | null>(null);
  const mountedRef = useRef(true);
  const retryRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const refresh = useCallback(async (): Promise<void> => {
    try {
      const info = await getActiveSession();
      if (!mountedRef.current) return;
      // A successful answer IS authoritative, including `null`.
      setActive(info);
      if (retryRef.current) {
        clearTimeout(retryRef.current);
        retryRef.current = null;
      }
    } catch {
      // Deliberately do NOT clear: a failed lookup means "we don't know",
      // never "no call is running". Clearing here removes the SessionBar —
      // and with it the only way to stop a call that is still recording in
      // Rust, which is the worst failure mode this app has. Keep the last
      // known state and retry, because nothing else will: there is no
      // polling and no "session started" event to recover from.
      if (!mountedRef.current || retryRef.current) return;
      retryRef.current = setTimeout(() => {
        retryRef.current = null;
        void refresh();
      }, REFRESH_RETRY_MS);
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    void refresh();
    return () => {
      mountedRef.current = false;
      if (retryRef.current) clearTimeout(retryRef.current);
    };
  }, [refresh]);

  useEffect(() => {
    const unlistenPromises = STOP_EVENTS.map((event) =>
      listen(event, () => {
        void refresh();
      }),
    );
    return () => {
      unlistenPromises.forEach((p) => {
        void p.then((unlisten) => unlisten());
      });
    };
  }, [refresh]);

  return (
    <ActiveSessionContext.Provider value={{ active, refresh }}>
      {props.children}
    </ActiveSessionContext.Provider>
  );
}

export function useActiveSession(): ActiveSessionState {
  const ctx = useContext(ActiveSessionContext);
  if (!ctx) {
    throw new Error("useActiveSession must be used within ActiveSessionProvider");
  }
  return ctx;
}
