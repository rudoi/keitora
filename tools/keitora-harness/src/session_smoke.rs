//! `session-smoke`: the scripted end-to-end run of a real session on a Test home's own
//! server, for a `--features perf` build (`session-smoke --home DIR`).
//!
//! On one lane (the active project's first available worktree, or `--lane`) it:
//! waits for the home's server; launches the session and waits for the pane's first
//! Snapshot through the session pane source and the byte stream (the fake agent's banner
//! on screen); types `echo e2e-<random>` and times the echo; terminates (the pane ends,
//! the flag is on disk); launches again and echoes; restarts and echoes; stops every
//! session (none left live); and stops the server, checking its PID is gone and its Job
//! empty. The live herdr server's PID and start time are read before and after (its
//! markers, the process's creation time and the read-only `status`) and must not change.
//!
//! Before stopping, it proves background attention: with OS notifications on, it launches
//! a lane in a project that isn't the active one, waits until the rail's overview shows it
//! idle (the fake agent's own `idle` once up), writes `waiting` into that lane's hook row in
//! the home's task DB (as its agent's hook would), and waits for the app to post that lane's
//! notification as a
//! background one. Its clean-up puts notifications back as they were and dismisses the
//! toast.
//!
//! After a failed step the rest are skipped, but the background clean-up, stop-all and
//! the server's stop still run.
//! The report (`--perf-out`) holds every step's timing, the echo latencies, the home's
//! server's PID and start, its stop, and the live server before and after; any failure
//! exits non-zero. The sequencing and the report are [`run`] over a [`Driver`]; the app's
//! driver is [`AppDriver`], which `perf session-start` and `perf resume` drive too (with a
//! [`LaunchLog`] when the launches are timed).

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{AnyWindowHandle, App, AsyncApp, Entity};
use keitora_app::harness::rail::attention::notification_tag;
use keitora_live::sessions::FlagStore;
use keitora_live::{Live, ServerLanes};
use keitora_surfaces::Keitora;
use keitora_surfaces::{
    AgentPresence, DaemonState, ProjectOverview, ProjectSummary, SessionState, WorktreeInfo,
    WorktreeStatus,
};
use keitora_terminal::pane_status::Status;
use keitora_test_home::{TestHome, FAKE_AGENT_BANNER};
use serde_json::{json, Value};

use crate::session_start::{self, LaunchLog};
use crate::stats::ms;
use keitora_app::boot::{Scenario, ScenarioCtx};
use keitora_app::harness::focus::pane::{PaneObserver, TerminalPane};
use keitora_app::harness::focus::probe::{
    at_prompt, has_row, show_lane, shown, shows_at_prompt, wait_for, Wake,
};
use keitora_app::harness::focus::FocusShell;
use keitora_app::harness::model::AppModel;
use keitora_app::harness::stamps::stamp;
use keitora_core::run::RunSettings;
use keitora_live::LiveHost;

/// How long the server's start, an attach or a pane's end may take.
pub(crate) const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a typed echo may take to show.
const ECHO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a hook write may take to post its notification: the backend's poll (2.5 s),
/// the overview's re-read and the store's update, on a loaded machine.
const POST_TIMEOUT: Duration = Duration::from_secs(10);

static FAILED: AtomicBool = AtomicBool::new(false);

/// Whether the session smoke failed; the process exits non-zero.
pub fn failed() -> bool {
    FAILED.load(Ordering::SeqCst)
}

/// The session smoke could not run at all.
pub fn fail() {
    FAILED.store(true, Ordering::SeqCst);
}

/// A server as seen at one moment: its PID and its process's creation time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerId {
    pub pid: u32,
    /// A `FILETIME`, in 100 ns units.
    pub start_time: u64,
}

impl ServerId {
    fn json(&self) -> Value {
        json!({ "pid": self.pid, "start_time": self.start_time })
    }
}

/// What the home's server's stop found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StopFacts {
    pub pid_gone: bool,
    pub job_empty: bool,
}

/// The lane a run drives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lane {
    /// The registry key.
    pub key: String,
    /// The project's resolved name (what session actions take).
    pub resolved: String,
    pub worktree: String,
}

/// The lane to drive: `want` (resolved through the registry), else the active project's
/// first available worktree.
pub fn choose_lane(
    projects: &[ProjectSummary],
    worktrees: &[WorktreeInfo],
    want: Option<&(String, String)>,
) -> Result<Lane, String> {
    if let Some((key, wt)) = want {
        let p = projects
            .iter()
            .find(|p| &p.name == key)
            .ok_or_else(|| format!("no project {key} on the home"))?;
        if !p.worktrees.iter().any(|w| w == wt) {
            return Err(format!("{key} has no worktree {wt}"));
        }
        return Ok(Lane {
            key: key.clone(),
            resolved: p.resolved_name.clone(),
            worktree: wt.clone(),
        });
    }
    let p = projects
        .iter()
        .find(|p| p.active)
        .ok_or("the home has no active project")?;
    let wt = worktrees
        .iter()
        .find(|w| w.status == WorktreeStatus::Available)
        .ok_or_else(|| format!("{} has no available worktree", p.name))?;
    Ok(Lane {
        key: p.name.clone(),
        resolved: p.resolved_name.clone(),
        worktree: wt.name.clone(),
    })
}

/// The background step's lane and the task DB its project reads: the first available
/// worktree of the first project, in display order, that isn't the active one.
pub fn choose_background_lane(
    projects: &[ProjectSummary],
    overview: &[ProjectOverview],
) -> Result<(Lane, String), String> {
    for p in projects.iter().filter(|p| !p.active) {
        let Some(o) = overview.iter().find(|o| o.key == p.name) else {
            continue;
        };
        if let Some(w) = o
            .worktrees
            .iter()
            .find(|w| w.status == WorktreeStatus::Available)
        {
            let lane = Lane {
                key: p.name.clone(),
                resolved: p.resolved_name.clone(),
                worktree: w.name.clone(),
            };
            return Ok((lane, p.db_path.clone()));
        }
    }
    Err("the home has no other project with an available worktree".into())
}

/// A run's token: `e2e-` and ten random hex digits.
pub fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.write_u32(std::process::id());
    format!("e2e-{:010x}", h.finish() & 0xff_ffff_ffff)
}

