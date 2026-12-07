//! Headless tests for the board's drag, its "Dispatch to…" menu and the Open lane's tag
//! filter, on the mock backend's `normal` scenario (main busy, alpha waiting, bravo
//! idle, charlie offline; Open holds #18–#22, #21 blocked by #18).
//!
//! Drags go through GPUI's real pointer path (`dispatch_event` with a press, a move past
//! the threshold, more moves and a release), as the rail's drag tests do.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use crate::board::dispatch_menu::{Decision, BLOCKED_NOTE, RELEASE_ITEM};
use gpui::{
    point, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    Point, TestAppContext,
};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{px, Focusable, Pixels};
use keitora_demo::{Action, ActionKind};

use super::menu_item_id;
use super::tests::{open, open_sized, Rig};
use crate::focus::View;
use crate::ids;
use crate::state_file::StateFile;
use crate::toast::{self, Region, ToastKind};

/// Past GPUI's 2 px drag threshold.
const LIFT: f32 = 4.0;

fn moved(at: Point<Pixels>, pressed: bool) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position: at,
        pressed_button: pressed.then_some(MouseButton::Left),
        modifiers: Modifiers::default(),
    })
}

impl Rig {
    fn input(&self, cx: &mut TestAppContext, event: PlatformInput) {
        self.win(cx, |w, cx| {
            w.dispatch_event(event, cx);
        });
        cx.run_until_parked();
    }

    pub(super) fn actions(&self) -> Vec<Action> {
        self.mock
            .action_log()
            .into_iter()
            .map(|a| a.action)
            .collect()
    }

    pub(super) fn centre(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<gpui::ElementId>,
    ) -> Point<Pixels> {
        let id = id.into();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(id).bounds().center()
        })
    }

    /// Press on a card's title (clear of its id, caret and buttons) and move past the
    /// threshold: the drag is live.
    fn lift(&self, cx: &mut TestAppContext, id: i64) -> Point<Pixels> {
        let at = self.win(cx, |w, cx| {
            w.render_frame(cx);
            let b = w.find(ids::card(id)).bounds();
            point(b.left() + px(30.), b.top() + px(36.))
        });
        self.input(cx, moved(at, false));
        self.input(
            cx,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
        );
        let lifted = point(at.x, at.y + px(LIFT));
        self.input(cx, moved(lifted, true));
        lifted
    }

    fn move_to(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
        self.input(cx, moved(at, true));
    }

    fn release_at(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
        self.input(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
        );
    }

    /// The middle of a lane: a worktree row, or `open`.
    fn lane_point(&self, cx: &mut TestAppContext, key: &str) -> Point<Pixels> {
        if key == "open" || key == "done" {
            self.centre(cx, ids::board_lane(key))
        } else {
            // Over the row's name column, clear of its cards.
            let b = self.win(cx, |w, cx| {
                w.render_frame(cx);
                w.find(ids::board_row(key)).bounds()
            });
            point(b.left() + px(60.), b.center().y)
        }
    }

    /// Drag card `id` onto lane `key` and drop it there.
    fn drag_drop(&self, cx: &mut TestAppContext, id: i64, key: &str) {
        self.lift(cx, id);
        let to = self.lane_point(cx, key);
        self.move_to(cx, to);
        assert_eq!(
            self.over(cx).as_deref(),
            Some(key),
            "the pointer is over {key}"
        );
        self.release_at(cx, to);
    }

    fn over(&self, cx: &mut TestAppContext) -> Option<String> {
        cx.read(|cx| {
            self.board
                .read(cx)
                .store()
                .drag()
                .and_then(|d| d.over.clone())
        })
    }

    fn dragging(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| self.board.read(cx).store().drag().is_some())
    }

    fn has_active_drag(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| cx.has_active_drag())
    }

    pub(super) fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.win(cx, |w, cx| w.press(key, cx));
        cx.run_until_parked();
    }

    pub(super) fn type_text(&self, cx: &mut TestAppContext, text: &str) {
        self.win(cx, |w, cx| w.input(text, cx));
        cx.run_until_parked();
    }

    /// The chip a lane shows while a card is dragged: drawn, with its decision's label.
    fn chip(&self, cx: &mut TestAppContext, lane: &str) -> Option<String> {
        if !self.exists(cx, ids::decision_chip(lane)) {
            return None;
        }
        cx.read(|cx| {
            let s = self.board.read(cx).store();
            let d = s.drag()?.decisions.get(lane).copied()?;
            Some(d.chip_label().to_string())
        })
    }

    pub(super) fn menu_open(&self, cx: &mut TestAppContext) -> Option<i64> {
        cx.read(|cx| {
            let b = self.board.read(cx);
            b.menu().and(b.store().menu())
        })
    }

    fn filter_open(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| self.board.read(cx).open_lane().read(cx).filter_open())
    }

    fn query(&self, cx: &mut TestAppContext) -> String {
        cx.read(|cx| self.board.read(cx).open_lane().read(cx).query().to_string())
    }

    fn open_count(&self, cx: &mut TestAppContext) -> usize {
        cx.read(|cx| self.board.read(cx).store().open_lane().unwrap().count)
    }

    /// Let the rows' drivers and the ready pulse finish, then two plain frames.
    fn settle(&self, cx: &mut TestAppContext) {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        self.draw(cx);
        self.draw(cx);
    }
}

