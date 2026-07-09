//! Study 3 — revision-policy simulator. Replays each session's
//! ascending-cutoff verdict sequence through the SHIPPED first-pick gate
//! (`nugget_lib::coach::selector::SwapConfirmation`) and then simulates
//! post-commit revision policies on top, classifying every fired
//! revision against the full-transcript reference verdict. Pure Rust,
//! zero API calls — exists so the "skip live re-routing" decision
//! (see docs/DECISIONS.md) can be revisited on real-call data any time.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};

use nugget_lib::audit::classify::{CuratedKind, LiveRoute};
use nugget_lib::coach::selector::SwapConfirmation;

use crate::study1::{swap_target, SessionEval};

/// The one target revisions may NEVER land on: a fresh compile mid-call
/// costs an Opus call + ~13K tokens and a visible coach hiccup. Hard
/// rule, not a policy knob. (Matched custom modes — `custom:<id>` —
/// are allowed: they reuse an existing rulebook, no compile.)
pub const GENERATED_TARGET: &str = "generated";
pub const DISCOVERY_TARGET: &str = "curated:discovery";

#[derive(Debug, Clone, Copy)]
pub struct RevisionPolicy {
    /// Post-commit prefixes that must CONSECUTIVELY map to the same
    /// non-committed target before a revision fires. Stay or a different
    /// target resets the streak.
    pub consecutive: u32,
    /// Discovery is the over-predicted class (see `SwapConfirmation`);
    /// this knob blocks revisions INTO curated:discovery.
    pub allow_into_discovery: bool,
    pub max_revisions: u32,
}

/// The grid the report tabulates: consecutive ∈ {2,3} ×
/// allow_into_discovery ∈ {true,false}, one revision max.
pub fn policy_grid() -> Vec<RevisionPolicy> {
    let mut grid = Vec::new();
    for consecutive in [2u32, 3] {
        for allow_into_discovery in [true, false] {
            grid.push(RevisionPolicy {
                consecutive,
                allow_into_discovery,
                max_revisions: 1,
            });
        }
    }
    grid
}

// ── Input ────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct PrefixVerdict {
    pub cutoff_s: u64,
    pub route: LiveRoute,
    pub matcher_mode_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SessionVerdicts {
    pub session_id: String,
    pub title: String,
    /// Ascending cutoff order; classify-error datapoints are absent
    /// (a failed live attempt produces no verdict and resets nothing).
    pub prefixes: Vec<PrefixVerdict>,
    pub ref_route: LiveRoute,
    pub ref_matcher_mode_id: Option<String>,
}

impl SessionVerdicts {
    pub fn ref_target(&self) -> Option<String> {
        swap_target(self.ref_route, self.ref_matcher_mode_id.as_deref())
    }
}

/// In-memory source: the Study 1 evals from the same invocation.
/// Sessions whose reference pass failed are dropped (revisions can't be
/// classified without a reference).
pub fn from_evals(evals: &[SessionEval]) -> Vec<SessionVerdicts> {
    evals
        .iter()
        .filter_map(|e| {
            let full = e.full.outcome.as_ref().ok()?;
            let mut prefixes: Vec<PrefixVerdict> = e
                .prefixes
                .iter()
                .filter_map(|p| {
                    let o = p.outcome.as_ref().ok()?;
                    Some(PrefixVerdict {
                        cutoff_s: p.cutoff_s?,
                        route: o.live_route,
                        matcher_mode_id: o.matcher_mode_id.clone(),
                    })
                })
                .collect();
            prefixes.sort_by_key(|p| p.cutoff_s);
            Some(SessionVerdicts {
                session_id: e.meta.id.clone(),
                title: e.meta.title.clone(),
                prefixes,
                ref_route: full.live_route,
                ref_matcher_mode_id: full.matcher_mode_id.clone(),
            })
        })
        .collect()
}

// ── CSV source (a prior run's study1.csv) ────────────────────────────

