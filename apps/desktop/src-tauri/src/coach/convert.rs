//! Wind-down commitment converter (Phase 2 Track D, strategy §8.4) —
//! the "save my session" productization.
//!
//! The single most valuable nudge Nugget ever produced (T&R: "book a
//! 15-min debrief after tomorrow's call") was a semi-deterministic
//! accident: wind-down + a soft commitment on the table + one crisp
//! voicable ask. This module makes that the design: deterministic Rust
//! detectors (the Track C wind-down phase + soft-commit lexicon) ARM a
//! single LLM phrasing call that produces the conversion sentence with
//! the specifics filled in from context. The armer is a pure state
//! machine (`ConvertArm`) so the one-per-call / re-fire rules are unit-
//! testable; the async runner is a thin shell (tick → arm → gate peek →
//! phrase → emit on the shared nudge channel, so gating, persistence
//! and telemetry apply unchanged).
//!
//! Fire policy (approved 2026-07-22): hard cap 2 per session. Fire 1 on
//! the first soft-commit or wind-down arm. Fire 2 only as (a) the
//! wind-down "last call" after an ignored mid-call ask ≥120s earlier,
//! or (b) a NEW soft commitment after a booking was secured post-fire
//! (§8.4's re-arm). Already-secured always disarms — the ask would be
//! the "7 booking cards after the debrief was locked" class. Mode
//! scope: discovery/sales/fundraising + custom modes with a
//! CommercialAction rule; never General (observation-only invariant).
//! Fired count deliberately resets on resume (documented trade-off:
//! cross-resume persistence isn't worth new session-state plumbing).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::{mpsc, Mutex};

use crate::backend;
use crate::coach::coach_loop::{Nudge, NudgeMsg, TranscriptBuffer};
use crate::coach::gate::{SurfaceGate, SurfaceTier};
use crate::coach::phase::DetSignals;
use crate::transcribe::SpeakerId;

pub const CONVERT_RULE_ID: &str = "CONVERT-01";
const CONVERT_TICK: Duration = Duration::from_secs(5);
/// Hard cap on converter fires per session (approved D2).
const MAX_FIRES: u32 = 2;
/// A mid-call soft-commit arm evaporates unconsumed after this long —
/// the moment the ask exists to capture is gone.
const SOFT_ARM_TTL_SECS: f64 = 90.0;
/// The wind-down "last call" re-fire needs this much distance from the
/// mid-call fire (never ask twice in the same breath).
const REFIRE_MIN_GAP_SECS: f64 = 120.0;
/// Phrasing-call failures tolerated per arm before it's consumed
/// uncounted — without this cap a latched WindDown arm during a backend
/// outage would retry the API every tick for the whole closing.
const MAX_PHRASE_FAILURES: u32 = 3;
/// Transcript context handed to the phrasing call.
const CONTEXT_LOOKBACK_SECS: f64 = 120.0;
const MAX_TOKENS: u32 = 200;

/// ≤2 calls per session, so prompt caching is immaterial here (unlike
/// the live surfaces); cache_control is still set because it costs
/// nothing and keeps the request shape uniform.
const SYSTEM_PROMPT: &str = "\
You are the commitment-conversion assist inside a live-call coach. A soft commitment (\"we'll circle back\", \"let's find time\") or a call wind-down was just detected, and NO concrete next step is booked yet. Produce the ONE piece of advice the user should act on RIGHT NOW to convert this moment into a concrete, dated next step.

