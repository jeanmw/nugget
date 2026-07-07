import QuoteBlock from "@/components/QuoteBlock";
import ReclassifyBanner from "@/components/ReclassifyBanner";
import ScoreChip from "@/components/ScoreChip";
import SummaryBullets from "@/components/SummaryBullets";
import type { FlexAudit } from "@/lib/types";

interface FlexReportProps {
  audit: FlexAudit;
  /** "Generate {X} report instead" — user asserts the call's type. */
  onRegenerateAs: (mode: "discovery" | "sales" | "fundraising") => void;
  regenerating: boolean;
}

const CONFIDENCE_LABEL: Record<string, string> = {
  low: "low",
  medium: "medium",
  high: "high",
};

/** The confidence-degraded report (Pass 2): a reasoning-anchored debrief
 *  for typed calls without a curated methodology, a structural execution
 *  read for ambiguous ones, and an honest notice for non-calls. Carries
 *  no rubric and no grades by design — the vitals are context, the
 *  observations are quote-anchored, and the footer is transparent about
 *  the report's own footing. */
export default function FlexReport({
  audit,
  onRegenerateAs,
  regenerating,
}: FlexReportProps): JSX.Element {
  const frameChip =
    audit.frame === "typed"
      ? audit.callTypeLabel ?? "Call report"
      : audit.frame === "structural"
        ? "Call report"
        : "Not a real call";

  return (
    <article className="mx-auto max-w-3xl px-10 pb-24 pt-10">
      <div className="flex items-center gap-3 text-[10px] uppercase tracking-[0.24em] text-text-faint">
        <span>
          {new Date(audit.createdAt).toLocaleDateString("en-US", {
            year: "numeric",
            month: "long",
            day: "numeric",
          })}
        </span>
        <span className="text-text-faint/40">·</span>
        <span className="text-accent">{frameChip}</span>
      </div>

      {audit.frame === "not_a_call" && (
        <div className="mt-6 rounded-xl border border-signal-warn/30 bg-signal-warn/10 px-4 py-3">
          <p className="text-sm font-medium text-signal-warn">
            This doesn&rsquo;t look like a real call.
          </p>
          {audit.classification.reasoning && (
            <p className="mt-1 text-sm text-text-muted">
              {audit.classification.reasoning}
            </p>
          )}
        </div>
      )}

      <h1 className="mt-6 font-serif text-5xl leading-[1.05] tracking-tightest text-text-primary">
        {audit.headline}
      </h1>
      <SummaryBullets summary={audit.summary} />

      {/* Vitals — measured context, deliberately not a scorecard: every
          chip stays tone-neutral because none of these numbers is a grade. */}
      <section className="mt-14 grid grid-cols-2 gap-4 sm:grid-cols-4">
        <ScoreChip
          label="Talk ratio"
          value={audit.vitals.talkRatio}
          format="percent"
          hint="Your share of talk time — context, not a grade"
        />
        <ScoreChip
          label="Questions asked"
          value={audit.vitals.userQuestionCount}
          format="raw"
          hint="Questions you asked"
        />
        <ScoreChip
          label="Questions received"
          value={audit.vitals.counterpartQuestionCount}
          format="raw"
          hint="Questions they asked you"
        />
        {audit.vitals.unansweredQuestionCount !== undefined && (
          <ScoreChip
            label="Unanswered"
            value={audit.vitals.unansweredQuestionCount}
            format="raw"
            hint="Questions that never got an answer"
          />
        )}
      </section>

      {/* Observations — quote-anchored moments, neutral by default */}
      {audit.observations.length > 0 && (
        <section className="mt-20 flex flex-col gap-14">
          {audit.observations.map((o, i) => (
            <QuoteBlock
              key={i}
              quote={o.quote}
              attribution={`[${o.timestamp}] ${o.headline}`}
              commentary={o.commentary}
              kind={o.kind}
            />
          ))}
        </section>
      )}

      {/* Open loops — things asked for or promised, and whether they closed */}
      {(audit.openLoops?.length ?? 0) > 0 && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Open loops
          </div>
          <ul className="flex flex-col gap-3 border-t border-border-subtle pt-6">
            {audit.openLoops?.map((l, i) => (
              <li key={i} className="flex items-start gap-3 text-base text-text-primary">
                <span
                  aria-hidden="true"
                  className={`mt-1 inline-flex h-4 w-4 shrink-0 items-center justify-center rounded border text-[10px] ${
                    l.resolved
                      ? "border-signal-ok/40 text-signal-ok"
                      : "border-border-subtle text-transparent"
                  }`}
                >
                  ✓
                </span>
                <span className={l.resolved ? "text-text-muted line-through" : ""}>
                  {l.text}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {audit.nextStepsAssessment && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Next steps
          </div>
          <p className="border-t border-border-subtle pt-6 text-base leading-relaxed text-text-primary">
            {audit.nextStepsAssessment}
          </p>
        </section>
      )}

      {audit.recommendedNextSteps.length > 0 && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Do next time
          </div>
          <ul className="flex flex-col gap-4 border-t border-border-subtle pt-6">
            {audit.recommendedNextSteps.map((q, i) => (
              <li
                key={i}
                className="font-serif text-xl leading-snug text-text-primary"
              >
                {q}
              </li>
            ))}
          </ul>
        </section>
      )}

      {/* The report's own footing — transparent, quiet. When classification
          suggests a curated methodology this report didn't run with, offer
          the one-click upgrade. */}
      <footer className="mt-20 border-t border-border-subtle pt-6">
        <p className="text-xs text-text-faint">
          Classified as {audit.classification.callTypeLabel} ·{" "}
          {CONFIDENCE_LABEL[audit.classification.confidence]} confidence
          {audit.classification.overridden ? " · frame chosen by you" : ""}
        </p>
        <ReclassifyBanner
          classification={audit.classification}
          onRegenerateAs={onRegenerateAs}
          regenerating={regenerating}
        />
      </footer>
    </article>
  );
}
