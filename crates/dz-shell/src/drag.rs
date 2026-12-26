//! Native Windows OLE drag-and-drop for DeskZen's custom desktop icons.
//!
//! DeskZen draws its own icon grid above Explorer's hidden `SysListView32`, so HTML5 drag
//! would only carry text inside WebView2 — dropping onto the Recycle Bin, a browser upload
//! area, an IDE or another Explorer window would not work. Instead we build a real Shell
//! `IDataObject` from the desktop item PIDLs with `SHCreateDataObject` (which supplies
//! `CF_HDROP`, `Shell IDList Array`, `FileGroupDescriptorW`, etc.) and run `DoDragDrop` on
//! the calling UI thread. To every drop target this is indistinguishable from dragging an
//! icon in Explorer.
//!
//! `DoDragDrop` pumps a modal message loop that must own the mouse-down input state; running
//! it on a background thread leaves `MK_LBUTTON` stuck and never delivers the release.
//!
//! The one target that is not an OLE drop target is our own Recycle Bin tile, because native
//! desktop icons are hidden. The frontend passes that tile's screen rectangle; if the drag
//! ends over it, we delete the source items into the Recycle Bin through `IFileOperation`,
//! matching Explorer's behaviour.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{implement, BOOL, HRESULT};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, POINT,
};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{
    DoDragDrop, OleInitialize, OleUninitialize, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK,
    DROPEFFECT_MOVE, IDropSource, IDropSource_Impl,
};
use windows::Win32::System::SystemServices::{MODIFIERKEYS_FLAGS, MK_LBUTTON};
use windows::Win32::UI::Shell::{Common::ITEMIDLIST, SHCreateDataObject};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use crate::{file_ops, items};

/// Set when the OLE drag loop saw the mouse button released (a real drop, not Escape).
static DROPPED: AtomicBool = AtomicBool::new(false);

#[implement(IDropSource)]
struct ShellDropSource;

impl IDropSource_Impl for ShellDropSource_Impl {
    fn QueryContinueDrag(
        &self,
        fescapepressed: BOOL,
        grfkeystate: MODIFIERKEYS_FLAGS,
    ) -> HRESULT {
        if fescapepressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if !grfkeystate.contains(MK_LBUTTON) {
            DROPPED.store(true, Ordering::SeqCst);
            return DRAGDROP_S_DROP;
        }
        HRESULT(0)
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Start a native OLE drag for the given desktop item PIDLs. Runs the modal `DoDragDrop` loop
/// on the calling (UI) thread; `recycle_rect` is the physical screen rect of DeskZen's Recycle
/// Bin tile so dropping onto it can be emulated despite the native desktop icons being hidden.
pub fn begin(pidls: Vec<Vec<u8>>, recycle_rect: Option<(i32, i32, i32, i32)>) -> Result<(), String> {
    if pidls.is_empty() {
        return Err("no items to drag".into());
    }
    run(pidls, recycle_rect)
}

fn run(pidls: Vec<Vec<u8>>, recycle_rect: Option<(i32, i32, i32, i32)>) -> Result<(), String> {
    // DoDragDrop needs OLE's clipboard/drag-drop initialisation, not just CoInitializeEx.
    let ole = unsafe { OleInitialize(None) };
    if ole.is_err() {
        return Err(format!("OleInitialize: {ole:?}"));
    }
    DROPPED.store(false, Ordering::SeqCst);
    let ptrs: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| items::pidl_ptr(p)).collect();
    // A NULL folder PIDL means the desktop folder; the child PIDLs are absolute desktop
    // item IDs exactly as Explorer's desktop view reports them.
    // The desktop folder itself is an empty (terminated) ITEMIDLIST, not NULL; passing NULL
    // makes SHCreateDataObject skip CF_HDROP, which most non-Shell drop targets require.
    let desktop: [u8; 2] = [0, 0];
    let data: IDataObject = match unsafe {
        SHCreateDataObject(
            Some(desktop.as_ptr().cast::<ITEMIDLIST>()),
            Some(&ptrs),
            None::<&IDataObject>,
        )
    } {
        Ok(data) => data,
        Err(e) => {
            unsafe { OleUninitialize() };
            return Err(format!("SHCreateDataObject: {e}"));
        }
    };
    let source: IDropSource = ShellDropSource.into();
    let mut effect = DROPEFFECT_MOVE;
    let hr = unsafe {
        DoDragDrop(
            &data,
            &source,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
            &mut effect,
        )
    };
    // Dropping onto our own Recycle Bin tile: the native desktop icon is hidden, so no OLE
    // drop target exists there and the reported effect is DROPEFFECT_NONE. Emulate Explorer's
    // delete verb when the release happened over that tile.
    if hr == DRAGDROP_S_DROP && DROPPED.load(Ordering::SeqCst) {
        if let Some((l, t, r, b)) = recycle_rect {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok()
                && pt.x >= l
                && pt.x < r
                && pt.y >= t
                && pt.y < b
            {
                let refs: Vec<&[u8]> = pidls.iter().map(|p| p.as_slice()).collect();
                if let Err(e) = file_ops::delete(&refs) {
                    eprintln!("native drag: recycle delete failed: {e}");
                }
            }
        }
    }
    unsafe { OleUninitialize() };
    Ok(())
}
