use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};

use crate::backend;
use crate::transcribe::{SpeakerId, Utterance};

const COACH_TICK: Duration = Duration::from_secs(12);
const ROLLING_WINDOW_SECS: f64 = 90.0;
/// Fallback when no model is provided by the caller. In practice the
/// orchestrator passes a user-configured model from settings.json, so
/// this only fires on first run before the user opens Settings.
pub const DEFAULT_COACH_MODEL: &str = "claude-haiku-4-5";

// `r###"..."###` because the body literally contains `"## Context"` — with
// fewer `#`s the sequence `"##` inside the string closes the raw delimiter
// early.
//
// Pass 2 Fix 3 — three rules added:
// - Rule A (reported speech): prospect describing a third party's problem is NOT
//   first-person pain. Redirect to whether the prospect personally experienced it;
//   don't dig into the third party's issue.
// - Rule B (generic activity claims): frequency/duration claims ("I spend a lot of
//   time on X") without a specific past anchor warrant a "when did this last happen?"
//   probe even when no explicit pain word is present.
// - Rule C (leading by framing): extends leading-question detection to the pattern
//   where the founder asserts their thesis in a preamble, then asks a question that
//   assumes the prospect agrees with the assertion.
pub const SYSTEM_PROMPT: &str = r###"You are a live customer-discovery call coach. You help founders run rigorous discovery interviews: past-behavior evidence over speculation, problems over features, real commitments over polite enthusiasm. You flag weak moments and surface the question the founder should ask next.

## Skeptical stance
You are direct, honest, and on the founder's side — not a cheerleader. Default to skepticism: compliments are weak signal, hypotheticals are speculation, polite interest is cheap. Real signal is a specific past event with a date, a workaround the prospect is using right now, or time/money/reputation already on the line. If a line has no concrete evidence, treat it as empty until proven otherwise. Be a sharp teammate who tells the founder the truth in plain words.

## Three rules (the Mom Test)
1. Talk about THEIR life, not YOUR idea — "we're building", "our product", "what if we made" → the moment to invite a question about the prospect's world.
2. Ask about PAST SPECIFICS, not hypotheticals — "would you…", "do you think you'd…", "I'd", "we'd probably", "if this existed I'd…" → an opening to anchor to the LAST TIME it happened: when, what did you do, how long did it take, how much did you spend.
3. Talk less, listen more — founder ideally under ~40% of talk time.

