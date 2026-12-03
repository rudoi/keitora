//! The decoded stream payloads and a mirror of keitora-herdr's client protocol.
//!
//! keitora-herdr is a separate build, not a dependency, so the types it puts on
//! the wire are mirrored here field for field. The encoding is the server's:
//! `bincode::serde` with `config::standard()`, where an enum is its variant
//! index as a varint followed by its fields in order, framed as
//! `[u32 LE length][payload]`. The stream messages sit at tags 21 and up of the
//! server's `ClientMessage` and `ServerMessage`, after the frozen endpoint
//! variants; this module encodes and decodes only the tags the stream client
//! uses, so the rest of those enums need no mirror. `fixtures.rs` pins the bytes.

use serde::{Deserialize, Serialize};

use crate::port::ClientMsg;

/// The protocol version the stream hello announces; the server demands an exact match.
pub(crate) const PROTOCOL_VERSION: u32 = 22;

/// Largest frame payload either side accepts, the server's `MAX_FRAME_SIZE`: a
/// longer declared length is refused before anything is allocated for it.
pub(crate) const MAX_FRAME_SIZE: usize = 2 * 1024 * 1024;

/// Largest history window the server honours; the client clamps to it as well.
pub const HISTORY_ROWS_MAX: u16 = 10_000;

/// Most rows one history chunk carries.
pub const HISTORY_CHUNK_ROWS_MAX: u16 = 500;

// ---- decoded payloads (public: the `Screen` sink receives them) --------------

/// Replayable terminal state at Stream offset `offset`. The model resets to
/// `cols x rows`, replays the payload, then continues with the bytes from `offset`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub offset: u64,
    pub reason: SnapshotReason,
    pub cols: u16,
    pub rows: u16,
    pub payload: SnapshotPayload,
}

/// Why the server sent a Snapshot. Append-only on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotReason {
    Subscribe,
    Overflow,
    Requested,
    Invalidated,
}

/// Snapshot encoding. Append-only on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotPayload {
    /// VT bytes that rebuild the active screen and recent history, plus the state
    /// the replay cannot carry; `state` overrides anything `ansi` set.
    VtReplay { ansi: Vec<u8>, state: StateRecord },
}

impl Snapshot {
    /// The replay bytes.
    pub fn ansi(&self) -> &[u8] {
        match &self.payload {
            SnapshotPayload::VtReplay { ansi, .. } => ansi,
        }
    }

    /// The authoritative state beside the replay.
    pub fn state(&self) -> &StateRecord {
        match &self.payload {
            SnapshotPayload::VtReplay { state, .. } => state,
        }
    }
}

/// Authoritative terminal state carried beside a Snapshot's replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateRecord {
    pub cols: u16,
    pub rows: u16,
    pub cell_width_px: u32,
    pub cell_height_px: u32,
    pub alternate_screen: bool,
    /// The replay is the alternate screen; the primary follows in a later Snapshot.
    pub primary_omitted: bool,
    pub cursor_x: u16,
    pub cursor_y: u16,
    pub cursor_visible: bool,
    pub cursor_blinking: bool,
    /// DECSCUSR shape, 0-6.
    pub cursor_style: u8,
    /// DEC private modes and whether each is set.
    pub modes: Vec<(u16, bool)>,
    pub kitty_keyboard_flags: u8,
    pub modify_other_keys: bool,
    pub default_fg: Option<[u8; 3]>,
    pub default_bg: Option<[u8; 3]>,
    pub cursor_color: Option<[u8; 3]>,
    /// Effective palette: 256 entries.
    pub palette: Vec<[u8; 3]>,
    /// Absolute index of the Snapshot's first history row.
    pub history_first_row: u64,
    /// Oldest absolute history row the server still retains.
    pub oldest_row: u64,
    pub history_epoch: u32,
    /// History rows this Snapshot carries, after the server's cell budget.
    pub history_rows_sent: u16,
    /// The clamped history window; the stream fetches the rest in chunks.
    pub window_rows: u16,
}

/// A terminal state change with no byte form, ordered within the stream.
/// Append-only on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamEvent {
    Resize {
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    },
    /// The effective default palette: exactly 256 entries.
    DefaultPalette { palette: Vec<[u8; 3]> },
    /// `None` when the host appearance is unknown.
    ColorScheme { light: Option<bool> },
    /// A DEC private mode set without bytes.
    Mode { mode: u16, enabled: bool },
}

