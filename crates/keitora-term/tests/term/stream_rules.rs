//! The stream's fixed rules against the in-memory server: pump budget, local
//! overflow, Snapshot ordering, history fill, resize dedupe, input queueing
//! and limits, reconnect backoff and wake coalescing.

use crate::common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};

use common::{connect, connected, counting_wake, pump_until_change, wait_until, Call, Recording};
use keitora_term::stream::{
    ByteStream, ClientMsg, Link, LinkError, LinkMsg, MemServer, Out, PaneId, Pump, SendError, Size,
    SnapshotReason, StreamEvent, StreamPort, TrySend,
};

const KIB: usize = 1024;

/// `Resize` events the screen saw, across resets.
fn resize_events(screen: &Recording) -> usize {
    screen
        .calls
        .iter()
        .filter(|c| matches!(c, Call::Event(StreamEvent::Resize { .. })))
        .count()
}

fn resets(screen: &Recording) -> usize {
    screen
        .calls
        .iter()
        .filter(|c| matches!(c, Call::Reset { .. }))
        .count()
}

fn mode(n: u16) -> StreamEvent {
    StreamEvent::Mode {
        mode: n,
        enabled: true,
    }
}

// One pump feeds exactly 256 KiB and says more remains; events between chunks
// keep their order across the budget boundary; resets and events cost nothing.
#[test]
fn pump_feeds_256_kib_per_call_and_reports_more() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    screen.calls.clear();
    let chunk = vec![b'a'; 100 * KIB];
    for i in 0..6 {
        server.push(&chunk);
        server.event(mode(i));
    }
    wait_until("600 KiB queued", || {
        stream.diagnostics().queued_bytes == 600 * KIB
    });

    let fed = |calls: &[Call]| -> usize {
        calls
            .iter()
            .map(|c| if let Call::Feed(n) = c { *n } else { 0 })
            .sum()
    };
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: true });
    assert_eq!(fed(&screen.calls), 256 * KIB);
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: true });
    assert_eq!(fed(&screen.calls), 512 * KIB);
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: false });
    assert_eq!(fed(&screen.calls), 600 * KIB);
    assert_eq!(stream.pump(&mut screen), Pump::Idle);

    // Order: each event comes right after the 100 KiB written before it.
    let mut since_event = 0;
    let mut events = 0;
    for call in &screen.calls {
        match call {
            Call::Feed(n) => since_event += n,
            Call::Event(e) => {
                assert_eq!(since_event, 100 * KIB, "event {events} out of order");
                assert_eq!(*e, mode(events));
                since_event = 0;
                events += 1;
            }
            other => panic!("unexpected call {other:?}"),
        }
    }
    assert_eq!(events, 6);
    assert_eq!(screen.bytes.len(), 600 * KIB);
}

// More than 8 MiB queued without a pump drops the queue and resubscribes: the
// next pump starts with one reset (epoch +1, resyncs +1) and the dropped bytes
// are never fed.
#[test]
fn local_overflow_drops_the_queue_and_resets_once() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    let before = stream.diagnostics();
    screen.calls.clear();
    let chunk = vec![b'z'; 64 * KIB];
    for _ in 0..(8 * 1024 / 64 + 1) {
        server.push(&chunk);
    }
    let total = server.bytes().len();
    wait_until("the resubscribe request", || {
        server.snapshot_requests() == 1
    });
    assert!(matches!(
        pump_until_change(&mut stream, &mut screen),
        Pump::Changed { .. }
    ));
    let after = stream.diagnostics();
    assert_eq!(after.epoch, before.epoch + 1);
    assert_eq!(after.resyncs, before.resyncs + 1);
    let snapshot = server.last_snapshot().unwrap();
    assert_eq!(snapshot.reason, SnapshotReason::Requested);
    assert_eq!(
        screen.calls.first(),
        Some(&Call::Reset {
            offset: snapshot.offset
        })
    );
    while stream.pump(&mut screen) != Pump::Idle {}
    let fed: usize = screen
        .calls
        .iter()
        .map(|c| if let Call::Feed(n) = c { *n } else { 0 })
        .sum();
    assert_eq!(
        fed,
        total - snapshot.offset as usize,
        "only bytes after the snapshot are fed"
    );
    assert_eq!(screen.bytes, server.bytes());
}

// A Snapshot discards everything queued before it: the screen sees the reset,
// then only the later bytes; the discard counts as one resync.
#[test]
fn snapshot_discards_earlier_queued_work() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    let before = stream.diagnostics();
    screen.calls.clear();
    server.push(b"stale");
    server.event(mode(1));
    wait_until("the stale bytes queued", || {
        stream.diagnostics().queued_bytes == 5
    });
    server.overflow();
    server.push(b"fresh");
    wait_until("the snapshot and the fresh bytes", || {
        let d = stream.diagnostics();
        d.resyncs == before.resyncs + 1 && d.queued_bytes == 5
    });
    while stream.pump(&mut screen) != Pump::Idle {}
    assert_eq!(screen.calls, [Call::Reset { offset: 5 }, Call::Feed(5)]);
    assert_eq!(screen.bytes, b"stalefresh");
    assert!(screen.events.is_empty());
    assert_eq!(stream.diagnostics().resyncs, before.resyncs + 1);
}

