//! One worktree row (`board/WorktreeRow.tsx`): a 128 px band with the name column
//! (`WORKTREE` eyebrow, the name, flashing while a card flies in) and the row's compact
//! cards wrapping beside it, or a "no task" chip. An empty offline row is dimmed.
//!
//! Each row is its own entity, drawn by the board as a cached view, so a task change
//! re-renders only the rows whose props changed. The ready pulse (600 ms, once, when a
//! card becomes ready) and the fly-in fade (0.22 s) run on one animation driver per row,
//! as the rail's groups do, and read their progress from the executor's clock; under
//! reduced motion neither runs and the cards draw at rest.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, Animation, AnimationExt, Context, FontWeight, IntoElement, Render, Role, ScrollHandle,
    SharedString, TestSupportExt, Window,
};

use super::card::{
    decision_chip, decision_look, task_card, CardHooks, CardLook, HoverHook, WindowMeasure,
    COMPACT_MIN,
};
use super::store::RowProps;
use super::test_text;
use crate::ids;
use crate::motion::{self, lerp, pulse_level};
use crate::theme::RailTheme;

/// A worktree row's height.
pub const ROW_HEIGHT: f32 = 128.0;
/// The name column's width.
pub const NAME_WIDTH: f32 = 118.0;
/// The ready pulse: opacity 1 → 0.35 → 1, once.
pub const READY_PULSE: Duration = Duration::from_millis(600);
/// The fly-in fade: opacity 0 → 1.
pub const FLY_FADE: Duration = Duration::from_millis(220);

/// A card's opacity `elapsed` into its ready pulse; `None` once the pulse is over.
pub fn ready_pulse_opacity(elapsed: Duration) -> Option<f32> {
    (elapsed < READY_PULSE).then(|| {
        let t = elapsed.as_secs_f32() / READY_PULSE.as_secs_f32();
        lerp(1.0, 0.35, pulse_level(t))
    })
}

/// A row's animation driver while a card pulses or fades in: loops on the shared clock
/// and re-renders the row at most `PULSE_FPS` times a second. Its own value is unused;
/// the cards read their progress from the executor's clock (`RowMotion`). Moving these
/// one-shot pulses and fades into the scene, as the rail's pulses are, so the row stops
/// re-rendering for them is follow-up work.
fn driver() -> Animation {
    Animation::new(motion::BLOCK_PULSE)
        .repeat_synced()
        .with_max_fps(motion::PULSE_FPS)
}

/// The driver of a row with nothing animating: done after its first frame, so it never
/// re-renders anything, and the cards keep the same element ids either way.
fn idle() -> Animation {
    Animation::new(Duration::from_millis(1))
}

/// A card's opacity `elapsed` into its fly-in fade; `None` once it is fully shown.
pub fn fade_opacity(elapsed: Duration) -> Option<f32> {
    (elapsed < FLY_FADE).then(|| elapsed.as_secs_f32() / FLY_FADE.as_secs_f32())
}

/// When each card's animations started, kept across props updates.
#[derive(Default, Debug)]
pub struct RowMotion {
    /// Cards that are ready, and since when.
    ready_since: HashMap<i64, Instant>,
    /// The flying-in card, and since when.
    fly_since: Option<(i64, Instant)>,
}

impl RowMotion {
    /// Note the cards that just became ready or just flew in, at `now`.
    pub fn track(&mut self, props: &RowProps, now: Instant) {
        self.ready_since
            .retain(|id, _| props.cards.iter().any(|c| c.id == *id && c.state.ready));
        for c in props.cards.iter().filter(|c| c.state.ready) {
            self.ready_since.entry(c.id).or_insert(now);
        }
        let fly = props
            .cards
            .iter()
            .find(|c| c.fly_in.is_some())
            .map(|c| c.id);
        self.fly_since = match (fly, self.fly_since) {
            (Some(id), Some((was, since))) if was == id => Some((id, since)),
            (Some(id), _) => Some((id, now)),
            (None, _) => None,
        };
    }

