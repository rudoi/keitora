//! `ReplayPort`: plays a recorded `.kstream` back as a stream, for parity runs
//! and benchmarks.
//!
//! A `.kstream` is one pane's PTY output as the perf tap recorded it: `Bytes`
//! records back to back, each `u32 LE length` (of everything after it), a tag
//! byte `10`, `u32 pane`, `u64 end_offset` (the Stream offset after the data),
//! `u64 server_qpc` (the server's performance counter when it pushed the
//! record), then the data. It carries no Snapshot, so every link starts with an
//! empty one at the first record's offset, and then sends each record's bytes
//! at its offset. After the last record the link stays quiet until closed, like
//! an idle pane. Client messages are accepted and dropped.

use std::io;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::stream::port::{ClientMsg, Link, LinkError, LinkMsg, Sleeper, StreamPort};
use crate::stream::wire::{Snapshot, SnapshotPayload, SnapshotReason, StateRecord};
use crate::stream::{lock, wait_while, PaneId, Size};

/// The `Bytes` record tag.
const TAG_BYTES: u8 = 10;
/// Pane, end offset and counter, after the tag.
const HEADER_LEN: usize = 4 + 8 + 8;
/// Largest record length the tap accepts.
const MAX_RECORD_LEN: usize = 16 * 1024 * 1024;

/// One recorded chunk of a pane's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KstreamRecord {
    /// The tap's pane number.
    pub pane: u32,
    /// The Stream offset after `data`.
    pub end_offset: u64,
    /// The server's performance counter when it pushed the record.
    pub server_qpc: u64,
    pub data: Vec<u8>,
}

impl KstreamRecord {
    /// The Stream offset of `data`'s first byte.
    pub fn start_offset(&self) -> u64 {
        self.end_offset.saturating_sub(self.data.len() as u64)
    }
}

/// Encodes `records` as a `.kstream`.
pub fn encode_kstream(records: &[KstreamRecord]) -> Vec<u8> {
    let mut out = Vec::new();
    for r in records {
        out.extend(((1 + HEADER_LEN + r.data.len()) as u32).to_le_bytes());
        out.push(TAG_BYTES);
        out.extend(r.pane.to_le_bytes());
        out.extend(r.end_offset.to_le_bytes());
        out.extend(r.server_qpc.to_le_bytes());
        out.extend_from_slice(&r.data);
    }
    out
}

/// Decodes a `.kstream`. Only `Bytes` records are allowed, each whole.
pub fn parse_kstream(bytes: &[u8]) -> Result<Vec<KstreamRecord>, String> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < bytes.len() {
        let len = bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or_else(|| format!("record {} is cut off in its length", out.len()))?;
        if len == 0 || len > MAX_RECORD_LEN {
            return Err(format!("record {} has length {len}", out.len()));
        }
        let body = bytes
            .get(at + 4..at + 4 + len)
            .ok_or_else(|| format!("record {} is cut off", out.len()))?;
        if body[0] != TAG_BYTES {
            return Err(format!(
                "record {} has tag {}; a recording holds only Bytes records",
                out.len(),
                body[0]
            ));
        }
        let rest = &body[1..];
        if rest.len() < HEADER_LEN {
            return Err(format!("record {} is shorter than its header", out.len()));
        }
        let u64_at = |i: usize| {
            let mut a = [0u8; 8];
            a.copy_from_slice(&rest[i..i + 8]);
            u64::from_le_bytes(a)
        };
        out.push(KstreamRecord {
            pane: u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]),
            end_offset: u64_at(4),
            server_qpc: u64_at(12),
            data: rest[HEADER_LEN..].to_vec(),
        });
        at += 4 + len;
    }
    Ok(out)
}

/// Checks that `records` are one pane's contiguous output: every record starts
/// where the previous one ended.
fn check_chain(records: &[KstreamRecord]) -> Result<(), String> {
    let Some(first) = records.first() else {
        return Ok(());
    };
    if first.end_offset < first.data.len() as u64 {
        return Err("record 0 ends before its own data".to_owned());
    }
    for (i, pair) in records.windows(2).enumerate() {
        let (a, b) = (&pair[0], &pair[1]);
        if b.pane != a.pane {
            return Err(format!(
                "record {} is pane {}, not {}",
                i + 1,
                b.pane,
                a.pane
            ));
        }
        if b.end_offset < b.data.len() as u64 || b.start_offset() != a.end_offset {
            return Err(format!(
                "record {} starts at {}, expected {}",
                i + 1,
                b.start_offset(),
                a.end_offset
            ));
        }
    }
    Ok(())
}

/// Plays a recording back. Every `open` starts it from the beginning.
pub struct ReplayPort {
    records: Arc<Vec<KstreamRecord>>,
    /// Performance counter ticks per second; `None` plays as fast as possible.
    qpc_hz: Option<u64>,
    sleeper: Option<Arc<dyn Sleeper>>,
}

