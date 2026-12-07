//! Headless UI tests for the rail: rendering, live updates, and every interaction
//! (collapse and its persistence, both menus, lane selection across projects, number
//! hints, the dock). Text is `NoopTextSystem` here, so the tests locate elements by
//! their stable ids and fixed heights, never by text widths.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::dialog::copy::SessionKill;
use crate::model::{
    kill_confirm, restart_toast, transfer_confirm, AppModel, ModelEvent, View, RESTARTED,
    RESTART_SLOW,
};
use crate::rail::menus::MenuRow;
use crate::rail_controller::RailIntent;
use crate::store::{Changes, Read, Slices, Update};
use futures::executor::block_on;
use gpui::{
    size, AnyWindowHandle, Bounds, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PlatformInput, Point, TestAppContext, WindowBounds,
    WindowOptions,
};
use gpui_kit::test::TestWindowExt;
use gpui_kit::Subscription;
use keitora_demo::{Action, ActionKind, Demo, LoggedAction};
use keitora_surfaces::clock::FixedClock;
use keitora_surfaces::CliKind;
use keitora_surfaces::Keitora;
use keitora_surfaces::ManualTimer;
use keitora_surfaces::ACTIVITY_POLL;

use crate::state_file::tests::TempDir;
use crate::store::{load_all, DaemonView, GroupProps};
use crate::toast::ToastKind;

struct Rig {
    handle: AnyWindowHandle,
    model: Entity<AppModel>,
    rail: Entity<RailView>,
    mock: Demo,
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
        // The app binds the dialogs' keys too (Enter on a focused button presses it).
        crate::dialog::bind_keys(cx);
    });
}

fn open_with(cx: &mut TestAppContext, scenario: &str, opts: RailOptions) -> Rig {
    init(cx);
    let mock = Demo::named(scenario, Arc::new(ManualTimer::new())).unwrap();
    open_on(cx, mock, opts)
}

/// A rail window over an existing mock (a second window shares its world).
fn open_on(cx: &mut TestAppContext, mock: Demo, opts: RailOptions) -> Rig {
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let keitora = mock.keitora();
    let (handle, model, rail) = rail_window(cx, keitora, opts, clock, 1400.);
    cx.run_until_parked();
    Rig {
        handle,
        model,
        rail,
        mock,
    }
}

/// The App model over `keitora`, and a rail window over it.
fn rail_window(
    cx: &mut TestAppContext,
    keitora: Keitora,
    opts: RailOptions,
    clock: Arc<dyn Clock>,
    height: f32,
) -> (AnyWindowHandle, Entity<AppModel>, Entity<RailView>) {
    let model = cx.update(|cx| {
        let store = opts.store(clock);
        cx.new(|cx| AppModel::new(keitora, store, &opts, cx))
    });
    let rail_model = model.clone();
    let (handle, rail) = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(304.), px(height)),
                })),
                ..Default::default()
            },
            cx,
            |window, cx| {
                cx.new(|cx| {
                    let mut rail = RailView::new(rail_model, cx);
                    rail.attach(window, cx);
                    rail
                })
            },
        )
        .unwrap()
    });
    (handle, model, rail)
}

fn open(cx: &mut TestAppContext, scenario: &str) -> Rig {
    open_with(cx, scenario, RailOptions::in_memory(false))
}

impl Rig {
    /// Run something against the window, after a fresh frame.
    fn win<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx)
        })
        .unwrap()
    }

    /// Do something in the window, then let the backend and the pump settle.
    fn act(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App)) {
        self.win(cx, f);
        cx.run_until_parked();
        self.win(cx, |_, _| ());
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        self.act(cx, |w, cx| w.click(id, cx));
    }

    fn right_click(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        self.act(cx, |w, cx| w.right_click(id, cx));
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.act(cx, |w, cx| w.press(key, cx));
    }

    fn exists(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> bool {
        let id = id.into();
        self.win(cx, |w, _| w.try_find(id).is_some())
    }

    fn read<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&RailView) -> R) -> R {
        cx.read(|cx| f(self.rail.read(cx)))
    }

    /// Read the rail with the app at hand (for the reads that go through the model).
    fn rv<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&RailView, &App) -> R) -> R {
        cx.read(|cx| f(self.rail.read(cx), cx))
    }

    /// Read the App model.
    fn m<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&AppModel) -> R) -> R {
        cx.read(|cx| f(self.model.read(cx)))
    }

    fn props(&self, cx: &mut TestAppContext) -> Vec<GroupProps> {
        self.m(cx, |r| r.store().props().to_vec())
    }

    fn props_of(&self, cx: &mut TestAppContext, key: &str) -> GroupProps {
        self.props(cx)
            .into_iter()
            .find(|p| p.group.key == key)
            .unwrap()
    }

    fn selected(&self, cx: &mut TestAppContext) -> Option<String> {
        self.m(cx, |r| r.store().ui.selected.clone())
    }

    fn expanded(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.m(cx, |r| r.store().ui.expanded.iter().cloned().collect())
    }

    fn actions(&self) -> Vec<Action> {
        self.mock
            .action_log()
            .into_iter()
            .map(|l: LoggedAction| l.action)
            .collect()
    }

    /// The labels and enablement of the last menu the rail built.
    fn menu_rows(&self, cx: &mut TestAppContext) -> Vec<(String, bool)> {
        fn flat<I>(rows: &[MenuRow<I>]) -> Vec<(String, bool)> {
            rows.iter()
                .filter_map(|r| match r {
                    MenuRow::Entry {
                        label, disabled, ..
                    } => Some((label.clone(), disabled.is_none())),
                    MenuRow::Heading { text, .. } => Some((format!("# {text}"), false)),
                    MenuRow::Separator => None,
                })
                .collect()
        }
        self.read(cx, |r| match r.last_menu() {
            Some(OpenedMenu::Worktree { rows, .. }) => flat(rows),
            Some(OpenedMenu::Project { rows, .. }) => flat(rows),
            None => Vec::new(),
        })
    }

    /// The text the open menu painted (labels are recorded under test-support).
    fn painted_texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.win(cx, |w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_string())
                .collect()
        })
    }

    fn set_modifiers(&self, cx: &mut TestAppContext, modifiers: Modifiers) {
        self.act(cx, |w, cx| {
            w.dispatch_event(
                PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers,
                    capslock: Default::default(),
                }),
                cx,
            );
        });
    }
}

fn s(v: &[(&str, bool)]) -> Vec<(String, bool)> {
    v.iter().map(|(l, e)| (l.to_string(), *e)).collect()
}

// ── Static render and live updates ───────────────────────────────────────────

#[gpui::test]
fn the_rail_renders_its_groups_lanes_and_dock(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let props = r.props(cx);
    assert!(r.m(cx, |v| v.is_loaded()));
    r.win(cx, |window, _| {
        for p in &props {
            let card = window.find(ids::group(&p.group.key));
            assert!(card.visible(), "{}", p.group.key);
            // The card's natural height is the cached height the model computed.
            let h = f32::from(card.bounds().size.height);
            assert!(
                (h - p.height).abs() < 0.01,
                "{}: rendered {h}, model {}",
                p.group.key,
                p.height
            );
            window.find(ids::group_head(&p.group.key));
        }
        // The active group is open with its lanes; the others are collapsed.
        for lane in ["main", "alpha", "bravo", "charlie"] {
            window.find(ids::lane("my-game", lane));
            window.find(ids::lane_folder("my-game", lane));
        }
        assert!(window.try_find(ids::lane("shared-tools", "main")).is_none());
        window.find(ids::DAEMON_CARD);
        window.find(ids::RAIL_DOCK);
    });
}

#[gpui::test]
fn the_offline_scenario_shows_the_offline_card(cx: &mut TestAppContext) {
    let r = open(cx, "offline");
    r.win(cx, |window, _| {
        window.find(ids::DAEMON_OFFLINE);
        assert!(window.try_find(ids::DAEMON_CARD).is_none());
    });
}

/// Counts group renders through the views' props identity: a store update that
/// touches one project re-renders only that group's entity.
#[gpui::test]
fn only_changed_groups_are_notified(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.win(cx, |_, _| ());
    let before = r.props(cx);
    let finding = finding("other-proj", "main");
    let notified = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let _subs: Vec<_> = cx.update(|cx| {
        before
            .iter()
            .map(|p| {
                let key = p.group.key.clone();
                let seen = notified.clone();
                let view = r.rail.read(cx).group(&key).unwrap().clone();
                cx.observe(&view, move |_, _| seen.borrow_mut().push(key.clone()))
            })
            .collect()
    });
    let mut findings = r.m(cx, |v| v.store().snap.health.clone());
    findings.push(finding);
    r.model
        .update(cx, |v, cx| v.apply(vec![Update::Health(findings)], cx));
    cx.run_until_parked();
    assert_eq!(*notified.borrow(), vec!["other-proj".to_string()]);
}

impl Rig {
    fn dock_renders(&self, cx: &mut TestAppContext) -> u64 {
        cx.read(|cx| self.rail.read(cx).dock.read(cx).renders())
    }

    fn dock_height(&self, cx: &mut TestAppContext) -> Option<f32> {
        cx.read(|cx| self.rail.read(cx).dock.read(cx).height())
    }

    /// A daemon stats update with a new reading.
    fn new_stats(&self, cx: &mut TestAppContext) -> Update {
        let mut stats = self.m(cx, |v| v.store().snap.stats.clone()).unwrap();
        stats.cpu_percent = Some(stats.cpu_percent.unwrap_or(0.0) + 1.0);
        Update::Stats(stats)
    }

    fn apply(&self, cx: &mut TestAppContext, ups: Vec<Update>) {
        self.model.update(cx, |v, cx| v.apply(ups, cx));
        cx.run_until_parked();
    }
}

/// How many times `entity` is notified from now on.
fn notifications<T: 'static>(
    cx: &mut TestAppContext,
    entity: &Entity<T>,
) -> (std::rc::Rc<std::cell::Cell<u32>>, gpui::Subscription) {
    let n = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = n.clone();
    let sub = cx.update(|cx| cx.observe(entity, move |_, _| seen.set(seen.get() + 1)));
    (n, sub)
}

/// A stats-only update re-renders the dock alone: no group, and the rail's root is not
/// notified (it still re-renders as the dock's ancestor, reusing every cached group).
#[gpui::test]
fn a_stats_update_re_renders_the_dock_and_no_group(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.frame(cx);
    // The first frame measured the dock; from then on it is drawn cached at that height.
    let h = r.dock_height(cx).expect("measured");
    let laid_out = r.win(cx, |w, _| {
        f32::from(w.find(ids::RAIL_DOCK).bounds().size.height)
    });
    assert_eq!(h, laid_out);
    r.frame(cx);
    let (groups, dock) = (r.renders(cx), r.dock_renders(cx));
    let (root_notified, _sub) = notifications(cx, &r.rail);
    let ups = vec![r.new_stats(cx)];
    r.apply(cx, ups);
    r.frame(cx);
    assert_eq!(r.dock_renders(cx), dock + 1, "the dock re-rendered");
    assert_eq!(r.renders(cx), groups, "no group re-rendered");
    assert_eq!(root_notified.get(), 0, "the root was not notified");
    assert_eq!(
        r.dock_height(cx),
        Some(h),
        "a reading keeps the dock's height"
    );
    // A group change re-renders its group and not the dock.
    let mut findings = r.m(cx, |v| v.store().snap.health.clone());
    findings.push(finding("other-proj", "main"));
    r.apply(cx, vec![Update::Health(findings)]);
    r.frame(cx);
    assert_eq!(r.dock_renders(cx), dock + 1, "the dock was reused");
    assert_eq!(r.renders(cx)["other-proj"], groups["other-proj"] + 1);
}

/// A new dock shape (the daemon goes offline) is measured again, and drawn at its own
/// height.
#[gpui::test]
fn a_new_dock_shape_is_measured_again(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.frame(cx);
    let card = r.dock_height(cx).unwrap();
    let offline = block_on(load_all(
        &Demo::named("offline", Arc::new(ManualTimer::new()))
            .unwrap()
            .keitora(),
        vec![Read::Daemon],
    ));
    r.apply(cx, offline);
    r.frame(cx);
    let h = r.dock_height(cx).expect("measured");
    assert_ne!(h, card);
    r.win(cx, |w, _| {
        w.find(ids::DAEMON_OFFLINE);
        assert_eq!(f32::from(w.find(ids::RAIL_DOCK).bounds().size.height), h);
    });
}

/// A dock drawn cached at a stale height is laid out again on the next frame: the
/// re-layout is asked for after the draw, so it schedules that frame, and only once.
#[gpui::test]
fn a_dock_drawn_at_a_stale_height_is_laid_out_again(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.frame(cx);
    let h = r.dock_height(cx).expect("measured");
    let dock = cx.read(|cx| r.rail.read(cx).dock.clone());
    let before = r.dock_renders(cx);
    // Cached at a wrong height, as after a change that kept the dock's shape.
    dock.update(cx, |d, cx| {
        d.height = Some(h + 10.0);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(r.dock_height(cx), Some(h), "measured again");
    assert_eq!(
        r.dock_renders(cx),
        before + 2,
        "drawn stale, then laid out again in a frame of its own"
    );
    r.win(cx, |w, _| {
        assert_eq!(f32::from(w.find(ids::RAIL_DOCK).bounds().size.height), h);
    });
    let settled = r.dock_renders(cx);
    r.frame(cx);
    cx.run_until_parked();
    assert_eq!(
        r.dock_renders(cx),
        settled,
        "the right height asks for nothing more"
    );
}

#[test]
fn only_a_real_dock_height_change_lays_it_out_again() {
    assert_eq!(measured(None, 40.0), Measured::Record);
    assert_eq!(measured(Some(40.0), 40.0), Measured::Keep);
    assert_eq!(measured(Some(40.0), 40.4), Measured::Keep);
    assert_eq!(measured(Some(40.0), 39.6), Measured::Keep);
    assert_eq!(measured(Some(40.0), 40.5), Measured::Relayout);
    assert_eq!(measured(Some(40.0), 52.0), Measured::Relayout);
}

/// A fold reports only the slices it changed: neither `focus` nor `board` for an unrelated
/// update (a health change is only `health`), `board` for new sessions. Which updates
/// rebuild the focus target and the board inputs at all is the store's dirty flags, tested
/// with the store.
#[gpui::test]
fn unrelated_updates_report_no_focus_or_board_slice(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (seen, _sub) = r.record_slices(cx);
    let mut findings = r.m(cx, |v| v.store().snap.health.clone());
    findings.push(finding("my-game", "alpha"));
    let ups = vec![r.new_stats(cx), Update::Health(findings)];
    r.apply(cx, ups);
    let health = Slices {
        health: true,
        ..Slices::default()
    };
    assert_eq!(*seen.borrow(), vec![health]);
    seen.borrow_mut().clear();
    // New sessions: the board hears them, the focus view doesn't.
    let mut sessions = r.m(cx, |v| v.store().snap.sessions.clone());
    sessions.pop().expect("a session");
    r.apply(cx, vec![Update::Sessions(sessions)]);
    let board = Slices {
        board: true,
        ..Slices::default()
    };
    assert_eq!(*seen.borrow(), vec![board]);
}

fn finding(project: &str, worktree: &str) -> keitora_surfaces::HealthFinding {
    keitora_surfaces::HealthFinding {
        project: project.into(),
        worktree: worktree.into(),
        check_id: "check".into(),
        severity: keitora_surfaces::Severity::Warn,
        message: "slow".into(),
        detail: serde_json::Value::Null,
        first_seen: 0,
        last_seen: 0,
        occurrences: 1,
        cleared_at: None,
        remedy: String::new(),
        remedy_at: None,
    }
}

#[gpui::test]
fn the_mock_ticker_runs_on_the_gpui_executor(cx: &mut TestAppContext) {
    let timer: Arc<dyn Timer> = Arc::new(GpuiTimer(cx.executor()));
    let mock = Demo::named("normal", Arc::clone(&timer)).unwrap();
    cx.executor()
        .spawn(mock.ticker(timer, ACTIVITY_POLL))
        .detach();
    cx.run_until_parked();
    assert_eq!(mock.ticks(), 0);
    cx.executor().advance_clock(ACTIVITY_POLL);
    cx.run_until_parked();
    assert_eq!(mock.ticks(), 1);
    cx.executor().advance_clock(ACTIVITY_POLL * 2);
    cx.run_until_parked();
    assert_eq!(mock.ticks(), 3);
}

#[gpui::test]
fn the_activity_poll_feeds_the_store(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let timer: Arc<dyn Timer> = Arc::new(GpuiTimer(cx.executor()));
    let mock = Demo::named("normal", Arc::clone(&timer)).unwrap();
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let keitora = mock.keitora();
    let opts = RailOptions::in_memory(true);
    let store = opts.store(clock);
    let model = cx.new(|cx| AppModel::new(keitora, store, &opts, cx));
    cx.run_until_parked();
    // The follow-up read has landed: the poll is the only source of the change below.
    assert!(cx.read(|cx| model.read(cx).activity_settled()));
    let before = cx.read(|cx| model.read(cx).store().snap.activity.clone());
    // A tick moves the mock's builds; only the poll brings them to the rail.
    mock.tick();
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| model.read(cx).store().snap.activity.clone()),
        before
    );
    cx.executor().advance_clock(ACTIVITY_POLL);
    cx.run_until_parked();
    assert_ne!(
        cx.read(|cx| model.read(cx).store().snap.activity.clone()),
        before
    );
}

// ── Activity after the first batch ──────────────────────────────────────────

/// A rail over `scenario` whose activity reads are held from the start.
fn open_held(cx: &mut TestAppContext, scenario: &str) -> Rig {
    init(cx);
    let mock = Demo::named(scenario, Arc::new(ManualTimer::new())).unwrap();
    mock.hold_activity_reads();
    open_on(cx, mock, RailOptions::in_memory(false))
}

#[gpui::test]
fn the_rail_loads_before_activity_and_settles_when_it_lands(cx: &mut TestAppContext) {
    let r = open_held(cx, "normal");
    assert!(r.m(cx, |v| v.is_loaded()));
    assert!(!r.m(cx, |v| v.activity_settled()));
    assert!(r.m(cx, |v| v.store().snap.activity.is_empty()));
    assert!(
        r.props(cx).iter().any(|p| !p.group.lanes.is_empty()),
        "lanes show before activity"
    );
    assert!(r.exists(cx, ids::lane("my-game", "alpha")));
    assert_eq!(
        r.mock.activity_reads(),
        1,
        "one follow-up read, after the batch"
    );

    let calls = Rc::new(std::cell::Cell::new(0));
    let seen = calls.clone();
    cx.update(|cx| AppModel::when_settled(&r.model, cx, move |_| seen.set(seen.get() + 1)));
    cx.run_until_parked();
    assert_eq!(calls.get(), 0);

    r.mock.release_activity_reads();
    cx.run_until_parked();
    assert!(r.m(cx, |v| v.activity_settled()));
    assert!(!r.m(cx, |v| v.store().snap.activity.is_empty()));
    assert_eq!(calls.get(), 1);
    r.rail.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(calls.get(), 1);
}

#[gpui::test]
fn a_failed_follow_up_read_still_settles(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
    mock.fail_next_activity_read();
    let r = open_on(cx, mock, RailOptions::in_memory(false));
    assert!(r.m(cx, |v| v.is_loaded() && v.activity_settled()));
    assert!(r.m(cx, |v| v.store().snap.activity.is_empty()));
}

#[gpui::test]
fn events_keep_flowing_while_the_follow_up_read_is_held(cx: &mut TestAppContext) {
    let r = open_held(cx, "normal");
    assert_eq!(
        r.m(cx, |v| v.store().active_resolved().map(str::to_string)),
        Some("my-game".into())
    );
    // Switched behind the rail's back: only the event loop brings it in.
    block_on(keitora_surfaces::Projects::set_active_project(
        &r.mock, "proj",
    ))
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        r.m(cx, |v| v.store().active_resolved().map(str::to_string)),
        Some("proj-core".into())
    );
    assert!(!r.m(cx, |v| v.activity_settled()));
    r.mock.release_activity_reads();
    cx.run_until_parked();
    assert!(r.m(cx, |v| v.activity_settled()));
}

