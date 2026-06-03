//! Modern macOS notification delivery via UNUserNotificationCenter.
//!
//! Why not tauri-plugin-notification / mac-notification-sys? Both route
//! through the deprecated `NSUserNotification` API on macOS (confirmed
//! in Cargo.lock: tauri-plugin-notification → notify-rust →
//! mac-notification-sys). That API is unreliable on Sonoma/Sequoia
//! (banners silently dropped) and must be driven from the main thread
//! with a pumping run loop — the meeting detector runs on a tokio
//! worker, so in practice the banner often never appeared, which is the
//! "I never see notifications on time" report. The UserNotifications
//! framework is the modern, thread-safe, non-blocking API that shows the
//! same ephemeral upper-right banner the OS uses for Zoom/Granola/etc.,
//! regardless of whether Nugget is foreground, collapsed, or background.
//!
//! UNUserNotificationCenter requires a real, code-signed app bundle. In
//! `pnpm dev` the binary runs outside a `.app` (no bundle identifier),
//! so `currentNotificationCenter` would fault — `has_app_bundle()`
//! detects that and the caller falls back to mac-notification-sys for
//! dev only. Signed/notarized release builds (what beta testers run)
//! always take the UN path.
//!
//! Known limitation: with no UNUserNotificationCenterDelegate installed,
//! macOS suppresses the banner only while Nugget itself is frontmost. At
//! meeting-detection time the user is in the meeting app, not Nugget, so
//! this doesn't bite in practice; a foreground delegate can be added
//! later if needed.

use objc2::runtime::Bool;
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNNotificationSound, UNUserNotificationCenter,
};
use tauri::AppHandle;

/// True when the process is running inside a real app bundle (a signed
/// `.app`). UNUserNotificationCenter is only usable then; outside a
/// bundle `currentNotificationCenter` aborts the process.
pub fn has_app_bundle() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

/// Request notification authorization once. Idempotent — the OS only
/// prompts on first determination. No-op without an app bundle (the
/// dev fallback path doesn't need authorization).
pub fn request_authorization(app: &AppHandle) {
    if !has_app_bundle() {
        return;
    }
    let _ = app.run_on_main_thread(|| {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let options = UNAuthorizationOptions::Alert
            | UNAuthorizationOptions::Sound
            | UNAuthorizationOptions::Badge;
        let handler = block2::RcBlock::new(|granted: Bool, err: *mut NSError| {
            if !err.is_null() {
                tracing::warn!("UNUserNotificationCenter authorization request errored");
            } else {
                tracing::debug!(
                    granted = granted.as_bool(),
                    "UNUserNotificationCenter authorization result"
                );
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(options, &handler);
    });
}

/// Deliver an ephemeral banner via UNUserNotificationCenter. Returns
/// `false` when there's no app bundle so the caller can fall back to
/// the legacy path. `identifier` is the OS-level dedup key: reusing the
/// same id replaces a still-pending banner instead of stacking a
/// second one.
pub fn deliver(app: &AppHandle, title: String, body: String, identifier: String) -> bool {
    if !has_app_bundle() {
        return false;
    }
    let dispatched = app.run_on_main_thread(move || {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&title));
        content.setBody(&NSString::from_str(&body));
        content.setSound(Some(&UNNotificationSound::defaultSound()));
        // trigger: None → deliver immediately.
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&identifier),
            &content,
            None,
        );
        let handler = block2::RcBlock::new(|err: *mut NSError| {
            if !err.is_null() {
                tracing::warn!("UNUserNotificationCenter addNotificationRequest failed");
            }
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&handler));
    });
    if let Err(e) = dispatched {
        tracing::warn!(error = %e, "failed to dispatch UN notification to main thread");
        return false;
    }
    true
}
