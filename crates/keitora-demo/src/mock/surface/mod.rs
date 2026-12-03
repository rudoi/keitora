//! The Demo's Surfaces: one file per Surface, each implemented on [`Demo`] itself (a
//! clone shares its one world), and the one event stream every Surface's events go to.

use futures::channel::mpsc::unbounded;
use keitora_core::locks;
use keitora_surfaces::{EventReceiver, Events};

use super::Demo;

mod agent_updates;
mod diff;
mod perf;
mod projects;
mod sessions;
mod settings;
mod tasks;
mod updates;

impl Events for Demo {
    fn subscribe(&self) -> EventReceiver {
        let (tx, rx) = unbounded();
        locks::lock(&self.inner.subscribers).push(tx);
        rx
    }
}
