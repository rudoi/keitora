//! Headless tests for the focus view on the mock terminal source, with fixed cell
//! metrics (the test text system measures nothing): lane selection, attach and first
//! paint, the status overlays and relaunches, input gating, zoom, hidden panes, the
//! pane cap, and the cached pane under rail updates.
//!
//! Each pane reaches the mock's shell through a real byte stream, whose reader and
//! writer are OS threads: the rig allows the executor to be woken from them, and
//! every frame waits until each pane's stream has caught up with the shell
//! ([`Rig::catch_up`]).

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    point, size, AnyWindowHandle, AsyncApp, Bounds, ClipboardEntry, ClipboardItem, ClipboardString,
    ExternalPaths, FileDropEvent, Image, ImageFormat, InputEvent, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Point, ScrollDelta, ScrollEvent, TestAppContext,
    WindowBounds, WindowOptions,
};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{px, AppContext, Entity, EntityInputHandler, Window};
use keitora_demo::{Action, Demo};
use keitora_surfaces::clock::FixedClock;
use keitora_surfaces::ManualTimer;
use keitora_terminal::pane_status::{DaemonState, Status};
use keitora_terminal::source::mock::{MockCall, MockFailure, MockSource};
use keitora_terminal::source::{PaneSize, TerminalSource};
use keitora_terminal::themes::theme_or_default;

use super::isolated::{self, fakes::FakeBoot, fakes::FakeServer};
use super::metrics::{Metrics, MetricsSource};
use super::overlay::{OverlayButton, REATTACHED_PILL, SPINNER_DELAY};
use super::pane::{PaneObserver, TerminalPane};
use super::probe::{eligible_lanes, open_load_panes, typing_start, TypingProbe, Wake};
use super::{FocusOptions, FocusShell, Terminals, HUD_TIME, MAX_PANES};
use crate::ids;
use crate::model::AppModel;
use crate::rail::{RailOptions, RailView};
use crate::state_file::tests::TempDir;
use crate::state_file::StateFile;
use crate::toast::{Region, Toast, ToastKind};

/// The cell is 0.6 × the font size wide, so 13 px is 7.8 × 17.
const FIXED: MetricsSource = MetricsSource::Fixed { advance_ratio: 0.6 };

fn chord(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("cmd-{key}")
    } else {
        format!("ctrl-{key}")
    }
}

struct Rig {
    handle: AnyWindowHandle,
    shell: Entity<FocusShell>,
    rail: Entity<RailView>,
    model: Entity<AppModel>,
    mock: Demo,
    /// The mock's timer: delayed backend calls finish when it advances, and its script
    /// driver steps on it.
    timer: ManualTimer,
    term: MockSource,
    /// The mock whose shell the panes' streams talk to, when the rig knows it: the shell's
    /// own mock, or [`Rig::term`] behind a live or isolated source. Their stream threads run
    /// outside the test executor, so [`Rig::catch_up`] waits on it.
    streams: Option<MockSource>,
    clip: TempDir,
    /// The rail's and the pane overlay store's clock (fixed until a test moves it).
    clock: Arc<FixedClock>,
}

fn open_with(cx: &mut TestAppContext, scenario: &str, state: StateFile) -> Rig {
    open_source(cx, scenario, state, false)
}

/// `live` hands the mock over as a live source would come (an `Arc` the shell owns).
fn open_source(cx: &mut TestAppContext, scenario: &str, state: StateFile, live: bool) -> Rig {
    let mut r = open_terminals(cx, scenario, state, |term| {
        if live {
            Terminals::Live(Arc::new(term.clone()))
        } else {
            Terminals::Mock(term.clone())
        }
    });
    r.streams = Some(r.term.clone());
    r
}

/// The shell on whatever `terminals` builds around the rig's mock source.
fn open_terminals(
    cx: &mut TestAppContext,
    scenario: &str,
    state: StateFile,
    terminals: impl FnOnce(&MockSource) -> Terminals,
) -> Rig {
    open_terminals_sized(cx, scenario, state, size(px(1000.), px(700.)), terminals)
}

/// [`open_terminals`] in a window of `window_size`.
fn open_terminals_sized(
    cx: &mut TestAppContext,
    scenario: &str,
    state: StateFile,
    window_size: gpui::Size<gpui::Pixels>,
    terminals: impl FnOnce(&MockSource) -> Terminals,
) -> Rig {
    // The panes' stream threads wake the executor from outside it.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::rail::bind_keys(cx);
        super::bind_keys(cx);
    });
    let timer = ManualTimer::new();
    let mock = Demo::named(scenario, Arc::new(timer.clone())).unwrap();
    // The mock's script driver runs on the test executor, stepping on the manual clock.
    let driver: Arc<dyn keitora_surfaces::Timer> = Arc::new(timer.clone());
    cx.background_executor.spawn(mock.scripts(driver)).detach();
    let term = MockSource::new();
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let overlay_clock: Arc<dyn keitora_surfaces::clock::Clock> = clock.clone();
    let overlay_clock_handle = clock.clone();
    let rail_keitora = mock.keitora();
    let focus_keitora = mock.keitora();
    let overlay_keitora = mock.keitora();
    let updater: Arc<dyn keitora_surfaces::Updates> = Arc::new(mock.clone());
    let opts = RailOptions::in_memory(false);
    let terminals = terminals(&term);
    let clip = TempDir::new("clip");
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
                    size: window_size,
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
                    terminals,
                    theme: theme_or_default("dark"),
                    theme_pinned: false,
                    font_size: 13.0,
                    metrics: FIXED,
                    send_f6: state.load_appearance().send_f6,
                    state,
                    clip_dir,
                    links: super::links::LinkOpeners::recording(),
                    keitora: focus_keitora,
                    view: super::View::Focus,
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
    let (rail, streams) = cx.read(|cx| {
        let s = shell.read(cx);
        (s.rail().clone(), s.mock().cloned())
    });
    cx.run_until_parked();
    Rig {
        handle,
        shell,
        rail,
        model,
        mock,
        timer,
        term,
        streams,
        clip,
        clock: overlay_clock_handle,
    }
}

fn open(cx: &mut TestAppContext, scenario: &str) -> Rig {
    let r = open_with(cx, scenario, StateFile::memory());
    r.settle(cx);
    r
}

impl Rig {
    /// Deliver a frame as the platform does: next-frame callbacks, then a draw of the
    /// dirty views only.
    fn frame(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        })
        .unwrap();
        self.catch_up(cx);
    }

    /// Run the executor until every pane's stream has caught up with the mock's
    /// shell: what the panes sent reached it, and what it wrote is in the models.
    fn catch_up(&self, cx: &mut TestAppContext) {
        let start = Instant::now();
        loop {
            cx.run_until_parked();
            let caught_up = self
                .streams
                .as_ref()
                .is_none_or(|mock| cx.read(|cx| self.shell.read(cx).streams_caught_up(mock, cx)));
            if caught_up {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "the panes' streams never caught up"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Frames until the shown pane is attached and sized.
    fn settle(&self, cx: &mut TestAppContext) {
        for _ in 0..12 {
            self.frame(cx);
            if cx.read(|cx| self.shell.read(cx).settled(cx)) {
                return;
            }
        }
        panic!("the focus view did not settle: {:?}", self.status(cx));
    }

    fn win<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R,
    ) -> R {
        cx.update_window(self.handle, |_, window, cx| f(window, cx))
            .unwrap()
    }

    /// Do something in the window, then settle.
    fn act(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut gpui_kit::App)) {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            f(w, cx)
        });
        cx.run_until_parked();
        self.settle(cx);
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        self.act(cx, |w, cx| w.click(id, cx));
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.act(cx, |w, cx| w.press(key, cx));
    }

    /// Paste into the shown pane as a user does: Ctrl+V on Windows; elsewhere Ctrl+V is
    /// a key for the shell, so the pane's own paste (its context menu's).
    fn paste(&self, cx: &mut TestAppContext) {
        if cfg!(windows) {
            self.press(cx, "ctrl-v");
        } else {
            let pane = self.visible(cx).expect("a shown pane");
            self.act(cx, |_, cx| pane.update(cx, |p, cx| p.paste_clipboard(cx)));
        }
    }

    /// Copy the shown pane's selection as a user does: Ctrl+C on Windows, the pane's
    /// own copy (its context menu's) elsewhere.
    fn copy(&self, cx: &mut TestAppContext) {
        if cfg!(windows) {
            self.press(cx, "ctrl-c");
        } else {
            let pane = self.visible(cx).expect("a shown pane");
            self.act(cx, |_, cx| {
                pane.update(cx, |p, cx| {
                    p.copy_selection(cx);
                })
            });
        }
    }

    fn exists(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> bool {
        let id = id.into();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.try_find(id).is_some()
        })
    }

    /// Make the window active: test windows start inactive, which pauses every toast
    /// and makes the attention toasts ignore what is shown.
    fn activate(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, _| window.activate_window())
            .unwrap();
        self.settle(cx);
    }

    /// The bottom-right toast.
    fn notice(&self, cx: &mut TestAppContext) -> Option<Toast> {
        cx.read(|cx| crate::toast::shown(cx, Region::Notices))
    }

    fn texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_string())
                .collect()
        })
    }

    fn visible(&self, cx: &mut TestAppContext) -> Option<Entity<TerminalPane>> {
        cx.read(|cx| self.shell.read(cx).visible_pane().cloned())
    }

    fn pane(&self, cx: &mut TestAppContext, lane: &str) -> Entity<TerminalPane> {
        cx.read(|cx| self.shell.read(cx).pane(lane).cloned())
            .unwrap_or_else(|| panic!("no pane for {lane}"))
    }

    fn read_pane<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&TerminalPane) -> R) -> R {
        let pane = self.visible(cx).expect("a shown pane");
        cx.read(|cx| f(pane.read(cx)))
    }

    fn status(&self, cx: &mut TestAppContext) -> Option<Status> {
        let pane = self.visible(cx)?;
        Some(cx.read(|cx| pane.read(cx).status()))
    }

    /// Every backend action called so far, in order.
    fn actions(&self) -> Vec<Action> {
        self.mock
            .action_log()
            .into_iter()
            .map(|a| a.action)
            .collect()
    }

    fn visible_lane(&self, cx: &mut TestAppContext) -> Option<String> {
        self.read_pane_opt(cx, |p| p.lane().to_string())
    }

    fn read_pane_opt<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&TerminalPane) -> R,
    ) -> Option<R> {
        let pane = self.visible(cx)?;
        Some(cx.read(|cx| f(pane.read(cx))))
    }

    fn painted(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.read_pane(cx, |p| p.painted().iter().map(|(_, t)| t.clone()).collect())
    }

    fn takeovers(&self, lane: &str) -> usize {
        self.term
            .calls(lane)
            .iter()
            .filter(|c| matches!(c, MockCall::Takeover(_)))
            .count()
    }

    /// Run a drive step to its end: frames are drawn and the clock moves 50 ms at a
    /// time while it waits, and `between(step, cx)` runs after each step.
    fn drive<T: 'static, F: Future<Output = T> + 'static>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(AsyncApp) -> F + 'static,
        mut between: impl FnMut(usize, &mut TestAppContext),
    ) -> T {
        let out = Rc::new(RefCell::new(None));
        let slot = out.clone();
        cx.spawn(|cx| async move {
            let v = f(cx).await;
            *slot.borrow_mut() = Some(v);
        })
        .detach();
        for step in 0..2_000 {
            self.frame(cx);
            if let Some(v) = out.borrow_mut().take() {
                return v;
            }
            between(step, cx);
            cx.executor().advance_clock(Duration::from_millis(50));
        }
        panic!("the drive step never finished");
    }
}

const MAIN: &str = "my-game/main";
const ALPHA: &str = "my-game/alpha";

// ── Layout and selection ─────────────────────────────────────────────────────

#[gpui::test]
fn the_focus_view_shows_the_selected_lanes_pane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(r.exists(cx, ids::TOPBAR));
    assert!(r.exists(cx, ids::view_button("focus")));
    assert!(r.texts(cx).contains(&"my-game / main".to_string()));
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    assert!(r.exists(cx, ids::pane(MAIN)));
    // The rail sits left of the stage, under the TopBar.
    let (rail, stage) = r.win(cx, |w, cx| {
        w.render_frame(cx);
        (w.find(ids::RAIL).bounds(), w.find(ids::STAGE).bounds())
    });
    assert_eq!(f32::from(rail.size.width), crate::config::RAIL_WIDTH);
    assert_eq!(rail.origin.y, stage.origin.y);
    assert!(stage.origin.x >= rail.origin.x + rail.size.width);
    assert_eq!(f32::from(stage.origin.y), super::topbar::TOPBAR_HEIGHT);

    // A click on another lane shows its pane; the first one is kept, hidden.
    r.click(cx, ids::lane("my-game", "alpha"));
    assert_eq!(r.visible_lane(cx).as_deref(), Some(ALPHA));
    assert!(r.exists(cx, ids::pane(ALPHA)));
    assert!(!r.exists(cx, ids::pane(MAIN)));
    assert!(r.texts(cx).contains(&"my-game / alpha".to_string()));
    assert_eq!(cx.read(|cx| r.shell.read(cx).lanes()), vec![MAIN, ALPHA]);
    // The new pane took the keyboard.
    let focus = r.read_pane(cx, |p| p.focus_handle().clone());
    r.win(cx, |w, _| assert!(focus.is_focused(w)));

    // Ctrl+3 from inside the pane picks the third lane.
    r.press(cx, &chord("3"));
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/bravo"));
    r.press(cx, &chord("1"));
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    assert_eq!(
        cx.read(|cx| r.shell.read(cx).lanes()),
        vec![ALPHA, "my-game/bravo", MAIN],
        "least recently used first"
    );
    // The grid keeps the selected lane's pane shown (the grid tests cover the rest);
    // Board hides it (the board's own tests cover the rest).
    r.click(cx, ids::view_button("grid"));
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.click(ids::view_button("board"), cx)
    });
    cx.run_until_parked();
    assert_eq!(r.visible_lane(cx), None);
}

#[gpui::test]
fn a_lane_shown_under_an_open_dialog_leaves_it_the_keyboard(cx: &mut TestAppContext) {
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
    // An attention toast's click (or any backend event) shows another lane meanwhile.
    r.model
        .update(cx, |v, cx| v.jump_to("my-game", "alpha", cx));
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(ALPHA));
    let pane = r.read_pane(cx, |p| p.focus_handle().clone());
    r.win(cx, |w, _| {
        assert!(!pane.is_focused(w), "the dialog keeps the keyboard")
    });
    assert!(r.exists(cx, ids::CONFIRM_OK));
    r.press(cx, "escape");
    assert!(!r.exists(cx, ids::CONFIRM_OK));
    // Closed: the lane shown meanwhile takes the keyboard.
    r.settle(cx);
    r.win(cx, |w, _| {
        assert!(pane.is_focused(w), "the shown pane has the keyboard")
    });
}

#[gpui::test]
fn the_stage_stays_empty_until_a_lane_is_ready(cx: &mut TestAppContext) {
    // A cold start: the active project's worktrees aren't loaded, so nothing is
    // selected and the stage is empty.
    let r = open_with(cx, "cold", StateFile::memory());
    r.frame(cx);
    assert_eq!(cx.read(|cx| r.shell.read(cx).target().lane.clone()), None);
    assert!(r.visible(cx).is_none());
    assert!(r.exists(cx, ids::STAGE));
    assert!(!r.exists(cx, ids::STAGE_PANE));
    // Once the project is ready its selected lane shows.
    for _ in 0..10 {
        if cx.read(|cx| r.shell.read(cx).target().lane.is_some()) {
            break;
        }
        r.mock.tick();
        cx.run_until_parked();
    }
    r.settle(cx);
    assert!(r.visible(cx).is_some());
    assert!(r.exists(cx, ids::STAGE_PANE));
    assert_eq!(r.status(cx), Some(Status::Running));
}

#[gpui::test]
fn a_fifth_lane_closes_the_least_recently_used_and_the_mock_reattaches(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    for lane in ["alpha", "bravo", "charlie"] {
        r.click(cx, ids::lane("my-game", lane));
    }
    assert_eq!(cx.read(|cx| r.shell.read(cx).lanes()).len(), MAX_PANES);
    // A lane of another project: the rail switches project, then shows it.
    cx.update(|cx| {
        r.model
            .update(cx, |v, cx| v.select_lane("shared-tools", "main", cx))
    });
    cx.run_until_parked();
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some("shared-tools/main"));
    let lanes = cx.read(|cx| r.shell.read(cx).lanes());
    assert_eq!(lanes.len(), MAX_PANES);
    assert!(
        !lanes.contains(&MAIN.to_string()),
        "main was least recently used"
    );
    assert!(!r.term.lanes().contains(&MAIN.to_string()));

    // Back to main: the mock kept its output, so the pane says it reattached.
    cx.update(|cx| {
        r.model
            .update(cx, |v, cx| v.select_lane("my-game", "main", cx))
    });
    cx.run_until_parked();
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    assert!(r.read_pane(cx, |p| p.pill()));
    assert!(r.exists(cx, ids::pane_pill(MAIN)));
    assert!(r.painted(cx).iter().any(|t| t == "keitora mock terminal"));
    cx.executor().advance_clock(REATTACHED_PILL);
    r.settle(cx);
    assert!(!r.read_pane(cx, |p| p.pill()));
    assert!(!r.exists(cx, ids::pane_pill(MAIN)));
}

