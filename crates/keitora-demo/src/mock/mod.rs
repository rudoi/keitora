//! The Demo world's state and its Demo-only API: a deterministic world driven by a
//! `Scenario`. Its Surfaces are in `surface/`.
//!
//! - Reads answer from the current state at once.
//! - Actions are logged when called, then applied when their future runs, after an
//!   optional per-action delay on the injected `Timer`; `fail_next` makes the next call of
//!   an action fail without touching state.
//! - `tick()` moves the world one step: builds progress, busy turns finish, an idle
//!   session wakes every few ticks, a cold project switch counts down, and a daemon
//!   restart walks through its recovery phases. The rail polls activity, so a tick only
//!   pushes events for what the real backend pushes (sessions, daemon, health).
//! - OS actions (open folder or shell, reveal the root) are only recorded.
//! - Diffs come from `mock_diff`: a deterministic change set per worktree and diff base,
//!   with real highlight spans; `touch_diff`, the diff read holds and failures, and the
//!   watcher refcount serve the diff view's tests.
//! - The board's task store lives on the project fixture. Dispatch follows the real
//!   backend: an idle worktree gets the task reserved (still `open`), a `sent ✓`
//!   reservation and the prompt typed into its session; a busy, waiting or offline one
//!   gets it assigned (queued) with no reservation. The agent claims an injected task
//!   (it turns `active`) `CLAIM_TICKS` ticks later, or when a test calls
//!   [`Demo::agent_claims`]. Refusals carry the real backend's messages. The
//!   rail's active tasks are derived from the store, so every task change emits
//!   `TasksChanged` together with `SessionsChanged`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::future::{self, BoxFuture, FutureExt};
use futures::StreamExt;
use keitora_core::deps::floor::HERDR_FLOOR;
use keitora_core::locks;
use keitora_surfaces::agent_updates::{
    AgentRunEvent, AgentSessionsEvent, AgentUpdateEntry, AgentUpdateState, AgentUpdatesSnapshot,
    RunOutcome, RunPlan, StoppedSession, UpdateSession,
};
use keitora_surfaces::diff::DiffBase;
use keitora_surfaces::drive::{DriveSwapAsk, SwapReport};
use keitora_surfaces::keys::activity_key;
use keitora_surfaces::perf::{
    PerfHistory, PerfMachine, PerfProc, PerfRow, PerfRowKind, PerfSnapshot, HISTORY_LEN,
};
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::settings::{
    ProjectSettingsSave, SettingsProject, SettingsSnapshot, SettingsUser, SettingsUserProject,
    UserSettingsSave,
};
use keitora_surfaces::tasks::{
    BoardSnapshot, ClaimOutcome, ClaimResult, DepNode, DispatchOutcome, DoneResult, LogEntry,
    Priority, Reservation, Task, TaskDetail, TaskStatus, TaskUpdatePatch, TaskWithDeps,
    ALREADY_DISPATCHED,
};
use keitora_surfaces::updates::{
    UpdatePhase, UpdateProgress, UpdateProgressEvent, UpdateSnapshot, UpdateStatus,
    UpdateStatusEvent,
};
use keitora_surfaces::{
    keys::transfer_key,
    transfer::{TransferMode, TransferOutcome, TransferPhase, TransferPreview, TransferProgress},
};
use keitora_surfaces::{
    AgentPresence, BuildState, CliKind, DaemonInfo, DaemonRecovery, DaemonState, DaemonStats,
    DepsProgressEvent, DepsRunState, DepsStage, DepsStatus, DepsTier, DoctorAction, DoctorRow,
    DoctorStatus, DriveView, FloorState, HealthFinding, PendingPromptView, ProjectSummary,
    PromptKind, RecoveryItemState, RecoveryPhase, RecoveryQueueItem, RecoverySessionRef,
    ResumeOutcome, SessionHint, SessionState, UpgradeRoute, WorktreeCandidate, WorktreeEntry,
    WorktreeInfo, WorktreeSession, WorktreeStatus,
};
use keitora_tasks::rules::{self, validate_worktree_name};

use crate::folders;
use crate::mock_diff::{ChangeSet, DiffRead, DiffWorld};
use crate::mock_settings::SettingsWorld;
use crate::scenario::{ProjectFixture, Scenario};
use keitora_surfaces::clock::Clock;
use keitora_surfaces::drive::DriveAction;
use keitora_surfaces::format::format_utc;
use keitora_surfaces::rules as seam;
use keitora_surfaces::updates::NO_UPDATE_AVAILABLE;
use keitora_surfaces::Timer;
#[cfg(test)]
use keitora_surfaces::ACTIVITY_POLL;
use keitora_surfaces::{BackendError, BackendFuture, Event, Keitora};
use keitora_surfaces::{Subscribers, UpdateEvent};

/// How far the mock clock moves per tick.
pub const TICK_MS: i64 = 2_500;
/// Ticks a turn lasts when the scenario doesn't say.
pub const DEFAULT_BUSY_TICKS: u32 = 4;
/// Every this many ticks, one idle session per project starts a turn.
pub const WAKE_EVERY: u64 = 6;
/// The daemon's CPU reading cycles through these, one per tick.
const CPU_PATTERN: [f64; 4] = [3.5, 7.5, 12.0, 5.5];
/// The first pid the mock hands out.
const FIRST_PID: i64 = 7_000;
/// Ticks between a fresh inject and the agent claiming the task.
pub const CLAIM_TICKS: u32 = 2;
/// Who the mock writes a task as when no worktree is acting (a new or edited task, a
/// dispatch, a release): the store records the app's own worktree there.
pub const WRITER: &str = "keitora";
/// The activity a task detail carries, newest first.
const LOG_LIMIT: usize = 50;
/// How deep a task detail's dependency tree goes.
const DEPS_DEPTH: u32 = 10;
/// Where the mock's install puts the managed herdr.
const MOCK_MANAGED_HERDR: &str = "C:/Users/x/.keitora/herdr/herdr.exe";
/// The git the mock's doctor finds.
const MOCK_GIT: &str = "C:/Program Files/Git/cmd/git.exe";
/// The mock's install command for a missing Antigravity CLI.
const MOCK_AGY_HINT: &str = "irm https://example.com/agy/install.ps1 | iex";

/// The version the mock updater says is installed.
pub const MOCK_CURRENT_VERSION: &str = "0.1.0";
/// The size of a mock update download, bytes.
pub const DOWNLOAD_TOTAL: u64 = 40_000_000;
/// The wait between two progress steps of a mock download.
pub const DOWNLOAD_STEP: Duration = Duration::from_millis(250);
/// Progress steps a mock download takes after it starts.
pub const DOWNLOAD_STEPS: u64 = 4;
/// The script driver's fixed step: every scripted time is a whole number of steps.
pub const SCRIPT_STEP: Duration = Duration::from_millis(250);
/// Steps from a lease's start to the sampler's first sample (1 s).
pub const PERF_FIRST_SAMPLE_STEPS: u64 = 4;
/// Steps between two samples (2 s).
pub const PERF_SAMPLE_STEPS: u64 = 8;
/// The sampler's generator seed, reset whenever sampling starts.
const PERF_SEED: u32 = 0x9E37_79B9;
/// The first pid the sampler hands its listed processes.
const PERF_FIRST_PID: u32 = 9_000;
/// Worktree process names, cycled.
const PERF_PROC_NAMES: [&str; 4] = ["node", "claude", "git", "cargo"];
/// The Other row's processes.
const PERF_OTHER_PROCS: [&str; 3] = ["system", "browser", "indexer"];
const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;
const GIB: u64 = 1024 * MIB;

/// Which action a knob or log entry is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActionKind {
    ReorderProjects,
    SetActiveProject,
    RemoveProject,
    OpenWorktreeFolder,
    OpenWorktreeShell,
    RevealProjectRoot,
    SessionTerminate,
    SessionLaunch,
    SessionRestart,
    Transfer,
    TransferPreview,
    TransferDiagnostics,
    CancelTransfer,
    TransferSettled,
    InjectHandoff,
    DriveSwapsConfirmedHere,
    DriveSwapReport,
    Drive,
    DaemonRestart,
    StopAllSessions,
    DaemonShutdown,
    DepsRestartToFinish,
    DepsRecheck,
    DepsInstall,
    DepsSnoozeUpgrade,
    DepsSetHerdrBin,
    DispatchApply,
    TaskClaim,
    TaskRelease,
    SetDiffBase,
    TaskDone,
    TaskUnclaim,
    TaskUpdate,
    TaskDelete,
    TaskNew,
    OnboardProject,
    MigrateLegacy,
    DiscoverWorktrees,
    SetWorktrees,
    CreateWorktree,
    UpdateCheck,
    UpdateDownload,
    UpdateApply,
    AgentUpdatesCheck,
    AgentUpdateSkip,
    AgentUpdateRestart,
    SetAgentUpdateCheckHours,
    AgentUpdateRun,
    AgentUpdateClose,
    AgentUpdateStop,
    RecoveryResumeNow,
    RecoveryFocus,
    RecoveryStartFresh,
    PerfWatch,
    PerfRelease,
    SaveProjectSettings,
    SaveUserSettings,
    SetSkipPermissions,
    CommitSettingsToProject,
    RevealDaemonLog,
}

/// One action call with its arguments.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    ReorderProjects {
        order: Vec<String>,
    },
    SetActiveProject {
        key: String,
    },
    RemoveProject {
        key: String,
    },
    OpenWorktreeFolder {
        project: String,
        worktree: String,
    },
    OpenWorktreeShell {
        project: String,
        worktree: String,
    },
    RevealProjectRoot {
        key: String,
    },
    SessionTerminate {
        project: String,
        worktree: String,
    },
    SessionLaunch {
        project: String,
        worktree: String,
        fresh: bool,
    },
    SessionRestart {
        project: String,
        worktree: String,
        fresh: bool,
    },
    Transfer {
        project: String,
        worktree: String,
        to: CliKind,
        mode: TransferMode,
        /// The Claude transcript the user confirmed, as the call passed it.
        jsonl: Option<String>,
    },
    /// A transfer confirm's read of the transcript it would import.
    TransferPreview {
        project: String,
        worktree: String,
    },
    /// A failed transfer's "Copy diagnostics".
    TransferDiagnostics {
        project: String,
        worktree: String,
    },
    Drive {
        project: String,
        driven: String,
        action: DriveAction,
    },
    DaemonRestart,
    StopAllSessions,
    DaemonShutdown,
    DepsRestartToFinish,
    DepsRecheck,
    DepsInstall {
        tier: Option<DepsTier>,
        confirm_overwrite: bool,
    },
    DepsSnoozeUpgrade,
    DepsSetHerdrBin {
        path: Option<String>,
    },
    DispatchApply {
        worktree: String,
        task_id: i64,
    },
    TaskClaim {
        id: i64,
        actor: String,
    },
    TaskRelease {
        id: i64,
    },
    SetDiffBase {
        key: String,
        worktree: String,
        base: Option<DiffBase>,
    },
    TaskDone {
        id: i64,
        actor: String,
    },
    TaskUnclaim {
        id: i64,
        actor: String,
    },
    TaskUpdate {
        id: i64,
        patch: TaskUpdatePatch,
    },
    TaskDelete {
        id: i64,
    },
    TaskNew {
        title: String,
        description: String,
        priority: Priority,
        tags: Vec<String>,
    },
    OnboardProject {
        path: String,
    },
    MigrateLegacy,
    DiscoverWorktrees {
        root: String,
    },
    SetWorktrees {
        key: String,
        entries: Vec<WorktreeEntry>,
    },
    CreateWorktree {
        key: String,
        name: String,
    },
    UpdateCheck,
    UpdateDownload,
    UpdateApply,
    AgentUpdatesCheck {
        force: bool,
    },
    AgentUpdateSkip {
        cli: CliKind,
        version: String,
    },
    AgentUpdateRestart {
        cli: CliKind,
    },
    SetAgentUpdateCheckHours {
        hours: u32,
    },
    AgentUpdateRun {
        cli: CliKind,
    },
    AgentUpdateClose,
    AgentUpdateStop {
        cli: CliKind,
    },
    RecoveryResumeNow,
    RecoveryFocus {
        project: String,
        worktree: String,
    },
    RecoveryStartFresh {
        project: String,
        worktree: String,
    },
    /// A perf lease taken.
    PerfWatch,
    /// A perf lease dropped.
    PerfRelease,
    CancelTransfer {
        project: String,
        worktree: String,
    },
    TransferSettled {
        project: String,
        worktree: String,
    },
    InjectHandoff {
        project: String,
        worktree: String,
    },
    DriveSwapsConfirmedHere,
    DriveSwapReport {
        project: String,
        request_id: i64,
        report: SwapReport,
    },
    SaveProjectSettings {
        save: ProjectSettingsSave,
    },
    SaveUserSettings {
        save: UserSettingsSave,
    },
    SetSkipPermissions {
        cli: CliKind,
        enabled: bool,
    },
    CommitSettingsToProject,
    RevealDaemonLog,
}

impl Action {
    pub fn kind(&self) -> ActionKind {
        match self {
            Action::ReorderProjects { .. } => ActionKind::ReorderProjects,
            Action::SetActiveProject { .. } => ActionKind::SetActiveProject,
            Action::RemoveProject { .. } => ActionKind::RemoveProject,
            Action::OpenWorktreeFolder { .. } => ActionKind::OpenWorktreeFolder,
            Action::OpenWorktreeShell { .. } => ActionKind::OpenWorktreeShell,
            Action::RevealProjectRoot { .. } => ActionKind::RevealProjectRoot,
            Action::SessionTerminate { .. } => ActionKind::SessionTerminate,
            Action::SessionLaunch { .. } => ActionKind::SessionLaunch,
            Action::SessionRestart { .. } => ActionKind::SessionRestart,
            Action::Transfer { .. } => ActionKind::Transfer,
            Action::TransferPreview { .. } => ActionKind::TransferPreview,
            Action::TransferDiagnostics { .. } => ActionKind::TransferDiagnostics,
            Action::Drive { .. } => ActionKind::Drive,
            Action::DaemonRestart => ActionKind::DaemonRestart,
            Action::StopAllSessions => ActionKind::StopAllSessions,
            Action::DaemonShutdown => ActionKind::DaemonShutdown,
            Action::DepsRestartToFinish => ActionKind::DepsRestartToFinish,
            Action::DepsRecheck => ActionKind::DepsRecheck,
            Action::DepsInstall { .. } => ActionKind::DepsInstall,
            Action::DepsSnoozeUpgrade => ActionKind::DepsSnoozeUpgrade,
            Action::DepsSetHerdrBin { .. } => ActionKind::DepsSetHerdrBin,
            Action::DispatchApply { .. } => ActionKind::DispatchApply,
            Action::TaskClaim { .. } => ActionKind::TaskClaim,
            Action::TaskRelease { .. } => ActionKind::TaskRelease,
            Action::SetDiffBase { .. } => ActionKind::SetDiffBase,
            Action::TaskDone { .. } => ActionKind::TaskDone,
            Action::TaskUnclaim { .. } => ActionKind::TaskUnclaim,
            Action::TaskUpdate { .. } => ActionKind::TaskUpdate,
            Action::TaskDelete { .. } => ActionKind::TaskDelete,
            Action::TaskNew { .. } => ActionKind::TaskNew,
            Action::OnboardProject { .. } => ActionKind::OnboardProject,
            Action::MigrateLegacy => ActionKind::MigrateLegacy,
            Action::DiscoverWorktrees { .. } => ActionKind::DiscoverWorktrees,
            Action::SetWorktrees { .. } => ActionKind::SetWorktrees,
            Action::CreateWorktree { .. } => ActionKind::CreateWorktree,
            Action::UpdateCheck => ActionKind::UpdateCheck,
            Action::UpdateDownload => ActionKind::UpdateDownload,
            Action::UpdateApply => ActionKind::UpdateApply,
            Action::AgentUpdatesCheck { .. } => ActionKind::AgentUpdatesCheck,
            Action::AgentUpdateSkip { .. } => ActionKind::AgentUpdateSkip,
            Action::AgentUpdateRestart { .. } => ActionKind::AgentUpdateRestart,
            Action::SetAgentUpdateCheckHours { .. } => ActionKind::SetAgentUpdateCheckHours,
            Action::AgentUpdateRun { .. } => ActionKind::AgentUpdateRun,
            Action::AgentUpdateClose => ActionKind::AgentUpdateClose,
            Action::AgentUpdateStop { .. } => ActionKind::AgentUpdateStop,
            Action::RecoveryResumeNow => ActionKind::RecoveryResumeNow,
            Action::RecoveryFocus { .. } => ActionKind::RecoveryFocus,
            Action::RecoveryStartFresh { .. } => ActionKind::RecoveryStartFresh,
            Action::PerfWatch => ActionKind::PerfWatch,
            Action::PerfRelease => ActionKind::PerfRelease,
            Action::CancelTransfer { .. } => ActionKind::CancelTransfer,
            Action::TransferSettled { .. } => ActionKind::TransferSettled,
            Action::InjectHandoff { .. } => ActionKind::InjectHandoff,
            Action::DriveSwapsConfirmedHere => ActionKind::DriveSwapsConfirmedHere,
            Action::DriveSwapReport { .. } => ActionKind::DriveSwapReport,
            Action::SaveProjectSettings { .. } => ActionKind::SaveProjectSettings,
            Action::SaveUserSettings { .. } => ActionKind::SaveUserSettings,
            Action::SetSkipPermissions { .. } => ActionKind::SetSkipPermissions,
            Action::CommitSettingsToProject => ActionKind::CommitSettingsToProject,
            Action::RevealDaemonLog => ActionKind::RevealDaemonLog,
        }
    }
}

