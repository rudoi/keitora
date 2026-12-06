//! `ByteStream`: the reader thread that turns link messages into an ordered
//! local queue (checking offsets, recovering, fetching history), the client
//! messages (written inline when the transport takes them at once, else on the
//! writer thread's lane), and the budgeted `pump`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::stream::port::{ClientMsg, Link, LinkError, LinkMsg, Sleeper, StreamPort, TrySend};
use crate::stream::wire::{
    HistoryChunk, Snapshot, SnapshotReason, StateRecord, StreamEvent, WireEndReason,
};
use crate::stream::wire::{HISTORY_CHUNK_ROWS_MAX, HISTORY_ROWS_MAX};
use crate::stream::{lock, wait_while};
use crate::stream::{
    EndReason, Out, PaneId, Pump, Screen, SendError, Size, StreamDiagnostics, Wake,
};
use keitora_probe_counters::{Global, Hist, Probe};

/// Bytes one `pump` feeds at most.
pub(crate) const PUMP_BUDGET: usize = 256 * 1024;
/// Queued payload bytes over which the queue is dropped and a Snapshot requested.
pub(crate) const LOCAL_QUEUE_CAP: usize = 8 * 1024 * 1024;
/// Input kept while there is no Snapshot on the current link.
pub(crate) const PENDING_INPUT_CAP: usize = 64 * 1024;
/// Largest single input (the paste limit); larger is refused, never split.
pub(crate) const INPUT_MAX: usize = 1024 * 1024;
/// Consecutive failed attempts that end the stream as unreachable.
pub(crate) const ATTEMPT_BUDGET: u32 = 10;
/// How long a link must last after its Snapshot to count as a working one; a
/// shorter one (a server that fails the same way every time) backs off.
const STABLE_LINK: Duration = Duration::from_secs(1);
const BACKOFF_START: Duration = Duration::from_millis(50);
const BACKOFF_CAP: Duration = Duration::from_millis(2000);

/// Reconnect waits: 50 ms, doubling, capped at 2 s.
#[derive(Debug, Default)]
struct Backoff {
    next: Option<Duration>,
}

impl Backoff {
    fn next(&mut self) -> Duration {
        let wait = self.next.unwrap_or(BACKOFF_START);
        self.next = Some((wait * 2).min(BACKOFF_CAP));
        wait
    }

    fn reset(&mut self) {
        self.next = None;
    }
}

enum Item {
    Reset(Box<Snapshot>),
    Bytes(Vec<u8>),
    Event(StreamEvent),
    History(HistoryChunk),
    Ended(EndReason),
}

enum WriterCmd {
    Send(Arc<dyn Link>, ClientMsg),
    /// Wait for the write `try_send` left in flight, and the message: its input
    /// goes back to the pending input if the flush fails.
    Flush(Arc<dyn Link>, ClientMsg),
    /// Send the pending input on this link, queued by its first Snapshot when
    /// input waits or the lane holds work: input that earlier work hands back
    /// joins the pending input first, so everything goes out in typed order.
    SendPending(Arc<dyn Link>),
    Stop,
}

/// The writer thread's lane: commands go in order, and `queued` counts the
/// ones not finished yet, so a message is written inline only behind none.
struct Lane {
    tx: mpsc::Sender<WriterCmd>,
    queued: Arc<AtomicUsize>,
}

