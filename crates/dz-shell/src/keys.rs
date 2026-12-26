//! A 1x1 keyboard-sink window for the desktop scene.
//!
//! The scene window is `WS_EX_NOACTIVATE` on purpose: if clicking the desktop made that
//! full-monitor window the foreground window, tools such as Wallpaper Engine would treat the
//! desktop as covered by a full-screen app and pause the animated wallpaper. But a window that
//! is never active cannot receive keyboard shortcuts either.
//!
//! So when the user clicks the scene we focus this tiny invisible proxy instead. The foreground
//! window is then 1x1 (not full-screen, not maximized), the wallpaper keeps playing, and the
//! proxy forwards the handful of shortcut keys the scene handles (Enter, Delete, F2, F5,
//! Escape, Ctrl+A, Ctrl+G). Text fields briefly activate the scene itself instead.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetMessageW,
    GetWindowThreadProcessId, RegisterClassW, SetForegroundWindow, SetLayeredWindowAttributes,
    ShowWindow, TranslateMessage, LWA_ALPHA, MSG, SW_SHOWNOACTIVATE, WM_KEYDOWN,
    WM_SYSKEYDOWN, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::win;

type KeyCallback = Box<dyn Fn(u32, bool, bool, bool) + Send + Sync>;

static CALLBACK: OnceLock<KeyCallback> = OnceLock::new();
static SINK: AtomicIsize = AtomicIsize::new(0);

/// Keys the scene's `onKey` understands. Everything else is left to the default window proc.
fn is_forwarded_key(vk: u32) -> bool {
    matches!(vk, 0x0D | 0x1B | 0x71 | 0x74 | 0x2E | 0x41 | 0x47)
}

unsafe extern "system" fn sink_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN) {
        let vk = wparam.0 as u32;
        if is_forwarded_key(vk) {
            unsafe {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                if let Some(cb) = CALLBACK.get() {
                    cb(vk, ctrl, shift, alt);
                }
            }
            return LRESULT(0);
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Creates the proxy window on its own message-loop thread. Returns false when Windows refuses.
pub fn spawn<F>(on_key: F) -> bool
where
    F: Fn(u32, bool, bool, bool) + Send + Sync + 'static,
{
    if CALLBACK.set(Box::new(on_key)).is_err() {
        return false;
    }
    std::thread::Builder::new()
        .name("dz-keys".into())
        .spawn(|| {
            let class: Vec<u16> = "DeskZenKeySink".encode_utf16().chain(Some(0)).collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(sink_proc),
                hInstance: HINSTANCE(unsafe { GetModuleHandleW(None) }.map(|m| m.0).unwrap_or(std::ptr::null_mut())),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            if unsafe { RegisterClassW(&wc) } == 0 {
                eprintln!("keys: RegisterClass failed: {}", windows::core::Error::from_thread());
                return;
            }
            let hwnd = match unsafe {
                CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                    PCWSTR(class.as_ptr()),
                    PCWSTR::null(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    None,
                    None,
                )
            } {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("keys: CreateWindowEx failed: {e}");
                    return;
                }
            };
            // Fully transparent: the window exists only to hold the foreground and catch keys.
            unsafe {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            SINK.store(hwnd.0 as isize, Ordering::SeqCst);
            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                let _ = unsafe { TranslateMessage(&msg) };
                unsafe { DispatchMessageW(&msg) };
            }
            SINK.store(0, Ordering::SeqCst);
        })
        .is_ok()
}

/// Whether the proxy window is up.
pub fn ready() -> bool {
    SINK.load(Ordering::SeqCst) != 0
}

/// Gives keyboard focus to the proxy, so keys reach the scene without the scene itself
/// becoming the foreground (full-monitor) window.
pub fn focus() -> bool {
    let raw = SINK.load(Ordering::SeqCst);
    if raw == 0 {
        return false;
    }
    activate(HWND(raw as *mut _));
    true
}

/// Brings `hwnd` to the foreground even though the calling thread is not the foreground thread.
pub fn activate(hwnd: HWND) {
    if !win::is_window(hwnd) {
        return;
    }
    unsafe {
        let cur = GetCurrentThreadId();
        let fg = GetForegroundWindow();
        let fg_tid = if win::is_window(fg) {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let mut attached = false;
        if fg_tid != 0 && fg_tid != cur {
            let _ = AttachThreadInput(cur, fg_tid, true);
            attached = true;
        }
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(cur, fg_tid, false);
        }
    }
}
