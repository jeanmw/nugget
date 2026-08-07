//! Practice Mode: a spoken, two-way, interruptible roleplay against an
//! AI counterpart. The engine here owns the whole voice loop —
//!
//!   mic → Deepgram turn events → TurnGate commit → counterpart LLM
//!   (streaming, sentence-split) → Aura-2 TTS → playback ring
//!
//! — and is the SINGLE writer into the session's merged utterance
//! channel: mic finals hard-tagged Founder as they arrive, counterpart
//! sentences injected as Prospect finals at the moment their audio
//! starts playing. Downstream (forwarder → UI event → DB → coach
//! buffer) is the same pipeline every other session type uses; nothing
//! there knows practice exists.
//!
//! The counterpart's audio is NEVER captured: the audio source is
//! mic-only (`start_mic_only`), so a practice session is structurally
//! incapable of recording its own playback. Echo of that playback
//! through the user's speakers IS captured by the mic; the engine drops
//! it with the played-text filter + RMS dominance gate (see `turn`).
//!
//! Interruption discipline is the product (spike runs 4–6): the
//! TurnGate's completeness-aware quiet windows keep the counterpart out
//! of mid-thought pauses, and the [PASS] policy lets it answer pitch
//! content with silence.

pub mod counterpart;
pub mod persona;
pub mod playback;
pub mod prosody;
pub mod tts;
pub mod turn;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use anyhow::{Context, Result};
use secrecy::SecretString;
use tokio::sync::{mpsc, watch};

use crate::audio::{AudioChannel, AudioChunk, AudioSource, PlatformAudioSource};
use crate::telemetry::{self, events as tel, TelemetryClient};
use crate::transcribe::deepgram::{self, DgTurnEvent, PracticeDgStream};
use crate::transcribe::{SpeakerId, Utterance};

use counterpart::{CounterpartEvent, Pipeline};
use persona::PracticePersona;
use playback::{PlaybackRing, SegmentStarted, TTS_SAMPLE_RATE};
use tts::{AuraTts, TtsBackend};
use turn::{
    is_listening_noise, Counters, Levels, PendingSentences, PlayedText, TurnAccum, TurnGate,
    COMPLETE_QUIET_MS, INCOMPLETE_QUIET_MS,
};

/// Timestamps for injected counterpart turns AND the level histories
/// ride the same clock as Deepgram's word timings: seconds since the
/// first mic chunk went out.
pub(crate) struct SessionClock {
    t0: OnceLock<Instant>,
}

impl SessionClock {
    fn new() -> Self {
        Self { t0: OnceLock::new() }
    }
    fn mark_first_chunk(&self) {
        let _ = self.t0.set(Instant::now());
    }
    pub(crate) fn now_secs(&self) -> f64 {
        self.t0
            .get()
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0)
    }
}

/// Spike-style per-session event log: one plain-text line per engine
/// event, written with std::fs so diagnosis never depends on the
/// tracing file appender (which wrote 0 bytes across the Pass-1 test
/// sessions). Every spike dogfood failure was cracked from exactly this
/// artifact — a muted counterpart, a swallowed turn, or a wedged TTS
/// link all leave distinct line patterns here.
#[derive(Clone)]
pub struct PracticeEventLog {
    file: Arc<std::sync::Mutex<std::fs::File>>,
    clock: Arc<SessionClock>,
}

impl PracticeEventLog {
    fn create(path: &std::path::Path, clock: Arc<SessionClock>) -> Option<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::File::create(path) {
            Ok(file) => Some(Self {
                file: Arc::new(std::sync::Mutex::new(file)),
                clock,
            }),
            Err(e) => {
                tracing::warn!(path = %path.display(), "practice event log create failed: {e}");
                None
            }
        }
    }

    pub(crate) fn write(&self, kind: &str, detail: &str) {
        use std::io::Write;
        let t = self.clock.now_secs();
        if let Ok(mut f) = self.file.lock() {
            let _ = writeln!(f, "[{t:>9.2}s] {kind:<18} {detail}");
            let _ = f.flush();
        }
    }
}

/// Log helper usable from inside the engine's select arms.
fn log_ev(log: &Option<PracticeEventLog>, kind: &str, detail: &str) {
    if let Some(l) = log {
        l.write(kind, detail);
    }
}