impl Lane {
    fn push(&self, cmd: WriterCmd) {
        self.queued.fetch_add(1, Ordering::AcqRel);
        if self.tx.send(cmd).is_err() {
            self.queued.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn is_empty(&self) -> bool {
        self.queued.load(Ordering::Acquire) == 0
    }
}

/// The history this stream fetches, in the history epoch of its last Snapshot
/// or `Resize`. The stream is the only owner of what has been asked for: the
/// pane's archive just stores the chunks it is handed.
#[derive(Debug, Default)]
struct History {
    /// The server's history epoch; a chunk from another one is stale.
    epoch: u32,
    /// The absolute row the next older chunk ends at (the oldest row asked
    /// for so far). `None` until a Snapshot names it, and after a resize.
    next_before: Option<u64>,
    /// The oldest row the server still keeps.
    oldest: u64,
    /// Window rows the Snapshot lacked, still fetched without being asked.
    fill_left: u32,
    /// The `before_row` of the one request in flight.
    in_flight: Option<u64>,
}

impl History {
    /// A Snapshot names the history: the rows above its first history row,
    /// and how much of the window it could not carry.
    fn reset(&mut self, state: &StateRecord) {
        let missing = state.window_rows.saturating_sub(state.history_rows_sent);
        *self = History {
            epoch: state.history_epoch,
            next_before: Some(state.history_first_row),
            oldest: state.oldest_row,
            fill_left: u32::from(missing),
            in_flight: None,
        };
    }

    /// Nothing is fetched until the next Snapshot; with `renumbered` (a
    /// resize) the server's history epoch moved on as well.
    fn stop(&mut self, renumbered: bool) {
        *self = History {
            epoch: self.epoch.wrapping_add(u32::from(renumbered)),
            ..History::default()
        };
    }

    /// Whether the server keeps rows older than the ones asked for so far.
    fn older_exists(&self) -> bool {
        self.next_before.is_some_and(|b| b > self.oldest)
    }

    /// The request to send next for the rest of the window, if one is due.
    fn next_fill(&self) -> Option<(u64, u16)> {
        let before = self.next_before?;
        let due = self.in_flight.is_none() && self.fill_left > 0 && self.older_exists();
        let rows = self.fill_left.min(u32::from(HISTORY_CHUNK_ROWS_MAX)) as u16;
        due.then_some((before, rows))
    }

    /// The request an `Out::FetchOlder` sends now, if any: the fill is done,
    /// nothing is in flight, and older rows exist.
    fn next_older(&self) -> Option<(u64, u16)> {
        let before = self.next_before?;
        let due = self.in_flight.is_none() && self.fill_left == 0 && self.older_exists();
        due.then_some((before, HISTORY_CHUNK_ROWS_MAX))
    }

    /// Takes a chunk: `false` if it answers nothing in flight or is stale.
    fn take(&mut self, chunk: &HistoryChunk) -> bool {
        // A request in flight is always of this epoch (a renumbering forgets the
        // rest), so a chunk of another epoch answers a forgotten one, even when it
        // names the same row: the request in flight still waits for its own reply.
        if chunk.history_epoch != self.epoch || self.in_flight != Some(chunk.before_row) {
            // A reply to a request that was forgotten: not wanted any more.
            return false;
        }
        self.in_flight = None;
        if self.next_before != Some(chunk.before_row) {
            return false;
        }
        self.next_before = Some(chunk.first_row);
        // An empty chunk means the server has nothing older to give.
        self.oldest = if chunk.rows == 0 {
            chunk.first_row
        } else {
            chunk.oldest_row
        };
        self.fill_left = self.fill_left.saturating_sub(u32::from(chunk.rows));
        true
    }
}

struct State {
    queue: VecDeque<Item>,
    /// Payload bytes queued and not yet fed, including what the pump took and
    /// still holds; the pump settles what it fed at its next lock.
    queued_bytes: usize,
    /// The pump took items it had not applied yet, as of its last lock.
    pump_holds: bool,
    /// The queue was dropped since the pump last took it: what the pump holds
    /// is stale too.
    discarded: bool,
    /// Set as soon as an end is queued; `send` refuses from then on.
    ended: bool,
    shutdown: bool,
    writer: Lane,
    link: Option<Arc<dyn Link>>,
    /// A Snapshot arrived on the current link.
    live: bool,
    /// The Stream offset the next bytes must start at; `None` while waiting
    /// for a Snapshot (everything else is discarded meanwhile).
    expected: Option<u64>,
    /// A recovery was counted and its Snapshot has not arrived yet.
    recovering: bool,
    pending_input: VecDeque<Vec<u8>>,
    /// Bytes of `pending_input` typed while there was no live link: what the
    /// cap bounds (input that came back from the lane is not counted).
    pending_input_bytes: usize,
    /// How many of `pending_input`'s first items came back from failed sends
    /// since the last flush: the next one that comes back goes after them, so
    /// input keeps the order it was typed in.
    requeued: usize,
    requested: Size,
    request_pending: bool,
    confirmed: Option<Size>,
    history: History,
    /// A `Resize` renumbered the server's history since the last Snapshot:
    /// one is asked for once the size settles, so history can be fetched again.
    renumbered: bool,
    /// A `SnapshotRequest` went out on this link and its Snapshot has not
    /// arrived yet.
    snapshot_asked: bool,
    resyncs: u64,
    reconnects: u64,
    skipped_events: u64,
    last_error: Option<String>,
}

impl State {
    fn new(writer: Lane, size: Size) -> State {
        State {
            queue: VecDeque::new(),
            queued_bytes: 0,
            pump_holds: false,
            discarded: false,
            ended: false,
            shutdown: false,
            writer,
            link: None,
            live: false,
            expected: None,
            recovering: false,
            pending_input: VecDeque::new(),
            pending_input_bytes: 0,
            requeued: 0,
            requested: size,
            request_pending: true,
            confirmed: None,
            history: History::default(),
            renumbered: false,
            snapshot_asked: false,
            resyncs: 0,
            reconnects: 0,
            skipped_events: 0,
            last_error: None,
        }
    }

    /// Sends on the current link: inline when the lane is empty and the
    /// transport takes it at once (a keystroke never waits for a thread hop),
    /// else on the lane, behind what is there.
    fn send_link(&mut self, msg: ClientMsg) {
        let Some(link) = self.link.clone() else {
            return;
        };
        let msg = if self.writer.is_empty() {
            match link.try_send(msg) {
                TrySend::Sent => return,
                TrySend::Blocked(msg) => msg,
                TrySend::InFlight(msg) => {
                    self.writer.push(WriterCmd::Flush(link, msg));
                    return;
                }
                TrySend::Failed(msg, _) => {
                    // A half-broken link: end it so the reader reconnects;
                    // input waits for the next Snapshot.
                    link.close();
                    if let ClientMsg::Input(bytes) = msg {
                        self.requeue_input(bytes);
                    }
                    return;
                }
            }
        } else {
            msg
        };
        self.writer.push(WriterCmd::Send(link, msg));
    }

    /// Input whose send failed (or whose link went away before the writer got
    /// to it) waits for the next Snapshot on this pane, in the order it was
    /// typed: after what came back before it, before what was typed while the
    /// link was down. It was accepted once already, so it is never dropped for
    /// size and does not count against the cap on input typed while there is
    /// no link (the lane it came from bounds it).
    fn requeue_input(&mut self, bytes: Vec<u8>) {
        if self.ended || self.shutdown {
            return;
        }
        let at = self.requeued.min(self.pending_input.len());
        self.pending_input.insert(at, bytes);
        self.requeued = at + 1;
    }

    /// The stream is over: input still waiting is dropped, so it never reaches
    /// a later process in the pane.
    fn end(&mut self, reason: EndReason) {
        if !self.ended {
            self.ended = true;
            self.queue.push_back(Item::Ended(reason));
        }
        self.pending_input.clear();
        self.pending_input_bytes = 0;
        self.requeued = 0;
    }

    fn count_recovery(&mut self) {
        if !self.recovering {
            self.resyncs += 1;
            self.recovering = true;
        }
    }

    /// Drops everything queued, and what the pump holds; whether anything was.
    fn clear_queue(&mut self) -> bool {
        let had = !self.queue.is_empty() || self.pump_holds;
        self.queue.clear();
        self.queued_bytes = 0;
        self.pump_holds = false;
        self.discarded = true;
        had
    }

    /// A new link is open: nothing is taken from it until its Snapshot.
    fn link_up(&mut self, link: Arc<dyn Link>) {
        self.link = Some(link);
        self.live = false;
        self.expected = None;
    }

    /// The link is gone: input waits for the next Snapshot, and a history
    /// request in flight on it is forgotten.
    fn link_down(&mut self) {
        self.link = None;
        self.live = false;
        self.expected = None;
        // Its reply will never come; the next Snapshot starts history over.
        self.history.stop(false);
        self.renumbered = false;
        self.snapshot_asked = false;
    }

    /// Drop what is queued and ask the server for a fresh Snapshot on the same
    /// link; everything until it arrives is discarded.
    fn resync(&mut self) {
        self.clear_queue();
        self.expected = None;
        self.count_recovery();
        self.history.stop(false);
        self.ask_snapshot();
    }

    /// Asks for a fresh Snapshot on this link (0 keeps the history window).
    fn ask_snapshot(&mut self) {
        self.snapshot_asked = true;
        self.send_link(ClientMsg::SnapshotRequest { history_rows: 0 });
    }

    /// After a `Resize` renumbered history: asks for the Snapshot that numbers
    /// it again, once the size has settled (no newer request pending, so a
    /// drag asks once it stops outrunning the server) and none is on its way.
    fn renumber_history(&mut self) {
        if self.renumbered && !self.snapshot_asked && !self.request_pending && self.history_ready()
        {
            self.ask_snapshot();
        }
    }

    /// The server says the grid is `size`. Only a confirmation of the latest
    /// request settles it: one answering an older request (a newer one is
    /// still on its way) leaves it pending.
    fn confirm(&mut self, size: Size) {
        self.confirmed = Some(size);
        if size == self.requested {
            self.request_pending = false;
        }
    }

    fn on_snapshot(&mut self, snapshot: Snapshot) {
        let discarded = self.clear_queue();
        let server_initiated = matches!(
            snapshot.reason,
            SnapshotReason::Overflow | SnapshotReason::Invalidated
        );
        if discarded || server_initiated {
            self.count_recovery();
        }
        self.recovering = false;
        self.renumbered = false;
        self.snapshot_asked = false;
        self.expected = Some(snapshot.offset);
        self.confirm(Size::new(snapshot.cols, snapshot.rows));
        self.history.reset(snapshot.state());
        self.queue.push_back(Item::Reset(Box::new(snapshot)));
        if !self.live {
            self.live = true;
            // The waiting input goes out through the lane, behind whatever it
            // still holds: input for the link that broke, or one being written
            // that is about to come back, joins it first. With nothing waiting
            // and nothing on the lane there is nothing to send.
            let needed = !self.pending_input.is_empty() || !self.writer.is_empty();
            if let Some(link) = self.link.clone().filter(|_| needed) {
                self.writer.push(WriterCmd::SendPending(link));
            }
        }
        self.request_fill();
    }

    /// Takes the input waiting for a Snapshot, to send now: what comes back
    /// from a failed send after this starts a new requeued run.
    fn take_pending_input(&mut self) -> VecDeque<Vec<u8>> {
        self.pending_input_bytes = 0;
        self.requeued = 0;
        std::mem::take(&mut self.pending_input)
    }

    /// Whether `link` is the current link and has its Snapshot: input queued
    /// for it can be written.
    fn is_live(&self, link: &Arc<dyn Link>) -> bool {
        self.live
            && !self.ended
            && self
                .link
                .as_ref()
                .is_some_and(|l| std::ptr::addr_eq(Arc::as_ptr(l), Arc::as_ptr(link)))
    }

    /// Whether a message at Stream offset `offset` is the next one. Nothing is
    /// taken while a Snapshot is awaited; any other offset (a gap or a repeat)
    /// drops the queue and resubscribes.
    fn accept(&mut self, offset: u64) -> bool {
        match self.expected {
            None => false,
            Some(expected) if expected != offset => {
                self.resync();
                false
            }
            Some(_) => true,
        }
    }

    fn on_bytes(&mut self, offset: u64, bytes: Vec<u8>) -> bool {
        if !self.accept(offset) {
            return false;
        }
        self.expected = Some(offset + bytes.len() as u64);
        if bytes.is_empty() {
            return false;
        }
        self.queued_bytes += bytes.len();
        self.queue.push_back(Item::Bytes(bytes));
        if self.queued_bytes > LOCAL_QUEUE_CAP {
            self.resync();
            return false;
        }
        true
    }

    fn on_event(&mut self, offset: u64, event: StreamEvent) -> bool {
        if !self.accept(offset) {
            return false;
        }
        if let StreamEvent::Resize { cols, rows, .. } = event {
            // A resize reflows and renumbers history on the server.
            self.confirm(Size::new(cols, rows));
            self.history.stop(true);
            self.renumbered = true;
        }
        self.queue.push_back(Item::Event(event));
        self.renumber_history();
        true
    }

    /// An event that did not decode is skipped, not fatal; its offset is
    /// still checked like any event's.
    fn on_unknown_event(&mut self, offset: u64) -> bool {
        if self.accept(offset) {
            self.skipped_events += 1;
            self.last_error = Some("skipped a stream event this client cannot decode".to_owned());
        }
        false
    }

    fn on_history(&mut self, chunk: HistoryChunk) -> bool {
        let current = self.expected.is_some() && self.history.take(&chunk);
        if current {
            self.queue.push_back(Item::History(chunk));
        }
        self.request_fill();
        current
    }

    /// Whether history requests can go out: a Snapshot arrived on this link.
    fn history_ready(&self) -> bool {
        self.live && self.expected.is_some()
    }

    fn request_history(&mut self, (before_row, rows): (u64, u16)) {
        self.history.in_flight = Some(before_row);
        self.send_link(ClientMsg::HistoryRequest { before_row, rows });
    }

    /// Sends the next request for the window rows the Snapshot lacked, if one
    /// is due.
    fn request_fill(&mut self) {
        if let Some(request) = self.history.next_fill().filter(|_| self.history_ready()) {
            self.request_history(request);
        }
    }

    /// The caller's `Out::FetchOlder`: the chunk above the oldest row asked for
    /// so far, unless the fill runs, a request is in flight, or there is none.
    fn fetch_older(&mut self) {
        if let Some(request) = self.history.next_older().filter(|_| self.history_ready()) {
            self.request_history(request);
        }
    }

    fn can_fetch_older(&self) -> bool {
        self.history_ready() && self.history.next_older().is_some()
    }
}

struct Shared {
    state: Mutex<State>,
    /// Wakes a backoff wait early when the stream is dropped.
    stop: Condvar,
    wake: Wake,
    wake_pending: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// [`Shared::lock`], recording how long the lock took into `probe` as `hist`. The clock
    /// is read only when the probe records (never in a build without counters).
    #[inline(always)]
    fn lock_timed<P: Probe>(&self, probe: &P, hist: Hist) -> MutexGuard<'_, State> {
        if !P::ACTIVE {
            return self.lock();
        }
        let asked = Instant::now();
        let st = self.lock();
        let waited = u64::try_from(asked.elapsed().as_micros()).unwrap_or(u64::MAX);
        probe.record_us(hist, waited);
        st
    }

    fn wake(&self) {
        if !self.wake_pending.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }

    fn end(&self, reason: EndReason, error: Option<String>) {
        {
            let mut st = self.lock();
            if error.is_some() {
                st.last_error = error;
            }
            st.end(reason);
        }
        self.wake();
    }

    /// Whether input the lane queued for `link` can be written to it: it is
    /// still the live link. Else the input goes back to the pending input,
    /// after what came back before it, and the next Snapshot sends it (a newer
    /// link's Snapshot sends the pending input only once the lane reaches it,
    /// so nothing typed later overtakes it).
    fn input_goes_on(&self, link: &Arc<dyn Link>, bytes: Vec<u8>) -> Option<Vec<u8>> {
        let mut st = self.lock();
        if st.is_live(link) {
            Some(bytes)
        } else {
            st.requeue_input(bytes);
            None
        }
    }

    /// Writes input on `link` in order from the writer thread; on a failure the
    /// link is ended and that input and everything after it wait for the next
    /// Snapshot, in order.
    fn write_input(&self, link: &Arc<dyn Link>, inputs: impl IntoIterator<Item = Vec<u8>>) {
        keitora_probe_counters::zone!("keitora.stream_write");
        let mut inputs = inputs.into_iter();
        while let Some(bytes) = inputs.next() {
            if link.send(ClientMsg::Input(bytes.clone())).is_err() {
                // Put back before the link closes, so a reconnect that follows
                // finds it.
                {
                    let mut st = self.lock();
                    st.requeue_input(bytes);
                    for rest in inputs.by_ref() {
                        st.requeue_input(rest);
                    }
                }
                link.close();
                return;
            }
        }
    }
}

enum LinkOutcome {
    /// The stream ended or was dropped; the reader stops.
    Finished,
    /// The link failed; `snapshot_at` is when its first Snapshot arrived, if
    /// one did.
    Dropped {
        snapshot_at: Option<Instant>,
        error: String,
    },
}

struct Reader {
    shared: Arc<Shared>,
    port: Arc<dyn StreamPort>,
    pane: PaneId,
    history_rows: u16,
    sleeper: Option<Arc<dyn Sleeper>>,
}

impl Reader {
    fn run(self) {
        let mut failures = 0u32;
        // Links in a row that dropped soon after their Snapshot.
        let mut quick_drops = 0u32;
        let mut backoff = Backoff::default();
        let mut opened_before = false;
        loop {
            let size = {
                let st = self.shared.lock();
                if st.shutdown || st.ended {
                    return;
                }
                st.requested
            };
            let error = match self.port.open(&self.pane, size, self.history_rows) {
                Ok(link) => {
                    let link: Arc<dyn Link> = Arc::from(link);
                    {
                        let mut st = self.shared.lock();
                        if st.shutdown {
                            drop(st);
                            link.close();
                            return;
                        }
                        if opened_before {
                            st.reconnects += 1;
                        }
                        st.link_up(link.clone());
                    }
                    opened_before = true;
                    let outcome = self.run_link(&*link);
                    link.close();
                    let mut st = self.shared.lock();
                    st.link_down();
                    match outcome {
                        LinkOutcome::Finished => return,
                        LinkOutcome::Dropped {
                            snapshot_at: Some(at),
                            error,
                        } => {
                            // The server is reachable: open failures start
                            // over. A link that worked for a while is retried
                            // at once; links that keep dropping soon after
                            // their Snapshot (one the server fails the same
                            // way every time) back off from the second, and
                            // end the stream after the attempt budget.
                            st.count_recovery();
                            st.last_error = Some(error.clone());
                            failures = 0;
                            if at.elapsed() >= STABLE_LINK {
                                quick_drops = 0;
                            } else {
                                quick_drops += 1;
                            }
                            drop(st);
                            if quick_drops >= ATTEMPT_BUDGET {
                                self.shared.end(EndReason::Unreachable, Some(error));
                                return;
                            }
                            if quick_drops <= 1 {
                                backoff.reset();
                            } else {
                                self.sleep(backoff.next());
                            }
                            continue;
                        }
                        LinkOutcome::Dropped { error, .. } => error,
                    }
                }
                Err(LinkError::NotFound) => {
                    self.shared.end(EndReason::PaneGone, None);
                    return;
                }
                Err(LinkError::Incompatible(msg)) => {
                    self.shared
                        .end(EndReason::Incompatible(msg.clone()), Some(msg));
                    return;
                }
                Err(LinkError::Refused(msg)) => format!("refused: {msg}"),
                Err(LinkError::Closed) => "closed during open".to_owned(),
                Err(LinkError::Io(msg)) => msg,
            };
            failures += 1;
            self.shared.lock().last_error = Some(error.clone());
            if failures >= ATTEMPT_BUDGET {
                self.shared.end(EndReason::Unreachable, Some(error));
                return;
            }
            self.sleep(backoff.next());
        }
    }

