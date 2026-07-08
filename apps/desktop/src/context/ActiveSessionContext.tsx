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

  const refresh = useCallback(async (): Promise<void> => {
    try {
      const info = await getActiveSession();
      if (mountedRef.current) setActive(info);
    } catch {
      if (mountedRef.current) setActive(null);
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    void refresh();
    return () => {
      mountedRef.current = false;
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
