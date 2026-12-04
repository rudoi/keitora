//! `perf resume` (a `--features perf` build, on a Test home only): what a reboot costs a
//! user with many live sessions. Two processes make one measured run, because the app must
//! really start again:
//!
//! - `--phase seed`: the home's server comes up, and N fake-agent sessions are launched on
//!   the first N available lanes in rail order (each waits for its pane's first Snapshot).
//!   The run then quits with every session live: no stop, no server stop. The server runs in
//!   the run's kill-on-close Job, so it ends with the process and every lane's live flag
//!   stays on disk (`sessions/fake.rs` pins that over the fake host).
//! - `--phase boot`: the app starts again on the same home, and its recovery resumes those
//!   sessions on a new server. The run times that recovery through the stamp sink (every
//!   occurrence of `recovery_boot`, `recovery_resuming`, `resume_one_start`/`_done` and
//!   `recovery_healthy`), and from the first non-healthy recovery snapshot tries a user
//!   launch of a spare lane every [`PROBE_EVERY`]: a refusal must be the recovering one, and
//!   the first admitted launch ends the probe (its session is terminated). Then every session
//!   stops and the server stops, as `session-start` ends.
//!
//! [`resume_numbers`] derives the report's numbers from the stamps, without the app.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::{App, Entity};
use serde_json::{json, Value};

use keitora_app::boot::{Scenario, ScenarioCtx};
use keitora_app::harness::focus::probe::Wake;
use keitora_app::harness::focus::FocusShell;
use keitora_app::harness::rail::RailView;
use keitora_core::run::RunSettings;
use keitora_live::ServerLanes;
use keitora_surfaces::{ProjectOverview, RecoveryItemState, RecoveryPhase, WorktreeStatus};

use crate::cli::ResumePhase;
use crate::session_smoke::{
    self, backend_error, AppDriver, Driver, Lane, Op, SessionSmokeRun, SmokePlace,
};
use crate::session_start::{install_sink, recorded};
use crate::stats::{ms_f64, p50, p95};

/// How often the user-launch probe tries a launch while recovery runs.
pub const PROBE_EVERY: Duration = Duration::from_millis(250);
/// How often the recovery snapshot is read while waiting on its phase.
const PHASE_POLL: Duration = Duration::from_millis(50);
/// How long the recovery may take to start once the app is up.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the whole recovery (the headroom wait and every resume) may take.
const RECOVERY_TIMEOUT: Duration = Duration::from_secs(480);
/// The refusal a user launch gets while recovery runs (the backend's own words).
pub const RECOVERING: &str = "the session server is recovering";

/// The boot's closing steps: the server (and the spare lane shown), then stop everything.
const BOOT_PLAN: [(&str, Op); 4] = [
    ("server_ready", Op::Ready),
    ("stop_all", Op::StopAll),
    ("all_offline", Op::AllOffline),
    ("server_stop", Op::Shutdown),
];

/// What one try of the user-launch probe found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    /// The launch went through (its generation).
    Admitted(u64),
    /// Refused because recovery runs: try again.
    Refused,
    /// Any other answer: the run is broken.
    Broken(String),
}

/// Judge one probe launch's result: only the recovering refusal is a refusal.
pub fn probe_outcome(r: Result<u64, String>) -> Probe {
    match r {
        Ok(gen) => Probe::Admitted(gen),
        Err(e) if e.contains(RECOVERING) => Probe::Refused,
        Err(e) => Probe::Broken(e),
    }
}

/// The first `n` available lanes in rail order across projects.
pub fn seed_lanes(overview: &[ProjectOverview], n: usize) -> Result<Vec<Lane>, String> {
    let lanes: Vec<Lane> = available(overview).take(n).collect();
    if lanes.len() < n {
        return Err(format!(
            "the home has {} available lanes, the run needs {n}",
            lanes.len()
        ));
    }
    Ok(lanes)
}

/// The probe's lane: an available lane not among `seeded`, in the first project if it has
/// one (else the first in rail order after them).
pub fn spare_lane(overview: &[ProjectOverview], seeded: &[Lane]) -> Result<Lane, String> {
    let free: Vec<Lane> = available(overview)
        .filter(|l| !seeded.contains(l))
        .collect();
    let first_key = overview.first().map(|o| o.key.as_str());
    free.iter()
        .find(|l| Some(l.key.as_str()) == first_key)
        .or(free.first())
        .cloned()
        .ok_or_else(|| "the home has no spare lane for the user-launch probe".into())
}

