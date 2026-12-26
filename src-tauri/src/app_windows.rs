//! DeskZen's two windows.
//!
//! * **scene**: one per primary monitor, full-screen and transparent, holding the icon grid,
//!   the clock, the selection rectangle, context menus, the action bar and toasts. It stays
//!   right above Explorer's desktop window (see `anchor`), so it sits below every app.
//! * **dock**: a small always-on-top window at the top centre holding the icon bar and, when
//!   open, the category panel and the settings popover.
//!
//! Both are created hidden, sized and placed with Win32, and only then shown without taking
//! the foreground, so the scene never flashes on top of the user's windows.

use std::sync::atomic::{AtomicIsize, Ordering};

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE,
    SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, WINDOW_EX_STYLE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use crate::{anchor, dock};

pub const SCENE: &str = "scene";
pub const DOCK: &str = "dock";

/// The dock window keeps a fixed rect for both resting and hover-expanded states (the capsule
/// size plus a small margin), centred on the monitor; `dock_set_expanded` only resizes for a
/// discrete panel/drawer. WebView2 creates a full-window child HWND that `SetWindowRgn` cannot
/// clip, so everything outside the current hit regions is kept click-through with
/// `WS_EX_TRANSPARENT` instead of by shrinking the window every animation frame.

/// Win32 handle in the `windows` crate version `dz-shell` was built against.
pub fn raw(window: &tauri::WebviewWindow) -> HWND {
    match window.hwnd() {
        // Both crate versions wrap the same `*mut c_void`.
        Ok(h) => HWND(h.0),
        Err(e) => {
            log::error!("hwnd of {}: {e}", window.label());
            HWND(std::ptr::null_mut())
        }
    }
}

fn set_ex_style(hwnd: HWND, add: WINDOW_EX_STYLE, remove: WINDOW_EX_STYLE) {
    if hwnd.0.is_null() {
        return;
    }
    let current = dz_shell::win::ex_style(hwnd);
    let next = (current | add) & !remove;
    unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next.0 as isize) };
    // The frame buffer caches the old style until the window is told to re-read it.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
        );
    }
}

