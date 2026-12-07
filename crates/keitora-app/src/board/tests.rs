//! Headless tests for the board in the focus shell, on the mock backend's `normal`
//! scenario: the view switch, the lanes and the four card cases from the fixture,
//! selection, Claim and Release round-trips, the ready card's dispatch and its fly-in,
//! show done, a rail click going back to Focus, a project switch, the row render counts,
//! and that no pane takes the keyboard in board view.

use std::sync::Arc;

use gpui::{AnyWindowHandle, Bounds, Point, TestAppContext, WindowBounds, WindowOptions};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{px, size, AppContext, Entity, Window};
use keitora_demo::{Action, Demo};
use keitora_surfaces::clock::FixedClock;
use keitora_surfaces::tasks::TaskStatus;
use keitora_surfaces::DaemonState;
use keitora_surfaces::ManualTimer;
use keitora_terminal::source::mock::MockSource;
use keitora_terminal::themes::theme_or_default;

use super::BoardView;
use crate::focus::metrics::MetricsSource;
use crate::focus::{FocusOptions, FocusShell, Terminals, View};
use crate::ids;
use crate::model::AppModel;
use crate::rail::{RailOptions, RailView};
use crate::state_file::tests::TempDir;
use crate::state_file::StateFile;
use crate::store::Update;

pub(super) struct Rig {
    pub handle: AnyWindowHandle,
    pub shell: Entity<FocusShell>,
    pub board: Entity<BoardView>,
    pub rail: Entity<RailView>,
    pub model: Entity<AppModel>,
    pub mock: Demo,
    /// What the mock's delays wait on.
    pub timer: Arc<ManualTimer>,
    _clip: TempDir,
}

pub(super) fn open_with_state(cx: &mut TestAppContext, view: View, state: StateFile) -> Rig {
    open_with(cx, view, state)
}

fn open_with(cx: &mut TestAppContext, view: View, state: StateFile) -> Rig {
    open_sized(cx, view, state, 800.)
}

/// The board in a 1600-wide window `height` tall (the inspector takes 312 of it), built
/// when the shell starts in Focus and hasn't built it yet.
pub(super) fn open_sized(
    cx: &mut TestAppContext,
    view: View,
    state: StateFile,
    height: f32,
) -> Rig {
    let s = open_shell(cx, view, state, height);
    let board = cx.update(|cx| s.shell.update(cx, |s, cx| s.ensure_board(cx)));
    cx.run_until_parked();
    Rig {
        handle: s.handle,
        shell: s.shell,
        board,
        rail: s.rail,
        model: s.model,
        mock: s.mock,
        timer: s.timer,
        _clip: s.clip,
    }
}

/// The shell as it starts, nothing built on its behalf.
pub(super) struct Shell {
    pub handle: AnyWindowHandle,
    pub shell: Entity<FocusShell>,
    pub rail: Entity<RailView>,
    pub model: Entity<AppModel>,
    pub mock: Demo,
    pub timer: Arc<ManualTimer>,
    clip: TempDir,
}

/// The focus shell in `view`, in a 1280-wide window `height` tall.
pub(super) fn open_shell(
    cx: &mut TestAppContext,
    view: View,
    state: StateFile,
    height: f32,
) -> Shell {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::rail::bind_keys(cx);
        crate::focus::bind_keys(cx);
    });
    // A pane opened from the board reaches the mock's shell through stream
    // threads, which wake the executor from outside it.
    cx.executor().allow_parking();
    let timer = Arc::new(ManualTimer::new());
    let mock = Demo::named("normal", timer.clone()).unwrap();
    // The mock's script driver runs on the test executor, stepping on the manual clock.
    let driver: Arc<dyn keitora_surfaces::Timer> = timer.clone();
    cx.background_executor.spawn(mock.scripts(driver)).detach();
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let overlay_clock: Arc<dyn keitora_surfaces::clock::Clock> = clock.clone();
    let rail_keitora = mock.keitora();
    let focus_keitora = mock.keitora();
    let overlay_keitora = mock.keitora();
    let updater: Arc<dyn keitora_surfaces::Updates> = Arc::new(mock.clone());
    let opts = RailOptions::in_memory(false);
    let clip = TempDir::new("board-clip");
    let clip_dir = clip.0.join("clip");
    let model =
        cx.update(|cx| cx.new(|cx| AppModel::new(rail_keitora, opts.store(clock), &opts, cx)));
    let rail_model = model.clone();
    let shell_model = model.clone();
    let (handle, shell) = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(1600.), px(height)),
                })),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let rail = cx.new(|cx| {
                    let mut rail = RailView::new(rail_model, cx);
                    rail.attach(window, cx);
                    rail
                });
                let focus = FocusOptions {
                    terminals: Terminals::Mock(MockSource::new()),
                    theme: theme_or_default("dark"),
                    theme_pinned: false,
                    font_size: 13.0,
                    metrics: MetricsSource::Fixed { advance_ratio: 0.6 },
                    state,
                    send_f6: false,
                    clip_dir,
                    links: crate::focus::links::LinkOpeners::recording(),
                    keitora: focus_keitora,
                    view,
                    present: crate::present::PresentMode::Vsync,
                    os_notifications: false,
                };
                crate::toast::host(window, cx);
                crate::updates::init(updater, cx);
                crate::pane_overlay_store::init(overlay_keitora, overlay_clock, cx);
                cx.new(|cx| FocusShell::new(shell_model, rail, focus, window, cx))
            },
        )
        .unwrap()
    });
    let rail = cx.read(|cx| shell.read(cx).rail().clone());
    cx.run_until_parked();
    Shell {
        handle,
        shell,
        rail,
        model,
        mock,
        timer,
        clip,
    }
}

