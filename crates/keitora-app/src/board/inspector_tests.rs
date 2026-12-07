//! The task inspector beside the board, on the mock's `normal` board.

use crate::board::inspector_rows::EMPTY;
use gpui::TestAppContext;
use keitora_surfaces::tasks::TaskUpdatePatch;

use super::tests::{open, open_with_state, Rig};
use crate::focus::View;
use crate::ids;
use crate::state_file::tests::TempDir;
use crate::state_file::StateFile;

impl Rig {
    fn shows(&self, cx: &mut TestAppContext, text: &str) -> bool {
        self.texts(cx).iter().any(|t| t == text)
    }

    fn collapsed(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| self.board.read(cx).inspector().read(cx).collapsed())
    }

    fn inspected(&self, cx: &mut TestAppContext) -> Option<i64> {
        cx.read(|cx| {
            self.board
                .read(cx)
                .inspector()
                .read(cx)
                .detail()
                .map(|d| d.task.id)
        })
    }

    fn panel_width(&self, cx: &mut TestAppContext) -> f32 {
        self.win(cx, |w, _| {
            use gpui_kit::test::TestWindowExt as _;
            f32::from(w.find(ids::INSPECTOR).bounds().size.width)
        })
    }
}

#[gpui::test]
fn with_nothing_selected_the_panel_asks_for_a_task(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    assert!(r.exists(cx, ids::INSPECTOR_EMPTY));
    assert!(r.shows(cx, EMPTY));
    assert_eq!(r.panel_width(cx), 312.);
}

#[gpui::test]
fn a_selected_task_shows_its_sections(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(21));
    assert_eq!(r.inspected(cx), Some(21));
    let texts = r.texts(cx);
    for t in [
        "#21",
        "High",
        "Ship the level-load hotfix",
        "Status",
        "open · unassigned",
        "Tags",
        "bug",
        "Dependencies",
        "Crash on level load",
        "Add the MyGameEditor target",
        "Description",
        "Land the fix behind the crash on level load.\nCheck the save slots after.",
        "Activity",
        "created",
        "Ship the level-load hotfix",
    ] {
        assert!(texts.iter().any(|x| x == t), "{t:?} in {texts:?}");
    }
    // #18 still blocks it; #9 (behind #18) is done.
    for id in [18, 9] {
        assert!(r.exists(cx, ids::inspector_dep(id, 0)), "{id}");
    }
    assert!(texts.iter().any(|t| t == "✓") && texts.iter().any(|t| t == "•"));
    // No branch on #21.
    assert!(!texts.iter().any(|t| t == "Branch"));
}

#[gpui::test]
fn sections_only_show_when_the_task_has_them(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(12));
    let texts = r.texts(cx);
    for t in [
        "Branch",
        "perf/asset-cooker",
        "active · @main",
        "updated",
        "priority",
    ] {
        assert!(texts.iter().any(|x| x == t), "{t:?} in {texts:?}");
    }
    assert!(!texts
        .iter()
        .any(|t| t == "Dependencies" || t == "Description"));
    r.click(cx, ids::card(22));
    let texts = r.texts(cx);
    for t in ["Tags", "Dependencies", "Branch", "Description", "Activity"] {
        assert!(!texts.iter().any(|x| x == t), "{t} on #22");
    }
}

#[gpui::test]
fn the_detail_is_read_again_on_each_board_read(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(22));
    let reads = r.mock.task_gets();
    // A write elsewhere (the CLI, another worktree) moves the board: the panel follows,
    // even when the board itself looks the same.
    futures::executor::block_on(r.mock.keitora().tasks.task_update(
        22,
        TaskUpdatePatch {
            title: Some("Sketch the photo mode".into()),
            ..Default::default()
        },
    ))
    .unwrap();
    cx.run_until_parked();
    assert!(r.mock.task_gets() > reads);
    assert!(r.shows(cx, "updated"), "the new activity row");
}

#[gpui::test]
fn the_previous_task_stays_until_the_next_one_lands(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(21));
    r.mock.hold_task_gets();
    r.click(cx, ids::card(12));
    assert_eq!(r.inspected(cx), Some(21));
    assert!(r.shows(cx, "Ship the level-load hotfix"));
    r.mock.release_task_gets();
    cx.run_until_parked();
    assert_eq!(r.inspected(cx), Some(12));
}

#[gpui::test]
fn a_late_read_for_another_task_is_dropped(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.hold_task_gets();
    r.click(cx, ids::card(21));
    r.click(cx, ids::card(12));
    r.mock.release_task_gets();
    cx.run_until_parked();
    // Both reads landed; only #12's is shown.
    assert_eq!(r.inspected(cx), Some(12));
}

