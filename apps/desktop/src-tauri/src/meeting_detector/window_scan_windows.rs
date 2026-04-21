//! Windows window enumeration via `EnumWindows`.
//!
//! Walks every top-level window once, filters to visible ones, and
//! collects (pid, title). Empty-title windows are skipped (tool
//! tips, invisible host windows) since they can't carry a meeting
//! title anyway.

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible,
};

use super::VisibleWindow;

struct ScanCtx {
    windows: Vec<VisibleWindow>,
}

pub fn visible_windows() -> Vec<VisibleWindow> {
    let mut ctx = ScanCtx {
        windows: Vec::with_capacity(16),
    };
    let lparam = LPARAM(&mut ctx as *mut ScanCtx as isize);
    // SAFETY: EnumWindows is well-defined; we own `ctx` for the full
    // duration of the synchronous call, and the callback only accesses
    // it via the raw pointer we passed.
    unsafe {
        let _ = EnumWindows(Some(enum_windows_proc), lparam);
    }
    ctx.windows
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut ScanCtx);
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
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
    if title.is_empty() {
        return BOOL(1);
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    ctx.windows.push(VisibleWindow { pid, title });
    BOOL(1)
}
