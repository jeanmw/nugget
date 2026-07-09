//! Modern macOS notification delivery via UNUserNotificationCenter.
//!
//! Why not tauri-plugin-notification / mac-notification-sys? Both route
//! through the deprecated `NSUserNotification` API on macOS (Cargo.lock:
//! tauri-plugin-notification → notify-rust → mac-notification-sys), which
//! modern macOS drops and which must be driven from the main thread with
//! a pumping run loop — the detector runs on a tokio worker, so banners
//! often never appeared. The UserNotifications framework is the modern,
//! thread-safe, non-blocking API that shows the same ephemeral upper-
//! right banner the OS uses for Zoom/Granola/etc.
//!
//! ## Crash safety (important)
//!
//! `+[UNUserNotificationCenter currentNotificationCenter]` raises an
//! uncaught `NSException` (an internal NSAssertion) when the running
//! bundle can't be resolved by the notification system — e.g. an
//! unsigned / ad-hoc-signed local build, or a binary not launched via
//! LaunchServices. An ObjC exception unwinding through Rust aborts the
//! whole process (we saw SIGABRT on a local beta build). So every touch
//! of the framework is wrapped in `objc2::exception::catch`, and the
//! result is cached: if the center is unusable we mark it unavailable
//! once and the caller falls back to mac-notification-sys. A properly
//! signed/notarized release build resolves fine and uses the UN path.
//!
//! ## Click + foreground
//!
//! A `UNUserNotificationCenterDelegate` is installed so that (a) clicking
//! a Nugget banner brings the main window to the front, and (b) banners
//! still appear while Nugget itself is frontmost (default macOS behavior
//! suppresses them otherwise).

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, exception, extern_methods};
use objc2_foundation::{NSArray, NSBundle, NSError, NSSet, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationAction,
    UNNotificationActionOptions, UNNotificationCategory, UNNotificationCategoryOptions,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use tauri::AppHandle;

/// Category that carries the "Start call" action button. Set on every
/// meeting banner via `setCategoryIdentifier` and registered once at
/// startup.
const CATEGORY_ID: &str = "nugget.meeting";
/// Action identifier for the explicit "Start call" button. The delegate
/// surfaces the start-call prompt for any response, so we don't branch on
/// it, but a stable id is required by the API.
const OPEN_ACTION_ID: &str = "nugget.open";

const UN_UNKNOWN: u8 = 0;
const UN_AVAILABLE: u8 = 1;
const UN_UNAVAILABLE: u8 = 2;

/// Cached UNUserNotificationCenter usability — set once by
/// `request_authorization` so `deliver` never has to probe (and risk the
/// crashing call) on the hot path.
static UN_STATE: AtomicU8 = AtomicU8::new(UN_UNKNOWN);

/// True once the startup probe in `request_authorization` has settled the
/// availability state (ready *or* unavailable) — i.e. the "Start call"
/// action category has been registered, or we've committed to the legacy
/// fallback. The cold-start emit waits on this so the first banner isn't
/// delivered before its action button exists.
pub fn authorization_settled() -> bool {
    UN_STATE.load(Ordering::SeqCst) != UN_UNKNOWN
}

/// App handle the click handler uses to surface the main window. Set
/// before the delegate is installed.
static APP: OnceLock<AppHandle> = OnceLock::new();

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "NuggetNotificationDelegate"]
    struct NotifDelegate;

    unsafe impl NSObjectProtocol for NotifDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotifDelegate {
        // Show the banner even when Nugget is the frontmost app.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let opts = UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound;
            handler.call((opts,));
        }

        // The user clicked the banner (or its "Start call" button) — open
        // the same start-call prompt (toast → mode picker) the in-app
        // notification shows, not just focus the window. The detector owns
        // the last-meeting payload and the window-raise.
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            handler: &block2::DynBlock<dyn Fn()>,
        ) {
            if let Some(app) = APP.get() {
                // The banner's identifier tells us which start path to take:
                // "nugget.calendar.*" → calendar reminder, else a detected
                // meeting. Without this, calendar clicks hit the meeting path
                // (empty LAST_MEETING) and started nothing.
                let identifier = response
                    .notification()
                    .request()
                    .identifier()
                    .to_string();
                crate::meeting_detector::request_start_from_notification(app, &identifier);
            }
            handler.call(());
        }
    }
);

