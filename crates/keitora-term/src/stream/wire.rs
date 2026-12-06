//! The decoded stream payloads: what the stream hands its `Screen` sink and
//! what a port delivers. The mirror of keitora-herdr's client protocol that
//! encodes and decodes them is in `codec`.

use serde::{Deserialize, Serialize};

#[cfg(feature = "herdr")]
pub(crate) mod codec;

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
