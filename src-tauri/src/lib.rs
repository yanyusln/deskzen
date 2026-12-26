//! DeskZen's Tauri backend. The Windows work lives in `dz-shell`; this crate wires it to two
//! web views, persistent state, a tray icon and autostart.

mod anchor;
mod app_windows;
mod classify;
mod dock;
mod items;
mod logging;
mod ops;
mod power;
mod store;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, Emitter};

use crate::items::ItemView;
use crate::store::{Settings, State, Store};

/// Set once DeskZen has hidden Explorer's desktop icons, so they are only shown again on exit
/// if DeskZen was the one who hid them.
static HIDDEN_BY_US: AtomicBool = AtomicBool::new(false);

#[tauri::command]
fn desktop_status() -> serde_json::Value {
    let host = dz_shell::resolve_icon_host();
    serde_json::json!({
        "generation": format!("{:?}", dz_shell::detect_generation()),
        "host": host.map(|h| format!("{:#x}", h.host.0 as usize)),
        "hostKind": host.map(|h| format!("{:?}", h.kind)),
        "nativeIconsHidden": dz_shell::shell_icons::hidden(),
        "hiddenByUs": HIDDEN_BY_US.load(Ordering::SeqCst),
    })
}

#[tauri::command]
fn native_icons_hidden() -> bool {
    dz_shell::shell_icons::hidden()
}

/// Takes over (or hands back) the desktop icons. Returns the state read back from Explorer.
#[tauri::command]
fn set_native_icons(hidden: bool) -> bool {
    if hidden == dz_shell::shell_icons::hidden() {
        if !hidden {
            HIDDEN_BY_US.store(false, Ordering::SeqCst);
            dz_shell::watchdog::clear_marker();
        }
        return hidden;
    }
    let out = dz_shell::shell_icons::set_hidden(hidden);
    log::info!("native icons -> hidden={}: toggles={}", out.hidden, out.toggles);
    if out.hidden != hidden {
        log::error!("Explorer did not apply the desktop icon toggle");
        return out.hidden;
    }
    HIDDEN_BY_US.store(hidden, Ordering::SeqCst);
    if hidden {
        dz_shell::watchdog::write_marker(std::process::id());
    } else {
        dz_shell::watchdog::clear_marker();
    }
    out.hidden
}

/// Shows the icons if DeskZen hid them. Idempotent, so every exit path can call it.
///
/// The watchdog marker is cleared ONLY when Explorer actually confirmed the restore. If the
/// toggle failed (Explorer busy, desktop view gone, settings read stale), the marker stays and
/// the watchdog — already waiting on our process handle — performs the restore instead of
/// returning early. Clearing unconditionally used to leave users with an empty desktop.
fn restore_native_icons() {
    if HIDDEN_BY_US.swap(false, Ordering::SeqCst) {
        let out = dz_shell::shell_icons::set_hidden(false);
        log::info!("restoring native icons: hidden={} toggles={}", out.hidden, out.toggles);
        if out.hidden {
            log::error!("native icons still hidden on exit; watchdog will retry");
            return;
        }
    }
    dz_shell::watchdog::clear_marker();
}

/// Toggle Explorer's native icons for the tray's "暂停 / 恢复桌面接管".
#[tauri::command]
fn toggle_takeover() -> bool {
    let hidden = !dz_shell::shell_icons::hidden();
    set_native_icons(hidden)
}

/// Show the real Windows context menu for the selected items (empty = desktop background).
/// The scene WebView consumes the right-click, so for items we build their Shell `IContextMenu`
/// directly from the cached absolute PIDLs (Explorer's hidden list view hit-tests a different
/// icon grid and would always produce the background menu). Empty-space right-clicks still go
/// to Explorer's desktop view via `WM_CONTEXTMENU`. Menu tracking runs on its own COM thread so
/// a hostile shell extension cannot block DeskZen's UI thread.
#[tauri::command]
fn forward_context_menu(
    items_state: tauri::State<'_, items::Items>,
    ids: Vec<String>,
    x: i32,
    y: i32,
) -> bool {
    if items::demo_mode() {
        return false;
    }
    let pidls = items::pidls_for(&items_state, &ids);
    match dz_shell::native_menu::show_pidl(&pidls, Some((x, y))) {
        Ok(n) => {
            log::debug!("native context menu: items={} pidls={n}", ids.len());
            true
        }
        Err(e) => {
            log::warn!("forward context menu: {e}");
            false
        }
    }
}

