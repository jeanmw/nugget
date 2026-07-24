import { useRef, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { markNudgeExpanded } from "@/lib/ipc";
import type { GuidanceCardRow } from "@/lib/types";
import {
  hasMultipleRemotes,
  isPositiveCoaching,
  numberedCounterpart,
  type ReviewNudge,
  type TranscriptLine,
} from "@/lib/transcript";

/** "Ns ago" / "Nm ago" formatter for the lag badge. Seconds while
 *  under a minute (rounded), then minutes (floored) once we cross 60s
 *  — sub-minute precision past that point is just noise. */
function formatAgo(lagSec: number): string {
  if (lagSec < 60) return `${Math.round(lagSec)}s ago`;
  return `${Math.floor(lagSec / 60)}m ago`;
}

/** Derive the headline label shown ahead of the action text. Prefers
 *  the Rust-stamped family `label`; falls back to a severity-based
 *  default for legacy rows persisted before the typed vocabulary. */
function headlineFor(nudge: ReviewNudge): string {
  const fromModel = nudge.label?.trim();
  if (fromModel) return fromModel;
  return isPositiveCoaching(nudge) ? "Suggestion" : "Pause";
}

/** Family title for a guidance card: the Rust-stamped `label` (same
 *  four-word vocabulary as nudges), with a kind-derived fallback for
 *  rows persisted before 2026-07-23. */
export function guidanceTitle(card: Pick<GuidanceCardRow, "label" | "kind">): string {
  const stamped = card.label?.trim();
  if (stamped) return stamped;
  return card.kind === "anticipate" ? "Pause" : "Get specific";
}

/** Rich nudge card used in the live-call primary feed. Shows the
 *  actionable instruction prominently and quotes the exact line that
 *  triggered the nudge so the founder can identify the moment without
 *  reading the transcript. Clicking expands an inline context strip
 *  with the surrounding transcript lines (uses the optional
 *  `getContext` callback to look up lines by t_anchor). */
export function LiveNudgeCard({
  nudge,
  lagSec = 0,
  getContext,
}: {
  nudge: ReviewNudge;
  lagSec?: number;
  /** Returns up to ~5 transcript lines around the nudge's anchor for the
   *  expanded view. When omitted, the card falls back to a plain
   *  non-clickable display. */
  getContext?: (tAnchor: number) => TranscriptLine[];
}): JSX.Element {
  const [expanded, setExpanded] = useState(false);
  // Fire the expand signal once per card, not per toggle — repeated
  // open/close is reading behavior, not additional engagement.
  const expandReportedRef = useRef(false);
  const canExpand = Boolean(getContext);
  const contextLines = expanded && getContext ? getContext(nudge.tAnchor) : [];
  const multiRemote = hasMultipleRemotes(contextLines);
  const headline = headlineFor(nudge);

  function toggleExpanded(): void {
    if (!expanded && !expandReportedRef.current && nudge.id != null) {
      expandReportedRef.current = true;
      // Fire-and-forget instrumentation — never disturb the card.
      markNudgeExpanded(nudge.id).catch(() => undefined);
    }
    setExpanded((v) => !v);
  }

  return (
    <motion.div
      layout
      initial={{ opacity: 0, y: 8, scale: 0.98 }}
      animate={{ opacity: 1, y: 0, scale: 1 }}
      transition={{ type: "spring", stiffness: 400, damping: 32 }}
      className={`rounded-xl border border-border-subtle bg-surface-1 px-4 py-3 shadow-sm ${
        canExpand ? "cursor-pointer transition-colors hover:bg-surface-2/60" : ""
      }`}
      onClick={canExpand ? toggleExpanded : undefined}
      role={canExpand ? "button" : undefined}
      tabIndex={canExpand ? 0 : undefined}
      onKeyDown={
        canExpand
          ? (e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                toggleExpanded();
              }
            }
          : undefined
      }
    >
      <div className="flex items-start gap-3">
        <span className="mt-0.5 text-xl leading-none">{nudge.emoji}</span>
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2 text-xs uppercase tracking-[0.14em] text-text-faint">
            <span className="font-bold text-text-primary">{headline}</span>
            {lagSec > 6 && (
              <span
                className="rounded-full bg-surface-2 px-2 py-0.5 text-[10px] font-medium text-text-muted"
                title="This nudge is about earlier content in the call"
              >
                {formatAgo(lagSec)}
              </span>
            )}
          </div>
          <p className="mt-1 text-sm font-medium leading-relaxed text-text-primary">
            {nudge.text}
          </p>
          {nudge.evidenceQuote && (
            <p className="mt-2 text-xs italic leading-snug text-text-muted">
              &ldquo;{nudge.evidenceQuote}&rdquo;
            </p>
          )}
          <AnimatePresence initial={false}>
            {expanded && contextLines.length > 0 && (
              <motion.div
                key="context"
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: "auto" }}
                exit={{ opacity: 0, height: 0 }}
                transition={{ duration: 0.18 }}
                className="mt-3 overflow-hidden rounded-md border border-border-subtle bg-surface-0/60 px-3 py-2"
              >
                <div className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                  Transcript around this moment
                </div>
                <div className="mt-1 space-y-1">
                  {contextLines.map((l, i) => {
                    const isAnchor =
                      nudge.tAnchor > 0 &&
                      l.t_start <= nudge.tAnchor &&
                      nudge.tAnchor <= l.t_end + 0.05;
                    return (
                      <div
                        key={i}
                        className={`flex gap-2 text-xs leading-snug ${
                          isAnchor
                            ? "text-text-primary"
                            : "text-text-muted"
                        }`}
                      >
                        <span className="flex-shrink-0 text-[10px] uppercase tracking-widest text-text-faint">
                          {l.speaker === "founder"
                            ? "You"
                            : l.speaker === "prospect"
                              ? numberedCounterpart("Them", l.remoteLabel, multiRemote)
                              : "—"}
                        </span>
                        <span className={isAnchor ? "font-medium" : ""}>
                          {l.text}
                        </span>
                      </div>
                    );
                  })}
                </div>
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      </div>
    </motion.div>
  );
}

