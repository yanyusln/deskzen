//! Native Windows desktop context menu bridge.
//!
//! DeskZen draws its own icon grid above Explorer's desktop, so the WebView consumes the
//! right-click. Two native menu paths are used:
//!
//! * **Item right-click**: build the real Shell `IContextMenu` from the item's absolute PIDL
//!   (via `SHGetDesktopFolder::GetUIObjectOf`) and track it with `TrackPopupMenuEx`. Explorer's
//!   hidden `SysListView32` HitTests `WM_CONTEXTMENU` against *its own* icon grid, which has a
//!   completely different layout from DeskZen's, so posting a menu message to Explorer always
//!   produced the desktop background menu. `IContextMenu` bypasses that HitTest entirely while
//!   preserving every native verb and shell extension (Open, Cut, Copy, Delete, Rename,
//!   Properties, third-party handlers) and acting on the real item.
//! * **Empty-space right-click**: post `WM_CONTEXTMENU` to Explorer's desktop view at the
//!   physical cursor position, so View/Sort/Refresh/New/Display settings stay authentic.
//!
//! The cursor position is always read with `GetCursorPos` (physical pixels). The WebView can
//! only report CSS pixels, which at 150% scaling placed the popup far up and to the left.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::core::{BOOL, Interface, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM,
    LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
    PROCESS_VM_WRITE,
};
use windows::Win32::UI::Controls::{
    LIST_VIEW_ITEM_STATE_FLAGS, LVIF_STATE, LVIF_TEXT, LVIS_FOCUSED, LVIS_SELECTED, LVITEMW,
    LVM_GETITEMCOUNT, LVM_GETITEMTEXTW, LVM_SETITEMSTATE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::{
    IContextMenu, IContextMenu2, IContextMenu3, SHGetDesktopFolder, CMINVOKECOMMANDINFO,
    CMF_CANRENAME, CMF_NORMAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, EnumWindows,
    GetClassNameW, GetCursorPos, GetMenuState, GetMenuItemCount, GetMenuItemID, GetMenuStringW,
    GetWindow, GetWindowRect, IsWindowVisible, PostMessageW, RegisterClassW, SendMessageW,
    TrackPopupMenuEx, GW_OWNER, MF_BYPOSITION, WM_CLOSE, WM_CONTEXTMENU, WM_DRAWITEM,
    WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_MENUSELECT, WS_EX_TOOLWINDOW, SetWindowPos,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WS_EX_TOPMOST, HWND_TOPMOST, WS_POPUP, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WNDCLASSW,
};

use crate::{desktop, win};

const REMOTE_BYTES: usize = 4096;
const TEXT_CAP: usize = 260;
const TEXT_OFFSET: usize = 256;
const EXPLORER_MENU_HOST: &str = "XamlExplorerHostIslandWindow_WASDK";

/// Generation of the most recently opened menu; invalidates older watcher threads.
static MENU_GEN: AtomicU64 = AtomicU64::new(0);

/// Close any Explorer desktop context menu currently on screen.
///
/// Windows 11 hosts Explorer's context menu in a XAML popup (`Microsoft.UI.Content.PopupWindowSiteBridge`)
/// owned by `XamlExplorerHostIslandWindow_WASDK`; classic menus are `#32768`. Because DeskZen's
/// scene is `WS_EX_NOACTIVATE`, clicking it never deactivates Explorer's menu host, so the menu
/// would otherwise stay open until the user picked an item. `WM_CLOSE` dismisses the whole
/// popup tree (including submenus) cleanly.
pub fn dismiss() {
    let found = menu_popups();
    if std::env::var_os("DZ_MENU_DEBUG").is_some() && !found.is_empty() {
        eprintln!("menu dismiss: {:?}", found.iter().map(|h| h.0 as isize).collect::<Vec<_>>());
    }
    for hwnd in found {
        unsafe { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); }
    }
}