#[gpui::test]
fn an_activity_change_announcement_reads_activity_again(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(r.m(cx, |v| v.activity_settled()));
    let reads = r.mock.activity_reads();
    // A tick moves the builds; the announcement is what brings them in (no poll here).
    let before = r.m(cx, |v| v.store().snap.activity.clone());
    r.mock.tick();
    cx.run_until_parked();
    assert_eq!(r.m(cx, |v| v.store().snap.activity.clone()), before);
    r.mock.announce_activity_changed();
    cx.run_until_parked();
    assert_eq!(r.mock.activity_reads(), reads + 1);
    assert_ne!(r.m(cx, |v| v.store().snap.activity.clone()), before);
}

#[gpui::test]
fn an_announcement_before_the_follow_up_lands_settles_the_rail(cx: &mut TestAppContext) {
    let r = open_held(cx, "normal");
    r.mock.announce_activity_changed();
    cx.run_until_parked();
    // Queued behind the held follow-up rather than read alongside it.
    assert_eq!(r.mock.activity_reads(), 1);
    assert!(!r.m(cx, |v| v.activity_settled()));
    r.mock.release_activity_reads();
    cx.run_until_parked();
    assert_eq!(
        r.mock.activity_reads(),
        2,
        "the announcement read once after"
    );
    assert!(r.m(cx, |v| v.activity_settled()));
    assert!(!r.m(cx, |v| v.store().snap.activity.is_empty()));
}

#[gpui::test]
fn announcements_during_a_held_read_coalesce_and_never_block_events(cx: &mut TestAppContext) {
    let r = open_held(cx, "normal");
    for _ in 0..3 {
        r.mock.announce_activity_changed();
    }
    cx.run_until_parked();
    assert_eq!(
        r.mock.activity_reads(),
        1,
        "only the held follow-up is in flight"
    );
    // Events behind the announcements are applied while the read is still held.
    block_on(keitora_surfaces::Projects::set_active_project(
        &r.mock, "proj",
    ))
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        r.m(cx, |v| v.store().active_resolved().map(str::to_string)),
        Some("proj-core".into())
    );
    r.mock.release_activity_reads();
    cx.run_until_parked();
    assert_eq!(
        r.mock.activity_reads(),
        2,
        "three announcements cost one more read"
    );
    assert!(r.m(cx, |v| v.activity_settled()));
}

#[gpui::test]
fn the_first_activity_apply_from_any_source_is_stamped(cx: &mut TestAppContext) {
    use keitora_probe_counters::stamps::with_recorder;
    let (r, held) = with_recorder(|| open_held(cx, "normal"));
    assert!(!held.contains(&"first_activity_apply"), "{held:?}");
    // Held reads stamp nothing; the first answer after the release does, once.
    let (_, seen) = with_recorder(|| {
        r.mock.announce_activity_changed();
        cx.run_until_parked();
    });
    assert_eq!(r.mock.activity_reads(), 1);
    r.mock.release_activity_reads();
    let (_, later) = with_recorder(|| cx.run_until_parked());
    let count = |v: &[&str]| v.iter().filter(|n| **n == "first_activity_apply").count();
    assert_eq!(count(&seen), 0, "{seen:?}");
    assert_eq!(count(&later), 1, "{later:?}");
    assert!(r.m(cx, |v| v.activity_settled()));
}

// ── Live ticks and pulses: what re-renders ──────────────────────────────────

/// A live rail as the app runs it: the mock ticking on the executor every
/// `ACTIVITY_POLL`, the activity poll on, and the clock following the mock. `expanded`
/// opens those groups (`None`: the first run's default, the active group).
fn open_live(
    cx: &mut TestAppContext,
    scenario: &str,
    expanded: Option<Vec<String>>,
    reduce_motion: bool,
) -> Rig {
    init(cx);
    cx.update(|cx| cx.set_reduce_motion(reduce_motion));
    let timer: Arc<dyn Timer> = Arc::new(GpuiTimer(cx.executor()));
    let mock = Demo::named(scenario, Arc::clone(&timer)).unwrap();
    cx.executor()
        .spawn(mock.ticker(timer, ACTIVITY_POLL))
        .detach();
    let clock: Arc<dyn Clock> = Arc::new(mock.clone());
    let keitora = mock.keitora();
    let opts = RailOptions {
        expanded,
        ..RailOptions::in_memory(true)
    };
    let (handle, model, rail) = rail_window(cx, keitora, opts, clock, 1400.);
    cx.run_until_parked();
    let r = Rig {
        handle,
        model,
        rail,
        mock,
    };
    r.frame(cx);
    r
}

impl Rig {
    /// Draw a frame as the platform does: only dirty views re-render. (`win` refreshes
    /// the whole window first, which bypasses every view cache.)
    fn frame(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }

    /// Each group's render count so far.
    fn renders(&self, cx: &mut TestAppContext) -> HashMap<String, u64> {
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
}

/// What one live tick did to the groups.
#[derive(Debug, Default)]
struct TickRecord {
    /// How many times each group was notified (its props changed).
    notified: HashMap<String, u64>,
    /// How many times each group rendered.
    rendered: HashMap<String, u64>,
    /// Groups whose card moved (a group above changed height). GPUI's view cache is
    /// keyed on the view's bounds, origin included, so a moved group re-renders too.
    moved: Vec<String>,
}

impl Rig {
    /// Each group's card top, as last laid out.
    fn tops(&self, cx: &mut TestAppContext) -> HashMap<String, f32> {
        self.m(cx, |m| {
            m.store()
                .props()
                .iter()
                .zip(&m.store().layout().cards)
                .map(|(p, c)| (p.group.key.clone(), c.top))
                .collect()
        })
    }
}

/// Run `ticks` live ticks (the mock's tick, its pushed events and the activity poll),
/// drawing after each, and record what each tick notified, rendered and moved. Every
/// notification must carry props that differ from the group's previous ones.
fn live_ticks(
    cx: &mut TestAppContext,
    scenario: &str,
    expanded: Option<Vec<String>>,
    ticks: usize,
) -> (Vec<TickRecord>, usize) {
    let r = open_live(cx, scenario, expanded, true);
    let first = r.props(cx);
    let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(String, GroupProps)>::new()));
    let _subs: Vec<_> = cx.update(|cx| {
        first
            .iter()
            .map(|p| {
                let key = p.group.key.clone();
                let log = log.clone();
                let view = r.rail.read(cx).group(&key).unwrap().clone();
                cx.observe(&view, move |v, cx| {
                    let props = v.read(cx).props().clone();
                    log.borrow_mut().push((key.clone(), props));
                })
            })
            .collect()
    });
    let mut last: HashMap<String, GroupProps> = first
        .into_iter()
        .map(|p| (p.group.key.clone(), p))
        .collect();
    let mut out = Vec::new();
    for _ in 0..ticks {
        let (renders, tops) = (r.renders(cx), r.tops(cx));
        cx.executor().advance_clock(ACTIVITY_POLL);
        cx.run_until_parked();
        r.frame(cx);
        let mut rec = TickRecord::default();
        for (key, props) in log.borrow_mut().drain(..) {
            let prev = last.insert(key.clone(), props.clone());
            assert_ne!(
                prev.as_ref(),
                Some(&props),
                "{key}: notified, props unchanged"
            );
            *rec.notified.entry(key).or_default() += 1;
        }
        for (key, n) in r.renders(cx) {
            let d = n - renders.get(&key).copied().unwrap_or(0);
            if d > 0 {
                rec.rendered.insert(key, d);
            }
        }
        let now = r.tops(cx);
        rec.moved = now
            .iter()
            .filter(|(k, top)| tops.get(*k).is_some_and(|t| t != *top))
            .map(|(k, _)| k.clone())
            .collect();
        out.push(rec);
    }
    assert_eq!(r.mock.ticks(), ticks as u64);
    (out, last.len())
}

/// V1 over live ticks: each tick renders exactly the groups it changed (once each, at
/// most once per notification) plus any it moved, and nothing else. Returns how many
/// (tick, group) pairs were left alone, all of which rendered 0 times.
fn renders_follow_changes(
    cx: &mut TestAppContext,
    scenario: &str,
    expanded: Option<Vec<String>>,
    ticks: usize,
) -> TickSummary {
    let (recs, groups) = live_ticks(cx, scenario, expanded, ticks);
    let mut sum = TickSummary {
        group_ticks: groups * ticks,
        ..TickSummary::default()
    };
    for (i, rec) in recs.iter().enumerate() {
        for (key, n) in &rec.notified {
            let got = rec.rendered.get(key).copied().unwrap_or(0);
            assert!(got >= 1, "tick {i}: {key} changed but did not render");
            assert!(
                got <= *n + 1,
                "tick {i}: {key} rendered {got} for {n} changes"
            );
            sum.changed += 1;
        }
        for (key, n) in &rec.rendered {
            sum.renders += *n as usize;
            if !rec.notified.contains_key(key) {
                sum.moved_renders += *n as usize;
            }
            assert!(
                rec.notified.contains_key(key) || rec.moved.contains(key),
                "tick {i}: {key} rendered {n} times without a change or a move"
            );
        }
        let touched = rec
            .notified
            .keys()
            .chain(&rec.moved)
            .collect::<std::collections::HashSet<_>>()
            .len();
        sum.untouched += groups - touched;
    }
    eprintln!("{scenario}: {sum:?} over {ticks} ticks");
    sum
}

/// Totals over a live-tick run, (tick, group) pairs.
#[derive(Debug, Default)]
struct TickSummary {
    group_ticks: usize,
    /// Pairs where the group's props changed.
    changed: usize,
    /// Pairs where the group neither changed nor moved: each rendered 0 times.
    untouched: usize,
    renders: usize,
    /// Renders of groups that only moved.
    moved_renders: usize,
}

#[gpui::test]
fn live_ticks_render_only_changed_groups_normal(cx: &mut TestAppContext) {
    let all = ["my-game", "shared-tools", "proj", "other-proj"].map(String::from);
    let sum = renders_follow_changes(cx, "normal", Some(all.to_vec()), 8);
    assert!(sum.changed > 0, "the ticks moved something");
    assert!(sum.untouched > 0, "some group was left alone");
    assert!(sum.changed + sum.untouched <= sum.group_ticks);
}

#[gpui::test]
fn live_ticks_render_only_changed_groups_large(cx: &mut TestAppContext) {
    let sum = renders_follow_changes(cx, "large", None, 8);
    assert!(sum.changed > 0, "the ticks moved something");
    assert!(sum.untouched > 0, "some group was left alone");
    assert!(sum.changed + sum.untouched <= sum.group_ticks);
}

/// Frames for `ms` of virtual time at the pulse rate, with nothing ticking.
fn run_frames(r: &Rig, cx: &mut TestAppContext, ms: u64) {
    let step = Duration::from_millis((1000.0 / crate::motion::PULSE_FPS).ceil() as u64);
    let mut left = Duration::from_millis(ms);
    while !left.is_zero() {
        let d = step.min(left);
        cx.executor().advance_clock(d);
        cx.run_until_parked();
        r.frame(cx);
        left -= d;
    }
}

/// The normal scenario with every group open, so it has every kind of pulse.
fn open_pulsing(cx: &mut TestAppContext, reduced: bool) -> Rig {
    init(cx);
    cx.update(|cx| cx.set_reduce_motion(reduced));
    let all = ["my-game", "shared-tools", "proj", "other-proj"].map(String::from);
    let opts = RailOptions {
        expanded: Some(all.to_vec()),
        ..RailOptions::in_memory(false)
    };
    let r = open_with(cx, "normal", opts);
    r.frame(cx);
    r
}

#[gpui::test]
fn pulses_never_re_render_a_group(cx: &mut TestAppContext) {
    // No ticker: only the pulses could re-render anything.
    let r = open_pulsing(cx, false);
    let pulsing = crate::motion::pulses(&r.props(cx));
    assert!(pulsing.blocks > 0 && pulsing.rings > 0 && pulsing.work_dots > 0);
    let start = r.renders(cx);
    // The pulses run in the scene: five seconds of frames render no group.
    run_frames(&r, cx, 5_000);
    assert_eq!(r.renders(cx), start);
}

/// Each pulse the props call for, as (its static element's id, its sprites' id).
fn pulse_ids(props: &[GroupProps]) -> Vec<(SharedString, SharedString)> {
    use crate::rail::group_view::header_view;
    let mut out = Vec::new();
    for p in props {
        let k = p.group.key.as_str();
        let view = header_view(&p.group.summary_stats, p.expanded);
        if view.waiting {
            out.push((ids::group_ring(k), ids::pulse_ring(k)));
        }
        if view.work.is_some() {
            out.push((ids::group_dot(k), ids::pulse_group_dot(k)));
        }
        if !p.expanded {
            continue;
        }
        for lane in &p.group.lanes {
            let n = lane.name.as_str();
            let selected = p.selected.as_deref() == Some(n);
            if crate::motion::block_pulses(lane, selected) {
                out.push((ids::lane_block(k, n), ids::pulse_block(k, n)));
            }
            if lane.activity.as_ref().is_some_and(|a| a.working) {
                out.push((ids::lane_dot(k, n), ids::pulse_lane_dot(k, n)));
            }
        }
    }
    out
}

#[gpui::test]
fn pulsing_elements_draw_as_sprites(cx: &mut TestAppContext) {
    let r = open_pulsing(cx, false);
    let pulses = pulse_ids(&r.props(cx));
    assert_eq!(pulses.len(), crate::motion::pulses(&r.props(cx)).total());
    for (still, sprites) in &pulses {
        assert!(r.exists(cx, sprites.clone()), "{sprites}");
        assert!(!r.exists(cx, still.clone()), "{still}");
    }
}

#[gpui::test]
fn reduced_motion_draws_the_static_look(cx: &mut TestAppContext) {
    let r = open_pulsing(cx, true);
    let pulses = pulse_ids(&r.props(cx));
    assert!(!pulses.is_empty());
    for (still, sprites) in &pulses {
        assert!(r.exists(cx, still.clone()), "{still}");
        assert!(!r.exists(cx, sprites.clone()), "{sprites}");
    }
}

/// The quads painted at `bounds` (logical pixels) in the last frame.
fn quads_at(r: &Rig, cx: &mut TestAppContext, bounds: Bounds<Pixels>) -> usize {
    r.win(cx, |w, _| {
        let b = bounds.scale(w.scale_factor());
        let near = |a: f32, b: f32| (a - b).abs() < 0.5;
        w.painted_quads()
            .iter()
            .filter(|q| {
                near(q.bounds.origin.x.0, b.origin.x.0)
                    && near(q.bounds.origin.y.0, b.origin.y.0)
                    && near(q.bounds.size.width.0, b.size.width.0)
                    && near(q.bounds.size.height.0, b.size.height.0)
            })
            .count()
    })
}

/// A pulsing block's sprites cover exactly its box, and no quad (its static fill and
/// glow) is painted there; under reduced motion the static quad is back.
#[gpui::test]
fn a_pulsing_block_paints_no_static_quad(cx: &mut TestAppContext) {
    let r = open_pulsing(cx, false);
    let (k, n) = r
        .props(cx)
        .iter()
        .find_map(|p| {
            let lane = p.group.lanes.iter().find(|l| {
                p.expanded && crate::motion::block_pulses(l, p.selected.as_deref() == Some(&l.name))
            })?;
            Some((p.group.key.clone(), lane.name.clone()))
        })
        .expect("a pulsing block");
    let block = r.win(cx, |w, _| w.find(ids::pulse_block(&k, &n)).bounds());
    let row = r.win(cx, |w, _| w.find(ids::lane(&k, &n)).bounds());
    // The block (and so its shape sprite, laid out at the lane's metric height) fills
    // the lane row's height.
    assert_eq!(block.size.height, row.size.height);
    assert_eq!(block.size.width, px(14.));
    assert_eq!(quads_at(&r, cx, block), 0);

    let still = open_pulsing(cx, true);
    let block = still.win(cx, |w, _| w.find(ids::lane_block(&k, &n)).bounds());
    assert!(quads_at(&still, cx, block) > 0);
}

#[gpui::test]
fn the_selected_lane_never_pulses(cx: &mut TestAppContext) {
    let r = open_pulsing(cx, false);
    let (k, n) = r
        .props(cx)
        .iter()
        .find_map(|p| {
            let lane = p
                .group
                .lanes
                .iter()
                .find(|l| p.expanded && crate::motion::block_pulses(l, false))?;
            Some((p.group.key.clone(), lane.name.clone()))
        })
        .expect("a pulsing block");
    assert!(r.exists(cx, ids::pulse_block(&k, &n)));
    r.click(cx, ids::lane(&k, &n));
    assert_eq!(r.selected(cx).as_deref(), Some(n.as_str()));
    assert!(r.exists(cx, ids::lane_block(&k, &n)));
    assert!(!r.exists(cx, ids::pulse_block(&k, &n)));
}

#[gpui::test]
fn reduced_motion_stops_every_pulse(cx: &mut TestAppContext) {
    let r = open_pulsing(cx, true);
    let start = r.renders(cx);
    run_frames(&r, cx, 2_000);
    assert_eq!(r.renders(cx), start);
}

// ── Collapse and persistence ─────────────────────────────────────────────────

#[gpui::test]
fn collapse_toggles_and_persists_to_the_state_file(cx: &mut TestAppContext) {
    let dir = TempDir::new("collapse");
    let opts = || RailOptions {
        state: StateFile::at(dir.file()),
        ..RailOptions::in_memory(false)
    };
    let r = open_with(cx, "normal", opts());
    // First run: the active project's group opens, and that is stored.
    assert_eq!(r.expanded(cx), ["my-game"]);
    assert_eq!(
        StateFile::at(dir.file()).load(),
        Some(vec!["my-game".into()])
    );

    // Open another group from its header.
    r.click(cx, ids::group_head("shared-tools"));
    assert_eq!(r.expanded(cx), ["my-game", "shared-tools"]);
    assert!(r.exists(cx, ids::lane("shared-tools", "main")));
    let p = r.props_of(cx, "shared-tools");
    let h = r.win(cx, |w, _| {
        f32::from(w.find(ids::group("shared-tools")).bounds().size.height)
    });
    assert!(
        (h - p.height).abs() < 0.01,
        "rendered {h}, model {}",
        p.height
    );

    // Close the active one: its lanes go, and only the other stays stored.
    r.click(cx, ids::group_head("my-game"));
    assert!(!r.exists(cx, ids::lane("my-game", "main")));
    assert_eq!(
        StateFile::at(dir.file()).load(),
        Some(vec!["shared-tools".into()])
    );

    // A new rail over the same file starts from it, not from the first-run seed.
    let again = open_on(cx, r.mock.clone(), opts());
    assert_eq!(again.expanded(cx), ["shared-tools"]);
    assert!(!again.exists(cx, ids::lane("my-game", "main")));
}

#[gpui::test]
fn an_active_project_change_opens_its_group(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    // Collapse everything, then switch project from a lane of a collapsed group.
    r.click(cx, ids::group_head("my-game"));
    assert!(r.expanded(cx).is_empty());
    r.mock.clear_log();
    r.model.update(cx, |v, cx| {
        v.lane_action("other-proj", None, PendingAction::NewWorktree, cx)
    });
    cx.run_until_parked();
    assert_eq!(r.expanded(cx), ["other-proj"]);
    assert_eq!(
        r.actions(),
        [Action::SetActiveProject {
            key: "other-proj".into()
        }]
    );
    // The switch settled: the new-worktree dialog opened in the new project.
    assert!(r.exists(cx, ids::CREATE_WORKTREE_OK));
}

// ── New worktree ─────────────────────────────────────────────────────────────

impl Rig {
    /// Type into the new-worktree dialog's name field.
    fn type_name(&self, cx: &mut TestAppContext, text: &str) {
        let text = text.to_string();
        self.act(cx, move |w, cx| w.input(&text, cx));
    }

