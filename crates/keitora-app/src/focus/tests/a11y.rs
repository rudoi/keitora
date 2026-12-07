//! Accessibility in the shell: cached views drawn uncached while a UIA client reads the tree
//! keep their layout.

use gpui_kit::test::TestQueryExt;
use gpui_kit::{Bounds, ElementId, Pixels};

use super::*;
use crate::a11y::ForceA11y;
use crate::focus::View;

impl Rig {
    /// Every observed element's bounds, by path, after a fresh frame.
    fn layout(&self, cx: &mut TestAppContext) -> Vec<(Vec<ElementId>, Bounds<Pixels>)> {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.elements()
                .into_iter()
                .map(|e| (e.path().to_vec(), e.bounds()))
                .collect()
        })
    }

    /// Draw as if a UIA client were attached (`ForceA11y`), or not; refreshes the window.
    fn force_a11y(&self, cx: &mut TestAppContext, on: bool) {
        cx.update(|cx| {
            if on {
                cx.set_global(ForceA11y);
            } else {
                cx.remove_global::<ForceA11y>();
            }
        });
        self.win(cx, |w, _| w.refresh());
        self.settle(cx);
    }

    fn switch_view(&self, cx: &mut TestAppContext, view: View) {
        let shell = self.shell.clone();
        self.act(cx, |w, cx| {
            shell.update(cx, |s, cx| s.set_view(view, w, cx))
        });
    }
}

/// The layout with every cached view drawn uncached matches the cached one, element by
/// element: the rail's groups and dock, the banners, the stage pane and its overlays.
#[gpui::test]
fn uncached_views_keep_the_focus_layout(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let cached = r.layout(cx);
    assert!(
        cached.len() > 20,
        "the rig observes the shell: {}",
        cached.len()
    );
    r.force_a11y(cx, true);
    let uncached = r.layout(cx);
    assert_eq!(cached, uncached);
}

/// The same for the board: its lanes, rows and inspector.
#[gpui::test]
fn uncached_views_keep_the_board_layout(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.switch_view(cx, View::Board);
    let cached = r.layout(cx);
    assert!(r.exists(cx, ids::BOARD));
    r.force_a11y(cx, true);
    assert_eq!(cached, r.layout(cx));
}

impl Rig {
    /// Every rail group's render count, summed.
    fn group_renders(&self, cx: &mut TestAppContext) -> u64 {
        cx.read(|cx| {
            let rail = self.rail.read(cx);
            rail.model()
                .read(cx)
                .store()
                .props()
                .iter()
                .filter_map(|p| rail.group(&p.group.key))
                .map(|g| g.read(cx).renders())
                .sum()
        })
    }

    /// A frame with the shell dirty (as a pane's output makes it), drawn as the platform
    /// draws it: only the dirty views render; cached ones are reused.
    fn redraw(&self, cx: &mut TestAppContext) {
        let shell = self.shell.clone();
        cx.update(|cx| shell.update(cx, |_, cx| cx.notify()));
        self.frame(cx);
    }
}

/// With no UIA client, a redraw of the shell reuses every rail group (the cache holds);
/// with one, each redraw renders every group again: the cost of keeping their nodes in the
/// tree, paid only while a screen reader is attached.
#[gpui::test]
fn groups_stay_cached_unless_a_uia_client_reads_the_tree(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let groups = cx.read(|cx| r.model.read(cx).store().props().len() as u64);
    let before = r.group_renders(cx);
    for _ in 0..3 {
        r.redraw(cx);
    }
    assert_eq!(r.group_renders(cx), before, "cached: no group renders");
    r.force_a11y(cx, true);
    let before = r.group_renders(cx);
    for _ in 0..3 {
        r.redraw(cx);
    }
    let uncached = r.group_renders(cx) - before;
    assert!(
        uncached >= 3 * groups,
        "uncached: every group renders on every redraw ({uncached} for {groups} groups)"
    );
}

/// With the keyboard in the pane, no lane button is a keyboard stop (no handle is tracked,
/// so typing frames pay nothing for them). A press on one doesn't put the keyboard on the
/// button: the press lands on the rail, as it did before it had stops.
#[gpui::test]
fn lane_buttons_cost_nothing_while_the_pane_has_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(
        r.pane_has_focus(cx),
        "the shown pane starts with the keyboard"
    );
    let lane = r.visible_lane(cx).unwrap();
    let (k, n) = lane.split_once('/').unwrap();
    let folder = |cx: &mut TestAppContext| {
        r.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(ids::lane_folder(k, n)).focused()
        })
    };
    assert_eq!(
        folder(cx),
        None,
        "no handle tracked while the pane has the keyboard"
    );
    r.click(cx, ids::lane_folder(k, n));
    let (root, handle) = cx.read(|cx| {
        let rail = r.rail.read(cx);
        let g = rail.group(k).unwrap().read(cx);
        (
            rail.root_focus().clone(),
            g.lane_focus(n).unwrap()[1].clone(),
        )
    });
    assert!(
        r.win(cx, |w, _| !handle.is_focused(w)),
        "the button didn't take the keyboard"
    );
    assert!(
        r.win(cx, |w, _| root.is_focused(w)),
        "the press landed on the rail"
    );
    assert_eq!(
        folder(cx),
        Some(false),
        "now the rail has it: the buttons are stops"
    );
}

/// The shown pane is a terminal named by its lane, and the view switch's buttons are named,
/// the current view selected.
#[gpui::test]
fn the_pane_and_the_view_switch_are_named(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open(cx, "normal");
    let lane = r.visible_lane(cx).unwrap();
    let (pane, focus, board) = r.win(cx, |w, cx| {
        w.render_frame(cx);
        (
            w.find(ids::pane(&lane)),
            w.find(ids::view_button("focus")),
            w.find(ids::view_button("board")),
        )
    });
    assert_eq!(pane.role(), Some(Role::Terminal));
    let want = crate::a11y::labels::pane(&lane);
    assert_eq!(pane.label(), Some(want.as_str()));
    assert_eq!(
        (focus.role(), focus.label()),
        (Some(Role::Button), Some("Focus"))
    );
    assert_eq!(focus.selected(), Some(true));
    assert_eq!(board.selected(), Some(false));
}

