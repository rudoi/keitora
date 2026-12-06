//! Sessions on the home's own herdr server: a shell lane in every registered worktree on
//! disk, each running the worktree's agent when the launcher can launch it.
//!
//! The server comes in through [`SessionHost`]; a backend without one answers every session
//! action `Unavailable` without a host call. Every action runs on the backend's session
//! worker, never the rail's, in these orders:
//!
//! - **launch** clears the terminated flag, asks the launcher for the worktree CLI's
//!   executable and fills the lane's hooks (either refusal opens nothing), creates the new
//!   pane in the worktree with the home's pane env (the server's live gate checks it), then
//!   closes the lane's old pane and marks its hook row `offline` in the project's task DB
//!   (the last agent's state must not read as the new one's; the reset creates the DB if it
//!   had none), then runs the agent in the new pane, binds it with the next generation once
//!   it is seen and marks the session live once it stays. A refused create leaves the lane
//!   as it was. A Codex launch then watches for Codex's own update screen. A launcher that
//!   can't launch opens a plain shell on a rail launch, and refuses a restart;
//! - **which conversation** a launch or restart comes back in: the worktree's, from the
//!   resume store ([`resume::ResumeStore`], `resume.db` in the home's herdr home) and the
//!   registry's id, unless the user asked for a fresh one. Right before a Claude session is
//!   resolved, its newest transcript in the home's Claude projects folder is observed into the store
//!   (so a `/clear` or a new conversation is what a restart resumes); a fresh start then
//!   clears the id, never accepted again. Codex ids come from transfers only (written
//!   through the transfer's resume record). The typed line is the core's launch line
//!   with the project's autonomy and the CLI's resume words (Claude's `--resume <id>` or
//!   `--continue`, Codex's `resume <id>` or `resume --last`); an id too long to type
//!   continues instead. A launch that did not start a new conversation tells the rail how it came
//!   back ([`Event::ResumeNotice`], or [`Event::PlainShellNotice`] for a plain shell opened
//!   because the panes' shell can't start an agent; after its `SessionsChanged` and `WorktreesChanged`);
//! - **an agent that exits at once** after a resume or a continue (its pane gone from the
//!   server's list before or within [`pane_io::EARLY_EXIT_WINDOW`] of being seen running)
//!   found nothing to come back to. Its pane is bound as soon as it is seen, so the view
//!   attaches at once, and the watch runs after the bind while the lane is still pending
//!   (no reader outside the launch takes it for a running session, nor its exit for a
//!   quit). An exit unbinds the pane, and the agent is launched again one step weaker
//!   (resume, then continue, then fresh) on a new pane with the next generation, and the
//!   notice says it fell back. The flags and events are written only once a pane stays.
//!   The stored id is kept, so a slow start never loses a good conversation. A fresh
//!   launch is never watched, and one whose pane is gone fails at once;
//! - **a launch that gives up** (its agent never seen, or gone after every step) reads the
//!   pane's screen before closing it, and fails with the launch's reason: Codex parked on
//!   its update screen as `AgentUpdatePrompt: codex`, anything else as
//!   `<cli> did not start: <reason> (tried: <steps>)` ([`launch_error`]);
//! - **a lane's hooks** are filled before its agent is asked for a run line: the lane's
//!   own worktree, under the writer's fill rules (gaps only), once per launch; a fill that
//!   leaves the agent hookless refuses the launch, as
//!   `<cli> did not start: Keitora's hooks could not be written for <project>: <why>`,
//!   before any pane is made;
//! - **an agent the user quit**: a job queued on the session worker after each overlay
//!   poll tick ([`Sessions::check_quit`]) finds a bound pane gone from the server's list
//!   (the binding and the server unchanged since it looked), forgets it and clears its live
//!   flag, so neither a restart of the server nor the next app start brings it back; a
//!   list that can't be read is never a quit;
//! - **terminate** persists the terminated flag and tells recovery first (even with the
//!   server down), then closes the pane (gated while recovering);
//! - **a transfer in flight** holds its worktree: a rail launch and a terminate are refused
//!   and a resume skips it, while the overlay's restart and the transfer's own pane calls
//!   go on;
//! - **restart** is refused on a terminated session, else closes and launches again;
//! - **stop all** closes this server's panes only and clears every live flag (so no live
//!   lane is left waiting for the user to relaunch it);
//! - **daemon shutdown** tells recovery to stand down, then stops the server through the
//!   host (the server's Job-scoped stop); the flags stay for the next start;
//! - **recovery** ([`recovery`]): the app's start, a daemon restart and an exit of the
//!   server's own each hand over to the shared recovery machine, which (re)starts the
//!   server, then launches again every session the flags record as live and not
//!   terminated, through the same launch path (a new server always starts empty), one at
//!   a time, each resuming its conversation;
//! - **the app's start on a server an earlier run left** (it outlives the app): the start
//!   adopts it, and every live session whose recorded pane ([`SavedPane`]) it still runs is
//!   taken back as it was (its pane, its generation, no resume); a session whose pane is
//!   gone resumes as above. A server that started anew takes nothing back. A resume runs only under the generation the
//!   sessions hold: recovery's own, taken at each reconcile, and moved on whenever the
//!   server goes (before recovery hears of it), so a resume still queued for an older
//!   server does nothing. A user restart takes a new generation for recovery without
//!   moving it: recovery may drop the request, and its resumes must then still run;
//! - **an exit of its own**: the host says so, and the server reads as down at once (its
//!   panes forgotten, the rail told); the flags stay, and recovery restarts it.
//!
//! The flags live in [`FlagStore`]; the running panes in [`SessionMap`], which the app's
//! pane source shares.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use keitora_core::hooks::facts::{ClaudeSettings, LaunchRecord};
use keitora_core::locks::lock;
use keitora_core::recovery::driver::{GateView, ResumeReport};
use keitora_core::recovery::machine::{Phase, ResumeMode, ResumeOutcomeKind};
use keitora_core::resume::{ResumeDecision, ResumeOutcome};
use keitora_core::server::{DeathEvent, DeathSource, Generation, ReconcileOutcome, ServerInstance};
use keitora_core::session::SessionKey;
use keitora_surfaces::{BackendError, Event};
use keitora_surfaces::{DaemonInfo, DaemonRecovery, DaemonState, DaemonStats, SessionHint};
use keitora_tasks::{CliKind, LocalStore, ProjectConfig, UserConfig};

use crate::hooks::LivePaths;
use crate::real::{ProjectRead, State};
use crate::registry_view::RegistryView;

pub(crate) mod dock;
pub mod flags;
pub mod hold;
pub mod host;
mod launch_error;
pub mod launcher;
pub mod map;
pub mod moved;
pub(crate) mod overlay;
pub mod pane_io;
pub(crate) mod recovery;
pub(crate) mod resume;

// Another crate's tests run the backend over it too; some of it serves only the
// Windows-only launch tests.
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(
    any(not(test), not(any(windows, target_os = "macos"))),
    allow(dead_code)
)]
pub mod fake;
#[cfg(test)]
mod tests;

pub use flags::{Flag, FlagEntry, FlagStore, SavedLaunch, SavedPane, SessionFlags};
pub use host::{AgentArgs, HostError, HostPane, HostStart, HostStatus, SessionHost};
use launcher::{LiveAgentLauncher, Unlaunchable};
pub use map::{Binding, SessionMap};
use moved::{LaunchHow, MovedResult};
use overlay::SessionOverlay;
use pane_io::{unlisted, Seen, EARLY_EXIT_WINDOW, SEEN_CAP};
pub use pane_io::{HostParts, PaneIo, PaneKey, PaneProcesses, ProcessImage};
use recovery::Recovery;
pub use recovery::{map_payload, SessionTuning};
use resume::ResumeStore;

/// Where a live launch's hook fill looks the live binaries and the global Antigravity files
/// up.
pub(crate) type HookLive = Arc<dyn Fn() -> LivePaths + Send + Sync>;

/// What a live launch fills its lane's hooks with: the live binaries' lookup (the writer's
/// and the health repairs').
#[derive(Clone)]
pub(crate) struct LaunchHooks {
    pub(crate) live: HookLive,
}

/// Why a launch whose pane never showed its agent gave up.
const NEVER_RAN: &str = "the pane never ran";

/// How many of a pane's last lines a launch that gave up reads for Codex's update screen.
const GAVE_UP_LINES: u32 = 40;