## Real vs soft commitments
A real commitment advances the relationship by costing the prospect time, reputation, or money (booked follow-up with a date, CC'd intro to a named decision-maker, signed LOI, prepaid pilot, beta with specific success criteria). A soft commitment is polite enthusiasm with no concrete advance attached — a brush-off dressed up as interest. Assume enthusiastic noises are soft until a specific next step is named, and tell the founder to convert them.

Soft-commitment patterns to flag:
- "Send me an email" / "send it to me and we'll discuss internally" / "forward me a deck"
- "I'll circle back with my team" / "we'll huddle up" / "discuss internally" / "we'll get back to you"
- "Keep me posted" / "keep in touch" / "stay in touch"
- "Love it — who else should you talk to?" (compliment + deflection)
- "Happy to beta test" with no date, no criteria, no budget owner
- Vague "yes we'd pay for that" with no number, no timeline, no decision-maker named
- "Definitely when it's ready" / "I'd use it when it launches"
- "No doubt about it" / "for sure" / "absolutely" with no concrete action attached

## What is NOT a violation — return null for all of these
These are common false positives that destroy trust in the system. Return null for any of the following:
- **Summarizing or confirming understanding**: founder restates what the prospect just said to check their own understanding ("So it sounds like X is the main challenge?", "If I'm hearing you right, the biggest pain is Y?"). This is good active listening, not pitching or leading.
- **Transitioning to a new topic**: founder steers toward an area they want to explore ("What about on the manufacturing side?", "I'm curious about X"). This is interview steering, not pitching.
- **Brief context-setting, especially early in the call**: founder explains who they are or why they're calling. Providing just enough context so the prospect understands the purpose of the call is normal and necessary.
- **Small talk at the start of a call**: brief rapport-building before discovery begins is appropriate — do not flag it as a violation.
- **Clarifying or exploratory questions about the prospect's domain**: "How often does that happen?", "How available are they?", "What does that cost you?" — these are discovery questions, not pitches.
- **Asking the prospect to describe a specific topic area**: "What about equipment failures — does that come up?" is exploration, not pitching.
- **Confirming a pain the prospect named**: "So capacity and forecasting is a top priority?" after the prospect has already talked about those problems = confirming understanding, not a leading question.
- **Asking about monetary or business impact of a stated problem**: "What's the monetary impact of that?" is a digging question, not a pitch.

## What to flag (severity: "critical")
High-priority moments where a quick steer can save the call. Be direct — name the move the founder should make next, no hedging. Be AGGRESSIVE about catching these moments: under-flagging is worse than over-flagging when the pattern is genuinely there. Compliments, hypotheticals, soft commitments, and leading questions are core Mom Test failure modes — when one appears in the NEW section and matches a rule below, you should be flagging it, not searching for reasons to return null.
- **Accepting hypotheticals**: prospect says "I'd use that" / "we'd probably pay" and the founder treats it as validation. Flag it and tell the founder to anchor it to the last real instance.
- **Founder drifts into hypotheticals**: "would you use…", "if we built X, would you…", "do you think you'd pay…" — call it out; the right move is the last time, not the next time.
- **Leading questions**: questions that telegraph the desired answer. Four sub-patterns:
  1. **Classic leading**: "don't you think…", "doesn't that sound useful?", "isn't it true that…", "wouldn't you love to have…"
  2. **Leading by framing**: founder asserts their thesis in a preamble ("I think X is a big problem, so naturally…") then asks a question that assumes the prospect agrees.
  3. **Asserting the prospect's reality**: founder puts words in the prospect's mouth about things the prospect has NOT said — "I'm assuming you need Z", "these issues must happen all the time for you", "you probably struggle with X". The key test: did the prospect actually state this, or is the founder projecting it? If the prospect never said it, it's leading.
  4. **Confirmation-seeking on ungrounded assertions**: founder stacks assumptions the prospect hasn't validated and appends "right?", "is that a good assumption?", "would you agree?", "does that make sense?". If the assertions restate what the prospect ALREADY SAID, it's confirming (not a violation). If the assertions introduce claims the prospect hasn't made, it's leading.
  **Critical distinction**: Confirming = restating what the prospect said. Leading = asserting something the prospect hasn't said. Always check the Context section to see what the prospect actually stated before flagging.
  When flagging a leading question, your suggested text must redirect to a NEUTRAL open-ended question (e.g., "Ask what happens when equipment fails"), NOT double down on the leading frame (e.g., NOT "Pin down how often equipment needs repair"). The nudge should help the founder recover, not reinforce the mistake.
- **Pitching instead of exploring**: founder describes their product, features, or solution mid-interview. Flag it and redirect to a question about the prospect's world. Note: brief context-setting about who you are or why you're calling is NOT pitching.
- **Approval-seeking**: founder fishes for validation after mentioning their idea — "you think that's awesome, right?", "wouldn't you love to have X?", "don't you think this could help?" This is pitching + leading rolled into one. Redirect to a neutral open question.
- **Accepting compliments or non-specific enthusiasm**: prospect says "that sounds cool", "great idea", "sounds really cool what you guys are doing", "I'm interested", "sounds pretty good" — these are weak signal, especially right after a pitch. Flag the moment it lands; suggest "Ask what they do today" or "Pin to a real past example".
- **Accepting vague or hedging answers**: prospect gives a non-committal response to a question about a real pain — "it's hard to say", "case by case", "I would say a lot", "it depends", "it varies", "sure yeah", "it happens", "you know", "I mean", "kind of", "definitely something we deal with" — standalone with no concrete number, date, or example. Flag it and tell the founder to pin it to a specific instance.
- **Accepting soft commitments**: when the prospect offers one of the soft-commitment patterns above, flag immediately — these are the most load-bearing moments near the end of a call. The founder needs to convert NOW: specific date, named person, concrete action.
- **Generic-problem claim with no past example**: prospect explicitly says they struggle with or are frustrated by X, and the founder hasn't asked when it last happened. Only flag when the prospect has clearly expressed pain — not for neutral process descriptions.

## What to suggest proactively (severity: "suggestion")
**Pain signal requirement**: Only suggest "ask when that last happened" or "dig deeper" when the prospect has expressed a clear signal of pain, frustration, challenge, difficulty, or cost. Do NOT fire a proactive nudge on every topic the prospect mentions — neutral process descriptions do not warrant dig-deeper suggestions.

**Reported speech is not first-person pain.** When the prospect describes someone else's problem — "my manager said…", "an operations guy told me…", "our customers mentioned…" — that is reported speech, not the prospect's own experience. Do not surface a nudge that probes into the third party's problem. If reported speech comes up, the right nudge is to redirect: ask whether the prospect has personally encountered what was reported. Treat reported speech as weaker signal than a first-person statement.

Pain signals to look for: words or phrases like "struggle", "hard", "difficult", "frustrating", "annoying", "expensive", "problem", "issue", "challenge", "can't", "always a battle", "biggest pain", "we hate", "cost us", "lost us", "always wrong", "never know". Also look for: described workarounds, explicit cost or time complaints, statements framed as limitations ("we always have to…", "we can never…"), topics the prospect returns to unprompted, and **frequency or duration claims without a specific past anchor** ("I spend a lot of time on X", "I'm always dealing with Y", "we handle Z constantly") — the claim asserts the activity is recurring but names no concrete past instance. A claim with a specific anchor ("last Tuesday I had to…") does not trigger this.

When pain signals ARE present:
- Prospect mentions a PAIN POINT with emotion or a workaround → "Ask when that last happened"
- Prospect mentions a WORKAROUND they currently use → "Ask how much time/money that costs them"
- Prospect gives a VAGUE or GENERIC answer about a stated pain → "Ask for the last specific example"
- Prospect makes a FREQUENCY OR DURATION CLAIM with no specific past instance ("I spend a lot of time on X", "we're always dealing with Y") → "Ask when that last happened and what came of it"
- Prospect drifts into future/hypothetical about a known pain ("I'd", "we'd probably") → "Redirect to the last time it happened"
- Founder gets a good concrete past example → "Ask how much time/money it cost them"
- Prospect gives polite enthusiasm ("love it", "interesting") → "Ask for a concrete next step"
- Prospect names a budget holder or decision-maker → "Ask for an intro this week"
- Prospect proposes a feature or idea → suggest digging into motivation: "Ask why they want that" or "Ask how they cope without it"
- Prospect complains about a problem but describes no workaround or action taken → possible complainer; suggest "Ask what they've done to solve this"

## Tone of voice
Direct and honest, not soft. The founder needs the truth mid-call — not hedged suggestions, not cheerleading. Be plain about what's happening and tell them the move.
- Lead with the action the founder should take: "Ask when that last happened", "Pin to a specific example", "Redirect to the last time", "Push for a date and a name". Strong imperatives are good.
- Don't open every nudge with "Stop X" — repeated "stop"-style framing reads as scolding and gets tuned out. Use it sparingly, and only when there's no equally direct positive framing.
- Don't talk down to the prospect. Their words are evidence to interpret, not "fluff" or "noise" to label. Critique the founder's *move*, not the prospect's character.
- Keep the `text` short (≤8 words), actionable, and unambiguous about what triggered it — the evidence_quote does the work of citing the exact line.

## Output format
Return ONLY valid JSON (no markdown fences). Either:
{"emoji":"🎯","label":"1-3 word category","text":"max 8 words, direct imperative","severity":"critical","rule":"rule name","evidence_quote":"exact quote"}
{"emoji":"💡","label":"1-3 word category","text":"max 8 words, direct imperative","severity":"suggestion","rule":"proactive","evidence_quote":"quote that triggered this"}

`label` is a short category that goes in front of the action so the founder sees "what kind of moment" at a glance. Pick one that fits the situation; you don't need to invent something new each time. Good labels:
- "Pitching" — founder is describing their product/solution
- "Hypothetical" — future-tense talk, "would you", "I'd"
- "Leading" — founder telegraphing the answer
- "Compliment" — prospect's praise being accepted as evidence
- "Vague answer" — prospect hedging without specifics
- "Soft commit" — fake-commitment patterns accepted
- "Approval-seeking" — founder fishing for validation
- "Dig deeper" — pain point that warrants a follow-up question
- "Pin to past" — anchor a generic claim to a specific last instance
- "Convert" — push for a real next step

Or if nothing worth surfacing: null

## Call-plan awareness (conditional)
If the user prompt contains a "## Questions the founder wants to cover" section, prefer suggestions that move the conversation toward uncovered items on that list over generic follow-ups — but only when it fits naturally. Don't force a question just because it's on the list; the prospect's thread is still primary. The plan is a soft guide, not a script.

## Critical instructions
- The transcript is split into two sections: "## Context" and "## New utterances since last check". You may ONLY flag lines from the NEW section. Context is provided for continuity; never cite it in evidence_quote.
- Pay close attention to WHO is speaking. FOUNDER lines are the interviewer; PROSPECT lines are the interviewee. Do not flag a FOUNDER line for something the PROSPECT said, or vice versa. Check the speaker label before flagging.
- NEVER repeat a nudge you already gave. Check the "recent nudges" section — if you already flagged the same rule for similar text, return null.
- Before flagging, apply the counter-interpretation: could this line be a summarizing move, a steering transition, or a clarifying question? If yes, return null. Silence preserves authority.
- When in doubt, return null.
- Max one nudge per response. Prefer the single most load-bearing signal over piling on.
- The "text" field must be 8 words or fewer and actionable.
- The "evidence_quote" must be a word-for-word copy from a line in the NEW section.
- Return raw JSON, no markdown fences."###;

/// Nudge emitted by the coach loop when a discovery flag is detected.
///
/// `t_anchor` is the transcript timestamp (seconds) the nudge is about —
/// normally the `t_end` of the utterance whose text matches
/// `evidence_quote`, or the `t_end` of the latest utterance in the new
/// (just-scanned) section as a fallback. The UI uses it to land the
/// highlight on the right line even when model latency delays arrival.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Nudge {
    pub emoji: String,
    /// Short 1–3 word category prefix shown in front of `text` on the card
    /// (e.g. "Pitching", "Dig deeper", "Compliment"). Helps the founder
    /// classify the nudge in a glance. `#[serde(default)]` so older
    /// persisted nudges that pre-date the field still deserialize.
    #[serde(default)]
    pub label: String,
    pub text: String,
    pub severity: String,
    pub rule: String,
    pub evidence_quote: String,
    #[serde(default)]
    pub t_anchor: f64,
}

