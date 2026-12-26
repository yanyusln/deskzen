//! M3 local classification rule engine. No model, no network: offline, instant, explainable.
//!
//! Priority (technical design 6.7): user override -> virtual item -> folder -> shortcut
//! (resolved target's ProductName / FileDescription / exe name against the product feature
//! table, then keyword fallback) -> ordinary file (always 文件与资料) -> other.
//!
//! Rules live in `%APPDATA%\DeskZen\category-rules.json` so they can be extended by hand;
//! the file is created from built-in defaults on first run and upgraded when the built-in
//! rule version increases. User overrides live in `layout.json` alongside the grid order
//! and dock pins.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::items::ItemView;
use crate::store;

pub const CATEGORIES: &[(&str, &str, &str)] = &[
    ("social", "沟通与助手", "聊天 · AI 助手"),
    ("dev", "开发与设计", "IDE · 设计工具"),
    ("game", "游戏", "游戏平台 · 游戏"),
    ("media", "影音与娱乐", "影音 · 剪辑"),
    ("files", "文件与资料", "文件夹 · 文档"),
    ("system", "系统工具", "系统 · 设置"),
    ("other", "其他", "未归类"),
];

/// Bump when the built-in feature/extension tables change so existing installations pick up
/// the new categories instead of staying on their older `category-rules.json` forever.
pub const RULES_VERSION: u32 = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeatureSet {
    pub category: String,
    pub words: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionSet {
    pub category: String,
    pub exts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryRules {
    pub version: u32,
    pub features: Vec<FeatureSet>,
    pub extensions: Vec<ExtensionSet>,
}

impl CategoryRules {
    pub fn defaults() -> Self {
        Self {
            version: RULES_VERSION,
            // Specific domains first (media / game / dev / system), social last: broad
            // social keywords like "qq" must never swallow QQ音乐 or QQ游戏.
            features: vec![
                FeatureSet {
                    category: "media".into(),
                    words: words(&[
                        "剪映", "capcut", "premiere", "potplayer", "vlc", "spotify", "netflix",
                        "bilibili", "b站", "qq音乐", "qqmusic", "音乐", "网易云", "酷狗", "kugou",
                        "酷我", "kuwo", "youtube", "obs", "wallpaper", "爱奇艺", "腾讯视频",
                        "优酷", "芒果", "抖音", "快手", "foobar", "aimp", "kmplayer", "mpv",
                        "da vinci", "davinci", "after effects", "audition", "fl studio",
                        "flstudio", "cubase", "ableton",
                    ]),
                },
                FeatureSet {
                    category: "game".into(),
                    words: words(&[
                        "steam", "steamclient", "steamcommunity", "wegame", "epic", "epic games",
                        "uplay", "ubisoft", "battle.net", "blizzard", "暴雪", "origin", "gog",
                        "xbox", "playstation", "nintendo", "rockstar", "riot", "game", "游戏",
                        "gaming", "小黑盒", "heybox", "雷神加速器", "雷电模拟器", "雷电多开器",
                        "加速器", "模拟器", "state of decay", "英雄联盟", "league of legends",
                        "lol", "dota", "cs2", "counter-strike", "原神", "genshin", "mihoyo",
                        "腾讯游戏", "网易游戏", "游戏平台",
                    ]),
                },
                FeatureSet {
                    category: "dev".into(),
                    words: words(&[
                        "code", "vscode", "visual studio", "idea", "jetbrains", "qoder", "cursor", "trae",
                        "git", "github", "figma", "sketch", "photoshop", "apifox", "postman",
                        "docker", "node", "python", "clash", "verge", "cc switch", "zcode",
                        "sublime", "webstorm", "android studio", "androidstudio", "pycharm",
                        "goland", "rust", "cargo", "intellij", "navicat", "dbeaver", "postgresql",
                        "mysql", "redis", "mongodb", "vmware", "wsl", "terminal", "powershell",
                        " blender", "blender", "unity", "unreal", " illustrator", "illustrator",
                        "lightroom", "axure", "mastergo", "即时设计", "蓝湖", "codebuddy",
                    ]),
                },
                FeatureSet {
                    category: "system".into(),
                    words: words(&[
                        "回收站", "recycle", "此电脑", "计算机", "网络", "control panel",
                        "控制面板", "cmd", "任务管理器", "nvidia", "设置", "settings",
                        "设备管理器", "注册表", "regedit", "disk", "磁盘", "cpu-z", "hwinfo",
                        "驱动", "driver", "windows tools", "系统", "system", "msconfig",
                    ]),
                },
                FeatureSet {
                    category: "social".into(),
                    words: words(&[
                        "微信", "wechat", "qq.lnk", "qq.exe", "腾讯qq", "飞书", "lark", "钉钉",
                        "telegram", "discord", "豆包", "doubao", "deepseek", "chatgpt", "ima",
                        "workbuddy", "copilot", "助手", "assistant", "yuanbao", "元宝", "kimi",
                        "通义", "qwen", "千问", "claude", "gemini", "poe", "slack", "teams",
                        "zoom", "foxmail", "outlook", "thunderbird",
                    ]),
                },
            ],
            // Every non-shortcut file with an extension belongs to 文件与资料, regardless of
            // whether it is a .txt, .html, .mp4 or .exe. Keeping all extensions in one set
            // makes the rule table self-describing and still user-extensible.
            extensions: vec![ExtensionSet {
                category: "files".into(),
                exts: words(&[
                    "txt", "doc", "docx", "pdf", "xls", "xlsx", "ppt", "pptx", "md", "csv",
                    "rtf", "odt", "wps", "et", "dps", "json", "xml", "log", "epub", "mobi",
                    "ini", "yaml", "yml", "toml", "html", "htm", "css", "scss", "vue",
                    "svelte", "rs", "ts", "tsx", "js", "jsx", "py", "go", "java", "c",
                    "cpp", "h", "hpp", "cs", "rb", "php", "swift", "kt", "sql", "sh", "ps1",
                    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "mp3", "flac", "wav",
                    "aac", "m4a", "jpg", "jpeg", "png", "gif", "bmp", "webp", "psd", "ai",
                    "svg", "m3u", "m3u8", "torrent", "zip", "rar", "7z", "backup", "exe",
                    "msi", "bat", "cmd", "reg", "dll", "sys", "inf",
                ]),
            }],
        }
    }

    fn path() -> PathBuf {
        store::dir().join("category-rules.json")
    }

    /// Load user-editable rules, writing the built-in defaults on first run and upgrading
    /// stale rule files whenever the built-in version increases. A malformed hand-edited
    /// file must not break classification, so it falls back to defaults.
    pub fn load() -> Self {
        let path = Self::path();
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(rules) = serde_json::from_str::<Self>(&text) {
                if rules.version >= RULES_VERSION {
                    return rules;
                }
                log::info!(
                    "upgrading category-rules.json from v{} to v{RULES_VERSION}",
                    rules.version
                );
            } else {
                log::warn!("category-rules.json is invalid; using built-in defaults");
            }
        }
        let defaults = Self::defaults();
        if let Ok(text) = serde_json::to_string_pretty(&defaults) {
            let _ = fs::write(&path, text);
        }
        defaults
    }
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.trim().to_lowercase()).collect()
}

