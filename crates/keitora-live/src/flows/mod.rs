//! The flows that run agent CLIs or change a worktree's agent: transfer, drive and the
//! agent update pane. They run on the home, through [`FlowGuard`].
//!
//! - [`transfer`]: the transfer, switch and handoff, each on a thread of its own.
//! - [`drive`]: the drive banner's actions and the CLI's drive requests.
//! - [`agent_update`]: the update pane's run, close, live sessions and stop.
//! - [`FlowSink`]: the core flows' events, as the rail's.
//! - [`Holds`]: the worktrees whose transfer body is running.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use keitora_core::locks::lock;
use keitora_core::recovery::driver::{RecoveryHandle, TransferGuard};
use keitora_core::session::SessionKey;
use keitora_core::transfer::{
    CodexLauncher, PaneControl, PaneError, ResumeRecord, SystemLauncher, TRANSFER_PROGRESS,
    WORKTREES_CHANGED,
};
use keitora_core::EmitSink;
use keitora_surfaces::Event;
use serde::Deserialize;

use crate::real::State;

pub mod agent_update;
pub mod drive;
pub(crate) mod drive_live;
pub(crate) mod drive_serve;
pub(crate) mod drive_swap;
#[cfg(test)]
pub(crate) mod fakes;
pub mod guard;
#[cfg(test)]
mod tests;
pub mod transfer;
pub(crate) mod turns;

pub use guard::FlowGuard;

use drive::PaneReader;

/// The `agent-updates://prompt` payload: a launch found the CLI on its own update screen.
#[derive(Deserialize)]
struct PromptPayload {
    project: String,
    worktree: String,
    cli: keitora_surfaces::CliKind,
}

/// `payload` of `event` as the rail's `T`; `None` (logged) when it doesn't read.
pub(crate) fn decode<T: serde::de::DeserializeOwned>(
    event: &str,
    payload: serde_json::Value,
) -> Option<T> {
    serde_json::from_value(payload)
        .map_err(|e| eprintln!("keitora-app: {event} doesn't read as the rail's: {e}"))
        .ok()
}

/// An `agent-updates://prompt` payload as the rail's event.
pub(crate) fn prompt_event(event: &str, payload: serde_json::Value) -> Option<Event> {
    decode::<PromptPayload>(event, payload).map(|p| Event::AgentUpdatePrompt {
        project: p.project,
        worktree: p.worktree,
        cli: p.cli,
    })
}

/// The core flows' events, decoded into the rail's and told to its subscribers for as long
/// as the backend lives. An event that doesn't read is dropped (logged); replies are never
/// sent this way.
pub(crate) struct FlowSink(pub(crate) Weak<State>);

impl EmitSink for FlowSink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        let event = match event {
            TRANSFER_PROGRESS => decode(event, payload).map(Event::TransferProgress),
            WORKTREES_CHANGED => Some(Event::WorktreesChanged),
            keitora_core::agent_updates::PROMPT_EVENT => prompt_event(event, payload),
            _ => None,
        };
        if let (Some(event), Some(state)) = (event, self.0.upgrade()) {
            state.send(event);
        }
    }
}

/// The worktrees, by (resolved project, worktree), whose transfer or switch body is
/// running: held from the transfer thread's start to its end. Recovery hears of each hold
/// and its release (it resumes no held session meanwhile).
#[derive(Default)]
pub(crate) struct Holds {
    held: Mutex<HashSet<(String, String)>>,
    recovery: OnceLock<RecoveryHandle>,
}

/// Releases its hold when dropped (recovery's lock with it).
pub(crate) struct HoldGuard {
    holds: Arc<Holds>,
    key: (String, String),
    _recovery: Option<TransferGuard>,
}

impl Holds {
    /// Tell `handle` of every hold from now on (once).
    pub(crate) fn tell_recovery(&self, handle: RecoveryHandle) {
        let _ = self.recovery.set(handle);
    }

    pub(crate) fn hold(self: &Arc<Holds>, key: &SessionKey) -> HoldGuard {
        let pair = (key.project.clone(), key.worktree.clone());
        lock(&self.held).insert(pair.clone());
        HoldGuard {
            holds: Arc::clone(self),
            key: pair,
            _recovery: self.recovery.get().map(|r| r.transfer_lock(key)),
        }
    }

    /// Whether `key`'s transfer body runs: a rail launch and a terminate are refused
    /// meanwhile, and a resume skips it.
    pub(crate) fn held(&self, key: &SessionKey) -> bool {
        lock(&self.held).contains(&(key.project.clone(), key.worktree.clone()))
    }
}

impl Drop for HoldGuard {
    fn drop(&mut self) {
        lock(&self.holds.held).remove(&self.key);
    }
}

/// Why nothing can be typed into a session without the home's server.
pub(crate) const NO_PANES: &str =
    "the sessions can't be typed into without the home's herdr server";

/// The worktree panes of a backend with no session host: nothing runs, nothing is
/// terminated, and a write is refused.
pub(crate) struct NoPanes;

impl PaneControl for NoPanes {
    fn is_terminated(&self, _: &SessionKey) -> bool {
        false
    }
    fn live_gen(&self, _: &SessionKey) -> Result<Option<u64>, PaneError> {
        Ok(None)
    }
    fn kill(&self, _: &SessionKey, _: u64) -> Result<(), PaneError> {
        Err(PaneError::Refused(NO_PANES.into()))
    }
    fn is_live(&self, _: &SessionKey) -> bool {
        false
    }
    fn write_line(&self, _: &SessionKey, _: &str, _: u32) -> Result<(), PaneError> {
        Err(PaneError::Refused(NO_PANES.into()))
    }
    fn paste_line(&self, _: &SessionKey, _: &str, _: u32) -> Result<(), PaneError> {
        Err(PaneError::Refused(NO_PANES.into()))
    }
    /// GPUI keeps no resume rows: the registry's persisted ids drive the relaunch.
    fn set_resume_record(&self, _: &SessionKey, _: ResumeRecord) -> Result<(), PaneError> {
        Ok(())
    }
}

/// What the flows run through: the production set, or fakes in tests. `None` panes or
/// reader are the home's sessions when the backend has a host, else none.
pub(crate) struct FlowParts {
    pub panes: Option<Arc<dyn PaneControl>>,
    pub launcher: Arc<dyn CodexLauncher>,
    pub reader: Option<Arc<dyn PaneReader>>,
    /// The app's own environment a live flow's Codex takes its variables from (`PATH` and
    /// [`guard::LIVE_CHILD_VARS`]); `None` reads the process's own.
    pub app_env: Option<Vec<(String, std::ffi::OsString)>>,
}

impl FlowParts {
    /// The sessions' panes and reads, and the system launcher with `taskkill` as its tree
    /// killer (a full path, never looked up).
    pub(crate) fn production(taskkill: std::path::PathBuf) -> FlowParts {
        FlowParts {
            panes: None,
            launcher: Arc::new(SystemLauncher {
                taskkill,
                // Unused: an exact environment (a home's, or a live flow's) runs
                // `<exe> --version` directly.
                version: Arc::new(|_, _| None),
            }),
            reader: None,
            app_env: None,
        }
    }
}
