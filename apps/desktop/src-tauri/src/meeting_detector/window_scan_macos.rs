//! macOS window enumeration via CoreGraphics.
//!
//! `CGWindowListCopyWindowInfo` returns every on-screen window with its
//! owner PID, owner name, and (conditionally) title. Public API — no
//! Accessibility or AppleScript prompt. BUT since macOS 15 the
//! `kCGWindowName` field of other apps' windows is hidden unless this
//! app has Screen Recording permission granted. That's the main
//! reason Meet detection can fail silently on a new Mac install:
//! Chrome's windows come back in the list but with empty titles.
//!
//! `preflight_screen_recording_permission` surfaces that state; the
//! detector calls it once at startup and logs a clear warning + asks
//! the OS for permission via `CGRequestScreenCaptureAccess` so the
//! user gets a native prompt. Permission requires an app restart to
//! take effect for an already-running process.

use core_foundation::array::CFArray;
use core_foundation::base::TCFType;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::window::{
    kCGNullWindowID, kCGWindowListOptionOnScreenOnly, CGWindowListCopyWindowInfo,
};

use super::VisibleWindow;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    /// Returns true iff the current process has Screen Recording
    /// permission. Available on macOS 10.15+. Does NOT prompt.
    fn CGPreflightScreenCaptureAccess() -> bool;
    /// Triggers the system Screen Recording permission prompt if not
    /// yet granted. Returns the current state synchronously (user's
    /// eventual answer doesn't block). After the user grants access,
    /// the app must be relaunched for the change to take effect.
    /// macOS 10.15+.
    fn CGRequestScreenCaptureAccess() -> bool;
}

/// Query + request Screen Recording permission. Called once at startup
/// when meeting detection is enabled. Returns whether the current
/// process can currently read `kCGWindowName` for other apps' windows
/// — the signal we need for Google Meet detection.
/// Non-prompting check: does this process currently have Screen
/// Recording permission? Unlike `preflight_screen_recording_permission`,
/// this never triggers the system prompt — used to decide whether to
/// warn the user that a recording will be mic-only.
pub fn screen_recording_permission_granted() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

pub fn preflight_screen_recording_permission() -> bool {
    let granted_now = unsafe { CGPreflightScreenCaptureAccess() };
    if granted_now {
        return true;
    }
    tracing::warn!(
        "screen recording permission NOT granted — Google Meet detection \
         will return empty window titles. Triggering system prompt now; \
         grant access in System Settings > Privacy & Security > Screen \
         Recording, then fully quit and relaunch Nugget."
    );
    unsafe { CGRequestScreenCaptureAccess() }
}

pub fn visible_windows() -> Vec<VisibleWindow> {
    // SAFETY: CGWindowListCopyWindowInfo returns a CFArrayRef under the
    // create rule (caller owns the retain) — we hand it to
    // CFArray::wrap_under_create_rule so Drop releases it.
    let array_ref =
        unsafe { CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID) };
    if array_ref.is_null() {
        return Vec::new();
    }
    let windows: CFArray<CFDictionary<CFString, core_foundation::base::CFType>> =
        unsafe { CFArray::wrap_under_create_rule(array_ref) };

    let owner_pid_key = CFString::from_static_string("kCGWindowOwnerPID");
    let name_key = CFString::from_static_string("kCGWindowName");

    let mut out = Vec::with_capacity(16);
    let mut total = 0usize;
    let mut with_title = 0usize;
    for window in windows.iter() {
        total += 1;
        let Some(pid) = window
            .find(&owner_pid_key)
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|n| n.to_i32())
        else {
            continue;
        };
        let title = window
            .find(&name_key)
            .and_then(|v| v.downcast::<CFString>())
            .map(|s| s.to_string())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        with_title += 1;
        out.push(VisibleWindow {
            pid: pid as u32,
            title,
        });
    }
    // Loud warning when CGWindowList returns windows but none with
    // titles — that's the tell-tale sign of the Screen Recording
    // permission gate on macOS 15+ (kCGWindowName is hidden for other
    // apps' windows until the permission is granted).
    if total > 0 && with_title == 0 {
        tracing::warn!(
            total_windows = total,
            "CGWindowList returned 0 windows with readable titles — \
             Screen Recording permission is almost certainly missing. \
             Grant it in System Settings > Privacy & Security > Screen \
             Recording and relaunch Nugget."
        );
    } else {
        tracing::trace!(total_windows = total, with_title, "visible_windows");
    }
    out
}
