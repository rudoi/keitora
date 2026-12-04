//! The Tasks Surface: the active project's task board.

use crate::tasks::{
    BoardSnapshot, ClaimResult, DispatchOutcome, DoneResult, Priority, Task, TaskDetail,
    TaskUpdatePatch,
};
use crate::ActiveTask;
use crate::BackendFuture;

/// The active project's task store. Refusals are `Invalid`, in the store's own words.
pub trait Tasks: Send + Sync {
    /// The whole board (tasks with their dependency edges, and the dispatched
    /// reservations) in one read, stamped with the project's resolved name.
    fn board_snapshot(&self) -> BackendFuture<BoardSnapshot>;
    /// The claimed task per worktree.
    fn active_tasks(&self) -> BackendFuture<Vec<ActiveTask>>;
    /// A task with its dependency tree and recent activity; `None` when there is no such
    /// task.
    fn task_get(&self, id: i64) -> BackendFuture<Option<TaskDetail>>;
    /// Create an open task; the store records who wrote it.
    fn task_new(
        &self,
        title: &str,
        description: &str,
        priority: Priority,
        tags: Vec<String>,
    ) -> BackendFuture<Task>;
    /// Set the patch's fields; an empty patch is refused.
    fn task_update(&self, id: i64, patch: TaskUpdatePatch) -> BackendFuture<()>;
    /// Finish `actor`'s task, with the open tasks that no longer wait on anything. Already
    /// done is fine, whoever asks.
    fn task_done(&self, id: i64, actor: &str) -> BackendFuture<DoneResult>;
    /// Give `actor`'s task back: open and unassigned.
    fn task_unclaim(&self, id: i64, actor: &str) -> BackendFuture<()>;
    /// Delete a task no other task depends on.
    fn task_delete(&self, id: i64) -> BackendFuture<()>;
    /// Claim a task as `actor` (the selected worktree): it becomes `active` and assigned to
    /// `actor`. Refused when it is assigned to someone else or blocked.
    fn task_claim(&self, id: i64, actor: &str) -> BackendFuture<ClaimResult>;
    /// Force-release a task, whoever holds it: unassigned and `open` again. Refused for
    /// done, cancelled and backlog tasks.
    fn task_release(&self, id: i64) -> BackendFuture<()>;
    /// Reserve a task to `worktree`, and inject it when the worktree is idle (otherwise it
    /// stays queued there). Refused when the task is assigned elsewhere, blocked or not
    /// open.
    fn dispatch_apply(&self, worktree: &str, task_id: i64) -> BackendFuture<DispatchOutcome>;
}