// An offset gap is treated as loss: the stream asks for a Snapshot on the same
// link and the screen ends up with the true bytes after one reset.
#[test]
fn offset_gap_resubscribes_with_one_reset() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    let before = stream.diagnostics();
    server.push(b"ab");
    server.gap();
    server.push(b"cd");
    wait_until("the gap snapshot", || server.snapshot_requests() == 1);
    wait_until("the screen to catch up", || {
        stream.pump(&mut screen);
        screen.bytes == server.bytes()
    });
    let after = stream.diagnostics();
    assert_eq!(after.resyncs, before.resyncs + 1);
    assert_eq!(
        after.reconnects, 0,
        "a gap is recovered without reconnecting"
    );
    assert_eq!(server.opens(), 1);
}

// A link that drops after its Snapshot reconnects at once, counts one resync
// and one reconnect, and the screen catches up from the new Snapshot.
#[test]
fn dropped_link_reconnects_and_resets() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, sleeper) = connected(&server, 0);
    server.push(b"one ");
    server.restart(true);
    server.push(b"two");
    wait_until("the reconnect", || {
        stream.pump(&mut screen);
        screen.bytes == b"one two" && server.connected()
    });
    let d = stream.diagnostics();
    assert_eq!((d.resyncs, d.reconnects), (1, 1));
    assert!(
        sleeper.millis().is_empty(),
        "the first retry after a drop is immediate"
    );
    // Offsets count from the restart: 0, or 3 if "two" was written first.
    let offset = server.last_snapshot().unwrap().offset;
    assert!(
        offset == 0 || offset == 3,
        "offsets restart with the server, got {offset}"
    );
}

fn history_screen_rows(screen: &Recording) -> Vec<(u64, u64, u16)> {
    screen
        .chunks
        .iter()
        .map(|c| (c.before_row, c.first_row, c.rows))
        .collect()
}

// The window rows the Snapshot lacked arrive as history chunks after the reset,
// newest first, one request in flight at a time; a fetch the caller asks for
// during the fill is a no-op, and once the fill is done it asks for the chunk
// above the oldest row delivered (once, however often it is asked).
#[test]
fn history_fill_fetches_the_missing_window_one_chunk_at_a_time() {
    let server = MemServer::new(common::SIZE);
    server.history(2000, 1500, 300);
    server.hold_history(true);
    let (mut stream, mut screen, _) = connected(&server, 1500);
    let state = screen.last.as_ref().unwrap().state().clone();
    assert_eq!(
        (
            state.history_first_row,
            state.history_rows_sent,
            state.window_rows
        ),
        (1700, 300, 1500)
    );
    wait_until("the first fill request", || {
        server.history_requests().len() == 1
    });
    assert!(!stream.diagnostics().can_fetch_older, "the fill runs");
    stream.send(Out::FetchOlder).unwrap();
    common::settle(&server, &stream);
    assert_eq!(
        server.history_requests(),
        [(1700, 500)],
        "one request in flight"
    );

    for expected in 2..=3 {
        assert!(server.answer_history());
        wait_until("the next history request", || {
            server.history_requests().len() == expected
        });
    }
    assert!(server.answer_history());
    wait_until("the fill to finish", || {
        stream.diagnostics().can_fetch_older
    });
    stream.send(Out::FetchOlder).unwrap();
    stream.send(Out::FetchOlder).unwrap();
    wait_until("the older request", || server.history_requests().len() == 4);
    assert!(!stream.diagnostics().can_fetch_older, "one in flight");
    assert!(server.answer_history());
    common::settle(&server, &stream);
    assert_eq!(
        server.history_requests(),
        [(1700, 500), (1200, 500), (700, 200), (500, 500)]
    );
    wait_until("four chunks", || {
        stream.pump(&mut screen);
        screen.chunks.len() == 4
    });
    assert_eq!(
        history_screen_rows(&screen),
        [
            (1700, 1200, 500),
            (1200, 700, 500),
            (700, 500, 200),
            (500, 0, 500)
        ]
    );
    let filled: u32 = screen.chunks[..3].iter().map(|c| u32::from(c.rows)).sum();
    assert_eq!(filled, 1200);
    assert!(matches!(screen.calls[0], Call::Reset { .. }));
    assert!(!stream.diagnostics().can_fetch_older, "row 0 is the oldest");
    stream.send(Out::FetchOlder).unwrap();
    common::settle(&server, &stream);
    assert_eq!(server.history_requests().len(), 4);
}

