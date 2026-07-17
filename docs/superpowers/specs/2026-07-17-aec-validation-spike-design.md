# Software AEC validation spike — design

**Status:** approved design, pre-implementation
**Scope:** offline validation only. NOT the live-path swap.
**Branch:** `feat/diarization-speechmatics`

## Why this exists

On macOS with no headphones, the current default mic path uses Apple's
Voice-Processing I/O (VPIO) for source-level echo cancellation. VPIO gives clean
founder-channel attribution on speakers, but it **starves the shared built-in
mic device**: any other app capturing that mic while a Nugget session runs gets
a gutted signal. Confirmed on-branch 2026-07-17 — an external QuickTime
recording on the AGC-off fix build shows the founder mic collapse ~35 dB to the
digital-silence floor exactly during the session window, which is why a remote
Zoom party can barely hear the founder on speakers. This is a known, unfixed,
undocumented macOS behavior (Apple Developer Forums thread 751100); yesterday's
AGC-off change (`9266fb2`) could not touch it because the mechanism is
device-level, not the input-gain fight. See `docs/DECISIONS.md` (2026-07-16 VPIO
entry; 2026-07-17 confirmation).

The durable fix is the pattern Granola and Recall.ai ship: raw mic + our own
reference-based echo canceller using the system-audio stream we already capture
as the far-end reference — zero shared OS voice-processing state, so it
structurally cannot starve another app's mic. This spec validates that the
canceller can keep founder-channel attribution **as clean as VPIO** before we
commit to swapping the live path.

## Not a regression — the prior attempt was never validated

A software-AEC attempt already exists in the tree (late May 2026), partly
bypassed: `apps/desktop/src-tauri/src/audio/aec.rs` (`EchoCanceller3` via the
`sonora = "0.1"` crate), `docs/AEC_PLAN.md`, the `feat/macos-aec3` branch.

The original `AEC_PLAN.md` mandated an **offline real-audio spike — measure
cancellation quality and find stream alignment — BEFORE integrating.** That step
was skipped: sonora was wired straight into the live forwarder (`b592a48`), where
sonora 0.1.0 panicked (`slice index starts at 13 but ends at 12` in its adaptive
filter — `aec.rs:71`), was made panic-safe by permanently disabling itself after
the first panic (`54678d2`), and was then abandoned for VPIO (`32f1612`) as
"robust and zero-maintenance."

So the failure was a **crate stability bug, not the AEC3 approach**; cancellation
*quality* was never measured. This spike does exactly the skipped step, and:
- uses **controlled offline framing** that avoids the live frame-size panic;
- can use a **mature AEC3 binding** (`webrtc-audio-processing`, real libwebrtc)
  because a dev-only crate is never bundled or notarized — the risk that made the
  old plan avoid it does not apply here;
- is justified by new information: VPIO's "robustness" advantage is now known to
  come with a fatal flaw (device starvation) that wasn't known in May.

## Components

### A. Debug capture (in `src-tauri`, macOS-only, additive)

Gated behind `privacy.persist_raw_audio` (existing convention, default false —
raw audio must never persist unless this is explicitly set). When on for a
session, the stereo forwarder:

1. **Forces the raw cpal mic** (`start_cpal_mic_into`), bypassing VPIO, so the
   captured mic still carries the speaker echo — the signal AEC must clean. (VPIO
   would pre-clean it and leave nothing to validate.)
2. **Tees the paired, pre-gate mic + system frames** to a stereo WAV in the
   app-data dir: **L = raw mic, R = system reference, 16 kHz**. These are the same
   paired frames the pipeline already assembles for interleaving, so the two
   channels are **sample-aligned by construction** (removes the fixed-offset part
   of the alignment problem; only the acoustic mic↔speaker path delay remains for
   AEC3 to estimate).

No change to the default path, no change to Windows, no change when the flag is
off. The tap sits before the RMS echo gate so the mic is genuinely raw.

