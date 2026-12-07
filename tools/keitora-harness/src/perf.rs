//! `perf drag`: frame times during a scripted group drag, in a shown window.
//!
//! Two measurements over the same pointer path (one group header dragged up and down the
//! visible list, inside the auto-scroll bands, so the line moves but nothing scrolls):
//!
//! - **Frame deltas:** one synthetic pointer move per frame, from an `on_next_frame`
//!   callback, timing the gap between callbacks. That is the presented frame rate, so
//!   it is bounded below by the display's refresh interval.
//! - **Draw cost:** the same moves, each followed by a synchronous `window.draw` timed on
//!   its own (layout, prepaint and paint into a scene; no present). That is the CPU work
//!   one drag frame costs.
//! - **Drop:** each phase ends with a release while the drag is active, so the rail's
//!   `on_drop` runs (wherever the sweep ended, often a slot that moves nothing). Then one
//!   more drag moves a group whose header is on screen to the top and drops it there
//!   (closing the other groups first when one open group fills the view): a real move, with the optimistic order and the save. Each release plus the frame
//!   after it is timed, and whether the move left an order to save is reported.
//!
//! The report goes to stdout (and, with `--perf-out`, as JSON to that file), then the
//! app quits.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, App, AppContext, Entity, Modifiers, MouseButton, MouseUpEvent, PlatformInput,
    Window,
};

use keitora_app::harness::rail::drop::{slot_target_y, VSpan};
use keitora_probe::scrub::{write_public_json, Scrubber};
use keitora_probe::typing::percentile;
use serde_json::{json, Value};

use keitora_app::harness::drag::{AUTOSCROLL_ZONE, NUDGE};
use keitora_app::harness::rail::menus::ProjectMenuItem;

use crate::live_perf::stats_json;
use crate::scripted::{drag_to, lift};
use crate::stats::ms_f64;
use keitora_app::boot::{Scenario, ScenarioCtx};
use keitora_app::harness::model::AppModel;
use keitora_app::harness::rail::RailView;

/// Frames measured per phase.
pub const FRAMES: usize = 300;

/// Summary of a set of frame times.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameStats {
    pub count: usize,
    pub mean: Duration,
    pub p50: Duration,
    pub p95: Duration,
    pub p99: Duration,
    pub max: Duration,
    /// Frames longer than `budget`.
    pub over: usize,
}

/// Percentiles (nearest rank) and the count over `budget`; `None` for no samples.
pub fn frame_stats(samples: &[Duration], budget: Duration) -> Option<FrameStats> {
    if samples.is_empty() {
        return None;
    }
    let mut s = samples.to_vec();
    s.sort();
    let rank = |p: f64| percentile(&s, p);
    let total: Duration = s.iter().sum();
    Some(FrameStats {
        count: s.len(),
        mean: total / s.len() as u32,
        p50: rank(50.0),
        p95: rank(95.0),
        p99: rank(99.0),
        max: s[s.len() - 1],
        over: s.iter().filter(|d| **d > budget).count(),
    })
}

fn ms_text(d: Duration) -> String {
    format!("{:.2}", keitora_probe::duration_ms(d))
}

/// The window's refresh interval, and whether it is a guess: when GPUI doesn't know
/// it, a 60 Hz interval stands in so the frame budgets still mean something, and the
/// report marks it estimated so it is never taken for the display's.
pub fn refresh_interval(window: &Window, cx: &App) -> (Duration, bool) {
    match window.refresh_interval(cx) {
        Some(d) => (d, false),
        None => (Duration::from_micros(16_667), true),
    }
}

/// When a run's counters were last zeroed: a report's `counters.since`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Since {
    /// Never reset: the counters cover the whole process, boot and load included.
    ProcessStart,
    /// Reset when the run's measured window opened.
    WindowStart,
}

impl Since {
    pub fn name(self) -> &'static str {
        match self {
            Since::ProcessStart => "process_start",
            Since::WindowStart => "window_start",
        }
    }
}

