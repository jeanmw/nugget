interface ScoreChipProps {
  label: string;
  value: number;
  format?: "percent" | "ratio" | "raw";
  hint?: string;
  tone?: "default" | "good" | "warn" | "critical";
}

function formatValue(value: number, format: ScoreChipProps["format"]): string {
  switch (format) {
    case "percent":
      return `${Math.round(value * 100)}%`;
    case "ratio":
      return `${value.toFixed(2)}×`;
    default:
      return value.toFixed(0);
  }
}

const toneStyles: Record<NonNullable<ScoreChipProps["tone"]>, string> = {
  default: "text-text-primary",
  good: "text-signal-ok",
  warn: "text-signal-warn",
  critical: "text-signal-critical",
};

export default function ScoreChip({
  label,
  value,
  format = "percent",
  hint,
  tone = "default",
}: ScoreChipProps): JSX.Element {
  return (
    <div className="flex flex-col gap-2 rounded-xl border border-border-subtle bg-surface-1 p-5">
      <div className="text-[10px] uppercase tracking-[0.12em] text-text-faint">
        {label}
      </div>
      <div
        className={`font-serif text-5xl leading-none tracking-tightest ${toneStyles[tone]}`}
      >
        {formatValue(value, format)}
      </div>
      {hint ? (
        <div className="text-xs text-text-muted">{hint}</div>
      ) : null}
    </div>
  );
}
