//! Study 1 — detection accuracy + latency vs transcript length, plus the
//! Study 1b custom-mode matcher arm. Every prompt/parse/route step goes
//! through the production functions in `nugget_lib`; only the transport
//! (direct Anthropic API) differs from the runtime.

use nugget_lib::audit::classify::{
    build_classify_prompt, parse_classification, route_live, route_report, CallTypeSlug,
    Classification, Confidence, CuratedKind, FlexFrame, LiveRoute, ReportRoute, SellingParty,
    CLASSIFY_MAX_TOKENS, CLASSIFY_SYSTEM_PROMPT,
};
use nugget_lib::audit::transcript_stats;
use nugget_lib::coach::selector::{
    build_mode_match_prompt, parse_mode_match, ModeMatchCandidate, MIN_FINAL_UTTERANCES,
    MIN_FIRST_ATTEMPT_ELAPSED_SEC, MODE_MATCH_MAX_TOKENS, MODE_MATCH_SYSTEM_PROMPT,
};
use nugget_lib::store::UtteranceRow;

use crate::corpus::{SessionMeta, StoredClassification};
use crate::model::AnthropicClient;

/// Prefixes with fewer finalized utterances than this are noise, not a
/// classifiable conversation.
pub const MIN_PREFIX_UTTERANCES: usize = 5;

pub struct PrefixOutcome {
    pub classification: Classification,
    pub live_route: LiveRoute,
    pub report_route: ReportRoute,
    pub latency_ms: u64,
    pub prompt_chars: usize,
    /// True when the verdict was Other@High and saved modes existed, so
    /// the matcher arm actually ran.
    pub matcher_ran: bool,
    pub matcher_mode_id: Option<String>,
    pub matcher_error: Option<String>,
}

pub struct PrefixEval {
    /// None => the full transcript (the reference pass).
    pub cutoff_s: Option<u64>,
    pub n_utterances: usize,
    pub outcome: Result<PrefixOutcome, String>,
}

pub struct SessionEval {
    pub meta: SessionMeta,
    pub stored_p2: Option<StoredClassification>,
    pub full: PrefixEval,
    /// Ascending cutoff order. Empty when the reference pass failed.
    pub prefixes: Vec<PrefixEval>,
    /// Cutoffs inside the call's time window that were NOT classified
    /// because the prefix had fewer than MIN_PREFIX_UTTERANCES rows —
    /// tracked so skipped datapoints stay visible in the report.
    pub skipped: Vec<u64>,
}

/// Whether the SHIPPED selector could ever have attempted at this point:
/// it never classifies before MIN_FIRST_ATTEMPT_ELAPSED_SEC elapsed AND
/// MIN_FINAL_UTTERANCES finalized utterances (`should_attempt` in
/// `coach::selector`). Earlier/thinner datapoints are hypothetical
/// operating points, kept for the "how early COULD we go" question.
pub fn runtime_eligible(elapsed_sec: u64, n_utterances: usize) -> bool {
    elapsed_sec >= MIN_FIRST_ATTEMPT_ELAPSED_SEC && n_utterances >= MIN_FINAL_UTTERANCES
}

/// One classification pass over a row slice: production prompt builder →
/// direct API call → production parse path.
pub async fn classify_rows(
    client: &AnthropicClient,
    model: &str,
    rows: &[UtteranceRow],
) -> Result<(Classification, u64, usize), String> {
    let user_prompt = build_classify_prompt(rows);
    let prompt_chars = user_prompt.len();
    let res = client
        .complete(model, CLASSIFY_SYSTEM_PROMPT, &user_prompt, CLASSIFY_MAX_TOKENS)
        .await
        .map_err(|e| format!("classify call: {e:#}"))?;
    let c = parse_classification(&res.text).map_err(|e| format!("classify parse: {e:#}"))?;
    Ok((c, res.latency_ms, prompt_chars))
}