fn available(overview: &[ProjectOverview]) -> impl Iterator<Item = Lane> + '_ {
    overview.iter().flat_map(|o| {
        o.worktrees
            .iter()
            .filter(|w| w.status == WorktreeStatus::Available)
            .map(|w| Lane {
                key: o.key.clone(),
                resolved: o.resolved_name.clone(),
                worktree: w.name.clone(),
            })
    })
}

/// What the stamps of one boot say.
#[derive(Clone, Debug, PartialEq)]
pub struct ResumeNumbers {
    /// `recovery_healthy` (the last one after the first `recovery_resuming`) minus
    /// `recovery_boot`.
    pub all_resumed_ms: Option<f64>,
    /// `recovery_resuming` minus `recovery_boot`: the memory-headroom wait and the reconcile.
    pub headroom_wait_ms: Option<f64>,
    /// Each lane's resume, `resume_one_done` minus its `resume_one_start` (when they
    /// alternate).
    pub per_lane_ms: Vec<f64>,
    /// The resume stamps came start, done, start, done (resumes ran one at a time).
    pub alternates: bool,
    /// The admitted user launch minus `recovery_boot`.
    pub user_launch_blocked_ms: Option<f64>,
}

/// The boot's numbers from its stamps (`(name, offset)`, every occurrence, in order) and the
/// moment the probe's launch was admitted (on the same clock).
pub fn resume_numbers(stamps: &[(&str, Duration)], admitted: Option<Duration>) -> ResumeNumbers {
    let first = |name: &str, after: Duration| {
        stamps
            .iter()
            .find(|(n, at)| *n == name && *at >= after)
            .map(|(_, at)| *at)
    };
    let boot = first("recovery_boot", Duration::ZERO);
    let resuming = boot.and_then(|b| first("recovery_resuming", b));
    let healthy = resuming.and_then(|r| {
        stamps
            .iter()
            .rev()
            .find(|(n, at)| *n == "recovery_healthy" && *at >= r)
            .map(|(_, at)| *at)
    });
    let resumes: Vec<&(&str, Duration)> = stamps
        .iter()
        .filter(|(n, _)| *n == "resume_one_start" || *n == "resume_one_done")
        .collect();
    // Nothing resumed is not an alternating run: the suite's check must fail it.
    let alternates = !resumes.is_empty()
        && resumes.len().is_multiple_of(2)
        && resumes.chunks(2).all(|p| {
            p[0].0 == "resume_one_start" && p[1].0 == "resume_one_done" && p[1].1 >= p[0].1
        });
    let per_lane_ms = if alternates {
        resumes.chunks(2).map(|p| ms_f64(p[1].1 - p[0].1)).collect()
    } else {
        Vec::new()
    };
    let since = |end: Option<Duration>| Some(ms_f64(end?.checked_sub(boot?)?));
    ResumeNumbers {
        all_resumed_ms: since(healthy),
        headroom_wait_ms: since(resuming),
        per_lane_ms,
        alternates,
        user_launch_blocked_ms: since(admitted),
    }
}

/// What the boot found besides its stamps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BootFacts {
    pub sessions: usize,
    /// Seeded lanes bound to a session once recovery was over.
    pub lanes_started: usize,
    /// The probe's refused tries.
    pub probe_attempts: u32,
    /// From the final recovery snapshot.
    pub failed: u32,
    pub suspended: usize,
}

/// The report's `resume` object.
pub fn resume_json(n: &ResumeNumbers, f: &BootFacts) -> Value {
    json!({
        "sessions": f.sessions,
        "lanes_started": f.lanes_started,
        "alternates": n.alternates,
        "all_resumed_ms": n.all_resumed_ms,
        "headroom_wait_ms": n.headroom_wait_ms,
        "per_lane_ms": {
            "n": n.per_lane_ms.len(),
            "p50": p50(&n.per_lane_ms),
            "p95": p95(&n.per_lane_ms),
            "max": n.per_lane_ms.iter().copied().reduce(f64::max),
        },
        "user_launch_blocked_ms": n.user_launch_blocked_ms,
        "probe_attempts": f.probe_attempts,
        "failed": f.failed,
        "suspended": f.suspended,
    })
}

// ── The app's run ────────────────────────────────────────────────────────────

/// `perf resume` as a [`Scenario`]: one phase on the Test home at `root`, `sessions`
/// sessions, its report to `out` too.
pub struct ResumeRun {
    root: PathBuf,
    phase: ResumePhase,
    sessions: usize,
    out: Option<PathBuf>,
    place: RefCell<Option<SmokePlace>>,
}