/// Where the sessions keep their flags, and what kind of sessions they are.
#[derive(Clone, Debug)]
pub struct SessionPaths {
    /// The server's home, and the flag store's folder.
    pub herdr_home: PathBuf,
    /// What every pane carries besides the server's `PATH`: the Keitora pane marker and CLI,
    /// and the Run settings' Keitora homes.
    pub shell_env: Vec<(&'static str, OsString)>,
    /// The shell lanes, resolved when the home was built (a worktree added since has none
    /// until the next start). The whole registry is read.
    pub lanes: Vec<LiveLane>,
    /// The Claude projects folder its agents keep their transcripts in; `None`: Claude's
    /// transcripts are not observed.
    pub claude_projects: Option<PathBuf>,
    /// Antigravity's per-conversation `brain` folder, whose `<id>` folders tell a resumable
    /// conversation; `None`: an Antigravity agent always starts fresh.
    pub agy_brain: Option<PathBuf>,
    /// The registry's pinned herdr (`[pty].herdr_bin`), which the live gate's read-only
    /// client runs as; `None`: not pinned, discovered.
    pub herdr_pin: Option<PathBuf>,
}

/// One of the home's shell lanes: its registry key, worktree and folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveLane {
    pub key: String,
    pub worktree: String,
    pub dir: PathBuf,
}

#[derive(Debug, Default)]
struct Server {
    status: Option<HostStatus>,
    started_at: Option<u64>,
    /// Why the server isn't running, once a start or a stop said.
    reason: Option<String>,
    /// Bumped by every start and every stop: an exit heard for an older one is stale.
    epoch: u64,
    /// The running server, as recovery names it (a death reports it).
    instance: Option<ServerInstance>,
}

/// A session action's target: the project's registry key, its resolved name, the
/// worktree's folder and the project's task DB (where its agent's hooks write).
struct Target {
    key: String,
    resolved: String,
    dir: PathBuf,
    db: PathBuf,
}

/// What a per-CLI launch does when the pane's process list never names the vetted fake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchSeen {
    /// The pane is closed and the launch fails.
    Require,
    /// As `Require`, except when the process list names no process at all (an empty or
    /// missing list, or no answer): the pane stays up, and its binding is recorded as
    /// unsendable, so nothing is ever typed into it.
    KeepUnsendable,
}

/// The policy every launch runs under; flipping it is this one line.
pub(crate) const LAUNCH_SEEN: LaunchSeen = LaunchSeen::Require;

/// How a launched agent runs: its CLI, and whether its pane was kept unconfirmed.
struct Launched {
    cli: CliKind,
    unsendable: bool,
    /// Its executable is a batch shim ([`pane_io::is_shim`]).
    via_shim: bool,
}

/// The agent a launch runs: the launcher's executable (the launcher vetted it), the
/// conversation it comes back in, and the project's autonomy for its launch line.
struct Agent {
    exe: PathBuf,
    cli: CliKind,
    decision: ResumeDecision,
    autonomy: bool,
}

/// What running an agent in its pane came to.
enum Ran {
    Up(Launched),
    /// A resumed or continued agent exited at once: its pane is gone.
    Exited,
    /// The pane never showed its agent (or a fresh one's pane is gone), for `reason`
    /// (`code`: the launch record's): the launch gives up, its pane not yet closed.
    NotSeen {
        reason: String,
        code: &'static str,
    },
}

/// What a launch came to: its generation, and how its agent came back (a live lane's
/// shell reads as fresh).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaunchResult {
    pub(crate) gen: u64,
    pub(crate) outcome: ResumeOutcome,
    /// The launch fell back to a weaker decision than it started with.
    pub(crate) fell_back: bool,
}

/// The model's word for a core resume outcome.
fn model_outcome(o: ResumeOutcome) -> keitora_surfaces::ResumeOutcome {
    match o {
        ResumeOutcome::Resumed => keitora_surfaces::ResumeOutcome::Resumed,
        ResumeOutcome::Continued => keitora_surfaces::ResumeOutcome::Continued,
        ResumeOutcome::Fresh => keitora_surfaces::ResumeOutcome::Fresh,
    }
}

/// `d`, or the next weaker launch ([`keitora_core::resume::next_fallback`]: a continue, or
/// for Antigravity a fresh start) when its id can't be typed on the agent's line: the
/// server's own rule (over [`host::RESUME_ID_MAX`] bytes, or not a safe id).
fn degrade(d: ResumeDecision) -> ResumeDecision {
    match d {
        ResumeDecision::Resume { ref id, .. } if !crate::server::agent::resume_id(id) => {
            keitora_core::resume::next_fallback(&d).unwrap_or(ResumeDecision::Fresh)
        }
        d => d,
    }
}

/// The refusal of a rail launch or a terminate while `wt`'s transfer runs.
pub(crate) fn held_text(wt: &str) -> String {
    format!("a transfer is running for @{wt}")
}

/// The sessions of one home, over its host.
pub(crate) struct Sessions {
    host: Arc<dyn SessionHost>,
    io: Arc<dyn PaneIo>,
    paths: SessionPaths,
    store: FlagStore,
    map: SessionMap,
    server: Mutex<Server>,
    /// The launch policy: [`LAUNCH_SEEN`] (a test may set another).
    launch_seen: Mutex<LaunchSeen>,
    /// Each worktree's conversation.
    resume: ResumeStore,
    /// The generation a resume must carry to run: recovery's own, taken when it reconciles
    /// with a running server, and moved on whenever the server goes (a death, the app's
    /// start, a shutdown) before recovery hears of it, so a resume queued for an older
    /// server does nothing. Never moved by a user restart (recovery may drop it, and then
    /// keeps resuming under the generation it holds). Not the server's epoch (the
    /// stale-exit filter).
    generation: AtomicU64,
    /// The last generation handed out: every new one is greater, whoever asked for it.
    issued: AtomicU64,
    /// Server starts so far: each start's [`ServerInstance::start_time`] (from 1, never
    /// repeated, so two starts never read as one even when a pid is reused).
    starts: AtomicU64,
    /// The recovery driver's handle and view, once the backend attached them.
    recovery: OnceLock<Recovery>,
    /// Who launches agents on the lanes ([`Unlaunchable`] until the backend gives its own).
    launcher: Arc<dyn LiveAgentLauncher>,
    /// What a live launch fills its lane's hooks with (no binaries until the backend gives
    /// its lookup, so a live agent launch is refused).
    hooks: LaunchHooks,
    /// Each live lane's last agent launch, for the health checks (in memory: a restart
    /// forgets them).
    launches: Mutex<HashMap<SessionKey, LaunchRecord>>,
    /// What became of the sessions brought over from the old app, by registry key and
    /// worktree (in memory: a restart tries the rest again).
    moved: Mutex<HashMap<(String, String), MovedResult>>,
    /// Whether everything waits for the old app's sessions to be moved.
    hold: Mutex<hold::Hold>,
    /// The rail dock's read-out of the server, told each poll pass ([`Sessions::tell_dock`]).
    dock: Mutex<dock::Dock>,
    /// What reads the server's process for the dock (its own lock: a reading takes a while).
    gauge: Mutex<keitora_core::perf::gauge::ProcessGauge>,
    /// Run by a terminate right after it told recovery, before it closes the pane: a test
    /// lets the driver act on the cancel there.
    #[cfg(test)]
    after_terminate_told: Mutex<Option<TerminateHook>>,
}

