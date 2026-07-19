# Software AEC Validation Spike — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Prove offline whether a reference-based echo canceller (raw mic + system audio as far-end reference) keeps founder-channel attribution as clean as VPIO, so VPIO — which starves the shared mic and breaks real calls on speakers — can later be replaced.

**Architecture:** Two parts. (A) Small mods to the existing `AudioDebugCapture` path in `src-tauri` so that, when enabled, it forces the *raw* cpal mic (not VPIO) and tees the pre-processing mic + system frames to a stereo WAV. (B) A new dev-only workspace crate `nugget-aec-spike` that reads that WAV, runs AEC with a swept stream-delay, and reports echo-reduction / founder-preservation / attribution metrics.

**Tech Stack:** Rust. Existing: the stereo forwarder in `commands.rs`, `AudioDebugCapture`, `audio/macos.rs` mic selection. New: `hound` (WAV I/O in the spike crate), an AEC binding (primary `webrtc-audio-processing`; the existing `sonora` API in `audio/aec.rs` is the reference API shape and a zero-build-dep fallback).

**Spec:** `docs/superpowers/specs/2026-07-17-aec-validation-spike-design.md`

## Global Constraints

- **Dev-only, never bundled.** The spike crate is a standalone workspace member, NOT a `[[bin]]` in the `nugget` app package (the macOS release bundler enumerates app-package bins and fails — same rule as `eval/`, `spike/`, `practice-spike/`). It does NOT depend on the `nugget` lib.
- **Raw audio is dev-gated.** Raw-audio capture to disk only ever happens when the `NUGGET_AUDIO_DEBUG_DIR` env var is set (existing debug-capture precedent; ephemeral, dev machines only). No default-path behavior changes when it is unset.
- **macOS only.** All capture changes are `#[cfg(target_os = "macos")]`. Windows' `eCommunications` endpoint already does driver-level AEC — untouched.
- **No change to the shipped pipeline.** When the env vars are unset, behavior is byte-for-byte identical to today.
- **Provider keys** for the optional transcription step come from `SPEECHMATICS_API_KEY` / a gitignored `apps/desktop/aec-spike/.env` — never hard-coded.

---

## Task 1: Force the raw mic when capturing (Component A)

**Why:** On the default macOS path the mic is captured through VPIO (`start_voice_processed_mic_into`), so it is *already* echo-cancelled — nothing for the spike's AEC to remove. The capture must instead grab the raw cpal mic (echo intact). Gate this on a dedicated env var so the shipped path is untouched.

**Files:**
- Modify: `apps/desktop/src-tauri/src/audio/macos.rs` (`start_mic_into`, around line 245)
- Test: `apps/desktop/src-tauri/src/audio/macos.rs` (inline `#[cfg(test)]`)

**Interfaces:**
- Produces: `fn capture_forces_raw_mic() -> bool` — true iff `NUGGET_CAPTURE_RAW_MIC` is set to a truthy value. `start_mic_into` consults it and, when true, skips VPIO and uses `start_cpal_mic_into` directly.

- [ ] **Step 1: Write the failing test**

```rust
#[cfg(test)]
mod capture_raw_mic_tests {
    use super::*;

    #[test]
    fn parses_truthy_env_values() {
        assert!(raw_mic_env_truthy(Some("1")));
        assert!(raw_mic_env_truthy(Some("true")));
        assert!(!raw_mic_env_truthy(Some("0")));
        assert!(!raw_mic_env_truthy(Some("")));
        assert!(!raw_mic_env_truthy(None));
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p nugget --lib capture_raw_mic_tests`
Expected: FAIL — `raw_mic_env_truthy` not found.

- [ ] **Step 3: Write minimal implementation**

Add near the top of `audio/macos.rs`:

```rust
/// True when a truthy value is present. Split from `capture_forces_raw_mic`
/// so the parse rule is unit-testable without touching the process env.
fn raw_mic_env_truthy(v: Option<&str>) -> bool {
    matches!(v, Some("1") | Some("true") | Some("TRUE") | Some("yes"))
}

/// The AEC spike needs the raw (echo-contaminated) mic, not VPIO's
/// pre-cleaned one. Dev-only; the shipped path never sets this.
fn capture_forces_raw_mic() -> bool {
    raw_mic_env_truthy(std::env::var("NUGGET_CAPTURE_RAW_MIC").ok().as_deref())
}
```