/// An action as the log records it: in call order, with the knobs that applied.
#[derive(Clone, Debug, PartialEq)]
pub struct LoggedAction {
    pub action: Action,
    /// `fail_next` or `refuse_next` was armed for this call, so it failed without changing
    /// state.
    pub failed: bool,
    /// The delay its future waited before applying.
    pub delay: Option<Duration>,
}

/// A prompt the mock typed into a worktree's session when it injected a task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedPrompt {
    /// The project's resolved name.
    pub project: String,
    pub worktree: String,
    pub task_id: i64,
    pub text: String,
}

/// What a mock transfer or switch does, step by step: each progress event after waiting
/// its count of script steps, then its end after [`TRANSFER_END_WAIT`] more steps (or the
/// script's own wait). An end of `None` hangs: the reply never comes.
#[derive(Clone, Debug, PartialEq)]
pub struct TransferScript {
    pub steps: Vec<(u32, TransferPhase, Option<String>)>,
    pub end: Option<Result<TransferOutcome, String>>,
    /// Steps between the last progress event (or the start) and the end.
    pub end_wait: u32,
}

/// The transfer preview a Demo answers by default: the world's main Claude transcript.
pub fn default_preview() -> TransferPreview {
    let file = keitora_surfaces::MAIN_TRANSCRIPT_FILE;
    TransferPreview {
        path: format!("C:/Users/x/.claude/projects/proj/{file}"),
        filename: file.into(),
        mtime: "2026-01-01T00:00:00+00:00".into(),
        first_user_line: keitora_surfaces::MAIN_TRANSCRIPT_FIRST_LINE.into(),
    }
}

/// The default end of a Claude to Codex import's message on its `Importing` event.
pub const MOCK_IMPORT_MESSAGE: &str = "Imported 12 of 40 turns";
/// The thread a mock import resolves with.
pub const MOCK_THREAD: &str = "mock-thread-1";
/// A mock transfer's progress deadline, as the real import reports one.
const MOCK_TRANSFER_DEADLINE_MS: u64 = 600_000;

impl TransferScript {
    /// What a transfer or switch from `from` to `to` does by default: a Claude to Codex
    /// import walks every phase (16 steps), a Codex to Claude handoff resolves `Done` after
    /// 8, a switch resolves `Switched` after 2.
    pub fn default_for(mode: TransferMode, from: CliKind, to: CliKind) -> TransferScript {
        use TransferPhase::*;
        match (mode, to) {
            (TransferMode::Switch, _) => TransferScript {
                steps: Vec::new(),
                end: Some(Ok(TransferOutcome::Switched { from, to })),
                end_wait: 2,
            },
            (TransferMode::Transfer, CliKind::Codex) => TransferScript {
                steps: vec![
                    (1, Preflight, None),
                    (2, StartingCodex, None),
                    (2, Initializing, None),
                    (2, Importing, Some(MOCK_IMPORT_MESSAGE.into())),
                    (3, AwaitingCompletion, None),
                    (2, ReadingLedger, None),
                    (2, Persisting, None),
                ],
                end: Some(Ok(TransferOutcome::Imported {
                    thread_id: MOCK_THREAD.into(),
                })),
                end_wait: 2,
            },
            (TransferMode::Transfer, _) => TransferScript {
                steps: Vec::new(),
                end: Some(Ok(TransferOutcome::Done)),
                end_wait: 8,
            },
        }
    }
}

/// One transfer or switch in flight.
struct MockTransfer {
    /// The project's resolved name.
    project: String,
    worktree: String,
    to: CliKind,
    script: TransferScript,
    /// The next progress event to emit.
    at: usize,
    /// Steps left before the next event (or the end).
    wait: u32,
    /// Steps run since it started.
    steps: u32,
    /// A cancel was accepted: the next step resolves `Cancelled`.
    cancelling: bool,
    /// It emitted `Persisting`: too late to cancel.
    persisted: bool,
    reply: futures::channel::oneshot::Sender<BackendResult<TransferOutcome>>,
}

impl MockTransfer {
    /// Whether a step still has something to do (an event, the end, or a cancel).
    fn stepping(&self) -> bool {
        self.cancelling || self.at < self.script.steps.len() || self.script.end.is_some()
    }
}

struct State {
    now_ms: i64,
    ticks: u64,
    home_dir: Option<String>,
    providers: ByCli<bool>,
    projects: Vec<ProjectFixture>,
    /// The active project's registry key.
    active: Option<String>,
    /// The project whose worktrees, sessions and tasks the reads serve. Lags
    /// `active` during a cold switch.
    ready: Option<String>,
    cold_ticks: u32,
    cold_left: u32,
    daemon: DaemonInfo,
    stats: DaemonStats,
    recovery: DaemonRecovery,
    deps: DepsStatus,
    health: Vec<HealthFinding>,
    next_pid: i64,
    /// Session generation per `(resolved, worktree)`; bumped by every launch.
    gens: BTreeMap<(String, String), u64>,
    /// Builds the mock finished on an earlier tick, cleared on the next one.
    finished_builds: BTreeSet<String>,
    fail_next: BTreeMap<ActionKind, u32>,
    /// Errors the next calls of an action answer with, in order (after `fail_next`).
    refuse_next: BTreeMap<ActionKind, std::collections::VecDeque<BackendError>>,
    delays: BTreeMap<ActionKind, Duration>,
    log: Vec<LoggedAction>,
    events: Vec<Event>,
    /// The updater's events, published on its own stream.
    update_events: Vec<UpdateEvent>,
    /// How many times `daemon_status` was read.
    status_reads: u64,
    /// How many times `board_snapshot` was read.
    board_reads: u64,
    /// How many times `deps_doctor` was read.
    doctor_reads: u64,
    /// Prompts typed into sessions by dispatches, in order.
    typed: Vec<TypedPrompt>,
    /// Injected tasks the agent hasn't claimed yet: ticks left, by `(resolved, id)`.
    claims: BTreeMap<(String, i64), u32>,
    diff: DiffWorld,
    /// A legacy `task-config.json` an import would read (`set_legacy`).
    legacy: Option<String>,
    /// `task_get`'s knobs: held reads (delivered on release), armed failures, the count.
    task_gets: ReadKnobs,
    /// `get_settings`'s knobs, as `task_gets`.
    settings_reads: ReadKnobs,
    /// `worktree_activity`'s knobs, as `task_gets`.
    activity_reads: ReadKnobs,
    update_status: UpdateStatus,
    update_phase: UpdatePhase,
    update_progress: Option<UpdateProgress>,
    agent: AgentUpdatesSnapshot,
    /// `[updates] agent_check_hours` as last set; `None` until set.
    agent_check_hours: Option<u32>,
    /// `[updates] agent_skip_<cli>` as last set.
    agent_skipped: ByCli<Option<String>>,
    /// The last install run's id.
    deps_run_id: u64,
    /// Steps the script driver (or `step_scripts`) has run.
    script_steps: u64,
    perf: PerfSampler,
    /// Transfers and switches in flight, by `transfer_key`.
    transfers: BTreeMap<String, MockTransfer>,
    /// Transfers and switches whose end persisted, by `transfer_key`: the worktree stays
    /// marked (a new one is refused) until `transfer_settled`.
    marked: BTreeSet<String>,
    /// Codex to Claude handoffs done and not yet injected, by `transfer_key`.
    handoffs: BTreeSet<String>,
    /// How many handoff summaries `inject_handoff_summary` typed.
    handoffs_typed: u32,
    /// The script the next transfer or switch follows.
    next_script: Option<TransferScript>,
    /// What a transfer preview answers; `None`: the world's main transcript
    /// ([`Demo::set_transfer_preview`]).
    transfer_preview: Option<Result<TransferPreview, BackendError>>,
    /// What a transfer's diagnostics read answers ([`Demo::set_transfer_diagnostics`]).
    transfer_diagnostics: Option<String>,
    /// Drive swaps asked and not yet answered with an outcome, by (project, request id).
    swaps_waiting: HashSet<(String, i64)>,
    /// A script became active: the driver must stop waiting for a wake.
    wake: bool,
    /// What `get_settings` reads and the settings saves write.
    settings: SettingsWorld,
    /// The conversation each worktree's agent last ran, by `(resolved, worktree)`.
    conversations: HashMap<(String, String), u64>,
    next_conversation: u64,
    /// The crash recovery waits for memory: no tick restarts the server.
    recovery_starved: bool,
    /// The server is down from a crash and comes back with the first resume.
    crashed: bool,
    /// The phase (and its resume-now offer) a focus-started resume returns to while other
    /// sessions still wait.
    focus_return: Option<(RecoveryPhase, bool)>,
    /// Queued sessions `recovery_start_fresh` marked to resume as a new conversation.
    recovery_fresh: BTreeSet<(String, String)>,
}

/// The leased perf sampler; the default is inactive with nothing cached.
#[derive(Default)]
struct PerfSampler {
    active: bool,
    /// How many perf leases are held; sampling runs while any is.
    holders: u32,
    /// The step of the next sample.
    next_sample: u64,
    rng: u32,
    latest: Option<PerfSnapshot>,
    /// Each row's samples so far, by row key.
    histories: BTreeMap<String, PerfHistory>,
}

/// The sampler's deterministic generator (xorshift32).
struct XorShift32(u32);

impl XorShift32 {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// A disk rate: none a third of the time, else up to 2 MiB/s.
    fn rate(&mut self) -> u64 {
        let r = self.next();
        if r.is_multiple_of(3) {
            0
        } else {
            u64::from(r % 2048) * KIB
        }
    }
}

/// Every provider up to date at 1.0.0, checked at `now_ms`.
/// A provider's name as the core's refusals spell it.
fn cli_title(cli: CliKind) -> &'static str {
    match cli {
        CliKind::Claude => "Claude",
        CliKind::Codex => "Codex",
        CliKind::Antigravity => "Antigravity",
    }
}

/// A missing drive, in the task store's words.
fn undriven(e: BackendError, driven: &str) -> BackendError {
    match e {
        BackendError::NotFound(_) => BackendError::Failed(format!("@{driven} isn't driven")),
        e => e,
    }
}

/// A drive binding of `driven` by `driver` since `since`, with `pending` permission prompts
/// to run a command (ids from 1, oldest first).
pub(crate) fn mock_drive(driver: &str, driven: &str, pending: u32, since: &str) -> DriveView {
    DriveView {
        driven: driven.to_string(),
        driver: driver.to_string(),
        since: since.to_string(),
        forced_from: None,
        paused: false,
        escalate_after_s: 600,
        awaiting_turn: None,
        pending: (1..=i64::from(pending))
            .map(|id| PendingPromptView {
                id,
                kind: PromptKind::Permission,
                tool_name: "Bash".into(),
                summary: "run a command".into(),
                created_at: since.to_string(),
            })
            .collect(),
    }
}

fn default_agent_updates(now_ms: i64) -> AgentUpdatesSnapshot {
    let mut s = AgentUpdatesSnapshot::default();
    for e in s.agents.values_mut() {
        e.state = AgentUpdateState::UpToDate;
        e.installed = Some("1.0.0".into());
        e.latest = Some("1.0.0".into());
    }
    s.checked_at = Some(format_utc(now_ms));
    s
}

/// `names` as processes splitting a row's values by one drawn weight each, so they sum to
/// the row; pids count up from `pid`.
fn split_procs(
    rng: &mut XorShift32,
    names: &[&str],
    (cpu, mem, read, write): (f32, u64, u64, u64),
    pid: &mut u32,
) -> Vec<PerfProc> {
    let weights: Vec<u64> = names
        .iter()
        .map(|_| 1 + u64::from(rng.next() % 100))
        .collect();
    let sum: u64 = weights.iter().sum();
    let share = |v: u64, w: u64| v * w / sum;
    let mut procs: Vec<PerfProc> = names
        .iter()
        .zip(&weights)
        .map(|(name, &w)| {
            *pid += 1;
            PerfProc {
                pid: *pid - 1,
                name: (*name).to_string(),
                cpu_percent: cpu * w as f32 / sum as f32,
                mem_bytes: share(mem, w),
                disk_read_bps: share(read, w),
                disk_write_bps: share(write, w),
                inferred: false,
            }
        })
        .collect();
    // The integer shares round down; the last process takes the remainder.
    let n = procs.len();
    if n > 0 {
        let rest = |f: fn(&PerfProc) -> u64| procs[..n - 1].iter().map(f).sum::<u64>();
        let (m, r, w) = (
            mem - rest(|p| p.mem_bytes),
            read - rest(|p| p.disk_read_bps),
            write - rest(|p| p.disk_write_bps),
        );
        let last = &mut procs[n - 1];
        last.mem_bytes = m;
        last.disk_read_bps = r;
        last.disk_write_bps = w;
    }
    procs
}

type BackendResult<T> = Result<T, BackendError>;

impl State {
    fn new(s: Scenario) -> State {
        let mut gens = BTreeMap::new();
        for p in &s.projects {
            for row in &p.sessions {
                if row.state != SessionState::Offline {
                    gens.insert((p.resolved().to_string(), row.worktree.clone()), 1);
                }
            }
        }
        let cold = s.cold_ticks > 0;
        let active = s.active.clone();
        let mut st = State {
            now_ms: s.now_ms,
            ticks: 0,
            home_dir: s.home_dir,
            providers: s.providers.into(),
            projects: s.projects,
            ready: if cold { None } else { s.active.clone() },
            active: s.active,
            cold_ticks: s.cold_ticks,
            cold_left: s.cold_ticks,
            daemon: s.daemon,
            stats: s.stats,
            recovery: s.recovery,
            deps: s.deps,
            health: s.health,
            next_pid: FIRST_PID,
            gens,
            finished_builds: BTreeSet::new(),
            fail_next: BTreeMap::new(),
            refuse_next: BTreeMap::new(),
            delays: BTreeMap::new(),
            log: Vec::new(),
            events: Vec::new(),
            update_events: Vec::new(),
            status_reads: 0,
            board_reads: 0,
            doctor_reads: 0,
            typed: Vec::new(),
            claims: BTreeMap::new(),
            diff: DiffWorld::default(),
            legacy: None,
            task_gets: ReadKnobs::default(),
            settings_reads: ReadKnobs::default(),
            activity_reads: ReadKnobs::default(),
            update_status: UpdateStatus::Unchecked,
            update_phase: UpdatePhase::Idle,
            update_progress: None,
            agent: default_agent_updates(s.now_ms),
            agent_check_hours: None,
            agent_skipped: ByCli::default(),
            deps_run_id: 0,
            script_steps: 0,
            perf: PerfSampler::default(),
            transfers: BTreeMap::new(),
            marked: BTreeSet::new(),
            handoffs: BTreeSet::new(),
            handoffs_typed: 0,
            next_script: None,
            transfer_preview: None,
            transfer_diagnostics: None,
            swaps_waiting: HashSet::new(),
            wake: false,
            settings: SettingsWorld::seed(active.as_deref()),
            conversations: HashMap::new(),
            next_conversation: 1,
            recovery_starved: false,
            crashed: false,
            focus_return: None,
            recovery_fresh: BTreeSet::new(),
        };
        for p in &mut st.projects {
            p.sync_tasks();
        }
        st.recount_sessions();
        st
    }

    fn connected(&self) -> bool {
        self.daemon.state == DaemonState::Connected
    }

    fn now_utc(&self) -> String {
        format_utc(self.now_ms)
    }

    fn take_pid(&mut self) -> i64 {
        let pid = self.next_pid;
        self.next_pid += 1;
        pid
    }

    fn bump_gen(&mut self, resolved: &str, worktree: &str) -> u64 {
        let g = self
            .gens
            .entry((resolved.to_string(), worktree.to_string()))
            .or_insert(0);
        *g += 1;
        *g
    }

    // ── Lookups ──────────────────────────────────────────────────────────────

    fn by_key(&self, key: &str) -> Option<&ProjectFixture> {
        self.projects.iter().find(|p| p.key == key)
    }

    /// The worktree names of project `key`, and whether `worktree` has the large diff;
    /// `NotFound` for an unknown project or worktree, or one with no folder (`Missing`),
    /// as the real backend answers.
    fn diff_target(&self, key: &str, worktree: &str) -> BackendResult<(Vec<String>, bool)> {
        let p = self
            .by_key(key)
            .ok_or_else(|| BackendError::NotFound(format!("project {key}")))?;
        let names: Vec<String> = p.worktrees.iter().map(|w| w.name.clone()).collect();
        match p.worktrees.iter().find(|w| w.name == worktree) {
            None => return Err(BackendError::NotFound(format!("worktree {worktree}"))),
            Some(w) if w.status == WorktreeStatus::Missing => {
                return Err(BackendError::NotFound(format!(
                    "worktree {worktree} has no folder"
                )))
            }
            Some(_) => {}
        }
        Ok((names, p.large_diff.iter().any(|w| w == worktree)))
    }

    /// The worktree's change set (`None` when its base doesn't resolve).
    fn diff_set(
        &mut self,
        key: &str,
        worktree: &str,
        ignore_ws: bool,
    ) -> BackendResult<Option<Arc<ChangeSet>>> {
        let (names, large) = self.diff_target(key, worktree)?;
        let wk = (key.to_string(), worktree.to_string());
        Ok(self.diff.change_set(&wk, &names, large, ignore_ws))
    }

    fn idx_by_key(&self, key: &str) -> BackendResult<usize> {
        self.projects
            .iter()
            .position(|p| p.key == key)
            .ok_or_else(|| BackendError::NotFound(format!("project {key}")))
    }

    fn idx_by_resolved(&self, resolved: &str) -> BackendResult<usize> {
        self.projects
            .iter()
            .position(|p| p.resolved() == resolved)
            .ok_or_else(|| BackendError::NotFound(format!("project {resolved}")))
    }

