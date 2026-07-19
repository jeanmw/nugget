import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import Button from "@/components/Button";
import {
  listOrphanSessions,
  resumeLiveSession,
  closeOrphanSession,
  type OrphanSession,
} from "@/lib/ipc";
import { useActiveSession } from "@/context/ActiveSessionContext";

function formatStartedAt(iso: string): string {
  try {
    return new Date(iso).toLocaleString(undefined, {
      year: "numeric",
      month: "short",
      day: "numeric",
      hour: "numeric",
      minute: "2-digit",
    });
  } catch {
    return iso;
  }
}

/** Root-level, one-shot scan for sessions left `status = 'recording'` by a
 *  prior launch that never got to call `finish_session` — the app was
 *  killed (crash, force-quit, OS restart) mid-call. The in-memory session
 *  map is always empty right after launch, so `listOrphanSessions` on
 *  mount is really "what got orphaned last time." Renders nothing when
 *  the list comes back empty. */
export default function OrphanRecoveryPrompt(): JSX.Element | null {
  const navigate = useNavigate();
  const { refresh: refreshActiveSession } = useActiveSession();
  const [orphans, setOrphans] = useState<OrphanSession[] | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    listOrphanSessions()
      .then((rows) => {
        if (!cancelled) setOrphans(rows);
      })
      .catch((e) => {
        console.error("Failed to list orphan sessions:", e);
        if (!cancelled) setOrphans([]);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function handleResume(id: string): Promise<void> {
    if (busyId) return;
    setBusyId(id);
    setError(null);
    try {
      await resumeLiveSession(id, true);
      await refreshActiveSession();
      navigate(`/session/${id}?sid=${id}`);
      setOrphans((prev) => (prev ?? []).filter((o) => o.session_id !== id));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  }

  async function handleClose(id: string): Promise<void> {
    if (busyId) return;
    setBusyId(id);
    setError(null);
    try {
      await closeOrphanSession(id);
      setOrphans((prev) => (prev ?? []).filter((o) => o.session_id !== id));
    } catch (e) {
      // Leave the row in the list — close_orphan_session leaves the DB row
      // `recording` on failure, so it's still a valid orphan to retry.
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  }

  if (!orphans || orphans.length === 0) return null;

  return (
    <AnimatePresence>
      <motion.div
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        exit={{ opacity: 0 }}
        className="fixed inset-0 z-[70] flex items-center justify-center bg-black/60 p-4 backdrop-blur-sm"
      >
        <motion.div
          initial={{ opacity: 0, y: 12, scale: 0.97 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={{ opacity: 0, y: 8, scale: 0.97 }}
          transition={{ type: "spring", stiffness: 380, damping: 32 }}
          className="w-full max-w-md rounded-2xl border border-border-strong bg-surface-1 p-6 shadow-2xl shadow-black/40"
        >
          <div className="text-2xl leading-none">⚠️</div>
          <h2 className="mt-3 text-base font-semibold text-text-primary">
            {orphans.length === 1
              ? "Nugget didn't shut down cleanly last time"
              : `Nugget didn't shut down cleanly last time (${orphans.length} sessions)`}
          </h2>
          <p className="mt-1 text-xs text-text-muted">
            The call below was still recording when the app closed. Resume it
            to keep coaching on the same transcript, or close it out.
          </p>

          <ul className="mt-4 flex flex-col gap-2">
            {orphans.map((o) => (
              <li
                key={o.session_id}
                className="flex items-center justify-between gap-3 rounded-lg bg-surface-2 px-3 py-2"
              >
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm font-medium text-text-primary">
                    {o.title || "Untitled session"}
                  </div>
                  <div className="text-xs text-text-muted">
                    Started {formatStartedAt(o.started_at)}
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={busyId !== null}
                    onClick={() => void handleClose(o.session_id)}
                  >
                    {busyId === o.session_id ? "…" : "Close"}
                  </Button>
                  {/* Practice roleplays can't resume (the counterpart
                      engine can't respawn onto an existing session) —
                      close-out is the only disposition. */}
                  {!o.is_practice && (
                    <Button
                      variant="primary"
                      size="sm"
                      disabled={busyId !== null}
                      onClick={() => void handleResume(o.session_id)}
                    >
                      {busyId === o.session_id ? "Resuming…" : "Resume"}
                    </Button>
                  )}
                </div>
              </li>
            ))}
          </ul>

          {error && (
            <p className="mt-3 text-xs text-signal-critical">{error}</p>
          )}
        </motion.div>
      </motion.div>
    </AnimatePresence>
  );
}