/// Tab from the rail's last stop (the dock's shortcuts button) reaches the shown pane,
/// which then keeps Tab (and Ctrl+C) for the shell: Tab doesn't move the keyboard on.
#[gpui::test]
fn tab_from_the_rail_reaches_the_pane_which_keeps_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let shortcuts = cx.read(|cx| r.rail.read(cx).chrome_focus(cx).1[2].clone());
    r.act(cx, |w, cx| w.focus(&shortcuts, cx));
    assert!(!r.pane_has_focus(cx));
    r.press(cx, "tab");
    assert!(
        r.pane_has_focus(cx),
        "Tab from the rail's last stop reaches the pane"
    );
    let lane = r.visible_lane(cx).unwrap();
    let sent = r.term.inputs(&lane);
    r.press(cx, "tab");
    r.catch_up(cx);
    assert!(r.pane_has_focus(cx), "the pane keeps Tab");
    assert!(r.term.inputs(&lane) > sent, "Tab reached the shell");
}

// ── No per-frame cost ────────────────────────────────────────────────────────

impl Rig {
    fn dock_renders(&self, cx: &mut TestAppContext) -> u64 {
        cx.read(|cx| self.rail.read(cx).dock_renders(cx))
    }

    /// One batch of output into the shown pane, read and drawn.
    fn output_batch(&self, cx: &mut TestAppContext, n: usize) {
        let lane = self.visible_lane(cx).unwrap();
        self.term.push_output(&lane, &[&format!("line {n}")]);
        self.catch_up(cx);
        self.frame(cx);
    }
}

/// Idle frames do no a11y work: with nothing changed, 20 frames render no rail group, no
/// dock and no pane (nothing in a11y requests a frame or re-renders a view), with the
/// keyboard in the pane and with it in the rail (where the lane buttons are stops).
#[gpui::test]
fn idle_frames_render_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    for in_rail in [false, true] {
        if in_rail {
            let root = cx.read(|cx| r.rail.read(cx).root_focus().clone());
            r.act(cx, |w, cx| w.focus(&root, cx));
        }
        r.frame(cx);
        let pane = r.visible(cx).unwrap();
        let before = (
            r.group_renders(cx),
            r.dock_renders(cx),
            cx.read(|cx| pane.read(cx).renders()),
        );
        for _ in 0..20 {
            r.frame(cx);
        }
        let after = (
            r.group_renders(cx),
            r.dock_renders(cx),
            cx.read(|cx| pane.read(cx).renders()),
        );
        assert_eq!(
            after, before,
            "idle frames rendered something (keyboard in rail: {in_rail})"
        );
    }
}

/// Terminal output re-renders the pane and the shell only: 30 batches render no rail group
/// and no dock (the a11y names live in the groups' caches, and no lane button tracks a
/// handle while the pane has the keyboard), and the pane really rendered per batch.
#[gpui::test]
fn output_batches_render_no_rail(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(r.pane_has_focus(cx));
    r.output_batch(cx, 0);
    let pane = r.visible(cx).unwrap();
    let (groups, dock, panes) = (
        r.group_renders(cx),
        r.dock_renders(cx),
        cx.read(|cx| pane.read(cx).renders()),
    );
    for n in 1..=30 {
        r.output_batch(cx, n);
    }
    assert_eq!(r.group_renders(cx), groups, "no group renders per batch");
    assert_eq!(r.dock_renders(cx), dock, "no dock renders per batch");
    assert!(
        cx.read(|cx| pane.read(cx).renders()) >= panes + 30,
        "the pane rendered per batch"
    );
}

/// The cost while a UIA client reads the tree, measured (not gated): every rail group
/// renders on every output batch, since cached views are drawn uncached then. Printed for
/// the record; only the inactive path above is held to zero.
#[gpui::test]
fn the_cost_under_a_screen_reader_is_measured(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.force_a11y(cx, true);
    r.output_batch(cx, 0);
    let groups = cx.read(|cx| r.model.read(cx).store().props().len() as u64);
    let before = r.group_renders(cx);
    for n in 1..=10 {
        r.output_batch(cx, n);
    }
    let per_batch = (r.group_renders(cx) - before) as f64 / 10.0;
    eprintln!("a11y active: {per_batch} group renders per output batch ({groups} groups)");
    assert!(per_batch >= groups as f64, "every group, every batch");
}

// ── The settings drawer ──────────────────────────────────────────────────────

impl Rig {
    fn drawer_renders(&self, cx: &mut TestAppContext) -> u64 {
        let d = self.drawer(cx).expect("the drawer is open");
        cx.read(|cx| d.read(cx).renders())
    }
}

/// The open drawer is drawn through `a11y::cached_view`: with no UIA client a redraw of
/// the shell reuses it and idle frames render nothing of it; with one, every redraw
/// renders it (its nodes stay in the tree), at the same layout.
#[gpui::test]
fn the_drawer_stays_cached_unless_a_uia_client_reads_the_tree(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.open_settings(cx, keitora_surfaces::SettingsSection::General);
    r.settle(cx);
    let cached = r.layout(cx);
    let before = r.drawer_renders(cx);
    for _ in 0..3 {
        r.redraw(cx);
    }
    for _ in 0..20 {
        r.frame(cx);
    }
    assert_eq!(r.drawer_renders(cx), before, "cached: no drawer renders");
    r.force_a11y(cx, true);
    assert_eq!(r.layout(cx), cached, "uncached, the same layout");
    let before = r.drawer_renders(cx);
    for _ in 0..3 {
        r.redraw(cx);
    }
    assert!(
        r.drawer_renders(cx) >= before + 3,
        "uncached: the drawer renders on every redraw"
    );
}

// ── Regions (F6) ─────────────────────────────────────────────────────────────

