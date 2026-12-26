//! `dz-tool`: look at what DeskZen will depend on, without a window of its own.
//!
//!   dz-tool probe                 Explorer's desktop windows and their z-order
//!   dz-tool icons                 Whether Explorer hides the desktop icons
//!   dz-tool icons hide|show       Flip it (also the repair command if DeskZen ever exits badly)
//!   dz-tool items                 The desktop view's items as JSON
//!   dz-tool trace <index>         Dump one item's raw PIDL and the terminated copy
//!   dz-tool icon <id> <out.png>   Extract one item's icon
//!   dz-tool launch <id>           Open one item the way a double-click in Explorer does
//!   dz-tool new <folder|text|shortcut> <name> [target]   Create on the user's Desktop
//!   dz-tool rename <id> <name>    Rename one desktop item through IFileOperation
//!   dz-tool delete <id>...        Delete items to the Recycle Bin
//!   dz-tool watch                 Print one line per debounced desktop change
//!   dz-tool link <path>           Resolve a .lnk's target, description and version strings
//!   dz-tool power                 Foreground full-screen / visibility probe (M4)

use std::io::Write;
use std::process::ExitCode;

use dz_shell::items;

fn usage() -> ExitCode {
    eprintln!("usage: dz-tool <probe | icons [hide|show] | items | trace <index> | icon <id> <out.png> | launch <id> | new <folder|text|shortcut> <name> [target] | rename <id> <name> | delete <id>... | watch>");
    ExitCode::from(2)
}