// ── Drag ─────────────────────────────────────────────────────────────────────

#[gpui::test]
fn a_drag_shows_every_lanes_decision_and_lifts_a_copy(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.lift(cx, 20);
    assert!(r.has_active_drag(cx) && r.dragging(cx));
    assert!(r.exists(cx, ids::CARD_DRAG_PREVIEW));
    assert!(r.texts(cx).contains(&"#20 Tidy the build logs".to_string()));
    // The original stays in place, faded.
    assert!(
        cx.read(|cx| r.board.read(cx).store().open_lane().unwrap().cards[2]
            .flags
            .dragging)
    );
    for (lane, want) in [
        ("bravo", "Dispatch ↵"),
        ("main", "Queue"),
        ("alpha", "Queue"),
        ("charlie", "—"),
        ("open", "—"),
    ] {
        assert!(r.exists(cx, ids::decision_chip(lane)), "{lane}");
        assert_eq!(r.chip(cx, lane).as_deref(), Some(want), "{lane}");
    }
    // Over bravo, it is the hovered target.
    let to = r.lane_point(cx, "bravo");
    r.move_to(cx, to);
    assert_eq!(r.over(cx).as_deref(), Some("bravo"));
    assert!(cx.read(|cx| r.board.read(cx).store().row("bravo").unwrap().over));
    r.press(cx, "escape");
    assert!(
        !r.exists(cx, ids::decision_chip("bravo")),
        "chips go with the drag"
    );
}

#[gpui::test]
fn a_drop_on_an_idle_row_dispatches_and_flies_in(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.drag_drop(cx, 20, "bravo");
    assert_eq!(
        r.actions(),
        [Action::DispatchApply {
            worktree: "bravo".into(),
            task_id: 20
        }]
    );
    assert!(!r.dragging(cx) && !r.has_active_drag(cx));
    assert!(r.row_ids(cx, "bravo").contains(&20));
    assert!(r.exists(cx, ids::card_badge(20, "sent")));
    assert!(r.texts(cx).contains(&"dispatched → @bravo".to_string()));
    assert!(cx.read(|cx| toast::shown(cx, Region::Notices)).is_none());
    assert_eq!(
        cx.read(|cx| r.board.read(cx).store().selected()),
        None,
        "a drag doesn't select"
    );
}

#[gpui::test]
fn a_drop_on_a_busy_row_queues_with_a_toast_and_no_fly_in(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.drag_drop(cx, 20, "main");
    assert_eq!(
        r.actions(),
        [Action::DispatchApply {
            worktree: "main".into(),
            task_id: 20
        }]
    );
    let shown = cx
        .read(|cx| toast::shown(cx, Region::Notices))
        .expect("a toast");
    assert_eq!(shown.body, "Queued #20 — @main busy");
    assert_eq!(shown.kind, ToastKind::Info);
    assert!(r.texts(cx).contains(&"Queued #20 — @main busy".to_string()));
    assert!(r.exists(cx, ids::card_badge(20, "queued")));
    assert!(cx.read(|cx| r.board.read(cx).store().fly_in().is_none()));
}

#[gpui::test]
fn a_drop_on_open_releases_an_assigned_card(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.drag_drop(cx, 15, "open");
    assert_eq!(r.actions(), [Action::TaskRelease { id: 15 }]);
    assert!(r.open_ids(cx).contains(&15));
    assert!(!r.row_ids(cx, "main").contains(&15));
}

#[gpui::test]
fn refused_drops_call_nothing_and_snap_back(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    // Blocked; active; reserved on main dropped on bravo; an unassigned card on Open;
    // anything on an offline row.
    for (id, lane) in [
        (21, "bravo"),
        (12, "bravo"),
        (15, "bravo"),
        (20, "open"),
        (20, "charlie"),
    ] {
        r.drag_drop(cx, id, lane);
        assert!(r.actions().is_empty(), "#{id} on {lane}: {:?}", r.actions());
        assert!(!r.dragging(cx));
    }
    assert_eq!(r.row_ids(cx, "main"), [12, 15]);
    assert_eq!(r.row_ids(cx, "bravo"), [16, 24]);
    assert_eq!(r.open_ids(cx), [18, 19, 20, 21, 22]);
    assert!(!r.exists(cx, ids::BOARD_ERROR));
}

/// A card dropped on the worktree that already holds it is applied as the store allows
/// (the backend's idempotent re-apply), and stays where it is.
#[gpui::test]
fn a_drop_on_its_own_assignee_reapplies_it(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.drag_drop(cx, 16, "bravo");
    assert_eq!(
        r.actions(),
        [Action::DispatchApply {
            worktree: "bravo".into(),
            task_id: 16
        }]
    );
    assert!(!r.dragging(cx));
    assert_eq!(r.row_ids(cx, "bravo"), [16, 24]);
    assert!(!r.exists(cx, ids::BOARD_ERROR));
}

