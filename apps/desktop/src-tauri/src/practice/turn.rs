//! Turn-taking logic for practice sessions — WHEN a user turn commits,
//! WHAT counts as a backchannel, and WHICH mic transcripts are our own
//! TTS echo. All of it is pure state, ported from the Pass-0 spike where
//! it was earned across six dogfood runs (the `fix(spike):` commits on
//! feat/practice-spikes carry the run-by-run evidence); the tests replay
//! the recorded failure patterns from those runs. Don't redesign pieces
//! of this without offline validation against recorded event logs first
//! — spike run 5 proved that live re-testing burns tester patience fast.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Quiet window before committing a turn that reads FINISHED. Must
/// outlast Deepgram's ~1s interim cadence, or a hallucinated
/// mid-sentence period commits under a continuing voice (run 5).
pub const COMPLETE_QUIET_MS: u64 = 1_100;

/// Quiet window for turns that trail off mid-thought. Run 4's
/// product-killing failure: thinking pauses mid-pitch committed
/// fragments at ~600ms and the counterpart audibly answered every one.
pub const INCOMPLETE_QUIET_MS: u64 = 2_200;

/// Decides WHEN an accumulated turn commits. Two inputs matter: real
/// speech activity (anchors the quiet window) and an end-of-speech arm
/// signal (speech_final OR UtteranceEnd — run 5 showed speech_final
/// alone is unreliable). Empty keep-alive results are filtered upstream
/// (see `DgTurnEvent`) so they structurally can't touch this.
#[derive(Default)]
pub struct TurnGate {
    last_speech_at: Option<Instant>,
    armed: bool,
}

impl TurnGate {
    pub fn on_speech(&mut self) {
        self.last_speech_at = Some(Instant::now());
    }

    pub fn arm(&mut self) {
        self.armed = true;
        if self.last_speech_at.is_none() {
            self.last_speech_at = Some(Instant::now());
        }
    }

    pub fn reset(&mut self) {
        self.armed = false;
        self.last_speech_at = None;
    }

    /// Commit is due `quiet_ms` after the LAST speech activity — so a
    /// continuation interim automatically pushes the deadline out, and
    /// nothing else can. Run 5's killer bug was a per-iteration grace
    /// timer that anything could reset.
    pub fn deadline(&self, complete: bool, complete_ms: u64, incomplete_ms: u64) -> Option<Instant> {
        if !self.armed {
            return None;
        }
        let quiet = if complete { complete_ms } else { incomplete_ms };
        self.last_speech_at.map(|t| t + Duration::from_millis(quiet))
    }
}

/// Accumulates finals for the current user turn between commits.
#[derive(Default)]
pub struct TurnAccum {
    parts: Vec<String>,
}