impl ResumeRun {
    pub fn new(root: PathBuf, phase: ResumePhase, sessions: usize, out: Option<PathBuf>) -> Self {
        ResumeRun {
            root,
            phase,
            sessions,
            out,
            place: RefCell::new(None),
        }
    }
}

/// The clock every stamp and the probe's admission are read on.
static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn origin() -> Instant {
    *ORIGIN.get_or_init(Instant::now)
}

impl Scenario for ResumeRun {
    fn unthrottled(&self) -> bool {
        true
    }

    /// It runs on a Test home only, checked before anything starts.
    fn prepare(&self, lanes: Option<&ServerLanes>, settings: &RunSettings) -> Result<(), String> {
        if let Some(lanes) = lanes {
            let place = SmokePlace::on(&self.root, lanes, settings.spawn_env.pairs())
                .map_err(|e| format!("resume: {e}"))?;
            *self.place.borrow_mut() = Some(place);
        }
        Ok(())
    }

    /// Every stamp from here on is recorded, before the backend (and its recovery) starts.
    fn init(&self, cx: &mut App) {
        crate::platform_frames::record(cx);
        origin();
        install_sink();
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        let place = self.place.borrow_mut().take();
        let rail = ctx.rail.clone();
        match session_smoke::run_parts(ctx, place, None, self.out.clone()) {
            Some((shell, run)) => {
                let (phase, n) = (self.phase, self.sessions);
                RailView::when_loaded(&rail, cx, move |cx| start(shell, run, phase, n, cx));
            }
            None => {
                eprintln!("keitora-harness: resume: the home's terminal server is not set up");
                session_smoke::fail();
                cx.quit();
            }
        }
    }

    fn exit_code(&self) -> i32 {
        i32::from(session_smoke::failed())
    }
}

