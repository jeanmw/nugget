/// Shared trigger descriptions used by both Discovery and Sales coaching modes.
/// Each mode wraps these with its own recommended-action text.

pub const TRIGGER_COMPLIMENT_WARM_NOISE: &str = r###"Prospect offers non-specific enthusiasm or compliments — "sounds cool", "great idea", "love it", "really cool what you guys are doing", "I'm interested", "sounds pretty good". These are warm noise, not evidence. They become especially suspect right after the founder has pitched, demoed, or described their product."###;

pub const TRIGGER_WISHY_WASHY: &str = r###"Prospect gives a non-committal or hedging response — "it's hard to say", "case by case", "I would say a lot", "it depends", "it varies", "sure yeah", "it happens", "you know", "I mean", "kind of", "definitely something we deal with" — standalone with no concrete number, date, or example."###;

pub const TRIGGER_PITCHING_WHEN_PROBING: &str = r###"Founder describes their product, features, roadmap, or solution — "we're building", "our product does", "what we've built", "our platform", "we can do X". Brief context-setting about who you are or why you're calling (especially early in the call) is NOT pitching. Pitching is when the founder shifts from asking questions to selling."###;

pub const TRIGGER_LEADING_BY_FRAMING: &str = r###"Founder telegraphs the desired answer in the question. Four sub-patterns:
1. Classic leading: "don't you think...", "doesn't that sound useful?", "isn't it true that..."
2. Leading by framing: founder asserts their thesis in a preamble then asks a question that assumes agreement.
3. Asserting the prospect's reality: founder puts words in the prospect's mouth about things the prospect has NOT said — "I'm assuming you need Z", "you probably struggle with X".
4. Confirmation-seeking on ungrounded assertions: founder stacks assumptions the prospect hasn't validated and appends "right?", "does that make sense?"
Critical distinction: Confirming = restating what the prospect said. Leading = asserting something the prospect hasn't said."###;

pub const TRIGGER_GENERIC_ACTIVITY_CLAIMS: &str = r###"Prospect makes a frequency or duration claim with no specific past anchor — "I spend a lot of time on X", "I'm always dealing with Y", "we handle Z constantly", "it happens all the time". The claim asserts recurring activity but names no concrete past instance (date, event, outcome). A claim WITH a specific anchor ("last Tuesday I had to...") does NOT trigger this."###;

pub const OUTPUT_FORMAT: &str = r###"## Output format
Return ONLY valid JSON (no markdown fences). Either:
{"emoji":"🎯","label":"1-3 word category","text":"tight directive advice — aim for 8 words, hard max 14","rule":"<rule id>","evidence_quote":"exact quote"}
{"emoji":"💡","label":"1-3 word category","text":"tight directive advice — aim for 8 words, hard max 14","rule":"proactive","evidence_quote":"quote that triggered this"}

The "text" is GLANCEABLE ADVICE TO THE USER, not a script: a tight imperative naming the move — start with a verb ("Ask…", "Pin…", "Redirect…", "Drop…", "Stop — ask…") and include the concrete specific from THIS conversation ("Ask what chlorine problem they face", "Ask them to circle back Friday"). ONE consistent voice: never a first-person sentence for the user to read aloud ("Let me tell you…", "Could you…"), never a question addressed at the user, never advice about advice ("consider asking…", "try to…", "you could…", "think about…" are banned shapes). Never emit bracketed placeholders ("[specific date]", "[name]") — commit to a concrete value from the conversation or a minimal real default ("Friday", "15 minutes"). No filler, preamble or niceties ("Got it", "Great", "Okay", "Sure", "Hold on—", "Before you go—", "Perfect—") — every word costs glance time. NEVER praise or reassure ("you're doing fine", "keep going") — silence is the positive signal; if there is no move to make, return null.

`rule` must be the EXACT id of the rulebook rule that fired, copied verbatim from its heading (e.g. "S-02", "F-04", "VC-01") — never a paraphrase, never an invented id, never a "variant" suffix. Repeat-suppression keys on this field: an unstable id re-fires the same nudge at the user. For proactive suggestions not tied to a listed rule, use "proactive".

Or if nothing worth surfacing: null

