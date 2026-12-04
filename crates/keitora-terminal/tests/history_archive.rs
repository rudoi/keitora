//! The history flow end to end through a `MemServer`: the window rows a Snapshot
//! cannot carry arrive as chunks into the model's archive, a scroll to the top
//! fetches older rows above it without moving the view, selection and search run
//! across the archive/model seam, and a resize (a new history epoch) drops the
//! archive and any chunk built before it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use keitora_stream::{ByteStream, MemServer, Out, PaneId, Size, StreamEvent};
use keitora_terminal::history_search::{find_in_lines, target_offset, SearchFlags, SearchLines};
use keitora_terminal::model::{RowShift, TermModel};
use keitora_terminal::selection::{SelPoint, SelectionModel};

const COLS: u16 = 20;
const ROWS: u16 = 5;
/// The server's history: absolute rows `0..TOTAL` (`row N` each).
const TOTAL: u64 = 2000;
const WINDOW: u16 = 1500;
/// What the Snapshot carries of the window (its cell budget, scripted).
const BUDGET: u16 = 300;

/// A server whose Snapshot carries rows `1700..2000` (and a prompt on the
/// screen): the bytes it replays are exactly those rows, so the model's own
/// history continues the archive's numbering.
fn server() -> MemServer {
    let server = MemServer::new(Size::new(COLS, ROWS));
    server.history(TOTAL, WINDOW, BUDGET);
    let mut bytes = Vec::new();
    for r in TOTAL - u64::from(BUDGET)..TOTAL {
        bytes.extend_from_slice(format!("row {r}\r\n").as_bytes());
    }
    bytes.extend_from_slice(b"$ ");
    server.push(&bytes);
    server
}

fn connect(server: &MemServer) -> (ByteStream, TermModel) {
    let stream = ByteStream::connect(
        server.port(),
        PaneId("term_1".into()),
        Size::new(COLS, ROWS),
        WINDOW,
        Arc::new(|| {}),
    );
    (
        stream,
        TermModel::new(COLS, ROWS).with_history_window(WINDOW),
    )
}

