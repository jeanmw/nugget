# Speaker diarization — provider research (single-stream, 3+ speakers)

> Research document (July 2026), not a decision. Companion to `docs/AEC_PLAN.md`.
> Fold the outcome into `docs/DECISIONS.md` once a spike settles the shortlist.

## Why this research exists

Speaker attribution today does **not** use diarization on the main path. It uses a
two-channel layout — L = user's mic, R = system-audio loopback,
`multichannel=true` — and maps channel index to speaker (`deepgram.rs`,
`ChannelLayout::Stereo`). That design has two structural failures, both observed
in real dogfood calls:

1. **>1 remote speaker collapses into one label.** A 3-person call (Jul 8 2026
   session, 855 utterances) rendered both interviewees as a single `COFOUNDER`;
   the per-speaker signal the coach needs is gone.
2. **Acoustic echo misattribution on laptop speakers.** Remote voices bleed from
   speakers into the mic and get transcribed a second time as `YOU`. Three
   layers of mitigation exist (RMS gate, AEC3 via `sonora`, text-level
   EchoGuard) and all three failed or were bypassed on that call.

The question: is there a better way to do speaker delineation that handles
multiple speakers, does not rely on the two-channel hack, and is acceptable on
cost and quality?

An important nuance up front: on a **mono mixed stream** (mic + system summed),
speaker-bleed echo mostly stops being an *attribution* bug. The echo is the
remote person's own voice, so a voice-clustering diarizer labels it as that
remote speaker — worst case duplicated words, not a mislabeled `YOU`. The
echo problem and the attribution problem decouple, which is exactly what we
want.

## Requirements for any alternative

- **Streaming**, word/segment-level speaker labels arriving incrementally
  (live nudge loop budget ~300–500 ms; a 12 s coach tick consumes them).
- **3+ speakers** distinguished reliably on mono mixed audio; label stability
  over 40+ minute calls.
- A way to **pin the YOU label** — the coach's core signal is "what did the
  *user* say/ask"; anonymous S1/S2 labels alone are not enough.
- **Privacy:** zero-retention / no-training controls comparable to today's
  `dg-retention: none` + `mip_opt_out=true` posture.
- **Integration:** WebSocket (or similar) drivable from Rust
  `tokio-tungstenite`, 16 kHz linear16 PCM in. The `Transcriber` trait keeps
  the swap surface to roughly one module, plus backend key-minting.

## Verification status

This synthesizes a fan-out research run (July 9 2026). Claims marked
**[verified]** survived 3-vote adversarial checking against primary sources.
The run hit a rate limit partway through verification, so the rest is
**[unverified]** — sourced (mostly vendor docs/blogs, quoted directly) but not
independently confirmed. **All prices need re-checking against live pricing
pages before any decision** — several vendor pages blocked automated fetching.

---

## Provider findings

### Deepgram (incumbent)

- **Diarization shipped improvements.** Streaming `diarize=true` now has a
  versioned `diarize_model` parameter (`latest` / `v1`), evidence of a newer
  diarization model on the streaming path. [unverified — Deepgram docs]
- **New flagship beyond Nova-3:** **Flux**, a streaming model on the
  `v2/listen` endpoint built for voice agents (model-integrated end-of-turn
  detection, Nova-3-level accuracy), with diarization support. English-first.
  [unverified — Deepgram blog/docs]
- **Independent benchmarks are unkind to Deepgram's diarization.** SDBench
  (arXiv 2507.16136, batch mode, nova-3 run 2025-06-27): DER 0.64 on CALLHOME,
  0.81 on AliMeeting, 0.42 on AMI-SDM — worst or near-worst of the evaluated
  systems, roughly 2–4× the error of pyannote-family systems. Batch ≠
  streaming, but it is the same underlying diarizer family. [unverified —
  independent paper, quoted table]
- **Our $0.0043/min price assumption is stale.** Current PAYG Nova-3 streaming
  is **~$0.0077/min (~$0.46/hr)** at list (some sources cite $0.0058); the
  **Growth plan is $0.0065/min**. Speaker diarization is a **~$0.0020/min
  add-on**. [search-sourced, July 2026]
- **Nuance that matters for our migration math: we don't pay the diarization
  add-on on the main path *today*.** Our live path is `multichannel=true`
  (channel attribution), which is *not* the `diarize` feature — so a move to
  **mono + `diarize=true` would *add* ~$0.002/min** on top of base streaming.
  On our $16.68/mo that's a ~25–40% bump *if we stayed with Deepgram* for
  diarization — still small in absolute terms, but it means "just turn on
  diarize" is not free.
