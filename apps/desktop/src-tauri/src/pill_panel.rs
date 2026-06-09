//! macOS-only: converts the pill overlay's NSWindow into a non-activating
//! NSPanel at startup, so the overlay can float over OTHER apps' fullscreen
//! Spaces — most importantly browser JS fullscreen (Google Slides "Present"
//! in Chrome), which is where discovery-call demos actually happen.
//!
//! Why a panel and not a higher window level (established empirically with
//! screenshot-verified probes on Chrome 149):
//! - A plain NSWindow with `CanJoinAllSpaces | FullScreenAuxiliary` owned by
//!   a *regular*-activation-policy app NEVER appears on Chrome's
//!   JS-fullscreen Space, at window level 25, 101 or 1001 — and re-ordering
//!   the window after the Space switch doesn't help. The identical window
//!   from an *accessory*-policy app appears fine: macOS gates entry to other
//!   apps' fullscreen Spaces on the owner's activation policy, not on level.
//! - An NSPanel with styleMask `[borderless, nonactivatingPanel]` from a
//!   regular app DOES appear over Chrome JS fullscreen (level 25), while an
//!   NSWindow with `moveToActiveSpace` does not.
//!
//! Switching the whole app to accessory policy would cost us the Dock icon
//! and normal-app behavior, so we instead turn just the pill into a
//! non-activating panel.
//!
//! The conversion is an `object_setClass` swizzle (done by tauri-nspanel):
//! the NSWindow *instance* keeps its identity and state — delegate (tao's
//! CloseRequested interception), sharingType (content protection),
//! collection behavior, level — only the class's method table changes.
//! `WebviewWindow::ns_window()` and `assert_overlay_topmost` keep working
//! on the same instance afterwards.
//!
//! HAZARD: never call `set_focusable()` (Rust) / `setFocusable()` (JS) on
//! the pill after conversion — tao implements it by reading a `focusable`
//! ivar declared on its own TaoWindow class, which the swizzled panel class
//! doesn't have, so the call panics at runtime. No caller exists today;
//! keep it that way.

use tauri::{Manager as _, WebviewWindow};
use tauri_nspanel::{tauri_panel, WebviewWindowExt};

tauri_panel! {
    panel!(PillPanel {
        config: {
            // The swizzle discards tao's TaoWindow overrides, so restate the
            // ones that matter: key-window ability stays available (a future
            // text field in the pill could still take keyboard focus —
            // becomesKeyOnlyIfNeeded below gates the automatic path), and
            // main-window status is refused, which NSPanel does anyway.
            can_become_key_window: true,
            can_become_main_window: false
        }
    })
}

/// Swizzle the pill window into a `PillPanel` and apply the panel-specific
/// flags. Must run on the main thread (the lib.rs setup hook is), once,
/// BEFORE the first `assert_overlay_topmost` so level + collection behavior
/// are re-asserted on the converted instance. Failure leaves the pill a
/// plain NSWindow — degraded (invisible over browser fullscreen, still fine
/// over Keynote and normal Spaces), never fatal.
pub fn convert_pill_to_panel(pill: &WebviewWindow) {
    let panel = match pill.to_panel::<PillPanel>() {
        Ok(panel) => panel,
        Err(e) => {
            tracing::warn!("pill NSPanel conversion failed: {e}");
            return;
        }
    };

    // OR the nonactivating bit into the mask tao created the window with
    // (borderless, since the pill has decorations: false) rather than
    // overwriting it: clicking or dragging the pill must never
    // activation-switch the user out of their meeting app.
    let style =
        panel.as_panel().styleMask() | objc2_app_kit::NSWindowStyleMask::NonactivatingPanel;
    panel.set_style_mask(style);
    panel.set_becomes_key_only_if_needed(true);
    // NSPanel defaults to hiding itself when its app deactivates — the pill
    // must stay up precisely when another app (the call) is frontmost.
    panel.set_hides_on_deactivate(false);
    panel.set_floating_panel(true);
    tracing::info!("pill overlay converted to non-activating NSPanel");
}
