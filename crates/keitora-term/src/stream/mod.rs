//! The byte stream client for keitora-herdr's terminal stream mode.
//!
//! One [`ByteStream`] follows one Pane as its Controller: the server sends a
//! Snapshot, then the Pane's raw VT bytes from exactly the Snapshot's Stream
//! offset, plus ordered events for the state changes that have no byte form.
//! The caller pumps the stream into a [`Screen`] once per frame. Everything that
//! can go wrong in between (an offset gap, a server or local overflow, a dropped
//! link, a server restart) is recovered inside the stream and surfaces as one
//! new [`Screen::reset`]; only terminal states surface, as a sticky
//! [`Pump::Ended`].
//!
//! The stream runs one reader thread and one writer thread; the stream logic
//! uses no async runtime. The transport sits behind [`StreamPort`]:
//! `PipePort` (behind the `herdr` feature) speaks keitora-herdr's client protocol (on Windows it drives an
//! overlapped named pipe from one small runtime thread of its own),
//! [`ReplayPort`] plays a recorded `.kstream`, and [`MemServer`] is a scripted
//! in-memory server for tests.

mod byte_stream;
#[cfg(feature = "herdr")]
pub mod herdr_paste;
mod mem;
#[cfg(feature = "herdr")]
mod pipe;
mod port;
mod replay;
mod wire;

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

pub use byte_stream::ByteStream;
pub use mem::{MemPort, MemServer};
#[cfg(feature = "herdr")]
pub use pipe::{derive_client_socket, PipePort, API_SOCKET_ENV, CLIENT_SOCKET_ENV};
pub use port::{ClientMsg, Link, LinkError, LinkMsg, Sleeper, StreamPort, TrySend};
pub use replay::{encode_kstream, parse_kstream, KstreamRecord, ReplayPort};
#[cfg(feature = "herdr")]
pub use wire::codec::PROTOCOL_VERSION;
pub use wire::{
    HistoryChunk, Snapshot, SnapshotPayload, SnapshotReason, StateRecord, StreamEvent,
    WireEndReason, HISTORY_CHUNK_ROWS_MAX, HISTORY_ROWS_MAX,
};

/// Locks `m`, carrying on past a poisoned lock: every state the crate guards
/// stays consistent between statements, so a panic elsewhere leaves nothing
/// half-written to protect.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// [`lock`]'s sibling for a condvar wait: waits on `cv` while `cond` holds, at
/// most `timeout` (forever when `None`), past a poisoned lock.
pub(crate) fn wait_while<'a, T>(
    cv: &Condvar,
    guard: MutexGuard<'a, T>,
    timeout: Option<Duration>,
    cond: impl FnMut(&mut T) -> bool,
) -> MutexGuard<'a, T> {
    match timeout {
        Some(t) => {
            cv.wait_timeout_while(guard, t, cond)
                .unwrap_or_else(|p| p.into_inner())
                .0
        }
        None => cv
            .wait_while(guard, cond)
            .unwrap_or_else(|p| p.into_inner()),
    }
}

/// The Pane target the hello carries: a terminal id, pane id or agent target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PaneId(pub String);

/// A grid size in cells. Never zero: [`Size::new`] clamps each side to 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
        }
    }
}

/// Called by the reader thread after it queued work for [`ByteStream::pump`],
/// and by a pump that left work over. Coalesced: at most one call is outstanding until the next `pump`. It must be
/// cheap and must not block (the pane passes a closure that notifies itself).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Where a pumped stream goes: the terminal model.
///
/// A sink: no method gets a handle back to the stream, so the model cannot
/// answer terminal queries or send anything; the type system keeps it one-way.
///
/// ```
/// use keitora_term::stream::{HistoryChunk, Screen, Snapshot, StreamEvent};
///
/// #[derive(Default)]
/// struct Text(Vec<u8>);
///
/// impl Screen for Text {
///     fn reset(&mut self, snapshot: &Snapshot) {
///         self.0 = snapshot.ansi().to_vec();
///     }
///     fn feed(&mut self, bytes: &[u8]) {
///         self.0.extend_from_slice(bytes);
///     }
///     fn event(&mut self, _event: &StreamEvent) {}
///     fn history(&mut self, _chunk: &HistoryChunk) {}
/// }
/// ```
pub trait Screen {
    /// Start over from a Snapshot: reset to its size, replay it, apply its state.
    fn reset(&mut self, snapshot: &Snapshot);
    /// The next bytes after everything before; a `feed` may split an escape
    /// sequence, so the parser keeps its state across calls.
    fn feed(&mut self, bytes: &[u8]);
    /// An ordered state change with no byte form.
    fn event(&mut self, event: &StreamEvent);
    /// Older history rows for the local archive; never resets anything.
    fn history(&mut self, chunk: &HistoryChunk);
}

/// What one [`ByteStream::pump`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pump {
    /// Nothing was applied.
    Idle,
    /// Something was applied. With `more`, work remains and the pump re-armed
    /// the wake: pump again on it (not in a loop).
    Changed { more: bool },
    /// The stream is over; every later `pump` returns the same value.
    Ended(EndReason),
}

/// Why a stream ended. Each one is final: the stream never reconnects after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndReason {
    /// Another client became this Pane's Controller (Takeover).
    TakenOver,
    /// The Pane's process exited.
    PaneExited,
    /// The server has no such Pane, or it was closed.
    PaneGone,
    /// The server rejected the hello (protocol or mode mismatch, or no reply).
    /// Carries the server's text.
    Incompatible(String),
    /// Ten consecutive connection attempts failed.
    Unreachable,
    /// The server closed the stream on purpose (detach or shutdown).
    Detached,
}

/// What the caller sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// Finished input bytes for the Pane's process, sent verbatim and in order.
    Input(Vec<u8>),
    /// A size request; the size becomes true when the server confirms it.
    Resize(Size),
    /// The chunk of history above the oldest row delivered so far, through
    /// [`Screen::history`]. Idempotent: a no-op while the stream still fills
    /// the Snapshot's window, while a request is in flight, when the server has
    /// nothing older, or until a Snapshot numbers history after a resize (the
    /// stream asks for that Snapshot itself once the size settles)
    /// ([`StreamDiagnostics::can_fetch_older`] says whether it would send).
    FetchOlder,
}

/// Why [`ByteStream::send`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// The stream has ended.
    Ended,
    /// The input queued while there is no Snapshot yet is full (64 KiB).
    QueueFull,
    /// One input over 1 MiB; nothing was sent.
    TooLarge,
}

/// Counters for the perf overlay, so hidden resync storms are visible.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamDiagnostics {
    /// Up by one on every [`Screen::reset`].
    pub epoch: u64,
    /// Every recovery: gap, server overflow, local overflow, link drop.
    pub resyncs: u64,
    /// Successful re-opens after the first.
    pub reconnects: u64,
    /// Payload bytes waiting for `pump`.
    pub queued_bytes: usize,
    pub last_error: Option<String>,
    /// An [`Out::FetchOlder`] now would ask the server for rows: the window
    /// fill is done, no history request is in flight, and the server keeps
    /// rows older than the ones delivered.
    pub can_fetch_older: bool,
    /// Stream events skipped because they did not decode (a newer server).
    pub skipped_events: u64,
    /// Messages on the writer lane not written yet (one being written counts):
    /// input, resizes and requests the server has not been handed. A backlog
    /// here is a writer that cannot keep up.
    pub lane_pending: usize,
}
