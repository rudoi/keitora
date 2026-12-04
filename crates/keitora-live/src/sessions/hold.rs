//! The hold: from the app's start until the old app's sessions are moved (or left alone), the
//! new server runs but nothing is resumed, launched or closed on it.

use super::*;

/// The refusal of a user action while held.
pub(crate) const MOVING: &str = "Keitora is moving your old sessions. Try again when it is done.";

/// Whether the sessions are held, and what happened meanwhile.
#[derive(Debug, Default)]
pub(super) struct Hold {
    on: bool,
    /// The server the held start started.
    live: Option<ServerInstance>,
    /// It exited by itself since.
    gone: bool,
    /// The user stopped it on purpose.
    stopped: bool,
}

/// Holds the sessions until dropped, however the holder ends (a panic too).
pub struct MoveHold {
    sessions: Weak<Sessions>,
    state: Weak<State>,
    worker: std::sync::mpsc::Sender<crate::real::Job>,
}

impl MoveHold {
    pub(crate) fn new(
        se: &Arc<Sessions>,
        s: &Arc<State>,
        worker: std::sync::mpsc::Sender<crate::real::Job>,
    ) -> MoveHold {
        MoveHold {
            sessions: Arc::downgrade(se),
            state: Arc::downgrade(s),
            worker,
        }
    }
}

impl Drop for MoveHold {
    fn drop(&mut self) {
        let (se, st) = (self.sessions.clone(), self.state.clone());
        let _ = self.worker.send(Box::new(move || {
            if let (Some(se), Some(st)) = (se.upgrade(), st.upgrade()) {
                se.release_hold(&st);
            }
        }));
    }
}

impl Sessions {
    /// These sessions held from the start (`on`), or not.
    pub(crate) fn with_hold(self, on: bool) -> Sessions {
        lock(&self.hold).on = on;
        self
    }

    pub(crate) fn held(&self) -> bool {
        lock(&self.hold).on
    }

    /// Whether recovery has nothing to settle: held, or the user stopped the server while held.
    pub(crate) fn hold_quiet(&self) -> bool {
        let hold = lock(&self.hold);
        hold.on || hold.stopped
    }

    /// Refuses a user action while held.
    pub(crate) fn refuse_held(&self) -> Result<(), BackendError> {
        match self.held() {
            true => Err(BackendError::Unavailable(MOVING.into())),
            false => Ok(()),
        }
    }

    /// Keep a held start's server for the release; false when not held.
    pub(super) fn hold_boot(&self, live: Option<ServerInstance>) -> bool {
        let mut hold = lock(&self.hold);
        if hold.on {
            hold.live = live;
        }
        hold.on
    }

    /// Keep that the server exited by itself for the release; false when not held.
    pub(super) fn hold_gone(&self) -> bool {
        let mut hold = lock(&self.hold);
        hold.gone |= hold.on;
        hold.on
    }

    /// Keep that the user stopped the server; nothing when not held.
    pub(super) fn hold_stopped(&self) {
        let mut hold = lock(&self.hold);
        hold.stopped |= hold.on;
    }

    /// End the hold (a session worker job): recovery boots as it would have at the start. A
    /// server that went meanwhile is started again first; one the user stopped stays stopped.
    /// Once; later calls do nothing.
    pub(crate) fn release_hold(self: &Arc<Self>, s: &Arc<State>) {
        let restart = {
            let mut hold = lock(&self.hold);
            if !hold.on {
                return;
            }
            std::mem::take(&mut hold.gone) && !hold.stopped
        };
        let mut started = None;
        if restart {
            started = self.start_step(s).ok();
            self.map.clear();
            self.bump_generation();
        }
        // Told under the lock: an exit heard from here on reaches recovery after the boot.
        let mut hold = lock(&self.hold);
        let live = match (restart, hold.gone) {
            (_, true) => None,
            (true, false) => started,
            (false, false) => hold.live,
        };
        hold.on = false;
        if hold.stopped {
            return;
        }
        if let Some(r) = self.recovery() {
            r.handle.boot_recovery(self.generation(), live, true, 0);
        }
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
#[path = "hold_tests.rs"]
mod tests;
