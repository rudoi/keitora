//! Pointer drag reorder of the project groups as plain data, after `RailProjects.tsx`.
//!
//! A drag never moves or collapses anything. The dragged group stays where it is, dimmed;
//! a one-row copy of its header follows the pointer; and a line marks the gap it would
//! drop into. The gap is worked out from the copy's vertical centre against each group's
//! header (`insertion_index`), using where the groups were laid out at the last prepaint.
//! While the rail scrolls under a still pointer, that layout is shifted by the scroll
//! instead of waiting for the next frame.
//!
//! No GPUI in the tracking: the rail view feeds pointer positions, layout and scroll
//! offsets in, and reads the slot and the line back out. The two GPUI helpers at the end
//! ([`AutoScroll`] and [`cancel_orphan_drag`]) are shared by the rail's and the board's
//! drags.

use std::borrow::Cow;
use std::time::Duration;

use gpui_kit::{App, Context, Task, Window};

#[cfg(any(test, feature = "screenshot"))]
use crate::rail::drop::slot_target_y;
use crate::rail::drop::{insertion_index, is_noop_slot, line_offset, VSpan};

/// What a group header carries while it is dragged (GPUI's typed drag payload).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupDrag {
    pub key: String,
}

/// Where the group cards and their headers were laid out at the last prepaint, in window
/// coordinates, and the scroll offset they were measured at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DropGeometry {
    pub cards: Vec<VSpan>,
    pub heads: Vec<VSpan>,
    /// The cards' left edge and width (the lifted copy takes its header's width).
    pub card_left: f32,
    pub card_width: f32,
    /// The top of the list the line is positioned in.
    pub list_top: f32,
    /// The list's scroll offset (`<= 0`) when this was measured.
    pub scroll_y: f32,
}

fn shift(s: VSpan, d: f32) -> VSpan {
    VSpan::new(s.top + d, s.bottom + d)
}

impl DropGeometry {
    /// The same layout once the list has scrolled to `scroll_y` (this one, borrowed, when
    /// it hasn't moved: the usual case on a drag move).
    pub fn scrolled(&self, scroll_y: f32) -> Cow<'_, DropGeometry> {
        let d = scroll_y - self.scroll_y;
        if d == 0.0 {
            return Cow::Borrowed(self);
        }
        Cow::Owned(DropGeometry {
            cards: self.cards.iter().map(|s| shift(*s, d)).collect(),
            heads: self.heads.iter().map(|s| shift(*s, d)).collect(),
            card_left: self.card_left,
            card_width: self.card_width,
            list_top: self.list_top + d,
            scroll_y,
        })
    }
}

/// The drag in progress.
#[derive(Clone, Debug, PartialEq)]
pub struct DragState {
    /// The dragged group's registry key.
    pub key: String,
    /// Its index in the order shown.
    pub from: usize,
    /// The insertion slot it would drop into (`0..=n`).
    pub slot: usize,
    /// How far below the grabbed header's top the pointer held it.
    pub grab_y: f32,
    /// The grabbed header's height: the lifted copy's box.
    pub head_h: f32,
    /// The last pointer y seen, in window coordinates.
    pub pointer_y: Option<f32>,
    /// The drop line's centre, from the list's top; `None` hides it.
    pub line: Option<f32>,
    /// Picked up from the keyboard (the grip's Space or Enter): the arrows move the slot,
    /// no pointer tracks it, and no GPUI drag backs it.
    pub keyboard: bool,
}

impl DragState {
    /// A drag picked up from the keyboard: no pointer grabbed it.
    pub fn keyboard(key: &str, from: usize, head_h: f32) -> Self {
        DragState {
            keyboard: true,
            ..DragState::new(key, from, 0.0, head_h)
        }
    }

    pub fn new(key: &str, from: usize, grab_y: f32, head_h: f32) -> Self {
        DragState {
            key: key.to_string(),
            from,
            slot: from,
            grab_y,
            head_h,
            pointer_y: None,
            line: None,
            keyboard: false,
        }
    }
}

/// The lifted copy's vertical centre for a pointer at `pointer_y`: the copy keeps the
/// header's box and the spot it was grabbed at.
pub fn overlay_centre(pointer_y: f32, grab_y: f32, head_h: f32) -> f32 {
    pointer_y - grab_y + head_h / 2.0
}

