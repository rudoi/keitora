//! [`Keitora`]: every Surface of one world, and its one event stream.

use std::fmt;
use std::sync::Arc;

use crate::surface::{AgentUpdates, Diff, Perf, Projects, Sessions, Settings, Tasks};
use crate::updates::Updates;
use crate::EventReceiver;

/// A world's event stream: every Surface's events, on one stream.
pub trait Events: Send + Sync {
    /// A new event stream. Every subscriber sees every event emitted after it subscribed.
    fn subscribe(&self) -> EventReceiver;
}

/// One world's Surfaces and its event stream; a world builds it field by field. Cloning
/// shares them: every clone reads and acts on the same world. A view that needs one
/// Surface takes that field (an `Arc<dyn Tasks>`, say), not the handle.
#[derive(Clone)]
pub struct Keitora {
    pub sessions: Arc<dyn Sessions>,
    pub tasks: Arc<dyn Tasks>,
    pub projects: Arc<dyn Projects>,
    pub diff: Arc<dyn Diff>,
    pub settings: Arc<dyn Settings>,
    pub agent_updates: Arc<dyn AgentUpdates>,
    pub updates: Arc<dyn Updates>,
    pub perf: Arc<dyn Perf>,
    /// The world's event stream; [`Keitora::subscribe`] reads it.
    pub events: Arc<dyn Events>,
}

impl Keitora {
    /// One stream of every `Event`, every Surface's. Every subscriber sees every event
    /// emitted after it subscribed. (The updater's events have their own stream,
    /// [`Updates::subscribe_updates`].)
    pub fn subscribe(&self) -> EventReceiver {
        self.events.subscribe()
    }
}

impl fmt::Debug for Keitora {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keitora").finish_non_exhaustive()
    }
}