#[gpui::test]
fn escape_cancels_a_drag(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.lift(cx, 20);
    let to = r.lane_point(cx, "bravo");
    r.move_to(cx, to);
    r.press(cx, "escape");
    assert!(!r.has_active_drag(cx) && !r.dragging(cx));
    assert!(!r.exists(cx, ids::CARD_DRAG_PREVIEW));
    // The release that follows neither drops nor clicks.
    r.release_at(cx, to);
    assert!(r.actions().is_empty());
    assert_eq!(cx.read(|cx| r.board.read(cx).store().selected()), None);
}

#[gpui::test]
fn a_drop_outside_the_board_cancels(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.lift(cx, 20);
    // Over the rail: no lane, and no board drop handler.
    let rail = point(px(120.), px(300.));
    r.move_to(cx, rail);
    assert_eq!(r.over(cx), None);
    r.release_at(cx, rail);
    assert!(!r.dragging(cx));
    assert!(r.actions().is_empty());
    assert!(!r.exists(cx, ids::decision_chip("bravo")));
}

#[gpui::test]
fn a_drag_the_platform_ends_is_cancelled(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.lift(cx, 20);
    let to = r.lane_point(cx, "bravo");
    r.move_to(cx, to);
    r.win(cx, |w, cx| {
        cx.stop_active_drag(w);
    });
    cx.run_until_parked();
    r.draw(cx);
    assert!(!r.dragging(cx));
    assert!(!r.exists(cx, ids::decision_chip("bravo")));
}

#[gpui::test]
fn a_second_dispatch_in_flight_is_ignored(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock
        .delay(ActionKind::DispatchApply, Duration::from_millis(400));
    r.mock.clear_log();
    r.drag_drop(cx, 20, "bravo");
    r.drag_drop(cx, 20, "bravo");
    assert_eq!(r.actions().len(), 1, "{:?}", r.actions());
    r.timer.advance(Duration::from_millis(400));
    cx.run_until_parked();
    assert!(r.row_ids(cx, "bravo").contains(&20));
    // Once it lands, the task can be acted on again (it is third in bravo's row,
    // wrapped out of view, so this goes straight to the board).
    r.board.update(cx, |b, cx| b.release(20, cx));
    cx.run_until_parked();
    assert_eq!(r.actions().last(), Some(&Action::TaskRelease { id: 20 }));
}

#[gpui::test]
fn a_failed_drop_leaves_the_card_and_shows_and_toasts_the_error(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.fail_next(ActionKind::DispatchApply);
    r.drag_drop(cx, 20, "bravo");
    assert!(r.exists(cx, ids::BOARD_ERROR));
    // It toasts too (`useDispatchActions`).
    let shown = cx
        .read(|cx| toast::shown(cx, Region::Notices))
        .expect("a toast");
    assert_eq!(shown.kind, ToastKind::Error);
    assert!(shown.body.contains("injected failure"), "{}", shown.body);
    assert!(r.open_ids(cx).contains(&20));
    assert!(!r.row_ids(cx, "bravo").contains(&20));
    assert!(cx.read(|cx| r.board.read(cx).store().fly_in().is_none()));
    // Nothing is left in flight: the next drop goes through and clears the error.
    r.drag_drop(cx, 20, "bravo");
    assert!(!r.exists(cx, ids::BOARD_ERROR));
    assert!(r.row_ids(cx, "bravo").contains(&20));
}

#[gpui::test]
fn hovering_notifies_only_the_rows_it_leaves_and_enters(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.settle(cx);
    let keys = ["main", "alpha", "bravo", "charlie"];
    let counts: Rc<RefCell<HashMap<&'static str, u32>>> = Rc::default();
    let _subs: Vec<_> = keys
        .iter()
        .map(|&k| {
            let row = cx.read(|cx| r.board.read(cx).row(k).unwrap().clone());
            let counts = counts.clone();
            cx.update(|cx| {
                cx.observe(&row, move |_, _| {
                    *counts.borrow_mut().entry(k).or_default() += 1;
                })
            })
        })
        .collect();
    let snapshot =
        |c: &Rc<RefCell<HashMap<&str, u32>>>| keys.map(|k| c.borrow().get(k).copied().unwrap_or(0));
    // Picking a card up notifies every row once (their chips).
    r.lift(cx, 20);
    assert_eq!(snapshot(&counts), [1, 1, 1, 1]);
    let main = r.lane_point(cx, "main");
    r.move_to(cx, main);
    assert_eq!(snapshot(&counts), [2, 1, 1, 1]);
    let alpha = r.lane_point(cx, "alpha");
    r.move_to(cx, alpha);
    assert_eq!(snapshot(&counts), [3, 2, 1, 1]);
    // A move within the same row notifies nobody.
    r.move_to(cx, point(alpha.x + px(10.), alpha.y));
    assert_eq!(snapshot(&counts), [3, 2, 1, 1]);

    // Render counts: GPUI refreshes the whole window on every pointer move during a
    // drag, so a hover change is driven here without one, and drawn with a plain frame.
    let bravo = r.lane_point(cx, "bravo");
    r.draw(cx);
    r.draw(cx);
    let before = r.row_renders(cx);
    r.board.update(cx, |b, cx| {
        b.drag_move(f32::from(bravo.x), f32::from(bravo.y), cx)
    });
    cx.run_until_parked();
    r.draw(cx);
    let after = r.row_renders(cx);
    for ((key, b), (_, a)) in before.iter().zip(&after) {
        match key.as_str() {
            "alpha" | "bravo" => assert!(a > b, "{key} re-rendered"),
            _ => assert_eq!(a, b, "{key} neither changed nor moved"),
        }
    }
    // Ending the drag notifies every row once more.
    r.press(cx, "escape");
    assert_eq!(snapshot(&counts), [4, 4, 3, 2]);
}