/// How far inside the visible list the line is kept, so a gap below a tall open group
/// still shows.
const LINE_INSET: f32 = 2.0;

/// Bring the drag up to date against `g`: the slot from the copy's centre, then the line,
/// hidden on a slot that would not move anything and kept inside `view` (the visible part
/// of the list). `from` is the dragged group's index in the order shown now, if it is
/// still there. True when the slot or the line changed.
pub fn track(
    d: &mut DragState,
    from: Option<usize>,
    g: &DropGeometry,
    view: Option<VSpan>,
) -> bool {
    let before = (d.slot, d.line);
    if let Some(from) = from {
        d.from = from;
    }
    if let Some(y) = d.pointer_y {
        d.slot = insertion_index(&g.heads, overlay_centre(y, d.grab_y, d.head_h));
    }
    d.line = if is_noop_slot(d.slot, d.from) {
        None
    } else {
        line_offset(&g.cards, d.slot as i64, g.list_top).map(|top| match view {
            Some(v) => top
                .min(v.bottom - g.list_top - LINE_INSET)
                .max(v.top - g.list_top + LINE_INSET),
            None => top,
        })
    };
    (d.slot, d.line) != before
}

/// The edge band where a held drag scrolls the list, at most a quarter of the view.
pub const AUTOSCROLL_ZONE: f32 = 40.0;
/// The fastest scroll, in px per step, reached at (or past) the very edge.
pub const AUTOSCROLL_MAX: f32 = 12.0;
/// One auto-scroll step (about a frame).
pub const AUTOSCROLL_TICK: Duration = Duration::from_millis(16);

/// How far one auto-scroll step moves for a pointer at `pointer_y` over `view`: negative
/// toward the top, positive toward the end, zero away from the edges. It grows toward
/// the edge, and stays at full speed past it.
pub fn autoscroll_step(pointer_y: f32, view: VSpan) -> f32 {
    let zone = AUTOSCROLL_ZONE.min((view.bottom - view.top) / 4.0);
    if zone <= 0.0 {
        return 0.0;
    }
    let speed = |depth: f32| AUTOSCROLL_MAX * (depth / zone).clamp(0.0, 1.0);
    if pointer_y < view.top + zone {
        -speed(view.top + zone - pointer_y)
    } else if pointer_y > view.bottom - zone {
        speed(pointer_y - (view.bottom - zone))
    } else {
        0.0
    }
}

/// The scroll offset after a step of `step` px from `offset_y`, kept within
/// `-max_scroll..=0` (offsets grow negative as the list scrolls down).
pub fn scrolled_offset(offset_y: f32, step: f32, max_scroll: f32) -> f32 {
    (offset_y - step).clamp(-max_scroll.max(0.0), 0.0)
}

/// The loop that scrolls a list while a drag is held near one of its edges: one at a
/// time, a step every `AUTOSCROLL_TICK` until the step says to stop.
#[derive(Default)]
pub struct AutoScroll {
    task: Option<Task<()>>,
    running: bool,
}

impl AutoScroll {
    /// Start the loop on view `V` unless it runs. `tick` takes one step and says whether
    /// to go on; `field` finds this loop in the view, to mark it stopped.
    pub fn start<V: 'static>(
        &mut self,
        cx: &mut Context<V>,
        field: fn(&mut V) -> &mut AutoScroll,
        tick: fn(&mut V, &mut Context<V>) -> bool,
    ) {
        if self.running {
            return;
        }
        self.running = true;
        self.task = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(AUTOSCROLL_TICK).await;
            let go = this.update(cx, |v, cx| {
                let go = tick(v, cx);
                if !go {
                    field(v).running = false;
                }
                go
            });
            if !matches!(go, Ok(true)) {
                break;
            }
        }));
    }

    /// Stop the loop (the drag ended).
    pub fn stop(&mut self) {
        self.task = None;
        self.running = false;
    }
}

/// GPUI has no drag-cancel callback: a drag of ours that ended without reaching our drop
/// handler (released outside the window, or ended by the platform) shows up at a render
/// as our drag (`ours`) with no active GPUI drag. It is cancelled once the render is
/// over, if it still is one then.
pub fn cancel_orphan_drag<V: 'static>(
    this: &V,
    window: &mut Window,
    cx: &mut Context<V>,
    ours: fn(&V, &App) -> bool,
    cancel: fn(&mut V, &mut Window, &mut Context<V>),
) {
    if ours(this, cx) && !cx.has_active_drag() {
        cx.defer_in(window, move |this, window, cx| {
            if ours(this, cx) && !cx.has_active_drag() {
                cancel(this, window, cx);
            }
        });
    }
}

