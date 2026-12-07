//! `perf session-start` (a `--features perf` build, on a Test home only): how long a session
//! launch takes, from the click to the pane's first painted frame, and where the time goes.
//!
//! `keitora-harness perf session-start --home DIR [--launches N] [--lane group/lane]` runs a
//! plan for [`session_smoke::run`] over the app's [`AppDriver`]: the home's server comes up,
//! then N times the lane is launched, its pane's first Snapshot shows, a frame is painted, and
//! the session is terminated and its pane ends; then every session stops and the server stops.
//! The agents are the home's fakes. Launch 1 is the cold one, 2..N are warm.
//!
//! Each launch is split by named stamps ([`STAMPS`]), taken through the probe counters'
//! stamp sink, which this run replaces with [`record`] (every occurrence, in order): the
//! launch call, the backend's pane create, the agent's run and its first sighting, the
//! session's binding, the pane stream's open, the first Snapshot on screen and the painted
//! frame. The stamps are unkeyed, so this run must never overlap a recovery: concurrent
//! resumes stamp their own moments by lane (see `resume_perf`), and those would interleave
//! with a launch's. The herdr CLI calls a launch makes are the `herdr_spawns` counter's delta across
//! it. [`session_start_json`] derives the report's numbers from those, without the app.

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpui_kit::{App, Entity};
use serde_json::{json, Value};

use keitora_app::boot::{Scenario, ScenarioCtx};
use keitora_app::harness::focus::probe::Wake;
use keitora_app::harness::focus::FocusShell;
use keitora_app::harness::model::AppModel;
use keitora_core::run::RunSettings;
use keitora_live::ServerLanes;

use crate::session_smoke::{self, AppDriver, Op, SessionSmokeRun, SmokePlace};
use crate::stats::{max, min, p50, round3};
use keitora_probe::duration_ms;

/// A session launch's stamps, in the order they happen.
pub const STAMPS: [&str; 8] = [
    "session_launch",
    "host_create",
    "run_agent",
    "wait_seen",
    "bind_as",
    "pipe_open",
    "first_snapshot",
    "first_painted",
];

/// The stages between consecutive stamps, as the report names them.
pub const STAGES: [(&str, &str, &str); 7] = [
    ("launch_to_create", "session_launch", "host_create"),
    ("create_to_run_agent", "host_create", "run_agent"),
    ("run_agent_to_seen", "run_agent", "wait_seen"),
    ("seen_to_bound", "wait_seen", "bind_as"),
    ("bound_to_pipe_open", "bind_as", "pipe_open"),
    ("pipe_open_to_snapshot", "pipe_open", "first_snapshot"),
    ("snapshot_to_painted", "first_snapshot", "first_painted"),
];

/// Every stamp the sink heard since it was last cleared, in order.
static RECORDED: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(Vec::new());

