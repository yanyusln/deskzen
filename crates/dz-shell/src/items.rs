//! The desktop's items and their icons, through the Shell namespace.
//!
//! The desktop the user sees is not a folder. It is an Explorer view whose items are the user's
//! Desktop folder, the Public Desktop folder, and whichever system icons (Recycle Bin, This
//! PC...) the user kept. Scanning `%USERPROFILE%\Desktop` misses the system icons; listing the
//! Shell's desktop folder lists far too much (Libraries, every known folder, third-party
//! namespace roots). So the items come from the view itself, through `IFolderView2`: exactly
//! what is on screen, in Explorer's order, with Explorer's coordinates.

use std::ffi::c_void;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use windows::core::{GUID, Interface, PWSTR};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
    CoGetMalloc, CoInitializeEx, CoTaskMemFree, IDispatch, IServiceProvider,
};
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_FILESYSANCESTOR, SFGAO_FOLDER, SFGAO_LINK};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IFolderView2, IShellBrowser, IShellItem, IShellItemImageFactory, IShellWindows,
    SID_STopLevelBrowser,
    SHCreateItemFromIDList, SHGetIDListFromObject, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, SVGIO_ALLVIEW,
    SWC_DESKTOP, SWFO_NEEDDISPATCH, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_UNAWARE, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SW_SHOWNORMAL, TranslateMessage,
};

const CLSID_SHELL_WINDOWS: GUID = GUID {
    data1: 0x9BA0_5972,
    data2: 0xF6A8,
    data3: 0x11CF,
    data4: [0xA4, 0x42, 0x00, 0xA0, 0xC9, 0x0A, 0x8F, 0x39],
};
const SEE_MASK_IDLIST: u32 = 0x4;
const SEE_MASK_INVOKEIDLIST: u32 = 0xC;

/// Serialises environment scrubbing around `ShellExecuteExW` so two concurrent launches
/// cannot restore each other's variables mid-spawn.
static LAUNCH_ENV_LOCK: Mutex<()> = Mutex::new(());

/// One entry of the desktop view.
#[derive(Debug, Clone, Serialize)]
pub struct DesktopItem {
    /// Stable key for the layout file: the path for files and folders, `::{CLSID}` for system
    /// icons.
    pub id: String,
    pub name: String,
    /// Filesystem path, `None` for virtual items such as the Recycle Bin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub is_folder: bool,
    pub is_filesystem: bool,
    /// Whether this is a `.lnk` or `.url` file.
    pub is_shortcut: bool,
    /// Where Explorer draws the icon, in the view's client pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pos: Option<(i32, i32)>,
    /// The absolute item ID, as the bytes Explorer uses.
    #[serde(skip)]
    pub pidl: Vec<u8>,
}

/// A straight-alpha RGBA image, rows top to bottom.
#[derive(Debug, Clone)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Rgba {
    pub fn to_png(&self) -> Result<Vec<u8>, png::EncodingError> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(&self.pixels)?;
        }
        Ok(out)
    }
}

/// Shell APIs are apartment-threaded; every thread that calls into them starts here.
pub fn init_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

pub fn pidl_ptr(bytes: &[u8]) -> *const ITEMIDLIST {
    bytes.as_ptr().cast()
}

/// Copies one child item ID from `IFolderView::Item` into an owned, terminated `ITEMIDLIST`.
///
/// Measured on Windows 11 build 26300 (`IMalloc::GetSize`): `IFolderView::Item` allocates
/// exactly `2 + cb` bytes — a single `SHITEMID` with **no** `00 00` terminator. Walking it
/// until `cb == 0` runs off the end of the allocation into adjacent heap bytes, which is
/// what produced the bogus 58 KB lengths and the alignment/overlap panics. Copying `2 + cb`
/// bytes and appending the terminator gives every Shell API a valid, self-owned PIDL.
fn copy_child_pidl(pidl: *const ITEMIDLIST) -> Option<Vec<u8>> {
    if pidl.is_null() {
        return None;
    }
    let cb = usize::from(unsafe { std::ptr::read_unaligned(pidl as *const u16) });
    if cb == 0 || cb > 65535 {
        return None;
    }
    let mut bytes = Vec::with_capacity(2 + cb + 2);
    bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(pidl as *const u8, 2 + cb) });
    bytes.extend_from_slice(&[0, 0]);
    Some(bytes)
}

