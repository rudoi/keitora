//! The rail's title marquee (`Lane.tsx`'s ticker and `App.css`'s `lane-marquee`): which
//! titles scroll, how far, and on what timing.
//!
//! An overflowing title, while its lane is hovered, is drawn twice [`GAP`] apart and
//! scrolls left by its width plus the gap, so each loop joins the next with no jump. Each
//! loop holds still for its first [`HOLD`] share, then travels the rest at about [`SPEED`];
//! a loop lasts at least [`MIN_LOOP`] seconds, rounded to a tenth. The app runs the loop as
//! a timed transformation; [`held_offset`] places a held screenshot pose.

/// The space between the title and its second copy, in px.
pub const GAP: f32 = 32.0;
/// The scroll speed, in px per second, before the minimum loop slows it.
pub const SPEED: f32 = 40.0;
/// The share of each loop spent holding still at the start.
pub const HOLD: f32 = 0.14;
/// The shortest loop, in seconds.
pub const MIN_LOOP: f32 = 4.0;

/// Whether a title of width `text` overflows a box of width `room`: strictly wider, in whole
/// px, as a browser's `scrollWidth > clientWidth` compares them.
pub fn overflows(text: f32, room: f32) -> bool {
    text.ceil() > room.ceil()
}

/// One overflowing title's loop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarqueePlan {
    /// How far the title travels in a loop, in px: its width plus [`GAP`], in whole device
    /// pixels (so the wrap lands exactly on the second copy).
    pub shift: f32,
    /// The whole loop, in seconds.
    pub period: f32,
    /// The hold at the start of each loop, in seconds.
    pub hold: f32,
    /// The travel after the hold, in seconds.
    pub travel: f32,
}

/// The loop for a title of width `text` (px) at display `scale` (device px per px).
pub fn plan(text: f32, scale: f32) -> MarqueePlan {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let shift = ((text.ceil() + GAP) * scale).round() / scale;
    let period = round_tenth((shift / SPEED / (1.0 - HOLD)).max(MIN_LOOP));
    let hold = period * HOLD;
    MarqueePlan {
        shift,
        period,
        hold,
        travel: period - hold,
    }
}

/// `x` to one decimal place, halves away from zero (`Number.toFixed(1)` for these values).
fn round_tenth(x: f32) -> f32 {
    (x * 10.0).round() / 10.0
}

/// The offset at `pose` (0..=1) of one loop's travel, for held screenshots.
pub fn held_offset(plan: &MarqueePlan, pose: f32) -> f32 {
    -plan.shift * pose.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn only_a_strictly_wider_title_overflows() {
        assert!(!overflows(100.0, 100.0));
        assert!(!overflows(99.4, 100.0));
        assert!(
            overflows(100.2, 100.0),
            "a fraction over is a whole px over"
        );
        assert!(overflows(180.0, 120.0));
    }

    #[test]
    fn the_shift_is_the_width_plus_the_gap_in_whole_device_px() {
        assert_eq!(plan(268.0, 1.0).shift, 300.0);
        assert_eq!(plan(267.3, 1.0).shift, 300.0, "the width rounds up");
        // At 1.25x, 300 px is 375 device px exactly; 301 px is 376.25, snapped to 376.
        assert_eq!(plan(268.0, 1.25).shift, 300.0);
        assert!(close(plan(269.0, 1.25).shift * 1.25, 376.0));
    }

    #[test]
    fn a_loop_runs_at_the_speed_with_a_floor_rounded_to_a_tenth() {
        // 300 px: 300 / 40 / 0.86 = 8.72 s, shown as 8.7.
        let p = plan(268.0, 1.0);
        assert!(close(p.period, 8.7), "{p:?}");
        // 100 px: 2.9 s, floored to 4.0.
        let p = plan(68.0, 1.0);
        assert!(close(p.period, 4.0), "{p:?}");
        // The travel runs at about 40 px/s (the period's rounding aside).
        let p = plan(500.0, 1.0);
        assert!((p.shift / p.travel - SPEED).abs() < 0.5, "{p:?}");
    }

    #[test]
    fn each_loop_holds_for_its_first_fourteen_percent() {
        let p = plan(268.0, 1.0);
        assert!(close(p.hold, 8.7 * 0.14));
        assert!(close(p.hold + p.travel, p.period));
    }

    #[test]
    fn a_held_pose_is_a_share_of_the_shift() {
        let p = plan(268.0, 1.0);
        assert_eq!(held_offset(&p, 0.0), 0.0);
        assert!(close(held_offset(&p, 0.5), -150.0));
        assert!(close(held_offset(&p, 2.0), -300.0), "clamped");
    }
}