fn class_name(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..(n.max(0) as usize).min(buf.len())])
}

fn menu_popups() -> Vec<HWND> {
    let mut out: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_menu_popups),
            LPARAM(&mut out as *mut Vec<HWND> as isize),
        );
    }
    out
}

unsafe extern "system" fn enum_menu_popups(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let out = &mut *(lparam.0 as *mut Vec<HWND>);
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let class = class_name(hwnd);
    if class == "#32768" {
        out.push(hwnd);
    } else if class == "Microsoft.UI.Content.PopupWindowSiteBridge"
        && class_name(GetWindow(hwnd, GW_OWNER).unwrap_or_default()) == EXPLORER_MENU_HOST
    {
        out.push(hwnd);
    }
    BOOL(1)
}

/// Watch global mouse/key state until the menu is used or dismissed, then close it on an
/// outside click or Escape. This covers clicks on other apps as well as DeskZen, where the
/// non-activating scene does not produce the deactivation Explorer expects.
fn button_state() -> [bool; 3] {
    [
        unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0,
        unsafe { GetAsyncKeyState(VK_RBUTTON.0 as i32) } < 0,
        unsafe { GetAsyncKeyState(VK_MBUTTON.0 as i32) } < 0,
    ]
}

fn watch_menu(gen: u64, before: HashSet<isize>) {
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut appeared = false;
        let mut appeared_at = Instant::now();
        // Seed with the buttons currently held: the right-click that opened the menu is often
        // still down when this watcher starts, so treating it as a "fresh outside click" would
        // close the menu before the user even sees it.
        let mut prev = button_state();
        while start.elapsed() < Duration::from_secs(300) {
            if MENU_GEN.load(Ordering::SeqCst) != gen {
                return;
            }
            let popups: Vec<HWND> = menu_popups()
                .into_iter()
                .filter(|h| !before.contains(&(h.0 as isize)))
                .collect();
            if popups.is_empty() {
                // Shell extension enumeration can take several seconds on this machine; keep
                // waiting long enough for `QueryContextMenu` to finish before giving up.
                if appeared || start.elapsed() > Duration::from_secs(15) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
                continue;
            }
            if !appeared {
                appeared = true;
                appeared_at = Instant::now();
                prev = button_state();
            }
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            // Shell menus can be positioned a few pixels off the cursor (DPI rounding / screen
            // edge flip), so give the popup a small margin when testing whether a click is outside.
            const MARGIN: i32 = 12;
            let inside = popups.iter().any(|&h| {
                let mut r = RECT::default();
                unsafe { GetWindowRect(h, &mut r) }.is_ok()
                    && pt.x >= r.left - MARGIN
                    && pt.x < r.right + MARGIN
                    && pt.y >= r.top - MARGIN
                    && pt.y < r.bottom + MARGIN
            });
            let down = button_state();
            let fresh = (0..3).any(|i| down[i] && !prev[i]);
            prev = down;
            // Shell extensions can take ~1s to build the menu; don't dismiss until the menu has
            // been on screen long enough for the user to actually see and aim at it.
            let settled = appeared_at.elapsed() > Duration::from_millis(400)
                && start.elapsed() > Duration::from_millis(600);
            if (settled && fresh && !inside)
                || (settled && unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0)
            {
                if std::env::var_os("DZ_MENU_DEBUG").is_some() {
                    eprintln!("watch_menu close: gen={gen} fresh={fresh} inside={inside} elapsed={:?}", start.elapsed());
                }
                for h in popups {
                    unsafe { let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)); }
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    });
}

