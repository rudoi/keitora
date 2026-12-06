//! The seam between the stream logic and a transport: a port opens links, a
//! link carries the server's stream messages one way and the client's requests
//! the other. Adapters: the in-memory `MemPort` (tests) here, the named pipe and
//! replay ports beside it.

use std::time::Duration;

use crate::stream::wire::{HistoryChunk, Snapshot, StreamEvent, WireEndReason};
use crate::stream::{PaneId, Size};

/// Opens a stream link to one pane.
pub trait StreamPort: Send + Sync {
    /// Performs the hello for `pane` at `size` with the given history window and
    /// returns once the server accepted it; the Snapshot is the first `recv`.
    fn open(
        &self,
        pane: &PaneId,
        size: Size,
        history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError>;
}

/// One open stream connection. The reader thread blocks in `recv` while the
/// writer thread calls `send` (and any thread `try_send`), so all take `&self`
/// and an implementation must allow them concurrently.
pub trait Link: Send + Sync {
    /// Blocks for the next server message; `Err(Closed)` once the link has ended.
    fn recv(&self) -> Result<LinkMsg, LinkError>;
    /// Sends one client message, waiting for the transport if it must.
    fn send(&self, msg: ClientMsg) -> Result<(), LinkError>;
    /// Sends one client message on the calling thread only if the transport
    /// takes it without waiting. The stream calls it only when no `send` or
    /// `flush` is queued or running, so messages stay in order. The default
    /// never sends inline: every message goes through `send`.
    fn try_send(&self, msg: ClientMsg) -> TrySend {
        TrySend::Blocked(msg)
    }
    /// Waits for the write a [`TrySend::InFlight`] left under way, like `send`.
    /// An `Err` means that frame never went out whole, so the server never
    /// applies it.
    fn flush(&self) -> Result<(), LinkError> {
        Ok(())
    }
    /// Ends the link from this side: a blocked `recv` returns `Err(Closed)` and
    /// later sends fail. Idempotent.
    fn close(&self);
}

/// What [`Link::try_send`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrySend {
    /// The whole message went out.
    Sent,
    /// Nothing went out; the message, back for [`Link::send`].
    Blocked(ClientMsg),
    /// Taken, and its write is still under way: [`Link::flush`] waits for it
    /// and reports how it ended, before anything else is sent. The message,
    /// back: if the flush fails, none of it reached the server (a frame cut
    /// short is never applied), so the stream sends its input again.
    InFlight(ClientMsg),
    /// The link is broken; the message, back (nothing of it went out).
    Failed(ClientMsg, LinkError),
}

/// Why opening or using a link failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// The server has no such pane.
    NotFound,
    /// The hello was rejected for a protocol or mode mismatch, or got no reply.
    Incompatible(String),
    /// The server refused this attempt (for example, another Controller holds the pane).
    Refused(String),
    /// The link ended.
    Closed,
    /// A transport error.
    Io(String),
}

/// A server-to-client message, one variant per stream message on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkMsg {
    Snapshot(Snapshot),
    /// Bytes starting at Stream offset `offset`.
    Bytes {
        offset: u64,
        bytes: Vec<u8>,
    },
    /// An event whose `offset` is that of the next byte after it.
    Event {
        offset: u64,
        event: StreamEvent,
    },
    History(HistoryChunk),
    /// An event this client could not decode (a newer server's variant),
    /// skipped; `offset` is that of the next byte after it.
    UnknownEvent {
        offset: u64,
    },
    /// The server ended the stream.
    Ended(WireEndReason),
    /// The server shut the connection down (quit, upgrade, or a refusal), with its text.
    Shutdown(Option<String>),
}

/// A client-to-server message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientMsg {
    Input(Vec<u8>),
    Resize(Size),
    /// Ask for a fresh Snapshot; 0 keeps the current history window.
    SnapshotRequest {
        history_rows: u16,
    },
    /// Ask for the history rows just above absolute row `before_row`.
    HistoryRequest {
        before_row: u64,
        rows: u16,
    },
    Detach,
}

/// The reconnect loop's clock: every backoff wait goes through it, so tests can
/// record the waits instead of sleeping.
pub trait Sleeper: Send + Sync {
    fn sleep(&self, duration: Duration);
}
