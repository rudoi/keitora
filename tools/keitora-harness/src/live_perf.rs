//! `perf live` and `perf startup`: what the live rail costs, measured in the shown
//! window.
//!
//! - **Startup:** the time from process creation to the first frame that shows the
//!   loaded rail, and the memory then.
//! - **Live:** over `--seconds`, with the mock ticking every `--tick-ms` and the 2.5 s
//!   activity poll running: group and rail renders per second, and the process's CPU
//!   time as a share of one core. Pulses run unless motion is reduced, so a run with
//!   `--reduced-motion` next to one without gives the pulse cost.
//! - **Tick cost:** with the background ticker stopped (so nothing else moves the mock),
//!   `TICK_SAMPLES` synthetic ticks, each applied to the store synchronously (the activity read plus the routed events) and followed by a
//!   synchronous `window.draw`, timed apart: the CPU work one live update costs.
//!
//! - **Every surface** (`perf startup --view focus --all-surfaces`): after the startup
//!   numbers, the board is shown (its first show timed to its loaded frame), then Focus
//!   again, and a toast raised; after a settle, the memory with all of them loaded.
//!
//! Every group render and rail render is counted (`counters`, in perf builds). The
//! report goes to stdout, and as JSON to `--perf-out` (no paths or names in it); then the
//! app quits.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use futures::executor::block_on;
use gpui_kit::{AnyWindowHandle, App, AppContext, AsyncApp, Entity, Task, Window};
use keitora_demo::Demo;
use serde_json::{json, Value};

use crate::perf::{frame_stats, FrameStats};
use crate::platform_frames::{counts as frame_counts, platform_state, rates_json as frame_rates};
use keitora_app::boot::{Scenario, ScenarioCtx, TickPolicy};
use keitora_app::harness::board::BoardView;
use keitora_app::harness::counters::{group_renders, rail_renders};
use keitora_app::harness::focus::{FocusShell, View};
use keitora_app::harness::motion::pulses;
use keitora_app::harness::proc_stats;
use keitora_app::harness::rail::RailView;
use keitora_app::harness::startup_phases;
use keitora_app::harness::store::{load_all, route_event, Read};
use keitora_app::harness::toast::{self, Region, Toast};

/// Settling time between the first frame and the live window.
pub const WARMUP: Duration = Duration::from_secs(2);
/// Synthetic ticks timed for the tick cost.
pub const TICK_SAMPLES: usize = 120;
/// How long the board gets to load on its first show before the run says it didn't.
pub const BOARD_SHOW_LIMIT: Duration = Duration::from_secs(10);
/// Settling time before the every-surface memory sample.
pub const SURFACES_SETTLE: Duration = Duration::from_millis(1500);
/// The every-surface toast's text.
pub const SURFACES_TOAST: &str = "perf";

/// How a perf run goes.
#[derive(Clone, Debug, PartialEq)]
pub struct PerfRun {
    /// Only the startup numbers, then quit.
    pub startup_only: bool,
    pub seconds: f32,
    pub tick_ms: u64,
    pub reduced_motion: bool,
    pub scenario: String,
    /// The rail alone (`rail`), or inside the focus view's shell on one pane (`focus`) or
    /// the grid's (`grid`).
    pub view: &'static str,
    /// After the startup numbers, show every surface and sample the memory (focus only).
    pub all_surfaces: bool,
    pub out: Option<PathBuf>,
}

impl Scenario for PerfRun {
    fn unthrottled(&self) -> bool {
        true
    }

    fn init(&self, cx: &mut App) {
        crate::platform_frames::record(cx);
    }

    /// `perf live` stops the ticker before it times its own synthetic ticks; `perf startup`
    /// lets it tick for as long as the app lives.
    fn ticks(&self) -> TickPolicy {
        if self.startup_only {
            TickPolicy::Normal
        } else {
            TickPolicy::Custom
        }
    }