impl Shell {
    fn board(&self, cx: &mut TestAppContext) -> Option<Entity<BoardView>> {
        cx.read(|cx| self.shell.read(cx).board().cloned())
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        cx.update_window(self.handle, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx)
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn exists(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> bool {
        let id = id.into();
        cx.update_window(self.handle, |_, w, cx| {
            w.render_frame(cx);
            w.try_find(id).is_some()
        })
        .unwrap()
    }
}

#[gpui::test]
fn the_focus_view_starts_without_a_board(cx: &mut TestAppContext) {
    let s = open_shell(cx, View::Focus, StateFile::memory(), 800.);
    assert!(s.exists(cx, ids::STAGE));
    assert!(s.board(cx).is_none(), "focus view never pays for the board");
    assert_eq!(s.mock.board_snapshot_reads(), 0);
}

#[gpui::test]
fn the_first_switch_builds_the_board_and_shows_it_loaded(cx: &mut TestAppContext) {
    let s = open_shell(cx, View::Focus, StateFile::memory(), 800.);
    s.click(cx, ids::view_button("board"));
    let board = s.board(cx).expect("the switch builds the board");
    assert!(cx.read(|cx| board.read(cx).loaded()));
    assert!(s.exists(cx, ids::BOARD));
    assert!(s.mock.board_snapshot_reads() > 0);
    // Back and forth keeps the one board.
    s.click(cx, ids::view_button("focus"));
    assert!(s.exists(cx, ids::STAGE));
    s.click(cx, ids::view_button("board"));
    assert_eq!(s.board(cx), Some(board));
    assert!(s.exists(cx, ids::BOARD));
}

#[gpui::test]
fn the_board_view_builds_the_board_at_start(cx: &mut TestAppContext) {
    let s = open_shell(cx, View::Board, StateFile::memory(), 800.);
    let board = s.board(cx).expect("--view board starts on the board");
    assert!(cx.read(|cx| board.read(cx).loaded()));
    assert!(s.exists(cx, ids::BOARD));
}

pub(super) fn open(cx: &mut TestAppContext, view: View) -> Rig {
    open_with(cx, view, StateFile::memory())
}

impl Rig {
    pub(super) fn win<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R,
    ) -> R {
        cx.update_window(self.handle, |_, window, cx| f(window, cx))
            .unwrap()
    }

    pub(super) fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.click(id, cx)
        });
        cx.run_until_parked();
    }

    pub(super) fn exists(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> bool {
        let id = id.into();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.try_find(id).is_some()
        })
    }

    pub(super) fn texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_string())
                .collect()
        })
    }

    pub(super) fn view(&self, cx: &mut TestAppContext) -> View {
        cx.read(|cx| self.shell.read(cx).view(cx))
    }

    pub(super) fn row_ids(&self, cx: &mut TestAppContext, key: &str) -> Vec<i64> {
        cx.read(|cx| {
            let s = self.board.read(cx).store();
            s.row(key).unwrap().cards.iter().map(|c| c.id).collect()
        })
    }

    pub(super) fn open_ids(&self, cx: &mut TestAppContext) -> Vec<i64> {
        cx.read(|cx| {
            let s = self.board.read(cx).store();
            s.open_lane().unwrap().cards.iter().map(|c| c.id).collect()
        })
    }

    pub(super) fn status(&self, cx: &mut TestAppContext, id: i64) -> TaskStatus {
        cx.read(|cx| self.board.read(cx).store().task(id).unwrap().status)
    }

    pub(super) fn row_renders(&self, cx: &mut TestAppContext) -> Vec<(String, u64)> {
        cx.read(|cx| {
            let b = self.board.read(cx);
            b.store()
                .rows()
                .iter()
                .map(|r| {
                    let n = b.row(&r.key).unwrap().read(cx).renders();
                    (r.key.to_string(), n)
                })
                .collect()
        })
    }

    pub(super) fn open_renders(&self, cx: &mut TestAppContext) -> u64 {
        cx.read(|cx| self.board.read(cx).open_lane().read(cx).renders())
    }

    /// A plain frame: only dirty views render (no refresh).
    pub(super) fn draw(&self, cx: &mut TestAppContext) {
        self.win(cx, |w, cx| {
            w.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }

    pub(super) fn pane_focused(&self, cx: &mut TestAppContext) -> bool {
        let lanes = cx.read(|cx| self.shell.read(cx).lanes());
        let handles: Vec<_> = cx.read(|cx| {
            lanes
                .iter()
                .filter_map(|l| self.shell.read(cx).pane(l))
                .map(|p| p.read(cx).focus_handle().clone())
                .collect()
        });
        self.win(cx, |w, _| handles.iter().any(|h| h.is_focused(w)))
    }
}

#[gpui::test]
fn the_switch_shows_the_board_and_back(cx: &mut TestAppContext) {
    let r = open(cx, View::Focus);
    assert!(r.exists(cx, ids::STAGE));
    assert!(!r.exists(cx, ids::BOARD));
    let reads = r.mock.board_snapshot_reads();
    r.click(cx, ids::view_button("board"));
    assert_eq!(r.view(cx), View::Board);
    assert!(r.exists(cx, ids::BOARD));
    assert!(!r.exists(cx, ids::STAGE));
    assert!(
        r.mock.board_snapshot_reads() > reads,
        "entering the board reads it"
    );
    assert!(cx.read(|cx| r.board.read(cx).loaded()));
    // The grid takes the board's place, and Focus comes back from it.
    r.click(cx, ids::view_button("grid"));
    assert_eq!(r.view(cx), View::Grid);
    assert!(!r.exists(cx, ids::BOARD));
    assert!(r.exists(cx, ids::GRID));
    r.click(cx, ids::view_button("focus"));
    assert_eq!(r.view(cx), View::Focus);
    assert!(r.exists(cx, ids::STAGE));
    assert!(cx.read(|cx| r.shell.read(cx).visible_pane().is_some()));
}

#[gpui::test]
fn the_lanes_and_the_four_card_cases_come_from_the_fixture(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    assert!(cx.read(|cx| r.board.read(cx).loaded()));
    let keys: Vec<String> = cx.read(|cx| {
        let s = r.board.read(cx).store();
        s.rows().iter().map(|r| r.key.to_string()).collect()
    });
    assert_eq!(keys, ["main", "alpha", "bravo", "charlie"]);
    // Active first in a row, then the rest in order.
    assert_eq!(r.row_ids(cx, "main"), [12, 15]);
    assert_eq!(r.row_ids(cx, "bravo"), [16, 24]);
    assert_eq!(r.open_ids(cx), [18, 19, 20, 21, 22]);
    for key in ["main", "alpha", "bravo", "charlie"] {
        assert!(r.exists(cx, ids::board_row(key)), "{key}");
    }
    // Queued on a busy row; front reserved on an idle row (ready); sent; active.
    assert!(r.exists(cx, ids::card_badge(15, "queued")));
    assert!(r.exists(cx, ids::card_dispatch(16)));
    assert!(r.exists(cx, ids::card_badge(24, "queued")));
    assert!(r.exists(cx, ids::card_badge(17, "sent")));
    assert!(r.exists(cx, ids::card(12)));
    for badge in ["queued", "sent"] {
        assert!(!r.exists(cx, ids::card_badge(12, badge)));
    }
    assert!(!r.exists(cx, ids::card_dispatch(12)));
    // Blocked, the tag overflow, Claim on the Open lane, Release on reserved cards.
    let texts = r.texts(cx);
    for want in [
        "blocked by #18",
        "+2 more",
        "Open unassigned · drag to a worktree",
        "Dispatch ↵",
        "sent ✓",
    ] {
        assert!(texts.contains(&want.to_string()), "{want}: {texts:?}");
    }
    assert!(r.exists(cx, ids::card_claim(20)));
    assert!(
        !r.exists(cx, ids::card_claim(21)),
        "a blocked card has no Claim"
    );
    assert!(
        !r.exists(cx, ids::card_release(24)),
        "Release shows on hover"
    );
    r.hover(cx, ids::card(24));
    assert!(r.exists(cx, ids::card_release(24)));
    // Done is hidden until show done; the empty offline row is dimmed.
    assert!(!r.exists(cx, ids::board_lane("done")));
    assert!(cx.read(|cx| r
        .board
        .read(cx)
        .store()
        .row("charlie")
        .unwrap()
        .empty_offline));
    assert!(!r.exists(cx, ids::card(9)));
}

#[gpui::test]
fn a_click_selects_one_card(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card(20));
    let sel = |cx: &mut TestAppContext| cx.read(|cx| r.board.read(cx).store().selected());
    assert_eq!(sel(cx), Some(20));
    assert!(
        cx.read(|cx| r.board.read(cx).store().open_lane().unwrap().cards[2]
            .flags
            .selected)
    );
    r.click(cx, ids::card(15));
    assert_eq!(sel(cx), Some(15));
    let main = cx.read(|cx| {
        let b = r.board.read(cx);
        b.row("main").unwrap().read(cx).props().clone()
    });
    assert!(main.cards.iter().any(|c| c.id == 15 && c.flags.selected));
    assert!(
        cx.read(|cx| !r.board.read(cx).store().open_lane().unwrap().cards[2]
            .flags
            .selected)
    );
}

