//! Motion: the rail's two pulses and the reduced-motion switch.
//!
//! - **Block pulse** (`blockPulse`, 1.6 s): a lane's status block while it needs input
//!   (`block_animates`), except on the selected lane; the header's needs-input ring uses
//!   the same keyframes.
//! - **Work-dot pulse** (`laneWorkDotPulse`, 1.8 s): the header's and a lane's live work
//!   dot.
//!
//! The pulses run in the scene, not by re-rendering: each pulsing element is a stack of
//! SVG sprites (`assets::pulse`), each moving with a `TimedTransformation` of its alpha
//! (`timed`). GPUI moves them on its shared animation clock, so every pulse stays in
//! phase and no view renders for them; the window presents at most `PULSE_FPS` times a
//! second while they run. `alternate` plus GPUI's quadratic ease-in-out is the CSS
//! keyframes' per-half ease to within about 1% opacity (`pulse_level`). Under reduced
//! motion the elements draw their static look (the attention glow ring stays, as in the
//! CSS).
//!
//! GPUI keeps `App::reduce_motion` but no platform reads it on Windows, so the app sets
//! it from `--reduced-motion`, `KEITORA_REDUCED_MOTION` or the system's "Show animations
//! in Windows" setting (`SPI_GETCLIENTAREAANIMATION`, what Chromium maps
//! `prefers-reduced-motion` to), in that order.

use std::time::Duration;

use crate::board::lane_state::{block_animates, DotState};
#[cfg(any(test, feature = "perf"))]
use crate::rail::group_view::header_view;
use crate::rail::groups::LaneModel;
use gpui_kit::{App, Easing, Global, TimedTransformation, Transformation};

#[cfg(any(test, feature = "perf"))]
use crate::store::GroupProps;

/// The cap on the frames a second the pulses present.
pub const PULSE_FPS: f32 = 15.0;
/// `blockPulse`'s period.
pub const BLOCK_PULSE: Duration = Duration::from_millis(1_600);
/// `laneWorkDotPulse`'s period.
pub const WORK_DOT_PULSE: Duration = Duration::from_millis(1_800);

/// Whether motion is reduced: the flag wins, then an explicit environment value, then the
/// system setting (`None`: unknown, so motion stays on).
pub fn reduced_motion(flag: bool, env: Option<&str>, system: Option<bool>) -> bool {
    if flag {
        return true;
    }
    match env.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => system.unwrap_or(false),
    }
}

/// The system's reduced-motion setting: Windows' "Show animations in Windows" turned off.
#[cfg(windows)]
pub fn system_reduced_motion() -> Option<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    let mut on: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the pointer it is given.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut on as *mut i32).cast(),
            0,
        )
    };
    (ok != 0).then_some(on == 0)
}

/// The system's reduced-motion setting: macOS's Accessibility > Display > Reduce motion.
#[cfg(target_os = "macos")]
pub fn system_reduced_motion() -> Option<bool> {
    use objc2_app_kit::NSWorkspace;
    Some(NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion())
}

/// Linux: unknown (desktops expose it differently), so motion stays on unless asked.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn system_reduced_motion() -> Option<bool> {
    None
}

