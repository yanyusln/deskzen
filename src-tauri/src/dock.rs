//! Dock window behaviour: geometry, click-through outside the visible shape, no focus steal.
//!
//! The Win32 window is resized ONLY when a discrete state changes (settings popover / category
//! drawer opens or closes). The hover peek ↔ capsule morph NEVER resizes the window: the rect
//! stays at the full capsule size plus a small permanent margin, and the SVG cloth morphs
//! inside it on a single `requestAnimationFrame` clock in `Dock.svelte`.
//!
//! Previously the Rust side animated `SetWindowPos` every 12 ms with its own clock. WebView2
//! repaints one frame behind the Win32 resize, so the moving bottom edge sliced the cloth's
//! bell into a flat horizontal line and produced visible jitter. A fixed rect removes both
//! the two-clock desync and the per-frame resize entirely.
//!
//! WebView2 creates a full-window child HWND, and `SetWindowRgn` on the parent does not clip
//! that child. So the only way to keep the margin and rounded corners click-through is
//! `WS_EX_TRANSPARENT`, toggled by the pointer-in-hit-region loop below. `WS_EX_NOACTIVATE`
//! stays on the window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use tauri::{Emitter, Manager};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowRect, SetWindowLongPtrW, SetWindowPos,
    WindowFromPoint, GWL_EXSTYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WINDOW_EX_STYLE, WS_EX_NOACTIVATE,
    WS_EX_TRANSPARENT,
};

use crate::app_windows;
use dz_shell::{desktop, win};

/// A solid rectangle of the dock, in physical pixels relative to the dock window's top-left.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

static HIT_REGIONS: Mutex<Vec<Rect>> = Mutex::new(Vec::new());
static EXPANDED: AtomicBool = AtomicBool::new(false);
static PEEK_SENT: AtomicBool = AtomicBool::new(false);
/// True while the user is interacting with DeskZen (pointer on the dock or a panel open).
/// The anchor thread reads this so it does not pull the dock back into the desktop band.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether DeskZen currently has the user's interaction, and therefore sits above normal
/// application windows instead of in the desktop band.
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// Permanent slack around the cloth (CSS px). WebView2 paints a frame behind `SetWindowPos`,
/// so the rect is slightly larger than the cloth to keep its rounded corners intact. Clicks in
/// this margin still fall through via `HIT_REGIONS`.
pub const PAD_X: f64 = 20.0;
pub const PAD_Y: f64 = 8.0;

/// The bar window never changes size between the resting bell and the expanded capsule.
const CAPSULE_W: f64 = 372.0;
const CAPSULE_H: f64 = 52.0;
const PANEL_GAP: f64 = 8.0;
const SETTINGS_H: f64 = 330.0;
const DRAWER_W: f64 = 760.0;
const DRAWER_H: f64 = 460.0;

/// Initial / resting / hover-expanded geometry, flush with the screen top.
pub fn bar_width() -> f64 {
    CAPSULE_W + PAD_X
}

pub fn bar_height() -> f64 {
    CAPSULE_H + PAD_Y
}

#[derive(Clone, Copy)]
struct Frame {
    scale: f64,
    screen_w: i32,
    origin_x: i32,
    origin_y: i32,
}