    fn sleep(&self, duration: Duration) {
        match &self.sleeper {
            Some(sleeper) => sleeper.sleep(duration),
            None => {
                let st = self.shared.lock();
                drop(wait_while(&self.shared.stop, st, Some(duration), |st| {
                    !st.shutdown
                }));
            }
        }
    }

    fn run_link(&self, link: &dyn Link) -> LinkOutcome {
        self.run_link_probed(link, &Global)
    }

    /// [`Reader::run_link`], recording each message's wait for the shared state into `probe`.
    fn run_link_probed<P: Probe>(&self, link: &dyn Link, probe: &P) -> LinkOutcome {
        let mut snapshot_at = None;
        loop {
            let msg = match link.recv() {
                Ok(msg) => msg,
                Err(err) => {
                    if self.shared.lock().shutdown {
                        return LinkOutcome::Finished;
                    }
                    return LinkOutcome::Dropped {
                        snapshot_at,
                        error: format!("link dropped: {err:?}"),
                    };
                }
            };
            // One received message: the lock and its apply, not the idle wait in `recv`.
            keitora_probe_counters::zone!("keitora.stream_reader_msg");
            let mut st = self.shared.lock_timed(probe, Hist::StreamReaderLockWait);
            if st.shutdown {
                return LinkOutcome::Finished;
            }
            let notify = match msg {
                LinkMsg::Snapshot(snapshot) => {
                    snapshot_at.get_or_insert_with(Instant::now);
                    st.on_snapshot(snapshot);
                    true
                }
                LinkMsg::Bytes { offset, bytes } => st.on_bytes(offset, bytes),
                LinkMsg::Event { offset, event } => st.on_event(offset, event),
                LinkMsg::UnknownEvent { offset } => st.on_unknown_event(offset),
                LinkMsg::History(chunk) => st.on_history(chunk),
                LinkMsg::Ended(reason) => {
                    let (reason, error) = map_end(reason);
                    if error.is_some() {
                        st.last_error = error;
                    }
                    st.end(reason);
                    drop(st);
                    self.shared.wake();
                    return LinkOutcome::Finished;
                }
                LinkMsg::Shutdown(text) => {
                    st.last_error = text;
                    st.end(EndReason::Detached);
                    drop(st);
                    self.shared.wake();
                    return LinkOutcome::Finished;
                }
            };
            drop(st);
            if notify {
                self.shared.wake();
            }
        }
    }
}

/// The wire's end reason as the pane sees it.
fn map_end(reason: WireEndReason) -> (EndReason, Option<String>) {
    match reason {
        WireEndReason::TakenOver => (EndReason::TakenOver, None),
        WireEndReason::PaneExited => (EndReason::PaneExited, None),
        WireEndReason::PaneNotFound => (EndReason::PaneGone, None),
        WireEndReason::Detached => (EndReason::Detached, None),
        WireEndReason::ServerShutdown => (EndReason::Detached, Some("server shut down".to_owned())),
        WireEndReason::SnapshotTooLarge => {
            let msg = "snapshot too large for one frame".to_owned();
            (EndReason::Incompatible(msg.clone()), Some(msg))
        }
    }
}

/// The writer thread: sends what the lane holds, in order. Input goes on the
/// link it was queued for while that link is still live, and otherwise (or
/// when the write fails) comes back to the pending input, so a dying link
/// loses no whole input and the next Snapshot sends it in typed order (an
/// input whose write the transport left in flight comes back whole if its
/// flush fails);
/// anything else goes on the link it was queued for (a later link's hello and
/// Snapshot supersede it).
fn writer_loop(rx: mpsc::Receiver<WriterCmd>, queued: Arc<AtomicUsize>, shared: Weak<Shared>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            WriterCmd::Send(link, ClientMsg::Input(bytes)) => {
                if let Some(s) = shared.upgrade() {
                    if let Some(bytes) = s.input_goes_on(&link, bytes) {
                        s.write_input(&link, [bytes]);
                    }
                }
            }
            WriterCmd::SendPending(link) => {
                if let Some(s) = shared.upgrade() {
                    let pending = {
                        let mut st = s.lock();
                        if st.is_live(&link) {
                            st.take_pending_input()
                        } else {
                            // Its link is gone already: the next Snapshot sends it.
                            VecDeque::new()
                        }
                    };
                    s.write_input(&link, pending);
                }
            }
            WriterCmd::Send(link, msg) => {
                if link.send(msg).is_err() {
                    // A half-broken link: end it so the reader reconnects.
                    link.close();
                }
            }
            WriterCmd::Flush(link, msg) => {
                if link.flush().is_err() {
                    // None of it reached the server: put its input back before the
                    // link closes, so a reconnect that follows finds it (and the
                    // inputs queued behind it, which fail next, stay after it).
                    if let (ClientMsg::Input(bytes), Some(s)) = (msg, shared.upgrade()) {
                        s.lock().requeue_input(bytes);
                    }
                    link.close();
                }
            }
            WriterCmd::Stop => return,
        }
        queued.fetch_sub(1, Ordering::AcqRel);
    }
}

