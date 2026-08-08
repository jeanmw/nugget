//! Cross-call trends: what a founder does *repeatedly*, as opposed to what
//! they did on one call.
//!
//! The pattern-finding is deterministic — a SQL `GROUP BY` over stored nudges
//! — and a model is used only to phrase the counts and suggest a drill. A
//! habit that isn't in the counts therefore cannot appear, and every number on
//! screen is checkable against the receipts table the page renders below the
//! findings. Same division of labour as the attached-link extraction: the
//! model labels and words, it does not discover.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::store::{RecurringRule, Store};

/// Below this many completed calls, a mode gets no findings block — two calls
/// is an anecdote and phrasing it as a habit is worse than saying nothing.
pub const MIN_CALLS_PER_MODE: i64 = 3;

/// A rule must hit at least this many DISTINCT calls AND the share below.
/// The absolute floor matters most on small modes: at four calls a 25% share
/// is one call, which would print every rule the founder ever tripped as a
/// "habit".
///
/// A rule must also hit this share of the mode's calls to count as a habit.
/// Without it, rule GRANULARITY decides the outcome: a mode whose rulebook
/// splits one behaviour across eight fine-grained rules shows lower per-rule
/// counts than a mode with three coarse ones, and would look habit-free purely
/// because its author wrote more rules.
pub const MIN_CALL_SHARE: f64 = 0.25;

/// How many ranked rules the phrasing pass sees. Deliberately more than the
/// number of findings we want: closely-related rules fragment a single real
/// habit across several ids, so the model is given room to merge them.
pub const RULES_CONSIDERED: usize = 8;

/// The volume half of the page. Every completed non-practice call, by mode.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeVolume {
    pub mode: String,
    pub label: String,
    pub calls: i64,
}

/// One mode's deterministic material: what recurred, and how much there was
/// to recur across. Computed before any model is involved.
#[derive(Debug, Clone, Serialize)]
pub struct ModeEvidence {
    pub mode: String,
    pub label: String,
    pub calls: i64,
    /// Ranked by distinct calls. May include rules below the habit threshold —
    /// the receipts table shows everything, the findings pass filters.
    pub rules: Vec<RecurringRule>,
}

impl ModeEvidence {
    /// Rules that clear both bars: enough distinct calls, and enough of a
    /// share of this mode's calls to be a pattern rather than a coincidence.
    pub fn habit_candidates(&self) -> Vec<&RecurringRule> {
        if self.calls < MIN_CALLS_PER_MODE {
            return Vec::new();
        }
        let floor = (self.calls as f64 * MIN_CALL_SHARE).ceil() as i64;
        self.rules
            .iter()
            .filter(|r| r.calls >= floor.max(MIN_CALLS_PER_MODE))
            .collect()
    }
}

/// What the phrasing pass produces for one mode.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeFinding {
    pub mode: String,
    pub label: String,
    pub calls: i64,
    pub findings: Vec<Finding>,
    /// Wins pulled from this mode's stored reports — the counterweight to a
    /// page that would otherwise only say what you're doing wrong.
    pub moments: Vec<BestMoment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    /// One sentence naming the habit, carrying the number.
    pub headline: String,
    /// Distinct calls this habit appeared in — the sum when the model merged
    /// several related rules, so it always reconciles with the receipts.
    #[serde(rename = "callCount")]
    pub call_count: i64,
    /// The rule ids folded into this finding, so a reader can trace it.
    pub rules: Vec<String>,
    /// A couple of quotes from the transcripts that triggered it.
    pub examples: Vec<String>,
    /// What to do differently, concrete enough to try on the next call.
    pub drill: String,
}

/// The whole page.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrendsReport {
    #[serde(rename = "generatedAt")]
    pub generated_at: String,
    /// Total completed non-practice calls across every mode.
    #[serde(rename = "totalCalls")]
    pub total_calls: i64,
    /// Findings, richest mode first. Empty when nothing cleared the bars.
    pub modes: Vec<ModeFinding>,
    /// Volume for every mode, including ones with no findings.
    pub volumes: Vec<ModeVolume>,
    /// The receipts: unmerged rule counts per mode, so a headline can be
    /// checked rather than trusted.
    pub receipts: Vec<ModeEvidenceWire>,
    /// Modes that contribute calls but structurally cannot contribute
    /// findings — currently General, which is observation-only and has no
    /// methodology rules to recur. Named on the page so their absence doesn't
    /// read as a bug.
    #[serde(rename = "volumeOnlyModes")]
    pub volume_only_modes: Vec<String>,
}

