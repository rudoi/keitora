//! The rail's group caches inside the focus shell, in both views: a pulse frame
//! re-renders only the pulsing groups, a live tick only the groups it changed or moved,
//! and terminal output none. Frames are drawn with `window.draw` (only dirty views
//! render), never `render_frame`, which refreshes the whole window.

use std::collections::HashMap;
use std::time::Duration;

use gpui::TestAppContext;
use keitora_surfaces::ACTIVITY_POLL;

use super::tests::{open_sized, Rig};
use crate::focus::View;
use crate::state_file::StateFile;
use crate::store::GroupProps;

const ALL: [&str; 4] = ["my-game", "shared-tools", "proj", "other-proj"];

impl Rig {
    fn group_renders(&self, cx: &mut TestAppContext) -> HashMap<String, u64> {
        cx.read(|cx| {
            let rail = self.rail.read(cx);
            rail.model()
                .read(cx)
                .store()
                .props()
                .iter()
                .map(|p| {
                    let n = rail.group(&p.group.key).unwrap().read(cx).renders();
                    (p.group.key.clone(), n)
                })
                .collect()
        })
    }

    /// Each group's props and card top, as last laid out.
    fn group_state(&self, cx: &mut TestAppContext) -> HashMap<String, (GroupProps, f32)> {
        cx.read(|cx| {
            let rail = self.rail.read(cx);
            rail.model()
                .read(cx)
                .store()
                .props()
                .iter()
                .zip(&rail.model().read(cx).store().layout().cards)
                .map(|(p, c)| {
                    let props = rail.group(&p.group.key).unwrap().read(cx).props().clone();
                    (p.group.key.clone(), (props, c.top))
                })
                .collect()
        })
    }

    /// Open exactly `keys` (the active project's group starts open), then settle: the
    /// board rows' one-shot drivers run on the virtual clock, and the first plain frame
    /// may follow a refreshing one.
    fn open_groups(&self, cx: &mut TestAppContext, keys: &[&str]) {
        let open: Vec<String> = cx.read(|cx| {
            let s = self.model.read(cx).store();
            s.props()
                .iter()
                .filter(|p| p.expanded)
                .map(|p| p.group.key.clone())
                .collect()
        });
        for key in ALL {
            if open.iter().any(|k| k == key) != keys.contains(&key) {
                cx.update(|cx| self.model.update(cx, |r, cx| r.toggle_group(key, cx)));
            }
        }
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        self.draw(cx);
        self.draw(cx);
    }
}

/// Frames for `ms` of virtual time at the pulse rate, with nothing ticking.
fn run_frames(r: &Rig, cx: &mut TestAppContext, ms: u64) {
    let step = Duration::from_millis((1000.0 / crate::motion::PULSE_FPS).ceil() as u64);
    let mut left = Duration::from_millis(ms);
    while !left.is_zero() {
        let d = step.min(left);
        cx.executor().advance_clock(d);
        cx.run_until_parked();
        r.draw(cx);
        left -= d;
    }
}

fn pulses_render_no_group(cx: &mut TestAppContext, view: View) {
    let r = open_sized(cx, view, StateFile::memory(), 1400.);
    r.open_groups(cx, &["my-game", "other-proj"]);
    let pulsing = cx.read(|cx| crate::motion::pulses(r.model.read(cx).store().props()));
    assert!(pulsing.groups > 0, "{pulsing:?}");
    let start = r.group_renders(cx);
    // The pulses run in the scene: no group renders for them.
    run_frames(&r, cx, 2_000);
    assert_eq!(r.group_renders(cx), start, "{view:?}");
}

#[gpui::test]
fn pulses_in_the_focus_view_render_no_group(cx: &mut TestAppContext) {
    pulses_render_no_group(cx, View::Focus);
}

#[gpui::test]
fn pulses_in_the_board_view_render_no_group(cx: &mut TestAppContext) {
    pulses_render_no_group(cx, View::Board);
}

/// Live ticks with every group open and motion reduced (so only the ticks move
/// anything): a group whose props did not change and whose card did not move renders
/// 0 times; one that changed renders.
fn ticks_render_only_changed_groups(cx: &mut TestAppContext, view: View) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let r = open_sized(cx, view, StateFile::memory(), 1400.);
    r.open_groups(cx, &ALL);
    let (mut changed, mut untouched) = (0, 0);
    for i in 0..8 {
        let (state, renders) = (r.group_state(cx), r.group_renders(cx));
        r.mock.tick();
        cx.run_until_parked();
        cx.executor().advance_clock(ACTIVITY_POLL);
        cx.run_until_parked();
        r.draw(cx);
        let (now, after) = (r.group_state(cx), r.group_renders(cx));
        for (key, (props, top)) in &now {
            let d = after[key] - renders[key];
            let (was, was_top) = &state[key];
            if was != props {
                assert!(
                    d >= 1,
                    "{view:?} tick {i}: {key} changed but did not render"
                );
                changed += 1;
            } else if was_top == top {
                assert_eq!(d, 0, "{view:?} tick {i}: {key} untouched but rendered {d}");
                untouched += 1;
            }
        }
    }
    assert!(changed > 0, "{view:?}: the ticks changed something");
    assert!(untouched > 0, "{view:?}: some group was left alone");
}

#[gpui::test]
fn live_ticks_in_the_focus_view_re_render_only_changed_groups(cx: &mut TestAppContext) {
    ticks_render_only_changed_groups(cx, View::Focus);
}

#[gpui::test]
fn live_ticks_in_the_board_view_re_render_only_changed_groups(cx: &mut TestAppContext) {
    ticks_render_only_changed_groups(cx, View::Board);
}

#[gpui::test]
fn terminal_output_re_renders_no_group(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let r = open_sized(cx, View::Focus, StateFile::memory(), 1400.);
    r.open_groups(cx, &ALL);
    let pane = cx
        .read(|cx| r.shell.read(cx).visible_pane().cloned())
        .unwrap();
    let mock = cx.read(|cx| r.shell.read(cx).mock().cloned()).unwrap();
    let (groups, panes) = (r.group_renders(cx), cx.read(|cx| pane.read(cx).renders()));
    for n in 0..5 {
        mock.push_output("my-game/main", &[&format!("line {n}")]);
        cx.run_until_parked();
        // The pane paints on the platform's frame callback.
        r.win(cx, |w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }
    assert!(
        cx.read(|cx| pane.read(cx).renders()) > panes,
        "the pane drew"
    );
    assert_eq!(r.group_renders(cx), groups);
}
