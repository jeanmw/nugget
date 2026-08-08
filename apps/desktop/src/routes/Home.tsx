import { useCallback, useEffect, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import {
  deleteSession,
  deletePlannedSession,
  duplicatePlan,
  getSession,
  getSettings,
  listPlannedSessions,
  listSessions,
  startRecordingFromPlan,
} from "@/lib/ipc";
import { startCallFromPicker } from "@/lib/startSession";
import type { PlannedSessionSummary, SessionSummary } from "@/lib/types";
import Button from "@/components/Button";
import ModeBadge from "@/components/ModeBadge";
import ModePickerModal from "@/components/ModePickerModal";
import type { PickerSelection } from "@/components/ModePickerModal";
import UpcomingSessionCard from "@/components/UpcomingSessionCard";
import { UpcomingCallsList } from "@/components/UpcomingCalls";
import { PermissionBanner } from "@/components/Permissions";
import { useUpcomingEvents } from "@/lib/useUpcomingEvents";
import { useActiveSession } from "@/context/ActiveSessionContext";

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
  const [searchParams] = useSearchParams();
  const upcoming = useUpcomingEvents();
  const { refresh: refreshActiveSession } = useActiveSession();
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [planned, setPlanned] = useState<PlannedSessionSummary[]>([]);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [starting, setStarting] = useState(false);
  const [startingPlanId, setStartingPlanId] = useState<string | null>(null);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [practiceEnabled, setPracticeEnabled] = useState(false);

  useEffect(() => {
    getSettings()
      .then((raw) => {
        const s = raw as { practice?: { enabled?: boolean } };
        setPracticeEnabled(Boolean(s.practice?.enabled));
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (searchParams.get("pick") === "1") {
      setPickerOpen(true);
      navigate("/", { replace: true });
    }
  }, [searchParams, navigate]);

  const loadSessions = useCallback(() => {
    listSessions()
      .then(setSessions)
      .catch(() => {});
    listPlannedSessions()
      .then(setPlanned)
      .catch(() => {});
  }, []);

  useEffect(() => {
    loadSessions();
  }, [loadSessions]);


  useEffect(() => {
    const onFocus = (): void => {
      loadSessions();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [loadSessions]);

  async function handleStartSession(selection: PickerSelection): Promise<void> {
    if (starting) return;
    setStarting(true);
    setPickerOpen(false);
    try {
      const sid = await startCallFromPicker(selection);
      void refreshActiveSession();
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`);
    } catch (e) {
      setStarting(false);
      console.error("Failed to start live session:", e);
    }
  }

  async function handleStartRecordingFromPlan(id: string): Promise<void> {
    if (startingPlanId) return;
    setStartingPlanId(id);
    try {
      const sid = await startRecordingFromPlan(id);
      void refreshActiveSession();
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`);
    } catch (e) {
      setStartingPlanId(null);
      console.error("Failed to start recording from plan:", e);
    }
  }

  async function handleDeletePlanned(id: string): Promise<void> {
    try {
      await deletePlannedSession(id);
      setPlanned((prev) => prev.filter((s) => s.id !== id));
    } catch (e) {
      console.error("Failed to delete planned session:", e);
    }
  }

  async function handleDuplicatePlanned(
    plan: PlannedSessionSummary,
  ): Promise<void> {
    try {
      await duplicatePlan(plan);
      loadSessions();
    } catch (e) {
      console.error("Failed to duplicate planned session:", e);
    }
  }

  // Reuse a finished call's setup as a fresh plan; it lands in Upcoming.
  async function handleDuplicateSession(id: string): Promise<void> {
    try {
      const detail = await getSession(id);
      await duplicatePlan(detail);
      loadSessions();
    } catch (e) {
      console.error("Failed to duplicate session:", e);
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

  const disabled = starting;

  return (
    <div className="flex flex-col items-center bg-surface-0 px-8 pt-16 pb-12">
      <div className="w-full max-w-md">
        <PermissionBanner />
      </div>
      <motion.div
        initial={{ opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.4, ease: [0.2, 0.8, 0.2, 1] }}
        className="flex w-full max-w-md flex-col items-center text-center"
      >
        <h1 className="font-serif text-4xl leading-tight text-text-primary">
          Ready when you are.
        </h1>
        <p className="mt-4 text-sm leading-relaxed text-text-muted">
          Start a session before your call. Nugget listens silently, coaches
          you in real time, and audits your methodology when you hang up.
        </p>

        <div className="mt-8 flex items-center gap-3">
          <Button
            size="lg"
            variant="primary"
            disabled={disabled}
            onClick={() => setPickerOpen(true)}
          >
            {starting ? "Starting…" : "Start session"}
          </Button>
          <Button
            size="lg"
            variant="outline-accent"
            disabled={disabled}
            onClick={() => navigate("/plan")}
          >
            Plan upcoming call
          </Button>
          {practiceEnabled && (
            <Button
              size="lg"
              variant="outline"
              disabled={disabled}
              onClick={() => navigate("/practice")}
            >
              Practice
            </Button>
          )}
        </div>
      </motion.div>

      {/* Upcoming: calendar meetings (time-anchored) + planned prep */}
      {(planned.length > 0 ||
        (upcoming.connected && upcoming.events.length > 0)) && (
        <div className="mt-10 w-full max-w-md">
          <div className="mb-3">
            <h2 className="text-xs uppercase tracking-[0.12em] text-text-faint">
              Upcoming
            </h2>
          </div>
          {upcoming.connected && upcoming.events.length > 0 && (
            <UpcomingCallsList
              events={upcoming.events}
              variant="preview"
              onSeeAll={() => navigate("/sessions")}
            />
          )}
          <div className="mt-3 space-y-2">
            <AnimatePresence>
              {planned.map((s) => (
                <motion.div
                  key={s.id}
                  layout
                  initial={{ opacity: 0, y: 4 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0, x: -40 }}
                  transition={{ duration: 0.2 }}
                >
                  <UpcomingSessionCard
                    session={s}
                    starting={startingPlanId === s.id}
                    onStartRecording={handleStartRecordingFromPlan}
                    onEdit={(id) => navigate(`/plan/${id}`)}
                    onDelete={handleDeletePlanned}
                    onDuplicate={() => void handleDuplicatePlanned(s)}
                  />
                </motion.div>
              ))}
            </AnimatePresence>
          </div>
        </div>
      )}

      {/* Session history */}
      <div className="mt-10 w-full max-w-md">
        {sessions.length === 0 && planned.length === 0 ? (
          <p className="py-8 text-center text-xs text-text-faint">
            No sessions yet
          </p>
        ) : sessions.length > 0 ? (
          <>
            <div className="mb-3 flex items-baseline justify-between">
              <h2 className="text-xs uppercase tracking-[0.12em] text-text-faint">
                Recent sessions
              </h2>
              <div className="flex items-center gap-3">
                {/* Only worth offering once there's something to see across —
                    a trends page on two calls is an empty room. */}
                {sessions.length >= 3 && (
                  <Link
                    to="/trends"
                    className="text-xs text-accent transition-opacity hover:opacity-80"
                  >
                    Across your calls →
                  </Link>
                )}
              <Link
                to="/sessions"
                className="text-xs text-text-faint transition-colors hover:text-text-muted"
              >
                {sessions.length > 5
                  ? `See all ${sessions.length} →`
                  : "Search + sort →"}
              </Link>
              </div>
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
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <span className="truncate text-sm text-text-primary">
                          {s.title}
                        </span>
                        <span className="flex items-center gap-1.5 text-xs text-text-faint">
                          <span>
                            {relativeTime(s.startedAt)}
                            {s.durationSec > 0 &&
                              ` \u00B7 ${formatDuration(s.durationSec)}`}
                          </span>
                          {/* s.mode is a wire-format string from the backend
                              (SessionSummary). ModeBadge accepts either
                              the discriminated union or the raw string. */}
                          <ModeBadge mode={s.mode} autoLabel={s.autoCoachLabel} size="sm" />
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
                      <div className="flex flex-shrink-0 items-center gap-1 opacity-0 transition-opacity group-hover:opacity-100">
                        <button
                          type="button"
                          className="rounded p-1 text-text-faint hover:bg-surface-2 hover:text-text-primary"
                          onClick={() => void handleDuplicateSession(s.id)}
                          title="Duplicate as a new plan"
                          aria-label="Duplicate session as a new plan"
                        >
                          <svg
                            xmlns="http://www.w3.org/2000/svg"
                            viewBox="0 0 16 16"
                            fill="currentColor"
                            className="h-3.5 w-3.5"
                          >
                            <path d="M4 2a2 2 0 0 0-2 2v7a1 1 0 1 0 2 0V4h7a1 1 0 1 0 0-2H4Z" />
                            <path d="M7 5a2 2 0 0 0-2 2v5a2 2 0 0 0 2 2h5a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2H7Z" />
                          </svg>
                        </button>
                        <button
                          type="button"
                          className="rounded p-1 text-text-faint hover:bg-surface-2 hover:text-signal-error"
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
                      </div>
                    )}
                  </motion.div>
                ))}
              </AnimatePresence>
            </div>
          </>
        ) : null}
      </div>

      <ModePickerModal
        open={pickerOpen}
        onSelect={(selection) => void handleStartSession(selection)}
        onCancel={() => setPickerOpen(false)}
        starting={starting}
      />
    </div>
  );
}
