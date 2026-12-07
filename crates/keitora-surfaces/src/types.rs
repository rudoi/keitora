//! View-input types, shaped like the normalised TypeScript types the earlier rail read
//! (`src/lib/ipc.ts`, `sessions.ts`, `projectsOverview.ts`, `deps.ts`).
//!
//! Serde follows the TS shapes, so a fixture written against those types loads as is.
//! Where `ipc.ts` normalises a raw backend payload (camelCase fields, absent optionals
//! filled in as `null`/`0`/`false`), the struct serialises the normalised shape and also
//! accepts the raw one: snake_case aliases and `#[serde(default)]` on every optional field.
//! String unions become enums with the same spellings.

use serde::{Deserialize, Serialize};

// ── Providers and worktrees ──────────────────────────────────────────────────

/// Which coding CLI drives a worktree's session.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum CliKind {
    Claude,
    Codex,
    Antigravity,
}

/// Every provider, in display order.
pub const CLI_KINDS: [CliKind; 3] = [CliKind::Claude, CliKind::Codex, CliKind::Antigravity];

impl CliKind {
    /// The wire spelling: `claude`, `codex`, `antigravity`.
    pub fn as_str(self) -> &'static str {
        match self {
            CliKind::Claude => "claude",
            CliKind::Codex => "codex",
            CliKind::Antigravity => "antigravity",
        }
    }
}

/// A configured worktree's filesystem status.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeStatus {
    Available,
    Missing,
    NotDir,
    NotGit,
}

/// A configured worktree, resolved to a path and a filesystem status.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WorktreeInfo {
    pub name: String,
    pub path: String,
    pub status: WorktreeStatus,
    /// The worktree's default CLI (registry entry, else the user default, else `claude`).
    pub cli: CliKind,
    /// The user terminated this worktree's session: it stays down until launched again.
    #[serde(default)]
    pub terminated: bool,
}

// ── Sessions ─────────────────────────────────────────────────────────────────

/// A worktree session's live state.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Idle,
    Busy,
    Waiting,
    Offline,
}

impl SessionState {
    /// The wire spelling (as a hook writes it): `idle`, `busy`, `waiting`, `offline`.
    pub fn as_str(self) -> &'static str {
        match self {
            SessionState::Idle => "idle",
            SessionState::Busy => "busy",
            SessionState::Waiting => "waiting",
            SessionState::Offline => "offline",
        }
    }
}

/// Agent presence from the session engine.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum AgentPresence {
    Present,
    Starting,
    Absent,
}

/// One worktree's session row (`sessions_list`, and the overview's `sessions`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WorktreeSession {
    /// The daemon namespace (the project's resolved name).
    #[serde(default)]
    pub project: String,
    pub worktree: String,
    pub state: SessionState,
    #[serde(default)]
    pub current_task_id: Option<i64>,
    #[serde(default)]
    pub pid: Option<i64>,
    /// The last hook event (SQLite UTC `YYYY-MM-DD HH:MM:SS`); empty without one.
    #[serde(default)]
    pub last_heartbeat: String,
    /// The worktree driving this one; `None` when it is not driven.
    #[serde(default)]
    pub driven_by: Option<String>,
    /// Waiting on a brokered prompt the driver is deciding.
    #[serde(default)]
    pub brokered: bool,
    /// While waiting on a prompt escalated to the human, why it was escalated.
    #[serde(default)]
    pub escalated_reason: Option<String>,
    #[serde(default)]
    pub agent: Option<AgentPresence>,
    #[serde(default)]
    pub herdr_status: Option<String>,
    /// The state could not be confirmed against a fresh herdr snapshot.
    #[serde(default)]
    pub stale: bool,
}

impl WorktreeSession {
    /// A bare session row: no task, pid, heartbeat or drive.
    pub fn new(project: &str, worktree: &str, state: SessionState) -> Self {
        WorktreeSession {
            project: project.to_string(),
            worktree: worktree.to_string(),
            state,
            current_task_id: None,
            pid: None,
            last_heartbeat: String::new(),
            driven_by: None,
            brokered: false,
            escalated_reason: None,
            agent: None,
            herdr_status: None,
            stale: false,
        }
    }
}