Then in `start_mic_into`, before the VPIO attempt:

```rust
    fn start_mic_into(&mut self, chunk_tx: Sender<AudioChunk>) -> Result<()> {
        if capture_forces_raw_mic() {
            tracing::warn!("mic: NUGGET_CAPTURE_RAW_MIC set — using RAW cpal mic (AEC spike capture)");
            return self.start_cpal_mic_into(chunk_tx);
        }
        match self.start_voice_processed_mic_into(chunk_tx.clone()) {
            // ... unchanged ...
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p nugget --lib capture_raw_mic_tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/desktop/src-tauri/src/audio/macos.rs
git commit -m "feat(audio): NUGGET_CAPTURE_RAW_MIC forces raw cpal mic for AEC spike capture"
```

---

## Task 2: Tee the raw mic + system frames to the debug WAV (Component A)

**Why:** `AudioDebugCapture` currently writes `mic_out`/`sys_out` (post-gate/post-AEC). The spike needs the *pre-processing* frames. When capture is active, write the interleaved raw `mic`+`sys` for the frame so the WAV's L channel is the untouched echo-contaminated mic and R is the untouched system reference.

**Files:**
- Modify: `apps/desktop/src-tauri/src/commands.rs` (the `debug.write_audio(&pcm_i16)` call site around line 5504)

**Interfaces:**
- Consumes: the per-frame raw `mic: Vec<f32>` and `sys: Vec<f32>` already in scope in the `StereoMicSystem` branch (used to compute `mic_out`/`sys_out`); `deepgram::interleave_lr`, `deepgram::f32_to_i16`.
- Produces: a stereo WAV whose L = raw mic, R = raw system (guaranteed regardless of gate/AEC/cleanup state).

- [ ] **Step 1: Change the capture to write raw frames**

Replace the `debug.write_audio(&pcm_i16)` call (do NOT change the `interleaved`/`pcm_i16` used for the live Deepgram sink) with a raw interleave computed just for the debug sink:

```rust
                            if let Some(debug) = debug_capture.as_mut() {
                                // AEC spike wants the RAW mic + RAW system, not
                                // the gated/AEC'd mic_out. Interleave the
                                // pre-processing frames for the debug WAV only.
                                let raw_interleaved = deepgram::interleave_lr(&mic, &sys);
                                debug.write_audio(&deepgram::f32_to_i16(&raw_interleaved));
                                debug.write_metrics(&AudioDebugMetrics {
                                    // ... unchanged metrics ...
```

Note for the implementer: `mic`/`sys` are moved into `mic_out`/`sys_out` computation below on some branches — compute `raw_interleaved` *before* those moves, or clone. Confirm by reading lines 5478–5504; if `mic`/`sys` are already consumed, capture `let mic_dbg = mic.clone(); let sys_dbg = sys.clone();` right after they're formed and use those.

- [ ] **Step 2: Verify it compiles**

Run: `cargo build -p nugget`
Expected: builds clean (no move/borrow errors).

- [ ] **Step 3: Manual capture verification** (live audio — no unit test possible)

```bash
# Build + run a session on speakers, no headphones, with both envs set:
NUGGET_CAPTURE_RAW_MIC=1 NUGGET_AUDIO_DEBUG_DIR=/Users/jeanbot/discovery-test-data/aec-cap pnpm dev
# Play a talking video out the speakers, talk over it, stop the session.
```

Then confirm the WAV exists and the mic channel carries echo (both channels non-silent):

```bash
ffprobe -v error -show_entries stream=channels /Users/jeanbot/discovery-test-data/aec-cap/*.wav
ffmpeg -hide_banner -i /Users/jeanbot/discovery-test-data/aec-cap/*.wav -af "astats=metadata=1:reset=0" -f null - 2>&1 | grep -E "Channel:|RMS level dB"
```
Expected: 2 channels; BOTH channels show real RMS (mic channel is not near −75 dB), confirming raw echo is present.

