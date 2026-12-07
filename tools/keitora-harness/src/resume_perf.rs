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
//!   occurrence of `recovery_boot`, `recovery_resuming` and `recovery_healthy`, and the
//!   keyed `resume_one_start`/`_done` of each lane), and from the first non-healthy recovery
//!   snapshot tries a user launch of a spare lane every [`PROBE_EVERY`]: a refusal must be
//!   the recovering one, and the first admitted launch ends the probe (its pane is shown and
//!   awaited, then its session is terminated). Then every session stops and the server stops,
//!   as `session-start` ends.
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
use keitora_app::harness::model::AppModel;
use keitora_core::run::RunSettings;
use keitora_live::ServerLanes;
use keitora_surfaces::{ProjectOverview, RecoveryItemState, RecoveryPhase, WorktreeStatus};

use crate::cli::ResumePhase;
use crate::session_smoke::{
    self, backend_error, AppDriver, Driver, Lane, Op, SessionSmokeRun, SmokePlace,
};
use crate::session_start::{herdr_spawns, install_sink, recorded, recorded_keyed};
use crate::stats::{ms_f64, p50, p95, round3};

/// How often the user-launch probe tries a launch while recovery runs.
pub const PROBE_EVERY: Duration = Duration::from_millis(50);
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
    /// Each resume's length, `resume_one_done` minus the `resume_one_start` of the same lane
    /// (one entry per pair, in the order the starts came).
    pub per_lane_ms: Vec<f64>,
    /// Every start has a later done of the same lane, and nothing is left over (a done with
    /// no start, or a start never finished). A boot that resumed nothing is not paired: the
    /// suite's check must fail it.
    pub paired: bool,
    /// The most resumes running at once.
    pub max_overlap: usize,
    /// The admitted user launch call's start minus `recovery_boot`.
    pub user_launch_blocked_ms: Option<f64>,
}

/// The boot's numbers from its stamps (`(name, offset)`, every occurrence, in order), its
/// keyed stamps (`(name, key, offset)`, in order) and the moment the probe's launch call that
/// was admitted began (on the same clock).
pub fn resume_numbers(
    stamps: &[(&str, Duration)],
    keyed: &[(&str, &str, Duration)],
    admitted: Option<Duration>,
) -> ResumeNumbers {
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
    let (per_lane_ms, paired, max_overlap) = pair_resumes(keyed);
    let since = |end: Option<Duration>| Some(ms_f64(end?.checked_sub(boot?)?));
    ResumeNumbers {
        all_resumed_ms: since(healthy),
        headroom_wait_ms: since(resuming),
        per_lane_ms,
        paired,
        max_overlap,
        user_launch_blocked_ms: since(admitted),
    }
}

/// Pair the keyed `resume_one_start` and `resume_one_done` stamps per key, first in first out
/// (a key can run twice in one boot after a pause): each pair's length in ms, whether all of
/// them paired, and the most resumes running at once (a resume that ends at the moment
/// another begins does not overlap it; a start never finished runs to the end).
fn pair_resumes(keyed: &[(&str, &str, Duration)]) -> (Vec<f64>, bool, usize) {
    use std::collections::{HashMap, VecDeque};
    let mut events: Vec<&(&str, &str, Duration)> = keyed
        .iter()
        .filter(|(n, _, _)| *n == "resume_one_start" || *n == "resume_one_done")
        .collect();
    // Stable: stamps that share a moment keep the order they came in.
    events.sort_by_key(|(_, _, at)| *at);
    let mut open: HashMap<&str, VecDeque<Duration>> = HashMap::new();
    let mut lengths: Vec<(Duration, f64)> = Vec::new();
    let mut paired = !events.is_empty();
    let mut edges: Vec<(Duration, bool)> = Vec::new();
    for (name, key, at) in events {
        if *name == "resume_one_start" {
            open.entry(key).or_default().push_back(*at);
            edges.push((*at, true));
        } else if let Some(start) = open.get_mut(key).and_then(VecDeque::pop_front) {
            lengths.push((start, ms_f64(*at - start)));
            edges.push((*at, false));
        } else {
            paired = false;
        }
    }
    if open.values().any(|q| !q.is_empty()) {
        paired = false;
    }
    lengths.sort_by_key(|(start, _)| *start);
    // Ends sort before starts at one moment (`false < true`).
    edges.sort_by_key(|&(at, is_start)| (at, is_start));
    let (mut running, mut most) = (0usize, 0usize);
    for (_, is_start) in edges {
        if is_start {
            running += 1;
            most = most.max(running);
        } else {
            running = running.saturating_sub(1);
        }
    }
    (
        lengths.into_iter().map(|(_, ms)| ms).collect(),
        paired,
        most,
    )
}