/// Show the native Shell context menu for the given desktop item display names (empty = the
/// desktop background menu). `fallback` is used only when the cursor position cannot be read.
/// Returns the number of items represented by the menu.
pub fn show(names: &[String], fallback: Option<(i32, i32)>) -> Result<usize, String> {
    if names.is_empty() {
        return show_background(fallback);
    }
    let all = crate::items::enumerate().map_err(|e| format!("enumerate desktop: {e}"))?;
    let pidls: Vec<Vec<u8>> = names
        .iter()
        .filter_map(|name| {
            all.iter()
                .find(|i| &i.name == name || i.name.eq_ignore_ascii_case(name))
                .map(|i| i.pidl.clone())
        })
        .collect();
    if pidls.is_empty() {
        return show_background(fallback);
    }
    show_pidl_blocking(&pidls, fallback)
}

/// Show Explorer's desktop background context menu (View/Sort/Refresh/New/Display settings).
fn show_background(fallback: Option<(i32, i32)>) -> Result<usize, String> {
    let Some(host) = crate::desktop::resolve_icon_host() else {
        return Err("Explorer desktop not found".into());
    };
    let gen = MENU_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let before: HashSet<isize> = menu_popups().into_iter().map(|h| h.0 as isize).collect();
    let list = win::find_child(host.def_view, "SysListView32");
    let target = if win::is_window(list) { list } else { host.def_view };
    let (cx, cy) = cursor_pos(fallback)?;
    let packed = (((cy as u32 & 0xffff) << 16) | (cx as u32 & 0xffff)) as isize;
    unsafe {
        PostMessageW(
            Some(target),
            WM_CONTEXTMENU,
            WPARAM(target.0 as usize),
            LPARAM(packed),
        )
    }
    .map_err(|e| format!("post WM_CONTEXTMENU: {e}"))?;
    watch_menu(gen, before);
    Ok(0)
}

fn cursor_pos(fallback: Option<(i32, i32)>) -> Result<(i32, i32), String> {
    let mut pt = POINT::default();
    match unsafe { GetCursorPos(&mut pt) } {
        Ok(()) => Ok((pt.x, pt.y)),
        Err(_) => fallback.ok_or("cursor position unavailable".into()),
    }
}

/// Build and run the real Windows Shell context menu for `pidls` on a fresh COM thread.
/// Returns immediately so DeskZen's UI thread is never blocked by a slow shell extension.
/// Used by the Tauri command for right-clicking DeskZen's custom icons.
pub fn show_pidl(pidls: &[Vec<u8>], fallback: Option<(i32, i32)>) -> Result<usize, String> {
    if pidls.is_empty() {
        return show_background(fallback);
    }
    // Close any menu still open from a previous right-click before starting another one.
    dismiss();
    let owned = pidls.to_vec();
    let count = owned.len();
    let gen = MENU_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let before: HashSet<isize> = menu_popups().into_iter().map(|h| h.0 as isize).collect();
    std::thread::spawn(move || {
        if let Err(e) = run_pidl_menu(gen, &owned, fallback) {
            eprintln!("item context menu: {e}");
        }
    });
    // The scene is WS_EX_NOACTIVATE, so a click on another app (or on DeskZen) does not
    // deactivate the menu host the way Explorer expects. Dismiss the tracked popup on an
    // outside click / Escape so no modal menu can ever linger and swallow input.
    watch_menu(gen, before);
    Ok(count)
}

/// Blocking variant for command-line diagnostics (`dz-tool menu`).
fn show_pidl_blocking(pidls: &[Vec<u8>], fallback: Option<(i32, i32)>) -> Result<usize, String> {
    run_pidl_menu(0, pidls, fallback)?;
    Ok(pidls.len())
}

