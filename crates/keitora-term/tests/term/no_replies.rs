//! The client parser answers nothing: terminal queries in a Pane's output reach
//! the pane's model through its byte stream, and nothing goes back to the PTY.
//! herdr owns every reply (cursor reports, device attributes, colour queries,
//! the clipboard, the title and the bell).

use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::term::Term;
use keitora_term::model::TermModel;
use keitora_term::stream::{ByteStream, MemServer, PaneId, Pump, Size};

/// Every query a terminal is expected to answer, and the effects a terminal
/// raises, in one stream.
const QUERIES: &[&[u8]] = &[
    b"\x1b[6n",                // DSR: cursor position report
    b"\x1b[5n",                // DSR: operating status
    b"\x1b[c",                 // DA1
    b"\x1b[>c",                // DA2
    b"\x1b[>0q",               // XTVERSION
    b"\x1b[?u",                // kitty keyboard flags query
    b"\x1b]52;c;?\x07",        // OSC 52 clipboard read
    b"\x1b]10;?\x07",          // OSC 10 foreground query
    b"\x1b]11;?\x1b\\",        // OSC 11 background query (ST-terminated)
    b"\x1b]4;1;?\x07",         // OSC 4 palette query
    b"\x1b[14t",               // window size in pixels
    b"\x1b[18t",               // text area size in cells
    b"\x1b]0;a title\x07",     // title set
    b"\x07",                   // BEL
    b"\x1b[?9001h\x1b[?1004h", // ConPTY's win32-input and focus requests
    b"done",
];

/// The stream's model field is exactly `Term<VoidListener>`: alacritty's
/// events (the replies it would write, the title, the bell, the clipboard)
/// go nowhere. Changing the listener breaks this at compile time.
fn assert_void(_: &Term<VoidListener>) {}

// Term events never reach the PTY: after every query above is pumped into a
// model, the server has received no input at all.
#[test]
fn queries_in_the_output_are_never_answered() {
    let server = MemServer::new(Size::new(40, 6));
    let mut stream = ByteStream::connect(
        server.port(),
        PaneId("mem".into()),
        Size::new(40, 6),
        0,
        Arc::new(|| {}),
    );
    let mut model = TermModel::new(40, 6);
    assert_void(model.term());
    for q in QUERIES {
        server.push(q);
    }
    let total: usize = QUERIES.iter().map(|q| q.len()).sum();
    let start = Instant::now();
    while model.stream_offset() < total as u64 {
        assert!(
            !matches!(stream.pump(&mut model), Pump::Ended(_)),
            "the stream ended"
        );
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the stream never delivered: {:?}",
            stream.diagnostics()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(model.row_text(0), "done", "every query was parsed");
    // The writer lane would have carried a reply by now; give it a moment.
    std::thread::sleep(Duration::from_millis(50));
    assert!(stream.pump(&mut model) == Pump::Idle);
    assert_eq!(server.input(), Vec::<u8>::new(), "nothing was answered");
    assert_eq!(server.input_messages(), 0);
}