impl ReplayPort {
    /// A port over decoded records, which must be one pane's contiguous output.
    pub fn new(records: Vec<KstreamRecord>) -> Result<Self, String> {
        check_chain(&records)?;
        Ok(Self {
            records: Arc::new(records),
            qpc_hz: None,
            sleeper: None,
        })
    }

    /// A port over the bytes of a `.kstream`.
    pub fn from_kstream(bytes: &[u8]) -> Result<Self, String> {
        Self::new(parse_kstream(bytes)?)
    }

    /// A port over a `.kstream` file.
    pub fn open_file(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::from_kstream(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Paces the records by their recorded counter, at `qpc_hz` ticks per
    /// second (the recording machine's performance counter frequency).
    pub fn paced(mut self, qpc_hz: u64) -> Self {
        self.qpc_hz = Some(qpc_hz.max(1));
        self
    }

    /// Every pacing wait goes through `sleeper` instead of the clock.
    pub fn with_sleeper(mut self, sleeper: Arc<dyn Sleeper>) -> Self {
        self.sleeper = Some(sleeper);
        self
    }

    /// The recorded records.
    pub fn records(&self) -> &[KstreamRecord] {
        &self.records
    }

    /// The wait before record `i`, from the counter delta to record `i - 1`.
    fn delay_before(&self, i: usize) -> Duration {
        match (self.qpc_hz, i.checked_sub(1)) {
            (Some(hz), Some(prev)) => {
                let ticks = self.records[i]
                    .server_qpc
                    .saturating_sub(self.records[prev].server_qpc);
                let nanos = u128::from(ticks) * 1_000_000_000 / u128::from(hz);
                Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
            }
            _ => Duration::ZERO,
        }
    }
}

/// The empty Snapshot a replay starts from.
fn blank_snapshot(offset: u64, size: Size) -> Snapshot {
    Snapshot {
        offset,
        reason: SnapshotReason::Subscribe,
        cols: size.cols,
        rows: size.rows,
        payload: SnapshotPayload::VtReplay {
            ansi: Vec::new(),
            state: StateRecord {
                cols: size.cols,
                rows: size.rows,
                cell_width_px: 0,
                cell_height_px: 0,
                alternate_screen: false,
                primary_omitted: false,
                cursor_x: 0,
                cursor_y: 0,
                cursor_visible: true,
                cursor_blinking: false,
                cursor_style: 0,
                modes: Vec::new(),
                kitty_keyboard_flags: 0,
                modify_other_keys: false,
                default_fg: None,
                default_bg: None,
                cursor_color: None,
                palette: Vec::new(),
                history_first_row: 0,
                oldest_row: 0,
                history_epoch: 0,
                history_rows_sent: 0,
                window_rows: 0,
            },
        },
    }
}

impl StreamPort for ReplayPort {
    fn open(
        &self,
        _pane: &PaneId,
        size: Size,
        _history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError> {
        let offset = self.records.first().map_or(0, KstreamRecord::start_offset);
        let delays = (0..self.records.len())
            .map(|i| self.delay_before(i))
            .collect();
        Ok(Box::new(ReplayLink {
            records: self.records.clone(),
            delays,
            sleeper: self.sleeper.clone(),
            state: Mutex::new(Cursor {
                snapshot: Some(blank_snapshot(offset, Size::new(size.cols, size.rows))),
                next: 0,
                closed: false,
            }),
            woken: Condvar::new(),
        }))
    }
}

struct Cursor {
    snapshot: Option<Snapshot>,
    next: usize,
    closed: bool,
}

struct ReplayLink {
    records: Arc<Vec<KstreamRecord>>,
    delays: Vec<Duration>,
    sleeper: Option<Arc<dyn Sleeper>>,
    state: Mutex<Cursor>,
    woken: Condvar,
}

impl ReplayLink {
    fn lock(&self) -> MutexGuard<'_, Cursor> {
        lock(&self.state)
    }
}

impl Link for ReplayLink {
    fn recv(&self) -> Result<LinkMsg, LinkError> {
        let mut st = self.lock();
        if st.closed {
            return Err(LinkError::Closed);
        }
        if let Some(snapshot) = st.snapshot.take() {
            return Ok(LinkMsg::Snapshot(snapshot));
        }
        let i = st.next;
        let Some(record) = self.records.get(i) else {
            // Played out: quiet until closed.
            let _st = wait_while(&self.woken, st, None, |st| !st.closed);
            return Err(LinkError::Closed);
        };
        let delay = self.delays[i];
        if !delay.is_zero() {
            match &self.sleeper {
                Some(sleeper) => {
                    drop(st);
                    sleeper.sleep(delay);
                    st = self.lock();
                }
                None => {
                    st = wait_while(&self.woken, st, Some(delay), |st| !st.closed);
                }
            }
            if st.closed {
                return Err(LinkError::Closed);
            }
        }
        st.next = i + 1;
        Ok(LinkMsg::Bytes {
            offset: record.start_offset(),
            bytes: record.data.clone(),
        })
    }

    fn send(&self, _msg: ClientMsg) -> Result<(), LinkError> {
        if self.lock().closed {
            Err(LinkError::Closed)
        } else {
            Ok(())
        }
    }

    fn close(&self) {
        self.lock().closed = true;
        self.woken.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(end_offset: u64, server_qpc: u64, data: &[u8]) -> KstreamRecord {
        KstreamRecord {
            pane: 7,
            end_offset,
            server_qpc,
            data: data.to_vec(),
        }
    }

    // The encoding round-trips, and is the tap's: length of everything after
    // the length field, tag 10, then little-endian fields.
    #[test]
    fn kstream_round_trips_in_the_tap_encoding() {
        let records = vec![rec(2, 100, b"ab"), rec(3, 150, b"c")];
        let bytes = encode_kstream(&records);
        assert_eq!(&bytes[..5], &[23, 0, 0, 0, TAG_BYTES]);
        assert_eq!(&bytes[5..9], &7u32.to_le_bytes());
        assert_eq!(&bytes[9..17], &2u64.to_le_bytes());
        assert_eq!(&bytes[17..25], &100u64.to_le_bytes());
        assert_eq!(&bytes[25..27], b"ab");
        assert_eq!(parse_kstream(&bytes).unwrap(), records);
    }

    // A cut-off file, another record kind or an absurd length is refused, not
    // half-played.
    #[test]
    fn malformed_recordings_are_refused() {
        let bytes = encode_kstream(&[rec(2, 0, b"ab")]);
        assert!(parse_kstream(&bytes[..bytes.len() - 1]).is_err());
        assert!(parse_kstream(&bytes[..3]).is_err());
        let mut other = bytes.clone();
        other[4] = 11;
        assert!(parse_kstream(&other).is_err());
        assert!(parse_kstream(&[0, 0, 0, 0]).is_err());
        assert!(parse_kstream(&((MAX_RECORD_LEN + 1) as u32).to_le_bytes()).is_err());
        assert!(parse_kstream(&[]).unwrap().is_empty());
    }

    // Only one pane's contiguous output can be replayed: a gap, an overlap or
    // a second pane would replay bytes the server never sent in that order.
    #[test]
    fn records_must_chain() {
        assert!(ReplayPort::new(vec![rec(5, 0, b"ab"), rec(7, 0, b"cd")]).is_ok());
        assert!(ReplayPort::new(vec![rec(5, 0, b"ab"), rec(8, 0, b"cd")]).is_err());
        assert!(ReplayPort::new(vec![rec(5, 0, b"ab"), rec(6, 0, b"cd")]).is_err());
        let mut other = rec(7, 0, b"cd");
        other.pane = 8;
        assert!(ReplayPort::new(vec![rec(5, 0, b"ab"), other]).is_err());
        assert!(ReplayPort::new(vec![rec(1, 0, b"ab")]).is_err());
        assert!(ReplayPort::new(Vec::new()).is_ok());
    }

    struct Recorder(Mutex<Vec<Duration>>);

    impl Sleeper for Recorder {
        fn sleep(&self, duration: Duration) {
            self.0.lock().unwrap().push(duration);
        }
    }

    // A link starts with an empty Snapshot at the first record's offset and
    // the hello's size, then the records at their offsets, paced by the
    // counter deltas; played out, it is quiet until closed.
    #[test]
    fn a_link_replays_the_records_paced_by_the_counter() {
        let sleeps = Arc::new(Recorder(Mutex::new(Vec::new())));
        let port = ReplayPort::new(vec![
            rec(12, 1_000, b"ab"),
            rec(13, 1_500, b"c"),
            rec(15, 1_500, b"de"),
        ])
        .unwrap()
        .paced(10_000)
        .with_sleeper(sleeps.clone());
        let link = Arc::<dyn Link>::from(
            port.open(&PaneId("p".into()), Size::new(80, 24), 0)
                .unwrap(),
        );
        match link.recv().unwrap() {
            LinkMsg::Snapshot(s) => {
                assert_eq!((s.offset, s.cols, s.rows), (10, 80, 24));
                assert!(s.ansi().is_empty());
            }
            other => panic!("{other:?}"),
        }
        let mut got = Vec::new();
        for _ in 0..3 {
            match link.recv().unwrap() {
                LinkMsg::Bytes { offset, bytes } => got.push((offset, bytes)),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(
            got,
            vec![
                (10, b"ab".to_vec()),
                (12, b"c".to_vec()),
                (13, b"de".to_vec())
            ]
        );
        // 500 ticks at 10 kHz is 50 ms; equal counters need no wait.
        assert_eq!(*sleeps.0.lock().unwrap(), vec![Duration::from_millis(50)]);
        assert_eq!(link.send(ClientMsg::Detach), Ok(()));
        let closer = {
            let link = link.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                link.close();
            })
        };
        assert_eq!(link.recv(), Err(LinkError::Closed));
        closer.join().unwrap();
        assert_eq!(link.send(ClientMsg::Detach), Err(LinkError::Closed));
    }
}