    fn measures_startup(&self) -> bool {
        self.startup_only
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        let run = PerfRun {
            reduced_motion: ctx.reduced_motion,
            ..self.clone()
        };
        let ScenarioCtx {
            window,
            rail,
            shell,
            demo,
            ticker,
            ..
        } = ctx;
        RailView::when_loaded(&rail.clone(), cx, move |cx| {
            start(window, rail, shell, demo, ticker, run, cx)
        });
    }
}

/// Milliseconds, to the microsecond.
pub fn ms_f64(d: Duration) -> f64 {
    keitora_probe::round_ms(keitora_probe::duration_ms(d), 3)
}

fn mib(b: u64) -> f64 {
    (b as f64 / 1_048_576.0 * 10.0).round() / 10.0
}

pub fn memory_json(m: Option<proc_stats::Memory>) -> Value {
    match m {
        None => Value::Null,
        Some(m) => json!({
            "working_set_mib": mib(m.working_set),
            "private_working_set_mib": mib(m.private_working_set),
            "private_bytes_mib": mib(m.private_bytes),
        }),
    }
}

pub fn stats_json(s: Option<FrameStats>) -> Value {
    match s {
        None => Value::Null,
        Some(s) => json!({
            "n": s.count,
            "mean_ms": ms_f64(s.mean),
            "p50_ms": ms_f64(s.p50),
            "p95_ms": ms_f64(s.p95),
            "p99_ms": ms_f64(s.p99),
            "max_ms": ms_f64(s.max),
        }),
    }
}

/// Renders per second and CPU share of one core over a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rates {
    pub group_renders_per_s: f64,
    pub rail_renders_per_s: f64,
    pub cpu_percent: f64,
}

/// The rates between two samples of (group renders, rail renders, CPU time) taken
/// `wall` apart.
pub fn rates(from: (u64, u64, Duration), to: (u64, u64, Duration), wall: Duration) -> Rates {
    let secs = wall.as_secs_f64().max(1e-9);
    let round = |x: f64| (x * 100.0).round() / 100.0;
    Rates {
        group_renders_per_s: round(to.0.saturating_sub(from.0) as f64 / secs),
        rail_renders_per_s: round(to.1.saturating_sub(from.1) as f64 / secs),
        cpu_percent: round(to.2.saturating_sub(from.2).as_secs_f64() / secs * 100.0),
    }
}

/// Why the every-surface run doesn't open a menu: the lane's worktree menu opens only
/// from a right-click, and the run doesn't synthesise input.
pub const MENU_SKIPPED: &str = "the worktree menu opens only from a right-click; not synthesised";

/// The every-surface run's report: `board` (its first show, `None` when it never
/// loaded) and `all_surfaces` (what was shown).
pub fn surfaces_json(first_show: Option<Duration>, toast_shown: bool) -> (Value, Value) {
    (
        json!({ "first_show_ms": first_show.map(ms_f64) }),
        json!({
            "board_shown": first_show.is_some(),
            "toast_shown": toast_shown,
            "menu": false,
            "menu_skipped": MENU_SKIPPED,
        }),
    )
}

fn counters() -> (u64, u64, Duration) {
    (
        group_renders(),
        rail_renders(),
        proc_stats::cpu_time().unwrap_or_default(),
    )
}

struct Report {
    run: PerfRun,
    body: serde_json::Map<String, Value>,
}

impl Report {
    fn set(&mut self, k: &str, v: Value) {
        self.body.insert(k.to_string(), v);
    }

    fn finish(self, cx: &mut App) {
        let mut body = self.body;
        body.insert("scenario".into(), json!(self.run.scenario));
        body.insert("view".into(), json!(self.run.view));
        body.insert("reduced_motion".into(), json!(self.run.reduced_motion));
        body.insert("tick_ms".into(), json!(self.run.tick_ms));
        let v = Value::Object(body);
        let text = serde_json::to_string_pretty(&v).unwrap_or_default();
        println!("keitora-harness: perf\n{text}");
        if let Some(path) = &self.run.out {
            crate::perf::emit_report(path, &v);
        }
        cx.quit();
    }
}

