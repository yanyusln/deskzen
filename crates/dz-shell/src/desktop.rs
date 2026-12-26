//! Explorer's desktop layer: which window hosts the desktop icons, and how a window of ours
//! stays right above it.
//!
//! Two generations of Explorer exist in the wild (Microsoft's statement is quoted in
//! https://github.com/lively-community/lively/issues/2074):
//!
//! * **Modern** (Windows 11 24H2+): `Progman` is created with `WS_EX_NOREDIRECTIONBITMAP` and
//!   `SHELLDLL_DefView` is a layered child that lives under `Progman` for good.
//! * **Legacy** (earlier): once the wallpaper layer is raised, `SHELLDLL_DefView` moves into a
//!   top-level `WorkerW` of Explorer's.
//!
//! Nothing here reparents a window into Explorer's process. A window that is made a child of
//! `WorkerW` loses keyboard focus semantics and is destroyed whenever Explorer rebuilds that
//! window; a normal top-level window that is merely *placed* right above the icon host keeps
//! its own message loop and survives both. The approach follows PecoFence's `desktop.rs`
//! (Apache-2.0, https://github.com/DayuanJiang/PecoFence).

use std::time::Duration;

use windows::core::{BOOL, HRESULT};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, SetWindowPos, EnumChildWindows, GetShellWindow, HWND_BOTTOM,
    HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, SET_WINDOW_POS_FLAGS, SMTO_ABORTIFHUNG, SWP_ASYNCWINDOWPOS,
    SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOMOVE, SWP_NOSIZE, WM_COMMAND,
};

use crate::win;

/// How often the anchor re-checks the z-order. Explorer does not announce most of its changes.
pub const ANCHOR_POLL: Duration = Duration::from_millis(250);

const PROGMAN: &str = "Progman";
const WORKERW: &str = "WorkerW";
const DEF_VIEW: &str = "SHELLDLL_DefView";

/// A pure z-order move: neither activates the window nor touches its owner's place.
pub fn zorder_flags() -> SET_WINDOW_POS_FLAGS {
    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING
}

/// The same, posted to the window's own thread so a busy UI thread cannot block the caller.
pub fn zorder_flags_async() -> SET_WINDOW_POS_FLAGS {
    zorder_flags() | SWP_ASYNCWINDOWPOS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    /// Windows 11 24H2 and later.
    Modern,
    /// Everything before it.
    Legacy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    /// The icon view lives under `Progman` (24H2+, and earlier right after sign-in).
    Progman,
    /// A top-level `WorkerW` of Explorer's contains the icon view.
    WorkerW,
}

/// The top-level Explorer window that owns the desktop icon view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconHost {
    pub host: HWND,
    pub def_view: HWND,
    pub kind: HostKind,
}

/// The Program Manager window: the root of Explorer's desktop.
pub fn shell_window() -> HWND {
    unsafe { GetShellWindow() }
}

/// Detected by capability, never by version number.
pub fn detect_generation() -> Generation {
    if win::has_no_redirection_bitmap(shell_window()) {
        Generation::Modern
    } else {
        Generation::Legacy
    }
}

/// Finds the window that hosts the desktop icons, or `None` when Explorer is not running.
pub fn resolve_icon_host() -> Option<IconHost> {
    let progman = shell_window();
    if !win::is_window(progman) || win::class_name(progman) != PROGMAN {
        return None;
    }
    let def_view = win::find_child(progman, DEF_VIEW);
    if win::is_window(def_view) {
        return Some(IconHost { host: progman, def_view, kind: HostKind::Progman });
    }
    let explorer_pid = win::pid(progman);
    for hwnd in win::top_level_windows() {
        if win::class_name(hwnd) != WORKERW || win::pid(hwnd) != explorer_pid {
            continue;
        }
        let def_view = win::find_child(hwnd, DEF_VIEW);
        if win::is_window(def_view) {
            return Some(IconHost { host: hwnd, def_view, kind: HostKind::WorkerW });
        }
    }
    None
}

