//! The keymap in the shell: every chord through the shell's dispatcher, as React's
//! `useKeybindings` runs its table. Lane cycling keeps the view, Ctrl+N shows Focus, the
//! project chords switch in registry order, Ctrl+Shift+D opens the selected lane's diff,
//! nothing acts mid-switch, chords over a pane fire once and send the terminal nothing,
//! and global chords leave the open help with the keyboard.

use super::*;
use crate::focus::View;

impl Rig {
    pub(super) fn view(&self, cx: &mut TestAppContext) -> View {
        cx.read(|cx| self.shell.read(cx).view(cx))
    }

    fn opened_diff(&self, cx: &mut TestAppContext) -> Option<(String, String)> {
        cx.read(|cx| {
            self.shell.read(cx).diff().map(|d| {
                let v = d.read(cx);
                (v.key().to_string(), v.worktree().to_string())
            })
        })
    }

    fn switches(&self) -> Vec<String> {
        self.actions()
            .into_iter()
            .filter_map(|a| match a {
                Action::SetActiveProject { key } => Some(key),
                _ => None,
            })
            .collect()
    }

    fn focused_pane_lane(&self, cx: &mut TestAppContext) -> Option<String> {
        self.pane_has_focus(cx)
            .then(|| self.visible_lane(cx))
            .flatten()
    }

    fn set_view(&self, cx: &mut TestAppContext, view: View) {
        let shell = self.shell.clone();
        self.act(cx, |w, cx| {
            shell.update(cx, |s, cx| s.set_view(view, w, cx))
        });
    }
}

/// Ctrl+Down/Up cycle the active project's available lanes, wrapping, and only select:
/// in the board the view stays the board.
#[gpui::test]
fn lane_chords_cycle_and_keep_the_view(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    r.press(cx, &chord("down"));
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/alpha"));
    r.press(cx, &chord("up"));
    r.press(cx, &chord("up"));
    r.settle(cx);
    assert_eq!(
        r.visible_lane(cx).as_deref(),
        Some("my-game/charlie"),
        "wraps"
    );
    r.set_view(cx, View::Board);
    r.press(cx, &chord("down"));
    r.settle(cx);
    assert_eq!(r.view(cx), View::Board, "a cycle doesn't show Focus");
    assert_eq!(
        cx.read(|cx| r.shell.read(cx).target().worktree.clone())
            .as_deref(),
        Some("main")
    );
}

/// Ctrl+2 selects the second lane and shows Focus, from the board too.
#[gpui::test]
fn ctrl_two_selects_the_second_lane_and_shows_focus(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.set_view(cx, View::Board);
    r.press(cx, &chord("2"));
    r.settle(cx);
    assert_eq!(r.view(cx), View::Focus);
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/alpha"));
}

/// With the rail focused, Ctrl+N still goes through the shell (the hosted rail passes its
/// own lane chord on), so it shows Focus from the board.
#[gpui::test]
fn ctrl_n_from_the_rail_goes_through_the_shell(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.set_view(cx, View::Board);
    r.focus_rail(cx);
    r.press(cx, &chord("3"));
    r.settle(cx);
    assert_eq!(r.view(cx), View::Focus);
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/bravo"));
}

/// Ctrl+Right/Left switch to the next/previous project in registry order, wrapping.
#[gpui::test]
fn project_chords_switch_in_registry_order(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.press(cx, &chord("right"));
    r.settle(cx);
    assert_eq!(r.switches(), ["shared-tools"]);
    r.mock.clear_log();
    r.press(cx, &chord("left"));
    r.press(cx, &chord("left"));
    r.settle(cx);
    assert_eq!(r.switches(), ["my-game", "other-proj"]);
}

