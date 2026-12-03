//! What a pane's model costs on the heap with its scrollback full: several
//! models fed past `SCROLLBACK_LINES` at two common sizes, and a full history
//! archive, measured with a counting allocator (this test binary's own). An idle
//! model costs only its screen; the caps bound the rest. Run with `--nocapture`
//! to see the numbers.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use keitora_stream::{
    HistoryChunk, Screen, Snapshot, SnapshotPayload, SnapshotReason, StateRecord, StreamEvent,
    HISTORY_CHUNK_ROWS_MAX,
};
use keitora_terminal::archive::ARCHIVE_ROWS_BEYOND_WINDOW;
use keitora_terminal::model::{TermModel, SCROLLBACK_LINES};

struct Counting;

static LIVE: AtomicIsize = AtomicIsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(
            new_size as isize - layout.size() as isize,
            Ordering::Relaxed,
        );
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const MIB: f64 = 1024.0 * 1024.0;

/// The heap counter is global: the tests here measure one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|p| p.into_inner())
}

/// Live heap bytes after building `panes` models at `cols` x `rows` and
/// feeding each `lines` coloured lines, per pane.
fn per_pane(panes: usize, cols: u16, rows: u16, lines: usize) -> f64 {
    let mut line = b"\x1b[32mok\x1b[0m ".to_vec();
    line.extend(std::iter::repeat_n(b'x', usize::from(cols) - 8));
    line.extend_from_slice(b"\r\n");
    let before = LIVE.load(Ordering::Relaxed);
    let mut models = Vec::new();
    for _ in 0..panes {
        let mut m = TermModel::new(cols, rows);
        for _ in 0..lines {
            m.feed(&line);
        }
        models.push(m);
    }
    let after = LIVE.load(Ordering::Relaxed);
    if lines > 0 {
        assert!(models
            .iter()
            .all(|m| m.history_len() == lines.min(SCROLLBACK_LINES)));
    }
    (after - before) as f64 / panes as f64
}

// The heap a full scrollback costs is recorded, and bounded so a change in
// the cap or in alacritty's row storage is noticed.
#[test]
fn a_full_scrollback_costs_a_bounded_heap_per_pane() {
    let _one = serial();
    let idle = per_pane(4, 200, 50, 0);
    let full_120 = per_pane(4, 120, 40, SCROLLBACK_LINES + 2_000);
    let full_200 = per_pane(4, 200, 50, SCROLLBACK_LINES + 2_000);
    println!(
        "scrollback {SCROLLBACK_LINES} lines: idle 200x50 {:.2} MiB/pane, full 120x40 {:.1} MiB/pane, full 200x50 {:.1} MiB/pane",
        idle / MIB,
        full_120 / MIB,
        full_200 / MIB
    );
    // The screen and the parser (vte keeps a buffer for synchronized updates).
    assert!(idle < 4.0 * MIB, "an idle pane costs its screen and parser");
    assert!(full_120 < full_200, "rows are stored at the grid's width");
    assert!(full_200 < 96.0 * MIB, "{:.1} MiB", full_200 / MIB);
}

/// Live heap bytes a model's archive costs once full: a Snapshot names history
/// above it, then 500-row chunks at `cols` fill the archive to its cap (the
/// window plus the rows scrolling up may fetch), per pane.
fn archive_per_pane(panes: usize, cols: u16, window: u16) -> (f64, usize) {
    let mut line = b"\x1b[32mok\x1b[0m ".to_vec();
    line.extend(std::iter::repeat_n(b'x', usize::from(cols) - 8));
    line.extend_from_slice(b"\r\n");
    let mut models = Vec::new();
    let mut before = 0;
    let mut rows = 0;
    for _ in 0..panes {
        let mut m = TermModel::new(cols, 50).with_history_window(window);
        m.reset(&snapshot(cols, 50, 1_000_000));
        let start = LIVE.load(Ordering::Relaxed);
        // The stream's part, played here: the next 500 rows above the archive
        // for as long as it wants them.
        while m.wants_older_history() {
            let before_row = m.archive().first_row().expect("numbered");
            let n = HISTORY_CHUNK_ROWS_MAX;
            let first = before_row - u64::from(n);
            let ansi: Vec<u8> = (first..before_row).flat_map(|_| line.clone()).collect();
            m.history(&HistoryChunk {
                before_row,
                first_row: first,
                oldest_row: 0,
                history_epoch: 0,
                rows: n,
                ansi,
            });
        }
        before += LIVE.load(Ordering::Relaxed) - start;
        rows = m.archive().len();
        models.push(m);
    }
    (before as f64 / panes as f64, rows)
}

fn snapshot(cols: u16, rows: u16, first: u64) -> Snapshot {
    Snapshot {
        offset: 0,
        reason: SnapshotReason::Subscribe,
        cols,
        rows,
        payload: SnapshotPayload::VtReplay {
            ansi: Vec::new(),
            state: StateRecord {
                cols,
                rows,
                cell_width_px: 0,
                cell_height_px: 0,
                alternate_screen: false,
                primary_omitted: false,
                cursor_x: 0,
                cursor_y: 0,
                cursor_visible: true,
                cursor_blinking: false,
                cursor_style: 0,
                modes: vec![(1, true), (2004, true)],
                kitty_keyboard_flags: 0,
                modify_other_keys: false,
                default_fg: None,
                default_bg: None,
                cursor_color: None,
                palette: Vec::new(),
                history_first_row: first,
                oldest_row: 0,
                history_epoch: 0,
                history_rows_sent: 0,
                window_rows: 0,
            },
        },
    }
}

// A full archive's heap is recorded and bounded: its rows are stored at the
// grid's width, like the model's own history.
#[test]
fn a_full_archive_costs_a_bounded_heap_per_pane() {
    let _one = serial();
    let (full_120, rows) = archive_per_pane(2, 120, 500);
    let (full_200, _) = archive_per_pane(2, 200, 500);
    assert_eq!(rows, 500 + ARCHIVE_ROWS_BEYOND_WINDOW);
    println!(
        "archive {rows} rows: full 120 cols {:.1} MiB/pane, full 200 cols {:.1} MiB/pane",
        full_120 / MIB,
        full_200 / MIB
    );
    assert!(full_120 < full_200);
    assert!(full_200 < 96.0 * MIB, "{:.1} MiB", full_200 / MIB);
}

// A mode event or a state record is applied straight to the Term: no parser
// (and no 2 MiB synchronized-update buffer) is built for it.
#[test]
fn mode_events_and_state_records_allocate_no_parser() {
    let _one = serial();
    let mut m = TermModel::new(80, 24);
    m.reset(&snapshot(80, 24, 0));
    let start = LIVE.load(Ordering::Relaxed);
    let mut peak = 0isize;
    for i in 0..200u16 {
        m.event(&StreamEvent::Mode {
            mode: 2004,
            enabled: i % 2 == 0,
        });
        peak = peak.max(LIVE.load(Ordering::Relaxed) - start);
    }
    assert!(peak < 64 * 1024, "{peak} bytes for 200 mode events");
}
