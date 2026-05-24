import ScoreChip from "@/components/ScoreChip";
import QuoteBlock from "@/components/QuoteBlock";
import MeddicGrid from "@/components/MeddicGrid";
import SpinFlowCard from "@/components/SpinFlowCard";
import CommitmentCard from "@/components/CommitmentCard";
import type { SalesAudit } from "@/lib/types";

interface SalesReportProps {
  audit: SalesAudit;
}

export default function SalesReport({ audit }: SalesReportProps): JSX.Element {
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

      {/* Call quality scorecard */}
      <section className="mt-16">
        <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
          Call Quality
        </div>
        <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
          <ScoreChip
            label="Founder Talk"
            value={audit.callQualityScorecard.founderTalkRatio}
            format="percent"
            tone="good"
            hint="Lower is usually better."
          />
          <ScoreChip
            label="Q:S Ratio"
            value={audit.callQualityScorecard.questionToStatementRatio}
            format="ratio"
            tone="good"
            hint="Questions vs statements."
          />
          <ScoreChip
            label="Preliminaries"
            value={audit.callQualityScorecard.preliminariesShare}
            format="percent"
            tone="warn"
            hint="Time in small talk / setup."
          />
          <ScoreChip
            label="Leading Qs"
            value={audit.callQualityScorecard.leadingQuestionRate}
            format="percent"
            tone="warn"
            hint="Questions that imply the answer."
          />
        </div>
      </section>

      {/* SPIN Flow */}
      <div className="mt-20">
        <SpinFlowCard flow={audit.spinFlow} />
      </div>

      {/* MEDDIC Coverage */}
      <div className="mt-20">
        <MeddicGrid coverage={audit.meddicCoverage} />
      </div>

      {/* Commitment & Next Step */}
      <div className="mt-20">
        <CommitmentCard
          commitment={audit.commitmentSecured}
          nextStep={audit.nextStepCaptured}
        />
      </div>

      {/* Highlights */}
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

      {/* Plan coverage */}
      {audit.planCoverage && audit.planCoverage.length > 0 && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Plan coverage
          </div>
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
              return (
                <li key={i} className="flex items-start gap-3">
                  <span className={`mt-0.5 text-base leading-none ${tone}`}>
                    {glyph}
                  </span>
                  <div className="min-w-0 flex-1">
                    <div className="text-sm text-text-primary">
                      {entry.question}
                    </div>
                    {entry.note && (
                      <p className="mt-1 text-xs text-text-faint">{entry.note}</p>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      )}

      {/* Recommended next questions */}
      {audit.recommendedNextQuestions.length > 0 && (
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
      )}
    </article>
  );
}
