//! `dz-shell`: DeskZen's Win32 and Windows Shell interop, with no dependency on Tauri so it
//! can be exercised from the command line (`dz-tool`) and from the watchdog.

pub mod desktop;
pub mod drag;
pub mod file_ops;
pub mod items;
pub mod keys;
pub mod link_info;
pub mod native_menu;
pub mod power;
pub mod shell_icons;
pub mod watch;
pub mod watchdog;
pub mod win;

pub use desktop::{anchor, detect_generation, resolve_icon_host, AnchorAction, Generation, IconHost};
pub use items::{DesktopItem, Rgba};