fn place(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

fn show_no_activate(hwnd: HWND) {
    if !hwnd.0.is_null() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

/// WebView2 arguments shared by both windows. On some machines (including this development
/// box, Windows 11 26300) the WebView2 renderer sandbox prevents the renderer from starting,
/// so `CreateCoreWebView2Controller` never completes. `DESKZEN_WEBVIEW_NO_SANDBOX=1` opts into
/// `--no-sandbox` for diagnosis; production leaves the sandbox on.
fn browser_args() -> String {
    let mut args = String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection");
    if std::env::var("DESKZEN_WEBVIEW_NO_SANDBOX").as_deref() == Ok("1") {
        args.push_str(" --no-sandbox");
    }
    if let Ok(port) = std::env::var("DESKZEN_CDP_PORT") {
        args.push_str(&format!(" --remote-debugging-port={port}"));
    }
    args
}

pub fn create_scene(app: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    log::info!("scene: building window");
    let window = WebviewWindowBuilder::new(
        app,
        SCENE,
        WebviewUrl::App("index.html?window=scene".into()),
    )
    .title("DeskZen")
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .skip_taskbar(true)
    .focused(false)
    .visible(false)
    .additional_browser_args(&browser_args())
    .build()?;
    log::info!("scene: window built");
    let hwnd = raw(&window);
    let no_monitor = || tauri::Error::Io(std::io::Error::other("no primary monitor"));
    let monitor = app.primary_monitor()?.ok_or_else(no_monitor)?;
    let size = monitor.size();
    let origin = monitor.position();
    place(hwnd, origin.x, origin.y, size.width as i32, size.height as i32);
    // No taskbar button, no Alt+Tab entry, and never "restored" onto the taskbar by Show desktop.
    // Also NOT activatable: activating this full-monitor window would make the foreground window
    // look like a full-screen app to tools such as Wallpaper Engine, which then pause the animated
    // wallpaper while the user is merely clicking desktop icons. Keyboard shortcuts are routed
    // through a tiny 1x1 proxy window (`keys`) instead, and only text editing activates the scene
    // temporarily (see `scene_set_editing`).
    set_ex_style(
        hwnd,
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        WS_EX_APPWINDOW,
    );

    if let Some(host) = dz_shell::resolve_icon_host() {
        let action = dz_shell::desktop::anchor(hwnd, host, dz_shell::desktop::zorder_flags());
        log::info!("scene {:#x} placed above {:?} {:#x}: {:?}", hwnd.0 as usize, host.kind, host.host.0 as usize, action);
    } else {
        log::warn!("scene: Explorer's desktop window not found; window stays where it is");
    }
    show_no_activate(hwnd);
    Ok(window)
}

pub fn create_dock(app: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let window = WebviewWindowBuilder::new(app, DOCK, WebviewUrl::App("index.html?window=dock".into()))
        .title("DeskZen Dock")
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        // Deliberately NOT always-on-top: the dock lives in the desktop band above the scene
        // (see `anchor`), so an application or game window is never covered by it.
        .focused(false)
        .visible(false)
        .additional_browser_args(&browser_args())
        .build()?;
    let hwnd = raw(&window);
    let no_monitor = || tauri::Error::Io(std::io::Error::other("no primary monitor"));
    let monitor = app.primary_monitor()?.ok_or_else(no_monitor)?;
    let scale = monitor.scale_factor();
    let size = monitor.size();
    let origin = monitor.position();
    let (w, h) = (
        (dock::bar_width() * scale) as i32,
        (dock::bar_height() * scale) as i32,
    );
    let x = origin.x + (size.width as i32 - w) / 2;
    let y = origin.y;
    place(hwnd, x, y, w, h);
    // Clicking the bar launches an app; it must not pull the keyboard away from the app being
    // worked in.
    set_ex_style(hwnd, WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_EX_APPWINDOW);
    // M3: the bar starts hidden, only the arch-shaped peek shows. Acrylic is deliberately
    // NEVER enabled on this window: it would tint the whole rectangle and destroy the cloth
    // illusion. The cloth and capsule are drawn entirely by CSS/SVG.
    let scene = app
        .get_webview_window(SCENE)
        .map(|w| raw(&w))
        .unwrap_or_else(|| HWND(std::ptr::null_mut()));
    anchor::place_now(scene, hwnd);
    show_no_activate(hwnd);
    anchor::spawn(scene.0 as isize, hwnd.0 as isize);
    dock::spawn(app.clone(), hwnd.0 as isize, scene.0 as isize);
    log::info!("dock {:#x} at ({x},{y}) {w}x{h} scale {scale}", hwnd.0 as usize);
    Ok(window)
}

/// Foreground window that owned the keyboard before an editor activated the scene.
static SCENE_PREV_FG: AtomicIsize = AtomicIsize::new(0);

/// Lets the scene take the foreground while an in-page text editor (rename / new item) is open,
/// then hands the keyboard back and restores `WS_EX_NOACTIVATE` when it closes.
///
/// Normal desktop clicks never activate the scene (that would make the full-monitor window the
/// foreground window and pause Wallpaper Engine); text editing needs real keyboard and IME
/// focus, so it briefly toggles the style instead.
pub fn scene_set_editing(app: &tauri::AppHandle, editing: bool) {
    let Some(win) = app.get_webview_window(SCENE) else {
        return;
    };
    let hwnd = raw(&win);
    if hwnd.0.is_null() {
        return;
    }
    if editing {
        let fg = unsafe { GetForegroundWindow() };
        if fg != hwnd {
            SCENE_PREV_FG.store(fg.0 as isize, Ordering::SeqCst);
        }
        set_ex_style(hwnd, WINDOW_EX_STYLE(0), WS_EX_NOACTIVATE);
        dz_shell::keys::activate(hwnd);
    } else {
        set_ex_style(hwnd, WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WINDOW_EX_STYLE(0));
        let prev = HWND(SCENE_PREV_FG.swap(0, Ordering::SeqCst) as *mut _);
        if !prev.0.is_null()
            && unsafe { GetForegroundWindow() } == hwnd
            && dz_shell::win::is_window(prev)
        {
            dz_shell::keys::activate(prev);
        }
    }
}
