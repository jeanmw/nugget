import ProseBullets from "@/components/ProseBullets";
import PlanCoverageList from "@/components/PlanCoverageList";
import type { FundraisingAudit } from "@/lib/types";

/** Fundraising's Deeper report body — the investor read. The digest above
 *  owns the headline, highlights and ask-next-time list. Every prose field
 *  here routes through ProseBullets so the investor read can't render as a
 *  paragraph. */
export default function FundraisingReport({
  audit,
}: {
  audit: FundraisingAudit;
}): JSX.Element {
  return (
    <div>
      <section>
        <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
          How the investor responded
        </div>
        {audit.investorResponse.attributionCaveat && (
          <div className="mb-4 rounded-lg border border-amber-500/20 bg-amber-500/5 px-4 py-3 text-xs text-amber-300">
            {audit.investorResponse.attributionCaveat}
          </div>
        )}
        <ProseBullets text={audit.investorResponse.engagementTrajectory} />

        {audit.investorResponse.specificQuestionsAsked.length > 0 && (
          <div className="mt-5">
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
          <div className="mt-5">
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

        <div className="mt-5">
          <div className="mb-2 text-[11px] font-medium uppercase tracking-wider text-text-faint">
            Disposition read
          </div>
          <ProseBullets text={audit.investorResponse.dispositionRead} />
        </div>
      </section>

      {audit.behavioralObservations.length > 0 && (
        <section className="mt-10">
          <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
            Behavioral observations
          </div>
          <div className="flex flex-col gap-6">
            {audit.behavioralObservations.map((obs, i) => (
              <div key={i} className="border-l-2 border-border-subtle pl-4">
                <div className="mb-1 font-mono text-[10px] text-text-faint">
                  {obs.timestamp}
                </div>
                <ProseBullets text={obs.observation} />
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

      {audit.unvoicedConcerns.length > 0 && (
        <section className="mt-10">
          <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
            Concerns they likely have but didn&rsquo;t voice
          </div>
          <ol className="flex flex-col gap-4 border-t border-border-subtle pt-5">
            {audit.unvoicedConcerns.map((uc, i) => (
              <li key={i} className="flex items-start gap-3">
                <span className="mt-0.5 text-base leading-none text-signal-warn">
                  {i + 1}
                </span>
                <div className="min-w-0 flex-1">
                  <div className="text-sm text-text-primary">{uc.concern}</div>
                  <ProseBullets
                    className="mt-1 text-xs"
                    text={uc.reasoning}
                  />
                </div>
              </li>
            ))}
          </ol>
        </section>
      )}

      {audit.recommendedFollowupActions.length > 0 && (
        <section className="mt-10">
          <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
            Recommended follow-up actions
          </div>
          <ul className="flex flex-col gap-3 border-t border-border-subtle pt-5">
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

      {audit.whatToDoDifferently.length > 0 && (
        <section className="mt-10">
          <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
            What to do differently
          </div>
          <ul className="flex flex-col gap-3 border-t border-border-subtle pt-5">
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

      <PlanCoverageList entries={audit.planCoverage} />
    </div>
  );
}
