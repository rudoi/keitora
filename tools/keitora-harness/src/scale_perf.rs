//! The scale world's perf runs, for a `--features perf` build:
//!
//! - **`perf switch`** ([`SwitchRun`]): lanes selected from the rail (the click handler's
//!   own `RailView::select_lane`), each switch timed from the click to the target pane's
//!   first painted frame and to that frame's `Present` ([`SwitchProbe`]). `--mode warm`
//!   cycles four lanes whose panes are all held; `--mode cold` cycles eight through the four
//!   pane slots, so every switch opens a pane.
//! - **`perf rail-scroll`** ([`RailScrollRun`]): the rail's scroll offset stepped 32 px per
//!   frame from the top to the bottom and back (the offset a wheel sets), each step's
//!   synchronous draw and group renders timed.
//! - **`perf resize`** ([`ResizeRun`]): the window cycled through five sizes, with the mock's
//!   load panes redrawing, each resize timed to its bounds change and its draw.
//!
//! Every wait is bounded; the report goes through [`crate::perf::emit_report`].

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use futures::FutureExt as _;
use gpui_kit::{point, px, size, AnyWindowHandle, App, AppContext, AsyncApp, Entity, Window};
use keitora_terminal::source::mock::MockCall;
use serde_json::{json, Map, Value};

use crate::cli::{value_name, SwitchMode};
use crate::drive::lane_sizes;
use crate::live_perf::stats_json;
use crate::mock_load::{Kind, MockLoad};
use crate::perf::{frame_stats, print_and_emit, refresh_interval, reset_counters, Since};
use crate::stats::ms_f64;
use keitora_app::boot::{Scenario, ScenarioCtx};
use keitora_app::harness::counters::group_renders;
use keitora_app::harness::focus::pane::PaneObserver;
use keitora_app::harness::focus::probe::{
    eligible_lanes, open_load_panes, ready_pane, wait_for, SwitchProbe, Wake, START_TIMEOUT,
    SWITCH_TIMEOUT,
};
use keitora_app::harness::focus::FocusShell;
use keitora_app::harness::model::AppModel;
use keitora_app::harness::rail::RailView;

/// Set when a run could not do its job; the process exits non-zero.
static FAILED: AtomicBool = AtomicBool::new(false);

fn failed() -> i32 {
    i32::from(FAILED.load(Ordering::SeqCst))
}

/// The lanes a warm switch cycles: the shown one and three held beside it (the pane cap).
pub const WARM_LANES: usize = 4;
/// The lanes a cold switch cycles: twice the pane cap, so each was evicted since its visit.
pub const COLD_LANES: usize = 8;
/// The pause before each switch, so the last one's frames are done.
const SWITCH_SETTLE: Duration = Duration::from_millis(150);

/// A lane as `(project, worktree)`.
type Lane = (String, String);

fn key(l: &Lane) -> String {
    format!("{}/{}", l.0, l.1)
}

/// The lanes a switch run cycles, in order: warm, the first three other lanes (the ones a
/// warm run holds panes for) and then the shown one; cold, the first eight other lanes.
/// `others` are the eligible lanes in rail order, the shown one left out.
pub fn switch_cycle(mode: SwitchMode, shown: &Lane, others: &[Lane]) -> Vec<Lane> {
    match mode {
        SwitchMode::Warm => others
            .iter()
            .take(WARM_LANES - 1)
            .cloned()
            .chain(std::iter::once(shown.clone()))
            .collect(),
        SwitchMode::Cold => others.iter().take(COLD_LANES).cloned().collect(),
    }
}

/// The run's `switches` targets: the cycle, repeated.
pub fn switch_targets(cycle: &[Lane], switches: usize) -> Vec<Lane> {
    cycle.iter().cycle().take(switches).cloned().collect()
}

