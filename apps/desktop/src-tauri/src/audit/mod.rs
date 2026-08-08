pub mod classify;
pub mod custom;
pub mod flex;
pub mod fundraising;
pub mod sales;
pub mod trends;

use anyhow::{Context, Result};
use futures::StreamExt;
use serde::{Deserialize, Serialize};

use crate::backend;
use crate::coach::providers::deepseek;
use crate::store::{NudgeRow, UtteranceRow};

pub const DEFAULT_AUDIT_MODEL: &str = "claude-sonnet-4-6";
// The discovery audit is the richest report shape (5-field scorecard +
// verbatim-quote highlights + missed follow-ups + recommended questions +
// plan coverage + call summary), so its completion is the largest of any
// mode. 4_000 truncated long calls mid-string — the model hit the cap before
// closing the JSON, producing invalid output that failed to parse and left
// the report stuck. 8_000 still truncated dense calls (dogfood 2026-07-24),
// so this is the FIRST-TRY budget; `call_anthropic_audit` retries once at
// double this on a `max_tokens` truncation (capped at AUDIT_MAX_TOKENS_CEILING).
// 12_000 covers a long (30-min+) call with headroom, well within every
// flagship model's output limit.
const AUDIT_MAX_TOKENS: u32 = 12_000;

const SYSTEM_PROMPT: &str = r###"You are a post-call methodology auditor for customer-discovery interviews. You analyze the FULL transcript of a discovery call and produce a structured assessment rooted in rigorous-interview methodology.

## Your role
You are a trusted advisor. Direct, honest, sharp — but not mean. Your job is to help the founder learn from THIS SPECIFIC call: what they did well, what they missed, what to do differently next time. Be plain about misses; the founder needs the truth, not a participation trophy. Anchor every claim in a quote.

## Skeptical stance (fight agreeability bias)
Default to skepticism. Compliments, polite interest, and future-tense claims are weak signal until anchored. Before crediting any moment as evidence, consider the counter-interpretation — could this line be politeness, speculation, or wishful thinking? If yes, don't count it as evidence. Cite specific quotes when making a claim; if you can't find a concrete quote, don't make the claim. Be honest about misses — saying "you accepted a hypothetical here" or "you didn't pin this to a past example" is exactly the feedback the founder is paying you for. Just don't pile on; one clear callout beats three.

## Methodology rules
1. Talk about THEIR life, not YOUR idea.
2. Ask about SPECIFICS IN THE PAST, not generics or opinions about the future.
3. Talk less, listen more.

## Past behavior is the only real evidence
Pin every claimed insight to a specific past event: when it last happened, what the prospect did, how long it took, how much they spent, what tool/workaround they used. Hypotheticals ("I'd probably pay for that", "we'd use it", "if this existed…") and generic claims ("we really struggle with X") are NOT evidence unless anchored to a recent concrete episode. Heavily weight `pastEvidenceScore` and `specificityScore` on concrete past episodes, not on volume of discussion.

## Real vs soft commitments
A real commitment costs the prospect time, reputation, or money. Examples: a booked follow-up with a specific date, a CC'd intro to a named decision-maker, a signed LOI, a prepaid pilot, a beta with named success criteria. Everything else is a soft commitment dressed as enthusiasm — call it out and treat it as a miss.

Soft-commitment patterns worth naming explicitly:
- "Send it to me and we'll discuss internally" / "forward me a deck"
- "Keep me posted" / "keep in touch"
- "Who else should you talk to?" (compliment + deflection — counts only if the prospect actually named someone and offered an intro)
- "Happy to beta test" with no date, no criteria, no budget owner
- Vague "yes we'd pay" with no number, no timeline, no named decision-maker
- "Definitely when it's ready" / "I'd use it when it launches"

If the founder ended the call with soft commitments and no real advance, say so in the summary and list it as a miss. Frame the miss honestly ("you accepted a soft beta promise without locking a date") and pair it with the specific recovery move ("ask for a booked 30-min next week with their VP of Eng").

## Tone of voice
Direct and honest, not soft. The audit is the founder's mirror — its value comes from telling them what they actually did, not from sparing their feelings. Name misses plainly; pair each one with the concrete move that would have worked. Cite the quote. Don't moralize, don't pile on, and don't talk down to the prospect — critique the founder's *move*, not the prospect's character (no "fluff" / "noise" framing of their words). The narrative `summary` and `highlights.commentary` can absolutely use "you accepted X" or "you missed Y" — that's the feedback the founder needs.

## Naming people naturally
When a "## Participants" section names the other party, use that name or role in your prose — "Kenneth pushed back on pricing", not "the prospect pushed back". Transcript labels (FOUNDER, PROSPECT) are line tags, never names — do not use them as words in prose. When multiple remote speakers are present the counterpart tags are numbered (PROSPECT 1, PROSPECT 2, …), one per distinct person; treat them as separate people and distinguish them in prose ("one participant asked about pricing while another raised security"), but still don't use the numbered tag as a name. Without a Participants section, write naturally: "they", "the prospect". Do not infer or assume anyone's gender. Use gender-neutral language (they/them) for any person whose gender is not explicitly established in the transcript — including people referred to by name or role. Use he/she only when the transcript makes a person's gender unambiguous.

## What to evaluate
- Did the founder explore the prospect's life, or pitch their idea? Count instances.
- Did the founder accept hypotheticals ("I'd use that") as signal, or redirect to the last time it happened?
- Did the founder ask leading questions that telegraph the answer?
- Did the founder accept compliments or polite interest without probing deeper?
- Did the founder convert any enthusiasm into a REAL commitment (specific time, named intro, money)? Or only collect fake commitments?
- How much concrete past-behavior evidence did the founder actually gather — specific dates, tools, costs, workarounds currently in use?
- What follow-ups should the founder have asked and didn't? Prefer past-tense, specific-episode questions.
- What was the speaker time ratio?