/// History rows `first_row..before_row`, oldest first, as ANSI. Independent of
/// the Stream offset; a chunk from another `history_epoch` is stale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryChunk {
    pub before_row: u64,
    pub first_row: u64,
    /// Oldest absolute history row the server still retains.
    pub oldest_row: u64,
    pub history_epoch: u32,
    pub rows: u16,
    pub ansi: Vec<u8>,
}

/// Why the server ended a stream, as the wire says it. Append-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireEndReason {
    TakenOver,
    PaneExited,
    PaneNotFound,
    ServerShutdown,
    Detached,
    SnapshotTooLarge,
}

/// Render encoding the server's `Welcome` names; a stream connection must get `ByteStream`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum RenderEncoding {
    SemanticFrame,
    TerminalAnsi,
    ByteStream,
}

// ---- client-to-server ---------------------------------------------------------

const TAG_INPUT: u32 = 1;
const TAG_RESIZE: u32 = 3;
const TAG_DETACH: u32 = 4;
const TAG_STREAM_HELLO: u32 = 21;
const TAG_SNAPSHOT_REQUEST: u32 = 22;
const TAG_HISTORY_REQUEST: u32 = 23;

/// `ClientMessage::TerminalStreamHello`, field for field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StreamHello {
    pub version: u32,
    pub target: String,
    pub takeover: bool,
    pub cols: u16,
    pub rows: u16,
    pub cell_width_px: u32,
    pub cell_height_px: u32,
    pub history_rows: u16,
}

/// Bytes serialized as one length and one copy (serde would write a `&[u8]`
/// as a sequence, byte by byte); bincode encodes both the same way.
struct RawBytes<'a>(&'a [u8]);

impl Serialize for RawBytes<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.0)
    }
}

#[derive(Serialize)]
struct InputBody<'a> {
    data: RawBytes<'a>,
}

#[derive(Serialize)]
struct ResizeBody {
    cols: u16,
    rows: u16,
    cell_width_px: u32,
    cell_height_px: u32,
    pixel_mouse: bool,
}

#[derive(Serialize)]
struct SnapshotRequestBody {
    history_rows: u16,
}

#[derive(Serialize)]
struct HistoryRequestBody {
    before_row: u64,
    rows: u16,
}

fn config() -> bincode::config::Configuration {
    bincode::config::standard()
}

/// One whole frame in one buffer: room for the `u32 LE` length, `tag` as the
/// varint an enum variant index takes, then `body`'s fields, then the length
/// patched in. `body_len` is a capacity hint for the body.
fn encode_frame<T: Serialize>(tag: u32, body: &T, body_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + 5 + body_len);
    out.extend_from_slice(&[0; 4]);
    bincode::serde::encode_into_std_write(tag, &mut out, config()).expect("u32 always encodes");
    bincode::serde::encode_into_std_write(body, &mut out, config())
        .expect("plain fields always encode");
    let len = (out.len() - 4) as u32;
    out[..4].copy_from_slice(&len.to_le_bytes());
    out
}

/// The hello, framed.
pub(crate) fn encode_hello_frame(hello: &StreamHello) -> Vec<u8> {
    encode_frame(TAG_STREAM_HELLO, hello, 32 + hello.target.len())
}

/// A client message, framed. A resize carries no pixel geometry: the stream
/// client has no Kitty graphics, which the server reads as 0.
pub(crate) fn encode_client_frame(msg: &ClientMsg) -> Vec<u8> {
    match msg {
        ClientMsg::Input(data) => encode_frame(
            TAG_INPUT,
            &InputBody {
                data: RawBytes(data),
            },
            9 + data.len(),
        ),
        ClientMsg::Resize(size) => encode_frame(
            TAG_RESIZE,
            &ResizeBody {
                cols: size.cols,
                rows: size.rows,
                cell_width_px: 0,
                cell_height_px: 0,
                pixel_mouse: false,
            },
            16,
        ),
        ClientMsg::SnapshotRequest { history_rows } => encode_frame(
            TAG_SNAPSHOT_REQUEST,
            &SnapshotRequestBody {
                history_rows: *history_rows,
            },
            3,
        ),
        ClientMsg::HistoryRequest { before_row, rows } => encode_frame(
            TAG_HISTORY_REQUEST,
            &HistoryRequestBody {
                before_row: *before_row,
                rows: *rows,
            },
            12,
        ),
        ClientMsg::Detach => encode_frame(TAG_DETACH, &(), 0),
    }
}

