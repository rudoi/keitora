//! The diff view as the shell hosts it: the rail's diff button opens it over the rail and
//! the stage, it takes the keyboard and every pointer event over its area, Escape closes
//! it and gives the keyboard back, and a switch to another project closes it.

use super::*;
use crate::board::lane_state::PendingAction;

impl Rig {
    fn diff_open(&self, cx: &mut TestAppContext) -> Option<(String, String)> {
        cx.read(|cx| {
            self.shell.read(cx).diff().map(|d| {
                let v = d.read(cx);
                (v.key().to_string(), v.files().len().to_string())
            })
        })
    }

    fn lane_action(&self, cx: &mut TestAppContext, key: &str, wt: &str, action: PendingAction) {
        let model = self.model.clone();
        let (key, wt) = (key.to_string(), wt.to_string());
        self.act(cx, move |_, cx| {
            model.update(cx, |m, cx| m.lane_action(&key, Some(&wt), action, cx))
        });
    }
}

#[gpui::test]
fn the_lane_diff_button_opens_the_overlay_and_escape_closes_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let before = r.visible_lane(cx);
    r.click(cx, ids::lane_diff("my-game", "alpha"));
    let open = r.diff_open(cx).expect("the diff view opened");
    assert_eq!(open.0, "my-game");
    assert!(r.exists(cx, ids::DIFF_OVERLAY));
    assert_eq!(r.mock.diff_watchers("my-game", "alpha"), 1);
    // The lane selection didn't move.
    assert_eq!(r.visible_lane(cx), before);
    r.press(cx, "escape");
    assert!(r.diff_open(cx).is_none());
    assert!(!r.exists(cx, ids::DIFF_OVERLAY));
    assert_eq!(r.mock.diff_watchers("my-game", "alpha"), 0);
    // The shown pane has the keyboard again.
    let pane = r.visible(cx).expect("a shown pane");
    let focused = r.win(cx, |w, cx| pane.read(cx).focus_handle().is_focused(w));
    assert!(focused);
}

#[gpui::test]
fn typing_and_clicks_never_reach_what_the_overlay_covers(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let lane = r.visible_lane(cx).expect("a lane");
    let line = r.input_line(&lane);
    let selected = cx.read(|cx| r.model.read(cx).store().focus_target().worktree);
    r.click(cx, ids::lane_diff("my-game", "alpha"));
    r.type_text(cx, "zz");
    assert_eq!(r.input_line(&lane), line, "the pane got no keys");
    // A click on a lane under the overlay doesn't select it.
    r.click(cx, ids::lane("my-game", "charlie"));
    assert_eq!(
        cx.read(|cx| r.model.read(cx).store().focus_target().worktree),
        selected
    );
    assert!(r.diff_open(cx).is_some());
}

#[gpui::test]
fn a_new_target_replaces_the_view(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.lane_action(cx, "my-game", "alpha", PendingAction::Diff);
    r.lane_action(cx, "my-game", "bravo", PendingAction::Diff);
    assert_eq!(r.mock.diff_watchers("my-game", "alpha"), 0);
    assert_eq!(r.mock.diff_watchers("my-game", "bravo"), 1);
}

#[gpui::test]
fn a_switch_away_closes_it_and_a_switch_to_open_keeps_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.lane_action(cx, "my-game", "alpha", PendingAction::Diff);
    assert!(r.diff_open(cx).is_some());
    // Opening another project's diff switches to it first, then opens; the switch that
    // carried it doesn't close the new view.
    r.lane_action(cx, "shared-tools", "alpha", PendingAction::Diff);
    for _ in 0..6 {
        r.settle(cx);
    }
    let open = r.diff_open(cx).expect("open after the switch");
    assert_eq!(open.0, "shared-tools");
    assert_eq!(r.mock.diff_watchers("my-game", "alpha"), 0);
    // A plain switch away closes it.
    let model = r.model.clone();
    r.act(cx, move |_, cx| {
        model.update(cx, |m, cx| m.select_lane("my-game", "main", cx))
    });
    for _ in 0..6 {
        r.settle(cx);
    }
    assert!(r.diff_open(cx).is_none());
    assert_eq!(r.mock.diff_watchers("shared-tools", "alpha"), 0);
}

#[gpui::test]
fn a_lane_shown_under_the_overlay_doesnt_take_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.lane_action(cx, "my-game", "alpha", PendingAction::Diff);
    let model = r.model.clone();
    r.act(cx, move |_, cx| {
        model.update(cx, |m, cx| m.select_lane("my-game", "charlie", cx))
    });
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/charlie"));
    // Escape still reaches the diff view, which closes.
    r.press(cx, "escape");
    assert!(r.diff_open(cx).is_none());
}

/// The perf overlay paints over the diff view (React z-50 over z-40): opened from the
/// chord with the diff view up, its close button takes the click, and the diff view stays.
#[gpui::test]
fn the_perf_overlay_sits_over_the_diff_view(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::lane_diff("my-game", "alpha"));
    assert!(r.diff_open(cx).is_some());
    r.press(cx, &chord("shift-p"));
    assert!(cx.read(|cx| r.shell.read(cx).perf_overlay().is_some()));
    r.click(cx, ids::PERF_CLOSE);
    assert!(
        cx.read(|cx| r.shell.read(cx).perf_overlay().is_none()),
        "the click reached the perf overlay, not the diff view under it"
    );
    assert!(r.diff_open(cx).is_some());
}