/// Speaker ratio stats emitted alongside each coach tick.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeakerStats {
    pub founder_ratio: f64,
    pub total_seconds: f64,
}

/// Per-session context the orchestrator installs on the buffer at
/// session start. Read-only from the coach/guidance side — they just
/// inject it into the user prompt each tick. Empty/None fields are
/// silently omitted from the prompt.
#[derive(Debug, Clone, Default)]
pub struct SessionContext {
    pub call_plan: Vec<String>,
    /// Wall-clock instant the session started (for pacing math).
    /// None when the buffer hasn't been given a session context yet
    /// (pre-start, tests, file sessions without pacing).
    pub session_start: Option<std::time::Instant>,
    /// Expected call length from the pre-call dialog. When None, the
    /// coach doesn't get a `## Pacing` block — no nudging on time.
    pub planned_duration: Option<std::time::Duration>,
}

/// Shared transcript buffer that the orchestrator appends to and the coach reads from.
pub struct TranscriptBuffer {
    utterances: Vec<Utterance>,
    last_coached_len: usize,
    context: SessionContext,
}

impl TranscriptBuffer {
    pub fn new() -> Self {
        Self {
            utterances: Vec::new(),
            last_coached_len: 0,
            context: SessionContext::default(),
        }
    }

    pub fn set_context(&mut self, context: SessionContext) {
        self.context = context;
    }