/// The lowest window above `host` that paints a surface, skipping `self_hwnd`. Null when
/// nothing visible is above `host`.
fn surface_above(host: HWND, self_hwnd: HWND) -> HWND {
    let mut w = win::above(host);
    while win::is_window(w) && w != self_hwnd && !win::has_visible_surface(w) {
        w = win::above(w);
    }
    w
}

/// True when `host` sits above `hwnd` in the z-order, i.e. Explorer raised the desktop over
/// our window ("Show desktop" on current Windows does this instead of minimizing).
pub fn host_is_above(host: HWND, hwnd: HWND) -> bool {
    let mut w = win::below(host);
    while win::is_window(w) {
        if w == hwnd {
            return true;
        }
        w = win::below(w);
    }
    false
}

/// Places `hwnd` directly **below** `insert_after` in the z-order (the list runs top to bottom).
/// The parameter name is Windows' own and reads backwards: `SetWindowPos(A, B, ...)` puts A
/// right after B, i.e. underneath it. So "A above B" is `set_zorder(A, above(B), ...)`, not
/// `set_zorder(A, B, ...)`.
fn set_zorder(hwnd: HWND, insert_after: HWND, flags: SET_WINDOW_POS_FLAGS) -> windows::core::Result<()> {
    unsafe { SetWindowPos(hwnd, Some(insert_after), 0, 0, 0, 0, flags) }
}

/// Puts `hwnd` directly above `host`. Other desktop-layer tools' windows that happen to sit
/// there end up above ours, so they never end up hidden behind it.
pub fn insert_above(hwnd: HWND, host: HWND, flags: SET_WINDOW_POS_FLAGS) -> windows::core::Result<()> {
    if surface_above(host, hwnd) == hwnd {
        return Ok(());
    }
    let above = surface_above(host, hwnd);
    // Nothing above the host: the top of our band. Inserting after a topmost window while the
    // host is not topmost would silently make `hwnd` topmost (the taskbar is the window right
    // above the desktop when no app is open).
    let insert_after = if !win::is_window(above) || (win::is_topmost(above) && !win::is_topmost(host)) {
        if win::is_topmost(hwnd) && !win::is_topmost(host) { HWND_NOTOPMOST } else { HWND_TOP }
    } else {
        above
    };
    let denied = HRESULT::from_win32(windows::Win32::Foundation::ERROR_ACCESS_DENIED.0);
    match set_zorder(hwnd, insert_after, flags) {
        Err(e) if e.code() == denied => {
            // UIPI refuses to place a window below an elevated one. Go to the very bottom,
            // then let Explorer's own thread put the host back under us.
            set_zorder(hwnd, HWND_BOTTOM, flags)?;
            set_zorder(host, HWND_BOTTOM, zorder_flags_async())?;
            Ok(())
        }
        other => other,
    }
}

/// Moves `hwnd` into the topmost band, below every other visible topmost window (the taskbar
/// stays above it), without activating it.
pub fn enter_topmost_band_bottom(hwnd: HWND, flags: SET_WINDOW_POS_FLAGS) -> windows::core::Result<()> {
    let last_topmost = win::top_level_windows()
        .into_iter()
        .filter(|&w| w != hwnd && win::is_topmost(w) && win::has_visible_surface(w))
        .last();
    set_zorder(hwnd, HWND_TOPMOST, flags)?;
    match last_topmost {
        Some(w) => set_zorder(hwnd, w, flags),
        None => Ok(()),
    }
}

/// Leaves the topmost band, landing at the top of the normal band.
pub fn leave_topmost_band(hwnd: HWND, flags: SET_WINDOW_POS_FLAGS) -> windows::core::Result<()> {
    set_zorder(hwnd, HWND_NOTOPMOST, flags)
}

/// What the last [`anchor`] call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorAction {
    /// Already in place.
    Unchanged,
    MovedAboveHost,
    /// The desktop was raised (Show desktop): now floating in the topmost band.
    Raised,
    /// Show desktop ended: back in the normal band, above the host.
    Lowered,
    /// Explorer's desktop window could not be found.
    NoHost,
}