/// How many of `targets` open a pane, from panes `held` (least recently shown first, the
/// shown one last) under a cap of `cap` panes that evicts the least recently shown.
#[cfg(test)]
pub fn cold_opens_expected(held: &[String], targets: &[Lane], cap: usize) -> usize {
    let mut held: Vec<String> = held.to_vec();
    let mut opens = 0;
    for t in targets {
        let k = key(t);
        if let Some(i) = held.iter().position(|h| *h == k) {
            held.remove(i);
        } else {
            opens += 1;
            while held.len() >= cap {
                held.remove(0);
            }
        }
        held.push(k);
    }
    opens
}

/// A scale run: what it measures (`kind`) and what every one carries, the scenario and
/// tick its report names and where the report goes.
#[derive(Clone, Debug)]
pub struct ScaleRun<K> {
    pub kind: K,
    pub scenario: String,
    pub tick_ms: u64,
    pub out: Option<PathBuf>,
}

/// What a scale run measures: how it starts once the window is up.
pub trait ScaleKind: Clone + Sized + 'static {
    fn start(run: &ScaleRun<Self>, ctx: ScenarioCtx, cx: &mut App);
}

impl<K: ScaleKind> Scenario for ScaleRun<K> {
    fn unthrottled(&self) -> bool {
        true
    }

    fn init(&self, cx: &mut App) {
        crate::platform_frames::record(cx);
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        K::start(self, ctx, cx);
    }

    fn exit_code(&self) -> i32 {
        failed()
    }
}

/// A scale run over the focus view: it measures the shell, then reports and quits.
trait FocusMeasure: ScaleKind {
    /// The run's name in `perf <verb>`.
    const VERB: &'static str;

    async fn measure(
        run: &ScaleRun<Self>,
        handle: AnyWindowHandle,
        shell: &Entity<FocusShell>,
        cx: &mut AsyncApp,
    ) -> Map<String, Value>;
}

/// Start a focus run: measure, head the report with the run's facts, then [`finish`].
fn start_focus<K: FocusMeasure>(run: &ScaleRun<K>, ctx: ScenarioCtx, cx: &mut App) {
    let Some(shell) = ctx.shell else {
        eprintln!("keitora-harness: perf {} needs the focus view", K::VERB);
        FAILED.store(true, Ordering::SeqCst);
        cx.quit();
        return;
    };
    let (run, handle, reduced) = (run.clone(), ctx.window, ctx.reduced_motion);
    cx.spawn(async move |cx| {
        let mut report = K::measure(&run, handle, &shell, cx).await;
        report.insert("scenario".into(), json!(run.scenario));
        report.insert("view".into(), json!("focus"));
        report.insert("tick_ms".into(), json!(run.tick_ms));
        report.insert("reduced_motion".into(), json!(reduced));
        finish(Some(&shell), report, &run.out, cx);
    })
    .detach();
}

/// `perf switch`.
#[derive(Clone, Copy, Debug)]
pub struct Switch {
    pub mode: SwitchMode,
    pub switches: usize,
}

pub type SwitchRun = ScaleRun<Switch>;

impl ScaleKind for Switch {
    fn start(run: &SwitchRun, ctx: ScenarioCtx, cx: &mut App) {
        start_focus(run, ctx, cx);
    }
}

/// The rail's group facts every report carries: groups, open groups and the lanes shown.
fn rail_facts(rail: &Entity<RailView>, cx: &App) -> Map<String, Value> {
    let props = rail.read(cx).model().read(cx).store().props();
    let mut m = Map::new();
    m.insert("groups".into(), json!(props.len()));
    m.insert(
        "expanded_groups".into(),
        json!(props.iter().filter(|p| p.expanded).count()),
    );
    m.insert(
        "lanes_shown".into(),
        json!(props
            .iter()
            .filter(|p| p.expanded)
            .map(|p| p.group.lanes.len())
            .sum::<usize>()),
    );
    m
}

/// The window's refresh interval, from a task.
fn refresh(handle: AnyWindowHandle, cx: &mut AsyncApp) -> (Duration, bool) {
    cx.update_window(handle, |_, window, cx| refresh_interval(window, cx))
        .unwrap_or((Duration::from_micros(16_667), true))
}