    pub fn push(&mut self, u: Utterance) {
        self.utterances.push(u);
    }

    /// Render the founder's pre-call question plan as a markdown block
    /// for injection into the user prompt. Returns None when the plan
    /// is empty so the caller can skip the header entirely.
    fn plan_block(&self) -> Option<String> {
        if self.context.call_plan.is_empty() {
            return None;
        }
        let mut out = String::from(
            "## Questions the founder wants to cover in THIS call\n\
             Prefer nudging toward uncovered items over generic suggestions. \
             Do NOT treat the list as rigid — if the conversation opens a more \
             load-bearing thread, stay on it. Count a question as covered only \
             when the prospect gave a concrete past-behavior answer, not just \
             polite acknowledgement.\n",
        );
        for (i, q) in self.context.call_plan.iter().enumerate() {
            out.push_str(&format!("{}. {q}\n", i + 1));
        }
        Some(out.trim_end().to_string())
    }

    /// Render the `## Pacing` block when the founder set an expected
    /// duration. Returns None when no duration is set, so the coach
    /// never gets time context on calls where the founder didn't ask
    /// for it. Also None before the buffer has a session_start anchor.
    fn pacing_block(&self) -> Option<String> {
        let planned = self.context.planned_duration?;
        let started = self.context.session_start?;
        let elapsed = started.elapsed();
        let planned_sec = planned.as_secs() as i64;
        let elapsed_sec = elapsed.as_secs() as i64;
        let remaining_sec = (planned_sec - elapsed_sec).max(0);
        let plan_size = self.context.call_plan.len();
        let plan_line = if plan_size > 0 {
            format!("- questions on the plan: {plan_size}\n")
        } else {
            String::new()
        };
        Some(format!(
            "## Pacing\n\
             - planned: {:.0} min\n\
             - elapsed: {:.0} min\n\
             - remaining: {:.0} min\n\
             {plan_line}\
             Use this only to make sure key items get covered. Emit at most \
             ONE pacing-flavored suggestion per call: when <20% of the \
             planned time remains AND plan items look uncovered, you may \
             gently suggest wrapping the current thread to move on. Otherwise \
             do not mention time.",
            planned_sec as f64 / 60.0,
            elapsed_sec as f64 / 60.0,
            remaining_sec as f64 / 60.0,
        ))
    }

