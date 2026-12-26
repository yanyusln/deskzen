//! M2 commands: real file operations and external-change synchronization.
//!
//! The desktop item's `id` is its parsing name (usually a filesystem path), so a rename
//! changes the id. After every operation we re-enumerate, translate the saved layout ids to
//! their new values where we can, and push `items-changed` / `state-changed` to both windows.

use std::time::Duration;

use tauri::{Emitter, Manager, Runtime, State};

use crate::items::{self, ItemView, Items};
use crate::store::Store;

/// Re-enumerate, reconcile the saved order, and tell both windows what changed.
/// `renamed` maps an old id to its new id so a tile keeps its grid slot after a rename.
async fn sync_after_change<R: Runtime>(
    app: &tauri::AppHandle<R>,
    items_state: &State<'_, Items>,
    store: &State<'_, std::sync::Mutex<Store>>,
    renamed: Option<(&str, &str)>,
) -> Result<Vec<ItemView>, String> {
    // An idle poll (the watcher's 3 s periodic check) must not clear the icon cache or make
    // both windows re-render. Compare the item identity first; only a real change proceeds.
    // A rename changes the id, so it always produces a different signature.
    let list = items::collect_items(items_state).await?;
    if items::signature_of(&list) == items_state.signature() {
        return Ok(list);
    }
    // `collect_items` has just refreshed pidls and keys. Only stale PNGs are dropped.
    items_state.prune_icons();
    // A shortcut's target may have been replaced, so classification must resolve it again.
    crate::classify::invalidate_link_cache();
    let state = {
        let mut guard = store.lock().unwrap();
        let mut order = guard.layout.order.clone();
        if let Some((old, new)) = renamed {
            for id in &mut order {
                if id == old {
                    *id = new.to_string();
                }
            }
        }
        let reconciled = crate::store::reconcile(&order, &list);
        let mut pins = guard.layout.pinned.clone();
        if let Some((old, new)) = renamed {
            for id in &mut pins {
                if id == old {
                    *id = new.to_string();
                }
            }
        }
        // M5: partition boxes follow renames and drop items that left the desktop; an item
        // held by a box is never also in the free grid order.
        let mut boxes = guard.layout.boxes.clone();
        if let Some((old, new)) = renamed {
            for b in &mut boxes {
                for id in &mut b.items {
                    if id == old {
                        *id = new.to_string();
                    }
                }
            }
        }
        crate::store::reconcile_boxes(&mut boxes, &list);
        let boxed = crate::store::boxed_ids(&boxes);
        let reconciled: Vec<String> = reconciled
            .into_iter()
            .filter(|id| !boxed.contains(id))
            .collect();
        let mut hidden = guard.layout.desktop_hidden.clone();
        if let Some((old, new)) = renamed {
            for id in &mut hidden {
                if id == old {
                    *id = new.to_string();
                }
            }
        }
        let changed = reconciled != guard.layout.order
            || pins != guard.layout.pinned
            || boxes != guard.layout.boxes
            || hidden != guard.layout.desktop_hidden;
        guard.layout.order = reconciled;
        guard.layout.pinned = pins;
        guard.layout.boxes = boxes;
        guard.layout.desktop_hidden = hidden;
        if changed {
            if let Err(e) = guard.save_layout() {
                log::warn!("save layout after file operation: {e}");
            }
        }
        guard.state()
    };
    items_state.set_signature(items::signature_of(&list));
    app.emit("state-changed", state).map_err(|e| e.to_string())?;
    app.emit("items-changed", list.clone()).map_err(|e| e.to_string())?;
    let overrides = store.lock().unwrap().layout.overrides.clone();
    app.emit("categories-changed", crate::classify::classify(&list, &overrides))
        .map_err(|e| e.to_string())?;
    Ok(list)
}