fn take_string(pwz: PWSTR) -> Option<String> {
    if pwz.is_null() {
        return None;
    }
    let s = unsafe { pwz.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(pwz.0.cast())) };
    (!s.is_empty()).then_some(s)
}

/// Explorer's view of the desktop: the list of icons, their coordinates, and (later) the
/// way to give them back.
pub struct DesktopView {
    view: IFolderView2,
}

impl DesktopView {
    /// Finds the running desktop view. Fails while Explorer is restarting. The error says
    /// which step refused, because each one is a different kind of breakage.
    pub fn open() -> windows::core::Result<Self> {
        init_com();
        let mut report: Vec<String> = Vec::new();
        // Explorer serves ShellWindows out of process; the in-proc registration is optional.
        for ctx in [CLSCTX_LOCAL_SERVER, CLSCTX_INPROC_SERVER] {
            let step = |what: &str, e: windows::core::Error| {
                windows::core::Error::new(e.code(), format!("{what} (clsctx {ctx:?}): {e}"))
            };
            let shell_windows: IShellWindows = match unsafe { CoCreateInstance(&CLSID_SHELL_WINDOWS, None, ctx) } {
                Ok(it) => it,
                Err(e) => {
                    report.push(step("CoCreateInstance(CLSID_ShellWindows)", e).to_string());
                    continue;
                }
            };
            let empty = VARIANT::default();
            let mut hwnd = 0i32;
            let dispatch: IDispatch = match unsafe {
                shell_windows.FindWindowSW(&empty, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
            } {
                Ok(it) => it,
                Err(e) => {
                    report.push(step("FindWindowSW(SWC_DESKTOP)", e).to_string());
                    continue;
                }
            };
            // The object behind the desktop is the browser's automation interface. Its shell
            // browser, the one that knows the active view, is handed out as a service.
            let browser: IShellBrowser = match dispatch
                .cast::<IServiceProvider>()
                .and_then(|provider| unsafe { provider.QueryService(&SID_STopLevelBrowser) })
            {
                Ok(it) => it,
                Err(e) => {
                    report.push(step("IServiceProvider / SID_STopLevelBrowser", e).to_string());
                    continue;
                }
            };
            let shell_view = match unsafe { browser.QueryActiveShellView() } {
                Ok(it) => it,
                Err(e) => {
                    report.push(format!("QueryActiveShellView: {}", e.code()));
                    continue;
                }
            };
            match shell_view.cast::<IFolderView2>() {
                Ok(view) => return Ok(DesktopView { view }),
                Err(e) => {
                    report.push(format!("IFolderView2: {e}"));
                    continue;
                }
            }
        }
        Err(windows::core::Error::new(
            windows::core::HRESULT::from_win32(1),
            format!("desktop view not found: {}", report.join("; ")),
        ))
    }

    /// The icons on the desktop, in Explorer's order.
    pub fn items(&self) -> windows::core::Result<Vec<DesktopItem>> {
        let count = unsafe { self.view.ItemCount(SVGIO_ALLVIEW)? };
        let mut items: Vec<DesktopItem> = Vec::with_capacity(count.max(0) as usize);
        for index in 0..count {
            let raw = unsafe { self.view.Item(index)? };
            let Some(pidl) = copy_child_pidl(raw) else {
                unsafe { CoTaskMemFree(Some(raw.cast())) };
                continue;
            };
            // Free Explorer's unterminated child ID now; from here on we only use our own
            // terminated copy, so no call can read past Explorer's allocation.
            unsafe { CoTaskMemFree(Some(raw.cast())) };
            let ptr = pidl_ptr(&pidl);
            let pos = unsafe { self.view.GetItemPosition(ptr) }.ok().map(|p| (p.x, p.y));
            items.extend(self.describe(ptr, pos, pidl));
        }
        Ok(items)
    }

    fn describe(
        &self,
        pidl: *const ITEMIDLIST,
        pos: Option<(i32, i32)>,
        pidl_bytes: Vec<u8>,
    ) -> Option<DesktopItem> {
        let item: IShellItem = unsafe { SHCreateItemFromIDList(pidl) }.ok()?;
        let name = take_string(unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.ok()?);
        let id = take_string(unsafe { item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) }.ok()?);
        let (Some(name), Some(id)) = (name, id) else {
            return None;
        };
        let attrs = unsafe {
            item.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM | SFGAO_FILESYSANCESTOR | SFGAO_LINK)
        }
        .unwrap_or_default();
        let is_filesystem = attrs.contains(SFGAO_FILESYSTEM);
        let path = if is_filesystem {
            unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok().and_then(take_string)
        } else {
            None
        };
        let lower = path.as_deref().map(str::to_ascii_lowercase).unwrap_or_default();
        Some(DesktopItem {
            id,
            name,
            path,
            is_folder: attrs.contains(SFGAO_FOLDER),
            is_filesystem,
            is_shortcut: attrs.contains(SFGAO_LINK) || lower.ends_with(".lnk") || lower.ends_with(".url"),
            pos,
            pidl: pidl_bytes,
        })
    }
}

