//! The suites: which app run each one is, which numbers it is judged on, and
//! which report fields prove the run did what it was asked.
//!
//! This table is the one place a suite's arguments, metric paths, units, floors,
//! budgets and checks live; `tools/keitora-perf/baselines.json` holds only the values.

use keitora_demo::shape;
use serde_json::{json, Value};

use crate::gate::Better;
use crate::path::{lookup_value, value_at, Lookup};

/// A metric's unit, which sets its absolute noise floor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// A per-frame or per-action time.
    Ms,
    /// A process-start-to-frame time (hundreds of ms, scheduler noise included).
    StartupMs,
    /// Memory.
    Mib,
    /// CPU, percent of one core.
    CpuPct,
    /// Renders per second.
    PerSec,
    /// Memory growth per minute (a soak's slope).
    MibPerMin,
    /// A count per action (rows rebuilt per key, group renders per frame).
    Count,
}

impl Unit {
    /// A change smaller than this is noise, whatever its percentage.
    pub fn floor(self) -> f64 {
        match self {
            Unit::Ms => 0.05,
            Unit::StartupMs => 15.0,
            Unit::Mib => 1.0,
            Unit::CpuPct => 1.0,
            Unit::PerSec => 5.0,
            Unit::MibPerMin => 0.5,
            Unit::Count => 0.5,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Unit::Ms | Unit::StartupMs => "ms",
            Unit::Mib => "MiB",
            Unit::CpuPct => "%cpu",
            Unit::PerSec => "/s",
            Unit::MibPerMin => "MiB/min",
            Unit::Count => "count",
        }
    }
}

/// One number a suite reports.
#[derive(Clone, Debug, PartialEq)]
pub struct Metric {
    /// Where it is in the run's report ([`crate::path`]); also its name.
    pub path: String,
    pub unit: Unit,
    pub better: Better,
    /// Whether it can fail the harness; otherwise it is reported for information
    /// (p95s, refresh-bound frame deltas, paint-quantized waits).
    pub gated: bool,
    /// An absolute budget for it, if it has one. In a gated suite it is shown, never
    /// enforced (the 10% regression gate is the failing rule); in a report-only suite it is
    /// judged (`Row::budget_met`), still without changing the exit code.
    pub budget: Option<f64>,
    /// An explicit `null` in the report means "not measurable on this OS": shown as `n/a`,
    /// never gated and never a broken run. A path missing from the report still is.
    pub os_optional: bool,
}

/// Whether a metric path reads the cross-platform memory number (`memory_mib`).
pub fn is_memory_path(path: &str) -> bool {
    path == "memory_mib" || path.ends_with(".memory_mib")
}

/// Process metrics (`process.*`) differ by OS (page faults, resident sets) and may be
/// unsupported, so no suite gates them.
const INFO_ONLY_PREFIX: &str = "process.";

impl Metric {
    /// Mark the metric as optional per OS (see [`Metric::os_optional`]).
    pub fn os_optional(mut self) -> Self {
        self.os_optional = true;
        self
    }

    /// Whether `report` has it: a number, or an explicit `null` for an OS-optional metric.
    pub fn reported_by(&self, report: &Value) -> bool {
        match lookup_value(report, &self.path) {
            Lookup::Number(_) => true,
            Lookup::Null => self.os_optional,
            Lookup::Missing => false,
        }
    }

    /// Whether it reads the cross-platform memory number, whose definition (`memory_source`)
    /// a baseline records.
    pub fn is_memory(&self) -> bool {
        is_memory_path(&self.path)
    }

    fn budget(mut self, b: f64) -> Self {
        self.budget = Some(b);
        self
    }

    fn steady(mut self) -> Self {
        self.better = Better::Steady;
        self
    }
}

/// A gated metric, lower is better; a `process.*` metric is reported only, whatever the
/// suite asks.
fn m(path: &str, unit: Unit) -> Metric {
    Metric {
        path: path.to_string(),
        unit,
        better: Better::Lower,
        gated: !path.starts_with(INFO_ONLY_PREFIX),
        budget: None,
        os_optional: false,
    }
}

/// A reported, ungated metric.
fn info(path: &str, unit: Unit) -> Metric {
    Metric {
        gated: false,
        ..m(path, unit)
    }
}

/// The plan's budgets (first frame, memory with surfaces loaded, idle CPU without
/// pulses, the UI's share of a keystroke).
const FIRST_FRAME_BUDGET_MS: f64 = 300.0;
/// The scale-home rail view's first frame, now that the rail shows before activity is read.
const SCALE_HOME_RAIL_FIRST_FRAME_BUDGET_MS: f64 = 500.0;
/// The scale-home focus view's first frame relative to the live backend opening.
const SCALE_HOME_FOCUS_FIRST_FRAME_AFTER_LIVE_OPEN_BUDGET_MS: f64 = 150.0;
const MEMORY_BUDGET_MIB: f64 = 60.0;
const IDLE_CPU_BUDGET_PCT: f64 = 1.0;
const KEYSTROKE_UI_BUDGET_MS: f64 = 3.0;

/// How the app draws a shown pane's output by default: eager on Windows, vsync
/// elsewhere. The typing suites' baselines were measured with it.
const DEFAULT_PRESENT: &str = if cfg!(windows) { "eager" } else { "vsync" };