/// Ctrl+Shift+D opens the selected lane's diff; again does nothing; not in the board.
#[gpui::test]
fn ctrl_shift_d_opens_the_selected_worktrees_diff(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.set_view(cx, View::Board);
    r.press(cx, &chord("shift-d"));
    assert_eq!(r.opened_diff(cx), None, "not from the board");
    r.set_view(cx, View::Focus);
    r.press(cx, &chord("shift-d"));
    r.settle(cx);
    assert_eq!(
        r.opened_diff(cx),
        Some(("my-game".to_string(), "main".to_string()))
    );
    let before = cx.read(|cx| r.shell.read(cx).diff().cloned()).unwrap();
    r.press(cx, &chord("shift-d"));
    let after = cx.read(|cx| r.shell.read(cx).diff().cloned()).unwrap();
    assert_eq!(before.entity_id(), after.entity_id(), "not reopened");
}

/// While a switch hasn't settled, the lane and diff chords do nothing.
#[gpui::test]
fn nothing_acts_mid_switch(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.set_cold_ticks(2);
    r.press(cx, &chord("right"));
    assert!(!r.mock.active_ready());
    r.mock.clear_log();
    r.press(cx, &chord("shift-d"));
    r.press(cx, &chord("down"));
    r.press(cx, &chord("1"));
    r.press(cx, &chord("right"));
    assert_eq!(r.opened_diff(cx), None);
    assert!(r.actions().is_empty(), "{:?}", r.actions());
}

/// A lane chord with no such lane, over a pane, does nothing and sends the terminal
/// nothing (the chord is still the app's).
#[gpui::test]
fn ctrl_five_with_four_lanes_sends_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let from = r.n_calls(MAIN);
    r.press(cx, &chord("5"));
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    assert_eq!(r.calls_since(MAIN, from), vec![]);
}

/// Chords over a focused pane fire once and never reach the terminal as input.
#[gpui::test]
fn chords_over_a_pane_fire_once_and_send_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let size = cx.read(|cx| r.shell.read(cx).font_size());
    let from = r.n_calls(MAIN);
    r.press(cx, &chord("="));
    assert_eq!(cx.read(|cx| r.shell.read(cx).font_size()), size + 1.0);
    r.press(cx, &chord("shift-p"));
    assert!(cx.read(|cx| r.shell.read(cx).perf_overlay().is_some()));
    r.press(cx, &chord("shift-p"));
    r.press(cx, &chord("-"));
    assert_eq!(cx.read(|cx| r.shell.read(cx).font_size()), size);
    assert!(
        r.calls_since(MAIN, from)
            .iter()
            .all(|c| !matches!(c, MockCall::Input(_) | MockCall::Bytes(_))),
        "{:?}",
        r.calls_since(MAIN, from)
    );
}

/// With the help open, chords that show another pane or the diff leave the help with the
/// keyboard; closing it lands on what they showed.
#[gpui::test]
fn global_chords_leave_the_open_help_its_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.open_help(cx);
    r.press(cx, &chord("down"));
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/alpha"));
    assert!(r.help_focused(cx), "Ctrl+Down left the help focused");
    r.press(cx, &chord("2"));
    r.settle(cx);
    assert!(r.help_focused(cx), "Ctrl+2 left the help focused");
    r.press(cx, "escape");
    assert!(!r.help_open(cx));
    assert_eq!(r.focused_pane_lane(cx).as_deref(), Some("my-game/alpha"));

    r.open_help(cx);
    r.press(cx, &chord("shift-d"));
    r.settle(cx);
    assert!(r.opened_diff(cx).is_some());
    assert!(r.help_focused(cx), "the diff left the help focused");
    r.press(cx, "escape");
    let diff = cx.read(|cx| r.shell.read(cx).diff().cloned()).unwrap();
    r.win(cx, |w, cx| {
        assert!(gpui_kit::Focusable::focus_handle(diff.read(cx), cx).is_focused(w))
    });
}

/// The diff a lane action opens is the same one Ctrl+Shift+D reports open.
#[gpui::test]
fn a_rail_opened_diff_is_not_reopened_by_the_chord(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::lane_diff("my-game", "main"));
    let Some(before) = cx.read(|cx| r.shell.read(cx).diff().cloned()) else {
        panic!("the lane action opened no diff")
    };
    r.press(cx, &chord("shift-d"));
    let after = cx.read(|cx| r.shell.read(cx).diff().cloned()).unwrap();
    assert_eq!(before.entity_id(), after.entity_id());
}
