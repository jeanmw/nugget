//! Shared nudge-suppression primitives: stable rule-id normalization and
//! content similarity.
//!
//! The 2026-07 nudge review's single largest noise class (~35%) was
//! redundancy — the same advice re-fired because the 90s debounce keyed
//! on the model's free-text rule string ("VC-09" vs "VC-09 variant —
//! vision without mechanism" never matched), and because near-identical
//! advice crossed surfaces (nudge ↔ card) with no shared memory. These
//! helpers are used by the live coach loop, the surface gate's content
//! memory, AND the offline eval's replay driver + label matcher
//! (`nugget-eval` study 4), so live behavior and offline measurement
//! can't drift.

use std::collections::HashSet;

/// The closed rule-id vocabulary the discovery coach prompt is instructed
/// to emit (see `prompts::discovery` — "rule must be EXACTLY one of").
/// Sales/fundraising/custom modes key on their rulebook ids (S-02, F-04,
/// VC-01…) instead; deterministic sources use PACE-* / GEN-*.
pub const DISCOVERY_RULE_IDS: &[&str] = &[
    "pitching",
    "hypothetical",
    "leading",
    "approval_seeking",
    "compliment",
    "vague_answer",
    "soft_commit",
    "no_past_example",
    // Damage prevention (Pass-2.1: the demo-masked "we'll scam you"
    // paragraph got nothing) — shared id with sales, mask-exempt.
    "unforced_error",
    "proactive",
];

/// Canonical form of an id-like token, or None if it isn't one. Handles
/// lettered sub-ids (`s-12a` → `S-12a`, `f-03c` → `F-03c`): UPPERCASE
/// alpha prefix, digits, lowercase letter suffix — exactly how the
/// rulebooks spell them, so exact-match consumers (practice prosody's
/// `nudge_family` arms, custom-rule id lookups) keep working on the
/// normalized value. Input arrives already lowercased.
fn canonical_id_token(tok: &str) -> Option<String> {
    let (alpha, rest) = tok.split_once('-')?;
    if alpha.is_empty() || !alpha.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let digits_len = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let (digits, suffix) = rest.split_at(digits_len);
    if !(suffix.len() <= 2 && suffix.chars().all(|c| c.is_ascii_alphabetic())) {
        return None;
    }
    Some(format!("{}-{digits}{suffix}", alpha.to_ascii_uppercase()))
}

/// Normalize a model-returned rule string to a stable identity for
/// debounce/dedup/analytics keying: trim, strip a trailing parenthetical
/// and a trailing "variant", collapse whitespace. If the string starts
/// with an id-like token (`VC-09`, `S-02`, `GEN-05`, `PACE-01`) the
/// UPPERCASED id token alone is the identity (matching how rulebooks and
/// the deterministic observers spell them, so persisted rows stay
/// consistent across sources). Otherwise, if the text clearly names one
/// of the closed discovery ids, canonicalize to it (the model writes
/// "Accepting hypotheticals", "leading question", …).
pub fn normalize_rule(rule: &str) -> String {
    let mut s = rule.trim().to_lowercase();
    if s.ends_with(')') {
        if let Some(open) = s.rfind('(') {
            s.truncate(open);
        }
    }
    let mut s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(stripped) = s.strip_suffix(" variant") {
        s = stripped.trim_end().to_string();
    }
    let first = s
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
    if let Some(id) = canonical_id_token(first) {
        return id;
    }
    // Keyword canonicalization — ordered so more specific phrasings win
    // over generic substrings ("compliment … as commitment" is a
    // compliment rule, so "compliment" outranks "commitment"). This
    // fallback applies to EVERY mode (the loop doesn't know the mode):
    // for non-discovery modes it only engages when the model disobeyed
    // the exact-id instruction, and collapsing same-theme paraphrases to
    // one key is precisely what the debounce wants then.
    let canon: &[(&str, &str)] = &[
        ("approval", "approval_seeking"),
        ("compliment", "compliment"),
        ("soft commit", "soft_commit"),
        ("soft-commit", "soft_commit"),
        ("commitment", "soft_commit"),
        ("hypothetical", "hypothetical"),
        ("leading", "leading"),
        ("pitching", "pitching"),
        ("vague", "vague_answer"),
        ("hedging", "vague_answer"),
        ("past example", "no_past_example"),
        ("generic-problem", "no_past_example"),
        ("generic problem", "no_past_example"),
        ("generic-claim", "no_past_example"),
        ("generic claim", "no_past_example"),
        ("pin to past", "no_past_example"),
        ("proactive", "proactive"),
        ("dig deeper", "proactive"),
    ];
    // Single-word needles anchor at a token START with at most a short
    // inflection tail ("compliments" hits "compliment"; "misleading" must
    // NOT hit "leading" — the needle isn't at the token start). Multi-word
    // needles use plain substring.
    let tokens = token_set(&s);
    for (needle, id) in canon {
        let hit = if needle.contains(' ') || needle.contains('-') {
            s.contains(needle)
        } else {
            tokens
                .iter()
                .any(|t| t.starts_with(needle) && t.len() - needle.len() <= 2)
        };
        if hit {
            return (*id).to_string();
        }
    }
    s
}

/// Tokenization shared with the eval harness's join scorer — one
/// tokenizer for live dedup, offline matching, AND label joining, so the
/// three can't drift.
fn norm_tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn token_set(s: &str) -> HashSet<String> {
    norm_tokens(s).into_iter().collect()
}

/// Char trigrams over the whitespace-normalized lowercase text. Short
/// normalized strings (<3 chars) degrade to a single-element set so exact
/// matches still score 1.0.
pub fn trigram_set(s: &str) -> HashSet<String> {
    let norm = norm_tokens(s).join(" ");
    let chars: Vec<char> = norm.chars().collect();
    if chars.is_empty() {
        return HashSet::new();
    }
    if chars.len() < 3 {
        return std::iter::once(norm).collect();
    }
    chars.windows(3).map(|w| w.iter().collect()).collect()
}

/// Asymmetric containment: how much of `needle` is inside `hay`. Used by
/// the eval join's snippet scorer.
pub fn set_containment(needle: &HashSet<String>, hay: &HashSet<String>) -> f64 {
    if needle.is_empty() {
        return 0.0;
    }
    needle.intersection(hay).count() as f64 / needle.len() as f64
}

fn set_jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count();
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