impl Rig {
    /// Whether the keyboard is anywhere in the rail.
    fn rail_has_keyboard(&self, cx: &mut TestAppContext) -> bool {
        let root = cx.read(|cx| self.rail.read(cx).root_focus().clone());
        self.win(cx, |w, cx| root.contains_focused(w, cx))
    }

    fn has_keyboard(&self, cx: &mut TestAppContext, h: &gpui_kit::FocusHandle) -> bool {
        self.win(cx, |w, _| h.is_focused(w))
    }

    /// The top row's + (Add project).
    fn rail_add(&self, cx: &mut TestAppContext) -> gpui_kit::FocusHandle {
        cx.read(|cx| self.rail.read(cx).chrome_focus(cx).0)
    }

    /// The header handles (toggle, grip, +, ⋯) of the shown lane's group, with its key.
    fn shown_header(&self, cx: &mut TestAppContext) -> (String, [gpui_kit::FocusHandle; 4]) {
        let lane = self.visible_lane(cx).unwrap();
        let key = lane.split_once('/').unwrap().0.to_string();
        let handles = cx.read(|cx| {
            let g = self.rail.read(cx).group(&key).unwrap().read(cx);
            g.header_focus().map(Clone::clone)
        });
        (key, handles)
    }

    /// Give the shell's own root the keyboard (no region has it).
    fn focus_shell_root(&self, cx: &mut TestAppContext) {
        let h = cx.read(|cx| self.shell.read(cx).focus_handle().clone());
        self.act(cx, |w, cx| w.focus(&h, cx));
    }

    /// The TopBar's view button's keyboard stop for `view`.
    fn view_stop(&self, cx: &mut TestAppContext, view: View) -> gpui_kit::FocusHandle {
        cx.read(|cx| self.shell.read(cx).view_stop(view).clone())
    }

    /// Whether any TopBar view button has the keyboard.
    fn top_bar_has_keyboard(&self, cx: &mut TestAppContext) -> bool {
        let stops = cx.read(|cx| self.shell.read(cx).view_stops().clone());
        self.win(cx, |w, _| stops.iter().any(|h| h.is_focused(w)))
    }
}

/// Shift+F6 moves the keyboard from the pane to the rail (its top + with nothing
/// remembered) in one press, and F6 brings it back; F6 from the pane goes on to the top bar.
/// Back in the pane, Tab still goes to the shell.
#[gpui::test]
fn f6_moves_the_keyboard_between_the_pane_and_the_rail(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(r.pane_has_focus(cx));
    let add = r.rail_add(cx);
    r.press(cx, "shift-f6");
    assert!(
        r.has_keyboard(cx, &add),
        "Shift+F6 from the stage lands on the rail's top +"
    );
    r.press(cx, "f6");
    assert!(r.pane_has_focus(cx), "F6 from the rail goes to the stage");
    r.press(cx, "f6");
    assert!(
        r.top_bar_has_keyboard(cx),
        "F6 from the stage goes on to the top bar"
    );
    r.press(cx, "shift-f6");
    assert!(
        r.pane_has_focus(cx),
        "Shift+F6 from the top bar wraps to the stage"
    );
    let lane = r.visible_lane(cx).unwrap();
    let sent = r.term.inputs(&lane);
    r.press(cx, "tab");
    r.catch_up(cx);
    assert!(r.pane_has_focus(cx), "the pane keeps Tab");
    assert!(r.term.inputs(&lane) > sent, "Tab reached the shell");
}

/// From the shell root while a pane shows (no region has the keyboard), F6 goes to the top
/// bar (the first region) and Shift+F6 to the stage (the last one with a stop).
#[gpui::test]
fn f6_from_the_shell_root_goes_to_the_top_bar_and_shift_f6_to_the_stage(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let focus = r.view_stop(cx, View::Focus);
    r.focus_shell_root(cx);
    r.press(cx, "f6");
    assert!(r.has_keyboard(cx, &focus), "the selected view's button");
    r.focus_shell_root(cx);
    r.press(cx, "shift-f6");
    assert!(r.pane_has_focus(cx));
}

/// The rail remembers the stop F6 left: a group's ⋯, then back to it.
#[gpui::test]
fn f6_comes_back_to_the_rail_stop_it_left(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (_, [_, _, _, more]) = r.shown_header(cx);
    r.act(cx, |w, cx| w.focus(&more, cx));
    r.press(cx, "f6");
    assert!(r.pane_has_focus(cx));
    r.press(cx, "shift-f6");
    assert!(r.has_keyboard(cx, &more), "back on the ⋯");
}

/// A lane button is remembered as its group's toggle (lane buttons come and go).
#[gpui::test]
fn a_lane_button_is_remembered_as_its_groups_toggle(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let lane = r.visible_lane(cx).unwrap();
    let (k, n) = lane.split_once('/').unwrap();
    let (_, [toggle, ..]) = r.shown_header(cx);
    // The lane buttons are stops only with the keyboard in the rail.
    let root = cx.read(|cx| r.rail.read(cx).root_focus().clone());
    r.act(cx, |w, cx| w.focus(&root, cx));
    let folder = cx.read(|cx| {
        r.rail
            .read(cx)
            .group(k)
            .unwrap()
            .read(cx)
            .lane_focus(n)
            .unwrap()[1]
            .clone()
    });
    r.act(cx, |w, cx| w.focus(&folder, cx));
    assert!(r.has_keyboard(cx, &folder));
    r.press(cx, "f6");
    assert!(r.pane_has_focus(cx));
    r.press(cx, "shift-f6");
    assert!(
        r.has_keyboard(cx, &toggle),
        "the group's toggle, not the lane button"
    );
}

