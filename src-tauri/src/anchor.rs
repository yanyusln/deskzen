//! Keeps the scene window glued to the top of Explorer's desktop window, and the dock tucked
//! right above the scene inside the same desktop band.
//!
//! Explorer reorders its windows without telling anyone: "Show desktop" raises the desktop
//! over every normal window, an Explorer restart builds a new Program Manager, a theme or
//! wallpaper change rebuilds the wallpaper layer. A slow poll is the only reliable trigger;
//! the check itself is a few `GetWindow` calls.
//!
//! The dock is NOT always-on-top: it sits directly above our scene and below every normal
//! window, so it never covers an application or game while the user works in it. Two things
//! lift it into the topmost band: "Show desktop", or the user interacting with DeskZen itself
//! (pointer in the top summon strip / dock expanded / drawer or settings open — see `dock::is_active`).
//! That gives the normal PC rule: while focus is on DeskZen, DeskZen is above other windows;
//! once focus leaves, it drops back to the desktop band.

use dz_shell::desktop::{self, AnchorAction};
use dz_shell::win;
use windows::Win32::Foundation::HWND;

pub fn spawn(scene_raw: isize, dock_raw: isize) {
    let spawn_result = std::thread::Builder::new()
        .name("dz-anchor".into())
        .spawn(move || run(HWND(scene_raw as *mut _), HWND(dock_raw as *mut _)));
    if let Err(e) = spawn_result {
        log::error!("anchor thread: {e}");
    }
}

/// Place both windows once, synchronously, before they are first shown.
pub fn place_now(scene: HWND, dock: HWND) {
    if let Some(host) = desktop::resolve_icon_host() {
        let flags = desktop::zorder_flags();
        let action = desktop::anchor(scene, host, flags);
        let dock_action = desktop::seat_dock(scene, dock, host, flags);
        log::info!("anchor: {action:?} dock: {dock_action:?}");
    }
}

fn run(scene: HWND, dock: HWND) {
    let mut last: Option<(AnchorAction, AnchorAction, bool, bool)> = None;
    loop {
        // M4: a full-screen foreground app owns the screen; don't fight the avoidance logic
        // by re-anchoring our windows while it is up.
        if crate::power::fullscreen() {
            std::thread::sleep(desktop::ANCHOR_POLL);
            continue;
        }
        let mut action = AnchorAction::NoHost;
        let mut dock_action = AnchorAction::NoHost;
        if let Some(host) = desktop::resolve_icon_host() {
            // Synchronous on purpose: with SWP_ASYNCWINDOWPOS the posted re-order was not
            // applied in practice (the dock stayed buried under the scene), so the poll kept
            // reporting MovedAboveHost without the z-order ever changing.
            let flags = desktop::zorder_flags();
            action = desktop::anchor(scene, host, flags);
            dock_action = if crate::dock::is_active() {
                desktop::raise_dock(scene, dock, flags)
            } else {
                desktop::seat_dock(scene, dock, host, flags)
            };
        }
        let scene_top = win::is_topmost(scene);
        let dock_top = win::is_topmost(dock);
        if last != Some((action, dock_action, scene_top, dock_top)) {
            log::info!("anchor: {action:?} dock: {dock_action:?} topmost={scene_top}/{dock_top}");
            last = Some((action, dock_action, scene_top, dock_top));
        }
        std::thread::sleep(desktop::ANCHOR_POLL);
    }
}
