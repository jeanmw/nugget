//! S1/S4 — the cascade latency harness: mic → Deepgram (endpointing +
//! vad_events) → streaming LLM → Aura-2 TTS (persistent WS) → cpal
//! playback, with every stage boundary timestamped.
//!
//! S1 answers: what does the optimized cascade actually cost, stage by
//! stage, on this machine/network? Gate: p50 ≤800ms commit→first-audio.
//! S4 answers: what endpointing value + grace window commits turns
//! without splitting natural mid-sentence pauses? Run with
//! `--events-only` at several `--endpointing` values and read the CSV.
//!
//! S3a evidence from dogfood run 1 (2026-07-14, Realtek speakers):
//! the Windows driver AEC did NOT cancel our self-rendered cpal playback —
//! the counterpart's voice came back through the mic as SpeechStarted
//! storms AND as transcribed text that merged into the user's turns, and
//! raw SpeechStarted-while-speaking hard-aborted the counterpart's own
//! reply three times. Hence the current design:
//! - SpeechStarted is NEVER a barge signal (poisoned by speaker echo).
//! - Barge-in = a ≥2-word interim/final that does NOT fuzzy-match recently
//!   played counterpart text, while audio is actually in the ring. This is
//!   the plan's echo-ladder layer 2 (we know exactly what text is playing).
//! - Mic finals/interims matching played text are dropped before they can
//!   contaminate the user's turn.
//!
//! Spike-grade by design: single in-flight pipeline, hard abort on
//! barge-in, sequential turns, no persistence.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{self, http::Request, Message};

use nugget_lib::audio::{AudioChannel, AudioSource, PlatformAudioSource};

use crate::common::{resample_linear, TokenSource};

const TTS_SAMPLE_RATE: u32 = 16_000;
const DEFAULT_MODEL: &str = "claude-haiku-4-5";

// Reuse the bake-off persona so replies have realistic conversational shape.
use crate::s5_bakeoff::PERSONA_SYSTEM_PROMPT;

/// Run-4 lesson: the counterpart responded to EVERY committed turn — even
/// fragments and mid-pitch content — and each audible reply landed inside
/// the founder's thinking pause. A real investor's default mid-pitch move
/// is silence. [PASS] gives the model that move.
const TURN_POLICY: &str = r#"TURN POLICY (session mechanics, separate from your persona):
The founder speaks through an imperfect transcription pipeline — their turns may arrive as unfinished fragments, and they pause mid-thought.
- NEVER reply [PASS] when the founder asked you anything, addressed you directly, or expressed confusion or frustration — even if their words arrived garbled. A question ALWAYS gets a spoken answer; if their question referred to something you said that they missed, repeat it plainly.
- If their latest turn is mid-pitch content with no question to you and no handoff, reply with exactly [PASS] and nothing else. Silence is what a real investor gives a founder mid-pitch.
- If their turn is an unfinished fragment that trails off, reply [PASS] and let them finish the thought.
- If the founder sets an agenda (e.g., "I'll walk the deck, questions at the end"), acknowledge it in one short sentence and respect it: hold questions for section breaks or their invitation, unless something is truly critical.
- Speak when a real investor actually would: they asked you something, handed you the turn, finished a point that genuinely warrants a reaction, or rambled long enough that a real VC would cut in.
- If they complain about being interrupted or cut off: apologize in ONE short clause, then either answer their open question or yield — never explain or elaborate about the interruption.
- An assistant turn shown as "[stays silent, listening]" means you chose silence there — that was correct for pitch flow; never choose it for questions."#;

struct Opts {
    endpointing_ms: u32,
    utterance_end_ms: u32,
    grace_ms: u64,
    /// Quiet window (since last real speech) before committing a turn that
    /// looks INCOMPLETE (no terminal punctuation / trailing connective).
    /// Run 4 showed thinking pauses committing fragments; run 5 showed the
    /// complete-window must outlast Deepgram's ~1s interim cadence or a
    /// hallucinated mid-sentence period commits under a continuing voice.
    incomplete_grace_ms: u64,
    voice: String,
    model: String,
    llm_backend: Option<String>, // None → direct Anthropic via env key
    install_id: Option<String>,
    dg: TokenSource,
    events_only: bool,
    no_barge_in: bool,
    csv: String,
}

fn parse(args: &[String]) -> Result<Opts> {
    let mut o = Opts {
        endpointing_ms: 300,
        utterance_end_ms: 1000,
        grace_ms: 1100,
        incomplete_grace_ms: 2200,
        voice: "aura-2-thalia-en".into(),
        model: DEFAULT_MODEL.into(),
        llm_backend: None,
        install_id: None,
        dg: TokenSource { token: None, backend: None, install_id: None },
        events_only: false,
        no_barge_in: false,
        csv: "s1-events.csv".into(),
    };
    let mut i = 0;
    while i < args.len() {
        let take = |i: &mut usize| -> Result<String> {
            *i += 1;
            args.get(*i)
                .cloned()
                .with_context(|| format!("{} needs a value", args[*i - 1]))
        };
        match args[i].as_str() {
            "--endpointing" => o.endpointing_ms = take(&mut i)?.parse()?,
            "--utterance-end-ms" => o.utterance_end_ms = take(&mut i)?.parse()?,
            "--grace-ms" => o.grace_ms = take(&mut i)?.parse()?,
            "--incomplete-grace-ms" => o.incomplete_grace_ms = take(&mut i)?.parse()?,
            "--voice" => o.voice = take(&mut i)?,
            "--model" => o.model = take(&mut i)?,
            "--llm-backend" => o.llm_backend = Some(take(&mut i)?),
            "--install-id" => {
                let v = take(&mut i)?;
                o.install_id = Some(v.clone());
                o.dg.install_id = Some(v);
            }
            "--dg-token" => o.dg.token = Some(take(&mut i)?),
            "--dg-backend" => o.dg.backend = Some(take(&mut i)?),
            "--events-only" => o.events_only = true,
            "--no-barge-in" => o.no_barge_in = true,
            "--csv" => o.csv = take(&mut i)?,
            other => bail!("unknown flag: {other}"),
        }
        i += 1;
    }
    Ok(o)
}