#[gpui::test]
fn holding_a_drag_near_the_rows_bottom_scrolls_them(cx: &mut TestAppContext) {
    let r = open_sized(cx, View::Board, StateFile::memory(), 420.);
    let scroll = cx.read(|cx| r.board.read(cx).rows_scroll().clone());
    assert!(f32::from(scroll.max_offset().y) > 0.0, "the rows overflow");
    r.lift(cx, 18);
    let view = scroll.bounds();
    let bottom = point(view.left() + px(60.), view.bottom() - px(3.));
    r.move_to(cx, bottom);
    let first = r.over(cx);
    for _ in 0..40 {
        cx.executor().advance_clock(crate::drag::AUTOSCROLL_TICK);
        cx.run_until_parked();
    }
    assert!(f32::from(scroll.offset().y) < 0.0, "scrolled down");
    assert_eq!(
        f32::from(scroll.offset().y),
        -f32::from(scroll.max_offset().y),
        "to the end"
    );
    // The rows moved under the still pointer: it is over the last row now.
    assert_ne!(r.over(cx), first);
    assert_eq!(r.over(cx).as_deref(), Some("charlie"));
    r.press(cx, "escape");
}

// ── Dispatch menu ────────────────────────────────────────────────────────────

/// The menu's targets as drawn, in order.
fn targets(texts: &[String]) -> Vec<String> {
    texts
        .iter()
        .filter(|t| t.starts_with('@'))
        .cloned()
        .collect()
}

#[gpui::test]
fn the_caret_opens_the_menu_in_tiers_and_a_pick_dispatches(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.hover(cx, ids::card(20));
    r.click(cx, ids::card_caret(20));
    assert_eq!(r.menu_open(cx), Some(20));
    assert_eq!(
        cx.read(|cx| r.board.read(cx).store().selected()),
        None,
        "the caret doesn't select"
    );
    let texts = r.texts(cx);
    assert!(texts.contains(&"DISPATCH TO…".to_string()));
    assert_eq!(
        targets(&texts),
        [
            "@bravo → dispatch",
            "@main → queue",
            "@alpha → queue",
            "@charlie offline"
        ]
    );
    assert!(!texts.contains(&RELEASE_ITEM.to_string()), "unassigned");
    // Offline is disabled: a click does nothing.
    r.click(cx, menu_item_id("@charlie"));
    assert!(r.actions().is_empty());
    r.click(cx, menu_item_id("@bravo"));
    assert_eq!(
        r.actions(),
        [Action::DispatchApply {
            worktree: "bravo".into(),
            task_id: 20
        }]
    );
    assert_eq!(r.menu_open(cx), None, "a pick closes it");
    assert!(r.row_ids(cx, "bravo").contains(&20));
    assert!(r.texts(cx).contains(&"dispatched → @bravo".to_string()));
}

/// The "Dispatch to…" menu's rows reach assistive technology named: the heading a
/// `Heading`, each target a menu item named by its text, the offline target disabled.
#[gpui::test]
fn the_dispatch_menu_rows_are_named(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    use gpui_kit::Role;
    let r = open(cx, View::Board);
    r.hover(cx, ids::card(20));
    r.click(cx, ids::card_caret(20));
    let rows: Vec<(Role, String, Option<bool>)> = r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.elements()
            .into_iter()
            .filter(|e| matches!(e.role(), Some(Role::MenuItem | Role::Heading)))
            .map(|e| {
                (
                    e.role().unwrap(),
                    e.label().unwrap_or_default().to_string(),
                    e.disabled(),
                )
            })
            .collect()
    });
    assert_eq!(rows[0].0, Role::Heading);
    assert_eq!(rows[0].1, "DISPATCH TO…");
    let items: Vec<(&str, bool)> = rows[1..]
        .iter()
        .map(|(role, label, disabled)| {
            assert_eq!(*role, Role::MenuItem, "{label}");
            (label.as_str(), *disabled == Some(true))
        })
        .collect();
    assert_eq!(
        items,
        [
            ("@bravo → dispatch", false),
            ("@main → queue", false),
            ("@alpha → queue", false),
            ("@charlie offline", true)
        ]
    );
}

