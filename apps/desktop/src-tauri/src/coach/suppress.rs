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
/// half the card stream.
const CONTAINMENT_MIN_TOKENS: usize = 5;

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

#[cfg(test)]
mod tests {
    use super::*;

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