pub struct StartArgs {
    pub install_id: String,
    /// Provider slug for the proxy route. Pass 1 parses Anthropic SSE —
    /// the command guards non-anthropic assignments back to "anthropic".
    pub provider: String,
    pub model: String,
    pub persona: PracticePersona,
    /// Mode-derived meeting frame (`persona::conversation_frame`) — the
    /// seat block that makes any persona coherent under any mode.
    pub frame: String,
    /// Full turn-policy block: `TURN_POLICY_CORE` + the mode-derived
    /// `persona::role_contract`. Mode behavior lives here, not in the
    /// persona, so it holds over every persona.
    pub turn_policy: String,
    /// Optional founder-profile block (`persona::founder_background`) —
    /// the settings founder context wrapped in mode-derived
    /// what-your-character-knows rules. Both arms get it: it shapes the
    /// counterpart, not the coach.
    pub founder_background: Option<String>,
    /// Optional scenario block (`persona::scenario_background`) — the
    /// situation the founder typed on the practice setup screen, wrapped in
    /// mode-derived rules. Kept separate from `founder_background` because
    /// the two carry DIFFERENT knowledge boundaries: the founder profile
    /// says what the character may know about the founder's work, the
    /// scenario says what situation the character is in. Discovery lets the
    /// scenario set the world but never lets it grant product knowledge.
    pub scenario_background: Option<String>,
    pub telemetry: Option<Arc<TelemetryClient>>,
    /// The mic-only source (already started) + its chunk stream.
    pub source: PlatformAudioSource,
    pub audio_rx: mpsc::Receiver<AudioChunk>,
    pub dg: PracticeDgStream,
    /// Deepgram grant token — the same one authenticates /v1/speak (S2).
    pub tts_token: SecretString,
    /// The session's mute / pause flags (the same Arcs registered in the
    /// ActiveSession map, flipped by toggle_mic_mute /
    /// set_session_paused). While either is set the pump sends SILENCE:
    /// the stream stays alive but nothing the user says transcribes —
    /// the same off-record contract the live pipeline honors.
    pub mic_muted: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
    /// Merged utterance channel into the practice forwarder. The engine
    /// is its only writer, so mic turns and injected counterpart turns
    /// arrive in one total order.
    pub inject_tx: mpsc::UnboundedSender<Utterance>,
    pub counters: Arc<Counters>,
    pub cancel_rx: watch::Receiver<bool>,
    /// Where the per-session event log lands (logs/practice-<sid>.log in
    /// the app data dir). None disables it.
    pub event_log_path: Option<std::path::PathBuf>,
}

/// Connect TTS, start playback + mic pump, and spawn the engine loop.
/// Fails (before the session is live) if the TTS WebSocket can't open.
pub async fn start(args: StartArgs) -> Result<()> {
    let ring = Arc::new(PlaybackRing::default());
    let levels = Arc::new(Levels::default());
    let clock = Arc::new(SessionClock::new());
    let event_log = args
        .event_log_path
        .as_deref()
        .and_then(|p| PracticeEventLog::create(p, Arc::clone(&clock)));
    if let Some(p) = &args.event_log_path {
        tracing::info!(path = %p.display(), "practice event log");
    }

    let aura = AuraTts::connect(
        args.install_id.clone(),
        args.persona.voice.clone(),
        Arc::clone(&ring),
        &args.tts_token,
        event_log.clone(),
        args.cancel_rx.clone(),
    )
    .await
    .context("connect Aura-2 TTS")?;
    let tts: Arc<dyn TtsBackend> = Arc::new(aura);

    // Playback thread — follows the default output device; stops when
    // the session cancels.
    let (segment_tx, segment_rx) = mpsc::unbounded_channel::<SegmentStarted>();
    let playback_stop = Arc::new(AtomicBool::new(false));
    playback::spawn_output_thread(
        Arc::clone(&ring),
        Arc::clone(&levels),
        Arc::clone(&clock),
        segment_tx,
        Arc::clone(&playback_stop),
    );

    spawn_mic_pump(
        args.source,
        args.audio_rx,
        args.dg.audio_tx.clone(),
        Arc::clone(&levels),
        Arc::clone(&clock),
        args.mic_muted,
        args.paused,
        args.cancel_rx.clone(),
    );

    tokio::spawn(run_engine(EngineCtx {
        install_id: args.install_id,
        provider: args.provider,
        model: args.model,
        persona: args.persona,
        frame: args.frame,
        turn_policy: args.turn_policy,
        founder_background: args.founder_background,
        scenario_background: args.scenario_background,
        telemetry: args.telemetry,
        dg_events: args.dg.event_rx,
        segment_rx,
        ring,
        tts,
        levels,
        clock,
        inject_tx: args.inject_tx,
        counters: args.counters,
        cancel_rx: args.cancel_rx,
        playback_stop,
        log: event_log,
    }));

    Ok(())
}

