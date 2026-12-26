//! The desktop's items as the frontend sees them, plus the icon protocol.
//!
//! The frontend addresses an item by a stable id (its path, or its item ID for virtual items
//! such as the Recycle Bin) and loads its icon from `http://deskzen-icon.localhost/<key>.png`.
//! Extraction runs on first request and is cached for the life of the process.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dz_shell::items;
use tauri::{Manager, Runtime, State};

#[derive(Default)]
pub struct Items {
    pidls: Mutex<HashMap<String, Vec<u8>>>,
    keys: Mutex<HashMap<String, String>>,
    icons: Mutex<HashMap<String, Arc<Vec<u8>>>>,
    /// Full item views from the last enumeration, for commands that need metadata only.
    views: Mutex<Vec<ItemView>>,
    /// Signature of the last item list pushed to the frontend, so an idle watcher poll does
    /// not clear the icon cache and re-render both windows.
    signature: Mutex<String>,
}

impl Items {
    /// Drop every cached PIDL and PNG so the next enumeration and icon request are fresh.
    pub fn clear(&self) {
        self.pidls.lock().unwrap().clear();
        self.keys.lock().unwrap().clear();
        self.icons.lock().unwrap().clear();
        self.views.lock().unwrap().clear();
        self.signature.lock().unwrap().clear();
    }

    pub fn signature(&self) -> String {
        self.signature.lock().unwrap().clone()
    }

    pub fn set_signature(&self, value: String) {
        *self.signature.lock().unwrap() = value;
    }

    /// After a real change, keep PIDLs/keys (the fresh list just wrote them) and drop only
    /// cached PNGs whose keys disappeared. Clearing `keys` would make the icon protocol
    /// answer 404 for every tile, and an <img> never retries on its own.
    pub fn prune_icons(&self) {
        let keys = self.keys.lock().unwrap();
        let mut icons = self.icons.lock().unwrap();
        icons.retain(|k, _| keys.contains_key(k));
    }

}

/// Cheap identity of an item list: ids plus display names, so a rename counts as a change
/// even when the parsing name (and therefore the id) stays the same in some namespaces.
pub fn signature_of(list: &[ItemView]) -> String {
    let mut s = String::with_capacity(list.len() * 48);
    for item in list {
        s.push_str(&item.id);
        s.push('\u{1f}');
        s.push_str(&item.name);
        s.push('\u{1e}');
    }
    s
}

/// Pixels of the extracted icons. Displayed at up to 84 physical px on a 150% display.
pub const ICON_PX: i32 = 128;

/// A cached PIDL for one id. File operations run on a blocking thread, so the bytes must be
/// owned there rather than borrowed from the mutex guard.
pub fn pidl_for(state: &State<'_, Items>, id: &str) -> Option<Vec<u8>> {
    state.pidls.lock().unwrap().get(id).cloned()
}