/// `ModeEvidence` minus the internals, for the receipts table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeEvidenceWire {
    pub mode: String,
    pub label: String,
    pub calls: i64,
    pub rules: Vec<ReceiptRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceiptRow {
    pub rule: String,
    pub fires: i64,
    pub calls: i64,
}

/// Rule ids that aren't methodology at all. `proactive` is a nudge FAMILY
/// that leaks into the rule column and appears under every mode; a finding
/// built on it would say nothing about how the founder runs a call.
const NON_METHODOLOGY_RULES: &[&str] = &["proactive", "", "-"];

/// Collapse the mechanical variants of one rule id into a single key.
///
/// Real dogfood data carries the same rule under several spellings —
/// `MON-01` and `MON-01 — Three-minute monologue`; `pitching instead of
/// exploring` and `Pitching instead of exploring`; `F-04` and `F-04 —
/// Unsolicited weakness disclosure`. Left alone they fragment one habit into
/// three small ones, and every one of them lands under the threshold that a
/// single merged rule would clear. Case and the trailing em-dash gloss are
/// mechanical, so they're merged here; genuinely different labels for the
/// same behaviour ("pitching instead of exploring" vs "Talk about THEIR life,
/// not YOUR idea") need judgement and are left for the phrasing pass to fold.
pub fn normalise_rule(raw: &str) -> String {
    let mut s = raw.trim().to_lowercase();
    for sep in [" — ", " – ", " -- ", " - "] {
        if let Some(i) = s.find(sep) {
            s.truncate(i);
        }
    }
    // "mon-01 adjacent" and friends describe the same rule.
    if let Some(i) = s.find(" adjacent") {
        s.truncate(i);
    }
    s.trim().to_string()
}

/// Whether a normalised rule id is worth counting as a habit.
pub fn is_methodology_rule(normalised: &str) -> bool {
    !NON_METHODOLOGY_RULES.contains(&normalised)
}

/// A mode that produces observations rather than methodology coaching has no
/// rules to recur, so it can only ever contribute volume.
pub fn is_volume_only(mode: &str) -> bool {
    mode == "general"
}

/// A good moment worth resurfacing, lifted from a stored report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BestMoment {
    /// The call it came from, so it's traceable.
    #[serde(rename = "callTitle")]
    pub call_title: String,
    pub headline: String,
    pub quote: String,
}