/// One Pane's byte stream. See the crate docs.
///
/// `Send`, but `pump` takes `&mut self`: it is called from one thread (the UI
/// thread). Dropping it closes the link silently.
pub struct ByteStream {
    shared: Arc<Shared>,
    ended: Option<EndReason>,
    /// What the pump took from the shared queue and has not applied yet.
    held: VecDeque<Item>,
    /// Bytes of `held`'s front item already fed (a chunk split at the budget).
    head: usize,
    /// Bytes fed since the last lock, still counted in `queued_bytes`.
    fed_unsettled: usize,
    /// Up by one on every `Screen::reset`.
    epoch: u64,
}

impl ByteStream {
    /// Starts following `pane`. Never blocks and never fails: every failure is
    /// reported through [`ByteStream::pump`]. `history_rows` (clamped to
    /// 0..=10 000) is the history window every hello asks for.
    pub fn connect(
        port: Arc<dyn StreamPort>,
        pane: PaneId,
        size: Size,
        history_rows: u16,
        wake: Wake,
    ) -> ByteStream {
        Self::start(port, pane, size, history_rows, wake, None)
    }

    /// [`ByteStream::connect`] with every reconnect wait going through
    /// `sleeper` instead of the clock: the seam the recovery tests use.
    pub fn connect_with_sleeper(
        port: Arc<dyn StreamPort>,
        pane: PaneId,
        size: Size,
        history_rows: u16,
        wake: Wake,
        sleeper: Arc<dyn Sleeper>,
    ) -> ByteStream {
        Self::start(port, pane, size, history_rows, wake, Some(sleeper))
    }