/// Write the report (counters since `report["since"]`), close the panes and quit.
fn finish(
    shell: Option<&Entity<FocusShell>>,
    mut report: Map<String, Value>,
    out: &Option<PathBuf>,
    cx: &mut AsyncApp,
) {
    let since = match report.remove("since") {
        Some(Value::Bool(true)) => Since::WindowStart,
        _ => Since::ProcessStart,
    };
    if report.contains_key("error") {
        FAILED.store(true, Ordering::SeqCst);
    }
    print_and_emit("perf", &Value::Object(report), out.as_deref(), since);
    if let Some(shell) = shell {
        shell.update(cx, |s, cx| s.shutdown(cx));
    }
    cx.update(|cx| cx.quit());
}

impl FocusMeasure for Switch {
    const VERB: &'static str = "switch";

    async fn measure(
        run: &SwitchRun,
        handle: AnyWindowHandle,
        shell: &Entity<FocusShell>,
        cx: &mut AsyncApp,
    ) -> Map<String, Value> {
        let Switch { mode, switches } = run.kind;
        let mut report = Map::new();
        report.insert("mode".into(), json!(value_name(mode)));
        let rail = shell.read_with(cx, |s, _| s.rail().clone());
        report.extend(rail.read_with(cx, |_, cx| rail_facts(&rail, cx)));
        let wake = Wake::new(shell, cx);
        if ready_pane(shell, &wake, cx, START_TIMEOUT).await.is_none() {
            report.insert(
                "error".into(),
                json!("the shown pane never reached a bare prompt"),
            );
            return report;
        }
        let Some(shown) = shell.read_with(cx, |s, _| {
            s.target()
                .lane
                .as_ref()
                .map(|l| (l.project.clone(), l.worktree.clone()))
        }) else {
            report.insert("error".into(), json!("no lane is shown"));
            return report;
        };
        let others = eligible_lanes(shell, cx);
        if mode == SwitchMode::Warm {
            if let Err(e) = open_load_panes(shell, WARM_LANES - 1, &wake, cx).await {
                report.insert(
                    "error".into(),
                    json!(format!("holding the warm panes: {e}")),
                );
                return report;
            }
        }
        let cycle = switch_cycle(mode, &shown, &others);
        let want = match mode {
            SwitchMode::Warm => WARM_LANES,
            SwitchMode::Cold => COLD_LANES,
        };
        if cycle.len() < want {
            report.insert(
                "error".into(),
                json!(format!(
                    "only {} lanes to cycle, {want} wanted",
                    cycle.len()
                )),
            );
            return report;
        }
        let targets = switch_targets(&cycle, switches);
        let probe = Rc::new(SwitchProbe::default());
        let hooked: Rc<dyn PaneObserver> = probe.clone();
        shell.update(cx, |s, cx| s.observe_panes(hooked, cx));
        report.insert(
            "since".into(),
            json!(reset_counters() == Since::WindowStart),
        );
        let (mut painted, mut presented) = (Vec::new(), Vec::new());
        let (mut cold_opens, mut timeouts) = (0usize, 0usize);
        let exec = cx.background_executor().clone();
        for target in &targets {
            exec.timer(SWITCH_SETTLE).await;
            let want = key(target);
            let held = shell.read_with(cx, |s, _| s.lanes().contains(&want));
            if !held {
                cold_opens += 1;
            }
            // Stamp 1, right before the click handler's body.
            probe.arm(Instant::now(), held);
            let model = rail.read_with(cx, |r, _| r.model().clone());
            model.update(cx, |m, cx| m.select_lane(&target.0, &target.1, cx));
            let done = wait_for(cx, &wake, SWITCH_TIMEOUT, |cx| {
                let shown = shell.read_with(cx, |s, _| {
                    s.target().lane.as_ref().is_some_and(|l| l.key == want)
                });
                shown && probe.sample().is_some()
            })
            .await;
            match probe.sample() {
                Some(s) if done => {
                    painted.push(s.to_painted);
                    presented.extend(s.to_presented);
                }
                _ => timeouts += 1,
            }
            probe.disarm();
        }
        let (budget, estimated) = refresh(handle, cx);
        report.insert("switches".into(), json!(targets.len()));
        report.insert("cold_opens".into(), json!(cold_opens));
        report.insert("refresh_interval_ms".into(), json!(ms_f64(budget)));
        report.insert("refresh_interval_estimated".into(), json!(estimated));
        report.insert(
            "switch".into(),
            json!({
                "timeouts": timeouts,
                "to_painted": stats_json(frame_stats(&painted, budget)),
                "to_presented": stats_json(frame_stats(&presented, budget)),
            }),
        );
        report
    }
}

