//! The rail's title marquee: a hovered lane's overflowing task title and branch scroll, on GPUI's scene-animation path (no render per frame).
//!
//! The rules (overflow, travel, timing) are `crate::marquee::rules`. Here a row's text
//! is shaped and measured as it paints: text that fits paints plainly; text that overflows
//! is painted twice, one travel apart, as glyphs that move with a timed transformation
//! starting at the hover (`Window::paint_animated_text`, from the vendored GPUI core patch).
//! The window then presents at most `PULSE_FPS` frames a second while the lane stays
//! hovered, and the motion stops the moment the hover ends.
//!
//! The marquee is off under reduced motion and with `KEITORA_MARQUEE=off`; then no
//! lane uses this module and every title paints ellipsized. A screenshot holds a marquee at
//! one pose of its travel instead (`--marquee-pose`), painted still.

pub mod rules;

use std::time::Duration;

use crate::marquee::rules::{held_offset, overflows, plan, MarqueePlan};
use gpui_kit::prelude::*;
use gpui_kit::{
    canvas, point, px, App, Bounds, ContentMask, Global, Pixels, ShapedLine, SharedString,
    TextAlign, TimedTransformation, Transformation, Window,
};

use crate::motion::PULSE_FPS;

/// Whether the environment value `env` turns the marquee off.
pub fn switched_off(env: Option<&str>) -> bool {
    env.map(|v| v.trim().to_ascii_lowercase())
        .is_some_and(|v| matches!(v.as_str(), "off" | "0" | "false" | "no"))
}

/// The task title a held screenshot seeds its lane with: long enough to overflow any
/// lane.
#[cfg(any(test, feature = "screenshot"))]
pub const HELD_TITLE: &str =
    "Teach the api client to retry idempotent requests with jittered exponential backoff";

/// Give the mock's lane `lane` of the group `group` a task title long enough to overflow it
/// ([`HELD_TITLE`]), for a held marquee screenshot. Fails when the lane has no task.
#[cfg(feature = "screenshot")]
pub fn seed_held_title(mock: &keitora_demo::Demo, group: &str, lane: &str) -> Result<(), String> {
    let overview = futures::executor::block_on(mock.keitora().projects.projects_overview())
        .map_err(|e| e.to_string())?;
    let id = overview
        .iter()
        .find(|p| p.key == group)
        .ok_or("no such group")?
        .sessions
        .iter()
        .find(|s| s.worktree == lane)
        .and_then(|s| s.current_task_id)
        .ok_or("the lane has no task to show")?;
    mock.edit_task_title(group, id, HELD_TITLE)
        .map_err(|e| e.to_string())
}

/// Set when the marquee is off for this run (read once, at startup).
pub struct MarqueeOff;

impl Global for MarqueeOff {}

/// A screenshot's held marquee (`--marquee-pose`): the lane `lane` of the group `group`
/// shows as hovered, held `pose` (0..=1) of the way through its travel.
pub struct HeldMarquee {
    pub group: SharedString,
    pub lane: SharedString,
    pub pose: f32,
}

impl Global for HeldMarquee {}

/// How a marquee row moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarqueeClock {
    /// On the scene's clock, from `since` on the app's animation clock (the hover).
    Scene { since: Duration },
    /// Held at one pose of the travel, for a screenshot.
    Held(f32),
}

/// Whether marquees may run in `cx`: motion is on and the switch isn't off.
pub fn enabled(cx: &App) -> bool {
    !cx.reduce_motion() && !cx.has_global::<MarqueeOff>()
}

/// A marquee's motion on the scene clock: held for the start of each loop, then left by
/// the travel at constant speed, starting at `since`, on whole device pixels, at most
/// `PULSE_FPS` frames a second.
pub fn motion(plan: &MarqueePlan, since: Duration) -> TimedTransformation {
    TimedTransformation::new(Duration::from_secs_f32(plan.travel))
        .to(Transformation::translate(point(px(-plan.shift), px(0.))))
        .with_delay(Duration::from_secs_f32(plan.hold))
        .starting_at(since)
        .with_pixel_snap()
        .with_max_fps(PULSE_FPS)
}

/// Whether a shaped line has an emoji glyph (those don't move; the line paints still).
fn has_emoji(line: &ShapedLine) -> bool {
    line.runs
        .iter()
        .any(|r| r.glyphs.iter().any(|g| g.is_emoji))
}

/// A row's text as a marquee on `clock`, filling its row. It takes the row's text style
/// (font, size and color) from the element it sits in.
pub fn marquee(text: SharedString, clock: MarqueeClock) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| paint(&text, clock, bounds, window, cx),
    )
    .w_full()
    .h_full()
}

fn paint(
    text: &SharedString,
    clock: MarqueeClock,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(text.len());
    let line = window
        .text_system()
        .shape_line(text.clone(), font_size, &[run], None);
    let height = bounds.size.height;
    let at = |dx: f32| point(bounds.origin.x + px(dx), bounds.origin.y);
    let draw = |dx: f32, window: &mut Window, cx: &mut App| {
        // A paint error (a glyph that won't rasterize) only loses that row's text.
        let _ = line.paint(at(dx), height, TextAlign::Left, None, window, cx);
    };
    // Text that fits, or with an emoji (which can't move), paints still, kept to its row.
    if !overflows(f32::from(line.width), f32::from(bounds.size.width)) || has_emoji(&line) {
        window.with_content_mask(Some(ContentMask { bounds }), |w| draw(0.0, w, cx));
        return;
    }
    let plan = plan(f32::from(line.width), window.scale_factor());
    match clock {
        MarqueeClock::Scene { since } => {
            window.paint_animated_text(bounds, px(plan.shift), motion(&plan, since), |w| {
                draw(0.0, w, cx);
                draw(plan.shift, w, cx);
            });
        }
        MarqueeClock::Held(pose) => {
            let dx = held_offset(&plan, pose);
            window.with_content_mask(Some(ContentMask { bounds }), |w| {
                draw(dx, w, cx);
                draw(dx + plan.shift, w, cx);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_turns_off_on_the_usual_words() {
        for v in ["off", "OFF", " 0 ", "false", "no"] {
            assert!(switched_off(Some(v)), "{v}");
        }
        for v in ["on", "1", "", "yes"] {
            assert!(!switched_off(Some(v)), "{v}");
        }
        assert!(!switched_off(None));
    }

    #[test]
    fn the_motion_holds_then_travels_the_shift_from_the_hover() {
        let p = plan(268.0, 1.0);
        let since = Duration::from_secs(5);
        let m = motion(&p, since);
        let left = |x: f32| Transformation::translate(point(px(x), px(0.)));
        assert_eq!(
            m.pose_at(Duration::from_secs(2)),
            left(0.0),
            "before the hover"
        );
        assert_eq!(
            m.pose_at(since + Duration::from_secs_f32(p.hold / 2.0)),
            left(0.0)
        );
        // Half way through the travel it has moved, and by its end it is back at the start
        // of the next loop (the second copy in the first's place).
        let mid = since + Duration::from_secs_f32(p.hold + p.travel / 2.0);
        assert_ne!(m.pose_at(mid), left(0.0));
        let next = since + Duration::from_secs_f32(p.period + p.hold / 2.0);
        assert_eq!(m.pose_at(next), left(0.0));
    }
}
