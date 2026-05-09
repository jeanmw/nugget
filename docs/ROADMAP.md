# Nugget — Roadmap / TODOs

Parked ideas and future work. Items here aren't committed — they're snapshots
of thinking so the context isn't lost when we come back. When one of these
graduates to a real task, move the relevant detail into the PR description
or a `DECISIONS.md` entry and delete it here.

---

## Auto-detect meeting start (Zoom / Google Meet)

**Goal.** When the user joins a Zoom or Google Meet call, the app proactively
suggests starting a Nugget session — one click to record instead of
"remember to press the hotkey before the prospect says hi."

**Why it's worth doing.** The highest-friction moment in the product today is
starting the session on time. Missing the first 30 seconds of the call
(intros, context) is common in dogfooding. An auto-detected "Start session?"
prompt removes that friction and pushes the product from "tool you have to
remember" to "tool that shows up when you need it."

### Approaches, in rough order of feasibility

1. **Process detection (easiest, approximate).** Watch for `zoom.us` / Zoom
   processes launching on macOS, or Chrome/Arc/etc. loading `meet.google.com`
   in an active tab. Cheap, no OAuth. Downside: false positives on "I opened
   Zoom to check my camera." Mitigation: require both "process up" AND "audio
   output active to a known meeting-app PID" before surfacing the prompt.

2. **OS-level audio-focus signal.** When a call starts, the meeting app
   acquires the default audio input (mic) and plays to output. We already
   hook ScreenCaptureKit for system audio — extend the Swift helper to emit
   an event when a known meeting bundle ID (`us.zoom.xos`, Chrome with a
   `meet.google.com` tab) starts consuming the default input device.
   Windows equivalent: WASAPI `IAudioSessionNotification` on the default
   render endpoint.

3. **Google Calendar integration.** Poll the user's primary calendar, match
   events with a `meet.google.com` or `zoom.us` URL, prompt at
   `event.start - 1min`.
   - Pros: works before the user even opens the app. Covers the "I always
     forget to start recording" case that (1) and (2) don't catch until
     after the meeting app is already running.
   - **Hurdles** (the "production-readiness" concern):
     - **OAuth scopes.** `calendar.events.readonly` is sensitive. Google
       requires formal OAuth verification (privacy policy URL, homepage,
       demo video, security questionnaire) before non-test users can log in.
       Typical timeline: 4–8 weeks.
     - **Token storage.** Refresh tokens need to live in the OS keychain,
       not `tauri-plugin-store`. This is the one case that probably
       warrants the keychain even though `DECISIONS.md` explains why we
       switched away from it for API keys — a leaked Google refresh token
       = calendar read for life.
     - **Background polling vs push.** A local tokio polling task is
       simplest but wakes the process every N minutes; calendar push
       notifications via watch endpoint are cleaner but require webhook
       infra we don't have today.
     - **Revocation UX.** The user needs a visible "disconnect Google"
       button that actually revokes the token server-side, not just drops
       it locally. Google's compliance review will ask about this.

4. **Parsing `~/Library/Calendars` directly (macOS).** Don't. Breaks on any
   Apple rev, no Windows equivalent.

### Recommended first cut