/// RFC-4180 reader mirroring report.rs's writer: quoted fields may
/// contain commas/newlines, `""` inside quotes is a literal quote.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut record: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            match ch {
                '"' => {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        in_quotes = false;
                    }
                }
                _ => field.push(ch),
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            ',' => record.push(std::mem::take(&mut field)),
            '\r' => {} // swallow; the \n ends the record
            '\n' => {
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
            }
            _ => field.push(ch),
        }
    }
    // Flush a trailing record with no final newline.
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    records
}

fn parse_live_route(s: &str) -> Option<LiveRoute> {
    match s {
        "stay" => Some(LiveRoute::Stay),
        "swap_generated" => Some(LiveRoute::SwapGenerated),
        "swap_curated:discovery" => Some(LiveRoute::SwapCurated(CuratedKind::Discovery)),
        "swap_curated:sales" => Some(LiveRoute::SwapCurated(CuratedKind::Sales)),
        "swap_curated:fundraising" => Some(LiveRoute::SwapCurated(CuratedKind::Fundraising)),
        _ => None,
    }
}

/// Re-hydrate verdict sequences from a prior run's study1.csv. Columns
/// are located by header name so older CSVs (fewer columns) still parse.
/// "full" rows carry the ref_* columns we need; ERROR rows are skipped.
pub fn from_csv(path: &Path) -> Result<Vec<SessionVerdicts>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("read {}", path.display()))?;
    let mut records = parse_csv(&text).into_iter();
    let header = records.next().context("study1.csv is empty")?;
    let col = |name: &str| -> Result<usize> {
        header
            .iter()
            .position(|h| h == name)
            .with_context(|| format!("study1.csv is missing the '{name}' column"))
    };
    let c_id = col("session_id")?;
    let c_title = col("title")?;
    let c_cutoff = col("cutoff_s")?;
    let c_type = col("call_type")?;
    let c_route = col("live_route")?;
    let c_matcher = col("matcher_mode_id")?;
    let c_ref_route = col("ref_live_route")?;
    let c_ref_matcher = col("ref_matcher_mode_id")?;

    struct Builder {
        title: String,
        prefixes: Vec<PrefixVerdict>,
        ref_route: Option<LiveRoute>,
        ref_matcher: Option<String>,
    }
    // Vec (not map) to keep the CSV's session order in the output.
    let mut order: Vec<String> = Vec::new();
    let mut builders: HashMap<String, Builder> = HashMap::new();

    for rec in records {
        let get = |i: usize| rec.get(i).map(String::as_str).unwrap_or("");
        let id = get(c_id);
        if id.is_empty() {
            continue;
        }
        if !builders.contains_key(id) {
            order.push(id.to_string());
            builders.insert(
                id.to_string(),
                Builder {
                    title: get(c_title).to_string(),
                    prefixes: Vec::new(),
                    ref_route: None,
                    ref_matcher: None,
                },
            );
        }
        let b = builders.get_mut(id).expect("just inserted");

        if get(c_type) == "ERROR" {
            continue;
        }
        if b.ref_route.is_none() {
            if let Some(r) = parse_live_route(get(c_ref_route)) {
                b.ref_route = Some(r);
                let m = get(c_ref_matcher);
                b.ref_matcher = (!m.is_empty()).then(|| m.to_string());
            }
        }
        let cutoff = get(c_cutoff);
        if cutoff == "full" {
            continue;
        }
        let Ok(cutoff_s) = cutoff.parse::<u64>() else {
            continue;
        };
        let Some(route) = parse_live_route(get(c_route)) else {
            eprintln!(
                "  [study3] {}: unparseable live_route '{}' at cutoff {cutoff_s}s — row skipped",
                &id[..id.len().min(8)],
                get(c_route),
            );
            continue;
        };
        let m = get(c_matcher);
        b.prefixes.push(PrefixVerdict {
            cutoff_s,
            route,
            matcher_mode_id: (!m.is_empty()).then(|| m.to_string()),
        });
    }

    let mut out = Vec::new();
    for id in order {
        let b = builders.remove(&id).expect("in order list");
        let Some(ref_route) = b.ref_route else {
            eprintln!(
                "  [study3] {}: no parseable reference route in CSV — session dropped",
                &id[..id.len().min(8)]
            );
            continue;
        };
        let mut prefixes = b.prefixes;
        prefixes.sort_by_key(|p| p.cutoff_s);
        out.push(SessionVerdicts {
            session_id: id,
            title: b.title,
            prefixes,
            ref_route,
            ref_matcher_mode_id: b.ref_matcher,
        });
    }
    Ok(out)
}