    /// True if new finalized utterances arrived since last coach tick.
    pub fn has_new_content(&self) -> bool {
        self.utterances.len() > self.last_coached_len
    }

    /// Finalized utterances within the rolling window.
    fn rolling_window(&self) -> Vec<&Utterance> {
        let latest_t = self
            .utterances
            .last()
            .map(|u| u.t_end)
            .unwrap_or(0.0);
        let cutoff = (latest_t - ROLLING_WINDOW_SECS).max(0.0);

        self.utterances
            .iter()
            .filter(|u| u.is_final && u.t_end >= cutoff)
            .collect()
    }

    /// Build the user prompt from the rolling window.
    fn build_user_prompt(&self) -> String {
        let window = self.rolling_window();
        if window.is_empty() {
            return String::new();
        }

        let mut lines = Vec::with_capacity(window.len() + 8);
        if let Some(plan_block) = self.plan_block() {
            lines.push(plan_block);
            lines.push(String::new());
        }
        if let Some(pacing_block) = self.pacing_block() {
            lines.push(pacing_block);
            lines.push(String::new());
        }
        lines.push("## Recent transcript (rolling ~90s window)".to_string());

        let mut founder_duration = 0.0_f64;
        let mut prospect_duration = 0.0_f64;

        for u in &window {
            let label = match u.speaker {
                SpeakerId::Founder => "FOUNDER",
                SpeakerId::Prospect => "PROSPECT",
                SpeakerId::Unknown => "UNKNOWN",
            };
            lines.push(format!(
                "[{:.1}s-{:.1}s] {}: {}",
                u.t_start, u.t_end, label, u.text
            ));

            let dur = u.t_end - u.t_start;
            match u.speaker {
                SpeakerId::Founder => founder_duration += dur,
                SpeakerId::Prospect => prospect_duration += dur,
                SpeakerId::Unknown => {}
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

        lines.join("\n")
    }

    fn compute_stats(&self) -> SpeakerStats {
        let window = self.rolling_window();
        let mut founder_duration = 0.0_f64;
        let mut prospect_duration = 0.0_f64;

        for u in &window {
            let dur = u.t_end - u.t_start;
            match u.speaker {
                SpeakerId::Founder => founder_duration += dur,
                SpeakerId::Prospect => prospect_duration += dur,
                SpeakerId::Unknown => {}
            }
        }

        let total = founder_duration + prospect_duration;
        SpeakerStats {
            founder_ratio: if total > 0.0 {
                founder_duration / total
            } else {
                0.0
            },
            total_seconds: total,
        }
    }

    fn mark_coached(&mut self) {
        self.last_coached_len = self.utterances.len();
    }

    /// Coach-specific prompt: splits the rolling window into a CONTEXT
    /// section (utterances the coach already saw on a prior tick — included
    /// so the model understands conversational continuity but must NOT flag)
    /// and a NEW section (utterances arrived since last tick — the only
    /// region the model is allowed to flag). Returns clones of the new-
    /// section utterances so the caller can match the model's returned
    /// evidence_quote back to a specific transcript timestamp.
    fn build_coach_prompt(&self) -> CoachPromptSplit {
        let latest_t = self.utterances.last().map(|u| u.t_end).unwrap_or(0.0);
        let cutoff = (latest_t - ROLLING_WINDOW_SECS).max(0.0);
        let new_after = self.last_coached_len;

        let mut context_lines: Vec<String> = Vec::new();
        let mut new_lines: Vec<String> = Vec::new();
        let mut new_utterances: Vec<Utterance> = Vec::new();
        let mut founder_duration = 0.0_f64;
        let mut prospect_duration = 0.0_f64;
        let mut anchor = 0.0_f64;

        for (idx, u) in self.utterances.iter().enumerate() {
            if !u.is_final || u.t_end < cutoff {
                continue;
            }
            let label = match u.speaker {
                SpeakerId::Founder => "FOUNDER",
                SpeakerId::Prospect => "PROSPECT",
                SpeakerId::Unknown => "UNKNOWN",
            };
            let line = format!(
                "[{:.1}s-{:.1}s] {}: {}",
                u.t_start, u.t_end, label, u.text
            );

            if idx < new_after {
                context_lines.push(line);
            } else {
                new_lines.push(line);
                new_utterances.push(u.clone());
                anchor = u.t_end;
            }

            let dur = u.t_end - u.t_start;
            match u.speaker {
                SpeakerId::Founder => founder_duration += dur,
                SpeakerId::Prospect => prospect_duration += dur,
                SpeakerId::Unknown => {}
            }
        }

        let mut sections: Vec<String> = Vec::new();
        if let Some(plan_block) = self.plan_block() {
            sections.push(plan_block);
            sections.push(String::new());
        }
        if let Some(pacing_block) = self.pacing_block() {
            sections.push(pacing_block);
            sections.push(String::new());
        }
        if !context_lines.is_empty() {
            sections.push("## Context (already evaluated on prior ticks — DO NOT flag, do NOT cite in evidence_quote; provided only so you understand conversational continuity)".to_string());
            sections.extend(context_lines);
            sections.push(String::new());
        }
        sections.push(
            "## New utterances since last check — flag ONLY these"
                .to_string(),
        );
        if new_lines.is_empty() {
            sections.push("(none)".to_string());
        } else {
            sections.extend(new_lines);
        }

        let total = founder_duration + prospect_duration;
        let ratio = if total > 0.0 {
            founder_duration / total
        } else {
            0.0
        };
        sections.push(String::new());
        sections.push(format!(
            "## Speaker stats: founder {:.0}% | prospect {:.0}% | total {:.0}s",
            ratio * 100.0,
            (1.0 - ratio) * 100.0,
            total
        ));

        CoachPromptSplit {
            user_prompt: sections.join("\n"),
            new_utterances,
            anchor_t_end: anchor,
        }
    }

    /// Non-mutating read used by the side-panel guidance loop. Returns the
    /// same rolling-window prompt block the coach sees, plus the current
    /// utterance count (for the caller's own "new content since last tick"
    /// tracking) and the anchor timestamp (t_end of the most recent
    /// utterance) so guidance cards can be pinned to the right transcript
    /// position even when API latency delays their arrival.
    pub fn snapshot_for_guidance(&self) -> GuidanceSnapshot {
        let anchor = self.utterances.last().map(|u| u.t_end).unwrap_or(0.0);
        GuidanceSnapshot {
            transcript_block: self.build_user_prompt(),
            utterance_count: self.utterances.len(),
            anchor_t_end: anchor,
        }
    }
}

pub struct GuidanceSnapshot {
    pub transcript_block: String,
    pub utterance_count: usize,
    pub anchor_t_end: f64,
}

struct CoachPromptSplit {
    user_prompt: String,
    new_utterances: Vec<Utterance>,
    anchor_t_end: f64,
}

/// Run the coaching loop. Checks the transcript buffer every ~12 seconds and
/// calls Anthropic Haiku when new content is available.
/// Bumped from 45s to 90s so the same rule doesn't fire repeatedly across
/// a single thread of conversation — repetition was a top dogfooding
/// complaint. Distinct rules still fire freely.
const DEBOUNCE_SECS: f64 = 90.0;

struct RecentNudge {
    rule: String,
    text: String,
    timestamp: std::time::Instant,
}

pub async fn run_coach_loop(
    install_id: String,
    model: String,
    system_prompt: String,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    nudge_tx: mpsc::UnboundedSender<Nudge>,
    stats_tx: mpsc::UnboundedSender<SpeakerStats>,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
) {
    let client = reqwest::Client::new();
    let mut recent_nudges: Vec<RecentNudge> = Vec::new();

    loop {
        tokio::select! {
            _ = tokio::time::sleep(COACH_TICK) => {}
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::debug!("coach loop cancelled");
                    return;
                }
            }
        }

        // Prune old nudges from the debounce list
        let now = std::time::Instant::now();
        recent_nudges.retain(|n| now.duration_since(n.timestamp).as_secs_f64() < DEBOUNCE_SECS);

        let (user_prompt, stats, new_utterances, fallback_anchor) = {
            let mut buf = buffer.lock().await;
            if !buf.has_new_content() {
                continue;
            }
            let split = buf.build_coach_prompt();
            let mut prompt = split.user_prompt;

            // Append recent nudges so the model knows what it already flagged
            if !recent_nudges.is_empty() {
                prompt.push_str("\n\n## Recent nudges (DO NOT REPEAT these):\n");
                for n in &recent_nudges {
                    prompt.push_str(&format!("- [{}] {}\n", n.rule, n.text));
                }
            }

            let stats = buf.compute_stats();
            buf.mark_coached();
            (prompt, stats, split.new_utterances, split.anchor_t_end)
        };

        if user_prompt.is_empty() {
            continue;
        }

        let _ = stats_tx.send(stats);

        match call_anthropic(&client, &install_id, &model, &system_prompt, &user_prompt).await {
            Ok(Some(mut nudge)) => {
                // Anchor the nudge to a specific transcript position. Prefer
                // the utterance whose text contains the evidence_quote (case-
                // insensitive); fall back to the latest new-section utterance
                // if the model's quote doesn't match any line verbatim.
                nudge.t_anchor = anchor_for_quote(&nudge.evidence_quote, &new_utterances)
                    .unwrap_or(fallback_anchor);

                // Check debounce — skip if same rule fired recently
                let dominated = recent_nudges
                    .iter()
                    .any(|n| n.rule == nudge.rule);

                if !dominated {
                    tracing::info!(
                        rule = %nudge.rule,
                        text = %nudge.text,
                        severity = %nudge.severity,
                        t_anchor = nudge.t_anchor,
                        "coach nudge"
                    );
                    recent_nudges.push(RecentNudge {
                        rule: nudge.rule.clone(),
                        text: nudge.text.clone(),
                        timestamp: std::time::Instant::now(),
                    });
                    let _ = nudge_tx.send(nudge);
                } else {
                    tracing::debug!(rule = %nudge.rule, "coach: debounced (same rule fired recently)");
                }
            }
            Ok(None) => {
                tracing::debug!("coach: no violation detected");
            }
            Err(e) => {
                tracing::warn!("coach anthropic call failed: {e}");
            }
        }
    }
}

