//! The app updater's seam, apart from the data Surfaces: updating the app
//! isn't project data, and the app picks its updater independently of its data backend (the
//! mock's simulation, the release updater, or none).
//!
//! The events arrive on the updater's own stream ([`Updates::subscribe_updates`]); subscribe
//! before reading the seed, as with the backend's.
//!
//! Its wire types (`src/lib/updates.ts`): the `update_status` snapshot and the
//! `updater://status` / `updater://progress` payloads.

use std::sync::Mutex;

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use futures::future::{self, FutureExt};
use serde::{Deserialize, Serialize};

use crate::{BackendError, BackendFuture};

/// What the last update check found (`updater://status`, without its `manual` flag).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UpdateStatus {
    Unchecked,
    UpToDate,
    Available {
        version: String,
        notes: String,
        release_url: String,
        published_at: Option<String>,
    },
    Failed {
        message: String,
    },
    Unsupported,
}

/// The refusal of a download before a check found an update.
pub const NO_UPDATE_AVAILABLE: &str = "No update is available.";

/// Where an install stands.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePhase {
    Idle,
    Downloading,
    Ready,
    Applying,
}

/// Bytes downloaded so far, of a total when the server sent one.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

/// The `update_status` reply.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UpdateSnapshot {
    pub status: UpdateStatus,
    pub phase: UpdatePhase,
    pub progress: Option<UpdateProgress>,
    pub current_version: String,
}

/// The `updater://status` payload: a status, and whether a user asked for the check.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UpdateStatusEvent {
    #[serde(flatten)]
    pub status: UpdateStatus,
    pub manual: bool,
}

/// The `updater://progress` payload.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateProgressEvent {
    pub phase: UpdatePhase,
    pub downloaded: u64,
    pub total: Option<u64>,
}

impl UpdateProgressEvent {
    /// The event for an updater in `phase` with `progress` (none: nothing downloaded yet).
    pub fn of(phase: UpdatePhase, progress: Option<UpdateProgress>) -> Self {
        UpdateProgressEvent {
            phase,
            downloaded: progress.map_or(0, |p| p.downloaded),
            total: progress.and_then(|p| p.total),
        }
    }
}

/// What the updater pushes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateEvent {
    /// `updater://status`.
    Status(UpdateStatusEvent),
    /// `updater://progress`.
    Progress(UpdateProgressEvent),
}

pub type UpdateEventReceiver = UnboundedReceiver<UpdateEvent>;

/// An event stream's subscribers: each sees every event sent after it subscribed; one whose
/// receiver is gone is dropped at the next send.
pub struct Subscribers<T>(Mutex<Vec<UnboundedSender<T>>>);

impl<T> Default for Subscribers<T> {
    fn default() -> Self {
        Subscribers(Mutex::new(Vec::new()))
    }
}

impl<T: Clone> Subscribers<T> {
    pub fn subscribe(&self) -> UnboundedReceiver<T> {
        let (tx, rx) = unbounded();
        self.0.lock().unwrap_or_else(|p| p.into_inner()).push(tx);
        rx
    }

    pub fn emit(&self, events: &[T]) {
        if events.is_empty() {
            return;
        }
        let mut subs = self.0.lock().unwrap_or_else(|p| p.into_inner());
        subs.retain(|tx| events.iter().all(|e| tx.unbounded_send(e.clone()).is_ok()));
    }
}

/// The app's self-updater.
pub trait Updates: Send + Sync {
    /// A new event stream. Every subscriber sees every event emitted after it subscribed.
    fn subscribe_updates(&self) -> UpdateEventReceiver;
    /// `update_status`: the updater's seed.
    fn update_status(&self) -> BackendFuture<UpdateSnapshot>;
    /// `update_check`: a manual check; also emits a status event with `manual: true`.
    /// The settings section's seam: the banner never calls it.
    fn update_check(&self) -> BackendFuture<UpdateStatus>;
    /// `update_download`: download and verify; progress arrives as progress events.
    /// Resolves when the phase is `Ready`. A no-op in `Ready` (a retry after a failed apply).
    fn update_download(&self) -> BackendFuture<()>;
    /// `update_apply`: stage the downloaded update. `Ok` means ready to relaunch; it never
    /// exits the process (the app quits through its quit-for-update seam). A failure leaves
    /// the phase `Ready`.
    fn update_apply(&self) -> BackendFuture<()>;
    /// A scheduled check: like `update_check`, but it emits only when the status changed.
    /// Nothing by default.
    fn update_check_background(&self) -> BackendFuture<()> {
        future::ready(Ok(())).boxed()
    }
    /// Stop an in-flight download (the app is closing); it ends with an error and leaves
    /// nothing behind. Nothing by default.
    fn update_cancel(&self) {}
    /// The app couldn't quit for an applied update: drop what was staged and go back to
    /// `Ready`, so Install can be tried again. Nothing outside `Applying`, or by default.
    fn update_abort(&self) {}
}

