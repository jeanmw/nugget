# Speechmatics diarization migration — design

> Status: draft, 2026-07-14. Evidence base: `docs/DIARIZATION_RESEARCH.md`
> (provider research + spike results, July 2026). Spike harness:
> `apps/desktop/spike/`.

## Problem

Live speaker attribution runs on a two-channel layout (L=mic, R=system,
`multichannel=true`) that maps channel → speaker. Two structural failures,
both observed on real calls (Jul 8 2026):

1. **≥2 remote speakers collapse into one label** — attribution is by channel,
   so everyone on the system channel is one "COFOUNDER". The diarizer never
   gets a vote.
2. **Speaker-bleed echo becomes YOU** — on laptop speakers, remote voices leak
   into the mic channel and are transcribed a second time as the founder.
   Three mitigation layers (RMS gate, AEC3, EchoGuard) all failed or were
   bypassed on that call.

## Decision (spike-validated)

Move the main transcription path to **Speechmatics `channel_and_speaker`
diarization**: send the mic and system streams as SEPARATE channels — mic →
channel "you" (the founder, by construction, exactly as today's Deepgram
stereo path attributes YOU), system → diarized into distinct remote speakers.
Deepgram stereo remains the in-product fallback during rollout, switched by
the existing `settings.transcription.provider`.

> **Superseded approach (mono+pinning).** The original design mixed mic+system
> to mono, ran `diarization: "speaker"`, and pinned YOU by mic-vs-loopback
> energy. Dogfood (2026-07-15, §5c) killed it: single-stream diarization of a
> mono mix *merges short founder interjections into the adjacent remote
> speaker* — an upstream failure no seat heuristic can recover. It also can't
> attribute founder-over-remote overlap. `channel_and_speaker` keeps the
> founder on its own channel, so neither can happen. The seat-pinning module
> (`transcribe/seat.rs`) was deleted.

Why Speechmatics over the alternatives (see research doc for full table):
zero attribution errors vs Deepgram's three on the 3-speaker echo clip;
caught a sparse speaker Deepgram erased; user label stable across a
12.5-minute silent gap on a 36-min stream; latency tunable to ~1.3s finals
with no observed label-quality cost; diarization included in base price; GDPR
processor / no-training-by-default posture with a self-hosted container
escape hatch. Deepgram's streaming endpoint has no newer diarize model
(`diarize_model` 400s) and its default one produced every observed failure.

## Requirements

- **Both platforms.** The mono path is platform-agnostic by construction: it
  consumes the same two pre-interleave streams (mic + system) that macOS
  (ScreenCaptureKit helper) and Windows (WASAPI loopback + AEC mic) already
  produce, and mixes them in Rust. No new platform audio code.
- **Headphones or speakers.**
  - *Headphones:* no echo exists; mic carries only the user. Mic-energy
    YOU-pinning is near-deterministic.
  - *Speakers:* echo appears in the mono mix, but a voice-clustering diarizer
    labels echoed speech as the *remote* speaker (verified in the spike) — so
    echo degrades to occasional duplicate text, never a false YOU.
- **Multiple speakers.** Remote speakers get distinct diarizer labels
  (S1…Sn), preserved end-to-end (see data model).
- **Existing fallbacks keep working.** Mic-only (no Screen Recording
  permission / helper failure) is already mono — it just gets the better
  diarizer. File replay (`audio/file_source.rs`) works unchanged.

## Architecture

### 1. `SpeechmaticsStream` (`transcribe/speechmatics.rs`)

Same surface as `DeepgramStream` (`audio_tx: mpsc::Sender<Vec<i16>>`,
`take_utterance_rx()`), so `commands.rs` swaps providers with a match on
`settings.transcription.provider`. Protocol (validated in the spike client,
`apps/desktop/spike/src/speechmatics.rs`): `StartRecognition` with
`diarization: "speaker"`, `max_delay: 1.0`, `enable_partials: false` →
binary AddAudio frames → `AddTranscript` finals with per-word `speaker`
labels → `EndOfStream {last_seq_no}`.

Auth: short-lived JWT from the backend (`GET /v1/speechmatics/token`, below) —
the desktop never holds the org key, mirroring the Deepgram grant-token path.

Connection lifecycle mirrors Deepgram's (reconnect-on-drop, cursor-safe
resume) — the coach loops are downstream of the utterance channel and don't
change.

### 2. Audio path: mix instead of interleave

Where the forwarder currently interleaves L/R for `multichannel=true`, the
Speechmatics path:

- mixes `mic + system → mono` (simple sum/2, both already 16 kHz), and
- emits a **per-100ms `SeatEvidence` sample**: `(t, mic_rms, sys_rms)` into a
  bounded ring shared with the utterance mapper.

`channel_health.rs` RMS instrumentation already computes per-channel RMS in
the forwarder — the evidence tap reuses that, it is not new DSP.

### 3. YOU-pinning: mic-energy correlation (non-biometric)

For each final utterance span `[t_start, t_end]` with diarizer label `Sx`,
integrate the evidence ring over that span:

- `mic_dominance = Σ max(0, mic_rms - sys_rms) / Σ (mic_rms + sys_rms)`

Maintain a running per-label score. The label that accumulates sustained
mic-dominant evidence is pinned as **Founder**; everything else maps to
Prospect. Pinning is sticky (hysteresis: re-pin only on strong sustained
contrary evidence) — label flips mid-call are worse than a slow first pin.

- *Headphones:* mic_rms ≈ 0 whenever remote speakers talk → the founder's
  label separates within their first sentence.
- *Speakers:* echo raises mic_rms during remote speech, but sys_rms is high
  in exactly those windows; founder speech is mic-high/sys-low. The
  discriminator is the *difference*, which survives echo.
- *Cold start:* until a label pins, utterances map to Prospect (safe default —
  identical to today's mono-fallback behavior). In practice the founder
  speaks first on discovery calls (the consent script is read aloud at call
  start), so the pin lands in the opening seconds.
- *Degenerate case* (founder never speaks): no pin, everything Prospect —
  no worse than today's fallback, and the audit still runs.

This deletes EchoGuard's attribution role on the new path (echo can no longer
*be* YOU) and sidesteps the biometric/legal track entirely (research doc
"Legal" section) — voiceprint enrollment stays parked.

### 4. Data model: binary role + preserved remote label (FIRST PASS)

**First-pass coaching decision:** coaching logic stays **founder vs
everyone-else**; per-remote-speaker identity is *preserved and displayed* but
not yet *reasoned about* per-speaker.

- `Utterance` gains `remote_label: Option<u8>` (1-based diarizer index,
  `None` for Founder/Unknown). `SpeakerId` role enum unchanged — every
  existing consumer (talk-ratio, state loops, audit, UI dedupe via
  `utteranceId(speaker, t_start)`) keeps working untouched.
- DB: stored in the utterance JSON (additive, no migration).
- UI: transcript renders "Prospect 2" style chips when `remote_label` is
  present (mode-appropriate seat names stay — see custom-mode seat labels).
- Prompt formatters (coach/guidance/audit): render distinct remote speakers
  as `PROSPECT 1:` / `PROSPECT 2:` line tags instead of one merged
  counterpart tag. No rubric changes; the LLM simply stops conflating two
  people's words. (Log the prompt change in DECISIONS per CLAUDE.md.)
- Talk-ratio and all deterministic General-mode rules stay founder-vs-all.

**Per-speaker coaching later — yes, theoretically and practically:** once
labels flow end-to-end, per-speaker moves become pure prompt/rule work, e.g.
"the quiet stakeholder hasn't spoken in 15 min — bring them in" (General
observation rule), MEDDPICC champion-vs-economic-buyer attribution (Sales),
per-person question coverage (Discovery). Parked to `docs/ROADMAP.md` — not
first pass, because every one of those needs its own methodology thinking,
and the data model above already unblocks them.

### 5. Backend: `GET /v1/speechmatics/token`

Mirrors `/v1/deepgram/token`: install-auth + rate limit, mints a short-lived
RT JWT from `POST https://mp.speechmatics.com/v1/api_keys?type=rt` with body
`{ttl, region: "eu"}` using a backend-held `SPEECHMATICS_API_KEY` (Zod
config, optional → 503 `provider_key_missing` when unset). TTL 60s (mint
floor). Returns `{key_value, expires_in}`. The org key never reaches a
device.

### 5b. Phase 1 dogfood findings (2026-07-15, macOS speakers + YouTube)

Four rounds; each fixed something real. Final state: **speakers case works**
— remote speech (echo included) labels PROSPECT, user labels FOUNDER from
their first (session A) or second (session B) speaking turn.

- Round 1 exposed the **amplitude-inversion** failure (mic room pickup
  louder than loopback level) → scoring rebased on loopback *activity*.
- Round 2 exposed a **pre-existing capture bug**: the macOS system-audio
  reader treated a momentarily-full channel as a dead receiver and killed
  the stream ~2s in (plausibly the historical silent-tap culprit). Fixed;
  plus the pinner now requires loopback liveness before any pin.