    fn ready_project(&self) -> Option<&ProjectFixture> {
        self.ready.as_deref().and_then(|k| self.by_key(k))
    }

    fn summary(&self, p: &ProjectFixture) -> ProjectSummary {
        ProjectSummary {
            name: p.key.clone(),
            resolved_name: p.resolved().to_string(),
            root: p.root.clone(),
            active: self.active.as_deref() == Some(p.key.as_str()),
            db_path: format!("{}/.tasks.db", p.root),
            worktrees: p.worktrees.iter().map(|w| w.name.clone()).collect(),
            backend: p.backend.clone(),
        }
    }

    fn current(&self) -> Option<ProjectSummary> {
        self.active
            .as_deref()
            .and_then(|k| self.by_key(k))
            .map(|p| self.summary(p))
    }

    fn order(&self) -> Vec<String> {
        self.projects.iter().map(|p| p.key.clone()).collect()
    }

    fn hints(&self) -> Vec<SessionHint> {
        if !self.connected() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for p in &self.projects {
            for s in &p.sessions {
                if s.state == SessionState::Offline {
                    continue;
                }
                let key = (p.resolved().to_string(), s.worktree.clone());
                out.push(SessionHint {
                    project: key.0.clone(),
                    worktree: key.1.clone(),
                    gen: self.gens.get(&key).copied().unwrap_or(1),
                });
            }
        }
        out
    }

    /// Recompute the daemon's session count; true when it changed.
    fn recount_sessions(&mut self) -> bool {
        let n = self.hints().len() as u32;
        let changed = self.daemon.session_count != n;
        self.daemon.session_count = n;
        changed
    }

    /// The project and worktree a session action names, checked to be launchable.
    fn session_target(&self, resolved: &str, worktree: &str) -> BackendResult<usize> {
        let i = self.idx_by_resolved(resolved)?;
        let w = self.projects[i]
            .worktrees
            .iter()
            .find(|w| w.name == worktree)
            .ok_or_else(|| BackendError::NotFound(format!("worktree {resolved}/{worktree}")))?;
        if w.status != WorktreeStatus::Available {
            return Err(BackendError::Invalid(format!(
                "worktree {resolved}/{worktree} is not available"
            )));
        }
        if !self.connected() {
            return Err(BackendError::Unavailable(
                "the daemon is not connected".into(),
            ));
        }
        Ok(i)
    }

    // ── Actions ──────────────────────────────────────────────────────────────

    fn reorder(&mut self, order: Vec<String>) -> BackendResult<()> {
        let have: Vec<String> = self.projects.iter().map(|p| p.key.clone()).collect();
        if let Some(why) = seam::reorder_refusal(&order, &have) {
            return Err(BackendError::Invalid(why));
        }
        let mut by_key: HashMap<String, ProjectFixture> = self
            .projects
            .drain(..)
            .map(|p| (p.key.clone(), p))
            .collect();
        self.projects = order.iter().filter_map(|k| by_key.remove(k)).collect();
        self.events.push(Event::ProjectsReordered(order));
        Ok(())
    }

    fn set_active(&mut self, key: String) -> BackendResult<()> {
        if self.by_key(&key).is_none() {
            return Err(BackendError::NotFound(format!("project {key}")));
        }
        self.active = Some(key.clone());
        let summary = self.current();
        self.events.push(Event::ProjectChanged(summary));
        if self.cold_ticks == 0 {
            self.ready = Some(key);
            self.cold_left = 0;
            self.events.push(Event::WorktreesChanged);
            self.events.push(Event::SessionsChanged);
        } else {
            self.cold_left = self.cold_ticks;
        }
        Ok(())
    }

    fn remove(&mut self, key: String) -> BackendResult<()> {
        let i = self.idx_by_key(&key)?;
        if let Some(why) = seam::remove_project_refusal(&key, self.active.as_deref()) {
            return Err(BackendError::Invalid(why));
        }
        self.projects.remove(i);
        let order = self.order();
        self.events.push(Event::ProjectsReordered(order));
        self.recount_sessions();
        Ok(())
    }

    // ── Onboarding and worktrees ─────────────────────────────────────────────

    /// Register (or re-activate) the project at `path`, as core's `onboard` refuses or
    /// accepts it.
    fn onboard(&mut self, path: String) -> BackendResult<ProjectSummary> {
        let root = folders::normalize(&path);
        let registered = self
            .projects
            .iter()
            .find(|p| folders::normalize(&p.root) == root)
            .map(|p| p.key.clone());
        let key = match registered {
            Some(key) => key,
            None => {
                let f = folders::folder(&root).ok_or_else(|| {
                    BackendError::Invalid(format!("Path is not a directory: {path}"))
                })?;
                if !f.git {
                    return Err(BackendError::Invalid(format!(
                        "Path is not a git repository (no .git): {path}"
                    )));
                }
                let key = folders::basename(&root);
                if self.by_key(&key).is_some() {
                    return Err(BackendError::Invalid(format!(
                        "a project named {key:?} is already registered"
                    )));
                }
                self.projects
                    .push(ProjectFixture::registered(&key, &root, "main"));
                let order = self.order();
                self.events.push(Event::ProjectsReordered(order));
                key
            }
        };
        self.set_active(key.clone())?;
        let p = self.by_key(&key).expect("just registered");
        Ok(self.summary(p))
    }

    fn migrate(&mut self) -> BackendResult<Option<ProjectSummary>> {
        match self.legacy.take() {
            Some(_) => self.onboard(folders::LEGACY_PROJ.to_string()).map(Some),
            None => Ok(None),
        }
    }

    /// The git worktrees under `root`: a known folder's (its main one first), or a
    /// registered project's own.
    fn discover(&self, root: &str) -> BackendResult<Vec<WorktreeCandidate>> {
        let norm = folders::normalize(root);
        let project = self
            .projects
            .iter()
            .find(|p| folders::normalize(&p.root) == norm);
        let tracked =
            |name: &str| project.is_some_and(|p| p.worktrees.iter().any(|w| w.name == name));
        if let Some(f) = folders::folder(&norm) {
            if !f.git {
                return Err(BackendError::Failed(format!(
                    "Path is not a git repository (no .git): {root}"
                )));
            }
            if f.worktrees.is_empty() {
                return Ok(Vec::new());
            }
            let main = "main".to_string();
            let mut out = vec![WorktreeCandidate {
                already_tracked: tracked(&main),
                name: main,
                branch: Some("main".into()),
                path: norm.clone(),
            }];
            out.extend(
                f.worktrees
                    .iter()
                    .map(|(name, branch, path)| WorktreeCandidate {
                        name: name.to_string(),
                        branch: Some(branch.to_string()),
                        path: path.to_string(),
                        already_tracked: tracked(name),
                    }),
            );
            return Ok(out);
        }
        let p = project
            .ok_or_else(|| BackendError::Failed(format!("Path is not a directory: {root}")))?;
        Ok(p.worktrees
            .iter()
            .map(|w| WorktreeCandidate {
                name: w.name.clone(),
                branch: Some(w.name.clone()),
                path: w.path.clone(),
                already_tracked: true,
            })
            .collect())
    }

    /// Track exactly `entries` in project `key`; worktrees that left lose their sessions.
    fn set_tracked(&mut self, key: &str, entries: Vec<WorktreeEntry>) -> BackendResult<()> {
        let i = self.idx_by_key(key)?;
        let p = &mut self.projects[i];
        let kept: Vec<WorktreeInfo> = entries
            .into_iter()
            .map(|e| match p.worktrees.iter().find(|w| w.name == e.name) {
                Some(w) => WorktreeInfo {
                    path: e.path,
                    ..w.clone()
                },
                None => WorktreeInfo {
                    name: e.name,
                    path: e.path,
                    status: WorktreeStatus::Available,
                    cli: CliKind::Claude,
                    terminated: false,
                },
            })
            .collect();
        let gone: Vec<String> = p
            .worktrees
            .iter()
            .filter(|w| !kept.iter().any(|k| k.name == w.name))
            .map(|w| w.name.clone())
            .collect();
        p.worktrees = kept;
        p.sessions.retain(|s| !gone.contains(&s.worktree));
        p.activity.retain(|a| !gone.contains(&a.worktree));
        for g in &gone {
            p.busy_for.remove(g);
        }
        self.recount_sessions();
        self.events.push(Event::WorktreesChanged);
        self.events.push(Event::SessionsChanged);
        Ok(())
    }

    /// Create worktree `name` in project `key`, refused by the task store's rules.
    fn create(&mut self, key: &str, name: &str) -> BackendResult<String> {
        let i = self.idx_by_key(key)?;
        let p = &mut self.projects[i];
        let names: Vec<String> = p.worktrees.iter().map(|w| w.name.clone()).collect();
        validate_worktree_name(name, &names).map_err(BackendError::Invalid)?;
        let name = name.to_string();
        p.worktrees.push(WorktreeInfo {
            name: name.clone(),
            path: format!("{}-wt/{name}", p.root),
            status: WorktreeStatus::Available,
            cli: CliKind::Claude,
            terminated: false,
        });
        self.events.push(Event::WorktreesChanged);
        Ok(name)
    }

    fn terminate(&mut self, resolved: &str, worktree: &str) -> BackendResult<()> {
        let i = self.session_target(resolved, worktree)?;
        let p = &mut self.projects[i];
        if let Some(w) = p.worktrees.iter_mut().find(|w| w.name == worktree) {
            w.terminated = true;
        }
        if let Some(s) = p.sessions.iter_mut().find(|s| s.worktree == worktree) {
            s.state = SessionState::Offline;
            s.pid = None;
            s.agent = None;
        }
        if let Some(a) = p.activity.iter_mut().find(|a| a.worktree == worktree) {
            a.working = false;
        }
        p.busy_for.remove(worktree);
        self.recount_sessions();
        self.events.push(Event::SessionsChanged);
        self.events.push(Event::WorktreesChanged);
        Ok(())
    }

    /// Quit's "Stop all": every session of every project goes offline.
    fn stop_all_sessions(&mut self) -> BackendResult<()> {
        for p in &mut self.projects {
            for s in &mut p.sessions {
                s.state = SessionState::Offline;
                s.pid = None;
                s.agent = None;
            }
            for a in &mut p.activity {
                a.working = false;
            }
            p.busy_for.clear();
        }
        self.recount_sessions();
        self.events.push(Event::SessionsChanged);
        self.events.push(Event::DaemonStatus(self.daemon.clone()));
        Ok(())
    }

    /// Stop the herdr server and every session on it; refused when none runs. Restart
    /// brings it back.
    fn daemon_shutdown(&mut self) -> BackendResult<()> {
        if !self.connected() {
            return Err(BackendError::Unavailable(
                "no herdr server runs to shut down".into(),
            ));
        }
        for p in &mut self.projects {
            for s in &mut p.sessions {
                s.state = SessionState::Offline;
                s.pid = None;
                s.agent = None;
            }
            for a in &mut p.activity {
                a.working = false;
            }
            p.busy_for.clear();
        }
        self.daemon.state = DaemonState::Disconnected;
        // A server that stopped has nothing left to apply a restart to.
        self.daemon.restart_advised = false;
        self.daemon.pid = None;
        self.daemon.started_at = None;
        self.daemon.session_count = 0;
        self.daemon.restartable = true;
        self.stats = DaemonStats {
            version: self.stats.version.clone(),
            ..DaemonStats::stopped()
        };
        self.events.push(Event::DaemonStatus(self.daemon.clone()));
        self.events.push(Event::SessionsChanged);
        Ok(())
    }

    fn launch(
        &mut self,
        resolved: &str,
        worktree: &str,
        restart: bool,
        fresh: bool,
    ) -> BackendResult<u64> {
        let i = self.session_target(resolved, worktree)?;
        let terminated = self.projects[i]
            .worktrees
            .iter()
            .any(|w| w.name == worktree && w.terminated);
        if restart && terminated {
            return Err(BackendError::Invalid(seam::restart_terminated_refusal(
                resolved, worktree,
            )));
        }
        let pid = self.take_pid();
        let now = self.now_utc();
        let p = &mut self.projects[i];
        if let Some(w) = p.worktrees.iter_mut().find(|w| w.name == worktree) {
            w.terminated = false;
        }
        let row = match p.sessions.iter().position(|s| s.worktree == worktree) {
            Some(r) => r,
            None => {
                p.sessions
                    .push(WorktreeSession::new(resolved, worktree, SessionState::Idle));
                p.sessions.len() - 1
            }
        };
        let s = &mut p.sessions[row];
        s.state = SessionState::Idle;
        s.pid = Some(pid);
        // Its agent hasn't run a turn: attention reads no "finished" from the last one's.
        s.agent = Some(AgentPresence::Starting);
        s.last_heartbeat = now;
        s.stale = false;
        p.busy_for.remove(worktree);
        let gen = self.bump_gen(resolved, worktree);

        // A fresh session clears the worktree's own health findings.
        let mut cleared = false;
        for f in &mut self.health {
            if f.project == resolved && f.worktree == worktree && f.cleared_at.is_none() {
                f.cleared_at = Some(self.now_ms);
                cleared = true;
            }
        }
        if cleared {
            self.events.push(Event::HealthChanged(self.health.clone()));
        }
        let notice = self.converse(resolved, worktree, fresh);
        self.recount_sessions();
        self.events.push(Event::SessionsChanged);
        self.events.push(Event::WorktreesChanged);
        self.events.extend(notice);
        Ok(gen)
    }

    /// Run a worktree's agent on its conversation: the one it last ran (`Resumed`), or a
    /// new one when `fresh` or it has none yet (`Fresh`). The notice the launch emits after
    /// its own events: none for a plain fresh start.
    fn converse(&mut self, resolved: &str, worktree: &str, fresh: bool) -> Option<Event> {
        let key = (resolved.to_string(), worktree.to_string());
        let outcome = if !fresh && self.conversations.contains_key(&key) {
            ResumeOutcome::Resumed
        } else {
            self.conversations.insert(key, self.next_conversation);
            self.next_conversation += 1;
            ResumeOutcome::Fresh
        };
        let fell_back = false;
        (fell_back || outcome != ResumeOutcome::Fresh).then(|| Event::ResumeNotice {
            project: resolved.to_string(),
            worktree: worktree.to_string(),
            outcome,
            fell_back,
        })
    }

    fn drive_index(&self, resolved: &str, driven: &str) -> BackendResult<(usize, usize)> {
        let i = self.idx_by_resolved(resolved)?;
        let d = self.projects[i]
            .drives
            .iter()
            .position(|d| d.driven == driven)
            .ok_or_else(|| BackendError::NotFound(format!("drive of {resolved}/{driven}")))?;
        Ok((i, d))
    }

    /// End a drive binding: returns how many prompts were pending on it.
    fn end_drive(&mut self, resolved: &str, driven: &str) -> BackendResult<u32> {
        let (i, d) = self.drive_index(resolved, driven)?;
        let p = &mut self.projects[i];
        let view = p.drives.remove(d);
        if let Some(s) = p.sessions.iter_mut().find(|s| s.worktree == driven) {
            s.driven_by = None;
            s.brokered = false;
        }
        for a in &mut p.activity {
            if a.worktree == driven {
                a.driven_by = None;
                a.pending_prompts = 0;
                a.drive_paused = false;
            } else if a.worktree == view.driver {
                a.drives.retain(|w| w != driven);
            }
        }
        self.events.push(Event::DrivesChanged {
            project: resolved.to_string(),
        });
        self.events.push(Event::SessionsChanged);
        Ok(view.pending.len() as u32)
    }

    /// Take over a drive: the pending prompts come to the human (their count is returned
    /// and the list emptied), the session is no longer brokered, and the binding stays.
    /// An undriven worktree has nothing to take over: 0.
    fn take_over_drive(&mut self, resolved: &str, driven: &str) -> BackendResult<u32> {
        let i = self.idx_by_resolved(resolved)?;
        let p = &mut self.projects[i];
        let Some(view) = p.drives.iter_mut().find(|d| d.driven == driven) else {
            return Ok(0);
        };
        let taken = std::mem::take(&mut view.pending).len() as u32;
        if let Some(s) = p.sessions.iter_mut().find(|s| s.worktree == driven) {
            s.brokered = false;
        }
        if let Some(a) = p.activity.iter_mut().find(|a| a.worktree == driven) {
            a.pending_prompts = 0;
        }
        self.events.push(Event::DrivesChanged {
            project: resolved.to_string(),
        });
        self.events.push(Event::SessionsChanged);
        Ok(taken)
    }

    /// Bind `driver` to drive `driven` in the project registered as `key`, with
    /// `pending` permission prompts waiting, as a CLI `keitora drive` and the driven
    /// agent's hook would.
    fn add_drive(
        &mut self,
        key: &str,
        driver: &str,
        driven: &str,
        pending: u32,
    ) -> BackendResult<()> {
        let since = format_utc(self.now_ms);
        let p = self
            .projects
            .iter_mut()
            .find(|p| p.key == key)
            .ok_or_else(|| BackendError::NotFound(format!("project {key}")))?;
        if let Some(d) = p.drives.iter().find(|d| d.driven == driven) {
            return Err(BackendError::Invalid(rules::already_driven_refusal(
                driven, &d.driver,
            )));
        }
        p.drives.push(mock_drive(driver, driven, pending, &since));
        if let Some(s) = p.sessions.iter_mut().find(|s| s.worktree == driven) {
            s.driven_by = Some(driver.to_string());
        }
        for a in &mut p.activity {
            if a.worktree == driven {
                a.driven_by = Some(driver.to_string());
                a.pending_prompts = pending;
            } else if a.worktree == driver && !a.drives.iter().any(|w| w == driven) {
                a.drives.push(driven.to_string());
            }
        }
        let project = p.resolved().to_string();
        self.events.push(Event::DrivesChanged { project });
        self.events.push(Event::SessionsChanged);
        Ok(())
    }