    fn start(
        port: Arc<dyn StreamPort>,
        pane: PaneId,
        size: Size,
        history_rows: u16,
        wake: Wake,
        sleeper: Option<Arc<dyn Sleeper>>,
    ) -> ByteStream {
        let size = Size::new(size.cols, size.rows);
        let (writer_tx, writer_rx) = mpsc::channel();
        let writer = Lane {
            tx: writer_tx,
            queued: Arc::new(AtomicUsize::new(0)),
        };
        let lane_queued = writer.queued.clone();
        let shared = Arc::new(Shared {
            state: Mutex::new(State::new(writer, size)),
            stop: Condvar::new(),
            wake,
            wake_pending: AtomicBool::new(false),
        });
        let stream = ByteStream {
            shared: shared.clone(),
            ended: None,
            held: VecDeque::new(),
            head: 0,
            fed_unsettled: 0,
            epoch: 0,
        };
        let writer_shared = Arc::downgrade(&shared);
        let spawned = thread::Builder::new()
            .name("keitora-term-writer".into())
            .spawn(move || writer_loop(writer_rx, lane_queued, writer_shared))
            .and_then(|_| {
                let reader = Reader {
                    shared: shared.clone(),
                    port,
                    pane,
                    history_rows: history_rows.min(HISTORY_ROWS_MAX),
                    sleeper,
                };
                thread::Builder::new()
                    .name("keitora-term-reader".into())
                    .spawn(move || reader.run())
            });
        if let Err(err) = spawned {
            shared.end(
                EndReason::Unreachable,
                Some(format!("could not start the stream threads: {err}")),
            );
        }
        stream
    }