    fn create_ok_disabled(&self, cx: &mut TestAppContext) -> bool {
        // A disabled button ignores its click: nothing is logged.
        let before = self.mock.action_log().len();
        self.click(cx, ids::CREATE_WORKTREE_OK);
        self.mock.action_log().len() == before
    }
}

#[gpui::test]
fn a_new_worktree_is_created_then_selected(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(true));
    r.mock.clear_log();
    r.click(cx, ids::group_add("my-game"));
    let texts = r.painted_texts(cx);
    for t in [
        crate::dialog::create_worktree::TITLE,
        crate::dialog::create_worktree::DESCRIPTION,
        "Name",
        "Cancel",
        "Create",
    ] {
        assert!(texts.iter().any(|x| x == t), "{t} in {texts:?}");
    }
    // Empty (or blank) names can't be submitted.
    assert!(r.create_ok_disabled(cx));
    r.type_name(cx, "   ");
    assert!(r.create_ok_disabled(cx));
    r.press(cx, "enter");
    assert_eq!(r.actions(), []);
    // The field has the focus: typing reaches it, and Enter submits.
    r.type_name(cx, "delta");
    r.press(cx, "enter");
    assert_eq!(
        r.actions(),
        [Action::CreateWorktree {
            key: "my-game".into(),
            name: "delta".into()
        }]
    );
    assert!(
        !r.exists(cx, ids::CREATE_WORKTREE_OK),
        "it closes on success"
    );
    // The new lane shows up and is selected.
    assert!(r.exists(cx, ids::lane("my-game", "delta")));
    assert_eq!(r.selected(cx).as_deref(), Some("delta"));
}

#[gpui::test]
fn a_refused_name_shows_inline_and_keeps_the_dialog(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(true));
    r.click(cx, ids::group_add("my-game"));
    r.type_name(cx, "alpha");
    r.click(cx, ids::CREATE_WORKTREE_OK);
    assert!(r.exists(cx, ids::CREATE_WORKTREE_ERROR));
    let texts = r.painted_texts(cx);
    assert!(
        texts.contains(&"worktree \"alpha\" is already configured".to_string()),
        "{texts:?}"
    );
    assert!(r.exists(cx, ids::CREATE_WORKTREE_OK), "still open");
    assert_eq!(r.selected(cx).as_deref(), Some("main"));
    // A fixed name goes through; the error clears.
    r.type_name(cx, "2");
    r.click(cx, ids::CREATE_WORKTREE_OK);
    assert!(!r.exists(cx, ids::CREATE_WORKTREE_OK));
    assert_eq!(r.selected(cx).as_deref(), Some("alpha2"));
}

#[gpui::test]
fn a_busy_create_ignores_escape_and_cancel(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(true));
    r.mock.delay(
        ActionKind::CreateWorktree,
        std::time::Duration::from_secs(5),
    );
    r.click(cx, ids::group_add("my-game"));
    r.type_name(cx, "delta");
    r.click(cx, ids::CREATE_WORKTREE_OK);
    let texts = r.painted_texts(cx);
    assert!(
        texts
            .iter()
            .any(|t| t == crate::dialog::create_worktree::BUSY_NOTE),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t == "Creating…"), "{texts:?}");
    r.press(cx, "escape");
    r.click(cx, ids::CREATE_WORKTREE_CANCEL);
    assert!(r.exists(cx, ids::CREATE_WORKTREE_OK), "busy: still open");
}

#[gpui::test]
fn cancelling_a_new_worktree_creates_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(true));
    r.mock.clear_log();
    r.click(cx, ids::group_add("my-game"));
    r.type_name(cx, "delta");
    r.click(cx, ids::CREATE_WORKTREE_CANCEL);
    assert!(!r.exists(cx, ids::CREATE_WORKTREE_OK));
    // Opened again, the field starts empty; Escape cancels too.
    r.click(cx, ids::group_add("my-game"));
    assert!(r.create_ok_disabled(cx));
    r.press(cx, "escape");
    assert!(!r.exists(cx, ids::CREATE_WORKTREE_OK));
    assert_eq!(r.actions(), []);
}

// ── Add project ──────────────────────────────────────────────────────────────

use crate::dialog::add_project as add;
use crate::dialog::path_picker::PathPicker;
use crate::dialog::worktree_picker as picker;
use keitora_demo::folders::{EMPTY_PROJ, LEGACY_PROJ, NEW_PROJ, PLAIN_DIR};

impl Rig {
    /// Open the add-project dialog with the folder prompt answering `folder`.
    fn add_project(&self, cx: &mut TestAppContext, folder: Option<&'static str>) {
        cx.update(|cx| {
            cx.set_reduce_motion(true);
            PathPicker::set(cx, move || folder.map(std::path::PathBuf::from));
        });
        self.click(cx, ids::ADD_PROJECT);
    }

    fn shows(&self, cx: &mut TestAppContext, text: &str) -> bool {
        self.painted_texts(cx).iter().any(|t| t == text)
    }
}

#[gpui::test]
fn adding_a_project_onboards_it_then_tracks_the_picked_worktrees(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.add_project(cx, Some(NEW_PROJ));
    for t in [add::TITLE, add::NO_PROJECT, add::CHOOSE, "Cancel"] {
        assert!(r.shows(cx, t), "{t}");
    }
    assert!(
        !r.exists(cx, ids::ADD_PROJECT_IMPORT),
        "no legacy config here"
    );
    assert!(r.exists(cx, ids::DIALOG_CLOSE));
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    // Onboarded and active; the picker lists its worktrees, all checked.
    assert_eq!(
        r.actions()[0],
        Action::OnboardProject {
            path: NEW_PROJ.into()
        }
    );
    assert!(r.props(cx).iter().any(|p| p.group.key == "new-proj"));
    for t in [
        picker::PICK,
        picker::PICK_DETAIL,
        "Track 3 worktrees",
        "Skip for now",
    ] {
        assert!(r.shows(cx, t), "{t}");
    }
    for t in ["alpha", "feature/alpha", "D:/repos/new-proj-wt/alpha"] {
        assert!(r.shows(cx, t), "{t}");
    }
    // Uncheck bravo, then track the other two.
    r.click(cx, ids::picker_row("bravo"));
    assert!(r.shows(cx, "Track 2 worktrees"));
    r.click(cx, ids::PICKER_TRACK);
    let names = |a: &Action| match a {
        Action::SetWorktrees { key, entries } => Some((
            key.clone(),
            entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>(),
        )),
        _ => None,
    };
    assert_eq!(
        r.actions().iter().find_map(names),
        Some(("new-proj".to_string(), vec!["main".into(), "alpha".into()]))
    );
    assert!(!r.exists(cx, ids::PICKER), "done: the dialog closed");
    assert!(!r.exists(cx, ids::DIALOG_TITLE));
}

#[gpui::test]
fn the_picker_counts_down_to_none_and_can_be_skipped(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.add_project(cx, Some(NEW_PROJ));
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    for name in ["main", "alpha", "bravo"] {
        r.click(cx, ids::picker_row(name));
    }
    assert!(r.shows(cx, "Track 0 worktrees"));
    r.mock.clear_log();
    r.click(cx, ids::PICKER_TRACK);
    assert_eq!(r.actions(), [], "nothing to track");
    r.click(cx, ids::PICKER_DISMISS);
    assert!(!r.exists(cx, ids::PICKER));
    // The project stays added.
    assert!(r.props(cx).iter().any(|p| p.group.key == "new-proj"));
}

#[gpui::test]
fn a_refused_folder_shows_why_and_can_be_retried(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.add_project(cx, Some(PLAIN_DIR));
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    assert!(r.exists(cx, ids::ADD_PROJECT_ERROR));
    assert!(r.shows(
        cx,
        &format!("Path is not a git repository (no .git): {PLAIN_DIR}")
    ));
    r.click(cx, ids::ADD_PROJECT_RETRY);
    assert!(!r.exists(cx, ids::ADD_PROJECT_ERROR));
    assert!(!r.exists(cx, ids::ADD_PROJECT_RETRY));
    assert!(r.exists(cx, ids::ADD_PROJECT_CHOOSE));
}

#[gpui::test]
fn a_cancelled_folder_prompt_stays_on_the_entry_step(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.add_project(cx, None);
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    assert_eq!(r.actions(), []);
    assert!(r.exists(cx, ids::ADD_PROJECT_CHOOSE));
}

#[gpui::test]
fn the_add_project_dialog_closes_every_way(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let closers: [fn(&Rig, &mut TestAppContext); 3] = [
        |r, cx| r.click(cx, ids::ADD_PROJECT_CANCEL),
        |r, cx| r.click(cx, ids::DIALOG_CLOSE),
        |r, cx| r.press(cx, "escape"),
    ];
    for close in closers {
        r.add_project(cx, Some(NEW_PROJ));
        assert!(r.exists(cx, ids::ADD_PROJECT_CHOOSE));
        close(&r, cx);
        assert!(!r.exists(cx, ids::ADD_PROJECT_CHOOSE));
    }
    // Enter does nothing.
    r.add_project(cx, Some(NEW_PROJ));
    r.press(cx, "enter");
    assert!(r.exists(cx, ids::ADD_PROJECT_CHOOSE));
}

#[gpui::test]
fn a_dialog_dismissed_during_the_folder_prompt_adds_nothing(cx: &mut TestAppContext) {
    use futures::channel::oneshot;
    type Slot = Rc<RefCell<Vec<oneshot::Sender<Option<std::path::PathBuf>>>>>;
    let r = open(cx, "normal");
    let prompts: Slot = Rc::default();
    let held = prompts.clone();
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        cx.set_global(PathPicker(Rc::new(move |_| {
            let (tx, rx) = oneshot::channel();
            held.borrow_mut().push(tx);
            rx
        })));
    });
    r.mock.clear_log();
    r.click(cx, ids::ADD_PROJECT);
    // A second click while the prompt is up asks nothing more.
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    assert_eq!(prompts.borrow().len(), 1);
    // Dismissed, then the prompt answers: nothing is onboarded.
    r.press(cx, "escape");
    assert!(!r.exists(cx, ids::ADD_PROJECT_CHOOSE));
    let tx = prompts.borrow_mut().pop().unwrap();
    let _ = tx.send(Some(NEW_PROJ.into()));
    cx.run_until_parked();
    assert_eq!(r.actions(), []);
    assert!(r.props(cx).iter().all(|p| p.group.key != "new-proj"));
}

#[gpui::test]
fn a_legacy_config_is_offered_and_imported(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let found = format!("{LEGACY_PROJ}/shared/task-config.json");
    r.mock.set_legacy(Some(&found));
    r.add_project(cx, None);
    assert!(r.exists(cx, ids::ADD_PROJECT_IMPORT));
    assert!(r.shows(cx, add::IMPORT));
    assert!(r.shows(cx, &format!("Found a legacy config at {found}")));
    r.click(cx, ids::ADD_PROJECT_IMPORT);
    assert!(r.actions().contains(&Action::MigrateLegacy));
    assert!(r.props(cx).iter().any(|p| p.group.key == "legacy-proj"));
    assert!(!r.exists(cx, ids::ADD_PROJECT_CHOOSE), "imported: closed");
}

#[gpui::test]
fn a_failed_discovery_can_be_retried_and_an_empty_one_says_so(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.fail_next(ActionKind::DiscoverWorktrees);
    r.add_project(cx, Some(NEW_PROJ));
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    assert!(r.shows(cx, picker::FAILED));
    assert!(r.shows(cx, "injected failure: DiscoverWorktrees"));
    r.click(cx, ids::PICKER_RETRY);
    assert!(r.shows(cx, "Track 3 worktrees"));
    r.click(cx, ids::PICKER_DISMISS);

    r.add_project(cx, Some(EMPTY_PROJ));
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    for t in [picker::NONE_FOUND, picker::NONE_FOUND_DETAIL, "Continue"] {
        assert!(r.shows(cx, t), "{t}");
    }
    r.click(cx, ids::PICKER_DISMISS);
    assert!(!r.exists(cx, ids::PICKER));
}

#[gpui::test]
fn a_failed_save_shows_inline_and_keeps_the_picker(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.fail_next(ActionKind::SetWorktrees);
    r.add_project(cx, Some(NEW_PROJ));
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    r.click(cx, ids::PICKER_TRACK);
    assert!(r.exists(cx, ids::PICKER_ERROR));
    assert!(r.shows(cx, "injected failure: SetWorktrees"));
    assert!(r.shows(cx, "Track 3 worktrees"), "ready to try again");
    r.click(cx, ids::PICKER_TRACK);
    assert!(!r.exists(cx, ids::PICKER));
}

#[gpui::test]
fn the_picker_reads_discovering_while_it_waits(cx: &mut TestAppContext) {
    let timer = ManualTimer::new();
    let mock = Demo::named("normal", Arc::new(timer.clone())).unwrap();
    init(cx);
    let r = open_on(cx, mock, RailOptions::in_memory(false));
    r.mock.delay(
        ActionKind::DiscoverWorktrees,
        std::time::Duration::from_secs(1),
    );
    r.add_project(cx, Some(NEW_PROJ));
    r.click(cx, ids::ADD_PROJECT_CHOOSE);
    assert!(r.shows(cx, picker::DISCOVERING));
    timer.advance(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(r.shows(cx, "Track 3 worktrees"));
}

// ── Worktree menu ────────────────────────────────────────────────────────────

#[gpui::test]
fn the_worktree_menu_lists_each_lane_states_entries(cx: &mut TestAppContext) {
    let r = open(cx, "normal");

    // A live Claude lane: restart, fresh, the moves (Antigravity isn't installed),
    // terminate.
    r.right_click(cx, ids::lane("my-game", "main"));
    assert!(r.exists(cx, ids::POPUP_MENU), "the menu opens");
    let main = s(&[
        ("Restart session", true),
        ("Start fresh conversation", true),
        ("Transfer to Codex", true),
        ("Switch to Antigravity", false),
        ("Terminate session", true),
    ]);
    assert_eq!(r.menu_rows(cx), main);
    let painted = r.painted_texts(cx);
    for (label, _) in &main {
        assert!(painted.contains(label), "{label} not painted: {painted:?}");
    }
    r.press(cx, "escape");
    assert!(!r.exists(cx, ids::POPUP_MENU), "Escape closes it");

    // A driven Codex lane ends with its drive entries.
    r.right_click(cx, ids::lane("my-game", "alpha"));
    let rows = r.menu_rows(cx);
    assert_eq!(rows[2].0, "Transfer to Claude");
    let tail: Vec<&str> = rows[rows.len() - 3..]
        .iter()
        .map(|(l, _)| l.as_str())
        .collect();
    assert_eq!(tail, ["Take over", "Pause driver", "Release"]);
    r.press(cx, "escape");

    // A terminated lane can only launch.
    r.right_click(cx, ids::lane("my-game", "charlie"));
    assert_eq!(
        r.menu_rows(cx),
        s(&[("Launch", true), ("Launch fresh", true)])
    );
    r.press(cx, "escape");

    // An inactive project's lane leads with a heading and Focus.
    r.click(cx, ids::group_head("proj"));
    r.right_click(cx, ids::lane("proj", "bravo"));
    let rows = r.menu_rows(cx);
    assert_eq!(
        rows[..3],
        s(&[
            ("# proj / bravo", false),
            ("Focus", true),
            ("Restart session", true)
        ])[..]
    );
    r.press(cx, "escape");

    // A missing worktree has no menu at all.
    let before = r.read(cx, |v| v.last_menu().cloned());
    r.right_click(cx, ids::lane("proj", "charlie"));
    assert!(!r.exists(cx, ids::POPUP_MENU));
    assert_eq!(r.read(cx, |v| v.last_menu().cloned()), before);
}

#[gpui::test]
fn worktree_menu_picks_reach_the_mock(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();

    // Keyboard: the first entry is "Restart session". The session is busy, so it asks first;
    // Tab reaches the confirm button and Enter presses it.
    r.right_click(cx, ids::lane("my-game", "main"));
    r.press(cx, "down");
    r.press(cx, "enter");
    assert!(!r.exists(cx, ids::POPUP_MENU));
    assert!(r.exists(cx, ids::CONFIRM_OK));
    assert!(r.actions().is_empty(), "nothing runs before the confirm");
    let ok_focused = |cx: &mut TestAppContext| {
        let id = gpui_kit::SharedString::from(ids::CONFIRM_OK);
        r.win(cx, move |w, _| {
            w.try_find(id).and_then(|e| e.focused()) == Some(true)
        })
    };
    for _ in 0..3 {
        if ok_focused(cx) {
            break;
        }
        r.press(cx, "tab");
    }
    assert!(ok_focused(cx), "Tab reaches the confirm button");
    r.press(cx, "enter");
    assert!(!r.exists(cx, ids::CONFIRM_OK));
    assert_eq!(
        r.actions(),
        [Action::SessionRestart {
            project: "my-game".into(),
            worktree: "main".into(),
            fresh: false
        }]
    );

    // Pointer: "Terminate session" ends the session, and the lane shows it.
    r.mock.clear_log();
    r.right_click(cx, ids::lane("my-game", "bravo"));
    r.click(cx, crate::menu::item_id("Terminate session"));
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(
        r.actions(),
        [Action::SessionTerminate {
            project: "my-game".into(),
            worktree: "bravo".into()
        }]
    );
    let bravo = r.props_of(cx, "my-game");
    assert!(bravo
        .group
        .lanes
        .iter()
        .any(|l| l.name == "bravo" && l.terminated));

    // A disabled entry is skipped by the keyboard and ignores a click.
    r.mock.clear_log();
    r.right_click(cx, ids::lane("my-game", "main"));
    r.click(cx, crate::menu::item_id("Switch to Antigravity"));
    assert!(r.actions().is_empty());
    r.press(cx, "escape");

    // The moves and the drive entries are recorded; drive entries never switch. A transfer
    // to Codex reads its transcript and asks first.
    r.right_click(cx, ids::lane("my-game", "main"));
    r.click(cx, crate::menu::item_id("Transfer to Codex"));
    r.click(cx, ids::CONFIRM_OK);
    r.right_click(cx, ids::lane("my-game", "alpha"));
    r.click(cx, crate::menu::item_id("Pause driver"));
    assert_eq!(
        r.actions(),
        [
            Action::TransferPreview {
                project: "my-game".into(),
                worktree: "main".into(),
            },
            Action::Transfer {
                project: "my-game".into(),
                worktree: "main".into(),
                to: CliKind::Codex,
                mode: keitora_surfaces::transfer::TransferMode::Transfer,
                jsonl: Some(keitora_demo::default_preview().path),
            },
            Action::Drive {
                project: "my-game".into(),
                driven: "alpha".into(),
                action: keitora_surfaces::drive::DriveAction::Pause { paused: true }
            },
        ]
    );
}

#[gpui::test]
fn killing_a_running_session_asks_first_and_an_ended_one_does_not(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    // my-game/main is busy. Cancel, Escape and Enter (Cancel is the first button) all leave
    // it running, for each of the three kills.
    for kill in [
        "Restart session",
        "Start fresh conversation",
        "Terminate session",
    ] {
        for key in [None, Some("escape"), Some("enter")] {
            r.right_click(cx, ids::lane("my-game", "main"));
            r.click(cx, crate::menu::item_id(kill));
            assert!(r.exists(cx, ids::CONFIRM_OK), "{kill}");
            match key {
                None => r.click(cx, ids::CONFIRM_CANCEL),
                Some(k) => r.press(cx, k),
            }
            assert!(!r.exists(cx, ids::CONFIRM_OK), "{kill} {key:?}");
        }
    }
    assert!(r.actions().is_empty(), "nothing was killed");

    // A confirmed fresh start goes through, fresh.
    r.right_click(cx, ids::lane("my-game", "main"));
    r.click(cx, crate::menu::item_id("Start fresh conversation"));
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(
        r.actions(),
        [Action::SessionRestart {
            project: "my-game".into(),
            worktree: "main".into(),
            fresh: true
        }]
    );

    // An offline session has nothing to kill: the restart runs without asking.
    r.mock.clear_log();
    r.model.update(cx, |v, cx| {
        v.lane_action(
            "my-game",
            Some("charlie"),
            PendingAction::Restart { fresh: false },
            cx,
        )
    });
    cx.run_until_parked();
    assert!(!r.exists(cx, ids::CONFIRM_OK));
    assert_eq!(
        r.actions(),
        [Action::SessionRestart {
            project: "my-game".into(),
            worktree: "charlie".into(),
            fresh: false
        }]
    );
}

#[test]
fn the_kill_confirm_says_reacts_copy_on_an_urgent_button() {
    let o = kill_confirm(SessionKill::Terminate);
    assert_eq!(o.title.as_ref(), "Terminate session?");
    assert_eq!(
        o.body.as_ref(),
        "This will terminate the running session. It stays down, and is not resumed, until you \
         launch it again."
    );
    assert_eq!(o.confirm_label.as_ref(), "Confirm terminate");
    assert_eq!(o.cancel_label.as_ref(), "Cancel");
    assert_eq!(o.tone, crate::dialog::frame::Tone::Danger);
    assert_eq!(
        kill_confirm(SessionKill::Restart).confirm_label.as_ref(),
        "Confirm kill"
    );
    assert_eq!(
        kill_confirm(SessionKill::Fresh).confirm_label.as_ref(),
        "Confirm fresh start"
    );
}

impl Rig {
    fn recovery_start_fresh(&self, cx: &mut TestAppContext, worktree: &str) {
        self.model.update(cx, |v, cx| {
            v.recovery_start_fresh("my-game".into(), worktree.into(), cx)
        });
        cx.run_until_parked();
    }
}

// ── Transfer confirm ─────────────────────────────────────────────────────────

impl Rig {
    /// Pick "Transfer to Codex" on `my-game`'s `main`.
    fn transfer_to_codex(&self, cx: &mut TestAppContext) {
        self.right_click(cx, ids::lane("my-game", "main"));
        self.click(cx, crate::menu::item_id("Transfer to Codex"));
    }
}

fn preview_of(path: &str) -> keitora_surfaces::transfer::TransferPreview {
    keitora_surfaces::transfer::TransferPreview {
        path: path.into(),
        filename: "11111111-1111-4111-8111-111111111111.jsonl".into(),
        mtime: "2026-02-03T04:05:06+00:00".into(),
        first_user_line: "Tidy the build scripts".into(),
    }
}

// A transcript that can't be read is toasted and nothing starts: no confirm, no transfer.
#[gpui::test]
fn a_preview_failure_toasts_and_starts_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock
        .set_transfer_preview(Err(keitora_surfaces::BackendError::Failed(
            "no Claude sessions found for this worktree".into(),
        )));
    r.mock.clear_log();
    r.transfer_to_codex(cx);
    assert!(!r.exists(cx, ids::CONFIRM_OK), "nothing to confirm");
    let t = notice(cx).expect("a toast");
    assert_eq!(
        (t.kind, t.body.as_str()),
        (
            ToastKind::Error,
            "no Claude sessions found for this worktree"
        )
    );
    assert_eq!(
        r.actions(),
        [Action::TransferPreview {
            project: "my-game".into(),
            worktree: "main".into(),
        }]
    );
}

