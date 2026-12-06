//! `PipePort`, the production port: keitora-herdr's client protocol socket.
//!
//! All bincode and hello knowledge lives here. A link is one connection to the
//! server's **client** socket (the one `ClientMessage` hellos go to, not the
//! JSON API socket): the stream hello, the server's `Welcome`, then the stream
//! messages. On Windows the socket is a byte-mode named pipe; on Unix a Unix
//! socket.
//!
//! The `Link` contract has the reader thread blocked in `recv` while the writer
//! thread sends. On Windows a synchronous pipe handle serialises the two (a
//! blocked read stalls a write on the same file object, even through a cloned
//! handle), so the pipe is opened overlapped. Reads go through one small
//! current-thread runtime on its own thread: first without waiting on the
//! calling thread, and only when that would block does `recv` block on that
//! runtime. Each frame is one overlapped write of its own, started on the
//! calling thread: `try_send` answers `Sent` when the pipe took it at once and
//! `InFlight` while it is under way (its `flush` reports how that frame's write
//! ended), and `send` waits for its own. `close` wakes a blocked `recv` and
//! cancels a write in flight. Nothing polls.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::stream::port::{ClientMsg, Link, LinkError, LinkMsg, StreamPort, TrySend};
use crate::stream::wire::codec::{
    decode_server, encode_client_frame, encode_hello_frame, RenderEncoding, ServerFrame,
    StreamHello, MAX_FRAME_SIZE, PROTOCOL_VERSION,
};
use crate::stream::wire::{WireEndReason, HISTORY_ROWS_MAX};
use crate::stream::{lock, PaneId, Size};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix::{Conn, Connector};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::{Conn, Connector};

/// The API socket override; the client socket is derived from it.
pub const API_SOCKET_ENV: &str = "HERDR_SOCKET_PATH";
/// The legacy client socket override, used when [`API_SOCKET_ENV`] is unset.
pub const CLIENT_SOCKET_ENV: &str = "HERDR_CLIENT_SOCKET_PATH";

/// What `open` reports when the server never answers the hello: a stock server
/// drops a hello it does not know without a word.
const NO_REPLY: &str = "no reply to stream hello";

/// The read buffer's starting size; it grows to hold a larger frame whole.
const READ_CHUNK: usize = 64 * 1024;

/// The client socket the server derives from an API socket path: the same
/// directory, `<stem>-client.sock` (`herdr.sock` becomes `herdr-client.sock`;
/// a path without a usable stem gives `herdr-client.sock`). Mirrors the
/// server's `derive_client_socket_from_api_socket`.
pub fn derive_client_socket(api_socket: &Path) -> PathBuf {
    let stem = api_socket
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("herdr");
    let parent = api_socket.parent().unwrap_or_else(|| Path::new(""));
    parent.join(format!("{stem}-client.sock"))
}

/// The named pipe a socket path is served on: `\\.\pipe\` and the path string
/// verbatim, as the server's local socket library names it (so a forward-slash
/// path keeps its spelling).
#[cfg(any(windows, test))]
pub(crate) fn pipe_name(socket: &Path) -> String {
    format!(r"\\.\pipe\{}", socket.to_string_lossy())
}

/// How long `open` waits at each step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Waits {
    /// For the `Welcome` after the hello.
    pub welcome: Duration,
    /// For the first stream message after the `Welcome`.
    pub first: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            welcome: Duration::from_secs(2),
            first: Duration::from_secs(5),
        }
    }
}

/// Opens stream links over keitora-herdr's client socket.
///
/// Every hello asks for **takeover** unless [`PipePort::with_takeover`] turns
/// it off: Keitora is the Controller of the pane it shows, and a reconnect must
/// not be refused by its own registration that the server has not dropped yet.
/// Without takeover, "already has a controller" comes back as
/// [`LinkError::Refused`].
pub struct PipePort {
    path: PathBuf,
    takeover: bool,
    waits: Waits,
    connector: Connector,
}