    /// Applies queued work to `screen` in order, feeding at most 256 KiB of
    /// bytes per call (a chunk may be split at the boundary) and at most one
    /// history chunk (each is parsed on this thread). Resets and events cost no
    /// budget. When work remains it re-arms the wake itself, so the caller
    /// pumps again on its next wake, never in a loop.
    pub fn pump(&mut self, screen: &mut dyn Screen) -> Pump {
        keitora_probe_counters::zone!("keitora.stream_pump");
        if let Some(reason) = &self.ended {
            return Pump::Ended(reason.clone());
        }
        self.shared.wake_pending.store(false, Ordering::Release);
        self.take_queue();
        let mut budget = PUMP_BUDGET;
        let mut applied = false;
        let mut history_applied = false;
        while budget > 0 {
            let Some(front) = self.held.front() else {
                break;
            };
            match front {
                Item::Bytes(bytes) => {
                    let rest = &bytes[self.head..];
                    let n = rest.len().min(budget);
                    screen.feed(&rest[..n]);
                    budget -= n;
                    self.fed_unsettled += n;
                    if n < rest.len() {
                        self.head += n;
                        applied = true;
                        break;
                    }
                    self.head = 0;
                }
                Item::Reset(snapshot) => {
                    self.epoch += 1;
                    screen.reset(snapshot);
                }
                Item::Event(event) => screen.event(event),
                Item::History(chunk) => {
                    if history_applied {
                        break;
                    }
                    history_applied = true;
                    screen.history(chunk);
                }
                Item::Ended(reason) => {
                    let reason = reason.clone();
                    self.held.clear();
                    self.ended = Some(reason.clone());
                    return Pump::Ended(reason);
                }
            }
            self.held.pop_front();
            applied = true;
        }
        if !applied {
            return Pump::Idle;
        }
        let more = !self.held.is_empty();
        if more {
            self.shared.wake();
        }
        Pump::Changed { more }
    }

    /// Under one lock: settles the bytes fed since the last pump, drops what
    /// is held if the queue was dropped meanwhile, and takes everything queued.
    fn take_queue(&mut self) {
        let mut st = self.shared.lock();
        if std::mem::take(&mut st.discarded) {
            self.held.clear();
            self.head = 0;
        } else {
            st.queued_bytes = st.queued_bytes.saturating_sub(self.fed_unsettled);
        }
        self.fed_unsettled = 0;
        if self.held.is_empty() {
            std::mem::swap(&mut self.held, &mut st.queue);
        } else {
            self.held.append(&mut st.queue);
        }
        st.pump_holds = !self.held.is_empty();
    }

    /// Sends input, a resize request or a history fetch, never behind output
    /// work: written on the calling thread when the transport takes it at once,
    /// else on the writer lane, always in order.
    pub fn send(&self, out: Out) -> Result<(), SendError> {
        self.send_probed(out, &Global)
    }