// The confirm names the transcript; declined, nothing but the read ran.
#[gpui::test]
fn a_declined_transfer_confirm_starts_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.transfer_to_codex(cx);
    assert!(r.exists(cx, ids::CONFIRM_OK), "it asks first");
    assert!(r.shows(cx, "Transfer main to Codex?"));
    r.click(cx, ids::CONFIRM_CANCEL);
    assert!(!r.exists(cx, ids::CONFIRM_OK));
    assert_eq!(
        r.actions(),
        [Action::TransferPreview {
            project: "my-game".into(),
            worktree: "main".into(),
        }]
    );
}

// Confirmed, the transfer imports exactly the transcript the confirm named.
#[gpui::test]
fn a_confirmed_transfer_hands_the_previewed_path_to_the_backend(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let path = "C:/Users/x/.claude/projects/proj/11111111-1111-4111-8111-111111111111.jsonl";
    r.mock.set_transfer_preview(Ok(preview_of(path)));
    r.mock.clear_log();
    r.transfer_to_codex(cx);
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(
        r.actions().last(),
        Some(&Action::Transfer {
            project: "my-game".into(),
            worktree: "main".into(),
            to: CliKind::Codex,
            mode: keitora_surfaces::transfer::TransferMode::Transfer,
            jsonl: Some(path.into()),
        })
    );
}

// The confirm copy: what moves where, the file, its time and its first line, on an urgent
// button.
#[test]
fn the_transfer_confirm_names_the_file_its_time_and_its_first_line() {
    let o = transfer_confirm("alpha", &preview_of("C:/Users/x/a.jsonl"));
    assert_eq!(o.title.as_ref(), "Transfer alpha to Codex?");
    assert_eq!(
        o.body.as_ref(),
        "Codex will import this Claude session and it cannot be undone:\n\u{2022} \
         11111111-1111-4111-8111-111111111111.jsonl (modified 2026-02-03T04:05:06+00:00)\n\
         \u{201c}Tidy the build scripts\u{201d}\n\nIf this isn't the session you expect, \
         cancel and check the worktree first."
    );
    assert_eq!(o.confirm_label.as_ref(), "Transfer to Codex");
    assert_eq!(o.cancel_label.as_ref(), "Cancel");
    assert_eq!(o.tone, crate::dialog::frame::Tone::Danger);
}

// Start fresh from a recovering pane always asks, even for a session that reads offline
// (the kill rule would skip it); declined, nothing is called; confirmed, recovery is asked
// first (its fallback is `a_refused_start_fresh_follows_up_with_a_fresh_restart`).
#[gpui::test]
fn recovery_start_fresh_always_asks_first(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    // charlie reads offline: a plain restart there would not ask.
    r.recovery_start_fresh(cx, "charlie");
    assert!(r.exists(cx, ids::CONFIRM_OK), "it asks first");
    let title = kill_confirm(SessionKill::Fresh).title;
    assert!(r.shows(cx, title.as_ref()), "the fresh-start confirm");
    r.click(cx, ids::CONFIRM_CANCEL);
    assert!(r.mock.action_log().is_empty(), "declined: nothing called");

    r.recovery_start_fresh(cx, "charlie");
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(
        r.actions().first(),
        Some(&Action::RecoveryStartFresh {
            project: "my-game".into(),
            worktree: "charlie".into()
        })
    );
}

// A session recovery holds starts fresh in recovery's own turn: no ordinary restart.
#[gpui::test]
fn recovery_start_fresh_hands_a_queued_session_to_recovery(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.crash_server(false);
    cx.run_until_parked();
    r.mock.clear_log();
    r.recovery_start_fresh(cx, "main");
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(
        r.actions(),
        [Action::RecoveryStartFresh {
            project: "my-game".into(),
            worktree: "main".into()
        }]
    );
}
// The lane menu's entries reach their calls, and a settled one's notice is shown (what each
// notice says is `lane_actions_settle_into_a_success_or_a_failure_notice`).
#[gpui::test]
fn lane_menu_entries_reach_their_calls_and_show_their_notice(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.right_click(cx, ids::lane("my-game", "alpha"));
    r.click(cx, crate::menu::item_id("Pause driver"));
    let t = notice(cx).expect("a toast");
    assert_eq!(t.kind, ToastKind::Success);
    r.mock.fail_next(ActionKind::Drive);
    r.right_click(cx, ids::lane("my-game", "alpha"));
    r.click(cx, crate::menu::item_id("Release"));
    let t = notice(cx).expect("a toast");
    assert!(t.kind == ToastKind::Error && t.body.contains("injected failure"));
    r.right_click(cx, ids::lane("my-game", "bravo"));
    r.click(cx, crate::menu::item_id("Terminate session"));
    r.click(cx, ids::CONFIRM_OK);
    r.right_click(cx, ids::lane("my-game", "main"));
    r.click(cx, crate::menu::item_id("Restart session"));
    r.click(cx, ids::CONFIRM_OK);
    let (game, s) = ("my-game".to_string(), |v: &str| v.to_string());
    assert_eq!(
        r.actions(),
        [
            Action::Drive {
                project: game.clone(),
                driven: s("alpha"),
                action: keitora_surfaces::drive::DriveAction::Pause { paused: true }
            },
            Action::Drive {
                project: game.clone(),
                driven: s("alpha"),
                action: keitora_surfaces::drive::DriveAction::Release
            },
            Action::SessionTerminate {
                project: game.clone(),
                worktree: s("bravo")
            },
            Action::SessionRestart {
                project: game,
                worktree: s("main"),
                fresh: false
            },
        ]
    );
}

#[gpui::test]
fn a_root_rail_toasts_attention_itself_and_jumps_on_click(cx: &mut TestAppContext) {
    // `--view rail`: no focus shell listens, so the rail shows the news.
    let r = open(cx, "normal");
    r.act(cx, |w, cx| r.rail.update(cx, |v, cx| v.host_toasts(w, cx)));
    let attention = |cx: &mut TestAppContext| {
        cx.read(|cx| crate::toast::shown(cx, crate::toast::Region::Attention))
    };
    assert_eq!(attention(cx), None, "the scenario's sessions are the seed");
    r.mock
        .set_session("my-game", "bravo", keitora_surfaces::SessionState::Waiting)
        .unwrap();
    cx.run_until_parked();
    let t = attention(cx).expect("an attention toast");
    assert_eq!(t.title.as_deref(), Some("Keitora — bravo"));
    r.click(cx, ids::TOAST_ATTENTION_BODY);
    assert_eq!(attention(cx), None);
    assert_eq!(r.selected(cx).as_deref(), Some("bravo"));
}

/// The bottom-right toast (the rail rig draws no layer; the queue is app-wide).
fn notice(cx: &mut TestAppContext) -> Option<crate::toast::Toast> {
    cx.read(|cx| crate::toast::shown(cx, crate::toast::Region::Notices))
}

// ── Project menu ─────────────────────────────────────────────────────────────

#[gpui::test]
fn the_project_menu_opens_from_the_more_button_and_returns_focus(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let group = r.read(cx, |v| v.group("shared-tools").unwrap().clone());

    r.click(cx, ids::group_more("shared-tools"));
    assert!(cx.read(|cx| group.read(cx).more_menu_open()));
    assert!(r.exists(cx, ids::POPUP_MENU));
    let reveal = crate::rail::menus::reveal_label(std::env::consts::OS);
    assert_eq!(
        r.menu_rows(cx),
        s(&[
            ("# shared-tools", false),
            ("New worktree…", true),
            (reveal, true),
            ("Collapse others", true),
            ("Expand all", true),
            ("Remove project…", true),
        ])
    );
    // The menu hangs below the button.
    let (more, menu) = r.win(cx, |w, _| {
        (
            w.find(ids::group_more("shared-tools")).bounds(),
            w.find(ids::POPUP_MENU).bounds(),
        )
    });
    assert!(menu.origin.y >= more.origin.y + more.size.height);

    // Escape closes it, and focus is back on the button.
    r.press(cx, "escape");
    assert!(!cx.read(|cx| group.read(cx).more_menu_open()));
    let focus = cx.read(|cx| group.read(cx).more_focus().clone());
    r.win(cx, |w, _| assert!(focus.is_focused(w)));

    // Collapse others, from the button.
    r.click(cx, ids::group_more("shared-tools"));
    r.click(cx, crate::menu::item_id("Collapse others"));
    assert_eq!(r.expanded(cx), ["shared-tools"]);
    r.win(cx, |w, _| assert!(focus.is_focused(w)));

    // Expand all, from a right-click on the header.
    r.right_click(cx, ids::group_head("proj"));
    r.click(cx, crate::menu::item_id("Expand all"));
    assert_eq!(
        r.expanded(cx),
        ["my-game", "other-proj", "proj", "shared-tools"]
    );

    // The active project can't be removed.
    r.right_click(cx, ids::group_head("my-game"));
    assert_eq!(
        r.menu_rows(cx).last(),
        Some(&("Remove project…".to_string(), false))
    );
    r.press(cx, "escape");
}

#[gpui::test]
fn project_menu_actions_reach_the_mock(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::group_head("proj"));
    r.mock.clear_log();

    r.click(cx, ids::group_more("proj"));
    r.click(
        cx,
        crate::menu::item_id(crate::rail::menus::reveal_label(std::env::consts::OS)),
    );
    r.click(cx, ids::group_more("proj"));
    r.click(cx, crate::menu::item_id("Remove project…"));
    // It asks first, and nothing is removed while it asks.
    assert_eq!(
        r.actions(),
        [Action::RevealProjectRoot { key: "proj".into() }]
    );
    let texts = r.painted_texts(cx);
    for t in [
        "Remove proj?",
        "It is removed from Keitora's registry only. Files on disk are not touched.",
        "Remove",
        "Cancel",
    ] {
        assert!(texts.iter().any(|x| x == t), "{t} in {texts:?}");
    }
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(
        r.actions(),
        [
            Action::RevealProjectRoot { key: "proj".into() },
            Action::RemoveProject { key: "proj".into() },
        ]
    );
    // The group is gone, and so is its open state, and a toast says so.
    assert!(r.props(cx).iter().all(|p| p.group.key != "proj"));
    let t = notice(cx).expect("a toast");
    assert_eq!(
        (t.kind, t.body.as_str()),
        (ToastKind::Success, "Removed proj from the registry.")
    );
    assert!(!r.expanded(cx).contains(&"proj".to_string()));

    // The header's + button asks for a new worktree in its (active) project.
    r.mock.clear_log();
    r.click(cx, ids::group_add("my-game"));
    assert!(r.exists(cx, ids::CREATE_WORKTREE_OK));
    assert_eq!(r.actions(), []);
}

#[gpui::test]
fn a_declined_removal_removes_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::group_head("proj"));
    r.mock.clear_log();
    for decline in [
        |r: &Rig, cx: &mut TestAppContext| r.click(cx, ids::CONFIRM_CANCEL),
        |r: &Rig, cx: &mut TestAppContext| r.press(cx, "escape"),
        // Enter presses Cancel, the first button (Radix focuses it).
        |r: &Rig, cx: &mut TestAppContext| r.press(cx, "enter"),
    ] {
        r.click(cx, ids::group_more("proj"));
        r.click(cx, crate::menu::item_id("Remove project…"));
        assert!(r.exists(cx, ids::CONFIRM_OK));
        decline(&r, cx);
        assert!(!r.exists(cx, ids::CONFIRM_OK));
    }
    assert_eq!(r.actions(), []);
    assert!(r.props(cx).iter().any(|p| p.group.key == "proj"));
    assert!(r.expanded(cx).contains(&"proj".to_string()));
}

// ── Lanes ────────────────────────────────────────────────────────────────────

#[gpui::test]
fn lane_clicks_select_and_lane_buttons_reach_the_mock(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert_eq!(r.selected(cx).as_deref(), Some("main"));
    r.mock.clear_log();

    r.click(cx, ids::lane("my-game", "bravo"));
    assert_eq!(r.selected(cx).as_deref(), Some("bravo"));
    assert!(r.actions().is_empty(), "the active project needs no switch");

    // The buttons act without selecting their lane; the diff button asks the view around
    // the rail to open the diff.
    let opened = Rc::new(RefCell::new(Vec::new()));
    let sink = opened.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&r.model, move |_, ev: &ModelEvent, _| {
            if let ModelEvent::OpenDiff { key, worktree } = ev {
                sink.borrow_mut().push((key.clone(), worktree.clone()));
            }
        })
    });
    r.click(cx, ids::lane_folder("my-game", "alpha"));
    r.click(cx, ids::lane_shell("my-game", "alpha"));
    r.click(cx, ids::lane_diff("my-game", "alpha"));
    assert_eq!(r.selected(cx).as_deref(), Some("bravo"));
    assert_eq!(
        *opened.borrow(),
        [("my-game".to_string(), "alpha".to_string())]
    );

    // The health glyph is a button on a lane.
    let mut findings = r.m(cx, |v| v.store().snap.health.clone());
    findings.push(finding("my-game", "main"));
    r.model
        .update(cx, |v, cx| v.apply(vec![Update::Health(findings)], cx));
    cx.run_until_parked();
    r.click(cx, ids::lane_health("my-game", "main"));
    assert_eq!(r.selected(cx).as_deref(), Some("bravo"));
    assert_eq!(
        r.actions(),
        [
            Action::OpenWorktreeFolder {
                project: "my-game".into(),
                worktree: "alpha".into()
            },
            Action::OpenWorktreeShell {
                project: "my-game".into(),
                worktree: "alpha".into()
            },
        ]
    );
}

#[gpui::test]
fn selecting_another_projects_lane_switches_then_selects_once_ready(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.set_cold_ticks(2);
    r.click(cx, ids::group_head("shared-tools"));
    r.mock.clear_log();

    r.click(cx, ids::lane("shared-tools", "alpha"));
    assert_eq!(
        r.actions(),
        [Action::SetActiveProject {
            key: "shared-tools".into()
        }]
    );
    // Cold: the project is active but not ready, so the focus waits.
    assert!(!r.mock.active_ready());
    assert!(r.m(cx, |v| v.store().ui.pending.is_some()));
    assert_ne!(r.selected(cx).as_deref(), Some("alpha"));

    for _ in 0..2 {
        r.mock.tick();
        cx.run_until_parked();
    }
    assert!(r.mock.active_ready());
    assert!(r.m(cx, |v| v.store().ui.pending.is_none()));
    assert_eq!(r.selected(cx).as_deref(), Some("alpha"));
    let p = r.props_of(cx, "shared-tools");
    assert!(p.group.is_active && p.selected.as_deref() == Some("alpha"));
}

#[gpui::test]
fn an_inactive_lanes_menu_action_runs_after_the_switch(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.set_cold_ticks(2);
    r.click(cx, ids::group_head("proj"));
    r.mock.clear_log();

    // Heading, Focus, then Restart session: two downs.
    r.right_click(cx, ids::lane("proj", "bravo"));
    r.press(cx, "down");
    r.press(cx, "down");
    r.press(cx, "enter");
    assert_eq!(
        r.actions(),
        [Action::SetActiveProject { key: "proj".into() }]
    );
    for _ in 0..2 {
        r.mock.tick();
        cx.run_until_parked();
    }
    // The lane's session is waiting, so the restart asks once the switch lands.
    r.click(cx, ids::CONFIRM_OK);
    // Runs against the project's resolved name, once, with the lane selected.
    let restarts: Vec<Action> = r
        .actions()
        .into_iter()
        .filter(|a| matches!(a, Action::SessionRestart { .. }))
        .collect();
    assert_eq!(
        restarts,
        [Action::SessionRestart {
            project: "proj-core".into(),
            worktree: "bravo".into(),
            fresh: false
        }]
    );
    assert_eq!(r.selected(cx).as_deref(), Some("bravo"));

    // A failed switch drops the pending focus.
    r.mock.fail_next(keitora_demo::ActionKind::SetActiveProject);
    r.click(cx, ids::group_head("other-proj"));
    r.click(cx, ids::lane("other-proj", "main"));
    assert!(r.m(cx, |v| v.store().ui.pending.is_none()));
    assert!(notice(cx).is_some_and(|t| t.kind == ToastKind::Error));
}

// ── Number hints ─────────────────────────────────────────────────────────────