/// Herdr CLI spawns per second over a recovery: the counter's `end` minus its `start`, over
/// `elapsed` (none when no time passed).
pub fn spawns_per_s(start: u64, end: u64, elapsed: Duration) -> Option<f64> {
    let secs = elapsed.as_secs_f64();
    (secs > 0.0).then(|| round3(end.saturating_sub(start) as f64 / secs))
}

/// The probe's lane must hold no stored conversation, so its launch is fresh (and unwatched):
/// it must not be one of the seeded lanes.
pub fn ensure_fresh_spare(spare: &Lane, seeded: &[Lane]) -> Result<(), String> {
    if seeded.contains(spare) {
        Err(format!(
            "the probe lane {} holds a seeded conversation, so its launch would resume",
            lane_name(spare)
        ))
    } else {
        Ok(())
    }
}

/// What the boot found besides its stamps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BootFacts {
    pub sessions: usize,
    /// Seeded lanes bound to a session once recovery was over.
    pub lanes_started: usize,
    /// The probe's refused tries.
    pub probe_attempts: u32,
    /// From the final recovery snapshot.
    pub failed: u32,
    pub suspended: usize,
    /// The admitted launch call's own length.
    pub user_launch_ms: Option<f64>,
    /// From that call's start until the shown pane read Running.
    pub user_pane_running_ms: Option<f64>,
    /// Whether the phase was still `Resuming` when it did.
    pub user_pane_running_while_resuming: Option<bool>,
    /// Herdr CLI spawns per second between the phase leaving and returning to `Healthy`.
    pub herdr_spawns_per_s: Option<f64>,
    /// The largest concurrency cap a recovery finished at (one episode per boot).
    pub final_cap: Option<u64>,
}

