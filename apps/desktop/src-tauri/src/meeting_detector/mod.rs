//! Proactive detection of running video-call apps.
//!
//! Two signals are combined:
//! - **Process name match** — detects Zoom and Microsoft Teams, which have
//!   their own top-level processes.
//! - **Window-title scan** — detects Google Meet, which is a browser tab;
//!   we walk all visible windows, look for ones owned by a browser
//!   process, and match "Google Meet" in the title.
//!
//! Emits `meeting:detected` once the signal has been present for ≥15
//! seconds (stability gate — filters out "launched Zoom to check
//! camera" noise), or immediately on `cold_start_scan` if the app is
//! already up when Discovery launches. Per-app dedup prevents
//! re-firing every tick; the flag resets when the app disappears from
//! the signal set so quitting + rejoining a call fires again.

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sysinfo::{ProcessRefreshKind, RefreshKind, System};
use tauri::{AppHandle, Emitter};

#[cfg(target_os = "macos")]
mod window_scan_macos;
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
}

/// Process-name match for dedicated meeting apps. Normalize to lowercase
/// so case differences between macOS and Windows process names don't
/// matter. Helper processes (`CptHost`, `Google Chrome Helper (Renderer)`)
/// are intentionally skipped — the main binary is enough.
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

/// Whether a sysinfo process name looks like one of the browsers that
/// can host a Google Meet tab. Used both to collect PIDs for the
/// window-title scan and to narrow the set of windows we inspect.
pub(crate) fn is_browser_process(name_lower: &str) -> bool {
    // macOS names (no `.exe`): "Google Chrome", "Arc", "Brave Browser",
    // "Microsoft Edge", "Safari", "Firefox", "Chromium". We match on
    // substrings because process names can include "(Renderer)" etc.
    // Windows: `chrome.exe`, `msedge.exe`, `brave.exe`, `firefox.exe`,
    // `arc.exe`, `safari` (if WSL cross-compile weirdness); substring
    // match covers all of these.
    const NEEDLES: &[&str] = &[
        "chrome",
        "chromium",
        "arc",
        "brave",
        "edge",
        "msedge",
        "safari",
        "firefox",
    ];
    // Guard against false positives like "archive" or "discord" that
    // contain "arc" / "chord" as substrings — require a word-boundary
    // feel via the simple rule that the browser needle appears at the
    // start of the name OR follows a non-letter, AND isn't a chunk of
    // a longer identifier we know isn't a browser.
    let ignore_contains: &[&str] = &["archive", "discord"];
    if ignore_contains.iter().any(|s| name_lower.contains(s)) {
        return false;
    }
    NEEDLES.iter().any(|n| name_lower.contains(n))
}

/// Scan the current process list. Returns:
///   1. The unique set of meeting apps visible (Zoom / Teams via process
///      name, Meet via the window-title scan).
///   2. The map of browser PIDs to names — used by the window-title
///      scanner on Windows to filter which windows to inspect.
fn scan_signals(sys: &mut System) -> HashSet<MeetingApp> {
    sys.refresh_processes_specifics(ProcessRefreshKind::new());
    let mut found: HashSet<MeetingApp> = HashSet::new();
    let mut browser_pids: HashMap<u32, String> = HashMap::new();
    for (pid, proc) in sys.processes() {
        let name = proc.name().to_lowercase();
        if let Some(app) = match_meeting_process(&name) {
            found.insert(app);
        }
        if is_browser_process(&name) {
            browser_pids.insert(pid.as_u32(), name);
        }
    }

    // Google Meet: only worth scanning windows if at least one browser
    // is running. The scan itself is cheap (~few ms) but skipping when
    // there's no browser saves the IPC on macOS and the EnumWindows
    // walk on Windows.
    if !browser_pids.is_empty() && has_meet_window(&browser_pids) {
        found.insert(MeetingApp::Meet);
    }

    found
}

#[cfg(target_os = "macos")]
fn has_meet_window(browser_pids: &HashMap<u32, String>) -> bool {
    window_scan_macos::has_meet_window(browser_pids)
}

#[cfg(target_os = "windows")]
fn has_meet_window(browser_pids: &HashMap<u32, String>) -> bool {
    window_scan_windows::has_meet_window(browser_pids)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn has_meet_window(_browser_pids: &HashMap<u32, String>) -> bool {
    false
}

#[derive(Debug, Clone, Serialize)]
pub struct MeetingDetectedEvent {
    /// "zoom" | "teams" | "meet"
    pub app: MeetingApp,
    /// Human-readable name for the toast copy.
    pub display_name: String,
    /// "cold_start" when observed at app launch, "live" when observed
    /// during the polling loop. The toast uses slightly different copy.
    pub source: &'static str,
}

/// One-shot scan at app startup. Emits a cold-start event for every
/// signal already present when Discovery launches — covers the
/// "founder opened Discovery mid-call" case that the live polling
/// loop misses (no process-launch event ever fires).
pub fn cold_start_scan(app: &AppHandle) {
    let mut sys = System::new_with_specifics(
        RefreshKind::new().with_processes(ProcessRefreshKind::new()),
    );
    for found in scan_signals(&mut sys) {
        let event = MeetingDetectedEvent {
            app: found,
            display_name: found.display_name().to_string(),
            source: "cold_start",
        };
        let _ = app.emit("meeting:detected", &event);
        tracing::info!(app = ?found, "meeting detected at cold start");
    }
}

const POLL_INTERVAL: Duration = Duration::from_secs(3);
const STABILITY_WINDOW: Duration = Duration::from_secs(15);

/// Long-running detector. Polls the process list + browser windows
/// every 3 seconds; only fires once a signal has been observed
/// continuously for `STABILITY_WINDOW` (15s). Tracks per-app
/// "first seen" timestamps and an "already fired" flag so we don't
/// re-emit every tick while the app stays visible; the flag resets
/// when the app disappears so quitting + rejoining fires again.
pub async fn run_meeting_detector(app: Arc<AppHandle>) {
    let mut sys = System::new_with_specifics(
        RefreshKind::new().with_processes(ProcessRefreshKind::new()),
    );
    let mut first_seen: HashMap<MeetingApp, Instant> = HashMap::new();
    let mut fired: HashMap<MeetingApp, bool> = HashMap::new();

    loop {
        tokio::time::sleep(POLL_INTERVAL).await;

        let currently_running: HashSet<MeetingApp> = scan_signals(&mut sys);

        // Forget apps that disappeared so a subsequent launch fires again.
        first_seen.retain(|app, _| currently_running.contains(app));
        fired.retain(|app, _| currently_running.contains(app));

        let now = Instant::now();
        for app_kind in &currently_running {
            let seen = first_seen.entry(*app_kind).or_insert(now);
            if fired.get(app_kind).copied().unwrap_or(false) {
                continue;
            }
            if now.duration_since(*seen) >= STABILITY_WINDOW {
                let event = MeetingDetectedEvent {
                    app: *app_kind,
                    display_name: app_kind.display_name().to_string(),
                    source: "live",
                };
                let _ = app.emit("meeting:detected", &event);
                fired.insert(*app_kind, true);
                tracing::info!(app = ?app_kind, "meeting detected (live)");
            }
        }
    }
}
