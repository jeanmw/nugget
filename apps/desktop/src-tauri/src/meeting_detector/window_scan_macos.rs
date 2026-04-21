//! macOS window enumeration via CoreGraphics.
//!
//! `CGWindowListCopyWindowInfo` returns every on-screen window with its
//! owner PID and title. Public API — no Accessibility or AppleScript
//! permission prompts. We ignore windows with empty titles (menu-bar
//! status items, floating helper windows) since they can't carry a
//! meeting title anyway.

use core_foundation::array::CFArray;
use core_foundation::base::TCFType;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::window::{
    kCGNullWindowID, kCGWindowListOptionOnScreenOnly, CGWindowListCopyWindowInfo,
};

use super::VisibleWindow;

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
    for window in windows.iter() {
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
        out.push(VisibleWindow {
            pid: pid as u32,
            title,
        });
    }
    out
}