/// Whether a worktree needs the human: blocked on a prompt, or finished a turn.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum AttentionKind {
    Waiting,
    Finished,
}

/// A single live session hint (`daemon_list_sessions`), used for live counts.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SessionHint {
    pub project: String,
    pub worktree: String,
    pub gen: u64,
}

// ── Projects ─────────────────────────────────────────────────────────────────

/// A registered project (`list_projects`, `current_project`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ProjectSummary {
    /// The registry key (what `set_active_project` takes).
    pub name: String,
    /// `[project].name`: the session and activity namespace.
    pub resolved_name: String,
    pub root: String,
    pub active: bool,
    pub db_path: String,
    pub worktrees: Vec<String>,
    pub backend: String,
}

/// A git worktree found under a project root (`git worktree list`), offered for tracking.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WorktreeCandidate {
    /// The worktree folder's name: what the project's worktree list records.
    pub name: String,
    /// The checked-out branch, or `None` when detached.
    pub branch: Option<String>,
    pub path: String,
    /// The project already tracks it.
    pub already_tracked: bool,
}

/// One tracked worktree, as a project's worktree list is written.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub name: String,
    pub path: String,
}

/// A worktree's active (claimed) task.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ActiveTask {
    pub worktree: String,
    pub id: i64,
    pub title: String,
}

/// A task as a lane shows it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TaskRef {
    pub id: i64,
    pub title: String,
}

/// One registered project's worktrees and sessions (`projects_overview`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ProjectOverview {
    /// The registry key.
    pub key: String,
    pub resolved_name: String,
    pub worktrees: Vec<WorktreeInfo>,
    /// `project` stamped to `resolved_name`.
    pub sessions: Vec<WorktreeSession>,
    #[serde(default)]
    pub active_tasks: Vec<ActiveTask>,
}

// ── Activity ─────────────────────────────────────────────────────────────────

/// A worktree's `/workflow` state.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowState {
    pub stage: String,
    #[serde(default, alias = "stage_ordinal")]
    pub stage_ordinal: Option<u32>,
    #[serde(alias = "stage_total")]
    pub stage_total: u32,
    #[serde(default, alias = "stage_detail")]
    pub stage_detail: Option<String>,
    #[serde(default, alias = "work_number")]
    pub work_number: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(alias = "branch_mismatch")]
    pub branch_mismatch: bool,
    #[serde(default)]
    pub done: Option<u32>,
    #[serde(default)]
    pub total: Option<u32>,
    #[serde(default, alias = "pr_url")]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub complexity: Option<String>,
    #[serde(alias = "file_mtime")]
    pub file_mtime: i64,
    pub stale: bool,
    pub unreadable: bool,
}

/// Where a build stands.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum BuildState {
    Running,
    Succeeded,
    Failed,
}

/// A build's live progress for a worktree.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BuildProgress {
    pub adapter: String,
    pub label: String,
    pub done: u32,
    /// `0` until known.
    pub total: u32,
    #[serde(default)]
    pub phase: Option<String>,
    pub state: BuildState,
    /// Epoch ms when the first progress line arrived.
    #[serde(alias = "started_at")]
    pub started_at: i64,
    /// Seconds remaining; `None` while hidden or unknown.
    #[serde(default, alias = "eta_secs")]
    pub eta_secs: Option<u32>,
    /// `0..=100`.
    pub percent: u8,
    #[serde(default)]
    pub message: Option<String>,
}

/// One worktree's current activity, rendered on its rail lane.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeActivity {
    pub project: String,
    pub worktree: String,
    pub cli: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub workflow: Option<WorkflowState>,
    #[serde(default)]
    pub build: Option<BuildProgress>,
    pub working: bool,
    /// The worktree driving this one; `None` when it is not driven.
    #[serde(default, alias = "driven_by")]
    pub driven_by: Option<String>,
    /// Worktrees this one drives (sorted).
    #[serde(default)]
    pub drives: Vec<String>,
    /// Brokered prompts pending a driver decision for this worktree.
    #[serde(default, alias = "pending_prompts")]
    pub pending_prompts: u32,
    /// This worktree's drive is paused.
    #[serde(default, alias = "drive_paused")]
    pub drive_paused: bool,
}