/// What a run does, step by step; the app's [`AppDriver`], or a fake in tests.
#[allow(async_fn_in_trait)]
pub(crate) trait Driver {
    /// The live herdr server now; `None` when none runs.
    async fn live_server(&mut self) -> Result<Option<ServerId>, String>;
    /// The home's server is up (its start and resume are done).
    async fn ready(&mut self) -> Result<(), String>;
    /// The home's server as its start recorded it.
    fn home_server(&self) -> Option<ServerId>;
    async fn launch(&mut self) -> Result<u64, String>;
    async fn restart(&mut self) -> Result<u64, String>;
    async fn terminate(&mut self) -> Result<(), String>;
    /// The lane's pane shows the session of generation `gen` (its first Snapshot is in).
    async fn attached(&mut self, gen: u64) -> Result<(), String>;
    /// The window has drawn and presented a frame since the pane attached (two frame
    /// callbacks on, as `perf startup` takes its first frame).
    async fn painted(&mut self) -> Result<(), String>;
    /// Type `echo <text>` and wait for `text` on screen; gives the time it took.
    async fn echo(&mut self, text: &str) -> Result<Duration, String>;
    /// The lane's pane shows its session ended.
    async fn ended(&mut self) -> Result<(), String>;
    /// The terminated flag is on disk.
    fn terminated_on_disk(&self) -> Result<bool, String>;
    async fn stop_all(&mut self) -> Result<(), String>;
    /// No session runs, and none is left live on disk.
    async fn all_offline(&mut self) -> Result<bool, String>;
    /// Stop the home's server; what the stop found.
    async fn shutdown(&mut self) -> Result<StopFacts, String>;
    /// A background project's lane asks for input and the app posts it as background
    /// attention; gives what was posted.
    async fn background(&mut self) -> Result<String, String>;
    /// Undo [`Driver::background`]'s switches: notifications as they were, its toast
    /// dismissed.
    async fn background_off(&mut self) -> Result<(), String>;
    /// After the wait step `step` failed, and before anything is stopped: write the lane's
    /// pane as the server and the app last had it into the run's folder; gives the file it
    /// wrote, or `None` when there is nothing to dump.
    async fn dump_pane(&mut self, step: &str) -> Result<Option<String>, String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Ready,
    Launch,
    Restart,
    Attached,
    Painted,
    Echo,
    Terminate,
    Ended,
    FlagOnDisk,
    Background,
    BackgroundOff,
    StopAll,
    AllOffline,
    Shutdown,
}

/// The run, in order. After a failure only the clean-up ops run.
const PLAN: [(&str, Op); 18] = [
    ("server_ready", Op::Ready),
    ("launch", Op::Launch),
    ("first_snapshot", Op::Attached),
    ("echo", Op::Echo),
    ("terminate", Op::Terminate),
    ("pane_ended", Op::Ended),
    ("terminated_flag_on_disk", Op::FlagOnDisk),
    ("launch_again", Op::Launch),
    ("snapshot_after_launch", Op::Attached),
    ("echo_after_launch", Op::Echo),
    ("restart", Op::Restart),
    ("snapshot_after_restart", Op::Attached),
    ("echo_after_restart", Op::Echo),
    ("background_attention", Op::Background),
    ("background_off", Op::BackgroundOff),
    ("stop_all", Op::StopAll),
    ("all_offline", Op::AllOffline),
    ("server_stop", Op::Shutdown),
];

impl Op {
    /// Runs even after a failed step: nothing is left running.
    fn cleans_up(self) -> bool {
        matches!(self, Op::BackgroundOff | Op::StopAll | Op::Shutdown)
    }

    /// Waits for the lane's pane to show something: when it fails, the pane is dumped.
    fn waits_on_pane(self) -> bool {
        matches!(self, Op::Attached | Op::Echo | Op::Ended)
    }
}

fn live_json(r: &Result<Option<ServerId>, String>) -> Value {
    match r {
        Ok(Some(id)) => id.json(),
        Ok(None) => Value::Null,
        Err(e) => json!({ "error": e }),
    }
}

/// Run the plan on `d` for `lane`, echoing `token`-based texts; gives the report.
pub(crate) async fn run<N: AsRef<str>>(
    d: &mut impl Driver,
    lane: &str,
    token: &str,
    plan: &[(N, Op)],
) -> Value {
    let live_before = d.live_server().await;
    let mut steps = Vec::new();
    let mut echoes = Vec::new();
    let mut failed_step: Option<&str> = None;
    let mut gen = None;
    let mut home_server = None;
    let mut stop = None;
    for (name, op) in plan {
        let (name, op) = (name.as_ref(), *op);
        if failed_step.is_some() && !op.cleans_up() {
            continue;
        }
        let at = Instant::now();
        let outcome: Result<Option<String>, String> = match op {
            Op::Ready => d.ready().await.map(|()| {
                home_server = d.home_server();
                None
            }),
            Op::Launch => d.launch().await.map(|g| {
                gen = Some(g);
                Some(format!("gen {g}"))
            }),
            Op::Restart => d.restart().await.map(|g| {
                gen = Some(g);
                Some(format!("gen {g}"))
            }),
            Op::Attached => match gen {
                Some(g) => d.attached(g).await.map(|()| None),
                None => Err("no generation to attach to".into()),
            },
            Op::Painted => d.painted().await.map(|()| None),
            Op::Echo => {
                let text = format!("{token}-{}", echoes.len() + 1);
                d.echo(&text).await.map(|took| {
                    echoes.push(ms(took));
                    None
                })
            }
            Op::Terminate => d.terminate().await.map(|()| None),
            Op::Ended => d.ended().await.map(|()| None),
            Op::FlagOnDisk => match d.terminated_on_disk() {
                Ok(true) => Ok(None),
                Ok(false) => Err("the terminated flag is not on disk".into()),
                Err(e) => Err(e),
            },
            Op::Background => d.background().await.map(Some),
            Op::BackgroundOff => d.background_off().await.map(|()| None),
            Op::StopAll => d.stop_all().await.map(|()| None),
            Op::AllOffline => match d.all_offline().await {
                Ok(true) => Ok(None),
                Ok(false) => Err("a session is still live".into()),
                Err(e) => Err(e),
            },
            Op::Shutdown => d.shutdown().await.and_then(|facts| {
                stop = Some(facts);
                if facts.pid_gone && facts.job_empty {
                    Ok(None)
                } else {
                    Err(format!(
                        "pid gone: {}, Job empty: {}",
                        facts.pid_gone, facts.job_empty
                    ))
                }
            }),
        };
        let took = ms(at.elapsed());
        let mut step = json!({ "step": name, "ok": outcome.is_ok(), "ms": took });
        match outcome {
            Ok(Some(detail)) => step["detail"] = json!(detail),
            Ok(None) => {}
            Err(e) => {
                step["error"] = json!(e);
                failed_step.get_or_insert(name);
                if op.waits_on_pane() {
                    match d.dump_pane(name).await {
                        Ok(Some(file)) => step["pane_dump"] = json!(file),
                        Ok(None) => {}
                        Err(e) => step["pane_dump_error"] = json!(e),
                    }
                }
            }
        }
        steps.push(step);
    }
    let live_after = d.live_server().await;
    let live_unchanged = matches!((&live_before, &live_after), (Ok(a), Ok(b)) if a == b);
    let stopped = stop.is_some_and(|s| s.pid_gone && s.job_empty);
    let ok = failed_step.is_none() && live_unchanged && stopped;
    json!({
        "run": "session-smoke",
        "lane": lane,
        "steps": steps,
        "failed_step": failed_step,
        "echo_ms": echoes,
        "home_server": home_server.map(|s| s.json()),
        "home_server_stop": stop.map(|s| json!({
            "pid_gone": s.pid_gone, "job_empty": s.job_empty,
        })),
        "live_server_before": live_json(&live_before),
        "live_server_after": live_json(&live_after),
        "live_server_unchanged": live_unchanged,
        "ok": ok,
    })
}