- [ ] **Step 4: Commit**

```bash
git add apps/desktop/src-tauri/src/commands.rs
git commit -m "feat(audio): debug capture writes RAW mic+system frames for AEC spike"
```

---

## Task 3: Scaffold the `nugget-aec-spike` crate with WAV I/O

**Files:**
- Create: `apps/desktop/aec-spike/Cargo.toml`
- Create: `apps/desktop/aec-spike/src/main.rs`
- Create: `apps/desktop/aec-spike/src/wav.rs`
- Modify: `Cargo.toml` (workspace `members`)
- Create: `apps/desktop/aec-spike/.gitignore` (`.env`, `target/`)

**Interfaces:**
- Produces: `wav::read_stereo(path: &Path) -> anyhow::Result<StereoPcm>` where `struct StereoPcm { sample_rate: u32, left: Vec<f32>, right: Vec<f32> }` (i16 WAV samples normalized to f32 in −1.0..1.0); `wav::write_mono(path: &Path, sample_rate: u32, samples: &[f32]) -> anyhow::Result<()>`.

- [ ] **Step 1: Add the crate to the workspace**

In root `Cargo.toml` `members`, add `"apps/desktop/aec-spike"`.

Create `apps/desktop/aec-spike/Cargo.toml`:

```toml
# Dev-only offline AEC validation spike. Own workspace crate for the same
# reason as nugget-eval / nugget-diar-spike: an app-package [[bin]] breaks the
# macOS release bundler. Does NOT depend on the nugget lib.
#
# Run: cargo run -p nugget-aec-spike -- --wav <stereo.wav>
[package]
name = "nugget-aec-spike"
version.workspace = true
edition.workspace = true
authors.workspace = true
license.workspace = true

[[bin]]
name = "aec-spike"
path = "src/main.rs"

[dependencies]
anyhow = { workspace = true }
hound = "3.5"
clap = { version = "4", features = ["derive"] }
```

Create `apps/desktop/aec-spike/.gitignore`:

```
.env
target/
```

- [ ] **Step 2: Write the failing test**

Create `apps/desktop/aec-spike/src/wav.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_mono_then_reads_as_left() {
        let dir = std::env::temp_dir();
        let mono = dir.join("aec_spike_mono.wav");
        write_mono(&mono, 16_000, &[0.0, 0.5, -0.5, 0.25]).unwrap();
        // Written as a 1-channel WAV; reading it as "stereo" is invalid, so
        // read it back with a mono reader helper for the assertion.
        let back = read_mono(&mono).unwrap();
        assert_eq!(back.sample_rate, 16_000);
        assert_eq!(back.samples.len(), 4);
        assert!((back.samples[1] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn splits_interleaved_stereo_into_left_right() {
        let dir = std::env::temp_dir();
        let stereo = dir.join("aec_spike_stereo.wav");
        write_interleaved_stereo(&stereo, 16_000, &[0.1, 0.9, 0.2, 0.8]).unwrap();
        let s = read_stereo(&stereo).unwrap();
        assert_eq!(s.left, vec_close(&[0.1, 0.2]));
        assert_eq!(s.right, vec_close(&[0.9, 0.8]));
    }

    fn vec_close(v: &[f32]) -> Vec<f32> {
        // helper: round to 3dp for stable asserts
        v.iter().map(|x| (x * 1000.0).round() / 1000.0).collect()
    }
}
```

- [ ] **Step 3: Run test to verify it fails**

Run: `cargo test -p nugget-aec-spike`
Expected: FAIL — functions not defined.

- [ ] **Step 4: Implement `wav.rs`**