### B. Offline spike crate `nugget-aec-spike`

Standalone workspace member, same rationale/shape as `apps/desktop/spike`
(`nugget-diar-spike`): dev-only, not a `[[bin]]` in the app package (bundler
safety), does not depend on the `nugget` lib. Provider keys from
`SPEECHMATICS_API_KEY` / a gitignored `.env`.

Pipeline:
1. Read the stereo WAV; split L = mic (near-end), R = system (far-end).
2. Run AEC: feed far-end then near-end in 10 ms sub-frames; collect cleaned mic.
3. Sweep `set_stream_delay_ms` across a small range to find the offset our two
   sources need, and confirm the best offset is stable across the recording.
4. Write the cleaned-mic WAV + a metrics report (see go/no-go).
5. Optionally transcribe the cleaned mic via the diar-spike's provider-client
   pattern for the attribution measurement.

## Recording protocol (one take, on the user's Mac)

Speakers, no headphones, ~45 s, three labeled phases so measurement windows are
unambiguous:

1. **~15 s system-only** — far-end audio (e.g. a talking YouTube video) plays,
   founder silent → how much echo AEC removes.
2. **~15 s founder-only** — video paused, founder talks → AEC must not attenuate
   the founder.
3. **~15 s overlap** — video plays and founder talks over it → full-duplex, the
   hard case.

The user reports rough phase boundaries, or the spike infers them from
system-channel activity (system RMS high with mic low = system-only; etc.).

## Go / no-go criteria

- **Echo removed:** system-only window — cleaned-mic RMS drops toward the
  founder-silent floor (target ≥ 20–25 dB reduction vs raw mic).
- **Founder preserved:** founder-only window — cleaned-mic RMS within a few dB of
  raw (no founder attenuation).
- **Attribution (the real proof):** transcribe the cleaned mic; in the
  system-only window it must carry **≈ 0 remote words** (the founder was silent,
  so anything transcribed is leaked echo). This absolute "no remote leakage on
  the founder channel" is the acceptance bar — VPIO is the known-clean reference
  point it must reach, not a simultaneously-measured comparison (the recording is
  raw-mic/VPIO-off, so there is no concurrent VPIO transcript). Optional extra
  rigor: a second short take with VPIO on, same protocol, for a direct
  cleaned-vs-VPIO transcript diff — nice-to-have, not required for go/no-go.
- **Alignment stable:** a single `set_stream_delay_ms` value achieves the above
  across the whole recording (no per-call retuning). This is the one real risk
  from the old plan and the primary thing the spike must answer.

If AEC3 meets these → proceed to a separate live-swap spec. If alignment is
unstable or cancellation is insufficient → do not swap; VPIO stays and we
reconsider (route-aware VPIO, a different reference tap, etc.).

## AEC library — evaluated, not pre-committed

- **Primary: `webrtc-audio-processing`** (real libwebrtc AEC3). Highest quality
  ceiling, mature, avoids sonora's off-by-one bugs. Build friction (meson/ninja/
  abseil) is acceptable in a dev-only crate.
- **Fallbacks if build friction bites:** `sonora` with controlled offline framing
  (the framing that avoids its live panic), and/or **`speexdsp`** as the lighter,
  easier-to-ship floor.

Testing an AEC3 binding and speex in the same pass tells us both the quality
*ceiling* and the cheap-to-ship *floor*, informing the later live-swap decision.

## Testing

Pure functions get unit tests: WAV read/write, RMS windowing, phase inference,
metric computation. The AEC itself is judged by the real recording — that is the
spike's purpose, not something to mock.

## Explicitly out of scope

- Live-path integration / replacing VPIO in the forwarder.
- The shippable-AEC (panic-safe + notarization-safe) decision — the real
  unsolved problem that killed the May attempt; deferred to the live-swap spec,
  gated on this spike passing.
- Windows (its `eCommunications` endpoint already does driver-level AEC; untouched).
- Any change to the default pipeline behavior.
