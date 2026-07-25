import ScoreChip from "@/components/ScoreChip";
import MeddicGrid from "@/components/MeddicGrid";
import SpinFlowCard from "@/components/SpinFlowCard";
import CommitmentCard from "@/components/CommitmentCard";
import SummaryBullets from "@/components/SummaryBullets";
import PlanCoverageList from "@/components/PlanCoverageList";
import type { SalesAudit } from "@/lib/types";

/** Sales' Deeper report body — the MEDDPICC qualification machinery. The
 *  digest above owns the headline, highlights and ask-next-time list. */
export default function SalesReport({
  audit,
}: {
  audit: SalesAudit;
}): JSX.Element {
  return (
    <div>
      <SummaryBullets summary={audit.summary} />

      <section className="mt-10">
        <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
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

      <div className="mt-10">
        <SpinFlowCard flow={audit.spinFlow} />
      </div>

      <div className="mt-10">
        <MeddicGrid coverage={audit.meddicCoverage} />
      </div>

      <div className="mt-10">
        <CommitmentCard
          commitment={audit.commitmentSecured}
          nextStep={audit.nextStepCaptured}
        />
      </div>

      <PlanCoverageList entries={audit.planCoverage} />
    </div>
  );
}
