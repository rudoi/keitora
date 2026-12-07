//! The board's controller: the one place a board intent, or a task call of the inspector
//! or the task form, becomes a Surface call. It holds no state and raises no toast;
//! `BoardStore::begin` decides whether an intent runs and `BoardStore::settle` folds its
//! result (`store/intents.rs`), and `task_calls::fold` reads a task call's answer.

use futures::future::BoxFuture;
use futures::FutureExt;
use keitora_surfaces::tasks::{BoardSnapshot, ClaimResult, DispatchOutcome};
use keitora_surfaces::{BackendError, EventReceiver, Keitora};

use super::task_calls::{TaskCall, TaskCallDone};

/// Something the board asks the backend to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardIntent {
    /// Read the board of `project` (the active one when it was asked for).
    Reload { project: Option<String> },
    /// Claim a task as `actor`.
    Claim { id: i64, actor: String },
    /// Release a task back to Open.
    Release { id: i64 },
    /// Dispatch a task to a worktree.
    Dispatch { worktree: String, id: i64 },
}

/// The typed result of a board intent's call.
#[derive(Clone, Debug, PartialEq)]
pub enum BoardDone {
    Snapshot(Result<Box<BoardSnapshot>, BackendError>),
    /// Only whether the claim went through is read.
    Claimed(Result<Box<ClaimResult>, BackendError>),
    Released(Result<(), BackendError>),
    Dispatched(Result<DispatchOutcome, BackendError>),
}

#[derive(Clone)]
pub struct BoardController {
    keitora: Keitora,
}

impl BoardController {
    pub fn new(keitora: Keitora) -> Self {
        BoardController { keitora }
    }

    /// The world's events.
    pub fn subscribe(&self) -> EventReceiver {
        self.keitora.subscribe()
    }

    /// Run an intent's call.
    pub fn run(&self, intent: BoardIntent) -> BoxFuture<'static, (BoardIntent, BoardDone)> {
        let b = &self.keitora.tasks;
        let done: BoxFuture<'static, BoardDone> = match &intent {
            BoardIntent::Reload { .. } => b
                .board_snapshot()
                .map(|r| BoardDone::Snapshot(r.map(Box::new)))
                .boxed(),
            BoardIntent::Claim { id, actor } => b
                .task_claim(*id, actor)
                .map(|r| BoardDone::Claimed(r.map(Box::new)))
                .boxed(),
            BoardIntent::Release { id } => b.task_release(*id).map(BoardDone::Released).boxed(),
            BoardIntent::Dispatch { worktree, id } => b
                .dispatch_apply(worktree, *id)
                .map(BoardDone::Dispatched)
                .boxed(),
        };
        async move { (intent, done.await) }.boxed()
    }

    /// Run a task call (the inspector's and the task form's; see `task_calls`). Only
    /// whether an action went through is read.
    pub fn call(&self, call: &TaskCall) -> BoxFuture<'static, TaskCallDone> {
        let t = &self.keitora.tasks;
        match call {
            TaskCall::Get { id } => t
                .task_get(*id)
                .map(|r| TaskCallDone::Detail(r.map(|d| d.map(Box::new))))
                .boxed(),
            TaskCall::Done { id, actor } => t
                .task_done(*id, actor)
                .map(|r| TaskCallDone::Unit(r.map(drop)))
                .boxed(),
            TaskCall::Unclaim { id, actor } => {
                t.task_unclaim(*id, actor).map(TaskCallDone::Unit).boxed()
            }
            TaskCall::Delete { id } => t.task_delete(*id).map(TaskCallDone::Unit).boxed(),
            TaskCall::Create {
                title,
                description,
                priority,
                tags,
            } => t
                .task_new(title, description, *priority, tags.clone())
                .map(|r| TaskCallDone::Unit(r.map(drop)))
                .boxed(),
            TaskCall::Update { id, patch } => t
                .task_update(*id, patch.clone())
                .map(TaskCallDone::Unit)
                .boxed(),
        }
    }
}

#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;