// ── Attach and first paint ───────────────────────────────────────────────────

#[gpui::test]
fn the_attach_waits_for_a_stable_size_then_paints_the_snapshot(cx: &mut TestAppContext) {
    let r = open_with(cx, "normal", StateFile::memory());
    // Laid out once: measured, but nothing is opened until the size holds a frame.
    assert_eq!(r.status(cx), Some(Status::Attaching));
    assert!(r.term.calls(MAIN).is_empty());
    assert_eq!(r.read_pane(cx, |p| p.size()), None);
    r.settle(cx);
    let size = r.read_pane(cx, |p| p.size()).unwrap();
    // The stream's hello took control at the measured size; its Snapshot painted.
    assert_eq!(r.term.calls(MAIN), vec![MockCall::Takeover(size)]);
    // The grid is the stage's inner box over the fixed 7.8 × 17 cell: the stage is
    // 1000 - 304 wide less 8px padding, a 1px border and the 8px/6px host inset.
    let m = r.read_pane(cx, |p| p.metrics()).unwrap();
    assert_eq!(
        m,
        Metrics {
            cell_w: 7.8,
            line_h: 17.0
        }
    );
    let inner_w = 1000.0 - crate::config::RAIL_WIDTH - 16.0 - 2.0 - 16.0;
    let inner_h = 700.0 - super::topbar::TOPBAR_HEIGHT - 16.0 - 2.0 - 12.0;
    assert_eq!(
        size,
        PaneSize::new(
            (inner_w / 7.8).floor() as u16,
            (inner_h / 17.0).floor() as u16
        )
    );
    assert_eq!(r.status(cx), Some(Status::Running));
    // What herdr shows is what was painted, row for row.
    let shown: Vec<String> = r
        .term
        .visible_text(MAIN)
        .into_iter()
        .filter(|t| !t.trim().is_empty())
        .collect();
    let painted: Vec<String> = r
        .painted(cx)
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect();
    assert_eq!(painted.len(), shown.len());
    assert!(painted.iter().any(|t| t == "keitora mock terminal"));
    // A wide glyph takes two cells: its spacer is shaped as a space it overhangs.
    assert!(
        painted.iter().any(|t| t.starts_with("日 本 語  ✓")),
        "wide glyphs paint: {painted:?}"
    );
    assert!(painted
        .last()
        .unwrap()
        .starts_with(r"C:\Users\x\my-game\main>"));
    // A second frame reuses the shaped rows.
    let (_, misses) = r.read_pane(cx, |p| p.line_cache_stats());
    r.win(cx, |w, cx| w.render_frame(cx));
    let (hits, misses2) = r.read_pane(cx, |p| p.line_cache_stats());
    assert_eq!(misses, misses2);
    assert!(hits >= painted.len() as u64);
}

// A size committed while the open runs is the one the stream's hello carries
// once the open lands: the pane never asks for the size the open started at.
#[gpui::test]
fn the_stream_connects_at_the_size_committed_while_opening(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let pane = r.visible(cx).unwrap();
    let old = r.read_pane(cx, |p| p.size()).unwrap();
    let m = r.read_pane(cx, |p| p.metrics()).unwrap();
    let grid = (old.cols - 10, old.rows - 3);
    // The window shrinks by ten cells and three rows, so later layouts measure
    // the same grid the host commits below.
    cx.simulate_window_resize(r.handle, size(px(1000. - 78.), px(700. - 51.)));
    let from = r.n_calls(MAIN);
    cx.update(|cx| {
        pane.update(cx, |p, cx| {
            // The open runs at the committed size...
            p.relaunch(cx);
            // ...and the host shrinks before it lands: the new size holds two frames.
            for _ in 0..6 {
                if !p.layout_measured(m, grid, true, Point::default(), cx) {
                    break;
                }
            }
        })
    });
    let new = PaneSize::new(grid.0, grid.1);
    assert_eq!(r.read_pane(cx, |p| p.size()), Some(new));
    r.settle(cx);
    assert_eq!(r.read_pane(cx, |p| p.size()), Some(new), "layout agrees");
    let calls = r.calls_since(MAIN, from);
    assert_eq!(calls, vec![MockCall::Takeover(new)]);
    assert_eq!(r.read_pane(cx, |p| p.model().size()), (new.cols, new.rows));
}

// A relaunch starts the model over; the new stream's Snapshot paints it, and the
// model holds exactly what the shell wrote.
#[gpui::test]
fn a_relaunch_starts_the_model_over_and_the_snapshot_paints_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let pane = r.visible(cx).unwrap();
    r.term.set_script(
        MAIN,
        keitora_terminal::source::mock::MockScript::numbered(3),
    );
    cx.update(|cx| pane.update(cx, |p, cx| p.relaunch(cx)));
    let rows = |cx: &mut TestAppContext| -> Vec<String> {
        cx.read(|cx| {
            let p = pane.read(cx);
            (0..3).map(|i| p.model().row_text(i)).collect()
        })
    };
    assert_eq!(rows(cx), vec!["", "", ""], "the model starts over");
    r.settle(cx);
    assert_eq!(rows(cx), vec!["line 1", "line 2", "line 3"]);
    assert_eq!(cx.read(|cx| pane.read(cx).status()), Status::Running);
    assert_eq!(
        r.term.stream_offset(MAIN),
        Some(cx.read(|cx| pane.read(cx).model().stream_offset()))
    );
}

#[gpui::test]
fn the_spinner_shows_only_after_its_delay(cx: &mut TestAppContext) {
    let r = open_with(cx, "normal", StateFile::memory());
    // Laid out once, so not opened yet.
    assert_eq!(r.status(cx), Some(Status::Attaching));
    assert!(!r.read_pane(cx, |p| p.spinner_due()));
    // Every redraw moves the fit along, and the spinner's own notify redraws, so the
    // pane opens right after: watch what the spinner's notify sees.
    let pane = r.visible(cx).unwrap();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let _sub = cx.update(|cx| {
        cx.observe(&pane, move |p, cx| {
            let p = p.read(cx);
            log.lock().unwrap().push((p.status(), p.spinner_due()));
        })
    });
    cx.executor().advance_clock(SPINNER_DELAY / 2);
    cx.run_until_parked();
    assert!(seen.lock().unwrap().iter().all(|(_, due)| !due));
    cx.executor().advance_clock(SPINNER_DELAY / 2);
    cx.run_until_parked();
    assert!(seen.lock().unwrap().contains(&(Status::Attaching, true)));
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::Running));
    assert!(!r.exists(cx, ids::pane_overlay(MAIN)));
    assert!(!r.read_pane(cx, |p| p.spinner_due()));
}

/// The attach spinner turns in the scene; under reduced motion GPUI draws it still. It
/// is there either way.
fn spinner_shows(cx: &mut TestAppContext, reduced: bool) {
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(reduced));
    let pane = r.visible(cx).unwrap();
    // A shell still starting keeps the pane attaching past the spinner's delay.
    r.term.hold_ready(MAIN);
    cx.update(|cx| pane.update(cx, |p, cx| p.relaunch(cx)));
    cx.run_until_parked();
    r.frame(cx);
    assert!(!r.exists(cx, "pane-spinner"));
    cx.executor().advance_clock(SPINNER_DELAY);
    cx.run_until_parked();
    assert_eq!(r.status(cx), Some(Status::Attaching));
    assert!(r.exists(cx, "pane-spinner"), "reduced motion: {reduced}");
}

#[gpui::test]
fn the_spinner_shows_with_motion(cx: &mut TestAppContext) {
    spinner_shows(cx, false);
}

#[gpui::test]
fn the_spinner_shows_under_reduced_motion(cx: &mut TestAppContext) {
    spinner_shows(cx, true);
}

// ── Status overlays ──────────────────────────────────────────────────────────

#[gpui::test]
fn an_ended_pane_restarts_fresh(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.win(cx, |w, cx| {
        w.render_frame(cx);
    });
    r.term.exit(MAIN);
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::Ended));
    assert!(r.texts(cx).contains(&"session ended".to_string()));
    assert!(
        r.texts(cx).contains(&"the shell exited".to_string()),
        "the overlay says how the stream ended"
    );
    for b in [OverlayButton::KillRestart, OverlayButton::StartFresh] {
        assert!(r.exists(cx, ids::pane_button(MAIN, b.id())), "{b:?}");
    }
    r.click(cx, ids::pane_button(MAIN, OverlayButton::KillRestart.id()));
    assert_eq!(r.status(cx), Some(Status::Running));
    assert_eq!(r.read_pane(cx, |p| p.relaunches()), 1);
    assert_eq!(r.takeovers(MAIN), 2);
    assert!(!r.exists(cx, ids::pane_overlay(MAIN)));

    // Start fresh drops what the pane showed.
    r.term.push_output(MAIN, &["before the restart"]);
    r.settle(cx);
    assert!(r.painted(cx).iter().any(|t| t == "before the restart"));
    r.term.exit(MAIN);
    r.settle(cx);
    r.click(cx, ids::pane_button(MAIN, OverlayButton::StartFresh.id()));
    assert_eq!(r.status(cx), Some(Status::Running));
    assert_eq!(r.takeovers(MAIN), 3);
    assert!(!r.painted(cx).iter().any(|t| t == "before the restart"));
}

/// The mock's panes, as a session-backed source hands them out.
struct SessionBacked(MockSource);

impl TerminalSource for SessionBacked {
    fn open(
        &self,
        lane: &str,
        size: PaneSize,
    ) -> keitora_terminal::source::Pending<
        Result<keitora_terminal::source::PaneHandle, keitora_terminal::source::SourceError>,
    > {
        self.0.open(lane, size)
    }
    fn touch(&self, lane: &str) {
        self.0.touch(lane)
    }
    fn close(&self, lane: &str) {
        self.0.close(lane)
    }
    fn restart(&self, lane: &str) {
        self.0.restart(lane)
    }
    fn lanes(&self) -> Vec<String> {
        self.0.lanes()
    }
    fn session_backed(&self) -> bool {
        true
    }
}

#[gpui::test]
fn a_session_backed_restart_goes_to_the_backend(cx: &mut TestAppContext) {
    let r = open_terminals(cx, "normal", StateFile::memory(), |term| {
        Terminals::Live(Arc::new(SessionBacked(term.clone())))
    });
    r.settle(cx);
    let restarts = |r: &Rig| {
        r.mock
            .action_log()
            .iter()
            .filter_map(|l| match &l.action {
                Action::SessionRestart {
                    worktree, fresh, ..
                } if worktree == "main" => Some(*fresh),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let pane = r.visible(cx).unwrap();
    let press = |cx: &mut TestAppContext, b: OverlayButton| {
        cx.update(|cx| pane.update(cx, |p, cx| p.press(b, cx)));
        cx.run_until_parked();
    };
    // main's session is busy: the pane's buttons ask first, as the rail's menu does.
    press(cx, OverlayButton::KillRestart);
    assert!(r.exists(cx, ids::CONFIRM_OK), "Kill & Restart asks first");
    r.click(cx, ids::CONFIRM_CANCEL);
    assert_eq!(restarts(&r), Vec::<bool>::new(), "a cancel kills nothing");
    press(cx, OverlayButton::KillRestart);
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(restarts(&r), [false], "Kill & Restart asks the backend");
    press(cx, OverlayButton::StartFresh);
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(
        restarts(&r),
        [false, true],
        "Start fresh asks for a fresh one"
    );
    // The pane attaches again, each time it was pressed.
    assert_eq!(cx.read(|cx| pane.read(cx).relaunches()), 3);
}

/// The mock's panes behind a session-backed source the test drives: an open fails while
/// no session runs, every open is counted, and the test tells a lane its session changed.
#[derive(Default)]
struct Sessions {
    mock: MockSource,
    running: std::sync::atomic::AtomicBool,
    newer: std::sync::atomic::AtomicBool,
    pending: std::sync::atomic::AtomicBool,
    opens: std::sync::atomic::AtomicUsize,
    changes: std::sync::Mutex<
        std::collections::HashMap<String, futures::channel::mpsc::UnboundedSender<()>>,
    >,
}

impl Sessions {
    fn change(&self, lane: &str, newer: bool) {
        use std::sync::atomic::Ordering::SeqCst;
        self.running.store(true, SeqCst);
        self.newer.store(newer, SeqCst);
        if let Some(tx) = self.changes.lock().unwrap().get(lane) {
            tx.unbounded_send(()).unwrap();
        }
    }

    fn opens(&self) -> usize {
        self.opens.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl TerminalSource for Sessions {
    fn open(
        &self,
        lane: &str,
        size: PaneSize,
    ) -> keitora_terminal::source::Pending<
        Result<keitora_terminal::source::PaneHandle, keitora_terminal::source::SourceError>,
    > {
        use std::sync::atomic::Ordering::SeqCst;
        self.opens.fetch_add(1, SeqCst);
        // An open takes the newest session.
        self.newer.store(false, SeqCst);
        if !self.running.load(SeqCst) {
            return keitora_terminal::source::ready(Err(
                keitora_terminal::source::SourceError::Create("no session runs: launch it".into()),
            ));
        }
        self.mock.open(lane, size)
    }
    fn touch(&self, lane: &str) {
        self.mock.touch(lane)
    }
    fn close(&self, lane: &str) {
        self.mock.close(lane)
    }
    fn restart(&self, lane: &str) {
        self.mock.restart(lane)
    }
    fn lanes(&self) -> Vec<String> {
        self.mock.lanes()
    }
    fn session_backed(&self) -> bool {
        true
    }
    fn session_changes(&self, lane: &str) -> Option<futures::stream::BoxStream<'static, ()>> {
        let (tx, rx) = futures::channel::mpsc::unbounded();
        self.changes.lock().unwrap().insert(lane.to_string(), tx);
        Some(Box::pin(rx))
    }
    fn wants_reopen(&self, _lane: &str) -> bool {
        self.newer.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn launch_pending(&self, _lane: &str) -> bool {
        self.pending.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[gpui::test]
fn a_session_backed_pane_opens_again_when_a_newer_session_runs(cx: &mut TestAppContext) {
    let sessions = Arc::new(Sessions::default());
    let src = sessions.clone();
    let r = open_terminals(cx, "normal", StateFile::memory(), move |term| {
        let _ = term;
        Terminals::Live(src.clone())
    });
    r.settle(cx);
    let pane = r.visible(cx).unwrap();
    let lane = cx.read(|cx| pane.read(cx).lane().to_string());
    // Opened before any session ran: it failed, and says so.
    assert_eq!(cx.read(|cx| pane.read(cx).status()), Status::SpawnFailed);
    let before = sessions.opens();
    // A change that brings no newer session leaves the pane alone.
    sessions.change(&lane, false);
    cx.run_until_parked();
    assert_eq!(sessions.opens(), before);
    // A launch from the rail: the pane attaches to it.
    sessions.change(&lane, true);
    cx.run_until_parked();
    assert_eq!(sessions.opens(), before + 1);
    assert_ne!(cx.read(|cx| pane.read(cx).status()), Status::SpawnFailed);
    // A restart or a daemon restart's resume: a newer one again, attached again.
    sessions.change(&lane, true);
    cx.run_until_parked();
    assert_eq!(sessions.opens(), before + 2);
    // Never a relaunch: the backend's session isn't restarted by the pane.
    assert_eq!(cx.read(|cx| pane.read(cx).relaunches()), 0);
}

/// A session-backed pane running on a launched lane, and the count of opens so far.
fn running_session_pane(
    cx: &mut TestAppContext,
) -> (
    Arc<Sessions>,
    Rig,
    gpui::Entity<TerminalPane>,
    String,
    usize,
) {
    let sessions = Arc::new(Sessions::default());
    let src = sessions.clone();
    let r = open_terminals(cx, "normal", StateFile::memory(), move |_| {
        Terminals::Live(src.clone())
    });
    r.settle(cx);
    let pane = r.visible(cx).unwrap();
    let lane = cx.read(|cx| pane.read(cx).lane().to_string());
    sessions.change(&lane, true);
    cx.run_until_parked();
    assert_ne!(cx.read(|cx| pane.read(cx).status()), Status::SpawnFailed);
    let opens = sessions.opens();
    (sessions, r, pane, lane, opens)
}

#[gpui::test]
fn a_stream_ending_during_a_pending_launch_attaches_again(cx: &mut TestAppContext) {
    let (sessions, r, pane, lane, before) = running_session_pane(cx);
    sessions
        .pending
        .store(true, std::sync::atomic::Ordering::SeqCst);
    sessions.mock.exit(&lane);
    r.settle(cx);
    assert_ne!(cx.read(|cx| pane.read(cx).status()), Status::Ended);
    assert_eq!(sessions.opens(), before + 1);
    assert_eq!(cx.read(|cx| pane.read(cx).relaunches()), 0);
}

#[gpui::test]
fn a_pane_takes_no_input_while_its_launch_is_pending(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;
    let (sessions, _r, pane, _lane, _before) = running_session_pane(cx);
    let send =
        |cx: &mut TestAppContext| cx.update(|cx| pane.update(cx, |p, cx| p.send_text("x", cx)));
    sessions.pending.store(true, SeqCst);
    assert!(!cx.read(|cx| pane.read(cx).input_allowed()));
    assert!(
        !send(cx),
        "a quit typed mid-launch would read as a failed resume"
    );
    sessions.pending.store(false, SeqCst);
    assert!(cx.read(|cx| pane.read(cx).input_allowed()));
    assert!(send(cx));
}

#[gpui::test]
fn a_stream_ending_with_no_launch_pending_shows_ended(cx: &mut TestAppContext) {
    let (sessions, r, pane, lane, before) = running_session_pane(cx);
    sessions.mock.exit(&lane);
    r.settle(cx);
    assert_eq!(cx.read(|cx| pane.read(cx).status()), Status::Ended);
    assert_eq!(sessions.opens(), before);
}

#[gpui::test]
fn a_scratch_restart_never_reaches_the_backend(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let pane = r.visible(cx).unwrap();
    cx.update(|cx| pane.update(cx, |p, cx| p.press(OverlayButton::KillRestart, cx)));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| pane.read(cx).relaunches()), 1);
    assert!(!r
        .mock
        .action_log()
        .iter()
        .any(|l| matches!(l.action, Action::SessionRestart { .. })));
}

#[gpui::test]
fn a_failed_start_shows_its_error_and_retries(cx: &mut TestAppContext) {
    let r = open_with(cx, "normal", StateFile::memory());
    r.term.fail_next_open(MAIN, MockFailure::Create);
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::SpawnFailed));
    let texts = r.texts(cx);
    assert!(texts.contains(&"Failed to start the scratch pane".to_string()));
    r.click(cx, ids::pane_button(MAIN, OverlayButton::KillRestart.id()));
    assert_eq!(r.status(cx), Some(Status::Running));
}

#[gpui::test]
fn a_terminated_lane_waits_for_launch(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::lane("my-game", "charlie"));
    let lane = "my-game/charlie";
    assert_eq!(r.visible_lane(cx).as_deref(), Some(lane));
    assert_eq!(r.status(cx), Some(Status::Terminated));
    assert!(r.texts(cx).contains(&"Session terminated".to_string()));
    assert!(
        r.term.calls(lane).is_empty(),
        "a terminated lane opens nothing"
    );
    r.click(cx, ids::pane_button(lane, OverlayButton::LaunchFresh.id()));
    // The launch goes to the backend; once it clears the state, a new pane opens.
    assert!(r.mock.action_log().iter().any(|l| matches!(
        &l.action,
        Action::SessionLaunch { worktree, fresh: true, .. } if worktree == "charlie"
    )));
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::Running));
    assert_eq!(r.takeovers(lane), 1);
}

