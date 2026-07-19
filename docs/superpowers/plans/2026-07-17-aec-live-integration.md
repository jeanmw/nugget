# Software AEC Live Integration — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace macOS VPIO mic capture with single-clock ScreenCaptureKit capture + streaming libwebrtc AEC3 on the live call path (Apple Silicon / macOS 15+), so the founder's mic is echo-cancelled by us without VPIO's shared-device starvation.

**Architecture:** One SCStream captures mic+system PTS-aligned → helper streams interleaved L=mic/R=system f32 to stdout → a new Rust reader deinterleaves and runs streaming AEC3 at that aligned boundary → emits cleaned `Microphone` + raw `SystemOutput` `AudioChunk`s into the existing forwarder, unchanged downstream.

**Tech Stack:** Rust (`webrtc-audio-processing` bundled, already a deps entry — aarch64-macOS-scoped), Swift (ScreenCaptureKit `captureMicrophone`), the existing `MacOSAudioSource` + forwarder.

**Spec:** `docs/superpowers/specs/2026-07-17-aec-live-integration-design.md`

## Global Constraints

- **Apple Silicon + macOS 15+ only.** libwebrtc + `aec3` are `#[cfg(all(target_os = "macos", target_arch = "aarch64"))]`. Eligibility is ALSO a **runtime** OS check (a macOS-15-SDK binary runs on macOS 14). Anything else → the current path (VPIO/cpal), unchanged.
- **VPIO is kept as the fallback** — do not delete `start_voice_processed_mic_into` / `MicCapture`.
- **Fail-open, always.** No path may drop founder audio: AEC error → raw mic; helper/first-frame failure → fall back to the current capture; never panic in the audio loop.
- **Downstream is unchanged.** Cleaned mic + system arrive as the same two `AudioChunk` channels (`AudioChannel::Microphone` / `AudioChannel::SystemOutput`) the forwarder already consumes; do not alter the forwarder's transcription framing.
- **Windows untouched.** Driver-level AEC on `eCommunications` already handles it.
- **Telemetry: counts/enums/bools only** (no content), per the repo rule.
- **Conventions:** `tracing` (no println in lib code); comments explain WHY not WHAT; explicit return types on exported fns.

---

## Task 1: Streaming `Aec3` struct in `audio/aec3.rs`; remove the selftest probe

**Files:**
- Modify: `apps/desktop/src-tauri/src/audio/aec3.rs`
- Modify: `apps/desktop/src-tauri/src/lib.rs` (remove the `aec3::selftest()` startup probe added by the de-risk)

**Interfaces:**
- Produces: `pub struct Aec3` with `pub fn new(sample_rate: u32) -> anyhow::Result<Aec3>` and `pub fn process_frame(&mut self, mic: &[f32], sys: &[f32]) -> Vec<f32>` — feeds ONE 10 ms render(sys)+capture(mic) pair to a persistent `Processor`; `mic`/`sys` must be `sample_rate/100` samples; fail-open returns `mic.to_vec()` on length mismatch or processor error. Same `EchoCanceller::Full` config validated in `aec-spike`.

