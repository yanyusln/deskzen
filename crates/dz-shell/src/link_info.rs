//! M3 classification support: resolving `.lnk` targets and reading executable metadata.
//!
//! The rule engine in `deskzen`'s `classify.rs` needs to know what a shortcut actually points
//! at (a display name like "CC Switch" says nothing about the product), plus the target's
//! `ProductName` / `FileDescription` version strings. Both are Win32/Shell work, so they live
//! here and are exercised by `dz-tool classify <path>`.

use std::ffi::c_void;

use windows::core::{Interface, PCWSTR, GUID};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, WIN32_FIND_DATAW,
};
use windows::Win32::UI::Shell::{IShellLinkW, SLR_NO_UI};

use crate::items;

/// CLSID_ShellLink, not exposed as a constant by the `windows` crate.
const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

/// Everything the rule engine can learn about a shortcut without launching it.
#[derive(Debug, Clone, Default)]
pub struct LinkInfo {
    /// Absolute path of the target (may be empty for a PIDL-only shortcut).
    pub target: String,
    /// The shortcut's own description field.
    pub description: String,
    /// `ProductName` of the target's version resource, when it is a PE file.
    pub product: String,
    /// `FileDescription` of the target's version resource.
    pub file_description: String,
    /// Command-line arguments, useful for distinguishing e.g. Chrome app shortcuts.
    pub arguments: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Load a `.lnk` and read the target, description, arguments and target's version strings.
/// `SLR_NO_UI` keeps it silent: resolving a dead shortcut must never show Explorer's dialog.
pub fn link_info(path: &str) -> LinkInfo {
    items::init_com();
    let mut out = LinkInfo::default();
    let link: IShellLinkW = match unsafe { CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER) } {
        Ok(l) => l,
        Err(_) => return out,
    };
    let persist: IPersistFile = match link.cast() {
        Ok(p) => p,
        Err(_) => return out,
    };
    let wpath = wide(path);
    if unsafe { persist.Load(PCWSTR(wpath.as_ptr()), STGM(0)) }.is_err() {
        return out;
    }
    // Ignore Resolve errors: a broken link still carries a usable path.
    unsafe { let _ = link.Resolve(windows::Win32::Foundation::HWND(std::ptr::null_mut()), SLR_NO_UI.0 as u32); }

    let mut path_buf = [0u16; 1024];
    let mut find = WIN32_FIND_DATAW::default();
    if unsafe { link.GetPath(&mut path_buf, &mut find, SLR_NO_UI.0 as u32) }.is_ok() {
        out.target = from_wide(&path_buf);
    }
    let mut desc = [0u16; 512];
    if unsafe { link.GetDescription(&mut desc) }.is_ok() {
        out.description = from_wide(&desc);
    }
    let mut args = [0u16; 1024];
    if unsafe { link.GetArguments(&mut args) }.is_ok() {
        out.arguments = from_wide(&args);
    }
    if !out.target.is_empty() {
        let (product, file_description) = version_strings(&out.target);
        out.product = product;
        out.file_description = file_description;
    }
    out
}

/// Read `ProductName` and `FileDescription` from a PE file's version resource.
/// Non-PE files, missing resources and access failures simply yield empty strings.
pub fn version_strings(path: &str) -> (String, String) {
    let wpath = wide(path);
    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wpath.as_ptr()), Some(&mut handle)) };
    if size == 0 {
        return (String::new(), String::new());
    }
    let mut buf = vec![0u8; size as usize];
    if unsafe {
        GetFileVersionInfoW(PCWSTR(wpath.as_ptr()), None, size, buf.as_mut_ptr().cast::<c_void>())
    }
    .is_err()
    {
        return (String::new(), String::new());
    }
    // Query the language-neutral string table via the translation list, then fall back to
    // the common 040904b0 / 04090000 codepages.
    let mut lang = String::from("040904b0");
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let wtrans = wide("\\VarFileInfo\\Translation");
    if unsafe { VerQueryValueW(buf.as_ptr().cast::<c_void>(), PCWSTR(wtrans.as_ptr()), &mut ptr, &mut len) }.as_bool()
        && !ptr.is_null()
        && len >= 4
    {
        let words = unsafe { std::slice::from_raw_parts(ptr.cast::<u16>(), (len / 2) as usize) };
        if words.len() >= 2 {
            lang = format!("{:04x}{:04x}", words[0], words[1]);
        }
    }
    let get = |name: &str| -> String {
        let sub = wide(&format!("\\StringFileInfo\\{lang}\\{name}"));
        let mut p: *mut c_void = std::ptr::null_mut();
        let mut n = 0u32;
        if !unsafe { VerQueryValueW(buf.as_ptr().cast::<c_void>(), PCWSTR(sub.as_ptr()), &mut p, &mut n) }.as_bool()
            || p.is_null()
        {
            return String::new();
        }
        // `puLen` is in characters for string values.
        let chars = unsafe { std::slice::from_raw_parts(p.cast::<u16>(), n as usize) };
        from_wide(chars)
    };
    (get("ProductName"), get("FileDescription"))
}
