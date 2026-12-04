//! Where a keystroke's UI hop goes: the typing run's frame trace.
//!
//! The typing run already stamps when an echo Frame was read and when the model
//! that shows it reached the screen (`frame_read_to_painted`). The trace splits
//! that hop. The pane stamps when its pump woke for a batch, and every stamped
//! draw hands back [`DrawStamps`]: the pane's render, the terminal element's
//! prepaint and paint, the moment the draw's `Present` returned, and where that
//! fell against DWM's clock (see [`DwmClock`]). [`FrameTrace::hops`] joins each echoed
//! key to its wake and to the first draw that showed it, as `ui_*` hops.
//!
//! Stamps are only taken while a probe asks for paint stamps, and the module is only
//! built for tests and the `perf` feature, so an ordinary build pays nothing.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use keitora_probe::typing::{ms_between, KeyRecord};

/// One stamped draw of a pane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawStamps {
    /// The model version this draw painted.
    pub version: u64,
    /// The pane's `render` began.
    pub render: Instant,
    /// The terminal element's prepaint (row shaping) began and ended.
    pub prepaint_start: Instant,
    pub prepaint_end: Instant,
    /// The terminal element's paint ended.
    pub paint_end: Instant,
    /// The draw's `Present` had returned (the first effect after the frame).
    pub presented: Option<Instant>,
    /// DWM's clock read right after `presented`, on the first draw of a version
    /// only; `None` where it can't be read.
    pub dwm: Option<DwmClock>,
    /// Rows the prepaint had to shape (line-cache misses).
    pub line_misses: u64,
}

/// The wakes and draws of one typing repeat.
#[derive(Debug, Default)]
pub struct FrameTrace {
    wakes: Vec<Instant>,
    draws: Vec<DrawStamps>,
}

/// One echoed key, joined to its pump wake and to the first draw that showed it.
struct Joined<'a> {
    key: &'a KeyRecord,
    read: Instant,
    wake: Option<Instant>,
    draw: Option<&'a DrawStamps>,
}

/// Where each stamp of a joined key is (free functions, so the hop table can hold
/// them for any key's lifetime).
mod at {
    use super::*;

    pub fn read(j: &Joined) -> Option<Instant> {
        Some(j.read)
    }
    pub fn wake(j: &Joined) -> Option<Instant> {
        j.wake
    }
    pub fn applied(j: &Joined) -> Option<Instant> {
        j.key.applied
    }
    pub fn painted(j: &Joined) -> Option<Instant> {
        j.key.painted
    }
    pub fn render(j: &Joined) -> Option<Instant> {
        Some(j.draw?.render)
    }
    pub fn prepaint_start(j: &Joined) -> Option<Instant> {
        Some(j.draw?.prepaint_start)
    }
    pub fn prepaint_end(j: &Joined) -> Option<Instant> {
        Some(j.draw?.prepaint_end)
    }
    pub fn paint_end(j: &Joined) -> Option<Instant> {
        Some(j.draw?.paint_end)
    }
    pub fn presented(j: &Joined) -> Option<Instant> {
        j.draw?.presented
    }
    fn dwm(j: &Joined, f: fn(&DwmClock) -> Duration) -> Option<Instant> {
        let d = j.draw?;
        Some(d.presented? + f(d.dwm.as_ref()?))
    }
    pub fn vblank(j: &Joined) -> Option<Instant> {
        dwm(j, |c| c.to_vblank)
    }
    pub fn target(j: &Joined) -> Option<Instant> {
        dwm(j, |c| c.to_target)
    }
}

type Stamp = fn(&Joined) -> Option<Instant>;

/// Every hop: `ui_<from>_to_<to>` (no dots: the harness splits paths on them).
const HOPS: [(&str, Stamp, Stamp); 15] = [
    ("ui_read_to_wake", at::read, at::wake),
    ("ui_wake_to_applied", at::wake, at::applied),
    ("ui_applied_to_render", at::applied, at::render),
    ("ui_render_to_prepaint", at::render, at::prepaint_start),
    ("ui_prepaint", at::prepaint_start, at::prepaint_end),
    ("ui_prepaint_to_paint_end", at::prepaint_end, at::paint_end),
    // The terminal element's whole paint: row shaping through the last glyph.
    (
        "ui_prepaint_start_to_paint_end",
        at::prepaint_start,
        at::paint_end,
    ),
    ("ui_paint_end_to_presented", at::paint_end, at::presented),
    ("ui_render_to_presented", at::render, at::presented),
    ("ui_presented_to_painted", at::presented, at::painted),
    ("ui_presented_to_vblank", at::presented, at::vblank),
    ("ui_read_to_presented", at::read, at::presented),
    ("ui_read_to_vblank", at::read, at::vblank),
    ("ui_presented_to_target", at::presented, at::target),
    ("ui_read_to_target", at::read, at::target),
];

impl FrameTrace {
    /// The pane's pump woke for a batch of events.
    pub fn pump_woke(&mut self, at: Instant) {
        self.wakes.push(at);
    }