#[gpui::test]
fn a_daemon_back_before_the_shell_is_ready_keeps_the_pane_attaching(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let pane = r.visible(cx).unwrap();
    r.term.hold_ready(MAIN);
    cx.update(|cx| pane.update(cx, |p, cx| p.relaunch(cx)));
    cx.run_until_parked();
    r.frame(cx);
    assert_eq!(r.status(cx), Some(Status::Attaching), "no ready yet");
    // The daemon drops, and comes back before the shell has reported ready.
    let daemon = |cx: &mut TestAppContext, d: DaemonState| {
        cx.update(|cx| pane.update(cx, |p, cx| p.set_daemon(d, cx)))
    };
    daemon(cx, DaemonState::Disconnected);
    assert_eq!(r.status(cx), Some(Status::DaemonDown));
    daemon(cx, DaemonState::Connected);
    assert_eq!(
        r.status(cx),
        Some(Status::Attaching),
        "not running before ready"
    );
    assert!(!cx.update(|cx| pane.update(cx, |p, cx| p.send_text("x", cx))));
    r.term.send_ready(MAIN);
    cx.run_until_parked();
    assert_eq!(r.status(cx), Some(Status::Running));
    // Once ready, a reconnect runs again straight away.
    daemon(cx, DaemonState::Disconnected);
    daemon(cx, DaemonState::Connected);
    assert_eq!(r.status(cx), Some(Status::Running));
}

#[gpui::test]
fn a_pane_recovery_holds_stays_closed_while_the_daemon_is_down(cx: &mut TestAppContext) {
    let r = open_with(cx, "offline", StateFile::memory());
    for _ in 0..4 {
        r.frame(cx);
    }
    // The fixture's recovery is Down with main queued: the pane waits for its turn.
    assert_eq!(r.status(cx), Some(Status::Recovering));
    let lane = r.visible_lane(cx).unwrap();
    assert_eq!(lane, "proj/main");
    let texts = r.texts(cx);
    assert!(texts.contains(&"Waiting for its turn to resume…".to_string()));
    // The recovery banner shows the fixture's Down state under the TopBar.
    assert!(texts.contains(&"herdr server exited".to_string()));
    assert!(texts.contains(&"Resume now".to_string()));
    assert!(
        r.term.calls(&lane).is_empty(),
        "nothing opens while the daemon is down"
    );
}

#[gpui::test]
fn a_down_daemon_freezes_the_pane_until_retried(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let lane = r.visible_lane(cx).unwrap();
    // The daemon drops with recovery idle: the pane freezes.
    let pane = r.visible(cx).unwrap();
    cx.update(|cx| pane.update(cx, |p, cx| p.set_daemon(DaemonState::Disconnected, cx)));
    r.frame(cx);
    assert_eq!(r.status(cx), Some(Status::DaemonDown));
    let texts = r.texts(cx);
    assert!(texts.contains(&"Session paused — daemon unreachable".to_string()));
    let reads = r.mock.daemon_status_reads();
    r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.click(ids::pane_button(&lane, OverlayButton::Retry.id()), cx);
    });
    cx.run_until_parked();
    assert!(r.mock.daemon_status_reads() > reads);
    assert_eq!(r.status(cx), Some(Status::DaemonDown));
}

/// A banner appearing shrinks the stage by one strip: the pane resizes at most once (the
/// fit commits only after two equal frames, and a strip may change no cell count).
#[gpui::test]
fn a_banner_appearing_causes_at_most_one_pane_resize(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let lane = r.visible_lane(cx).unwrap();
    for _ in 0..4 {
        r.frame(cx);
    }
    let resizes = |r: &Rig| {
        r.term
            .calls(&lane)
            .iter()
            .filter(|c| matches!(c, MockCall::Resize(_)))
            .count()
    };
    let before = resizes(&r);
    r.mock
        .set_update_available("0.6.0", "https://example.com/releases/0.6.0");
    cx.run_until_parked();
    for _ in 0..8 {
        r.frame(cx);
    }
    assert!(r.exists(cx, ids::UPDATE_BANNER), "the banner shows");
    let after = resizes(&r);
    assert!(after - before <= 1, "{} resizes", after - before);
}

// ── Input ────────────────────────────────────────────────────────────────────

#[gpui::test]
fn input_only_reaches_a_running_pane(cx: &mut TestAppContext) {
    let r = open_with(cx, "normal", StateFile::memory());
    let pane = r.visible(cx).unwrap();
    // Attaching: dropped.
    assert!(!cx.update(|cx| pane.update(cx, |p, cx| p.send_text("early", cx))));
    r.settle(cx);
    // Running: a key goes through the encoder, text as typed.
    r.press(cx, "enter");
    assert!(r
        .term
        .calls(MAIN)
        .contains(&MockCall::Bytes(b"\r".to_vec())));
    assert!(cx.update(|cx| pane.update(cx, |p, cx| p.send_text("ok", cx))));
    r.catch_up(cx);
    assert!(r.term.calls(MAIN).contains(&MockCall::Input("ok".into())));
    // Ended: dropped again.
    r.term.exit(MAIN);
    r.settle(cx);
    let before = r.term.calls(MAIN).len();
    r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.press("enter", cx);
    });
    assert!(!cx.update(|cx| pane.update(cx, |p, cx| p.send_text("late", cx))));
    assert_eq!(r.term.calls(MAIN).len(), before);
}

// ── Zoom ─────────────────────────────────────────────────────────────────────

#[gpui::test]
fn zoom_changes_the_metrics_and_resizes(cx: &mut TestAppContext) {
    let dir = TempDir::new("zoom");
    let state = StateFile::at(dir.file());
    let r = open_with(cx, "normal", state.clone());
    r.settle(cx);
    let before = r.read_pane(cx, |p| p.size()).unwrap();
    r.press(cx, &chord("="));
    assert_eq!(cx.read(|cx| r.shell.read(cx).font_size()), 14.0);
    assert_eq!(r.read_pane(cx, |p| p.font_size()), 14.0);
    let m = r.read_pane(cx, |p| p.metrics()).unwrap();
    assert!((m.cell_w - 8.4).abs() < 1e-4 && m.line_h == 18.0, "{m:?}");
    let after = r.read_pane(cx, |p| p.size()).unwrap();
    assert!(after.cols < before.cols && after.rows < before.rows);
    assert_eq!(r.term.calls(MAIN).last(), Some(&MockCall::Resize(after)));
    // The readout shows, then goes; the size is saved.
    assert!(r.exists(cx, ids::ZOOM_HUD));
    assert_eq!(state.load_font_size(), 14.0);
    cx.executor().advance_clock(HUD_TIME);
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| r.shell.read(cx).hud()), None);
    assert!(!r.exists(cx, ids::ZOOM_HUD));
    // Out and reset, clamped at the bounds.
    r.press(cx, &chord("-"));
    r.press(cx, &chord("-"));
    assert_eq!(r.read_pane(cx, |p| p.font_size()), 12.0);
    r.press(cx, &chord("0"));
    assert_eq!(r.read_pane(cx, |p| p.font_size()), 13.0);
    assert_eq!(r.read_pane(cx, |p| p.size()), Some(before));
    cx.update(|cx| r.shell.update(cx, |s, cx| s.set_font_size(99.0, cx)));
    assert_eq!(cx.read(|cx| r.shell.read(cx).font_size()), 32.0);
}

#[gpui::test]
fn a_new_look_swaps_every_panes_palette_without_an_old_colour(cx: &mut TestAppContext) {
    use crate::theme::mode::ThemeMode;
    use keitora_terminal::themes::Palette;
    let r = open(cx, "normal");
    let pane = r.visible(cx).expect("a shown pane");
    let (before, _) = cx.update(|cx| pane.update(cx, |p, _| p.snapshots_for_test()));
    let version = cx.read(|cx| pane.read(cx).version_for_test());
    let nord = ThemeMode::Palette(Palette::Nord);
    cx.update(|cx| crate::theme::apply(nord, true, cx));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| r.shell.read(cx).terminal_theme().key), "nord");
    assert_eq!(cx.read(|cx| pane.read(cx).theme().key), "nord");
    assert!(cx.read(|cx| pane.read(cx).version_for_test()) > version);
    // The next draw is the whole screen in the new palette: no row is reused.
    let (shown, fresh) = cx.update(|cx| pane.update(cx, |p, _| p.snapshots_for_test()));
    assert_eq!(*shown, fresh);
    assert_ne!(*shown, *before, "the old palette's rows are gone");
    let old_bg = before.rows[0][0].bg;
    assert!(
        shown
            .rows
            .iter()
            .all(|row| row.iter().all(|c| c.bg != old_bg)),
        "a cell kept the old background"
    );
    // The same look again changes nothing.
    let version = cx.read(|cx| pane.read(cx).version_for_test());
    assert!(!cx.update(|cx| crate::theme::apply(nord, true, cx)));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| pane.read(cx).version_for_test()), version);
}

#[gpui::test]
fn a_chosen_mode_is_saved_and_system_follows_the_os(cx: &mut TestAppContext) {
    use crate::theme::mode::ThemeMode;
    use keitora_terminal::themes::Palette;
    let dir = TempDir::new("theme");
    let state = StateFile::at(dir.file());
    let r = open_with(cx, "normal", state.clone());
    r.settle(cx);
    let gruvbox = ThemeMode::Palette(Palette::Gruvbox);
    cx.update(|cx| crate::theme::choose_mode(gruvbox, &state, cx));
    cx.run_until_parked();
    assert_eq!(state.load_appearance().theme, Some(gruvbox));
    assert_eq!(
        cx.read(|cx| r.shell.read(cx).terminal_theme().key),
        "gruvbox"
    );
    // System under a light OS, then the OS turns dark: the panes follow, the mode stays.
    cx.update(|cx| crate::theme::os_appearance(false, cx));
    cx.update(|cx| crate::theme::choose_mode(ThemeMode::System, &state, cx));
    cx.run_until_parked();
    assert_eq!(state.load_appearance().theme, Some(ThemeMode::System));
    assert_eq!(cx.read(|cx| r.shell.read(cx).terminal_theme().key), "light");
    std::fs::remove_file(dir.file()).unwrap();
    cx.update(|cx| crate::theme::os_appearance(true, cx));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| r.shell.read(cx).terminal_theme().key), "dark");
    assert!(!dir.file().exists(), "an OS change saves nothing");
}

// ── Hidden and cached panes ──────────────────────────────────────────────────

#[gpui::test]
fn an_evicted_panes_requests_no_longer_reach_the_shell(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let main = r.pane(cx, MAIN);
    let retry = |cx: &mut TestAppContext| {
        cx.update(|cx| main.update(cx, |p, cx| p.press(OverlayButton::Retry, cx)));
        cx.run_until_parked();
    };
    let reads = r.mock.daemon_status_reads();
    retry(cx);
    assert!(r.mock.daemon_status_reads() > reads, "a held pane is heard");
    for lane in ["alpha", "bravo", "charlie"] {
        r.click(cx, ids::lane("my-game", lane));
    }
    cx.update(|cx| {
        r.model
            .update(cx, |v, cx| v.select_lane("shared-tools", "main", cx))
    });
    cx.run_until_parked();
    r.settle(cx);
    assert!(
        cx.read(|cx| r.shell.read(cx).pane(MAIN).is_none()),
        "evicted"
    );
    let reads = r.mock.daemon_status_reads();
    retry(cx);
    assert_eq!(
        r.mock.daemon_status_reads(),
        reads,
        "its subscription went with it"
    );
}

#[gpui::test]
fn a_hidden_pane_parses_without_notifying(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::lane("my-game", "alpha"));
    let main = r.pane(cx, MAIN);
    let notified = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let n = Arc::clone(&notified);
    let _sub = cx.update(|cx| {
        cx.observe(&main, move |_, _| {
            n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })
    });
    r.term.push_output(MAIN, &["while hidden"]);
    cx.run_until_parked();
    r.frame(cx);
    assert_eq!(notified.load(std::sync::atomic::Ordering::SeqCst), 0);
    let parsed = cx.read(|cx| {
        let p = main.read(cx);
        (0..60).any(|i| p.model().row_text(i) == "while hidden")
    });
    assert!(parsed, "the hidden pane kept parsing");
    // Shown again: drawn with what arrived while hidden.
    r.click(cx, ids::lane("my-game", "main"));
    assert!(r.painted(cx).iter().any(|t| t == "while hidden"));
}

#[gpui::test]
fn rail_updates_never_re_render_the_cached_pane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let pane = r.visible(cx).unwrap();
    r.frame(cx);
    let before = cx.read(|cx| pane.read(cx).renders());
    // Open and close groups, and let the mock world tick: the rail re-renders, the
    // terminal (same bounds, not notified) does not.
    for key in ["proj", "shared-tools", "proj"] {
        cx.update(|cx| r.model.update(cx, |v, cx| v.toggle_group(key, cx)));
        r.frame(cx);
    }
    for _ in 0..3 {
        r.mock.tick();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(70));
        r.frame(cx);
    }
    assert_eq!(cx.read(|cx| pane.read(cx).renders()), before);
    // Terminal output re-renders the pane.
    r.term.push_output(MAIN, &["fresh output"]);
    cx.run_until_parked();
    r.frame(cx);
    assert!(cx.read(|cx| pane.read(cx).renders()) > before);
}

// ── Keys, clipboard and paste ────────────────────────────────────────────────

impl Rig {
    /// `lane`'s calls since `from`.
    fn calls_since(&self, lane: &str, from: usize) -> Vec<MockCall> {
        self.term.calls(lane).split_off(from)
    }

    fn n_calls(&self, lane: &str) -> usize {
        self.term.calls(lane).len()
    }

    fn type_text(&self, cx: &mut TestAppContext, text: &str) {
        self.act(cx, |w, cx| w.input(text, cx));
    }

    fn input_line(&self, lane: &str) -> String {
        self.term
            .visible_text(lane)
            .into_iter()
            .rev()
            .find(|t| !t.trim().is_empty())
            .unwrap_or_default()
    }

