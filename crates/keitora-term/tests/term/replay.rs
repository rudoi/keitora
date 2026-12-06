//! `ReplayPort` over the checked-in `.kstream` fixture (placeholder content).

use crate::common;

use std::sync::Arc;

use common::{wait_until, Call, Recording};
use keitora_term::stream::{
    encode_kstream, parse_kstream, ByteStream, KstreamRecord, PaneId, Pump, ReplayPort, Size,
};

const FIXTURE: &[u8] = include_bytes!("fixtures/sample.kstream");

/// What the fixture holds: one pane's four chunks, the counter at 10 MHz.
fn expected() -> Vec<KstreamRecord> {
    let chunks: [(u64, &[u8]); 4] = [
        (1_000_000, b"hello\r\n"),
        (1_010_000, b"\x1b[1mbold\x1b[0m plain\r\n"),
        (1_260_000, b"\x1b[?2026hframe one\x1b[?2026l"),
        (1_265_000, b"\r\nproj> "),
    ];
    let mut end = 0;
    chunks
        .iter()
        .map(|(qpc, data)| {
            end += data.len() as u64;
            KstreamRecord {
                pane: 7,
                end_offset: end,
                server_qpc: *qpc,
                data: data.to_vec(),
            }
        })
        .collect()
}

// The fixture is exactly the tap's encoding of the expected records, both ways,
// so the format the replay reads cannot drift from the recorder's.
#[test]
fn the_fixture_is_the_tap_encoding_of_its_records() {
    assert_eq!(parse_kstream(FIXTURE).unwrap(), expected());
    assert_eq!(encode_kstream(&expected()), FIXTURE);
}

// Replaying the fixture through a ByteStream reproduces the recorded bytes,
// in order, after one reset at offset 0.
#[test]
fn replaying_the_fixture_reproduces_the_recorded_bytes() {
    let want: Vec<u8> = expected().into_iter().flat_map(|r| r.data).collect();
    let mut stream = ByteStream::connect(
        Arc::new(ReplayPort::from_kstream(FIXTURE).unwrap()),
        PaneId("replay".into()),
        Size::new(80, 24),
        0,
        Arc::new(|| {}),
    );
    let mut screen = Recording::default();
    wait_until("the recorded bytes", || {
        if let Pump::Ended(reason) = stream.pump(&mut screen) {
            panic!("ended: {reason:?}");
        }
        screen.bytes == want
    });
    let resets: Vec<u64> = screen
        .calls
        .iter()
        .filter_map(|c| match c {
            Call::Reset { offset } => Some(*offset),
            _ => None,
        })
        .collect();
    assert_eq!(resets, vec![0]);
    assert_eq!(stream.diagnostics().resyncs, 0);
}