/// A shortcut's resolved identity, cached by `.lnk` path. Resolving 50 shortcuts is cheap
/// once but involves COM and a version-resource read for each, so keep the result.
static LINK_CACHE: Mutex<Option<HashMap<String, dz_shell::link_info::LinkInfo>>> = Mutex::new(None);

fn link_info(path: &str) -> dz_shell::link_info::LinkInfo {
    if let Some(hit) = LINK_CACHE.lock().unwrap().as_ref().and_then(|m| m.get(path)) {
        return hit.clone();
    }
    let info = dz_shell::link_info::link_info(path);
    LINK_CACHE
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(path.to_string(), info.clone());
    info
}

pub fn invalidate_link_cache() {
    *LINK_CACHE.lock().unwrap() = None;
}

fn valid_category(id: &str) -> bool {
    CATEGORIES.iter().any(|c| c.0 == id)
}

/// Decide one item's category. `overrides` maps item id -> category id and always wins.
pub fn category_of(item: &ItemView, rules: &CategoryRules, overrides: &HashMap<String, String>) -> String {
    if let Some(cat) = overrides.get(&item.id) {
        if valid_category(cat) {
            return cat.clone();
        }
    }
    let name = item.name.to_lowercase();
    let path = item.path.as_deref().unwrap_or("").to_lowercase();

    // 2. Virtual items (Recycle Bin, This PC, Network...).
    if !item.is_filesystem || path.starts_with("::{") {
        return "system".into();
    }
    // 3. Folders.
    if item.is_folder {
        return "files".into();
    }
    // 4. Shortcuts: resolve the target and match product / description / exe name / keywords.
    if item.is_shortcut {
        let info = if path.ends_with(".lnk") {
            link_info(item.path.as_deref().unwrap_or(""))
        } else {
            dz_shell::link_info::LinkInfo::default()
        };
        let exe = std::path::Path::new(&info.target)
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let text = format!(
            "{} {} {} {} {} {}",
            name, path, exe, info.product, info.file_description, info.description
        )
        .to_lowercase();
        // Product-name / file-description / exe-name matches are tried against the whole
        // feature table first; the concatenated `text` also covers keyword-only fallbacks.
        for set in &rules.features {
            if set.words.iter().any(|w| !w.is_empty() && text.contains(w)) {
                return set.category.clone();
            }
        }
        // A shortcut to a document (e.g. a .docx shortcut) belongs with 文件与资料; an
        // application shortcut with no matching feature stays "其他" rather than a document.
        let target_ext = std::path::Path::new(&info.target)
            .extension()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if matches!(target_ext.as_str(), "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pdf" | "txt" | "md" | "zip" | "rar" | "7z") {
            return "files".into();
        }
        if !info.target.is_empty() || path.ends_with(".lnk") || path.ends_with(".url") {
            return "other".into();
        }
    }
    // 5. Ordinary files: any file with an extension (including .html, .mp4, .exe) belongs to
    //    文件与资料. The extension table is kept for user overrides but defaults to `files`.
    let ext = std::path::Path::new(&path)
        .extension()
        .or_else(|| std::path::Path::new(&name).extension())
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !ext.is_empty() {
        for set in &rules.extensions {
            if set.exts.iter().any(|e| e == &ext) {
                return set.category.clone();
            }
        }
        return "files".into();
    }
    // 6. Nothing matched.
    "other".into()
}

/// A single assignment as the frontend sees it.
#[derive(Debug, Clone, Serialize)]
pub struct Assignment {
    pub id: String,
    pub category: String,
}

pub fn classify(items: &[ItemView], overrides: &HashMap<String, String>) -> Vec<Assignment> {
    let rules = CategoryRules::load();
    let out: Vec<Assignment> = items
        .iter()
        .map(|i| Assignment {
            id: i.id.clone(),
            category: category_of(i, &rules, overrides),
        })
        .collect();
    let summary = CATEGORIES
        .iter()
        .map(|c| format!("{}={}", c.0, out.iter().filter(|a| a.category == c.0).count()))
        .collect::<Vec<_>>()
        .join(" ");
    log::info!("classified {} items: {} (overrides={})", out.len(), summary, overrides.len());
    out
}
