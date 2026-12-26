//! Watching the desktop for changes made outside DeskZen.
//!
//! Two sources feed one debounce gate:
//! * `SHChangeNotifyRegister` on the user Desktop and Public Desktop PIDLs — covers everything
//!   the Shell broadcasts, including virtual items;
//! * `ReadDirectoryChangesW` on the two real folders — fallback for changes the Shell does not
//!   broadcast, and for Explorer restarts that silently drop the registration.
//!
//! **Thread layout matters.** `SHChangeNotifyRegister` sends a synchronous message to the
//! window it registers. If the registering thread is also the thread that owns the window and
//! has not started pumping yet, the call deadlocks. So the window's thread pumps from the
//! moment the window exists, while registration happens on the calling thread.
//!
//! Self-triggered changes are deliberately not filtered: re-enumerating after our own rename
//! is harmless and keeps the layout reconciliation honest.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE,
    FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResultEx, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, SCNRT_ENABLE, SHCNE_ASSOCCHANGED,
    SHCNE_ATTRIBUTES, SHCNE_CREATE, SHCNE_DELETE, SHCNE_MKDIR, SHCNE_RENAMEFOLDER,
    SHCNE_RENAMEITEM, SHCNE_RMDIR, SHCNE_UPDATEDIR, SHCNE_UPDATEIMAGE, SHCNE_UPDATEITEM,
    SHCNF_IDLIST, SHCNRF_NewDelivery, SHCNRF_ShellLevel, SHChangeNotify,
    SHChangeNotifyDeregister, SHChangeNotifyEntry, SHChangeNotifyRegister,
    SHChangeNotifyRegisterThread, SHGetKnownFolderIDList, SHGetKnownFolderPath,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
    PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage, WM_APP, WM_DESTROY, WM_QUIT,
    WNDCLASSW, DestroyWindow,
};

use crate::items;

const WM_SHELL_CHANGE: u32 = WM_APP + 1;
const WM_STOP: u32 = WM_APP + 2;

/// Wait after the last notification before telling the app to re-enumerate.
const DEBOUNCE: Duration = Duration::from_millis(220);
/// Idle re-check of the item snapshot, so a missed notification cannot leave the view stale.
const POLL: Duration = Duration::from_millis(3000);

/// Shared between the window thread and the watcher handle.
#[derive(Default)]
struct Signals {
    stop: bool,
    /// Set by the window thread after the Shell registration is installed.
    ready: bool,
    /// Number of Shell notifications received (for one-line CLI output).
    shell_hits: u64,
}

pub struct Watcher {
    hwnd: usize,
    signals: Arc<Mutex<Signals>>,
    /// Kept so the window thread can deregister on stop.
    registration: Arc<Mutex<Option<u32>>>,
}

impl Watcher {
    /// `on_change` runs on the window thread: keep it cheap (emit an event, do not enumerate).
    pub fn start(on_change: impl Fn() + Send + 'static) -> windows::core::Result<Self> {
        items::init_com();
        let (tx, rx) = std::sync::mpsc::channel();
        let (change_tx, change_rx) = std::sync::mpsc::channel::<()>();
        let signals = Arc::new(Mutex::new(Signals::default()));
        let registration: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));

        let s = signals.clone();
        let reg = registration.clone();
        let register_signals = signals.clone();
        std::thread::Builder::new()
            .name("dz-shell-watch".into())
            .spawn(move || {
                // The window thread pumps from the moment the window exists. The Shell's
                // synchronous registration message must never find this thread blocked.
                let result = create_window();
                match result {
                    Ok(hwnd) => {
                        let hwnd_value = hwnd.0 as usize;
                        // Registration runs on its own thread once the pump is live.
                        let s2 = register_signals;
                        let r2 = reg.clone();
                        std::thread::spawn(move || {
                            unsafe { SHChangeNotifyRegisterThread(SCNRT_ENABLE) };
                            match register(HWND(hwnd_value as *mut _)) {
                                Ok(id) => {
                                    *r2.lock().unwrap() = Some(id);
                                    s2.lock().unwrap().ready = true;
                                }
                                Err(e) => {
                                    eprintln!("[dz-watch] registration failed: {e}");
                                    s2.lock().unwrap().stop = true;
                                }
                            }
                        });
                        let _ = tx.send(Ok(hwnd_value));
                        pump(hwnd, on_change, s, reg, change_rx);
                    }
                    Err(e) => {
                        let _ = tx.send(Err(windows::core::Error::new(e.code(), e.to_string())));
                    }
                }
            })
            .map_err(|e| windows::core::Error::new(windows::core::HRESULT::from_win32(1), e.to_string()))?;
        let hwnd = rx.recv().map_err(|e| {
            windows::core::Error::new(windows::core::HRESULT::from_win32(1), e.to_string())
        })??;
        // Fallback directory watches on their own thread: CreateFileW on a Desktop folder can
        // block for seconds while Explorer is busy, and the window thread must keep pumping.
        spawn_dir_watch(change_tx);
        Ok(Self { hwnd, signals, registration })
    }

    pub fn stop(&self) {
        self.signals.lock().unwrap().stop = true;
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_STOP, WPARAM(0), LPARAM(0));
        }
    }

    pub fn registration_id(&self) -> Option<u32> {
        *self.registration.lock().unwrap()
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn create_window() -> windows::core::Result<HWND> {
    items::init_com();
    let class: Vec<u16> = "DeskZenShellNotifyWindow".encode_utf16().chain(Some(0)).collect();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        lpszClassName: windows::core::PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&wc) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    unsafe {
        CreateWindowExW(
            Default::default(),
            windows::core::PCWSTR(class.as_ptr()),
            windows::core::PCWSTR::null(),
            Default::default(),
            0, 0, 0, 0,
            None,
            None,
            None,
            None,
        )
    }
}

