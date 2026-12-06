//! What a world pushes: the [`Event`]s every Surface's changes reach the app as (one
//! stream per world, [`crate::Keitora::subscribe`]), and the activity poll that stands in
//! for an event where there is none.

use crate::agent_updates::{AgentRunEvent, AgentSessionsEvent, AgentUpdatesSnapshot};
use crate::drive::DriveSwapAsk;
use crate::transfer::TransferProgress;
use crate::{
    CliKind, DaemonInfo, DaemonRecovery, DaemonStats, DepsProgressEvent, DepsStatus, HealthFinding,
    ProjectSummary, ResumeOutcome,
};
use futures::channel::mpsc::UnboundedReceiver;

/// The rail's activity poll interval, which is also the mock's natural tick period.
pub const ACTIVITY_POLL: std::time::Duration = std::time::Duration::from_millis(2_500);

/// The stream of backend events one subscriber receives.
pub type EventReceiver = UnboundedReceiver<Event>;

/// Something changed on the backend. Payload-carrying variants match the core's events
/// that carry a payload; the rest tell the rail which read to repeat.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// `projects://reordered`: the registry's new display order (registry keys).
    ProjectsReordered(Vec<String>),
    /// The registry or a project's `keitora.toml` changed on disk (a project added or
    /// removed from the CLI, say): re-read the project list, the active project and every
    /// lane.
    ProjectsChanged,
    /// `project://changed`: the active project changed (or went away).
    ProjectChanged(Option<ProjectSummary>),
    /// `worktrees://changed`: re-read `worktrees` (and the overview).
    WorktreesChanged,
    /// `sessions://changed`: re-read `sessions_list` (and live counts).
    SessionsChanged,
    /// `health://changed`: the full finding list.
    HealthChanged(Vec<HealthFinding>),
    /// `daemon://status`.
    DaemonStatus(DaemonInfo),
    /// `daemon://stats`.
    DaemonStats(DaemonStats),
    /// `daemon://recovery`.
    DaemonRecovery(DaemonRecovery),
    /// A project's drive bindings changed; re-read `drives_list` for it (resolved name).
    DrivesChanged { project: String },
    /// `tasks://changed`: the active project's tasks changed; re-read `board_snapshot`
    /// (and the active tasks).
    TasksChanged,
    /// A project's diff-base setting changed (a worktree's override or the project
    /// default), by registry key: an open diff view re-reads its base and its diffs.
    DiffBaseChanged { key: String },
    /// `agent-updates://status`.
    AgentUpdatesStatus(AgentUpdatesSnapshot),
    /// `agent-updates://run`.
    AgentUpdateRun(AgentRunEvent),
    /// `agent-updates://stop`: these sessions are being stopped so `cli` can update (a
    /// mounted pane shows why it ended).
    AgentUpdateStop(AgentSessionsEvent),
    /// `agent-updates://restart`: restart these sessions now that `cli` updated.
    AgentUpdateRestart(AgentSessionsEvent),
    /// `deps://status`: the whole dependency snapshot (replaces, never merges).
    DepsStatus(DepsStatus),
    /// `deps://progress`: an install run's stage and bytes.
    DepsProgress(DepsProgressEvent),
    /// `perf://snapshot`: a new sample is ready; re-read `perf_snapshot`.
    PerfSnapshot,
    /// A background discovery changed a worktree's workflow selection: re-read
    /// `worktree_activity`.
    ActivityChanged,
    /// `transfer://progress`: advisory; every subscriber filters by project and worktree.
    TransferProgress(TransferProgress),
    /// `agent-updates://prompt`: a launch found the CLI on its own update screen.
    AgentUpdatePrompt {
        project: String,
        worktree: String,
        cli: CliKind,
    },
    /// `pty://resume/<project>/<worktree>`: how a launch came back (resolved project name).
    /// Emitted after the launch's `SessionsChanged` and `WorktreesChanged`, and only when
    /// it fell back or did not start a new conversation.
    ResumeNotice {
        project: String,
        worktree: String,
        outcome: ResumeOutcome,
        fell_back: bool,
    },
    /// A worktree opened a plain shell instead of its agent, because the panes' shell can't
    /// start one; `why` says so and what to do (resolved project name). Emitted after the
    /// launch's `SessionsChanged` and `WorktreesChanged`.
    PlainShellNotice {
        project: String,
        worktree: String,
        why: String,
    },
    /// `drive://swap`: a driver asked to swap a worktree's agent; the app confirms with the
    /// human and answers with [`Sessions::drive_swap_report`](crate::Sessions::drive_swap_report).
    DriveSwap(DriveSwapAsk),
}

impl Event {
    /// The rail dock's read-out of the terminal server (its status and stats), which a
    /// world may tell on its own period whatever else happens.
    pub fn is_dock_readout(&self) -> bool {
        matches!(self, Event::DaemonStatus(_) | Event::DaemonStats(_))
    }
}