impl WorktreeActivity {
    /// Activity with nothing going on: no branch, workflow, build or drive.
    pub fn new(project: &str, worktree: &str) -> Self {
        WorktreeActivity {
            project: project.to_string(),
            worktree: worktree.to_string(),
            cli: "claude".to_string(),
            branch: None,
            workflow: None,
            build: None,
            working: false,
            driven_by: None,
            drives: Vec::new(),
            pending_prompts: 0,
            drive_paused: false,
        }
    }
}

// ── Driving ──────────────────────────────────────────────────────────────────

/// What a brokered prompt asks.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum PromptKind {
    Permission,
    Question,
}

/// A brokered prompt waiting on the driver's decision. Keeps the wire's snake_case.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PendingPromptView {
    pub id: i64,
    pub kind: PromptKind,
    pub tool_name: String,
    pub summary: String,
    pub created_at: String,
}

/// One drive binding of a project, with its pending prompts (oldest first).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DriveView {
    pub driven: String,
    pub driver: String,
    pub since: String,
    #[serde(default)]
    pub forced_from: Option<String>,
    pub paused: bool,
    pub escalate_after_s: u64,
    #[serde(default)]
    pub awaiting_turn: Option<i64>,
    #[serde(default)]
    pub pending: Vec<PendingPromptView>,
}

// ── Daemon ───────────────────────────────────────────────────────────────────

/// The herdr server's connection state. `NeverStarted` is synthesised before the first
/// status arrives.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DaemonState {
    NeverStarted,
    Connected,
    Disconnected,
}

/// The daemon connection snapshot (`daemon_status`, `daemon://status`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DaemonInfo {
    pub state: DaemonState,
    #[serde(default)]
    pub pid: Option<u32>,
    /// Unix epoch seconds.
    #[serde(default)]
    pub started_at: Option<u64>,
    /// `0` when not connected.
    #[serde(default)]
    pub session_count: u32,
    #[serde(default)]
    pub log_path: Option<String>,
    #[serde(default)]
    pub daemon_version: Option<u32>,
    /// Why herdr is unavailable, when the backend says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whether pressing Restart can help.
    #[serde(default)]
    pub restartable: bool,
    /// The running server was adopted, and was started with other settings than this app
    /// would start it with: a restart would apply them. Only ever set while connected.
    #[serde(default)]
    pub restart_advised: bool,
}

impl DaemonStats {
    /// No server process: nothing sampled.
    pub fn stopped() -> Self {
        DaemonStats {
            running: false,
            pid: None,
            uptime_secs: None,
            cpu_percent: None,
            mem_bytes: None,
            version: None,
        }
    }
}

impl DaemonInfo {
    /// The state before the first status arrives.
    pub fn never_started() -> Self {
        DaemonInfo {
            state: DaemonState::NeverStarted,
            pid: None,
            started_at: None,
            session_count: 0,
            log_path: None,
            daemon_version: None,
            reason: None,
            restartable: false,
            restart_advised: false,
        }
    }
}

/// The daemon's last sampled process stats (`daemon_stats`, `daemon://stats`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DaemonStats {
    pub running: bool,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub uptime_secs: Option<u64>,
    #[serde(default)]
    pub cpu_percent: Option<f64>,
    #[serde(default)]
    pub mem_bytes: Option<u64>,
    #[serde(default)]
    pub version: Option<String>,
}

/// Where herdr server recovery stands.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecoveryPhase {
    Healthy,
    Down,
    AwaitHeadroom,
    Restarting,
    Reconciling,
    Resuming,
    Paused,
}

/// How a launch came back: resumed its conversation, continued the latest one, or
/// started a new one.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ResumeOutcome {
    Resumed,
    Continued,
    Fresh,
}

