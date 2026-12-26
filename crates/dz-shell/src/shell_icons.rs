//! Reading and flipping Explorer's "Show desktop icons" setting.
//!
//! The flip is the very command Explorer's own "View > Show desktop icons" menu entry sends
//! (`WM_COMMAND 0x7402`), so Explorer keeps the setting consistent with what it shows and
//! remembers it. Writing the `HideIcons` registry value and broadcasting `SHCNE_ASSOCCHANGED`
//! would also work, at the price of a shell-wide refresh.

use windows::Win32::UI::Shell::{SHELLSTATEA, SHELLSTATEW, SHGetSetSettings, SSF_HIDEICONS};

use crate::desktop;

/// Bit of `SHELLSTATE::_bitfield1` holding `fHideIcons` (the value PecoFence ships with,
/// confirmed here against the `HideIcons` registry value).
const F_HIDE_ICONS: i32 = 1 << 12;

/// Whether Explorer currently hides the desktop icons.
pub fn hidden() -> bool {
    let mut state = SHELLSTATEW::default();
    unsafe {
        SHGetSetSettings(Some((&mut state as *mut SHELLSTATEW).cast::<SHELLSTATEA>()), SSF_HIDEICONS, false)
    };
    state._bitfield1 & F_HIDE_ICONS != 0
}

/// The outcome of [`set_hidden`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetOutcome {
    /// The state read back after the command.
    pub hidden: bool,
    /// How many toggle commands were sent.
    pub toggles: u32,
}

/// Hides or shows Explorer's desktop icons. Returns the state read back; `toggles == 0` with
/// the wrong state means Explorer's desktop window could not be reached. At most two toggles
/// are ever sent: a wrong read must not flip the user's icons back and forth.
pub fn set_hidden(want_hidden: bool) -> SetOutcome {
    let mut toggles = 0u32;
    for _ in 0..2 {
        if hidden() == want_hidden {
            break;
        }
        let Some(host) = desktop::resolve_icon_host() else {
            break;
        };
        if !desktop::toggle_desktop_icons(host) {
            // Explorer did not answer; report what we see rather than looping on it.
            break;
        }
        toggles += 1;
        // Explorer applies the toggle on its own thread, later when its desktop view is busy.
        let mut waited = std::time::Duration::ZERO;
        let step = std::time::Duration::from_millis(40);
        while waited < std::time::Duration::from_millis(3000) {
            std::thread::sleep(step);
            waited += step;
            if hidden() == want_hidden {
                break;
            }
        }
    }
    SetOutcome { hidden: hidden(), toggles }
}