/// Start a perf run once the rail has loaded. `ticker` is the mock's background ticker,
/// if one runs: it is dropped (stopped) before the tick cost is timed. `shell` is the
/// focus view's shell, when the rail is in one.
pub fn start(
    handle: AnyWindowHandle,
    rail: Entity<RailView>,
    shell: Option<Entity<FocusShell>>,
    mock: Demo,
    ticker: Option<Task<()>>,
    run: PerfRun,
    cx: &mut App,
) {
    let loaded = proc_stats::since_start();
    startup_phases::stamp_at("loaded", loaded);
    let report = Rc::new(RefCell::new(Some(Report {
        run,
        body: serde_json::Map::new(),
    })));
    let _ = handle.update(cx, move |_, window, _| {
        // The frame after next: the first one drawn with the loaded rail has presented.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, cx| {
                first_frame(handle, rail, shell, mock, ticker, report, loaded, cx)
            });
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn first_frame(
    handle: AnyWindowHandle,
    rail: Entity<RailView>,
    shell: Option<Entity<FocusShell>>,
    mock: Demo,
    ticker: Option<Task<()>>,
    report: Rc<RefCell<Option<Report>>>,
    loaded: Option<Duration>,
    cx: &mut App,
) {
    let first = proc_stats::since_start();
    startup_phases::stamp_at("first_frame", first);
    let props = rail.read(cx).store().props().to_vec();
    let p = pulses(&props);
    let startup_only = {
        let mut r = report.borrow_mut();
        let Some(r) = r.as_mut() else { return };
        r.set(
            "startup",
            json!({
                "loaded_ms": loaded.map(ms_f64),
                "first_frame_ms": first.map(ms_f64),
                "phases": startup_phases::json(),
            }),
        );
        r.set("memory_after_load", memory_json(proc_stats::memory()));
        r.set("groups", json!(props.len()));
        r.set(
            "expanded_groups",
            json!(props.iter().filter(|p| p.expanded).count()),
        );
        r.set(
            "lanes_shown",
            json!(props
                .iter()
                .filter(|p| p.expanded)
                .map(|p| p.group.lanes.len())
                .sum::<usize>()),
        );
        r.set(
            "pulses",
            json!({
                "blocks": p.blocks,
                "rings": p.rings,
                "work_dots": p.work_dots,
                "groups": p.groups,
            }),
        );
        r.run.startup_only
    };
    let surfaces = report.borrow().as_ref().is_some_and(|r| r.run.all_surfaces);
    if let (true, true, Some(shell)) = (startup_only, surfaces, shell) {
        cx.spawn(async move |cx| {
            all_surfaces(handle, shell, &report, cx).await;
            cx.update(|cx| {
                if let Some(r) = report.borrow_mut().take() {
                    r.finish(cx);
                }
            });
        })
        .detach();
        return;
    }
    if startup_only {
        if let Some(r) = report.borrow_mut().take() {
            r.finish(cx);
        }
        return;
    }
    cx.spawn(async move |cx| {
        let ex = cx.background_executor().clone();
        ex.timer(WARMUP).await;
        let frames = |cx: &mut AsyncApp| cx.update(|cx| frame_counts(&platform_state(cx)));
        let frames_from = frames(cx);
        let (from, t0) = (counters(), Instant::now());
        let seconds = report
            .borrow()
            .as_ref()
            .map_or(10.0, |r| r.run.seconds.max(0.5));
        ex.timer(Duration::from_secs_f32(seconds)).await;
        let (to, wall) = (counters(), t0.elapsed());
        let frames_to = frames(cx);
        let r = rates(from, to, wall);
        if let Some(rep) = report.borrow_mut().as_mut() {
            let mut live = json!({
                "seconds": (wall.as_secs_f64() * 100.0).round() / 100.0,
                "group_renders_per_s": r.group_renders_per_s,
                "rail_renders_per_s": r.rail_renders_per_s,
                "cpu_percent_of_one_core": r.cpu_percent,
            });
            // The platform's WM_PAINTs and presents over the same window (absent on an
            // unpatched platform).
            if let Some(live) = live.as_object_mut() {
                live.extend(frame_rates(frames_from, frames_to, wall));
            }
            rep.set("live", live);
            rep.set("memory_after_live", memory_json(proc_stats::memory()));
        }
        // Only the synthetic ticks move the mock while they are timed.
        drop(ticker);
        let _ = cx.update_window(handle, move |_, window, cx| {
            tick_cost(window, cx, &rail, &mock, &report);
            if let Some(r) = report.borrow_mut().take() {
                r.finish(cx);
            }
        });
    })
    .detach();
}

/// Show every surface once and sample the memory with all of them loaded: the board
/// (through the TopBar's own switch, timed to its loaded frame), Focus again, and a
/// toast; then settle.
async fn all_surfaces(
    handle: AnyWindowHandle,
    shell: Entity<FocusShell>,
    report: &Rc<RefCell<Option<Report>>>,
    cx: &mut AsyncApp,
) {
    let (tx, rx) = oneshot::channel();
    // From before the switch: the board is built on its first show, so its build and
    // its read are both in the time.
    let t0 = Instant::now();
    let _ = cx.update_window(handle, |_, window, cx| {
        let board = shell.update(cx, |s, cx| {
            s.set_view(View::Board, window, cx);
            s.ensure_board(cx)
        });
        poll_board_loaded(board, t0, tx, window, cx);
    });
    let first_show = rx.await.ok().flatten();
    let toast_shown = cx
        .update_window(handle, |_, window, cx| {
            shell.update(cx, |s, cx| s.set_view(View::Focus, window, cx));
            toast::show(cx, Toast::info(SURFACES_TOAST));
            toast::shown(cx, Region::Notices).is_some_and(|t| t.body == SURFACES_TOAST)
        })
        .unwrap_or(false);
    cx.background_executor().timer(SURFACES_SETTLE).await;
    let (board_json, surfaces) = surfaces_json(first_show, toast_shown);
    if let Some(r) = report.borrow_mut().as_mut() {
        r.set("board", board_json);
        r.set("all_surfaces", surfaces);
        r.set("memory_all_surfaces", memory_json(proc_stats::memory()));
    }
}

/// Check every frame for the loaded board, then send the time since `t0` two frames on
/// (the startup's first-frame rule), or `None` after `BOARD_SHOW_LIMIT`.
fn poll_board_loaded(
    board: Entity<BoardView>,
    t0: Instant,
    tx: oneshot::Sender<Option<Duration>>,
    window: &mut Window,
    cx: &mut App,
) {
    if board.read(cx).loaded() {
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, _| {
                let _ = tx.send(Some(t0.elapsed()));
            });
        });
    } else if t0.elapsed() > BOARD_SHOW_LIMIT {
        let _ = tx.send(None);
    } else {
        window.on_next_frame(move |window, cx| poll_board_loaded(board, t0, tx, window, cx));
    }
}