/// CSS `ease-in-out`, `cubic-bezier(0.42, 0, 0.58, 1)`, at progress `x` in 0..=1.
pub fn ease_in_out(x: f32) -> f32 {
    let (x1, y1, x2, y2) = (0.42f64, 0.0f64, 0.58f64, 1.0f64);
    let x = f64::from(x.clamp(0.0, 1.0));
    let bez = |a: f64, b: f64, s: f64| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // x(s) is monotonic on 0..=1 for these control points: bisect for s.
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..32 {
        let mid = (lo + hi) / 2.0;
        if bez(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bez(y1, y2, (lo + hi) / 2.0) as f32
}

/// How far into a pulse's peak the animation is at phase `t` (0..=1 of the period): 0 at
/// the ends, 1 at the middle, eased per half as CSS eases between keyframes `0%`, `50%`
/// and `100%`.
pub fn pulse_level(t: f32) -> f32 {
    let t = t.rem_euclid(1.0);
    let half = if t < 0.5 { t * 2.0 } else { 2.0 - t * 2.0 };
    ease_in_out(half)
}

/// Linear interpolation from `a` (level 0) to `b` (level 1).
pub fn lerp(a: f32, b: f32, level: f32) -> f32 {
    a + (b - a) * level
}

/// One sprite's pulse: its alpha runs from `from_alpha` at rest to `to_alpha` at the
/// peak (half the period) and back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PulseSpec {
    pub period: Duration,
    pub from_alpha: f32,
    pub to_alpha: f32,
}

impl PulseSpec {
    /// The alpha `level` of the way to the peak (0 at rest, 1 at the peak).
    pub fn alpha_at(self, level: f32) -> f32 {
        lerp(self.from_alpha, self.to_alpha, level)
    }
}

/// A work dot and its glow (`laneWorkDotPulse`: opacity 1 → 0.4).
pub const WORK_DOT: PulseSpec = PulseSpec {
    period: WORK_DOT_PULSE,
    from_alpha: 1.0,
    to_alpha: 0.4,
};

/// A needs-input block's or ring's shape (`blockPulse`: opacity 1 → 0.55).
pub const BLOCK_SHAPE: PulseSpec = PulseSpec {
    period: BLOCK_PULSE,
    from_alpha: 1.0,
    to_alpha: 0.55,
};

/// A needs-input block's or ring's glow (`blockPulse`'s shadow, none → `11px 1px`): a
/// glow fixed at the peak's size that fades in instead of growing.
pub const BLOCK_GLOW: PulseSpec = PulseSpec {
    period: BLOCK_PULSE,
    from_alpha: 0.0,
    to_alpha: 1.0,
};

/// The scene animation of one pulse sprite: there and back each period, eased per
/// half, on GPUI's shared clock, presenting at most `PULSE_FPS` frames a second.
pub fn timed(spec: PulseSpec) -> TimedTransformation {
    TimedTransformation::new(spec.period)
        .from(Transformation::alpha(spec.from_alpha))
        .to(Transformation::alpha(spec.to_alpha))
        .alternate()
        .with_easing(Easing::EaseInOut)
        .with_max_fps(PULSE_FPS)
}

/// How the pulse sprites move: on the scene's clock, or held at one level of the way
/// to their peak (the screenshots' `--pulse-pose`, so they stay deterministic).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PulseClock {
    Scene,
    Held(f32),
}

/// Holds every pulse sprite at one level (0 at rest, 1 at the peak); set only for a
/// screenshot's `--pulse-pose`.
pub struct HeldPulse(pub f32);

impl Global for HeldPulse {}

/// How the pulses move in `cx`, or `None` under reduced motion (the static look).
pub fn pulse_clock(cx: &App) -> Option<PulseClock> {
    if cx.reduce_motion() {
        return None;
    }
    Some(match cx.try_global::<HeldPulse>() {
        Some(held) => PulseClock::Held(held.0),
        None => PulseClock::Scene,
    })
}

/// A pulse sprite's transformation on `clock`.
pub fn sprite_motion(spec: PulseSpec, clock: PulseClock) -> TimedTransformation {
    match clock {
        PulseClock::Scene => timed(spec),
        PulseClock::Held(level) => Transformation::alpha(spec.alpha_at(level)).into(),
    }
}

/// Whether a lane's status block pulses while motion runs: it needs input
/// (`blockAnimates`), it is not the selected lane, and its block shows the attention glow
/// (the offline, terminated, brokered and working blocks have their own fixed look).
pub fn block_pulses(lane: &LaneModel, selected: bool) -> bool {
    !selected
        && !lane.terminated
        && block_animates(lane.attn)
        && !matches!(
            lane.block_state,
            DotState::Offline | DotState::Terminated | DotState::Brokered | DotState::Working
        )
}

#[cfg(any(test, feature = "perf"))]
/// The pulses the rail draws, with motion on (the live perf run's report).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pulses {
    /// Lane status blocks (`blockPulse`).
    pub blocks: usize,
    /// Header needs-input rings (`blockPulse`).
    pub rings: usize,
    /// Header and lane work dots (`laneWorkDotPulse`).
    pub work_dots: usize,
    /// Groups with at least one pulse.
    pub groups: usize,
}