// ── The app's driver ─────────────────────────────────────────────────────────

/// The live herdr server, read only through the live gate: both markers name one PID, that
/// PID is a live herdr started before its marker, the pipe is there (probed, never opened),
/// and `status` answers for the live socket; the old herdr of the Keitora home `home`, run
/// as `pin` (the user's Keitora's herdr) when given. `None` when no live server runs.
#[cfg(windows)]
fn read_live_server(
    home: &Path,
    pin: Option<PathBuf>,
    vars: &[(OsString, OsString)],
) -> Result<Option<ServerId>, String> {
    use keitora_live::server::gate::live_server;
    use keitora_live::server::isolation::RealLiveReads;
    let reads = RealLiveReads::new(home, pin, vars)?;
    Ok(live_server(&reads)?.map(|s| ServerId {
        pid: s.pid,
        start_time: s.start_time,
    }))
}

#[cfg(not(windows))]
fn read_live_server(
    _: &Path,
    _: Option<PathBuf>,
    _: &[(OsString, OsString)],
) -> Result<Option<ServerId>, String> {
    Err("the live server is read on Windows only".into())
}

/// Where a run goes: a Test home (its root scrubbed from the report and holding the pane
/// dumps, its task DBs taking the background step's hook write), the folder its sessions keep
/// their flags in, and the registry's pinned herdr the live server is read through.
pub struct SmokePlace {
    pub home: TestHome,
    pub herdr_home: PathBuf,
    pub live_pin: Option<PathBuf>,
    /// The Run settings' child environment: the live client's.
    pub live_vars: Vec<(OsString, OsString)>,
}

impl SmokePlace {
    /// The Test home at `root`, whose lanes are `lanes`: refused unless `root` is a Test
    /// home, so the run never launches an agent on any other home. The live server is read
    /// through a client on `vars`.
    pub fn on(
        root: &Path,
        lanes: &ServerLanes,
        vars: &[(OsString, OsString)],
    ) -> Result<SmokePlace, String> {
        Ok(SmokePlace {
            home: TestHome::open(root)?,
            herdr_home: lanes.herdr_home.clone(),
            live_pin: lanes.herdr_pin.clone(),
            live_vars: vars.to_vec(),
        })
    }

    fn root(&self) -> &Path {
        self.home.root()
    }
}

/// What the app's run is given.
pub struct SessionSmokeRun {
    /// The run's window, whose frames the painted step waits on.
    pub window: AnyWindowHandle,
    /// The world's Surfaces, which the smoke drives.
    pub keitora: Keitora,
    /// The live world under them, for what only it answers (the session worker's start,
    /// the session map).
    pub live: Arc<Live>,
    pub source: Arc<keitora_surfaces::PaneSource>,
    pub host: LiveHost,
    pub place: SmokePlace,
    pub lane: Option<(String, String)>,
    pub out: Option<PathBuf>,
}

/// The session smoke as a [`Scenario`]: on the Test home at `root`, on `lane` (or the active
/// project's first available worktree), its report to `out` too.
pub struct SessionSmoke {
    pub root: PathBuf,
    pub lane: Option<(String, String)>,
    pub out: Option<PathBuf>,
    place: RefCell<Option<SmokePlace>>,
}

impl SessionSmoke {
    pub fn new(root: PathBuf, lane: Option<(String, String)>, out: Option<PathBuf>) -> Self {
        SessionSmoke {
            root,
            lane,
            out,
            place: RefCell::new(None),
        }
    }
}

impl Scenario for SessionSmoke {
    fn unthrottled(&self) -> bool {
        true
    }

    /// It runs on a Test home only, checked before anything starts.
    fn prepare(&self, lanes: Option<&ServerLanes>, settings: &RunSettings) -> Result<(), String> {
        if let Some(lanes) = lanes {
            let place = SmokePlace::on(&self.root, lanes, settings.spawn_env.pairs())
                .map_err(|e| format!("session smoke: {e}"))?;
            *self.place.borrow_mut() = Some(place);
        }
        Ok(())
    }

    fn init(&self, cx: &mut App) {
        crate::platform_frames::record(cx);
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        let place = self.place.borrow_mut().take();
        let model = ctx.model.clone();
        match run_parts(ctx, place, self.lane.clone(), self.out.clone()) {
            Some((shell, run)) => {
                AppModel::when_loaded(&model, cx, move |cx| start(shell, run, cx));
            }
            None => {
                eprintln!(
                    "keitora-harness: session smoke: the home's terminal server is not set up"
                );
                fail();
                cx.quit();
            }
        }
    }

    fn exit_code(&self) -> i32 {
        i32::from(failed())
    }
}

/// What a session run on a home takes from the app's start: the focus view's shell and the
/// run on `place`, or `None` when the home's terminal server is not set up.
pub(crate) fn run_parts(
    ctx: ScenarioCtx,
    place: Option<SmokePlace>,
    lane: Option<(String, String)>,
    out: Option<PathBuf>,
) -> Option<(Entity<FocusShell>, SessionSmokeRun)> {
    let ScenarioCtx {
        window,
        shell,
        keitora,
        live,
        pane_source,
        host,
        ..
    } = ctx;
    match (shell, live, pane_source, host, place) {
        (Some(shell), Some(live), Some(source), Some(host), Some(place)) => Some((
            shell,
            SessionSmokeRun {
                window,
                keitora,
                live,
                source,
                host,
                place,
                lane,
                out,
            },
        )),
        _ => None,
    }
}

/// The run on the app: the backend's session actions, the shell's pane for the lane.
pub(crate) struct AppDriver<'a> {
    cx: &'a mut AsyncApp,
    shell: Entity<FocusShell>,
    wake: Wake,
    run: &'a SessionSmokeRun,
    lane: Lane,
    /// The background step's notification tag and the shell's notification setting
    /// before it, once it ran.
    background: Option<(String, bool)>,
    /// Each launch's stamps and herdr calls, when the launches are timed.
    log: Option<LaunchLog>,
    /// When the launches are timed: the lane's pane's own first Snapshot and paint, as they
    /// happen (the launch call returns only once its agent stayed, which may be after both).
    first: Option<(gpui_kit::EntityId, Rc<FirstFrames>)>,
}

