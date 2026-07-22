//! Study 2 — generated-vs-curated coach quality. For sessions whose
//! reference verdict is a curated type at High confidence, compile a
//! generated coach from the realistic selector-input prefix (via the
//! real backend compile route), then replay the SAME call through both
//! the curated builtin prompt and the generated prompt using the
//! production replay engine. Output is side-by-side nudge evidence for
//! human judgment — no automated conclusions.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use nugget_lib::audit::classify::{Classification, CuratedKind, LiveRoute};
use nugget_lib::coach::coach_loop::{parse_nudge_text, Nudge, SYSTEM_PROMPT};
use nugget_lib::coach::compose_system_prompt;
use nugget_lib::coach::custom_mode::{CompiledMode, CustomMode, ModeSource, COMPILER_MODEL};
use nugget_lib::coach::prompts;
use nugget_lib::coach::replay::drive_replay;
use nugget_lib::coach::selector::build_generated_mode_description;
use nugget_lib::store::UtteranceRow;
use nugget_lib::transcribe::{SpeakerId, Utterance};
use sha2::{Digest, Sha256};

use crate::backend::{self, Creds};
use crate::corpus::{SessionMeta, StoredClassification};
use crate::model::AnthropicClient;
use crate::study1::{self, SessionEval};

/// Mirrors the live loop's `call_anthropic` max_tokens (loop.rs).
pub const COACH_MAX_TOKENS: u32 = 300;

pub struct ArmRun {
    pub nudges: Vec<Nudge>,
    pub tick_errors: usize,
}

pub struct ArmPair {
    pub curated: ArmRun,
    pub generated: ArmRun,
}

pub struct Study2Session {
    pub meta: SessionMeta,
    pub kind: CuratedKind,
    pub pick_reason: String,
    /// Cutoff whose prefix produced the selector-input classification;
    /// None when no prefix swapped and the reference verdict was used.
    pub selector_cutoff: Option<u64>,
    pub description: String,
    /// First 12 hex chars of sha256(description + model) — the compile
    /// cache key suffix, printed in the report so cache hits are
    /// attributable to their exact input.
    pub description_hash: String,
    pub compile_cached: bool,
    pub generated_label: String,
    /// Err = session skipped (compile/credentials failure), with reason.
    pub outcome: Result<ArmPair, String>,
}

/// Cache-key hash: the compile input is the description (which itself
/// depends on the classification + cutoffs) — key the cache by content,
/// not just session id, so changed inputs re-compile instead of reusing
/// a stale mode. `model` is included since the run's model shapes the
/// prefix verdict the description was built from.
pub fn description_hash(description: &str, model: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(description.as_bytes());
    hasher.update(model.as_bytes());
    hex::encode(hasher.finalize())[..12].to_string()
}

pub fn to_utterances(rows: &[UtteranceRow]) -> Vec<Utterance> {
    rows.iter()
        .map(|r| Utterance {
            speaker: match r.speaker.as_str() {
                "founder" => SpeakerId::Founder,
                "prospect" => SpeakerId::Prospect,
                _ => SpeakerId::Unknown,
            },
            text: r.text.clone(),
            t_start: r.t_start,
            t_end: r.t_end,
            is_final: r.is_final,
            remote_label: r.remote_label,
        })
        .collect()
}

/// Ticks the replay driver would fire for this transcript — used by the
/// dry-run cost estimator (no API calls).
pub async fn count_ticks(rows: &[UtteranceRow]) -> usize {
    let mut n = 0usize;
    drive_replay(to_utterances(rows), &Default::default(), |_t| {
        n += 1;
        async { None }
    })
    .await;
    n
}

fn curated_base_prompt(kind: CuratedKind) -> String {
    match kind {
        CuratedKind::Discovery => SYSTEM_PROMPT.to_string(),
        CuratedKind::Sales => prompts::sales::coach_system_prompt(),
        CuratedKind::Fundraising => prompts::fundraising::coach_system_prompt(),
    }
}

