//! The taskbar badge (`setBadgeCount` in `attention.ts`): how many worktrees of the active
//! project need input. Windows has no app badge, so it is drawn as the
//! taskbar button's overlay icon (`ITaskbarList3::SetOverlayIcon`); 0 removes it. On macOS
//! it is the Dock icon's badge (`NSDockTile.badgeLabel`); on Linux the count is kept but not
//! shown.
//!
//! Setting the overlay fails until the taskbar has made the window's button, and GPUI
//! gives no hook for that moment (nor for Explorer restarting, which drops every overlay),
//! so a failed set is retried on a backing-off timer until it lands, and the badge is put
//! back each time the window is activated.

use std::time::Duration;

use crate::rail::badges::label_for;
use gpui_kit::{App, Global, Window};

/// The first wait before a failed overlay is tried again, doubling up to the longest.
const RETRY_FIRST: Duration = Duration::from_secs(2);
const RETRY_LONGEST: Duration = Duration::from_secs(30);

/// What the badge says to a screen reader.
pub fn description(count: usize) -> String {
    match count {
        1 => "1 worktree needs input".into(),
        n => format!("{n} worktrees need input"),
    }
}

/// The app's badge, once `enable`d.
struct TaskbarBadge {
    count: usize,
    /// The label the taskbar shows now (`Some(None)`: no badge), when known.
    applied: Option<Option<String>>,
    retrying: bool,
    overlay: Option<platform::Overlay>,
}

impl Global for TaskbarBadge {}

/// Show the badge on `window`'s taskbar button from now on, starting at `count`.
pub fn enable(window: &Window, count: usize, cx: &mut App) {
    cx.set_global(TaskbarBadge {
        count: 0,
        applied: Some(None),
        retrying: false,
        overlay: platform::Overlay::for_window(window),
    });
    set(count, cx);
}

/// Put the badge on the taskbar again, whatever it was thought to show: the window was
/// activated, and Explorer may have dropped it meanwhile. Nothing happens before `enable`.
pub fn refresh(cx: &mut App) {
    let Some(b) = cx.try_global::<TaskbarBadge>() else {
        return;
    };
    // No badge, and none thought shown: nothing a restarted Explorer could have dropped.
    if b.count == 0 && b.applied == Some(None) {
        return;
    }
    cx.global_mut::<TaskbarBadge>().applied = None;
    if !apply(cx) {
        retry(cx);
    }
}

/// The badge's count, when the badge is on.
#[cfg(test)]
pub fn count(cx: &App) -> Option<usize> {
    cx.try_global::<TaskbarBadge>().map(|b| b.count)
}

/// Set the badge to `count` (0 clears it). Nothing happens before `enable`.
pub fn set(count: usize, cx: &mut App) {
    if !cx.has_global::<TaskbarBadge>() {
        return;
    }
    cx.global_mut::<TaskbarBadge>().count = count;
    if !apply(cx) {
        retry(cx);
    }
}

/// Put the current count on the taskbar; false when that failed.
fn apply(cx: &mut App) -> bool {
    let b = cx.global_mut::<TaskbarBadge>();
    // The macOS Dock shows the full count; the Windows overlay has room for "9+".
    let want = label_for(b.count, cfg!(target_os = "macos"));
    if b.applied.as_ref() == Some(&want) {
        return true;
    }
    let ok = match &mut b.overlay {
        Some(o) => match o.show(want.as_deref(), &description(b.count)) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("keitora-app: could not set the taskbar badge: {e}");
                false
            }
        },
        None => true,
    };
    b.applied = ok.then_some(want);
    ok
}

/// Try a failed overlay again until it lands, backing off from `RETRY_FIRST` to
/// `RETRY_LONGEST`.
fn retry(cx: &mut App) {
    let b = cx.global_mut::<TaskbarBadge>();
    if b.retrying {
        return;
    }
    b.retrying = true;
    cx.spawn(async move |cx| {
        let mut wait = RETRY_FIRST;
        loop {
            cx.background_executor().timer(wait).await;
            if cx.update(apply) {
                break;
            }
            wait = (wait * 2).min(RETRY_LONGEST);
        }
        cx.update(|cx| cx.global_mut::<TaskbarBadge>().retrying = false);
    })
    .detach();
}

