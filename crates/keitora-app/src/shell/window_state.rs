//! The window's saved placement in GPUI terms: the monitors as `window_state` sees them,
//! the window options a saved placement opens with, and what a closing window saves.
//! The rules live in `crate::shell::window_state::rules`.

pub mod rules;

use crate::shell::window_state::rules::{placement, Display, Rect, SavedWindow};
use gpui_kit::{point, px, size, App, Bounds, DisplayId, PlatformDisplay, Window, WindowBounds};

/// The monitors, by uuid, with their usable areas.
fn displays(cx: &App) -> Vec<Display> {
    let primary = cx.primary_display().map(|d| d.id());
    cx.displays()
        .into_iter()
        .filter_map(|d| {
            let b = d.visible_bounds();
            Some(Display {
                id: d.uuid().ok()?.to_string(),
                visible: Rect {
                    x: f32::from(b.origin.x),
                    y: f32::from(b.origin.y),
                    w: f32::from(b.size.width),
                    h: f32::from(b.size.height),
                },
                primary: primary == Some(d.id()),
            })
        })
        .collect()
}

/// The bounds and monitor a saved window opens with; `None` opens at the default
/// placement.
pub fn open_bounds(
    saved: Option<&SavedWindow>,
    cx: &App,
) -> Option<(WindowBounds, Option<DisplayId>)> {
    // Nothing saved: no monitor need be read.
    let p = placement(Some(saved?), &displays(cx))?;
    let r = p.bounds;
    let display = p.display.and_then(|uuid| {
        cx.displays()
            .into_iter()
            .find(|d| d.uuid().is_ok_and(|u| u.to_string() == uuid))
    });
    // Back to the window placement's coordinates.
    let (dx, dy) = display.as_deref().map_or((0., 0.), workspace_offset);
    let id = display.map(|d| d.id());
    let bounds = Bounds::new(point(px(r.x - dx), px(r.y - dy)), size(px(r.w), px(r.h)));
    let bounds = if p.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    Some((bounds, id))
}

/// What a closing window saves: its restore bounds, whether it is (or, minimised, will
/// return to being) maximised, and its monitor. A fullscreen window saves its restore
/// bounds, windowed.
pub fn capture(window: &Window, cx: &App) -> SavedWindow {
    let (b, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(b) | WindowBounds::Fullscreen(b) => (b, false),
        WindowBounds::Maximized(b) => (b, true),
    };
    let display = window.display(cx);
    // Saved in screen coordinates, the ones the monitors' areas are in.
    let (dx, dy) = display.as_deref().map_or((0., 0.), workspace_offset);
    SavedWindow {
        x: f32::from(b.origin.x) + dx,
        y: f32::from(b.origin.y) + dy,
        width: f32::from(b.size.width),
        height: f32::from(b.size.height),
        maximized: maximized || restores_to_maximized(window),
        display: display.and_then(|d| d.uuid().ok()).map(|u| u.to_string()),
    }
}

/// How far a monitor's work area is from its corner (a taskbar on its top or left).
/// Windows reports and restores a window's placement relative to the work area
/// (`WINDOWPLACEMENT`'s workspace coordinates), while the monitors' areas are in screen
/// coordinates: this is the difference.
#[cfg(windows)]
fn workspace_offset(d: &dyn PlatformDisplay) -> (f32, f32) {
    let (full, work) = (d.bounds(), d.visible_bounds());
    (
        f32::from(work.origin.x - full.origin.x),
        f32::from(work.origin.y - full.origin.y),
    )
}

#[cfg(not(windows))]
fn workspace_offset(_d: &dyn PlatformDisplay) -> (f32, f32) {
    (0., 0.)
}

/// A minimised window that returns to maximised (GPUI reports it windowed).
#[cfg(windows)]
fn restores_to_maximized(window: &Window) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_SHOWMINIMIZED, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
    };
    let Some(hwnd) = crate::win32::hwnd(window) else {
        return false;
    };
    let mut wp = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    let ok = unsafe { GetWindowPlacement(hwnd as HWND, &mut wp) } != 0;
    ok && wp.showCmd == SW_SHOWMINIMIZED as u32 && wp.flags & WPF_RESTORETOMAXIMIZED != 0
}

#[cfg(not(windows))]
fn restores_to_maximized(_window: &Window) -> bool {
    false
}
