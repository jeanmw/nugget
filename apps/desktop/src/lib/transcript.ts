import type { SessionDetail } from "./types";

export interface TranscriptLine {
  /** Stable identity for de-duping across hydration + live events.
   *  Persisted lines use the DB row id (as a string); live-only lines
   *  (not yet flushed to SQLite when they arrive) synthesize one from
   *  speaker + t_start, which is unique within a session because two
   *  utterances from the same speaker can't start at the same instant. */
  id: string;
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

/** Live utterance events carry no DB row id (they're emitted before the
 *  write lands), so synthesize a stable one from speaker + t_start —
 *  unique within a session since one speaker can't start two utterances
 *  at the same instant. Prefixed so it can never collide with a
 *  persisted numeric row id coming back through `mergeTranscript`. */
function liveLineId(u: UtteranceEvent): string {
  return `live-${u.speaker}-${u.t_start}`;
}

/** Append a final utterance to the live transcript, absorbing Deepgram
 *  re-finalizations of the same speech: an exact resend or a fragment of
 *  the last line is dropped; a superset replaces the last line and
 *  inherits its `nudged` flag.
 *
 *  The containment checks are scoped to the SAME speaker — resends are
 *  same-speaker by construction, while cross-speaker containment is
 *  legitimate conversation. After mono-final splitting, adjacent finals
 *  are routinely different speakers and short acknowledgements ("Yeah.")
 *  would otherwise vanish from the live view while the DB keeps them. */
export function appendFinalLine(
  prev: TranscriptLine[],
  u: UtteranceEvent,
): TranscriptLine[] {
  if (prev.length > 0) {
    const last = prev[prev.length - 1]!;
    if (last.speaker === u.speaker) {
      const lastText = last.text.trim();
      const newText = u.text.trim();
      if (lastText === newText) return prev;
      if (lastText.includes(newText)) return prev;
      if (newText.includes(lastText)) {
        const updated = [...prev];
        updated[updated.length - 1] = {
          ...u,
          id: last.id,
          nudged: last.nudged,
        };
        return updated;
      }
    }
  }
  return [...prev, { ...u, id: liveLineId(u), nudged: false }];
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
    id: String(u.id),
    speaker: u.speaker,
    text: u.text,
    t_start: u.tStart,
    t_end: u.tEnd,
    is_final: u.isFinal,
    nudged: nudgedIdx.has(i),
  }));
}
