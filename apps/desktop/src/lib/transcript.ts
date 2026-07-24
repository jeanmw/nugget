import type { SessionDetail } from "./types";

export interface TranscriptLine {
  /** Stable identity for de-duping across hydration + live events.
   *  Derived from speaker + t_start via `utteranceId` for BOTH live and
   *  persisted lines, so the same utterance produces the same id
   *  regardless of which source (live listener vs. DB hydration) resolves
   *  first — see `utteranceId` for why this must be content-based rather
   *  than using the DB row id. */
  id: string;
  speaker: "founder" | "prospect" | "unknown";
  text: string;
  t_start: number;
  t_end: number;
  is_final: boolean;
  /** 1-based distinct remote speaker index (Speechmatics multi-remote). Null
   *  for the founder, single-remote calls, and pre-Phase-2 rows. */
  remoteLabel?: number | null;
  nudged: boolean;
}

/** Nudge shape used by the gutter + history list (review side derived
 *  from persisted rows; live side derived from live coach events). */
export interface ReviewNudge {
  /** Persisted nudges.id, used for dismiss/expand instrumentation.
   *  Absent when the Rust-side insert failed (the event then carries
   *  no id) — such a nudge renders but isn't interaction-tracked. */
  id?: number | null;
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
  /** Typed-vocabulary slug ("pacing"|"commit"|"pin"|"unanswered"|"flag").
   *  Absent for pre-Track-A rows, General observations and lexical
   *  count-updates. */
  nudgeType?: string | null;
}

/** Violation-vs-positive semantics for post-call surfaces (approved
 *  2026-07-22). Post-Track-A, `severity` is only the render TIER
 *  (interrupt vs ambient) — most violations are deliberately ambient
 *  live, but review must still show them as violations. Typed rows key
 *  on rule identity: only proactive digs and converter asks read as
 *  positive coaching. Legacy rows (no nudgeType) keep the historical
 *  severity-based meaning. */
export function isPositiveCoaching(n: {
  severity: string;
  rule: string;
  nudgeType?: string | null;
}): boolean {
  if (n.nudgeType) {
    const rule = n.rule.trim().toLowerCase();
    return rule === "proactive" || rule === "convert-01";
  }
  return n.severity === "suggestion" || n.severity === "info";
}

export interface UtteranceEvent {
  speaker: "founder" | "prospect" | "unknown";
  text: string;
  t_start: number;
  t_end: number;
  is_final: boolean;
  remote_label?: number | null;
}

/** True when ≥2 distinct remotes were labeled on this transcript (a "2" only
 *  appears after a "1"), so callers number the counterpart only when it
 *  disambiguates — a 1-on-1 call stays a plain "Them", never "Them 1". Mirrors
 *  `has_multiple_remotes` in the Rust transcribe module. */
export function hasMultipleRemotes(
  lines: Array<{ remoteLabel?: number | null }>,
): boolean {
  return lines.some((l) => (l.remoteLabel ?? 0) >= 2);
}

/** The counterpart display label, numbered ("Them 2") only when the call has
 *  multiple remotes and the line carries an index. Mirrors the Rust
 *  `counterpart_label`. */
export function numberedCounterpart(
  base: string,
  remoteLabel: number | null | undefined,
  multiRemote: boolean,
): string {
  return multiRemote && remoteLabel != null ? `${base} ${remoteLabel}` : base;
}

/** Whether `line` renders as a continuation paragraph of `prev` (same turn:
 *  no repeated avatar/label). Requires the same coarse speaker AND the same
 *  remote label — otherwise a switch between distinct remotes (Them 1 → Them 2,
 *  both `prospect`) would be hidden under the first speaker's block, dropping
 *  the second speaker's header from the view even though the data is correct. */
export function isContinuationLine(
  prev: Pick<TranscriptLine, "speaker" | "remoteLabel" | "is_final"> | null,
  line: Pick<TranscriptLine, "speaker" | "remoteLabel" | "is_final">,
): boolean {
  return (
    prev !== null &&
    prev.speaker === line.speaker &&
    (prev.remoteLabel ?? null) === (line.remoteLabel ?? null) &&
    prev.is_final &&
    line.is_final
  );
}

/** Stitch granular utterances into readable display paragraphs. A new paragraph
 *  starts on a speaker change, a REMOTE-SPEAKER change (distinct "Them N" must
 *  never be concatenated into one another — this is what kept the review view
 *  from showing all speakers even though the data was correct), a pause past
 *  PARA_PAUSE_SEC, or once the paragraph would exceed SEG_SOFT_CHARS. Raw lines
 *  stay granular elsewhere; this is purely a rendering concern. The earliest
 *  t_start / latest t_end / OR-joined nudged flag are preserved so nudge
 *  anchoring still maps to the right paragraph. */