#[gpui::test]
fn a_blocked_card_says_so_and_an_assigned_card_offers_release(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.hover(cx, ids::card(21));
    r.click(cx, ids::card_caret(21));
    let texts = r.texts(cx);
    assert!(texts.contains(&BLOCKED_NOTE.to_string()));
    assert!(targets(&texts).is_empty());
    // The caret again closes it.
    r.click(cx, ids::card_caret(21));
    assert_eq!(r.menu_open(cx), None);

    r.mock.clear_log();
    r.hover(cx, ids::card(15));
    r.click(cx, ids::card_caret(15));
    assert_eq!(r.menu_open(cx), Some(15));
    let texts = r.texts(cx);
    // Its own row is left out; the others refuse an assigned card.
    assert_eq!(
        targets(&texts),
        ["@bravo → dispatch", "@alpha → queue", "@charlie offline"]
    );
    let model = cx.read(|cx| r.board.read(cx).store().menu_model(15).unwrap());
    assert!(model.targets.iter().all(|t| !t.enabled));
    r.click(cx, menu_item_id("@bravo"));
    assert!(r.actions().is_empty());
    r.click(cx, menu_item_id(RELEASE_ITEM));
    assert_eq!(r.actions(), [Action::TaskRelease { id: 15 }]);
    assert!(r.open_ids(cx).contains(&15));
}

#[gpui::test]
fn d_toggles_the_selected_cards_menu(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    // Nothing selected: nothing opens.
    r.press(cx, "d");
    assert_eq!(r.menu_open(cx), None);
    r.click(cx, ids::card(20));
    r.press(cx, "d");
    assert_eq!(r.menu_open(cx), Some(20));
    assert!(r.exists(cx, menu_item_id("@bravo")));
    // Escape closes it and the keyboard is back where the menu was opened from: the cards
    // region (the click on the card gave it the keyboard).
    r.press(cx, "escape");
    assert_eq!(r.menu_open(cx), None);
    assert!(r.cards_focused(cx));
    r.press(cx, "d");
    assert_eq!(r.menu_open(cx), Some(20));
    // A drag closes it.
    r.press(cx, "escape");
    r.press(cx, "d");
    r.lift(cx, 19);
    assert_eq!(r.menu_open(cx), None);
    r.press(cx, "escape");
}

#[gpui::test]
fn d_and_escape_work_after_a_project_switch_back_to_the_board(cx: &mut TestAppContext) {
    let r = open(cx, View::Focus);
    r.click(cx, ids::view_button("board"));
    r.switch_project(cx, "proj");
    r.click(cx, ids::view_button("focus"));
    assert!(r.pane_focused(cx));
    r.switch_project(cx, "my-game");
    assert_eq!(r.view(cx), View::Board);
    assert!(r.board_focused(cx));
    r.board.update(cx, |b, cx| b.select(20, cx));
    r.press(cx, "d");
    assert_eq!(r.menu_open(cx), Some(20));
    r.press(cx, "escape");
    assert_eq!(r.menu_open(cx), None);
    r.lift(cx, 19);
    assert!(r.dragging(cx));
    r.press(cx, "escape");
    assert!(!r.dragging(cx), "Escape cancels the drag");
}

#[gpui::test]
fn the_board_takes_the_keyboard_back_when_its_menus_card_goes(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.board.update(cx, |b, cx| b.select(20, cx));
    r.press(cx, "d");
    assert_eq!(r.menu_open(cx), Some(20));
    assert!(!r.board_focused(cx), "the menu has the keyboard");
    let snap = cx.read(|cx| {
        let s = r.board.read(cx).store();
        keitora_surfaces::tasks::BoardSnapshot {
            project: s.inputs().project.clone().unwrap(),
            tasks: s.tasks().iter().filter(|t| t.id != 20).cloned().collect(),
            reservations: Vec::new(),
        }
    });
    r.board.update(cx, |b, cx| {
        b.apply_snapshot_now(snap, cx);
    });
    r.draw(cx);
    assert_eq!(r.menu_open(cx), None);
    assert!(r.board_focused(cx));
}

#[gpui::test]
fn an_open_menu_follows_its_targets_and_a_stale_pick_does_nothing(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.board.update(cx, |b, cx| b.select(20, cx));
    r.press(cx, "d");
    assert!(targets(&r.texts(cx)).contains(&"@bravo → dispatch".to_string()));
    // bravo goes offline while the menu is open.
    let mut sessions = cx.read(|cx| r.model.read(cx).store().snap.sessions.clone());
    for s in &mut sessions {
        if s.worktree == "bravo" {
            s.state = keitora_surfaces::SessionState::Offline;
        }
    }
    r.model.update(cx, |rail, cx| {
        rail.apply(vec![crate::store::Update::Sessions(sessions)], cx)
    });
    cx.run_until_parked();
    r.draw(cx);
    assert_eq!(r.menu_open(cx), Some(20), "the menu stays open");
    let t = targets(&r.texts(cx));
    assert!(t.contains(&"@bravo offline".to_string()), "{t:?}");
    // The rebuilt menu kept the keyboard: Escape closes it.
    r.press(cx, "escape");
    assert_eq!(r.menu_open(cx), None);
    // A pick from a menu drawn before the change does nothing.
    r.mock.clear_log();
    r.board.update(cx, |b, cx| b.menu_dispatch("bravo", 20, cx));
    cx.run_until_parked();
    assert!(r.actions().is_empty());
    r.board.update(cx, |b, cx| b.menu_release(20, cx));
    cx.run_until_parked();
    assert!(
        r.actions().is_empty(),
        "an unassigned card has nothing to release"
    );
}