#[gpui::test]
fn claim_and_release_round_trip(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    // The rail's selected worktree (main) is the actor.
    r.click(cx, ids::card_claim(20));
    let log: Vec<Action> = r.mock.action_log().into_iter().map(|a| a.action).collect();
    assert_eq!(
        log,
        [Action::TaskClaim {
            id: 20,
            actor: "main".into()
        }]
    );
    assert!(r.row_ids(cx, "main").contains(&20));
    assert_eq!(r.status(cx, 20), TaskStatus::Active);
    assert!(!r.open_ids(cx).contains(&20));
    assert_eq!(
        cx.read(|cx| r.board.read(cx).store().selected()),
        None,
        "a button doesn't select"
    );

    r.mock.clear_log();
    r.hover(cx, ids::card(24));
    r.click(cx, ids::card_release(24));
    let log: Vec<Action> = r.mock.action_log().into_iter().map(|a| a.action).collect();
    assert_eq!(log, [Action::TaskRelease { id: 24 }]);
    assert!(r.open_ids(cx).contains(&24));
    assert!(!r.row_ids(cx, "bravo").contains(&24));
}

#[gpui::test]
fn a_failed_claim_shows_the_error_inline(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.fail_next(keitora_demo::ActionKind::TaskClaim);
    r.click(cx, ids::card_claim(20));
    assert!(r.exists(cx, ids::BOARD_ERROR));
    assert!(r.open_ids(cx).contains(&20));
    // Only inline: React's `act` doesn't toast.
    assert!(cx
        .read(|cx| crate::toast::shown(cx, crate::toast::Region::Notices))
        .is_none());
    // The next action clears it.
    r.click(cx, ids::card_claim(20));
    assert!(!r.exists(cx, ids::BOARD_ERROR));
}

