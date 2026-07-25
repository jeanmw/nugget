import ScoreChip from "@/components/ScoreChip";
import SummaryBullets from "@/components/SummaryBullets";
import PlanCoverageList from "@/components/PlanCoverageList";
import type { DiscoveryAudit } from "@/lib/types";

/** Discovery's Deeper report body. The digest above owns the headline, the
 *  win/miss highlights and the ask-next-time list — this renders only what
 *  the digest deliberately leaves out: the narrative summary, the Mom Test
 *  scorecard, the follow-ups that were skipped, and plan coverage. */
export default function DiscoveryReport({
  audit,
}: {
  audit: DiscoveryAudit;
}): JSX.Element {
  return (
    <div>
      <SummaryBullets summary={audit.summary} />

      <section className="mt-10">
        <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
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

      {audit.missedFollowups.length > 0 && (
        <section className="mt-10">
          <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
            Follow-ups you skipped
          </div>
          <ol className="flex flex-col gap-4 border-t border-border-subtle pt-5">
            {audit.missedFollowups.map((f, i) => (
              <li key={i} className="grid grid-cols-[24px_1fr] gap-3">
                <span className="font-serif text-base text-text-faint">
                  {String(i + 1).padStart(2, "0")}
                </span>
                <div>
                  <div className="text-[15px] leading-snug text-text-primary">
                    {f.prompt}
                  </div>
                  <p className="mt-1 text-[13px] leading-snug text-text-muted">
                    {f.rationale}
                  </p>
                </div>
              </li>
            ))}
          </ol>
        </section>
      )}

      <PlanCoverageList entries={audit.planCoverage} showBetterVersion />
    </div>
  );
}
