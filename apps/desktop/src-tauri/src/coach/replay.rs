use std::future::Future;

use crate::coach::coach_loop::{
    self, anchor_utterance, Nudge, TranscriptBuffer, COACH_TICK, DEBOUNCE_SECS,
};
use crate::coach::suppress::{OfferOutcome, PrecheckCfg, ProbeHold, ProbeTickOutcome};
use crate::transcribe::{SpeakerId, Utterance};

/// One coach tick the driver wants the caller to evaluate. Mirrors the
/// per-tick payload the live loop hands to `call_anthropic`: the rolling
/// Context/New split prompt plus the New-section utterances (for evidence
/// anchoring) and the fallback anchor.
///
/// `pub` (not `pub(crate)`) for the nugget-eval harness bin.
pub struct ReplayTick {
    pub user_prompt: String,
    pub new_utterances: Vec<Utterance>,
    pub fallback_anchor: f64,
    /// Synthetic call-clock time (seconds from call start) at which this
    /// tick fired. Stands in for the live loop's wall-clock `Instant`.
    /// Read by the windowing tests to assert tick cadence; the production
    /// closure doesn't need it (the driver applies debounce internally).
    pub tick_t: f64,
}

/// Where replayed nudges were suppressed, mirroring the live loop's drop
/// counters — per-session attribution for Study 4's before/after diffs
/// (a volume change with no drop attribution is undiagnosable).
/// `pub` for the nugget-eval harness bin.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReplayDrops {
    pub hygiene: u32,
    pub dwell: u32,
    pub answer_grace: u32,
    pub debounce: u32,
    pub probe_dropped: u32,
    pub secured: u32,
    pub phase_mask: u32,
}

/// A nudge the live debounce would have suppressed because the same
/// normalized rule (or near-verbatim same advice) fired within
/// `DEBOUNCE_SECS`.
struct RecentNudge {
    rule: String,
    text: String,
    tick_t: f64,
}

/// Drive the live windowing over a finished call's utterances on a
/// synthetic clock, invoking `run_tick` for each tick that would have
/// produced a coach call live.
///
/// Fidelity to the live loop: the live coach wakes every `COACH_TICK`
/// (12s wall-clock) and acts only when finalized utterances arrived since
/// the last tick (`has_new_content`). Deepgram finalizes an utterance at
/// roughly its `t_end`, so the live loop first sees an utterance on the
/// first tick boundary at/after its `t_end`. We reproduce that exactly by
/// stepping a synthetic clock in `COACH_TICK` increments from 0 to the
/// last `t_end`, and at each step pushing every not-yet-pushed finalized
/// utterance whose `t_end <= synthetic_now`. The buffer's own
/// `build_coach_prompt` then applies the identical 90s rolling window and
/// Context/New split. `mark_coached` advances the cursor the same way.
///
/// `run_tick` returns the model's optional `Nudge`; the driver applies the
/// same per-rule debounce (`DEBOUNCE_SECS`) and evidence anchoring the live
/// loop does, against the synthetic clock rather than wall time. Sequential
/// by design — replay isn't latency-sensitive and sequential avoids proxy
/// rate limits.
/// `pub` (not `pub(crate)`) for the nugget-eval harness bin.
pub async fn drive_replay<F, Fut>(
    utterances: Vec<Utterance>,
    precheck: &PrecheckCfg,
    run_tick: F,
) -> Vec<Nudge>
where
    F: FnMut(ReplayTick) -> Fut,
    Fut: Future<Output = Option<Nudge>>,
{
    drive_replay_counted(utterances, precheck, run_tick).await.0
}