#[gpui::test]
fn the_ready_card_dispatches_and_flies_in_until_the_agent_claims_it(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.click(cx, ids::card_dispatch(16));
    let log: Vec<Action> = r.mock.action_log().into_iter().map(|a| a.action).collect();
    assert_eq!(
        log,
        [Action::DispatchApply {
            worktree: "bravo".into(),
            task_id: 16
        }]
    );
    assert!(r.texts(cx).contains(&"dispatched → @bravo".to_string()));
    assert!(r.exists(cx, ids::card_badge(16, "sent")));
    assert!(cx.read(|cx| r.board.read(cx).store().row("bravo").unwrap().flash));
    // The agent claims it: the fly-in and the flash end.
    r.mock.agent_claims(16).unwrap();
    cx.run_until_parked();
    assert_eq!(r.status(cx, 16), TaskStatus::Active);
    assert!(!r.texts(cx).contains(&"dispatched → @bravo".to_string()));
    assert!(cx.read(|cx| !r.board.read(cx).store().row("bravo").unwrap().flash));
}

#[gpui::test]
fn the_fly_in_ends_after_four_seconds(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::card_dispatch(16));
    assert!(cx.read(|cx| r.board.read(cx).store().fly_in().is_some()));
    cx.executor().advance_clock(super::FLY_IN_TIME);
    cx.run_until_parked();
    assert!(cx.read(|cx| r.board.read(cx).store().fly_in().is_none()));
}

