//! `MemServer`, a scripted in-memory stream server, and `MemPort`, the port that
//! opens links to it. Tests drive the server (push bytes, inject faults) and
//! compare what a `Screen` ends up with against the server's true byte sequence.
//!
//! The server keeps every byte it has pushed. Its Snapshot is a toy one: the
//! replay is that whole sequence, so a `Screen` that replays the last Snapshot
//! and appends every fed byte must hold exactly the true sequence.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use crate::stream::port::{ClientMsg, Link, LinkError, LinkMsg, StreamPort};
use crate::stream::wire::{
    HistoryChunk, Snapshot, SnapshotPayload, SnapshotReason, StateRecord, StreamEvent,
    WireEndReason, HISTORY_CHUNK_ROWS_MAX,
};
use crate::stream::{lock, wait_while, PaneId, Size};

/// A scripted far end. Cheap to clone; clones share one server.
#[derive(Clone)]
pub struct MemServer {
    inner: Arc<Inner>,
}

/// Opens links to a [`MemServer`].
pub struct MemPort {
    inner: Arc<Inner>,
}

struct Inner {
    state: Mutex<ServerState>,
}

struct ScriptedHistory {
    /// Absolute rows `0..total` have scrolled into history.
    total: u64,
    window: u16,
    budget_rows: u16,
    oldest: u64,
}

struct ServerState {
    bytes: Vec<u8>,
    /// Length of `bytes` when this server process started: offsets count from here.
    base: usize,
    events: Vec<StreamEvent>,
    size: Size,
    link: Option<Arc<LinkQueue>>,
    pane_exists: bool,
    fail_opens: u32,
    incompatible: Option<String>,
    window: u16,
    history: Option<ScriptedHistory>,
    history_epoch: u32,
    hold_history: bool,
    held: VecDeque<(u64, u16, u32)>,
    hold_resizes: bool,
    held_resizes: VecDeque<Size>,
    last_snapshot: Option<Snapshot>,
    events_at_last_snapshot: usize,
    input: Vec<u8>,
    input_messages: usize,
    resizes: Vec<Size>,
    hellos: Vec<(Size, u16)>,
    snapshot_requests: usize,
    history_requests: Vec<(u64, u16)>,
    opens: usize,
    /// The cursor the Snapshot's state record carries (`x`, `y`), as the
    /// script last set it.
    cursor: (u16, u16),
}

/// The server-to-client messages of one link.
struct LinkQueue {
    q: Mutex<QueueState>,
    ready: Condvar,
}

struct QueueState {
    msgs: VecDeque<LinkMsg>,
    /// Messages `recv` has handed out.
    delivered: u64,
    /// A `recv` is blocked on the empty queue: the client took everything.
    waiting: bool,
    /// No more messages will be added; `recv` drains what is queued, then fails.
    finished: bool,
    /// Ended at once; `recv` fails immediately.
    closed: bool,
}

impl LinkQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            q: Mutex::new(QueueState {
                msgs: VecDeque::new(),
                delivered: 0,
                waiting: false,
                finished: false,
                closed: false,
            }),
            ready: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, QueueState> {
        lock(&self.q)
    }

    fn push(&self, msg: LinkMsg) {
        let mut q = self.lock();
        if !q.finished && !q.closed {
            q.msgs.push_back(msg);
            self.ready.notify_all();
        }
    }

    /// Drops every message not yet received (a server lane reset).
    fn clear(&self) {
        self.lock().msgs.clear();
    }

    fn finish(&self) {
        self.lock().finished = true;
        self.ready.notify_all();
    }

    fn close(&self) {
        let mut q = self.lock();
        q.closed = true;
        q.msgs.clear();
        self.ready.notify_all();
    }

    fn is_closed(&self) -> bool {
        let q = self.lock();
        q.closed || q.finished
    }
}

impl ServerState {
    fn offset(&self) -> u64 {
        (self.bytes.len() - self.base) as u64
    }

