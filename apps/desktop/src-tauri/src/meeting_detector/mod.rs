//! Proactive detection of running video-call apps.
//!
//! Two signals are combined:
//! - **Process name match** — detects Zoom and Microsoft Teams, which have
//!   their own top-level processes.
//! - **Window-title scan** — detects Google Meet (a browser tab) and also
//!   lets us capture a meaningful session title when the user accepts
//!   the prompt. The window-title scan runs once per tick and is
//!   cross-referenced with the sysinfo process snapshot.
//!
//! Emits `meeting:detected` once the signal has been present across two
//! consecutive scans (stability gate, ~1-2s) or immediately on
//! `cold_start_scan` if the app is already up when Nugget launches.
//! Per-app dedup prevents re-firing every tick; the flag resets when the
//! app disappears so quitting + rejoining a call fires again.

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sysinfo::{ProcessRefreshKind, RefreshKind, System};
use tauri::Manager;
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::{NotificationExt, PermissionState};

/// Display priority when multiple apps are detected simultaneously
/// (e.g. Zoom idling in the background + Meet tab just opened). Meet
/// emits last so it wins the last-write-wins state machine in the
/// frontend toast — the browser tab is almost always the thing the
/// user just did, while Zoom might have been running all day.
const EMIT_ORDER: &[MeetingApp] = &[MeetingApp::Zoom, MeetingApp::Teams, MeetingApp::Meet];

#[cfg(target_os = "macos")]
mod notification_macos;
#[cfg(target_os = "windows")]
mod notification_windows;
#[cfg(target_os = "macos")]
pub(crate) mod window_scan_macos;
#[cfg(target_os = "windows")]
mod window_scan_windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingApp {
    Zoom,
    Teams,
    Meet,
}

impl MeetingApp {
    pub fn display_name(self) -> &'static str {
        match self {
            MeetingApp::Zoom => "Zoom",
            MeetingApp::Teams => "Microsoft Teams",
            MeetingApp::Meet => "Google Meet",
        }
    }

    /// Stable lowercase slug, matching the `serde(rename_all =
    /// "snake_case")` wire form the frontend sends back.
    pub fn slug(self) -> &'static str {
        match self {
            MeetingApp::Zoom => "zoom",
            MeetingApp::Teams => "teams",
            MeetingApp::Meet => "meet",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        match s {
            "zoom" => Some(MeetingApp::Zoom),
            "teams" => Some(MeetingApp::Teams),
            "meet" => Some(MeetingApp::Meet),
            _ => None,
        }
    }
}

/// Per-app "the user already responded to this meeting" set, shared
/// between the detector loop and the `acknowledge_meeting` command.
///
/// When the user dismisses ("Not now") or starts a session from the
/// meeting prompt, the frontend acknowledges that app. The detector
/// then suppresses both the `meeting:detected` event AND the native
/// banner for that app until the meeting actually ends (`meeting:ended`
/// clears the ack), so a single "no thanks" sticks for the rest of the
/// call instead of re-nagging on every re-detection. Managed as Tauri
/// state in `lib.rs`.
#[derive(Default)]
pub struct MeetingAckState {
    acked: Mutex<HashSet<MeetingApp>>,
}

impl MeetingAckState {
    pub fn acknowledge(&self, app: MeetingApp) {
        if let Ok(mut set) = self.acked.lock() {
            set.insert(app);
        }
    }

    fn is_acked(&self, app: &MeetingApp) -> bool {
        self.acked
            .lock()
            .map(|s| s.contains(app))
            .unwrap_or(false)
    }

    fn clear(&self, app: &MeetingApp) {
        if let Ok(mut set) = self.acked.lock() {
            set.remove(app);
        }
    }
}

/// One on-screen window surfaced by the platform scanner. Carried
/// across the macOS / Windows code-path boundary.
pub(crate) struct VisibleWindow {
    pub pid: u32,
    pub title: String,
}