// ── Simulation ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionClass {
    /// First pick was wrong, revision landed on the reference target.
    Corrected,
    /// First pick already matched the reference — the revision churned
    /// a correct coach mid-call.
    Flapped,
    /// Wrong before, still wrong after.
    Worsened,
}

impl RevisionClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            RevisionClass::Corrected => "corrected",
            RevisionClass::Flapped => "flapped",
            RevisionClass::Worsened => "worsened",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Revision {
    pub cutoff_s: u64,
    pub from: String,
    pub to: String,
    pub class: RevisionClass,
}

#[derive(Debug, Clone)]
pub struct SessionSim {
    pub session_id: String,
    pub title: String,
    pub ref_target: Option<String>,
    /// (cutoff, target) of the first ADMITTED swap — `SwapConfirmation`
    /// semantics, so a discovery pick lands on its confirming verdict.
    pub first_swap: Option<(u64, String)>,
    pub revisions: Vec<Revision>,
    /// Where the session's coach ends up after all fired revisions.
    pub final_target: Option<String>,
}

impl SessionSim {
    pub fn first_pick_correct(&self) -> Option<bool> {
        self.first_swap
            .as_ref()
            .map(|(_, t)| Some(t.as_str()) == self.ref_target.as_deref())
    }

    pub fn final_correct(&self) -> Option<bool> {
        self.final_target
            .as_ref()
            .map(|t| Some(t.as_str()) == self.ref_target.as_deref())
    }
}

pub fn simulate_session(s: &SessionVerdicts, policy: &RevisionPolicy) -> SessionSim {
    let ref_target = s.ref_target();

    // First pick: feed EVERY verdict through the shipped confirmation
    // gate; the first admitted swap commits its target.
    let mut conf = SwapConfirmation::default();
    let mut commit: Option<(usize, u64, String)> = None;
    for (i, p) in s.prefixes.iter().enumerate() {
        if conf.admit(&p.route) {
            // admit() only returns true for swap routes, which always
            // map to a target.
            if let Some(target) = swap_target(p.route, p.matcher_mode_id.as_deref()) {
                commit = Some((i, p.cutoff_s, target));
                break;
            }
        }
    }

    let Some((commit_idx, commit_cutoff, first_target)) = commit else {
        return SessionSim {
            session_id: s.session_id.clone(),
            title: s.title.clone(),
            ref_target,
            first_swap: None,
            revisions: Vec::new(),
            final_target: None,
        };
    };

    let mut committed = first_target.clone();
    let mut revisions: Vec<Revision> = Vec::new();
    let mut streak_target: Option<String> = None;
    let mut streak = 0u32;

    for p in &s.prefixes[commit_idx + 1..] {
        match swap_target(p.route, p.matcher_mode_id.as_deref()) {
            // Stay resets the streak — "consecutive" is literal.
            None => {
                streak_target = None;
                streak = 0;
            }
            // Agreement with the committed coach also resets it.
            Some(t) if t == committed => {
                streak_target = None;
                streak = 0;
            }
            Some(t) => {
                if streak_target.as_deref() == Some(t.as_str()) {
                    streak += 1;
                } else {
                    streak_target = Some(t.clone());
                    streak = 1;
                }
                // Exact == so a streak blocked by the gates below is
                // checked once, not re-checked every verdict.
                if streak == policy.consecutive {
                    let allowed = (revisions.len() as u32) < policy.max_revisions
                        && t != GENERATED_TARGET
                        && (policy.allow_into_discovery || t != DISCOVERY_TARGET);
                    if allowed {
                        let class = if Some(committed.as_str()) == ref_target.as_deref() {
                            RevisionClass::Flapped
                        } else if Some(t.as_str()) == ref_target.as_deref() {
                            RevisionClass::Corrected
                        } else {
                            RevisionClass::Worsened
                        };
                        revisions.push(Revision {
                            cutoff_s: p.cutoff_s,
                            from: committed.clone(),
                            to: t.clone(),
                            class,
                        });
                        committed = t;
                        streak_target = None;
                        streak = 0;
                    }
                }
            }
        }
    }

    SessionSim {
        session_id: s.session_id.clone(),
        title: s.title.clone(),
        ref_target,
        first_swap: Some((commit_cutoff, first_target)),
        revisions,
        final_target: Some(committed),
    }
}