async fn eval_rows(
    client: &AnthropicClient,
    model: &str,
    cutoff_s: Option<u64>,
    rows: &[UtteranceRow],
    candidates: &[ModeMatchCandidate],
) -> PrefixEval {
    let n_utterances = rows.len();
    let outcome = match classify_rows(client, model, rows).await {
        Err(e) => Err(e),
        Ok((classification, latency_ms, prompt_chars)) => {
            let live_route = route_live(&classification);
            let report_route = route_report(&classification);

            let mut matcher_ran = false;
            let mut matcher_mode_id = None;
            let mut matcher_error = None;
            if live_route == LiveRoute::SwapGenerated && !candidates.is_empty() {
                matcher_ran = true;
                let stats = transcript_stats(rows);
                let prompt = build_mode_match_prompt(&classification, &stats, candidates);
                match client
                    .complete(model, MODE_MATCH_SYSTEM_PROMPT, &prompt, MODE_MATCH_MAX_TOKENS)
                    .await
                {
                    Ok(res) => matcher_mode_id = parse_mode_match(&res.text, candidates),
                    // A matcher transport failure is an abstain at runtime
                    // (generation is the fallback); record it so the report
                    // can distinguish "abstained" from "errored".
                    Err(e) => matcher_error = Some(format!("{e:#}")),
                }
            }

            Ok(PrefixOutcome {
                classification,
                live_route,
                report_route,
                latency_ms,
                prompt_chars,
                matcher_ran,
                matcher_mode_id,
                matcher_error,
            })
        }
    };
    PrefixEval {
        cutoff_s,
        n_utterances,
        outcome,
    }
}

/// Cutoffs inside the call's time window: strictly before 90% of the
/// call's transcript end. (Cutoffs at/beyond the end aren't "skipped" —
/// they don't exist for this call.)
pub fn applicable_cutoffs(cutoffs: &[u64], last_t: f64) -> Vec<u64> {
    cutoffs
        .iter()
        .copied()
        .filter(|&c| (c as f64) < last_t * 0.9)
        .collect()
}

/// Cutoffs eligible for a session: applicable AND with at least
/// MIN_PREFIX_UTTERANCES rows in the prefix.
pub fn eligible_cutoffs(cutoffs: &[u64], rows: &[UtteranceRow], last_t: f64) -> Vec<u64> {
    applicable_cutoffs(cutoffs, last_t)
        .into_iter()
        .filter(|&c| prefix_rows(rows, c).len() >= MIN_PREFIX_UTTERANCES)
        .collect()
}

pub fn prefix_rows(rows: &[UtteranceRow], cutoff_s: u64) -> Vec<UtteranceRow> {
    rows.iter()
        .filter(|u| u.t_end <= cutoff_s as f64)
        .cloned()
        .collect()
}

async fn eval_session(
    client: &AnthropicClient,
    model: &str,
    meta: &SessionMeta,
    rows: &[UtteranceRow],
    stored_p2: Option<StoredClassification>,
    candidates: &[ModeMatchCandidate],
    cutoffs: &[u64],
) -> SessionEval {
    let full = eval_rows(client, model, None, rows, candidates).await;

    let eligible = eligible_cutoffs(cutoffs, rows, meta.last_t);
    let skipped: Vec<u64> = applicable_cutoffs(cutoffs, meta.last_t)
        .into_iter()
        .filter(|c| !eligible.contains(c))
        .collect();

    let prefixes = if full.outcome.is_ok() {
        let futs = eligible.into_iter().map(|c| {
            let prefix = prefix_rows(rows, c);
            async move { eval_rows(client, model, Some(c), &prefix, candidates).await }
        });
        futures::future::join_all(futs).await
    } else {
        // No reference to compare against — burning prefix calls would
        // produce rows the report can't score.
        Vec::new()
    };

    eprintln!(
        "  [study1] {} \"{}\" — reference {}, {} prefix datapoint(s)",
        &meta.id[..meta.id.len().min(8)],
        meta.title,
        match &full.outcome {
            Ok(o) => format!(
                "{}@{}",
                slug_str(o.classification.call_type),
                conf_str(o.classification.confidence)
            ),
            Err(e) => format!("FAILED ({e})"),
        },
        prefixes.len(),
    );

    SessionEval {
        meta: meta.clone(),
        stored_p2,
        full,
        prefixes,
        skipped,
    }
}