pub fn pidls_for(state: &State<'_, Items>, ids: &[String]) -> Vec<Vec<u8>> {
    let guard = state.pidls.lock().unwrap();
    ids.iter().filter_map(|id| guard.get(id).cloned()).collect()
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ItemView {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub is_folder: bool,
    pub is_filesystem: bool,
    pub is_shortcut: bool,
    /// File name of the icon under the `deskzen-icon` scheme.
    pub icon: String,
}

fn key_for(id: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.encode_utf16() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    format!("{hash:016x}")
}

pub async fn collect_items(state: &State<'_, Items>) -> Result<Vec<ItemView>, String> {
    if demo_mode() {
        let views = demo_items();
        *state.keys.lock().unwrap() = views.iter().map(|v| (v.icon.clone(), v.id.clone())).collect();
        *state.views.lock().unwrap() = views.clone();
        state.pidls.lock().unwrap().clear();
        log::debug!("demo mode: listed {} fictional items", views.len());
        return Ok(views);
    }
    items::init_com();
    // Right after startup (or right after toggling Explorer's "show desktop icons"), the
    // desktop view can briefly report zero items. Both windows enumerate on mount, so an
    // empty result must be retried rather than leaving the UI permanently blank.
    let mut list = items::enumerate().map_err(|e| e.to_string())?;
    for _ in 0..5 {
        if !list.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
        list = items::enumerate().map_err(|e| e.to_string())?;
    }
    let views: Vec<ItemView> = list
        .iter()
        .map(|i| ItemView {
            id: i.id.clone(),
            name: i.name.clone(),
            path: i.path.clone(),
            is_folder: i.is_folder,
            is_filesystem: i.is_filesystem,
            is_shortcut: i.is_shortcut,
            icon: key_for(&i.id),
        })
        .collect();
    *state.pidls.lock().unwrap() = list.iter().map(|i| (i.id.clone(), i.pidl.clone())).collect();
    *state.keys.lock().unwrap() = views.iter().map(|v| (v.icon.clone(), v.id.clone())).collect();
    *state.views.lock().unwrap() = views.clone();
    log::debug!("listed {} desktop items", views.len());
    Ok(views)
}

/// The item views from the last enumeration, without touching COM or the caches. Category
/// commands only need id/name/path/flags, so re-enumerating here would be wasted work and
/// could disturb the watcher's signature dedupe.
pub fn cached_items(state: &State<'_, Items>) -> Vec<ItemView> {
    state.views.lock().unwrap().clone()
}

#[tauri::command]
pub async fn list_items(state: State<'_, Items>) -> Result<Vec<ItemView>, String> {
    collect_items(&state).await
}

/// Opens an item the way a double-click in Explorer does.
#[tauri::command]
pub async fn launch(state: State<'_, Items>, id: String) -> Result<(), String> {
    let pidl = state.pidls.lock().unwrap().get(&id).cloned().ok_or("unknown item")?;
    items::init_com();
    log::info!("launch {id}");
    items::launch(&pidl).map_err(|e| e.to_string())
}

/// Extracted PNGs live in `Items::icons` for the life of the process, so the HTTP layer
/// never needs to cache anything. `no-store` keeps a transient 404/500 (or an icon from an
/// older build) out of WebView2's persistent cache: an `<img>` never retries by itself.
fn respond(status: u16, content_type: &'static str, body: Vec<u8>) -> tauri::http::Response<Vec<u8>> {
    let cache = "no-store";
    tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", content_type)
        .header("Cache-Control", cache)
        .body(body)
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

pub fn icon_protocol<R: Runtime>(
    ctx: tauri::UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let path = request.uri().path();
    let key = path.trim_start_matches('/').trim_end_matches(".png").to_string();
    let state = ctx.app_handle().state::<Items>();
    if demo_mode() {
        return match demo_icon_png(&key) {
            Some(png) => respond(200, "image/png", png),
            None => respond(404, "text/plain", b"unknown demo icon".to_vec()),
        };
    }
    if let Some(png) = state.icons.lock().unwrap().get(&key).cloned() {
        return respond(200, "image/png", (*png).clone());
    }
    let id = state.keys.lock().unwrap().get(&key).cloned();
    let Some(id) = id else {
        return respond(404, "text/plain", b"unknown icon".to_vec());
    };
    let pidl: Option<Vec<u8>> = state.pidls.lock().unwrap().get(&id).cloned();
    let Some(pidl) = pidl else {
        log::warn!("icon protocol: no pidl for {id} (key {key})");
        return respond(404, "text/plain", b"unknown item".to_vec());
    };
    log::debug!("icon protocol: extract {id} (key {key})");
    // Serialised on one STA thread: concurrent Shell icon extraction falls back to the
    // generic document icon for some shortcuts (see `items::icon_serial`).
    let rgba = match items::icon_serial(pidl, ICON_PX) {
        Ok(rgba) => rgba,
        Err(e) => {
            log::warn!("icon protocol: extract {id}: {e}");
            return respond(500, "text/plain", e.into_bytes());
        }
    };
    let png = match rgba.to_png() {
        Ok(png) => Arc::new(png),
        Err(e) => return respond(500, "text/plain", e.to_string().into_bytes()),
    };
    state.icons.lock().unwrap().insert(key, png.clone());
    respond(200, "image/png", (*png).clone())
}

// ---------------------------------------------------------------------------
// Safe documentation / screenshot mode (`DESKZEN_DEMO=1`).
//
// Everything shown comes from the hardcoded fictional catalogue below and the
// abstract icons generated by `demo_icon_png`. No real desktop item is ever
// enumerated, launched, dragged, or given a context menu; no layout or settings
// file is read or written. This makes it safe to capture README screenshots on
// a personal machine without exposing files, apps, wallpaper or account names.
// ---------------------------------------------------------------------------

/// Whether DeskZen was launched with `DESKZEN_DEMO=1`.
pub fn demo_mode() -> bool {
    std::env::var_os("DESKZEN_DEMO").is_some()
}

/// (id, display name, category, is_folder, is_filesystem, is_shortcut)
const DEMO_CATALOGUE: &[(&str, &str, &str, bool, bool, bool)] = &[
    // Five pinned capsules (fictional, brand-free).
    ("demo:chat", "即时沟通", "social", false, true, true),
    ("demo:board", "协作看板", "social", false, true, true),
    ("demo:notes", "灵感便签", "social", false, true, true),
    ("demo:tunes", "音乐盒", "media", false, true, true),
    ("demo:library", "资料库", "files", true, true, false),
    // 沟通与助手
    ("demo:assistant", "智能助手", "social", false, true, true),
    ("demo:meeting", "语音会议", "social", false, true, true),
    // 开发与设计
    ("demo:editor", "代码工作台", "dev", false, true, true),
    ("demo:api", "接口调试", "dev", false, true, true),
    ("demo:vcs", "版本管理", "dev", false, true, true),
    ("demo:container", "容器环境", "dev", false, true, true),
    ("demo:canvas", "界面设计", "dev", false, true, true),
    // 游戏
    ("demo:gamehub", "游戏中心", "game", false, true, true),
    ("demo:strategy", "策略世界", "game", false, true, true),
    ("demo:boardgame", "棋牌合集", "game", false, true, true),
    // 影音与娱乐
    ("demo:player", "影音播放器", "media", false, true, true),
    ("demo:studio", "剪辑工坊", "media", false, true, true),
    ("demo:gallery", "相册", "media", false, true, true),
    // 文件与资料
    ("demo:doc", "项目文档", "files", false, true, false),
    ("demo:minutes", "会议纪要", "files", false, true, false),
    ("demo:design", "设计稿", "files", false, true, false),
    ("demo:archive", "归档包", "files", false, true, false),
    ("demo:assets", "素材文件夹", "files", true, true, false),
    ("demo:guide", "使用指南", "files", false, true, false),
    // 系统工具
    ("demo:settings", "系统设置", "system", false, true, true),
    ("demo:disk", "磁盘管理", "system", false, true, true),
    ("demo:shield", "安全防护", "system", false, true, true),
    // 其他
    ("demo:weather", "天气", "other", false, true, true),
    ("demo:calendar", "日历", "other", false, true, true),
    ("demo:calc", "计算器", "other", false, true, true),
];

/// Three abstract items shown on the desktop in demo screenshots.
const DEMO_DESKTOP_VISIBLE: &[&str] = &["demo:notes", "demo:doc", "demo:assets"];

fn demo_items() -> Vec<ItemView> {
    DEMO_CATALOGUE
        .iter()
        .enumerate()
        .map(|(i, (id, name, _, is_folder, is_filesystem, is_shortcut))| ItemView {
            id: (*id).into(),
            name: (*name).into(),
            path: None,
            is_folder: *is_folder,
            is_filesystem: *is_filesystem,
            is_shortcut: *is_shortcut,
            icon: format!("demo:{i}"),
        })
        .collect()
}

/// A completely in-memory layout for demo mode; never touches the user's layout.json.
pub fn demo_layout() -> crate::store::Layout {
    let all: Vec<String> = DEMO_CATALOGUE.iter().map(|e| e.0.to_string()).collect();
    let visible: std::collections::HashSet<&str> = DEMO_DESKTOP_VISIBLE.iter().copied().collect();
    crate::store::Layout {
        order: all.clone(),
        pinned: DEMO_CATALOGUE[..5].iter().map(|e| e.0.to_string()).collect(),
        overrides: Default::default(),
        boxes: Vec::new(),
        desktop_hidden: all
            .into_iter()
            .filter(|id| !visible.contains(id.as_str()))
            .collect(),
    }
}

/// Category assignments matching the fictional catalogue, without loading user rules.
pub fn demo_categories() -> Vec<crate::classify::Assignment> {
    DEMO_CATALOGUE
        .iter()
        .map(|e| crate::classify::Assignment {
            id: e.0.into(),
            category: e.2.into(),
        })
        .collect()
}

/// Render a brand-free abstract tile icon (rounded square + geometric glyph) as PNG.
fn demo_icon_png(key: &str) -> Option<Vec<u8>> {
    let idx: usize = key.strip_prefix("demo:")?.parse().ok()?;
    const PALETTE: [(u8, u8, u8); 12] = [
        (63, 169, 245),
        (96, 195, 138),
        (246, 179, 76),
        (235, 108, 124),
        (154, 133, 240),
        (74, 199, 205),
        (233, 141, 88),
        (122, 162, 247),
        (199, 139, 214),
        (104, 196, 166),
        (242, 157, 138),
        (139, 178, 112),
    ];
    let (cr, cg, cb) = PALETTE[idx % PALETTE.len()];
    const W: usize = 128;
    let mut buf = vec![0u8; W * W * 4];
    // Rounded square with subtle top-left highlight.
    for y in 0..W {
        for x in 0..W {
            let dx = if x < 26 { 26 - x } else if x >= W - 26 { x - (W - 26) } else { 0 };
            let dy = if y < 26 { 26 - y } else if y >= W - 26 { y - (W - 26) } else { 0 };
            if dx * dx + dy * dy > 26 * 26 {
                continue;
            }
            let shade = if y < 40 { 14 } else if y > 100 { -10 } else { 0 };
            let o = (y * W + x) * 4;
            buf[o] = cr.saturating_add_signed(shade);
            buf[o + 1] = cg.saturating_add_signed(shade);
            buf[o + 2] = cb.saturating_add_signed(shade);
            buf[o + 3] = 245;
        }
    }
    let paint = |buf: &mut Vec<u8>, x: usize, y: usize, alpha: u8| {
        if x < W && y < W {
            let o = (y * W + x) * 4;
            buf[o] = 255;
            buf[o + 1] = 252;
            buf[o + 2] = 245;
            buf[o + 3] = alpha;
        }
    };
    match idx % 6 {
        0 => {
            // Circle
            for y in 34..94 {
                for x in 34..94 {
                    if (x as i32 - 64).pow(2) + (y as i32 - 64).pow(2) <= 28 * 28 {
                        paint(&mut buf, x, y, 240);
                    }
                }
            }
        }
        1 => {
            // Rounded inner square frame
            for y in 36..92 {
                for x in 36..92 {
                    let ix = x as i32;
                    let iy = y as i32;
                    let edge = x < 44 || x >= 84 || y < 44 || y >= 84;
                    let cx = if ix < 44 { 44 } else if ix >= 84 { 84 } else { ix };
                    let cy = if iy < 44 { 44 } else if iy >= 84 { 84 } else { iy };
                    let corner = (ix - cx) * (ix - cx) + (iy - cy) * (iy - cy) > 64;
                    if edge && !corner {
                        paint(&mut buf, x, y, 240);
                    }
                }
            }
        }
        2 => {
            // Triangle
            for y in 34..94 {
                let half = ((y - 34) * 30 / 60) as isize;
                for x in (64 - half).max(0) as usize..=(64 + half).min(W as isize - 1) as usize {
                    if y > 86 && (x + y) % 3 == 0 {
                        continue;
                    }
                    paint(&mut buf, x, y, 240);
                }
            }
        }
        3 => {
            // Ring
            for y in 30..98 {
                for x in 30..98 {
                    let d2 = (x as i32 - 64).pow(2) + (y as i32 - 64).pow(2);
                    if (20 * 20..32 * 32).contains(&d2) {
                        paint(&mut buf, x, y, 240);
                    }
                }
            }
        }
        4 => {
            // Three horizontal bars
            for (y0, x1) in [(38, 88), (58, 96), (78, 80)] {
                for y in y0..y0 + 10 {
                    for x in 32..x1 {
                        paint(&mut buf, x, y, 240);
                    }
                }
            }
        }
        _ => {
            // Diamond
            for y in 32..96 {
                let half = 30 - (y as i32 - 64).abs();
                if half <= 0 {
                    continue;
                }
                for x in (64 - half) as usize..=(64 + half) as usize {
                    if (x as i32 - 64).abs() + (y as i32 - 64).abs() > 30 {
                        continue;
                    }
                    paint(&mut buf, x as usize, y, 240);
                }
            }
        }
    }
    let mut out = Vec::new();
    let ok = {
        let mut enc = png::Encoder::new(&mut out, W as u32, W as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        match enc.write_header() {
            Ok(mut writer) => writer.write_image_data(&buf).is_ok(),
            Err(_) => false,
        }
    };
    if ok { Some(out) } else { None }
}