// ── The study ────────────────────────────────────────────────────────

pub struct Study3Output {
    /// Where the verdict sequences came from (in-memory vs CSV path).
    pub source: String,
    pub policies: Vec<(RevisionPolicy, Vec<SessionSim>)>,
}

pub fn run(sessions: &[SessionVerdicts], source: String) -> Study3Output {
    let policies = policy_grid()
        .into_iter()
        .map(|policy| {
            let sims = sessions
                .iter()
                .map(|s| simulate_session(s, &policy))
                .collect();
            (policy, sims)
        })
        .collect();
    Study3Output { source, policies }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAY: LiveRoute = LiveRoute::Stay;
    const DISC: LiveRoute = LiveRoute::SwapCurated(CuratedKind::Discovery);
    const SALES: LiveRoute = LiveRoute::SwapCurated(CuratedKind::Sales);
    const FUND: LiveRoute = LiveRoute::SwapCurated(CuratedKind::Fundraising);
    const GEN: LiveRoute = LiveRoute::SwapGenerated;

    fn policy(consecutive: u32, allow_into_discovery: bool) -> RevisionPolicy {
        RevisionPolicy {
            consecutive,
            allow_into_discovery,
            max_revisions: 1,
        }
    }

    fn session(routes: &[LiveRoute], ref_route: LiveRoute) -> SessionVerdicts {
        SessionVerdicts {
            session_id: "s1".into(),
            title: "t".into(),
            prefixes: routes
                .iter()
                .enumerate()
                .map(|(i, r)| PrefixVerdict {
                    cutoff_s: (i as u64 + 1) * 60,
                    route: *r,
                    matcher_mode_id: None,
                })
                .collect(),
            ref_route,
            ref_matcher_mode_id: None,
        }
    }

    #[test]
    fn first_pick_uses_swap_confirmation_semantics() {
        // Sales is single-shot: commits on the first verdict.
        let sim = simulate_session(&session(&[STAY, SALES], SALES), &policy(2, true));
        assert_eq!(sim.first_swap, Some((120, "curated:sales".into())));
        assert_eq!(sim.first_pick_correct(), Some(true));

        // Discovery needs two CONSECUTIVE verdicts — commits on the second.
        let sim = simulate_session(&session(&[DISC, DISC], DISC), &policy(2, true));
        assert_eq!(sim.first_swap, Some((120, "curated:discovery".into())));

        // A Stay between them resets the confirmation; a single trailing
        // discovery verdict never commits.
        let sim = simulate_session(&session(&[DISC, STAY, DISC], DISC), &policy(2, true));
        assert_eq!(sim.first_swap, None, "unconfirmed discovery never swaps");
        assert_eq!(sim.first_pick_correct(), None);
    }

    #[test]
    fn streak_resets_on_stay() {
        // Committed sales; two fundraising verdicts SPLIT by a Stay must
        // not fire (consecutive is literal)…
        let sim = simulate_session(
            &session(&[SALES, FUND, STAY, FUND], FUND),
            &policy(2, true),
        );
        assert!(sim.revisions.is_empty(), "Stay must reset the streak");
        assert_eq!(sim.final_target.as_deref(), Some("curated:sales"));

        // …and two truly consecutive ones fire.
        let sim = simulate_session(
            &session(&[SALES, STAY, FUND, FUND], FUND),
            &policy(2, true),
        );
        assert_eq!(sim.revisions.len(), 1);
        assert_eq!(sim.revisions[0].to, "curated:fundraising");
        assert_eq!(sim.revisions[0].cutoff_s, 240);
        assert_eq!(sim.final_correct(), Some(true));

        // A DIFFERENT target mid-streak also resets (fund, sales-agree,
        // fund is not two consecutive funds).
        let sim = simulate_session(
            &session(&[SALES, FUND, SALES, FUND], FUND),
            &policy(2, true),
        );
        assert!(sim.revisions.is_empty(), "agreeing verdict must reset the streak");
    }

    #[test]
    fn discovery_block_knob() {
        let routes = [SALES, DISC, DISC];
        // Blocked when the knob is off…
        let sim = simulate_session(&session(&routes, DISC), &policy(2, false));
        assert!(sim.revisions.is_empty(), "revision into discovery must be blocked");
        assert_eq!(sim.final_target.as_deref(), Some("curated:sales"));
        // …fires (and corrects) when it's on.
        let sim = simulate_session(&session(&routes, DISC), &policy(2, true));
        assert_eq!(sim.revisions.len(), 1);
        assert_eq!(sim.revisions[0].to, "curated:discovery");
        assert_eq!(sim.revisions[0].class, RevisionClass::Corrected);
    }

    #[test]
    fn never_revises_to_generated() {
        // Committed sales, then a solid generated streak — the hard rule
        // holds regardless of any knob.
        for allow in [true, false] {
            let sim = simulate_session(
                &session(&[SALES, GEN, GEN, GEN], LiveRoute::SwapGenerated),
                &policy(2, allow),
            );
            assert!(sim.revisions.is_empty(), "generated target must never fire");
        }
        // But a matched custom mode is NOT "generated" — no compile cost,
        // so it may fire.
        let mut s = session(&[SALES, GEN, GEN], SALES);
        for p in &mut s.prefixes[1..] {
            p.matcher_mode_id = Some("cm_1".into());
        }
        let sim = simulate_session(&s, &policy(2, true));
        assert_eq!(sim.revisions.len(), 1);
        assert_eq!(sim.revisions[0].to, "custom:cm_1");
    }

    #[test]
    fn revision_classification_table() {
        // Corrected: wrong first pick, revision lands on the reference.
        let sim = simulate_session(&session(&[SALES, FUND, FUND], FUND), &policy(2, true));
        assert_eq!(sim.revisions[0].class, RevisionClass::Corrected);
        assert_eq!(sim.first_pick_correct(), Some(false));
        assert_eq!(sim.final_correct(), Some(true));

        // Flapped: first pick already matched the reference.
        let sim = simulate_session(&session(&[SALES, FUND, FUND], SALES), &policy(2, true));
        assert_eq!(sim.revisions[0].class, RevisionClass::Flapped);
        assert_eq!(sim.final_correct(), Some(false));

        // Worsened: wrong before, still wrong after.
        let sim = simulate_session(&session(&[SALES, FUND, FUND], DISC), &policy(2, true));
        assert_eq!(sim.revisions[0].class, RevisionClass::Worsened);
    }

    #[test]
    fn consecutive_three_and_max_revisions_cap() {
        // consecutive=3: two agreeing verdicts are not enough…
        let sim = simulate_session(&session(&[SALES, FUND, FUND], FUND), &policy(3, true));
        assert!(sim.revisions.is_empty());
        // …three are.
        let sim = simulate_session(&session(&[SALES, FUND, FUND, FUND], FUND), &policy(3, true));
        assert_eq!(sim.revisions.len(), 1);

        // max_revisions=1 caps the total: after one fired revision a new
        // qualifying streak must not fire again.
        let sim = simulate_session(
            &session(&[SALES, FUND, FUND, DISC, DISC], DISC),
            &policy(2, true),
        );
        assert_eq!(sim.revisions.len(), 1, "capped at one revision");
        assert_eq!(sim.final_target.as_deref(), Some("curated:fundraising"));
    }

    #[test]
    fn csv_parser_handles_quotes_and_commas() {
        let text = "a,b,c\n\"x, y\",\"say \"\"hi\"\"\",3\nplain,,\"multi\nline\"\n";
        let recs = parse_csv(text);
        assert_eq!(recs.len(), 3);
        assert_eq!(recs[1], vec!["x, y", "say \"hi\"", "3"]);
        assert_eq!(recs[2], vec!["plain", "", "multi\nline"]);
    }
}
