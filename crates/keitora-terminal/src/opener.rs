//! Which opener a run gets.
//!
//! Every link goes through a [`keitora_term::links::Opener`].
//! By default that is a [`RecordingOpener`](keitora_term::links::RecordingOpener),
//! which only records: an automated run (tests, perf, smoke, a driver,
//! screenshots) must never launch a browser or a file. The real opener lives in
//! the app; the run that starts the app picks the [`OpenerKind`].

/// Which opener a run gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenerKind {
    /// Record the request; open nothing.
    Recording,
    /// Open with the system's handler.
    Real,
}