impl TurnAccum {
    pub fn push(&mut self, t: &str) {
        self.parts.push(t.to_string());
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn take(&mut self) -> String {
        let s = self.parts.join(" ");
        self.parts.clear();
        s
    }

    /// Does the accumulated turn read as a finished thought? Terminal
    /// punctuation on the last final, and the last word isn't a
    /// connective Deepgram sometimes punctuates anyway. Cheap lexical
    /// stand-in for semantic endpointing — it caught every premature
    /// commit in spike run 4 ("…for founders that", "uses real time
    /// coaching", …).
    pub fn looks_complete(&self) -> bool {
        let Some(last) = self.parts.last() else {
            return true;
        };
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

/// Pure listening noises — droppable as turn commits while counterpart
/// audio plays. Anything else short ("Why?", "Stop it.") is real
/// content: run 4 showed a ≤2-word rule swallows real reactions.
pub fn is_listening_noise(text: &str) -> bool {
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

/// Sentences remembered from the moment their audio STARTS PLAYING, so
/// mic transcripts of our own TTS can be dropped before they contaminate
/// the user's turn or barge the counterpart (echo-ladder layer 2 — we
/// know exactly what text is coming out of the speakers). Anchoring at
/// playback start (not synthesis-enqueue) is what lets a short window
/// cover arbitrarily long replies — the spike had to widen its
/// enqueue-anchored window to 45s; per-sentence playback anchoring gets
/// the same coverage from 20s.
pub struct PlayedText {
    window: Duration,
    recent: VecDeque<(Instant, HashSet<String>)>,
}

const ECHO_OVERLAP: f32 = 0.7;
/// Min tokens before echo matching: spike run 2 showed 2-token snippets
/// false-drop real speech ("You are" matched a played sentence). Short
/// echo fragments that slip through can't BARGE (the RMS dominance gate
/// stops that), and if one leaks into a committed turn the counterpart's
/// [PASS] policy absorbs it — observed working in spike run 6.
const ECHO_MIN_TOKENS: usize = 3;

impl Default for PlayedText {
    fn default() -> Self {
        Self {
            window: Duration::from_secs(20),
            recent: VecDeque::new(),
        }
    }
}

fn norm_tokens(s: &str) -> HashSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect()
}

impl PlayedText {
    /// Record a sentence at the moment its playback starts.
    pub fn remember(&mut self, text: &str) {
        self.remember_at(text, Instant::now());
    }

    fn remember_at(&mut self, text: &str, when: Instant) {
        self.recent.push_back((when, norm_tokens(text)));
        let window = self.window;
        while self
            .recent
            .front()
            .is_some_and(|(t, _)| t.elapsed() > window)
        {
            self.recent.pop_front();
        }
    }

    /// True when a mic transcript is (mostly) our own recently played
    /// TTS: ≥70% of its tokens appear in one recently played sentence.
    /// Same tradeoff as the live path's EchoGuard — a user genuinely
    /// parroting the counterpart verbatim gets dropped too; acceptable.
    pub fn is_echo(&self, transcript: &str) -> bool {
        let toks = norm_tokens(transcript);
        if toks.len() < ECHO_MIN_TOKENS {
            return false;
        }
        self.recent.iter().any(|(when, played)| {
            when.elapsed() <= self.window && {
                let overlap = toks.iter().filter(|t| played.contains(*t)).count();
                overlap as f32 / toks.len() as f32 >= ECHO_OVERLAP
            }
        })
    }
}

/// Mic/playback energy shared between the mic pump, the playback output
/// callback, and the engine. Run 2's finding: ASR-garbled echo evades
/// the text filter but is unmistakable in energy — echoed "speech"
/// leaves the mic nearly silent (0.0002–0.0024 RMS) while playback runs
/// 0.0076–0.076; legitimate speech shows mic ≥ playback.
///
/// Two views, for two different questions:
/// - decayed peaks (instantaneous) → barge admission WHILE audio plays;
/// - time-stamped history → echo decisions, which must compare energies
///   AT THE TIME THE WORDS WERE SPOKEN. Test 2: short sentences finish
///   playing before their echo transcript arrives (~1–2s ASR lag), so an
///   instantaneous check saw decayed playback and kept the echo ("Yeah.
///   I'm an AI." landed as a founder turn and the counterpart answered
///   its own voice).
#[derive(Default)]
pub struct Levels {
    mic_peak: AtomicU32,
    playback_rms: AtomicU32,
    playback_peak: AtomicU32,
    /// (session-clock seconds, rms) samples, pruned to ~20s.
    mic_history: std::sync::Mutex<VecDeque<(f64, f32)>>,
    playback_history: std::sync::Mutex<VecDeque<(f64, f32)>>,
}

const LEVEL_HISTORY_SECS: f64 = 20.0;

/// Decayed-peak update: decays a little every audio callback/chunk
/// (~10–100ms cadence) and snaps up to the current level.
fn decay_peak(peak: &AtomicU32, current: f32) {
    let old = f32::from_bits(peak.load(Ordering::Relaxed));
    peak.store((old * 0.97).max(current).to_bits(), Ordering::Relaxed);
}

fn push_history(history: &std::sync::Mutex<VecDeque<(f64, f32)>>, t: f64, rms: f32) {
    let mut h = history.lock().expect("level history poisoned");
    h.push_back((t, rms));
    while h.front().is_some_and(|(t0, _)| t - t0 > LEVEL_HISTORY_SECS) {
        h.pop_front();
    }
}

fn peak_in_window(
    history: &std::sync::Mutex<VecDeque<(f64, f32)>>,
    t0: f64,
    t1: f64,
) -> f32 {
    history
        .lock()
        .expect("level history poisoned")
        .iter()
        .filter(|(t, _)| *t >= t0 && *t <= t1)
        .map(|(_, rms)| *rms)
        .fold(0.0, f32::max)
}

impl Levels {
    pub fn note_mic(&self, t: f64, rms: f32) {
        decay_peak(&self.mic_peak, rms);
        push_history(&self.mic_history, t, rms);
    }

    pub fn note_playback(&self, t: f64, rms: f32) {
        self.playback_rms.store(rms.to_bits(), Ordering::Relaxed);
        decay_peak(&self.playback_peak, rms);
        push_history(&self.playback_history, t, rms);
    }

    pub fn note_playback_idle(&self) {
        self.playback_rms.store(0f32.to_bits(), Ordering::Relaxed);
    }

    /// Barge admission: recent mic energy must be at least half of what
    /// the speakers are putting out (instantaneous, floored by 30% of the
    /// recent playback peak so inter-word dips don't open the gate to
    /// echo). Returns `(dominates, mic_peak, effective_playback)` so
    /// suppressions can be logged with their evidence.
    pub fn mic_dominates_playback(&self) -> (bool, f32, f32) {
        let mic = f32::from_bits(self.mic_peak.load(Ordering::Relaxed));
        let pb_inst = f32::from_bits(self.playback_rms.load(Ordering::Relaxed));
        let pb_peak = f32::from_bits(self.playback_peak.load(Ordering::Relaxed));
        let pb_eff = pb_inst.max(0.3 * pb_peak).max(1e-4);
        (mic >= 0.5 * pb_eff, mic, pb_eff)
    }

    /// Echo decision: was the mic actually louder than playback DURING
    /// the utterance's own time window? Windows are padded for the
    /// mic-clock vs Deepgram-clock skew, and the playback window starts
    /// earlier because echo lags the audio that caused it. No playback
    /// in the window ⇒ nothing to echo ⇒ the speech is real.
    pub fn mic_dominated_during(&self, t_start: f64, t_end: f64) -> (bool, f32, f32) {
        let mic = peak_in_window(&self.mic_history, t_start - 0.3, t_end + 0.3);
        let pb = peak_in_window(&self.playback_history, t_start - 0.7, t_end + 0.3);
        let pb_eff = pb.max(1e-4);
        (mic >= 0.5 * pb_eff, mic, pb_eff)
    }
}

/// Per-session behavioral counters, read at stop for the (minimal Pass-1)
/// `practice_session_ended` telemetry. Numbers only — no content.
#[derive(Default)]
pub struct Counters {
    pub counterpart_turns: AtomicU32,
    pub passes: AtomicU32,
    pub barge_ins: AtomicU32,
    pub echo_drops: AtomicU32,
    pub tts_chars: AtomicU32,
    /// Commit→first-audio per counterpart reply, for the p50/p95 gate.
    pub latencies_ms: std::sync::Mutex<Vec<u32>>,
}

impl Counters {
    pub fn latency_percentiles(&self) -> (Option<u32>, Option<u32>) {
        let mut l = self
            .latencies_ms
            .lock()
            .expect("latency mutex poisoned")
            .clone();
        if l.is_empty() {
            return (None, None);
        }
        l.sort_unstable();
        let at = |q: f64| l[((l.len() - 1) as f64 * q) as usize];
        (Some(at(0.5)), Some(at(0.95)))
    }
}

/// Maps sentence-ids to their text between synthesis dispatch and
/// playback start, where injection happens.
#[derive(Default)]
pub struct PendingSentences {
    map: HashMap<u64, String>,
}

impl PendingSentences {
    pub fn insert(&mut self, id: u64, text: String) {
        self.map.insert(id, text);
    }

    pub fn take(&mut self, id: u64) -> Option<String> {
        self.map.remove(&id)
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Barge-in / preempt: queued-but-unplayed sentences must never be
    /// injected — they were never audible.
    pub fn clear(&mut self) {
        self.map.clear();
    }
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
        assert!(
            gate.deadline(true, 1100, 2200).is_none(),
            "unarmed → no deadline"
        );
        gate.arm(); // UtteranceEnd
        let d = gate.deadline(true, 1100, 2200).expect("armed → deadline");
        assert!(d <= Instant::now() + Duration::from_millis(1100));
    }

    /// Run 5's killer bug: empty keep-alive results reset the old
    /// per-iteration grace timer so commits never fired. The gate's
    /// deadline is anchored to last speech and NOTHING else — recomputing
    /// it (as the engine loop does every iteration) must not move it.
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

    // ── Echo tracking (ported behavior from the spike's PLAYED_TEXT) ──

    #[test]
    fn played_text_matches_own_tts_but_not_real_speech() {
        let mut played = PlayedText::default();
        played.remember("Let me stop you there — what does the churn number actually look like?");
        // ASR'd echo of that sentence (verbatim-ish) is dropped…
        assert!(played.is_echo("what does the churn number actually look like"));
        // …but genuinely different speech is not.
        assert!(!played.is_echo("we have three paying customers on annual contracts"));
        // Short fragments never text-match (RMS dominance covers them).
        assert!(!played.is_echo("you are"));
    }

    #[test]
    fn played_text_expires_outside_window() {
        let mut played = PlayedText {
            window: Duration::from_millis(10),
            ..Default::default()
        };
        played.remember("this sentence will age out of the echo window quickly");
        std::thread::sleep(Duration::from_millis(30));
        assert!(!played.is_echo("this sentence will age out of the echo window quickly"));
    }

    // ── RMS dominance (run-2/3 field data shape) ──

    #[test]
    fn dominance_gate_separates_echo_from_real_speech() {
        let levels = Levels::default();
        // Playback loud, mic nearly silent → echo shape (run 2's data:
        // mic 0.0002–0.0024 vs playback 0.0076–0.076). Suppress.
        levels.note_playback(1.0, 0.05);
        levels.note_mic(1.0, 0.001);
        let (dominates, _, _) = levels.mic_dominates_playback();
        assert!(!dominates, "near-silent mic must not barge");
        // Real speech over playback: mic at least comparable. Admit.
        levels.note_mic(1.1, 0.06);
        let (dominates, _, _) = levels.mic_dominates_playback();
        assert!(dominates, "loud mic over playback must barge");
    }

    #[test]
    fn dominance_gate_floors_on_recent_playback_peak() {
        let levels = Levels::default();
        // A loud playback peak, then an inter-word dip to near-zero
        // instantaneous RMS: the 30%-of-peak floor keeps quiet echo out.
        levels.note_playback(1.0, 0.08);
        levels.note_playback(1.1, 0.001);
        levels.note_mic(1.1, 0.002);
        let (dominates, _, pb_eff) = levels.mic_dominates_playback();
        assert!(pb_eff > 0.01, "effective playback must be floored by the peak");
        assert!(!dominates);
    }

    /// Test 2's speakers leak: "Yeah, I'm an AI practice counterpart."
    /// finished playing at ~t=3.5; its echo transcript arrived at
    /// t≈5 with word timestamps [2.8, 3.4]. An instantaneous check at
    /// arrival time sees decayed playback and keeps the echo; the
    /// time-aligned check sees the playback that was live DURING those
    /// words and drops it.
    #[test]
    fn echo_dominance_is_time_aligned_not_arrival_time() {
        let levels = Levels::default();
        // Sentence plays t=1.0..3.5 at healthy level; mic hears only its
        // faint echo the whole way through.
        for i in 0..25 {
            let t = 1.0 + i as f64 * 0.1;
            levels.note_playback(t, 0.05);
            levels.note_mic(t, 0.002);
        }
        // Echo transcript with word timings inside the playback window.
        let (dominates, mic, pb) = levels.mic_dominated_during(2.8, 3.4);
        assert!(!dominates, "echo must not dominate (mic {mic} vs pb {pb})");

        // The user's real repeat-back AFTER playback ended: loud mic at
        // t=5.5..6.5, no playback in that window → real speech, kept.
        for i in 0..10 {
            let t = 5.5 + i as f64 * 0.1;
            levels.note_mic(t, 0.03);
        }
        let (dominates, _, _) = levels.mic_dominated_during(5.5, 6.5);
        assert!(dominates, "repeat-back with no concurrent playback must be kept");
    }

    #[test]
    fn latency_percentiles_from_counters() {
        let c = Counters::default();
        assert_eq!(c.latency_percentiles(), (None, None));
        c.latencies_ms
            .lock()
            .unwrap()
            .extend([800u32, 900, 1000, 1100, 2000]);
        let (p50, p95) = c.latency_percentiles();
        // Floor-index percentiles — the same formula the spike harness
        // reported S1 numbers with, kept so runs stay comparable.
        assert_eq!(p50, Some(1000));
        assert_eq!(p95, Some(1100));
    }
}