/// Convenience for callers that only need the list once.
pub fn enumerate() -> windows::core::Result<Vec<DesktopItem>> {
    DesktopView::open()?.items()
}


/// The item's icon at `size` device pixels, as Explorer draws it.
pub fn icon(pidl: *const ITEMIDLIST, size: i32) -> windows::core::Result<Rgba> {
    let factory: IShellItemImageFactory = unsafe { SHCreateItemFromIDList(pidl)? };
    let flags = SIIGBF(SIIGBF_ICONONLY.0 | SIIGBF_BIGGERSIZEOK.0);
    let hbm = unsafe { factory.GetImage(SIZE { cx: size, cy: size }, flags)? };
    bitmap_to_rgba(hbm)
}

/// A single icon extraction request, handed to the dedicated icon thread.
struct IconRequest {
    pidl: Vec<u8>,
    size: i32,
    reply: mpsc::Sender<Result<Rgba, String>>,
}

static ICON_QUEUE: OnceLock<Mutex<mpsc::Sender<IconRequest>>> = OnceLock::new();

/// Extract one icon on a dedicated, serialised STA thread.
///
/// The Shell's icon pipeline is not safe to drive from several fresh apartments at once:
/// concurrent `SHCreateItemFromIDList(...).GetImage(...)` calls on first use make some
/// shortcuts (QQ, WorkBuddy Code CN) intermittently fall back to the generic document icon.
/// One long-lived STA thread with its own message pump extracts every icon in turn, so the
/// result no longer depends on which Tauri worker thread asked first.
pub fn icon_serial(pidl: Vec<u8>, size: i32) -> Result<Rgba, String> {
    let tx = ICON_QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<IconRequest>();
        std::thread::Builder::new()
            .name("dz-icons".into())
            .spawn(move || icon_loop(rx))
            .expect("spawn icon thread");
        Mutex::new(tx)
    });
    let (reply, reply_rx) = mpsc::channel();
    tx.lock()
        .unwrap()
        .send(IconRequest { pidl, size, reply })
        .map_err(|_| "icon thread gone".to_string())?;
    reply_rx
        .recv()
        .map_err(|_| "icon thread gone".to_string())?
}

fn icon_loop(rx: mpsc::Receiver<IconRequest>) {
    // The Shell's PerMonitorV2 image path answers some shortcuts (QQ, WorkBuddy Code CN)
    // with the generic document icon when asked for SIIGBF_ICONONLY at 128 px. Declaring
    // this one thread DPI-unaware restores the real icon for every item, without touching
    // the process-wide awareness the windows need. Verified with `dz-tool`: in a PMv2
    // process `SetThreadDpiAwarenessContext(UNAWARE)` brings back the penguin and the cat.
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_UNAWARE);
    }
    init_com();
    loop {
        pump_messages();
        match rx.recv_timeout(Duration::from_millis(15)) {
            Ok(req) => {
                let result = icon(pidl_ptr(&req.pidl), req.size).map_err(|e| e.to_string());
                let _ = req.reply.send(result);
                pump_messages();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Drain this thread's message queue. Shell icon handlers occasionally marshal work back to
/// the calling apartment; without a pump those calls stall or give up with the generic icon.
fn pump_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn last_error() -> windows::core::Error {
    windows::core::Error::from_thread()
}

fn bitmap_to_rgba(hbm: HBITMAP) -> windows::core::Result<Rgba> {
    unsafe {
        let mut bmp = BITMAP::default();
        let got = GetObjectW(
            hbm.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bmp as *mut BITMAP).cast()),
        );
        if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
            let _ = DeleteObject(hbm.into());
            return Err(last_error());
        }
        let (w, h) = (bmp.bmWidth as u32, bmp.bmHeight as u32);
        let hdc = CreateCompatibleDC(None);
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w as i32;
        // A negative height asks for rows top to bottom.
        bmi.bmiHeader.biHeight = -(h as i32);
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;
        let mut px = vec![0u8; (w * h * 4) as usize];
        let rows = GetDIBits(hdc, hbm, 0, h, Some(px.as_mut_ptr().cast()), &mut bmi, DIB_RGB_COLORS);
        let _ = DeleteDC(hdc);
        let _ = DeleteObject(hbm.into());
        if rows == 0 {
            return Err(last_error());
        }
        // DIBs are premultiplied BGRA; PNG wants straight RGBA.
        for p in px.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            if a == 0 || a == 255 {
                p.swap(0, 2);
                continue;
            }
            let (b, g, r) = (u32::from(p[0]), u32::from(p[1]), u32::from(p[2]));
            p[0] = (r * 255 / a).min(255) as u8;
            p[1] = (g * 255 / a).min(255) as u8;
            p[2] = (b * 255 / a).min(255) as u8;
        }
        Ok(Rgba { width: w, height: h, pixels: px })
    }
}