/// Minimum token count on the SHORTER side before the containment path
/// engages — below this, generic stubs ("ask about budget") would match
/// half the card stream. Shared with the gate's quote-overlap check
/// (same failure mode: a 3-token quote fragment "contains" into
/// everything).
pub(crate) const CONTAINMENT_MIN_TOKENS: usize = 5;

/// Text similarity in [0, 1]: max of normalized token-set Jaccard and
/// char-trigram Jaccard (tokens catch reordered phrasings, trigrams
/// catch inflections), plus a containment path for the cross-surface
/// case — a ≤8-word nudge restated inside a longer guidance card never
/// clears symmetric Jaccard (the card's extra tokens dominate the
/// union), but if the shorter text's tokens sit almost wholly inside the
/// longer one, it's the same advice.
pub fn text_similarity(a: &str, b: &str) -> f64 {
    let (ta, tb) = (token_set(a), token_set(b));
    let tok = set_jaccard(&ta, &tb);
    let tri = set_jaccard(&trigram_set(a), &trigram_set(b));
    let (small, large) = if ta.len() <= tb.len() { (&ta, &tb) } else { (&tb, &ta) };
    let contain = if small.len() >= CONTAINMENT_MIN_TOKENS {
        set_containment(small, large)
    } else {
        0.0
    };
    tok.max(tri).max(contain)
}

/// Similarity floor above which two coaching items are "the same advice".
/// Near-verbatim only, deliberately: rating-1 nudges are often generic
/// phrasings ("Ask when that last happened") that legitimately recur on
/// new topics, so the dedup memory is short-windowed and this threshold
/// is high. Tune against Study 4 before loosening.
pub const CONTENT_SIM_THRESHOLD: f64 = 0.8;

// ── Answer-grace + probe-hold pre-checks (Phase 1 items 3 & 5) ───────

use crate::coach::coach_loop::Nudge;
use crate::coach::custom_mode::{CustomMode, RuleFamily, RuleTarget};
use crate::coach::general::QuestionRecency;

/// How long after a counterpart question the founder's talking is treated
/// as ANSWERING it. "Flagged mid-answer" was ~15% of review noise —
/// "stop pitching" while answering "so what does your product do?" is the
/// canonical trust-killer. 45s covers a substantive answer; a founder
/// still monologuing past it is fair game again.
pub const ANSWER_GRACE_SECS: f64 = 45.0;

/// Fundraising's shorter grace. Its F-rules are answer-QUALITY rules, so
/// a full 45s hold would blind them to the very thing they judge — but
/// the 2026-07-22 dogfood showed F-01/F-04 reflex-firing seconds into an
/// answer, before the founder could possibly have answered directly or
/// the "tangent" could prove to be one. 20s lets the answer land; a
/// violation still visible past it re-fires on the next tick.
pub const FUNDRAISING_ANSWER_GRACE_SECS: f64 = 20.0;

/// How many extra coach ticks (~12s each) a probe nudge may wait for the
/// counterpart's thread to settle before it's stale.
const PROBE_MAX_HELD_TICKS: u32 = 2;

/// Per-mode rule sets driving the pre-checks. Built once per coach-layer
/// generation (and per replayed session in the eval) so the live loop and
/// the replay driver share one policy.
#[derive(Debug, Clone, Default)]
pub struct PrecheckCfg {
    /// Normalized ids held during the answer-grace window: rules that
    /// flag the FOUNDER for talking/pitching, which misfire while the
    /// founder is answering a direct question.
    pub grace_rules: HashSet<String>,
    /// Normalized ids of momentum-critical conversion rules — NEVER held
    /// or grace-suppressed (a soft commitment evaporates in seconds).
    pub commit_rules: HashSet<String>,
    /// Normalized ids that are counterpart-anchored but NOT dig-deeper
    /// probes, so the probe-hold must not touch them. GEN-02 ("you
    /// haven't addressed their question") anchors on the counterpart's
    /// question, and its "already probing" drop would fire exactly when
    /// the founder dodges by asking their own question.
    pub hold_exempt: HashSet<String>,
    /// Whether the Demo/WindDown phase masks apply (item 6). False for
    /// General — its GEN-05/06 observations ARE the wind-down feature and
    /// its rules are structural, not content coaching.
    pub phase_masks_enabled: bool,
    /// Damage-prevention rules that stay live through Demo/WindDown
    /// (2026-07-22 Pass-2 dogfood: the demo mask silenced a press mode's
    /// own don't-say-that rules while the founder discussed a lawsuit on
    /// a screen-share). A sanctioned monologue sanctions the FORMAT, not
    /// the content: structure coaching pauses, "stop — you're hurting
    /// yourself" never does. Fundraising: F-04; custom: the author's
    /// StopAndRedirect rules.
    pub mask_exempt: HashSet<String>,
    /// Per-mode grace window (secs). Fundraising runs a shorter one — see
    /// `FUNDRAISING_ANSWER_GRACE_SECS`. The derived Default is 0.0, which
    /// is inert because the default `grace_rules` set is empty.
    pub grace_secs: f64,
    /// Typed-vocabulary policy (Track A): rule→type/severity mapping,
    /// fixed-label + teleprompter-shape flags. Lives here so the live
    /// loop and the eval replay apply IDENTICAL typing.
    pub typing: crate::coach::nudge_type::TypingPolicy,
}