#[gpui::test]
fn holding_ctrl_shows_lane_numbers_and_ctrl_n_selects(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let hint = |n| ids::lane_hint("my-game", n);
    assert!(!r.exists(cx, hint("main")));
    // The rail holds focus, so its key context sees the chords.
    let focus = r.read(cx, |v| v.focus_handle().clone());
    r.win(cx, |w, _| assert!(focus.is_focused(w)));

    // Held for less than the delay: nothing yet.
    r.set_modifiers(cx, Modifiers::control());
    cx.executor().advance_clock(HINT_DELAY / 2);
    cx.run_until_parked();
    assert!(!r.exists(cx, hint("main")));

    // Past the delay: a number on every available lane of the active group only.
    cx.executor().advance_clock(HINT_DELAY);
    cx.run_until_parked();
    for lane in ["main", "alpha", "bravo", "charlie"] {
        assert!(r.exists(cx, hint(lane)), "{lane}");
    }
    r.click(cx, ids::group_head("proj"));
    assert!(!r.exists(cx, ids::lane_hint("proj", "main")));
    let badge = r.win(cx, |w, _| w.find(hint("alpha")).bounds());
    let block = r.win(cx, |w, _| w.find(ids::lane("my-game", "alpha")).bounds());
    // The number sits on the 14px status block (inside its border, if it has one).
    let (bx, lx) = (f32::from(badge.origin.x), f32::from(block.origin.x));
    assert!(
        bx >= lx && bx + f32::from(badge.size.width) <= lx + 14.,
        "badge {badge:?}, lane {block:?}"
    );

    // Ctrl+2 selects the second lane; the numbers stay while Ctrl is held.
    r.press(cx, chord!("2"));
    assert_eq!(r.selected(cx).as_deref(), Some("alpha"));
    r.set_modifiers(cx, Modifiers::control());
    assert!(r.exists(cx, hint("main")));
    r.press(cx, chord!("4"));
    assert_eq!(r.selected(cx).as_deref(), Some("charlie"));
    // No ninth lane: nothing happens.
    r.press(cx, chord!("9"));
    assert_eq!(r.selected(cx).as_deref(), Some("charlie"));

    // Releasing hides them.
    r.set_modifiers(cx, Modifiers::none());
    assert!(!r.exists(cx, hint("main")));

    // A quick chord never shows them.
    r.set_modifiers(cx, Modifiers::control());
    r.press(cx, chord!("1"));
    cx.executor().advance_clock(HINT_DELAY * 2);
    cx.run_until_parked();
    assert!(!r.exists(cx, hint("main")));
    assert_eq!(r.selected(cx).as_deref(), Some("main"));
}

// ── Startup ──────────────────────────────────────────────────────────────────

#[test]
fn the_seed_lands_in_the_store_before_the_view() {
    let opts = RailOptions {
        expanded: Some(vec!["proj".into()]),
        hints: true,
        ..RailOptions::in_memory(false)
    };
    let store = opts.store(Arc::new(FixedClock::new(0)));
    assert!(store.ui.hints);
    assert_eq!(store.ui.stored, Some(vec!["proj".to_string()]));
    // Without a seed, the state file's groups are used.
    let dir = TempDir::new("seed");
    let state = StateFile::at(dir.file());
    state.save(&Some(vec!["shared-tools".into()])).unwrap();
    let store = RailOptions {
        state,
        ..RailOptions::in_memory(false)
    }
    .store(Arc::new(FixedClock::new(0)));
    assert_eq!(store.ui.stored, Some(vec!["shared-tools".to_string()]));
    assert!(!store.ui.hints);
}

#[gpui::test]
fn when_loaded_runs_once_after_the_initial_load(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let keitora = mock.keitora();
    let opts = RailOptions::in_memory(false);
    let model = cx.new(|cx| AppModel::new(keitora, opts.store(clock), &opts, cx));
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let (seen, r) = (calls.clone(), model.clone());
    cx.update(|cx| {
        AppModel::when_loaded(&model, cx, move |cx| {
            assert!(r.read(cx).is_loaded());
            seen.set(seen.get() + 1);
        })
    });
    assert_eq!(calls.get(), 0);
    cx.run_until_parked();
    assert_eq!(calls.get(), 1);
    // Later notifications don't call it again; a late registration runs at once.
    model.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(calls.get(), 1);
    let seen = calls.clone();
    cx.update(|cx| AppModel::when_loaded(&model, cx, move |_| seen.set(seen.get() + 1)));
    assert_eq!(calls.get(), 2);
}

#[gpui::test]
fn the_model_reports_a_fold_only_when_something_changed(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let opts = RailOptions::in_memory(false);
    let model = cx.new(|cx| AppModel::new(mock.keitora(), opts.store(clock), &opts, cx));
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = seen.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&model, move |_, ev: &ModelEvent, _| {
            if let ModelEvent::Changed { slices, .. } = ev {
                log.borrow_mut().push(*slices);
            }
        })
    });
    cx.run_until_parked();
    assert!(
        seen.borrow().iter().any(|s| s.focus),
        "the load reports the focus slice"
    );
    seen.borrow_mut().clear();
    // A fold that changes nothing is not passed on.
    model.update(cx, |m, cx| m.fold(|_| Changes::default(), cx));
    cx.run_until_parked();
    assert!(seen.borrow().is_empty(), "{:?}", seen.borrow());
}

/// What the user is viewing is held once, in the model: the view and the window's focus
/// each have one setter, and setting what is already there changes nothing.
#[gpui::test]
fn the_model_holds_the_view_and_the_window_focus(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let opts = RailOptions::in_memory(false);
    let model = cx.new(|cx| AppModel::new(mock.keitora(), opts.store(clock), &opts, cx));
    cx.run_until_parked();
    let read = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let m = model.read(cx);
            (m.view(), m.app_focused())
        })
    };
    assert_eq!(
        read(cx),
        (View::Board, false),
        "a root rail shows no terminal"
    );
    model.update(cx, |m, cx| m.set_view(View::Focus, cx));
    assert_eq!(read(cx), (View::Focus, false));
    model.update(cx, |m, cx| m.set_window_active(true, cx));
    assert_eq!(read(cx), (View::Focus, true));
    model.update(cx, |m, cx| m.set_view(View::Grid, cx));
    assert_eq!(
        read(cx),
        (View::Grid, true),
        "a view change keeps the focus"
    );
}

/// Removing a project through its intent (the settings drawer's path) forgets its open
/// group in the saved state, and says it succeeded; a refused removal (the active
/// project) says it failed and keeps the saved groups as they were.
#[gpui::test]
fn removing_a_project_through_its_intent_forgets_its_saved_open_group(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let dir = TempDir::new("remove-saved-group");
    let opts = RailOptions {
        state: StateFile::at(dir.file()),
        ..RailOptions::in_memory(false)
    };
    let state = opts.state.clone();
    let model = cx.new(|cx| AppModel::new(mock.keitora(), opts.store(clock), &opts, cx));
    cx.run_until_parked();
    model.update(cx, |m, cx| m.toggle_group("proj", cx));
    let saved = state.load().expect("saved");
    assert!(saved.contains(&"proj".to_string()), "{saved:?}");
    let remove = |key: &str, cx: &mut TestAppContext| {
        let intent = RailIntent::RemoveProject { key: key.into() };
        let done = model.update(cx, |m, cx| m.run_intent(intent, cx));
        cx.run_until_parked();
        block_on(done).expect("answered")
    };
    assert!(remove("proj", cx), "the removal went through");
    let saved = state.load().expect("saved");
    assert!(!saved.contains(&"proj".to_string()), "{saved:?}");
    assert!(!remove("my-game", cx), "the active project is refused");
    assert_eq!(
        state.load().expect("saved"),
        saved,
        "a refusal saves nothing"
    );
}

#[gpui::test]
fn when_settled_runs_once_after_the_first_activity_apply(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let keitora = mock.keitora();
    let opts = RailOptions::in_memory(false);
    let model = cx.new(|cx| AppModel::new(keitora, opts.store(clock), &opts, cx));
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let (seen, r) = (calls.clone(), model.clone());
    cx.update(|cx| {
        AppModel::when_settled(&model, cx, move |cx| {
            let v = r.read(cx);
            assert!(v.is_loaded() && v.activity_settled());
            seen.set(seen.get() + 1);
        })
    });
    assert_eq!(calls.get(), 0);
    cx.run_until_parked();
    assert_eq!(calls.get(), 1);
    // Later notifications don't call it again; a late registration runs at once.
    model.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(calls.get(), 1);
    let seen = calls.clone();
    cx.update(|cx| AppModel::when_settled(&model, cx, move |_| seen.set(seen.get() + 1)));
    assert_eq!(calls.get(), 2);
}

// ── Dock ─────────────────────────────────────────────────────────────────────

#[gpui::test]
fn the_dock_restart_flow_and_stubs(cx: &mut TestAppContext) {
    let r = open(cx, "offline");
    r.mock.clear_log();

    // The offline card retries the status read.
    let reads = r.mock.daemon_status_reads();
    r.click(cx, ids::DAEMON_OFFLINE);
    assert_eq!(r.mock.daemon_status_reads(), reads + 1);

    // Restart asks first; the button doesn't read "Restarting…" while it asks.
    let dock = r.m(cx, |v| v.store().dock().clone());
    assert!(matches!(
        dock.daemon,
        DaemonView::Offline {
            restart: Some(true),
            ..
        }
    ));
    let sessions = dock.session_count;
    r.click(cx, ids::DAEMON_RESTART);
    assert_eq!(r.actions(), []);
    assert!(!r.m(cx, |v| v.store().ui.restart_requesting));
    let copy = crate::dialog::copy::RestartCopy::daemon(sessions);
    let texts = r.painted_texts(cx);
    for t in [&copy.title, &copy.description, "Restart", "Cancel"] {
        assert!(texts.iter().any(|x| x == t), "{t} in {texts:?}");
    }
    // Confirmed: the restart runs and the button waits it out.
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(r.actions(), [Action::DaemonRestart]);
    let dock = r.m(cx, |v| v.store().dock().clone());
    assert!(
        matches!(
            dock.daemon,
            DaemonView::Offline {
                restart: Some(false),
                ..
            }
        ),
        "{:?}",
        dock.daemon
    );
    // "Restarting…" ignores clicks: nothing asks.
    r.click(cx, ids::DAEMON_RESTART);
    assert!(!r.exists(cx, ids::CONFIRM_OK));
    assert_eq!(r.actions().len(), 1);

    // The mock walks Restarting → Resuming → Healthy: the card comes back.
    r.mock.tick();
    cx.run_until_parked();
    r.mock.tick();
    cx.run_until_parked();
    let dock = r.m(cx, |v| v.store().dock().clone());
    assert!(
        matches!(
            dock.daemon,
            DaemonView::Card { .. } | DaemonView::Pending { .. }
        ),
        "{:?}",
        dock.daemon
    );
    assert!(dock.can_restart);

    // Settings, perf and shortcuts are events for the shell; nothing reaches the backend.
    r.mock.clear_log();
    r.click(cx, ids::FOOTER_SETTINGS);
    r.click(cx, ids::FOOTER_PERF);
    r.click(cx, ids::FOOTER_SHORTCUTS);
    assert_eq!(r.actions(), []);
    // + opens the add-project dialog.
    r.click(cx, ids::ADD_PROJECT);
    assert!(r.exists(cx, ids::ADD_PROJECT_CHOOSE));
}

impl Rig {
    /// Every event the rail emits from now on.
    fn record_events(
        &self,
        cx: &mut TestAppContext,
    ) -> (Rc<RefCell<Vec<RailEvent>>>, Subscription) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        let sub = cx.update(|cx| {
            cx.subscribe(&self.rail, move |_, ev: &RailEvent, _| {
                sink.borrow_mut().push(ev.clone())
            })
        });
        (events, sub)
    }

    /// Record the slices of every `Changed` the App model emits.
    fn record_slices(&self, cx: &mut TestAppContext) -> (Rc<RefCell<Vec<Slices>>>, Subscription) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        let sub = cx.update(|cx| {
            cx.subscribe(&self.model, move |_, ev: &ModelEvent, _| {
                if let ModelEvent::Changed { slices, .. } = ev {
                    sink.borrow_mut().push(*slices);
                }
            })
        });
        (seen, sub)
    }
}

/// The footer's perf and shortcuts buttons ask the shell for its overlays (the shell owns
/// them); nothing reaches the backend.
#[gpui::test]
fn the_footer_perf_and_shortcuts_buttons_emit_their_events(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (events, _sub) = r.record_events(cx);
    r.mock.clear_log();
    r.click(cx, ids::FOOTER_PERF);
    r.click(cx, ids::FOOTER_SHORTCUTS);
    assert_eq!(
        *events.borrow(),
        [RailEvent::TogglePerf, RailEvent::OpenHelp]
    );
    assert_eq!(r.actions(), []);
}

/// The footer's settings button and a lane's health glyph ask the shell for the drawer at
/// their section (General, Health); nothing reaches the backend.
#[gpui::test]
fn opening_a_settings_section_opens_the_drawer_on_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let mut findings = r.m(cx, |v| v.store().snap.health.clone());
    findings.push(finding("my-game", "main"));
    r.model
        .update(cx, |v, cx| v.apply(vec![Update::Health(findings)], cx));
    cx.run_until_parked();
    let (events, _sub) = r.record_events(cx);
    r.mock.clear_log();
    r.click(cx, ids::FOOTER_SETTINGS);
    r.click(cx, ids::lane_health("my-game", "main"));
    assert_eq!(
        *events.borrow(),
        [
            RailEvent::OpenSettings(SettingsSection::General),
            RailEvent::OpenSettings(SettingsSection::Health),
        ]
    );
    assert_eq!(r.actions(), []);
}

/// A change of the health findings is told once, so the drawer's Health section follows.
#[gpui::test]
fn a_health_change_is_a_slice(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (slices, _sub) = r.record_slices(cx);
    let findings = vec![finding("my-game", "main")];
    r.model.update(cx, |v, cx| {
        v.apply(vec![Update::Health(findings.clone())], cx)
    });
    r.model
        .update(cx, |v, cx| v.apply(vec![Update::Health(findings)], cx));
    cx.run_until_parked();
    let health = slices.borrow().iter().filter(|s| s.health).count();
    assert_eq!(health, 1, "the unchanged second update says nothing");
}

/// While the overlay is open the perf button reads pressed: label and icon in
/// `accent-text`, no background change (`.rail-perf[aria-pressed=true]`).
#[gpui::test]
fn the_perf_button_shows_its_pressed_state(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let t = cx.read(|cx| *RailTheme::of(cx));
    assert!(!r.read(cx, |v| v.perf_open()));
    assert_eq!(footer_tone(false, &t), hsla(t.tx3));
    cx.update(|cx| r.rail.update(cx, |v, cx| v.set_perf_open(true, cx)));
    assert!(r.read(cx, |v| v.perf_open()));
    assert_eq!(footer_tone(true, &t), hsla(t.accent_text));
    cx.update(|cx| r.rail.update(cx, |v, cx| v.set_perf_open(false, cx)));
    assert!(!r.read(cx, |v| v.perf_open()));
}

#[gpui::test]
fn a_declined_restart_confirmation_restarts_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "offline");
    r.mock.clear_log();
    r.click(cx, ids::DAEMON_RESTART);
    r.click(cx, ids::CONFIRM_CANCEL);
    // The restart never ran.
    assert_eq!(r.actions(), []);
    // The button is back, enabled: the request is no longer in flight.
    let dock = r.m(cx, |v| v.store().dock().clone());
    assert!(dock.can_restart);
    assert!(!r.m(cx, |v| v.store().ui.restart_requesting));
    assert!(matches!(
        dock.daemon,
        DaemonView::Offline {
            restart: Some(true),
            ..
        }
    ));
    // A second click while it asks queues no second confirm.
    r.click(cx, ids::DAEMON_RESTART);
    r.model.update(cx, |v, cx| v.restart_daemon(false, cx));
    cx.run_until_parked();
    r.click(cx, ids::CONFIRM_CANCEL);
    assert!(!r.exists(cx, ids::CONFIRM_OK), "one confirm only");
    // Escape and Enter decline too (Enter presses Cancel, the first button).
    for key in ["escape", "enter"] {
        r.click(cx, ids::DAEMON_RESTART);
        r.press(cx, key);
        assert!(!r.exists(cx, ids::CONFIRM_OK), "{key}");
        assert_eq!(r.actions(), [], "{key}");
    }
    // A confirmed one goes through.
    r.click(cx, ids::DAEMON_RESTART);
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(r.actions().last(), Some(&Action::DaemonRestart));
}

#[gpui::test]
fn the_deps_line_restarts_to_finish(cx: &mut TestAppContext) {
    let r = open(cx, "offline");
    r.mock.clear_log();
    // The fixture's install finished; with nothing running, the line offers the restart.
    let mut deps = r.m(cx, |v| v.store().snap.deps.clone()).unwrap();
    deps.run = keitora_surfaces::DepsRunState::Idle;
    r.model
        .update(cx, |v, cx| v.apply(vec![Update::Deps(deps)], cx));
    cx.run_until_parked();
    assert!(r.m(cx, |v| v.store().dock().deps.is_some()));
    // No live sessions: no confirmation, straight to the restart.
    r.click(cx, ids::DEPS_ACTION);
    assert!(!r.exists(cx, ids::CONFIRM_OK));
    assert_eq!(r.actions(), [Action::DepsRestartToFinish]);
}

/// The deps line's Upgrade goes up to the shell's deps controller and records nothing.
#[gpui::test]
fn the_deps_line_hands_its_buttons_up(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let mut deps = r.m(cx, |v| v.store().snap.deps.clone()).unwrap();
    deps.floor = keitora_surfaces::types::FloorState::TooOld {
        found: "0.9.2".into(),
    };
    r.model
        .update(cx, |v, cx| v.apply(vec![Update::Deps(deps)], cx));
    cx.run_until_parked();
    let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = heard.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&r.rail, move |_, ev: &RailEvent, _| {
            if let RailEvent::DepsAction(kind) = ev {
                sink.borrow_mut().push(*kind);
            }
        })
    });
    r.mock.clear_log();
    r.click(cx, ids::DEPS_ACTION);
    assert_eq!(r.actions(), []);
    assert_eq!(
        *heard.borrow(),
        [crate::settings::deps_copy::CardActionKind::Upgrade]
    );
}

#[gpui::test]
fn restarting_to_finish_over_live_sessions_asks_first(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    let sessions = r.m(cx, |v| v.store().dock().session_count);
    assert!(sessions > 0, "the fixture has live sessions");
    let mut deps = r.m(cx, |v| v.store().snap.deps.clone()).unwrap();
    deps.floor = keitora_surfaces::types::FloorState::RestartToFinish {
        binary: "0.9.6".into(),
        server: "0.9.1".into(),
    };
    deps.run = keitora_surfaces::DepsRunState::Idle;
    r.model
        .update(cx, |v, cx| v.apply(vec![Update::Deps(deps)], cx));
    cx.run_until_parked();
    r.click(cx, ids::DEPS_ACTION);
    let copy = crate::dialog::copy::RestartCopy::to_finish(sessions);
    let texts = r.painted_texts(cx);
    assert!(texts.contains(&copy.title), "{texts:?}");
    assert!(texts.contains(&copy.description), "{texts:?}");
    assert_eq!(r.actions(), []);
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(r.actions(), [Action::DepsRestartToFinish]);
}

// ── Drag reorder ─────────────────────────────────────────────────────────────

/// How far the scripted drags move before tracking: past GPUI's 2px threshold.
const LIFT: f32 = 6.0;

/// A rail window `height` px tall over `mock`.
fn open_sized(cx: &mut TestAppContext, mock: Demo, height: f32) -> Rig {
    let clock = Arc::new(FixedClock::new(mock.now_ms()));
    let opts = RailOptions::in_memory(false);
    let (handle, model, rail) = rail_window(cx, mock.keitora(), opts, clock, height);
    cx.run_until_parked();
    Rig {
        handle,
        model,
        rail,
        mock,
    }
}

impl Rig {
    fn mouse(&self, cx: &mut TestAppContext, event: PlatformInput) {
        self.win(cx, |w, cx| {
            w.dispatch_event(event, cx);
        });
        self.win(cx, |_, _| ());
    }

    fn mouse_down(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
        self.mouse(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
        );
        self.mouse(
            cx,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
        );
    }