/// Keeps `hwnd` glued to the top of Explorer's desktop window. Call it after every event that
/// might reorder windows and from a slow poll; it only acts when the window is out of place.
pub fn anchor(hwnd: HWND, host: IconHost, flags: SET_WINDOW_POS_FLAGS) -> AnchorAction {
    if !win::is_window(hwnd) {
        return AnchorAction::NoHost;
    }
    if host_is_above(host.host, hwnd) {
        if win::is_topmost(hwnd) {
            return AnchorAction::Unchanged;
        }
        return if enter_topmost_band_bottom(hwnd, flags).is_ok() {
            AnchorAction::Raised
        } else {
            AnchorAction::Unchanged
        };
    }
    if win::is_topmost(hwnd) {
        let _ = leave_topmost_band(hwnd, flags);
        let _ = insert_above(hwnd, host.host, flags);
        return AnchorAction::Lowered;
    }
    if surface_above(host.host, hwnd) == hwnd {
        return AnchorAction::Unchanged;
    }
    if insert_above(hwnd, host.host, flags).is_ok() {
        AnchorAction::MovedAboveHost
    } else {
        AnchorAction::Unchanged
    }
}

/// First visible-surface window above `hwnd` in the z-order (null when there is none).
pub fn first_visible_above(hwnd: HWND) -> HWND {
    let mut w = win::above(hwnd);
    while win::is_window(w) && !win::has_visible_surface(w) {
        w = win::above(w);
    }
    w
}

/// Raises ONLY `dock` into the topmost band (below the taskbar and other always-on-top
/// windows, above normal application windows) while the user interacts with DeskZen's dock.
/// The full-screen `scene` (desktop icons) stays in the desktop band: desktop shortcuts must
/// never float over an application window just because the top dock is being used.
pub fn raise_dock(scene: HWND, dock: HWND, flags: SET_WINDOW_POS_FLAGS) -> AnchorAction {
    if !win::is_window(scene) || !win::is_window(dock) {
        return AnchorAction::NoHost;
    }
    let mut changed = false;
    if !win::is_topmost(dock) && enter_topmost_band_bottom(dock, flags).is_ok() {
        changed = true;
    }
    // Exception: Show Desktop already lifted the scene into the topmost band, so keep the
    // dock directly above it instead of letting our own desktop icons bury the dock.
    if win::is_topmost(scene) && win::above(scene) != dock {
        let above = win::above(scene);
        let target = if win::is_window(above) && win::is_topmost(above) {
            above
        } else {
            HWND_TOPMOST
        };
        if set_zorder(dock, target, flags).is_ok() {
            changed = true;
        }
    }
    if changed { AnchorAction::Raised } else { AnchorAction::Unchanged }
}

/// "Show desktop" lifted the desktop band: raise both `scene` and `dock` into the bottom of
/// the topmost band, with the dock directly above the scene.
fn raise_pair(scene: HWND, dock: HWND, flags: SET_WINDOW_POS_FLAGS) -> AnchorAction {
    let mut changed = false;
    if !win::is_topmost(scene) && enter_topmost_band_bottom(scene, flags).is_ok() {
        changed = true;
    }
    if !win::is_topmost(dock) && enter_topmost_band_bottom(dock, flags).is_ok() {
        changed = true;
    }
    // Sit directly above the scene inside the topmost band. `set_zorder` inserts BELOW
    // its reference, so reference the topmost window currently right above the scene;
    // when the scene is the top of the band, the dock goes on top as topmost.
    if win::above(scene) != dock {
        let above = win::above(scene);
        let target = if win::is_window(above) && win::is_topmost(above) {
            above
        } else {
            HWND_TOPMOST
        };
        if set_zorder(dock, target, flags).is_ok() {
            changed = true;
        }
    }
    if changed { AnchorAction::Raised } else { AnchorAction::Unchanged }
}