/// Close any Explorer desktop context menu left open by a non-activating scene click.
#[tauri::command]
fn dismiss_native_menu() {
    dz_shell::native_menu::dismiss();
}

/// Start a real Windows OLE drag from DeskZen's custom desktop icons, so targets such as
/// the Recycle Bin, browser upload areas and IDE windows receive the files natively.
#[tauri::command]
fn begin_native_drag(
    items_state: tauri::State<'_, items::Items>,
    ids: Vec<String>,
    recycle_rect: Option<(i32, i32, i32, i32)>,
) -> bool {
    log::debug!("begin_native_drag ids={} rect={:?}", ids.len(), recycle_rect);
    let pidls = items::pidls_for(&items_state, &ids);
    log::debug!("begin_native_drag pidls={}", pidls.len());
    dz_shell::drag::begin(pidls, recycle_rect).is_ok()
}

/// Gives keyboard focus to the 1x1 key-proxy window without activating the full-screen scene,
/// so shortcuts work while the wallpaper keeps playing.
#[tauri::command]
fn scene_claim_keys() -> bool {
    dz_shell::keys::focus()
}

/// Lets the scene take the foreground while a rename / new-item text editor is open.
#[tauri::command]
fn scene_set_editing(app: tauri::AppHandle, editing: bool) {
    app_windows::scene_set_editing(&app, editing);
}

/// Manually restore Explorer's desktop icons, e.g. after an unclean exit. Idempotent and
/// safe to call at any time; returns the state read back from the Shell.
#[tauri::command]
fn repair_desktop_icons() -> bool {
    dz_shell::items::init_com();
    let out = dz_shell::shell_icons::set_hidden(false);
    log::info!("repair desktop icons: hidden={} toggles={}", out.hidden, out.toggles);
    if !out.hidden {
        HIDDEN_BY_US.store(false, Ordering::SeqCst);
        dz_shell::watchdog::clear_marker();
    }
    out.hidden
}

#[tauri::command]
fn is_demo() -> bool {
    items::demo_mode()
}

#[tauri::command]
fn quit(app: tauri::AppHandle) {
    if items::demo_mode() {
        app.exit(0);
        return;
    }
    restore_native_icons();
    app.exit(0);
}

#[tauri::command]
fn load_state(store: tauri::State<'_, Mutex<Store>>) -> State {
    if items::demo_mode() {
        return State {
            layout: items::demo_layout(),
            settings: Settings::default(),
        };
    }
    store.lock().unwrap().state()
}

#[tauri::command]
fn save_layout(
    app: tauri::AppHandle,
    store: tauri::State<'_, Mutex<Store>>,
    order: Vec<String>,
    pinned: Option<Vec<String>>,
) -> Result<(), String> {
    if items::demo_mode() {
        return Ok(());
    }
    let mut guard = store.lock().unwrap();
    // M5: items held by a partition box live in `boxes`, never in the free grid order.
    let boxed = store::boxed_ids(&guard.layout.boxes);
    guard.layout.order = order.into_iter().filter(|id| !boxed.contains(id)).collect();
    if let Some(pinned) = pinned {
        guard.layout.pinned = pinned.into_iter().take(5).collect();
    }
    guard.save_layout().map_err(|e| e.to_string())?;
    let state = guard.state();
    drop(guard);
    app.emit("state-changed", state).map_err(|e| e.to_string())
}