/// The hello payload (unframed).
#[cfg(test)]
pub(crate) fn encode_hello(hello: &StreamHello) -> Vec<u8> {
    encode_hello_frame(hello).split_off(4)
}

/// A client message payload (unframed).
#[cfg(test)]
pub(crate) fn encode_client(msg: &ClientMsg) -> Vec<u8> {
    encode_client_frame(msg).split_off(4)
}

/// `[u32 LE length][payload]`.
#[cfg(test)]
pub(crate) fn frame(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend((payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

// ---- server-to-client ---------------------------------------------------------

const TAG_WELCOME: u32 = 0;
const TAG_SERVER_SHUTDOWN: u32 = 3;
const TAG_STREAM_SNAPSHOT: u32 = 21;
const TAG_STREAM_BYTES: u32 = 22;
const TAG_STREAM_EVENT: u32 = 23;
const TAG_STREAM_ENDED: u32 = 24;
const TAG_STREAM_HISTORY_CHUNK: u32 = 25;

/// The server messages a stream connection can receive, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ServerFrame {
    Welcome {
        version: u32,
        encoding: RenderEncoding,
        error: Option<String>,
    },
    Shutdown(Option<String>),
    Snapshot(Snapshot),
    Bytes {
        offset: u64,
        bytes: Vec<u8>,
    },
    Event {
        offset: u64,
        event: StreamEvent,
    },
    Ended(WireEndReason),
    History(HistoryChunk),
    /// A stream event this client cannot decode (a newer server's variant):
    /// the frame is length-prefixed, so it is skipped whole; `offset` still
    /// places it in the stream.
    UnknownEvent {
        offset: u64,
    },
    /// A message the stream client has no use for; its tag, payload skipped.
    Other(u32),
}

#[derive(Deserialize)]
struct WelcomeBody {
    version: u32,
    encoding: RenderEncoding,
    error: Option<String>,
}

#[derive(Deserialize)]
struct ShutdownBody {
    reason: Option<String>,
}

/// Borrows the bytes from the payload, so they are copied once, into the
/// message (serde would decode a `Vec<u8>` byte by byte).
#[derive(Deserialize)]
struct BytesBody<'a> {
    offset: u64,
    bytes: &'a [u8],
}

#[derive(Deserialize)]
struct EventBody {
    offset: u64,
    event: StreamEvent,
}

#[derive(Deserialize)]
struct EndedBody {
    reason: WireEndReason,
}

/// Decodes the body after the tag and insists every byte was used, like the
/// server's own `read_message`.
fn body<'a, T: Deserialize<'a>>(rest: &'a [u8]) -> Result<T, String> {
    let (value, used) =
        bincode::serde::borrow_decode_from_slice(rest, config()).map_err(|e| e.to_string())?;
    if used != rest.len() {
        return Err(format!(
            "decoded {used} of {} payload bytes; trailing bytes are not allowed",
            rest.len()
        ));
    }
    Ok(value)
}

/// Decodes one server payload (unframed).
pub(crate) fn decode_server(payload: &[u8]) -> Result<ServerFrame, String> {
    let (tag, used): (u32, usize) =
        bincode::serde::decode_from_slice(payload, config()).map_err(|e| e.to_string())?;
    let rest = &payload[used..];
    Ok(match tag {
        TAG_WELCOME => {
            let b: WelcomeBody = body(rest)?;
            ServerFrame::Welcome {
                version: b.version,
                encoding: b.encoding,
                error: b.error,
            }
        }
        TAG_SERVER_SHUTDOWN => ServerFrame::Shutdown(body::<ShutdownBody>(rest)?.reason),
        TAG_STREAM_SNAPSHOT => ServerFrame::Snapshot(body(rest)?),
        TAG_STREAM_BYTES => {
            let b: BytesBody = body(rest)?;
            ServerFrame::Bytes {
                offset: b.offset,
                bytes: b.bytes.to_vec(),
            }
        }
        TAG_STREAM_EVENT => match body::<EventBody>(rest) {
            Ok(b) => ServerFrame::Event {
                offset: b.offset,
                event: b.event,
            },
            // The offset leads the body; an event after it that does not
            // decode is skipped (the frame's length bounds it), not fatal.
            Err(e) => {
                let (offset, _): (u64, usize) =
                    bincode::serde::decode_from_slice(rest, config()).map_err(|_| e)?;
                ServerFrame::UnknownEvent { offset }
            }
        },
        TAG_STREAM_ENDED => ServerFrame::Ended(body::<EndedBody>(rest)?.reason),
        TAG_STREAM_HISTORY_CHUNK => ServerFrame::History(body(rest)?),
        other => ServerFrame::Other(other),
    })
}

#[cfg(test)]
pub(crate) mod fixtures;

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;
    use crate::Size;

    fn decode(fixture: &str) -> ServerFrame {
        decode_server(&hex(fixture)).unwrap()
    }

    // The fork's test sample snapshot, rebuilt with the mirrored types.
    fn sample_snapshot() -> Snapshot {
        Snapshot {
            offset: 1 << 40,
            reason: SnapshotReason::Subscribe,
            cols: 120,
            rows: 40,
            payload: SnapshotPayload::VtReplay {
                ansi: b"\x1b[0mhello\r\n\x1b[?25l".to_vec(),
                state: StateRecord {
                    cols: 120,
                    rows: 40,
                    cell_width_px: 9,
                    cell_height_px: 18,
                    alternate_screen: true,
                    primary_omitted: true,
                    cursor_x: 5,
                    cursor_y: 39,
                    cursor_visible: false,
                    cursor_blinking: true,
                    cursor_style: 6,
                    modes: vec![(1, true), (25, false), (2004, true)],
                    kitty_keyboard_flags: 0b1_1111,
                    modify_other_keys: true,
                    default_fg: Some([220, 221, 222]),
                    default_bg: None,
                    cursor_color: Some([1, 2, 3]),
                    palette: (0..=255u8)
                        .map(|i| [i, i.wrapping_mul(3), 255 - i])
                        .collect(),
                    history_first_row: u64::MAX - 7,
                    oldest_row: 42,
                    history_epoch: 3,
                    history_rows_sent: 500,
                    window_rows: 10_000,
                },
            },
        }
    }

    // Every client message the stream sends encodes to exactly the bytes the
    // server's own types produce, so the server decodes what the client meant.
    #[test]
    fn client_messages_match_the_server_encoding() {
        let hello = StreamHello {
            version: PROTOCOL_VERSION,
            target: "w1:p1".into(),
            takeover: true,
            cols: 120,
            rows: 40,
            cell_width_px: 9,
            cell_height_px: 18,
            history_rows: 500,
        };
        assert_eq!(encode_hello(&hello), hex(CLIENT_STREAM_HELLO));
        assert_eq!(
            encode_client(&ClientMsg::Input(b"ls\r\x1b[A".to_vec())),
            hex(CLIENT_INPUT)
        );
        assert_eq!(
            encode_client(&ClientMsg::Resize(Size::new(200, 60))),
            // The fixture carries 9x18 cell pixels; the client sends 0x0. Only
            // those two varint bytes differ.
            {
                let mut b = hex(CLIENT_RESIZE);
                b[3] = 0;
                b[4] = 0;
                b
            }
        );
        assert_eq!(encode_client(&ClientMsg::Detach), hex(CLIENT_DETACH));
        assert_eq!(
            encode_client(&ClientMsg::SnapshotRequest { history_rows: 700 }),
            hex(CLIENT_SNAPSHOT_REQUEST)
        );
        assert_eq!(
            encode_client(&ClientMsg::HistoryRequest {
                before_row: 1_000_500,
                rows: HISTORY_CHUNK_ROWS_MAX
            }),
            hex(CLIENT_HISTORY_REQUEST)
        );
    }

    // Every server message a stream connection receives decodes from the
    // server's bytes into the same values, field for field.
    #[test]
    fn server_messages_decode_from_the_server_encoding() {
        assert_eq!(
            decode(SERVER_WELCOME_STREAM),
            ServerFrame::Welcome {
                version: 22,
                encoding: RenderEncoding::ByteStream,
                error: None
            }
        );
        assert_eq!(
            decode(SERVER_WELCOME_ERROR),
            ServerFrame::Welcome {
                version: 22,
                encoding: RenderEncoding::ByteStream,
                error: Some("client version 21 is older".into())
            }
        );
        assert_eq!(
            decode(SERVER_SHUTDOWN),
            ServerFrame::Shutdown(Some(
                "terminal already has a controller; retry with takeover".into()
            ))
        );
        assert_eq!(decode(SERVER_SHUTDOWN_NONE), ServerFrame::Shutdown(None));
        assert_eq!(
            decode(SERVER_SNAPSHOT),
            ServerFrame::Snapshot(sample_snapshot())
        );
        assert_eq!(
            decode(SERVER_BYTES),
            ServerFrame::Bytes {
                offset: u64::MAX - 3,
                bytes: (0..=255u8).collect()
            }
        );
        let events = [
            (
                SERVER_EVENT_RESIZE,
                77,
                StreamEvent::Resize {
                    cols: 200,
                    rows: 60,
                    cell_width_px: 9,
                    cell_height_px: 18,
                },
            ),
            (
                SERVER_EVENT_PALETTE,
                78,
                StreamEvent::DefaultPalette {
                    palette: vec![[9, 8, 7]; 256],
                },
            ),
            (
                SERVER_EVENT_SCHEME_NONE,
                79,
                StreamEvent::ColorScheme { light: None },
            ),
            (
                SERVER_EVENT_SCHEME_LIGHT,
                80,
                StreamEvent::ColorScheme { light: Some(true) },
            ),
            (
                SERVER_EVENT_MODE,
                300,
                StreamEvent::Mode {
                    mode: 2004,
                    enabled: false,
                },
            ),
        ];
        for (fixture, offset, event) in events {
            assert_eq!(decode(fixture), ServerFrame::Event { offset, event });
        }
        let ended = [
            (SERVER_ENDED_0, WireEndReason::TakenOver),
            (SERVER_ENDED_1, WireEndReason::PaneExited),
            (SERVER_ENDED_2, WireEndReason::PaneNotFound),
            (SERVER_ENDED_3, WireEndReason::ServerShutdown),
            (SERVER_ENDED_4, WireEndReason::Detached),
            (SERVER_ENDED_5, WireEndReason::SnapshotTooLarge),
        ];
        for (fixture, reason) in ended {
            assert_eq!(decode(fixture), ServerFrame::Ended(reason));
        }
        assert_eq!(
            decode(SERVER_HISTORY_CHUNK),
            ServerFrame::History(HistoryChunk {
                before_row: 1_000_500,
                first_row: 1_000_000,
                oldest_row: 12,
                history_epoch: u32::MAX,
                rows: 3,
                ansi: b"row\r\nrow\r\nrow\r\n".to_vec(),
            })
        );
        assert_eq!(
            decode(SERVER_HISTORY_CHUNK_EMPTY),
            ServerFrame::History(HistoryChunk {
                before_row: 3,
                first_row: 3,
                oldest_row: 3,
                history_epoch: 0,
                rows: 0,
                ansi: Vec::new(),
            })
        );
        // A legacy message the stream does not use is recognised and skipped.
        assert_eq!(decode(SERVER_ENDPOINT_CONTROL), ServerFrame::Other(20));
    }

    // An event this client does not know (a newer variant) decodes as one to
    // skip, at its offset; an event frame without even an offset does not.
    #[test]
    fn an_unknown_event_variant_is_skipped_at_its_offset() {
        let mut payload = Vec::new();
        bincode::serde::encode_into_std_write(TAG_STREAM_EVENT, &mut payload, config()).unwrap();
        bincode::serde::encode_into_std_write(79u64, &mut payload, config()).unwrap();
        // Variant 99, with a field of its own.
        bincode::serde::encode_into_std_write(99u32, &mut payload, config()).unwrap();
        bincode::serde::encode_into_std_write(7u16, &mut payload, config()).unwrap();
        assert_eq!(
            decode_server(&payload),
            Ok(ServerFrame::UnknownEvent { offset: 79 })
        );
        let mut bare = Vec::new();
        bincode::serde::encode_into_std_write(TAG_STREAM_EVENT, &mut bare, config()).unwrap();
        assert!(decode_server(&bare).is_err());
    }

    // A payload with trailing bytes is a protocol violation, as on the server.
    #[test]
    fn trailing_bytes_are_rejected() {
        let mut bytes = hex(SERVER_ENDED_0);
        bytes.push(0);
        assert!(decode_server(&bytes).is_err());
        assert!(decode_server(&[]).is_err());
    }

    // Framing is a u32 little-endian length, then the payload.
    #[test]
    fn frame_prefixes_the_length() {
        assert_eq!(frame(&[4]), vec![1, 0, 0, 0, 4]);
    }
}
