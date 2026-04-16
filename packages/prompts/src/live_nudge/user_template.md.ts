/**
 * Live nudge user-message template.
 *
 * See `docs/PROMPTS.md` for the editing workflow. This is a pure function: no
 * I/O, no randomness, deterministic given its input. It's called every ~12s
 * from the desktop Rust backend with the latest rolling window.
 */

import type { LiveUserMessageInput, Utterance } from "../types.js";

function formatTimestamp(seconds: number): string {
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m.toString().padStart(2, "0")}:${s.toString().padStart(2, "0")}`;
}

function formatUtterance(u: Utterance): string {
  const ts = formatTimestamp(u.t_start);
  const speaker = u.speaker.toUpperCase();
  return `[${ts}] ${speaker}: ${u.text}`;
}

export function buildLiveUserMessage(input: LiveUserMessageInput): string {
  const {
    rolling_window,
    speaker_time_stats,
    recent_nudges,
    founder_context,
  } = input;

  const windowLines =
    rolling_window.length === 0
      ? "(empty — call just started or no speech detected)"
      : rolling_window.map(formatUtterance).join("\n");

  const founderPct = Math.round(speaker_time_stats.founder_ratio * 100);
  const prospectPct = 100 - founderPct;

  const recentNudgesBlock =
    recent_nudges.length === 0
      ? "(none in the last two minutes)"
      : recent_nudges
          .map(
            (n) =>
              `- [${formatTimestamp(n.fired_at)}] ${n.rule}: "${n.text}"`,
          )
          .join("\n");

  return `<founder_context>
product: ${founder_context.product}
goal_for_call: ${founder_context.goal_for_call}${
    founder_context.hypothesis
      ? `\nhypothesis_being_tested: ${founder_context.hypothesis}`
      : ""
  }
</founder_context>

<speaker_time_stats>
founder: ${founderPct}% (${Math.round(speaker_time_stats.founder_seconds)}s)
prospect: ${prospectPct}% (${Math.round(speaker_time_stats.prospect_seconds)}s)
seconds_since_last_prospect_turn: ${Math.round(
    speaker_time_stats.seconds_since_last_prospect_turn,
  )}
</speaker_time_stats>

<recent_nudges_fired>
${recentNudgesBlock}
</recent_nudges_fired>

<rolling_window>
${windowLines}
</rolling_window>

Return exactly one JSON value: null, or a single nudge object conforming to the output contract in the system prompt. Do not wrap in markdown. Do not add commentary.`;
}