/// A stop left by Tab (not F6) is remembered too, and Tab still leaves the rail.
#[gpui::test]
fn a_stop_left_by_tab_is_remembered(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    // Focus events are only sent while the window is active.
    r.activate(cx);
    let shortcuts = cx.read(|cx| r.rail.read(cx).chrome_focus(cx).1[2].clone());
    r.act(cx, |w, cx| w.focus(&shortcuts, cx));
    r.press(cx, "tab");
    assert!(r.pane_has_focus(cx), "Tab still leaves the rail");
    r.press(cx, "shift-f6");
    assert!(r.has_keyboard(cx, &shortcuts));
}

/// F6 out of a group's open ⋯ menu closes it, and the ⋯ is where the rail comes back to.
#[gpui::test]
fn f6_closes_an_open_project_menu(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (key, [_, _, _, more]) = r.shown_header(cx);
    r.click(cx, ids::group_more(&key));
    let open = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            r.rail
                .read(cx)
                .group(&key)
                .unwrap()
                .read(cx)
                .more_menu_open()
        })
    };
    assert!(open(cx), "the menu opened");
    assert!(r.rail_has_keyboard(cx), "the menu has the keyboard");
    r.press(cx, "f6");
    assert!(!open(cx), "F6 closed it");
    assert!(r.pane_has_focus(cx));
    r.press(cx, "shift-f6");
    assert!(r.has_keyboard(cx, &more));
}

/// While the help or the settings drawer is open, F6 does nothing: they keep the keyboard.
#[gpui::test]
fn f6_is_inert_with_the_help_or_the_drawer_open(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.open_help(cx);
    for key in ["f6", "shift-f6"] {
        r.press(cx, key);
        assert!(r.help_focused(cx), "{key}: the help keeps the keyboard");
    }
    r.press(cx, "escape");
    assert!(r.pane_has_focus(cx));
    r.open_settings(cx, keitora_surfaces::SettingsSection::General);
    r.settle(cx);
    let drawer = r.drawer(cx).unwrap();
    let in_drawer = |cx: &mut TestAppContext| {
        r.win(cx, |w, cx| {
            drawer.read(cx).focus_handle().contains_focused(w, cx)
        })
    };
    assert!(in_drawer(cx));
    for key in ["f6", "shift-f6"] {
        r.press(cx, key);
        assert!(in_drawer(cx), "{key}: the drawer keeps the keyboard");
        assert!(!r.rail_has_keyboard(cx), "{key}");
    }
}

/// While the diff view is open (over the rail and the stage), F6 does nothing.
#[gpui::test]
fn f6_is_inert_with_the_diff_view_open(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::lane_diff("my-game", "alpha"));
    let diff = cx
        .read(|cx| r.shell.read(cx).diff().cloned())
        .expect("open");
    let in_diff = |cx: &mut TestAppContext| {
        r.win(cx, |w, cx| {
            gpui_kit::Focusable::focus_handle(diff.read(cx), cx).contains_focused(w, cx)
        })
    };
    assert!(in_diff(cx));
    for key in ["f6", "shift-f6"] {
        r.press(cx, key);
        assert!(in_diff(cx), "{key}: the diff view keeps the keyboard");
        assert!(!r.rail_has_keyboard(cx), "{key}");
    }
}

/// A dialog is outside the shell: F6 doesn't reach it, and the dialog keeps the keyboard.
#[gpui::test]
fn f6_is_inert_in_a_dialog(cx: &mut TestAppContext) {
    use crate::dialog::confirm::{confirm, ConfirmOptions};
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(true));
    let host = r.win(cx, |w, cx| crate::dialog::Host::for_window(w, cx));
    cx.update(|cx| {
        let ask = confirm(&host, ConfirmOptions::new("Sure?", "b", "Yes"), cx);
        cx.spawn(async move |_| {
            ask.await;
        })
        .detach();
    });
    r.settle(cx);
    assert!(r.exists(cx, ids::CONFIRM_OK));
    let before = r.win(cx, |w, cx| w.focused(cx));
    assert!(before.is_some());
    for key in ["f6", "shift-f6"] {
        r.press(cx, key);
        assert_eq!(r.win(cx, |w, cx| w.focused(cx)), before, "{key}");
        assert!(!r.rail_has_keyboard(cx) && !r.pane_has_focus(cx), "{key}");
        assert!(r.exists(cx, ids::CONFIRM_OK), "{key}: the dialog stays");
    }
}

/// During a keyboard reorder F6 does nothing: the grip keeps the keyboard and the drag runs
/// on (leaving would cancel it).
#[gpui::test]
fn f6_is_inert_during_a_keyboard_reorder(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (_, [_, grip, _, _]) = r.shown_header(cx);
    r.act(cx, |w, cx| w.focus(&grip, cx));
    r.press(cx, "space");
    let dragging = |cx: &mut TestAppContext| {
        cx.read(|cx| r.model.read(cx).store().drag().is_some_and(|d| d.keyboard))
    };
    assert!(dragging(cx), "picked up");
    for key in ["f6", "shift-f6"] {
        r.press(cx, key);
        assert!(r.has_keyboard(cx, &grip), "{key}");
        assert!(dragging(cx), "{key}: the drag runs on");
    }
    r.press(cx, "escape");
    assert!(!dragging(cx));
}

/// The regions are named for assistive technology: the rail is the "Projects" navigation,
/// the stage a region named for the shown terminal in focus view and "Terminals" in the grid.
#[gpui::test]
fn the_regions_are_named(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open(cx, "normal");
    let wt = cx
        .read(|cx| r.model.read(cx).store().focus_target().worktree)
        .expect("a selected worktree");
    let (rail, stage) = r.win(cx, |w, cx| {
        w.render_frame(cx);
        (w.find(ids::RAIL), w.find(ids::STAGE))
    });
    assert_eq!(
        (rail.role(), rail.label()),
        (Some(Role::Navigation), Some("Projects"))
    );
    assert_eq!(stage.role(), Some(Role::Region));
    assert_eq!(stage.label(), Some(format!("Terminal: {wt}").as_str()));
    r.switch_view(cx, View::Grid);
    let stage = r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.find(ids::STAGE)
    });
    assert_eq!(
        (stage.role(), stage.label()),
        (Some(Role::Region), Some("Terminals"))
    );
}

