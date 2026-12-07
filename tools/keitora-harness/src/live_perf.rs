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
//! - **Soak** (`perf live --view focus --flood-panes N --sample-secs S`): before the warm-up,
//!   `N` hidden panes start flooding one row 30 times a second; over the live window the
//!   process memory is sampled every `S` seconds from its start, with the bytes the mock
//!   server retains for the flooded lanes, and the memory slope (MiB per minute, the first
//!   minute left out, the mock's retained bytes subtracted) is reported ([`soak_json`]).
//!
//! - **Every surface** (`perf startup --view focus --all-surfaces`): after the startup
//!   numbers, the board is shown (its first show timed to its loaded frame), then Focus
//!   again, and a toast raised; after a settle, the memory with all of them loaded.
//!
//! - **On a home** (`--home DIR`): the same startup and live numbers on the real backend
//!   (the report's `scenario` is `"home"`); a home has no Demo ticker, so the tick cost is
//!   not timed and reports `null`. A focus-view startup includes the home's server start.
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

use crate::drive::lane_sizes;
use crate::mock_load::{Kind, MockLoad};
use crate::perf::{frame_stats, reset_counters, FrameStats, Since};
use crate::platform_frames::{counts as frame_counts, platform_state, rates_json as frame_rates};
use crate::stats::{ms_f64, round3};
use keitora_app::boot::{Scenario, ScenarioCtx, TickPolicy};
use keitora_app::harness::board::BoardView;
use keitora_app::harness::counters::{group_renders, rail_renders};
use keitora_app::harness::focus::probe::{open_load_panes, ready_pane, Wake, START_TIMEOUT};
use keitora_app::harness::focus::{FocusShell, View};
use keitora_app::harness::model::AppModel;
use keitora_app::harness::motion::pulses;
use keitora_app::harness::proc_stats;
use keitora_app::harness::process_metrics::{self, MemorySource};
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
    /// On a home's real backend rather than the Demo world.
    pub home: bool,
    pub seconds: f32,
    pub tick_ms: u64,
    pub reduced_motion: bool,
    pub scenario: String,
    /// The rail alone (`rail`), or inside the focus view's shell on one pane (`focus`) or
    /// the grid's (`grid`).
    pub view: &'static str,
    /// After the startup numbers, show every surface and sample the memory (focus only).
    pub all_surfaces: bool,
    /// Hidden panes flooding one row each while the memory is sampled (focus only); 0 for
    /// a plain live run.
    pub flood_panes: usize,
    /// Seconds between memory samples while flooding.
    pub sample_secs: u64,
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
            model,
            rail,
            shell,
            demo,
            ticker,
            ..
        } = ctx;
        AppModel::when_loaded(&model, cx, move |cx| {
            start(window, rail, shell, demo, ticker, run, cx)
        });
    }
}

fn mib(b: u64) -> f64 {
    (b as f64 / 1_048_576.0 * 10.0).round() / 10.0
}

/// This process's memory now: the Windows counters (`m`, `null` elsewhere) and the
/// cross-platform number gated suites judge (`memory_mib`, with its `memory_source`).
pub fn memory_json(m: Option<proc_stats::Memory>) -> Value {
    // The Windows counters already hold the private working set; elsewhere the process
    // probe reads the OS's own definition.
    let probed = match m {
        Some(_) => None,
        None => process_metrics::probe().sample(None).memory,
    };
    memory_json_of(m, probed)
}

/// [`memory_json`] of given readings. With the Windows counters, `memory_mib` is their
/// private working set (the same number as `private_working_set_mib`); otherwise it is
/// `probed`, or `null` with the source `"unsupported"`.
pub fn memory_json_of(m: Option<proc_stats::Memory>, probed: Option<(u64, MemorySource)>) -> Value {
    let memory = match m {
        Some(m) => Some((m.private_working_set, MemorySource::PrivateWorkingSet)),
        None => probed,
    };
    json!({
        "working_set_mib": m.map(|m| mib(m.working_set)),
        "private_working_set_mib": m.map(|m| mib(m.private_working_set)),
        "private_bytes_mib": m.map(|m| mib(m.private_bytes)),
        "memory_mib": memory.map(|(bytes, _)| mib(bytes)),
        "memory_source": process_metrics::memory_source_name(memory),
    })
}