/// Run the phase in the shown focus view, then report and quit.
fn start(
    shell: Entity<FocusShell>,
    run: SessionSmokeRun,
    phase: ResumePhase,
    n: usize,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let lanes = match run.keitora.projects.projects_overview().await {
            Ok(o) => seed_lanes(&o, n).and_then(|s| Ok((spare_lane(&o, &s)?, s))),
            Err(e) => Err(backend_error(e)),
        };
        let report = match lanes {
            Ok((spare, seeded)) => {
                let wake = Wake::new(&shell, cx);
                match phase {
                    ResumePhase::Seed => {
                        let first = seeded[0].clone();
                        let mut d = AppDriver::new(cx, shell.clone(), wake, &run, first);
                        seed(&mut d, &seeded).await
                    }
                    ResumePhase::Boot => {
                        let mut d = AppDriver::new(cx, shell.clone(), wake, &run, spare.clone());
                        boot(&mut d, &run, &seeded, &spare).await
                    }
                }
            }
            Err(e) => json!({ "run": "resume", "scenario": "home", "error": e, "ok": false }),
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

fn lane_name(l: &Lane) -> String {
    format!("{}/{}", l.key, l.worktree)
}

/// Launch every seeded lane and wait for its pane's first Snapshot; stop nothing.
async fn seed(d: &mut AppDriver<'_>, seeded: &[Lane]) -> Value {
    let mut done: Vec<String> = Vec::new();
    let mut outcome = d.ready().await;
    for lane in seeded {
        if outcome.is_err() {
            break;
        }
        d.set_lane(lane.clone());
        outcome = async {
            d.show().await?;
            let gen = d.launch().await?;
            d.attached(gen).await
        }
        .await
        .map_err(|e| format!("{}: {e}", lane_name(lane)));
        if outcome.is_ok() {
            done.push(lane_name(lane));
        }
    }
    json!({
        "run": "resume",
        "scenario": "home",
        "phase": "seed",
        "sessions": seeded.len(),
        "lanes": done,
        "error": outcome.as_ref().err(),
        "ok": outcome.is_ok(),
    })
}

/// The recovery snapshot's phase and its last snapshot.
async fn recovery(run: &SessionSmokeRun) -> Result<keitora_surfaces::DaemonRecovery, String> {
    run.keitora
        .sessions
        .daemon_recovery()
        .await
        .map_err(backend_error)
}

/// Wait (bounded) until `want` holds of the recovery snapshot; gives it.
async fn until_phase(
    d: &mut AppDriver<'_>,
    run: &SessionSmokeRun,
    timeout: Duration,
    want: impl Fn(RecoveryPhase) -> bool,
) -> Result<keitora_surfaces::DaemonRecovery, String> {
    let end = Instant::now() + timeout;
    loop {
        let r = recovery(run).await?;
        if want(r.phase) {
            return Ok(r);
        }
        if Instant::now() >= end {
            return Err(format!("recovery stayed {:?}", r.phase));
        }
        d.cx().background_executor().timer(PHASE_POLL).await;
    }
}

/// Time the recovery that resumes the seeded lanes, probe a user launch meanwhile, then
/// stop everything.
async fn boot(
    d: &mut AppDriver<'_>,
    run: &SessionSmokeRun,
    seeded: &[Lane],
    spare: &Lane,
) -> Value {
    let mut facts = BootFacts {
        sessions: seeded.len(),
        ..BootFacts::default()
    };
    let mut admitted = None;
    let measured: Result<(), String> = async {
        // The first probe goes once recovery is under way, so it cannot race the change.
        until_phase(d, run, START_TIMEOUT, |p| p != RecoveryPhase::Healthy)
            .await
            .map_err(|e| format!("recovery never started: {e}"))?;
        loop {
            let tried = run
                .keitora
                .sessions
                .session_launch(&spare.resolved, &spare.worktree, false)
                .await
                .map_err(backend_error);
            match probe_outcome(tried) {
                Probe::Admitted(_) => {
                    admitted = Some(Instant::now().saturating_duration_since(origin()));
                    run.keitora
                        .sessions
                        .session_terminate(&spare.resolved, &spare.worktree)
                        .await
                        .map_err(backend_error)?;
                    break;
                }
                Probe::Refused => facts.probe_attempts += 1,
                Probe::Broken(e) => return Err(format!("the user launch was refused: {e}")),
            }
            if Instant::now().saturating_duration_since(origin()) > RECOVERY_TIMEOUT {
                return Err("no user launch was admitted".into());
            }
            d.cx().background_executor().timer(PROBE_EVERY).await;
        }
        let last = until_phase(d, run, RECOVERY_TIMEOUT, |p| p == RecoveryPhase::Healthy)
            .await
            .map_err(|e| format!("recovery never finished: {e}"))?;
        facts.failed = last.failed;
        facts.suspended = last
            .queue
            .iter()
            .filter(|q| q.state == RecoveryItemState::Suspended)
            .count();
        let map = run.live.session_map();
        facts.lanes_started = seeded
            .iter()
            .filter(|l| {
                map.as_ref()
                    .is_some_and(|m| m.get(&l.key, &l.worktree).is_some())
            })
            .count();
        Ok(())
    }
    .await;
    let o = origin();
    let stamps: Vec<(&str, Duration)> = recorded()
        .into_iter()
        .map(|(n, at)| (n, at.saturating_duration_since(o)))
        .collect();
    let numbers = resume_numbers(&stamps, admitted);
    // The servers and the stop, as the session runs report them.
    let mut report = session_smoke::run(d, &lane_name(spare), "", &BOOT_PLAN).await;
    let ok = report["ok"] == json!(true) && measured.is_ok();
    report["run"] = json!("resume");
    if let Some(obj) = report.as_object_mut() {
        obj.insert("scenario".into(), json!("home"));
        obj.insert("phase".into(), json!("boot"));
        obj.insert("resume".into(), resume_json(&numbers, &facts));
        if let Err(e) = &measured {
            obj.insert("error".into(), json!(e));
        }
        obj.insert("ok".into(), json!(ok));
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::{CliKind, WorktreeInfo};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn resume_derived_numbers_from_a_known_stamp_sequence() {
        let stamps = [
            ("first_poll_tick", ms(50)),
            ("recovery_boot", ms(100)),
            ("recovery_resuming", ms(300)),
            ("resume_one_start", ms(310)),
            ("resume_one_done", ms(410)),
            ("resume_one_start", ms(420)),
            ("resume_one_done", ms(620)),
            ("resume_one_start", ms(630)),
            ("resume_one_done", ms(660)),
            ("recovery_healthy", ms(650)),
            ("recovery_healthy", ms(700)),
        ];
        let n = resume_numbers(&stamps, Some(ms(950)));
        assert!(n.alternates);
        assert_eq!(n.all_resumed_ms, Some(600.0), "the last healthy");
        assert_eq!(n.headroom_wait_ms, Some(200.0));
        assert_eq!(n.per_lane_ms, vec![100.0, 200.0, 30.0]);
        assert_eq!(n.user_launch_blocked_ms, Some(850.0));
        let v = resume_json(
            &n,
            &BootFacts {
                sessions: 3,
                lanes_started: 3,
                probe_attempts: 4,
                failed: 0,
                suspended: 0,
            },
        );
        assert_eq!(
            v["per_lane_ms"],
            json!({ "n": 3, "p50": 100.0, "p95": 200.0, "max": 200.0 })
        );
        assert_eq!(v["all_resumed_ms"], json!(600.0));
        assert_eq!(v["headroom_wait_ms"], json!(200.0));
        assert_eq!(v["user_launch_blocked_ms"], json!(850.0));
        assert_eq!(v["alternates"], json!(true));
        assert_eq!(v["probe_attempts"], json!(4));
        assert_eq!(
            (v["sessions"].clone(), v["lanes_started"].clone()),
            (json!(3), json!(3))
        );
        // No boot stamp: nothing is measured from it.
        let n = resume_numbers(&stamps[2..], None);
        assert_eq!(
            (
                n.all_resumed_ms,
                n.headroom_wait_ms,
                n.user_launch_blocked_ms
            ),
            (None, None, None)
        );
    }

    #[test]
    fn alternates_false_for_out_of_order_stamps() {
        for seq in [
            &[
                "resume_one_start",
                "resume_one_start",
                "resume_one_done",
                "resume_one_done",
            ][..],
            &["resume_one_done", "resume_one_start"],
            &["resume_one_start"],
            &["resume_one_start", "resume_one_done", "resume_one_start"],
        ] {
            let stamps: Vec<(&str, Duration)> = std::iter::once(("recovery_boot", ms(0)))
                .chain(
                    seq.iter()
                        .enumerate()
                        .map(|(i, n)| (*n, ms(10 * (i as u64 + 1)))),
                )
                .collect();
            let n = resume_numbers(&stamps, None);
            assert!(!n.alternates, "{seq:?}");
            assert!(n.per_lane_ms.is_empty(), "{seq:?}");
            assert_eq!(
                resume_json(&n, &BootFacts::default())["per_lane_ms"]["n"],
                json!(0)
            );
        }
        // None at all is not an alternating run (nothing resumed).
        assert!(!resume_numbers(&[("recovery_boot", ms(0))], None).alternates);
    }

    #[test]
    fn user_launch_probe_accepts_only_the_recovering_refusal_text() {
        assert_eq!(probe_outcome(Ok(3)), Probe::Admitted(3));
        let refused = format!("Unavailable(\"{RECOVERING}\")");
        assert_eq!(probe_outcome(Err(refused)), Probe::Refused);
        for other in [
            "Unavailable(\"the session server's recovery is paused\")",
            "Refused(\"no such worktree\")",
            "the session server is down",
            "",
        ] {
            assert_eq!(
                probe_outcome(Err(other.to_string())),
                Probe::Broken(other.to_string()),
                "{other}"
            );
        }
    }

    fn overview(key: &str, wts: &[(&str, WorktreeStatus)]) -> ProjectOverview {
        ProjectOverview {
            key: key.into(),
            resolved_name: key.into(),
            worktrees: wts
                .iter()
                .map(|(n, s)| WorktreeInfo {
                    name: n.to_string(),
                    path: String::new(),
                    status: *s,
                    cli: CliKind::Claude,
                    terminated: false,
                })
                .collect(),
            sessions: Vec::new(),
            active_tasks: Vec::new(),
        }
    }

    #[test]
    fn the_seeded_lanes_are_the_first_available_in_rail_order_and_the_spare_is_not_one() {
        use WorktreeStatus::{Available, Missing};
        let o = [
            overview("proj-01", &[("proj-01", Available), ("wt-1", Available)]),
            overview(
                "proj-02",
                &[
                    ("proj-02", Missing),
                    ("wt-1", Available),
                    ("wt-2", Available),
                ],
            ),
        ];
        let names = |l: &[Lane]| l.iter().map(lane_name).collect::<Vec<_>>();
        let s = seed_lanes(&o, 3).unwrap();
        assert_eq!(
            names(&s),
            ["proj-01/proj-01", "proj-01/wt-1", "proj-02/wt-1"]
        );
        assert_eq!(lane_name(&spare_lane(&o, &s).unwrap()), "proj-02/wt-2");
        // The first project's lane, when one is free.
        let s = seed_lanes(&o, 1).unwrap();
        assert_eq!(lane_name(&spare_lane(&o, &s).unwrap()), "proj-01/wt-1");
        assert!(seed_lanes(&o, 5).is_err());
        let all = seed_lanes(&o, 4).unwrap();
        assert!(spare_lane(&o, &all).is_err());
    }
}