impl PrecheckCfg {
    pub fn for_mode(mode_wire: &str, custom: Option<&CustomMode>) -> Self {
        let mut grace: HashSet<String> = HashSet::new();
        let mut commit: HashSet<String> = HashSet::new();
        let mut hold_exempt: HashSet<String> = HashSet::new();
        let mut mask_exempt: HashSet<String> = HashSet::new();
        if mode_wire == "fundraising" {
            // Unsolicited-weakness disclosure is damage-prevention — a
            // founder can hurt themselves mid-demo/mid-close as easily as
            // mid-pitch.
            mask_exempt.insert("F-04".into());
        }
        if matches!(mode_wire, "discovery" | "sales") {
            // Discovery/sales damage prevention (Pass-2.1: the demo mask
            // silenced everything while the founder joked about scamming
            // the prospect and broke an NDA on a screen-share) — same
            // rationale as F-04: a sanctioned monologue sanctions the
            // FORMAT, never self-damage.
            mask_exempt.insert("unforced_error".into());
        }
        match mode_wire {
            "discovery" => {
                grace.insert("pitching".into());
                commit.insert("soft_commit".into());
            }
            "sales" => {
                grace.extend(["S-02".to_string(), "S-03".to_string()]);
                commit.extend([
                    "S-05".to_string(),
                    "S-09".to_string(),
                    "S-11".to_string(),
                    "S-12b".to_string(),
                ]);
            }
            "fundraising" => {
                // F-01/F-04/F-05 judge the ANSWER, so they get only the
                // short fundraising grace (not the full 45s, which would
                // blind them to what they exist to judge). F-02 stays out:
                // numbers evasion is question-anchored and time-critical
                // by design, and it never misfired in dogfood.
                grace.extend(["F-01".to_string(), "F-04".to_string(), "F-05".to_string()]);
                commit.extend(["F-03a".to_string(), "F-03b".to_string(), "F-06".to_string()]);
            }
            "general" => {
                // The inverted misfire from Jean's corpus: "ask them a
                // question" while she was answering THEIR question.
                grace.insert("GEN-03".into());
                hold_exempt.insert("GEN-02".into());
            }
            _ => {}
        }
        if let Some(cm) = custom {
            // The built-in sets are hand-picked talking/pitching rules; the
            // custom equivalent needs a semantic filter on top of the
            // family/target sweep — a StopAndRedirect rule like "stop
            // reading your notes" has nothing to do with answering and must
            // not be grace-held.
            const TALKING_HINTS: &[&str] = &[
                "pitch", "talk", "monolog", "lectur", "sell", "explain", "story",
                "ramble", "dominat", "floor",
            ];
            for r in &cm.coach_rules {
                let id = normalize_rule(&r.id);
                match r.family {
                    RuleFamily::StopAndRedirect => {
                        // The author's stop-NOW rules are damage
                        // prevention: they never pause for a demo or a
                        // wind-down.
                        mask_exempt.insert(id.clone());
                        if r.target == RuleTarget::User {
                            let hay = format!("{} {}", r.name, r.trigger).to_lowercase();
                            if TALKING_HINTS.iter().any(|h| hay.contains(h)) {
                                grace.insert(id);
                            }
                        }
                    }
                    RuleFamily::CommercialAction => {
                        commit.insert(id);
                    }
                    _ => {}
                }
            }
        }
        Self {
            grace_rules: grace,
            commit_rules: commit,
            hold_exempt,
            phase_masks_enabled: mode_wire != "general",
            mask_exempt,
            grace_secs: if mode_wire == "fundraising" {
                FUNDRAISING_ANSWER_GRACE_SECS
            } else {
                ANSWER_GRACE_SECS
            },
            typing: crate::coach::nudge_type::TypingPolicy::for_mode(mode_wire, custom),
        }
    }

    /// Items 4+6: deterministic-state masks, applied after hygiene and
    /// answer-grace. Commit-family rules pass phases freely (a wind-down
    /// unlocks exactly one — enforced by the caller's flag) but are
    /// dropped once a concrete follow-up is ALREADY secured and no new
    /// soft commitment re-armed the family; content rules are masked
    /// during Demo and WindDown segments.
    pub(crate) fn state_mask(
        &self,
        nudge: &Nudge,
        signals: &crate::coach::phase::DetSignals,
    ) -> StateMaskVerdict {
        if self.commit_rules.contains(&nudge.rule) {
            if signals.commit_already_secured(nudge.t_anchor) {
                return StateMaskVerdict::DropSecured;
            }
            return StateMaskVerdict::Pass;
        }
        if self.phase_masks_enabled
            && !matches!(signals.phase(), crate::coach::phase::CallPhase::Normal)
            && !self.mask_exempt.contains(&nudge.rule)
        {
            return StateMaskVerdict::DropPhase;
        }
        StateMaskVerdict::Pass
    }

    /// Item 3: hold "stop pitching"-shaped fires while the founder is
    /// inside the grace window after a direct counterpart question — the
    /// flagged moment is (part of) the answer, not a violation. The
    /// question must also be the counterpart's newest SUBSTANTIVE turn:
    /// once they've taken a real turn after it (not backchannel), the Q&A
    /// completed and a fresh founder monologue is fair game — otherwise a
    /// stray "what do you mean?" grants 45s of blanket pitching immunity.
    pub(crate) fn answer_grace_blocked(&self, nudge: &Nudge, recency: &QuestionRecency) -> bool {
        if !self.grace_rules.contains(&nudge.rule) {
            return false;
        }
        recency.last_counterpart_question_t.is_some_and(|qt| {
            nudge.t_anchor >= qt
                && nudge.t_anchor - qt < self.grace_secs
                && recency.last_substantive_counterpart_t <= qt
        })
    }
}

// ── Exclusion-list enforcement + evidence hygiene (Phase 1 item 8) ───
//
// The review's exclusion-list false positives (~8% of noise) and leaked
// internals (9 items in Jean's corpus) are lexically checkable in Rust —
// the prompt already states these exclusions, but the model violates
// them under exactly the agreeability pressure the prompt warns about.

/// The de-biasing permission slip: softening a commitment ask with "if
/// no, that's fine" is GOOD technique the pitching/leading rules flagged
/// on three separate review calls. Conditional forms only ("that's fine"
/// alone is filler), and never when the same quote carries an actual
/// leading marker — "that's fine, but don't you think…" is still leading.
fn is_permission_slip(quote: &str) -> bool {
    const SLIPS: &[&str] = &[
        "if no",
        "if not, that",
        "fine if not",
        "totally fine if",
        "that's totally fine",
        "no worries if",
        "no pressure",
        "feel free to say no",
        "okay to say no",
        "okay if not",
    ];
    const LEADING_MARKERS: &[&str] = &[
        "don't you think",
        "wouldn't you",
        "isn't it",
        "doesn't that",
        "right?",
        "i'm assuming",
        "you probably",
    ];
    let lower = quote.to_lowercase();
    SLIPS.iter().any(|p| lower.contains(p)) && !LEADING_MARKERS.iter().any(|m| lower.contains(m))
}

/// An honest plain "no" — a real, high-signal answer the vague-answer
/// rule kept flagging as hedging. The negative must LEAD the (short)
/// answer, and hedging markers anywhere disqualify — "no, it depends,
/// hard to say" is still vague.
fn is_honest_negative(quote: &str) -> bool {
    let lower = quote.to_lowercase();
    let trimmed = lower.trim();
    if trimmed.split_whitespace().count() > 6 {
        return false;
    }
    const HEDGES: &[&str] = &["depends", "hard to say", "maybe", "kind of", "sort of", "i guess"];
    if HEDGES.iter().any(|h| trimmed.contains(h)) {
        return false;
    }
    const OPENERS: &[&str] = &[
        "no.",
        "no,",
        "no ",
        "nope",
        "not really",
        "we don't",
        "we haven't",
        "i don't think so",
        "that hasn't",
        "hasn't happened",
        "can't say it has",
    ];
    trimmed == "no" || OPENERS.iter().any(|p| trimmed.starts_with(p))
}