// ── Rail scroll ──────────────────────────────────────────────────────────────

/// How far the rail scrolls per frame, in px.
pub const SCROLL_STEP: f32 = 32.0;
/// The most frames a rail scroll takes.
pub const MAX_SCROLL_STEPS: usize = 400;
/// Settling time between the loaded rail and the scroll.
const SCROLL_SETTLE: Duration = Duration::from_millis(700);

/// The scroll offsets (px down from the top) a rail scroll steps through: `step` at a time
/// to `max` and back to 0, at most `cap` of them. Empty when nothing scrolls.
pub fn scroll_plan(max: f32, step: f32, cap: usize) -> Vec<f32> {
    if max <= 0.0 || step <= 0.0 {
        return Vec::new();
    }
    let mut plan = Vec::new();
    let mut y = 0.0f32;
    while y < max {
        y = (y + step).min(max);
        plan.push(y);
    }
    while y > 0.0 {
        y = (y - step).max(0.0);
        plan.push(y);
    }
    plan.truncate(cap);
    plan
}

/// `perf rail-scroll`.
#[derive(Clone, Copy, Debug)]
pub struct RailScroll;

pub type RailScrollRun = ScaleRun<RailScroll>;

impl ScaleKind for RailScroll {
    fn start(run: &RailScrollRun, ctx: ScenarioCtx, cx: &mut App) {
        let (handle, rail, reduced) = (ctx.window, ctx.rail, ctx.reduced_motion);
        let run = run.clone();
        AppModel::when_settled(&ctx.model, cx, move |cx| {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(SCROLL_SETTLE).await;
                let _ = cx.update_window(handle, move |_, window, cx| {
                    let max = rail.read(cx).scroll_handle().max_offset().y;
                    let plan = scroll_plan(f32::from(max), SCROLL_STEP, MAX_SCROLL_STEPS);
                    let mut head = rail_facts(&rail, cx);
                    head.insert("scenario".into(), json!(run.scenario));
                    head.insert("view".into(), json!("rail"));
                    head.insert("tick_ms".into(), json!(run.tick_ms));
                    head.insert("reduced_motion".into(), json!(reduced));
                    head.insert("max_offset_px".into(), json!(f32::from(max)));
                    reset_counters();
                    let state = Rc::new(RefCell::new(Scroll {
                        rail,
                        plan,
                        step: 0,
                        max: f32::from(max),
                        last: None,
                        deltas: Vec::new(),
                        draws: Vec::new(),
                        renders: Vec::new(),
                        reached_bottom: false,
                        head,
                        out: run.out,
                    }));
                    window.on_next_frame(move |w, cx| scroll_frame(state, w, cx));
                });
            })
            .detach();
        });
    }
}

struct Scroll {
    rail: Entity<RailView>,
    plan: Vec<f32>,
    step: usize,
    max: f32,
    last: Option<Instant>,
    deltas: Vec<Duration>,
    draws: Vec<Duration>,
    renders: Vec<u64>,
    reached_bottom: bool,
    head: Map<String, Value>,
    out: Option<PathBuf>,
}