/// Diagnostics: list the raw Shell menu entries for a desktop item without tracking the menu.
pub fn menu_items(name: &str) -> Result<Vec<String>, String> {
    crate::items::init_com();
    let all = crate::items::enumerate().map_err(|e| format!("enumerate desktop: {e}"))?;
    let item = all
        .iter()
        .find(|i| i.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("item not found: {name}"))?;
    let desktop = unsafe { SHGetDesktopFolder() }.map_err(|e| format!("SHGetDesktopFolder: {e}"))?;
    let ptrs = [crate::items::pidl_ptr(&item.pidl)];
    let ctx: IContextMenu = unsafe { desktop.GetUIObjectOf(win::null(), &ptrs, None) }
        .map_err(|e| format!("GetUIObjectOf(IContextMenu): {e}"))?;
    let menu = unsafe { CreatePopupMenu() }.map_err(|e| format!("CreatePopupMenu: {e}"))?;
    let mut out = Vec::new();
    unsafe {
        let inserted = ctx.QueryContextMenu(menu, 0, 1, 0x7fff, CMF_NORMAL | CMF_CANRENAME);
        let count = GetMenuItemCount(Some(menu));
        for i in 0..count {
            let mut buf = [0u16; 256];
            let n = GetMenuStringW(menu, i as u32, Some(&mut buf), MF_BYPOSITION);
            let text = String::from_utf16_lossy(&buf[..(n.max(0) as usize).min(buf.len())]);
            let id = GetMenuItemID(menu, i);
            let state = GetMenuState(menu, i as u32, MF_BYPOSITION);
            out.push(format!("{i}: cmd={id} state={state:#x} text={text:?}"));
        }
        let _ = DestroyMenu(menu);
        out.push(format!("QueryContextMenu inserted={inserted}"));
    }
    Ok(out)
}

thread_local! {
    static MENU_CTX3: std::cell::RefCell<Option<IContextMenu3>> = const { std::cell::RefCell::new(None) };
    static MENU_CTX2: std::cell::RefCell<Option<IContextMenu2>> = const { std::cell::RefCell::new(None) };
}