```rust
use anyhow::{Context, Result};
use std::path::Path;

pub struct StereoPcm {
    pub sample_rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

pub struct MonoPcm {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

const I16_MAX_F: f32 = 32768.0;

pub fn read_stereo(path: &Path) -> Result<StereoPcm> {
    let mut reader = hound::WavReader::open(path).with_context(|| format!("open {path:?}"))?;
    let spec = reader.spec();
    anyhow::ensure!(spec.channels == 2, "expected 2 channels, got {}", spec.channels);
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| s.map(|v| v as f32 / I16_MAX_F))
        .collect::<Result<_, _>>()?;
    let mut left = Vec::with_capacity(samples.len() / 2);
    let mut right = Vec::with_capacity(samples.len() / 2);
    for pair in samples.chunks_exact(2) {
        left.push(pair[0]);
        right.push(pair[1]);
    }
    Ok(StereoPcm { sample_rate: spec.sample_rate, left, right })
}

pub fn read_mono(path: &Path) -> Result<MonoPcm> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| s.map(|v| v as f32 / I16_MAX_F))
        .collect::<Result<_, _>>()?;
    Ok(MonoPcm { sample_rate: spec.sample_rate, samples })
}

fn spec(channels: u16, sample_rate: u32) -> hound::WavSpec {
    hound::WavSpec { channels, sample_rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }
}

pub fn write_mono(path: &Path, sample_rate: u32, samples: &[f32]) -> Result<()> {
    let mut w = hound::WavWriter::create(path, spec(1, sample_rate))?;
    for &s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * (I16_MAX_F - 1.0)) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

#[cfg(test)]
pub fn write_interleaved_stereo(path: &Path, sample_rate: u32, interleaved: &[f32]) -> Result<()> {
    let mut w = hound::WavWriter::create(path, spec(2, sample_rate))?;
    for &s in interleaved {
        w.write_sample((s.clamp(-1.0, 1.0) * (I16_MAX_F - 1.0)) as i16)?;
    }
    w.finalize()?;
    Ok(())
}
```

Add `mod wav;` to `src/main.rs` with a stub `fn main() {}` for now.

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p nugget-aec-spike`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml apps/desktop/aec-spike/
git commit -m "feat(aec-spike): scaffold dev-only crate with WAV read/write"
```

---

## Task 4: RMS windowing + phase inference (pure functions)

**Why:** The go/no-go metrics are measured over the recording's three phases (system-only, founder-only, overlap). Infer phase per window from channel activity so the user doesn't have to hand-mark exact timestamps.

**Files:**
- Create: `apps/desktop/aec-spike/src/analysis.rs`

**Interfaces:**
- Produces: `fn rms(samples: &[f32]) -> f32`; `fn windows(samples: &[f32], sample_rate: u32, win_ms: u32) -> Vec<(usize, usize)>` (start,end index pairs); `enum Phase { SystemOnly, FounderOnly, Overlap, Silent }`; `fn classify_window(mic_rms: f32, sys_rms: f32, floor: f32) -> Phase`.

- [ ] **Step 1: Write the failing tests**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_of_constant() {
        assert!((rms(&[0.5, 0.5, 0.5]) - 0.5).abs() < 1e-6);
        assert_eq!(rms(&[]), 0.0);
    }

    #[test]
    fn classify_uses_relative_activity() {
        let floor = 0.01;
        assert_eq!(classify_window(0.001, 0.001, floor), Phase::Silent);
        assert_eq!(classify_window(0.001, 0.20, floor), Phase::SystemOnly);
        assert_eq!(classify_window(0.30, 0.001, floor), Phase::FounderOnly);
        assert_eq!(classify_window(0.30, 0.20, floor), Phase::Overlap);
    }

    #[test]
    fn windows_cover_the_signal() {
        let w = windows(&vec![0.0; 16_000], 16_000, 100);
        assert_eq!(w.len(), 10); // 1s / 100ms
        assert_eq!(w[0], (0, 1_600));
    }
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p nugget-aec-spike analysis`
Expected: FAIL — not defined.

- [ ] **Step 3: Implement `analysis.rs`**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase { SystemOnly, FounderOnly, Overlap, Silent }

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() { return 0.0; }
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    ((sum / samples.len() as f64).sqrt()) as f32
}

pub fn windows(samples: &[f32], sample_rate: u32, win_ms: u32) -> Vec<(usize, usize)> {
    let win = (sample_rate as usize * win_ms as usize) / 1000;
    if win == 0 { return vec![]; }
    let mut out = Vec::new();
    let mut i = 0;
    while i + win <= samples.len() {
        out.push((i, i + win));
        i += win;
    }
    out
}

/// A window is founder/system "active" when its RMS clears the floor. The two
/// activities are independent, so all four combinations are meaningful.
pub fn classify_window(mic_rms: f32, sys_rms: f32, floor: f32) -> Phase {
    let founder = mic_rms >= floor;
    let system = sys_rms >= floor;
    match (founder, system) {
        (false, false) => Phase::Silent,
        (false, true) => Phase::SystemOnly,
        (true, false) => Phase::FounderOnly,
        (true, true) => Phase::Overlap,
    }
}
```