/// Pointer positions for a scripted drag (the screenshot demo and the perf run): from the
/// middle of the header at `from`, nudged past GPUI's drag threshold, then in `steps`
/// even moves to where the copy's centre lands in `slot`. `None` without that header.
#[cfg(any(test, feature = "screenshot"))]
pub fn scripted_path(g: &DropGeometry, from: usize, slot: usize, steps: usize) -> Option<Vec<f32>> {
    let head = g.heads.get(from)?;
    let start = (head.top + head.bottom) / 2.0;
    // The drag starts once the pointer is past the threshold, and the copy keeps that
    // nudge as its grab offset; aim the copy's centre, not the pointer.
    let nudge = NUDGE;
    let target = slot_target_y(&g.heads, slot as i64)? + nudge;
    let steps = steps.max(1);
    let mut out = vec![start, start + nudge];
    let from_y = start + nudge;
    out.extend((1..=steps).map(|i| from_y + (target - from_y) * i as f32 / steps as f32));
    Some(out)
}

/// The first scripted move: past GPUI's 2 px drag threshold.
#[cfg(any(test, feature = "perf", feature = "screenshot"))]
pub const NUDGE: f32 = 3.0;

#[cfg(test)]
mod tests {
    use super::*;

    /// `track`, finding the dragged group in `keys`.
    fn track_keys(
        d: &mut DragState,
        keys: &[String],
        g: &DropGeometry,
        view: Option<VSpan>,
    ) -> bool {
        let from = keys.iter().position(|k| *k == d.key);
        track(d, from, g, view)
    }

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    // Three collapsed 44px groups with a 6px gap, the list starting at y = 100.
    fn geom() -> DropGeometry {
        let cards = vec![
            VSpan::new(100.0, 144.0),
            VSpan::new(150.0, 194.0),
            VSpan::new(200.0, 244.0),
        ];
        let heads = cards
            .iter()
            .map(|c| VSpan::new(c.top + 1.0, c.bottom - 1.0))
            .collect();
        DropGeometry {
            cards,
            heads,
            card_left: 10.0,
            card_width: 284.0,
            list_top: 100.0,
            scroll_y: 0.0,
        }
    }

    fn drag(from: usize) -> DragState {
        // Grabbed at the header's middle.
        DragState::new(["a", "b", "c"][from], from, 21.0, 42.0)
    }

    #[test]
    fn the_copy_centre_keeps_the_grab_point() {
        assert_eq!(overlay_centre(121.0, 21.0, 42.0), 121.0);
        // Grabbed near its top, the copy hangs below the pointer.
        assert_eq!(overlay_centre(121.0, 5.0, 42.0), 137.0);
    }

    #[test]
    fn a_drag_starts_where_it_is_with_no_line() {
        let d = drag(1);
        assert_eq!((d.from, d.slot, d.line), (1, 1, None));
    }

    #[test]
    fn tracking_finds_the_slot_from_the_copy_centre_and_draws_the_line() {
        let k = keys(&["a", "b", "c"]);
        let mut d = drag(2);
        d.pointer_y = Some(110.0);
        assert!(track_keys(&mut d, &k, &geom(), None));
        assert_eq!(d.slot, 0);
        // Just above the first card.
        assert_eq!(d.line, Some(-3.0));
        d.pointer_y = Some(160.0);
        track_keys(&mut d, &k, &geom(), None);
        assert_eq!(d.slot, 1);
        // The middle of the gap between the first two cards.
        assert_eq!(d.line, Some(47.0));
    }

    #[test]
    fn a_noop_slot_hides_the_line() {
        let k = keys(&["a", "b", "c"]);
        let mut d = drag(1);
        d.pointer_y = Some(185.0);
        track_keys(&mut d, &k, &geom(), None);
        assert_eq!((d.slot, d.line), (2, None));
        d.pointer_y = Some(130.0);
        track_keys(&mut d, &k, &geom(), None);
        assert_eq!((d.slot, d.line), (1, None));
    }