/// `drive_replay` plus per-run drop attribution.
pub async fn drive_replay_counted<F, Fut>(
    utterances: Vec<Utterance>,
    precheck: &PrecheckCfg,
    mut run_tick: F,
) -> (Vec<Nudge>, ReplayDrops)
where
    F: FnMut(ReplayTick) -> Fut,
    Fut: Future<Output = Option<Nudge>>,
{
    let mut drops = ReplayDrops::default();
    let mut finals: Vec<Utterance> = utterances.into_iter().filter(|u| u.is_final).collect();
    finals.sort_by(|a, b| {
        a.t_end
            .partial_cmp(&b.t_end)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut out: Vec<Nudge> = Vec::new();
    if finals.is_empty() {
        return (out, drops);
    }

    let last_t = finals.last().map(|u| u.t_end).unwrap_or(0.0);
    let tick_step = COACH_TICK.as_secs_f64();

    let mut buffer = TranscriptBuffer::new();
    let mut next_idx = 0usize;
    let mut recent: Vec<RecentNudge> = Vec::new();
    let mut probe_hold = ProbeHold::default();
    let mut phase_commit_fired = false;

    let mut tick_t = tick_step;
    while tick_t <= last_t + tick_step {
        while next_idx < finals.len() && finals[next_idx].t_end <= tick_t {
            buffer.push(finals[next_idx].clone());
            next_idx += 1;
        }

        // Probe-hold maturation runs on EVERY tick (like the live loop) —
        // a settled thread is precisely the no-new-content case.
        let recency = buffer.question_recency();
        let det_signals = buffer.det_signals();
        if matches!(det_signals.phase(), crate::coach::phase::CallPhase::Normal) {
            phase_commit_fired = false;
        }
        match probe_hold.tick(&recency) {
            ProbeTickOutcome::Emit(nudge) => out.push(nudge),
            ProbeTickOutcome::None => {}
        }

        if !buffer.has_new_content() {
            tick_t += tick_step;
            continue;
        }

        recent.retain(|n| tick_t - n.tick_t < DEBOUNCE_SECS);

        let split = buffer.build_coach_prompt();
        buffer.mark_coached();

        if split.user_prompt.is_empty() {
            tick_t += tick_step;
            continue;
        }

        let tick = ReplayTick {
            user_prompt: split.user_prompt,
            new_utterances: split.new_utterances,
            fallback_anchor: split.anchor_t_end,
            tick_t,
        };
        let new_utterances = tick.new_utterances.clone();
        let window_utterances = split.window_utterances;
        let fallback_anchor = tick.fallback_anchor;

        if let Some(mut nudge) = run_tick(tick).await {
            // Mirror the live loop exactly: normalize the rule id, apply
            // the dwell backstop and answer-grace pre-checks, debounce on
            // same-rule OR near-verbatim same advice, then run the
            // probe-hold.
            nudge.rule = crate::coach::suppress::normalize_rule(&nudge.rule);
            precheck.typing.apply(&mut nudge);
            if precheck.typing.shape_enforced {
                match crate::coach::suppress::teleprompter_shape(&nudge.text, 18) {
                    Ok(clean) => nudge.text = clean,
                    Err(_) => {
                        drops.hygiene += 1;
                        tick_t += tick_step;
                        continue;
                    }
                }
            }
            let anchor_u = anchor_utterance(&nudge.evidence_quote, &new_utterances)
                .or_else(|| anchor_utterance(&nudge.evidence_quote, &window_utterances));
            let anchored_on_counterpart =
                anchor_u.is_some_and(|u| u.speaker == SpeakerId::Prospect);
            let quote_matched = anchor_u.is_some();
            nudge.t_anchor = anchor_u.map(|u| u.t_end).unwrap_or(fallback_anchor);

            if crate::coach::suppress::hygiene_rejection(
                &nudge.rule,
                &nudge.text,
                &nudge.evidence_quote,
                quote_matched,
            )
            .is_some()
            {
                drops.hygiene += 1;
                tick_t += tick_step;
                continue;
            }
            if !crate::coach::general::dwell_backstop_ok(&nudge.rule, &recency) {
                drops.dwell += 1;
                tick_t += tick_step;
                continue;
            }
            if precheck.answer_grace_blocked(&nudge, &recency) {
                drops.answer_grace += 1;
                tick_t += tick_step;
                continue;
            }
            match precheck.state_mask(&nudge, &det_signals) {
                crate::coach::suppress::StateMaskVerdict::Pass => {}
                crate::coach::suppress::StateMaskVerdict::DropSecured => {
                    drops.secured += 1;
                    tick_t += tick_step;
                    continue;
                }
                crate::coach::suppress::StateMaskVerdict::DropPhase => {
                    drops.phase_mask += 1;
                    tick_t += tick_step;
                    continue;
                }
            }
            let commit_in_phase = precheck.commit_rules.contains(&nudge.rule)
                && !matches!(
                    det_signals.phase(),
                    crate::coach::phase::CallPhase::Normal
                );
            if commit_in_phase && phase_commit_fired {
                drops.phase_mask += 1;
                tick_t += tick_step;
                continue;
            }

            let dominated = recent.iter().any(|n| {
                n.rule == nudge.rule
                    || crate::coach::suppress::text_similarity(&n.text, &nudge.text)
                        >= crate::coach::suppress::CONTENT_SIM_THRESHOLD
            });
            if dominated {
                drops.debounce += 1;
            }
            if !dominated {
                recent.push(RecentNudge {
                    rule: nudge.rule.clone(),
                    text: nudge.text.clone(),
                    tick_t,
                });
                if let OfferOutcome::Fire(nudge) =
                    probe_hold.offer(nudge, anchored_on_counterpart, precheck, &recency)
                {
                    if commit_in_phase {
                        phase_commit_fired = true;
                    }
                    out.push(nudge);
                }
            }
        }

        tick_t += tick_step;
    }

    (out, drops)
}

/// Resolve a session-mode wire string to the composed coach system prompt,
/// reusing the same selection + composition path the live loop uses.
/// `founder_context` is the founder profile from settings. No
/// `live_context_summary` is reconstructed for replay (pass-through None) —
/// the per-session prospect summary is a live-only artifact and rebuilding
/// it isn't worth the extra LLM call for an experimental validation cut.
pub(crate) fn resolve_coach_system_prompt(
    app: &tauri::AppHandle,
    mode: &str,
    founder_context: Option<&str>,
) -> Result<String, String> {
    use crate::coach::{BuiltinMode, SessionMode};

    let parsed = SessionMode::from_wire(mode);
    let base = match &parsed {
        SessionMode::Builtin(BuiltinMode::Discovery) => coach_loop::SYSTEM_PROMPT.to_string(),
        SessionMode::Builtin(BuiltinMode::Sales) => {
            crate::coach::prompts::sales::coach_system_prompt()
        }
        SessionMode::Builtin(BuiltinMode::Fundraising) => {
            crate::coach::prompts::fundraising::coach_system_prompt()
        }
        SessionMode::Builtin(BuiltinMode::General) => {
            crate::coach::prompts::general::coach_system_prompt()
        }
        SessionMode::Custom(id) => {
            let cm = crate::commands::load_custom_mode_sync(app, id)
                .ok_or_else(|| format!("custom mode '{id}' not found"))?;
            crate::coach::prompts::custom::coach_system_prompt(&cm)
        }
    };

    Ok(crate::coach::compose_system_prompt(
        &base,
        founder_context,
        None,
        None,
        // Replay re-runs a coach over a stored transcript; it mirrors the
        // live coach, and General is never replayed through this path.
        true,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcribe::SpeakerId;

    fn u(t_start: f64, t_end: f64, speaker: SpeakerId, text: &str) -> Utterance {
        Utterance {
            speaker,
            text: text.into(),
            t_start,
            t_end,
            is_final: true,
            remote_label: None,
        }
    }

    fn dummy_nudge(rule: &str, quote: &str) -> Nudge {
        Nudge {
            emoji: "🎯".into(),
            label: "Test".into(),
            // Text derived from the rule: distinct rules carry distinct
            // advice, so the cross-rule same-advice dedup doesn't collapse
            // them in tests that exercise rule-level behavior.
            text: format!("do the {rule} thing"),
            severity: "critical".into(),
            rule: rule.into(),
            evidence_quote: quote.into(),
            t_anchor: 0.0,
            nudge_type: None,
        }
    }

    #[tokio::test]
    async fn empty_transcript_yields_no_ticks() {
        let mut ticks = 0usize;
        let nudges = drive_replay(vec![], &PrecheckCfg::default(), |_t| {
            ticks += 1;
            async { None }
        })
        .await;
        assert_eq!(ticks, 0);
        assert!(nudges.is_empty());
    }

    #[tokio::test]
    async fn skips_ticks_with_no_new_content() {
        // Two utterances close together (within the first 12s tick), then a
        // long silence. The live loop only calls the coach when new content
        // arrived, so the silent ticks must be skipped.
        let utts = vec![
            u(0.0, 3.0, SpeakerId::Prospect, "we use a spreadsheet today"),
            u(3.0, 6.0, SpeakerId::Founder, "tell me about last time"),
        ];
        let mut tick_times: Vec<f64> = Vec::new();
        let _ = drive_replay(utts, &PrecheckCfg::default(), |t| {
            tick_times.push(t.tick_t);
            async { None }
        })
        .await;
        // Exactly one tick fires (the first boundary that has both
        // utterances). No further ticks because nothing new arrives.
        assert_eq!(tick_times.len(), 1, "ticks: {tick_times:?}");
        assert_eq!(tick_times[0], COACH_TICK.as_secs_f64());
    }

    #[tokio::test]
    async fn tick_cadence_follows_utterance_arrival() {
        // Utterances spread across the call: one in tick 1's window, one
        // arriving ~30s later, one ~90s later. Each should produce its own
        // tick on the first 12s boundary at/after its t_end.
        let utts = vec![
            u(0.0, 4.0, SpeakerId::Prospect, "alpha line here"),
            u(30.0, 34.0, SpeakerId::Founder, "beta line here"),
            u(90.0, 94.0, SpeakerId::Prospect, "gamma line here"),
        ];
        let mut tick_times: Vec<f64> = Vec::new();
        let _ = drive_replay(utts, &PrecheckCfg::default(), |t| {
            tick_times.push(t.tick_t);
            async { None }
        })
        .await;
        // First boundary >= 4.0 is 12.0; >= 34.0 is 36.0; >= 94.0 is 96.0.
        assert_eq!(tick_times, vec![12.0, 36.0, 96.0]);
    }

    #[tokio::test]
    async fn new_section_only_contains_unseen_utterances() {
        let utts = vec![
            u(0.0, 4.0, SpeakerId::Prospect, "alpha line here"),
            u(30.0, 34.0, SpeakerId::Founder, "beta line here"),
        ];
        let mut seen_new: Vec<Vec<String>> = Vec::new();
        let _ = drive_replay(utts, &PrecheckCfg::default(), |t| {
            seen_new.push(t.new_utterances.iter().map(|u| u.text.clone()).collect());
            async { None }
        })
        .await;
        assert_eq!(seen_new.len(), 2);
        assert_eq!(seen_new[0], vec!["alpha line here".to_string()]);
        // Second tick: alpha is now Context (already coached), only beta is New.
        assert_eq!(seen_new[1], vec!["beta line here".to_string()]);
    }

    #[tokio::test]
    async fn debounce_suppresses_same_rule_within_window() {
        // Two ticks ~30s apart both return the same rule — the second must
        // be suppressed (within DEBOUNCE_SECS), matching the live loop.
        let utts = vec![
            u(0.0, 4.0, SpeakerId::Founder, "we built a platform"),
            u(30.0, 34.0, SpeakerId::Founder, "we built a platform again"),
        ];
        let nudges = drive_replay(utts, &PrecheckCfg::default(), |t| {
            let quote = t
                .new_utterances
                .first()
                .map(|u| u.text.clone())
                .unwrap_or_default();
            async move { Some(dummy_nudge("pitching", &quote)) }
        })
        .await;
        assert_eq!(
            nudges.len(),
            1,
            "same-rule nudge within debounce should collapse to one"
        );
        assert_eq!(nudges[0].rule, "pitching");
    }

    #[tokio::test]
    async fn distinct_rules_both_fire() {
        let utts = vec![
            u(0.0, 4.0, SpeakerId::Founder, "we built a platform"),
            u(30.0, 34.0, SpeakerId::Founder, "dont you think thats great"),
        ];
        let nudges = drive_replay(utts, &PrecheckCfg::default(), |t| {
            let txt = t
                .new_utterances
                .first()
                .map(|u| u.text.clone())
                .unwrap_or_default();
            async move {
                let rule = if txt.contains("platform") {
                    "pitching"
                } else {
                    "leading"
                };
                Some(dummy_nudge(rule, &txt))
            }
        })
        .await;
        assert_eq!(nudges.len(), 2);
        assert_eq!(nudges[0].rule, "pitching");
        assert_eq!(nudges[1].rule, "leading");
    }

    #[tokio::test]
    async fn anchors_nudge_to_evidence_quote() {
        let utts = vec![u(0.0, 4.0, SpeakerId::Founder, "we built a platform")];
        let nudges = drive_replay(utts, &PrecheckCfg::default(), |_t| async {
            Some(dummy_nudge("pitching", "we built a platform"))
        })
        .await;
        assert_eq!(nudges.len(), 1);
        assert_eq!(nudges[0].t_anchor, 4.0);
    }

    #[tokio::test]
    async fn unmatched_quote_is_rejected_but_empty_quote_falls_back() {
        // Evidence hygiene (item 8): a non-empty quote that matches no
        // NEW-section line is fabricated or cites Context — dropped. An
        // EMPTY quote (state-dependent rules cite absence) still passes
        // and takes the fallback anchor.
        let utts = vec![u(0.0, 4.0, SpeakerId::Founder, "we built a platform")];
        let nudges = drive_replay(utts.clone(), &PrecheckCfg::default(), |_t| async {
            Some(dummy_nudge("pitching", "a quote that does not appear"))
        })
        .await;
        assert!(nudges.is_empty(), "unverifiable evidence must be rejected");

        let nudges = drive_replay(utts, &PrecheckCfg::default(), |_t| async {
            Some(dummy_nudge("pitching", ""))
        })
        .await;
        assert_eq!(nudges.len(), 1);
        assert_eq!(nudges[0].t_anchor, 4.0);
    }

    #[tokio::test]
    async fn same_rule_refires_after_debounce_window() {
        // Two hits of the same rule >90s apart should both fire.
        let utts = vec![
            u(0.0, 4.0, SpeakerId::Founder, "we built a platform"),
            u(
                120.0,
                124.0,
                SpeakerId::Founder,
                "we built a platform once more",
            ),
        ];
        let nudges = drive_replay(utts, &PrecheckCfg::default(), |t| {
            let quote = t
                .new_utterances
                .first()
                .map(|u| u.text.clone())
                .unwrap_or_default();
            async move { Some(dummy_nudge("pitching", &quote)) }
        })
        .await;
        assert_eq!(
            nudges.len(),
            2,
            "rule outside debounce window should re-fire"
        );
    }
}
