import ProseBullets from "@/components/ProseBullets";
import SummaryBullets from "@/components/SummaryBullets";
import type { CustomAudit, RuleHandling } from "@/lib/types";

/** Visual treatment for each per-rule handling band. `not_applicable` has no
 *  badge here — rules that never arose are accounted for in one line instead
 *  of getting a card each (a real audit carded five "didn't come up" rules
 *  against three that fired). */
const HANDLING_BADGE: Record<RuleHandling, { label: string; cls: string }> = {
  well: {
    label: "Handled well",
    cls: "border-signal-ok/30 bg-signal-ok/10 text-signal-ok",
  },
  mixed: {
    label: "Mixed",
    cls: "border-signal-warn/30 bg-signal-warn/10 text-signal-warn",
  },
  poorly: {
    label: "Poorly",
    cls: "border-signal-critical/30 bg-signal-critical/10 text-signal-critical",
  },
  not_applicable: {
    label: "Didn't come up",
    cls: "border-border-subtle bg-surface-2 text-text-faint",
  },
};

/** Custom modes' Deeper report body — the user's own rulebook, scored
 *  against the call. The digest above owns the headline, highlights and
 *  next-steps list. */
export default function CustomReport({
  audit,
}: {
  audit: CustomAudit;
}): JSX.Element {
  const fired = audit.ruleAssessments.filter((r) => r.arose);
  const quiet = audit.ruleAssessments.length - fired.length;

  return (
    <div>
      <SummaryBullets summary={audit.summary} />

      {audit.ruleAssessments.length > 0 && (
        <section className="mt-10">
          <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
            How you held to your rules
          </div>

          {fired.length > 0 && (
            <ul className="flex flex-col gap-4 border-t border-border-subtle pt-5">
              {fired.map((r, i) => {
                const badge = HANDLING_BADGE[r.handling] ?? HANDLING_BADGE.mixed;
                return (
                  <li
                    key={r.ruleId || i}
                    className="rounded-xl border border-border-subtle bg-surface-1 p-4"
                  >
                    <div className="flex items-start justify-between gap-3">
                      <div className="text-[15px] font-medium leading-snug text-text-primary">
                        {r.ruleName}
                      </div>
                      <span
                        className={`shrink-0 rounded-full border px-2.5 py-1 text-[10px] font-medium uppercase tracking-[0.1em] ${badge.cls}`}
                      >
                        {badge.label}
                      </span>
                    </div>
                    <ProseBullets className="mt-2" text={r.note} />
                    {r.quote && (
                      <p className="mt-3 border-l-2 border-border-subtle pl-3 font-serif text-sm italic leading-snug text-text-primary">
                        &ldquo;{r.quote}&rdquo;
                      </p>
                    )}
                  </li>
                );
              })}
            </ul>
          )}

          {quiet > 0 && (
            <p className="mt-3 text-xs text-text-faint">
              {quiet} {quiet === 1 ? "rule" : "rules"} didn&rsquo;t come up on
              this call.
            </p>
          )}
        </section>
      )}
    </div>
  );
}
