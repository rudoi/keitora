//! The window's saved state (position, size, maximised, monitor) and where a saved window
//! opens again. This follows the defaults of the usual window-state plugin, with the monitor check done here so every platform gets it.

use serde::{Deserialize, Serialize};

/// A rectangle in logical pixels, in the desktop's global coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A monitor as the placement sees it: its id (GPUI's display uuid, as text) and the part
/// of it windows may use (less the taskbar).
#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub id: String,
    pub visible: Rect,
    pub primary: bool,
}

/// What is saved when the window closes: its restore bounds (the size it returns to from
/// maximised), whether it was maximised, and its monitor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    #[serde(default)]
    pub display: Option<String>,
}

impl SavedWindow {
    /// The saved state in the state file, or `None` for anything malformed.
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        serde_json::from_value(v.clone()).ok()
    }
}

/// Where the window opens.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub bounds: Rect,
    pub maximized: bool,
    pub display: Option<String>,
}

/// The smallest saved size taken back; anything smaller is junk.
const MIN_W: f32 = 320.;
const MIN_H: f32 = 240.;
/// A saved size more than this many times its monitor's is junk.
const MAX_SCALE: f32 = 4.;
/// The strip along the window's top edge that must stay on the monitor, so the window
/// can still be grabbed and moved: its full height, and at least this much of its width.
const GRAB_H: f32 = 32.;
const GRAB_W: f32 = 64.;

/// Where a saved window opens on `displays`: its own monitor (else centred on the
/// primary), shrunk to fit it, and pulled fully onto it when its title strip couldn't be
/// grabbed or its centre is off it. `None` (nothing
/// saved, a junk size, no monitor known) opens at the default placement.
pub fn placement(saved: Option<&SavedWindow>, displays: &[Display]) -> Option<Placement> {
    let s = saved?;
    let finite = [s.x, s.y, s.width, s.height].iter().all(|v| v.is_finite());
    if !finite || s.width < MIN_W || s.height < MIN_H {
        return None;
    }
    let own = s
        .display
        .as_deref()
        .and_then(|id| displays.iter().find(|d| d.id == id));
    let display = own
        .or_else(|| displays.iter().find(|d| d.primary))
        .or_else(|| displays.first())?;
    let vis = display.visible;
    if s.width > vis.w * MAX_SCALE || s.height > vis.h * MAX_SCALE {
        return None;
    }
    let (w, h) = (s.width.min(vis.w), s.height.min(vis.h));
    let centred = Rect {
        x: vis.x + (vis.w - w) / 2.,
        y: vis.y + (vis.h - h) / 2.,
        w,
        h,
    };
    let at = Rect {
        x: s.x,
        y: s.y,
        w,
        h,
    };
    let bounds = match own {
        // Its monitor is gone: centre it on the one it lands on.
        None => centred,
        Some(_) if grabbable(at, vis) && centre_on(at, vis) => at,
        // Pulled fully onto its monitor, as near to where it was as fits.
        Some(_) => Rect {
            x: at.x.clamp(vis.x, vis.x + vis.w - w),
            y: at.y.clamp(vis.y, vis.y + vis.h - h),
            w,
            h,
        },
    };
    Some(Placement {
        bounds,
        maximized: s.maximized,
        display: Some(display.id.clone()),
    })
}

/// Whether the title strip of window `r` lies enough on `vis`.
fn grabbable(r: Rect, vis: Rect) -> bool {
    let overlap_w = (r.x + r.w).min(vis.x + vis.w) - r.x.max(vis.x);
    let overlap_h = (r.y + GRAB_H).min(vis.y + vis.h) - r.y.max(vis.y);
    overlap_w >= GRAB_W && overlap_h >= GRAB_H
}

