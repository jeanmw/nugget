//! Windows toast delivery with an in-process click handler.
//!
//! Why not `tauri-plugin-notification`? Its v2 API fires a WinRT toast but
//! exposes no click/activation callback — the macOS path installs a
//! `UNUserNotificationCenter` delegate for that, and there's no
//! cross-platform equivalent. So on Windows, clicking a Nugget banner did
//! nothing: the calendar-reminder / meeting start flow never ran. We fire
//! the toast directly via `tauri-winrt-notification` so we can attach an
//! `on_activated` handler that routes the click — by identifier prefix,
//! exactly like the macOS delegate — into the same start paths
//! (`nugget.calendar.*` → calendar reminder, else a detected meeting).
//!
//! The handler runs in-process, so it works whenever Nugget is alive —
//! minimized OR tucked to the tray after the window's close button (the
//! pollers keep the process running). That's precisely the state a
//! pre-meeting reminder needs to act on. A fully-quit app would need a COM
//! activator (out of scope).

use tauri::AppHandle;
use tauri_winrt_notification::Toast;

/// Fire a Windows toast whose click routes into the start-call flow.
/// Returns `false` if the toast could not be shown, so the caller can fall
/// back to `tauri-plugin-notification` (banner still displays; click inert)
/// — the display path must never regress just because the click path fails.
pub fn deliver(app: &AppHandle, title: &str, body: &str, identifier: &str) -> bool {
    // Reuse the app identifier as the toast AppUserModelID — the same value
    // tauri-plugin-notification registers on Windows, so the banner is
    // attributed to Nugget rather than a generic host.
    let app_id = app.config().identifier.clone();
    let app_for_click = app.clone();
    let identifier = identifier.to_string();

    let result = Toast::new(&app_id)
        .title(title)
        .text1(body)
        .on_activated(move |_action| {
            crate::meeting_detector::request_start_from_notification(&app_for_click, &identifier);
            Ok(())
        })
        .show();

    match result {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(
                error = %e,
                "windows toast show failed — falling back to plugin notification (no click handler)"
            );
            false
        }
    }
}