/// A startup report object: the load and first-frame times, every phase stamped so far,
/// what opening the status file cost when both of its stamps are there, and the first frame
/// relative to the live backend opening.
pub fn startup_json(loaded: Option<Duration>, first: Option<Duration>) -> Value {
    let phases = startup_phases::json();
    let mut v = json!({
        "loaded_ms": loaded.map(ms_f64),
        "first_frame_ms": first.map(ms_f64),
        "phases": phases,
    });
    if let Some(ms) = startup_phases::status_publisher_open_ms(&v["phases"]) {
        v["status_publisher_open_ms"] = json!(ms);
    }
    if let Some(first) = first {
        if let Some(ms) =
            startup_phases::first_frame_after_live_open_ms(ms_f64(first), &v["phases"])
        {
            v["first_frame_after_live_open_ms"] = json!(ms);
        }
    }
    v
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

// ── The soak ─────────────────────────────────────────────────────────────────

/// The samples before this many seconds are left out of the slope: the allocator's
/// ramp-up.
pub const SOAK_SLOPE_FROM_S: f64 = 60.0;

/// One soak sample: when, the process memory (`None` where it can't be read) and the bytes
/// the mock server retains for the flooded lanes, in MiB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoakSample {
    pub t_s: f64,
    pub mib: Option<f64>,
    pub mock_retained_mib: f64,
}

/// The least-squares slope of `points` (`(t_s, y)`) from [`SOAK_SLOPE_FROM_S`] on, in y per
/// minute: `Σ(t-t̄)(y-ȳ) / Σ(t-t̄)²` with `t` in minutes. `None` when any of those points has
/// no value, or there are fewer than two of them.
pub fn soak_slope(points: &[(f64, Option<f64>)]) -> Option<f64> {
    let used: Vec<(f64, f64)> = points
        .iter()
        .filter(|(t, _)| *t >= SOAK_SLOPE_FROM_S)
        .map(|(t, y)| y.map(|y| (t / 60.0, y)))
        .collect::<Option<_>>()?;
    if used.len() < 2 {
        return None;
    }
    let n = used.len() as f64;
    let t_mean = used.iter().map(|(t, _)| t).sum::<f64>() / n;
    let y_mean = used.iter().map(|(_, y)| y).sum::<f64>() / n;
    let num: f64 = used.iter().map(|(t, y)| (t - t_mean) * (y - y_mean)).sum();
    let den: f64 = used.iter().map(|(t, _)| (t - t_mean).powi(2)).sum();
    (den > 0.0).then(|| num / den)
}

/// The soak's report object. Any sample without a memory reading makes the slope, the raw
/// slope and the end memory `null` (not measurable on this OS).
pub fn soak_json(
    samples: &[SoakSample],
    memory_source: &str,
    flood_panes: usize,
    flood_frames: u64,
) -> Value {
    let readable = samples.iter().all(|s| s.mib.is_some());
    let own: Vec<(f64, Option<f64>)> = samples
        .iter()
        .map(|s| (s.t_s, s.mib.map(|m| m - s.mock_retained_mib)))
        .collect();
    let raw: Vec<(f64, Option<f64>)> = samples.iter().map(|s| (s.t_s, s.mib)).collect();
    let (slope, raw_slope, end) = if readable {
        (
            soak_slope(&own).map(round3),
            soak_slope(&raw).map(round3),
            samples.last().and_then(|s| s.mib),
        )
    } else {
        (None, None, None)
    };
    json!({
        "samples": samples
            .iter()
            .map(|s| json!({ "t_s": s.t_s, "mib": s.mib, "mock_retained_mib": s.mock_retained_mib }))
            .collect::<Vec<_>>(),
        "memory_source": memory_source,
        "samples_n": samples.iter().filter(|s| s.t_s >= SOAK_SLOPE_FROM_S).count(),
        "flood_panes": flood_panes,
        "flood_frames": flood_frames,
        "slope_mib_per_min": slope,
        "raw_slope_mib_per_min": raw_slope,
        "end_mib": end,
    })
}

/// The soak's flood: the lanes flooding and their pushing tasks.
struct Flood {
    mock: keitora_terminal::source::mock::MockSource,
    load: MockLoad,
}