    fn pastes_since(&self, lane: &str, from: usize) -> Vec<String> {
        self.calls_since(lane, from)
            .into_iter()
            .filter_map(|c| match c {
                MockCall::Paste(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    fn pane_bounds(&self, cx: &mut TestAppContext, lane: &str) -> Bounds<gpui::Pixels> {
        self.bounds(cx, ids::pane(lane))
    }

    /// Print `n` numbered lines into `lane`, so there is history to scroll.
    fn fill_history(&self, cx: &mut TestAppContext, lane: &str, n: usize) {
        let lines: Vec<String> = (1..=n).map(|i| format!("out {i}")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        self.term.push_output(lane, &refs);
        self.settle(cx);
    }

    fn live_pill(&self, cx: &mut TestAppContext) -> bool {
        self.read_pane(cx, |p| p.live_pill())
    }

    /// Rows the shown pane's view sits above its live tail.
    fn view_offset(&self, cx: &mut TestAppContext) -> usize {
        self.read_pane(cx, |p| p.model().display_offset())
    }

    /// Key bytes `lane`'s shell got since `from`.
    fn bytes_since(&self, lane: &str, from: usize) -> Vec<Vec<u8>> {
        self.calls_since(lane, from)
            .into_iter()
            .filter_map(|c| match c {
                MockCall::Bytes(b) => Some(b),
                _ => None,
            })
            .collect()
    }
}

fn block(text: &str) -> String {
    keitora_term::paste::paste_block(text).unwrap()
}

#[gpui::test]
fn typed_text_echoes_once_through_the_input_handler(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let from = r.n_calls(MAIN);
    r.type_text(cx, "ab");
    // Text comes through the input handler only: one Input per key, never Bytes too.
    assert_eq!(
        r.calls_since(MAIN, from),
        vec![MockCall::Input("a".into()), MockCall::Input("b".into())]
    );
    assert_eq!(r.input_line(MAIN), r"C:\Users\x\my-game\main>ab");
    // Named keys go through the encoder; Tab is the pane's, not the window root's.
    let from = r.n_calls(MAIN);
    r.press(cx, "tab");
    r.press(cx, "backspace");
    r.press(cx, "up");
    assert_eq!(
        r.calls_since(MAIN, from),
        vec![
            MockCall::Bytes(b"\t".to_vec()),
            MockCall::Bytes(b"\x7f".to_vec()),
            MockCall::Bytes(b"\x1b[A".to_vec()),
        ]
    );
    let focus = r.read_pane(cx, |p| p.focus_handle().clone());
    r.win(cx, |w, _| {
        assert!(focus.is_focused(w), "Tab kept the focus")
    });
    r.press(cx, "enter");
    assert!(r.painted(cx).iter().any(|t| t.ends_with(">a")));
}

#[gpui::test]
fn app_chords_never_reach_the_terminal(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let from = r.n_calls(MAIN);
    r.press(cx, &chord("="));
    r.press(cx, &chord("0"));
    r.press(cx, &chord("2"));
    assert_eq!(r.visible_lane(cx).as_deref(), Some(ALPHA));
    let since = r.calls_since(MAIN, from);
    assert!(
        since.iter().all(|c| matches!(c, MockCall::Resize(_))),
        "only the zoom's resizes: {since:?}"
    );
    assert!(r
        .term
        .calls(ALPHA)
        .iter()
        .all(|c| !matches!(c, MockCall::Input(_) | MockCall::Bytes(_))));
}

#[gpui::test]
fn ctrl_c_without_a_selection_is_sigint(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.type_text(cx, "sleep");
    let from = r.n_calls(MAIN);
    r.press(cx, "ctrl-c");
    assert_eq!(r.calls_since(MAIN, from), vec![MockCall::Bytes(vec![3])]);
    assert!(r.painted(cx).iter().any(|t| t.ends_with(">sleep^C")));
    // An Alt (AltGr) chord is no clipboard action: Ctrl+Alt+V never pastes.
    cx.write_to_clipboard(ClipboardItem::new_string("nope".into()));
    let from = r.n_calls(MAIN);
    r.press(cx, "ctrl-alt-v");
    assert!(r.pastes_since(MAIN, from).is_empty());
}

// Off Windows the terminal chords are keys for the shell: Ctrl+V is verbatim insert,
// and Ctrl+C is SIGINT even over a selection.
#[cfg(not(windows))]
#[gpui::test]
fn off_windows_the_clipboard_chords_reach_the_shell(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    cx.write_to_clipboard(ClipboardItem::new_string("nope".into()));
    for key in ["ctrl-v", "ctrl-shift-v"] {
        let from = r.n_calls(MAIN);
        r.press(cx, key);
        assert!(r.pastes_since(MAIN, from).is_empty(), "{key} never pastes");
        assert!(
            !r.calls_since(MAIN, from).is_empty(),
            "{key} reaches the shell"
        );
    }
    let (from, to) = (r.edge(cx, 0, 0), r.edge(cx, 9, 3));
    r.drag_select(cx, from, to);
    let from = r.n_calls(MAIN);
    r.press(cx, "ctrl-c");
    assert_eq!(r.calls_since(MAIN, from), vec![MockCall::Bytes(vec![3])]);
    assert_eq!(r.clipboard(cx).as_deref(), Some("nope"), "nothing copied");
}

// On a Mac, Cmd+C copies a selection (and never reaches the shell), Cmd+V pastes, and
// Ctrl+C stays the interrupt.
#[cfg(target_os = "macos")]
#[gpui::test]
fn cmd_c_copies_and_cmd_v_pastes_on_a_mac(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.type_text(cx, "echo hi");
    cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    // No selection: nothing is sent and the clipboard stays.
    let from = r.n_calls(MAIN);
    r.press(cx, "cmd-c");
    assert!(r.calls_since(MAIN, from).is_empty());
    assert_eq!(r.clipboard(cx).as_deref(), Some("before"));
    // A selection is copied, then cleared.
    let (a, b) = (r.edge(cx, 0, 0), r.edge(cx, 9, 3));
    r.drag_select(cx, a, b);
    let from = r.n_calls(MAIN);
    r.press(cx, "cmd-c");
    assert!(r.calls_since(MAIN, from).is_empty(), "no key for the shell");
    let copied = r.clipboard(cx).unwrap();
    assert_ne!(copied, "before");
    let from = r.n_calls(MAIN);
    r.press(cx, "cmd-c");
    assert!(r.calls_since(MAIN, from).is_empty());
    assert_eq!(r.clipboard(cx), Some(copied), "the selection was cleared");
    // Cmd+V pastes.
    cx.write_to_clipboard(ClipboardItem::new_string("pasted".into()));
    let from = r.n_calls(MAIN);
    r.press(cx, "cmd-v");
    assert_eq!(r.pastes_since(MAIN, from), vec![block("pasted")]);
    // Ctrl+C is still the interrupt.
    let from = r.n_calls(MAIN);
    r.press(cx, "ctrl-c");
    assert_eq!(r.calls_since(MAIN, from), vec![MockCall::Bytes(vec![3])]);
}

#[gpui::test]
fn ctrl_v_pastes_normalised_text(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    cx.write_to_clipboard(ClipboardItem::new_string("echo a\nb\r\nc".into()));
    let from = r.n_calls(MAIN);
    r.paste(cx);
    assert_eq!(r.pastes_since(MAIN, from), vec![block("echo a\rb\rc")]);
    if cfg!(windows) {
        let from = r.n_calls(MAIN);
        r.press(cx, "ctrl-shift-v");
        assert_eq!(r.pastes_since(MAIN, from), vec![block("echo a\rb\rc")]);
    }
    // Nothing is pasted into a pane that isn't running.
    r.term.exit(MAIN);
    r.settle(cx);
    let from = r.n_calls(MAIN);
    r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.press("ctrl-v", cx);
    });
    cx.run_until_parked();
    assert_eq!(r.n_calls(MAIN), from);
}

// The stream writes input verbatim, so the pane brackets a paste itself, and
// only while the terminal asked for bracketed paste; an embedded end marker
// never survives either way.
#[gpui::test]
fn a_paste_is_bracketed_only_while_the_terminal_asks_for_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let pane = r.visible(cx).unwrap();
    assert!(
        r.read_pane(cx, |p| p.model().bracketed_paste()),
        "the shell turned bracketed paste on"
    );
    let from = r.n_calls(MAIN);
    cx.update(|cx| pane.update(cx, |p, cx| p.paste_text("echo a\x1b[201~b\n", cx)));
    r.catch_up(cx);
    assert_eq!(r.pastes_since(MAIN, from), vec![block("echo ab\r")]);
    // The app turns it off: the same kind of paste goes as plain input.
    r.term.push_bytes(MAIN, b"\x1b[?2004l");
    r.catch_up(cx);
    assert!(!r.read_pane(cx, |p| p.model().bracketed_paste()));
    let from = r.n_calls(MAIN);
    cx.update(|cx| pane.update(cx, |p, cx| p.paste_text("echo c\x1b[201~d\n", cx)));
    r.catch_up(cx);
    assert_eq!(
        r.calls_since(MAIN, from),
        vec![MockCall::Bytes(b"echo cd\r".to_vec())]
    );
    // Over the cap once stripped and bracketed: refused, never sent.
    let big = format!("\x1b[A{}", "x".repeat(keitora_term::paste::PASTE_LIMIT));
    let from = r.n_calls(MAIN);
    cx.update(|cx| pane.update(cx, |p, cx| p.paste_text(&big, cx)));
    r.catch_up(cx);
    assert_eq!(r.n_calls(MAIN), from, "never sent");
    let toast = r.notice(cx).expect("a toast");
    assert!(toast.body.starts_with("Paste refused:"), "{}", toast.body);
}

// A Scratch pane's readiness is the cmd ready gate, run on the pane's own
// model: the switch to cmd at once, the marker command at the first mark, the
// marker seen in the pane's output, then the clear; only then does it run.
#[gpui::test]
fn the_pane_runs_the_ready_gate_on_its_own_model(cx: &mut TestAppContext) {
    use keitora_terminal::source::{gate_cmd, GateTiming, CLEAR_AFTER_GATE, CMD_SWITCH};
    let r = open_with(cx, "normal", StateFile::memory());
    let timing = GateTiming {
        first: Duration::from_millis(100),
        second: Duration::from_millis(400),
        deadline: Duration::from_secs(5),
    };
    r.term.gate_next_open(MAIN, 7, timing);
    for _ in 0..4 {
        r.frame(cx);
    }
    assert_eq!(r.status(cx), Some(Status::Attaching));
    let calls = r.term.calls(MAIN);
    assert!(matches!(calls[0], MockCall::Takeover(_)), "{calls:?}");
    assert_eq!(
        calls[1..],
        [MockCall::Bytes(CMD_SWITCH.as_bytes().to_vec())],
        "only the switch to cmd so far"
    );
    // Input is held back while the gate runs.
    let pane = r.visible(cx).unwrap();
    assert!(!cx.update(|cx| pane.update(cx, |p, cx| p.send_text("x", cx))));
    cx.executor().advance_clock(Duration::from_millis(150));
    r.frame(cx);
    r.frame(cx);
    assert_eq!(r.status(cx), Some(Status::Running));
    assert_eq!(
        r.term.calls(MAIN)[2..],
        [
            MockCall::Bytes(gate_cmd(7).into_bytes()),
            MockCall::Bytes(CLEAR_AFTER_GATE.as_bytes().to_vec()),
        ]
    );
    // The clear took the marker off the screen.
    assert!(!r.painted(cx).iter().any(|t| t.contains("RDY_7")));
    // The second mark never fires once the gate passed.
    let n = r.n_calls(MAIN);
    cx.executor().advance_clock(Duration::from_secs(1));
    r.frame(cx);
    assert_eq!(r.n_calls(MAIN), n);
}

// A gate that never sees its marker by the deadline fails the pane.
#[gpui::test]
fn a_ready_gate_without_its_marker_fails_the_pane(cx: &mut TestAppContext) {
    use keitora_terminal::source::GateTiming;
    let r = open_with(cx, "normal", StateFile::memory());
    // The marks come after the deadline: the marker command is never typed.
    let timing = GateTiming {
        first: Duration::from_secs(10),
        second: Duration::from_secs(20),
        deadline: Duration::from_millis(200),
    };
    r.term.gate_next_open(MAIN, 2, timing);
    for _ in 0..4 {
        r.frame(cx);
    }
    assert_eq!(r.status(cx), Some(Status::Attaching));
    cx.executor().advance_clock(Duration::from_millis(250));
    r.frame(cx);
    assert_eq!(r.status(cx), Some(Status::SpawnFailed));
    assert!(r
        .texts(cx)
        .contains(&keitora_terminal::ready_gate::NOT_READY.to_string()));
}

#[gpui::test]
fn a_paste_over_the_cap_is_refused_with_a_toast(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.activate(cx);
    let big = "x".repeat(keitora_term::paste::PASTE_LIMIT);
    cx.write_to_clipboard(ClipboardItem::new_string(big));
    let from = r.n_calls(MAIN);
    r.paste(cx);
    assert!(r.pastes_since(MAIN, from).is_empty(), "never sent");
    let toast = r.notice(cx).expect("a toast");
    assert_eq!(toast.kind, ToastKind::Error);
    assert!(toast.body.starts_with("Paste refused:"), "{}", toast.body);
    assert!(r.exists(cx, ids::TOAST_NOTICE));
    assert!(r.texts(cx).contains(&toast.body));
    // It goes by itself (the window is active, so its timer runs), or on its close button.
    cx.executor()
        .advance_clock(Duration::from_millis(crate::toast::queue::NOTICE_MS));
    r.settle(cx);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));
    r.paste(cx);
    assert!(r.exists(cx, ids::TOAST_NOTICE));
    r.click(cx, ids::TOAST_NOTICE_CLOSE);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));
}

// A paste the stream refuses (it ended before the pane read the end) says why.
#[gpui::test]
fn a_paste_that_fails_to_write_says_why(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let pane = r.visible(cx).unwrap();
    r.term.exit(MAIN);
    let start = Instant::now();
    while !r.read_pane(cx, |p| p.stream_refuses_input()) {
        assert!(start.elapsed() < Duration::from_secs(10), "never ended");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        r.status(cx),
        Some(Status::Running),
        "the end is not read yet"
    );
    cx.update(|cx| pane.update(cx, |p, cx| p.paste_text("echo x\n", cx)));
    let toast = r.notice(cx).expect("a toast");
    assert!(
        toast.body.starts_with("Paste failed") && toast.body.contains("ended"),
        "{}",
        toast.body
    );
    assert!(r.read_pane(cx, |p| p.write_error().is_some_and(|e| e.contains("ended"))));
    assert!(r.texts(cx).iter().any(|t| t.contains("ended")));
}

#[gpui::test]
fn an_image_paste_saves_the_image_and_pastes_its_path(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let bytes = b"\x89PNG\r\n\x1a\nnot really a png".to_vec();
    let image = Image::from_bytes(ImageFormat::Png, bytes.clone());
    cx.write_to_clipboard(ClipboardItem::new_image(&image));
    let from = r.n_calls(MAIN);
    r.paste(cx);
    r.catch_up(cx);
    let dir = r.clip.0.join("clip");
    let files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    let saved = &files[0];
    let name = saved.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with("paste-") && name.ends_with(".png"),
        "{name}"
    );
    assert_eq!(std::fs::read(saved).unwrap(), bytes);
    let path = saved.to_string_lossy().into_owned();
    let expected = keitora_terminal::file_drop::injection_text_for_paths(&[path]);
    assert!(expected.ends_with(' '));
    assert_eq!(r.pastes_since(MAIN, from), vec![block(&expected)]);

    // Text wins over an image.
    let both = ClipboardItem {
        entries: vec![
            ClipboardEntry::Image(image),
            ClipboardEntry::String(ClipboardString::new("words".into())),
        ],
    };
    cx.write_to_clipboard(both);
    let from = r.n_calls(MAIN);
    r.paste(cx);
    r.catch_up(cx);
    assert_eq!(r.pastes_since(MAIN, from), vec![block("words")]);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

    // Copied files paste as their quoted paths.
    let files = ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
            vec![
                std::path::PathBuf::from(r"C:\Users\x\my file.txt"),
                std::path::PathBuf::from(r"D:\repos\proj\a.txt"),
            ]
            .into(),
        ))],
    };
    cx.write_to_clipboard(files);
    let from = r.n_calls(MAIN);
    r.paste(cx);
    assert_eq!(
        r.pastes_since(MAIN, from),
        vec![block(if cfg!(unix) {
            r"'C:'\\'Users'\\'x'\\'my file.txt' 'D:'\\'repos'\\'proj'\\'a.txt' "
        } else {
            r#""C:\Users\x\my file.txt" D:\repos\proj\a.txt "#
        })]
    );
}

fn drop_files(r: &Rig, cx: &mut TestAppContext, paths: &[&str]) {
    let at = r.pane_bounds(cx, MAIN).center();
    let paths = ExternalPaths(paths.iter().map(std::path::PathBuf::from).collect());
    r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.dispatch_event(
            FileDropEvent::Entered {
                position: at,
                paths,
            }
            .to_platform_input(),
            cx,
        );
        w.render_frame(cx);
        w.dispatch_event(
            FileDropEvent::Submit { position: at }.to_platform_input(),
            cx,
        );
        w.render_frame(cx);
    });
    r.catch_up(cx);
}