    fn snapshot(&self, reason: SnapshotReason) -> Snapshot {
        let (first, oldest, sent, window) = match &self.history {
            Some(h) => {
                let window = h.window.min(self.window);
                let retained = h.total - h.oldest;
                let sent = u64::from(window.min(h.budget_rows)).min(retained);
                (h.total - sent, h.oldest, sent as u16, window)
            }
            None => (0, 0, 0, 0),
        };
        Snapshot {
            offset: self.offset(),
            reason,
            cols: self.size.cols,
            rows: self.size.rows,
            payload: SnapshotPayload::VtReplay {
                ansi: self.bytes.clone(),
                state: StateRecord {
                    cols: self.size.cols,
                    rows: self.size.rows,
                    cell_width_px: 0,
                    cell_height_px: 0,
                    alternate_screen: false,
                    primary_omitted: false,
                    cursor_x: self.cursor.0,
                    cursor_y: self.cursor.1,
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
                    history_first_row: first,
                    oldest_row: oldest,
                    history_epoch: self.history_epoch,
                    history_rows_sent: sent,
                    window_rows: window,
                },
            },
        }
    }

    fn send_snapshot(&mut self, reason: SnapshotReason) {
        if let Some(link) = self.link.clone() {
            // Like the server's lane reset: whatever was not delivered is dropped.
            link.clear();
            let snapshot = self.snapshot(reason);
            self.last_snapshot = Some(snapshot.clone());
            self.events_at_last_snapshot = self.events.len();
            link.push(LinkMsg::Snapshot(snapshot));
        }
    }

    fn push_event(&mut self, event: StreamEvent) {
        if let StreamEvent::Resize { cols, rows, .. } = event {
            self.size = Size::new(cols, rows);
            self.history_epoch = self.history_epoch.wrapping_add(1);
        }
        self.events.push(event.clone());
        if let Some(link) = &self.link {
            link.push(LinkMsg::Event {
                offset: self.offset(),
                event,
            });
        }
    }

    /// A client's resize request takes effect: the Pane changes size (an
    /// identical size changes nothing and sends no event, as on the server).
    fn apply_resize(&mut self, size: Size) {
        if size != self.size {
            self.push_event(StreamEvent::Resize {
                cols: size.cols,
                rows: size.rows,
                cell_width_px: 0,
                cell_height_px: 0,
            });
        }
    }

    fn end_link(&mut self, msg: LinkMsg) {
        if let Some(link) = self.link.take() {
            link.push(msg);
            link.finish();
        }
    }

    fn answer_history(&mut self, before_row: u64, rows: u16, epoch: u32) {
        let rows = u64::from(rows.min(HISTORY_CHUNK_ROWS_MAX));
        let (oldest, total) = self
            .history
            .as_ref()
            .map_or((0, 0), |h| (h.oldest, h.total));
        let before = before_row.min(total);
        let first = before.saturating_sub(rows).max(oldest);
        let count = before.saturating_sub(first);
        let ansi = (first..first + count)
            .flat_map(|row| format!("row {row}\r\n").into_bytes())
            .collect();
        let chunk = HistoryChunk {
            before_row,
            first_row: if count == 0 { before_row } else { first },
            oldest_row: oldest,
            history_epoch: epoch,
            rows: count as u16,
            ansi,
        };
        if let Some(link) = &self.link {
            link.push(LinkMsg::History(chunk));
        }
    }

    fn is_current(&self, link: &Arc<LinkQueue>) -> bool {
        self.link.as_ref().is_some_and(|l| Arc::ptr_eq(l, link))
    }
}