    /// [`ByteStream::send`], recording its wait for the shared state into `probe`.
    fn send_probed<P: Probe>(&self, out: Out, probe: &P) -> Result<(), SendError> {
        let mut st = self.shared.lock_timed(probe, Hist::StreamSendLockWait);
        if self.ended.is_some() || st.ended {
            return Err(SendError::Ended);
        }
        match out {
            Out::Input(bytes) => {
                if bytes.len() > INPUT_MAX {
                    return Err(SendError::TooLarge);
                }
                if bytes.is_empty() {
                    return Ok(());
                }
                if st.live {
                    st.send_link(ClientMsg::Input(bytes));
                } else {
                    if st.pending_input_bytes + bytes.len() > PENDING_INPUT_CAP {
                        return Err(SendError::QueueFull);
                    }
                    st.pending_input_bytes += bytes.len();
                    st.pending_input.push_back(bytes);
                }
            }
            Out::Resize(size) => {
                let size = Size::new(size.cols, size.rows);
                // The size the grid ends up at without another request: the
                // latest request while it is pending, else the confirmed one.
                let settled = if st.request_pending {
                    Some(st.requested)
                } else {
                    st.confirmed
                };
                // Kept even when nothing is sent, so a reconnect's hello and
                // the next dedupe see the size the pane wants.
                st.requested = size;
                if settled == Some(size) {
                    return Ok(());
                }
                st.request_pending = true;
                // Without a link, the next hello carries the size.
                st.send_link(ClientMsg::Resize(size));
            }
            Out::FetchOlder => st.fetch_older(),
        }
        Ok(())
    }

    pub fn diagnostics(&self) -> StreamDiagnostics {
        let st = self.shared.lock();
        let unsettled = if st.discarded { 0 } else { self.fed_unsettled };
        StreamDiagnostics {
            epoch: self.epoch,
            resyncs: st.resyncs,
            reconnects: st.reconnects,
            queued_bytes: st.queued_bytes.saturating_sub(unsettled),
            last_error: st.last_error.clone(),
            can_fetch_older: st.can_fetch_older(),
            skipped_events: st.skipped_events,
            lane_pending: st.writer.queued.load(Ordering::Acquire),
        }
    }
}

impl Drop for ByteStream {
    fn drop(&mut self) {
        let link = {
            let mut st = self.shared.lock();
            st.shutdown = true;
            let _ = st.writer.tx.send(WriterCmd::Stop);
            st.link.take()
        };
        if let Some(link) = link {
            link.close();
        }
        self.shared.stop.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The reconnect waits double from 50 ms and stay at the 2 s cap.
    #[test]
    fn backoff_doubles_to_the_cap_and_resets() {
        let mut backoff = Backoff::default();
        let waits: Vec<u64> = (0..9).map(|_| backoff.next().as_millis() as u64).collect();
        assert_eq!(waits, [50, 100, 200, 400, 800, 1600, 2000, 2000, 2000]);
        backoff.reset();
        assert_eq!(backoff.next(), BACKOFF_START);
    }

    // Every wire end reason maps to the pane's reason; none of them reconnects.
    #[test]
    fn wire_end_reasons_map_to_pane_reasons() {
        assert_eq!(map_end(WireEndReason::TakenOver).0, EndReason::TakenOver);
        assert_eq!(map_end(WireEndReason::PaneExited).0, EndReason::PaneExited);
        assert_eq!(map_end(WireEndReason::PaneNotFound).0, EndReason::PaneGone);
        assert_eq!(map_end(WireEndReason::Detached).0, EndReason::Detached);
        assert_eq!(
            map_end(WireEndReason::ServerShutdown).0,
            EndReason::Detached
        );
        assert!(matches!(
            map_end(WireEndReason::SnapshotTooLarge).0,
            EndReason::Incompatible(_)
        ));
    }

    /// A state whose lane commands land in the returned receiver.
    fn state_with_lane() -> (State, mpsc::Receiver<WriterCmd>) {
        let (tx, rx) = mpsc::channel();
        let lane = Lane {
            tx,
            queued: Arc::new(AtomicUsize::new(0)),
        };
        (State::new(lane, Size::new(80, 24)), rx)
    }

    fn bare_state() -> State {
        state_with_lane().0
    }

    fn same(a: &Arc<dyn Link>, b: &Arc<dyn Link>) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
    }

    // Input that came back from failed sends keeps its typed order ahead of
    // input typed while the link was down. It was accepted once, so the cap on
    // input typed without a link does not drop it.
    #[test]
    fn requeued_input_goes_back_in_typed_order_whatever_its_size() {
        let mut st = bare_state();
        st.pending_input.push_back(b"typed later".to_vec());
        st.pending_input_bytes = 11;
        st.requeue_input(b"first".to_vec());
        st.requeue_input(b"second".to_vec());
        let order: Vec<&[u8]> = st.pending_input.iter().map(Vec::as_slice).collect();
        assert_eq!(order, [&b"first"[..], b"second", b"typed later"]);
        assert_eq!(
            st.pending_input_bytes, 11,
            "only typed input counts against the cap"
        );
        st.requeue_input(vec![b'x'; PENDING_INPUT_CAP]);
        assert_eq!(st.pending_input.len(), 4, "a paste over the cap is kept");
        assert_eq!(st.pending_input[2].len(), PENDING_INPUT_CAP);
        assert!(st.last_error.is_none());
    }

    /// A link that takes nothing inline, so every message goes on the lane.
    struct LaneOnly;

    impl Link for LaneOnly {
        fn recv(&self) -> Result<LinkMsg, LinkError> {
            Err(LinkError::Closed)
        }
        fn send(&self, _: ClientMsg) -> Result<(), LinkError> {
            Ok(())
        }
        fn close(&self) {}
    }

    /// A state with a lane whose commands are kept, and a live-able link.
    fn laned_state() -> (State, mpsc::Receiver<WriterCmd>, Arc<dyn Link>) {
        let (mut st, rx) = state_with_lane();
        let link: Arc<dyn Link> = Arc::new(LaneOnly);
        st.link_up(link.clone());
        (st, rx, link)
    }