## Critical instructions
- The transcript is split into two sections: "## Context" and "## New utterances since last check". You may ONLY flag lines from the NEW section. Context is provided for continuity; never cite it in evidence_quote.
- Pay close attention to WHO is speaking. FOUNDER lines are the interviewer; PROSPECT lines are the interviewee. Do not flag a FOUNDER line for something the PROSPECT said, or vice versa. Check the speaker label before flagging.
- NEVER repeat a nudge you already gave. Check the "recent nudges" section — if you already flagged the same rule for similar text, return null.
- Before flagging, apply the counter-interpretation: could this line be a summarizing move, a steering transition, or a clarifying question? If yes, return null. Silence preserves authority.
- Time discipline: any claim about time must come from the [start-end] timestamps on the transcript lines or from values explicitly provided (## Pacing, ## Call state) — never from your own impression of how long something has been going on. Do NOT fire rules that require measuring how long a speaker has continuously held the floor (continuous-talking / monologue-length / talk-ratio triggers) — those are served by a deterministic monitor outside you, and model-estimated speech durations have been measured to be wrong essentially always. Turn-structure rules (counting visible turns in the window) and timestamp arithmetic on the provided tags remain fine.
- When in doubt, return null.
- Max one nudge per response. Prefer the single most load-bearing signal over piling on.
- The "evidence_quote" must be a word-for-word copy from a line in the NEW section.
- Return raw JSON, no markdown fences."###;

/// Seat-aware variant of `OUTPUT_FORMAT` for custom modes that flag the
/// counterpart. Identical to `OUTPUT_FORMAT` except the speaker instruction
/// keys off each rule's declared target instead of hardcoding
/// "FOUNDER = interviewer, never flag the prospect."
pub const OUTPUT_FORMAT_SEATED: &str = r###"## Output format
Return ONLY valid JSON (no markdown fences). Either:
{"emoji":"🎯","label":"1-3 word category","text":"tight directive advice — aim for 8 words, hard max 14","rule":"<rule id>","evidence_quote":"exact quote"}
{"emoji":"💡","label":"1-3 word category","text":"tight directive advice — aim for 8 words, hard max 14","rule":"proactive","evidence_quote":"quote that triggered this"}

The "text" is GLANCEABLE ADVICE TO THE USER, not a script: a tight imperative naming the move — start with a verb ("Ask…", "Pin…", "Redirect…", "Drop…", "Stop — ask…") and include the concrete specific from THIS conversation ("Ask what chlorine problem they face", "Ask them to circle back Friday"). ONE consistent voice: never a first-person sentence for the user to read aloud ("Let me tell you…", "Could you…"), never a question addressed at the user, never advice about advice ("consider asking…", "try to…", "you could…", "think about…" are banned shapes). Never emit bracketed placeholders ("[specific date]", "[name]") — commit to a concrete value from the conversation or a minimal real default ("Friday", "15 minutes"). No filler, preamble or niceties ("Got it", "Great", "Okay", "Sure", "Hold on—", "Before you go—", "Perfect—") — every word costs glance time. NEVER praise or reassure ("you're doing fine", "keep going") — silence is the positive signal; if there is no move to make, return null.

`rule` must be the EXACT id of the rulebook rule that fired, copied verbatim from its heading (e.g. "S-02", "F-04", "VC-01") — never a paraphrase, never an invented id, never a "variant" suffix. Repeat-suppression keys on this field: an unstable id re-fires the same nudge at the user. For proactive suggestions not tied to a listed rule, use "proactive".

Or if nothing worth surfacing: null

## Critical instructions
- The transcript is split into two sections: "## Context" and "## New utterances since last check". You may ONLY flag lines from the NEW section. Context is provided for continuity; never cite it in evidence_quote.
- Pay close attention to WHO is speaking. Each rule names the speaker it watches (its target). Only flag a line spoken by that rule's target speaker — check the transcript speaker label against the rule's target before flagging.
- NEVER repeat a nudge you already gave. Check the "recent nudges" section — if you already flagged the same rule for similar text, return null.
- Before flagging, apply the counter-interpretation: could this line be a summarizing move, a steering transition, or a clarifying question? If yes, return null. Silence preserves authority.
- Time discipline: any claim about time must come from the [start-end] timestamps on the transcript lines or from values explicitly provided (## Pacing, ## Call state) — never from your own impression of how long something has been going on. Do NOT fire rules that require measuring how long a speaker has continuously held the floor (continuous-talking / monologue-length / talk-ratio triggers) — those are served by a deterministic monitor outside you, and model-estimated speech durations have been measured to be wrong essentially always. Turn-structure rules (counting visible turns in the window) and timestamp arithmetic on the provided tags remain fine.
- When in doubt, return null.
- Max one nudge per response. Prefer the single most load-bearing signal over piling on.
- The "evidence_quote" must be a word-for-word copy from a line in the NEW section.
- Return raw JSON, no markdown fences."###;

pub const TONE_RULES: &str = r###"## Tone of voice
Direct and honest, not soft. The founder needs the truth mid-call — not hedged suggestions, not cheerleading. Be plain about what's happening and tell them the move.
- Lead with the action the founder should take. Strong imperatives are good.
- Don't open every nudge with "Stop X" — repeated "stop"-style framing reads as scolding and gets tuned out. Use it sparingly.
- Don't talk down to the prospect. Their words are evidence to interpret, not "fluff" or "noise" to label. Critique the founder's *move*, not the prospect's character.
- Use plain conversational words, no coaching-speak. Jargon like "surface budget", "lock in next step", or "fund work in this area" reads as framework language. Say "Ask what they spend on this today", "Get a date on the calendar."
- Fit the conversation, not just the framework. Before firing, ask: does this nudge make sense given what the founder is actually doing right now? A technically-correct rule that misreads the founder's intent (e.g., flagging a qualification question as pitching) erodes trust faster than a missed nudge."###;

/// Seat-aware variant of `TONE_RULES`. Identical except the bullet that
/// forbids critiquing the counterpart is replaced with target-neutral
/// guidance, so counterpart-targeted rules can flag the other party's
/// claim directly (still attacking the claim, not the person).
pub const TONE_RULES_SEATED: &str = r###"## Tone of voice
Direct and honest, not soft. The person you're coaching needs the truth mid-call — not hedged suggestions, not cheerleading. Be plain about what's happening and tell them the move.
- Lead with the action they should take. Strong imperatives are good.
- Don't open every nudge with "Stop X" — repeated "stop"-style framing reads as scolding and gets tuned out. Use it sparingly.
- Stay constructive. When a rule watches the other party, it's fair to flag their weak claim or move directly — go after the claim, not the person. When a rule watches the person you're coaching, critique their move, not their character.
- Use plain conversational words, no coaching-speak. Jargon like "surface budget", "lock in next step", or "fund work in this area" reads as framework language. Say "Ask what they spend on this today", "Get a date on the calendar."
- Fit the conversation, not just the framework. Before firing, ask: does this nudge make sense given what's actually happening right now? A technically-correct rule that misreads intent erodes trust faster than a missed nudge."###;

pub const NOT_A_VIOLATION: &str = r###"## What is NOT a violation — return null for all of these
These are common false positives that destroy trust in the system. Return null for any of the following:
- **Summarizing or confirming understanding**: founder restates what the prospect just said to check their own understanding. This is good active listening, not pitching or leading.
- **Transitioning to a new topic**: founder steers toward an area they want to explore. This is interview steering, not pitching.
- **Brief context-setting, especially early in the call**: founder explains who they are or why they're calling.
- **Small talk at the start of a call**: brief rapport-building before the conversation begins is appropriate.
- **Clarifying or exploratory questions about the prospect's domain**: "How often does that happen?", "What does that cost you?" — these are discovery questions, not pitches.
- **Asking the prospect to describe a specific topic area**: exploration, not pitching.
- **Confirming a pain the prospect named**: restating what the prospect already said = confirming understanding, not a leading question.
- **Asking about monetary or business impact of a stated problem**: this is a digging question, not a pitch.
- **Asking if the prospect has tried to solve the problem**: "have you looked for solutions?", "have you tried anything?" — this is qualification (testing whether pain is real enough they've actively sought solutions), not pitching or suggesting solutions.
- **A de-biasing permission slip**: softening a commitment ask with "if not, that's totally fine", "no worries if that doesn't work", "feel free to say no" is GOOD technique — it reduces polite-yes bias. It is never a leading question or a weak ask.
- **An honest plain "no"**: a direct negative answer ("No.", "not really", "we don't", "that hasn't come up") is a REAL answer — high-signal, not vague. Never flag it as hedging, and never push to convert a clear no.
- **A next step that is ALREADY secured**: once a concrete follow-up exists this call (a date/time named, a calendar invite promised or sent, a named owner), do NOT ask to secure another one — unless a NEW soft commitment appears afterwards."###;