export function mergeParagraphs(lines: TranscriptLine[]): TranscriptLine[] {
  const PARA_PAUSE_SEC = 2.0;
  const SEG_SOFT_CHARS = 250;
  const out: TranscriptLine[] = [];
  for (const l of lines) {
    const prev = out[out.length - 1];
    if (
      prev &&
      prev.is_final &&
      l.is_final &&
      prev.speaker === l.speaker &&
      (prev.remoteLabel ?? null) === (l.remoteLabel ?? null) &&
      l.t_start - prev.t_end < PARA_PAUSE_SEC
    ) {
      const joined = `${prev.text.trim()} ${l.text.trim()}`.replace(/\s+/g, " ");
      if (joined.length <= SEG_SOFT_CHARS) {
        out[out.length - 1] = {
          ...prev,
          text: joined,
          t_end: l.t_end,
          nudged: prev.nudged || l.nudged,
        };
        continue;
      }
    }
    out.push({ ...l });
  }
  return out;
}

/** Silent coach swap by the live selector (`coach:auto_selected`). The
 *  mode chip updates quietly — no modal, no toast. */
export interface CoachAutoSelectedEvent {
  session_id: string;
  /** Wire mode of the swapped-in coach; "general" for an ephemeral
   *  generated coach (the stored mode stays general). */
  mode: string;
  /** Human chip label ("Sales", or the custom/generated coach's name). */
  label: string;
  generated: boolean;
}

export interface NudgeEvent {
  /** Persisted nudges.id — the Rust forwarder inserts before emitting.
   *  Null only when that insert failed. */
  id?: number | null;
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
  /** Typed-vocabulary slug; absent for deterministic observations. */
  nudge_type?: string | null;
}

export interface SpeakerStatsEvent {
  founder_ratio: number;
  total_seconds: number;
}

export interface GuidanceCardEvent {
  id: number;
  kind: "follow_up" | "might_be_missing" | "verify" | "ask_back" | "anticipate" | "surface";
  /** Model-assigned importance. "high" pins to the overlay/panel. */
  priority: "high" | "normal";
  emoji: string;
  /** Rust-stamped family title (same four-word vocabulary as nudges). */
  label?: string;
  text: string;
  evidenceQuote: string;
  tAnchor: number;
  createdAt: string;
}

/** Deterministic, content-based id for an utterance, shared by the live
 *  producer (`appendFinalLine`) and the persisted producer
 *  (`annotateNudgedLines`) so `mergeTranscript`'s id-keyed dedupe works
 *  regardless of which one observes the utterance first. A live
 *  utterance and its later-hydrated DB counterpart must resolve to the
 *  SAME id — using the DB row id for persisted lines (as before) broke
 *  that when a live event arrived before hydration resolved, producing
 *  two ids for one utterance and a duplicated rendered line.
 *
 *  t_start is rounded to survive f64-in-JS vs. SQLite REAL formatting
 *  drift between the live event and the persisted value. Residual risk:
 *  two DISTINCT same-speaker utterances with identical rounded t_start
 *  would collide — implausible for real Deepgram timing, accepted. */
function utteranceId(speaker: UtteranceEvent["speaker"], tStart: number): string {
  return `${speaker}-${tStart.toFixed(2)}`;
}

/** Append a final utterance to the live transcript, absorbing Deepgram
 *  re-finalizations of the same speech: an exact resend or a fragment of
 *  the last line is dropped; a superset replaces the last line and
 *  inherits its `nudged` flag.
 *
 *  The containment checks are scoped to the SAME speaker AND the same
 *  remote label — resends are same-diarized-speaker by construction,
 *  while cross-speaker containment is legitimate conversation. After
 *  mono-final splitting, adjacent finals are routinely different
 *  speakers and short acknowledgements ("Yeah.") would otherwise vanish
 *  from the live view while the DB keeps them; likewise Them 2's short
 *  reply right after Them 1 must not be absorbed as a "resend" of Them
 *  1's line. */
export function appendFinalLine(
  prev: TranscriptLine[],
  u: UtteranceEvent,
): TranscriptLine[] {
  if (prev.length > 0) {
    const last = prev[prev.length - 1]!;
    if (
      last.speaker === u.speaker &&
      (last.remoteLabel ?? null) === (u.remote_label ?? null)
    ) {
      const lastText = last.text.trim();
      const newText = u.text.trim();
      if (lastText === newText) return prev;
      if (lastText.includes(newText)) return prev;
      if (newText.includes(lastText)) {
        const updated = [...prev];
        updated[updated.length - 1] = {
          ...u,
          remoteLabel: u.remote_label,
          id: last.id,
          nudged: last.nudged,
        };
        return updated;
      }
    }
  }
  return [
    ...prev,
    {
      ...u,
      remoteLabel: u.remote_label,
      id: utteranceId(u.speaker, u.t_start),
      nudged: false,
    },
  ];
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
    id: utteranceId(u.speaker, u.tStart),
    speaker: u.speaker,
    text: u.text,
    t_start: u.tStart,
    t_end: u.tEnd,
    is_final: u.isFinal,
    remoteLabel: u.remoteLabel,
    nudged: nudgedIdx.has(i),
  }));
}
