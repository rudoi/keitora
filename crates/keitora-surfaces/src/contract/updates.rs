//! The Updates contract: the same checks run against every [`Updates`] (the Demo's
//! simulation, the release updater over a local mock release server in its own crate), so
//! the banner behaves the same whichever one runs.
//!
//! An updater is not a world, so this suite takes its own subject: a crate invokes
//! [`updates_contract!`](crate::updates_contract) with a function that builds an
//! [`UpdatesSubject`]; the macro expands one `#[test]` per contract.

use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

use crate::updates::{UpdatePhase, UpdateStatus, UpdateStatusEvent};
use futures::channel::mpsc::UnboundedReceiver;
use futures::executor::block_on;
use futures::future::{self, BoxFuture, FutureExt};

use crate::timer::Timer;
use crate::updates::{UpdateEvent, Updates};

/// An updater under contract, whatever must live as long as it, and how a test publishes a
/// release newer than the running app under it.
pub struct UpdatesSubject {
    pub updates: Arc<dyn Updates>,
    pub keep: Box<dyn Any>,
    /// Publish a newer release; returns its version. A check after it finds it.
    pub publish_newer: Box<dyn Fn() -> String>,
}

/// Builds a fresh subject.
pub type MakeUpdates<'a> = &'a dyn Fn() -> UpdatesSubject;

/// A timer whose waits are over at once (so a simulated download runs to its end under
/// `block_on`).
pub struct ImmediateTimer;

impl Timer for ImmediateTimer {
    fn after(&self, _: Duration) -> BoxFuture<'static, ()> {
        future::ready(()).boxed()
    }
}

/// Everything `rx` holds now.
pub fn drain<T>(rx: &mut UnboundedReceiver<T>) -> Vec<T> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

/// The events `rx` holds now but the dock's read-out ([`Event::is_dock_readout`]), which a
/// world's poll may tell at any moment: what a check that an action tells nothing (or one
/// exact list) reads.
pub fn drain_told(rx: &mut crate::EventReceiver) -> Vec<crate::Event> {
    drain(rx)
        .into_iter()
        .filter(|e| !e.is_dock_readout())
        .collect()
}

fn message<T: std::fmt::Debug>(r: Result<T, crate::BackendError>) -> String {
    r.expect_err("refused").message().to_string()
}

// ── Contracts ────────────────────────────────────────────────────────────────

/// Before anything happens the updater is idle, with nothing downloaded, and knows the
/// running version.
pub fn the_seed_is_idle(make: MakeUpdates) {
    let s = make();
    let seed = block_on(s.updates.update_status()).unwrap();
    assert_eq!(seed.phase, UpdatePhase::Idle);
    assert_eq!(seed.progress, None);
    assert!(!seed.current_version.is_empty());
}

/// A check finds a newer release, says so as a manual status, and the seed reflects it.
pub fn a_check_finds_a_newer_release(make: MakeUpdates) {
    let s = make();
    let version = (s.publish_newer)();
    let mut rx = s.updates.subscribe_updates();
    let status = block_on(s.updates.update_check()).unwrap();
    let UpdateStatus::Available { version: found, .. } = &status else {
        panic!("not available: {status:?}");
    };
    assert_eq!(*found, version);
    assert!(
        drain(&mut rx).contains(&UpdateEvent::Status(UpdateStatusEvent {
            status: status.clone(),
            manual: true,
        })),
        "a manual status event"
    );
    assert_eq!(block_on(s.updates.update_status()).unwrap().status, status);
}

/// Nothing downloads before a check found an update, and nothing applies before a download.
pub fn refusals_use_the_updater_s_words(make: MakeUpdates) {
    let s = make();
    assert_eq!(
        message(block_on(s.updates.update_download())),
        crate::updates::NO_UPDATE_AVAILABLE
    );
    assert_eq!(
        message(block_on(s.updates.update_apply())),
        "The update hasn't been downloaded yet."
    );
    assert_eq!(
        block_on(s.updates.update_status()).unwrap().phase,
        UpdatePhase::Idle
    );
}

/// A download reports progress and parks in Ready; a second download is a no-op; applying
/// moves to Applying.
pub fn a_download_then_apply(make: MakeUpdates) {
    let s = make();
    (s.publish_newer)();
    block_on(s.updates.update_check()).unwrap();
    let mut rx = s.updates.subscribe_updates();
    block_on(s.updates.update_download()).unwrap();
    let progress: Vec<_> = drain(&mut rx)
        .into_iter()
        .filter_map(|e| match e {
            UpdateEvent::Progress(p) => Some(p),
            UpdateEvent::Status(_) => None,
        })
        .collect();
    let last = progress.last().expect("progress events");
    assert_eq!(last.phase, UpdatePhase::Ready);
    if let Some(total) = last.total {
        assert_eq!(last.downloaded, total);
    }
    assert!(
        progress
            .windows(2)
            .all(|w| w[0].downloaded <= w[1].downloaded),
        "{progress:?}"
    );
    assert_eq!(
        block_on(s.updates.update_status()).unwrap().phase,
        UpdatePhase::Ready
    );
    // A retry after a failed apply downloads nothing again.
    block_on(s.updates.update_download()).unwrap();
    assert!(drain(&mut rx).is_empty());
    block_on(s.updates.update_apply()).unwrap();
    assert_eq!(
        block_on(s.updates.update_status()).unwrap().phase,
        UpdatePhase::Applying
    );
    assert_eq!(
        message(block_on(s.updates.update_apply())),
        "The update is already being applied."
    );
}

/// Expands one `#[test]` per updater contract for `$make: fn() -> UpdatesSubject`.
#[macro_export]
macro_rules! updates_contract {
    ($make:expr) => {
        mod updates_contract {
            #[allow(unused_imports)]
            use super::*;
            use $crate::contract::updates as c;

            fn make() -> c::UpdatesSubject {
                ($make)()
            }

            #[test]
            fn the_seed_is_idle() {
                c::the_seed_is_idle(&make);
            }
            #[test]
            fn a_check_finds_a_newer_release() {
                c::a_check_finds_a_newer_release(&make);
            }
            #[test]
            fn refusals_use_the_updater_s_words() {
                c::refusals_use_the_updater_s_words(&make);
            }
            #[test]
            fn a_download_then_apply() {
                c::a_download_then_apply(&make);
            }
        }
    };
}
