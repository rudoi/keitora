//! The drive swap's wire types (`src/lib/drive.ts`): a driver's swap the backend asks the
//! human to confirm, the app's answer, and the refusal while a transfer is in flight.

/// What the human does with a driven worktree ([`crate::Sessions::drive`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveAction {
    /// Take the worktree back: its pending prompts come to the human.
    TakeOver,
    /// Pause or resume the drive.
    Pause { paused: bool },
    /// End the drive.
    Release,
}

/// The refusal of a drive swap for a worktree already transferring.
pub fn swap_in_progress(worktree: &str) -> String {
    format!("a transfer or switch is in progress for @{worktree}")
}

/// A driver's `keitora swap` the backend asks the human to confirm (`drive://swap`): the
/// row `request_id` of the project resolved as `project`, moving `worktree` to `to`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveSwapAsk {
    pub request_id: i64,
    pub project: String,
    pub worktree: String,
    /// The worktree whose driver asked.
    pub driver: String,
    pub to: crate::types::CliKind,
}

/// The app's answer to a [`DriveSwapAsk`], then how its transfer ended (the
/// `DriveReport`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwapReport {
    /// The human confirmed; the transfer starts.
    Accepted,
    /// The transfer ended well, with its message.
    Applied(String),
    /// Cancelled, or the transfer failed, with why.
    Refused(String),
}
