//! The suites: which app run each one is, which numbers it is judged on, and
//! which report fields prove the run did what it was asked.
//!
//! This table is the one place a suite's arguments, metric paths, units, floors,
//! budgets and checks live; `tools/keitora-perf/baselines.json` holds only the values.

use serde_json::{json, Value};

use crate::gate::Better;
use crate::path::{lookup, value_at};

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
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Unit::Ms | Unit::StartupMs => "ms",
            Unit::Mib => "MiB",
            Unit::CpuPct => "%cpu",
            Unit::PerSec => "/s",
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
    /// The plan's absolute budget for it, if it has one (shown, never enforced:
    /// the 10% regression gate is the failing rule).
    pub budget: Option<f64>,
}

impl Metric {
    fn budget(mut self, b: f64) -> Self {
        self.budget = Some(b);
        self
    }

    fn steady(mut self) -> Self {
        self.better = Better::Steady;
        self
    }
}

/// A gated metric, lower is better.
fn m(path: &str, unit: Unit) -> Metric {
    Metric {
        path: path.to_string(),
        unit,
        better: Better::Lower,
        gated: true,
        budget: None,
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
}

impl Suite {
    /// Every failed check on `report`.
    pub fn failures(&self, report: &Value) -> Vec<String> {
        self.checks
            .iter()
            .filter_map(|c| c.failure(report))
            .collect()
    }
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
            .filter(|m| m.gated && lookup(&report, &m.path).is_none())
            .map(|m| format!("gated metric {} is missing", m.path)),
    );
    if failures.is_empty() {
        Ok(report)
    } else {
        Err(format!("the run is broken: {}", failures.join("; ")))
    }
}