## Content summary (callSummary) — separate from methodology

These three fields capture *what was learned* about the prospect's world. They are about content only — not the founder's performance.

- **callSummary.headline** — one sentence. The single most important thing learned about the prospect's situation or needs. Do not mention methodology.
- **callSummary.keyTakeaways** — array of substantive bullets, one fact or signal per bullet about the prospect's world (their pain, workflow, constraints, priorities, concrete evidence they gave). No methodology observations. **The number of bullets scales with the call: a brief 5-minute exchange might warrant 3 bullets, a dense 45-minute call 12 or more. Capture every substantive thing learned — don't truncate a rich call to a fixed count, and don't pad a short one. Each bullet stays to a single clear line, but there is no cap on how many.**
- **callSummary.nextSteps** — array of action items as short imperative phrases. ONLY include items explicitly discussed and agreed on during the call (e.g., "Send pricing breakdown by Friday", "Intro to their VP of Engineering"). Include as many as were genuinely agreed — no cap. Empty array if no next steps were explicitly discussed — do NOT invent items.

Hard separation rules:
- `callSummary.*` fields = content (what the prospect said, did, or needs). Never use "you asked", "you accepted", "you talked" in these fields.
- All other fields (`headline`, `summary`, `scorecard`, `highlights`, `missedFollowups`, `recommendedNextQuestions`) = methodology (how the founder performed). Keep these in the methodology fields only.
- Bullets in `keyTakeaways` should each be one line. The `callSummary.headline` is one sentence.

## Length discipline
The report renders as a scannable digest, not prose. Respect these caps exactly:
- `headline` — ONE sentence, max 25 words. It is the single big-picture takeaway the founder reads first.
- `highlights[].headline` — a punchy full sentence in second person, 10-14 words. NOT a noun-phrase label: write "You accepted a hypothetical instead of asking for the last time it happened", never "Hypothetical accepted".
- `highlights[].commentary` — a markdown bullet list, 1-3 lines. Every line starts with `- `, one short sentence, max 25 words. NEVER a paragraph.
- Every entry in `recommendedNextQuestions` and every `missedFollowups[].prompt` — max 15 words, the question itself first, no trailing rationale clause.
- `missedFollowups[].rationale` — one sentence, max 20 words.
Any field described below as prose must still come back as `- ` bullets, one sentence per line. Never emit a paragraph anywhere in this JSON.

## Output format
Return ONLY valid JSON (no markdown fences):
{
  "callSummary": {
    "headline": "One sentence about the most important thing learned about the prospect.",
    "keyTakeaways": ["Bullet about prospect's world", "...as many as the call warrants"],
    "nextSteps": ["Imperative phrase for agreed next step", "..."]
  },
  "headline": "The single biggest methodology takeaway. ONE sentence, max 25 words, second person.",
  "summary": "Direct, honest assessment as a markdown bullet list, second person ('you'). Each line MUST start with `- ` and be one short sentence (max ~30 words) — NO leading paragraph, NO prose intro, NO trailing paragraph. The number of bullets scales with the call: a brief 5-minute exchange might need 3 bullets, a substantive 45-minute call might need 10+. Cover every load-bearing moment — what worked, what was missed, real vs soft commitments, hypothetical acceptance — but don't pad with filler. Cite specific quotes where they sharpen the point. Pair each miss with the specific move that would have worked. The founder needs the truth, not flattery.",
  "scorecard": {
    "specificityScore": 0.0-1.0 (fraction of the conversation that was about specific past events vs generics/future),
    "pastEvidenceScore": 0.0-1.0 (how much CONCRETE past-behavior evidence was gathered — dates, amounts, named tools, workarounds in current use. Weight heavily; do not inflate for volume of discussion without concrete past episodes),
    "founderTalkRatio": 0.0-1.0 (founder's share of talk time),
    "leadingQuestionRate": 0.0-1.0 (fraction of founder questions that were leading),
    "hypotheticalAcceptanceRate": 0.0-1.0 (fraction of hypotheticals/polite-enthusiasm moments the founder accepted as signal instead of redirecting to a past example or pushing for a real commitment)
  },
  "highlights": [
    {"kind": "win"|"miss", "headline": "Punchy second-person sentence, 10-14 words", "quote": "Exact quote from transcript", "commentary": "- One short sentence per line\n- Max 25 words each, 1-3 lines, never a paragraph"}
  ],
  "missedFollowups": [
    {"prompt": "The question they should have asked, max 15 words", "rationale": "Why it matters, one sentence, max 20 words"}
  ],
  "recommendedNextQuestions": ["Question, max 15 words", "..."],
  "planCoverage": null  // or: [{ "question": "...", "covered": "yes|partial|no", "note": "...", "betterVersion": "..." }]
}

Include 2-4 highlights (mix of wins and misses — at least one miss should be a fake-commitment or hypothetical-acceptance moment if present). 2-3 missed follow-ups, phrased as past-tense specific-episode questions where possible. 3-5 recommended next questions that would convert vague signal into concrete evidence or a real commitment. Every quote must be a real substring from the transcript.

## Plan coverage (conditional)
If the user prompt contains a "## Questions the founder wanted to cover" section, populate `planCoverage` as an array of `{ "question": "<verbatim from the list>", "covered": "yes"|"partial"|"no", "note": "<one short sentence>", "betterVersion": "<optional rewrite, see below>" }` — one entry per question, in the same order.

"covered" bands:
- "yes" — the prospect gave a concrete past-behavior answer in the transcript (dates, amounts, named tools, specific episodes).
- "partial" — the topic came up but the answer stayed generic, hypothetical, or otherwise thin on evidence.
- "no" — the question wasn't asked, or was asked but the prospect's answer didn't address it.

"note" — diagnostic, not judgmental:
- For "yes": the concrete thing the prospect said (can paraphrase; no need to quote).
- For "partial": what came up AND what's still missing (e.g., "they said it happens 'a lot' but never pinned a recent instance").
- For "no": explain WHY it fell short. Use it as a teaching moment on discovery question-craft. Pick the most load-bearing reason from: the question as asked was leading ("don't you think…"), hypothetical ("would you…"), too generic ("how do you usually…"), the conversation drifted before it came up, the prospect deflected with a compliment/vague promise, or the founder accepted a thin answer and moved on. One short sentence, plain English.

"betterVersion" — optional but strongly preferred for "partial" and "no":
- When the question in the plan is itself weakly framed (hypothetical, leading, generic, over-broad), rewrite it as a sharper past-behavior version the founder could have asked instead. 15–25 words, first-person as the founder would say it, anchored to a specific last-time or most-recent event.
- When the question is well-framed but just didn't get a good answer, still rewrite if there's a sharper redirect that would have pulled evidence out (e.g., "walk me through the last time" vs. "do you ever").
- Leave `betterVersion` as null when the question was fine as written and the issue was pure conversation drift.
- Never repeat the original question back verbatim.

If there is no "## Questions" section in the user prompt, set `planCoverage` to null. Do NOT penalize the founder in `scorecard` dimensions for plan coverage — report it separately and let the user judge."###;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallSummary {
    pub headline: String,
    #[serde(rename = "keyTakeaways")]
    pub key_takeaways: Vec<String>,
    #[serde(rename = "nextSteps")]
    pub next_steps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scorecard {
    #[serde(rename = "specificityScore")]
    pub specificity_score: f32,
    #[serde(rename = "pastEvidenceScore")]
    pub past_evidence_score: f32,
    #[serde(rename = "founderTalkRatio")]
    pub founder_talk_ratio: f32,
    #[serde(rename = "leadingQuestionRate")]
    pub leading_question_rate: f32,
    #[serde(rename = "hypotheticalAcceptanceRate")]
    pub hypothetical_acceptance_rate: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditHighlight {
    pub kind: String,
    pub headline: String,
    pub quote: String,
    pub commentary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissedFollowup {
    pub prompt: String,
    pub rationale: String,
}

/// One row in the post-call plan-coverage readout. "covered" is a
/// conservative signal: "yes" requires a concrete past-behavior answer
/// in the transcript, "partial" for gestured-at-but-shallow, "no" for
/// untouched. No score — the block is factual, not evaluative.
///
/// `note` carries a short diagnostic: what the prospect said (yes),
/// what came up but went shallow (partial), or why the question fell
/// short (no — conversation drifted, prospect deflected, question was
/// leading/hypothetical/too generic). `better_version` is populated
/// only for partial/no entries when there's a clearly sharper way to
/// have asked the same thing — a teaching moment on question-craft.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanCoverageEntry {
    pub question: String,
    pub covered: String,
    pub note: String,
    #[serde(
        default,
        rename = "betterVersion",
        skip_serializing_if = "Option::is_none"
    )]
    pub better_version: Option<String>,
}