#[gpui::test]
fn show_done_is_saved_and_the_done_lane_collapses(cx: &mut TestAppContext) {
    let dir = TempDir::new("board-done");
    let state = StateFile::at(dir.file());
    let r = open_with(cx, View::Board, state.clone());
    r.click(cx, ids::BOARD_SHOW_DONE);
    assert!(r.exists(cx, ids::board_lane("done")));
    assert!(r.exists(cx, ids::card_badge(9, "done")));
    assert!(r.texts(cx).contains(&"Done completed".to_string()));
    assert!(state.load_show_done());
    r.click(cx, ids::BOARD_DONE_TOGGLE);
    assert!(!r.exists(cx, ids::card(9)), "collapsed to its header");
    assert!(r.texts(cx).contains(&"Done completed".to_string()));
    r.click(cx, ids::BOARD_SHOW_DONE);
    assert!(!r.exists(cx, ids::board_lane("done")));
    assert!(!state.load_show_done());
}

#[gpui::test]
fn a_stored_show_done_opens_with_the_done_lane(cx: &mut TestAppContext) {
    let dir = TempDir::new("board-done-stored");
    let state = StateFile::at(dir.file());
    state.save_show_done(true).unwrap();
    let r = open_with(cx, View::Board, state);
    assert!(r.exists(cx, ids::board_lane("done")));
}

#[gpui::test]
fn new_opens_the_task_form(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    cx.update(|cx| cx.set_reduce_motion(true));
    r.mock.clear_log();
    r.click(cx, ids::BOARD_NEW);
    assert!(r.exists(cx, ids::TASK_FORM_SUBMIT));
    let log: Vec<Action> = r.mock.action_log().into_iter().map(|a| a.action).collect();
    assert!(log.is_empty());
}

#[gpui::test]
fn a_rail_click_in_board_view_goes_to_focus(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.click(cx, ids::lane("my-game", "alpha"));
    assert_eq!(r.view(cx), View::Focus);
    let shown = cx.read(|cx| {
        r.shell
            .read(cx)
            .visible_pane()
            .map(|p| p.read(cx).lane().to_string())
    });
    assert_eq!(shown.as_deref(), Some("my-game/alpha"));
    assert!(r.pane_focused(cx));
    assert_eq!(
        cx.read(|cx| r.board.read(cx).store().inputs().actor.clone())
            .as_deref(),
        Some("alpha"),
        "the clicked lane is the actor"
    );
}

#[gpui::test]
fn the_board_follows_a_project_switch_and_back(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    let my_game = r.open_ids(cx);
    let switch = |cx: &mut TestAppContext, key: &str| {
        let fut = r.mock.keitora().projects.set_active_project(key);
        futures::executor::block_on(fut).unwrap();
        cx.run_until_parked();
    };
    switch(cx, "proj");
    let s = cx.read(|cx| {
        let s = r.board.read(cx).store();
        (s.inputs().project.clone(), s.tasks().len(), s.loaded())
    });
    assert_eq!(s, (Some("proj-core".to_string()), 0, true));
    assert_eq!(r.view(cx), View::Board, "a switch keeps the view");
    switch(cx, "my-game");
    assert_eq!(r.open_ids(cx), my_game);
}

#[gpui::test]
fn a_task_change_rerenders_only_its_row(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    // Let the rows' one-shot drivers finish (they run on the virtual clock), then two
    // plain frames: the first may follow a refreshing one.
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    r.draw(cx);
    r.draw(cx);
    let before = r.row_renders(cx);
    let open_before = r.open_renders(cx);
    // The agent claims the sent card on alpha: one task, one row.
    r.mock.agent_claims(17).unwrap();
    cx.run_until_parked();
    r.draw(cx);
    let after = r.row_renders(cx);
    for ((key, b), (_, a)) in before.iter().zip(&after) {
        if key == "alpha" {
            assert!(a > b, "alpha re-rendered");
        } else {
            assert_eq!(a, b, "{key} neither changed nor moved");
        }
    }
    assert_eq!(r.status(cx, 17), TaskStatus::Active);
    assert_eq!(
        r.open_renders(cx),
        open_before,
        "the Open lane is untouched"
    );
    // A selection in the Open lane re-renders the lane, and no row.
    let rows = r.row_renders(cx);
    cx.update(|cx| r.board.update(cx, |b, cx| b.select(20, cx)));
    cx.run_until_parked();
    r.draw(cx);
    assert!(r.open_renders(cx) > open_before);
    assert_eq!(r.row_renders(cx), rows);
}

