//! Google Calendar pre-meeting reminder poller.
//!
//! Mirrors `meeting_detector::run_meeting_detector`: a long-running tokio
//! loop that, while the integration is enabled, asks the backend for
//! upcoming events and fires a native reminder a few minutes before each
//! one starts (Granola-style). The backend proxies the calendar read; no
//! calendar data is stored on device. The loop is always spawned and
//! gates internally on the settings flag, so enabling the integration
//! mid-session arms it within one poll interval without a restart.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::backend;
use crate::store::settings;

const POLL_INTERVAL: Duration = Duration::from_secs(60);
/// How far ahead to ask the backend for events each tick. Kept well above
/// any sensible lead time so an event is in hand before it crosses the
/// reminder threshold.
const FETCH_WINDOW_MINUTES: u32 = 30;

/// Emitted to the frontend so it can show an in-app toast and open the
/// mode picker prefilled with the meeting title.
#[derive(Debug, Clone, Serialize)]
struct MeetingSoonEvent {
    event_id: String,
    title: String,
    start_ts: i64,
    join_url: Option<String>,
    lead_seconds: u32,
    /// Forwarded to `startCallFromPicker`'s `attendeeEmails` so a call
    /// started from this toast can still derive a counterpart key. The
    /// toast otherwise carries only an event id, and event prep no longer
    /// persists a derived domain (Task 5) — the Upcoming list is the only
    /// other surface that supplies attendee emails at all.
    #[serde(default)]
    attendee_emails: Vec<String>,
}

/// The most recent reminder we surfaced, stashed so a click on its native
/// banner can start that event. Calendar reminders don't flow through the
/// meeting detector's `LAST_MEETING`, so they need their own record.
static LAST_CALENDAR: Mutex<Option<MeetingSoonEvent>> = Mutex::new(None);

/// Surface the start-call prompt in response to a click on a native
/// calendar-reminder banner. Brings the main window forward and re-emits
/// the last reminder as `calendar:start_requested`, which the frontend
/// opens the mode picker directly on. This is the calendar analogue of
/// `meeting_detector::request_start_from_notification`'s meeting path —
/// routed to from the shared notification delegate by identifier prefix.
pub fn request_start_from_calendar_notification(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
    let last = LAST_CALENDAR.lock().ok().and_then(|g| g.clone());
    match last {
        Some(event) => {
            let _ = app.emit("calendar:start_requested", &event);
            tracing::info!(event_id = %event.event_id, "calendar start prompt surfaced from native banner click");
        }
        None => {
            tracing::debug!("calendar banner clicked with no reminder on record — focused window only");
        }
    }
}

pub async fn run_calendar_poller(app: Arc<AppHandle>) {
    // Ids we've already fired a reminder for, pruned each tick to the set
    // still in the fetch window so it can't grow unbounded and a passed
    // event never re-fires.
    let mut fired: HashSet<String> = HashSet::new();
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        if let Err(e) = tick(&app, &mut fired).await {
            tracing::debug!("calendar poll tick: {e}");
        }
    }
}

fn now_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

async fn tick(app: &AppHandle, fired: &mut HashSet<String>) -> anyhow::Result<()> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| anyhow::anyhow!("data_dir: {e}"))?;
    let mut cfg = settings::load_or_default(data_dir.clone()).unwrap_or_default();

    if !cfg.integrations.google_calendar.enabled {
        return Ok(());
    }
    let lead = cfg
        .integrations
        .google_calendar
        .reminder_lead_seconds
        .max(30);
    let install_id = cfg.privacy.install_id.clone().unwrap_or_default();

    let resp = backend::google_calendar_events(&install_id, FETCH_WINDOW_MINUTES).await?;
    if !resp.connected {
        // Token revoked/expired upstream — reflect locally and stop firing
        // until the user reconnects.
        cfg.integrations.google_calendar.connected = false;
        cfg.integrations.google_calendar.enabled = false;
        let _ = settings::save(&data_dir, &cfg);
        fired.clear();
        return Ok(());
    }

    let now = now_epoch_ms();
    let lead_i = lead as i64;
    // Don't nag the user to start a recording while one is already live.
    let session_active = crate::commands::has_active_session(app.clone()).await;
    for ev in &resp.events {
        let secs_until = (ev.start_ts - now) / 1000;
        // Fire once, when the event is within the lead window and hasn't
        // already started more than a minute ago. While a session is active,
        // skip WITHOUT marking it fired, so the reminder can still surface
        // once the current call ends.
        if secs_until <= lead_i && secs_until > -60 && !fired.contains(&ev.id) {
            if session_active {
                continue;
            }
            fired.insert(ev.id.clone());
            fire_reminder(app, ev, lead);
        }
    }
    // Prune fired ids no longer in the window (past events) so the set
    // stays bounded; those events won't be returned again anyway.
    let live: HashSet<&str> = resp.events.iter().map(|e| e.id.as_str()).collect();
    fired.retain(|id| live.contains(id.as_str()));
    Ok(())
}

