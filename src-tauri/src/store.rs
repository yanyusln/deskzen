//! Persistent layout and settings for DeskZen.
//!
//! Both files live in `%APPDATA%\DeskZen\` and are written atomically (temp file + rename),
//! keeping one `.bak` copy of the previous version so a crash mid-write cannot lose a user's
//! arrangement.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::items::ItemView;

/// M5 desktop partition box: a titled, collapsible glass panel that holds a subset of desktop
/// items. The items keep their ids (paths / virtual keys) and are rendered inside the box
/// instead of the free icon grid. Position and width are logical CSS pixels of the scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartitionBox {
    pub id: String,
    pub name: String,
    /// Item ids held by this box, in display order.
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default = "default_box_w")]
    pub w: f64,
    #[serde(default)]
    pub collapsed: bool,
}

fn default_box_w() -> f64 {
    248.0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Layout {
    /// Desktop item IDs in grid order (column-major, matching Explorer's fill direction).
    #[serde(default)]
    pub order: Vec<String>,
    /// Up to 5 item IDs pinned to the middle of the top dock.
    #[serde(default)]
    pub pinned: Vec<String>,
    /// M3: per-item category overrides chosen by the user in the category drawer. These beat
    /// every automatic rule forever (technical design 6.7).
    #[serde(default)]
    pub overrides: HashMap<String, String>,
    /// M5: user partition boxes on the desktop.
    #[serde(default)]
    pub boxes: Vec<PartitionBox>,
    /// Pre-existing desktop item ids kept off the desktop grid (they still live in the Dock).
    /// Anything created after this baseline is shown on the desktop as a real Shell item, so
    /// native "新建 → 文本文档" from the blank desktop is visible immediately.
    #[serde(default)]
    pub desktop_hidden: Vec<String>,
}

/// Folder holding layout.json, settings.json, category-rules.json and the watchdog marker.
pub fn dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("DeskZen")
}

fn default_on() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Show icon names beneath their tiles.
    #[serde(default = "default_on")]
    pub show_labels: bool,
    /// Ambient gold dust over the transparent scene (no wallpaper access).
    #[serde(default = "default_on")]
    pub ambience: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_labels: true,
            ambience: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    pub layout: Layout,
    pub settings: Settings,
}

pub struct Store {
    dir: PathBuf,
    pub layout: Layout,
    pub settings: Settings,
}

impl Store {
    pub fn load() -> Self {
        let dir = dir();
        let _ = fs::create_dir_all(&dir);
        daily_backup(&dir);
        let layout = load_json(&dir.join("layout.json")).unwrap_or_default();
        let settings = load_json(&dir.join("settings.json")).unwrap_or_default();
        Self {
            dir,
            layout,
            settings,
        }
    }

    /// Pure in-memory store for `DESKZEN_DEMO=1` screenshot mode; touches no user files.
    pub fn demo() -> Self {
        Self {
            dir: std::env::temp_dir(),
            layout: crate::items::demo_layout(),
            settings: Settings::default(),
        }
    }

    pub fn state(&self) -> State {
        State {
            layout: self.layout.clone(),
            settings: self.settings.clone(),
        }
    }

    pub fn save_layout(&self) -> std::io::Result<()> {
        save_json(&self.dir.join("layout.json"), &self.layout)
    }

    pub fn save_settings(&self) -> std::io::Result<()> {
        save_json(&self.dir.join("settings.json"), &self.settings)
    }
}

/// Keep one copy per calendar day of the last good layout, so a corrupted file can be rolled
/// back to yesterday's arrangement. Called once at startup; the `.bak` from atomic writes
/// still covers a crash mid-write.
fn daily_backup(dir: &PathBuf) {
    let src = dir.join("layout.json");
    if !src.exists() {
        return;
    }
    let day = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86_400;
    let dest = dir.join("backups").join(format!("layout-{day}.json"));
    if dest.exists() {
        return;
    }
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::copy(&src, &dest);
    // Cap the history at 7 days so the config folder stays small.
    if let Ok(entries) = fs::read_dir(dest.parent().unwrap()) {
        let mut files: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).map(|n| n.starts_with("layout-")).unwrap_or(false))
            .collect();
        files.sort();
        while files.len() > 7 {
            let _ = fs::remove_file(files.remove(0));
        }
    }
}

fn load_json<T: Default + serde::de::DeserializeOwned>(path: &PathBuf) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_json<T: Serialize>(path: &PathBuf, value: &T) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let bak = path.with_extension("json.bak");
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    fs::write(&tmp, text)?;
    if path.exists() {
        let _ = fs::copy(path, &bak);
    }
    fs::rename(&tmp, path)
}

/// Make a persisted order match the current desktop items: keep known positions (including
/// empty drag targets), drop stale ids, and append new items in Explorer order.
pub fn reconcile(order: &[String], items: &[ItemView]) -> Vec<String> {
    let present: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    let mut out: Vec<String> = order
        .iter()
        .filter(|id| id.is_empty() || present.contains(&id.as_str()))
        .cloned()
        .collect();
    while out.last().map(|s| s.is_empty()).unwrap_or(false) {
        out.pop();
    }
    for id in present {
        if !out.iter().any(|x| x == id) {
            out.push(id.to_string());
        }
    }
    out
}

/// Keep partition boxes consistent with the current desktop items: remove ids that no longer
/// exist and make sure one item cannot be in two boxes (first box wins). Returns true when
/// anything changed. Empty boxes are kept: the user may still be filling them.
pub fn reconcile_boxes(boxes: &mut [PartitionBox], items: &[ItemView]) -> bool {
    let present: std::collections::HashSet<&str> =
        items.iter().map(|i| i.id.as_str()).collect();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut changed = false;
    for b in boxes.iter_mut() {
        let before = b.items.len();
        b.items
            .retain(|id| present.contains(id.as_str()) && seen.insert(id.clone()));
        if b.items.len() != before {
            changed = true;
        }
    }
    changed
}

/// Item ids currently held by any partition box.
pub fn boxed_ids(boxes: &[PartitionBox]) -> std::collections::HashSet<String> {
    boxes.iter().flat_map(|b| b.items.iter().cloned()).collect()
}

/// Produce an order for "一键整理" (`standard`) or "按类型分组" (`type`).
pub fn arrange(items: &[ItemView], mode: &str) -> Vec<String> {
    let mut sorted: Vec<&ItemView> = items.iter().collect();
    match mode {
        "type" => sorted.sort_by_key(|i| (group_rank(i), i.name.to_lowercase())),
        _ => {} // standard: Explorer's own enumeration order
    }
    sorted.into_iter().map(|i| i.id.clone()).collect()
}

fn group_rank(item: &ItemView) -> u8 {
    if item.is_shortcut {
        0 // applications
    } else if item.is_folder {
        1 // folders
    } else if item.is_filesystem {
        2 // documents and other files
    } else {
        3 // virtual system items
    }
}

/// Default dock pins: the first five shortcuts in Explorer order.
pub fn default_pins(items: &[ItemView]) -> Vec<String> {
    items
        .iter()
        .filter(|i| i.is_shortcut)
        .take(5)
        .map(|i| i.id.clone())
        .collect()
}