Ship (1) + (2) together as a purely-local feature — no OAuth, no backend.
Surface a native notification ("Meeting detected — start a Nugget
session?") when both signals agree. Defer (3) until there's PMF signal
strong enough to justify the OAuth-verification slog.

### Cold-start detection (call is already in progress)

The approaches above are framed as event-driven ("watch for Zoom launching"
/ "watch for the mic becoming active"), which misses the case where the
founder opens Nugget mid-call — the meeting app was already running
when Nugget started, so no launch event ever fires. Fix:

- On app launch, run a one-shot scan: enumerate running processes for
  known meeting-app bundle IDs, and (on macOS) ask CoreAudio whether any
  of those processes currently holds the default input endpoint.
- If a match is found, surface the "Meeting detected — start a Nugget
  session?" prompt immediately, same UX as the live-detection path.
- Debounce with a "don't re-prompt within N minutes" cookie so quitting
  and relaunching Nugget during the same call doesn't nag.

This is cheap — no background daemon, just a ~100ms scan at startup — and
covers the real-world "I forgot until 5 minutes in" case that the
launch-watcher alone can't.

### Blockers before starting

- The stealth-recording gate (screen-capture invisibility —
  `NSWindowSharingNone` / `WDA_EXCLUDEFROMCAPTURE`) must be solid on both
  platforms so an auto-started session isn't visible to the prospect in a
  screen-share. Currently applied to the main + pill windows; verify the
  suggestion-prompt window inherits or sets the flag.
- UX design for the suggestion prompt — must be dismissable with one
  keystroke, must NEVER auto-start recording without a click (consent).
- Privacy copy. "We detected you're in a meeting" reads creepy if not
  framed right; the UI needs to make clear that nothing leaves the device
  just because detection fired.

### Status

**Phase 1 shipped (2026-04-20).** Process-based detection for Zoom and
Microsoft Teams + window-title-based detection for Google Meet. Cross-
platform via `sysinfo` + CoreGraphics `CGWindowListCopyWindowInfo` on
macOS and `EnumWindows` on Windows. 15s stability gate against transient
launches, cold-start scan for the "opened Nugget mid-call" case,
15-min per-app localStorage cooldown after a dismiss. Consent-first:
the toast never auto-starts a session, always requires a click.
Settings toggle under "Meeting detection". See `meeting_detector/`,
`MeetingDetectedToast.tsx`, DECISIONS.md entry dated 2026-04-20.

**Still parked:**

- **Phase 1.5 (only if false positives prove annoying): Browser
  extension for Meet detection.** The current window-title approach
  matches "Google Meet" in any visible browser window — false-
  positives when the user has a Meet tab open but isn't in a call,
  or when another tab's title happens to contain the phrase. A
  ~100-line extension that pings Nugget over localhost on active
  `meet.google.com` tabs is the nuclear option. Defer unless the
  heuristic misses badly in practice.
- **Phase 2: Audio-focus confirmation.** Add an "actually holding the
  mic" check alongside the process/window match — macOS via CoreAudio
  `kAudioDevicePropertyDeviceIsRunningSomewhere`, Windows via WASAPI
  `IAudioSessionEnumerator` + `IAudioSessionControl2::GetProcessId`.
  Cuts false positives when Teams is running but you're just chatting,
  and when a Meet tab is open in a background window. Not needed yet —
  the 15s stability gate plus dismiss cooldown handles the worst of it.
- **Phase 5: Google Calendar integration.** Covers the proactive
  "before the call even starts" case that no local signal can hit.
  Requires OAuth verification (4–8 week queue), keychain-backed refresh
  token storage, a revocation UX. Worth doing once PMF is clearer; the
  local detector covers the immediate value prop.

---

## Restore in-place auto-update with minisign signature verification

**Goal.** Replace the current "browser-redirect" update flow (banner →
opens DMG/MSI in browser → user manually installs) with `tauri-plugin-updater`'s
in-place download + relaunch. Adds back the minisign signature layer
on the update bundle as a defense-in-depth check on top of OS-level
code signing (Apple Developer ID, Azure Trusted Signing).

**Why deferred.** `tauri-action@v0`'s `latest.json` emission was
unreliable in our CI — every release on both macOS and Windows logged
`Signature not found for the updater JSON. Skipping upload...` even
with all signing secrets correctly set, so no manifest ever made it to
R2. Fixing it is a ~60–90 min CI rewrite (build artifacts as GH Actions
artifacts → compose `latest.json` ourselves → upload directly to R2)
that didn't make sense for pre-PMF beta.

**Why safe to defer.** Per-install activation (`install_allowlist` +
keychain `auth-token`) is the actual access boundary; the public DMG
URL is a paperweight without admin approval. OS-level signatures
catch tampered binaries at install time. The only attack the missing
minisign layer leaves open is a CDN swap of an Apple-signed binary
that *also* has a valid Apple cert — far down the threat stack for a
beta with hand-managed installs.

**When to do it.** Audience >~50 users (manual reinstall stops
scaling) OR a "force update within hours" security use case appears
OR we move off OS-trusted CAs. Full plan + threat-model table in
`docs/DISTRIBUTION.md` "TODO — restore in-place auto-update".

---

## Pre-distribution: managed model proxy (replaces BYO API keys)

**Goal.** Once we ship a public distributable, end users will no longer pick
their own provider/model or paste API keys. Nugget decides which models
to use; calls flow through our backend with server-held keys. This entry
captures the work to get there.

**Why a backend proxy and not other options.**

- **Bake a key into the binary** — broken by definition. Mac/Windows
  binaries are routinely reversed; any secret shipped to the client is
  public the day after distribution. Don't.
- **Run small models locally** — quality bar for live coach + audit is
  too high for consumer-laptop models (Llama-3-8B class) at our prompt
  complexity (~2–4K-token system prompt with skepticism framing). Adds
  RAM pressure, battery drain, and ~4 GB to distribution size for a
  measurable quality regression. Park as a future "offline mode" only
  if a user actually asks for it.
- **OAuth-style BYO-vendor-account** — Anthropic/OpenAI don't expose
  end-user OAuth in a way that fits a consumer app, and our users
  don't have AI-provider accounts. No.
- **Backend proxy with server-held keys** — what we want. Keys stay
  in `fly secrets`, never reach the client. Per-install auth + quota.
  Centralized cost control. Easy to swap providers or A/B models.

### Work items

1. **Auth.** Extend the install-scoped token introduced for telemetry
   into a per-request bearer used by all model + transcription calls.
   Same `install_id` → backend mints a short-lived signed token at
   first launch; client refreshes on rotation. No user accounts
   required for v1.

2. **Proxy routes.**
   - `POST /proxy/anthropic/messages` — forwards to Anthropic's
     Messages API. Streams SSE through to the client. Preserves the
     `prompt-cache-control` headers — caching is per-key, so we get
     hits across all installs hitting the same surface.
   - `POST /proxy/deepgram/listen` — websocket bridge. Client opens
     WS to our backend; backend opens WS to Deepgram with our key
     and `dg-retention: none`. Each frame relays both ways.
   - `POST /proxy/openai/...` and `POST /proxy/deepseek/...` for the
     audit-tier alternatives (DeepSeek added 2026-04-27 — see
     DECISIONS.md).

3. **Sticky routing for prompt caching.** When we eventually run
   multiple keys per provider (rate-limit headroom, failover), pin
   each `install_id` to one key via consistent hashing so its
   prompt cache stays warm. Fanning out across keys naively kills
   the cache hit rate and spikes live-coach COGS 4–5× (see CLAUDE.md).
   Single key per provider is fine until rate limits actually bite.

4. **Per-install quota / abuse protection.**
   - Daily token budget per install (start: ~200K tokens/day, tune
     with real data). Enforced in the proxy. Reject with a clear
     in-app message at the limit.
   - Per-install rate limit (e.g. 1 active live-coach stream + 1
     audit at a time; reject parallel duplicates).
   - Per-IP limit as a coarse layer on top in case a single
     `install_id` is shared across a fleet.

5. **Provider zero-retention flags.**
   - Anthropic: opt into the no-log header / zero-retention tier on
     the org we proxy through. Document in DECISIONS.md.
   - Deepgram: keep `dg-retention: none` on every WS — currently set
     in the desktop client; move responsibility to the proxy and
     verify in tests.
   - Backend logs request *metadata only* (install_id, surface,
     token counts, latency, status code). Never prompt content,
     transcript fragments, or model output. Add a unit test that
     asserts the request-logging middleware filters bodies.

6. **Settings-UI surgery.** In distributable builds:
   - Hide the per-tier provider/model selectors.
   - Hide all API-key entry fields. Replace with a single
     "Models managed by Nugget" status row.
   - Keep a hidden dev override (env var or build flag) so we can
     swap models during dogfooding without a release.

7. **Token-cost telemetry.** Add a `model_call_completed` event to
   the telemetry allow-list with `{ surface, model, prompt_tokens,
   completion_tokens, cached_tokens, latency_ms, status }`. Lets us
   tune budgets, spot regressions, and watch cache hit rate per
   surface. No prompt or response content, ever.

8. **Cost-monitoring dashboard.** Extend `/admin/metrics` with a
   per-day spend estimate (token counts × current provider rates),
   broken down by surface and provider. Alarm threshold (Slack
   webhook?) when daily spend crosses a configurable cap.

9. **Key rotation runbook.** Document in DECISIONS.md: how to
   rotate an Anthropic / Deepgram / OpenAI / DeepSeek key without
   nuking the prompt cache (issue new key, update Fly secret, drain
   in-flight streams, redeploy). Rotate infrequently — caching is
   per-key.

10. **Migration story for existing dogfooders.** Anyone running the
    pre-distribution build with their own keys should keep working
    (BYO mode behind a build flag) so we don't break the team's own
    usage on the day we cut over.

### Out of scope here

- User accounts / login flow. The install-scoped token is enough
  for v1; user accounts come with sharing (separate roadmap entry).
- Paid tiers / billing. Single global free tier with a per-install
  cap until we have signal on willingness to pay.
- Self-hosted-by-the-customer mode. Maybe enterprise-tier later;
  not on the path to first distribution.