- Round 3 exposed **word-confetti** (one utterance per AddTranscript) →
  same-label merge in the mapper + flush-time seat assignment; pin
  threshold 3.0→2.0 (first-sentence pinning).
- Round 4 (adversarial): user speaking **over** un-paused audio — the
  diarizer merged overlapped words into the remote label and no pin can
  land without a clean founder span. All-Prospect is the designed safe
  degradation. The old stereo path also mangled overlap (gated or
  double-transcribed); this failure shape is milder (dilutes the prospect
  record, never puts remote words in the founder's mouth).

**Known limitations, accepted for Phase 1:**
1. **Pre-pin utterances keep their Prospect label permanently** (a very
   early/short first interjection, or a consent script read before any
   remote audio). Fix is retroactive relabel on pin — fold into Phase 2's
   `utterance_updated` mechanism rather than tuning thresholds tighter.
2. **Sustained founder-over-remote overlap is unattributable** on the mono
   mix (backchannel words land in THEM). Structural fix if dogfood shows it
   matters: `channel_and_speaker` (mic channel = YOU by construction) —
   evaluable offline today by running a stereo debug dump
   (`NUGGET_AUDIO_DEBUG_DIR`, Deepgram path) through the spike harness's
   `--sm-mode channels`.
3. Constants (pin threshold 2.0, liveness 2s, merge gap 1.2s/6s) are
   calibrated on one machine's sessions. Guard: grow a seat-evidence replay
   corpus from the debug JSONL dumps across setups (headphones, Windows,
   background music) before Phase 3 tightens anything.

### 5c. Pivot to channel_and_speaker (2026-07-15, after mono dogfood)

The mono+pinning path was dogfooded through four rounds (§5b). It fixed each
surface bug (amplitude inversion, dead-tap capture bug, word-confetti) but
round 4 exposed the fatal one: **Speechmatics single-stream diarization gives
a short founder interjection the SAME label as the podcast speaker** when the
interjection follows a long same-voice stretch, on both speakers and
headphones. That's upstream of any seat logic — the utterance is already
stamped as the remote speaker.

Root realisation: mono+diarize **throws away channel separation we already
have**. The mic stream is the founder and the system stream is the remote
party — the app has held them apart since before the interleave step forever.
`channel_and_speaker` uses that directly:

- **mic → channel "you"** = founder by construction. IDENTICAL attribution to
  today's shipped Deepgram stereo path (channel index → speaker), so it
  inherits the same cross-platform correctness (Mac/Windows, speakers/
  headphones) and the same echo handling (Windows hardware-AEC mic; macOS raw
  mic + downstream EchoGuard text-dedup — both untouched by this change).
- **system → diarized** into S1/S2/S3 = the ONE thing that was missing (the
  original Jul 8 multi-remote-collapse goal).

This is a strict superset of shipped behavior, not a scenario trade-off — the
explicit requirement (§Requirements: must work for *every* combination of
speakers/headphones × Mac/Windows × any speaker count, none prioritised). It
also fixes all three mono failures at once: echo can't invert (channel
attribution + EchoGuard, same as today), short interjections can't merge
(separate channel), and founder-over-remote overlap is captured (both
channels transcribed independently — the one thing mono fundamentally
couldn't do).

**Implementation (2026-07-15):**
- `transcribe/speechmatics.rs`: `channel_and_speaker`, per-channel
  `AddChannelAudio` (base64), channel→role map (mic=Founder, system=Prospect),
  same-channel/same-speaker fragment merge, `RemoteSpeakerCount` for
  telemetry. No seat pinning.
- `commands.rs`: `AudioSink` enum; the EXISTING stereo echo forwarder (all
  proven gate/AEC/bleed logic intact) sends its `mic_out`/`sys_out` as two
  channels for Speechmatics instead of interleaving for Deepgram — same audio
  preprocessing, only the wire framing differs. Speechmatics is stereo-only
  (mono capture / file replay → Deepgram). `seat.rs` deleted;
  seat_pinned/seat_pin_seconds telemetry removed (never shipped).
- **Residual, now closed by §5d:** macOS laptop-speaker echo used to rely on
  EchoGuard text-dedup alone (Windows mic was already hardware-AEC'd). §5d adds
  the macOS OS-level AEC mic so both platforms clean echo at the source.

### 5d. macOS OS-level AEC mic (2026-07-15, closes the speakers-echo gap)

`channel_and_speaker` makes the mic channel the founder by construction, but on
laptop speakers the raw cpal mic physically records the remote party's voice
coming out of the speakers — so the "founder" channel carried the remote's echo
and transcribed it as YOU. Text-level (EchoGuard) and amplitude-level
(echo_gate) mitigations are patches over a mic that was never cleaned at source.
Windows never had this: its mic comes off the `eCommunications` endpoint, which
the driver runs OS-level AEC on. macOS captured the mic with cpal (raw, no
processing).

Fix: capture the macOS mic through the **Swift helper `--mic` mode** —
`AVAudioEngine` + `setVoiceProcessingEnabled(true)` (Apple Voice-Processing I/O:
AEC referencing the system output, plus noise suppression + AGC). Same class of
OS-level echo cancellation Windows gets for free; same technique Granola / Zoom
/ Meet use to stay clean on speakers (verified in a Granola-vs-Nugget
side-by-side on the user's Mac with no headphones — Granola separated Me/Them
with zero duplication, raw-cpal Nugget leaked the remote into the founder).

- **Helper:** `MicCapture` in `helpers/audio-capture/Sources/main.swift`,
  dispatched by `--mic`; writes f32 mono to stdout and `SAMPLE_RATE:` to stderr,
  identical framing to the system-audio path.
- **Rust:** `audio/macos.rs` `start_mic_into` now prefers
  `start_voice_processed_mic_into` (spawns the helper, reads its fixed 16 kHz
  f32 into Microphone chunks) and falls back to `start_cpal_mic_into` (renamed)
  if the helper is missing or voice processing throws — so no session loses
  founder audio. `stop()` tears down `mic_child`.
- **Mid-session audio-route changes.** `AVAudioEngine` tears itself down on a
  hardware-config change, so plugging/unplugging headphones mid-call killed the
  mic tap and the founder vanished from the transcript. `MicCapture` observes
  `AVAudioEngineConfigurationChange` and rebuilds the tap + restarts the engine
  on the new device. The mic keeps emitting its native rate (reported once);
  voice processing keeps the input format stable across the switch, so the Rust
  parent's latched rate stays valid and its existing native→16 kHz resample
  still applies. (An attempt to instead resample to a fixed 16 kHz *inside* the
  helper via `AVAudioConverter` was reverted — it emitted silent frames, so the
  founder channel went dead from t=0; the direct-tap path is known-good.)
  Windows already recovered from route changes (re-acquires the default
  `eCommunications` endpoint on `DEVICE_INVALIDATED` / a 3s silent-loopback
  stall); macOS was the gap.
- **Why not in-app AEC:** the `sonora-aec3` crate was tried and reverted — it
  panicked (`slice index starts at 13 but ends at 12`) on live frame sizes.
  OS-level voice processing is more robust and zero-maintenance.

This satisfies the hard requirement — accurate on speakers or headphones, Mac
or Windows, no configuration prioritised — because echo is removed before
diarization/attribution ever sees it.

### 6. Finals for the record, partials for the live line (2026-07-16)

The **stored + coached** transcript is finals only (`AddTranscript`) — those go
through the merge mapper, the DB, EchoGuard, and the coach (all gated on
`is_final`). Speechmatics documents small retrospective label corrections at
sentence boundaries; the working assumption (spike evidence) is finals are
label-stable at emit time, so we take the final's label without an
`transcript:utterance_updated` event.

**Partials (`enable_partials: true`) drive the live interim line only.** Dogfood
showed the finals-only display lagged ~2s (max_delay + merge batching), so we
turned on partials: `AddPartialTranscript` results emit as `is_final=false`
utterances that **bypass the merge mapper** (no buffering, emitted the instant
they arrive) and reuse the existing interim UI (greyed/italic `currentInterim`
in `LiveSession.tsx`, already built for Deepgram interims). They never touch the
DB, EchoGuard, coach, or the `remote_speaker_count` — the merged final that
follows replaces them. Attribution stays safe because the YOU/THEM split rides
the physical `channel` field (mic="you", any other="them"), which is as stable
in a partial as in a final; the per-speaker diarizer sub-label (unstable in
partials) isn't consumed until Phase 2. No frontend change was needed.

### 7. Telemetry (no content, per CLAUDE.md)

- `session_ended` gains: `transcription_provider` (enum),
  `remote_speaker_count` (number). (The earlier `seat_pinned` /
  `seat_pin_seconds` fields were removed with the mono+pinning pivot — never
  shipped.)
- Fallback counter when Speechmatics connect fails and the session degrades
  to Deepgram (`sm_fallback=true`).

## Rollout phases

- **Phase 0 — backend mint route.** Ships independently; dead until a desktop
  uses it. **Implemented 2026-07-14** (`/v1/speechmatics/token`; the
  `SPEECHMATICS_API_KEY` Fly secret is already staged).
- **Phase 1 — `SpeechmaticsStream` behind the provider setting.** Mono mix +
  RMS pinning; ALL remote labels map to Prospect (`remote_label` deferred to
  Phase 2 — Phase 1 as built doesn't populate it yet). **Implemented
  2026-07-15**: `transcribe/speechmatics.rs` + `transcribe/seat.rs`
  (unit-tested), `connect_transcription` + `run_mono_mix_forwarder` in
  commands.rs (both live + file sessions), Deepgram auto-fallback,
  `session_ended` telemetry fields (`transcription_provider`, `sm_fallback`,
  `seat_pinned`, `seat_pin_seconds`, `remote_speaker_count`) with the backend
  Zod schema extended. EchoGuard still runs on the utterance stream as a
  belt-and-suspenders text dedupe (removal is Phase 4). **Dogfood pending**:
  set `"provider": "speechmatics"` in settings.json's `transcription` block;
  verify finals-stability, latency, WER by ear, seat-pin telemetry.
- **Phase 2 — labels through the stack. Implemented 2026-07-16.**
  `Utterance.remote_label: Option<u8>` (stable 1-based, assigned in
  `spawn_channel_mapper` on finals in first-seen order; founder + Deepgram =
  `None`) → additive nullable `utterances.remote_label` column → `UtteranceEvent`
  + both live persist sites → prompt line tags (`PROSPECT 1`/`THEM 1`, numbered
  only when ≥2 remotes, via `transcribe::{has_multiple_remotes,counterpart_label}`
  in coach/guidance/ask/audit/flex) → UI "Them N" chips (`lib/transcript.ts`
  `{hasMultipleRemotes,numberedCounterpart}` across Live + Review + nudge cards).
  Partials are numbered ONLY after a final has confirmed that diarizer label —
  provisional partial diarization is noisier than the committed pass, and an
  earlier `unwrap_or(next_label)` fallback minted a phantom "Them 2" on the live
  line that the final then corrected to "Them 1" (fixed 2026-07-16; unconfirmed
  partial speakers render as a plain unnumbered "Them"). An INFO log
  (`new distinct remote speaker (finals)`, one line per distinct FINAL remote)
  gives ground truth for how many people the committed diarization separated.
  **Confirmed working end-to-end in dogfood 2026-07-16** on a 3-person call
  (founder + 2 hosts): the finals separated the remotes (`diarizer_label="S1"
  remote_index=1`, then `"S2" remote_index=2`), `remote_label` threaded to the
  UI, and the transcript rendered "Them 1 / Them 2". Note the numbering only
  appears once the SECOND remote's first final commits (2.5 min into that call,
  when S2 first spoke a committed turn) — deliberate, so a 1-on-1 stays a plain
  "Them". Default `speaker_sensitivity` sufficed; no tune needed. (The log's
  earlier custom `target:` was filtered out by the module-path log filter and
  showed nothing until 2026-07-16 — dropped it.)
- **Phase 3 — flip the default.** After ≥N clean dogfood calls (both
  platforms, headphones AND speakers): `provider: "speechmatics"` default;
  Deepgram stereo stays as automatic fallback on SM connect failure.
  DECISIONS.md entry with the A/B evidence.
- **Phase 4 — decide the leftovers.** `channel_and_speaker` (deterministic
  YOU without pinning — only if Phase 1 pinning underperforms), Deepgram
  removal or retention as permanent fallback, per-speaker coaching moves
  (ROADMAP), EchoGuard/AEC3 simplification on the new path.

## Risks

| Risk | Mitigation |
|---|---|
| WER regression vs Nova-3 on real calls | Phase 1 dogfood A/B before default flip; keep provider switch |
| Finals latency ~1.3s vs ~0.4s | Inside the 12s coach tick; pill nudges unaffected in practice — measure in Phase 1 |
| Seat pin wrong/slow on speakers | Sticky hysteresis + consent-script cold-start; telemetry `seat_pin_seconds`; worst case = today's mono fallback |
| SM finals get label-revised | Phase 1 verification item (see §6) |
| SM outage | Auto-fallback to Deepgram stereo path + `sm_fallback` telemetry |
| Pricing/DPA unconfirmed | Paperwork item before Phase 3 — list rate ~$0.0067/min incl. diarization; free tier covers dogfood |
| Long-call similar-voice merge (S1 absorbed a monologue in the 36-min spike run) | Affects remote-vs-remote only (never YOU); acceptable for coaching v1; `speaker_sensitivity` tunable if dogfood shows it matters |