/// `d` again while the menu has the keyboard closes it (React toggles), and `d` with no
/// card selected opens nothing.
#[gpui::test]
fn d_with_the_menu_focused_closes_it(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.board.update(cx, |b, cx| b.select(20, cx));
    r.press(cx, "d");
    assert_eq!(r.menu_open(cx), Some(20));
    assert!(!r.board_focused(cx), "the menu has the keyboard");
    r.press(cx, "d");
    assert_eq!(r.menu_open(cx), None);
    assert!(r.board_focused(cx));
}

#[gpui::test]
fn d_types_into_the_filter_field_instead(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(20));
    r.click(cx, ids::TAG_FILTER_BUTTON);
    assert!(r.filter_open(cx));
    r.type_text(cx, "d");
    assert_eq!(r.menu_open(cx), None);
    assert_eq!(r.query(cx), "d");
}

// ── Tag filter ───────────────────────────────────────────────────────────────

#[gpui::test]
fn the_filter_opens_focused_and_selects_without_closing(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    assert!(r.texts(cx).contains(&"filter: 0".to_string()));
    r.click(cx, ids::TAG_FILTER_BUTTON);
    assert!(r.filter_open(cx) && r.exists(cx, ids::TAG_FILTER_SEARCH));
    let input = cx
        .read(|cx| r.board.read(cx).open_lane().read(cx).search_input())
        .unwrap();
    let focus = cx.read(|cx| input.read(cx).focus_handle(cx));
    r.win(cx, |w, _| {
        assert!(focus.is_focused(w), "the search has the keyboard")
    });
    let texts = r.texts(cx);
    for tag in ["accessibility", "bug", "build", "controller", "crash", "ui"] {
        assert!(texts.contains(&format!("{tag}: off")), "{tag}");
    }
    assert_eq!(r.open_count(cx), 5);
    r.click(cx, ids::tag_option("bug"));
    assert!(r.filter_open(cx), "a toggle keeps it open");
    assert_eq!(r.open_ids(cx), [18, 21]);
    assert_eq!(r.open_count(cx), 2, "the chip counts what shows");
    let texts = r.texts(cx);
    assert!(texts.contains(&"bug: on".to_string()));
    assert!(texts.contains(&"filter: 1".to_string()));
    r.click(cx, ids::tag_option("build"));
    assert_eq!(r.open_ids(cx), [18, 20, 21]);
    r.click(cx, ids::tag_option("bug"));
    assert_eq!(r.open_ids(cx), [20]);
}

/// The trigger is a keyboard stop: Enter (or Space) on it opens the filter with its field
/// focused, and Escape closes it with the keyboard back on the trigger.
#[gpui::test]
fn the_filter_opens_and_closes_from_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    let trigger = cx.read(|cx| {
        r.board
            .read(cx)
            .open_lane()
            .read(cx)
            .tag_filter_focus()
            .clone()
    });
    r.win(cx, |w, cx| trigger.focus(w, cx));
    cx.run_until_parked();
    for key in ["enter", "space"] {
        r.press(cx, key);
        assert!(r.filter_open(cx), "{key} opens the filter");
        let input = cx
            .read(|cx| r.board.read(cx).open_lane().read(cx).search_input())
            .unwrap();
        let field = cx.read(|cx| input.read(cx).focus_handle(cx));
        r.win(cx, |w, _| {
            assert!(field.is_focused(w), "{key}: the search has the keyboard")
        });
        assert_eq!(r.query(cx), "", "{key} typed nothing into the field");
        r.press(cx, "escape");
        assert!(!r.filter_open(cx), "{key}: Escape closes it");
        r.win(cx, |w, _| {
            assert!(
                trigger.is_focused(w),
                "{key}: the keyboard is back on the trigger"
            )
        });
    }
}

#[gpui::test]
fn the_search_narrows_the_list_and_resets_on_close(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::TAG_FILTER_BUTTON);
    r.click(cx, ids::tag_option("crash"));
    // Back to the field, then search.
    let input = cx
        .read(|cx| r.board.read(cx).open_lane().read(cx).search_input())
        .unwrap();
    r.win(cx, |w, cx| input.read(cx).focus_handle(cx).focus(w, cx));
    r.type_text(cx, "ui");
    assert_eq!(r.query(cx), "ui");
    let shown: Vec<String> = r
        .texts(cx)
        .into_iter()
        .filter(|t| (t.ends_with(": on") || t.ends_with(": off")) && !t.starts_with("show done"))
        .collect();
    // "build" holds "ui" too; "crash" stays listed because it is selected.
    assert_eq!(shown, ["build: off", "crash: on", "ui: off"]);
    r.type_text(cx, "zzz");
    assert!(
        !r.exists(cx, ids::TAG_FILTER_EMPTY),
        "the selection still shows"
    );
    r.click(cx, ids::tag_option("crash"));
    assert!(r.exists(cx, ids::TAG_FILTER_EMPTY));
    assert!(r.texts(cx).contains(&"No tags match".to_string()));
    // Escape in the field closes it and the search starts over next time.
    r.win(cx, |w, cx| input.read(cx).focus_handle(cx).focus(w, cx));
    r.press(cx, "escape");
    assert!(!r.filter_open(cx));
    assert_eq!(r.query(cx), "");
    r.click(cx, ids::TAG_FILTER_BUTTON);
    assert!(r.filter_open(cx));
    assert!(!r.exists(cx, ids::TAG_FILTER_EMPTY));
    assert_eq!(cx.read(|cx| input.read(cx).value().to_string()), "");
}

