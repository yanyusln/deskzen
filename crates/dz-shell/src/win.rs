//! Win32 window helpers shared by the desktop-layer code. Every function here is a thin,
//! unchecked wrapper: callers pass handles they just resolved.

use windows::core::BOOL;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetAncestor, GetClassNameW, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, GA_ROOT,
    GWL_EXSTYLE, GWL_STYLE, GW_HWNDNEXT, GW_HWNDPREV, WINDOW_EX_STYLE, WINDOW_STYLE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOPMOST,
};

pub fn null() -> HWND {
    HWND(std::ptr::null_mut())
}

pub fn is_null(hwnd: HWND) -> bool {
    hwnd.0.is_null()
}

pub fn is_window(hwnd: HWND) -> bool {
    !is_null(hwnd) && unsafe { IsWindow(Some(hwnd)) }.as_bool()
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    let n = usize::try_from(n).unwrap_or(0).min(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

pub fn ex_style(hwnd: HWND) -> WINDOW_EX_STYLE {
    WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32)
}

pub fn style(hwnd: HWND) -> WINDOW_STYLE {
    WINDOW_STYLE(unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32)
}

pub fn pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

pub fn is_visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd) }.as_bool()
}

pub fn is_iconic(hwnd: HWND) -> bool {
    unsafe { IsIconic(hwnd) }.as_bool()
}

pub fn is_topmost(hwnd: HWND) -> bool {
    ex_style(hwnd).contains(WS_EX_TOPMOST)
}

/// Hidden by DWM (another virtual desktop, a suspended packaged app).
pub fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    unsafe {
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
    cloaked != 0
}

pub fn rect(hwnd: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
    Some(r)
}

/// The window below `hwnd` in the z-order (null when `hwnd` is bottom-most).
pub fn below(hwnd: HWND) -> HWND {
    unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.unwrap_or_default()
}

/// The window above `hwnd` in the z-order (null when `hwnd` is top-most).
pub fn above(hwnd: HWND) -> HWND {
    unsafe { GetWindow(hwnd, GW_HWNDPREV) }.unwrap_or_default()
}

pub fn root_ancestor(hwnd: HWND) -> HWND {
    unsafe { GetAncestor(hwnd, GA_ROOT) }
}

/// Every top-level window, top of the z-order first.
pub fn top_level_windows() -> Vec<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
        list.push(hwnd);
        true.into()
    }
    let mut list: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut Vec<HWND> as isize));
    }
    list
}

/// First direct child of `parent` with class `class` (null when there is none).
pub fn find_child(parent: HWND, class: &str) -> HWND {
    let class: Vec<u16> = class.encode_utf16().chain(Some(0)).collect();
    unsafe { FindWindowExW(Some(parent), None, PCWSTR(class.as_ptr()), PCWSTR::null()) }
        .unwrap_or(null())
}

/// Whether the window paints something a user can see on screen.
pub fn has_visible_surface(hwnd: HWND) -> bool {
    if !is_visible(hwnd) || is_iconic(hwnd) || is_cloaked(hwnd) {
        return false;
    }
    rect(hwnd).is_some_and(|r| r.right > r.left && r.bottom > r.top)
}

/// True for Explorer's own desktop windows: the Program Manager and its workers.
pub fn is_shell_window(hwnd: HWND) -> bool {
    matches!(class_name(hwnd).as_str(), "Progman" | "WorkerW")
}

pub fn has_no_redirection_bitmap(hwnd: HWND) -> bool {
    ex_style(hwnd).contains(WS_EX_NOREDIRECTIONBITMAP)
}