#[gpui::test]
fn a_file_drop_pastes_quoted_paths_only_while_running(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let from = r.n_calls(MAIN);
    drop_files(
        &r,
        cx,
        &[r"C:\Users\x\my game\shot.png", r"D:\scratch\b.txt"],
    );
    assert_eq!(
        r.pastes_since(MAIN, from),
        vec![block(if cfg!(unix) {
            r"'C:'\\'Users'\\'x'\\'my game'\\'shot.png' 'D:'\\'scratch'\\'b.txt' "
        } else {
            r#""C:\Users\x\my game\shot.png" D:\scratch\b.txt "#
        })]
    );
    // An ended pane takes no drop.
    r.term.exit(MAIN);
    r.settle(cx);
    let from = r.n_calls(MAIN);
    drop_files(&r, cx, &[r"D:\scratch\c.txt"]);
    assert_eq!(r.n_calls(MAIN), from);
}

#[gpui::test]
fn ime_composition_shows_marked_text_and_commits_once(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let pane = r.visible(cx).unwrap();
    let from = r.n_calls(MAIN);
    r.win(cx, |w, cx| {
        pane.update(cx, |p, cx| {
            p.replace_and_mark_text_in_range(None, "にほ", None, w, cx);
            assert_eq!(p.marked_text_range(w, cx), Some(0..2));
        })
    });
    assert_eq!(r.n_calls(MAIN), from, "a composition is not sent");
    r.win(cx, |w, cx| {
        pane.update(cx, |p, cx| {
            p.replace_text_in_range(None, "日本", w, cx);
            assert_eq!(p.marked_text_range(w, cx), None);
        })
    });
    r.catch_up(cx);
    assert_eq!(
        r.calls_since(MAIN, from),
        vec![MockCall::Input("日本".into())]
    );
}

// ── Scrolling and the live tail ──────────────────────────────────────────────

#[gpui::test]
fn shift_page_keys_page_the_views_history_and_the_alternate_screen_gets_page_keys(
    cx: &mut TestAppContext,
) {
    let r = open(cx, "normal");
    r.fill_history(cx, MAIN, 200);
    let page = usize::from(r.read_pane(cx, |p| p.size()).unwrap().rows) - 1;
    let from = r.n_calls(MAIN);
    r.press(cx, "shift-pageup");
    assert_eq!(r.view_offset(cx), page);
    r.press(cx, "shift-pageup");
    assert_eq!(r.view_offset(cx), 2 * page);
    r.press(cx, "shift-pagedown");
    assert_eq!(r.view_offset(cx), page);
    assert!(
        r.calls_since(MAIN, from).is_empty(),
        "the view is the pane's: nothing reaches the shell or herdr"
    );
    // A bare PageUp is the app's key.
    r.press(cx, "end");
    let from = r.n_calls(MAIN);
    r.press(cx, "pageup");
    assert_eq!(
        r.calls_since(MAIN, from),
        vec![MockCall::Bytes(b"\x1b[5~".to_vec())]
    );
    // The alternate screen keeps no history: Shift+Page keys go to the app.
    r.term.set_app_mode(MAIN, true, false);
    r.settle(cx);
    let from = r.n_calls(MAIN);
    r.press(cx, "shift-pageup");
    r.press(cx, "shift-pagedown");
    assert_eq!(
        r.bytes_since(MAIN, from),
        vec![b"\x1b[5~".to_vec(), b"\x1b[6~".to_vec()]
    );
    assert_eq!(r.view_offset(cx), 0);
}