#[gpui::test]
fn clear_filter_clears_and_closes(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::TAG_FILTER_BUTTON);
    assert!(!r.exists(cx, ids::TAG_FILTER_CLEAR), "nothing to clear");
    r.click(cx, ids::tag_option("ui"));
    r.click(cx, ids::TAG_FILTER_CLEAR);
    assert!(!r.filter_open(cx));
    assert!(cx.read(|cx| r.board.read(cx).store().filter().is_empty()));
    assert_eq!(r.open_count(cx), 5);
}

#[gpui::test]
fn a_selected_tag_that_leaves_the_lane_is_pruned(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::TAG_FILTER_BUTTON);
    r.click(cx, ids::tag_option("crash"));
    assert_eq!(r.open_ids(cx), [18]);
    // A click outside closes the filter; claiming #18 takes "crash" off the lane.
    r.click(cx, ids::card_claim(18));
    assert!(!r.filter_open(cx));
    assert!(r.row_ids(cx, "main").contains(&18));
    assert!(cx.read(|cx| r.board.read(cx).store().filter().is_empty()));
    assert_eq!(r.open_ids(cx), [19, 20, 21, 22]);
    assert!(r.texts(cx).contains(&"filter: 0".to_string()));
}

#[gpui::test]
fn no_tags_means_no_filter(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    assert!(r.exists(cx, ids::TAG_FILTER_BUTTON));
    let switch = |cx: &mut TestAppContext, key: &str| {
        let fut = r.mock.keitora().projects.set_active_project(key);
        futures::executor::block_on(fut).unwrap();
        cx.run_until_parked();
    };
    switch(cx, "proj");
    assert!(!r.exists(cx, ids::TAG_FILTER_BUTTON));
    switch(cx, "my-game");
    assert!(r.exists(cx, ids::TAG_FILTER_BUTTON));
    assert!(!r.filter_open(cx));
}

#[gpui::test]
fn the_open_lane_shows_the_release_affordance_for_an_assigned_card(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.lift(cx, 15);
    assert_eq!(r.chip(cx, "open").as_deref(), Some("Release"));
    let open = cx.read(|cx| r.board.read(cx).store().open_lane().unwrap().decision);
    assert_eq!(open, Some(Decision::Release));
    r.press(cx, "escape");
    assert_eq!(
        cx.read(|cx| r.board.read(cx).store().row("bravo").unwrap().decision),
        None
    );
    let done = cx.read(|cx| r.board.read(cx).done_lane().read(cx).props().lane.decision);
    assert_eq!(done, None);
}

#[gpui::test]
fn a_card_dropped_on_the_inspector_does_nothing(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.lift(cx, 20);
    let to = r.centre(cx, ids::INSPECTOR);
    r.move_to(cx, to);
    assert_eq!(r.over(cx), None, "the panel is no drop target");
    r.release_at(cx, to);
    assert_eq!(r.actions(), []);
    assert!(!r.dragging(cx));
    assert!(r.open_ids(cx).contains(&20));
}

// ── The cards region (keyboard) ─────────────────────────────────────────────

impl Rig {
    fn focus_cards(&self, cx: &mut TestAppContext) {
        let f = cx.read(|cx| self.board.read(cx).cards_focus().clone());
        self.win(cx, |w, cx| w.focus(&f, cx));
        cx.run_until_parked();
    }

    fn cards_focused(&self, cx: &mut TestAppContext) -> bool {
        let f = cx.read(|cx| self.board.read(cx).cards_focus().clone());
        self.win(cx, |w, _| f.is_focused(w))
    }

    fn selected(&self, cx: &mut TestAppContext) -> Option<i64> {
        cx.read(|cx| self.board.read(cx).store().selected())
    }
}

#[gpui::test]
fn focusing_the_cards_selects_nothing_and_the_arrows_move_the_selection(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    let open_ids = r.open_ids(cx);
    assert!(open_ids.len() >= 3, "{open_ids:?}");
    r.focus_cards(cx);
    assert_eq!(r.selected(cx), None, "focus alone selects nothing");
    r.press(cx, "down");
    assert_eq!(r.selected(cx), Some(open_ids[0]), "the first card");
    r.press(cx, "down");
    assert_eq!(r.selected(cx), Some(open_ids[1]));
    r.press(cx, "up");
    assert_eq!(r.selected(cx), Some(open_ids[0]));
    r.press(cx, "end");
    assert_eq!(r.selected(cx), open_ids.last().copied());
    r.press(cx, "home");
    assert_eq!(r.selected(cx), Some(open_ids[0]));
    // Right crosses into the rows: their first shown row's first card.
    r.press(cx, "right");
    let first_row = cx.read(|cx| {
        r.board
            .read(cx)
            .store()
            .rows()
            .iter()
            .find(|row| !row.cards.is_empty())
            .map(|row| row.cards[0].id)
    });
    assert_eq!(r.selected(cx), first_row);
    assert!(r.cards_focused(cx), "the keyboard stays on the region");
}