/// Pure builder, split out from `fire_reminder` so the payload shape (in
/// particular, that attendee emails survive the copy) is testable without an
/// `AppHandle`.
fn build_reminder_payload(ev: &backend::CalendarEvent, lead_seconds: u32) -> MeetingSoonEvent {
    MeetingSoonEvent {
        event_id: ev.id.clone(),
        title: ev.title.clone(),
        start_ts: ev.start_ts,
        join_url: ev.join_url.clone(),
        lead_seconds,
        attendee_emails: ev.attendee_emails.clone(),
    }
}

fn fire_reminder(app: &AppHandle, ev: &backend::CalendarEvent, lead_seconds: u32) {
    let payload = build_reminder_payload(ev, lead_seconds);
    // Remember it so a click on the native banner can start this event.
    if let Ok(mut last) = LAST_CALENDAR.lock() {
        *last = Some(payload.clone());
    }
    // In-app surface: toast + mode picker (prefilled with the title).
    let _ = app.emit("calendar:meeting_soon", &payload);

    // OS-level banner so the user sees it even when Nugget isn't frontmost.
    let mins = (ev.start_ts - now_epoch_ms()).max(0) / 60_000;
    let body = if mins <= 0 {
        "Starting now — open Nugget to record.".to_string()
    } else {
        format!("Starts in ~{mins} min — open Nugget to record.")
    };
    let title = format!("\u{1F4C5} {}", ev.title);
    let identifier = format!("nugget.calendar.{}", ev.id);
    if !crate::meeting_detector::deliver_app_notification(app, &title, &body, &identifier) {
        // Non-macOS / dev fallback via tauri-plugin-notification.
        if let Err(e) = app
            .notification()
            .builder()
            .title(&title)
            .body(&body)
            .show()
        {
            tracing::warn!("calendar reminder notification failed: {e}");
        }
    }

    if let Some(t) = app
        .try_state::<Arc<crate::telemetry::TelemetryClient>>()
        .map(|s| Arc::clone(&*s))
    {
        t.emit(crate::telemetry::Event::CalendarReminderShown(
            crate::telemetry::events::CalendarReminderShownAttrs { lead_seconds },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression for the reminder toast keying nothing (Task A1 in the
    /// final fix wave): a call started from this toast only carries an
    /// event id, so attendee emails have to ride along in the emitted
    /// payload or `resolve_counterpart_key` on the frontend's forwarded
    /// call has nothing to derive a counterpart from.
    #[test]
    fn reminder_payload_carries_attendee_emails() {
        let ev = backend::CalendarEvent {
            id: "ev-1".to_string(),
            title: "Acme intro".to_string(),
            start_ts: 1_000,
            end_ts: 2_000,
            join_url: None,
            attendee_emails: vec!["sam@acme.com".to_string(), "jane@acme.com".to_string()],
        };
        let payload = build_reminder_payload(&ev, 300);
        assert_eq!(
            payload.attendee_emails,
            vec!["sam@acme.com".to_string(), "jane@acme.com".to_string()]
        );
    }

    #[test]
    fn reminder_payload_carries_no_attendees() {
        let ev = backend::CalendarEvent {
            id: "ev-2".to_string(),
            title: "Internal sync".to_string(),
            start_ts: 1_000,
            end_ts: 2_000,
            join_url: None,
            attendee_emails: vec![],
        };
        let payload = build_reminder_payload(&ev, 300);
        assert!(payload.attendee_emails.is_empty());
    }
}
