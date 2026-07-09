import type { Classification } from "@/lib/types";

const CONFIDENCE_LABEL: Record<string, string> = {
  low: "low",
  medium: "medium",
  high: "high",
};

/** Meta row identifying WHICH report frame this is (date · frame name) —
 *  mirrors FlexReport's self-identification so curated reports name
 *  themselves too. Dogfood found a Sales report generated for a session
 *  whose live mode differed gave no visible hint of what rubric ran. */
export function ReportFrameMetaRow({
  createdAt,
  frameName,
}: {
  createdAt: string;
  frameName: string;
}): JSX.Element {
  return (
    <div className="flex items-center gap-3 text-[10px] uppercase tracking-[0.24em] text-text-faint">
      <span>
        {new Date(createdAt).toLocaleDateString("en-US", {
          year: "numeric",
          month: "long",
          day: "numeric",
        })}
      </span>
      <span className="text-text-faint/40">·</span>
      <span className="text-accent">{frameName}</span>
    </div>
  );
}

/** Quiet footer stating how the call was classified. Classification is
 *  optional by design — the classification-failure fallback emits curated
 *  audits without one, and older stored audits predate it. */
export function ClassificationFooter({
  classification,
}: {
  classification?: Classification | null;
}): JSX.Element | null {
  if (!classification) return null;
  return (
    <footer className="mt-20 border-t border-border-subtle pt-6">
      <p className="text-xs text-text-faint">
        Classified as {classification.callTypeLabel} ·{" "}
        {CONFIDENCE_LABEL[classification.confidence]} confidence
        {classification.overridden ? " · frame chosen by you" : ""}
      </p>
    </footer>
  );
}