/// With no pane shown, the stage is the shell root: from the root F6 goes on to the top bar
/// and Shift+F6 back to the rail, and F6 from the rail comes back to the root.
#[gpui::test]
fn with_no_pane_shown_the_stage_is_the_shell_root(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.shell.update(cx, |s, cx| s.shutdown(cx));
    assert!(cx.read(|cx| r.shell.read(cx).visible_pane().is_none()));
    let root = cx.read(|cx| r.shell.read(cx).focus_handle().clone());
    let add = r.rail_add(cx);
    let focus = r.view_stop(cx, View::Focus);
    r.focus_shell_root(cx);
    r.press(cx, "f6");
    assert!(r.has_keyboard(cx, &focus), "F6 from the root: the top bar");
    r.focus_shell_root(cx);
    r.press(cx, "shift-f6");
    assert!(r.has_keyboard(cx, &add), "Shift+F6 from the root: the rail");
    r.press(cx, "f6");
    assert!(r.has_keyboard(cx, &root), "F6 from the rail: the root");
    r.press(cx, "shift-f6");
    assert!(r.has_keyboard(cx, &add), "Shift+F6 from the root: the rail");
    r.press(cx, "shift-f6");
    assert!(
        r.has_keyboard(cx, &focus),
        "Shift+F6 from the rail: the top bar"
    );
}

/// F6 cycles the top bar, the rail and the stage in reading order and wraps; Shift+F6 goes
/// the other way.
#[gpui::test]
fn f6_cycles_the_top_bar_the_rail_and_the_stage(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(r.pane_has_focus(cx));
    let focus = r.view_stop(cx, View::Focus);
    let add = r.rail_add(cx);
    for _ in 0..2 {
        r.press(cx, "f6");
        assert!(r.has_keyboard(cx, &focus), "F6: the top bar");
        r.press(cx, "f6");
        assert!(r.has_keyboard(cx, &add), "F6: the rail");
        r.press(cx, "f6");
        assert!(r.pane_has_focus(cx), "F6: the stage");
    }
    for _ in 0..2 {
        r.press(cx, "shift-f6");
        assert!(r.has_keyboard(cx, &add), "Shift+F6: the rail");
        r.press(cx, "shift-f6");
        assert!(r.has_keyboard(cx, &focus), "Shift+F6: the top bar");
        r.press(cx, "shift-f6");
        assert!(r.pane_has_focus(cx), "Shift+F6: the stage");
    }
}

/// F6 lands on the selected view's button: Grid in the grid, Board on the board.
#[gpui::test]
fn f6_lands_on_the_selected_views_button(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.switch_view(cx, View::Grid);
    let grid = r.view_stop(cx, View::Grid);
    r.focus_shell_root(cx);
    r.press(cx, "f6");
    assert!(r.has_keyboard(cx, &grid), "the grid's button");
    r.switch_view(cx, View::Board);
    let board = cx.read(|cx| {
        r.shell
            .read(cx)
            .board()
            .unwrap()
            .read(cx)
            .focus_handle()
            .clone()
    });
    r.act(cx, |w, cx| w.focus(&board, cx));
    r.press(cx, "f6");
    let board_button = r.view_stop(cx, View::Board);
    assert!(
        r.has_keyboard(cx, &board_button),
        "from the board: its button"
    );
    r.press(cx, "shift-f6");
    assert!(
        r.win(cx, |w, cx| board.contains_focused(w, cx)),
        "back on the board"
    );
}

/// Tab from the window's start reaches the top bar's three buttons, in order, before the
/// rail.
#[gpui::test]
fn tab_reaches_the_view_buttons_before_the_rail(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.focus_shell_root(cx);
    for view in crate::focus::topbar::VIEWS {
        r.press(cx, "tab");
        let stop = r.view_stop(cx, view);
        assert!(r.has_keyboard(cx, &stop), "Tab: {view:?}");
    }
    r.press(cx, "tab");
    assert!(r.rail_has_keyboard(cx), "then the rail");
}

/// Enter and Space on a focused view button switch to its view, as a click does: the new
/// view's work area then has the keyboard.
#[gpui::test]
fn enter_and_space_on_a_view_button_switch_the_view(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    for (key, view) in [("enter", View::Grid), ("space", View::Focus)] {
        let stop = r.view_stop(cx, view);
        r.act(cx, |w, cx| w.focus(&stop, cx));
        r.press(cx, key);
        assert_eq!(cx.read(|cx| r.shell.read(cx).view(cx)), view, "{key}");
        assert!(r.pane_has_focus(cx), "{key}: the pane has the keyboard");
    }
}

/// The view switch is the "Views" region (its buttons: `the_pane_and_the_view_switch_are_named`).
#[gpui::test]
fn the_view_switch_is_a_named_region(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open(cx, "normal");
    let switch = r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.find(ids::VIEW_SWITCH)
    });
    assert_eq!(
        (switch.role(), switch.label()),
        (Some(Role::Region), Some("Views"))
    );
}

/// A focused control under the shell root that goes away (the shown pane, when the
/// terminals shut down) gives the keyboard to whoever should have it (with no pane shown,
/// the shell root), not to nothing.
#[gpui::test]
fn a_focused_control_that_goes_away_gives_the_keyboard_to_the_owner(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(r.pane_has_focus(cx));
    r.shell.update(cx, |s, cx| s.shutdown(cx));
    r.frame(cx);
    cx.run_until_parked();
    let root = cx.read(|cx| r.shell.read(cx).focus_handle().clone());
    r.frame(cx);
    assert!(r.has_keyboard(cx, &root), "the shell root has the keyboard");
    r.press(cx, "f6");
    assert!(r.top_bar_has_keyboard(cx), "and F6 goes on from the stage");
}

// ── Banners ──────────────────────────────────────────────────────────────────