/// Shell extensions with owner-drawn menu items need `WM_INITMENUPOPUP`, `WM_MENUCHAR`,
/// `WM_MEASUREITEM`, `WM_DRAWITEM` and `WM_MENUSELECT` forwarded to `IContextMenu3`/`2`.
unsafe extern "system" fn menu_host_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if matches!(
        msg,
        WM_INITMENUPOPUP | WM_MENUCHAR | WM_MEASUREITEM | WM_DRAWITEM | WM_MENUSELECT
    ) {
        let mut result = LRESULT(0);
        let handled = MENU_CTX3.with(|cell| {
            if let Some(ctx) = cell.borrow().as_ref() {
                let _ = unsafe { ctx.HandleMenuMsg2(msg, wparam, lparam, Some(&mut result)) };
                return true;
            }
            false
        }) || MENU_CTX2.with(|cell| {
            if let Some(ctx) = cell.borrow().as_ref() {
                let _ = unsafe { ctx.HandleMenuMsg(msg, wparam, lparam) };
                return true;
            }
            false
        });
        if handled {
            return result;
        }
    }
    if std::env::var_os("DZ_MENU_DEBUG").is_some()
        && matches!(msg, WM_CLOSE | 0x001E | 0x001C | 0x0117)
    {
        eprintln!("menu_host msg={msg:#x} wp={:?} lp={:?}", wparam.0, lparam.0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Create a hidden same-thread window that owns the tracked popup menu.
fn create_menu_host() -> Result<HWND, String> {
    let class: Vec<u16> = "DeskZenMenuHost".encode_utf16().chain(Some(0)).collect();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(menu_host_proc),
        hInstance: HINSTANCE(
            unsafe { GetModuleHandleW(None) }
                .map(|m| m.0)
                .unwrap_or(std::ptr::null_mut()),
        ),
        lpszClassName: PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    unsafe {
        if RegisterClassW(&wc) == 0 {
            // The class stays registered for the lifetime of the process; subsequent menus
            // simply reuse it (ERROR_CLASS_ALREADY_EXISTS = 1410).
            let err = GetLastError();
            if err != ERROR_CLASS_ALREADY_EXISTS {
                return Err(format!("RegisterClassW: {err:?}"));
            }
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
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
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
        // DeskZen's scene is WS_EX_NOACTIVATE, so the tracked menu would otherwise sit behind
        // an already-foreground app window. Putting the 1x1 owner in the topmost band keeps the
        // native menu visible above other windows without activating a full-screen surface.
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        Ok(hwnd)
    }
}

fn run_pidl_menu(gen: u64, pidls: &[Vec<u8>], fallback: Option<(i32, i32)>) -> Result<(), String> {
    let debug = std::env::var_os("DZ_MENU_DEBUG").is_some();
    let start = Instant::now();
    let stale = || gen != 0 && MENU_GEN.load(Ordering::SeqCst) != gen;

    crate::items::init_com();
    let (cx, cy) = cursor_pos(fallback)?;
    let host = create_menu_host()?;
    let desktop = unsafe { SHGetDesktopFolder() }.map_err(|e| format!("SHGetDesktopFolder: {e}"))?;
    let ptrs: Vec<*const windows::Win32::UI::Shell::Common::ITEMIDLIST> = pidls
        .iter()
        .map(|p| p.as_ptr().cast::<windows::Win32::UI::Shell::Common::ITEMIDLIST>())
        .collect();
    let ctx: IContextMenu = unsafe { desktop.GetUIObjectOf(host, &ptrs, None) }
        .map_err(|e| format!("GetUIObjectOf(IContextMenu): {e}"))?;
    let menu = unsafe { CreatePopupMenu() }.map_err(|e| format!("CreatePopupMenu: {e}"))?;
    const FIRST: u32 = 1;
    const LAST: u32 = 0x7fff;
    let flags = CMF_NORMAL | CMF_CANRENAME;
    let inserted = unsafe { ctx.QueryContextMenu(menu, 0, FIRST, LAST, flags) };
    if debug {
        eprintln!(
            "item menu debug: gen={gen} pidls={} cursor=({cx},{cy}) hr={:?} built in {:?}",
            pidls.len(),
            inserted,
            start.elapsed()
        );
    }
    if stale() {
        unsafe { let _ = DestroyMenu(menu); let _ = DestroyWindow(host); }
        return Ok(());
    }
    // Publish the extension interface on this thread before tracking the menu.
    let ctx3: Option<IContextMenu3> = ctx.cast().ok();
    let ctx2: Option<IContextMenu2> = ctx.cast().ok();
    MENU_CTX3.with(|cell| *cell.borrow_mut() = ctx3);
    MENU_CTX2.with(|cell| *cell.borrow_mut() = ctx2);
    let cmd = unsafe {
        TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            cx,
            cy,
            host,
            None,
        )
    }
    .0 as u32;
    if debug {
        eprintln!("item menu debug: gen={gen} selected cmd={cmd} after {:?}", start.elapsed());
    }
    MENU_CTX3.with(|cell| *cell.borrow_mut() = None);
    MENU_CTX2.with(|cell| *cell.borrow_mut() = None);
    unsafe { let _ = DestroyMenu(menu); }
    if cmd >= FIRST && cmd <= LAST {
        // `lpVerb` for a numeric command MUST be MAKEINTRESOURCE(cmd - idCmdFirst), i.e. the
        // offset cast to a pointer — NOT the decimal string "17". Passing a string makes the
        // Shell look for a verb literally named "17", which silently fails for Delete/Rename/
        // Properties even though the menu offered the item.
        //
        // Additionally, the desktop Shell folder assigns fixed `FCIDM_SHVIEW_*` IDs to its
        // built-in commands (Delete=18, Rename=19, Properties=20, Open=129) rather than
        // offsets relative to `idCmdFirst`. Plain files accept the numeric offset, but the
        // `.lnk` shortcut handler ignores it, so use canonical string verbs for those IDs.
        let offset = cmd - FIRST;
        let canonical = match cmd {
            18 => Some("delete\0"),
            19 => Some("rename\0"),
            20 => Some("properties\0"),
            129 => Some("open\0"),
            _ => None,
        };
        let verb = match canonical {
            Some(v) => PCSTR(v.as_ptr().cast()),
            None => PCSTR(offset as usize as *const u8),
        };
        // Verbs that show UI (Delete confirmation, Properties, Rename) use `hwnd` as the
        // dialog owner. A 1x1 topmost tool window would place that dialog in the screen corner
        // or lose it when destroyed, so give those dialogs Explorer's real desktop window.
        let dialog_owner = desktop::resolve_icon_host()
            .map(|h| h.def_view)
            .filter(|h| win::is_window(*h))
            .unwrap_or(host);
        let info = CMINVOKECOMMANDINFO {
            cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
            hwnd: dialog_owner,
            lpVerb: verb,
            nShow: 1, // SW_SHOWNORMAL
            ..Default::default()
        };
        let result = unsafe { ctx.InvokeCommand(&info) };
        if debug {
            eprintln!("item menu debug: gen={gen} invoke offset={offset} hr={result:?}");
        }
        result.map_err(|e| format!("InvokeCommand({offset}): {e}"))?;
    }
    // Some verbs (Delete) finish asynchronously on the Shell side; keep the 1x1 menu host
    // alive briefly so any message routed to it still has a valid window.
    std::thread::sleep(Duration::from_millis(400));
    unsafe { let _ = DestroyWindow(host); }
    Ok(())
}

/// Load shell context-menu extension DLLs in the background during startup so the first
/// right-click on a desktop icon does not pay the ~1.7s cold `QueryContextMenu` cost.
pub fn prewarm() {
    std::thread::spawn(|| {
        crate::items::init_com();
        let Ok(all) = crate::items::enumerate() else { return };
        let Some(item) = all.iter().find(|i| i.path.is_some()) else { return };
        let Ok(desktop) = (unsafe { SHGetDesktopFolder() }) else { return };
        let ptrs = [crate::items::pidl_ptr(&item.pidl)];
        let Ok(ctx): windows::core::Result<IContextMenu> =
            (unsafe { desktop.GetUIObjectOf(win::null(), &ptrs, None) })
        else {
            return;
        };
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return };
        unsafe {
            let _ = ctx.QueryContextMenu(menu, 0, 1, 0x7fff, CMF_NORMAL | CMF_CANRENAME);
            let _ = DestroyMenu(menu);
        }
    });
}

/// Diagnostics: mirror `names` into Explorer's hidden desktop list view without opening the
/// menu. Used by `dz-tool menu-sync` to verify the cross-process selection bridge.
pub fn sync_only(names: &[String]) -> Result<usize, String> {
    let host = crate::desktop::resolve_icon_host().ok_or("Explorer desktop not found")?;
    let list = win::find_child(host.def_view, "SysListView32");
    if !win::is_window(list) {
        return Err("desktop list view not found".into());
    }
    Ok(sync_selection(list, names)?.len())
}

struct RemoteMemory {
    process: HANDLE,
    base: *mut c_void,
}

impl Drop for RemoteMemory {
    fn drop(&mut self) {
        unsafe {
            let _ = VirtualFreeEx(self.process, self.base, 0, MEM_RELEASE);
            let _ = CloseHandle(self.process);
        }
    }
}

impl RemoteMemory {
    fn open(list: HWND) -> Result<Self, String> {
        let mut pid = 0u32;
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(list, Some(&mut pid)) };
        if pid == 0 {
            return Err("no owner process".into());
        }
        let process = unsafe {
            OpenProcess(
                PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE | PROCESS_QUERY_INFORMATION,
                false,
                pid,
            )
        }
        .map_err(|e| format!("OpenProcess: {e}"))?;
        let base = unsafe {
            VirtualAllocEx(
                process,
                None,
                REMOTE_BYTES,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if base.is_null() {
            unsafe { let _ = CloseHandle(process); }
            return Err("VirtualAllocEx failed".into());
        }
        Ok(Self { process, base })
    }

    fn write<T>(&self, offset: usize, value: &T) -> Result<(), String> {
        let addr = unsafe { (self.base as *mut u8).add(offset) as *const c_void };
        unsafe {
            WriteProcessMemory(
                self.process,
                addr,
                (value as *const T).cast::<c_void>(),
                std::mem::size_of::<T>(),
                None,
            )
        }
        .map_err(|e| format!("WriteProcessMemory: {e}"))
    }

    fn read(&self, offset: usize, buf: &mut [u8]) -> Result<(), String> {
        let addr = unsafe { (self.base as *mut u8).add(offset) as *const c_void };
        unsafe {
            ReadProcessMemory(
                self.process,
                addr,
                buf.as_mut_ptr().cast::<c_void>(),
                buf.len(),
                None,
            )
        }
        .map_err(|e| format!("ReadProcessMemory: {e}"))
    }

    fn ptr(&self, offset: usize) -> *mut u16 {
        unsafe { (self.base as *mut u8).add(offset) as *mut u16 }
    }

    fn remote(&self) -> isize {
        self.base as isize
    }
}

/// Mirror our selection into Explorer's hidden list view. An empty list clears the selection
/// so the background menu is shown. Matches by the same display name DeskZen renders.
fn sync_selection(list: HWND, names: &[String]) -> Result<Vec<usize>, String> {
    let remote = RemoteMemory::open(list)?;
    let count = unsafe { SendMessageW(list, LVM_GETITEMCOUNT, None, None) }.0.max(0) as usize;

    let mut matched: Vec<usize> = Vec::new();
    if !names.is_empty() {
        for i in 0..count {
            let mut item = LVITEMW::default();
            item.mask = LVIF_TEXT;
            item.iItem = i as i32;
            item.iSubItem = 0;
            item.pszText = PWSTR(remote.ptr(TEXT_OFFSET));
            item.cchTextMax = TEXT_CAP as i32;
            remote.write(0, &item)?;
            unsafe {
                SendMessageW(
                    list,
                    LVM_GETITEMTEXTW,
                    Some(WPARAM(i)),
                    Some(LPARAM(remote.remote())),
                );
            }
            let mut buf = vec![0u8; TEXT_CAP * 2];
            if remote.read(TEXT_OFFSET, &mut buf).is_err() {
                continue;
            }
            let text: String = buf
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&u| u != 0)
                .map(|u| char::from_u32(u32::from(u)).unwrap_or('\u{fffd}'))
                .collect();
            if names.iter().any(|n| n == &text) || names.iter().any(|n| n.eq_ignore_ascii_case(&text)) {
                matched.push(i);
            }
        }
    }

    // Clear the whole selection first. wParam = -1 targets every item.
    let mut clear = LVITEMW::default();
    clear.mask = LVIF_STATE;
    clear.iItem = -1;
    clear.stateMask = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
    clear.state = LIST_VIEW_ITEM_STATE_FLAGS(0);
    remote.write(0, &clear)?;
    unsafe {
        SendMessageW(
            list,
            LVM_SETITEMSTATE,
            Some(WPARAM(usize::MAX)),
            Some(LPARAM(remote.remote())),
        );
    }

    for (n, &index) in matched.iter().enumerate() {
        let mut item = LVITEMW::default();
        item.mask = LVIF_STATE;
        item.iItem = index as i32;
        item.stateMask = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
        let mut state = LVIS_SELECTED;
        if n == 0 {
            state = LIST_VIEW_ITEM_STATE_FLAGS(state.0 | LVIS_FOCUSED.0);
        }
        item.state = state;
        remote.write(0, &item)?;
        unsafe {
            SendMessageW(
                list,
                LVM_SETITEMSTATE,
                Some(WPARAM(index)),
                Some(LPARAM(remote.remote())),
            );
        }
    }
    Ok(matched)
}
