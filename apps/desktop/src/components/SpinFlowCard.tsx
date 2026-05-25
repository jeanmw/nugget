import InfoTooltip from "@/components/InfoTooltip";
import type { SpinFlow } from "@/lib/types";

const SPIN_TOOLTIP =
  "SPIN is a question-flow framework: Situation (setup facts), Problem (specific pains), Implication (downstream cost of the pain), Need-Payoff (value of solving it). Moving cleanly through this sequence lets the prospect surface and own the case for change.";

interface SpinFlowCardProps {
  flow: SpinFlow;
}

const CATEGORIES: { key: keyof SpinFlow; label: string; color: string }[] = [
  { key: "situationQuestionCount", label: "Situation", color: "bg-surface-2 text-text-muted" },
  { key: "problemQuestionCount", label: "Problem", color: "bg-accent/15 text-accent" },
  { key: "implicationQuestionCount", label: "Implication", color: "bg-purple-500/15 text-purple-400" },
  { key: "needPayoffQuestionCount", label: "Need-Payoff", color: "bg-signal-ok/15 text-signal-ok" },
];

export default function SpinFlowCard({ flow }: SpinFlowCardProps): JSX.Element {
  const total =
    flow.situationQuestionCount +
    flow.problemQuestionCount +
    flow.implicationQuestionCount +
    flow.needPayoffQuestionCount;

  return (
    <section>
      <div className="mb-6 flex items-center text-xs uppercase tracking-[0.16em] text-text-faint">
        <span>SPIN Question Flow</span>
        <InfoTooltip label="SPIN" text={SPIN_TOOLTIP} position="bottom" />
      </div>
      <div className="rounded-xl border border-border-subtle bg-surface-1 p-6">
        <div className="flex items-end gap-3">
          {CATEGORIES.map(({ key, label, color }) => {
            const count = flow[key] as number;
            const pct = total > 0 ? (count / total) * 100 : 0;
            return (
              <div key={key} className="flex flex-1 flex-col items-center gap-2">
                <span className="font-serif text-2xl text-text-primary">{count}</span>
                <div className="w-full overflow-hidden rounded-full bg-surface-2" style={{ height: 6 }}>
                  <div
                    className={`h-full rounded-full transition-all ${color.split(" ")[0]}`}
                    style={{ width: `${Math.max(pct, 4)}%` }}
                  />
                </div>
                <span className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${color}`}>
                  {label}
                </span>
              </div>
            );
          })}
        </div>

        {flow.skippedImplicationInstances > 0 && (
          <div className="mt-5 rounded-lg border border-signal-warn/20 bg-signal-warn/5 px-4 py-3">
            <span className="text-xs font-medium text-signal-warn">
              {flow.skippedImplicationInstances} skipped implication
              {flow.skippedImplicationInstances !== 1 ? "s" : ""}
            </span>
            <span className="ml-1 text-xs text-text-muted">
              — jumped from Problem to Need-Payoff without exploring impact
            </span>
          </div>
        )}

        {flow.comment && (
          <p className="mt-4 text-sm leading-relaxed text-text-muted">
            {flow.comment}
          </p>
        )}
      </div>
    </section>
  );
}