/// One scroll step per frame: set the offset, time the draw and count the group renders.
fn scroll_frame(state: Rc<RefCell<Scroll>>, window: &mut Window, cx: &mut App) {
    let now = Instant::now();
    let (rail, y) = {
        let mut s = state.borrow_mut();
        if let Some(last) = s.last {
            s.deltas.push(now - last);
        }
        s.last = Some(now);
        let y = s.plan.get(s.step).copied();
        s.step += 1;
        (s.rail.clone(), y)
    };
    let Some(y) = y else {
        scroll_finish(state, window, cx);
        return;
    };
    rail.read(cx)
        .scroll_handle()
        .set_offset(point(px(0.0), px(-y)));
    rail.update(cx, |_, cx| cx.notify());
    let before = group_renders();
    let t = Instant::now();
    window.draw(cx).clear(cx);
    let took = t.elapsed();
    let rendered = group_renders().saturating_sub(before);
    let at = -f32::from(rail.read(cx).scroll_handle().offset().y);
    {
        let mut s = state.borrow_mut();
        s.draws.push(took);
        s.renders.push(rendered);
        if at >= s.max - 1.0 {
            s.reached_bottom = true;
        }
    }
    window.on_next_frame(move |w, cx| scroll_frame(state, w, cx));
}

/// The per-frame group renders' mean and max.
pub fn renders_json(renders: &[u64]) -> Value {
    let n = renders.len().max(1) as f64;
    let mean = renders.iter().sum::<u64>() as f64 / n;
    json!({
        "mean": (mean * 1000.0).round() / 1000.0,
        "max": renders.iter().copied().max().unwrap_or(0),
    })
}

fn scroll_finish(state: Rc<RefCell<Scroll>>, window: &mut Window, cx: &mut App) {
    let (refresh, estimated) = refresh_interval(window, cx);
    let s = state.borrow();
    let mut report = s.head.clone();
    report.insert("steps".into(), json!(s.draws.len()));
    report.insert("refresh_interval_ms".into(), json!(ms_f64(refresh)));
    report.insert("refresh_interval_estimated".into(), json!(estimated));
    report.insert("draw".into(), stats_json(frame_stats(&s.draws, refresh)));
    report.insert(
        "frame_deltas".into(),
        stats_json(frame_stats(&s.deltas, refresh + refresh / 2)),
    );
    report.insert("group_renders_per_frame".into(), renders_json(&s.renders));
    report.insert("reached_bottom".into(), json!(s.reached_bottom));
    if s.plan.is_empty() {
        report.insert("error".into(), json!("the rail does not scroll"));
        FAILED.store(true, Ordering::SeqCst);
    }
    print_and_emit(
        "perf",
        &Value::Object(report),
        s.out.as_deref(),
        Since::WindowStart,
    );
    cx.quit();
}

// ── Resize ───────────────────────────────────────────────────────────────────

/// The window sizes a resize run cycles through, from the default 1280 x 800.
pub const RESIZE_SIZES: [(f32, f32); 5] = [
    (1100.0, 700.0),
    (900.0, 600.0),
    (1500.0, 900.0),
    (1280.0, 800.0),
    (1000.0, 650.0),
];
/// How long a resize may take to reach the window's bounds.
const RESIZE_TIMEOUT: Duration = Duration::from_secs(2);
/// The pause after the last resize, so its stream resize request lands.
const RESIZE_SETTLE: Duration = Duration::from_millis(300);

/// The sizes `steps` resizes go through: [`RESIZE_SIZES`], cycled.
pub fn resize_sizes(steps: usize) -> Vec<(f32, f32)> {
    RESIZE_SIZES.iter().copied().cycle().take(steps).collect()
}

/// `perf resize`.
#[derive(Clone, Copy, Debug)]
pub struct Resize {
    pub steps: usize,
    pub load_panes: usize,
}

pub type ResizeRun = ScaleRun<Resize>;

impl ScaleKind for Resize {
    fn start(run: &ResizeRun, ctx: ScenarioCtx, cx: &mut App) {
        start_focus(run, ctx, cx);
    }
}