/// Stamps a timed launch's first Snapshot and first paint from inside the pane, when they
/// happen, rather than when a step that waits for the launch call to return looks.
#[derive(Default)]
struct FirstFrames {
    /// A timed launch is under way.
    armed: Cell<bool>,
    /// The model version of its first Snapshot, once applied.
    snapshot: Cell<Option<u64>>,
    painted: Cell<bool>,
}

impl FirstFrames {
    fn arm(&self) {
        self.armed.set(true);
        self.snapshot.set(None);
        self.painted.set(false);
    }

    fn disarm(&self) {
        self.armed.set(false);
    }
}

impl PaneObserver for FirstFrames {
    fn model_applied(&self, model: &keitora_term::model::TermModel, _: Instant, version: u64) {
        // As the attach step judges it: the fake agent's banner, at a prompt.
        if self.armed.get()
            && self.snapshot.get().is_none()
            && shows_at_prompt(model, FAKE_AGENT_BANNER)
        {
            stamp("first_snapshot");
            self.snapshot.set(Some(version));
        }
    }

    fn stamps_paints(&self) -> bool {
        self.armed.get() && self.snapshot.get().is_some() && !self.painted.get()
    }

    fn painted(&self, version: u64, _: Instant) {
        if self.stamps_paints() && self.snapshot.get().is_some_and(|v| version >= v) {
            stamp("first_painted");
            self.painted.set(true);
        }
    }
}

pub(crate) fn backend_error(e: keitora_surfaces::BackendError) -> String {
    format!("{e:?}")
}

impl<'a> AppDriver<'a> {
    /// A driver of `run` on `lane`, in `shell`.
    pub(crate) fn new(
        cx: &'a mut AsyncApp,
        shell: Entity<FocusShell>,
        wake: Wake,
        run: &'a SessionSmokeRun,
        lane: Lane,
    ) -> AppDriver<'a> {
        AppDriver {
            cx,
            shell,
            wake,
            run,
            lane,
            background: None,
            log: None,
            first: None,
        }
    }

    /// Arm the lane's pane's [`FirstFrames`] for a timed launch, hooking it into the pane
    /// first if this pane has none yet.
    fn arm_first_frames(&mut self) {
        let Some(pane) = self.pane() else {
            self.first = None;
            return;
        };
        let id = pane.entity_id();
        if self.first.as_ref().is_none_or(|(at, _)| *at != id) {
            let first = Rc::new(FirstFrames::default());
            let hooked: Rc<dyn PaneObserver> = first.clone();
            pane.update(self.cx, |p, _| p.observe(hooked));
            self.first = Some((id, first));
        }
        if let Some((_, first)) = &self.first {
            first.arm();
        }
    }

    /// The armed [`FirstFrames`], if any.
    fn first_frames(&self) -> Option<&FirstFrames> {
        self.first
            .as_ref()
            .map(|(_, f)| &**f)
            .filter(|f| f.armed.get())
    }

    /// Time every launch from here on: each one's stamps and herdr calls go into `log`.
    pub(crate) fn timing(mut self, log: LaunchLog) -> Self {
        self.log = Some(log);
        self
    }

    /// The launches timed so far.
    pub(crate) fn take_log(&mut self) -> Option<LaunchLog> {
        self.log.take()
    }

    /// Drive `lane` from here on.
    pub(crate) fn set_lane(&mut self, lane: Lane) {
        self.lane = lane;
    }

    /// The app's async context.
    pub(crate) fn cx(&mut self) -> &mut AsyncApp {
        self.cx
    }

    /// The lane shows in the focus view, so its pane is the one that attaches.
    pub(crate) async fn show(&mut self) -> Result<(), String> {
        let (key, wt) = (self.lane.key.clone(), self.lane.worktree.clone());
        if show_lane(&self.shell, &self.wake, (&key, &wt), self.cx).await {
            Ok(())
        } else {
            Err(format!("{key}/{wt} did not show"))
        }
    }
}

impl AppDriver<'_> {
    fn lane_key(&self) -> String {
        format!("{}/{}", self.lane.key, self.lane.worktree)
    }

    /// The shown pane, if it is the lane's.
    fn pane(&mut self) -> Option<Entity<TerminalPane>> {
        let want = self.lane_key();
        let pane = shown(&self.shell, self.cx)?;
        pane.read_with(self.cx, |p, _| p.lane() == want)
            .then_some(pane)
    }
}