#[cfg(target_os = "macos")]
fn visible_windows() -> Vec<VisibleWindow> {
    window_scan_macos::visible_windows()
}
#[cfg(target_os = "windows")]
fn visible_windows() -> Vec<VisibleWindow> {
    window_scan_windows::visible_windows()
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn visible_windows() -> Vec<VisibleWindow> {
    Vec::new()
}

/// Process-name match for dedicated meeting apps. Normalized to
/// lowercase so OS differences don't matter.
fn match_meeting_process(name_lower: &str) -> Option<MeetingApp> {
    if name_lower == "zoom.us" || name_lower == "zoom.exe" || name_lower == "zoom" {
        return Some(MeetingApp::Zoom);
    }
    if name_lower.starts_with("microsoft teams")
        || name_lower == "teams.exe"
        || name_lower == "msteams.exe"
        || name_lower == "ms-teams.exe"
        || name_lower == "msteams"
    {
        return Some(MeetingApp::Teams);
    }
    None
}

pub(crate) fn is_browser_process(name_lower: &str) -> bool {
    const NEEDLES: &[&str] = &[
        "chrome", "chromium", "arc", "brave", "edge", "msedge", "safari", "firefox",
    ];
    let ignore_contains: &[&str] = &["archive", "discord"];
    if ignore_contains.iter().any(|s| name_lower.contains(s)) {
        return false;
    }
    NEEDLES.iter().any(|n| name_lower.contains(n))
}

/// Observation from a single scan tick. `title` is already normalized
/// (app suffix stripped, generic placeholders dropped) so the caller
/// can pass it straight to the frontend if it's `Some`.
#[derive(Debug, Clone)]
struct Observation {
    app: MeetingApp,
    title: Option<String>,
}

fn scan_signals(sys: &mut System) -> HashMap<MeetingApp, Observation> {
    sys.refresh_processes_specifics(ProcessRefreshKind::new());

    // app_pids: which PIDs belong to each meeting app we care about
    let mut app_pids: HashMap<MeetingApp, HashSet<u32>> = HashMap::new();
    let mut browser_pids: HashSet<u32> = HashSet::new();
    for (pid, proc) in sys.processes() {
        let name = proc.name().to_lowercase();
        if let Some(app) = match_meeting_process(&name) {
            app_pids.entry(app).or_default().insert(pid.as_u32());
        }
        if is_browser_process(&name) {
            browser_pids.insert(pid.as_u32());
        }
    }

    let mut found: HashMap<MeetingApp, Observation> = HashMap::new();

    // Scan windows once; used to attribute titles to Zoom / Teams and to
    // discover Meet (a browser-tab title).
    let windows = visible_windows();

    // Zoom / Teams: require a window that looks like an in-call window.
    // Merely having Zoom.us / Teams in the process table is not enough —
    // both run as persistent background daemons (dock icon / tray) even
    // when the user isn't in a call. Without this gate, opening Google
    // Meet while Zoom idles in the background fires a phantom
    // "Zoom is running" notification that overwrites the Meet toast in
    // the frontend (see 2026-04-20 session log).
    for (app, pids) in &app_pids {
        if !has_active_meeting_window(&windows, pids, *app) {
            tracing::trace!(?app, "app running but no in-call window — skipping");
            continue;
        }
        let best_title = best_title_for(&windows, pids, *app);
        found.insert(
            *app,
            Observation {
                app: *app,
                title: best_title,
            },
        );
    }

    // Meet: any visible window owned by a browser process whose title
    // looks like a Meet tab (see `title_looks_like_meet` for the rules).
    if !browser_pids.is_empty() {
        let meet_window = windows
            .iter()
            .filter(|w| browser_pids.contains(&w.pid))
            .find(|w| title_looks_like_meet(&w.title));
        if let Some(w) = meet_window {
            let meet_title = normalize_title(MeetingApp::Meet, &w.title);
            tracing::trace!(
                pid = w.pid,
                raw_title = %w.title,
                normalized = ?meet_title,
                "meet window detected"
            );
            found.insert(
                MeetingApp::Meet,
                Observation {
                    app: MeetingApp::Meet,
                    title: meet_title,
                },
            );
        } else {
            // Nothing matched. Trace-level so this doesn't spam the
            // default dev filter; re-enable with
            // `RUST_LOG=nugget_lib=trace` if Meet detection seems
            // off and you need to see what Chrome's reporting for the
            // window title (most common miss: Meet isn't the active
            // tab — macOS reflects only the foreground tab's title).
            for w in windows.iter().filter(|w| browser_pids.contains(&w.pid)) {
                tracing::trace!(
                    pid = w.pid,
                    title = %w.title,
                    "browser window (no meet match)"
                );
            }
        }
    }

    found
}

/// Title-based Meet detector. Chrome/Arc/Brave/Edge/Safari/Firefox all
/// show the active tab's title in the window title; we match the
/// common Meet formats:
///
/// - "<code> - Google Meet" (joined by link)
/// - "Google Meet" (landing page)
/// - "Meet - <event>" (joined from Google Calendar — this one doesn't
///   contain the literal string "google meet", which is why we need the
///   "meet - " prefix rule)
/// - "meet.google.com" (raw URL, occasionally surfaces in title)
/// - Bare room code ("abc-defg-hij") — the tab title on the ad-hoc
///   lobby page before the user clicks Join. Accepting it here lets us
///   notify earlier; `normalize_title` still rejects the room-code
///   string as a usable meeting title, so the downstream toast falls
///   back to the date-based session name.
///
/// Tradeoff: "meet - " could false-positive on a tab titled "Meet -
/// quarterly review" in some non-Meet app, but we only ever call this
/// when the window's owner is a browser process, which makes the
/// collision narrow enough to accept. Known gap: when the user has a
/// Meet tab but it's NOT the active tab in that window, none of these
/// strings appear in the window title — reliable fix needs a
/// per-browser URL sniff (AppleScript on macOS, UI Automation on
/// Windows, or a browser extension). Tracked in `docs/ROADMAP.md`.
fn title_looks_like_meet(title: &str) -> bool {
    let t = title.to_lowercase();
    // A web search *for* Google Meet titles the tab "<query> - Google
    // Search" (e.g. "google meet - Google Search - Google Chrome") — a
    // results page, not a call. Reject it so it can't masquerade as an
    // in-call Meet tab and fire a phantom banner. Real in-call tabs are
    // "meet.google.com/…", "Meet - <event>", or "<topic> - Google Meet".
    if t.contains("google search") {
        return false;
    }
    if t.contains("google meet") {
        return true;
    }
    if t.contains("meet.google.com") {
        return true;
    }
    // "Meet - <Event Name>" (Calendar join). The browser may append
    // " - Google Chrome" / " - Arc" etc; we don't care about the suffix
    // here, only the prefix.
    if t.starts_with("meet - ") || t.starts_with("meet – ") || t.starts_with("meet — ") {
        return true;
    }
    // Bare room code tabs. The browser may append " - <Browser>" as
    // a suffix; the head before " - " is what we test.
    let head = t.split(" - ").next().unwrap_or(&t).trim();
    if is_meet_room_code(head) {
        return true;
    }
    false
}

/// Gate emission for Zoom / Teams on the presence of an in-call or
/// pre-join window, not just a running process. Signal strings:
///
/// - **Zoom in call:** the window is titled `"Zoom Meeting"` (generic)
///   or `"<Topic> - Zoom Meeting"` (named). Both contain `"zoom meeting"`
///   in lowercase.
/// - **Zoom pre-join:** `"Joining Meeting"` (transient, ~5–30s while
///   the client handshakes) and `"Waiting for host"` (waiting room).
///   Accepting these fires the prompt a few seconds earlier; the
///   existing per-app dedup (`fired` map keys on `MeetingApp`) means
///   the transition pre-join → in-call doesn't produce a second
///   notification.
/// - Idle Zoom windows — `"Zoom"`, `"Zoom Workplace"`, or no window at
///   all — do NOT match.
/// - **Teams in call / pre-join:** the window title contains the
///   substring `"meeting"`, which covers the in-call window, the
///   pre-join audio-setup screen, and the join lobby. Teams's idle /
///   chat / calendar windows (`"Microsoft Teams"`, `"Chat | Microsoft
///   Teams"`, `"Calendar | Microsoft Teams"`) do not.
/// - **Meet:** handled separately via browser-PID window scan, so this
///   function returns `false` for `Meet`.
/// Per-window predicate: does this title indicate an *in-call* (or
/// joining) window for the app? Pulled out of `has_active_meeting_window`
/// so `best_title_for` can apply the same gate and ignore the app's
/// chrome/utility windows (Zoom's HUD toast, "Zoom Workplace") when
/// choosing the meeting title. `title_lower` must already be lowercased.
fn is_meeting_window(app: MeetingApp, title_lower: &str) -> bool {
    match app {
        MeetingApp::Zoom => {
            title_lower.contains("zoom meeting")
                || title_lower.contains("joining meeting")
                || title_lower.contains("waiting for host")
        }
        MeetingApp::Teams => title_lower.contains("meeting"),
        MeetingApp::Meet => false,
    }
}

fn has_active_meeting_window(
    windows: &[VisibleWindow],
    pids: &HashSet<u32>,
    app: MeetingApp,
) -> bool {
    windows
        .iter()
        .any(|w| pids.contains(&w.pid) && is_meeting_window(app, &w.title.to_lowercase()))
}

/// Pick the first non-generic normalized title from the windows owned
/// by one of the target app's PIDs. Apps like Zoom and Teams can have
/// multiple windows (settings, roster, main meeting) — we take the
/// first one that normalizes to a real title and leave the rest.
fn best_title_for(
    windows: &[VisibleWindow],
    pids: &HashSet<u32>,
    app: MeetingApp,
) -> Option<String> {
    for w in windows {
        if !pids.contains(&w.pid) {
            continue;
        }
        // Only take a title from an actual in-call window. Zoom keeps
        // chrome windows (the HUD toast, "Zoom Workplace") alive during a
        // call; they flap to the front in z-order and would otherwise
        // supply a bogus, changing title that re-fires a banner every
        // tick. Meet's title comes from the browser scan (its gate is
        // always false), so skip the gate for Meet to leave it unchanged.
        if !matches!(app, MeetingApp::Meet) && !is_meeting_window(app, &w.title.to_lowercase()) {
            continue;
        }
        if let Some(t) = normalize_title(app, &w.title) {
            return Some(t);
        }
    }
    None
}

/// Strip well-known app-name suffixes, collapse whitespace, and drop
/// generic placeholders (bare app names, Meet room codes). Returns the
/// normalized string, or None if what's left is empty or useless.
fn normalize_title(app: MeetingApp, raw: &str) -> Option<String> {
    let mut title = raw.trim().to_string();

    // Strip known trailing app-name tokens. We loop because a title
    // like "Meet - Standup - Google Chrome" has two suffixes to peel.
    const TRAILS: &[&str] = &[
        " - Zoom Meeting",
        " - Zoom",
        " | Microsoft Teams (work or school)",
        " | Microsoft Teams",
        " — Microsoft Teams",
        " - Microsoft Teams",
        // Anonymous / guest joins swap the "| Microsoft Teams" suffix for the
        // joined identity and tack on a "(Protected Meeting)" marker, e.g.
        // "<subject> (Protected Meeting) | anonymous". The loop peels both.
        " | anonymous",
        " (Protected Meeting)",
        " - Google Meet",
        " — Google Meet",
        " - Google Chrome",
        " — Google Chrome",
        " - Google Chrome Canary",
        " — Google Chrome Canary",
        " - Chromium",
        " — Chromium",
        " - Arc",
        " — Arc",
        " - Brave",
        " — Brave",
        " - Brave Browser",
        " — Brave Browser",
        " - Microsoft Edge",
        " — Microsoft Edge",
        " - Safari",
        " — Safari",
        " - Firefox",
        " — Firefox",
    ];
    loop {
        let mut stripped = false;
        for t in TRAILS {
            if title.to_lowercase().ends_with(&t.to_lowercase()) {
                title.truncate(title.len() - t.len());
                title = title.trim_end().to_string();
                stripped = true;
            }
        }
        if !stripped {
            break;
        }
    }

    let title = title.trim().to_string();
    if title.is_empty() {
        return None;
    }

    // Reject bare app-name placeholders like "Zoom Meeting" or "Google Meet".
    // "joining meeting" / "waiting for host" are Zoom *pre-join* status
    // strings, not real meeting titles — treating them as no-title keeps a
    // single call's join sequence (pre-join → named in-call) from looking
    // like two different meetings to the title-change re-detection.
    let t_lower = title.to_lowercase();
    const GENERICS: &[&str] = &[
        "zoom",
        "zoom meeting",
        "zoom - free account",
        "joining meeting",
        "waiting for host",
        "google meet",
        "meet",
        "microsoft teams",
        "teams",
        "new tab",
    ];
    if GENERICS.iter().any(|g| *g == t_lower) {
        return None;
    }

    // Zoom's non-meeting windows — the HUD toast and other `ZM_*` internal
    // class names, plus "Zoom Workplace" — aren't meeting titles. They flap
    // to the front in z-order during a call and would each look like a new
    // meeting, firing a fresh banner per tick. Scoped to Zoom so a real
    // meeting topic that happens to start "zm_" elsewhere is unaffected.
    if matches!(app, MeetingApp::Zoom) && (t_lower.starts_with("zm_") || t_lower == "zoom workplace")
    {
        return None;
    }

    // Meet room codes: lowercase-and-dash like `abc-defg-hij`.
    if matches!(app, MeetingApp::Meet) && is_meet_room_code(&t_lower) {
        return None;
    }

    // Cap length — UI + filename slug both benefit. Count chars not bytes
    // so multi-byte scripts aren't truncated mid-codepoint.
    let capped: String = title.chars().take(120).collect();
    Some(capped)
}

/// Google Meet room codes are strictly three lowercase-letter segments of
/// lengths 3-4-3 ("zyq-evak-cqv"). Enforcing the exact segment shape (not
/// just "three hyphenated lowercase words") matters because kebab-case
/// names are everywhere in browser tab titles — dogfood 2026-07-21: a
/// Vercel dashboard tab titled "jean-job-finder - Overview – Vercel"
/// (4-3-6, and exactly 15 chars) passed the old length-only check and
/// fired the "Google Meet is running" toast.
fn is_meet_room_code(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 3 {
        return false;
    }
    const SEG_LENS: [usize; 3] = [3, 4, 3];
    parts
        .iter()
        .zip(SEG_LENS)
        .all(|(p, want)| p.len() == want && p.chars().all(|c| c.is_ascii_lowercase()))
}

#[derive(Debug, Clone, Serialize)]
pub struct MeetingDetectedEvent {
    /// "zoom" | "teams" | "meet"
    pub app: MeetingApp,
    /// Human-readable name of the app for the toast copy.
    pub display_name: String,
    /// Normalized meeting title from the window / tab, if one could be
    /// extracted. `None` means we saw the app but no usable title —
    /// the frontend falls back to the default date-based session name.
    pub meeting_title: Option<String>,
    /// "cold_start" when observed at app launch, "live" when observed
    /// during the polling loop.
    pub source: &'static str,
}

/// The most recent meeting we surfaced, retained so a click on the
/// native banner can re-open the start-call prompt (mode picker). The OS
/// notification only hands the delegate an identifier, not the payload
/// the toast needs, so we stash the last-emitted event here. Last-write
/// wins — the highest-priority meeting from the most recent emit cycle.
static LAST_MEETING: Mutex<Option<MeetingDetectedEvent>> = Mutex::new(None);

/// Emitted exactly once per detected→ended cycle for a given meeting
/// app, after the app's window has been continuously absent from scans
/// for `END_THRESHOLD`. Frontend uses this to drive the auto-stop
/// banner; the recent-speech guard lives on the frontend side so it
/// can fold in transcript activity that this layer can't see.
#[derive(Debug, Clone, Serialize)]
pub struct MeetingEndedEvent {
    pub app: MeetingApp,
    pub display_name: String,
}

impl MeetingDetectedEvent {
    fn new(obs: &Observation, source: &'static str) -> Self {
        Self {
            app: obs.app,
            display_name: obs.app.display_name().to_string(),
            meeting_title: obs.title.clone(),
            source,
        }
    }
}

/// Fire `meeting:detected` events in the fixed `EMIT_ORDER` priority list, and
/// a native OS notification for each detection.
///
/// Native notifications fire for **both** `live` and `cold_start` sources: the
/// user wants the OS banner whenever a meeting is detected, regardless of
/// whether the meeting app was already open when Nugget launched. The per-app
/// `fired` dedup map in the detector loop already prevents re-notifying the same
/// meeting, so the old "1-3 back-to-back toasts" concern is bounded to the
/// distinct apps actually in a call at launch (in practice one). macOS still
/// suppresses banners while Nugget itself is frontmost, but at meeting-start the
/// user is in the meeting app, not Nugget, so the banner shows.
fn emit_in_priority_order(
    app: &AppHandle,
    observations: &HashMap<MeetingApp, Observation>,
    source: &'static str,
) {
    let ack = app.try_state::<MeetingAckState>();
    for app_kind in EMIT_ORDER {
        let Some(obs) = observations.get(app_kind) else {
            continue;
        };
        // The user already said "not now" / started a session for this
        // meeting — stay quiet until it ends (see `MeetingAckState`).
        if ack.as_ref().is_some_and(|a| a.is_acked(app_kind)) {
            tracing::debug!(app = ?obs.app, source, "meeting detected but acknowledged — suppressed");
            continue;
        }
        let event = MeetingDetectedEvent::new(obs, source);
        // Stash for the native-banner click handler (see
        // `request_start_from_notification`) before emitting.
        if let Ok(mut last) = LAST_MEETING.lock() {
            *last = Some(event.clone());
        }
        let _ = app.emit("meeting:detected", &event);
        fire_native_notification(app, obs);
        tracing::info!(
            app = ?obs.app,
            title = ?obs.title,
            source,
            notified = true,
            "meeting detected"
        );
    }
}

/// Ensure OS-level prerequisites are in place for meeting detection.
/// Today that's:
/// - macOS only: Screen Recording permission, which gates
///   `kCGWindowName` readability for other apps' windows since macOS
///   15. Without it, Chrome/Arc/etc. windows come back with empty
///   titles and Google Meet detection silently fails.
/// Called once at startup; user must relaunch after granting.
pub fn ensure_os_prerequisites() {
    #[cfg(target_os = "macos")]
    {
        let granted = window_scan_macos::preflight_screen_recording_permission();
        if !granted {
            tracing::warn!(
                "screen recording permission not yet granted — Google Meet \
                 detection will be inert until you grant access and relaunch"
            );
        }
    }
}

/// Request OS notification authorization through the modern delivery
/// path. On macOS this drives UNUserNotificationCenter's
/// `requestAuthorization` so the modern center (the one we actually
/// deliver through) is authorized — `tauri-plugin-notification`'s
/// request maps to the deprecated API and doesn't reliably authorize the
/// modern center. No-op on other platforms / unbundled dev builds.
pub fn request_notification_authorization(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    notification_macos::request_authorization(app);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// Deliver a one-off app notification through the reliable path (macOS
/// UNUserNotificationCenter). Returns `true` if it was dispatched there.
/// Used for the onboarding "Nugget is ready" registration ping so it
/// surfaces on modern macOS the same way meeting banners do. Returns
/// `false` when the modern path is unavailable (dev / non-macOS) so the
/// caller can fall back to `tauri-plugin-notification`.
pub fn deliver_app_notification(app: &AppHandle, title: &str, body: &str, identifier: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        notification_macos::deliver(
            app,
            title.to_string(),
            body.to_string(),
            identifier.to_string(),
        )
    }
    #[cfg(target_os = "windows")]
    {
        notification_windows::deliver(app, title, body, identifier)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (app, title, body, identifier);
        false
    }
}

/// Best-effort notification permission check for call sites that need it.
///
/// Note: the current Tauri desktop notification plugin reports `Granted`
/// unconditionally for permission APIs, and macOS dev notifications are
/// attributed to Terminal by the plugin. Treat `.show()` success as "request
/// accepted", not proof that a banner was displayed.
pub fn ensure_notification_permission(app: &AppHandle) {
    let notif = app.notification();
    match notif.permission_state() {
        Ok(PermissionState::Granted) => {}
        Ok(PermissionState::Denied) => {
            tracing::warn!(
                "notification permission denied by user — \
                 in-app toast still works; native notifications will no-op"
            );
        }
        Ok(_) => {
            // Unknown / prompt — request it.
            if let Err(e) = notif.request_permission() {
                tracing::warn!("request_permission failed: {e}");
            }
        }
        Err(e) => {
            tracing::warn!("permission_state query failed: {e}");
        }
    }
}

/// Fire a platform-native notification so the user sees the prompt
/// even when Nugget isn't the frontmost app.
///
/// On Windows we *also* raise the main window. tauri-plugin-notification
/// v2 has no cross-platform click callback, and on Windows the OS
/// frequently activates the app without reliably bringing the existing
/// webview window forward — raising here is the portable workaround so
/// the in-app toast actually surfaces.
///
/// On macOS we deliberately do NOT raise the window: macOS suppresses
/// banner notifications when the originating app is frontmost, so
/// stealing focus in the same call as `.show()` causes the OS to
/// silently drop the banner. Users can ⌘-tab or click the tray icon
/// after seeing the banner. DON'T add a focus call to the macOS path
/// without first verifying that real banners still appear on a fresh
/// detection (Zoom or Meet started after Nugget launch).
fn fire_native_notification(app: &AppHandle, obs: &Observation) {
    let title_line = format!("{} is running", obs.app.display_name());
    let body_line = match &obs.title {
        Some(t) => format!("\u{201C}{}\u{201D} — click to start recording.", t),
        None => "Click to start recording this call.".to_string(),
    };

    #[cfg(target_os = "macos")]
    {
        fire_native_notification_macos(app, &title_line, &body_line, obs.app);
    }
    #[cfg(not(target_os = "macos"))]
    {
        // Route through deliver_app_notification so the Windows toast carries
        // a click handler (identifier "nugget.meeting.<app>" → the meeting
        // start path, mirroring macOS). On platforms without a native path it
        // returns false and we fall back to the plain plugin banner so the
        // notification still displays.
        let identifier = format!("nugget.meeting.{}", obs.app.slug());
        if !deliver_app_notification(app, &title_line, &body_line, &identifier) {
            match app
                .notification()
                .builder()
                .title(&title_line)
                .body(&body_line)
                .show()
            {
                Ok(()) => {
                    tracing::debug!(title = %title_line, "native notification request accepted")
                }
                Err(e) => tracing::warn!("meeting native notification failed: {e}"),
            }
        }
    }

    #[cfg(target_os = "windows")]
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// macOS delivery prefers the modern UNUserNotificationCenter (reliable,
/// ephemeral, non-blocking — see `notification_macos`). When there's no
/// app bundle (`pnpm dev`), UN center is unusable, so we fall back to
/// the legacy `mac-notification-sys` path attributed to Terminal. A
/// stable per-app identifier dedups at the OS level: a second banner for
/// the same app replaces the pending one rather than stacking.
#[cfg(target_os = "macos")]
fn fire_native_notification_macos(
    app: &AppHandle,
    title_line: &str,
    body_line: &str,
    which: MeetingApp,
) {
    let identifier = format!("nugget.meeting.{}", which.slug());
    if notification_macos::deliver(
        app,
        title_line.to_string(),
        body_line.to_string(),
        identifier,
    ) {
        tracing::debug!(title = %title_line, "meeting notification dispatched via UNUserNotificationCenter");
        return;
    }

    // Dev / unsigned fallback: legacy NSUserNotification via
    // mac-notification-sys, attributed to Terminal in dev.
    let bundle_id = "com.apple.Terminal".to_string();
    let _ = mac_notification_sys::set_application(&bundle_id);
    let mut notification = mac_notification_sys::Notification::new();
    notification.title(title_line).message(body_line);
    match notification.send() {
        Ok(_) => tracing::debug!(
            title = %title_line,
            "meeting notification delivered via legacy mac-notification-sys (dev fallback)"
        ),
        Err(e) => tracing::warn!(
            title = %title_line,
            error = %e,
            "meeting native notification failed at macOS delivery"
        ),
    }
}

/// Surface the start-call prompt in response to a click on a native
/// meeting banner. Brings the main window forward and emits
/// `meeting:start_requested` for the most recent meeting. The frontend
/// opens the mode-picker modal *directly* on this event (vs the gentler
/// bottom-left toast it shows for passive `meeting:detected`), because a
/// banner click is an explicit "start now". That intent also clears any
/// prior "Not now" ack for the app. If no meeting is on record yet, it
/// just focuses the window.
///
/// A distinct event (not `meeting:detected`) keeps the passive-detection
/// UX a soft toast and avoids the live-session auto-stop listener.
///
/// Called from the native notification click handlers — the macOS
/// `UNUserNotificationCenter` delegate (`notification_macos::did_receive`)
/// and the Windows toast `on_activated` (`notification_windows::deliver`).
/// The body is platform-agnostic, so it's shared by both.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn request_start_from_notification(app: &AppHandle, identifier: &str) {
    // Calendar reminders route to the calendar start path — LAST_MEETING holds
    // detected meetings only and is empty for a calendar reminder, so the old
    // code here just focused the window and started nothing (the reported bug).
    if identifier.starts_with("nugget.calendar.") {
        crate::calendar::request_start_from_calendar_notification(app);
        return;
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
    let last = LAST_MEETING.lock().ok().and_then(|g| g.clone());
    match last {
        Some(event) => {
            if let Some(ack) = app.try_state::<MeetingAckState>() {
                ack.clear(&event.app);
            }
            let _ = app.emit("meeting:start_requested", &event);
            tracing::info!(app = ?event.app, "start-call prompt surfaced from native banner click");
        }
        None => {
            tracing::debug!("native banner clicked with no meeting on record — focused window only");
        }
    }
}

/// Dev-facing fake emission so users can verify the notification +
/// toast pipeline end-to-end without having to actually open Zoom.
/// Exposed via the `debug_fire_meeting_detection` tauri command; the
/// Settings UI has a "Send test notification" button that invokes it.
pub fn fire_test_event(app: &AppHandle, which: MeetingApp) {
    let obs = Observation {
        app: which,
        title: Some("Test meeting (triggered from Settings)".to_string()),
    };
    let mut map: HashMap<MeetingApp, Observation> = HashMap::new();
    map.insert(which, obs);
    emit_in_priority_order(app, &map, "live");
}

const POLL_INTERVAL: Duration = Duration::from_secs(1);
// Near-immediate live detection. With a 1s poll and a 1s stability
// window, a join must be present across two consecutive scans before we
// fire — enough to reject a single-scan title flicker, but lands "joined
// a call" detection in ~1-2s (was ~4-6s). The `has_active_meeting_window`
// gate is already a strong signal, so we don't need a longer confirm.
// ABSENCE_RESET / END_THRESHOLD below stay at 60s (they govern auto-stop,
// where a wrong trigger truncates a live call — do not shorten).
const STABILITY_WINDOW: Duration = Duration::from_secs(1);
/// How long an app must be continuously absent from scans before we
/// reset its per-app dedup state and allow another notification. A
/// single missing tick isn't enough: on Windows the Zoom/Teams in-call
/// window can briefly fail the `has_active_meeting_window` gate during
/// call setup (title flicker, transient focus changes), and resetting
/// on every flap produces duplicate notifications ~15s apart.
const ABSENCE_RESET: Duration = Duration::from_secs(60);
/// How long an app's window must be continuously absent before we
/// emit `meeting:ended` for it. Reuses the same 60s value as
/// `ABSENCE_RESET` deliberately: the two thresholds need to stay in
/// lock-step so the dedup-state reset and the end-event fire on the
/// same tick. Tightening this would risk false-positive auto-stops
/// when the user briefly minimizes the meeting window.
const END_THRESHOLD: Duration = ABSENCE_RESET;
const ALL_APPS: &[MeetingApp] = &[MeetingApp::Zoom, MeetingApp::Teams, MeetingApp::Meet];

/// True when an already-notified app is now showing a *different* real
/// meeting title than the one we last notified — i.e. the user ended one
/// meeting and started another in the same app inside the 60s dedup
/// window, which the per-app `fired` map alone would swallow.
///
/// Both titles must be present and differ. `None` on either side
/// (unnamed meetings, Meet room codes, Zoom pre-join placeholders) is
/// deliberately treated as "same meeting" so that a single call's join
/// sequence or a transient title blip never double-notifies. The
/// consequence — accepted — is that two back-to-back *unnamed* or
/// *identically-named* meetings won't re-fire.
fn is_new_titled_meeting(current: Option<&str>, last_fired: Option<&str>) -> bool {
    matches!((current, last_fired), (Some(c), Some(l)) if c != l)
}

/// Wait (bounded) for the macOS notification center's startup probe to
/// settle, so the first cold-start banner takes the modern path with the
/// "Start call" action button rather than the legacy button-less
/// fallback. No-op off macOS. Times out after ~3s so a wedged main
/// thread can never block detection.
#[cfg(target_os = "macos")]
async fn await_notification_center_ready() {
    for _ in 0..60 {
        if notification_macos::authorization_settled() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}
#[cfg(not(target_os = "macos"))]
async fn await_notification_center_ready() {}

/// Long-running detector loop. Emits cold-start immediately for any
/// app already present (covers "opened Nugget mid-call"), then polls
/// every `POLL_INTERVAL`; live detections fire once a signal has been
/// observed continuously for `STABILITY_WINDOW` (~1-2s end to end).
/// Cold-start seeds the shared `fired` map so the poll loop doesn't
/// re-fire the same app after the stability gate elapses. Apps the user
/// has acknowledged (see `MeetingAckState`) are suppressed at emit time.
pub async fn run_meeting_detector(app: Arc<AppHandle>) {
    let mut sys =
        System::new_with_specifics(RefreshKind::new().with_processes(ProcessRefreshKind::new()));
    // Per-app title currently being confirmed for (re)notification, and
    // since when — the stability anchor. Title-aware so a title *change*
    // restarts the confirm window.
    let mut confirming: HashMap<MeetingApp, (Option<String>, Instant)> = HashMap::new();
    let mut fired: HashMap<MeetingApp, Instant> = HashMap::new();
    // Title we last notified per app, so a different real title in the
    // same app re-fires (a new meeting) — see `is_new_titled_meeting`.
    let mut last_fired_title: HashMap<MeetingApp, Option<String>> = HashMap::new();
    let mut missing_since: HashMap<MeetingApp, Instant> = HashMap::new();
    // Apps for which we've already fired `meeting:ended` this cycle.
    // Cleared when the app reappears, so a Zoom→ended→Zoom-rejoin path
    // re-arms cleanly.
    let mut ended: HashMap<MeetingApp, Instant> = HashMap::new();

    let initial = scan_signals(&mut sys);
    if !initial.is_empty() {
        // The detector can scan before the notification center has
        // registered the "Start call" action category (it's set on the
        // main thread by request_notification_authorization, which only
        // runs once the event loop starts). Without this wait, the first
        // cold-start banner can beat registration and fall back to the
        // legacy button-less path. Bounded so a wedged setup never blocks.
        await_notification_center_ready().await;
        // Don't prompt to start a recording if one is already live.
        if crate::commands::has_active_session((*app).clone()).await {
            tracing::debug!("meeting detected at startup but a session is already active — suppressing prompt");
        } else {
            emit_in_priority_order(&app, &initial, "cold_start");
        }
        let now = Instant::now();
        for (app_kind, obs) in &initial {
            fired.insert(*app_kind, now);
            last_fired_title.insert(*app_kind, obs.title.clone());
        }
    }

    loop {
        tokio::time::sleep(POLL_INTERVAL).await;

        let current: HashMap<MeetingApp, Observation> = scan_signals(&mut sys);
        let now = Instant::now();

        for app_kind in ALL_APPS {
            if current.contains_key(app_kind) {
                missing_since.remove(app_kind);
                ended.remove(app_kind);
            } else {
                missing_since.entry(*app_kind).or_insert(now);
            }
        }

        // Emit `meeting:ended` once per app that was previously detected
        // and has now been continuously absent for END_THRESHOLD. Must
        // run BEFORE the dedup reset below, since `fired` is the signal
        // that this app was ever a real meeting (not just background
        // noise) and we need to clear it on the same tick.
        for app_kind in ALL_APPS {
            if ended.contains_key(app_kind) {
                continue;
            }
            if !fired.contains_key(app_kind) {
                continue;
            }
            let absent_for = missing_since
                .get(app_kind)
                .map(|t| now.duration_since(*t))
                .unwrap_or_default();
            if absent_for >= END_THRESHOLD {
                let event = MeetingEndedEvent {
                    app: *app_kind,
                    display_name: app_kind.display_name().to_string(),
                };
                let _ = app.emit("meeting:ended", &event);
                tracing::info!(app = ?app_kind, "meeting ended");
                // The call is over — re-arm notifications so the next
                // meeting (or a rejoin) prompts again even if the user
                // dismissed this one.
                if let Some(ack) = app.try_state::<MeetingAckState>() {
                    ack.clear(app_kind);
                }
                ended.insert(*app_kind, now);
            }
        }

        let reset = |app_kind: &MeetingApp| -> bool {
            missing_since
                .get(app_kind)
                .is_some_and(|t| now.duration_since(*t) >= ABSENCE_RESET)
        };
        confirming.retain(|a, _| !reset(a));
        fired.retain(|a, _| !reset(a));
        last_fired_title.retain(|a, _| !reset(a));

        let mut newly_fired: HashMap<MeetingApp, Observation> = HashMap::new();
        for (app_kind, obs) in &current {
            let last = last_fired_title.get(app_kind).and_then(|t| t.as_deref());
            // Meet's "title" is the browser's foreground-tab title, which
            // changes as the user switches tabs — it is NOT a stable meeting
            // identity. Re-notifying Meet on a title change would fire a
            // banner per tab switch, so Meet fires once per session and only
            // re-arms after `meeting:ended` (window absent for END_THRESHOLD,
            // which clears `fired` below). The re-notify-on-name-change
            // behavior is meaningful only for Zoom/Teams, whose in-call
            // window title names the real meeting.
            let new_meeting = !matches!(app_kind, MeetingApp::Meet)
                && is_new_titled_meeting(obs.title.as_deref(), last);

            // Already notified this exact meeting (same or no title) —
            // stay quiet. Only a different *named* meeting breaks through.
            if fired.contains_key(app_kind) && !new_meeting {
                confirming.remove(app_kind);
                continue;
            }

            // First sighting, or a new differently-named meeting in the
            // same app. Require the title to be stable across the window
            // (copy the comparison out so we don't hold a borrow across
            // the insert below).
            let candidate = confirming
                .get(app_kind)
                .map(|(t, since)| (t.as_deref() == obs.title.as_deref(), now.duration_since(*since)));
            let stable = match candidate {
                Some((true, elapsed)) => elapsed >= STABILITY_WINDOW,
                _ => {
                    confirming.insert(*app_kind, (obs.title.clone(), now));
                    false
                }
            };
            if stable {
                newly_fired.insert(*app_kind, obs.clone());
                fired.insert(*app_kind, now);
                last_fired_title.insert(*app_kind, obs.title.clone());
                confirming.remove(app_kind);
                // A re-detected (newly-titled) meeting must re-arm the
                // prompt even if the user dismissed the previous one.
                if new_meeting {
                    if let Some(ack) = app.try_state::<MeetingAckState>() {
                        ack.clear(app_kind);
                    }
                }
            }
        }
        if !newly_fired.is_empty() {
            // Don't prompt to start a recording if one is already live.
            if crate::commands::has_active_session((*app).clone()).await {
                tracing::debug!("meeting detected but a session is already active — suppressing prompt");
            } else {
                emit_in_priority_order(&app, &newly_fired, "live");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_titled_meeting_only_when_both_present_and_differ() {
        // Two different named meetings → re-fire.
        assert!(is_new_titled_meeting(Some("Planning"), Some("Standup")));
        // Same name (recurring) → no re-fire.
        assert!(!is_new_titled_meeting(Some("Standup"), Some("Standup")));
        // Unnamed on either side → treated as same meeting (no re-fire):
        // covers the join sequence (None → named) and named → unnamed.
        assert!(!is_new_titled_meeting(None, Some("Standup")));
        assert!(!is_new_titled_meeting(Some("Standup"), None));
        assert!(!is_new_titled_meeting(None, None));
    }

    #[test]
    fn normalize_rejects_zoom_prejoin_placeholders() {
        // Pre-join status strings are not real titles — they must
        // normalize away so join → in-call doesn't read as a new meeting.
        assert_eq!(normalize_title(MeetingApp::Zoom, "Joining Meeting"), None);
        assert_eq!(normalize_title(MeetingApp::Zoom, "Waiting for host"), None);
    }

    #[test]
    fn normalize_strips_browser_suffix() {
        assert_eq!(
            normalize_title(
                MeetingApp::Meet,
                "Q2 Planning - Google Meet - Google Chrome"
            )
            .as_deref(),
            Some("Q2 Planning")
        );
    }

    #[test]
    fn normalize_strips_zoom_suffix() {
        assert_eq!(
            normalize_title(MeetingApp::Zoom, "Team Standup - Zoom Meeting").as_deref(),
            Some("Team Standup")
        );
    }

    #[test]
    fn normalize_strips_teams_pipe() {
        assert_eq!(
            normalize_title(MeetingApp::Teams, "Sprint Review | Microsoft Teams").as_deref(),
            Some("Sprint Review")
        );
    }

    #[test]
    fn normalize_strips_teams_anonymous_join() {
        // Anonymous / guest joins title the window
        // "<subject> (Protected Meeting) | anonymous" instead of the usual
        // "<subject> | Microsoft Teams" — both decorations must peel.
        assert_eq!(
            normalize_title(
                MeetingApp::Teams,
                "Dell & Ontollo Intro call (Protected Meeting) | anonymous"
            )
            .as_deref(),
            Some("Dell & Ontollo Intro call")
        );
    }

    #[test]
    fn normalize_rejects_bare_zoom() {
        assert_eq!(normalize_title(MeetingApp::Zoom, "Zoom Meeting"), None);
    }

    #[test]
    fn normalize_rejects_meet_room_code() {
        assert_eq!(
            normalize_title(MeetingApp::Meet, "abc-defg-hij - Google Meet"),
            None
        );
    }

    #[test]
    fn normalize_accepts_unicode_titles() {
        assert_eq!(
            normalize_title(MeetingApp::Meet, "面談 — Google Meet").as_deref(),
            Some("面談")
        );
    }

    #[test]
    fn meet_matches_google_meet_suffix() {
        assert!(title_looks_like_meet(
            "Q2 Planning - Google Meet - Google Chrome"
        ));
    }

    #[test]
    fn meet_matches_calendar_prefix() {
        // Calendar-joined Meet calls title the tab "Meet - <Event>".
        assert!(title_looks_like_meet("Meet - Team Standup - Google Chrome"));
        assert!(title_looks_like_meet("Meet – Team Standup - Google Chrome"));
    }

    #[test]
    fn meet_matches_raw_url() {
        assert!(title_looks_like_meet("meet.google.com - Arc"));
    }

    #[test]
    fn meet_ignores_unrelated_meeting_titles() {
        // Word "meeting" isn't a match; the prefix rule requires
        // "meet - " specifically.
        assert!(!title_looks_like_meet("Sprint planning meeting - Notion"));
        assert!(!title_looks_like_meet("meetup - Safari"));
    }

    #[test]
    fn meet_rejects_search_results_page() {
        // Searching the web for "google meet" titles the tab "<query> -
        // Google Search" — a results page, not a call. Must not match,
        // even with the browser-name suffix the window scan sees.
        assert!(!title_looks_like_meet("google meet - Google Search"));
        assert!(!title_looks_like_meet(
            "google meet - Google Search - Google Chrome"
        ));
        // A genuine in-call tab still matches.
        assert!(title_looks_like_meet(
            "Q2 Planning - Google Meet - Google Chrome"
        ));
    }

    fn window(pid: u32, title: &str) -> VisibleWindow {
        VisibleWindow {
            pid,
            title: title.to_string(),
        }
    }

    #[test]
    fn zoom_gate_requires_meeting_window() {
        let pids: HashSet<u32> = [100].into_iter().collect();
        // Idle Zoom — dock daemon, no windows at all.
        assert!(!has_active_meeting_window(&[], &pids, MeetingApp::Zoom));
        // Home window open but not in a call.
        assert!(!has_active_meeting_window(
            &[window(100, "Zoom Workplace")],
            &pids,
            MeetingApp::Zoom,
        ));
        // Generic in-call window.
        assert!(has_active_meeting_window(
            &[window(100, "Zoom Meeting")],
            &pids,
            MeetingApp::Zoom,
        ));
        // Named meeting.
        assert!(has_active_meeting_window(
            &[window(100, "Team Standup - Zoom Meeting")],
            &pids,
            MeetingApp::Zoom,
        ));
    }

    #[test]
    fn normalize_rejects_zoom_chrome_windows() {
        // Zoom's internal HUD / utility windows and the "Zoom Workplace"
        // home window flap to the front during a call; they are not
        // meeting titles and must not look like new meetings.
        assert_eq!(normalize_title(MeetingApp::Zoom, "ZM_HUD_TOAST_WINDOW"), None);
        assert_eq!(normalize_title(MeetingApp::Zoom, "Zoom Workplace"), None);
    }

    #[test]
    fn best_title_for_ignores_zoom_chrome() {
        let pids: HashSet<u32> = [100].into_iter().collect();
        // A chrome window in front of the real in-call window must not win
        // the title — otherwise the title flaps and re-fires a banner per
        // tick. Order matters: chrome first, meeting window second.
        assert_eq!(
            best_title_for(
                &[
                    window(100, "ZM_HUD_TOAST_WINDOW"),
                    window(100, "Team Standup - Zoom Meeting"),
                ],
                &pids,
                MeetingApp::Zoom,
            )
            .as_deref(),
            Some("Team Standup"),
        );
        assert_eq!(
            best_title_for(
                &[
                    window(100, "Zoom Workplace"),
                    window(100, "Team Standup - Zoom Meeting"),
                ],
                &pids,
                MeetingApp::Zoom,
            )
            .as_deref(),
            Some("Team Standup"),
        );
    }

    #[test]
    fn teams_gate_requires_meeting_window() {
        let pids: HashSet<u32> = [200].into_iter().collect();
        assert!(!has_active_meeting_window(
            &[window(200, "Microsoft Teams")],
            &pids,
            MeetingApp::Teams,
        ));
        assert!(!has_active_meeting_window(
            &[window(200, "Chat | Microsoft Teams")],
            &pids,
            MeetingApp::Teams,
        ));
        assert!(has_active_meeting_window(
            &[window(200, "Meeting with Jean | Microsoft Teams")],
            &pids,
            MeetingApp::Teams,
        ));
    }

    #[test]
    fn zoom_gate_catches_pre_join() {
        let pids: HashSet<u32> = [100].into_iter().collect();
        assert!(has_active_meeting_window(
            &[window(100, "Joining Meeting")],
            &pids,
            MeetingApp::Zoom,
        ));
        assert!(has_active_meeting_window(
            &[window(100, "Waiting for host")],
            &pids,
            MeetingApp::Zoom,
        ));
        // Idle home window must still not match.
        assert!(!has_active_meeting_window(
            &[window(100, "Zoom Workplace")],
            &pids,
            MeetingApp::Zoom,
        ));
    }

    #[test]
    fn meet_matches_bare_room_code_lobby() {
        assert!(title_looks_like_meet("abc-defg-hij"));
        assert!(title_looks_like_meet("abc-defg-hij - Google Chrome"));
        assert!(title_looks_like_meet("abc-defg-hij - Arc"));
        // Wrong shape — 2 parts, not 3.
        assert!(!title_looks_like_meet("quarterly-review"));
        // Wrong shape — 4 parts.
        assert!(!title_looks_like_meet("abc-def-ghi-jkl"));
        // Kebab-case project names are 3 hyphenated lowercase words too —
        // dogfood 2026-07-21: a Vercel dashboard tab titled
        // "jean-job-finder - Overview – Vercel" fired the Meet toast.
        // Real room codes are strictly 3-4-3 letters.
        assert!(!title_looks_like_meet("jean-job-finder"));
        assert!(!title_looks_like_meet("jean-job-finder - Overview – Vercel"));
        assert!(!title_looks_like_meet("my-cool-app - GitHub"));
        // Digits never appear in room codes.
        assert!(!title_looks_like_meet("abc-def2-hij"));
    }

    #[test]
    fn gate_ignores_other_processes_windows() {
        let pids: HashSet<u32> = [100].into_iter().collect();
        // Another process owns a "Zoom Meeting" window (shouldn't
        // happen in practice but belt-and-suspenders).
        assert!(!has_active_meeting_window(
            &[window(999, "Zoom Meeting")],
            &pids,
            MeetingApp::Zoom,
        ));
    }
}
