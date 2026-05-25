import type { CommitmentSecured, NextStepCaptured } from "@/lib/types";

interface CommitmentCardProps {
  commitment: CommitmentSecured;
  nextStep: NextStepCaptured;
}

const LEVEL_TONE: Record<number, { bg: string; text: string }> = {
  0: { bg: "bg-signal-critical/15", text: "text-signal-critical" },
  1: { bg: "bg-signal-warn/15", text: "text-signal-warn" },
  2: { bg: "bg-accent/15", text: "text-accent" },
  3: { bg: "bg-signal-ok/15", text: "text-signal-ok" },
};

const CURRENCY_LABELS: { key: "time" | "reputation" | "money"; label: string; icon: string }[] = [
  { key: "time", label: "Time", icon: "⏱" },
  { key: "reputation", label: "Reputation", icon: "🤝" },
  { key: "money", label: "Money", icon: "💰" },
];

export default function CommitmentCard({ commitment, nextStep }: CommitmentCardProps): JSX.Element {
  const fallback = { bg: "bg-signal-critical/15", text: "text-signal-critical" };
  const tone = LEVEL_TONE[commitment.level] ?? fallback;

  return (
    <section>
      <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
        Commitment & Next Step
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        {/* Commitment level */}
        <div className="rounded-xl border border-border-subtle bg-surface-1 p-5">
          <div className="text-[10px] uppercase tracking-[0.12em] text-text-faint">
            Commitment level
          </div>
          <div className="mt-3 flex items-baseline gap-3">
            <span className="font-serif text-4xl text-text-primary">
              {commitment.level}/3
            </span>
            <span className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${tone.bg} ${tone.text}`}>
              {commitment.levelLabel}
            </span>
          </div>
          <div className="mt-4 space-y-2">
            {CURRENCY_LABELS.map(({ key, label, icon }) => {
              const val = commitment[key];
              return (
                <div key={key} className="flex items-start gap-2">
                  <span className="text-sm">{icon}</span>
                  <div>
                    <span className="text-xs font-medium text-text-muted">{label}</span>
                    <p className="text-sm text-text-primary">{val ?? "—"}</p>
                  </div>
                </div>
              );
            })}
          </div>
        </div>

        {/* Next step */}
        <div className="rounded-xl border border-border-subtle bg-surface-1 p-5">
          <div className="text-[10px] uppercase tracking-[0.12em] text-text-faint">
            Next step
          </div>
          <div className="mt-3 flex items-center gap-2">
            <span
              className={`h-3 w-3 rounded-full ${nextStep.captured ? "bg-signal-ok" : "bg-signal-critical"}`}
            />
            <span className="text-sm font-medium text-text-primary">
              {nextStep.captured ? "Captured" : "Not captured"}
            </span>
          </div>
          {nextStep.captured && (
            <div className="mt-4 space-y-2">
              {nextStep.what && (
                <div>
                  <span className="text-[10px] uppercase tracking-[0.12em] text-text-faint">What</span>
                  <p className="mt-0.5 text-sm text-text-primary">{nextStep.what}</p>
                </div>
              )}
              {nextStep.when && (
                <div>
                  <span className="text-[10px] uppercase tracking-[0.12em] text-text-faint">When</span>
                  <p className="mt-0.5 text-sm text-text-primary">{nextStep.when}</p>
                </div>
              )}
              {nextStep.who && (
                <div>
                  <span className="text-[10px] uppercase tracking-[0.12em] text-text-faint">Who</span>
                  <p className="mt-0.5 text-sm text-text-primary">{nextStep.who}</p>
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