/// Zero the counters as a run's measured window opens; its report then says
/// [`Since::WindowStart`].
pub fn reset_counters() -> Since {
    keitora_app::harness::counters::reset();
    Since::WindowStart
}

/// Add what every report carries beside its own numbers: `counters` (the registry now,
/// zeroed at `since`), `process` (this process, and the private server `server_pid` when the
/// run has one, else `null`) and the top-level `memory_source` this process's memory is
/// read with.
pub fn add_probe_objects(value: &mut Value, since: Since, server_pid: Option<u32>) {
    use keitora_app::harness::process_metrics::probe;
    let counters = keitora_app::harness::counters::probe_json(since.name());
    let mut p = probe();
    let me = p.sample(None);
    let server = server_pid.map(|pid| p.sample(Some(pid)));
    insert_probe_objects(value, counters, &me, server.as_ref());
}

/// [`add_probe_objects`] of given samples.
fn insert_probe_objects(
    value: &mut Value,
    counters: Value,
    me: &keitora_app::harness::process_metrics::ProcessMetrics,
    server: Option<&keitora_app::harness::process_metrics::ProcessMetrics>,
) {
    use keitora_app::harness::process_metrics::{memory_source_name, process_json};
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    obj.insert("counters".into(), counters);
    obj.insert(
        "process".into(),
        json!({ "self": process_json(me), "server": server.map(process_json) }),
    );
    obj.insert("memory_source".into(), json!(memory_source_name(me.memory)));
}

/// Print `report` under `keitora-harness: {label}` and, with an `out` path, write it there
/// through [`emit_report`].
pub fn print_and_emit(label: &str, report: &Value, out: Option<&Path>, since: Since) {
    let text = serde_json::to_string_pretty(report).unwrap_or_default();
    println!("keitora-harness: {label}\n{text}");
    if let Some(path) = out {
        emit_report(path, report, since);
    }
}

/// Write a perf run's JSON report to `path`, scrubbed of the working directory, the
/// username and the machine name, through the same boundary as every public report.
/// Its `env` gets the GPUI platform's patches and vsync mode (`platform_frames`), and it
/// gets the counters (zeroed at `since`), the process metrics and the memory source.
pub fn emit_report(path: &Path, value: &Value, since: Since) {
    let root = std::env::current_dir().unwrap_or_default();
    let mut value = value.clone();
    crate::platform_frames::add_env(&mut value);
    add_probe_objects(&mut value, since, None);
    if let Err(e) = write_public_json(path, &value, &Scrubber::for_process(&root)) {
        eprintln!("keitora-harness: could not write the perf report: {e}");
    }
}

/// What a drag run measured, as its `--perf-out` report.
pub fn drag_report(
    groups: usize,
    (refresh, estimated): (Duration, bool),
    deltas: Option<FrameStats>,
    draws: Option<FrameStats>,
    drops: &[Duration],
    moved: Option<(Duration, bool)>,
) -> Value {
    json!({
        "groups": groups,
        "refresh_interval_ms": ms_f64(refresh),
        "refresh_interval_estimated": estimated,
        "frame_deltas": stats_json(deltas),
        "draw": stats_json(draws),
        "drop_in_place_ms": drops.iter().map(|d| ms_f64(*d)).collect::<Vec<_>>(),
        "drop_to_top_ms": moved.map(|(took, _)| ms_f64(took)),
        "order_saved": moved.map(|(_, saved)| saved),
    })
}

pub fn describe(label: &str, st: &FrameStats, budget: Duration) -> String {
    format!(
        "{label}: n={} mean={}ms p50={}ms p95={}ms p99={}ms max={}ms over {}ms: {}",
        st.count,
        ms_text(st.mean),
        ms_text(st.p50),
        ms_text(st.p95),
        ms_text(st.p99),
        ms_text(st.max),
        ms_text(budget),
        st.over
    )
}