impl Flood {
    /// Open `n` hidden panes beside the shown one and start flooding them.
    async fn start(
        shell: &Entity<FocusShell>,
        n: usize,
        cx: &mut AsyncApp,
    ) -> Result<Flood, String> {
        let mock = shell
            .read_with(cx, |s, _| s.mock().cloned())
            .ok_or("the flood runs on the mock terminals")?;
        let wake = Wake::new(shell, cx);
        ready_pane(shell, &wake, cx, START_TIMEOUT)
            .await
            .ok_or("the shown pane never reached a bare prompt")?;
        let panes = open_load_panes(shell, n, &wake, cx).await?;
        let load = MockLoad::start(&mock, Kind::Flood, lane_sizes(&panes, cx), cx);
        Ok(Flood { mock, load })
    }

    /// The bytes the mock retains for the flooded lanes, in MiB.
    fn retained_mib(&self) -> f64 {
        let bytes: u64 = self
            .load
            .lanes()
            .iter()
            .map(|l| self.mock.stream_offset(l).unwrap_or(0))
            .sum();
        round3(bytes as f64 / 1_048_576.0)
    }
}

/// This process's memory now, in MiB, and the definition it was read with.
fn memory_sample(probe: &mut process_metrics::ProcessProbe) -> (Option<f64>, &'static str) {
    let memory = probe.sample(None).memory;
    (
        memory.map(|(bytes, _)| mib(bytes)),
        process_metrics::memory_source_name(memory),
    )
}

/// The live window with the flood running: a sample every `every` from its start through
/// `seconds`.
async fn soak_window(
    flood: &Flood,
    seconds: f32,
    every: Duration,
    cx: &mut AsyncApp,
) -> (Vec<SoakSample>, &'static str) {
    let ex = cx.background_executor().clone();
    let mut probe = process_metrics::probe();
    let t0 = Instant::now();
    let window = Duration::from_secs_f32(seconds);
    let mut samples = Vec::new();
    let mut source = "unsupported";
    let mut k = 0u32;
    loop {
        let due = every * k;
        if due > window {
            break;
        }
        if let Some(wait) = (t0 + due).checked_duration_since(Instant::now()) {
            ex.timer(wait).await;
        }
        let (mib, src) = memory_sample(&mut probe);
        if mib.is_some() {
            source = src;
        }
        samples.push(SoakSample {
            t_s: due.as_secs_f64(),
            mib,
            mock_retained_mib: flood.retained_mib(),
        });
        k += 1;
    }
    if let Some(wait) = (t0 + window).checked_duration_since(Instant::now()) {
        ex.timer(wait).await;
    }
    (samples, source)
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
    /// When the counters were last zeroed (the live window resets them).
    since: Since,
}

impl Report {
    fn set(&mut self, k: &str, v: Value) {
        self.body.insert(k.to_string(), v);
    }

    fn finish(self, cx: &mut App) {
        let v = finished_body(&self.run, self.body);
        crate::perf::print_and_emit("perf", &v, self.run.out.as_deref(), self.since);
        cx.quit();
    }
}

/// The report's `scenario`: `"home"` on a home, else the Demo world's name.
pub fn report_scenario(run: &PerfRun) -> &str {
    if run.home {
        "home"
    } else {
        &run.scenario
    }
}

