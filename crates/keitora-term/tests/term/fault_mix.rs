//! Property: whatever mix of output, events and faults the server produces,
//! once it goes quiet the `Screen` holds exactly the server's true byte
//! sequence and exactly the events pushed since the Snapshot it last reset to.

use crate::common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::rng::XorShift;
use common::{connect_port, Recording, TIMEOUT};
use keitora_term::stream::{
    ClientMsg, Link, LinkError, LinkMsg, MemServer, PaneId, Pump, Size, StreamEvent, StreamPort,
};

const SEEDS: u64 = 256;
const STEPS: usize = 40;
const MAX_CHUNK: u64 = 64 * 1024;

fn random_bytes(rng: &mut XorShift) -> Vec<u8> {
    let len = rng.below(MAX_CHUNK + 1) as usize;
    let fill = rng.next_u64().to_le_bytes();
    (0..len).map(|i| fill[i % 8] ^ (i as u8)).collect()
}

fn random_event(rng: &mut XorShift) -> StreamEvent {
    match rng.below(4) {
        0 => StreamEvent::Resize {
            cols: 20 + rng.below(200) as u16,
            rows: 5 + rng.below(60) as u16,
            cell_width_px: 0,
            cell_height_px: 0,
        },
        1 => StreamEvent::DefaultPalette {
            palette: vec![[rng.below(256) as u8, 0, 0]; 256],
        },
        2 => StreamEvent::ColorScheme {
            light: [None, Some(true), Some(false)][rng.below(3) as usize],
        },
        _ => StreamEvent::Mode {
            mode: rng.below(3000) as u16,
            enabled: rng.below(2) == 0,
        },
    }
}

/// How the stream reaches the server.
#[derive(Clone, Copy)]
enum Writer {
    /// Straight to the `MemServer`.
    Direct,
    /// Every Snapshot request the client writes arrives late, as when the
    /// writer thread is descheduled under load.
    SlowAsks,
}

/// How late a [`SlowAsksPort`] delivers each Snapshot request.
const SLOW_ASK: Duration = Duration::from_millis(20);

/// A `MemServer` port whose links deliver the client's Snapshot requests late.
struct SlowAsksPort(MemServer);

struct SlowAsksLink(Box<dyn Link>);

impl Link for SlowAsksLink {
    fn recv(&self) -> Result<LinkMsg, LinkError> {
        self.0.recv()
    }
    fn send(&self, msg: ClientMsg) -> Result<(), LinkError> {
        if matches!(msg, ClientMsg::SnapshotRequest { .. }) {
            std::thread::sleep(SLOW_ASK);
        }
        self.0.send(msg)
    }
    fn close(&self) {
        self.0.close();
    }
}