- **MIP opt-out has a pricing impact — this affects us today.** Deepgram's
  published rates assume Model Improvement Program participation; opting out
  (which we do, `mip_opt_out=true`) forfeits the participant discount —
  corroborating reports say ~50%, i.e. roughly double the headline rate.
  **[verified 3-0]** Real spend last month was **$16.68 total** (whole fleet) —
  read off the invoice, not the pricing page. See the cost model below.
- Privacy mechanics unchanged: `mip_opt_out=true` is the no-training lever
  **[verified 3-0]**; opted-out request data is retained only long enough to
  process the request **[verified 3-0]**; `dg-retention: none` remains the
  separate storage knob.
- **No enrollment/voiceprint feature** to pin YOU on a mono stream.

**Cheapest migration** (mono + `diarize=true` + `diarize_model=latest`, code
already exists as the fallback path) — but the weakest independent diarization
evidence of the shortlist.

### AssemblyAI

- **Streaming diarization now exists** — the historical gap is closed. Enabled
  with `speaker_labels: true` on the same transcription WebSocket; works with
  Universal-3 Pro Streaming and multilingual streaming models. [unverified —
  AssemblyAI docs/blog]
- Newer flagships: **Universal-3 Pro Streaming** (`u3-rt-pro`) and
  **Universal-3.5 Pro Real-Time** (context carryover, 3 latency modes, 19
  languages, noise cancellation). [unverified]
- **Latency:** ~221 ms turn delivery at aggressive settings; independent
  Hamming.ai benchmark over 4M+ production calls: 307 ms P50 (vs 516 ms P50
  measured for Deepgram Nova-3). Diarization overhead described as minimal.
  [unverified — vendor-cited independent benchmark]
- **Quality claims vs Deepgram** (vendor-run): 51% fewer false-alarm speakers,
  80% fewer phantom turns, 11% better cpWER. [unverified — vendor]
- **`max_speakers` hint (1–10)**; labels are **immutable once emitted** (no
  retrospective correction) — good for UI simplicity, bad if an early
  misassignment locks in.
- **Pricing (conflict resolved — the add-on is per-model, both figures are
  real):** the diarization add-on price *scales with the base model*.
  - Base **Universal-Streaming** $0.15/hr **+ $0.06/hr** diarization =
    **$0.21/hr (~$0.0035/min)** — cheaper than we pay Deepgram today.
  - **Universal-3 Pro Streaming** $0.45/hr **+ $0.12/hr** diarization =
    $0.57/hr (~$0.0095/min). (Same $0.12/hr "diarization with revision" add-on
    on the newer Universal-3.5 Pro Real-Time.)
  So the earlier "$0.06 vs $0.12" wasn't a contradiction — it's the cheap
  model vs the flagship. For us the $0.21/hr base tier is the relevant number
  unless a WER spike says we need the Pro model. [search-sourced, July 2026]
- **Billing hazard:** billed on WebSocket session duration *including idle*;
  unterminated sessions auto-close at 3 h and bill the full 3 h. Our 4 h cap
  watchdog and stop paths must reliably close the socket.
- **ZDR terms (current):** AssemblyAI offers **zero data retention of audio and
  transcripts on the Streaming product — but only for accounts opted out of
  model training**; some metadata (for logging/billing) is still kept.
  **Free-tier accounts cannot opt out of training**, so ZDR requires a paid
  account with training opt-out set. EU residency (`api.eu.assemblyai.com`, same
  price) and a self-serve HIPAA BAA are available. So the privacy posture *can*
  match today's Deepgram stance, but it's a paid-account + explicit-opt-out
  configuration, not a default. [search-sourced — AssemblyAI support/docs]
- **No enrollment/voiceprint** to pin YOU.

### pyannoteAI

Diarization specialist — the company behind open-source `pyannote.audio`,
selling hosted "Precision" models. Composes with any STT (keep Deepgram for
words, pyannote for speakers).

- **Streaming diarization is now in beta**: stream live audio over WebSocket,
  get timestamped speaker labels back in real time. Claimed ~300 ms
  diarization latency at Precision-2 accuracy. **Input format is 16 kHz mono
  in 100 ms chunks — exactly our existing pipeline shape** (16 kHz, 100 ms
  forwarder cadence). Max 8 speakers/stream. Free during beta; production
  streaming price unpublished. [unverified — vendor changelog, fetch blocked]
- **Best independently-measured accuracy of anything evaluated.** ETH Zurich
  benchmark (arXiv 2509.26177, 196.6 h multilingual): pyannoteAI commercial
  model best overall at **11.2% DER**; best open-source (DiariZen) 13.3%. Gap
  is real but modest (~2 points). SDBench separately has pyannoteAI Precision-1
  as accuracy leader on nearly every dataset (e.g. 0.20 CALLHOME vs Deepgram's
  0.64). [unverified — independent papers]
