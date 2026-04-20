//! Proactive detection of running video-call apps.
//!
//! Polls the process list every 3 seconds; when a known meeting app
//! (Zoom, Microsoft Teams) has been observed continuously for 15
//! seconds OR was already running at app launch (cold-start path),
//! we emit a `meeting:detected` event to the frontend and surface the
//! "Zoom is running — want to record this call?" toast. The 15-second
//! stability gate filters out "launched Zoom to check camera, closed
//! it 5s later" noise.
//!
//! Per-app cooldown (15 min) prevents re-nagging within the same
//! meeting if the user dismissed the prompt — that's client-side
//! (localStorage) to survive app restarts; the backend only fires
//! the event and leaves UX to the frontend.
//!
//! Google Meet is NOT detected here — it's purely browser-based and
//! the "browser is using the mic" signal overlaps with voice-typing
//! apps (Otter web, Google Docs voice, etc.). Reliable Meet detection
//! requires a tiny browser extension; tracked as Phase 1.5 in
//! `docs/ROADMAP.md`.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sysinfo::{ProcessRefreshKind, RefreshKind, System};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingApp {
    Zoom,
    Teams,
}

impl MeetingApp {
    pub fn display_name(self) -> &'static str {
        match self {
            MeetingApp::Zoom => "Zoom",
            MeetingApp::Teams => "Microsoft Teams",
        }
    }
}

/// Process names keyed off sysinfo's `Process::name()`, which returns
/// the executable's basename on both OSes (case-sensitive on macOS,
/// case-insensitive on Windows in practice but we normalize anyway).
fn match_process(name_lower: &str) -> Option<MeetingApp> {
    // Zoom: `zoom.us` on macOS (bundle us.zoom.xos), `zoom.exe` on Windows.
    // Helper processes like `CptHost` can run without a call, so we
    // gate on the main binary.
    if name_lower == "zoom.us" || name_lower == "zoom.exe" || name_lower == "zoom" {
        return Some(MeetingApp::Zoom);
    }
    // Teams classic: `Microsoft Teams` / `Teams.exe`.
    // Teams new: `MSTeams.exe` / `ms-teams.exe` / `MSTeams`.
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

/// Scan the current process list. Returns the unique set of meeting
/// apps visible right now.
fn scan_running_apps(sys: &mut System) -> Vec<MeetingApp> {
    sys.refresh_processes_specifics(ProcessRefreshKind::new());
    let mut found: std::collections::HashSet<MeetingApp> =
        std::collections::HashSet::new();
    for (_, proc) in sys.processes() {
        let name = proc.name().to_lowercase();
        if let Some(app) = match_process(&name) {
            found.insert(app);
        }
    }
    let mut out: Vec<MeetingApp> = found.into_iter().collect();
    out.sort_by_key(|a| *a as u32);
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct MeetingDetectedEvent {
    /// "zoom" | "teams"
    pub app: MeetingApp,
    /// Human-readable name for the toast copy.
    pub display_name: String,
    /// "cold_start" when observed at app launch, "live" when observed
    /// during the polling loop. The toast uses slightly different copy.
    pub source: &'static str,
}

/// One-shot scan at app startup. Emits a cold-start event for every
/// meeting app already running when Discovery launches — covers the
/// "founder opened Discovery mid-call" case that the live polling
/// loop misses (no process-launch event ever fires).
pub fn cold_start_scan(app: &AppHandle) {
    let mut sys = System::new_with_specifics(
        RefreshKind::new().with_processes(ProcessRefreshKind::new()),
    );
    for found in scan_running_apps(&mut sys) {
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

/// Long-running detector. Polls the process list every 3 seconds and
/// only fires once a meeting app has been observed continuously for
/// `STABILITY_WINDOW` (15s). Tracks per-app "first seen" timestamps
/// and an "already fired" flag so we don't re-emit every tick while
/// the app stays open; the flag resets when the app disappears from
/// the process list so quitting + rejoining a meeting fires again.
pub async fn run_meeting_detector(app: Arc<AppHandle>) {
    let mut sys = System::new_with_specifics(
        RefreshKind::new().with_processes(ProcessRefreshKind::new()),
    );
    let mut first_seen: HashMap<MeetingApp, Instant> = HashMap::new();
    let mut fired: HashMap<MeetingApp, bool> = HashMap::new();

    loop {
        tokio::time::sleep(POLL_INTERVAL).await;

        let currently_running: std::collections::HashSet<MeetingApp> =
            scan_running_apps(&mut sys).into_iter().collect();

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