fn wheel(r: &Rig, cx: &mut TestAppContext, delta: ScrollDelta, modifiers: Modifiers) {
    let at = r.pane_bounds(cx, MAIN).center();
    r.win(cx, |w, cx| {
        w.dispatch_event(
            ScrollEvent {
                position: at,
                delta,
                modifiers,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    });
}

#[gpui::test]
fn the_wheel_scrolls_the_view_at_once_and_sums_pixels_into_lines(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.fill_history(cx, MAIN, 200);
    let none = Modifiers::default();
    let from = r.n_calls(MAIN);
    wheel(&r, cx, ScrollDelta::Lines(point(0., 3.)), none);
    wheel(&r, cx, ScrollDelta::Lines(point(0., 2.)), none);
    assert_eq!(r.view_offset(cx), 5, "no frame or round trip to wait for");
    // Pixels go by the row height (17 px): 10 px is held, 10 more makes a line.
    wheel(&r, cx, ScrollDelta::Pixels(point(px(0.), px(10.))), none);
    assert_eq!(r.view_offset(cx), 5);
    wheel(&r, cx, ScrollDelta::Pixels(point(px(0.), px(10.))), none);
    assert_eq!(r.view_offset(cx), 6);
    // Down, then up.
    wheel(&r, cx, ScrollDelta::Lines(point(0., -4.)), none);
    wheel(&r, cx, ScrollDelta::Lines(point(0., 1.)), none);
    assert_eq!(r.view_offset(cx), 3);
    // Never below the live tail.
    wheel(&r, cx, ScrollDelta::Lines(point(0., -40.)), none);
    assert_eq!(r.view_offset(cx), 0);
    assert!(
        r.calls_since(MAIN, from).is_empty(),
        "nothing left the pane"
    );
    // Ctrl+wheel is not the terminal's, and doesn't zoom either.
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    wheel(&r, cx, ScrollDelta::Lines(point(0., 3.)), ctrl);
    assert_eq!(r.view_offset(cx), 0);
    assert_eq!(cx.read(|cx| r.shell.read(cx).font_size()), 13.0);
}

// The terminal's modes decide where a wheel step goes: arrow keys on the
// alternate screen, mouse reports (with the cell under the pointer and the
// modifier bits) under mouse reporting.
#[gpui::test]
fn the_wheel_goes_to_the_app_as_arrows_or_mouse_reports_by_mode(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.fill_history(cx, MAIN, 200);
    let b = r.pane_bounds(cx, MAIN);
    let at = b.center();
    // The grid starts at the host inset (8 px, 6 px); cells are 7.8 × 17.
    let col = ((f32::from(at.x - b.origin.x) - 8.0) / 7.8).floor() as u8;
    let row = ((f32::from(at.y - b.origin.y) - 6.0) / 17.0).floor() as u8;
    let none = Modifiers::default();
    r.term.set_app_mode(MAIN, true, false);
    r.settle(cx);
    let from = r.n_calls(MAIN);
    wheel(&r, cx, ScrollDelta::Lines(point(0., 2.)), none);
    wheel(&r, cx, ScrollDelta::Lines(point(0., -1.)), none);
    r.catch_up(cx);
    assert_eq!(
        r.bytes_since(MAIN, from),
        vec![b"\x1b[A\x1b[A".to_vec(), b"\x1b[B".to_vec()]
    );
    assert_eq!(r.view_offset(cx), 0);
    // Mouse reporting wins, in X10 here: button 64 up, 65 down, plus 4 for Shift.
    r.term.set_app_mode(MAIN, false, true);
    r.settle(cx);
    let from = r.n_calls(MAIN);
    wheel(&r, cx, ScrollDelta::Lines(point(0., 1.)), none);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    wheel(&r, cx, ScrollDelta::Lines(point(0., -1.)), shift);
    r.catch_up(cx);
    assert_eq!(
        r.bytes_since(MAIN, from),
        vec![
            vec![0x1b, b'[', b'M', 32 + 64, 33 + col, 33 + row],
            vec![0x1b, b'[', b'M', 32 + 69, 33 + col, 33 + row],
        ]
    );
    assert_eq!(r.view_offset(cx), 0, "the view never moved");
}

// ── History window and archive ───────────────────────────────────────────────

impl Rig {
    /// Frames until `done` holds for the shown pane's model (the stream's own
    /// threads deliver history chunks).
    fn wait_model(
        &self,
        cx: &mut TestAppContext,
        done: impl Fn(&keitora_term::model::TermModel) -> bool,
    ) {
        let start = Instant::now();
        loop {
            self.frame(cx);
            if self.read_pane(cx, |p| done(p.model())) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "the model never got there"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

// The stream asks for the configured history window, read when the pane opens:
// 500 rows by default, and what the state file says otherwise.
#[gpui::test]
fn the_stream_asks_for_the_configured_history_window(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert_eq!(r.term.hello_windows(MAIN), [500]);
    let dir = TempDir::new("history-window");
    std::fs::create_dir_all(dir.file().parent().unwrap()).unwrap();
    std::fs::write(dir.file(), r#"{"terminal.snapshot_history_rows": 1200}"#).unwrap();
    let r = open_with(cx, "normal", StateFile::at(dir.file()));
    r.settle(cx);
    assert_eq!(r.term.hello_windows(MAIN), [1200]);
}

// The window rows a Snapshot could not carry fill the archive by themselves; a
// scroll to its top fetches the next older chunk, which lands above without
// moving the view, and a selection on screen moves down with its text.
#[gpui::test]
fn scrolling_to_the_top_of_the_archive_fetches_older_history(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.term.serve_history(MAIN, 3000, 0);
    r.wait_model(cx, |m| m.archive().len() == 500);
    assert_eq!(r.term.history_requests(MAIN), [(3000, 500)]);
    assert_eq!(r.view_offset(cx), 0, "the fill moved nothing");
    // Up through the model's history into the archive, to its top: the chunk
    // above is asked for at once, and lands without moving the view.
    for _ in 0..50 {
        if r.row_text(cx, 0) == "row 2500" {
            break;
        }
        wheel(&r, cx, ScrollDelta::Lines(point(0., 100.)), no_mods());
    }
    assert_eq!(r.row_text(cx, 0), "row 2500");
    let offset = r.view_offset(cx);
    let at = r.cell(cx, 1, 1);
    r.multi_click(cx, at, 3);
    assert_eq!(r.selected(cx).as_deref(), Some("row 2501"));
    r.wait_model(cx, |m| m.archive().len() == 1000);
    assert_eq!(r.term.history_requests(MAIN), [(3000, 500), (2500, 500)]);
    assert_eq!(r.view_offset(cx), offset);
    assert_eq!(r.row_text(cx, 0), "row 2500", "the view stayed on its text");
    assert_eq!(r.selected(cx).as_deref(), Some("row 2501"));
    assert_eq!(
        r.read_pane(cx, |p| p.selection_cells())
            .first()
            .map(|c| c.0),
        Some(1)
    );
    // Nothing more is asked until the view reaches the new top.
    wheel(&r, cx, ScrollDelta::Lines(point(0., -3.)), no_mods());
    wheel(&r, cx, ScrollDelta::Lines(point(0., 2.)), no_mods());
    r.frame(cx);
    assert_eq!(r.term.history_requests(MAIN).len(), 2);
}

#[gpui::test]
fn the_live_pill_shows_while_the_view_is_scrolled_back(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.fill_history(cx, MAIN, 200);
    assert!(!r.live_pill(cx));
    r.press(cx, "shift-pageup");
    assert!(r.live_pill(cx), "at once: the view is the pane's own");
    assert!(r.exists(cx, ids::pane_live(MAIN)));
    // The pill jumps to the live tail and leaves the keyboard in the pane.
    r.click(cx, ids::pane_live(MAIN));
    assert_eq!(r.view_offset(cx), 0);
    assert!(!r.live_pill(cx));
    assert!(!r.exists(cx, ids::pane_live(MAIN)));
    let focus = r.read_pane(cx, |p| p.focus_handle().clone());
    r.win(cx, |w, _| assert!(focus.is_focused(w)));

    // End jumps too while the pill shows, and is not sent.
    r.press(cx, "shift-pageup");
    assert!(r.live_pill(cx));
    let from = r.n_calls(MAIN);
    r.press(cx, "end");
    assert_eq!(r.view_offset(cx), 0);
    assert!(r.calls_since(MAIN, from).is_empty());
    // Without the pill, End is the app's key.
    let from = r.n_calls(MAIN);
    r.press(cx, "end");
    assert_eq!(
        r.calls_since(MAIN, from),
        vec![MockCall::Bytes(b"\x1b[F".to_vec())]
    );

    // Output while scrolled back leaves the view on its text and the pill up.
    r.press(cx, "shift-pageup");
    let top = r.row_text(cx, 0);
    let at = r.view_offset(cx);
    r.term.push_output(MAIN, &["more 1", "more 2"]);
    r.settle(cx);
    assert!(r.live_pill(cx));
    assert_eq!(r.view_offset(cx), at + 2);
    assert_eq!(r.row_text(cx, 0), top);

    // Typing snaps back to live and hides the pill.
    r.type_text(cx, "x");
    assert!(!r.live_pill(cx));
    assert_eq!(r.view_offset(cx), 0);

    // A wheel scroll up shows it too.
    wheel(
        &r,
        cx,
        ScrollDelta::Lines(point(0., 3.)),
        Modifiers::default(),
    );
    assert_eq!(r.view_offset(cx), 3);
    assert!(r.live_pill(cx));
    assert!(r.exists(cx, ids::pane_live(MAIN)));
}

// Windows holds a jumped cursor back; the pane wakes itself at the hold's
// deadline and paints the settled cursor then, with no output in between.
#[cfg(windows)]
#[gpui::test]
fn a_held_cursor_is_painted_at_its_deadline_without_more_output(cx: &mut TestAppContext) {
    use keitora_term::cursor_hold::MAX_HOLD;
    let r = open(cx, "normal");
    let before = r.read_pane(cx, |p| p.model().cursor());
    assert!(before.0 > 0, "the prompt is below the top row");
    let shown = |cx: &mut TestAppContext| {
        let pane = r.pane(cx, MAIN);
        pane.update(cx, |p, _| p.shown_cursor())
    };
    assert_eq!(shown(cx), before);
    // An app parks the cursor at the top-left corner.
    r.term.push_bytes(MAIN, b"\x1b[1;1H");
    r.settle(cx);
    assert_eq!(r.read_pane(cx, |p| p.model().cursor()), (0, 0));
    assert_eq!(shown(cx), before, "held");
    let renders = r.read_pane(cx, |p| p.renders());
    cx.executor().advance_clock(MAX_HOLD);
    cx.run_until_parked();
    r.frame(cx);
    assert!(r.read_pane(cx, |p| p.renders()) > renders, "it woke itself");
    assert_eq!(shown(cx), (0, 0));
}

#[gpui::test]
fn shutdown_drops_the_last_reference_to_a_live_source(cx: &mut TestAppContext) {
    let r = open_source(cx, "normal", StateFile::memory(), true);
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::Running));
    let pane = r.visible(cx).unwrap();
    let weak = cx.read(|cx| pane.read(cx).source_weak());
    assert!(weak.upgrade().is_some());
    cx.update(|cx| r.shell.update(cx, |s, cx| s.shutdown(cx)));
    // Dropping a Scratch source closes its panes, so nothing may keep it alive.
    assert!(
        weak.upgrade().is_none(),
        "the shell held the only strong reference"
    );
    assert!(r.term.lanes().is_empty());
}

// ── Eager present ────────────────────────────────────────────────────────────

/// Counts the pump batches that changed a pane's model (one `model_applied` each).
#[cfg(windows)]
#[derive(Default)]
struct Batches(std::cell::Cell<u32>);

#[cfg(windows)]
impl PaneObserver for Batches {
    fn model_applied(&self, _: &keitora_term::model::TermModel, _: Instant, _: u64) {
        self.0.set(self.0.get() + 1);
    }
}

// The kicker hears about each pump batch that changed a shown pane exactly once,
// and nothing for a hidden pane's batches or for wakes that changed nothing.
#[cfg(windows)]
#[gpui::test]
fn the_eager_kicker_hears_once_per_changed_batch_only_while_shown(cx: &mut TestAppContext) {
    use crate::present::EagerPresent;
    let r = open(cx, "normal");
    let main = r.pane(cx, MAIN);
    let eager = EagerPresent::detached();
    let batches = Rc::new(Batches::default());
    let hooked: Rc<dyn PaneObserver> = batches.clone();
    cx.update(|cx| {
        main.update(cx, |p, _| {
            p.set_eager(Some(eager.clone()));
            p.observe(hooked.clone());
        })
    });
    // Frames with no output: no batch changed anything, so no kick.
    r.frame(cx);
    r.frame(cx);
    assert_eq!((batches.0.get(), eager.outputs()), (0, 0));
    // Shown: one kick per changed batch, however the output was split.
    for line in ["one", "two", "three"] {
        r.term.push_output(MAIN, &[line]);
        r.catch_up(cx);
    }
    r.frame(cx);
    let shown = batches.0.get();
    assert!(shown >= 3, "each push is its own batch: {shown}");
    assert_eq!(eager.outputs(), shown);
    // Hidden: its batches still change the model, but nothing is kicked.
    r.click(cx, ids::lane("my-game", "alpha"));
    r.term.push_output(MAIN, &["while hidden"]);
    r.catch_up(cx);
    r.frame(cx);
    assert!(batches.0.get() > shown, "the hidden pane kept parsing");
    assert_eq!(eager.outputs(), shown);
    cx.update(|cx| main.update(cx, |p, _| p.unobserve(&hooked)));
}

// ── The typing latency probe ─────────────────────────────────────────────────

#[gpui::test]
fn the_typing_probe_times_each_key_to_its_paint(cx: &mut TestAppContext) {
    use keitora_probe::typing::{TypingRun, DROP_TIMEOUT};
    let r = open(cx, "normal");
    let pane = r.visible(cx).unwrap();
    let start = r
        .read_pane(cx, |p| typing_start(p.model()))
        .expect("at the prompt");
    assert_eq!(start.col, r"C:\Users\x\my-game\main>".len());
    let keys: Vec<char> = "abc".chars().collect();
    let probe = Rc::new(TypingProbe::default());
    probe.begin(TypingRun::new(&keys, start, DROP_TIMEOUT));
    let hooked: Rc<dyn PaneObserver> = probe.clone();
    cx.update(|cx| pane.update(cx, |p, _| p.observe(hooked.clone())));
    for (i, &ch) in keys.iter().enumerate() {
        cx.update(|cx| pane.update(cx, |p, cx| probe.type_key(p, i, ch, None, cx)));
        r.catch_up(cx);
    }
    assert!(probe.tick(std::time::Instant::now()));
    // Echoed, but not painted until a frame has drawn the pane and presented.
    assert!(!probe.all_painted());
    r.frame(cx);
    r.frame(cx);
    assert!(probe.all_painted());
    cx.update(|cx| pane.update(cx, |p, _| p.unobserve(&hooked)));
    let (run, trace) = probe.take().unwrap();
    assert_eq!((run.echoed(), run.dropped()), (3, 0));
    let hops = run.hops();
    for hop in ["t0_to_stdin", "t0_to_echo_frame", "t0_to_painted"] {
        assert_eq!(hops.get(hop).map(Vec::len), Some(3), "{hop}: {hops:?}");
    }
    // The frame trace joined every key to its wake and to the draw that showed it,
    // through that draw's `Present` (the gated hop).
    let ui = trace.hops(run.records());
    for hop in [
        "ui_read_to_wake",
        "ui_applied_to_render",
        "ui_read_to_presented",
    ] {
        assert_eq!(ui.get(hop).map(Vec::len), Some(3), "{hop}: {ui:?}");
    }
    assert!(r.input_line(MAIN).ends_with(">abc"));
    // Unhooked: frames go by without it.
    r.term.push_output(MAIN, &["later"]);
    r.settle(cx);
    assert_eq!(Rc::strong_count(&probe), 2, "the probe and its hook only");
}

// ── The drive's waits ────────────────────────────────────────────────────────

#[gpui::test]
fn load_panes_open_on_waits_woken_by_the_panes_themselves(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let shell = r.shell.clone();
    let opened = r.drive(
        cx,
        |mut cx| async move {
            let wake = Wake::new(&shell, &mut cx);
            open_load_panes(&shell, 2, &wake, &mut cx).await
        },
        |_, _| {},
    );
    let panes = opened.expect("two load panes");
    let lanes: Vec<String> = panes
        .iter()
        .map(|p| cx.read(|cx| p.read(cx).lane().to_string()))
        .collect();
    assert_eq!(lanes, vec![ALPHA, "my-game/bravo"]);
    assert_eq!(
        r.visible_lane(cx).as_deref(),
        Some(MAIN),
        "back on the typed lane"
    );
    assert_eq!(cx.read(|cx| r.shell.read(cx).lanes()).len(), 3);
}

#[gpui::test]
fn eligible_lanes_filters_terminated_and_typed(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let shell = r.shell.clone();
    let lanes = r.drive(
        cx,
        |mut cx| async move { eligible_lanes(&shell, &mut cx) },
        |_, _| {},
    );
    let keys: Vec<String> = lanes.iter().map(|(p, w)| format!("{p}/{w}")).collect();
    // The shown lane is left out; the rest come in rail order.
    assert!(!keys.contains(&MAIN.to_string()), "{keys:?}");
    assert_eq!(keys[..2], [ALPHA.to_string(), "my-game/bravo".to_string()]);
    // No terminated or missing lane is offered.
    let model = r.model.clone();
    let (terminated, offered_terminated) = cx.read(|cx| {
        let props = model.read(cx).store().props().to_vec();
        let terminated: Vec<String> = props
            .iter()
            .flat_map(|p| {
                p.group
                    .lanes
                    .iter()
                    .filter(|l| l.terminated)
                    .map(|l| format!("{}/{}", p.group.key, l.name))
                    .collect::<Vec<_>>()
            })
            .collect();
        let offered = terminated.iter().any(|t| keys.contains(t));
        (terminated, offered)
    });
    assert!(!offered_terminated, "{terminated:?} in {keys:?}");
    // The pure filter, with nothing shown, offers the shown lane too.
    let all = cx.read(|cx| super::probe::eligible_in(model.read(cx).store().props(), None));
    assert_eq!(all.len(), lanes.len() + 1);
}

#[gpui::test]
fn a_timed_out_switch_goes_back_to_the_typed_lane_before_the_next(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    // Switching project takes ticks, and the mock world does not tick for the first
    // six seconds: the first lane in another project cannot show in time.
    r.mock.set_cold_ticks(2);
    let shell = r.shell.clone();
    let mock = r.mock.clone();
    let opened = r.drive(
        cx,
        |mut cx| async move {
            let wake = Wake::new(&shell, &mut cx);
            open_load_panes(&shell, 3, &wake, &mut cx).await
        },
        move |step, cx| {
            if step >= 120 {
                mock.tick();
                cx.run_until_parked();
            }
        },
    );
    let switches: Vec<String> = r
        .mock
        .action_log()
        .into_iter()
        .filter_map(|l| match l.action {
            Action::SetActiveProject { key } => Some(key),
            _ => None,
        })
        .collect();
    let first = switches
        .iter()
        .position(|k| k == "shared-tools")
        .expect("a switch to another project");
    assert_eq!(
        switches.get(first + 1).map(String::as_str),
        Some("my-game"),
        "the typed lane's project was selected again first: {switches:?}"
    );
    let panes = opened.expect("three load panes");
    assert_eq!(panes.len(), 3);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    let lanes = cx.read(|cx| r.shell.read(cx).lanes());
    assert!(
        !lanes.contains(&"shared-tools/main".to_string()),
        "the timed-out lane never took a slot: {lanes:?}"
    );
}

// ── The private patched server ───────────────────────────────────────────────

fn open_isolated(cx: &mut TestAppContext, server: &FakeServer, refuse: Option<&str>) -> Rig {
    let server = server.clone();
    let refuse = refuse.map(str::to_string);
    let mut r = open_terminals(cx, "normal", StateFile::memory(), move |term| {
        isolated::start(&FakeBoot {
            server,
            source: term.clone(),
            refuse,
        })
    });
    r.streams = Some(r.term.clone());
    r.frame(cx);
    r
}

#[gpui::test]
fn a_started_private_server_runs_the_panes_and_is_torn_down_on_shutdown(cx: &mut TestAppContext) {
    let server = FakeServer::default();
    let r = open_isolated(cx, &server, None);
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::Running));
    assert!(!r.exists(cx, ids::STAGE_ERROR));
    assert_eq!(
        cx.read(|cx| r.shell.read(cx).server_start()),
        Some(serde_json::json!({ "server": "fake" }))
    );
    // The watch waits on a healthy server without tearing it down.
    for _ in 0..3 {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
    assert_eq!(server.teardowns(), 0);
    // Shutdown closes the panes (the source with them), then tears the server down
    // once; a second shutdown, as the window close after a drive does, is a no-op.
    let pane = r.visible(cx).unwrap();
    let weak = cx.read(|cx| pane.read(cx).source_weak());
    cx.update(|cx| r.shell.update(cx, |s, cx| s.shutdown(cx)));
    assert!(
        weak.upgrade().is_none(),
        "the source went before the teardown"
    );
    assert!(r.term.lanes().is_empty());
    assert_eq!(server.teardowns(), 1);
    assert!(cx
        .read(|cx| r.shell.read(cx).server_report())
        .is_some_and(|rep| rep.clean));
    cx.update(|cx| r.shell.update(cx, |s, cx| s.shutdown(cx)));
    // The server's exit after its teardown is not a failure.
    server.kill("exited after the teardown");
    cx.run_until_parked();
    assert_eq!(server.teardowns(), 1);
    assert!(cx.read(|cx| r.shell.read(cx).stage_error().is_none()));
}

#[gpui::test]
fn a_refused_start_is_the_stage_error_and_opens_no_pane(cx: &mut TestAppContext) {
    let server = FakeServer::default();
    let r = open_isolated(cx, &server, Some("isolated pipe in use"));
    assert!(r.exists(cx, ids::STAGE_ERROR));
    assert!(r
        .texts(cx)
        .iter()
        .any(|t| t.contains("did not start") && t.contains("isolated pipe in use")));
    assert!(r.visible(cx).is_none());
    assert!(!r.exists(cx, ids::STAGE_PANE));
    // Selecting another lane still opens nothing: there is no server, and never a
    // fallback to the live one.
    r.click(cx, ids::lane("my-game", "alpha"));
    r.frame(cx);
    assert!(r.visible(cx).is_none());
    assert!(cx.read(|cx| r.shell.read(cx).lanes()).is_empty());
    assert!(r.term.lanes().is_empty());
    assert_eq!(server.teardowns(), 0, "nothing was started");
}

#[gpui::test]
fn a_failed_server_check_shows_the_error_closes_the_panes_and_tears_down(cx: &mut TestAppContext) {
    let server = FakeServer::default();
    let r = open_isolated(cx, &server, None);
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::Running));
    // The exit message arrives: no clock has to pass.
    server.kill("isolated server exited (Some(1))");
    cx.run_until_parked();
    r.frame(cx);
    assert_eq!(server.teardowns(), 1);
    assert!(r.exists(cx, ids::STAGE_ERROR));
    assert!(cx
        .read(|cx| r.shell.read(cx).stage_error().map(str::to_string))
        .is_some_and(|e| e.contains("exited")));
    assert!(r.visible(cx).is_none());
    assert!(r.term.lanes().is_empty(), "every pane was closed");
    // No pane opens afterwards, and the watch has stopped.
    r.click(cx, ids::lane("my-game", "alpha"));
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert!(r.visible(cx).is_none());
    assert_eq!(server.teardowns(), 1);
}

#[gpui::test]
fn closing_the_window_without_a_shutdown_still_tears_down(cx: &mut TestAppContext) {
    let server = FakeServer::default();
    let r = open_isolated(cx, &server, None);
    r.settle(cx);
    let Rig { handle, shell, .. } = r;
    drop(shell);
    cx.update_window(handle, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        server.teardowns(),
        1,
        "dropping the shell tore the server down"
    );
}

// ── Selection, copy and the context menu ─────────────────────────────────────

const EOL: &str = if cfg!(windows) { "\r\n" } else { "\n" };

fn no_mods() -> Modifiers {
    Modifiers::default()
}

impl Rig {
    /// The center of cell `(col, row)` of the shown pane.
    fn cell(&self, cx: &mut TestAppContext, col: usize, row: usize) -> Point<gpui::Pixels> {
        self.read_pane(cx, |p| p.cell_center(col, row))
            .expect("laid out")
    }

    /// The cell boundary left of `(col, row)` (a press there selects from `col`).
    fn edge(&self, cx: &mut TestAppContext, col: usize, row: usize) -> Point<gpui::Pixels> {
        let c = self.cell(cx, col, row);
        point(c.x - px(3.8), c.y)
    }

    fn dispatch(&self, cx: &mut TestAppContext, ev: gpui::PlatformInput) {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.dispatch_event(ev, cx);
        });
        cx.run_until_parked();
        self.frame(cx);
    }

    fn down_with(
        &self,
        cx: &mut TestAppContext,
        at: Point<gpui::Pixels>,
        button: MouseButton,
        clicks: usize,
        modifiers: Modifiers,
    ) {
        let ev = MouseDownEvent {
            button,
            position: at,
            modifiers,
            click_count: clicks,
            first_mouse: false,
        };
        self.dispatch(cx, ev.to_platform_input());
    }

    fn down(&self, cx: &mut TestAppContext, at: Point<gpui::Pixels>) {
        self.down_with(cx, at, MouseButton::Left, 1, no_mods());
    }

    fn move_to(&self, cx: &mut TestAppContext, at: Point<gpui::Pixels>, held: bool) {
        let ev = MouseMoveEvent {
            position: at,
            pressed_button: held.then_some(MouseButton::Left),
            modifiers: no_mods(),
        };
        self.dispatch(cx, ev.to_platform_input());
    }

    fn up_with(&self, cx: &mut TestAppContext, at: Point<gpui::Pixels>, button: MouseButton) {
        let ev = MouseUpEvent {
            button,
            position: at,
            modifiers: no_mods(),
            click_count: 1,
        };
        self.dispatch(cx, ev.to_platform_input());
    }

    fn up(&self, cx: &mut TestAppContext, at: Point<gpui::Pixels>) {
        self.up_with(cx, at, MouseButton::Left);
    }

    /// A left drag from `from` to `to`, released there.
    fn drag_select(
        &self,
        cx: &mut TestAppContext,
        from: Point<gpui::Pixels>,
        to: Point<gpui::Pixels>,
    ) {
        self.down(cx, from);
        self.move_to(cx, to, true);
        self.up(cx, to);
    }

    /// `clicks` presses and releases at `at`, counted as GPUI counts them.
    fn multi_click(&self, cx: &mut TestAppContext, at: Point<gpui::Pixels>, clicks: usize) {
        for n in 1..=clicks {
            self.down_with(cx, at, MouseButton::Left, n, no_mods());
            self.up(cx, at);
        }
    }

    fn selected(&self, cx: &mut TestAppContext) -> Option<String> {
        self.read_pane(cx, |p| p.selection_text())
    }

    fn has_selection(&self, cx: &mut TestAppContext) -> bool {
        self.read_pane(cx, |p| p.has_selection())
    }

    fn clipboard(&self, cx: &mut TestAppContext) -> Option<String> {
        cx.read_from_clipboard().and_then(|c| c.text())
    }

    /// The shown pane's view row holding `needle`.
    fn row_of(&self, cx: &mut TestAppContext, needle: &str) -> usize {
        let rows = self.read_pane(cx, |p| usize::from(p.model().size().1));
        (0..rows)
            .find(|&r| self.row_text(cx, r).contains(needle))
            .unwrap_or_else(|| panic!("no row holds {needle:?}"))
    }

    /// The text of the shown pane's view row `row` (at its display offset).
    fn row_text(&self, cx: &mut TestAppContext, row: usize) -> String {
        self.read_pane(cx, |p| {
            let m = p.model();
            let cols = usize::from(m.size().0);
            keitora_term::buffer_text::buffer_row_text(&m.viewport(), row, cols, false)
                .trim_end()
                .to_string()
        })
    }
}

#[gpui::test]
fn a_drag_selects_paints_and_ctrl_c_copies_it_instead_of_sigint(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert_eq!(r.row_text(cx, 0), "keitora mock terminal");
    let (from, to) = (r.edge(cx, 0, 0), r.edge(cx, 9, 3));
    r.drag_select(cx, from, to);
    assert!(r.has_selection(cx));
    let want = [
        "keitora mock terminal",
        "",
        r"C:\Users\x\my-game\main>git status",
        "On branch",
    ]
    .join(EOL);
    assert_eq!(r.selected(cx).as_deref(), Some(want.as_str()));
    // Painted as quads: whole rows down to the drag's end.
    let cells = r.read_pane(cx, |p| p.selection_cells());
    let cols = r.read_pane(cx, |p| usize::from(p.model().size().0));
    assert_eq!(
        cells,
        vec![(0, 0, cols), (1, 0, cols), (2, 0, cols), (3, 0, 9)]
    );

    // Ctrl+C copies (nothing reaches the shell) and clears the selection.
    let from = r.n_calls(MAIN);
    r.copy(cx);
    assert_eq!(r.clipboard(cx).as_deref(), Some(want.as_str()));
    assert!(r.calls_since(MAIN, from).is_empty(), "no SIGINT");
    assert!(!r.has_selection(cx));
    // With nothing selected it is SIGINT again.
    r.press(cx, "ctrl-c");
    assert_eq!(r.calls_since(MAIN, from), vec![MockCall::Bytes(vec![3])]);
    // A click that never moved selects nothing.
    let at = r.edge(cx, 4, 0);
    r.down(cx, at);
    r.up(cx, at);
    assert!(!r.has_selection(cx));
}

#[gpui::test]
fn double_click_selects_a_word_and_triple_click_a_line(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let at = r.cell(cx, 9, 0);
    r.multi_click(cx, at, 2);
    assert_eq!(r.selected(cx).as_deref(), Some("mock"));
    r.multi_click(cx, at, 3);
    assert_eq!(r.selected(cx).as_deref(), Some("keitora mock terminal"));
    // Separators stop a word: the path after "modified:" is one word.
    let row = r.row_of(cx, "MyPlayerController.cpp");
    let at = r.cell(cx, 22, row);
    r.multi_click(cx, at, 2);
    assert_eq!(
        r.selected(cx).as_deref(),
        Some("Source/MyGame/MyPlayerController.cpp")
    );
    // That double-click's first click opened the file link, refused on the mock.
    assert!(r.notice(cx).is_some());
    // A double-click on blank selects nothing.
    assert_eq!(r.row_text(cx, 7), "");
    let at = r.cell(cx, 2, 7);
    r.multi_click(cx, at, 2);
    assert!(!r.has_selection(cx));
}