/// Mic chunks → Deepgram, with level tracking for the dominance gate and
/// the shared-clock anchor on the first chunk. Owns the audio source so
/// capture is stopped when the session cancels.
#[allow(clippy::too_many_arguments)]
fn spawn_mic_pump(
    mut source: PlatformAudioSource,
    mut audio_rx: mpsc::Receiver<AudioChunk>,
    dg_audio_tx: mpsc::Sender<Vec<i16>>,
    levels: Arc<Levels>,
    clock: Arc<SessionClock>,
    mic_muted: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    mut cancel_rx: watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                res = cancel_rx.changed() => {
                    if res.is_err() || *cancel_rx.borrow() {
                        break;
                    }
                }
                chunk = audio_rx.recv() => {
                    let Some(mut chunk) = chunk else { break };
                    if chunk.channel != AudioChannel::Microphone {
                        continue;
                    }
                    // Mute / pause = silence, not disconnect: the user's
                    // off-record expectation is that NOTHING they say
                    // transcribes, while the Deepgram stream stays alive
                    // for resume. Zeroed samples also zero the mic level,
                    // so muted speech can't barge the counterpart.
                    if mic_muted.load(Ordering::Relaxed) || paused.load(Ordering::Relaxed) {
                        chunk.pcm.iter_mut().for_each(|s| *s = 0.0);
                    }
                    clock.mark_first_chunk();
                    let sq: f32 = chunk.pcm.iter().map(|s| s * s).sum::<f32>()
                        / chunk.pcm.len().max(1) as f32;
                    levels.note_mic(clock.now_secs(), sq.sqrt());
                    if dg_audio_tx
                        .send(deepgram::f32_to_i16(&chunk.pcm))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
        source.stop().await;
        // dg_audio_tx drops here → the Deepgram sender task sends
        // CloseStream → the event stream ends → the engine unblocks.
        tracing::info!("practice mic pump stopped");
    });
}

struct EngineCtx {
    install_id: String,
    provider: String,
    model: String,
    persona: PracticePersona,
    frame: String,
    turn_policy: String,
    founder_background: Option<String>,
    scenario_background: Option<String>,
    telemetry: Option<Arc<TelemetryClient>>,
    dg_events: mpsc::UnboundedReceiver<DgTurnEvent>,
    segment_rx: mpsc::UnboundedReceiver<SegmentStarted>,
    ring: Arc<PlaybackRing>,
    tts: Arc<dyn TtsBackend>,
    levels: Arc<Levels>,
    clock: Arc<SessionClock>,
    inject_tx: mpsc::UnboundedSender<Utterance>,
    counters: Arc<Counters>,
    cancel_rx: watch::Receiver<bool>,
    playback_stop: Arc<AtomicBool>,
    log: Option<PracticeEventLog>,
}