/// One line per observable event; S4 analysis reads this.
struct EventLog {
    started: Instant,
    lines: Vec<String>,
}

impl EventLog {
    fn new() -> Self {
        Self { started: Instant::now(), lines: vec!["wall_ms,kind,detail".into()] }
    }
    fn log(&mut self, kind: &str, detail: &str) {
        let ms = self.started.elapsed().as_millis();
        println!("[{ms:>7}ms] {kind:<16} {detail}");
        self.lines
            .push(format!("{ms},{kind},\"{}\"", detail.replace('"', "'")));
    }
}

pub async fn run(args: &[String]) -> Result<()> {
    let opts = parse(args)?;
    let api_key = if opts.llm_backend.is_none() && !opts.events_only {
        Some(std::env::var("ANTHROPIC_API_KEY").context(
            "ANTHROPIC_API_KEY required for direct LLM (or pass --llm-backend for the true proxy-path number)",
        )?)
    } else {
        None
    };
    if opts.llm_backend.is_none() && !opts.events_only {
        println!("NOTE: LLM is DIRECT to Anthropic — the Fly proxy hop is NOT in these numbers.");
        println!("      For the go/no-go number, run the local stack and pass --llm-backend http://localhost:8787\n");
    }

    let (dg_token, source) = opts.dg.resolve().await?;
    println!("deepgram token source: {source}");

    // ── mic capture (platform source; we forward ONLY the mic channel) ──
    let mut audio = PlatformAudioSource::new();
    let started = audio.start().await.context("start platform audio")?;
    println!(
        "audio: layout {:?}, input {:?}",
        started.layout, started.input_device_name
    );
    let mut audio_rx = started.rx;

    // ── Deepgram WS with the practice-shaped options ──
    let dg_url = format!(
        "wss://api.deepgram.com/v1/listen?model=nova-3&encoding=linear16&sample_rate=16000&channels=1\
         &interim_results=true&punctuate=true&vad_events=true&endpointing={}&utterance_end_ms={}&mip_opt_out=true",
        opts.endpointing_ms, opts.utterance_end_ms
    );
    let request = Request::builder()
        .uri(&dg_url)
        .header("Authorization", format!("Bearer {dg_token}"))
        .header("dg-retention", "none")
        .header("Sec-WebSocket-Key", tungstenite::handshake::client::generate_key())
        .header("Sec-WebSocket-Version", "13")
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Host", "api.deepgram.com")
        .body(())?;
    let (dg_ws, _) = tokio_tungstenite::connect_async(request)
        .await
        .context("deepgram WS")?;
    let (mut dg_sink, mut dg_source) = dg_ws.split();

    // mic → deepgram pump (mic channel only — the practice capture shape)
    tokio::spawn(async move {
        while let Some(chunk) = audio_rx.recv().await {
            if chunk.channel != AudioChannel::Microphone {
                continue;
            }
            let sq: f32 = chunk.pcm.iter().map(|s| s * s).sum::<f32>()
                / chunk.pcm.len().max(1) as f32;
            decay_peak(&MIC_PEAK, sq.sqrt());
            let bytes: Vec<u8> = chunk
                .pcm
                .iter()
                .map(|s| ((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes())
                .flat_map(|b| b)
                .collect();
            if dg_sink.send(Message::Binary(bytes)).await.is_err() {
                break;
            }
        }
        let _ = dg_sink
            .send(Message::Text(r#"{"type":"CloseStream"}"#.to_string()))
            .await;
    });

    // ── playback: cpal output + shared ring; TTS pushes, callback drains ──
    let ring: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::new()));
    let speaking = Arc::new(AtomicBool::new(false));
    if !opts.events_only {
        // Dedicated thread owns the cpal stream and follows the default
        // output device: run 2 showed a stream built on the speakers keeps
        // playing there after headphones are plugged in (cpal never follows
        // default-device changes), stranding the user in echo-land.
        spawn_output_thread(Arc::clone(&ring), Arc::clone(&speaking));
    }

    // ── persistent TTS WS (the optimized-path shape) ──
    let tts = if opts.events_only {
        None
    } else {
        Some(TtsLink::connect(&dg_token, &opts.voice).await?)
    };

    let mut log = EventLog::new();
    let mut turn = TurnAccum::default();
    let mut history: Vec<serde_json::Value> = Vec::new();
    let mut pipeline: Option<Pipeline> = None;
    let mut latencies: Vec<u128> = Vec::new();

    log.log("session", &format!(
        "endpointing={} utterance_end={} grace={} model={} events_only={}",
        opts.endpointing_ms, opts.utterance_end_ms, opts.grace_ms, opts.model, opts.events_only
    ));
    println!("\nSpeak. Ctrl+C to finish and print the summary.\n");

    let mut gate = TurnGate::default();

    loop {
        // Commit deadline = last real speech + a quiet window (short when
        // the turn reads finished, long when it trails off mid-thought).
        // Anchored to speech activity, NOT to loop iterations: run 5's
        // killer bug was the old per-iteration grace timer being reset by
        // Deepgram's empty keep-alive results, so turns often never
        // committed on their own ("Does that work?" → 13s of dead air).
        let deadline = gate.deadline(
            turn.looks_complete(),
            opts.grace_ms,
            opts.incomplete_grace_ms,
        );
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            // quiet window elapsed → commit the accumulated turn
            _ = async {
                match deadline {
                    Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
                    None => std::future::pending().await,
                }
            } => {
                gate.reset();
                let text = turn.take();
                if !text.trim().is_empty() {
                    let audio_playing = !ring.lock().unwrap().is_empty();
                    // Run 3: "Yeah." while the counterpart was mid-reply
                    // committed as a turn. Run 4: the ≤2-word version of
                    // this rule swallowed real reactions ("Why?" "Again?").
                    // Now only known listening noises are dropped.
                    if audio_playing && is_listening_noise(&text) {
                        log.log("backchannel", &text);
                    } else {
                        log.log("turn_commit", &text);
                        if !opts.events_only {
                            if audio_playing {
                                // The user moved the conversation on — the
                                // rest of the old reply is stale. Preempt it
                                // rather than queueing behind it (run 3).
                                if let Some(t) = tts.as_ref() {
                                    let _ = t.text_tx.send(TtsCmd::Clear);
                                }
                                ring.lock().unwrap().clear();
                                log.log("preempt_playback", "");
                            }
                            // barge any active pipeline (shouldn't happen here, but safe)
                            if let Some(p) = pipeline.take() { p.abort(&ring, tts.as_ref(), &mut log).await; }
                            history.push(serde_json::json!({"role":"user","content": text}));
                            pipeline = Some(Pipeline::start(
                                &opts, api_key.clone(), history.clone(),
                                tts.as_ref().unwrap().text_tx.clone(),
                            ));
                        }
                    }
                }
            }
            msg = dg_source.next() => {
                let Some(msg) = msg else { break };
                let Ok(Message::Text(text)) = msg else { continue };
                let v: serde_json::Value = match serde_json::from_str(&text) { Ok(v) => v, Err(_) => continue };
                match v["type"].as_str().unwrap_or("") {
                    // NEVER a barge signal: speaker echo of our own TTS trips
                    // VAD constantly (proven in dogfood run 1). Log only.
                    "SpeechStarted" => log.log("speech_started", ""),
                    // Deepgram's authoritative "they actually stopped"
                    // signal, fired even when speech_final gets missed
                    // (run 5: the opening agenda question never got a
                    // speech_final at all). Arms the commit.
                    "UtteranceEnd" => {
                        log.log("utterance_end", "");
                        if !turn.parts.is_empty() {
                            gate.arm();
                        }
                    }
                    "Results" => {
                        let transcript = v["channel"]["alternatives"][0]["transcript"].as_str().unwrap_or("");
                        let is_final = v["is_final"].as_bool().unwrap_or(false);
                        let speech_final = v["speech_final"].as_bool().unwrap_or(false);
                        // Empty keep-alive results carry no speech: they must
                        // not touch the gate (run 5's dead-air bug).
                        if transcript.is_empty() { continue; }
                        // Echo-ladder layer 2: we know exactly what text is
                        // playing — drop mic transcripts that match it so the
                        // counterpart can't contaminate the user's turn or
                        // barge itself.
                        if is_played_echo(transcript) {
                            log.log(if is_final {"echo_drop_final"} else {"echo_drop_interim"}, transcript);
                            continue;
                        }
                        gate.on_speech();
                        if is_final {
                            log.log(if speech_final {"final_speech"} else {"final"}, transcript);
                            turn.push(transcript);
                            if speech_final { gate.arm(); }
                        } else {
                            log.log("interim", transcript);
                        }
                        // Barge-in: non-echo speech with ≥2 words while
                        // counterpart audio is in the ring, AND the mic has
                        // recently been at least half as loud as the speakers
                        // — run 2 showed ASR-garbled echo evades the text
                        // filter but is unmistakable in energy (mic ~silent).
                        let audio_playing = !ring.lock().unwrap().is_empty();
                        if audio_playing && !opts.no_barge_in
                            && transcript.split_whitespace().count() >= 2 {
                            let (dominates, mic, pb) = mic_dominates_playback();
                            if dominates {
                                let t0 = Instant::now();
                                if let Some(p) = pipeline.take() {
                                    p.abort(&ring, tts.as_ref(), &mut log).await;
                                } else if let Some(t) = tts.as_ref() {
                                    // playback-only barge: LLM already finished,
                                    // audio still in flight (run-1 gap: this case
                                    // was impossible before)
                                    let _ = t.text_tx.send(TtsCmd::Clear);
                                    ring.lock().unwrap().clear();
                                }
                                log.log("barge_in", &format!(
                                    "to-silence {}ms · mic_peak {mic:.4} · pb_eff {pb:.4}",
                                    t0.elapsed().as_millis(),
                                ));
                            } else {
                                log.log("barge_suppressed", &format!(
                                    "mic_peak {mic:.4} < 0.5×pb_eff {pb:.4} · {transcript}"
                                ));
                            }
                        }
                    }
                    other => log.log("dg_event", other),
                }
            }
            // pipeline stage reports
            Some(stage) = recv_stage(&mut pipeline) => {
                match stage {
                    Stage::FirstToken(ms) => log.log("llm_first_token", &format!("{ms}ms after commit")),
                    Stage::FirstSentence(ms, ref s) => log.log("llm_first_sentence", &format!("{ms}ms · {s}")),
                    Stage::FirstAudio(ms) => {
                        log.log("tts_first_audio", &format!("{ms}ms after commit"));
                        latencies.push(ms);
                        speaking.store(true, Ordering::Relaxed);
                        // run-1 bug: single-sentence replies finished the LLM
                        // stream before their first audio frame arrived, and
                        // dropping the pipeline on Done lost this sample. The
                        // turn now finalizes only when BOTH have happened.
                        let finalize = {
                            let p = pipeline.as_mut().expect("stage from live pipeline");
                            p.first_audio = true;
                            p.done_text.is_some()
                        };
                        if finalize { finalize_turn(&mut pipeline, &mut history, &mut log); }
                    }
                    Stage::Done(full) => {
                        if full.is_empty() {
                            // [PASS] — the counterpart chose silence. Record
                            // the choice so the model sees silence working.
                            log.log("counterpart_pass", "");
                            history.push(serde_json::json!({
                                "role": "assistant",
                                "content": "[stays silent, listening]"
                            }));
                            pipeline = None;
                        } else {
                            let finalize = {
                                let p = pipeline.as_mut().expect("stage from live pipeline");
                                p.done_text = Some(full);
                                p.first_audio
                            };
                            if finalize { finalize_turn(&mut pipeline, &mut history, &mut log); }
                        }
                    }
                }
            }
        }
    }

    // ── summary ──
    std::fs::write(&opts.csv, log.lines.join("\n")).with_context(|| format!("write {}", opts.csv))?;
    println!("\nevent log → {}", opts.csv);
    if !latencies.is_empty() {
        latencies.sort_unstable();
        let p = |q: f64| latencies[((latencies.len() - 1) as f64 * q) as usize];
        println!(
            "commit→first-audio over {} turns: p50 {}ms · p95 {}ms  (gate: p50 ≤800ms)",
            latencies.len(), p(0.5), p(0.95)
        );
    }
    Ok(())
}

// ── turn accumulation + commit gating ──

/// Decides WHEN an accumulated turn commits. Pure state so it's testable
/// against recorded run patterns. Two inputs matter: real speech activity
/// (anchors the quiet window) and an end-of-speech arm signal
/// (speech_final OR UtteranceEnd — run 5 showed speech_final alone is
/// unreliable). Empty keep-alive results never touch this.
#[derive(Default)]
struct TurnGate {
    last_speech_at: Option<Instant>,
    armed: bool,
}

impl TurnGate {
    fn on_speech(&mut self) {
        self.last_speech_at = Some(Instant::now());
    }
    fn arm(&mut self) {
        self.armed = true;
        if self.last_speech_at.is_none() {
            self.last_speech_at = Some(Instant::now());
        }
    }
    fn reset(&mut self) {
        self.armed = false;
        self.last_speech_at = None;
    }
    /// Commit is due `quiet_ms` after the LAST speech activity — so a
    /// continuation interim automatically pushes the deadline out, and
    /// nothing else can.
    fn deadline(&self, complete: bool, complete_ms: u64, incomplete_ms: u64) -> Option<Instant> {
        if !self.armed {
            return None;
        }
        let quiet = if complete { complete_ms } else { incomplete_ms };
        self.last_speech_at.map(|t| t + Duration::from_millis(quiet))
    }
}

#[derive(Default)]
struct TurnAccum {
    parts: Vec<String>,
}

impl TurnAccum {
    fn push(&mut self, t: &str) {
        self.parts.push(t.to_string());
        // new speech within the quiet window extends the turn
    }
    fn take(&mut self) -> String {
        let s = self.parts.join(" ");
        self.parts.clear();
        s
    }
    /// Does the accumulated turn read as a finished thought? Terminal
    /// punctuation on the last final, and the last word isn't a connective
    /// Deepgram sometimes punctuates anyway. Cheap lexical stand-in for
    /// semantic endpointing — it would have caught every premature commit
    /// in run 4 ("…for founders that", "uses real time coaching", …).
    fn looks_complete(&self) -> bool {
        let Some(last) = self.parts.last() else { return true };
        let t = last.trim_end();
        if !t.ends_with(['.', '?', '!']) {
            return false;
        }
        let last_word = t
            .trim_end_matches(['.', '?', '!', ','])
            .rsplit(|c: char| !c.is_alphanumeric() && c != '\'')
            .next()
            .unwrap_or("")
            .to_lowercase();
        !matches!(
            last_word.as_str(),
            "and" | "but" | "so" | "or" | "that" | "to" | "for" | "with" | "of"
                | "the" | "a" | "an" | "is" | "are" | "like" | "because" | "then"
                | "if" | "when" | "while" | "which" | "by" | "at" | "in" | "on"
        )
    }
}

/// Pure listening noises — droppable while counterpart audio plays.
/// Anything else short ("Why?", "Stop it.") is real content.
fn is_listening_noise(text: &str) -> bool {
    let toks: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect();
    !toks.is_empty()
        && toks.len() <= 3
        && toks.iter().all(|t| {
            matches!(
                t.as_str(),
                "yeah" | "yes" | "ok" | "okay" | "mhm" | "mm" | "hmm" | "uh" | "huh"
                    | "right" | "sure" | "wow" | "cool" | "gotcha" | "totally" | "yep"
                    | "nice" | "interesting" | "true" | "got" | "it"
            )
        })
}

// ── pipeline: streaming LLM → sentence splitter → TTS text channel ──

enum Stage {
    FirstToken(u128),
    FirstSentence(u128, String),
    FirstAudio(u128),
    Done(String),
}

struct Pipeline {
    handle: tokio::task::JoinHandle<()>,
    stage_rx: mpsc::UnboundedReceiver<Stage>,
    /// First TTS audio frame reached the ring.
    first_audio: bool,
    /// LLM stream finished; the full reply text, pending finalization.
    done_text: Option<String>,
}

/// A turn is over when the LLM finished AND its first audio frame arrived
/// (in either order). Records the reply into history and clears the slot.
fn finalize_turn(
    pipeline: &mut Option<Pipeline>,
    history: &mut Vec<serde_json::Value>,
    log: &mut EventLog,
) {
    if let Some(p) = pipeline.take() {
        let full = p.done_text.unwrap_or_default();
        history.push(serde_json::json!({"role":"assistant","content": full.clone()}));
        log.log("turn_done", &full);
    }
}

async fn recv_stage(p: &mut Option<Pipeline>) -> Option<Stage> {
    match p {
        Some(pipe) => pipe.stage_rx.recv().await,
        None => std::future::pending().await,
    }
}

impl Pipeline {
    fn start(
        opts: &Opts,
        api_key: Option<String>,
        history: Vec<serde_json::Value>,
        tts_text_tx: mpsc::UnboundedSender<TtsCmd>,
    ) -> Self {
        let (stage_tx, stage_rx) = mpsc::unbounded_channel();
        let model = opts.model.clone();
        let backend = opts.llm_backend.clone();
        let install_id = opts
            .install_id
            .clone()
            .unwrap_or_else(|| crate::common::SPIKE_INSTALL_ID.to_string());
        let handle = tokio::spawn(async move {
            if let Err(e) =
                drive_llm(model, backend, install_id, api_key, history, tts_text_tx, stage_tx).await
            {
                eprintln!("pipeline error: {e:#}");
            }
        });
        Self { handle, stage_rx, first_audio: false, done_text: None }
    }

    /// Hard abort: kill the LLM task, clear TTS synthesis, flush playback.
    async fn abort(
        self,
        ring: &Arc<Mutex<VecDeque<f32>>>,
        tts: Option<&TtsLink>,
        log: &mut EventLog,
    ) {
        self.handle.abort();
        if let Some(t) = tts {
            let _ = t.text_tx.send(TtsCmd::Clear);
        }
        ring.lock().unwrap().clear();
        log.log("pipeline_abort", "");
    }
}

async fn drive_llm(
    model: String,
    backend: Option<String>,
    install_id: String,
    api_key: Option<String>,
    history: Vec<serde_json::Value>,
    tts_text_tx: mpsc::UnboundedSender<TtsCmd>,
    stage_tx: mpsc::UnboundedSender<Stage>,
) -> Result<()> {
    let t0 = Instant::now();
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 150,
        "stream": true,
        "system": [
            { "type": "text", "text": PERSONA_SYSTEM_PROMPT },
            { "type": "text", "text": TURN_POLICY,
              "cache_control": { "type": "ephemeral" } }
        ],
        "messages": history,
    });
    let client = reqwest::Client::new();
    let req = match &backend {
        Some(base) => client
            .post(format!("{}/v1/proxy/anthropic", base.trim_end_matches('/')))
            .header("x-install-id", &install_id)
            .header("x-nugget-version", env!("CARGO_PKG_VERSION")),
        None => client
            .post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", api_key.as_deref().unwrap_or_default())
            .header("anthropic-version", "2023-06-01"),
    };
    let resp = req
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .context("llm request")?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        bail!("llm returned {status}: {text}");
    }

    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    let mut full = String::new();
    let mut sentence = String::new();
    let mut first_token = false;
    let mut first_sentence = false;
    // [PASS] handling: the token only ever leads a reply; strip it from
    // the spoken stream before any sentence can reach TTS.
    let mut pass_checked = false;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("llm stream")?;
        buf.push_str(&String::from_utf8_lossy(&chunk));
        // parse complete SSE lines out of the buffer
        while let Some(pos) = buf.find('\n') {
            let line = buf[..pos].trim().to_string();
            buf.drain(..=pos);
            let Some(data) = line.strip_prefix("data: ") else { continue };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else { continue };
            if v["type"] == "content_block_delta" {
                if let Some(t) = v["delta"]["text"].as_str() {
                    if !first_token {
                        first_token = true;
                        let _ = stage_tx.send(Stage::FirstToken(t0.elapsed().as_millis()));
                    }
                    full.push_str(t);
                    sentence.push_str(t);
                    if !pass_checked {
                        let st = sentence.trim_start();
                        if let Some(rest) = st.strip_prefix("[PASS]") {
                            sentence = rest.trim_start().to_string();
                            pass_checked = true;
                        } else if st.len() >= 6 {
                            pass_checked = true;
                        }
                    }
                    if let Some(split) = sentence_boundary(&sentence) {
                        let (head, tail) = sentence.split_at(split);
                        let head = head.trim().to_string();
                        if !head.is_empty() {
                            let first = if !first_sentence {
                                first_sentence = true;
                                let _ = stage_tx.send(Stage::FirstSentence(
                                    t0.elapsed().as_millis(),
                                    head.clone(),
                                ));
                                Some((t0, stage_tx.clone()))
                            } else {
                                None
                            };
                            let _ = tts_text_tx.send(TtsCmd::Speak { text: head, first });
                        }
                        sentence = tail.to_string();
                    }
                }
            }
        }
    }
    // Visible reply = the text minus a leading [PASS]. An empty visible
    // reply means the counterpart chose silence — nothing goes to TTS.
    let visible = {
        let t = full.trim();
        t.strip_prefix("[PASS]").unwrap_or(t).trim().to_string()
    };
    if visible.is_empty() {
        let _ = stage_tx.send(Stage::Done(String::new()));
        return Ok(());
    }
    let tail = sentence.trim();
    if !tail.is_empty() {
        let first = if !first_sentence {
            Some((t0, stage_tx.clone()))
        } else {
            None
        };
        let _ = tts_text_tx.send(TtsCmd::Speak { text: tail.to_string(), first });
    }
    let _ = tts_text_tx.send(TtsCmd::Flush);
    let _ = stage_tx.send(Stage::Done(visible));
    Ok(())
}

