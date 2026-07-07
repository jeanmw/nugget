import type { Classification } from "@/lib/types";

const CURATED_LABEL: Record<"discovery" | "sales" | "fundraising", string> = {
  discovery: "Discovery",
  sales: "Sales",
  fundraising: "Fundraising",
};

interface ReclassifyBannerProps {
  classification: Classification;
  /** Regenerate the report with the user-asserted curated mode. */
  onRegenerateAs: (mode: "discovery" | "sales" | "fundraising") => void;
  regenerating: boolean;
}

/** Shown when the post-call classification suggests a curated methodology
 *  the current report didn't run with — the one-click "the system thinks
 *  this was actually an X call" affordance. Renders nothing when the
 *  suggestion isn't curated or the user already overrode the frame. */
export default function ReclassifyBanner({
  classification,
  onRegenerateAs,
  regenerating,
}: ReclassifyBannerProps): JSX.Element | null {
  const curated =
    classification.callType === "discovery" ||
    classification.callType === "sales" ||
    classification.callType === "fundraising";
  if (!curated || classification.overridden) return null;

  const mode = classification.callType as "discovery" | "sales" | "fundraising";
  const label = CURATED_LABEL[mode];

  return (
    <div className="mt-6 flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border-subtle bg-surface-1 px-4 py-3">
      <p className="text-sm text-text-muted">
        This call reads as a <span className="text-text-primary">{label.toLowerCase()} call</span>
        {classification.confidence !== "high" ? " (tentatively)" : ""}.
      </p>
      <button
        type="button"
        disabled={regenerating}
        onClick={() => onRegenerateAs(mode)}
        className="rounded-md border border-border-subtle px-3 py-1.5 text-xs font-medium text-text-primary transition-colors hover:border-text-faint disabled:opacity-50"
      >
        {regenerating ? "Generating…" : `Generate full ${label} report`}
      </button>
    </div>
  );
}