impl Rig {
    /// Offer an app update: the update banner shows.
    fn offer_update(&self, cx: &mut TestAppContext) {
        self.mock
            .set_update_available("0.6.0", "https://example.com/releases/0.6.0");
        cx.run_until_parked();
        self.settle(cx);
        assert!(self.exists(cx, ids::UPDATE_BANNER));
    }

    /// The banner button `id`'s keyboard stop, once drawn.
    fn banner_stop(&self, cx: &mut TestAppContext, id: &str) -> gpui_kit::FocusHandle {
        cx.read(|cx| self.shell.read(cx).banners().read(cx).stop(id))
            .unwrap_or_else(|| panic!("no stop for {id}"))
    }
}

/// With a banner showing, F6 cycles the top bar, the banners (their first button), the rail
/// and the stage; Shift+F6 goes the other way.
#[gpui::test]
fn f6_cycles_through_the_banners_when_one_shows(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.offer_update(cx);
    let focus = r.view_stop(cx, View::Focus);
    let notes = r.banner_stop(cx, ids::UPDATE_NOTES);
    let add = r.rail_add(cx);
    assert!(r.pane_has_focus(cx));
    r.press(cx, "f6");
    assert!(r.has_keyboard(cx, &focus), "F6: the top bar");
    r.press(cx, "f6");
    assert!(r.has_keyboard(cx, &notes), "F6: the banners' first button");
    r.press(cx, "f6");
    assert!(r.has_keyboard(cx, &add), "F6: the rail");
    r.press(cx, "f6");
    assert!(r.pane_has_focus(cx), "F6: the stage");
    r.press(cx, "shift-f6");
    assert!(r.has_keyboard(cx, &add), "Shift+F6: the rail");
    r.press(cx, "shift-f6");
    assert!(r.has_keyboard(cx, &notes), "Shift+F6: the banners");
    r.press(cx, "shift-f6");
    assert!(r.has_keyboard(cx, &focus), "Shift+F6: the top bar");
}

/// F6 from any banner button goes on to the rail (the banners have the keyboard).
#[gpui::test]
fn f6_from_a_banner_button_goes_to_the_rail(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.offer_update(cx);
    let dismiss = r.banner_stop(cx, ids::UPDATE_DISMISS);
    r.act(cx, |w, cx| w.focus(&dismiss, cx));
    r.press(cx, "f6");
    assert!(r.rail_has_keyboard(cx));
}

/// Tab from the window's start reaches the view buttons, then the banner's buttons, then the
/// rail.
#[gpui::test]
fn tab_reaches_the_banner_buttons_after_the_top_bar(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.offer_update(cx);
    r.focus_shell_root(cx);
    for _ in crate::focus::topbar::VIEWS {
        r.press(cx, "tab");
    }
    let grid = r.view_stop(cx, View::Grid);
    assert!(r.has_keyboard(cx, &grid), "the last view button");
    for id in [ids::UPDATE_NOTES, ids::UPDATE_INSTALL, ids::UPDATE_DISMISS] {
        r.press(cx, "tab");
        let stop = r.banner_stop(cx, id);
        assert!(r.has_keyboard(cx, &stop), "Tab: {id}");
    }
    r.press(cx, "tab");
    assert!(r.rail_has_keyboard(cx), "then the rail");
}

/// Dismissing the banner from its focused Dismiss gives the keyboard to the work area.
#[gpui::test]
fn dismissing_a_focused_banner_gives_the_keyboard_to_the_pane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.offer_update(cx);
    let dismiss = r.banner_stop(cx, ids::UPDATE_DISMISS);
    r.act(cx, |w, cx| w.focus(&dismiss, cx));
    r.press(cx, "enter");
    assert!(!r.exists(cx, ids::UPDATE_BANNER), "dismissed");
    r.frame(cx);
    assert!(r.pane_has_focus(cx), "the pane has the keyboard");
}

/// Two nested keyboard stops, for [`crate::focus::owner_has_keyboard`].
struct Nest {
    outer: gpui_kit::FocusHandle,
    inner: gpui_kit::FocusHandle,
}

impl gpui_kit::Render for Nest {
    fn render(
        &mut self,
        _: &mut Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::prelude::*;
        gpui_kit::div()
            .track_focus(&self.outer)
            .child(gpui_kit::div().track_focus(&self.inner))
    }
}

/// The stage's owner has the keyboard when focus is anywhere in it, except when the owner
/// is the shell root (no pane shown): every region is inside the root, so only the root
/// itself counts, and Shift+F6 from elsewhere outside the rail goes to the stage.
#[gpui::test]
fn the_shell_root_owns_the_keyboard_only_when_itself_focused(cx: &mut TestAppContext) {
    let win = cx.add_window(|_, cx| Nest {
        outer: cx.focus_handle(),
        inner: cx.focus_handle(),
    });
    let (outer, inner) = win
        .read_with(cx, |n, _| (n.outer.clone(), n.inner.clone()))
        .unwrap();
    let other = cx.update(|cx| cx.focus_handle());
    let mut check = |focus: &gpui_kit::FocusHandle, root: &gpui_kit::FocusHandle| {
        cx.update_window(win.into(), |_, w, cx| {
            w.focus(focus, cx);
            w.render_frame(cx);
            crate::focus::owner_has_keyboard(&outer, root, w, cx)
        })
        .unwrap()
    };
    assert!(check(&inner, &other), "an owner holds a focused child");
    assert!(check(&outer, &other), "and itself");
    assert!(
        !check(&inner, &outer),
        "the root doesn't count for a focused child"
    );
    assert!(check(&outer, &outer), "the root counts when it is focused");
}

// ── Send F6 to terminal ──────────────────────────────────────────────────────

/// The shell over a state file with "Send F6 to terminal" on (the dir lives as long as the
/// returned guard).
fn open_send_f6(cx: &mut TestAppContext) -> (Rig, TempDir) {
    let dir = TempDir::new("send-f6");
    let file = dir.0.join("state.json");
    StateFile::at(&file).save_send_f6(true).unwrap();
    let r = open_with(cx, "normal", StateFile::at(&file));
    r.settle(cx);
    (r, dir)
}