#[gpui::test]
fn an_alt_drag_copies_a_raw_rectangle(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let alt = Modifiers {
        alt: true,
        ..no_mods()
    };
    let (from, to) = (r.edge(cx, 0, 3), r.edge(cx, 6, 4));
    r.down_with(cx, from, MouseButton::Left, 1, alt);
    r.move_to(cx, to, true);
    r.up(cx, to);
    assert_eq!(
        r.read_pane(cx, |p| p.selection_model().mode()),
        Some(keitora_term::selection::SelectionMode::Rect)
    );
    assert_eq!(r.selected(cx), Some(format!("On bra{EOL}Change")));
    assert_eq!(
        r.read_pane(cx, |p| p.selection_cells()),
        vec![(3, 0, 6), (4, 0, 6)]
    );
    r.copy(cx);
    assert_eq!(r.clipboard(cx), Some(format!("On bra{EOL}Change")));
}

#[gpui::test]
fn the_selection_follows_a_scroll_of_the_view_and_output_leaves_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.fill_history(cx, MAIN, 200);
    let row = 10;
    let line = r.row_text(cx, row);
    assert!(line.starts_with("out "), "{line}");
    let at = r.cell(cx, 1, row);
    r.multi_click(cx, at, 3);
    assert_eq!(r.selected(cx).as_deref(), Some(line.as_str()));

    // The wheel scrolls the view three rows into history: the selection moves
    // with its text and keeps it.
    wheel(&r, cx, ScrollDelta::Lines(point(0., 3.)), no_mods());
    assert_eq!(r.view_offset(cx), 3);
    assert_eq!(r.row_text(cx, row + 3), line);
    assert_eq!(r.selected(cx).as_deref(), Some(line.as_str()));
    let cols = r.read_pane(cx, |p| usize::from(p.model().size().0));
    assert_eq!(
        r.read_pane(cx, |p| p.selection_cells()),
        vec![(row + 3, 0, cols)]
    );
    // A Shift+PageUp moves the view too, and the copy still has the rows that
    // left it; so does the way back to the live tail.
    r.press(cx, "shift-pageup");
    assert!(r.has_selection(cx));
    assert_eq!(r.selected(cx).as_deref(), Some(line.as_str()));
    r.press(cx, "end");
    assert_eq!(r.view_offset(cx), 0);
    assert_eq!(r.selected(cx).as_deref(), Some(line.as_str()));
    assert_eq!(
        r.read_pane(cx, |p| p.selection_cells()),
        vec![(row, 0, cols)]
    );

    // Output scrolls the screen under it: it stays on its text, one row higher
    // per line written, and still copies it.
    r.term.push_output(MAIN, &["more output"]);
    r.settle(cx);
    assert!(r.has_selection(cx));
    assert_eq!(r.selected(cx).as_deref(), Some(line.as_str()));
    let spans = r.read_pane(cx, |p| p.selection_cells());
    assert_eq!(spans.len(), 1);
    assert!(spans[0].0 < row, "{spans:?}");
    assert_eq!(r.row_text(cx, spans[0].0), line);
}

// While the button is held, output that scrolls the live tail carries the
// drag's head onto the text now under the pointer; the anchor stays on its text.
#[gpui::test]
fn a_held_drag_follows_output_scrolling_under_the_pointer(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.fill_history(cx, MAIN, 200);
    let (from, to) = (r.edge(cx, 0, 2), r.edge(cx, 3, 10));
    r.down(cx, from);
    r.move_to(cx, to, true);
    let spans = r.read_pane(cx, |p| p.selection_cells());
    assert_eq!((spans[0].0, spans.last().unwrap().0), (2, 10));
    r.term.push_output(MAIN, &["more 1", "more 2"]);
    r.settle(cx);
    let spans = r.read_pane(cx, |p| p.selection_cells());
    let first = spans[0].0;
    assert!(first < 2, "the anchor moved up with its text: {spans:?}");
    assert_eq!(
        spans.last().unwrap(),
        &(10, 0, 3),
        "the head is under the pointer"
    );
    r.up(cx, to);
    assert!(r.has_selection(cx));
}

#[gpui::test]
fn typing_clears_the_selection(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let at = r.cell(cx, 9, 0);
    r.multi_click(cx, at, 2);
    assert!(r.has_selection(cx));
    r.type_text(cx, "x");
    assert!(!r.has_selection(cx));
}

#[gpui::test]
fn a_drag_past_the_top_stays_bounded_to_the_viewport(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.fill_history(cx, MAIN, 200);
    let top = r.row_text(cx, 0);
    let from = r.edge(cx, 0, 3);
    r.down(cx, from);
    let first = r.n_calls(MAIN);
    let above = point(from.x, r.cell(cx, 0, 0).y - px(20.));
    r.move_to(cx, above, true);
    cx.executor().advance_clock(Duration::from_millis(500));
    r.frame(cx);
    r.up(cx, above);
    // Nothing scrolls: the head clamps to the top row.
    assert!(r.calls_since(MAIN, first).is_empty());
    assert_eq!(r.view_offset(cx), 0);
    let text = r.selected(cx).expect("selected");
    let lines: Vec<&str> = text.split(EOL).collect();
    assert_eq!(lines[0], top);
    assert_eq!(lines.len(), 4, "{lines:?}");
}

#[gpui::test]
fn the_context_menu_copies_a_selection_and_pastes(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.right_click(ids::pane(MAIN), cx)
    });
    cx.run_until_parked();
    assert!(r.exists(cx, ids::POPUP_MENU));
    let menu = r.read_pane(cx, |p| p.last_menu());
    assert_eq!(
        menu,
        Some(vec![
            ("Copy".to_string(), false),
            ("Paste".to_string(), true)
        ])
    );
    r.press(cx, "escape");

    let at = r.cell(cx, 9, 0);
    r.multi_click(cx, at, 2);
    r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.right_click(ids::pane(MAIN), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        r.read_pane(cx, |p| p.last_menu()),
        Some(vec![
            ("Copy".to_string(), true),
            ("Paste".to_string(), true)
        ])
    );
    // A right-click never copies or pastes by itself.
    assert_eq!(r.clipboard(cx), None);
    r.click(cx, crate::menu::item_id("Copy"));
    assert_eq!(r.clipboard(cx).as_deref(), Some("mock"));
    assert!(!r.has_selection(cx));

    r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.right_click(ids::pane(MAIN), cx)
    });
    cx.run_until_parked();
    let from = r.n_calls(MAIN);
    r.click(cx, crate::menu::item_id("Paste"));
    assert_eq!(r.pastes_since(MAIN, from), vec![block("mock")]);
}

// ── Links ────────────────────────────────────────────────────────────────────

const DOCS: &str = "https://example.com/docs/guide";

impl Rig {
    fn recorded(&self, cx: &mut TestAppContext) -> Vec<keitora_term::links::Opened> {
        cx.read(|cx| self.shell.read(cx).link_openers().recording.calls())
    }

    /// Print a line with a web link and return the center of a cell on the link.
    fn docs_link(&self, cx: &mut TestAppContext) -> Point<gpui::Pixels> {
        self.term
            .push_output(MAIN, &[&format!("docs at {DOCS} now")]);
        self.settle(cx);
        let row = self.row_of(cx, "docs at");
        self.cell(cx, 12, row)
    }

    fn hovered(&self, cx: &mut TestAppContext) -> Option<String> {
        self.read_pane(cx, |p| p.hovered_link().map(|l| l.text.clone()))
    }
}

#[gpui::test]
fn every_test_run_gets_the_recording_opener(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let kind = cx.read(|cx| r.shell.read(cx).link_openers().kind);
    assert_eq!(kind, keitora_terminal::opener::OpenerKind::Recording);
}

#[gpui::test]
fn hovering_a_link_underlines_it_and_shows_its_text(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let at = r.docs_link(cx);
    r.move_to(cx, at, false);
    assert_eq!(r.hovered(cx).as_deref(), Some(DOCS));
    let row = r.row_of(cx, "docs at");
    let range = r.read_pane(cx, |p| p.hovered_link().unwrap().range);
    assert_eq!((range.start.x, range.start.y), (8, row));
    assert_eq!((range.end.x, range.end.y), (8 + DOCS.len() - 1, row));
    assert!(r.texts(cx).contains(&format!("link: {DOCS}")));
    // Off the link, it goes.
    let off = r.cell(cx, 2, row);
    r.move_to(cx, off, false);
    assert_eq!(r.hovered(cx), None);
    assert!(!r.texts(cx).iter().any(|t| t.starts_with("link: ")));
}

#[gpui::test]
fn a_hover_reads_a_rows_links_once_per_model_version(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let at = r.docs_link(cx);
    r.move_to(cx, at, false);
    assert_eq!(r.hovered(cx).as_deref(), Some(DOCS));
    let scans = r.read_pane(cx, |p| p.link_row_scans());
    assert!(scans >= 1);
    // Along the row and back over the same cell: its links are not looked for again.
    let row = r.row_of(cx, "docs at");
    for col in [13, 14, 13, 12, 2, 12] {
        let p = r.cell(cx, col, row);
        r.move_to(cx, p, false);
    }
    assert_eq!(r.hovered(cx).as_deref(), Some(DOCS));
    assert_eq!(r.read_pane(cx, |p| p.link_row_scans()), scans);
    // Two Frames of output before the next render: the hover is read once.
    r.term.push_output(MAIN, &["one"]);
    r.term.push_output(MAIN, &["two"]);
    r.settle(cx);
    assert_eq!(r.read_pane(cx, |p| p.link_row_scans()), scans + 1);
}

#[gpui::test]
fn a_click_on_a_web_link_records_its_normalised_url(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let at = r.docs_link(cx);
    r.move_to(cx, at, false);
    r.down(cx, at);
    r.up(cx, at);
    assert_eq!(
        r.recorded(cx),
        vec![keitora_term::links::Opened::Url(DOCS.into())]
    );
}

#[gpui::test]
fn a_file_link_is_refused_on_the_mock(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let row = r.row_of(cx, "MyPlayerController.cpp");
    let at = r.cell(cx, 25, row);
    r.move_to(cx, at, false);
    assert_eq!(
        r.hovered(cx).as_deref(),
        Some("Source/MyGame/MyPlayerController.cpp")
    );
    r.down(cx, at);
    r.up(cx, at);
    assert!(r.recorded(cx).is_empty());
    assert!(
        r.notice(cx)
            .is_some_and(|t| t.body.contains(super::links::NO_CWD)),
        "the refusal shows"
    );
}

#[gpui::test]
fn a_link_opens_only_on_a_plain_left_click(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let at = r.docs_link(cx);
    // A drag over 4 px that starts on the link selects instead.
    r.drag_select(cx, at, point(at.x + px(40.), at.y));
    assert!(r.recorded(cx).is_empty());
    assert!(r.has_selection(cx));
    // A double-click: the first click opens, the second selects the word.
    r.multi_click(cx, at, 2);
    assert_eq!(r.recorded(cx).len(), 1);
    assert!(r.has_selection(cx));
    // The right button opens the menu, not the link.
    r.down_with(cx, at, MouseButton::Right, 1, no_mods());
    r.up_with(cx, at, MouseButton::Right);
    assert_eq!(r.recorded(cx).len(), 1);
    r.press(cx, "escape");
    // A hidden pane opens nothing.
    let pane = r.pane(cx, MAIN);
    cx.update(|cx| {
        pane.update(cx, |p, cx| {
            p.set_visible(false, cx);
            p.pointer_down(
                &MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers: no_mods(),
                    click_count: 1,
                    first_mouse: false,
                },
                cx,
            );
            p.pointer_up(
                &MouseUpEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers: no_mods(),
                    click_count: 1,
                },
                true,
                cx,
            );
            p.set_visible(true, cx);
        })
    });
    assert_eq!(r.recorded(cx).len(), 1);
}

#[gpui::test]
fn an_osc8_hyperlink_hovers_and_opens_its_uri(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let osc = |uri: &str| format!("\u{1b}]8;;{uri}\u{1b}\\");
    let bytes = format!(
        "\u{1b}[21;1H{}the guide{}",
        osc("https://example.com/guide"),
        osc("")
    );
    r.term.push_bytes(MAIN, bytes.as_bytes());
    r.settle(cx);
    assert_eq!(r.row_text(cx, 20), "the guide");
    let at = r.cell(cx, 5, 20);
    r.move_to(cx, at, false);
    assert_eq!(r.hovered(cx).as_deref(), Some("https://example.com/guide"));
    assert!(r
        .texts(cx)
        .contains(&"link: https://example.com/guide".to_string()));
    r.down(cx, at);
    r.up(cx, at);
    assert_eq!(
        r.recorded(cx),
        vec![keitora_term::links::Opened::Url(
            "https://example.com/guide".into()
        )]
    );
}

mod a11y;
mod daemon_updates;
mod demos;
mod deps;
mod diff;
mod help;
mod keymap;
mod launch_failure;
mod pane_overlays;
mod perf;
mod recovery_panes;
mod resume_notice;
mod search;
mod settings;
mod settings_a11y;
mod settings_form;
mod shell;

// ── Attention toasts ─────────────────────────────────────────────────────────

impl Rig {
    /// The top-right toast.
    fn attention_toast(&self, cx: &mut TestAppContext) -> Option<Toast> {
        cx.read(|cx| crate::toast::shown(cx, Region::Attention))
    }

    /// Move a worktree's session so the rail derives `kind` for it: a prompt is waiting, a
    /// finished turn is busy then idle, and no attention is busy. Each step is read.
    fn set_attention(
        &self,
        cx: &mut TestAppContext,
        worktree: &str,
        kind: Option<keitora_surfaces::AttentionKind>,
    ) {
        use keitora_surfaces::SessionState::{Busy, Idle, Waiting as Prompt};
        let steps: &[keitora_surfaces::SessionState] = match kind {
            Some(Waiting) => &[Prompt],
            Some(Finished) => &[Busy, Idle],
            None => &[Busy],
        };
        for state in steps {
            let key = cx
                .read(|cx| self.model.read(cx).store().active_key())
                .expect("an active project");
            self.mock.set_session(&key, worktree, *state).unwrap();
            cx.run_until_parked();
            self.settle(cx);
        }
    }

    /// Settle the active project's attention to none: every session that needs input
    /// goes busy.
    fn clear_attention(&self, cx: &mut TestAppContext) {
        let sessions =
            futures::executor::block_on(self.mock.keitora().sessions.sessions_list()).unwrap();
        for s in sessions {
            if s.state == keitora_surfaces::SessionState::Waiting {
                self.set_attention(cx, &s.worktree, None);
            }
        }
    }

    /// The active group's lanes that show attention, as derived.
    fn active_attention(&self, cx: &mut TestAppContext) -> usize {
        cx.read(|cx| {
            self.model
                .read(cx)
                .store()
                .props()
                .iter()
                .map(|p| &p.group)
                .find(|g| g.is_active)
                .map_or(0, |g| g.lanes.iter().filter(|l| l.attn.is_some()).count())
        })
    }
}

use keitora_surfaces::AttentionKind::{Finished, Waiting};

#[gpui::test]
fn attention_toasts_a_worktree_that_newly_needs_input(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.activate(cx);
    // The scenario's sessions are the seed: no toast.
    assert_eq!(r.attention_toast(cx), None);
    r.set_attention(cx, "bravo", Some(Finished));
    let t = r.attention_toast(cx).expect("a toast");
    assert_eq!(t.kind, ToastKind::Attention);
    assert_eq!(t.title.as_deref(), Some("Keitora — bravo"));
    assert!(!t.body.is_empty());
    assert!(r.exists(cx, ids::TOAST_ATTENTION));
    assert!(r.texts(cx).contains(&"Keitora — bravo".to_string()));
    // A change of kind is not news; gone and back is.
    r.click(cx, ids::TOAST_ATTENTION_CLOSE);
    r.set_attention(cx, "bravo", Some(Waiting));
    assert_eq!(r.attention_toast(cx), None);
    r.set_attention(cx, "bravo", None);
    r.set_attention(cx, "bravo", Some(Waiting));
    assert!(r.attention_toast(cx).is_some());
}