    fn mouse_drag_to(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
        self.mouse(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            }),
        );
    }

    /// Release without letting the backend run (a save is still pending).
    fn mouse_up(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
        self.mouse(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
        );
    }

    fn head_centre(&self, cx: &mut TestAppContext, key: &str) -> Point<Pixels> {
        self.win(cx, |w, _| w.find(ids::group_head(key)).bounds().center())
    }

    /// Press on `key`'s header and move past the drag threshold: the drag is live.
    fn lift(&self, cx: &mut TestAppContext, key: &str) -> Point<Pixels> {
        let at = self.head_centre(cx, key);
        self.mouse_down(cx, at);
        let lifted = point(at.x, at.y + px(LIFT));
        self.mouse_drag_to(cx, lifted);
        lifted
    }

    /// The pointer position that puts the lifted copy (grabbed by `lift`) on `slot`.
    fn slot_point(&self, cx: &mut TestAppContext, slot: usize) -> Point<Pixels> {
        let heads = self.m(cx, |v| v.store().layout().heads.clone());
        let y = crate::rail::drop::slot_target_y(&heads, slot as i64).unwrap();
        point(px(150.), px(y + LIFT))
    }

    /// Drag `key` and drop it so it lands in `slot`; the backend has not run yet.
    fn drop_into(&self, cx: &mut TestAppContext, key: &str, slot: usize) {
        self.lift(cx, key);
        let to = self.slot_point(cx, slot);
        self.mouse_drag_to(cx, to);
        assert_eq!(self.m(cx, |v| v.store().drag().map(|d| d.slot)), Some(slot));
        self.mouse_up(cx, to);
    }

    fn keys(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.m(cx, |v| v.store().keys().map(str::to_string).collect())
    }

    fn order_override(&self, cx: &mut TestAppContext) -> Option<Vec<String>> {
        self.m(cx, |v| v.store().order_override().map(<[String]>::to_vec))
    }

    fn reorders(&self) -> Vec<Vec<String>> {
        self.actions()
            .into_iter()
            .filter_map(|a| match a {
                Action::ReorderProjects { order } => Some(order),
                _ => None,
            })
            .collect()
    }

    fn has_active_drag(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| cx.has_active_drag())
    }

    fn dragging(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.props(cx)
            .into_iter()
            .filter(|p| p.dragging)
            .map(|p| p.group.key.clone())
            .collect()
    }
}

fn v(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|s| s.to_string()).collect()
}

const NORMAL: [&str; 4] = ["my-game", "shared-tools", "proj", "other-proj"];

#[gpui::test]
fn a_header_drag_shows_the_copy_the_dimmed_group_and_the_line(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.lift(cx, "other-proj");
    assert!(r.has_active_drag(cx));
    assert!(r.exists(cx, ids::DRAG_PREVIEW), "the lifted copy is drawn");
    assert_eq!(r.dragging(cx), ["other-proj"]);
    // Not moved past another header yet: no line.
    assert!(!r.exists(cx, ids::DROP_LINE));

    let to = r.slot_point(cx, 1);
    r.mouse_drag_to(cx, to);
    let (slot, line) = r.rv(cx, |v, cx| {
        let d = v.model().read(cx).store().drag().unwrap();
        (d.slot, d.line)
    });
    assert_eq!(slot, 1);
    // The line sits in the middle of the gap between the first two cards...
    let cards = r.m(cx, |v| v.store().layout().cards.clone());
    let list_top = cards[0].top;
    let want = (cards[0].bottom + cards[1].top) / 2.0 - list_top;
    assert_eq!(line, Some(want));
    // ...and is drawn there.
    let drawn = r.win(cx, |w, _| w.find(ids::DROP_LINE).bounds());
    let centre = f32::from(drawn.center().y);
    assert!(
        (centre - (list_top + want)).abs() < 0.51,
        "{centre} vs {}",
        list_top + want
    );
    // The copy draws it again on top (GPUI paints the drag last), in the same place.
    let over = r.win(cx, |w, _| w.find(ids::DROP_LINE_OVER).bounds());
    assert_eq!(over, drawn);
    // The copy has the header's height and keeps the grab point: its centre is the
    // slot's target.
    let copy = r.win(cx, |w, _| w.find(ids::DRAG_PREVIEW).bounds());
    let head_h = r.m(cx, |v| v.store().head_height("other-proj").unwrap());
    assert!((f32::from(copy.size.height) - head_h).abs() < 0.51);
    let target = f32::from(to.y) - LIFT;
    assert!((f32::from(copy.center().y) - target).abs() < 0.51);
}

#[gpui::test]
fn dropping_a_dragged_header_reorders_and_saves(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.drop_into(cx, "proj", 0);
    let want = v(&["proj", "my-game", "shared-tools", "other-proj"]);
    // Shown at once, before the backend has answered.
    assert_eq!(r.keys(cx), want);
    assert_eq!(r.order_override(cx), Some(want.clone()));
    assert!(!r.has_active_drag(cx));
    assert!(!r.exists(cx, ids::DROP_LINE));
    assert!(!r.exists(cx, ids::DRAG_PREVIEW));
    assert!(r.dragging(cx).is_empty());

    cx.run_until_parked();
    assert_eq!(r.reorders(), std::slice::from_ref(&want));
    // The backend reported the order back: the override has settled into it.
    assert_eq!(r.keys(cx), want);
    assert_eq!(r.order_override(cx), None);
    // Downwards too: past the last header.
    r.drop_into(cx, "my-game", 4);
    cx.run_until_parked();
    let want2 = v(&["proj", "shared-tools", "other-proj", "my-game"]);
    assert_eq!(r.reorders(), [want, want2.clone()]);
    assert_eq!(r.keys(cx), want2);
}

#[gpui::test]
fn a_small_move_is_still_a_click_that_toggles(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(!r.expanded(cx).contains(&"proj".to_string()));
    let at = r.head_centre(cx, "proj");
    r.mouse_down(cx, at);
    // GPUI's threshold is 2px (dnd-kit's was 4px): 1.5px stays a click.
    let nudged = point(at.x, at.y + px(1.5));
    r.mouse_drag_to(cx, nudged);
    assert!(!r.has_active_drag(cx));
    r.mouse_up(cx, nudged);
    cx.run_until_parked();
    assert!(r.expanded(cx).contains(&"proj".to_string()));
    assert!(r.reorders().is_empty());
}

#[gpui::test]
fn a_drop_where_the_group_already_is_saves_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    for slot in [1, 2] {
        r.lift(cx, "shared-tools");
        let to = r.slot_point(cx, slot);
        r.mouse_drag_to(cx, to);
        assert_eq!(r.m(cx, |v| v.store().drag().map(|d| d.slot)), Some(slot));
        assert!(!r.exists(cx, ids::DROP_LINE), "no line on a no-op slot");
        assert!(!r.exists(cx, ids::DROP_LINE_OVER));
        r.mouse_up(cx, to);
        cx.run_until_parked();
    }
    assert!(r.reorders().is_empty());
    assert_eq!(r.keys(cx), NORMAL);
    assert_eq!(r.order_override(cx), None);
}

#[gpui::test]
fn a_failed_save_rolls_the_order_back(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.mock.fail_next(ActionKind::ReorderProjects);
    r.drop_into(cx, "other-proj", 0);
    assert_eq!(
        r.keys(cx),
        v(&["other-proj", "my-game", "shared-tools", "proj"])
    );
    cx.run_until_parked();
    assert_eq!(r.reorders().len(), 1);
    assert_eq!(r.keys(cx), NORMAL);
    assert_eq!(r.order_override(cx), None);
}

#[gpui::test]
fn rapid_drops_save_in_order_and_the_latest_wins(cx: &mut TestAppContext) {
    init(cx);
    let timer = Arc::new(GpuiTimer(cx.executor()));
    let mock = Demo::named("normal", timer).unwrap();
    mock.delay(ActionKind::ReorderProjects, Duration::from_millis(400));
    let r = open_on(cx, mock, RailOptions::in_memory(false));
    r.mock.clear_log();

    let a = v(&["other-proj", "my-game", "shared-tools", "proj"]);
    let b = v(&["proj", "other-proj", "my-game", "shared-tools"]);
    let c = v(&["shared-tools", "proj", "other-proj", "my-game"]);
    r.drop_into(cx, "other-proj", 0);
    cx.run_until_parked();
    assert_eq!(r.keys(cx), a);
    r.drop_into(cx, "proj", 0);
    cx.run_until_parked();
    assert_eq!(r.keys(cx), b);
    r.drop_into(cx, "shared-tools", 0);
    cx.run_until_parked();
    assert_eq!(r.keys(cx), c);
    // Only the first save has started; the second was replaced by the third.
    assert_eq!(r.reorders(), std::slice::from_ref(&a));

    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    // The first save landed and was reported; the newer drop still shows, and its save
    // started straight after.
    assert_eq!(r.reorders(), [a.clone(), c.clone()]);
    assert_eq!(r.keys(cx), c);
    assert_eq!(r.order_override(cx), Some(c.clone()));

    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert_eq!(r.reorders(), [a, c.clone()]);
    assert_eq!(r.keys(cx), c);
    assert_eq!(r.order_override(cx), None);
}

#[gpui::test]
fn escape_cancels_a_drag(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.lift(cx, "other-proj");
    let to = r.slot_point(cx, 0);
    r.mouse_drag_to(cx, to);
    assert!(r.exists(cx, ids::DROP_LINE));
    r.press(cx, "escape");
    assert!(!r.has_active_drag(cx));
    assert!(r.m(cx, |v| v.store().drag().is_none()));
    assert!(!r.exists(cx, ids::DROP_LINE));
    assert!(!r.exists(cx, ids::DRAG_PREVIEW));
    assert!(r.dragging(cx).is_empty());
    // The release that follows neither drops nor clicks.
    r.mouse_up(cx, to);
    cx.run_until_parked();
    assert!(r.reorders().is_empty());
    assert_eq!(r.keys(cx), NORMAL);
    assert!(!r.expanded(cx).contains(&"other-proj".to_string()));
}

#[gpui::test]
fn a_drag_that_ends_without_a_drop_clears_the_line(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.lift(cx, "other-proj");
    let to = r.slot_point(cx, 0);
    r.mouse_drag_to(cx, to);
    assert!(r.exists(cx, ids::DROP_LINE));
    // The platform ends the drag (released outside the window, say): no drop handler
    // runs, so the next frame notices and puts the group back.
    r.win(cx, |w, cx| {
        cx.stop_active_drag(w);
    });
    cx.run_until_parked();
    assert!(r.m(cx, |v| v.store().drag().is_none()));
    assert!(!r.exists(cx, ids::DROP_LINE));
    assert!(r.dragging(cx).is_empty());
    assert!(r.reorders().is_empty());
}

#[gpui::test]
fn holding_a_drag_near_the_bottom_edge_scrolls_the_list(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("large", Arc::new(ManualTimer::new())).unwrap();
    let r = open_sized(cx, mock, 500.);
    let first = r.keys(cx)[0].clone();
    r.lift(cx, &first);
    let view = r.read(cx, |v| v.scroll_handle().bounds());
    assert!(f32::from(r.read(cx, |v| v.scroll_handle().max_offset().y)) > 0.0);
    let bottom = point(px(150.), view.bottom() - px(4.));
    r.mouse_drag_to(cx, bottom);
    let slot_before = r.m(cx, |v| v.store().drag().unwrap().slot);
    // The open first group is tall: scroll well past it.
    for _ in 0..80 {
        cx.executor().advance_clock(crate::drag::AUTOSCROLL_TICK);
        cx.run_until_parked();
    }
    r.win(cx, |_, _| ());
    let scrolled = f32::from(r.read(cx, |v| v.scroll_handle().offset().y));
    assert!(scrolled < -100.0, "scrolled {scrolled}");
    // The list moved under the still pointer: the copy now lands further down.
    let slot_after = r.m(cx, |v| v.store().drag().unwrap().slot);
    assert!(slot_after > slot_before, "{slot_before} -> {slot_after}");
    // Back in the middle it stops.
    r.mouse_drag_to(cx, point(px(150.), view.center().y));
    for _ in 0..3 {
        cx.executor().advance_clock(crate::drag::AUTOSCROLL_TICK);
        cx.run_until_parked();
    }
    let held = f32::from(r.read(cx, |v| v.scroll_handle().offset().y));
    for _ in 0..5 {
        cx.executor().advance_clock(crate::drag::AUTOSCROLL_TICK);
        cx.run_until_parked();
    }
    assert_eq!(
        f32::from(r.read(cx, |v| v.scroll_handle().offset().y)),
        held
    );
    r.press(cx, "escape");
    assert!(r.m(cx, |v| v.store().drag().is_none()));
}

#[gpui::test]
fn scroll_and_drag_survive_an_activity_apply_that_changes_lane_heights(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("large", Arc::new(ManualTimer::new())).unwrap();
    mock.hold_activity_reads();
    let r = open_sized(cx, mock, 500.);
    assert!(!r.m(cx, |v| v.activity_settled()));
    let height =
        |cx: &mut TestAppContext| r.m(cx, |v| v.store().layout().cards.last().map(|c| c.bottom));
    let tall_before = height(cx);
    let first = r.keys(cx)[0].clone();
    r.lift(cx, &first);
    assert_eq!(r.dragging(cx), std::slice::from_ref(&first));
    r.read(cx, |v| {
        v.scroll_handle().set_offset(point(px(0.), px(-60.)))
    });
    r.win(cx, |_, _| ());
    let offset = r.read(cx, |v| v.scroll_handle().offset());
    let slot = r.m(cx, |v| v.store().drag().map(|d| d.slot));

    r.mock.release_activity_reads();
    cx.run_until_parked();
    r.win(cx, |_, _| ());
    assert!(r.m(cx, |v| v.activity_settled()));
    assert_ne!(
        height(cx),
        tall_before,
        "activity rows change the lane heights"
    );
    assert_eq!(r.read(cx, |v| v.scroll_handle().offset()), offset);
    assert_eq!(r.dragging(cx), [first]);
    assert_eq!(r.m(cx, |v| v.store().drag().map(|d| d.slot)), slot);
    r.press(cx, "escape");
    assert!(r.m(cx, |v| v.store().drag().is_none()));
}

// ── Sticky headers ───────────────────────────────────────────────────────────

impl Rig {
    fn pin(&self, cx: &mut TestAppContext, key: &str) -> Option<f32> {
        cx.read(|cx| self.rail.read(cx).group(key).unwrap().read(cx).pin())
    }

    /// Scroll the list `y` px down and draw.
    fn scroll_to(&self, cx: &mut TestAppContext, y: f32) {
        self.read(cx, |v| v.scroll_handle().set_offset(point(px(0.), px(-y))));
        self.win(cx, |_, _| ());
    }
}

#[gpui::test]
fn the_open_group_under_the_top_pins_its_header_there(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("large", Arc::new(ManualTimer::new())).unwrap();
    let r = open_sized(cx, mock, 500.);
    let keys = r.keys(cx);
    let first = keys[0].clone();
    assert!(r.expanded(cx).contains(&first), "the active group is open");
    assert_eq!(r.pin(cx, &first), None);
    // Scrolled into the first card: its header stays at the top of the view.
    r.scroll_to(cx, 150.);
    let pin = r.pin(cx, &first).expect("pinned");
    assert!(pin > 100.0, "{pin}");
    let view_top = r.read(cx, |v| v.scroll_handle().bounds().top());
    let head = r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.find(ids::group_head(&first)).bounds()
    });
    assert!(
        (f32::from(head.top()) - f32::from(view_top)).abs() < 1.5,
        "{head:?} at {view_top:?}"
    );
    assert!(keys[1..].iter().all(|k| r.pin(cx, k).is_none()));
    // A click on the pinned header still toggles its group, which unpins it.
    r.click(cx, ids::group_head(&first));
    assert!(!r.expanded(cx).contains(&first));
    assert_eq!(r.pin(cx, &first), None);
}

/// The model's height agrees with the laid-out list, give or take layout's rounding.
#[gpui::test]
fn the_model_content_height_matches_the_laid_out_list(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("large", Arc::new(ManualTimer::new())).unwrap();
    let r = open_sized(cx, mock, 500.);
    let (content, view, max) = r.rv(cx, |v, cx| {
        let h = v.scroll_handle();
        (
            v.model().read(cx).store().content_height().unwrap(),
            f32::from(h.bounds().size.height),
            f32::from(h.max_offset().y),
        )
    });
    assert!(max > 0.0);
    assert!(
        (content - view - max).abs() < 0.5,
        "{content} - {view} vs {max}"
    );
}

/// A wheel past the list's bottom stops there: an open group's pinned header holds where
/// it sits at the end instead of riding the overscroll for a frame.
#[gpui::test]
fn scrolling_past_the_bottom_holds_a_pinned_header_still(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("large", Arc::new(ManualTimer::new())).unwrap();
    let r = open_sized(cx, mock, 500.);
    // Open every group, so the last one's header is pinned at the end with room to spare.
    r.model.update(cx, |v, cx| v.expand_all(cx));
    r.win(cx, |_, _| ());
    let max = f32::from(r.read(cx, |v| v.scroll_handle().max_offset().y));
    assert!(max > 0.0);
    r.scroll_to(cx, max);
    let (key, at_end) = r
        .keys(cx)
        .into_iter()
        .rev()
        .find_map(|k| r.pin(cx, &k).map(|p| (k, p)))
        .expect("a header pinned at the end");
    let room = r.rv(cx, |v, cx| {
        let group = v
            .model()
            .read(cx)
            .store()
            .props()
            .iter()
            .find(|p| p.group.key == key);
        group.unwrap().height
    });
    assert!(
        at_end + 200.0 < room,
        "{at_end} + 200 must stay under {room}"
    );
    r.scroll_to(cx, max + 200.);
    assert_eq!(r.pin(cx, &key), Some(at_end));
    let held = -f32::from(r.read(cx, |v| v.scroll_handle().offset().y));
    assert!((held - max).abs() < 0.5, "{held} vs {max}");
}

#[gpui::test]
fn every_header_tile_carries_its_chevron(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    for key in r.keys(cx) {
        assert!(r.exists(cx, ids::group_chevron(&key)), "{key}");
    }
    // Closing a group keeps its chevron (it turns back to pointing right).
    let first = r.keys(cx)[0].clone();
    let open_before = r.expanded(cx).contains(&first);
    r.click(cx, ids::group_head(&first));
    assert_ne!(r.expanded(cx).contains(&first), open_before);
    assert!(r.exists(cx, ids::group_chevron(&first)));
}

// ── Revealing the selected lane ──────────────────────────────────────────────

#[gpui::test]
fn selecting_a_lane_below_the_fold_scrolls_it_into_view(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("large", Arc::new(ManualTimer::new())).unwrap();
    let r = open_sized(cx, mock, 500.);
    let first = r.keys(cx)[0].clone();
    let last = r
        .props_of(cx, &first)
        .group
        .lanes
        .last()
        .unwrap()
        .name
        .clone();
    let row = |cx: &mut TestAppContext| {
        r.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(ids::lane(&first, &last)).bounds()
        })
    };
    let view = r.read(cx, |v| v.scroll_handle().bounds());
    assert!(
        row(cx).top() > view.bottom(),
        "the last lane starts below the fold"
    );
    cx.update(|cx| r.model.update(cx, |v, cx| v.select_lane(&first, &last, cx)));
    for _ in 0..40 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(16));
        cx.run_until_parked();
    }
    let b = row(cx);
    assert!(
        b.top() >= view.top() && b.bottom() <= view.bottom() + px(1.),
        "{b:?} in {view:?}"
    );
    // An unrelated update leaves the scroll alone.
    let held = r.read(cx, |v| v.scroll_handle().offset().y);
    r.mock.tick();
    cx.run_until_parked();
    for _ in 0..10 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(16));
        cx.run_until_parked();
    }
    assert_eq!(r.read(cx, |v| v.scroll_handle().offset().y), held);
}

// ── Keyboard reorder ─────────────────────────────────────────────────────────