impl PipePort {
    /// A port on the client socket at `path` (on Windows, the pipe named after it).
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            takeover: true,
            waits: Waits::default(),
            connector: Connector::default(),
        }
    }

    /// Whether every hello asks to take the pane over from another Controller.
    pub fn with_takeover(mut self, takeover: bool) -> Self {
        self.takeover = takeover;
        self
    }

    /// The client socket path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    fn with_waits(mut self, waits: Waits) -> Self {
        self.waits = waits;
        self
    }
}

impl StreamPort for PipePort {
    fn open(
        &self,
        pane: &PaneId,
        size: Size,
        history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError> {
        let conn = self
            .connector
            .connect(&self.path)
            .map_err(|e| LinkError::Io(format!("connect {}: {e}", self.path.display())))?;
        let link = PipeLink::new(conn);
        let size = Size::new(size.cols, size.rows);
        let hello = StreamHello {
            version: PROTOCOL_VERSION,
            target: pane.0.clone(),
            takeover: self.takeover,
            cols: size.cols,
            rows: size.rows,
            // No Kitty graphics on the stream client: the server reads 0 as unknown.
            cell_width_px: 0,
            cell_height_px: 0,
            history_rows: history_rows.min(HISTORY_ROWS_MAX),
        };
        link.write_frame(&encode_hello_frame(&hello))?;

        let deadline = Instant::now() + self.waits.welcome;
        let reply = match link.read_frame(Some(deadline), decode_server) {
            Ok(reply) => reply,
            Err(FrameError::Eof | FrameError::TimedOut) => {
                return Err(LinkError::Incompatible(NO_REPLY.to_owned()))
            }
            Err(e) => return Err(e.into_link_error()),
        };
        match reply {
            Ok(ServerFrame::Welcome {
                error: Some(text), ..
            }) => return Err(LinkError::Incompatible(text)),
            Ok(ServerFrame::Welcome {
                encoding: RenderEncoding::ByteStream,
                ..
            }) => {}
            Ok(ServerFrame::Welcome { encoding, .. }) => {
                return Err(LinkError::Incompatible(format!(
                    "the server answered the stream hello with {encoding:?}, not a byte stream"
                )))
            }
            Ok(ServerFrame::Shutdown(text)) => {
                return Err(LinkError::Incompatible(
                    text.unwrap_or_else(|| NO_REPLY.to_owned()),
                ))
            }
            Ok(other) => {
                return Err(LinkError::Incompatible(format!(
                    "the server answered the stream hello with {}",
                    frame_name(&other)
                )))
            }
            Err(e) => {
                return Err(LinkError::Incompatible(format!(
                    "undecodable reply to stream hello: {e}"
                )))
            }
        }

        // The refusals arrive as the first message after the welcome; anything
        // else (normally the Snapshot) belongs to the first `recv`.
        let deadline = Instant::now() + self.waits.first;
        loop {
            let decoded = match link.read_frame(Some(deadline), decode_server) {
                Ok(decoded) => decoded,
                Err(FrameError::Eof) => {
                    return Err(LinkError::Io(
                        "the server closed the stream after its welcome".to_owned(),
                    ))
                }
                Err(FrameError::TimedOut) => {
                    return Err(LinkError::Io(format!(
                        "no stream message within {:?} of the welcome",
                        self.waits.first
                    )))
                }
                Err(e) => return Err(e.into_link_error()),
            };
            match decoded {
                Ok(ServerFrame::Ended(WireEndReason::PaneNotFound)) => {
                    return Err(LinkError::NotFound)
                }
                Ok(ServerFrame::Shutdown(text)) => {
                    return Err(LinkError::Refused(text.unwrap_or_else(|| {
                        "the server shut the connection after its welcome".to_owned()
                    })))
                }
                Ok(frame) => {
                    if let Some(msg) = link_msg(frame) {
                        *lock(&link.first) = Some(msg);
                        return Ok(Box::new(link));
                    }
                }
                Err(e) => {
                    return Err(LinkError::Io(format!(
                        "undecodable server message after the welcome: {e}"
                    )))
                }
            }
        }
    }
}

/// A short name for a server message, for error texts (a Snapshot's `Debug`
/// would be the whole screen).
fn frame_name(frame: &ServerFrame) -> String {
    match frame {
        ServerFrame::Welcome { .. } => "Welcome".to_owned(),
        ServerFrame::Shutdown(_) => "ServerShutdown".to_owned(),
        ServerFrame::Snapshot(_) => "StreamSnapshot".to_owned(),
        ServerFrame::Bytes { .. } => "StreamBytes".to_owned(),
        ServerFrame::Event { .. } => "StreamEvent".to_owned(),
        ServerFrame::UnknownEvent { .. } => "StreamEvent (unknown variant)".to_owned(),
        ServerFrame::Ended(reason) => format!("StreamEnded({reason:?})"),
        ServerFrame::History(_) => "StreamHistoryChunk".to_owned(),
        ServerFrame::Other(tag) => format!("message tag {tag}"),
    }
}

/// The stream message a server frame carries; `None` for the ones a stream
/// connection has no use for (a late `Welcome`, legacy messages).
fn link_msg(frame: ServerFrame) -> Option<LinkMsg> {
    Some(match frame {
        ServerFrame::Snapshot(snapshot) => LinkMsg::Snapshot(snapshot),
        ServerFrame::Bytes { offset, bytes } => LinkMsg::Bytes { offset, bytes },
        ServerFrame::Event { offset, event } => LinkMsg::Event { offset, event },
        ServerFrame::UnknownEvent { offset } => LinkMsg::UnknownEvent { offset },
        ServerFrame::History(chunk) => LinkMsg::History(chunk),
        ServerFrame::Ended(reason) => LinkMsg::Ended(reason),
        ServerFrame::Shutdown(text) => LinkMsg::Shutdown(text),
        ServerFrame::Welcome { .. } | ServerFrame::Other(_) => return None,
    })
}

/// The payload length of the whole frame at the front of `buf`: `Ok(None)`
/// until the length prefix and the whole payload are there; a declared length
/// over [`MAX_FRAME_SIZE`] is `Err(length)` before anything is waited for.
fn frame_len(buf: &[u8]) -> Result<Option<usize>, usize> {
    let Some(prefix) = buf.get(..4) else {
        return Ok(None);
    };
    let len = u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
    if len > MAX_FRAME_SIZE {
        return Err(len);
    }
    Ok((buf.len() >= 4 + len).then_some(len))
}

/// Why reading a frame stopped.
#[derive(Debug)]
enum FrameError {
    /// The server closed the connection (or the link was closed).
    Eof,
    /// The deadline passed.
    TimedOut,
    /// A declared length over the cap.
    Oversized(usize),
    Io(io::Error),
}

impl FrameError {
    fn into_link_error(self) -> LinkError {
        match self {
            FrameError::Eof => LinkError::Closed,
            FrameError::TimedOut => LinkError::Io("timed out".to_owned()),
            FrameError::Oversized(len) => LinkError::Io(format!(
                "a frame of {len} bytes exceeds the {MAX_FRAME_SIZE} byte cap"
            )),
            FrameError::Io(e) => LinkError::Io(e.to_string()),
        }
    }
}

/// Bytes read and not yet taken as frames: `buf[start..end]`. Frames are
/// decoded where they lie; the unread tail moves to the front only when the
/// buffer has no room left behind it.
struct Reader {
    buf: Vec<u8>,
    start: usize,
    end: usize,
}

impl Reader {
    /// Room behind the unread bytes for the next read, at least enough for the
    /// frame being read.
    fn room(&mut self) -> &mut [u8] {
        if self.end == self.buf.len() {
            if self.start > 0 {
                self.buf.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            }
            if self.end == self.buf.len() {
                let grown = (self.buf.len() * 2).max(READ_CHUNK);
                self.buf.resize(grown, 0);
            }
        }
        &mut self.buf[self.end..]
    }
}

/// One open connection.
struct PipeLink {
    conn: Conn,
    /// Only the reader thread (and `open` before it) reads.
    reader: Mutex<Reader>,
    closed: AtomicBool,
    /// The first stream message, read by `open`.
    first: Mutex<Option<LinkMsg>>,
}

impl PipeLink {
    fn new(conn: Conn) -> Self {
        Self {
            conn,
            reader: Mutex::new(Reader {
                buf: vec![0; READ_CHUNK],
                start: 0,
                end: 0,
            }),
            closed: AtomicBool::new(false),
            first: Mutex::new(None),
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Reads the next whole frame and hands its payload to `decode` where it
    /// lies in the read buffer.
    fn read_frame<T>(
        &self,
        deadline: Option<Instant>,
        decode: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, FrameError> {
        let mut r = lock(&self.reader);
        loop {
            match frame_len(&r.buf[r.start..r.end]) {
                Ok(Some(len)) => {
                    let payload = r.start + 4..r.start + 4 + len;
                    let value = decode(&r.buf[payload.clone()]);
                    r.start = payload.end;
                    if r.start == r.end {
                        (r.start, r.end) = (0, 0);
                    }
                    return Ok(value);
                }
                Ok(None) => {}
                Err(len) => return Err(FrameError::Oversized(len)),
            }
            let timeout = match deadline {
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(FrameError::TimedOut);
                    }
                    Some(left)
                }
                None => None,
            };
            if self.is_closed() {
                return Err(FrameError::Eof);
            }
            match self.conn.read(r.room(), timeout) {
                Ok(0) => return Err(FrameError::Eof),
                Ok(n) => r.end += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::TimedOut => return Err(FrameError::TimedOut),
                Err(_) if self.is_closed() => return Err(FrameError::Eof),
                Err(e) => return Err(FrameError::Io(e)),
            }
        }
    }

    fn write_error(&self, e: &io::Error) -> LinkError {
        if self.is_closed() {
            LinkError::Closed
        } else {
            LinkError::Io(e.to_string())
        }
    }

    /// Writes one whole frame, after the write in flight before it.
    fn write_frame(&self, framed: &[u8]) -> Result<(), LinkError> {
        if self.is_closed() {
            return Err(LinkError::Closed);
        }
        self.conn
            .write_all(framed)
            .map_err(|e| self.write_error(&e))
    }
}

impl Link for PipeLink {
    fn recv(&self) -> Result<LinkMsg, LinkError> {
        if self.is_closed() {
            return Err(LinkError::Closed);
        }
        if let Some(msg) = lock(&self.first).take() {
            return Ok(msg);
        }
        loop {
            let decoded = self.read_frame(None, decode_server).map_err(|e| {
                if self.is_closed() {
                    LinkError::Closed
                } else {
                    e.into_link_error()
                }
            })?;
            match decoded {
                Ok(frame) => {
                    if let Some(msg) = link_msg(frame) {
                        return Ok(msg);
                    }
                }
                Err(e) => return Err(LinkError::Io(format!("undecodable server message: {e}"))),
            }
        }
    }