#[cfg(any(test, feature = "perf"))]
impl Pulses {
    pub fn total(&self) -> usize {
        self.blocks + self.rings + self.work_dots
    }
}

#[cfg(any(test, feature = "perf"))]
/// Count the pulses `props` draw (the group view's rules).
pub fn pulses(props: &[GroupProps]) -> Pulses {
    let mut out = Pulses::default();
    for p in props {
        let g = &p.group;
        let view = header_view(&g.summary_stats, p.expanded);
        let before = out.total();
        out.rings += usize::from(view.waiting);
        out.work_dots += usize::from(view.work.is_some());
        if p.expanded {
            for lane in &g.lanes {
                let selected = p.selected.as_deref() == Some(lane.name.as_str());
                out.blocks += usize::from(block_pulses(lane, selected));
                out.work_dots += usize::from(lane.activity.as_ref().is_some_and(|a| a.working));
            }
        }
        out.groups += usize::from(out.total() > before);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn the_flag_wins_then_the_env_then_the_system() {
        assert!(reduced_motion(true, Some("0"), Some(false)));
        assert!(reduced_motion(false, Some("1"), Some(false)));
        assert!(reduced_motion(false, Some(" Yes "), None));
        assert!(!reduced_motion(false, Some("off"), Some(true)));
        assert!(reduced_motion(false, Some("maybe"), Some(true)));
        assert!(reduced_motion(false, None, Some(true)));
        assert!(!reduced_motion(false, None, Some(false)));
        assert!(!reduced_motion(false, None, None));
    }

    #[test]
    fn ease_in_out_matches_the_css_curve() {
        assert!(close(ease_in_out(0.0), 0.0));
        assert!(close(ease_in_out(1.0), 1.0));
        assert!(close(ease_in_out(0.5), 0.5));
        // Symmetric about the middle, slow at the ends.
        for x in [0.1f32, 0.25, 0.4] {
            assert!(close(ease_in_out(x) + ease_in_out(1.0 - x), 1.0), "{x}");
            assert!(ease_in_out(x) < x, "{x}");
        }
        // Reference: cubic-bezier(0.42, 0, 0.58, 1) at x = 0.25 is about 0.129.
        assert!((ease_in_out(0.25) - 0.129).abs() < 0.005);
        // Out-of-range input clamps.
        assert!(close(ease_in_out(-1.0), 0.0));
        assert!(close(ease_in_out(2.0), 1.0));
    }

    #[test]
    fn a_pulse_peaks_at_half_period_and_rests_at_the_ends() {
        assert!(close(pulse_level(0.0), 0.0));
        assert!(close(pulse_level(0.5), 1.0));
        assert!(close(pulse_level(1.0), 0.0));
        assert!(close(pulse_level(0.25), pulse_level(0.75)));
        assert!(close(pulse_level(0.25), 0.5));
        assert!(close(pulse_level(1.25), pulse_level(0.25)));
        assert!(pulse_level(0.1) < pulse_level(0.2));
    }

    #[test]
    fn lerp_runs_between_its_ends() {
        assert_eq!(lerp(1.0, 0.55, 0.0), 1.0);
        assert!(close(lerp(1.0, 0.55, 1.0), 0.55));
        assert!(close(lerp(0.0, 11.0, 0.5), 5.5));
    }

    /// GPUI's pose of a timed transformation's alpha `t` (0..1) into its period, as
    /// `TimedTransformation::at` computes it with `alternate` and `Easing::EaseInOut`
    /// (quadratic per half, `animation.rs`).
    fn gpui_alpha(spec: PulseSpec, t: f32) -> f32 {
        let d = t.rem_euclid(1.0);
        let d = 1.0 - (2.0 * d - 1.0).abs();
        let eased = if d < 0.5 {
            2.0 * d * d
        } else {
            let x = -2.0 * d + 2.0;
            1.0 - x * x / 2.0
        };
        spec.from_alpha + (spec.to_alpha - spec.from_alpha) * eased
    }

    #[test]
    fn each_pulse_kind_has_its_period_and_range() {
        assert_eq!(WORK_DOT.period, Duration::from_millis(1_800));
        assert_eq!((WORK_DOT.from_alpha, WORK_DOT.to_alpha), (1.0, 0.4));
        assert_eq!(BLOCK_SHAPE.period, Duration::from_millis(1_600));
        assert_eq!((BLOCK_SHAPE.from_alpha, BLOCK_SHAPE.to_alpha), (1.0, 0.55));
        assert_eq!(BLOCK_GLOW.period, BLOCK_SHAPE.period);
        assert_eq!((BLOCK_GLOW.from_alpha, BLOCK_GLOW.to_alpha), (0.0, 1.0));
    }

    #[test]
    fn a_sprite_alternates_eased_and_capped_on_the_scene_clock() {
        for spec in [WORK_DOT, BLOCK_SHAPE, BLOCK_GLOW] {
            assert_eq!(
                timed(spec),
                TimedTransformation::new(spec.period)
                    .from(Transformation::alpha(spec.from_alpha))
                    .to(Transformation::alpha(spec.to_alpha))
                    .alternate()
                    .with_easing(Easing::EaseInOut)
                    .with_max_fps(PULSE_FPS)
            );
            assert_eq!(sprite_motion(spec, PulseClock::Scene), timed(spec));
        }
    }

    #[test]
    fn gpuis_pose_tracks_the_css_pulse() {
        for spec in [WORK_DOT, BLOCK_SHAPE, BLOCK_GLOW] {
            // The ends and the peak are exact (to rounding).
            assert_eq!(gpui_alpha(spec, 0.0), spec.from_alpha);
            assert!(close(gpui_alpha(spec, 0.5), spec.to_alpha));
            assert!(close(gpui_alpha(spec, 1.0), spec.from_alpha));
            // In between, the quadratic ease is within about 1% of the CSS curve.
            for t in [0.0f32, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875] {
                let css = spec.alpha_at(pulse_level(t));
                let gpui = gpui_alpha(spec, t);
                assert!(
                    (css - gpui).abs() < 0.015,
                    "{spec:?} at {t}: {css} vs {gpui}"
                );
            }
        }
    }

    #[test]
    fn a_held_pulse_stays_put_at_its_pose() {
        let rest = sprite_motion(BLOCK_GLOW, PulseClock::Held(0.0));
        let peak = sprite_motion(BLOCK_SHAPE, PulseClock::Held(1.0));
        assert_eq!(
            rest,
            <TimedTransformation as From<Transformation>>::from(Transformation::alpha(0.0))
        );
        assert_eq!(
            peak,
            <TimedTransformation as From<Transformation>>::from(Transformation::alpha(0.55))
        );
    }

    #[gpui::test]
    fn the_clock_follows_reduced_motion_and_a_held_pose(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            assert_eq!(pulse_clock(cx), Some(PulseClock::Scene));
            cx.set_global(HeldPulse(1.0));
            assert_eq!(pulse_clock(cx), Some(PulseClock::Held(1.0)));
            cx.set_reduce_motion(true);
            assert_eq!(pulse_clock(cx), None);
        });
    }

    fn lane(attn: Option<keitora_surfaces::AttentionKind>, state: DotState) -> LaneModel {
        LaneModel {
            name: "alpha".into(),
            path: "D:/repos/proj-wt/alpha".into(),
            cli: keitora_surfaces::CliKind::Claude,
            status: keitora_surfaces::WorktreeStatus::Available,
            terminated: false,
            session_state: None,
            attn,
            task: None,
            activity: None,
            last_heartbeat: None,
            building: false,
            working: false,
            block_state: state,
            stale: false,
            drive: None,
        }
    }

    #[test]
    fn only_an_unselected_lane_that_needs_input_pulses() {
        use keitora_surfaces::AttentionKind::{Finished, Waiting};
        assert!(block_pulses(&lane(Some(Waiting), DotState::Waiting), false));
        assert!(!block_pulses(&lane(Some(Waiting), DotState::Waiting), true));
        assert!(!block_pulses(&lane(Some(Finished), DotState::Idle), false));
        assert!(!block_pulses(&lane(None, DotState::Busy), false));
        assert!(!block_pulses(
            &lane(Some(Waiting), DotState::Brokered),
            false
        ));
        let mut t = lane(Some(Waiting), DotState::Waiting);
        t.terminated = true;
        assert!(!block_pulses(&t, false));
    }
}