#[gpui::test]
fn a_failed_read_shows_in_the_panel_not_the_header(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.fail_next_task_get();
    r.click(cx, ids::card(21));
    assert!(r.exists(cx, ids::INSPECTOR_EMPTY));
    assert!(r.shows(cx, "injected failure: TaskGet"));
    assert!(!r.exists(cx, ids::BOARD_ERROR));
    // The next read clears it.
    r.click(cx, ids::card(12));
    assert!(!r.shows(cx, "injected failure: TaskGet"));
}

#[gpui::test]
fn collapse_is_a_preference_a_selection_overrides(cx: &mut TestAppContext) {
    let dir = TempDir::new("inspector-pref");
    let state = StateFile::at(dir.file());
    let r = open_with_state(cx, View::Board, state.clone());
    assert!(!r.collapsed(cx));
    r.click(cx, ids::INSPECTOR_TOGGLE);
    assert!(r.collapsed(cx));
    assert_eq!(r.panel_width(cx), 36.);
    assert!(r.shows(cx, "Inspector"));
    assert!(state.load_inspector_collapsed(), "saved");
    // A selection opens it without touching the preference.
    r.click(cx, ids::card(21));
    assert!(!r.collapsed(cx));
    assert_eq!(r.panel_width(cx), 312.);
    assert!(state.load_inspector_collapsed());
    // Deleting the selection elsewhere puts the preference back.
    futures::executor::block_on(r.mock.keitora().tasks.task_delete(21)).unwrap();
    cx.run_until_parked();
    assert!(r.collapsed(cx));
    // The toggle while a task is selected sets both.
    r.click(cx, ids::card(22));
    r.click(cx, ids::INSPECTOR_TOGGLE);
    assert!(r.collapsed(cx));
    assert!(state.load_inspector_collapsed());
    r.click(cx, ids::INSPECTOR_TOGGLE);
    assert!(!r.collapsed(cx));
    assert!(!state.load_inspector_collapsed());
}

#[gpui::test]
fn a_saved_collapse_is_how_the_board_opens(cx: &mut TestAppContext) {
    let dir = TempDir::new("inspector-saved");
    let state = StateFile::at(dir.file());
    state.save_inspector_collapsed(true).unwrap();
    let r = open_with_state(cx, View::Board, state);
    assert!(r.collapsed(cx));
}

// ── Actions ──────────────────────────────────────────────────────────────────

use keitora_demo::{Action, ActionKind};

impl Rig {
    fn status_shown(&self, cx: &mut TestAppContext, line: &str) -> bool {
        self.shows(cx, line)
    }
}

#[gpui::test]
fn claim_then_done_on_an_open_task(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(18));
    assert!(r.exists(cx, ids::INSPECTOR_CLAIM));
    assert!(!r.exists(cx, ids::INSPECTOR_DONE));
    r.mock.clear_log();
    r.click(cx, ids::INSPECTOR_CLAIM);
    assert_eq!(
        r.actions(),
        [Action::TaskClaim {
            id: 18,
            actor: "main".into()
        }]
    );
    assert!(r.status_shown(cx, "active · @main"));
    assert!(!r.exists(cx, ids::INSPECTOR_CLAIM));
    assert!(r.exists(cx, ids::INSPECTOR_UNCLAIM));
    r.click(cx, ids::INSPECTOR_DONE);
    assert_eq!(
        r.actions().last(),
        Some(&Action::TaskDone {
            id: 18,
            actor: "main".into()
        })
    );
    assert!(r.status_shown(cx, "done · @main"));
    assert!(r.shows(cx, "status_changed"));
}

#[gpui::test]
fn unclaim_gives_back_the_actor_s_task(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(12));
    r.mock.clear_log();
    r.click(cx, ids::INSPECTOR_UNCLAIM);
    assert_eq!(
        r.actions(),
        [Action::TaskUnclaim {
            id: 12,
            actor: "main".into()
        }]
    );
    assert!(r.status_shown(cx, "open · unassigned"));
}

#[gpui::test]
fn the_footer_offers_only_what_applies(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    // Blocked: no Claim. Another worktree's active task: no Done or Unclaim.
    for id in [21, 14] {
        r.click(cx, ids::card(id));
        for btn in [
            ids::INSPECTOR_CLAIM,
            ids::INSPECTOR_DONE,
            ids::INSPECTOR_UNCLAIM,
        ] {
            assert!(!r.exists(cx, btn), "#{id}: {btn}");
        }
        assert!(r.exists(cx, ids::INSPECTOR_DELETE), "#{id}");
    }
}