/// Registers the Shell notifications. Runs on the calling thread, never on the window's thread.
fn register(hwnd: HWND) -> windows::core::Result<u32> {
    let user = unsafe { SHGetKnownFolderIDList(&FOLDERID_Desktop, 0, None)? };
    let public = unsafe { SHGetKnownFolderIDList(&FOLDERID_PublicDesktop, 0, None) }.ok();
    let mut entries = vec![SHChangeNotifyEntry { pidl: user, fRecursive: true.into() }];
    if let Some(p) = public {
        entries.push(SHChangeNotifyEntry { pidl: p, fRecursive: true.into() });
    }
    // SHCNE_UPDATEIMAGE / SHCNE_ASSOCCHANGED fire constantly (icon cache, association refresh)
    // without changing the desktop's item list, so they stay out.
    let interesting = SHCNE_RENAMEITEM.0
        | SHCNE_CREATE.0
        | SHCNE_DELETE.0
        | SHCNE_MKDIR.0
        | SHCNE_RMDIR.0
        | SHCNE_RENAMEFOLDER.0
        | SHCNE_UPDATEDIR.0
        | SHCNE_UPDATEITEM.0
        | SHCNE_ATTRIBUTES.0;
    let _ = (SHCNE_UPDATEIMAGE, SHCNE_ASSOCCHANGED);
    let id = unsafe {
        SHChangeNotifyRegister(
            hwnd,
            SHCNRF_ShellLevel | SHCNRF_NewDelivery,
            interesting as i32,
            WM_SHELL_CHANGE,
            entries.len() as i32,
            entries.as_ptr(),
        )
    };
    // The Shell copies the entries; its own ID lists are ours to free.
    unsafe {
        free_pidl(user);
        if let Some(p) = public {
            free_pidl(p);
        }
    }
    if id == 0 {
        return Err(windows::core::Error::new(
            windows::core::HRESULT::from_win32(1),
            "SHChangeNotifyRegister failed",
        ));
    }
    Ok(id)
}