// After eviction the fill stops at the oldest retained row.
#[test]
fn history_fill_stops_at_the_oldest_row() {
    let server = MemServer::new(common::SIZE);
    server.history(2000, 1500, 300);
    server.evict(1500);
    let (mut stream, mut screen, _) = connected(&server, 1500);
    wait_until("one chunk", || {
        stream.pump(&mut screen);
        !screen.chunks.is_empty()
    });
    common::settle(&server, &stream);
    stream.pump(&mut screen);
    assert_eq!(server.history_requests(), [(1700, 500)]);
    assert_eq!(history_screen_rows(&screen), [(1700, 1500, 200)]);
    assert_eq!(screen.chunks[0].oldest_row, 1500);
}

// A chunk from before a resize (a stale history epoch) is dropped, not
// delivered, and the resize cancels the rest of the fill: the next request
// comes from the Snapshot the resize asks for.
#[test]
fn stale_history_chunk_is_dropped_after_a_resize() {
    let server = MemServer::new(common::SIZE);
    server.history(2000, 1500, 300);
    server.hold_history(true);
    let (mut stream, mut screen, _) = connected(&server, 1500);
    wait_until("the first fill request", || {
        server.history_requests().len() == 1
    });
    server.event(StreamEvent::Resize {
        cols: 100,
        rows: 30,
        cell_width_px: 0,
        cell_height_px: 0,
    });
    assert!(server.answer_history());
    server.push(b"after");
    wait_until("the bytes after the chunk", || {
        stream.pump(&mut screen);
        screen.bytes == b"after"
    });
    assert!(screen.chunks.is_empty(), "the stale chunk was delivered");
    wait_until("the fill from the new snapshot", || {
        server.history_requests().len() == 2
    });
    assert_eq!(server.snapshot_requests(), 1);
    let first_row = server.last_snapshot().unwrap().state().history_first_row;
    assert_eq!(server.history_requests()[1].0, first_row);
}

// The stale chunk arriving after the renumbering Snapshot, when the new fill
// asks for the same row: the stale reply doesn't stand in for the new request,
// so the stream asks once and waits for its own answer.
#[test]
fn a_stale_chunk_naming_the_same_row_does_not_answer_the_new_fill() {
    let server = MemServer::new(common::SIZE);
    server.history(2000, 1500, 300);
    server.hold_history(true);
    let (stream, _screen, _) = connected(&server, 1500);
    wait_until("the first fill request", || {
        server.history_requests().len() == 1
    });
    server.event(StreamEvent::Resize {
        cols: 100,
        rows: 30,
        cell_width_px: 0,
        cell_height_px: 0,
    });
    wait_until("the new fill request", || {
        server.history_requests().len() == 2
    });
    let [old, new] = server.history_requests()[..] else {
        unreachable!()
    };
    assert_eq!(old.0, new.0, "the case: both ask for the same row");
    // The held first request's chunk, of the old epoch.
    assert!(server.answer_history());
    common::settle(&server, &stream);
    assert_eq!(
        server.history_requests().len(),
        2,
        "the stale chunk made the stream ask again: {:?}",
        server.history_requests()
    );
}

// A confirmed resize renumbers the server's history, so the stream asks for
// one Snapshot to number it again and older history can be fetched after it.
// While a newer request is pending (a drag) it waits: one Snapshot for the
// whole drag, after its last size is confirmed.
#[test]
fn a_settled_resize_asks_for_one_snapshot_so_older_history_is_fetched_again() {
    let server = MemServer::new(common::SIZE);
    server.history(2000, 300, 300);
    let (mut stream, mut screen, _) = connected(&server, 300);
    let fetchable = |stream: &mut ByteStream, screen: &mut Recording| {
        stream.pump(screen);
        stream.diagnostics().can_fetch_older
    };
    wait_until("older history", || fetchable(&mut stream, &mut screen));
    server.hold_resizes(true);
    for cols in 100..103 {
        stream.send(Out::Resize(Size::new(cols, 30))).unwrap();
    }
    wait_until("the drag's requests", || server.resizes().len() == 3);
    assert!(server.answer_resize());
    assert!(server.answer_resize());
    wait_until("two confirmations", || {
        stream.pump(&mut screen);
        resize_events(&screen) == 2
    });
    assert!(!stream.diagnostics().can_fetch_older);
    assert_eq!(server.snapshot_requests(), 0, "a newer size is pending");
    assert!(server.answer_resize());
    wait_until("the snapshot after the drag", || {
        stream.pump(&mut screen);
        resets(&screen) == 2
    });
    wait_until("older history again", || {
        fetchable(&mut stream, &mut screen)
    });
    assert_eq!(server.snapshot_requests(), 1);
    stream.send(Out::FetchOlder).unwrap();
    wait_until("the older chunk", || {
        stream.pump(&mut screen);
        !screen.chunks.is_empty()
    });
    assert_eq!(server.history_requests(), [(1700, 500)]);
    common::settle(&server, &stream);
    assert_eq!(server.snapshot_requests(), 1, "one snapshot per resize");
}

