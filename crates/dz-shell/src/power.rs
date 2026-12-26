//! M4 power/UX helpers: detect a foreground full-screen window and whether a window is
//! actually visible to the user (not cloaked, iconic or behind the desktop layer).
//!
//! A transparent always-on-top bar must get out of the way of a full-screen game or a
//! presentation, and both webviews should stop animating when they are not visible. Doing the
//! detection here keeps it testable from `dz-tool` without a running Tauri app.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONEAREST, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, WS_EX_NOACTIVATE,
    WS_EX_TRANSPARENT,
};

use crate::win;

/// True when the foreground window covers its whole monitor (within a small tolerance).
/// Taskbar-covered maximized windows are NOT full-screen: the work area is smaller than the
/// monitor rect, so they don't trigger the avoidance.
pub fn foreground_fullscreen() -> bool {
    foreground_fullscreen_window().is_some()
}

/// The foreground window when it really is a full-screen application, else `None`.
///
/// A window that cannot be activated (overlays, input helpers) never counts as a full-screen
/// application: those windows can grab the foreground for a moment without owning the screen,
/// and hiding our desktop over them would blank the desktop for no reason.
pub fn foreground_fullscreen_window() -> Option<HWND> {
    let fg = unsafe { GetForegroundWindow() };
    if !win::is_window(fg) || win::is_shell_window(fg) || win::is_cloaked(fg) {
        return None;
    }
    // Never mistake our own windows for a full-screen app. The scene spans the whole monitor
    // and, when the user clicks the desktop, it briefly becomes the foreground window; treating
    // that as full-screen would hide both our windows (and the desktop icons they own), leaving
    // nothing but the wallpaper.
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
    if pid == unsafe { GetCurrentProcessId() } {
        return None;
    }
    // Overlays and helper windows that cannot be activated do not own the screen.
    let ex = win::ex_style(fg);
    if ex.contains(WS_EX_NOACTIVATE) || ex.contains(WS_EX_TRANSPARENT) {
        return None;
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(fg, &mut rect) }.is_err() {
        return None;
    }
    let monitor = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let m = info.rcMonitor;
    // 2 px slack for borderless windows and DPI rounding.
    let full = rect.left <= m.left + 2
        && rect.top <= m.top + 2
        && rect.right >= m.right - 2
        && rect.bottom >= m.bottom - 2;
    full.then_some(fg)
}

/// True when a window could be seen: visible, not minimized and not cloaked (DWM's
/// "cloaked" covers windows on other virtual desktops and behind Show desktop).
pub fn user_visible(hwnd: HWND) -> bool {
    win::is_window(hwnd) && win::is_visible(hwnd) && !win::is_iconic(hwnd) && !win::is_cloaked(hwnd)
}