/// Where one queued session stands.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryItemState {
    Queued,
    Resuming,
    Suspended,
}

/// One session owed a resume.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RecoveryQueueItem {
    pub project: String,
    pub worktree: String,
    pub state: RecoveryItemState,
}

/// A session identified by project and worktree.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RecoverySessionRef {
    pub project: String,
    pub worktree: String,
}

/// The recovery snapshot (`daemon_recovery`, `daemon://recovery`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DaemonRecovery {
    pub phase: RecoveryPhase,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub reason_code: Option<String>,
    #[serde(default)]
    pub queue: Vec<RecoveryQueueItem>,
    #[serde(default)]
    pub settled: Vec<RecoverySessionRef>,
    #[serde(default)]
    pub resumed: u32,
    #[serde(default)]
    pub failed: u32,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub can_resume_now: bool,
    #[serde(default)]
    pub seq: u64,
}

impl DaemonRecovery {
    /// Nothing to recover (also the value before the first snapshot arrives).
    pub fn healthy() -> Self {
        DaemonRecovery {
            phase: RecoveryPhase::Healthy,
            reason: None,
            reason_code: None,
            queue: Vec::new(),
            settled: Vec::new(),
            resumed: 0,
            failed: 0,
            total: 0,
            generation: 0,
            can_resume_now: false,
            seq: 0,
        }
    }
}

impl Default for DaemonRecovery {
    fn default() -> Self {
        DaemonRecovery::healthy()
    }
}

// ── Health ───────────────────────────────────────────────────────────────────

/// A finding's severity, ordered `Info < Warn < Error`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warn,
    Error,
}

/// One self-diagnostics finding (`health_list`, `health://changed`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HealthFinding {
    /// `""` for app-level findings.
    pub project: String,
    /// `""` for project- or app-level findings.
    pub worktree: String,
    pub check_id: String,
    pub severity: Severity,
    pub message: String,
    #[serde(default)]
    pub detail: serde_json::Value,
    pub first_seen: i64,
    pub last_seen: i64,
    pub occurrences: i64,
    #[serde(default)]
    pub cleared_at: Option<i64>,
    #[serde(default)]
    pub remedy: String,
    #[serde(default)]
    pub remedy_at: Option<i64>,
}

// ── Dependencies ─────────────────────────────────────────────────────────────

/// How the herdr in use compares with what Keitora needs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FloorState {
    Ok,
    TooOld {
        found: String,
    },
    ProtocolMismatch {
        found: u32,
        want: u32,
        newer: bool,
    },
    RestartToFinish {
        binary: String,
        server: String,
    },
    /// The app's bundled keitora-herdr is another build than this app ships with: only
    /// reinstalling the app fixes it.
    BundledMismatch {
        found: String,
        want: String,
    },
    Unknown,
}

/// Install run stages.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DepsStage {
    Checking,
    Downloading,
    Installing,
    Verifying,
    Restarting,
    Done,
    Failed,
}

/// Why an install run failed.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DepsFailureKind {
    Offline,
    Network,
    PolicyBlocked,
    Checksum,
    BlockedByAv,
    Timeout,
    Incomplete,
    TooOldAfterInstall,
    NoCompatibleRelease,
    Other,
}

/// What to offer after a failed run.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DepsNextStep {
    TryDirect,
    Manual,
}

/// Where the current (or last) install run stands. `tier` is kept as its wire string.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DepsRunState {
    Idle,
    Running {
        run_id: u64,
        tier: String,
        stage: DepsStage,
        upgrade: bool,
    },
    Done {
        run_id: u64,
        path: String,
        restart_pending: bool,
    },
    Failed {
        run_id: u64,
        kind: DepsFailureKind,
        message: String,
        next: DepsNextStep,
    },
}

/// An install tier.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DepsTier {
    /// herdr's own install script.
    Script,
    /// A sha256-verified download into Keitora's managed dir.
    Direct,
    /// Instructions plus a "Browse for herdr" picker.
    Manual,
}