fn custom_mode_from_compiled(compiled: CompiledMode, description: &str) -> CustomMode {
    CustomMode {
        id: "generated-eval".to_string(),
        slug: "generated-eval".to_string(),
        label: compiled.label,
        emoji: compiled.emoji,
        accent_color: compiled.accent_color,
        persona: compiled.persona,
        one_liner: compiled.one_liner,
        coach_rules: compiled.coach_rules,
        guidance_focus: compiled.guidance_focus,
        shared_triggers: compiled.shared_triggers,
        nudge_level: compiled.nudge_level,
        user_label: compiled.user_label,
        counterpart_label: compiled.counterpart_label,
        source: ModeSource {
            free_form_description: description.to_string(),
            ingested_urls: vec![],
            compiled_at: chrono::Utc::now().timestamp_millis(),
            compiler_model: COMPILER_MODEL.to_string(),
        },
        version: 1,
    }
}

async fn run_arm(
    client: &AnthropicClient,
    model: &str,
    system_prompt: &str,
    precheck: &nugget_lib::coach::suppress::PrecheckCfg,
    utts: Vec<Utterance>,
) -> ArmRun {
    let errors = AtomicUsize::new(0);
    let nudges = drive_replay(utts, precheck, |tick| {
        let errors = &errors;
        async move {
            match client
                .complete(model, system_prompt, &tick.user_prompt, COACH_MAX_TOKENS)
                .await
            {
                Ok(res) => parse_nudge_text(&res.text),
                Err(e) => {
                    errors.fetch_add(1, Ordering::Relaxed);
                    eprintln!("  [study2] replay tick failed: {e:#}");
                    None
                }
            }
        }
    })
    .await;
    ArmRun {
        nudges,
        tick_errors: errors.load(Ordering::Relaxed),
    }
}

/// Compile-or-cache. The compile route is rate-limited to 5/min, so
/// successful compiles are cached and reused across runs. Cache files
/// are keyed `<session_id>-<hash12>.json` where hash12 covers the
/// description + model, so a changed compile input never reuses a
/// stale mode.
async fn compiled_for_session(
    compiled_dir: &Path,
    session_id: &str,
    desc_hash: &str,
    creds: Result<&Creds, &String>,
    description: &str,
    persona: &str,
) -> Result<(CompiledMode, bool), String> {
    let cache_path = compiled_dir.join(format!("{session_id}-{desc_hash}.json"));
    if cache_path.exists() {
        let bytes = std::fs::read(&cache_path)
            .map_err(|e| format!("read compile cache {}: {e}", cache_path.display()))?;
        let compiled: CompiledMode = serde_json::from_slice(&bytes)
            .map_err(|e| format!("parse compile cache {}: {e}", cache_path.display()))?;
        return Ok((compiled, true));
    }
    let creds = creds.map_err(|e| {
        format!(
            "Study 2's compile call needs the installed app's credentials \
             (Windows Credential Manager entry com.nugget.app/auth-token): {e}"
        )
    })?;
    let compiled = backend::compile_mode(creds, description, persona)
        .await
        .map_err(|e| format!("compile via backend: {e:#}"))?;
    std::fs::create_dir_all(compiled_dir)
        .map_err(|e| format!("create {}: {e}", compiled_dir.display()))?;
    let json = serde_json::to_string_pretty(&compiled).map_err(|e| e.to_string())?;
    std::fs::write(&cache_path, json)
        .map_err(|e| format!("write compile cache {}: {e}", cache_path.display()))?;
    Ok((compiled, false))
}

struct Candidate<'a> {
    meta: &'a SessionMeta,
    rows: &'a [UtteranceRow],
    kind: CuratedKind,
    reference: Classification,
    eval: Option<&'a SessionEval>,
}