Add `mod analysis;` to `main.rs`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p nugget-aec-spike analysis`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/desktop/aec-spike/src/analysis.rs apps/desktop/aec-spike/src/main.rs
git commit -m "feat(aec-spike): RMS + phase-classification pure functions"
```

---

## Task 5: AEC module behind a simple interface

**Why:** Isolate the AEC binding behind one function so the harness/metrics are testable independent of which library, and swapping AEC3 ↔ speex ↔ sonora is a one-file change. The binding is the one point of real external-API contact — start with the `sonora` API shape already proven to compile in `src-tauri/src/audio/aec.rs` (zero system deps, fast iteration under controlled offline framing), and note the `webrtc-audio-processing` swap for the trustworthy quality number.

**Files:**
- Create: `apps/desktop/aec-spike/src/aec.rs`
- Modify: `apps/desktop/aec-spike/Cargo.toml` (add the AEC dep)

**Interfaces:**
- Produces: `fn cancel(mic: &[f32], sys: &[f32], sample_rate: u32, delay_ms: i32) -> Vec<f32>` — returns the echo-cancelled mic, same length as `mic`. `mic` and `sys` must be equal length; feeds 10 ms sub-frames render-then-capture.

- [ ] **Step 1: Add the AEC dependency**

Start with sonora (zero build deps, API already verified in `audio/aec.rs`):

```toml
sonora = "0.1"
```

(If a first run shows sonora panicking even under fixed 10 ms framing, or for the trustworthy quality measurement, swap to `webrtc-audio-processing = "0.3"` and adjust `aec.rs` — the render/capture/StreamConfig/set_stream_delay_ms shape is the same APM API. Record which binding produced the numbers in the final report.)

- [ ] **Step 2: Write the failing test**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    // A synthetic near-end (founder tone) plus an echo of the far-end should,
    // after cancellation with a matched reference, drop closer to the founder
    // tone alone than the uncancelled mic did.
    #[test]
    fn reduces_synthetic_echo() {
        let sr = 16_000u32;
        let n = sr as usize; // 1s
        let far: Vec<f32> = (0..n).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
        let founder: Vec<f32> = (0..n).map(|i| 0.2 * (i as f32 * 0.11).sin()).collect();
        // mic = founder + attenuated, delayed echo of far
        let mut mic = founder.clone();
        for i in 40..n { mic[i] += 0.5 * far[i - 40]; }

        let cleaned = cancel(&mic, &far, sr, 0);
        // Residual energy above the founder-only baseline should shrink.
        let before = crate::analysis::rms(&mic);
        let after = crate::analysis::rms(&cleaned);
        assert!(after < before, "AEC should reduce total mic energy: {after} !< {before}");
        assert_eq!(cleaned.len(), mic.len());
    }
}
```

- [ ] **Step 3: Run test to verify it fails**

Run: `cargo test -p nugget-aec-spike aec`
Expected: FAIL — `cancel` not defined.

- [ ] **Step 4: Implement `aec.rs` (sonora API shape from `audio/aec.rs`)**

```rust
use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};