/// Which upgrade dialog to show.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum UpgradePromptKind {
    TooOld,
    ProtocolMismatch,
}

/// The upgrade dialog the app should show. A `hard` prompt has no "Later".
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UpgradePrompt {
    pub kind: UpgradePromptKind,
    pub found: String,
    pub hard: bool,
}

/// How an upgrade of the herdr in use would go.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UpgradeRoute {
    /// Download a new managed version side by side and repin.
    Direct,
    /// Re-run the vendor script, falling back to a direct download.
    ScriptThenDirect,
    /// Leave the user's copy alone: show `instruction`, and offer a managed copy instead.
    External { instruction: String },
}

/// Why no automatic install tier applies.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ManualReason {
    UnsupportedPlatform,
    Offline,
    ManifestUnavailable,
    NoCompatibleRelease,
}

/// One copyable install command.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ManualCommand {
    /// Where to paste it ("PowerShell", "Terminal").
    pub shell: String,
    pub command: String,
}

/// What the manual install route shows.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ManualRoute {
    pub reason: Option<ManualReason>,
    pub commands: Vec<ManualCommand>,
    pub link: String,
}

/// The `deps_status` reply and the whole `deps://status` payload (it replaces, never
/// merges). Every field past `run` defaults, so the rail's part alone still loads.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DepsStatus {
    pub herdr_installed: bool,
    pub floor: FloorState,
    /// `[pty] herdr_bin`.
    #[serde(default)]
    pub pinned_bin: Option<String>,
    /// `None` on a platform Keitora can't install herdr on.
    #[serde(default)]
    pub platform: Option<String>,
    pub run: DepsRunState,
    #[serde(default)]
    pub prompt: Option<UpgradePrompt>,
    /// Live sessions an upgrade would restart (for the confirm dialog).
    #[serde(default)]
    pub live_sessions: usize,
    /// How an upgrade of the herdr in use would go; `None` when none is found.
    #[serde(default)]
    pub route: Option<UpgradeRoute>,
    /// A herdr the vendor script would overwrite that Keitora did not install. Ask before
    /// passing `confirm_overwrite`.
    #[serde(default)]
    pub overwrite_target: Option<String>,
    /// The manual route's commands and guide link, with why the last run fell back to it.
    #[serde(default)]
    pub manual: ManualRoute,
}

impl Default for DepsStatus {
    /// Nothing known yet: herdr not found, its floor unknown, no run.
    fn default() -> Self {
        DepsStatus {
            herdr_installed: false,
            floor: FloorState::Unknown,
            pinned_bin: None,
            platform: None,
            run: DepsRunState::Idle,
            prompt: None,
            live_sessions: 0,
            route: None,
            overwrite_target: None,
            manual: ManualRoute::default(),
        }
    }
}

/// The `deps://progress` payload: on every stage change and throttled same-stage updates.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DepsProgressEvent {
    pub run_id: u64,
    pub stage: DepsStage,
    pub downloaded: u64,
    pub total: Option<u64>,
    /// The latest install log line, when there is one.
    pub line: Option<String>,
}

/// A doctor row's verdict.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DoctorStatus {
    Ok,
    Missing,
    TooOld,
    Unknown,
}

/// A doctor row's button.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DoctorAction {
    Install,
    Upgrade,
    Browse,
}

/// One `deps_doctor` row.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DoctorRow {
    /// `"herdr"`, `"git"` or a provider (`"claude"`, `"codex"`, `"antigravity"`); kept as a
    /// string so a new tool never drops the row.
    pub tool: String,
    pub path: Option<String>,
    pub version: Option<String>,
    /// The minimum version (herdr only).
    pub floor: Option<String>,
    pub status: DoctorStatus,
    pub action: Option<DoctorAction>,
    /// The install command for a missing CLI Keitora doesn't install itself.
    pub hint: Option<String>,
}