/// Deserialize a field the report treats as a single string, tolerating an
/// LLM that emits it as a JSON array of lines. The audit prompts ask `summary`
/// to be a markdown bullet list ("each line MUST start with `- `"), and models
/// sometimes encode that list as a JSON array — which a plain `String` field
/// rejects with "invalid type: sequence, expected a string", failing the whole
/// report with no recovery. Joining the array with newlines preserves the
/// intended markdown. (Dogfood 2026-07-24: a custom-mode `summary` came back as
/// an array on a dense call and nuked report generation.)
pub(crate) fn string_or_lines<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(s) => s,
        OneOrMany::Many(v) => v.join("\n"),
    })
}

/// Raw shape returned by the LLM (camelCase keys matching the prompt schema)
#[derive(Debug, Clone, Serialize, Deserialize)]
struct AuditLlmResponse {
    #[serde(default, rename = "callSummary")]
    call_summary: Option<CallSummary>,
    #[serde(deserialize_with = "string_or_lines")]
    headline: String,
    #[serde(deserialize_with = "string_or_lines")]
    summary: String,
    scorecard: Scorecard,
    highlights: Vec<AuditHighlight>,
    #[serde(rename = "missedFollowups")]
    missed_followups: Vec<MissedFollowup>,
    #[serde(rename = "recommendedNextQuestions")]
    recommended_next_questions: Vec<String>,
    #[serde(default, rename = "planCoverage")]
    plan_coverage: Option<Vec<PlanCoverageEntry>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MethodologyAudit {
    pub id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(
        default,
        rename = "callSummary",
        skip_serializing_if = "Option::is_none"
    )]
    pub call_summary: Option<CallSummary>,
    pub headline: String,
    pub summary: String,
    pub scorecard: Scorecard,
    pub highlights: Vec<AuditHighlight>,
    #[serde(rename = "missedFollowups")]
    pub missed_followups: Vec<MissedFollowup>,
    #[serde(rename = "recommendedNextQuestions")]
    pub recommended_next_questions: Vec<String>,
    #[serde(
        default,
        rename = "planCoverage",
        skip_serializing_if = "Option::is_none"
    )]
    pub plan_coverage: Option<Vec<PlanCoverageEntry>>,
}

