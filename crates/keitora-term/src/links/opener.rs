//! What opens a terminal link: the [`Opener`] a link goes through, the typed
//! [`OpenError`] it fails with, and a [`RecordingOpener`] that only records.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;

/// Why a link did not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The file does not exist or cannot be resolved; the detail is the OS error.
    Unavailable(String),
    /// Refused on purpose, or the opener failed; the message says why.
    Refused(String),
}

impl OpenError {
    pub fn is_unavailable(&self) -> bool {
        matches!(self, OpenError::Unavailable(_))
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::Unavailable(detail) => write!(f, "File is unavailable: {detail}"),
            OpenError::Refused(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for OpenError {}

/// Opens a link's destination.
pub trait Opener {
    /// Open a normalised http(s) URL.
    fn open_url(&self, url: &str) -> Result<(), OpenError>;
    /// Open a file link's path (absolute, or relative to the pane's cwd).
    fn open_file(&self, path: &str) -> Result<(), OpenError>;
}

/// A request an opener received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    Url(String),
    File(String),
}

/// An opener that records each request and opens nothing. A test can script
/// the next results; unscripted requests succeed.
#[derive(Debug, Default)]
pub struct RecordingOpener {
    calls: Mutex<Vec<Opened>>,
    url_results: Mutex<VecDeque<Result<(), OpenError>>>,
    file_results: Mutex<VecDeque<Result<(), OpenError>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl RecordingOpener {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every request so far, in order.
    pub fn calls(&self) -> Vec<Opened> {
        lock(&self.calls).clone()
    }

    /// Make the next unscripted URL open fail with `err`.
    pub fn fail_next_url(&self, err: OpenError) {
        lock(&self.url_results).push_back(Err(err));
    }

    /// Make the next unscripted file open fail with `err`.
    pub fn fail_next_file(&self, err: OpenError) {
        lock(&self.file_results).push_back(Err(err));
    }
}

impl Opener for RecordingOpener {
    fn open_url(&self, url: &str) -> Result<(), OpenError> {
        lock(&self.calls).push(Opened::Url(url.to_string()));
        lock(&self.url_results).pop_front().unwrap_or(Ok(()))
    }

    fn open_file(&self, path: &str) -> Result<(), OpenError> {
        lock(&self.calls).push(Opened::File(path.to_string()));
        lock(&self.file_results).pop_front().unwrap_or(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recording_opener_records_in_order_and_plays_scripted_failures_once() {
        let o = RecordingOpener::new();
        o.fail_next_file(OpenError::Unavailable("not found".into()));
        assert_eq!(
            o.open_file("a.txt"),
            Err(OpenError::Unavailable("not found".into()))
        );
        assert_eq!(o.open_file("a.txt"), Ok(()));
        o.fail_next_url(OpenError::Refused("no browser".into()));
        assert!(o.open_url("https://example.com/").is_err());
        assert_eq!(o.open_url("https://example.com/"), Ok(()));
        assert_eq!(
            o.calls(),
            vec![
                Opened::File("a.txt".into()),
                Opened::File("a.txt".into()),
                Opened::Url("https://example.com/".into()),
                Opened::Url("https://example.com/".into()),
            ]
        );
    }
}
