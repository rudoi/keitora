//! Helpers the crate's tests share. Every wait names its own cap, so no test waits less
//! than it means to.

use std::time::{Duration, Instant};

use keitora_surfaces::BackendError;

/// Whether `done` holds within `cap`, checked every `every`.
pub(crate) fn eventually(cap: Duration, every: Duration, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + cap;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(every);
    }
}

/// Wait until `done` holds, checked every `every`; fails the test naming `what` once `cap`
/// passes.
pub(crate) fn wait_until(what: &str, cap: Duration, every: Duration, done: impl FnMut() -> bool) {
    assert!(eventually(cap, every, done), "timed out: {what}");
}

/// The message of an `Unavailable` refusal; anything else fails the test.
pub(crate) fn unavailable<T: std::fmt::Debug>(r: Result<T, BackendError>) -> String {
    match r {
        Err(BackendError::Unavailable(m)) => m,
        other => panic!("expected Unavailable, got {other:?}"),
    }
}
