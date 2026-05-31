import type { SessionDetail } from "./types";

export interface TranscriptLine {
  speaker: "founder" | "prospect" | "unknown";
  text: string;
  t_start: number;
  t_end: number;
  is_final: boolean;
  nudged: boolean;
}

/** Nudge shape used by the gutter + history list (review side derived
 *  from persisted rows; live side derived from live coach events). */
export interface ReviewNudge {
  emoji: string;
  /** Short 1–3 word category prefix shown ahead of `text` (e.g.
   *  "Pitching", "Compliment", "Dig deeper"). May be empty for nudges
   *  persisted before the field was added — the UI handles that. */
  label: string;
  text: string;
  severity: string;
  rule: string;
  evidenceQuote: string;
  tAnchor: number;
}

export interface UtteranceEvent {
  speaker: "founder" | "prospect" | "unknown";
  text: string;
  t_start: number;
  t_end: number;
  is_final: boolean;
}

export interface NudgeEvent {
  emoji: string;
  /** 1–3 word category prefix; may be empty. */
  label?: string;
  text: string;
  severity: string;
  rule: string;
  evidence_quote: string;
  /** Transcript timestamp (seconds) the nudge is about. Used to anchor
   *  the highlight to the correct line even when API latency delays
   *  arrival. */
  t_anchor: number;
}

export interface SpeakerStatsEvent {
  founder_ratio: number;
  total_seconds: number;
}

export interface GuidanceCardEvent {
  id: number;
  kind: "follow_up" | "might_be_missing" | "verify";
  /** Model-assigned importance. "high" pins to the overlay/panel. */
  priority: "high" | "normal";
  emoji: string;
  text: string;
  evidenceQuote: string;
  tAnchor: number;
  createdAt: string;
}

/** Map persisted session data into TranscriptLine[] with the `nudged`
 *  flag derived from each nudge's `tAnchor`. The live handler's
 *  anchor-matching logic mirrors this (line whose [t_start, t_end]
 *  contains the anchor wins; else nearest by |t_end - anchor|) so
 *  review-entry preserves the inline highlights that flashed during
 *  the live call. */
export function annotateNudgedLines(data: SessionDetail): TranscriptLine[] {
  const finals = data.utterances
    .map((u, i) => ({ i, u }))
    .filter((x) => x.u.isFinal);

  const nudgedIdx = new Set<number>();
  for (const n of data.nudges) {
    if (n.tAnchor <= 0) continue;
    let hit = finals.find(
      (x) => x.u.tStart <= n.tAnchor && n.tAnchor <= x.u.tEnd + 0.05,
    );
    if (!hit) {
      let bestDelta = Infinity;
      for (const x of finals) {
        const d = Math.abs(x.u.tEnd - n.tAnchor);
        if (d < bestDelta) {
          bestDelta = d;
          hit = x;
        }
      }
    }
    if (hit) nudgedIdx.add(hit.i);
  }

  return data.utterances.map((u, i) => ({
    speaker: u.speaker,
    text: u.text,
    t_start: u.tStart,
    t_end: u.tEnd,
    is_final: u.isFinal,
    nudged: nudgedIdx.has(i),
  }));
}
