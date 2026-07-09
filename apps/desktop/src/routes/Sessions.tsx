import { useCallback, useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { deleteSession, duplicatePlan, getSession, listSessions } from "@/lib/ipc";
import type { SessionSummary } from "@/lib/types";
import Button from "@/components/Button";
import ModeBadge from "@/components/ModeBadge";
import PageHeader from "@/components/PageHeader";
import UpcomingCalls from "@/components/UpcomingCalls";
import Breadcrumb from "@/components/Breadcrumb";

type SortMode =
  | "date_desc"
  | "date_asc"
  | "duration_desc"
  | "duration_asc"
  | "score_desc"
  | "score_asc"
  | "nudges_desc"
  | "nudges_asc"
  | "title_asc";

const SORT_OPTIONS: { id: SortMode; label: string }[] = [
  { id: "date_desc", label: "Newest first" },
  { id: "date_asc", label: "Oldest first" },
  { id: "score_desc", label: "Best discovery score" },
  { id: "score_asc", label: "Worst discovery score" },
  { id: "duration_desc", label: "Longest first" },
  { id: "duration_asc", label: "Shortest first" },
  { id: "nudges_desc", label: "Most nudges" },
  { id: "nudges_asc", label: "Fewest nudges" },
  { id: "title_asc", label: "Title A → Z" },
];

/** Tailwind class per score bucket — green up top, amber middle, red low. */
function scoreTone(score: number): string {
  if (score >= 70) return "bg-signal-ok/15 text-signal-ok";
  if (score >= 45) return "bg-signal-warn/15 text-signal-warn";
  return "bg-signal-critical/15 text-signal-critical";
}

function formatDuration(sec: number): string {
  if (sec <= 0) return "—";
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  if (h > 0) return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  return `${m}:${String(s).padStart(2, "0")}`;
}

function formatDate(iso: string): string {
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

export default function Sessions(): JSX.Element {
  const navigate = useNavigate();
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<SortMode>("date_desc");
  const [sortMenuOpen, setSortMenuOpen] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);

  const sortLabel =
    SORT_OPTIONS.find((o) => o.id === sort)?.label ?? "Sort";

  const loadSessions = useCallback(() => {
    listSessions()
      .then((s) => {
        setSessions(s);
        setLoaded(true);
      })
      .catch(() => setLoaded(true));
  }, []);

  useEffect(() => {
    loadSessions();
  }, [loadSessions]);

  useEffect(() => {
    const onFocus = (): void => loadSessions();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [loadSessions]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const base = q
      ? sessions.filter((s) => s.title.toLowerCase().includes(q))
      : sessions;

    // Score sorts: sessions without an audit (compositeScore === null) get
    // sent to the bottom regardless of direction — they're not comparable.
    const byScore = (dir: 1 | -1) => (a: SessionSummary, b: SessionSummary) => {
      const av = a.compositeScore;
      const bv = b.compositeScore;
      if (av === null && bv === null) return 0;
      if (av === null) return 1;
      if (bv === null) return -1;
      return (bv - av) * dir;
    };

    const sorted = [...base];
    switch (sort) {
      case "date_desc":
        sorted.sort((a, b) => b.startedAt.localeCompare(a.startedAt));
        break;
      case "date_asc":
        sorted.sort((a, b) => a.startedAt.localeCompare(b.startedAt));
        break;
      case "score_desc":
        sorted.sort(byScore(1));
        break;
      case "score_asc":
        sorted.sort(byScore(-1));
        break;
      case "duration_desc":
        sorted.sort((a, b) => b.durationSec - a.durationSec);
        break;
      case "duration_asc":
        sorted.sort((a, b) => a.durationSec - b.durationSec);
        break;
      case "nudges_desc":
        sorted.sort((a, b) => b.nudgeCount - a.nudgeCount);
        break;
      case "nudges_asc":
        sorted.sort((a, b) => a.nudgeCount - b.nudgeCount);
        break;
      case "title_asc":
        sorted.sort((a, b) =>
          a.title.localeCompare(b.title, undefined, { sensitivity: "base" }),
        );
        break;
    }
    return sorted;
  }, [sessions, query, sort]);

  /** Aggregate insights computed client-side from the loaded session
   *  set — no extra round-trip. Two tiles at the top of the view:
   *  total/this-month and the strongest recent audited call. */
  const insights = useMemo(() => {
    if (sessions.length === 0) return null;
    const monthStart = new Date();
    monthStart.setDate(1);
    monthStart.setHours(0, 0, 0, 0);
    const monthStartIso = monthStart.toISOString();
    const thisMonth = sessions.filter((s) => s.startedAt >= monthStartIso).length;

    // Best recent call = highest composite within the last 30 days.
    // Sessions without an audit are excluded — they don't have a score yet.
    const thirtyAgo = new Date();
    thirtyAgo.setDate(thirtyAgo.getDate() - 30);
    const thirtyAgoIso = thirtyAgo.toISOString();
    const scoredRecent = sessions.filter(
      (s): s is SessionSummary & { compositeScore: number } =>
        s.compositeScore !== null && s.startedAt >= thirtyAgoIso,
    );
    const best = [...scoredRecent].sort(
      (a, b) => b.compositeScore - a.compositeScore,
    )[0];

    return {
      total: sessions.length,
      thisMonth,
      best: best
        ? { id: best.id, title: best.title, score: best.compositeScore }
        : null,
    };
  }, [sessions]);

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

  // Reuse a finished call's setup as a fresh plan. The new planned session
  // lands in Home's upcoming list, so navigate there to show the result.
  async function handleDuplicate(id: string): Promise<void> {
    try {
      const detail = await getSession(id);
      await duplicatePlan(detail);
      navigate("/");
    } catch (e) {
      console.error("Failed to duplicate session:", e);
    }
  }

  return (
    <>
      <PageHeader
        title="Calls"
        subtitle={loaded ? `${sessions.length} total` : "loading…"}
        leading={<Breadcrumb items={[{ label: "Home", to: "/" }, { label: "Calls" }]} />}
      />
      <div className="bg-surface-0 px-8 py-8">
        <div className="mx-auto max-w-3xl">

        {/* Insights strip — two tiles, one line each. Hidden when
            there are no sessions. Each tile falls back to a short hint
            when its data point isn't available yet. */}
        {insights && (
          <div className="mt-6 grid grid-cols-1 gap-2 sm:grid-cols-2">
            <div className="rounded-lg border border-border-subtle bg-surface-1 px-4 py-3">
              <div className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                Sessions
              </div>
              <div className="mt-1 text-sm text-text-primary">
                {insights.total} total
                <span className="text-text-faint">
                  {" · "}
                  {insights.thisMonth} this month
                </span>
              </div>
            </div>
            <div className="rounded-lg border border-border-subtle bg-surface-1 px-4 py-3">
              <div className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                Best recent call
              </div>
              <div className="mt-1 text-sm text-text-primary">
                {insights.best ? (
                  <button
                    type="button"
                    onClick={() =>
                      navigate(`/audit/${insights.best!.id}`)
                    }
                    className="truncate text-left transition-colors hover:text-accent"
                    title={insights.best.title}
                  >
                    {insights.best.title}
                    <span className="ml-1 text-text-faint">
                      ({Math.round(insights.best.score)})
                    </span>
                  </button>
                ) : (
                  <span className="text-text-faint">
                    No audited call yet
                  </span>
                )}
              </div>
            </div>
          </div>
        )}

        {/* Calendar "Upcoming" — next 24h of meetings, above the history. */}
        <UpcomingCalls />

        <div className="mt-6 flex flex-col gap-3 sm:flex-row sm:items-center">
          <div className="relative flex-1">
            <svg
              xmlns="http://www.w3.org/2000/svg"
              viewBox="0 0 16 16"
              fill="currentColor"
              className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-text-faint"
            >
              <path
                fillRule="evenodd"
                d="M11 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0Zm-.54 4.52a5.5 5.5 0 1 1 1.06-1.06l3.26 3.26a.75.75 0 1 1-1.06 1.06l-3.26-3.26Z"
                clipRule="evenodd"
              />
            </svg>
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search by title…"
              className="h-10 w-full rounded-lg border border-border-subtle bg-surface-1 pl-9 pr-3 text-sm text-text-primary placeholder:text-text-faint focus:border-accent/50 focus:outline-none focus:ring-1 focus:ring-accent/40"
            />
          </div>
          {/* Themed dropdown — the native <select> renders in the OS
              light palette on macOS and Win-blue on Windows, which
              breaks the dark theme. Custom popover matches the app. */}
          <div className="relative">
            <button
              type="button"
              onClick={() => setSortMenuOpen((v) => !v)}
              aria-haspopup="listbox"
              aria-expanded={sortMenuOpen}
              aria-label="Sort sessions"
              className="flex h-10 min-w-[180px] cursor-pointer items-center justify-between gap-2 rounded-lg border border-border-subtle bg-surface-1 px-3 text-sm text-text-primary transition-colors hover:bg-surface-2"
            >
              <span>{sortLabel}</span>
              <svg
                width="10"
                height="10"
                viewBox="0 0 10 10"
                fill="none"
                className={`transition-transform ${
                  sortMenuOpen ? "rotate-180" : ""
                }`}
              >
                <path
                  d="M2 4l3 3 3-3"
                  stroke="currentColor"
                  strokeWidth="1.5"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
            </button>
            {sortMenuOpen && (
              <>
                <div
                  className="fixed inset-0 z-40"
                  onClick={() => setSortMenuOpen(false)}
                />
                <div
                  role="listbox"
                  className="absolute right-0 top-full z-50 mt-1 min-w-[200px] overflow-hidden rounded-lg border border-border-subtle bg-surface-1 py-1 shadow-xl shadow-black/40"
                >
                  {SORT_OPTIONS.map((opt) => {
                    const active = opt.id === sort;
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        role="option"
                        aria-selected={active}
                        onClick={() => {
                          setSort(opt.id);
                          setSortMenuOpen(false);
                        }}
                        className={`flex w-full items-center justify-between px-4 py-2 text-left text-xs transition-colors hover:bg-surface-2 ${
                          active
                            ? "text-text-primary"
                            : "text-text-muted"
                        }`}
                      >
                        <span>{opt.label}</span>
                        {active && (
                          <svg
                            width="12"
                            height="12"
                            viewBox="0 0 12 12"
                            fill="none"
                            className="text-accent"
                          >
                            <path
                              d="M2.5 6l2.5 2.5L9.5 3.5"
                              stroke="currentColor"
                              strokeWidth="1.8"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                            />
                          </svg>
                        )}
                      </button>
                    );
                  })}
                </div>
              </>
            )}
          </div>
        </div>

        <div className="mt-6">
          {!loaded ? (
            <p className="py-12 text-center text-sm text-text-faint">Loading…</p>
          ) : sessions.length === 0 ? (
            <div className="flex flex-col items-center gap-3 py-16 text-center">
              <p className="text-sm text-text-faint">No sessions yet.</p>
              <Button size="sm" variant="primary" onClick={() => navigate("/")}>
                Start a session
              </Button>
            </div>
          ) : filtered.length === 0 ? (
            <p className="py-12 text-center text-sm text-text-faint">
              No sessions match &ldquo;{query}&rdquo;.
            </p>
          ) : (
            <div className="overflow-hidden rounded-lg border border-border-subtle">
              <AnimatePresence initial={false}>
                {filtered.map((s, i) => (
                  <motion.div
                    key={s.id}
                    layout
                    initial={{ opacity: 0, y: 4 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={{ opacity: 0, x: -40 }}
                    transition={{ duration: 0.18 }}
                    className={`group flex items-center gap-3 px-4 py-3 transition-colors hover:bg-surface-1 ${
                      i > 0 ? "border-t border-border-subtle" : ""
                    }`}
                  >
                    <button
                      type="button"
                      className="flex min-w-0 flex-1 items-center gap-4 text-left"
                      onClick={() => navigate(`/session/${s.id}`)}
                    >
                      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                        <div className="flex items-center gap-2">
                          <span className="truncate text-sm text-text-primary">
                            {s.title}
                          </span>
                          <ModeBadge mode={s.mode} autoLabel={s.autoCoachLabel} size="sm" />
                        </div>
                        <span className="text-xs text-text-faint">
                          {formatDate(s.startedAt)} ·{" "}
                          {formatDuration(s.durationSec)}
                        </span>
                      </div>
                    </button>
                    {s.compositeScore !== null && (
                      <span
                        className={`flex-shrink-0 rounded-full px-2 py-0.5 text-[10px] font-medium ${scoreTone(
                          s.compositeScore,
                        )}`}
                        title="Nugget score (0–100, higher is better)"
                      >
                        {Math.round(s.compositeScore)}
                      </span>
                    )}
                    {s.nudgeCount > 0 && (
                      <span
                        className="flex-shrink-0 rounded-full bg-signal-warn/15 px-2 py-0.5 text-[10px] font-medium text-signal-warn"
                        title={`${s.nudgeCount} nudge${
                          s.nudgeCount !== 1 ? "s" : ""
                        }`}
                      >
                        {s.nudgeCount}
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
                          onClick={() => void handleDuplicate(s.id)}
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
                          aria-label="Delete session"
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
          )}
        </div>
      </div>
      </div>
    </>
  );
}