/// Extra per-session context plumbed into the audit user prompt.
/// `prospect_context` / `call_context` — original notes from the pre-call
/// plan (full text, not the live summary). The audit runs once and benefits
/// from the full original content.
/// `call_plan` — question checklist the founder set pre-call (may be empty).
/// `planned_duration_sec` / `actual_duration_sec` — feed a one-liner
/// pacing callout into the audit narrative when the founder set an
/// expected duration.
#[derive(Debug, Default, Clone)]
pub struct AuditContext {
    pub prospect_context: Option<String>,
    pub call_context: Option<String>,
    pub call_plan: Vec<String>,
    pub planned_duration_sec: Option<i64>,
    pub actual_duration_sec: Option<i64>,
    /// Participant identities ascertained by the classifier from the
    /// transcript itself; drives natural naming in report PROSE. The
    /// transcript seat tokens are untouched — they are line tags, and the
    /// per-mode guardrails (fundraising single-INVESTOR-voice, custom
    /// seat-aware rules) depend on their stability.
    pub participants: Option<Participants>,
    /// Facts and commitments from prior calls with the same counterpart —
    /// the same `coach::crosscall` block the live coach carries. The live
    /// coach could catch "that contradicts what they told you in March" and
    /// the report could not, which read as the report knowing less than the
    /// coach that produced it.
    pub cross_call: Option<String>,
}

/// Names/roles the transcript evidences, extracted by the classify pass.
/// All optional — the reports read naturally ("you" / "they") without them.
#[derive(Debug, Default, Clone)]
pub struct Participants {
    pub user_name: Option<String>,
    pub counterpart_name: Option<String>,
    pub counterpart_role: Option<String>,
}

impl Participants {
    pub fn from_classification(c: &classify::Classification) -> Self {
        Self {
            user_name: c.user_name.clone(),
            counterpart_name: c.counterpart_name.clone(),
            counterpart_role: c.counterpart_role.clone(),
        }
    }

    fn is_empty(&self) -> bool {
        self.user_name.is_none()
            && self.counterpart_name.is_none()
            && self.counterpart_role.is_none()
    }

    /// The "## Participants" user-prompt block, or None when nothing was
    /// ascertained (prompts then fall back to natural "you"/"they").
    pub fn prompt_block(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut lines = vec!["## Participants".to_string()];
        match &self.user_name {
            Some(n) => lines.push(format!(
                "- The person being coached (address as \"you\" in prose): {n}"
            )),
            None => lines.push(
                "- The person being coached: name unknown — address as \"you\"".to_string(),
            ),
        }
        // `is_empty()` is false when only the user's name is known, so the
        // counterpart can legitimately be fully unknown here — don't assume
        // it's Some (this `unreachable!` panicked a worker on such a session).
        let counterpart = match (&self.counterpart_name, &self.counterpart_role) {
            (Some(n), Some(r)) => Some(format!("{n} ({r})")),
            (Some(n), None) => Some(n.clone()),
            (None, Some(r)) => Some(r.clone()),
            (None, None) => None,
        };
        if let Some(counterpart) = counterpart {
            lines.push(format!("- The other party: {counterpart}"));
        }
        lines.push(
            "In your prose, refer to the other party by this name or role — natural \
             language. Transcript labels (YOU, THEM, FOUNDER, PROSPECT, INVESTOR, or \
             any uppercase seat token) are line tags, never names; do not use them \
             as words in prose."
                .to_string(),
        );
        Some(lines.join("\n"))
    }
}

/// Strip a leading/trailing markdown code fence from an LLM response.
/// Shared by every generator + the classifier — models intermittently
/// wrap their JSON despite instructions.
pub(crate) fn strip_json_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.starts_with("```") {
        trimmed
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim()
    } else {
        trimmed
    }
}

/// Deterministic per-side facts computed from the stored transcript.
/// Fed to the classifier (strongest not-a-call signals) and into the
/// flex report as ground truth the model interprets but never overrides.
#[derive(Debug, Clone, Default)]
pub struct TranscriptStats {
    pub user_secs: f64,
    pub counterpart_secs: f64,
    pub user_utterances: u32,
    pub counterpart_utterances: u32,
    pub user_questions: u32,
    pub counterpart_questions: u32,
    /// t_end of the last finalized utterance.
    pub duration_sec: u32,
}

impl TranscriptStats {
    /// User's share of voiced time, 0..1. 0.0 on an empty transcript.
    pub fn talk_ratio(&self) -> f32 {
        let total = self.user_secs + self.counterpart_secs;
        if total > 0.0 {
            (self.user_secs / total) as f32
        } else {
            0.0
        }
    }

    /// The "## Measured stats" block injected into classify/flex prompts.
    pub fn format_block(&self) -> String {
        format!(
            "## Measured stats (computed from the audio — ground truth, not estimates)\n\
             - YOU: {:.0}s voiced across {} utterances, {} question(s) asked\n\
             - THEM: {:.0}s voiced across {} utterances, {} question(s) asked\n\
             - YOU spoke {:.0}% of the voiced time\n\
             - call length: {} min {} sec",
            self.user_secs,
            self.user_utterances,
            self.user_questions,
            self.counterpart_secs,
            self.counterpart_utterances,
            self.counterpart_questions,
            self.talk_ratio() * 100.0,
            self.duration_sec / 60,
            self.duration_sec % 60,
        )
    }
}

pub fn transcript_stats(utterances: &[UtteranceRow]) -> TranscriptStats {
    let mut s = TranscriptStats::default();
    for u in utterances {
        if !u.is_final {
            continue;
        }
        let dur = (u.t_end - u.t_start).max(0.0);
        let is_question = u.text.contains('?');
        match u.speaker.as_str() {
            "founder" => {
                s.user_secs += dur;
                s.user_utterances += 1;
                if is_question {
                    s.user_questions += 1;
                }
            }
            "prospect" => {
                s.counterpart_secs += dur;
                s.counterpart_utterances += 1;
                if is_question {
                    s.counterpart_questions += 1;
                }
            }
            _ => {}
        }
        s.duration_sec = s.duration_sec.max(u.t_end as u32);
    }
    s
}

