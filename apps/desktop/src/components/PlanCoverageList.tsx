import type { PlanCoverageEntry } from "@/lib/types";

/** Factual readout of which pre-call plan questions got a real answer.
 *  Shared by discovery / sales / fundraising, which rendered three copies of
 *  this markup before the v2 report split the bodies out. Not scored —
 *  a memo, not a grade. */
export default function PlanCoverageList({
  entries,
  showBetterVersion = false,
}: {
  entries?: PlanCoverageEntry[] | null;
  /** Discovery teaches a sharper rewrite of questions that landed badly. */
  showBetterVersion?: boolean;
}): JSX.Element | null {
  if (!entries || entries.length === 0) return null;

  return (
    <section className="mt-10">
      <div className="mb-2 text-xs uppercase tracking-[0.16em] text-text-faint">
        Plan coverage
      </div>
      <p className="mb-4 text-[13px] text-text-muted">
        Which questions from your pre-call plan got a real answer.
      </p>
      <ul className="flex flex-col gap-4 border-t border-border-subtle pt-5">
        {entries.map((entry, i) => {
          const tone =
            entry.covered === "yes"
              ? "text-accent"
              : entry.covered === "partial"
                ? "text-text-muted"
                : "text-signal-warn";
          const glyph =
            entry.covered === "yes"
              ? "✓"
              : entry.covered === "partial"
                ? "≈"
                : "✗";
          const better =
            showBetterVersion &&
            entry.covered !== "yes" &&
            entry.betterVersion &&
            entry.betterVersion.trim().length > 0;
          return (
            <li key={i} className="flex items-start gap-3">
              <span className={`mt-0.5 text-base leading-none ${tone}`}>
                {glyph}
              </span>
              <div className="min-w-0 flex-1">
                <div className="text-sm text-text-primary">{entry.question}</div>
                {entry.note && (
                  <p className="mt-1 text-xs text-text-faint">{entry.note}</p>
                )}
                {better && (
                  <div className="mt-2 rounded-md border border-accent/20 bg-accent/5 px-3 py-2">
                    <div className="text-[10px] uppercase tracking-[0.12em] text-accent">
                      Try instead
                    </div>
                    <p className="mt-1 font-serif text-sm italic leading-snug text-text-primary">
                      &ldquo;{entry.betterVersion}&rdquo;
                    </p>
                  </div>
                )}
              </div>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