/// The large scenario's twelve projects, so every group is open.
pub fn large_all_groups() -> String {
    (1..=12)
        .map(|p| format!("proj-{p:02}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn startup(name: &'static str, view: &'static str, scenario: &'static str) -> Suite {
    Suite {
        name,
        args: args(&["perf", "startup", "--view", view, "--scenario", scenario]),
        metrics: vec![
            m("startup.first_frame_ms", Unit::StartupMs).budget(FIRST_FRAME_BUDGET_MS),
            m("startup.loaded_ms", Unit::StartupMs),
            m("memory_after_load.private_working_set_mib", Unit::Mib),
        ],
        checks: vec![
            Check::Eq("scenario", json!(scenario)),
            Check::Eq("view", json!(view)),
            Check::Eq("reduced_motion", json!(false)),
        ],
        source: Source::Mock,
    }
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
    view: &'static str,
    tick_ms: u64,
    reduced: bool,
    metrics: Vec<Metric>,
) -> Suite {
    let all = large_all_groups();
    let tick = tick_ms.to_string();
    let mut a = args(&[
        "perf",
        "live",
        "--view",
        view,
        "--scenario",
        "large",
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
    Suite {
        name,
        args: a,
        metrics,
        checks: vec![
            Check::Eq("scenario", json!("large")),
            Check::Eq("view", json!(view)),
            Check::Eq("tick_ms", json!(tick_ms)),
            Check::Eq("reduced_motion", json!(reduced)),
            Check::Eq("expanded_groups", json!(12)),
        ],
        source: Source::Mock,
    }
}

fn typing(name: &'static str, terminals: &str, keys: &str, runs: &str, source: Source) -> Suite {
    let hop = |h: &str, p: &str| format!("runs[repeat=0].hops.{h}.{p}");
    Suite {
        name,
        args: args(&[
            "perf",
            "typing",
            "--terminals",
            terminals,
            "--keys",
            keys,
            "--runs",
            runs,
        ]),
        metrics: vec![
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
        checks: vec![
            Check::Eq("runs[repeat=0].values.repeats_flagged", json!(0)),
            Check::AtLeast("runs[repeat=0].values.repeats_pooled", 1.0),
            // The present mode the baselines were measured in (the app's default).
            Check::Eq("env.present", json!(DEFAULT_PRESENT)),
        ],
        source,
    }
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

/// The platform checks every mock suite carries on Windows (the harness's platform):
/// the patched platform's vsync mode, and that the pulses present.
fn platform_checks(mut suites: Vec<Suite>) -> Vec<Suite> {
    if cfg!(windows) {
        for s in &mut suites {
            s.checks.push(Check::Eq("env.vsync", json!(VSYNC_MODE)));
            if s.name == "rail-idle-pulsing" {
                s.checks
                    .push(Check::AtLeast("live.presents_per_s", PULSING_PRESENTS_MIN));
            }
        }
    }
    suites
}

/// The default set: everything on the mock, nothing touches herdr.
pub fn mock_suites() -> Vec<Suite> {
    platform_checks(unchecked_mock_suites())
}

fn unchecked_mock_suites() -> Vec<Suite> {
    let smoke = |p: &str| format!("lanes[lane=1].select_search.{p}");
    vec![
        startup("rail-startup-normal", "rail", "normal"),
        startup("rail-startup-large", "rail", "large"),
        startup("focus-startup-large", "focus", "large"),
        live("rail-live-large", "rail", 250, false, busy_metrics()),
        live("rail-idle-reduced", "rail", 0, true, idle_reduced_metrics()),
        {
            let mut s = live(
                "rail-idle-pulsing",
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
            s
        },
        live("focus-live-large", "focus", 250, false, busy_metrics()),
        // The grid's four cached panes under the same live rail.
        live("grid-live-large", "grid", 250, false, busy_metrics()),
        Suite {
            name: "all-surfaces",
            args: args(&[
                "perf",
                "startup",
                "--view",
                "focus",
                "--scenario",
                "large",
                "--all-surfaces",
            ]),
            metrics: vec![
                m("memory_all_surfaces.private_working_set_mib", Unit::Mib)
                    .budget(MEMORY_BUDGET_MIB),
                // The board's load, moved to its first show when the board is built
                // lazily, so the cost is seen moving rather than vanishing.
                info("board.first_show_ms", Unit::StartupMs),
            ],
            checks: vec![
                Check::Eq("scenario", json!("large")),
                Check::Eq("view", json!("focus")),
                Check::Eq("reduced_motion", json!(false)),
                Check::True("all_surfaces.board_shown"),
                Check::True("all_surfaces.toast_shown"),
            ],
            source: Source::Mock,
        },
        Suite {
            name: "board",
            args: args(&["perf", "board", "--view", "board", "--scenario", "large"]),
            metrics: vec![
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
            checks: vec![
                Check::Eq("scenario", json!("large")),
                Check::Eq("reduced_motion", json!(false)),
                Check::Eq("tasks_changed.failed", json!(0)),
                Check::Absent("drag.error"),
                Check::AtLeast("dispatch_menu.opened", 1.0),
                Check::True("tag_filter.keys_reached_the_field"),
            ],
            source: Source::Mock,
        },
        Suite {
            name: "diff",
            args: args(&["perf", "diff", "--scenario", "large"]),
            metrics: vec![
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
            checks: vec![
                Check::Eq("scenario", json!("large")),
                Check::Eq("reduced_motion", json!(false)),
                Check::Absent("error"),
                Check::Eq("files", json!(400)),
                Check::Eq("long_rows", json!(20000)),
                Check::AtLeast("scroll.inline.draw.n", 1.0),
            ],
            source: Source::Mock,
        },
        Suite {
            name: "rail-drag",
            args: args(&["perf", "drag", "--view", "rail", "--scenario", "large"]),
            metrics: vec![
                // Pinned to the display's refresh interval by construction.
                info("frame_deltas.p50_ms", Unit::Ms),
                info("frame_deltas.p95_ms", Unit::Ms),
                m("draw.p50_ms", Unit::Ms),
                info("draw.p95_ms", Unit::Ms),
            ],
            checks: vec![
                Check::Eq("groups", json!(12)),
                Check::True("order_saved"),
                // The drag started and frames were counted.
                Check::AtLeast("draw.n", 1.0),
                Check::AtLeast("frame_deltas.n", 1.0),
            ],
            source: Source::Mock,
        },
        typing("focus-typing-mock", "mock", "300", "1", Source::Mock),
        Suite {
            name: "focus-smoke-mock",
            args: args(&["smoke", "--terminals", "mock"]),
            metrics: vec![
                m(&smoke("select_copy.move_to_paint_ms.p50"), Unit::Ms),
                info(&smoke("select_copy.move_to_paint_ms.p95"), Unit::Ms),
                info(&smoke("search.older.jump_to_highlight_ms"), Unit::Ms),
            ],
            checks: vec![
                Check::True("steps_ok"),
                Check::True("clean"),
                Check::True("lanes[lane=1].select_search.ok"),
            ],
            source: Source::Mock,
        },
    ]
}

/// The opt-in live typing suite for `source`, or `None` for the mock.
/// `patched_bin` is passed through to the app for the private server.
pub fn live_suite(source: Source, patched_bin: Option<&str>) -> Option<Suite> {
    match source {
        Source::Mock => None,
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
            Some(s)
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
        for s in mock_suites() {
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

    #[test]
    fn suite_names_and_metric_paths_are_unique_and_every_suite_gates_something() {
        let all = mock_suites();
        let mut names: Vec<_> = all.iter().map(|s| s.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all.len());
        for s in &all {
            let mut paths: Vec<_> = s.metrics.iter().map(|m| m.path.as_str()).collect();
            paths.sort();
            paths.dedup();
            assert_eq!(paths.len(), s.metrics.len(), "{}", s.name);
            assert!(s.metrics.iter().any(|m| m.gated), "{}", s.name);
            assert!(!s.checks.is_empty(), "{}", s.name);
        }
    }

    #[test]
    fn p95s_and_refresh_bound_frame_deltas_are_reported_not_gated() {
        for s in mock_suites() {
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
            Check::Eq("expanded_groups", json!(12)),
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
            large_all_groups(),
            "proj-01,proj-02,proj-03,proj-04,proj-05,proj-06,proj-07,proj-08,proj-09,proj-10,proj-11,proj-12"
        );
        let live = suite("rail-live-large");
        assert!(live.args.windows(2).any(|w| w[0] == "--expanded"));
        assert!(live
            .checks
            .contains(&Check::Eq("expanded_groups", json!(12))));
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
            "reduced_motion": false, "expanded_groups": 12, "env": demand()
        });
        assert!(suite("rail-live-large").failures(&report).is_empty());
        // A system setting that forced reduced motion is caught, not measured.
        let forced = json!({
            "scenario": "large", "view": "rail", "tick_ms": 250,
            "reduced_motion": true, "expanded_groups": 12, "env": demand()
        });
        let f = suite("rail-live-large").failures(&forced);
        assert_eq!(
            f,
            vec!["reduced_motion should be false, got true".to_string()]
        );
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
            "groups": 12, "order_saved": true, "env": demand(),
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
        assert!(live_suite(Source::Mock, None).is_none());
        let p = live_suite(Source::IsolatedPatched, Some("D:/scratch/herdr.exe")).unwrap();
        assert!(p
            .args
            .windows(2)
            .any(|w| w == ["--herdr-patched-bin", "D:/scratch/herdr.exe"]));
        assert!(p
            .metrics
            .iter()
            .any(|m| m.path.ends_with("stdin_to_echo_frame.p50")));
        let bare = live_suite(Source::IsolatedPatched, None).unwrap();
        assert!(!bare.args.contains(&"--herdr-patched-bin".to_string()));
    }
}