/// A recapping / confirming-understanding move — good active listening
/// the pitching/leading rules misread (pitching-family precision was 25%).
fn is_recap(quote: &str) -> bool {
    const PATTERNS: &[&str] = &[
        "so it sounds like",
        "sounds like the",
        "if i'm hearing you",
        "if i heard you",
        "what i'm hearing",
        "just to make sure i understand",
        "just to confirm",
        "to recap",
        "to summarize",
        "so you're saying",
        "am i understanding",
        "let me play that back",
    ];
    let lower = quote.to_lowercase();
    PATTERNS.iter().any(|p| lower.contains(p))
}

/// Nudge text that leaks pipeline internals at the founder — seat tokens,
/// prompt headers, stat lines (9 leaked items in Jean's corpus).
pub(crate) fn leaks_internals(text: &str) -> bool {
    const SEATS: &[&str] = &[
        "FOUNDER", "PROSPECT", "INVESTOR", "CUSTOMER", "CANDIDATE", "SOURCE", "CLIENT", "TEAM",
    ];
    if SEATS.iter().any(|s| {
        [format!("{s}:"), format!("{s} 1"), format!("{s} 2")]
            .iter()
            .any(|tok| text.contains(tok.as_str()))
    }) {
        return true;
    }
    let lower = text.to_lowercase();
    lower.contains("##")
        || lower.contains("speaker stats")
        || lower.contains("new utterances")
        || lower.contains("evidence_quote")
        || lower.contains("rolling window")
        || lower.contains("t_anchor")
}

/// Body-shape enforcement (Track A §8.3; revised to the DIRECTIVE voice
/// after the 2026-07-23 Pass-2.1 dogfood — the body is tight advice
/// naming the move, no longer a first-person teleprompter script).
/// Three layers, in order:
///
/// 1. STRIP filler openers ("Got it—", "Hold on—", "Before you go,"):
///    the dogfood's rating-1 nudges were good advice wearing filler hats
///    — dropping them for the hat would be wrong, so the hat comes off
///    instead. Attention-grabber hats strip on punctuation only ("Tell
///    me about the last time…" is a legitimate card body).
/// 2. DROP praise/reassurance anywhere in the body ("you're doing fine —
///    keep going" shipped to a founder listing every country on Earth).
///    Silence IS the positive signal; a reassurance nudge is the
///    agreeability failure the prompts are armored against, enforced.
/// 3. DROP advice-about-advice openers and over-length bodies
///    (`max_words` sits above each surface's prompted target so only
///    real prose drift is caught: nudges prompt 8/hard-14, cards ≤20).
///
/// Returns the cleaned body, or Err(reason) when the item must drop.
/// Builtin modes only — authored custom bodies follow the author's
/// register.
pub(crate) fn teleprompter_shape(text: &str, max_words: usize) -> Result<String, &'static str> {
    const FILLER_OPENERS: &[&str] = &[
        "got it",
        "great question",
        "great",
        "okay",
        "ok",
        "alright",
        "sure",
        "nice",
        "perfect",
        "good",
        "understood",
        "makes sense",
        "fair enough",
        "love it",
    ];
    // Attention-grabber hats ("Hold on—before you pitch more…", "Before
    // you go, can we…", "Tell me — what's the biggest…") — Pass-2.1's
    // leaked filler class. These strip only when followed by PUNCTUATION:
    // a plain space would mangle legitimate bodies ("Tell me about the
    // last time…" is a prescribed guidance-card shape).
    const PUNCT_ONLY_FILLERS: &[&str] = &[
        "before you go",
        "hold on",
        "hang on",
        "wait",
        "listen",
        "look",
        "one more thing",
        "real quick",
        "quick thing",
        "by the way",
        "tell me",
    ];
    const PRAISE: &[&str] = &[
        "you're doing fine",
        "you're doing great",
        "you're doing well",
        "youre doing fine",
        "keep going",
        "keep it up",
        "well done",
        "good job",
        "great job",
        "nailing it",
        "on the right track",
        "you got this",
        "doing a great job",
    ];
    const BANNED_OPENERS: &[&str] = &[
        "consider ",
        "try to ",
        "try asking",
        "you could ",
        "you should ",
        "you might ",
        "think about ",
        "make sure ",
        "maybe ask",
        "it would be",
        "remember to ",
        "don't forget",
    ];

    let mut body = text.trim().to_string();
    // Peel filler hats (at most a few — "Got it — okay, so ask…").
    for _ in 0..3 {
        let lower = body.to_lowercase();
        let filler = FILLER_OPENERS
            .iter()
            .find(|f| {
                lower.starts_with(**f)
                    && matches!(
                        lower[f.len()..].chars().next(),
                        Some('—' | '-' | ',' | ':' | '!' | '.' | ' ')
                    )
            })
            .or_else(|| {
                PUNCT_ONLY_FILLERS.iter().find(|f| {
                    // Skip spaces before the punctuation check: "Tell me —
                    // what's…" has a space before its em-dash, while plain
                    // "tell me about…" (space then a word) stays intact.
                    lower.starts_with(**f)
                        && matches!(
                            lower[f.len()..].trim_start_matches(' ').chars().next(),
                            Some('—' | '-' | ',' | ':' | '!' | '.')
                        )
                })
            });
        let Some(filler) = filler else {
            break;
        };
        let rest = body[filler.len()..]
            .trim_start_matches(['—', '-', ',', ':', '!', '.', ' '])
            .to_string();
        if rest.is_empty() {
            break;
        }
        body = rest;
    }
    // Capitalize the surviving sentence head so a stripped body still
    // reads clean ("when works best…" → "When works best…").
    let mut chars = body.chars();
    if let Some(first) = chars.next() {
        body = first.to_uppercase().collect::<String>() + chars.as_str();
    }

    let lower = body.to_lowercase();
    if PRAISE.iter().any(|p| lower.contains(p)) {
        return Err("praise/reassurance body (silence is the positive signal)");
    }
    if BANNED_OPENERS.iter().any(|b| lower.starts_with(b)) {
        return Err("advice-about-advice opener (body must name the move)");
    }
    if lower.split_whitespace().count() > max_words {
        return Err("body exceeds the glanceable-length cap");
    }
    Ok(body)
}

