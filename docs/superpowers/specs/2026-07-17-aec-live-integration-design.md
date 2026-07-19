# Software AEC live integration — design

**Status:** approved-in-principle, pre-implementation
**Branch:** `feat/diarization-speechmatics`
**Precursors:** `2026-07-17-aec-validation-spike-design.md` (validated: single-clock capture → ~15 dB cancellation, misattribution eliminated) + the shippability de-risk (`v0.2.0-internal.7` notarized with bundled libwebrtc linked). See `docs/DECISIONS.md` (2026-07-17).

## Goal

Replace the macOS voice-processed mic (VPIO) — which starves the shared mic device and makes conferencing apps (Zoom/Meet/Teams) unable to hear the founder on speakers — with a **single-clock ScreenCaptureKit capture + our own libwebrtc AEC3**, on the live call path. Result: clean founder-channel attribution on speakers with **no shared-device conflict**, app-agnostic across meeting apps.

Scope: **Apple Silicon + macOS 15+ only.** Intel Macs and macOS 14 keep the current path unchanged (validated NO cross-compile for libwebrtc; `captureMicrophone` is macOS 15+). Windows is untouched (driver-level AEC on `eCommunications` already).

## Architecture

Today (macOS live): two independent captures on two clocks — SCK helper (`AudioCapture`, system → `SystemOutput` chunks) + a separate VPIO/cpal mic (`start_mic_into`, → `Microphone` chunks) — both feed one `chunk_tx`; the forwarder pairs `mic_buf`/`sys_buf` per tick. The two-clock pairing is why reference AEC could not converge (spike: correlation 0.02).

New path (arm64 + macOS 15, speakers):

```
ONE SCStream in the helper (captureMicrophone + audio, PTS-aligned to 16 kHz)
   → interleaved f32 stereo on stdout  (L = mic, R = system)   [sample-aligned by shared clock]
      → Rust `start_synced_capture_into`: read frames, deinterleave
         → AEC3 streaming: cancel mic using system as far-end reference
            → emit cleaned Microphone chunks + raw SystemOutput chunks  (existing AudioChunk channels)
               → existing forwarder / transcription pipeline (UNCHANGED)
```

The single change to the *capture* boundary; everything downstream (forwarder, echo_gate as a cheap backstop, Speechmatics `channel_and_speaker`, coaching, UI) is unchanged because the cleaned mic + system arrive as the same two `AudioChunk` channels as today.

**Why AEC3 runs at the Rust reader, not the forwarder:** the interleaved helper output is sample-aligned; running AEC3 immediately on deinterleave preserves that alignment (the forwarder's tick-based `mic_buf`/`sys_buf` pairing does not, which is fine for channel transcription but would re-break AEC). This keeps the forwarder oblivious to AEC.

## Components

### 1. Helper: `--synced-capture` streams to stdout (not a WAV)
The spike mode (committed, `SyncedCapture`) already captures mic+system on one SCStream, PTS-aligns to a 16 kHz mono grid, and writes an interleaved stereo WAV. Change: add a streaming variant that writes **interleaved f32 L=mic/R=system to stdout** continuously (same framing convention the parent already reads for the mono paths), instead of accumulating to a WAV. Reuse the alignment/conversion logic. Keep the WAV mode for offline re-validation (dev only) or fold both behind one class.

### 2. Rust: `start_synced_capture_into` (new, in `audio/macos.rs`, aarch64+macOS15-gated)
Spawns the helper in synced mode, reads interleaved f32 from stdout, deinterleaves into paired 10 ms mic/system frames, runs them through the streaming AEC3, and emits **cleaned `Microphone`** + **raw `SystemOutput`** `AudioChunk`s into `chunk_tx`. Same readiness gate (first-frame timeout → fallback) and route-change handling as the current paths. Replaces the `start_system_audio_into` + `start_mic_into` pair on the eligible path.

### 3. Rust: `audio/aec3.rs` gains a streaming API
Replace the `selftest`-only probe with an `Aec3` struct holding a persistent `Processor` (`EchoCanceller::Full`), with `process_frame(&mut self, mic: &[f32], sys: &[f32]) -> Vec<f32>` feeding one 10 ms render+capture pair. Fail-open: on any error, return the raw mic (never drop founder audio). The offline `aec-spike::cancel` proved the config; this is the streaming form of it. Remove the temporary `aec3_selftest` startup probe from `lib.rs`.

### 4. Headphone bypass
On headphones/AirPods there is no acoustic echo path, so AEC is unnecessary and could only hurt — bypass it (emit raw mic) when the output route is not the built-in speakers. Detect via the output device (extend the existing `current_default_audio_device_names()` / CoreAudio default-output data-source). Re-evaluate on the route-change signal the forwarder already watches. (Recall.ai does exactly this.)

### 5. Eligibility + fallback
A single predicate decides the path at capture start: `aarch64 && macOS >= 15 && synced-capture helper available && first frames arrive`. If any is false → the **current path** (VPIO/cpal + echo_gate/EchoGuard) unchanged. VPIO is NOT deleted — it remains the fallback. Runtime OS check (not just cfg) because a macOS-15-SDK binary can run on macOS 14.

### 6. Telemetry
Record which capture path ran (`synced_aec3` / `vpio` / `cpal_fallback`) and whether AEC was active vs headphone-bypassed, on `session_ended` (counts/enums only, per the no-content rule). Lets the dashboard confirm the new path is actually taking on the fleet and measure fallback rate.

## Phasing (for the implementation plan)

1. `aec3.rs` streaming `Aec3` struct + unit test (synthetic echo, mirrors the spike test); remove the selftest probe.
2. Helper `--synced-capture` stdout-streaming variant.
3. Rust `start_synced_capture_into` + eligibility predicate + fallback wiring.
4. Headphone-bypass detection.
5. Telemetry.
6. Dogfood build + real-call verification (the user's test).

## Testing

- Unit: `Aec3::process_frame` on synthetic echo (deterministic, like the spike).
- Offline regression: the `aec-spike` harness stays the truth for cancellation quality; re-runnable on any capture.
- Manual/real: a notarized dogfood build on a real speaker call — confirm (a) the far end hears the founder normally (the QuickTime mic-collapse harness = pass/fail), and (b) the transcript no longer misattributes the remote (the diar-spike transcription check).

## Risks

- **Streaming AEC3 vs offline batch:** the spike ran AEC3 over a whole file; live is 10 ms frames through a persistent processor. Same API, but convergence/latency under live framing must be confirmed on a real call (the dogfood gate).
- **Double-talk** (overlap) cancels weakest (spike: −2.4 dB) — acceptable because the founder is talking then, so attribution is not at risk; echo_gate/EchoGuard remain as cheap backstops.
- **Route-change races** (headphones plugged mid-call) — reuse the existing route-change reset path; bypass must switch cleanly.
- **Binary size / build time:** libwebrtc adds to the arm64 slice (confirmed it notarizes). Note the DMG size delta at release.

## Explicitly out of scope
- Intel / macOS 14 (keep current path).
- Windows (already has driver AEC).
- Deleting VPIO (kept as fallback).
- Tuning AEC3 beyond default `Full` (headroom noted; only if attribution proves insufficient on the dogfood call).
