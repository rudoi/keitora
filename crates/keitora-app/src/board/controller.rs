//! The board's controller: the one place a board intent becomes a Surface call. It holds
//! no state and raises no toast; `BoardStore::begin` decides whether an intent runs and
//! `BoardStore::settle` folds its result (`store/intents.rs`).

use futures::future::BoxFuture;
use futures::FutureExt;
use keitora_surfaces::tasks::{BoardSnapshot, ClaimResult, DispatchOutcome};
use keitora_surfaces::{BackendError, EventReceiver, Keitora};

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
}

#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;
