# macOS Acoustic Echo Cancellation — spike results + plan

> Scratch planning doc (not part of shipped docs). Delete once the work lands
> or is folded into DECISIONS.md.

## Problem

On macOS with **no headphones**, the prospect's voice plays out the speakers and
bleeds into the mic. The RMS echo gate cannot separate that bleed from the
founder's own voice during full-duplex moments, so the prospect's words get
transcribed on the FOUNDER channel. Confirmed on a real call (181 utterances):
gate flapped 125/125, `founder_speaking=true` fired on loud echo, the text
EchoGuard caught ~9 cases but short/mangled fragments still leaked.

**Scope: macOS only.** Windows captures the mic through the `eCommunications`
WASAPI endpoint, which applies **driver-level hardware AEC** — it does not have
this bug and must be left untouched. All work here is `#[cfg(target_os = "macos")]`.

Apple VPIO was rejected earlier: it ducks all other system audio (the prospect
you're trying to hear), plus had a silent-mic bug. Real software AEC avoids both.

## Spike results (the de-risk)

**`sonora`** — pure-Rust port of WebRTC audio processing incl. **AEC3**
(github.com/dignifiedquire/sonora, crates.io v0.1.0, BSD-3-Clause, rustc 1.91+):

- **Builds clean in ~5s with ZERO system dependencies** (verified locally). Pure
  Rust — no meson/ninja/C++ toolchain, no bundled native lib, no pkg-config.
  This is the key win over the C++ `webrtc-audio-processing` crate, which needs
  meson+ninja+abseil and bundles a large C++ lib → cross-compile + codesign +
  notarization risk for our signed Tauri app (same class of pain that made us
  avoid SQLCipher; see DECISIONS.md).
- **API verified against the cached crate source (not guessed):**
  ```rust
  use sonora::{AudioProcessing, Config, StreamConfig};
  use sonora::config::EchoCanceller;

  let config = Config { echo_canceller: Some(EchoCanceller::default()), // AEC3
                        ..Default::default() };
  let mut apm = AudioProcessing::builder()
      .config(config)
      .capture_config(StreamConfig::new(16_000, 1))  // near-end = mic (founder)
      .render_config(StreamConfig::new(16_000, 1))   // far-end  = system (prospect)
      .build();

  // i16 in/out — matches our existing pcm_i16 path (deepgram::f32_to_i16),
  // so NO extra f32<->i16 conversion. Process 10ms frames.
  apm.process_render_i16(&sys_frame, &mut sys_out)?;     // feed far-end first
  apm.process_capture_i16(&mic_frame, &mut mic_clean)?;  // mic cleaned into mic_clean
  ```
  Also available: `set_stream_delay_ms(i32)` (feed our known mic↔system offset),
  delay-agnostic AEC3 internally, and `statistics() -> &AudioProcessingStats`
  for measuring residual echo in the spike. `EchoCanceller::default()` = AEC3.
- **Frame size: 10ms.** README example uses 48k/480-samples, but `StreamConfig`
  takes an arbitrary rate; WebRTC APM supports 16kHz, so `StreamConfig::new(16000, 1)`
  → **160 samples/frame**, letting us run AEC at our existing 16k pipeline rate
  with no resample. Our forwarder currently emits 100ms/1600-sample chunks at
  16k → split into 10×160-sample AEC frames. Confirm 16k is accepted in the
  real-audio spike; fall back to 48k + resample if not.

Mapping to our pipeline: **render = system/SCKit channel (the prospect)**,
**capture = mic/cpal channel (founder + echo)**, output = echo-free founder mic.

## Integration design (macOS forwarder)

Today (`commands.rs`, `AudioLayout::StereoMicSystem` branch): mic + system are
buffered into `mic_buf`/`sys_buf` and emitted as 100ms interleaved L/R frames at
16kHz; the RMS echo gate zeroes the mic when it thinks it's echo.

New macOS path:
1. Feed each 10ms system frame to `process_render_i16`, each 10ms mic frame to
   `process_capture_i16`, in lockstep; take the cleaned mic out.
2. Interleave cleaned-mic (L) + system (R) → Deepgram exactly as now.
3. **Replace the RMS gate on macOS** (AEC does the real job). Keep the pure
   `audio::echo_gate` module + the text EchoGuard as a cheap backstop, gated so
   the RMS gate no longer runs on macOS. Windows path untouched.

## The ONE real risk — render/capture time alignment

AEC only cancels if the render (system) frame is time-aligned with the echo in
the capture (mic) frame. Our two sources are independent (cpal mic + SCKit helper
subprocess) with different latencies, so they're likely **not** aligned out of
the box. AEC3 has internal delay estimation (delay-agnostic) that tolerates some
skew, and `set_stream_delay_ms` lets us feed a measured offset, but a large or
variable offset will hurt cancellation. This is what the real-audio spike must
prove before integration.

## Proposed next step: real-audio spike

A standalone offline harness (no app integration) that:
1. Takes two WAVs from the SAME no-headphones call — a mic recording
   (founder + speaker echo) and the system recording (prospect). Get these by
   adding a temporary debug tap that dumps both raw 16k channels to disk for one
   session (the capture helper already has a `--mic-raw`-style mode to model on).
2. Runs them through `sonora` `process_render_i16` / `process_capture_i16`.
3. Measures echo reduction (mic RMS during prospect-only segments, before vs
   after) and confirms the founder's own speech survives — using
   `statistics()` and direct RMS.
4. Sweeps `set_stream_delay_ms` / raw offset to find the alignment our two
   sources actually need.

If strong cancellation at a stable delay → integrate into the forwarder. If
alignment is too unstable → fall back to the strengthened EchoGuard (already
shipped) and reconsider.

## Status
- Build-spike: DONE — sonora compiles, zero deps, real API confirmed.
- Real-audio spike: NOT STARTED — needs a two-channel raw dump from a real
  no-headphones call.
- Integration: blocked on the real-audio spike.
