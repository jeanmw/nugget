//! Deterministic behavioral metrics for practice sessions — the PRIMARY
//! A/B outcome vector (the model-judged audit composite is secondary:
//! audits ingest nudge history, so it is not blind to condition).
//!
//! Everything here is a pure function of the persisted transcript, the
//! persisted nudges, and the engine's numeric counters. There is no
//! coached/uncoached input ANYWHERE in this module: arm parity is
//! structural, not policed. Both arms produce the identical vector; the
//! only fields that differ are the nudge-compliance aggregates, which
//! are zero when no nudges fired (the uncoached arm by construction).
//!
//! Lexical detectors are deliberately simple and FROZEN once dogfood
//! data starts landing — a detector change invalidates cross-session
//! comparability. Bump `METRICS_VERSION` on any semantic change.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::coach::custom_mode::{CustomMode, LexicalSpeaker};

pub const METRICS_VERSION: u32 = 1;

/// One persisted final, reduced to what the metrics need.
#[derive(Debug, Clone)]
pub struct MetricUtterance {
    pub is_founder: bool,
    pub text: String,
    pub t_start: f64,
    pub t_end: f64,
}

/// One persisted nudge, reduced to what compliance needs.
#[derive(Debug, Clone)]
pub struct MetricNudge {
    pub rule: String,
    pub t_anchor: f64,
}

/// Engine-side numeric counters, passed through onto the vector so
/// `practice_metrics_json` is the one complete record per session.
#[derive(Debug, Clone, Default)]
pub struct EngineCounts {
    pub counterpart_turns: u32,
    pub passes: u32,
    pub barge_ins: u32,
    pub echo_drops: u32,
    pub response_latency_p50_ms: Option<u32>,
    pub response_latency_p95_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FamilyCompliance {
    /// Nudges of this family that fired.
    pub fired: u32,
    /// Fired nudges whose compliance window contained enough signal to
    /// judge (e.g. the founder spoke again afterwards).
    pub evaluable: u32,
    /// Evaluable nudges where the next founder behavior moved in the
    /// nudged direction.
    pub complied: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PracticeMetrics {
    pub version: u32,
    pub duration_sec: u32,
    pub founder_talk_sec: f32,
    pub counterpart_talk_sec: f32,
    /// founder / (founder + counterpart) voiced time; None when nobody
    /// spoke.
    pub talk_ratio_founder: Option<f32>,
    pub founder_words: u32,
    /// Founder questions (open + closed).
    pub question_count: u32,
    pub questions_per_min: Option<f32>,
    pub open_question_count: u32,
    pub closed_question_count: u32,
    /// open / (open + closed); None when the founder asked nothing.
    pub open_question_ratio: Option<f32>,
    pub time_to_first_question_sec: Option<f32>,
    /// Longest / mean uninterrupted founder floor-holding span (bounded
    /// by counterpart speech, not by pauses).
    pub monologue_max_sec: f32,
    pub monologue_mean_sec: f32,
    /// Filler tokens per 100 founder words (lexical fillers only — what
    /// the ASR actually transcribes; consistent across arms/sessions,
    /// conservative in absolute terms). None when no words.
    pub filler_per_100_words: Option<f32>,
    /// Median founder reaction gap after a counterpart turn ends.
    pub founder_response_p50_ms: Option<u32>,
    pub nudges_fired: u32,
    /// Per-family compliance aggregates, keyed "open_question" /
    /// "monologue" / "lexical_avoid". Families with zero fired nudges
    /// are omitted (an uncoached session has an empty map).
    pub nudge_compliance: BTreeMap<String, FamilyCompliance>,
    // Engine counters (see EngineCounts).
    pub counterpart_turns: u32,
    pub passes: u32,
    pub barge_ins: u32,
    pub echo_drops: u32,
    pub response_latency_p50_ms: Option<u32>,
    pub response_latency_p95_ms: Option<u32>,
}

/// Which deterministic compliance check a nudge maps to. Rules outside
/// these families count toward `nudges_fired` but carry no compliance
/// check — better no number than a made-up one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NudgeFamily {
    /// "Ask X" nudges: complied when the founder's next utterances
    /// contain an open question.
    OpenQuestion,
    /// Talk-time nudges: complied when the founder's next floor-holding
    /// span is shorter than the one that drew the nudge.
    Monologue,
    /// Custom lexical avoid-rules: complied when the banned pattern does
    /// not recur in the window.
    LexicalAvoid,
}

impl NudgeFamily {
    fn key(self) -> &'static str {
        match self {
            NudgeFamily::OpenQuestion => "open_question",
            NudgeFamily::Monologue => "monologue",
            NudgeFamily::LexicalAvoid => "lexical_avoid",
        }
    }
}