    fn a_snapshot() -> Snapshot {
        let server = crate::stream::MemServer::new(Size::new(80, 24));
        let link = server
            .port()
            .open(&PaneId("p".into()), Size::new(80, 24), 0)
            .unwrap();
        match link.recv().unwrap() {
            LinkMsg::Snapshot(snapshot) => snapshot,
            _ => panic!("a link opens with its Snapshot"),
        }
    }

    // The Snapshot sends the waiting input through the lane, once, for this
    // link; nothing is queued when nothing waits and the lane is empty.
    #[test]
    fn a_snapshot_queues_one_send_of_the_waiting_input() {
        let (mut quiet, rx, _link) = laned_state();
        quiet.on_snapshot(a_snapshot());
        assert_eq!(rx.try_iter().count(), 0, "nothing waits");

        let (mut st, rx, link) = laned_state();
        st.pending_input.extend([b"a".to_vec(), b"b".to_vec()]);
        st.pending_input_bytes = 2;
        st.on_snapshot(a_snapshot());
        let cmds: Vec<WriterCmd> = rx.try_iter().collect();
        assert!(matches!(cmds.as_slice(), [WriterCmd::SendPending(l)] if same(l, &link)));
        assert_eq!(st.take_pending_input(), [b"a".to_vec(), b"b".to_vec()]);
        assert_eq!((st.pending_input_bytes, st.requeued), (0, 0));
    }

    // With work still on the lane (input that may come back), the Snapshot
    // leaves the waiting input where it is and queues one send of it behind
    // that work, for this link.
    #[test]
    fn a_snapshot_behind_lane_work_queues_the_waiting_input_after_it() {
        let (mut st, rx, link) = laned_state();
        st.writer.queued.store(1, Ordering::SeqCst);
        st.pending_input.push_back(b"a".to_vec());
        st.pending_input_bytes = 1;
        st.on_snapshot(a_snapshot());
        let cmds: Vec<WriterCmd> = rx.try_iter().collect();
        assert!(matches!(cmds.as_slice(), [WriterCmd::SendPending(l)] if same(l, &link)));
        assert_eq!(st.pending_input.len(), 1, "sent when the lane gets there");
        assert_eq!(st.take_pending_input(), [b"a".to_vec()]);
        assert_eq!((st.pending_input_bytes, st.requeued), (0, 0));
    }

    // Lane input may only go on the link it was queued for, once that link has
    // its Snapshot and while the stream is not over.
    #[test]
    fn only_the_current_link_with_its_snapshot_is_live() {
        let (mut st, _rx, link) = laned_state();
        assert!(!st.is_live(&link), "no Snapshot yet");
        st.on_snapshot(a_snapshot());
        assert!(st.is_live(&link));
        let other: Arc<dyn Link> = Arc::new(LaneOnly);
        assert!(!st.is_live(&other), "another link, even a live-looking one");
        st.end(EndReason::Detached);
        assert!(!st.is_live(&link), "the stream is over");
    }

    // A terminal end drops the input still waiting, and later failed sends,
    // so nothing typed for this pane replays into a process started later.
    #[test]
    fn a_terminal_end_drops_waiting_input() {
        for reason in [
            EndReason::PaneGone,
            EndReason::PaneExited,
            EndReason::Incompatible("x".into()),
            EndReason::Unreachable,
        ] {
            let mut st = bare_state();
            st.requeue_input(b"typed".to_vec());
            st.end(reason);
            assert!(st.pending_input.is_empty());
            assert_eq!(st.pending_input_bytes, 0);
            st.requeue_input(b"late".to_vec());
            assert!(st.pending_input.is_empty());
        }
    }

    // A zero size is clamped, so the server is never asked for a 0-cell grid.
    #[test]
    fn size_clamps_to_one_cell() {
        assert_eq!(Size::new(0, 0), Size { cols: 1, rows: 1 });
        assert_eq!(Size::new(80, 24), Size { cols: 80, rows: 24 });
    }

    // Every send takes the shared state once, and that wait is recorded, even for a send
    // that turns out to be a no-op.
    #[test]
    fn send_records_its_lock_wait_when_probing() {
        let server = crate::stream::MemServer::new(Size::new(80, 24));
        let stream = ByteStream::connect(
            server.port(),
            PaneId("p".into()),
            Size::new(80, 24),
            0,
            Arc::new(|| {}),
        );
        let reg = keitora_probe_counters::Registry::new();
        stream.send_probed(Out::Input(b"a".to_vec()), &reg).unwrap();
        stream.send_probed(Out::Input(Vec::new()), &reg).unwrap();
        let wait = reg.hist(Hist::StreamSendLockWait);
        assert_eq!(wait.n, 2);
        assert_eq!(
            reg.hist(Hist::StreamReaderLockWait).n,
            0,
            "only the send side"
        );
    }

    // The reader takes the shared state once per received message, its last one included,
    // and records each wait.
    #[test]
    fn the_reader_records_its_lock_wait_per_message() {
        let server = crate::stream::MemServer::new(Size::new(80, 24));
        let (st, _lane) = state_with_lane();
        let shared = Arc::new(Shared {
            state: Mutex::new(st),
            stop: Condvar::new(),
            wake: Arc::new(|| {}),
            wake_pending: AtomicBool::new(false),
        });
        let pane = PaneId("p".into());
        let reader = Reader {
            shared,
            port: server.port(),
            pane: pane.clone(),
            history_rows: 0,
            sleeper: None,
        };
        // Queued before the reader runs: the Snapshot, two writes and the exit, so the
        // run returns on its own with every message delivered.
        let link = server.port().open(&pane, Size::new(80, 24), 0).unwrap();
        server.push(b"one");
        server.push(b"two");
        server.exit();
        let reg = keitora_probe_counters::Registry::new();
        assert!(matches!(
            reader.run_link_probed(&*link, &reg),
            LinkOutcome::Finished
        ));
        assert_eq!(reg.hist(Hist::StreamReaderLockWait).n, 4);
        assert_eq!(
            reg.hist(Hist::StreamSendLockWait).n,
            0,
            "only the reader side"
        );
    }
}
