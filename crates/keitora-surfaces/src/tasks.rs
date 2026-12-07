//! The board's task types, shaped like `src/lib/tasks.ts` and `src/lib/dispatch.ts` (and
//! the Rust `keitora_tasks` models they mirror).
//!
//! Status and priority are enums with the TS spellings. Optional fields accept an absent
//! key, so a fixture can leave out what a task doesn't have.

use std::ops::Deref;

use serde::{Deserialize, Serialize};

/// A task's lifecycle state.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Open,
    Active,
    Backlog,
    Done,
    Cancelled,
}

impl TaskStatus {
    /// The wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Open => "open",
            TaskStatus::Active => "active",
            TaskStatus::Backlog => "backlog",
            TaskStatus::Done => "done",
            TaskStatus::Cancelled => "cancelled",
        }
    }

    /// Done or cancelled: the card never dispatches, queues or releases again.
    pub fn is_terminal(self) -> bool {
        matches!(self, TaskStatus::Done | TaskStatus::Cancelled)
    }
}

/// A task's priority.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
    Urgent,
}

impl Priority {
    /// The wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Low => "low",
            Priority::Normal => "normal",
            Priority::High => "high",
            Priority::Urgent => "urgent",
        }
    }

    /// The board's `PRIORITY_RANK`: urgent first (0), low last (3).
    pub fn rank(self) -> u8 {
        match self {
            Priority::Urgent => 0,
            Priority::High => 1,
            Priority::Normal => 2,
            Priority::Low => 3,
        }
    }
}

/// A task row.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub status: TaskStatus,
    #[serde(default)]
    pub priority: Priority,
    /// The worktree the task is reserved to or claimed by.
    #[serde(default)]
    pub assigned_to: Option<String>,
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

impl Task {
    /// A bare task: no description, assignee, tags or timestamps.
    pub fn new(id: i64, title: &str, status: TaskStatus) -> Self {
        Task {
            id,
            title: title.to_string(),
            description: String::new(),
            status,
            priority: Priority::Normal,
            assigned_to: None,
            created_by: None,
            tags: Vec::new(),
            branch: None,
            pr_url: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

/// A task plus its dependency edges. Serialised flat, as the Rust model's
/// `#[serde(flatten)]` does: every task field at the top level, then the edges.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TaskWithDeps {
    #[serde(flatten)]
    pub task: Task,
    /// Ids of unfinished tasks blocking this one.
    #[serde(default)]
    pub blocked_by: Vec<i64>,
    /// Ids of tasks that depend on this one.
    #[serde(default)]
    pub blocks: Vec<i64>,
}

impl TaskWithDeps {
    /// A task with no dependency edges.
    pub fn new(task: Task) -> Self {
        TaskWithDeps {
            task,
            blocked_by: Vec::new(),
            blocks: Vec::new(),
        }
    }

    pub fn is_blocked(&self) -> bool {
        !self.blocked_by.is_empty()
    }

    /// The task store's refusal for reserving this task to `worktree` (a dispatch's
    /// assign): held by another worktree, blocked, or not `open`.
    pub fn reserve_refusal(&self, worktree: &str) -> Option<String> {
        keitora_tasks::rules::reserve_refusal(
            self.id,
            self.status.as_str(),
            self.assigned_to.as_deref(),
            &self.blocked_by,
            worktree,
        )
    }

    /// The task store's refusal for releasing this task: done, cancelled or backlog.
    pub fn release_refusal(&self) -> Option<String> {
        keitora_tasks::rules::release_refusal(self.id, self.status.as_str())
    }
}

impl Deref for TaskWithDeps {
    type Target = Task;

    fn deref(&self) -> &Task {
        &self.task
    }
}

/// One node of a task's transitive dependency tree (`DepNode`): depth 1 is a direct
/// dependency.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DepNode {
    pub id: i64,
    pub depth: u32,
    pub title: String,
    pub status: TaskStatus,
}

/// One entry of a task's activity log (`LogEntry`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// SQLite UTC, `YYYY-MM-DD HH:MM:SS`.
    pub created_at: String,
    /// Who did it.
    pub worktree: String,
    /// `created`, `claimed`, `unclaimed`, `status_changed`, `updated`, `assigned`, …
    pub action: String,
    #[serde(default)]
    pub detail: String,
}

/// What the inspector shows for one task (`TaskDetail`): the task, its dependency tree
/// (depth then id, without the task itself) and its activity, newest first.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TaskDetail {
    pub task: TaskWithDeps,
    pub deps: Vec<DepNode>,
    pub logs: Vec<LogEntry>,
}

/// A finished task and the tasks it unblocked (`DoneResult`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DoneResult {
    pub task: Task,
    pub unblocked: Vec<i64>,
}

/// The fields a task update sets (`TaskUpdatePatch`); `None` leaves one alone.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskUpdatePatch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub priority: Option<Priority>,
    pub status: Option<TaskStatus>,
    pub branch: Option<String>,
    pub pr_url: Option<String>,
}

impl TaskUpdatePatch {
    /// The names of the fields it sets, in the store's order (the `updated` log's detail).
    pub fn fields(&self) -> Vec<&'static str> {
        let set = [
            ("title", self.title.is_some()),
            ("description", self.description.is_some()),
            ("priority", self.priority.is_some()),
            ("status", self.status.is_some()),
            ("branch", self.branch.is_some()),
            ("pr_url", self.pr_url.is_some()),
        ];
        set.into_iter()
            .filter(|(_, on)| *on)
            .map(|(n, _)| n)
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.fields().is_empty()
    }
}