pub(crate) fn hygiene_rejection(
    rule: &str,
    text: &str,
    evidence_quote: &str,
    quote_matched_new_section: bool,
) -> Option<&'static str> {
    if leaks_internals(text) {
        return Some("nudge text leaks pipeline internals");
    }
    // A non-empty quote that matches nothing in the NEW section is
    // fabricated or cites Context — either way the anchor is a guess and
    // the flag untrustworthy. (Empty quotes pass: state-dependent rules
    // legitimately cite absence. Matching tolerates a trimmed tail — the
    // anchor matcher compares the first ~40 chars verbatim — so this
    // guards the ANCHOR's authenticity, not every character of the tail.)
    if !evidence_quote.trim().is_empty() && !quote_matched_new_section {
        return Some("evidence quote is not a verbatim NEW-section substring");
    }
    match rule {
        "leading" | "approval_seeking" if is_permission_slip(evidence_quote) => {
            Some("permission slip misread as leading")
        }
        "pitching" | "leading" if is_recap(evidence_quote) => {
            Some("recap/confirming-understanding misread as a violation")
        }
        "vague_answer" if is_honest_negative(evidence_quote) => {
            Some("honest plain 'no' misread as hedging")
        }
        _ => None,
    }
}

/// Item 5: thread-settling for probe nudges. A probe (counterpart-anchored
/// dig/verify advice) waits ~one tick for the counterpart's thread to
/// close before surfacing — "premature fires" (the counterpart answers the
/// probe unprompted seconds later) were ~12% of review noise, and the
/// uptake data says ~10s of latency on this class is free. Founder-behavior
/// violations and commit-family conversions are never held.
#[derive(Default)]
pub(crate) struct ProbeHold {
    pending: Option<Pending>,
}

struct Pending {
    nudge: Nudge,
    /// Newest counterpart utterance t_end when last checked — "the thread
    /// is still open" = this advanced since.
    counterpart_t: f64,
    held_ticks: u32,
}

pub(crate) enum StateMaskVerdict {
    Pass,
    /// A concrete next step is already secured — the ask is redundant.
    DropSecured,
    /// The call is in a Demo/WindDown segment — content rules are masked.
    DropPhase,
}

pub(crate) enum OfferOutcome {
    Fire(Nudge),
    Held {
        /// A previously pending probe was replaced (never shown) — the
        /// caller counts it as a settle drop so telemetry sees the class.
        superseded: bool,
    },
}

pub(crate) enum ProbeTickOutcome {
    /// Nothing pending (or still held).
    None,
    /// The thread settled (or the max hold elapsed) — surface the held
    /// nudge now. The hold is PURE DELAY, never suppression: an earlier
    /// already-probing drop (founder asked a question after the anchor)
    /// cost a gold rating-1 in four straight replay runs, because after a
    /// vague answer the founder's next question is usually MOVING ON, not
    /// probing — the exact moment the accept-class rules exist to catch.
    Emit(Nudge),
}

impl ProbeHold {
    /// Offer a fresh nudge. `Fire` = surface it NOW; `Held` = it's
    /// probe-shaped and waits a tick. A newer probe replaces an older
    /// pending one (the newer moment supersedes) but INHERITS its hold
    /// clock — otherwise a sustained counterpart monologue producing a
    /// fresh probe every tick would reset the cap forever and nothing
    /// would ever surface.
    pub(crate) fn offer(
        &mut self,
        nudge: Nudge,
        anchored_on_counterpart: bool,
        cfg: &PrecheckCfg,
        recency: &QuestionRecency,
    ) -> OfferOutcome {
        let is_probe = anchored_on_counterpart
            && !cfg.commit_rules.contains(&nudge.rule)
            && !cfg.hold_exempt.contains(&nudge.rule);
        if !is_probe {
            return OfferOutcome::Fire(nudge);
        }
        let (superseded, inherited_ticks) = match self.pending.take() {
            Some(old) => (true, old.held_ticks),
            None => (false, 0),
        };
        self.pending = Some(Pending {
            nudge,
            counterpart_t: recency.last_counterpart_utt_t,
            held_ticks: inherited_ticks,
        });
        OfferOutcome::Held { superseded }
    }