    /// A card's animated opacity at `now` (1 at rest), and whether anything still runs.
    pub fn opacity(&self, id: i64, now: Instant) -> (f32, bool) {
        let since = |at: Instant| now.saturating_duration_since(at);
        let pulse = self
            .ready_since
            .get(&id)
            .and_then(|at| ready_pulse_opacity(since(*at)));
        let fade = self
            .fly_since
            .filter(|(f, _)| *f == id)
            .and_then(|(_, at)| fade_opacity(since(at)));
        let running = pulse.is_some() || fade.is_some();
        (pulse.unwrap_or(1.0) * fade.unwrap_or(1.0), running)
    }
}

pub struct RowView {
    props: RowProps,
    hooks: Rc<CardHooks>,
    /// The card under the pointer, and the hook its cards report it through.
    hovered: Option<i64>,
    hover: HoverHook,
    ids: RowIds,
    motion: RowMotion,
    /// The cards box's scroll, for revealing a card the keyboard selected (and where
    /// each card sits, for moving between rows).
    scroll: ScrollHandle,
    #[cfg(any(test, feature = "perf"))]
    renders: u64,
}

/// The row's element ids, made once.
struct RowIds {
    row: SharedString,
    pulse: SharedString,
    cards: SharedString,
    chip: SharedString,
}

impl RowView {
    /// Scroll card `id` into view in the row's box (the keyboard selected it), and draw.
    pub fn reveal(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(ix) = self.props.cards.iter().position(|c| c.id == id) {
            self.scroll.scroll_to_item(ix);
            cx.notify();
        }
    }

    /// Each card's horizontal centre as last laid out (none before the first layout), for
    /// moving between rows to the nearest card.
    pub fn card_centres(&self) -> Vec<Option<f32>> {
        (0..self.props.cards.len())
            .map(|ix| {
                self.scroll
                    .bounds_for_item(ix)
                    .map(|b| f32::from(b.center().x))
            })
            .collect()
    }

    pub fn new(props: RowProps, hooks: Rc<CardHooks>, cx: &mut Context<Self>) -> Self {
        let mut motion = RowMotion::default();
        motion.track(&props, cx.background_executor().now());
        let me = cx.weak_entity();
        let hover: HoverHook = Rc::new(move |id, on, cx| {
            let _ = me.update(cx, |r, cx| r.set_hovered(id, on, cx));
        });
        let row = ids::board_row(&props.key);
        RowView {
            scroll: ScrollHandle::new(),
            ids: RowIds {
                cards: format!("{row}-cards").into(),
                row,
                pulse: ids::row_pulse(&props.key),
                chip: ids::decision_chip(&props.key),
            },
            props,
            hooks,
            hovered: None,
            hover,
            motion,
            #[cfg(any(test, feature = "perf"))]
            renders: 0,
        }
    }

    /// New props from the store; re-renders this row only.
    pub fn set_props(&mut self, props: RowProps, cx: &mut Context<Self>) {
        self.motion.track(&props, cx.background_executor().now());
        self.props = props;
        cx.notify();
    }

    /// The pointer entered or left one of the row's cards: its caret and Release show
    /// while it is over it.
    fn set_hovered(&mut self, id: i64, on: bool, cx: &mut Context<Self>) {
        let next = hover_next(self.hovered, id, on);
        if next != self.hovered {
            self.hovered = next;
            cx.notify();
        }
    }

    #[cfg(any(test, feature = "perf"))]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    #[cfg(test)]
    pub fn props(&self) -> &RowProps {
        &self.props
    }
}

/// The hovered card after the pointer entered (`on`) or left card `id`: leaving a card
/// that is no longer the hovered one changes nothing.
pub fn hover_next(hovered: Option<i64>, id: i64, on: bool) -> Option<i64> {
    match (on, hovered) {
        (true, _) => Some(id),
        (false, Some(h)) if h == id => None,
        (false, h) => h,
    }
}