    fn drive_pause(&mut self, resolved: &str, driven: &str, paused: bool) -> BackendResult<()> {
        let (i, d) = self.drive_index(resolved, driven)?;
        let p = &mut self.projects[i];
        p.drives[d].paused = paused;
        if let Some(a) = p.activity.iter_mut().find(|a| a.worktree == driven) {
            a.drive_paused = paused;
        }
        self.events.push(Event::DrivesChanged {
            project: resolved.to_string(),
        });
        Ok(())
    }

    fn daemon_restart(&mut self) -> BackendResult<()> {
        if !self.connected() && !self.daemon.restartable {
            return Err(BackendError::Unavailable(
                "the daemon can't be restarted from here".into(),
            ));
        }
        self.stop_server_for_recovery();
        self.recovery.phase = RecoveryPhase::Restarting;
        self.recovery.reason = None;
        self.recovery.reason_code = None;
        self.recovery.seq += 1;
        self.events.push(Event::DaemonStatus(self.daemon.clone()));
        self.events
            .push(Event::DaemonRecovery(self.recovery.clone()));
        self.events.push(Event::SessionsChanged);
        Ok(())
    }

    /// Queue every running session for recovery (unless a queue is already waiting), take
    /// them offline, and mark the server stopped.
    fn stop_server_for_recovery(&mut self) {
        if self.recovery.queue.is_empty() {
            for p in &self.projects {
                for s in &p.sessions {
                    if s.state != SessionState::Offline {
                        self.recovery.queue.push(RecoveryQueueItem {
                            project: p.resolved().to_string(),
                            worktree: s.worktree.clone(),
                            state: RecoveryItemState::Queued,
                        });
                    }
                }
            }
            self.recovery.total = self.recovery.queue.len() as u32;
        }
        for p in &mut self.projects {
            for s in &mut p.sessions {
                if s.state != SessionState::Offline {
                    s.state = SessionState::Offline;
                    s.pid = None;
                }
            }
            p.busy_for.clear();
        }
        self.daemon.state = DaemonState::Disconnected;
        // A server that stopped has nothing left to apply a restart to.
        self.daemon.restart_advised = false;
        self.daemon.pid = None;
        self.daemon.started_at = None;
        self.daemon.session_count = 0;
        self.stats = DaemonStats {
            version: self.stats.version.clone(),
            ..DaemonStats::stopped()
        };
    }

    // ── Settings ─────────────────────────────────────────────────────────────

    /// The active project's registry key, or `NotFound` with none.
    fn settings_key(&self) -> BackendResult<String> {
        self.active
            .as_deref()
            .filter(|k| self.by_key(k).is_some())
            .map(str::to_string)
            .ok_or_else(|| BackendError::NotFound("no active project".into()))
    }

    fn settings_snapshot(&self) -> BackendResult<SettingsSnapshot> {
        let key = self.settings_key()?;
        let Some(p) = self.by_key(&key) else {
            return Err(BackendError::NotFound(format!("project {key}")));
        };
        let summary = self.summary(p);
        let ps = self.settings.project(&key);
        let w = &self.settings;
        Ok(SettingsSnapshot {
            project: SettingsProject {
                name: summary.name,
                root: summary.root,
                db_path: summary.db_path,
                worktrees_dir: ps.worktrees_dir,
                archive_days: ps.archive_days,
                log_retention_days: ps.log_retention_days,
                providers: ps.providers,
                diff_base: ps.diff_base,
                worktrees: summary.worktrees,
                has_committed_file: ps.has_committed_file,
            },
            user: SettingsUser {
                active: self.active.clone(),
                projects: self
                    .projects
                    .iter()
                    .map(|p| SettingsUserProject {
                        name: p.key.clone(),
                        root: p.root.clone(),
                        active: self.active.as_deref() == Some(p.key.as_str()),
                    })
                    .collect(),
                providers: w.user_providers.clone(),
                default_cli: w.default_cli,
                available: self.providers,
                auto_check_updates: w.auto_check_updates,
                agent_update_check_hours: self
                    .agent_check_hours
                    .unwrap_or(w.agent_update_check_hours),
            },
        })
    }

    fn save_project_settings(&mut self, save: ProjectSettingsSave) -> BackendResult<()> {
        let key = self.settings_key()?;
        let base_changed = self
            .settings
            .save_project(&key, save)
            .map_err(BackendError::Invalid)?;
        self.events.push(Event::ProjectChanged(self.current()));
        if base_changed {
            self.events.push(Event::DiffBaseChanged { key });
        }
        Ok(())
    }

    fn save_user_settings(&mut self, save: UserSettingsSave) -> BackendResult<()> {
        self.settings.save_user(save);
        self.events.push(Event::ProjectChanged(self.current()));
        Ok(())
    }

    fn commit_settings_to_project(&mut self) -> BackendResult<()> {
        let key = self.settings_key()?;
        self.settings.commit(&key);
        self.events.push(Event::ProjectChanged(self.current()));
        Ok(())
    }

    fn deps_restart_to_finish(&mut self) -> BackendResult<DepsStatus> {
        if !matches!(self.deps.floor, FloorState::RestartToFinish { .. }) {
            return Err(BackendError::Invalid(
                "no upgrade is waiting on a restart".into(),
            ));
        }
        self.deps.floor = FloorState::Ok;
        self.deps.run = DepsRunState::Idle;
        Ok(self.emit_deps())
    }

    /// Tell the subscribers the whole deps snapshot; hand it back.
    fn emit_deps(&mut self) -> DepsStatus {
        self.events.push(Event::DepsStatus(self.deps.clone()));
        self.deps.clone()
    }

    /// An install or upgrade, run to the end at once: `Checking`, then `Done` with the
    /// managed herdr pinned. The refusals hold: the manual tier, an external
    /// install's own upgrade route, and an overwrite not confirmed. A run in progress is
    /// attached to.
    fn deps_install(
        &mut self,
        tier: Option<DepsTier>,
        confirm_overwrite: bool,
    ) -> BackendResult<()> {
        if tier == Some(DepsTier::Manual) {
            return Err(BackendError::Invalid(
                "the manual route has nothing to install".into(),
            ));
        }
        if matches!(self.deps.run, DepsRunState::Running { .. }) {
            return Ok(());
        }
        if tier.is_none() {
            if let Some(UpgradeRoute::External { instruction }) = &self.deps.route {
                return Err(BackendError::Invalid(instruction.clone()));
            }
        }
        if self.deps.overwrite_target.is_some() && !confirm_overwrite {
            return Err(BackendError::Invalid(
                "confirm overwriting the herdr Keitora did not install".into(),
            ));
        }
        self.deps_run_id += 1;
        let run_id = self.deps_run_id;
        let progress = |stage| {
            Event::DepsProgress(DepsProgressEvent {
                run_id,
                stage,
                downloaded: 0,
                total: None,
                line: None,
            })
        };
        self.events.push(progress(DepsStage::Checking));
        self.events.push(progress(DepsStage::Done));
        let path = MOCK_MANAGED_HERDR.to_string();
        self.deps.herdr_installed = true;
        self.deps.floor = FloorState::Ok;
        self.deps.pinned_bin = Some(path.clone());
        self.deps.prompt = None;
        self.deps.overwrite_target = None;
        self.deps.route = Some(UpgradeRoute::Direct);
        self.deps.run = DepsRunState::Done {
            run_id,
            path,
            restart_pending: false,
        };
        self.emit_deps();
        Ok(())
    }

    /// "Later" clears a soft prompt; a hard one stays.
    fn deps_snooze(&mut self) {
        if self.deps.prompt.as_ref().is_some_and(|p| !p.hard) {
            self.deps.prompt = None;
            self.emit_deps();
        }
    }

    /// Pin `path` (refused when blank) or clear the pin.
    fn deps_set_herdr_bin(&mut self, path: Option<String>) -> BackendResult<DepsStatus> {
        if let Some(why) = seam::herdr_path_refusal(path.as_deref()) {
            return Err(BackendError::Invalid(why));
        }
        self.deps.pinned_bin = path;
        Ok(self.emit_deps())
    }

    /// The doctor's rows: herdr from the deps snapshot, git as found, then each provider
    /// from the availability and the agent update picture.
    fn doctor(&self) -> Vec<DoctorRow> {
        let d = &self.deps;
        let (status, action) = if !d.herdr_installed {
            (DoctorStatus::Missing, Some(DoctorAction::Install))
        } else {
            match d.floor {
                FloorState::TooOld { .. } | FloorState::ProtocolMismatch { .. } => {
                    (DoctorStatus::TooOld, Some(DoctorAction::Upgrade))
                }
                FloorState::Unknown => (DoctorStatus::Unknown, None),
                // Another bundled build: nothing to download, the app is reinstalled.
                FloorState::BundledMismatch { .. } => (DoctorStatus::TooOld, None),
                FloorState::Ok | FloorState::RestartToFinish { .. } => (DoctorStatus::Ok, None),
            }
        };
        let version = match &d.floor {
            FloorState::TooOld { found } => Some(found.clone()),
            _ if d.herdr_installed => Some(HERDR_FLOOR.to_string()),
            _ => None,
        };
        let mut rows = vec![
            DoctorRow {
                tool: "herdr".into(),
                path: d.herdr_installed.then(|| {
                    d.pinned_bin
                        .clone()
                        .unwrap_or_else(|| MOCK_MANAGED_HERDR.to_string())
                }),
                version,
                floor: Some(HERDR_FLOOR.to_string()),
                status,
                action,
                hint: None,
            },
            DoctorRow {
                tool: "git".into(),
                path: Some(MOCK_GIT.into()),
                version: Some("2.43.0".into()),
                floor: None,
                status: DoctorStatus::Ok,
                action: None,
                hint: None,
            },
        ];
        for cli in keitora_surfaces::CLI_KINDS {
            let entry = self.agent.agents.get(&cli);
            let found = *self.providers.get(cli);
            rows.push(DoctorRow {
                tool: cli.as_str().into(),
                path: entry.and_then(|e| e.exe.clone()).filter(|_| found),
                version: entry.and_then(|e| e.installed.clone()).filter(|_| found),
                floor: None,
                status: if found {
                    DoctorStatus::Ok
                } else {
                    DoctorStatus::Missing
                },
                action: None,
                hint: (!found && cli == CliKind::Antigravity).then(|| MOCK_AGY_HINT.into()),
            });
        }
        rows
    }

    /// The "Copy details" report: one line per doctor row, then the run.
    fn deps_details(&self) -> String {
        let mut out = String::from("Keitora dependencies\n");
        if let Some(p) = &self.deps.platform {
            out.push_str(&format!("platform: {p}\n"));
        }
        for r in self.doctor() {
            out.push_str(&format!(
                "{}: {:?} {} {}\n",
                r.tool,
                r.status,
                r.version.as_deref().unwrap_or("-"),
                r.path.as_deref().unwrap_or("-"),
            ));
        }
        out.push_str(&format!("run: {:?}\n", self.deps.run));
        out
    }

    // ── Tasks ────────────────────────────────────────────────────────────────

    /// The project the board serves: the ready active one. With no active project at all
    /// there is nothing to act on (`NotFound`); one still loading is `Unavailable`.
    fn board_idx(&self) -> BackendResult<usize> {
        if self.active.is_none() {
            return Err(BackendError::NotFound("no active project".into()));
        }
        let key = self.ready.as_deref().ok_or_else(|| {
            BackendError::Unavailable("the active project is still loading".into())
        })?;
        self.projects
            .iter()
            .position(|p| p.key == key)
            .ok_or_else(|| BackendError::NotFound(format!("project {key}")))
    }

    /// The board: every task but the backlog (the board shows none, and the task store
    /// lists none). With no active project the board is empty.
    fn snapshot(&mut self) -> BackendResult<BoardSnapshot> {
        self.board_reads += 1;
        if self.active.is_none() {
            return Ok(BoardSnapshot {
                project: String::new(),
                tasks: Vec::new(),
                reservations: Vec::new(),
            });
        }
        let p = &self.projects[self.board_idx()?];
        let tasks: Vec<TaskWithDeps> = p
            .tasks
            .iter()
            .flatten()
            .filter(|t| t.status != TaskStatus::Backlog)
            .cloned()
            .collect();
        Ok(BoardSnapshot {
            project: p.resolved().to_string(),
            tasks,
            reservations: p.reservations.clone(),
        })
    }

    fn task(&self, i: usize, id: i64) -> BackendResult<&TaskWithDeps> {
        self.projects[i]
            .tasks
            .iter()
            .flatten()
            .find(|t| t.id == id)
            .ok_or_else(|| BackendError::NotFound(format!("task #{id}")))
    }

    /// Apply `f` to task `id` of project `i`, stamping its `updated_at`.
    fn edit_task(&mut self, i: usize, id: i64, f: impl FnOnce(&mut TaskWithDeps)) {
        let now = self.now_utc();
        if let Some(t) = self.projects[i]
            .tasks
            .iter_mut()
            .flatten()
            .find(|t| t.id == id)
        {
            f(t);
            t.task.updated_at = now;
        }
    }

    /// Task `id` of project `i` is no longer `sent ✓` and no claim is pending for it.
    fn forget_dispatch(&mut self, i: usize, id: i64) {
        self.projects[i].reservations.retain(|r| r.task_id != id);
        let resolved = self.projects[i].resolved().to_string();
        self.claims.remove(&(resolved, id));
    }

    /// After a task change: re-derive the rail's active tasks, and announce the change.
    fn tasks_changed(&mut self, i: usize) {
        self.projects[i].sync_tasks();
        self.events.push(Event::TasksChanged);
        self.events.push(Event::SessionsChanged);
    }

    /// The store's refusal for reserving `t` to `worktree`.
    fn reserve_refusal(t: &TaskWithDeps, worktree: &str) -> Option<BackendError> {
        t.reserve_refusal(worktree).map(BackendError::Invalid)
    }

    fn dispatch(&mut self, worktree: &str, id: i64) -> BackendResult<DispatchOutcome> {
        let i = self.board_idx()?;
        let resolved = self.projects[i].resolved().to_string();
        let worktrees = &self.projects[i].worktrees;
        // A name outside the configured worktrees is unknown; with none configured, any
        // name is taken (and nothing about its lane is known).
        let names: Vec<String> = worktrees.iter().map(|w| w.name.clone()).collect();
        if let Some(why) = rules::unknown_worktree_refusal(worktree, &names) {
            return Err(BackendError::Invalid(why));
        }
        let (terminated, available) = worktrees
            .iter()
            .find(|w| w.name == worktree)
            .map_or((false, false), |wt| {
                (wt.terminated, wt.status == WorktreeStatus::Available)
            });
        let t = self.task(i, id)?;
        let sent = self.projects[i]
            .reservations
            .iter()
            .any(|r| r.task_id == id && r.worktree == worktree);
        // An idempotent re-apply: already sent there and still reserved.
        if sent && t.status == TaskStatus::Open && t.assigned_to.as_deref() == Some(worktree) {
            return Ok(DispatchOutcome {
                dispatched: true,
                reason: Some(ALREADY_DISPATCHED.to_string()),
            });
        }
        if let Some(e) = Self::reserve_refusal(t, worktree) {
            return Err(e);
        }
        let title = t.title.clone();
        // The Demo's lanes always run their agent and never hold a send.
        let live = self.connected() && available && !terminated;
        let row = self.projects[i]
            .sessions
            .iter()
            .find(|s| s.worktree == worktree);
        let idle = seam::dispatch_gate(row, live, true, false) == seam::Gate::Go;
        self.edit_task(i, id, |t| t.task.assigned_to = Some(worktree.to_string()));
        self.log(i, id, WRITER, "assigned", &format!("to @{worktree}"));
        if !idle {
            self.tasks_changed(i);
            return Ok(DispatchOutcome {
                dispatched: false,
                reason: Some(rules::queued_reason(worktree, terminated)),
            });
        }
        // Inject: the prompt is typed, the agent starts a turn, and it claims the task a
        // little later.
        let now = self.now_utc();
        let p = &mut self.projects[i];
        p.reservations.push(Reservation {
            task_id: id,
            worktree: worktree.to_string(),
        });
        if let Some(s) = p.sessions.iter_mut().find(|s| s.worktree == worktree) {
            agent_moved(s, SessionState::Busy);
            s.last_heartbeat = now;
        }
        p.busy_for.insert(worktree.to_string(), DEFAULT_BUSY_TICKS);
        if let Some(a) = p.activity.iter_mut().find(|a| a.worktree == worktree) {
            a.working = true;
        }
        self.typed.push(TypedPrompt {
            project: resolved.clone(),
            worktree: worktree.to_string(),
            task_id: id,
            text: format!("Work on task #{id}: {title}"),
        });
        self.claims.insert((resolved, id), CLAIM_TICKS);
        self.tasks_changed(i);
        Ok(DispatchOutcome {
            dispatched: true,
            reason: None,
        })
    }

    fn claim(&mut self, id: i64, actor: &str) -> BackendResult<ClaimResult> {
        let i = self.board_idx()?;
        let t = self.task(i, id)?;
        if let Some(why) = rules::claim_refusal(
            id,
            t.status.as_str(),
            t.assigned_to.as_deref(),
            &t.blocked_by,
            actor,
        ) {
            return Err(BackendError::Invalid(why));
        }
        let outcome = if t.assigned_to.as_deref() == Some(actor) {
            ClaimOutcome::AlreadyYours
        } else {
            ClaimOutcome::Claimed
        };
        self.edit_task(i, id, |t| {
            t.task.assigned_to = Some(actor.to_string());
            t.task.status = TaskStatus::Active;
        });
        self.forget_dispatch(i, id);
        self.log(i, id, actor, "claimed", "");
        self.tasks_changed(i);
        let task = self.task(i, id)?.task.clone();
        Ok(ClaimResult { outcome, task })
    }