/// Find the current PIDL bytes for an id, so all file operations go through the same view.
fn pidl_for(id: &str) -> Option<Vec<u8>> {
    let norm = id.replace('\\', "/");
    items::enumerate().ok()?.into_iter().find(|i| i.id.replace('\\', "/") == norm).map(|i| i.pidl)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    items::init_com();
    match args.first().map(String::as_str) {
        Some("probe") => {
            for line in dz_shell::desktop::describe_desktop() {
                println!("{line}");
            }
            let progman = dz_shell::desktop::shell_window();
            for line in dz_shell::desktop::child_summary(progman) {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Some("icons") => {
            let want = match args.get(1).map(String::as_str) {
                Some("hide") => Some(true),
                Some("show") => Some(false),
                None => None,
                Some(_) => return usage(),
            };
            match want {
                None => {
                    println!("hidden={}", dz_shell::shell_icons::hidden());
                    ExitCode::SUCCESS
                }
                Some(want) => {
                    let out = dz_shell::shell_icons::set_hidden(want);
                    println!("hidden={} toggles={}", out.hidden, out.toggles);
                    if out.hidden == want { ExitCode::SUCCESS } else { ExitCode::from(1) }
                }
            }
        }
        Some("trace") => {
            let index: i32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            if let Err(e) = items::trace_item(index) {
                eprintln!("trace failed: {e}");
                return ExitCode::from(1);
            }
            ExitCode::SUCCESS
        }
        Some("menu") => {
            let names: Vec<String> = args.iter().skip(1).cloned().collect();
            match dz_shell::native_menu::show(&names, None) {
                Ok(n) => {
                    println!("native desktop menu posted at the cursor (synced {n} items)");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("menu failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("menu-dump") => {
            let Some(name) = args.get(1) else { return usage() };
            match dz_shell::native_menu::menu_items(name) {
                Ok(lines) => {
                    for line in lines {
                        println!("{line}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("menu-dump failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("menu-sync") => {
            let names: Vec<String> = args.iter().skip(1).cloned().collect();
            match dz_shell::native_menu::sync_only(&names) {
                Ok(n) => {
                    println!("synced {n} of {} names into Explorer's list view", names.len());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("menu-sync failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("items") => {
            let list = match items::enumerate() {
                Ok(list) => list,
                Err(e) => {
                    eprintln!("enumerate failed: {e}");
                    return ExitCode::from(1);
                }
            };
            let mut out = std::io::stdout().lock();
            for item in &list {
                let _ = serde_json::to_writer(&mut out, item);
                let _ = out.write_all(b"\n");
            }
            eprintln!("{} items", list.len());
            ExitCode::SUCCESS
        }
        Some("icon") if args.len() >= 3 => {
            let list = match items::enumerate() {
                Ok(list) => list,
                Err(e) => {
                    eprintln!("enumerate failed: {e}");
                    return ExitCode::from(1);
                }
            };
            let Some(item) = list.into_iter().find(|i| i.id == args[1]) else {
                eprintln!("no such item: {}", args[1]);
                return ExitCode::from(1);
            };
            let size = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(256);
            match items::icon(items::pidl_ptr(&item.pidl), size) {
                Ok(rgba) => match rgba.to_png() {
                    Ok(png) => match std::fs::write(&args[2], png) {
                        Ok(()) => {
                            println!("wrote {} ({}x{})", args[2], rgba.width, rgba.height);
                            ExitCode::SUCCESS
                        }
                        Err(e) => {
                            eprintln!("write failed: {e}");
                            ExitCode::from(1)
                        }
                    },
                    Err(e) => {
                        eprintln!("png failed: {e}");
                        ExitCode::from(1)
                    }
                },
                Err(e) => {
                    eprintln!("icon failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("launch") if args.len() >= 2 => {
            let list = match items::enumerate() {
                Ok(list) => list,
                Err(e) => {
                    eprintln!("enumerate failed: {e}");
                    return ExitCode::from(1);
                }
            };
            let Some(item) = list.into_iter().find(|i| i.id == args[1]) else {
                eprintln!("no such item: {}", args[1]);
                return ExitCode::from(1);
            };
            match items::launch(&item.pidl) {
                Ok(()) => {
                    println!("launched {}", item.name);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("launch failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("new") if args.len() >= 3 => {
            let Some(kind) = dz_shell::file_ops::NewKind::parse(&args[1]) else {
                eprintln!("unknown kind: {}", args[1]);
                return ExitCode::from(1);
            };
            match dz_shell::file_ops::create(kind, &args[2], args.get(3).map(String::as_str)) {
                Ok(path) => {
                    println!("created {path}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("create failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("rename") if args.len() >= 3 => {
            let Some(pidl) = pidl_for(&args[1]) else {
                eprintln!("no such item: {}", args[1]);
                return ExitCode::from(1);
            };
            match dz_shell::file_ops::rename(items::pidl_ptr(&pidl), &args[2]) {
                Ok(()) => {
                    println!("renamed to {}", args[2]);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("rename failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("delete") if args.len() >= 2 => {
            let mut pidls: Vec<Vec<u8>> = Vec::new();
            for id in &args[1..] {
                match pidl_for(id) {
                    Some(p) => pidls.push(p),
                    None => eprintln!("no such item: {id}"),
                }
            }
            if pidls.is_empty() {
                return ExitCode::from(1);
            }
            let refs: Vec<&[u8]> = pidls.iter().map(Vec::as_slice).collect();
            match dz_shell::file_ops::delete(&refs) {
                Ok(n) => {
                    println!("deleted {n} item(s) to the Recycle Bin");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("delete failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("drag") if args.len() >= 2 => {
            eprintln!("drag-test: arg={:?}", args[1]);
            let pidl = pidl_for(&args[1]);
            match pidl {
                Some(p) => {
                    eprintln!("drag-test: pidl {} bytes", p.len());
                    let _ = dz_shell::drag::begin(vec![p], None);
                    ExitCode::SUCCESS
                }
                None => {
                    eprintln!("drag-test: item not found");
                    ExitCode::from(1)
                }
            }
        }
        Some("power") => {
            println!("{}", serde_json::to_string_pretty(&serde_json::json!({
                "foreground_fullscreen": dz_shell::power::foreground_fullscreen(),
                "deskzen_visible": dz_shell::desktop::resolve_icon_host()
                    .map(|h| dz_shell::power::user_visible(h.host))
                    .unwrap_or(false),
            })).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Some("link") if args.len() >= 2 => {
            let info = dz_shell::link_info::link_info(&args[1]);
            println!("{}", serde_json::to_string_pretty(&serde_json::json!({
                "target": info.target,
                "description": info.description,
                "product": info.product,
                "file_description": info.file_description,
                "arguments": info.arguments,
            })).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Some("watch") => {
            use std::sync::atomic::{AtomicU32, Ordering};
            let n = std::sync::Arc::new(AtomicU32::new(0));
            println!("watching desktop changes (Ctrl+C to stop)");
            let counter = n.clone();
            match dz_shell::watch::watch_forever(move || {
                println!("change #{}", counter.fetch_add(1, Ordering::SeqCst) + 1);
                let _ = std::io::stdout().flush();
            }) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("watch failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        _ => usage(),
    }
}