/// First sentence boundary usable for TTS chunking: [.?!] followed by
/// whitespace, min 25 chars so "Mr." / "vs." don't split. Spike-grade.
fn sentence_boundary(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    for (i, w) in bytes.windows(2).enumerate() {
        if i >= 25 && matches!(w[0], b'.' | b'?' | b'!') && w[1].is_ascii_whitespace() {
            return Some(i + 1);
        }
    }
    None
}

// ── TTS link: persistent Aura-2 WS; Speak/Flush/Clear commands in, PCM
//    frames pushed into the playback ring; reports first-audio per turn ──

enum TtsCmd {
    Speak {
        text: String,
        /// Present only on a turn's FIRST sentence — arms the first-audio
        /// latency waiter. Later sentences must not re-arm it or every
        /// binary frame after them would log a bogus extra FirstAudio.
        first: Option<(Instant, mpsc::UnboundedSender<Stage>)>,
    },
    Flush,
    Clear,
}

struct TtsLink {
    text_tx: mpsc::UnboundedSender<TtsCmd>,
}

impl TtsLink {
    async fn connect(token: &str, voice: &str) -> Result<Self> {
        // populated lazily by the playback starter (set below via OnceLock)
        let url = format!(
            "wss://api.deepgram.com/v1/speak?model={voice}&encoding=linear16&sample_rate={TTS_SAMPLE_RATE}"
        );
        let request = Request::builder()
            .uri(&url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Sec-WebSocket-Key", tungstenite::handshake::client::generate_key())
            .header("Sec-WebSocket-Version", "13")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Host", "api.deepgram.com")
            .body(())?;
        let (ws, _) = tokio_tungstenite::connect_async(request)
            .await
            .context("speak WS")?;
        let (mut sink, mut source) = ws.split();
        let (text_tx, mut text_rx) = mpsc::unbounded_channel::<TtsCmd>();

        // command pump
        tokio::spawn(async move {
            // waiting_first: the (t_commit, stage_tx) of the turn whose first
            // audio frame hasn't arrived yet — handed to the reader via channel
            while let Some(cmd) = text_rx.recv().await {
                match cmd {
                    TtsCmd::Speak { text, first } => {
                        if let Some(waiter) = first {
                            let _ = FIRST_AUDIO_WAITER
                                .get_or_init(Default::default)
                                .lock()
                                .unwrap()
                                .replace(waiter);
                        }
                        remember_played(&text);
                        let msg = serde_json::json!({"type":"Speak","text": text}).to_string();
                        if sink.send(Message::Text(msg)).await.is_err() { break; }
                        if sink.send(Message::Text(r#"{"type":"Flush"}"#.into())).await.is_err() { break; }
                    }
                    TtsCmd::Flush => {
                        let _ = sink.send(Message::Text(r#"{"type":"Flush"}"#.into())).await;
                    }
                    TtsCmd::Clear => {
                        let _ = sink.send(Message::Text(r#"{"type":"Clear"}"#.into())).await;
                        FIRST_AUDIO_WAITER.get_or_init(Default::default).lock().unwrap().take();
                    }
                }
            }
        });

        // audio reader → playback ring
        tokio::spawn(async move {
            while let Some(Ok(msg)) = source.next().await {
                match msg {
                    Message::Binary(bytes) => {
                        if let Some((t_commit, stage_tx)) = FIRST_AUDIO_WAITER
                            .get_or_init(Default::default)
                            .lock()
                            .unwrap()
                            .take()
                        {
                            let _ = stage_tx.send(Stage::FirstAudio(t_commit.elapsed().as_millis()));
                        }
                        let samples: Vec<f32> = bytes
                            .chunks_exact(2)
                            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / i16::MAX as f32)
                            .collect();
                        if let Some(ring) = PLAYBACK_RING.get() {
                            ring.lock().unwrap().extend(samples);
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        });

        Ok(Self { text_tx })
    }
}

// Spike-grade shared state between the TTS reader and playback: a global
// ring + first-audio waiter avoids threading Arcs through the WS tasks.
static PLAYBACK_RING: std::sync::OnceLock<Arc<Mutex<VecDeque<f32>>>> = std::sync::OnceLock::new();
#[allow(clippy::type_complexity)]
static FIRST_AUDIO_WAITER: std::sync::OnceLock<
    Mutex<Option<(Instant, mpsc::UnboundedSender<Stage>)>>,
> = std::sync::OnceLock::new();
/// Instantaneous RMS of what the speakers are playing (f32 bits) —
/// diagnostic for barge-in tuning and the future dominance gate.
static PLAYBACK_RMS: AtomicU32 = AtomicU32::new(0);
/// Decayed peaks (~1s memory): "how loud has the mic / playback been
/// recently". Run 2 proved the dominance gate on these separates real
/// speech from ASR-garbled echo perfectly: bad barges showed mic ~0.001-
/// 0.002 vs playback 0.01-0.08; legit barges showed mic ≥ playback.
static MIC_PEAK: AtomicU32 = AtomicU32::new(0);
static PLAYBACK_PEAK: AtomicU32 = AtomicU32::new(0);

/// Decayed-peak update: peak decays a little every audio callback/chunk
/// (~10-100ms cadence) and snaps up to the current level.
fn decay_peak(peak: &AtomicU32, current: f32) {
    let old = f32::from_bits(peak.load(Ordering::Relaxed));
    peak.store((old * 0.97).max(current).to_bits(), Ordering::Relaxed);
}

/// Barge admission: recent mic energy must be at least half of what the
/// speakers are putting out (instantaneous, floored by 30% of the recent
/// playback peak so inter-word dips don't open the gate to echo).
fn mic_dominates_playback() -> (bool, f32, f32) {
    let mic = f32::from_bits(MIC_PEAK.load(Ordering::Relaxed));
    let pb_inst = f32::from_bits(PLAYBACK_RMS.load(Ordering::Relaxed));
    let pb_peak = f32::from_bits(PLAYBACK_PEAK.load(Ordering::Relaxed));
    let pb_eff = pb_inst.max(0.3 * pb_peak).max(1e-4);
    (mic >= 0.5 * pb_eff, mic, pb_eff)
}
/// Token sets of recently played counterpart sentences, for the echo drop.
#[allow(clippy::type_complexity)]
static PLAYED_TEXT: std::sync::OnceLock<Mutex<VecDeque<(Instant, HashSet<String>)>>> =
    std::sync::OnceLock::new();

/// Run 6: a long reply is still PLAYING when a 20s window (anchored at
/// enqueue time — all sentences enqueue within ~2s of generation) expires,
/// so its tail echo leaked through, committed as a user turn, and even
/// self-barged the reply's last words. 45s covers the longest replies.
/// Spike-grade: the real build anchors echo suppression to per-sentence
/// playback time, which it gets for free from injection-at-playback-start.
const ECHO_WINDOW: Duration = Duration::from_secs(45);
const ECHO_OVERLAP: f32 = 0.7;

fn norm_tokens(s: &str) -> HashSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect()
}

fn remember_played(text: &str) {
    let mut q = PLAYED_TEXT.get_or_init(Default::default).lock().unwrap();
    q.push_back((Instant::now(), norm_tokens(text)));
    while q.front().is_some_and(|(t, _)| t.elapsed() > ECHO_WINDOW) {
        q.pop_front();
    }
}

/// True when a mic transcript is (mostly) our own recently played TTS:
/// ≥70% of its tokens appear in one recently played sentence. Same
/// tradeoff as the live path's EchoGuard — a user genuinely parroting the
/// counterpart verbatim gets dropped too; acceptable.
fn is_played_echo(transcript: &str) -> bool {
    let toks = norm_tokens(transcript);
    // Min 3 tokens: run 2 showed 2-token snippets false-drop real speech
    // ("You are" matched a played sentence). Short echo fragments that now
    // slip through are still stopped by the RMS dominance gate.
    if toks.len() < 3 {
        return false;
    }
    let q = PLAYED_TEXT.get_or_init(Default::default).lock().unwrap();
    q.iter().any(|(when, played)| {
        when.elapsed() <= ECHO_WINDOW && {
            let overlap = toks.iter().filter(|t| played.contains(*t)).count();
            overlap as f32 / toks.len() as f32 >= ECHO_OVERLAP
        }
    })
}

/// Playback thread: owns the cpal stream (streams aren't reliably Send, so
/// build/drop stays on one thread) and rebuilds it whenever the default
/// output device changes — headphones plugged in mid-session take over
/// within ~a second.
fn spawn_output_thread(ring: Arc<Mutex<VecDeque<f32>>>, speaking: Arc<AtomicBool>) {
    let _ = PLAYBACK_RING.set(Arc::clone(&ring));
    std::thread::spawn(move || {
        let mut current_name = String::new();
        let mut stream: Option<cpal::Stream> = None;
        loop {
            let host = cpal::default_host();
            if let Some(device) = host.default_output_device() {
                let name = device.name().unwrap_or_default();
                if stream.is_none() || name != current_name {
                    stream = None; // drop the old stream first
                    match build_output_stream(&device, Arc::clone(&ring), Arc::clone(&speaking)) {
                        Ok(s) => {
                            println!("playback device → {name}");
                            stream = Some(s);
                            current_name = name;
                        }
                        Err(e) => eprintln!("output stream rebuild failed on {name}: {e:#}"),
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    });
}

/// Build the output stream on a specific device; drains the shared ring,
/// resampling 16 kHz mono → device rate/channels.
fn build_output_stream(
    device: &cpal::Device,
    ring: Arc<Mutex<VecDeque<f32>>>,
    speaking: Arc<AtomicBool>,
) -> Result<cpal::Stream> {
    let config = device.default_output_config().context("output config")?;
    let rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    println!(
        "playback: {} @ {rate} Hz × {channels}ch",
        device.name().unwrap_or_default()
    );

    // Per-callback: pull however many source samples the device period
    // needs, resample, fan out to channels. Silence when the ring is dry.
    let stream = device.build_output_stream(
        &config.into(),
        move |out: &mut [f32], _| {
            let frames = out.len() / channels;
            let need_src = (frames as u64 * TTS_SAMPLE_RATE as u64 / rate as u64) as usize + 2;
            let src: Vec<f32> = {
                let mut r = ring.lock().unwrap();
                let n = need_src.min(r.len());
                r.drain(..n).collect()
            };
            if src.is_empty() {
                out.fill(0.0);
                speaking.store(false, Ordering::Relaxed);
                PLAYBACK_RMS.store(0f32.to_bits(), Ordering::Relaxed);
                return;
            }
            speaking.store(true, Ordering::Relaxed);
            let sq: f32 = src.iter().map(|s| s * s).sum::<f32>() / src.len() as f32;
            let rms = sq.sqrt();
            PLAYBACK_RMS.store(rms.to_bits(), Ordering::Relaxed);
            decay_peak(&PLAYBACK_PEAK, rms);
            let up = resample_linear(&src, TTS_SAMPLE_RATE, rate);
            for (i, frame) in out.chunks_mut(channels).enumerate() {
                let s = up.get(i).copied().unwrap_or(0.0);
                for c in frame.iter_mut() {
                    *c = s;
                }
            }
        },
        |e| eprintln!("output stream error: {e}"),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accum(parts: &[&str]) -> TurnAccum {
        let mut t = TurnAccum::default();
        for p in parts {
            t.push(p);
        }
        t
    }

    /// Run 5, opening: "…questions as we go along, of course. Does that
    /// work?" arrived as plain finals + UtteranceEnd — never a
    /// speech_final. The old engine never armed and the user got 13s of
    /// dead air. UtteranceEnd must arm the gate.
    #[test]
    fn utterance_end_arms_commit() {
        let mut gate = TurnGate::default();
        gate.on_speech(); // final arrived
        assert!(gate.deadline(true, 1100, 2200).is_none(), "unarmed → no deadline");
        gate.arm(); // UtteranceEnd
        let d = gate.deadline(true, 1100, 2200).expect("armed → deadline");
        assert!(d <= Instant::now() + Duration::from_millis(1100));
    }

    /// Run 5's killer bug: empty keep-alive results reset the old
    /// per-iteration grace timer so commits never fired. The gate's
    /// deadline is anchored to last speech and NOTHING else — recomputing
    /// it (as the loop does every iteration) must not move it.
    #[test]
    fn deadline_is_stable_across_recomputation() {
        let mut gate = TurnGate::default();
        gate.on_speech();
        gate.arm();
        let d1 = gate.deadline(true, 1100, 2200).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        // loop iterations recompute; empty events never touch the gate
        let d2 = gate.deadline(true, 1100, 2200).unwrap();
        assert_eq!(d1, d2, "deadline moved without new speech");
    }

    /// A continuation interim during the quiet window pushes the deadline
    /// out (run 5: 'First Round Capital.' + hallucinated period, then
    /// 'Team member…' arriving ~1s later must extend, not collide).
    #[test]
    fn continuation_speech_extends_deadline() {
        let mut gate = TurnGate::default();
        gate.on_speech();
        gate.arm();
        let d1 = gate.deadline(true, 1100, 2200).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        gate.on_speech(); // continuation interim
        let d2 = gate.deadline(true, 1100, 2200).unwrap();
        assert!(d2 > d1, "continuation must extend the deadline");
    }

    #[test]
    fn incomplete_turns_wait_longer() {
        let mut gate = TurnGate::default();
        gate.on_speech();
        gate.arm();
        let complete = gate.deadline(true, 1100, 2200).unwrap();
        let incomplete = gate.deadline(false, 1100, 2200).unwrap();
        assert!(incomplete > complete);
    }

    /// Run 4's fragments — every premature commit had a non-terminal
    /// ending; the completeness check must catch all of them, and pass
    /// genuinely finished turns.
    #[test]
    fn completeness_heuristic_on_run4_fragments() {
        for frag in [
            "But that's not really the natural way that",
            "uses real time coaching",
            "So the real time coaching helps",
            "an AI application for founders that",
            "Pitch practice,",
        ] {
            assert!(!accum(&[frag]).looks_complete(), "should read incomplete: {frag}");
        }
        for done in [
            "Does that work?",
            "We have about, ten users right now.",
            "No. They're all beta users right now.",
        ] {
            assert!(accum(&[done]).looks_complete(), "should read complete: {done}");
        }
        // Deepgram's hallucinated period on a connective still reads
        // incomplete thanks to the trailing-word check.
        assert!(!accum(&["and then we can open it up to."]).looks_complete());
    }

    #[test]
    fn listening_noise_lexicon() {
        assert!(is_listening_noise("Yeah."));
        assert!(is_listening_noise("Okay. Got it."));
        // Run 4: real reactions must NOT be swallowed.
        assert!(!is_listening_noise("Why?"));
        assert!(!is_listening_noise("Again?"));
        assert!(!is_listening_noise("Stop it."));
    }
}
