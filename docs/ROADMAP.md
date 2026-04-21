# Discovery — Roadmap / TODOs

Parked ideas and future work. Items here aren't committed — they're snapshots
of thinking so the context isn't lost when we come back. When one of these
graduates to a real task, move the relevant detail into the PR description
or a `DECISIONS.md` entry and delete it here.

---

## Auto-detect meeting start (Zoom / Google Meet)

**Goal.** When the user joins a Zoom or Google Meet call, the app proactively
suggests starting a Discovery session — one click to record instead of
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
Surface a native notification ("Meeting detected — start a Discovery
session?") when both signals agree. Defer (3) until there's PMF signal
strong enough to justify the OAuth-verification slog.

### Cold-start detection (call is already in progress)

The approaches above are framed as event-driven ("watch for Zoom launching"
/ "watch for the mic becoming active"), which misses the case where the
founder opens Discovery mid-call — the meeting app was already running
when Discovery started, so no launch event ever fires. Fix:

- On app launch, run a one-shot scan: enumerate running processes for
  known meeting-app bundle IDs, and (on macOS) ask CoreAudio whether any
  of those processes currently holds the default input endpoint.
- If a match is found, surface the "Meeting detected — start a Discovery
  session?" prompt immediately, same UX as the live-detection path.
- Debounce with a "don't re-prompt within N minutes" cookie so quitting
  and relaunching Discovery during the same call doesn't nag.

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
launches, cold-start scan for the "opened Discovery mid-call" case,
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
  ~100-line extension that pings Discovery over localhost on active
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