#[gpui::test]
fn no_pane_takes_the_keyboard_in_board_view(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    assert!(cx.read(|cx| r.shell.read(cx).visible_pane().is_none()));
    assert!(
        cx.read(|cx| r.shell.read(cx).lanes().is_empty()),
        "no pane opens"
    );
    // A focus-target change while in board view (the daemon drops) opens nothing.
    let mut daemon = cx
        .read(|cx| r.model.read(cx).store().snap.daemon.clone())
        .unwrap();
    daemon.state = DaemonState::Disconnected;
    r.model
        .update(cx, |rail, cx| rail.apply(vec![Update::Daemon(daemon)], cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| r.shell.read(cx).visible_pane().is_none()));
    assert!(!r.pane_focused(cx));
    // Focus shows the pane and gives it the keyboard; back on the board, the board
    // takes it and the pane stays alive, hidden.
    r.click(cx, ids::view_button("focus"));
    assert!(r.pane_focused(cx));
    r.click(cx, ids::view_button("board"));
    assert!(!r.pane_focused(cx));
    let board_focus = cx.read(|cx| r.board.read(cx).focus_handle().clone());
    r.win(cx, |w, _| assert!(board_focus.is_focused(w)));
    assert_eq!(cx.read(|cx| r.shell.read(cx).lanes()), ["my-game/main"]);
    assert!(cx.read(|cx| r.shell.read(cx).visible_pane().is_none()));
}

impl Rig {
    /// Move the pointer onto an element (a card shows its caret and Release then).
    pub(super) fn hover(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.hover(id, cx)
        });
        cx.run_until_parked();
    }

    pub(super) fn board_focused(&self, cx: &mut TestAppContext) -> bool {
        let focus = cx.read(|cx| self.board.read(cx).focus_handle().clone());
        self.win(cx, |w, _| focus.is_focused(w))
    }

    pub(super) fn switch_project(&self, cx: &mut TestAppContext, key: &str) {
        let fut = self.mock.keitora().projects.set_active_project(key);
        futures::executor::block_on(fut).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
fn the_caret_and_release_show_on_hover_and_keep_the_cards_size(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    let size = |cx: &mut TestAppContext, id: i64| {
        r.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(ids::card(id)).bounds().size
        })
    };
    let (open_card, reserved) = (size(cx, 20), size(cx, 24));
    assert!(!r.exists(cx, ids::card_caret(20)) && !r.exists(cx, ids::card_release(24)));
    r.hover(cx, ids::card(20));
    assert!(r.exists(cx, ids::card_caret(20)));
    assert!(!r.exists(cx, ids::card_caret(19)), "only the hovered card");
    r.hover(cx, ids::card(24));
    assert!(
        !r.exists(cx, ids::card_caret(20)),
        "it hides when the pointer leaves"
    );
    assert!(r.exists(cx, ids::card_caret(24)) && r.exists(cx, ids::card_release(24)));
    assert_eq!(size(cx, 24), reserved, "Release's space was kept");
    assert_eq!(size(cx, 20), open_card);
    // A selected card keeps its caret.
    r.board.update(cx, |b, cx| b.select(19, cx));
    assert!(r.exists(cx, ids::card_caret(19)));
}

#[gpui::test]
fn a_board_start_takes_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    assert!(r.board_focused(cx));
}

#[gpui::test]
fn the_first_projects_view_is_kept_across_a_switch(cx: &mut TestAppContext) {
    // Board from the start (`--view board`), never picked with the switch.
    let r = open(cx, View::Board);
    r.switch_project(cx, "proj");
    assert_eq!(
        r.view(cx),
        View::Board,
        "a new project starts in the view on screen"
    );
    r.click(cx, ids::view_button("focus"));
    r.switch_project(cx, "my-game");
    assert_eq!(r.view(cx), View::Board);
    assert!(
        r.board_focused(cx),
        "back on the board, the board has the keyboard"
    );
    r.switch_project(cx, "proj");
    assert_eq!(r.view(cx), View::Focus);
}