/// Rename one desktop item. `new_name` is a display name; UTF-16 all the way down, so an IME
/// can produce Chinese names. Returns the new id so the frontend can keep the tile selected.
#[tauri::command]
pub async fn rename_item<R: Runtime>(
    app: tauri::AppHandle<R>,
    items_state: State<'_, Items>,
    store: State<'_, std::sync::Mutex<Store>>,
    id: String,
    new_name: String,
) -> Result<String, String> {
    if crate::items::demo_mode() {
        return Err("demo mode is read-only".into());
    }
    let pidl = items::pidl_for(&items_state, &id).ok_or("unknown item")?;
    let name = new_name.clone();
    tauri::async_runtime::spawn_blocking(move || {
        dz_shell::items::init_com();
        dz_shell::file_ops::rename(dz_shell::items::pidl_ptr(&pidl), &name).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    log::info!("renamed {id} -> {new_name}");
    // Explorer applies the rename asynchronously; give the desktop view a moment to catch up,
    // then find the new id by matching the display name.
    settle(Duration::from_millis(180)).await;
    let list = sync_after_change(&app, &items_state, &store, None).await?;
    let parent = std::path::Path::new(&id)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let new_id = list
        .iter()
        .filter(|i| i.name == new_name || i.name == format!("{new_name}.lnk"))
        .find(|i| i.path.as_deref().is_some_and(|p| {
            std::path::Path::new(p).parent().map(|x| x.to_string_lossy().to_string()).unwrap_or_default() == parent
        }))
        .or_else(|| list.iter().find(|i| i.name == new_name || i.name == format!("{new_name}.lnk")))
        .map(|i| i.id.clone())
        .unwrap_or_else(|| id.clone());
    // A rename changes the path. Replace the old id in the saved order if the first pass did
    // not already resolve it.
    if new_id != id {
        replace_id(&app, &store, &id, &new_id)?;
    }
    Ok(new_id)
}

fn replace_id<R: Runtime>(
    app: &tauri::AppHandle<R>,
    store: &State<'_, std::sync::Mutex<Store>>,
    old: &str,
    new: &str,
) -> Result<(), String> {
    let mut guard = store.lock().unwrap();
    for id in &mut guard.layout.order {
        if id == old {
            *id = new.to_string();
        }
    }
    for id in &mut guard.layout.pinned {
        if id == old {
            *id = new.to_string();
        }
    }
    for id in &mut guard.layout.desktop_hidden {
        if id == old {
            *id = new.to_string();
        }
    }
    guard.save_layout().map_err(|e| e.to_string())?;
    let state = guard.state();
    drop(guard);
    app.emit("state-changed", state).map_err(|e| e.to_string())
}

/// Delete selected items into the Recycle Bin. Virtual items are skipped by `dz-shell`.
#[tauri::command]
pub async fn delete_items<R: Runtime>(
    app: tauri::AppHandle<R>,
    items_state: State<'_, Items>,
    store: State<'_, std::sync::Mutex<Store>>,
    ids: Vec<String>,
) -> Result<usize, String> {
    if crate::items::demo_mode() {
        return Ok(0);
    }
    let pidls = items::pidls_for(&items_state, &ids);
    if pidls.is_empty() {
        return Ok(0);
    }
    let n = tauri::async_runtime::spawn_blocking(move || {
        let refs: Vec<&[u8]> = pidls.iter().map(Vec::as_slice).collect();
        dz_shell::items::init_com();
        dz_shell::file_ops::delete(&refs).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    log::info!("deleted {n} item(s)");
    settle(Duration::from_millis(180)).await;
    sync_after_change(&app, &items_state, &store, None).await?;
    Ok(n)
}

/// Create a new item on the user's Desktop. `kind` is `folder`, `text` or `shortcut`.
#[tauri::command]
pub async fn create_item<R: Runtime>(
    app: tauri::AppHandle<R>,
    items_state: State<'_, Items>,
    store: State<'_, std::sync::Mutex<Store>>,
    kind: String,
    name: String,
    target: Option<String>,
) -> Result<String, String> {
    if crate::items::demo_mode() {
        return Err("demo mode is read-only".into());
    }
    let parsed = dz_shell::file_ops::NewKind::parse(&kind).ok_or("unknown item kind")?;
    let path = tauri::async_runtime::spawn_blocking(move || {
        dz_shell::items::init_com();
        dz_shell::file_ops::create(parsed, &name, target.as_deref()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    log::info!("created {path}");
    settle(Duration::from_millis(180)).await;
    sync_after_change(&app, &items_state, &store, None).await?;
    Ok(path)
}

/// Start the Shell change watcher. Called once from `setup`; all windows get the event.
pub fn start_watcher<R: Runtime>(app: tauri::AppHandle<R>) {
    let handle = app.clone();
    match dz_shell::watch::Watcher::start(move || {
        // M4: an idle poll while a full-screen app owns the screen (or our windows are
        // cloaked) is pure waste. Shell notifications still wake us on a real change.
        if crate::power::fullscreen() {
            return;
        }
        let app = handle.clone();
        tauri::async_runtime::spawn(async move {
            let items_state = app.state::<Items>();
            let store_state = app.state::<std::sync::Mutex<Store>>();
            if let Err(e) = sync_after_change(&app, &items_state, &store_state, None).await {
                log::warn!("sync after external change: {e}");
            }
        });
    }) {
        Ok(w) => {
            log::info!("desktop change watcher started (registration {:?})", w.registration_id());
            // Keep it alive for the lifetime of the app.
            app.manage(WatcherHandle(w));
        }
        Err(e) => log::error!("desktop change watcher not started: {e}"),
    }
}

struct WatcherHandle(dz_shell::watch::Watcher);

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Wait on a blocking thread: `std::thread::sleep` must not occupy an async runtime worker.
async fn settle(d: Duration) {
    let _ = tauri::async_runtime::spawn_blocking(move || std::thread::sleep(d)).await;
}