/// Pick up to `n`: diversity of curated type first (round-robin
/// discovery→sales→fundraising), then longest final_count within a type.
fn pick_candidates<'a>(mut cands: Vec<Candidate<'a>>, n: usize) -> Vec<(Candidate<'a>, String)> {
    let mut by_kind: Vec<(CuratedKind, Vec<Candidate<'a>>)> = vec![
        (CuratedKind::Discovery, Vec::new()),
        (CuratedKind::Sales, Vec::new()),
        (CuratedKind::Fundraising, Vec::new()),
    ];
    cands.sort_by(|a, b| b.meta.final_count.cmp(&a.meta.final_count));
    for c in cands {
        let slot = by_kind.iter_mut().find(|(k, _)| *k == c.kind).unwrap();
        slot.1.push(c);
    }
    let mut picked = Vec::new();
    let mut round = 0usize;
    while picked.len() < n {
        let mut any = false;
        for (kind, list) in by_kind.iter_mut() {
            if picked.len() >= n {
                break;
            }
            if !list.is_empty() {
                let c = list.remove(0);
                let reason = format!(
                    "reference {}@high, {} finalized utterances (diversity round {})",
                    study1::kind_str(*kind),
                    c.meta.final_count,
                    round + 1,
                );
                picked.push((c, reason));
                any = true;
            }
        }
        if !any {
            break;
        }
        round += 1;
    }
    picked
}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    client: &AnthropicClient,
    model: &str,
    sessions: &[(SessionMeta, Vec<UtteranceRow>, Option<StoredClassification>)],
    study1_evals: Option<&[SessionEval]>,
    cutoffs: &[u64],
    n_sessions: usize,
    compiled_dir: &Path,
    out_dir: &Path,
) -> Vec<Study2Session> {
    // References: reuse Study 1's full-transcript verdicts when present,
    // otherwise run the reference pass here.
    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    match study1_evals {
        Some(evals) => {
            for eval in evals {
                let Ok(full) = &eval.full.outcome else { continue };
                let LiveRoute::SwapCurated(kind) = full.live_route else {
                    continue;
                };
                let Some((meta, rows, _)) =
                    sessions.iter().find(|(m, _, _)| m.id == eval.meta.id)
                else {
                    continue;
                };
                candidates.push(Candidate {
                    meta,
                    rows,
                    kind,
                    reference: full.classification.clone(),
                    eval: Some(eval),
                });
            }
        }
        None => {
            let futs = sessions.iter().map(|(meta, rows, _)| async move {
                (meta, rows, study1::classify_rows(client, model, rows).await)
            });
            for (meta, rows, res) in futures::future::join_all(futs).await {
                match res {
                    Err(e) => eprintln!(
                        "  [study2] reference classify failed for {}: {e}",
                        &meta.id[..meta.id.len().min(8)],
                    ),
                    Ok((c, _, _)) => {
                        if let LiveRoute::SwapCurated(kind) =
                            nugget_lib::audit::classify::route_live(&c)
                        {
                            candidates.push(Candidate {
                                meta,
                                rows,
                                kind,
                                reference: c,
                                eval: None,
                            });
                        }
                    }
                }
            }
        }
    }

    let picked = pick_candidates(candidates, n_sessions);
    if picked.is_empty() {
        eprintln!("  [study2] no session has a curated-type@high reference verdict — nothing to compare");
        return Vec::new();
    }

    // One credential load for the whole run; individual sessions skip
    // (not crash) when it's unavailable and no compile cache exists.
    let creds: Result<Creds, String> = backend::load_creds().map_err(|e| format!("{e:#}"));
    if let Err(e) = &creds {
        eprintln!("  [study2] backend credentials unavailable — uncached compiles will be skipped: {e}");
    }

    let creds_ref = creds.as_ref();
    let futs = picked.into_iter().map(|(cand, pick_reason)| {
        let compiled_dir = compiled_dir.to_path_buf();
        let out_dir = out_dir.to_path_buf();
        async move {
            eval_session(
                client,
                model,
                cand,
                pick_reason,
                cutoffs,
                creds_ref,
                &compiled_dir,
                &out_dir,
            )
            .await
        }
    });
    futures::future::join_all(futs).await
}