/// The stream resize requests the mock saw on `lane`.
fn resize_requests(calls: &[MockCall]) -> usize {
    calls
        .iter()
        .filter(|c| matches!(c, MockCall::Resize(_)))
        .count()
}

impl FocusMeasure for Resize {
    const VERB: &'static str = "resize";

    async fn measure(
        run: &ResizeRun,
        handle: AnyWindowHandle,
        shell: &Entity<FocusShell>,
        cx: &mut AsyncApp,
    ) -> Map<String, Value> {
        let Resize { steps, load_panes } = run.kind;
        let mut report = Map::new();
        let wake = Wake::new(shell, cx);
        let Some(pane) = ready_pane(shell, &wake, cx, START_TIMEOUT).await else {
            report.insert(
                "error".into(),
                json!("the shown pane never reached a bare prompt"),
            );
            return report;
        };
        let Some(mock) = shell.read_with(cx, |s, _| s.mock().cloned()) else {
            report.insert(
                "error".into(),
                json!("perf resize runs on the mock terminals"),
            );
            return report;
        };
        let load = if load_panes > 0 {
            match open_load_panes(shell, load_panes, &wake, cx).await {
                Ok(p) => p,
                Err(e) => {
                    report.insert("error".into(), json!(format!("load panes: {e}")));
                    return report;
                }
            }
        } else {
            Vec::new()
        };
        let lane = pane.read_with(cx, |p, _| p.lane().to_string());
        let before = resize_requests(&mock.calls(&lane));
        let running = MockLoad::start(&mock, Kind::Tui, lane_sizes(&load, cx), cx);
        report.insert(
            "since".into(),
            json!(reset_counters() == Since::WindowStart),
        );
        let (mut draws, mut totals, mut timeouts) = (Vec::new(), Vec::new(), 0usize);
        let exec = cx.background_executor().clone();
        for (w, h) in resize_sizes(steps) {
            let (tx, rx) = oneshot::channel::<()>();
            let tx = Rc::new(RefCell::new(Some(tx)));
            let t0 = Instant::now();
            let watch = cx.update_window(handle, |_, window, cx| {
                let tx = tx.clone();
                // Watch first: a shown window can report its new bounds during the resize.
                let sub = shell.update(cx, |_, cx| {
                    cx.observe_window_bounds(window, move |_, _, _| {
                        if let Some(tx) = tx.borrow_mut().take() {
                            let _ = tx.send(());
                        }
                    })
                });
                window.resize(size(px(w), px(h)));
                sub
            });
            let mut timeout = exec.timer(RESIZE_TIMEOUT).fuse();
            let mut resized = rx.fuse();
            futures::select! {
                r = resized => if r.is_err() { timeouts += 1 },
                _ = timeout => timeouts += 1,
            }
            drop(watch);
            let _ = cx.update_window(handle, |_, window, cx| {
                let t = Instant::now();
                window.draw(cx).clear(cx);
                draws.push(t.elapsed());
                totals.push(t0.elapsed());
            });
        }
        exec.timer(RESIZE_SETTLE).await;
        let load_frames = running.stop();
        let reflows = resize_requests(&mock.calls(&lane)).saturating_sub(before);
        let (budget, _) = refresh(handle, cx);
        report.insert("load_panes".into(), json!(load.len()));
        report.insert("load_frames".into(), json!(load_frames));
        report.insert(
            "resize".into(),
            json!({
                "steps": draws.len(),
                "timeouts": timeouts,
                "step_draw": stats_json(frame_stats(&draws, budget)),
                "step_total": stats_json(frame_stats(&totals, budget)),
                "reflow_requests": reflows,
            }),
        );
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lanes(n: usize) -> Vec<Lane> {
        (0..n)
            .map(|i| (format!("proj-{:02}", i / 4 + 1), format!("wt-{i}")))
            .collect()
    }

    #[test]
    fn switch_lane_selection_warm_4_cold_8() {
        let shown = ("proj-01".to_string(), "main".to_string());
        let others = lanes(20);
        let warm = switch_cycle(SwitchMode::Warm, &shown, &others);
        assert_eq!(warm.len(), WARM_LANES);
        assert_eq!(warm[..3], others[..3]);
        // The shown lane closes the cycle, so the first switch leaves it.
        assert_eq!(warm[3], shown);
        let cold = switch_cycle(SwitchMode::Cold, &shown, &others);
        assert_eq!(cold, others[..COLD_LANES]);
        assert!(!cold.contains(&shown));
        // The first eight span two projects: some switches cross projects.
        assert!(cold.iter().any(|l| l.0 != cold[0].0));
        // Too few lanes give a short cycle (the run refuses it).
        assert_eq!(
            switch_cycle(SwitchMode::Cold, &shown, &others[..5]).len(),
            5
        );
        let targets = switch_targets(&cold, 40);
        assert_eq!(targets.len(), 40);
        assert_eq!(targets[8], cold[0]);
        assert_eq!(targets[39], cold[7]);
    }

    #[test]
    fn switch_cold_opens_expectation() {
        let shown = ("proj-01".to_string(), "main".to_string());
        let others = lanes(20);
        // Warm: the shown lane and the three held panes fill the cap; nothing opens.
        let warm = switch_cycle(SwitchMode::Warm, &shown, &others);
        let held: Vec<String> = others[..3]
            .iter()
            .chain(std::iter::once(&shown))
            .map(key)
            .collect();
        assert_eq!(
            cold_opens_expected(&held, &switch_targets(&warm, 40), WARM_LANES),
            0
        );
        // Cold: eight lanes through four slots; every switch opens a pane, the first lap
        // included.
        let cold = switch_cycle(SwitchMode::Cold, &shown, &others);
        assert_eq!(
            cold_opens_expected(&[key(&shown)], &switch_targets(&cold, 40), WARM_LANES),
            40
        );
        // Four lanes through four slots would only open on the first lap.
        assert_eq!(
            cold_opens_expected(&[key(&shown)], &switch_targets(&others[..3], 40), 4),
            3
        );
    }

    #[test]
    fn resize_steps_cycle_sizes() {
        let s = resize_sizes(30);
        assert_eq!(s.len(), 30);
        assert_eq!(s[0], RESIZE_SIZES[0]);
        assert_eq!(s[5], RESIZE_SIZES[0]);
        assert_eq!(s[29], RESIZE_SIZES[4]);
        // No two steps in a row ask for the same size, so every step changes the bounds.
        assert!(s.windows(2).all(|w| w[0] != w[1]));
        assert!(RESIZE_SIZES.contains(&(1280.0, 800.0)));
        assert!(resize_sizes(0).is_empty());
    }

    #[test]
    fn the_scroll_plan_goes_down_and_back_in_steps() {
        let p = scroll_plan(100.0, 32.0, 400);
        assert_eq!(p, vec![32.0, 64.0, 96.0, 100.0, 68.0, 36.0, 4.0, 0.0]);
        assert!(scroll_plan(0.0, 32.0, 400).is_empty());
        assert_eq!(scroll_plan(100_000.0, 32.0, 400).len(), 400);
        // A long rail at 32 px a frame gives enough frames to judge.
        assert!(scroll_plan(2_000.0, SCROLL_STEP, MAX_SCROLL_STEPS).len() >= 100);
    }

    #[test]
    fn renders_per_frame_mean_and_max() {
        assert_eq!(
            renders_json(&[0, 2, 1, 1]),
            json!({ "mean": 1.0, "max": 2 })
        );
        assert_eq!(renders_json(&[]), json!({ "mean": 0.0, "max": 0 }));
        assert_eq!(
            resize_requests(&[
                MockCall::Input("a".into()),
                MockCall::Resize(keitora_terminal::source::PaneSize::new(80, 24)),
            ]),
            1
        );
    }
}