/// The report's `resume` object.
pub fn resume_json(n: &ResumeNumbers, f: &BootFacts) -> Value {
    json!({
        "sessions": f.sessions,
        "lanes_started": f.lanes_started,
        "paired": n.paired,
        "max_overlap": n.max_overlap,
        "all_resumed_ms": n.all_resumed_ms,
        "headroom_wait_ms": n.headroom_wait_ms,
        "per_lane_ms": {
            "n": n.per_lane_ms.len(),
            "p50": p50(&n.per_lane_ms),
            "p95": p95(&n.per_lane_ms),
            "max": n.per_lane_ms.iter().copied().reduce(f64::max),
        },
        "user_launch_blocked_ms": n.user_launch_blocked_ms,
        "user_launch_ms": f.user_launch_ms,
        "user_pane_running_ms": f.user_pane_running_ms,
        "user_pane_running_while_resuming": f.user_pane_running_while_resuming,
        "herdr_spawns_per_s": f.herdr_spawns_per_s,
        "final_cap": f.final_cap,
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
        let model = ctx.model.clone();
        match session_smoke::run_parts(ctx, place, None, self.out.clone()) {
            Some((shell, run)) => {
                let (phase, n) = (self.phase, self.sessions);
                AppModel::when_loaded(&model, cx, move |cx| start(shell, run, phase, n, cx));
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
        ensure_fresh_spare(spare, seeded)?;
        // The first probe goes once recovery is under way, so it cannot race the change.
        until_phase(d, run, START_TIMEOUT, |p| p != RecoveryPhase::Healthy)
            .await
            .map_err(|e| format!("recovery never started: {e}"))?;
        let spawns_at_start = herdr_spawns();
        let recovery_began = Instant::now();
        loop {
            let call_began = Instant::now();
            let tried = run
                .keitora
                .sessions
                .session_launch(&spare.resolved, &spare.worktree, false)
                .await
                .map_err(backend_error);
            match probe_outcome(tried) {
                Probe::Admitted(gen) => {
                    admitted = Some(call_began.saturating_duration_since(origin()));
                    facts.user_launch_ms = Some(ms_f64(call_began.elapsed()));
                    // The person's pane: shown, and awaited until it reads Running. Information
                    // only, so a pane that never gets there is reported as none, not a failure.
                    let running = async {
                        d.show().await?;
                        d.attached(gen).await
                    }
                    .await;
                    if running.is_ok() {
                        facts.user_pane_running_ms = Some(ms_f64(call_began.elapsed()));
                        facts.user_pane_running_while_resuming =
                            Some(recovery(run).await?.phase == RecoveryPhase::Resuming);
                    }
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
        facts.herdr_spawns_per_s =
            spawns_per_s(spawns_at_start, herdr_spawns(), recovery_began.elapsed());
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
    let keyed: Vec<(&str, String, Duration)> = recorded_keyed()
        .into_iter()
        .map(|(n, k, at)| (n, k, at.saturating_duration_since(o)))
        .collect();
    let keyed: Vec<(&str, &str, Duration)> = keyed
        .iter()
        .map(|(n, k, at)| (*n, k.as_str(), *at))
        .collect();
    let numbers = resume_numbers(&stamps, &keyed, admitted);
    facts.final_cap = keitora_app::harness::counters::snapshot().gauge("recovery_final_cap");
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

    fn k<'a>(name: &'a str, key: &'a str, at: u64) -> (&'a str, &'a str, Duration) {
        (name, key, ms(at))
    }

    const START: &str = "resume_one_start";
    const DONE: &str = "resume_one_done";

    #[test]
    fn resume_derived_numbers_from_a_known_stamp_sequence() {
        let stamps = [
            ("first_poll_tick", ms(50)),
            ("recovery_boot", ms(100)),
            ("recovery_resuming", ms(300)),
            ("recovery_healthy", ms(650)),
            ("recovery_healthy", ms(700)),
        ];
        let keyed = [
            k(START, "a/wt", 310),
            k(DONE, "a/wt", 410),
            k(START, "b/wt", 420),
            k(DONE, "b/wt", 620),
            k(START, "c/wt", 630),
            k(DONE, "c/wt", 660),
        ];
        let n = resume_numbers(&stamps, &keyed, Some(ms(950)));
        assert!(n.paired);
        assert_eq!(n.max_overlap, 1);
        assert_eq!(n.all_resumed_ms, Some(600.0), "the last healthy");
        assert_eq!(n.headroom_wait_ms, Some(200.0));
        assert_eq!(n.per_lane_ms, vec![100.0, 200.0, 30.0]);
        assert_eq!(n.user_launch_blocked_ms, Some(850.0));
        // No boot stamp: nothing is measured from it.
        let n = resume_numbers(&stamps[2..], &keyed, None);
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
    fn interleaved_keys_pair_by_key_and_overlap_is_counted() {
        let keyed = [
            k(START, "a", 10),
            k(START, "b", 20),
            k(START, "c", 30),
            k(DONE, "b", 50),
            k(DONE, "a", 70),
            k(DONE, "c", 130),
        ];
        let n = resume_numbers(&[], &keyed, None);
        assert!(n.paired);
        // Listed by start: a (10..70), b (20..50), c (30..130).
        assert_eq!(n.per_lane_ms, vec![60.0, 30.0, 100.0]);
        assert_eq!(n.max_overlap, 3);
    }

    #[test]
    fn a_key_that_runs_twice_pairs_first_in_first_out_and_overlaps_itself() {
        // Sequential runs of one key: two pairs, never overlapping.
        let seq = [
            k(START, "a", 0),
            k(DONE, "a", 40),
            k(START, "a", 100),
            k(DONE, "a", 130),
        ];
        let n = resume_numbers(&[], &seq, None);
        assert!(n.paired);
        assert_eq!(n.per_lane_ms, vec![40.0, 30.0]);
        assert_eq!(n.max_overlap, 1);
        // Two runs of one key at once: first start pairs with the first done.
        let both = [
            k(START, "a", 0),
            k(START, "a", 10),
            k(DONE, "a", 50),
            k(DONE, "a", 90),
        ];
        let n = resume_numbers(&[], &both, None);
        assert!(n.paired);
        assert_eq!(n.per_lane_ms, vec![50.0, 80.0]);
        assert_eq!(n.max_overlap, 2);
    }

    #[test]
    fn a_resume_ending_as_another_begins_does_not_overlap_it() {
        let keyed = [
            k(START, "a", 0),
            k(START, "b", 50),
            k(DONE, "a", 50),
            k(DONE, "b", 90),
        ];
        assert_eq!(resume_numbers(&[], &keyed, None).max_overlap, 1);
    }

    #[test]
    fn paired_is_false_on_a_leftover_start_or_a_done_with_no_start() {
        for keyed in [
            vec![k(START, "a", 10)],
            vec![k(START, "a", 10), k(DONE, "a", 20), k(START, "b", 30)],
            vec![k(DONE, "a", 10)],
            vec![k(START, "a", 10), k(DONE, "b", 20)],
            // A done before its start does not pair with it.
            vec![k(DONE, "a", 10), k(START, "a", 20)],
        ] {
            let n = resume_numbers(&[("recovery_boot", ms(0))], &keyed, None);
            assert!(!n.paired, "{keyed:?}");
        }
        // The leftover start still counts as running.
        let n = resume_numbers(&[], &[k(START, "a", 10), k(START, "b", 20)], None);
        assert_eq!(n.max_overlap, 2);
    }

    #[test]
    fn nothing_stamped_makes_no_pairs_and_is_not_paired() {
        // Early returns (cancelled, already running) are never stamped.
        let n = resume_numbers(&[("recovery_boot", ms(0))], &[], None);
        assert!(!n.paired);
        assert!(n.per_lane_ms.is_empty());
        assert_eq!(n.max_overlap, 0);
        // Other keyed names are not resumes.
        let n = resume_numbers(&[], &[k("something_else", "a", 5)], None);
        assert!(!n.paired);
        assert!(n.per_lane_ms.is_empty());
    }

    #[test]
    fn resume_json_has_the_new_fields_and_no_alternates() {
        let keyed = [
            k(START, "a", 310),
            k(START, "b", 320),
            k(DONE, "a", 410),
            k(DONE, "b", 520),
        ];
        let stamps = [
            ("recovery_boot", ms(100)),
            ("recovery_resuming", ms(300)),
            ("recovery_healthy", ms(700)),
        ];
        let n = resume_numbers(&stamps, &keyed, Some(ms(950)));
        let v = resume_json(
            &n,
            &BootFacts {
                sessions: 2,
                lanes_started: 2,
                probe_attempts: 4,
                failed: 0,
                suspended: 0,
                user_launch_ms: Some(12.5),
                user_pane_running_ms: Some(80.0),
                user_pane_running_while_resuming: Some(true),
                herdr_spawns_per_s: Some(7.5),
                final_cap: Some(6),
            },
        );
        assert_eq!(n.per_lane_ms, vec![100.0, 200.0]);
        assert_eq!(v["per_lane_ms"]["n"], json!(2));
        assert_eq!(v["per_lane_ms"]["max"], json!(200.0));
        assert_eq!(v["per_lane_ms"]["p50"], json!(p50(&n.per_lane_ms)));
        assert_eq!(v["all_resumed_ms"], json!(600.0));
        assert_eq!(v["headroom_wait_ms"], json!(200.0));
        assert_eq!(v["user_launch_blocked_ms"], json!(850.0));
        assert_eq!(v["paired"], json!(true));
        assert_eq!(v["max_overlap"], json!(2));
        assert_eq!(v["user_launch_ms"], json!(12.5));
        assert_eq!(v["user_pane_running_ms"], json!(80.0));
        assert_eq!(v["user_pane_running_while_resuming"], json!(true));
        assert_eq!(v["herdr_spawns_per_s"], json!(7.5));
        assert_eq!(v["final_cap"], json!(6));
        assert_eq!(v["probe_attempts"], json!(4));
        assert_eq!(
            (v["sessions"].clone(), v["lanes_started"].clone()),
            (json!(2), json!(2))
        );
        assert!(v.get("alternates").is_none(), "{v}");
        // An empty report keeps every key (null), so the suite can read them.
        let empty = resume_json(&resume_numbers(&[], &[], None), &BootFacts::default());
        for key in [
            "paired",
            "max_overlap",
            "user_launch_blocked_ms",
            "user_launch_ms",
            "herdr_spawns_per_s",
            "final_cap",
        ] {
            assert!(empty.get(key).is_some(), "{key}");
        }
        assert_eq!(empty["paired"], json!(false));
    }

    #[test]
    fn spawn_rate_is_the_counter_delta_over_the_elapsed_seconds() {
        assert_eq!(spawns_per_s(10, 40, Duration::from_secs(10)), Some(3.0));
        assert_eq!(spawns_per_s(0, 5, Duration::from_millis(500)), Some(10.0));
        assert_eq!(spawns_per_s(7, 7, Duration::from_secs(4)), Some(0.0));
        // A counter that went backwards (a reset) is no negative rate.
        assert_eq!(spawns_per_s(9, 3, Duration::from_secs(2)), Some(0.0));
        assert_eq!(spawns_per_s(0, 9, Duration::ZERO), None);
    }

    #[test]
    fn the_probe_lane_must_not_be_a_seeded_one() {
        let lane = |w: &str| Lane {
            key: "proj".into(),
            resolved: "proj".into(),
            worktree: w.into(),
        };
        assert!(ensure_fresh_spare(&lane("spare"), &[lane("a"), lane("b")]).is_ok());
        let err = ensure_fresh_spare(&lane("a"), &[lane("a")]).unwrap_err();
        assert!(err.contains("proj/a"), "{err}");
    }

    #[test]
    fn the_probe_polls_every_fifty_milliseconds() {
        assert_eq!(PROBE_EVERY, Duration::from_millis(50));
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
