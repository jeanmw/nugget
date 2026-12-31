use std::collections::{HashMap, VecDeque};
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};
use tauri_plugin_notification::{NotificationExt, PermissionState};
use tokio::sync::{watch, Mutex};

use crate::audio::file_source;
use crate::audio::{AudioChannel, AudioLayout, AudioSource, PlatformAudioSource};
use crate::audit::{self, MethodologyAudit};
use crate::backend;
use crate::coach::coach_loop::{self, Nudge, NudgeMsg, SpeakerStats, TranscriptBuffer};
use crate::coach::guidance::{self, GuidanceCard};
use crate::store::settings as settings_mod;
use crate::store::{self, Store};
use crate::telemetry::{self, events as tel, TelemetryClient};
use crate::transcribe::deepgram::{self, ChannelLayout, DeepgramStream};
use crate::transcribe::speechmatics::{self, Chan, SpeechmaticsStream};
use crate::transcribe::SpeakerId;

/// Pull the telemetry client out of Tauri state. Returns `None` only in
/// tests / contexts where the app didn't manage one — production paths
/// always have it set in `lib.rs::run`.
fn telemetry_client(app: &tauri::AppHandle) -> Option<Arc<TelemetryClient>> {
    app.try_state::<Arc<TelemetryClient>>()
        .map(|s| Arc::clone(&*s))
}

/// Map a parsed session mode to its telemetry tag pair. The custom-mode
/// id is the opaque `cm_…` identifier — never the user-authored name —
/// so the no-content invariant on the [`telemetry::Event`] enum holds.
fn mode_telemetry(mode: &crate::coach::SessionMode) -> (tel::SessionModeKind, Option<String>) {
    use crate::coach::{BuiltinMode, SessionMode};
    match mode {
        SessionMode::Builtin(BuiltinMode::Discovery) => (tel::SessionModeKind::Discovery, None),
        SessionMode::Builtin(BuiltinMode::Sales) => (tel::SessionModeKind::Sales, None),
        SessionMode::Builtin(BuiltinMode::Fundraising) => (tel::SessionModeKind::Fundraising, None),
        SessionMode::Builtin(BuiltinMode::General) => (tel::SessionModeKind::General, None),
        SessionMode::Custom(id) => (tel::SessionModeKind::Custom, Some(id.clone())),
    }
}

/// Default title for a fresh session — dated so the Home list and
/// export filenames aren't all "Untitled session". Local timezone so
/// the clock-time matches what the user just saw on their wall clock.
/// Users can rename from the Session header at any time.
fn default_session_title(now_local: chrono::DateTime<chrono::Local>) -> String {
    now_local.format("%b %-d, %Y · %-I:%M %p").to_string()
}

/// Trim, drop empties, cap per-item at 300 chars and total count at 30.
/// The UI doesn't strictly enforce these, so the backend does. The count
/// cap is mirrored by `MAX_AGENDA_QUESTIONS` in the planner (Plan.tsx);
/// keep the two in sync so the UI never accepts questions the backend drops.
fn sanitize_call_plan(plan: Option<Vec<String>>) -> Vec<String> {
    plan.unwrap_or_default()
        .into_iter()
        .map(|q| q.trim().chars().take(300).collect::<String>())
        .filter(|q| !q.is_empty())
        .take(30)
        .collect()
}

/// Synchronous helper used by session starts and audit spawns. Reads
/// settings.json from the app data dir (falls back to defaults if the
/// file doesn't exist yet — first-run case). Call from inside a
/// `spawn_blocking` closure or on the main thread; it never blocks long.
fn load_settings_sync(app: &tauri::AppHandle) -> settings_mod::Settings {
    let data_dir = match app.path().app_data_dir() {
        Ok(d) => d,
        Err(_) => return settings_mod::Settings::default(),
    };
    settings_mod::load_or_default(data_dir).unwrap_or_default()
}

/// Stable anonymous install_id from settings.json. Used as the only
/// identifier on backend-proxy and telemetry calls — keying by install
/// rather than user keeps us anonymous-by-default.
fn install_id(app: &tauri::AppHandle) -> String {
    load_settings_sync(app)
        .privacy
        .install_id
        .unwrap_or_default()
}

/// Synchronous helper for the runtime mode selector — reads the
/// saved CustomMode by id from the local cache file. Cache is kept
/// fresh by `list_custom_modes` / `save_custom_mode` write-throughs;
/// we deliberately don't hit the backend here because (a) the mode
/// picker has already paid the network cost moments before, and
/// (b) a session-start RTT against a slow backend would block the
/// user from recording. If the cache is stale or missing the mode,
/// caller logs a warning and falls back to the discovery defaults.
pub(crate) fn load_custom_mode_sync(
    app: &tauri::AppHandle,
    id: &str,
) -> Option<crate::coach::custom_mode::CustomMode> {
    let data_dir = app.path().app_data_dir().ok()?;
    match store::custom_modes::load_by_id(&data_dir, id) {
        Ok(mode) => mode,
        Err(e) => {
            tracing::warn!(mode_id = %id, error = %e, "failed to load custom mode");
            None
        }
    }
}

/// Resolve the `(user_label, counterpart_label)` transcript tokens for a
/// session. Built-ins use their fixed mapping; custom modes use their own
/// labels, falling back to the historical FOUNDER/PROSPECT when a mode
/// predates seat labels or can't be loaded.
pub(crate) fn resolve_seat_labels(
    app: &tauri::AppHandle,
    mode: &crate::coach::SessionMode,
) -> (String, String) {
    use crate::coach::SessionMode;
    match mode {
        SessionMode::Builtin(b) => {
            let (u, c) = b.seat_labels();
            (u.to_string(), c.to_string())
        }
        SessionMode::Custom(id) => load_custom_mode_sync(app, id)
            .map(|cm| {
                (
                    cm.user_label_or_default().to_string(),
                    cm.counterpart_label_or_default().to_string(),
                )
            })
            .unwrap_or_else(|| ("FOUNDER".to_string(), "PROSPECT".to_string())),
    }
}

/// Validate that a `mode` string from the frontend resolves to a known
/// builtin or to a locally-stored CustomMode. Returns the canonical wire
/// form on success. Used by `start_live_session` and `switch_session_mode`
/// so the desktop never spins up a session against a missing mode.
fn validate_mode(app: &tauri::AppHandle, mode: &str) -> Result<String, String> {
    let parsed = crate::coach::SessionMode::from_wire(mode);
    match &parsed {
        crate::coach::SessionMode::Builtin(_) => Ok(parsed.to_wire()),
        crate::coach::SessionMode::Custom(id) => {
            if load_custom_mode_sync(app, id).is_some() {
                Ok(parsed.to_wire())
            } else {
                Err(format!("custom mode '{id}' not found"))
            }
        }
    }
}

/// Pull the cached surface→model assignments out of Tauri state.
/// Refreshed (with a 60s in-memory TTL) by the cache itself; commands
/// just await it to get a current snapshot.
async fn surface_models(
    app: &tauri::AppHandle,
) -> std::collections::HashMap<String, backend::SurfaceAssignment> {
    if let Some(cache) = app.try_state::<std::sync::Arc<backend::SurfaceModelsCache>>() {
        let c = std::sync::Arc::clone(&*cache);
        return c.refresh().await;
    }
    backend::default_surface_models()
}

/// Bidirectional text dedup for Windows stereo sessions where laptop
/// speakers create two echo paths:
///
/// 1. Prospect → speakers → mic picks up acoustic echo → appears as Founder.
///    Fix: drop Founder utterances that overlap recent Prospect text.
/// 2. Founder's voice leaks into the WASAPI loopback (via Chrome's audio
///    processing pipeline) → appears as Prospect.
///    Fix: drop Prospect utterances that overlap recent Founder text.
///
/// Heuristic: word-set containment >= 0.7 within a 10s window. Proper
/// fix is Windows AEC on the eCommunications endpoint; tracked in ROADMAP.md.
struct EchoGuard {
    recent_prospect: std::collections::VecDeque<(f64, String)>,
    recent_founder: std::collections::VecDeque<(f64, String)>,
}

// Echo-dedup window. Widened from 10s: on macOS speakers the prospect's
// speaker-bleed can land on the founder channel several seconds after the
// prospect's own (cleaner) utterance, especially when the founder is also
// talking, so the matching source utterance must stay in the buffer longer.
const ECHO_WINDOW_SECS: f64 = 14.0;
// Min distinct words before we'll consider an utterance for echo matching.
// Lowered 3 -> 2: the leaked echoes on macOS speakers were largely short
// fragments ("the math", "defense tech") that the 3-word floor let through.
// 2 still avoids matching on single filler words.
const ECHO_MIN_WORDS: usize = 2;
// Single-word / two-word repeats are risky to drop globally, but the macOS
// speaker-bleed failures are usually tiny fragments landing immediately after
// the clean opposite-channel utterance ("Love" / "Love", "Them off" / "time
// off"). Keep this window tight so normal later turns still pass.
const ECHO_SHORT_FRAGMENT_WINDOW_SECS: f64 = 2.5;
// Fraction of the shorter utterance's words that must be shared to call it an
// echo. Lowered 0.7 -> 0.6: speaker-bleed re-transcribed on the mic channel is
// often ASR-mangled vs the clean source ("Monica"/"monetize", "ham"/"TAM"), so
// an exact-ish match threshold missed paraphrased echoes. 0.6 is still well
// above the ~0.2-0.3 overlap of two genuinely different conversational turns.
const ECHO_OVERLAP_THRESHOLD: f64 = 0.6;
const ECHO_SHORT_OVERLAP_THRESHOLD: f64 = 0.5;

struct AudioDebugCapture {
    wav: std::fs::File,
    jsonl: std::fs::File,
    wav_data_len: u32,
    channels: u16,
}

#[derive(Debug, Clone, Serialize)]
struct AudioDebugMetrics {
    tick: u32,
    t_sec: f64,
    mic_rms: f32,
    sys_rms: f32,
    sys_rms_ema: f32,
    gate_open: bool,
    founder_speaking: bool,
    paused: bool,
    muted: bool,
    input_device_name: Option<String>,
    output_device_name: Option<String>,
    audio_route_changed: bool,
    mic_samples_buffered: usize,
    sys_samples_buffered: usize,
    mic_starved: bool,
    sys_starved: bool,
    best_echo_corr: f32,
    best_echo_delay_ms: u32,
    mic_to_sys_rms: f32,
    signal_bleed_likely: bool,
    sustained_bleed_frames: usize,
    session_bleed_frames: usize,
    stable_delay: bool,
    cleanup_would_enable: bool,
    cleanup_active: bool,
    cleanup_delay_ms: u32,
    aec_mic_rms: Option<f32>,
}

impl AudioDebugCapture {
    fn from_env() -> Option<Self> {
        let dir = std::env::var("NUGGET_AUDIO_DEBUG_DIR").ok()?;
        let dir = PathBuf::from(dir);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            tracing::warn!(error = %e, path = %dir.display(), "failed to create audio debug dir");
            return None;
        }

        let now_ms = chrono::Utc::now().timestamp_millis();
        let prefix = format!("live-audio-{now_ms}");
        let wav_path = dir.join(format!("{prefix}-deepgram-stereo.wav"));
        let jsonl_path = dir.join(format!("{prefix}-metrics.jsonl"));

        let mut wav = match std::fs::File::create(&wav_path) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!(error = %e, path = %wav_path.display(), "failed to create audio debug WAV");
                return None;
            }
        };
        if let Err(e) = write_wav_header(&mut wav, 2, 0) {
            tracing::warn!(error = %e, path = %wav_path.display(), "failed to write audio debug WAV header");
            return None;
        }

        let jsonl = match std::fs::File::create(&jsonl_path) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!(error = %e, path = %jsonl_path.display(), "failed to create audio debug JSONL");
                return None;
            }
        };

        tracing::info!(
            wav = %wav_path.display(),
            jsonl = %jsonl_path.display(),
            "audio debug capture enabled"
        );

        Some(Self {
            wav,
            jsonl,
            wav_data_len: 0,
            channels: 2,
        })
    }

    fn write_audio(&mut self, samples: &[i16]) {
        let bytes_len = samples.len().saturating_mul(2);
        if self.wav_data_len as usize + bytes_len > u32::MAX as usize {
            return;
        }
        for sample in samples {
            if self.wav.write_all(&sample.to_le_bytes()).is_err() {
                return;
            }
        }
        self.wav_data_len += bytes_len as u32;
    }

    fn write_metrics(&mut self, metrics: &AudioDebugMetrics) {
        if serde_json::to_writer(&mut self.jsonl, metrics).is_ok() {
            let _ = self.jsonl.write_all(b"\n");
        }
    }

    fn finish(mut self) {
        if self.wav.seek(SeekFrom::Start(0)).is_ok() {
            let _ = write_wav_header(&mut self.wav, self.channels, self.wav_data_len);
        }
        let _ = self.wav.flush();
        let _ = self.jsonl.flush();
    }
}

fn write_wav_header(mut w: impl Write, channels: u16, data_len: u32) -> std::io::Result<()> {
    let sample_rate = 16_000u32;
    let bits_per_sample = 16u16;
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate * block_align as u32;
    w.write_all(b"RIFF")?;
    w.write_all(&(36u32.saturating_add(data_len)).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&bits_per_sample.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_len.to_le_bytes())?;
    Ok(())
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

fn echo_leak_estimate(mic: &[f32], sys_history: &VecDeque<f32>, frame_len: usize) -> (f32, u32) {
    const MIN_DELAY_MS: usize = 0;
    const MAX_DELAY_MS: usize = 250;
    const STEP_MS: usize = 10;
    const SAMPLES_PER_MS: usize = 16;

    if mic.len() != frame_len || sys_history.len() < frame_len {
        return (0.0, 0);
    }

    let mut best_corr = 0.0f32;
    let mut best_delay_ms = 0u32;
    for delay_ms in (MIN_DELAY_MS..=MAX_DELAY_MS).step_by(STEP_MS) {
        let delay_samples = delay_ms * SAMPLES_PER_MS;
        let Some(start) = sys_history
            .len()
            .checked_sub(frame_len.saturating_add(delay_samples))
        else {
            continue;
        };
        let corr = normalized_corr(mic, sys_history, start);
        if corr > best_corr {
            best_corr = corr;
            best_delay_ms = delay_ms as u32;
        }
    }

    (best_corr, best_delay_ms)
}

fn normalized_corr(a: &[f32], b: &VecDeque<f32>, b_start: usize) -> f32 {
    let mut dot = 0.0f32;
    let mut a_energy = 0.0f32;
    let mut b_energy = 0.0f32;
    for (i, &av) in a.iter().enumerate() {
        let bv = b.get(b_start + i).copied().unwrap_or(0.0);
        dot += av * bv;
        a_energy += av * av;
        b_energy += bv * bv;
    }
    if a_energy <= f32::EPSILON || b_energy <= f32::EPSILON {
        return 0.0;
    }
    (dot / (a_energy.sqrt() * b_energy.sqrt())).abs()
}

fn signal_bleed_likely(
    sys_rms_ema: f32,
    mic_rms: f32,
    sys_rms: f32,
    best_echo_corr: f32,
    mic_to_sys_rms: f32,
    founder_speaking: bool,
) -> bool {
    if founder_speaking || sys_rms_ema <= 0.04 || sys_rms <= 0.01 || mic_rms <= 0.002 {
        return false;
    }

    best_echo_corr >= 0.50 && (0.02..=0.80).contains(&mic_to_sys_rms)
}

fn stable_echo_delay(recent_delays: &VecDeque<u32>) -> bool {
    if recent_delays.len() < 8 {
        return false;
    }

    let mut counts = std::collections::HashMap::<u32, usize>::new();
    for &delay in recent_delays {
        // Bucket to 20ms so a real path at 220-250ms counts as stable.
        let bucket = (delay / 20) * 20;
        *counts.entry(bucket).or_default() += 1;
    }
    counts.values().copied().max().unwrap_or(0) >= 5
}

fn delayed_sys_frame(
    sys_history: &VecDeque<f32>,
    frame_len: usize,
    delay_ms: u32,
) -> Option<Vec<f32>> {
    const SAMPLES_PER_MS: usize = 16;

    let delay_samples = delay_ms as usize * SAMPLES_PER_MS;
    let start = sys_history
        .len()
        .checked_sub(frame_len.saturating_add(delay_samples))?;
    let end = start + frame_len;
    if end > sys_history.len() {
        return None;
    }

    Some((start..end).map(|i| sys_history[i]).collect())
}

fn current_default_audio_device_names() -> (Option<String>, Option<String>) {
    #[cfg(target_os = "macos")]
    {
        crate::audio::PlatformAudioSource::current_default_device_names()
    }
    #[cfg(not(target_os = "macos"))]
    {
        (None, None)
    }
}

impl EchoGuard {
    fn new() -> Self {
        Self {
            recent_prospect: std::collections::VecDeque::new(),
            recent_founder: std::collections::VecDeque::new(),
        }
    }

    fn remember_prospect(&mut self, t_end: f64, text: &str) {
        Self::push_and_expire(&mut self.recent_prospect, t_end, text);
    }

    fn remember_founder(&mut self, t_end: f64, text: &str) {
        Self::push_and_expire(&mut self.recent_founder, t_end, text);
    }

    fn push_and_expire(
        buf: &mut std::collections::VecDeque<(f64, String)>,
        t_end: f64,
        text: &str,
    ) {
        buf.push_back((t_end, text.to_string()));
        while let Some(&(front_t, _)) = buf.front() {
            if t_end - front_t > ECHO_WINDOW_SECS {
                buf.pop_front();
            } else {
                break;
            }
        }
    }

    /// Is this text an echo of a recent Prospect utterance? (drop as Founder)
    fn is_prospect_echo(&self, t_end: f64, text: &str) -> bool {
        Self::overlaps(t_end, text, &self.recent_prospect)
    }

    fn overlaps(t_end: f64, text: &str, buf: &std::collections::VecDeque<(f64, String)>) -> bool {
        let words_a = Self::word_set(text);
        if words_a.is_empty() {
            return false;
        }

        if words_a.len() < ECHO_MIN_WORDS {
            return Self::overlaps_short_fragment(t_end, &words_a, buf);
        }

        if words_a.len() <= 2 && Self::overlaps_short_fragment(t_end, &words_a, buf) {
            return true;
        }

        let threshold = if words_a.len() <= 2 {
            ECHO_SHORT_OVERLAP_THRESHOLD
        } else {
            ECHO_OVERLAP_THRESHOLD
        };
        for (_, other) in buf {
            let words_b = Self::word_set(other);
            if words_b.len() < ECHO_MIN_WORDS {
                continue;
            }
            let shared = Self::fuzzy_shared_word_count(&words_a, &words_b) as f64;
            let min_len = words_a.len().min(words_b.len()) as f64;
            if min_len > 0.0 && shared / min_len >= threshold {
                return true;
            }
        }
        false
    }

    fn overlaps_short_fragment(
        t_end: f64,
        words_a: &std::collections::HashSet<String>,
        buf: &std::collections::VecDeque<(f64, String)>,
    ) -> bool {
        if words_a.len() == 1 && words_a.iter().any(|w| Self::is_short_acknowledgement(w)) {
            return false;
        }

        for (other_t_end, other) in buf.iter().rev() {
            if (t_end - *other_t_end).abs() > ECHO_SHORT_FRAGMENT_WINDOW_SECS {
                continue;
            }
            let words_b = Self::word_set(other);
            if words_b.is_empty() {
                continue;
            }

            let shared = Self::fuzzy_shared_word_count(words_a, &words_b) as f64;
            let min_len = words_a.len().min(words_b.len()) as f64;
            if min_len > 0.0 && shared / min_len >= ECHO_SHORT_OVERLAP_THRESHOLD {
                return true;
            }
        }
        false
    }

    fn is_short_acknowledgement(word: &str) -> bool {
        matches!(
            word,
            "yeah" | "yes" | "yep" | "no" | "nope" | "ok" | "okay" | "hi" | "hello"
        )
    }

    fn fuzzy_shared_word_count(
        a: &std::collections::HashSet<String>,
        b: &std::collections::HashSet<String>,
    ) -> usize {
        a.iter()
            .filter(|wa| b.iter().any(|wb| Self::words_similar(wa, wb)))
            .count()
    }

    fn words_similar(a: &str, b: &str) -> bool {
        if a == b {
            return true;
        }
        if a.chars().next() != b.chars().next() {
            return false;
        }
        let max_len = a.chars().count().max(b.chars().count());
        if max_len < 4 {
            return false;
        }
        let allowed_distance = if max_len >= 5 { 2 } else { 1 };
        Self::edit_distance_at_most(a, b, allowed_distance)
    }

    fn edit_distance_at_most(a: &str, b: &str, max_distance: usize) -> bool {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        if a.len().abs_diff(b.len()) > max_distance {
            return false;
        }

        let mut prev: Vec<usize> = (0..=b.len()).collect();
        let mut curr = vec![0; b.len() + 1];
        for (i, ca) in a.iter().enumerate() {
            curr[0] = i + 1;
            let mut row_min = curr[0];
            for (j, cb) in b.iter().enumerate() {
                let cost = usize::from(ca != cb);
                curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
                row_min = row_min.min(curr[j + 1]);
            }
            if row_min > max_distance {
                return false;
            }
            std::mem::swap(&mut prev, &mut curr);
        }
        prev[b.len()] <= max_distance
    }

    fn word_set(text: &str) -> std::collections::HashSet<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(|w| w.to_lowercase())
            .filter(|w| !Self::is_echo_stop_word(w))
            .collect()
    }

    fn is_echo_stop_word(word: &str) -> bool {
        matches!(
            word,
            "a" | "an"
                | "and"
                | "are"
                | "as"
                | "at"
                | "be"
                | "but"
                | "by"
                | "for"
                | "from"
                | "had"
                | "has"
                | "have"
                | "he"
                | "her"
                | "here"
                | "his"
                | "i"
                | "if"
                | "in"
                | "is"
                | "it"
                | "its"
                | "like"
                | "me"
                | "my"
                | "of"
                | "on"
                | "or"
                | "our"
                | "s"
                | "she"
                | "so"
                | "that"
                | "the"
                | "their"
                | "them"
                | "this"
                | "to"
                | "was"
                | "we"
                | "were"
                | "what"
                | "when"
                | "where"
                | "who"
                | "why"
                | "with"
                | "you"
                | "your"
        )
    }
}

// ── DTOs ──────────────────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct SessionDto {
    pub id: String,
    pub title: String,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    #[serde(rename = "endedAt")]
    pub ended_at: Option<String>,
    #[serde(rename = "durationSec")]
    pub duration_sec: u64,
    #[serde(rename = "counterpartLabel")]
    pub counterpart_label: Option<String>,
    pub status: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct StartSessionParams {
    pub title: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ShareResult {
    pub url: String,
}

// ── Event payloads emitted to the frontend ────────────────────────────

#[derive(Debug, Clone, Serialize)]
struct UtteranceEvent {
    speaker: String,
    text: String,
    t_start: f64,
    t_end: f64,
    is_final: bool,
    remote_label: Option<u8>,
}

#[derive(Debug, Clone, Serialize)]
struct NudgeEvent {
    /// Persisted row id, so the frontend can dismiss/expand-track the
    /// nudge. `None` only when the DB insert failed — the nudge still
    /// surfaces, it just isn't interactable.
    id: Option<i64>,
    emoji: String,
    /// Short category prefix (1–3 words). Empty when the model omits it
    /// — the UI falls back to no prefix in that case.
    #[serde(default)]
    label: String,
    text: String,
    severity: String,
    rule: String,
    evidence_quote: String,
    t_anchor: f64,
    /// Typed-vocabulary slug (Track A); absent for General observations,
    /// lexical count-updates and legacy paths.
    nudge_type: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct SpeakerStatsEvent {
    founder_ratio: f64,
    total_seconds: f64,
}

#[derive(Debug, Clone, Serialize)]
struct GuidanceCardEvent {
    id: i64,
    kind: String,
    priority: String,
    emoji: String,
    /// Family title (same four-word vocabulary as nudges).
    label: String,
    text: String,
    #[serde(rename = "evidenceQuote")]
    evidence_quote: String,
    #[serde(rename = "tAnchor")]
    t_anchor: f64,
    #[serde(rename = "createdAt")]
    created_at: String,
}

#[derive(Debug, Clone, Serialize)]
struct AuditReadyEvent {
    session_id: String,
    audit: serde_json::Value,
}

/// Shared plumbing: spawn the guidance loop + a forwarder that persists each
/// card to the DB and emits it to the frontend. Used by both live and file
/// sessions — the side panel works the same way in either mode.
fn spawn_guidance_pipeline(
    app: &tauri::AppHandle,
    install_id: String,
    guidance_model: String,
    guidance_system_prompt: String,
    buffer_for_guidance: Arc<Mutex<TranscriptBuffer>>,
    cancel_rx_guidance: watch::Receiver<bool>,
    session_id: String,
    db: Arc<Store>,
    coach_notify: bool,
    call_state: Option<Arc<tokio::sync::RwLock<crate::coach::state::AnyCallState>>>,
    surface_gate: Arc<std::sync::Mutex<crate::coach::gate::SurfaceGate>>,
    drop_counters: Arc<crate::coach::counters::CoachDropCounters>,
    initial_cursor: usize,
    shape_enforced: bool,
) {
    let (card_tx, mut card_rx) = tokio::sync::mpsc::unbounded_channel::<GuidanceCard>();

    let buffer_for_card_masks = Arc::clone(&buffer_for_guidance);
    tokio::spawn(guidance::run_guidance_loop(
        install_id,
        guidance_model,
        guidance_system_prompt,
        buffer_for_guidance,
        card_tx,
        cancel_rx_guidance,
        call_state,
        initial_cursor,
        Arc::clone(&drop_counters),
        shape_enforced,
        Arc::clone(&surface_gate),
    ));

    let app_for_cards = app.clone();
    tokio::spawn(async move {
        // One post-call advice item per moment: at a busy close the model
        // regenerates the same dropped intent tick after tick (Pass-2.2:
        // four same-intent conversion cards inside 30s — two read as
        // not-helpful repeats in review). Near-verbatim repeats and
        // repeat conversion asks persist with the duplicate-class
        // "similar" reason instead, which the review never displays.
        // Live admission is untouched.
        const SUPPRESSED_DEDUP_WINDOW: std::time::Duration =
            std::time::Duration::from_secs(240);
        let mut recent_suppressed: Vec<(String, std::time::Instant)> = Vec::new();
        let mut last_suppressed_conversion: Option<std::time::Instant> = None;
        let mut advice_reason = |text: &str, conversion: bool, reason: &'static str| {
            if !matches!(reason, "cadence" | "phase" | "genre") {
                return reason;
            }
            let now = std::time::Instant::now();
            recent_suppressed.retain(|(_, at)| now.duration_since(*at) < SUPPRESSED_DEDUP_WINDOW);
            let dup_text = recent_suppressed.iter().any(|(t, _)| {
                crate::coach::suppress::text_similarity(t, text)
                    >= crate::coach::suppress::CONTENT_SIM_THRESHOLD
            });
            let dup_conversion = conversion
                && last_suppressed_conversion
                    .is_some_and(|at| now.duration_since(at) < SUPPRESSED_DEDUP_WINDOW);
            if dup_text || dup_conversion {
                return "similar";
            }
            recent_suppressed.push((text.to_string(), now));
            if conversion {
                last_suppressed_conversion = Some(now);
            }
            reason
        };
        while let Some(mut card) = card_rx.recv().await {
            // Family title + fixed emoji: cards speak the same four-word
            // vocabulary as nudges (Pass-2.1 — untitled cards with
            // model-chosen emoji read as broken nudges). Stamped before
            // any branch so suppressed rows carry it too.
            let family = crate::coach::nudge_type::card_family(&card.kind, &card.text);
            card.label = family.label().to_string();
            card.emoji = family.emoji().to_string();
            // Deterministic-state masks (items 4+6), mirroring the nudge
            // path: cards are content coaching, so Demo/WindDown segments
            // mask them — except a conversion-shaped card during
            // wind-down, which is the one thing that phase is FOR (and
            // which the secured guard still governs).
            let signals = { buffer_for_card_masks.lock().await.det_signals() };
            let conversion = crate::coach::phase::is_conversion_card(&card.text);
            // Anticipate cards ("They'll push on X", "They just asked Y —
            // answer it") are reflective coaching, not live interventions:
            // every such card across the 2026-07-24 dogfood was rated
            // "good post-call, not worth live attention" — predicting a
            // question the founder can't newly answer mid-call isn't
            // actionable, and the genre flooded a Q&A-heavy pitch (6 of 8
            // live items) while starving the close. Route the genre to
            // post-call advice in builtin modes; a conversion-shaped
            // anticipate card is a commit move and stays live. Custom
            // modes keep their authored guidance behavior (shape_enforced
            // is false for them).
            if crate::coach::nudge_type::card_defers_to_post_call(
                shape_enforced,
                &card.kind,
                &card.text,
            ) {
                drop_counters
                    .genre_guidance
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tracing::info!(
                    kind = %card.kind,
                    text = %card.text,
                    "genre: anticipate card routed to post-call advice"
                );
                let reason = advice_reason(&card.text, conversion, "genre");
                let _ = persist_card_row(&db, &session_id, &card, reason).await;
                continue;
            }
            let masked = match signals.phase() {
                crate::coach::phase::CallPhase::Normal => {
                    conversion && signals.commit_already_secured(card.t_anchor)
                }
                // Symmetric with the nudge path: a non-Normal phase masks
                // content but admits conversion asks (secured-governed) —
                // a soft commitment mid-demo is still momentum-critical.
                crate::coach::phase::CallPhase::Demo
                | crate::coach::phase::CallPhase::WindDown => {
                    !conversion || signals.commit_already_secured(card.t_anchor)
                }
            };
            if masked {
                let secured_drop = conversion && signals.commit_already_secured(card.t_anchor);
                let counter = if secured_drop {
                    &drop_counters.secured
                } else {
                    &drop_counters.phase_mask
                };
                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tracing::info!(
                    kind = %card.kind,
                    text = %card.text,
                    phase = ?signals.phase(),
                    "state mask: guidance card dropped"
                );
                let reason = advice_reason(
                    &card.text,
                    conversion,
                    if secured_drop { "secured" } else { "phase" },
                );
                let _ = persist_card_row(&db, &session_id, &card, reason).await;
                continue;
            }
            // Cross-stream surface gate (see coach::gate). High-priority
            // guidance clears a shorter floor; normal waits the per-mode
            // interval. Dropped cards are logged so the silent drought is
            // visible on replay, not just the flood.
            let tier = if card.priority == "high" {
                crate::coach::gate::SurfaceTier::HighGuidance
            } else {
                crate::coach::gate::SurfaceTier::Normal
            };
            // Verified anchors only (see gate_admit_nudge): a quoteless
            // card's anchor is the snapshot tail, not a real moment.
            let card_gate_anchor = if card.evidence_quote.trim().is_empty() {
                0.0
            } else {
                card.t_anchor
            };
            let verdict = {
                let mut gate = surface_gate.lock().expect("surface gate mutex poisoned");
                gate.admit_at(
                    tier,
                    &card.text,
                    card_gate_anchor,
                    &card.evidence_quote,
                    false,
                    std::time::Instant::now(),
                )
            };
            let suppress_reason = match verdict {
                crate::coach::gate::GateVerdict::Admitted { .. } => None,
                crate::coach::gate::GateVerdict::Cadence => {
                    drop_counters
                        .gate_guidance
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::info!(
                        kind = %card.kind,
                        priority = %card.priority,
                        ?tier,
                        text = %card.text,
                        "surface-gated: guidance card dropped (cadence)"
                    );
                    Some("cadence")
                }
                crate::coach::gate::GateVerdict::Similar => {
                    drop_counters
                        .similar_guidance
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::info!(
                        kind = %card.kind,
                        text = %card.text,
                        "surface-gated: guidance card dropped (repeats a recent item)"
                    );
                    Some("similar")
                }
                crate::coach::gate::GateVerdict::SameAnchor => {
                    drop_counters
                        .anchor_guidance
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    // FULL text logged deliberately (B2 approval caveat):
                    // dogfood must be able to judge whether the dropped
                    // second item was better-phrased than the survivor
                    // before any displacement mechanism is built.
                    tracing::info!(
                        kind = %card.kind,
                        priority = %card.priority,
                        t_anchor = card.t_anchor,
                        text = %card.text,
                        quote = %card.evidence_quote,
                        "same-anchor: guidance card dropped (moment already has an item)"
                    );
                    Some("anchor")
                }
            };
            if let Some(reason) = suppress_reason {
                let reason = advice_reason(&card.text, conversion, reason);
                let _ = persist_card_row(&db, &session_id, &card, reason).await;
                continue;
            }
            let created_at = chrono::Utc::now().to_rfc3339();
            // Persist first so the emitted event can carry the real DB id
            // (the frontend needs it to dismiss the card later).
            let db_for_insert = Arc::clone(&db);
            let sid = session_id.clone();
            let kind = card.kind.clone();
            let priority = card.priority.clone();
            let emoji = card.emoji.clone();
            let label = card.label.clone();
            let text = card.text.clone();
            let quote = card.evidence_quote.clone();
            let t_anchor = card.t_anchor;
            let created_at_for_db = created_at.clone();

            let insert_result = tokio::task::spawn_blocking(move || {
                db_for_insert.insert_guidance_card(
                    &sid,
                    &kind,
                    &priority,
                    &emoji,
                    &label,
                    &text,
                    &quote,
                    t_anchor,
                    &created_at_for_db,
                    None,
                )
            })
            .await;

            let card_id = match insert_result {
                Ok(Ok(id)) => id,
                Ok(Err(e)) => {
                    tracing::error!("failed to persist guidance card: {e}");
                    continue;
                }
                Err(e) => {
                    tracing::error!("guidance insert task panicked: {e}");
                    continue;
                }
            };

            let event = GuidanceCardEvent {
                id: card_id,
                kind: card.kind.clone(),
                priority: card.priority.clone(),
                emoji: card.emoji.clone(),
                label: card.label.clone(),
                text: card.text.clone(),
                evidence_quote: card.evidence_quote.clone(),
                t_anchor: card.t_anchor,
                created_at,
            };
            let _ = app_for_cards.emit("coach:guidance", &event);

            if coach_notify {
                fire_guidance_notification(&app_for_cards, &card);
            }
        }
    });
}

/// Persist a suppressed guidance card (flagged with its drop reason,
/// never emitted live) — the review's "suppressed moments" section.
async fn persist_card_row(
    db: &Arc<Store>,
    session_id: &str,
    card: &GuidanceCard,
    reason: &'static str,
) -> Option<i64> {
    let db = Arc::clone(db);
    let sid = session_id.to_string();
    let c = card.clone();
    let created_at = chrono::Utc::now().to_rfc3339();
    let result = tokio::task::spawn_blocking(move || {
        db.insert_guidance_card(
            &sid,
            &c.kind,
            &c.priority,
            &c.emoji,
            &c.label,
            &c.text,
            &c.evidence_quote,
            c.t_anchor,
            &created_at,
            Some(reason),
        )
    })
    .await;
    match result {
        Ok(Ok(id)) => Some(id),
        Ok(Err(e)) => {
            tracing::error!("failed to persist suppressed card: {e}");
            None
        }
        Err(e) => {
            tracing::error!("suppressed card insert task panicked: {e}");
            None
        }
    }
}

/// Displayable post-call advice CARDS join the audit's nudge stream as
/// synthetic rows (rule `guidance:<kind>`) — the generators consume only
/// nudges, and the Pass-2.2 rated post-call items were mostly cards. The
/// prompt builder partitions on `suppressed`, so these land in its
/// post-call section, never in "fired". In-memory only, never persisted.
fn merge_advice_cards_for_audit(session_data: &mut store::SessionDetail) {
    let mut rows: Vec<store::NudgeRow> = session_data
        .guidance
        .iter()
        .filter(|g| g.suppressed.is_some())
        .map(|g| store::NudgeRow {
            id: 0,
            emoji: g.emoji.clone(),
            label: g.label.clone(),
            text: g.text.clone(),
            severity: String::new(),
            rule: format!("guidance:{}", g.kind),
            evidence_quote: g.evidence_quote.clone(),
            t_anchor: g.t_anchor,
            nudge_type: None,
            suppressed: g.suppressed.clone(),
            wanted_live: g.wanted_live,
        })
        .collect();
    session_data.nudges.append(&mut rows);
    session_data
        .nudges
        .sort_by(|a, b| a.t_anchor.total_cmp(&b.t_anchor));
}

/// Admission of one nudge: surfaced (with the gate's demotion fact) or
/// suppressed with a reason. Suppressed items are PERSISTED (flagged,
/// never emitted live) so the post-call review can show what the founder
/// missed — the Pass-2 dogfood's "suppressed nudges did not appear in
/// the transcript at all".
enum NudgeGateOutcome {
    Admit {
        /// A critical past its spent interrupt budget — see
        /// `apply_demotion_rendering`.
        demoted: bool,
    },
    Suppress {
        /// Drop-reason slug for the row ("cadence"|"similar"|"anchor").
        reason: &'static str,
    },
}

/// The admit-path fields a forwarder holds after matching the outcome.
struct NudgeAdmissionView {
    demoted: bool,
}

/// Demotion rendering, applied AFTER persist and BEFORE emit: a
/// budget-demoted critical's live event softens to ambient while the DB
/// row keeps the tier it EARNED (post-Track-A, severity everywhere is
/// the Rust-derived tier — interrupt vs ambient — never a model
/// self-label; violation-vs-positive semantics ride the rule id and
/// `nudge_type`, not severity). Returns whether the OS notification may
/// fire: never for demoted items, and never for ambient ("suggestion")
/// tiers at all — the OS ping is the loudest channel, and Track A moved
/// most violation rules to ambient, so notifying them would rebind the
/// interrupt channel to the ambient cap (deterministic "warn"/"info"
/// sources keep their pre-existing notification behavior). Shared by
/// the three forwarders so the rendering contract can't drift per path.
fn apply_demotion_rendering(nudge: &mut Nudge, demoted: bool) -> bool {
    if demoted {
        tracing::info!(
            rule = %nudge.rule,
            text = %nudge.text,
            "interrupt budget spent: critical renders at ambient severity"
        );
        nudge.severity = "suggestion".to_string();
    }
    !demoted && nudge.severity != "suggestion"
}

/// Gate one nudge at the session's shared surface gate, counting drops
/// by reason. Shared by the three nudge forwarders (file / practice /
/// live) so admission semantics can't drift per path. Critical nudges
/// clear a short floor; suggestions wait the per-mode interval;
/// near-verbatim repeats of recently surfaced items (either stream) are
/// rejected regardless of tier.
fn gate_admit_nudge(
    surface_gate: &std::sync::Mutex<crate::coach::gate::SurfaceGate>,
    drop_counters: &crate::coach::counters::CoachDropCounters,
    nudge: &Nudge,
) -> NudgeGateOutcome {
    let tier = if nudge.severity == "critical" {
        crate::coach::gate::SurfaceTier::CriticalNudge
    } else {
        crate::coach::gate::SurfaceTier::Normal
    };
    // Deterministic sources bypass the content memory (empty dedup text):
    // lexical "avoid" nudges ("warn") are count-aware repeats BY DESIGN
    // ("×3 — …" differs from "×2 — …" only in the digit), and General
    // observations ("info") are fire-once episodes whose state is consumed
    // BEFORE the forwarder runs — a Similar drop would lose them for the
    // whole call (the observer's would_admit peek can't see similarity).
    // The memory targets the LLM redundancy class; both deterministic
    // sources are already quieted at their source.
    let source_rationed = nudge.severity == "warn" || nudge.severity == "info";
    let dedup_text = if source_rationed { "" } else { nudge.text.as_str() };
    // Only VERIFIED anchors participate in the anchor memory: a non-empty
    // quote survived the hygiene verbatim check, so its anchor is real; an
    // empty-quote item's t_anchor is the window TAIL — a fabricated
    // "moment" that advances with the transcript and would collide with
    // every fresh item near the head (incl. blocking deterministic PACE
    // fires, whose quote is empty by design).
    let gate_anchor = if nudge.evidence_quote.trim().is_empty() {
        0.0
    } else {
        nudge.t_anchor
    };
    let verdict = {
        let mut gate = surface_gate.lock().expect("surface gate mutex poisoned");
        gate.admit_at(
            tier,
            dedup_text,
            gate_anchor,
            &nudge.evidence_quote,
            source_rationed,
            std::time::Instant::now(),
        )
    };
    match verdict {
        crate::coach::gate::GateVerdict::Admitted { demoted } => {
            NudgeGateOutcome::Admit { demoted }
        }
        crate::coach::gate::GateVerdict::Cadence => {
            drop_counters
                .gate_nudge
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            tracing::info!(
                rule = %nudge.rule,
                severity = %nudge.severity,
                ?tier,
                text = %nudge.text,
                "surface-gated: nudge dropped (cadence)"
            );
            NudgeGateOutcome::Suppress { reason: "cadence" }
        }
        crate::coach::gate::GateVerdict::Similar => {
            drop_counters
                .similar_nudge
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            tracing::info!(
                rule = %nudge.rule,
                text = %nudge.text,
                "surface-gated: nudge dropped (repeats a recent item)"
            );
            NudgeGateOutcome::Suppress { reason: "similar" }
        }
        crate::coach::gate::GateVerdict::SameAnchor => {
            drop_counters
                .anchor_nudge
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // FULL text logged deliberately (B2 approval caveat): dogfood
            // must be able to judge whether the dropped second item was
            // better-phrased than the survivor before any displacement
            // mechanism is built.
            tracing::info!(
                rule = %nudge.rule,
                severity = %nudge.severity,
                t_anchor = nudge.t_anchor,
                text = %nudge.text,
                quote = %nudge.evidence_quote,
                "same-anchor: nudge dropped (moment already has an item)"
            );
            NudgeGateOutcome::Suppress { reason: "anchor" }
        }
    }
}

/// Persist one nudge and return its row id, or `None` on failure (the
/// caller still emits the event — a nudge the founder can't dismiss beats
/// a nudge that never surfaces). Shared by the three nudge forwarders
/// (file / practice / live) so insert-before-emit can't drift per path.
/// `suppressed`: the drop-reason slug for gate-suppressed items (they
/// persist for the review surface but never emit live).
async fn persist_nudge_row(
    db: &Arc<Store>,
    session_id: &str,
    nudge: &Nudge,
    suppressed: Option<&'static str>,
) -> Option<i64> {
    let db = Arc::clone(db);
    let sid = session_id.to_string();
    let n = nudge.clone();
    let result = tokio::task::spawn_blocking(move || {
        db.insert_nudge(
            &sid,
            &n.emoji,
            &n.label,
            &n.text,
            &n.severity,
            &n.rule,
            &n.evidence_quote,
            n.t_anchor,
            n.nudge_type.as_deref(),
            suppressed,
        )
    })
    .await;
    match result {
        Ok(Ok(id)) => Some(id),
        Ok(Err(e)) => {
            tracing::error!("failed to persist nudge: {e}");
            None
        }
        Err(e) => {
            tracing::error!("nudge insert task panicked: {e}");
            None
        }
    }
}

/// Persist the session's coach suppression-drop snapshot at stop.
/// Fire-and-forget and soft-failing — a session must end cleanly even if
/// this write doesn't land. `None` (no coach layer ran) writes nothing,
/// keeping "no coach" distinguishable from "coach dropped nothing".
fn persist_coach_drop_counts(
    db: &Arc<Store>,
    session_id: &str,
    snapshot: Option<crate::coach::counters::CoachDropSnapshot>,
) {
    let Some(snapshot) = snapshot else { return };
    let json = match serde_json::to_string(&snapshot) {
        Ok(j) => j,
        Err(e) => {
            tracing::error!("failed to serialize coach drop counts: {e}");
            return;
        }
    };
    let db = Arc::clone(db);
    let sid = session_id.to_string();
    tokio::task::spawn_blocking(move || {
        if let Err(e) = db.set_coach_drop_counts(&sid, &json) {
            tracing::error!("failed to persist coach drop counts: {e}");
        }
    });
}

// ── Coach layer (live-swappable coaching stack) ──────────────────────
//
// The tasks a session's MODE determines — coach loop, guidance pipeline,
// state loop, General observer — are one "coach layer" GENERATION,
// spawned by `spawn_coach_layer` and cancellable as a unit without
// touching the session-level plumbing (audio, Deepgram, forwarders,
// watchdogs, the shared buffer/gate/channels). The live selector
// (Pass 3) swaps coaches by cancelling the General generation and
// spawning the detected mode's generation against the same shared state.

/// Which coach stack a generation runs. Custom carries the mode by value
/// so ephemeral (generated) coaches never round-trip through the
/// custom_modes.json cache.
pub(crate) enum CoachTarget {
    Builtin(crate::coach::BuiltinMode),
    Custom(crate::coach::custom_mode::CustomMode),
}

impl CoachTarget {
    /// Wire-format mode string — drives `GateConfig::for_mode` and the
    /// state-loop dispatch. Any `custom:` id lands on the discovery-tier
    /// gate floors, matching a user-picked custom session.
    fn wire(&self) -> String {
        match self {
            CoachTarget::Builtin(b) => {
                crate::coach::SessionMode::Builtin(*b).to_wire()
            }
            CoachTarget::Custom(cm) => format!("custom:{}", cm.id),
        }
    }

    fn seat_labels(&self) -> (String, String) {
        match self {
            CoachTarget::Builtin(b) => {
                let (u, c) = b.seat_labels();
                (u.to_string(), c.to_string())
            }
            CoachTarget::Custom(cm) => (
                cm.user_label_or_default().to_string(),
                cm.counterpart_label_or_default().to_string(),
            ),
        }
    }

    /// Which universal deterministic pacing timer this mode gets
    /// (`coach::timers::PACING_RULE_ID`). Mode-derived policy, kept on the
    /// target like `seat_labels` so a new mode makes this decision at the
    /// enum, not at a buried spawn site. Fundraising runs the LONG-form
    /// variant — a pitch is a monologue by format (its F-05 stays a
    /// turn-structure LLM rule), but a past-pitch-length ramble still
    /// deserves the deterministic backstop; General never reaches this
    /// (it runs GEN-01 via its own observer).
    fn universal_pacing(&self) -> crate::coach::timers::UniversalPacing {
        if matches!(
            self,
            CoachTarget::Builtin(crate::coach::BuiltinMode::Fundraising)
        ) {
            crate::coach::timers::UniversalPacing::LongForm
        } else {
            crate::coach::timers::UniversalPacing::Standard
        }
    }
}

/// The single gate for spawning the live coach selector (Pass-3
/// auto-select). Both live spawn sites route through this so the
/// eligibility rules can't drift: General-mode sessions only, stereo
/// capture only (mono diarization order can seat-invert the transcript),
/// and NEVER for practice — a practice session's coach is an explicit
/// setup-screen choice, and a mid-session swap would corrupt the
/// coached/uncoached A/B arms.
pub(crate) fn live_selector_eligible(
    auto_select_setting: bool,
    mode: &crate::coach::SessionMode,
    counterpart_captured: bool,
    is_practice: bool,
) -> bool {
    auto_select_setting
        && matches!(
            mode,
            crate::coach::SessionMode::Builtin(crate::coach::BuiltinMode::General)
        )
        && counterpart_captured
        && !is_practice
}

/// Everything a coach-layer generation consumes that OUTLIVES a swap.
/// All shared handles (buffer, gate, channels) are the session's own —
/// a new generation re-uses them so the transcript, cadence clock, and
/// nudge/stats forwarding pipeline are continuous across the swap.
#[derive(Clone)]
pub(crate) struct CoachLayerCtx {
    app: tauri::AppHandle,
    install_id: String,
    /// "live" surface model (coach loop + state loops).
    coach_model: String,
    /// "guidance" surface model.
    guidance_model: String,
    founder_context: Option<String>,
    context_for_prompts: Option<String>,
    /// "Previous calls with this company" block — built once at session
    /// start from prior audits matching the session's counterpart domain.
    cross_call_context: Option<String>,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    nudge_tx: tokio::sync::mpsc::UnboundedSender<NudgeMsg>,
    stats_tx: tokio::sync::mpsc::UnboundedSender<SpeakerStats>,
    session_id: String,
    db: Arc<Store>,
    coach_notifications_enabled: bool,
    surface_gate: Arc<std::sync::Mutex<crate::coach::gate::SurfaceGate>>,
    /// Per-session suppression-drop counters, shared with the session-level
    /// forwarders the same way the surface gate is (a swap must keep
    /// counting into the same instance).
    drop_counters: Arc<crate::coach::counters::CoachDropCounters>,
    /// Whether the counterpart's audio channel is captured (stereo). File
    /// replays are diarized recordings of real calls, so always true there.
    counterpart_captured: bool,
}

/// Cancels ONE coach-layer generation. Dropping the handle does NOT
/// cancel it — the generation then lives until session cancel, which is
/// exactly what the no-selector path wants.
pub(crate) struct CoachLayerHandle {
    kill_tx: watch::Sender<bool>,
}

impl CoachLayerHandle {
    pub(crate) fn cancel(&self) {
        let _ = self.kill_tx.send(true);
    }
}

/// Spawn one coach-layer generation for `target`. See the module-block
/// comment above for what belongs to a generation vs the session.
///
/// Cancellation: every task in the generation subscribes to a private
/// watch channel; a combiner task forwards EITHER the session cancel OR
/// the handle's kill signal into it. The combiner always sends `true`
/// before exiting — the loops poll `changed()` and would spin on a
/// dropped-but-unsignalled sender.
/// The generation-cancel combiner: forwards EITHER the session cancel OR
/// the handle's kill signal into the generation's private channel. It
/// always sends `true` before exiting — the loops poll `changed()` and
/// would spin on a dropped-but-unsignalled sender. A dropped kill handle
/// (Err) deliberately does NOT cancel: the no-selector path drops the
/// `CoachLayerHandle` right after spawning and the generation must live
/// until session cancel.
async fn run_generation_cancel_combiner(
    mut session_cancel_rx: watch::Receiver<bool>,
    mut kill_rx: watch::Receiver<bool>,
    gen_tx: watch::Sender<bool>,
) {
    let mut kill_alive = true;
    loop {
        tokio::select! {
            res = session_cancel_rx.changed() => {
                if res.is_err() || *session_cancel_rx.borrow() {
                    let _ = gen_tx.send(true);
                    return;
                }
            }
            res = kill_rx.changed(), if kill_alive => {
                match res {
                    Ok(()) if *kill_rx.borrow() => {
                        let _ = gen_tx.send(true);
                        return;
                    }
                    Ok(()) => {}
                    Err(_) => kill_alive = false,
                }
            }
        }
    }
}

pub(crate) async fn spawn_coach_layer(
    ctx: &CoachLayerCtx,
    target: CoachTarget,
    session_cancel_rx: watch::Receiver<bool>,
    // Resume support: sales/fundraising restore `prior_state` and start their
    // state/guidance cursors at `initial_cursor` (past the preloaded
    // transcript). A fresh spawn or a live swap passes `0` / `None`.
    initial_cursor: usize,
    prior_state: Option<crate::coach::state::AnyCallState>,
) -> CoachLayerHandle {
    let wire = target.wire();
    let (gen_tx, gen_rx_coach) = watch::channel(false);
    let gen_rx_guidance = gen_tx.subscribe();
    let gen_rx_state = gen_tx.subscribe();
    let gen_rx_observer = gen_tx.subscribe();
    let gen_rx_timers = gen_tx.subscribe();
    let gen_rx_convert = gen_tx.subscribe();
    let (kill_tx, kill_rx) = watch::channel(false);

    tokio::spawn(run_generation_cancel_combiner(
        session_cancel_rx,
        kill_rx,
        gen_tx,
    ));

    // Seat labels are mode-derived, so a swap re-labels the transcript
    // rendering the new coach's prompt guardrails expect (e.g. General's
    // neutral YOU/THEM become FOUNDER/PROSPECT for discovery).
    {
        let (user_label, counterpart_label) = target.seat_labels();
        let mut buf = ctx.buffer.lock().await;
        buf.set_founder_label(user_label);
        buf.set_prospect_label(counterpart_label);
    }

    // Gate floors are mode-derived too — mutated IN PLACE because the
    // gate Arc is shared with the session-level nudge/guidance
    // forwarders (a second gate would split-brain admission).
    {
        let mut gate = ctx
            .surface_gate
            .lock()
            .expect("surface gate mutex poisoned");
        gate.set_config(crate::coach::gate::GateConfig::for_mode(&wire));
    }

    let (coach_base, guidance_base): (String, Option<String>) = match &target {
        CoachTarget::Builtin(crate::coach::BuiltinMode::Discovery) => (
            coach_loop::SYSTEM_PROMPT.to_string(),
            Some(guidance::SYSTEM_PROMPT.to_string()),
        ),
        CoachTarget::Builtin(crate::coach::BuiltinMode::Sales) => (
            crate::coach::prompts::sales::coach_system_prompt(),
            Some(crate::coach::prompts::sales::guidance_system_prompt()),
        ),
        CoachTarget::Builtin(crate::coach::BuiltinMode::Fundraising) => (
            crate::coach::prompts::fundraising::coach_system_prompt(),
            Some(crate::coach::prompts::fundraising::guidance_system_prompt()),
        ),
        // `guidance_base` is None for General mode: guidance cards are
        // "ask this next" content advice, which the observation-only mode
        // structurally does not produce (the pipeline is never spawned).
        CoachTarget::Builtin(crate::coach::BuiltinMode::General) => {
            (crate::coach::prompts::general::coach_system_prompt(), None)
        }
        CoachTarget::Custom(cm) => (
            crate::coach::prompts::custom::coach_system_prompt(cm),
            Some(crate::coach::prompts::custom::guidance_system_prompt(cm)),
        ),
    };
    // General is observation-only by construction: it reports facts about the
    // shape of a conversation and never advises on content. A founder
    // directive ("push me when I ramble") is content advice, so it must not
    // reach this coach — the silence is structural, not a preference.
    let allow_founder_directives = !matches!(
        target,
        CoachTarget::Builtin(crate::coach::BuiltinMode::General)
    );
    let coach_system_prompt = crate::coach::compose_system_prompt(
        &coach_base,
        ctx.founder_context.as_deref(),
        ctx.context_for_prompts.as_deref(),
        ctx.cross_call_context.as_deref(),
        allow_founder_directives,
    );
    let guidance_system_prompt = guidance_base.map(|base| {
        crate::coach::compose_system_prompt(
            &base,
            ctx.founder_context.as_deref(),
            ctx.context_for_prompts.as_deref(),
            ctx.cross_call_context.as_deref(),
            allow_founder_directives,
        )
    });

    // ONE mode→state-family dispatch (on the enum, not the wire string)
    // drives the call_state variant, the observer, AND the state-loop
    // choice below — a new mode that gets a variant here can't silently
    // miss its extraction loop.
    let state_kind: Option<StateLoopKind> = match &target {
        CoachTarget::Builtin(crate::coach::BuiltinMode::Sales) => Some(StateLoopKind::Sales),
        CoachTarget::Builtin(crate::coach::BuiltinMode::Fundraising) => {
            Some(StateLoopKind::Fundraising)
        }
        CoachTarget::Builtin(crate::coach::BuiltinMode::General) => Some(StateLoopKind::General),
        _ => None,
    };
    let call_state: Option<Arc<tokio::sync::RwLock<crate::coach::state::AnyCallState>>> =
        state_kind.map(|kind| {
            Arc::new(tokio::sync::RwLock::new(match kind {
                // Resume restores sales/fundraising extracted state so the
                // post-call coverage panel spans both segments; General
                // starts fresh (its open-loops are re-observed from cursor 0).
                StateLoopKind::Sales => prior_state
                    .filter(|s| matches!(s, crate::coach::state::AnyCallState::Sales(_)))
                    .unwrap_or_else(|| {
                        crate::coach::state::AnyCallState::Sales(Default::default())
                    }),
                StateLoopKind::Fundraising => prior_state
                    .filter(|s| matches!(s, crate::coach::state::AnyCallState::Fundraising(_)))
                    .unwrap_or_else(|| {
                        crate::coach::state::AnyCallState::Fundraising(Default::default())
                    }),
                StateLoopKind::General => {
                    crate::coach::state::AnyCallState::General(Default::default())
                }
            }))
        });
    // General only: the observer signals the state loop to run an
    // immediate extraction when it hears a lexical closing cue.
    let wrap_cue_notify = Arc::new(tokio::sync::Notify::new());

    // General only: deterministic observer (GEN-01/04/05/06) emits into
    // the same nudge channel as the coach loop.
    if matches!(state_kind, Some(StateLoopKind::General)) {
        if let Some(state) = call_state.clone() {
            tokio::spawn(crate::coach::general::run_general_observer(
                Arc::clone(&ctx.buffer),
                state,
                ctx.nudge_tx.clone(),
                Arc::clone(&wrap_cue_notify),
                gen_rx_observer,
                ctx.counterpart_captured,
                Arc::clone(&ctx.surface_gate),
            ));
        }
    } else {
        // Every other coached mode gets the deterministic timer observer:
        // the mode's universal pacing variant (per `universal_pacing`) plus
        // any compiled `timer_match` rules. The LLM never asserts elapsed
        // time (0/28 valid timer fires in the 2026-07 review); turn-taking
        // lives here instead. General keeps its own GEN-01 observer above.
        let custom_rules = match &target {
            CoachTarget::Custom(cm) => Some(cm.coach_rules.as_slice()),
            _ => None,
        };
        let specs =
            crate::coach::timers::specs_for_mode(custom_rules, target.universal_pacing());
        if !specs.is_empty() {
            tokio::spawn(crate::coach::timers::run_timer_observer(
                Arc::clone(&ctx.buffer),
                ctx.nudge_tx.clone(),
                gen_rx_timers,
                specs,
                ctx.counterpart_captured,
                Arc::clone(&ctx.surface_gate),
            ));
        }
    }

    // Wind-down commitment converter (Track D): deterministic armer +
    // one phrasing call, riding the shared nudge channel. Curated
    // conversion modes plus custom modes whose author shipped a
    // CommercialAction rule (they signaled commitments matter); never
    // General — a conversion ask is content advice, which the
    // observation-only mode structurally never produces.
    let converter_eligible = match &target {
        CoachTarget::Builtin(
            crate::coach::BuiltinMode::Discovery
            | crate::coach::BuiltinMode::Sales
            | crate::coach::BuiltinMode::Fundraising,
        ) => true,
        CoachTarget::Builtin(crate::coach::BuiltinMode::General) => false,
        CoachTarget::Custom(cm) => cm.coach_rules.iter().any(|r| {
            matches!(
                r.family,
                crate::coach::custom_mode::RuleFamily::CommercialAction
            )
        }),
    };
    if converter_eligible {
        tokio::spawn(crate::coach::convert::run_converter(
            ctx.install_id.clone(),
            ctx.coach_model.clone(),
            Arc::clone(&ctx.buffer),
            ctx.nudge_tx.clone(),
            gen_rx_convert,
            Arc::clone(&ctx.surface_gate),
        ));
    }

    // Per-mode pre-check policy (answer-grace + probe-hold rule sets),
    // shared verbatim with the eval replay driver via PrecheckCfg::for_mode.
    let precheck = Arc::new(crate::coach::suppress::PrecheckCfg::for_mode(
        &wire,
        match &target {
            CoachTarget::Custom(cm) => Some(cm),
            _ => None,
        },
    ));
    tokio::spawn(coach_loop::run_coach_loop(
        ctx.install_id.clone(),
        ctx.coach_model.clone(),
        coach_system_prompt,
        Arc::clone(&ctx.buffer),
        ctx.nudge_tx.clone(),
        ctx.stats_tx.clone(),
        gen_rx_coach,
        call_state.clone(),
        precheck,
        Arc::clone(&ctx.drop_counters),
    ));

    if let Some(guidance_system_prompt) = guidance_system_prompt {
        spawn_guidance_pipeline(
            &ctx.app,
            ctx.install_id.clone(),
            ctx.guidance_model.clone(),
            guidance_system_prompt,
            Arc::clone(&ctx.buffer),
            gen_rx_guidance,
            ctx.session_id.clone(),
            Arc::clone(&ctx.db),
            ctx.coach_notifications_enabled,
            call_state.clone(),
            Arc::clone(&ctx.surface_gate),
            Arc::clone(&ctx.drop_counters),
            initial_cursor,
            // Teleprompter shape applies to builtin cards; authored custom
            // bodies follow the author's register (General never gets here).
            matches!(&target, CoachTarget::Builtin(_)),
        );
    }

    if let (Some(kind), Some(state)) = (state_kind, call_state) {
        // Cursor is `initial_cursor` (past a resume preload for
        // sales/fundraising; 0 on a fresh spawn). A live swap always passes
        // 0 so the pre-swap conversation folds into the new mode's state.
        match kind {
            StateLoopKind::Fundraising => {
                tokio::spawn(crate::coach::state::run_fundraising_state_loop(
                    ctx.install_id.clone(),
                    ctx.coach_model.clone(),
                    Arc::clone(&ctx.buffer),
                    state,
                    Arc::clone(&ctx.db),
                    ctx.session_id.clone(),
                    gen_rx_state,
                    initial_cursor,
                ));
            }
            StateLoopKind::General => {
                tokio::spawn(crate::coach::state::run_general_state_loop(
                    ctx.install_id.clone(),
                    ctx.coach_model.clone(),
                    Arc::clone(&ctx.buffer),
                    state,
                    Arc::clone(&ctx.db),
                    ctx.session_id.clone(),
                    gen_rx_state,
                    0,
                    Arc::clone(&wrap_cue_notify),
                ));
            }
            StateLoopKind::Sales => {
                tokio::spawn(crate::coach::state::run_state_loop(
                    ctx.install_id.clone(),
                    ctx.coach_model.clone(),
                    Arc::clone(&ctx.buffer),
                    state,
                    Arc::clone(&ctx.db),
                    ctx.session_id.clone(),
                    gen_rx_state,
                    initial_cursor,
                ));
            }
        }
    }

    CoachLayerHandle { kill_tx }
}

/// Which state-extraction family a coach target runs. Derived ONCE from
/// the target enum so the `AnyCallState` variant and the spawned loop
/// can't disagree (the loops hard-return on a variant mismatch).
#[derive(Clone, Copy, PartialEq, Eq)]
enum StateLoopKind {
    Sales,
    Fundraising,
    General,
}

/// Frontend event for the silent coach swap — the LiveSession chip
/// updates quietly (no modal, no toast). Local event only; the compiled
/// label never enters telemetry.
#[derive(Serialize, Clone)]
struct CoachAutoSelectedEvent {
    session_id: String,
    /// Wire mode: "discovery"/"sales"/"fundraising", "custom:<id>" for a
    /// matched saved mode, "general" for an ephemeral generated coach
    /// (the stored mode stays general — the report reclassifies anyway).
    mode: String,
    /// Human chip label ("Sales", or the custom/generated coach's label).
    label: String,
    generated: bool,
}

/// The live selector (Pass 3, `coach.auto_select_coach`, default off).
///
/// Runs ONLY for General-mode sessions. Periodically classifies the live
/// partial transcript with the SAME pass the post-call report router uses,
/// and on a high-confidence verdict silently swaps the coach layer:
/// curated built-in first, then a strong match among the user's saved
/// custom modes, then a coach generated live from the verdict. One-shot —
/// every swap path returns; live re-routing was evaluated and skipped
/// (docs/DECISIONS.md 2026-07-08).
async fn run_coach_selector(
    ctx: CoachLayerCtx,
    initial_handle: CoachLayerHandle,
    mut cancel_rx: watch::Receiver<bool>,
) {
    use crate::audit::classify::{route_live, LiveRoute};
    use crate::coach::selector as sel;

    let started = std::time::Instant::now();
    let mut gate = sel::AttemptGate::default();
    let mut confirmation = sel::SwapConfirmation::default();
    let mut compile_attempts = 0u32;
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "coach selector: http client build failed");
            return;
        }
    };

    loop {
        tokio::select! {
            _ = tokio::time::sleep(sel::SELECTOR_TICK) => {}
            res = cancel_rx.changed() => {
                if res.is_err() || *cancel_rx.borrow() {
                    return;
                }
                continue;
            }
        }

        let elapsed_sec = started.elapsed().as_secs();
        if gate.attempts >= sel::MAX_CLASSIFY_ATTEMPTS
            || elapsed_sec > sel::MAX_SELECTION_WINDOW_SEC
        {
            tracing::info!(
                session_id = %ctx.session_id,
                attempts = gate.attempts,
                elapsed_sec,
                "coach auto-select: selection window closed, staying in General"
            );
            return;
        }

        // Cheap gate scalars under the lock; the full transcript clone
        // happens only on the minority of ticks where an attempt fires.
        let (final_utts, latest_t_end, counterpart_seen) =
            { ctx.buffer.lock().await.finalized_overview() };
        if !sel::should_attempt(&gate, elapsed_sec, final_utts, latest_t_end, counterpart_seen) {
            continue;
        }
        gate.record(final_utts, latest_t_end);

        let rows = {
            let snapshot = ctx.buffer.lock().await.snapshot_finalized();
            sel::to_utterance_rows(&snapshot)
        };
        let models = surface_models(&ctx.app).await;
        let assignment = backend::assignment_for(&models, "classify");
        let call_started = std::time::Instant::now();
        let result = tokio::time::timeout(
            sel::LIVE_CLASSIFY_TIMEOUT,
            audit::classify::classify_call(
                &assignment.provider,
                &ctx.install_id,
                &client,
                &assignment.model,
                &ctx.session_id,
                &rows,
            ),
        )
        .await;
        let latency_ms = call_started.elapsed().as_millis().min(u32::MAX as u128) as u32;

        // Flatten timeout + call error into one failure path; the
        // instrumentation is the same helper the report-time pass uses.
        let outcome = match result {
            Ok(inner) => inner.map_err(|e| e.to_string()),
            Err(_) => Err("live classify timed out".to_string()),
        };
        // The session may have ended during the await — never act on (or
        // bill telemetry for a swap after) a verdict for a dead session.
        if *cancel_rx.borrow() {
            return;
        }
        let classification = match outcome {
            Ok((classification, usage)) => {
                emit_classify_call_telemetry(&ctx.app, &assignment.model, latency_ms, Ok(&usage));
                classification
            }
            Err(reason) => {
                tracing::warn!(
                    session_id = %ctx.session_id,
                    error = %reason,
                    "coach auto-select: live classification attempt failed"
                );
                emit_classify_call_telemetry(&ctx.app, &assignment.model, latency_ms, Err(&reason));
                continue;
            }
        };

        tracing::info!(
            session_id = %ctx.session_id,
            call_type = ?classification.call_type,
            confidence = ?classification.confidence,
            attempt = gate.attempts,
            "coach auto-select: live verdict"
        );

        let route = route_live(&classification);
        if !confirmation.admit(&route) {
            if !matches!(route, LiveRoute::Stay) {
                tracing::info!(
                    session_id = %ctx.session_id,
                    "coach auto-select: discovery verdict held — needs a second consecutive verdict"
                );
            }
            continue;
        }

        match route {
            // Unreachable (admit() never passes Stay through) — kept so the
            // match stays exhaustive if LiveRoute grows.
            LiveRoute::Stay => continue,
            LiveRoute::SwapCurated(kind) => {
                let builtin = match kind {
                    audit::classify::CuratedKind::Discovery => crate::coach::BuiltinMode::Discovery,
                    audit::classify::CuratedKind::Sales => crate::coach::BuiltinMode::Sales,
                    audit::classify::CuratedKind::Fundraising => {
                        crate::coach::BuiltinMode::Fundraising
                    }
                };
                let label = match kind {
                    audit::classify::CuratedKind::Discovery => "Discovery",
                    audit::classify::CuratedKind::Sales => "Sales",
                    audit::classify::CuratedKind::Fundraising => "Fundraising",
                };
                perform_swap(
                    &ctx,
                    &initial_handle,
                    &cancel_rx,
                    SwapPlan {
                        target: CoachTarget::Builtin(builtin),
                        persist_mode: Some(kind.wire().to_string()),
                        clear_general_state: false,
                        persist_auto_coach: None,
                        event_mode: kind.wire().to_string(),
                        event_label: label.to_string(),
                        generated: false,
                        attrs: auto_selected_attrs(
                            &classification,
                            tel::CoachSelectionKind::Curated,
                            curated_mode_kind(kind),
                            None,
                            None,
                            started,
                            gate.attempts,
                        ),
                    },
                )
                .await;
                // One-shot either way: swapped, or the guards found the
                // session ended/relabelled — nothing left to select.
                return;
            }
            LiveRoute::SwapGenerated => {
                // Priority 2: a STRONG match among the user's saved custom
                // modes beats generating — a coach they built for this call
                // type is better than one inferred from a partial transcript.
                let stats = audit::transcript_stats(&rows);
                if let Some(cm) =
                    try_match_custom_mode(&ctx, &client, &classification, &stats).await
                {
                    let mode_wire = format!("custom:{}", cm.id);
                    let mode_id = cm.id.clone();
                    let label = cm.label.clone();
                    perform_swap(
                        &ctx,
                        &initial_handle,
                        &cancel_rx,
                        SwapPlan {
                            target: CoachTarget::Custom(cm),
                            // A matched saved mode audits with its own
                            // rubric, as if the user had picked it at start
                            // (classification note + regenerate override
                            // are the wrong-match recovery).
                            persist_mode: Some(mode_wire.clone()),
                            clear_general_state: false,
                            persist_auto_coach: None,
                            event_mode: mode_wire,
                            event_label: label,
                            generated: false,
                            attrs: auto_selected_attrs(
                                &classification,
                                tel::CoachSelectionKind::ExistingCustom,
                                tel::SessionModeKind::Custom,
                                Some(mode_id),
                                None,
                                started,
                                gate.attempts,
                            ),
                        },
                    )
                    .await;
                    return;
                }

                // Priority 3: generate a coach from the verdict via the
                // existing custom-mode compiler (~30-45s; General keeps
                // coaching until the compile lands).
                // Budget spent → skip generation but keep the selector
                // alive: a later verdict can still land a matcher swap.
                if compile_attempts >= sel::MAX_COMPILE_ATTEMPTS {
                    tracing::info!(
                        session_id = %ctx.session_id,
                        "coach auto-select: compile budget spent — skipping generation"
                    );
                    continue;
                }
                compile_attempts += 1;
                let description = sel::build_generated_mode_description(&classification);
                let compile_started = std::time::Instant::now();
                match compile_mode_via_backend(
                    &ctx.install_id,
                    &description,
                    Some(classification.call_type_label.clone()),
                    Vec::new(),
                )
                .await
                {
                    Ok(compiled) => {
                        let generation_latency_ms = compile_started
                            .elapsed()
                            .as_millis()
                            .min(u32::MAX as u128)
                            as u32;
                        // Serialized BEFORE from_compiled consumes the
                        // rulebook: this is the only durable copy — it
                        // powers the post-call "Save this coach" flow.
                        let auto_coach_json = serde_json::to_string(&serde_json::json!({
                            "compiled": compiled,
                            "description": description,
                        }))
                        .ok();
                        let cm = crate::coach::custom_mode::CustomMode::from_compiled(
                            format!("generated:{}", ctx.session_id),
                            "generated-live".to_string(),
                            compiled,
                            crate::coach::custom_mode::ModeSource {
                                free_form_description: description,
                                ingested_urls: Vec::new(),
                                compiled_at: chrono::Utc::now().timestamp_millis(),
                                compiler_model: crate::coach::custom_mode::COMPILER_MODEL
                                    .to_string(),
                            },
                            1,
                        );
                        let label = cm.label.clone();
                        perform_swap(
                            &ctx,
                            &initial_handle,
                            &cancel_rx,
                            SwapPlan {
                                target: CoachTarget::Custom(cm),
                                // DB mode deliberately stays "general": the
                                // ephemeral mode can't be loaded at report
                                // time, and the classification-routed report
                                // (typed flex) is the correct frame here.
                                persist_mode: None,
                                clear_general_state: true,
                                persist_auto_coach: auto_coach_json
                                    .map(|json| (label.clone(), json)),
                                event_mode: "general".to_string(),
                                event_label: label,
                                generated: true,
                                attrs: auto_selected_attrs(
                                    &classification,
                                    tel::CoachSelectionKind::Generated,
                                    tel::SessionModeKind::Custom,
                                    None,
                                    Some(generation_latency_ms),
                                    started,
                                    gate.attempts,
                                ),
                            },
                        )
                        .await;
                        return;
                    }
                    Err(e) => {
                        // Stay in General; a later attempt may re-derive the
                        // verdict and retry (bounded by the attempt cap).
                        tracing::warn!(
                            session_id = %ctx.session_id,
                            error = %e,
                            "coach auto-select: live coach generation failed, staying in General"
                        );
                        if *cancel_rx.borrow() {
                            return;
                        }
                        continue;
                    }
                }
            }
        }
    }
}

/// One planned swap. Every selection kind (curated / matched-custom /
/// generated) goes through here so the guard set can never diverge
/// between them.
struct SwapPlan {
    target: CoachTarget,
    /// New `sessions.mode` wire — written atomically ONLY while the stored
    /// mode is still "general", so an explicit user relabel that lands in
    /// the check→write window wins. `None` leaves the mode untouched
    /// (generated coaches).
    persist_mode: Option<String>,
    /// Generated swaps kill the General state loop mid-call; drop the
    /// frozen open-loops snapshot so the post-call flex report doesn't
    /// present a minute-N state as session-spanning fact.
    clear_general_state: bool,
    /// Generated swaps only: `(label, rulebook_json)` persisted to the
    /// session row — the label for review-surface display (the stored
    /// mode stays "general") and the compiled rulebook for the post-call
    /// "Save this coach" affordance.
    persist_auto_coach: Option<(String, String)>,
    event_mode: String,
    event_label: String,
    generated: bool,
    attrs: tel::CoachAutoSelectedAttrs,
}

/// Guards, teardown, respawn, persistence, and announcement for one swap:
/// bail if the session ended (verdicts can land after Stop — the awaits
/// are long) or the user explicitly relabelled; then cancel the General
/// generation, spawn the target's stack against the same shared state,
/// persist conditionally, and announce (quiet chip event + telemetry).
async fn perform_swap(
    ctx: &CoachLayerCtx,
    initial_handle: &CoachLayerHandle,
    cancel_rx: &watch::Receiver<bool>,
    plan: SwapPlan,
) {
    if *cancel_rx.borrow() || !session_is_live(ctx).await {
        tracing::info!(
            session_id = %ctx.session_id,
            "coach auto-select: session ended before the swap could land — abandoning"
        );
        return;
    }
    if !session_mode_still_general(ctx).await {
        return;
    }
    initial_handle.cancel();
    let _ = spawn_coach_layer(ctx, plan.target, cancel_rx.clone(), 0, None).await;

    if let Some(mode) = plan.persist_mode {
        let db = Arc::clone(&ctx.db);
        let sid = ctx.session_id.clone();
        let result = tokio::task::spawn_blocking(move || {
            db.set_session_mode_if_current(&sid, "general", &mode)
        })
        .await;
        match result {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => {
                // The user relabelled between the guard and this write:
                // their DB choice stands. The swapped-in coach keeps
                // running (no rollback path this pass — accepted
                // 2026-07-22) — loud log so dogfooding notices the
                // divergence, incl. that the coach's FULL task set
                // (timers, commitment converter) stays live in a session
                // now stored as General.
                tracing::warn!(
                    session_id = %ctx.session_id,
                    "coach auto-select: user relabel landed mid-swap; keeping their stored mode — swapped coach (incl. converter/timers) keeps running"
                );
            }
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "coach auto-select: failed to persist swapped mode");
            }
            Err(e) => {
                tracing::warn!(error = %e, "coach auto-select: mode persist task panicked");
            }
        }
    }
    if plan.clear_general_state {
        let db = Arc::clone(&ctx.db);
        let sid = ctx.session_id.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || db.clear_session_state_json(&sid))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| e.to_string()))
        {
            tracing::warn!(error = %e, "coach auto-select: failed to clear frozen general state");
        }
    }
    if let Some((label, json)) = plan.persist_auto_coach {
        let db = Arc::clone(&ctx.db);
        let sid = ctx.session_id.clone();
        if let Err(e) =
            tokio::task::spawn_blocking(move || db.set_auto_coach(&sid, &label, &json))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()))
        {
            tracing::warn!(error = %e, "coach auto-select: failed to persist generated coach");
        }
    }

    tracing::info!(
        session_id = %ctx.session_id,
        mode = %plan.event_mode,
        selection = ?plan.attrs.selection,
        "coach auto-select: swapped coach"
    );
    let _ = ctx.app.emit(
        "coach:auto_selected",
        &CoachAutoSelectedEvent {
            session_id: ctx.session_id.clone(),
            mode: plan.event_mode,
            label: plan.event_label,
            generated: plan.generated,
        },
    );
    if let Some(t) = telemetry_client(&ctx.app) {
        t.emit(telemetry::Event::CoachAutoSelected(plan.attrs));
    }
}

/// Stop / cap / auto-stop all remove the session from the ActiveSession
/// map — a swap must never land on a session that already ended (the DB
/// mode alone can't tell: it stays "general" after stop).
async fn session_is_live(ctx: &CoachLayerCtx) -> bool {
    get_session_map(&ctx.app)
        .lock()
        .await
        .contains_key(&ctx.session_id)
}

/// The user's explicit choice wins: if the session's stored mode is no
/// longer "general" (they relabelled via the mode banner), the selector
/// bows out. DB errors abort the swap too — never swap blind.
async fn session_mode_still_general(ctx: &CoachLayerCtx) -> bool {
    let db = Arc::clone(&ctx.db);
    let sid = ctx.session_id.clone();
    match tokio::task::spawn_blocking(move || db.get_session_mode(&sid)).await {
        Ok(Ok(mode)) => mode == "general",
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "coach auto-select: mode re-check failed, aborting swap");
            false
        }
        Err(e) => {
            tracing::warn!(error = %e, "coach auto-select: mode re-check panicked, aborting swap");
            false
        }
    }
}

fn curated_mode_kind(kind: audit::classify::CuratedKind) -> tel::SessionModeKind {
    match kind {
        audit::classify::CuratedKind::Discovery => tel::SessionModeKind::Discovery,
        audit::classify::CuratedKind::Sales => tel::SessionModeKind::Sales,
        audit::classify::CuratedKind::Fundraising => tel::SessionModeKind::Fundraising,
    }
}

#[allow(clippy::too_many_arguments)]
fn auto_selected_attrs(
    classification: &crate::audit::classify::Classification,
    selection: tel::CoachSelectionKind,
    to_mode: tel::SessionModeKind,
    custom_mode_id: Option<String>,
    generation_latency_ms: Option<u32>,
    started: std::time::Instant,
    classify_attempts: u32,
) -> tel::CoachAutoSelectedAttrs {
    tel::CoachAutoSelectedAttrs {
        from_mode: tel::SessionModeKind::General,
        to_mode,
        selection,
        classified_type: tel_classified_type(classification.call_type),
        confidence: tel::ClassifyConfidence::High,
        elapsed_sec: started.elapsed().as_secs().min(u32::MAX as u64) as u32,
        classify_attempts,
        custom_mode_id,
        generation_latency_ms,
    }
}

/// The one instrumentation shape for a classify-surface model call —
/// shared by the report-time classification, the live selector, and its
/// custom-mode matcher, so the admin dashboard's classify COGS/error
/// lines can't drift between the three callers.
fn emit_classify_call_telemetry(
    app: &tauri::AppHandle,
    model: &str,
    latency_ms: u32,
    outcome: Result<&tel::ModelUsage, &str>,
) {
    let Some(t) = telemetry_client(app) else {
        return;
    };
    match outcome {
        Ok(usage) => {
            t.emit(telemetry::Event::ModelCallCompleted(
                tel::ModelCallCompletedAttrs {
                    surface: tel::ProviderSurface::Classify,
                    model: model.to_string(),
                    prompt_tokens: usage.prompt_tokens,
                    completion_tokens: usage.completion_tokens,
                    cached_tokens: usage.cached_tokens,
                    latency_ms,
                    success: true,
                },
            ));
        }
        Err(reason) => {
            t.emit(telemetry::Event::ProviderError(tel::ProviderErrorAttrs {
                surface: tel::ProviderSurface::Classify,
                code: classify_error(reason),
            }));
            t.emit(telemetry::Event::ModelCallCompleted(
                tel::ModelCallCompletedAttrs {
                    surface: tel::ProviderSurface::Classify,
                    model: model.to_string(),
                    prompt_tokens: 0,
                    completion_tokens: 0,
                    cached_tokens: 0,
                    latency_ms,
                    success: false,
                },
            ));
        }
    }
}

/// Ask the matcher whether one of the user's saved custom modes is a
/// STRONG fit for the classified call. Abstains (None) on: no saved
/// modes, weak/none fit, hallucinated id, parse failure, timeout, or a
/// mode that fails to load — generation is the fallback for all of them.
/// The matcher sees the verdict + stats + mode metadata, never the
/// transcript.
async fn try_match_custom_mode(
    ctx: &CoachLayerCtx,
    client: &reqwest::Client,
    classification: &crate::audit::classify::Classification,
    stats: &crate::audit::TranscriptStats,
) -> Option<crate::coach::custom_mode::CustomMode> {
    use crate::coach::selector as sel;

    let data_dir = ctx.app.path().app_data_dir().ok()?;
    let modes = match store::custom_modes::load_all(&data_dir) {
        Ok(modes) if !modes.is_empty() => modes,
        Ok(_) => return None,
        Err(e) => {
            tracing::warn!(error = %e, "coach auto-select: custom modes unreadable, skipping match");
            return None;
        }
    };

    let candidates = sel::candidates_from(&modes);
    let user_prompt = sel::build_mode_match_prompt(classification, stats, &candidates);
    let models = surface_models(&ctx.app).await;
    let assignment = backend::assignment_for(&models, "classify");

    let call_started = std::time::Instant::now();
    let result = tokio::time::timeout(sel::LIVE_CLASSIFY_TIMEOUT, async {
        match assignment.provider.as_str() {
            "deepseek" => {
                crate::coach::providers::deepseek::complete_audit_text(
                    &ctx.install_id,
                    client,
                    &assignment.model,
                    sel::MODE_MATCH_SYSTEM_PROMPT,
                    &user_prompt,
                    sel::MODE_MATCH_MAX_TOKENS,
                )
                .await
            }
            _ => {
                audit::call_anthropic_audit(
                    client,
                    &ctx.install_id,
                    &assignment.model,
                    sel::MODE_MATCH_SYSTEM_PROMPT,
                    &user_prompt,
                    sel::MODE_MATCH_MAX_TOKENS,
                )
                .await
            }
        }
    })
    .await;
    let latency_ms = call_started.elapsed().as_millis().min(u32::MAX as u128) as u32;

    // Matcher COGS/failures ride the same classify-surface lines as the
    // classification call itself (an abstain is a SUCCESSFUL call).
    let raw = match result {
        Ok(Ok((text, usage))) => {
            emit_classify_call_telemetry(&ctx.app, &assignment.model, latency_ms, Ok(&usage));
            text
        }
        Ok(Err(e)) => {
            let reason = e.to_string();
            tracing::warn!(error = %reason, "coach auto-select: mode match call failed");
            emit_classify_call_telemetry(&ctx.app, &assignment.model, latency_ms, Err(&reason));
            return None;
        }
        Err(_) => {
            tracing::warn!("coach auto-select: mode match timed out");
            emit_classify_call_telemetry(
                &ctx.app,
                &assignment.model,
                latency_ms,
                Err("mode match timed out"),
            );
            return None;
        }
    };

    let matched_id = sel::parse_mode_match(&raw, &candidates)?;
    let matched = modes.into_iter().find(|m| m.id == matched_id);
    if matched.is_none() {
        tracing::warn!(mode_id = %matched_id, "coach auto-select: matched mode vanished from cache");
    }
    matched
}

/// The raw `/v1/modes/compile` round-trip (90s client timeout). No
/// telemetry here — callers own their instrumentation: the preview
/// command emits `CustomModeCompiled` (user-authored modes), the live
/// selector reports the latency on `CoachAutoSelected` instead, so
/// auto-generated compiles don't pollute the authored-mode metrics.
pub(crate) async fn compile_mode_via_backend(
    install_id_str: &str,
    description: &str,
    persona: Option<String>,
    url_summaries: Vec<crate::coach::custom_mode::IngestedUrl>,
) -> Result<crate::coach::custom_mode::CompiledMode, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(90))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let body = serde_json::json!({
        "description": description,
        "ingested_url_summaries": url_summaries,
        "persona": persona,
    });

    let resp = backend::authed_request(
        &client,
        reqwest::Method::POST,
        "/v1/modes/compile",
        install_id_str,
    )
    .map_err(|e| format!("build request: {e}"))?
    .json(&body)
    .send()
    .await
    .map_err(|e| format!("compile request failed: {e}"))?;

    #[derive(serde::Deserialize)]
    struct R {
        compiled: crate::coach::custom_mode::CompiledMode,
    }
    let parsed: R = backend_json(resp, "compile custom mode").await?;
    Ok(parsed.compiled)
}

/// Fire a native OS notification for a guidance card. Like
/// `fire_nudge_notification`, this is gentle — no window raise, no
/// focus steal. The card text IS the question the founder should ask
/// next, so we show it as the title and use the evidence quote as the
/// body when present.
fn fire_guidance_notification(app: &tauri::AppHandle, card: &GuidanceCard) {
    let title_line = format!("{} {}", card.emoji, card.text);
    let quote = card.evidence_quote.trim();
    let body_line = if quote.is_empty() {
        String::new()
    } else {
        let capped: String = quote.chars().take(140).collect();
        let suffix = if quote.chars().count() > 140 {
            "…"
        } else {
            ""
        };
        format!("\u{201C}{capped}{suffix}\u{201D}")
    };
    let mut builder = app.notification().builder().title(&title_line);
    if !body_line.is_empty() {
        builder = builder.body(&body_line);
    }
    match builder.show() {
        Ok(()) => tracing::debug!(title = %title_line, "guidance native notification fired"),
        Err(e) => tracing::warn!("guidance native notification failed: {e}"),
    }
}

/// Spawn the per-session hard-cap watchdog. Sleeps for `max_hours`
/// hours; if the session is still active when the timer elapses (i.e.
/// nothing has flipped `cancel_tx` yet), emits `session:cap_reached`
/// so the frontend's AutoStopBanner shows the soft-stop countdown. If
/// the session ends first, the cancel signal short-circuits the sleep
/// and the watchdog exits cleanly. Independent of the meeting-detector
/// auto-stop path — this is the safety net for sessions where
/// detection misfires or the user simply forgot.
fn spawn_cap_watchdog(
    app: tauri::AppHandle,
    session_id: String,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    max_hours: u32,
) {
    if max_hours == 0 {
        return;
    }
    tokio::spawn(async move {
        let dur = std::time::Duration::from_secs((max_hours as u64) * 3600);
        tokio::select! {
            _ = tokio::time::sleep(dur) => {
                tracing::info!(session_id = %session_id, hours = max_hours, "session cap reached");
                let _ = app.emit(
                    "session:cap_reached",
                    serde_json::json!({ "hours": max_hours }),
                );
            }
            _ = cancel_rx.changed() => {
                // Session ended before the cap fired — nothing to do.
            }
        }
    });
}

// ── Classification-routed report generation (Pass 2) ─────────────────

/// Stable sentinel for "a generation for this session is already running".
/// The frontend maps it to the "Generating…" state instead of an error,
/// and `regenerate_audit` skips the `session:audit_failed` event for it.
pub(crate) const GENERATION_IN_FLIGHT: &str = "generation_in_flight";

/// Session ids with a report generation currently running. Guards the
/// duplicate-generation race: the report tab auto-regenerates when it
/// finds no stored audit, which double-ran the whole pipeline (classify +
/// audit) whenever the tab was opened while the post-stop background
/// generation was still in flight.
static AUDIT_IN_FLIGHT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// RAII registration — dropping the guard (any exit path, including
/// panics unwinding) deregisters the session.
struct AuditGenerationGuard(String);

impl Drop for AuditGenerationGuard {
    fn drop(&mut self) {
        AUDIT_IN_FLIGHT
            .lock()
            .expect("audit in-flight mutex poisoned")
            .retain(|s| s != &self.0);
    }
}

/// `None` when a generation for this session is already running.
fn try_begin_audit_generation(session_id: &str) -> Option<AuditGenerationGuard> {
    let mut in_flight = AUDIT_IN_FLIGHT
        .lock()
        .expect("audit in-flight mutex poisoned");
    if in_flight.iter().any(|s| s == session_id) {
        return None;
    }
    in_flight.push(session_id.to_string());
    Some(AuditGenerationGuard(session_id.to_string()))
}

fn tel_classified_type(s: audit::classify::CallTypeSlug) -> tel::ClassifiedCallType {
    use audit::classify::CallTypeSlug as S;
    use tel::ClassifiedCallType as T;
    match s {
        S::Discovery => T::Discovery,
        S::Sales => T::Sales,
        S::Fundraising => T::Fundraising,
        S::Other => T::Other,
        S::Unclear => T::Unclear,
        S::NotACall => T::NotACall,
    }
}

fn tel_confidence(c: audit::classify::Confidence) -> tel::ClassifyConfidence {
    use audit::classify::Confidence as C;
    use tel::ClassifyConfidence as T;
    match c {
        C::Low => T::Low,
        C::Medium => T::Medium,
        C::High => T::High,
    }
}

fn tel_frame(f: audit::classify::FlexFrame) -> tel::ReportFrame {
    use audit::classify::FlexFrame as F;
    use tel::ReportFrame as T;
    match f {
        F::Typed => T::Typed,
        F::Structural => T::Structural,
        F::NotACall => T::NotACall,
    }
}

/// What the routed generation decided — spread into the `AuditGenerated`
/// telemetry attrs by both dispatch sites. Enums/bools only; the
/// classifier's free-text label and reasoning stay in the audit JSON.
#[derive(Debug, Default)]
struct AuditGenMeta {
    classified_type: Option<tel::ClassifiedCallType>,
    confidence: Option<tel::ClassifyConfidence>,
    frame: Option<tel::ReportFrame>,
    matched_live_mode: Option<bool>,
    mode_overridden: Option<bool>,
}

impl audit::classify::CuratedKind {
    fn wire(self) -> &'static str {
        match self {
            audit::classify::CuratedKind::Discovery => "discovery",
            audit::classify::CuratedKind::Sales => "sales",
            audit::classify::CuratedKind::Fundraising => "fundraising",
        }
    }
}

/// Run one curated methodology generator and serialize the result.
async fn run_curated_generator(
    kind: audit::classify::CuratedKind,
    provider: &str,
    install_id: &str,
    client: &reqwest::Client,
    model: &str,
    session_id: &str,
    session_data: &store::SessionDetail,
    ctx: &audit::AuditContext,
) -> Result<(String, crate::telemetry::events::ModelUsage), anyhow::Error> {
    use audit::classify::CuratedKind as K;
    match kind {
        K::Sales => {
            let (a, usage) = audit::sales::generate_sales_audit(
                provider,
                install_id,
                client,
                model,
                session_id,
                &session_data.utterances,
                &session_data.nudges,
                ctx,
            )
            .await?;
            Ok((serde_json::to_string(&a)?, usage))
        }
        K::Fundraising => {
            let (a, usage) = audit::fundraising::generate_fundraising_audit(
                provider,
                install_id,
                client,
                model,
                session_id,
                &session_data.utterances,
                &session_data.nudges,
                ctx,
            )
            .await?;
            Ok((serde_json::to_string(&a)?, usage))
        }
        K::Discovery => {
            let (a, usage) = audit::generate_audit(
                provider,
                install_id,
                client,
                model,
                session_id,
                &session_data.utterances,
                &session_data.nudges,
                ctx,
            )
            .await?;
            Ok((serde_json::to_string(&a)?, usage))
        }
    }
}

/// Inject the classification verdict into a serialized audit so the report
/// UI can show its footing (and the "rerun as X" affordance). Read-side is
/// safe: no audit struct uses `deny_unknown_fields`, stored blobs are never
/// round-tripped through typed structs, and `composite_from_audit_json`
/// reads only `scorecard` — pinned by the export regression tests.
fn inject_classification(
    audit_json: &str,
    classification: &audit::classify::Classification,
) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(audit_json) else {
        return audit_json.to_string();
    };
    let Ok(c) = serde_json::to_value(classification) else {
        return audit_json.to_string();
    };
    value["classification"] = c;
    value.to_string()
}

/// The persisted GeneralCallState for a general-wire session, if any. The
/// `session_state_json` column carries a different shape per mode's state
/// loop, so parsing is gated on the wire mode.
fn load_general_state(
    db: &Arc<Store>,
    session_id: &str,
    wire_mode: &str,
) -> Option<crate::coach::state::GeneralCallState> {
    if wire_mode != "general" {
        return None;
    }
    let json = db.get_session_state_json(session_id).ok().flatten()?;
    match serde_json::from_str(&json) {
        Ok(state) => Some(state),
        Err(e) => {
            tracing::debug!(session_id, error = %e, "general state unparseable — flex report proceeds without it");
            None
        }
    }
}

/// Classification-routed report generation — the single path both the
/// post-stop pipeline and `regenerate_audit` run through (Pass 2).
///
/// Every completed session gets a report; classification confidence sets
/// the report's FRAME, never whether it exists:
/// - user override ("Generate {X} report instead") → that curated audit
/// - custom-mode session → the user's own rubric audit, classification
///   attached note-only (never rerouted — their explicit choice wins)
/// - Discovery / Sales / Fundraising session → that methodology's audit,
///   classification attached note-only, on the same reasoning: the mode
///   picked before the call IS the founder's assertion of the call type
/// - Auto-detect (`general`) → ONE classification pass routes it: curated
///   methodology audit / typed flex / structural flex / not-a-call flex
/// - classification failure → fallback to live-session-mode routing so a
///   report is NEVER lost (general-wire falls back to a structural flex)
/// Participants for a practice report come from the persona snapshot on
/// the session row — no classifier ever ascertains them. The persona's
/// role (or label) reads naturally as "the investor" / "the buyer" in
/// report prose; there is no counterpart *name* by design.
fn practice_participants(practice_json: Option<&str>) -> Option<audit::Participants> {
    let v: serde_json::Value = serde_json::from_str(practice_json?).ok()?;
    // Pass-2 rows wrap the persona in PracticeSessionMeta {persona,
    // coached, default_arm}; Pass-1 rows stored the bare persona.
    let persona = if v["persona"].is_object() {
        &v["persona"]
    } else {
        &v
    };
    let role = persona["role"]
        .as_str()
        .or_else(|| persona["label"].as_str())?
        .to_string();
    Some(audit::Participants {
        user_name: None,
        counterpart_name: None,
        counterpart_role: Some(role),
    })
}

/// The curated audit a session's own mode ASSERTS, when it asserts one.
/// Discovery / Sales / Fundraising each name a methodology, and picking one
/// in the mode picker is the founder answering "what kind of call is this"
/// before it happens. General ("Auto-detect") deliberately names none — it
/// is the one mode whose entire purpose is letting the classifier decide —
/// and Custom carries its own rubric down a separate path. Kept next to the
/// enum like `seat_labels` so a new built-in mode makes this decision here
/// rather than at a buried routing site.
fn asserted_curated_kind(
    mode: &crate::coach::SessionMode,
) -> Option<audit::classify::CuratedKind> {
    use crate::coach::{BuiltinMode, SessionMode};
    use audit::classify::CuratedKind;
    match mode {
        SessionMode::Builtin(BuiltinMode::Discovery) => Some(CuratedKind::Discovery),
        SessionMode::Builtin(BuiltinMode::Sales) => Some(CuratedKind::Sales),
        SessionMode::Builtin(BuiltinMode::Fundraising) => Some(CuratedKind::Fundraising),
        _ => None,
    }
}

async fn generate_audit_routed(
    app_handle: &tauri::AppHandle,
    db: &Arc<Store>,
    install_id_str: &str,
    client: &reqwest::Client,
    snapshot: &std::collections::HashMap<String, backend::SurfaceAssignment>,
    session_id: &str,
    session_data: &store::SessionDetail,
    mode_override: Option<audit::classify::CuratedKind>,
) -> Result<(String, crate::telemetry::events::ModelUsage, AuditGenMeta), anyhow::Error> {
    use audit::classify::{self as cls, FlexFrame, ReportRoute};

    let audit_assignment = backend::assignment_for(snapshot, "audit");
    let audit_provider = audit_assignment.provider;
    let audit_model = audit_assignment.model;

    // Same query `run_live_recording` uses, so the report can't know less
    // about prior calls than the coach that produced it did. Excludes this
    // session, and practice sessions never key a counterpart so this is
    // None for them by construction.
    let cross_call = {
        let db_x = Arc::clone(db);
        let sid = session_id.to_string();
        tokio::task::spawn_blocking(move || -> Option<String> {
            let domain = db_x.session_counterpart_domain(&sid).ok()??;
            let rows = db_x
                .recent_company_calls(&domain, Some(&sid), crate::coach::crosscall::MAX_PRIOR_CALLS)
                .ok()?;
            let summaries: Vec<_> = rows
                .iter()
                .map(crate::coach::crosscall::extract_prior_call_summary)
                .collect();
            crate::coach::crosscall::build_cross_call_context(&summaries)
        })
        .await
        .ok()
        .flatten()
    };

    let mut ctx = audit::AuditContext {
        prospect_context: session_data.prospect_context.clone(),
        call_context: session_data.call_context.clone(),
        call_plan: session_data.call_plan.clone(),
        planned_duration_sec: session_data.planned_duration_sec,
        actual_duration_sec: Some(session_data.session.duration_sec),
        participants: None,
        cross_call,
    };
    let wire_mode = session_data.session.mode.as_str();

    // Practice sessions assert their call type by construction — the
    // classifier reads roleplay as `not_a_call`, so classification NEVER
    // runs on a practice transcript. Route by the session's own mode
    // (honoring an explicit "Generate {X} instead" override), with
    // participants synthesized from the persona snapshot.
    if session_data.session.is_practice {
        ctx.participants = practice_participants(session_data.practice_json.as_deref());
        let meta = AuditGenMeta {
            mode_overridden: if mode_override.is_some() {
                Some(true)
            } else {
                None
            },
            ..Default::default()
        };
        let parsed = crate::coach::SessionMode::from_wire(wire_mode);
        // Custom-mode practice keeps its user-authored rubric.
        if mode_override.is_none() {
            if let crate::coach::SessionMode::Custom(id) = &parsed {
                if let Some(cm) = load_custom_mode_sync(app_handle, id) {
                    tracing::info!(
                        session_id,
                        "audit.routing: practice custom — asserted mode, zero classify calls"
                    );
                    let (a, usage) = audit::custom::generate_custom_audit(
                        &audit_provider,
                        install_id_str,
                        client,
                        &audit_model,
                        session_id,
                        &session_data.utterances,
                        &session_data.nudges,
                        &ctx,
                        &cm,
                    )
                    .await?;
                    return Ok((serde_json::to_string(&a)?, usage, meta));
                }
                tracing::warn!(
                    session_id,
                    mode_id = %id,
                    "custom mode missing for practice audit; falling back to structural flex"
                );
            }
        }
        let curated = mode_override.or_else(|| asserted_curated_kind(&parsed));
        if let Some(kind) = curated {
            tracing::info!(
                session_id,
                kind = kind.wire(),
                "audit.routing: practice — asserted mode, zero classify calls"
            );
            let (json, usage) = run_curated_generator(
                kind,
                &audit_provider,
                install_id_str,
                client,
                &audit_model,
                session_id,
                session_data,
                &ctx,
            )
            .await?;
            return Ok((json, usage, meta));
        }
        // General-mode practice (or a missing custom mode): structural
        // flex with a synthetic classification — the same shape as the
        // classification-unavailable fallback, minus any model call.
        tracing::info!(
            session_id,
            "audit.routing: practice — structural flex, zero classify calls"
        );
        let synthetic = cls::normalize(cls::Classification {
            call_type: cls::CallTypeSlug::Unclear,
            call_type_label: String::new(),
            confidence: cls::Confidence::Low,
            real_call: true,
            reasoning: "practice roleplay — frame asserted by construction".to_string(),
            selling_party: None,
            overridden: false,
            user_name: None,
            counterpart_name: None,
            counterpart_role: None,
        });
        let general_state = load_general_state(db, session_id, wire_mode);
        let (a, usage) = audit::flex::generate_flex_audit(
            &audit_provider,
            install_id_str,
            client,
            &audit_model,
            session_id,
            &session_data.utterances,
            &ctx,
            &synthetic,
            FlexFrame::Structural,
            general_state.as_ref(),
        )
        .await?;
        let meta = AuditGenMeta {
            frame: Some(tel::ReportFrame::Structural),
            ..meta
        };
        return Ok((serde_json::to_string(&a)?, usage, meta));
    }

    // User override: "Generate {X} report instead". Skips classification;
    // carries the prior verdict forward marked `overridden` so the report
    // is honest that its frame was chosen by the user. Prior loaded FIRST
    // so its ascertained participant names feed the report prose.
    if let Some(kind) = mode_override {
        tracing::info!(session_id, kind = kind.wire(), "audit.routing: user override");
        let prior = db
            .get_audit(session_id)
            .ok()
            .flatten()
            .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
            .and_then(|v| v.get("classification").cloned())
            .and_then(|c| serde_json::from_value::<cls::Classification>(c).ok());
        ctx.participants = prior.as_ref().map(audit::Participants::from_classification);
        let (json, usage) = run_curated_generator(
            kind,
            &audit_provider,
            install_id_str,
            client,
            &audit_model,
            session_id,
            session_data,
            &ctx,
        )
        .await?;
        let meta = AuditGenMeta {
            classified_type: prior.as_ref().map(|c| tel_classified_type(c.call_type)),
            confidence: prior.as_ref().map(|c| tel_confidence(c.confidence)),
            mode_overridden: Some(true),
            ..Default::default()
        };
        let json = match prior {
            Some(mut c) => {
                c.overridden = true;
                inject_classification(&json, &c)
            }
            None => json,
        };
        return Ok((json, usage, meta));
    }

    // Custom-mode sessions keep their user-authored rubric — classification
    // runs note-only so the report can surface a mismatch + the rerun
    // affordance, but it never reroutes an explicit choice. It runs BEFORE
    // the audit so the ascertained participant names feed the prose (same
    // classify-then-generate serialization the classified path has).
    let parsed_mode = crate::coach::SessionMode::from_wire(wire_mode);
    if let crate::coach::SessionMode::Custom(id) = &parsed_mode {
        if let Some(cm) = load_custom_mode_sync(app_handle, id) {
            let note_classification = run_classification(
                app_handle,
                install_id_str,
                client,
                snapshot,
                session_id,
                session_data,
            )
            .await;
            ctx.participants = note_classification
                .as_ref()
                .map(audit::Participants::from_classification);
            let (a, usage) = audit::custom::generate_custom_audit(
                &audit_provider,
                install_id_str,
                client,
                &audit_model,
                session_id,
                &session_data.utterances,
                &session_data.nudges,
                &ctx,
                &cm,
            )
            .await?;
            let json = serde_json::to_string(&a)?;
            let (json, meta) = match note_classification {
                Some(c) => (
                    inject_classification(&json, &c),
                    AuditGenMeta {
                        classified_type: Some(tel_classified_type(c.call_type)),
                        confidence: Some(tel_confidence(c.confidence)),
                        ..Default::default()
                    },
                ),
                None => (json, AuditGenMeta::default()),
            };
            return Ok((json, usage, meta));
        }
        tracing::warn!(
            session_id,
            mode_id = %id,
            "custom mode not found for audit; falling through to classification routing"
        );
    }

    // A session that ASSERTED its call type keeps it. Choosing Discovery /
    // Sales / Fundraising in the picker is the founder answering "what kind
    // of call is this", and a report that overrides that answer reads as the
    // app ignoring them. So the report renders in the chosen methodology and
    // classification runs NOTE-ONLY — the same contract custom modes have
    // had since Pass 2, and for the same reason: an explicit choice is not
    // the classifier's to revisit. The verdict is still injected, so the
    // mismatch notice and the "Generate {X} report instead" override both
    // still work when the classifier disagrees.
    //
    // Auto-detect (`general`) is deliberately NOT in this set — it is the
    // one mode that asserts nothing, so it alone routes on the verdict below.
    if let Some(kind) = asserted_curated_kind(&parsed_mode) {
        let note_classification = run_classification(
            app_handle,
            install_id_str,
            client,
            snapshot,
            session_id,
            session_data,
        )
        .await;
        ctx.participants = note_classification
            .as_ref()
            .map(audit::Participants::from_classification);
        tracing::info!(
            session_id,
            kind = kind.wire(),
            "audit.routing: asserted live mode — classification note-only"
        );
        let (json, usage) = run_curated_generator(
            kind,
            &audit_provider,
            install_id_str,
            client,
            &audit_model,
            session_id,
            session_data,
            &ctx,
        )
        .await?;
        let (json, meta) = match note_classification {
            Some(c) => {
                // Still worth counting how often the classifier would have
                // disagreed — that divergence is the signal for whether the
                // asserted-mode default is the right one.
                let agreed = match cls::route_report(&c) {
                    ReportRoute::Curated(k) => k.wire() == kind.wire(),
                    ReportRoute::Flex(_) => false,
                };
                (
                    inject_classification(&json, &c),
                    AuditGenMeta {
                        classified_type: Some(tel_classified_type(c.call_type)),
                        confidence: Some(tel_confidence(c.confidence)),
                        matched_live_mode: Some(agreed),
                        ..Default::default()
                    },
                )
            }
            None => (json, AuditGenMeta::default()),
        };
        return Ok((json, usage, meta));
    }

    // The one classification pass, then route. Reached by Auto-detect
    // sessions, and by a custom-mode session whose mode has gone missing.
    match run_classification(
        app_handle,
        install_id_str,
        client,
        snapshot,
        session_id,
        session_data,
    )
    .await
    {
        Some(classification) => {
            let route = cls::route_report(&classification);
            tracing::info!(
                session_id,
                call_type = ?classification.call_type,
                confidence = ?classification.confidence,
                ?route,
                "audit.routing: classified"
            );
            ctx.participants = Some(audit::Participants::from_classification(&classification));
            match route {
                ReportRoute::Curated(kind) => {
                    let (json, usage) = run_curated_generator(
                        kind,
                        &audit_provider,
                        install_id_str,
                        client,
                        &audit_model,
                        session_id,
                        session_data,
                        &ctx,
                    )
                    .await?;
                    let meta = AuditGenMeta {
                        classified_type: Some(tel_classified_type(classification.call_type)),
                        confidence: Some(tel_confidence(classification.confidence)),
                        matched_live_mode: Some(kind.wire() == wire_mode),
                        ..Default::default()
                    };
                    Ok((inject_classification(&json, &classification), usage, meta))
                }
                ReportRoute::Flex(frame) => {
                    let general_state = load_general_state(db, session_id, wire_mode);
                    let (a, usage) = audit::flex::generate_flex_audit(
                        &audit_provider,
                        install_id_str,
                        client,
                        &audit_model,
                        session_id,
                        &session_data.utterances,
                        &ctx,
                        &classification,
                        frame,
                        general_state.as_ref(),
                    )
                    .await?;
                    let meta = AuditGenMeta {
                        classified_type: Some(tel_classified_type(classification.call_type)),
                        confidence: Some(tel_confidence(classification.confidence)),
                        frame: Some(tel_frame(frame)),
                        // A curated live mode landing in flex is a divergence
                        // worth counting; general wire had no report before.
                        matched_live_mode: matches!(
                            wire_mode,
                            "discovery" | "sales" | "fundraising"
                        )
                        .then_some(false),
                        ..Default::default()
                    };
                    Ok((serde_json::to_string(&a)?, usage, meta))
                }
            }
        }
        // Classification unavailable → today's session-mode routing. The
        // report must never be lost to a classification failure.
        None => {
            tracing::warn!(session_id, "audit.routing: classification failed — session-mode fallback");
            if wire_mode == "general" {
                let synthetic = cls::normalize(cls::Classification {
                    call_type: cls::CallTypeSlug::Unclear,
                    call_type_label: String::new(),
                    confidence: cls::Confidence::Low,
                    real_call: true,
                    reasoning: "classification unavailable".to_string(),
                    selling_party: None,
                    overridden: false,
                    user_name: None,
                    counterpart_name: None,
                    counterpart_role: None,
                });
                let general_state = load_general_state(db, session_id, wire_mode);
                let (a, usage) = audit::flex::generate_flex_audit(
                    &audit_provider,
                    install_id_str,
                    client,
                    &audit_model,
                    session_id,
                    &session_data.utterances,
                    &ctx,
                    &synthetic,
                    FlexFrame::Structural,
                    general_state.as_ref(),
                )
                .await?;
                let meta = AuditGenMeta {
                    frame: Some(tel::ReportFrame::Structural),
                    ..Default::default()
                };
                return Ok((serde_json::to_string(&a)?, usage, meta));
            }
            let kind = match wire_mode {
                "sales" => audit::classify::CuratedKind::Sales,
                "fundraising" => audit::classify::CuratedKind::Fundraising,
                _ => audit::classify::CuratedKind::Discovery,
            };
            let (json, usage) = run_curated_generator(
                kind,
                &audit_provider,
                install_id_str,
                client,
                &audit_model,
                session_id,
                session_data,
                &ctx,
            )
            .await?;
            Ok((json, usage, AuditGenMeta::default()))
        }
    }
}

/// The ONE classification call per report generation, with its telemetry.
/// `None` on any failure — callers fall back to session-mode routing.
async fn run_classification(
    app_handle: &tauri::AppHandle,
    install_id_str: &str,
    client: &reqwest::Client,
    snapshot: &std::collections::HashMap<String, backend::SurfaceAssignment>,
    session_id: &str,
    session_data: &store::SessionDetail,
) -> Option<audit::classify::Classification> {
    let assignment = backend::assignment_for(snapshot, "classify");
    let started = std::time::Instant::now();
    let result = audit::classify::classify_call(
        &assignment.provider,
        install_id_str,
        client,
        &assignment.model,
        session_id,
        &session_data.utterances,
    )
    .await;
    let latency_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;

    match result {
        Ok((classification, usage)) => {
            emit_classify_call_telemetry(app_handle, &assignment.model, latency_ms, Ok(&usage));
            Some(classification)
        }
        Err(e) => {
            let reason = e.to_string();
            tracing::warn!(session_id, error = %reason, "classification failed");
            emit_classify_call_telemetry(app_handle, &assignment.model, latency_ms, Err(&reason));
            None
        }
    }
}

/// Spawn background audit generation after a session stops.
/// Polls `count` until it is unchanged across one `poll` interval (the
/// transcript has settled) or `max_polls` elapse. On Stop, Deepgram finalizes
/// the last utterance(s) a beat later on a separate receiver, so they land in
/// SQLite tens of ms after the stop signal; reading the transcript immediately
/// drops that final line from the audit. Waiting for the count to settle
/// captures it. Bounded by `max_polls` so a stuck stream can never block audit
/// generation — it just proceeds with what's persisted, i.e. today's behavior.
async fn await_count_settled<F, Fut>(
    mut count: F,
    initial: std::time::Duration,
    poll: std::time::Duration,
    max_polls: usize,
) -> i64
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = i64>,
{
    tokio::time::sleep(initial).await;
    let mut last = count().await;
    for _ in 0..max_polls {
        tokio::time::sleep(poll).await;
        let cur = count().await;
        if cur == last {
            return cur;
        }
        last = cur;
    }
    last
}

fn spawn_audit_generation(app: &tauri::AppHandle, session_id: String) {
    let app_handle_for_models = app.clone();
    let install_id_str = install_id(app);

    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    let app_handle = app.clone();

    tokio::spawn(async move {
        let Some(_generation_guard) = try_begin_audit_generation(&session_id) else {
            tracing::info!(session_id = %session_id, "audit generation already in flight — skipping duplicate");
            return;
        };
        let snapshot = surface_models(&app_handle_for_models).await;
        // Wait for the transcript to settle before snapshotting it: on Stop the
        // last utterance(s) are finalized a beat later on the Deepgram receiver
        // and land in SQLite tens of ms after the stop signal, so reading
        // immediately drops the final line from the audit. Bounded (~2s) so a
        // stuck stream never blocks audit generation.
        {
            let settle_db = Arc::clone(&db);
            let settle_sid = session_id.clone();
            await_count_settled(
                || {
                    let db = Arc::clone(&settle_db);
                    let sid = settle_sid.clone();
                    async move {
                        tokio::task::spawn_blocking(move || db.utterance_count(&sid))
                            .await
                            .ok()
                            .and_then(|r| r.ok())
                            .unwrap_or(0)
                    }
                },
                std::time::Duration::from_millis(150),
                std::time::Duration::from_millis(150),
                12,
            )
            .await;
        }

        let audit_model = backend::assignment_for(&snapshot, "audit").model;
        // Load utterances and nudges from SQLite
        let db_for_load = Arc::clone(&db);
        let sid_for_load = session_id.clone();
        let session_data =
            tokio::task::spawn_blocking(move || db_for_load.get_session_with_data(&sid_for_load))
                .await;

        let mut session_data = match session_data {
            Ok(Ok(data)) => data,
            Ok(Err(e)) => {
                tracing::error!(session_id, "failed to load session data for audit: {e}");
                return;
            }
            Err(e) => {
                tracing::error!(session_id, "spawn_blocking panicked loading session: {e}");
                return;
            }
        };
        // Post-call advice (cadence/phase) IS audit material — the report
        // exists to coach on what live rationing deferred (Pass-2.2
        // feedback) — and the prompt builder renders it in its own
        // never-count-as-ignored section. Duplicate-class drops
        // (similar/anchor/secured — blocked repeats the user never sees
        // anywhere) stay out entirely.
        session_data
            .nudges
            .retain(|n| matches!(n.suppressed.as_deref(), None | Some("cadence") | Some("phase") | Some("genre")));
        session_data
            .guidance
            .retain(|g| matches!(g.suppressed.as_deref(), None | Some("cadence") | Some("phase") | Some("genre")));
        merge_advice_cards_for_audit(&mut session_data);

        if session_data.utterances.is_empty() {
            tracing::info!(session_id = %session_id, reason = "no_transcript", "audit.skipped");
            let _ = app_handle.emit(
                "session:audit_skipped",
                serde_json::json!({ "session_id": session_id, "reason": "no_transcript" }),
            );
            return;
        }

        let client = reqwest::Client::new();
        let audit_started_at = std::time::Instant::now();

        // Classification-routed generation (Pass 2): every session with a
        // transcript gets a report — including General sessions, whose
        // Pass 1 skip is gone. The report's frame follows the post-call
        // classification, not the live mode.
        let audit_json_result = generate_audit_routed(
            &app_handle,
            &db,
            &install_id_str,
            &client,
            &snapshot,
            &session_id,
            &session_data,
            None,
        )
        .await;
        let audit_elapsed_ms = audit_started_at.elapsed().as_millis().min(u32::MAX as u128) as u32;

        match audit_json_result {
            Ok((audit_json, usage, meta)) => {
                let db_for_insert = Arc::clone(&db);
                let sid_for_insert = session_id.clone();
                let json_for_insert = audit_json.clone();
                if let Err(e) = tokio::task::spawn_blocking(move || {
                    db_for_insert.insert_audit(&sid_for_insert, &json_for_insert)
                })
                .await
                {
                    tracing::error!(session_id = %session_id, error = %e, "failed to persist audit");
                    let _ = app_handle.emit(
                        "session:audit_failed",
                        serde_json::json!({ "session_id": session_id, "reason": "database error" }),
                    );
                    return;
                }

                tracing::info!(session_id = %session_id, "audit.persisted");
                if let Some(t) = telemetry_client(&app_handle) {
                    t.emit(telemetry::Event::AuditGenerated(tel::AuditGeneratedAttrs {
                        duration_ms: audit_elapsed_ms,
                        model: audit_model.clone(),
                        success: true,
                        regenerated: false,
                        classified_type: meta.classified_type,
                        confidence: meta.confidence,
                        frame: meta.frame,
                        matched_live_mode: meta.matched_live_mode,
                        mode_overridden: meta.mode_overridden,
                    }));
                    t.emit(telemetry::Event::ModelCallCompleted(
                        tel::ModelCallCompletedAttrs {
                            surface: tel::ProviderSurface::Audit,
                            model: audit_model.clone(),
                            prompt_tokens: usage.prompt_tokens,
                            completion_tokens: usage.completion_tokens,
                            cached_tokens: usage.cached_tokens,
                            latency_ms: audit_elapsed_ms,
                            success: true,
                        },
                    ));
                }

                // Emit event to frontend
                let mut audit_value: serde_json::Value =
                    serde_json::from_str(&audit_json).unwrap_or_else(|_| serde_json::json!({}));
                if audit_value.get("mode").is_none() {
                    audit_value["mode"] = serde_json::Value::String("discovery".to_string());
                }
                let event = AuditReadyEvent {
                    session_id: session_id.clone(),
                    audit: audit_value,
                };
                let _ = app_handle.emit("session:audit_ready", &event);
            }
            Err(e) => {
                let reason = e.to_string();
                tracing::error!(session_id = %session_id, error = %reason, "audit generation failed");
                let _ = app_handle.emit(
                    "session:audit_failed",
                    serde_json::json!({ "session_id": session_id, "reason": reason }),
                );
                if let Some(t) = telemetry_client(&app_handle) {
                    t.emit(telemetry::Event::AuditGenerated(tel::AuditGeneratedAttrs {
                        duration_ms: audit_elapsed_ms,
                        model: audit_model.clone(),
                        success: false,
                        regenerated: false,
                        classified_type: None,
                        confidence: None,
                        frame: None,
                        matched_live_mode: None,
                        mode_overridden: None,
                    }));
                    t.emit(telemetry::Event::ProviderError(tel::ProviderErrorAttrs {
                        surface: tel::ProviderSurface::Audit,
                        code: classify_error(&reason),
                    }));
                    t.emit(telemetry::Event::ModelCallCompleted(
                        tel::ModelCallCompletedAttrs {
                            surface: tel::ProviderSurface::Audit,
                            model: audit_model.clone(),
                            prompt_tokens: 0,
                            completion_tokens: 0,
                            cached_tokens: 0,
                            latency_ms: audit_elapsed_ms,
                            success: false,
                        },
                    ));
                }
            }
        }
    });
}

/// Map an upstream error string to a short, snake_case code for the
/// `provider_error.code` telemetry field. Strict allow-list — anything
/// that doesn't match a known prefix becomes `unknown` so we never
/// leak raw provider error text (which can contain account ids,
/// stack traces, or other sensitive bits).
pub(crate) fn classify_error(msg: &str) -> String {
    let lc = msg.to_ascii_lowercase();
    if lc.contains("rate limit") || lc.contains("429") {
        "rate_limited"
    } else if lc.contains("401") || lc.contains("unauthorized") || lc.contains("invalid api key") {
        "auth_failed"
    } else if lc.contains("timeout") || lc.contains("timed out") {
        "timeout"
    } else if lc.contains("connect") || lc.contains("dns") || lc.contains("network") {
        "network_error"
    } else if lc.contains("503") || lc.contains("502") || lc.contains("server error") {
        "upstream_5xx"
    } else if lc.contains("parse") || lc.contains("decode") || lc.contains("json") {
        "parse_error"
    } else {
        "unknown"
    }
    .to_string()
}

// ── State for tracking active sessions ────────────────────────────────

struct ActiveSession {
    cancel_tx: watch::Sender<bool>,
    started_at: chrono::DateTime<chrono::Utc>,
    mic_muted: Arc<AtomicBool>,
    /// While true, both audio channels are silenced before they reach
    /// Deepgram, so nothing transcribes and the coach loop has no new
    /// input — a soft pause that keeps the session (and the Deepgram
    /// stream) alive, unlike Stop.
    paused: Arc<AtomicBool>,
    /// Per-channel capture tally for live stereo sessions. Read at stop to
    /// flag a silently-dead system channel (the other party missing) in
    /// `session_ended` telemetry. Stays zero on mono/replay sessions.
    audio_health: Arc<crate::audio::channel_health::AudioChannelHealth>,
    /// Distinct remote diarizer speakers seen (Speechmatics channel mode;
    /// None on Deepgram) — read at stop for `remote_speaker_count` telemetry.
    remote_count: Option<speechmatics::RemoteSpeakerCount>,
    /// Which provider actually ran, and whether a configured Speechmatics
    /// session degraded to Deepgram (token/connect failure).
    transcription_provider: tel::TranscriptionProvider,
    sm_fallback: bool,
    /// macOS capture path chosen at start (`StartedAudio::capture_path`),
    /// read at stop for `session_ended` telemetry. None on non-macOS,
    /// file-replay, and practice sessions.
    capture_path: Option<tel::CapturePath>,
    /// Practice sessions only: the engine's behavioral counters, read at
    /// stop for `practice_session_ended`. None for every other session.
    practice_counters: Option<Arc<crate::practice::turn::Counters>>,
    /// Coach suppression-drop counters, read at stop and persisted on the
    /// session row + `session_ended` telemetry. None only when no coach
    /// layer ran (uncoached practice) — "no coach" stays distinguishable
    /// from "coach never dropped anything".
    coach_drop_counters: Option<Arc<crate::coach::counters::CoachDropCounters>>,
}

type SessionMap = Arc<Mutex<HashMap<String, ActiveSession>>>;

fn get_session_map(app: &tauri::AppHandle) -> SessionMap {
    if let Some(map) = app.try_state::<SessionMap>() {
        Arc::clone(&map)
    } else {
        let map: SessionMap = Arc::new(Mutex::new(HashMap::new()));
        app.manage(map.clone());
        map
    }
}

// ── Activation commands ───────────────────────────────────────────────
//
// Per-user activation flow: tester is emailed an activation code by
// the admin, pastes it on first launch, the desktop POSTs to
// /v1/activate and stores the returned (install_id, auth_token) in
// the OS keychain. Subsequent proxy calls send the token as Bearer
// auth (see backend::proxy_post). Sharing the binary doesn't share
// access — keychain entries don't follow a copied app data folder.

#[derive(serde::Serialize)]
pub struct ActivationStatus {
    pub activated: bool,
}

/// True when the keychain holds a (install_id, token) pair. The
/// frontend gates access to the rest of the app on this flag.
///
/// The keychain read can block on a macOS system prompt — e.g. after a
/// signing-identity change, or when a differently-signed local dev build
/// touched the same `com.nugget.app` item, leaving the ACL mismatched. A
/// synchronous read on the async executor would then hang this gate
/// forever, leaving the UI stuck on its blank loading state (the gate
/// renders nothing until `activated` resolves). So we run it off the
/// executor and time-bound it: if the read hasn't returned in a few
/// seconds (a prompt is pending), we degrade to "not activated" so the
/// Activation screen appears instead of a blank window. The user can then
/// re-activate, which rewrites the token under the current signature and
/// clears the prompt. See docs/DISTRIBUTION.md → "Signing identity
/// stability".
#[tauri::command]
pub async fn get_activation_status() -> Result<ActivationStatus, String> {
    if crate::backend::is_local() {
        return Ok(ActivationStatus { activated: true });
    }
    let read = tokio::task::spawn_blocking(crate::store::auth_token::read);
    match tokio::time::timeout(std::time::Duration::from_secs(4), read).await {
        Ok(Ok(Ok(stored))) => Ok(ActivationStatus {
            activated: stored.is_some(),
        }),
        Ok(Ok(Err(e))) => Err(format!("keychain read: {e}")),
        Ok(Err(join_err)) => Err(format!("keychain read task failed: {join_err}")),
        Err(_elapsed) => {
            tracing::warn!(
                "activation status: keychain read timed out (a system prompt is \
                 likely pending) — treating as not activated so the UI can recover"
            );
            Ok(ActivationStatus { activated: false })
        }
    }
}

/// Redeem an activation code. On success, persists the returned
/// install_id + auth_token to the keychain AND mirrors the
/// install_id into settings.privacy.install_id so existing code that
/// reads it from settings continues to work without a refactor.
#[tauri::command]
pub async fn activate_with_code(
    app: tauri::AppHandle,
    email: String,
    code: String,
) -> Result<(), String> {
    let email = email.trim().to_lowercase();
    let code = code.trim().to_string();
    if email.is_empty() || code.is_empty() {
        return Err("missing email or code".into());
    }
    let (install_id, token) = crate::backend::redeem_activation_code(&email, &code)
        .await
        .map_err(|e| format!("activation failed: {e}"))?;
    crate::store::auth_token::write(&install_id, &token)
        .map_err(|e| format!("keychain write: {e}"))?;
    // Mirror install_id into settings so the rest of the codebase
    // (telemetry, /admin/installs-ui display, About panel) keeps
    // working with no further changes.
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("data_dir: {e}"))?;
    let mut settings =
        crate::store::settings::load_or_default(data_dir.clone()).unwrap_or_default();
    settings.privacy.install_id = Some(install_id.clone());
    let _ = crate::store::settings::save(&data_dir, &settings);

    // The telemetry client was built in setup() from the pre-activation
    // settings UUID and holds it for the life of the process. Repoint it
    // now, or this whole first session — onboarding, first call, first
    // audit — reports under an id the backend has never seen.
    if let Some(telemetry) = telemetry_client(&app) {
        telemetry.set_install_id(install_id.clone());
    }

    // Deepgram is backend-managed: the desktop mints a short-lived grant
    // token per session (see run_live_recording), so there's nothing to
    // pre-fetch or cache at activation.
    Ok(())
}

/// Forget the stored token. Surfaces the activation screen on next
/// launch. Used as a recovery path when a tester's token is revoked
/// server-side and they need to re-activate with a new code.
#[tauri::command]
pub async fn clear_activation() -> Result<(), String> {
    crate::store::auth_token::clear().map_err(|e| format!("keychain clear: {e}"))
}

fn google_install_id(app: &tauri::AppHandle) -> String {
    app.path()
        .app_data_dir()
        .ok()
        .and_then(|d| crate::store::settings::load_or_default(d).ok())
        .and_then(|s| s.privacy.install_id)
        .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize)]
pub struct GoogleCalendarStatus {
    pub enabled: bool,
    pub connected: bool,
    pub email: Option<String>,
}

/// Begin connecting Google Calendar. Returns the consent URL for the
/// frontend to open in the system browser; the frontend then polls
/// `get_google_calendar_status` until `connected` flips true.
#[tauri::command]
pub async fn google_calendar_start(app: tauri::AppHandle) -> Result<String, String> {
    let install_id = google_install_id(&app);
    crate::backend::google_calendar_start(&install_id)
        .await
        .map_err(|e| format!("google start failed: {e}"))
}

/// Fetch the live connection state from the backend and mirror it into
/// settings (so the poller + UI stay in sync). Fires the connected
/// telemetry on the not-connected → connected transition. Falls back to
/// the cached mirror if the backend is unreachable so the UI doesn't flap.
#[tauri::command]
pub async fn get_google_calendar_status(
    app: tauri::AppHandle,
) -> Result<GoogleCalendarStatus, String> {
    let install_id = google_install_id(&app);
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("data_dir: {e}"))?;
    let mut settings =
        crate::store::settings::load_or_default(data_dir.clone()).unwrap_or_default();

    match crate::backend::google_calendar_status(&install_id).await {
        Ok(status) => {
            let was_connected = settings.integrations.google_calendar.connected;
            settings.integrations.google_calendar.connected = status.connected;
            settings.integrations.google_calendar.enabled = status.connected;
            settings.integrations.google_calendar.google_email = status.email.clone();
            let _ = crate::store::settings::save(&data_dir, &settings);
            if status.connected && !was_connected {
                if let Some(t) = telemetry_client(&app) {
                    t.emit(telemetry::Event::GoogleCalendarConnected {});
                }
            }
            Ok(GoogleCalendarStatus {
                enabled: status.connected,
                connected: status.connected,
                email: status.email,
            })
        }
        Err(e) => {
            tracing::warn!("google status fetch failed: {e}");
            let gc = &settings.integrations.google_calendar;
            Ok(GoogleCalendarStatus {
                enabled: gc.enabled,
                connected: gc.connected,
                email: gc.google_email.clone(),
            })
        }
    }
}

/// Disconnect Google Calendar: revokes + deletes the token server-side
/// (best effort) and clears the local mirror + opt-in so the poller stops.
#[tauri::command]
pub async fn disconnect_google_calendar(app: tauri::AppHandle) -> Result<(), String> {
    let install_id = google_install_id(&app);
    if let Err(e) = crate::backend::google_calendar_disconnect(&install_id).await {
        // Non-fatal: still clear locally so the user can always disconnect.
        tracing::warn!("google disconnect (backend): {e}");
    }
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("data_dir: {e}"))?;
    let mut settings =
        crate::store::settings::load_or_default(data_dir.clone()).unwrap_or_default();
    settings.integrations.google_calendar.connected = false;
    settings.integrations.google_calendar.enabled = false;
    settings.integrations.google_calendar.google_email = None;
    let _ = crate::store::settings::save(&data_dir, &settings);
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::GoogleCalendarDisconnected {});
    }
    Ok(())
}

/// Record that the user dismissed the connect-Google-Calendar banner. The
/// dismissal state itself is persisted in settings by the frontend; this
/// only emits the telemetry signal. `permanent` = "Don't show again" vs the
/// ✕ snooze.
#[tauri::command]
pub async fn record_calendar_prompt_dismissed(
    app: tauri::AppHandle,
    permanent: bool,
) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::CalendarConnectPromptDismissed { permanent });
    }
    Ok(())
}

/// Fetch upcoming calendar events for the "Upcoming" list. Returns the
/// backend `{ connected, events }` shape; not-connected / empty is not an
/// error (the UI just shows the connect prompt or nothing).
#[tauri::command]
pub async fn get_upcoming_calendar_events(
    app: tauri::AppHandle,
    window_minutes: u32,
) -> Result<crate::backend::GoogleEvents, String> {
    let install_id = google_install_id(&app);
    crate::backend::google_calendar_events(&install_id, window_minutes)
        .await
        .map_err(|e| format!("upcoming events fetch failed: {e}"))
}

/// The user hit "Start now" on an event in the Upcoming list. Emits the
/// telemetry signal so we can tell whether the surface drives recordings.
#[tauri::command]
pub async fn record_upcoming_call_started(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::UpcomingCallStarted {});
    }
    Ok(())
}

/// The user opened the custom-mode builder from the Practice setup screen.
#[tauri::command]
pub async fn record_practice_create_mode_clicked(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::PracticeCreateModeClicked);
    }
    Ok(())
}

/// Record that the user finished the first-launch onboarding flow.
/// Invoked from the frontend when the final onboarding step writes
/// `nugget.onboardingSeen`. Telemetry is Rust-only, so the webview
/// can't emit directly — it calls this. See the caveat on
/// `Event::OnboardingCompleted` about the first-session stub client.
#[tauri::command]
pub async fn mark_onboarding_complete(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::OnboardingCompleted {});
    }
    Ok(())
}

/// Records that the user opened a collapsed post-call surface (the report's
/// "Deeper report", or the ask bar's history). Telemetry is Rust-only, so the
/// webview calls this rather than emitting directly. Best-effort: never block
/// a UI toggle on it.
#[tauri::command]
pub async fn record_report_surface_opened(
    app: tauri::AppHandle,
    surface: String,
    mode: String,
) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::ReportSurfaceOpened(
            telemetry::ReportSurfaceOpenedAttrs { surface, mode },
        ));
    }
    Ok(())
}

/// Per-permission status returned to the frontend from
/// `request_onboarding_permissions`. Strings keep the wire shape stable
/// even as we add platforms / permission kinds.
///
/// Values:
/// - `"granted"`  — permission is available right now (OS won't reprompt)
/// - `"prompted"` — the OS prompt was shown; user's answer is async
/// - `"denied"`   — permission is currently denied (user must change in OS settings)
/// - `"not_applicable"` — this platform doesn't need a separate prompt
///                        (e.g. screen recording on Windows)
#[derive(Debug, Clone, Serialize)]
pub struct OnboardingPermissionStatus {
    pub mic: String,
    pub screen_recording: String,
    pub notifications: String,
}

/// Triggers OS permission prompts during the onboarding flow so the
/// user grants everything in one focused step instead of being surprised
/// by a mic prompt on their first session.
///
/// **macOS**:
/// - Mic: opens a one-shot cpal input stream which triggers the system
///   audio prompt as a side effect; the stream is dropped immediately
///   (we never capture a sample). If permission was previously denied,
///   building the stream errors — we surface that as `"denied"`.
/// - Screen Recording: reuses
///   `meeting_detector::window_scan_macos::preflight_screen_recording_permission`
///   which calls `CGRequestScreenCaptureAccess`. The OS shows its prompt
///   if undetermined; the granted-after-relaunch caveat still applies.
/// - Notifications: reuses `meeting_detector::ensure_notification_permission`.
///
/// **Windows**: mic access is gated by a global Settings → Privacy
/// switch, not a per-app prompt, so the best we can do is probe a cpal
/// stream and report whether it opens. Screen recording has no
/// equivalent prompt; we report `not_applicable`.
///
/// This command is idempotent — invoking it again after the user has
/// already answered is harmless; the OS just doesn't reprompt.
#[tauri::command]
pub async fn request_onboarding_permissions(
    app: tauri::AppHandle,
) -> Result<OnboardingPermissionStatus, String> {
    // ── Mic ─────────────────────────────────────────────────────────
    // Run the cpal probe on a blocking task — cpal's CoreAudio backend
    // does blocking work on the calling thread, and we don't want to
    // wedge the tokio runtime even briefly.
    let mic = tokio::task::spawn_blocking(probe_mic_permission)
        .await
        .map_err(|e| format!("mic probe join: {e}"))?;

    // ── Screen Recording (macOS only) ──────────────────────────────
    let screen_recording = {
        #[cfg(target_os = "macos")]
        {
            // preflight_screen_recording_permission returns true iff
            // permission is currently granted; it also calls
            // CGRequestScreenCaptureAccess as a side effect when it
            // isn't, surfacing the system prompt to the user.
            if crate::meeting_detector::window_scan_macos::preflight_screen_recording_permission() {
                "granted".to_string()
            } else {
                "prompted".to_string()
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            "not_applicable".to_string()
        }
    };

    // ── Notifications ───────────────────────────────────────────────
    // ALWAYS call request_permission first rather than short-circuiting
    // on a Granted permission_state read. macOS's UNUserNotificationCenter
    // returns `.authorized` by default for app bundles that haven't yet
    // called `requestAuthorization`, so a bare permission_state query can
    // report "Granted" before the prompt has actually fired. Calling
    // request_permission is idempotent for already-determined apps —
    // safe to invoke every time.
    // Drive the modern macOS authorization prompt (UNUserNotificationCenter)
    // in addition to the plugin's request — meeting banners are delivered
    // through the modern center, so it must be the one that's authorized.
    crate::meeting_detector::request_notification_authorization(&app);

    let notifications = match app.notification().request_permission() {
        Ok(tauri_plugin_notification::PermissionState::Granted) => "granted".to_string(),
        Ok(tauri_plugin_notification::PermissionState::Denied) => "denied".to_string(),
        _ => "prompted".to_string(),
    };

    // macOS only adds an app to System Settings → Notifications after at
    // least one notification has actually been delivered — requestAuthorization
    // alone is not enough. Send a one-time "Nugget is ready" notification
    // so the app shows up in the user's notification preferences and the
    // user can verify the channel works end-to-end. Prefer the modern
    // delivery path (matches how meeting banners are sent); fall back to
    // the plugin when it's unavailable (dev / non-macOS).
    let title = "Nugget is ready";
    let body = "Notifications enabled. You'll see meeting alerts and live nudges here.";
    if !crate::meeting_detector::deliver_app_notification(&app, title, body, "nugget.registration")
    {
        if let Err(e) = app.notification().builder().title(title).body(body).show() {
            tracing::warn!("registration notification failed: {e}");
        }
    }

    Ok(OnboardingPermissionStatus {
        mic,
        screen_recording,
        notifications,
    })
}

/// Open + immediately drop a cpal default-input stream. The side effect
/// on macOS is the system mic-permission prompt firing on first call;
/// on Windows the side effect is verifying that the global Settings
/// privacy switch lets us at the mic. Returns one of the status strings
/// documented on `OnboardingPermissionStatus`.
fn probe_mic_permission() -> String {
    use cpal::traits::{DeviceTrait, HostTrait};

    let host = cpal::default_host();
    let device = match host.default_input_device() {
        Some(d) => d,
        None => return "denied".to_string(),
    };

    // Pick the device's preferred config and build a stream with a
    // no-op data callback. Building the stream is what triggers the
    // permission prompt on macOS; we never play() it, so no samples
    // are read. The stream is dropped at end-of-scope.
    let config = match device.default_input_config() {
        Ok(c) => c.config(),
        Err(_) => return "denied".to_string(),
    };

    let result = device.build_input_stream(
        &config,
        |_data: &[f32], _: &cpal::InputCallbackInfo| {
            // never invoked — we never call .play()
        },
        |_err| { /* errors are swallowed for the onboarding probe */ },
        None,
    );

    match result {
        Ok(_stream) => {
            // Stream built — permission is granted OR the OS just
            // surfaced the prompt and assumes a tentative-grant
            // pending the user's response. Either way, the prompt
            // path has been taken — frontend treats this as a
            // success state.
            "granted".to_string()
        }
        Err(_) => "denied".to_string(),
    }
}

// ── File session pipeline ─────────────────────────────────────────────

#[tauri::command]
pub async fn start_file_session(
    app: tauri::AppHandle,
    file_path: String,
    mode: Option<String>,
) -> Result<String, String> {
    let session_id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now();
    let session_mode = mode.as_deref().unwrap_or("discovery");

    if let Some(t) = telemetry_client(&app) {
        let (mode_kind, custom_mode_id) =
            mode_telemetry(&crate::coach::SessionMode::from_wire(session_mode));
        t.emit(telemetry::Event::SessionStarted(tel::SessionStartedAttrs {
            source: tel::SessionSource::File,
            audio_layout: tel::AudioLayout::Mono,
            platform_audio_fallback: false,
            mono_reason: None,
            mode_kind,
            custom_mode_id,
            is_practice: false,
        }));
    }

    // Persist session to SQLite
    let db = app.state::<Arc<Store>>();
    let db_ref = Arc::clone(&db);
    let sid_for_db = session_id.clone();
    let started_str = now.to_rfc3339();
    let title = default_session_title(chrono::Local::now());
    let mode_for_db = session_mode.to_string();
    tokio::task::spawn_blocking(move || {
        db_ref.create_session(&sid_for_db, &started_str, &title, None, None, &mode_for_db)
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))?;

    // Per-surface model configuration is fetched from the backend
    // (admin-controlled) once per session. Falls back to defaults if
    // the backend is unreachable, so the app still works offline-ish.
    let settings = load_settings_sync(&app);
    let install_id_str = settings.privacy.install_id.clone().unwrap_or_default();
    let snapshot = surface_models(&app).await;
    let coach_assignment = backend::assignment_for(&snapshot, "live");
    let guidance_assignment = backend::assignment_for(&snapshot, "guidance");
    let coach_model = coach_assignment.model;
    let guidance_model = guidance_assignment.model;
    let coach_notifications_enabled = settings.coach.coach_notifications;
    let founder_context = crate::coach::founder_prompt_context(&settings.founder);

    // Same coach-layer resolution as the live path — a missing custom
    // mode fails before any decode/Deepgram work happens.
    let parsed_mode = crate::coach::SessionMode::from_wire(session_mode);
    let coach_target = match &parsed_mode {
        crate::coach::SessionMode::Builtin(b) => CoachTarget::Builtin(*b),
        crate::coach::SessionMode::Custom(id) => {
            let cm = load_custom_mode_sync(&app, id)
                .ok_or_else(|| format!("custom mode '{id}' not found"))?;
            CoachTarget::Custom(cm)
        }
    };

    // Deterministic lexical "avoid" rules (custom modes only) run per
    // utterance off the LLM tick. None for built-ins / modes without them.
    let lexical_matcher: Option<crate::coach::lexical::LexicalMatcher> = match &coach_target {
        CoachTarget::Custom(cm) => Some(crate::coach::lexical::LexicalMatcher::from_mode(cm))
            .filter(|m| !m.is_empty()),
        _ => None,
    };

    // Decode the audio file on a blocking thread (symphonia is sync)
    let path = PathBuf::from(&file_path);
    let (pcm_f32, _sample_rate) =
        tokio::task::spawn_blocking(move || file_source::decode_mp3(&path))
            .await
            .map_err(|e| format!("decode task panicked: {e}"))?
            .map_err(|e| format!("failed to decode audio: {e}"))?;

    // Convert to i16 for Deepgram
    let pcm_i16 = deepgram::f32_to_i16(&pcm_f32);

    // Connect the transcription provider. File playback is a single mixed
    // mono stream, which can't feed channel_and_speaker, so this always
    // resolves to Deepgram (mono diarization). Short-lived tokens; long-lived
    // keys never reach the desktop.
    let conn = connect_transcription(
        &install_id_str,
        &settings.transcription.provider,
        ChannelLayout::Mono,
    )
    .await?;
    let audio_tx = match conn.sink {
        AudioSink::Deepgram(tx) => tx,
        AudioSink::Speechmatics(_) => {
            return Err("file replay expects the mono Deepgram path".to_string())
        }
    };
    let mut utterance_rx = conn.utterance_rx;
    let session_remote_count = conn.remote_count;
    let session_provider = conn.provider;
    let session_sm_fallback = conn.sm_fallback;

    // Cancellation — coach-layer tasks get a per-generation channel
    // inside `spawn_coach_layer`; only session-level tasks subscribe here.
    let (cancel_tx, cancel_rx_coach_layer) = watch::channel(false);
    let cancel_rx_audio = cancel_tx.subscribe();
    let cancel_rx_cap = cancel_tx.subscribe();
    let cancel_rx_selector = cancel_tx.subscribe();
    // Suppression-drop counters — session-level like the surface gate, so
    // the counts span coach swaps; snapshotted at stop.
    let coach_drop_counters = Arc::new(crate::coach::counters::CoachDropCounters::default());
    // Track this session
    let session_map = get_session_map(&app);
    {
        let mut map = session_map.lock().await;
        map.insert(
            session_id.clone(),
            ActiveSession {
                cancel_tx,
                started_at: now,
                mic_muted: Arc::new(AtomicBool::new(false)),
                paused: Arc::new(AtomicBool::new(false)),
                audio_health: Arc::new(crate::audio::channel_health::AudioChannelHealth::default()),
                remote_count: session_remote_count,
                transcription_provider: session_provider,
                sm_fallback: session_sm_fallback,
                // File replay is a decoded-file mono stream, not a macOS
                // capture path.
                capture_path: None,
                practice_counters: None,
                coach_drop_counters: Some(Arc::clone(&coach_drop_counters)),
            },
        );
    }

    // Hard cap safety net — independent of the meeting-detector
    // auto-stop heuristic. Settings-driven; default 4 hours.
    if let Some(max_hours) = settings.meeting_detection.max_session_hours {
        spawn_cap_watchdog(app.clone(), session_id.clone(), cancel_rx_cap, max_hours);
    }

    // Shared transcript buffer for the coach
    let buffer = Arc::new(Mutex::new(TranscriptBuffer::new()));

    // Coach output channels
    let (nudge_tx, mut nudge_rx) = tokio::sync::mpsc::unbounded_channel::<NudgeMsg>();
    let (stats_tx, mut stats_rx) = tokio::sync::mpsc::unbounded_channel::<SpeakerStats>();
    // Lexical matcher fires nudges into the same channel as the coach loop.
    let lexical_nudge_tx = nudge_tx.clone();

    // Cross-stream cadence gate shared by the nudge + guidance emit loops.
    // Source-tiered floor (see coach::gate). Session-level (the forwarders
    // capture it); the coach layer sets the per-mode floors in place.
    let surface_gate = Arc::new(std::sync::Mutex::new(crate::coach::gate::SurfaceGate::new(
        crate::coach::gate::GateConfig::for_mode(session_mode),
    )));

    // File replays are diarized recordings of real calls, so the
    // counterpart is always "captured" for the General observer's
    // talk-ratio guard.
    let coach_ctx = CoachLayerCtx {
        app: app.clone(),
        install_id: install_id_str.clone(),
        coach_model,
        guidance_model,
        founder_context,
        context_for_prompts: None,
        cross_call_context: None,
        buffer: Arc::clone(&buffer),
        nudge_tx: nudge_tx.clone(),
        stats_tx: stats_tx.clone(),
        session_id: session_id.clone(),
        db: Arc::clone(&db),
        coach_notifications_enabled,
        surface_gate: Arc::clone(&surface_gate),
        drop_counters: Arc::clone(&coach_drop_counters),
        counterpart_captured: true,
    };
    let auto_select = live_selector_eligible(
        settings.coach.auto_select_coach,
        &parsed_mode,
        coach_ctx.counterpart_captured,
        false,
    );
    let coach_handle =
        spawn_coach_layer(&coach_ctx, coach_target, cancel_rx_coach_layer, 0, None).await;
    if auto_select {
        tokio::spawn(run_coach_selector(
            coach_ctx.clone(),
            coach_handle,
            cancel_rx_selector,
        ));
    }

    // Spawn audio sender — streams at real-time pace
    let chunk_size = deepgram::chunk_size();
    tokio::spawn(async move {
        let cancel = cancel_rx_audio;
        for chunk in pcm_i16.chunks(chunk_size) {
            if *cancel.borrow() {
                break;
            }
            if audio_tx.send(chunk.to_vec()).await.is_err() {
                break;
            }
            // ~100ms per chunk to simulate real-time playback
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // Drop the sender to signal end-of-stream
        drop(audio_tx);
        tracing::info!("audio file streaming complete");
    });

    // Spawn utterance forwarding -> frontend events + coach buffer + SQLite
    let app_for_utterances = app.clone();
    let buffer_for_utterances = Arc::clone(&buffer);
    let sid_for_utterances = session_id.clone();
    let db_for_utterances = Arc::clone(&db);
    tokio::spawn(async move {
        let mut lexical_matcher = lexical_matcher;
        while let Some(u) = utterance_rx.recv().await {
            let speaker_str = match u.speaker {
                SpeakerId::Founder => "founder",
                SpeakerId::Prospect => "prospect",
                SpeakerId::Unknown => "unknown",
            };
            let event = UtteranceEvent {
                speaker: speaker_str.to_string(),
                text: u.text.clone(),
                t_start: u.t_start,
                t_end: u.t_end,
                is_final: u.is_final,
                remote_label: u.remote_label,
            };

            let _ = app_for_utterances.emit("transcript:utterance", &event);

            if u.is_final {
                // Deterministic lexical "avoid" rules: fire per occurrence,
                // off the LLM tick / debounce.
                if let Some(matcher) = lexical_matcher.as_mut() {
                    for nudge in matcher.on_utterance(&u.text, u.speaker, u.t_end) {
                        let _ = lexical_nudge_tx.send(NudgeMsg::Live(nudge));
                    }
                }
                let db = Arc::clone(&db_for_utterances);
                let sid = sid_for_utterances.clone();
                let speaker = speaker_str.to_string();
                let text = u.text.clone();
                let t_start = u.t_start;
                let t_end = u.t_end;
                let remote_label = u.remote_label;
                if let Err(e) = tokio::task::spawn_blocking(move || {
                    if let Err(e) = db.insert_utterance(&sid, &speaker, &text, t_start, t_end, remote_label) {
                        tracing::error!("failed to persist utterance: {e}");
                    }
                })
                .await
                {
                    tracing::error!("utterance persistence task failed: {e}");
                }

                let mut buf = buffer_for_utterances.lock().await;
                buf.push(u);
            }
        }
        // Deepgram stream ended
        let _ = app_for_utterances.emit("session:complete", &sid_for_utterances);
        tracing::info!("session complete");
    });

    // Spawn nudge forwarding -> frontend events + SQLite
    let app_for_nudges = app.clone();
    let db_for_nudges = Arc::clone(&db);
    let sid_for_nudges = session_id.clone();
    let coach_notify_file = coach_notifications_enabled;
    let surface_gate_nudges = Arc::clone(&surface_gate);
    let drop_counters_nudges = Arc::clone(&coach_drop_counters);
    tokio::spawn(async move {
        while let Some(msg) = nudge_rx.recv().await {
            let mut nudge = match msg {
                NudgeMsg::Live(n) => n,
                // Loop-level state-mask drop: persisted flagged, never
                // emitted (the review's post-call advice surface).
                NudgeMsg::Suppressed(n, reason) => {
                    let _ = persist_nudge_row(&db_for_nudges, &sid_for_nudges, &n, Some(reason))
                        .await;
                    continue;
                }
            };
            let admission = match gate_admit_nudge(&surface_gate_nudges, &drop_counters_nudges, &nudge)
            {
                NudgeGateOutcome::Admit { demoted } => NudgeAdmissionView { demoted },
                NudgeGateOutcome::Suppress { reason } => {
                    // Persisted flagged, never emitted — the review's
                    // post-call advice section shows what the live
                    // rationing withheld.
                    let _ =
                        persist_nudge_row(&db_for_nudges, &sid_for_nudges, &nudge, Some(reason))
                            .await;
                    continue;
                }
            };
            // Persist first so the emitted event carries the real DB id
            // (dismiss/expand need it) — same pattern as guidance cards.
            // Persist BEFORE demotion rendering: the row keeps the
            // upstream severity.
            let nudge_id =
                persist_nudge_row(&db_for_nudges, &sid_for_nudges, &nudge, None).await;
            let notify_allowed = apply_demotion_rendering(&mut nudge, admission.demoted);
            let event = NudgeEvent {
                id: nudge_id,
                emoji: nudge.emoji.clone(),
                label: nudge.label.clone(),
                text: nudge.text.clone(),
                severity: nudge.severity.clone(),
                rule: nudge.rule.clone(),
                evidence_quote: nudge.evidence_quote.clone(),
                t_anchor: nudge.t_anchor,
                nudge_type: nudge.nudge_type.clone(),
            };
            let _ = app_for_nudges.emit("coach:nudge", &event);

            if coach_notify_file && notify_allowed {
                fire_nudge_notification(&app_for_nudges, &nudge);
            }
        }
    });

    // Spawn stats forwarding -> frontend events
    let app_for_stats = app.clone();
    tokio::spawn(async move {
        while let Some(stats) = stats_rx.recv().await {
            let event = SpeakerStatsEvent {
                founder_ratio: stats.founder_ratio,
                total_seconds: stats.total_seconds,
            };
            let _ = app_for_stats.emit("transcript:speaker_stats", &event);
        }
    });

    Ok(session_id)
}

#[tauri::command]
pub async fn stop_file_session(app: tauri::AppHandle, session_id: String) -> Result<(), String> {
    let session_map = get_session_map(&app);
    let mut map = session_map.lock().await;
    if let Some(session) = map.remove(&session_id) {
        let _ = session.cancel_tx.send(true);
        let duration_sec = chrono::Utc::now()
            .signed_duration_since(session.started_at)
            .num_seconds();
        tracing::info!(session_id, "file session stopped");

        let db = app.state::<Arc<Store>>();
        let db = Arc::clone(&db);
        let sid = session_id.clone();
        let sid_for_counts = session_id.clone();
        let db_for_counts = Arc::clone(&db);
        let db_for_drops = Arc::clone(&db);
        let ended = chrono::Utc::now().to_rfc3339();
        // File-replay sessions only ever stop via the user's own Stop
        // button — there's no auto-stop/cap path wired into the replay UI.
        tokio::task::spawn_blocking(move || {
            if let Err(e) = db.finish_session(&sid, &ended, duration_sec, "user_stop") {
                tracing::error!("failed to finish session in db: {e}");
            }
        })
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?;

        let drop_snapshot = session.coach_drop_counters.as_ref().map(|c| c.snapshot());
        persist_coach_drop_counts(&db_for_drops, &session_id, drop_snapshot);

        if let Some(t) = telemetry_client(&app) {
            let counts = tokio::task::spawn_blocking(move || {
                db_for_counts.session_telemetry_counts(&sid_for_counts)
            })
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default();
            // Replay sessions are mono — no system channel to judge.
            t.emit(telemetry::Event::SessionEnded(tel::SessionEndedAttrs {
                duration_sec: duration_sec.max(0) as u32,
                nudge_count: counts.nudge_count,
                dismissed_count: counts.dismissed_count,
                nudge_dismissed_count: Some(counts.nudge_dismissed_count),
                nudge_expanded_count: Some(counts.nudge_expanded_count),
                coach_gate_dropped_nudges: drop_snapshot.map(|s| s.gate_nudge),
                coach_gate_dropped_cards: drop_snapshot.map(|s| s.gate_guidance),
                coach_debounce_dropped: drop_snapshot.map(|s| s.debounce),
                coach_similar_dropped_nudges: drop_snapshot.map(|s| s.similar_nudge),
                coach_similar_dropped_cards: drop_snapshot.map(|s| s.similar_guidance),
                coach_answer_grace_dropped: drop_snapshot.map(|s| s.answer_grace),
                coach_probe_settle_dropped: drop_snapshot.map(|s| s.probe_settle),
                coach_exclusion_dropped: drop_snapshot.map(|s| s.exclusion),
                coach_secured_dropped: drop_snapshot.map(|s| s.secured),
                coach_phase_dropped: drop_snapshot.map(|s| s.phase_mask),
                coach_anchor_dropped_nudges: drop_snapshot.map(|s| s.anchor_nudge),
                coach_anchor_dropped_cards: drop_snapshot.map(|s| s.anchor_guidance),
                coach_debounce_dropped_cards: drop_snapshot.map(|s| s.debounce_guidance),
                coach_genre_dropped_cards: drop_snapshot.map(|s| s.genre_guidance),
                coach_dwell_dropped: drop_snapshot.map(|s| s.dwell),
                completed: true,
                sys_channel_silent: None,
                sys_active_pct: None,
                end_reason: tel::EndReason::UserStop,
                transcription_provider: Some(session.transcription_provider),
                sm_fallback: session.sm_fallback.then_some(true),
                remote_speaker_count: session.remote_count.as_ref().map(|c| c.get()),
                is_practice: false,
                capture_path: session.capture_path,
            }));
        }

        spawn_audit_generation(&app, session_id);

        Ok(())
    } else {
        Err(format!("session {session_id} not found"))
    }
}

// ── Practice session pipeline ────────────────────────────────────────
//
// A practice session is a session TYPE, not a mode: it runs the same
// coach layer, forwarders, DB schema, and report pipeline as a live
// call, against a mic-only capture and an AI counterpart whose turns
// the practice engine injects into the merged utterance channel (see
// crate::practice). Gated on `settings.practice.enabled` (default off).

/// Shape of `sessions.practice_json` from Pass 2 on: the persona
/// snapshot plus the session's A/B arm assignment. Pass-1 rows stored
/// the bare persona — readers fall back (see `practice_participants`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PracticeSessionMeta {
    pub persona: crate::practice::persona::PracticePersona,
    pub coached: bool,
    /// Which arm the setup screen pre-selected ("coached" | "uncoached").
    pub default_arm: String,
}

/// Which arm the setup screen pre-selects. Was a counterbalanced per-install
/// hash for the Pass-2 A/B (half coached, half uncoached, so self-selection
/// stayed measurable). Coaching is the product, so an install landing on
/// "uncoached" by coin flip showed half of new users the stripped-down
/// version first. Now always coached; the user still freely overrides and
/// telemetry still records default-vs-choice, so the uncoached arm stays
/// reachable and measurable for anyone who wants the unaided rep.
pub(crate) fn practice_default_arm(_install_id: &str) -> &'static str {
    "coached"
}

/// The setup screen reads this to pre-select the coached/uncoached card.
#[tauri::command]
pub fn get_practice_default_arm(app: tauri::AppHandle) -> String {
    practice_default_arm(&install_id(&app)).to_string()
}

#[tauri::command]
pub async fn start_practice_session(
    app: tauri::AppHandle,
    mode: Option<String>,
    persona_id: Option<String>,
    coached: Option<bool>,
    scenario: Option<String>,
) -> Result<String, String> {
    let settings = load_settings_sync(&app);
    if !settings.practice.enabled {
        return Err("Practice mode is not enabled (settings.practice.enabled)".to_string());
    }

    let session_id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now();
    // Defaults preserve the Pass-1 call shape (no args → seed VC pitch
    // practice, coached).
    let coached = coached.unwrap_or(true);
    let scenario_trimmed = scenario
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let persona = match &persona_id {
        Some(id) => load_practice_persona_sync(&app, id)
            .ok_or_else(|| format!("practice persona '{id}' not found"))?,
        None => crate::practice::persona::skeptical_seed_vc(),
    };
    let wire_mode = mode.unwrap_or_else(|| "fundraising".to_string());
    let parsed_mode = crate::coach::SessionMode::from_wire(&wire_mode);
    // Resolve the coach target up front so an unknown custom-mode id
    // fails the start instead of a coached session silently running the
    // wrong rulebook. The CustomMode also feeds the conversation frame.
    let coach_target = match &parsed_mode {
        crate::coach::SessionMode::Builtin(b) => CoachTarget::Builtin(*b),
        crate::coach::SessionMode::Custom(id) => {
            let cm = load_custom_mode_sync(&app, id)
                .ok_or_else(|| format!("custom mode '{id}' not found"))?;
            CoachTarget::Custom(cm)
        }
    };
    let custom_for_frame = match &coach_target {
        CoachTarget::Custom(cm) => Some(cm.clone()),
        CoachTarget::Builtin(_) => None,
    };

    // The counterpart brain rides the `practice` surface (server-
    // swappable model); the coach layer uses the same live/guidance
    // surfaces as every other session.
    let install_id_str = settings.privacy.install_id.clone().unwrap_or_default();
    let snapshot = surface_models(&app).await;
    let backend::SurfaceAssignment {
        provider: practice_provider,
        model: practice_model,
    } = backend::assignment_for(&snapshot, "practice");
    // Pass 1 parses Anthropic-shaped SSE only; guard a stray admin
    // assignment instead of failing every counterpart turn mid-session.
    let practice_provider = if practice_provider == "anthropic" {
        practice_provider
    } else {
        tracing::warn!(
            provider = %practice_provider,
            "practice surface assigned a non-anthropic provider; Pass 1 requires anthropic — overriding"
        );
        "anthropic".to_string()
    };
    let coach_model = backend::assignment_for(&snapshot, "live").model;
    let guidance_model = backend::assignment_for(&snapshot, "guidance").model;
    let coach_notifications_enabled = settings.coach.coach_notifications;
    let founder_context = crate::coach::founder_prompt_context(&settings.founder);

    // ALL fallible setup happens before any durable state exists —
    // telemetry, the DB row, the session-map entry, and the coach layer
    // only appear once every socket is up, so a failed start leaves no
    // phantom "recording" row and never wedges has_active_session (the
    // updater relaunch gate).

    // Mic-only capture: the counterpart's audio is never captured —
    // the system leg is structurally absent.
    let mut source = PlatformAudioSource::new();
    let started_audio = source
        .start_mic_only()
        .await
        .map_err(|e| format!("mic capture failed: {e}"))?;

    // One short-lived grant token authenticates both the listen and the
    // speak WebSockets (Pass-0 S2 verdict).
    let dg_token = SecretString::from(
        backend::fetch_deepgram_token(&install_id_str)
            .await
            .map_err(|e| {
                format!("couldn't get a Deepgram token (is the backend reachable?): {e}")
            })?,
    );
    let dg = deepgram::PracticeDgStream::connect(&dg_token, "nova-3", deepgram::DgOptions::default())
        .await
        .map_err(|e| format!("deepgram connect failed: {e}"))?;

    // Session-level cancellation. The mute/pause flags are shared with
    // the mic pump so the off-record controls actually silence input.
    let (cancel_tx, cancel_rx_coach_layer) = watch::channel(false);
    let cancel_rx_engine = cancel_tx.subscribe();
    let cancel_rx_cap = cancel_tx.subscribe();
    let cancel_rx_forwarder = cancel_tx.subscribe();
    let counters = Arc::new(crate::practice::turn::Counters::default());
    // Coached arm only — the uncoached arm has no coach layer, so it
    // records None rather than a misleading all-zeros snapshot.
    let coach_drop_counters =
        coached.then(|| Arc::new(crate::coach::counters::CoachDropCounters::default()));
    let mic_muted = Arc::new(AtomicBool::new(false));
    let paused = Arc::new(AtomicBool::new(false));

    // The merged utterance channel: the practice engine is its single
    // writer, so mic turns and injected counterpart turns arrive at the
    // forwarder in one total order.
    let (inject_tx, mut inject_rx) =
        tokio::sync::mpsc::unbounded_channel::<crate::transcribe::Utterance>();

    // Connects the TTS socket (last fallible step) and spawns the engine
    // + mic pump + playback thread. The per-session event log is the
    // diagnostic artifact for spoken-test triage.
    let event_log_path = app
        .path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("logs").join(format!("practice-{session_id}.log")));
    crate::practice::start(crate::practice::StartArgs {
        install_id: install_id_str.clone(),
        provider: practice_provider,
        model: practice_model,
        persona: persona.clone(),
        frame: crate::practice::persona::conversation_frame(&parsed_mode, custom_for_frame.as_ref()),
        // Both arms: the founder profile shapes the ROLEPLAY COUNTERPART
        // (a plausible person in the founder's world), independent of the
        // coach layer, which receives the same field below on the coached
        // arm only.
        founder_background: crate::practice::persona::founder_background(
            &parsed_mode,
            founder_context.as_deref(),
        ),
        // The specific call being rehearsed. Separate block from the founder
        // profile because it answers a different question — that one says
        // what the character may know about the founder's work, this one
        // says what situation the character is in.
        scenario_background: crate::practice::persona::scenario_background(
            &parsed_mode,
            scenario_trimmed.as_deref(),
        ),
        // Mode behavior (who drives, when to speak, reward-good/punish-weak)
        // is a Rust-owned contract over EVERY persona — not persona prose.
        turn_policy: format!(
            "{}\n\n{}",
            crate::practice::counterpart::TURN_POLICY_CORE,
            crate::practice::persona::role_contract(&parsed_mode, custom_for_frame.as_ref()),
        ),
        telemetry: telemetry_client(&app),
        source,
        audio_rx: started_audio.rx,
        dg,
        tts_token: dg_token,
        mic_muted: Arc::clone(&mic_muted),
        paused: Arc::clone(&paused),
        inject_tx,
        counters: Arc::clone(&counters),
        cancel_rx: cancel_rx_engine,
        event_log_path,
    })
    .await
    .map_err(|e| format!("practice engine start failed: {e}"))?;

    let default_arm = practice_default_arm(&install_id_str);
    if let Some(t) = telemetry_client(&app) {
        let (mode_kind, custom_mode_id) = mode_telemetry(&parsed_mode);
        t.emit(telemetry::Event::SessionStarted(tel::SessionStartedAttrs {
            source: tel::SessionSource::Live,
            audio_layout: tel::AudioLayout::Mono,
            platform_audio_fallback: false,
            mono_reason: None,
            mode_kind,
            custom_mode_id,
            is_practice: true,
        }));
        t.emit(telemetry::Event::PracticeSessionStarted(
            tel::PracticeSessionStartedAttrs {
                mode_kind,
                persona_kind: if persona.is_archetype() {
                    tel::PersonaKind::Archetype
                } else {
                    tel::PersonaKind::UserAuthored
                },
                coached,
                default_arm: if default_arm == "coached" {
                    tel::ArmKind::Coached
                } else {
                    tel::ArmKind::Uncoached
                },
                has_scenario: scenario_trimmed.is_some(),
            },
        ));
    }

    // Persist the session row with the persona snapshot + arm assignment.
    // The engine is already running, so failures from here cancel it
    // before erroring.
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    let practice_json = serde_json::to_string(&PracticeSessionMeta {
        persona: persona.clone(),
        coached,
        default_arm: default_arm.to_string(),
    })
    .unwrap_or_default();
    {
        let db = Arc::clone(&db);
        let sid = session_id.clone();
        let started = now.to_rfc3339();
        let title = format!("Practice: {}", persona.label);
        let json = practice_json.clone();
        let mode_for_row = wire_mode.clone();
        let scenario_for_row = scenario_trimmed.clone();
        let row = tokio::task::spawn_blocking(move || {
            db.create_practice_session(&sid, &started, &title, &mode_for_row, &json)?;
            // Persisted so the post-call report and Ask can see what was
            // being rehearsed, same slot a real call's notes use.
            if let Some(sc) = scenario_for_row.as_deref() {
                db.merge_precall_context(&sid, Some(sc), None)?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))
        .and_then(|r| r.map_err(|e| format!("db error: {e}")));
        if let Err(e) = row {
            let _ = cancel_tx.send(true);
            return Err(e);
        }
    }

    // Registering in the shared session map gives practice the updater
    // relaunch gate (has_active_session) and the 4h cap watchdog for
    // free.
    let session_map = get_session_map(&app);
    {
        let mut map = session_map.lock().await;
        map.insert(
            session_id.clone(),
            ActiveSession {
                cancel_tx,
                started_at: now,
                mic_muted,
                paused,
                audio_health: Arc::new(crate::audio::channel_health::AudioChannelHealth::default()),
                // Practice is mic-only Deepgram by construction (the turn
                // engine consumes Deepgram raw events; channel_and_speaker
                // is stereo-only) — the provider setting never applies.
                remote_count: None,
                transcription_provider: tel::TranscriptionProvider::Deepgram,
                sm_fallback: false,
                // Practice runs mic-only capture — no macOS synced/legacy
                // path to record.
                capture_path: None,
                practice_counters: Some(Arc::clone(&counters)),
                coach_drop_counters: coach_drop_counters.clone(),
            },
        );
    }
    if let Some(max_hours) = settings.meeting_detection.max_session_hours {
        spawn_cap_watchdog(app.clone(), session_id.clone(), cancel_rx_cap, max_hours);
    }

    // The transcript buffer exists in both arms (the utterance forwarder
    // pushes into it unconditionally); only the coach layer consumes it.
    let buffer = Arc::new(Mutex::new(TranscriptBuffer::new()));

    // Coached vs uncoached is STRUCTURAL: the uncoached arm never calls
    // spawn_coach_layer — no coach loop, no guidance, no state loop, no
    // observer, no nudge channel. Nudge absence by code-path absence
    // (the General-mode principle), so the arms differ by exactly one
    // spawn. Deterministic metrics come from the practice engine + DB in
    // both arms, never from the coach tick.
    if coached {
        let (nudge_tx, mut nudge_rx) = tokio::sync::mpsc::unbounded_channel::<NudgeMsg>();
        let (stats_tx, stats_rx) = tokio::sync::mpsc::unbounded_channel::<SpeakerStats>();
        // The coach tick's speaker stats are NOT forwarded to the UI for
        // practice: the utterance forwarder computes identical stats for
        // both arms (arm parity), so the coach's copy is dropped here.
        drop(stats_rx);
        let surface_gate = Arc::new(std::sync::Mutex::new(crate::coach::gate::SurfaceGate::new(
            crate::coach::gate::GateConfig::for_mode(&wire_mode),
        )));
        let drop_counters = coach_drop_counters
            .clone()
            .expect("coached practice always creates drop counters");

        // Coached practice spawns the SAME coach layer as a live call
        // (same loops, same schema — proven day one). The counterpart's
        // turns are injected as Prospect finals, so counterpart_captured
        // is true. The live selector is structurally excluded — see
        // `live_selector_eligible` (practice never qualifies) — and no
        // selector spawn exists on this path.
        let coach_ctx = CoachLayerCtx {
            app: app.clone(),
            install_id: install_id_str,
            coach_model,
            guidance_model,
            founder_context,
            // The coached arm's coach sees the same scenario the
            // counterpart is playing, so its nudges are about the call
            // being rehearsed rather than a generic one. Raw, not
            // Haiku-summarised: setup-box text is already short, and a
            // summarization pass would add latency to practice start for
            // no gain.
            context_for_prompts: scenario_trimmed.clone(),
            cross_call_context: None,
            buffer: Arc::clone(&buffer),
            nudge_tx: nudge_tx.clone(),
            stats_tx: stats_tx.clone(),
            session_id: session_id.clone(),
            db: Arc::clone(&db),
            coach_notifications_enabled,
            surface_gate: Arc::clone(&surface_gate),
            drop_counters: Arc::clone(&drop_counters),
            counterpart_captured: true,
        };
        let _coach_handle =
            spawn_coach_layer(&coach_ctx, coach_target, cancel_rx_coach_layer, 0, None).await;

        // Nudge forwarding → frontend events + SQLite (same shape as
        // live). Coached arm only — the channel doesn't exist uncoached.
        let app_for_nudges = app.clone();
        let db_for_nudges = Arc::clone(&db);
        let sid_for_nudges = session_id.clone();
        let coach_notify_practice = coach_notifications_enabled;
        let surface_gate_nudges = Arc::clone(&surface_gate);
        let drop_counters_nudges = Arc::clone(&drop_counters);
        tokio::spawn(async move {
            while let Some(msg) = nudge_rx.recv().await {
                let mut nudge = match msg {
                    NudgeMsg::Live(n) => n,
                    NudgeMsg::Suppressed(n, reason) => {
                        let _ =
                            persist_nudge_row(&db_for_nudges, &sid_for_nudges, &n, Some(reason))
                                .await;
                        continue;
                    }
                };
                let admission = match gate_admit_nudge(
                    &surface_gate_nudges,
                    &drop_counters_nudges,
                    &nudge,
                ) {
                    NudgeGateOutcome::Admit { demoted } => NudgeAdmissionView { demoted },
                    NudgeGateOutcome::Suppress { reason } => {
                        let _ = persist_nudge_row(
                            &db_for_nudges,
                            &sid_for_nudges,
                            &nudge,
                            Some(reason),
                        )
                        .await;
                        continue;
                    }
                };
                // Persist first so the emitted event carries the real DB id
                // (dismiss/expand need it) — same pattern as guidance cards.
                // Persist BEFORE demotion rendering: the row keeps the
                // upstream severity.
                let nudge_id =
                    persist_nudge_row(&db_for_nudges, &sid_for_nudges, &nudge, None).await;
                let notify_allowed = apply_demotion_rendering(&mut nudge, admission.demoted);
                let event = NudgeEvent {
                    id: nudge_id,
                    emoji: nudge.emoji.clone(),
                    label: nudge.label.clone(),
                    text: nudge.text.clone(),
                    severity: nudge.severity.clone(),
                    rule: nudge.rule.clone(),
                    evidence_quote: nudge.evidence_quote.clone(),
                    t_anchor: nudge.t_anchor,
                    nudge_type: nudge.nudge_type.clone(),
                };
                let _ = app_for_nudges.emit("coach:nudge", &event);

                if coach_notify_practice && notify_allowed {
                    fire_nudge_notification(&app_for_nudges, &nudge);
                }
            }
        });
    }

    // Utterance forwarder — mirrors the live forwarder: UI event, DB
    // persist, coach buffer, and the cancel-aware complete / stream-lost
    // split. Deliberately NO EchoGuard here: the engine is the single
    // echo authority (played-text match + mic-dominance), and a second
    // text-only layer re-eats real speech the engine correctly kept —
    // test 1's "repeat the question back" answers vanished to exactly
    // that class of filter. No lexical matcher: Pass-1 practice is
    // builtin-mode only.
    let app_for_utterances = app.clone();
    let buffer_for_utterances = Arc::clone(&buffer);
    let sid_for_utterances = session_id.clone();
    let db_for_utterances = Arc::clone(&db);
    tokio::spawn(async move {
        // Live talk-time stats are computed HERE, in practice-owned code
        // that runs identically for both arms — never from the coach tick
        // (which the uncoached arm structurally lacks). Arm parity for
        // the A/B is the invariant.
        let mut founder_sec = 0.0_f64;
        let mut counterpart_sec = 0.0_f64;
        while let Some(u) = inject_rx.recv().await {
            let speaker_str = match u.speaker {
                SpeakerId::Founder => "founder",
                SpeakerId::Prospect => "prospect",
                SpeakerId::Unknown => "unknown",
            };
            let event = UtteranceEvent {
                speaker: speaker_str.to_string(),
                text: u.text.clone(),
                t_start: u.t_start,
                t_end: u.t_end,
                is_final: u.is_final,
                remote_label: u.remote_label,
            };
            let _ = app_for_utterances.emit("transcript:utterance", &event);

            if u.is_final {
                let dur = (u.t_end - u.t_start).max(0.0);
                match u.speaker {
                    SpeakerId::Founder => founder_sec += dur,
                    SpeakerId::Prospect => counterpart_sec += dur,
                    SpeakerId::Unknown => {}
                }
                let total = founder_sec + counterpart_sec;
                if total > 0.0 {
                    let _ = app_for_utterances.emit(
                        "transcript:speaker_stats",
                        &SpeakerStatsEvent {
                            founder_ratio: founder_sec / total,
                            total_seconds: total,
                        },
                    );
                }

                let db = Arc::clone(&db_for_utterances);
                let sid = sid_for_utterances.clone();
                let speaker = speaker_str.to_string();
                let text = u.text.clone();
                let t_start = u.t_start;
                let t_end = u.t_end;
                let remote_label = u.remote_label;
                if let Err(e) = tokio::task::spawn_blocking(move || {
                    if let Err(e) =
                        db.insert_utterance(&sid, &speaker, &text, t_start, t_end, remote_label)
                    {
                        tracing::error!("failed to persist utterance: {e}");
                    }
                })
                .await
                {
                    tracing::error!("utterance persistence task failed: {e}");
                }

                let mut buf = buffer_for_utterances.lock().await;
                buf.push(u);
            }
        }
        // The engine dropped its sender. Cancel flipped → clean finish;
        // otherwise the pipeline died under the user mid-session.
        let user_ended = *cancel_rx_forwarder.borrow();
        if user_ended {
            tracing::info!(
                session_id = %sid_for_utterances,
                "practice session:complete — utterance stream closed after cancel"
            );
            let _ = app_for_utterances.emit("session:complete", &sid_for_utterances);
        } else {
            tracing::warn!(
                session_id = %sid_for_utterances,
                "practice session:stream_lost — engine stream closed without a stop request"
            );
            let _ = app_for_utterances.emit("session:stream_lost", &sid_for_utterances);
        }
    });

    Ok(session_id)
}

#[tauri::command]
pub async fn stop_practice_session(
    app: tauri::AppHandle,
    session_id: String,
) -> Result<(), String> {
    let session_map = get_session_map(&app);
    let mut map = session_map.lock().await;
    if let Some(session) = map.remove(&session_id) {
        let _ = session.cancel_tx.send(true);
        let duration_sec = chrono::Utc::now()
            .signed_duration_since(session.started_at)
            .num_seconds();
        tracing::info!(session_id, duration_sec, "practice session stopped");

        let db = app.state::<Arc<Store>>();
        let db = Arc::clone(&db);
        let db_for_counts = Arc::clone(&db);
        let db_for_drops = Arc::clone(&db);
        let sid = session_id.clone();
        let ended = chrono::Utc::now().to_rfc3339();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = db.finish_session(&sid, &ended, duration_sec, "user_stop") {
                tracing::error!("failed to finish session in db: {e}");
            }
        })
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?;

        // Coached arm only (None uncoached — no coach layer ran).
        let drop_snapshot = session.coach_drop_counters.as_ref().map(|c| c.snapshot());
        persist_coach_drop_counts(&db_for_drops, &session_id, drop_snapshot);

        // Deterministic behavioral vector (practice::prosody) — computed
        // for BOTH arms from the persisted transcript + nudges + engine
        // counters, persisted on the row. Failure is soft: a session
        // without metrics still ends cleanly.
        let engine_counts = session
            .practice_counters
            .as_ref()
            .map(|c| {
                use std::sync::atomic::Ordering;
                let (p50, p95) = c.latency_percentiles();
                crate::practice::prosody::EngineCounts {
                    counterpart_turns: c.counterpart_turns.load(Ordering::Relaxed),
                    passes: c.passes.load(Ordering::Relaxed),
                    barge_ins: c.barge_ins.load(Ordering::Relaxed),
                    echo_drops: c.echo_drops.load(Ordering::Relaxed),
                    response_latency_p50_ms: p50,
                    response_latency_p95_ms: p95,
                }
            })
            .unwrap_or_default();
        let metrics: Option<crate::practice::prosody::PracticeMetrics> = {
            use crate::practice::prosody::{MetricNudge, MetricUtterance};
            let db = app.state::<Arc<Store>>();
            let db = Arc::clone(&db);
            let sid = session_id.clone();
            let app_for_custom = app.clone();
            let dur = duration_sec.max(0) as u32;
            tokio::task::spawn_blocking(move || {
                let detail = match db.get_session_with_data(&sid) {
                    Ok(d) => d,
                    Err(e) => {
                        tracing::error!("practice metrics: session read failed: {e}");
                        return None;
                    }
                };
                let utterances: Vec<MetricUtterance> = detail
                    .utterances
                    .iter()
                    .filter(|u| u.is_final)
                    .map(|u| MetricUtterance {
                        is_founder: u.speaker == "founder",
                        text: u.text.clone(),
                        t_start: u.t_start,
                        t_end: u.t_end,
                    })
                    .collect();
                let nudges: Vec<MetricNudge> = detail
                    .nudges
                    .iter()
                    // Fired only: `nudges_fired` and the response-latency/
                    // compliance vector are defined over coaching the user
                    // SAW (the pre-suppression-persistence semantic —
                    // suppressed rows joined the table later and must not
                    // shift the frozen metrics).
                    .filter(|n| n.suppressed.is_none())
                    .map(|n| MetricNudge {
                        rule: n.rule.clone(),
                        t_anchor: n.t_anchor,
                    })
                    .collect();
                let wire_mode = detail.session.mode.clone();
                let custom = match crate::coach::SessionMode::from_wire(&wire_mode) {
                    crate::coach::SessionMode::Custom(id) => {
                        load_custom_mode_sync(&app_for_custom, &id)
                    }
                    _ => None,
                };
                let m = crate::practice::prosody::compute_metrics(
                    &utterances,
                    &nudges,
                    &wire_mode,
                    custom.as_ref(),
                    dur,
                    engine_counts,
                );
                match serde_json::to_string(&m) {
                    Ok(json) => {
                        if let Err(e) = db.set_practice_metrics(&sid, &json) {
                            tracing::error!("practice metrics: persist failed: {e}");
                        }
                    }
                    Err(e) => tracing::error!("practice metrics: serialize failed: {e}"),
                }
                Some(m)
            })
            .await
            .ok()
            .flatten()
        };

        if let Some(t) = telemetry_client(&app) {
            let sid_for_counts = session_id.clone();
            let counts = tokio::task::spawn_blocking(move || {
                db_for_counts.session_telemetry_counts(&sid_for_counts)
            })
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default();
            // Paired with SessionStarted{is_practice:true} so
            // started/ended joins stay whole; the practice-specific
            // counters ride the dedicated event below.
            t.emit(telemetry::Event::SessionEnded(tel::SessionEndedAttrs {
                duration_sec: duration_sec.max(0) as u32,
                nudge_count: counts.nudge_count,
                dismissed_count: counts.dismissed_count,
                nudge_dismissed_count: Some(counts.nudge_dismissed_count),
                nudge_expanded_count: Some(counts.nudge_expanded_count),
                coach_gate_dropped_nudges: drop_snapshot.map(|s| s.gate_nudge),
                coach_gate_dropped_cards: drop_snapshot.map(|s| s.gate_guidance),
                coach_debounce_dropped: drop_snapshot.map(|s| s.debounce),
                coach_similar_dropped_nudges: drop_snapshot.map(|s| s.similar_nudge),
                coach_similar_dropped_cards: drop_snapshot.map(|s| s.similar_guidance),
                coach_answer_grace_dropped: drop_snapshot.map(|s| s.answer_grace),
                coach_probe_settle_dropped: drop_snapshot.map(|s| s.probe_settle),
                coach_exclusion_dropped: drop_snapshot.map(|s| s.exclusion),
                coach_secured_dropped: drop_snapshot.map(|s| s.secured),
                coach_phase_dropped: drop_snapshot.map(|s| s.phase_mask),
                coach_anchor_dropped_nudges: drop_snapshot.map(|s| s.anchor_nudge),
                coach_anchor_dropped_cards: drop_snapshot.map(|s| s.anchor_guidance),
                coach_debounce_dropped_cards: drop_snapshot.map(|s| s.debounce_guidance),
                coach_genre_dropped_cards: drop_snapshot.map(|s| s.genre_guidance),
                coach_dwell_dropped: drop_snapshot.map(|s| s.dwell),
                completed: true,
                sys_channel_silent: None,
                sys_active_pct: None,
                end_reason: tel::EndReason::UserStop,
                is_practice: true,
                transcription_provider: Some(tel::TranscriptionProvider::Deepgram),
                sm_fallback: None,
                remote_speaker_count: None,
                capture_path: None,
            }));
            if let Some(c) = &session.practice_counters {
                use std::sync::atomic::Ordering;
                let (p50, p95) = c.latency_percentiles();
                let m = metrics.as_ref();
                let compliance = |family: &str| {
                    m.and_then(|m| m.nudge_compliance.get(family))
                        .map(|c| (c.fired, c.evaluable, c.complied))
                };
                let openq = compliance("open_question");
                let mono = compliance("monologue");
                let avoid = compliance("lexical_avoid");
                t.emit(telemetry::Event::PracticeSessionEnded(
                    tel::PracticeSessionEndedAttrs {
                        duration_sec: duration_sec.max(0) as u32,
                        counterpart_turns: c.counterpart_turns.load(Ordering::Relaxed),
                        passes: c.passes.load(Ordering::Relaxed),
                        barge_ins: c.barge_ins.load(Ordering::Relaxed),
                        echo_drops: c.echo_drops.load(Ordering::Relaxed),
                        tts_chars: c.tts_chars.load(Ordering::Relaxed),
                        response_latency_p50_ms: p50,
                        response_latency_p95_ms: p95,
                        talk_ratio_founder_pct: m
                            .and_then(|m| m.talk_ratio_founder)
                            .map(|r| (r * 100.0).round() as u8),
                        question_count: m.map(|m| m.question_count),
                        open_question_ratio_pct: m
                            .and_then(|m| m.open_question_ratio)
                            .map(|r| (r * 100.0).round() as u8),
                        time_to_first_question_sec: m
                            .and_then(|m| m.time_to_first_question_sec)
                            .map(|t| t.round() as u32),
                        monologue_max_sec: m.map(|m| m.monologue_max_sec.round() as u32),
                        filler_per_100_words_x10: m
                            .and_then(|m| m.filler_per_100_words)
                            .map(|f| (f * 10.0).round() as u32),
                        founder_response_p50_ms: m.and_then(|m| m.founder_response_p50_ms),
                        nudges_fired: m.map(|m| m.nudges_fired),
                        nudge_openq_fired: openq.map(|c| c.0),
                        nudge_openq_evaluable: openq.map(|c| c.1),
                        nudge_openq_complied: openq.map(|c| c.2),
                        nudge_monologue_fired: mono.map(|c| c.0),
                        nudge_monologue_evaluable: mono.map(|c| c.1),
                        nudge_monologue_complied: mono.map(|c| c.2),
                        nudge_avoid_fired: avoid.map(|c| c.0),
                        nudge_avoid_evaluable: avoid.map(|c| c.1),
                        nudge_avoid_complied: avoid.map(|c| c.2),
                    },
                ));
            }
        }

        // Generate-on-view (deliberate, NOT an oversight): practice skips
        // spawn_audit_generation — CoachingReport already generates a
        // missing audit on first open, and at practice volume unreviewed
        // reps must not pay for reports nobody reads.
        Ok(())
    } else {
        Err(format!("session {session_id} not found"))
    }
}

// ── Practice personas ────────────────────────────────────────────────
//
// Same shape as the custom-modes chain: backend (/v1/personas/*) is the
// source of truth, practice_personas.json is a write-through cache so
// session start resolves a persona offline. Archetypes are compiled-in
// fixtures and never touch the backend or the cache.

/// Resolve a persona id at session start: `builtin:` ids come from the
/// compiled-in archetype fixtures, anything else from the local cache.
fn load_practice_persona_sync(
    app: &tauri::AppHandle,
    id: &str,
) -> Option<crate::practice::persona::PracticePersona> {
    if id.starts_with("builtin:") {
        return crate::practice::persona::find_archetype(id);
    }
    let data_dir = app.path().app_data_dir().ok()?;
    store::practice_personas::load_by_id(&data_dir, id)
        .map_err(|e| tracing::warn!(error = %e, id, "practice persona cache read failed"))
        .ok()
        .flatten()
}

async fn persona_upsert_cache(
    data_dir: std::path::PathBuf,
    persona: crate::practice::persona::PracticePersona,
) {
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let mut existing = store::practice_personas::load_all(&data_dir)?;
        if let Some(slot) = existing.iter_mut().find(|p| p.id == persona.id) {
            *slot = persona.clone();
        } else {
            existing.push(persona);
        }
        store::practice_personas::save_all(&data_dir, &existing)
    })
    .await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "practice_personas cache upsert failed"),
        Err(e) => tracing::warn!(error = %e, "practice_personas cache upsert task panicked"),
    }
}

/// The built-in archetype cards for the setup screen. Compiled-in
/// fixtures — no network, no cache.
#[tauri::command]
pub fn list_practice_archetypes() -> Vec<crate::practice::persona::PracticePersona> {
    crate::practice::persona::archetypes().to_vec()
}

/// User-authored personas: backend list with cache write-through,
/// cache fallback offline (mirrors `list_custom_modes`).
#[tauri::command]
pub async fn list_practice_personas(
    app: tauri::AppHandle,
) -> Result<Vec<crate::practice::persona::PracticePersona>, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let response = match backend::authed_request(
        &client,
        reqwest::Method::GET,
        "/v1/personas",
        &install_id_str,
    ) {
        Ok(req) => match req.send().await {
            Ok(resp) => Some(resp),
            Err(e) => {
                tracing::warn!(error = %e, "list_practice_personas network error; serving cache");
                None
            }
        },
        Err(e) => {
            tracing::warn!(error = %e, "list_practice_personas build failed; serving cache");
            None
        }
    };

    if let Some(resp) = response {
        #[derive(serde::Deserialize)]
        struct R {
            personas: Vec<crate::practice::persona::PracticePersona>,
        }
        match backend_json::<R>(resp, "list practice personas").await {
            Ok(parsed) => {
                let personas = parsed.personas;
                let data_dir_for_cache = data_dir.clone();
                let for_cache = personas.clone();
                let result = tokio::task::spawn_blocking(move || {
                    store::practice_personas::save_all(&data_dir_for_cache, &for_cache)
                })
                .await;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => tracing::warn!(error = %e, "practice_personas cache write failed"),
                    Err(e) => tracing::warn!(error = %e, "practice_personas cache write task panicked"),
                }
                return Ok(personas);
            }
            Err(e) => {
                tracing::warn!(error = %e, "list_practice_personas backend call failed; serving cache");
            }
        }
    }

    store::practice_personas::load_all(&data_dir)
        .map_err(|e| format!("load practice personas cache: {e}"))
}

/// Compile a persona for a specific call type. `mode` is the wire mode
/// (drives the compiler's per-methodology counterpart brief); `mode_brief`
/// carries a custom coach mode's counterpart description when `mode` is a
/// `custom:<id>` type.
#[tauri::command]
pub async fn compile_practice_persona(
    app: tauri::AppHandle,
    description: String,
    mode: Option<String>,
    mode_brief: Option<String>,
) -> Result<crate::practice::persona::CompiledPersona, String> {
    let trimmed = description.trim();
    if trimmed.is_empty() {
        return Err("description is empty".into());
    }
    if trimmed.len() > 8_000 {
        return Err("description exceeds 8000 character limit".into());
    }
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(90))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    // `research_profile` is the v1.1 seam — always absent from v1
    // requests, but part of the wire contract from day one.
    let body = serde_json::json!({
        "description": trimmed,
        "mode": mode,
        "mode_brief": mode_brief,
        "research_profile": serde_json::Value::Null,
    });

    let started = std::time::Instant::now();
    let result: Result<crate::practice::persona::CompiledPersona, String> = async {
        let resp = backend::authed_request(
            &client,
            reqwest::Method::POST,
            "/v1/personas/compile",
            &install_id_str,
        )
        .map_err(|e| format!("build request: {e}"))?
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("compile request failed: {e}"))?;
        #[derive(serde::Deserialize)]
        struct R {
            compiled: crate::practice::persona::CompiledPersona,
        }
        let parsed: R = backend_json(resp, "compile practice persona").await?;
        Ok(parsed.compiled)
    }
    .await;

    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::PracticePersonaCompiled(
            tel::PracticePersonaCompiledAttrs {
                success: result.is_ok(),
                latency_ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
            },
        ));
    }
    result
}

/// Persist a compiled persona under a call type. `mode` is the wire mode
/// the persona appears in the picker for; duplicating into another call
/// type re-saves the same prose with a different `mode`.
#[tauri::command]
pub async fn save_practice_persona(
    app: tauri::AppHandle,
    compiled: crate::practice::persona::CompiledPersona,
    description: String,
    mode: String,
) -> Result<crate::practice::persona::PracticePersona, String> {
    use crate::practice::persona::{PersonaSource, PracticePersona};

    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);

    let id = format!("pp_{}", uuid::Uuid::new_v4().simple());
    let mut payload = PracticePersona::from_compiled(
        id,
        compiled,
        PersonaSource {
            free_form_description: description,
            compiled_at: chrono::Utc::now().timestamp_millis(),
            // Must match the model pinned in the backend's persona
            // compile route (services/backend/src/routes/personas.ts).
            compiler_model: "claude-opus-4-8".to_string(),
        },
    );
    if !mode.trim().is_empty() {
        payload.modes = vec![mode];
    }
    let label = payload.label.clone();

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let body = serde_json::json!({
        "payload": payload,
        "label": label,
    });

    let resp =
        backend::authed_request(&client, reqwest::Method::POST, "/v1/personas", &install_id_str)
            .map_err(|e| format!("build request: {e}"))?
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("save request failed: {e}"))?;

    let saved: PracticePersona = backend_json(resp, "save practice persona").await?;
    persona_upsert_cache(data_dir, saved.clone()).await;
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::PracticePersonaSaved {});
    }
    Ok(saved)
}

/// Persist edits to an existing user-authored persona (prose, label,
/// voice, or its call-type assignment). Archetypes are compiled-in and
/// cannot be updated — the frontend only offers this on `pp_` personas.
#[tauri::command]
pub async fn update_practice_persona(
    app: tauri::AppHandle,
    id: String,
    payload: crate::practice::persona::PracticePersona,
) -> Result<crate::practice::persona::PracticePersona, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let body = serde_json::json!({
        "payload": payload,
        "label": payload.label,
    });

    let path = format!("/v1/personas/{id}");
    let resp = backend::authed_request(&client, reqwest::Method::PUT, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("update request failed: {e}"))?;

    let saved: crate::practice::persona::PracticePersona =
        backend_json(resp, "update practice persona").await?;
    persona_upsert_cache(data_dir, saved.clone()).await;
    Ok(saved)
}

/// Soft-deleted personas still within the restore window (backend
/// 30-day window). Powers the "recently deleted" restore list.
#[tauri::command]
pub async fn list_deleted_practice_personas(
    app: tauri::AppHandle,
) -> Result<Vec<crate::practice::persona::PracticePersona>, String> {
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;
    let resp = backend::authed_request(
        &client,
        reqwest::Method::GET,
        "/v1/personas/deleted",
        &install_id_str,
    )
    .map_err(|e| format!("build request: {e}"))?
    .send()
    .await
    .map_err(|e| format!("list deleted request failed: {e}"))?;
    #[derive(serde::Deserialize)]
    struct R {
        personas: Vec<crate::practice::persona::PracticePersona>,
    }
    let parsed: R = backend_json(resp, "list deleted practice personas").await?;
    Ok(parsed.personas)
}

/// Undo a soft-delete within the restore window; re-adds the row to the
/// local cache.
#[tauri::command]
pub async fn restore_practice_persona(
    app: tauri::AppHandle,
    id: String,
) -> Result<crate::practice::persona::PracticePersona, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;
    let path = format!("/v1/personas/{id}/restore");
    let resp = backend::authed_request(&client, reqwest::Method::POST, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?
        .send()
        .await
        .map_err(|e| format!("restore request failed: {e}"))?;
    let saved: crate::practice::persona::PracticePersona =
        backend_json(resp, "restore practice persona").await?;
    persona_upsert_cache(data_dir, saved.clone()).await;
    Ok(saved)
}

#[tauri::command]
pub async fn delete_practice_persona(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let path = format!("/v1/personas/{id}");
    let resp = backend::authed_request(&client, reqwest::Method::DELETE, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?
        .send()
        .await
        .map_err(|e| format!("delete request failed: {e}"))?;

    let status = resp.status();
    if !status.is_success() {
        backend::clear_auth_on_unauthorized(status);
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("delete practice persona: {status} {body}"));
    }
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let existing = store::practice_personas::load_all(&data_dir)?;
        let next: Vec<_> = existing.into_iter().filter(|p| p.id != id).collect();
        store::practice_personas::save_all(&data_dir, &next)
    })
    .await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "practice_personas cache remove failed"),
        Err(e) => tracing::warn!(error = %e, "practice_personas cache remove task panicked"),
    }
    Ok(())
}

// ── Live session pipeline ────────────────────────────────────────────

/// Shared pipeline for every live session: starts audio capture, connects to
/// Deepgram, and spawns all forwarding + coaching loops against an existing
/// session row. Called by `start_live_session` (fresh session) and
/// `start_recording_from_plan` (planned session transitioning to active).
/// Context threaded into `run_live_recording` when reopening a recently-ended
/// (or orphaned) session as the SAME session. When present, the pipeline (a)
/// anchors the in-memory session's `started_at` to the original row so the
/// final duration spans the whole call, and (b) seeds the coach buffer with
/// the prior transcript as already-coached context so continuity is preserved
/// without re-flagging the earlier conversation. `None` for every fresh start.
struct ResumeContext {
    prior_started_at: chrono::DateTime<chrono::Utc>,
    prior_utterances: Vec<crate::transcribe::Utterance>,
    /// Sales/Fundraising `CallState`/`FundraisingCallState` reloaded from the
    /// prior segment's persisted `session_state_json`, already parsed and
    /// mode-wrapped by `coach::state::parse_prior_state`. `None` for
    /// Discovery mode (no state loop) or when the blob was missing/unparseable
    /// — either case falls back to a fresh `Default` state in
    /// `run_live_recording`.
    prior_state: Option<crate::coach::state::AnyCallState>,
}

/// The timestamp offset to add to a resumed segment's utterances. A resumed
/// session opens a fresh Deepgram stream whose clock restarts at 0, so without
/// this shift the resumed utterances land back in the prior segment's time
/// range and interleave (rather than append) in the `t_start`-ordered
/// transcript. Anchoring to the prior segment's last word (max `t_end`, robust
/// to out-of-order arrival) keeps the whole timeline monotonic. A fresh start
/// (empty slice) yields 0.0 — no shift.
fn resume_time_offset(prior_utterances: &[crate::transcribe::Utterance]) -> f64 {
    prior_utterances
        .iter()
        .map(|u| u.t_end)
        .fold(0.0_f64, f64::max)
}

/// Where a session's forwarder sends audio. Deepgram takes a single
/// mono/interleaved i16 stream; Speechmatics `channel_and_speaker` takes the
/// mic and system channels separately (mic → "you", system → diarized).
enum AudioSink {
    Deepgram(tokio::sync::mpsc::Sender<Vec<i16>>),
    Speechmatics(tokio::sync::mpsc::Sender<speechmatics::ChannelFrame>),
}

/// A session's transcription hookup — provider chosen by
/// `settings.transcription.provider`, with automatic Deepgram fallback so a
/// Speechmatics outage never loses a call (design doc §"Rollout", Phase 1).
struct TranscriptionConn {
    sink: AudioSink,
    utterance_rx: tokio::sync::mpsc::UnboundedReceiver<crate::transcribe::Utterance>,
    provider: tel::TranscriptionProvider,
    sm_fallback: bool,
    /// Distinct remote diarizer speakers seen (Speechmatics channel mode);
    /// None on Deepgram.
    remote_count: Option<speechmatics::RemoteSpeakerCount>,
}

/// Connect the configured provider. Speechmatics runs `channel_and_speaker`
/// and needs BOTH channels, so it's attempted only on stereo capture; mono
/// (mic-only fallback, file replay) always uses Deepgram. Any Speechmatics
/// token/connect failure falls back to Deepgram — a call is never lost.
async fn connect_transcription(
    install_id: &str,
    provider_pref: &str,
    layout: ChannelLayout,
) -> Result<TranscriptionConn, String> {
    let mut sm_fallback = false;
    if provider_pref == "speechmatics" && layout == ChannelLayout::Stereo {
        let attempt = async {
            let jwt = SecretString::from(
                backend::fetch_speechmatics_token(install_id)
                    .await
                    .map_err(|e| format!("speechmatics token: {e}"))?,
            );
            SpeechmaticsStream::connect(&jwt)
                .await
                .map_err(|e| format!("speechmatics connect: {e}"))
        };
        match attempt.await {
            Ok(mut sm) => {
                let audio_tx = sm.audio_tx.clone();
                let (utterance_rx, remote_count) = sm
                    .take_stream()
                    .ok_or_else(|| "speechmatics stream already taken".to_string())?;
                return Ok(TranscriptionConn {
                    sink: AudioSink::Speechmatics(audio_tx),
                    utterance_rx,
                    provider: tel::TranscriptionProvider::Speechmatics,
                    sm_fallback: false,
                    remote_count: Some(remote_count),
                });
            }
            Err(e) => {
                tracing::warn!("speechmatics unavailable, falling back to deepgram: {e}");
                sm_fallback = true;
            }
        }
    } else if provider_pref == "speechmatics" {
        // Mono capture can't feed channel_and_speaker; use Deepgram silently.
        tracing::info!("speechmatics selected but capture is mono; using deepgram for this session");
    }
    let dg_key = SecretString::from(
        backend::fetch_deepgram_token(install_id)
            .await
            .map_err(|e| {
                format!("couldn't get a Deepgram token (is the backend reachable?): {e}")
            })?,
    );
    let mut dg = DeepgramStream::connect(&dg_key, "nova-3", layout)
        .await
        .map_err(|e| format!("deepgram connect failed: {e}"))?;
    let utterance_rx = dg
        .take_utterance_rx()
        .ok_or_else(|| "utterance receiver already taken".to_string())?;
    Ok(TranscriptionConn {
        sink: AudioSink::Deepgram(dg.audio_tx.clone()),
        utterance_rx,
        provider: tel::TranscriptionProvider::Deepgram,
        sm_fallback,
        remote_count: None,
    })
}

async fn run_live_recording(
    app: &tauri::AppHandle,
    session_id: String,
    plan: Vec<String>,
    planned_duration_sec: Option<i64>,
    now: chrono::DateTime<chrono::Utc>,
    mode: &str,
    resume: Option<ResumeContext>,
) -> Result<(), String> {
    let settings = load_settings_sync(app);
    let install_id_str = settings.privacy.install_id.clone().unwrap_or_default();
    let snapshot = surface_models(app).await;
    let coach_model = backend::assignment_for(&snapshot, "live").model;
    let guidance_model = backend::assignment_for(&snapshot, "guidance").model;
    let coach_notifications_enabled = settings.coach.coach_notifications;
    let use_call_context = settings.coach.use_call_context_for_coaching;
    let founder_context = crate::coach::founder_prompt_context(&settings.founder);

    // Generate live context summary before starting coaching loops.
    // Runs only when the session has prospect/call context attached.
    // If summarization fails or times out, recording continues without context.
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);

    let live_context_summary: Option<String> = {
        let app_data_dir = app
            .path()
            .app_data_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."));
        match tokio::time::timeout(
            Duration::from_secs(30),
            crate::coach::context::maybe_summarize_and_save(
                session_id.clone(),
                Arc::clone(&db),
                install_id_str.clone(),
                app_data_dir,
                mode,
            ),
        )
        .await
        {
            Ok(summary) => summary,
            Err(_) => {
                tracing::warn!(session_id = %session_id, "live context summarization: timed out after 30s");
                None
            }
        }
    };

    let context_for_prompts = if use_call_context {
        live_context_summary.as_deref()
    } else {
        None
    };

    // Cross-call context: prior completed calls with the same counterpart
    // company (matched on `sessions.counterpart_domain`) contribute their
    // audit callSummary facts as a session-stable prompt block. Queried
    // here — after the row exists, whatever start path created it — so
    // fresh, planned, and resumed sessions all pick it up uniformly.
    let cross_call_context: Option<String> = {
        let db_for_cross = Arc::clone(&db);
        let sid = session_id.clone();
        tokio::task::spawn_blocking(move || -> Option<String> {
            let domain = db_for_cross.session_counterpart_domain(&sid).ok()??;
            let rows = db_for_cross
                .recent_company_calls(
                    &domain,
                    Some(&sid),
                    crate::coach::crosscall::MAX_PRIOR_CALLS,
                )
                .ok()?;
            let summaries: Vec<_> = rows
                .iter()
                .map(crate::coach::crosscall::extract_prior_call_summary)
                .collect();
            crate::coach::crosscall::build_cross_call_context(&summaries)
        })
        .await
        .ok()
        .flatten()
    };
    if let Some(block) = &cross_call_context {
        tracing::info!(
            session_id = %session_id,
            block_chars = %block.len(),
            "cross-call context: injecting prior-call history"
        );
        if let Some(t) = telemetry_client(app) {
            t.emit(telemetry::Event::CrossCallContextInjected {
                prior_calls: block.matches("### ").count() as u32,
            });
        }
    }

    // Resolve the coach target up front so a missing custom mode fails the
    // command before any audio is captured. Prompt assembly and the
    // mode-determined task set live in `spawn_coach_layer` — the coach
    // layer is one swappable generation (see the block comment above it).
    let parsed_mode = crate::coach::SessionMode::from_wire(mode);
    let coach_target = match &parsed_mode {
        crate::coach::SessionMode::Builtin(b) => CoachTarget::Builtin(*b),
        crate::coach::SessionMode::Custom(id) => {
            let cm = load_custom_mode_sync(app, id)
                .ok_or_else(|| format!("custom mode '{id}' not found"))?;
            CoachTarget::Custom(cm)
        }
    };

    // Deterministic lexical "avoid" rules (custom modes only) run per
    // utterance off the LLM tick. None for built-ins / modes without them.
    // Session-level (captured by the utterance forwarder), so a swapped-in
    // coach's lexical rules don't fire live — accepted Pass 3 gap.
    let lexical_matcher: Option<crate::coach::lexical::LexicalMatcher> = match &coach_target {
        CoachTarget::Custom(cm) => Some(crate::coach::lexical::LexicalMatcher::from_mode(cm))
            .filter(|m| !m.is_empty()),
        _ => None,
    };

    let mut audio_source = PlatformAudioSource::new();
    let started = audio_source
        .start()
        .await
        .map_err(|e| format!("audio capture failed: {e}"))?;
    let mut audio_rx = started.rx;
    let audio_layout = started.layout;
    let capture_path = started.capture_path;
    let mut input_device_name = started.input_device_name.clone();
    let mut output_device_name = started.output_device_name.clone();

    // Capture degraded to one channel — warn on the ACTUAL condition, not on
    // a proxy for one of its causes. This used to fire only when Screen
    // Recording was denied, so a helper that failed to spawn or a tap that
    // delivered no frames produced a silent half-recorded call: permission was
    // granted, so no banner and no notification ever appeared. The native
    // notification matters because compact mode tucks the main window (and its
    // banner) away, which is exactly when this goes unnoticed.
    if let Some(reason) = started.mono_reason {
        use crate::audio::MonoReason;
        let (title, body) = match reason {
            MonoReason::ScreenRecordingDenied => (
                "Recording your side only",
                "Screen Recording is off, so the other person isn't being captured. Enable Nugget in System Settings → Privacy & Security → Screen Recording, then fully quit and relaunch.",
            ),
            MonoReason::SystemAudioFailed => (
                "Recording your side only",
                "System audio couldn't be captured, so only your side is being recorded. Restarting the call may recover it \u{2014} if it keeps happening, quit and reopen Nugget.",
            ),
            // Inverse failure: we have them and not you. The copy above would
            // be exactly backwards here.
            MonoReason::MicFailed => (
                "Not recording your microphone",
                "Your mic couldn't be captured, so only the other person is being recorded. Check your input device and Microphone permission.",
            ),
        };
        tracing::warn!(?reason, "audio capture degraded to mono");
        let _ = app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show();
        let _ = app.emit(
            "audio:capture_degraded",
            serde_json::json!({
                "reason": match reason {
                    MonoReason::ScreenRecordingDenied => "screen_recording_denied",
                    MonoReason::SystemAudioFailed => "system_audio_failed",
                    MonoReason::MicFailed => "mic_failed",
                },
            }),
        );
    }

    let dg_layout = match audio_layout {
        AudioLayout::StereoMicSystem => ChannelLayout::Stereo,
        AudioLayout::Mono => ChannelLayout::Mono,
    };

    if let Some(t) = telemetry_client(&app) {
        let (tel_layout, fallback) = match audio_layout {
            AudioLayout::StereoMicSystem => (tel::AudioLayout::StereoMicSystem, false),
            // Mono on a live session means the platform AEC mic + WASAPI
            // (or ScreenCaptureKit) loopback didn't both succeed — that's
            // the regression signal we want to catch in production.
            AudioLayout::Mono => (tel::AudioLayout::Mono, true),
        };
        let (mode_kind, custom_mode_id) = mode_telemetry(&parsed_mode);
        t.emit(telemetry::Event::SessionStarted(tel::SessionStartedAttrs {
            source: tel::SessionSource::Live,
            audio_layout: tel_layout,
            platform_audio_fallback: fallback,
            mono_reason: started.mono_reason.map(Into::into),
            mode_kind,
            custom_mode_id,
            is_practice: false,
        }));
    }

    // Connect the configured transcription provider. On stereo capture a
    // Speechmatics session seat-pins via mic evidence; mono keeps the legacy
    // first-speaker heuristic (no system stream to compare against). Token
    // fetch happens here — after the summarization wait — so it's fresh at
    // the WS handshake.
    let conn =
        connect_transcription(&install_id_str, &settings.transcription.provider, dg_layout).await?;
    let mut utterance_rx = conn.utterance_rx;
    let session_remote_count = conn.remote_count.clone();
    let session_provider = conn.provider;
    let session_sm_fallback = conn.sm_fallback;
    let mut audio_sink = Some(conn.sink);

    // The coach-layer tasks subscribe to a per-generation channel inside
    // `spawn_coach_layer`; only session-level tasks subscribe here.
    let (cancel_tx, cancel_rx_coach_layer) = watch::channel(false);
    let cancel_rx_audio = cancel_tx.subscribe();
    let cancel_rx_cap = cancel_tx.subscribe();
    let cancel_rx_selector = cancel_tx.subscribe();
    // Subscribed here (before cancel_tx moves into the ActiveSession map) so the
    // utterance forwarder can tell an intentional end (user stop / cap /
    // auto-stop — all flip cancel_tx) apart from the Deepgram stream dying on
    // its own mid-call. Both close utterance_rx; only the latter should keep
    // the user on the live screen.
    let cancel_rx_utterances = cancel_tx.subscribe();

    let mic_muted = Arc::new(AtomicBool::new(false));
    let mic_muted_for_audio = Arc::clone(&mic_muted);
    let paused = Arc::new(AtomicBool::new(false));
    let paused_for_audio = Arc::clone(&paused);
    let audio_health = Arc::new(crate::audio::channel_health::AudioChannelHealth::default());
    let audio_health_for_audio = Arc::clone(&audio_health);

    // On resume, anchor to the ORIGINAL row start so `finish_session`'s
    // `now - started_at` duration spans the entire call (both segments), not
    // just the resumed tail.
    let effective_started_at = resume
        .as_ref()
        .map(|r| r.prior_started_at)
        .unwrap_or(now);

    // Suppression-drop counters — session-level like the surface gate, so
    // the counts span coach swaps; snapshotted at stop.
    let coach_drop_counters = Arc::new(crate::coach::counters::CoachDropCounters::default());

    let session_map = get_session_map(app);
    {
        let mut map = session_map.lock().await;
        map.insert(
            session_id.clone(),
            ActiveSession {
                cancel_tx,
                started_at: effective_started_at,
                mic_muted,
                paused,
                audio_health,
                remote_count: session_remote_count,
                transcription_provider: session_provider,
                sm_fallback: session_sm_fallback,
                capture_path,
                practice_counters: None,
                coach_drop_counters: Some(Arc::clone(&coach_drop_counters)),
            },
        );
    }

    // Hard cap safety net — independent of the meeting-detector
    // auto-stop heuristic. Settings-driven; default 4 hours.
    if let Some(max_hours) = settings.meeting_detection.max_session_hours {
        spawn_cap_watchdog(app.clone(), session_id.clone(), cancel_rx_cap, max_hours);
    }

    let mut initial_buffer = TranscriptBuffer::new();
    initial_buffer.set_context(coach_loop::SessionContext {
        call_plan: plan.clone(),
        session_start: Some(std::time::Instant::now()),
        planned_duration: planned_duration_sec
            .filter(|&s| s > 0)
            .map(|s| std::time::Duration::from_secs(s as u64)),
    });
    // Resume: preload the prior transcript as already-coached context. The
    // coach only ever flags utterances past `last_coached_len`, which
    // `seed_prior` advances to the end of the preload — so the earlier
    // conversation informs continuity but is never re-flagged as a fresh
    // violation, and new post-resume utterances append to the same timeline.
    // `resume_cursor` is captured before `prior_utterances` is moved into
    // `seed_prior` so the guidance + state loops (which keep their own
    // independent cursors, unlike the coach loop's `last_coached_len`) can
    // also start past the preload instead of re-processing it.
    let resume_cursor = resume
        .as_ref()
        .map(|r| r.prior_utterances.len())
        .unwrap_or(0);
    // Captured before `resume` moves into the `seed_prior` branch below —
    // `AnyCallState` is `Clone` so this is a cheap struct copy, not a DB hit.
    let prior_state = resume.as_ref().and_then(|r| r.prior_state.clone());
    // A resumed session opens a FRESH Deepgram stream whose utterance
    // timestamps restart at 0. Shift every resumed utterance past the prior
    // segment's last word so the (t_start-ordered) transcript APPENDS the
    // resumed tail instead of interleaving it back into the first segment's
    // time range (which read as "the resumed transcript vanished"). Also keeps
    // nudge anchors, DB rows, and the coach buffer on one monotonic timeline.
    // Zero for a fresh start (no offset applied).
    let resume_offset: f64 = resume
        .as_ref()
        .map(|r| resume_time_offset(&r.prior_utterances))
        .unwrap_or(0.0);
    if let Some(ctx) = resume {
        initial_buffer.seed_prior(ctx.prior_utterances);
    }
    let buffer = Arc::new(Mutex::new(initial_buffer));

    let (nudge_tx, mut nudge_rx) = tokio::sync::mpsc::unbounded_channel::<NudgeMsg>();
    let (stats_tx, mut stats_rx) = tokio::sync::mpsc::unbounded_channel::<SpeakerStats>();
    // Lexical matcher fires nudges into the same channel as the coach loop.
    let lexical_nudge_tx = nudge_tx.clone();

    // Cross-stream cadence gate shared by the nudge + guidance emit loops
    // (see coach::gate). Source-tiered floor; hardcoded Phase-1 values.
    // Created session-level (the forwarders capture it); the coach layer
    // sets the per-mode floors in place, including on a swap.
    let surface_gate = Arc::new(std::sync::Mutex::new(crate::coach::gate::SurfaceGate::new(
        crate::coach::gate::GateConfig::for_mode(mode),
    )));

    // Stereo = the counterpart's channel is captured, so their silence is
    // a reportable fact for the General observer; mono fallback = mic-only,
    // so the talk-ratio rule stays silent unless they show up in the
    // transcript anyway.
    let coach_ctx = CoachLayerCtx {
        app: app.clone(),
        install_id: install_id_str.clone(),
        coach_model,
        guidance_model,
        founder_context,
        context_for_prompts: context_for_prompts.map(str::to_string),
        cross_call_context,
        buffer: Arc::clone(&buffer),
        nudge_tx: nudge_tx.clone(),
        stats_tx: stats_tx.clone(),
        session_id: session_id.clone(),
        db: Arc::clone(&db),
        coach_notifications_enabled,
        surface_gate: Arc::clone(&surface_gate),
        drop_counters: Arc::clone(&coach_drop_counters),
        counterpart_captured: matches!(audio_layout, AudioLayout::StereoMicSystem),
    };
    // Stereo-only: mono fallback attributes speakers by diarization order
    // (first speaker = founder), so a seat-inverted transcript could
    // classify — and swap — with high confidence on the wrong premise.
    // Deterministic channel attribution is a precondition for auto-select.
    let auto_select = live_selector_eligible(
        settings.coach.auto_select_coach,
        &parsed_mode,
        coach_ctx.counterpart_captured,
        false,
    );
    if settings.coach.auto_select_coach && !coach_ctx.counterpart_captured {
        tracing::info!(
            session_id = %session_id,
            "coach auto-select: disabled for this session (mono fallback — seat attribution not deterministic)"
        );
    }
    // Resume: seed the state loops' cursors past the preloaded transcript
    // (sales/fundraising also restore their prior extracted state); a fresh
    // call passes cursor 0 / None. The coach loop resumes via the buffer's
    // `seed_prior` above, independent of this.
    let coach_handle = spawn_coach_layer(
        &coach_ctx,
        coach_target,
        cancel_rx_coach_layer,
        resume_cursor,
        prior_state,
    )
    .await;
    if auto_select {
        tokio::spawn(run_coach_selector(
            coach_ctx.clone(),
            coach_handle,
            cancel_rx_selector,
        ));
    }

    // The forwarder's post-echo mic_out/sys_out feed one of two sinks
    // (identical audio preprocessing for both providers — see the send step):
    //   Deepgram      → L/R interleaved single stream (channel attribution).
    //   Speechmatics  → mic and system sent as SEPARATE channels for
    //                   channel_and_speaker (mic = "you", system diarized).
    let audio_sink = audio_sink.take().expect("audio sink taken once");
    // Spawn audio forwarder.
    // Stereo: buffer per-channel f32 samples, emit fixed-100ms frames so the
    //         provider stays fed even when one side is momentarily quiet.
    //         L = mic (founder), R = system (prospect).
    // Mono:   pass chunks straight through (Deepgram only — Speechmatics is
    //         stereo-only, so mono capture always resolved to Deepgram).
    tokio::spawn(async move {
        let mut cancel = cancel_rx_audio;
        let audio_sink = audio_sink;
        match audio_layout {
            AudioLayout::StereoMicSystem => {
                const FRAME_SAMPLES: usize = 1_600; // 100ms @ 16 kHz
                const EMIT_MS: u64 = 100;

                // Logs once if the system-audio channel stays silent while the
                // founder is clearly talking — the "other side missing from the
                // transcript" failure. See audio::channel_health.
                let mut other_side_silent_logged = false;

                let mut mic_buf: VecDeque<f32> = VecDeque::with_capacity(FRAME_SAMPLES * 4);
                let mut sys_buf: VecDeque<f32> = VecDeque::with_capacity(FRAME_SAMPLES * 4);
                let mut sys_history: VecDeque<f32> = VecDeque::with_capacity(FRAME_SAMPLES * 40);
                let mut recent_bleed: VecDeque<bool> = VecDeque::with_capacity(30);
                let mut recent_bleed_delays: VecDeque<u32> = VecDeque::with_capacity(30);
                let mut debug_capture = AudioDebugCapture::from_env();

                let mut tick = tokio::time::interval(Duration::from_millis(EMIT_MS));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                // Burn the immediate-fire first tick so we don't send pure silence
                // before any audio has arrived.
                tick.tick().await;

                // When the loopback RMS exceeds this, the remote party is
                // speaking. We zero the mic for that frame to prevent acoustic
                // echo (speaker → room → mic) from appearing on channel 0 and
                // being misattributed to the founder. The loopback still carries
                // the remote party cleanly on channel 1.
                //
                // 0.01 sat on the system-channel noise floor: on macOS (no
                // hardware AEC, gate runs on the SCKit stereo path) the gate
                // tripped on ambient system audio and, with the sticky EMA
                // below, stayed open for the rest of the call — silencing the
                // founder's entire side. Raised so only real remote speech
                // opens it.
                // Echo-gate thresholds + decision now live in the pure,
                // unit-tested `audio::echo_gate` module (the prior inline
                // LOOPBACK_ACTIVE_RMS / FOUNDER_DOMINANCE consts moved there to
                // avoid a duplicate, drift-prone source of truth).
                // Acoustic echo is always *attenuated* relative to its loopback
                // source (speaker → room → mic loses energy), so genuine echo
                // has mic_rms well below sys_rms_ema. The founder is treated as
                // "actually talking" (and never gated) only when the mic is
                // LOUDER than the smoothed system level by this factor.
                //
                // 0.5 was far too permissive on macOS speakers: the prospect's
                // bleed routinely reached ~40-60% of the system level (mic_rms
                // ~0.04 vs sys ~0.08), clearing the 0.5 bar, so the gate stayed
                // open and the prospect's words landed on the founder channel.
                // 1.3 means the mic must clearly dominate (real founder speech)
                // before we trust it as founder. Tradeoff: if the founder talks
                // quietly *while* the prospect is loud, a few founder words may
                // be gated — acceptable vs. mislabeling the prospect as founder.
                // (Windows mics carry hardware AEC, so their mic_rms is genuinely
                // low under echo-only — this stricter guard only helps there.)
                // (FOUNDER_DOMINANCE moved to audio::echo_gate)
                // EMA smoothing factor for loopback RMS. A low alpha means the
                // gate decays slowly — brief mid-sentence pauses (~1–4 ticks)
                // don't open it, while a genuine turn change (~5+ quiet ticks,
                // ≥500 ms) naturally drops the EMA below threshold. The discrete
                // GATE_HOLD_FRAMES approach that preceded this only tolerated
                // gaps up to 300 ms; the EMA handles longer Windows WASAPI
                // delivery gaps without introducing a hard post-speech suppression
                // window that would clip the founder's first words.
                const GATE_EMA_ALPHA: f32 = 0.3;
                let mut sys_rms_ema: f32 = 0.0;

                // Diagnostic state
                let mut last_gate_open: bool = false;
                let mut tick_count: u32 = 0;
                let mut last_dg_send = std::time::Instant::now();
                let mut dg_bytes_last_sec: usize = 0;
                let mut cleanup_active = false;
                let mut cleanup_delay_ms = 0u32;
                let mut session_bleed_frames = 0usize;

                #[cfg(target_os = "macos")]
                let mut aec = crate::audio::aec::EchoCanceller3::new(16_000);

                loop {
                    tokio::select! {
                        chunk = audio_rx.recv() => {
                            match chunk {
                                Some(c) => match c.channel {
                                    AudioChannel::Microphone => mic_buf.extend(c.pcm),
                                    AudioChannel::SystemOutput => sys_buf.extend(c.pcm),
                                },
                                None => break,
                            }
                        }
                        _ = tick.tick() => {
                            if mic_buf.is_empty() && sys_buf.is_empty() {
                                continue;
                            }
                            tick_count += 1;
                            let mut audio_route_changed = false;
                            if tick_count % 10 == 0 {
                                let (current_input, current_output) =
                                    current_default_audio_device_names();
                                if current_input != input_device_name
                                    || current_output != output_device_name
                                {
                                    tracing::info!(
                                        event = "audio.mac.route.changed",
                                        previous_input = input_device_name.as_deref().unwrap_or("unknown"),
                                        current_input = current_input.as_deref().unwrap_or("unknown"),
                                        previous_output = output_device_name.as_deref().unwrap_or("unknown"),
                                        current_output = current_output.as_deref().unwrap_or("unknown"),
                                        "default audio route changed; resetting speaker cleanup state"
                                    );
                                    input_device_name = current_input;
                                    output_device_name = current_output;
                                    mic_buf.clear();
                                    sys_buf.clear();
                                    sys_history.clear();
                                    recent_bleed.clear();
                                    recent_bleed_delays.clear();
                                    sys_rms_ema = 0.0;
                                    last_gate_open = false;
                                    cleanup_active = false;
                                    cleanup_delay_ms = 0;
                                    session_bleed_frames = 0;
                                    #[cfg(target_os = "macos")]
                                    {
                                        aec = crate::audio::aec::EchoCanceller3::new(16_000);
                                    }
                                    audio_route_changed = true;
                                }
                            }

                            // Log buffer fill / starvation once per second (every 10 ticks).
                            if tick_count % 10 == 0 {
                                tracing::debug!(
                                    event = "audio.win.forwarder.tick",
                                    mic_samples = mic_buf.len(),
                                    sys_samples = sys_buf.len(),
                                    mic_starved = (mic_buf.len() < FRAME_SAMPLES),
                                    sys_starved = (sys_buf.len() < FRAME_SAMPLES),
                                    "forwarder buffer state (1s)"
                                );
                            }

                            let mic = deepgram::pop_frame(&mut mic_buf, FRAME_SAMPLES);
                            let sys = deepgram::pop_frame(&mut sys_buf, FRAME_SAMPLES);
                            // AEC spike wants the RAW mic + RAW system, not the
                            // gated/AEC'd mic_out/sys_out computed below (which
                            // move `mic`/`sys`). Clone here, before those moves,
                            // and only when capture is active so the shipped
                            // path pays no per-frame cost.
                            let (mic_dbg, sys_dbg) = if debug_capture.is_some() {
                                (mic.clone(), sys.clone())
                            } else {
                                (Vec::new(), Vec::new())
                            };
                            sys_history.extend(sys.iter().copied());
                            while sys_history.len() > FRAME_SAMPLES * 40 {
                                sys_history.pop_front();
                            }

                            // Compute mic RMS before mic is consumed by the gate branch.
                            let mic_rms = rms(&mic);

                            // Echo gate: suppress mic when loopback is active.
                            let sys_rms = rms(&sys);
                            sys_rms_ema = GATE_EMA_ALPHA * sys_rms
                                + (1.0 - GATE_EMA_ALPHA) * sys_rms_ema;

                            // Pure, unit-tested decision (see audio::echo_gate).
                            let gate = crate::audio::echo_gate::decide(mic_rms, sys_rms_ema);
                            let gate_open = gate.gate_open;
                            let founder_speaking = gate.founder_speaking;
                            if gate_open != last_gate_open {
                                tracing::debug!(
                                    event = "audio.win.echo_gate.transition",
                                    gate_open,
                                    sys_rms_ema,
                                    mic_rms,
                                    founder_speaking,
                                    "echo gate state changed"
                                );
                                last_gate_open = gate_open;
                            }

                            let paused_now = paused_for_audio.load(Ordering::Relaxed);
                            let muted_now = mic_muted_for_audio.load(Ordering::Relaxed);

                            // Capture-health tally (skip paused frames, which are
                            // intentionally silent). A system channel that never
                            // crosses the active floor while the mic does means the
                            // remote party isn't being captured at all.
                            if !paused_now {
                                audio_health_for_audio.record_frame(mic_rms, sys_rms);
                            }
                            // Log-only (no UX): record the condition once so it
                            // lands in the local log alongside our other errors;
                            // the durable signal is sys_channel_silent in
                            // session_ended telemetry. A user-facing recovery
                            // gate is deferred to a follow-up.
                            if !other_side_silent_logged
                                && tick_count % 10 == 0
                                && audio_health_for_audio.should_warn_other_side_silent()
                            {
                                other_side_silent_logged = true;
                                tracing::warn!(
                                    event = "audio.system_channel.silent",
                                    "system-audio channel produced no audio while the founder spoke — the other party isn't being captured"
                                );
                            }

                            let (best_echo_corr, best_echo_delay_ms) =
                                echo_leak_estimate(&mic, &sys_history, FRAME_SAMPLES);
                            let mic_to_sys_rms = if sys_rms > 0.000_001 {
                                mic_rms / sys_rms
                            } else {
                                0.0
                            };
                            let signal_bleed_likely = signal_bleed_likely(
                                sys_rms_ema,
                                mic_rms,
                                sys_rms,
                                best_echo_corr,
                                mic_to_sys_rms,
                                founder_speaking,
                            );
                            recent_bleed.push_back(signal_bleed_likely);
                            if recent_bleed.len() > 30 {
                                recent_bleed.pop_front();
                            }
                            if signal_bleed_likely {
                                session_bleed_frames += 1;
                                recent_bleed_delays.push_back(best_echo_delay_ms);
                                if recent_bleed_delays.len() > 30 {
                                    recent_bleed_delays.pop_front();
                                }
                            }
                            let sustained_bleed_frames =
                                recent_bleed.iter().filter(|&&likely| likely).count();
                            let stable_delay = stable_echo_delay(&recent_bleed_delays);
                            let required_frames = 10;
                            let cleanup_would_enable =
                                session_bleed_frames >= required_frames && stable_delay;
                            if cleanup_would_enable && !cleanup_active {
                                cleanup_active = true;
                                cleanup_delay_ms = best_echo_delay_ms;
                                tracing::info!(
                                    event = "audio.mac.speaker_cleanup.enabled",
                                    cleanup_delay_ms,
                                    sustained_bleed_frames,
                                    session_bleed_frames,
                                    best_echo_corr,
                                    mic_to_sys_rms,
                                    "speaker-bleed cleanup enabled"
                                );
                            } else if cleanup_active && stable_delay {
                                cleanup_delay_ms = best_echo_delay_ms;
                            }
                            let sys_for_cleanup =
                                delayed_sys_frame(&sys_history, FRAME_SAMPLES, cleanup_delay_ms)
                                    .unwrap_or_else(|| sys.clone());

                            // macOS: preserve the raw mic. AEC/gating caused
                            // real founder speech to disappear during and after
                            // overlap, both with headphones and on speakers.
                            // Remote speaker bleed on laptop speakers is handled
                            // later by one-way EchoGuard: keep the clean Prospect
                            // channel, and drop matching duplicate Founder text.
                            #[cfg(target_os = "macos")]
                            let mic_out = if paused_now || muted_now {
                                vec![0.0f32; mic.len()]
                            } else if cleanup_active {
                                aec.process(&mic, &sys_for_cleanup)
                            } else {
                                mic
                            };
                            #[cfg(not(target_os = "macos"))]
                            let mic_out = if paused_now || gate_open || muted_now {
                                vec![0.0f32; mic.len()]
                            } else {
                                mic
                            };
                            let sys_out = if paused_now { vec![0.0f32; sys.len()] } else { sys };

                            let interleaved = deepgram::interleave_lr(&mic_out, &sys_out);
                            let pcm_i16 = deepgram::f32_to_i16(&interleaved);
                            #[cfg(target_os = "macos")]
                            let aec_mic_rms = if cleanup_active {
                                Some(rms(&mic_out))
                            } else {
                                None
                            };
                            #[cfg(not(target_os = "macos"))]
                            let aec_mic_rms = None;
                            if let Some(debug) = debug_capture.as_mut() {
                                // Raw (pre-gate/pre-AEC) interleave, not the
                                // `pcm_i16` fed to the live transcription sink.
                                let raw_interleaved = deepgram::interleave_lr(&mic_dbg, &sys_dbg);
                                debug.write_audio(&deepgram::f32_to_i16(&raw_interleaved));
                                debug.write_metrics(&AudioDebugMetrics {
                                    tick: tick_count,
                                    t_sec: tick_count as f64 * (EMIT_MS as f64 / 1000.0),
                                    mic_rms,
                                    sys_rms,
                                    sys_rms_ema,
                                    gate_open,
                                    founder_speaking,
                                    paused: paused_now,
                                    muted: muted_now,
                                    input_device_name: input_device_name.clone(),
                                    output_device_name: output_device_name.clone(),
                                    audio_route_changed,
                                    mic_samples_buffered: mic_buf.len(),
                                    sys_samples_buffered: sys_buf.len(),
                                    mic_starved: mic_buf.len() < FRAME_SAMPLES,
                                    sys_starved: sys_buf.len() < FRAME_SAMPLES,
                                    best_echo_corr,
                                    best_echo_delay_ms,
                                    mic_to_sys_rms,
                                    signal_bleed_likely,
                                    sustained_bleed_frames,
                                    session_bleed_frames,
                                    stable_delay,
                                    cleanup_would_enable,
                                    cleanup_active,
                                    cleanup_delay_ms,
                                    aec_mic_rms,
                                });
                            }

                            // Deepgram send gap and per-second byte aggregate.
                            let send_now = std::time::Instant::now();
                            let gap_ms = send_now.duration_since(last_dg_send).as_millis();
                            if gap_ms > 500 {
                                tracing::warn!(
                                    event = "audio.win.deepgram.send",
                                    gap_ms,
                                    "Deepgram audio send gap exceeded 500ms"
                                );
                            }
                            dg_bytes_last_sec += pcm_i16.len() * 2;
                            last_dg_send = send_now;
                            if tick_count % 10 == 0 {
                                tracing::debug!(
                                    event = "audio.win.deepgram.send",
                                    bytes = dg_bytes_last_sec,
                                    "Deepgram send aggregate (1s)"
                                );
                                dg_bytes_last_sec = 0;
                            }

                            // Identical audio to both providers; only the
                            // wire framing differs. Deepgram gets the L/R
                            // interleave (channel attribution); Speechmatics
                            // gets mic + system as separate channels for
                            // channel_and_speaker (mic = "you", system
                            // diarized). Founder attribution is the same
                            // mechanism on both — only remote-speaker
                            // separation is added.
                            let send_ok = match &audio_sink {
                                AudioSink::Deepgram(tx) => tx.send(pcm_i16).await.is_ok(),
                                AudioSink::Speechmatics(tx) => {
                                    // Same mic_out as the Deepgram path (macOS:
                                    // raw + conditional AEC on detected bleed;
                                    // Windows: OS-AEC'd comms mic). Echo on the
                                    // mic is removed downstream by the text-
                                    // level EchoGuard — same layering as the
                                    // shipped Deepgram stereo path.
                                    let mic_i16 = deepgram::f32_to_i16(&mic_out);
                                    let sys_i16 = deepgram::f32_to_i16(&sys_out);
                                    tx.send(speechmatics::ChannelFrame {
                                        chan: Chan::Mic,
                                        pcm: mic_i16,
                                    })
                                    .await
                                    .is_ok()
                                        && tx
                                            .send(speechmatics::ChannelFrame {
                                                chan: Chan::System,
                                                pcm: sys_i16,
                                            })
                                            .await
                                            .is_ok()
                                }
                            };
                            if !send_ok {
                                break;
                            }
                        }
                        _ = cancel.changed() => {
                            if *cancel.borrow() {
                                break;
                            }
                        }
                    }
                }
                if let Some(debug) = debug_capture {
                    debug.finish();
                }
            }
            AudioLayout::Mono => loop {
                tokio::select! {
                    chunk = audio_rx.recv() => {
                        match chunk {
                            Some(chunk) => {
                                let pcm_i16 = if paused_for_audio.load(Ordering::Relaxed)
                                    || (chunk.channel == AudioChannel::Microphone
                                        && mic_muted_for_audio.load(Ordering::Relaxed))
                                {
                                    vec![0i16; chunk.pcm.len()]
                                } else {
                                    deepgram::f32_to_i16(&chunk.pcm)
                                };
                                // Mono capture only ever resolves to Deepgram
                                // (channel_and_speaker needs both channels).
                                let sent = match &audio_sink {
                                    AudioSink::Deepgram(tx) => tx.send(pcm_i16).await.is_ok(),
                                    AudioSink::Speechmatics(_) => {
                                        tracing::error!(
                                            "speechmatics sink on mono capture — unreachable"
                                        );
                                        false
                                    }
                                };
                                if !sent {
                                    break;
                                }
                            }
                            None => break,
                        }
                    }
                    _ = cancel.changed() => {
                        if *cancel.borrow() {
                            break;
                        }
                    }
                }
            },
        }
        drop(audio_sink);
        audio_source.stop().await;
        tracing::info!("live audio streaming stopped");
    });

    // Spawn utterance forwarding -> frontend events + coach buffer + SQLite
    let app_for_utterances = app.clone();
    let buffer_for_utterances = Arc::clone(&buffer);
    let sid_for_utterances = session_id.clone();
    let db_for_utterances = Arc::clone(&db);
    tokio::spawn(async move {
        let mut echo_guard = EchoGuard::new();
        let mut lexical_matcher = lexical_matcher;
        while let Some(mut u) = utterance_rx.recv().await {
            // Resumed segments arrive on a fresh Deepgram stream whose clock
            // restarts at 0. Shift every field-carrying timestamp past the
            // prior segment BEFORE anything downstream reads it — this single
            // point covers the UI emit, lexical matcher, DB insert, and coach
            // buffer, so the whole timeline stays monotonic across a resume.
            if resume_offset > 0.0 {
                u.t_start += resume_offset;
                u.t_end += resume_offset;
            }
            if u.is_final {
                match u.speaker {
                    SpeakerId::Prospect => {
                        // Preserve the remote/system channel. We used to dedupe
                        // both directions, but a false positive here deletes
                        // real THEM/PROSPECT text before it reaches the UI or DB.
                        // The high-impact failure mode is the opposite direction:
                        // remote audio bleeding into the mic and appearing as
                        // YOU/FOUNDER, which is still handled below.
                        echo_guard.remember_prospect(u.t_end, &u.text);
                    }
                    SpeakerId::Founder => {
                        if echo_guard.is_prospect_echo(u.t_end, &u.text) {
                            tracing::debug!(text = %u.text, "echo dedup: dropping founder utterance that matches recent prospect");
                            continue;
                        }
                        echo_guard.remember_founder(u.t_end, &u.text);
                    }
                    _ => {}
                }
            }

            let speaker_str = match u.speaker {
                SpeakerId::Founder => "founder",
                SpeakerId::Prospect => "prospect",
                SpeakerId::Unknown => "unknown",
            };
            let event = UtteranceEvent {
                speaker: speaker_str.to_string(),
                text: u.text.clone(),
                t_start: u.t_start,
                t_end: u.t_end,
                is_final: u.is_final,
                remote_label: u.remote_label,
            };

            let _ = app_for_utterances.emit("transcript:utterance", &event);

            if u.is_final {
                // Deterministic lexical "avoid" rules: fire per occurrence,
                // off the LLM tick / debounce. After echo-dedup above.
                if let Some(matcher) = lexical_matcher.as_mut() {
                    for nudge in matcher.on_utterance(&u.text, u.speaker, u.t_end) {
                        let _ = lexical_nudge_tx.send(NudgeMsg::Live(nudge));
                    }
                }
                let db = Arc::clone(&db_for_utterances);
                let sid = sid_for_utterances.clone();
                let speaker = speaker_str.to_string();
                let text = u.text.clone();
                let t_start = u.t_start;
                let t_end = u.t_end;
                let remote_label = u.remote_label;
                if let Err(e) = tokio::task::spawn_blocking(move || {
                    if let Err(e) = db.insert_utterance(&sid, &speaker, &text, t_start, t_end, remote_label) {
                        tracing::error!("failed to persist utterance: {e}");
                    }
                })
                .await
                {
                    tracing::error!("utterance persistence task failed: {e}");
                }

                let mut buf = buffer_for_utterances.lock().await;
                buf.push(u);
            }
        }
        // The utterance stream closed. Distinguish an intentional end from a
        // premature stream death: if cancel was flipped (user stop / 4h cap /
        // meeting-end auto-stop), this is a clean finish — emit session:complete
        // so the frontend navigates to the review. Otherwise the stream died
        // under us mid-call; emit session:stream_lost instead so the frontend
        // surfaces the soft-stop banner rather than yanking the user to a
        // truncated review (the transcript so far is already persisted in
        // SQLite — nothing is lost by staying put).
        let user_ended = *cancel_rx_utterances.borrow();
        if user_ended {
            tracing::info!(
                event = "audio.session.end_triggered",
                session_id = %sid_for_utterances,
                reason = "utterance_stream_exhausted",
                "session:complete emitted — utterance stream closed after cancel"
            );
            let _ = app_for_utterances.emit("session:complete", &sid_for_utterances);
        } else {
            tracing::warn!(
                event = "audio.session.stream_lost",
                session_id = %sid_for_utterances,
                reason = "utterance_stream_exhausted_uncancelled",
                "session:stream_lost emitted — Deepgram stream closed mid-call without a stop request"
            );
            let _ = app_for_utterances.emit("session:stream_lost", &sid_for_utterances);
        }
    });

    // Spawn nudge forwarding -> frontend events + SQLite
    let app_for_nudges = app.clone();
    let db_for_nudges = Arc::clone(&db);
    let sid_for_nudges = session_id.clone();
    let coach_notify = coach_notifications_enabled;
    let surface_gate_nudges = Arc::clone(&surface_gate);
    let drop_counters_nudges = Arc::clone(&coach_drop_counters);
    tokio::spawn(async move {
        while let Some(msg) = nudge_rx.recv().await {
            let mut nudge = match msg {
                NudgeMsg::Live(n) => n,
                // Loop-level state-mask drop: persisted flagged, never
                // emitted (the review's post-call advice surface).
                NudgeMsg::Suppressed(n, reason) => {
                    let _ = persist_nudge_row(&db_for_nudges, &sid_for_nudges, &n, Some(reason))
                        .await;
                    continue;
                }
            };
            let admission = match gate_admit_nudge(&surface_gate_nudges, &drop_counters_nudges, &nudge)
            {
                NudgeGateOutcome::Admit { demoted } => NudgeAdmissionView { demoted },
                NudgeGateOutcome::Suppress { reason } => {
                    // Persisted flagged, never emitted — the review's
                    // post-call advice section shows what the live
                    // rationing withheld.
                    let _ =
                        persist_nudge_row(&db_for_nudges, &sid_for_nudges, &nudge, Some(reason))
                            .await;
                    continue;
                }
            };
            // Persist first so the emitted event carries the real DB id
            // (dismiss/expand need it) — same pattern as guidance cards.
            // Persist BEFORE demotion rendering: the row keeps the
            // upstream severity.
            let nudge_id = persist_nudge_row(&db_for_nudges, &sid_for_nudges, &nudge, None).await;
            let notify_allowed = apply_demotion_rendering(&mut nudge, admission.demoted);
            let event = NudgeEvent {
                id: nudge_id,
                emoji: nudge.emoji.clone(),
                label: nudge.label.clone(),
                text: nudge.text.clone(),
                severity: nudge.severity.clone(),
                rule: nudge.rule.clone(),
                evidence_quote: nudge.evidence_quote.clone(),
                t_anchor: nudge.t_anchor,
                nudge_type: nudge.nudge_type.clone(),
            };
            let _ = app_for_nudges.emit("coach:nudge", &event);

            if coach_notify && notify_allowed {
                fire_nudge_notification(&app_for_nudges, &nudge);
            }
        }
    });

    // Spawn stats forwarding -> frontend events
    let app_for_stats = app.clone();
    tokio::spawn(async move {
        while let Some(stats) = stats_rx.recv().await {
            let event = SpeakerStatsEvent {
                founder_ratio: stats.founder_ratio,
                total_seconds: stats.total_seconds,
            };
            let _ = app_for_stats.emit("transcript:speaker_stats", &event);
        }
    });

    Ok(())
}

/// What a start path contributes to the session's pre-call context, before
/// any of it is resolved against saved event prep.
struct PrecallInputs {
    call_context: Option<String>,
    attendee_emails: Option<Vec<String>>,
    calendar_event_id: Option<String>,
}

/// Resolve the counterpart key for a session from the saved prep row and
/// whatever the attendees derived to. A disabled prep short-circuits both,
/// which is the whole point of the flag: no key means no cross-call memory
/// for this call.
fn resolve_counterpart_key(
    prep: Option<&store::EventPrepRow>,
    derived: Option<String>,
) -> Option<String> {
    if prep.is_some_and(|p| p.counterpart_disabled) {
        return None;
    }
    prep.and_then(|p| p.company_domain.as_deref())
        .and_then(crate::coach::crosscall::normalize_company_key)
        .or(derived)
}

/// Resolve and merge the notes + company key a start path carries onto an
/// existing session row. Shared by `start_live_session` (fresh row) and
/// `start_recording_from_plan` (planned row that already holds Plan-page
/// context), so a call started from a calendar event picks up that event's
/// saved prep either way.
///
/// Precedence for the company key is saved prep → calendar-derived, and it
/// only lands when the row has none. Notes don't have a precedence at all:
/// `merge_precall_context` APPENDS them to whatever the row already
/// carries, because the founder writing prep on the Plan page and writing
/// notes against the meeting are two additions to one context bag, not two
/// candidates for one slot.
async fn attach_precall_context(
    app: &tauri::AppHandle,
    db: &Arc<Store>,
    session_id: &str,
    inputs: PrecallInputs,
) -> Result<(), String> {
    let settings = load_settings_sync(app);
    let self_email = settings.integrations.google_calendar.google_email.clone();
    let self_site = settings.founder.website.clone();
    let self_others = settings.founder.other_emails.clone();
    let db_ref = Arc::clone(db);
    let sid = session_id.to_string();
    let PrecallInputs {
        call_context,
        attendee_emails,
        calendar_event_id,
    } = inputs;
    let notes_typed = call_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let derived = attendee_emails.as_deref().and_then(|emails| {
        // Both tiers key. A lone freemail address on an invite is usually
        // the person you're meeting — declining to use it would defeat
        // person-level threading for the rare case of a founder invited
        // under a second identity, which `other_emails` already covers.
        // The tier is logged so a mis-key stays diagnosable, and the
        // upcoming-call history panel is where a wrong one gets corrected.
        crate::coach::crosscall::derive_counterpart_domain(
            emails,
            &crate::coach::crosscall::SelfIdentity {
                email: self_email.as_deref(),
                site: self_site.as_deref(),
                other_emails: &self_others,
            },
        )
        .map(|d| {
            tracing::info!(key = %d.key, confidence = ?d.confidence, "counterpart key derived");
            d.key
        })
    });
    let sid_for_log = session_id.to_string();
    let _ = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let prep = calendar_event_id
            .as_deref()
            .and_then(|eid| db_ref.get_event_prep(eid).ok().flatten());
        // Both the typed field AND the saved prep contribute: the picker
        // prefills from prep, so they're usually the same text (deduped in
        // `merge_call_context`), but a founder who typed something fresh
        // over a prefill shouldn't lose either half.
        let prep_notes = prep.as_ref().and_then(|p| p.notes.clone());
        let notes = match (notes_typed, prep_notes) {
            (Some(typed), Some(saved)) if !typed.contains(saved.trim()) => {
                Some(format!("{saved}\n\n{typed}"))
            }
            (Some(typed), _) => Some(typed),
            (None, saved) => saved,
        };
        let domain = resolve_counterpart_key(prep.as_ref(), derived);
        if notes.is_some() || domain.is_some() {
            db_ref.merge_precall_context(&sid, notes.as_deref(), domain.as_deref())?;
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| tracing::warn!(session_id = %sid_for_log, "pre-call context attach failed: {e}"));
    Ok(())
}

/// Start a live session. `title` is optional: when present (e.g. the
/// meeting-detected toast passes one pre-composed with the meeting
/// name + date), it's stored verbatim. When absent or empty, we fall
/// back to the dated default ("Apr 20, 2026 · 2:32 PM").
///
/// Pre-call context: `call_context` is quick-start notes typed in the mode
/// picker; `attendee_emails` come from the upcoming-calls list
/// (calendar-derived); `calendar_event_id` pulls any notes saved earlier
/// against that event. `company_domain` no longer keys the call, it only
/// feeds the has_company telemetry flag below; the counterpart key comes
/// from saved event prep, falling back to the calendar-derived attendees,
/// unless the prep's `counterpart_disabled` flag is set, in which case the
/// call keys nothing (see `resolve_counterpart_key`). All of it lands on
/// the session row BEFORE `run_live_recording` reads it, so the notes feed
/// the live context summary and the domain keys cross-call context.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn start_live_session(
    app: tauri::AppHandle,
    title: Option<String>,
    call_plan: Option<Vec<String>>,
    planned_duration_sec: Option<i64>,
    mode: Option<String>,
    call_context: Option<String>,
    company_domain: Option<String>,
    attendee_emails: Option<Vec<String>>,
    calendar_event_id: Option<String>,
) -> Result<String, String> {
    let session_id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now();

    let db = app.state::<Arc<Store>>();
    let db_ref = Arc::clone(&db);
    let sid_for_db = session_id.clone();
    let started_str = now.to_rfc3339();
    let resolved_title: String = title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(200).collect())
        .unwrap_or_else(|| default_session_title(chrono::Local::now()));
    let plan = sanitize_call_plan(call_plan);
    let plan_for_db = plan.clone();
    let raw_mode = mode.as_deref().unwrap_or("discovery");
    let session_mode = validate_mode(&app, raw_mode)?;
    let mode_for_db = session_mode.clone();
    tokio::task::spawn_blocking(move || {
        db_ref.create_session(
            &sid_for_db,
            &started_str,
            &resolved_title,
            if plan_for_db.is_empty() {
                None
            } else {
                Some(plan_for_db.as_slice())
            },
            planned_duration_sec,
            &mode_for_db,
        )
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))?;

    // Attach pre-call context before recording starts. The founder's own
    // domain (from the connected Google account) never becomes the key.
    let notes_typed = call_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    attach_precall_context(
        &app,
        &db,
        &session_id,
        PrecallInputs {
            call_context: notes_typed.clone(),
            attendee_emails: attendee_emails.clone(),
            calendar_event_id,
        },
    )
    .await?;
    if let Some(notes) = &notes_typed {
        if let Some(t) = telemetry_client(&app) {
            t.emit(telemetry::Event::PreCallNotesSaved(
                tel::PreCallNotesSavedAttrs {
                    source: tel::PreCallNotesSource::StartFlow,
                    chars: notes.chars().count() as u32,
                    has_company: company_domain
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty()),
                },
            ));
        }
    }

    run_live_recording(
        &app,
        session_id.clone(),
        plan,
        planned_duration_sec,
        now,
        &session_mode,
        None,
    )
    .await?;
    Ok(session_id)
}

/// Human names for a mode's rule ids, so the trends receipts read as
/// behaviours rather than codes ("vc-06" → "Pitching over listening").
///
/// Custom modes carry the name on each compiled rule. Builtins keep theirs in
/// the prompt's own `### F-01 — Buried answer (…)` headings, which is parsed
/// rather than mirrored into a lookup table: a second copy would drift from
/// the prompt the moment someone renames a rule, and the prompt is the thing
/// that actually defines them.
fn rule_names_for_mode(
    app: &tauri::AppHandle,
    mode: &str,
) -> std::collections::HashMap<String, String> {
    use std::collections::HashMap;
    if let Some(id) = mode.strip_prefix("custom:") {
        return match load_custom_mode_sync(app, id) {
            Some(cm) => cm
                .coach_rules
                .iter()
                .map(|r| (r.id.trim().to_lowercase(), r.name.clone()))
                .collect(),
            None => HashMap::new(),
        };
    }
    let prompt = match mode {
        "discovery" => coach_loop::SYSTEM_PROMPT.to_string(),
        "sales" => crate::coach::prompts::sales::coach_system_prompt(),
        "fundraising" => crate::coach::prompts::fundraising::coach_system_prompt(),
        _ => return HashMap::new(),
    };
    parse_rule_headings(&prompt)
}

/// Pull `### <id> — <name> (...)` headings out of a coach prompt.
fn parse_rule_headings(prompt: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for line in prompt.lines() {
        let Some(rest) = line.trim().strip_prefix("### ") else {
            continue;
        };
        for sep in [" — ", " – ", " - "] {
            let Some((id, name)) = rest.split_once(sep) else {
                continue;
            };
            // Drop the trailing "(🛑, cooldown: 90s)" annotation.
            let name = name.split('(').next().unwrap_or(name).trim();
            let id = id.trim().to_lowercase();
            if !id.is_empty() && !name.is_empty() {
                out.insert(id, name.to_string());
            }
            break;
        }
    }
    out
}

/// Swap the wire identifiers a `TrendsReport` carries for names a founder
/// recognises: the mode's own label, and each rule's own name.
///
/// Runs on every read rather than once at generation, because the report is
/// cached against the stored audits — baking names in at generation would
/// freeze them until a new call invalidated the cache, so a renamed mode (or
/// this resolution shipping at all) wouldn't appear.
fn resolve_display_names(app: &tauri::AppHandle, report: &mut audit::trends::TrendsReport) {
    let mode_label = |mode: &str| -> Option<String> {
        let id = mode.strip_prefix("custom:")?;
        match load_custom_mode_sync(app, id) {
            Some(cm) => Some(format!("{} {}", cm.emoji, cm.label).trim().to_string()),
            // Deleted since those calls were recorded. The id fragment keeps
            // two deleted modes from collapsing into one row and silently
            // merging their counts.
            None => Some(format!("Deleted mode ({})", &id[id.len().saturating_sub(4)..])),
        }
    };
    for v in &mut report.volumes {
        if let Some(l) = mode_label(&v.mode) {
            v.label = l;
        }
    }
    for m in &mut report.modes {
        if let Some(l) = mode_label(&m.mode) {
            m.label = l;
        }
    }
    for r in &mut report.receipts {
        if let Some(l) = mode_label(&r.mode) {
            r.label = l;
        }
        let names = rule_names_for_mode(app, &r.mode);
        for row in &mut r.rules {
            if let Some(name) = names.get(&row.rule) {
                row.rule = name.clone();
            }
        }
    }
}

/// `duration_ms` is `Some` only on a fresh generation (the round-trip);
/// `None` means the cache served it, which is also the cost signal — a
/// generation is up to three model calls, a cache hit is none.
fn emit_trends_viewed(
    app: &tauri::AppHandle,
    report: &audit::trends::TrendsReport,
    duration_ms: Option<u32>,
) {
    if let Some(t) = telemetry_client(app) {
        t.emit(telemetry::Event::TrendsViewed(tel::TrendsViewedAttrs {
            generated: duration_ms.is_some(),
            duration_ms,
            total_calls: report.total_calls.max(0) as u32,
            findings: report.modes.iter().map(|m| m.findings.len()).sum::<usize>() as u32,
            moments: report.modes.iter().map(|m| m.moments.len()).sum::<usize>() as u32,
        }));
    }
}

/// The cross-call trends page. Generated on view and cached against a
/// fingerprint of the stored audits, so it refreshes the first time it's
/// opened after a call finishes and costs nothing on repeat opens — the same
/// generate-on-view trade practice reports make.
#[tauri::command]
pub async fn get_trends_report(
    app: tauri::AppHandle,
    refresh: Option<bool>,
) -> Result<serde_json::Value, String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);

    let fp_db = Arc::clone(&db);
    let fingerprint = tokio::task::spawn_blocking(move || fp_db.trends_fingerprint())
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?;

    if !refresh.unwrap_or(false) {
        let hit_db = Arc::clone(&db);
        let fp = fingerprint.clone();
        if let Ok(Ok(Some(json))) =
            tokio::task::spawn_blocking(move || hit_db.cached_trends(&fp)).await
        {
            if let Ok(mut cached) = serde_json::from_str::<audit::trends::TrendsReport>(&json) {
                // Resolve on read, not once at generation: a cached report
                // otherwise keeps whatever names were current when it was
                // built, so renaming a custom mode — or shipping this
                // resolution at all — wouldn't show until the next call
                // happened to invalidate the cache.
                resolve_display_names(&app, &mut cached);
                if let Ok(v) = serde_json::to_value(&cached) {
                    emit_trends_viewed(&app, &cached, None);
                    return Ok(v);
                }
            }
        }
    }

    let install_id_str = install_id(&app);
    let snapshot = surface_models(&app).await;
    // Rides the audit surface: same cadence, same cost profile, and the admin
    // can retarget it without a desktop release.
    let model = backend::assignment_for(&snapshot, "audit").model;

    let gen_db = Arc::clone(&db);
    let started = std::time::Instant::now();
    let mut report = audit::trends::generate(&gen_db, &install_id_str, &model)
        .await
        .map_err(|e| format!("trends generation failed: {e}"))?;

    resolve_display_names(&app, &mut report);
    emit_trends_viewed(&app, &report, Some(started.elapsed().as_millis() as u32));

    let json = serde_json::to_string(&report).map_err(|e| format!("serialize: {e}"))?;
    let save_db = Arc::clone(&db);
    let fp = fingerprint.clone();
    let json_for_db = json.clone();
    let _ = tokio::task::spawn_blocking(move || save_db.put_cached_trends(&fp, &json_for_db)).await;

    serde_json::from_str(&json).map_err(|e| format!("deserialize: {e}"))
}

/// Save (or clear) pre-call notes against an upcoming calendar event.
/// Calendar events are ephemeral, so this is the one durable artifact keyed
/// by an event id; `start_live_session` picks it up via `calendar_event_id`.
/// `counterpart_disabled` switches cross-call keying off for this one event,
/// independent of the notes; `resolve_counterpart_key` checks it before
/// derivation ever runs, so a disabled row keys nothing even with notes set.
#[tauri::command]
pub async fn save_event_prep(
    app: tauri::AppHandle,
    event_id: String,
    notes: Option<String>,
    company_domain: Option<String>,
    counterpart_disabled: bool,
) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let db_ref = Arc::clone(&db);
    let normalized = company_domain
        .as_deref()
        .and_then(crate::coach::crosscall::normalize_company_key);
    let chars = notes
        .as_deref()
        .map(|n| n.trim().chars().count())
        .unwrap_or(0) as u32;
    let has_company = normalized.is_some();
    let now = chrono::Utc::now().to_rfc3339();
    let event_id_for_read = event_id.clone();
    // Read the prior row inside the same spawn_blocking, before the upsert
    // overwrites it, so the flip is detected off the same row the upsert
    // writes to rather than a racing separate read.
    let flipped = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<bool>> {
        let was_disabled = db_ref
            .get_event_prep(&event_id_for_read)?
            .map(|p| p.counterpart_disabled)
            .unwrap_or(false);
        db_ref.upsert_event_prep(
            &event_id,
            notes.as_deref(),
            normalized.as_deref(),
            counterpart_disabled,
            &now,
        )?;
        Ok((was_disabled != counterpart_disabled).then_some(counterpart_disabled))
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))?;
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::PreCallNotesSaved(
            tel::PreCallNotesSavedAttrs {
                source: tel::PreCallNotesSource::Upcoming,
                chars,
                has_company,
            },
        ));
        if let Some(disabled) = flipped {
            t.emit(telemetry::Event::CounterpartAssociationChanged { disabled });
        }
    }
    Ok(())
}

/// Fetch saved pre-call notes for a batch of upcoming event ids (the
/// Upcoming list passes everything it renders; misses are simply absent).
#[tauri::command]
pub async fn get_event_preps(
    app: tauri::AppHandle,
    event_ids: Vec<String>,
) -> Result<Vec<crate::store::EventPrepRow>, String> {
    let db = app.state::<Arc<Store>>();
    let db_ref = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db_ref.get_event_preps(&event_ids))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

/// Company call history for the pre-call prep surfaces. Resolves the company
/// key from an explicit value or calendar attendee emails (the founder's own
/// domain and freemail providers never match), then returns prior completed
/// calls with their audit callSummary facts, most recent first.
#[derive(serde::Serialize)]
pub struct CompanyCallHistory {
    /// The resolved match key, so the UI can prefill/display it.
    pub domain: Option<String>,
    pub calls: Vec<crate::coach::crosscall::PriorCallSummary>,
}

#[tauri::command]
pub async fn get_company_call_history(
    app: tauri::AppHandle,
    company_domain: Option<String>,
    attendee_emails: Option<Vec<String>>,
) -> Result<CompanyCallHistory, String> {
    let settings = load_settings_sync(&app);
    let self_email = settings.integrations.google_calendar.google_email.clone();
    let self_site = settings.founder.website.clone();
    let self_others = settings.founder.other_emails.clone();
    let derived = attendee_emails.as_deref().and_then(|emails| {
        crate::coach::crosscall::derive_counterpart_domain(
            emails,
            &crate::coach::crosscall::SelfIdentity {
                email: self_email.as_deref(),
                site: self_site.as_deref(),
                other_emails: &self_others,
            },
        )
    });
    let domain = company_domain
        .as_deref()
        .and_then(crate::coach::crosscall::normalize_company_key)
        .or_else(|| derived.map(|d| d.key));
    let Some(domain) = domain else {
        return Ok(CompanyCallHistory {
            domain: None,
            calls: Vec::new(),
        });
    };
    let db = app.state::<Arc<Store>>();
    let db_ref = Arc::clone(&db);
    let domain_for_db = domain.clone();
    let calls = tokio::task::spawn_blocking(move || {
        db_ref
            .recent_company_calls(
                &domain_for_db,
                None,
                crate::coach::crosscall::MAX_PRIOR_CALLS,
            )
            .map(|rows| {
                rows.iter()
                    .map(crate::coach::crosscall::extract_prior_call_summary)
                    .collect::<Vec<_>>()
            })
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))?;
    Ok(CompanyCallHistory {
        domain: Some(domain),
        calls,
    })
}

/// The About-you onboarding step finished. Length-only telemetry — the
/// profile text itself is written via `update_settings` and stays local.
#[tauri::command]
pub async fn record_onboarding_founder_context(
    app: tauri::AppHandle,
    chars: u32,
    has_name: bool,
) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::OnboardingFounderContextSaved { chars, has_name });
    }
    Ok(())
}

/// The website-context "Include this in my calls" toggle changed value on a
/// Settings save. The frontend only calls this when the saved value differs
/// from what was loaded, so `enabled` reflects an actual flip, not a resave
/// of an unchanged toggle.
#[tauri::command]
pub async fn record_founder_website_context_toggled(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::FounderWebsiteContextToggled { enabled });
    }
    Ok(())
}

/// Fire a native OS notification for a coach nudge when
/// `coach.nudge_notifications` is on. Kept gentle: no window raise, no
/// focus steal — the founder is in a call and the nudge is meant to be
/// peripheral. Title carries the action, body carries the quote.
fn fire_nudge_notification(app: &tauri::AppHandle, nudge: &Nudge) {
    let title_line = format!("{} {}", nudge.emoji, nudge.text);
    let quote = nudge.evidence_quote.trim();
    let body_line = if quote.is_empty() {
        String::new()
    } else {
        let capped: String = quote.chars().take(140).collect();
        let suffix = if quote.chars().count() > 140 {
            "…"
        } else {
            ""
        };
        format!("\u{201C}{capped}{suffix}\u{201D}")
    };
    let mut builder = app.notification().builder().title(&title_line);
    if !body_line.is_empty() {
        builder = builder.body(&body_line);
    }
    match builder.show() {
        Ok(()) => tracing::debug!(title = %title_line, "nudge native notification fired"),
        Err(e) => tracing::warn!("nudge native notification failed: {e}"),
    }
}

/// Parses the frontend's `end_reason` wire string into the typed enum,
/// falling back to `UserStop` for anything missing/unrecognized (the
/// overwhelmingly common case, and safest default for older/mismatched
/// frontend builds mid-rollout).
fn parse_end_reason(raw: Option<&str>) -> tel::EndReason {
    match raw {
        Some("auto_stop") => tel::EndReason::AutoStop,
        Some("cap") => tel::EndReason::Cap,
        Some("orphan") => tel::EndReason::Orphan,
        _ => tel::EndReason::UserStop,
    }
}

#[tauri::command]
pub async fn stop_live_session(
    app: tauri::AppHandle,
    session_id: String,
    end_reason: Option<String>,
) -> Result<(), String> {
    let session_map = get_session_map(&app);
    let mut map = session_map.lock().await;
    if let Some(session) = map.remove(&session_id) {
        let _ = session.cancel_tx.send(true);
        let duration_sec = chrono::Utc::now()
            .signed_duration_since(session.started_at)
            .num_seconds();
        let reason = parse_end_reason(end_reason.as_deref());
        let reason_wire = match reason {
            tel::EndReason::UserStop => "user_stop",
            tel::EndReason::AutoStop => "auto_stop",
            tel::EndReason::Cap => "cap",
            tel::EndReason::Orphan => "orphan",
        };
        tracing::info!(
            event = "audio.win.session.end_triggered",
            session_id,
            reason = reason_wire,
            duration_sec,
            "live session stopped"
        );

        let db = app.state::<Arc<Store>>();
        let db = Arc::clone(&db);
        let sid = session_id.clone();
        let sid_for_counts = session_id.clone();
        let db_for_counts = Arc::clone(&db);
        let db_for_drops = Arc::clone(&db);
        let ended = chrono::Utc::now().to_rfc3339();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = db.finish_session(&sid, &ended, duration_sec, reason_wire) {
                tracing::error!("failed to finish session in db: {e}");
            }
        })
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?;

        let drop_snapshot = session.coach_drop_counters.as_ref().map(|c| c.snapshot());
        persist_coach_drop_counts(&db_for_drops, &session_id, drop_snapshot);

        if let Some(t) = telemetry_client(&app) {
            let counts = tokio::task::spawn_blocking(move || {
                db_for_counts.session_telemetry_counts(&sid_for_counts)
            })
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default();
            let (sys_channel_silent, sys_active_pct) = match session.audio_health.verdict() {
                Some((silent, pct)) => (Some(silent), Some(pct)),
                None => (None, None),
            };
            t.emit(telemetry::Event::SessionEnded(tel::SessionEndedAttrs {
                duration_sec: duration_sec.max(0) as u32,
                nudge_count: counts.nudge_count,
                dismissed_count: counts.dismissed_count,
                nudge_dismissed_count: Some(counts.nudge_dismissed_count),
                nudge_expanded_count: Some(counts.nudge_expanded_count),
                coach_gate_dropped_nudges: drop_snapshot.map(|s| s.gate_nudge),
                coach_gate_dropped_cards: drop_snapshot.map(|s| s.gate_guidance),
                coach_debounce_dropped: drop_snapshot.map(|s| s.debounce),
                coach_similar_dropped_nudges: drop_snapshot.map(|s| s.similar_nudge),
                coach_similar_dropped_cards: drop_snapshot.map(|s| s.similar_guidance),
                coach_answer_grace_dropped: drop_snapshot.map(|s| s.answer_grace),
                coach_probe_settle_dropped: drop_snapshot.map(|s| s.probe_settle),
                coach_exclusion_dropped: drop_snapshot.map(|s| s.exclusion),
                coach_secured_dropped: drop_snapshot.map(|s| s.secured),
                coach_phase_dropped: drop_snapshot.map(|s| s.phase_mask),
                coach_anchor_dropped_nudges: drop_snapshot.map(|s| s.anchor_nudge),
                coach_anchor_dropped_cards: drop_snapshot.map(|s| s.anchor_guidance),
                coach_debounce_dropped_cards: drop_snapshot.map(|s| s.debounce_guidance),
                coach_genre_dropped_cards: drop_snapshot.map(|s| s.genre_guidance),
                coach_dwell_dropped: drop_snapshot.map(|s| s.dwell),
                completed: true,
                sys_channel_silent,
                sys_active_pct,
                end_reason: reason,
                transcription_provider: Some(session.transcription_provider),
                sm_fallback: session.sm_fallback.then_some(true),
                remote_speaker_count: session.remote_count.as_ref().map(|c| c.get()),
                is_practice: false,
                capture_path: session.capture_path,
            }));
        }

        spawn_audit_generation(&app, session_id);

        Ok(())
    } else {
        Err(format!("session {session_id} not found"))
    }
}

// ── Mic mute commands ────────────────────────────────────────────────

#[tauri::command]
pub async fn toggle_mic_mute(app: tauri::AppHandle, session_id: String) -> Result<bool, String> {
    let session_map = get_session_map(&app);
    let map = session_map.lock().await;
    if let Some(session) = map.get(&session_id) {
        let prev = session.mic_muted.fetch_xor(true, Ordering::Relaxed);
        let new_state = !prev;
        tracing::info!(session_id, mic_muted = new_state, "mic mute toggled");
        Ok(new_state)
    } else {
        Err(format!("session {session_id} not found"))
    }
}

#[tauri::command]
pub async fn get_mic_mute_state(app: tauri::AppHandle, session_id: String) -> Result<bool, String> {
    let session_map = get_session_map(&app);
    let map = session_map.lock().await;
    if let Some(session) = map.get(&session_id) {
        Ok(session.mic_muted.load(Ordering::Relaxed))
    } else {
        Err(format!("session {session_id} not found"))
    }
}

// ── Pause / resume ───────────────────────────────────────────────────
//
// A soft pause: both channels are silenced before Deepgram, so nothing
// transcribes and the coach loop idles, but the session and stream stay
// alive (unlike Stop, which ends the call and generates the audit).

#[tauri::command]
pub async fn set_session_paused(
    app: tauri::AppHandle,
    session_id: String,
    paused: bool,
) -> Result<(), String> {
    let session_map = get_session_map(&app);
    let map = session_map.lock().await;
    if let Some(session) = map.get(&session_id) {
        session.paused.store(paused, Ordering::Relaxed);
        tracing::info!(session_id, paused, "session pause toggled");
        Ok(())
    } else {
        Err(format!("session {session_id} not found"))
    }
}

// ── Cross-route session continuity ─────────────────────────────────────
//
// Lets the frontend ask "is a call live, and which one" independent of the
// current route, so a persistent session bar can render outside the live
// call screen. `ActiveSession` (the in-memory session-map entry) has no
// `mode`, so the mode is fetched from the session's DB row.

#[derive(serde::Serialize)]
pub struct ActiveSessionInfo {
    pub session_id: String,
    pub mode: String,
    pub started_at: String,
    pub paused: bool,
}

/// Pure lookup, separated from the command so it's testable without a
/// `tauri::AppHandle`. By product invariant at most one session is ever
/// active; if more than one is somehow active, the most-recently-started
/// session is authoritative.
fn active_session_info(
    map: &std::collections::HashMap<String, ActiveSession>,
    mode_lookup: impl Fn(&str) -> Option<String>,
) -> Option<ActiveSessionInfo> {
    let (id, sess) = map.iter().max_by_key(|(_, s)| s.started_at)?;
    Some(ActiveSessionInfo {
        session_id: id.clone(),
        mode: mode_lookup(id).unwrap_or_else(|| "discovery".to_string()),
        started_at: sess.started_at.to_rfc3339(),
        paused: sess.paused.load(Ordering::Relaxed),
    })
}

#[tauri::command]
pub async fn get_active_session(
    app: tauri::AppHandle,
) -> Result<Option<ActiveSessionInfo>, String> {
    let session_map = get_session_map(&app);
    let map = session_map.lock().await;
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    Ok(active_session_info(&map, |id| {
        match db.session_mode(id) {
            Ok(mode) => mode,
            Err(e) => {
                tracing::warn!(session_id = id, error = ?e, "failed to look up session mode");
                None
            }
        }
    }))
}

// ── Screen Recording permission (system audio = the other person) ────
//
// System audio (the counterpart's voice) is captured via ScreenCaptureKit,
// which is gated by macOS Screen Recording permission. Without it the
// session silently degrades to mic-only — only the user's side. These let
// the UI detect that and point the user at the fix.

/// Non-prompting check. macOS only; other platforms have no equivalent
/// gate for system audio and always return true.
#[tauri::command]
pub fn screen_recording_permitted() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::meeting_detector::window_scan_macos::screen_recording_permission_granted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Open System Settings to the Screen Recording pane (macOS no-op elsewhere).
#[tauri::command]
pub fn open_screen_recording_settings() -> Result<(), String> {
    open_macos_settings(
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
    )
}

#[tauri::command]
pub fn open_microphone_settings() -> Result<(), String> {
    open_macos_settings(
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
    )
}

#[tauri::command]
pub fn open_notification_settings() -> Result<(), String> {
    open_macos_settings("x-apple.systempreferences:com.apple.preference.notifications")
}

/// Mark a detected meeting as handled (the user clicked "Not now" or
/// started a session from the prompt). The detector then suppresses
/// further `meeting:detected` events and native banners for that app
/// until the meeting ends, so one dismissal sticks for the whole call.
#[tauri::command]
pub fn acknowledge_meeting(
    app_slug: String,
    ack: tauri::State<'_, crate::meeting_detector::MeetingAckState>,
) -> Result<(), String> {
    match crate::meeting_detector::MeetingApp::from_slug(&app_slug) {
        Some(app) => {
            ack.acknowledge(app);
            Ok(())
        }
        None => Err(format!("unknown meeting app slug: {app_slug}")),
    }
}

#[allow(unused_variables)]
fn open_macos_settings(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("failed to open System Settings: {e}"))?;
    }
    Ok(())
}

/// Non-prompting snapshot of the OS permissions Nugget relies on. Drives
/// the Settings health view + the proactive permission banner. macOS does
/// real checks; on other platforms the capture-gating perms don't apply,
/// so they report "granted" to avoid false warnings (notifications are
/// still checked for real, cross-platform).
#[derive(Clone, Serialize)]
pub struct PermissionStatus {
    /// "granted" | "denied" | "unknown"
    pub mic: String,
    pub screen_recording: String,
    pub notifications: String,
}

#[tauri::command]
pub fn get_permission_status(app: tauri::AppHandle) -> PermissionStatus {
    let notifications = match app.notification().permission_state() {
        Ok(PermissionState::Granted) => "granted",
        Ok(PermissionState::Denied) => "denied",
        _ => "unknown",
    }
    .to_string();

    #[cfg(target_os = "macos")]
    {
        let screen_recording =
            if crate::meeting_detector::window_scan_macos::screen_recording_permission_granted() {
                "granted"
            } else {
                "denied"
            }
            .to_string();
        let mic = match PlatformAudioSource::mic_permission_status() {
            Some(3) => "granted",
            Some(1) | Some(2) => "denied",
            _ => "unknown",
        }
        .to_string();
        PermissionStatus {
            mic,
            screen_recording,
            notifications,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        PermissionStatus {
            mic: "granted".to_string(),
            screen_recording: "granted".to_string(),
            notifications,
        }
    }
}

// ── Planned session commands ─────────────────────────────────────────

#[tauri::command]
pub async fn create_planned_session(
    app: tauri::AppHandle,
    title: Option<String>,
    call_plan: Option<Vec<String>>,
    planned_duration_sec: Option<i64>,
    prospect_context: Option<String>,
    call_context: Option<String>,
    mode: Option<String>,
) -> Result<String, String> {
    let session_id = uuid::Uuid::new_v4().to_string();
    let created_at = chrono::Utc::now().to_rfc3339();
    let resolved_title: String = title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(200).collect())
        .unwrap_or_else(|| default_session_title(chrono::Local::now()));
    let plan = sanitize_call_plan(call_plan);
    let prospect_ctx: Option<String> = prospect_context
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let call_ctx: Option<String> = call_context
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    let sid = session_id.clone();
    let session_mode = mode.as_deref().unwrap_or("discovery").to_string();
    tokio::task::spawn_blocking(move || {
        db.create_planned_session(
            &sid,
            &created_at,
            &resolved_title,
            if plan.is_empty() {
                None
            } else {
                Some(plan.as_slice())
            },
            planned_duration_sec,
            prospect_ctx.as_deref(),
            call_ctx.as_deref(),
            &session_mode,
        )
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))?;

    Ok(session_id)
}

#[tauri::command]
pub async fn update_planned_session(
    app: tauri::AppHandle,
    id: String,
    title: String,
    call_plan: Option<Vec<String>>,
    planned_duration_sec: Option<i64>,
    prospect_context: Option<String>,
    call_context: Option<String>,
    mode: Option<String>,
) -> Result<(), String> {
    let resolved_title: String = {
        let t = title.trim();
        if t.is_empty() {
            return Err("title cannot be empty".to_string());
        }
        t.chars().take(200).collect()
    };
    let plan = sanitize_call_plan(call_plan);
    let prospect_ctx: Option<String> = prospect_context
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let call_ctx: Option<String> = call_context
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let session_mode = mode.as_deref().unwrap_or("discovery").to_string();
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || {
        db.update_planned_session(
            &id,
            &resolved_title,
            if plan.is_empty() {
                None
            } else {
                Some(plan.as_slice())
            },
            planned_duration_sec,
            prospect_ctx.as_deref(),
            call_ctx.as_deref(),
            &session_mode,
        )
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))
}

#[tauri::command]
pub async fn delete_planned_session(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.delete_session(&id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

#[tauri::command]
pub async fn list_planned_sessions(
    app: tauri::AppHandle,
) -> Result<Vec<store::PlannedSessionSummary>, String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.list_planned_sessions())
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

/// How long after a session ends the user may still reopen it as the SAME
/// session (one continuous timeline). Past this window a "resume" would stitch
/// two effectively unrelated conversations, so we require a fresh session
/// instead. Orphaned sessions (crash/quit mid-call) bypass the window — they
/// never legitimately ended.
const RESUME_WINDOW_SECS: i64 = 15 * 60;

/// Pure eligibility check for reopening a session. Separated from the command
/// so the matrix is unit-testable without a live app/DB.
///
/// - Orphan resume (`from_orphan`): only a session still marked `recording`
///   (never finalized — the process died mid-call) qualifies, and it bypasses
///   the age window entirely.
/// - Normal resume: the session must be `complete` and have ended within
///   `RESUME_WINDOW_SECS`.
fn resume_eligible(
    meta: &store::SessionEndMeta,
    now: chrono::DateTime<chrono::Utc>,
    from_orphan: bool,
) -> bool {
    // Practice sessions can never resume after a stop (orphaned or not):
    // this path re-enters `run_live_recording`, which has no counterpart
    // engine — the roleplay would come back voiceless, with the system-audio
    // leg and diarization active in violation of the practice invariants.
    // Restarting from the Practice screen is the supported loop; in-call
    // pause/resume (the session-map `paused` flag) is unaffected.
    if meta.is_practice {
        return false;
    }
    if from_orphan {
        // An orphan is a session that never cleanly ended — it's still sitting
        // in `recording` because the finalizer never ran. Only those qualify
        // for orphan resume; a genuinely-complete session goes through the
        // normal (windowed) path below even if `from_orphan` was passed.
        if meta.status == "recording" {
            return true;
        }
    }
    if meta.status != "complete" {
        return false;
    }
    match meta
        .ended_at
        .as_deref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
    {
        Some(end) => {
            now.signed_duration_since(end.with_timezone(&chrono::Utc))
                .num_seconds()
                <= RESUME_WINDOW_SECS
        }
        None => false,
    }
}

/// Map a persisted transcript row back into the in-memory `Utterance` the
/// coach buffer consumes. Persisted rows are always finalized.
fn utterance_from_row(row: &store::UtteranceRow) -> crate::transcribe::Utterance {
    let speaker = match row.speaker.as_str() {
        "founder" => SpeakerId::Founder,
        "prospect" => SpeakerId::Prospect,
        _ => SpeakerId::Unknown,
    };
    crate::transcribe::Utterance {
        speaker,
        text: row.text.clone(),
        t_start: row.t_start,
        t_end: row.t_end,
        is_final: true,
        remote_label: row.remote_label,
    }
}

/// Reopen a recently-ended (or orphaned) session and resume recording into it
/// as the SAME session: the row reverts to `recording`, the audio + coach loops
/// re-attach to that id, and new utterances append to the same transcript for
/// one continuous timeline. The earlier audit is naturally superseded — a later
/// stop writes a newer `audits` row and readers take the latest by created_at.
#[tauri::command]
pub async fn resume_live_session(
    app: tauri::AppHandle,
    session_id: String,
    from_orphan: bool,
) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);

    let meta_sid = session_id.clone();
    let db_meta = Arc::clone(&db);
    let meta = tokio::task::spawn_blocking(move || db_meta.session_end_meta(&meta_sid))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "session not found".to_string())?;

    if !resume_eligible(&meta, chrono::Utc::now(), from_orphan) {
        return Err("session not resumable".into());
    }

    // Load prior transcript + persisted plan/duration so resume reuses the same
    // agenda and pacing the founder set for the original call.
    let data_sid = session_id.clone();
    let db_data = Arc::clone(&db);
    let data = tokio::task::spawn_blocking(move || db_data.get_session_with_data(&data_sid))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| e.to_string())?;

    let reopen_sid = session_id.clone();
    let db_reopen = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db_reopen.reopen_session(&reopen_sid))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| e.to_string())?;

    // Reload the accumulated Sales/Fundraising call state from the prior
    // segment so the resumed session's state panel is comprehensive across
    // both segments instead of resetting to empty. A missing or unparseable
    // blob (including Discovery mode, which never writes one) falls back to
    // `None` here and to a fresh `Default` state in `run_live_recording` —
    // never fails the resume.
    let state_sid = session_id.clone();
    let db_state = Arc::clone(&db);
    let state_json = tokio::task::spawn_blocking(move || db_state.get_session_state_json(&state_sid))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| e.to_string())?;
    let prior_state = crate::coach::state::parse_prior_state(&meta.mode, state_json.as_deref());

    let prior_started_at = chrono::DateTime::parse_from_rfc3339(&meta.started_at)
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(|_| chrono::Utc::now());
    let prior_utterances: Vec<crate::transcribe::Utterance> =
        data.utterances.iter().map(utterance_from_row).collect();
    let carried_utterances = prior_utterances.len();
    let ctx = ResumeContext {
        prior_started_at,
        prior_utterances,
        prior_state,
    };

    if let Some(t) = telemetry_client(&app) {
        // `ended_at` is absent for orphan resumes (the session never got a
        // clean `finish_session` call), so the gap is unknown — report 0
        // rather than a bogus large number.
        let elapsed_since_end_sec = meta
            .ended_at
            .as_deref()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|end| {
                chrono::Utc::now()
                    .signed_duration_since(end.with_timezone(&chrono::Utc))
                    .num_seconds()
                    .max(0) as u32
            })
            .unwrap_or(0);
        t.emit(telemetry::Event::SessionResumed(tel::SessionResumedAttrs {
            source: if from_orphan {
                tel::ResumeSource::Orphan
            } else {
                tel::ResumeSource::Report
            },
            elapsed_since_end_sec,
            prior_duration_sec: meta.duration_sec.max(0) as u32,
            carried_utterances: carried_utterances as u32,
        }));
    }

    // `now` is only used by `run_live_recording` as the fallback for
    // `effective_started_at` when `resume` is `None` — on this Some(ctx) path
    // it recomputes `effective_started_at` from `ctx.prior_started_at` and
    // ignores `now` entirely, so `ctx.prior_started_at` is the single source
    // of truth for the session's anchor time, not this argument.
    run_live_recording(
        &app,
        session_id,
        data.call_plan,
        data.planned_duration_sec,
        chrono::Utc::now(),
        &meta.mode,
        Some(ctx),
    )
    .await?;
    Ok(())
}

// ── Orphan recovery ──────────────────────────────────────────────────
//
// The live SessionMap only lives in memory, so it's always empty right
// after launch. Any `sessions` row still `status = 'recording'` at that
// point never got a clean `finish_session` call — the app was killed
// mid-call. We surface those rows once at startup so the user can either
// resume into them (via `resume_live_session(id, from_orphan=true)`) or
// close them out.

#[derive(serde::Serialize)]
pub struct OrphanSession {
    pub session_id: String,
    pub title: String,
    pub started_at: String,
    /// Practice orphans get close-out only — `resume_eligible` refuses
    /// them, so the UI must not offer a Resume that can only error.
    pub is_practice: bool,
}

/// Rows the DB thinks are still recording, minus any id the in-memory
/// session map actually has live. On a fresh launch the map is empty, so
/// this is effectively every `recording` row — but filtering against the
/// map (rather than assuming that) keeps this safe to call at any point
/// in the app's lifetime, not just at startup.
#[tauri::command]
pub async fn list_orphan_sessions(app: tauri::AppHandle) -> Result<Vec<OrphanSession>, String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    let rows = tokio::task::spawn_blocking(move || db.list_recording_sessions())
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| e.to_string())?;

    let session_map = get_session_map(&app);
    let map = session_map.lock().await;

    Ok(rows
        .into_iter()
        .filter(|row| !map.contains_key(&row.id))
        .map(|row| OrphanSession {
            session_id: row.id,
            title: row.title,
            started_at: row.started_at,
            is_practice: row.is_practice,
        })
        .collect())
}

/// Finalize an orphaned session the user chose not to resume. Computes
/// duration from the row's own `started_at` (there's no live `ActiveSession`
/// to read a start time from) and writes `end_reason = "orphan"`. On any
/// failure the row is deliberately left `recording` — better to re-offer it
/// next launch than to silently drop a session that never got closed out.
#[tauri::command]
pub async fn close_orphan_session(app: tauri::AppHandle, session_id: String) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);

    let meta_sid = session_id.clone();
    let db_meta = Arc::clone(&db);
    let meta = tokio::task::spawn_blocking(move || db_meta.session_end_meta(&meta_sid))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "session not found".to_string())?;

    let started = chrono::DateTime::parse_from_rfc3339(&meta.started_at)
        .map(|d| d.with_timezone(&chrono::Utc))
        .map_err(|e| format!("invalid started_at: {e}"))?;
    let duration_sec = chrono::Utc::now()
        .signed_duration_since(started)
        .num_seconds()
        .max(0);
    let ended = chrono::Utc::now().to_rfc3339();

    let finish_sid = session_id.clone();
    tokio::task::spawn_blocking(move || db.finish_session(&finish_sid, &ended, duration_sec, "orphan"))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| e.to_string())?;

    tracing::info!(session_id, duration_sec, "orphan session closed");
    Ok(())
}

/// Transition a planned session to active recording. Updates the session's
/// status and started_at in the DB, then spins up the same audio + coaching
/// pipeline as start_live_session using the existing session ID.
///
/// The optional context args mirror `start_live_session`'s. They exist
/// because a plan can now be started from the mode picker on any surface —
/// a calendar event, the meeting-detected toast, Home — and whatever that
/// surface knows (the event's saved notes, its attendees) should join the
/// Plan page's own context rather than be dropped. `company_domain` is no
/// longer read (see the param below); the counterpart key comes from saved
/// event prep, falling back to the derived attendees. This is the only way
/// a plan-started call gets a `counterpart_domain`, since the Plan page has
/// no company field: without one, cross-call memory never keys and prior
/// calls with the same company go unseen.
#[tauri::command]
pub async fn start_recording_from_plan(
    app: tauri::AppHandle,
    session_id: String,
    call_context: Option<String>,
    // No longer read: the key now comes from saved event prep or the
    // calendar-derived attendees, resolved in `attach_precall_context`. The
    // param stays only because removing it would change the command's wire
    // signature for no behavioral gain; no frontend caller sets it (the
    // picker's manual entry field was removed in this same branch).
    _company_domain: Option<String>,
    attendee_emails: Option<Vec<String>>,
    calendar_event_id: Option<String>,
) -> Result<String, String> {
    let now = chrono::Utc::now();
    let started_str = now.to_rfc3339();

    let db = app.state::<Arc<Store>>();
    let db_ref = Arc::clone(&db);
    let sid_for_db = session_id.clone();
    let (plan, planned_duration_sec, _prospect_ctx) = tokio::task::spawn_blocking(move || {
        db_ref.transition_planned_to_recording(&sid_for_db, &started_str)
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))?;

    // Merged onto the row BEFORE `run_live_recording` reads it, so the
    // summarizer sees the plan's notes and these together in one pass.
    attach_precall_context(
        &app,
        &db,
        &session_id,
        PrecallInputs {
            call_context,
            attendee_emails,
            calendar_event_id,
        },
    )
    .await?;

    let db_mode = Arc::clone(&db);
    let sid_mode = session_id.clone();
    let session_mode = tokio::task::spawn_blocking(move || db_mode.get_session_mode(&sid_mode))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?;

    // `run_live_recording`'s session_started is shared by every start path,
    // so a plan-started call is otherwise indistinguishable from a fresh one.
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::PlanCallStarted {});
    }

    run_live_recording(
        &app,
        session_id.clone(),
        plan,
        planned_duration_sec,
        now,
        &session_mode,
        None,
    )
    .await?;
    Ok(session_id)
}

// ── Live agenda editing ──────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AgendaQuestionDto {
    pub text: String,
    pub covered: bool,
}

/// Replace the live agenda for a session. Works on any session status —
/// edits arrive from the AgendaPanel during active recording. Non-blocking:
/// spawned as a detached task so the transcription stream is never delayed.
#[tauri::command]
pub async fn update_session_agenda(
    app: tauri::AppHandle,
    session_id: String,
    questions: Vec<AgendaQuestionDto>,
) -> Result<(), String> {
    let texts: Vec<String> = questions
        .iter()
        .map(|q| q.text.trim().to_string())
        .collect();
    let covered: Vec<bool> = questions.iter().map(|q| q.covered).collect();
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.update_session_agenda(&session_id, &texts, &covered))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

// ── Attachment commands ──────────────────────────────────────────────

fn infer_mime_type(filename: &str) -> String {
    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase());
    match ext.as_deref() {
        Some("pdf") => "application/pdf".to_string(),
        Some("txt") => "text/plain".to_string(),
        Some("png") => "image/png".to_string(),
        Some("jpg") | Some("jpeg") => "image/jpeg".to_string(),
        _ => "application/octet-stream".to_string(),
    }
}

#[tauri::command]
pub async fn attach_file_to_session(
    app: tauri::AppHandle,
    session_id: String,
    file_path: String,
) -> Result<store::AttachmentRow, String> {
    let source = std::path::Path::new(&file_path);
    let meta = std::fs::metadata(source).map_err(|e| format!("cannot read file: {e}"))?;
    if !meta.is_file() {
        return Err("path is not a file".to_string());
    }

    const MAX_BYTES: u64 = 30 * 1024 * 1024;
    if meta.len() > MAX_BYTES {
        return Err("file exceeds 30 MB limit".to_string());
    }

    let original_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid filename")?
        .to_string();
    let mime_type = infer_mime_type(&original_name);

    let db = app.state::<Arc<Store>>();
    let db1 = Arc::clone(&db);
    let sid = session_id.clone();
    let existing = tokio::task::spawn_blocking(move || db1.count_attachments_by_kind(&sid, "file"))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?;

    if existing >= 10 {
        return Err("maximum 10 files per session".to_string());
    }

    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app data dir unavailable: {e}"))?;
    let session_dir = data_dir.join("session_attachments").join(&session_id);
    std::fs::create_dir_all(&session_dir)
        .map_err(|e| format!("cannot create attachments dir: {e}"))?;

    let unique_name = format!("{}-{}", uuid::Uuid::new_v4(), original_name);
    let dest = session_dir.join(&unique_name);
    std::fs::copy(source, &dest).map_err(|e| format!("cannot copy file: {e}"))?;

    let relative_path = format!("{}/{}", session_id, unique_name);
    let now = chrono::Utc::now().to_rfc3339();
    let size_bytes = meta.len() as i64;

    let db2 = Arc::clone(&db);
    let sid2 = session_id.clone();
    let name2 = original_name.clone();
    let mime2 = mime_type.clone();
    let rel2 = relative_path.clone();
    let now2 = now.clone();
    let row_id = tokio::task::spawn_blocking(move || {
        db2.create_attachment(
            &sid2,
            "file",
            &name2,
            &mime2,
            size_bytes,
            Some(&rel2),
            None,
            &now2,
        )
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| {
        let _ = std::fs::remove_file(&dest);
        format!("db error: {e}")
    })?;

    Ok(store::AttachmentRow {
        summary: None,
        id: row_id,
        session_id,
        bucket: String::new(),
        kind: "file".to_string(),
        name: original_name,
        mime_type,
        size_bytes,
        data_path: Some(relative_path),
        url: None,
        created_at: now,
    })
}

#[tauri::command]
pub async fn attach_url_to_session(
    app: tauri::AppHandle,
    session_id: String,
    url: String,
) -> Result<store::AttachmentRow, String> {
    let trimmed = url.trim().to_string();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return Err("URL must start with http:// or https://".to_string());
    }

    let db = app.state::<Arc<Store>>();
    let db1 = Arc::clone(&db);
    let sid = session_id.clone();
    let existing = tokio::task::spawn_blocking(move || db1.count_attachments_by_kind(&sid, "url"))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?;

    if existing >= 10 {
        return Err("maximum 10 URLs per session".to_string());
    }

    let now = chrono::Utc::now().to_rfc3339();
    let db2 = Arc::clone(&db);
    let sid2 = session_id.clone();
    let u2 = trimmed.clone();
    let now2 = now.clone();
    let row_id = tokio::task::spawn_blocking(move || {
        db2.create_attachment(&sid2, "url", &u2, "", 0, None, Some(&u2), &now2)
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))?;

    // Fetch + extract in the background. Deliberately detached rather than
    // awaited: attaching a URL happens on "Save & start recording", and a
    // 10-20s fetch there would sit between the founder clicking start and
    // the call recording. If it hasn't landed by the time the session
    // starts, `load_session_context` falls back to sending the bare URL —
    // exactly what every attachment did before this existed.
    {
        let app = app.clone();
        let db_ingest = Arc::clone(&db);
        let url_for_ingest = trimmed.clone();
        tokio::spawn(async move {
            let outcome = match ingest_url_with_purpose(&app, &url_for_ingest, "call_context").await
            {
                Ok(ingested) if ingested.insufficient_content => {
                    tracing::info!(
                        url = %url_for_ingest,
                        "attachment ingest: page carried no usable content, leaving summary unset"
                    );
                    tel::UrlIngestOutcome::NoContent
                }
                Ok(ingested) if ingested.summary.trim().is_empty() => {
                    tracing::info!(url = %url_for_ingest, "attachment ingest: empty summary, leaving unset");
                    tel::UrlIngestOutcome::NoContent
                }
                Ok(ingested) => {
                    let summary = ingested.summary;
                    if let Err(e) = tokio::task::spawn_blocking(move || {
                        db_ingest.set_attachment_summary(row_id, &summary)
                    })
                    .await
                    {
                        tracing::warn!(row_id, "attachment ingest: persist failed: {e:?}");
                    }
                    tel::UrlIngestOutcome::Extracted
                }
                Err(e) => {
                    tracing::warn!(url = %url_for_ingest, "attachment ingest failed: {e}");
                    tel::UrlIngestOutcome::Failed
                }
            };
            if let Some(t) = telemetry_client(&app) {
                t.emit(telemetry::Event::ContextUrlAttached { outcome });
            }
        });
    }

    Ok(store::AttachmentRow {
        id: row_id,
        session_id,
        bucket: String::new(),
        kind: "url".to_string(),
        name: trimmed.clone(),
        mime_type: String::new(),
        size_bytes: 0,
        data_path: None,
        url: Some(trimmed),
        created_at: now,
        // Ingestion is still in flight; the row is re-read from the DB
        // wherever the summary actually matters.
        summary: None,
    })
}

#[tauri::command]
pub async fn remove_attachment(app: tauri::AppHandle, attachment_id: i64) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();

    let db1 = Arc::clone(&db);
    let row = tokio::task::spawn_blocking(move || db1.get_attachment(attachment_id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?;

    let db2 = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db2.delete_attachment(attachment_id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?;

    if row.kind == "file" {
        if let Some(rel) = row.data_path {
            if let Ok(data_dir) = app.path().app_data_dir() {
                let full = data_dir.join("session_attachments").join(&rel);
                let _ = std::fs::remove_file(&full);
                // Try to clean up session dir if empty
                if let Some(parent) = full.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
            }
        }
    }

    Ok(())
}

#[tauri::command]
pub async fn list_attachments(
    app: tauri::AppHandle,
    session_id: String,
) -> Result<Vec<store::AttachmentRow>, String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.list_attachments(&session_id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

// ── Session query commands ───────────────────────────────────────────

#[tauri::command]
pub async fn list_sessions(app: tauri::AppHandle) -> Result<Vec<store::SessionSummary>, String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.list_sessions())
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

#[tauri::command]
pub async fn get_session(
    app: tauri::AppHandle,
    id: String,
) -> Result<store::SessionDetail, String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.get_session_with_data(&id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

/// "Ask a question about this session" — user-driven, one-shot. Reads the
/// full finalized transcript from SQLite, dispatches to whichever provider
/// the UI selected, persists the Q&A, and returns the stored row so the
/// UI can append it to the panel's scrollback.
///
/// TODO: add per-session rate limiting (e.g. 30 asks / hour) once real
/// users land — UI bugs or over-eager founders could otherwise burn
/// through an API budget fast. For now we trust the UI and the
/// underlying provider to throttle.
/// Parse the UI-origin string sent by the frontend. Unknown/absent values
/// fall back to `full` (the main-window live ask).
fn parse_ask_origin(s: &str) -> tel::AskOrigin {
    match s {
        "pill" => tel::AskOrigin::Pill,
        "review" => tel::AskOrigin::Review,
        _ => tel::AskOrigin::Full,
    }
}

/// Emit the paired telemetry for one ad-hoc ask: the product-level
/// `AskAsked` (which surface, did it answer) plus the COGS-level
/// `ModelCallCompleted{surface: ask}`, and a `ProviderError` when the call
/// itself failed. Content-free — counts, enums, and token totals only.
fn emit_ask_telemetry(
    app: &tauri::AppHandle,
    origin: tel::AskOrigin,
    success: bool,
    model: &str,
    usage: tel::ModelUsage,
    latency_ms: u32,
    error_code: Option<String>,
) {
    let Some(t) = telemetry_client(app) else {
        return;
    };
    t.emit(telemetry::Event::AskAsked(tel::AskAskedAttrs {
        origin,
        success,
    }));
    if let Some(code) = error_code {
        t.emit(telemetry::Event::ProviderError(tel::ProviderErrorAttrs {
            surface: tel::ProviderSurface::Ask,
            code,
        }));
    }
    t.emit(telemetry::Event::ModelCallCompleted(
        tel::ModelCallCompletedAttrs {
            surface: tel::ProviderSurface::Ask,
            model: model.to_string(),
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            cached_tokens: usage.cached_tokens,
            latency_ms,
            success,
        },
    ));
}

#[tauri::command]
pub async fn ask_session(
    app: tauri::AppHandle,
    session_id: String,
    question: String,
    origin: String,
) -> Result<store::SessionAskRow, String> {
    let trimmed_q = question.trim().to_string();
    if trimmed_q.is_empty() {
        return Err("question cannot be empty".to_string());
    }

    let install_id_str = install_id(&app);

    // Provider + model are owned by the backend's `ask` surface
    // assignment. Admin can change them at /admin/models-ui without a
    // desktop release. The cache falls back to default_surface_models
    // (anthropic / claude-haiku-4-5) if the backend is unreachable.
    let snapshot = surface_models(&app).await;
    let assignment = backend::assignment_for(&snapshot, "ask");
    let provider = assignment.provider;
    let model = assignment.model;

    let db = app.state::<Arc<Store>>();
    let db_for_load = Arc::clone(&db);
    let sid_for_load = session_id.clone();
    let utterances =
        tokio::task::spawn_blocking(move || db_for_load.list_utterances(&sid_for_load))
            .await
            .map_err(|e| format!("spawn_blocking panicked: {e}"))?
            .map_err(|e| format!("db error: {e}"))?;

    if utterances.is_empty() {
        return Err("session has no transcript yet".to_string());
    }

    let db_for_mode = Arc::clone(&db);
    let sid_for_mode = session_id.clone();
    let mode = tokio::task::spawn_blocking(move || db_for_mode.get_session_mode(&sid_for_mode))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?;
    let parsed_mode = crate::coach::SessionMode::from_wire(&mode);
    let (user_label, counterpart_label) = resolve_seat_labels(&app, &parsed_mode);

    // Rebuild the standing context the live coach carried. All three are
    // already persisted, so this is row reads — no second summarization
    // pass, and it works retroactively on sessions recorded before Ask had
    // context at all. Settings honours the same use_call_context toggle the
    // coach does, so turning context off turns it off everywhere.
    let ask_context = {
        let settings = load_settings_sync(&app);
        let founder = crate::coach::founder_prompt_context(&settings.founder);
        let use_call_context = settings.coach.use_call_context_for_coaching;
        let db_ctx = Arc::clone(&db);
        let sid = session_id.clone();
        tokio::task::spawn_blocking(move || {
            let session = if use_call_context {
                db_ctx.get_live_context_summary(&sid).ok().flatten()
            } else {
                None
            };
            let cross_call = db_ctx
                .session_counterpart_domain(&sid)
                .ok()
                .flatten()
                .and_then(|domain| {
                    let rows = db_ctx
                        .recent_company_calls(
                            &domain,
                            Some(&sid),
                            crate::coach::crosscall::MAX_PRIOR_CALLS,
                        )
                        .ok()?;
                    let summaries: Vec<_> = rows
                        .iter()
                        .map(crate::coach::crosscall::extract_prior_call_summary)
                        .collect();
                    crate::coach::crosscall::build_cross_call_context(&summaries)
                });
            // Agenda + coverage: what makes "what haven't I covered yet?"
            // answerable. Zipped defensively — a legacy row can carry a
            // plan with no covered flags.
            let agenda = db_ctx
                .get_call_plan(&sid)
                .map(|(plan, covered)| {
                    plan.into_iter()
                        .enumerate()
                        .map(|(i, text)| crate::coach::ask::AgendaItem {
                            text,
                            covered: covered.get(i).copied().unwrap_or(false),
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            crate::coach::ask::AskContext {
                founder,
                session,
                cross_call,
                agenda,
            }
        })
        .await
        .unwrap_or_default()
    };

    let origin_enum = parse_ask_origin(&origin);
    let call_started = std::time::Instant::now();
    let result = crate::coach::ask::answer_question(
        &provider,
        &model,
        &install_id_str,
        &utterances,
        &trimmed_q,
        &user_label,
        &counterpart_label,
        &ask_context,
    )
    .await;
    let latency_ms = call_started.elapsed().as_millis().min(u32::MAX as u128) as u32;

    let (answer, usage) = match result {
        Ok((answer, usage)) if !answer.trim().is_empty() => (answer, usage),
        Ok((_, usage)) => {
            // The call succeeded but the model returned nothing — tokens were
            // still spent, so report them with success=false. No ProviderError:
            // the provider didn't fail, the completion was just empty.
            emit_ask_telemetry(&app, origin_enum, false, &model, usage, latency_ms, None);
            return Err("model returned an empty answer".to_string());
        }
        Err(e) => {
            let reason = e.to_string();
            emit_ask_telemetry(
                &app,
                origin_enum,
                false,
                &model,
                tel::ModelUsage::default(),
                latency_ms,
                Some(classify_error(&reason)),
            );
            return Err(format!("ask failed: {reason}"));
        }
    };

    emit_ask_telemetry(&app, origin_enum, true, &model, usage, latency_ms, None);

    let created_at = chrono::Utc::now().to_rfc3339();
    let db_for_insert = Arc::clone(&db);
    let sid_for_insert = session_id.clone();
    let q_for_insert = trimmed_q.clone();
    let a_for_insert = answer.clone();
    let provider_for_insert = provider.clone();
    let model_for_insert = model.clone();
    let created_at_for_db = created_at.clone();

    let new_id = tokio::task::spawn_blocking(move || {
        db_for_insert.insert_session_ask(
            &sid_for_insert,
            &q_for_insert,
            &a_for_insert,
            &provider_for_insert,
            &model_for_insert,
            &created_at_for_db,
        )
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))?;

    let row = store::SessionAskRow {
        id: new_id,
        question: trimmed_q,
        answer,
        provider,
        model,
        created_at,
    };

    // Broadcast so every window's ask list stays in sync during a live call —
    // an ask fired from the pill overlay shows up in the main window's list
    // and vice versa. Listeners dedupe by id (the asking window also appends
    // locally for instant feedback).
    let _ = app.emit("coach:ask", row.clone());

    Ok(row)
}

#[tauri::command]
pub async fn dismiss_guidance_card(app: tauri::AppHandle, card_id: i64) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.dismiss_guidance_card(card_id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

/// Invoked from BOTH the main window and the pill overlay (the shared
/// `default` capability lists both windows — keep it that way or the
/// pill's dismiss silently 403s, the beta.3 Ask-expand failure mode).
#[tauri::command]
pub async fn dismiss_nudge(app: tauri::AppHandle, nudge_id: i64) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.dismiss_nudge(nudge_id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

#[tauri::command]
pub async fn mark_nudge_expanded(app: tauri::AppHandle, nudge_id: i64) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.mark_nudge_expanded(nudge_id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

/// Review-surface "I'd have wanted this live" toggle on a suppressed
/// nudge or card. Preference data only for now (rows are queryable for
/// tuning; per-tap telemetry deliberately follows the dismiss/expand
/// convention of riding aggregates, not events).
#[tauri::command]
pub async fn set_wanted_live(
    app: tauri::AppHandle,
    kind: String,
    id: i64,
    wanted: bool,
) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.set_wanted_live(&kind, id, wanted))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

#[tauri::command]
pub async fn update_session_title(
    app: tauri::AppHandle,
    id: String,
    title: String,
) -> Result<(), String> {
    // Trim and cap to keep junk out of the DB; an empty title is rejected so
    // the UI never has to render a blank header.
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err("title cannot be empty".to_string());
    }
    const MAX_LEN: usize = 200;
    let normalized: String = trimmed.chars().take(MAX_LEN).collect();

    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.update_session_title(&id, &normalized))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

#[tauri::command]
pub async fn switch_session_mode(
    app: tauri::AppHandle,
    session_id: String,
    mode: String,
) -> Result<(), String> {
    let canonical = validate_mode(&app, &mode)?;
    let canonical_for_tel = canonical.clone();
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    // Practice sessions route their report by their asserted mode with
    // no classification safety net — a mode rewrite here would silently
    // regrade the roleplay against the wrong rubric. The persona/coach
    // pairing is fixed at start by construction.
    tokio::task::spawn_blocking(move || {
        if db.is_practice_session(&session_id).unwrap_or(false) {
            return Err(anyhow::anyhow!(
                "practice sessions keep the mode they were started with"
            ));
        }
        db.set_session_mode(&session_id, &canonical)
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("db error: {e}"))?;
    if let Some(t) = telemetry_client(&app) {
        let (mode_kind, custom_mode_id) =
            mode_telemetry(&crate::coach::SessionMode::from_wire(&canonical_for_tel));
        t.emit(telemetry::Event::SessionModeSwitched(
            tel::SessionModeSwitchedAttrs {
                mode_kind,
                custom_mode_id,
            },
        ));
    }
    Ok(())
}

/// Null the stored generated-coach rulebook after "Save this coach"
/// succeeds, so the affordance disappears on reload (the display label
/// stays — the session was still coached by that generated mode).
#[tauri::command]
pub async fn clear_session_auto_coach(
    app: tauri::AppHandle,
    session_id: String,
) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db.clear_session_auto_coach(&session_id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))
}

#[tauri::command]
pub async fn delete_session(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();

    // Collect file paths before deleting (cascade will remove the rows)
    let db1 = Arc::clone(&db);
    let id1 = id.clone();
    let paths = tokio::task::spawn_blocking(move || db1.list_attachment_paths(&id1))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?;

    let db2 = Arc::clone(&db);
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || db2.delete_session(&id2))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?;

    // Clean up files; best-effort (non-fatal on I/O errors)
    if !paths.is_empty() {
        if let Ok(data_dir) = app.path().app_data_dir() {
            let base = data_dir.join("session_attachments");
            for rel in &paths {
                let full = base.join(rel);
                let _ = std::fs::remove_file(&full);
            }
            // Remove the per-session directory if it's now empty
            let session_dir = base.join(&id);
            let _ = std::fs::remove_dir(&session_dir);
        }
    }

    Ok(())
}

// ── Existing stub commands ────────────────────────────────────────────

#[tauri::command]
pub async fn start_session(_params: StartSessionParams) -> Result<SessionDto, String> {
    todo!()
}

#[tauri::command]
pub async fn stop_session(_id: String) -> Result<SessionDto, String> {
    todo!()
}

/// Typed failure for the session-export pipeline. Tauri commands flatten
/// it to a string at the boundary, but keeping the shape lets callers
/// distinguish "no audit yet" from "audit exists but won't parse".
#[derive(Debug, thiserror::Error)]
enum ExportError {
    #[error("no audit generated yet for this session")]
    AuditMissing,
    #[error("stored report could not be parsed (mode: {mode}) — try regenerating it from the session review")]
    AuditParseFailed { mode: String },
    #[error("pdf render: {0}")]
    PdfRender(String),
    #[error("unknown export format: {0}")]
    UnknownFormat(String),
    #[error("db error: {0}")]
    Db(String),
    #[error("spawn_blocking panicked: {0}")]
    Task(String),
    #[error("write {path}: {err}")]
    FsWrite { path: String, err: String },
    #[error("utf-8 decode: {0}")]
    Utf8(String),
    #[error("PDF can't be copied as text — use Save instead")]
    NotCopyable,
}

impl ExportError {
    /// Short snake_case failure class for the `export_failed` telemetry
    /// event. Codes are ours, fixed, and content-free — never derived from
    /// the error message.
    fn code(&self) -> &'static str {
        match self {
            ExportError::AuditMissing => "audit_missing",
            ExportError::AuditParseFailed { .. } => "audit_parse_failed",
            ExportError::PdfRender(_) => "pdf_render",
            ExportError::Db(_) => "db",
            ExportError::FsWrite { .. } => "fs_write",
            ExportError::Utf8(_) => "utf8",
            ExportError::NotCopyable => "not_copyable",
            ExportError::UnknownFormat(_) | ExportError::Task(_) => "unknown",
        }
    }
}

/// A stored audit deserialized as the struct matching its recorded mode.
/// The JSON's own `mode` field is authoritative — not the session's mode —
/// because audit generation can legally fall back across modes (a custom
/// session whose mode was deleted regenerates a discovery audit).
enum ParsedAudit {
    Discovery(Box<MethodologyAudit>),
    Sales(Box<audit::sales::SalesAudit>),
    Fundraising(Box<audit::fundraising::FundraisingAudit>),
    Custom(Box<audit::custom::CustomAudit>),
    Flex(Box<audit::flex::FlexAudit>),
}

fn parse_stored_audit(json: &str) -> Result<ParsedAudit, ExportError> {
    // Discovery audits predate the mode field, so a missing key means
    // discovery rather than "unknown".
    let mode = serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|v| v.get("mode").and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| "discovery".to_string());
    // Local-log the serde detail (positional, content-free) — the user-facing
    // error and telemetry only carry the mode.
    let parse_failed = |e: serde_json::Error| {
        tracing::warn!(mode = %mode, error = %e, "stored audit failed to parse");
        ExportError::AuditParseFailed { mode: mode.clone() }
    };
    match mode.as_str() {
        "discovery" => serde_json::from_str(json)
            .map(|a| ParsedAudit::Discovery(Box::new(a)))
            .map_err(parse_failed),
        "sales" => serde_json::from_str(json)
            .map(|a| ParsedAudit::Sales(Box::new(a)))
            .map_err(parse_failed),
        "fundraising" => serde_json::from_str(json)
            .map(|a| ParsedAudit::Fundraising(Box::new(a)))
            .map_err(parse_failed),
        "custom" => serde_json::from_str(json)
            .map(|a| ParsedAudit::Custom(Box::new(a)))
            .map_err(parse_failed),
        "flex" => serde_json::from_str(json)
            .map(|a| ParsedAudit::Flex(Box::new(a)))
            .map_err(parse_failed),
        _ => {
            tracing::warn!(mode = %mode, "stored audit has unrecognized mode");
            Err(ExportError::AuditParseFailed { mode })
        }
    }
}

/// Render a session export in the given format, returning raw bytes.
/// All text formats are UTF-8 encoded; PDF is binary. Shared by the
/// file-save path (`export_session`) and the clipboard path
/// (`copy_session_export`).
///
/// Format IDs:
/// - `"transcript_md"` — markdown transcript, bold speaker + [mm:ss]
/// - `"transcript_txt"` — plain text, paste-friendly, no markdown
/// - `"transcript_coaching_md"` — transcript with nudges + guidance cards
///   interleaved at their t_anchor as blockquotes (review-view placement)
/// - `"audit_md"` — the session's post-call report as markdown
/// - `"audit_pdf"` — the same report rendered as PDF (Helvetica, Letter)
/// - `"both_md"` — report first, then transcript, separated by a rule
async fn render_session_export(
    app: &tauri::AppHandle,
    id: String,
    format: String,
) -> Result<Vec<u8>, ExportError> {
    let db = app.state::<Arc<Store>>();

    let db_for_load = Arc::clone(&db);
    let sid_for_load = id.clone();
    let mut session_data =
        tokio::task::spawn_blocking(move || db_for_load.get_session_with_data(&sid_for_load))
            .await
            .map_err(|e| ExportError::Task(e.to_string()))?
            .map_err(|e| ExportError::Db(e.to_string()))?;
    // Exports mirror the review view: fired coaching plus post-call
    // advice (rendered with an explicit tag + counted separately in the
    // header). Duplicate-class drops never render anywhere.
    session_data
        .nudges
        .retain(|n| matches!(n.suppressed.as_deref(), None | Some("cadence") | Some("phase") | Some("genre")));
    session_data
        .guidance
        .retain(|g| matches!(g.suppressed.as_deref(), None | Some("cadence") | Some("phase") | Some("genre")));

    let audit_json = {
        let db_for_audit = Arc::clone(&db);
        let sid = id.clone();
        tokio::task::spawn_blocking(move || db_for_audit.get_audit(&sid))
            .await
            .map_err(|e| ExportError::Task(e.to_string()))?
            .map_err(|e| ExportError::Db(e.to_string()))?
    };

    let parsed_mode = crate::coach::SessionMode::from_wire(&session_data.session.mode);
    let (user_label, counterpart_label) = resolve_seat_labels(app, &parsed_mode);
    render_export_content(
        &session_data,
        audit_json.as_deref(),
        &format,
        &user_label,
        &counterpart_label,
    )
}

/// Pure rendering core for `render_session_export` — everything after the
/// DB loads, so the mode dispatch and failure modes are unit-testable.
fn render_export_content(
    session: &store::SessionDetail,
    audit_json: Option<&str>,
    format: &str,
    user_label: &str,
    counterpart_label: &str,
) -> Result<Vec<u8>, ExportError> {
    let parse_audit = || -> Result<ParsedAudit, ExportError> {
        parse_stored_audit(audit_json.ok_or(ExportError::AuditMissing)?)
    };

    match format {
        "transcript_md" => {
            Ok(render_transcript_md(session, user_label, counterpart_label).into_bytes())
        }
        "transcript_txt" => {
            Ok(render_transcript_txt(session, user_label, counterpart_label).into_bytes())
        }
        "transcript_coaching_md" => Ok(render_transcript_coaching_md(
            session,
            user_label,
            counterpart_label,
        )
        .into_bytes()),
        "audit_md" => Ok(render_parsed_audit_md(&parse_audit()?).into_bytes()),
        "audit_pdf" => render_parsed_audit_pdf(&parse_audit()?)
            .map_err(|e| ExportError::PdfRender(e.to_string())),
        "both_md" => {
            let mut out = String::new();
            // No audit row at all → transcript-only is correct. But an audit
            // that EXISTS and won't parse must fail loudly: the user can see
            // a report on screen, so silently exporting transcript-only is
            // the bug this branch exists to prevent.
            if let Some(json) = audit_json {
                out.push_str(&render_parsed_audit_md(&parse_stored_audit(json)?));
                out.push_str("\n\n---\n\n");
            }
            out.push_str(&render_transcript_md(
                session,
                user_label,
                counterpart_label,
            ));
            Ok(out.into_bytes())
        }
        other => Err(ExportError::UnknownFormat(other.to_string())),
    }
}

fn render_parsed_audit_md(audit: &ParsedAudit) -> String {
    match audit {
        ParsedAudit::Discovery(a) => render_audit_md(a),
        ParsedAudit::Sales(a) => render_sales_audit_md(a),
        ParsedAudit::Fundraising(a) => render_fundraising_audit_md(a),
        ParsedAudit::Custom(a) => render_custom_audit_md(a),
        ParsedAudit::Flex(a) => render_flex_audit_md(a),
    }
}

fn render_parsed_audit_pdf(audit: &ParsedAudit) -> anyhow::Result<Vec<u8>> {
    let (title, blocks) = match audit {
        ParsedAudit::Discovery(a) => ("Nugget — Methodology Audit", discovery_pdf_blocks(a)),
        ParsedAudit::Sales(a) => ("Nugget — Sales Call Audit", sales_pdf_blocks(a)),
        ParsedAudit::Fundraising(a) => {
            ("Nugget — Fundraising Call Audit", fundraising_pdf_blocks(a))
        }
        ParsedAudit::Custom(a) => ("Nugget — Call Audit", custom_pdf_blocks(a)),
        ParsedAudit::Flex(a) => ("Nugget — Call Report", flex_pdf_blocks(a)),
    };
    render_pdf_doc(title, &blocks)
}

fn classify_confidence_label(c: crate::audit::classify::Confidence) -> &'static str {
    use crate::audit::classify::Confidence as C;
    match c {
        C::Low => "low",
        C::Medium => "medium",
        C::High => "high",
    }
}

/// One plain-text stat line — context for the reader, deliberately not a
/// scorecard (flex reports carry no grades by design).
fn flex_vitals_line(v: &audit::flex::FlexVitals) -> String {
    let mut line = format!(
        "You spoke {:.0}% of the time · asked {} question(s) · received {} question(s)",
        v.talk_ratio * 100.0,
        v.user_question_count,
        v.counterpart_question_count
    );
    if let Some(u) = v.unanswered_question_count {
        line.push_str(&format!(" · {u} went unanswered"));
    }
    line.push_str(&format!(
        " · {} min {} sec",
        v.duration_sec / 60,
        v.duration_sec % 60
    ));
    line
}

fn flex_classification_footer(a: &audit::flex::FlexAudit) -> String {
    format!(
        "Classified as {} · {} confidence{}",
        a.classification.call_type_label,
        classify_confidence_label(a.classification.confidence),
        if a.classification.overridden {
            " · frame chosen by you"
        } else {
            ""
        }
    )
}

fn render_flex_audit_md(a: &audit::flex::FlexAudit) -> String {
    use crate::audit::classify::FlexFrame;
    let mut out = String::new();
    match a.frame {
        FlexFrame::Typed => out.push_str(&format!(
            "# Call Report — {}\n\n",
            a.call_type_label.as_deref().unwrap_or("Call")
        )),
        FlexFrame::Structural => out.push_str("# Call Report\n\n"),
        FlexFrame::NotACall => out.push_str("# Call Report — not a real call\n\n"),
    }
    out.push_str(&format!("## {}\n\n", a.headline));
    out.push_str(&a.summary);
    out.push_str("\n\n");
    out.push_str(&format!("_{}_\n\n", flex_vitals_line(&a.vitals)));

    if !a.observations.is_empty() {
        out.push_str("## Observations\n\n");
        for o in &a.observations {
            let tag = match o.kind.as_str() {
                "win" => "✓",
                "miss" => "✗",
                _ => "·",
            };
            out.push_str(&format!("**[{}] {} {}**\n\n", o.timestamp, tag, o.headline));
            if !o.quote.is_empty() {
                out.push_str(&format!("> {}\n\n", o.quote));
            }
            if !o.commentary.is_empty() {
                out.push_str(&format!("{}\n\n", o.commentary));
            }
        }
    }

    if !a.open_loops.is_empty() {
        out.push_str("## Open loops\n\n");
        for l in &a.open_loops {
            out.push_str(&format!(
                "- [{}] {}\n",
                if l.resolved { "x" } else { " " },
                l.text
            ));
        }
        out.push('\n');
    }

    if let Some(n) = a.next_steps_assessment.as_deref().filter(|s| !s.is_empty()) {
        out.push_str("## Next steps\n\n");
        out.push_str(n);
        out.push_str("\n\n");
    }

    push_bullet_list_md(&mut out, "Do next time", &a.recommended_next_steps);

    out.push_str(&format!("---\n\n_{}_\n", flex_classification_footer(a)));
    out
}

fn flex_pdf_blocks(a: &audit::flex::FlexAudit) -> Vec<PdfBlock> {
    use crate::audit::classify::FlexFrame;
    use PdfBlock::*;
    let mut b: Vec<PdfBlock> = Vec::new();

    b.push(Headline(a.headline.clone()));
    b.push(Gap(3.0));
    match a.frame {
        FlexFrame::Typed => {
            if let Some(label) = a.call_type_label.as_deref() {
                b.push(Line(format!("Frame: {label}")));
            }
        }
        FlexFrame::Structural => b.push(Line("Frame: structural call report".into())),
        FlexFrame::NotACall => b.push(BodyBold("This doesn't look like a real call.".into())),
    }
    b.push(Gap(5.0));

    for bullet in a.summary.lines().filter(|l| !l.trim().is_empty()) {
        b.push(Body(bullet.trim_start_matches("- ").to_string()));
        b.push(Gap(2.0));
    }
    b.push(Gap(3.0));
    b.push(Line(flex_vitals_line(&a.vitals)));
    b.push(Gap(7.0));

    if !a.observations.is_empty() {
        b.push(Section("OBSERVATIONS".into()));
        b.push(Gap(2.0));
        for o in &a.observations {
            b.push(BodyBold(format!("[{}] {}", o.timestamp, o.headline)));
            if !o.quote.is_empty() {
                b.push(Gap(1.0));
                b.push(Quote(format!("\"{}\"", o.quote)));
            }
            if !o.commentary.is_empty() {
                b.push(Gap(1.0));
                b.push(Note(o.commentary.clone()));
            }
            b.push(Gap(5.0));
        }
    }

    if !a.open_loops.is_empty() {
        b.push(Section("OPEN LOOPS".into()));
        b.push(Gap(2.0));
        for l in &a.open_loops {
            b.push(Body(format!(
                "{} {}",
                if l.resolved { "[resolved]" } else { "[open]" },
                l.text
            )));
            b.push(Gap(2.0));
        }
        b.push(Gap(5.0));
    }

    if let Some(n) = a.next_steps_assessment.as_deref().filter(|s| !s.is_empty()) {
        b.push(Section("NEXT STEPS".into()));
        b.push(Gap(2.0));
        b.push(Body(n.to_string()));
        b.push(Gap(5.0));
    }

    push_bullet_list_blocks(&mut b, "DO NEXT TIME", &a.recommended_next_steps);

    b.push(Gap(5.0));
    b.push(Note(flex_classification_footer(a)));
    b
}

/// Emit the success/failure telemetry for one export attempt. Success
/// keeps the long-standing `audit_exported` event; failure pairs it with
/// `export_failed` carrying only the format slug + a fixed error code.
fn emit_export_telemetry(app: &tauri::AppHandle, format: String, error: Option<&ExportError>) {
    let Some(t) = telemetry_client(app) else {
        return;
    };
    match error {
        None => t.emit(telemetry::Event::AuditExported(tel::AuditExportedAttrs {
            format,
        })),
        Some(e) => t.emit(telemetry::Event::ExportFailed(tel::ExportFailedAttrs {
            format,
            code: e.code().to_string(),
        })),
    }
}

/// Save the rendered export to `dest_path`. Frontend picks the path via
/// the dialog plugin's `save()`.
#[tauri::command]
pub async fn export_session(
    app: tauri::AppHandle,
    id: String,
    format: String,
    dest_path: String,
) -> Result<(), String> {
    let fmt = format.clone();
    let result = export_session_inner(&app, id, format, dest_path).await;
    emit_export_telemetry(&app, fmt, result.as_ref().err());
    result.map_err(|e| e.to_string())
}

async fn export_session_inner(
    app: &tauri::AppHandle,
    id: String,
    format: String,
    dest_path: String,
) -> Result<(), ExportError> {
    let bytes = render_session_export(app, id, format).await?;
    let path = std::path::PathBuf::from(&dest_path);
    tokio::task::spawn_blocking(move || std::fs::write(&path, bytes))
        .await
        .map_err(|e| ExportError::Task(e.to_string()))?
        .map_err(|e| ExportError::FsWrite {
            path: dest_path,
            err: e.to_string(),
        })?;
    Ok(())
}

/// Return the rendered export as a UTF-8 string for the clipboard path.
/// Rejects binary formats (PDF) — those are save-only.
#[tauri::command]
pub async fn copy_session_export(
    app: tauri::AppHandle,
    id: String,
    format: String,
) -> Result<String, String> {
    let fmt = format.clone();
    let result = copy_session_export_inner(&app, id, format).await;
    emit_export_telemetry(&app, fmt, result.as_ref().err());
    result.map_err(|e| e.to_string())
}

async fn copy_session_export_inner(
    app: &tauri::AppHandle,
    id: String,
    format: String,
) -> Result<String, ExportError> {
    if format == "audit_pdf" {
        return Err(ExportError::NotCopyable);
    }
    let bytes = render_session_export(app, id, format).await?;
    String::from_utf8(bytes).map_err(|e| ExportError::Utf8(e.to_string()))
}

fn render_transcript_md(
    session: &store::SessionDetail,
    user_label: &str,
    counterpart_label: &str,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", session.session.title));
    out.push_str(&format!(
        "- Started: {}\n- Length: {}\n- Utterances: {}\n\n",
        format_started_at(&session.session.started_at),
        format_call_length(session.session.duration_sec),
        session.utterances.len()
    ));
    out.push_str("## Transcript\n\n");
    let multi_remote =
        crate::transcribe::has_multiple_remotes(session.utterances.iter().map(|u| u.remote_label));
    for u in &session.utterances {
        if !u.is_final {
            continue;
        }
        let role = match u.speaker.as_str() {
            "founder" => user_label.to_string(),
            "prospect" => {
                crate::transcribe::counterpart_label(counterpart_label, u.remote_label, multi_remote)
            }
            _ => "UNKNOWN".to_string(),
        };
        out.push_str(&format!(
            "**[{}] {}:** {}\n\n",
            format_mmss(u.t_start),
            role,
            u.text.trim()
        ));
    }
    out
}

/// One coaching item (nudge or guidance card) for inline transcript
/// placement, unified so both kinds sort on one t_anchor timeline.
enum CoachingItem<'a> {
    Nudge(&'a store::NudgeRow),
    Card(&'a store::GuidanceCardRow),
}

impl CoachingItem<'_> {
    fn t_anchor(&self) -> f64 {
        match self {
            CoachingItem::Nudge(n) => n.t_anchor,
            CoachingItem::Card(c) => c.t_anchor,
        }
    }
}

/// Markdown transcript with the live coaching interleaved: each nudge and
/// guidance card renders as a one-line blockquote (anchor + emoji + text)
/// right after the utterance its t_anchor falls in — deliberately the same
/// minimal shape copying the review view gives you, per dogfood feedback;
/// no evidence quotes, severity metadata, or annotation scaffolding.
fn render_transcript_coaching_md(
    session: &store::SessionDetail,
    user_label: &str,
    counterpart_label: &str,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", session.session.title));
    // Post-call advice interleaves like the review view but must never be
    // counted or read as coaching that fired live.
    let fired_nudges = session.nudges.iter().filter(|n| n.suppressed.is_none()).count();
    let fired_cards = session.guidance.iter().filter(|g| g.suppressed.is_none()).count();
    let advice = (session.nudges.len() - fired_nudges) + (session.guidance.len() - fired_cards);
    out.push_str(&format!(
        "- Started: {}\n- Length: {}\n- Utterances: {}\n- Coaching: {} nudge{}, {} guidance card{}{}\n\n",
        format_started_at(&session.session.started_at),
        format_call_length(session.session.duration_sec),
        session.utterances.len(),
        fired_nudges,
        if fired_nudges == 1 { "" } else { "s" },
        fired_cards,
        if fired_cards == 1 { "" } else { "s" },
        if advice > 0 {
            format!(", {advice} post-call advice item{}", if advice == 1 { "" } else { "s" })
        } else {
            String::new()
        },
    ));
    out.push_str("## Transcript\n\n");

    let mut items: Vec<CoachingItem> = session
        .nudges
        .iter()
        .map(CoachingItem::Nudge)
        .chain(session.guidance.iter().map(CoachingItem::Card))
        .collect();
    items.sort_by(|a, b| a.t_anchor().total_cmp(&b.t_anchor()));
    let mut items = items.into_iter().peekable();

    let multi_remote =
        crate::transcribe::has_multiple_remotes(session.utterances.iter().map(|u| u.remote_label));
    let finals: Vec<_> = session.utterances.iter().filter(|u| u.is_final).collect();
    for (i, u) in finals.iter().enumerate() {
        let role = match u.speaker.as_str() {
            "founder" => user_label.to_string(),
            "prospect" => {
                crate::transcribe::counterpart_label(counterpart_label, u.remote_label, multi_remote)
            }
            _ => "UNKNOWN".to_string(),
        };
        out.push_str(&format!(
            "**[{}] {}:** {}\n\n",
            format_mmss(u.t_start),
            role,
            u.text.trim()
        ));
        // Emit every item anchored before the NEXT utterance starts (an
        // anchor mid-utterance lands after that utterance; the last
        // utterance drains the rest). Unanchored items (t_anchor 0) fall
        // out after the first utterance, matching the UI's nearest-line
        // anchoring rather than getting an orphan section.
        let next_start = finals.get(i + 1).map(|n| n.t_start).unwrap_or(f64::MAX);
        while items
            .peek()
            .is_some_and(|item| item.t_anchor() < next_start)
        {
            push_coaching_item_md(&mut out, &items.next().expect("peeked"));
        }
    }
    // No finals at all: still surface the coaching so it isn't silently lost.
    for item in items {
        push_coaching_item_md(&mut out, &item);
    }
    out
}

fn push_coaching_item_md(out: &mut String, item: &CoachingItem) {
    let (t_anchor, emoji, text, suppressed) = match item {
        CoachingItem::Nudge(n) => (n.t_anchor, &n.emoji, n.text.trim(), n.suppressed.is_some()),
        CoachingItem::Card(c) => (c.t_anchor, &c.emoji, c.text.trim(), c.suppressed.is_some()),
    };
    out.push_str(&format!(
        "> [{}]{} {} {}\n\n",
        format_mmss(t_anchor),
        if suppressed { " *(post-call advice)*" } else { "" },
        emoji,
        text
    ));
}

fn render_audit_md(audit: &MethodologyAudit) -> String {
    let mut out = String::new();
    out.push_str("# Methodology Audit\n\n");
    out.push_str(&format!("## {}\n\n", audit.headline));
    out.push_str(&audit.summary);
    out.push_str("\n\n");

    out.push_str("## Scorecard\n\n");
    let sc = &audit.scorecard;
    out.push_str(&format!(
        "- Specificity: {:.0}%\n",
        sc.specificity_score * 100.0
    ));
    out.push_str(&format!(
        "- Past evidence: {:.0}%\n",
        sc.past_evidence_score * 100.0
    ));
    out.push_str(&format!(
        "- Founder talk ratio: {:.0}%\n",
        sc.founder_talk_ratio * 100.0
    ));
    out.push_str(&format!(
        "- Leading questions: {:.0}%\n",
        sc.leading_question_rate * 100.0
    ));
    out.push_str(&format!(
        "- Hypothetical acceptance: {:.0}%\n\n",
        sc.hypothetical_acceptance_rate * 100.0
    ));

    push_highlights_md(&mut out, &audit.highlights);

    if !audit.missed_followups.is_empty() {
        out.push_str("## Missed follow-ups\n\n");
        for f in &audit.missed_followups {
            out.push_str(&format!("- **{}**\n  {}\n\n", f.prompt, f.rationale));
        }
    }

    push_bullet_list_md(&mut out, "Ask next time", &audit.recommended_next_questions);
    out
}

fn highlight_tag(kind: &str) -> &str {
    match kind {
        "win" => "GOOD",
        "miss" => "MISS",
        other => other,
    }
}

/// MEDDPICC element status → the same label the UI's `MeddicGrid` shows.
fn meddic_status_label(status: &str) -> &str {
    match status {
        "covered" => "Covered",
        "partial" => "Partial",
        "absent" => "Absent",
        "not_yet_appropriate" => "N/A",
        other => other,
    }
}

/// Custom-mode rule handling band → the same label the UI's `CustomReport`
/// badge shows.
fn rule_handling_label(handling: &str) -> &str {
    match handling {
        "well" => "Handled well",
        "mixed" => "Mixed",
        "poorly" => "Poorly",
        "not_applicable" => "Didn't come up",
        other => other,
    }
}

/// MEDDPICC elements in acronym order with the UI's display labels.
fn meddic_rows(
    c: &audit::sales::MeddicCoverage,
) -> [(&'static str, &audit::sales::MeddicElement); 8] {
    [
        ("Metrics", &c.metrics),
        ("Economic Buyer", &c.economic_buyer),
        ("Decision Criteria", &c.decision_criteria),
        ("Decision Process", &c.decision_process),
        ("Paper Process", &c.paper_process),
        ("Identify Pain", &c.identify_pain),
        ("Champion", &c.champion),
        ("Competition", &c.competition),
    ]
}

fn push_highlights_md(out: &mut String, highlights: &[audit::AuditHighlight]) {
    if highlights.is_empty() {
        return;
    }
    out.push_str("## Highlights\n\n");
    for h in highlights {
        out.push_str(&format!(
            "### {}: {}\n\n",
            highlight_tag(&h.kind),
            h.headline
        ));
        out.push_str(&format!("> {}\n\n", h.quote));
        out.push_str(&format!("{}\n\n", h.commentary));
    }
}

fn push_bullet_list_md(out: &mut String, heading: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    out.push_str(&format!("## {heading}\n\n"));
    for item in items {
        out.push_str(&format!("- {item}\n"));
    }
    out.push('\n');
}

fn push_plan_coverage_md(out: &mut String, entries: Option<&Vec<audit::PlanCoverageEntry>>) {
    let Some(entries) = entries.filter(|e| !e.is_empty()) else {
        return;
    };
    out.push_str("## Plan coverage\n\n");
    for e in entries {
        out.push_str(&format!("- [{}] {}", e.covered, e.question));
        if !e.note.is_empty() {
            out.push_str(&format!(" — {}", e.note));
        }
        out.push('\n');
        if let Some(better) = e.better_version.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!("  - Better: {better}\n"));
        }
    }
    out.push('\n');
}

fn render_sales_audit_md(audit: &audit::sales::SalesAudit) -> String {
    let mut out = String::new();
    out.push_str("# Sales Call Audit\n\n");
    out.push_str(&format!("## {}\n\n", audit.headline));
    out.push_str(&audit.summary);
    out.push_str("\n\n");

    out.push_str("## Call quality\n\n");
    let sc = &audit.call_quality_scorecard;
    out.push_str(&format!(
        "- Founder talk ratio: {:.0}%\n",
        sc.founder_talk_ratio * 100.0
    ));
    out.push_str(&format!(
        "- Question-to-statement ratio: {:.2}\n",
        sc.question_to_statement_ratio
    ));
    out.push_str(&format!(
        "- Preliminaries: {:.0}%\n",
        sc.preliminaries_share * 100.0
    ));
    out.push_str(&format!(
        "- Leading questions: {:.0}%\n\n",
        sc.leading_question_rate * 100.0
    ));

    out.push_str("## SPIN question flow\n\n");
    let f = &audit.spin_flow;
    out.push_str(&format!("- Situation: {}\n", f.situation_question_count));
    out.push_str(&format!("- Problem: {}\n", f.problem_question_count));
    out.push_str(&format!(
        "- Implication: {}\n",
        f.implication_question_count
    ));
    out.push_str(&format!(
        "- Need-payoff: {}\n",
        f.need_payoff_question_count
    ));
    if f.skipped_implication_instances > 0 {
        out.push_str(&format!(
            "- Skipped implications: {}\n",
            f.skipped_implication_instances
        ));
    }
    out.push('\n');
    if !f.comment.is_empty() {
        out.push_str(&format!("{}\n\n", f.comment));
    }

    out.push_str("## MEDDPICC coverage\n\n");
    for (label, el) in meddic_rows(&audit.meddic_coverage) {
        out.push_str(&format!(
            "- **{}** — {}",
            label,
            meddic_status_label(&el.status)
        ));
        if !el.evidence.is_empty() {
            out.push_str(&format!(". {}", el.evidence));
        }
        if let Some(gap) = el.gap.as_deref().filter(|g| !g.is_empty()) {
            out.push_str(&format!(" Gap: {gap}"));
        }
        out.push('\n');
    }
    out.push('\n');

    out.push_str("## Commitment & next step\n\n");
    let c = &audit.commitment_secured;
    out.push_str(&format!(
        "- Commitment level: {}/3 — {}\n",
        c.level, c.level_label
    ));
    for (label, val) in [
        ("Time", &c.time),
        ("Reputation", &c.reputation),
        ("Money", &c.money),
    ] {
        if let Some(v) = val {
            out.push_str(&format!("- {label}: {v}\n"));
        }
    }
    let n = &audit.next_step_captured;
    if n.captured {
        out.push_str("- Next step: captured\n");
        for (label, val) in [("What", &n.what), ("When", &n.when), ("Who", &n.who)] {
            if let Some(v) = val {
                out.push_str(&format!("  - {label}: {v}\n"));
            }
        }
    } else {
        out.push_str("- Next step: not captured\n");
    }
    out.push('\n');

    push_highlights_md(&mut out, &audit.highlights);
    push_plan_coverage_md(&mut out, audit.plan_coverage.as_ref());
    push_bullet_list_md(&mut out, "Ask next time", &audit.recommended_next_questions);
    out
}

fn render_fundraising_audit_md(audit: &audit::fundraising::FundraisingAudit) -> String {
    let mut out = String::new();
    out.push_str("# Fundraising Call Audit\n\n");
    out.push_str(&format!("## {}\n\n", audit.headline));

    out.push_str("## How the investor responded\n\n");
    let ir = &audit.investor_response;
    if let Some(caveat) = ir.attribution_caveat.as_deref().filter(|c| !c.is_empty()) {
        out.push_str(&format!("_{caveat}_\n\n"));
    }
    out.push_str(&format!("{}\n\n", ir.engagement_trajectory));
    if !ir.specific_questions_asked.is_empty() {
        out.push_str("Questions they asked:\n\n");
        for q in &ir.specific_questions_asked {
            out.push_str(&format!("- {q}\n"));
        }
        out.push('\n');
    }
    if !ir.concerns_raised.is_empty() {
        out.push_str("Concerns raised:\n\n");
        for c in &ir.concerns_raised {
            out.push_str(&format!("- {c}\n"));
        }
        out.push('\n');
    }
    out.push_str(&format!("Disposition read: {}\n\n", ir.disposition_read));

    if !audit.behavioral_observations.is_empty() {
        out.push_str("## Behavioral observations\n\n");
        for o in &audit.behavioral_observations {
            out.push_str(&format!("**[{}]** {}\n\n", o.timestamp, o.observation));
            if !o.quote.is_empty() {
                out.push_str(&format!("> {}\n\n", o.quote));
            }
            if let Some(rec) = o.recommendation.as_deref().filter(|r| !r.is_empty()) {
                out.push_str(&format!("{rec}\n\n"));
            }
        }
    }

    if !audit.unvoiced_concerns.is_empty() {
        out.push_str("## Concerns they likely have but didn't voice\n\n");
        for (i, uc) in audit.unvoiced_concerns.iter().enumerate() {
            out.push_str(&format!(
                "{}. **{}** — {}\n",
                i + 1,
                uc.concern,
                uc.reasoning
            ));
        }
        out.push('\n');
    }

    push_highlights_md(&mut out, &audit.highlights);
    push_bullet_list_md(
        &mut out,
        "Recommended follow-up actions",
        &audit.recommended_followup_actions,
    );
    push_bullet_list_md(
        &mut out,
        "What to do differently",
        &audit.what_to_do_differently,
    );
    push_plan_coverage_md(&mut out, audit.plan_coverage.as_ref());
    push_bullet_list_md(&mut out, "Ask next time", &audit.recommended_next_questions);
    out
}

fn render_custom_audit_md(audit: &audit::custom::CustomAudit) -> String {
    let mut out = String::new();
    if audit.mode_label.is_empty() {
        out.push_str("# Call Audit\n\n");
    } else {
        out.push_str(&format!("# Call Audit — {}\n\n", audit.mode_label));
    }
    out.push_str(&format!("## {}\n\n", audit.headline));
    out.push_str(&audit.summary);
    out.push_str("\n\n");

    out.push_str("## Vitals\n\n");
    out.push_str(&format!(
        "- Founder talk ratio: {:.0}%\n",
        audit.vitals.founder_talk_ratio * 100.0
    ));
    out.push_str(&format!(
        "- Questions asked: {}\n\n",
        audit.vitals.question_count
    ));

    if !audit.rule_assessments.is_empty() {
        out.push_str("## How you held to your rules\n\n");
        for r in &audit.rule_assessments {
            out.push_str(&format!(
                "### {} — {}\n\n",
                r.rule_name,
                rule_handling_label(&r.handling)
            ));
            if !r.note.is_empty() {
                out.push_str(&format!("{}\n\n", r.note));
            }
            if r.arose && !r.quote.is_empty() {
                out.push_str(&format!("> {}\n\n", r.quote));
            }
        }
    }

    push_highlights_md(&mut out, &audit.highlights);
    push_bullet_list_md(&mut out, "Do next time", &audit.recommended_next_steps);
    out
}

/// Plain-text transcript — paste-friendly, no markdown syntax. Used by
/// `transcript_txt` exports for email-style sharing where bold/italic
/// markup would just show up as literal asterisks.
fn render_transcript_txt(
    session: &store::SessionDetail,
    user_label: &str,
    counterpart_label: &str,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}\n", session.session.title));
    out.push_str(&format!(
        "Started {} · {} · {} utterances\n\n",
        format_started_at(&session.session.started_at),
        format_call_length(session.session.duration_sec),
        session.utterances.len()
    ));
    let multi_remote =
        crate::transcribe::has_multiple_remotes(session.utterances.iter().map(|u| u.remote_label));
    for u in &session.utterances {
        if !u.is_final {
            continue;
        }
        let role = match u.speaker.as_str() {
            "founder" => user_label.to_string(),
            "prospect" => {
                crate::transcribe::counterpart_label(counterpart_label, u.remote_label, multi_remote)
            }
            _ => "UNKNOWN".to_string(),
        };
        out.push_str(&format!(
            "[{}] {}: {}\n",
            format_mmss(u.t_start),
            role,
            u.text.trim()
        ));
    }
    out
}

/// Word-wrap plain text to a soft character budget. Not pixel-perfect
/// (we'd need glyph metrics for that) but fine for the audit PDF where
/// we're aiming for a clean, legible, single-column document.
fn wrap_text(text: &str, max_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        if para.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in para.split_whitespace() {
            if current.is_empty() {
                current = word.to_string();
            } else if current.len() + 1 + word.len() <= max_chars {
                current.push(' ');
                current.push_str(word);
            } else {
                out.push(std::mem::take(&mut current));
                current = word.to_string();
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
    }
    out
}

/// One typographic block in an export PDF. `render_pdf_doc` owns page
/// layout; per-mode builders own content, so every audit type shares the
/// same Letter/Helvetica pipeline.
enum PdfBlock {
    /// Bold 14pt — the report headline.
    Headline(String),
    /// Bold 9pt — an uppercase section label.
    Section(String),
    /// Regular 11pt, wrapped.
    Body(String),
    /// Bold 11pt, wrapped.
    BodyBold(String),
    /// Regular 10pt, wrapped — commentary under a bold lead.
    Note(String),
    /// Regular 10pt, indented — detail under a bullet/lead line.
    NoteIndent(String),
    /// Italic 10pt, indented — verbatim quotes.
    Quote(String),
    /// Regular 11pt, single unwrapped line — short stat rows.
    Line(String),
    /// Regular 11pt bullet with hanging indent on wrapped lines.
    Bullet(String),
    /// Vertical whitespace in mm.
    Gap(f32),
}

/// Render blocks as a single-column Letter-sized PDF using built-in
/// Helvetica (no font files shipped). Layout is intentionally plain —
/// aiming for a clean email-attachment document, not the editorial look
/// of the in-app report pages.
fn render_pdf_doc(doc_title: &str, blocks: &[PdfBlock]) -> anyhow::Result<Vec<u8>> {
    use printpdf::{BuiltinFont, Mm, PdfDocument};

    // US Letter: 216×279mm. 20mm margin all around → 176×239mm usable.
    const PW_MM: f32 = 216.0;
    const PH_MM: f32 = 279.0;
    const MARGIN_MM: f32 = 20.0;
    const TOP_Y: f32 = PH_MM - MARGIN_MM;
    const BOT_Y: f32 = MARGIN_MM;

    let (doc, first_page, first_layer) =
        PdfDocument::new(doc_title, Mm(PW_MM), Mm(PH_MM), "layer 1");
    let regular = doc
        .add_builtin_font(BuiltinFont::Helvetica)
        .map_err(|e| anyhow::anyhow!("add helvetica: {e}"))?;
    let bold = doc
        .add_builtin_font(BuiltinFont::HelveticaBold)
        .map_err(|e| anyhow::anyhow!("add helvetica-bold: {e}"))?;
    let italic = doc
        .add_builtin_font(BuiltinFont::HelveticaOblique)
        .map_err(|e| anyhow::anyhow!("add helvetica-oblique: {e}"))?;

    let mut cur_page = first_page;
    let mut cur_layer = first_layer;
    let mut y = TOP_Y;

    // 1pt ≈ 0.353mm; leading factor 1.35 gives comfortable line spacing.
    let line_height_mm = |size_pt: f32| size_pt * 0.353 * 1.35;

    // Emit one line at the current cursor. Allocates a new page if we'd
    // overflow the bottom margin.
    macro_rules! line {
        ($text:expr, $font:expr, $size:expr, $indent:expr) => {{
            let h = line_height_mm($size);
            if y - h < BOT_Y {
                let (p, l) = doc.add_page(Mm(PW_MM), Mm(PH_MM), "layer");
                cur_page = p;
                cur_layer = l;
                y = TOP_Y;
            }
            let layer = doc.get_page(cur_page).get_layer(cur_layer);
            layer.use_text($text, $size, Mm(MARGIN_MM + $indent), Mm(y), $font);
            y -= h;
        }};
    }
    macro_rules! blank_mm {
        ($mm:expr) => {
            y -= $mm as f32;
        };
    }
    macro_rules! wrapped {
        ($text:expr, $font:expr, $size:expr, $indent:expr, $wrap:expr) => {{
            for l in wrap_text($text, $wrap) {
                if l.is_empty() {
                    blank_mm!(line_height_mm($size));
                } else {
                    line!(&l, $font, $size, $indent);
                }
            }
        }};
    }

    for block in blocks {
        match block {
            PdfBlock::Headline(t) => wrapped!(t, &bold, 14.0, 0.0, 75),
            PdfBlock::Section(t) => line!(t, &bold, 9.0, 0.0),
            PdfBlock::Body(t) => wrapped!(t, &regular, 11.0, 0.0, 90),
            PdfBlock::BodyBold(t) => wrapped!(t, &bold, 11.0, 0.0, 80),
            PdfBlock::Note(t) => wrapped!(t, &regular, 10.0, 0.0, 92),
            PdfBlock::NoteIndent(t) => wrapped!(t, &regular, 10.0, 5.0, 88),
            PdfBlock::Quote(t) => wrapped!(t, &italic, 10.0, 5.0, 82),
            PdfBlock::Line(t) => line!(t, &regular, 11.0, 0.0),
            PdfBlock::Bullet(t) => {
                let lines = wrap_text(t, 85);
                for (i, l) in lines.iter().enumerate() {
                    let prefix = if i == 0 { "• " } else { "  " };
                    line!(&format!("{}{}", prefix, l), &regular, 11.0, 0.0);
                }
            }
            PdfBlock::Gap(mm) => {
                blank_mm!(*mm);
            }
        }
    }

    let mut buf: Vec<u8> = Vec::new();
    doc.save(&mut std::io::BufWriter::new(&mut buf))
        .map_err(|e| anyhow::anyhow!("pdf save: {e}"))?;
    Ok(buf)
}

fn push_highlights_blocks(b: &mut Vec<PdfBlock>, highlights: &[audit::AuditHighlight]) {
    if highlights.is_empty() {
        return;
    }
    b.push(PdfBlock::Section("HIGHLIGHTS".into()));
    b.push(PdfBlock::Gap(2.0));
    for h in highlights {
        b.push(PdfBlock::BodyBold(format!(
            "[{}] {}",
            highlight_tag(&h.kind),
            h.headline
        )));
        b.push(PdfBlock::Gap(1.0));
        b.push(PdfBlock::Quote(format!("\"{}\"", h.quote)));
        b.push(PdfBlock::Gap(1.0));
        b.push(PdfBlock::Note(h.commentary.clone()));
        b.push(PdfBlock::Gap(5.0));
    }
}

fn push_bullet_list_blocks(b: &mut Vec<PdfBlock>, label: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    b.push(PdfBlock::Section(label.to_string()));
    b.push(PdfBlock::Gap(2.0));
    for item in items {
        b.push(PdfBlock::Bullet(item.clone()));
        b.push(PdfBlock::Gap(2.0));
    }
}

fn push_plan_coverage_blocks(
    b: &mut Vec<PdfBlock>,
    entries: Option<&Vec<audit::PlanCoverageEntry>>,
) {
    let Some(entries) = entries.filter(|e| !e.is_empty()) else {
        return;
    };
    b.push(PdfBlock::Section("PLAN COVERAGE".into()));
    b.push(PdfBlock::Gap(2.0));
    for e in entries {
        b.push(PdfBlock::BodyBold(format!(
            "[{}] {}",
            e.covered, e.question
        )));
        if !e.note.is_empty() {
            b.push(PdfBlock::NoteIndent(e.note.clone()));
        }
        if let Some(better) = e.better_version.as_deref().filter(|s| !s.is_empty()) {
            b.push(PdfBlock::NoteIndent(format!("Better: {better}")));
        }
        b.push(PdfBlock::Gap(4.0));
    }
}

fn discovery_pdf_blocks(audit: &MethodologyAudit) -> Vec<PdfBlock> {
    use PdfBlock::*;
    let mut b = vec![
        Headline(audit.headline.clone()),
        Gap(5.0),
        Body(audit.summary.clone()),
        Gap(7.0),
        Section("SCORECARD".into()),
        Gap(2.0),
    ];
    let sc = &audit.scorecard;
    for (label, val) in [
        ("Specificity", sc.specificity_score),
        ("Past evidence", sc.past_evidence_score),
        ("Founder talk ratio", sc.founder_talk_ratio),
        ("Leading questions", sc.leading_question_rate),
        ("Hypothetical acceptance", sc.hypothetical_acceptance_rate),
    ] {
        b.push(Line(format!("{}: {:.0}%", label, val * 100.0)));
    }
    b.push(Gap(7.0));

    push_highlights_blocks(&mut b, &audit.highlights);

    if !audit.missed_followups.is_empty() {
        b.push(Section("MISSED FOLLOW-UPS".into()));
        b.push(Gap(2.0));
        for f in &audit.missed_followups {
            b.push(BodyBold(format!("• {}", f.prompt)));
            b.push(NoteIndent(f.rationale.clone()));
            b.push(Gap(4.0));
        }
    }

    push_bullet_list_blocks(&mut b, "ASK NEXT TIME", &audit.recommended_next_questions);
    b
}

fn sales_pdf_blocks(audit: &audit::sales::SalesAudit) -> Vec<PdfBlock> {
    use PdfBlock::*;
    let mut b = vec![
        Headline(audit.headline.clone()),
        Gap(5.0),
        Body(audit.summary.clone()),
        Gap(7.0),
        Section("CALL QUALITY".into()),
        Gap(2.0),
    ];
    let sc = &audit.call_quality_scorecard;
    b.push(Line(format!(
        "Founder talk ratio: {:.0}%",
        sc.founder_talk_ratio * 100.0
    )));
    b.push(Line(format!(
        "Question-to-statement ratio: {:.2}",
        sc.question_to_statement_ratio
    )));
    b.push(Line(format!(
        "Preliminaries: {:.0}%",
        sc.preliminaries_share * 100.0
    )));
    b.push(Line(format!(
        "Leading questions: {:.0}%",
        sc.leading_question_rate * 100.0
    )));
    b.push(Gap(7.0));

    b.push(Section("SPIN QUESTION FLOW".into()));
    b.push(Gap(2.0));
    let f = &audit.spin_flow;
    b.push(Line(format!(
        "Situation: {}   Problem: {}   Implication: {}   Need-payoff: {}",
        f.situation_question_count,
        f.problem_question_count,
        f.implication_question_count,
        f.need_payoff_question_count
    )));
    if f.skipped_implication_instances > 0 {
        b.push(Line(format!(
            "Skipped implications: {}",
            f.skipped_implication_instances
        )));
    }
    if !f.comment.is_empty() {
        b.push(Gap(1.0));
        b.push(Note(f.comment.clone()));
    }
    b.push(Gap(7.0));

    b.push(Section("MEDDPICC COVERAGE".into()));
    b.push(Gap(2.0));
    for (label, el) in meddic_rows(&audit.meddic_coverage) {
        b.push(BodyBold(format!(
            "{} — {}",
            label,
            meddic_status_label(&el.status)
        )));
        if !el.evidence.is_empty() {
            b.push(NoteIndent(el.evidence.clone()));
        }
        if let Some(gap) = el.gap.as_deref().filter(|g| !g.is_empty()) {
            b.push(NoteIndent(format!("Gap: {gap}")));
        }
        b.push(Gap(3.0));
    }
    b.push(Gap(4.0));

    b.push(Section("COMMITMENT & NEXT STEP".into()));
    b.push(Gap(2.0));
    let c = &audit.commitment_secured;
    b.push(Body(format!(
        "Commitment level: {}/3 — {}",
        c.level, c.level_label
    )));
    for (label, val) in [
        ("Time", &c.time),
        ("Reputation", &c.reputation),
        ("Money", &c.money),
    ] {
        if let Some(v) = val {
            b.push(NoteIndent(format!("{label}: {v}")));
        }
    }
    let n = &audit.next_step_captured;
    b.push(Body(
        if n.captured {
            "Next step: captured"
        } else {
            "Next step: not captured"
        }
        .to_string(),
    ));
    for (label, val) in [("What", &n.what), ("When", &n.when), ("Who", &n.who)] {
        if let Some(v) = val {
            b.push(NoteIndent(format!("{label}: {v}")));
        }
    }
    b.push(Gap(7.0));

    push_highlights_blocks(&mut b, &audit.highlights);
    push_plan_coverage_blocks(&mut b, audit.plan_coverage.as_ref());
    push_bullet_list_blocks(&mut b, "ASK NEXT TIME", &audit.recommended_next_questions);
    b
}

fn fundraising_pdf_blocks(audit: &audit::fundraising::FundraisingAudit) -> Vec<PdfBlock> {
    use PdfBlock::*;
    let mut b = vec![
        Headline(audit.headline.clone()),
        Gap(7.0),
        Section("HOW THE INVESTOR RESPONDED".into()),
        Gap(2.0),
    ];
    let ir = &audit.investor_response;
    if let Some(caveat) = ir.attribution_caveat.as_deref().filter(|c| !c.is_empty()) {
        b.push(Quote(caveat.to_string()));
        b.push(Gap(2.0));
    }
    b.push(Body(ir.engagement_trajectory.clone()));
    b.push(Gap(3.0));
    if !ir.specific_questions_asked.is_empty() {
        b.push(BodyBold("Questions they asked".into()));
        b.push(Gap(1.0));
        for q in &ir.specific_questions_asked {
            b.push(Bullet(q.clone()));
        }
        b.push(Gap(3.0));
    }
    if !ir.concerns_raised.is_empty() {
        b.push(BodyBold("Concerns raised".into()));
        b.push(Gap(1.0));
        for c in &ir.concerns_raised {
            b.push(Bullet(c.clone()));
        }
        b.push(Gap(3.0));
    }
    b.push(Body(format!("Disposition read: {}", ir.disposition_read)));
    b.push(Gap(7.0));

    if !audit.behavioral_observations.is_empty() {
        b.push(Section("BEHAVIORAL OBSERVATIONS".into()));
        b.push(Gap(2.0));
        for o in &audit.behavioral_observations {
            b.push(BodyBold(format!("[{}] {}", o.timestamp, o.observation)));
            if !o.quote.is_empty() {
                b.push(Gap(1.0));
                b.push(Quote(format!("\"{}\"", o.quote)));
            }
            if let Some(rec) = o.recommendation.as_deref().filter(|r| !r.is_empty()) {
                b.push(Gap(1.0));
                b.push(Note(rec.to_string()));
            }
            b.push(Gap(5.0));
        }
    }

    if !audit.unvoiced_concerns.is_empty() {
        b.push(Section("CONCERNS THEY LIKELY HAVE BUT DIDN'T VOICE".into()));
        b.push(Gap(2.0));
        for uc in &audit.unvoiced_concerns {
            b.push(BodyBold(format!("• {}", uc.concern)));
            b.push(NoteIndent(uc.reasoning.clone()));
            b.push(Gap(4.0));
        }
    }

    push_highlights_blocks(&mut b, &audit.highlights);
    push_bullet_list_blocks(
        &mut b,
        "RECOMMENDED FOLLOW-UP ACTIONS",
        &audit.recommended_followup_actions,
    );
    push_bullet_list_blocks(
        &mut b,
        "WHAT TO DO DIFFERENTLY",
        &audit.what_to_do_differently,
    );
    push_plan_coverage_blocks(&mut b, audit.plan_coverage.as_ref());
    push_bullet_list_blocks(&mut b, "ASK NEXT TIME", &audit.recommended_next_questions);
    b
}

fn custom_pdf_blocks(audit: &audit::custom::CustomAudit) -> Vec<PdfBlock> {
    use PdfBlock::*;
    let mut b = Vec::new();
    if !audit.mode_label.is_empty() {
        b.push(Section(audit.mode_label.to_uppercase()));
        b.push(Gap(2.0));
    }
    b.push(Headline(audit.headline.clone()));
    b.push(Gap(5.0));
    b.push(Body(audit.summary.clone()));
    b.push(Gap(7.0));

    b.push(Section("VITALS".into()));
    b.push(Gap(2.0));
    b.push(Line(format!(
        "Founder talk ratio: {:.0}%",
        audit.vitals.founder_talk_ratio * 100.0
    )));
    b.push(Line(format!(
        "Questions asked: {}",
        audit.vitals.question_count
    )));
    b.push(Gap(7.0));

    if !audit.rule_assessments.is_empty() {
        b.push(Section("HOW YOU HELD TO YOUR RULES".into()));
        b.push(Gap(2.0));
        for r in &audit.rule_assessments {
            b.push(BodyBold(format!(
                "{} — {}",
                r.rule_name,
                rule_handling_label(&r.handling)
            )));
            if !r.note.is_empty() {
                b.push(Gap(1.0));
                b.push(Note(r.note.clone()));
            }
            if r.arose && !r.quote.is_empty() {
                b.push(Gap(1.0));
                b.push(Quote(format!("\"{}\"", r.quote)));
            }
            b.push(Gap(5.0));
        }
    }

    push_highlights_blocks(&mut b, &audit.highlights);
    push_bullet_list_blocks(&mut b, "DO NEXT TIME", &audit.recommended_next_steps);
    b
}

fn format_mmss(t_seconds: f64) -> String {
    let total = t_seconds.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// A call's length for the header of an exported/copied transcript. The raw
/// `397s` this replaced is fine in a log line and unreadable in a document
/// someone pastes into a doc or an email.
fn format_call_length(duration_sec: i64) -> String {
    let total = duration_sec.max(0) as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m {s}s"),
        _ => format!("{h}h {m}m {s}s"),
    }
}

/// The call's start for the same headers. `started_at` is stored RFC3339
/// with sub-second precision, which reads as machine output in a document;
/// render it in the reader's LOCAL time, since that's the wall clock they
/// remember the call happening on. Falls back to the raw string if it
/// somehow doesn't parse — a header is never worth failing an export over.
fn format_started_at(started_at: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(started_at) {
        Ok(dt) => dt
            .with_timezone(&chrono::Local)
            .format("%b %-d, %Y at %-I:%M %p")
            .to_string(),
        Err(_) => started_at.to_string(),
    }
}

/// TODO: implement cloud sharing once services/backend has a stable
/// deploy target. The hurdles (auth, artifact upload, revocation UX)
/// are captured in ROADMAP.md. For now, users should export and share
/// the file manually.
#[tauri::command]
pub async fn share_session(_id: String, _audience: String) -> Result<ShareResult, String> {
    Err("sharing is not implemented yet — use Export for now".to_string())
}

#[tauri::command]
pub async fn get_audit(app: tauri::AppHandle, id: String) -> Result<serde_json::Value, String> {
    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    let audit_json = tokio::task::spawn_blocking(move || db.get_audit(&id))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("db error: {e}"))?
        .ok_or_else(|| "audit not found".to_string())?;

    let mut val: serde_json::Value =
        serde_json::from_str(&audit_json).map_err(|e| format!("failed to parse audit: {e}"))?;
    if val.get("mode").is_none() {
        val["mode"] = serde_json::Value::String("discovery".to_string());
    }
    Ok(val)
}

/// Re-run the full audit for a session. Used by the review page "Generate
/// summary" button for sessions recorded before callSummary fields were added.
/// Stores the new audit JSON over the old one and returns the updated audit.
///
/// Emits the same terminal `session:audit_ready` / `session:audit_failed`
/// events the post-stop background pipeline fires. The report UI awaits this
/// command's promise, but a re-render can orphan that promise mid-flight; the
/// events are the reliable terminal signal that pulls the report out of its
/// "generating" spinner into ready-or-error, so a failed regenerate never
/// spins forever.
#[tauri::command]
pub async fn regenerate_audit(
    app: tauri::AppHandle,
    session_id: String,
    mode_override: Option<String>,
) -> Result<serde_json::Value, String> {
    // The "Generate {X} report instead" affordance: a curated wire mode the
    // user asserts, bypassing classification. Curated values only — flex
    // frames are classification-chosen, never user-forced.
    let override_kind = match mode_override.as_deref() {
        None => None,
        Some("discovery") => Some(audit::classify::CuratedKind::Discovery),
        Some("sales") => Some(audit::classify::CuratedKind::Sales),
        Some("fundraising") => Some(audit::classify::CuratedKind::Fundraising),
        Some(other) => return Err(format!("unknown mode override: {other}")),
    };
    let result = regenerate_audit_run(app.clone(), session_id.clone(), override_kind).await;
    match &result {
        Ok(val) => {
            let _ = app.emit(
                "session:audit_ready",
                &AuditReadyEvent {
                    session_id: session_id.clone(),
                    audit: val.clone(),
                },
            );
        }
        // A duplicate request isn't a failure — the in-flight generation
        // will emit its own terminal event; firing audit_failed here would
        // flash an error over a report that's about to arrive.
        Err(reason) if reason == GENERATION_IN_FLIGHT => {}
        Err(reason) => {
            let _ = app.emit(
                "session:audit_failed",
                serde_json::json!({ "session_id": session_id, "reason": reason }),
            );
        }
    }
    result
}

async fn regenerate_audit_run(
    app: tauri::AppHandle,
    session_id: String,
    mode_override: Option<audit::classify::CuratedKind>,
) -> Result<serde_json::Value, String> {
    let Some(_generation_guard) = try_begin_audit_generation(&session_id) else {
        return Err(GENERATION_IN_FLIGHT.to_string());
    };
    let install_id_str = install_id(&app);
    let snapshot = surface_models(&app).await;
    let audit_model = backend::assignment_for(&snapshot, "audit").model;
    let regen_started = std::time::Instant::now();

    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    let db_for_load = Arc::clone(&db);
    let sid = session_id.clone();
    let mut session_data =
        tokio::task::spawn_blocking(move || db_for_load.get_session_with_data(&sid))
            .await
            .map_err(|e| format!("spawn_blocking panicked: {e}"))?
            .map_err(|e| format!("load session: {e}"))?;
    // Fired coaching + post-call advice; duplicate-class drops excluded
    // (see spawn_audit_generation — the prompt builder separates the two).
    session_data
        .nudges
        .retain(|n| matches!(n.suppressed.as_deref(), None | Some("cadence") | Some("phase") | Some("genre")));
    session_data
        .guidance
        .retain(|g| matches!(g.suppressed.as_deref(), None | Some("cadence") | Some("phase") | Some("genre")));
    merge_advice_cards_for_audit(&mut session_data);

    if session_data.utterances.is_empty() {
        return Err("no transcript to summarize".to_string());
    }

    let client = reqwest::Client::new();

    // Same classification-routed path as the post-stop pipeline; a manual
    // regenerate re-classifies from scratch (a fresh read is the point),
    // unless the user asserted a frame via mode_override.
    let (audit_json, usage, meta) = generate_audit_routed(
        &app,
        &db,
        &install_id_str,
        &client,
        &snapshot,
        &session_id,
        &session_data,
        mode_override,
    )
    .await
    .map_err(|e| format!("audit generation failed: {e}"))?;

    let db2 = Arc::clone(&db);
    let sid2 = session_id.clone();
    let json_for_insert = audit_json.clone();
    tokio::task::spawn_blocking(move || db2.insert_audit(&sid2, &json_for_insert))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("insert audit: {e}"))?;

    let mut val: serde_json::Value =
        serde_json::from_str(&audit_json).map_err(|e| format!("parse audit: {e}"))?;
    if val.get("mode").is_none() {
        val["mode"] = serde_json::Value::String("discovery".to_string());
    }
    let regen_elapsed_ms = regen_started.elapsed().as_millis().min(u32::MAX as u128) as u32;
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::AuditGenerated(tel::AuditGeneratedAttrs {
            duration_ms: regen_elapsed_ms,
            model: audit_model.clone(),
            success: true,
            regenerated: true,
            classified_type: meta.classified_type,
            confidence: meta.confidence,
            frame: meta.frame,
            matched_live_mode: meta.matched_live_mode,
            mode_overridden: meta.mode_overridden,
        }));
        // Regenerations were previously invisible in COGS telemetry while
        // their new classify sibling call would have been visible —
        // symmetric emission keeps the audit surface's numbers honest.
        t.emit(telemetry::Event::ModelCallCompleted(
            tel::ModelCallCompletedAttrs {
                surface: tel::ProviderSurface::Audit,
                model: audit_model.clone(),
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
                cached_tokens: usage.cached_tokens,
                latency_ms: regen_elapsed_ms,
                success: true,
            },
        ));
    }
    Ok(val)
}

/// EXPERIMENTAL — retroactively run a coaching mode against a finished
/// session's stored transcript and return the nudges it *would have*
/// fired live. Used to validate a custom mode against a past call without
/// re-recording. Does not persist anything and does not touch the live
/// flow; the returned rows carry `id: 0` because they're transient.
///
/// Faithfulness to the live coach: see `coach::replay::drive_replay`. We
/// reuse `TranscriptBuffer`'s rolling-window + Context/New split and the
/// live debounce, driven on a synthetic clock derived from utterance
/// `t_end` timestamps. Each tick makes one Anthropic proxy call exactly
/// like the live loop, sequentially (a 30-min call is ~20–40 ticks).
#[tauri::command]
pub async fn replay_session_nudges(
    app: tauri::AppHandle,
    session_id: String,
    mode: String,
) -> Result<Vec<store::NudgeRow>, String> {
    let install_id_str = install_id(&app);
    let settings = load_settings_sync(&app);
    let founder_context = crate::coach::founder_prompt_context(&settings.founder);

    let snapshot = surface_models(&app).await;
    let coach_model = backend::assignment_for(&snapshot, "live").model;

    let system_prompt =
        crate::coach::replay::resolve_coach_system_prompt(&app, &mode, founder_context.as_deref())?;

    let db = app.state::<Arc<Store>>();
    let db = Arc::clone(&db);
    let sid = session_id.clone();
    let session_data = tokio::task::spawn_blocking(move || db.get_session_with_data(&sid))
        .await
        .map_err(|e| format!("spawn_blocking panicked: {e}"))?
        .map_err(|e| format!("load session: {e}"))?;

    if session_data.utterances.is_empty() {
        return Err("no transcript to replay".to_string());
    }

    let utterances: Vec<crate::transcribe::Utterance> = session_data
        .utterances
        .iter()
        .map(|r| crate::transcribe::Utterance {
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
        .collect();

    let client = reqwest::Client::new();
    // Same pre-check policy a live session of this mode would run.
    let replay_custom = crate::coach::SessionMode::from_wire(&mode);
    let replay_custom = match &replay_custom {
        crate::coach::SessionMode::Custom(id) => load_custom_mode_sync(&app, id),
        _ => None,
    };
    let precheck =
        crate::coach::suppress::PrecheckCfg::for_mode(&mode, replay_custom.as_ref());
    let nudges = crate::coach::replay::drive_replay(utterances, &precheck, |tick| {
        let client = client.clone();
        let install_id_str = install_id_str.clone();
        let coach_model = coach_model.clone();
        let system_prompt = system_prompt.clone();
        async move {
            match coach_loop::call_anthropic(
                &client,
                &install_id_str,
                &coach_model,
                &system_prompt,
                &tick.user_prompt,
            )
            .await
            {
                Ok(n) => n,
                Err(e) => {
                    tracing::warn!("replay tick anthropic call failed: {e}");
                    None
                }
            }
        }
    })
    .await;

    Ok(nudges
        .into_iter()
        .map(|n| store::NudgeRow {
            id: 0,
            emoji: n.emoji,
            label: n.label,
            text: n.text,
            severity: n.severity,
            rule: n.rule,
            evidence_quote: n.evidence_quote,
            t_anchor: n.t_anchor,
            nudge_type: n.nudge_type,
            suppressed: None,
            wanted_live: false,
        })
        .collect())
}

/// Snapshot of the backend min-version gate. The frontend polls this
/// on launch (and every few minutes thereafter) to decide whether to
/// show the "please update" banner. Fail-open: if the gate has never
/// reached the backend, `update_required` is false.
#[derive(Debug, Serialize)]
pub struct UpdateStatus {
    pub current: String,
    pub min_required: Option<String>,
    pub update_required: bool,
}

#[tauri::command]
pub async fn get_update_status(app: tauri::AppHandle) -> Result<UpdateStatus, String> {
    let gate = app
        .try_state::<Arc<backend::MinVersionGate>>()
        .map(|s| Arc::clone(&*s));
    match gate {
        Some(g) => {
            // Refresh opportunistically — cheap (cached for 5 min) and
            // means the frontend can poll this without us needing a
            // separate scheduler.
            g.refresh().await;
            Ok(UpdateStatus {
                current: backend::MinVersionGate::current_version().to_string(),
                min_required: g.current_floor(),
                update_required: g.is_stale(),
            })
        }
        None => Ok(UpdateStatus {
            current: backend::MinVersionGate::current_version().to_string(),
            min_required: None,
            update_required: false,
        }),
    }
}

/// Record that the user accepted an offered update — clicked "restart to
/// apply" (or the browser-redirect fallback link). Invoked from
/// `UpdateBanner`; telemetry is Rust-only so the webview routes it here.
/// Best-effort.
#[tauri::command]
pub async fn record_update_accepted(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::UpdateAccepted {});
    }
    Ok(())
}

/// Record that the in-place updater finished downloading a new build in
/// the background (staged, ready to install on restart). Best-effort.
#[tauri::command]
pub async fn record_update_downloaded(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::UpdateDownloaded {});
    }
    Ok(())
}

/// Record that an update was installed (emitted just before the relaunch
/// hands over to the new build). Best-effort.
#[tauri::command]
pub async fn record_update_installed(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::UpdateInstalled {});
    }
    Ok(())
}

/// Record that an in-place update attempt failed at `stage`. The webview
/// passes the phase as a fixed enum (`check` / `download` / `install`),
/// never an error message. Best-effort.
#[tauri::command]
pub async fn record_update_failed(
    app: tauri::AppHandle,
    stage: tel::UpdateStage,
) -> Result<(), String> {
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::UpdateFailed(tel::UpdateFailedAttrs {
            stage,
        }));
    }
    Ok(())
}

/// Whether any live or file session is currently recording. The in-place
/// updater calls this before relaunching so a restart never truncates a
/// call in flight; reads the in-memory `SessionMap`, which is the
/// source of truth across all windows.
#[tauri::command]
pub async fn has_active_session(app: tauri::AppHandle) -> bool {
    let map = get_session_map(&app);
    let guard = map.lock().await;
    !guard.is_empty()
}

/// The id of the currently-active live session, if any. Lets the pill
/// overlay (a separate window that never sees the main window's React
/// state) resolve which session to ask about, without threading the id
/// through every overlay lifecycle path. Returns the most-recently-started
/// session when more than one is somehow active.
#[tauri::command]
pub async fn active_session_id(app: tauri::AppHandle) -> Option<String> {
    let map = get_session_map(&app);
    let guard = map.lock().await;
    guard
        .iter()
        .max_by_key(|(_, s)| s.started_at)
        .map(|(id, _)| id.clone())
}

#[tauri::command]
pub async fn get_settings(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("no app data dir: {e}"))?;
    let settings =
        tokio::task::spawn_blocking(move || crate::store::settings::load_or_default(data_dir))
            .await
            .map_err(|e| format!("spawn_blocking panicked: {e}"))?
            .map_err(|e| format!("load settings: {e}"))?;
    serde_json::to_value(settings).map_err(|e| format!("serialize settings: {e}"))
}

#[tauri::command]
pub async fn update_settings(
    app: tauri::AppHandle,
    patch: serde_json::Value,
) -> Result<(), String> {
    use crate::store::settings;
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("no app data dir: {e}"))?;

    let app_for_telemetry = app.clone();
    let patch_for_save = patch.clone();
    let merged: settings::Settings = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let current = settings::load_or_default(data_dir.clone())?;
        let prior_metrics = current.privacy.share_anonymized_metrics;
        let mut as_json = serde_json::to_value(&current)?;
        settings::merge_json(&mut as_json, patch_for_save);
        // Round-trip through the typed Settings so garbage fields can't
        // sneak into settings.json — we only persist what we understand.
        let merged: settings::Settings =
            serde_json::from_value(as_json).context("merged settings failed schema validation")?;
        settings::save(&data_dir, &merged)?;
        let _ = prior_metrics; // currently unused; kept for future side-effects
        Ok(merged)
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("save settings: {e}"))?;

    // Walk the patch and fire one settings_changed per top-level key
    // we know about — the *value* is never sent, only `has_value`.
    if let Some(t) = telemetry_client(&app_for_telemetry) {
        emit_settings_changes(&t, &patch);

        // Mirror the metrics toggle into the live client so subsequent
        // events respect the new state. Fire metrics_opt_out as the
        // last permitted event when transitioning enabled→disabled.
        let new_enabled = merged.privacy.share_anonymized_metrics;
        if !new_enabled {
            t.emit(telemetry::Event::MetricsOptOut {});
        }
        t.set_enabled(new_enabled);
    }

    Ok(())
}

/// Recursively walk a settings patch and emit one `settings_changed`
/// event per leaf key path. We log the *path* (so we can see which
/// toggles get touched) and a boolean `has_value`, never the value.
fn emit_settings_changes(t: &TelemetryClient, patch: &serde_json::Value) {
    fn walk(t: &TelemetryClient, prefix: &str, v: &serde_json::Value) {
        match v {
            serde_json::Value::Object(map) => {
                for (k, sub) in map {
                    let next = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    walk(t, &next, sub);
                }
            }
            other => {
                let has_value = match other {
                    serde_json::Value::Null => false,
                    serde_json::Value::String(s) => !s.is_empty(),
                    serde_json::Value::Array(a) => !a.is_empty(),
                    serde_json::Value::Bool(b) => *b,
                    _ => true,
                };
                t.emit(telemetry::Event::SettingsChanged(
                    tel::SettingsChangedAttrs {
                        key: prefix.to_string(),
                        has_value,
                    },
                ));
            }
        }
    }
    walk(t, "", patch);
}

/// Enable or disable launch-at-login and persist the choice.
///
/// Registers or removes the OS login item via tauri-plugin-autostart —
/// a per-user registry Run key on Windows, a LaunchAgent on macOS,
/// neither needing elevated permission — and mirrors the state into
/// `settings.ui.start_at_login`, which `lib.rs` setup treats as the
/// source of truth and reconciles against on every launch. Autostart
/// only keeps the background pollers alive across a reboot so reminders
/// still fire; it never starts a recording (that always requires a
/// click). A login relaunch is tagged `--minimized`, so the app boots
/// hidden to the tray.
#[tauri::command]
pub async fn set_launch_at_login(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;
    let mgr = app.autolaunch();
    if enabled {
        mgr.enable().map_err(|e| format!("enable autostart: {e}"))?;
    } else {
        mgr.disable()
            .map_err(|e| format!("disable autostart: {e}"))?;
    }

    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("no app data dir: {e}"))?;
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let mut settings = crate::store::settings::load_or_default(data_dir.clone())?;
        settings.ui.start_at_login = enabled;
        crate::store::settings::save(&data_dir, &settings)?;
        Ok(())
    })
    .await
    .map_err(|e| format!("spawn_blocking panicked: {e}"))?
    .map_err(|e| format!("persist launch-at-login: {e}"))?;

    // Reuse the generic settings_changed instrumentation so the admin
    // dashboard picks this up with no backend change (value is the
    // boolean state, never content).
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::SettingsChanged(
            tel::SettingsChangedAttrs {
                key: "ui.start_at_login".to_string(),
                has_value: enabled,
            },
        ));
    }

    Ok(())
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SuggestCallPlanResult {
    pub questions: Vec<String>,
    #[serde(rename = "insufficientContext")]
    pub insufficient_context: bool,
    pub message: Option<String>,
}

/// Build the auto-suggest system prompt for a custom mode, grounded in the
/// mode's own persona + rules so the agenda matches the methodology the user
/// authored — never the discovery / Mom Test default.
fn custom_suggest_system_prompt(cm: &crate::coach::custom_mode::CustomMode) -> String {
    let mut focus = String::new();
    for r in &cm.coach_rules {
        let trigger = r.trigger.trim();
        if trigger.is_empty() {
            focus.push_str(&format!("- {}\n", r.name.trim()));
        } else {
            focus.push_str(&format!("- {}: {}\n", r.name.trim(), trigger));
        }
    }
    if focus.is_empty() {
        focus.push_str("- (no specific rules defined)\n");
    }
    format!(
        r#"You generate a short pre-call agenda for a "{label}" call.
Persona: {persona}
What this mode is about: {one_liner}
What the user wants to focus on or watch for on this call:
{focus}
You receive: context about the other participant(s) and context about this call.
YOUR JOB: produce 4-8 concrete agenda items the user can bring to THIS call,
grounded in the provided context and aligned with the focus above. These are
the user's own prep notes. Do NOT apply customer-discovery or Mom Test framing,
and do NOT tell the user their call is the "wrong" type. If the mode is about
the user's own delivery or behavior rather than interviewing someone, frame
items as things to prepare, rehearse, or watch for — not questions to ask a
prospect.

QUALITY RULES:
- Ground every item in the provided context. Don't restate what the context already says.
- Be concrete and specific to this call. No generic filler.
- Do not name any methodology.

SUFFICIENCY RULE:
Generate items if EITHER context field has a substantive sentence, or names a
role/organization/topic. Return insufficient_context ONLY if BOTH fields are
nonsense, single characters, placeholder words, or genuinely empty.

OUTPUT FORMAT:
Return JSON only. Either:
{{"questions": ["...", "...", ...]}} with 4-8 items
OR
{{"insufficient_context": true, "message": "Not enough context yet — add a sentence or two about who you're meeting with or what this call is about, and try again."}}
Return NOTHING outside the JSON object. No commentary, no markdown, no preamble."#,
        label = cm.label.trim(),
        persona = cm.persona.trim(),
        one_liner = cm.one_liner.trim(),
        focus = focus.trim_end(),
    )
}

/// Generate 4–6 agenda questions from the session context the founder
/// has already entered. Discovery mode produces Mom-Test-aligned questions;
/// Sales mode produces SPIN-shaped questions; custom modes use their own
/// persona + rules. Returns either a list of questions or an
/// insufficient-context signal when the context is too thin.
#[tauri::command]
pub async fn suggest_call_plan(
    app: tauri::AppHandle,
    prospect_context: Option<String>,
    call_context: Option<String>,
    mode: Option<String>,
) -> Result<SuggestCallPlanResult, String> {
    let install_id_str = install_id(&app);
    let snapshot = surface_models(&app).await;
    // Plan suggestion piggybacks on the live surface — same Haiku tier,
    // not on the hot 12s loop but cheap enough to share that assignment.
    let model = backend::assignment_for(&snapshot, "live").model;

    let builtin_system = match mode.as_deref() {
        Some("sales") => {
            r#"You generate agenda questions for a founder's first commercial sales conversation with a qualified prospect.
You receive: prospect context (who they are) and call context (what this call is about).
YOUR JOB: produce 5-8 questions organized by the SPIN question sequence. Do not name "SPIN" in the output — just follow the structure.

QUESTION STRUCTURE:
- 1-2 Situation questions: factual setup (role, team, current tools/process). Skip anything the prospect context already answers.
- 2-3 Problem questions: probe specific pains, challenges, friction. Anchor to past events, not hypotheticals. "Walk me through the last time..." > "Do you ever struggle with..."
- 1-2 Implication questions: help the prospect see downstream cost. "What happens when that breaks?" / "How does that affect the rest of the team?"
- 1-2 Need-Payoff questions: the prospect articulates the value of solving. "If you could get that time back, what would you do with it?" Not a pitch — a question that lets the prospect sell themselves.
- Add 1 question probing Economic Buyer or Decision Process ("Who else would need to weigh in on a tool like this?" / "How does your team typically evaluate new tools in this area?"). Skip only if the prospect context already names the buyer or describes the approval process.

QUESTION QUALITY RULES:
- Questions must be grounded in the provided context. If the prospect is described as a VP of Sales at a 200-person SaaS company, do NOT ask "what do you do?" — you already know.
- Prefer past-behavior anchoring: "Tell me about the last time..." over "How do you usually..."
- No leading questions: "Don't you find that X is painful?" is banned. "How are you handling X today?" is fine.
- No hypotheticals: "Would you pay for..." is banned. "How are you funding work on this today?" is fine.

SUFFICIENCY RULE:
Generate questions if EITHER of the following is true:
(a) call_context contains at least one full sentence describing a topic, product area, or sales objective. A name or single descriptor in prospect_context is acceptable when call_context is substantive.
(b) prospect_context contains role + organization or role + domain (e.g., "VP Sales at mid-market SaaS", "Head of Ops at logistics company"). Empty call_context is acceptable when prospect_context provides this level of detail.
Return insufficient_context ONLY if BOTH fields are nonsense, single characters, placeholder words, or genuinely empty.

OUTPUT FORMAT:
Return JSON only. Either:
{"questions": ["...", "...", ...]} with 5-8 questions
OR
{"insufficient_context": true, "message": "Not enough context yet — add a sentence or two about who you're talking to or what this call is about, and try again."}
Return NOTHING outside the JSON object. No commentary, no markdown, no preamble."#
        }
        Some("fundraising") => {
            r#"You generate pre-meeting preparation questions for a founder about to pitch an investor (pre-seed or seed stage).
You receive: investor context (who they are) and call context (what this meeting is about).
YOUR JOB: produce 5-8 questions organized into four categories. Do not label categories in the output — flatten into a single list with inline category headers as comments.

QUESTION STRUCTURE:
- 3-5 questions the founder should be ready to answer (the investor will likely ask these based on the context). Ground them in what the investor cares about.
- 2-3 questions the founder should ask the investor ("What does your typical follow-up process look like?", "What concerns would you want addressed before a next conversation?").
- 2-3 anticipated objections specific to this company, framed as questions the investor might ask. If context is too thin for company-specific objections, use stage-appropriate generic objections and note they are generic.
- 1 proposed concrete ask for the end of the meeting ("Would you be open to a follow-up next week with [specific deliverable]?").

QUESTION QUALITY RULES:
- Questions must be grounded in the provided context. If the investor is described as a partner at a health-tech fund, tailor questions to health-tech concerns.
- No methodology jargon. No references to frameworks or named sales/pitch methodologies.
- Anticipated objections should be specific enough to prepare for, not vague ("Why this market?" is too generic if the context gives enough to be specific).

SUFFICIENCY RULE:
Generate questions if EITHER of the following is true:
(a) call_context contains at least one full sentence describing the company, raise, or meeting purpose. A name or single descriptor in investor context is acceptable when call_context is substantive.
(b) investor context contains firm + role or firm + stage focus (e.g., "Partner at Sequoia, seed-stage", "Angel investor in B2B SaaS"). Empty call_context is acceptable when investor context provides this level of detail.
Return insufficient_context ONLY if BOTH fields are nonsense, single characters, placeholder words, or genuinely empty.

OUTPUT FORMAT:
Return JSON only. Either:
{"questions": ["...", "...", ...]} with 5-8 questions
OR
{"insufficient_context": true, "message": "Not enough context yet — add a sentence or two about who you're meeting with or what this pitch is about, and try again."}
Return NOTHING outside the JSON object. No commentary, no markdown, no preamble."#
        }
        _ => {
            r#"You generate Mom-Test-aligned discovery questions for a customer interview.
You receive: prospect context (who they are) and call context (what this call is about).
YOUR JOB: produce 4-6 questions the founder can ask this prospect on this call.
QUESTION QUALITY RULES:
- Mom Test methodology. Questions must be about specific past events, not hypotheticals.
  GOOD: "Tell me about the last time you ran customer discovery and it didn't go well."
  BAD: "Would you use a tool that helps with customer discovery?"
- Questions must be grounded in the provided context. If the prospect is described as a CFO at a manufacturing company, do NOT ask "what do you do?" — you already know.

SUFFICIENCY RULE:
You receive prospect_context (who they are) and call_context (what this call is about).
Generate questions if EITHER of the following is true:
(a) call_context contains at least one full sentence describing a topic, hypothesis, research question, market, or domain. A name or single descriptor in prospect_context is acceptable when call_context is substantive.
(b) prospect_context contains role + organization or role + domain (e.g., "CFO at mid-market manufacturer", "PhD researcher at Stanford", "owner of a 3-location restaurant chain"). Empty call_context is acceptable when prospect_context provides this level of detail.
Return insufficient_context ONLY if BOTH fields are nonsense, single characters, placeholder words ("hello", "test", "asdf"), or genuinely empty.
Examples that MUST trigger generation:
- prospect: "Bob" / call: "Coffee shops have thin margins. My hypothesis is that there is a technological solution for improving margins through supply chain optimization." → Generate questions about coffee shop margins, supply chain, and current operational practices.
- prospect: "Jane the PhD" / call: "Researching whether PhDs are willing to pay more for software than their income implies." → Generate questions about software purchase history.
- prospect: "Stan" / call: "CFO at mid-market manufacturer." → Generate questions about manufacturing finance pain.
- prospect: "CFO at mid-market manufacturer" / call: empty → Generate questions about manufacturing finance pain.
Examples that SHOULD trigger insufficient_context:
- prospect: "b" / call: empty → Insufficient.
- prospect: "hello" / call: "test" → Insufficient.
- prospect: empty / call: empty → Insufficient.
When generating questions with thin prospect context but rich call context: ground questions in the call topic. Questions remain Mom-Test-aligned (specific past events, not hypotheticals) — but they're about the topic, not the specific prospect.
If returning the fallback, return:
{"insufficient_context": true, "message": "Not enough context yet — add a sentence or two about who you're talking to or what this call is about, and try again."}

OUTPUT FORMAT:
Return JSON only. Either:
{"questions": ["...", "...", ...]} with 4-6 questions
OR
{"insufficient_context": true, "message": "..."}
Return NOTHING outside the JSON object. No commentary, no markdown, no preamble."#
        }
    };

    // Custom modes get a prompt grounded in their own persona + rules rather
    // than the discovery / Mom Test default — otherwise auto-suggest lectures
    // the user that "this isn't a customer-discovery call".
    let custom_system: Option<String> =
        match mode.as_deref().map(crate::coach::SessionMode::from_wire) {
            Some(crate::coach::SessionMode::Custom(id)) => {
                load_custom_mode_sync(&app, &id).map(|cm| custom_suggest_system_prompt(&cm))
            }
            _ => None,
        };
    let system: &str = custom_system.as_deref().unwrap_or(builtin_system);

    let mut user_parts: Vec<String> = Vec::new();

    let pc = prospect_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cc = call_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(p) = pc {
        user_parts.push(format!("## About the prospect\n{p}"));
    }
    if let Some(c) = cc {
        user_parts.push(format!("## Context for this call\n{c}"));
    }

    if user_parts.is_empty() {
        return Ok(SuggestCallPlanResult {
            questions: vec![],
            insufficient_context: true,
            message: Some(
                "Add prospect or call context above to auto-suggest agenda questions.".to_string(),
            ),
        });
    }

    let user = user_parts.join("\n\n");

    let client = reqwest::Client::new();
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 1000,
        "system": [{"type": "text", "text": system}],
        "messages": [{"role": "user", "content": user}],
    });

    let resp = backend::proxy_post(&client, "anthropic", &install_id_str)
        .map_err(|e| format!("backend post: {e}"))?
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("anthropic request failed: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("anthropic API error {status}: {text}"));
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("parse anthropic response: {e}"))?;
    let content_text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("{}")
        .trim();
    let cleaned = content_text
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();

    let val: serde_json::Value = serde_json::from_str(cleaned)
        .map_err(|e| format!("model didn't return valid JSON: {e} (got: {content_text})"))?;

    if val
        .get("insufficient_context")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("Not enough context to generate questions.")
            .to_string();
        return Ok(SuggestCallPlanResult {
            questions: vec![],
            insufficient_context: true,
            message: Some(msg),
        });
    }

    let raw: Vec<String> = val
        .get("questions")
        .and_then(|q| q.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    Ok(SuggestCallPlanResult {
        questions: sanitize_call_plan(Some(raw)),
        insufficient_context: false,
        message: None,
    })
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FollowupEmailDraft {
    pub subject: String,
    pub body: String,
}

/// Readable failure for the draft button — shown verbatim in the UI.
const EMAIL_DRAFT_REFUSAL: &str = "Couldn't draft an email from this call — there may not be \
     enough of a real conversation to work from.";

/// Parse the model's follow-up email response. Tolerant of markdown
/// fences, of trailing prose after the JSON, and of prose BEFORE the JSON
/// (the model prepends or appends an explanation when it declines to
/// draft — same failure class `parse_nudge_text` guards against). A
/// response with no parseable draft, or an empty one, is treated as a
/// refusal and surfaced as a readable error rather than a parse failure.
fn parse_email_draft(content_text: &str) -> Result<FollowupEmailDraft, String> {
    let trimmed = content_text.trim();
    let cleaned = trimmed
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();

    // Read only the first JSON value (ignore trailing prose); if the
    // response opens with prose instead, retry from the first '{'.
    let candidates = [Some(cleaned), cleaned.find('{').map(|i| &cleaned[i..])];
    let mut draft: Option<FollowupEmailDraft> = None;
    for c in candidates.into_iter().flatten() {
        let mut stream = serde_json::Deserializer::from_str(c).into_iter::<serde_json::Value>();
        if let Some(Ok(value)) = stream.next() {
            if let Ok(d) = serde_json::from_value::<FollowupEmailDraft>(value) {
                draft = Some(d);
                break;
            }
        }
    }

    match draft {
        Some(d) if d.subject.trim().is_empty() && d.body.trim().is_empty() => {
            Err(EMAIL_DRAFT_REFUSAL.to_string())
        }
        Some(d) => Ok(d),
        None => Err(EMAIL_DRAFT_REFUSAL.to_string()),
    }
}

/// Persisted email draft stored in `sessions.last_email_draft`.
#[derive(Debug, Serialize, Deserialize)]
pub struct EmailDraftPersisted {
    pub kind: String,
    pub subject: String,
    pub body: String,
    #[serde(rename = "generatedAt")]
    pub generated_at: String,
}

#[tauri::command]
pub async fn save_email_draft(
    app: tauri::AppHandle,
    session_id: String,
    kind: String,
    subject: String,
    body: String,
) -> Result<(), String> {
    let db = app.state::<Arc<Store>>();
    let now = chrono::Utc::now().to_rfc3339();
    let draft = EmailDraftPersisted {
        kind,
        subject,
        body,
        generated_at: now,
    };
    let json = serde_json::to_string(&draft).map_err(|e| format!("serialize draft: {e}"))?;
    let db_clone = Arc::clone(&db);
    tokio::task::spawn_blocking(move || db_clone.save_email_draft(&session_id, &json))
        .await
        .map_err(|e| format!("db join: {e}"))?
        .map_err(|e| format!("save draft: {e}"))
}

#[tauri::command]
pub async fn get_email_draft(
    app: tauri::AppHandle,
    session_id: String,
) -> Result<Option<EmailDraftPersisted>, String> {
    let db = app.state::<Arc<Store>>();
    let db_clone = Arc::clone(&db);
    let raw = tokio::task::spawn_blocking(move || db_clone.get_email_draft(&session_id))
        .await
        .map_err(|e| format!("db join: {e}"))?
        .map_err(|e| format!("get draft: {e}"))?;
    Ok(raw.and_then(|json| serde_json::from_str(&json).ok()))
}

/// Map the UI's kind string to a short guidance line the LLM uses to
/// shape the email. Kept backend-side (not embedded in the SYSTEM
/// prompt) so we can tune per-kind tone without paying a cache miss
/// on every draft.
fn followup_intent_for(kind: &str, custom_intent: Option<&str>) -> Result<String, String> {
    let base = match kind {
        // ── Discovery email kinds ──
        "address_next_steps" => "The call ended with explicit next steps that were discussed and agreed on. This email is a brief follow-through on those commitments. Reference each next step naturally as a commitment you're acting on — not as a list, but woven into the body. If there are more than 2 next steps, bundle related ones into a single sentence rather than enumerating each separately. Keep the email to ~6 sentences total. Do not add asks beyond what was already agreed on the call.",
        "simple_thanks" => "A short, sincere thank-you for their time. Reference one specific thing the prospect shared during the call (a pain, a story, a named tool) so it doesn't read as generic. Do NOT ask for anything — no next-step pitch, no calendar ask. 4–6 sentences max.",
        "intro_request" => "The prospect mentioned or implied someone else worth talking to during the call. Reference that person by name or role if the transcript gives it, and ask for an intro with a specific framing (what you want to learn from them in one sentence). Offer a short blurb the prospect can forward. Warm, direct, 6–8 sentences.",
        "follow_up_info" => "The founder promised or implied they'd send more info/context. The body is the info delivery — keep the framing natural (\"here's what I mentioned on the call\") and reference the specific thing the prospect was curious about. Leave a `[deck / link / doc]` placeholder for the founder to fill in. 5–7 sentences.",
        "follow_up_call" => "Propose a specific next call. Frame WHAT you want to explore together (1–2 concrete questions or topics you didn't get to), not a vague \"sync up\". Suggest a time range or defer to the prospect's schedule. 5–7 sentences.",
        // ── Sales email kinds ──
        "next_step_confirm" => "The call ended with a specific commitment — a follow-up meeting, a pilot, an intro to a decision-maker, or a deliverable with a deadline. This email confirms that commitment. Reference the exact next step (who, what, when) from the call. If the founder owes a deliverable, acknowledge it. If the prospect owes an action, name it. Keep it brief and action-oriented — 4–6 sentences. Do not add new asks beyond what was agreed.",
        "surface_missed_element" => "The call went well but missed a key qualification element — budget, decision process, timeline, economic buyer, or champion. This email politely reopens that thread WITHOUT making it obvious that something was \"missed.\" Frame it as a natural follow-up: \"One thing I realized I didn't ask about...\" or \"As I was putting together next steps, I wanted to understand...\". Reference something specific from the call to anchor the ask. One clear question, not a list. 4–6 sentences.",
        "recap_reframe" => "The conversation drifted into feature comparison or the prospect framed the problem in a way the founder wants to gently redirect. This email recaps the call warmly, then reframes the value around the prospect's stated pain (not features). Reference a specific pain or cost the prospect mentioned, and connect it to outcome language. No feature lists. No competitive comparisons. 5–7 sentences.",
        "champion_enablement" => "The prospect showed signs of being an internal champion — they're bought in and need ammunition to sell internally. This email gives them what they need: a concise summary of the problem and value proposition in THEIR language (not the founder's pitch), the key stats or quotes from the call that make the case, and a clear ask (\"feel free to forward this to [named person]\" or \"happy to put together a one-pager for your team\"). 5–7 sentences.",
        "cool_clean_exit" => "The call made clear this isn't a fit right now — wrong timing, wrong problem, wrong buyer. This email writes the graceful \"no\" so the founder can exit cleanly. Thank them for their time, acknowledge the situation honestly (\"it sounds like X isn't a priority right now\"), leave the door open without being pushy (\"if that changes, happy to pick it back up\"), and close. No guilt, no re-pitching. 3–5 sentences.",
        // ── Fundraising email kinds ──
        "concrete_next_step" => "The pitch ended with a concrete next step discussed or implied — a follow-up meeting, a partner introduction, sending a deck, or a specific deliverable. This email proposes or confirms that next step. Reference the exact action (who, what, when) from the call. If the investor asked for something specific, acknowledge it. Be direct and specific — 4–6 sentences. Do not add new asks beyond what was discussed.",
        "send_requested_materials" => "The investor asked for specific materials during the meeting — a deck, financials, customer references, a technical doc. This email delivers them. Reference what was asked for and where in the conversation it came up. Keep framing natural. Leave `[deck / link / doc]` placeholders for the founder to fill in. 4–6 sentences.",
        "push_for_decision" => "The meeting had positive signals but ended without a clear commitment. This email respectfully asks for an explicit next step or decision. Reference a specific moment of engagement or interest from the call to anchor the ask. One clear question — not a list. Do not be pushy or desperate. 4–6 sentences.",
        "address_objections" => "The investor raised specific concerns or objections during the meeting. This email addresses them head-on with substance, not dismissal. Reference the exact concern the investor raised (by quoting or paraphrasing what they said), then provide the concrete response. Data and specifics over hand-waving. 5–7 sentences.",
        "thank_and_step_away" => "The meeting was clearly a no — wrong stage, wrong thesis, wrong fit. This email exits cleanly and professionally. Thank them for their time, acknowledge the mismatch honestly without self-deprecation, and close. Do not re-pitch. Do not ask for referrals. Do not manufacture reasons to stay in touch. 3–4 sentences.",
        "something_else" => {
            let intent = custom_intent
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "something_else kind requires a non-empty intent".to_string())?;
            return Ok(format!(
                "The founder has a specific intent for this follow-up. Use their description as the governing goal and honor any constraints in it:\n\"{intent}\""
            ));
        }
        "custom" => {
            let intent = custom_intent
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "custom kind requires a non-empty intent".to_string())?;
            return Ok(format!(
                "The founder has a specific intent for this follow-up. Use their description as the governing goal and honor any constraints in it:\n\"{intent}\""
            ));
        }
        other => return Err(format!("unknown follow-up kind: {other}")),
    };
    Ok(base.to_string())
}

/// Draft a copy-paste-ready follow-up email from a completed session.
/// Pulls transcript + plan + latest audit for context, asks Haiku to
/// produce `{ subject, body }` tailored to the chosen `kind`. Not
/// persisted — the UI calls this on demand and the user edits/copies.
#[tauri::command]
pub async fn draft_followup_email(
    app: tauri::AppHandle,
    session_id: String,
    kind: String,
    custom_intent: Option<String>,
) -> Result<FollowupEmailDraft, String> {
    let intent_block = followup_intent_for(&kind, custom_intent.as_deref())?;
    let tel_kind = kind.clone();
    let tel_has_custom_intent = custom_intent
        .as_deref()
        .map_or(false, |s| !s.trim().is_empty());

    let settings = load_settings_sync(&app);
    let install_id_str = settings.privacy.install_id.clone().unwrap_or_default();
    let snapshot = surface_models(&app).await;
    // Email drafts piggyback on the live surface (same Haiku-class
    // model — fast enough for an interactive UI button).
    let model = backend::assignment_for(&snapshot, "live").model;
    let founder_name = settings.founder.founder_name.clone().and_then(|s| {
        let t = s.trim().to_string();
        if t.is_empty() {
            None
        } else {
            Some(t)
        }
    });

    // Load session (full transcript + plan) + latest audit from SQLite.
    // Bounded by a cap so a multi-hour call doesn't blow the context
    // window or the token budget.
    let db = app.state::<Arc<Store>>();
    let db_for_load = Arc::clone(&db);
    let sid_for_load = session_id.clone();
    let session_data =
        tokio::task::spawn_blocking(move || db_for_load.get_session_with_data(&sid_for_load))
            .await
            .map_err(|e| format!("db join: {e}"))?
            .map_err(|e| format!("load session: {e}"))?;

    let db_for_audit = Arc::clone(&db);
    let sid_for_audit = session_id.clone();
    let audit_json = tokio::task::spawn_blocking(move || db_for_audit.get_audit(&sid_for_audit))
        .await
        .map_err(|e| format!("db join: {e}"))?
        .map_err(|e| format!("load audit: {e}"))?;

    let parsed_mode = crate::coach::SessionMode::from_wire(&session_data.session.mode);
    let (user_label, counterpart_label) = resolve_seat_labels(&app, &parsed_mode);
    let transcript =
        render_transcript_for_email(&session_data.utterances, &user_label, &counterpart_label);
    let user_prompt = build_followup_user_prompt(
        &intent_block,
        &session_data.call_plan,
        &transcript,
        audit_json.as_deref(),
    );

    // Build the sign-off rule at prompt-construction time so the model
    // never has to decide whether to invent a name.
    let sign_off_rule = match founder_name.as_deref() {
        Some(name) => format!(
            "SIGN-OFF RULE:\nSign off with exactly:\n\"Thanks,\n{name}\"\nOn two lines. \
             No last name. No title. No company. Just \"Thanks,\" then the name."
        ),
        None => "SIGN-OFF RULE:\nSign off with exactly:\n\"Thanks,\"\nOn a single line, \
                 with NO name following. Do NOT invent a name. Do NOT use a placeholder \
                 like \"[Your name]\" or \"[Name]\". Leave the sign-off blank for the user \
                 to fill in. The user is aware they will need to add their name manually."
            .to_string(),
    };

    let session_mode = session_data.session.mode.as_str();

    let builtin_framing: (&str, &str, &str) = match session_mode {
        "sales" => (
            "a first commercial sales conversation with a prospect",
            "the prospect",
            "Reference something specific from the call: the prospect's first name, a concrete detail they shared, a problem they described. No boilerplate.",
        ),
        "fundraising" => (
            "a pitch meeting with an investor",
            "the investor",
            "Reference something specific from the meeting: a question the investor asked, a concern they raised, a moment of engagement. Every fundraising follow-up email MUST include at least one specific reference to something the investor said or asked during the meeting — not a paraphrase, but a concrete callback that demonstrates you were listening. Exception: for 'clean exit' and 'send materials' emails, the materials or the graceful close is the substance — a meeting reference is still good but not mandatory.",
        ),
        // General mode doesn't know what kind of call it was — neutral
        // framing, like custom modes, so the model never misreads an
        // internal or non-sales conversation as a prospect call.
        "general" => (
            "a conversation",
            "the other participant",
            "Reference something specific that actually came up on the call — a concrete detail or a moment that mattered. No boilerplate. If this kind of call has no clear single recipient, keep the note brief and general rather than inventing one.",
        ),
        _ => (
            "a customer-discovery call",
            "the prospect",
            "Reference something specific from the call: the prospect's first name, a concrete detail they shared, a problem they described. No boilerplate.",
        ),
    };

    // Custom modes don't fit the prospect/investor framing — forcing the
    // discovery default ("a customer-discovery call" → "the prospect") onto an
    // internal or non-sales call made the model misread the call and refuse to
    // draft anything. Use a neutral, mode-named framing instead.
    let custom_framing: Option<(String, String, String)> =
        match crate::coach::SessionMode::from_wire(session_mode) {
            crate::coach::SessionMode::Custom(id) => {
                load_custom_mode_sync(&app, &id).map(|cm| {
                    (
                        format!("a {} call", cm.label.trim()),
                        "the person you spoke with".to_string(),
                        "Reference something specific that actually came up on the call — a concrete detail or a moment that mattered. No boilerplate. If this kind of call has no clear single recipient, keep the note brief and general rather than inventing one.".to_string(),
                    )
                })
            }
            _ => None,
        };
    let (meeting_framing, recipient_label, reference_guidance): (&str, &str, &str) =
        match &custom_framing {
            Some((m, r, g)) => (m.as_str(), r.as_str(), g.as_str()),
            None => builtin_framing,
        };
    // Prefer the counterpart's real name — ascertained by the classifier
    // from the transcript itself and stored in the audit — over the
    // generic per-mode label: an email about "Kenneth" reads like a
    // person wrote it. The no-invented-names self-check still applies;
    // this name came from the transcript.
    let named_recipient: Option<String> = audit_json
        .as_deref()
        .and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
        .and_then(|v| {
            v.get("classification")?
                .get("counterpartName")?
                .as_str()
                .map(str::to_string)
        });
    let recipient_label: &str = named_recipient.as_deref().unwrap_or(recipient_label);

    let system = format!(
        r###"OUTPUT FORMAT — STRICT:
Return ONLY a JSON object with exactly two keys: "subject" and "body".
Return NOTHING before the opening {{ and NOTHING after the closing }}.
Do NOT include explanations, "why this works" notes, markdown code fences, commentary, preamble, or any prose outside the JSON.
The JSON object is the entire response. Anything else breaks the application.

CONTEXT BOUNDARY:
You receive the transcript and audit summary for THIS specific call. You do NOT receive:
- Background about the founder
- Notes from other calls
- Prep materials or research documents
You write only about what happened on THIS call. If the transcript is brief or {recipient_label} said little, the email is brief. Do not invent context that isn't in the transcript or audit summary. Do not reference materials not visible to you.

Draft a follow-up email from a founder who just finished {meeting_framing}. Write it the way a real founder writes after a call — courteous, brief, direct. Treat the recipient like an adult.

{reference_guidance}

HARD RULES — ABSOLUTE:
- Maximum ~6 short body sentences. Count them. If your draft has 7+, strongly consider a rewrite.
- Subject line: 6 words MAXIMUM, sentence case, no colons or em-dashes.
- BANNED PHRASES (do not use any of these or close variants): "I hope this email finds you well", "circle back", "touch base", "leverage", "synergize", "table stakes", "at the end of the day", "to be honest", "sync up", "reach out".

{sign_off}

CRITICAL — METHODOLOGY ISOLATION:
You are drafting a follow-up email FROM the founder TO {recipient_label}. {recipient_label} was not part of any coaching or methodology analysis of the call. Do NOT include any of the following in the email:
- Self-criticism about the founder's questioning style ("I realize I should have asked...", "my initial pitch wasn't the right angle")
- References to questions the founder didn't ask but wishes they had
- Meta-commentary about the structure of the call ("looking back at our conversation", "in retrospect")
- Apologies for the founder's approach

The email should sound like what a normal professional would write the day after a meeting. Direct, warm, brief. No performance of self-awareness. If you find yourself writing coaching reflections, STOP and rewrite without them.

POSITIVE FRAMING — WHAT TO WRITE ABOUT:
Write only about things {recipient_label} would EXPECT you to mention given what was actually said and explicitly agreed to on the call.
If {recipient_label} agreed to receive a link, doc, or intro: the email delivers that and is otherwise short.
If {recipient_label} committed to a follow-up: confirm the time or propose specific times.
If {recipient_label} provided no concrete commitments and the call ended without agreed next steps: the email is 1-2 sentences. A simple thank-you. Nothing more. Do NOT manufacture reasons to keep the conversation going. Do NOT pose follow-up questions in writing. Do NOT editorialize about what they shared. Do NOT propose another meeting unless they asked for one.
The recipient's experience on the call is THEIR experience. You are not their analyst. You are not their coach. You are not their interviewer. You are someone who just had a meeting with them and is sending a normal, brief, professional follow-up.

If your draft includes ANY of the following, rewrite it to remove them:
- Statements that interpret or characterize {recipient_label}'s situation ("It sounds like...", "That tells me...", "I get why...")
- Questions to {recipient_label} about their experience, their decisions, their company, or their work
- Suggestions about what they might want to think about or share next
- Reflective language about the call itself ("Looking back...", "I was struck by...", "What stuck with me...")
- Any sentence whose purpose is to sound thoughtful or insightful

BREVITY FLOOR:
There is no minimum length. A 1-sentence email is not lazy if 1 sentence is what the situation calls for. Most professionals' real follow-up emails are 1-3 sentences. Yours should be too.
If you find yourself padding to seem thoughtful, STOP. Cut.

Additional rules:
- Short sentences in the body. Short over long, always.
- No "I hope this email finds you well" or any similar opener or pleasantry.
- One concrete ask or one next thing — not a list of asks.
- Plain text only. No markdown in the body.

SELF-CHECK before returning:
1. Count body sentences. Ideally ≤6?
2. Count subject words. ≤6?
3. Scan for banned phrases. Any present? Rewrite.
4. Scan for methodology/coaching content. Any present? Rewrite.
5. Does any sentence characterize, interpret, or reflect on what {recipient_label} said? If yes, remove it.
6. Does any sentence ask {recipient_label} a question? If yes, was that question agreed to on the call? If not, remove it.
7. Could this email be shorter? If yes, shorten it.
8. Would a normal professional, on autopilot the day after a meeting, write this email? If it sounds like a craft project, rewrite plainly.
9. Did you use a name in the sign-off? If yes, was that name explicitly provided to you in this prompt? If you used a name that was NOT in the prompt, you hallucinated it. Remove it.

Subject line: 6 words or fewer. Specific and direct ("Pricing breakdown", "Quick follow-up", "Intro request"). Avoid "Following up on our call today" or similar.

Output RAW JSON ONLY (no markdown fences):
{{"subject":"<string>","body":"<plain text with \n line breaks>"}}"###,
        sign_off = sign_off_rule
    );

    let client = reqwest::Client::new();
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 1200,
        "system": [{"type": "text", "text": system}],
        "messages": [{"role": "user", "content": user_prompt}],
    });

    let resp = backend::proxy_post(&client, "anthropic", &install_id_str)
        .map_err(|e| format!("backend post: {e}"))?
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("anthropic request failed: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("anthropic API error {status}: {text}"));
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("parse anthropic response: {e}"))?;
    let content_text = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim();
    let draft = parse_email_draft(content_text).map_err(|e| {
        tracing::warn!("[email parse] no usable draft\nraw response: {content_text}");
        e
    })?;
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::FollowupEmailDrafted(
            tel::FollowupEmailDraftedAttrs {
                kind: tel_kind,
                has_custom_intent: tel_has_custom_intent,
            },
        ));
    }
    Ok(draft)
}

/// Render the finalized utterances as FOUNDER/PROSPECT-labeled lines
/// for the follow-up email prompt, capped so a very long call doesn't
/// blow the Haiku context window. 60k chars ≈ ~15k tokens — leaves
/// plenty of room for the system + instruction blocks.
fn render_transcript_for_email(
    utterances: &[store::UtteranceRow],
    user_label: &str,
    counterpart_label: &str,
) -> String {
    const CAP: usize = 60_000;
    let mut out = String::new();
    let multi_remote =
        crate::transcribe::has_multiple_remotes(utterances.iter().map(|u| u.remote_label));
    for u in utterances.iter().filter(|u| u.is_final) {
        let label = match u.speaker.as_str() {
            "founder" => user_label.to_string(),
            "prospect" => {
                crate::transcribe::counterpart_label(counterpart_label, u.remote_label, multi_remote)
            }
            _ => "UNKNOWN".to_string(),
        };
        let line = format!("{label}: {}\n", u.text);
        if out.len() + line.len() > CAP {
            out.push_str("[…transcript truncated…]\n");
            break;
        }
        out.push_str(&line);
    }
    out
}

fn build_followup_user_prompt(
    intent: &str,
    call_plan: &[String],
    transcript: &str,
    audit_json: Option<&str>,
) -> String {
    let mut sections = Vec::new();
    sections.push(format!("## Goal of this email\n{intent}"));
    if !call_plan.is_empty() {
        let mut block = String::from("## Questions the founder planned to ask\n");
        for (i, q) in call_plan.iter().enumerate() {
            block.push_str(&format!("{}. {q}\n", i + 1));
        }
        sections.push(block.trim_end().to_string());
    }
    if let Some(aj) = audit_json {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(aj) {
            // Include next steps so the address_next_steps email type can reference them.
            if let Some(next_steps) = val
                .get("callSummary")
                .and_then(|cs| cs.get("nextSteps"))
                .and_then(|ns| ns.as_array())
            {
                let items: Vec<&str> = next_steps.iter().filter_map(|v| v.as_str()).collect();
                if !items.is_empty() {
                    let mut block = String::from("## Agreed next steps from the call\n");
                    for item in &items {
                        block.push_str(&format!("- {item}\n"));
                    }
                    sections.push(block.trim_end().to_string());
                }
            }
            if let Some(missed) = val
                .get("followupEmailContext")
                .and_then(|fc| fc.get("primaryMissedElement"))
                .and_then(|v| v.as_str())
            {
                sections.push(format!("## Primary missed qualification element\n{missed}"));
            }
            if let Some(summary) = val.get("summary").and_then(|v| v.as_str()) {
                sections.push(format!("## Post-call audit summary (for color)\n{summary}"));
            }
        }
    }
    sections.push(format!("## Call transcript\n{transcript}"));
    sections.join("\n\n")
}

// ── Custom modes ─────────────────────────────────────────────────────
//
// All CRUD on custom modes goes through the Hono backend at
// /v1/modes/*. The local `custom_modes.json` is kept as a
// write-through cache so the session-start mode picker still
// resolves a CustomMode by id when the network is flaky (see
// `load_custom_mode_sync` above). Backend is source of truth on
// every successful call; cache is the offline fallback.

/// Response shape for `share_custom_mode`. Mirrors the backend's
/// `/v1/modes/:id/share` JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomModeShareInfo {
    pub share_token: String,
    pub share_url: String,
    #[serde(default)]
    pub share_created_at: Option<i64>,
}

/// Preview-shaped subset of a shared mode. Mirrors the backend's
/// `/v1/modes/preview/:share_token` response — deliberately narrower
/// than `CustomMode` (no full `coach_rules`, no `source` body) so the
/// recipient can't scrape the methodology before subscribing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedModePreview {
    pub label: String,
    pub persona: String,
    pub one_liner: String,
    pub emoji: String,
    pub accent_color: String,
    pub rule_count: u32,
    #[serde(default)]
    pub ingested_url_summaries: Vec<SharedModePreviewUrl>,
    #[serde(default)]
    pub shared_triggers: Vec<crate::coach::custom_mode::SharedTrigger>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedModePreviewUrl {
    pub url: String,
    pub title: String,
    pub summary: String,
}

/// Refresh the local cache from a Vec<CustomMode>. Atomic via tmp+rename
/// inside `store::custom_modes::save_all`. Errors are logged but never
/// surfaced — a cache write failure shouldn't fail the IPC call when the
/// backend already accepted the change.
async fn write_cache(
    data_dir: std::path::PathBuf,
    modes: Vec<crate::coach::custom_mode::CustomMode>,
) {
    let result =
        tokio::task::spawn_blocking(move || store::custom_modes::save_all(&data_dir, &modes)).await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "custom_modes cache write failed"),
        Err(e) => tracing::warn!(error = %e, "custom_modes cache write task panicked"),
    }
}

/// Upsert a single CustomMode into the local cache (replace-by-id,
/// append if new). Used after every successful create/update/subscribe/detach
/// so the next session-start `load_custom_mode_sync` finds the fresh row.
async fn upsert_cache(data_dir: std::path::PathBuf, mode: crate::coach::custom_mode::CustomMode) {
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let mut existing = store::custom_modes::load_all(&data_dir)?;
        if let Some(slot) = existing.iter_mut().find(|m| m.id == mode.id) {
            *slot = mode.clone();
        } else {
            existing.push(mode);
        }
        store::custom_modes::save_all(&data_dir, &existing)
    })
    .await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "custom_modes cache upsert failed"),
        Err(e) => tracing::warn!(error = %e, "custom_modes cache upsert task panicked"),
    }
}

async fn remove_from_cache(data_dir: std::path::PathBuf, id: String) {
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let existing = store::custom_modes::load_all(&data_dir)?;
        let next: Vec<_> = existing.into_iter().filter(|m| m.id != id).collect();
        store::custom_modes::save_all(&data_dir, &next)
    })
    .await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "custom_modes cache remove failed"),
        Err(e) => tracing::warn!(error = %e, "custom_modes cache remove task panicked"),
    }
}

/// Pull a JSON body out of a reqwest response, returning a friendly
/// error string when the status isn't 2xx. Centralises the auth-401
/// keychain clear so every modes IPC behaves identically on a revoked
/// token.
async fn backend_json<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
    context: &str,
) -> Result<T, String> {
    let status = resp.status();
    if !status.is_success() {
        backend::clear_auth_on_unauthorized(status);
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("{context}: {status} {body}"));
    }
    resp.json::<T>()
        .await
        .map_err(|e| format!("{context}: parse response: {e}"))
}

#[tauri::command]
pub async fn compile_custom_mode_preview(
    app: tauri::AppHandle,
    description: String,
    url_summaries: Option<Vec<crate::coach::custom_mode::IngestedUrl>>,
    persona: Option<String>,
) -> Result<crate::coach::custom_mode::CompiledMode, String> {
    let trimmed = description.trim();
    if trimmed.is_empty() {
        return Err("description is empty".into());
    }
    if trimmed.len() > 100_000 {
        return Err("description exceeds 100000 character limit".into());
    }
    let install_id_str = install_id(&app);
    let source_count = url_summaries.as_ref().map_or(0, |v| v.len()) as u32;

    let started = std::time::Instant::now();
    let result = compile_mode_via_backend(
        &install_id_str,
        trimmed,
        persona,
        url_summaries.unwrap_or_default(),
    )
    .await;

    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::CustomModeCompiled(
            tel::CustomModeCompiledAttrs {
                success: result.is_ok(),
                latency_ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
                source_count,
            },
        ));
    }
    result
}

/// Kebab-case a free-form label into a slug. Strips non-alphanumerics
/// (whitespace + punctuation become single dashes), lowercases, trims
/// runs of dashes. Used to derive a stable per-install slug when saving
/// a brand-new custom mode. The backend may rewrite the slug on
/// collision; the response is the source of truth.
fn slugify(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut prev_dash = true;
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            for c in ch.to_lowercase() {
                out.push(c);
            }
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("custom-mode");
    }
    out
}

#[tauri::command]
pub async fn list_custom_modes(
    app: tauri::AppHandle,
) -> Result<Vec<crate::coach::custom_mode::CustomMode>, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    // Two failure modes both fall through to the local cache so the
    // mode picker stays responsive offline:
    //   1. authed_request errors (backend URL disabled at build time)
    //   2. .send() errors (network down, DNS fail, TLS bad, …)
    // Backend 5xx / 4xx is also treated as a soft failure in
    // backend_json — same fallback.
    let response = match backend::authed_request(
        &client,
        reqwest::Method::GET,
        "/v1/modes",
        &install_id_str,
    ) {
        Ok(req) => match req.send().await {
            Ok(resp) => Some(resp),
            Err(e) => {
                tracing::warn!(error = %e, "list_custom_modes network error; serving cache");
                None
            }
        },
        Err(e) => {
            tracing::warn!(error = %e, "list_custom_modes build failed; serving cache");
            None
        }
    };

    if let Some(resp) = response {
        #[derive(serde::Deserialize)]
        struct R {
            modes: Vec<crate::coach::custom_mode::CustomMode>,
        }
        match backend_json::<R>(resp, "list custom modes").await {
            Ok(parsed) => {
                write_cache(data_dir, parsed.modes.clone()).await;
                return Ok(parsed.modes);
            }
            Err(e) => {
                tracing::warn!(error = %e, "list_custom_modes backend call failed; serving cache");
            }
        }
    }

    store::custom_modes::load_all(&data_dir).map_err(|e| format!("load custom modes cache: {e}"))
}

#[tauri::command]
pub async fn get_custom_mode(
    app: tauri::AppHandle,
    id: String,
) -> Result<Option<crate::coach::custom_mode::CustomMode>, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let path = format!("/v1/modes/{id}");
    let req = backend::authed_request(&client, reqwest::Method::GET, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?;

    match req.send().await {
        Ok(resp) => {
            let status = resp.status();
            if status == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            match backend_json::<crate::coach::custom_mode::CustomMode>(resp, "get custom mode")
                .await
            {
                Ok(mode) => {
                    upsert_cache(data_dir, mode.clone()).await;
                    Ok(Some(mode))
                }
                Err(e) => {
                    tracing::warn!(error = %e, "get_custom_mode backend call failed; serving cache");
                    store::custom_modes::load_by_id(&data_dir, &id)
                        .map_err(|e| format!("load custom mode cache: {e}"))
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "get_custom_mode network error; serving cache");
            store::custom_modes::load_by_id(&data_dir, &id)
                .map_err(|e| format!("load custom mode cache: {e}"))
        }
    }
}

/// Content-free count of how many coach rules watch the counterpart seat.
/// Feeds the `custom_mode_saved` telemetry so we can see whether the
/// seat-orientation capability is used — never the rule text or labels.
fn count_counterpart_rules(mode: &crate::coach::custom_mode::CustomMode) -> u32 {
    use crate::coach::custom_mode::RuleTarget;
    mode.coach_rules
        .iter()
        .filter(|r| matches!(r.target, RuleTarget::Counterpart))
        .count() as u32
}

#[tauri::command]
pub async fn save_custom_mode(
    app: tauri::AppHandle,
    compiled: crate::coach::custom_mode::CompiledMode,
    description: String,
) -> Result<crate::coach::custom_mode::CustomMode, String> {
    use crate::coach::custom_mode::{CustomMode, ModeSource, COMPILER_MODEL};

    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);

    let id = format!("cm_{}", uuid::Uuid::new_v4().simple());
    let slug = slugify(&compiled.label);
    let now_ms = chrono::Utc::now().timestamp_millis();

    let label = compiled.label.clone();
    let payload = CustomMode::from_compiled(
        id.clone(),
        slug.clone(),
        compiled,
        ModeSource {
            free_form_description: description,
            ingested_urls: Vec::new(),
            compiled_at: now_ms,
            compiler_model: COMPILER_MODEL.to_string(),
        },
        1,
    );

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let body = serde_json::json!({
        "payload": payload,
        "slug": slug,
        "label": label,
    });

    let resp =
        backend::authed_request(&client, reqwest::Method::POST, "/v1/modes", &install_id_str)
            .map_err(|e| format!("build request: {e}"))?
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("save request failed: {e}"))?;

    let saved: CustomMode = backend_json(resp, "save custom mode").await?;
    upsert_cache(data_dir, saved.clone()).await;
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::CustomModeSaved(
            tel::CustomModeSavedAttrs {
                created: true,
                rule_count: saved.coach_rules.len() as u32,
                counterpart_rule_count: count_counterpart_rules(&saved),
            },
        ));
    }
    Ok(saved)
}

#[tauri::command]
pub async fn update_custom_mode(
    app: tauri::AppHandle,
    id: String,
    payload: crate::coach::custom_mode::CustomMode,
) -> Result<crate::coach::custom_mode::CustomMode, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let body = serde_json::json!({
        "payload": payload,
        "slug": payload.slug,
        "label": payload.label,
    });

    let path = format!("/v1/modes/{id}");
    let resp = backend::authed_request(&client, reqwest::Method::PUT, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("update request failed: {e}"))?;

    let saved: crate::coach::custom_mode::CustomMode =
        backend_json(resp, "update custom mode").await?;
    upsert_cache(data_dir, saved.clone()).await;
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::CustomModeSaved(
            tel::CustomModeSavedAttrs {
                created: false,
                rule_count: saved.coach_rules.len() as u32,
                counterpart_rule_count: count_counterpart_rules(&saved),
            },
        ));
    }
    Ok(saved)
}

#[tauri::command]
pub async fn delete_custom_mode(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let path = format!("/v1/modes/{id}");
    let resp = backend::authed_request(&client, reqwest::Method::DELETE, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?
        .send()
        .await
        .map_err(|e| format!("delete request failed: {e}"))?;

    let status = resp.status();
    if !status.is_success() {
        backend::clear_auth_on_unauthorized(status);
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("delete custom mode: {status} {body}"));
    }
    remove_from_cache(data_dir, id).await;
    Ok(())
}

/// Fetch + extract a URL on the backend. `purpose` selects the extraction:
/// `mode_reference` gives the prose summary a custom mode compiles against;
/// `call_context` gives the entity/claim extraction a live coach consumes
/// (see `CALL_CONTEXT_PROMPT` in the backend's modes route for why those
/// are different jobs).
async fn ingest_url_with_purpose(
    app: &tauri::AppHandle,
    url: &str,
    purpose: &str,
) -> Result<crate::coach::custom_mode::IngestedUrl, String> {
    let install_id_str = install_id(app);
    // Matches backend's 8s per-fetch timeout, plus a bit for the
    // summariser call on the same request.
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let body = serde_json::json!({ "url": url, "purpose": purpose });

    let resp = backend::authed_request(
        &client,
        reqwest::Method::POST,
        "/v1/modes/ingest-url",
        &install_id_str,
    )
    .map_err(|e| format!("build request: {e}"))?
    .json(&body)
    .send()
    .await
    .map_err(|e| format!("ingest request failed: {e}"))?;

    #[derive(serde::Deserialize)]
    struct R {
        ingested: crate::coach::custom_mode::IngestedUrl,
    }
    let parsed: R = backend_json(resp, "ingest url").await?;
    Ok(parsed.ingested)
}

#[tauri::command]
pub async fn ingest_url(
    app: tauri::AppHandle,
    url: String,
) -> Result<crate::coach::custom_mode::IngestedUrl, String> {
    ingest_url_with_purpose(&app, &url, "mode_reference").await
}

/// Fetch the founder's own site and extract a short factual brief for the
/// Settings box. Returns the text for the founder to edit; persisting it
/// is the existing explicit Settings save, not this command.
#[tauri::command]
pub async fn fetch_founder_website_context(
    app: tauri::AppHandle,
    url: String,
) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("no website set".to_string());
    }
    let normalized = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let result = ingest_url_with_purpose(&app, &normalized, "founder_context").await;
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::FounderWebsiteContextFetched {
            chars: result
                .as_ref()
                .map(|i| i.summary.chars().count() as u32)
                .unwrap_or(0),
            ok: result.is_ok(),
        });
    }
    result.map(|ingested| ingested.summary)
}

#[tauri::command]
pub async fn share_custom_mode(
    app: tauri::AppHandle,
    id: String,
) -> Result<CustomModeShareInfo, String> {
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let path = format!("/v1/modes/{id}/share");
    let resp = backend::authed_request(&client, reqwest::Method::POST, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?
        .send()
        .await
        .map_err(|e| format!("share request failed: {e}"))?;

    let info: CustomModeShareInfo = backend_json(resp, "share custom mode").await?;
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::CustomModeShared {});
    }
    Ok(info)
}

#[tauri::command]
pub async fn revoke_custom_mode_share(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let path = format!("/v1/modes/{id}/share");
    let resp = backend::authed_request(&client, reqwest::Method::DELETE, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?
        .send()
        .await
        .map_err(|e| format!("revoke share request failed: {e}"))?;

    let status = resp.status();
    if !status.is_success() {
        backend::clear_auth_on_unauthorized(status);
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("revoke share: {status} {body}"));
    }
    Ok(())
}

#[tauri::command]
pub async fn preview_shared_mode(share_token: String) -> Result<SharedModePreview, String> {
    // Public route — sending the auth headers would also work (backend
    // ignores them) but a bare GET keeps the intent of "anyone with the
    // link can hit this" clear at the call site.
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let path = format!("/v1/modes/preview/{share_token}");
    let url = backend::unauthed_url(&path).map_err(|e| format!("resolve url: {e}"))?;
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("preview request failed: {e}"))?;

    backend_json(resp, "preview shared mode").await
}

#[tauri::command]
pub async fn subscribe_to_shared_mode(
    app: tauri::AppHandle,
    share_token: String,
) -> Result<crate::coach::custom_mode::CustomMode, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let path = format!("/v1/modes/subscribe/{share_token}");
    let resp = backend::authed_request(&client, reqwest::Method::POST, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?
        .send()
        .await
        .map_err(|e| format!("subscribe request failed: {e}"))?;

    let saved: crate::coach::custom_mode::CustomMode =
        backend_json(resp, "subscribe to shared mode").await?;
    upsert_cache(data_dir, saved.clone()).await;
    if let Some(t) = telemetry_client(&app) {
        t.emit(telemetry::Event::CustomModeImported {});
    }
    Ok(saved)
}

#[tauri::command]
pub async fn detach_custom_mode(
    app: tauri::AppHandle,
    id: String,
) -> Result<crate::coach::custom_mode::CustomMode, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("resolve app data dir: {e}"))?;
    let install_id_str = install_id(&app);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("build http client: {e}"))?;

    let path = format!("/v1/modes/{id}/detach");
    let resp = backend::authed_request(&client, reqwest::Method::POST, &path, &install_id_str)
        .map_err(|e| format!("build request: {e}"))?
        .send()
        .await
        .map_err(|e| format!("detach request failed: {e}"))?;

    let saved: crate::coach::custom_mode::CustomMode =
        backend_json(resp, "detach custom mode").await?;
    upsert_cache(data_dir, saved.clone()).await;
    Ok(saved)
}

// ── Compact coaching overlay ──────────────────────────────────────────
//
// In "compact" coaching-window mode the main window tucks away during a
// call and a tiny always-on-top window (label "pill") floats with just
// the nudges. These commands are pure window operations — the frontend
// (LiveSession) reads `ui.coaching_window_mode` and drives them across
// the call lifecycle. We only ever `hide()`/`show()` the overlay, never
// `close()` it (its close is intercepted as non-dismissible in lib.rs).
//
// Screen-capture exclusion (`set_content_protected`) maps to
// NSWindowSharingNone on macOS and WDA_EXCLUDEFROMCAPTURE on Windows, so
// neither the overlay nor the main window leaks onto a screen-share while
// a call is active.

const OVERLAY_MARGIN: f64 = 16.0;
const OVERLAY_TOP: f64 = 48.0; // clear of the macOS menu bar

/// Best-effort: pin the overlay to the top-right of the primary monitor,
/// hugging the right edge at `win_logical_w` wide. Passing the width
/// explicitly (rather than re-reading `outer_size`) lets callers re-anchor
/// atomically with a resize, before the OS has committed the new size.
/// Drag-to-reposition is out of scope for v1; a wrong placement is
/// cosmetic, so failures are logged, not propagated.
fn anchor_overlay_top_right(app: &tauri::AppHandle, win: &tauri::WebviewWindow, win_logical_w: f64) {
    let Ok(Some(monitor)) = app.primary_monitor() else {
        return;
    };
    let scale = monitor.scale_factor();
    let mon_logical_w = monitor.size().width as f64 / scale;
    let x = (mon_logical_w - win_logical_w - OVERLAY_MARGIN).max(0.0);
    let _ = win.set_position(tauri::LogicalPosition::new(x, OVERLAY_TOP));
}

/// Anchor top-right using the window's current width (for show/reset paths
/// where the size isn't changing).
fn position_overlay_top_right(app: &tauri::AppHandle, win: &tauri::WebviewWindow) {
    let scale = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| m.scale_factor())
        .unwrap_or(1.0);
    let win_logical_w = match win.outer_size() {
        Ok(s) => s.width as f64 / scale,
        Err(_) => 360.0,
    };
    anchor_overlay_top_right(app, win, win_logical_w);
}

fn set_capture_protection(app: &tauri::AppHandle, label: &str, protected: bool) {
    if let Some(w) = app.get_webview_window(label) {
        if let Err(e) = w.set_content_protected(protected) {
            tracing::warn!(label, protected, "set_content_protected failed: {e}");
        }
    }
}

/// Keep the overlay above everything, including other apps' fullscreen
/// Spaces on macOS (PowerPoint slideshows, browser-fullscreen Google
/// Slides). tao's `set_always_on_top(true)` only raises the window to
/// NSFloatingWindowLevel *within its current Space* and never sets the
/// collection-behavior bits Tauri doesn't expose (tauri#11488 / tao#189),
/// so without `canJoinAllSpaces` + `fullScreenAuxiliary` the pill simply
/// isn't present on the Space a presentation fullscreens into.
///
/// On macOS this deliberately does NOT call tao's `set_always_on_top`:
/// that setter is nothing but a level write, and it applies it via
/// dispatch_async onto the main GCD queue (`util::set_level_async`), so
/// its NSFloatingWindowLevel reset always lands *after* any level we set
/// synchronously — whether from the setup hook (runs inline on the main
/// thread) or from a command (tao drains both queued user messages in
/// one batch, then the runloop services GCD) — clobbering
/// NSStatusWindowLevel back to floating. The window is created with
/// `alwaysOnTop: true` (a synchronous level write at creation) and
/// nothing else in tao touches the pill's level, so we own the level
/// outright here instead. Use this helper instead of bare
/// `set_always_on_top` for the pill, everywhere. Failures are logged,
/// never propagated: a degraded overlay must not break the call
/// lifecycle.
pub(crate) fn assert_overlay_topmost(pill: &tauri::WebviewWindow) {
    #[cfg(not(target_os = "macos"))]
    if let Err(e) = pill.set_always_on_top(true) {
        tracing::warn!("overlay set_always_on_top failed: {e}");
    }
    #[cfg(target_os = "macos")]
    {
        let win = pill.clone();
        let dispatched = pill.run_on_main_thread(move || {
            use objc2_app_kit::{NSStatusWindowLevel, NSWindow, NSWindowCollectionBehavior};
            let ptr = match win.ns_window() {
                Ok(p) if !p.is_null() => p,
                Ok(_) => {
                    tracing::warn!("overlay ns_window is null");
                    return;
                }
                Err(e) => {
                    tracing::warn!("overlay ns_window unavailable: {e}");
                    return;
                }
            };
            // SAFETY: `ptr` is autoreleased (+0) by tauri's ns_window() and
            // only used within this main-thread closure — the pool can't
            // drain and the window can't be destroyed (destruction is
            // main-thread-only) before we return. Main-thread execution
            // (run_on_main_thread) also satisfies NSWindow's MainThreadOnly
            // requirement.
            let ns_window: &NSWindow = unsafe { &*ptr.cast::<NSWindow>() };
            ns_window.setCollectionBehavior(
                ns_window.collectionBehavior()
                    | NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary
                    | NSWindowCollectionBehavior::Stationary
                    | NSWindowCollectionBehavior::IgnoresCycle,
            );
            ns_window.setLevel(NSStatusWindowLevel);
        });
        if let Err(e) = dispatched {
            tracing::warn!("overlay topmost main-thread dispatch failed: {e}");
        }
    }
}

#[derive(Clone, Serialize)]
struct OverlayStartedEvent {
    started_at_ms: i64,
}

/// Show the compact overlay and tuck the main window away. Called when a
/// call starts in compact mode. `started_at_ms` anchors the overlay's
/// local elapsed timer.
#[tauri::command]
pub async fn open_coaching_overlay(
    app: tauri::AppHandle,
    started_at_ms: i64,
) -> Result<(), String> {
    let pill = app
        .get_webview_window("pill")
        .ok_or_else(|| "pill window not found".to_string())?;

    let _ = pill.set_size(tauri::LogicalSize::new(360.0, 240.0));
    pill.show().map_err(|e| format!("show overlay: {e}"))?;
    position_overlay_top_right(&app, &pill);
    assert_overlay_topmost(&pill);
    set_capture_protection(&app, "pill", true);

    // Protect + tuck the main window away for the duration of the call.
    // Minimize (not hide) so it stays in the dock / taskbar — the user
    // always has a visible way back into the full app.
    set_capture_protection(&app, "main", true);
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.minimize();
    }

    let _ = app.emit(
        "coaching:overlay_started",
        OverlayStartedEvent { started_at_ms },
    );
    Ok(())
}

/// Tear down the overlay and restore the main window. Called when the
/// call ends; the main window is already navigated to the summary by the
/// frontend stop flow.
#[tauri::command]
pub async fn close_coaching_overlay(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(pill) = app.get_webview_window("pill") {
        let _ = pill.hide();
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
    // Call is over — the main window is capturable again.
    set_capture_protection(&app, "main", false);
    Ok(())
}

/// Bring the full window forward without ending the call (the overlay's
/// "Ask" action). The overlay stays put (it floats over the full window)
/// so the user doesn't lose their glanceable nudges. Keeps the main
/// window content-protected since the call is still live, and asks the
/// full window to focus its ask input.
#[tauri::command]
pub async fn expand_to_full(app: tauri::AppHandle, focus_ask: bool) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
    // Only the overlay's "Ask" path asks the full window to focus its ask
    // box; a plain expand (e.g. clicking the nudge area) just surfaces the
    // app where the user left it.
    if focus_ask {
        let _ = app.emit("coaching:focus_ask", ());
    }
    Ok(())
}

/// Resize the floating overlay while keeping it anchored to the top-right of
/// the screen. The pill's Ask drawer grows it wider + taller; because the pill
/// hugs the right edge, growing from a fixed top-left origin would push the
/// extra width off-screen (the widened drawer would be clipped). Re-anchoring
/// with the new width makes it grow leftward instead, so it stays on-screen.
#[tauri::command]
pub async fn resize_overlay(app: tauri::AppHandle, width: f64, height: f64) -> Result<(), String> {
    let pill = app
        .get_webview_window("pill")
        .ok_or_else(|| "pill window not found".to_string())?;
    pill.set_size(tauri::LogicalSize::new(width, height))
        .map_err(|e| format!("resize overlay: {e}"))?;
    anchor_overlay_top_right(&app, &pill, width);
    Ok(())
}

/// Return to the floating overlay from the full window mid-call.
#[tauri::command]
pub async fn collapse_to_overlay(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.minimize();
    }
    if let Some(pill) = app.get_webview_window("pill") {
        let _ = pill.show();
        assert_overlay_topmost(&pill);
    }
    Ok(())
}

/// Show or hide the floating overlay independently of the main window —
/// the main window's prominent "Floating overlay On/Off" toggle. When
/// showing, re-assert always-on-top + capture protection.
#[tauri::command]
pub async fn set_coaching_overlay_visible(
    app: tauri::AppHandle,
    visible: bool,
) -> Result<(), String> {
    let pill = app
        .get_webview_window("pill")
        .ok_or_else(|| "pill window not found".to_string())?;
    if visible {
        let _ = pill.set_size(tauri::LogicalSize::new(360.0, 240.0));
        pill.show().map_err(|e| format!("show overlay: {e}"))?;
        position_overlay_top_right(&app, &pill);
        assert_overlay_topmost(&pill);
        set_capture_protection(&app, "pill", true);
    } else {
        let _ = pill.hide();
    }
    Ok(())
}

#[cfg(test)]
mod audit_settle_tests {
    use super::*;
    use std::cell::Cell;

    #[tokio::test]
    async fn settles_once_the_count_stops_growing() {
        // Simulates the drain: the final utterance lands on the second read.
        let seq = Cell::new(0usize);
        let values = [694i64, 695, 695, 696];
        let got = await_count_settled(
            || {
                let i = seq.get();
                seq.set(i + 1);
                let v = values[i.min(values.len() - 1)];
                async move { v }
            },
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
            10,
        )
        .await;
        // last=694, then 695(!=), then 695(==) -> settled at 695, captured the
        // final utterance rather than the stale 694.
        assert_eq!(got, 695);
    }

    #[tokio::test]
    async fn caps_at_max_polls_when_never_stable() {
        // A count that never stops growing must not block forever.
        let n = Cell::new(0i64);
        let got = await_count_settled(
            || {
                n.set(n.get() + 1);
                let v = n.get();
                async move { v }
            },
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
            3,
        )
        .await;
        // last=1, +3 polls -> 2,3,4; loop ends at the cap, returns last read.
        assert_eq!(got, 4);
    }
}

#[cfg(test)]
mod resume_tests {
    use super::*;

    fn meta(status: &str, ended: Option<String>) -> store::SessionEndMeta {
        store::SessionEndMeta {
            status: status.into(),
            ended_at: ended,
            started_at: chrono::Utc::now().to_rfc3339(),
            mode: "discovery".into(),
            duration_sec: 10,
            is_practice: false,
        }
    }

    fn practice_meta(status: &str, ended: Option<String>) -> store::SessionEndMeta {
        store::SessionEndMeta {
            is_practice: true,
            mode: "fundraising".into(),
            ..meta(status, ended)
        }
    }

    #[test]
    fn resume_eligible_matrix() {
        let now = chrono::Utc::now();
        let recent = Some((now - chrono::Duration::minutes(5)).to_rfc3339());
        let stale = Some((now - chrono::Duration::minutes(30)).to_rfc3339());

        // recent complete session -> resumable
        assert!(resume_eligible(&meta("complete", recent.clone()), now, false));
        // too old -> not resumable
        assert!(!resume_eligible(&meta("complete", stale.clone()), now, false));
        // orphan (still 'recording') -> resumable regardless of age
        assert!(resume_eligible(&meta("recording", None), now, true));
        // orphan flag on a stale-but-complete session falls through to the
        // normal windowed path (complete + stale) -> not resumable
        assert!(!resume_eligible(&meta("complete", stale), now, true));
        // planned (never recorded) -> not resumable
        assert!(!resume_eligible(&meta("planned", None), now, false));
        // complete but no ended_at timestamp -> not resumable
        assert!(!resume_eligible(&meta("complete", None), now, false));
    }

    /// Practice sessions are NEVER resumable, even when they'd otherwise
    /// qualify: resume re-enters `run_live_recording`, which cannot respawn
    /// the counterpart engine (turn gate, TTS, playback) — the roleplay
    /// would come back voiceless, on a diarize-on, non-mic-only pipeline.
    /// (In-call pause/resume is unaffected — that's the session-map
    /// `paused` flag, not this path.)
    #[test]
    fn resume_eligible_refuses_practice_sessions() {
        let now = chrono::Utc::now();
        let recent = Some((now - chrono::Duration::minutes(5)).to_rfc3339());

        // recent + complete would qualify for a live call -> still refused
        assert!(!resume_eligible(&practice_meta("complete", recent), now, false));
        // orphaned practice row (app killed mid-roleplay) -> close-out only
        assert!(!resume_eligible(&practice_meta("recording", None), now, true));
    }

    #[test]
    fn resume_eligible_orphan_only_when_recording() {
        let now = chrono::Utc::now();
        // from_orphan on a complete+recent session still resumes (via the
        // normal window), but the orphan fast-path itself only fires for
        // 'recording' status.
        assert!(!resume_eligible(&meta("planned", None), now, true));
        assert!(resume_eligible(&meta("recording", None), now, true));
    }

    fn utt(t_start: f64, t_end: f64) -> crate::transcribe::Utterance {
        crate::transcribe::Utterance {
            speaker: crate::transcribe::SpeakerId::Founder,
            text: String::new(),
            t_start,
            t_end,
            is_final: true,
            remote_label: None,
        }
    }

    #[test]
    fn resume_time_offset_appends_past_prior_segment() {
        // Fresh start (no prior transcript) -> no shift.
        assert_eq!(resume_time_offset(&[]), 0.0);
        // Offset is the prior segment's last word (max t_end), robust to
        // out-of-order arrival — so the resumed stream (which restarts near 0)
        // is shifted to append after, not interleave into, the first segment.
        let prior = vec![utt(0.0, 5.0), utt(10.0, 20.0), utt(6.0, 8.0)];
        assert_eq!(resume_time_offset(&prior), 20.0);
    }
}

#[cfg(test)]
mod practice_session_tests {
    use super::*;
    use crate::coach::{BuiltinMode, SessionMode};

    /// Pass-2 acceptance: the live selector provably never spawns for a
    /// practice session — even a General-mode, stereo, auto-select-ON one
    /// (the exact configuration that qualifies on a live call).
    #[test]
    fn selector_never_eligible_for_practice() {
        let general = SessionMode::Builtin(BuiltinMode::General);
        assert!(
            live_selector_eligible(true, &general, true, false),
            "sanity: the live-call configuration must stay eligible"
        );
        assert!(!live_selector_eligible(true, &general, true, true));
    }

    #[test]
    fn selector_requires_general_mode_setting_and_stereo() {
        let general = SessionMode::Builtin(BuiltinMode::General);
        assert!(!live_selector_eligible(false, &general, true, false));
        assert!(!live_selector_eligible(true, &general, false, false));
        assert!(!live_selector_eligible(
            true,
            &SessionMode::Builtin(BuiltinMode::Discovery),
            true,
            false
        ));
        assert!(!live_selector_eligible(
            true,
            &SessionMode::Custom("cm_x".into()),
            true,
            false
        ));
    }

    /// The counterbalanced default arm is a pure function of install id:
    /// stable across calls, and both arms actually occur.
    #[test]
    fn rule_headings_parse_out_of_the_real_prompts() {
        // The trends receipts show rule ids; without names they read as
        // "vc-06 · 5 calls", which tells the founder nothing. Parsing the
        // prompt keeps one source of truth — a mirrored table would drift the
        // first time a rule gets renamed.
        let f = parse_rule_headings(&crate::coach::prompts::fundraising::coach_system_prompt());
        assert!(!f.is_empty(), "fundraising prompt should expose rule headings");
        assert_eq!(f.get("f-01").map(String::as_str), Some("Buried answer"));
        // The trailing "(🛑, cooldown: 90s)" annotation must not leak in.
        assert!(f.values().all(|v| !v.contains('(')), "{f:?}");
    }

    #[test]
    fn heading_parser_ignores_prose_and_malformed_lines() {
        let m = parse_rule_headings(
            "### F-01 — Buried answer (🛑, cooldown: 90s)\n### NoSeparatorHere\nnot a heading\n### X-9 — Named",
        );
        assert_eq!(m.len(), 2);
        assert_eq!(m.get("x-9").map(String::as_str), Some("Named"));
    }

    #[test]
    fn default_arm_is_coached_for_every_install() {
        // Was a 50/50 per-install hash for the Pass-2 A/B. Coaching is the
        // product, so a coin flip that showed half of new users the
        // stripped-down version first was the wrong default. The uncoached
        // arm stays reachable — the setup screen still offers both cards.
        for i in 0..64 {
            assert_eq!(practice_default_arm(&format!("install-{i}")), "coached");
        }
    }

    /// Report participants must resolve from BOTH practice_json shapes:
    /// the Pass-2 meta wrapper and the bare Pass-1 persona (old dogfood
    /// rows keep working).
    #[test]
    fn practice_participants_reads_meta_and_legacy_shapes() {
        let persona = crate::practice::persona::skeptical_seed_vc();
        let meta = serde_json::to_string(&PracticeSessionMeta {
            persona: persona.clone(),
            coached: false,
            default_arm: "uncoached".into(),
        })
        .unwrap();
        let p = practice_participants(Some(&meta)).expect("meta shape");
        assert_eq!(
            p.counterpart_role.as_deref(),
            Some("Partner at a seed-stage venture fund")
        );

        let legacy = serde_json::to_string(&persona).unwrap();
        let p = practice_participants(Some(&legacy)).expect("legacy shape");
        assert_eq!(
            p.counterpart_role.as_deref(),
            Some("Partner at a seed-stage venture fund")
        );
    }
}

#[cfg(test)]
mod report_routing_tests {
    use super::*;
    use crate::audit::classify::CuratedKind;
    use crate::coach::SessionMode;

    #[test]
    fn curated_builtins_assert_their_own_report() {
        for (wire, expected) in [
            ("discovery", CuratedKind::Discovery),
            ("sales", CuratedKind::Sales),
            ("fundraising", CuratedKind::Fundraising),
        ] {
            let got = asserted_curated_kind(&SessionMode::from_wire(wire))
                .unwrap_or_else(|| panic!("{wire} must assert a curated report"));
            assert_eq!(got.wire(), expected.wire(), "wrong audit for {wire}");
        }
    }

    #[test]
    fn auto_detect_and_custom_assert_nothing() {
        // General IS auto-detect: the one mode whose purpose is letting the
        // classifier route. Custom carries its own rubric down another path.
        assert!(asserted_curated_kind(&SessionMode::from_wire("general")).is_none());
        assert!(asserted_curated_kind(&SessionMode::from_wire("custom:cm_abc")).is_none());
    }
}

#[cfg(test)]
mod coach_layer_tests {
    use super::*;
    use std::time::Duration;

    async fn expect_cancelled(gen_rx: &mut watch::Receiver<bool>) {
        tokio::time::timeout(Duration::from_secs(2), gen_rx.changed())
            .await
            .expect("generation channel should signal within 2s")
            .expect("generation sender must not drop unsignalled");
        assert!(*gen_rx.borrow());
    }

    #[tokio::test]
    async fn session_cancel_forwards_into_generation() {
        let (session_tx, session_rx) = watch::channel(false);
        let (_kill_tx, kill_rx) = watch::channel(false);
        let (gen_tx, mut gen_rx) = watch::channel(false);
        tokio::spawn(run_generation_cancel_combiner(session_rx, kill_rx, gen_tx));

        session_tx.send(true).expect("session channel alive");
        expect_cancelled(&mut gen_rx).await;
    }

    #[tokio::test]
    async fn kill_cancels_only_this_generation() {
        let (session_tx, session_rx) = watch::channel(false);
        let (kill_tx, kill_rx) = watch::channel(false);
        let (gen_tx, mut gen_rx) = watch::channel(false);
        tokio::spawn(run_generation_cancel_combiner(session_rx, kill_rx, gen_tx));

        kill_tx.send(true).expect("kill channel alive");
        expect_cancelled(&mut gen_rx).await;
        // The swap must never touch the session channel: audio, forwarders
        // and watchdogs keep running.
        assert!(!*session_tx.borrow());
    }

    #[tokio::test]
    async fn dropped_handle_does_not_cancel_the_generation() {
        // The no-selector path drops the CoachLayerHandle right after
        // spawning; the generation must live until session cancel.
        let (session_tx, session_rx) = watch::channel(false);
        let (kill_tx, kill_rx) = watch::channel(false);
        let (gen_tx, mut gen_rx) = watch::channel(false);
        tokio::spawn(run_generation_cancel_combiner(session_rx, kill_rx, gen_tx));

        drop(kill_tx);
        let quiet =
            tokio::time::timeout(Duration::from_millis(300), gen_rx.changed()).await;
        assert!(quiet.is_err(), "handle drop must not signal the generation");

        session_tx.send(true).expect("session channel alive");
        expect_cancelled(&mut gen_rx).await;
    }
}

#[cfg(test)]
mod email_draft_tests {
    use super::*;

    #[test]
    fn parses_clean_json() {
        let d = parse_email_draft(r#"{"subject":"Following up","body":"Hi — sending the specs."}"#)
            .expect("clean JSON must parse");
        assert_eq!(d.subject, "Following up");
    }

    #[test]
    fn tolerates_fences_and_trailing_prose() {
        // Verbatim shape of the dogfood failure: fenced empty draft, then
        // an explanation. Must surface as a readable refusal, not a
        // parse failure.
        let raw = "```json\n{\"subject\":\"\",\"body\":\"\"}\n```\n\nI cannot draft a follow-up email from this transcript.";
        let err = parse_email_draft(raw).expect_err("empty draft is a refusal");
        assert_eq!(err, EMAIL_DRAFT_REFUSAL);

        // Same tolerance, but with a real draft inside.
        let raw = "```json\n{\"subject\":\"Specs\",\"body\":\"As promised.\"}\n```\n\nNote: kept it brief.";
        let d = parse_email_draft(raw).expect("fenced draft with trailing prose must parse");
        assert_eq!(d.subject, "Specs");
    }

    #[test]
    fn prose_refusal_is_readable_error() {
        // The second dogfood failure: pure prose, no JSON at all.
        let raw = "I cannot draft this email.\n\nThe transcript shows no actual conversation.";
        let err = parse_email_draft(raw).expect_err("prose refusal is an error");
        assert_eq!(err, EMAIL_DRAFT_REFUSAL);
    }

    #[test]
    fn recovers_json_after_prose_preamble() {
        let raw = "Here is the draft you asked for:\n{\"subject\":\"Hello\",\"body\":\"Thanks for the chat.\"}";
        let d = parse_email_draft(raw).expect("JSON after a preamble must parse");
        assert_eq!(d.body, "Thanks for the chat.");
    }
}

#[cfg(test)]
mod custom_mode_tests {
    use super::*;

    #[test]
    fn slugify_strips_punctuation_and_spaces() {
        assert_eq!(slugify("VC Pitch Coach!"), "vc-pitch-coach");
        assert_eq!(slugify("   Mom Test  "), "mom-test");
        assert_eq!(slugify("Foo/Bar"), "foo-bar");
    }

    #[test]
    fn slugify_empty_falls_back() {
        assert_eq!(slugify(""), "custom-mode");
        assert_eq!(slugify("!!!"), "custom-mode");
    }

    #[test]
    fn share_info_round_trips() {
        let s = CustomModeShareInfo {
            share_token: "tok_abc".into(),
            share_url: "https://nugget.rocks/m/tok_abc".into(),
            share_created_at: Some(1_700_000_000_000),
        };
        let json = serde_json::to_string(&s).unwrap();
        let back: CustomModeShareInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(s.share_token, back.share_token);
        assert_eq!(s.share_url, back.share_url);
        assert_eq!(s.share_created_at, back.share_created_at);
    }

    #[test]
    fn shared_preview_round_trips() {
        let p = SharedModePreview {
            label: "VC".into(),
            persona: "Seed VC".into(),
            one_liner: "Catch hype".into(),
            emoji: "💸".into(),
            accent_color: "#7c3aed".into(),
            rule_count: 6,
            ingested_url_summaries: vec![SharedModePreviewUrl {
                url: "https://example.com".into(),
                title: "x".into(),
                summary: "s".into(),
            }],
            shared_triggers: vec![crate::coach::custom_mode::SharedTrigger::ComplimentWarmNoise],
        };
        let json = serde_json::to_string(&p).unwrap();
        let back: SharedModePreview = serde_json::from_str(&json).unwrap();
        assert_eq!(p.label, back.label);
        assert_eq!(p.rule_count, back.rule_count);
        assert_eq!(
            p.ingested_url_summaries.len(),
            back.ingested_url_summaries.len()
        );
        assert_eq!(p.shared_triggers, back.shared_triggers);
    }

    // ── EchoGuard (text-level prospect↔founder echo dedup) ──────────────
    // Locks the tuned thresholds (window 14s, min words 2, overlap 0.6) so a
    // future edit can't silently loosen/tighten them. These are the cases
    // that leaked prospect speaker-bleed onto the founder channel on macOS
    // speakers (and the inverse), plus the must-not-drop genuine turns.

    #[test]
    fn echoguard_catches_short_fragment_echo() {
        // "the math" style fragment that the old 3-word floor let through.
        let mut g = EchoGuard::new();
        g.remember_prospect(10.0, "get to that number");
        // Founder channel re-transcribes the prospect's bleed.
        assert!(g.is_prospect_echo(10.5, "get to that number"));
    }

    #[test]
    fn echoguard_catches_two_word_echo() {
        let mut g = EchoGuard::new();
        g.remember_prospect(5.0, "defense tech");
        assert!(g.is_prospect_echo(5.5, "defense tech"));
    }

    #[test]
    fn echoguard_catches_single_word_immediate_echo() {
        let mut g = EchoGuard::new();
        g.remember_prospect(17.0, "love");
        assert!(g.is_prospect_echo(17.2, "love"));
    }

    #[test]
    fn echoguard_catches_short_partial_echo() {
        let mut g = EchoGuard::new();
        g.remember_prospect(66.0, "I can take time off");
        assert!(g.is_prospect_echo(66.5, "Them off"));
    }

    #[test]
    fn echoguard_catches_short_fuzzy_echo() {
        let mut g = EchoGuard::new();
        g.remember_prospect(59.0, "I need to go to Turkey Jean");
        // This phonetic-ish case used to be dropped by suffix matching, but
        // that also deleted real turns like "That's pretty cool..." after
        // unrelated Prospect text. Prefer keeping text over this risky drop.
        assert!(!g.is_prospect_echo(59.5, "Jerky gene"));
    }

    #[test]
    fn echoguard_short_fragment_window_is_tight() {
        let mut g = EchoGuard::new();
        g.remember_prospect(10.0, "love");
        assert!(!g.is_prospect_echo(14.0, "love"));
    }

    #[test]
    fn echoguard_does_not_drop_genuine_different_turn() {
        // Two real, different conversational turns share little → NOT an echo.
        let mut g = EchoGuard::new();
        g.remember_prospect(8.0, "tell me about your go to market strategy");
        assert!(!g.is_prospect_echo(8.5, "we raised a seed round last year"));
    }

    #[test]
    fn echoguard_does_not_drop_overlapping_real_founder_turn() {
        // Regression from 2026-05-31: Deepgram produced this Founder final, but
        // EchoGuard dropped it after an unrelated overlapping Prospect line
        // because suffix fuzzy matching treated common words as signal.
        let mut g = EchoGuard::new();
        g.remember_prospect(
            18.73,
            "At first glance, it looks like a little add on for something else,",
        );
        assert!(!g.is_prospect_echo(
            23.27,
            "That's pretty cool. Just seeing some more text, seeing if it gets dropped."
        ));
    }

    #[test]
    fn echoguard_does_not_drop_real_founder_turn_after_short_prospect_line() {
        // Same session: "and here's why" previously matched "Oh, no..." via
        // low-signal fuzzy words and caused a visible transcript deletion.
        let mut g = EchoGuard::new();
        g.remember_prospect(14.96, "and here's why.");
        assert!(!g.is_prospect_echo(30.08, "Oh, no. We just dropped some text."));
    }

    #[test]
    fn echoguard_single_word_acknowledgement_never_matches() {
        // Common one-word acknowledgements are valid quick replies too often to
        // drop as echo, even when they appear immediately on both channels.
        let mut g = EchoGuard::new();
        g.remember_prospect(2.0, "yeah");
        assert!(!g.is_prospect_echo(2.5, "yeah"));
        assert!(!g.is_prospect_echo(6.0, "yeah"));
    }

    #[test]
    fn echoguard_expires_outside_window() {
        // Source utterance older than ECHO_WINDOW_SECS (14s) is dropped from
        // the buffer, so a late echo no longer matches.
        let mut g = EchoGuard::new();
        g.remember_prospect(1.0, "premier sponsors of the event");
        // A later remember advances the buffer's expiry clock past 14s.
        g.remember_prospect(20.0, "unrelated later utterance here");
        assert!(!g.is_prospect_echo(20.5, "premier sponsors of the event"));
    }
}

#[cfg(test)]
mod active_session_tests {
    use super::*;

    #[test]
    fn active_session_info_reports_single_session() {
        let mut map = std::collections::HashMap::new();
        let (tx, _rx) = tokio::sync::watch::channel(false);
        map.insert(
            "sid-1".to_string(),
            ActiveSession {
                cancel_tx: tx,
                started_at: chrono::Utc::now(),
                mic_muted: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                paused: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
                audio_health: std::sync::Arc::new(
                    crate::audio::channel_health::AudioChannelHealth::default(),
                ),
                remote_count: None,
                transcription_provider: tel::TranscriptionProvider::Deepgram,
                sm_fallback: false,
                capture_path: None,
                practice_counters: None,
                coach_drop_counters: None,
            },
        );
        let info = active_session_info(&map, |_| Some("sales".into())).unwrap();
        assert_eq!(info.session_id, "sid-1");
        assert_eq!(info.mode, "sales");
        assert!(info.paused);
    }

    #[test]
    fn active_session_info_none_when_empty() {
        let map = std::collections::HashMap::new();
        assert!(active_session_info(&map, |_| None).is_none());
    }
}

#[cfg(test)]
mod export_tests {
    use super::*;
    use crate::audit::custom::{CustomAudit, CustomVitals, RuleAssessment};
    use crate::audit::fundraising::{
        BehavioralObservation, FundraisingAudit, FundraisingFollowupEmailContext, InvestorResponse,
        UnvoicedConcern,
    };
    use crate::audit::sales::{
        CommitmentSecured, FollowupEmailContext, MeddicCoverage, MeddicElement, NextStepCaptured,
        SalesAudit, SalesQualityScorecard, SpinFlow,
    };
    use crate::audit::{AuditHighlight, MissedFollowup, Scorecard};

    /// Shadows `super::render_export_content` with the historical default
    /// seat labels so the existing format/parse assertions stay focused on
    /// content, not labels. Seat-label rendering is covered by dedicated
    /// tests below.
    fn render_export_content(
        session: &store::SessionDetail,
        audit_json: Option<&str>,
        format: &str,
    ) -> Result<Vec<u8>, ExportError> {
        super::render_export_content(session, audit_json, format, "FOUNDER", "PROSPECT")
    }

    #[test]
    fn call_length_reads_as_a_length_not_a_seconds_count() {
        assert_eq!(format_call_length(397), "6m 37s");
        assert_eq!(format_call_length(45), "45s");
        assert_eq!(format_call_length(3600), "1h 0m 0s");
        assert_eq!(format_call_length(4935), "1h 22m 15s");
        // Never renders a negative or a bare number for a zero-length row.
        assert_eq!(format_call_length(0), "0s");
        assert_eq!(format_call_length(-5), "0s");
    }

    #[test]
    fn started_at_renders_readably_and_never_fails_an_export() {
        // Local-time rendering makes an exact string assertion machine-
        // dependent, so assert the shape: no ISO 'T' separator, no offset.
        let out = format_started_at("2026-06-01T10:00:00Z");
        assert!(!out.contains('T'), "{out}");
        assert!(out.contains("2026"), "{out}");
        // Unparseable input passes through rather than losing the header.
        assert_eq!(format_started_at("not a date"), "not a date");
    }

    fn session_detail() -> store::SessionDetail {
        store::SessionDetail {
            session: store::SessionSummary {
                id: "sess_1".into(),
                title: "Acme call".into(),
                started_at: "2026-06-01T10:00:00Z".into(),
                ended_at: None,
                duration_sec: 1800,
                status: "completed".into(),
                mode: "discovery".into(),
                nudge_count: 0,
                critical_flag_count: 0,
                top_flag: None,
                composite_score: None,
                auto_coach_label: None,
                is_practice: false,
            },
            utterances: vec![store::UtteranceRow {
                id: 1,
                speaker: "founder".into(),
                text: "Walk me through the last time that happened.".into(),
                t_start: 1.0,
                t_end: 3.0,
                is_final: true,
                remote_label: None,
            }],
            nudges: vec![],
            guidance: vec![],
            asks: vec![],
            call_plan: vec![],
            call_plan_covered: vec![],
            planned_duration_sec: None,
            prospect_context: None,
            call_context: None,
            attachments: vec![],
            auto_coach_json: None,
            practice_json: None,
        }
    }

    fn highlight() -> AuditHighlight {
        AuditHighlight {
            kind: "win".into(),
            headline: "Anchored to a real incident".into(),
            quote: "we lost the deal in March".into(),
            commentary: "Past-tense evidence, not a hypothetical.".into(),
        }
    }

    fn discovery_audit_json() -> String {
        serde_json::to_string(&MethodologyAudit {
            id: "aud_1".into(),
            session_id: "sess_1".into(),
            created_at: "2026-06-01T11:00:00Z".into(),
            call_summary: None,
            headline: "Strong specificity, weak follow-through".into(),
            summary: "You anchored well but accepted two compliments.".into(),
            scorecard: Scorecard {
                specificity_score: 0.8,
                past_evidence_score: 0.7,
                founder_talk_ratio: 0.4,
                leading_question_rate: 0.1,
                hypothetical_acceptance_rate: 0.2,
            },
            highlights: vec![highlight()],
            missed_followups: vec![MissedFollowup {
                prompt: "What did that outage cost you?".into(),
                rationale: "The pain was named but never quantified.".into(),
            }],
            recommended_next_questions: vec!["When did this last happen?".into()],
            plan_coverage: None,
        })
        .unwrap()
    }

    fn sales_audit_json() -> String {
        serde_json::to_string(&SalesAudit {
            id: "aud_2".into(),
            session_id: "sess_1".into(),
            created_at: "2026-06-01T11:00:00Z".into(),
            mode: "sales".into(),
            call_summary: None,
            headline: "Qualified pain, no economic buyer".into(),
            summary: "Good problem discovery; the buying process is still opaque.".into(),
            call_quality_scorecard: SalesQualityScorecard {
                founder_talk_ratio: 0.45,
                question_to_statement_ratio: 1.2,
                preliminaries_share: 0.1,
                leading_question_rate: 0.05,
            },
            meddic_coverage: MeddicCoverage {
                metrics: MeddicElement {
                    status: "covered".into(),
                    evidence: "They quoted a 30% churn jump.".into(),
                    gap: None,
                },
                economic_buyer: MeddicElement {
                    status: "absent".into(),
                    evidence: String::new(),
                    gap: Some("Never asked who signs.".into()),
                },
                decision_criteria: MeddicElement::default(),
                decision_process: MeddicElement::default(),
                paper_process: MeddicElement::default(),
                identify_pain: MeddicElement {
                    status: "partial".into(),
                    evidence: "Churn pain named, cost not quantified.".into(),
                    gap: None,
                },
                champion: MeddicElement::default(),
                competition: MeddicElement::default(),
            },
            spin_flow: SpinFlow {
                situation_question_count: 4,
                problem_question_count: 3,
                implication_question_count: 1,
                need_payoff_question_count: 2,
                skipped_implication_instances: 1,
                comment: "You jumped from problem to payoff once.".into(),
            },
            commitment_secured: CommitmentSecured {
                time: Some("Agreed to a 45-min demo".into()),
                reputation: None,
                money: None,
                level: 2,
                level_label: "Time committed".into(),
            },
            next_step_captured: NextStepCaptured {
                captured: true,
                what: Some("Demo with the platform team".into()),
                when: Some("Next Thursday".into()),
                who: Some("Dana + 2 engineers".into()),
            },
            highlights: vec![highlight()],
            recommended_next_questions: vec!["Who else signs off on this?".into()],
            followup_email_context: FollowupEmailContext {
                primary_missed_element: Some("economicBuyer".into()),
                suggested_followup_type: "surface_missed_element".into(),
            },
            plan_coverage: None,
        })
        .unwrap()
    }

    fn fundraising_audit_json() -> String {
        serde_json::to_string(&FundraisingAudit {
            id: "aud_3".into(),
            session_id: "sess_1".into(),
            created_at: "2026-06-01T11:00:00Z".into(),
            mode: "fundraising".into(),
            call_summary: None,
            headline: "Engaged on traction, cooled on market size".into(),
            investor_response: InvestorResponse {
                engagement_trajectory: "Leaned in early, drifted after the TAM slide.".into(),
                specific_questions_asked: vec!["What's your net revenue retention?".into()],
                concerns_raised: vec!["Market may be too niche.".into()],
                disposition_read: "Polite interest, no urgency.".into(),
                attribution_caveat: None,
            },
            behavioral_observations: vec![BehavioralObservation {
                timestamp: "12:30".into(),
                observation: "Started asking second-order questions.".into(),
                quote: "how does that scale past 100 customers".into(),
                recommendation: Some("Lead with the expansion data next time.".into()),
            }],
            unvoiced_concerns: vec![UnvoicedConcern {
                concern: "Founder-led sales may not scale".into(),
                reasoning: "They probed repeatedly on pipeline sources.".into(),
            }],
            recommended_followup_actions: vec!["Send the cohort retention chart.".into()],
            what_to_do_differently: vec!["Quantify the wedge market first.".into()],
            highlights: vec![highlight()],
            recommended_next_questions: vec!["What would make this a no for you?".into()],
            followup_email_context: FundraisingFollowupEmailContext {
                suggested_followup_type: "send_materials".into(),
                next_step_captured: false,
                objections_to_address: vec![],
                specific_materials_requested: vec![],
                meeting_outcome_read: "neutral".into(),
            },
            plan_coverage: None,
        })
        .unwrap()
    }

    fn custom_audit_json() -> String {
        serde_json::to_string(&CustomAudit {
            id: "aud_4".into(),
            session_id: "sess_1".into(),
            created_at: "2026-06-01T11:00:00Z".into(),
            mode: "custom".into(),
            mode_label: "VC Pitch Coach".into(),
            call_summary: None,
            headline: "Held the frame under pricing pressure".into(),
            summary: "You stuck to your rules on two of three flashpoints.".into(),
            vitals: CustomVitals {
                founder_talk_ratio: 0.5,
                question_count: 12,
            },
            rule_assessments: vec![RuleAssessment {
                rule_id: "r1".into(),
                rule_name: "Never quote a price range first".into(),
                arose: true,
                handling: "well".into(),
                note: "You redirected to value twice before numbers.".into(),
                quote: "let's talk about what it's worth to you first".into(),
            }],
            highlights: vec![highlight()],
            recommended_next_steps: vec!["Prepare a walk-away line.".into()],
        })
        .unwrap()
    }

    fn md(result: Result<Vec<u8>, ExportError>) -> String {
        String::from_utf8(result.expect("render should succeed")).unwrap()
    }

    #[test]
    fn discovery_audit_md_renders_without_mode_field() {
        let json = discovery_audit_json();
        assert!(!json.contains("\"mode\""));
        let out = md(render_export_content(
            &session_detail(),
            Some(&json),
            "audit_md",
        ));
        assert!(out.contains("# Methodology Audit"));
        assert!(out.contains("Strong specificity, weak follow-through"));
        assert!(out.contains("Specificity: 80%"));
        assert!(out.contains("What did that outage cost you?"));
    }

    #[test]
    fn sales_audit_md_renders_mode_content() {
        let out = md(render_export_content(
            &session_detail(),
            Some(&sales_audit_json()),
            "audit_md",
        ));
        assert!(out.contains("MEDDPICC"));
        assert!(out.contains("Economic Buyer"));
        assert!(out.contains("Never asked who signs."));
        assert!(out.contains("SPIN"));
        assert!(out.contains("Qualified pain, no economic buyer"));
        assert!(out.contains("Demo with the platform team"));
        assert!(out.contains("Who else signs off on this?"));
    }

    #[test]
    fn fundraising_audit_md_renders_mode_content() {
        let out = md(render_export_content(
            &session_detail(),
            Some(&fundraising_audit_json()),
            "audit_md",
        ));
        assert!(out.contains("Engaged on traction, cooled on market size"));
        assert!(out.contains("investor"));
        assert!(out.contains("What's your net revenue retention?"));
        assert!(out.contains("Founder-led sales may not scale"));
        assert!(out.contains("Send the cohort retention chart."));
        assert!(out.contains("Quantify the wedge market first."));
    }

    #[test]
    fn custom_audit_md_renders_mode_content() {
        let out = md(render_export_content(
            &session_detail(),
            Some(&custom_audit_json()),
            "audit_md",
        ));
        assert!(out.contains("VC Pitch Coach"));
        assert!(out.contains("Never quote a price range first"));
        assert!(out.contains("Handled well"));
        assert!(out.contains("Held the frame under pricing pressure"));
        assert!(out.contains("Prepare a walk-away line."));
    }

    #[test]
    fn both_md_includes_mode_audit_and_transcript() {
        let out = md(render_export_content(
            &session_detail(),
            Some(&sales_audit_json()),
            "both_md",
        ));
        assert!(out.contains("MEDDPICC"));
        assert!(out.contains("## Transcript"));
        assert!(out.contains("Walk me through the last time that happened."));
    }

    #[test]
    fn transcript_coaching_md_interleaves_nudges_and_cards_at_anchor() {
        let mut session = session_detail();
        session.utterances = vec![
            store::UtteranceRow {
                id: 1,
                speaker: "founder".into(),
                text: "Would you say this is useful?".into(),
                t_start: 10.0,
                t_end: 13.0,
                is_final: true,
                remote_label: None,
            },
            store::UtteranceRow {
                id: 2,
                speaker: "prospect".into(),
                text: "I would totally use it.".into(),
                t_start: 14.0,
                t_end: 16.0,
                is_final: true,
                remote_label: None,
            },
            store::UtteranceRow {
                id: 3,
                speaker: "founder".into(),
                text: "When did you last need it?".into(),
                t_start: 20.0,
                t_end: 22.0,
                is_final: true,
                remote_label: None,
            },
        ];
        session.nudges = vec![store::NudgeRow {
            id: 7,
            emoji: "🎯".into(),
            label: "Hypothetical".into(),
            text: "Ask when they last needed that on a call.".into(),
            severity: "critical".into(),
            rule: "Accepting hypotheticals".into(),
            evidence_quote: "I would totally use it.".into(),
            t_anchor: 15.0,
            nudge_type: None,
            suppressed: None,
            wanted_live: false,
        }];
        session.guidance = vec![store::GuidanceCardRow {
            id: 9,
            kind: "follow_up".into(),
            priority: "high".into(),
            emoji: "🔍".into(),
            label: "Get specific".into(),
            text: "Tell me about the last time that happened.".into(),
            evidence_quote: "I would totally use it.".into(),
            t_anchor: 15.5,
            created_at: "2026-06-01T10:00:20Z".into(),
            dismissed: false,
            suppressed: None,
            wanted_live: false,
        }];

        let out = md(render_export_content(&session, None, "transcript_coaching_md"));

        // Both coaching items land AFTER the utterance containing their
        // anchor (t=15/15.5 falls in the prospect line) and BEFORE the next
        // utterance — the inline placement the review view shows.
        let prospect_at = out.find("I would totally use it.").expect("prospect line");
        let nudge_at = out
            .find("Ask when they last needed that on a call.")
            .expect("nudge text");
        let card_at = out
            .find("Tell me about the last time that happened.")
            .expect("card text");
        let next_at = out.find("When did you last need it?").expect("next line");
        assert!(prospect_at < nudge_at && nudge_at < card_at && card_at < next_at);

        // Items render app-style: anchor + emoji + text only — no evidence
        // quote, no severity/rule metadata, no rating scaffold (matches what
        // copying the review view gives you).
        assert!(out.contains("🎯 Ask when they last needed that on a call."), "out: {out}");
        assert!(out.contains("🔍 Tell me about the last time that happened."));
        assert!(!out.contains("Rating:"));
        assert!(!out.contains("Evidence:"));
        assert!(!out.contains("critical"));
        // Header advertises the coaching counts.
        assert!(out.contains("1 nudge"));
        assert!(out.contains("1 guidance card"));
    }

    #[test]
    fn transcript_coaching_md_without_coaching_is_a_plain_transcript() {
        let out = md(render_export_content(
            &session_detail(),
            None,
            "transcript_coaching_md",
        ));
        assert!(out.contains("Walk me through the last time that happened."));
        assert!(!out.contains("Rating:"));
    }

    #[test]
    fn audit_pdf_renders_for_every_mode() {
        for json in [
            discovery_audit_json(),
            sales_audit_json(),
            fundraising_audit_json(),
            custom_audit_json(),
        ] {
            let bytes = render_export_content(&session_detail(), Some(&json), "audit_pdf")
                .expect("pdf should render");
            assert!(bytes.starts_with(b"%PDF"), "not a PDF: {:?}", &bytes[..8]);
        }
    }

    #[test]
    fn unparseable_audit_errors_loudly_for_all_audit_formats() {
        // A row exists but doesn't deserialize as its mode's struct —
        // must never silently degrade to transcript-only.
        let broken = r#"{"mode":"sales","headline":"only this"}"#;
        for format in ["audit_md", "audit_pdf", "both_md"] {
            let err = render_export_content(&session_detail(), Some(broken), format)
                .expect_err("should fail loudly");
            let msg = err.to_string();
            assert!(msg.contains("could not be parsed"), "msg: {msg}");
            assert!(msg.contains("sales"), "msg: {msg}");
        }
    }

    #[test]
    fn unknown_audit_mode_errors_loudly() {
        let weird = r#"{"mode":"haggling","headline":"x"}"#;
        let err = render_export_content(&session_detail(), Some(weird), "audit_md")
            .expect_err("should fail loudly");
        assert!(err.to_string().contains("haggling"));
    }

    #[test]
    fn missing_audit_keeps_existing_behavior() {
        for format in ["audit_md", "audit_pdf"] {
            let err = render_export_content(&session_detail(), None, format)
                .expect_err("should report missing audit");
            assert!(err.to_string().contains("no audit generated yet"));
        }
        // both_md without any audit row stays a transcript-only export.
        let out = md(render_export_content(&session_detail(), None, "both_md"));
        assert!(out.contains("## Transcript"));
        assert!(!out.contains("Methodology Audit"));
    }

    #[test]
    fn transcript_formats_ignore_broken_audit() {
        let broken = r#"{"mode":"sales","headline":"only this"}"#;
        for format in ["transcript_md", "transcript_txt", "transcript_coaching_md"] {
            let bytes = render_export_content(&session_detail(), Some(broken), format)
                .expect("transcript export should not depend on the audit");
            assert!(!bytes.is_empty());
        }
    }

    #[test]
    fn unknown_format_errors() {
        let err = render_export_content(&session_detail(), None, "carrier_pigeon")
            .expect_err("should reject unknown formats");
        assert!(err.to_string().contains("carrier_pigeon"));
    }

    #[test]
    fn transcript_export_substitutes_seat_labels() {
        // Calls the real (5-arg) renderer to confirm the founder channel
        // takes the mode's user_label rather than the hardcoded FOUNDER.
        let out = md(super::render_export_content(
            &session_detail(),
            None,
            "transcript_md",
            "VC",
            "FOUNDER",
        ));
        assert!(out.contains("VC:"), "user_label not applied: {out}");
        assert!(!out.contains("FOUNDER:"), "stale FOUNDER token: {out}");
    }

    #[test]
    fn export_error_codes_are_stable_telemetry_slugs() {
        // These slugs are mirrored in the backend Zod schema's docs and the
        // metrics dashboard; renaming one silently forks the metric.
        assert_eq!(ExportError::AuditMissing.code(), "audit_missing");
        assert_eq!(
            ExportError::AuditParseFailed {
                mode: "sales".into()
            }
            .code(),
            "audit_parse_failed"
        );
        assert_eq!(ExportError::PdfRender("x".into()).code(), "pdf_render");
        assert_eq!(ExportError::UnknownFormat("x".into()).code(), "unknown");
        assert_eq!(ExportError::Db("x".into()).code(), "db");
        assert_eq!(ExportError::Task("x".into()).code(), "unknown");
        assert_eq!(
            ExportError::FsWrite {
                path: "p".into(),
                err: "e".into()
            }
            .code(),
            "fs_write"
        );
        assert_eq!(ExportError::Utf8("x".into()).code(), "utf8");
        // Deterministic client-side rejection gets its own code: if a UI
        // regression re-enables Copy for PDF, it must not surface as an
        // unexplained `unknown` spike.
        assert_eq!(ExportError::NotCopyable.code(), "not_copyable");
    }

    /// The duplicate-generation race: opening the report tab while the
    /// post-stop pipeline runs must not start a second full pipeline.
    #[test]
    fn audit_in_flight_guard_dedupes_and_releases_on_drop() {
        let g1 = try_begin_audit_generation("sess_guard_test");
        assert!(g1.is_some(), "first registration wins");
        assert!(
            try_begin_audit_generation("sess_guard_test").is_none(),
            "concurrent duplicate refused"
        );
        let g2 = try_begin_audit_generation("sess_guard_other");
        assert!(g2.is_some(), "other sessions unaffected");
        drop(g1);
        assert!(
            try_begin_audit_generation("sess_guard_test").is_some(),
            "released on drop — deliberate re-runs work"
        );
    }

    // ── Pass 2: flex reports + classification injection ──────────────

    fn test_classification() -> crate::audit::classify::Classification {
        crate::audit::classify::Classification {
            call_type: crate::audit::classify::CallTypeSlug::Other,
            call_type_label: "vendor evaluation".into(),
            confidence: crate::audit::classify::Confidence::High,
            real_call: true,
            reasoning: "THEM is selling to YOU.".into(),
            selling_party: Some(crate::audit::classify::SellingParty::Them),
            overridden: false,
            user_name: None,
            counterpart_name: None,
            counterpart_role: None,
        }
    }

    fn flex_audit_json(frame: crate::audit::classify::FlexFrame) -> String {
        serde_json::to_string(&crate::audit::flex::FlexAudit {
            id: "aud_f".into(),
            session_id: "sess_1".into(),
            created_at: "2026-06-01T11:00:00Z".into(),
            mode: "flex".into(),
            frame,
            call_type_label: Some("vendor evaluation".into()),
            call_summary: None,
            headline: "You ran the demo well but never asked about their rollout timeline.".into(),
            summary: "- They run bake-offs\n- Security review is the gate".into(),
            vitals: crate::audit::flex::FlexVitals {
                talk_ratio: 0.62,
                user_question_count: 4,
                counterpart_question_count: 2,
                duration_sec: 1800,
                unanswered_question_count: Some(1),
            },
            observations: vec![crate::audit::flex::FlexObservation {
                timestamp: "12:04".into(),
                kind: "neutral".into(),
                headline: "Their SLA question went unanswered".into(),
                quote: "what's your SLA?".into(),
                commentary: "The topic moved to pricing before this landed.".into(),
            }],
            open_loops: vec![crate::audit::flex::FlexOpenLoop {
                text: "send the security docs".into(),
                resolved: false,
            }],
            next_steps_assessment: Some("No concrete next step was set.".into()),
            recommended_next_steps: vec!["Send the security docs today".into()],
            classification: test_classification(),
        })
        .unwrap()
    }

    #[test]
    fn flex_audit_md_renders_without_any_scorecard() {
        let out = md(render_export_content(
            &session_detail(),
            Some(&flex_audit_json(crate::audit::classify::FlexFrame::Typed)),
            "audit_md",
        ));
        assert!(out.contains("# Call Report — vendor evaluation"));
        assert!(out.contains("You spoke 62% of the time"));
        assert!(out.contains("1 went unanswered"));
        assert!(out.contains("send the security docs"));
        assert!(out.contains("Classified as vendor evaluation · high confidence"));
        // The hard guardrail, verified at the export surface: no grades.
        for forbidden in ["Scorecard", "MEDDIC", "SPIN", "/10", "score:"] {
            assert!(!out.contains(forbidden), "flex export contains {forbidden}");
        }
    }

    #[test]
    fn flex_not_a_call_md_is_honest() {
        let out = md(render_export_content(
            &session_detail(),
            Some(&flex_audit_json(crate::audit::classify::FlexFrame::NotACall)),
            "audit_md",
        ));
        assert!(out.contains("not a real call"));
    }

    #[test]
    fn flex_audit_pdf_renders() {
        let bytes = render_export_content(
            &session_detail(),
            Some(&flex_audit_json(crate::audit::classify::FlexFrame::Structural)),
            "audit_pdf",
        )
        .expect("flex pdf should render");
        assert!(bytes.starts_with(b"%PDF"));
    }

    /// The Pass 2 injection regression (verified against every real read
    /// path): tier-1 audits get a `classification` key injected into their
    /// stored JSON. This must stay invisible to the typed export parse —
    /// if a future struct gains `deny_unknown_fields` or a consumer starts
    /// round-tripping stored blobs, this fails loudly.
    #[test]
    fn tier1_audits_with_injected_classification_still_parse_and_render() {
        let c = test_classification();
        for (json, expect_md) in [
            (discovery_audit_json(), "Strong specificity"),
            (sales_audit_json(), "Qualified pain"),
            (fundraising_audit_json(), "investor"),
            (custom_audit_json(), "Call Audit"),
        ] {
            let injected = inject_classification(&json, &c);
            assert!(
                injected.contains("\"classification\""),
                "injection must add the key"
            );
            let parsed = parse_stored_audit(&injected)
                .expect("injected classification must not break the typed parse");
            // The exact same render path the export UI hits.
            let out = render_parsed_audit_md(&parsed);
            assert!(
                out.to_lowercase().contains(&expect_md.to_lowercase()),
                "render lost content after injection: wanted {expect_md}"
            );
        }
    }
}

#[cfg(test)]
mod counterpart_key_tests {
    use super::*;

    fn prep(domain: Option<&str>, disabled: bool) -> store::EventPrepRow {
        store::EventPrepRow {
            event_id: "ev-1".to_string(),
            notes: None,
            company_domain: domain.map(str::to_string),
            counterpart_disabled: disabled,
            updated_at: "2026-08-10T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn disabled_prep_beats_a_derived_key() {
        let p = prep(None, true);
        assert_eq!(
            resolve_counterpart_key(Some(&p), Some("acme.com".to_string())),
            None
        );
    }

    #[test]
    fn disabled_prep_beats_its_own_saved_domain() {
        let p = prep(Some("acme.com"), true);
        assert_eq!(resolve_counterpart_key(Some(&p), None), None);
    }

    #[test]
    fn legacy_saved_domain_still_wins_over_derived() {
        let p = prep(Some("acme.com"), false);
        assert_eq!(
            resolve_counterpart_key(Some(&p), Some("other.com".to_string())),
            Some("acme.com".to_string())
        );
    }

    #[test]
    fn derived_key_is_used_when_no_prep_exists() {
        assert_eq!(
            resolve_counterpart_key(None, Some("acme.com".to_string())),
            Some("acme.com".to_string())
        );
    }
}