/// With the switch on, F6 and Shift+F6 in a pane go to its program, and the pane keeps
/// the keyboard.
#[gpui::test]
fn with_send_f6_on_f6_in_a_pane_reaches_the_terminal(cx: &mut TestAppContext) {
    let (r, _dir) = open_send_f6(cx);
    assert!(r.pane_has_focus(cx));
    let lane = r.visible_lane(cx).unwrap();
    let from = r.n_calls(&lane);
    r.press(cx, "f6");
    r.catch_up(cx);
    assert!(r.pane_has_focus(cx), "the pane keeps the keyboard");
    assert!(!r.rail_has_keyboard(cx));
    r.press(cx, "shift-f6");
    r.catch_up(cx);
    assert!(r.pane_has_focus(cx));
    assert_eq!(
        r.bytes_since(&lane, from),
        vec![b"\x1b[17~".to_vec(), b"\x1b[17;2~".to_vec()]
    );
}

/// With the switch on, F6 from the rail and from the pane's search field still cycles.
#[gpui::test]
fn with_send_f6_on_f6_still_cycles_from_the_rail_and_the_search_field(cx: &mut TestAppContext) {
    let (r, _dir) = open_send_f6(cx);
    let lane = r.visible_lane(cx).unwrap();
    let add = r.rail_add(cx);
    let from = r.n_calls(&lane);
    r.act(cx, |w, cx| w.focus(&add, cx));
    r.press(cx, "f6");
    assert!(r.pane_has_focus(cx), "F6 from the rail goes to the stage");
    r.press(cx, &chord("f"));
    assert!(
        r.read_pane(cx, |p| p.search_open()),
        "the search bar opened"
    );
    assert!(!r.pane_has_focus(cx), "the search field has the keyboard");
    r.press(cx, "f6");
    assert!(
        r.top_bar_has_keyboard(cx),
        "F6 from the search field goes on to the top bar"
    );
    r.catch_up(cx);
    assert!(
        r.bytes_since(&lane, from).is_empty(),
        "nothing reached the shell"
    );
}

/// Off (the default), F6 in a pane cycles and the program gets nothing.
#[gpui::test]
fn with_send_f6_off_f6_in_a_pane_sends_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let lane = r.visible_lane(cx).unwrap();
    let from = r.n_calls(&lane);
    r.press(cx, "shift-f6");
    assert!(r.rail_has_keyboard(cx));
    r.press(cx, "f6");
    assert!(r.pane_has_focus(cx));
    r.catch_up(cx);
    assert!(r.calls_since(&lane, from).is_empty());
}

/// The drawer's switch saves the setting and the shell follows it at once: F6 then reaches
/// the pane's program; switched off again, F6 cycles.
#[gpui::test]
fn the_send_f6_switch_saves_and_the_shell_follows(cx: &mut TestAppContext) {
    use crate::state_file::SEND_F6_KEY;
    let dir = TempDir::new("send-f6-switch");
    let file = dir.0.join("state.json");
    let r = super::settings::open_tall(cx, StateFile::at(&file));
    cx.update(|cx| cx.set_reduce_motion(true));
    let lane = r.visible_lane(cx).unwrap();
    r.open_settings(cx, keitora_surfaces::SettingsSection::General);
    r.settle(cx);
    assert!(!cx.read(|cx| r.shell.read(cx).send_f6()), "off by default");
    r.click(cx, ids::SETTINGS_SEND_F6);
    assert!(cx.read(|cx| r.shell.read(cx).send_f6()));
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(v[SEND_F6_KEY], serde_json::json!(true));
    r.press(cx, "escape");
    assert!(!r.drawer_open(cx));
    let pane = r.visible(cx).unwrap();
    let pane = cx.read(|cx| pane.read(cx).focus_handle().clone());
    r.act(cx, |w, cx| w.focus(&pane, cx));
    let from = r.n_calls(&lane);
    r.press(cx, "f6");
    r.catch_up(cx);
    assert!(r.pane_has_focus(cx));
    assert_eq!(r.bytes_since(&lane, from), vec![b"\x1b[17~".to_vec()]);
    // Off again: F6 cycles.
    r.open_settings(cx, keitora_surfaces::SettingsSection::General);
    r.settle(cx);
    r.click(cx, ids::SETTINGS_SEND_F6);
    assert!(!StateFile::at(&file).load_appearance().send_f6);
    r.press(cx, "escape");
    r.act(cx, |w, cx| w.focus(&pane, cx));
    r.press(cx, "shift-f6");
    assert!(r.rail_has_keyboard(cx));
}

// ── Toasts ───────────────────────────────────────────────────────────────────

impl Rig {
    /// Show `toast` in an active window (focus listeners need one; so do toast timers).
    fn toast(&self, cx: &mut TestAppContext, toast: crate::toast::Toast) {
        self.activate(cx);
        cx.update(|cx| crate::toast::show(cx, toast));
        cx.run_until_parked();
        self.settle(cx);
    }

    /// The toast layer's keyboard stop for `region`'s `element`.
    fn toast_stop(
        &self,
        cx: &mut TestAppContext,
        region: crate::toast::Region,
        element: crate::toast::Element,
    ) -> gpui_kit::FocusHandle {
        cx.update(|cx| {
            crate::toast::layer(cx)
                .read(cx)
                .stop(region, element)
                .clone()
        })
    }
}