impl Rig {
    /// Give group `key`'s grip the keyboard (as Tab would).
    fn focus_grip(&self, cx: &mut TestAppContext, key: &str) {
        let handle = cx.read(|cx| {
            self.rail
                .read(cx)
                .group(key)
                .unwrap()
                .read(cx)
                .grip_focus()
                .clone()
        });
        self.act(cx, |w, cx| w.focus(&handle, cx));
    }
}

#[gpui::test]
fn space_down_down_space_moves_a_group_and_saves_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let keys = r.keys(cx);
    let first = keys[0].clone();
    r.focus_grip(cx, &first);
    r.press(cx, "space");
    let d = r
        .rv(cx, |v, cx| v.model().read(cx).store().drag().cloned())
        .expect("picked up");
    assert!(d.keyboard && d.slot == 0);
    // The held drag survives frames (no GPUI drag backs it).
    r.frame(cx);
    r.frame(cx);
    assert!(r.m(cx, |v| v.store().drag().is_some()));
    r.press(cx, "down");
    r.press(cx, "down");
    assert!(r.exists(cx, ids::DROP_LINE));
    r.press(cx, "space");
    assert!(r.m(cx, |v| v.store().drag().is_none()));
    let mut want = keys.clone();
    let moved = want.remove(0);
    want.insert(2, moved);
    assert_eq!(r.keys(cx), want);
    assert_eq!(r.reorders(), [want]);
}

#[gpui::test]
fn escape_puts_a_keyboard_drag_back_and_tab_drops_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let keys = r.keys(cx);
    let first = keys[0].clone();
    r.focus_grip(cx, &first);
    r.press(cx, "space");
    r.press(cx, "down");
    r.press(cx, "down");
    r.press(cx, "escape");
    assert!(r.m(cx, |v| v.store().drag().is_none()));
    assert_eq!(r.keys(cx), keys);
    assert!(r.reorders().is_empty());
    // Tab drops where the line is.
    r.focus_grip(cx, &first);
    r.press(cx, "enter");
    r.press(cx, "down");
    r.press(cx, "down");
    r.press(cx, "tab");
    assert!(r.m(cx, |v| v.store().drag().is_none()));
    assert_eq!(r.reorders().len(), 1);
    assert_ne!(r.keys(cx), keys);
}

#[gpui::test]
fn reorder_keys_pass_on_without_a_keyboard_drag(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let keys = r.keys(cx);
    r.focus_grip(cx, &keys[0]);
    // Arrows, Tab and Escape on a grip that holds nothing do nothing to the order.
    for key in ["down", "up", "escape"] {
        r.press(cx, key);
        assert!(r.m(cx, |v| v.store().drag().is_none()), "{key}");
    }
    assert_eq!(r.keys(cx), keys);
    assert!(r.reorders().is_empty());
}

#[gpui::test]
fn a_failed_keyboard_save_rolls_the_order_back(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let keys = r.keys(cx);
    r.mock.fail_next(ActionKind::ReorderProjects);
    r.focus_grip(cx, &keys[0]);
    r.press(cx, "space");
    r.press(cx, "down");
    r.press(cx, "down");
    r.press(cx, "space");
    cx.run_until_parked();
    assert_eq!(r.keys(cx), keys);
}

#[gpui::test]
fn a_keyboard_drag_scrolls_its_slot_into_view(cx: &mut TestAppContext) {
    init(cx);
    let mock = Demo::named("large", Arc::new(ManualTimer::new())).unwrap();
    let r = open_sized(cx, mock, 500.);
    let first = r.keys(cx)[0].clone();
    // Step the first group down past every other, below the fold.
    r.focus_grip(cx, &first);
    r.press(cx, "space");
    let n = r.keys(cx).len();
    for _ in 0..n {
        r.press(cx, "down");
    }
    let slot = r.m(cx, |v| v.store().drag().unwrap().slot);
    assert_eq!(slot, n, "the last slot");
    let scrolled = f32::from(r.read(cx, |v| v.scroll_handle().offset().y));
    assert!(scrolled < -100.0, "the list followed the slot: {scrolled}");
    r.press(cx, "escape");
}

#[gpui::test]
fn a_keyboard_drag_ends_when_its_grip_loses_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let keys = r.keys(cx);
    r.focus_grip(cx, &keys[0]);
    r.press(cx, "space");
    r.press(cx, "down");
    assert!(r.m(cx, |v| v.store().drag().is_some()));
    // The keyboard goes elsewhere in the window: the drag is put back.
    r.focus_grip(cx, &keys[1]);
    r.frame(cx);
    cx.run_until_parked();
    assert!(r.m(cx, |v| v.store().drag().is_none()));
    assert_eq!(r.keys(cx), keys);
    assert!(r.reorders().is_empty());
}

// ── The title marquee ───────────────────────────────────────────────────────

mod marquee_hover {
    use std::borrow::Cow;
    use std::time::Duration;

    use gpui::{
        DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout, NoopTextSystem,
        PlatformTextSystem, RenderGlyphParams, Size, TestDispatcher, TextRenderingMode,
    };

    use super::*;
    use crate::marquee::MarqueeOff;

    /// The no-op text system, but every glyph rasterizes, so painted text becomes sprites.
    struct BoxGlyphs(NoopTextSystem);

    impl PlatformTextSystem for BoxGlyphs {
        fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> gpui::Result<()> {
            self.0.add_fonts(fonts)
        }
        fn all_font_names(&self) -> Vec<String> {
            self.0.all_font_names()
        }
        fn font_id(&self, descriptor: &Font) -> gpui::Result<FontId> {
            self.0.font_id(descriptor)
        }
        fn font_metrics(&self, font_id: FontId) -> FontMetrics {
            self.0.font_metrics(font_id)
        }
        fn typographic_bounds(
            &self,
            font_id: FontId,
            glyph_id: GlyphId,
        ) -> gpui::Result<Bounds<f32>> {
            self.0.typographic_bounds(font_id, glyph_id)
        }
        fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> gpui::Result<Size<f32>> {
            self.0.advance(font_id, glyph_id)
        }
        fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
            self.0.glyph_for_char(font_id, ch)
        }
        fn glyph_raster_bounds(
            &self,
            _params: &RenderGlyphParams,
        ) -> gpui::Result<Bounds<DevicePixels>> {
            Ok(Bounds {
                origin: point(DevicePixels(0), DevicePixels(-8)),
                size: size(DevicePixels(5), DevicePixels(8)),
            })
        }
        fn rasterize_glyph(
            &self,
            _params: &RenderGlyphParams,
            raster_bounds: Bounds<DevicePixels>,
        ) -> gpui::Result<(Size<DevicePixels>, Vec<u8>)> {
            let n = (raster_bounds.size.width.0 * raster_bounds.size.height.0 * 4) as usize;
            Ok((raster_bounds.size, vec![0; n]))
        }
        fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
            self.0.layout_line(text, font_size, runs)
        }
        fn recommended_rendering_mode(
            &self,
            font_id: FontId,
            font_size: Pixels,
        ) -> TextRenderingMode {
            self.0.recommended_rendering_mode(font_id, font_size)
        }
    }

    fn context() -> TestAppContext {
        TestAppContext::build_with_text_system(
            TestDispatcher::new(11),
            None,
            Arc::new(BoxGlyphs(NoopTextSystem::new())),
        )
    }

    /// A rail on the normal scenario, its first available lane with a task, and that
    /// lane's group.
    fn rig_with_task_lane(cx: &mut TestAppContext) -> (Rig, String, String) {
        let rig = open(cx, "normal");
        let (group, lane, id) = rig
            .props(cx)
            .iter()
            .filter(|p| p.expanded)
            .find_map(|p| {
                p.group
                    .lanes
                    .iter()
                    .find(|l| {
                        l.status == keitora_surfaces::WorktreeStatus::Available && l.task.is_some()
                    })
                    .map(|l| {
                        (
                            p.group.key.clone(),
                            l.name.clone(),
                            l.task.as_ref().unwrap().id,
                        )
                    })
            })
            .expect("an open lane with a task");
        // A title far wider than any lane.
        rig.mock
            .edit_task_title(&group, id, crate::marquee::HELD_TITLE)
            .unwrap();
        cx.run_until_parked();
        (rig, group, lane)
    }

    impl Rig {
        fn hover_at(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
            self.mouse(
                cx,
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
            );
            cx.run_until_parked();
        }

        fn lane_center(&self, cx: &mut TestAppContext, group: &str, lane: &str) -> Point<Pixels> {
            let id = ids::lane(group, lane);
            self.win(cx, |w, _| w.find(id).bounds().center())
        }

        fn group_view(&self, cx: &mut TestAppContext, group: &str) -> Entity<GroupView> {
            self.read(cx, |r| r.group(group).unwrap().clone())
        }

        fn frame_interval(&self, cx: &mut TestAppContext) -> Option<Duration> {
            self.win(cx, |w, _| w.scene_animation_frame_interval())
        }
    }

    /// Off the rail, then onto the lane, then off again: the group tracks the hover of its
    /// own lane, and only that.
    #[test]
    fn a_lane_hover_is_tracked_and_cleared() {
        let mut cx = context();
        let (rig, group, lane) = rig_with_task_lane(&mut cx);
        let g = rig.group_view(&mut cx, &group);
        let at = rig.lane_center(&mut cx, &group, &lane);
        rig.hover_at(&mut cx, at);
        assert_eq!(
            cx.read(|cx| g.read(cx).hovered_lane()).as_deref(),
            Some(lane.as_str())
        );
        rig.hover_at(&mut cx, point(px(2000.), px(2000.)));
        assert_eq!(cx.read(|cx| g.read(cx).hovered_lane()), None);
    }

    /// Hovering a lane whose title overflows starts the marquee on the scene path: frames
    /// at the pulses' rate and no render of the group while it runs; leaving stops it.
    #[test]
    fn an_overflowing_title_runs_on_the_scene_while_hovered() {
        let mut cx = context();
        let (rig, group, lane) = rig_with_task_lane(&mut cx);
        assert_eq!(rig.frame_interval(&mut cx), None, "no hover, no motion");
        let at = rig.lane_center(&mut cx, &group, &lane);
        rig.hover_at(&mut cx, at);
        assert_eq!(
            rig.frame_interval(&mut cx),
            Some(Duration::from_secs_f64(
                1.0 / f64::from(crate::motion::PULSE_FPS)
            ))
        );
        let g = rig.group_view(&mut cx, &group);
        let renders = cx.read(|cx| g.read(cx).renders());
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| g.read(cx).renders()),
            renders,
            "no render per frame"
        );
        rig.hover_at(&mut cx, point(px(2000.), px(2000.)));
        assert_eq!(rig.frame_interval(&mut cx), None, "stopped with the hover");
    }

    /// Collapsing the hovered lane's group drops the marquee, and re-opening it doesn't
    /// bring it back without a new hover.
    #[test]
    fn a_collapsed_group_runs_no_marquee() {
        let mut cx = context();
        let (rig, group, lane) = rig_with_task_lane(&mut cx);
        let at = rig.lane_center(&mut cx, &group, &lane);
        rig.hover_at(&mut cx, at);
        assert!(rig.frame_interval(&mut cx).is_some());
        rig.model
            .update(&mut cx, |r, cx| r.toggle_group(&group, cx));
        cx.run_until_parked();
        assert_eq!(rig.frame_interval(&mut cx), None);
        // The pointer moves away while the group is closed (no leave reaches the lane), then
        // the group re-opens: nothing hovers it, so nothing scrolls.
        rig.hover_at(&mut cx, point(px(2000.), px(2000.)));
        rig.model
            .update(&mut cx, |r, cx| r.toggle_group(&group, cx));
        cx.run_until_parked();
        assert_eq!(rig.frame_interval(&mut cx), None);
    }

    /// A hovered lane that stops being available drops its hover and its marquee: its row
    /// loses the hover handler, so no leave would ever clear it.
    #[test]
    fn a_lane_that_turns_unavailable_stops_its_marquee() {
        let mut cx = context();
        let (rig, group, lane) = rig_with_task_lane(&mut cx);
        let at = rig.lane_center(&mut cx, &group, &lane);
        rig.hover_at(&mut cx, at);
        assert!(rig.frame_interval(&mut cx).is_some());
        let g = rig.group_view(&mut cx, &group);
        g.update(&mut cx, |g, cx| {
            let mut props = g.props().clone();
            let mut model = (*props.group).clone();
            for l in &mut model.lanes {
                if l.name == lane {
                    l.status = keitora_surfaces::WorktreeStatus::Missing;
                }
            }
            props.group = Arc::new(model);
            g.set_props(props, cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| g.read(cx).hovered_lane()), None);
        assert_eq!(rig.frame_interval(&mut cx), None);
    }

    /// Reduced motion and the switch both leave every title still.
    #[test]
    fn reduced_motion_or_the_switch_keeps_titles_still() {
        for off in ["reduced", "switch"] {
            let mut cx = context();
            let (rig, group, lane) = rig_with_task_lane(&mut cx);
            cx.update(|cx| match off {
                "reduced" => cx.set_reduce_motion(true),
                _ => cx.set_global(MarqueeOff),
            });
            let at = rig.lane_center(&mut cx, &group, &lane);
            rig.hover_at(&mut cx, at);
            assert_eq!(rig.frame_interval(&mut cx), None, "{off}");
        }
    }
}

// ── Accessibility ─────────────────────────────────────────────────────────────

/// Every rail menu row reaches assistive technology for what it is: a named menu item (custom
/// element rows through the patched `accessibility_label`), the heading a `Heading`, the
/// separators `Splitter`s (Radix's `separator`), and a disabled item flagged disabled with
/// its reason as its description.
#[gpui::test]
fn menu_items_are_named(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    use gpui_kit::Role;
    let r = open(cx, "normal");
    r.click(cx, ids::group_more("shared-tools"));
    let rows: Vec<(Role, String)> = r.win(cx, |w, _| {
        w.elements()
            .into_iter()
            .filter(|e| {
                matches!(
                    e.role(),
                    Some(Role::MenuItem | Role::Heading | Role::Splitter)
                )
            })
            .map(|e| (e.role().unwrap(), e.label().unwrap_or_default().to_string()))
            .collect()
    });
    let reveal = crate::rail::menus::reveal_label(std::env::consts::OS);
    let item = |s: &str| (Role::MenuItem, s.to_string());
    assert_eq!(
        rows,
        [
            (Role::Heading, "SHARED-TOOLS".to_string()),
            item("New worktree…"),
            item(reveal),
            (Role::Splitter, String::new()),
            item("Collapse others"),
            item("Expand all"),
            (Role::Splitter, String::new()),
            item("Remove project…"),
        ]
    );
}

/// A disabled menu item says so to assistive technology, with its reason (the tooltip's
/// text) as its description; an enabled one is neither disabled nor described.
#[gpui::test]
fn a_disabled_menu_item_is_flagged_with_its_reason(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    let r = open(cx, "normal");
    // The active project can't be removed.
    r.click(cx, ids::group_more("my-game"));
    let (remove, expand) = r.win(cx, |w, _| {
        let row = |label: &str| {
            let e = w.find_by_label(label);
            (e.disabled(), e.description().map(|d| d.to_string()))
        };
        (row("Remove project…"), row("Expand all"))
    });
    assert_eq!(
        remove,
        (
            Some(true),
            Some("Switch to another project first".to_string())
        )
    );
    assert_ne!(expand.0, Some(true));
    assert_eq!(expand.1, None);
}

/// What the rail's controls say to assistive technology, read from the observation the
/// tests share with AccessKit: each header control, the lane list, each lane and its
/// buttons, the top row's + and the dock's buttons.
#[gpui::test]
fn rail_controls_have_roles_names_and_states(cx: &mut TestAppContext) {
    use crate::a11y::labels;
    use crate::rail::group_view::group_aria_label;
    use gpui_kit::Role;
    let r = open(cx, "normal");
    let all = r.props(cx);
    let p = all
        .iter()
        .find(|p| p.expanded && !p.group.lanes.is_empty())
        .unwrap()
        .clone();
    let k = p.group.key.as_str();
    let mut get = |id: SharedString| r.win(cx, |w, _| w.find(id));

    let toggle = get(ids::group_toggle(k));
    assert_eq!(toggle.role(), Some(Role::Button));
    assert_eq!(
        toggle.label(),
        Some(group_aria_label(k, &p.group.summary_stats).as_str())
    );
    assert_eq!(toggle.expanded(), Some(true));
    assert_eq!(toggle.selected(), Some(p.group.is_active));
    for (id, name) in [
        (ids::group_grip(k), labels::reorder(k)),
        (ids::group_add(k), labels::new_worktree(k)),
        (ids::group_more(k), labels::group_actions(k)),
    ] {
        let e = get(id.clone());
        assert_eq!(
            (e.role(), e.label()),
            (Some(Role::Button), Some(name.as_str())),
            "{id}"
        );
    }
    assert_eq!(
        get(ids::group_more(k)).expanded(),
        Some(false),
        "menu closed"
    );
    let body = get(ids::group_body(k));
    assert_eq!(body.role(), Some(Role::List));
    assert_eq!(body.label(), Some(labels::group_body(k).as_str()));

    for lane in &p.group.lanes {
        let n = lane.name.as_str();
        let row = get(ids::lane(k, n));
        assert_eq!((row.role(), row.label()), (Some(Role::ListItem), Some(n)));
        assert_eq!(
            row.selected(),
            Some(p.selected.as_deref() == Some(n)),
            "{n}"
        );
        if lane.status == keitora_surfaces::WorktreeStatus::Available {
            for (id, name) in [
                (ids::lane_folder(k, n), labels::lane_folder(n)),
                (ids::lane_shell(k, n), labels::lane_shell(n)),
                (ids::lane_diff(k, n), labels::lane_diff(n)),
            ] {
                let e = get(id.clone());
                assert_eq!(
                    (e.role(), e.label()),
                    (Some(Role::Button), Some(name.as_str())),
                    "{id}"
                );
            }
        }
    }

    let add = get(ids::ADD_PROJECT.into());
    assert_eq!(
        (add.role(), add.label()),
        (Some(Role::Button), Some("Add project"))
    );
    for (id, name) in [
        (ids::FOOTER_SETTINGS, "settings"),
        (ids::FOOTER_PERF, "perf"),
        (ids::FOOTER_SHORTCUTS, "shortcuts"),
    ] {
        let e = get(id.into());
        assert_eq!(
            (e.role(), e.label()),
            (Some(Role::Button), Some(name)),
            "{id}"
        );
    }
    assert_eq!(
        get(ids::FOOTER_PERF.into()).checked(),
        Some(false),
        "perf not pressed"
    );
}

/// A lane's health glyph is a button named by its issue count (`glyphLabel`).
#[gpui::test]
fn a_health_glyph_is_named_by_its_count(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let found = r.props(cx).into_iter().find_map(|p| {
        let (i, g) = p
            .lane_glyphs
            .iter()
            .enumerate()
            .find_map(|(i, g)| g.clone().map(|g| (i, g)))?;
        Some((p.group.key.clone(), p.group.lanes[i].name.clone(), g))
    });
    let Some((k, n, g)) = found else {
        return; // the scenario has no health findings
    };
    let e = r.win(cx, |w, _| w.find(ids::lane_health(&k, &n)));
    assert_eq!(e.role(), Some(gpui_kit::Role::Button));
    assert_eq!(
        e.label(),
        Some(crate::settings::health_rows::glyph_label(g.count).as_str())
    );
}