/// Keeps `dock` in the desktop band directly above `scene`: above our scene, below every
/// normal application window. The dock is never topmost on its own; when Show Desktop raises
/// the desktop band, both windows enter the bottom of the topmost band in the same order.
pub fn seat_dock(scene: HWND, dock: HWND, host: IconHost, flags: SET_WINDOW_POS_FLAGS) -> AnchorAction {
    if !win::is_window(scene) || !win::is_window(dock) {
        return AnchorAction::NoHost;
    }
    let raised = win::is_topmost(scene) || host_is_above(host.host, scene);
    if raised {
        return raise_pair(scene, dock, flags);
    }
    let mut changed = false;
    if win::is_topmost(dock) {
        let _ = leave_topmost_band(dock, flags);
        changed = true;
    }
    // In the normal band: place the dock directly above the scene, still below every app
    // window. Written against the window currently above the scene because `set_zorder`
    // inserts below its reference (the old `set_zorder(dock, scene)` put the dock UNDER the
    // scene, so the full-screen scene swallowed every hover/click aimed at the dock).
    // Here the scene is not topmost (otherwise `raised` above), so sitting below the window
    // directly above it never drags the dock into the topmost band.
    if win::above(scene) != dock {
        let above = win::above(scene);
        let target = if win::is_window(above) && !win::is_topmost(above) {
            above
        } else {
            HWND_TOP
        };
        if set_zorder(dock, target, flags).is_ok() {
            changed = true;
        }
    }
    if changed {
        AnchorAction::MovedAboveHost
    } else {
        AnchorAction::Unchanged
    }
}

/// Sends Explorer the command behind its own "View > Show desktop icons" menu entry. It goes
/// to the desktop view itself, as Explorer's own menu sends it. This is a toggle: read
/// [`crate::shell_icons::hidden`] first. False when Explorer did not answer.
pub fn toggle_desktop_icons(host: IconHost) -> bool {
    const SFVIDM_TOGGLE_DESKTOP_ICONS: usize = 0x7402;
    let target = if win::is_window(host.def_view) { host.def_view } else { host.host };
    if !win::is_window(target) {
        return false;
    }
    let mut result = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            target,
            WM_COMMAND,
            windows::Win32::Foundation::WPARAM(SFVIDM_TOGGLE_DESKTOP_ICONS),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            1000,
            Some(&mut result),
        )
    };
    sent.0 != 0
}

/// A textual dump of Explorer's desktop windows, for logs and `dz-tool probe`.
pub fn describe_desktop() -> Vec<String> {
    let mut out = Vec::new();
    out.push(format!("generation={:?}", detect_generation()));
    match resolve_icon_host() {
        Some(h) => out.push(format!(
            "icon_host kind={:?} host={:#x} class={} ex={:#x} def_view={:#x}",
            h.kind,
            h.host.0 as usize,
            win::class_name(h.host),
            win::ex_style(h.host).0,
            h.def_view.0 as usize,
        )),
        None => out.push("icon_host none".into()),
    }
    for (i, w) in win::top_level_windows().iter().enumerate() {
        if win::is_shell_window(*w) {
            out.push(format!(
                "z#{i} {:#x} {} pid={} vis={} rect={:?} ex={:#x}",
                w.0 as usize,
                win::class_name(*w),
                win::pid(*w),
                win::is_visible(*w),
                win::rect(*w).map(|r| (r.left, r.top, r.right, r.bottom)),
                win::ex_style(*w).0,
            ));
        }
    }
    out
}

/// One line per direct child of `parent`, for `dz-tool probe`.
pub fn child_summary(parent: HWND) -> Vec<String> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<String>) };
        out.push(format!(
            "  {:#x} {} vis={} ex={:#x} rect={:?}",
            hwnd.0 as usize,
            win::class_name(hwnd),
            win::is_visible(hwnd),
            win::ex_style(hwnd).0,
            win::rect(hwnd).map(|r| (r.left, r.top, r.right, r.bottom)),
        ));
        true.into()
    }
    let mut out = Vec::new();
    unsafe {
        let _ = EnumChildWindows(Some(parent), Some(collect), LPARAM(&mut out as *mut Vec<String> as isize));
    }
    out
}