/// The finished report: the measured `body` and what the run was. A live run on a home
/// times no tick cost (there is no Demo world to tick), so its `tick_cost` is `null`.
pub fn finished_body(run: &PerfRun, mut body: serde_json::Map<String, Value>) -> Value {
    body.insert("scenario".into(), json!(report_scenario(run)));
    body.insert("view".into(), json!(run.view));
    body.insert("reduced_motion".into(), json!(run.reduced_motion));
    body.insert("tick_ms".into(), json!(run.tick_ms));
    if run.home && !run.startup_only {
        body.insert("tick_cost".into(), Value::Null);
    }
    Value::Object(body)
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
        since: Since::ProcessStart,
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

/// How long a startup run waits after its first frame for the late phases.
const LATE_PHASES_TIMEOUT: Duration = Duration::from_secs(15);
/// How often it checks for them.
const LATE_PHASES_POLL: Duration = Duration::from_millis(20);

/// Whether the late startup phases a run waits for are in: the rail has settled and, on a
/// home (where discovery runs), discovery's first pass is stamped.
fn late_phases_in(settled: bool, home: bool, phases: &Value) -> bool {
    settled && (!home || phases.get("discovery_first_pass_done").is_some())
}

/// Wait, at most [`LATE_PHASES_TIMEOUT`], for [`late_phases_in`]. A run that never gets
/// them still reports, with those phases missing.
async fn wait_for_late_phases(rail: &Entity<RailView>, home: bool, cx: &mut AsyncApp) {
    let ex = cx.background_executor().clone();
    let deadline = Instant::now() + LATE_PHASES_TIMEOUT;
    while Instant::now() < deadline {
        let settled = cx.update(|cx| rail.read(cx).model().read(cx).activity_settled());
        if late_phases_in(settled, home, &startup_phases::json()) {
            return;
        }
        ex.timer(LATE_PHASES_POLL).await;
    }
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
    let props = rail.read(cx).model().read(cx).store().props().to_vec();
    let p = pulses(&props);
    let startup_only = {
        let mut r = report.borrow_mut();
        let Some(r) = r.as_mut() else { return };
        r.set("startup", startup_json(loaded, first));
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
    if let (true, true, Some(shell)) = (startup_only, surfaces, shell.clone()) {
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
        // Activity lands after the first frame: hold the report until the rail has settled
        // (and, on a home, discovery's first pass is stamped), then re-read the phases so
        // the late stamps are reported. `loaded` and `first_frame` keep their own times.
        let home = report.borrow().as_ref().is_some_and(|r| r.run.home);
        cx.spawn(async move |cx| {
            wait_for_late_phases(&rail, home, cx).await;
            cx.update(|cx| {
                if let Some(mut r) = report.borrow_mut().take() {
                    r.set("startup", startup_json(loaded, first));
                    r.finish(cx);
                }
            });
        })
        .detach();
        return;
    }
    let (flood_panes, sample_secs) = report
        .borrow()
        .as_ref()
        .map_or((0, 15), |r| (r.run.flood_panes, r.run.sample_secs));
    cx.spawn(async move |cx| {
        let ex = cx.background_executor().clone();
        // The soak's flood starts before the warm-up, so its panes are open and flooding
        // through the whole window.
        let flood = match (flood_panes, &shell) {
            (0, _) | (_, None) => None,
            (n, Some(shell)) => Some(Flood::start(shell, n, cx).await),
        };
        ex.timer(WARMUP).await;
        let frames = |cx: &mut AsyncApp| cx.update(|cx| frame_counts(&platform_state(cx)));
        let frames_from = frames(cx);
        // The counters cover the live window (and the tick cost after it).
        if let Some(r) = report.borrow_mut().as_mut() {
            r.since = reset_counters();
        }
        let (from, t0) = (counters(), Instant::now());
        let seconds = report
            .borrow()
            .as_ref()
            .map_or(10.0, |r| r.run.seconds.max(0.5));
        let soak = match &flood {
            Some(Ok(f)) => {
                Some(soak_window(f, seconds, Duration::from_secs(sample_secs.max(1)), cx).await)
            }
            _ => {
                ex.timer(Duration::from_secs_f32(seconds)).await;
                None
            }
        };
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
        match (flood, soak) {
            (Some(Ok(f)), Some((samples, source))) => {
                let frames = f.load.stop();
                if let Some(rep) = report.borrow_mut().as_mut() {
                    rep.set("soak", soak_json(&samples, source, flood_panes, frames));
                }
            }
            (Some(Err(e)), _) => {
                if let Some(rep) = report.borrow_mut().as_mut() {
                    rep.set("soak", json!({ "error": e, "flood_panes": flood_panes }));
                }
            }
            _ => {}
        }
        // Only the synthetic ticks move the mock while they are timed; a home has none.
        drop(ticker);
        let home = report.borrow().as_ref().is_some_and(|r| r.run.home);
        let _ = cx.update_window(handle, move |_, window, cx| {
            if !home {
                tick_cost(window, cx, &rail, &mock, &report);
            }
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
        let model = rail.read(cx).model().clone();
        model.update(cx, |m, cx| m.apply(ups, cx));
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

    #[test]
    fn late_phases_wait_for_settle_and_on_a_home_for_discovery() {
        let none = json!({});
        let discovered = json!({ "discovery_first_pass_done": 900.0 });
        // Not settled: never in, whatever is stamped.
        assert!(!late_phases_in(false, false, &discovered));
        assert!(!late_phases_in(false, true, &discovered));
        // Settled with no discovery thread (the Demo world): in.
        assert!(late_phases_in(true, false, &none));
        // Settled on a home: in only once discovery's first pass is stamped.
        assert!(!late_phases_in(true, true, &none));
        assert!(late_phases_in(true, true, &discovered));
    }

    #[test]
    fn memory_json_has_memory_mib_and_source() {
        let m = proc_stats::Memory {
            working_set: 300 * 1024 * 1024,
            private_working_set: 120 * 1024 * 1024,
            private_bytes: 200 * 1024 * 1024,
        };
        // With the Windows counters, memory_mib is their private working set.
        let v = memory_json_of(Some(m), None);
        assert_eq!(v["memory_mib"], json!(120.0));
        assert_eq!(v["memory_mib"], v["private_working_set_mib"]);
        assert_eq!(v["memory_source"], json!("private_working_set"));
        assert_eq!(v["working_set_mib"], json!(300.0));
        assert_eq!(v["private_bytes_mib"], json!(200.0));
        // Without them, the probe's reading and its own source.
        let v = memory_json_of(None, Some((64 * 1024 * 1024, MemorySource::Pss)));
        assert_eq!(v["memory_mib"], json!(64.0));
        assert_eq!(v["memory_source"], json!("pss"));
        assert_eq!(v["private_working_set_mib"], Value::Null);
        // The live sample has both fields on every OS.
        let live = memory_json(proc_stats::memory());
        assert!(live.get("memory_mib").is_some() && live["memory_source"].is_string());
    }

    fn run(home: bool, startup_only: bool) -> PerfRun {
        PerfRun {
            startup_only,
            home,
            seconds: 10.0,
            tick_ms: 250,
            reduced_motion: false,
            scenario: "normal".into(),
            view: "rail",
            all_surfaces: false,
            flood_panes: 0,
            sample_secs: 15,
            out: None,
        }
    }

    #[test]
    fn home_run_reports_tick_cost_null() {
        let mut body = serde_json::Map::new();
        body.insert("live".into(), json!({ "cpu_percent_of_one_core": 1.5 }));
        let v = finished_body(&run(true, false), body.clone());
        assert_eq!(v.get("tick_cost"), Some(&Value::Null));
        assert_eq!(v["live"]["cpu_percent_of_one_core"], json!(1.5));
        // A Demo live run keeps whatever the tick cost measured; neither startup has one.
        body.insert("tick_cost".into(), json!({ "apply": {} }));
        let v = finished_body(&run(false, false), body);
        assert_eq!(v["tick_cost"], json!({ "apply": {} }));
        for home in [true, false] {
            let v = finished_body(&run(home, true), serde_json::Map::new());
            assert!(v.get("tick_cost").is_none(), "{home}");
        }
    }

    #[test]
    fn home_report_scenario_is_home() {
        assert_eq!(report_scenario(&run(true, true)), "home");
        assert_eq!(report_scenario(&run(false, true)), "normal");
        let v = finished_body(&run(true, false), serde_json::Map::new());
        assert_eq!(v["scenario"], json!("home"));
        assert_eq!(v["view"], json!("rail"));
        let v = finished_body(&run(false, false), serde_json::Map::new());
        assert_eq!(v["scenario"], json!("normal"));
    }

    /// A perf run on a home checks for no update: it keeps no state (`Persist::None`), so
    /// it has no updates folder, and it names no `--updater`, so the pick is never the
    /// release channel whatever the build.
    #[test]
    fn perf_run_on_home_makes_no_update_check() {
        use keitora_app::config::Persist;
        use keitora_app::harness::updates::{pick, Pick};
        for line in [
            &["perf", "startup", "--home", "D:/th"][..],
            &["perf", "live", "--view", "rail", "--home", "D:/th"],
            &["perf", "session-start", "--home", "D:/th"],
            &["perf", "resume", "--phase", "boot", "--home", "D:/th"],
        ] {
            let args: Vec<String> = line.iter().map(|s| s.to_string()).collect();
            let o = crate::cli::parse_args(&args).unwrap();
            assert!(o.takes_home(), "{line:?}");
            let config = o.config();
            assert_eq!(config.persist, Persist::None, "{line:?}");
            assert!(!config.persists(), "{line:?}");
            assert_eq!(config.updater, None, "{line:?}");
            for release_build in [false, true] {
                let p = pick(
                    config.updater,
                    config.persists(),
                    release_build,
                    config.update_dry_run,
                );
                assert_ne!(p, Pick::Release, "{line:?}");
            }
        }
    }

    #[test]
    fn memory_mib_null_when_unsupported() {
        let v = memory_json_of(None, None);
        assert_eq!(v["memory_mib"], Value::Null);
        assert_eq!(v["memory_source"], json!("unsupported"));
    }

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

    /// Samples every 15 s through five minutes of `y(t_s)`.
    fn samples(y: impl Fn(f64) -> Option<f64>) -> Vec<(f64, Option<f64>)> {
        (0..=20)
            .map(|k| f64::from(k) * 15.0)
            .map(|t| (t, y(t)))
            .collect()
    }

    #[test]
    fn soak_slope_of_a_known_line_is_its_slope() {
        // 2 MiB a minute from 50 MiB.
        let s = soak_slope(&samples(|t| Some(50.0 + 2.0 * t / 60.0))).unwrap();
        assert!((s - 2.0).abs() < 1e-9, "{s}");
        let s = soak_slope(&samples(|t| Some(80.0 - 0.5 * t / 60.0))).unwrap();
        assert!((s + 0.5).abs() < 1e-9, "{s}");
    }

    #[test]
    fn soak_slope_of_a_constant_is_zero() {
        assert_eq!(soak_slope(&samples(|_| Some(64.0))), Some(0.0));
    }

    #[test]
    fn soak_slope_with_a_null_sample_is_null() {
        let s = soak_slope(&samples(|t| (t != 120.0).then_some(64.0)));
        assert_eq!(s, None);
        // In the report, an unreadable sample anywhere nulls all three derived numbers.
        let mut all: Vec<SoakSample> = samples(|t| Some(60.0 + t / 60.0))
            .into_iter()
            .map(|(t_s, mib)| SoakSample {
                t_s,
                mib,
                mock_retained_mib: 0.0,
            })
            .collect();
        let ok = soak_json(&all, "private_working_set", 1, 9_000);
        assert!(ok["slope_mib_per_min"].is_number());
        assert_eq!(ok["end_mib"], json!(65.0));
        all[0].mib = None;
        let v = soak_json(&all, "unsupported", 1, 9_000);
        for k in ["slope_mib_per_min", "raw_slope_mib_per_min", "end_mib"] {
            assert_eq!(v[k], Value::Null, "{k}");
        }
        assert_eq!(v["memory_source"], json!("unsupported"));
        assert_eq!(v["samples"].as_array().unwrap().len(), 21);
        assert_eq!(v["samples"][0]["mib"], Value::Null);
    }

    #[test]
    fn soak_slope_ignores_the_first_minute() {
        // A steep first minute, then flat: the slope is the flat part's.
        let s = soak_slope(&samples(|t| Some(if t < 60.0 { t } else { 100.0 })));
        assert_eq!(s, Some(0.0));
        // Too few samples past the first minute: no slope.
        assert_eq!(soak_slope(&[(0.0, Some(1.0)), (60.0, Some(2.0))]), None);
        assert_eq!(
            soak_slope(&[(0.0, None), (60.0, Some(2.0)), (75.0, Some(2.0))]),
            Some(0.0)
        );
    }

    #[test]
    fn the_soak_report_subtracts_the_mock_s_retained_bytes() {
        // The process grows exactly as the mock retains: the app's own slope is flat.
        let s: Vec<SoakSample> = samples(|t| Some(60.0 + 3.0 * t / 60.0))
            .into_iter()
            .map(|(t_s, mib)| SoakSample {
                t_s,
                mib,
                mock_retained_mib: 3.0 * t_s / 60.0,
            })
            .collect();
        let v = soak_json(&s, "rss", 1, 9_000);
        assert_eq!(v["slope_mib_per_min"], json!(0.0));
        assert_eq!(v["raw_slope_mib_per_min"], json!(3.0));
        assert_eq!(v["samples_n"], json!(17));
        assert_eq!(v["flood_panes"], json!(1));
        assert_eq!(v["flood_frames"], json!(9_000));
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
    fn from_ticks_counts_100ns_ticks() {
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