/// Every keyed stamp the keyed sink heard since it was last cleared, in order.
static RECORDED_KEYED: Mutex<Vec<(&'static str, String, Instant)>> = Mutex::new(Vec::new());

/// The stamp sink a timed run installs: appends every stamp with the moment it came.
pub fn record(name: &'static str) {
    if let Ok(mut r) = RECORDED.lock() {
        r.push((name, Instant::now()));
    }
}

/// The keyed sink a timed run installs: appends every keyed stamp with its key and the
/// moment it came (several lanes stamp the same name at once, so the key tells them apart).
pub fn record_keyed(name: &'static str, key: &str) {
    if let Ok(mut r) = RECORDED_KEYED.lock() {
        r.push((name, key.to_string(), Instant::now()));
    }
}

/// Install [`record`] as the process's stamp sink (replacing the startup phases') and
/// [`record_keyed`] as its keyed sink.
pub fn install_sink() {
    keitora_app::harness::stamps::set_sink(Some(record));
    keitora_app::harness::stamps::set_keyed_sink(Some(record_keyed));
}

/// Forget every stamp heard so far, keyed or not.
pub fn clear_recorded() {
    if let Ok(mut r) = RECORDED.lock() {
        r.clear();
    }
    if let Ok(mut r) = RECORDED_KEYED.lock() {
        r.clear();
    }
}

/// Every stamp heard so far, oldest first.
pub fn recorded() -> Vec<(&'static str, Instant)> {
    RECORDED.lock().map(|r| r.clone()).unwrap_or_default()
}

/// Every keyed stamp heard so far (name, key, moment), oldest first.
pub fn recorded_keyed() -> Vec<(&'static str, String, Instant)> {
    RECORDED_KEYED.lock().map(|r| r.clone()).unwrap_or_default()
}

/// The `herdr_spawns` counter now (0 in a build without the counters).
pub fn herdr_spawns() -> u64 {
    keitora_app::harness::counters::snapshot()
        .counter("herdr_spawns")
        .unwrap_or(0)
}

/// The timed launches of a run: each one's stamps (as offsets from the log's start) and
/// its herdr calls.
#[derive(Clone, Debug)]
pub struct LaunchLog {
    origin: Instant,
    /// The counter as the launch in progress began.
    herdr_at_begin: u64,
    pub launches: Vec<Vec<(&'static str, Duration)>>,
    pub herdr_calls: Vec<u64>,
}

impl Default for LaunchLog {
    fn default() -> Self {
        LaunchLog::new()
    }
}

impl LaunchLog {
    pub fn new() -> Self {
        LaunchLog {
            origin: Instant::now(),
            herdr_at_begin: 0,
            launches: Vec::new(),
            herdr_calls: Vec::new(),
        }
    }

    /// A launch begins with the herdr counter at `herdr_now` (the caller empties the stamp
    /// sink and reads [`herdr_spawns`]).
    pub fn begin(&mut self, herdr_now: u64) {
        self.herdr_at_begin = herdr_now;
    }

    /// The launch's frame is painted: its `stamps` (from [`recorded`]) and its herdr calls
    /// up to the counter at `herdr_now` are kept.
    pub fn end(&mut self, stamps: Vec<(&'static str, Instant)>, herdr_now: u64) {
        let origin = self.origin;
        self.launches.push(
            stamps
                .into_iter()
                .map(|(n, at)| (n, at.saturating_duration_since(origin)))
                .collect(),
        );
        self.herdr_calls
            .push(herdr_now.saturating_sub(self.herdr_at_begin));
    }
}

/// The run's plan: the server, then per launch the launch, its first Snapshot, a painted
/// frame, the terminate and the pane's end; then stop every session, check none is left,
/// and stop the server.
pub(crate) fn plan(launches: usize) -> Vec<(Cow<'static, str>, Op)> {
    let mut p = vec![("server_ready".into(), Op::Ready)];
    for i in 1..=launches {
        for (name, op) in [
            ("launch", Op::Launch),
            ("first_snapshot", Op::Attached),
            ("first_painted", Op::Painted),
            ("terminate", Op::Terminate),
            ("pane_ended", Op::Ended),
        ] {
            p.push((format!("{name}_{i}").into(), op));
        }
    }
    p.extend([
        ("stop_all".into(), Op::StopAll),
        ("all_offline".into(), Op::AllOffline),
        ("server_stop".into(), Op::Shutdown),
    ]);
    p
}

/// The first `name` stamp of a launch, in milliseconds from the log's start.
fn at(launch: &[(&str, Duration)], name: &str) -> Option<f64> {
    launch
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, d)| duration_ms(*d))
}

/// The report's numbers from each launch's stamps and herdr calls: `launch_ms` (the launch
/// call to the painted frame, per launch; `null` when either stamp is missing),
/// `cold_total_ms` (launch 1), `warm_total_ms` (launches 2..N), the `stages` between
/// consecutive stamps over the warm launches, `herdr_calls`, and the stamps each launch
/// missed.
pub fn session_start_json(launches: &[Vec<(&str, Duration)>], herdr: &[u64]) -> Value {
    let total = |l: &[(&str, Duration)]| -> Option<f64> {
        Some(round3(at(l, "first_painted")? - at(l, "session_launch")?))
    };
    let launch_ms: Vec<Option<f64>> = launches.iter().map(|l| total(l)).collect();
    let warm: Vec<f64> = launch_ms.iter().skip(1).flatten().copied().collect();
    let mut stages = serde_json::Map::new();
    for (name, from, to) in STAGES {
        let deltas: Vec<f64> = launches
            .iter()
            .skip(1)
            .filter_map(|l| Some(round3(at(l, to)? - at(l, from)?)))
            .collect();
        stages.insert(
            name.into(),
            json!({ "p50_ms": p50(&deltas).map(round3), "max_ms": max(&deltas) }),
        );
    }
    let calls: Vec<f64> = herdr.iter().map(|&c| c as f64).collect();
    let missing: Vec<Vec<&str>> = launches
        .iter()
        .map(|l| {
            STAMPS
                .into_iter()
                .filter(|s| !l.iter().any(|(n, _)| n == s))
                .collect()
        })
        .collect();
    json!({
        "launch_ms": launch_ms,
        "cold_total_ms": launch_ms.first().copied().flatten(),
        "warm_total_ms": {
            "p50": p50(&warm).map(round3),
            "max": max(&warm),
            "min": min(&warm),
        },
        "stages": stages,
        "herdr_calls": { "per_launch": herdr, "p50": p50(&calls) },
        "missing_stamps": missing,
    })
}

/// The session-start run's report: the session run's `report` (its steps, the servers, `ok`)
/// with this run's name and numbers.
pub fn finish_report(report: &mut Value, launches: usize, log: &LaunchLog) {
    report["run"] = json!("session-start");
    let Some(obj) = report.as_object_mut() else {
        return;
    };
    obj.insert("scenario".into(), json!("home"));
    obj.insert("launches".into(), json!(launches));
    if let Value::Object(numbers) = session_start_json(&log.launches, &log.herdr_calls) {
        obj.extend(numbers);
    }
}

// ── The app's run ────────────────────────────────────────────────────────────

/// `perf session-start` as a [`Scenario`]: on the Test home at `root`, `launches` launches
/// of `lane` (or the active project's first available worktree), its report to `out` too.
pub struct SessionStart {
    root: PathBuf,
    launches: usize,
    lane: Option<(String, String)>,
    out: Option<PathBuf>,
    place: RefCell<Option<SmokePlace>>,
}

impl SessionStart {
    pub fn new(
        root: PathBuf,
        launches: usize,
        lane: Option<(String, String)>,
        out: Option<PathBuf>,
    ) -> Self {
        SessionStart {
            root,
            launches,
            lane,
            out,
            place: RefCell::new(None),
        }
    }
}

impl Scenario for SessionStart {
    fn unthrottled(&self) -> bool {
        true
    }

    /// It runs on a Test home only, checked before anything starts.
    fn prepare(&self, lanes: Option<&ServerLanes>, settings: &RunSettings) -> Result<(), String> {
        if let Some(lanes) = lanes {
            let place = SmokePlace::on(&self.root, lanes, settings.spawn_env.pairs())
                .map_err(|e| format!("session start: {e}"))?;
            *self.place.borrow_mut() = Some(place);
        }
        Ok(())
    }

    /// The stamps go to this run's recorder (the run reports no startup phases).
    fn init(&self, cx: &mut App) {
        crate::platform_frames::record(cx);
        install_sink();
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        let place = self.place.borrow_mut().take();
        let model = ctx.model.clone();
        match session_smoke::run_parts(ctx, place, self.lane.clone(), self.out.clone()) {
            Some((shell, run)) => {
                let launches = self.launches;
                AppModel::when_loaded(&model, cx, move |cx| start(shell, run, launches, cx));
            }
            None => {
                eprintln!(
                    "keitora-harness: session start: the home's terminal server is not set up"
                );
                session_smoke::fail();
                cx.quit();
            }
        }
    }

    fn exit_code(&self) -> i32 {
        i32::from(session_smoke::failed())
    }
}

/// Run the timed launches in the shown focus view, then report and quit.
fn start(shell: Entity<FocusShell>, run: SessionSmokeRun, launches: usize, cx: &mut App) {
    cx.spawn(async move |cx| {
        let report = match session_smoke::pick_lane(&run).await {
            Ok(lane) => {
                let name = format!("{}/{}", lane.key, lane.worktree);
                let wake = Wake::new(&shell, cx);
                let mut d =
                    AppDriver::new(cx, shell.clone(), wake, &run, lane).timing(LaunchLog::new());
                let mut r =
                    session_smoke::run(&mut d, &name, &session_smoke::token(), &plan(launches))
                        .await;
                let log = d.take_log().unwrap_or_default();
                finish_report(&mut r, launches, &log);
                r
            }
            Err(e) => json!({
                "run": "session-start", "scenario": "home", "error": e, "ok": false,
            }),
        };
        if report["ok"] != json!(true) {
            session_smoke::fail();
        }
        session_smoke::write_report(&run, &report);
        shell.update(cx, |s, cx| s.shutdown(cx));
        cx.update(|cx| cx.quit());
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_smoke::{Driver, ServerId, StopFacts};
    use futures::executor::block_on;

    fn ms_d(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// One launch whose stamps start at `t0` ms and step by the given gaps.
    fn launch(t0: u64, gaps: [u64; 7]) -> Vec<(&'static str, Duration)> {
        let mut t = t0;
        let mut v = vec![(STAMPS[0], ms_d(t))];
        for (i, g) in gaps.iter().enumerate() {
            t += g;
            v.push((STAMPS[i + 1], ms_d(t)));
        }
        v
    }

    #[test]
    fn session_start_stage_deltas_from_known_stamps() {
        let launches = vec![
            launch(0, [100, 100, 100, 100, 100, 100, 100]),
            launch(1_000, [10, 20, 30, 40, 50, 60, 70]),
            launch(2_000, [30, 40, 50, 60, 70, 80, 90]),
        ];
        let v = session_start_json(&launches, &[9, 4, 4]);
        // Stages are over the warm launches only (2 and 3).
        assert_eq!(
            v["stages"]["launch_to_create"],
            json!({ "p50_ms": 20.0, "max_ms": 30.0 })
        );
        assert_eq!(v["stages"]["create_to_run_agent"]["p50_ms"], json!(30.0));
        assert_eq!(v["stages"]["run_agent_to_seen"]["max_ms"], json!(50.0));
        assert_eq!(v["stages"]["seen_to_bound"]["p50_ms"], json!(50.0));
        assert_eq!(v["stages"]["bound_to_pipe_open"]["p50_ms"], json!(60.0));
        assert_eq!(v["stages"]["pipe_open_to_snapshot"]["p50_ms"], json!(70.0));
        assert_eq!(
            v["stages"]["snapshot_to_painted"],
            json!({ "p50_ms": 80.0, "max_ms": 90.0 })
        );
        assert_eq!(v["stages"].as_object().unwrap().len(), STAGES.len());
        assert_eq!(v["launch_ms"], json!([700.0, 280.0, 420.0]));
        assert_eq!(v["missing_stamps"], json!([[], [], []]));
        // A launch that missed a stamp says so, and its stage is left out.
        let mut short = launches.clone();
        short[2].retain(|(n, _)| *n != "pipe_open");
        let v = session_start_json(&short, &[9, 4, 4]);
        assert_eq!(v["missing_stamps"][2], json!(["pipe_open"]));
        assert_eq!(
            v["stages"]["bound_to_pipe_open"],
            json!({ "p50_ms": 50.0, "max_ms": 50.0 })
        );
        // No painted frame: no total for that launch.
        short[1].retain(|(n, _)| *n != "first_painted");
        let v = session_start_json(&short, &[9, 4, 4]);
        assert_eq!(v["launch_ms"][1], Value::Null);
    }

    #[test]
    fn cold_and_warm_split() {
        let launches = vec![
            launch(0, [200; 7]),
            launch(5_000, [10; 7]),
            launch(6_000, [20; 7]),
            launch(7_000, [30; 7]),
        ];
        let v = session_start_json(&launches, &[1, 1, 1, 1]);
        assert_eq!(v["cold_total_ms"], json!(1_400.0));
        assert_eq!(
            v["warm_total_ms"],
            json!({ "p50": 140.0, "max": 210.0, "min": 70.0 })
        );
        // One launch: cold only, no warm numbers.
        let v = session_start_json(&launches[..1], &[1]);
        assert_eq!(v["cold_total_ms"], json!(1_400.0));
        assert_eq!(
            v["warm_total_ms"],
            json!({ "p50": null, "max": null, "min": null })
        );
        assert_eq!(v["stages"]["launch_to_create"]["p50_ms"], Value::Null);
    }

    #[test]
    fn herdr_calls_per_launch_from_counter_deltas() {
        let mut log = LaunchLog::new();
        let t = log.origin;
        for (before, after) in [(10, 17), (17, 21), (21, 25)] {
            log.begin(before);
            log.end(
                vec![("session_launch", t), ("first_painted", t + ms_d(50))],
                after,
            );
        }
        assert_eq!(log.herdr_calls, vec![7, 4, 4]);
        assert_eq!(
            log.launches[0],
            vec![("session_launch", ms_d(0)), ("first_painted", ms_d(50))]
        );
        let v = session_start_json(&log.launches, &log.herdr_calls);
        assert_eq!(
            v["herdr_calls"],
            json!({ "per_launch": [7, 4, 4], "p50": 4.0 })
        );
        // A counter that went backwards (a reset) is no calls, never an underflow.
        log.begin(30);
        log.end(Vec::new(), 2);
        assert_eq!(log.herdr_calls.last(), Some(&0));
    }

    #[test]
    fn plan_has_the_expected_steps_in_order() {
        let p = plan(2);
        let names: Vec<&str> = p.iter().map(|(n, _)| n.as_ref()).collect();
        assert_eq!(
            names,
            [
                "server_ready",
                "launch_1",
                "first_snapshot_1",
                "first_painted_1",
                "terminate_1",
                "pane_ended_1",
                "launch_2",
                "first_snapshot_2",
                "first_painted_2",
                "terminate_2",
                "pane_ended_2",
                "stop_all",
                "all_offline",
                "server_stop",
            ]
        );
        let ops: Vec<Op> = p.iter().map(|(_, o)| *o).collect();
        assert_eq!(ops[0], Op::Ready);
        assert_eq!(
            &ops[1..6],
            &[
                Op::Launch,
                Op::Attached,
                Op::Painted,
                Op::Terminate,
                Op::Ended
            ]
        );
        assert_eq!(&ops[11..], &[Op::StopAll, Op::AllOffline, Op::Shutdown]);
        assert_eq!(plan(5).len(), 1 + 5 * 5 + 3);
        // No echo, no restart, no background step: launches only.
        assert!(!plan(10)
            .iter()
            .any(|(_, o)| matches!(o, Op::Echo | Op::Restart | Op::Background)));
    }

    /// A driver that records the order of its calls; painting is a no-op.
    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        gen: u64,
    }

    impl Driver for Fake {
        async fn live_server(&mut self) -> Result<Option<ServerId>, String> {
            Ok(None)
        }
        async fn ready(&mut self) -> Result<(), String> {
            self.calls.push("ready".into());
            Ok(())
        }
        fn home_server(&self) -> Option<ServerId> {
            None
        }
        async fn launch(&mut self) -> Result<u64, String> {
            self.gen += 1;
            self.calls.push(format!("launch {}", self.gen));
            Ok(self.gen)
        }
        async fn restart(&mut self) -> Result<u64, String> {
            Err("not in this plan".into())
        }
        async fn terminate(&mut self) -> Result<(), String> {
            self.calls.push("terminate".into());
            Ok(())
        }
        async fn attached(&mut self, gen: u64) -> Result<(), String> {
            self.calls.push(format!("attached {gen}"));
            Ok(())
        }
        async fn painted(&mut self) -> Result<(), String> {
            self.calls.push("painted".into());
            Ok(())
        }
        async fn echo(&mut self, _: &str) -> Result<Duration, String> {
            Err("not in this plan".into())
        }
        async fn ended(&mut self) -> Result<(), String> {
            self.calls.push("ended".into());
            Ok(())
        }
        fn terminated_on_disk(&self) -> Result<bool, String> {
            Ok(true)
        }
        async fn stop_all(&mut self) -> Result<(), String> {
            self.calls.push("stop_all".into());
            Ok(())
        }
        async fn all_offline(&mut self) -> Result<bool, String> {
            Ok(true)
        }
        async fn shutdown(&mut self) -> Result<StopFacts, String> {
            self.calls.push("shutdown".into());
            Ok(StopFacts {
                pid_gone: true,
                job_empty: true,
            })
        }
        async fn background(&mut self) -> Result<String, String> {
            Err("not in this plan".into())
        }
        async fn background_off(&mut self) -> Result<(), String> {
            Ok(())
        }
        async fn dump_pane(&mut self, _: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
    }

    #[test]
    fn painted_op_follows_attached() {
        let mut d = Fake::default();
        let mut r = block_on(session_smoke::run(
            &mut d,
            "proj-01/proj-01",
            "e2e-x",
            &plan(2),
        ));
        assert_eq!(r["ok"], json!(true), "{r:#}");
        assert_eq!(
            d.calls,
            [
                "ready",
                "launch 1",
                "attached 1",
                "painted",
                "terminate",
                "ended",
                "launch 2",
                "attached 2",
                "painted",
                "terminate",
                "ended",
                "stop_all",
                "shutdown",
            ]
        );
        let steps = r["steps"].as_array().unwrap();
        let at = |name: &str| steps.iter().position(|s| s["step"] == json!(name)).unwrap();
        assert_eq!(at("first_painted_1"), at("first_snapshot_1") + 1);
        assert_eq!(at("first_painted_2"), at("first_snapshot_2") + 1);
        // The report is the session-start one, with the smoke's fields kept.
        finish_report(&mut r, 2, &LaunchLog::new());
        assert_eq!(r["run"], json!("session-start"));
        assert_eq!(r["scenario"], json!("home"));
        assert_eq!(r["launches"], json!(2));
        assert_eq!(r["home_server_stop"]["pid_gone"], json!(true));
        assert!(r.get("warm_total_ms").is_some() && r.get("steps").is_some());
    }
}