#[gpui::test]
fn the_view_is_remembered_per_project(cx: &mut TestAppContext) {
    let r = open(cx, View::Focus);
    r.click(cx, ids::view_button("board"));
    let switch = |cx: &mut TestAppContext, key: &str| {
        let fut = r.mock.keitora().projects.set_active_project(key);
        futures::executor::block_on(fut).unwrap();
        cx.run_until_parked();
    };
    switch(cx, "proj");
    r.click(cx, ids::view_button("focus"));
    switch(cx, "my-game");
    assert_eq!(r.view(cx), View::Board);
    switch(cx, "proj");
    assert_eq!(r.view(cx), View::Focus);
    // The grid is remembered like the others, and a project's entry is its own.
    r.click(cx, ids::view_button("grid"));
    switch(cx, "my-game");
    assert_eq!(r.view(cx), View::Board);
    switch(cx, "proj");
    assert_eq!(r.view(cx), View::Grid);
    switch(cx, "shared-tools");
    assert_eq!(
        r.view(cx),
        View::Grid,
        "a project seen first takes the view on screen"
    );
    r.click(cx, ids::view_button("focus"));
    switch(cx, "proj");
    assert_eq!(r.view(cx), View::Grid);
    switch(cx, "shared-tools");
    assert_eq!(r.view(cx), View::Focus);
}

// ── Accessibility ─────────────────────────────────────────────────────────────

impl Rig {
    pub(super) fn snapshot(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<gpui::ElementId>,
    ) -> gpui_kit::test::ElementSnapshot {
        let id = id.into();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(id)
        })
    }

    fn press_key(&self, cx: &mut TestAppContext, key: &str) {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.press(key, cx)
        });
        cx.run_until_parked();
    }
}

/// The board's controls say what React's do: "show done" is a checkbox, "+ New" a button,
/// the Done lane's toggle says what a press does, the tag filter is a button that says when
/// it's open, each card is a button named by its title with its buttons named, and the
/// inspector's toggle says what a press does.
#[gpui::test]
fn board_controls_have_roles_names_and_states(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open(cx, View::Board);
    let show = r.snapshot(cx, ids::BOARD_SHOW_DONE);
    assert_eq!(
        (show.role(), show.label()),
        (Some(Role::CheckBox), Some("show done"))
    );
    assert_eq!(show.checked(), Some(false));
    let new = r.snapshot(cx, ids::BOARD_NEW);
    assert_eq!((new.role(), new.label()), (Some(Role::Button), Some("New")));
    let filter = r.snapshot(cx, ids::TAG_FILTER_BUTTON);
    assert_eq!(
        (filter.role(), filter.label()),
        (Some(Role::Button), Some("Filter by tag"))
    );
    assert_eq!(filter.expanded(), Some(false));
    let toggle = r.snapshot(cx, ids::INSPECTOR_TOGGLE);
    assert_eq!(toggle.role(), Some(Role::Button));
    let expanded = toggle.expanded().unwrap();
    let want = crate::a11y::labels::inspector_toggle(!expanded);
    assert_eq!(toggle.label(), Some(want));

    // The cards region is a group named "Tasks"; each lane's cards a list; each card an
    // option of it, with its place in the lane.
    let region = r.snapshot(cx, ids::BOARD_CARDS);
    assert_eq!(
        (region.role(), region.label()),
        (Some(Role::Group), Some("Tasks"))
    );
    let id = r.open_ids(cx)[0];
    let card = r.snapshot(cx, ids::card(id));
    assert_eq!(card.role(), Some(Role::ListBoxOption));
    let title = cx.read(|cx| r.board.read(cx).store().task(id).unwrap().title.clone());
    assert_eq!(card.label(), Some(title.as_str()));
    assert_eq!(card.selected(), Some(false));

    // Show done: the checkbox reads checked, and the Done lane's toggle appears, named.
    r.click(cx, ids::BOARD_SHOW_DONE);
    assert_eq!(r.snapshot(cx, ids::BOARD_SHOW_DONE).checked(), Some(true));
    let done = r.snapshot(cx, ids::BOARD_DONE_TOGGLE);
    assert_eq!(done.role(), Some(Role::Button));
    let collapsed = !done.expanded().unwrap();
    assert_eq!(
        done.label(),
        Some(crate::a11y::labels::lane_collapse(collapsed))
    );
}

