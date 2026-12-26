//! M4 performance and full-screen avoidance.
//!
//! One slow thread watches two things:
//! * whether the foreground window is truly full-screen (a game, a presentation);
//! * whether our own windows are visible to the user at all (cloaked/minimized).
//!
//! On a change it emits `power-state` to both windows so CSS animations can be paused. While a
//! true full-screen app or game is in the foreground, both our windows are hidden outright:
//! even the desktop band must never be visible over a game (this also covers a leftover
//! Show-Desktop topmost state). They are seated back into the desktop band and revealed the
//! moment full-screen ends. All of the Win32 calls are cheap and the poll is 1 s.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{Emitter, Manager};
use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE};

use crate::app_windows;

/// The frontend receives this and toggles `.power-saving` on its root element.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct PowerState {
    /// Animations should be paused (our windows are hidden or a full-screen app is running).
    pub saving: bool,
    /// The foreground window covers its whole monitor.
    pub fullscreen: bool,
}

static FULLSCREEN: AtomicBool = AtomicBool::new(false);

/// Whether the foreground window is currently full-screen. Used by the anchor thread so it
/// does not fight the avoidance logic.
pub fn fullscreen() -> bool {
    FULLSCREEN.load(Ordering::SeqCst)
}

pub fn spawn(app: tauri::AppHandle) {
    let result = std::thread::Builder::new()
        .name("dz-power".into())
        .spawn(move || run(app));
    if let Err(e) = result {
        log::error!("power thread: {e}");
    }
}

fn run(app: tauri::AppHandle) {
    let mut last: Option<(bool, bool, bool)> = None;
    let mut hidden_for_fullscreen = false;
    loop {
        let fullscreen = dz_shell::power::foreground_fullscreen();
        FULLSCREEN.store(fullscreen, Ordering::SeqCst);
        let scene = app
            .get_webview_window(app_windows::SCENE)
            .map(|w| app_windows::raw(&w));
        let dock = app
            .get_webview_window(app_windows::DOCK)
            .map(|w| app_windows::raw(&w));

        if fullscreen && !hidden_for_fullscreen {
            if let Some(fg) = dz_shell::power::foreground_fullscreen_window() {
                log::info!(
                    "power: fullscreen foreground {:#x} class={} pid={} rect={:?}",
                    fg.0 as usize,
                    dz_shell::win::class_name(fg),
                    dz_shell::win::pid(fg),
                    dz_shell::win::rect(fg)
                );
            }
            for hwnd in [scene, dock].into_iter().flatten() {
                if !hwnd.0.is_null() {
                    unsafe { let _ = ShowWindow(hwnd, SW_HIDE); }
                }
            }
            hidden_for_fullscreen = true;
            log::info!("power: hidden for fullscreen");
        } else if !fullscreen && hidden_for_fullscreen {
            // Seat the pair back into the desktop band while still hidden, then reveal
            // without activation, so nothing flashes over the app for a single frame.
            if let (Some(scene), Some(dock)) = (scene, dock) {
                crate::anchor::place_now(scene, dock);
            }
            for hwnd in [scene, dock].into_iter().flatten() {
                if !hwnd.0.is_null() {
                    unsafe { let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE); }
                }
            }
            hidden_for_fullscreen = false;
            log::info!("power: restored after fullscreen");
        }

        let visible = !hidden_for_fullscreen
            && (scene
                .map(dz_shell::power::user_visible)
                .unwrap_or(false)
                || dock.map(dz_shell::power::user_visible).unwrap_or(false));
        let saving = !visible || fullscreen;

        if last != Some((saving, fullscreen, visible)) {
            log::info!("power: saving={saving} fullscreen={fullscreen} visible={visible}");
            let _ = app.emit("power-state", PowerState { saving, fullscreen });
            last = Some((saving, fullscreen, visible));
        }
        std::thread::sleep(Duration::from_millis(1000));
    }
}
