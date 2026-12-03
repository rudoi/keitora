//! The live Tasks Surface.

use keitora_surfaces::tasks::{
    BoardSnapshot, ClaimResult, DispatchOutcome, DoneResult, Priority, Task, TaskDetail,
    TaskUpdatePatch,
};
use keitora_surfaces::{ActiveTask, BackendFuture};

use crate::real::Exec;
use crate::tasks;

impl keitora_surfaces::Tasks for Exec {
    /// The active project's board, read-only.
    fn board_snapshot(&self) -> BackendFuture<BoardSnapshot> {
        self.job(|s| s.board())
    }

    fn active_tasks(&self) -> BackendFuture<Vec<ActiveTask>> {
        self.job(|s| s.active_tasks_now())
    }

    fn task_get(&self, id: i64) -> BackendFuture<Option<TaskDetail>> {
        self.job(move |s| s.task_detail(id))
    }

    fn task_new(
        &self,
        title: &str,
        description: &str,
        priority: Priority,
        tags: Vec<String>,
    ) -> BackendFuture<Task> {
        let (title, description) = (title.to_string(), description.to_string());
        self.write(move |s| tasks::task_new(s, &title, &description, priority, &tags))
    }

    fn task_update(&self, id: i64, patch: TaskUpdatePatch) -> BackendFuture<()> {
        self.write(move |s| tasks::task_update(s, id, patch))
    }

    fn task_done(&self, id: i64, actor: &str) -> BackendFuture<DoneResult> {
        let actor = actor.to_string();
        self.write(move |s| tasks::task_done(s, id, &actor))
    }

    fn task_unclaim(&self, id: i64, actor: &str) -> BackendFuture<()> {
        let actor = actor.to_string();
        self.write(move |s| tasks::task_unclaim(s, id, &actor))
    }

    fn task_delete(&self, id: i64) -> BackendFuture<()> {
        self.write(move |s| tasks::task_delete(s, id))
    }

    fn task_claim(&self, id: i64, actor: &str) -> BackendFuture<ClaimResult> {
        let actor = actor.to_string();
        self.write(move |s| tasks::task_claim(s, id, &actor))
    }

    fn task_release(&self, id: i64) -> BackendFuture<()> {
        self.write(move |s| tasks::task_release(s, id))
    }

    /// Type the task into its lane's running session on a home's server when the lane can
    /// take it now; otherwise reserve and queue it there.
    fn dispatch_apply(&self, worktree: &str, task_id: i64) -> BackendFuture<DispatchOutcome> {
        let worktree = worktree.to_string();
        self.write(move |s| tasks::dispatch(s, &worktree, task_id))
    }
}