/// Every button on the board is named (a card's Claim, Release and Dispatch by their text).
#[gpui::test]
fn card_buttons_are_named(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    use gpui_kit::Role;
    let r = open(cx, View::Board);
    let names: Vec<String> = r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.find_all_by_role(Role::Button)
            .iter()
            .filter_map(|e| e.label().map(str::to_string))
            .collect()
    });
    assert!(names.iter().any(|n| n == "Claim"), "{names:?}");
    assert!(
        !names.iter().any(|n| n.is_empty()),
        "every button is named: {names:?}"
    );
}

/// From the board, Tab reaches its header's stops ("show done", then "+ New"), the cards
/// region, the Open lane's tag filter and the Done lane's toggle (both inside the region),
/// then the inspector's toggle, in reading order (the board's agreed order).
#[gpui::test]
fn tab_reaches_the_board_controls_in_order(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    // The Done lane (and its toggle) shows with "show done" on.
    r.click(cx, ids::BOARD_SHOW_DONE);
    let order = [
        ids::BOARD_SHOW_DONE,
        ids::BOARD_NEW,
        ids::BOARD_CARDS,
        ids::TAG_FILTER_BUTTON,
        ids::BOARD_DONE_TOGGLE,
        ids::INSPECTOR_TOGGLE,
    ];
    // A snapshot reads "focused" while focus is anywhere inside it (the cards region holds
    // the tag filter and the Done toggle), so the deepest stop that has it wins.
    let focused = |cx: &mut TestAppContext| -> Option<&'static str> {
        r.win(cx, |w, cx| {
            w.render_frame(cx);
            order
                .iter()
                .rev()
                .copied()
                .find(|id| w.find(*id).focused() == Some(true))
        })
    };
    let mut seen = Vec::new();
    for _ in 0..80 {
        r.press_key(cx, "tab");
        if let Some(id) = focused(cx) {
            if seen.last() != Some(&id) {
                seen.push(id);
            }
            if seen.len() == order.len() {
                break;
            }
        }
    }
    assert_eq!(seen, order);
}

// ── Regions (F6) ─────────────────────────────────────────────────────────────

impl Rig {
    fn rail_has_keyboard(&self, cx: &mut TestAppContext) -> bool {
        let root = cx.read(|cx| self.rail.read(cx).focus_handle().clone());
        self.win(cx, |w, cx| root.contains_focused(w, cx))
    }
}

/// From the board, Shift+F6 goes to the rail; from the rail, F6 comes back to the board.
#[gpui::test]
fn f6_moves_between_the_board_and_the_rail(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    assert!(r.board_focused(cx));
    r.press_key(cx, "shift-f6");
    assert!(r.rail_has_keyboard(cx), "shift-f6: to the rail");
    r.press_key(cx, "f6");
    assert!(r.board_focused(cx), "f6: back to the board");
}

/// Shift+F6 out of an open "Dispatch to…" menu closes it and goes to the rail.
#[gpui::test]
fn f6_closes_the_dispatch_menu(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.hover(cx, ids::card(20));
    r.click(cx, ids::card_caret(20));
    assert_eq!(r.menu_open(cx), Some(20));
    r.press_key(cx, "shift-f6");
    assert_eq!(r.menu_open(cx), None, "F6 closed it");
    assert!(r.rail_has_keyboard(cx));
    r.press_key(cx, "f6");
    assert!(r.board_focused(cx));
}

/// Shift+F6 out of the Open lane's tag filter (opened from the keyboard) closes its popover
/// and goes to the rail.
#[gpui::test]
fn f6_closes_the_tag_filter(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    let lane = cx.read(|cx| r.board.read(cx).open_lane().clone());
    let trigger = cx.read(|cx| lane.read(cx).tag_filter_focus().clone());
    r.win(cx, |w, cx| trigger.focus(w, cx));
    cx.run_until_parked();
    r.press_key(cx, "enter");
    assert!(cx.read(|cx| lane.read(cx).filter_open()), "Enter opened it");
    r.press_key(cx, "shift-f6");
    assert!(!cx.read(|cx| lane.read(cx).filter_open()), "F6 closed it");
    assert!(!r.exists(cx, ids::TAG_FILTER_SEARCH), "the popover is gone");
    assert!(r.rail_has_keyboard(cx));
}

/// The board's wrapper is the "Board" region.
#[gpui::test]
fn the_board_is_a_named_region(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    let region = r.snapshot(cx, ids::BOARD_REGION);
    assert_eq!(region.role(), Some(gpui_kit::Role::Region));
    assert_eq!(region.label(), Some("Board"));
}