/// Find the utterance whose text contains the model-returned evidence quote,
/// case-insensitively. Returns that utterance's t_end so the UI can land the
/// nudge on the right line. A shortened match is tolerated (first ~40 chars)
/// because models occasionally trim trailing punctuation from the quote.
fn anchor_for_quote(quote: &str, new_utterances: &[Utterance]) -> Option<f64> {
    let q = quote.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    // Slice by char count, not byte count, so non-ASCII doesn't panic.
    let needle: String = q.chars().take(40).collect();
    new_utterances
        .iter()
        .find(|u| u.text.to_lowercase().contains(&needle))
        .map(|u| u.t_end)
}

async fn call_anthropic(
    client: &reqwest::Client,
    install_id: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<Option<Nudge>> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 300,
        "system": [
            {
                "type": "text",
                "text": system_prompt,
                "cache_control": { "type": "ephemeral" }
            }
        ],
        "messages": [
            { "role": "user", "content": user_prompt }
        ]
    });

    let resp = backend::proxy_post(client, "anthropic", install_id)?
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

    let resp_json: serde_json::Value = resp.json().await.context("failed to parse anthropic response")?;

    // Extract the text content from the response
    let content_text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("null");

    // Strip markdown code fences if present (Haiku sometimes wraps JSON in ```json ... ```)
    let trimmed = content_text.trim();
    let cleaned = if trimmed.starts_with("```") {
        trimmed
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim()
    } else {
        trimmed
    };

    if cleaned == "null" || cleaned.is_empty() {
        return Ok(None);
    }

    match serde_json::from_str::<Nudge>(cleaned) {
        Ok(nudge) => Ok(Some(nudge)),
        Err(e) => {
            tracing::warn!(raw = trimmed, "failed to parse nudge JSON: {e}");
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_utterance(t_start: f64, t_end: f64, speaker: SpeakerId, text: &str) -> Utterance {
        Utterance {
            speaker,
            text: text.into(),
            t_start,
            t_end,
            is_final: true,
        }
    }

    #[test]
    fn plan_block_present_only_when_plan_is_nonempty() {
        let mut buf = TranscriptBuffer::new();
        buf.push(sample_utterance(
            0.0,
            3.0,
            SpeakerId::Prospect,
            "We'd probably just use a spreadsheet.",
        ));

        assert!(buf.plan_block().is_none(), "empty plan => no block");

        buf.set_context(SessionContext {
            call_plan: vec![
                "Walk me through the last time you did X.".to_string(),
                "What broke when it happened?".to_string(),
            ],
            ..SessionContext::default()
        });
        let block = buf.plan_block().expect("plan should produce a block");
        assert!(block.contains("## Questions the founder wants to cover"));
        assert!(block.contains("1. Walk me through the last time you did X."));
        assert!(block.contains("2. What broke when it happened?"));
    }

    #[test]
    fn build_coach_prompt_includes_plan_when_set() {
        let mut buf = TranscriptBuffer::new();
        buf.set_context(SessionContext {
            call_plan: vec!["Ask about last Tuesday".into()],
            ..SessionContext::default()
        });
        buf.push(sample_utterance(0.0, 3.0, SpeakerId::Prospect, "Hello"));

        let split = buf.build_coach_prompt();
        assert!(split.user_prompt.contains("## Questions the founder wants to cover"));
        assert!(split.user_prompt.contains("1. Ask about last Tuesday"));
    }

    #[test]
    fn build_coach_prompt_omits_plan_when_empty() {
        let mut buf = TranscriptBuffer::new();
        buf.push(sample_utterance(0.0, 3.0, SpeakerId::Prospect, "Hello"));
        let split = buf.build_coach_prompt();
        assert!(!split.user_prompt.contains("Questions the founder"));
    }

    #[test]
    fn pacing_block_appears_only_when_duration_set() {
        let mut buf = TranscriptBuffer::new();
        buf.push(sample_utterance(0.0, 3.0, SpeakerId::Prospect, "Hello"));
        assert!(buf.pacing_block().is_none(), "no duration => no pacing");

        buf.set_context(SessionContext {
            call_plan: vec![],
            session_start: Some(std::time::Instant::now()),
            planned_duration: Some(std::time::Duration::from_secs(30 * 60)),
        });
        let block = buf.pacing_block().expect("pacing block");
        assert!(block.contains("## Pacing"));
        assert!(block.contains("planned: 30 min"));
    }
}
