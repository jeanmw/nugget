//! Windows window-title scan for Google Meet detection.
//!
//! `EnumWindows` walks every top-level window; for each we read the
//! title with `GetWindowTextW` and the owner PID with
//! `GetWindowThreadProcessId`. If the PID is a browser we already saw
//! in the sysinfo snapshot AND the title contains "Google Meet"
//! (case-insensitive), we flip the found flag and abort enumeration.

use std::collections::HashMap;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible,
};

/// State shuttled through the EnumWindows callback via LPARAM. Raw
/// pointer because EnumWindowsProc is a C FFI signature.
struct ScanCtx<'a> {
    browser_pids: &'a HashMap<u32, String>,
    found: bool,
}

pub fn has_meet_window(browser_pids: &HashMap<u32, String>) -> bool {
    let mut ctx = ScanCtx {
        browser_pids,
        found: false,
    };
    let lparam = LPARAM(&mut ctx as *mut ScanCtx as isize);
    // SAFETY: EnumWindows is well-defined; we own `ctx` for the full
    // duration of the synchronous call, and the callback only accesses
    // it via the raw pointer we passed.
    unsafe {
        let _ = EnumWindows(Some(enum_windows_proc), lparam);
    }
    ctx.found
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut ScanCtx);
    if ctx.found {
        return BOOL(0); // stop enumeration
    }
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1); // keep enumerating
    }

    // Read title. Length first to size the buffer; tools can cope with
    // the edge case where the window's title changes between calls by
    // simply missing it this tick — we'll pick it up next cycle.
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return BOOL(1);
    }
    let mut buf = vec![0u16; len as usize + 1];
    let copied = GetWindowTextW(hwnd, &mut buf);
    if copied <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buf[..copied as usize]);
    if !title.to_lowercase().contains("google meet") {
        return BOOL(1);
    }

    // Owner PID, cross-referenced with the sysinfo browser-pid set.
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if ctx.browser_pids.contains_key(&pid) {
        ctx.found = true;
        return BOOL(0);
    }
    BOOL(1)
}