/// Pointer ys sweeping between `top` and `bottom` and back, `n` of them, in steps of
/// `step` px.
pub fn sweep(top: f32, bottom: f32, step: f32, n: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(n);
    let (mut y, mut dir) = (top, 1.0f32);
    for _ in 0..n {
        out.push(y);
        let next = y + dir * step;
        if next > bottom || next < top {
            dir = -dir;
        }
        y += dir * step;
    }
    out
}

/// Release a scripted drag where the pointer is. The mouse-up lands while the drag is
/// active, so GPUI runs the rail's `on_drop` (the drop and the order save). Returns the
/// time the release and the frame after it took.
pub fn drop_here(window: &mut Window, cx: &mut App) -> Duration {
    let at = window.mouse_position();
    let t = Instant::now();
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
        cx,
    );
    window.draw(cx).clear(cx);
    let took = t.elapsed();
    // Nothing should be left, but never leave a drag hanging.
    if cx.has_active_drag() {
        cx.stop_active_drag(window);
    }
    took
}

/// A drop that really moves something on screen: the first group after the first whose
/// header's middle is in `view` (so it can be pressed), released with the copy's centre
/// on the top slot. Returns the group's index and the pointer y to release at.
pub fn drop_plan(heads: &[VSpan], view: VSpan) -> Option<(usize, f32)> {
    let y = slot_target_y(heads, 0)? + NUDGE;
    let from = heads
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, h)| (view.top..view.bottom).contains(&h.mid()))?
        .0;
    (y > view.top && y < view.bottom).then_some((from, y))
}

/// Lift a group whose header is on screen, move it to the top and drop it. Returns the
/// release's time and whether it left an order to save; `None` when no such drop fits.
fn move_drop(
    window: &mut Window,
    cx: &mut App,
    rail: &Entity<RailView>,
) -> Option<(Duration, bool)> {
    let plan = |cx: &App| {
        let r = rail.read(cx);
        drop_plan(&r.model().read(cx).store().layout().heads, r.list_view()?)
    };
    let (from, y) = match plan(cx) {
        Some(p) => p,
        None => {
            // One open group fills the view (`large`): close all but the second, so
            // several headers are on screen, and lay the list out again.
            let second = rail
                .read(cx)
                .model()
                .read(cx)
                .store()
                .keys()
                .nth(1)?
                .to_string();
            rail.update(cx, |r, cx| {
                r.pick_project_item(&second, ProjectMenuItem::CollapseOthers, cx)
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            plan(cx)?
        }
    };

    if !lift(window, cx, rail, from) {
        return None;
    }
    drag_to(window, cx, y);
    window.draw(cx).clear(cx);
    let took = drop_here(window, cx);
    Some((
        took,
        rail.read(cx).model().read(cx).store().ui.order.is_some(),
    ))
}

/// The first header after the first one that lies wholly in the visible list (else the
/// first): the group the run drags.
pub fn visible_head(heads: &[VSpan], view: VSpan) -> usize {
    heads
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, h)| h.top >= view.top && h.bottom <= view.bottom)
        .map_or(0, |(i, _)| i)
}

struct Run {
    rail: Entity<RailView>,
    index: usize,
    path: Vec<f32>,
    step: usize,
    last: Option<Instant>,
    deltas: Vec<Duration>,
    out: Option<PathBuf>,
}

/// The pointer's sweep: the visible list, clear of the auto-scroll bands.
fn path_for(rail: &Entity<RailView>, cx: &App) -> Option<Vec<f32>> {
    let view = rail.read(cx).list_view()?;
    let pad = AUTOSCROLL_ZONE + 8.0;
    (view.bottom - view.top > 2.0 * pad + 20.0)
        .then(|| sweep(view.top + pad, view.bottom - pad, 7.0, FRAMES))
}