/// A fact about a run's report that must hold, or the run is broken (not slow).
#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    /// The field is `true`.
    True(&'static str),
    /// The field equals the value (numbers compared as numbers).
    Eq(&'static str, Value),
    /// The field is not there (an `error` the run reports on failure).
    Absent(&'static str),
    /// The field is a number at least this big.
    AtLeast(&'static str, f64),
    /// The field is a number at most this big.
    AtMost(&'static str, f64),
    /// The field is a string (any value).
    IsString(&'static str),
}

impl Check {
    /// Why `report` fails this check, or `None` when it holds.
    pub fn failure(&self, report: &Value) -> Option<String> {
        let shown = |p: &str| match value_at(report, p) {
            Some(v) => v.to_string(),
            None => "nothing".into(),
        };
        match self {
            Check::True(p) => (value_at(report, p) != Some(&Value::Bool(true)))
                .then(|| format!("{p} should be true, got {}", shown(p))),
            Check::Eq(p, want) => {
                let got = value_at(report, p);
                let same = match (got.and_then(Value::as_f64), want.as_f64()) {
                    (Some(a), Some(b)) => a == b,
                    _ => got == Some(want),
                };
                (!same).then(|| format!("{p} should be {want}, got {}", shown(p)))
            }
            Check::Absent(p) => value_at(report, p)
                .is_some()
                .then(|| format!("{p} should be absent, got {}", shown(p))),
            Check::AtLeast(p, min) => (!value_at(report, p)
                .and_then(Value::as_f64)
                .is_some_and(|v| v >= *min))
            .then(|| format!("{p} should be at least {min}, got {}", shown(p))),
            Check::AtMost(p, max) => (!value_at(report, p)
                .and_then(Value::as_f64)
                .is_some_and(|v| v <= *max))
            .then(|| format!("{p} should be at most {max}, got {}", shown(p))),
            Check::IsString(p) => (!value_at(report, p).is_some_and(Value::is_string))
                .then(|| format!("{p} should be a string, got {}", shown(p))),
        }
    }
}

/// Where a suite's terminals come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The mock backend, no terminals or mock terminals: the default set.
    Mock,
    /// A private keitora-herdr server (opt-in, the isolated server's guards).
    IsolatedPatched,
    /// The scale Test home on its own keitora-herdr server, in a cleared environment
    /// (opt-in, `--live scale-home`; see `scale_home`).
    ScaleHome,
}

/// How a suite's numbers are used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Judged against its baselines by the regression gate (every suite but the loaded ones).
    Gated,
    /// Reported only: every metric `info`, never baselined, budgets judged but never failing
    /// the run (the loaded suites, whose numbers depend on the load beside them).
    ReportOnly,
}

/// One app run, repeated.
#[derive(Clone, Debug, PartialEq)]
pub struct Suite {
    pub name: &'static str,
    /// The app's arguments, before `--perf-out`.
    pub args: Vec<String>,
    pub metrics: Vec<Metric>,
    pub checks: Vec<Check>,
    pub source: Source,
    /// Left out of the default set; run only when named with `--only` (a long soak, or a
    /// suite with no gated metric).
    pub opt_in: bool,
    /// This suite's per-run timeout in seconds, in place of `--timeout`.
    pub timeout_s: Option<u64>,
    /// Harness arguments run to completion before each measured run, in the same
    /// environment and without `--perf-out` (not timed; a non-zero exit is a broken run).
    pub prepare: Option<Vec<String>>,
    /// Gated, or reported only.
    pub class: Class,
    /// Whether `--update-baselines` may record it; one that is all information until its
    /// runs are stable says no, and an update naming it is refused.
    pub baselined: bool,
}

impl Suite {
    /// A suite in the default set, under the global timeout.
    pub fn new(
        name: &'static str,
        args: Vec<String>,
        metrics: Vec<Metric>,
        checks: Vec<Check>,
        source: Source,
    ) -> Suite {
        Suite {
            name,
            args,
            metrics,
            checks,
            source,
            opt_in: false,
            timeout_s: None,
            prepare: None,
            class: Class::Gated,
            baselined: true,
        }
    }

    /// Run only when named with `--only`.
    pub fn opt_in(mut self) -> Self {
        self.opt_in = true;
        self
    }

    /// Report the metrics at `paths` without gating them: their seeded runs spread over
    /// 10%, so a 10% gate on them would only measure noise. Panics on a path the suite
    /// doesn't have.
    pub fn ungated(mut self, paths: &[&str]) -> Self {
        for p in paths {
            let mt = self
                .metrics
                .iter_mut()
                .find(|mt| mt.path == *p)
                .unwrap_or_else(|| panic!("{}: no metric {p}", self.name));
            mt.gated = false;
        }
        self
    }

    /// Never record a baseline for it: `--update-baselines` naming it is refused.
    pub fn never_baselined(mut self) -> Self {
        self.baselined = false;
        self
    }

    /// Give each run `secs` seconds instead of the global timeout.
    pub fn timeout(mut self, secs: u64) -> Self {
        self.timeout_s = Some(secs);
        self
    }

    /// Whether the suite is reported only (never gated, never baselined).
    pub fn is_report_only(&self) -> bool {
        self.class == Class::ReportOnly
    }

    /// The per-run timeout: the suite's own, else `global` (`--timeout`).
    pub fn timeout_or(&self, global: u64) -> u64 {
        self.timeout_s.unwrap_or(global)
    }

    /// Run these harness arguments first, before each measured run.
    pub fn prepare(mut self, args: Vec<String>) -> Self {
        self.prepare = Some(args);
        self
    }

    /// Every failed check on `report`.
    pub fn failures(&self, report: &Value) -> Vec<String> {
        self.checks
            .iter()
            .filter_map(|c| c.failure(report))
            .collect()
    }
}

/// One app run of a suite's: its prepare run, or the measured one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    /// The suite's [`Suite::prepare`] arguments.
    Prepare(&'a [String]),
    /// The suite's own arguments, with `--perf-out`.
    Measured,
}

/// Run `suite`'s app runs through `exec` (which runs one and gives its exit code, `None`
/// when a signal ended it): the prepare run first, when the suite has one, then the measured
/// one, whose exit code this gives. A prepare that fails, or exits anything but 0, is a
/// broken run and the measured run never starts.
pub fn run_steps(
    suite: &Suite,
    mut exec: impl FnMut(Step<'_>) -> Result<Option<i32>, String>,
) -> Result<Option<i32>, String> {
    if let Some(args) = &suite.prepare {
        match exec(Step::Prepare(args))? {
            Some(0) => {}
            other => {
                return Err(format!(
                    "the run is broken: its prepare run ({}) exited with {other:?}",
                    args.join(" ")
                ))
            }
        }
    }
    exec(Step::Measured)
}

/// Judge one finished run of `suite` from what it left behind: the app's exit code
/// (`None` when it was killed by a signal) and the report's text, if it wrote one.
/// `Ok` is the report; `Err` says why the run is broken, never slow: a non-zero exit,
/// no report, a report that isn't JSON, a failed check, or a gated metric the report
/// doesn't have (a missing gated number is a broken run, not a regression).
pub fn check_run(
    suite: &Suite,
    exit_code: Option<i32>,
    report: Option<&str>,
) -> Result<Value, String> {
    match exit_code {
        Some(0) => {}
        Some(2) => {
            return Err(
                "the app refused its arguments; the suite table is out of date with the app".into(),
            )
        }
        other => return Err(format!("the app exited with {other:?}")),
    }
    let text = report.ok_or("the app wrote no report")?;
    let report: Value =
        serde_json::from_str(text).map_err(|e| format!("the report isn't JSON: {e}"))?;
    let mut failures = suite.failures(&report);
    failures.extend(
        suite
            .metrics
            .iter()
            .filter(|m| m.gated && !m.reported_by(&report))
            .map(|m| format!("gated metric {} is missing", m.path)),
    );
    if failures.is_empty() {
        Ok(report)
    } else {
        Err(format!("the run is broken: {}", failures.join("; ")))
    }
}

/// The projects of `scenario`, comma-separated, so every group is open.
pub fn all_groups(scenario: &str) -> String {
    (1..=groups_in(scenario))
        .map(|p| format!("proj-{p:02}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// How many projects (rail groups) `scenario` has.
fn groups_in(scenario: &str) -> usize {
    shape(scenario)
        .unwrap_or_else(|| panic!("unknown scenario {scenario}"))
        .projects
}

/// How many worktrees (lanes) `scenario` has.
fn lanes_in(scenario: &str) -> usize {
    shape(scenario)
        .unwrap_or_else(|| panic!("unknown scenario {scenario}"))
        .worktrees
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn startup(name: &'static str, view: &'static str, scenario: &'static str) -> Suite {
    Suite::new(
        name,
        args(&["perf", "startup", "--view", view, "--scenario", scenario]),
        vec![
            m("startup.first_frame_ms", Unit::StartupMs).budget(FIRST_FRAME_BUDGET_MS),
            m("startup.loaded_ms", Unit::StartupMs),
            m("memory_after_load.private_working_set_mib", Unit::Mib),
        ],
        vec![
            Check::Eq("scenario", json!(scenario)),
            Check::Eq("view", json!(view)),
            Check::Eq("reduced_motion", json!(false)),
        ],
        Source::Mock,
    )
}

/// The live window's length: the rates are per second, so 10 s compares with
/// longer windows at a fraction of the wait.
pub const LIVE_SECONDS: &str = "10";

/// The live run's metrics with the mock ticking: CPU, the group render rate, the tick's
/// apply and draw, and memory. The render rate is steady, not lower-is-better: the ticks
/// move groups, so a rate that falls is as likely ticks that stopped moving them as a
/// cheaper rail.
fn busy_metrics() -> Vec<Metric> {
    vec![
        m("live.cpu_percent_of_one_core", Unit::CpuPct),
        m("live.group_renders_per_s", Unit::PerSec).steady(),
        m("tick_cost.apply.p50_ms", Unit::Ms),
        m("tick_cost.draw.p50_ms", Unit::Ms),
        info("tick_cost.draw.p95_ms", Unit::Ms),
        m("memory_after_live.private_working_set_mib", Unit::Mib).budget(MEMORY_BUDGET_MIB),
    ]
}

/// Idle with motion reduced: nothing should move, so only CPU, against the idle budget.
fn idle_reduced_metrics() -> Vec<Metric> {
    vec![m("live.cpu_percent_of_one_core", Unit::CpuPct).budget(IDLE_CPU_BUDGET_PCT)]
}

/// Idle with the pulses running: the group render rate says whether pulses re-render
/// groups. CPU is information only, because GPUI's frame pacer still runs the frame
/// callback at the display rate while anything animates.
fn idle_pulsing_metrics() -> Vec<Metric> {
    vec![
        m("live.group_renders_per_s", Unit::PerSec),
        info("live.cpu_percent_of_one_core", Unit::CpuPct),
        // The platform's presents: the pulses animating, however they are drawn.
        info("live.presents_per_s", Unit::PerSec),
    ]
}

fn live(
    name: &'static str,
    scenario: &'static str,
    view: &'static str,
    tick_ms: u64,
    reduced: bool,
    metrics: Vec<Metric>,
) -> Suite {
    let all = all_groups(scenario);
    let tick = tick_ms.to_string();
    let mut a = args(&[
        "perf",
        "live",
        "--view",
        view,
        "--scenario",
        scenario,
        "--expanded",
        &all,
        "--tick-ms",
        &tick,
        "--seconds",
        LIVE_SECONDS,
    ]);
    if reduced {
        a.push("--reduced-motion".into());
    }
    Suite::new(
        name,
        a,
        metrics,
        vec![
            Check::Eq("scenario", json!(scenario)),
            Check::Eq("view", json!(view)),
            Check::Eq("tick_ms", json!(tick_ms)),
            Check::Eq("reduced_motion", json!(reduced)),
            Check::Eq("expanded_groups", json!(groups_in(scenario))),
        ],
        Source::Mock,
    )
}

fn typing(name: &'static str, terminals: &str, keys: &str, runs: &str, source: Source) -> Suite {
    Suite::new(
        name,
        args(&[
            "perf",
            "typing",
            "--terminals",
            terminals,
            "--keys",
            keys,
            "--runs",
            runs,
        ]),
        vec![
            // The UI hop, from the echo's read to its draw's `Present` returning. The
            // paint stamps (`*_to_painted`) are the next frame callback after the
            // paint, which an eager draw moves closer without the glass moving as
            // much, so they are reported, not gated.
            m(&hop("ui_read_to_presented", "p50"), Unit::Ms).budget(KEYSTROKE_UI_BUDGET_MS),
            info(&hop("ui_read_to_presented", "p95"), Unit::Ms),
            info(&hop("frame_read_to_painted", "p50"), Unit::Ms),
            info(&hop("frame_read_to_painted", "p95"), Unit::Ms),
            info(&hop("t0_to_painted", "p50"), Unit::Ms),
            // The frame trace's split of the UI hop, reported for the breakdown.
            info(&hop("ui_applied_to_render", "p50"), Unit::Ms),
            info(&hop("ui_render_to_presented", "p50"), Unit::Ms),
            info(&hop("ui_presented_to_painted", "p50"), Unit::Ms),
            info(&hop("ui_read_to_vblank", "p50"), Unit::Ms),
            info(&hop("ui_read_to_target", "p50"), Unit::Ms),
            info(&hop("ui_read_to_target", "p95"), Unit::Ms),
        ],
        vec![
            Check::Eq("runs[repeat=0].values.repeats_flagged", json!(0)),
            Check::AtLeast("runs[repeat=0].values.repeats_pooled", 1.0),
            // The present mode the baselines were measured in (the app's default).
            Check::Eq("env.present", json!(DEFAULT_PRESENT)),
        ],
        source,
    )
}

/// The world the scale suites run on: 11 projects of 4 to 7 worktrees.
pub const SCALE: &str = "scale";

/// The scale suites' mock tick, as the busy live suites.
const SCALE_TICK_MS: u64 = 250;

/// The dense screens' grid: a small font in a wide window, so the shown pane is at least
/// 200 by 60 cells.
const DENSE_LOOK: [&str; 6] = ["--font-size", "8", "--width", "1400", "--height", "800"];
/// The range the dense screens' visible grid must be in, or the run is broken.
const DENSE_COLS: (f64, f64) = (200.0, 240.0);
const DENSE_ROWS: (f64, f64) = (60.0, 80.0);

/// The load panes the scale typing and resize runs keep redrawing (every pane slot but
/// the shown one).
const SCALE_LOAD_PANES: u64 = 3;
/// Keys a scale typing run types.
const SCALE_KEYS: &str = "300";

/// The scale world's look flags: every group open, the mock ticking.
fn scale_look() -> Vec<String> {
    args(&[
        "--scenario",
        SCALE,
        "--expanded",
        &all_groups(SCALE),
        "--tick-ms",
        &SCALE_TICK_MS.to_string(),
    ])
}

/// A pooled typing row's value path, as a `'static` literal (a check holds one).
macro_rules! value_path {
    ($v:literal) => {
        concat!("runs[repeat=0].values.", $v)
    };
}

/// A pooled typing row's hop path.
fn hop(h: &str, p: &str) -> String {
    format!("runs[repeat=0].hops.{h}.{p}")
}

/// What the screen holds while a scale typing run types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    /// The prompt alone, with hidden load panes redrawing beside it.
    Loaded,
    /// A screen full of coloured words under the prompt.
    Dense,
    /// The dense screen with its bottom rows repainted while keys echo.
    DenseStream,
    /// The streaming dense screen with the pointer parked over it.
    DenseHover,
}

/// A typing suite on the scale world: [`typing`]'s metrics and checks, the scenario
/// echoed back, and what `screen` adds.
fn scale_typing(name: &'static str, screen: Screen) -> Suite {
    let mut s = typing(name, "mock", SCALE_KEYS, "1", Source::Mock);
    // `perf typing --terminals mock`, then the look, the screen, the keys and runs.
    let mut a = s.args[..4].to_vec();
    a.extend(scale_look());
    s.checks.push(Check::Eq("env.scenario", json!(SCALE)));
    let dense_checks = [
        Check::AtLeast(value_path!("grid_cols"), DENSE_COLS.0),
        Check::AtMost(value_path!("grid_cols"), DENSE_COLS.1),
        Check::AtLeast(value_path!("grid_rows"), DENSE_ROWS.0),
        Check::AtMost(value_path!("grid_rows"), DENSE_ROWS.1),
    ];
    match screen {
        Screen::Loaded => {
            a.extend(args(&["--load-panes", &SCALE_LOAD_PANES.to_string()]));
            s.checks.extend([
                Check::Eq("env.expanded_groups", json!(groups_in(SCALE).to_string())),
                Check::Eq("env.load_panes", json!(SCALE_LOAD_PANES.to_string())),
                Check::Eq(value_path!("load_panes"), json!(SCALE_LOAD_PANES)),
                // About 30 frames a second while 300 keys type for well over ten seconds.
                Check::AtLeast(value_path!("load_frames"), 300.0),
            ]);
        }
        Screen::Dense | Screen::DenseStream => {
            let fill = if screen == Screen::Dense {
                "dense"
            } else {
                "dense-stream"
            };
            a.extend(args(&["--screen", fill]));
            a.extend(args(&DENSE_LOOK));
            s.checks.extend(dense_checks);
            // The paint of a dense screen, and the grid rows each echo rebuilt.
            s.metrics.extend([
                m(&hop("ui_prepaint_start_to_paint_end", "p50"), Unit::Ms),
                m(value_path!("rows_rebuilt_per_key"), Unit::Count),
                info(&hop("ui_line_misses", "p50"), Unit::Count),
            ]);
        }
        Screen::DenseHover => {
            a.extend(args(&["--screen", "dense-stream", "--pointer-over-pane"]));
            a.extend(args(&DENSE_LOOK));
            s.checks.extend(dense_checks);
            s.checks
                .push(Check::Eq(value_path!("pointer_over_pane"), json!(1)));
            // Reported only: the link rescan under a parked pointer, for the breakdown.
            for mt in &mut s.metrics {
                mt.gated = false;
            }
            s.metrics.extend([
                info(value_path!("link_row_scans_per_s"), Unit::Count),
                info("counters.link_row_scans", Unit::Count),
                info(&hop("ui_prepaint_start_to_paint_end", "p50"), Unit::Ms),
                info(&hop("ui_line_misses", "p50"), Unit::Count),
            ]);
            s.opt_in = true;
        }
    }
    a.extend(s.args[4..].iter().cloned());
    s.args = a;
    s
}

/// How a switch run finds its targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwitchMode {
    /// Every target already holds a pane.
    Warm,
    /// Every target's pane was evicted since its last visit.
    Cold,
}

/// Switches a switch run makes.
const SWITCHES: u64 = 40;

/// A lane switch suite on the scale world: click to the target's first painted frame.
fn switch(name: &'static str, mode: SwitchMode) -> Suite {
    let mode_name = match mode {
        SwitchMode::Warm => "warm",
        SwitchMode::Cold => "cold",
    };
    let mut a = args(&["perf", "switch", "--view", "focus", "--terminals", "mock"]);
    a.extend(scale_look());
    a.extend(args(&[
        "--mode",
        mode_name,
        "--switches",
        &SWITCHES.to_string(),
    ]));
    Suite::new(
        name,
        a,
        vec![
            m("switch.to_painted.p50_ms", Unit::Ms),
            info("switch.to_painted.p95_ms", Unit::Ms),
            info("switch.to_presented.p50_ms", Unit::Ms),
            info("switch.to_presented.p95_ms", Unit::Ms),
        ],
        vec![
            Check::Eq("scenario", json!(SCALE)),
            Check::Eq("mode", json!(mode_name)),
            Check::Eq("groups", json!(groups_in(SCALE))),
            Check::Eq("reduced_motion", json!(false)),
            Check::Eq("tick_ms", json!(SCALE_TICK_MS)),
            Check::Eq("switch.timeouts", json!(0)),
            Check::AtLeast("switch.to_painted.n", SWITCHES as f64),
            Check::Eq(
                "cold_opens",
                json!(match mode {
                    SwitchMode::Warm => 0,
                    SwitchMode::Cold => SWITCHES,
                }),
            ),
        ],
        Source::Mock,
    )
}

/// The rail scrolled top to bottom and back on the scale world, every group open.
fn rail_scroll(name: &'static str) -> Suite {
    let all = all_groups(SCALE);
    Suite::new(
        name,
        args(&[
            "perf",
            "rail-scroll",
            "--view",
            "rail",
            "--scenario",
            SCALE,
            "--expanded",
            &all,
            "--tick-ms",
            "0",
        ]),
        vec![
            m("draw.p50_ms", Unit::Ms),
            m("group_renders_per_frame.mean", Unit::Count),
            info("draw.p95_ms", Unit::Ms),
            // Pinned to the display's refresh interval by construction.
            info("frame_deltas.p50_ms", Unit::Ms),
            info("frame_deltas.p95_ms", Unit::Ms),
        ],
        vec![
            Check::Eq("scenario", json!(SCALE)),
            Check::Eq("view", json!("rail")),
            Check::Eq("groups", json!(groups_in(SCALE))),
            Check::Eq("expanded_groups", json!(groups_in(SCALE))),
            Check::Eq("lanes_shown", json!(lanes_in(SCALE))),
            Check::Eq("reduced_motion", json!(false)),
            Check::AtLeast("draw.n", 100.0),
            Check::True("reached_bottom"),
        ],
        Source::Mock,
    )
}

/// Window resizes a resize run makes.
const RESIZE_STEPS: u64 = 30;

/// The window resized through five sizes on the scale world, with the load panes redrawing.
fn resize(name: &'static str) -> Suite {
    let mut a = args(&["perf", "resize", "--view", "focus", "--terminals", "mock"]);
    a.extend(scale_look());
    a.extend(args(&[
        "--load-panes",
        &SCALE_LOAD_PANES.to_string(),
        "--steps",
        &RESIZE_STEPS.to_string(),
    ]));
    Suite::new(
        name,
        a,
        vec![
            m("resize.step_draw.p50_ms", Unit::Ms),
            info("resize.step_draw.p95_ms", Unit::Ms),
            info("resize.step_total.p50_ms", Unit::Ms),
        ],
        vec![
            Check::Eq("scenario", json!(SCALE)),
            Check::Eq("view", json!("focus")),
            Check::Eq("resize.steps", json!(RESIZE_STEPS)),
            Check::AtLeast("resize.reflow_requests", 1.0),
            Check::Eq("load_panes", json!(SCALE_LOAD_PANES)),
        ],
        Source::Mock,
    )
}

/// The soak's window and sample interval.
const SOAK_SECONDS: u64 = 300;
const SOAK_SAMPLE_SECS: u64 = 15;
/// The soak's per-run timeout: the window plus startup, warm-up and the tick cost, with
/// room to spare.
pub const SOAK_TIMEOUT_S: u64 = 420;
/// Samples the slope is fitted over: those from the first minute on.
const SOAK_SLOPE_SAMPLES: f64 = 17.0;
/// Flood frames in five minutes at 30 a second, with room for a slow start.
const SOAK_FLOOD_FRAMES: f64 = 6000.0;

/// Five minutes of the focus view on the scale world with one pane flooding: the memory
/// slope. Opt-in: it is long.
fn soak(name: &'static str) -> Suite {
    let mut a = args(&["perf", "live", "--view", "focus", "--terminals", "mock"]);
    a.extend(scale_look());
    a.extend(args(&[
        "--seconds",
        &SOAK_SECONDS.to_string(),
        "--flood-panes",
        "1",
        "--sample-secs",
        &SOAK_SAMPLE_SECS.to_string(),
    ]));
    Suite::new(
        name,
        a,
        vec![
            m("soak.slope_mib_per_min", Unit::MibPerMin).os_optional(),
            info("soak.raw_slope_mib_per_min", Unit::MibPerMin).os_optional(),
            info("soak.end_mib", Unit::Mib).os_optional(),
            info("live.cpu_percent_of_one_core", Unit::CpuPct),
        ],
        vec![
            Check::Eq("scenario", json!(SCALE)),
            Check::Eq("view", json!("focus")),
            Check::Eq("tick_ms", json!(SCALE_TICK_MS)),
            Check::Eq("reduced_motion", json!(false)),
            Check::Eq("expanded_groups", json!(groups_in(SCALE))),
            Check::Eq("soak.flood_panes", json!(1)),
            Check::AtLeast("soak.samples_n", SOAK_SLOPE_SAMPLES),
            Check::AtLeast("soak.flood_frames", SOAK_FLOOD_FRAMES),
            Check::IsString("soak.memory_source"),
        ],
        Source::Mock,
    )
    .opt_in()
    .timeout(SOAK_TIMEOUT_S)
}

/// The vsync mode the baselines are measured in: the patched Windows platform's
/// frames on demand (patches). A stale build or `KEITORA_GPUI_VSYNC=always`
/// reports another mode (or none) and the run is refused instead of measured.
pub const VSYNC_MODE: &str = "demand";

/// The present rate below which the pulses aren't animating: they present at their
/// 15 fps cap, re-rendered or scene-animated alike.
pub const PULSING_PRESENTS_MIN: f64 = 10.0;

/// The group render rate above which the pulses are re-rendering groups instead of
/// running in the scene (with no ticks, nothing else renders a group).
pub const PULSING_GROUP_RENDERS_MAX: f64 = 1.0;

/// The platform check every mock suite carries on Windows (the harness's platform): the
/// patched platform's vsync mode.
fn platform_checks(mut suites: Vec<Suite>) -> Vec<Suite> {
    if cfg!(windows) {
        for s in &mut suites {
            s.checks.push(Check::Eq("env.vsync", json!(VSYNC_MODE)));
        }
    }
    suites
}

/// The default set: every mock suite that isn't opt-in; nothing touches herdr.
pub fn mock_suites() -> Vec<Suite> {
    all_mock_suites()
        .into_iter()
        .filter(|s| !s.opt_in)
        .collect()
}

/// Every mock suite, the opt-in ones included (they run when `--only` names them).
pub fn all_mock_suites() -> Vec<Suite> {
    platform_checks(unchecked_mock_suites())
}

fn unchecked_mock_suites() -> Vec<Suite> {
    let smoke = |p: &str| format!("lanes[lane=1].select_search.{p}");
    vec![
        startup("rail-startup-normal", "rail", "normal"),
        startup("rail-startup-large", "rail", "large"),
        startup("focus-startup-large", "focus", "large"),
        live(
            "rail-live-large",
            "large",
            "rail",
            250,
            false,
            busy_metrics(),
        ),
        live(
            "rail-idle-reduced",
            "large",
            "rail",
            0,
            true,
            idle_reduced_metrics(),
        ),
        {
            let mut s = live(
                "rail-idle-pulsing",
                "large",
                "rail",
                0,
                false,
                idle_pulsing_metrics(),
            );
            // The pulses animate in the scene: they never render a group.
            s.checks.push(Check::AtMost(
                "live.group_renders_per_s",
                PULSING_GROUP_RENDERS_MAX,
            ));
            // On the harness's platform, that they present.
            if cfg!(windows) {
                s.checks
                    .push(Check::AtLeast("live.presents_per_s", PULSING_PRESENTS_MIN));
            }
            s
        },
        live(
            "focus-live-large",
            "large",
            "focus",
            250,
            false,
            busy_metrics(),
        ),
        // The grid's four cached panes under the same live rail.
        live(
            "grid-live-large",
            "large",
            "grid",
            250,
            false,
            busy_metrics(),
        ),
        Suite::new(
            "all-surfaces",
            args(&[
                "perf",
                "startup",
                "--view",
                "focus",
                "--scenario",
                "large",
                "--all-surfaces",
            ]),
            vec![
                m("memory_all_surfaces.private_working_set_mib", Unit::Mib)
                    .budget(MEMORY_BUDGET_MIB),
                // The board's load, moved to its first show when the board is built
                // lazily, so the cost is seen moving rather than vanishing.
                info("board.first_show_ms", Unit::StartupMs),
            ],
            vec![
                Check::Eq("scenario", json!("large")),
                Check::Eq("view", json!("focus")),
                Check::Eq("reduced_motion", json!(false)),
                Check::True("all_surfaces.board_shown"),
                Check::True("all_surfaces.toast_shown"),
            ],
            Source::Mock,
        ),
        Suite::new(
            "board",
            args(&["perf", "board", "--view", "board", "--scenario", "large"]),
            vec![
                m("startup.first_frame_ms", Unit::StartupMs).budget(FIRST_FRAME_BUDGET_MS),
                m("memory_after_settle.private_working_set_mib", Unit::Mib)
                    .budget(MEMORY_BUDGET_MIB),
                m("redraw_breakdown.roots_only.p50_ms", Unit::Ms),
                m("redraw_breakdown.one_row.p50_ms", Unit::Ms),
                m("redraw_breakdown.open_lane.p50_ms", Unit::Ms),
                m("redraw_breakdown.whole_window.p50_ms", Unit::Ms),
                m("tasks_changed.draw.p50_ms", Unit::Ms),
                m("drag.per_move.draw.p50_ms", Unit::Ms),
                m(
                    "drag.per_move_board_notifies_only.retarget_and_draw.p50_ms",
                    Unit::Ms,
                ),
                m("dispatch_menu.open_and_draw.p50_ms", Unit::Ms),
                m("tag_filter.key_and_draw.p50_ms", Unit::Ms),
            ],
            vec![
                Check::Eq("scenario", json!("large")),
                Check::Eq("reduced_motion", json!(false)),
                Check::Eq("tasks_changed.failed", json!(0)),
                Check::Absent("drag.error"),
                Check::AtLeast("dispatch_menu.opened", 1.0),
                Check::True("tag_filter.keys_reached_the_field"),
            ],
            Source::Mock,
        ),
        Suite::new(
            "diff",
            args(&["perf", "diff", "--scenario", "large"]),
            vec![
                m("open.to_file_painted.p50_ms", Unit::Ms),
                info("open.to_tree.p50_ms", Unit::Ms),
                m("memory_after_settle.private_working_set_mib", Unit::Mib)
                    .budget(MEMORY_BUDGET_MIB),
                m("select.draw.p50_ms", Unit::Ms),
                m("scroll.inline.draw.p50_ms", Unit::Ms),
                m("scroll.sbs.draw.p50_ms", Unit::Ms),
                info("scroll.sbs.draw.p95_ms", Unit::Ms),
                m("toggle.draw.p50_ms", Unit::Ms),
                m("redraw.whole_window.p50_ms", Unit::Ms),
                info("remeasure.draw_ms", Unit::Ms),
                info("jump_end.draw_ms", Unit::Ms),
            ],
            vec![
                Check::Eq("scenario", json!("large")),
                Check::Eq("reduced_motion", json!(false)),
                Check::Absent("error"),
                Check::Eq("files", json!(400)),
                Check::Eq("long_rows", json!(20000)),
                Check::AtLeast("scroll.inline.draw.n", 1.0),
            ],
            Source::Mock,
        ),
        Suite::new(
            "rail-drag",
            args(&["perf", "drag", "--view", "rail", "--scenario", "large"]),
            vec![
                // Pinned to the display's refresh interval by construction.
                info("frame_deltas.p50_ms", Unit::Ms),
                info("frame_deltas.p95_ms", Unit::Ms),
                m("draw.p50_ms", Unit::Ms),
                info("draw.p95_ms", Unit::Ms),
            ],
            vec![
                Check::Eq("groups", json!(groups_in("large"))),
                Check::True("order_saved"),
                // The drag started and frames were counted.
                Check::AtLeast("draw.n", 1.0),
                Check::AtLeast("frame_deltas.n", 1.0),
            ],
            Source::Mock,
        ),
        typing("focus-typing-mock", "mock", "300", "1", Source::Mock),
        Suite::new(
            "focus-smoke-mock",
            args(&["smoke", "--terminals", "mock"]),
            vec![
                m(&smoke("select_copy.move_to_paint_ms.p50"), Unit::Ms),
                info(&smoke("select_copy.move_to_paint_ms.p95"), Unit::Ms),
                info(&smoke("search.older.jump_to_highlight_ms"), Unit::Ms),
            ],
            vec![
                Check::True("steps_ok"),
                Check::True("clean"),
                Check::True("lanes[lane=1].select_search.ok"),
            ],
            Source::Mock,
        ),
        // The scale world: 11 projects of 4 to 7 worktrees. New metrics gate only once
        // their seeded runs spread under 10%; the rest are reported until they do, and a
        // suite left with nothing to gate runs only when named.
        switch("focus-switch-warm", SwitchMode::Warm)
            .ungated(&["switch.to_painted.p50_ms"])
            .opt_in(),
        switch("focus-switch-cold", SwitchMode::Cold)
            .ungated(&["switch.to_painted.p50_ms"])
            .opt_in(),
        scale_typing("focus-typing-scale", Screen::Loaded)
            .ungated(&[&hop("ui_read_to_presented", "p50")])
            .opt_in(),
        scale_typing("focus-typing-dense", Screen::Dense),
        scale_typing("focus-typing-dense-stream", Screen::DenseStream)
            .ungated(&[&hop("ui_read_to_presented", "p50")]),
        scale_typing("focus-typing-dense-hover", Screen::DenseHover),
        rail_scroll("rail-scroll-scale").ungated(&["draw.p50_ms"]),
        resize("focus-resize")
            .ungated(&["resize.step_draw.p50_ms"])
            .opt_in(),
        soak("soak-scale").ungated(&["soak.slope_mib_per_min"]),
    ]
}

/// The scale-home suites `--live scale-home` runs by default, in run order.
pub const SCALE_HOME_SUITES: [&str; 4] = [
    "startup-scale-home-rail",
    "startup-scale-home-focus",
    "live-scale-home-rail",
    "session-start-scale-home",
];

/// The scale-home reboot suite: run only when named with `--only` (it restarts the app and
/// takes minutes), and all information until its seeded runs are stable.
pub const SCALE_HOME_RESUME: &str = "scale-home-resume";

/// The startup phases a run on a home stamps (Windows only), reported for information.
pub const SCALE_HOME_PHASES: [&str; 28] = [
    "home_open",
    "live_open",
    "status_publisher_open_start",
    "status_publisher_open",
    "status_link_started",
    "server_adopted",
    "server_started",
    "first_poll_tick",
    "read_projects",
    "read_current",
    "read_overview",
    "read_worktrees",
    "read_sessions",
    "read_activity",
    "read_daemon",
    "read_stats",
    "read_recovery",
    "read_hints",
    "read_health",
    "read_deps",
    "read_providers",
    "read_active_tasks",
    "read_drives",
    "first_rail_apply",
    "activity_compute_start",
    "activity_compute_done",
    "first_activity_apply",
    "discovery_first_pass_done",
];

/// A scale-home startup view's first-frame gate: the metric it gates and its budget, and
/// the first-frame metrics it reports for information.
struct ScaleHomeStartupGate {
    view: &'static str,
    gated: &'static str,
    budget_ms: f64,
    info: &'static [&'static str],
}

/// The rail view gates the first frame itself. The focus view's first frame waits on the
/// live backend, so it is judged from the moment that backend opened and reported as is.
const SCALE_HOME_STARTUP_GATES: [ScaleHomeStartupGate; 2] = [
    ScaleHomeStartupGate {
        view: "rail",
        gated: "startup.first_frame_ms",
        budget_ms: SCALE_HOME_RAIL_FIRST_FRAME_BUDGET_MS,
        info: &[],
    },
    ScaleHomeStartupGate {
        view: "focus",
        gated: "startup.first_frame_after_live_open_ms",
        budget_ms: SCALE_HOME_FOCUS_FIRST_FRAME_AFTER_LIVE_OPEN_BUDGET_MS,
        info: &["startup.first_frame_ms"],
    },
];

/// `view`'s entry in [`SCALE_HOME_STARTUP_GATES`].
fn scale_home_startup_gate(view: &str) -> &'static ScaleHomeStartupGate {
    SCALE_HOME_STARTUP_GATES
        .iter()
        .find(|g| g.view == view)
        .unwrap_or_else(|| panic!("no scale-home startup gate for view {view:?}"))
}

/// The session-start suite's launches (the first cold, four warm).
const SESSION_LAUNCHES: u64 = 5;
/// The resume suite's sessions.
const RESUME_SESSIONS: u64 = 12;
/// The longest a launch the person asks for may wait for recovery to admit it. Too noisy at
/// tens of milliseconds for a relative gate, so it is a hard limit instead.
const RESUME_USER_LAUNCH_BLOCKED_MAX_MS: f64 = 500.0;
/// The session-start and resume suites' per-run timeouts: real launches on a real server.
const SESSION_START_TIMEOUT_S: u64 = 300;
const RESUME_TIMEOUT_S: u64 = 600;

/// What every scale-home run checks: the home's own world, all 11 groups open.
fn scale_home_checks(view: &'static str) -> Vec<Check> {
    let groups = json!(groups_in(SCALE));
    vec![
        Check::Eq("scenario", json!("home")),
        Check::Eq("view", json!(view)),
        Check::Eq("expanded_groups", groups.clone()),
        Check::Eq("groups", groups),
    ]
}

fn scale_home_startup(name: &'static str, view: &'static str) -> Suite {
    let all = all_groups(SCALE);
    let gate = scale_home_startup_gate(view);
    let mut metrics = vec![m(gate.gated, Unit::StartupMs).budget(gate.budget_ms)];
    metrics.extend(gate.info.iter().map(|p| info(p, Unit::StartupMs)));
    metrics.extend([
        m("startup.loaded_ms", Unit::StartupMs),
        m("memory_after_load.memory_mib", Unit::Mib).os_optional(),
    ]);
    metrics.extend(
        SCALE_HOME_PHASES
            .iter()
            .map(|p| info(&format!("startup.phases.{p}"), Unit::StartupMs)),
    );
    metrics.extend([
        info("startup.status_publisher_open_ms", Unit::Ms),
        info("counters.dir_reads", Unit::Count),
        info("counters.discover_walks", Unit::Count),
    ]);
    Suite::new(
        name,
        args(&["perf", "startup", "--view", view, "--expanded", &all]),
        metrics,
        scale_home_checks(view),
        Source::ScaleHome,
    )
}

fn scale_home_live() -> Suite {
    let all = all_groups(SCALE);
    let mut metrics = vec![
        // Reported: its seeded runs spread far over 10% (a few background ticks swing it).
        info("live.cpu_percent_of_one_core", Unit::CpuPct),
        m("memory_after_live.memory_mib", Unit::Mib).os_optional(),
        info("live.group_renders_per_s", Unit::PerSec),
    ];
    metrics.extend(
        [
            "herdr_spawns",
            "sqlite_opens",
            "toml_parses",
            "dir_reads",
            "discover_walks",
            "events_per_subscriber",
            "hist.worker_queue_wait_us.p50",
            "hist.worker_queue_wait_us.p95",
        ]
        .map(|c| info(&format!("counters.{c}"), Unit::Count)),
    );
    Suite::new(
        "live-scale-home-rail",
        args(&[
            "perf",
            "live",
            "--view",
            "rail",
            "--expanded",
            &all,
            "--seconds",
            LIVE_SECONDS,
        ]),
        metrics,
        scale_home_checks("rail"),
        Source::ScaleHome,
    )
}

/// What a run on the home's own server ends with: it passed, and the server's stop left no
/// process and an empty Job.
fn server_checks() -> [Check; 3] {
    [
        Check::Eq("ok", json!(true)),
        Check::Eq("home_server_stop.pid_gone", json!(true)),
        Check::Eq("home_server_stop.job_empty", json!(true)),
    ]
}

fn session_start_scale_home() -> Suite {
    let launches = SESSION_LAUNCHES.to_string();
    let mut metrics = vec![
        m("warm_total_ms.p50", Unit::Ms),
        info("cold_total_ms", Unit::Ms),
    ];
    metrics.extend(
        [
            "launch_to_create",
            "create_to_run_agent",
            "run_agent_to_seen",
            "seen_to_bound",
            "bound_to_pipe_open",
            "pipe_open_to_snapshot",
            "snapshot_to_painted",
        ]
        .map(|s| info(&format!("stages.{s}.p50_ms"), Unit::Ms)),
    );
    metrics.push(info("herdr_calls.p50", Unit::Count));
    let mut checks = vec![
        Check::Eq("run", json!("session-start")),
        Check::Eq("scenario", json!("home")),
        Check::Eq("launches", json!(SESSION_LAUNCHES)),
    ];
    checks.extend(server_checks());
    Suite::new(
        "session-start-scale-home",
        args(&["perf", "session-start", "--launches", &launches]),
        metrics,
        checks,
        Source::ScaleHome,
    )
    .timeout(SESSION_START_TIMEOUT_S)
}

fn scale_home_resume() -> Suite {
    let n = RESUME_SESSIONS.to_string();
    let metrics = vec![
        m("resume.all_resumed_ms", Unit::Ms),
        m("resume.per_lane_ms.p50", Unit::Ms),
        info("resume.per_lane_ms.p95", Unit::Ms),
        info("resume.user_launch_blocked_ms", Unit::Ms),
        info("resume.user_launch_ms", Unit::Ms),
        info("resume.user_pane_running_ms", Unit::Ms),
        info("resume.headroom_wait_ms", Unit::Ms),
        info("resume.max_overlap", Unit::Count),
        info("resume.herdr_spawns_per_s", Unit::PerSec),
        info("resume.final_cap", Unit::Count),
        info("counters.herdr_spawns", Unit::Count),
        info("counters.hist.worker_queue_wait_us.p95", Unit::Count),
    ];
    let mut checks = vec![
        Check::Eq("run", json!("resume")),
        Check::Eq("scenario", json!("home")),
        Check::Eq("resume.sessions", json!(RESUME_SESSIONS)),
        Check::Eq("resume.lanes_started", json!(RESUME_SESSIONS)),
        Check::Eq("resume.paired", json!(true)),
        Check::Eq("resume.failed", json!(0)),
        Check::Eq("resume.suspended", json!(0)),
        Check::AtMost(
            "resume.user_launch_blocked_ms",
            RESUME_USER_LAUNCH_BLOCKED_MAX_MS,
        ),
    ];
    checks.extend(server_checks());
    Suite::new(
        SCALE_HOME_RESUME,
        args(&["perf", "resume", "--phase", "boot", "--sessions", &n]),
        metrics,
        checks,
        Source::ScaleHome,
    )
    .prepare(args(&[
        "perf",
        "resume",
        "--phase",
        "seed",
        "--sessions",
        &n,
    ]))
    .opt_in()
    .timeout(RESUME_TIMEOUT_S)
}

/// The loaded suites, in run order: `--load` selects these instead of the default set (the
/// isolated one only with `--live isolated-patched`).
pub const LOADED_SUITES: [&str; 3] = [
    "focus-typing-mock-loaded",
    "focus-typing-scale-loaded",
    "focus-typing-isolated-redraw-loaded",
];

/// The loaded suites' absolute budgets on the two UI hops (estimates for `cpu:2xcores`,
/// shown and judged for every profile, never gating).
const LOADED_P99_BUDGET_MS: f64 = 50.0;
const LOADED_MAX_BUDGET_MS: f64 = 150.0;

/// The hitch counts every typing hop reports (`Stats::of`: samples strictly above 16.7, 33
/// and 100 ms).
const HITCH_FIELDS: [&str; 3] = ["over_16_7", "over_33", "over_100"];

/// A loaded suite from its unloaded counterpart `base`: the same app run, every metric
/// `info` (p50, p95, p99, max and the hitch counts of each of `hops`, budgets on the two UI
/// hops), the process and counter numbers, and `base`'s checks but the flagged-repeat one (a
/// repeat flagged for keys dropped under load is a result, not a broken run).
fn loaded(name: &'static str, base: Suite, hops: &[&str]) -> Suite {
    let mut metrics = Vec::new();
    for h in hops {
        let budgeted = matches!(*h, "t0_to_painted" | "ui_read_to_presented");
        for p in ["p50", "p95", "p99", "max"] {
            let mut mt = info(&hop(h, p), Unit::Ms);
            match (budgeted, p) {
                (true, "p99") => mt = mt.budget(LOADED_P99_BUDGET_MS),
                (true, "max") => mt = mt.budget(LOADED_MAX_BUDGET_MS),
                _ => {}
            }
            metrics.push(mt);
        }
        for f in HITCH_FIELDS {
            metrics.push(info(&hop(h, f), Unit::Count));
        }
    }
    metrics.extend([
        info(value_path!("repeats_flagged"), Unit::Count),
        info("process.self.page_faults", Unit::Count).os_optional(),
        info("counters.pane_wakes", Unit::Count),
        info("counters.hist.pump_visible_us.p95", Unit::Count),
        // Which side of the stream's shared state waits under load: the sender (the UI
        // thread typing) or the reader (applying what the server sent).
        info("counters.hist.stream_send_lock_wait_us.p95", Unit::Count),
        info("counters.hist.stream_reader_lock_wait_us.p95", Unit::Count),
    ]);
    let flagged = value_path!("repeats_flagged");
    let checks = base
        .checks
        .into_iter()
        .filter(|c| !matches!(c, Check::Eq(p, _) if *p == flagged))
        .collect();
    Suite {
        name,
        metrics,
        checks,
        opt_in: false,
        prepare: None,
        class: Class::ReportOnly,
        ..base
    }
}

/// The loaded suites `source` allows: the mock's two always, and the isolated redraw one on
/// `--live isolated-patched` (`patched_bin` passed through to the app).
pub fn loaded_suites(source: Source, patched_bin: Option<&str>) -> Vec<Suite> {
    let find = |name: &str| {
        all_mock_suites()
            .into_iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("no suite {name}"))
    };
    // The harness injector's own wake lateness rides along, so a slow key can be told apart
    // from a late injector in the same report.
    let ui = ["t0_to_painted", "ui_read_to_presented", "injector_late"];
    let mut out = vec![
        loaded(LOADED_SUITES[0], find("focus-typing-mock"), &ui),
        loaded(LOADED_SUITES[1], find("focus-typing-scale"), &ui),
    ];
    if source == Source::IsolatedPatched {
        let mut base = typing(
            LOADED_SUITES[2],
            "isolated-patched",
            "500",
            "3",
            Source::IsolatedPatched,
        );
        base.args.extend(args(&["--pane-agent", "fake-redraw"]));
        if let Some(bin) = patched_bin {
            base.args.push("--herdr-patched-bin".into());
            base.args.push(bin.to_string());
        }
        base.checks
            .push(Check::Eq("env.pane_agent", json!("fake-redraw")));
        out.push(loaded(
            LOADED_SUITES[2],
            base,
            &[
                "t0_to_painted",
                "ui_read_to_presented",
                "injector_late",
                "stdin_to_echo_frame",
            ],
        ));
    }
    out
}

/// `suite` as run beside the load whose canonical profile is `profile`: `--load-label`
/// appended to its app run, and a check that the report names that load.
pub fn with_load_label(suite: &Suite, profile: &str) -> Suite {
    let mut s = suite.clone();
    s.args.push("--load-label".into());
    s.args.push(profile.to_string());
    s.checks.push(Check::Eq("env.load_profile", json!(profile)));
    s
}

/// The live suites `source` adds: none for the mock; the typing suite on a private server
/// (`patched_bin` passed through to the app); or the scale-home suites, the opt-in resume
/// last. A scale-home run's home and fork binary are not in its arguments: the runner adds
/// them with the run's environment (`scale_home`).
pub fn live_suites(source: Source, patched_bin: Option<&str>) -> Vec<Suite> {
    match source {
        Source::Mock => Vec::new(),
        Source::ScaleHome => vec![
            scale_home_startup("startup-scale-home-rail", "rail"),
            scale_home_startup("startup-scale-home-focus", "focus"),
            scale_home_live(),
            session_start_scale_home(),
            scale_home_resume(),
        ],
        Source::IsolatedPatched => {
            let mut s = typing(
                "focus-typing-isolated-patched",
                "isolated-patched",
                "500",
                "3",
                source,
            );
            if let Some(bin) = patched_bin {
                s.args.push("--herdr-patched-bin".into());
                s.args.push(bin.to_string());
            }
            // The echo hop is the one the herdr patches cut.
            s.metrics
                .push(m("runs[repeat=0].hops.stdin_to_echo_frame.p50", Unit::Ms));
            vec![s]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suite(name: &str) -> Suite {
        mock_suites().into_iter().find(|s| s.name == name).unwrap()
    }

    /// A report `env` from the patched platform in its measured mode.
    fn demand() -> Value {
        json!({ "vsync": VSYNC_MODE, "gpui_patches": ["0001-demand-driven-vsync"] })
    }

    #[test]
    fn every_mock_suite_refuses_a_run_outside_demand_vsync_on_windows() {
        let check = Check::Eq("env.vsync", json!(VSYNC_MODE));
        for s in all_mock_suites() {
            assert_eq!(s.checks.contains(&check), cfg!(windows), "{}", s.name);
        }
        assert!(check.failure(&json!({ "env": demand() })).is_none());
        // The kill switch, and a build without the patch (null or no field).
        assert!(check
            .failure(&json!({ "env": { "vsync": "always" } }))
            .is_some());
        assert!(check
            .failure(&json!({ "env": { "vsync": null } }))
            .is_some());
        assert!(check.failure(&json!({ "x": 1 })).is_some());
    }

    #[test]
    fn idle_pulsing_reports_presents_and_checks_the_pulses_present() {
        let s = suite("rail-idle-pulsing");
        let presents = metric(&s, "live.presents_per_s");
        assert!(!presents.gated);
        let check = Check::AtLeast("live.presents_per_s", PULSING_PRESENTS_MIN);
        assert_eq!(s.checks.contains(&check), cfg!(windows));
        assert!(check
            .failure(&json!({ "live": { "presents_per_s": 15.0 } }))
            .is_none());
        assert!(check
            .failure(&json!({ "live": { "presents_per_s": 0.4 } }))
            .is_some());
        // Only the pulsing suite checks presents.
        for other in mock_suites().iter().filter(|o| o.name != s.name) {
            assert!(!other.checks.contains(&check), "{}", other.name);
        }
        // And that no group renders for them, on every platform.
        let renders = Check::AtMost("live.group_renders_per_s", PULSING_GROUP_RENDERS_MAX);
        assert!(s.checks.contains(&renders));
        assert!(renders
            .failure(&json!({ "live": { "group_renders_per_s": 0.0 } }))
            .is_none());
        assert!(renders
            .failure(&json!({ "live": { "group_renders_per_s": 135.6 } }))
            .is_some());
    }

    #[test]
    fn typing_gates_the_hop_to_present_and_checks_the_present_mode() {
        let s = suite("focus-typing-mock");
        let gated: Vec<&str> = s
            .metrics
            .iter()
            .filter(|m| m.gated)
            .map(|m| m.path.as_str())
            .collect();
        assert_eq!(gated, ["runs[repeat=0].hops.ui_read_to_presented.p50"]);
        assert_eq!(s.metrics[0].budget, Some(KEYSTROKE_UI_BUDGET_MS));
        // The paint stamps flatter an eager draw: reported only.
        for m in s.metrics.iter().filter(|m| m.path.contains("_to_painted")) {
            assert!(!m.gated, "{}", m.path);
        }
        let check = Check::Eq("env.present", json!(DEFAULT_PRESENT));
        assert!(s.checks.contains(&check));
        assert!(check
            .failure(&json!({ "env": { "present": DEFAULT_PRESENT } }))
            .is_none());
        assert!(check
            .failure(&json!({ "env": { "present": "neither" } }))
            .is_some());
        assert_eq!(DEFAULT_PRESENT == "eager", cfg!(windows));
    }

    #[test]
    fn every_default_suite_is_on_the_mock() {
        for s in mock_suites() {
            assert_eq!(s.source, Source::Mock, "{}", s.name);
            let joined = s.args.join(" ");
            assert!(!joined.contains("scratch"), "{}: {joined}", s.name);
            assert!(!joined.contains("isolated"), "{}: {joined}", s.name);
            assert!(!joined.contains("--perf-out"), "{}", s.name);
        }
    }

    /// The expected group and lane counts come from the scenario the suite runs on, never
    /// a literal.
    #[test]
    fn no_suite_hard_codes_twelve() {
        for s in all_mock_suites() {
            let Some(i) = s.args.iter().position(|a| a == "--scenario") else {
                continue;
            };
            let scenario = s.args[i + 1].as_str();
            let want_groups = json!(groups_in(scenario));
            let want_lanes = json!(lanes_in(scenario));
            for c in &s.checks {
                match c {
                    Check::Eq("expanded_groups" | "groups", v) => {
                        assert_eq!(v, &want_groups, "{}", s.name)
                    }
                    Check::Eq("lanes_shown", v) => assert_eq!(v, &want_lanes, "{}", s.name),
                    _ => {}
                }
            }
            if let Some(j) = s.args.iter().position(|a| a == "--expanded") {
                assert_eq!(s.args[j + 1], all_groups(scenario), "{}", s.name);
            }
        }
        assert_eq!(groups_in("large"), 12);
        assert_eq!(groups_in("scale"), 11);
        assert_eq!(lanes_in("scale"), 62);
    }

    /// The argument vectors the recorded baselines were measured with.
    #[test]
    fn existing_suite_args_are_unchanged() {
        let expected: &[(&str, &str)] = &[
        ("rail-startup-normal", "perf startup --view rail --scenario normal"),
        ("rail-startup-large", "perf startup --view rail --scenario large"),
        ("focus-startup-large", "perf startup --view focus --scenario large"),
        ("rail-live-large", "perf live --view rail --scenario large --expanded proj-01,proj-02,proj-03,proj-04,proj-05,proj-06,proj-07,proj-08,proj-09,proj-10,proj-11,proj-12 --tick-ms 250 --seconds 10"),
        ("rail-idle-reduced", "perf live --view rail --scenario large --expanded proj-01,proj-02,proj-03,proj-04,proj-05,proj-06,proj-07,proj-08,proj-09,proj-10,proj-11,proj-12 --tick-ms 0 --seconds 10 --reduced-motion"),
        ("rail-idle-pulsing", "perf live --view rail --scenario large --expanded proj-01,proj-02,proj-03,proj-04,proj-05,proj-06,proj-07,proj-08,proj-09,proj-10,proj-11,proj-12 --tick-ms 0 --seconds 10"),
        ("focus-live-large", "perf live --view focus --scenario large --expanded proj-01,proj-02,proj-03,proj-04,proj-05,proj-06,proj-07,proj-08,proj-09,proj-10,proj-11,proj-12 --tick-ms 250 --seconds 10"),
        ("grid-live-large", "perf live --view grid --scenario large --expanded proj-01,proj-02,proj-03,proj-04,proj-05,proj-06,proj-07,proj-08,proj-09,proj-10,proj-11,proj-12 --tick-ms 250 --seconds 10"),
        ("all-surfaces", "perf startup --view focus --scenario large --all-surfaces"),
        ("board", "perf board --view board --scenario large"),
        ("diff", "perf diff --scenario large"),
        ("rail-drag", "perf drag --view rail --scenario large"),
        ("focus-typing-mock", "perf typing --terminals mock --keys 300 --runs 1"),
        ("focus-smoke-mock", "smoke --terminals mock"),
        ];
        // The recorded suites come first, in their order; the scale suites follow.
        let all = mock_suites();
        assert!(all.len() > expected.len());
        for (s, (name, line)) in all.iter().zip(expected) {
            assert_eq!(s.name, *name);
            assert_eq!(s.args.join(" "), *line, "{name}");
        }
    }

    /// The scale-world suites, in table order.
    const NEW_SUITES: [&str; 9] = [
        "focus-switch-warm",
        "focus-switch-cold",
        "focus-typing-scale",
        "focus-typing-dense",
        "focus-typing-dense-stream",
        "focus-typing-dense-hover",
        "rail-scroll-scale",
        "focus-resize",
        "soak-scale",
    ];

    fn any_suite(name: &str) -> Suite {
        all_mock_suites()
            .into_iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("no suite {name}"))
    }

    #[test]
    fn new_suites_names_and_metric_paths_are_unique() {
        let all = all_mock_suites();
        let mut names: Vec<_> = all.iter().map(|s| s.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all.len());
        for name in NEW_SUITES {
            assert!(names.contains(&name), "{name}");
        }
        for s in &all {
            let mut paths: Vec<_> = s.metrics.iter().map(|m| m.path.as_str()).collect();
            paths.sort();
            paths.dedup();
            assert_eq!(paths.len(), s.metrics.len(), "{}", s.name);
            assert!(!s.checks.is_empty(), "{}", s.name);
        }
    }

    /// Every default suite can fail the gate; only an opt-in suite may report alone.
    #[test]
    fn every_default_suite_gates_something() {
        for s in mock_suites() {
            assert!(!s.opt_in, "{}", s.name);
            assert!(s.metrics.iter().any(|m| m.gated), "{}", s.name);
        }
        let hover = any_suite("focus-typing-dense-hover");
        assert!(hover.metrics.iter().all(|m| !m.gated));
    }

    #[test]
    fn new_suites_carry_scenario_and_vsync_checks() {
        let vsync = Check::Eq("env.vsync", json!(VSYNC_MODE));
        for name in NEW_SUITES {
            let s = any_suite(name);
            assert_eq!(s.source, Source::Mock, "{name}");
            assert!(
                s.args.windows(2).any(|w| w == ["--scenario", SCALE]),
                "{name}"
            );
            let scenario = s.checks.iter().any(
                |c| matches!(c, Check::Eq("scenario" | "env.scenario", v) if v == &json!(SCALE)),
            );
            assert!(scenario, "{name}");
            assert_eq!(s.checks.contains(&vsync), cfg!(windows), "{name}");
        }
    }

    #[test]
    fn ungated_reports_a_metric_without_gating_it() {
        let s = any_suite("rail-scroll-scale");
        assert_eq!(gated(&s), ["group_renders_per_frame.mean"]);
        assert!(s
            .metrics
            .iter()
            .any(|m| m.path == "draw.p50_ms" && !m.gated));
        let all_on = Suite::new(
            "x",
            vec![],
            vec![m("a", Unit::Ms), m("b", Unit::Ms)],
            vec![],
            Source::Mock,
        )
        .ungated(&["b"]);
        assert_eq!(gated(&all_on), ["a"]);
    }

    #[test]
    #[should_panic(expected = "x: no metric c")]
    fn ungated_refuses_a_path_the_suite_lacks() {
        let _ =
            Suite::new("x", vec![], vec![m("a", Unit::Ms)], vec![], Source::Mock).ungated(&["c"]);
    }

    #[test]
    fn the_suites_with_nothing_stable_to_gate_are_opt_in() {
        let opt_in: Vec<&str> = all_mock_suites()
            .iter()
            .filter(|s| s.opt_in)
            .map(|s| s.name)
            .collect();
        assert_eq!(
            opt_in,
            [
                "focus-switch-warm",
                "focus-switch-cold",
                "focus-typing-scale",
                "focus-typing-dense-hover",
                "focus-resize",
                "soak-scale",
            ]
        );
        let soak = any_suite("soak-scale");
        assert_eq!(soak.timeout_s, Some(SOAK_TIMEOUT_S));
        assert!(mock_suites().iter().all(|s| s.timeout_s.is_none()));
    }

    #[test]
    fn soak_slope_metric_is_os_optional() {
        let s = any_suite("soak-scale");
        assert!(gated(&s).is_empty());
        let slope = metric(&s, "soak.slope_mib_per_min");
        assert!(slope.os_optional);
        assert_eq!(slope.unit, Unit::MibPerMin);
        // A null slope (memory unreadable on this OS) is reported, not missing.
        let report = json!({ "soak": { "slope_mib_per_min": null } });
        assert!(slope.reported_by(&report));
        assert!(!slope.reported_by(&json!({ "soak": {} })));
        let source = Check::IsString("soak.memory_source");
        assert!(s.checks.contains(&source));
        assert!(source
            .failure(&json!({ "soak": { "memory_source": "unsupported" } }))
            .is_none());
        assert!(source
            .failure(&json!({ "soak": { "memory_source": null } }))
            .is_some());
    }

    #[test]
    fn unit_floors_include_mib_per_min_and_count() {
        assert_eq!(Unit::MibPerMin.floor(), 0.5);
        assert_eq!(Unit::Count.floor(), 0.5);
        assert_eq!(Unit::MibPerMin.label(), "MiB/min");
        assert_eq!(Unit::Count.label(), "count");
    }

    #[test]
    fn suite_timeout_overrides_the_global_timeout() {
        assert_eq!(any_suite("soak-scale").timeout_or(180), SOAK_TIMEOUT_S);
        assert_eq!(any_suite("board").timeout_or(180), 180);
        assert_eq!(any_suite("board").timeout(30).timeout_or(180), 30);
    }

    #[test]
    fn the_scale_suites_ask_for_what_they_check() {
        let warm = any_suite("focus-switch-warm");
        assert!(warm.checks.contains(&Check::Eq("cold_opens", json!(0))));
        let cold = any_suite("focus-switch-cold");
        assert!(cold
            .checks
            .contains(&Check::Eq("cold_opens", json!(SWITCHES))));
        assert!(cold.args.windows(2).any(|w| w == ["--mode", "cold"]));
        assert!(gated(&cold).is_empty());
        assert!(cold
            .metrics
            .iter()
            .any(|m| m.path == "switch.to_painted.p50_ms"));
        let dense = any_suite("focus-typing-dense");
        assert!(dense.args.windows(2).any(|w| w == ["--screen", "dense"]));
        assert!(dense.args.windows(2).any(|w| w == ["--font-size", "8"]));
        assert_eq!(
            gated(&dense),
            [
                "runs[repeat=0].hops.ui_read_to_presented.p50",
                "runs[repeat=0].hops.ui_prepaint_start_to_paint_end.p50",
                "runs[repeat=0].values.rows_rebuilt_per_key",
            ]
        );
        let hover = any_suite("focus-typing-dense-hover");
        assert!(hover.args.contains(&"--pointer-over-pane".to_string()));
        assert!(hover
            .metrics
            .iter()
            .any(|m| m.path == "counters.link_row_scans"));
        let typing = any_suite("focus-typing-scale");
        assert!(typing.args.windows(2).any(|w| w == ["--load-panes", "3"]));
        assert_eq!(
            typing.args.join(" "),
            format!(
                "perf typing --terminals mock --scenario scale --expanded {} --tick-ms 250 --load-panes 3 --keys 300 --runs 1",
                all_groups(SCALE)
            )
        );
        let scroll = any_suite("rail-scroll-scale");
        assert!(scroll
            .checks
            .contains(&Check::Eq("lanes_shown", json!(lanes_in(SCALE)))));
        let resize = any_suite("focus-resize");
        assert!(resize.args.windows(2).any(|w| w == ["--steps", "30"]));
    }

    #[test]
    fn p95s_and_refresh_bound_frame_deltas_are_reported_not_gated() {
        for s in all_mock_suites() {
            for m in &s.metrics {
                if m.path.contains("p95") || m.path.starts_with("frame_deltas") {
                    assert!(!m.gated, "{} {}", s.name, m.path);
                }
            }
        }
    }

    fn metric<'a>(s: &'a Suite, path: &str) -> &'a Metric {
        s.metrics
            .iter()
            .find(|m| m.path == path)
            .unwrap_or_else(|| panic!("{}: no {path}", s.name))
    }

    fn gated(s: &Suite) -> Vec<&str> {
        s.metrics
            .iter()
            .filter(|m| m.gated)
            .map(|m| m.path.as_str())
            .collect()
    }

    #[test]
    fn group_render_rates_are_steady_while_ticking_and_lower_when_idle() {
        for (name, better) in [
            ("rail-live-large", Better::Steady),
            ("focus-live-large", Better::Steady),
            ("rail-idle-pulsing", Better::Lower),
        ] {
            let s = suite(name);
            let rate = metric(&s, "live.group_renders_per_s");
            assert_eq!(rate.better, better, "{name}");
            assert!(rate.gated, "{name}");
        }
    }

    #[test]
    fn the_busy_live_suites_keep_their_metrics() {
        for name in ["rail-live-large", "focus-live-large"] {
            assert_eq!(
                gated(&suite(name)),
                [
                    "live.cpu_percent_of_one_core",
                    "live.group_renders_per_s",
                    "tick_cost.apply.p50_ms",
                    "tick_cost.draw.p50_ms",
                    "memory_after_live.private_working_set_mib",
                ],
                "{name}"
            );
        }
        assert_eq!(
            gated(&suite("rail-idle-reduced")),
            ["live.cpu_percent_of_one_core"]
        );
    }

    #[test]
    fn idle_pulsing_gates_group_renders_and_reports_cpu() {
        let s = suite("rail-idle-pulsing");
        assert!(s.args.windows(2).any(|w| w == ["--tick-ms", "0"]));
        assert!(s.args.windows(2).any(|w| w == ["--view", "rail"]));
        assert!(s.args.windows(2).any(|w| w[0] == "--expanded"));
        assert!(!s.args.contains(&"--reduced-motion".to_string()));
        assert_eq!(gated(&s), ["live.group_renders_per_s"]);
        // The pulses still pace frames at the display rate: CPU is information.
        let cpu = metric(&s, "live.cpu_percent_of_one_core");
        assert!(!cpu.gated);
        for c in [
            Check::Eq("reduced_motion", json!(false)),
            Check::Eq("tick_ms", json!(0)),
            Check::Eq("expanded_groups", json!(groups_in("large"))),
            Check::Eq("view", json!("rail")),
        ] {
            assert!(s.checks.contains(&c), "{c:?}");
        }
    }

    #[test]
    fn all_surfaces_gates_memory_with_every_surface_shown() {
        let s = suite("all-surfaces");
        assert_eq!(
            s.args,
            args(&[
                "perf",
                "startup",
                "--view",
                "focus",
                "--scenario",
                "large",
                "--all-surfaces"
            ])
        );
        assert_eq!(gated(&s), ["memory_all_surfaces.private_working_set_mib"]);
        let mem = metric(&s, "memory_all_surfaces.private_working_set_mib");
        assert_eq!((mem.unit, mem.budget), (Unit::Mib, Some(MEMORY_BUDGET_MIB)));
        let show = metric(&s, "board.first_show_ms");
        assert!(!show.gated);
        for c in [
            Check::Eq("scenario", json!("large")),
            Check::Eq("view", json!("focus")),
            Check::Eq("reduced_motion", json!(false)),
            Check::True("all_surfaces.board_shown"),
            Check::True("all_surfaces.toast_shown"),
        ] {
            assert!(s.checks.contains(&c), "{c:?}");
        }
        let ok = json!({
            "scenario": "large", "view": "focus", "reduced_motion": false, "env": demand(),
            "all_surfaces": { "board_shown": true, "toast_shown": true, "menu": false },
        });
        assert!(s.failures(&ok).is_empty());
        let no_board = json!({
            "scenario": "large", "view": "focus", "reduced_motion": false, "env": demand(),
            "all_surfaces": { "board_shown": false, "toast_shown": true },
        });
        assert_eq!(s.failures(&no_board).len(), 1);
    }

    #[test]
    fn the_live_runs_open_every_large_group_and_check_they_did() {
        assert_eq!(
            all_groups("large"),
            "proj-01,proj-02,proj-03,proj-04,proj-05,proj-06,proj-07,proj-08,proj-09,proj-10,proj-11,proj-12"
        );
        assert_eq!(all_groups("scale").split(',').count(), 11);
        assert_eq!(all_groups("scale").split(',').next_back(), Some("proj-11"));
        let live = suite("rail-live-large");
        assert!(live.args.windows(2).any(|w| w[0] == "--expanded"));
        assert!(live
            .checks
            .contains(&Check::Eq("expanded_groups", json!(groups_in("large")))));
        let idle = suite("rail-idle-reduced");
        assert!(idle.args.contains(&"--reduced-motion".to_string()));
        assert!(idle.args.windows(2).any(|w| w == ["--tick-ms", "0"]));
        assert!(idle
            .checks
            .contains(&Check::Eq("reduced_motion", json!(true))));
        assert_eq!(idle.metrics[0].budget, Some(IDLE_CPU_BUDGET_PCT));
    }

    #[test]
    fn a_live_report_echoing_its_configuration_passes_its_checks() {
        let report = json!({
            "scenario": "large", "view": "rail", "tick_ms": 250,
            "reduced_motion": false, "expanded_groups": groups_in("large"), "env": demand()
        });
        assert!(suite("rail-live-large").failures(&report).is_empty());
        // A system setting that forced reduced motion is caught, not measured.
        let forced = json!({
            "scenario": "large", "view": "rail", "tick_ms": 250,
            "reduced_motion": true, "expanded_groups": groups_in("large"), "env": demand()
        });
        let f = suite("rail-live-large").failures(&forced);
        assert_eq!(
            f,
            vec!["reduced_motion should be false, got true".to_string()]
        );
    }

    #[test]
    fn loaded_suites_are_report_only_with_no_gated_metric() {
        let all = loaded_suites(
            Source::IsolatedPatched,
            Some("D:/scratch/keitora-herdr.exe"),
        );
        let names: Vec<&str> = all.iter().map(|s| s.name).collect();
        assert_eq!(names, LOADED_SUITES);
        for s in &all {
            assert!(
                s.is_report_only() && s.class == Class::ReportOnly,
                "{}",
                s.name
            );
            assert!(s.metrics.iter().all(|m| !m.gated), "{}", s.name);
            assert!(!s.opt_in, "{}", s.name);
            // Every hop's percentiles and hitch counts.
            for h in ["t0_to_painted", "ui_read_to_presented"] {
                for f in [
                    "p50",
                    "p95",
                    "p99",
                    "max",
                    "over_16_7",
                    "over_33",
                    "over_100",
                ] {
                    let path = hop(h, f);
                    assert!(
                        s.metrics.iter().any(|m| m.path == path),
                        "{} {path}",
                        s.name
                    );
                }
                assert_eq!(metric(s, &hop(h, "p99")).budget, Some(50.0));
                assert_eq!(metric(s, &hop(h, "max")).budget, Some(150.0));
                assert_eq!(metric(s, &hop(h, "p50")).budget, None);
            }
            for p in [
                "runs[repeat=0].values.repeats_flagged",
                "process.self.page_faults",
                "counters.pane_wakes",
                "counters.hist.pump_visible_us.p95",
                "counters.hist.stream_send_lock_wait_us.p95",
                "counters.hist.stream_reader_lock_wait_us.p95",
            ] {
                assert!(s.metrics.iter().any(|m| m.path == p), "{} {p}", s.name);
            }
            // The injector's lateness: every percentile, never budgeted.
            for p in ["p50", "p95", "p99", "max"] {
                assert_eq!(
                    metric(s, &hop("injector_late", p)).budget,
                    None,
                    "{}",
                    s.name
                );
            }
            // A flagged repeat is a result under load, not a broken run.
            assert!(
                !s.checks
                    .iter()
                    .any(|c| matches!(c, Check::Eq("runs[repeat=0].values.repeats_flagged", _))),
                "{}",
                s.name
            );
            assert!(s
                .checks
                .contains(&Check::AtLeast("runs[repeat=0].values.repeats_pooled", 1.0)));
            assert!(s
                .checks
                .contains(&Check::Eq("env.present", json!(DEFAULT_PRESENT))));
        }
        // The same app runs as the unloaded counterparts.
        assert_eq!(all[0].args, suite("focus-typing-mock").args);
        assert_eq!(all[1].args, any_suite("focus-typing-scale").args);
        let iso = &all[2];
        assert_eq!(
            iso.args.join(" "),
            "perf typing --terminals isolated-patched --keys 500 --runs 3 --pane-agent \
             fake-redraw --herdr-patched-bin D:/scratch/keitora-herdr.exe"
        );
        assert!(iso
            .checks
            .contains(&Check::Eq("env.pane_agent", json!("fake-redraw"))));
        let echo = hop("stdin_to_echo_frame", "p99");
        assert_eq!(metric(iso, &echo).budget, None);
        assert!(!all[0].metrics.iter().any(|m| m.path == echo));
        // The isolated one only on the private server.
        let mock_only = loaded_suites(Source::Mock, None);
        assert_eq!(mock_only.len(), 2);
        assert_eq!(loaded_suites(Source::ScaleHome, None).len(), 2);
        // Every other suite stays gated.
        assert!(all_mock_suites().iter().all(|s| s.class == Class::Gated));
        assert!(live_suites(Source::IsolatedPatched, None)
            .iter()
            .chain(&live_suites(Source::ScaleHome, None))
            .all(|s| s.class == Class::Gated));
    }

    #[test]
    fn a_load_label_is_appended_and_checked() {
        let s = &loaded_suites(Source::Mock, None)[0];
        let l = with_load_label(s, "cpu:16");
        assert_eq!(&l.args[..s.args.len()], &s.args[..]);
        assert_eq!(&l.args[s.args.len()..], ["--load-label", "cpu:16"]);
        let ok = json!({ "env": { "load_profile": "cpu:16" } });
        let other = json!({ "env": { "load_profile": "cpu:8" } });
        let check = Check::Eq("env.load_profile", json!("cpu:16"));
        assert!(l.checks.contains(&check));
        assert_eq!(check.failure(&ok), None);
        assert!(check.failure(&other).is_some());
        assert!(check
            .failure(&json!({ "env": { "load_profile": null } }))
            .is_some());
    }

    #[test]
    fn checks_name_what_failed() {
        let r = json!({
            "a": true, "n": 0.0, "s": "x", "drag": {"error": "no header"}, "k": 3
        });
        assert_eq!(Check::True("a").failure(&r), None);
        assert_eq!(
            Check::True("b").failure(&r),
            Some("b should be true, got nothing".into())
        );
        // 0.0 in a report equals a 0 in the table.
        assert_eq!(Check::Eq("n", json!(0)).failure(&r), None);
        assert_eq!(Check::Eq("s", json!("x")).failure(&r), None);
        assert!(Check::Eq("s", json!("y")).failure(&r).is_some());
        assert_eq!(
            Check::Absent("drag.error").failure(&r),
            Some("drag.error should be absent, got \"no header\"".into())
        );
        assert_eq!(Check::Absent("drag.other").failure(&r), None);
        assert_eq!(Check::AtLeast("k", 1.0).failure(&r), None);
        assert!(Check::AtLeast("k", 4.0).failure(&r).is_some());
        assert!(Check::AtLeast("s", 1.0).failure(&r).is_some());
        assert_eq!(Check::AtMost("k", 4.0).failure(&r), None);
        assert_eq!(Check::AtMost("n", 0.0).failure(&r), None);
        assert_eq!(
            Check::AtMost("k", 1.0).failure(&r),
            Some("k should be at most 1, got 3".into())
        );
        assert!(Check::AtMost("s", 1.0).failure(&r).is_some());
        assert!(Check::AtMost("missing", 1.0).failure(&r).is_some());
    }

    #[test]
    fn a_flagged_typing_repeat_breaks_the_run() {
        let s = suite("focus-typing-mock");
        let env = json!({ "present": DEFAULT_PRESENT, "vsync": VSYNC_MODE });
        let ok = json!({"env": env, "runs": [{"repeat": 0, "values": {"repeats_flagged": 0.0, "repeats_pooled": 1.0}}]});
        assert!(s.failures(&ok).is_empty());
        let flagged = json!({"env": env, "runs": [{"repeat": 0, "values": {"repeats_flagged": 1.0, "repeats_pooled": 0.0}}]});
        assert_eq!(s.failures(&flagged).len(), 2);
    }

    /// A rail-drag report that passes every check and has every gated metric.
    fn drag_report() -> Value {
        json!({
            "groups": groups_in("large"), "order_saved": true, "env": demand(),
            "draw": {"n": 300, "p50_ms": 1.2, "p95_ms": 2.0},
            "frame_deltas": {"n": 300, "p50_ms": 4.1, "p95_ms": 4.3}
        })
    }

    #[test]
    fn a_clean_run_passes_and_hands_back_its_report() {
        let s = suite("rail-drag");
        let text = drag_report().to_string();
        assert_eq!(check_run(&s, Some(0), Some(&text)), Ok(drag_report()));
    }

    #[test]
    fn a_failed_exit_or_a_missing_or_bad_report_is_broken() {
        let s = suite("rail-drag");
        let text = drag_report().to_string();
        assert!(check_run(&s, Some(2), Some(&text))
            .unwrap_err()
            .contains("out of date"));
        assert_eq!(
            check_run(&s, Some(101), Some(&text)).unwrap_err(),
            "the app exited with Some(101)"
        );
        assert_eq!(
            check_run(&s, None, Some(&text)).unwrap_err(),
            "the app exited with None"
        );
        assert_eq!(
            check_run(&s, Some(0), None).unwrap_err(),
            "the app wrote no report"
        );
        assert!(check_run(&s, Some(0), Some("{"))
            .unwrap_err()
            .starts_with("the report isn't JSON"));
    }

    #[test]
    fn a_missing_gated_metric_breaks_the_run_and_a_missing_info_one_does_not() {
        let s = suite("rail-drag");
        let mut r = drag_report();
        r["draw"].as_object_mut().unwrap().remove("p50_ms");
        assert_eq!(
            check_run(&s, Some(0), Some(&r.to_string())).unwrap_err(),
            "the run is broken: gated metric draw.p50_ms is missing"
        );
        let mut r = drag_report();
        r["draw"].as_object_mut().unwrap().remove("p95_ms");
        assert!(check_run(&s, Some(0), Some(&r.to_string())).is_ok());
    }

    /// The drag suite with one more gated metric, OS-optional or not.
    fn with_memory(os_optional: bool) -> Suite {
        let mut s = suite("rail-drag");
        let mem = m("memory_after_load.memory_mib", Unit::Mib);
        s.metrics
            .push(if os_optional { mem.os_optional() } else { mem });
        s
    }

    #[test]
    fn os_optional_null_is_na_and_never_fails() {
        let s = with_memory(true);
        let mut r = drag_report();
        r["memory_after_load"] = json!({ "memory_mib": null, "memory_source": "unsupported" });
        assert!(check_run(&s, Some(0), Some(&r.to_string())).is_ok());
        r["memory_after_load"]["memory_mib"] = json!(80.0);
        assert!(check_run(&s, Some(0), Some(&r.to_string())).is_ok());
    }

    #[test]
    fn missing_gated_metric_still_fails() {
        // OS-optional excuses an explicit null, never an absent path.
        let s = with_memory(true);
        let r = drag_report();
        assert_eq!(
            check_run(&s, Some(0), Some(&r.to_string())).unwrap_err(),
            "the run is broken: gated metric memory_after_load.memory_mib is missing"
        );
        // Without the mark, a null is as missing as an absent path.
        let s = with_memory(false);
        let mut r = drag_report();
        r["memory_after_load"] = json!({ "memory_mib": null });
        assert!(check_run(&s, Some(0), Some(&r.to_string()))
            .unwrap_err()
            .contains("gated metric memory_after_load.memory_mib is missing"));
    }

    #[test]
    fn process_metrics_are_info_only() {
        for path in ["process.self.cpu_ms", "process.server.memory_mib"] {
            assert!(!m(path, Unit::Ms).gated, "{path}");
            assert!(!info(path, Unit::Ms).gated, "{path}");
        }
        assert!(m("counters.dir_reads", Unit::Ms).gated);
        for s in mock_suites() {
            for metric in s.metrics.iter().filter(|x| x.path.starts_with("process.")) {
                assert!(!metric.gated, "{} {}", s.name, metric.path);
            }
        }
        // A suite whose only report lacks every process metric still passes its check.
        let mut s = suite("rail-drag");
        s.metrics.push(m("process.self.page_faults", Unit::Ms));
        assert!(check_run(&s, Some(0), Some(&drag_report().to_string())).is_ok());
    }

    #[test]
    fn a_drag_that_never_started_is_broken() {
        let s = suite("rail-drag");
        let mut r = drag_report();
        r["draw"] = Value::Null;
        let e = check_run(&s, Some(0), Some(&r.to_string())).unwrap_err();
        assert!(e.contains("draw.n should be at least 1"), "{e}");
        assert!(e.contains("gated metric draw.p50_ms is missing"), "{e}");
        let mut r = drag_report();
        r["frame_deltas"]["n"] = json!(0);
        let e = check_run(&s, Some(0), Some(&r.to_string())).unwrap_err();
        assert!(e.contains("frame_deltas.n should be at least 1"), "{e}");
    }

    #[test]
    fn floors_grow_with_the_unit_noise() {
        assert!(Unit::Ms.floor() < Unit::StartupMs.floor());
        assert_eq!(Unit::Mib.floor(), 1.0);
    }

    #[test]
    fn the_live_suites_exist_only_when_asked_for_and_pass_the_patched_bin() {
        assert!(live_suites(Source::Mock, None).is_empty());
        let mut ps = live_suites(Source::IsolatedPatched, Some("D:/scratch/herdr.exe"));
        assert_eq!(ps.len(), 1);
        let p = ps.remove(0);
        assert!(p
            .args
            .windows(2)
            .any(|w| w == ["--herdr-patched-bin", "D:/scratch/herdr.exe"]));
        assert!(p
            .metrics
            .iter()
            .any(|m| m.path.ends_with("stdin_to_echo_frame.p50")));
        let bare = live_suites(Source::IsolatedPatched, None).remove(0);
        assert!(!bare.args.contains(&"--herdr-patched-bin".to_string()));
    }

    fn scale_home(name: &str) -> Suite {
        live_suites(Source::ScaleHome, None)
            .into_iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{name}"))
    }

    #[test]
    fn startup_phase_names_unique() {
        let mut names = SCALE_HOME_PHASES.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), SCALE_HOME_PHASES.len());
        for suite in ["startup-scale-home-rail", "startup-scale-home-focus"] {
            let s = scale_home(suite);
            let mut paths: Vec<&str> = s.metrics.iter().map(|m| m.path.as_str()).collect();
            let n = paths.len();
            paths.sort_unstable();
            paths.dedup();
            assert_eq!(paths.len(), n, "{suite}");
        }
    }

    #[test]
    fn scale_home_suite_metrics_and_checks_match_the_plan() {
        let all = live_suites(Source::ScaleHome, Some("D:/scratch/ignored.exe"));
        let names: Vec<&str> = all.iter().map(|s| s.name).collect();
        let mut want = SCALE_HOME_SUITES.to_vec();
        want.push(SCALE_HOME_RESUME);
        assert_eq!(names, want);
        for s in &all {
            assert_eq!(s.source, Source::ScaleHome);
            // The runner adds the home and the server: never in the suite's own args.
            for flag in ["--home", "--herdr-patched-bin", "--perf-out", "--scenario"] {
                assert!(!s.args.iter().any(|a| a == flag), "{} {flag}", s.name);
            }
            assert_eq!(s.opt_in, s.name == SCALE_HOME_RESUME, "{}", s.name);
            assert_eq!(
                s.prepare.is_some(),
                s.name == SCALE_HOME_RESUME,
                "{}",
                s.name
            );
        }
        let gated = |s: &Suite| -> Vec<String> {
            s.metrics
                .iter()
                .filter(|m| m.gated)
                .map(|m| m.path.clone())
                .collect()
        };
        let groups = json!(11);
        for (name, view) in [
            ("startup-scale-home-rail", "rail"),
            ("startup-scale-home-focus", "focus"),
        ] {
            let s = scale_home(name);
            assert_eq!(&s.args[..4], ["perf", "startup", "--view", view]);
            assert_eq!(s.args[5], all_groups(SCALE));
            let (first, budget) = if view == "focus" {
                (
                    "startup.first_frame_after_live_open_ms",
                    SCALE_HOME_FOCUS_FIRST_FRAME_AFTER_LIVE_OPEN_BUDGET_MS,
                )
            } else {
                (
                    "startup.first_frame_ms",
                    SCALE_HOME_RAIL_FIRST_FRAME_BUDGET_MS,
                )
            };
            assert_eq!(
                gated(&s),
                vec![first, "startup.loaded_ms", "memory_after_load.memory_mib"]
            );
            let first_metric = s.metrics.iter().find(|m| m.path == first).unwrap();
            assert_eq!(first_metric.budget, Some(budget), "{name}");
            assert_eq!(first_metric.unit, Unit::StartupMs, "{name}");
            if view == "focus" {
                assert!(
                    s.metrics
                        .iter()
                        .any(|m| m.path == "startup.first_frame_ms" && !m.gated),
                    "focus reports the raw first frame"
                );
            }
            for p in SCALE_HOME_PHASES {
                let path = format!("startup.phases.{p}");
                assert!(
                    s.metrics.iter().any(|m| m.path == path && !m.gated),
                    "{path}"
                );
            }
            for p in [
                "startup.status_publisher_open_ms",
                "counters.dir_reads",
                "counters.discover_walks",
            ] {
                assert!(s.metrics.iter().any(|m| m.path == p && !m.gated), "{p}");
            }
            let ok = json!({
                "scenario": "home", "view": view, "expanded_groups": 11, "groups": groups,
            });
            assert!(s.failures(&ok).is_empty(), "{:?}", s.failures(&ok));
            let mock = json!({
                "scenario": "scale", "view": view, "expanded_groups": 11, "groups": 11,
            });
            assert!(!s.failures(&mock).is_empty());
        }

        let live = scale_home("live-scale-home-rail");
        assert!(live
            .args
            .windows(2)
            .any(|w| w == ["--seconds", LIVE_SECONDS]));
        assert_eq!(gated(&live), vec!["memory_after_live.memory_mib"]);
        for p in [
            "live.cpu_percent_of_one_core",
            "live.group_renders_per_s",
            "counters.herdr_spawns",
            "counters.sqlite_opens",
            "counters.toml_parses",
            "counters.dir_reads",
            "counters.discover_walks",
            "counters.events_per_subscriber",
            "counters.hist.worker_queue_wait_us.p50",
            "counters.hist.worker_queue_wait_us.p95",
        ] {
            assert!(live.metrics.iter().any(|m| m.path == p && !m.gated), "{p}");
        }

        let ss = scale_home("session-start-scale-home");
        assert_eq!(ss.args, ["perf", "session-start", "--launches", "5"]);
        assert_eq!(gated(&ss), vec!["warm_total_ms.p50"]);
        assert!(ss.timeout_s.is_some());
        let good = json!({
            "run": "session-start", "scenario": "home", "launches": 5, "ok": true,
            "home_server_stop": {"pid_gone": true, "job_empty": true},
        });
        assert!(ss.failures(&good).is_empty(), "{:?}", ss.failures(&good));
        let leaked = json!({
            "run": "session-start", "scenario": "home", "launches": 5, "ok": true,
            "home_server_stop": {"pid_gone": true, "job_empty": false},
        });
        assert!(!ss.failures(&leaked).is_empty());

        let r = scale_home(SCALE_HOME_RESUME);
        assert_eq!(
            r.args,
            ["perf", "resume", "--phase", "boot", "--sessions", "12"]
        );
        assert_eq!(
            r.prepare.as_deref().unwrap(),
            ["perf", "resume", "--phase", "seed", "--sessions", "12"]
        );
        assert_eq!(
            gated(&r),
            vec!["resume.all_resumed_ms", "resume.per_lane_ms.p50"]
        );
        // Pairing is checked; the alternating check is gone; overlap is reported, not checked.
        let checked: Vec<String> = r.checks.iter().map(|c| format!("{c:?}")).collect();
        assert!(
            checked.iter().any(|c| c.contains("resume.paired")),
            "{checked:?}"
        );
        assert!(
            checked.iter().all(|c| !c.contains("alternates")),
            "{checked:?}"
        );
        assert!(
            checked.iter().all(|c| !c.contains("max_overlap")),
            "{checked:?}"
        );
        for path in [
            "resume.paired",
            "resume.max_overlap",
            "resume.user_launch_ms",
            "resume.herdr_spawns_per_s",
            "resume.final_cap",
        ] {
            let in_metrics = r.metrics.iter().any(|m| m.path == path);
            assert_eq!(in_metrics, path != "resume.paired", "{path}");
        }
        assert!(r.metrics.iter().all(|m| !m.path.contains("alternates")));
        assert_eq!(metric(&r, "resume.herdr_spawns_per_s").unit, Unit::PerSec);
        assert_eq!(metric(&r, "resume.final_cap").unit, Unit::Count);
        // Opt-in, baselined, gated on the run's total and its per-lane median.
        assert!(r.opt_in && r.baselined);
        assert_eq!(
            gated(&r),
            vec!["resume.all_resumed_ms", "resume.per_lane_ms.p50"]
        );
        assert!(r.timeout_s.unwrap() > ss.timeout_s.unwrap());
        let resumed = json!({
            "run": "resume", "scenario": "home", "ok": true,
            "resume": {"sessions": 12, "lanes_started": 12, "paired": true,
                       "failed": 0, "suspended": 0, "user_launch_blocked_ms": 71.0},
            "home_server_stop": {"pid_gone": true, "job_empty": true},
        });
        assert!(
            r.failures(&resumed).is_empty(),
            "{:?}",
            r.failures(&resumed)
        );
        let mut blocked = resumed.clone();
        blocked["resume"]["user_launch_blocked_ms"] = json!(600.0);
        assert!(
            !r.failures(&blocked).is_empty(),
            "a launch kept waiting past the limit fails the run"
        );
        let suspended = json!({
            "run": "resume", "scenario": "home", "ok": true,
            "resume": {"sessions": 12, "lanes_started": 12, "paired": true,
                       "failed": 0, "suspended": 1, "user_launch_blocked_ms": 71.0},
            "home_server_stop": {"pid_gone": true, "job_empty": true},
        });
        assert!(!r.failures(&suspended).is_empty());
    }

    #[test]
    fn memory_metrics_are_os_optional() {
        for s in live_suites(Source::ScaleHome, None) {
            for m in &s.metrics {
                assert_eq!(
                    m.os_optional,
                    is_memory_path(&m.path),
                    "{} {}",
                    s.name,
                    m.path
                );
            }
        }
    }
}