/// M5: persist the desktop partition boxes. The free grid order drops any id that moved into
/// a box; boxes themselves are validated by the frontend before saving.
#[tauri::command]
fn save_boxes(
    app: tauri::AppHandle,
    store: tauri::State<'_, Mutex<Store>>,
    boxes: Vec<store::PartitionBox>,
) -> Result<(), String> {
    if items::demo_mode() {
        return Ok(());
    }
    let mut guard = store.lock().unwrap();
    guard.layout.boxes = boxes;
    let boxed = store::boxed_ids(&guard.layout.boxes);
    guard.layout.order.retain(|id| !boxed.contains(id));
    guard.layout.pinned.retain(|id| !boxed.contains(id));
    guard.save_layout().map_err(|e| e.to_string())?;
    let state = guard.state();
    drop(guard);
    app.emit("state-changed", state).map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_categories(
    items_state: tauri::State<'_, items::Items>,
    store: tauri::State<'_, Mutex<Store>>,
) -> Result<Vec<classify::Assignment>, String> {
    if items::demo_mode() {
        return Ok(items::demo_categories());
    }
    let overrides = store.lock().unwrap().layout.overrides.clone();
    // On startup the dock window can mount before the first enumeration finished, so the
    // cached views would be empty. Collect once in that case; otherwise reuse the cache.
    let mut list = items::cached_items(&items_state);
    if list.is_empty() {
        list = items::collect_items(&items_state).await?;
    }
    Ok(classify::classify(&list, &overrides))
}

/// Persist a user override (drag an icon into another category). `category = null` clears it,
/// handing the item back to the rule engine.
#[tauri::command]
fn set_category_override(
    app: tauri::AppHandle,
    store: tauri::State<'_, Mutex<Store>>,
    items_state: tauri::State<'_, items::Items>,
    id: String,
    category: Option<String>,
) -> Result<Vec<classify::Assignment>, String> {
    if items::demo_mode() {
        return Ok(items::demo_categories());
    }
    if let Some(cat) = &category {
        if !classify::CATEGORIES.iter().any(|c| c.0 == cat) {
            return Err("unknown category".into());
        }
    }
    let mut guard = store.lock().unwrap();
    match category {
        Some(cat) => {
            guard.layout.overrides.insert(id, cat);
        }
        None => {
            guard.layout.overrides.remove(&id);
        }
    }
    guard.save_layout().map_err(|e| e.to_string())?;
    let overrides = guard.layout.overrides.clone();
    let state = guard.state();
    drop(guard);
    app.emit("state-changed", state).map_err(|e| e.to_string())?;
    let list = items::cached_items(&items_state);
    let assignments = classify::classify(&list, &overrides);
    app.emit("categories-changed", assignments.clone())
        .map_err(|e| e.to_string())?;
    Ok(assignments)
}

#[tauri::command]
fn save_settings(
    app: tauri::AppHandle,
    store: tauri::State<'_, Mutex<Store>>,
    settings: Settings,
) -> Result<(), String> {
    if items::demo_mode() {
        return Ok(());
    }
    let mut guard = store.lock().unwrap();
    guard.settings = settings;
    guard.save_settings().map_err(|e| e.to_string())?;
    let state = guard.state();
    drop(guard);
    app.emit("state-changed", state).map_err(|e| e.to_string())
}

#[tauri::command]
async fn arrange_desktop(
    app: tauri::AppHandle,
    store: tauri::State<'_, Mutex<Store>>,
    items_state: tauri::State<'_, items::Items>,
    mode: String,
) -> Result<Vec<String>, String> {
    let items = items::collect_items(&items_state).await?;
    let order = store::arrange(&items, &mode);
    let mut guard = store.lock().unwrap();
    // M5: boxed items keep their place in their box; only free icons are re-ordered.
    let boxed = store::boxed_ids(&guard.layout.boxes);
    let order: Vec<String> = order.into_iter().filter(|id| !boxed.contains(id)).collect();
    guard.layout.order = order.clone();
    guard.save_layout().map_err(|e| e.to_string())?;
    let state = guard.state();
    drop(guard);
    app.emit("state-changed", state).map_err(|e| e.to_string())?;
    Ok(order)
}

/// "刷新桌面": drop cached PIDLs and PNGs, re-enumerate, and reconcile the saved order.
#[tauri::command]
async fn refresh_desktop(
    app: tauri::AppHandle,
    store: tauri::State<'_, Mutex<Store>>,
    items_state: tauri::State<'_, items::Items>,
) -> Result<Vec<ItemView>, String> {
    items_state.clear();
    let list = items::collect_items(&items_state).await?;
    let order = {
        let mut guard = store.lock().unwrap();
        let reconciled = store::reconcile(&guard.layout.order, &list);
        if reconciled != guard.layout.order {
            guard.layout.order = reconciled.clone();
            if let Err(e) = guard.save_layout() {
                log::warn!("save layout after refresh: {e}");
            }
        }
        // M5: partition boxes drop items that disappeared; boxed ids leave the free order.
        let mut boxes = guard.layout.boxes.clone();
        store::reconcile_boxes(&mut boxes, &list);
        let boxed = store::boxed_ids(&boxes);
        let free: Vec<String> = guard
            .layout
            .order
            .iter()
            .filter(|id| !boxed.contains(*id))
            .cloned()
            .collect();
        if boxes != guard.layout.boxes || free != guard.layout.order {
            guard.layout.boxes = boxes;
            guard.layout.order = free;
            if let Err(e) = guard.save_layout() {
                log::warn!("save layout after refresh (boxes): {e}");
            }
        }
        if guard.layout.pinned.is_empty() {
            guard.layout.pinned = store::default_pins(&list);
            if let Err(e) = guard.save_layout() {
                log::warn!("save default pins: {e}");
            }
        }
        guard.state()
    };
    app.emit("state-changed", order).map_err(|e| e.to_string())?;
    app.emit("items-changed", list.clone()).map_err(|e| e.to_string())?;
    Ok(list)
}

#[tauri::command]
fn autostart_enabled(app: tauri::AppHandle) -> Result<bool, String> {
    app.state::<tauri_plugin_autostart::AutoLaunchManager>()
        .is_enabled()
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<bool, String> {
    let manager = app.state::<tauri_plugin_autostart::AutoLaunchManager>();
    if enabled {
        manager.enable().map_err(|e| e.to_string())?;
    } else {
        manager.disable().map_err(|e| e.to_string())?;
    }
    manager.is_enabled().map_err(|e| e.to_string())
}

/// Freeze the pre-existing desktop icons into `desktop_hidden` on the first run of this
/// policy. Items added since the earliest saved layout snapshot (e.g. a `.txt` from the
/// native "新建" menu) stay out of the baseline, so they appear on the desktop as real
/// Shell items with native menus and drag/drop while the original shortcuts stay in the Dock.
fn seed_desktop_baseline(store: &mut Store, started: SystemTime) {
    if !store.layout.desktop_hidden.is_empty() {
        return;
    }
    dz_shell::items::init_com();
    // Right after startup the desktop view can briefly report zero items; retry rather than
    // freezing an empty baseline (which would dump all 75 shortcuts back on the desktop).
    let mut list = Vec::new();
    for _ in 0..6 {
        list = dz_shell::items::enumerate().unwrap_or_default();
        if !list.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    let present: HashSet<String> = store
        .layout
        .order
        .iter()
        .cloned()
        .chain(list.iter().map(|i| i.id.clone()))
        .collect();
    let old = migration_baseline();
    let mut hidden = Vec::new();
    for id in store.layout.order.iter().chain(list.iter().map(|i| &i.id)) {
        if hidden.contains(id) || !present.contains(id) || DESKTOP_SYSTEM_IDS.contains(&id.as_str()) {
            continue;
        }
        let added_recently = match &old {
            Some((old_ids, cutoff)) => {
                !old_ids.contains(id)
                    && std::fs::metadata(id)
                        .and_then(|m| m.created())
                        .is_ok_and(|created| created > *cutoff)
            }
            None => std::fs::metadata(id)
                .and_then(|m| m.created())
                .is_ok_and(|created| created > started),
        };
        if !added_recently {
            hidden.push(id.clone());
        }
    }
    log::info!(
        "desktop baseline: {} pre-existing items parked in Dock (backup={})",
        hidden.len(),
        old.is_some()
    );
    store.layout.desktop_hidden = hidden;
    if let Err(e) = store.save_layout() {
        log::warn!("save desktop baseline: {e}");
    }
}

/// Ids and timestamp of the latest daily `layout-*.json` snapshot. Used once to tell the
/// pre-existing desktop apart from items genuinely created while DeskZen hid native icons.
fn migration_baseline() -> Option<(HashSet<String>, SystemTime)> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(crate::store::dir().join("backups"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("layout-") && n.ends_with(".json"))
        })
        .collect();
    files.sort();
    let latest = files.last()?;
    let cutoff = std::fs::metadata(latest).ok()?.modified().ok()?;
    let text = std::fs::read_to_string(latest).ok()?;
    let layout: crate::store::Layout = serde_json::from_str(&text).ok()?;
    (!layout.order.is_empty()).then(|| (layout.order.into_iter().collect(), cutoff))
}

const DESKTOP_SYSTEM_IDS: [&str; 2] = [
    "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}", // 此电脑
    "::{645FF040-5081-101B-9F08-00AA002F954E}", // 回收站
];

fn build_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    let menu = Menu::new(app)?;
    let pause = MenuItem::with_id(app, "pause", "暂停 / 恢复桌面接管", true, None::<&str>)?;
    let refresh = MenuItem::with_id(app, "refresh", "刷新桌面图标", true, None::<&str>)?;
    let repair = MenuItem::with_id(app, "repair", "修复桌面图标", true, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app,
        "autostart",
        "开机自启",
        true,
        autostart_enabled(app.clone()).unwrap_or(false),
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 DeskZen", true, None::<&str>)?;
    menu.append(&pause)?;
    menu.append(&refresh)?;
    menu.append(&repair)?;
    menu.append(&autostart)?;
    menu.append(&tauri::menu::PredefinedMenuItem::separator(app)?)?;
    menu.append(&quit_item)?;

    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| tauri::Error::Io(std::io::Error::other("no default icon")))?;
    TrayIconBuilder::with_id("main")
        .icon(icon)
        .tooltip("DeskZen")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                let hidden = toggle_takeover();
                let _ = app.emit("tray-toggle", hidden);
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    logging::init();
    let demo = items::demo_mode();
    if !demo {
        // A leftover marker means a previous instance died while the icons were hidden. Keep it
        // on failure: the watchdog (and the next launch) will try again.
        if dz_shell::watchdog::marker_owner().is_some() {
            dz_shell::items::init_com();
            let out = dz_shell::shell_icons::set_hidden(false);
            log::info!("startup recovery: hidden={} toggles={}", out.hidden, out.toggles);
            if !out.hidden {
                dz_shell::watchdog::clear_marker();
            }
        }
        if let Err(e) = dz_shell::watchdog::start(std::process::id()) {
            log::warn!("watchdog not started: {e}");
        }
        dz_shell::native_menu::prewarm();
    }
    let mut store = if demo { Store::demo() } else { Store::load() };
    let initial_pins = !demo && store.layout.pinned.is_empty();
    if !demo {
        seed_desktop_baseline(&mut store, SystemTime::now());
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|_app, _args, _cwd| {
            log::info!("a second instance was launched; it exits and this one stays");
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .manage(items::Items::default())
        .manage(Mutex::new(store))
        .register_uri_scheme_protocol("deskzen-icon", items::icon_protocol)
        .invoke_handler(tauri::generate_handler![
            is_demo,
            items::list_items,
            items::launch,
            ops::rename_item,
            ops::delete_items,
            ops::create_item,
            dock::dock_set_hit_regions,
            dock::dock_set_expanded,
            dock::dock_set_panel,
            forward_context_menu,
            dismiss_native_menu,
            begin_native_drag,
            scene_claim_keys,
            scene_set_editing,
            get_categories,
            set_category_override,
            repair_desktop_icons,
            desktop_status,
            native_icons_hidden,
            set_native_icons,
            toggle_takeover,
            load_state,
            save_layout,
            save_boxes,
            save_settings,
            arrange_desktop,
            refresh_desktop,
            autostart_enabled,
            set_autostart,
            quit,
        ])
        .setup(move |app| {
            if let Err(e) = build_tray(app.handle()) {
                log::error!("build tray: {e}");
            }
            // Creating a WebView2 window inside `setup` deadlocks on Windows when the event
            // loop is not yet pumping messages (wry's controller creation waits on a pumped
            // callback). Queue both windows for the first event-loop turn instead.
            let handle = app.handle().clone();
            app.run_on_main_thread(move || {
                if let Err(e) = app_windows::create_scene(&handle) {
                    log::error!("create scene: {e}");
                }
                if let Err(e) = app_windows::create_dock(&handle) {
                    log::error!("create dock: {e}");
                }
                // Seed the default dock pins once, after the first successful enumeration.
                let items_state = handle.state::<items::Items>();
                let store_state = handle.state::<Mutex<Store>>();
                if initial_pins {
                    if let Ok(list) = tauri::async_runtime::block_on(items::collect_items(&items_state)) {
                        let pins = store::default_pins(&list);
                        let mut guard = store_state.lock().unwrap();
                        guard.layout.pinned = pins;
                        if let Err(e) = guard.save_layout() {
                            log::warn!("save default pins: {e}");
                        }
                    }
                }
                // M1: take over the desktop icons on every normal launch. `--no-takeover`
                // leaves Explorer's icons alone for diagnostics.
                if !demo && !std::env::args().any(|a| a == "--no-takeover") {
                    log::info!("startup takeover: {}", set_native_icons(true));
                }
                let _ = handle.emit("state-changed", store_state.lock().unwrap().state());
                if !demo {
                    // M2: keep both windows in sync with changes made outside DeskZen.
                    ops::start_watcher(handle.clone());
                    // M4: pause animations and get out of the way of full-screen apps.
                    power::spawn(handle.clone());
                    // Keyboard proxy for the non-activatable scene (keeps Wallpaper Engine playing).
                    let key_app = handle.clone();
                    if !dz_shell::keys::spawn(move |vk, ctrl, shift, alt| {
                        let _ = key_app.emit(
                            "scene-key",
                            serde_json::json!({ "vk": vk, "ctrl": ctrl, "shift": shift, "alt": alt }),
                        );
                    }) {
                        log::warn!("keys: keyboard proxy did not start; scene shortcuts unavailable");
                    }
                }
            })?;
            Ok(())
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            "pause" => {
                let hidden = toggle_takeover();
                log::info!("tray pause: hidden={hidden}");
                let _ = app.emit("tray-toggle", hidden);
            }
            "refresh" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let items_state = app.state::<items::Items>();
                    items_state.clear();
                    if let Ok(list) = items::collect_items(&items_state).await {
                        let _ = app.emit("items-changed", list);
                    }
                });
            }
            "autostart" => {
                if let Ok(enabled) = autostart_enabled(app.clone()) {
                    let _ = set_autostart(app.clone(), !enabled);
                }
            }
            "repair" => {
                let hidden = repair_desktop_icons();
                log::info!("tray repair: hidden={hidden}");
                let _ = app.emit("tray-toggle", hidden);
            }
            "quit" => {
                if !items::demo_mode() {
                    restore_native_icons();
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_window_event(|window, event| {
            // Neither window has a close button of its own; Alt+F4 on either is "quit".
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                log::info!("close requested on {}", window.label());
                api.prevent_close();
                if !items::demo_mode() {
                    restore_native_icons();
                }
                window.app_handle().exit(0);
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running DeskZen");
}
