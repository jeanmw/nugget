import ScoreChip from "@/components/ScoreChip";
import QuoteBlock from "@/components/QuoteBlock";
import SummaryBullets from "@/components/SummaryBullets";
import type { CustomAudit, RuleHandling } from "@/lib/types";

interface CustomReportProps {
  audit: CustomAudit;
}

/** Visual treatment for each per-rule handling band. Green when the user
 *  handled the pattern well, amber for mixed, red for a miss, grey when
 *  the pattern never came up on the call (arose === false). */
const HANDLING_BADGE: Record<
  RuleHandling,
  { label: string; cls: string }
> = {
  well: {
    label: "Handled well",
    cls: "border-signal-ok/30 bg-signal-ok/10 text-signal-ok",
  },
  mixed: {
    label: "Mixed",
    cls: "border-signal-warn/30 bg-signal-warn/10 text-signal-warn",
  },
  poorly: {
    label: "Poorly",
    cls: "border-signal-critical/30 bg-signal-critical/10 text-signal-critical",
  },
  not_applicable: {
    label: "Didn't come up",
    cls: "border-border-subtle bg-surface-2 text-text-faint",
  },
};

export default function CustomReport({ audit }: CustomReportProps): JSX.Element {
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
        {audit.modeLabel ? (
          <>
            <span className="text-text-faint/40">·</span>
            <span className="text-accent">{audit.modeLabel}</span>
          </>
        ) : null}
      </div>
      <h1 className="mt-6 font-serif text-5xl leading-[1.05] tracking-tightest text-text-primary">
        {audit.headline}
      </h1>
      <SummaryBullets summary={audit.summary} />

      {/* Vitals — universal across modes, no Mom Test scorecard */}
      <section className="mt-16">
        <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
          Vitals
        </div>
        <div className="grid grid-cols-2 gap-3">
          <ScoreChip
            label="Your Talk Time"
            value={audit.vitals.founderTalkRatio}
            format="percent"
            tone="good"
            hint="Your share of the conversation."
          />
          <ScoreChip
            label="Questions Asked"
            value={audit.vitals.questionCount}
            format="raw"
            tone="default"
            hint="Questions you asked across the call."
          />
        </div>
      </section>

      {/* Per-rule assessments — the rubric is the mode's own rules */}
      {audit.ruleAssessments.length > 0 && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            How you held to your rules
          </div>
          <ul className="flex flex-col gap-5 border-t border-border-subtle pt-6">
            {audit.ruleAssessments.map((r, i) => {
              const badge = HANDLING_BADGE[r.handling] ?? HANDLING_BADGE.mixed;
              return (
                <li
                  key={r.ruleId || i}
                  className="rounded-xl border border-border-subtle bg-surface-1 p-5"
                >
                  <div className="flex items-start justify-between gap-3">
                    <div className="font-serif text-xl leading-snug text-text-primary">
                      {r.ruleName}
                    </div>
                    <span
                      className={`shrink-0 rounded-full border px-2.5 py-1 text-[10px] font-medium uppercase tracking-[0.1em] ${badge.cls}`}
                    >
                      {badge.label}
                    </span>
                  </div>
                  {r.note && (
                    <p className="mt-2 text-sm leading-relaxed text-text-muted">
                      {r.note}
                    </p>
                  )}
                  {r.arose && r.quote && (
                    <p className="mt-3 border-l-2 border-border-subtle pl-3 font-serif text-sm italic leading-snug text-text-primary">
                      &ldquo;{r.quote}&rdquo;
                    </p>
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      )}

      {/* Highlights — reuse the shared QuoteBlock renderer */}
      {audit.highlights.length > 0 && (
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
      )}

      {/* Recommended next steps */}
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
                &ldquo;{q}&rdquo;
              </li>
            ))}
          </ul>
        </section>
      )}
    </article>
  );
}