impl Render for RowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(any(test, feature = "perf"))]
        {
            self.renders += 1;
        }
        let b = &RailTheme::of(cx).derived().board;
        let p = &self.props;
        let reduce = cx.reduce_motion();
        let now = cx.background_executor().now();
        let measure = WindowMeasure(window);
        let mut running = false;
        let n = p.cards.len();
        let cards: Vec<_> = p
            .cards
            .iter()
            .enumerate()
            .map(|(ix, c)| {
                let (opacity, live) = if reduce {
                    (1.0, false)
                } else {
                    self.motion.opacity(c.id, now)
                };
                running |= live;
                let look = CardLook {
                    compact: true,
                    fill: true,
                    anim_opacity: opacity,
                    hovered: self.hovered == Some(c.id),
                    width: Some(c.natural_width(true, &measure)),
                    set: (ix + 1, n),
                };
                task_card(c, look, &self.hooks, &self.hover, b, window)
            })
            .collect();
        let label_name = p.label.clone();
        let empty = p.cards.is_empty().then(|| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(COMPACT_MIN))
                .h_full()
                .rounded(px(4.))
                .border_1()
                .border_dashed()
                .border_color(b.empty_border)
                .px(px(10.))
                .text_size(px(10.))
                .text_color(b.tx3)
                .child("no task")
        });
        let name = div()
            .w(px(NAME_WIDTH))
            .flex_none()
            .rounded(px(8.))
            .px(px(4.))
            .py(px(2.))
            .pr(px(12.))
            .when(p.flash, |d| d.bg(b.accent_dim))
            .child(
                div()
                    .text_size(px(8.))
                    .line_height(px(11.))
                    .text_color(b.tx3)
                    .child("WORKTREE"),
            )
            .child(
                div()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(px(15.))
                    .line_height(px(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(b.tx1)
                    .child(p.label.clone()),
            )
            .when_some(p.decision, |d, dec| {
                d.child(
                    div()
                        .flex()
                        .mt(px(4.))
                        .child(decision_chip(self.ids.chip.clone(), dec, b)),
                )
            });
        // While a card is dragged, the divider gives way to the decision's border (all
        // sides, rounded), so the two never fight over the colour.
        let look = p.decision.map(|d| decision_look(d, p.over, b));
        let opacity =
            if p.empty_offline { 0.6 } else { 1.0 } * look.as_ref().map_or(1.0, |l| l.opacity);
        let label = p.label.clone();
        let row = div()
            .id(self.ids.row.clone())
            .flex()
            .flex_none()
            .items_stretch()
            .w_full()
            .h(px(ROW_HEIGHT))
            .px(px(14.))
            .py(px(6.))
            .when_some(look, |d, l| {
                d.rounded(px(8.))
                    .border_1()
                    .border_color(l.border)
                    .when(l.dashed, |d| d.border_dashed())
                    .bg(l.fill)
            })
            .when(p.decision.is_none() && !p.last, |d| {
                d.border_b_1().border_color(b.line)
            })
            .when(opacity < 1.0, |d| d.opacity(opacity))
            .child(name)
            .child(
                div()
                    .id(self.ids.cards.clone())
                    // The row's cards as a list (the board's cards region moves through
                    // them).
                    .role(Role::ListBox)
                    .aria_label(label_name)
                    .aria_orientation(gpui_kit::accesskit::Orientation::Horizontal)
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_wrap()
                    .flex_1()
                    .min_w_0()
                    .max_h_full()
                    .gap(px(8.))
                    .overflow_y_scroll()
                    .children(cards)
                    .children(empty),
            )
            .test_support();
        // Always wrapped, so the cards' element ids don't change as animations start
        // and stop.
        test_text(row, move || label).with_animation(
            self.ids.pulse.clone(),
            if running { driver() } else { idle() },
            |row, _| row,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::card::{CardContent, CardFlags, CardState, CardView};
    use keitora_surfaces::tasks::{Task, TaskStatus, TaskWithDeps};
    use keitora_surfaces::SessionState;

    #[test]
    fn the_driver_loops_synced_and_capped() {
        let a = driver();
        assert!(!a.oneshot && a.synced);
        assert_eq!(a.max_fps, Some(motion::PULSE_FPS));
        assert!(idle().oneshot);
    }

    fn card(id: i64, ready: bool, fly: bool) -> CardView {
        let mut t = Task::new(id, "t", TaskStatus::Open);
        t.assigned_to = Some("alpha".into());
        let t = TaskWithDeps::new(t);
        let state = CardState {
            open: true,
            reserved: true,
            ready,
            queued: !ready,
            emphasized: ready,
            release: true,
            caret: true,
            ..CardState::default()
        };
        CardView {
            content: Rc::new(CardContent::new(&t, state, fly.then_some("alpha"))),
            flags: CardFlags::default(),
        }
    }

    fn props(cards: Vec<CardView>) -> RowProps {
        RowProps {
            key: "alpha".into(),
            label: "alpha".into(),
            state: SessionState::Idle,
            empty_offline: false,
            cards: cards.into(),
            flash: false,
            last: false,
            decision: None,
            over: false,
        }
    }

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn hovering_follows_the_card_entered_last() {
        assert_eq!(hover_next(None, 1, true), Some(1));
        assert_eq!(hover_next(Some(1), 2, true), Some(2));
        // Leaving a card after entering the next one keeps the next.
        assert_eq!(hover_next(Some(2), 1, false), Some(2));
        assert_eq!(hover_next(Some(2), 2, false), None);
    }

    #[test]
    fn the_ready_pulse_dips_once_and_ends() {
        assert_eq!(ready_pulse_opacity(MS(0)), Some(1.0));
        assert!((ready_pulse_opacity(MS(300)).unwrap() - 0.35).abs() < 1e-3);
        assert_eq!(ready_pulse_opacity(MS(600)), None);
    }

    #[test]
    fn the_fade_runs_for_its_duration() {
        assert_eq!(fade_opacity(MS(0)), Some(0.0));
        assert!((fade_opacity(MS(110)).unwrap() - 0.5).abs() < 1e-3);
        assert_eq!(fade_opacity(MS(220)), None);
    }

    #[test]
    fn a_card_pulses_once_when_it_becomes_ready() {
        let t0 = Instant::now();
        let mut m = RowMotion::default();
        m.track(&props(vec![card(1, false, false)]), t0);
        assert_eq!(m.opacity(1, t0), (1.0, false));
        m.track(&props(vec![card(1, true, false)]), t0 + MS(100));
        assert!(m.opacity(1, t0 + MS(400)).1, "pulsing 300 ms in");
        // Another update while still ready keeps the start: no second pulse.
        m.track(&props(vec![card(1, true, false)]), t0 + MS(500));
        assert_eq!(m.opacity(1, t0 + MS(800)), (1.0, false));
        // Leaving ready and coming back pulses again.
        m.track(&props(vec![card(1, false, false)]), t0 + MS(900));
        m.track(&props(vec![card(1, true, false)]), t0 + MS(1000));
        assert!(m.opacity(1, t0 + MS(1100)).1);
    }

    #[test]
    fn a_flying_card_fades_in_from_when_it_arrived() {
        let t0 = Instant::now();
        let mut m = RowMotion::default();
        m.track(&props(vec![card(2, false, true)]), t0);
        let (o, live) = m.opacity(2, t0 + MS(110));
        assert!(live && (o - 0.5).abs() < 1e-3);
        assert_eq!(m.opacity(3, t0 + MS(110)), (1.0, false));
        assert_eq!(m.opacity(2, t0 + MS(300)), (1.0, false));
        m.track(&props(vec![card(2, false, false)]), t0 + MS(400));
        assert_eq!(m.opacity(2, t0 + MS(410)), (1.0, false));
    }
}