// A new Snapshot restarts the fill from that Snapshot.
#[test]
fn reset_restarts_the_history_fill() {
    let server = MemServer::new(common::SIZE);
    server.history(2000, 1500, 300);
    let (mut stream, mut screen, _) = connected(&server, 1500);
    wait_until("the first fill", || {
        stream.pump(&mut screen);
        screen.chunks.len() == 3
    });
    server.overflow();
    wait_until("the second fill", || {
        stream.pump(&mut screen);
        screen.chunks.len() == 6
    });
    assert_eq!(server.history_requests().len(), 6);
    assert_eq!(server.history_requests()[3], (1700, 500));
    let resets = screen
        .calls
        .iter()
        .filter(|c| matches!(c, Call::Reset { .. }))
        .count();
    assert_eq!(resets, 2);
}

// Resize requests are deduplicated against the last request and the confirmed
// size; the reconnect hello carries the last request.
#[test]
fn resize_requests_are_deduplicated() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    let a = Size::new(100, 30);
    stream.send(Out::Resize(common::SIZE)).unwrap();
    stream.send(Out::Resize(a)).unwrap();
    stream.send(Out::Resize(a)).unwrap();
    wait_until("the resize", || server.resizes() == [a]);
    // Confirmed: the Snapshot it asks for (history was renumbered) follows.
    wait_until("the confirmation", || {
        stream.pump(&mut screen);
        resets(&screen) == 2
    });

    // The server picks its own size; asking for it again sends nothing.
    let b = Size::new(90, 20);
    server.event(StreamEvent::Resize {
        cols: b.cols,
        rows: b.rows,
        cell_width_px: 0,
        cell_height_px: 0,
    });
    wait_until("the server's size", || {
        stream.pump(&mut screen);
        resets(&screen) == 3
    });
    stream.send(Out::Resize(b)).unwrap();

    let c = Size::new(120, 40);
    stream.send(Out::Resize(c)).unwrap();
    wait_until("the changed size", || server.resizes().len() == 2);
    common::settle(&server, &stream);
    assert_eq!(server.resizes(), [a, c]);

    server.restart(true);
    wait_until("the reconnect", || server.hellos().len() == 2);
    assert_eq!(server.hellos()[1].0, c);
}

// A confirmation of an older request does not settle a newer one: going back
// to the older size while the newer is still on its way is sent, so the grid
// ends at the size asked for last. A size the server already has is not sent,
// but a reconnect's hello still carries it.
#[test]
fn a_resize_back_to_an_older_size_is_sent_while_a_newer_one_is_pending() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    server.hold_resizes(true);
    let (a, b) = (Size::new(100, 30), Size::new(110, 35));
    stream.send(Out::Resize(a)).unwrap();
    stream.send(Out::Resize(b)).unwrap();
    wait_until("both requests", || server.resizes() == [a, b]);
    assert!(server.answer_resize());
    wait_until("a confirmed", || {
        stream.pump(&mut screen);
        resize_events(&screen) == 1
    });
    stream.send(Out::Resize(a)).unwrap();
    wait_until("the way back to a", || server.resizes().len() == 3);
    assert_eq!(server.resizes(), [a, b, a]);
    assert!(server.answer_resize());
    assert!(server.answer_resize());
    // Settled at a: the Snapshot it asks for follows (and may drop the
    // events it overtakes in the queue).
    wait_until("b and a confirmed", || {
        stream.pump(&mut screen);
        resets(&screen) == 2
    });
    assert_eq!(server.size(), a, "the grid ends at the last request");

    // The server picks its own size: asking for it sends nothing, and the
    // reconnect's hello carries it.
    server.hold_resizes(false);
    let c = Size::new(90, 20);
    server.event(StreamEvent::Resize {
        cols: c.cols,
        rows: c.rows,
        cell_width_px: 0,
        cell_height_px: 0,
    });
    wait_until("the server's size", || {
        stream.pump(&mut screen);
        resets(&screen) == 3
    });
    stream.send(Out::Resize(c)).unwrap();
    server.restart(true);
    wait_until("the reconnect", || server.hellos().len() == 2);
    assert_eq!(server.hellos()[1].0, c);
    assert_eq!(server.resizes().len(), 3);
}

// Input before the first Snapshot is queued up to 64 KiB, then refused with
// QueueFull; what was queued is flushed in order once the Snapshot arrives.
#[test]
fn input_before_the_snapshot_is_queued_capped_and_flushed_in_order() {
    let server = MemServer::new(common::SIZE);
    server.fail_opens(1);
    let gate = Arc::new(std::sync::Barrier::new(2));
    // A sleeper that holds the retry until the test has queued its input.
    struct Gate(Arc<std::sync::Barrier>);
    impl keitora_term::stream::Sleeper for Gate {
        fn sleep(&self, _: std::time::Duration) {
            self.0.wait();
        }
    }
    let mut stream = ByteStream::connect_with_sleeper(
        server.port(),
        PaneId("w1:p1".into()),
        common::SIZE,
        0,
        Arc::new(|| {}),
        Arc::new(Gate(gate.clone())),
    );
    let first = vec![b'1'; 32 * KIB];
    let second = vec![b'2'; 32 * KIB];
    stream.send(Out::Input(first.clone())).unwrap();
    stream.send(Out::Input(second.clone())).unwrap();
    assert_eq!(
        stream.send(Out::Input(vec![b'3'])),
        Err(SendError::QueueFull)
    );
    assert!(
        server.input().is_empty(),
        "nothing is sent before the snapshot"
    );
    gate.wait();

    let mut screen = Recording::default();
    pump_until_change(&mut stream, &mut screen);
    wait_until("the flush", || server.input().len() == 64 * KIB);
    stream.send(Out::Input(b"after".to_vec())).unwrap();
    wait_until("live input", || server.input().len() == 64 * KIB + 5);
    let mut expected = first;
    expected.extend(second);
    expected.extend(b"after");
    assert_eq!(server.input(), expected);
    assert_eq!(server.input_messages(), 3);
}

