import { useEffect, useState } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getAudit, getSession, regenerateAudit } from "@/lib/ipc";
import ScoreChip from "@/components/ScoreChip";
import QuoteBlock from "@/components/QuoteBlock";
import Button from "@/components/Button";
import type { Audit as AuditType } from "@/lib/types";

type LoadState = "loading" | "ready" | "generating" | "no_transcript" | "error";

interface CoachingReportProps {
  sessionId: string;
  /** Called once on mount with the loaded session title (for parents that
   *  surface it in their own headers). Optional. */
  onSessionTitleLoaded?: (title: string | null) => void;
  /** Called whenever the audit transitions to ready (or null if absent),
   *  so a parent can drive ExportMenu's `hasAudit` flag. Optional. */
  onAuditReady?: (audit: AuditType | null) => void;
}

/**
 * Renders the full Methodology Audit ("Coaching report") for a given
 * session: scorecard, narrative highlights, missed follow-ups, plan
 * coverage, recommended next questions. Mounted by both the standalone
 * /audit/:id route and (in Phase B.1) the Coaching report tab on the
 * call review surface, so the rendering stays in one place.
 */
export default function CoachingReport({
  sessionId,
  onSessionTitleLoaded,
  onAuditReady,
}: CoachingReportProps): JSX.Element {
  const [audit, setAudit] = useState<AuditType | null>(null);
  const [loadState, setLoadState] = useState<LoadState>("loading");

  useEffect(() => {
    if (!sessionId) return;

    getAudit(sessionId)
      .then((data) => {
        setAudit(data);
        setLoadState("ready");
        onAuditReady?.(data);
      })
      .catch(() => {
        getSession(sessionId)
          .then((session) => {
            const hasTranscript = session.utterances.some((u) => u.isFinal);
            setLoadState(hasTranscript ? "generating" : "no_transcript");
          })
          .catch(() => setLoadState("generating"));
      });

    if (onSessionTitleLoaded) {
      getSession(sessionId)
        .then((data) => onSessionTitleLoaded(data.title || null))
        .catch(() => onSessionTitleLoaded(null));
    }
  }, [sessionId, onSessionTitleLoaded, onAuditReady]);

  useEffect(() => {
    if (loadState === "ready" || loadState === "no_transcript") return;

    const unlisteners: UnlistenFn[] = [];

    listen<{ session_id: string; audit: AuditType }>(
      "session:audit_ready",
      (event) => {
        if (event.payload.session_id === sessionId) {
          setAudit(event.payload.audit);
          setLoadState("ready");
          onAuditReady?.(event.payload.audit);
        }
      },
    ).then((u) => unlisteners.push(u));

    listen<{ session_id: string; reason: string }>(
      "session:audit_skipped",
      (event) => {
        if (event.payload.session_id === sessionId) {
          setLoadState("no_transcript");
        }
      },
    ).then((u) => unlisteners.push(u));

    listen<{ session_id: string; reason: string }>(
      "session:audit_failed",
      (event) => {
        if (event.payload.session_id === sessionId) {
          setLoadState("error");
        }
      },
    ).then((u) => unlisteners.push(u));

    const interval = setInterval(() => {
      getAudit(sessionId)
        .then((data) => {
          setAudit(data);
          setLoadState("ready");
          onAuditReady?.(data);
          clearInterval(interval);
        })
        .catch(() => {});
    }, 3000);

    return () => {
      unlisteners.forEach((u) => u());
      clearInterval(interval);
    };
  }, [sessionId, loadState, onAuditReady]);

  if (loadState === "loading") {
    return (
      <div className="flex flex-col items-center justify-center px-8 py-24">
        <p className="text-sm text-text-faint">Loading audit...</p>
      </div>
    );
  }

  if (loadState === "generating") {
    return (
      <div className="flex flex-col items-center justify-center px-8 py-24">
        <div className="max-w-md text-center">
          <div className="mx-auto mb-6 h-8 w-8 animate-spin rounded-full border-2 border-accent border-t-transparent" />
          <h2 className="text-lg font-medium text-text-primary">
            Generating Methodology Audit
          </h2>
          <p className="mt-2 text-sm text-text-muted">
            Claude is analyzing the full transcript. This typically takes
            10–20 seconds.
          </p>
        </div>
      </div>
    );
  }

  if (loadState === "no_transcript") {
    return (
      <div className="flex flex-col items-center justify-center px-8 py-24">
        <div className="max-w-md text-center">
          <h2 className="text-lg font-medium text-text-primary">
            No transcript captured — nothing to summarize.
          </h2>
        </div>
      </div>
    );
  }

  if (loadState === "error" || !audit) {
    return (
      <div className="flex flex-col items-center justify-center px-8 py-24">
        <div className="max-w-md text-center">
          <h2 className="text-lg font-medium text-text-primary">
            Couldn&rsquo;t load coaching report
          </h2>
          <p className="mt-2 text-sm text-text-muted">
            The audit may have failed or the data is incomplete.
          </p>
          <div className="mt-6 flex items-center justify-center gap-3">
            <Button
              size="sm"
              variant="primary"
              onClick={() => {
                setLoadState("loading");
                regenerateAudit(sessionId)
                  .then((data) => {
                    setAudit(data);
                    setLoadState("ready");
                    onAuditReady?.(data);
                  })
                  .catch(() => setLoadState("error"));
              }}
            >
              Retry
            </Button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <article className="mx-auto max-w-3xl px-10 pb-24 pt-10">
      <div className="text-[10px] uppercase tracking-[0.24em] text-text-faint">
        {new Date(audit.createdAt).toLocaleDateString("en-US", {
          year: "numeric",
          month: "long",
          day: "numeric",
        })}
      </div>
      <h1 className="mt-6 font-serif text-5xl leading-[1.05] tracking-tightest text-text-primary">
        {audit.headline}
      </h1>
      <p className="mt-8 max-w-2xl text-lg leading-relaxed text-text-muted">
        {audit.summary}
      </p>

      <section className="mt-16">
        <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
          Scorecard
        </div>
        <div className="grid grid-cols-2 gap-3 md:grid-cols-3">
          <ScoreChip
            label="Specificity"
            value={audit.scorecard.specificityScore}
            format="percent"
            tone="good"
            hint="Share of answers grounded in real past events."
          />
          <ScoreChip
            label="Past Evidence"
            value={audit.scorecard.pastEvidenceScore}
            format="percent"
            tone="warn"
            hint="Answers about things that actually happened."
          />
          <ScoreChip
            label="Founder Talk"
            value={audit.scorecard.founderTalkRatio}
            format="percent"
            tone="good"
            hint="Lower is usually better. Target: under 40%."
          />
          <ScoreChip
            label="Leading Qs"
            value={audit.scorecard.leadingQuestionRate}
            format="percent"
            tone="warn"
            hint="Questions that imply the answer you want."
          />
          <ScoreChip
            label="Hypothetical Accept"
            value={audit.scorecard.hypotheticalAcceptanceRate}
            format="percent"
            tone="critical"
            hint="Future-tense promises treated as evidence."
          />
        </div>
      </section>

      <section className="mt-20 flex flex-col gap-14">
        {audit.highlights.map((h, i) => (
          <QuoteBlock
            key={i}
            quote={h.quote}
            attribution={h.headline}
            commentary={h.commentary}
            kind={h.kind}
          />
        ))}
      </section>

      <section className="mt-20">
        <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
          Follow-ups you skipped
        </div>
        <ol className="flex flex-col gap-8">
          {audit.missedFollowups.map((f, i) => (
            <li
              key={i}
              className="grid grid-cols-[32px_1fr] gap-4 border-t border-border-subtle pt-6"
            >
              <span className="font-serif text-2xl text-text-faint">
                {String(i + 1).padStart(2, "0")}
              </span>
              <div>
                <div className="font-serif text-xl leading-snug text-text-primary">
                  {f.prompt}
                </div>
                <p className="mt-2 text-sm leading-relaxed text-text-muted">
                  {f.rationale}
                </p>
              </div>
            </li>
          ))}
        </ol>
      </section>

      {audit.planCoverage && audit.planCoverage.length > 0 && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Plan coverage
          </div>
          <p className="mb-4 text-sm text-text-muted">
            Factual readout of which questions from your pre-call plan got a
            real answer. Not scored — treat as a memo, not a grade.
          </p>
          <ul className="flex flex-col gap-5 border-t border-border-subtle pt-6">
            {audit.planCoverage.map((entry, i) => {
              const tone =
                entry.covered === "yes"
                  ? "text-accent"
                  : entry.covered === "partial"
                    ? "text-text-muted"
                    : "text-signal-warn";
              const glyph =
                entry.covered === "yes"
                  ? "✓"
                  : entry.covered === "partial"
                    ? "≈"
                    : "✗";
              const showBetter =
                entry.covered !== "yes" &&
                entry.betterVersion &&
                entry.betterVersion.trim().length > 0;
              return (
                <li key={i} className="flex items-start gap-3">
                  <span className={`mt-0.5 text-base leading-none ${tone}`}>
                    {glyph}
                  </span>
                  <div className="flex-1 min-w-0">
                    <div className="text-sm text-text-primary">
                      {entry.question}
                    </div>
                    {entry.note && (
                      <p className="mt-1 text-xs text-text-faint">{entry.note}</p>
                    )}
                    {showBetter && (
                      <div className="mt-2 rounded-md border border-accent/20 bg-accent/5 px-3 py-2">
                        <div className="text-[10px] uppercase tracking-[0.12em] text-accent">
                          Try instead
                        </div>
                        <p className="mt-1 font-serif text-sm italic leading-snug text-text-primary">
                          &ldquo;{entry.betterVersion}&rdquo;
                        </p>
                      </div>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      )}

      <section className="mt-20">
        <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
          Ask next time
        </div>
        <ul className="flex flex-col gap-4 border-t border-border-subtle pt-6">
          {audit.recommendedNextQuestions.map((q, i) => (
            <li
              key={i}
              className="font-serif text-xl leading-snug text-text-primary"
            >
              &ldquo;{q}&rdquo;
            </li>
          ))}
        </ul>
      </section>
    </article>
  );
}