#[allow(clippy::too_many_arguments)]
async fn eval_session(
    client: &AnthropicClient,
    model: &str,
    cand: Candidate<'_>,
    pick_reason: String,
    cutoffs: &[u64],
    creds: Result<&Creds, &String>,
    compiled_dir: &Path,
    out_dir: &Path,
) -> Study2Session {
    let meta = cand.meta.clone();
    let id8: String = meta.id.chars().take(8).collect();

    // The realistic selector input: the EARLIEST prefix whose verdict
    // already routed to this curated coach. Falls back to the reference
    // verdict (noted in the report) when no prefix swapped.
    let (selector_cutoff, selector_cls): (Option<u64>, Classification) = match cand.eval {
        Some(eval) => {
            let hit = eval.prefixes.iter().find_map(|p| match (&p.outcome, p.cutoff_s) {
                (Ok(o), Some(c)) if o.live_route == LiveRoute::SwapCurated(cand.kind) => {
                    Some((c, o.classification.clone()))
                }
                _ => None,
            });
            match hit {
                Some((c, cls)) => (Some(c), cls),
                None => (None, cand.reference.clone()),
            }
        }
        None => {
            let mut hit = None;
            for c in study1::eligible_cutoffs(cutoffs, cand.rows, meta.last_t) {
                let prefix = study1::prefix_rows(cand.rows, c);
                match study1::classify_rows(client, model, &prefix).await {
                    Ok((cls, _, _))
                        if nugget_lib::audit::classify::route_live(&cls)
                            == LiveRoute::SwapCurated(cand.kind) =>
                    {
                        hit = Some((c, cls));
                        break;
                    }
                    _ => {}
                }
            }
            match hit {
                Some((c, cls)) => (Some(c), cls),
                None => (None, cand.reference.clone()),
            }
        }
    };

    let description = build_generated_mode_description(&selector_cls);
    let desc_hash = description_hash(&description, model);

    let (compiled, compile_cached) = match compiled_for_session(
        compiled_dir,
        &meta.id,
        &desc_hash,
        creds,
        &description,
        &selector_cls.call_type_label,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            eprintln!("  [study2] {id8}: skipped — {e}");
            return Study2Session {
                meta,
                kind: cand.kind,
                pick_reason,
                selector_cutoff,
                description,
                description_hash: desc_hash,
                compile_cached: false,
                generated_label: String::new(),
                outcome: Err(e),
            };
        }
    };

    let generated_mode = custom_mode_from_compiled(compiled, &description);
    let generated_label = generated_mode.label.clone();
    // Wrap BOTH arms identically so neither gets founder/session context
    // the other lacks.
    let curated_prompt = compose_system_prompt(&curated_base_prompt(cand.kind), None, None);
    let generated_prompt = compose_system_prompt(
        &prompts::custom::coach_system_prompt(&generated_mode),
        None,
        None,
    );

    eprintln!(
        "  [study2] {id8} \"{}\" — {} arm vs generated \"{}\" (selector input: {})",
        meta.title,
        study1::kind_str(cand.kind),
        generated_label,
        match selector_cutoff {
            Some(c) => format!("{c}s prefix"),
            None => "reference verdict (no prefix swapped)".to_string(),
        },
    );

    let utts = to_utterances(cand.rows);
    // Each arm replays with ITS mode's pre-check policy, mirroring what
    // spawn_coach_layer would build live.
    let curated_precheck = nugget_lib::coach::suppress::PrecheckCfg::for_mode(
        study1::kind_str(cand.kind),
        None,
    );
    let generated_precheck = nugget_lib::coach::suppress::PrecheckCfg::for_mode(
        &format!("custom:{}", generated_mode.id),
        Some(&generated_mode),
    );
    let (curated, generated) = tokio::join!(
        run_arm(client, model, &curated_prompt, &curated_precheck, utts.clone()),
        run_arm(client, model, &generated_prompt, &generated_precheck, utts),
    );

    for (arm_name, arm) in [("curated", &curated), ("generated", &generated)] {
        let path = out_dir.join(format!("study2_{id8}_{arm_name}.csv"));
        if let Err(e) = crate::report::write_nudges_csv(&path, &arm.nudges) {
            eprintln!("  [study2] {id8}: failed to write {}: {e:#}", path.display());
        }
    }

    Study2Session {
        meta,
        kind: cand.kind,
        pick_reason,
        selector_cutoff,
        description,
        description_hash: desc_hash,
        compile_cached,
        generated_label,
        outcome: Ok(ArmPair { curated, generated }),
    }
}