    fn release(&mut self, id: i64) -> BackendResult<()> {
        let i = self.board_idx()?;
        let t = self.task(i, id)?;
        if let Some(why) = t.release_refusal() {
            return Err(BackendError::Invalid(why));
        }
        self.edit_task(i, id, |t| {
            t.task.assigned_to = None;
            t.task.status = TaskStatus::Open;
        });
        self.forget_dispatch(i, id);
        self.log(i, id, WRITER, "released", "");
        self.tasks_changed(i);
        Ok(())
    }

    /// The assigned worktree's agent claims task `id` of project `i`: it turns `active`
    /// and its reservation goes.
    fn agent_claim(&mut self, i: usize, id: i64) -> BackendResult<()> {
        let t = self.task(i, id)?;
        if t.status != TaskStatus::Open {
            return Err(BackendError::Invalid(format!(
                "task #{id} is not open (it is {})",
                t.status.as_str()
            )));
        }
        if t.assigned_to.is_none() {
            return Err(BackendError::Invalid(format!(
                "task #{id} is not reserved to a worktree"
            )));
        }
        if let Some(why) = rules::blocked_refusal(id, &t.blocked_by) {
            return Err(BackendError::Invalid(why));
        }
        let who = t.assigned_to.clone().unwrap_or_default();
        self.edit_task(i, id, |t| t.task.status = TaskStatus::Active);
        self.forget_dispatch(i, id);
        self.log(i, id, &who, "claimed", "");
        self.tasks_changed(i);
        Ok(())
    }

    /// Count the pending claims down; the agent claims the due ones. True when any did.
    fn tick_claims(&mut self) -> bool {
        let mut due = Vec::new();
        for (key, left) in &mut self.claims {
            *left = left.saturating_sub(1);
            if *left == 0 {
                due.push(key.clone());
            }
        }
        let mut claimed = false;
        for (resolved, id) in due {
            self.claims.remove(&(resolved.clone(), id));
            if let Ok(i) = self.idx_by_resolved(&resolved) {
                claimed |= self.agent_claim(i, id).is_ok();
            }
        }
        claimed
    }

    /// Task `id` of project `i`, or the store's "not found".
    fn found(&self, i: usize, id: i64) -> BackendResult<&TaskWithDeps> {
        self.task(i, id)
            .map_err(|_| BackendError::NotFound(format!("task #{id} not found")))
    }

    /// Record an activity entry on task `id` of project `i`, newest first.
    fn log(&mut self, i: usize, id: i64, worktree: &str, action: &str, detail: &str) {
        let entry = LogEntry {
            created_at: self.now_utc(),
            worktree: worktree.to_string(),
            action: action.to_string(),
            detail: detail.to_string(),
        };
        let log = self.projects[i].logs.entry(id).or_default();
        log.insert(0, entry);
        log.truncate(LOG_LIMIT);
    }

    /// Task `id`'s detail: the task, its dependency tree (every path, depth ≤ 10, by depth
    /// then id, as the store's recursive query lists it) and its activity.
    fn detail(&self, id: i64) -> BackendResult<Option<TaskDetail>> {
        if self.active.is_none() {
            return Ok(None);
        }
        let i = self.board_idx()?;
        let p = &self.projects[i];
        let Ok(task) = self.task(i, id) else {
            return Ok(None);
        };
        let edges = &p.deps;
        let mut deps = Vec::new();
        let mut level = vec![id];
        for depth in 1..=DEPS_DEPTH {
            let next: Vec<i64> = level
                .iter()
                .flat_map(|t| edges.iter().filter(move |(task, _)| task == t))
                .map(|(_, dep)| *dep)
                .collect();
            for dep in &next {
                if let Ok(t) = self.task(i, *dep) {
                    deps.push(DepNode {
                        id: t.id,
                        depth,
                        title: t.title.clone(),
                        status: t.status,
                    });
                }
            }
            level = next;
        }
        deps.sort_by_key(|d| (d.depth, d.id));
        Ok(Some(TaskDetail {
            task: task.clone(),
            deps,
            logs: p.logs.get(&id).cloned().unwrap_or_default(),
        }))
    }

    fn done(&mut self, id: i64, actor: &str) -> BackendResult<DoneResult> {
        let i = self.board_idx()?;
        let t = self.found(i, id)?;
        // Already done, by whoever: nothing to do.
        if t.status == TaskStatus::Done {
            return Ok(DoneResult {
                task: t.task.clone(),
                unblocked: Vec::new(),
            });
        }
        if let Some(why) = rules::done_refusal(id, t.assigned_to.as_deref(), actor) {
            return Err(BackendError::Invalid(why));
        }
        self.edit_task(i, id, |t| t.task.status = TaskStatus::Done);
        self.forget_dispatch(i, id);
        self.log(i, id, actor, "status_changed", "done");
        self.tasks_changed(i);
        // Open dependents whose every other dependency is done.
        let p = &self.projects[i];
        let edges = &p.deps;
        let mut unblocked: Vec<i64> = p
            .tasks
            .iter()
            .flatten()
            .filter(|t| t.status == TaskStatus::Open && edges.contains(&(t.id, id)))
            .filter(|t| t.blocked_by.is_empty())
            .map(|t| t.id)
            .collect();
        unblocked.sort_unstable();
        let task = self.task(i, id)?.task.clone();
        Ok(DoneResult { task, unblocked })
    }

    fn unclaim(&mut self, id: i64, actor: &str) -> BackendResult<()> {
        let i = self.board_idx()?;
        let owner = self.found(i, id)?.assigned_to.as_deref();
        if let Some(why) = rules::unclaim_refusal(id, owner, actor) {
            return Err(BackendError::Invalid(why));
        }
        self.edit_task(i, id, |t| {
            t.task.assigned_to = None;
            t.task.status = TaskStatus::Open;
        });
        self.forget_dispatch(i, id);
        self.log(i, id, actor, "unclaimed", "");
        self.tasks_changed(i);
        Ok(())
    }

    fn update(&mut self, id: i64, patch: TaskUpdatePatch) -> BackendResult<()> {
        let i = self.board_idx()?;
        if let Some(why) = rules::update_refusal(patch.is_empty()) {
            return Err(BackendError::Invalid(why));
        }
        self.found(i, id)?;
        let fields = patch.fields().join(", ");
        self.edit_task(i, id, |t| {
            let t = &mut t.task;
            if let Some(v) = patch.title {
                t.title = v;
            }
            if let Some(v) = patch.description {
                t.description = v;
            }
            if let Some(v) = patch.priority {
                t.priority = v;
            }
            if let Some(v) = patch.status {
                t.status = v;
            }
            if let Some(v) = patch.branch {
                t.branch = Some(v);
            }
            if let Some(v) = patch.pr_url {
                t.pr_url = Some(v);
            }
        });
        self.log(i, id, WRITER, "updated", &fields);
        self.tasks_changed(i);
        Ok(())
    }

    fn delete(&mut self, id: i64) -> BackendResult<()> {
        let i = self.board_idx()?;
        if let Some(why) = rules::delete_refusal(id, &self.found(i, id)?.blocks) {
            return Err(BackendError::Invalid(why));
        }
        self.forget_dispatch(i, id);
        let p = &mut self.projects[i];
        if let Some(tasks) = &mut p.tasks {
            tasks.retain(|t| t.id != id);
        }
        p.deps.retain(|(task, dep)| *task != id && *dep != id);
        p.logs.remove(&id);
        self.tasks_changed(i);
        Ok(())
    }

    fn new_task(
        &mut self,
        title: String,
        description: String,
        priority: Priority,
        tags: Vec<String>,
    ) -> BackendResult<Task> {
        let i = self.board_idx()?;
        let now = self.now_utc();
        let p = &mut self.projects[i];
        let id = p.last_task_id + 1;
        p.last_task_id = id;
        let mut task = Task::new(id, &title, TaskStatus::Open);
        task.description = description;
        task.priority = priority;
        task.tags = tags;
        task.created_by = Some(WRITER.to_string());
        task.created_at.clone_from(&now);
        task.updated_at = now;
        p.tasks
            .get_or_insert_with(Vec::new)
            .push(TaskWithDeps::new(task.clone()));
        self.log(i, id, WRITER, "created", &title);
        self.tasks_changed(i);
        Ok(task)
    }

    // ── Tick ─────────────────────────────────────────────────────────────────

    fn tick(&mut self) {
        self.ticks += 1;
        self.now_ms += TICK_MS;
        self.tick_cold();
        let notices = self.tick_recovery();
        let recovered = notices.is_some();
        self.tick_builds();
        self.tick_claims();
        let sessions_changed = self.connected() && self.tick_sessions();
        if sessions_changed || recovered {
            if self.recount_sessions() || recovered {
                self.events.push(Event::DaemonStatus(self.daemon.clone()));
            }
            self.events.push(Event::SessionsChanged);
        }
        self.events.extend(notices.into_iter().flatten());
        if self.connected() {
            self.stats.running = true;
            self.stats.pid = self.daemon.pid.or(self.stats.pid);
            if let Some(start) = self.daemon.started_at {
                self.stats.uptime_secs = Some(((self.now_ms / 1_000) as u64).saturating_sub(start));
            }
            self.stats.cpu_percent = Some(CPU_PATTERN[(self.ticks % 4) as usize]);
            self.events.push(Event::DaemonStats(self.stats.clone()));
        }
    }

    fn tick_cold(&mut self) {
        if self.cold_left == 0 {
            return;
        }
        self.cold_left -= 1;
        if self.cold_left == 0 {
            self.ready = self.active.clone();
            self.events.push(Event::WorktreesChanged);
            self.events.push(Event::SessionsChanged);
        }
    }

    /// Walk a restart through its phases. `Some` (with the resume notices to emit after
    /// the sessions change) when sessions came back this tick.
    fn tick_recovery(&mut self) -> Option<Vec<Event>> {
        match self.recovery.phase {
            RecoveryPhase::Down => {
                if self.recovery_starved {
                    self.recovery.phase = RecoveryPhase::AwaitHeadroom;
                    self.recovery.reason = Some("Waiting for memory headroom".into());
                    self.recovery.can_resume_now = true;
                } else {
                    self.recovery.phase = RecoveryPhase::Restarting;
                }
                self.recovery.seq += 1;
                self.events
                    .push(Event::DaemonRecovery(self.recovery.clone()));
                None
            }
            RecoveryPhase::Restarting => {
                self.start_server();
                self.recovery.phase = RecoveryPhase::Resuming;
                for item in &mut self.recovery.queue {
                    item.state = RecoveryItemState::Resuming;
                }
                self.recovery.seq += 1;
                self.events
                    .push(Event::DaemonRecovery(self.recovery.clone()));
                None
            }
            RecoveryPhase::Resuming => Some(self.resume_queue()),
            _ => None,
        }
    }

    /// The server comes (back) up with a new pid.
    fn start_server(&mut self) {
        let pid = self.take_pid();
        self.daemon.state = DaemonState::Connected;
        self.daemon.pid = Some(pid as u32);
        self.daemon.started_at = Some((self.now_ms / 1_000) as u64);
        self.daemon.reason = None;
        self.daemon.restartable = false;
        self.stats.running = true;
        self.stats.pid = Some(pid as u32);
        self.crashed = false;
        self.events.push(Event::DaemonStatus(self.daemon.clone()));
    }

    /// Resume the queue's sessions: after a focus, only the ones resuming (the rest keep
    /// waiting in the phase the focus interrupted); otherwise all of them. The resume
    /// notices to emit.
    fn resume_queue(&mut self) -> Vec<Event> {
        if self.crashed {
            self.start_server();
        }
        let focus_return = self.focus_return.take();
        let (run, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.recovery.queue)
            .into_iter()
            .partition(|q| focus_return.is_none() || q.state == RecoveryItemState::Resuming);
        let now = self.now_utc();
        let mut notices = Vec::new();
        for item in &run {
            let key = (item.project.clone(), item.worktree.clone());
            let fresh = self.recovery_fresh.remove(&key);
            let pid = self.take_pid();
            let Ok(i) = self.idx_by_resolved(&item.project) else {
                self.recovery.failed += 1;
                continue;
            };
            let p = &mut self.projects[i];
            match p.sessions.iter_mut().find(|s| s.worktree == item.worktree) {
                Some(s) => {
                    s.state = SessionState::Idle;
                    s.pid = Some(pid);
                    s.agent = Some(AgentPresence::Starting);
                    s.last_heartbeat.clone_from(&now);
                }
                None => {
                    self.recovery.failed += 1;
                    continue;
                }
            }
            self.bump_gen(&item.project, &item.worktree);
            notices.extend(self.converse(&item.project, &item.worktree, fresh));
            self.recovery.resumed += 1;
            self.recovery.settled.push(RecoverySessionRef {
                project: item.project.clone(),
                worktree: item.worktree.clone(),
            });
        }
        self.recovery.queue = rest;
        match focus_return {
            Some((phase, can_resume_now)) if !self.recovery.queue.is_empty() => {
                self.recovery.phase = phase;
                self.recovery.can_resume_now = can_resume_now;
            }
            _ => {
                self.recovery.phase = RecoveryPhase::Healthy;
                self.recovery.reason = None;
                self.recovery.generation += 1;
                self.recovery.can_resume_now = false;
                self.recovery_starved = false;
                self.recovery_fresh.clear();
            }
        }
        self.recovery.seq += 1;
        self.events
            .push(Event::DaemonRecovery(self.recovery.clone()));
        let before = self.health.len();
        self.health
            .retain(|f| !(f.project.is_empty() && f.check_id == "herdr_down"));
        if self.health.len() != before {
            self.events.push(Event::HealthChanged(self.health.clone()));
        }
        notices
    }

    fn tick_builds(&mut self) {
        for p in &mut self.projects {
            let resolved = p.resolved().to_string();
            for a in &mut p.activity {
                let key = activity_key(&resolved, &a.worktree);
                if self.finished_builds.remove(&key) {
                    a.build = None;
                    continue;
                }
                let Some(b) = a.build.as_mut() else { continue };
                if b.state != BuildState::Running {
                    continue;
                }
                if b.total == 0 {
                    b.done += 1;
                    continue;
                }
                let step = (b.total / 8).max(1);
                b.done = (b.done + step).min(b.total);
                b.percent = (u64::from(b.done) * 100 / u64::from(b.total)) as u8;
                let left_ticks = (b.total - b.done).div_ceil(step);
                b.eta_secs = Some(left_ticks * TICK_MS as u32 / 1_000);
                if b.done == b.total {
                    b.state = BuildState::Succeeded;
                    b.eta_secs = None;
                    self.finished_builds.insert(key);
                }
            }
        }
    }

    /// Finish busy turns and wake an idle session now and then; true when any session
    /// row changed.
    fn tick_sessions(&mut self) -> bool {
        let now = self.now_utc();
        let wake = self.ticks.is_multiple_of(WAKE_EVERY);
        let mut changed = false;
        for p in &mut self.projects {
            let available: BTreeSet<String> = p
                .worktrees
                .iter()
                .filter(|w| w.status == WorktreeStatus::Available && !w.terminated)
                .map(|w| w.name.clone())
                .collect();
            for s in &mut p.sessions {
                if s.state != SessionState::Busy {
                    continue;
                }
                let left = p
                    .busy_for
                    .entry(s.worktree.clone())
                    .or_insert(DEFAULT_BUSY_TICKS);
                *left = left.saturating_sub(1);
                let act = p.activity.iter_mut().find(|a| a.worktree == s.worktree);
                if *left == 0 {
                    p.busy_for.remove(&s.worktree);
                    agent_moved(s, SessionState::Idle);
                    s.last_heartbeat.clone_from(&now);
                    if let Some(a) = act {
                        a.working = a
                            .build
                            .as_ref()
                            .is_some_and(|b| b.state == BuildState::Running);
                    }
                    changed = true;
                } else if let Some(wf) = act.and_then(|a| a.workflow.as_mut()) {
                    if let (Some(done), Some(total)) = (wf.done, wf.total) {
                        if done < total {
                            wf.done = Some(done + 1);
                        }
                    }
                }
            }
            if !wake {
                continue;
            }
            let pick = p
                .sessions
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    s.state == SessionState::Idle
                        && s.driven_by.is_none()
                        && available.contains(&s.worktree)
                })
                .min_by(|(_, a), (_, b)| {
                    (&a.last_heartbeat, &a.worktree).cmp(&(&b.last_heartbeat, &b.worktree))
                })
                .map(|(i, _)| i);
            if let Some(i) = pick {
                let s = &mut p.sessions[i];
                agent_moved(s, SessionState::Busy);
                s.last_heartbeat.clone_from(&now);
                p.busy_for.insert(s.worktree.clone(), DEFAULT_BUSY_TICKS);
                if let Some(a) = p.activity.iter_mut().find(|a| a.worktree == s.worktree) {
                    a.working = true;
                }
                changed = true;
            }
        }
        changed
    }
}

// ── Banners and overlays ─────────────────────────────────────────────────────

impl State {
    fn update_snapshot(&self) -> UpdateSnapshot {
        UpdateSnapshot {
            status: self.update_status.clone(),
            phase: self.update_phase,
            progress: self.update_progress,
            current_version: MOCK_CURRENT_VERSION.to_string(),
        }
    }

    fn emit_status(&mut self, manual: bool) {
        self.update_events
            .push(UpdateEvent::Status(UpdateStatusEvent {
                status: self.update_status.clone(),
                manual,
            }));
    }