/// What a test runs in a terminate once it told recovery ([`Sessions::after_terminate_told`]).
#[cfg(test)]
type TerminateHook = Box<dyn Fn(&Sessions) + Send>;

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Sessions {
    pub(crate) fn new(parts: HostParts, paths: SessionPaths) -> Sessions {
        let (store, note) = FlagStore::open(&paths.herdr_home);
        if let Some(note) = note {
            eprintln!("keitora-app: the session flags: {note}");
        }
        let (resume, note) = ResumeStore::open(&paths.herdr_home);
        if let Some(note) = note {
            eprintln!("keitora-app: the resume store: {note}");
        }
        Sessions {
            host: parts.host,
            io: parts.io,
            paths,
            store,
            map: SessionMap::default(),
            server: Mutex::new(Server::default()),
            launch_seen: Mutex::new(LAUNCH_SEEN),
            resume,
            generation: AtomicU64::new(0),
            issued: AtomicU64::new(0),
            starts: AtomicU64::new(0),
            recovery: OnceLock::new(),
            launcher: Arc::new(Unlaunchable),
            hooks: LaunchHooks {
                live: Arc::new(LivePaths::default),
            },
            launches: Mutex::default(),
            moved: Mutex::default(),
            hold: Mutex::default(),
            dock: Mutex::default(),
            gauge: Mutex::default(),
            #[cfg(test)]
            after_terminate_told: Mutex::default(),
        }
    }

    /// Remember `rec` as `key`'s last live launch.
    fn note_launch(&self, key: &SessionKey, rec: LaunchRecord) {
        lock(&self.launches).insert(key.clone(), rec);
    }

    /// Record on `key`'s last live launch that it gave up (`code`); nothing without one.
    fn note_start_refused(&self, key: &SessionKey, code: &str) {
        if let Some(rec) = lock(&self.launches).get_mut(key) {
            rec.start_refused = Some(code.to_string());
        }
    }

    /// `key`'s last live agent launch in this process.
    pub(crate) fn last_launch(&self, key: &SessionKey) -> Option<LaunchRecord> {
        lock(&self.launches).get(key).cloned()
    }

    /// These sessions with `launcher` launching agents on live lanes.
    pub(crate) fn with_launcher(self, launcher: Arc<dyn LiveAgentLauncher>) -> Sessions {
        Sessions { launcher, ..self }
    }

    /// Who launches agents on these sessions' live lanes (and vets a live flow's CLIs).
    pub(crate) fn launcher(&self) -> &Arc<dyn LiveAgentLauncher> {
        &self.launcher
    }

    /// These sessions filling a live lane's hooks under `hooks` before its agent launches.
    pub(crate) fn with_hooks(self, hooks: LaunchHooks) -> Sessions {
        Sessions { hooks, ..self }
    }

    /// Whether a launch on a live lane starts an agent: a Restart (fresh or not) always asks the launcher (which may refuse), and any other
    /// launch (the rail's, fresh or not, boot's or recovery's) does when the launcher can
    /// launch at all; otherwise the lane opens a plain shell.
    fn live_agent_launch(&self, restart: bool) -> bool {
        restart || self.launcher.can_launch()
    }

    /// Hand the sessions their recovery driver's handle and published view (once).
    pub(crate) fn attach_recovery(&self, recovery: Recovery) {
        let _ = self.recovery.set(recovery);
    }

    pub(crate) fn recovery(&self) -> Option<&Recovery> {
        self.recovery.get()
    }

    /// The gate view recovery last published (healthy without recovery; paused while held).
    pub(crate) fn gate_view(&self) -> GateView {
        if self.held() {
            return GateView {
                phase: Phase::Paused,
                ..GateView::default()
            };
        }
        self.recovery()
            .map_or_else(GateView::default, Recovery::view)
    }

    /// The phase of [`Sessions::gate_view`], without copying the view.
    pub(crate) fn gate_phase(&self) -> Phase {
        if self.held() {
            return Phase::Paused;
        }
        self.recovery().map_or(Phase::Healthy, Recovery::phase)
    }

    /// The recovery snapshot last emitted (healthy before the first, and without one).
    pub(crate) fn daemon_recovery(&self) -> DaemonRecovery {
        self.recovery()
            .map_or_else(DaemonRecovery::healthy, Recovery::snapshot)
    }

    /// The generation a resume must carry to run.
    /// The server this host runs, named by its home: what a delivery's baseline is stamped
    /// with, and what the turn engine judges against.
    pub(crate) fn server_id(&self) -> String {
        self.paths().herdr_home.to_string_lossy().into_owned()
    }

    pub(crate) fn generation(&self) -> Generation {
        Generation(self.generation.load(Ordering::SeqCst))
    }

    /// A generation never handed out before, for recovery's next episode.
    fn issue_generation(&self) -> Generation {
        Generation(self.issued.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// A new server generation (the server went): every resume of an older one is
    /// skipped (see [`Sessions::issue_generation`]).
    pub(crate) fn bump_generation(&self) -> Generation {
        let generation = self.issue_generation();
        self.generation.store(generation.0, Ordering::SeqCst);
        generation
    }

    /// Recovery reconciles under `generation`: its resumes run under it from now on. Taken
    /// only while the server runs; a server that went since recovery started it has moved
    /// the generation on already, and recovery hears of that next, so the resumes it is
    /// about to queue stay skipped. Checked and taken under the server's lock, which an
    /// exit's down-marking takes before the exit moves the generation on.
    pub(crate) fn adopt_generation(&self, generation: Generation) {
        let server = lock(&self.server);
        if server.status.as_ref().is_some_and(|s| s.running) {
            self.generation.store(generation.0, Ordering::SeqCst);
        }
    }

    /// Each worktree's conversation (a transfer records its own here).
    pub(crate) fn resume_store(&self) -> &ResumeStore {
        &self.resume
    }

    /// Run later launches under `policy` instead of [`LAUNCH_SEEN`].
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn set_launch_seen(&self, policy: LaunchSeen) {
        *lock(&self.launch_seen) = policy;
    }

    pub(crate) fn map(&self) -> SessionMap {
        self.map.clone()
    }

    pub(crate) fn host(&self) -> Arc<dyn SessionHost> {
        Arc::clone(&self.host)
    }

    pub(crate) fn io(&self) -> Arc<dyn PaneIo> {
        Arc::clone(&self.io)
    }

    pub(crate) fn paths(&self) -> &SessionPaths {
        &self.paths
    }

    pub(crate) fn connected(&self) -> bool {
        lock(&self.server)
            .status
            .as_ref()
            .is_some_and(|s| s.running)
    }

    fn require_up(&self) -> Result<(), BackendError> {
        if self.connected() {
            return Ok(());
        }
        Err(BackendError::Unavailable(
            "the home's herdr server is not running".into(),
        ))
    }

    /// Start the server (the session worker's first job) and listen for it exiting by
    /// itself, then hand the boot to recovery, which resumes the live sessions (or, when
    /// the start failed, retries it). A failed start still returns its error.
    pub(crate) fn boot(self: &Arc<Self>, s: &Arc<State>) -> Result<(), BackendError> {
        let started = self.start_step(s);
        self.map.clear();
        let generation = self.bump_generation();
        let live = started.as_ref().ok().copied();
        if self.hold_boot(live) {
            return started.map(drop);
        }
        if let Some(r) = self.recovery() {
            keitora_probe_counters::stamps::stamp("recovery_boot");
            r.handle.boot_recovery(generation, live, true, 0);
        }
        started.map(drop)
    }

    /// Start the server: record its status (and the instance recovery names it by), tell
    /// the rail, and listen for it exiting by itself. Boot's start, and recovery's.
    fn start_step(self: &Arc<Self>, s: &Arc<State>) -> Result<ServerInstance, BackendError> {
        let started = self.host.start();
        let (epoch, instance) = {
            let mut server = lock(&self.server);
            server.epoch += 1;
            match &started {
                Ok(status) => {
                    server.status = Some(status.clone());
                    server.started_at = Some(now_secs());
                    server.reason = None;
                    server.instance = Some(ServerInstance {
                        pid: status.pid.unwrap_or(0),
                        start_time: self.starts.fetch_add(1, Ordering::SeqCst) + 1,
                    });
                }
                Err(e) => {
                    server.status = None;
                    server.started_at = None;
                    server.reason = Some(format!("{e:?}"));
                    server.instance = None;
                }
            }
            (server.epoch, server.instance)
        };
        s.send(Event::DaemonStatus(self.daemon_info()));
        started.map_err(BackendError::from)?;
        self.watch_exit(s, epoch);
        Ok(instance.unwrap_or(ServerInstance {
            pid: 0,
            start_time: 0,
        }))
    }

    /// Recovery's start of the server (a worker job): with `stop_first` (a user restart of
    /// a running server) the server is stopped first, its panes forgotten. A new server
    /// starts empty: its start forgets every pane too.
    pub(crate) fn recovery_start(
        self: &Arc<Self>,
        s: &Arc<State>,
        stop_first: bool,
    ) -> Result<ServerInstance, String> {
        if stop_first && self.connected() {
            self.host.stop().map_err(|e| e.to_string())?;
            self.stopped("restarting");
            self.map.clear();
        }
        let started = self.start_step(s);
        if started.is_ok() {
            self.map.clear();
        }
        s.send(Event::SessionsChanged);
        started.map_err(|e| e.message().to_string())
    }

    /// Recovery reconciles with the running server under `generation`: on a server this
    /// start adopted, every live session whose recorded pane it still runs is taken back
    /// ([`Sessions::take_back`]); the rest of [`Sessions::recovery_plan`] is owed a resume.
    /// All taken back (and at least one): [`ReconcileOutcome::Adopted`], nothing resumed.
    pub(crate) fn reconcile(&self, s: &State, generation: Generation) -> ReconcileOutcome {
        self.adopt_generation(generation);
        let back = self.take_back(s);
        let to_resume: Vec<SessionKey> = self
            .recovery_plan(s)
            .into_iter()
            .filter(|k| !back.contains(k))
            .collect();
        if !back.is_empty() {
            s.send(Event::SessionsChanged);
            s.send(Event::WorktreesChanged);
        }
        if to_resume.is_empty() && !back.is_empty() {
            ReconcileOutcome::Adopted
        } else {
            ReconcileOutcome::NewGeneration { to_resume }
        }
    }

    /// Take back the panes the flags record for live sessions, from a server this start
    /// adopted: each one it still runs is bound again under its generation. A server that
    /// started anew runs none of them, and a pane it no longer runs is gone; either way the
    /// recorded panes are forgotten (those sessions resume). A taken-back pane whose session
    /// no longer resolves is closed. Gives the sessions taken back.
    fn take_back(&self, s: &State) -> Vec<SessionKey> {
        let adopted = lock(&self.server)
            .status
            .as_ref()
            .is_some_and(|st| st.running && st.how == HostStart::Adopted);
        let saved = self.store.flags().to_adopt();
        let forget = |keys: &[(String, String)]| {
            if keys.is_empty() {
                return;
            }
            if let Err(e) = self.write_flags(|f| {
                for (key, wt) in keys {
                    f.set_pane(key, wt, None);
                }
            }) {
                eprintln!("keitora-app: could not forget the sessions' old panes: {e:?}");
            }
        };
        let all: Vec<(String, String)> = saved
            .iter()
            .map(|(k, w, _)| (k.clone(), w.clone()))
            .collect();
        if !adopted || saved.is_empty() {
            forget(&all);
            return Vec::new();
        }
        let panes: Vec<HostPane> = saved
            .iter()
            .map(|(_, _, p)| HostPane {
                pane_id: p.pane_id.clone(),
                terminal_id: p.terminal_id.clone(),
            })
            .collect();
        let running = match self.host.adopt(&panes) {
            Ok(running) => running,
            Err(e) => {
                eprintln!("keitora-app: no pane taken back from the adopted server: {e}");
                forget(&all);
                return Vec::new();
            }
        };
        let mut back = Vec::new();
        let mut lost = Vec::new();
        for ((key, wt, p), pane) in saved.into_iter().zip(panes) {
            if !running.contains(&pane) {
                lost.push((key, wt));
                continue;
            }
            match self.target_key(s, &key, &wt) {
                Ok(t) => {
                    let mark = map::LaunchMark {
                        unsendable: p.unsendable,
                        via_shim: p.via_shim,
                    };
                    self.map.adopt(
                        &t.key,
                        &wt,
                        pane,
                        t.dir.clone(),
                        &t.resolved,
                        p.generation,
                        mark,
                    );
                    back.push(session_key(&t, &wt));
                }
                Err(e) => {
                    eprintln!("keitora-app: closing {key}/{wt}'s old pane: {e:?}");
                    let _ = self.host.close(&pane);
                    lost.push((key, wt));
                }
            }
        }
        forget(&lost);
        back
    }

    /// The sessions recovery owes a resume: every one the flags record as live and not
    /// terminated (a quit agent is not live) that still resolves, by resolved name, sorted.
    /// Each is queued, and its resume goes through the launcher like any launch.
    pub(crate) fn recovery_plan(&self, s: &State) -> Vec<SessionKey> {
        self.owed_keys(s)
    }

    fn owed_keys(&self, s: &State) -> Vec<SessionKey> {
        let mut keys: Vec<SessionKey> = self
            .store
            .flags()
            .to_resume()
            .into_iter()
            .filter_map(|(key, wt)| match self.target_key(s, &key, &wt) {
                Ok(t) => Some(session_key(&t, &wt)),
                Err(e) => {
                    eprintln!("keitora-app: could not resume {key}/{wt}: {e:?}");
                    None
                }
            })
            .collect();
        keys.sort_by(|a, b| (&a.project, &a.worktree).cmp(&(&b.project, &b.worktree)));
        keys.dedup();
        keys
    }

    /// Recovery's resume of `key` (a worker job). `None` (nothing touched) when the
    /// server generation moved on since recovery queued it. A session terminated or no
    /// longer live (its agent quit, or stop-all) is `Cancelled`; one the user already
    /// started again (bound or mid-launch) is `AlreadyRunning`, its pane left alone; one a
    /// transfer holds fails. Otherwise it launches through the ordinary launch path, in
    /// the worktree's conversation or (with [`ResumeMode::Fresh`]) a new one.
    /// `resume_one_start` is stamped once the generation check passes and `resume_one_done`
    /// on every return after it.
    pub(crate) fn resume_one(
        &self,
        s: &State,
        key: &SessionKey,
        generation: Generation,
        mode: ResumeMode,
    ) -> Option<ResumeReport> {
        use keitora_probe_counters::stamps::stamp;
        if self.held() || generation != self.generation() {
            return None;
        }
        stamp("resume_one_start");
        let report = self.resume_current(s, key, mode);
        stamp("resume_one_done");
        report
    }

    /// The body of [`Self::resume_one`] after its generation check.
    fn resume_current(
        &self,
        s: &State,
        key: &SessionKey,
        mode: ResumeMode,
    ) -> Option<ResumeReport> {
        let report = |outcome, load_related| {
            Some(ResumeReport {
                outcome,
                load_related,
            })
        };
        let wt = key.worktree.as_str();
        let Ok(t) = self.target(s, &key.project, wt) else {
            return report(
                ResumeOutcomeKind::Failed("worktree no longer exists".into()),
                false,
            );
        };
        let flag = self.flag(&t.key, wt);
        if flag.terminated || !flag.live {
            return report(ResumeOutcomeKind::Cancelled, false);
        }
        if self.map.get(&t.key, wt).is_some() || self.map.pending(&t.key, wt) {
            return report(ResumeOutcomeKind::AlreadyRunning, false);
        }
        if s.holds.held(key) {
            return report(ResumeOutcomeKind::Failed(held_text(wt)), false);
        }
        let fresh = mode == ResumeMode::Fresh;
        let saved = self.store.flags().launch(&t.key, wt).cloned();
        if let (false, Some(saved)) = (fresh, saved) {
            return report(self.resume_moved(s, &t, wt, saved), false);
        }
        match self.launch_target(s, &t, wt, false, fresh, false, LaunchHow::Usual) {
            Ok(l) => report(l.outcome.into(), l.fell_back),
            Err(e) => {
                self.map.settled(&t.key, wt);
                let text = e.message().to_string();
                // An agent that did not start: the nearest thing to a timeout.
                let timed_out = launch_error::is_did_not_start(&text);
                report(ResumeOutcomeKind::Failed(text), timed_out)
            }
        }
    }

    /// Hear the server started at `epoch` exit by itself, on a thread blocked on the
    /// host's signal (no polling). It holds neither the sessions nor the state alive.
    fn watch_exit(self: &Arc<Self>, s: &Arc<State>, epoch: u64) {
        let Some(rx) = self.host.exited() else {
            return;
        };
        let (se, st): (Weak<Sessions>, Weak<State>) = (Arc::downgrade(self), Arc::downgrade(s));
        let spawned = std::thread::Builder::new()
            .name("keitora-real-sessions-exit".into())
            .spawn(move || {
                let Ok(why) = rx.recv() else { return };
                if let (Some(se), Some(st)) = (se.upgrade(), st.upgrade()) {
                    se.server_gone(&st, epoch, &why);
                }
            });
        if let Err(e) = spawned {
            eprintln!("keitora-app: no watch on the home's herdr server: {e}");
        }
    }

    /// The server started at `epoch` exited by itself: it reads as down, its panes are
    /// forgotten and the rail is told, then recovery hears of the death (under a new
    /// server generation). An exit heard after a later start or a stop is stale and
    /// changes nothing. The flags stay, so recovery resumes the sessions.
    pub(crate) fn server_gone(&self, s: &State, epoch: u64, why: &str) {
        let (instance, started_at) = {
            let mut server = lock(&self.server);
            if server.epoch != epoch || server.status.is_none() {
                return;
            }
            let gone = (server.instance.take(), server.started_at);
            server.epoch += 1;
            server.status = None;
            server.started_at = None;
            server.reason = Some(format!("the server exited: {why}"));
            gone
        };
        self.map.clear();
        s.send(Event::DaemonStatus(self.daemon_info()));
        s.send(Event::SessionsChanged);
        let generation = self.bump_generation();
        if self.hold_gone() {
            return;
        }
        if let Some(r) = self.recovery() {
            let uptime = started_at.map_or(0, |t| now_secs().saturating_sub(t));
            r.handle.death(
                DeathEvent {
                    exit_code: None,
                    signal: None,
                    source: DeathSource::Child,
                    uptime: std::time::Duration::from_secs(uptime),
                    headroom_at_death: None,
                    instance: instance.unwrap_or(ServerInstance {
                        pid: 0,
                        start_time: 0,
                    }),
                    detected_at: std::time::SystemTime::now(),
                },
                generation,
            );
        }
    }

    /// Forget the server after a stop on purpose (its exit is then not news).
    fn stopped(&self, reason: &str) {
        let mut server = lock(&self.server);
        server.epoch += 1;
        server.status = None;
        server.started_at = None;
        server.reason = Some(reason.into());
        server.instance = None;
    }

    /// The overlay a read lays over the hook rows.
    pub(crate) fn overlay(&self, view: &RegistryView, user: &UserConfig) -> SessionOverlay {
        SessionOverlay::build(view, user, &self.map, &self.store.flags(), self.connected())
    }

    pub(crate) fn daemon_info(&self) -> DaemonInfo {
        self.server_view().0
    }

    /// The server's stats: its status, with the dock's last reading of its process (CPU,
    /// memory, its own uptime) once a poll tick took one.
    pub(crate) fn daemon_stats(&self) -> DaemonStats {
        let (_, base) = self.server_view();
        lock(&self.dock).stats(base)
    }

    /// The rail dock's turn, each session poll pass: read the running server's process (at
    /// most once per [`dock::MIN_SAMPLE`], outside the dock's lock, so a reader never waits
    /// on it), then tell the rail the status when it changed (the quit question reads its
    /// session count) and the stats while the server runs ([`dock`]).
    ///
    /// Told under the server's lock, and only for the server this pass looked at: a start,
    /// a stop or an exit since then tells its own status, which a stale one must never
    /// follow.
    pub(crate) fn tell_dock(&self, s: &State) {
        let now = std::time::Instant::now();
        let (epoch, base) = {
            let server = lock(&self.server);
            (server.epoch, self.view_of(&server).1)
        };
        let pid = base.pid.filter(|_| base.running);
        if lock(&self.dock).sample_due(pid, now) {
            let reading = pid.and_then(|p| lock(&self.gauge).read(p));
            lock(&self.dock).record(pid, reading, now);
        }
        let server = lock(&self.server);
        if server.epoch != epoch {
            return;
        }
        let (info, base) = self.view_of(&server);
        let told = {
            let mut dock = lock(&self.dock);
            let stats = dock.stats(base);
            dock.due(info, stats, now)
        };
        if let Some(info) = told.status {
            s.send(Event::DaemonStatus(info));
        }
        if let Some(stats) = told.stats {
            s.send(Event::DaemonStats(stats));
        }
    }

    /// The server's status and its stats as the status knows them (no process reading),
    /// from one look at the server.
    fn server_view(&self) -> (DaemonInfo, DaemonStats) {
        self.view_of(&lock(&self.server))
    }

    /// [`Sessions::server_view`] of `server`, held.
    fn view_of(&self, server: &Server) -> (DaemonInfo, DaemonStats) {
        match &server.status {
            Some(st) if st.running => (
                DaemonInfo {
                    state: DaemonState::Connected,
                    pid: st.pid,
                    started_at: server.started_at,
                    // As the session list counts them: a lane mid-launch is not yet one.
                    session_count: self.map.all().len() as u32,
                    restartable: true,
                    ..DaemonInfo::never_started()
                },
                DaemonStats {
                    running: true,
                    pid: st.pid,
                    uptime_secs: server.started_at.map(|t| now_secs().saturating_sub(t)),
                    version: st.version.clone(),
                    ..DaemonStats::stopped()
                },
            ),
            _ if server.reason.is_some() => (
                DaemonInfo {
                    state: DaemonState::Disconnected,
                    reason: server.reason.clone(),
                    restartable: true,
                    ..DaemonInfo::never_started()
                },
                DaemonStats::stopped(),
            ),
            _ => (DaemonInfo::never_started(), DaemonStats::stopped()),
        }
    }
    pub(crate) fn hints(&self) -> Vec<SessionHint> {
        if !self.connected() {
            return Vec::new();
        }
        self.map
            .all()
            .into_iter()
            .map(|((_, wt), b)| SessionHint {
                project: b.resolved,
                worktree: wt,
                gen: b.gen,
            })
            .collect()
    }

    /// Resolve `resolved`/`wt` through the registry ([`State::project_config_by_name`]):
    /// exactly one registered project resolves to the name, the worktree is configured and
    /// on disk.
    fn target(&self, s: &State, resolved: &str, wt: &str) -> Result<Target, BackendError> {
        let user = s.load()?;
        let (key, config) = s.project_config_by_name_in(&user, resolved)?;
        self.target_of(key, config, wt)
    }

    /// [`Sessions::target`] by registry key (a resume's flags name keys): the key's project,
    /// whose resolved name must be its alone.
    fn target_key(&self, s: &State, key: &str, wt: &str) -> Result<Target, BackendError> {
        let user = s.load()?;
        let pref = user
            .projects
            .get(key)
            .ok_or_else(|| BackendError::NotFound(format!("project {key}")))?;
        let config = s
            .view
            .resolve(pref)
            .map_err(|e| BackendError::Invalid(format!("project {key}: {e}")))?;
        // The same registry read: the key's project is among the name's candidates, so
        // this only refuses a name another project shares.
        let (key, config) = s.project_config_by_name_in(&user, &config.project.name)?;
        self.target_of(key, config, wt)
    }

    fn target_of(
        &self,
        key: String,
        config: ProjectConfig,
        wt: &str,
    ) -> Result<Target, BackendError> {
        let resolved = config.project.name.clone();
        if !config.worktrees().iter().any(|w| w == wt) {
            return Err(BackendError::NotFound(format!("worktree {resolved}/{wt}")));
        }
        // The home runs its lanes, in the folders resolved before the backend started, and
        // nothing else.
        let dir = self
            .paths
            .lanes
            .iter()
            .find(|l| l.key == key && l.worktree == wt)
            .map(|l| l.dir.clone())
            .ok_or_else(|| {
                BackendError::Invalid(format!(
                    "{resolved}/{wt} is not one of the home's lanes (its folder is missing, or \
                     it was added since the app started and needs a restart)"
                ))
            })?;
        let db = config.tasks.db_path.clone();
        Ok(Target {
            key,
            resolved,
            dir,
            db,
        })
    }

    fn write_flags(&self, f: impl FnOnce(&mut SessionFlags)) -> Result<(), BackendError> {
        self.store
            .update(f)
            .map(|_| ())
            .map_err(BackendError::Failed)
    }

    fn flag(&self, key: &str, wt: &str) -> Flag {
        self.store.get(key, wt)
    }

    /// Every pane's env: see [`pane_env`].
    fn pane_env(&self) -> Vec<(String, OsString)> {
        pane_env(&self.paths)
    }

    /// Close `key`/`wt`'s pane, if it has one, then forget it. A lane mid-launch has none
    /// as far as this goes: its launch owns that pane until it settles.
    fn close(&self, key: &str, wt: &str) -> Result<(), BackendError> {
        self.close_binding(key, wt, self.map.get(key, wt))
    }

    /// [`Sessions::close`] from inside a launch, which closes its lane's old pane while
    /// the lane is pending.
    fn close_old(&self, key: &str, wt: &str) -> Result<(), BackendError> {
        self.close_binding(key, wt, self.map.get_raw(key, wt))
    }

    fn close_binding(&self, key: &str, wt: &str, b: Option<Binding>) -> Result<(), BackendError> {
        if let Some(b) = b {
            self.host.close(&b.pane())?;
            self.map.unbind(key, wt);
        }
        Ok(())
    }

    /// Launch (or, with `restart`, restart) a session, in the worktree's conversation or,
    /// with `fresh`, a new one; gives its generation. One that fails or is refused tells the
    /// map's subscribers, so a pane waiting on it stops waiting at once.
    ///
    /// A rail launch (`restart` false) is refused while the worktree's transfer runs; the
    /// overlay's restart is not.
    pub(crate) fn launch(
        &self,
        s: &State,
        resolved: &str,
        wt: &str,
        restart: bool,
        fresh: bool,
    ) -> Result<u64, BackendError> {
        self.launch_as(s, resolved, wt, restart, fresh, false)
    }

    /// [`Sessions::launch`] that must start the lane's agent (a drive's reset or wake): it
    /// asks the launcher, whose refusal opens nothing, rather than opening a plain shell.
    pub(crate) fn launch_agent(
        &self,
        s: &State,
        resolved: &str,
        wt: &str,
        restart: bool,
        fresh: bool,
    ) -> Result<u64, BackendError> {
        self.launch_as(s, resolved, wt, restart, fresh, true)
    }

    fn launch_as(
        &self,
        s: &State,
        resolved: &str,
        wt: &str,
        restart: bool,
        fresh: bool,
        require_agent: bool,
    ) -> Result<u64, BackendError> {
        self.refuse_held()?;
        let t = self.target(s, resolved, wt)?;
        if !restart && s.holds.held(&session_key(&t, wt)) {
            self.map.settled(&t.key, wt);
            return Err(BackendError::Unavailable(held_text(wt)));
        }
        let launched =
            self.launch_target(s, &t, wt, restart, fresh, require_agent, LaunchHow::Usual);
        if launched.is_err() {
            self.map.settled(&t.key, wt);
        }
        launched.map(|l| l.gen)
    }

    /// [`Sessions::launch`] on a resolved target (the only place that checks the server
    /// is up, once per launch). `how` is [`LaunchHow::Usual`] for every launch but a
    /// brought-over session's.
    #[allow(clippy::too_many_arguments)]
    fn launch_target(
        &self,
        s: &State,
        t: &Target,
        wt: &str,
        restart: bool,
        fresh: bool,
        require_agent: bool,
        how: LaunchHow,
    ) -> Result<LaunchResult, BackendError> {
        self.require_up()?;
        let resolved = t.resolved.as_str();
        let flag = self.flag(&t.key, wt);
        if restart && flag.terminated {
            return Err(BackendError::Invalid(
                keitora_surfaces::rules::restart_terminated_refusal(resolved, wt),
            ));
        }
        let exact = matches!(how, LaunchHow::Exact { .. });
        let wants_agent = match how {
            LaunchHow::Shell => false,
            LaunchHow::Exact { .. } => true,
            LaunchHow::Usual => self.live_agent_launch(restart || require_agent),
        };
        // A shell no agent starts in: the worktree opens plain, its conversation untouched.
        let plain = wants_agent.then(|| self.host.no_agent_shell()).flatten();
        let agent = match &plain {
            Some(why) if require_agent || exact => {
                return Err(BackendError::Unavailable(why.clone()));
            }
            None if wants_agent => Some(match how {
                LaunchHow::Exact { cli, id } => self.exact_agent(s, t, cli, id, wt)?,
                _ => self.agent_for(s, t, wt, fresh)?,
            }),
            _ => None,
        };
        self.map.set_pending(&t.key, wt, true);
        let launched = self.launch_steps(s, t, wt, flag, agent, exact);
        self.map.set_pending(&t.key, wt, false);
        if let (Ok(_), Some(why)) = (&launched, plain) {
            s.send(Event::PlainShellNotice {
                project: t.resolved.clone(),
                worktree: wt.to_string(),
                why,
            });
        }
        launched
    }

    /// The agent `wt` launches and the conversation it comes back in: the launcher's
    /// executable, asked for first, so its refusal writes and opens nothing, then the lane's
    /// hooks filled ([`Sessions::fill_hooks`]), whose refusal opens nothing and writes no
    /// store either. The project's registry entry is read once for all of it.
    /// A Claude session's newest transcript is then observed into the store (never a Codex
    /// one's: that would reset its row); with `fresh`, the stored id is then cleared. Those
    /// writes stand even if the launch then fails.
    fn agent_for(
        &self,
        s: &State,
        t: &Target,
        wt: &str,
        fresh: bool,
    ) -> Result<Agent, BackendError> {
        let read = s.config_by_key(&t.key);
        let (cli, registry_id) = crate::real::agent_target_of(read.as_ref(), wt);
        let (exe, autonomy) = self.agent_exe(s, t, wt, cli, read.as_ref())?;
        let key = session_key(t, wt);
        let projects = self.paths.claude_projects.as_deref();
        if let (CliKind::Claude, Some(projects)) = (cli, projects) {
            self.resume.observe_claude(&key, &t.dir, projects);
        }
        if fresh {
            self.resume.clear(&key);
        }
        let dirs = resume::TranscriptDirs {
            claude_projects: projects,
            agy_brain: self.paths.agy_brain.as_deref(),
        };
        let decision = self
            .resume
            .resolve(&key, &t.dir, cli, registry_id.as_deref(), dirs, fresh);
        Ok(Agent {
            exe,
            cli,
            decision: degrade(decision),
            autonomy,
        })
    }

    /// The executable `cli` runs as in `wt` and the project's autonomy for its launch line:
    /// the launcher's (it vets it), from the path the project saved for `cli` (both from
    /// `read`, the project's registry entry); see [`Sessions::agent_for`].
    fn agent_exe(
        &self,
        s: &State,
        t: &Target,
        wt: &str,
        cli: CliKind,
        read: Option<&ProjectRead>,
    ) -> Result<(PathBuf, bool), BackendError> {
        let lane = LiveLane {
            key: t.key.clone(),
            worktree: wt.to_string(),
            dir: t.dir.clone(),
        };
        let settings = crate::real::launch_settings_of(read, cli);
        let exe = self
            .launcher
            .exe_for(cli, &lane, settings.configured.as_deref())?;
        self.fill_hooks(s, t, cli, read)?;
        Ok((exe, settings.autonomy))
    }

    /// Fill `t`'s worktree's hooks for `cli` before its agent launches (once per launch: a
    /// fallback reruns the same agent): only that worktree, in any project,
    /// under the writer's fill (gaps only). A fill that would
    /// leave the agent without its hooks refuses the launch, CLI-named, before any pane is
    /// made. On the session worker, never the UI thread. `read` is the launch's own read of
    /// the project's registry entry.
    fn fill_hooks(
        &self,
        s: &State,
        t: &Target,
        cli: CliKind,
        read: Option<&ProjectRead>,
    ) -> Result<(), BackendError> {
        let live = (self.hooks.live)();
        let launch = crate::hooks::LaunchFill {
            key: &t.key,
            dir: &t.dir,
            cli,
            read,
        };
        crate::hooks::fill_for_launch(&s.view, &live, launch)
            .map_err(|why| launch_error::hooks_not_written(cli, &t.resolved, &why))
    }

    /// Run `agent` in `pane`, waiting until the pane is seen running it (at most
    /// [`SEEN_CAP`]), else [`Ran::NotSeen`] (under
    /// [`LaunchSeen::KeepUnsendable`], a pane whose list never named any process is kept,
    /// unsendable). A resume or a continue whose pane leaves the server's list before it is
    /// seen is [`Ran::Exited`], and one seen running comes back as [`Ran::Up`] (the caller
    /// binds it, then watches it); a fresh one whose pane is gone is
    /// [`Ran::NotSeen`] at once.
    fn run_agent(&self, pane: &HostPane, agent: Agent) -> Result<Ran, BackendError> {
        let Agent {
            exe,
            cli,
            decision,
            autonomy,
        } = agent;
        let path = exe.as_path();
        let args = AgentArgs::launch(cli, &decision, autonomy);
        self.host.run_agent(pane, path, args)?;
        keitora_probe_counters::stamps::stamp("run_agent");
        let policy = *lock(&self.launch_seen);
        let watched = decision != ResumeDecision::Fresh;
        match pane_io::wait_seen(&*self.io, Some(&*self.host), pane, path, SEEN_CAP) {
            Seen::Runs => keitora_probe_counters::stamps::stamp("wait_seen"),
            Seen::Gone if watched => return Ok(Ran::Exited),
            Seen::NoPids if policy == LaunchSeen::KeepUnsendable => {
                return Ok(Ran::Up(Launched {
                    cli,
                    unsendable: true,
                    via_shim: pane_io::is_shim(path),
                }));
            }
            Seen::Gone => {
                return Ok(Ran::NotSeen {
                    reason: format!("{} exited at once", path.display()),
                    code: launch_error::START_EXITED_AT_ONCE,
                });
            }
            Seen::NoPids | Seen::Others => {
                return Ok(Ran::NotSeen {
                    reason: format!("{NEVER_RAN} {}", path.display()),
                    code: launch_error::START_NEVER_RAN,
                });
            }
        }
        Ok(Ran::Up(Launched {
            cli,
            unsendable: false,
            via_shim: pane_io::is_shim(&exe),
        }))
    }

    /// Bind `pane` as `wt`'s session under `t` with the lane's next generation, which it
    /// returns. The view attaches on the bind itself.
    fn bind_pane(&self, t: &Target, wt: &str, pane: HostPane, mark: map::LaunchMark) -> u64 {
        let gen = self
            .map
            .bind_as(&t.key, wt, pane, t.dir.clone(), &t.resolved, mark);
        keitora_probe_counters::stamps::stamp("bind_as");
        gen
    }

    /// Bind `pane`, whose agent `l` was just seen running, at once (the view attaches and
    /// paints while the watch runs), then watch a resume or a continue for
    /// [`EARLY_EXIT_WINDOW`] (never a fresh start, nor a pane kept unsendable). The bound
    /// generation if the pane stayed; `None` once it left within the window, its binding
    /// dropped with it.
    fn bind_and_watch(
        &self,
        t: &Target,
        wt: &str,
        pane: &HostPane,
        l: &Launched,
        decision: &ResumeDecision,
    ) -> Option<u64> {
        let mark = map::LaunchMark {
            unsendable: l.unsendable,
            via_shim: l.via_shim,
        };
        let gen = self.bind_pane(t, wt, pane.clone(), mark);
        let watch = !l.unsendable && *decision != ResumeDecision::Fresh;
        if watch && pane_io::watch_window(&*self.host, pane, EARLY_EXIT_WINDOW) {
            self.map.unbind(&t.key, wt);
            return None;
        }
        Some(gen)
    }

    /// A launch of `cli` in `pane` for `key` gave up after the steps in `tried`, the last
    /// for `reason` (`code`). The pane's screen is read before it is closed: Codex parked
    /// on its own update screen is `AgentUpdatePrompt: codex` (the pane's screen offers the
    /// update), anything else `<cli> did not start: <reason> (tried: ...)`. A screen that
    /// can't be read (the pane already gone with its agent) is no update screen. The lane's
    /// launch record keeps why.
    fn gave_up(
        &self,
        pane: &HostPane,
        key: &SessionKey,
        cli: CliKind,
        (reason, code): (&str, &str),
        tried: &[String],
    ) -> BackendError {
        let update_screen = cli == CliKind::Codex
            && self.io.read(pane, GAVE_UP_LINES).is_ok_and(|screen| {
                keitora_core::agent_updates::model::is_codex_update_screen(&screen)
            });
        let code = match update_screen {
            true => launch_error::START_UPDATE_PROMPT,
            false => code,
        };
        self.note_start_refused(key, code);
        let _ = self.host.close(pane);
        if update_screen {
            launch_error::update_prompt(cli)
        } else {
            launch_error::did_not_start(cli, reason, tried)
        }
    }

    /// A lane's old pane couldn't be closed once its new one passed the gate. Gone
    /// anyway (the close ran, its answer was lost): its binding is dropped and the launch goes
    /// on in the new pane. Still there: the new pane is closed and the close's error
    /// returned, naming the new pane should that close fail too (nothing else would).
    fn close_failed(
        &self,
        t: &Target,
        wt: &str,
        pane: &HostPane,
        e: BackendError,
    ) -> Result<(), BackendError> {
        let gone = self
            .map
            .get_raw(&t.key, wt)
            .is_some_and(|b| unlisted(&*self.host, &b.pane()));
        if gone {
            self.map.unbind(&t.key, wt);
            return Ok(());
        }
        match self.host.close(pane) {
            Ok(()) => Err(e),
            Err(again) => Err(BackendError::Failed(format!(
                "{}; the new pane {} couldn't be closed either ({again}): close it in the \
                 worktree's terminal",
                e.message(),
                pane.pane_id
            ))),
        }
    }

    fn launch_steps(
        &self,
        s: &State,
        t: &Target,
        wt: &str,
        flag: Flag,
        agent: Option<Agent>,
        exact: bool,
    ) -> Result<LaunchResult, BackendError> {
        self.write_flags(|f| {
            f.set(
                &t.key,
                wt,
                Flag {
                    terminated: false,
                    ..flag
                },
            )
        })?;
        // A terminated lane's pane waits for its flag to clear before it opens again: say
        // so now, so the pane attaches as soon as the new one binds rather than once the
        // launch settles.
        if flag.terminated {
            // The worktree list carries each lane's terminated flag.
            s.send(Event::WorktreesChanged);
        }
        let first = agent.as_ref().map(|a| a.decision.clone());
        let key = session_key(t, wt);
        let mut agent = agent;
        // The lane's hook row is reset in the DB opened now, so a DB no write may open
        // refuses the launch before any pane.
        let hooks = s.request_store_for_write(&t.db)?;
        // The steps run so far, as a launch that gives up lists them.
        let mut tried: Vec<String> = Vec::new();
        // Each attempt on a new pane, bound as soon as its agent is seen (the lane stays
        // pending meanwhile); an agent that exits at once, before it is seen or within the
        // watch after its bind, is unbound and run again one step weaker. `launched` is
        // `None` for a plain shell (no agent); `gen` is the generation of the pane that
        // stayed.
        let (launched, decision, gen) = loop {
            // The pane is made for its agent, whose folder the server puts first on the
            // pane's `PATH`.
            let for_agent = agent.as_ref().map(|a| a.exe.as_path());
            let pane = self.host.create(&t.dir, &self.pane_env(), for_agent)?;
            keitora_probe_counters::stamps::stamp("host_create");
            // The old pane goes only once the new one passed the server's live gate (the
            // create): a refused relaunch leaves the lane as it was, never empty.
            self.close_old(&t.key, wt)
                .or_else(|e| self.close_failed(t, wt, &pane, e))?;
            // The hook row is reset once no old agent runs (its last writes can't land on
            // the cleared row) and before the new one starts.
            if let Err(e) = Self::reset_hook(&hooks, t, wt) {
                let _ = self.host.close(&pane);
                return Err(e);
            }
            let Some(a) = agent.take() else {
                // A plain shell is never watched.
                let gen = self.bind_pane(t, wt, pane, map::LaunchMark::default());
                break (None, None, gen);
            };
            let (exe, cli, decision, autonomy) =
                (a.exe.clone(), a.cli, a.decision.clone(), a.autonomy);
            tried.push(launch_error::step_label(&decision));
            // Every agent run leaves its record.
            let args = AgentArgs::launch(cli, &decision, autonomy);
            self.note_launch(&key, live_launch_record(cli, &args, &self.pane_env()));
            match self.run_agent(&pane, a) {
                Ok(Ran::Up(l)) => {
                    if let Some(gen) = self.bind_and_watch(t, wt, &pane, &l, &decision) {
                        break (Some(l), Some(decision), gen);
                    }
                }
                Ok(Ran::NotSeen { reason, code }) => {
                    return Err(self.gave_up(&pane, &key, cli, (&reason, code), &tried));
                }
                // Handled below, with an exit within the watch.
                Ok(Ran::Exited) => {}
                Err(e) => {
                    self.note_start_refused(&key, launch_error::START_RUN_REFUSED);
                    let _ = self.host.close(&pane);
                    return Err(e);
                }
            }
            // The agent exited at once. An exact launch never becomes another conversation.
            let next = match exact {
                true => None,
                false => keitora_core::resume::next_fallback(&decision),
            };
            let Some(next) = next else {
                let reason = format!("{} exited at once", exe.display());
                let why = (reason.as_str(), launch_error::START_EXITED_AT_ONCE);
                return Err(self.gave_up(&pane, &key, cli, why, &tried));
            };
            // Normally already gone with its agent.
            let _ = self.host.close(&pane);
            agent = Some(Agent {
                exe,
                cli,
                decision: next,
                autonomy,
            });
        };
        // A plain shell comes up new.
        let outcome = decision
            .as_ref()
            .map_or(ResumeOutcome::Fresh, ResumeOutcome::of);
        let fell_back = first != decision;
        // The lane is still pending here: its own binding is read raw.
        let saved = self.map.get_raw(&t.key, wt).map(|b| SavedPane {
            pane_id: b.pane_id,
            terminal_id: b.terminal_id,
            generation: b.gen,
            unsendable: b.unsendable,
            via_shim: b.via_shim,
        });
        self.write_flags(|f| {
            f.set(
                &t.key,
                wt,
                Flag {
                    live: true,
                    terminated: false,
                },
            );
            f.set_pane(&t.key, wt, saved);
            // It runs: what it was brought over with is done.
            f.set_launch(&t.key, wt, None);
        })?;
        // Settled before the rail hears of it: a lane mid-launch reads as not running.
        self.map.set_pending(&t.key, wt, false);
        s.send(Event::SessionsChanged);
        s.send(Event::WorktreesChanged);
        // A plain fresh start says nothing.
        if fell_back || outcome != ResumeOutcome::Fresh {
            s.send(Event::ResumeNotice {
                project: t.resolved.clone(),
                worktree: wt.to_string(),
                outcome: model_outcome(outcome),
                fell_back,
            });
        }
        if launched.is_some_and(|l| l.cli == CliKind::Codex) {
            if let Some(binding) = self.map.get_raw(&t.key, wt) {
                crate::flows::agent_update::watch_prompt(
                    s.weak(),
                    self.io(),
                    t.key.clone(),
                    binding,
                    t.resolved.clone(),
                    wt.to_string(),
                );
            }
        }
        Ok(LaunchResult {
            gen,
            outcome,
            fell_back,
        })
    }

    /// Mark `wt`'s hook row `offline` in `local` (`t`'s task DB) before its new agent
    /// starts, keeping its task: the last agent's busy or waiting must not read as the new
    /// one's, and the new agent's first write is then a real change.
    fn reset_hook(local: &LocalStore, t: &Target, wt: &str) -> Result<(), BackendError> {
        let failed = |e: String| BackendError::Failed(format!("{}: {e}", t.db.display()));
        let task = local
            .active_task_id(wt)
            .map_err(|e| failed(e.to_string()))?;
        local
            .session_upsert(wt, "offline", task, None)
            .map_err(|e| failed(e.to_string()))
    }

    /// Notice the agents the user quit: a bound pane (not mid-launch) gone from the
    /// server's list is forgotten and its live flag cleared (its terminated flag kept), so
    /// neither recovery nor the next start brings it back; a restart still resumes its
    /// conversation. A binding that changed since it was looked at (a new generation) or a
    /// server that changed (a new epoch) is not a quit, and a list that can't be read
    /// changes nothing. Runs on the session worker, so no launch is half done under it.
    pub(crate) fn check_quit(self: &Arc<Self>, s: &Arc<State>) {
        if !self.connected() || self.held() {
            return;
        }
        let epoch = lock(&self.server).epoch;
        let bound: Vec<(String, String, u64, String)> = self
            .map
            .all()
            .into_iter()
            .filter(|((key, wt), _)| !self.map.pending(key, wt))
            .map(|((key, wt), b)| (key, wt, b.gen, b.pane_id))
            .collect();
        if bound.is_empty() {
            return;
        }
        // Unknown: never a quit.
        let Ok(panes) = self.host.list() else {
            return;
        };
        let mut quit = false;
        for (key, wt, gen, pane_id) in bound {
            if panes.iter().any(|p| p.pane_id == pane_id) {
                continue;
            }
            if lock(&self.server).epoch != epoch {
                break;
            }
            if self.map.get(&key, &wt).map(|b| b.gen) != Some(gen) {
                continue;
            }
            self.map.unbind(&key, &wt);
            let flag = self.flag(&key, &wt);
            let cleared = self.write_flags(|f| {
                f.set(
                    &key,
                    &wt,
                    Flag {
                        live: false,
                        ..flag
                    },
                )
            });
            if let Err(e) = cleared {
                eprintln!("keitora-app: could not clear {key}/{wt}'s live flag: {e:?}");
            }
            quit = true;
        }
        if quit {
            s.send(Event::SessionsChanged);
        }
    }

    /// A new server epoch, as a start or a stop makes, for tests that play one mid-check.
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn bump_epoch_for_test(&self) {
        lock(&self.server).epoch += 1;
    }

    /// Run `f` in every later terminate right after it tells recovery (tests).
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn after_terminate_told(&self, f: impl Fn(&Sessions) + Send + 'static) {
        *lock(&self.after_terminate_told) = Some(Box::new(f));
    }

    /// The running server's epoch and instance, for tests.
    #[cfg(test)]
    pub(crate) fn server_for_test(&self) -> (u64, Option<ServerInstance>) {
        let server = lock(&self.server);
        (server.epoch, server.instance)
    }

    /// Whether the user terminated `wt` of the project registered as `key`.
    pub(crate) fn is_terminated(&self, key: &str, wt: &str) -> bool {
        self.flag(key, wt).terminated
    }

    /// Stop a running session for an agent update: its pane closes and its live flag
    /// clears, but it is never marked terminated (a restart brings it back).
    pub(crate) fn stop_session(
        &self,
        s: &State,
        resolved: &str,
        wt: &str,
    ) -> Result<(), BackendError> {
        let t = self.target(s, resolved, wt)?;
        self.release(s, &t.key, wt)
    }

    /// Close the session registered as `key`/`wt` and clear its live flag, leaving its
    /// terminated flag as it was (an agent update's stop, a transfer's release).
    pub(crate) fn release(&self, s: &State, key: &str, wt: &str) -> Result<(), BackendError> {
        let closed = self.close(key, wt);
        let flag = self.flag(key, wt);
        self.write_flags(|f| {
            f.set(
                key,
                wt,
                Flag {
                    live: false,
                    ..flag
                },
            )
        })?;
        s.send(Event::SessionsChanged);
        closed
    }

    /// End a session: the terminated flag first and recovery told (so it never resumes
    /// it), whether or not the server runs; then, on a running server, its pane if it has
    /// one, unless recovery's gate refuses the close (the refusal is returned with the flag
    /// down). Without a pane there is nothing to close, and nothing for the gate to refuse.
    ///
    /// The gate is asked about the view as it stood before recovery heard the cancel: the
    /// cancel takes the session out of recovery's settled set, so a view read after it
    /// would refuse closing a pane recovery had already resumed, depending only on how soon
    /// the driver got to the cancel.
    pub(crate) fn terminate(
        &self,
        s: &State,
        resolved: &str,
        wt: &str,
    ) -> Result<(), BackendError> {
        let t = self.target(s, resolved, wt)?;
        let key = session_key(&t, wt);
        if s.holds.held(&key) {
            return Err(BackendError::Unavailable(held_text(wt)));
        }
        self.write_flags(|f| {
            f.set(
                &t.key,
                wt,
                Flag {
                    live: false,
                    terminated: true,
                },
            )
        })?;
        let view = self.gate_view();
        if let Some(r) = self.recovery() {
            r.handle.cancel(&key);
        }
        #[cfg(test)]
        if let Some(f) = lock(&self.after_terminate_told).as_ref() {
            f(self);
        }
        let closed = if self.connected() && self.map.get(&t.key, wt).is_some() {
            recovery::admit_session(&view, &key).and_then(|()| self.close(&t.key, wt))
        } else {
            Ok(())
        };
        s.send(Event::SessionsChanged);
        s.send(Event::WorktreesChanged);
        closed
    }

    /// Tell recovery the project resolving to `resolved` is gone: none of its sessions
    /// is resumed.
    pub(crate) fn cancel_project(&self, resolved: &str) {
        if let Some(r) = self.recovery() {
            r.handle.cancel_project(resolved);
        }
    }

    /// Close every session of the project registered as `key` and clear their live flags
    /// ([`Sessions::release`]): it left the registry. Every one is tried; the first failure
    /// is the answer.
    pub(crate) fn release_project(&self, s: &State, key: &str) -> Result<(), BackendError> {
        let mut first_error = None;
        for ((k, wt), _) in self.map.all() {
            if k == key {
                if let Err(e) = self.release(s, &k, &wt) {
                    first_error.get_or_insert(e);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Close every pane this server runs for the sessions, and clear every live flag: no
    /// live lane is then left for the user to relaunch, and the banner's line goes.
    ///
    /// While held no pane is bound and the flags are the move's to add to: nothing changes
    /// (and quitting isn't refused).
    pub(crate) fn stop_all(&self, s: &State) -> Result<(), BackendError> {
        if self.held() {
            return Ok(());
        }
        let mut first_error = None;
        if self.connected() {
            for ((key, wt), _) in self.map.all() {
                if let Err(e) = self.close(&key, &wt) {
                    first_error.get_or_insert(e);
                }
            }
        }
        let cleared = self.write_flags(|f| {
            for e in &mut f.entries {
                e.flag.live = false;
                e.pane = None;
            }
        });
        s.send(Event::SessionsChanged);
        s.send(Event::DaemonStatus(self.daemon_info()));
        match first_error {
            Some(e) => Err(e),
            None => cleared,
        }
    }

    /// Stop the server through the host; the flags stay for the next start. Recovery is
    /// told to stand down first (a new server generation, so no resume still queued runs),
    /// and restarts nothing until the user does.
    pub(crate) fn shutdown(&self, s: &State) -> Result<(), BackendError> {
        self.require_up()?;
        self.hold_stopped();
        self.bump_generation();
        if let Some(r) = self.recovery() {
            r.handle.explicit_stop();
        }
        let stopped = self.host.stop();
        if stopped.is_ok() {
            self.map.clear();
            self.stopped("shut down");
        }
        s.send(Event::DaemonStatus(self.daemon_info()));
        s.send(Event::SessionsChanged);
        stopped.map_err(BackendError::from)
    }

    /// The user's restart of the server, handed to recovery (which stops a running server
    /// first, starts it, and resumes the live sessions) under a new generation, which it
    /// answers. The generation resumes run under stays where it is: the server only goes
    /// when recovery takes the request up (dropping every resume it had), and recovery
    /// drops a request that finds it already restarting or resuming, whose resumes must
    /// then still run. Called on the caller's thread, never the session worker's.
    /// Does nothing while held.
    pub(crate) fn user_restart(&self) -> Generation {
        if self.held() {
            return self.generation();
        }
        let generation = self.issue_generation();
        if let Some(r) = self.recovery() {
            r.handle.user_restart(generation);
        }
        generation
    }
}

/// A live agent run's launch record: its CLI, whether its
/// line carries the hook-trust bypass, the pane env's names, no per-launch Claude settings
/// (a live lane's hooks are in its worktree before the launch) and the current hooks.
fn live_launch_record(cli: CliKind, args: &AgentArgs, env: &[(String, OsString)]) -> LaunchRecord {
    use keitora_core::hooks::claude::{HOOK_VERSION, TRUST_BYPASS_FLAG};
    LaunchRecord {
        at_ms: keitora_tasks::now_ms(),
        cli,
        trust_bypass: args.words().iter().any(|w| w == TRUST_BYPASS_FLAG),
        env_names: env.iter().map(|(k, _)| k.clone()).collect(),
        claude_settings: ClaudeSettings::NotApplicable,
        hook_version: HOOK_VERSION,
        start_refused: None,
    }
}

/// The session key (resolved name, worktree) of a target's worktree.
fn session_key(t: &Target, wt: &str) -> SessionKey {
    SessionKey {
        project: t.resolved.clone(),
        worktree: wt.to_string(),
    }
}

/// Every pane's env: the home's variables (the pane keeps the server's `PATH`).
pub(crate) fn pane_env(paths: &SessionPaths) -> Vec<(String, OsString)> {
    paths
        .shell_env
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}
