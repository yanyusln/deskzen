//! Marker file and process wait shared by DeskZen and `deskzen-watchdog`.
//!
//! DeskZen writes the marker only while Explorer's icons are hidden by it, and deletes it on
//! a clean restore. If DeskZen is killed, the marker survives; the watchdog waits for the
//! process handle to signal and then sends Explorer the "show desktop icons" command.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
};

/// Local timestamp `HH:MM:SS` for the watchdog log.
pub fn timestamp() -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
}

/// `%APPDATA%\DeskZen\watchdog.flag`.
pub fn marker_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("DeskZen").join("watchdog.flag"))
}

/// Records that DeskZen hid the desktop icons and owns their restoration.
pub fn write_marker(pid: u32) {
    if let Some(path) = marker_path() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, format!("{pid}\n"));
    }
}

/// The PID recorded in the marker, if any.
pub fn marker_owner() -> Option<u32> {
    let content = fs::read_to_string(marker_path()?).ok()?;
    content.trim().parse().ok()
}

pub fn clear_marker() {
    if let Some(path) = marker_path() {
        let _ = fs::remove_file(path);
    }
}

/// Starts `deskzen-watchdog.exe` beside the current executable, waiting for `parent_pid`.
pub fn start(parent_pid: u32) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let watchdog = exe.with_file_name("deskzen-watchdog.exe");
    if !watchdog.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("watchdog not found at {}", watchdog.display()),
        ));
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    std::process::Command::new(watchdog)
        .arg(parent_pid.to_string())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()?;
    Ok(())
}

/// Blocks until the given process exits (or disappears). A timeout keeps the watchdog from
/// hanging forever if the PID is reused or the handle cannot be opened.
pub fn wait_for_process(pid: u32) {
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return;
    };
    unsafe {
        let _ = WaitForSingleObject(handle, INFINITE);
        let _ = windows::Win32::Foundation::CloseHandle(handle);
    }
    // Give Explorer a moment to settle after the process teardown before touching its windows.
    std::thread::sleep(Duration::from_millis(200));
}