#[gpui::test]
fn delete_takes_two_clicks_and_clears_the_selection(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(22));
    r.mock.clear_log();
    r.click(cx, ids::INSPECTOR_DELETE);
    assert!(r.exists(cx, ids::INSPECTOR_CONFIRM_DELETE));
    assert!(r.shows(cx, "Confirm delete?"));
    r.click(cx, ids::INSPECTOR_CANCEL_DELETE);
    assert!(r.exists(cx, ids::INSPECTOR_DELETE));
    assert_eq!(r.actions(), []);
    // Primed, then another task: the next one starts unprimed.
    r.click(cx, ids::INSPECTOR_DELETE);
    r.click(cx, ids::card(20));
    assert!(r.exists(cx, ids::INSPECTOR_DELETE));
    assert!(!r.exists(cx, ids::INSPECTOR_CONFIRM_DELETE));
    r.click(cx, ids::card(22));
    r.click(cx, ids::INSPECTOR_DELETE);
    r.click(cx, ids::INSPECTOR_CONFIRM_DELETE);
    assert_eq!(r.actions(), [Action::TaskDelete { id: 22 }]);
    assert!(!r.exists(cx, ids::card(22)));
    assert!(r.exists(cx, ids::INSPECTOR_EMPTY));
    assert_eq!(cx.read(|cx| r.board.read(cx).store().selected()), None);
}

#[gpui::test]
fn a_refused_delete_keeps_the_task_with_the_reason(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(18));
    r.click(cx, ids::INSPECTOR_DELETE);
    r.click(cx, ids::INSPECTOR_CONFIRM_DELETE);
    assert!(r.shows(cx, "task 18 is depended on by [21]"));
    assert!(r.exists(cx, ids::INSPECTOR_DELETE), "the confirm resets");
    assert_eq!(cx.read(|cx| r.board.read(cx).store().selected()), Some(18));
    assert!(!r.exists(cx, ids::BOARD_ERROR));
}

#[gpui::test]
fn a_failed_action_shows_in_the_panel_until_the_next_read(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(12));
    r.mock.fail_next(ActionKind::TaskUnclaim);
    r.click(cx, ids::INSPECTOR_UNCLAIM);
    assert!(r.exists(cx, ids::INSPECTOR_ERROR));
    assert!(r.shows(cx, "injected failure: TaskUnclaim"));
    assert!(!r.exists(cx, ids::BOARD_ERROR));
    // A retry that works clears it.
    r.click(cx, ids::INSPECTOR_UNCLAIM);
    assert!(!r.exists(cx, ids::INSPECTOR_ERROR));
}

#[gpui::test]
fn the_panel_s_claim_is_the_board_s_claim(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(18));
    r.mock
        .delay(ActionKind::TaskClaim, std::time::Duration::from_secs(1));
    r.mock.clear_log();
    // A second click while the first claim is in flight sends nothing.
    r.click(cx, ids::INSPECTOR_CLAIM);
    r.click(cx, ids::INSPECTOR_CLAIM);
    r.timer.advance(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(
        r.actions(),
        [Action::TaskClaim {
            id: 18,
            actor: "main".into()
        }]
    );
    assert!(r.status_shown(cx, "active · @main"));
    // A failure shows in the board's error line, as a card's claim's does.
    r.click(cx, ids::card(20));
    r.mock.fail_next(ActionKind::TaskClaim);
    r.click(cx, ids::INSPECTOR_CLAIM);
    r.timer.advance(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(r.exists(cx, ids::BOARD_ERROR));
    assert!(!r.exists(cx, ids::INSPECTOR_ERROR));
}

#[gpui::test]
fn the_board_keeps_the_keyboard_after_an_inspector_click(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(20));
    r.click(cx, ids::INSPECTOR_DELETE);
    r.click(cx, ids::INSPECTOR_CANCEL_DELETE);
    r.press(cx, "d");
    assert_eq!(
        r.menu_open(cx),
        Some(20),
        "d opens the selected card's menu"
    );
}

#[gpui::test]
fn a_task_still_loading_offers_no_actions(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(21));
    r.mock.hold_task_gets();
    r.click(cx, ids::card(18));
    // #21 still shows, but its buttons would act on #18: none are offered.
    assert!(r.shows(cx, "Ship the level-load hotfix"));
    for btn in [
        ids::INSPECTOR_CLAIM,
        ids::INSPECTOR_EDIT,
        ids::INSPECTOR_DELETE,
    ] {
        assert!(!r.exists(cx, btn), "{btn}");
    }
    r.mock.release_task_gets();
    cx.run_until_parked();
    assert!(r.exists(cx, ids::INSPECTOR_CLAIM));
}

#[gpui::test]
fn a_late_delete_leaves_a_newer_selection_alone(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock
        .delay(ActionKind::TaskDelete, std::time::Duration::from_secs(1));
    r.click(cx, ids::card(22));
    r.click(cx, ids::INSPECTOR_DELETE);
    r.click(cx, ids::INSPECTOR_CONFIRM_DELETE);
    // One click, one delete: the confirm is gone at once.
    assert!(!r.exists(cx, ids::INSPECTOR_CONFIRM_DELETE));
    r.click(cx, ids::card(20));
    r.timer.advance(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| r.board.read(cx).store().selected()), Some(20));
    assert!(!r.exists(cx, ids::card(22)));
    assert_eq!(
        r.actions()
            .iter()
            .filter(|a| matches!(a, Action::TaskDelete { .. }))
            .count(),
        1
    );
}