/// With a toast showing, F6 from the stage reaches it (its action) and goes on to the top
/// bar; Shift+F6 comes back through it to the stage. With none, F6 from the stage goes
/// straight to the top bar.
#[gpui::test]
fn f6_reaches_the_toasts_last(cx: &mut TestAppContext) {
    use crate::toast::{Element, Region, Toast};
    let r = open(cx, "normal");
    r.toast(cx, Toast::error("Resume failed").action("Retry"));
    let action = r.toast_stop(cx, Region::Notices, Element::Action);
    assert!(r.pane_has_focus(cx));
    r.press(cx, "f6");
    assert!(r.has_keyboard(cx, &action), "F6: the toast's action");
    r.press(cx, "f6");
    assert!(r.top_bar_has_keyboard(cx), "F6: on to the top bar");
    r.press(cx, "shift-f6");
    assert!(r.has_keyboard(cx, &action), "Shift+F6: the toast");
    r.press(cx, "shift-f6");
    assert!(r.pane_has_focus(cx), "Shift+F6: the stage");
    // Gone, the toasts are skipped.
    r.click(cx, ids::TOAST_NOTICE_CLOSE);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));
    r.press(cx, "f6");
    assert!(r.top_bar_has_keyboard(cx), "no toast: F6 skips them");
}

/// Toast buttons come last in Tab order: Shift+Tab from the shell root wraps to the
/// newest toast's close, then its action.
#[gpui::test]
fn tab_reaches_the_toast_buttons_last(cx: &mut TestAppContext) {
    use crate::toast::{Element, Region, Toast};
    let r = open(cx, "normal");
    r.toast(cx, Toast::error("Resume failed").action("Retry"));
    r.focus_shell_root(cx);
    r.press(cx, "shift-tab");
    let close = r.toast_stop(cx, Region::Notices, Element::Close);
    assert!(r.has_keyboard(cx, &close), "the last stop: the close");
    r.press(cx, "shift-tab");
    let action = r.toast_stop(cx, Region::Notices, Element::Action);
    assert!(r.has_keyboard(cx, &action), "then the action");
}

/// Dismissing a focused toast gives the keyboard to the work area.
#[gpui::test]
fn dismissing_a_focused_toast_gives_the_keyboard_to_the_pane(cx: &mut TestAppContext) {
    use crate::toast::{Element, Region, Toast};
    let r = open(cx, "normal");
    r.toast(cx, Toast::error("boom"));
    let close = r.toast_stop(cx, Region::Notices, Element::Close);
    r.act(cx, |w, cx| w.focus(&close, cx));
    r.press(cx, "enter");
    assert!(!r.exists(cx, ids::TOAST_NOTICE), "dismissed");
    r.frame(cx);
    assert!(r.pane_has_focus(cx), "the pane has the keyboard");
}

/// A focused action that a replacing toast doesn't have (its card stays) gives the keyboard
/// to the work area too.
#[gpui::test]
fn a_focused_toast_button_that_goes_away_gives_the_keyboard_to_the_pane(cx: &mut TestAppContext) {
    use crate::toast::{Element, Region, Toast};
    let r = open(cx, "normal");
    r.toast(cx, Toast::error("one").action("Retry"));
    let action = r.toast_stop(cx, Region::Notices, Element::Action);
    r.act(cx, |w, cx| w.focus(&action, cx));
    assert!(r.has_keyboard(cx, &action));
    r.toast(cx, Toast::error("two"));
    assert!(r.exists(cx, ids::TOAST_NOTICE), "the card stays");
    r.frame(cx);
    assert!(r.pane_has_focus(cx), "the pane has the keyboard");
}

// ── Rail menus on focus-out ──────────────────────────────────────────────────

impl Rig {
    /// Open the shown lane's group's ⋯ menu in an active window (focus listeners need one);
    /// the group's key.
    fn open_project_menu(&self, cx: &mut TestAppContext) -> String {
        self.activate(cx);
        let (key, _) = self.shown_header(cx);
        self.click(cx, ids::group_more(&key));
        assert!(self.project_menu_open(cx, &key), "the menu opened");
        assert!(self.rail_has_keyboard(cx), "the menu has the keyboard");
        key
    }

    fn project_menu_open(&self, cx: &mut TestAppContext, key: &str) -> bool {
        cx.read(|cx| {
            self.rail
                .read(cx)
                .group(key)
                .unwrap()
                .read(cx)
                .more_menu_open()
        })
    }
}

/// Tab out of an open ⋯ menu leaves the rail (the menu paints late, after every other stop,
/// so Tab wraps to the window's first stop, the top bar's Board) and closes the menu.
#[gpui::test]
fn tab_out_of_an_open_project_menu_closes_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let key = r.open_project_menu(cx);
    r.press(cx, "tab");
    let board = r.view_stop(cx, View::Board);
    assert!(r.has_keyboard(cx, &board), "Tab wrapped to the top bar");
    assert!(!r.project_menu_open(cx, &key), "and closed the menu");
}

/// A click into the pane closes an open ⋯ menu.
#[gpui::test]
fn a_click_into_the_pane_closes_an_open_project_menu(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let key = r.open_project_menu(cx);
    r.click(cx, ids::STAGE_PANE);
    assert!(r.pane_has_focus(cx), "the pane has the keyboard");
    assert!(!r.project_menu_open(cx, &key), "the menu closed");
}

/// Pressing ⋯ opens the menu and pressing it again with the menu open closes it, as before;
/// the keyboard stays in the rail throughout.
#[gpui::test]
fn the_more_button_still_toggles_the_menu(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let key = r.open_project_menu(cx);
    r.click(cx, ids::group_more(&key));
    assert!(!r.project_menu_open(cx, &key), "a second press closed it");
    assert!(r.rail_has_keyboard(cx));
    r.click(cx, ids::group_more(&key));
    assert!(
        r.project_menu_open(cx, &key),
        "a third press opens it again"
    );
}

/// The window going inactive (Alt-Tab) keeps an open ⋯ menu open.
#[gpui::test]
fn deactivating_the_window_keeps_an_open_project_menu(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let key = r.open_project_menu(cx);
    let mut vcx = gpui::VisualTestContext::from_window(r.handle, cx);
    vcx.deactivate_window();
    r.settle(cx);
    assert!(r.project_menu_open(cx, &key), "still open while inactive");
    r.activate(cx);
    assert!(r.project_menu_open(cx, &key), "and once active again");
    assert!(r.rail_has_keyboard(cx));
}