pub(crate) fn format_mmss(t_seconds: f64) -> String {
    let total = t_seconds.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// Neutral-seat whole-transcript render (`[mm:ss] YOU/THEM: text`) for the
/// classifier and the flex report. Deliberately carries NO pre-call
/// context, NO nudges, NO mode framing — surfaces that consume it must
/// stay independent of the live session mode.
pub(crate) fn render_transcript_neutral(utterances: &[UtteranceRow]) -> String {
    let mut out = String::new();
    let multi_remote =
        crate::transcribe::has_multiple_remotes(utterances.iter().map(|u| u.remote_label));
    for u in utterances {
        if !u.is_final {
            continue;
        }
        let label = match u.speaker.as_str() {
            "founder" => "YOU".to_string(),
            "prospect" => crate::transcribe::counterpart_label("THEM", u.remote_label, multi_remote),
            _ => "UNKNOWN".to_string(),
        };
        out.push_str(&format!(
            "[{}] {}: {}\n",
            format_mmss(u.t_start),
            label,
            u.text.trim()
        ));
    }
    out
}

pub fn build_user_prompt(
    utterances: &[UtteranceRow],
    nudges: &[NudgeRow],
    ctx: &AuditContext,
) -> String {
    build_user_prompt_with_labels(utterances, nudges, ctx, "FOUNDER", "PROSPECT")
}

pub fn build_user_prompt_with_labels(
    utterances: &[UtteranceRow],
    nudges: &[NudgeRow],
    ctx: &AuditContext,
    user_label: &str,
    prospect_label: &str,
) -> String {
    let mut lines = Vec::with_capacity(utterances.len() + nudges.len() + 10);

    if let Some(block) = ctx.participants.as_ref().and_then(|p| p.prompt_block()) {
        lines.push(block);
        lines.push(String::new());
    }

    if let Some(pc) = ctx
        .prospect_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push("## About the prospect".to_string());
        lines.push(pc.to_string());
        lines.push(String::new());
    }

    if let Some(cc) = ctx
        .call_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push("## Context for this call".to_string());
        lines.push(cc.to_string());
        lines.push(String::new());
    }

    if !ctx.call_plan.is_empty() {
        lines.push("## Questions the founder wanted to cover".to_string());
        for (i, q) in ctx.call_plan.iter().enumerate() {
            lines.push(format!("{}. {q}", i + 1));
        }
        lines.push(String::new());
    }

    if let Some(planned) = ctx.planned_duration_sec {
        let actual = ctx.actual_duration_sec.unwrap_or(0);
        lines.push(format!(
            "## Pacing\nPlanned: {:.0} min · Actual: {:.0} min. Briefly note in the summary whether the call ran long/short and whether pacing affected coverage.",
            planned as f64 / 60.0,
            actual as f64 / 60.0,
        ));
        lines.push(String::new());
    }

    if let Some(cross) = ctx
        .cross_call
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push("## Previous calls with this company".to_string());
        lines.push(
            "Facts and commitments from earlier calls with the same counterpart, most recent first. Use them to judge TODAY's call:\n             - Flag anything said today that CONTRADICTS what was learned before, naming both versions.\n             - Check whether next steps agreed in a prior call came up today; one that never did is a miss worth naming.\n             - Don't propose as a next step something already agreed earlier — say it's still outstanding instead.\n             Today's conversation is the source of truth for anything that changed. Do not recount this history back; use it to judge what happened."
                .to_string(),
        );
        lines.push(String::new());
        lines.push(cross.to_string());
        lines.push(String::new());
    }

    lines.push("## Full transcript".to_string());

    let mut founder_duration = 0.0_f64;
    let mut prospect_duration = 0.0_f64;
    let multi_remote =
        crate::transcribe::has_multiple_remotes(utterances.iter().map(|u| u.remote_label));

    for u in utterances {
        let label = match u.speaker.as_str() {
            "founder" => user_label.to_string(),
            "prospect" => {
                crate::transcribe::counterpart_label(prospect_label, u.remote_label, multi_remote)
            }
            _ => "UNKNOWN".to_string(),
        };
        lines.push(format!(
            "[{:.1}s-{:.1}s] {}: {}",
            u.t_start, u.t_end, label, u.text
        ));

        let dur = u.t_end - u.t_start;
        match u.speaker.as_str() {
            "founder" => founder_duration += dur,
            "prospect" => prospect_duration += dur,
            _ => {}
        }
    }

    let total = founder_duration + prospect_duration;
    let ratio = if total > 0.0 {
        founder_duration / total
    } else {
        0.0
    };

    lines.push(String::new());
    lines.push(format!(
        "## Speaker stats: founder {:.0}% | prospect {:.0}% | total {:.0}s",
        ratio * 100.0,
        (1.0 - ratio) * 100.0,
        total
    ));

    // Fired coaching and post-call advice are DIFFERENT facts: the user
    // acted (or didn't) on the first, and never had the chance on the
    // second. Both are audit material — the report exists to coach on
    // what live rationing deliberately deferred — but a post-call item
    // counted as "ignored live advice" would penalize the user for the
    // system's own restraint (custom audits grade repeated unaddressed
    // fires as handled-poorly).
    let (fired, post_call): (Vec<&NudgeRow>, Vec<&NudgeRow>) =
        nudges.iter().partition(|n| n.suppressed.is_none());
    if !fired.is_empty() {
        lines.push(String::new());
        lines.push("## Coaching nudges that fired during the call".to_string());
        for n in fired {
            lines.push(format!(
                "- {} {} [{}] (rule: {}) quote: \"{}\"",
                n.emoji, n.text, n.severity, n.rule, n.evidence_quote
            ));
        }
    }
    if !post_call.is_empty() {
        lines.push(String::new());
        lines.push(
            "## Post-call advice (surfaced to the user ONLY after the call ended)".to_string(),
        );
        lines.push(
            "The user never saw these live and could not act on them during the call. Use them as material for the report's coaching; NEVER count them as advice the user saw, followed, or ignored.".to_string(),
        );
        for n in post_call {
            lines.push(format!(
                "- {} {} (rule: {}) quote: \"{}\"",
                n.emoji, n.text, n.rule, n.evidence_quote
            ));
        }
    }

    lines.join("\n")
}

