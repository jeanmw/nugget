import { useCallback, useEffect, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import {
  deleteSession,
  getApiKeyStatus,
  getSettings,
  listSessions,
  startLiveSession,
} from "@/lib/ipc";
import type { SessionSummary } from "@/lib/types";
import Button from "@/components/Button";
import PreCallDialog, {
  type PreCallResult,
} from "@/components/PreCallDialog";

function defaultSessionTitle(): string {
  try {
    return new Intl.DateTimeFormat(undefined, {
      month: "short",
      day: "numeric",
      year: "numeric",
      hour: "numeric",
      minute: "2-digit",
    }).format(new Date());
  } catch {
    return new Date().toLocaleString();
  }
}

function formatDuration(sec: number): string {
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

function relativeTime(iso: string): string {
  const diff = Date.now() - new Date(iso).getTime();
  const seconds = Math.floor(diff / 1000);
  if (seconds < 60) return "just now";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days}d ago`;
  return new Date(iso).toLocaleDateString();
}

export default function Home(): JSX.Element {
  const navigate = useNavigate();
  const [missingKeys, setMissingKeys] = useState<string[]>([]);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);

  const loadSessions = useCallback(() => {
    listSessions()
      .then(setSessions)
      .catch(() => {});
  }, []);

  useEffect(() => {
    getApiKeyStatus()
      .then((status) => {
        const missing: string[] = [];
        if (!status.deepgram.set) missing.push("Deepgram");
        if (!status.anthropic.set) missing.push("Anthropic");
        setMissingKeys(missing);
      })
      .catch(() => {});

    loadSessions();
  }, [loadSessions]);

  // Refresh session list when window regains focus (returning from a session)
  useEffect(() => {
    const onFocus = (): void => {
      loadSessions();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [loadSessions]);

  const [starting, setStarting] = useState(false);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [founderContextIsSet, setFounderContextIsSet] = useState(false);

  // Hydrate the founder-context presence so the dialog knows whether
  // the Auto-suggest button should be enabled. Cheap one-shot read.
  useEffect(() => {
    getSettings()
      .then((raw) => {
        const ctx = (
          raw as { founder?: { what_youre_working_on?: string | null } }
        ).founder?.what_youre_working_on;
        setFounderContextIsSet(Boolean(ctx && ctx.trim().length > 0));
      })
      .catch(() => {});
  }, []);

  function handleOpenDialog(): void {
    setDialogOpen(true);
  }

  async function handleDialogStart(result: PreCallResult): Promise<void> {
    setDialogOpen(false);
    setStarting(true);
    try {
      const sid = await startLiveSession({
        title: result.title,
        callPlan: result.callPlan.length > 0 ? result.callPlan : undefined,
        plannedDurationSec: result.plannedDurationSec ?? undefined,
      });
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`);
    } catch (e) {
      setStarting(false);
      console.error("Failed to start live session:", e);
    }
  }

  async function handleDelete(id: string): Promise<void> {
    try {
      await deleteSession(id);
      setSessions((prev) => prev.filter((s) => s.id !== id));
    } catch (e) {
      console.error("Failed to delete session:", e);
    } finally {
      setConfirmDelete(null);
    }
  }

  return (
    <div className="flex min-h-screen flex-col items-center bg-surface-0 px-8 pt-16">
      <motion.div
        initial={{ opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.4, ease: [0.2, 0.8, 0.2, 1] }}
        className="flex w-full max-w-md flex-col items-center text-center"
      >
        <div className="mb-8 flex items-center gap-2 text-text-faint">
          <span className="h-1.5 w-1.5 rounded-full bg-accent" />
          <span className="text-[10px] uppercase tracking-[0.24em]">
            Discovery
          </span>
        </div>
        <h1 className="font-serif text-4xl leading-tight text-text-primary">
          Ready when you are.
        </h1>
        <p className="mt-4 text-sm leading-relaxed text-text-muted">
          Start a session before your call. Discovery listens silently, coaches
          you on discovery best practices in real time, and produces a
          Methodology Audit when you hang up.
        </p>

        {missingKeys.length > 0 && (
          <Link
            to="/settings"
            className="mt-8 flex items-center gap-3 rounded-lg border border-signal-warn/30 bg-signal-warn/10 px-5 py-3 text-sm text-signal-warn transition-colors hover:bg-signal-warn/20"
          >
            <span className="text-lg">&#x26A0;</span>
            <span>
              {missingKeys.join(" and ")} API{" "}
              {missingKeys.length === 1 ? "key" : "keys"} not set.{" "}
              <span className="underline">Add in Settings</span>
            </span>
          </Link>
        )}

        <div className="mt-8 flex items-center gap-3">
          <Button
            size="lg"
            variant="primary"
            disabled={missingKeys.length > 0 || starting}
            onClick={handleOpenDialog}
          >
            {starting ? "Starting..." : "Start session"}
          </Button>
        </div>
        {missingKeys.length > 0 && (
          <p className="mt-2 text-xs text-text-faint">
            Add API keys above to enable sessions
          </p>
        )}

        <div className="mt-10 flex items-center gap-6">
          <Link
            to="/settings"
            className="text-xs uppercase tracking-[0.12em] text-text-faint hover:text-text-muted"
          >
            Settings
          </Link>
          <Link
            to="/sessions"
            className="text-xs uppercase tracking-[0.12em] text-text-faint hover:text-text-muted"
          >
            All sessions
          </Link>
        </div>
      </motion.div>

      {/* Session history */}
      <div className="mt-12 w-full max-w-md">
        {sessions.length === 0 ? (
          <p className="py-8 text-center text-xs text-text-faint">
            No sessions yet
          </p>
        ) : (
          <>
            <div className="mb-3 flex items-baseline justify-between">
              <h2 className="text-xs uppercase tracking-[0.12em] text-text-faint">
                Recent sessions
              </h2>
              <Link
                to="/sessions"
                className="text-xs text-text-faint transition-colors hover:text-text-muted"
              >
                {sessions.length > 5
                  ? `See all ${sessions.length} →`
                  : "Search + sort →"}
              </Link>
            </div>
            <div className="space-y-1">
              <AnimatePresence>
                {sessions.slice(0, 5).map((s) => (
                  <motion.div
                    key={s.id}
                    layout
                    initial={{ opacity: 0, y: 4 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={{ opacity: 0, x: -40 }}
                    transition={{ duration: 0.2 }}
                    className="group flex items-center gap-3 rounded-lg px-4 py-3 transition-colors hover:bg-surface-1"
                  >
                    <button
                      type="button"
                      className="flex min-w-0 flex-1 items-center gap-3 text-left"
                      onClick={() => navigate(`/session/${s.id}`)}
                    >
                      <div className="flex flex-col gap-0.5">
                        <span className="truncate text-sm text-text-primary">
                          {s.title}
                        </span>
                        <span className="text-xs text-text-faint">
                          {relativeTime(s.startedAt)}
                          {s.durationSec > 0 &&
                            ` \u00B7 ${formatDuration(s.durationSec)}`}
                        </span>
                      </div>
                    </button>
                    {s.nudgeCount > 0 && (
                      <span className="flex-shrink-0 rounded-full bg-signal-warn/15 px-2 py-0.5 text-[10px] font-medium text-signal-warn">
                        {s.nudgeCount} nudge{s.nudgeCount !== 1 ? "s" : ""}
                      </span>
                    )}
                    {confirmDelete === s.id ? (
                      <div className="flex flex-shrink-0 items-center gap-1">
                        <button
                          type="button"
                          className="rounded px-2 py-1 text-[10px] font-medium text-signal-error hover:bg-signal-error/10"
                          onClick={() => handleDelete(s.id)}
                        >
                          Confirm
                        </button>
                        <button
                          type="button"
                          className="rounded px-2 py-1 text-[10px] text-text-faint hover:bg-surface-2"
                          onClick={() => setConfirmDelete(null)}
                        >
                          Cancel
                        </button>
                      </div>
                    ) : (
                      <button
                        type="button"
                        className="flex-shrink-0 rounded p-1 text-text-faint opacity-0 transition-opacity hover:bg-surface-2 hover:text-signal-error group-hover:opacity-100"
                        onClick={() => setConfirmDelete(s.id)}
                        title="Delete session"
                      >
                        <svg
                          xmlns="http://www.w3.org/2000/svg"
                          viewBox="0 0 16 16"
                          fill="currentColor"
                          className="h-3.5 w-3.5"
                        >
                          <path
                            fillRule="evenodd"
                            d="M5 3.25V4H2.75a.75.75 0 0 0 0 1.5h.3l.815 8.15A1.5 1.5 0 0 0 5.357 15h5.285a1.5 1.5 0 0 0 1.493-1.35l.815-8.15h.3a.75.75 0 0 0 0-1.5H11v-.75A2.25 2.25 0 0 0 8.75 1h-1.5A2.25 2.25 0 0 0 5 3.25Zm2.25-.75a.75.75 0 0 0-.75.75V4h3v-.75a.75.75 0 0 0-.75-.75h-1.5ZM6.05 6a.75.75 0 0 1 .787.713l.275 5.5a.75.75 0 0 1-1.498.075l-.275-5.5A.75.75 0 0 1 6.05 6Zm3.9 0a.75.75 0 0 1 .712.787l-.275 5.5a.75.75 0 0 1-1.498-.075l.275-5.5A.75.75 0 0 1 9.95 6Z"
                            clipRule="evenodd"
                          />
                        </svg>
                      </button>
                    )}
                  </motion.div>
                ))}
              </AnimatePresence>
            </div>
          </>
        )}
      </div>

      <PreCallDialog
        open={dialogOpen}
        defaultTitle={defaultSessionTitle()}
        founderContextIsSet={founderContextIsSet}
        onStart={handleDialogStart}
        onCancel={() => setDialogOpen(false)}
      />
    </div>
  );
}