// Input typed while reconnecting is kept and flushed after the next Snapshot.
#[test]
fn input_during_a_reconnect_is_kept() {
    let server = MemServer::new(common::SIZE);
    let (stream, _screen, _) = connected(&server, 0);
    server.fail_opens(3);
    server.restart(true);
    // Once the stream has noticed the drop, input is kept until a Snapshot.
    wait_until("a reconnect attempt", || server.opens() >= 2);
    stream.send(Out::Input(b"typed".to_vec())).unwrap();
    wait_until("the typed bytes", || server.input() == b"typed");
}

// An input over 1 MiB is refused whole; exactly 1 MiB is sent as one message.
#[test]
fn input_limit_is_one_mib_never_split() {
    let server = MemServer::new(common::SIZE);
    let (stream, _screen, _) = connected(&server, 0);
    assert_eq!(
        stream.send(Out::Input(vec![b'x'; 1024 * KIB + 1])),
        Err(SendError::TooLarge)
    );
    stream.send(Out::Input(vec![b'y'; 1024 * KIB])).unwrap();
    wait_until("the 1 MiB input", || server.input().len() == 1024 * KIB);
    assert_eq!(server.input_messages(), 1);
    assert!(server.input().iter().all(|&b| b == b'y'));
}

// Reconnect waits follow 50, 100, 200, 400, 800, 1600, 2000 ms and stay at
// 2 s; the tenth consecutive failure ends the stream without a tenth wait.
#[test]
fn reconnect_backoff_sequence() {
    let server = MemServer::new(common::SIZE);
    server.fail_opens(10);
    let (mut stream, sleeper) = connect(&server, 0);
    let mut screen = Recording::default();
    common::pump_until_ended(&mut stream, &mut screen);
    assert_eq!(
        sleeper.millis(),
        [50, 100, 200, 400, 800, 1600, 2000, 2000, 2000]
    );
}

// Wake is coalesced: many queued items cause one wake until the next pump, and
// work the stream already holds (more = true) re-arms exactly one, from the
// pump itself.
#[test]
fn wake_is_coalesced_until_the_next_pump() {
    let server = MemServer::new(common::SIZE);
    let (wake, wakes) = counting_wake();
    let mut stream =
        ByteStream::connect(server.port(), PaneId("w1:p1".into()), common::SIZE, 0, wake);
    wait_until("the first wake", || wakes.load(Ordering::SeqCst) == 1);
    for _ in 0..50 {
        server.push(b"x");
    }
    wait_until("all queued", || stream.diagnostics().queued_bytes == 50);
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "one wake for everything queued"
    );
    let mut screen = Recording::default();
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: false });
    server.push(b"y");
    wait_until("the next wake", || wakes.load(Ordering::SeqCst) == 2);

    server.push(&vec![b'z'; 300 * KIB]);
    wait_until("the big push", || {
        stream.diagnostics().queued_bytes == 1 + 300 * KIB
    });
    let before = wakes.load(Ordering::SeqCst);
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: true });
    common::settle(&server, &stream);
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        before + 1,
        "one wake for held work"
    );
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: false });
}

// The in-memory server's Snapshot carries the cursor the script set last, as a
// real server's state record does; until then it is the home cell.
#[test]
fn the_mem_servers_snapshot_carries_the_scripted_cursor() {
    use keitora_term::stream::StreamPort;
    let server = MemServer::new(common::SIZE);
    let pane = PaneId("p".to_owned());
    let _first = server.port().open(&pane, common::SIZE, 0).unwrap();
    let state = server.last_snapshot().unwrap().state().clone();
    assert_eq!((state.cursor_x, state.cursor_y), (0, 0));
    server.set_cursor(7, 3);
    let _second = server.port().open(&pane, common::SIZE, 0).unwrap();
    let state = server.last_snapshot().unwrap().state().clone();
    assert_eq!((state.cursor_x, state.cursor_y), (7, 3));
}