    /// A stamped draw finished (its `Present` returned).
    pub fn drawn(&mut self, s: DrawStamps) {
        self.draws.push(s);
    }

    /// The first wake at or after `t` (wakes arrive in order).
    fn wake_after(&self, t: Instant) -> Option<Instant> {
        let i = self.wakes.partition_point(|w| *w < t);
        self.wakes.get(i).copied()
    }

    /// The first draw of a version at or after `version`. Draws arrive in order
    /// and the version never goes back, so this is the draw that first showed it.
    fn draw_of(&self, version: u64) -> Option<&DrawStamps> {
        let i = self.draws.partition_point(|d| d.version < version);
        self.draws.get(i)
    }

    /// Per-hop samples in ms for every echoed key (dropped keys left out), named as
    /// in [`HOPS`]; `ui_line_misses` is a count per key's draw.
    pub fn hops(&self, keys: &[KeyRecord]) -> BTreeMap<String, Vec<f64>> {
        let mut out: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for key in keys.iter().filter(|k| !k.dropped) {
            let (Some(read), Some(version)) = (key.echo_frame, key.applied_version) else {
                continue;
            };
            let j = Joined {
                key,
                read,
                wake: self.wake_after(read),
                draw: self.draw_of(version),
            };
            for (name, from, to) in HOPS {
                if let Some(v) = ms_between(from(&j), to(&j)) {
                    out.entry(name.to_string()).or_default().push(v);
                }
            }
            if let Some(d) = j.draw {
                out.entry("ui_line_misses".to_string())
                    .or_default()
                    .push(d.line_misses as f64);
            }
        }
        out
    }
}

/// From `now` to the first vblank after it, in counter ticks, on a grid of
/// `period` ticks through `vblank` (any vblank, earlier or later). `None` for a
/// zero period.
#[cfg(any(test, windows))]
pub fn ticks_to_next_vblank(now: u64, vblank: u64, period: u64) -> Option<u64> {
    if period == 0 {
        return None;
    }
    let phase = if now >= vblank {
        (now - vblank) % period
    } else {
        (period - (vblank - now) % period) % period
    };
    Some(period - phase)
}

/// DWM's composition clock, seen from one moment (only Windows reads one).
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(not(any(test, windows)), allow(dead_code))]
pub struct DwmClock {
    /// To the display's next vblank (a lower bound for the frame's scan-out).
    pub to_vblank: Duration,
    /// To the vblank DWM's next composition targets (`qpcVBlank`, which DWM keeps
    /// ahead of now): when a frame presented now is expected on the glass, if that
    /// composition picks it up.
    pub to_target: Duration,
}

/// DWM's clock from `now`, in counter ticks: the next vblank on the grid, and the
/// composition's target vblank (`vblank`) when it is still ahead, else the next.
#[cfg(any(test, windows))]
pub fn dwm_clock_ticks(now: u64, vblank: u64, period: u64) -> Option<(u64, u64)> {
    let next = ticks_to_next_vblank(now, vblank, period)?;
    let target = if vblank > now { vblank - now } else { next };
    Some((next, target))
}

/// DWM's composition clock, read now.
#[cfg(all(windows, feature = "perf"))]
pub fn dwm_clock() -> Option<DwmClock> {
    use windows_sys::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    // SAFETY: plain out-parameters; a null HWND asks for the whole desktop's timing.
    unsafe {
        let mut info: DWM_TIMING_INFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<DWM_TIMING_INFO>() as u32;
        if DwmGetCompositionTimingInfo(std::ptr::null_mut(), &mut info) < 0 {
            return None;
        }
        let (mut now, mut freq) = (0i64, 0i64);
        if QueryPerformanceCounter(&mut now) == 0 || QueryPerformanceFrequency(&mut freq) == 0 {
            return None;
        }
        let (next, target) = dwm_clock_ticks(now as u64, info.qpcVBlank, info.qpcRefreshPeriod)?;
        let d = |ticks: u64| Duration::from_secs_f64(ticks as f64 / freq.max(1) as f64);
        Some(DwmClock {
            to_vblank: d(next),
            to_target: d(target),
        })
    }
}

