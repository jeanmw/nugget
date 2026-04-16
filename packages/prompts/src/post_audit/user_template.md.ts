/**
 * Post-audit user-message template.
 *
 * See `docs/PROMPTS.md` for the editing workflow. Pure function: deterministic
 * for a given input. Called once per call, after transcription is finalized.
 */

import type { AuditUserMessageInput, Utterance } from "../types.js";

function formatTimestamp(seconds: number): string {
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = Math.floor(seconds % 60);
  const pad = (n: number): string => n.toString().padStart(2, "0");
  return h > 0 ? `${pad(h)}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
}

function formatUtterance(u: Utterance): string {
  const ts = formatTimestamp(u.t_start);
  const speaker = u.speaker.toUpperCase();
  return `[${ts}] ${speaker}: ${u.text}`;
}

export function buildAuditUserMessage(input: AuditUserMessageInput): string {
  const { transcript, founder_context, live_nudges_fired, duration_seconds } =
    input;

  const transcriptBlock =
    transcript.length === 0
      ? "(empty transcript — nothing to audit)"
      : transcript.map(formatUtterance).join("\n");

  const nudgesBlock =
    live_nudges_fired.length === 0
      ? "(no live nudges fired)"
      : live_nudges_fired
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

<call_metadata>
duration: ${formatTimestamp(duration_seconds)} (${Math.round(duration_seconds)}s)
utterances: ${transcript.length}
</call_metadata>

<live_nudges_fired>
${nudgesBlock}
</live_nudges_fired>

<transcript>
${transcriptBlock}
</transcript>

Return STRICT JSON conforming to the post-audit output contract in the system prompt. Every flagged_moment must cite a verbatim transcript quote and include a counter_interpretation. No prose outside the JSON.`;
}