pub async fn run(
    client: &AnthropicClient,
    model: &str,
    sessions: &[(SessionMeta, Vec<UtteranceRow>, Option<StoredClassification>)],
    candidates: &[ModeMatchCandidate],
    cutoffs: &[u64],
) -> Vec<SessionEval> {
    let futs = sessions.iter().map(|(meta, rows, p2)| {
        eval_session(client, model, meta, rows, p2.clone(), candidates, cutoffs)
    });
    futures::future::join_all(futs).await
}

// ── String renderings + comparison policy (presentation only — routing
//    itself always comes from nugget_lib) ─────────────────────────────

pub fn slug_str(s: CallTypeSlug) -> &'static str {
    match s {
        CallTypeSlug::Discovery => "discovery",
        CallTypeSlug::Sales => "sales",
        CallTypeSlug::Fundraising => "fundraising",
        CallTypeSlug::Other => "other",
        CallTypeSlug::Unclear => "unclear",
        CallTypeSlug::NotACall => "not_a_call",
    }
}

pub fn conf_str(c: Confidence) -> &'static str {
    match c {
        Confidence::Low => "low",
        Confidence::Medium => "medium",
        Confidence::High => "high",
    }
}

pub fn selling_str(sp: Option<SellingParty>) -> &'static str {
    match sp {
        Some(SellingParty::You) => "you",
        Some(SellingParty::Them) => "them",
        Some(SellingParty::Neither) => "neither",
        None => "",
    }
}

pub fn kind_str(k: CuratedKind) -> &'static str {
    match k {
        CuratedKind::Discovery => "discovery",
        CuratedKind::Sales => "sales",
        CuratedKind::Fundraising => "fundraising",
    }
}

pub fn live_route_str(r: LiveRoute) -> String {
    match r {
        LiveRoute::SwapCurated(k) => format!("swap_curated:{}", kind_str(k)),
        LiveRoute::SwapGenerated => "swap_generated".to_string(),
        LiveRoute::Stay => "stay".to_string(),
    }
}

pub fn report_route_str(r: ReportRoute) -> String {
    match r {
        ReportRoute::Curated(k) => format!("curated:{}", kind_str(k)),
        ReportRoute::Flex(FlexFrame::Typed) => "flex:typed".to_string(),
        ReportRoute::Flex(FlexFrame::Structural) => "flex:structural".to_string(),
        ReportRoute::Flex(FlexFrame::NotACall) => "flex:not_a_call".to_string(),
    }
}

/// What a swap at this datapoint would actually install: the curated
/// kind, a matched custom mode, or a freshly generated coach.
pub fn swap_target(route: LiveRoute, matcher_id: Option<&str>) -> Option<String> {
    match route {
        LiveRoute::SwapCurated(k) => Some(format!("curated:{}", kind_str(k))),
        LiveRoute::SwapGenerated => Some(match matcher_id {
            Some(id) => format!("custom:{id}"),
            None => "generated".to_string(),
        }),
        LiveRoute::Stay => None,
    }
}

/// A swap fired at this cutoff whose target differs from the reference's
/// swap target — or the reference doesn't swap at all.
pub fn premature_wrong_swap(prefix: &PrefixOutcome, reference: &PrefixOutcome) -> bool {
    let Some(pt) = swap_target(prefix.live_route, prefix.matcher_mode_id.as_deref()) else {
        return false;
    };
    match swap_target(reference.live_route, reference.matcher_mode_id.as_deref()) {
        None => true,
        Some(rt) => pt != rt,
    }
}

/// The matcher fired on this prefix with an id the full-transcript
/// matcher didn't land on (different id, or reference abstained).
pub fn custom_mismatch(prefix: &PrefixOutcome, reference: &PrefixOutcome) -> bool {
    match &prefix.matcher_mode_id {
        None => false,
        Some(id) => reference.matcher_mode_id.as_deref() != Some(id.as_str()),
    }
}