    #[test]
    fn the_line_stays_inside_the_view() {
        let k = keys(&["a", "b", "c"]);
        let mut d = drag(0);
        d.pointer_y = Some(400.0);
        track_keys(&mut d, &k, &geom(), Some(VSpan::new(100.0, 220.0)));
        assert_eq!(d.slot, 3);
        // 247 - 100 would be past the view's bottom; it is kept 2px inside.
        assert_eq!(d.line, Some(118.0));
    }

    #[test]
    fn tracking_follows_the_group_when_the_order_changes_under_it() {
        let mut d = drag(0);
        d.pointer_y = Some(121.0);
        track_keys(&mut d, &keys(&["b", "c", "a"]), &geom(), None);
        assert_eq!(d.from, 2);
        assert_eq!(d.slot, 0);
        assert_eq!(d.line, Some(-3.0));
    }

    #[test]
    fn scrolling_shifts_the_layout() {
        let base = geom();
        let g = base.scrolled(-30.0);
        assert_eq!(g.cards[0], VSpan::new(70.0, 114.0));
        assert_eq!(g.heads[2], VSpan::new(171.0, 213.0));
        assert_eq!(g.list_top, 70.0);
        assert_eq!(g.scroll_y, -30.0);
        assert_eq!(*geom().scrolled(0.0), geom());
        assert!(matches!(geom().scrolled(0.0), Cow::Borrowed(_)));
    }

    #[test]
    fn a_still_pointer_lands_in_a_later_slot_as_the_list_scrolls_up_under_it() {
        let k = keys(&["a", "b", "c"]);
        let mut d = drag(0);
        d.pointer_y = Some(160.0);
        track_keys(&mut d, &k, &geom(), None);
        assert_eq!(d.slot, 1);
        track_keys(&mut d, &k, &geom().scrolled(-40.0), None);
        assert_eq!(d.slot, 2);
    }

    #[test]
    fn autoscroll_is_still_away_from_the_edges() {
        let v = VSpan::new(100.0, 500.0);
        assert_eq!(autoscroll_step(300.0, v), 0.0);
        assert_eq!(autoscroll_step(140.0, v), 0.0);
        assert_eq!(autoscroll_step(460.0, v), 0.0);
    }

    #[test]
    fn autoscroll_speeds_up_toward_each_edge() {
        let v = VSpan::new(100.0, 500.0);
        assert_eq!(autoscroll_step(120.0, v), -6.0);
        assert_eq!(autoscroll_step(100.0, v), -12.0);
        assert_eq!(autoscroll_step(480.0, v), 6.0);
        assert_eq!(autoscroll_step(500.0, v), 12.0);
        // Past an edge it holds full speed.
        assert_eq!(autoscroll_step(20.0, v), -12.0);
        assert_eq!(autoscroll_step(900.0, v), 12.0);
    }

    #[test]
    fn a_short_view_narrows_the_band() {
        let v = VSpan::new(0.0, 80.0);
        // The band is 20px, not 40: the middle stays still.
        assert_eq!(autoscroll_step(40.0, v), 0.0);
        assert_eq!(autoscroll_step(10.0, v), -6.0);
        assert_eq!(autoscroll_step(0.0, VSpan::new(0.0, 0.0)), 0.0);
    }

    #[test]
    fn scrolling_is_kept_within_the_content() {
        assert_eq!(scrolled_offset(0.0, 12.0, 300.0), -12.0);
        assert_eq!(scrolled_offset(-295.0, 12.0, 300.0), -300.0);
        assert_eq!(scrolled_offset(-5.0, -12.0, 300.0), 0.0);
        assert_eq!(scrolled_offset(0.0, 12.0, 0.0), 0.0);
    }

    #[test]
    fn a_scripted_path_lands_the_copy_in_its_slot() {
        let g = geom();
        let path = scripted_path(&g, 0, 2, 4).unwrap();
        assert_eq!(path.len(), 6);
        assert_eq!(path[0], 122.0);
        assert_eq!(path[1], 125.0);
        // Grabbed at the nudged point, the copy's centre ends on the slot's target.
        let k = keys(&["a", "b", "c"]);
        let mut d = DragState::new("a", 0, path[1] - g.heads[0].top, 42.0);
        d.pointer_y = path.last().copied();
        track_keys(&mut d, &k, &g, None);
        assert_eq!(d.slot, 2);
        assert!(scripted_path(&g, 9, 0, 4).is_none());
    }
}
