import ProseBullets from "@/components/ProseBullets";
import QuoteBlock from "@/components/QuoteBlock";
import ScoreChip from "@/components/ScoreChip";
import SummaryBullets from "@/components/SummaryBullets";
import type { FlexAudit } from "@/lib/types";

/** Flex's Deeper report body. The digest above owns the headline and the
 *  win/miss observations; the neutral ones stay here because they're context
 *  rather than coaching.
 *
 *  Carries no rubric and no grades by design — the vitals are measured
 *  context, deliberately tone-neutral, and nothing on this surface may
 *  present them as a score. */
export default function FlexReport({
  audit,
}: {
  audit: FlexAudit;
}): JSX.Element {
  const neutral = audit.observations.filter((o) => o.kind === "neutral");

  return (
    <div>
      <SummaryBullets summary={audit.summary} />

      <section className="mt-10 grid grid-cols-2 gap-4 sm:grid-cols-4">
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

      {neutral.length > 0 && (
        <section className="mt-10 flex flex-col gap-10">
          {neutral.map((o, i) => (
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

      {(audit.openLoops?.length ?? 0) > 0 && (
        <section className="mt-10">
          <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
            Open loops
          </div>
          <ul className="flex flex-col gap-3 border-t border-border-subtle pt-5">
            {audit.openLoops?.map((l, i) => (
              <li
                key={i}
                className="flex items-start gap-3 text-sm text-text-primary"
              >
                <span
                  aria-hidden="true"
                  className={`mt-0.5 inline-flex h-4 w-4 shrink-0 items-center justify-center rounded border text-[10px] ${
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
        <section className="mt-10">
          <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
            Next steps
          </div>
          <div className="border-t border-border-subtle pt-5">
            <ProseBullets text={audit.nextStepsAssessment} />
          </div>
        </section>
      )}
    </div>
  );
}