    fn emit_progress(&mut self) {
        let event = UpdateProgressEvent::of(self.update_phase, self.update_progress);
        self.update_events.push(UpdateEvent::Progress(event));
    }

    fn set_download(&mut self, phase: UpdatePhase, downloaded: u64) {
        self.update_phase = phase;
        self.update_progress = Some(UpdateProgress {
            downloaded,
            total: Some(DOWNLOAD_TOTAL),
        });
        self.emit_progress();
    }

    /// Start a download: true when it started, false for the no-op in `Ready`.
    fn download_start(&mut self) -> BackendResult<bool> {
        match self.update_phase {
            UpdatePhase::Idle if !matches!(self.update_status, UpdateStatus::Available { .. }) => {
                Err(BackendError::Invalid(NO_UPDATE_AVAILABLE.into()))
            }
            UpdatePhase::Idle => {
                self.set_download(UpdatePhase::Downloading, 0);
                Ok(true)
            }
            UpdatePhase::Downloading => Err(BackendError::Invalid(
                "The update is already downloading.".into(),
            )),
            UpdatePhase::Ready => Ok(false),
            UpdatePhase::Applying => Err(BackendError::Invalid(
                "The update is already being applied.".into(),
            )),
        }
    }

    /// One download step: `k` of [`DOWNLOAD_STEPS`] downloaded.
    fn download_step(&mut self, k: u64) {
        if self.update_phase == UpdatePhase::Downloading {
            self.set_download(
                UpdatePhase::Downloading,
                k * DOWNLOAD_TOTAL / DOWNLOAD_STEPS,
            );
        }
    }

    fn download_done(&mut self) {
        if self.update_phase == UpdatePhase::Downloading {
            self.set_download(UpdatePhase::Ready, DOWNLOAD_TOTAL);
        }
    }

    fn apply_update(&mut self) -> BackendResult<()> {
        match self.update_phase {
            UpdatePhase::Idle => Err(BackendError::Invalid(
                "The update hasn't been downloaded yet.".into(),
            )),
            UpdatePhase::Downloading => Err(BackendError::Invalid(
                "The update is still downloading.".into(),
            )),
            UpdatePhase::Ready => {
                self.update_phase = UpdatePhase::Applying;
                self.update_progress.get_or_insert(UpdateProgress {
                    downloaded: DOWNLOAD_TOTAL,
                    total: Some(DOWNLOAD_TOTAL),
                });
                self.emit_progress();
                Ok(())
            }
            UpdatePhase::Applying => Err(BackendError::Invalid(
                "The update is already being applied.".into(),
            )),
        }
    }

    fn emit_agent(&mut self) {
        self.events
            .push(Event::AgentUpdatesStatus(self.agent.clone()));
    }

    /// Save `version` as `cli`'s skipped release, whatever its state, then hide the banner
    /// row it matches.
    fn skip_agent(&mut self, cli: CliKind, version: &str) -> AgentUpdatesSnapshot {
        self.agent_skipped.set(cli, Some(version.to_string()));
        if let Some(e) = self.agent.agents.get_mut(&cli) {
            if let AgentUpdateState::Available { latest, .. } = &e.state {
                if latest == version {
                    e.state = AgentUpdateState::Skipped {
                        latest: latest.clone(),
                    };
                }
            }
        }
        self.emit_agent();
        self.agent.clone()
    }

    /// The sessions to restart for `cli`: those stopped for its update (taken off the
    /// list), then its live sessions in every project, without duplicates. Tells the
    /// panes through `AgentUpdateRestart`.
    fn restart_agent(&mut self, cli: CliKind) -> Vec<UpdateSession> {
        let (mine, others): (Vec<StoppedSession>, Vec<StoppedSession>) =
            std::mem::take(&mut self.agent.stopped)
                .into_iter()
                .partition(|s| s.cli == cli);
        self.agent.stopped = others;
        let had_stopped = !mine.is_empty();
        let mut keys: Vec<UpdateSession> = mine.into_iter().map(|s| s.session).collect();
        for key in self.live_sessions_of(cli) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        if had_stopped {
            self.emit_agent();
        }
        self.events
            .push(Event::AgentUpdateRestart(AgentSessionsEvent {
                cli,
                keys: keys.clone(),
            }));
        keys
    }

    /// The live sessions running `cli`, across projects.
    fn live_sessions_of(&self, cli: CliKind) -> Vec<UpdateSession> {
        let mut keys = Vec::new();
        for p in &self.projects {
            for s in &p.sessions {
                let runs_cli = p
                    .worktrees
                    .iter()
                    .find(|w| w.name == s.worktree)
                    .is_some_and(|w| w.cli == cli);
                if s.state != SessionState::Offline && runs_cli {
                    keys.push(UpdateSession {
                        project: p.resolved().to_string(),
                        worktree: s.worktree.clone(),
                    });
                }
            }
        }
        keys
    }

    /// Start `cli`'s update in the update pane: refused unless an update with a command is
    /// available. The outcome comes later (`finish_agent_run`).
    fn run_agent(&mut self, cli: CliKind) -> BackendResult<RunPlan> {
        let command = match self.agent.agents.get(&cli).map(|e| &e.state) {
            Some(AgentUpdateState::Available {
                command: Some(c), ..
            }) => c.clone(),
            _ => {
                return Err(BackendError::Invalid(format!(
                    "Keitora can't update {} here; run the suggested command in your own terminal",
                    cli_title(cli)
                )))
            }
        };
        self.agent.running = Some(cli);
        self.emit_agent();
        Ok(RunPlan {
            command,
            cwd: self.home_dir.clone().unwrap_or_default(),
        })
    }

    /// Close the update pane: the run, if any, ends.
    fn close_agent_run(&mut self) {
        if self.agent.running.take().is_some() {
            self.emit_agent();
        }
    }

    /// Stop `cli`'s live sessions for its update: `AgentUpdateStop` first, then each is
    /// remembered as stopped and goes offline.
    fn stop_agent(&mut self, cli: CliKind) -> Vec<UpdateSession> {
        let keys = self.live_sessions_of(cli);
        self.events.push(Event::AgentUpdateStop(AgentSessionsEvent {
            cli,
            keys: keys.clone(),
        }));
        for key in &keys {
            let stopped = StoppedSession {
                session: key.clone(),
                cli,
            };
            if !self.agent.stopped.contains(&stopped) {
                self.agent.stopped.push(stopped);
            }
            if let Some(p) = self
                .projects
                .iter_mut()
                .find(|p| p.resolved() == key.project)
            {
                if let Some(s) = p.sessions.iter_mut().find(|s| s.worktree == key.worktree) {
                    s.state = SessionState::Offline;
                }
            }
        }
        if !keys.is_empty() {
            self.recount_sessions();
            self.events.push(Event::SessionsChanged);
            self.emit_agent();
        }
        keys
    }

    fn resume_now(&mut self) {
        if self.recovery.queue.is_empty() {
            // Nothing waits, but a waiting phase offered the button: the episode ends.
            if self.recovery.can_resume_now {
                self.recovery = DaemonRecovery {
                    resumed: self.recovery.resumed,
                    failed: self.recovery.failed,
                    total: self.recovery.total,
                    generation: self.recovery.generation,
                    seq: self.recovery.seq + 1,
                    ..DaemonRecovery::healthy()
                };
                self.events
                    .push(Event::DaemonRecovery(self.recovery.clone()));
            }
            return;
        }
        for item in &mut self.recovery.queue {
            if matches!(
                item.state,
                RecoveryItemState::Queued | RecoveryItemState::Suspended
            ) {
                item.state = RecoveryItemState::Resuming;
            }
        }
        self.recovery.phase = RecoveryPhase::Resuming;
        self.recovery.can_resume_now = false;
        self.focus_return = None;
        self.recovery.seq += 1;
        self.events
            .push(Event::DaemonRecovery(self.recovery.clone()));
    }

    /// The server exits under its sessions: they are queued and recovery starts `Down`.
    fn crash_server(&mut self, starved: bool) {
        if self.recovery.phase == RecoveryPhase::Healthy {
            // A new episode counts its own sessions.
            self.recovery.queue.clear();
            self.recovery.settled.clear();
            self.recovery.resumed = 0;
            self.recovery.failed = 0;
        }
        self.stop_server_for_recovery();
        self.recovery.phase = RecoveryPhase::Down;
        self.recovery.reason = Some("herdr server exited".into());
        self.recovery.reason_code = None;
        self.recovery.can_resume_now = false;
        self.recovery.seq += 1;
        self.recovery_starved = starved;
        self.crashed = true;
        self.focus_return = None;
        self.recovery_fresh.clear();
        self.events.push(Event::DaemonStatus(self.daemon.clone()));
        self.events
            .push(Event::DaemonRecovery(self.recovery.clone()));
        self.events.push(Event::SessionsChanged);
    }

    /// Resume one queued session ahead of the rest (as a new conversation when `fresh`).
    /// False when recovery holds no entry for it that is not already resuming.
    fn recovery_focus(&mut self, resolved: &str, worktree: &str, fresh: bool) -> bool {
        let Some(at) = self.recovery.queue.iter().position(|q| {
            q.project == resolved
                && q.worktree == worktree
                && q.state != RecoveryItemState::Resuming
        }) else {
            return false;
        };
        let mut item = self.recovery.queue.remove(at);
        item.state = RecoveryItemState::Resuming;
        self.recovery.queue.insert(0, item);
        if fresh {
            self.recovery_fresh
                .insert((resolved.to_string(), worktree.to_string()));
        }
        if self.recovery.phase != RecoveryPhase::Resuming {
            self.focus_return = Some((self.recovery.phase, self.recovery.can_resume_now));
        }
        self.recovery.phase = RecoveryPhase::Resuming;
        self.recovery.can_resume_now = false;
        self.recovery.seq += 1;
        self.events
            .push(Event::DaemonRecovery(self.recovery.clone()));
        true
    }

    /// A perf lease taken: the first starts sampling.
    fn perf_watch(&mut self) {
        self.perf.holders += 1;
        if !self.perf.active {
            self.perf.active = true;
            self.perf.next_sample = self.script_steps + PERF_FIRST_SAMPLE_STEPS;
            self.perf.rng = PERF_SEED;
            self.wake = true;
        }
    }

    /// Register a transfer or switch of `worktree` in the project resolved as `project`;
    /// refused while one is in flight for it, and after one persisted until it settles. A
    /// dropped reply is noticed at its next step.
    fn begin_transfer(
        &mut self,
        project: &str,
        worktree: &str,
        to: CliKind,
        mode: TransferMode,
    ) -> BackendResult<futures::channel::oneshot::Receiver<BackendResult<TransferOutcome>>> {
        let key = transfer_key(project, worktree);
        // A transfer nobody waits for (a hung one the driver no longer steps) goes now.
        if self
            .transfers
            .get(&key)
            .is_some_and(|t| t.reply.is_canceled())
        {
            self.transfers.remove(&key);
        }
        if self.transfers.contains_key(&key) || self.marked.contains(&key) {
            return Err(BackendError::Failed(seam::TRANSFER_IN_PROGRESS.into()));
        }
        let from = self
            .projects
            .iter()
            .find(|p| p.resolved() == project)
            .and_then(|p| p.worktrees.iter().find(|w| w.name == worktree))
            .map(|w| w.cli)
            .ok_or_else(|| BackendError::NotFound(format!("{project}/{worktree}")))?;
        let script = self
            .next_script
            .take()
            .unwrap_or_else(|| TransferScript::default_for(mode, from, to));
        let wait = script.steps.first().map_or(script.end_wait, |(w, _, _)| *w);
        let (reply, rx) = futures::channel::oneshot::channel();
        self.transfers.insert(
            key,
            MockTransfer {
                project: project.to_string(),
                worktree: worktree.to_string(),
                to,
                script,
                at: 0,
                wait,
                steps: 0,
                cancelling: false,
                persisted: false,
                reply,
            },
        );
        self.wake = true;
        Ok(rx)
    }

    /// One step of every transfer: an event when its wait runs out, then its end.
    fn step_transfers(&mut self) {
        let keys: Vec<String> = self.transfers.keys().cloned().collect();
        for key in keys {
            let Some(t) = self.transfers.get_mut(&key) else {
                continue;
            };
            if t.reply.is_canceled() {
                self.transfers.remove(&key);
                continue;
            }
            if !t.stepping() {
                continue;
            }
            t.steps += 1;
            if t.cancelling {
                let t = self.transfers.remove(&key).unwrap();
                let _ = t.reply.send(Ok(TransferOutcome::Cancelled));
                continue;
            }
            t.wait = t.wait.saturating_sub(1);
            if t.wait > 0 {
                continue;
            }
            if let Some((_, phase, message)) = t.script.steps.get(t.at).cloned() {
                t.at += 1;
                t.persisted |= phase == TransferPhase::Persisting;
                t.wait = t
                    .script
                    .steps
                    .get(t.at)
                    .map_or(t.script.end_wait, |(w, _, _)| *w);
                let progress = TransferProgress {
                    project: t.project.clone(),
                    worktree: t.worktree.clone(),
                    phase,
                    message,
                    elapsed_ms: u64::from(t.steps) * SCRIPT_STEP.as_millis() as u64,
                    deadline_ms: MOCK_TRANSFER_DEADLINE_MS,
                };
                self.events.push(Event::TransferProgress(progress));
                continue;
            }
            let Some(end) = t.script.end.clone() else {
                continue;
            };
            let t = self.transfers.remove(&key).unwrap();
            if matches!(
                end,
                Ok(TransferOutcome::Imported { .. }
                    | TransferOutcome::Fresh { .. }
                    | TransferOutcome::Done
                    | TransferOutcome::Switched { .. })
            ) {
                self.persist_cli(&t.project, &t.worktree, t.to);
                self.marked.insert(key.clone());
            }
            if t.to == CliKind::Claude && matches!(end, Ok(TransferOutcome::Done)) {
                self.handoffs.insert(key.clone());
            }
            let _ = t.reply.send(end.map_err(BackendError::Failed));
        }
    }

    /// The worktree now runs `cli`: its record and its activity row say so.
    fn persist_cli(&mut self, project: &str, worktree: &str, cli: CliKind) {
        let Some(p) = self.projects.iter_mut().find(|p| p.resolved() == project) else {
            return;
        };
        if let Some(w) = p.worktrees.iter_mut().find(|w| w.name == worktree) {
            w.cli = cli;
        }
        if let Some(a) = p.activity.iter_mut().find(|a| a.worktree == worktree) {
            a.cli = cli.as_str().to_string();
        }
        self.events.push(Event::WorktreesChanged);
    }

    /// What a transfer preview of `worktree` answers: the scripted answer when one is set,
    /// else the main transcript every world holds, for a worktree that runs Claude.
    fn transfer_preview(&self, project: &str, worktree: &str) -> BackendResult<TransferPreview> {
        let p = &self.projects[self.idx_by_resolved(project)?];
        let w = p
            .worktrees
            .iter()
            .find(|w| w.name == worktree)
            .ok_or_else(|| BackendError::NotFound(format!("worktree {worktree}")))?;
        if let Some(scripted) = &self.transfer_preview {
            return scripted.clone();
        }
        if w.cli != CliKind::Claude {
            return Err(BackendError::Invalid(format!(
                "a transfer preview needs a Claude session; this worktree runs {}",
                cli_title(w.cli)
            )));
        }
        Ok(default_preview())
    }

    /// Ask an import to stop: only a Claude to Codex import that has not persisted. Tells
    /// nothing: the import's own end says how it went.
    fn cancel_transfer(&mut self, project: &str, worktree: &str) {
        let key = transfer_key(project, worktree);
        let Some(t) = self.transfers.get_mut(&key) else {
            return;
        };
        if t.to != CliKind::Codex || t.persisted || t.cancelling {
            return;
        }
        t.cancelling = true;
        self.wake = true;
    }

    /// The app is done with a transfer's restart: the worktree takes a new one again.
    fn settle_transfer(&mut self, project: &str, worktree: &str) {
        self.marked.remove(&transfer_key(project, worktree));
    }

    /// Type the pending handoff of `worktree`, once: `true` only after a Codex to Claude
    /// handoff that wasn't typed yet.
    fn inject_handoff(&mut self, project: &str, worktree: &str) -> bool {
        let typed = self.handoffs.remove(&transfer_key(project, worktree));
        self.handoffs_typed += u32::from(typed);
        typed
    }

    /// Stop sampling: inactive, nothing cached, no lease.
    fn perf_stop(&mut self) {
        self.perf = PerfSampler::default();
    }

    /// A perf lease dropped: the last stops sampling at once and forgets the snapshot.
    fn perf_release(&mut self) {
        self.perf.holders = self.perf.holders.saturating_sub(1);
        if self.perf.holders == 0 {
            self.perf_stop();
        }
    }

    fn scripts_active(&self) -> bool {
        self.perf.active || self.transfers.values().any(MockTransfer::stepping)
    }

    /// One script step: every transfer moves on, and a perf sample falls due.
    fn step_script(&mut self) {
        self.script_steps += 1;
        self.step_transfers();
        if !self.perf.active {
            return;
        }
        if self.script_steps >= self.perf.next_sample {
            self.perf_sample();
            self.perf.next_sample += PERF_SAMPLE_STEPS;
        }
    }