/// A task dispatched to a worktree and still reserved there (the board's `sent ✓`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reservation {
    pub task_id: i64,
    pub worktree: String,
}

/// The whole board in one read (`board_snapshot`), stamped with the project (resolved
/// name) it was read from.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct BoardSnapshot {
    pub project: String,
    pub tasks: Vec<TaskWithDeps>,
    #[serde(default)]
    pub reservations: Vec<Reservation>,
}

/// How a claim landed (`task_claim`'s `outcome`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClaimOutcome {
    /// A fresh claim.
    Claimed,
    /// An idempotent re-claim by the task's own assignee.
    AlreadyYours,
    /// Submitted, but exclusivity isn't guaranteed (eventually consistent backends).
    Unverified,
}

/// The result of `task_claim`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ClaimResult {
    pub outcome: ClaimOutcome,
    pub task: Task,
}

/// The result of `dispatch_apply`: injected (`dispatched`) or only reserved, with a
/// reason when it was deferred (or `"already dispatched"` on an idempotent re-apply).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DispatchOutcome {
    pub dispatched: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// The reason an idempotent re-dispatch reports.
pub const ALREADY_DISPATCHED: &str = "already dispatched";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn task_with_deps_reads_and_writes_the_flat_ts_shape() {
        let wire = json!({
            "id": 7, "title": "Fix it", "description": "", "status": "active",
            "priority": "urgent", "assigned_to": "alpha", "created_by": null,
            "tags": ["bug"], "branch": null, "pr_url": null,
            "created_at": "2026-01-01 00:00:00", "updated_at": "2026-01-01 00:00:00",
            "blocked_by": [3], "blocks": []
        });
        let t: TaskWithDeps = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(t.status, TaskStatus::Active);
        assert_eq!(t.priority, Priority::Urgent);
        assert_eq!(t.assigned_to.as_deref(), Some("alpha"));
        assert!(t.is_blocked());
        assert_eq!(serde_json::to_value(&t).unwrap(), wire);
    }

    #[test]
    fn absent_optionals_default() {
        let t: TaskWithDeps =
            serde_json::from_value(json!({ "id": 1, "title": "t", "status": "backlog" })).unwrap();
        assert_eq!(t.priority, Priority::Normal);
        assert!(t.tags.is_empty() && t.blocked_by.is_empty() && t.blocks.is_empty());
        assert_eq!(t.assigned_to, None);
    }

    #[test]
    fn enums_use_the_ts_spellings() {
        for s in [
            TaskStatus::Open,
            TaskStatus::Active,
            TaskStatus::Backlog,
            TaskStatus::Done,
            TaskStatus::Cancelled,
        ] {
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        for p in [
            Priority::Low,
            Priority::Normal,
            Priority::High,
            Priority::Urgent,
        ] {
            assert_eq!(serde_json::to_value(p).unwrap(), p.as_str());
        }
        assert!(TaskStatus::Done.is_terminal() && TaskStatus::Cancelled.is_terminal());
        assert!(!TaskStatus::Active.is_terminal() && !TaskStatus::Backlog.is_terminal());
        let ranks: Vec<u8> = [
            Priority::Urgent,
            Priority::High,
            Priority::Normal,
            Priority::Low,
        ]
        .map(Priority::rank)
        .to_vec();
        assert_eq!(ranks, [0, 1, 2, 3]);
    }

    #[test]
    fn claim_dispatch_and_snapshot_read_the_wire() {
        let c: ClaimResult = serde_json::from_value(json!({
            "outcome": "already_yours",
            "task": { "id": 2, "title": "t", "status": "active" }
        }))
        .unwrap();
        assert_eq!(c.outcome, ClaimOutcome::AlreadyYours);
        let d: DispatchOutcome =
            serde_json::from_value(json!({ "dispatched": false, "reason": null })).unwrap();
        assert!(!d.dispatched && d.reason.is_none());
        let s: BoardSnapshot = serde_json::from_value(json!({
            "project": "proj", "tasks": [],
            "reservations": [{ "task_id": 4, "worktree": "alpha" }]
        }))
        .unwrap();
        assert_eq!(
            s.reservations,
            [Reservation {
                task_id: 4,
                worktree: "alpha".into()
            }]
        );
    }

    #[test]
    fn a_patch_names_the_fields_it_sets() {
        assert!(TaskUpdatePatch::default().is_empty());
        let p = TaskUpdatePatch {
            title: Some("t".into()),
            description: Some(String::new()),
            priority: Some(Priority::High),
            ..Default::default()
        };
        assert_eq!(p.fields(), ["title", "description", "priority"]);
        assert!(!p.is_empty());
    }

    #[test]
    fn a_detail_reads_the_wire_shape() {
        let json = r#"{"task":{"id":3,"title":"t","status":"open","blocked_by":[2],"blocks":[]},
            "deps":[{"id":2,"depth":1,"title":"d","status":"done"}],
            "logs":[{"created_at":"2026-01-02 03:04:05","worktree":"alpha","action":"claimed","detail":""}]}"#;
        let d: TaskDetail = serde_json::from_str(json).unwrap();
        assert_eq!(d.task.id, 3);
        assert_eq!(d.deps[0].status, TaskStatus::Done);
        assert_eq!(d.logs[0].action, "claimed");
    }
}