#[cfg(not(all(windows, feature = "perf")))]
pub fn dwm_clock() -> Option<DwmClock> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    fn key(read: Instant, applied: Instant, version: u64, painted: Instant) -> KeyRecord {
        KeyRecord {
            ch: 'a',
            injected: None,
            stdin: None,
            first_frame: None,
            echo_frame: Some(read),
            cursor_frame: None,
            col: None,
            wrap: false,
            inject_phase: None,
            stdin_phase: None,
            inject_late_ms: None,
            applied: Some(applied),
            applied_version: Some(version),
            painted: Some(painted),
            dropped: false,
        }
    }

    fn draw(base: Instant, version: u64, start: u64) -> DrawStamps {
        DrawStamps {
            version,
            render: at(base, start),
            prepaint_start: at(base, start + 1),
            prepaint_end: at(base, start + 2),
            paint_end: at(base, start + 3),
            presented: Some(at(base, start + 4)),
            dwm: Some(DwmClock {
                to_vblank: Duration::from_millis(2),
                to_target: Duration::from_millis(6),
            }),
            line_misses: 1,
        }
    }

    #[test]
    fn a_key_joins_its_wake_and_the_first_draw_that_showed_it() {
        let b = Instant::now();
        let mut t = FrameTrace::default();
        t.pump_woke(at(b, 5));
        t.pump_woke(at(b, 11));
        t.pump_woke(at(b, 30));
        t.drawn(draw(b, 1, 0));
        t.drawn(draw(b, 3, 20));
        t.drawn(draw(b, 4, 40));
        // Read at 10, woke at 11, applied at 12 as version 2: the draw of version
        // 3 at 20 is the first to show it.
        let h = t.hops(&[key(at(b, 10), at(b, 12), 2, at(b, 30))]);
        let one = |name: &str| h[name].as_slice().to_vec();
        assert_eq!(one("ui_read_to_wake"), vec![1.0]);
        assert_eq!(one("ui_wake_to_applied"), vec![1.0]);
        assert_eq!(one("ui_applied_to_render"), vec![8.0]);
        assert_eq!(one("ui_render_to_prepaint"), vec![1.0]);
        assert_eq!(one("ui_prepaint"), vec![1.0]);
        assert_eq!(one("ui_prepaint_to_paint_end"), vec![1.0]);
        assert_eq!(one("ui_prepaint_start_to_paint_end"), vec![2.0]);
        assert_eq!(one("ui_paint_end_to_presented"), vec![1.0]);
        assert_eq!(one("ui_render_to_presented"), vec![4.0]);
        assert_eq!(one("ui_presented_to_painted"), vec![6.0]);
        assert_eq!(one("ui_presented_to_vblank"), vec![2.0]);
        assert_eq!(one("ui_read_to_presented"), vec![14.0]);
        assert_eq!(one("ui_read_to_vblank"), vec![16.0]);
        assert_eq!(one("ui_presented_to_target"), vec![6.0]);
        assert_eq!(one("ui_read_to_target"), vec![20.0]);
        assert_eq!(one("ui_line_misses"), vec![1.0]);
    }

    #[test]
    fn hops_array_has_15_entries_and_new_hop_named() {
        assert_eq!(HOPS.len(), 15);
        let names: Vec<&str> = HOPS.iter().map(|(n, _, _)| *n).collect();
        assert!(names.contains(&"ui_prepaint_start_to_paint_end"));
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len());
        // No dots: the harness splits metric paths on them.
        assert!(names
            .iter()
            .all(|n| n.starts_with("ui_") && !n.contains('.')));
    }

    #[test]
    fn missing_stamps_leave_their_hops_out() {
        let b = Instant::now();
        let mut t = FrameTrace::default();
        let mut d = draw(b, 1, 0);
        d.presented = None;
        t.drawn(d);
        let mut dropped = key(at(b, 0), at(b, 0), 1, at(b, 9));
        dropped.dropped = true;
        let mut unread = key(at(b, 0), at(b, 0), 1, at(b, 9));
        unread.echo_frame = None;
        let h = t.hops(&[dropped, unread, key(at(b, 0), at(b, 0), 1, at(b, 9))]);
        // No wake was stamped, no Present: only the render-side hops remain.
        assert!(!h.contains_key("ui_read_to_wake"));
        assert!(!h.contains_key("ui_paint_end_to_presented"));
        assert!(!h.contains_key("ui_read_to_vblank"));
        assert_eq!(h["ui_prepaint"], vec![1.0]);
        // A key no draw has shown yet gets no draw hops.
        let h = FrameTrace::default().hops(&[key(at(b, 0), at(b, 0), 1, at(b, 9))]);
        assert!(h.is_empty());
    }

    #[test]
    fn the_next_vblank_is_on_the_grid_either_side_of_the_sample() {
        // Grid of 100 through 1_000.
        assert_eq!(ticks_to_next_vblank(1_030, 1_000, 100), Some(70));
        assert_eq!(ticks_to_next_vblank(1_000, 1_000, 100), Some(100));
        assert_eq!(ticks_to_next_vblank(1_299, 1_000, 100), Some(1));
        // A vblank sampled after `now` (the clock moved on in between).
        assert_eq!(ticks_to_next_vblank(950, 1_000, 100), Some(50));
        assert_eq!(ticks_to_next_vblank(800, 1_000, 100), Some(100));
        assert_eq!(ticks_to_next_vblank(5, 1_000, 0), None);
    }

    #[test]
    fn the_target_is_dwm_s_vblank_while_it_is_ahead() {
        // DWM keeps its target ahead: it is the target, not the next grid point.
        assert_eq!(dwm_clock_ticks(1_000, 1_170, 100), Some((70, 170)));
        // A stale target (already passed) falls back to the next vblank.
        assert_eq!(dwm_clock_ticks(1_030, 1_000, 100), Some((70, 70)));
        assert_eq!(dwm_clock_ticks(1_000, 1_000, 0), None);
    }
}