- [ ] **Step 1: Write the failing test**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_frame_reduces_synthetic_echo_over_time() {
        let sr = 16_000u32;
        let sub = (sr / 100) as usize; // 160
        let mut aec = Aec3::new(sr).unwrap();
        // Feed 1s of: mic = founder tone + delayed echo of far; far = its own tone.
        let n = sr as usize;
        let far: Vec<f32> = (0..n).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
        let founder: Vec<f32> = (0..n).map(|i| 0.2 * (i as f32 * 0.11).sin()).collect();
        let mut mic = founder.clone();
        for i in 40..n { mic[i] += 0.5 * far[i - 40]; }

        let mut cleaned = Vec::with_capacity(n);
        let mut i = 0;
        while i + sub <= n {
            cleaned.extend(aec.process_frame(&mic[i..i + sub], &far[i..i + sub]));
            i += sub;
        }
        // After the adaptive filter converges, the back half should be quieter
        // than the same span of the raw mic.
        let raw_back = crate::audio::aec3::rms(&mic[n / 2..i]);
        let cln_back = crate::audio::aec3::rms(&cleaned[n / 2..]);
        assert!(cln_back < raw_back, "AEC should reduce echo after convergence: {cln_back} !< {raw_back}");
    }

    #[test]
    fn process_frame_fails_open_on_bad_length() {
        let mut aec = Aec3::new(16_000).unwrap();
        let mic = vec![0.1f32; 100]; // not a multiple of 160
        assert_eq!(aec.process_frame(&mic, &vec![0.0; 100]), mic);
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p nugget --lib audio::aec3`
Expected: FAIL — `Aec3` / `rms` not defined.

- [ ] **Step 3: Implement the streaming struct**

Replace the body of `aec3.rs` (keep the module doc, drop `selftest`):

```rust
use anyhow::Result;
use webrtc_audio_processing::config::EchoCanceller;
use webrtc_audio_processing::{Config, Processor};

/// Persistent streaming AEC3 for the live capture path. One instance per
/// session; `process_frame` feeds fixed 10 ms render(system)+capture(mic)
/// pairs to the adaptive canceller. Fail-open: never drops the founder's mic.
pub struct Aec3 {
    processor: Processor,
    sub: usize,
    render: Vec<Vec<f32>>,
    capture: Vec<Vec<f32>>,
}

impl Aec3 {
    pub fn new(sample_rate: u32) -> Result<Aec3> {
        let sub = (sample_rate as usize) / 100;
        anyhow::ensure!(sub > 0, "sample_rate too low for 10ms frames");
        let processor = Processor::new(sample_rate)
            .map_err(|e| anyhow::anyhow!("webrtc AudioProcessing init failed: {e:?}"))?;
        processor.set_config(Config {
            echo_canceller: Some(EchoCanceller::Full { stream_delay_ms: None }),
            ..Default::default()
        });
        Ok(Aec3 {
            processor,
            sub,
            render: vec![vec![0.0; sub]],
            capture: vec![vec![0.0; sub]],
        })
    }

    /// Echo-cancel one 10 ms mic frame using the paired system frame as the
    /// far-end reference. On any size mismatch or processor error, returns the
    /// raw mic unchanged (fail-open — founder audio is never dropped).
    pub fn process_frame(&mut self, mic: &[f32], sys: &[f32]) -> Vec<f32> {
        if mic.len() != self.sub || sys.len() != self.sub {
            return mic.to_vec();
        }
        self.render[0].copy_from_slice(sys);
        self.capture[0].copy_from_slice(mic);
        if self.processor.process_render_frame(&mut self.render).is_err()
            || self.processor.process_capture_frame(&mut self.capture).is_err()
        {
            return mic.to_vec();
        }
        self.capture[0].clone()
    }
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() { return 0.0; }
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    ((sum / samples.len() as f64).sqrt()) as f32
}
```

In `lib.rs`, remove the de-risk probe block (`#[cfg(all(target_os = "macos", target_arch = "aarch64"))] tracing::info!(ok = crate::audio::aec3::selftest(), ...)`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p nugget --lib audio::aec3`
Expected: PASS (2 tests).

- [ ] **Step 5: Commit**

```bash
git add apps/desktop/src-tauri/src/audio/aec3.rs apps/desktop/src-tauri/src/lib.rs
git commit -m "feat(audio): streaming Aec3 (process_frame) for live AEC; drop selftest probe"
```

---

## Task 2: Helper `--synced-capture-stream` mode (interleaved mic+system to stdout)

**Files:**
- Modify: `apps/desktop/src-tauri/src/audio/../helpers/audio-capture/Sources/main.swift` (i.e. `apps/desktop/src-tauri/helpers/audio-capture/Sources/main.swift`)

**Interfaces:**
- Produces: a helper mode `--synced-capture-stream` that runs the existing `SyncedCapture` single-SCStream pipeline but, instead of accumulating to a WAV, writes **interleaved f32 frames (L=mic, R=system) to stdout** continuously, and prints `SAMPLE_RATE:16000` to stderr once at start (same handshake the Rust parent reads for the mono modes). Reuses the PTS-alignment + 16 kHz conversion already in `SyncedCapture`.

- [ ] **Step 1: Add a streaming sink to SyncedCapture**

Refactor `SyncedCapture` so its per-frame aligned mic/system samples can be emitted incrementally rather than only flushed on stop. Simplest correct approach that preserves alignment: keep the PTS-placed timelines, and a background pump that, on a fixed cadence (e.g. every 100 ms), emits the aligned prefix that BOTH channels now cover (min of the two filled lengths), interleaves it L=mic/R=system as f32, writes to stdout via `FileHandle.standardOutput`, and advances a `flushedFrames` cursor. This guarantees stdout only ever carries sample-aligned pairs. Print `SAMPLE_RATE:16000` to stderr once before `startCapture` (mirror `AudioCapture`). On stop, flush the remaining aligned prefix. Add an `--synced-capture-stream` arg branch in the entry point (before the existing `--synced-capture` WAV branch), sharing the class; the WAV mode stays for offline use.

(Full code: model the stdout write on `AudioCapture.stream(...)`'s `FileHandle.standardOutput.write(data)`; model the entry-point wiring + signal handling on the existing `--synced-capture` block. Keep `@available(macOS 15.0, *)`.)

- [ ] **Step 2: Build the helper**

Run: `cd apps/desktop/src-tauri/helpers/audio-capture && swift build -c release 2>&1 | tail -5`
Expected: `Build complete!` (Sendable-capture warnings OK).

- [ ] **Step 3: Manual smoke check (live audio — no unit test)**

```bash
# ~5s, speakers, some audio playing; confirm it emits bytes and a clean stop
BIN=apps/desktop/src-tauri/helpers/audio-capture/.build/release/nugget-audio-capture
$BIN --synced-capture-stream > /tmp/synced_stream.raw 2>/tmp/synced_stream.err &
sleep 5; kill -INT %1; sleep 1
echo "stderr:"; cat /tmp/synced_stream.err
echo "bytes captured: $(stat -f%z /tmp/synced_stream.raw)"
```
Expected: stderr shows `SAMPLE_RATE:16000` + `STATUS:capturing`; the raw file is non-trivial (interleaved f32, i.e. bytes ≈ 2ch·4B·16000·~5s). (Permissions may prompt on first run — grant + rerun.)

- [ ] **Step 4: Commit**

```bash
git add apps/desktop/src-tauri/helpers/audio-capture/Sources/main.swift
git commit -m "feat(audio): --synced-capture-stream — interleaved mic+system to stdout"
```

---

## Task 3: Rust `start_synced_capture_into` + eligibility + wire into `start()`

**Files:**
- Modify: `apps/desktop/src-tauri/src/audio/macos.rs`

**Interfaces:**
- Consumes: `crate::audio::aec3::Aec3` (Task 1); the `--synced-capture-stream` helper (Task 2); existing `AudioChunk` / `AudioChannel` / `chunk_tx` plumbing.
- Produces: `fn synced_capture_eligible() -> bool` (pure-ish: `cfg!(target_arch=aarch64)` + runtime `macos_major() >= 15` + helper present); `fn start_synced_capture_into(&mut self, chunk_tx: Sender<AudioChunk>, bypass_aec: bool) -> Result<()>` — spawns the streaming helper, reads interleaved f32, deinterleaves into 10 ms mic/system frames, runs `Aec3::process_frame` (unless `bypass_aec`), and sends cleaned `Microphone` + raw `SystemOutput` chunks. `start()` uses it when eligible, else the current system+mic path.

- [ ] **Step 1: Write the failing test for eligibility parsing**

```rust
#[cfg(test)]
mod synced_eligibility_tests {
    use super::*;

    #[test]
    fn parses_macos_major_version() {
        assert_eq!(macos_major_from("15.4.1"), Some(15));
        assert_eq!(macos_major_from("14.7"), Some(14));
        assert_eq!(macos_major_from("26.0"), Some(26));
        assert_eq!(macos_major_from("garbage"), None);
    }

    #[test]
    fn eligible_requires_macos_15_plus() {
        assert!(synced_eligible_for(true, Some(15), true));
        assert!(synced_eligible_for(true, Some(26), true));
        assert!(!synced_eligible_for(true, Some(14), true));   // too old
        assert!(!synced_eligible_for(false, Some(15), true));  // not aarch64
        assert!(!synced_eligible_for(true, None, true));       // unknown version
        assert!(!synced_eligible_for(true, Some(15), false));  // helper missing
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p nugget --lib synced_eligibility`
Expected: FAIL — functions not defined.

- [ ] **Step 3: Implement eligibility helpers + the pure predicate**

```rust
/// Parse the major version from an `sw_vers -productVersion` style string.
fn macos_major_from(v: &str) -> Option<u32> {
    v.split('.').next()?.parse().ok()
}

/// Pure predicate, separated for unit testing. `is_aarch64` = build arch;
/// `macos_major` = runtime OS major; `helper_present` = synced helper found.
fn synced_eligible_for(is_aarch64: bool, macos_major: Option<u32>, helper_present: bool) -> bool {
    is_aarch64 && helper_present && matches!(macos_major, Some(m) if m >= 15)
}

fn synced_capture_eligible() -> bool {
    synced_eligible_for(
        cfg!(target_arch = "aarch64"),
        std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| macos_major_from(s.trim())),
        Self::find_helper_binary().is_some(),
    )
}
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p nugget --lib synced_eligibility`
Expected: PASS.

- [ ] **Step 5: Implement `start_synced_capture_into` + wire into `start()`**

Add `start_synced_capture_into` modeled on `start_system_audio_into` (spawn helper with `--synced-capture-stream`, read the `SAMPLE_RATE:` handshake off stderr, spawn a stdout reader thread). In the reader: accumulate stdout bytes into f32, deinterleave (even idx → mic, odd → system), buffer into `sub`-sized (160) paired frames, `Aec3::process_frame` per pair (skip when `bypass_aec`), and `chunk_tx.try_send` a `Microphone` chunk (cleaned) + a `SystemOutput` chunk (raw system) each frame. `#[cfg(all(target_os = "macos", target_arch = "aarch64"))]` on the AEC3 usage.

In `start()` (line ~548), before the current system+mic block:

```rust
        #[cfg(target_arch = "aarch64")]
        if Self::synced_capture_eligible() {
            let bypass = output_is_headphones(); // Task 4; until then, always false
            match self.start_synced_capture_into(chunk_tx.clone(), bypass).await {
                Ok(()) => {
                    drop(chunk_tx);
                    tracing::info!(bypass_aec = bypass, "audio layout: stereo (single-clock SCK + AEC3)");
                    // return StartedAudio { rx: chunk_rx, layout: AudioLayout::StereoMicSystem, .. }
                    return Ok(/* StartedAudio as the existing (true,true) arm builds it */);
                }
                Err(e) => tracing::warn!("synced capture failed ({e}); falling back to VPIO/system path"),
            }
        }
```
(Match the exact `StartedAudio` construction the existing `(true, true)` arm uses — read lines ~576–600 and mirror it.)

- [ ] **Step 6: Verify build + existing tests**

Run: `cargo build -p nugget && cargo test -p nugget --lib audio::`
Expected: builds clean; aec3 + eligibility tests pass.

- [ ] **Step 7: Manual real-audio check (dev)**

Run a live session (`pnpm dev:local` per DEVELOPMENT.md), speakers, and confirm the log shows `audio layout: stereo (single-clock SCK + AEC3)` and the transcript attributes speaker audio to the prospect (not the founder). Do NOT block on this in the plan — it's the dogfood gate (Task 6).

- [ ] **Step 8: Commit**

```bash
git add apps/desktop/src-tauri/src/audio/macos.rs
git commit -m "feat(audio): single-clock SCK capture + streaming AEC3 on macOS 15+ arm64, VPIO fallback"
```

---

## Task 4: Headphone bypass (skip AEC when not on built-in speakers)

**Files:**
- Modify: `apps/desktop/src-tauri/src/audio/macos.rs`

**Interfaces:**
- Produces: `fn output_is_headphones() -> bool` — true when the current default output is NOT the built-in speakers (headphones/AirPods/external → no acoustic echo path → bypass AEC). Used by `start()` to pass `bypass_aec` into `start_synced_capture_into`.

- [ ] **Step 1: Write the failing test for the classifier**

```rust
#[cfg(test)]
mod output_route_tests {
    use super::*;
    #[test]
    fn classifies_builtin_speakers_as_not_headphones() {
        assert!(!output_route_is_headphones("MacBook Pro Speakers"));
        assert!(!output_route_is_headphones("Studio Display Speakers")); // external speakers still echo
        assert!(output_route_is_headphones("AirPods Pro"));
        assert!(output_route_is_headphones("Jean's AirPods"));
        assert!(output_route_is_headphones("External Headphones"));
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p nugget --lib output_route`
Expected: FAIL.

- [ ] **Step 3: Implement the classifier + the CoreAudio query**

```rust
/// Heuristic: only the built-in / external *speaker* routes create an acoustic
/// echo path into the mic. Headphone/earbud routes don't, so AEC should be
/// bypassed there. Conservative: unknown names are treated as speakers (AEC on)
/// — a missed bypass only spends CPU, while a wrong bypass would leak echo.
fn output_route_is_headphones(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("airpod") || n.contains("headphone") || n.contains("earbud") || n.contains("beats")
}

fn output_is_headphones() -> bool {
    let (_input, output) = current_default_audio_device_names();
    output.map(|n| output_route_is_headphones(&n)).unwrap_or(false)
}
```
Then set `bypass` in `start()` to `output_is_headphones()` (replacing the `false` placeholder from Task 3).

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p nugget --lib output_route`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/desktop/src-tauri/src/audio/macos.rs
git commit -m "feat(audio): bypass AEC on headphone output routes (no echo path)"
```

---

## Task 5: Telemetry — capture path on `session_ended`

**Files:**
- Modify: `apps/desktop/src-tauri/src/telemetry/events.rs`
- Modify: `apps/desktop/src-tauri/src/commands.rs` (populate at session end)
- Modify: `services/backend/src/routes/telemetry.ts` (accept the new enum field)

**Interfaces:**
- Produces: `SessionEndedAttrs.capture_path: Option<CapturePath>` where `enum CapturePath { SyncedAec3, SyncedAec3HeadphoneBypass, Vpio, CpalFallback }` — records which macOS capture path actually ran. Numbers/enums only (no content).

- [ ] **Step 1: Add the enum + field (Rust)**

Add `CapturePath` (serde `rename_all = "snake_case"`) near the other telemetry enums; add `pub capture_path: Option<CapturePath>` to `SessionEndedAttrs` (default `None` for non-macOS / fallback). Set it where the layout is decided in `MacOSAudioSource::start` (thread it out via `StartedAudio` or a session field the ender reads — mirror how `platform_audio_fallback` is surfaced).

- [ ] **Step 2: Accept it on the backend (Zod)**

In `services/backend/src/routes/telemetry.ts`, add `capture_path` as an optional enum (`z.enum([...]).optional()`) to the `session_ended` attrs schema — matching the no-content rule (enum only).

- [ ] **Step 3: Verify**

Run: `cargo test -p nugget --lib telemetry` and `pnpm --filter @nugget/backend typecheck`
Expected: pass. (No behavior test — this is an additive metric; the guard is that the enum carries no free text.)

- [ ] **Step 4: Commit**

```bash
git add apps/desktop/src-tauri/src/telemetry/events.rs apps/desktop/src-tauri/src/commands.rs services/backend/src/routes/telemetry.ts
git commit -m "feat(telemetry): record macOS capture path (synced-aec3 / vpio / fallback) on session_ended"
```

---

## Task 6: Dogfood build + real-call verification (the acceptance gate)

**Files:** none (verification + docs).

- [ ] **Step 1: Cut an `-internal` build** (bump the 3 version files, tag `v0.2.0-internal.8`, push) once Tasks 1–5 are merged and green.

- [ ] **Step 2: Real-call test (the user)** on speakers, no headphones, with a real remote party:
  - **Far end hears the founder normally** (the QuickTime mic-collapse harness: the founder's outbound mic must NOT collapse when the session starts — the original bug is gone).
  - **Transcript does not misattribute** the remote to the founder (the diar-spike / live transcript check).
  - **Headphones**: AEC bypassed, attribution still clean.

- [ ] **Step 3: Record the outcome** in `docs/DECISIONS.md` — pass → the fix is shipped-ready; then bump the backend `min_version` per the release checklist only after fleet confidence. Fail → capture the specific failure (convergence/latency/route) and iterate on the streaming AEC3 config before shipping.

---

## Self-review notes
- **Spec coverage:** §Components 1→Task 1, 2→Task 2, 3(reader)→Task 3, 4(bypass)→Task 4, 5(eligibility/fallback)→Task 3, 6(telemetry)→Task 5; §Testing → unit (Tasks 1/3/4) + manual real-call (Task 6); out-of-scope (Intel/14, Windows, VPIO delete, AEC tuning) correctly absent.
- **Alignment invariant** (the spec's core): preserved by (a) the helper emitting only aligned prefixes to stdout (Task 2 Step 1), and (b) AEC3 running at deinterleave before the forwarder's tick pairing (Task 3).
- **Fail-open** appears at every layer: `Aec3::process_frame` (Task 1), synced-capture start error → fallback (Task 3), helper first-frame timeout (reuse existing readiness gate), headphone-unknown → AEC on (Task 4).
- **Type consistency:** `Aec3::new/process_frame`, `synced_eligible_for`, `output_route_is_headphones`, `CapturePath` names match across tasks.