/// Pull the positive highlights out of a mode's stored reports. Shape-agnostic
/// JSON extraction for the same reason `extract_prior_call_summary` is: every
/// report variant nests `highlights` identically, so this works across all
/// five without knowing which one it's reading — and works retroactively on
/// reports written before this page existed.
pub fn best_moments(db: &Store, mode: &str, limit: usize) -> Result<Vec<BestMoment>> {
    let mut out = Vec::new();
    for (title, json) in db.audits_for_mode(mode, 40)? {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else {
            continue;
        };
        let Some(items) = v.get("highlights").and_then(|h| h.as_array()) else {
            continue;
        };
        for h in items {
            // "win" is the positive kind; misses are the other half of a
            // report and have no business on a page of best moments.
            if h.get("kind").and_then(|k| k.as_str()) != Some("win") {
                continue;
            }
            let headline = h.get("headline").and_then(|x| x.as_str()).unwrap_or("").trim();
            let quote = h.get("quote").and_then(|x| x.as_str()).unwrap_or("").trim();
            if headline.is_empty() || quote.is_empty() {
                continue;
            }
            out.push(BestMoment {
                call_title: title.clone(),
                headline: headline.to_string(),
                quote: quote.to_string(),
            });
            if out.len() >= limit {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

/// Fold raw (rule, session, quote) hits into ranked, normalised rules.
/// Ranked by DISTINCT calls: a rule hitting five calls once each is a habit,
/// thirteen fires inside one call is one bad call.
pub fn aggregate_rules(hits: Vec<(String, String, String)>) -> Vec<RecurringRule> {
    use std::collections::{HashMap, HashSet};
    let mut fires: HashMap<String, i64> = HashMap::new();
    let mut calls: HashMap<String, HashSet<String>> = HashMap::new();
    let mut quotes: HashMap<String, Vec<String>> = HashMap::new();

    for (rule, session, quote) in hits {
        let key = normalise_rule(&rule);
        if !is_methodology_rule(&key) {
            continue;
        }
        *fires.entry(key.clone()).or_default() += 1;
        calls.entry(key.clone()).or_default().insert(session);
        let q = quote.trim();
        if !q.is_empty() {
            let e = quotes.entry(key).or_default();
            if e.len() < 3 {
                e.push(q.to_string());
            }
        }
    }

    let mut out: Vec<RecurringRule> = fires
        .into_iter()
        .map(|(rule, f)| RecurringRule {
            calls: calls.get(&rule).map(|s| s.len() as i64).unwrap_or(0),
            examples: quotes.remove(&rule).unwrap_or_default(),
            fires: f,
            rule,
        })
        .collect();
    out.sort_by(|a, b| b.calls.cmp(&a.calls).then(b.fires.cmp(&a.fires)));
    out.truncate(RULES_CONSIDERED);
    out
}

/// Gather every mode's deterministic evidence. No model, no network.
pub fn collect_evidence(db: &Store) -> Result<(Vec<ModeEvidence>, Vec<ModeVolume>)> {
    let by_mode = db.completed_calls_by_mode()?;
    let mut evidence = Vec::new();
    let mut volumes = Vec::new();

    for (mode, calls) in by_mode {
        let label = mode_label(&mode);
        volumes.push(ModeVolume {
            mode: mode.clone(),
            label: label.clone(),
            calls,
        });
        if is_volume_only(&mode) || calls < MIN_CALLS_PER_MODE {
            continue;
        }
        let rules = aggregate_rules(db.rule_hits_for_mode(&mode)?);
        if rules.is_empty() {
            continue;
        }
        evidence.push(ModeEvidence {
            mode,
            label,
            calls,
            rules,
        });
    }
    // Richest mode first: the founder's main call type is the one they came
    // to look at.
    evidence.sort_by(|a, b| b.calls.cmp(&a.calls));
    Ok((evidence, volumes))
}

/// Display name for a wire mode string. Custom modes keep their id here; the
/// command layer swaps in the authored label when it can load the mode.
pub fn mode_label(mode: &str) -> String {
    match mode {
        "discovery" => "Discovery".into(),
        "sales" => "Sales".into(),
        "fundraising" => "Fundraising".into(),
        "general" => "Auto-detect".into(),
        other => other.to_string(),
    }
}

pub const TRENDS_SYSTEM_PROMPT: &str = "You are writing the cross-call section of a founder's coaching report. You are given COUNTS that were computed from their stored call history — not a transcript. Your job is to phrase what the counts already say and suggest what to practise. You are not finding the pattern; it has been found.

Rules:
- NEVER state a number that isn't in the input. Every count you write must come from the data given.
- Rules that describe the same underlying behaviour may be merged into one finding. When you merge, `callCount` is the number of DISTINCT calls across the merged rules — if the input doesn't let you compute that exactly, use the largest single rule's call count rather than adding them up, and list every rule id you merged.
- Some rule identifiers are opaque codes (\"VC-06\"). Never print a code. Work out what the behaviour is from the example quotes and name it in plain language; if the examples don't make it clear, skip that rule entirely.
- At most 3 findings per mode, fewer when the data is thin. Do not pad.
- The headline is one sentence, second person, naming the behaviour and the number. No preamble.
- The drill is one sentence, concrete, something they can do on the next call. Not \"be more curious\".
- Never speculate about why they do it, and never comment on them as a person. Describe the behaviour only.

Output raw JSON only, no fences:
{\"findings\":[{\"headline\":\"...\",\"callCount\":5,\"rules\":[\"...\"],\"examples\":[\"...\"],\"drill\":\"...\"}]}";

/// Turn one mode's evidence into phrased findings. One model call per mode
/// with enough material; modes below the bars never reach here, so a quiet
/// install costs nothing.
pub async fn phrase_findings(
    install_id: &str,
    model: &str,
    ev: &ModeEvidence,
) -> Result<Vec<Finding>> {
    let candidates = ev.habit_candidates();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let mut input = format!(
        "Mode: {}\nCompleted calls in this mode: {}\n\nRules that recurred, ranked by how many DISTINCT calls each appeared in:\n",
        ev.label, ev.calls
    );
    for r in &candidates {
        input.push_str(&format!(
            "- id: {} | distinct calls: {} | total fires: {}\n",
            r.rule, r.calls, r.fires
        ));
        for q in r.examples.iter().take(3) {
            input.push_str(&format!("    example: \"{}\"\n", q.replace('"', "'")));
        }
    }

    let raw = crate::coach::providers::anthropic::complete_text(
        install_id,
        model,
        TRENDS_SYSTEM_PROMPT,
        &input,
    )
    .await?
    .0;

    #[derive(Deserialize)]
    struct Wire {
        findings: Vec<Finding>,
    }
    let cleaned = raw.trim().trim_start_matches("```json").trim_matches('`').trim();
    let parsed: Wire = serde_json::from_str(cleaned)?;

    // The model may only report counts it was given. Anything larger is a
    // fabricated number on a page whose whole claim is that its numbers are
    // checkable, so clamp rather than trust.
    let ceiling = candidates.iter().map(|r| r.calls).max().unwrap_or(0);
    Ok(parsed
        .findings
        .into_iter()
        .filter(|f| !f.headline.trim().is_empty())
        .map(|mut f| {
            f.call_count = f.call_count.min(ceiling).max(0);
            f
        })
        .take(3)
        .collect())
}

/// Build the whole page. One model call per mode that has enough material;
/// a quiet install makes none. Caller caches the result.
pub async fn generate(db: &Store, install_id: &str, model: &str) -> Result<TrendsReport> {
    let (evidence, volumes) = collect_evidence(db)?;
    let total_calls = volumes.iter().map(|v| v.calls).sum();
    let volume_only_modes = volumes
        .iter()
        .filter(|v| is_volume_only(&v.mode) && v.calls > 0)
        .map(|v| v.label.clone())
        .collect();

    let receipts = evidence
        .iter()
        .map(|e| ModeEvidenceWire {
            mode: e.mode.clone(),
            label: e.label.clone(),
            calls: e.calls,
            rules: e
                .rules
                .iter()
                .map(|r| ReceiptRow {
                    rule: r.rule.clone(),
                    fires: r.fires,
                    calls: r.calls,
                })
                .collect(),
        })
        .collect();

    // Top three modes only: past that the page is a scroll, and the tail is
    // one-off modes the founder tried once.
    let mut modes = Vec::new();
    for e in evidence.iter().take(3) {
        let findings = match phrase_findings(install_id, model, e).await {
            Ok(f) => f,
            Err(err) => {
                // One mode failing must not lose the whole page — the rest of
                // it is deterministic and still true.
                tracing::warn!(mode = %e.mode, "trends: phrasing failed: {err}");
                Vec::new()
            }
        };
        let moments = best_moments(db, &e.mode, 3).unwrap_or_default();
        if findings.is_empty() && moments.is_empty() {
            continue;
        }
        modes.push(ModeFinding {
            mode: e.mode.clone(),
            label: e.label.clone(),
            calls: e.calls,
            findings,
            moments,
        });
    }

    Ok(TrendsReport {
        generated_at: chrono::Utc::now().to_rfc3339(),
        total_calls,
        modes,
        volumes,
        receipts,
        volume_only_modes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(name: &str, fires: i64, calls: i64) -> RecurringRule {
        RecurringRule {
            rule: name.into(),
            fires,
            calls,
            examples: vec![],
        }
    }

    fn evidence(calls: i64, rules: Vec<RecurringRule>) -> ModeEvidence {
        ModeEvidence {
            mode: "discovery".into(),
            label: "Discovery".into(),
            calls,
            rules,
        }
    }

    #[test]
    fn a_mode_below_the_floor_yields_no_habits() {
        let e = evidence(2, vec![rule("pitching", 9, 2)]);
        assert!(e.habit_candidates().is_empty());
    }

    #[test]
    fn share_threshold_normalises_for_rulebook_granularity() {
        // 20 calls: a rule hitting 3 of them is noise, not a habit. Without
        // the share test, a fine-grained rulebook would surface trivia and a
        // coarse one would look worse than it is.
        let e = evidence(
            20,
            vec![rule("rare", 3, 3), rule("common", 12, 9)],
        );
        let got: Vec<&str> = e.habit_candidates().iter().map(|r| r.rule.as_str()).collect();
        assert_eq!(got, vec!["common"]);
    }

    #[test]
    fn a_small_mode_needs_a_real_streak_not_a_coincidence() {
        // 4 calls with a rule in 2 of them is 50% share but only two data
        // points — the absolute floor holds it back, because on a small mode
        // a 25% share is one or two calls and would print every rule the
        // founder ever tripped as a "habit".
        let thin = evidence(4, vec![rule("pitching", 5, 2), rule("once", 1, 1)]);
        assert!(thin.habit_candidates().is_empty());

        // Three of four calls clears both bars.
        let real = evidence(4, vec![rule("pitching", 5, 3), rule("once", 1, 1)]);
        let got: Vec<&str> = real.habit_candidates().iter().map(|r| r.rule.as_str()).collect();
        assert_eq!(got, vec!["pitching"]);
    }

    // Straight from dogfood data: the same rule stored under three spellings.
    // Left unmerged each fragment lands under the threshold that the merged
    // rule clears, so the founder's most common habit reads as three rare ones.
    #[test]
    fn mechanical_rule_variants_merge_into_one_habit() {
        let hits = vec![
            ("MON-01".into(), "s1".into(), "we built it so that".into()),
            ("MON-01 — Three-minute monologue".into(), "s2".into(), "and then".into()),
            ("MON-01 adjacent — anchoring".into(), "s3".into(), "".into()),
            ("mon-01".into(), "s1".into(), "".into()),
        ];
        let agg = aggregate_rules(hits);
        assert_eq!(agg.len(), 1, "{agg:?}");
        assert_eq!(agg[0].rule, "mon-01");
        assert_eq!(agg[0].calls, 3, "three distinct calls");
        assert_eq!(agg[0].fires, 4);
        assert_eq!(agg[0].examples.len(), 2, "only non-empty quotes");
    }

    #[test]
    fn a_nudge_family_is_not_a_habit() {
        // `proactive` appears under every mode — it's a nudge family leaking
        // into the rule column, and a finding built on it says nothing about
        // how the founder runs a call.
        let hits = vec![
            ("proactive".into(), "s1".into(), "".into()),
            ("proactive".into(), "s2".into(), "".into()),
            ("F-01".into(), "s1".into(), "".into()),
        ];
        let agg = aggregate_rules(hits);
        assert_eq!(agg.iter().map(|r| r.rule.as_str()).collect::<Vec<_>>(), vec!["f-01"]);
    }

    #[test]
    fn ranking_prefers_recurrence_over_volume() {
        let hits = vec![
            ("loud".into(), "s1".into(), "".into()),
            ("loud".into(), "s1".into(), "".into()),
            ("loud".into(), "s1".into(), "".into()),
            ("spread".into(), "s1".into(), "".into()),
            ("spread".into(), "s2".into(), "".into()),
        ];
        let agg = aggregate_rules(hits);
        assert_eq!(agg[0].rule, "spread", "2 calls beats 3 fires in one call");
    }

    #[test]
    fn general_contributes_volume_but_never_findings() {
        assert!(is_volume_only("general"));
        assert!(!is_volume_only("discovery"));
        assert!(!is_volume_only("custom:cm_abc"));
    }
}