#[gpui::test]
fn the_arrows_move_nothing_unless_the_region_itself_has_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    // The board's root has the keyboard (as when the board opens): nothing moves.
    r.press(cx, "down");
    assert_eq!(r.selected(cx), None);
    // The Done lane's toggle, inside the region, has it: nothing moves either.
    r.click(cx, ids::BOARD_SHOW_DONE);
    let first = r.open_ids(cx)[0];
    r.click(cx, ids::card(first));
    assert!(
        r.cards_focused(cx),
        "a click on a card gives the region the keyboard"
    );
    // Inside the region the tag filter comes first, then the toggle.
    r.press(cx, "tab");
    assert_eq!(r.snapshot(cx, ids::TAG_FILTER_BUTTON).focused(), Some(true));
    r.press(cx, "tab");
    assert_eq!(r.snapshot(cx, ids::BOARD_DONE_TOGGLE).focused(), Some(true));
    assert!(!r.cards_focused(cx));
    r.press(cx, "down");
    assert_eq!(r.selected(cx), Some(first));
}

#[gpui::test]
fn enter_dispatches_a_ready_card_and_claims_a_claimable_one(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    // 16 is its row's ready card (`Dispatch ↵`).
    r.click(cx, ids::card(16));
    r.mock.clear_log();
    r.press(cx, "enter");
    assert!(
        r.actions()
            .iter()
            .any(|a| matches!(a, Action::DispatchApply { task_id: 16, .. })),
        "{:?}",
        r.actions()
    );
    // 20 shows Claim.
    r.click(cx, ids::card(20));
    r.mock.clear_log();
    r.press(cx, "enter");
    assert!(
        r.actions()
            .iter()
            .any(|a| matches!(a, Action::TaskClaim { id: 20, .. })),
        "{:?}",
        r.actions()
    );
}

#[gpui::test]
fn a_held_enter_does_nothing(cx: &mut TestAppContext) {
    use gpui::{KeyDownEvent, Keystroke, PlatformInput};
    let r = open(cx, View::Board);
    r.click(cx, ids::card(20));
    r.mock.clear_log();
    r.win(cx, |w, cx| {
        w.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
                is_held: true,
                prefer_character_input: false,
            }),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(r.actions().is_empty(), "{:?}", r.actions());
}

#[gpui::test]
fn shift_f10_opens_the_menu_and_escape_gives_the_cards_the_keyboard_back(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(20));
    r.press(cx, "shift-f10");
    assert_eq!(r.menu_open(cx), Some(20));
    // The menu's own Left and Right never move the selection behind it.
    r.press(cx, "right");
    assert_eq!(r.selected(cx), Some(20));
    r.press(cx, "escape");
    assert_eq!(r.menu_open(cx), None);
    assert!(r.cards_focused(cx));
}

#[gpui::test]
fn a_done_card_opens_no_menu(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::BOARD_SHOW_DONE);
    let done = cx.read(|cx| {
        r.board
            .read(cx)
            .store()
            .done_lane()
            .and_then(|l| l.cards.first().map(|c| c.id))
    });
    let Some(done) = done else {
        panic!("the scenario has a done task");
    };
    r.click(cx, ids::card(done));
    assert_eq!(r.selected(cx), Some(done));
    r.press(cx, "d");
    assert_eq!(r.menu_open(cx), None, "no caret, no menu");
    r.press(cx, "shift-f10");
    assert_eq!(r.menu_open(cx), None);
    assert!(r.cards_focused(cx), "the keyboard stays");
}

#[gpui::test]
fn a_card_selected_from_the_keyboard_is_scrolled_into_view(cx: &mut TestAppContext) {
    let r = super::tests::open_sized(cx, View::Board, StateFile::memory(), 420.0);
    r.focus_cards(cx);
    r.press(cx, "down");
    r.press(cx, "right");
    assert_eq!(
        cx.read(|cx| r.board.read(cx).rows_scroll_offset()),
        0.0,
        "the first row shows"
    );
    // Down through the rows to the last one with cards.
    for _ in 0..12 {
        r.press(cx, "down");
    }
    let last_row = cx.read(|cx| {
        r.board
            .read(cx)
            .store()
            .rows()
            .iter()
            .rev()
            .find(|row| !row.cards.is_empty())
            .map(|row| row.cards.iter().map(|c| c.id).collect::<Vec<_>>())
            .unwrap_or_default()
    });
    assert!(
        last_row.contains(&r.selected(cx).unwrap()),
        "on the last row"
    );
    assert!(
        cx.read(|cx| r.board.read(cx).rows_scroll_offset()) < 0.0,
        "the rows scrolled to show it"
    );
}

#[gpui::test]
fn a_press_on_a_card_gives_the_cards_the_keyboard_so_escape_cancels_its_drag(
    cx: &mut TestAppContext,
) {
    let r = open(cx, View::Focus);
    r.click(cx, ids::view_button("board"));
    assert!(!r.cards_focused(cx));
    r.lift(cx, 19);
    assert!(
        r.cards_focused(cx),
        "the press gave the region the keyboard"
    );
    r.press(cx, "escape");
    assert!(
        cx.read(|cx| r.board.read(cx).store().drag().is_none()),
        "Escape cancelled the drag"
    );
}