/// Message pump, directory watches and debounce, all on the window's own thread.
fn pump(
    hwnd: HWND,
    on_change: impl Fn() + Send + 'static,
    signals: Arc<Mutex<Signals>>,
    registration: Arc<Mutex<Option<u32>>>,
    change_rx: std::sync::mpsc::Receiver<()>,
) {
    let mut pending: Option<Instant> = None;
    let mut last_fire = Instant::now();
    let mut msg = MSG::default();
    loop {
        let guard = signals.lock().unwrap();
        let stop = guard.stop;
        let ready = guard.ready;
        drop(guard);
        if stop {
            break;
        }
        if unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT || msg.message == WM_STOP {
                break;
            }
            if msg.message == WM_SHELL_CHANGE {
                signals.lock().unwrap().shell_hits += 1;
                pending = Some(Instant::now());
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if ready {
            if change_rx.try_recv().is_ok() {
                pending = Some(Instant::now());
            }
            let now = Instant::now();
            // Arm the periodic check only when nothing is pending, or it would postpone the
            // debounce forever (the bug that ate the first version of this loop).
            if pending.is_none() && now.duration_since(last_fire) >= POLL {
                pending = Some(now);
            }
            if let Some(at) = pending {
                if now.duration_since(at) >= DEBOUNCE {
                    pending = None;
                    last_fire = now;
                    on_change();
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Some(id) = registration.lock().unwrap().take() {
        unsafe {
            let _ = SHChangeNotifyDeregister(id);
        }
    }
    unsafe { let _ = DestroyWindow(hwnd); };
}

/// Poll `ReadDirectoryChangesW` on both Desktop folders on a thread of its own.
fn spawn_dir_watch(tx: std::sync::mpsc::Sender<()>) {
    std::thread::Builder::new()
        .name("dz-shell-dirwatch".into())
        .spawn(move || {
            let mut dirs: Vec<DirWatch> = desktop_dirs()
                .iter()
                .filter_map(|d| DirWatch::open(d).ok())
                .collect();
            loop {
                let mut changed = false;
                for watcher in &mut dirs {
                    if watcher.poll() {
                        changed = true;
                    }
                }
                if changed && tx.send(()).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
        })
        .ok();
}

unsafe fn free_pidl(pidl: *mut ITEMIDLIST) {
    if !pidl.is_null() {
        unsafe { CoTaskMemFree(Some(pidl.cast())) };
    }
}

fn desktop_dirs() -> Vec<String> {
    [FOLDERID_Desktop, FOLDERID_PublicDesktop]
        .iter()
        .filter_map(|id| {
            let p = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok()?;
            let s = unsafe { p.to_string() }.unwrap_or_default();
            unsafe { CoTaskMemFree(Some(p.as_ptr().cast())) };
            (!s.is_empty()).then_some(s)
        })
        .collect()
}

/// `ReadDirectoryChangesW` on one folder, polled without ever blocking the message pump.
struct DirWatch {
    handle: HANDLE,
    buffer: Vec<u8>,
    overlapped: OVERLAPPED,
    pending: bool,
}

impl DirWatch {
    fn open(path: &str) -> windows::core::Result<Self> {
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let handle = unsafe {
            CreateFileW(
                windows::core::PCWSTR(wide.as_ptr()),
                FILE_LIST_DIRECTORY.0 | windows::Win32::Storage::FileSystem::SYNCHRONIZE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )?
        };
        let event = unsafe { CreateEventW(None, true, false, windows::core::PCWSTR::null())? };
        let mut watch = Self {
            handle,
            buffer: vec![0u8; 16 * 1024],
            overlapped: OVERLAPPED { hEvent: event, ..Default::default() },
            pending: false,
        };
        watch.arm()?;
        Ok(watch)
    }

    fn arm(&mut self) -> windows::core::Result<()> {
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_ATTRIBUTES;
        unsafe {
            ReadDirectoryChangesW(
                self.handle,
                self.buffer.as_mut_ptr().cast(),
                self.buffer.len() as u32,
                false,
                FILE_NOTIFY_CHANGE(filter.0),
                None,
                Some(&mut self.overlapped),
                None,
            )?
        };
        self.pending = true;
        Ok(())
    }

    /// True when at least one change was observed; immediately re-arms the watch.
    fn poll(&mut self) -> bool {
        if !self.pending {
            return false;
        }
        let mut bytes = 0u32;
        if unsafe { GetOverlappedResultEx(self.handle, &self.overlapped, &mut bytes, 0, false) }.is_err() {
            return false;
        }
        self.pending = false;
        unsafe { let _ = ResetEvent(self.overlapped.hEvent); };
        let _ = self.arm();
        bytes > 0
    }
}

impl Drop for DirWatch {
    fn drop(&mut self) {
        unsafe {
            let _ = CancelIoEx(self.handle, Some(&self.overlapped));
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
            let _ = windows::Win32::Foundation::CloseHandle(self.overlapped.hEvent);
        }
    }
}

/// `dz-tool watch`: blocking loop printing one line per debounced change.
pub fn watch_forever(on_change: impl Fn() + Send + 'static) -> windows::core::Result<()> {
    let _watcher = Watcher::start(on_change)?;
    loop {
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Send a synthetic Shell notification to exercise the registration from the CLI.
pub fn notify_update() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}