/// Pump until `done` holds (or fail after a while).
fn pump_until(stream: &mut ByteStream, model: &mut TermModel, done: impl Fn(&TermModel) -> bool) {
    let start = Instant::now();
    loop {
        stream.pump(model);
        if done(model) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Absolute row `abs` as text.
fn text(model: &TermModel, abs: usize) -> String {
    use keitora_terminal::rows::RowReader;
    let s: String = model
        .cells(abs)
        .unwrap()
        .iter()
        .map(|c| c.chars.as_str())
        .collect();
    s.trim_end().to_string()
}

// After the Snapshot, the stream fills the rest of the window on its own: the
// archive holds rows 500..1700, newest chunk first, directly above the model's
// history (row 1700 onward).
#[test]
fn the_window_rows_the_snapshot_lacked_fill_the_archive() {
    let server = server();
    let (mut stream, mut model) = connect(&server);
    pump_until(&mut stream, &mut model, |m| m.archive().len() == 1200);
    assert_eq!(
        server.history_requests(),
        [(1700, 500), (1200, 500), (700, 200)]
    );
    assert_eq!(model.archive().first_row(), Some(500));
    assert_eq!(text(&model, 0), "row 500");
    assert_eq!(text(&model, 1199), "row 1699");
    assert_eq!(text(&model, 1200), "row 1700");
    assert_eq!(model.total_rows(), 1200 + 301);
    assert_eq!(
        model.display_offset(),
        0,
        "the view stayed at the live tail"
    );
}

// The view at the top of the archive asks for the chunk above it; it lands
// above without moving the view, and a selection made before moves down with
// its text. Once the server's oldest row is reached nothing more is asked.
#[test]
fn a_scroll_to_the_top_fetches_older_rows_and_the_view_stays() {
    let server = server();
    let (mut stream, mut model) = connect(&server);
    pump_until(&mut stream, &mut model, |m| m.archive().len() == 1200);
    model.take_row_shift();
    model.scroll_display(i32::MAX / 2);
    assert!(model.at_top());
    let mut sel = SelectionModel::new(usize::from(COLS), usize::from(ROWS));
    sel.set_view_top(model.view_top());
    sel.select_cells(1, 0, 7).unwrap();
    assert_eq!(sel.copy_text(&model, false).as_deref(), Some("row 501"));

    assert!(model.wants_older_history());
    assert!(stream.diagnostics().can_fetch_older, "older rows exist");
    stream.send(Out::FetchOlder).unwrap();
    stream.send(Out::FetchOlder).unwrap();
    assert!(!stream.diagnostics().can_fetch_older, "one fetch at a time");
    let offset = model.display_offset();
    pump_until(&mut stream, &mut model, |m| m.archive().len() == 1700);
    assert_eq!(model.display_offset(), offset);
    assert_eq!(model.view_top(), 500, "the view is still on row 500");
    assert_eq!(text(&model, model.view_top()), "row 500");
    assert_eq!(model.take_row_shift(), RowShift::Down(500));
    sel.shift(500);
    sel.set_view_top(model.view_top());
    assert_eq!(sel.copy_text(&model, false).as_deref(), Some("row 501"));
    assert_eq!(sel.row_cells(1), Some((0, 7)));
    assert_eq!(text(&model, 0), "row 0");
    assert_eq!(
        server.history_requests(),
        [(1700, 500), (1200, 500), (700, 200), (500, 500)]
    );
    assert!(!stream.diagnostics().can_fetch_older, "row 0 is the oldest");
}

// A selection and a search both run across the seam between the archive and
// the model's own history; a jump to a hit in the archive lands on it.
#[test]
fn selection_and_search_span_the_archive_and_the_model() {
    let server = server();
    let (mut stream, mut model) = connect(&server);
    pump_until(&mut stream, &mut model, |m| m.archive().len() == 1200);
    let mut sel = SelectionModel::new(usize::from(COLS), usize::from(ROWS));
    sel.set_view_top(model.view_top());
    sel.select_span(SelPoint::new(1199, 4), SelPoint::new(1200, 8))
        .unwrap();
    assert_eq!(
        sel.copy_text(&model, false).as_deref(),
        Some("1699\nrow 1700")
    );

    let lines = SearchLines::read(&model);
    let found = find_in_lines(
        lines.lines(),
        "row 1[67]0[05]",
        SearchFlags {
            case_sensitive: false,
            regex: true,
        },
    );
    let rows: Vec<usize> = found
        .matches
        .iter()
        .map(|m| lines.locate(&model, *m).unwrap().start.0)
        .collect();
    assert_eq!(rows, [1100, 1105, 1200, 1205]);
    // Jump to the archive hit the way the pane does.
    let hit = lines.locate(&model, found.matches[0]).unwrap();
    let target = target_offset(hit.start.0, model.total_rows(), usize::from(ROWS));
    model.scroll_display(target as i32);
    let row = hit.start.0 - model.view_top();
    assert!(row < usize::from(ROWS));
    assert_eq!(text(&model, model.view_top() + row), "row 1600");
}

// A resize renumbers history on the server: the archive goes, nothing is
// fetched until the next Snapshot (which the stream asks for once the size is
// confirmed), and a chunk built before the resize (from the old epoch) never
// lands.
#[test]
fn a_resize_drops_the_archive_and_chunks_from_before_it() {
    let server = server();
    server.hold_history(true);
    let (mut stream, mut model) = connect(&server);
    let start = Instant::now();
    while server.history_requests().is_empty() {
        stream.pump(&mut model);
        assert!(start.elapsed() < Duration::from_secs(10), "no fill request");
        std::thread::sleep(Duration::from_millis(1));
    }
    server.event(StreamEvent::Resize {
        cols: 30,
        rows: ROWS,
        cell_width_px: 0,
        cell_height_px: 0,
    });
    pump_until(&mut stream, &mut model, |m| m.size() == (30, ROWS));
    assert_eq!(model.take_row_shift(), RowShift::Renumbered);
    assert!(
        server.answer_history(),
        "the held fill request is answered now"
    );
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(200) || server.history_requests().len() < 2 {
        stream.pump(&mut model);
        assert!(start.elapsed() < Duration::from_secs(10), "no new fill");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(model.archive().is_empty(), "the stale chunk was dropped");
    assert_eq!(
        server.snapshot_requests(),
        1,
        "one Snapshot after the resize"
    );
    // The new Snapshot numbered history again and its fill asks from there.
    let first_row = server.last_snapshot().unwrap().state().history_first_row;
    assert_eq!(server.history_requests()[1].0, first_row);
    assert!(model.wants_older_history());
    assert!(
        !stream.diagnostics().can_fetch_older,
        "the fill is in flight"
    );
}
