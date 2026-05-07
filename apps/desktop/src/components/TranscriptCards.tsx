import type { GuidanceCardRow } from "@/lib/types";
import type { ReviewNudge } from "@/lib/transcript";

/** Compact nudge card shown in the right gutter next to the transcript
 *  line it anchors to. Drops the evidence quote — the adjacent line IS
 *  the evidence — and the rule label, which the bottom summary already
 *  surfaces. Color-coded by severity. */
export function NudgeMarginCard({ nudge }: { nudge: ReviewNudge }): JSX.Element {
  const isSuggestion =
    nudge.severity === "suggestion" || nudge.severity === "info";
  return (
    <div
      className={`rounded-md border px-2.5 py-1.5 text-xs leading-snug ${
        isSuggestion
          ? "border-accent/25 bg-accent/5"
          : "border-signal-warn/25 bg-signal-warn/5"
      }`}
    >
      <div className="flex items-start gap-1.5">
        <span className="text-sm leading-none">{nudge.emoji}</span>
        <span
          className={`flex-1 font-medium ${
            isSuggestion ? "text-accent" : "text-signal-warn"
          }`}
        >
          {nudge.text}
        </span>
      </div>
    </div>
  );
}

/** Guidance card shown in the right gutter alongside nudges. Content is
 *  the literal question the founder should ask next, so render in italic
 *  to signal "say this out loud". Outline-only (no bg fill) to visually
 *  distinguish from filled nudge cards when they stack in the same gutter. */
export function GuidanceMarginCard({
  card,
}: {
  card: GuidanceCardRow;
}): JSX.Element {
  return (
    <div className="rounded-md border border-text-muted/30 bg-transparent px-2.5 py-1.5 text-xs leading-snug">
      <div className="flex items-start gap-1.5">
        <span className="text-sm leading-none">{card.emoji}</span>
        <span className="flex-1 italic text-text-primary">{card.text}</span>
      </div>
    </div>
  );
}

/** First-call onboarding hint shown in the right gutter, so the user
 *  knows where real coaching will appear. Visually echoes a real nudge
 *  (same shape, accent color) but with a dashed border and a "Demo" tag
 *  so it can't be mistaken for actual coaching. Frontend-only — never
 *  persists, never counted in metrics. Gated by localStorage; see
 *  LiveSession for the gating logic. */
export function DemoNudgeCard({
  onDismiss,
}: {
  onDismiss: () => void;
}): JSX.Element {
  return (
    <div className="group relative rounded-md border border-dashed border-accent/50 bg-accent/5 px-2.5 py-1.5 text-xs leading-snug">
      <div className="flex items-start gap-1.5 pr-4">
        <span className="text-sm leading-none">👋</span>
        <div className="flex-1">
          <span className="mb-0.5 inline-block rounded bg-accent/20 px-1 py-px text-[9px] font-semibold uppercase tracking-wider text-accent">
            Demo
          </span>
          <p className="font-medium text-accent">
            Live coaching nudges will appear here as you talk.
          </p>
        </div>
      </div>
      <button
        type="button"
        onClick={onDismiss}
        aria-label="Dismiss demo nudge"
        className="absolute right-1 top-1 flex h-4 w-4 items-center justify-center rounded text-text-faint opacity-60 transition-opacity hover:bg-accent/15 hover:opacity-100"
      >
        <svg width="10" height="10" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <path
            d="M4 4l8 8M12 4l-8 8"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
          />
        </svg>
      </button>
    </div>
  );
}
