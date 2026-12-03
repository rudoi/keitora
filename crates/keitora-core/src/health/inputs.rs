//! The facts the health checks read that their hosts produce: the session engine's
//! per-key and per-turn facts, a hook row as evidence, and the watcher supervisor's
//! restarts. Plain data, so any host can fill them (the app from what it has, see
//! [`super`]).

use std::time::Duration;

/// How long a herdr `unknown` status lasts before the health monitor reports it.
pub const UNKNOWN_FINDING_AFTER: Duration = Duration::from_secs(30);

/// Restarts older than this no longer count towards the backoff (nor towards the
/// health monitor's restart findings).
pub const RESTART_WINDOW_MS: i64 = 10 * 60 * 1000;

/// Per-key facts the health monitor reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyHealth {
    pub present_since_ms: Option<i64>,
    pub unknown_since_ms: Option<i64>,
    pub pane_id: Option<String>,
}

/// One `worktree_sessions` hook row, as evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookEvidence {
    pub state: String,
    /// `last_heartbeat` in unix ms; `None` when unparsable.
    pub written_ms: Option<i64>,
    pub brokered: bool,
    pub escalated_reason: Option<String>,
    /// The writer's session id; `None` when the column is absent or the writer sent none.
    pub session_id: Option<String>,
}

impl HookEvidence {
    /// The row was written by a session other than `live` (both ids known and
    /// different): a previous occupant of the pane, not evidence about this one.
    pub fn is_from_other_session(&self, live: Option<&str>) -> bool {
        matches!(
            (self.session_id.as_deref(), live),
            (Some(row), Some(live)) if row != live
        )
    }
}

/// Whose turn a completion was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnKind {
    /// The driver's delivered prompt.
    Driver,
    /// Something the human typed.
    Human,
}

impl TurnKind {
    /// The `drive_turns.kind` spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            TurnKind::Driver => "driver",
            TurnKind::Human => "human",
        }
    }
}

/// One recorded completion, for the health monitor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionNote {
    pub kind: TurnKind,
    pub signal: &'static str,
    pub reply_source: &'static str,
    /// Why the transcript gave nothing, when it was asked and missed.
    pub transcript_miss: Option<&'static str>,
    pub at_ms: i64,
}

/// A worktree's turn facts for the health monitor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnHealth {
    /// The last ten (the engine's cap) recorded completions, oldest first.
    pub recent: Vec<CompletionNote>,
    /// `(delivery_id, wall ms)` of a delivery that saw no activity for
    /// [`STALL_NO_ACTIVITY`](keitora_tasks::DRIVE_STALL_NO_ACTIVITY_S).
    pub no_activity: Option<(i64, i64)>,
}

/// Which watcher of a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum WatcherKind {
    /// The active project's tasks/sessions watcher (`host.rs`): UI events.
    Tasks,
    /// A registered project's background watcher (`bg_notifier.rs`): notifications,
    /// and the one that carries the project's requests to the pipeline.
    Bg,
}

impl WatcherKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WatcherKind::Tasks => "tasks",
            WatcherKind::Bg => "bg",
        }
    }

    /// The name people read in messages (`tasks`, `background`).
    pub fn label(self) -> &'static str {
        match self {
            WatcherKind::Tasks => "tasks",
            WatcherKind::Bg => "background",
        }
    }
}

/// Why the supervisor restarted a watcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestartWhy {
    /// It ended on its own (the reason it recorded).
    Exited(String),
    /// Its loop stopped stamping its liveness, so the supervisor ended it.
    Stalled,
    /// It saw no event while request `request` aged `age_s` seconds.
    Silent { request: i64, age_s: i64 },
}