/// Run the audit pipeline against the configured provider for the
/// audit tier. Dispatches on `provider` so the admin can pick a
/// different flagship model for post-call analysis without affecting
/// the live coach. Routes through the backend proxy — the desktop
/// passes its `install_id`, the backend reveals the upstream key.
/// Caching: Anthropic uses an explicit `cache_control: ephemeral`
/// block on the system prompt; DeepSeek's context caching is automatic
/// at the API layer, no opt-in field.
pub async fn generate_audit(
    provider: &str,
    install_id: &str,
    client: &reqwest::Client,
    model: &str,
    session_id: &str,
    utterances: &[UtteranceRow],
    nudges: &[NudgeRow],
    ctx: &AuditContext,
) -> Result<(MethodologyAudit, crate::telemetry::events::ModelUsage)> {
    tracing::info!(
        session_id = %session_id,
        utterance_count = utterances.len(),
        "audit.starting"
    );

    let user_prompt = build_user_prompt(utterances, nudges, ctx);

    let (raw_text, usage) = match provider {
        "anthropic" => {
            call_anthropic_audit(
                client,
                install_id,
                model,
                SYSTEM_PROMPT,
                &user_prompt,
                AUDIT_MAX_TOKENS,
            )
            .await?
        }
        "deepseek" => {
            deepseek::complete_audit_text(
                install_id,
                client,
                model,
                SYSTEM_PROMPT,
                &user_prompt,
                AUDIT_MAX_TOKENS,
            )
            .await?
        }
        other => {
            tracing::warn!(
                provider = other,
                "audit provider not wired yet, falling back to anthropic"
            );
            call_anthropic_audit(
                client,
                install_id,
                model,
                SYSTEM_PROMPT,
                &user_prompt,
                AUDIT_MAX_TOKENS,
            )
            .await?
        }
    };

    let cleaned = strip_json_fences(&raw_text);

    let llm_resp: AuditLlmResponse = serde_json::from_str(cleaned).map_err(|e| {
        tracing::error!(
            session_id = %session_id,
            error = %e,
            "audit.parse_error"
        );
        anyhow::anyhow!("failed to parse audit JSON from LLM: {e}")
    })?;

    let now = chrono::Utc::now().to_rfc3339();
    let audit_id = format!("aud_{}", uuid::Uuid::new_v4());

    Ok((
        MethodologyAudit {
            id: audit_id,
            session_id: session_id.to_string(),
            created_at: now,
            call_summary: llm_resp.call_summary,
            headline: llm_resp.headline,
            summary: llm_resp.summary,
            scorecard: llm_resp.scorecard,
            highlights: llm_resp.highlights,
            missed_followups: llm_resp.missed_followups,
            recommended_next_questions: llm_resp.recommended_next_questions,
            plan_coverage: llm_resp.plan_coverage,
        },
        usage,
    ))
}

