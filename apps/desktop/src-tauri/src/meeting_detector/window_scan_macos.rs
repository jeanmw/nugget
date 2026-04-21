//! macOS window-title scan for Google Meet detection.
//!
//! `CGWindowListCopyWindowInfo` enumerates every on-screen window with
//! its owner PID and title. We match windows whose owner is a known
//! browser process AND whose title contains "Google Meet" (case-
//! insensitive). No permissions required — this API is public, unlike
//! Accessibility or AppleScript-based alternatives.

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::window::{
    kCGNullWindowID, kCGWindowListOptionOnScreenOnly, CGWindowListCopyWindowInfo,
};
use std::collections::HashMap;

pub fn has_meet_window(browser_pids: &HashMap<u32, String>) -> bool {
    // SAFETY: CGWindowListCopyWindowInfo returns a CFArrayRef under the
    // create rule (caller owns the retain) — we hand it to
    // CFArray::wrap_under_create_rule immediately so Drop releases it.
    let array_ref =
        unsafe { CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID) };
    if array_ref.is_null() {
        return false;
    }
    let windows: CFArray<CFDictionary<CFString, CFType>> =
        unsafe { CFArray::wrap_under_create_rule(array_ref) };

    let owner_pid_key = CFString::from_static_string("kCGWindowOwnerPID");
    let owner_name_key = CFString::from_static_string("kCGWindowOwnerName");
    let name_key = CFString::from_static_string("kCGWindowName");

    for window in windows.iter() {
        // Prefer PID match (most precise). Fall back to owner-name match
        // for browsers whose process-name doesn't surface on our side of
        // sysinfo (unlikely on modern macOS but cheap insurance).
        let pid_matches = window
            .find(&owner_pid_key)
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|n| n.to_i32())
            .map(|pid| browser_pids.contains_key(&(pid as u32)))
            .unwrap_or(false);

        let owner_matches = !pid_matches
            && window
                .find(&owner_name_key)
                .and_then(|v| v.downcast::<CFString>())
                .map(|s| is_browser_owner_name(&s.to_string()))
                .unwrap_or(false);

        if !pid_matches && !owner_matches {
            continue;
        }

        let title = window
            .find(&name_key)
            .and_then(|v| v.downcast::<CFString>())
            .map(|s| s.to_string())
            .unwrap_or_default();

        if title_is_meet(&title) {
            return true;
        }
    }
    false
}

fn is_browser_owner_name(name: &str) -> bool {
    let n = name.to_lowercase();
    const BROWSERS: &[&str] = &[
        "google chrome",
        "chromium",
        "arc",
        "brave",
        "microsoft edge",
        "safari",
        "firefox",
    ];
    BROWSERS.iter().any(|b| n.contains(b))
}

fn title_is_meet(title: &str) -> bool {
    let t = title.to_lowercase();
    // "Google Meet" is the most reliable substring across the formats
    // Chrome uses for Meet tabs (landing page, joined-by-link, in-call).
    // Calendar-joined calls show "Meet - <event>" which won't match — we
    // accept that miss for now rather than widen to something that
    // false-positives on every "meeting" in a title.
    t.contains("google meet")
}