/// Whether window `r`'s centre is on `vis`: Windows opens a saved placement on the monitor
/// under its centre, and at its default placement when there is none.
fn centre_on(r: Rect, vis: Rect) -> bool {
    let (cx, cy) = (r.x + r.w / 2., r.y + r.h / 2.);
    cx >= vis.x && cx < vis.x + vis.w && cy >= vis.y && cy < vis.y + vis.h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// Two side-by-side 1920×1080 monitors (the taskbar takes 40 px), the left primary.
    fn displays() -> Vec<Display> {
        vec![
            Display {
                id: "left".into(),
                visible: rect(0., 0., 1920., 1040.),
                primary: true,
            },
            Display {
                id: "right".into(),
                visible: rect(1920., 0., 1920., 1040.),
                primary: false,
            },
        ]
    }

    fn saved(x: f32, y: f32, w: f32, h: f32, maximized: bool, display: &str) -> SavedWindow {
        SavedWindow {
            x,
            y,
            width: w,
            height: h,
            maximized,
            display: Some(display.into()),
        }
    }

    #[test]
    fn nothing_saved_opens_at_the_default_placement() {
        assert_eq!(placement(None, &displays()), None);
    }

    #[test]
    fn a_saved_window_reopens_where_it_was_on_its_monitor() {
        let s = saved(2100., 120., 1200., 800., false, "right");
        assert_eq!(
            placement(Some(&s), &displays()),
            Some(Placement {
                bounds: rect(2100., 120., 1200., 800.),
                maximized: false,
                display: Some("right".into()),
            })
        );
    }

    #[test]
    fn a_maximised_window_reopens_maximised_with_its_restore_bounds() {
        let s = saved(100., 100., 1100., 760., true, "left");
        let p = placement(Some(&s), &displays()).unwrap();
        assert!(p.maximized);
        assert_eq!(p.bounds, rect(100., 100., 1100., 760.));
    }

    #[test]
    fn a_window_whose_monitor_is_gone_is_centred_on_the_primary() {
        let s = saved(5000., 300., 1200., 800., false, "unplugged");
        let p = placement(Some(&s), &displays()).unwrap();
        assert_eq!(p.display.as_deref(), Some("left"));
        assert_eq!(p.bounds, rect(360., 120., 1200., 800.));
    }

    #[test]
    fn a_window_with_its_title_bar_off_screen_is_pulled_back_on() {
        // Above the top edge: the title strip can't be grabbed.
        let s = saved(100., -500., 1200., 800., false, "left");
        let p = placement(Some(&s), &displays()).unwrap();
        assert_eq!(p.bounds, rect(100., 0., 1200., 800.));
        // Only a 20 px sliver left of the right edge.
        let s = saved(1900., 100., 1200., 800., false, "left");
        assert_eq!(
            placement(Some(&s), &displays()).unwrap().bounds,
            rect(720., 100., 1200., 800.)
        );
    }

    #[test]
    fn a_window_whose_centre_left_its_monitor_is_pulled_back_on() {
        // Grabbable, but the centre (x 2100) is past the monitor's edge, where Windows
        // would drop the saved placement for its default one.
        let s = saved(1500., 200., 1200., 800., false, "left");
        assert_eq!(
            placement(Some(&s), &displays()).unwrap().bounds,
            rect(720., 200., 1200., 800.)
        );
    }

    #[test]
    fn a_window_partly_off_its_monitor_with_its_centre_on_stays_put() {
        let s = saved(1000., 200., 1200., 800., false, "left");
        assert_eq!(
            placement(Some(&s), &displays()).unwrap().bounds,
            rect(1000., 200., 1200., 800.)
        );
    }

    #[test]
    fn a_window_larger_than_its_monitor_is_shrunk_to_fit_and_centred() {
        let s = saved(-50., -20., 2400., 1300., false, "left");
        let p = placement(Some(&s), &displays()).unwrap();
        assert_eq!(p.bounds, rect(0., 0., 1920., 1040.));
    }

    #[test]
    fn junk_sizes_are_dropped() {
        for (w, h) in [
            (f32::NAN, 800.),
            (1200., f32::INFINITY),
            (100., 800.),
            (1200., 100.),
            (9000., 800.),
        ] {
            let s = saved(100., 100., w, h, false, "left");
            assert_eq!(placement(Some(&s), &displays()), None, "{w}×{h}");
        }
        let s = saved(f32::NAN, 100., 1200., 800., false, "left");
        assert_eq!(placement(Some(&s), &displays()), None);
    }

    #[test]
    fn no_monitors_known_opens_at_the_default_placement() {
        let s = saved(100., 100., 1200., 800., false, "left");
        assert_eq!(placement(Some(&s), &[]), None);
    }

    #[test]
    fn a_saved_window_without_a_monitor_uses_the_primary() {
        let mut s = saved(100., 100., 1200., 800., false, "left");
        s.display = None;
        assert_eq!(
            placement(Some(&s), &displays()).unwrap().display.as_deref(),
            Some("left")
        );
    }

    #[test]
    fn the_saved_state_round_trips_through_json() {
        let s = saved(-1200.5, 40., 1100., 760., true, "right");
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "x": -1200.5, "y": 40.0, "width": 1100.0, "height": 760.0,
                "maximized": true, "display": "right"
            })
        );
        assert_eq!(SavedWindow::from_json(&v), Some(s));
    }

    #[test]
    fn a_malformed_saved_state_reads_as_nothing() {
        for v in [
            serde_json::json!(null),
            serde_json::json!("big"),
            serde_json::json!({ "x": 1, "y": 2 }),
            serde_json::json!({ "x": "1", "y": 2, "width": 3, "height": 4, "maximized": false }),
        ] {
            assert_eq!(SavedWindow::from_json(&v), None, "{v}");
        }
        // A missing monitor is fine.
        let v =
            serde_json::json!({ "x": 1, "y": 2, "width": 800, "height": 600, "maximized": false });
        assert_eq!(SavedWindow::from_json(&v).unwrap().display, None);
    }
}