#[cfg(windows)]
mod platform {
    use crate::rail::badges::pixels;
    use gpui_kit::Window;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::{CreateIcon, DestroyIcon, HICON, SM_CXSMICON};

    /// The window's taskbar button.
    pub struct Overlay {
        hwnd: isize,
        list: Option<ITaskbarList3>,
    }

    impl Overlay {
        /// `None` where the window has no Win32 handle (the test platform).
        pub fn for_window(window: &Window) -> Option<Overlay> {
            Some(Overlay {
                hwnd: crate::win32::hwnd(window)?,
                list: None,
            })
        }

        /// Show `label` as the overlay, or remove it.
        pub fn show(
            &mut self,
            label: Option<&str>,
            description: &str,
        ) -> windows::core::Result<()> {
            let hwnd = HWND(self.hwnd as *mut _);
            if self.list.is_none() {
                // GPUI has initialised COM on this (the main) thread.
                let list: ITaskbarList3 =
                    unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)? };
                unsafe { list.HrInit()? };
                self.list = Some(list);
            }
            let list = self.list.as_ref().expect("made above");
            let Some(label) = label else {
                return unsafe { list.SetOverlayIcon(hwnd, HICON::default(), PCWSTR::null()) };
            };
            let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(hwnd)) };
            let icon = icon(label, size.clamp(16, 64) as usize)?;
            let shown = unsafe { list.SetOverlayIcon(hwnd, icon, &HSTRING::from(description)) };
            // The taskbar keeps its own copy.
            let _ = unsafe { DestroyIcon(icon) };
            shown
        }
    }

    /// `label` as a `size`-pixel icon with alpha (the caller destroys it).
    pub fn icon(label: &str, size: usize) -> windows::core::Result<HICON> {
        let color: Vec<u8> = pixels(label, size)
            .iter()
            .flat_map(|p| [p.b, p.g, p.r, p.a])
            .collect();
        // A 1-bit AND mask of zeros (rows padded to 16 bits): the alpha does the masking.
        let mask = vec![0u8; size.div_ceil(16) * 2 * size];
        unsafe {
            CreateIcon(
                None,
                size as i32,
                size as i32,
                1,
                32,
                mask.as_ptr(),
                color.as_ptr(),
            )
        }
    }
}

/// macOS: the count is the Dock icon's badge (`NSDockTile.badgeLabel`), app-wide.
#[cfg(target_os = "macos")]
mod platform {
    use gpui_kit::Window;
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    pub struct Overlay;

    impl Overlay {
        pub fn for_window(_window: &Window) -> Option<Overlay> {
            Some(Overlay)
        }

        pub fn show(&mut self, label: Option<&str>, _description: &str) -> Result<(), String> {
            let mtm = MainThreadMarker::new().ok_or("the Dock badge is set on the main thread")?;
            let label = label.map(NSString::from_str);
            NSApplication::sharedApplication(mtm)
                .dockTile()
                .setBadgeLabel(label.as_deref());
            Ok(())
        }
    }
}

/// Linux: no badge yet (desktops differ; nothing to set it on reliably).
#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use gpui_kit::Window;

    pub struct Overlay;

    impl Overlay {
        pub fn for_window(_window: &Window) -> Option<Overlay> {
            None
        }

        pub fn show(&mut self, _label: Option<&str>, _description: &str) -> Result<(), String> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_description_counts_worktrees() {
        assert_eq!(description(1), "1 worktree needs input");
        assert_eq!(description(4), "4 worktrees need input");
    }

    #[cfg(windows)]
    #[test]
    fn a_label_becomes_an_icon_at_every_small_icon_size() {
        use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;
        for size in [16, 20, 24, 32] {
            let icon = platform::icon("9+", size).expect("an icon");
            assert!(!icon.is_invalid());
            unsafe { DestroyIcon(icon).unwrap() };
        }
    }
}