#[gpui::test]
fn attention_is_quiet_for_the_worktree_on_screen_unless_the_board_shows(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.activate(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    r.set_attention(cx, "main", Some(Waiting));
    assert_eq!(r.attention_toast(cx), None, "the user is looking at it");
    r.set_attention(cx, "main", None);
    // The board shows no terminal, so the selected worktree toasts there.
    r.win(cx, |w, cx| {
        r.shell
            .update(cx, |s, cx| s.set_view(super::View::Board, w, cx))
    });
    r.set_attention(cx, "main", Some(Finished));
    let t = r.attention_toast(cx).expect("a toast in board view");
    assert_eq!(t.title.as_deref(), Some("Keitora — main"));
}

#[gpui::test]
fn attention_toasts_the_shown_worktree_while_the_window_is_inactive(cx: &mut TestAppContext) {
    // Test windows start inactive.
    let r = open(cx, "normal");
    r.set_attention(cx, "main", Some(Waiting));
    assert!(r.attention_toast(cx).is_some());
}

#[gpui::test]
fn clicking_an_attention_toast_jumps_to_its_worktree(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.activate(cx);
    r.win(cx, |w, cx| {
        r.shell
            .update(cx, |s, cx| s.set_view(super::View::Board, w, cx))
    });
    r.set_attention(cx, "bravo", Some(Waiting));
    r.click(cx, ids::TOAST_ATTENTION_BODY);
    assert_eq!(r.attention_toast(cx), None);
    assert_eq!(cx.read(|cx| r.shell.read(cx).view(cx)), super::View::Focus);
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/bravo"));
    // Nothing switched project.
    assert!(!r
        .mock
        .action_log()
        .iter()
        .any(|a| matches!(a.action, Action::SetActiveProject { .. })));
}

#[gpui::test]
fn a_cold_switch_seeds_attention_silently(cx: &mut TestAppContext) {
    let r = open(cx, "large");
    r.activate(cx);
    // The active project needs nothing, so a seed from its sessions would make every
    // worktree of the next project news.
    r.clear_attention(cx);
    assert_eq!(r.attention_toast(cx), None);
    r.mock.set_cold_ticks(2);
    // Another project with worktrees that already need input.
    let (key, lane) = cx.read(|cx| {
        let rail = r.rail.read(cx);
        let g = rail
            .model()
            .read(cx)
            .store()
            .props()
            .iter()
            .map(|p| &p.group)
            .find(|g| !g.is_active && g.lanes.iter().any(|l| l.attn.is_some()))
            .expect("a project with attention");
        (g.key.clone(), g.lanes[0].name.clone())
    });
    r.model.update(cx, |v, cx| v.select_lane(&key, &lane, cx));
    // Tick only until the switch lands: later ticks finish real turns, which are news.
    for _ in 0..8 {
        if cx.read(|cx| r.model.read(cx).store().is_here(&key)) {
            break;
        }
        r.mock.tick();
        cx.run_until_parked();
    }
    r.frame(cx);
    assert!(r.mock.active_ready());
    let resolved = cx.read(|cx| {
        r.model
            .read(cx)
            .store()
            .active_resolved()
            .map(str::to_string)
    });
    assert!(resolved.is_some());
    assert!(
        r.active_attention(cx) > 0,
        "the new project has worktrees needing input"
    );
    assert_eq!(r.attention_toast(cx), None, "a seed is never news");
}

// ── Grid ─────────────────────────────────────────────────────────────────────

const BRAVO: &str = "my-game/bravo";
const CHARLIE: &str = "my-game/charlie";

impl Rig {
    fn shown(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.read(|cx| {
            self.shell
                .read(cx)
                .shown_panes()
                .iter()
                .map(|(l, _)| l.to_string())
                .collect()
        })
    }

    fn resizes(&self, lane: &str) -> Vec<PaneSize> {
        self.term
            .calls(lane)
            .iter()
            .filter_map(|c| match c {
                MockCall::Resize(s) => Some(*s),
                _ => None,
            })
            .collect()
    }
}

#[gpui::test]
fn the_grid_shows_every_available_lane_two_to_a_row(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let focus_size = r.read_pane(cx, |p| p.size()).unwrap();
    r.click(cx, ids::view_button("grid"));
    assert_eq!(r.view(cx), super::View::Grid);
    // Every available worktree of the project, in order; the terminated one too.
    assert_eq!(r.shown(cx), [MAIN, ALPHA, BRAVO, CHARLIE]);
    assert!(!r.exists(cx, ids::STAGE_PANE));
    assert!(!r.exists(cx, ids::GRID_CAPPED), "four lanes fit the cap");
    for lane in [MAIN, ALPHA, BRAVO, CHARLIE] {
        assert!(r.exists(cx, ids::grid_cell(lane)), "{lane}");
        assert!(r.exists(cx, ids::pane(lane)), "{lane}");
    }
    assert!(r.exists(cx, ids::pane_button(CHARLIE, OverlayButton::Launch.id())));
    // Two equal columns and two equal rows filling the stage, 8px apart.
    let stage = r.bounds(cx, ids::STAGE);
    let cells: Vec<_> = [MAIN, ALPHA, BRAVO, CHARLIE]
        .map(|l| r.bounds(cx, ids::grid_cell(l)))
        .to_vec();
    let (w, h) = (
        f32::from(stage.size.width) - 16.0,
        f32::from(stage.size.height) - 16.0,
    );
    for c in &cells {
        assert!(
            (f32::from(c.size.width) - (w - 8.0) / 2.0).abs() < 1.0,
            "{c:?}"
        );
        assert!(
            (f32::from(c.size.height) - (h - 8.0) / 2.0).abs() < 1.0,
            "{c:?}"
        );
    }
    assert_eq!(cells[0].origin.y, cells[1].origin.y);
    assert_eq!(cells[2].origin.y, cells[3].origin.y);
    assert_eq!(cells[0].origin.x, cells[2].origin.x);
    assert!(cells[1].origin.x > cells[0].origin.x + cells[0].size.width);
    assert!(cells[2].origin.y > cells[0].origin.y + cells[0].size.height);
    // Each running pane measured its own cell: smaller than the focus view's pane.
    for lane in [MAIN, ALPHA, BRAVO] {
        let size = {
            let p = r.pane(cx, lane);
            cx.read(|cx| p.read(cx).size())
        }
        .unwrap();
        assert!(
            size.cols < focus_size.cols && size.rows < focus_size.rows,
            "{lane}: {size:?}"
        );
        assert_eq!(
            {
                let p = r.pane(cx, lane);
                cx.read(|cx| p.read(cx).status())
            },
            Status::Running
        );
    }
    // The selected pane has the keyboard.
    let main = r.pane(cx, MAIN);
    r.win(cx, |w, cx| {
        assert!(main.read(cx).focus_handle().is_focused(w))
    });
}

#[gpui::test]
fn an_odd_last_pane_sits_alone_in_the_left_cell(cx: &mut TestAppContext) {
    // `proj` has three available worktrees; its `charlie` is missing and gets no cell.
    let r = open(cx, "normal");
    cx.update(|cx| {
        r.model
            .update(cx, |v, cx| v.select_lane("proj", "main", cx))
    });
    cx.run_until_parked();
    r.settle(cx);
    r.click(cx, ids::view_button("grid"));
    assert_eq!(r.shown(cx), ["proj/main", "proj/alpha", "proj/bravo"]);
    assert!(!r.exists(cx, ids::grid_cell("proj/charlie")));
    let (a, c) = (
        r.bounds(cx, ids::grid_cell("proj/alpha")),
        r.bounds(cx, ids::grid_cell("proj/bravo")),
    );
    let m = r.bounds(cx, ids::grid_cell("proj/main"));
    assert_eq!(c.origin.x, m.origin.x, "the left cell");
    let (cw, aw) = (f32::from(c.size.width), f32::from(a.size.width));
    assert!(
        (cw - aw).abs() <= 1.0,
        "a half-width cell, not a spanning one"
    );
    assert!(c.origin.y > m.origin.y);
}

#[gpui::test]
fn the_selected_pane_resizes_once_into_the_grid_and_once_back(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let focus_size = r.read_pane(cx, |p| p.size()).unwrap();
    assert_eq!(r.resizes(MAIN), []);
    r.click(cx, ids::view_button("grid"));
    let cell = r.resizes(MAIN);
    assert_eq!(cell.len(), 1, "{cell:?}");
    r.click(cx, ids::view_button("focus"));
    assert_eq!(r.shown(cx), [MAIN]);
    assert_eq!(r.resizes(MAIN), [cell[0], focus_size]);
    // The others are hidden and were never resized.
    for lane in [ALPHA, BRAVO] {
        assert_eq!(r.resizes(lane), [], "{lane}");
        assert!(!r.exists(cx, ids::pane(lane)), "{lane}");
    }
}

#[gpui::test]
fn launch_on_a_grid_pane_launches_its_own_lane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::view_button("grid"));
    r.click(cx, ids::pane_button(CHARLIE, OverlayButton::Launch.id()));
    let launched: Vec<String> = r
        .mock
        .action_log()
        .iter()
        .filter_map(|l| match &l.action {
            Action::SessionLaunch { worktree, .. } => Some(worktree.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(launched, ["charlie"], "not the selected lane");
    assert_eq!(
        cx.read(|cx| r.shell.read(cx).target().worktree.clone())
            .as_deref(),
        Some("main")
    );
}

#[gpui::test]
fn a_click_focuses_a_grid_pane_and_keeps_the_selection(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::view_button("grid"));
    r.click(cx, ids::pane(ALPHA));
    let alpha = r.pane(cx, ALPHA);
    r.win(cx, |w, cx| {
        assert!(alpha.read(cx).focus_handle().is_focused(w))
    });
    assert_eq!(
        cx.read(|cx| r.shell.read(cx).target().worktree.clone())
            .as_deref(),
        Some("main")
    );
    // A rail update that changes no shown lane leaves the keyboard where it is.
    for _ in 0..3 {
        r.mock.tick();
        cx.run_until_parked();
        r.settle(cx);
    }
    r.win(cx, |w, cx| {
        assert!(alpha.read(cx).focus_handle().is_focused(w))
    });
    // Back to Focus: the selected pane takes it again.
    r.click(cx, ids::view_button("focus"));
    let main = r.pane(cx, MAIN);
    r.win(cx, |w, cx| {
        assert!(main.read(cx).focus_handle().is_focused(w))
    });
}

#[gpui::test]
fn entering_the_grid_closes_only_panes_it_does_not_show(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    // Hold panes from another project, then come back.
    for (key, wt) in [
        ("shared-tools", "main"),
        ("shared-tools", "alpha"),
        ("other-proj", "main"),
    ] {
        cx.update(|cx| r.model.update(cx, |v, cx| v.select_lane(key, wt, cx)));
        cx.run_until_parked();
        r.settle(cx);
    }
    cx.update(|cx| {
        r.model
            .update(cx, |v, cx| v.select_lane("my-game", "main", cx))
    });
    cx.run_until_parked();
    r.settle(cx);
    let before = cx.read(|cx| r.shell.read(cx).lanes());
    assert_eq!(before.len(), MAX_PANES);
    let main_pane = r.pane(cx, MAIN);
    r.click(cx, ids::view_button("grid"));
    let mut held = cx.read(|cx| r.shell.read(cx).lanes());
    held.sort();
    let mut want = vec![MAIN, ALPHA, BRAVO, CHARLIE];
    want.sort();
    assert_eq!(held, want);
    assert_eq!(
        r.pane(cx, MAIN),
        main_pane,
        "the shown pane was kept, not recreated"
    );
    assert_eq!(r.takeovers(MAIN), 1);
}

#[gpui::test]
fn past_the_cap_the_grid_lists_the_rest_and_a_chip_selects_in_focus(cx: &mut TestAppContext) {
    let r = open(cx, "large");
    let target = cx.read(|cx| r.shell.read(cx).target().clone());
    let available = target.lanes.len();
    assert!(available > MAX_PANES, "{available}");
    let selected = target.lane.clone().unwrap().key;
    r.click(cx, ids::view_button("grid"));
    let shown = r.shown(cx);
    assert_eq!(shown.len(), MAX_PANES);
    assert!(shown.contains(&selected));
    assert!(r.exists(cx, ids::GRID_CAPPED));
    let capped: Vec<_> = target
        .lanes
        .iter()
        .filter(|l| !shown.contains(&l.key))
        .collect();
    assert_eq!(capped.len(), available - MAX_PANES);
    for l in &capped {
        assert!(r.exists(cx, ids::grid_capped(&l.key)), "{}", l.key);
        assert!(!r.exists(cx, ids::grid_cell(&l.key)), "{}", l.key);
    }
    // The user clicks into a grid pane that isn't the selected one and types there.
    let typing = shown.iter().find(|l| **l != selected).unwrap().clone();
    r.click(cx, ids::pane(&typing));
    // A chip selects its lane in Focus, where it opens; the selected pane and the one
    // the user was typing in are kept, and the least recently used other one is closed.
    let pick = capped[0].key.clone();
    r.click(cx, ids::grid_capped(&pick));
    assert_eq!(r.view(cx), super::View::Focus);
    assert_eq!(r.visible_lane(cx), Some(pick.clone()));
    let lanes = cx.read(|cx| r.shell.read(cx).lanes());
    assert_eq!(lanes.len(), MAX_PANES);
    assert!(
        lanes.contains(&selected) && lanes.contains(&pick) && lanes.contains(&typing),
        "held {lanes:?}, selected {selected}, typing {typing}, pick {pick}"
    );
    // Its pane was opened once, in Focus, and never for the grid.
    assert_eq!(r.takeovers(&pick), 1);
}

// Every shown grid pane's changed batches kick the window's one eager presenter; a
// hidden pane's don't.
#[cfg(windows)]
#[gpui::test]
fn every_shown_grid_pane_kicks_the_eager_presenter(cx: &mut TestAppContext) {
    use crate::present::EagerPresent;
    let r = open(cx, "normal");
    r.click(cx, ids::view_button("grid"));
    let eager = EagerPresent::detached();
    for lane in [MAIN, ALPHA, BRAVO] {
        let pane = r.pane(cx, lane);
        cx.update(|cx| pane.update(cx, |p, _| p.set_eager(Some(eager.clone()))));
    }
    r.frame(cx);
    let base = eager.outputs();
    for lane in [ALPHA, BRAVO] {
        let before = eager.outputs();
        r.term.push_output(lane, &["from the grid"]);
        r.catch_up(cx);
        r.frame(cx);
        assert!(eager.outputs() > before, "{lane} kicked nothing");
    }
    assert!(eager.outputs() >= base + 2);
    // In Focus only the selected pane shows: the others' output kicks nothing.
    r.click(cx, ids::view_button("focus"));
    let before = eager.outputs();
    r.term.push_output(ALPHA, &["while hidden"]);
    r.catch_up(cx);
    r.frame(cx);
    assert_eq!(eager.outputs(), before);
}

#[gpui::test]
fn closing_the_diff_gives_the_keyboard_back_to_the_grid_pane_that_had_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::view_button("grid"));
    r.click(cx, ids::pane(ALPHA));
    r.act(cx, |w, cx| {
        r.shell
            .update(cx, |s, cx| s.open_diff("my-game", "alpha", w, cx))
    });
    let alpha = r.pane(cx, ALPHA);
    r.win(cx, |w, cx| {
        assert!(!alpha.read(cx).focus_handle().is_focused(w))
    });
    r.act(cx, |w, cx| r.shell.update(cx, |s, cx| s.close_diff(w, cx)));
    r.win(cx, |w, cx| {
        assert!(alpha.read(cx).focus_handle().is_focused(w))
    });
}

impl Rig {
    fn store_badge(&self, cx: &mut TestAppContext) -> usize {
        cx.read(|cx| self.model.read(cx).store().badge())
    }

    fn lane_attention(
        &self,
        cx: &mut TestAppContext,
        worktree: &str,
    ) -> Option<keitora_surfaces::AttentionKind> {
        cx.read(|cx| {
            self.model
                .read(cx)
                .store()
                .props()
                .iter()
                .map(|p| &p.group)
                .find(|g| g.is_active)
                .and_then(|g| g.lanes.iter().find(|l| l.name == worktree))
                .and_then(|l| l.attn)
        })
    }
}

#[gpui::test]
fn viewing_a_finished_worktree_clears_the_badge_but_not_its_lane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.activate(cx);
    r.set_attention(cx, "bravo", Some(Finished));
    assert_eq!(r.store_badge(cx), 1);
    // Looking at it in Focus with the window focused: seen, so the badge drops at once.
    r.click(cx, ids::lane("my-game", "bravo"));
    assert_eq!(r.store_badge(cx), 0);
    assert_eq!(
        r.lane_attention(cx, "bravo"),
        Some(Finished),
        "the lane keeps it"
    );
    // Seen stays seen across views, until its next turn re-arms it.
    r.click(cx, ids::lane("my-game", "main"));
    assert_eq!(r.store_badge(cx), 0);
    r.set_attention(cx, "bravo", Some(Finished));
    assert_eq!(r.store_badge(cx), 1);
}

#[gpui::test]
fn the_board_and_an_unfocused_window_never_acknowledge(cx: &mut TestAppContext) {
    // Test windows start inactive: the selected worktree isn't seen.
    let r = open(cx, "normal");
    r.set_attention(cx, "main", Some(Finished));
    assert_eq!(r.store_badge(cx), 1);
    // Focused, but on the board: no terminal shows, so still not seen.
    r.win(cx, |w, cx| {
        r.shell
            .update(cx, |s, cx| s.set_view(super::View::Board, w, cx))
    });
    r.activate(cx);
    assert_eq!(r.store_badge(cx), 1);
    // Back to Focus with the window focused: seen.
    r.win(cx, |w, cx| {
        r.shell
            .update(cx, |s, cx| s.set_view(super::View::Focus, w, cx))
    });
    cx.run_until_parked();
    assert_eq!(r.store_badge(cx), 0);
}