/// Echo-cancel `mic` using `sys` as the far-end reference. Feeds fixed 10 ms
/// sub-frames (render then capture) — the controlled framing that avoids the
/// live frame-size panic the May integration hit. Fail-open: on any size
/// mismatch, returns the mic unchanged.
pub fn cancel(mic: &[f32], sys: &[f32], sample_rate: u32, delay_ms: i32) -> Vec<f32> {
    let sub = (sample_rate as usize) / 100; // 10ms
    if mic.len() != sys.len() || sub == 0 || mic.len() % sub != 0 {
        return mic.to_vec();
    }
    let config = Config { echo_canceller: Some(EchoCanceller::default()), ..Default::default() };
    let mut apm = AudioProcessing::builder()
        .config(config)
        .capture_config(StreamConfig::new(sample_rate, 1))
        .render_config(StreamConfig::new(sample_rate, 1))
        .build();
    if delay_ms >= 0 { apm.set_stream_delay_ms(delay_ms); }

    let mut out = vec![0.0f32; mic.len()];
    let mut render_out = vec![0.0f32; sub];
    let mut cap_out = vec![0.0f32; sub];
    let mut i = 0;
    while i + sub <= mic.len() {
        let _ = apm.process_render_f32(&[&sys[i..i + sub]], &mut [render_out.as_mut_slice()]);
        let _ = apm.process_capture_f32(&[&mic[i..i + sub]], &mut [cap_out.as_mut_slice()]);
        out[i..i + sub].copy_from_slice(&cap_out);
        i += sub;
    }
    out
}
```

- [ ] **Step 5: Run test to verify it passes**

Run: `cargo test -p nugget-aec-spike aec`
Expected: PASS. (If sonora panics here, that is itself a finding — switch to `webrtc-audio-processing` per Step 1 and re-run.)

- [ ] **Step 6: Commit**

```bash
git add apps/desktop/aec-spike/
git commit -m "feat(aec-spike): AEC cancel() behind a simple interface (sonora AEC3)"
```

---

## Task 6: Wire the harness — delay sweep, metrics report, cleaned WAV

**Why:** Produce the actual go/no-go output from a real capture: best stream delay, echo-reduction dB (system-only windows), founder-preservation dB (founder-only windows), and a cleaned-mic WAV to listen to / transcribe.

**Files:**
- Modify: `apps/desktop/aec-spike/src/main.rs`
- Create: `apps/desktop/aec-spike/src/report.rs`

**Interfaces:**
- Consumes: `wav::read_stereo`, `wav::write_mono`, `analysis::{rms, windows, classify_window, Phase}`, `aec::cancel`.
- Produces: `report::Metrics { best_delay_ms: i32, echo_reduction_db: f32, founder_preservation_db: f32, remote_leak_windows: usize }`; `fn evaluate(mic: &[f32], sys: &[f32], sample_rate: u32, delay_ms: i32) -> report::Metrics`.

- [ ] **Step 1: Write the failing test for metric math**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_reduction_is_positive_when_cleaned_is_quieter() {
        // 10x quieter ≈ 20 dB
        assert!((db_drop(0.10, 0.01) - 20.0).abs() < 0.5);
        // no change ≈ 0 dB
        assert!(db_drop(0.10, 0.10).abs() < 0.01);
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p nugget-aec-spike report`
Expected: FAIL — `db_drop` not defined.

- [ ] **Step 3: Implement `report.rs`**

