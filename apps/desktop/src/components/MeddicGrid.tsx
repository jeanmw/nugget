import type { MeddicCoverage, MeddicStatus } from "@/lib/types";

const STATUS_STYLES: Record<MeddicStatus, { bg: string; text: string; label: string }> = {
  covered: { bg: "bg-signal-ok/15", text: "text-signal-ok", label: "Covered" },
  partial: { bg: "bg-signal-warn/15", text: "text-signal-warn", label: "Partial" },
  absent: { bg: "bg-signal-critical/15", text: "text-signal-critical", label: "Absent" },
  not_yet_appropriate: { bg: "bg-surface-2", text: "text-text-faint", label: "N/A" },
};

const ELEMENT_LABELS: Record<keyof MeddicCoverage, string> = {
  metrics: "Metrics",
  economicBuyer: "Economic Buyer",
  decisionCriteria: "Decision Criteria",
  decisionProcess: "Decision Process",
  identifyPain: "Identify Pain",
  champion: "Champion",
};

interface MeddicGridProps {
  coverage: MeddicCoverage;
}

export default function MeddicGrid({ coverage }: MeddicGridProps): JSX.Element {
  const entries = Object.entries(coverage) as [keyof MeddicCoverage, MeddicCoverage[keyof MeddicCoverage]][];

  return (
    <section>
      <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
        MEDDIC Coverage
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
        {entries.map(([key, el]) => {
          const style = STATUS_STYLES[el.status as MeddicStatus] ?? STATUS_STYLES.absent;
          return (
            <div
              key={key}
              className="flex flex-col gap-2 rounded-xl border border-border-subtle bg-surface-1 p-5"
            >
              <div className="flex items-center justify-between">
                <span className="text-[10px] uppercase tracking-[0.12em] text-text-faint">
                  {ELEMENT_LABELS[key]}
                </span>
                <span
                  className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${style.bg} ${style.text}`}
                >
                  {style.label}
                </span>
              </div>
              <p className="text-sm leading-relaxed text-text-primary">
                {el.evidence || "—"}
              </p>
              {el.gap && (
                <p className="text-xs italic text-text-muted">
                  Gap: {el.gap}
                </p>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}