// History chunks are parsed on the pumping thread, so one pump applies at most
// one of them; the rest wait for the next pumps, which the stream wakes for.
#[test]
fn one_history_chunk_per_pump() {
    let server = MemServer::new(common::SIZE);
    server.history(2000, 1500, 300);
    server.hold_history(true);
    let (mut stream, mut screen, _) = connected(&server, 1500);
    for expected in 1..=3 {
        wait_until("the next history request", || {
            server.history_requests().len() == expected
        });
        assert!(server.answer_history());
    }
    wait_until("the fill taken", || stream.diagnostics().can_fetch_older);
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: true });
    assert_eq!(screen.chunks.len(), 1);
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: true });
    assert_eq!(screen.chunks.len(), 2);
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: false });
    assert_eq!(screen.chunks.len(), 3);
    assert_eq!(stream.pump(&mut screen), Pump::Idle);
}

// Bytes a pump took but left over at its budget are dropped with the queue
// when a Snapshot follows: the next pump starts with the reset.
#[test]
fn a_snapshot_drops_bytes_a_pump_left_over() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    let before = stream.diagnostics();
    screen.calls.clear();
    server.push(&vec![b'a'; 300 * KIB]);
    wait_until("the bytes queued", || {
        stream.diagnostics().queued_bytes == 300 * KIB
    });
    assert_eq!(stream.pump(&mut screen), Pump::Changed { more: true });
    assert_eq!(stream.diagnostics().queued_bytes, 44 * KIB);
    server.overflow();
    wait_until("the snapshot", || {
        stream.diagnostics().resyncs == before.resyncs + 1
    });
    assert_eq!(stream.diagnostics().queued_bytes, 0);
    assert!(matches!(
        stream.pump(&mut screen),
        Pump::Changed { more: false }
    ));
    assert_eq!(
        screen.calls,
        [
            Call::Feed(256 * KIB),
            Call::Reset {
                offset: 300 * KIB as u64
            }
        ]
    );
    assert_eq!(screen.bytes, server.bytes());
    assert_eq!(stream.diagnostics().epoch, before.epoch + 1);
}

/// A link that writes inline unless told to refuse once, and whose waiting
/// sends hold until the test releases them; it records where each input went.
struct InlineLink {
    snapshot: Mutex<Option<LinkMsg>>,
    closed: Mutex<bool>,
    woken: Condvar,
    refuse_inline: Arc<AtomicBool>,
    gate: Mutex<mpsc::Receiver<()>>,
    log: Arc<Mutex<Vec<String>>>,
}

fn input_text(msg: &ClientMsg) -> String {
    match msg {
        ClientMsg::Input(b) => String::from_utf8_lossy(b).into_owned(),
        other => format!("{other:?}"),
    }
}

impl Link for InlineLink {
    fn recv(&self) -> Result<LinkMsg, LinkError> {
        if let Some(msg) = self.snapshot.lock().unwrap().take() {
            return Ok(msg);
        }
        let closed = self.closed.lock().unwrap();
        drop(self.woken.wait_while(closed, |c| !*c).unwrap());
        Err(LinkError::Closed)
    }
    fn send(&self, msg: ClientMsg) -> Result<(), LinkError> {
        let _ = self.gate.lock().unwrap().recv();
        let entry = format!("lane:{}", input_text(&msg));
        self.log.lock().unwrap().push(entry);
        Ok(())
    }
    fn try_send(&self, msg: ClientMsg) -> TrySend {
        if self.refuse_inline.swap(false, Ordering::SeqCst) {
            return TrySend::Blocked(msg);
        }
        let entry = format!("inline:{}", input_text(&msg));
        self.log.lock().unwrap().push(entry);
        TrySend::Sent
    }
    fn close(&self) {
        *self.closed.lock().unwrap() = true;
        self.woken.notify_all();
    }
}

struct InlinePort(Mutex<Option<InlineLink>>);

impl StreamPort for InlinePort {
    fn open(&self, _: &PaneId, _: Size, _: u16) -> Result<Box<dyn Link>, LinkError> {
        match self.0.lock().unwrap().take() {
            Some(link) => Ok(Box::new(link)),
            None => Err(LinkError::NotFound),
        }
    }
}