fn frame(run: Rc<RefCell<Run>>, window: &mut Window, cx: &mut App) {
    let now = Instant::now();
    let y = {
        let mut r = run.borrow_mut();
        if let Some(last) = r.last {
            r.deltas.push(now - last);
        }
        r.last = Some(now);
        let y = r.path.get(r.step).copied();
        r.step += 1;
        y
    };
    match y {
        Some(y) => {
            drag_to(window, cx, y);
            let next = run.clone();
            window.on_next_frame(move |w, cx| frame(next, w, cx));
        }
        None => finish(run, window, cx),
    }
}

/// Phase two (draw cost) and the report.
fn finish(run: Rc<RefCell<Run>>, window: &mut Window, cx: &mut App) {
    let (rail, index, path, deltas, out) = {
        let r = run.borrow();
        (
            r.rail.clone(),
            r.index,
            r.path.clone(),
            r.deltas.clone(),
            r.out.clone(),
        )
    };
    let mut drops = vec![drop_here(window, cx)];
    window.draw(cx).clear(cx);
    let mut draws = Vec::with_capacity(path.len());
    if lift(window, cx, &rail, index) {
        for y in &path {
            drag_to(window, cx, *y);
            let t = Instant::now();
            window.draw(cx).clear(cx);
            draws.push(t.elapsed());
        }
        drops.push(drop_here(window, cx));
    }
    window.draw(cx).clear(cx);
    let moved = move_drop(window, cx, &rail);
    let refresh = refresh_interval(window, cx);
    let budget = refresh.0;
    let groups = rail.read(cx).model().read(cx).store().props().len();
    println!(
        "keitora-harness: drag perf over {groups} groups, refresh interval {}ms",
        ms_text(budget)
    );
    let delta_stats = frame_stats(&deltas, budget + budget / 2);
    let draw_stats = frame_stats(&draws, budget);
    match &delta_stats {
        Some(st) => println!("{}", describe("  frame deltas", st, budget + budget / 2)),
        None => println!("  frame deltas: no frames"),
    }
    match &draw_stats {
        Some(st) => println!("{}", describe("  draw cost   ", st, budget)),
        None => println!("  draw cost: the drag did not start"),
    }
    let drop_text: Vec<String> = drops.iter().map(|d| format!("{}ms", ms_text(*d))).collect();
    println!(
        "  drop in place (release + frame): {}",
        drop_text.join(", ")
    );
    match moved {
        Some((took, saved)) => println!(
            "  drop to the top (release + frame): {}ms, order saved: {saved}",
            ms_text(took)
        ),
        None => println!("  drop to the top: no group header on screen to move"),
    }
    if let Some(path) = out {
        let report = drag_report(groups, refresh, delta_stats, draw_stats, &drops, moved);
        emit_report(&path, &report, Since::ProcessStart);
    }
    cx.quit();
}

/// Start the scripted drag once the rail has loaded.
/// `perf drag`: a scripted drag in the rail, its report to `out` too.
#[derive(Clone, Debug, Default)]
pub struct DragRun {
    pub out: Option<PathBuf>,
}

impl Scenario for DragRun {
    fn unthrottled(&self) -> bool {
        true
    }

    fn init(&self, cx: &mut App) {
        crate::platform_frames::record(cx);
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        let (handle, rail, out) = (ctx.window, ctx.rail, self.out.clone());
        AppModel::when_loaded(&ctx.model, cx, move |cx| start(handle, rail, out, cx));
    }
}