const OPENQ_WINDOW_SEC: f64 = 60.0;
const AVOID_WINDOW_SEC: f64 = 90.0;
/// Reaction gaps longer than this are "the conversation moved on", not
/// a response latency sample.
const RESPONSE_GAP_CAP_SEC: f64 = 30.0;

/// Classify a fired nudge into a checkable family. Deterministic and
/// curated per mode:
/// - discovery: every rule's action is an ask-redirect ("ask when that
///   last happened", "pin to a specific example", …) and the rule
///   strings are model-chosen, so the whole mode maps to OpenQuestion.
/// - fundraising: F-05 is the talk-time rule; F-03c redirects to a
///   question; the rest (buried answer, numbers evasion, deferrals) have
///   no deterministic check.
/// - sales: everything directs toward a probing question except the
///   commercial-close rules (S-09/S-11/S-12b).
/// - general: GEN-01a/b are the talk-balance observations.
/// - custom: only rules with a user/any lexical_match are checkable
///   (recurrence); judgment rules get no invented check.
pub fn nudge_family(
    mode_wire: &str,
    rule: &str,
    custom: Option<&CustomMode>,
) -> Option<NudgeFamily> {
    if let Some(cm) = custom {
        let r = cm.coach_rules.iter().find(|r| r.id == rule)?;
        let lex = r.lexical_match.as_ref()?;
        return match lex.speaker {
            LexicalSpeaker::Counterpart => None,
            _ => Some(NudgeFamily::LexicalAvoid),
        };
    }
    match mode_wire {
        "discovery" => Some(NudgeFamily::OpenQuestion),
        "fundraising" => match rule {
            "F-05" => Some(NudgeFamily::Monologue),
            "F-03c" => Some(NudgeFamily::OpenQuestion),
            _ => None,
        },
        "sales" => match rule {
            "S-09" | "S-11" | "S-12b" => None,
            _ => Some(NudgeFamily::OpenQuestion),
        },
        "general" => {
            if rule.starts_with("GEN-01") {
                Some(NudgeFamily::Monologue)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Leading discourse markers stripped before classifying a question's
/// first word ("So what happened?" is an open question).
const DISCOURSE_MARKERS: &[&str] = &[
    "so", "and", "but", "ok", "okay", "well", "um", "uh", "yeah", "hey", "now", "then", "also",
];

const OPEN_WORDS: &[&str] = &[
    "what", "how", "why", "who", "when", "where", "which", "tell", "walk", "describe", "talk",
    "explain",
];

/// Imperative-open leads that count as open questions without a `?`
/// ("Tell me about the last time…" — the Mom Test's canonical move).
const IMPERATIVE_OPEN: &[&str] = &["tell me", "walk me", "talk me through", "describe"];

fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

/// Count (open, closed) questions in one utterance. Sentence-split on
/// terminal punctuation; a `?`-terminated sentence is a question, open
/// iff its first non-discourse word is an interrogative from the open
/// set; imperative-open leads count as open without a `?`.
pub fn count_questions(text: &str) -> (u32, u32) {
    let mut open = 0;
    let mut closed = 0;
    for (sentence, is_question) in sentences_of(text) {
        let lower = sentence.trim().to_lowercase();
        if !is_question {
            if IMPERATIVE_OPEN.iter().any(|p| lower.starts_with(p)) {
                open += 1;
            }
            continue;
        }
        let mut words = words_of(&lower).into_iter();
        let first = loop {
            match words.next() {
                Some(w) if DISCOURSE_MARKERS.contains(&w.as_str()) => continue,
                other => break other,
            }
        };
        match first {
            Some(w) if OPEN_WORDS.contains(&w.as_str()) => open += 1,
            Some(_) => closed += 1,
            None => {}
        }
    }
    (open, closed)
}

/// Split into (sentence, ends_with_question_mark) pairs.
fn sentences_of(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        if matches!(ch, '.' | '?' | '!') {
            let s = current.trim().to_string();
            if !s.is_empty() {
                out.push((s, ch == '?'));
            }
            current.clear();
        }
    }
    let tail = current.trim().to_string();
    if !tail.is_empty() {
        out.push((tail, false));
    }
    out
}

const FILLER_UNIGRAMS: &[&str] = &["um", "uh", "uhm", "umm", "er", "erm", "hmm", "basically"];
const FILLER_BIGRAMS: &[(&str, &str)] = &[
    ("you", "know"),
    ("i", "mean"),
    ("sort", "of"),
    ("kind", "of"),
];

fn filler_count(words: &[String]) -> u32 {
    let mut n = 0u32;
    let mut skip_next = false;
    for i in 0..words.len() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if i + 1 < words.len()
            && FILLER_BIGRAMS
                .iter()
                .any(|(a, b)| words[i] == *a && words[i + 1] == *b)
        {
            n += 1;
            skip_next = true;
            continue;
        }
        if FILLER_UNIGRAMS.contains(&words[i].as_str()) {
            n += 1;
        }
    }
    n
}

/// Founder floor-holding spans: consecutive founder finals bounded by
/// counterpart speech. Span = wall time from the run's first word to its
/// last (pauses inside a run count — holding the floor in silence is
/// still holding the floor).
fn monologue_runs(utterances: &[MetricUtterance]) -> Vec<(f64, f64)> {
    let mut runs = Vec::new();
    let mut current: Option<(f64, f64)> = None;
    for u in utterances {
        if u.is_founder {
            current = match current {
                Some((start, _)) => Some((start, u.t_end)),
                None => Some((u.t_start, u.t_end)),
            };
        } else if let Some(run) = current.take() {
            runs.push(run);
        }
    }
    if let Some(run) = current {
        runs.push(run);
    }
    runs
}

fn p50_ms(mut samples: Vec<u32>) -> Option<u32> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    Some(samples[(samples.len() - 1) / 2])
}

fn eval_compliance(
    family: NudgeFamily,
    t_anchor: f64,
    rule: &str,
    utterances: &[MetricUtterance],
    runs: &[(f64, f64)],
    custom: Option<&CustomMode>,
) -> Option<bool> {
    match family {
        NudgeFamily::OpenQuestion => {
            let window: Vec<&MetricUtterance> = utterances
                .iter()
                .filter(|u| {
                    u.is_founder && u.t_start > t_anchor && u.t_start <= t_anchor + OPENQ_WINDOW_SEC
                })
                .collect();
            if window.is_empty() {
                return None;
            }
            Some(window.iter().any(|u| count_questions(&u.text).0 > 0))
        }
        NudgeFamily::Monologue => {
            let anchored = runs
                .iter()
                .rev()
                .find(|(start, end)| *start <= t_anchor && t_anchor <= *end)
                .or_else(|| runs.iter().rev().find(|(_, end)| *end <= t_anchor))?;
            let next = runs.iter().find(|(start, _)| *start > anchored.1)?;
            Some((next.1 - next.0) < (anchored.1 - anchored.0))
        }
        NudgeFamily::LexicalAvoid => {
            let cm = custom?;
            let patterns = &cm
                .coach_rules
                .iter()
                .find(|r| r.id == rule)?
                .lexical_match
                .as_ref()?
                .patterns;
            let window: Vec<&MetricUtterance> = utterances
                .iter()
                .filter(|u| {
                    u.is_founder && u.t_start > t_anchor && u.t_start <= t_anchor + AVOID_WINDOW_SEC
                })
                .collect();
            if window.is_empty() {
                return None;
            }
            let recurred = window.iter().any(|u| {
                let lower = u.text.to_lowercase();
                patterns.iter().any(|p| lower.contains(p.as_str()))
            });
            Some(!recurred)
        }
    }
}

pub fn compute_metrics(
    utterances: &[MetricUtterance],
    nudges: &[MetricNudge],
    mode_wire: &str,
    custom: Option<&CustomMode>,
    duration_sec: u32,
    engine: EngineCounts,
) -> PracticeMetrics {
    let founder_talk_sec: f64 = utterances
        .iter()
        .filter(|u| u.is_founder)
        .map(|u| (u.t_end - u.t_start).max(0.0))
        .sum();
    let counterpart_talk_sec: f64 = utterances
        .iter()
        .filter(|u| !u.is_founder)
        .map(|u| (u.t_end - u.t_start).max(0.0))
        .sum();
    let total_talk = founder_talk_sec + counterpart_talk_sec;

    let founder_words: Vec<String> = utterances
        .iter()
        .filter(|u| u.is_founder)
        .flat_map(|u| words_of(&u.text))
        .collect();

    let mut open_q = 0u32;
    let mut closed_q = 0u32;
    let mut first_question_at: Option<f64> = None;
    for u in utterances.iter().filter(|u| u.is_founder) {
        let (o, c) = count_questions(&u.text);
        open_q += o;
        closed_q += c;
        if o + c > 0 && first_question_at.is_none() {
            first_question_at = Some(u.t_start);
        }
    }
    let question_count = open_q + closed_q;

    let runs = monologue_runs(utterances);
    let spans: Vec<f64> = runs.iter().map(|(s, e)| (e - s).max(0.0)).collect();
    let monologue_max_sec = spans.iter().copied().fold(0.0, f64::max);
    let monologue_mean_sec = if spans.is_empty() {
        0.0
    } else {
        spans.iter().sum::<f64>() / spans.len() as f64
    };

    let mut response_gaps_ms: Vec<u32> = Vec::new();
    for pair in utterances.windows(2) {
        if !pair[0].is_founder && pair[1].is_founder {
            let gap = pair[1].t_start - pair[0].t_end;
            if gap <= RESPONSE_GAP_CAP_SEC {
                response_gaps_ms.push((gap.max(0.0) * 1000.0) as u32);
            }
        }
    }

    let mut compliance: BTreeMap<String, FamilyCompliance> = BTreeMap::new();
    for n in nudges {
        let Some(family) = nudge_family(mode_wire, &n.rule, custom) else {
            continue;
        };
        let entry = compliance
            .entry(family.key().to_string())
            .or_insert(FamilyCompliance {
                fired: 0,
                evaluable: 0,
                complied: 0,
            });
        entry.fired += 1;
        if let Some(ok) = eval_compliance(family, n.t_anchor, &n.rule, utterances, &runs, custom) {
            entry.evaluable += 1;
            if ok {
                entry.complied += 1;
            }
        }
    }

    let filler = filler_count(&founder_words);

    PracticeMetrics {
        version: METRICS_VERSION,
        duration_sec,
        founder_talk_sec: founder_talk_sec as f32,
        counterpart_talk_sec: counterpart_talk_sec as f32,
        talk_ratio_founder: (total_talk > 0.0).then(|| (founder_talk_sec / total_talk) as f32),
        founder_words: founder_words.len() as u32,
        question_count,
        questions_per_min: (duration_sec > 0)
            .then(|| question_count as f32 / (duration_sec as f32 / 60.0)),
        open_question_count: open_q,
        closed_question_count: closed_q,
        open_question_ratio: (question_count > 0)
            .then(|| open_q as f32 / question_count as f32),
        time_to_first_question_sec: first_question_at.map(|t| t as f32),
        monologue_max_sec: monologue_max_sec as f32,
        monologue_mean_sec: monologue_mean_sec as f32,
        filler_per_100_words: (!founder_words.is_empty())
            .then(|| filler as f32 * 100.0 / founder_words.len() as f32),
        founder_response_p50_ms: p50_ms(response_gaps_ms),
        nudges_fired: nudges.len() as u32,
        nudge_compliance: compliance,
        counterpart_turns: engine.counterpart_turns,
        passes: engine.passes,
        barge_ins: engine.barge_ins,
        echo_drops: engine.echo_drops,
        response_latency_p50_ms: engine.response_latency_p50_ms,
        response_latency_p95_ms: engine.response_latency_p95_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(is_founder: bool, text: &str, t_start: f64, t_end: f64) -> MetricUtterance {
        MetricUtterance {
            is_founder,
            text: text.into(),
            t_start,
            t_end,
        }
    }

    #[test]
    fn question_detector_classifies_open_and_closed() {
        assert_eq!(count_questions("What happened last Tuesday?"), (1, 0));
        assert_eq!(count_questions("So what does that cost you?"), (1, 0));
        assert_eq!(count_questions("Do you use a CRM?"), (0, 1));
        assert_eq!(count_questions("Would you pay for this?"), (0, 1));
        // Imperative-open, no question mark — the Mom Test move.
        assert_eq!(count_questions("Tell me about the last time that broke."), (1, 0));
        assert_eq!(count_questions("Walk me through your Friday report."), (1, 0));
        // Statements are not questions.
        assert_eq!(count_questions("We built a platform for founders."), (0, 0));
        // Multi-sentence mix.
        assert_eq!(
            count_questions("That makes sense. How often does it happen? Is it weekly?"),
            (1, 1)
        );
    }

    #[test]
    fn filler_counting_handles_unigrams_and_bigrams() {
        let words = words_of("um so we basically you know built it kind of fast");
        assert_eq!(filler_count(&words), 4); // um, basically, you know, kind of
        let clean = words_of("we built it fast");
        assert_eq!(filler_count(&clean), 0);
    }

    #[test]
    fn monologue_runs_are_bounded_by_counterpart_speech() {
        let utts = vec![
            u(true, "First point.", 0.0, 5.0),
            u(true, "Second point.", 6.0, 30.0),
            u(false, "Question?", 31.0, 33.0),
            u(true, "Answer.", 34.0, 40.0),
        ];
        let runs = monologue_runs(&utts);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0], (0.0, 30.0));
        assert_eq!(runs[1], (34.0, 40.0));
    }

    #[test]
    fn family_map_is_mode_curated() {
        assert_eq!(
            nudge_family("discovery", "pitching", None),
            Some(NudgeFamily::OpenQuestion)
        );
        assert_eq!(
            nudge_family("fundraising", "F-05", None),
            Some(NudgeFamily::Monologue)
        );
        assert_eq!(nudge_family("fundraising", "F-01", None), None);
        assert_eq!(
            nudge_family("sales", "S-02", None),
            Some(NudgeFamily::OpenQuestion)
        );
        assert_eq!(nudge_family("sales", "S-09", None), None);
        assert_eq!(
            nudge_family("general", "GEN-01a", None),
            Some(NudgeFamily::Monologue)
        );
        assert_eq!(nudge_family("general", "GEN-04", None), None);
    }

    #[test]
    fn open_question_compliance_checks_the_window() {
        let utts = vec![
            u(true, "We're growing really fast.", 0.0, 5.0),
            u(false, "Hm.", 6.0, 7.0),
            u(true, "When did that last happen for you?", 10.0, 13.0),
        ];
        let runs = monologue_runs(&utts);
        // Nudge at t=5 → the open question at t=10 complies.
        assert_eq!(
            eval_compliance(NudgeFamily::OpenQuestion, 5.0, "pitching", &utts, &runs, None),
            Some(true)
        );
        // Nudge after the last founder utterance → not evaluable.
        assert_eq!(
            eval_compliance(NudgeFamily::OpenQuestion, 14.0, "pitching", &utts, &runs, None),
            None
        );
    }

    #[test]
    fn monologue_compliance_compares_adjacent_runs() {
        let utts = vec![
            u(true, "Long pitch...", 0.0, 60.0),
            u(false, "Pause and check in?", 61.0, 63.0),
            u(true, "Shorter answer.", 64.0, 74.0),
            u(false, "Ok.", 75.0, 76.0),
        ];
        let runs = monologue_runs(&utts);
        // Nudge inside the 60s run; the next run is 10s → complied.
        assert_eq!(
            eval_compliance(NudgeFamily::Monologue, 45.0, "F-05", &utts, &runs, None),
            Some(true)
        );
        // Nudge inside the last run with nothing after → not evaluable.
        assert_eq!(
            eval_compliance(NudgeFamily::Monologue, 70.0, "F-05", &utts, &runs, None),
            None
        );
    }

    /// THE arm-parity assertion (Pass-2 acceptance): the vector is a pure
    /// function of transcript + counters. A coached session (nudges
    /// present) and an uncoached session (no nudges) over the identical
    /// transcript agree on every field except the compliance aggregates.
    #[test]
    fn arm_parity_identical_vector_regardless_of_nudges() {
        let utts = vec![
            u(true, "So, um, let me tell you what we built.", 0.0, 6.0),
            u(false, "Go ahead.", 7.0, 8.0),
            u(true, "It's a platform. What do you use today?", 9.0, 15.0),
            u(false, "Spreadsheets, mostly.", 16.0, 18.0),
        ];
        let nudges = vec![MetricNudge {
            rule: "pitching".into(),
            t_anchor: 6.0,
        }];
        let coached = compute_metrics(&utts, &nudges, "discovery", None, 120, EngineCounts::default());
        let uncoached = compute_metrics(&utts, &[], "discovery", None, 120, EngineCounts::default());

        assert!(coached.nudges_fired == 1 && uncoached.nudges_fired == 0);
        assert!(!coached.nudge_compliance.is_empty());
        assert!(uncoached.nudge_compliance.is_empty());

        let strip = |m: &PracticeMetrics| {
            let mut m = m.clone();
            m.nudges_fired = 0;
            m.nudge_compliance.clear();
            m
        };
        assert_eq!(
            strip(&coached),
            strip(&uncoached),
            "non-compliance fields must be identical across arms"
        );
    }

    #[test]
    fn vector_end_to_end_on_a_small_session() {
        let utts = vec![
            u(true, "Hey, thanks for the time.", 0.0, 2.0),
            u(false, "Sure. What are we looking at?", 3.0, 5.0),
            u(true, "Tell me about your Friday reporting.", 6.0, 9.0),
            u(false, "It takes all afternoon, honestly.", 10.0, 13.0),
            u(true, "How long exactly? What does it cost you?", 14.0, 18.0),
        ];
        let m = compute_metrics(&utts, &[], "discovery", None, 60, EngineCounts::default());
        assert_eq!(m.version, METRICS_VERSION);
        assert_eq!(m.question_count, 3);
        assert_eq!(m.open_question_count, 3);
        assert_eq!(m.open_question_ratio, Some(1.0));
        assert_eq!(m.time_to_first_question_sec, Some(6.0));
        assert!(m.talk_ratio_founder.unwrap() > 0.5);
        assert_eq!(m.founder_response_p50_ms, Some(1000));
        assert!((m.questions_per_min.unwrap() - 3.0).abs() < 0.01);
    }
}
