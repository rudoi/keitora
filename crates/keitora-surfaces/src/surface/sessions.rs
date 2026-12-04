//! The Sessions Surface: the lanes' sessions, the terminal server that runs them, crash
//! recovery, drives and transfers.

use crate::drive::{DriveAction, SwapReport};
use crate::transfer::{TransferMode, TransferOutcome, TransferPreview};
use crate::BackendFuture;
use crate::{
    CliKind, DaemonInfo, DaemonRecovery, DaemonStats, DriveView, SessionHint, WorktreeActivity,
    WorktreeSession,
};

/// Session and drive calls take the project's resolved name (the server namespace).
/// Activity is polled, not pushed: the rail calls `worktree_activity` on a 2.5 s timer.
pub trait Sessions: Send + Sync {
    /// The active project's session rows.
    fn sessions_list(&self) -> BackendFuture<Vec<WorktreeSession>>;
    /// Every worktree's current activity, across projects.
    fn worktree_activity(&self) -> BackendFuture<Vec<WorktreeActivity>>;
    fn daemon_status(&self) -> BackendFuture<DaemonInfo>;
    fn daemon_stats(&self) -> BackendFuture<DaemonStats>;
    fn daemon_recovery(&self) -> BackendFuture<DaemonRecovery>;
    /// Live server sessions across projects, for the per-project live counts.
    fn daemon_list_sessions(&self) -> BackendFuture<Vec<SessionHint>>;
    /// Launch a session; `fresh` starts a new conversation. Returns the session generation.
    fn session_launch(&self, project: &str, worktree: &str, fresh: bool) -> BackendFuture<u64>;
    /// Restart a session; `fresh` starts a new conversation. Returns the session generation.
    fn session_restart(&self, project: &str, worktree: &str, fresh: bool) -> BackendFuture<u64>;
    fn session_terminate(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    /// Stop every session the server holds (quit's "Stop all & quit").
    fn stop_all_sessions(&self) -> BackendFuture<()>;
    fn daemon_restart(&self) -> BackendFuture<()>;
    /// Stop the terminal server itself, with every session on it (the settings drawer's
    /// "shut down"). Refused (`Unavailable`) when no server of this world's own runs; a
    /// world never stops a server it doesn't own. `daemon_restart` brings it back.
    fn daemon_shutdown(&self) -> BackendFuture<()>;
    /// Show the server's log file in the OS file manager.
    fn reveal_daemon_log(&self) -> BackendFuture<()>;
    /// Resume suspended and waiting sessions now, ignoring the memory check.
    fn recovery_resume_now(&self) -> BackendFuture<()>;
    /// The user focused this session's pane; resume it now, ahead of the queue. A session
    /// recovery holds no entry for is left alone.
    fn recovery_focus(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    /// Resume this queued session as a new conversation. `false` (nothing done) when
    /// recovery holds no entry for it that is not already resuming; the caller then
    /// restarts it fresh the ordinary way (`session_restart(.., true)`).
    fn recovery_start_fresh(&self, project: &str, worktree: &str) -> BackendFuture<bool>;
    /// A project's drive bindings with their pending prompts.
    fn drives_list(&self, project: &str) -> BackendFuture<Vec<DriveView>>;
    /// Act on a driven worktree. Returns how many pending prompts the human inherits (only
    /// a take-over has any; pause and release answer 0).
    fn drive(&self, project: &str, driven: &str, action: DriveAction) -> BackendFuture<u32>;
    /// The app can confirm drive swaps (it shows `Event::DriveSwap` to the human). Until a
    /// caller says so, a swap is refused at once rather than wait for nobody.
    fn drive_swaps_confirmed_here(&self) -> BackendFuture<()>;
    /// The app's answer to `Event::DriveSwap` `request_id` of `project`, then its
    /// transfer's outcome. `Unavailable` when nothing waits for it (it timed out, or was
    /// answered), and for an `Accepted` that is refused (the lane is transferring already).
    fn drive_swap_report(
        &self,
        project: &str,
        request_id: i64,
        report: SwapReport,
    ) -> BackendFuture<()>;
    /// Move `worktree` to `to`. `TransferMode::Transfer` carries the conversation over;
    /// `jsonl` is the Claude transcript the user confirmed (`None`: the newest).
    /// `TransferMode::Switch` starts `to` fresh and resolves `Switched`; it carries no
    /// transcript (`jsonl` given is `Invalid`). Progress arrives as
    /// `Event::TransferProgress`.
    fn transfer(
        &self,
        project: &str,
        worktree: &str,
        to: CliKind,
        mode: TransferMode,
        jsonl: Option<String>,
    ) -> BackendFuture<TransferOutcome>;
    /// The live Claude transcript of `worktree` in `project` (resolved name), as the
    /// transfer confirm shows it: a read with no side effects, never queued behind a
    /// transfer. Refused (`Invalid`) for a worktree that does not run Claude.
    fn transfer_preview(&self, project: &str, worktree: &str) -> BackendFuture<TransferPreview>;
    /// The home-scrubbed diagnostics text of `worktree`'s last transfer trail in `project`
    /// (resolved name); `None` when it has none.
    fn transfer_diagnostics(&self, project: &str, worktree: &str) -> BackendFuture<Option<String>>;
    /// Ask an in-flight Claude to Codex import to stop; a no-op once it committed.
    fn cancel_transfer(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    /// The transfer's restart settled; clears the transferring marker.
    fn transfer_settled(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    /// The Codex to Claude summary, once the restarted session is idle; `true` when one was
    /// injected.
    fn inject_handoff_summary(&self, project: &str, worktree: &str) -> BackendFuture<bool>;
}
