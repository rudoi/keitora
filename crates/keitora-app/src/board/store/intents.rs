//! The board's intent fold: `begin` marks a task in flight (or refuses the intent) and
//! clears the inline error; `settle` folds the call's result into the store and returns
//! the notices, the fly-in and whether to read the board again.

use super::{BoardChanges, BoardStore};
use crate::board::controller::{BoardDone, BoardIntent};
use crate::board::dispatch_menu::{classify_dispatch, DispatchEffect};
use crate::board::QUEUED_TOAST;
use crate::intent::Notice;
use crate::toast::Toast;

/// Whether a board intent runs, and what beginning it changed.
#[derive(Debug, Default, PartialEq)]
pub struct BoardBegun {
    pub changes: BoardChanges,
    /// False: refused (no project or actor, or the task already has a call in flight).
    pub run: bool,
}

/// What a settled board intent changed and asks the view to do.
#[derive(Debug, Default, PartialEq)]
pub struct BoardFolded {
    pub changes: BoardChanges,
    pub notices: Vec<Notice>,
    /// A fresh inject: fly this task in on this worktree's row.
    pub fly_in: Option<(i64, String)>,
    /// Read the board again.
    pub reload: bool,
}

impl BoardStore {
    /// Start `intent`, or refuse it.
    pub fn begin(&mut self, intent: &BoardIntent) -> BoardBegun {
        let id = match intent {
            BoardIntent::Reload { project } => {
                return BoardBegun {
                    run: project.is_some(),
                    ..BoardBegun::default()
                };
            }
            BoardIntent::Claim { .. } if self.inputs.actor.is_none() => {
                return BoardBegun::default();
            }
            BoardIntent::Claim { id, .. }
            | BoardIntent::Release { id }
            | BoardIntent::Dispatch { id, .. } => *id,
        };
        // A second call for a task while one is in flight is ignored.
        if !self.inflight.insert(id) {
            return BoardBegun::default();
        }
        BoardBegun {
            changes: self.set_error(None),
            run: true,
        }
    }

    /// Fold a settled intent's result.
    pub fn settle(&mut self, intent: BoardIntent, done: BoardDone) -> BoardFolded {
        let mut f = BoardFolded::default();
        match (intent, done) {
            (BoardIntent::Reload { project }, BoardDone::Snapshot(r)) => {
                f.changes = match r {
                    // A snapshot for another project is dropped; one that applies clears
                    // the error.
                    Ok(snap) => self.apply_snapshot(*snap).unwrap_or_default(),
                    Err(e) => self.read_failed(project.as_deref(), e.message().to_string()),
                };
            }
            (BoardIntent::Claim { id, .. }, BoardDone::Claimed(r)) => {
                self.inflight.remove(&id);
                match r {
                    Ok(_) => f.reload = true,
                    // Only inline: React's `act` doesn't toast.
                    Err(e) => f.changes = self.set_error(Some(e.message().to_string())),
                }
            }
            (BoardIntent::Release { id }, BoardDone::Released(r)) => {
                self.inflight.remove(&id);
                match r {
                    Ok(()) => f.reload = true,
                    Err(e) => self.action_failed(&e, &mut f),
                }
            }
            (BoardIntent::Dispatch { worktree, id }, BoardDone::Dispatched(r)) => {
                self.inflight.remove(&id);
                match r {
                    Ok(outcome) => {
                        match classify_dispatch(&outcome, id, &worktree) {
                            DispatchEffect::Injected => f.fly_in = Some((id, worktree)),
                            DispatchEffect::Queued { toast: line } => f
                                .notices
                                .push(Notice::Toast(Toast::info(line).key(QUEUED_TOAST))),
                            DispatchEffect::Noop => {}
                        }
                        f.reload = true;
                    }
                    Err(e) => self.action_failed(&e, &mut f),
                }
            }
            // A result never meets another intent's kind (the controller pairs them).
            _ => {}
        }
        f
    }

    /// A dispatch or release failed: toast it and show it in the inline error.
    fn action_failed(&mut self, e: &keitora_surfaces::BackendError, f: &mut BoardFolded) {
        f.notices.push(Notice::failure(None, e));
        f.changes = self.set_error(Some(e.message().to_string()));
    }

    /// Whether `id` has a call in flight.
    #[cfg(test)]
    pub fn in_flight(&self, id: i64) -> bool {
        self.inflight.contains(&id)
    }
}
