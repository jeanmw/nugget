//! Markdown report + hand-rolled CSV writers. Presentation only — every
//! number here is computed from study structs; no routing/parsing logic.

use std::path::Path;

use anyhow::{Context, Result};

use nugget_lib::audit::classify::{Confidence, LiveRoute};
use nugget_lib::coach::coach_loop::Nudge;
use nugget_lib::coach::selector::{
    LIVE_CLASSIFY_TIMEOUT, MIN_FINAL_UTTERANCES, MIN_FIRST_ATTEMPT_ELAPSED_SEC,
};
use nugget_lib::store::UtteranceRow;

use crate::corpus::{SessionMeta, StoredClassification};
use crate::study1::{
    self, conf_str, custom_mismatch, live_route_str, premature_wrong_swap, report_route_str,
    runtime_eligible, selling_str, slug_str, swap_target, PrefixOutcome, SessionEval,
};
use crate::study2::Study2Session;
use crate::study3::{RevisionClass, SessionSim, Study3Output};
use crate::study4::{split_stats, RunMode, SessionResult as S4Session, SplitStats, Study4Output};

// ── CSV ──────────────────────────────────────────────────────────────

/// Quote a field when it contains a comma, quote, or newline; double
/// embedded quotes. Minimal but correct RFC-4180 escaping.
fn csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn write_csv(path: &Path, header: &[&str], rows: &[Vec<String>]) -> Result<()> {
    let mut out = String::new();
    out.push_str(&header.join(","));
    out.push('\n');
    for row in rows {
        let escaped: Vec<String> = row.iter().map(|f| csv_field(f)).collect();
        out.push_str(&escaped.join(","));
        out.push('\n');
    }
    std::fs::write(path, out).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

pub fn write_nudges_csv(path: &Path, nudges: &[Nudge]) -> Result<()> {
    let rows: Vec<Vec<String>> = nudges
        .iter()
        .map(|n| {
            vec![
                format!("{:.1}", n.t_anchor),
                n.rule.clone(),
                n.severity.clone(),
                n.label.clone(),
                n.text.clone(),
                n.evidence_quote.clone(),
            ]
        })
        .collect();
    write_csv(
        path,
        &["t_anchor", "rule", "severity", "label", "text", "evidence_quote"],
        &rows,
    )
}

const STUDY1_HEADER: &[&str] = &[
    "session_id",
    "title",
    "live_mode",
    "started_at",
    "cutoff_s",
    "n_utterances",
    "runtime_eligible",
    "call_type",
    "call_type_label",
    "confidence",
    "selling_party",
    "real_call",
    "live_route",
    "report_route",
    "latency_ms",
    "matcher_ran",
    "matcher_fired",
    "matcher_mode_id",
    "matcher_error",
    "ref_call_type",
    "ref_confidence",
    "ref_live_route",
    "ref_matcher_mode_id",
    "stored_p2_type",
    "stored_p2_confidence",
    "type_agrees_ref",
    "route_agrees_ref",
    "premature_wrong_swap",
    "custom_mismatch",
    "error",
];

/// Elapsed transcript time a datapoint represents: the cutoff for a
/// prefix, the whole call for the full pass.
fn elapsed_for(cutoff_s: Option<u64>, last_t: f64) -> u64 {
    cutoff_s.unwrap_or(last_t.max(0.0) as u64)
}

fn study1_row(
    eval: &SessionEval,
    cutoff_label: &str,
    cutoff_s: Option<u64>,
    n_utterances: usize,
    o: &PrefixOutcome,
    reference: &PrefixOutcome,
    is_reference_row: bool,
) -> Vec<String> {
    let c = &o.classification;
    let rc = &reference.classification;
    let p2 = eval.stored_p2.as_ref();
    vec![
        eval.meta.id.clone(),
        eval.meta.title.clone(),
        eval.meta.mode.clone(),
        eval.meta.started_at.clone(),
        cutoff_label.to_string(),
        n_utterances.to_string(),
        runtime_eligible(elapsed_for(cutoff_s, eval.meta.last_t), n_utterances).to_string(),
        slug_str(c.call_type).to_string(),
        c.call_type_label.clone(),
        conf_str(c.confidence).to_string(),
        selling_str(c.selling_party).to_string(),
        c.real_call.to_string(),
        live_route_str(o.live_route),
        report_route_str(o.report_route),
        o.latency_ms.to_string(),
        o.matcher_ran.to_string(),
        // "fired" = the matcher produced a strong match, distinct from
        // "ran" (which includes abstains and matcher errors).
        o.matcher_mode_id.is_some().to_string(),
        o.matcher_mode_id.clone().unwrap_or_default(),
        o.matcher_error.clone().unwrap_or_default(),
        slug_str(rc.call_type).to_string(),
        conf_str(rc.confidence).to_string(),
        live_route_str(reference.live_route),
        reference.matcher_mode_id.clone().unwrap_or_default(),
        p2.and_then(|p| p.call_type.clone()).unwrap_or_default(),
        p2.and_then(|p| p.confidence.clone()).unwrap_or_default(),
        (c.call_type == rc.call_type).to_string(),
        (o.live_route == reference.live_route).to_string(),
        if is_reference_row {
            "false".to_string()
        } else {
            premature_wrong_swap(o, reference).to_string()
        },
        if is_reference_row {
            "false".to_string()
        } else {
            custom_mismatch(o, reference).to_string()
        },
        String::new(),
    ]
}

/// Row for a datapoint whose classify pass FAILED — kept in the CSV
/// (call_type "ERROR" + the error column) so no attempt vanishes.
fn study1_error_row(
    eval: &SessionEval,
    cutoff_label: &str,
    cutoff_s: Option<u64>,
    n_utterances: usize,
    reference: Option<&PrefixOutcome>,
    err: &str,
) -> Vec<String> {
    let p2 = eval.stored_p2.as_ref();
    let (ref_type, ref_conf, ref_route, ref_matcher) = match reference {
        Some(r) => (
            slug_str(r.classification.call_type).to_string(),
            conf_str(r.classification.confidence).to_string(),
            live_route_str(r.live_route),
            r.matcher_mode_id.clone().unwrap_or_default(),
        ),
        None => Default::default(),
    };
    vec![
        eval.meta.id.clone(),
        eval.meta.title.clone(),
        eval.meta.mode.clone(),
        eval.meta.started_at.clone(),
        cutoff_label.to_string(),
        n_utterances.to_string(),
        runtime_eligible(elapsed_for(cutoff_s, eval.meta.last_t), n_utterances).to_string(),
        "ERROR".to_string(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        "false".to_string(),
        "false".to_string(),
        String::new(),
        String::new(),
        ref_type,
        ref_conf,
        ref_route,
        ref_matcher,
        p2.and_then(|p| p.call_type.clone()).unwrap_or_default(),
        p2.and_then(|p| p.confidence.clone()).unwrap_or_default(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        err.to_string(),
    ]
}

pub fn write_study1_csv(path: &Path, evals: &[SessionEval]) -> Result<usize> {
    let mut rows = Vec::new();
    for eval in evals {
        let reference = eval.full.outcome.as_ref().ok();
        for p in &eval.prefixes {
            let label = p.cutoff_s.map(|c| c.to_string()).unwrap_or_default();
            match (&p.outcome, reference) {
                (Ok(o), Some(r)) => {
                    rows.push(study1_row(eval, &label, p.cutoff_s, p.n_utterances, o, r, false))
                }
                (Err(e), _) => rows.push(study1_error_row(
                    eval,
                    &label,
                    p.cutoff_s,
                    p.n_utterances,
                    reference,
                    e,
                )),
                // Prefixes are only attempted when the reference passed,
                // so Ok-prefix-without-reference can't occur; skip defensively.
                (Ok(_), None) => {}
            }
        }
        match &eval.full.outcome {
            Ok(r) => rows.push(study1_row(
                eval,
                "full",
                None,
                eval.full.n_utterances,
                r,
                r,
                true,
            )),
            Err(e) => rows.push(study1_error_row(
                eval,
                "full",
                None,
                eval.full.n_utterances,
                None,
                e,
            )),
        }
    }
    let n = rows.len();
    write_csv(path, STUDY1_HEADER, &rows)?;
    Ok(n)
}

// ── Markdown helpers ─────────────────────────────────────────────────

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

fn mmss(t: f64) -> String {
    let total = t.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn id8(id: &str) -> String {
    id.chars().take(8).collect()
}

fn median_p90(mut v: Vec<u64>) -> (u64, u64) {
    if v.is_empty() {
        return (0, 0);
    }
    v.sort_unstable();
    let median = v[v.len() / 2];
    let p90_idx = ((v.len() as f64) * 0.9).ceil() as usize;
    let p90 = v[p90_idx.saturating_sub(1).min(v.len() - 1)];
    (median, p90)
}

fn pct(num: usize, den: usize) -> String {
    if den == 0 {
        "-".to_string()
    } else {
        format!("{:.0}%", num as f64 * 100.0 / den as f64)
    }
}

// ── The report ───────────────────────────────────────────────────────

pub struct ReportCtx<'a> {
    /// Display string for the run's input: the sqlite DB path on normal
    /// runs, the replayed study1.csv path on a standalone Study 3 run.
    pub input_note: &'a str,
    pub model: &'a str,
    pub cutoffs: &'a [u64],
    pub sessions: &'a [(SessionMeta, Vec<UtteranceRow>, Option<StoredClassification>)],
    pub modes_note: &'a str,
    pub modes_count: usize,
    pub study1: Option<&'a [SessionEval]>,
    pub study2: Option<&'a [Study2Session]>,
    pub study3: Option<&'a Study3Output>,
    pub warnings: &'a [String],
    /// (calls, input_tokens, output_tokens, retries) from the direct client.
    pub usage: (u64, u64, u64, u64),
}

pub fn write_report(path: &Path, ctx: &ReportCtx<'_>) -> Result<()> {
    let mut md = String::new();
    header_section(&mut md, ctx);
    if let Some(evals) = ctx.study1 {
        study1_sections(&mut md, evals, ctx);
    }
    if let Some(s2) = ctx.study2 {
        study2_sections(&mut md, s2);
    }
    if let Some(s3) = ctx.study3 {
        study3_section(&mut md, s3);
    }
    appendix_section(&mut md, ctx);
    std::fs::write(path, md).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn header_section(md: &mut String, ctx: &ReportCtx<'_>) {
    let (calls, tin, tout, retries) = ctx.usage;
    let cost = tin as f64 / 1e6 * 1.0 + tout as f64 / 1e6 * 5.0;
    md.push_str("# nugget-eval report\n\n");
    md.push_str(&format!(
        "- generated: {}\n- input: `{}`\n- model: `{}` (classify / matcher / replay)\n- cutoffs (s): {}\n- corpus: {} session(s)\n- custom modes: {}\n- API usage: {} call(s), {} input tokens, {} output tokens, {} retr{} (~${:.2} at Haiku pricing; backend compiles not included)\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        ctx.input_note,
        ctx.model,
        ctx.cutoffs
            .iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join(","),
        ctx.sessions.len(),
        ctx.modes_note,
        calls,
        tin,
        tout,
        retries,
        if retries == 1 { "y" } else { "ies" },
        cost,
    ));
    if let Some(evals) = ctx.study1 {
        let attempted = evals.iter().map(|e| 1 + e.prefixes.len()).sum::<usize>();
        let failed = evals
            .iter()
            .map(|e| {
                usize::from(e.full.outcome.is_err())
                    + e.prefixes.iter().filter(|p| p.outcome.is_err()).count()
            })
            .sum::<usize>();
        let skipped = evals.iter().map(|e| e.skipped.len()).sum::<usize>();
        md.push_str(&format!(
            "- Study 1 datapoints: {attempted} attempted / {} succeeded / {failed} failed / {skipped} skipped (thin prefixes below {} utterances)\n",
            attempted - failed,
            study1::MIN_PREFIX_UTTERANCES,
        ));
    }
    md.push('\n');
    md.push_str(
        "> The reference verdict is itself model output (the full-transcript pass), not human \
         ground truth. Title and live-mode columns are included for human spot-checking.\n\n",
    );
    md.push_str(&format!(
        "> `latency_ms` measures the FINAL SUCCESSFUL attempt only (retries excluded); the \
         shipped selector is single-shot with a {}s timeout (`LIVE_CLASSIFY_TIMEOUT`), so tail \
         latencies here understate live failure risk.\n\n",
        LIVE_CLASSIFY_TIMEOUT.as_secs(),
    ));
    if !ctx.warnings.is_empty() {
        md.push_str("## Warnings\n\n");
        for w in ctx.warnings {
            md.push_str(&format!("- {}\n", md_cell(w)));
        }
        md.push('\n');
    }
}

/// Datapoints at one cutoff paired with their session's reference —
/// `(n_utterances, outcome, reference)` — plus the attempts that never
/// produced a verdict, so nothing silently vanishes from the table.
struct CutoffAgg<'a> {
    points: Vec<(usize, &'a PrefixOutcome, &'a PrefixOutcome)>,
    errors: usize,
    skipped: usize,
}

fn study1_sections(md: &mut String, evals: &[SessionEval], ctx: &ReportCtx<'_>) {
    md.push_str("## Study 1 — detection accuracy + latency vs elapsed transcript time\n\n");

    let failed: Vec<&SessionEval> = evals.iter().filter(|e| e.full.outcome.is_err()).collect();
    if !failed.is_empty() {
        md.push_str("Reference pass FAILED for these sessions (excluded from all Study 1 tables):\n\n");
        for e in &failed {
            if let Err(err) = &e.full.outcome {
                md.push_str(&format!("- `{}` {}: {}\n", id8(&e.meta.id), md_cell(&e.meta.title), md_cell(err)));
            }
        }
        md.push('\n');
    }

    // ── Aggregate accuracy-by-elapsed-time curve ─────────────────────
    let mut per_cutoff: Vec<(u64, CutoffAgg<'_>)> = ctx
        .cutoffs
        .iter()
        .map(|&c| {
            (
                c,
                CutoffAgg {
                    points: Vec::new(),
                    errors: 0,
                    skipped: 0,
                },
            )
        })
        .collect();
    for eval in evals {
        for &c in &eval.skipped {
            if let Some((_, agg)) = per_cutoff.iter_mut().find(|(cc, _)| *cc == c) {
                agg.skipped += 1;
            }
        }
        let reference = eval.full.outcome.as_ref().ok();
        for p in &eval.prefixes {
            let Some(c) = p.cutoff_s else { continue };
            let Some((_, agg)) = per_cutoff.iter_mut().find(|(cc, _)| *cc == c) else {
                continue;
            };
            match (&p.outcome, reference) {
                (Ok(o), Some(r)) => agg.points.push((p.n_utterances, o, r)),
                (Err(_), _) => agg.errors += 1,
                (Ok(_), None) => {}
            }
        }
    }

    md.push_str(
        "| cutoff | n | runtime-elig. n | errors | skipped | swap rate | % high conf | swap agrees w/ ref | premature wrong swap | matcher runs | matched | custom mismatches | median lat (ms) | p90 lat (ms) | avg prompt (KB) |\n\
         |---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for (c, agg) in &per_cutoff {
        let n = agg.points.len();
        if n == 0 && agg.errors == 0 && agg.skipped == 0 {
            continue;
        }
        let below_floor = *c < MIN_FIRST_ATTEMPT_ELAPSED_SEC;
        let cutoff_label = if below_floor {
            format!("{c}s \u{2020}")
        } else {
            format!("{c}s")
        };
        if n == 0 {
            md.push_str(&format!(
                "| {cutoff_label} | 0 | 0 | {} | {} | - | - | - | - | - | - | - | - | - | - |\n",
                agg.errors, agg.skipped,
            ));
            continue;
        }
        let eligible_n = agg
            .points
            .iter()
            .filter(|(nu, _, _)| runtime_eligible(*c, *nu))
            .count();
        let swapped: Vec<_> = agg
            .points
            .iter()
            .filter(|(_, o, _)| o.live_route != LiveRoute::Stay)
            .collect();
        let high = agg
            .points
            .iter()
            .filter(|(_, o, _)| o.classification.confidence == Confidence::High)
            .count();
        let agree = swapped
            .iter()
            .filter(|(_, o, r)| !premature_wrong_swap(o, r))
            .count();
        let premature = agg
            .points
            .iter()
            .filter(|(_, o, r)| premature_wrong_swap(o, r))
            .count();
        let matcher_runs = agg
            .points
            .iter()
            .filter(|(_, o, _)| o.matcher_ran)
            .count();
        let matched = agg
            .points
            .iter()
            .filter(|(_, o, _)| o.matcher_mode_id.is_some())
            .count();
        let mismatches = agg
            .points
            .iter()
            .filter(|(_, o, r)| custom_mismatch(o, r))
            .count();
        let (median, p90) =
            median_p90(agg.points.iter().map(|(_, o, _)| o.latency_ms).collect());
        let avg_kb = agg.points.iter().map(|(_, o, _)| o.prompt_chars).sum::<usize>() as f64
            / n as f64
            / 1024.0;
        md.push_str(&format!(
            "| {cutoff_label} | {n} | {eligible_n} | {} | {} | {} | {} | {} | {} | {matcher_runs} | {matched} | {mismatches} | {median} | {p90} | {avg_kb:.1} |\n",
            agg.errors,
            agg.skipped,
            pct(swapped.len(), n),
            pct(high, n),
            pct(agree, swapped.len()),
            pct(premature, n),
        ));
    }
    // The full-transcript reference row: latency context for the curve.
    let ref_lat: Vec<u64> = evals
        .iter()
        .filter_map(|e| e.full.outcome.as_ref().ok().map(|o| o.latency_ms))
        .collect();
    let ref_errors = evals.iter().filter(|e| e.full.outcome.is_err()).count();
    if !ref_lat.is_empty() || ref_errors > 0 {
        let n = ref_lat.len();
        let (median, p90) = median_p90(ref_lat);
        md.push_str(&format!(
            "| full | {n} | - | {ref_errors} | - | - | - | - | - | - | - | - | {median} | {p90} | - |\n"
        ));
    }
    md.push_str(&format!(
        "\n\u{2020} below the shipped selector's first-attempt floor ({}s elapsed AND {} finalized \
         utterances — `MIN_FIRST_ATTEMPT_ELAPSED_SEC` / `MIN_FINAL_UTTERANCES`) — hypothetical \
         operating points, kept for the \"how early could we go\" question. \"runtime-elig. n\" \
         counts datapoints the shipped selector could actually have attempted.\n\n\
         Note: the shipped selector additionally requires TWO consecutive discovery verdicts \
         before swapping into discovery (`selector::SwapConfirmation`); these per-prefix numbers \
         are single-verdict, so discovery swap rates here OVERSTATE what ships.\n\n",
        MIN_FIRST_ATTEMPT_ELAPSED_SEC, MIN_FINAL_UTTERANCES,
    ));

    // ── Earliest safe cutoff (headline) ──────────────────────────────
    let earliest_safe = |eligible_only: bool| -> Option<u64> {
        per_cutoff.iter().find_map(|(c, agg)| {
            let pts: Vec<_> = agg
                .points
                .iter()
                .filter(|(nu, _, _)| !eligible_only || runtime_eligible(*c, *nu))
                .collect();
            let swaps = pts
                .iter()
                .filter(|(_, o, _)| o.live_route != LiveRoute::Stay)
                .count();
            let premature = pts
                .iter()
                .filter(|(_, o, r)| premature_wrong_swap(o, r))
                .count();
            (swaps > 0 && premature == 0).then_some(*c)
        })
    };
    let fmt_cutoff = |c: Option<u64>| match c {
        Some(c) => format!("{c}s"),
        None => "none".to_string(),
    };
    md.push_str(&format!(
        "**Earliest cutoff with at least one swap and zero premature wrong swaps** — \
         unrestricted: {} / runtime-eligible datapoints only: {}\n\n",
        fmt_cutoff(earliest_safe(false)),
        fmt_cutoff(earliest_safe(true)),
    ));

    // ── Premature wrong swaps ────────────────────────────────────────
    md.push_str("### Premature wrong swaps\n\n");
    let mut any = false;
    for eval in evals {
        let Ok(reference) = &eval.full.outcome else { continue };
        for p in &eval.prefixes {
            let (Some(c), Ok(o)) = (p.cutoff_s, &p.outcome) else { continue };
            if premature_wrong_swap(o, reference) {
                if !any {
                    md.push_str(
                        "| session | cutoff | prefix verdict | prefix swap target | ref swap target |\n|---|---|---|---|---|\n",
                    );
                    any = true;
                }
                md.push_str(&format!(
                    "| `{}` | {c}s | {}@{} | {} | {} |\n",
                    id8(&eval.meta.id),
                    slug_str(o.classification.call_type),
                    conf_str(o.classification.confidence),
                    swap_target(o.live_route, o.matcher_mode_id.as_deref()).unwrap_or_default(),
                    swap_target(reference.live_route, reference.matcher_mode_id.as_deref())
                        .unwrap_or_else(|| "(no swap)".to_string()),
                ));
            }
        }
    }
    if !any {
        md.push_str("None.\n");
    }
    md.push('\n');

    // ── Custom mismatches ────────────────────────────────────────────
    md.push_str("### Custom-mode matcher mismatches\n\n");
    let mut any = false;
    for eval in evals {
        let Ok(reference) = &eval.full.outcome else { continue };
        for p in &eval.prefixes {
            let (Some(c), Ok(o)) = (p.cutoff_s, &p.outcome) else { continue };
            if custom_mismatch(o, reference) {
                if !any {
                    md.push_str(
                        "| session | cutoff | prefix matched mode | ref matcher outcome |\n|---|---|---|---|\n",
                    );
                    any = true;
                }
                md.push_str(&format!(
                    "| `{}` | {c}s | {} | {} |\n",
                    id8(&eval.meta.id),
                    o.matcher_mode_id.as_deref().unwrap_or(""),
                    reference
                        .matcher_mode_id
                        .as_deref()
                        .unwrap_or("(abstained)"),
                ));
            }
        }
    }
    if !any {
        md.push_str("None.\n");
    }
    md.push('\n');

    // ── Per-session detail ───────────────────────────────────────────
    md.push_str("### Per-session detail\n\n");
    md.push_str(
        "| session | title | live mode | reference verdict | stored P2 label | earliest swap cutoff | earliest swap matched ref target |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for eval in evals {
        let Ok(reference) = &eval.full.outcome else { continue };
        let earliest = eval.prefixes.iter().find_map(|p| match (&p.outcome, p.cutoff_s) {
            (Ok(o), Some(c)) if o.live_route != LiveRoute::Stay => Some((c, o)),
            _ => None,
        });
        let (cutoff_txt, matched_txt) = match earliest {
            Some((c, o)) => (
                format!("{c}s"),
                if premature_wrong_swap(o, reference) { "NO" } else { "yes" }.to_string(),
            ),
            None => ("never".to_string(), "-".to_string()),
        };
        let p2 = eval
            .stored_p2
            .as_ref()
            .map(|p| {
                format!(
                    "{}@{}",
                    p.call_type.as_deref().unwrap_or("?"),
                    p.confidence.as_deref().unwrap_or("?")
                )
            })
            .unwrap_or_else(|| "-".to_string());
        md.push_str(&format!(
            "| `{}` | {} | {} | {}@{} ({}) | {} | {} | {} |\n",
            id8(&eval.meta.id),
            md_cell(&eval.meta.title),
            eval.meta.mode,
            slug_str(reference.classification.call_type),
            conf_str(reference.classification.confidence),
            md_cell(&reference.classification.call_type_label),
            p2,
            cutoff_txt,
            matched_txt,
        ));
    }
    md.push('\n');

    // ── Study 1b — matcher precision ─────────────────────────────────
    md.push_str("### Study 1b — custom-mode matcher precision\n\n");
    if ctx.modes_count == 0 {
        md.push_str("No custom modes available — the matcher arm never ran.\n\n");
        return;
    }
    md.push_str(
        "\"Right\"/\"wrong\" is relative to the FULL-TRANSCRIPT matcher outcome, which is itself \
         model output — eyeball the picks before trusting the counts.\n\n",
    );
    let mut any = false;
    for eval in evals {
        let Ok(reference) = &eval.full.outcome else { continue };
        if !reference.matcher_ran {
            continue;
        }
        if !any {
            md.push_str(
                "| session | title | modes available | ref matcher pick | prefix right | prefix wrong | prefix abstained | matcher errors |\n\
                 |---|---|---|---|---|---|---|---|\n",
            );
            any = true;
        }
        let mut right = 0usize;
        let mut wrong = 0usize;
        let mut abstained = 0usize;
        let mut errors = 0usize;
        for p in &eval.prefixes {
            let Ok(o) = &p.outcome else { continue };
            if !o.matcher_ran {
                continue;
            }
            if o.matcher_error.is_some() {
                errors += 1;
            } else {
                match (&o.matcher_mode_id, &reference.matcher_mode_id) {
                    (None, _) => abstained += 1,
                    (Some(a), Some(b)) if a == b => right += 1,
                    (Some(_), _) => wrong += 1,
                }
            }
        }
        md.push_str(&format!(
            "| `{}` | {} | {} | {} | {right} | {wrong} | {abstained} | {errors} |\n",
            id8(&eval.meta.id),
            md_cell(&eval.meta.title),
            ctx.modes_count,
            reference.matcher_mode_id.as_deref().unwrap_or("(abstained)"),
        ));
    }
    if !any {
        md.push_str("No session's reference verdict was Other@High — the matcher never ran.\n");
    }
    md.push('\n');
}

// ── Study 2 rendering ────────────────────────────────────────────────

fn pair_nudges<'a>(
    cur: &'a [Nudge],
    gen: &'a [Nudge],
) -> Vec<(Option<&'a Nudge>, Option<&'a Nudge>)> {
    const WINDOW: f64 = 30.0;
    let mut used = vec![false; gen.len()];
    let mut rows: Vec<(Option<&Nudge>, Option<&Nudge>)> = Vec::new();
    for c in cur {
        let best = gen
            .iter()
            .enumerate()
            .filter(|(i, g)| !used[*i] && (g.t_anchor - c.t_anchor).abs() <= WINDOW)
            .min_by(|(_, a), (_, b)| {
                (a.t_anchor - c.t_anchor)
                    .abs()
                    .partial_cmp(&(b.t_anchor - c.t_anchor).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i);
        match best {
            Some(i) => {
                used[i] = true;
                rows.push((Some(c), Some(&gen[i])));
            }
            None => rows.push((Some(c), None)),
        }
    }
    for (i, g) in gen.iter().enumerate() {
        if !used[i] {
            rows.push((None, Some(g)));
        }
    }
    rows.sort_by(|a, b| {
        let ta = a.0.or(a.1).map(|n| n.t_anchor).unwrap_or(0.0);
        let tb = b.0.or(b.1).map(|n| n.t_anchor).unwrap_or(0.0);
        ta.partial_cmp(&tb).unwrap_or(std::cmp::Ordering::Equal)
    });
    rows
}

fn arm_stats_row(name: &str, nudges: &[Nudge], duration_sec: f64, overlap: usize) -> String {
    let mut rules: Vec<&str> = nudges.iter().map(|n| n.rule.as_str()).collect();
    rules.sort_unstable();
    rules.dedup();
    let per_10min = if duration_sec > 0.0 {
        nudges.len() as f64 / (duration_sec / 600.0)
    } else {
        0.0
    };
    let mut sevs: Vec<(String, usize)> = Vec::new();
    for n in nudges {
        match sevs.iter_mut().find(|(s, _)| *s == n.severity) {
            Some((_, count)) => *count += 1,
            None => sevs.push((n.severity.clone(), 1)),
        }
    }
    let sev_mix = sevs
        .iter()
        .map(|(s, c)| format!("{s}:{c}"))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "| {name} | {} | {} | {per_10min:.1} | {} | {overlap} |\n",
        nudges.len(),
        rules.len(),
        if sev_mix.is_empty() { "-".to_string() } else { sev_mix },
    )
}

fn nudge_cells(n: Option<&Nudge>) -> (String, String, String) {
    match n {
        Some(n) => (
            mmss(n.t_anchor),
            format!("{}/{}", md_cell(&n.rule), md_cell(&n.severity)),
            md_cell(&n.text),
        ),
        None => ("".into(), "".into(), "".into()),
    }
}

fn study2_sections(md: &mut String, sessions: &[Study2Session]) {
    md.push_str("## Study 2 — generated vs curated coach (side-by-side, no conclusions)\n\n");
    if sessions.is_empty() {
        md.push_str("No sessions qualified (need a curated-type reference verdict at high confidence).\n\n");
        return;
    }
    for s in sessions {
        md.push_str(&format!(
            "### `{}` {} — {} arm\n\n",
            id8(&s.meta.id),
            md_cell(&s.meta.title),
            study1::kind_str(s.kind),
        ));
        md.push_str(&format!("- picked because: {}\n", md_cell(&s.pick_reason)));
        md.push_str(&format!(
            "- selector input: {}\n",
            match s.selector_cutoff {
                Some(c) => format!("earliest swapping prefix at {c}s"),
                None => "reference classification (NO prefix swapped to this coach — less realistic input)".to_string(),
            }
        ));
        match &s.outcome {
            Err(e) => {
                md.push_str(&format!("- **SKIPPED**: {}\n\n", md_cell(e)));
                continue;
            }
            Ok(pair) => {
                md.push_str(&format!(
                    "- generated coach: \"{}\" (compile {}, input hash `{}`)\n",
                    md_cell(&s.generated_label),
                    if s.compile_cached { "cached" } else { "fresh" },
                    s.description_hash,
                ));
                md.push_str(&format!("- compile description: > {}\n\n", md_cell(&s.description)));
                if pair.curated.tick_errors + pair.generated.tick_errors > 0 {
                    md.push_str(&format!(
                        "- tick call errors: curated {}, generated {} (ticks lost to transport errors)\n\n",
                        pair.curated.tick_errors, pair.generated.tick_errors,
                    ));
                }

                let rows = pair_nudges(&pair.curated.nudges, &pair.generated.nudges);
                let overlap = rows.iter().filter(|(a, b)| a.is_some() && b.is_some()).count();
                let duration = s.meta.last_t;

                md.push_str("| arm | nudges | distinct rules | per 10 min | severity mix | anchor overlap (±30s) |\n|---|---|---|---|---|---|\n");
                md.push_str(&arm_stats_row("curated", &pair.curated.nudges, duration, overlap));
                md.push_str(&arm_stats_row("generated", &pair.generated.nudges, duration, overlap));
                md.push('\n');

                md.push_str(
                    "| t (cur) | curated rule/sev | curated text | t (gen) | generated rule/sev | generated text |\n\
                     |---|---|---|---|---|---|\n",
                );
                for (c, g) in &rows {
                    let (ct, cr, ctx_) = nudge_cells(*c);
                    let (gt, gr, gtx) = nudge_cells(*g);
                    md.push_str(&format!("| {ct} | {cr} | {ctx_} | {gt} | {gr} | {gtx} |\n"));
                }
                md.push('\n');
                md.push_str(&format!(
                    "Raw nudge dumps: `study2_{0}_curated.csv` / `study2_{0}_generated.csv`\n\n",
                    id8(&s.meta.id),
                ));
            }
        }
    }
}

// ── Study 3 rendering ────────────────────────────────────────────────

const STUDY3_HEADER: &[&str] = &[
    "session_id",
    "title",
    "policy_consecutive",
    "policy_allow_into_discovery",
    "policy_max_revisions",
    "ref_target",
    "first_swap_cutoff_s",
    "first_target",
    "first_pick_correct",
    "revisions_fired",
    "revision_cutoff_s",
    "revision_from",
    "revision_to",
    "revision_class",
    "final_target",
    "final_correct",
];

fn opt_bool(b: Option<bool>) -> String {
    b.map(|v| v.to_string()).unwrap_or_default()
}

pub fn write_study3_csv(path: &Path, out: &Study3Output) -> Result<usize> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for (policy, sims) in &out.policies {
        for sim in sims {
            // The grid caps at one revision; join with ';' if a future
            // policy fires more.
            let join = |f: &dyn Fn(&crate::study3::Revision) -> String| -> String {
                sim.revisions.iter().map(|r| f(r)).collect::<Vec<_>>().join(";")
            };
            rows.push(vec![
                sim.session_id.clone(),
                sim.title.clone(),
                policy.consecutive.to_string(),
                policy.allow_into_discovery.to_string(),
                policy.max_revisions.to_string(),
                sim.ref_target.clone().unwrap_or_default(),
                sim.first_swap
                    .as_ref()
                    .map(|(c, _)| c.to_string())
                    .unwrap_or_default(),
                sim.first_swap
                    .as_ref()
                    .map(|(_, t)| t.clone())
                    .unwrap_or_default(),
                opt_bool(sim.first_pick_correct()),
                sim.revisions.len().to_string(),
                join(&|r| r.cutoff_s.to_string()),
                join(&|r| r.from.clone()),
                join(&|r| r.to.clone()),
                join(&|r| r.class.as_str().to_string()),
                sim.final_target.clone().unwrap_or_default(),
                opt_bool(sim.final_correct()),
            ]);
        }
    }
    let n = rows.len();
    write_csv(path, STUDY3_HEADER, &rows)?;
    Ok(n)
}

fn study3_section(md: &mut String, out: &Study3Output) {
    md.push_str("## Study 3 — revision-policy simulation\n\n");
    md.push_str(&format!(
        "Source: {}. Pure replay of stored per-cutoff verdicts — zero API calls.\n\n",
        md_cell(&out.source),
    ));
    let Some((_, first_sims)) = out.policies.first() else {
        md.push_str("No policies simulated.\n\n");
        return;
    };
    if first_sims.is_empty() {
        md.push_str("No sessions had a usable verdict sequence.\n\n");
        return;
    }

    // First-pick stats are policy-independent (the commit logic is the
    // shipped SwapConfirmation in every cell) — state them once.
    let n = first_sims.len();
    let swapped: Vec<&SessionSim> =
        first_sims.iter().filter(|s| s.first_swap.is_some()).collect();
    let correct = swapped
        .iter()
        .filter(|s| s.first_pick_correct() == Some(true))
        .count();
    md.push_str(&format!(
        "**First pick (policy-independent, shipped `SwapConfirmation` semantics):** \
         {n} session(s); {} swapped; first pick matched the reference target in {}/{} \
         swapped ({}); {} never swapped.\n\n",
        swapped.len(),
        correct,
        swapped.len(),
        pct(correct, swapped.len()),
        n - swapped.len(),
    ));

    md.push_str(
        "| consecutive | allow into discovery | revisions fired | corrected | flapped | worsened | median revision cutoff (s) | corrected : harmed |\n\
         |---|---|---|---|---|---|---|---|\n",
    );
    for (policy, sims) in &out.policies {
        let revisions: Vec<&crate::study3::Revision> =
            sims.iter().flat_map(|s| s.revisions.iter()).collect();
        let count_class = |c: RevisionClass| revisions.iter().filter(|r| r.class == c).count();
        let corrected = count_class(RevisionClass::Corrected);
        let flapped = count_class(RevisionClass::Flapped);
        let worsened = count_class(RevisionClass::Worsened);
        let median = if revisions.is_empty() {
            "-".to_string()
        } else {
            median_p90(revisions.iter().map(|r| r.cutoff_s).collect())
                .0
                .to_string()
        };
        md.push_str(&format!(
            "| {} | {} | {} | {corrected} | {flapped} | {worsened} | {median} | {corrected} : {} |\n",
            policy.consecutive,
            if policy.allow_into_discovery { "yes" } else { "no" },
            revisions.len(),
            flapped + worsened,
        ));
    }
    md.push_str(
        "\nEvery cell: max 1 revision per session, and revisions to a \"generated\" target \
         NEVER fire (a mid-call compile costs an Opus call and a visible coach hiccup — hard \
         rule, not a knob; matched `custom:<id>` targets are allowed). \"harmed\" = flapped \
         (churned an already-correct coach) + worsened (wrong to wrong). Median revision cutoff \
         is over ALL fired revisions in the cell.\n\n",
    );
    md.push_str(
        "Caveats:\n\n\
         - Cutoff slices approximate but do NOT equal the runtime's growth-gated attempt \
         cadence (`should_attempt` re-attempts on transcript growth, not at fixed elapsed \
         marks) — treat the sequence as attempt ORDER, not attempt timing.\n\
         - The reference is itself model output and can flip between runs on adjacent-frame \
         sessions — corrected/flapped/worsened labels inherit that noise.\n\n",
    );
    md.push_str("Per-session detail: `study3.csv` (one row per session × policy).\n\n");
}

// ── Study 4 rendering ────────────────────────────────────────────────

const STUDY4_HEADER: &[&str] = &[
    "session_id",
    "surface",
    "db_id",
    "t_anchor",
    "rule",
    "text",
    "verdict",
    "label_kind",
    "label_db_id",
    "label_rating",
    "label_source",
    "similarity",
    "t_diff_s",
];

/// One row per fired item with its match verdict.
pub fn write_study4_csv(path: &Path, out: &Study4Output) -> Result<usize> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for s in &out.sessions {
        for (f, m) in s.fired.iter().zip(&s.matches) {
            let (verdict, lk, lid, lr, ls, sim, td) = match m {
                Some(m) => {
                    let l = &s.labels[m.label_idx];
                    (
                        if l.rating >= 4 { "matched_noise" } else { "matched_good" },
                        l.kind.clone(),
                        l.db_id.to_string(),
                        l.rating.to_string(),
                        l.source.clone(),
                        format!("{:.3}", m.similarity),
                        format!("{:.1}", m.t_diff),
                    )
                }
                None => (
                    "new",
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                ),
            };
            rows.push(vec![
                s.session_id.clone(),
                f.kind.clone(),
                f.db_id.map(|i| i.to_string()).unwrap_or_default(),
                format!("{:.1}", f.t_anchor),
                f.rule.clone(),
                f.text.clone(),
                verdict.to_string(),
                lk,
                lid,
                lr,
                ls,
                sim,
                td,
            ]);
        }
    }
    let n = rows.len();
    write_csv(path, STUDY4_HEADER, &rows)?;
    Ok(n)
}

fn s4_rate(b: crate::study4::Bucket) -> String {
    pct(b.matched, b.total)
}

fn s4_fired_per_30min(fired: usize, last_t: f64) -> String {
    if last_t <= 0.0 {
        "-".to_string()
    } else {
        format!("{:.1}", fired as f64 / (last_t / 1800.0))
    }
}

fn s4_split_row(md: &mut String, name: &str, st: &SplitStats) {
    let labels: usize = st.r.iter().map(|b| b.total).sum();
    md.push_str(&format!(
        "| {name} | {labels} | {} | {} | {} | {} | {} |\n",
        st.noise().total,
        s4_rate(st.noise()),
        s4_rate(st.r[0]),
        s4_rate(st.r[1]),
        s4_rate(st.r[2]),
    ));
}

fn s4_session_cells(s: &S4Session) -> String {
    let st = split_stats(std::slice::from_ref(s), None);
    let matched_good: usize = st.r[..3].iter().map(|b| b.matched).sum();
    let matched_noise = st.noise().matched;
    let new = s.matches.iter().filter(|m| m.is_none()).count();
    format!(
        "| `{}` | {} | {} | {} | {} | {} | {matched_good} | {matched_noise} | {new} | {} | {} | {} | {} | {} | {} |",
        id8(&s.session_id),
        md_cell(&s.title),
        s.mode,
        mmss(s.last_t),
        s.fired.len(),
        s.labels.len(),
        s4_rate(st.noise()),
        s4_rate(st.r[0]),
        s4_rate(st.r[1]),
        s4_rate(st.r[2]),
        pct(new, s.fired.len()),
        s4_fired_per_30min(s.fired.len(), s.last_t),
    )
}

pub fn write_study4_report(path: &Path, out: &Study4Output) -> Result<()> {
    let mut md = String::new();
    md.push_str(&format!(
        "# Study 4 — labeled nudge regression ({})\n\n",
        out.mode.as_str()
    ));
    md.push_str(&format!(
        "- generated: {}\n- db: `{}`\n- labels: `{}`\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        out.db_note,
        out.labels_note,
    ));
    if let Some(model) = &out.model {
        let (calls, tin, tout_, retries) = out.usage;
        md.push_str(&format!(
            "- model: `{model}` — {calls} API call(s), {tin} in / {tout_} out tokens, {retries} retried attempt(s)\n"
        ));
    }
    md.push_str(&format!(
        "- sessions scored: {} ({} skipped)\n- unresolved labels kept aside in the labels file: {}\n\n",
        out.sessions.len(),
        out.skipped.len(),
        out.unresolved_labels,
    ));

    md.push_str(
        "> LIMITATION: replay drives ONLY the coach-loop nudge surface — the guidance-card \
         loop, General mode's deterministic observer, and the deterministic timer observer \
         (`coach::timers` — PACE-01 + compiled `timer_match` rules, which own the \
         turn-taking family since Phase 1) are NOT replayed, so pacing fires show as zero \
         here while production emits them deterministically. Card labels are \
         scored in `--baseline` mode only; replay scores nudge-kind labels exclusively. \
         Replay prompts are composed WITHOUT founder context or a live context summary \
         (parity across sessions), while the original persisted nudges may have had both.\n\n",
    );
    match out.mode {
        RunMode::Baseline => md.push_str(
            "> Baseline sanity expectation: silver labels were derived from these exact DB \
             rows and matching is by db_id, so matched-silver should be ~100%. The rating \
             distribution below is the review's distribution over the labeled subset — the \
             scorer must reproduce it. New items are persisted rows the review did not rate \
             per-id (deliberate seed omissions, e.g. most of the 109-card flood), not \
             regressions.\n\n",
        ),
        RunMode::Replay => md.push_str(
            "> Replay matching is fuzzy: same session, |t_anchor delta| <= 45s AND \
             (normalized rule equality OR text similarity >= 0.55), greedy by similarity, \
             each label matched at most once.\n\n",
        ),
    }

    if !out.notes.is_empty() {
        md.push_str("## Notes\n\n");
        for n in &out.notes {
            md.push_str(&format!("- {}\n", md_cell(n)));
        }
        md.push('\n');
    }

    // ── Label rating distribution ────────────────────────────────────
    md.push_str("## Label rating distribution (scored sessions)\n\n");
    let combined = split_stats(&out.sessions, None);
    let gold = split_stats(&out.sessions, Some("gold"));
    let silver = split_stats(&out.sessions, Some("silver"));
    let total: usize = combined.r.iter().map(|b| b.total).sum();
    md.push_str(
        "| rating | combined | % | matched | gold | matched | silver | matched |\n\
         |---|---|---|---|---|---|---|---|\n",
    );
    for i in 0..5 {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
            i + 1,
            combined.r[i].total,
            pct(combined.r[i].total, total),
            combined.r[i].matched,
            gold.r[i].total,
            gold.r[i].matched,
            silver.r[i].total,
            silver.r[i].matched,
        ));
    }
    let matched_total: usize = combined.r.iter().map(|b| b.matched).sum();
    md.push_str(&format!(
        "| all | {total} | 100% | {matched_total} | {} | {} | {} | {} |\n\n",
        gold.r.iter().map(|b| b.total).sum::<usize>(),
        gold.r.iter().map(|b| b.matched).sum::<usize>(),
        silver.r.iter().map(|b| b.total).sum::<usize>(),
        silver.r.iter().map(|b| b.matched).sum::<usize>(),
    ));

    // ── Aggregate rates by label source ──────────────────────────────
    md.push_str("## Aggregate rates\n\n");
    md.push_str(
        "noise-refire = matched r4/r5 labels / total r4/r5 labels (LOWER is better after \
         precision changes). Retention = matched / total at that rating (r1 floor: 0.90).\n\n",
    );
    md.push_str(
        "| split | labels | r4/5 labels | noise-refire | r1 retention | r2 retention | r3 retention |\n\
         |---|---|---|---|---|---|---|\n",
    );
    s4_split_row(&mut md, "combined", &combined);
    s4_split_row(&mut md, "gold", &gold);
    s4_split_row(&mut md, "silver", &silver);
    let fired_total: usize = out.sessions.iter().map(|s| s.fired.len()).sum();
    let new_total: usize = out
        .sessions
        .iter()
        .map(|s| s.matches.iter().filter(|m| m.is_none()).count())
        .sum();
    let dur_total: f64 = out.sessions.iter().map(|s| s.last_t).sum();
    md.push_str(&format!(
        "\nFired items: {fired_total} total, {new_total} matching no label (new-item rate {}), \
         {} fired per 30 transcript-minutes across {} of transcript.\n\n",
        pct(new_total, fired_total),
        s4_fired_per_30min(fired_total, dur_total),
        mmss(dur_total),
    ));

    // ── Per-session detail ───────────────────────────────────────────
    md.push_str("## Per-session\n\n");
    md.push_str(
        "| session | title | mode | dur | fired | labels | matched-good | matched-noise | new | noise-refire | r1 ret | r2 ret | r3 ret | new rate | fired/30min |\n\
         |---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for s in &out.sessions {
        md.push_str(&s4_session_cells(s));
        md.push('\n');
    }
    md.push('\n');
    let tick_errors: usize = out.sessions.iter().map(|s| s.tick_errors).sum();
    if tick_errors > 0 {
        md.push_str(&format!(
            "{tick_errors} replay tick call(s) failed on transport errors — those ticks fired nothing.\n\n"
        ));
    }

    if !out.skipped.is_empty() {
        md.push_str("## Skipped sessions\n\n");
        for (sid, reason) in &out.skipped {
            md.push_str(&format!("- `{sid}`: {}\n", md_cell(reason)));
        }
        md.push('\n');
    }

    md.push_str("Per-fired-item verdicts: `study4.csv`.\n");
    std::fs::write(path, md).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn appendix_section(md: &mut String, ctx: &ReportCtx<'_>) {
    // A standalone Study 3 replay has no corpus of its own — the sessions
    // are listed in the replayed run's report.
    if ctx.sessions.is_empty() {
        return;
    }
    md.push_str("## Appendix — sessions evaluated\n\n");
    md.push_str("| session | title | live mode | duration | finalized utterances |\n|---|---|---|---|---|\n");
    for (meta, _, _) in ctx.sessions {
        md.push_str(&format!(
            "| `{}` | {} | {} | {} | {} |\n",
            id8(&meta.id),
            md_cell(&meta.title),
            meta.mode,
            mmss(meta.last_t),
            meta.final_count,
        ));
    }
    md.push('\n');
}