    /// Run once per coach tick BEFORE processing the model's new output,
    /// with fresh transcript facts. At most one outcome per tick.
    pub(crate) fn tick(&mut self, recency: &QuestionRecency) -> ProbeTickOutcome {
        let Some(mut p) = self.pending.take() else {
            return ProbeTickOutcome::None;
        };
        if recency.last_counterpart_utt_t > p.counterpart_t
            && p.held_ticks < PROBE_MAX_HELD_TICKS
        {
            // Thread still open: they kept talking since we last looked.
            p.held_ticks += 1;
            p.counterpart_t = recency.last_counterpart_utt_t;
            self.pending = Some(p);
            return ProbeTickOutcome::None;
        }
        // Settled, or max hold reached — surface it (late beats never).
        ProbeTickOutcome::Emit(p.nudge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_strips_filler_hats_and_attention_grabbers() {
        // Acknowledgment fillers strip on any separator (incl. space).
        assert_eq!(
            teleprompter_shape("Perfect—ask them to circle back Friday", 14).unwrap(),
            "Ask them to circle back Friday"
        );
        // Attention-grabber hats strip on PUNCTUATION only — the
        // 2026-07-23 leaked class.
        assert_eq!(
            teleprompter_shape("Before you go, ask for a specific time", 14).unwrap(),
            "Ask for a specific time"
        );
        assert_eq!(
            teleprompter_shape("Hold on—ask what chlorine problem they face", 14).unwrap(),
            "Ask what chlorine problem they face"
        );
        assert_eq!(
            teleprompter_shape("Tell me — what's the biggest blocker today?", 24).unwrap(),
            "What's the biggest blocker today?"
        );
        // ...but a SPACE after an attention-grabber is a real sentence:
        // "Tell me about the last time…" is a prescribed card shape.
        assert_eq!(
            teleprompter_shape("Tell me about the last time that happened", 24).unwrap(),
            "Tell me about the last time that happened"
        );
    }

    #[test]
    fn shape_drops_praise_and_overlength() {
        assert!(teleprompter_shape("You're doing fine — keep going", 14).is_err());
        assert!(teleprompter_shape("Consider asking about their budget process", 14).is_err());
        let long = "Ask them about every single one of the many things they mentioned earlier in this very long call today";
        assert!(teleprompter_shape(long, 14).is_err());
        assert!(teleprompter_shape(long, 24).is_ok(), "cap is per-surface");
    }

    #[test]
    fn rule_id_token_wins_and_uppercases() {
        assert_eq!(normalize_rule("VC-09: traction inflation"), "VC-09");
        assert_eq!(normalize_rule("gen-05 wind-down"), "GEN-05");
        assert_eq!(normalize_rule("S-02 Premature pitch"), "S-02");
        assert_eq!(normalize_rule("PF-03 (late variant)"), "PF-03");
        assert_eq!(normalize_rule("PACE-01"), "PACE-01");
    }

    #[test]
    fn lettered_sub_ids_keep_rulebook_casing() {
        // Practice prosody's nudge_family matches "S-12b"/"F-03c"
        // case-sensitively — the canonical form must be exactly how the
        // rulebooks spell them.
        assert_eq!(normalize_rule("S-12b"), "S-12b");
        assert_eq!(normalize_rule("s-12B late escalation"), "S-12b");
        assert_eq!(normalize_rule("F-03c: compliment as data"), "F-03c");
        assert_eq!(normalize_rule("GEN-01a"), "GEN-01a");
        // A long tail is not an id ("S-12variant" style garbage).
        assert_eq!(normalize_rule("s-12variant"), "s-12variant");
    }

    #[test]
    fn canon_needles_anchor_at_token_start() {
        // "misleading" must not canonicalize to "leading"; inflections of
        // a real needle still hit.
        assert_eq!(normalize_rule("misleading framing"), "misleading framing");
        assert_eq!(normalize_rule("compliments accepted"), "compliment");
        // A compliment rule mentioning "commitment" is a compliment rule.
        assert_eq!(normalize_rule("compliment accepted as commitment"), "compliment");
        // Sales' unlabelled cross-mode detectors map to the past-anchor id.
        assert_eq!(normalize_rule("generic-claim"), "no_past_example");
        assert_eq!(normalize_rule("Pin to past"), "no_past_example");
    }

    #[test]
    fn discovery_free_text_canonicalizes() {
        assert_eq!(normalize_rule("Accepting hypotheticals"), "hypothetical");
        assert_eq!(normalize_rule("founder drifts into hypotheticals"), "hypothetical");
        assert_eq!(normalize_rule("Leading question"), "leading");
        assert_eq!(normalize_rule("leading questions (framing)"), "leading");
        assert_eq!(normalize_rule("Pitching instead of exploring"), "pitching");
        assert_eq!(normalize_rule("accepting compliments"), "compliment");
        assert_eq!(normalize_rule("Accepting vague or hedging answers"), "vague_answer");
        assert_eq!(normalize_rule("accepting soft commitments"), "soft_commit");
        assert_eq!(normalize_rule("Approval-seeking"), "approval_seeking");
        assert_eq!(
            normalize_rule("Generic-problem claim with no past example"),
            "no_past_example"
        );
        assert_eq!(normalize_rule("proactive"), "proactive");
        // Already-canonical ids pass through.
        for id in DISCOVERY_RULE_IDS {
            assert_eq!(normalize_rule(id), *id);
        }
    }

    #[test]
    fn rule_strips_parenthetical_and_variant() {
        assert_eq!(normalize_rule("Pitching (mid-call)"), "pitching");
        assert_eq!(normalize_rule("  Dig   Deeper  "), "proactive");
        assert_eq!(normalize_rule("wind-down"), "wind-down");
    }

    #[test]
    fn similarity_identical_and_disjoint() {
        assert_eq!(text_similarity("Stop pitching now", "stop pitching now"), 1.0);
        assert_eq!(text_similarity("alpha beta", "gamma delta"), 0.0);
        assert_eq!(text_similarity("", ""), 0.0);
    }

    #[test]
    fn similarity_near_verbatim_clears_threshold_but_different_advice_does_not() {
        assert!(
            text_similarity(
                "Ask when that last happened",
                "Ask when that last happened."
            ) >= CONTENT_SIM_THRESHOLD
        );
        assert!(
            text_similarity(
                "Ask what that costs them today",
                "Ask when that last happened"
            ) < CONTENT_SIM_THRESHOLD
        );
        // The redundancy class: same advice, trivially reworded.
        assert!(
            text_similarity(
                "Pin down a date for the follow-up",
                "Pin down a date for that follow-up"
            ) >= CONTENT_SIM_THRESHOLD
        );
    }

    fn nudge(rule: &str, t_anchor: f64) -> Nudge {
        Nudge {
            emoji: "🎯".into(),
            label: "Test".into(),
            text: format!("advice for {rule}"),
            severity: "critical".into(),
            rule: rule.into(),
            evidence_quote: String::new(),
            t_anchor,
            nudge_type: None,
        }
    }

    fn recency(latest: f64, counterpart_utt: f64, counterpart_q: Option<f64>, user_q: Option<f64>) -> QuestionRecency {
        QuestionRecency {
            latest_t_end: latest,
            last_counterpart_utt_t: counterpart_utt,
            // Tests treat the question itself as the newest substantive
            // counterpart turn unless they say otherwise.
            last_substantive_counterpart_t: counterpart_q.unwrap_or(0.0),
            last_counterpart_question_t: counterpart_q,
            last_user_question_t: user_q,
        }
    }

    #[test]
    fn hygiene_rejects_the_review_exclusion_classes() {
        // Permission slip flagged as leading (three separate review calls).
        assert!(hygiene_rejection(
            "leading",
            "Ask it neutrally",
            "and if no, that's totally fine, but would you intro us?",
            true
        )
        .is_some());
        // Honest plain "no" flagged as vague.
        assert!(hygiene_rejection("vague_answer", "Pin it down", "No, not really.", true).is_some());
        // But a LONG hedging answer containing "not really" is still vague.
        assert!(hygiene_rejection(
            "vague_answer",
            "Pin it down",
            "not really sure, I mean it kind of depends on the week and who's asking honestly",
            true
        )
        .is_none());
        // Recap flagged as pitching.
        assert!(hygiene_rejection(
            "pitching",
            "Stop pitching",
            "so it sounds like capacity is the main bottleneck for you",
            true
        )
        .is_some());
        // Leaked internals in the nudge text.
        assert!(hygiene_rejection(
            "compliment",
            "PROSPECT 2: sounds great — ask for specifics",
            "sounds great",
            true
        )
        .is_some());
        assert!(leaks_internals("founder 62% | prospect 38% ## Speaker stats"));
        // Fabricated quote (non-empty, unmatched).
        assert!(
            hygiene_rejection("pitching", "Stop pitching", "we can 10x your revenue", false)
                .is_some()
        );
        // Empty quote passes (state-dependent rules cite absence)…
        assert!(hygiene_rejection("S-09", "Name what's missing", "", false).is_none());
        // …and a clean flag passes untouched.
        assert!(hygiene_rejection(
            "pitching",
            "Ask about their world",
            "we built a platform that does everything",
            true
        )
        .is_none());
    }

    #[test]
    fn answer_grace_holds_pitching_inside_the_window_only() {
        let cfg = PrecheckCfg::for_mode("discovery", None);
        // Counterpart asked at t=100; founder flagged for pitching at t=120
        // — they're answering. Same flag at t=160 (past 45s) is fair game.
        let r = recency(125.0, 110.0, Some(100.0), None);
        assert!(cfg.answer_grace_blocked(&nudge("pitching", 120.0), &r));
        assert!(!cfg.answer_grace_blocked(&nudge("pitching", 160.0), &r));
        // A flag anchored BEFORE the question isn't an answer to it.
        assert!(!cfg.answer_grace_blocked(&nudge("pitching", 90.0), &r));
        // Non-grace rules pass through; no counterpart question ever = pass.
        assert!(!cfg.answer_grace_blocked(&nudge("compliment", 120.0), &r));
        let no_q = recency(125.0, 110.0, None, None);
        assert!(!cfg.answer_grace_blocked(&nudge("pitching", 120.0), &no_q));
    }

    #[test]
    fn precheck_cfg_builds_per_mode_sets() {
        let d = PrecheckCfg::for_mode("discovery", None);
        assert!(d.grace_rules.contains("pitching"));
        assert!(d.commit_rules.contains("soft_commit"));
        let s = PrecheckCfg::for_mode("sales", None);
        assert!(s.grace_rules.contains("S-02"));
        assert!(s.commit_rules.contains("S-09"));
        let g = PrecheckCfg::for_mode("general", None);
        assert!(g.grace_rules.contains("GEN-03"));
        // Fundraising: answer-quality rules get the SHORT grace only.
        let f = PrecheckCfg::for_mode("fundraising", None);
        assert!(f.grace_rules.contains("F-01"));
        assert!(f.grace_rules.contains("F-04"));
        assert!(f.grace_rules.contains("F-05"));
        assert!(!f.grace_rules.contains("F-02"), "numbers evasion is time-critical");
        assert!(f.commit_rules.contains("F-06"));
        assert_eq!(f.grace_secs, FUNDRAISING_ANSWER_GRACE_SECS);
        assert_eq!(d.grace_secs, ANSWER_GRACE_SECS);
    }

    #[test]
    fn fundraising_grace_is_short_and_rule_scoped() {
        // Dogfood 2026-07-22: F-01 fired 0s and F-04 12s into an answer —
        // reflex flags on answers that hadn't had a chance to land. The
        // 20s window holds those; past it, mid-answer critique resumes
        // (that's what F-rules are FOR, hence not the 45s default).
        let cfg = PrecheckCfg::for_mode("fundraising", None);
        let r = recency(115.0, 110.0, Some(100.0), None);
        assert!(cfg.answer_grace_blocked(&nudge("F-01", 112.0), &r));
        assert!(cfg.answer_grace_blocked(&nudge("F-04", 119.0), &r));
        assert!(!cfg.answer_grace_blocked(&nudge("F-04", 125.0), &r), "past 20s is fair game");
        // F-02 is not grace-scoped even inside the window.
        assert!(!cfg.answer_grace_blocked(&nudge("F-02", 112.0), &r));
    }

    #[test]
    fn probe_hold_emits_once_the_thread_settles() {
        let cfg = PrecheckCfg::for_mode("discovery", None);
        let mut hold = ProbeHold::default();
        // Counterpart-anchored probe: held.
        let r0 = recency(100.0, 100.0, None, None);
        assert!(matches!(
            hold.offer(nudge("vague_answer", 100.0), true, &cfg, &r0),
            OfferOutcome::Held { superseded: false }
        ));
        // Next tick: counterpart said nothing new → thread settled → emit.
        let r1 = recency(102.0, 100.0, None, None);
        match hold.tick(&r1) {
            ProbeTickOutcome::Emit(n) => assert_eq!(n.rule, "vague_answer"),
            _ => panic!("expected Emit"),
        }
        // Nothing pending afterwards.
        assert!(matches!(hold.tick(&r1), ProbeTickOutcome::None));
    }

    #[test]
    fn probe_hold_is_pure_delay_even_when_founder_asks_a_question() {
        // A founder question after the anchor used to drop the held probe
        // ("already probing") — but after a vague answer the founder's
        // next question is usually MOVING ON, and the drop cost a gold
        // rating-1 in four straight replay runs. The hold now only delays.
        let cfg = PrecheckCfg::for_mode("discovery", None);
        let mut hold = ProbeHold::default();
        let r0 = recency(100.0, 100.0, None, None);
        assert!(matches!(
            hold.offer(nudge("compliment", 100.0), true, &cfg, &r0),
            OfferOutcome::Held { .. }
        ));
        // Founder asked a question after the anchor; thread settled.
        let r1 = recency(110.0, 100.0, None, Some(108.0));
        match hold.tick(&r1) {
            ProbeTickOutcome::Emit(n) => assert_eq!(n.rule, "compliment"),
            _ => panic!("expected Emit — the hold never drops"),
        }
    }

    #[test]
    fn probe_hold_emits_at_max_hold_even_if_thread_stays_open() {
        // A probe about a LONG counterpart story is the advice the founder
        // most needs — max hold surfaces it late rather than dropping it.
        let cfg = PrecheckCfg::for_mode("discovery", None);
        let mut hold = ProbeHold::default();
        let r0 = recency(100.0, 100.0, None, None);
        assert!(matches!(
            hold.offer(nudge("no_past_example", 100.0), true, &cfg, &r0),
            OfferOutcome::Held { .. }
        ));
        // Ticks 1 and 2: counterpart keeps elaborating — still held.
        assert!(matches!(
            hold.tick(&recency(112.0, 111.0, None, None)),
            ProbeTickOutcome::None
        ));
        assert!(matches!(
            hold.tick(&recency(124.0, 123.0, None, None)),
            ProbeTickOutcome::None
        ));
        // Tick 3: still talking — max hold reached, surfaces anyway.
        match hold.tick(&recency(136.0, 135.0, None, None)) {
            ProbeTickOutcome::Emit(n) => assert_eq!(n.rule, "no_past_example"),
            _ => panic!("expected Emit at max hold"),
        }
    }

    #[test]
    fn answer_grace_closes_once_counterpart_takes_a_substantive_turn() {
        // "what do you mean?" at t=100, founder answers, counterpart takes
        // a real 5s turn at t=115-120, founder then launches an unprompted
        // pitch at t=130 — the Q&A completed; no immunity.
        let cfg = PrecheckCfg::for_mode("discovery", None);
        let mut r = recency(132.0, 120.0, Some(100.0), None);
        r.last_substantive_counterpart_t = 120.0;
        assert!(!cfg.answer_grace_blocked(&nudge("pitching", 130.0), &r));
        // Backchannel after the question (not substantive) keeps the
        // grace window open.
        let mut r = recency(132.0, 120.0, Some(100.0), None);
        r.last_substantive_counterpart_t = 100.0;
        assert!(cfg.answer_grace_blocked(&nudge("pitching", 130.0), &r));
    }

    #[test]
    fn custom_grace_rules_require_a_talking_shaped_trigger() {
        use crate::coach::custom_mode::{
            MethodologyRule, ModeSource, RuleExample,
        };
        fn rule(id: &str, name: &str, trigger: &str, family: RuleFamily) -> MethodologyRule {
            MethodologyRule {
                id: id.into(),
                name: name.into(),
                family,
                trigger: trigger.into(),
                examples: Vec::<RuleExample>::new(),
                nudge_action: "do the thing".into(),
                emoji_default: "X".into(),
                target: RuleTarget::User,
                lexical_match: None,
                timer_match: None,
            }
        }
        let cm = CustomMode {
            id: "cm_x".into(),
            slug: "x".into(),
            label: "X".into(),
            emoji: "X".into(),
            accent_color: "#000".into(),
            persona: "p".into(),
            one_liner: "o".into(),
            coach_rules: vec![
                rule("CX-01", "Pitching mid-interview", "USER shifts to selling their product.", RuleFamily::StopAndRedirect),
                rule("CX-02", "Notes crutch", "USER reads their notes verbatim.", RuleFamily::StopAndRedirect),
                rule("CX-03", "Close it", "A concrete next step is overdue.", RuleFamily::CommercialAction),
            ],
            guidance_focus: vec![],
            shared_triggers: vec![],
            nudge_level: 3,
            user_label: None,
            counterpart_label: None,
            source: ModeSource {
                free_form_description: "d".into(),
                ingested_urls: vec![],
                compiled_at: 0,
                compiler_model: "t".into(),
            },
            version: 1,
        };
        let cfg = PrecheckCfg::for_mode("custom:cm_x", Some(&cm));
        assert!(cfg.grace_rules.contains("CX-01"), "talking-shaped rule is grace-held");
        assert!(!cfg.grace_rules.contains("CX-02"), "notes rule has nothing to do with answering");
        assert!(cfg.commit_rules.contains("CX-03"));
    }

    #[test]
    fn probe_hold_never_holds_founder_anchored_or_commit_rules() {
        let cfg = PrecheckCfg::for_mode("discovery", None);
        let mut hold = ProbeHold::default();
        let r = recency(100.0, 100.0, None, None);
        // Founder-anchored: instant.
        assert!(matches!(
            hold.offer(nudge("leading", 100.0), false, &cfg, &r),
            OfferOutcome::Fire(_)
        ));
        // Commit-family, even counterpart-anchored: instant (the moment
        // evaporates in seconds).
        assert!(matches!(
            hold.offer(nudge("soft_commit", 100.0), true, &cfg, &r),
            OfferOutcome::Fire(_)
        ));
        // Hold-exempt (GEN-02 in general mode): counterpart-anchored but
        // never a probe — instant.
        let g = PrecheckCfg::for_mode("general", None);
        assert!(matches!(
            hold.offer(nudge("GEN-02", 100.0), true, &g, &r),
            OfferOutcome::Fire(_)
        ));
    }

    #[test]
    fn newer_probe_supersedes_but_inherits_the_hold_clock() {
        let cfg = PrecheckCfg::for_mode("discovery", None);
        let mut hold = ProbeHold::default();
        let r = recency(100.0, 100.0, None, None);
        assert!(matches!(
            hold.offer(nudge("compliment", 100.0), true, &cfg, &r),
            OfferOutcome::Held { superseded: false }
        ));
        let r2 = recency(112.0, 112.0, None, None);
        assert!(matches!(
            hold.offer(nudge("vague_answer", 112.0), true, &cfg, &r2),
            OfferOutcome::Held { superseded: true }
        ));
        // Settles → the NEWER one emits.
        let r3 = recency(114.0, 112.0, None, None);
        match hold.tick(&r3) {
            ProbeTickOutcome::Emit(n) => assert_eq!(n.rule, "vague_answer"),
            _ => panic!("expected Emit of the superseding probe"),
        }

        // Clock inheritance: a sustained monologue producing a fresh probe
        // every tick must still hit the max-hold cap and surface something.
        let mut hold = ProbeHold::default();
        let mut t = 100.0;
        assert!(matches!(
            hold.offer(nudge("compliment", t), true, &cfg, &recency(t, t, None, None)),
            OfferOutcome::Held { .. }
        ));
        for i in 0..PROBE_MAX_HELD_TICKS {
            t += 12.0;
            // Thread still open each tick…
            assert!(matches!(
                hold.tick(&recency(t, t, None, None)),
                ProbeTickOutcome::None
            ), "tick {i} should still hold");
            // …and a fresh probe replaces the pending one, inheriting ticks.
            assert!(matches!(
                hold.offer(nudge("vague_answer", t), true, &cfg, &recency(t, t, None, None)),
                OfferOutcome::Held { superseded: true }
            ));
        }
        // Next tick: cap reached — surfaces despite the open thread.
        t += 12.0;
        assert!(matches!(
            hold.tick(&recency(t, t, None, None)),
            ProbeTickOutcome::Emit(_)
        ));
    }

    #[test]
    fn containment_catches_a_nudge_restated_inside_a_longer_card() {
        // Cross-surface case: symmetric Jaccard dies on the length
        // asymmetry, containment carries it.
        assert!(
            text_similarity(
                "Ask when that last happened",
                "Ask when that last happened and what it ended up costing them"
            ) >= CONTENT_SIM_THRESHOLD
        );
        // But a SHORT generic stub must not match every longer card.
        assert!(
            text_similarity(
                "Ask about budget",
                "Ask who owns the budget and when they last approved spend on this"
            ) < CONTENT_SIM_THRESHOLD
        );
    }
}
