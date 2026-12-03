//! Shared test helpers: a recording `Screen`, a recording `Sleeper`, waiting.

#![allow(dead_code)] // each test binary uses a different subset

pub mod rng;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use keitora_stream::{
    ByteStream, HistoryChunk, MemServer, PaneId, Pump, Screen, Size, Sleeper, Snapshot,
    StreamEvent, StreamPort, Wake,
};

/// One `Screen` call, summarised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    Reset {
        offset: u64,
    },
    Feed(usize),
    Event(StreamEvent),
    History {
        before_row: u64,
        first_row: u64,
        rows: u16,
    },
}

/// Holds what a terminal model would: the last Snapshot's replay plus every
/// byte fed since, the events since that reset, and the history chunks.
#[derive(Default)]
pub struct Recording {
    pub bytes: Vec<u8>,
    pub events: Vec<StreamEvent>,
    pub last: Option<Snapshot>,
    pub chunks: Vec<HistoryChunk>,
    pub calls: Vec<Call>,
}

impl Screen for Recording {
    fn reset(&mut self, snapshot: &Snapshot) {
        self.bytes = snapshot.ansi().to_vec();
        self.events.clear();
        self.last = Some(snapshot.clone());
        self.calls.push(Call::Reset {
            offset: snapshot.offset,
        });
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
        self.calls.push(Call::Feed(bytes.len()));
    }

    fn event(&mut self, event: &StreamEvent) {
        self.events.push(event.clone());
        self.calls.push(Call::Event(event.clone()));
    }

    fn history(&mut self, chunk: &HistoryChunk) {
        self.chunks.push(chunk.clone());
        self.calls.push(Call::History {
            before_row: chunk.before_row,
            first_row: chunk.first_row,
            rows: chunk.rows,
        });
    }
}

/// Records every backoff wait instead of sleeping.
#[derive(Default)]
pub struct RecordingSleeper(pub Mutex<Vec<Duration>>);

impl Sleeper for RecordingSleeper {
    fn sleep(&self, duration: Duration) {
        self.0.lock().unwrap().push(duration);
    }
}

impl RecordingSleeper {
    pub fn millis(&self) -> Vec<u64> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|d| d.as_millis() as u64)
            .collect()
    }
}

pub const SIZE: Size = Size { cols: 80, rows: 24 };
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// Counts wake calls.
pub fn counting_wake() -> (Wake, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    (
        Arc::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }),
        count,
    )
}

/// A stream on `server` whose reconnect waits are recorded, not slept.
pub fn connect(server: &MemServer, history_rows: u16) -> (ByteStream, Arc<RecordingSleeper>) {
    connect_port(server.port(), history_rows)
}

/// [`connect`] through `port`, a wrapper around a server's port.
pub fn connect_port(
    port: Arc<dyn StreamPort>,
    history_rows: u16,
) -> (ByteStream, Arc<RecordingSleeper>) {
    let sleeper = Arc::new(RecordingSleeper::default());
    let stream = ByteStream::connect_with_sleeper(
        port,
        PaneId("w1:p1".into()),
        SIZE,
        history_rows,
        Arc::new(|| {}),
        sleeper.clone(),
    );
    (stream, sleeper)
}

/// Polls `cond` until it holds; panics with `what` after `TIMEOUT`.
pub fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < TIMEOUT, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Waits until nothing more is under way between `stream` and `server`: the client has taken
/// every message of the open link and waits for the next (`quiet()`), and its writer lane is
/// empty (every queued send returned), with the same `quiet()` reading on both sides of the
/// lane check, so nothing reached the client in between. Then "nothing more happened" can be
/// asserted at a point where it would have happened. Reads in that order (the lane between
/// the two `quiet()` readings) and retries until `TIMEOUT`. `quiet()` is `None` while no link
/// is open, so it waits through a reconnect; after the stream has ended it waits to `TIMEOUT`.
pub fn settle(server: &MemServer, stream: &ByteStream) {
    wait_until("the stream to settle", || quiet(server, stream));
}

/// One reading of [`settle`]'s condition: the client has taken every message and waits, the
/// writer lane is empty, and nothing reached the client across the lane check.
pub fn quiet(server: &MemServer, stream: &ByteStream) -> bool {
    let Some(before) = server.quiet() else {
        return false;
    };
    stream.diagnostics().lane_pending == 0 && server.quiet() == Some(before)
}

/// Pumps until the stream reports something other than `Idle`.
pub fn pump_until_change(stream: &mut ByteStream, screen: &mut Recording) -> Pump {
    let start = Instant::now();
    loop {
        let pump = stream.pump(screen);
        if pump != Pump::Idle {
            return pump;
        }
        assert!(
            start.elapsed() < TIMEOUT,
            "timed out waiting for the stream"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Pumps until `Ended` and returns its reason.
pub fn pump_until_ended(
    stream: &mut ByteStream,
    screen: &mut Recording,
) -> keitora_stream::EndReason {
    let start = Instant::now();
    loop {
        if let Pump::Ended(reason) = stream.pump(screen) {
            return reason;
        }
        assert!(start.elapsed() < TIMEOUT, "timed out waiting for the end");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Connects and pumps the first Snapshot.
pub fn connected(
    server: &MemServer,
    history_rows: u16,
) -> (ByteStream, Recording, Arc<RecordingSleeper>) {
    let (mut stream, sleeper) = connect(server, history_rows);
    let mut screen = Recording::default();
    wait_until("the first snapshot", || {
        stream.pump(&mut screen);
        screen.last.is_some()
    });
    (stream, screen, sleeper)
}