```rust
use crate::analysis::{classify_window, rms, windows, Phase};

pub struct Metrics {
    pub best_delay_ms: i32,
    pub echo_reduction_db: f32,
    pub founder_preservation_db: f32,
    pub remote_leak_windows: usize,
}

/// Positive dB when `after` is quieter than `before`. Guards log(0).
pub fn db_drop(before: f32, after: f32) -> f32 {
    let b = before.max(1e-9);
    let a = after.max(1e-9);
    20.0 * (b / a).log10()
}

const FLOOR: f32 = 0.01;
const WIN_MS: u32 = 100;

/// Evaluate one delay: run AEC, then compare per-phase RMS before/after.
pub fn evaluate(mic: &[f32], sys: &[f32], sample_rate: u32, delay_ms: i32) -> Metrics {
    let cleaned = crate::aec::cancel(mic, sys, sample_rate, delay_ms);
    let wins = windows(mic, sample_rate, WIN_MS);

    let (mut echo_before, mut echo_after, mut echo_n) = (0.0f32, 0.0f32, 0u32);
    let (mut f_before, mut f_after, mut f_n) = (0.0f32, 0.0f32, 0u32);
    let mut leak = 0usize;

    for (s, e) in wins {
        let mrms = rms(&mic[s..e]);
        let srms = rms(&sys[s..e]);
        let crms = rms(&cleaned[s..e]);
        match classify_window(mrms, srms, FLOOR) {
            Phase::SystemOnly => {
                echo_before += mrms; echo_after += crms; echo_n += 1;
                if crms >= FLOOR { leak += 1; } // remote still audible on founder ch after AEC
            }
            Phase::FounderOnly => { f_before += mrms; f_after += crms; f_n += 1; }
            _ => {}
        }
    }

    let echo_reduction_db = if echo_n > 0 {
        db_drop(echo_before / echo_n as f32, echo_after / echo_n as f32)
    } else { 0.0 };
    // For founder preservation, a DROP is bad, so report the (signed) dB change.
    let founder_preservation_db = if f_n > 0 {
        -db_drop(f_before / f_n as f32, f_after / f_n as f32)
    } else { 0.0 };

    Metrics { best_delay_ms: delay_ms, echo_reduction_db, founder_preservation_db, remote_leak_windows: leak }
}
```

Add `mod report;` and `mod aec;` to `main.rs`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p nugget-aec-spike report`
Expected: PASS.

- [ ] **Step 5: Implement `main.rs` — CLI, delay sweep, output**

```rust
mod aec;
mod analysis;
mod report;
mod wav;