    /// Take one sample of every live session, the projects, Keitora, herdr and Other.
    fn perf_sample(&mut self) {
        let mut rng = XorShift32(self.perf.rng);
        let mut pid = PERF_FIRST_PID;
        let mut rows = Vec::new();
        let mut first_project = true;
        for p in &self.projects {
            let resolved = p.resolved().to_string();
            let live: Vec<&str> = p
                .sessions
                .iter()
                .filter(|s| s.state != SessionState::Offline)
                .map(|s| s.worktree.as_str())
                .collect();
            if live.is_empty() {
                continue;
            }
            let mut worktrees = Vec::new();
            for (i, w) in live.iter().enumerate() {
                let cpu = 0.5 + (rng.next() % 40) as f32 / 2.0;
                let mem = (80 + u64::from(rng.next() % 320)) * MIB;
                let (read, write) = (rng.rate(), rng.rate());
                let names: Vec<&str> = (0..2 + i % 3)
                    .map(|k| PERF_PROC_NAMES[k % PERF_PROC_NAMES.len()])
                    .collect();
                let mut procs = split_procs(&mut rng, &names, (cpu, mem, read, write), &mut pid);
                if first_project && i == 0 {
                    if let Some(second) = procs.get_mut(1) {
                        second.inferred = true;
                    }
                }
                worktrees.push(PerfRow {
                    key: format!("worktree:{resolved}/{w}"),
                    kind: PerfRowKind::Worktree,
                    project: Some(resolved.clone()),
                    worktree: Some((*w).to_string()),
                    resolving: first_project && i == live.len() - 1,
                    cpu_percent: cpu,
                    mem_bytes: mem,
                    disk_read_bps: read,
                    disk_write_bps: write,
                    proc_count: procs.len() as u32,
                    inferred_count: procs.iter().filter(|p| p.inferred).count() as u32,
                    history: PerfHistory::default(),
                    top_procs: procs,
                });
            }
            rows.push(PerfRow {
                key: format!("project:{resolved}"),
                kind: PerfRowKind::Project,
                project: Some(resolved.clone()),
                worktree: None,
                resolving: false,
                cpu_percent: worktrees.iter().map(|r| r.cpu_percent).sum(),
                mem_bytes: worktrees.iter().map(|r| r.mem_bytes).sum(),
                disk_read_bps: worktrees.iter().map(|r| r.disk_read_bps).sum(),
                disk_write_bps: worktrees.iter().map(|r| r.disk_write_bps).sum(),
                proc_count: worktrees.iter().map(|r| r.proc_count).sum(),
                inferred_count: worktrees.iter().map(|r| r.inferred_count).sum(),
                history: PerfHistory::default(),
                top_procs: Vec::new(),
            });
            rows.extend(worktrees);
            first_project = false;
        }
        let cpu = 1.0 + (rng.next() % 31) as f32 / 10.0;
        let mem = (112 + u64::from(rng.next() % 17)) * MIB;
        rows.push(system_row(
            PerfRowKind::Keitora,
            cpu,
            mem,
            (0, 0),
            Vec::new(),
        ));
        let cpu = 0.5 + (rng.next() % 16) as f32 / 10.0;
        let mem = (56 + u64::from(rng.next() % 9)) * MIB;
        rows.push(system_row(PerfRowKind::Herdr, cpu, mem, (0, 0), Vec::new()));
        let cpu = 5.0 + (rng.next() % 201) as f32 / 10.0;
        let mem = 2 * GIB - 64 * MIB + u64::from(rng.next() % 129) * MIB;
        let io = (rng.rate(), rng.rate());
        let procs = split_procs(
            &mut rng,
            &PERF_OTHER_PROCS,
            (cpu, mem, io.0, io.1),
            &mut pid,
        );
        rows.push(system_row(PerfRowKind::Other, cpu, mem, io, procs));

        for row in &mut rows {
            let h = self.perf.histories.entry(row.key.clone()).or_default();
            h.cpu.push(row.cpu_percent);
            h.mem.push(row.mem_bytes);
            let over = h.cpu.len().saturating_sub(HISTORY_LEN);
            h.cpu.drain(..over);
            h.mem.drain(..over);
            row.history = h.clone();
        }
        let measured = || rows.iter().filter(|r| r.kind != PerfRowKind::Project);
        let machine = PerfMachine {
            cpu_percent: measured().map(|r| r.cpu_percent).sum::<f32>() + 3.0,
            mem_used: 12 * GIB + measured().map(|r| r.mem_bytes).sum::<u64>(),
            mem_total: 32 * GIB,
            disk_read_bps: measured().map(|r| r.disk_read_bps).sum(),
            disk_write_bps: measured().map(|r| r.disk_write_bps).sum(),
        };
        self.perf.rng = rng.0;
        self.perf.latest = Some(PerfSnapshot {
            at_ms: self.now_ms.max(0) as u64,
            machine,
            rows,
        });
        self.events.push(Event::PerfSnapshot);
    }
}

/// A session's agent moved it to `state` (a turn, a prompt, a hook write): a launched
/// lane's agent has spoken, so it is no longer starting. A hook's `offline` leaves it
/// starting (the real backend reads `offline` on a live lane as starting too, though it
/// shows idle where this shows offline). A lane the mock never launched keeps whatever
/// presence it had.
fn agent_moved(s: &mut WorktreeSession, state: SessionState) {
    s.state = state;
    if state != SessionState::Offline && s.agent == Some(AgentPresence::Starting) {
        s.agent = Some(AgentPresence::Present);
    }
}

/// A pinned system row (Keitora, herdr, Other); its key is its kind's wire name.
fn system_row(
    kind: PerfRowKind,
    cpu: f32,
    mem: u64,
    (read, write): (u64, u64),
    procs: Vec<PerfProc>,
) -> PerfRow {
    let key = match kind {
        PerfRowKind::Keitora => "keitora",
        PerfRowKind::Herdr => "herdr",
        _ => "other",
    };
    PerfRow {
        key: key.to_string(),
        kind,
        project: None,
        worktree: None,
        resolving: false,
        cpu_percent: cpu,
        mem_bytes: mem,
        disk_read_bps: read,
        disk_write_bps: write,
        proc_count: procs.len() as u32,
        inferred_count: 0,
        history: PerfHistory::default(),
        top_procs: procs,
    }
}

/// A read's test knobs: hold its answers until released, fail the next ones, count them.
#[derive(Default)]
struct ReadKnobs {
    holding: bool,
    held: Vec<futures::channel::oneshot::Sender<()>>,
    fail: u32,
    reads: u32,
}

impl ReadKnobs {
    /// Count a read: whether it fails, and the receiver that delivers it when held.
    fn begin(&mut self) -> (bool, Option<futures::channel::oneshot::Receiver<()>>) {
        self.reads += 1;
        let fail = self.fail > 0;
        self.fail = self.fail.saturating_sub(1);
        if !self.holding {
            return (fail, None);
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        self.held.push(tx);
        (fail, Some(rx))
    }
}

struct Inner {
    state: Mutex<State>,
    timer: Arc<dyn Timer>,
    subscribers: Mutex<Vec<UnboundedSender<Event>>>,
    update_subscribers: Subscribers<UpdateEvent>,
    /// The script drivers' wake channels.
    wakers: Mutex<Vec<UnboundedSender<()>>>,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        locks::lock(&self.state)
    }

    fn emit(&self, events: Vec<Event>) {
        if events.is_empty() {
            return;
        }
        let mut subs = locks::lock(&self.subscribers);
        subs.retain(|tx| events.iter().all(|e| tx.unbounded_send(e.clone()).is_ok()));
    }

    /// Run `f` on the state, then publish whatever events it queued, and wake the script
    /// driver when a script became active.
    fn mutate<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let (out, events, update_events, wake) = {
            let mut st = self.lock();
            let out = f(&mut st);
            (
                out,
                std::mem::take(&mut st.events),
                std::mem::take(&mut st.update_events),
                std::mem::take(&mut st.wake),
            )
        };
        self.emit(events);
        self.update_subscribers.emit(&update_events);
        if wake {
            let mut wakers = locks::lock(&self.wakers);
            wakers.retain(|tx| tx.unbounded_send(()).is_ok());
        }
        out
    }
}

/// The Demo world. Cheap to clone; clones share one world.
#[derive(Clone)]
pub struct Demo {
    inner: Arc<Inner>,
}

impl Demo {
    /// A mock starting from `scenario`, waiting on `timer` for delays.
    pub fn new(scenario: Scenario, timer: Arc<dyn Timer>) -> Self {
        Demo {
            inner: Arc::new(Inner {
                state: Mutex::new(State::new(scenario)),
                timer,
                subscribers: Mutex::new(Vec::new()),
                update_subscribers: Subscribers::default(),
                wakers: Mutex::new(Vec::new()),
            }),
        }
    }

    /// A mock starting from a named scenario; `None` for an unknown name.
    pub fn named(name: &str, timer: Arc<dyn Timer>) -> Option<Self> {
        Scenario::named(name).map(|s| Demo::new(s, timer))
    }

    /// Move the world one step (and the mock clock by `TICK_MS`).
    pub fn tick(&self) {
        self.inner.mutate(State::tick);
    }