// Input is written inline when nothing waits in the writer lane; once one
// message had to take the lane, the next ones queue behind it (never inline
// ahead of it), and inline writes resume when the lane is empty again.
#[test]
fn input_goes_inline_only_behind_an_empty_lane() {
    let server = MemServer::new(common::SIZE);
    let snapshot = server
        .port()
        .open(&PaneId("p".into()), common::SIZE, 0)
        .unwrap()
        .recv()
        .unwrap();
    let (release, gate) = mpsc::channel();
    let log = Arc::new(Mutex::new(Vec::new()));
    let refuse_inline = Arc::new(AtomicBool::new(false));
    let link = InlineLink {
        snapshot: Mutex::new(Some(snapshot)),
        closed: Mutex::new(false),
        woken: Condvar::new(),
        refuse_inline: refuse_inline.clone(),
        gate: Mutex::new(gate),
        log: log.clone(),
    };
    let port = Arc::new(InlinePort(Mutex::new(Some(link))));
    let mut stream =
        ByteStream::connect(port, PaneId("p".into()), common::SIZE, 0, Arc::new(|| {}));
    let mut screen = Recording::default();
    pump_until_change(&mut stream, &mut screen);
    let logged = || log.lock().unwrap().clone();

    stream.send(Out::Input(b"a".to_vec())).unwrap();
    assert_eq!(logged(), ["inline:a"]);
    refuse_inline.store(true, Ordering::SeqCst);
    stream.send(Out::Input(b"b".to_vec())).unwrap();
    stream.send(Out::Input(b"c".to_vec())).unwrap();
    assert_eq!(logged(), ["inline:a"], "b and c wait in the lane");
    release.send(()).unwrap();
    release.send(()).unwrap();
    wait_until("the lane to drain", || logged().len() == 3);
    assert_eq!(logged(), ["inline:a", "lane:b", "lane:c"]);
    // The lane counts a message done once its send returned.
    wait_until("the lane to empty", || {
        stream.diagnostics().lane_pending == 0
    });
    stream.send(Out::Input(b"d".to_vec())).unwrap();
    assert_eq!(logged(), ["inline:a", "lane:b", "lane:c", "inline:d"]);
}

/// How a [`FlakyLink`] fails the next `Input`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fail {
    /// Its inline write reports the link broken.
    Inline,
    /// It goes to the writer lane, whose send finds the link gone.
    Lane,
    /// As `Lane`, but the failed send returns only after the stream has
    /// reconnected and taken the new link's Snapshot: a writer descheduled
    /// between the link breaking and its send returning, as under heavy load.
    LaneSlowly,
    /// Its inline write is left in flight, and then fails: none of it reaches
    /// the server (a cut frame is never applied).
    InFlightThenFlushFails,
}

impl Fail {
    /// Whether the input goes to the writer lane (its inline write is refused).
    fn is_lane(self) -> bool {
        matches!(self, Fail::Lane | Fail::LaneSlowly)
    }
}

/// A `MemServer` link that breaks itself on the next `Input` while `fail` is
/// set: the link closes (the reader reconnects) and that input never arrives.
struct FlakyLink {
    inner: Box<dyn Link>,
    fail: Arc<Mutex<Option<Fail>>>,
    server: MemServer,
    /// An `InFlight` answer's write is waiting for `flush`, which then fails.
    in_flight: Mutex<bool>,
}

