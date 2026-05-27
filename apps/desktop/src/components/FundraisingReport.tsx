import QuoteBlock from "@/components/QuoteBlock";
import type { FundraisingAudit } from "@/lib/types";

interface FundraisingReportProps {
  audit: FundraisingAudit;
}

export default function FundraisingReport({
  audit,
}: FundraisingReportProps): JSX.Element {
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

      {/* Investor Response */}
      <section className="mt-16">
        <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
          How the investor responded
        </div>
        {audit.investorResponse.attributionCaveat && (
          <div className="mb-4 rounded-lg border border-amber-500/20 bg-amber-500/5 px-4 py-3 text-xs text-amber-300">
            {audit.investorResponse.attributionCaveat}
          </div>
        )}
        <p className="text-sm leading-relaxed text-text-secondary">
          {audit.investorResponse.engagementTrajectory}
        </p>
        {audit.investorResponse.specificQuestionsAsked.length > 0 && (
          <div className="mt-6">
            <div className="mb-2 text-[11px] font-medium uppercase tracking-wider text-text-faint">
              Questions they asked
            </div>
            <ul className="flex flex-col gap-2">
              {audit.investorResponse.specificQuestionsAsked.map((q, i) => (
                <li
                  key={i}
                  className="border-l-2 border-border-subtle pl-3 text-sm text-text-secondary"
                >
                  {q}
                </li>
              ))}
            </ul>
          </div>
        )}
        {audit.investorResponse.concernsRaised.length > 0 && (
          <div className="mt-6">
            <div className="mb-2 text-[11px] font-medium uppercase tracking-wider text-text-faint">
              Concerns raised
            </div>
            <ul className="flex flex-col gap-2">
              {audit.investorResponse.concernsRaised.map((c, i) => (
                <li
                  key={i}
                  className="border-l-2 border-signal-warn/30 pl-3 text-sm text-text-secondary"
                >
                  {c}
                </li>
              ))}
            </ul>
          </div>
        )}
        <div className="mt-6">
          <div className="mb-2 text-[11px] font-medium uppercase tracking-wider text-text-faint">
            Disposition read
          </div>
          <p className="text-sm italic text-text-muted">
            {audit.investorResponse.dispositionRead}
          </p>
        </div>
      </section>

      {/* Behavioral Observations */}
      {audit.behavioralObservations.length > 0 && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Behavioral observations
          </div>
          <div className="flex flex-col gap-8">
            {audit.behavioralObservations.map((obs, i) => (
              <div key={i} className="border-l-2 border-border-subtle pl-4">
                <div className="mb-1 text-[10px] font-mono text-text-faint">
                  {obs.timestamp}
                </div>
                <p className="text-sm text-text-primary">{obs.observation}</p>
                <blockquote className="mt-2 border-l-2 border-accent/30 pl-3 text-xs italic text-text-muted">
                  &ldquo;{obs.quote}&rdquo;
                </blockquote>
                {obs.recommendation && (
                  <p className="mt-2 text-xs text-accent">
                    {obs.recommendation}
                  </p>
                )}
              </div>
            ))}
          </div>
        </section>
      )}

      {/* Unvoiced Concerns */}
      {audit.unvoicedConcerns.length > 0 && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Concerns they likely have but didn&rsquo;t voice
          </div>
          <ol className="flex flex-col gap-5 border-t border-border-subtle pt-6">
            {audit.unvoicedConcerns.map((uc, i) => (
              <li key={i} className="flex items-start gap-3">
                <span className="mt-0.5 text-base leading-none text-signal-warn">
                  {i + 1}
                </span>
                <div className="min-w-0 flex-1">
                  <div className="text-sm text-text-primary">{uc.concern}</div>
                  <p className="mt-1 text-xs text-text-faint">
                    {uc.reasoning}
                  </p>
                </div>
              </li>
            ))}
          </ol>
        </section>
      )}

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

      {/* Recommended Follow-up Actions */}
      {audit.recommendedFollowupActions.length > 0 && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Recommended follow-up actions
          </div>
          <ul className="flex flex-col gap-3 border-t border-border-subtle pt-6">
            {audit.recommendedFollowupActions.map((action, i) => (
              <li
                key={i}
                className="flex items-start gap-2 text-sm text-text-primary"
              >
                <span className="mt-0.5 text-accent">→</span>
                {action}
              </li>
            ))}
          </ul>
        </section>
      )}

      {/* What to Do Differently */}
      {audit.whatToDoDifferently.length > 0 && (
        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            What to do differently
          </div>
          <ul className="flex flex-col gap-3 border-t border-border-subtle pt-6">
            {audit.whatToDoDifferently.map((item, i) => (
              <li
                key={i}
                className="flex items-start gap-2 text-sm text-text-primary"
              >
                <span className="mt-0.5 text-signal-warn">●</span>
                {item}
              </li>
            ))}
          </ul>
        </section>
      )}

      {/* Plan Coverage */}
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
                      <p className="mt-1 text-xs text-text-faint">
                        {entry.note}
                      </p>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      )}

      {/* Recommended Next Questions */}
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