/// Opens an item exactly as a double-click in Explorer would: the Shell resolves the verb
/// through the item's own context menu, so "Run as administrator" shortcuts, packaged apps,
/// folders and file associations all behave.
///
/// `IFolderView::Item` returns a desktop-relative child PIDL, while `ShellExecuteExW` with
/// `SEE_MASK_INVOKEIDLIST` requires a full absolute PIDL starting at the desktop root. Passing
/// the child PIDL directly makes `ShellExecuteExW` report success without launching anything.
/// `SHGetIDListFromObject` resolves our child PIDL through the Shell into the full absolute
/// PIDL the API expects.
pub fn launch(pidl: &[u8]) -> windows::core::Result<()> {
    let item: IShellItem = unsafe { SHCreateItemFromIDList(pidl_ptr(pidl)) }?;
    let abs = unsafe { SHGetIDListFromObject(&item)? };
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_INVOKEIDLIST | SEE_MASK_IDLIST;
    info.lpIDList = abs as *mut c_void;
    info.nShow = i32::from(SW_SHOWNORMAL.0);
    // ShellExecuteExW spawns with the parent's environment block. If DeskZen was started
    // from a Node/IDE/agent shell, ELECTRON_RUN_AS_NODE=1 (and NODE_OPTIONS shims) can leak
    // into Electron apps and make them run as a plain `node` CLI: they print the Node version
    // and exit with code 0 instead of opening a window. Strip both while spawning the child.
    let _guard = LAUNCH_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = [
        ("ELECTRON_RUN_AS_NODE", std::env::var_os("ELECTRON_RUN_AS_NODE")),
        ("NODE_OPTIONS", std::env::var_os("NODE_OPTIONS")),
    ];
    for (key, _) in &saved {
        std::env::remove_var(key);
    }
    let result = unsafe { ShellExecuteExW(&mut info) };
    for (key, value) in &saved {
        if let Some(value) = value {
            std::env::set_var(key, value);
        } else {
            std::env::remove_var(key);
        }
    }
    unsafe { CoTaskMemFree(Some(abs.cast())) };
    result
}

/// Debug aid: show the raw child item ID Explorer returns for one index, plus the owned
/// terminated copy DeskZen actually uses.
pub fn trace_item(index: i32) -> windows::core::Result<()> {
    let view = DesktopView::open()?;
    let raw = unsafe { view.view.Item(index)? };
    let alloc_size = unsafe {
        CoGetMalloc(1).ok().map(|m| m.GetSize(Some(raw.cast())))
    };
    let cb = usize::from(unsafe { std::ptr::read_unaligned(raw as *const u16) });
    let bytes = copy_child_pidl(raw).unwrap_or_default();
    eprintln!("[{index}] raw={raw:p} alloc_size={alloc_size:?} cb={cb} copied={} bytes", bytes.len());
    let shown: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    eprintln!("[{index}] terminated pidl: {}", shown.join(" "));
    unsafe { CoTaskMemFree(Some(raw.cast())) };
    let ptr = pidl_ptr(&bytes);
    let pos = unsafe { view.view.GetItemPosition(ptr) }.ok().map(|p| (p.x, p.y));
    eprintln!("[{index}] pos={pos:?}");
    let item: IShellItem = unsafe { SHCreateItemFromIDList(ptr)? };
    let name = take_string(unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }?);
    eprintln!("[{index}] name={name:?}");
    Ok(())
}