async fn recv_counterpart(p: &mut Option<Pipeline>) -> Option<CounterpartEvent> {
    match p {
        Some(pipe) => pipe.rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn run_engine(mut ctx: EngineCtx) {
    let persona_block = Arc::new(counterpart::persona_system_block(
        &ctx.persona,
        &ctx.frame,
        ctx.founder_background.as_deref(),
        ctx.scenario_background.as_deref(),
    ));
    let turn_policy = Arc::new(ctx.turn_policy.clone());
    let client = reqwest::Client::new();
    let sentence_ids = Arc::new(AtomicU64::new(1));

    let mut gate = TurnGate::default();
    let mut accum = TurnAccum::default();
    let mut played = PlayedText::default();
    let mut pending = PendingSentences::default();
    let mut history: Vec<serde_json::Value> = Vec::new();
    let mut pipeline: Option<Pipeline> = None;
    // Set at each commit; consumed by the reply's first SegmentStarted
    // for the commit→first-audio latency sample.
    let mut awaiting_first_audio: Option<Instant> = None;
    // Session-clock time the current reply became audible. Speech that
    // STARTED before this is overlap the user was already producing —
    // it must never hard-kill the reply (test 2: continuing speech
    // executed every counterpart interruption mid-word). Only speech
    // initiated after the counterpart started talking is a barge.
    let mut playback_onset: f64 = 0.0;
    // Sentences of the current reply that actually became audible, in
    // order. When a reply is cut off (barge / preempt) before Done, the
    // played prefix still enters history — the counterpart must remember
    // what it audibly said, or "sorry, what did you ask?" gets a
    // confabulated answer.
    let mut spoken_this_reply: Vec<String> = Vec::new();
    let mut cancel_rx = ctx.cancel_rx.clone();

    tracing::info!(
        persona = %ctx.persona.label,
        model = %ctx.model,
        "practice engine started"
    );

    loop {
        // Commit deadline = last real speech + a quiet window (short when
        // the turn reads finished, long when it trails off mid-thought).
        // Anchored to speech activity, NOT loop iterations — recomputing
        // it here every pass cannot move it (see TurnGate).
        let deadline = gate.deadline(
            accum.looks_complete(),
            COMPLETE_QUIET_MS,
            INCOMPLETE_QUIET_MS,
        );

        tokio::select! {
            res = cancel_rx.changed() => {
                if res.is_err() || *cancel_rx.borrow() {
                    break;
                }
            }

            // Quiet window elapsed → commit the accumulated turn.
            _ = async {
                match deadline {
                    Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
                    None => std::future::pending().await,
                }
            } => {
                gate.reset();
                let text = accum.take();
                if text.trim().is_empty() {
                    continue;
                }
                let audio_playing = !ctx.ring.is_empty();
                // Pure listening noises while the counterpart is talking
                // — or while its reply is still in the LLM/TTS pipe —
                // never commit turns (run 3: "you reacted to my sound
                // instead of finishing"); real short reactions ("Why?")
                // do (run 4's over-broad ≤2-word rule). The in-flight
                // half matters most: a "yeah" during the ~1s synthesis
                // window would otherwise abort the very answer the user
                // is waiting for.
                if (audio_playing || pipeline.is_some()) && is_listening_noise(&text) {
                    tracing::debug!(text = %text, "practice: backchannel — no commit");
                    log_ev(&ctx.log, "backchannel", &text);
                    continue;
                }
                // The user moved the conversation on — anything unplayed
                // or in-flight is stale. Preempt instead of queueing
                // behind it (run 3) — but let the currently AUDIBLE
                // sentence finish: cutting it mid-word was test 2's
                // dominant complaint ("you cut yourself off"). NO TTS
                // clear here (test 7): the audible sentence's tail is
                // still streaming in from Deepgram, and an upstream
                // Clear cuts it mid-word too. The ring's tombstones
                // discard the cancelled sentences' frames instead.
                if let Some(p) = pipeline.take() {
                    p.abort();
                }
                if audio_playing || !pending.is_empty() {
                    ctx.ring.clear_queued();
                    pending.clear();
                    tracing::debug!("practice: preempted queued playback");
                    log_ev(&ctx.log, "preempt", "queued playback tombstoned; audible sentence plays out");
                }
                // A cut-off reply's audible prefix goes into history
                // BEFORE the new user turn, so the alternation stays
                // truthful to what was actually heard.
                if !spoken_this_reply.is_empty() {
                    history.push(serde_json::json!({
                        "role": "assistant",
                        "content": format!("{} —", spoken_this_reply.join(" ")),
                    }));
                    spoken_this_reply.clear();
                }
                tracing::info!(text = %text, "practice: turn commit");
                log_ev(&ctx.log, "turn_commit", &text);
                history.push(serde_json::json!({"role": "user", "content": text}));
                awaiting_first_audio = Some(Instant::now());
                pipeline = Some(Pipeline::start(
                    client.clone(),
                    ctx.install_id.clone(),
                    ctx.provider.clone(),
                    ctx.model.clone(),
                    Arc::clone(&persona_block),
                    Arc::clone(&turn_policy),
                    history.clone(),
                    Arc::clone(&sentence_ids),
                ));
            }

            ev = ctx.dg_events.recv() => {
                let Some(ev) = ev else { break };
                match ev {
                    // NEVER a barge/commit signal — speaker echo of our
                    // own TTS trips VAD constantly (S3a).
                    DgTurnEvent::SpeechStarted => {}
                    // Deepgram's authoritative end-of-speech; fires even
                    // when speech_final is skipped (run 5). Arms commit.
                    DgTurnEvent::UtteranceEnd => {
                        log_ev(&ctx.log, "utterance_end", "");
                        if !accum.is_empty() {
                            gate.arm();
                        }
                    }
                    DgTurnEvent::Transcript { text, is_final, speech_final, t_start, t_end } => {
                        // Echo drop needs BOTH field signals: the text
                        // matches recently played TTS AND the mic was
                        // near-silent WHILE THOSE WORDS WERE SPOKEN
                        // (real echo sits ~10x below playback — run 2
                        // data). Text alone ate real repeat-backs in
                        // test 1; an instantaneous energy check leaked
                        // echo in test 2 (short sentences finish before
                        // their echo transcript arrives, so playback
                        // had already decayed) — the comparison must be
                        // aligned to the utterance's own time window.
                        if played.is_echo(&text) {
                            let (dominates, mic, pb) =
                                ctx.levels.mic_dominated_during(t_start, t_end);
                            if !dominates {
                                ctx.counters.echo_drops.fetch_add(1, Ordering::Relaxed);
                                tracing::debug!(text = %text, is_final, mic_peak = mic, playback = pb, "practice: echo drop");
                                log_ev(&ctx.log, "echo_drop", &format!("mic {mic:.4} pb {pb:.4} · {text}"));
                                continue;
                            }
                            tracing::debug!(text = %text, mic_peak = mic, playback = pb, "practice: echo-shaped text kept — mic dominant (repeat-back)");
                            log_ev(&ctx.log, "echo_kept", &format!("mic {mic:.4} pb {pb:.4} · {text}"));
                        }
                        gate.on_speech();
                        if is_final {
                            accum.push(&text);
                            if speech_final {
                                gate.arm();
                            }
                            log_ev(
                                &ctx.log,
                                if speech_final { "final_speech" } else { "final" },
                                &text,
                            );
                        }
                        // Mic utterances are hard-tagged Founder: diarize
                        // is off (it would fabricate speakers from echo).
                        let _ = ctx.inject_tx.send(Utterance {
                            speaker: SpeakerId::Founder,
                            text: text.clone(),
                            t_start,
                            t_end,
                            is_final,
                            remote_label: None,
                        });

                        // Barge-in: ≥2-word speech while audio is in the
                        // ring, STARTED after the reply became audible
                        // (pre-onset speech is conversational overlap —
                        // test 2), and CLEARLY not echo-shaped (test 7:
                        // the counterpart's own 2-token echo barged
                        // itself; and on hot speaker rigs echo is as
                        // loud at the mic as the user's voice, so no
                        // energy threshold separates them — text +
                        // timing carry the decision).
                        let audio_playing = !ctx.ring.is_empty();
                        if audio_playing
                            && text.split_whitespace().count() >= 2
                            && t_start >= playback_onset
                        {
                            let overlap = played.overlap_with_played(&text);
                            if overlap < turn::BARGE_ECHO_OVERLAP {
                                if let Some(p) = pipeline.take() {
                                    p.abort();
                                }
                                ctx.tts.clear();
                                ctx.ring.clear();
                                pending.clear();
                                awaiting_first_audio = None;
                                // The reply died before Done: record its
                                // audible prefix so the counterpart
                                // remembers what it said out loud. Empty
                                // when Done already ran (it clears this).
                                if !spoken_this_reply.is_empty() {
                                    history.push(serde_json::json!({
                                        "role": "assistant",
                                        "content": format!("{} —", spoken_this_reply.join(" ")),
                                    }));
                                    spoken_this_reply.clear();
                                }
                                ctx.counters.barge_ins.fetch_add(1, Ordering::Relaxed);
                                tracing::info!(overlap, "practice: barge-in — playback stopped");
                                log_ev(&ctx.log, "barge_in", &format!("overlap {overlap:.2} · {text}"));
                            } else {
                                tracing::debug!(
                                    overlap,
                                    text = %text,
                                    "practice: barge suppressed (echo-shaped)"
                                );
                                log_ev(&ctx.log, "barge_suppressed", &format!("overlap {overlap:.2} · {text}"));
                            }
                        }
                    }
                }
            }

            Some(cev) = recv_counterpart(&mut pipeline) => {
                match cev {
                    CounterpartEvent::FirstToken { ms_after_commit } => {
                        tracing::debug!(ms = ms_after_commit as u64, "practice: llm first token");
                        log_ev(&ctx.log, "llm_first_token", &format!("{ms_after_commit}ms"));
                    }
                    CounterpartEvent::Sentence { id, text } => {
                        ctx.counters
                            .tts_chars
                            .fetch_add(text.len().min(u32::MAX as usize) as u32, Ordering::Relaxed);
                        log_ev(&ctx.log, "sentence", &format!("#{id} {text}"));
                        pending.insert(id, text.clone());
                        ctx.tts.speak(id, &text);
                    }
                    CounterpartEvent::Done { visible, usage, latency_ms } => {
                        if visible.is_empty() {
                            // [PASS] — the counterpart chose silence.
                            // Recorded so the model sees silence working.
                            ctx.counters.passes.fetch_add(1, Ordering::Relaxed);
                            tracing::info!("practice: counterpart passed (silence)");
                            log_ev(&ctx.log, "counterpart_pass", "");
                            history.push(serde_json::json!({
                                "role": "assistant",
                                "content": "[stays silent, listening]"
                            }));
                            awaiting_first_audio = None;
                        } else {
                            ctx.counters.counterpart_turns.fetch_add(1, Ordering::Relaxed);
                            log_ev(&ctx.log, "counterpart_done", &visible);
                            history.push(serde_json::json!({
                                "role": "assistant",
                                "content": visible
                            }));
                        }
                        // The reply is fully recorded; the played-prefix
                        // tracker must not double-record it on a later
                        // barge/preempt.
                        spoken_this_reply.clear();
                        emit_model_call(&ctx.telemetry, &ctx.model, &usage, latency_ms, true);
                        pipeline = None;
                    }
                    CounterpartEvent::Failed { code, latency_ms } => {
                        log_ev(&ctx.log, "counterpart_failed", &code);
                        emit_model_call(
                            &ctx.telemetry,
                            &ctx.model,
                            &tel::ModelUsage::default(),
                            latency_ms,
                            false,
                        );
                        if let Some(t) = &ctx.telemetry {
                            t.emit(telemetry::Event::ProviderError(tel::ProviderErrorAttrs {
                                surface: tel::ProviderSurface::Practice,
                                code,
                            }));
                        }
                        awaiting_first_audio = None;
                        spoken_this_reply.clear();
                        pipeline = None;
                    }
                }
            }

            Some(seg) = ctx.segment_rx.recv() => {
                // A sentence just became audible: inject it into the
                // transcript AND prime echo suppression — both anchored
                // to real playback time. Sentences cleared before
                // playing were removed from `pending`, so they can never
                // inject.
                if let Some(text) = pending.take(seg.id) {
                    played.remember(&text);
                    // Track the audible prefix only while the reply is
                    // still UNrecorded (pipeline alive) — after Done the
                    // full text is already in history.
                    if pipeline.is_some() {
                        spoken_this_reply.push(text.clone());
                    }
                    let t = ctx.clock.now_secs();
                    let dur = (seg.buffered_samples as f64 / TTS_SAMPLE_RATE as f64).max(0.5);
                    let _ = ctx.inject_tx.send(Utterance {
                        speaker: SpeakerId::Prospect,
                        text,
                        t_start: t,
                        t_end: t + dur,
                        is_final: true,
                        remote_label: None,
                    });
                    log_ev(&ctx.log, "segment_started", &format!("#{} dur~{dur:.1}s", seg.id));
                    if let Some(t_commit) = awaiting_first_audio.take() {
                        playback_onset = t;
                        let ms = t_commit.elapsed().as_millis().min(u32::MAX as u128) as u32;
                        ctx.counters
                            .latencies_ms
                            .lock()
                            .expect("latency mutex poisoned")
                            .push(ms);
                        tracing::info!(ms, "practice: commit → first audio");
                        log_ev(&ctx.log, "first_audio", &format!("{ms}ms after commit"));
                    }
                }
            }
        }
    }

    if let Some(p) = pipeline.take() {
        p.abort();
    }
    ctx.tts.clear();
    ctx.ring.clear();
    ctx.playback_stop.store(true, Ordering::Relaxed);
    log_ev(&ctx.log, "engine_stopped", "");
    // Dropping inject_tx ends the practice forwarder, which emits
    // session:complete / session:stream_lost by cancel state.
    tracing::info!("practice engine stopped");
}

fn emit_model_call(
    telemetry: &Option<Arc<TelemetryClient>>,
    model: &str,
    usage: &tel::ModelUsage,
    latency_ms: u32,
    success: bool,
) {
    if let Some(t) = telemetry {
        t.emit(telemetry::Event::ModelCallCompleted(
            tel::ModelCallCompletedAttrs {
                surface: tel::ProviderSurface::Practice,
                model: model.to_string(),
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
                cached_tokens: usage.cached_tokens,
                latency_ms,
                success,
            },
        ));
    }
}