impl FlakyLink {
    fn breaks_on(&self, msg: &ClientMsg, lane: bool) -> bool {
        let mut fail = self.fail.lock().unwrap();
        let hit = matches!(msg, ClientMsg::Input(_)) && fail.is_some_and(|f| f.is_lane() == lane);
        let slowly = *fail == Some(Fail::LaneSlowly);
        if hit {
            *fail = None;
            self.inner.close();
        }
        drop(fail);
        if hit && slowly {
            // Hold the writer until the reader has reopened and taken the new
            // link's Snapshot. No panic on this thread: the test's own wait
            // reports a stuck stream.
            // The second link is open and the reader has taken its Snapshot and
            // waits for more.
            let reopened = || self.server.quiet().is_some_and(|(link, _)| link >= 2);
            let start = std::time::Instant::now();
            while !reopened() && start.elapsed() < common::TIMEOUT {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        hit
    }
}

impl Link for FlakyLink {
    fn recv(&self) -> Result<LinkMsg, LinkError> {
        self.inner.recv()
    }
    fn send(&self, msg: ClientMsg) -> Result<(), LinkError> {
        if self.breaks_on(&msg, true) {
            return Err(LinkError::Closed);
        }
        self.inner.send(msg)
    }
    fn try_send(&self, msg: ClientMsg) -> TrySend {
        {
            let mut fail = self.fail.lock().unwrap();
            if *fail == Some(Fail::InFlightThenFlushFails) && matches!(msg, ClientMsg::Input(_)) {
                // The frame's write is "under way"; the flush waits for it.
                *fail = None;
                *self.in_flight.lock().unwrap() = true;
                return TrySend::InFlight(msg);
            }
        }
        if self.breaks_on(&msg, false) {
            return TrySend::Failed(msg, LinkError::Closed);
        }
        if self.fail.lock().unwrap().is_some_and(Fail::is_lane) {
            return TrySend::Blocked(msg);
        }
        match self.inner.send(msg.clone()) {
            Ok(()) => TrySend::Sent,
            Err(e) => TrySend::Failed(msg, e),
        }
    }
    fn flush(&self) -> Result<(), LinkError> {
        if std::mem::take(&mut *self.in_flight.lock().unwrap()) {
            // The link broke before the write ended.
            self.inner.close();
            return Err(LinkError::Closed);
        }
        Ok(())
    }
    fn close(&self) {
        self.inner.close();
    }
}

struct FlakyPort {
    server: MemServer,
    fail: Arc<Mutex<Option<Fail>>>,
}

impl StreamPort for FlakyPort {
    fn open(
        &self,
        pane: &PaneId,
        size: Size,
        history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError> {
        let inner = self.server.port().open(pane, size, history_rows)?;
        Ok(Box::new(FlakyLink {
            inner,
            fail: self.fail.clone(),
            server: self.server.clone(),
            in_flight: Mutex::new(false),
        }))
    }
}

/// Input whose send fails because the link broke under it is not lost: it is
/// sent again, in the order typed, after the next Snapshot on the same pane.
fn input_survives_a_failed_send(how: Fail) {
    let server = MemServer::new(common::SIZE);
    let fail = Arc::new(Mutex::new(None));
    let port = Arc::new(FlakyPort {
        server: server.clone(),
        fail: fail.clone(),
    });
    let mut stream =
        ByteStream::connect(port, PaneId("p".into()), common::SIZE, 0, Arc::new(|| {}));
    let mut screen = Recording::default();
    pump_until_change(&mut stream, &mut screen);
    stream.send(Out::Input(b"a".to_vec())).unwrap();
    wait_until("the first input", || server.input() == b"a");
    *fail.lock().unwrap() = Some(how);
    stream.send(Out::Input(b"b".to_vec())).unwrap();
    stream.send(Out::Input(b"c".to_vec())).unwrap();
    wait_until("the input sent again", || server.input() == b"abc");
    assert_eq!(stream.diagnostics().reconnects, 1);
    common::settle(&server, &stream);
    assert_eq!(server.input(), b"abc", "sent once each");
}

#[test]
fn input_whose_inline_write_fails_is_sent_after_the_next_snapshot() {
    input_survives_a_failed_send(Fail::Inline);
}

#[test]
fn input_whose_lane_write_fails_is_sent_after_the_next_snapshot() {
    input_survives_a_failed_send(Fail::Lane);
}

// An input whose write the transport left in flight, and which then failed,
// is sent again whole after the next Snapshot, in typed order.
#[test]
fn input_whose_in_flight_write_fails_is_sent_after_the_next_snapshot() {
    input_survives_a_failed_send(Fail::InFlightThenFlushFails);
}

// The reconnect can beat the writer: its Snapshot arrives while the failed
// input is still on its way back and later input still waits in the lane.
// Neither is lost or sent out of order.
#[test]
fn input_whose_lane_write_fails_keeps_its_order_when_the_reconnect_wins() {
    input_survives_a_failed_send(Fail::LaneSlowly);
}

// An event this client cannot decode (a newer server's variant) is skipped and
// counted: the link stays up and the bytes around it arrive in order.
#[test]
fn an_undecodable_event_is_skipped_without_dropping_the_link() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    let before = stream.diagnostics();
    server.push(b"a");
    server.unknown_event();
    server.push(b"b");
    wait_until("the bytes around it", || {
        stream.pump(&mut screen);
        screen.bytes == b"ab"
    });
    let d = stream.diagnostics();
    assert_eq!(d.skipped_events, 1);
    assert_eq!(
        (d.reconnects, d.resyncs),
        (before.reconnects, before.resyncs)
    );
    assert_eq!(server.opens(), 1);
}

/// Every link it opens delivers the Snapshot and then fails, like a server
/// whose next message this client can never read.
struct DropsAfterSnapshot(MemServer);

struct SnapshotThenFail {
    inner: Box<dyn Link>,
    delivered: AtomicBool,
}

impl Link for SnapshotThenFail {
    fn recv(&self) -> Result<LinkMsg, LinkError> {
        if self.delivered.swap(true, Ordering::SeqCst) {
            return Err(LinkError::Io("undecodable server message".into()));
        }
        self.inner.recv()
    }
    fn send(&self, msg: ClientMsg) -> Result<(), LinkError> {
        self.inner.send(msg)
    }
    fn close(&self) {
        self.inner.close();
    }
}

impl StreamPort for DropsAfterSnapshot {
    fn open(
        &self,
        pane: &PaneId,
        size: Size,
        history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError> {
        let inner = self.0.port().open(pane, size, history_rows)?;
        Ok(Box::new(SnapshotThenFail {
            inner,
            delivered: AtomicBool::new(false),
        }))
    }
}

// Links that keep dropping right after their Snapshot do not reconnect in a
// hot loop: the first is retried at once, the next ones back off, and the
// attempt budget ends the stream as unreachable.
#[test]
fn links_that_drop_soon_after_their_snapshot_back_off_then_end() {
    let server = MemServer::new(common::SIZE);
    let sleeper = Arc::new(common::RecordingSleeper::default());
    let mut stream = ByteStream::connect_with_sleeper(
        Arc::new(DropsAfterSnapshot(server.clone())),
        PaneId("p".into()),
        common::SIZE,
        0,
        Arc::new(|| {}),
        sleeper.clone(),
    );
    let mut screen = Recording::default();
    let reason = common::pump_until_ended(&mut stream, &mut screen);
    assert_eq!(reason, keitora_term::stream::EndReason::Unreachable);
    assert_eq!(server.opens(), 10);
    assert_eq!(sleeper.millis(), [50, 100, 200, 400, 800, 1600, 2000, 2000]);
}