    fn send(&self, msg: ClientMsg) -> Result<(), LinkError> {
        self.write_frame(&encode_client_frame(&msg))
    }

    fn try_send(&self, msg: ClientMsg) -> TrySend {
        if self.is_closed() {
            return TrySend::Failed(msg, LinkError::Closed);
        }
        self.try_write_inline(msg)
    }

    #[cfg(windows)]
    fn flush(&self) -> Result<(), LinkError> {
        self.conn.flush().map_err(|e| self.write_error(&e))
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.conn.close();
    }
}

impl PipeLink {
    /// Inline writes are Windows only: on Unix every message takes the writer
    /// lane, whose blocking write never waits on a blocked read there.
    #[cfg(unix)]
    fn try_write_inline(&self, msg: ClientMsg) -> TrySend {
        TrySend::Blocked(msg)
    }

    #[cfg(windows)]
    fn try_write_inline(&self, msg: ClientMsg) -> TrySend {
        use windows::Started;
        let framed = encode_client_frame(&msg);
        match self.conn.try_write(&framed) {
            Ok(Started::Done) => TrySend::Sent,
            // Its result is the flush's: if that fails, this frame never went
            // out whole, and the stream sends its input again.
            Ok(Started::InFlight) => TrySend::InFlight(msg),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => TrySend::Blocked(msg),
            Err(e) => {
                let err = self.write_error(&e);
                TrySend::Failed(msg, err)
            }
        }
    }
}

impl Drop for PipeLink {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests;
