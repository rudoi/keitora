//! The AgentUpdates Surface: the provider CLIs' own updates.

use crate::agent_updates::{AgentUpdatesSnapshot, RunPlan, UpdateSession};
use crate::BackendFuture;
use crate::CliKind;

pub trait AgentUpdates: Send + Sync {
    /// The agent update banner's seed.
    fn agent_updates_status(&self) -> BackendFuture<AgentUpdatesSnapshot>;
    /// Check now (`force` ignores the interval). The settings section's call: the banner
    /// never makes it.
    fn agent_updates_check(&self, force: bool) -> BackendFuture<AgentUpdatesSnapshot>;
    /// Skip `version` of `cli`; the reply is the new snapshot.
    fn agent_update_skip(&self, cli: CliKind, version: &str)
        -> BackendFuture<AgentUpdatesSnapshot>;
    /// Ask the panes to restart `cli`'s sessions (those stopped for its update, then its
    /// live ones, across projects); returns their keys. Restarts nothing itself.
    fn agent_update_restart(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;
    /// Persist the check interval as given (0 checks at app start only; readers clamp the
    /// rest to 1..=168).
    fn set_agent_update_check_hours(&self, hours: u32) -> BackendFuture<()>;
    /// Open the reserved update pane and run `cli`'s update in it; refused when Keitora has
    /// no command for this install. The outcome arrives as `Event::AgentUpdateRun`.
    fn agent_update_run(&self, cli: CliKind) -> BackendFuture<RunPlan>;
    /// Close the update pane and stop watching it; safe when there is none.
    fn agent_update_close(&self) -> BackendFuture<()>;
    /// The live sessions running `cli` (the stop-first prompt lists them).
    fn agent_update_live_sessions(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;
    /// Stop every live session running `cli` so its executable can be replaced. Emits
    /// `Event::AgentUpdateStop` first; returns the stopped keys, which are remembered for
    /// the restart.
    fn agent_update_stop(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;
}