impl StreamPort for SlowAsksPort {
    fn open(
        &self,
        pane: &PaneId,
        size: Size,
        history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError> {
        let inner = self.0.port().open(pane, size, history_rows)?;
        Ok(Box::new(SlowAsksLink(inner)))
    }
}

/// The faults one seed's script injected while a client link was open (so
/// the stream had to recover from each).
#[derive(Default)]
struct Hits {
    /// Gaps, overflows and restarts.
    faults: u32,
    restarts: u32,
    /// How many Snapshot requests had reached the server at the last fault.
    requests_at_last: usize,
}

fn run_seed(seed: u64, writer: Writer) -> (keitora_term::stream::StreamDiagnostics, Hits) {
    let mut rng = XorShift::new(seed);
    let server = MemServer::new(common::SIZE);
    let port: Arc<dyn StreamPort> = match writer {
        Writer::Direct => server.port(),
        Writer::SlowAsks => Arc::new(SlowAsksPort(server.clone())),
    };
    let (mut stream, _sleeper) = connect_port(port, 500);
    let mut screen = Recording::default();
    // The script starts on an open link, however late the reader thread runs.
    common::wait_until("the first link", || server.connected());
    let mut hits = Hits::default();
    let mut hit = |server: &MemServer, restart: bool| {
        if server.connected() {
            hits.faults += 1;
            hits.restarts += u32::from(restart);
            hits.requests_at_last = server.snapshot_requests();
        }
    };

    for _ in 0..STEPS {
        match rng.below(100) {
            0..=44 => server.push(&random_bytes(&mut rng)),
            45..=59 => server.event(random_event(&mut rng)),
            60..=64 => {
                hit(&server, false);
                server.gap();
            }
            65..=69 => {
                hit(&server, false);
                server.overflow();
            }
            70..=74 => {
                hit(&server, true);
                server.restart(true);
            }
            75..=79 => server.fail_opens(rng.below(3) as u32),
            _ => {
                for _ in 0..=rng.below(3) {
                    if let Pump::Ended(reason) = stream.pump(&mut screen) {
                        panic!("seed {seed}: stream ended mid-run: {reason:?}");
                    }
                }
            }
        }
    }
    // A final write, so a trailing lost byte is noticed like any other gap.
    server.push(b"$ ");

    let truth = server.bytes();
    let start = Instant::now();
    loop {
        // Quiet, in this order: the reader has taken every server message and
        // waits; the writer has handed the server everything (it answers on
        // receipt); and nothing reached the reader meanwhile, so neither thread
        // can make more work. Only then does an idle pump mean the screen is
        // final.
        let quiet = common::quiet(&server, &stream);
        let pump = stream.pump(&mut screen);
        if let Pump::Ended(reason) = &pump {
            panic!("seed {seed}: stream ended: {reason:?}");
        }
        let settled = quiet
            && pump == Pump::Idle
            && server.connected()
            && screen.last.is_some()
            && screen.last == server.last_snapshot()
            && screen.bytes == truth;
        if settled {
            break;
        }
        assert!(
            start.elapsed() < TIMEOUT,
            "seed {seed}: the screen never matched the server (screen {} bytes, server {} bytes, \
             last reset at {:?}, server snapshot at {:?}, diagnostics {:?})",
            screen.bytes.len(),
            truth.len(),
            screen.last.as_ref().map(|s| s.offset),
            server.last_snapshot().map(|s| s.offset),
            stream.diagnostics(),
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        screen.events,
        server.events_since_last_snapshot(),
        "seed {seed}: events since the last reset differ"
    );
    // Settled means quiet: nothing the stream set in motion lands later (a slow
    // writer's delay runs on the lane, which the quiet reading waits through).
    let settled_calls = screen.calls.len();
    let settled_diagnostics = stream.diagnostics();
    let pump = stream.pump(&mut screen);
    assert_eq!(
        pump,
        Pump::Idle,
        "seed {seed}: work appeared after the stream settled: {:?} (diagnostics at settle {:?}, \
         now {:?})",
        &screen.calls[settled_calls..],
        settled_diagnostics,
        stream.diagnostics(),
    );
    let d = stream.diagnostics();
    // Every fault that hit an open link was recovered from: resubscribed
    // (resync) or reopened, and a restart always by reopening. A Snapshot the
    // client asked for that reached the server after the last fault (after a
    // Resize, say) drops what was undelivered and covers the faults itself, so
    // the client never saw them and had nothing to recover from.
    let covered = server.snapshot_requests() > hits.requests_at_last;
    if hits.faults > 0 && !covered {
        assert!(
            d.resyncs + d.reconnects > 0,
            "seed {seed}: {} faults and no recovery: {d:?}",
            hits.faults
        );
    }
    if hits.restarts > 0 {
        assert!(
            d.reconnects > 0,
            "seed {seed}: a restart and no reconnect: {d:?}"
        );
    }
    (d, hits)
}

#[test]
fn screen_matches_the_server_after_any_fault_mix() {
    let start = Instant::now();
    let (mut resyncs, mut reconnects, mut faulted, mut restarted) = (0, 0, 0, 0);
    for seed in 0..SEEDS {
        let (d, hits) = run_seed(seed, Writer::Direct);
        resyncs += d.resyncs;
        reconnects += d.reconnects;
        faulted += u64::from(hits.faults > 0);
        restarted += u64::from(hits.restarts > 0);
    }
    eprintln!(
        "fault mix: {SEEDS} seeds in {:?}, {resyncs} resyncs, {reconnects} reconnects, \
         {faulted} seeds faulted, {restarted} restarted",
        start.elapsed()
    );
    // The faults really happened, on open links: the property was not checked
    // on a quiet run. (Each seed checked its own recoveries; how many faults
    // one recovery absorbs depends on scheduling, so the totals are not bounded.)
    assert!(faulted > SEEDS * 3 / 4 && restarted > SEEDS / 2);
}

// The same property when the stream's own Snapshot requests reach the server
// late: the screen only counts as settled once the stream waits for nothing.
#[test]
fn screen_matches_the_server_when_the_stream_s_requests_arrive_late() {
    for seed in 0..64 {
        run_seed(seed, Writer::SlowAsks);
    }
}
