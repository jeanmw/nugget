import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { motion } from "framer-motion";
import { listSessions } from "@/lib/ipc";
import type { SessionSummary } from "@/lib/types";
import { formatDate, formatDuration, scoreTone } from "@/lib/format";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";

export default function Reports(): JSX.Element {
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    listSessions()
      .then((list) => {
        setSessions(list);
        setLoaded(true);
      })
      .catch((e) => {
        console.error("listSessions failed", e);
        setLoaded(true);
      });
  }, []);

  // A "report" is a completed call that has an audit. compositeScore
  // is non-null exactly when an audit exists for the session.
  const audits = sessions.filter((s) => s.compositeScore !== null);

  return (
    <>
      <PageHeader
        title="Reports"
        subtitle={
          loaded
            ? `${audits.length} coaching ${audits.length === 1 ? "report" : "reports"}`
            : "loading…"
        }
        leading={<Breadcrumb items={[{ label: "Home", to: "/" }, { label: "Reports" }]} />}
      />
      <div className="bg-surface-0 px-8 py-8">
        <div className="mx-auto max-w-3xl">
          {!loaded ? (
            <p className="py-12 text-center text-sm text-text-faint">Loading…</p>
          ) : audits.length === 0 ? (
            <div className="rounded-lg border border-dashed border-border-subtle bg-surface-1 px-8 py-16 text-center">
              <h2 className="font-display text-xl font-bold text-text-primary">
                No coaching reports yet
              </h2>
              <p className="mx-auto mt-3 max-w-md text-sm leading-relaxed text-text-muted">
                Once you finish a call, Nugget runs a methodology audit. Your
                reports will collect here.
              </p>
            </div>
          ) : (
            <ul className="overflow-hidden rounded-lg border border-border-subtle">
              {audits.map((s, i) => (
                <motion.li
                  key={s.id}
                  initial={{ opacity: 0, y: 4 }}
                  animate={{ opacity: 1, y: 0 }}
                  transition={{ duration: 0.18, delay: i * 0.02 }}
                  className={`group ${i > 0 ? "border-t border-border-subtle" : ""}`}
                >
                  <Link
                    to={`/audit/${s.id}`}
                    className="flex items-center gap-4 px-5 py-4 transition-colors hover:bg-surface-1"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-sm font-medium text-text-primary">
                        {s.title}
                      </div>
                      <div className="mt-0.5 text-xs text-text-faint">
                        {formatDate(s.startedAt)}
                        {s.durationSec > 0 && (
                          <> · {formatDuration(s.durationSec)}</>
                        )}
                        {s.topFlag && (
                          <>
                            {" · "}
                            <span className="text-text-muted">
                              top flag:&nbsp;{s.topFlag}
                            </span>
                          </>
                        )}
                      </div>
                    </div>
                    {s.compositeScore !== null && (
                      <span
                        className={`flex-shrink-0 rounded-full px-2.5 py-1 text-xs font-semibold ${scoreTone(
                          s.compositeScore,
                        )}`}
                        title="Discovery score (0–100, higher is better)"
                      >
                        {Math.round(s.compositeScore)}
                      </span>
                    )}
                    {s.criticalFlagCount > 0 && (
                      <span
                        className="flex-shrink-0 rounded-full bg-signal-warn/15 px-2 py-0.5 text-[10px] font-medium text-signal-warn"
                        title={`${s.criticalFlagCount} critical flag${s.criticalFlagCount !== 1 ? "s" : ""}`}
                      >
                        {s.criticalFlagCount} flag
                        {s.criticalFlagCount !== 1 ? "s" : ""}
                      </span>
                    )}
                    <span
                      className="flex-shrink-0 text-text-faint transition-colors group-hover:text-text-muted"
                      aria-hidden="true"
                    >
                      →
                    </span>
                  </Link>
                </motion.li>
              ))}
            </ul>
          )}
        </div>
      </div>
    </>
  );
}