impl Driver for AppDriver<'_> {
    async fn live_server(&mut self) -> Result<Option<ServerId>, String> {
        self.cx
            .background_executor()
            .spawn({
                let pin = self.run.place.live_pin.clone();
                let home = self.run.place.home.home();
                let vars = self.run.place.live_vars.clone();
                async move { read_live_server(&home, pin, &vars) }
            })
            .await
    }

    async fn ready(&mut self) -> Result<(), String> {
        self.run
            .live
            .wait_for_sessions()
            .await
            .map_err(backend_error)?;
        let info = self
            .run
            .keitora
            .sessions
            .daemon_status()
            .await
            .map_err(backend_error)?;
        if info.state != DaemonState::Connected {
            return Err(format!(
                "the home's server is {:?}: {:?}",
                info.state, info.reason
            ));
        }
        // The lane shows from here on, so its pane is the one that attaches.
        self.show().await
    }

    fn home_server(&self) -> Option<ServerId> {
        self.run.host.started().map(|s| ServerId {
            pid: s.pid,
            start_time: s.start_time,
        })
    }

    async fn launch(&mut self) -> Result<u64, String> {
        if let Some(log) = &mut self.log {
            session_start::clear_recorded();
            log.begin(session_start::herdr_spawns());
        }
        if self.log.is_some() {
            self.arm_first_frames();
        }
        stamp("session_launch");
        let (p, w) = (&self.lane.resolved, &self.lane.worktree);
        self.run
            .keitora
            .sessions
            .session_launch(p, w, false)
            .await
            .map_err(backend_error)
    }

    async fn restart(&mut self) -> Result<u64, String> {
        let (p, w) = (&self.lane.resolved, &self.lane.worktree);
        self.run
            .keitora
            .sessions
            .session_restart(p, w, false)
            .await
            .map_err(backend_error)
    }

    async fn terminate(&mut self) -> Result<(), String> {
        let (p, w) = (&self.lane.resolved, &self.lane.worktree);
        self.run
            .keitora
            .sessions
            .session_terminate(p, w)
            .await
            .map_err(backend_error)
    }

    async fn attached(&mut self, gen: u64) -> Result<(), String> {
        let lane = self.lane_key();
        let source = self.run.source.clone();
        let shell = self.shell.clone();
        let done = wait_for(self.cx, &self.wake, STEP_TIMEOUT, |cx| {
            source.attached_gen(&lane) == Some(gen)
                && shown(&shell, cx).is_some_and(|p| {
                    p.read_with(cx, |p, _| p.lane() == lane && p.status() == Status::Running)
                        && has_row(&p, cx, FAKE_AGENT_BANNER)
                        && at_prompt(&p, cx)
                })
        })
        .await;
        if done {
            // Stamped by the pane itself when it came, if it was watched.
            if self
                .first_frames()
                .is_none_or(|f| f.snapshot.get().is_none())
            {
                stamp("first_snapshot");
            }
            Ok(())
        } else {
            Err(format!(
                "the pane never showed session {gen} at a prompt (attached: {:?})",
                self.run.source.attached_gen(&lane)
            ))
        }
    }

    async fn painted(&mut self) -> Result<(), String> {
        let (tx, rx) = futures::channel::oneshot::channel();
        self.run
            .window
            .update(self.cx, move |_, window, _| {
                window.refresh();
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |_, _| {
                        let _ = tx.send(());
                    });
                });
            })
            .map_err(|e| format!("the window is gone: {e}"))?;
        let timer = self.cx.background_executor().timer(STEP_TIMEOUT);
        match futures::future::select(rx, timer).await {
            futures::future::Either::Left((Ok(()), _)) => {
                if self.first_frames().is_none_or(|f| !f.painted.get()) {
                    stamp("first_painted");
                }
                if let Some((_, first)) = &self.first {
                    first.disarm();
                }
                if let Some(log) = &mut self.log {
                    log.end(session_start::recorded(), session_start::herdr_spawns());
                }
                Ok(())
            }
            _ => Err("no frame was painted after the pane attached".into()),
        }
    }

    async fn echo(&mut self, text: &str) -> Result<Duration, String> {
        let pane = self.pane().ok_or("the lane's pane is not shown")?;
        let at = Instant::now();
        let typed = pane.update(self.cx, |p, cx| p.send_text(&format!("echo {text}\r"), cx));
        if !typed {
            return Err("the pane took no input".into());
        }
        let shown = wait_for(self.cx, &self.wake, ECHO_TIMEOUT, |cx| {
            has_row(&pane, cx, text)
        })
        .await;
        if shown {
            Ok(at.elapsed())
        } else {
            Err(format!("{text} never showed"))
        }
    }

    async fn ended(&mut self) -> Result<(), String> {
        let lane = self.lane_key();
        let shell = self.shell.clone();
        let done = wait_for(self.cx, &self.wake, STEP_TIMEOUT, |cx| {
            shown(&shell, cx).is_some_and(|p| {
                p.read_with(cx, |p, _| {
                    p.lane() == lane && p.status() == Status::Terminated
                })
            })
        })
        .await;
        if done {
            Ok(())
        } else {
            Err("the pane never showed its session ended".into())
        }
    }

    fn terminated_on_disk(&self) -> Result<bool, String> {
        let flags = FlagStore::read_at(&self.run.place.herdr_home)?;
        Ok(flags.get(&self.lane.key, &self.lane.worktree).terminated)
    }

    async fn stop_all(&mut self) -> Result<(), String> {
        self.run
            .keitora
            .sessions
            .stop_all_sessions()
            .await
            .map_err(backend_error)
    }

    async fn all_offline(&mut self) -> Result<bool, String> {
        let hints = self
            .run
            .keitora
            .sessions
            .daemon_list_sessions()
            .await
            .map_err(backend_error)?;
        let flags = FlagStore::read_at(&self.run.place.herdr_home)?;
        Ok(hints.is_empty() && flags.to_resume().is_empty())
    }

    async fn shutdown(&mut self) -> Result<StopFacts, String> {
        let pid = self.run.host.started().map(|s| s.pid);
        self.run
            .keitora
            .sessions
            .daemon_shutdown()
            .await
            .map_err(backend_error)?;
        let stop = self
            .run
            .host
            .last_stop()
            .ok_or("the server's stop left no record")?;
        if pid.is_some_and(|p| p != stop.pid) {
            return Err(format!("the stop was of {}, not {pid:?}", stop.pid));
        }
        Ok(StopFacts {
            pid_gone: stop.process_gone,
            job_empty: stop.job_empty,
        })
    }

    async fn background(&mut self) -> Result<String, String> {
        let keitora = self.run.keitora.clone();
        let projects = keitora
            .projects
            .list_projects()
            .await
            .map_err(backend_error)?;
        let overview = keitora
            .projects
            .projects_overview()
            .await
            .map_err(backend_error)?;
        let (lane, db) = choose_background_lane(&projects, &overview)?;
        let tag = notification_tag(&lane.key, &lane.worktree);
        if !keitora_app::harness::counters::notifications_posted(&tag).is_empty() {
            return Err(format!("{tag} was posted before the step"));
        }
        let was = self.shell.update(self.cx, |s, cx| {
            let was = s.os_notifications();
            s.set_os_notifications(true, cx);
            was
        });
        self.background = Some((tag.clone(), was));
        keitora
            .sessions
            .session_launch(&lane.resolved, &lane.worktree, false)
            .await
            .map_err(backend_error)?;
        // The rail must see the lane up and idle first, from the fake agent's own row (so its
        // start-up `idle` can't land after the `waiting` below): a first look that is
        // already `waiting` is a silent baseline, not news.
        let shell = self.shell.clone();
        let (key, wt) = (lane.key.clone(), lane.worktree.clone());
        let idle = poll_for(self.cx, STEP_TIMEOUT, |cx| {
            rail_row(&shell, cx, &key, &wt).is_some_and(|r| {
                r.agent == Some(AgentPresence::Present) && r.state == SessionState::Idle
            })
        })
        .await;
        if !idle {
            return Err(format!("the rail never showed {key}/{wt} idle"));
        }
        // Where the backend reads it, as the agent's hook (which finds the DB through
        // the project's config) would write it.
        self.run
            .place
            .home
            .write_hook_at(Path::new(&db), &lane.worktree, SessionState::Waiting)?;
        let posted = poll_for(self.cx, POST_TIMEOUT, |_| {
            !keitora_app::harness::counters::notifications_posted(&tag).is_empty()
        })
        .await;
        let mine = keitora_app::harness::counters::notifications_posted(&tag);
        match mine.as_slice() {
            [p] if p.background => Ok(format!("posted {:?}", p.title)),
            _ if !posted => Err(format!("{key}/{wt} asked for input; nothing was posted")),
            _ => Err(format!(
                "{key}/{wt} asked for input; the app posted {mine:?}"
            )),
        }
    }

    async fn background_off(&mut self) -> Result<(), String> {
        if let Some((tag, was)) = self.background.take() {
            self.shell
                .update(self.cx, |s, cx| s.set_os_notifications(was, cx));
            let dismissed = self.cx.update(|cx| cx.dismiss_system_notification(&tag));
            dismissed.await;
        }
        Ok(())
    }

    async fn dump_pane(&mut self, step: &str) -> Result<Option<String>, String> {
        let dir = match self.run.out.as_ref().and_then(|o| o.parent()) {
            Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
            _ => self.run.place.root().to_path_buf(),
        };
        let binding = self
            .run
            .live
            .session_map()
            .and_then(|m| m.get(&self.lane.key, &self.lane.worktree));
        let server = match binding {
            Some(b) => {
                let host = self.run.host.clone();
                self.cx
                    .background_executor()
                    .spawn(async move { host.read_pane(&b.pane_id, DUMP_LINES) })
                    .await
            }
            None => Err("the lane has no pane bound".into()),
        };
        let screen: Vec<String> = match self.pane() {
            Some(p) => p.read_with(self.cx, |p, _| {
                let model = p.model();
                let (_, rows) = model.size();
                (0..usize::from(rows)).map(|r| model.row_text(r)).collect()
            }),
            None => vec!["(the lane's pane is not shown)".into()],
        };
        let file = dump_file(&dir, step);
        std::fs::write(&file, dump_text(step, server, &screen))
            .map_err(|e| format!("writing {}: {e}", file.display()))?;
        Ok(Some(file.display().to_string()))
    }
}