    /// A future that ticks every `period` on `timer` until the backend is dropped. The app
    /// spawns it on its executor.
    pub fn ticker(&self, timer: Arc<dyn Timer>, period: Duration) -> BoxFuture<'static, ()> {
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        async move {
            loop {
                timer.after(period).await;
                match weak.upgrade() {
                    Some(inner) => inner.mutate(State::tick),
                    None => break,
                }
            }
        }
        .boxed()
    }

    /// Offer a legacy `task-config.json` to import (`detect_legacy`), or none. An import
    /// registers the placeholder project at `folders::LEGACY_PROJ`.
    pub fn set_legacy(&self, path: Option<&str>) {
        self.inner.lock().legacy = path.map(str::to_string);
    }

    /// Hold every `task_get` from now on: each is answered from the state at the call but
    /// delivered only on [`release_task_gets`](Self::release_task_gets), in call order.
    pub fn hold_task_gets(&self) {
        self.inner.lock().task_gets.holding = true;
    }

    /// Deliver the held `task_get`s and stop holding them.
    pub fn release_task_gets(&self) {
        let held = {
            let mut st = self.inner.lock();
            st.task_gets.holding = false;
            std::mem::take(&mut st.task_gets.held)
        };
        for tx in held {
            let _ = tx.send(());
        }
    }

    /// Make the next `task_get` fail.
    pub fn fail_next_task_get(&self) {
        self.inner.lock().task_gets.fail += 1;
    }

    /// How many `task_get`s were made.
    pub fn task_gets(&self) -> u32 {
        self.inner.lock().task_gets.reads
    }

    /// Hold every later `get_settings` (each is delivered on
    /// [`release_settings_reads`](Self::release_settings_reads), in call order).
    pub fn hold_settings_reads(&self) {
        self.inner.lock().settings_reads.holding = true;
    }

    /// Deliver the held `get_settings` reads and stop holding.
    pub fn release_settings_reads(&self) {
        let held = {
            let mut st = self.inner.lock();
            st.settings_reads.holding = false;
            std::mem::take(&mut st.settings_reads.held)
        };
        for tx in held {
            let _ = tx.send(());
        }
    }

    /// Make the next `get_settings` fail.
    pub fn fail_next_settings_read(&self) {
        self.inner.lock().settings_reads.fail += 1;
    }

    /// How many `get_settings` reads were made.
    pub fn settings_reads(&self) -> u32 {
        self.inner.lock().settings_reads.reads
    }

    /// Hold every later `worktree_activity` read: each is answered from the state at the
    /// call but delivered only on [`release_activity_reads`](Self::release_activity_reads),
    /// in call order.
    pub fn hold_activity_reads(&self) {
        self.inner.lock().activity_reads.holding = true;
    }

    /// Deliver the held `worktree_activity` reads and stop holding.
    pub fn release_activity_reads(&self) {
        let held = {
            let mut st = self.inner.lock();
            st.activity_reads.holding = false;
            std::mem::take(&mut st.activity_reads.held)
        };
        for tx in held {
            let _ = tx.send(());
        }
    }

    /// Make the next `worktree_activity` read fail.
    pub fn fail_next_activity_read(&self) {
        self.inner.lock().activity_reads.fail += 1;
    }

    /// How many `worktree_activity` reads were made.
    pub fn activity_reads(&self) -> u32 {
        self.inner.lock().activity_reads.reads
    }

    /// Announce that a worktree's workflow selection changed, as the real backend does
    /// when a background discovery finds a different `WORKFLOW_STATE.json`.
    pub fn announce_activity_changed(&self) {
        self.inner.emit(vec![Event::ActivityChanged]);
    }

    /// Make the next `kind` call fail (stackable: each call arms one more failure).
    pub fn fail_next(&self, kind: ActionKind) {
        *self.inner.lock().fail_next.entry(kind).or_insert(0) += 1;
    }

    /// Make the next `kind` call answer `error` without touching state (stackable: each
    /// call queues one more answer). For the error kinds `fail_next` doesn't play, such as
    /// a retryable `Unavailable`.
    pub fn refuse_next(&self, kind: ActionKind, error: BackendError) {
        self.inner
            .lock()
            .refuse_next
            .entry(kind)
            .or_default()
            .push_back(error);
    }

    /// Delay every later `kind` call by `d` before it applies.
    pub fn delay(&self, kind: ActionKind, d: Duration) {
        self.inner.lock().delays.insert(kind, d);
    }

    pub fn clear_delay(&self, kind: ActionKind) {
        self.inner.lock().delays.remove(&kind);
    }

    /// How many ticks a project switch takes before the new project is ready; `0` is
    /// instant.
    pub fn set_cold_ticks(&self, n: u32) {
        self.inner.lock().cold_ticks = n;
    }

    /// Whether the active project's worktrees and sessions are what the reads serve.
    pub fn active_ready(&self) -> bool {
        let st = self.inner.lock();
        st.active.is_some() && st.ready == st.active
    }

    /// Every action called so far, in call order.
    pub fn action_log(&self) -> Vec<LoggedAction> {
        self.inner.lock().log.clone()
    }

    pub fn clear_log(&self) {
        self.inner.lock().log.clear();
    }

    /// The mock clock, epoch ms.
    pub fn now_ms(&self) -> i64 {
        self.inner.lock().now_ms
    }

    pub fn ticks(&self) -> u64 {
        self.inner.lock().ticks
    }

    /// How many times `daemon_status` has been read.
    pub fn daemon_status_reads(&self) -> u64 {
        self.inner.lock().status_reads
    }

    /// How many times `board_snapshot` has been read.
    pub fn board_snapshot_reads(&self) -> u64 {
        self.inner.lock().board_reads
    }

    /// How many times `deps_doctor` has been read.
    pub fn doctor_reads(&self) -> u64 {
        self.inner.lock().doctor_reads
    }

    /// Every prompt a dispatch typed into a session, in order.
    pub fn typed_prompts(&self) -> Vec<TypedPrompt> {
        self.inner.lock().typed.clone()
    }

    /// The board's agent hook: the worktree a task is reserved to claims it, as its
    /// agent would once the dispatched prompt lands (`./keitora task claim`). The task
    /// turns `active` and its `sent ✓` reservation goes. A tick does this by itself
    /// `CLAIM_TICKS` after a fresh inject.
    pub fn agent_claims(&self, task_id: i64) -> Result<(), BackendError> {
        self.inner.mutate(|st| {
            let i = st.board_idx()?;
            st.agent_claim(i, task_id)
        })
    }

    /// Write `worktree`'s session in the project registered as `key` as its agent's hook
    /// would (adding the row if it has none), and send `SessionsChanged`. A worktree the
    /// project doesn't configure is refused: no backend shows its sessions.
    pub fn set_session(
        &self,
        key: &str,
        worktree: &str,
        state: SessionState,
    ) -> Result<(), BackendError> {
        self.inner.mutate(|st| {
            let i = st
                .projects
                .iter()
                .position(|p| p.key == key)
                .ok_or_else(|| BackendError::NotFound(format!("project {key}")))?;
            let p = &mut st.projects[i];
            if !p.worktrees.iter().any(|w| w.name == worktree) {
                return Err(BackendError::Invalid(format!(
                    "{worktree} is not a worktree of {key}"
                )));
            }
            let project = p.resolved().to_string();
            match p.sessions.iter_mut().find(|s| s.worktree == worktree) {
                Some(row) => agent_moved(row, state),
                None => p
                    .sessions
                    .push(WorktreeSession::new(&project, worktree, state)),
            }
            st.events.push(Event::SessionsChanged);
            Ok(())
        })
    }

    /// Rename task `id` of the project registered as `key`, as a `keitora task` run in a
    /// shell would, and send `TasksChanged`.
    pub fn edit_task_title(&self, key: &str, id: i64, title: &str) -> Result<(), BackendError> {
        self.inner.mutate(|st| {
            let i = st
                .projects
                .iter()
                .position(|p| p.key == key)
                .ok_or_else(|| BackendError::NotFound(format!("project {key}")))?;
            st.task(i, id)?;
            st.edit_task(i, id, |t| t.task.title = title.to_string());
            st.tasks_changed(i);
            Ok(())
        })
    }

    // ── Diff knobs ───────────────────────────────────────────────────────────

    /// Change a worktree's files: its change set is re-seeded and its revision moves, and
    /// `WorktreesChanged` goes out (as the real backend's watcher-driven refresh would).
    pub fn touch_diff(&self, key: &str, worktree: &str) {
        self.inner.mutate(|st| {
            let wk = (key.to_string(), worktree.to_string());
            *st.diff.edits.entry(wk.clone()).or_insert(0) += 1;
            st.diff.bump(&wk);
            st.events.push(Event::WorktreesChanged);
        });
    }

    /// Hold every diff read of `kind` from now on: each is computed when called but
    /// delivered only on [`release_diff_reads`](Self::release_diff_reads), in call order.
    pub fn hold_diff_reads(&self, kind: DiffRead) {
        self.inner.lock().diff.holding.insert(kind);
    }

    /// Deliver the held reads of `kind` and stop holding it.
    pub fn release_diff_reads(&self, kind: DiffRead) {
        self.inner.lock().diff.release(kind);
    }

    /// Make the next diff read of `kind` fail.
    pub fn fail_next_diff_read(&self, kind: DiffRead) {
        *self.inner.lock().diff.fail.entry(kind).or_insert(0) += 1;
    }

    /// How many diff reads of `kind` were made.
    pub fn diff_reads(&self, kind: DiffRead) -> u32 {
        self.inner
            .lock()
            .diff
            .reads
            .get(&kind)
            .copied()
            .unwrap_or(0)
    }

    /// Live diff watcher holds on a worktree.
    pub fn diff_watchers(&self, key: &str, worktree: &str) -> u32 {
        let wk = (key.to_string(), worktree.to_string());
        self.inner
            .lock()
            .diff
            .watchers
            .get(&wk)
            .copied()
            .unwrap_or(0)
    }

    /// A diff read: counted, then failed or answered with `f`'s value, which is computed at
    /// call time and delivered at once or, while `kind` is held, on release.
    fn diff_read<T: Send + 'static>(
        &self,
        kind: DiffRead,
        f: impl FnOnce(&mut State) -> BackendResult<T>,
    ) -> BackendFuture<T> {
        let (hold, v) = {
            let mut st = self.inner.lock();
            let (fail, hold) = st.diff.begin_read(kind);
            let v = if fail {
                Err(BackendError::Failed(format!("injected failure: {kind:?}")))
            } else {
                f(&mut st)
            };
            (hold, v)
        };
        match hold {
            None => future::ready(v).boxed(),
            Some(rx) => async move {
                let _ = rx.await;
                v
            }
            .boxed(),
        }
    }

    // ── Banners and overlays: the script driver and hooks ────────────────────

    /// The scripted behaviour's driver: while a script is active, waits [`SCRIPT_STEP`] on
    /// `timer` and runs one step, in a loop; while none is, awaits a wake signal and
    /// schedules no timer. Ends when the backend is dropped. The app spawns it next to the
    /// ticker.
    pub fn scripts(&self, timer: Arc<dyn Timer>) -> BoxFuture<'static, ()> {
        let (tx, mut wake) = unbounded();
        locks::lock(&self.inner.wakers).push(tx);
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        async move {
            loop {
                let active = match weak.upgrade() {
                    Some(inner) => inner.lock().scripts_active(),
                    None => break,
                };
                if active {
                    timer.after(SCRIPT_STEP).await;
                    match weak.upgrade() {
                        Some(inner) => inner.mutate(State::step_script),
                        None => break,
                    }
                } else if wake.next().await.is_none() {
                    break;
                }
            }
        }
        .boxed()
    }

    /// Run `n` script steps now (unit tests and screenshot demos).
    pub fn step_scripts(&self, n: u32) {
        for _ in 0..n {
            self.inner.mutate(State::step_script);
        }
    }

    /// Whether any script is active (so the driver is stepping on its timer).
    pub fn scripts_active(&self) -> bool {
        self.inner.lock().scripts_active()
    }

    /// Steps run by the script driver (or `step_scripts`) so far.
    pub fn script_steps(&self) -> u64 {
        self.inner.lock().script_steps
    }

    /// Take `samples` perf samples at once, while sampling (screenshots get a full
    /// sparkline without waiting).
    pub fn perf_sample_now(&self, samples: usize) {
        self.inner.mutate(|st| {
            if st.perf.active {
                for _ in 0..samples {
                    st.perf_sample();
                }
            }
        });
    }

    /// A background check found `version`.
    pub fn set_update_available(&self, version: &str, release_url: &str) {
        let status = UpdateStatus::Available {
            version: version.to_string(),
            notes: String::new(),
            release_url: release_url.to_string(),
            published_at: None,
        };
        self.set_update_status(status, false);
    }

    /// Set and emit any update status, as a manual or a background check.
    pub fn set_update_status(&self, status: UpdateStatus, manual: bool) {
        self.inner.mutate(|st| {
            st.update_status = status;
            st.emit_status(manual);
        });
    }

    /// Set and emit the install phase and progress.
    pub fn set_update_phase(&self, phase: UpdatePhase, progress: Option<UpdateProgress>) {
        self.inner.mutate(|st| {
            st.update_phase = phase;
            st.update_progress = progress;
            st.emit_progress();
        });
    }

    /// Replace the deps snapshot (no event: the next read or recheck sees it).
    pub fn set_deps(&self, deps: DepsStatus) {
        self.inner.mutate(|st| st.deps = deps);
    }

    /// `[updates] agent_check_hours` as last set.
    pub fn agent_check_hours(&self) -> Option<u32> {
        self.inner.mutate(|st| st.agent_check_hours)
    }

    /// What the settings writes saved, as the user registry would show it.
    #[cfg(test)]
    pub fn saved(&self) -> keitora_surfaces::contract::Saved {
        self.inner.mutate(|st| keitora_surfaces::contract::Saved {
            check_hours: st.agent_check_hours,
            skipped: st.agent_skipped.clone(),
            herdr_bin: st.deps.pinned_bin.clone(),
        })
    }

    /// Replace one provider's update entry and emit the snapshot.
    pub fn set_agent_update(&self, entry: AgentUpdateEntry) {
        self.inner.mutate(|st| {
            st.agent.agents.insert(entry.cli, entry);
            st.emit_agent();
        });
    }

    /// Replace the sessions stopped for an update and emit the snapshot.
    pub fn set_agent_stopped(&self, stopped: Vec<StoppedSession>) {
        self.inner.mutate(|st| {
            st.agent.stopped = stopped;
            st.emit_agent();
        });
    }

    /// An update run of `cli` ended with `outcome`: the outcome is told, then the run
    /// ends (`running` clears) and the update picture is told, as the core's run does.
    pub fn finish_agent_run(&self, cli: CliKind, outcome: RunOutcome) {
        self.inner.mutate(|st| {
            st.events
                .push(Event::AgentUpdateRun(AgentRunEvent { cli, outcome }));
            if st.agent.running == Some(cli) {
                st.agent.running = None;
            }
            st.emit_agent();
        });
    }

    /// Bind `driver` to drive `driven` in the project registered as `key`, with `pending`
    /// permission prompts waiting (a CLI `keitora drive` and the driven agent's hook);
    /// tells `DrivesChanged` and `SessionsChanged`.
    pub fn add_drive(
        &self,
        key: &str,
        driver: &str,
        driven: &str,
        pending: u32,
    ) -> Result<(), BackendError> {
        self.inner
            .mutate(|st| st.add_drive(key, driver, driven, pending))
    }

    /// The next transfer or switch follows `script` (once).
    pub fn set_transfer_script(&self, script: TransferScript) {
        self.inner.lock().next_script = Some(script);
    }

    /// Every transfer preview from now on answers `preview`, whichever worktree it reads.
    pub fn set_transfer_preview(&self, preview: Result<TransferPreview, BackendError>) {
        self.inner.lock().transfer_preview = Some(preview);
    }

    /// Every transfer's diagnostics read from now on answers `text` (`None` at first).
    pub fn set_transfer_diagnostics(&self, text: Option<String>) {
        self.inner.lock().transfer_diagnostics = text;
    }

    /// The registry changed on disk (a project added from the CLI, say): tell
    /// `ProjectsChanged` and `DrivesChanged` for every project, as the live poll does.
    pub fn registry_changed(&self) {
        self.inner.mutate(|st| {
            st.events.push(Event::ProjectsChanged);
            let names: Vec<String> = st
                .projects
                .iter()
                .map(|p| p.resolved().to_string())
                .collect();
            for project in names {
                st.events.push(Event::DrivesChanged { project });
            }
        });
    }

    /// A driver asked to swap: wait for its answer and emit `DriveSwap`, as the real
    /// backend does once it holds the row for the human to confirm.
    pub fn ask_drive_swap(&self, ask: DriveSwapAsk) {
        self.inner.mutate(|st| {
            st.swaps_waiting
                .insert((ask.project.clone(), ask.request_id));
            st.events.push(Event::DriveSwap(ask));
        });
    }

    /// Whether drive swap `request_id` of `project` still waits for an answer or outcome.
    pub fn drive_swap_waiting(&self, project: &str, request_id: i64) -> bool {
        self.inner
            .lock()
            .swaps_waiting
            .contains(&(project.to_string(), request_id))
    }

    /// A launch found `cli` on its own update screen: emit `AgentUpdatePrompt`.
    pub fn agent_update_prompt(&self, project: &str, worktree: &str, cli: CliKind) {
        self.inner.mutate(|st| {
            st.events.push(Event::AgentUpdatePrompt {
                project: project.to_string(),
                worktree: worktree.to_string(),
                cli,
            });
        });
    }

    /// Transfers and switches registered and not yet ended.
    pub fn transfers_in_flight(&self) -> usize {
        self.inner.lock().transfers.len()
    }

    /// How many handoff summaries were typed into a session so far.
    pub fn handoffs_typed(&self) -> u32 {
        self.inner.lock().handoffs_typed
    }

    /// Whether the perf sampler is running (its lease's subscribe landed).
    pub fn perf_active(&self) -> bool {
        self.inner.lock().perf.active
    }

    /// Set a driven worktree's session as its hook would: brokered, or escalated with
    /// `escalated_reason` (the escalated demo).
    pub fn set_drive_session(
        &self,
        key: &str,
        worktree: &str,
        brokered: bool,
        escalated_reason: Option<String>,
    ) -> Result<(), BackendError> {
        self.inner.mutate(|st| {
            let p = st
                .projects
                .iter_mut()
                .find(|p| p.key == key)
                .ok_or_else(|| BackendError::NotFound(format!("project {key}")))?;
            let s = p
                .sessions
                .iter_mut()
                .find(|s| s.worktree == worktree)
                .ok_or_else(|| BackendError::NotFound(format!("session {worktree}")))?;
            s.brokered = brokered;
            s.escalated_reason = escalated_reason;
            let project = p.resolved().to_string();
            st.events.push(Event::DrivesChanged { project });
            st.events.push(Event::SessionsChanged);
            Ok(())
        })
    }

    /// Change `driven`'s drive binding in the project registered as `key`.
    pub fn update_drive(
        &self,
        key: &str,
        driven: &str,
        f: impl FnOnce(&mut DriveView),
    ) -> Result<(), BackendError> {
        self.inner.mutate(|st| {
            let p = st
                .projects
                .iter_mut()
                .find(|p| p.key == key)
                .ok_or_else(|| BackendError::NotFound(format!("project {key}")))?;
            let v = p
                .drives
                .iter_mut()
                .find(|v| v.driven == driven)
                .ok_or_else(|| BackendError::NotFound(format!("drive of {driven}")))?;
            f(v);
            let project = p.resolved().to_string();
            st.events.push(Event::DrivesChanged { project });
            st.events.push(Event::SessionsChanged);
            Ok(())
        })
    }

    /// Crash the herdr server now, as if it exited: its sessions go offline and are queued
    /// for recovery, which starts `Down`. The next tick restarts the server, unless
    /// `starved`: then recovery waits for memory (`AwaitHeadroom`, offering resume-now) and
    /// no tick moves it on; only `recovery_resume_now` or `recovery_focus` does.
    pub fn crash_server(&self, starved: bool) {
        self.inner.mutate(|st| st.crash_server(starved));
    }

    /// The id of the conversation a worktree's agent last ran (a resume continues it, a
    /// fresh start replaces it); `None` before its first launch.
    pub fn conversation(&self, resolved: &str, worktree: &str) -> Option<u64> {
        self.inner
            .lock()
            .conversations
            .get(&(resolved.to_string(), worktree.to_string()))
            .copied()
    }

    /// Say whether the running server was adopted with other start inputs than the app's (a
    /// restart would apply them), and emit the status. Only a connected server is told so;
    /// any stop clears it.
    pub fn set_restart_advised(&self, advised: bool) {
        self.inner.mutate(|st| {
            st.daemon.restart_advised = advised && st.connected();
            st.events.push(Event::DaemonStatus(st.daemon.clone()));
        });
    }

    /// Store `r` as the recovery state, its `seq` moved past the previous one, and emit it.
    /// Reaches the phases the tick leaves alone (Paused, AwaitHeadroom).
    pub fn set_recovery(&self, mut r: DaemonRecovery) {
        self.inner.mutate(|st| {
            r.seq = r.seq.max(st.recovery.seq + 1);
            st.recovery = r;
            st.events.push(Event::DaemonRecovery(st.recovery.clone()));
        });
    }

    fn read<T: Send + 'static>(&self, f: impl FnOnce(&State) -> T) -> BackendFuture<T> {
        let v = f(&self.inner.lock());
        future::ready(Ok(v)).boxed()
    }

    /// A read gated by the [`ReadKnobs`] `knobs` picks out: counted, failed with an
    /// injected `what` error when a failure is armed, else answered by `f` from the state
    /// at the call; delivered at once, or on release while the knobs are holding.
    fn gated_read<T: Send + 'static>(
        &self,
        knobs: impl FnOnce(&mut State) -> &mut ReadKnobs,
        what: &str,
        f: impl FnOnce(&State) -> BackendResult<T>,
    ) -> BackendFuture<T> {
        let (hold, v) = {
            let mut st = self.inner.lock();
            let (fail, hold) = knobs(&mut st).begin();
            let v = if fail {
                Err(BackendError::Failed(format!("injected failure: {what}")))
            } else {
                f(&st)
            };
            (hold, v)
        };
        match hold {
            None => future::ready(v).boxed(),
            Some(rx) => async move {
                let _ = rx.await;
                v
            }
            .boxed(),
        }
    }

    fn try_read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&State) -> BackendResult<T>,
    ) -> BackendFuture<T> {
        let v = f(&self.inner.lock());
        future::ready(v).boxed()
    }

    /// Log `action` now; apply `apply` when the future runs, after the action's delay,
    /// unless a failure was armed for it.
    fn act<T: Send + 'static>(
        &self,
        action: Action,
        apply: impl FnOnce(&mut State) -> BackendResult<T> + Send + 'static,
    ) -> BackendFuture<T> {
        let gate = self.gate(action);
        let inner = self.inner.clone();
        async move {
            gate.await?;
            inner.mutate(|st| {
                let out = apply(st);
                if out.is_err() {
                    st.events.clear();
                }
                out
            })
        }
        .boxed()
    }

    /// Log `action` now; the future waits the action's delay, then fails if a failure was
    /// armed for it.
    fn gate(&self, action: Action) -> BackendFuture<()> {
        let (_, fail, delay) = self.knobs(action);
        // Arm the delay now, so it counts from the call rather than from the first poll.
        let wait = delay.map(|d| self.inner.timer.after(d));
        async move {
            if let Some(wait) = wait {
                wait.await;
            }
            match fail {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }
        .boxed()
    }

    /// Log `action` and take its knobs: the error an armed failure answers, and its delay.
    fn knobs(&self, action: Action) -> (ActionKind, Option<BackendError>, Option<Duration>) {
        let kind = action.kind();
        let (fail, delay) = {
            let mut st = self.inner.lock();
            let fail = match st.fail_next.get_mut(&kind) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    Some(BackendError::Failed(format!("injected failure: {kind:?}")))
                }
                _ => st.refuse_next.get_mut(&kind).and_then(|q| q.pop_front()),
            };
            let delay = st.delays.get(&kind).copied();
            st.log.push(LoggedAction {
                action,
                failed: fail.is_some(),
                delay,
            });
            (fail, delay)
        };
        (kind, fail, delay)
    }

    /// A transfer or switch: logged, and registered at once (so the script steps from the
    /// call); an armed failure fails it without registering. The reply comes when the script
    /// ends, after the action's delay if one is set.
    fn transfer_flow(
        &self,
        action: Action,
        project: &str,
        worktree: &str,
        to: CliKind,
        mode: TransferMode,
    ) -> BackendFuture<TransferOutcome> {
        let (_, fail, delay) = self.knobs(action);
        if let Some(e) = fail {
            return future::ready(Err(e)).boxed();
        }
        let rx = match self
            .inner
            .mutate(|st| st.begin_transfer(project, worktree, to, mode))
        {
            Ok(rx) => rx,
            Err(e) => return future::ready(Err(e)).boxed(),
        };
        let wait = delay.map(|d| self.inner.timer.after(d));
        async move {
            let out = rx
                .await
                .unwrap_or_else(|_| Err(BackendError::Failed("the transfer was dropped".into())));
            if let Some(wait) = wait {
                wait.await;
            }
            out
        }
        .boxed()
    }

    /// This world's Surfaces: a handle whose every Surface, the updater and the event
    /// stream included, is this Demo (each a clone sharing its one world).
    pub fn keitora(&self) -> Keitora {
        let d = || Arc::new(self.clone());
        Keitora {
            sessions: d(),
            tasks: d(),
            projects: d(),
            diff: d(),
            settings: d(),
            agent_updates: d(),
            updates: d(),
            perf: d(),
            events: d(),
        }
    }

    /// The scenario's user home: a Demo run hands it to the rail for its `~` paths.
    pub fn user_home(&self) -> Option<String> {
        self.inner.lock().home_dir.clone()
    }

    /// Log an action that has no effect beyond the log.
    fn record(&self, action: Action) -> BackendFuture<()> {
        self.act(action, |_| Ok(()))
    }
}

/// The mock's world clock as the rail's `Clock`: relative times follow the mock, and stand
/// still while it does (screenshots never tick it).
impl Clock for Demo {
    fn now_ms(&self) -> i64 {
        Demo::now_ms(self)
    }
}

mod surface;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod keitora_tests;

#[cfg(test)]
mod board_tests;

#[cfg(test)]
mod overlay_tests;

#[cfg(test)]
mod settings_tests;
