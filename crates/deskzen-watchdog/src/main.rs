//! Shows Explorer's desktop icons again if DeskZen died without restoring them.

use std::io::Write;

fn note(line: &str) {
    let path = std::env::var_os("APPDATA")
        .map(|base| std::path::PathBuf::from(base).join("DeskZen").join("logs").join("watchdog.log"));
    if let Some(path) = path {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{} {line}", dz_shell::watchdog::timestamp());
        }
    }
}

fn main() {
    let pid = std::env::args().nth(1).and_then(|s| s.parse::<u32>().ok());
    note(&format!("start pid={pid:?} appdata={:?}", std::env::var_os("APPDATA")));
    if let Some(pid) = pid {
        dz_shell::watchdog::wait_for_process(pid);
    }
    let owner = dz_shell::watchdog::marker_owner();
    note(&format!("parent exited; marker_owner={owner:?}"));
    if owner != pid {
        return;
    }
    dz_shell::items::init_com();
    // Explorer applies WM_COMMAND 0x7402 on its own thread. A single attempt can be dropped
    // while the shell is tearing down a process or restarting; loop until the setting reads
    // back as visible, with a hard cap so a broken desktop cannot hang a detached watchdog.
    let mut out = dz_shell::shell_icons::set_hidden(false);
    for _ in 0..8 {
        if !out.hidden {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
        out = dz_shell::shell_icons::set_hidden(false);
    }
    note(&format!("restored native icons hidden={} toggles={}", out.hidden, out.toggles));
    if out.hidden {
        note("WARNING: native icons still hidden after all retries");
        return; // keep the marker so the next DeskZen launch recovers on startup
    }
    dz_shell::watchdog::clear_marker();
    note(&format!("marker cleared: exists={}", dz_shell::watchdog::marker_owner().is_some()));
}
