//! The Win32 handle behind a GPUI window, for the few calls GPUI doesn't make itself (the
//! eager present's repaint, the taskbar badge, the window's placement, a posted close).

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// `window`'s HWND, or `None` where it has none (the test platform).
pub fn hwnd(window: &impl HasWindowHandle) -> Option<isize> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}
