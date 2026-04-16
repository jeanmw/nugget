import { useParams, useNavigate } from "react-router-dom";
import ScoreChip from "@/components/ScoreChip";
import QuoteBlock from "@/components/QuoteBlock";
import Button from "@/components/Button";
import type { Audit } from "@/lib/types";

const mockAudit: Audit = {
  id: "aud_01",
  sessionId: "ses_01",
  createdAt: "2026-04-12T19:05:00Z",
  headline:
    "The prospect hinted at a painful workaround but you moved on before hearing the cost.",
  summary:
    "Strong opening — you anchored the conversation in the last time she ran a payroll reconciliation, not in a hypothetical. You lost ground in the middle: two leading questions in a row, followed by a pitch that closed off the biggest unasked follow-up. The prospect gave you the raw material for a great story about Thursday nights; you left it on the table.",
  scorecard: {
    specificityScore: 0.72,
    pastEvidenceScore: 0.58,
    founderTalkRatio: 0.41,
    leadingQuestionRate: 0.18,
    hypotheticalAcceptanceRate: 0.25,
  },
  highlights: [
    {
      kind: "win",
      headline: "Good: anchored in the last real occurrence",
      quote:
        "Can you walk me through the last time you actually had to fix a reconciliation error on a Thursday night?",
      commentary:
        "This is the textbook Mom Test move. A specific, past, observable event. She gave you four minutes of detail in response — that is your evidence.",
    },
    {
      kind: "miss",
      headline: "Miss: hypothetical accepted without pushback",
      quote:
        "I mean, if we had a tool that flagged the errors before close, I guess we'd probably use it every week.",
      commentary:
        "She said the magic words: if, probably, I guess. That is not evidence — that is a future-tense promise. You didn't circle back to ask whether the current workaround is painful enough to have cost her a weekend this quarter. The data for that question was sitting in the previous 90 seconds of the call.",
    },
  ],
  missedFollowups: [
    {
      prompt: "How long did that Thursday night fix actually take?",
      rationale:
        "She volunteered the word 'Thursday night' twice. The cost in hours is the number that would tell you whether this is a $50/mo pain or a $5,000/mo pain.",
    },
    {
      prompt: "Who else on the team got pulled in when it happened?",
      rationale:
        "Buyer-count is a leading indicator of whether this is a personal annoyance or a team problem. Team problems fund.",
    },
  ],
  recommendedNextQuestions: [
    "Can you show me the spreadsheet you built to work around this?",
    "When was the last time this cost you a weekend, and what did you have to reschedule?",
    "Who have you complained to about this in the last month?",
  ],
};

export default function Audit(): JSX.Element {
  const { id: _id } = useParams<{ id: string }>();
  const navigate = useNavigate();
  const audit = mockAudit;

  return (
    <div className="min-h-screen bg-surface-0">
      <header className="sticky top-0 z-10 flex items-center justify-between border-b border-border-subtle bg-surface-0/80 px-10 py-4 backdrop-blur">
        <div className="flex items-center gap-3">
          <button
            onClick={() => navigate(-1)}
            className="flex items-center gap-1 text-sm text-text-faint transition-colors hover:text-text-primary"
          >
            <span className="text-lg leading-none">&larr;</span>
          </button>
          <span className="h-1.5 w-1.5 rounded-full bg-accent" />
          <span className="text-[10px] uppercase tracking-[0.24em] text-text-faint">
            Methodology Audit
          </span>
        </div>
        <div className="flex gap-2">
          <Button size="sm" variant="ghost">
            Export
          </Button>
          <Button size="sm">Share</Button>
        </div>
      </header>

      <article className="mx-auto max-w-3xl px-10 pb-24 pt-16">
        <div className="text-[10px] uppercase tracking-[0.24em] text-text-faint">
          April 12, 2026 · 32 min call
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
    </div>
  );
}