Rules:
- Output STRICT JSON: {\"text\": \"...\", \"quote\": \"...\"} or null. No prose, no markdown fences.
- \"text\" is tight directive advice to the user, not a script: start with a verb, at most 10 words, containing one concrete specific (a day, a time span, a named artifact or attendee) drawn from THIS conversation. Examples: \"Ask for 15 minutes Thursday\" / \"Ask them to circle back Friday with team feedback\" / \"Get the pilot data date locked now\". Never first person (\"Can we book...\"), never filler or preamble (\"Perfect—\", \"Before you go—\") — every word costs glance time.
- \"quote\" is the verbatim transcript line carrying the soft commitment or closing move (used for anchoring).
- Never invent facts absent from the transcript. If the counterpart named a day, person or artifact, USE it; otherwise propose a minimal concrete default (\"Ask for 15 minutes this week\").
- Return null if a concrete next step is already agreed, or the counterpart explicitly declined to commit.";

/// Why the converter is firing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArmReason {
    SoftCommit,
    WindDown,
}

/// The pure arming state machine. Transcript-time only, so replay/live
/// behave identically and resume's preloaded transcript can't fire it
/// (origin discipline mirrors the timer observer's).
#[derive(Debug, Default)]
pub(crate) struct ConvertArm {
    origin_t: Option<f64>,
    last_soft_seen: Option<f64>,
    prev_winddown: bool,
    fires: u32,
    last_fire_t: Option<f64>,
    last_fire_was_winddown: bool,
    armed: Option<(ArmReason, f64)>,
    /// A soft commitment that landed WHILE a wind-down arm held the slot:
    /// if that arm expires unconsumed (phase flap, closed gate), the soft
    /// moment must still get its chance inside its own TTL — otherwise a
    /// flap eats exactly the moment this module exists to capture.
    pending_soft: Option<f64>,
}

impl ConvertArm {
    /// Advance one tick. `Some(reason)` = a phrasing call should fire
    /// NOW. The caller still peeks the gate and the API can fail — the
    /// arm stays latched until `fired()` (or it expires), so a closed
    /// gate or a transient error just retries next tick.
    pub(crate) fn on_tick(&mut self, signals: &DetSignals, latest_t: f64) -> Option<ArmReason> {
        if latest_t <= 0.0 {
            return None;
        }
        let origin = *self.origin_t.get_or_insert(latest_t);

        // Edge detection, on this armer's watch only (t > origin).
        let soft_event = signals
            .last_soft_t
            .is_some_and(|t| t > origin && self.last_soft_seen.is_none_or(|s| t > s));
        if let Some(t) = signals.last_soft_t {
            if t > origin {
                self.last_soft_seen = Some(self.last_soft_seen.map_or(t, |s| s.max(t)));
            }
        }
        let wind_now = signals.phase_is_winddown;
        let wind_entry = wind_now && !self.prev_winddown && latest_t > origin;
        self.prev_winddown = wind_now;

        // Wind-down outranks a live soft arm — the closing IS the moment.
        if wind_entry {
            self.armed = Some((ArmReason::WindDown, latest_t));
        } else if soft_event {
            if self.armed.is_none() {
                self.armed = Some((ArmReason::SoftCommit, latest_t));
            } else {
                // Slot occupied (wind-down arm): park the soft moment so
                // an unconsumed wind arm expiring doesn't swallow it.
                self.pending_soft = Some(latest_t);
            }
        }

        // Stale arms expire: a soft arm after its TTL, a wind arm when
        // the phase lapsed unconsumed — promoting any parked soft moment
        // still inside its own TTL.
        if let Some((reason, at)) = self.armed {
            let stale = match reason {
                ArmReason::SoftCommit => latest_t - at > SOFT_ARM_TTL_SECS,
                ArmReason::WindDown => !wind_now,
            };
            if stale {
                self.armed = self
                    .pending_soft
                    .take()
                    .filter(|&t| latest_t - t <= SOFT_ARM_TTL_SECS)
                    .map(|t| (ArmReason::SoftCommit, t));
            }
        }

        let (reason, _) = self.armed?;

        // A concrete next step already on the books disarms outright.
        if signals.commit_already_secured(latest_t) {
            self.armed = None;
            return None;
        }
        if self.fires >= MAX_FIRES {
            self.armed = None;
            return None;
        }
        if self.fires >= 1 {
            let last_fire_t = self.last_fire_t.unwrap_or(0.0);
            let winddown_last_call = reason == ArmReason::WindDown
                && !self.last_fire_was_winddown
                && latest_t - last_fire_t >= REFIRE_MIN_GAP_SECS;
            let rearm_after_secured = reason == ArmReason::SoftCommit
                && signals.secured_t.is_some_and(|b| b > last_fire_t);
            if !(winddown_last_call || rearm_after_secured) {
                // Stay armed — the gap condition can mature on a later tick.
                return None;
            }
        }
        Some(reason)
    }

    /// The caller emitted a conversion ask (or the model returned null —
    /// either way this arm is consumed, along with any parked soft
    /// moment: it belongs to the same closing the ask just covered).
    pub(crate) fn consumed(&mut self, latest_t: f64, counted: bool) {
        if let Some((reason, _)) = self.armed.take() {
            if counted {
                self.last_fire_was_winddown = reason == ArmReason::WindDown;
            }
        }
        self.pending_soft = None;
        if counted {
            self.fires += 1;
            self.last_fire_t = Some(latest_t);
        }
    }
}

pub async fn run_converter(
    install_id: String,
    model: String,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    nudge_tx: mpsc::UnboundedSender<NudgeMsg>,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    surface_gate: Arc<std::sync::Mutex<SurfaceGate>>,
) {
    let client = reqwest::Client::new();
    let mut arm = ConvertArm::default();
    let mut phrase_failures: u32 = 0;

    loop {
        tokio::select! {
            _ = tokio::time::sleep(CONVERT_TICK) => {}
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::debug!("converter cancelled");
                    return;
                }
            }
        }

        let (signals, snap) = {
            let buf = buffer.lock().await;
            (
                buf.det_signals(),
                buf.snapshot_for_general(CONTEXT_LOOKBACK_SECS),
            )
        };
        let latest_t = snap.latest_t_end;
        let Some(reason) = arm.on_tick(&signals, latest_t) else {
            continue;
        };
        // Deliberately NO demo deferral here: a soft commitment mid-demo
        // is still momentum-critical (the card mask admits conversion
        // during Demo for the same reason), and a deferral would outlive
        // the 90s soft-arm TTL under a 240s demo window — a silent drop
        // dressed as a delay. The one observed mid-demo context miss
        // (Pass-2.2) is addressed at the phase lexicon instead.
        // Same peek discipline as the timer observer: don't spend an API
        // call into a closed gate — the arm stays latched and retries.
        let gate_open = surface_gate
            .lock()
            .expect("surface gate mutex poisoned")
            .would_admit_commit(SurfaceTier::CriticalNudge, std::time::Instant::now());
        if !gate_open {
            continue;
        }

        let mut context = String::from("## Last two minutes of the call\n");
        for u in &snap.recent {
            let label = match u.speaker {
                SpeakerId::Founder => "YOU",
                SpeakerId::Prospect => "THEM",
                SpeakerId::Unknown => "UNKNOWN",
            };
            context.push_str(&format!("[{:.0}s] {}: {}\n", u.t_end, label, u.text));
        }
        context.push_str(&format!(
            "\n## Situation\nTrigger: {}. No concrete next step is booked yet.\n",
            match reason {
                ArmReason::SoftCommit => "the counterpart just made a SOFT commitment",
                ArmReason::WindDown => "the call is winding down",
            }
        ));

        match phrase_conversion(&client, &install_id, &model, &context).await {
            Ok(Some((text, quote))) => {
                phrase_failures = 0;
                // Strip filler hats ("Perfect—…" shipped live in the
                // 2026-07-23 dogfood); a shape REJECT keeps the original
                // body — dropping the call's one conversion ask over
                // wordiness would be worse than a wordy ask.
                let text = crate::coach::suppress::teleprompter_shape(&text, 14)
                    .unwrap_or(text);
                // The moment may already be taken — the LLM coach's own
                // commit rule races this fire on the SAME soft-commit
                // line, and the forwarder's SameAnchor drop is invisible
                // to the would_admit peek. A collided ask is consumed
                // UNCOUNTED: the founder already has an item on the
                // moment, and the fire budget must survive for the
                // closing (a counted invisible fire would no-op the
                // whole feature for the call).
                let collided = surface_gate
                    .lock()
                    .expect("surface gate mutex poisoned")
                    .would_collide(&text, latest_t, &quote, std::time::Instant::now());
                if collided {
                    tracing::info!(
                        rule = CONVERT_RULE_ID,
                        %text,
                        "converter: moment already has an item — arm consumed uncounted"
                    );
                    arm.consumed(latest_t, false);
                    continue;
                }
                tracing::info!(rule = CONVERT_RULE_ID, %text, "commitment converter fire");
                let nudge = Nudge {
                    emoji: crate::coach::nudge_type::NudgeType::LockItIn.emoji().to_string(),
                    label: crate::coach::nudge_type::NudgeType::LockItIn.label().to_string(),
                    text,
                    severity: "critical".to_string(),
                    rule: CONVERT_RULE_ID.to_string(),
                    evidence_quote: quote,
                    t_anchor: latest_t,
                    nudge_type: Some("commit".to_string()),
                };
                arm.consumed(latest_t, true);
                if nudge_tx.send(NudgeMsg::Live(nudge)).is_err() {
                    return;
                }
            }
            Ok(None) => {
                // The model judged the moment unconvertible (already
                // agreed / declined). Consume the arm WITHOUT counting a
                // fire, so a later real moment still gets its ask.
                phrase_failures = 0;
                tracing::info!("converter: model returned null — arm consumed uncounted");
                arm.consumed(latest_t, false);
            }
            Err(e) => {
                phrase_failures += 1;
                if phrase_failures >= MAX_PHRASE_FAILURES {
                    tracing::warn!(
                        "converter phrasing failed {phrase_failures}x — arm consumed uncounted: {e}"
                    );
                    phrase_failures = 0;
                    arm.consumed(latest_t, false);
                } else {
                    tracing::warn!("converter phrasing call failed (will retry): {e}");
                }
            }
        }
    }
}