fn apply_geometry(hwnd: HWND, frame: Frame, w: f64, h: f64, top: f64) {
    let pw = (w * frame.scale).round() as i32;
    let ph = (h * frame.scale).round() as i32;
    let x = frame.origin_x + (frame.screen_w - pw) / 2;
    let y = frame.origin_y + (top * frame.scale).round() as i32;
    let mut rc = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut rc);
        if rc.right - rc.left == pw && rc.bottom - rc.top == ph && rc.left == x && rc.top == y {
            return;
        }
        let _ = SetWindowPos(hwnd, None, x, y, pw, ph, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Called by the dock frontend whenever the shape is laid out or a panel opens/closes.
#[tauri::command]
pub fn dock_set_hit_regions(regions: Vec<Rect>) {
    *HIT_REGIONS.lock().unwrap() = regions;
}

/// Resize only for discrete panel/drawer states; peek ↔ capsule keeps the exact same rect.
#[tauri::command]
pub fn dock_set_expanded(
    app: tauri::AppHandle,
    expanded: bool,
    panel: bool,
    drawer: bool,
) -> Result<(), String> {
    EXPANDED.store(expanded, Ordering::SeqCst);
    let win = app
        .get_webview_window(app_windows::DOCK)
        .ok_or("dock window missing")?;
    let monitor = app
        .primary_monitor()
        .map_err(|e| e.to_string())?
        .ok_or("no primary monitor")?;
    let frame = Frame {
        scale: monitor.scale_factor(),
        screen_w: monitor.size().width as i32,
        origin_x: monitor.position().x,
        origin_y: monitor.position().y,
    };

    let (w, h, top) = if !expanded || (!panel && !drawer) {
        (bar_width(), bar_height(), 0.0)
    } else if drawer {
        (DRAWER_W, CAPSULE_H + PANEL_GAP + DRAWER_H, 0.0)
    } else {
        (CAPSULE_W, CAPSULE_H + PANEL_GAP + SETTINGS_H, 0.0)
    };
    let hwnd = app_windows::raw(&win);
    // Acrylic would tint the whole rectangular window and destroy the cloth illusion.
    win.set_effects(None).map_err(|e| e.to_string())?;
    apply_geometry(hwnd, frame, w, h, top);
    log::debug!("dock expanded={expanded} panel={panel} drawer={drawer} -> {w:.0}x{h:.0}");
    Ok(())
}

/// Legacy entry kept for the settings popover; `dock_set_expanded` supersedes it.
#[tauri::command]
pub fn dock_set_panel(app: tauri::AppHandle, open: bool) -> Result<(), String> {
    dock_set_expanded(app, true, open, false)
}

pub fn spawn(app: tauri::AppHandle, hwnd_raw: isize, scene_raw: isize) {
    let spawn_result = std::thread::Builder::new()
        .name("dz-dock-hit".into())
        .spawn(move || run(app, HWND(hwnd_raw as *mut _), HWND(scene_raw as *mut _)));
    if let Err(e) = spawn_result {
        log::error!("dock hit thread: {e}");
    }
}

/// True when the click lands on a real application window, excluding our own windows,
/// native Shell menus (`#32768`) and Explorer's desktop surface. Right-clicking a dock icon
/// opens a native menu that sits outside the dock rect; treating that click as "focus left"
/// would collapse the drawer in the middle of the user's operation.
fn is_other_app_at(pt: POINT) -> bool {
    let target = unsafe { WindowFromPoint(pt) };
    if target.0.is_null() || !win::is_window(target) {
        return false;
    }
    let root = win::root_ancestor(target);
    if win::pid(root) == std::process::id()
        || win::ex_style(root).contains(WS_EX_NOACTIVATE)
        || win::is_shell_window(root)
        || win::class_name(root).starts_with('#')
    {
        return false;
    }
    true
}

fn run(app: tauri::AppHandle, hwnd: HWND, scene: HWND) {
    // Start click-through: until the frontend reports the peek shape, nothing blocks the desktop.
    let mut transparent = true;
    let mut active = false;
    let mut fg_at_activate = HWND(std::ptr::null_mut());
    let mut button_down = false;
    let mut focus_elsewhere = false;
    apply(hwnd, true);
    let flags = desktop::zorder_flags();
    loop {
        let mut pt = POINT::default();
        let mut wr = RECT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = GetWindowRect(hwnd, &mut wr);
        }
        let inside = pt.x >= wr.left && pt.x < wr.right && pt.y >= wr.top && pt.y < wr.bottom;
        let x = f64::from(pt.x - wr.left);
        let y = f64::from(pt.y - wr.top);
        let hit = inside
            && HIT_REGIONS
                .lock()
                .unwrap()
                .iter()
                .any(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h);

        // The window is click-through outside the shape, so WebView never sees pointerenter
        // on the resting bell. Tell the frontend once when the pointer enters it.
        if hit && !EXPANDED.load(Ordering::SeqCst) && !PEEK_SENT.swap(true, Ordering::SeqCst) {
            let _ = app.emit("dock-peek-enter", ());
        } else if !hit {
            PEEK_SENT.store(false, Ordering::SeqCst);
            if !transparent {
                let _ = app.emit("dock-pointer-out", ());
            }
        }
        let want_transparent = !hit;
        if want_transparent != transparent {
            transparent = want_transparent;
            apply(hwnd, transparent);
        }

        // Detect a real click on another application (a click on the already-foreground app
        // behind an open drawer does not necessarily change GetForegroundWindow). Native
        // Shell menus, our own windows and Explorer's desktop are excluded.
        let now_down = unsafe {
            GetAsyncKeyState(VK_LBUTTON.0.into()) < 0 || GetAsyncKeyState(VK_RBUTTON.0.into()) < 0
        };
        let outside_click = now_down && !button_down && !inside && is_other_app_at(pt);
        button_down = now_down;

        // Detect the foreground app changing while DeskZen is active. DeskZen has
        // WS_EX_NOACTIVATE, so simply comparing the foreground process against ours would
        // always say "unfocused".
        let fg = unsafe { GetForegroundWindow() };
        let fg_is_other_app = !fg.0.is_null()
            && win::is_window(fg)
            && win::pid(fg) != std::process::id()
            && !win::ex_style(fg).contains(WS_EX_NOACTIVATE)
            && !win::is_shell_window(fg)
            && !win::class_name(fg).starts_with('#');
        let focus_changed = active && fg_is_other_app && fg != fg_at_activate;

        // Never collapse the drawer on "focus loss" alone: right-clicking a category, using
        // a native context menu, or launching a shortcut is not proof that the user is done
        // with DeskZen. Only drop the dock back into the desktop band when the pointer has
        // left and the user actually clicked/activated another application, so it never
        // covers that app. The panel stays open and comes straight back when the pointer
        // returns to the dock.
        if outside_click || focus_changed {
            if focus_changed {
                log::debug!("dock focus moved to other app: {:#x} -> {:#x}", fg_at_activate.0 as usize, fg.0 as usize);
            }
            focus_elsewhere = true;
        }
        if hit && focus_elsewhere {
            focus_elsewhere = false;
            fg_at_activate = fg;
        }
        let want_active = (hit || EXPANDED.load(Ordering::SeqCst))
            && !crate::power::fullscreen()
            && !(focus_elsewhere && !hit);
        if want_active != active {
            if !active && want_active {
                fg_at_activate = fg;
                log::debug!("dock activated with fg={:#x} class={}", fg.0 as usize, win::class_name(fg));
            }
            active = want_active;
            ACTIVE.store(active, Ordering::SeqCst);
            let action = if active {
                desktop::raise_dock(scene, hwnd, flags)
            } else if let Some(host) = desktop::resolve_icon_host() {
                desktop::seat_dock(scene, hwnd, host, flags)
            } else {
                desktop::AnchorAction::NoHost
            };
            log::debug!("dock active={active} -> {action:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn apply(hwnd: HWND, transparent: bool) {
    if hwnd.0.is_null() {
        return;
    }
    let current = dz_shell::win::ex_style(hwnd);
    let next: WINDOW_EX_STYLE = if transparent {
        current | WS_EX_TRANSPARENT
    } else {
        current & !WS_EX_TRANSPARENT
    };
    unsafe {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next.0 as isize);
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