impl Rig {
    /// Every rail keyboard stop's handle, named by what it is, in reading order: the top
    /// row's +, each group's toggle, grip, + and ⋯, then (open groups) each available
    /// lane's health glyph (when shown), folder, shell and diff, then the dock's buttons.
    fn stops(&self, cx: &mut TestAppContext) -> Vec<(String, gpui_kit::FocusHandle)> {
        cx.read(|cx| {
            let rail = self.rail.read(cx);
            let (add, dock) = rail.chrome_focus(cx);
            let mut out = vec![("add-project".to_string(), add)];
            for p in rail.model().read(cx).store().props() {
                let k = &p.group.key;
                let g = rail.group(k).unwrap().read(cx);
                for (name, h) in ["toggle", "grip", "add", "more"]
                    .iter()
                    .zip(g.header_focus())
                {
                    out.push((format!("{k}:{name}"), h.clone()));
                }
                if !p.expanded {
                    continue;
                }
                for (i, lane) in p.group.lanes.iter().enumerate() {
                    if lane.status != keitora_surfaces::WorktreeStatus::Available {
                        continue;
                    }
                    let [health, folder, shell, diff] = g.lane_focus(&lane.name).unwrap();
                    let n = &lane.name;
                    if p.lane_glyphs.get(i).is_some_and(Option::is_some) {
                        out.push((format!("{k}/{n}:health"), health.clone()));
                    }
                    out.push((format!("{k}/{n}:folder"), folder.clone()));
                    out.push((format!("{k}/{n}:shell"), shell.clone()));
                    out.push((format!("{k}/{n}:diff"), diff.clone()));
                }
            }
            let [settings, perf, shortcuts, _, _] = dock;
            out.push(("settings".into(), settings));
            out.push(("perf".into(), perf));
            out.push(("shortcuts".into(), shortcuts));
            out
        })
    }

    /// The name of the stop that has the keyboard, if one does.
    fn focused_stop(&self, cx: &mut TestAppContext) -> Option<String> {
        let stops = self.stops(cx);
        self.win(cx, |w, _| {
            stops
                .into_iter()
                .find(|(_, h)| h.is_focused(w))
                .map(|(n, _)| n)
        })
    }
}

/// From the rail, Tab walks every control in reading order (the daemon card is online,
/// so the dock offers its three buttons) and comes back round: the rail never traps it.
#[gpui::test]
fn tab_walks_the_rail_in_reading_order(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let want: Vec<String> = r.stops(cx).into_iter().map(|(n, _)| n).collect();
    assert!(want.len() > 10, "{want:?}");
    let mut got = Vec::new();
    for _ in 0..want.len() {
        r.press(cx, "tab");
        got.push(r.focused_stop(cx).unwrap_or_else(|| "?".into()));
    }
    assert_eq!(got, want);
    r.press(cx, "tab");
    assert_eq!(
        r.focused_stop(cx).as_deref(),
        Some("add-project"),
        "it wraps"
    );
    r.press(cx, "shift-tab");
    assert_eq!(
        r.focused_stop(cx).as_deref(),
        want.last().map(String::as_str)
    );
}

/// The lane buttons are keyboard stops only while the keyboard is in the rail: with it
/// elsewhere their elements track no focus handle, so a frame pays nothing for them.
#[gpui::test]
fn lane_buttons_are_stops_only_with_the_keyboard_in_the_rail(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let p = r
        .props(cx)
        .into_iter()
        .find(|p| p.expanded && !p.group.lanes.is_empty())
        .unwrap();
    let (k, n) = (p.group.key.clone(), p.group.lanes[0].name.clone());
    let folder =
        |cx: &mut TestAppContext| r.win(cx, |w, _| w.find(ids::lane_folder(&k, &n)).focused());
    assert_eq!(folder(cx), Some(false), "the rail has the keyboard: a stop");
    r.act(cx, |w, cx| w.blur(cx));
    assert_eq!(
        folder(cx),
        None,
        "the keyboard is elsewhere: no handle tracked"
    );
    // The always-on stops stay.
    let toggle = r.win(cx, |w, _| w.find(ids::group_toggle(&k)).focused());
    assert_eq!(toggle, Some(false));
}

/// A press on a lane button never takes the keyboard (it stays where it was), and Enter on
/// a focused button clicks it.
#[gpui::test]
fn a_press_never_moves_the_keyboard_and_enter_clicks(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let p = r
        .props(cx)
        .into_iter()
        .find(|p| p.expanded && !p.group.lanes.is_empty())
        .unwrap();
    let (k, n) = (p.group.key.clone(), p.group.lanes[0].name.clone());
    let root = r.read(cx, |v| v.root_focus().clone());
    r.click(cx, ids::lane_folder(&k, &n));
    assert!(
        r.win(cx, |w, _| root.is_focused(w)),
        "the rail root kept the keyboard"
    );
    let opened = r.actions().len();
    let folder = cx.read(|cx| {
        r.rail
            .read(cx)
            .group(&k)
            .unwrap()
            .read(cx)
            .lane_focus(&n)
            .unwrap()[1]
            .clone()
    });
    r.act(cx, |w, cx| w.focus(&folder, cx));
    r.press(cx, "enter");
    assert!(
        r.actions().len() > opened,
        "Enter on the focused folder button opened it"
    );
}

/// A focused lane button whose group collapses hands the keyboard to the group's toggle,
/// not to nothing.
#[gpui::test]
fn a_vanished_lane_button_hands_the_keyboard_to_its_toggle(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let p = r
        .props(cx)
        .into_iter()
        .find(|p| p.expanded && !p.group.lanes.is_empty())
        .unwrap();
    let (k, n) = (p.group.key.clone(), p.group.lanes[0].name.clone());
    let (folder, toggle) = cx.read(|cx| {
        let g = r.rail.read(cx).group(&k).unwrap().read(cx);
        (
            g.lane_focus(&n).unwrap()[1].clone(),
            g.toggle_focus().clone(),
        )
    });
    r.act(cx, |w, cx| w.focus(&folder, cx));
    assert!(r.win(cx, |w, _| folder.is_focused(w)));
    r.click(cx, ids::group_toggle(&k)); // collapses it: the lane buttons go
    assert!(!r.props_of(cx, &k).expanded);
    assert!(
        r.win(cx, |w, _| toggle.is_focused(w)),
        "the toggle has the keyboard"
    );
}

impl Rig {
    /// What the rail's announcer node says (its accessible name), if it's there.
    fn announced(&self, cx: &mut TestAppContext) -> Option<String> {
        self.win(cx, |w, _| {
            w.try_find(ids::RAIL_ANNOUNCER).map(|e| {
                assert_eq!(e.role(), Some(gpui_kit::Role::Status));
                e.label().unwrap_or_default().to_string()
            })
        })
    }
}

/// A keyboard reorder speaks React's dnd-kit announcements on the rail's live node: the
/// pickup, each new landing position once, then the drop; Escape speaks the cancel.
#[gpui::test]
fn a_keyboard_reorder_is_announced(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert_eq!(r.announced(cx), None, "nothing to say before a drag");
    r.focus_grip(cx, "my-game");
    r.press(cx, "space");
    assert_eq!(
        r.announced(cx).as_deref(),
        Some("Picked up my-game, position 1 of 4.")
    );
    // A step skips the slots that would leave it where it is.
    r.press(cx, "down");
    assert_eq!(
        r.announced(cx).as_deref(),
        Some("my-game will move to position 2 of 4.")
    );
    r.press(cx, "down");
    assert_eq!(
        r.announced(cx).as_deref(),
        Some("my-game will move to position 3 of 4.")
    );
    r.press(cx, "space");
    assert_eq!(
        r.announced(cx).as_deref(),
        Some("my-game dropped at position 3 of 4.")
    );
    r.focus_grip(cx, "shared-tools");
    r.press(cx, "space");
    r.press(cx, "down");
    r.press(cx, "escape");
    assert_eq!(
        r.announced(cx).as_deref(),
        Some("Reorder cancelled. shared-tools is back where it was.")
    );
}

/// A pointer drag is announced too: the pickup, where it would land, the drop.
#[gpui::test]
fn a_pointer_reorder_is_announced(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.lift(cx, "other-proj");
    assert_eq!(
        r.announced(cx).as_deref(),
        Some("Picked up other-proj, position 4 of 4.")
    );
    let to = r.slot_point(cx, 1);
    r.mouse_drag_to(cx, to);
    assert_eq!(
        r.announced(cx).as_deref(),
        Some("other-proj will move to position 2 of 4.")
    );
    r.mouse_up(cx, to);
    assert_eq!(
        r.announced(cx).as_deref(),
        Some("other-proj dropped at position 2 of 4.")
    );
}

/// When a screen reader attaches, the last drag's message is dropped before the first tree
/// is built, so the new reader doesn't hear a stale drop.
#[gpui::test]
fn a_newly_attached_screen_reader_hears_no_stale_drop(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.focus_grip(cx, "my-game");
    r.press(cx, "space");
    r.press(cx, "down");
    r.press(cx, "space");
    assert!(r.announced(cx).is_some());
    cx.update(|cx| cx.set_global(crate::a11y::ForceA11y));
    r.win(cx, |w, _| w.refresh());
    assert_eq!(
        r.announced(cx),
        None,
        "dropped on the first a11y-active render"
    );
}

/// A press on ⋯ takes the keyboard (its menu hands it back on close), but that doesn't keep
/// the header's actions showing once the menu is gone; Tab to a header control does.
#[gpui::test]
fn the_menu_button_shows_the_actions_only_from_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let group = r.read(cx, |v| v.group("shared-tools").unwrap().clone());
    r.click(cx, ids::group_more("shared-tools"));
    r.press(cx, "escape");
    r.act(cx, |w, cx| {
        w.dispatch_event(
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: point(px(1.), px(1.)),
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
    });
    assert!(
        !cx.read(|cx| group.read(cx).header_focused()),
        "a mouse user's ⋯ doesn't"
    );
    let toggle = cx.read(|cx| group.read(cx).toggle_focus().clone());
    r.act(cx, |w, cx| w.focus(&toggle, cx));
    assert!(
        cx.read(|cx| group.read(cx).header_focused()),
        "a focused toggle does"
    );
}

/// A focused lane button whose worktree leaves hands the keyboard to its group's toggle.
#[gpui::test]
fn a_departed_lane_button_hands_the_keyboard_to_its_toggle(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let key = r.m(cx, |v| v.store().snap.worktrees.clone()).unwrap();
    let project = key.project.clone().unwrap();
    let name = key.worktrees.last().unwrap().name.clone();
    let (folder, toggle) = cx.read(|cx| {
        let g = r.rail.read(cx).group(&project).unwrap().read(cx);
        (
            g.lane_focus(&name).unwrap()[1].clone(),
            g.toggle_focus().clone(),
        )
    });
    r.act(cx, |w, cx| w.focus(&folder, cx));
    assert!(r.win(cx, |w, _| folder.is_focused(w)));
    let mut fewer = key.clone();
    fewer.worktrees.retain(|w| w.name != name);
    cx.update(|cx| {
        r.model
            .update(cx, |v, cx| v.apply(vec![Update::Worktrees(fewer)], cx))
    });
    r.act(cx, |_, _| ());
    assert!(
        r.win(cx, |w, _| toggle.is_focused(w)),
        "the toggle has the keyboard"
    );
}

/// A watched restart's toasts: nothing while pending, the reason (or `see log`) on failure.
#[test]
fn a_watched_restart_toasts_its_outcome() {
    use crate::banners::recovery::RestartOutcome;
    assert_eq!(restart_toast(&RestartOutcome::Pending), None);
    let t = restart_toast(&RestartOutcome::Success).unwrap();
    assert_eq!((t.kind, t.body.as_str()), (ToastKind::Success, RESTARTED));
    let t = restart_toast(&RestartOutcome::Failure { reason: None }).unwrap();
    assert_eq!(
        (t.kind, t.body.as_str()),
        (ToastKind::Error, "Daemon restart failed: see log")
    );
    let t = restart_toast(&RestartOutcome::Failure {
        reason: Some("herdr exited".into()),
    })
    .unwrap();
    assert_eq!(t.body, "Daemon restart failed: herdr exited");
    let t = restart_toast(&RestartOutcome::Slow).unwrap();
    assert_eq!((t.kind, t.body.as_str()), (ToastKind::Info, RESTART_SLOW));
}

// ── The remembered stop (F6) ─────────────────────────────────────────────────

impl Rig {
    /// Which rail stop the rail says has the keyboard.
    fn rail_stop(&self, cx: &mut TestAppContext) -> Option<RailStop> {
        let rail = self.rail.clone();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            rail.read(cx).focused_stop(w, cx)
        })
    }

    fn focus_handle(&self, cx: &mut TestAppContext, h: &FocusHandle) {
        let h = h.clone();
        self.act(cx, |w, cx| w.focus(&h, cx));
    }
}

/// The focused stop names the top +, a dock button, a group's header control, and a lane
/// button as its group's toggle; the rail itself is no stop.
#[gpui::test]
fn the_focused_stop_is_named_and_a_lane_button_is_its_toggle(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let p = r
        .props(cx)
        .into_iter()
        .find(|p| p.expanded && !p.group.lanes.is_empty())
        .unwrap();
    let (k, n) = (p.group.key.clone(), p.group.lanes[0].name.clone());
    let group = |part| RailStop::Group {
        key: k.clone(),
        part,
    };
    let (add, dock) = cx.read(|cx| r.rail.read(cx).chrome_focus(cx));
    let (header, folder) = cx.read(|cx| {
        let g = r.rail.read(cx).group(&k).unwrap().read(cx);
        (
            g.header_focus().map(Clone::clone),
            g.lane_focus(&n).unwrap()[1].clone(),
        )
    });
    let root = cx.read(|cx| r.rail.read(cx).root_focus().clone());
    r.focus_handle(cx, &root);
    assert_eq!(r.rail_stop(cx), None, "the rail itself is no stop");
    r.focus_handle(cx, &add);
    assert_eq!(r.rail_stop(cx), Some(RailStop::Add));
    r.focus_handle(cx, &dock[2]);
    assert_eq!(r.rail_stop(cx), Some(RailStop::Dock(DockStop::Shortcuts)));
    for (h, part) in header.iter().zip([
        GroupStop::Toggle,
        GroupStop::Grip,
        GroupStop::Add,
        GroupStop::More,
    ]) {
        r.focus_handle(cx, h);
        assert_eq!(r.rail_stop(cx), Some(group(part)), "{part:?}");
    }
    r.focus_handle(cx, &folder);
    assert_eq!(r.rail_stop(cx), Some(group(GroupStop::Toggle)));
}

/// Leaving the rail remembers the stop it left from; the rail lands there again, and the
/// keyboard going to the rail itself (no stop) keeps what was remembered.
#[gpui::test]
fn leaving_the_rail_remembers_the_stop(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (add, _) = cx.read(|cx| r.rail.read(cx).chrome_focus(cx));
    let key = r.keys(cx)[0].clone();
    let more =
        cx.read(|cx| r.rail.read(cx).group(&key).unwrap().read(cx).header_focus()[3].clone());
    let landing = |cx: &mut TestAppContext| cx.read(|cx| r.rail.read(cx).region_stop(cx));
    assert_eq!(landing(cx), add, "nothing remembered: the top +");
    // Focus events are only sent while the window is active.
    r.act(cx, |w, _| w.activate_window());
    r.focus_handle(cx, &more);
    r.act(cx, |w, cx| w.blur(cx));
    let want = RailStop::Group {
        key: key.clone(),
        part: GroupStop::More,
    };
    assert_eq!(r.read(cx, |v| v.remembered().cloned()), Some(want.clone()));
    assert_eq!(landing(cx), more);
    let root = cx.read(|cx| r.rail.read(cx).root_focus().clone());
    r.focus_handle(cx, &root);
    r.act(cx, |w, cx| w.blur(cx));
    assert_eq!(r.read(cx, |v| v.remembered().cloned()), Some(want));
}

/// A remembered stop that is gone lands on the top +: a dock button not drawn (the offline
/// card's, with the daemon online) or a group no longer in the rail.
#[gpui::test]
fn a_gone_stop_lands_on_the_top_add(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let (add, dock) = cx.read(|cx| r.rail.read(cx).chrome_focus(cx));
    let land = |cx: &mut TestAppContext, stop: RailStop| {
        r.rail.update(cx, |v, _| v.set_remembered(stop));
        cx.read(|cx| r.rail.read(cx).region_stop(cx))
    };
    assert_eq!(land(cx, RailStop::Dock(DockStop::Perf)), dock[1], "drawn");
    assert_eq!(land(cx, RailStop::Dock(DockStop::Offline)), add);
    assert_eq!(land(cx, RailStop::Dock(DockStop::Restart)), add);
    let gone = RailStop::Group {
        key: "other-proj-gone".into(),
        part: GroupStop::More,
    };
    assert_eq!(land(cx, gone), add);
}

/// A keyboard reorder is visible to the shell (which keeps F6 inert during one).
#[gpui::test]
fn a_keyboard_reorder_is_reported_active(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let key = r.keys(cx)[0].clone();
    assert!(!r.rv(cx, |v, cx| v.keyboard_drag_active(cx)));
    r.focus_grip(cx, &key);
    r.press(cx, "space");
    assert!(r.rv(cx, |v, cx| v.keyboard_drag_active(cx)));
    r.press(cx, "escape");
    assert!(!r.rv(cx, |v, cx| v.keyboard_drag_active(cx)));
}

// ── React's titles and the switch toast ──────────────────────────────────────

impl Rig {
    /// Whether `text` shows as a tooltip after hovering `id` past the show delay.
    fn tooltip_shows(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<gpui::ElementId>,
        text: &str,
    ) -> bool {
        let id = id.into();
        self.win(cx, |w, cx| w.hover(id, cx));
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(600));
        cx.run_until_parked();
        self.win(cx, |w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .any(|t| &*t.text().to_string() == text)
        })
    }
}

#[gpui::test]
fn the_group_header_and_its_lanes_carry_react_s_titles(cx: &mut TestAppContext) {
    use crate::rail::titles::lane_name_title;
    let r = open(cx, "normal");
    let props = r.props_of(cx, "my-game");
    assert!(r.tooltip_shows(cx, ids::group_name("my-game"), "my-game"));
    let root = props.group.summary.root.clone();
    assert!(
        r.tooltip_shows(cx, ids::group_path("my-game"), &root),
        "{root}"
    );
    let lane = props
        .group
        .lanes
        .iter()
        .find(|l| l.name == "alpha")
        .unwrap()
        .clone();
    let title = lane_name_title(&lane);
    assert!(
        r.tooltip_shows(cx, ids::lane_name("my-game", "alpha"), &title),
        "{title}"
    );
    if let Some(tag) = crate::rail::drive_badge::drive_tag(lane.drive.as_ref(), lane.session_state)
    {
        assert!(r.tooltip_shows(cx, ids::lane_drive("my-game", "alpha"), &tag.title));
    }
    // The header's right end (the driven and live counts, the work dot) sits under the
    // actions a hover brings up, as in React: their copy is the model's, tested there.
}

// A lane of another project: the switch lands on the lane, silently (a loud switch's toast
// is `a_loud_switch_toasts_and_a_quiet_one_does_not`).
#[gpui::test]
fn a_lane_picked_in_another_project_switches_quietly(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let lane = r
        .props_of(cx, "proj")
        .group
        .lanes
        .first()
        .map(|l| l.name.clone())
        .unwrap();
    r.mock.clear_log();
    cx.update(|cx| {
        r.model.update(cx, |v, cx| {
            v.lane_action(
                "proj",
                Some(&lane),
                crate::board::lane_state::PendingAction::Diff,
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert_eq!(
        r.actions().first(),
        Some(&Action::SetActiveProject { key: "proj".into() })
    );
    assert!(
        notice(cx).is_none_or(|t| !t.body.starts_with("Switched to")),
        "{:?}",
        notice(cx).map(|t| t.body)
    );
}

#[gpui::test]
fn a_terminated_lane_keeps_its_status_block_and_says_so(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    block_on(
        r.mock
            .keitora()
            .sessions
            .session_terminate("my-game", "bravo"),
    )
    .unwrap();
    cx.run_until_parked();
    let block = r.win(cx, |w, _| {
        w.find(ids::lane_block("my-game", "bravo")).bounds()
    });
    assert!(
        f32::from(block.size.height) > 10.0,
        "the block fills the lane's height: {block:?}"
    );
    assert!(r.tooltip_shows(cx, ids::lane_status("my-game", "bravo"), "Terminated"));
    assert!(r.tooltip_shows(cx, ids::lane_name("my-game", "bravo"), "bravo — Terminated"));
}