/// No updater: every status is `Unsupported` and nothing downloads or installs.
pub struct UpdatesOff {
    current_version: String,
}

impl UpdatesOff {
    pub fn new(current_version: &str) -> UpdatesOff {
        UpdatesOff {
            current_version: current_version.to_string(),
        }
    }
}

/// What a download or apply answers when there is no updater (the release updater's
/// `UpdateError::Unsupported` says the same).
pub const UPDATES_OFF: &str = "Updates aren't available for this platform.";

impl Updates for UpdatesOff {
    fn subscribe_updates(&self) -> UpdateEventReceiver {
        // Nothing is ever sent; the sender goes at once, so the stream simply ends.
        futures::channel::mpsc::unbounded().1
    }

    fn update_status(&self) -> BackendFuture<UpdateSnapshot> {
        future::ready(Ok(UpdateSnapshot {
            status: UpdateStatus::Unsupported,
            phase: UpdatePhase::Idle,
            progress: None,
            current_version: self.current_version.clone(),
        }))
        .boxed()
    }

    fn update_check(&self) -> BackendFuture<UpdateStatus> {
        future::ready(Ok(UpdateStatus::Unsupported)).boxed()
    }

    fn update_download(&self) -> BackendFuture<()> {
        future::ready(Err(BackendError::Unavailable(UPDATES_OFF.into()))).boxed()
    }

    fn update_apply(&self) -> BackendFuture<()> {
        future::ready(Err(BackendError::Unavailable(UPDATES_OFF.into()))).boxed()
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use futures::StreamExt;
    use serde_json::json;

    use super::*;

    #[test]
    fn no_updater_is_unsupported_and_does_nothing() {
        let off = UpdatesOff::new("0.1.0");
        let seed = block_on(off.update_status()).unwrap();
        assert_eq!(seed.status, UpdateStatus::Unsupported);
        assert_eq!(seed.phase, UpdatePhase::Idle);
        assert_eq!(seed.current_version, "0.1.0");
        assert_eq!(block_on(off.update_check()), Ok(UpdateStatus::Unsupported));
        assert!(block_on(off.update_download()).is_err());
        assert!(block_on(off.update_apply()).is_err());
        assert_eq!(block_on(off.subscribe_updates().next()), None);
    }

    /// Each payload parses from the updater's wire JSON and writes the same JSON back.
    #[test]
    fn status_event_wire_shape_round_trips() {
        let cases = [
            json!({
                "type": "available",
                "version": "0.4.1",
                "notes": "notes",
                "release_url": "https://example.com/releases/v0.4.1",
                "published_at": "2026-11-01T12:00:00Z",
                "manual": true,
            }),
            json!({"type": "failed", "message": "offline", "manual": false}),
        ];
        for v in cases {
            let e: UpdateStatusEvent = serde_json::from_value(v.clone()).unwrap();
            assert_eq!(serde_json::to_value(&e).unwrap(), v);
        }
        let up = json!({"type": "up_to_date"});
        let s: UpdateStatus = serde_json::from_value(up.clone()).unwrap();
        assert_eq!(s, UpdateStatus::UpToDate);
        assert_eq!(serde_json::to_value(&s).unwrap(), up);
    }

    #[test]
    fn snapshot_and_progress_wire_shapes_round_trip() {
        let snap = json!({
            "status": {"type": "unchecked"},
            "phase": "downloading",
            "progress": {"downloaded": 5, "total": null},
            "current_version": "0.4.0",
        });
        let s: UpdateSnapshot = serde_json::from_value(snap.clone()).unwrap();
        assert_eq!(s.phase, UpdatePhase::Downloading);
        assert_eq!(serde_json::to_value(&s).unwrap(), snap);
        let prog = json!({"phase": "ready", "downloaded": 9, "total": 9});
        let p: UpdateProgressEvent = serde_json::from_value(prog.clone()).unwrap();
        assert_eq!(
            p,
            UpdateProgressEvent {
                phase: UpdatePhase::Ready,
                downloaded: 9,
                total: Some(9)
            }
        );
        assert_eq!(serde_json::to_value(p).unwrap(), prog);
    }
}