/// Time `TICK_SAMPLES` ticks: each applied to the store, then drawn.
fn tick_cost(
    window: &mut Window,
    cx: &mut App,
    rail: &Entity<RailView>,
    mock: &Demo,
    report: &Rc<RefCell<Option<Report>>>,
) {
    window.draw(cx).clear(cx);
    let mut events = mock.keitora().subscribe();
    while events.try_recv().is_ok() {}
    let (mut applies, mut draws, mut rendered) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..TICK_SAMPLES {
        mock.tick();
        let mut ups = block_on(load_all(&mock.keitora(), vec![Read::Activity]));
        while let Ok(ev) = events.try_recv() {
            let (payloads, reads) = route_event(ev);
            ups.extend(payloads);
            ups.extend(block_on(load_all(&mock.keitora(), reads)));
        }
        let before = group_renders();
        let t = Instant::now();
        rail.update(cx, |v, cx| v.apply(ups, cx));
        applies.push(t.elapsed());
        let t = Instant::now();
        window.draw(cx).clear(cx);
        draws.push(t.elapsed());
        rendered.push(group_renders() - before);
    }
    let (budget, estimated) = crate::perf::refresh_interval(window, cx);
    let mean_rendered = rendered.iter().sum::<u64>() as f64 / rendered.len().max(1) as f64;
    if let Some(r) = report.borrow_mut().as_mut() {
        r.set(
            "tick_cost",
            json!({
                "apply": stats_json(frame_stats(&applies, budget)),
                "draw": stats_json(frame_stats(&draws, budget)),
                "groups_rendered_per_tick_mean": (mean_rendered * 100.0).round() / 100.0,
                "refresh_interval_ms": ms_f64(budget),
                "refresh_interval_estimated": estimated,
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use keitora_surfaces::clock::FixedClock;
    use keitora_surfaces::ManualTimer;

    use keitora_app::harness::motion::Pulses;
    use keitora_app::harness::store::{initial_reads, RailStore};

    fn store_for(name: &str, expanded: Option<Vec<String>>) -> RailStore {
        let m = Demo::named(name, Arc::new(ManualTimer::new())).unwrap();
        let mut s = RailStore::new(Arc::new(FixedClock::new(m.now_ms())), m.user_home());
        s.load_expanded(expanded);
        s.apply_all(block_on(load_all(&m.keitora(), initial_reads())));
        s
    }

    #[test]
    fn rates_divide_by_the_wall_time() {
        let r = rates(
            (10, 5, Duration::from_millis(100)),
            (40, 20, Duration::from_millis(400)),
            Duration::from_secs(2),
        );
        assert_eq!(r.group_renders_per_s, 15.0);
        assert_eq!(r.rail_renders_per_s, 7.5);
        assert_eq!(r.cpu_percent, 15.0);
    }

    #[test]
    fn the_surfaces_report_says_what_was_shown() {
        let (board, surfaces) = surfaces_json(Some(Duration::from_micros(41_250)), true);
        assert_eq!(board, json!({ "first_show_ms": 41.25 }));
        assert_eq!(surfaces["board_shown"], json!(true));
        assert_eq!(surfaces["toast_shown"], json!(true));
        // No input is synthesised, so the menu is skipped and says why.
        assert_eq!(surfaces["menu"], json!(false));
        assert_eq!(surfaces["menu_skipped"], json!(MENU_SKIPPED));
    }

    #[test]
    fn a_board_that_never_loaded_is_not_shown() {
        let (board, surfaces) = surfaces_json(None, false);
        assert_eq!(board, json!({ "first_show_ms": null }));
        assert_eq!(surfaces["board_shown"], json!(false));
        assert_eq!(surfaces["toast_shown"], json!(false));
    }

    #[test]
    fn ms_f64_keeps_microseconds() {
        assert_eq!(ms_f64(Duration::from_micros(1_234)), 1.234);
        assert_eq!(proc_stats::from_ticks(10_000), Duration::from_millis(1));
    }

    #[test]
    fn the_normal_scenario_pulses_its_waiting_lanes_and_working_dots() {
        let all = ["my-game", "shared-tools", "proj", "other-proj"].map(String::from);
        let s = store_for("normal", Some(all.to_vec()));
        let p = pulses(s.props());
        // A waiting lane pulses (my-game's alpha is brokered, so it never does);
        // my-game's main and bravo work.
        assert!(p.blocks >= 1, "{p:?}");
        assert!(p.work_dots >= 2 && p.rings >= 1, "{p:?}");
        // The groups add up: counting one group at a time gives the same totals.
        let each = s
            .props()
            .iter()
            .map(|g| pulses(std::slice::from_ref(g)))
            .fold(Pulses::default(), |a, b| Pulses {
                blocks: a.blocks + b.blocks,
                rings: a.rings + b.rings,
                work_dots: a.work_dots + b.work_dots,
                groups: a.groups + b.groups,
            });
        assert_eq!(each, p);
    }

    #[test]
    fn opening_every_group_shows_more_pulses() {
        let one = pulses(store_for("large", None).props());
        let keys: Vec<String> = (1..=12).map(|i| format!("proj-{i:02}")).collect();
        let all = pulses(store_for("large", Some(keys)).props());
        assert!(all.blocks + all.work_dots > one.blocks + one.work_dots);
        assert!(all.groups >= one.groups);
    }
}