/// The active project's configured worktrees (`worktrees`), tagged with the project they
/// belong to so the rail can tell a stale list from the active one's.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ProjectWorktrees {
    /// The resolved name the list belongs to; `None` before any project is ready.
    pub project: Option<String>,
    pub worktrees: Vec<WorktreeInfo>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn deps_status_reads_the_full_wire_snapshot() {
        let s: DepsStatus = serde_json::from_value(json!({
            "herdr_installed": true,
            "floor": {"type": "too_old", "found": "0.9.1"},
            "pinned_bin": "C:/Users/x/herdr.exe",
            "platform": "windows-x86_64",
            "run": {"type": "running", "run_id": 3, "tier": "direct", "stage": "downloading",
                    "upgrade": true},
            "prompt": {"kind": "too_old", "found": "0.9.1", "hard": true},
            "live_sessions": 2,
            "route": {"type": "external", "instruction": "brew upgrade herdr"},
            "overwrite_target": null,
            "manual": {"reason": "offline",
                       "commands": [{"shell": "PowerShell", "command": "irm x"}],
                       "link": "https://example.com"}
        }))
        .unwrap();
        assert_eq!(s.pinned_bin.as_deref(), Some("C:/Users/x/herdr.exe"));
        assert_eq!(
            s.prompt,
            Some(UpgradePrompt {
                kind: UpgradePromptKind::TooOld,
                found: "0.9.1".into(),
                hard: true
            })
        );
        assert_eq!(s.live_sessions, 2);
        assert_eq!(
            s.route,
            Some(UpgradeRoute::External {
                instruction: "brew upgrade herdr".into()
            })
        );
        assert_eq!(s.manual.reason, Some(ManualReason::Offline));
        assert_eq!(s.manual.commands[0].shell, "PowerShell");
        let back = serde_json::to_value(&s).unwrap();
        assert_eq!(back["route"]["type"], "external");
        assert_eq!(back["prompt"]["kind"], "too_old");
    }

    #[test]
    fn deps_status_still_reads_the_rails_part_alone() {
        let s: DepsStatus = serde_json::from_value(json!({
            "herdr_installed": false, "floor": {"type": "unknown"}, "run": {"type": "idle"}
        }))
        .unwrap();
        assert_eq!(s.manual, ManualRoute::default());
        assert_eq!((s.live_sessions, s.route, s.prompt), (0, None, None));
    }

    #[test]
    fn deps_progress_tier_and_doctor_rows_read_the_wire_shapes() {
        let p: DepsProgressEvent = serde_json::from_value(json!({
            "run_id": 4, "stage": "verifying", "downloaded": 10, "total": null, "line": "ok"
        }))
        .unwrap();
        assert_eq!(p.stage, DepsStage::Verifying);
        assert_eq!(p.total, None);
        let t: DepsTier = serde_json::from_value(json!("script")).unwrap();
        assert_eq!(t, DepsTier::Script);
        let r: DoctorRow = serde_json::from_value(json!({
            "tool": "antigravity", "path": null, "version": null, "floor": null,
            "status": "missing", "action": null, "hint": "install agy"
        }))
        .unwrap();
        assert_eq!((r.status, r.action), (DoctorStatus::Missing, None));
        let h: DoctorRow = serde_json::from_value(json!({
            "tool": "herdr", "path": "C:/x/herdr.exe", "version": "0.9.1", "floor": "0.9.5",
            "status": "too_old", "action": "upgrade", "hint": null
        }))
        .unwrap();
        assert_eq!(h.action, Some(DoctorAction::Upgrade));
        assert_eq!(serde_json::to_value(&h).unwrap()["status"], "too_old");
    }

    #[test]
    fn worktree_info_reads_the_ts_shape() {
        let w: WorktreeInfo = serde_json::from_value(json!({
            "name": "alpha", "path": "D:/repos/proj/alpha", "status": "not_git",
            "cli": "antigravity", "terminated": true
        }))
        .unwrap();
        assert_eq!(w.status, WorktreeStatus::NotGit);
        assert_eq!(w.cli, CliKind::Antigravity);
        assert!(w.terminated);
        let back = serde_json::to_value(&w).unwrap();
        assert_eq!(back["status"], "not_git");
    }

    #[test]
    fn session_fills_absent_optionals() {
        let s: WorktreeSession = serde_json::from_value(json!({
            "worktree": "bravo", "state": "waiting", "current_task_id": null,
            "pid": null, "last_heartbeat": "", "agent": "starting"
        }))
        .unwrap();
        assert_eq!(s.state, SessionState::Waiting);
        assert_eq!(s.agent, Some(AgentPresence::Starting));
        assert_eq!(s.project, "");
        assert!(!s.brokered && !s.stale);
        assert_eq!(s.driven_by, None);
    }

    #[test]
    fn activity_reads_both_raw_and_normalised_shapes() {
        let raw: WorktreeActivity = serde_json::from_value(json!({
            "project": "my-game", "worktree": "alpha", "cli": "claude", "working": true,
            "driven_by": "bravo", "pending_prompts": 2, "drive_paused": true,
            "build": {
                "adapter": "ubt", "label": "UBT", "done": 1, "total": 4, "state": "running",
                "started_at": 5, "percent": 25
            },
            "workflow": {
                "stage": "review_gate", "stage_total": 9, "branch_mismatch": false,
                "file_mtime": 3, "stale": false, "unreadable": false, "pr_url": "u"
            }
        }))
        .unwrap();
        let normalised = serde_json::to_value(&raw).unwrap();
        assert_eq!(normalised["drivenBy"], "bravo");
        assert_eq!(normalised["pendingPrompts"], 2);
        assert_eq!(normalised["build"]["startedAt"], 5);
        assert_eq!(normalised["build"]["etaSecs"], serde_json::Value::Null);
        assert_eq!(normalised["workflow"]["prUrl"], "u");
        let again: WorktreeActivity = serde_json::from_value(normalised).unwrap();
        assert_eq!(again, raw);
    }

    #[test]
    fn daemon_info_normalises_the_raw_status_payload() {
        let d: DaemonInfo = serde_json::from_value(json!({ "state": "Disconnected" })).unwrap();
        assert_eq!(d.state, DaemonState::Disconnected);
        assert_eq!(d.session_count, 0);
        assert!(!d.restartable);
        let n: DaemonInfo = serde_json::from_value(json!({ "state": "NeverStarted" })).unwrap();
        assert_eq!(n, DaemonInfo::never_started());
        let out = serde_json::to_value(DaemonInfo::never_started()).unwrap();
        assert!(out.get("reason").is_none());
        assert_eq!(out["pid"], serde_json::Value::Null);
    }

    #[test]
    fn a_daemon_info_without_restart_advised_reads_false() {
        let d: DaemonInfo = serde_json::from_value(json!({
            "state": "Connected", "pid": 7, "session_count": 2, "restartable": true
        }))
        .unwrap();
        assert!(!d.restart_advised);
        assert_eq!(d.state, DaemonState::Connected);
        assert!(!DaemonInfo::never_started().restart_advised);
        // It is written, and read back.
        let advised = DaemonInfo {
            restart_advised: true,
            ..d
        };
        let out = serde_json::to_value(&advised).unwrap();
        assert_eq!(out["restart_advised"], true);
        assert_eq!(serde_json::from_value::<DaemonInfo>(out).unwrap(), advised);
    }

    #[test]
    fn recovery_and_stats_round_trip() {
        let r: DaemonRecovery = serde_json::from_value(json!({
            "phase": "AwaitHeadroom", "reason": null, "reason_code": "headroom_cap",
            "queue": [{ "project": "proj", "worktree": "alpha", "state": "suspended" }],
            "settled": [], "resumed": 0, "failed": 0, "total": 1, "generation": 2,
            "can_resume_now": true, "seq": 7
        }))
        .unwrap();
        assert_eq!(r.phase, RecoveryPhase::AwaitHeadroom);
        assert_eq!(r.queue[0].state, RecoveryItemState::Suspended);
        let s: DaemonStats = serde_json::from_value(json!({ "running": false })).unwrap();
        assert_eq!(s.pid, None);
        assert_eq!(
            serde_json::from_value::<DaemonStats>(serde_json::to_value(&s).unwrap()).unwrap(),
            s
        );
    }

    #[test]
    fn health_finding_is_camel_case() {
        let f: HealthFinding = serde_json::from_value(json!({
            "project": "proj", "worktree": "", "checkId": "herdr_link", "severity": "error",
            "message": "m", "detail": { "a": 1 }, "firstSeen": 1, "lastSeen": 2,
            "occurrences": 3, "clearedAt": null, "remedy": "", "remedyAt": null
        }))
        .unwrap();
        assert_eq!(f.severity, Severity::Error);
        assert!(Severity::Error > Severity::Warn && Severity::Warn > Severity::Info);
        assert_eq!(serde_json::to_value(&f).unwrap()["checkId"], "herdr_link");
    }

    #[test]
    fn drive_view_and_deps_status_read_the_wire() {
        let v: DriveView = serde_json::from_value(json!({
            "driven": "bravo", "driver": "alpha", "since": "2026-01-01 00:00:00",
            "forced_from": null, "paused": false, "escalate_after_s": 300,
            "awaiting_turn": null,
            "pending": [{ "id": 1, "kind": "question", "tool_name": "AskUserQuestion",
                          "summary": "which?", "created_at": "" }]
        }))
        .unwrap();
        assert_eq!(v.pending[0].kind, PromptKind::Question);
        let d: DepsStatus = serde_json::from_value(json!({
            "herdr_installed": true,
            "floor": { "type": "protocol_mismatch", "found": 21, "want": 22, "newer": false },
            "pinned_bin": null, "platform": "windows-x86_64",
            "run": { "type": "running", "run_id": 1, "tier": "direct", "stage": "downloading",
                     "upgrade": false },
            "prompt": null, "live_sessions": 0, "route": null, "overwrite_target": null,
            "manual": { "reason": null, "commands": [], "link": "" }
        }))
        .unwrap();
        assert_eq!(
            d.floor,
            FloorState::ProtocolMismatch {
                found: 21,
                want: 22,
                newer: false
            }
        );
        assert!(matches!(
            d.run,
            DepsRunState::Running {
                stage: DepsStage::Downloading,
                ..
            }
        ));
    }

    #[test]
    fn overview_and_project_summary_read_the_wire() {
        let o: ProjectOverview = serde_json::from_value(json!({
            "key": "proj", "resolved_name": "proj-res",
            "worktrees": [{ "name": "main", "path": "D:/repos/proj", "status": "available",
                            "cli": "codex", "terminated": false }],
            "sessions": [{ "project": "proj-res", "worktree": "main", "state": "idle",
                           "current_task_id": 4, "pid": 10, "last_heartbeat": "" }],
            "active_tasks": [{ "worktree": "main", "id": 4, "title": "Do it" }]
        }))
        .unwrap();
        assert_eq!(o.sessions[0].current_task_id, Some(4));
        let p: ProjectSummary = serde_json::from_value(json!({
            "name": "proj", "resolved_name": "proj-res", "root": "D:/repos/proj",
            "active": true, "db_path": "D:/repos/proj/.tasks.db", "worktrees": ["main"],
            "backend": "sqlite"
        }))
        .unwrap();
        assert!(p.active);
        let h: SessionHint =
            serde_json::from_value(json!({ "project": "proj", "worktree": "main", "gen": 1 }))
                .unwrap();
        assert_eq!(h.gen, 1);
    }

    #[test]
    fn a_session_state_s_wire_spelling_is_its_serde_one() {
        for st in [
            SessionState::Idle,
            SessionState::Busy,
            SessionState::Waiting,
            SessionState::Offline,
        ] {
            assert_eq!(serde_json::to_value(st).unwrap(), st.as_str());
        }
    }

    #[test]
    fn project_worktrees_reads_the_wire() {
        let w: ProjectWorktrees = serde_json::from_value(serde_json::json!({
            "project": null, "worktrees": []
        }))
        .unwrap();
        assert_eq!(w.project, None);
    }
}