use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    /// Stereo WAV from the debug capture (L = raw mic, R = system reference).
    #[arg(long)]
    wav: PathBuf,
    /// Where to write the cleaned mono mic WAV.
    #[arg(long, default_value = "cleaned-mic.wav")]
    out: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let stereo = wav::read_stereo(&args.wav)?;
    println!(
        "loaded {} samples @ {} Hz ({:.1}s)",
        stereo.left.len(), stereo.sample_rate,
        stereo.left.len() as f32 / stereo.sample_rate as f32
    );

    // Sweep a small delay range; pick the delay with the best echo reduction
    // that still preserves the founder.
    let mut best: Option<report::Metrics> = None;
    for delay_ms in [0, 20, 40, 60, 80, 100, 150, 200] {
        let m = report::evaluate(&stereo.left, &stereo.right, stereo.sample_rate, delay_ms);
        println!(
            "delay {:>4}ms | echo -{:>5.1} dB | founder {:>+5.1} dB | leak windows {}",
            delay_ms, m.echo_reduction_db, m.founder_preservation_db, m.remote_leak_windows
        );
        if best.as_ref().map_or(true, |b| m.echo_reduction_db > b.echo_reduction_db) {
            best = Some(m);
        }
    }

    let best = best.expect("at least one delay evaluated");
    let cleaned = aec::cancel(&stereo.left, &stereo.right, stereo.sample_rate, best.best_delay_ms);
    wav::write_mono(&args.out, stereo.sample_rate, &cleaned)?;

    println!("\n=== GO/NO-GO (best delay {}ms) ===", best.best_delay_ms);
    println!("echo reduction:        {:.1} dB   (target >= 20)", best.echo_reduction_db);
    println!("founder preservation:  {:+.1} dB   (target near 0)", best.founder_preservation_db);
    println!("remote-leak windows:   {}   (target 0)", best.remote_leak_windows);
    println!("cleaned mic written to {:?} — listen / transcribe to confirm attribution", args.out);
    Ok(())
}
```

- [ ] **Step 6: Build + run against the real capture**

Run:
```bash
cargo run -p nugget-aec-spike -- --wav /Users/jeanbot/discovery-test-data/aec-cap/*.wav
```
Expected: prints the delay sweep + a GO/NO-GO block, writes `cleaned-mic.wav`.

- [ ] **Step 7: Commit**

```bash
git add apps/desktop/aec-spike/
git commit -m "feat(aec-spike): delay sweep + go/no-go metrics + cleaned-mic output"
```

---

## Task 7: Attribution confirmation via transcription (optional, the real proof)

**Why:** RMS reduction is the mechanistic proxy; the product question is whether the *transcript* stops attributing the remote to the founder. Transcribe the cleaned mic and confirm the system-only window carries ~0 remote words. Optional because a clear RMS pass/fail may already decide go/no-go — but this is the honest final check.

**Files:**
- Create: `apps/desktop/aec-spike/src/transcribe.rs`
- Modify: `apps/desktop/aec-spike/Cargo.toml` (tokio, the WS client deps — mirror `apps/desktop/spike/Cargo.toml`)
- Modify: `apps/desktop/aec-spike/src/main.rs` (a `--transcribe` flag)

**Interfaces:**
- Consumes: `SPEECHMATICS_API_KEY` from env/.env.
- Produces: `async fn transcribe_mono(samples: &[f32], sample_rate: u32) -> Result<Vec<String>>` returning recognized words; the CLI prints the word count for the cleaned mic.

- [ ] **Step 1: Copy the provider-client pattern**

Read `apps/desktop/spike/src/` for the existing Speechmatics streaming client (it already mints a token / opens the WS / parses finals) and adapt a minimal mono-file version here. Do NOT depend on the nugget lib.

- [ ] **Step 2: Add deps mirroring the diar-spike**

```toml
tokio = { workspace = true }
tokio-tungstenite = { workspace = true }
serde = { workspace = true }
serde_json = { workspace = true }
futures = "0.3"
dotenvy = "0.15"
```

- [ ] **Step 3: Manual verification (real network, no unit test)**

Run:
```bash
cargo run -p nugget-aec-spike -- --wav <capture>.wav --transcribe
```
Expected: prints recognized words for the cleaned mic; during the system-only span, ~0 remote words → attribution clean. Compare against transcribing `stereo.left` (raw mic) directly, which should show the remote's words leaking.

- [ ] **Step 4: Commit**

```bash
git add apps/desktop/aec-spike/
git commit -m "feat(aec-spike): optional Speechmatics transcription of cleaned mic for attribution check"
```

---

## Task 8: Record the results into the decision log

**Files:**
- Modify: `docs/DECISIONS.md` (append findings to the 2026-07-16/17 VPIO thread)
- Modify: `docs/superpowers/specs/2026-07-17-aec-validation-spike-design.md` (status → done, with the numbers)

- [ ] **Step 1: Run the full spike on the real recording and capture numbers**

Record: best delay, echo-reduction dB, founder-preservation dB, leak windows, transcription word counts, and which AEC binding produced them.

- [ ] **Step 2: Write the outcome**

Append a dated entry summarizing whether AEC met the go/no-go bar, the stable-delay finding, and the recommendation (proceed to live-swap spec, or hold with VPIO). No placeholders — the actual measured numbers.

- [ ] **Step 3: Commit**

```bash
git add docs/DECISIONS.md docs/superpowers/specs/2026-07-17-aec-validation-spike-design.md
git commit -m "docs: software-AEC spike results + go/no-go outcome"
```

---

## Self-review notes

- **Spec coverage:** Component A (capture) → Tasks 1–2; Component B (offline crate) → Tasks 3–6; recording protocol → exercised in Task 2 Step 3 + Task 6 Step 6; go/no-go criteria → Task 6 (RMS) + Task 7 (attribution); AEC library evaluation → Task 5 Step 1; testing → unit tests in Tasks 3–6, manual/real-audio in 2/6/7; out-of-scope items (live swap, shippable-AEC) correctly absent.
- **Alignment risk** (the spec's primary risk) → Task 6 delay sweep + the "stable delay" check reported in Task 8.
- **Binding uncertainty** is the one honestly-exploratory point (Task 5) — the interface isolates it, and sonora's API is taken verbatim from the working `audio/aec.rs`, with the `webrtc-audio-processing` swap called out explicitly.
