//! One test per `EndReason`: how each end arises, that it is sticky (every later
//! `pump` repeats it) and that `send` refuses afterwards.

use crate::common;

use common::{connect, connected, pump_until_ended, wait_until, Recording};
use keitora_term::stream::{ByteStream, EndReason, MemServer, Out, Pump, SendError, Size};

fn assert_sticky(stream: &mut ByteStream, screen: &mut Recording, reason: &EndReason) {
    assert_eq!(stream.pump(screen), Pump::Ended(reason.clone()));
    assert_eq!(stream.pump(screen), Pump::Ended(reason.clone()));
    assert_eq!(
        stream.send(Out::Input(b"x".to_vec())),
        Err(SendError::Ended)
    );
    assert_eq!(
        stream.send(Out::Resize(Size::new(10, 10))),
        Err(SendError::Ended)
    );
    assert_eq!(stream.send(Out::FetchOlder), Err(SendError::Ended));
}

// A Takeover by another client ends this stream for good.
#[test]
fn takeover_ends_with_taken_over() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    server.takeover();
    let reason = pump_until_ended(&mut stream, &mut screen);
    assert_eq!(reason, EndReason::TakenOver);
    assert_sticky(&mut stream, &mut screen, &reason);
    assert_eq!(server.opens(), 1, "no reconnect after a takeover");
}

// The Pane's process exiting ends the stream, and bytes written before the
// exit still reach the screen first.
#[test]
fn exit_ends_with_pane_exited() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    server.push(b"bye\r\n");
    server.exit();
    let reason = pump_until_ended(&mut stream, &mut screen);
    assert_eq!(reason, EndReason::PaneExited);
    assert_eq!(screen.bytes, b"bye\r\n");
    assert_sticky(&mut stream, &mut screen, &reason);
}

// A Pane that is gone after a server restart ends the stream as PaneGone, and
// so does an open that finds no such Pane at all.
#[test]
fn missing_pane_ends_with_pane_gone() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    server.restart(false);
    let reason = pump_until_ended(&mut stream, &mut screen);
    assert_eq!(reason, EndReason::PaneGone);
    assert_sticky(&mut stream, &mut screen, &reason);

    let server = MemServer::new(common::SIZE);
    server.restart(false);
    let (mut stream, _) = connect(&server, 0);
    let mut screen = Recording::default();
    let reason = pump_until_ended(&mut stream, &mut screen);
    assert_eq!(reason, EndReason::PaneGone);
    assert!(screen.calls.is_empty());
    assert_sticky(&mut stream, &mut screen, &reason);
    assert_eq!(server.opens(), 1, "no retry after NotFound");
}

// A rejected hello ends the stream with the server's own text.
#[test]
fn rejected_hello_ends_with_incompatible_and_its_text() {
    let server = MemServer::new(common::SIZE);
    server.incompatible("x");
    let (mut stream, _) = connect(&server, 0);
    let mut screen = Recording::default();
    let reason = pump_until_ended(&mut stream, &mut screen);
    assert_eq!(reason, EndReason::Incompatible("x".into()));
    assert_eq!(stream.diagnostics().last_error.as_deref(), Some("x"));
    assert_sticky(&mut stream, &mut screen, &reason);
    assert_eq!(server.opens(), 1, "no retry after an incompatible hello");
}

// Ten consecutive failed opens end the stream; nine are recovered from.
#[test]
fn ten_failed_opens_end_with_unreachable_and_nine_recover() {
    let server = MemServer::new(common::SIZE);
    server.fail_opens(10);
    let (mut stream, _) = connect(&server, 0);
    let mut screen = Recording::default();
    let reason = pump_until_ended(&mut stream, &mut screen);
    assert_eq!(reason, EndReason::Unreachable);
    assert_eq!(server.opens(), 10);
    assert!(stream.diagnostics().last_error.is_some());
    assert_sticky(&mut stream, &mut screen, &reason);

    let server = MemServer::new(common::SIZE);
    server.fail_opens(9);
    let (mut stream, mut screen, _) = connected(&server, 0);
    assert_eq!(server.opens(), 10);
    server.push(b"ok");
    wait_until("the bytes after recovery", || {
        stream.pump(&mut screen);
        screen.bytes == b"ok"
    });
}

// The server closing the stream on purpose ends it as Detached, both for the
// wire reason "detach" and for a plain server shutdown (whose text is kept).
#[test]
fn server_detach_and_shutdown_end_with_detached() {
    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    server.detach();
    let reason = pump_until_ended(&mut stream, &mut screen);
    assert_eq!(reason, EndReason::Detached);
    assert_sticky(&mut stream, &mut screen, &reason);

    let server = MemServer::new(common::SIZE);
    let (mut stream, mut screen, _) = connected(&server, 0);
    server.shutdown(Some("server stopping"));
    let reason = pump_until_ended(&mut stream, &mut screen);
    assert_eq!(reason, EndReason::Detached);
    assert_eq!(
        stream.diagnostics().last_error.as_deref(),
        Some("server stopping")
    );
    assert_sticky(&mut stream, &mut screen, &reason);
    assert_eq!(server.opens(), 1);
}

// Dropping the stream closes the link quietly: the server sees the link go.
#[test]
fn dropping_the_stream_closes_the_link() {
    let server = MemServer::new(common::SIZE);
    let (stream, _screen, _) = connected(&server, 0);
    assert!(server.connected());
    drop(stream);
    wait_until("the link to close", || !server.connected());
}