async fn phrase_conversion(
    client: &reqwest::Client,
    install_id: &str,
    model: &str,
    user_prompt: &str,
) -> Result<Option<(String, String)>> {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "system": [
            {
                "type": "text",
                "text": SYSTEM_PROMPT,
                "cache_control": { "type": "ephemeral" }
            }
        ],
        "messages": [
            { "role": "user", "content": user_prompt }
        ]
    });

    let resp = backend::proxy_post(client, "anthropic", install_id)?
        .json(&body)
        .send()
        .await
        .context("anthropic request failed")?;
    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("anthropic API error {status}: {text}");
    }
    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse anthropic response")?;
    let content_text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("null");
    let trimmed = content_text.trim();
    let cleaned = trimmed
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let value: serde_json::Value = match serde_json::from_str(cleaned) {
        Ok(v) => v,
        Err(_) => {
            tracing::warn!(raw = trimmed, "converter: unparseable phrasing output");
            return Ok(None);
        }
    };
    if value.is_null() {
        return Ok(None);
    }
    let text = value
        .get("text")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Ok(None);
    }
    let quote = value
        .get("quote")
        .and_then(|q| q.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    Ok(Some((text, quote)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signals(
        winddown: bool,
        last_soft_t: Option<f64>,
        secured_t: Option<f64>,
        soft_after_secured: bool,
    ) -> DetSignals {
        DetSignals {
            phase_is_demo: false,
            phase_is_winddown: winddown,
            secured_t,
            soft_commit_after_secured: soft_after_secured,
            last_soft_t,
        }
    }

    #[test]
    fn soft_commit_arms_and_fires_once() {
        let mut arm = ConvertArm::default();
        // Origin tick — nothing armed.
        assert_eq!(arm.on_tick(&signals(false, None, None, false), 10.0), None);
        // A soft commitment lands.
        let s = signals(false, Some(100.0), None, false);
        assert_eq!(arm.on_tick(&s, 102.0), Some(ArmReason::SoftCommit));
        arm.consumed(102.0, true);
        // The same cue does not re-arm; a SECOND soft commitment without a
        // secured booking in between does not earn a second mid-call ask.
        assert_eq!(arm.on_tick(&s, 110.0), None);
        let s2 = signals(false, Some(200.0), None, false);
        assert_eq!(arm.on_tick(&s2, 202.0), None);
    }

    #[test]
    fn winddown_last_call_refire_after_ignored_midcall_ask() {
        let mut arm = ConvertArm::default();
        arm.on_tick(&signals(false, None, None, false), 10.0);
        let s = signals(false, Some(100.0), None, false);
        assert_eq!(arm.on_tick(&s, 102.0), Some(ArmReason::SoftCommit));
        arm.consumed(102.0, true);
        // Wind-down entry 60s later: inside the re-fire gap — stays quiet
        // (armed, maturing) — then past the gap it fires the last call.
        let w = signals(true, Some(100.0), None, false);
        assert_eq!(arm.on_tick(&w, 162.0), None);
        assert_eq!(arm.on_tick(&w, 232.0), Some(ArmReason::WindDown));
        arm.consumed(232.0, true);
        // Cap 2: a fresh wind-down cannot produce a third ask.
        let n = signals(false, Some(100.0), None, false);
        arm.on_tick(&n, 300.0);
        let w2 = signals(true, Some(100.0), None, false);
        assert_eq!(arm.on_tick(&w2, 400.0), None);
    }

    #[test]
    fn secured_disarms_and_new_soft_commit_rearms() {
        let mut arm = ConvertArm::default();
        arm.on_tick(&signals(false, None, None, false), 10.0);
        // Fire 1 on a soft commitment.
        assert_eq!(
            arm.on_tick(&signals(false, Some(100.0), None, false), 102.0),
            Some(ArmReason::SoftCommit)
        );
        arm.consumed(102.0, true);
        // A booking gets secured; wind-down entry now stays silent (the
        // ask is redundant — the "7 booking cards" class).
        let secured = signals(true, Some(100.0), Some(150.0), false);
        assert_eq!(arm.on_tick(&secured, 160.0), None);
        // §8.4 re-arm: a NEW soft commitment after the booking fires the
        // second (and last) ask.
        let rearmed = signals(false, Some(300.0), Some(150.0), true);
        assert_eq!(arm.on_tick(&rearmed, 302.0), Some(ArmReason::SoftCommit));
        arm.consumed(302.0, true);
    }

    #[test]
    fn preloaded_transcript_never_fires_and_soft_arms_expire() {
        let mut arm = ConvertArm::default();
        // Resume: the buffer already holds a soft commitment at t=100 when
        // the armer comes alive at t=500 — pre-origin, never an event.
        let s = signals(false, Some(100.0), None, false);
        assert_eq!(arm.on_tick(&s, 500.0), None);
        assert_eq!(arm.on_tick(&s, 505.0), None);

        // A soft arm the gate kept closed for its whole TTL evaporates.
        let mut arm = ConvertArm::default();
        arm.on_tick(&signals(false, None, None, false), 10.0);
        let s = signals(false, Some(100.0), None, false);
        assert_eq!(arm.on_tick(&s, 102.0), Some(ArmReason::SoftCommit));
        // Not consumed (gate closed) — still eligible inside the TTL...
        assert_eq!(arm.on_tick(&s, 150.0), Some(ArmReason::SoftCommit));
        // ...gone after it.
        assert_eq!(arm.on_tick(&s, 200.0), None);
    }

    #[test]
    fn soft_commit_during_winddown_arm_survives_a_phase_flap() {
        // A wind-down arm holds the slot when the soft commitment lands;
        // the phase flaps back to Normal with the arm unconsumed (gate
        // stayed closed). The parked soft moment must still arm inside
        // its own TTL — a flap must not eat the module's whole reason to
        // exist.
        let mut arm = ConvertArm::default();
        arm.on_tick(&signals(false, None, None, false), 10.0);
        // Wind-down enters and arms.
        assert_eq!(
            arm.on_tick(&signals(true, None, None, false), 100.0),
            Some(ArmReason::WindDown)
        );
        // Soft commitment lands mid-wind-down (arm not consumed — gate
        // closed); the wind phase then lapses.
        assert_eq!(
            arm.on_tick(&signals(true, Some(110.0), None, false), 112.0),
            Some(ArmReason::WindDown)
        );
        assert_eq!(
            arm.on_tick(&signals(false, Some(110.0), None, false), 160.0),
            Some(ArmReason::SoftCommit),
            "parked soft moment promotes when the wind arm expires"
        );
        arm.consumed(160.0, true);
    }

    #[test]
    fn model_null_consumes_the_arm_without_spending_a_fire() {
        let mut arm = ConvertArm::default();
        arm.on_tick(&signals(false, None, None, false), 10.0);
        let s = signals(false, Some(100.0), None, false);
        assert_eq!(arm.on_tick(&s, 102.0), Some(ArmReason::SoftCommit));
        arm.consumed(102.0, false);
        // The moment was judged unconvertible — but a LATER real moment
        // still gets both of its allowed asks.
        let s2 = signals(false, Some(300.0), None, false);
        assert_eq!(arm.on_tick(&s2, 302.0), Some(ArmReason::SoftCommit));
        arm.consumed(302.0, true);
        let w = signals(true, Some(300.0), None, false);
        assert_eq!(arm.on_tick(&w, 500.0), Some(ArmReason::WindDown));
    }
}