/// How many of a pane's last lines a failed step's dump reads from the server.
const DUMP_LINES: u32 = 200;

/// How often [`poll_for`] looks: what it waits on (the rail's store, the notification
/// record) wakes nothing the drive's [`Wake`] hears.
const POLL_EVERY: Duration = Duration::from_millis(100);

/// The file a failed wait step's pane dump goes to, in `dir`.
fn dump_file(dir: &std::path::Path, step: &str) -> PathBuf {
    dir.join(format!("pane-dump-{step}.txt"))
}

/// A pane dump's text: what the home's server read of the pane (or why it couldn't),
/// then the rows the app's pane shows.
fn dump_text(step: &str, server: Result<String, String>, screen: &[String]) -> String {
    let mut out =
        format!("pane dump after the failed step {step}\n\n== the server's pane read ==\n");
    match server {
        Ok(text) => out.push_str(&text),
        Err(e) => out.push_str(&format!("(no read: {e})")),
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("\n== the app's screen ==\n");
    for row in screen {
        out.push_str(row);
        out.push('\n');
    }
    out
}

/// Wait (bounded by `timeout`) until `done` holds, looking every [`POLL_EVERY`].
async fn poll_for(
    cx: &mut AsyncApp,
    timeout: Duration,
    mut done: impl FnMut(&mut AsyncApp) -> bool,
) -> bool {
    let exec = cx.background_executor().clone();
    let end = exec.now() + timeout;
    loop {
        if done(cx) {
            return true;
        }
        if exec.now() >= end {
            return false;
        }
        exec.timer(POLL_EVERY).await;
    }
}

/// `key`/`worktree`'s session row in the rail's overview, as the rail last read it.
fn rail_row(
    shell: &Entity<FocusShell>,
    cx: &mut AsyncApp,
    key: &str,
    worktree: &str,
) -> Option<keitora_surfaces::WorktreeSession> {
    shell.read_with(cx, |s, cx| {
        s.rail()
            .read(cx)
            .model()
            .read(cx)
            .store()
            .snap
            .overview
            .iter()
            .flatten()
            .filter(|o| o.key == key)
            .flat_map(|o| &o.sessions)
            .find(|r| r.worktree == worktree)
            .cloned()
    })
}

/// The scrubber the report from `place` goes through: the place's root, the user and the
/// host.
fn public_report(place: &SmokePlace, (user, host): (&str, &str)) -> keitora_probe::scrub::Scrubber {
    keitora_probe::scrub::Scrubber::new(place.root(), user, host)
}

/// Write the report, scrubbed of the home's root, the username and the machine name.
pub(crate) fn write_report(run: &SessionSmokeRun, value: &Value) {
    use keitora_probe::scrub::{identity, scrubbed_pretty, write_public_json};
    let mut value = value.clone();
    crate::platform_frames::add_env(&mut value);
    crate::perf::add_probe_objects(&mut value, crate::perf::Since::ProcessStart, None);
    let (user, host) = identity();
    let scrubber = public_report(&run.place, (&user, &host));
    match scrubbed_pretty(&value, &scrubber) {
        Ok(text) => println!("{text}"),
        Err(e) => eprintln!("keitora-harness: could not render the report: {e}"),
    }
    if let Some(path) = &run.out {
        if let Err(e) = write_public_json(path, &value, &scrubber) {
            eprintln!("keitora-harness: could not write the report: {e}");
        }
    }
}

/// Start `session-smoke` in the shown focus view.
pub fn start(shell: Entity<FocusShell>, run: SessionSmokeRun, cx: &mut App) {
    cx.spawn(async move |cx| {
        let report = match pick_lane(&run).await {
            Ok(lane) => {
                let name = format!("{}/{}", lane.key, lane.worktree);
                let wake = Wake::new(&shell, cx);
                let mut d = AppDriver::new(cx, shell.clone(), wake, &run, lane);
                run_report(&mut d, &name).await
            }
            Err(e) => json!({ "run": "session-smoke", "error": e, "ok": false }),
        };
        if report["ok"] != json!(true) {
            FAILED.store(true, Ordering::SeqCst);
        }
        write_report(&run, &report);
        shell.update(cx, |s, cx| s.shutdown(cx));
        cx.update(|cx| cx.quit());
    })
    .detach();
}

async fn run_report(d: &mut AppDriver<'_>, name: &str) -> Value {
    run(d, name, &token(), &PLAN).await
}

/// The lane from the backend's projects and the active project's worktrees.
pub(crate) async fn pick_lane(run: &SessionSmokeRun) -> Result<Lane, String> {
    let projects = run
        .keitora
        .projects
        .list_projects()
        .await
        .map_err(backend_error)?;
    let worktrees = run
        .keitora
        .projects
        .worktrees()
        .await
        .map_err(backend_error)?;
    choose_lane(&projects, &worktrees.worktrees, run.lane.as_ref())
}

#[cfg(test)]
mod tests {
    use super::{FirstFrames, PaneObserver};

    /// A timed launch's first paint counts only once armed, after its first Snapshot, and
    /// from that Snapshot's version on; it counts once, and a new launch arms it afresh.
    #[test]
    fn first_frames_take_the_first_paint_after_the_first_snapshot() {
        let f = FirstFrames::default();
        f.snapshot.set(Some(3));
        assert!(!f.stamps_paints(), "not armed");
        f.arm();
        assert!(!f.stamps_paints(), "no Snapshot yet");
        f.snapshot.set(Some(3));
        assert!(f.stamps_paints());
        f.painted(2, std::time::Instant::now());
        assert!(!f.painted.get(), "an older version's paint");
        f.painted(3, std::time::Instant::now());
        assert!(f.painted.get() && !f.stamps_paints());
        f.arm();
        assert!(f.snapshot.get().is_none() && !f.painted.get());
        f.disarm();
        assert!(!f.stamps_paints());
    }

    use super::*;
    use futures::executor::block_on;
    use keitora_surfaces::CliKind;

    /// A driver that plays a run, failing the step named in `fail`.
    struct Fake {
        fail: Option<&'static str>,
        calls: Vec<String>,
        gen: u64,
        live: Vec<Result<Option<ServerId>, String>>,
        stop: StopFacts,
    }

    const LIVE: ServerId = ServerId {
        pid: 100,
        start_time: 7,
    };

    impl Fake {
        fn new() -> Self {
            Fake {
                fail: None,
                calls: Vec::new(),
                gen: 0,
                live: vec![Ok(Some(LIVE)), Ok(Some(LIVE))],
                stop: StopFacts {
                    pid_gone: true,
                    job_empty: true,
                },
            }
        }

        fn step(&mut self, name: &str) -> Result<(), String> {
            self.calls.push(name.to_string());
            match self.fail {
                Some(f) if f == name => Err(format!("{name} failed")),
                _ => Ok(()),
            }
        }
    }

    impl Driver for Fake {
        async fn live_server(&mut self) -> Result<Option<ServerId>, String> {
            self.live.remove(0)
        }
        async fn ready(&mut self) -> Result<(), String> {
            self.step("ready")
        }
        fn home_server(&self) -> Option<ServerId> {
            Some(ServerId {
                pid: 4242,
                start_time: 9,
            })
        }
        async fn launch(&mut self) -> Result<u64, String> {
            self.step("launch")?;
            self.gen += 1;
            Ok(self.gen)
        }
        async fn restart(&mut self) -> Result<u64, String> {
            self.step("restart")?;
            self.gen += 1;
            Ok(self.gen)
        }
        async fn terminate(&mut self) -> Result<(), String> {
            self.step("terminate")
        }
        async fn attached(&mut self, gen: u64) -> Result<(), String> {
            self.step(&format!("attached {gen}"))
        }
        async fn painted(&mut self) -> Result<(), String> {
            Ok(())
        }
        async fn echo(&mut self, text: &str) -> Result<Duration, String> {
            self.step(&format!("echo {text}"))?;
            Ok(Duration::from_millis(12))
        }
        async fn ended(&mut self) -> Result<(), String> {
            self.step("ended")
        }
        fn terminated_on_disk(&self) -> Result<bool, String> {
            Ok(self.fail != Some("flag"))
        }
        async fn stop_all(&mut self) -> Result<(), String> {
            self.step("stop_all")
        }
        async fn all_offline(&mut self) -> Result<bool, String> {
            self.step("all_offline").map(|()| true)
        }
        async fn shutdown(&mut self) -> Result<StopFacts, String> {
            self.step("shutdown")?;
            Ok(self.stop)
        }
        async fn background(&mut self) -> Result<String, String> {
            self.step("background")?;
            Ok("posted".into())
        }
        async fn background_off(&mut self) -> Result<(), String> {
            self.step("background_off")
        }
        async fn dump_pane(&mut self, step: &str) -> Result<Option<String>, String> {
            self.calls.push(format!("dump {step}"));
            Ok(Some(format!("pane-dump-{step}.txt")))
        }
    }

    fn names(report: &Value) -> Vec<String> {
        report["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["step"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn a_clean_run_goes_through_every_step_in_order() {
        let mut d = Fake::new();
        let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
        assert_eq!(r["ok"], json!(true), "{r:#}");
        assert_eq!(r["failed_step"], Value::Null);
        assert_eq!(
            d.calls,
            [
                "ready",
                "launch",
                "attached 1",
                "echo e2e-abc-1",
                "terminate",
                "ended",
                "launch",
                "attached 2",
                "echo e2e-abc-2",
                "restart",
                "attached 3",
                "echo e2e-abc-3",
                "background",
                "background_off",
                "stop_all",
                "all_offline",
                "shutdown",
            ]
        );
        assert_eq!(names(&r).len(), PLAN.len());
        assert!(r["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["ok"] == json!(true) && s["ms"].is_number()));
        assert_eq!(r["echo_ms"], json!([12.0, 12.0, 12.0]));
        assert_eq!(r["lane"], json!("proj/alpha"));
        assert_eq!(r["home_server"], json!({ "pid": 4242, "start_time": 9 }));
        assert_eq!(
            r["home_server_stop"],
            json!({ "pid_gone": true, "job_empty": true })
        );
        assert_eq!(
            r["live_server_before"],
            json!({ "pid": 100, "start_time": 7 })
        );
        assert_eq!(r["live_server_after"], r["live_server_before"]);
        assert_eq!(r["live_server_unchanged"], json!(true));
        assert_eq!(r["steps"][1]["detail"], json!("gen 1"));
    }

    #[test]
    fn a_failed_step_skips_the_rest_but_still_stops_everything() {
        let mut d = Fake::new();
        d.fail = Some("echo e2e-abc-1");
        let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
        assert_eq!(r["ok"], json!(false));
        assert_eq!(r["failed_step"], json!("echo"));
        assert_eq!(
            names(&r),
            [
                "server_ready",
                "launch",
                "first_snapshot",
                "echo",
                "background_off",
                "stop_all",
                "server_stop"
            ]
        );
        assert!(r["steps"][3]["error"].as_str().unwrap().contains("failed"));
        assert_eq!(d.calls.last().map(String::as_str), Some("shutdown"));
        // A flag not on disk fails its own step.
        let mut d = Fake::new();
        d.fail = Some("flag");
        let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
        assert_eq!(r["failed_step"], json!("terminated_flag_on_disk"));
        // A failed background step still turns notifications off before stopping.
        let mut d = Fake::new();
        d.fail = Some("background");
        let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
        assert_eq!(r["failed_step"], json!("background_attention"));
        assert_eq!(
            d.calls[d.calls.len() - 3..],
            ["background_off", "stop_all", "shutdown"]
        );
    }

    #[test]
    fn a_failed_wait_step_dumps_the_pane_before_anything_is_stopped() {
        let mut d = Fake::new();
        d.fail = Some("echo e2e-abc-1");
        let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
        assert_eq!(r["failed_step"], json!("echo"));
        assert_eq!(r["steps"][3]["pane_dump"], json!("pane-dump-echo.txt"));
        let at = d.calls.iter().position(|c| c == "dump echo").unwrap();
        assert_eq!(d.calls[at - 1], "echo e2e-abc-1");
        assert_eq!(
            d.calls[at + 1],
            "background_off",
            "dumped before the clean-up"
        );
        for (fail, step) in [("attached 1", "first_snapshot"), ("ended", "pane_ended")] {
            let mut d = Fake::new();
            d.fail = Some(fail);
            let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
            assert_eq!(r["failed_step"], json!(step));
            assert!(d.calls.contains(&format!("dump {step}")), "{:?}", d.calls);
        }
        // A step that waits on no pane dumps nothing, and a clean run dumps nothing.
        for fail in [Some("launch"), Some("stop_all"), None] {
            let mut d = Fake::new();
            d.fail = fail;
            block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
            assert!(!d.calls.iter().any(|c| c.starts_with("dump")), "{fail:?}");
        }
    }

    #[test]
    fn a_pane_dump_holds_the_server_read_then_the_app_screen() {
        let screen = vec![
            "keitora fake agent: claude ready".to_string(),
            "claude>".into(),
        ];
        let text = dump_text("echo", Ok("a\nb".into()), &screen);
        assert_eq!(
            text,
            "pane dump after the failed step echo\n\n== the server's pane read ==\na\nb\n\n\
             == the app's screen ==\nkeitora fake agent: claude ready\nclaude>\n"
        );
        let text = dump_text("echo", Err("not ours".into()), &[]);
        assert!(text.contains("(no read: not ours)\n"), "{text}");
        let dir = std::path::Path::new(r"D:\scratch\run");
        assert_eq!(dump_file(dir, "echo"), dir.join("pane-dump-echo.txt"));
    }

    #[test]
    fn a_live_server_that_changed_or_a_stop_that_left_anything_fails_the_run() {
        let mut d = Fake::new();
        d.live = vec![
            Ok(Some(LIVE)),
            Ok(Some(ServerId {
                pid: 100,
                start_time: 8,
            })),
        ];
        let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
        assert_eq!(r["live_server_unchanged"], json!(false));
        assert_eq!(r["ok"], json!(false));
        // No live server before or after is unchanged.
        let mut d = Fake::new();
        d.live = vec![Ok(None), Ok(None)];
        let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
        assert_eq!(r["ok"], json!(true));
        assert_eq!(r["live_server_before"], Value::Null);
        // A live read that fails is never unchanged.
        let mut d = Fake::new();
        d.live = vec![Err("unreadable".into()), Ok(Some(LIVE))];
        let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
        assert_eq!(r["ok"], json!(false));
        assert_eq!(r["live_server_before"], json!({ "error": "unreadable" }));
        // A stop that left the PID or the Job behind fails its step.
        let mut d = Fake::new();
        d.stop.job_empty = false;
        let r = block_on(run(&mut d, "proj/alpha", "e2e-abc", &PLAN));
        assert_eq!(r["failed_step"], json!("server_stop"));
        assert_eq!(r["ok"], json!(false));
    }

    fn project(name: &str, resolved: &str, active: bool, wts: &[&str]) -> ProjectSummary {
        ProjectSummary {
            name: name.into(),
            resolved_name: resolved.into(),
            root: String::new(),
            active,
            db_path: String::new(),
            worktrees: wts.iter().map(|w| w.to_string()).collect(),
            backend: String::new(),
        }
    }

    fn wt(name: &str, status: WorktreeStatus) -> WorktreeInfo {
        WorktreeInfo {
            name: name.into(),
            path: String::new(),
            status,
            cli: CliKind::Claude,
            terminated: false,
        }
    }

    #[test]
    fn the_lane_is_the_one_asked_for_or_the_active_projects_first_available() {
        let projects = [
            project("proj", "proj-core", true, &["proj", "alpha"]),
            project("other-proj", "other", false, &["main"]),
        ];
        let wts = [
            wt("proj", WorktreeStatus::Missing),
            wt("alpha", WorktreeStatus::Available),
        ];
        assert_eq!(
            choose_lane(&projects, &wts, None).unwrap(),
            Lane {
                key: "proj".into(),
                resolved: "proj-core".into(),
                worktree: "alpha".into(),
            }
        );
        let want = ("other-proj".to_string(), "main".to_string());
        assert_eq!(
            choose_lane(&projects, &wts, Some(&want)).unwrap().resolved,
            "other"
        );
        for bad in [("nope", "main"), ("other-proj", "alpha")] {
            let want = (bad.0.to_string(), bad.1.to_string());
            assert!(
                choose_lane(&projects, &wts, Some(&want)).is_err(),
                "{bad:?}"
            );
        }
        let missing = [wt("proj", WorktreeStatus::Missing)];
        assert!(choose_lane(&projects, &missing, None).is_err());
        assert!(
            choose_lane(&projects[1..], &wts, None).is_err(),
            "no active project"
        );
    }

    #[test]
    fn the_background_lane_is_another_projects_first_available_worktree() {
        let overview = |key: &str, wts: Vec<WorktreeInfo>| ProjectOverview {
            key: key.into(),
            resolved_name: key.into(),
            worktrees: wts,
            sessions: Vec::new(),
            active_tasks: Vec::new(),
        };
        let mut projects = vec![
            project("proj", "proj-core", true, &["proj"]),
            project("other-proj", "other", false, &["gone"]),
            project("shared-tools", "shared-tools", false, &["alpha", "bravo"]),
        ];
        projects[2].db_path = "D:/scratch/shared-tools.db".into();
        let all = [
            overview("proj", vec![wt("proj", WorktreeStatus::Available)]),
            overview("other-proj", vec![wt("gone", WorktreeStatus::Missing)]),
            overview(
                "shared-tools",
                vec![
                    wt("alpha", WorktreeStatus::Missing),
                    wt("bravo", WorktreeStatus::Available),
                ],
            ),
        ];
        let (lane, db) = choose_background_lane(&projects, &all).unwrap();
        assert_eq!(
            lane,
            Lane {
                key: "shared-tools".into(),
                resolved: "shared-tools".into(),
                worktree: "bravo".into(),
            }
        );
        assert_eq!(db, "D:/scratch/shared-tools.db");
        assert!(choose_background_lane(&projects[..2], &all).is_err());
    }

    #[test]
    fn a_token_is_e2e_and_ten_hex_digits() {
        let t = token();
        assert!(t.starts_with("e2e-") && t.len() == 14, "{t}");
        assert!(t[4..].chars().all(|c| c.is_ascii_hexdigit()));
    }

    /// The run goes only on a Test home: another folder is refused before anything runs,
    /// and the background step's hook write stays inside the home.
    #[test]
    fn the_run_goes_on_a_test_home_only() {
        let th = TestHome::temp(&keitora_surfaces::World::standard());
        let lanes = ServerLanes {
            lanes: Vec::new(),
            pane_vars: Vec::new(),
            herdr_home: th.herdr_home(),
            herdr_pin: None,
            login_tools: None,
        };
        let place = SmokePlace::on(th.root(), &lanes, &[]).unwrap();
        assert_eq!(place.root(), th.root());
        assert_eq!(place.herdr_home, th.herdr_home());
        let elsewhere = tempfile::TempDir::new().unwrap();
        assert!(SmokePlace::on(elsewhere.path(), &lanes, &[]).is_err());
        let outside = elsewhere.path().join("tasks.db");
        assert!(place
            .home
            .write_hook_at(&outside, "alpha", SessionState::Waiting)
            .is_err());
    }
}