- **Voiceprinting / speaker identification** (Precision-2 only; does **not**
  work with the free Community-1 model): generate a biometric voice signature
  from a short sample, identify that speaker across recordings, billed
  *per voiceprint created* rather than per hour.
- **Important limitation for us: identification is a batch/diarization-request
  feature, NOT (yet) wired into the streaming beta.** The streaming WebSocket
  returns *anonymous* speaker labels only (S1/S2…); voiceprint matching runs on
  the batch diarization/identification API (`model=precision-2`). So the clean
  "enroll YOU once, get the YOU label live on the stream" flow is **not an
  advertised capability today** — you'd get anonymous live labels and could
  only resolve *which* label is YOU after the fact (batch) or via a heuristic.
  Confirm directly with pyannoteAI whether streaming identification is on the
  roadmap before betting the architecture on it. [search-sourced, July 2026]
- **Batch pricing** (for reference): €19/mo ≈ 125 h (Developer), €99/mo ≈
  825 h (Starter). Self-hosted enterprise version exists (cloud/on-prem/edge).
- **Caveats:** diarization-only — we'd run **two streams** (Deepgram STT +
  pyannote labels) and join words to speaker segments by timestamp in Rust.
  Word↔segment alignment across two providers' clocks is the hard part.
  Beta product; 8-speaker cap (fine for our calls); pricing risk when beta
  ends; privacy/retention posture not yet reviewed.
- **Local open-source route is not viable for us:** pyannote.audio is
  batch-oriented (streaming needs custom work), and real-time CPU inference on
  end-user laptops is generally considered infeasible without GPU. The SDBench
  paper shows on-device diarization matching pyannote v3 at 9.6× speed
  (Argmax SpeakerKit) — but on an M2 Ultra Mac Studio, not a typical laptop,
  and it's a commercial SDK. Park it.

### Speechmatics

The most interesting *architectural* fit.

- **Real-time single-stream diarization** via `diarization: "speaker"`;
  per-word speaker labels (`S1`, `S2`, … by first appearance, `UU` unknown) on
  every word object. **[verified 3-0]**
- **No default speaker cap**; optional `max_speakers` ≥ 2. **[verified 3-0]**
- **Label-stability tunables:** `prefer_current_speaker` (reduce false
  switches between similar voices) and `speaker_sensitivity` (0–1, how readily
  new speakers are created). Small retrospective label corrections at sentence
  boundaries (requires punctuation enabled). [unverified — docs, votes
  rate-limited]