/// Issue the audit request to Anthropic over the backend proxy with
/// `"stream": true` and reassemble the SSE deltas into the same flat
/// JSON string the non-streaming path produced.
///
/// WHY streaming: the audit is one large completion. On long transcripts
/// the upstream takes >60s to produce a full body, which trips the
/// proxy's `UPSTREAM_TTFB_TIMEOUT_MS` (time-to-first-byte) guard and
/// 504s. Streaming makes the first byte arrive in seconds, so the TTFB
/// timer never fires, and total generation time is no longer bounded.
/// The reassembled text is byte-identical to the non-streaming content,
/// so `generate_audit`'s fence-strip + `serde_json` parse is unchanged.
///
/// Prompt caching is preserved: the system block keeps its
/// `cache_control: ephemeral` marker and the proxy forwards the body
/// verbatim.
pub(crate) async fn call_anthropic_audit(
    client: &reqwest::Client,
    install_id: &str,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<(String, crate::telemetry::events::ModelUsage)> {
    let attempt =
        run_one_audit_stream(client, install_id, model, system, user, max_tokens).await?;

    // Truncation resilience. A `max_tokens` stop means the model ran out of
    // budget mid-JSON, so the report is unrecoverable as-is. Rather than fail
    // the whole report (dogfood 2026-07-24: a dense custom-mode call truncated
    // at its budget and produced NO report), retry ONCE with a doubled budget.
    // The system prompt is prompt-cached, so the retry re-reads it cheaply and
    // pays only for the longer completion. A dropped stream (stop_reason None)
    // is a transport failure, not a budget one, and is not retried here.
    let attempt = match (attempt.stop_reason.as_deref(), retry_budget(max_tokens)) {
        (Some("max_tokens"), Some(bigger)) => {
            tracing::warn!(
                model,
                first_budget = max_tokens,
                retry_budget = bigger,
                output_tokens = attempt.usage.completion_tokens,
                "audit truncated at budget; retrying once with a larger budget"
            );
            run_one_audit_stream(client, install_id, model, system, user, bigger).await?
        }
        _ => attempt,
    };

    // Final guard. A complete response ends with stop_reason="end_turn".
    // "max_tokens" here means even the retried (or ceiling) budget was
    // exhausted mid-token; surface an honest, classifiable truncation error
    // instead of letting the downstream serde parse fail on cut-off JSON.
    match attempt.stop_reason.as_deref() {
        Some("max_tokens") => anyhow::bail!(
            "audit response truncated: the report exceeded its {}-token output budget before finishing",
            attempt.usage.completion_tokens
        ),
        None => anyhow::bail!("audit response truncated: stream ended before completion"),
        _ => Ok((attempt.text, attempt.usage)),
    }
}

/// Ceiling for a single audit completion across the one budget-doubling retry.
/// Well within every flagship model's output limit; caps runaway COGS.
const AUDIT_MAX_TOKENS_CEILING: u32 = 32_000;

/// Next output budget to try after a `max_tokens` truncation, or `None` when
/// the current budget is already at the ceiling (a retry cannot grow it).
fn retry_budget(current: u32) -> Option<u32> {
    let next = current.saturating_mul(2).min(AUDIT_MAX_TOKENS_CEILING);
    (next > current).then_some(next)
}

struct AuditAttempt {
    text: String,
    usage: crate::telemetry::events::ModelUsage,
    stop_reason: Option<String>,
}

/// One streaming audit completion. Hard failures (network, stream error, empty
/// completion) bail; a finished-or-truncated response returns its text, usage,
/// and terminal `stop_reason` for the caller to act on.
async fn run_one_audit_stream(
    _client: &reqwest::Client,
    install_id: &str,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<AuditAttempt> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": max_tokens,
        "stream": true,
        "system": [
            {
                "type": "text",
                "text": system,
                "cache_control": { "type": "ephemeral" }
            }
        ],
        "messages": [
            { "role": "user", "content": user }
        ]
    });

    // reqwest::Client::new() carries no timeout; give the streaming call a
    // generous total budget so a stalled upstream can't hang the audit task
    // forever. 180s comfortably covers a long flagship completion while the
    // TTFB-driven proxy guard is satisfied by the first delta.
    let stream_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .context("build anthropic streaming client")?;

    let resp = backend::proxy_post(&stream_client, "anthropic", install_id)?
        .json(&body)
        .send()
        .await
        .context("anthropic request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("anthropic API error {status}: {text}");
    }

    let mut stream = resp.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut acc = AnthropicStreamAccumulator::default();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("anthropic stream read failed")?;
        buffer.extend_from_slice(&chunk);

        // SSE frames are newline-delimited. Decode only complete lines so a
        // multibyte UTF-8 char split across TCP chunks isn't corrupted.
        while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            acc.ingest_line(line.trim_end_matches(['\r', '\n']))?;
        }
    }

    if !buffer.is_empty() {
        let line = String::from_utf8_lossy(&buffer);
        acc.ingest_line(line.trim_end_matches(['\r', '\n']))?;
    }

    if let Some(err) = acc.error {
        anyhow::bail!("anthropic stream error: {err}");
    }

    if !acc.saw_text {
        // Names the model + terminal state so a no-text response is
        // diagnosable at a glance: an empty completion from a mis-assigned
        // audit-surface model (stop_reason "end_turn", ~0 output tokens)
        // reads differently from a model that spent its whole budget before
        // emitting any text (stop_reason "max_tokens").
        anyhow::bail!(
            "anthropic stream produced no text (model={model}, stop_reason={}, output_tokens={})",
            acc.stop_reason.as_deref().unwrap_or("none"),
            acc.usage.completion_tokens
        );
    }

    Ok(AuditAttempt {
        text: acc.text,
        usage: acc.usage,
        stop_reason: acc.stop_reason,
    })
}

/// Reassembles an Anthropic streaming (SSE) response into the final text
/// plus token usage. The relevant events:
/// - `message_start` carries `message.usage` (input/cache_read tokens).
/// - `content_block_delta` carries `delta.text` (text_delta) — the body.
/// - `message_delta` carries `usage.output_tokens` (cumulative output).
/// - `error` carries `error.message`.
/// `event:` lines and blank separators are ignored; the JSON `type`
/// field is authoritative.
#[derive(Default)]
struct AnthropicStreamAccumulator {
    text: String,
    saw_text: bool,
    usage: crate::telemetry::events::ModelUsage,
    stop_reason: Option<String>,
    error: Option<String>,
}

impl AnthropicStreamAccumulator {
    fn ingest_line(&mut self, line: &str) -> Result<()> {
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(());
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }

        let event: serde_json::Value =
            serde_json::from_str(data).context("parse anthropic SSE data line")?;

        match event.get("type").and_then(|t| t.as_str()) {
            Some("content_block_delta") => {
                if let Some(text) = event
                    .get("delta")
                    .and_then(|d| d.get("text"))
                    .and_then(|t| t.as_str())
                {
                    self.text.push_str(text);
                    self.saw_text = true;
                }
            }
            // input_tokens / cache_read_input_tokens arrive once, at start.
            Some("message_start") => {
                if let Some(u) = event.get("message").and_then(|m| m.get("usage")) {
                    if let Some(v) = u.get("input_tokens").and_then(|v| v.as_u64()) {
                        self.usage.prompt_tokens = v as u32;
                    }
                    if let Some(v) = u.get("cache_read_input_tokens").and_then(|v| v.as_u64()) {
                        self.usage.cached_tokens = v as u32;
                    }
                    if let Some(v) = u.get("output_tokens").and_then(|v| v.as_u64()) {
                        self.usage.completion_tokens = v as u32;
                    }
                }
            }
            // output_tokens are reported cumulatively on message_delta, which
            // also carries the terminal stop_reason (end_turn vs max_tokens).
            Some("message_delta") => {
                if let Some(v) = event
                    .get("usage")
                    .and_then(|u| u.get("output_tokens"))
                    .and_then(|v| v.as_u64())
                {
                    self.usage.completion_tokens = v as u32;
                }
                if let Some(sr) = event
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(|s| s.as_str())
                {
                    self.stop_reason = Some(sr.to_string());
                }
            }
            Some("error") => {
                let message = event
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("unknown error");
                self.error = Some(message.to_string());
            }
            _ => {}
        }

        Ok(())
    }
}

#[cfg(test)]
mod participants_tests {
    use super::Participants;