pub fn start(handle: AnyWindowHandle, rail: Entity<RailView>, out: Option<PathBuf>, cx: &mut App) {
    cx.spawn(async move |cx| {
        // Let the window show and settle into its first frames.
        cx.background_executor()
            .timer(Duration::from_millis(700))
            .await;
        let _ = cx.update_window(handle, move |_, window, cx| {
            let Some(path) = path_for(&rail, cx) else {
                eprintln!("keitora-harness: perf drag needs a taller window");
                cx.quit();
                return;
            };
            let index = match rail.read(cx).list_view() {
                Some(view) => {
                    visible_head(&rail.read(cx).model().read(cx).store().layout().heads, view)
                }
                None => 0,
            };
            if !lift(window, cx, &rail, index) {
                eprintln!("keitora-harness: perf drag could not start a drag");
                cx.quit();
                return;
            }
            let run = Rc::new(RefCell::new(Run {
                rail,
                index,
                path,
                step: 0,
                last: None,
                deltas: Vec::with_capacity(FRAMES),
                out,
            }));
            window.on_next_frame(move |w, cx| frame(run, w, cx));
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn stats_rank_by_nearest_rank() {
        let s: Vec<Duration> = (1..=100).map(d).collect();
        let st = frame_stats(&s, d(90)).unwrap();
        assert_eq!(st.count, 100);
        assert_eq!(st.p50, d(50));
        assert_eq!(st.p95, d(95));
        assert_eq!(st.p99, d(99));
        assert_eq!(st.max, d(100));
        assert_eq!(st.over, 10);
        assert_eq!(st.mean, Duration::from_micros(50_500));
    }

    #[test]
    fn stats_of_one_sample_and_none() {
        let st = frame_stats(&[d(7)], d(16)).unwrap();
        assert_eq!((st.p50, st.p99, st.max, st.over), (d(7), d(7), d(7), 0));
        assert!(frame_stats(&[], d(16)).is_none());
    }

    #[test]
    fn the_sweep_bounces_between_its_ends() {
        assert_eq!(
            sweep(0.0, 20.0, 10.0, 6),
            vec![0.0, 10.0, 20.0, 10.0, 0.0, 10.0]
        );
        assert!(sweep(0.0, 100.0, 7.0, 300)
            .iter()
            .all(|y| (0.0..=100.0).contains(y)));
    }

    #[test]
    fn the_run_drags_the_first_header_on_screen_after_the_first() {
        let heads = [
            VSpan::new(10.0, 50.0),
            VSpan::new(900.0, 940.0),
            VSpan::new(960.0, 1000.0),
        ];
        assert_eq!(visible_head(&heads, VSpan::new(0.0, 1200.0)), 1);
        assert_eq!(visible_head(&heads, VSpan::new(0.0, 950.0)), 1);
        assert_eq!(visible_head(&heads, VSpan::new(0.0, 920.0)), 0);
    }

    #[test]
    fn the_move_drop_takes_the_first_pressable_header_to_the_top() {
        let heads = [
            VSpan::new(10.0, 50.0),
            VSpan::new(800.0, 840.0),
            VSpan::new(900.0, 940.0),
        ];
        // The second header's middle is on screen even though its bottom is not.
        assert_eq!(
            drop_plan(&heads, VSpan::new(0.0, 830.0)),
            Some((1, 10.0 + NUDGE))
        );
        // Its middle off screen: the next one that is.
        assert_eq!(
            drop_plan(&heads, VSpan::new(0.0, 1000.0)),
            Some((1, 10.0 + NUDGE))
        );
        assert_eq!(drop_plan(&heads, VSpan::new(0.0, 815.0)), None);
        // The top slot must be on screen too, and one group can't move.
        assert_eq!(drop_plan(&heads, VSpan::new(20.0, 1000.0)), None);
        assert_eq!(drop_plan(&heads[..1], VSpan::new(0.0, 1000.0)), None);
    }

    #[test]
    fn the_json_report_names_its_fields_like_the_other_runs() {
        let st = frame_stats(&[d(2), d(4)], d(3));
        let r = drag_report(
            12,
            (Duration::from_micros(4_167), false),
            st,
            None,
            &[d(2)],
            Some((d(3), true)),
        );
        assert_eq!(r["groups"], json!(12));
        assert_eq!(r["refresh_interval_ms"], json!(4.167));
        assert_eq!(r["refresh_interval_estimated"], json!(false));
        assert_eq!(r["frame_deltas"]["n"], json!(2));
        assert_eq!(r["frame_deltas"]["p50_ms"], json!(2.0));
        assert_eq!(r["frame_deltas"]["p95_ms"], json!(4.0));
        // No draws: no stats, so the harness's `draw.n` check fails the run.
        assert_eq!(r["draw"], Value::Null);
        assert_eq!(r["drop_in_place_ms"], json!([2.0]));
        assert_eq!(r["drop_to_top_ms"], json!(3.0));
        assert_eq!(r["order_saved"], json!(true));
    }

    #[test]
    fn a_guessed_refresh_interval_is_marked_estimated() {
        let r = drag_report(
            1,
            (Duration::from_micros(16_667), true),
            None,
            None,
            &[],
            None,
        );
        assert_eq!(r["refresh_interval_estimated"], json!(true));
    }

    #[test]
    fn emit_report_adds_counters_process_and_memory_source() {
        let dir = std::env::temp_dir().join(format!("keitora-emit-probe-{}", std::process::id()));
        let path = dir.join("r.json");
        emit_report(
            &path,
            &json!({ "startup": { "first_frame_ms": 1.0 } }),
            Since::WindowStart,
        );
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let v: Value = serde_json::from_str(&text).unwrap();
        // The run's own numbers stay where they were.
        assert_eq!(v["startup"]["first_frame_ms"], json!(1.0));
        assert_eq!(v["counters"]["enabled"], json!(true), "{v}");
        assert_eq!(v["counters"]["since"], json!("window_start"));
        assert!(v["counters"]["hist"]["pump_visible_us"].is_object(), "{v}");
        assert!(v["process"]["self"].is_object(), "{v}");
        assert!(v["process"]["server"].is_null(), "{v}");
        assert!(v["memory_source"].is_string(), "{v}");
    }

    #[test]
    fn probe_objects_name_the_memory_source_or_say_unsupported() {
        use keitora_app::harness::process_metrics::{MemorySource, ProcessMetrics};
        let mut me = ProcessMetrics::unsupported();
        let mut v = json!({});
        insert_probe_objects(&mut v, json!({ "enabled": false }), &me, None);
        assert_eq!(v["memory_source"], json!("unsupported"));
        assert_eq!(v["process"]["self"]["memory_mib"], Value::Null);
        assert_eq!(v["counters"], json!({ "enabled": false }));
        me.memory = Some((2 * 1024 * 1024, MemorySource::Pss));
        let server = ProcessMetrics::unsupported();
        insert_probe_objects(&mut v, json!({}), &me, Some(&server));
        assert_eq!(v["memory_source"], json!("pss"));
        assert_eq!(v["process"]["self"]["memory_mib"], json!(2.0));
        assert!(v["process"]["server"].is_object());
    }

    #[test]
    fn emit_report_scrubs_the_working_directory_and_ends_with_a_newline() {
        let cwd = std::env::current_dir().unwrap();
        let dir = std::env::temp_dir().join(format!("keitora-emit-{}", std::process::id()));
        let path = dir.join("nested").join("r.json");
        let here = cwd.join("target").to_string_lossy().into_owned();
        emit_report(&path, &json!({ "log": here }), Since::ProcessStart);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.ends_with("}\n"), "{text:?}");
        let v: Value = serde_json::from_str(&text).unwrap();
        let log = v["log"].as_str().unwrap();
        assert!(log.starts_with("<run-root>"), "{log}");
        // The platform's identity is always recorded (null when unknown).
        assert!(v["env"].get("vsync").is_some(), "{v}");
        assert!(v["env"].get("gpui_patches").is_some(), "{v}");
    }

    #[test]
    fn describe_prints_milliseconds() {
        let st = frame_stats(&[d(2), d(4)], d(3)).unwrap();
        assert_eq!(
            describe("x", &st, d(3)),
            "x: n=2 mean=3.00ms p50=2.00ms p95=4.00ms p99=4.00ms max=4.00ms over 3.00ms: 1"
        );
    }
}