impl MemServer {
    /// A server with one Pane of `size` and no output yet.
    pub fn new(size: Size) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(ServerState {
                    bytes: Vec::new(),
                    base: 0,
                    events: Vec::new(),
                    size,
                    link: None,
                    pane_exists: true,
                    fail_opens: 0,
                    incompatible: None,
                    window: 0,
                    history: None,
                    history_epoch: 0,
                    hold_history: false,
                    held: VecDeque::new(),
                    hold_resizes: false,
                    held_resizes: VecDeque::new(),
                    last_snapshot: None,
                    events_at_last_snapshot: 0,
                    input: Vec::new(),
                    input_messages: 0,
                    resizes: Vec::new(),
                    hellos: Vec::new(),
                    snapshot_requests: 0,
                    history_requests: Vec::new(),
                    opens: 0,
                    cursor: (0, 0),
                }),
            }),
        }
    }

    pub fn port(&self) -> Arc<MemPort> {
        Arc::new(MemPort {
            inner: self.inner.clone(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, ServerState> {
        lock(&self.inner.state)
    }

    /// The Pane wrote `bytes`.
    pub fn push(&self, bytes: &[u8]) {
        let mut st = self.lock();
        let offset = st.offset();
        st.bytes.extend_from_slice(bytes);
        if let Some(link) = &st.link {
            link.push(LinkMsg::Bytes {
                offset,
                bytes: bytes.to_vec(),
            });
        }
    }

    /// An ordered event at the current offset. A `Resize` also changes the
    /// server's size and history epoch, as on the real server.
    pub fn event(&self, event: StreamEvent) {
        self.lock().push_event(event);
    }

    /// An event this client cannot decode (a newer server's variant), at the
    /// current offset; the true sequence and the events are unchanged.
    pub fn unknown_event(&self) {
        let st = self.lock();
        if let Some(link) = &st.link {
            link.push(LinkMsg::UnknownEvent {
                offset: st.offset(),
            });
        }
    }

    /// Loses one byte: it joins the true sequence but is never sent, so the
    /// next bytes or event skip an offset.
    pub fn gap(&self) {
        self.lock().bytes.push(b'~');
    }

    /// Server-side overflow: undelivered messages are dropped and a Snapshot
    /// with reason `Overflow` follows.
    pub fn overflow(&self) {
        self.lock().send_snapshot(SnapshotReason::Overflow);
    }

    /// Another client took the Pane over.
    pub fn takeover(&self) {
        self.lock()
            .end_link(LinkMsg::Ended(WireEndReason::TakenOver));
    }

    /// The Pane's process exited; the Pane is gone afterwards.
    /// Where the Pane's cursor is now (0-based column `x`, row `y`): the
    /// Snapshot's state record carries it, as a real server's does (the replay
    /// alone cannot, since the record is applied on top of it).
    pub fn set_cursor(&self, x: u16, y: u16) {
        self.lock().cursor = (x, y);
    }

    pub fn exit(&self) {
        let mut st = self.lock();
        st.end_link(LinkMsg::Ended(WireEndReason::PaneExited));
        st.pane_exists = false;
    }

    /// The server ended the stream with the wire reason "detach".
    pub fn detach(&self) {
        self.lock()
            .end_link(LinkMsg::Ended(WireEndReason::Detached));
    }

    /// The server shut the connection down with `reason`.
    pub fn shutdown(&self, reason: Option<&str>) {
        self.lock()
            .end_link(LinkMsg::Shutdown(reason.map(str::to_owned)));
    }

    /// The server restarts: the link drops with nothing more delivered and
    /// offsets count from zero again. With `keep_pane = false` the Pane is gone,
    /// so the next `open` returns `NotFound`.
    pub fn restart(&self, keep_pane: bool) {
        let mut st = self.lock();
        if let Some(link) = st.link.take() {
            link.close();
        }
        st.base = st.bytes.len();
        st.pane_exists = keep_pane;
    }

    /// The next `n` opens fail with `Io`.
    pub fn fail_opens(&self, n: u32) {
        self.lock().fail_opens = n;
    }

    /// Every later open answers the hello with `Incompatible(msg)`.
    pub fn incompatible(&self, msg: &str) {
        self.lock().incompatible = Some(msg.to_owned());
    }

    /// A retained history of `rows` rows; a Snapshot carries
    /// `min(window, budget_rows)` of them (and never more than the hello's
    /// window); history requests get the rows asked for, clamped to 500.
    pub fn history(&self, rows: u64, window: u16, budget_rows: u16) {
        self.lock().history = Some(ScriptedHistory {
            total: rows,
            window,
            budget_rows,
            oldest: 0,
        });
    }

    /// The scrollback cap drops the oldest `n` history rows.
    pub fn evict(&self, n: u64) {
        if let Some(h) = &mut self.lock().history {
            h.oldest = (h.oldest + n).min(h.total);
        }
    }

    /// While on, history requests are recorded but not answered until
    /// [`MemServer::answer_history`]. Each held request is answered with the
    /// history epoch it arrived in, like a chunk built before a later resize.
    pub fn hold_history(&self, on: bool) {
        self.lock().hold_history = on;
    }

    /// Answers the oldest held history request; false if none is held.
    pub fn answer_history(&self) -> bool {
        let mut st = self.lock();
        match st.held.pop_front() {
            Some((before_row, rows, epoch)) => {
                st.answer_history(before_row, rows, epoch);
                true
            }
            None => false,
        }
    }

    /// While on, resize requests are recorded but take effect (and are
    /// confirmed) only on [`MemServer::answer_resize`], like a server that has
    /// not got to them yet.
    pub fn hold_resizes(&self, on: bool) {
        self.lock().hold_resizes = on;
    }

    /// Applies the oldest held resize request; false if none is held.
    pub fn answer_resize(&self) -> bool {
        let mut st = self.lock();
        match st.held_resizes.pop_front() {
            Some(size) => {
                st.apply_resize(size);
                true
            }
            None => false,
        }
    }

    /// The Pane's size now.
    pub fn size(&self) -> Size {
        self.lock().size
    }

    /// Every `Input` byte the client sent, in order.
    pub fn input(&self) -> Vec<u8> {
        self.lock().input.clone()
    }

    /// How many `Input` messages arrived.
    pub fn input_messages(&self) -> usize {
        self.lock().input_messages
    }

    /// Every `Resize` request that arrived, in order.
    pub fn resizes(&self) -> Vec<Size> {
        self.lock().resizes.clone()
    }

    /// Size and history window of every accepted hello, in order.
    pub fn hellos(&self) -> Vec<(Size, u16)> {
        self.lock().hellos.clone()
    }

    /// Every open attempt, failed or not.
    pub fn opens(&self) -> usize {
        self.lock().opens
    }

    pub fn snapshot_requests(&self) -> usize {
        self.lock().snapshot_requests
    }

    /// Every history request that arrived, in order: `(before_row, rows)`.
    pub fn history_requests(&self) -> Vec<(u64, u16)> {
        self.lock().history_requests.clone()
    }

    /// The true byte sequence.
    pub fn bytes(&self) -> Vec<u8> {
        self.lock().bytes.clone()
    }

    /// The Snapshot most recently sent on any link.
    pub fn last_snapshot(&self) -> Option<Snapshot> {
        self.lock().last_snapshot.clone()
    }

    /// The events pushed after the most recent Snapshot, in order.
    pub fn events_since_last_snapshot(&self) -> Vec<StreamEvent> {
        let st = self.lock();
        st.events[st.events_at_last_snapshot..].to_vec()
    }

    /// Whether a client link is open.
    pub fn connected(&self) -> bool {
        self.lock().link.is_some()
    }

    /// `Some((link, n))` while the client has taken every message of the open
    /// link (the `link`th opened, `n` messages so far) and waits for the next
    /// one; `None` otherwise. Two equal readings around a check of the client
    /// mean nothing reached it in between.
    pub fn quiet(&self) -> Option<(usize, u64)> {
        let st = self.lock();
        let q = st.link.as_ref()?.lock();
        (q.waiting && q.msgs.is_empty()).then_some((st.opens, q.delivered))
    }
}

impl StreamPort for MemPort {
    fn open(
        &self,
        _pane: &PaneId,
        size: Size,
        history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError> {
        let mut st = lock(&self.inner.state);
        st.opens += 1;
        if st.fail_opens > 0 {
            st.fail_opens -= 1;
            return Err(LinkError::Io("scripted open failure".to_owned()));
        }
        if let Some(msg) = &st.incompatible {
            return Err(LinkError::Incompatible(msg.clone()));
        }
        if !st.pane_exists {
            return Err(LinkError::NotFound);
        }
        if let Some(old) = st.link.take() {
            old.close();
        }
        // The server resizes the Pane to the hello's size before subscribing.
        if size != st.size {
            st.size = size;
            st.history_epoch = st.history_epoch.wrapping_add(1);
        }
        st.hellos.push((size, history_rows));
        st.window = history_rows;
        let queue = LinkQueue::new();
        st.link = Some(queue.clone());
        st.send_snapshot(SnapshotReason::Subscribe);
        Ok(Box::new(MemLink {
            inner: self.inner.clone(),
            queue,
        }))
    }
}

struct MemLink {
    inner: Arc<Inner>,
    queue: Arc<LinkQueue>,
}

impl Link for MemLink {
    fn recv(&self) -> Result<LinkMsg, LinkError> {
        let mut q = self.queue.lock();
        q.waiting = true;
        let mut q = wait_while(&self.queue.ready, q, None, |q| {
            !q.closed && !q.finished && q.msgs.is_empty()
        });
        q.waiting = false;
        if q.closed {
            return Err(LinkError::Closed);
        }
        let msg = q.msgs.pop_front().ok_or(LinkError::Closed)?;
        q.delivered += 1;
        Ok(msg)
    }

    fn send(&self, msg: ClientMsg) -> Result<(), LinkError> {
        let mut st = lock(&self.inner.state);
        if self.queue.is_closed() || !st.is_current(&self.queue) {
            return Err(LinkError::Closed);
        }
        match msg {
            ClientMsg::Input(bytes) => {
                st.input.extend_from_slice(&bytes);
                st.input_messages += 1;
            }
            ClientMsg::Resize(size) => {
                st.resizes.push(size);
                if st.hold_resizes {
                    st.held_resizes.push_back(size);
                } else {
                    st.apply_resize(size);
                }
            }
            ClientMsg::SnapshotRequest { history_rows } => {
                st.snapshot_requests += 1;
                if history_rows != 0 {
                    st.window = history_rows;
                }
                st.send_snapshot(SnapshotReason::Requested);
            }
            ClientMsg::HistoryRequest { before_row, rows } => {
                st.history_requests.push((before_row, rows));
                let epoch = st.history_epoch;
                if st.hold_history {
                    st.held.push_back((before_row, rows, epoch));
                } else {
                    st.answer_history(before_row, rows, epoch);
                }
            }
            ClientMsg::Detach => {
                if let Some(link) = st.link.take() {
                    link.close();
                }
            }
        }
        Ok(())
    }

    fn close(&self) {
        self.queue.close();
        let mut st = lock(&self.inner.state);
        if st.is_current(&self.queue) {
            st.link = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The server is quiet once the client has taken every message and waits.
    #[test]
    fn quiet_once_the_client_took_everything_and_waits() {
        let server = MemServer::new(Size::new(80, 24));
        assert_eq!(server.quiet(), None, "no link");
        let link: Arc<dyn Link> = Arc::from(
            server
                .port()
                .open(&PaneId("p".into()), Size::new(80, 24), 0)
                .unwrap(),
        );
        assert_eq!(server.quiet(), None, "the Snapshot is not taken");
        server.push(b"x");
        let reader = {
            let link = link.clone();
            std::thread::spawn(move || while link.recv().is_ok() {})
        };
        let start = std::time::Instant::now();
        while server.quiet() != Some((1, 2)) {
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        server.push(b"y");
        while server.quiet() != Some((1, 3)) {
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        link.close();
        reader.join().unwrap();
    }
}