/** Compact nudge card shown in the right gutter next to the transcript
 *  line it anchors to. Drops the evidence quote — the adjacent line IS
 *  the evidence — but KEEPS the title: without the category ("Pause",
 *  "Confirm next steps", the author's rule name) a bare body reads as a
 *  free-floating question with no explanation of why it exists (the
 *  2026-07-22 dogfood's top complaint). Color-coded by
 *  violation-vs-positive semantics. */
export function NudgeMarginCard({ nudge }: { nudge: ReviewNudge }): JSX.Element {
  const isSuggestion = isPositiveCoaching(nudge);
  const title = nudge.label?.trim() || headlineFor(nudge);
  return (
    <div
      className={`rounded-md border px-2.5 py-1.5 text-xs leading-snug ${
        isSuggestion
          ? "border-accent/25 bg-accent/5"
          : "border-signal-warn/25 bg-signal-warn/5"
      }`}
    >
      <div
        className={`mb-0.5 text-[11px] font-bold uppercase tracking-[0.14em] ${
          isSuggestion ? "text-accent" : "text-signal-warn"
        }`}
      >
        {nudge.emoji} {title}
      </div>
      <div
        className={`font-medium ${
          isSuggestion ? "text-accent" : "text-signal-warn"
        }`}
      >
        {nudge.text}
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
      <div className="mb-0.5 text-[11px] font-bold uppercase tracking-[0.14em] text-text-muted">
        {card.emoji} {guidanceTitle(card)}
      </div>
      <div className="italic text-text-primary">{card.text}</div>
    </div>
  );
}

/** Rich guidance card used in the live-call primary feed. Mirrors
 *  LiveNudgeCard's shape so the two card kinds compose into one
 *  uniform vertical stream. Italicized text signals "say this out loud". */
export function LiveGuidanceCard({
  card,
}: {
  card: GuidanceCardRow;
}): JSX.Element {
  return (
    <motion.div
      layout
      initial={{ opacity: 0, y: 8, scale: 0.98 }}
      animate={{ opacity: 1, y: 0, scale: 1 }}
      transition={{ type: "spring", stiffness: 400, damping: 32 }}
      className="rounded-xl border border-accent/25 bg-accent/5 px-4 py-3 shadow-sm"
    >
      <div className="flex items-start gap-3">
        <span className="mt-0.5 text-xl leading-none">{card.emoji}</span>
        <div className="min-w-0 flex-1">
          <div className="text-xs font-bold uppercase tracking-[0.14em] text-text-primary">
            {guidanceTitle(card)}
          </div>
          <p className="mt-1 text-sm italic leading-relaxed text-text-primary">
            {card.text}
          </p>
          {card.evidenceQuote && (
            <p className="mt-2 text-xs leading-snug text-text-muted">
              <span className="not-italic">In response to:</span>{" "}
              <span className="italic">&ldquo;{card.evidenceQuote}&rdquo;</span>
            </p>
          )}
        </div>
      </div>
    </motion.div>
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
