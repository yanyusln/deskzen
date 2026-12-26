//! Real file operations on desktop items, through the Shell's `IFileOperation`.
//!
//! Why `IFileOperation` and not `fs::rename` / `fs::remove_file`: the desktop view is a Shell
//! namespace view, not a folder. Its items can be virtual (Recycle Bin, This PC), and even for
//! plain files Explorer keeps its own idea of the item (icon cache, shortcut targets, undo
//! history). `IFileOperation` is what Explorer itself calls, so deletion goes to the Recycle
//! Bin, renames update the Shell's caches, and the Shell broadcasts the matching change
//! notifications that our watcher listens for.
//!
//! Every name crossing this boundary is UTF-16 (`PCWSTR`), so Chinese names typed through an
//! IME reach the filesystem unchanged.

use windows::core::{Interface, PCWSTR, GUID};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FileOperation, FOLDERID_Desktop, FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NO_UI,
    IFileOperation, IShellItem, IShellLinkW, KF_FLAG_DEFAULT, SHCreateItemFromIDList,
    SHGetKnownFolderItem, SHGetKnownFolderPath,
};

use crate::items;

/// CLSID_ShellLink, not exposed as a constant by the `windows` crate.
const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// What "new" means in the desktop's context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewKind {
    Folder,
    /// An empty plain-text document, the desktop's "New > Text Document" equivalent.
    TextFile,
    /// A `.lnk` pointing at a target chosen by the user (or at Explorer's own path by default).
    Shortcut,
}

impl NewKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "folder" => Some(Self::Folder),
            "text" | "file" => Some(Self::TextFile),
            "shortcut" => Some(Self::Shortcut),
            _ => None,
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The user's own Desktop folder (not the Public one); new items belong there.
pub fn desktop_dir() -> windows::core::Result<String> {
    items::init_com();
    let ptr = unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)? };
    let text = unsafe { ptr.to_string() }.unwrap_or_default();
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(ptr.as_ptr().cast())) };
    Ok(text)
}

/// Desktop folder as a Shell item, for `IFileOperation::NewItem`.
fn desktop_item() -> windows::core::Result<IShellItem> {
    unsafe { SHGetKnownFolderItem::<IShellItem>(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) }
}

fn operation(flags: FILEOPERATION_FLAGS) -> windows::core::Result<IFileOperation> {
    items::init_com();
    let op: IFileOperation = unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)? };
    unsafe { op.SetOperationFlags(flags)? };
    Ok(op)
}

/// `FOF_NO_UI` suppresses Shell dialogs; the frontend asks the user itself when it wants a
/// confirmation. `FOF_ALLOWUNDO` is what makes a delete go to the Recycle Bin.
fn quiet_flags() -> FILEOPERATION_FLAGS {
    FILEOPERATION_FLAGS(FOF_NO_UI.0 | FOF_ALLOWUNDO.0)
}

/// Item from the PIDL we keep in the icon cache. Callers hold the bytes for the whole call.
fn item_from(pidl: *const ITEMIDLIST) -> windows::core::Result<IShellItem> {
    unsafe { SHCreateItemFromIDList(pidl) }
}

/// Rename one desktop item. `new_name` is a display name (no path, no extension change
/// required — Explorer keeps the extension when the user omits it for a `.lnk`).
pub fn rename(pidl: *const ITEMIDLIST, new_name: &str) -> windows::core::Result<()> {
    let new_name = valid_name(new_name)?;
    let item = item_from(pidl)?;
    let op = operation(quiet_flags())?;
    let name = wide(&new_name);
    unsafe { op.RenameItem(&item, PCWSTR(name.as_ptr()), None::<&windows::Win32::UI::Shell::IFileOperationProgressSink>)? };
    unsafe { op.PerformOperations()? };
    Ok(())
}

/// Delete items into the Recycle Bin. Virtual items (Recycle Bin, This PC) are refused:
/// Explorer itself cannot "delete" them, and trying would produce a misleading error.
pub fn delete(pidl_list: &[&[u8]]) -> windows::core::Result<usize> {
    let op = operation(quiet_flags())?;
    let mut queued = 0;
    for bytes in pidl_list {
        let item = item_from(items::pidl_ptr(bytes))?;
        // SFGAO_FILESYSTEM is the same check the frontend's `is_filesystem` comes from.
        let attrs = unsafe { item.GetAttributes(windows::Win32::System::SystemServices::SFGAO_FILESYSTEM)? };
        if !attrs.contains(windows::Win32::System::SystemServices::SFGAO_FILESYSTEM) {
            continue;
        }
        unsafe { op.DeleteItem(&item, None::<&windows::Win32::UI::Shell::IFileOperationProgressSink>)? };
        queued += 1;
    }
    if queued == 0 {
        return Ok(0);
    }
    unsafe { op.PerformOperations()? };
    Ok(queued)
}

/// Create a new item on the user's Desktop. Returns the created absolute path.
pub fn create(kind: NewKind, name: &str, target: Option<&str>) -> windows::core::Result<String> {
    let name = valid_name(name)?;
    let dir = desktop_dir()?;
    match kind {
        NewKind::Shortcut => create_shortcut(&dir, &name, target),
        _ => {
            let op = operation(quiet_flags())?;
            let dest = desktop_item()?;
            let wname = wide(&name);
            let attrs = if kind == NewKind::Folder { FILE_ATTRIBUTE_DIRECTORY } else { 0 };
            unsafe {
                op.NewItem(
                    &dest,
                    attrs,
                    PCWSTR(wname.as_ptr()),
                    PCWSTR::null(),
                    None::<&windows::Win32::UI::Shell::IFileOperationProgressSink>,
                )?
            };
            unsafe { op.PerformOperations()? };
            Ok(join(&dir, &name))
        }
    }
}

fn create_shortcut(dir: &str, name: &str, target: Option<&str>) -> windows::core::Result<String> {
    let link: IShellLinkW = unsafe { CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)? };
    let target = target.unwrap_or("explorer.exe");
    let wtarget = wide(target);
    unsafe { link.SetPath(PCWSTR(wtarget.as_ptr()))? };
    let file_name = if name.to_ascii_lowercase().ends_with(".lnk") {
        name.to_string()
    } else {
        format!("{name}.lnk")
    };
    let path = join(dir, &file_name);
    let wpath = wide(&path);
    let persist: IPersistFile = link.cast()?;
    unsafe { persist.Save(PCWSTR(wpath.as_ptr()), true)? };
    Ok(path)
}

fn join(dir: &str, name: &str) -> String {
    format!("{}\\{}", dir.trim_end_matches(['\\', '/']), name)
}

/// Reject names Windows would reject anyway, with an error the frontend can show verbatim.
fn valid_name(name: &str) -> windows::core::Result<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 240 {
        return Err(windows::core::Error::new(
            windows::core::HRESULT::from_win32(87),
            "名称不能为空，且不能超过 240 个字符",
        ));
    }
    if name.chars().any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        || name.ends_with('.')
        || name.ends_with(' ')
    {
        return Err(windows::core::Error::new(
            windows::core::HRESULT::from_win32(87),
            "名称不能包含 \\ / : * ? \" < > |，也不能以空格或句点结尾",
        ));
    }
    Ok(name.to_string())
}