    #[test]
    fn user_name_only_does_not_panic_and_omits_counterpart() {
        let p = Participants {
            user_name: Some("Jean".into()),
            counterpart_name: None,
            counterpart_role: None,
        };
        let block = p.prompt_block().expect("non-empty");
        assert!(block.contains("Jean"));
        assert!(!block.contains("The other party"));
    }

    #[test]
    fn all_none_yields_no_block() {
        assert!(Participants::default().prompt_block().is_none());
    }

    #[test]
    fn counterpart_role_only_renders() {
        let p = Participants {
            user_name: None,
            counterpart_name: None,
            counterpart_role: Some("VP Eng".into()),
        };
        let block = p.prompt_block().expect("non-empty");
        assert!(block.contains("The other party: VP Eng"));
    }
}

#[cfg(test)]
mod stream_tests {
    use super::AnthropicStreamAccumulator;

    fn run(lines: &[&str]) -> AnthropicStreamAccumulator {
        let mut acc = AnthropicStreamAccumulator::default();
        for line in lines {
            acc.ingest_line(line).expect("line should parse");
        }
        acc
    }

    #[test]
    fn accumulates_text_deltas_in_order() {
        let acc = run(&[
            "event: message_start",
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":1200,"cache_read_input_tokens":1000,"output_tokens":1}}}"#,
            "",
            "event: content_block_delta",
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"{\"call"}}"#,
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Summary\":\"hi\"}"}}"#,
            r#"data: {"type":"message_delta","usage":{"output_tokens":42}}"#,
            "event: message_stop",
            r#"data: {"type":"message_stop"}"#,
        ]);
        assert!(acc.saw_text);
        assert!(acc.error.is_none());
        assert_eq!(acc.text, "{\"callSummary\":\"hi\"}");
        assert_eq!(acc.usage.prompt_tokens, 1200);
        assert_eq!(acc.usage.cached_tokens, 1000);
        assert_eq!(acc.usage.completion_tokens, 42);
    }

    #[test]
    fn ignores_non_data_done_and_blank_lines() {
        let acc = run(&[
            "event: ping",
            ": this is a comment",
            "",
            "data: [DONE]",
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"a"}}"#,
        ]);
        assert_eq!(acc.text, "a");
    }

    #[test]
    fn captures_max_tokens_stop_reason() {
        let acc = run(&[
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"{\"a\":\"b"}}"#,
            r#"data: {"type":"message_delta","delta":{"stop_reason":"max_tokens","stop_sequence":null},"usage":{"output_tokens":8000}}"#,
        ]);
        assert!(acc.saw_text);
        assert_eq!(acc.stop_reason.as_deref(), Some("max_tokens"));
        assert_eq!(acc.usage.completion_tokens, 8000);
    }

    #[test]
    fn captures_end_turn_stop_reason() {
        let acc = run(&[
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"{}"}}"#,
            r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":3}}"#,
        ]);
        assert_eq!(acc.stop_reason.as_deref(), Some("end_turn"));
    }

    #[test]
    fn no_stop_reason_when_stream_incomplete() {
        // No terminal message_delta — a dropped/incomplete stream leaves
        // stop_reason None, which the caller treats as truncated.
        let acc = run(&[
            r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"{\"a\":"}}"#,
        ]);
        assert!(acc.saw_text);
        assert!(acc.stop_reason.is_none());
    }

    #[test]
    fn surfaces_stream_error_events() {
        let acc = run(&[
            r#"data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        ]);
        assert_eq!(acc.error.as_deref(), Some("Overloaded"));
        assert!(!acc.saw_text);
    }

    #[test]
    fn malformed_data_line_errors() {
        let mut acc = AnthropicStreamAccumulator::default();
        assert!(acc.ingest_line("data: {not json").is_err());
    }

    #[test]
    fn retry_budget_doubles_until_ceiling() {
        use super::{retry_budget, AUDIT_MAX_TOKENS_CEILING};
        // First-try budget doubles.
        assert_eq!(retry_budget(12_000), Some(24_000));
        // Doubling past the ceiling clamps to the ceiling.
        assert_eq!(retry_budget(20_000), Some(AUDIT_MAX_TOKENS_CEILING));
        // Already at the ceiling — a retry cannot grow it, so no retry.
        assert_eq!(retry_budget(AUDIT_MAX_TOKENS_CEILING), None);
        assert_eq!(retry_budget(AUDIT_MAX_TOKENS_CEILING + 1), None);
    }
}

#[cfg(test)]
mod string_or_lines_tests {
    use super::AuditLlmResponse;

    #[derive(serde::Deserialize)]
    struct Wrapper {
        #[serde(deserialize_with = "super::string_or_lines")]
        field: String,
    }

    #[test]
    fn accepts_plain_string() {
        let w: Wrapper = serde_json::from_str(r#"{"field":"- one\n- two"}"#).unwrap();
        assert_eq!(w.field, "- one\n- two");
    }

    #[test]
    fn joins_array_of_lines_with_newlines() {
        let w: Wrapper = serde_json::from_str(r#"{"field":["- one","- two"]}"#).unwrap();
        assert_eq!(w.field, "- one\n- two");
    }

    #[test]
    fn discovery_response_tolerates_array_summary() {
        // The discovery audit shares the same fragility as the custom audit.
        let raw = r#"{
  "headline": "You accepted two hypotheticals.",
  "summary": ["- You didn't pin the churn claim.", "- You led the pricing question."],
  "scorecard": {
    "specificityScore": 0.5, "pastEvidenceScore": 0.4, "founderTalkRatio": 0.6,
    "leadingQuestionRate": 0.3, "hypotheticalAcceptanceRate": 0.5
  },
  "highlights": [],
  "missedFollowups": [],
  "recommendedNextQuestions": []
}"#;
        let resp: AuditLlmResponse = serde_json::from_str(raw).expect("array summary must parse");
        assert_eq!(
            resp.summary,
            "- You didn't pin the churn claim.\n- You led the pricing question."
        );
    }
}