impl NotifDelegate {
    extern_methods!(
        #[unsafe(method(new))]
        fn new() -> Retained<Self>;
    );
}

/// True when the process is running inside a real app bundle (has a
/// bundle identifier). A cheap first gate — note it is NOT sufficient on
/// its own: an ad-hoc-signed local build has a bundle id but still aborts
/// in `currentNotificationCenter`, which is why we also catch + cache.
pub fn has_app_bundle() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

/// Install the delegate, request authorization, and probe whether the
/// notification center is usable on this bundle — caching the result.
/// Crash-proof: the framework calls are wrapped so an ObjC exception is
/// caught and downgraded to "unavailable" instead of aborting.
pub fn request_authorization(app: &AppHandle) {
    if !has_app_bundle() {
        UN_STATE.store(UN_UNAVAILABLE, Ordering::SeqCst);
        return;
    }
    let _ = APP.set(app.clone());
    let _ = app.run_on_main_thread(|| {
        let outcome = exception::catch(AssertUnwindSafe(|| {
            let center = UNUserNotificationCenter::currentNotificationCenter();

            // Install the delegate. setDelegate is a weak property, so we
            // leak one strong ref to keep the object alive for the app's
            // lifetime.
            let delegate = NotifDelegate::new();
            let proto: &ProtocolObject<dyn UNUserNotificationCenterDelegate> =
                ProtocolObject::from_ref(&*delegate);
            center.setDelegate(Some(proto));
            std::mem::forget(delegate);

            // Register the "Start call" action button. .Foreground makes
            // tapping it activate the app; the delegate then opens the
            // start-call prompt. Body clicks (the default action) hit the
            // same delegate path, so both surface the prompt.
            let action = UNNotificationAction::actionWithIdentifier_title_options(
                &NSString::from_str(OPEN_ACTION_ID),
                &NSString::from_str("Start call"),
                UNNotificationActionOptions::Foreground,
            );
            let actions = NSArray::from_retained_slice(&[action]);
            let intents: Retained<NSArray<NSString>> = NSArray::new();
            let category = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                &NSString::from_str(CATEGORY_ID),
                &actions,
                &intents,
                UNNotificationCategoryOptions::empty(),
            );
            let categories = NSSet::from_retained_slice(&[category]);
            center.setNotificationCategories(&categories);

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
        }));

        match outcome {
            Ok(()) => {
                UN_STATE.store(UN_AVAILABLE, Ordering::SeqCst);
                tracing::debug!("UNUserNotificationCenter ready");
            }
            Err(_) => {
                UN_STATE.store(UN_UNAVAILABLE, Ordering::SeqCst);
                tracing::warn!(
                    "UNUserNotificationCenter unavailable (ObjC exception caught) — \
                     using legacy notification fallback"
                );
            }
        }
    });
}

/// Deliver an ephemeral banner via UNUserNotificationCenter. Returns
/// `false` when the modern path is unavailable (no bundle, or the
/// startup probe failed) so the caller can fall back to the legacy path.
/// `identifier` is the OS-level dedup key: reusing the same id replaces a
/// still-pending banner instead of stacking a second one.
pub fn deliver(app: &AppHandle, title: String, body: String, identifier: String) -> bool {
    // Only take the UN path once the startup probe confirmed it's safe.
    // Unknown (probe not done yet) falls back too — crash safety first.
    if UN_STATE.load(Ordering::SeqCst) != UN_AVAILABLE {
        return false;
    }
    let dispatched = app.run_on_main_thread(move || {
        let _ = exception::catch(AssertUnwindSafe(move || {
            let center = UNUserNotificationCenter::currentNotificationCenter();
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(&title));
            content.setBody(&NSString::from_str(&body));
            content.setSound(Some(&UNNotificationSound::defaultSound()));
            // Attaches the "Open Nugget" action button registered above.
            content.setCategoryIdentifier(&NSString::from_str(CATEGORY_ID));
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
        }));
    });
    if let Err(e) = dispatched {
        tracing::warn!(error = %e, "failed to dispatch UN notification to main thread");
        return false;
    }
    true
}