- **`channel_and_speaker` mode — the right conceptual fit, but a real protocol
  change (answered).** Separate transcription per audio channel *plus*
  diarization within each channel; SaaS max 2 channels. Conceptually: **channel
  1 = mic → deterministic YOU (keep today's guarantee); channel 2 = system
  audio → diarized into S1, S2, … (fixes the multi-remote collapse)** without
  going all-in on mono voice clustering. Labels are channel-scoped, so
  mic-channel echo can't "become" a remote speaker label — though echoed *text*
  on the YOU channel would still need the EchoGuard/AEC layers.
  **It does NOT take our interleaved-PCM shape.** You configure
  `diarization: "channel_and_speaker"` + `channel_diarization_labels` in the
  `StartRecognition` message, then send each channel's audio in its **own
  `AddChannelAudio` message** (channel id + audio), and the server returns
  per-channel `AddTranscript` results. So migrating means:
  (a) **stop interleaving** L/R (drop that forwarder step — arguably a
  simplification, since we already keep mic/system in separate buffers), and
  (b) implement Speechmatics' **stateful JSON handshake protocol**
  (`StartRecognition` → `AddChannelAudio`/`ChannelAudioAdded` seq-ack →
  `AddTranscript`/`EndOfStream`), which is a bigger client than Deepgram's
  "open socket, stream raw binary PCM." The `Transcriber` trait absorbs it, but
  this is a **new protocol module**, not a URL swap. (Resolved July 2026 from
  the official `speechmatics-python-sdk` source: `AddChannelAudio` is
  **base64-in-JSON** — `{"message":"AddChannelAudio","channel":…,"data":<b64>}`
  — so multichannel carries ~33% egress overhead; only mono/single-stream audio
  goes as raw binary frames. Each channel also gets its own
  `EndOfChannel {channel, last_seq_no}`.)
  [verified against SDK source — implemented in `apps/desktop/spike/`]
- **Realtime speaker identification with enrollment:** enroll known speakers
  from 5–30 s clips; streaming transcript segments come back tagged with the
  enrolled label (e.g. "Alice") — the second credible YOU-pinning mechanism,
  usable on plain mono too. [unverified — docs]
- **Pricing:** diarization **included** in base rate. Real-time ~$0.0067/min
  (Standard) / ~$0.0117/min (Enhanced). Older, ~40–50% higher figures still
  circulate on third-party sites — verify on the live page. **Free tier: 480
  min/mo (240 real-time)** — enough to run the spike at zero cost.
  [unverified]
- **Retention / no-training posture (answered — and it's strong).** Speechmatics
  operates as a **GDPR data processor**: it processes Customer Data solely on
  the customer's instruction and does **not** train on it by default (a DPA is
  available; it distinguishes "Customer Data," not used for R&D, from opted-in
  "Partner Data" that is). **HIPAA-compliant, SOC 2 Type II, GDPR**, EU
  processing. Crucially for us, Speechmatics ships a **self-hosted real-time
  container** (on-prem / edge / air-gapped) — the audio can stay entirely
  inside our infrastructure, a *stronger* privacy story than any cloud-only
  option including today's Deepgram. So the no-training/retention posture is at
  least as good as our current stance, with a self-host escape hatch. (Confirm
  the exact default-retention window + a signed DPA before relying on it.)
  [search-sourced — Speechmatics privacy/security pages]
- **Real streaming WER on our audio — only the spike answers this, but here's
  the shape of the risk.** On clean benchmarks Speechmatics is a WER *leader*
  (Ursa-3 ~2.1% WER LibriSpeech-clean, ≈ AssemblyAI Universal-2). But a 2025
  60-language study put its English WER at ~11–12% on *real-world* audio vs
  Soniox 6.5% — i.e. clean-vs-messy diverges hard, and **our audio is the messy
  case**: laptop-speaker echo, cross-talk, 3 speakers, conversational. No public
  benchmark uses audio like ours, so this is exactly what the spike must
  measure — run the Jul 8 3-speaker recording (and `file_source.rs` replays)
  through Speechmatics and compare WER + label stability head-to-head against
  Nova-3 on the *same* files. We have the recordings to do it; the free tier
  covers the cost. Treat WER-vs-Nova-3 as the one open risk that could sink
  Speechmatics despite its architecture and privacy wins.

### Hyperscalers and long tail (thin coverage this pass)

- **Amazon Transcribe:** streaming $0.0001667/s = **~$0.010/min** flat
  (us-east-1, June 17 2026 price file), diarization included (no separate
  SKU), 10-speaker streaming limit. ~$24/user/mo at 40 h — expensive, and
  SDBench DER is mid-pack. [unverified — AWS price file, primary]
- **Soniox:** real-time diarization exists; notable vendor candor that
  real-time attribution has higher error than async and shows *temporary
  speaker switches* that stabilize as context accumulates. Strong WER claims
  (1.25% English, vendor-run). Worth a look if the shortlist disappoints.
- **Google STT v2:** Chirp 3 reportedly added native diarization + first-class
  streaming (~$1.00/hr); **Azure:** conversation transcription multi-speaker
  (~$2.10/hr conversation tier) + speaker recognition service. Both priced
  above the specialists; neither examined in depth this pass.
- **ElevenLabs Scribe / Gladia / Rev.ai:** not usefully covered by this run;
  Scribe appears batch-diarization-first. Revisit only if needed.

---

## Benchmarks summary

| Source | Type | Headline for us |
|---|---|---|
| ETH Zurich, arXiv 2509.26177 (2025-09) | Independent, batch, 196.6 h multilingual | pyannoteAI best overall **11.2% DER**; DiariZen 13.3% best OSS; NVIDIA Sortformer v2-streaming fastest (RTF 214×). Errors dominated by missed speech, then speaker confusion — confusion worsens with speaker count. |
| SDBench, arXiv 2507.16136 (2025-07) | Independent suite, batch | pyannoteAI lowest DER nearly everywhere (CALLHOME 0.20); **Deepgram nova-3 worst/near-worst (CALLHOME 0.64, AliMeeting 0.81)**. Speaker-count accuracy weak for *all* vendors (pyannoteAI 48% on CALLHOME, Deepgram 33%) — counting speakers is the industry-wide weak spot, directly relevant to 3-speaker calls. |
| Hamming.ai (via AssemblyAI, 4M+ calls) | Independent-ish, streaming latency | AssemblyAI U3 Pro 307 ms P50 vs Deepgram Nova-3 516 ms P50. |
| pyannoteAI public benchmark | Vendor, batch | Precision-2 lowest DER across 10 domains vs Deepgram/AssemblyAI/ElevenLabs/Soniox/Speechmatics/GPT-4o/AWS/NeMo. Directionally consistent with the independent papers. |
| AssemblyAI vs Deepgram streaming diarization | Vendor | 51% fewer false-alarm speakers, 80% fewer phantom turns, 11% better cpWER. |

**No independent *streaming* diarization benchmark covering these vendors was
found** — SDBench's real-time section measures transcription latency only.
Streaming label stability over a long call is exactly what our spike has to
measure ourselves.

### Highest potential quality: pyannoteAI (Precision-2)

On the evidence, **pyannoteAI has the highest quality ceiling for speaker
diarization** — and it's the only option that leads in *independent*
(non-vendor) benchmarks, not just its own:

- **ETH Zurich** (arXiv 2509.26177): best overall at **11.2% DER**, ahead of
  the best open-source system (DiariZen, 13.3%).
- **SDBench** (arXiv 2507.16136): lowest DER on nearly every dataset —
  **0.20 vs Deepgram's 0.64 on CALLHOME**, 0.17 vs 0.37 on DIHARD-III (~2–3×
  fewer errors than Deepgram's native diarization).
- Its own 10-domain benchmark has Precision-2 first against Deepgram,
  AssemblyAI, Speechmatics, ElevenLabs, Soniox, GPT-4o, AWS and NeMo —
  directionally consistent with the independent results above.

Two honest caveats on that ceiling:

1. **It's a *diarization-only* ceiling, proven in *batch*.** pyannoteAI doesn't
   transcribe words — you'd pair it with a separate STT and join by timestamp.
   And the independent DER numbers are batch; the streaming beta *claims*
   Precision-2 parity but that's vendor, unverified, and pre-GA. So pyannoteAI
   is the **quality target to beat**, with the real question being whether the
   ceiling survives in real time (the #1 thing our spike must measure).
2. **For a single-vendor STT+diarization** (simpler than running two streams),
   the strongest *claimed* streaming quality is **AssemblyAI Universal-3 Pro**
   (vendor: 11% better cpWER, 51% fewer false-alarm speakers, 80% fewer phantom
   turns vs Deepgram Nova-3) — but no independent streaming-diarization
   benchmark exists to confirm it. Deepgram's own diarization is the **weakest**
   of the set on independent evidence, so "just turn on `diarize`" buys the
   least quality.

**So:** if diarization quality is the deciding factor, pyannoteAI is the
highest-potential option (pending a streaming-quality spike); if a single
integrated vendor matters more, AssemblyAI is the best-evidenced streaming bet.
Speechmatics wins on *architecture fit* (the `channel_and_speaker` YOU-pinning),
not on any measured accuracy lead — its WER may even trail Nova-3, which the
spike must check.

## Cost model (40 h/user/month = 2,400 min)

**Real baseline: total Deepgram spend last month was $16.68** (whole
dogfooding fleet, all usage), on **basic pay-as-you-go** — no committed-use,
growth-tier, or volume discount. This supersedes the stale `DECISIONS.md`
$0.0043/min → $10.32/user/mo assumption. It's a *total*, not a per-minute
rate, but at PAYG Nova-3 streaming list rates (~$0.0058–0.0077/min) it implies
very roughly **35–50 billed hours** of audio last month across the fleet.

Two consequences of being on PAYG:

- **List rates apply to us today.** Use each provider's on-demand/PAYG column
  in the table below, not their discounted tiers. The growth/volume rows
  (Deepgram committed-use, Speechmatics' 500 h/mo −20%, AssemblyAI concurrency
  plans) only matter later, once the fleet aggregates past dogfooding.
- **The decision is about quality, not cents.** Transcription is a **~$17/mo
  line item at current scale**; every shortlisted provider is within ~2× of
  that and all are small next to LLM COGS. Pick on diarization quality and the
  YOU-label architecture, not per-minute price.

| Option | $/min (w/ diarization) | $/user/mo @40 h | Notes |
|---|---|---|---|
| Deepgram Nova-3 streaming (list, low est.) | ~$0.0068 | ~$16.30 | $0.0048 base + $0.002 diarization add-on (one source) |
| Deepgram Nova-3 streaming (list, high est.) | ~$0.0077+ | ~$18.50+ | Other sources; **MIP opt-out may roughly double headline rates — read our invoices** |
| AssemblyAI Universal-Streaming + diar. | ~$0.0035 | **~$8.40** | $0.15/hr + $0.06/hr; billed on session time incl. idle |
| AssemblyAI U3 Pro Streaming + diar. | ~$0.0095 | ~$22.80 | $0.45/hr + $0.12/hr |
| Speechmatics Standard (diar. included) | ~$0.0067 | ~$16.10 | Free 240 min/mo real-time tier for the spike |
| Speechmatics Enhanced | ~$0.0117 | ~$28.10 | |
| pyannoteAI streaming + keep Deepgram STT | Deepgram + TBD | ~$16.30–18.50 + TBD | Streaming diarization free in beta; post-beta price is the open risk |
| Amazon Transcribe streaming | ~$0.0100 | ~$24.00 | Diarization included; 10-speaker cap |

All figures [unverified] pending live-page checks; treat as ±30% until then.

## Architecture fit notes

- All shortlisted options are WebSocket streams a `tokio-tungstenite` client
  can drive with 16 kHz linear16 PCM — same shape as `DeepgramStream`. The
  `Transcriber` trait swap is genuinely small; the bigger integration items
  are backend-side (per-provider key minting mirroring
  `/v1/deepgram/token`) and the label-mapping layer.
- **The YOU-label problem is the real design decision.** Three viable shapes:
  1. **Two channels, diarize the remote one** (Speechmatics
     `channel_and_speaker`): keeps today's deterministic YOU, fixes
     multi-remote collapse, smallest conceptual change. Still two-channel —
     but the *hack* part (voice attribution by channel) only ever applied to
     remote speakers, which this fixes.
  2. **Mono mix + voice enrollment** (Speechmatics speaker ID for *live*
     pinning; pyannoteAI voiceprint only resolves YOU in *batch* today): a
     one-time "read this sentence" step enrolls the user's voice so the
     diarizer pins YOU and echo decays into duplicate-text-only. Cleanest
     long-term, but it's biometric data — see the **Legal** section; this is a
     separately-scoped project, not a spike config.
  3. **Mono mix + heuristic YOU assignment** (any provider): tag the speaker
     whose speech correlates with mic-channel RMS as YOU. No vendor
     dependency, but re-implements attribution logic we're trying to delete.
- Label revision semantics differ: AssemblyAI labels are immutable;
  Speechmatics applies small sentence-boundary corrections; Soniox documents
  temporary switches. The transcript store and coach cursors assume
  append-only utterances today — retroactive relabeling would need a
  `transcript:utterance_updated` event or acceptance of provisional labels.
- Deepgram-specific plumbing that would need generalizing: grant-token
  minting (`/v1/deepgram/token`), the settings `model` field, URL builders,
  and the `sys_channel_silent` telemetry which assumes the stereo layout.

## Shortlist and proposed spike

1. **Speechmatics** — first spike. `channel_and_speaker` is a drop-in fix for
   the exact observed failure (multi-remote collapse) while keeping
   deterministic YOU; enrollment-based speaker ID is a second path; free tier
   covers the whole spike. Risks: WER vs Nova-3, latency, retention posture.
2. **AssemblyAI** — second spike. Cheapest with diarization, credible
   streaming-diarization quality claims vs Deepgram, lowest measured streaming
   latency. Risks: mono-only (YOU needs a heuristic), 10-speaker hint cap,
   session-duration billing.
3. **pyannoteAI streaming beta** — parallel experiment, not a migration
   candidate yet. Best measured accuracy family; free during beta. Note:
   streaming emits *anonymous* labels only — voiceprint YOU-pinning is
   **batch-only** today, so live YOU still needs the mic-RMS heuristic. Risks:
   beta, two-stream alignment complexity, unpublished post-beta pricing.
4. **Deepgram mono + `diarize_model=latest`** — baseline control in the spike
   (zero new integration), but independent DER evidence says don't expect it
   to win.

**Spike protocol** (per provider, using `audio/file_source.rs` replay + live
calls): (a) a real 40-min 3-speaker call on laptop speakers — measure label
stability (does S2 stay S2?), speaker-count correctness, echo behavior on the
mono mix; (b) latency from word spoken → labeled final utterance (nudge-loop
budget); (c) WER spot-check vs Nova-3 on the same audio; (d) confirm
retention/no-training controls contractually, not just in docs; (e) verify
real pricing from the account console, including our MIP-opted-out Deepgram
rate as the true baseline.

### Spike harness (implemented July 2026)

`apps/desktop/spike/` — dev-only workspace crate `nugget-diar-spike` (own
crate for the same bundler reason as `nugget-eval`; deliberately independent
of the `nugget` lib because the app's `Transcriber` erases raw provider
speaker labels into Founder/Prospect, which is the very signal the spike
measures). It implements shortlist items 1 and 4:

```bash
# keys: SPEECHMATICS_API_KEY / DEEPGRAM_API_KEY via env or a gitignored .env
# (repo root, apps/desktop/, or apps/desktop/spike/)
cargo run -p nugget-diar-spike -- --file call.m4a                      # both providers, mono, realtime pace
cargo run -p nugget-diar-spike -- --file call.wav --sm-mode channels   # Speechmatics channel_and_speaker (stereo file: L=mic, R=system)
cargo run -p nugget-diar-spike -- --file call.mp3 --pace fast          # quick transcript-quality pass, no latency numbers
```

**First results (July 13 2026, short real recordings — user's mic + YouTube
audio through laptop speakers, i.e. the dogfood echo condition):**

| Test | Condition | Speechmatics (mono, enhanced) | Deepgram (nova-3, diarize) |
|---|---|---|---|
| 2-spk sparse | 2 speakers; spk 2 says one line | ✓ found both | ✗ collapsed to 1 speaker |
| 2-spk echo | user + 1 video voice on speakers | ✓ 2 speakers | ✓ 2 speakers |
| 3-spk echo | user + 2 video voices on speakers | ✓ 3 speakers, **0 attribution errors**, labels stable 78s | ✓ 3 speakers, **3 attribution errors** |
| latency | `max_delay` sweep 1.0/2.0/4.0 | p50 ≈ max_delay+0.2s; labels identical across sweep | p50 0.3–0.5s |

- **The Jul 8 diagnosis sharpens: the collapse was the *stereo channel path*,
  not (primarily) Deepgram's diarizer.** On mono + diarization both providers
  held 3 echo-condition speakers apart. The structural fix is leaving
  channel-only attribution; the vendor question is about the error margin.
- **Where the vendors split:** Deepgram missed a *sparse* speaker entirely
  (the "quiet cofounder who chimes in once" case), and on the 3-speaker clip
  produced two **phantom one-word turns** assigned to the wrong speaker (one
  handed the *user* a word from a remote monologue — exactly what poisons
  talk-ratio and what-did-the-founder-say signals) plus one merged turn.
  Speechmatics had zero attribution errors on the same audio and slightly
  cleaner text ("self-harm" vs Deepgram's "self harp"). Independently
  corroborates the "phantom turns" failure AssemblyAI's vendor comparison
  claims for Deepgram.
- **Speechmatics latency is `max_delay`-dominated and the knob was safe on
  these clips:** `max_delay=1.0` → ~1.3s finals with labels identical to the
  4.0 run. Slower than Deepgram's ~0.3–0.5s but well inside the 12s coach
  tick. Echo on the mono mix produced no phantom *speaker* on either provider
  (as predicted above — the echo/attribution decoupling holds).
- **Deepgram's `diarize_model=latest` param appears not to exist on the
  streaming endpoint** — 400 Bad Request when added (auth fine without it).
  Treat the [unverified] claim above as wrong for `v1/listen` streaming; the
  default diarizer is the only one, and it's what produced the errors here.
**Long-call result (July 14 2026, 36-min All-In podcast through laptop
speakers + user interjecting twice, Speechmatics mono, `max_delay=1.0`):**

- **Sparse-speaker label stability held across 12.5 quiet minutes.** The
  user's two short interjections (22:37 and 35:04, 13.5s total talk) both came
  back as the same label (S5) — the "silent founder rejoins" case, under echo,
  on the label that matters most. This is the case Deepgram erased on the
  short clip.
- **Compact label set over 36 min:** 6 speakers vs ~5 ground truth (4 hosts +
  user; S2 at 48s is plausibly intro/ad voice). No fragmentation. One visible
  defect: S1 (51% talk share, mostly the moderator) appears to have absorbed
  at least one monologue from the host with the most similar register —
  partial merge of the two closest voices, needs an audio spot-check to
  confirm.
- **Speechmatics sustained ~2.8x realtime ingest** (2139s of audio in 776s
  wall) on the realtime endpoint without dropping. **Deepgram's streaming
  socket dies on sustained faster-than-realtime input** — a 36-min file got
  'connection closed' both unthrottled and at 5x; the harness caps its fast
  pace at 2x. (Deepgram long-call baseline still pending re-run at 2x.)

- **Still open:** Deepgram's long-call baseline (2x re-run); audio spot-check
  of the suspected S1 merge; `channel_and_speaker` on a real stereo capture;
  WER on a real discovery call; DPA/retention confirmation and console
  pricing.

Per run it writes `spike-out/<stem>/<run>.{jsonl,txt,summary.json}` — speaker
turns, a readable transcript for WER eyeballing, and a summary (distinct
speakers, label switches, per-speaker talk time, final-transcript latency
p50/p95 vs stream time when paced realtime). `spike-out/` is gitignored:
transcripts of real calls never get committed. The Deepgram baseline mirrors
the production privacy posture (`dg-retention: none` + `mip_opt_out=true`);
Speechmatics protocol facts (binary AddAudio for mono, base64-in-JSON
`AddChannelAudio` + per-channel `EndOfChannel` for multichannel — resolving
the open question below) were taken from the official `speechmatics-python-sdk`
source. AssemblyAI (shortlist item 2) is not wired in yet — add an
`assemblyai.rs` module beside the other two if the first spikes disappoint.

## Open questions

- ~~What are we actually paying Deepgram today?~~ **Answered: $16.68 total last
  month.** Remaining gap: the billed-minutes behind it, to derive a true
  per-minute rate (needed only if a future decision turns on cents/min — at
  this scale it doesn't).
- ~~Speechmatics: does `channel_and_speaker` accept our exact interleaved-PCM
  shape or require `AddChannelAudio` message framing?~~ **Answered (July
  2026, from SDK source):** base64-in-JSON `AddChannelAudio` framing, per-
  channel `EndOfChannel` — implemented in the spike harness
  (`apps/desktop/spike/`). Remaining: real streaming WER on our call audio —
  run the harness on the Jul 8 recording.
- ~~pyannoteAI: does voiceprint identification work on streaming or batch?
  Post-beta price?~~ **Answered:** identification is Precision-2, **batch
  only** today — the streaming beta emits anonymous labels; streaming price is
  unpublished (free during beta). See the pyannoteAI section.
- ~~AssemblyAI: which diarization add-on applies to which model; ZDR state?~~
  **Answered:** add-on is per-model ($0.06/hr base, $0.12/hr Pro); ZDR on
  Streaming requires a paid account opted out of training. See the AssemblyAI
  section.
- ~~Speechmatics: retention/no-training; streaming WER; `channel_and_speaker`
  protocol?~~ **Answered:** GDPR processor, no default training, HIPAA/SOC 2,
  **self-hosted container available** (strongest privacy of the set);
  `channel_and_speaker` needs **`AddChannelAudio` framing (a new protocol
  module, not our interleaved PCM)**; streaming WER on *our* audio is
  spike-only — strong on clean benchmarks, unproven on echo/cross-talk. See the
  Speechmatics section. The one genuinely open item is **WER-vs-Nova-3 on our
  own recordings** — measurable now, not researchable.

## Legal: biometric voiceprint enrollment (do this before any YOU-pinning ships)

The enrollment shapes above (pyannoteAI voiceprint, Speechmatics speaker ID)
turn on **creating and storing a biometric voice signature of the user** — a
regulated category our current legal + data architecture does **not** cover.

- **What the law treats a voiceprint as.** A voiceprint is a biometric
  identifier under **Illinois BIPA** (written notice + written consent +
  published retention/destruction policy required; **private right of action**,
  statutory damages $1,000–$5,000 per violation — the sharpest US risk), a
  "sensitive personal information" category under **CCPA/CPRA**, and **GDPR
  Art. 9 special-category data** (processing prohibited absent explicit consent
  or another Art. 9 basis). Texas CUBI and Washington also apply.
- **Where our T&C stands today.** §7.1 promises "Audio does not transit through
  our servers" and "Audio is not persistently stored as audio files"; §8.4 and
  §10.2 scope our retained data to usage metrics + Custom Mode definitions and
  state we retain none of the transcript/audio/AI-request content. A voiceprint
  is a **new retained category of biometric data** that none of these clauses
  contemplate. Shipping enrollment as-is would put the product **out of line
  with its own Terms**, before any statute is even reached.
- **The counterparty landmine.** You may enroll the *user's* own voice with
  their consent. You must **not** generate voiceprints of the other call
  participants — they haven't consented, and BIPA/GDPR liability for
  biometrics of non-consenting third parties is exactly the fact pattern behind
  the largest BIPA settlements. Any enrollment feature must be strictly
  user-voice-only, with a hard guarantee it never voiceprints counterparties.
- **Architecture that de-risks it most.** Prefer a design where the voiceprint
  **never leaves the device** (mirror the on-device DB-key model in
  `store/crypto.rs`): enroll locally, match locally, store the template in the
  OS keychain / encrypted local DB, never send it to our backend or a vendor.
  That keeps §7.1's "audio doesn't transit our servers" promise intact and
  sidesteps most retention obligations. **The catch:** pyannoteAI voiceprinting
  and Speechmatics speaker ID are **cloud** features — the enrollment sample
  (and arguably the template) crosses a third-party boundary, which reopens
  §7.1 and triggers vendor-DPA + consent review. A fully local voiceprint would
  need a local model (Argmax SpeakerKit-class), which is its own project.
- **If we ship cloud enrollment anyway,** the minimum is: (a) a dedicated
  consent step distinct from the recording-consent flow; (b) a new T&C/Privacy
  Policy section covering biometric collection, purpose, retention window, and
  deletion (with a bump to `CURRENT_TOS_VERSION` / `CURRENT_PP_VERSION` in
  `lib/legal.ts` to re-prompt every user); (c) a published retention/destruction
  schedule; (d) a user-initiated "delete my voiceprint" path; (e) confirmation
  the vendor's DPA permits biometric processing and no training on it.
- **Bottom line:** enrollment-based YOU-pinning is a **legal/product project,
  not a config flag.** For the spike, pin YOU with a **non-biometric heuristic**
  (correlate the diarized speaker with mic-channel RMS energy) or keep the
  **two-channel `channel_and_speaker`** shape where the mic channel *is* YOU by
  construction — both avoid biometric data entirely. Treat voiceprint
  enrollment as a later, separately-scoped track with counsel review. This is
  research/analysis, not legal advice — get a lawyer before shipping.
