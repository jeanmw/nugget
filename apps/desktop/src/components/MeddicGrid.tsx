import InfoTooltip from "@/components/InfoTooltip";
import type { MeddicCoverage, MeddicElement, MeddicStatus } from "@/lib/types";

const STATUS_STYLES: Record<MeddicStatus, { bg: string; text: string; label: string }> = {
  covered: { bg: "bg-signal-ok/15", text: "text-signal-ok", label: "Covered" },
  partial: { bg: "bg-signal-warn/15", text: "text-signal-warn", label: "Partial" },
  absent: { bg: "bg-signal-critical/15", text: "text-signal-critical", label: "Absent" },
  not_yet_appropriate: { bg: "bg-surface-2", text: "text-text-faint", label: "N/A" },
};

/** MEDDPICC-ordered rendering list. Iterating coverage object keys would
 *  rely on insertion order in JSON; this is explicit so we never drift. */
const ELEMENTS: { key: keyof MeddicCoverage; label: string }[] = [
  { key: "metrics", label: "Metrics" },
  { key: "economicBuyer", label: "Economic Buyer" },
  { key: "decisionCriteria", label: "Decision Criteria" },
  { key: "decisionProcess", label: "Decision Process" },
  { key: "paperProcess", label: "Paper Process" },
  { key: "identifyPain", label: "Identify Pain" },
  { key: "champion", label: "Champion" },
  { key: "competition", label: "Competition" },
];

const MEDDPICC_TOOLTIP =
  "MEDDPICC is a sales-qualification framework: Metrics, Economic Buyer, Decision Criteria, Decision Process, Paper Process, Identify Pain, Champion, Competition. Each element is a question the founder needs answered before a deal is real.";

interface MeddicGridProps {
  coverage: MeddicCoverage;
}

/** Fallback for legacy audits stored before paperProcess + competition
 *  existed. Renders as a neutral "N/A" cell with no evidence text. */
const MISSING_ELEMENT: MeddicElement = {
  status: "not_yet_appropriate",
  evidence: "",
};

export default function MeddicGrid({ coverage }: MeddicGridProps): JSX.Element {
  return (
    <section>
      <div className="mb-6 flex items-center text-xs uppercase tracking-[0.16em] text-text-faint">
        <span>MEDDPICC Coverage</span>
        <InfoTooltip label="MEDDPICC" text={MEDDPICC_TOOLTIP} position="bottom" />
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
        {ELEMENTS.map(({ key, label }) => {
          const el = coverage[key] ?? MISSING_ELEMENT;
          const style = STATUS_STYLES[el.status as MeddicStatus] ?? STATUS_STYLES.absent;
          return (
            <div
              key={key}
              className="flex flex-col gap-2 rounded-xl border border-border-subtle bg-surface-1 p-5"
            >
              <div className="flex items-center justify-between">
                <span className="text-[10px] uppercase tracking-[0.12em] text-text-faint">
                  {label}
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
