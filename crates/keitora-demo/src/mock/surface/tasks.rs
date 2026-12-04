//! The Demo's Tasks Surface.

use futures::future::{self, FutureExt};
use keitora_surfaces::tasks::{
    BoardSnapshot, ClaimResult, DispatchOutcome, DoneResult, Priority, Task, TaskDetail,
    TaskUpdatePatch,
};
use keitora_surfaces::{ActiveTask, BackendError, BackendFuture, Tasks};

use crate::mock::{Action, Demo};

impl Tasks for Demo {
    fn board_snapshot(&self) -> BackendFuture<BoardSnapshot> {
        let v = self.inner.lock().snapshot();
        future::ready(v).boxed()
    }

    fn active_tasks(&self) -> BackendFuture<Vec<ActiveTask>> {
        self.read(|st| {
            st.ready_project()
                .map(|p| p.active_tasks.clone())
                .unwrap_or_default()
        })
    }

    fn task_get(&self, id: i64) -> BackendFuture<Option<TaskDetail>> {
        let (hold, v) = {
            let mut st = self.inner.lock();
            let (fail, hold) = st.task_gets.begin();
            let v = if fail {
                Err(BackendError::Failed("injected failure: TaskGet".into()))
            } else {
                st.detail(id)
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

    fn task_new(
        &self,
        title: &str,
        description: &str,
        priority: Priority,
        tags: Vec<String>,
    ) -> BackendFuture<Task> {
        let (title, description) = (title.to_string(), description.to_string());
        self.act(
            Action::TaskNew {
                title: title.clone(),
                description: description.clone(),
                priority,
                tags: tags.clone(),
            },
            move |st| st.new_task(title, description, priority, tags),
        )
    }

    fn task_update(&self, id: i64, patch: TaskUpdatePatch) -> BackendFuture<()> {
        self.act(
            Action::TaskUpdate {
                id,
                patch: patch.clone(),
            },
            move |st| st.update(id, patch),
        )
    }

    fn task_done(&self, id: i64, actor: &str) -> BackendFuture<DoneResult> {
        let actor = actor.to_string();
        self.act(
            Action::TaskDone {
                id,
                actor: actor.clone(),
            },
            move |st| st.done(id, &actor),
        )
    }

    fn task_unclaim(&self, id: i64, actor: &str) -> BackendFuture<()> {
        let actor = actor.to_string();
        self.act(
            Action::TaskUnclaim {
                id,
                actor: actor.clone(),
            },
            move |st| st.unclaim(id, &actor),
        )
    }

    fn task_delete(&self, id: i64) -> BackendFuture<()> {
        self.act(Action::TaskDelete { id }, move |st| st.delete(id))
    }

    fn task_claim(&self, id: i64, actor: &str) -> BackendFuture<ClaimResult> {
        let actor = actor.to_string();
        self.act(
            Action::TaskClaim {
                id,
                actor: actor.clone(),
            },
            move |st| st.claim(id, &actor),
        )
    }

    fn task_release(&self, id: i64) -> BackendFuture<()> {
        self.act(Action::TaskRelease { id }, move |st| st.release(id))
    }

    fn dispatch_apply(&self, worktree: &str, task_id: i64) -> BackendFuture<DispatchOutcome> {
        let worktree = worktree.to_string();
        self.act(
            Action::DispatchApply {
                worktree: worktree.clone(),
                task_id,
            },
            move |st| st.dispatch(&worktree, task_id),
        )
    }
}
